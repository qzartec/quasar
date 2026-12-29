use crate::{session::Session, storage};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub const DEFAULT_CONCURRENCY: usize = 4;
pub const MIN_CONCURRENCY: usize = 1;
pub const MAX_CONCURRENCY: usize = 16;
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
pub const MIN_TIMEOUT_SECS: u64 = 5;
pub const MAX_TIMEOUT_SECS: u64 = 600;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const DWELL_DURATION: Duration = Duration::from_millis(1500);
pub const PROD_CHECKBOX_LIMIT: usize = 5;
pub const MAX_CONSECUTIVE_AUTH_FAILURES: usize = 3;
pub const AUDIT_FILE: &str = "run-on-audit.json";
const MAX_AUDIT_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TargetKey {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub jump: String,
}

impl TargetKey {
    pub fn from_session(profile: &Session) -> Self {
        let host = profile
            .host
            .trim()
            .trim_matches(['[', ']'])
            .to_ascii_lowercase();
        let port = if profile.port == 0 { 22 } else { profile.port };
        let jump = profile
            .jump
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(",")
            .to_ascii_lowercase();
        Self {
            user: profile.user.trim().to_owned(),
            host,
            port,
            jump,
        }
    }
}

pub fn is_prod_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "prod" | "production" | "prd" | "live"
    )
}

#[derive(Clone, Debug)]
pub struct RunTarget {
    pub profile: Session,
    pub is_prod: bool,
    pub environment: String,
    pub key: TargetKey,
}

impl RunTarget {
    pub fn new(profile: Session, is_prod: bool, environment: impl Into<String>) -> Self {
        let env = environment.into();
        let effective_prod = is_prod || is_prod_label(&env);
        let key = TargetKey::from_session(&profile);
        Self {
            profile,
            is_prod: effective_prod,
            environment: env,
            key,
        }
    }

    pub fn display_id(&self) -> String {
        let base = if self.key.port == 22 {
            format!("{}@{}", self.key.user, self.key.host)
        } else {
            format!("{}@{}:{}", self.key.user, self.key.host, self.key.port)
        };
        if self.key.jump.is_empty() {
            base
        } else {
            format!("{base} via {}", self.key.jump)
        }
    }

    pub fn display_label(&self) -> String {
        let name = self.profile.name.trim();
        let id = self.display_id();
        if name.is_empty() {
            id
        } else {
            format!("{name} ({id})")
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunPlan {
    pub id: String,
    pub command: String,
    pub target_commands: Vec<String>,
    pub profiles_revision: u64,
    pub targets: Vec<RunTarget>,
    pub deduplicated_count: usize,
    pub concurrency: usize,
    pub timeout_secs: u64,
    pub stop_on_first_error: bool,
}

impl RunPlan {
    pub fn from_targets(
        raw_targets: Vec<RunTarget>,
        command: impl Into<String>,
        profiles_revision: u64,
    ) -> Self {
        let mut seen: HashMap<TargetKey, usize> = HashMap::new();
        let mut targets: Vec<RunTarget> = Vec::new();
        let mut deduplicated_count = 0usize;
        for target in raw_targets {
            if let Some(&existing_idx) = seen.get(&target.key) {
                deduplicated_count += 1;
                if target.is_prod && !targets[existing_idx].is_prod {
                    targets[existing_idx].is_prod = true;
                    if !target.environment.is_empty() {
                        targets[existing_idx].environment = target.environment;
                    }
                }
            } else {
                let idx = targets.len();
                seen.insert(target.key.clone(), idx);
                targets.push(target);
            }
        }
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ").to_string();
        Self {
            id: format!("run-{stamp}"),
            command: command.into(),
            target_commands: Vec::new(),
            profiles_revision,
            targets,
            deduplicated_count,
            concurrency: DEFAULT_CONCURRENCY,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            stop_on_first_error: true,
        }
    }

    pub fn command_for_target(&self, target_index: usize) -> &str {
        self.target_commands
            .get(target_index)
            .map(String::as_str)
            .unwrap_or(self.command.as_str())
    }

    pub fn has_per_target_differences(&self) -> bool {
        let Some(first) = self.target_commands.first() else {
            return false;
        };
        self.target_commands.iter().skip(1).any(|cmd| cmd != first)
    }

    pub fn resolve_per_target_commands(&mut self) -> std::result::Result<(), FlowError> {
        if !crate::saved_snippets::has_template_variables(&self.command) {
            self.target_commands = vec![self.command.clone(); self.targets.len()];
            return Ok(());
        }
        let (frozen_uuid, frozen_time) = crate::saved_snippets::new_ephemeral_tokens();
        let empty_secrets = BTreeSet::new();
        let empty_values = BTreeMap::new();
        let mut resolved = Vec::with_capacity(self.targets.len());
        for target in &self.targets {
            let ctx = crate::saved_snippets::SnippetContext {
                host: (!target.key.host.is_empty()).then_some(target.key.host.as_str()),
                port: Some(target.key.port),
                cwd: None,
                selection: None,
                in_running_process_osc133c: false,
                is_prod: target.is_prod,
            };
            match crate::saved_snippets::render_template_strict(
                &self.command,
                &empty_secrets,
                &empty_values,
                &ctx,
                &frozen_uuid,
                &frozen_time,
            ) {
                Ok(cmd) => resolved.push(cmd),
                Err(crate::saved_snippets::TemplateResolveError::MissingVariables(vars)) => {
                    self.target_commands.clear();
                    return Err(FlowError::UnresolvedVariables(vars));
                }
                Err(
                    crate::saved_snippets::TemplateResolveError::SecretNotAllowed
                    | crate::saved_snippets::TemplateResolveError::SecretDefaultForbidden,
                ) => {
                    self.target_commands.clear();
                    return Err(FlowError::SecretNotAllowed);
                }
            }
        }
        self.target_commands = resolved;
        Ok(())
    }

    pub fn from_sessions(
        sessions: &[Session],
        is_prod_fn: impl Fn(&Session) -> (bool, String),
        command: impl Into<String>,
        profiles_revision: u64,
    ) -> Self {
        let raw = sessions
            .iter()
            .cloned()
            .map(|profile| {
                let (is_prod, env) = is_prod_fn(&profile);
                RunTarget::new(profile, is_prod, env)
            })
            .collect();
        Self::from_targets(raw, command, profiles_revision)
    }

    pub fn changed_since(&self, current_profiles_revision: u64) -> bool {
        self.profiles_revision != current_profiles_revision
    }

    pub fn set_concurrency(&mut self, value: usize) {
        self.concurrency = value.clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
    }

    pub fn set_timeout_secs(&mut self, value: u64) {
        self.timeout_secs = value.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS);
    }

    pub fn non_prod_indices(&self) -> Vec<usize> {
        self.targets
            .iter()
            .enumerate()
            .filter_map(|(idx, target)| (!target.is_prod).then_some(idx))
            .collect()
    }

    pub fn prod_indices(&self) -> Vec<usize> {
        self.targets
            .iter()
            .enumerate()
            .filter_map(|(idx, target)| target.is_prod.then_some(idx))
            .collect()
    }

    pub fn has_non_prod(&self) -> bool {
        self.targets.iter().any(|target| !target.is_prod)
    }

    pub fn has_prod(&self) -> bool {
        self.targets.iter().any(|target| target.is_prod)
    }

    pub fn prod_count(&self) -> usize {
        self.targets.iter().filter(|target| target.is_prod).count()
    }

    pub fn non_prod_count(&self) -> usize {
        self.targets.iter().filter(|target| !target.is_prod).count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HostStatus {
    Ok,
    NonZeroExit,
    AuthFailed,
    UntrustedHostKey,
    HostKeyChanged,
    TimedOut,
    ConnectFailed,
    ExecFailed,
    PolicyDisallowed,
    Cancelled,
}

impl HostStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => crate::i18n::text("msg.4ad64e13c9a37f8d"),
            Self::NonZeroExit => crate::i18n::text("msg.ae54318a49377a56"),
            Self::AuthFailed => crate::i18n::text("msg.f4e94872773f5451"),
            Self::UntrustedHostKey => crate::i18n::text("msg.8389ec320df250d9"),
            Self::HostKeyChanged => crate::i18n::text("msg.9f7d117f941d18c8"),
            Self::TimedOut => crate::i18n::text("msg.920f55199f1ef1c1"),
            Self::ConnectFailed => crate::i18n::text("msg.2e4dbae576961d44"),
            Self::ExecFailed => crate::i18n::text("msg.a0b42847bed65380"),
            Self::PolicyDisallowed => crate::i18n::text("msg.9ac9f0cfe209bdaf"),
            Self::Cancelled => crate::i18n::text("msg.23a2a9bfcf74c4a1"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostResult {
    pub target_index: usize,
    pub host_id: String,
    pub host_label: String,
    pub is_prod: bool,
    pub status: HostStatus,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub duration_ms: u64,
    pub error_message: Option<String>,
}

impl HostResult {
    pub fn succeeded(&self) -> bool {
        self.status == HostStatus::Ok && self.exit_code == Some(0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AbortReason {
    UserCancelled,
    ProfilesChanged,
    PolicyDisallowed,
    CanaryFailed { host: String },
    FirstErrorStop { host: String },
    AuthLockoutProtection { consecutive_auth_failures: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunPhase {
    Compose,
    Preview,
    NonProdCanary,
    Dwell {
        started_at: Instant,
        duration: Duration,
    },
    NonProdBatch,
    ProdConfirm {
        confirmed_hosts: BTreeSet<String>,
        typed_count: String,
    },
    ProdCanary,
    ProdBatch,
    Done {
        aborted_reason: Option<AbortReason>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlowError {
    EmptyCommand,
    NoTargets,
    ProfilesChanged,
    PolicyDisallowed,
    InvalidPhase,
    DwellNotElapsed,
    CanaryFailed,
    ProdNotConfirmed,
    UnresolvedVariables(Vec<String>),
    SecretNotAllowed,
}

impl std::fmt::Display for FlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyCommand => f.write_str(crate::i18n::text("msg.2c8d4447d162e275")),
            Self::NoTargets => f.write_str(crate::i18n::text("msg.3228a135ba76133b")),
            Self::ProfilesChanged => f.write_str(crate::i18n::text("msg.608b77433c982b8d")),
            Self::PolicyDisallowed => f.write_str(crate::i18n::text("msg.c1412715ab2ece66")),
            Self::InvalidPhase => f.write_str(crate::i18n::text("msg.77b5906e046da4da")),
            Self::DwellNotElapsed => f.write_str(crate::i18n::text("msg.52cdb6366a56ed5f")),
            Self::CanaryFailed => f.write_str(crate::i18n::text("msg.9b558c1bf17249c1")),
            Self::ProdNotConfirmed => f.write_str(crate::i18n::text("msg.2d26db6f8b57eca4")),
            Self::UnresolvedVariables(vars) => f.write_str(&crate::tr_format!(
                "msg.84a2a2352ba33ff4",
                vars = vars.join(", ")
            )),
            Self::SecretNotAllowed => f.write_str(crate::i18n::text("msg.a1b679f588d10883")),
        }
    }
}

impl std::error::Error for FlowError {}

#[derive(Clone)]
pub struct RunFlow {
    pub plan: RunPlan,
    pub phase: RunPhase,
    pub results: Vec<HostResult>,
    active_expected: usize,
    active_completed: usize,
    non_prod_canary_failed: bool,
    prod_canary_failed: bool,
    consecutive_auth_failures: usize,
    pending_abort: Option<AbortReason>,
}

impl RunFlow {
    pub fn new(plan: RunPlan) -> Self {
        Self {
            plan,
            phase: RunPhase::Compose,
            results: Vec::new(),
            active_expected: 0,
            active_completed: 0,
            non_prod_canary_failed: false,
            prod_canary_failed: false,
            consecutive_auth_failures: 0,
            pending_abort: None,
        }
    }

    fn guard_runnable(&self, current_profiles_revision: u64) -> std::result::Result<(), FlowError> {
        if !crate::enterprise_policy::current().allow_ssh {
            return Err(FlowError::PolicyDisallowed);
        }
        if self.plan.changed_since(current_profiles_revision) {
            return Err(FlowError::ProfilesChanged);
        }
        if self.plan.command.trim().is_empty() {
            return Err(FlowError::EmptyCommand);
        }
        if self.plan.targets.is_empty() {
            return Err(FlowError::NoTargets);
        }
        Ok(())
    }

    pub fn enter_preview(
        &mut self,
        current_profiles_revision: u64,
    ) -> std::result::Result<(), FlowError> {
        if !matches!(self.phase, RunPhase::Compose) {
            return Err(FlowError::InvalidPhase);
        }
        self.guard_runnable(current_profiles_revision)?;
        self.plan.resolve_per_target_commands()?;
        self.phase = RunPhase::Preview;
        Ok(())
    }

    pub fn back_to_compose(&mut self) -> std::result::Result<(), FlowError> {
        if !matches!(self.phase, RunPhase::Preview) {
            return Err(FlowError::InvalidPhase);
        }
        self.plan.target_commands.clear();
        self.phase = RunPhase::Compose;
        Ok(())
    }

    pub fn start_from_preview(
        &mut self,
        current_profiles_revision: u64,
    ) -> std::result::Result<Vec<usize>, FlowError> {
        if !matches!(self.phase, RunPhase::Preview) {
            return Err(FlowError::InvalidPhase);
        }
        self.guard_runnable(current_profiles_revision)?;
        if self.plan.target_commands.len() != self.plan.targets.len() {
            self.plan.resolve_per_target_commands()?;
        }
        let non_prod = self.plan.non_prod_indices();
        if let Some(&first_non_prod) = non_prod.first() {
            self.phase = RunPhase::NonProdCanary;
            self.active_expected = 1;
            self.active_completed = 0;
            Ok(vec![first_non_prod])
        } else if self.plan.has_prod() {
            self.phase = RunPhase::ProdConfirm {
                confirmed_hosts: BTreeSet::new(),
                typed_count: String::new(),
            };
            Ok(Vec::new())
        } else {
            Err(FlowError::NoTargets)
        }
    }

    pub fn record_result(&mut self, result: HostResult) -> Option<AbortReason> {
        self.active_completed = self.active_completed.saturating_add(1);
        if result.status == HostStatus::AuthFailed {
            self.consecutive_auth_failures = self.consecutive_auth_failures.saturating_add(1);
            if self.consecutive_auth_failures >= MAX_CONSECUTIVE_AUTH_FAILURES {
                self.pending_abort = Some(AbortReason::AuthLockoutProtection {
                    consecutive_auth_failures: self.consecutive_auth_failures,
                });
            }
        } else {
            self.consecutive_auth_failures = 0;
        }

        if self.pending_abort.is_none()
            && self.plan.stop_on_first_error
            && !result.succeeded()
            && !matches!(self.phase, RunPhase::NonProdCanary | RunPhase::ProdCanary)
        {
            self.pending_abort = Some(AbortReason::FirstErrorStop {
                host: result.host_label.clone(),
            });
        }

        if matches!(self.phase, RunPhase::NonProdCanary) && !result.succeeded() {
            self.non_prod_canary_failed = true;
            if self.pending_abort.is_none() {
                self.pending_abort = Some(AbortReason::CanaryFailed {
                    host: result.host_label.clone(),
                });
            }
        }
        if matches!(self.phase, RunPhase::ProdCanary) && !result.succeeded() {
            self.prod_canary_failed = true;
            if self.pending_abort.is_none() {
                self.pending_abort = Some(AbortReason::CanaryFailed {
                    host: result.host_label.clone(),
                });
            }
        }

        self.results.push(result);
        self.pending_abort.clone()
    }

    pub fn finish_active_stage(&mut self) -> bool {
        self.finish_active_stage_at(Instant::now())
    }

    pub fn finish_active_stage_at(&mut self, now: Instant) -> bool {
        if self.active_completed < self.active_expected && self.pending_abort.is_none() {
            return false;
        }
        match self.phase {
            RunPhase::NonProdCanary => {
                if self.non_prod_canary_failed || self.pending_abort.is_some() {
                    let reason = self.pending_abort.clone().or_else(|| {
                        Some(AbortReason::CanaryFailed {
                            host: self
                                .results
                                .last()
                                .map(|r| r.host_label.clone())
                                .unwrap_or_default(),
                        })
                    });
                    self.phase = RunPhase::Done {
                        aborted_reason: reason,
                    };
                } else {
                    self.phase = RunPhase::Dwell {
                        started_at: now,
                        duration: DWELL_DURATION,
                    };
                }
                true
            }
            RunPhase::NonProdBatch => {
                if let Some(reason) = self.pending_abort.clone() {
                    self.phase = RunPhase::Done {
                        aborted_reason: Some(reason),
                    };
                } else if self.plan.has_prod() {
                    self.phase = RunPhase::ProdConfirm {
                        confirmed_hosts: BTreeSet::new(),
                        typed_count: String::new(),
                    };
                } else {
                    self.phase = RunPhase::Done {
                        aborted_reason: None,
                    };
                }
                true
            }
            RunPhase::ProdCanary => {
                if self.prod_canary_failed || self.pending_abort.is_some() {
                    let reason = self.pending_abort.clone().or_else(|| {
                        Some(AbortReason::CanaryFailed {
                            host: self
                                .results
                                .last()
                                .map(|r| r.host_label.clone())
                                .unwrap_or_default(),
                        })
                    });
                    self.phase = RunPhase::Done {
                        aborted_reason: reason,
                    };
                    true
                } else if self.plan.prod_indices().len() <= 1 {
                    self.phase = RunPhase::Done {
                        aborted_reason: None,
                    };
                    true
                } else {
                    false
                }
            }
            RunPhase::ProdBatch => {
                self.phase = RunPhase::Done {
                    aborted_reason: self.pending_abort.clone(),
                };
                true
            }
            _ => false,
        }
    }

    pub fn dwell_remaining_at(&self, now: Instant) -> Duration {
        match self.phase {
            RunPhase::Dwell {
                started_at,
                duration,
            } => duration.saturating_sub(now.saturating_duration_since(started_at)),
            _ => Duration::ZERO,
        }
    }

    pub fn advance_from_dwell(
        &mut self,
        current_profiles_revision: u64,
    ) -> std::result::Result<Vec<usize>, FlowError> {
        self.advance_from_dwell_at(Instant::now(), current_profiles_revision)
    }

    pub fn advance_from_dwell_at(
        &mut self,
        now: Instant,
        current_profiles_revision: u64,
    ) -> std::result::Result<Vec<usize>, FlowError> {
        let RunPhase::Dwell {
            started_at,
            duration,
        } = self.phase
        else {
            return Err(FlowError::InvalidPhase);
        };
        if self.non_prod_canary_failed {
            return Err(FlowError::CanaryFailed);
        }
        self.guard_runnable(current_profiles_revision)?;
        if now.saturating_duration_since(started_at) < duration {
            return Err(FlowError::DwellNotElapsed);
        }
        let non_prod = self.plan.non_prod_indices();
        if non_prod.len() > 1 {
            let batch = non_prod[1..].to_vec();
            self.phase = RunPhase::NonProdBatch;
            self.active_expected = batch.len();
            self.active_completed = 0;
            Ok(batch)
        } else if self.plan.has_prod() {
            self.phase = RunPhase::ProdConfirm {
                confirmed_hosts: BTreeSet::new(),
                typed_count: String::new(),
            };
            Ok(Vec::new())
        } else {
            self.phase = RunPhase::Done {
                aborted_reason: None,
            };
            Ok(Vec::new())
        }
    }

    pub fn is_prod_confirmed(&self) -> bool {
        let prod_indices = self.plan.prod_indices();
        if prod_indices.is_empty() || self.non_prod_canary_failed {
            return false;
        }
        let RunPhase::ProdConfirm {
            confirmed_hosts,
            typed_count,
        } = &self.phase
        else {
            return false;
        };
        if prod_indices.len() <= PROD_CHECKBOX_LIMIT {
            prod_indices
                .iter()
                .all(|&idx| confirmed_hosts.contains(&self.plan.targets[idx].display_id()))
        } else {
            typed_count.trim() == prod_indices.len().to_string()
        }
    }

    pub fn toggle_prod_host_confirm(&mut self, host_id: &str) {
        if let RunPhase::ProdConfirm {
            confirmed_hosts, ..
        } = &mut self.phase
        {
            if !confirmed_hosts.remove(host_id) {
                confirmed_hosts.insert(host_id.to_owned());
            }
        }
    }

    pub fn set_prod_confirm_count(&mut self, value: String) {
        if let RunPhase::ProdConfirm { typed_count, .. } = &mut self.phase {
            *typed_count = value;
        }
    }

    pub fn can_proceed_to_prod(&self, current_profiles_revision: u64) -> bool {
        !self.non_prod_canary_failed
            && self.guard_runnable(current_profiles_revision).is_ok()
            && self.is_prod_confirmed()
    }

    pub fn start_prod_canary(
        &mut self,
        current_profiles_revision: u64,
    ) -> std::result::Result<Vec<usize>, FlowError> {
        if !matches!(self.phase, RunPhase::ProdConfirm { .. }) {
            return Err(FlowError::InvalidPhase);
        }
        if self.non_prod_canary_failed {
            return Err(FlowError::CanaryFailed);
        }
        self.guard_runnable(current_profiles_revision)?;
        if !self.is_prod_confirmed() {
            return Err(FlowError::ProdNotConfirmed);
        }
        let prod = self.plan.prod_indices();
        let Some(&first_prod) = prod.first() else {
            return Err(FlowError::NoTargets);
        };
        self.phase = RunPhase::ProdCanary;
        self.active_expected = 1;
        self.active_completed = 0;
        Ok(vec![first_prod])
    }

    pub fn start_prod_batch(
        &mut self,
        current_profiles_revision: u64,
    ) -> std::result::Result<Vec<usize>, FlowError> {
        if !matches!(self.phase, RunPhase::ProdCanary) {
            return Err(FlowError::InvalidPhase);
        }
        if self.non_prod_canary_failed || self.prod_canary_failed {
            return Err(FlowError::CanaryFailed);
        }
        if self.active_completed < self.active_expected {
            return Err(FlowError::InvalidPhase);
        }
        self.guard_runnable(current_profiles_revision)?;
        let prod = self.plan.prod_indices();
        if prod.len() <= 1 {
            self.phase = RunPhase::Done {
                aborted_reason: None,
            };
            return Ok(Vec::new());
        }
        let batch = prod[1..].to_vec();
        self.phase = RunPhase::ProdBatch;
        self.active_expected = batch.len();
        self.active_completed = 0;
        Ok(batch)
    }

    pub fn cancel(&mut self) {
        self.pending_abort = Some(AbortReason::UserCancelled);
        self.phase = RunPhase::Done {
            aborted_reason: Some(AbortReason::UserCancelled),
        };
    }

    pub fn prod_canary_ready_for_batch(&self) -> bool {
        matches!(self.phase, RunPhase::ProdCanary)
            && !self.prod_canary_failed
            && self.pending_abort.is_none()
            && self.active_completed >= self.active_expected
            && self.plan.prod_indices().len() > 1
    }

    

    pub fn active_progress(&self) -> (usize, usize) {
        (self.active_completed, self.active_expected)
    }

    pub fn aborted_reason(&self) -> Option<&AbortReason> {
        match &self.phase {
            RunPhase::Done { aborted_reason } => aborted_reason.as_ref(),
            _ => self.pending_abort.as_ref(),
        }
    }

    pub fn finish_disconnected_stage(&mut self, now: Instant) {
        if !self.finish_active_stage_at(now) {
            if self.prod_canary_ready_for_batch() {
                return;
            }
            if matches!(
                self.phase,
                RunPhase::NonProdCanary
                    | RunPhase::NonProdBatch
                    | RunPhase::ProdCanary
                    | RunPhase::ProdBatch
            ) {
                self.phase = RunPhase::Done {
                    aborted_reason: self
                        .pending_abort
                        .clone()
                        .or(Some(AbortReason::UserCancelled)),
                };
            }
        }
    }
}

fn trim_incomplete_utf8_tail(bytes: &[u8]) -> (&[u8], usize) {
    let len = bytes.len();
    let max_back = len.min(3);
    for back in 1..=max_back {
        let b = bytes[len - back];
        if (b & 0x80) == 0 {
            return (bytes, 0);
        }
        if (b & 0xC0) == 0xC0 {
            let expected = match b {
                0xC2..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF4 => 4,
                _ => return (bytes, 0),
            };
            if back < expected {
                return (&bytes[..len - back], back);
            }
            return (bytes, 0);
        }
    }
    (bytes, 0)
}

fn trim_orphan_utf8_leading_continuations(bytes: &[u8]) -> (&[u8], usize) {
    let mut skip = 0usize;
    while skip < bytes.len().min(3) && (bytes[skip] & 0xC0) == 0x80 {
        skip += 1;
    }
    (&bytes[skip..], skip)
}



fn push_capped_ring(head: &mut Vec<u8>, tail: &mut VecDeque<u8>, chunk: &[u8], limit: usize) -> usize {
    let head_limit = limit / 2;
    let tail_limit = limit - head_limit;
    let mut dropped = 0usize;
    for &byte in chunk {
        if head.len() < head_limit {
            head.push(byte);
        } else if tail_limit > 0 {
            if tail.len() == tail_limit {
                let _ = tail.pop_front();
                dropped += 1;
            }
            tail.push_back(byte);
        } else {
            dropped += 1;
        }
    }
    dropped
}

fn finish_capped_ring(head: Vec<u8>, tail: VecDeque<u8>, dropped: usize) -> (String, bool) {
    if dropped == 0 {
        let mut combined = head;
        combined.extend(tail);
        return (String::from_utf8_lossy(&combined).into_owned(), false);
    }
    let (head_slice, head_trimmed) = trim_incomplete_utf8_tail(&head);
    let tail_bytes: Vec<u8> = tail.into_iter().collect();
    let (tail_slice, tail_trimmed) = trim_orphan_utf8_leading_continuations(&tail_bytes);
    let total_dropped = dropped
        .saturating_add(head_trimmed)
        .saturating_add(tail_trimmed);
    let head_str = String::from_utf8_lossy(head_slice);
    let tail_str = String::from_utf8_lossy(tail_slice);
    (
        format!(
            "{head_str}\n{}\n{tail_str}",
            crate::tr_format!("msg.ec780e21a8d2eaad", bytes = total_dropped)
        ),
        true,
    )
}

#[derive(Clone, Default)]
pub struct TransportContext {
    pub agent_socket: Option<PathBuf>,
    pub proxy_passwords: HashMap<String, Zeroizing<String>>,
    pub certificates: HashMap<String, Zeroizing<String>>,
    pub hop_passwords: HashMap<String, Zeroizing<String>>,
    pub hop_passphrases: HashMap<String, Zeroizing<String>>,
}

struct JumpRelayBridge {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for JumpRelayBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct JumpBridgeStack(Vec<JumpRelayBridge>);

impl Drop for JumpBridgeStack {
    fn drop(&mut self) {
        while let Some(bridge) = self.0.pop() {
            drop(bridge);
        }
    }
}

pub(crate) struct ConnectedSshSession {
    pub session: ssh2::Session,
    _bridges: JumpBridgeStack,
    _command_proxy: Option<crate::command_proxy::Bridge>,
    _proxy_events: Option<Receiver<crate::sftp::Event>>,
}

fn io_would_block(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
    )
}

fn pump_ssh_jump_channel(
    mut socket: TcpStream,
    mut channel: ssh2::Channel,
    session: ssh2::Session,
    stop: &AtomicBool,
    keepalive_seconds: u16,
) {
    let mut to_server = vec![0u8; 64 * 1024];
    let mut to_server_pos = 0usize;
    let mut to_server_len = 0usize;
    let mut to_server_eof = false;
    let mut server_eof_sent = false;

    let mut to_client = vec![0u8; 64 * 1024];
    let mut to_client_pos = 0usize;
    let mut to_client_len = 0usize;
    let mut to_client_eof = false;
    let mut client_eof_sent = false;
    let mut idle_spins: u32 = 0;

    let interval = if keepalive_seconds == 0 {
        crate::session::DEFAULT_KEEPALIVE_SECONDS
    } else {
        keepalive_seconds
    }
    .max(2);
    let mut next_keepalive = Instant::now() + Duration::from_secs(u64::from(interval));

    while !stop.load(Ordering::Acquire) {
        if Instant::now() >= next_keepalive {
            let _ = session.keepalive_send();
            next_keepalive = Instant::now() + Duration::from_secs(u64::from(interval));
        }
        let mut progressed = false;

        if !to_server_eof && to_server_pos == to_server_len {
            match socket.read(&mut to_server) {
                Ok(0) => {
                    to_server_eof = true;
                    progressed = true;
                }
                Ok(n) => {
                    to_server_pos = 0;
                    to_server_len = n;
                    progressed = true;
                }
                Err(err) if io_would_block(&err) => {}
                Err(_) => break,
            }
        }
        if to_server_pos < to_server_len {
            match channel.write(&to_server[to_server_pos..to_server_len]) {
                Ok(0) => {
                    if channel.eof() {
                        break;
                    }
                }
                Ok(n) => {
                    to_server_pos += n;
                    progressed = true;
                }
                Err(err) if io_would_block(&err) => {}
                Err(_) => break,
            }
        }
        if !to_client_eof && to_client_pos == to_client_len {
            match channel.read(&mut to_client) {
                Ok(0) => {
                    to_client_eof = true;
                    progressed = true;
                }
                Ok(n) => {
                    to_client_pos = 0;
                    to_client_len = n;
                    progressed = true;
                }
                Err(err) if io_would_block(&err) => {}
                Err(_) => break,
            }
        }
        if to_client_pos < to_client_len {
            match socket.write(&to_client[to_client_pos..to_client_len]) {
                Ok(0) => break,
                Ok(n) => {
                    to_client_pos += n;
                    progressed = true;
                }
                Err(err) if io_would_block(&err) => {}
                Err(_) => break,
            }
        }

        if to_server_eof && to_server_pos == to_server_len && !server_eof_sent {
            match channel.send_eof() {
                Ok(()) => {
                    server_eof_sent = true;
                    progressed = true;
                }
                Err(err) if err.code() == ssh2::ErrorCode::Session(-37) => {}
                Err(_) => break,
            }
        }
        if to_client_eof && to_client_pos == to_client_len && !client_eof_sent {
            let _ = socket.shutdown(Shutdown::Write);
            client_eof_sent = true;
        }
        if server_eof_sent && client_eof_sent {
            break;
        }
        if progressed {
            idle_spins = 0;
        } else {
            idle_spins = idle_spins.saturating_add(1);
            if idle_spins <= 4 {
                thread::yield_now();
            } else if idle_spins <= 12 {
                thread::sleep(Duration::from_micros(250));
            } else if idle_spins <= 28 {
                thread::sleep(Duration::from_micros(750));
            } else {
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

fn spawn_jump_bridge(
    session: ssh2::Session,
    channel: ssh2::Channel,
    keepalive_seconds: u16,
) -> std::result::Result<(TcpStream, JumpRelayBridge), (HostStatus, Option<String>)> {
    let (client, relay) = crate::sftp::jump::socket_pair()
        .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
    session.set_blocking(false);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = thread::Builder::new()
        .name("quasar-ssh-jump".into())
        .spawn(move || {
            pump_ssh_jump_channel(relay, channel, session, &worker_stop, keepalive_seconds);
        })
        .map_err(|err| (HostStatus::ConnectFailed, Some(err.to_string())))?;
    Ok((
        client,
        JumpRelayBridge {
            stop,
            worker: Some(worker),
        },
    ))
}

fn authenticate_with_agent_path(
    session: &ssh2::Session,
    user: &str,
    identity_path: Option<&Path>,
) {
    let Ok(mut agent) = session.agent() else {
        return;
    };
    if let Some(path) = identity_path {
        if agent.set_identity_path(path).is_err() {
            return;
        }
    }
    if agent.connect().is_err() || agent.list_identities().is_err() {
        return;
    }
    if let Ok(identities) = agent.identities() {
        for identity in identities.into_iter().take(6) {
            if agent.userauth(user, &identity).is_ok() && session.authenticated() {
                break;
            }
        }
    }
}

fn authenticate_with_agent(
    session: &ssh2::Session,
    user: &str,
    agent_socket: Option<&Path>,
) {
    authenticate_with_agent_path(session, user, agent_socket);
    #[cfg(windows)]
    if !session.authenticated() && agent_socket.is_none() && crate::sftp::windows_pageant_running() {
        authenticate_with_agent_path(session, user, Some(Path::new("")));
    }
}

fn default_candidate_private_keys(clean_host: &str) -> Vec<PathBuf> {
    let mut candidates = crate::ssh_config::lookup(clean_host).identity_files;
    if let Some(base) = directories::BaseDirs::new() {
        let ssh_dir = base.home_dir().join(".ssh");
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            let path = ssh_dir.join(name);
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    candidates.into_iter().filter(|p| p.is_file()).take(3).collect()
}

fn try_default_unencrypted_keys(
    session: &ssh2::Session,
    user: &str,
    clean_host: &str,
    cert_path: Option<&Path>,
) {
    for path in default_candidate_private_keys(clean_host) {
        let Ok(raw) = std::fs::read_to_string(&path).map(Zeroizing::new) else {
            continue;
        };
        let Ok(parsed) = ssh_key::PrivateKey::from_openssh(raw.as_str()) else {
            continue;
        };
        if parsed.is_encrypted() {
            continue;
        }
        if session
            .userauth_pubkey_file(user, cert_path, &path, None)
            .is_ok()
            && session.authenticated()
        {
            return;
        }
    }
}

fn stage_temp_certificate_file(cert_text: &str) -> Option<tempfile::NamedTempFile> {
    let mut tmp = tempfile::NamedTempFile::new().ok()?;
    let _ = crate::network_proxy::restrict_file_to_current_user(tmp.path());
    tmp.write_all(cert_text.as_bytes()).ok()?;
    tmp.flush().ok()?;
    Some(tmp)
}

fn handshake_and_authenticate_single_hop<F>(
    stream: TcpStream,
    hop_profile: &Session,
    deadline: Instant,
    password: Option<&str>,
    passphrase: Option<&str>,
    transport: &TransportContext,
    cancel: &AtomicBool,
    mut can_try_password: F,
    tried_password_out: &mut bool,
) -> std::result::Result<ssh2::Session, (HostStatus, Option<String>)>
where
    F: FnMut() -> bool,
{
    *tried_password_out = false;
    if cancel.load(Ordering::Acquire) {
        return Err((HostStatus::Cancelled, None));
    }
    if Instant::now() >= deadline {
        return Err((
            HostStatus::TimedOut,
            Some(crate::i18n::text("msg.5a45929d57160291").into()),
        ));
    }
    let clean_host = hop_profile
        .host
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(hop_profile.host.trim());
    let port = if hop_profile.port == 0 {
        22
    } else {
        hop_profile.port
    };
    let user = hop_profile.user.trim();
    if clean_host.is_empty() || user.is_empty() {
        return Err((
            HostStatus::ConnectFailed,
            Some(crate::i18n::text("msg.3c68d1e9c6e9001d").into()),
        ));
    }

    let keepalive_secs = hop_profile.effective_keepalive_seconds();
    let _ = stream.set_nodelay(true);
    let _ = crate::sftp::enable_tcp_keepalive(&stream, keepalive_secs);
    let io_timeout = deadline
        .saturating_duration_since(Instant::now())
        .clamp(Duration::from_millis(500), Duration::from_secs(15));
    let _ = stream.set_read_timeout(Some(io_timeout));
    let _ = stream.set_write_timeout(Some(io_timeout));

    let mut session = ssh2::Session::new()
        .map_err(|err| (HostStatus::ConnectFailed, Some(err.to_string())))?;
    let effective_hop;
    let handshake_profile = if hop_profile.port == 0 {
        effective_hop = Session {
            port,
            ..hop_profile.clone()
        };
        &effective_hop
    } else {
        hop_profile
    };
    crate::sftp::configure_ssh2_session_handshake(handshake_profile, &session);
    session.set_tcp_stream(stream);
    session.set_timeout(
        deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(500, u32::MAX as u128) as u32,
    );
    if let Err(error) = session.handshake() {
        if cancel.load(Ordering::Acquire) {
            return Err((HostStatus::Cancelled, None));
        }
        if Instant::now() >= deadline {
            return Err((
                HostStatus::TimedOut,
                Some(crate::i18n::text("msg.5a45929d57160291").into()),
            ));
        }
        return Err((HostStatus::ConnectFailed, Some(error.to_string())));
    }

    let Some((host_key_bytes, _)) = session.host_key() else {
        return Err((
            HostStatus::UntrustedHostKey,
            Some(crate::i18n::text("msg.37cdfc5095a0ec83").into()),
        ));
    };
    match crate::known_hosts_ui::verify_trusted_host_key(clean_host, port, host_key_bytes) {
        Ok(crate::known_hosts_ui::HostKeyTrust::Trusted) => {}
        Ok(crate::known_hosts_ui::HostKeyTrust::Changed { .. }) => {
            return Err((
                HostStatus::HostKeyChanged,
                Some(crate::i18n::text("msg.0eeeb88d403d63b4").into()),
            ));
        }
        Ok(crate::known_hosts_ui::HostKeyTrust::Unknown) => {
            return Err((
                HostStatus::UntrustedHostKey,
                Some(crate::i18n::text("msg.d5bde3788a90dd8f").into()),
            ));
        }
        Err(error) => {
            return Err((HostStatus::UntrustedHostKey, Some(error.to_string())));
        }
    }

    let staged_vault_cert = hop_profile
        .vault_certificate
        .as_deref()
        .and_then(|id| transport.certificates.get(id))
        .filter(|val| !val.is_empty())
        .and_then(|val| stage_temp_certificate_file(val.as_str()));
    let disk_cert_path = (!hop_profile.certificate.trim().is_empty())
        .then(|| crate::ssh_session_info::expand_user_path(&hop_profile.certificate));
    let effective_cert_path: Option<&Path> = staged_vault_cert
        .as_ref()
        .map(|tmp| tmp.path())
        .or(disk_cert_path.as_deref());

    let clean_passphrase = passphrase.filter(|value| !value.is_empty());
    let mut tried_agent = false;
    if hop_profile.prefer_agent {
        tried_agent = true;
        authenticate_with_agent(&session, user, transport.agent_socket.as_deref());
    }
    let mut tried_auth_methods: Vec<String> = Vec::new();
    if tried_agent && !session.authenticated() {
        tried_auth_methods.push("agent".to_owned());
    }
    if !session.authenticated() {
        if !hop_profile.key.trim().is_empty() {
            let key_path = crate::ssh_session_info::expand_user_path(&hop_profile.key);
            if crate::sftp::is_ppk_key_path(&hop_profile.key) {
                match std::fs::read_to_string(&key_path).map(Zeroizing::new) {
                    Ok(raw_ppk) => match crate::sftp::decode_ppk_key_in_memory(
                        raw_ppk.as_str(),
                        clean_passphrase,
                    ) {
                        Ok(pem) => {
                            if let Err(err) =
                                session.userauth_pubkey_memory(user, None, pem.as_str(), None)
                            {
                                tried_auth_methods.push(format!("ppk({err})"));
                            }
                        }
                        Err(err) => tried_auth_methods.push(format!("ppk-decode({err:#})")),
                    },
                    Err(err) => tried_auth_methods.push(format!("ppk-read({err})")),
                }
            } else {
                if let Some(cert_p) = effective_cert_path {
                    if let Err(err) = session.userauth_pubkey_file(
                        user,
                        Some(cert_p),
                        &key_path,
                        clean_passphrase,
                    ) {
                        tried_auth_methods.push(format!("pubkey-cert({err})"));
                    }
                }
                if !session.authenticated() {
                    if let Err(err) =
                        session.userauth_pubkey_file(user, None, &key_path, clean_passphrase)
                    {
                        tried_auth_methods.push(format!("pubkey({err})"));
                    }
                }
            }
        } else if let Some(cert_p) = effective_cert_path {
            try_default_unencrypted_keys(&session, user, clean_host, Some(cert_p));
            if !session.authenticated() {
                tried_auth_methods.push("default-keys+cert".to_owned());
            }
        }
    }
    drop(staged_vault_cert);

    if !session.authenticated() && !tried_agent {
        authenticate_with_agent(&session, user, transport.agent_socket.as_deref());
        if !session.authenticated() {
            tried_auth_methods.push("agent".to_owned());
        }
    }
    if !session.authenticated() && hop_profile.key.trim().is_empty() {
        try_default_unencrypted_keys(&session, user, clean_host, None);
        if !session.authenticated() {
            tried_auth_methods.push("default-keys".to_owned());
        }
    }

    if !session.authenticated() && can_try_password() {
        if let Some(pwd) = password.filter(|value| !value.is_empty()) {
            *tried_password_out = true;
            if let Err(err) = session.userauth_password(user, pwd) {
                tried_auth_methods.push(format!("password({err})"));
            }
            if !session.authenticated() {
                struct SingleKbdIntPassword<'a> {
                    password: &'a str,
                    used: bool,
                }
                impl ssh2::KeyboardInteractivePrompt for SingleKbdIntPassword<'_> {
                    fn prompt<'a>(
                        &mut self,
                        _username: &str,
                        instructions: &str,
                        prompts: &[ssh2::Prompt<'a>],
                    ) -> Vec<String> {
                        if !self.used
                            && prompts.len() == 1
                            && !prompts[0].echo
                            && !is_kbdint_2fa_prompt(instructions, &prompts[0].text)
                        {
                            self.used = true;
                            vec![self.password.to_owned()]
                        } else {
                            vec![String::new(); prompts.len()]
                        }
                    }
                }
                let mut prompter = SingleKbdIntPassword {
                    password: pwd,
                    used: false,
                };
                if let Err(err) = session.userauth_keyboard_interactive(user, &mut prompter) {
                    tried_auth_methods.push(format!("keyboard-interactive({err})"));
                }
            }
        }
    }
    if !session.authenticated() {
        let base_msg = crate::i18n::text("msg.9f23b66a8f496e4d");
        let detail = if tried_auth_methods.is_empty() {
            base_msg.to_owned()
        } else {
            format!("{base_msg} [auth: {}]", tried_auth_methods.join(", "))
        };
        return Err((HostStatus::AuthFailed, Some(detail)));
    }
    session.set_keepalive(true, u32::from(keepalive_secs.max(15)));
    Ok(session)
}

fn format_hop_error(
    hop_label: &str,
    profile: &Session,
    err: (HostStatus, Option<String>),
) -> (HostStatus, Option<String>) {
    let port = if profile.port == 0 { 22 } else { profile.port };
    let endpoint = format!("{}@{}:{}", profile.user.trim(), profile.host.trim(), port);
    let prefix = format!("[{hop_label} {endpoint}]");
    let msg = match err.1 {
        Some(detail) if !detail.is_empty() => format!("{prefix} {detail}"),
        _ => prefix,
    };
    (err.0, Some(msg))
}

fn is_kbdint_2fa_prompt(instructions: &str, prompt_text: &str) -> bool {
    if crate::ssh_totp::is_otp_prompt(prompt_text) || crate::ssh_totp::is_otp_prompt(instructions) {
        return true;
    }
    let combined = format!(
        "{} {}",
        instructions.trim().to_ascii_lowercase(),
        prompt_text.trim().to_ascii_lowercase()
    );
    const EXTRA_PHRASES: [&str; 5] = [
        "passcode",
        "security code",
        "auth code",
        "duo ",
        "yubikey",
    ];
    EXTRA_PHRASES.iter().any(|phrase| combined.contains(phrase))
}

fn dial_direct_tcp(
    host: &str,
    port: u16,
    deadline: Instant,
    cancel: &AtomicBool,
) -> std::result::Result<TcpStream, (HostStatus, Option<String>)> {
    if cancel.load(Ordering::Acquire) {
        return Err((HostStatus::Cancelled, None));
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err((
            HostStatus::TimedOut,
            Some(crate::i18n::text("msg.5a45929d57160291").into()),
        ));
    }
    let dial_timeout = remaining.min(Duration::from_secs(10));
    let clean_host = host
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(host.trim());
    let (_, connected) =
        crate::network_proxy::connect_with_route_cancellable(clean_host, port, dial_timeout, cancel);
    match connected {
        Ok(stream) => Ok(stream),
        Err(error) => {
            if cancel.load(Ordering::Acquire) {
                Err((HostStatus::Cancelled, None))
            } else if Instant::now() >= deadline {
                Err((
                    HostStatus::TimedOut,
                    Some(crate::i18n::text("msg.5a45929d57160291").into()),
                ))
            } else {
                Err((HostStatus::ConnectFailed, Some(format!("{error:#}"))))
            }
        }
    }
}

fn resolve_proxy_password<'a>(
    profile: &Session,
    proxy: &crate::ssh_proxy::Proxy,
    transport: &'a TransportContext,
) -> Option<&'a str> {
    let pkey = crate::vault::profile_key(profile);
    if let Some(secret) = transport.proxy_passwords.get(&pkey).filter(|s| !s.is_empty()) {
        return Some(secret.as_str());
    }
    if let Some(cid) = profile
        .credential_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        let nkey = crate::vault::named_credential_key(cid);
        if let Some(secret) = transport.proxy_passwords.get(&nkey).filter(|s| !s.is_empty()) {
            return Some(secret.as_str());
        }
    }
    let endpoint_key = format!("proxy:{}@{}:{}", proxy.username.trim(), proxy.host.trim(), proxy.port);
    transport
        .proxy_passwords
        .get(&endpoint_key)
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
}

pub(crate) fn connect_authenticated_ssh2_session<F>(
    profile: &Session,
    deadline: Instant,
    password: Option<&str>,
    passphrase: Option<&str>,
    transport: &TransportContext,
    cancel: &AtomicBool,
    can_try_target_password: F,
    tried_target_password_out: &mut bool,
) -> std::result::Result<ConnectedSshSession, (HostStatus, Option<String>)>
where
    F: FnMut() -> bool,
{
    let mut hops = crate::sftp::jump::parse_for_target(&profile.jump, profile)
        .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
    for hop in &mut hops {
        hop.keepalive_seconds = profile.keepalive_seconds;
    }

    let mut bridges = JumpBridgeStack(Vec::new());
    let mut command_proxy = None;
    let mut proxy_events = None;

    let first = hops.first().unwrap_or(profile);
    let first_host = first
        .host
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(first.host.trim());
    let first_port = if first.port == 0 { 22 } else { first.port };

    let mut stream = if let Some(proxy) = &profile.file_proxy {
        proxy
            .validate()
            .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
        if proxy.kind.is_ssh() {
            let mut gateway = proxy
                .gateway()
                .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
            gateway.keepalive_seconds = profile.keepalive_seconds;
            let gw_stream = dial_direct_tcp(&gateway.host, gateway.port, deadline, cancel)?;
            let gw_key = crate::vault::profile_key(&gateway);
            let gw_pw = transport.hop_passwords.get(&gw_key).map(|v| v.as_str());
            let gw_pp = transport.hop_passphrases.get(&gw_key).map(|v| v.as_str());
            let mut gw_tried_pw = false;
            let gw_session = handshake_and_authenticate_single_hop(
                gw_stream,
                &gateway,
                deadline,
                gw_pw,
                gw_pp,
                transport,
                cancel,
                || true,
                &mut gw_tried_pw,
            )
            .map_err(|err| format_hop_error("proxy-gateway", &gateway, err))?;
            let channel = if proxy.kind == crate::ssh_proxy::Kind::SshForward {
                gw_session
                    .channel_direct_tcpip(first_host, first_port, None)
                    .map_err(|err| {
                        format_hop_error(
                            "proxy-gateway",
                            &gateway,
                            (HostStatus::ConnectFailed, Some(err.to_string())),
                        )
                    })?
            } else {
                let remote_cmd = proxy
                    .remote_command(first_host, first_port)
                    .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
                let mut ch = gw_session
                    .channel_session()
                    .map_err(|err| {
                        format_hop_error(
                            "proxy-gateway",
                            &gateway,
                            (HostStatus::ConnectFailed, Some(err.to_string())),
                        )
                    })?;
                let _ = ch.handle_extended_data(ssh2::ExtendedData::Normal);
                ch.exec(&remote_cmd)
                    .map_err(|err| {
                        format_hop_error(
                            "proxy-gateway",
                            &gateway,
                            (HostStatus::ConnectFailed, Some(err.to_string())),
                        )
                    })?;
                ch
            };
            let (forwarded, bridge) =
                spawn_jump_bridge(gw_session, channel, gateway.effective_keepalive_seconds())?;
            bridges.0.push(bridge);
            forwarded
        } else if proxy.kind == crate::ssh_proxy::Kind::LocalCommand {
            let mut cmd = proxy
                .local_command(first_host, first_port)
                .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
            if let Some(sock) = transport.agent_socket.as_deref() {
                cmd.env("SSH_AUTH_SOCK", sock);
            }
            let (tx, rx) = mpsc::channel();
            let (forwarded, bridge) = crate::command_proxy::Bridge::start(cmd, cancel, tx)
                .map_err(|err| (HostStatus::ConnectFailed, Some(format!("{err:#}"))))?;
            command_proxy = Some(bridge);
            proxy_events = Some(rx);
            forwarded
        } else {
            let mut proxy_stream = dial_direct_tcp(&proxy.host, proxy.port, deadline, cancel)?;
            if cancel.load(Ordering::Acquire) {
                return Err((HostStatus::Cancelled, None));
            }
            let proxy_pw = resolve_proxy_password(profile, proxy, transport);
            if let Err(error) =
                proxy.negotiate_with_credentials(&mut proxy_stream, first_host, first_port, proxy_pw)
            {
                if cancel.load(Ordering::Acquire) {
                    return Err((HostStatus::Cancelled, None));
                }
                return Err((
                    HostStatus::ConnectFailed,
                    Some(format!(
                        "{}: {error:#}",
                        crate::i18n::text("msg.7c11e78e90225b06")
                    )),
                ));
            }
            proxy_stream
        }
    } else {
        dial_direct_tcp(first_host, first_port, deadline, cancel)?
    };

    for (index, hop) in hops.iter().enumerate() {
        let hop_label = format!("hop #{}", index + 1);
        let next = hops.get(index + 1).unwrap_or(profile);
        let hop_key = crate::vault::profile_key(hop);
        let hop_pw = transport.hop_passwords.get(&hop_key).map(|v| v.as_str());
        let hop_pp = transport.hop_passphrases.get(&hop_key).map(|v| v.as_str());
        let mut hop_tried_pw = false;
        let hop_session = handshake_and_authenticate_single_hop(
            stream,
            hop,
            deadline,
            hop_pw,
            hop_pp,
            transport,
            cancel,
            || true,
            &mut hop_tried_pw,
        )
        .map_err(|err| format_hop_error(&hop_label, hop, err))?;
        let next_host = next
            .host
            .trim()
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
            .unwrap_or(next.host.trim());
        let next_port = if next.port == 0 { 22 } else { next.port };
        let channel = hop_session
            .channel_direct_tcpip(next_host, next_port, None)
            .map_err(|err| {
                format_hop_error(
                    &hop_label,
                    hop,
                    (HostStatus::ConnectFailed, Some(err.to_string())),
                )
            })?;
        let (forwarded, bridge) =
            spawn_jump_bridge(hop_session, channel, hop.effective_keepalive_seconds())?;
        bridges.0.push(bridge);
        stream = forwarded;
    }

    let target_session = handshake_and_authenticate_single_hop(
        stream,
        profile,
        deadline,
        password,
        passphrase,
        transport,
        cancel,
        can_try_target_password,
        tried_target_password_out,
    )
    .map_err(|err| {
        if hops.is_empty() {
            err
        } else {
            format_hop_error("target", profile, err)
        }
    })?;

    Ok(ConnectedSshSession {
        session: target_session,
        _bridges: bridges,
        _command_proxy: command_proxy,
        _proxy_events: proxy_events,
    })
}

pub fn execute_ssh_exec_with_context(
    target_index: usize,
    target: &RunTarget,
    command: &str,
    timeout: Duration,
    password: Option<&str>,
    passphrase: Option<&str>,
    transport: &TransportContext,
    named_password_key: Option<&str>,
    rejected_named_keys: Option<&Mutex<HashSet<String>>>,
    cancel: &AtomicBool,
) -> HostResult {
    let started = Instant::now();
    let make_result = |status: HostStatus,
                       exit_code: Option<i32>,
                       stdout: String,
                       stderr: String,
                       truncated: bool,
                       error_message: Option<String>| HostResult {
        target_index,
        host_id: target.display_id(),
        host_label: target.display_label(),
        is_prod: target.is_prod,
        status,
        exit_code,
        stdout,
        stderr,
        truncated,
        duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        error_message,
    };

    if !crate::enterprise_policy::current().allow_ssh {
        return make_result(
            HostStatus::PolicyDisallowed,
            None,
            String::new(),
            String::new(),
            false,
            Some(crate::i18n::text("msg.c1412715ab2ece66").into()),
        );
    }
    if cancel.load(Ordering::Acquire) {
        return make_result(
            HostStatus::Cancelled,
            None,
            String::new(),
            String::new(),
            false,
            None,
        );
    }

    let host = target.key.host.as_str();
    let user = target.key.user.as_str();
    if host.is_empty() || user.is_empty() {
        return make_result(
            HostStatus::ConnectFailed,
            None,
            String::new(),
            String::new(),
            false,
            Some(crate::i18n::text("msg.3c68d1e9c6e9001d").into()),
        );
    }

    let deadline = Instant::now() + timeout;
    let mut target_profile = target.profile.clone();
    if target_profile.port == 0 {
        target_profile.port = target.key.port;
    }

    let mut blocked_by_batch_rejection = false;
    let mut tried_target_password = false;
    let connected = connect_authenticated_ssh2_session(
        &target_profile,
        deadline,
        password,
        passphrase,
        transport,
        cancel,
        || {
            if let (Some(nkey), Some(rejected)) = (named_password_key, rejected_named_keys) {
                let guard = rejected.lock().unwrap_or_else(|e| e.into_inner());
                if guard.contains(nkey) {
                    blocked_by_batch_rejection = true;
                    return false;
                }
            }
            true
        },
        &mut tried_target_password,
    );

    let connected = match connected {
        Ok(conn) => conn,
        Err((status, error_message)) => {
            if status == HostStatus::AuthFailed
                && tried_target_password
                && !blocked_by_batch_rejection
            {
                if let (Some(nkey), Some(rejected)) = (named_password_key, rejected_named_keys) {
                    if password.is_some_and(|p| !p.is_empty()) {
                        let mut guard = rejected.lock().unwrap_or_else(|e| e.into_inner());
                        guard.insert(nkey.to_owned());
                    }
                }
            }
            return make_result(status, None, String::new(), String::new(), false, error_message);
        }
    };
    let session = &connected.session;

    let mut channel = match session.channel_session() {
        Ok(channel) => channel,
        Err(error) => {
            return make_result(
                HostStatus::ExecFailed,
                None,
                String::new(),
                String::new(),
                false,
                Some(error.to_string()),
            );
        }
    };
    if let Err(error) = channel.exec(command) {
        return make_result(
            HostStatus::ExecFailed,
            None,
            String::new(),
            String::new(),
            false,
            Some(error.to_string()),
        );
    }
    let _ = channel.send_eof();

    session.set_blocking(false);
    let mut out_head = Vec::new();
    let mut out_tail = VecDeque::new();
    let mut out_dropped = 0usize;
    let mut err_head = Vec::new();
    let mut err_tail = VecDeque::new();
    let mut err_dropped = 0usize;
    let mut buf = [0u8; 4096];

    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = channel.close();
            let (stdout, out_trunc) = finish_capped_ring(out_head, out_tail, out_dropped);
            let (stderr, err_trunc) = finish_capped_ring(err_head, err_tail, err_dropped);
            return make_result(
                HostStatus::Cancelled,
                None,
                stdout,
                stderr,
                out_trunc || err_trunc,
                None,
            );
        }
        if Instant::now() >= deadline {
            let _ = channel.close();
            let (stdout, out_trunc) = finish_capped_ring(out_head, out_tail, out_dropped);
            let (stderr, err_trunc) = finish_capped_ring(err_head, err_tail, err_dropped);
            return make_result(
                HostStatus::TimedOut,
                None,
                stdout,
                stderr,
                out_trunc || err_trunc,
                Some(crate::i18n::text("msg.d99c7b14d9b547b8").into()),
            );
        }
        let mut progressed = false;
        match channel.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => {
                out_dropped += push_capped_ring(&mut out_head, &mut out_tail, &buf[..n], MAX_OUTPUT_BYTES);
                progressed = true;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                let _ = channel.close();
                let (stdout, out_trunc) = finish_capped_ring(out_head, out_tail, out_dropped);
                let (stderr, err_trunc) = finish_capped_ring(err_head, err_tail, err_dropped);
                return make_result(
                    HostStatus::ConnectFailed,
                    None,
                    stdout,
                    stderr,
                    out_trunc || err_trunc,
                    Some(format!("SSH stdout read error: {error}")),
                );
            }
        }
        match channel.stderr().read(&mut buf) {
            Ok(0) => {}
            Ok(n) => {
                err_dropped += push_capped_ring(&mut err_head, &mut err_tail, &buf[..n], MAX_OUTPUT_BYTES);
                progressed = true;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                let _ = channel.close();
                let (stdout, out_trunc) = finish_capped_ring(out_head, out_tail, out_dropped);
                let (stderr, err_trunc) = finish_capped_ring(err_head, err_tail, err_dropped);
                return make_result(
                    HostStatus::ConnectFailed,
                    None,
                    stdout,
                    stderr,
                    out_trunc || err_trunc,
                    Some(format!("SSH stderr read error: {error}")),
                );
            }
        }
        if channel.eof() {
            break;
        }
        if !progressed {
            thread::sleep(Duration::from_millis(15));
        }
    }

    let close_budget = deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_secs(3));
    let close_deadline = Instant::now() + close_budget;
    wait_close_bounded(&mut channel, close_deadline, cancel);
    let exit_code = channel.exit_status().ok();
    let (stdout, out_trunc) = finish_capped_ring(out_head, out_tail, out_dropped);
    let (stderr, err_trunc) = finish_capped_ring(err_head, err_tail, err_dropped);
    let status = if exit_code == Some(0) {
        HostStatus::Ok
    } else {
        HostStatus::NonZeroExit
    };
    make_result(status, exit_code, stdout, stderr, out_trunc || err_trunc, None)
}

fn wait_close_bounded(channel: &mut ssh2::Channel, deadline: Instant, cancel: &AtomicBool) {
    wait_close_bounded_with(deadline, cancel, || match channel.wait_close() {
        Ok(()) => Ok(true),
        Err(err) if err.code() == ssh2::ErrorCode::Session(-37) => Ok(false),
        Err(_) => Ok(true),
    });
}

fn wait_close_bounded_with(
    deadline: Instant,
    cancel: &AtomicBool,
    mut step: impl FnMut() -> std::result::Result<bool, ()>,
) {
    while Instant::now() < deadline && !cancel.load(Ordering::Acquire) {
        match step() {
            Ok(true) | Err(()) => break,
            Ok(false) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

pub struct BatchHandle {
    pub receiver: Receiver<HostResult>,
    pub cancel: Arc<AtomicBool>,
}

pub fn spawn_batch_with_context(
    plan: &RunPlan,
    target_indices: Vec<usize>,
    passwords: HashMap<String, Zeroizing<String>>,
    passphrases: HashMap<String, Zeroizing<String>>,
    mut transport: TransportContext,
) -> BatchHandle {
    for (k, v) in &passwords {
        transport
            .hop_passwords
            .entry(k.clone())
            .or_insert_with(|| v.clone());
    }
    for (k, v) in &passphrases {
        transport
            .hop_passphrases
            .entry(k.clone())
            .or_insert_with(|| v.clone());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, receiver) = mpsc::channel();
    let wake_tx = crate::ui_widgets::WakeSender::new(tx);
    let queue = Arc::new(Mutex::new(VecDeque::from(target_indices)));
    let targets = Arc::new(plan.targets.clone());
    let target_commands: Arc<Vec<String>> = Arc::new(
        (0..plan.targets.len())
            .map(|i| plan.command_for_target(i).to_owned())
            .collect(),
    );
    let passwords = Arc::new(passwords);
    let passphrases = Arc::new(passphrases);
    let transport = Arc::new(transport);
    let timeout = Duration::from_secs(plan.timeout_secs);
    let stop_on_first_error = plan.stop_on_first_error;
    let worker_count = plan
        .concurrency
        .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY)
        .min(targets.len().max(1));
    let consecutive_auth = Arc::new(Mutex::new(0usize));
    let rejected_named_keys = Arc::new(Mutex::new(HashSet::<String>::new()));
    let worker_cancel = cancel.clone();

    for worker_idx in 0..worker_count {
        let queue = queue.clone();
        let targets = targets.clone();
        let target_commands = target_commands.clone();
        let passwords = passwords.clone();
        let passphrases = passphrases.clone();
        let transport = transport.clone();
        let wake_tx = wake_tx.clone();
        let cancel = worker_cancel.clone();
        let consecutive_auth = consecutive_auth.clone();
        let rejected_named_keys = rejected_named_keys.clone();
        let _ = thread::Builder::new()
            .name(format!("quasar-run-on-{worker_idx}"))
            .spawn(move || loop {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let next_idx = {
                    let mut guard = queue.lock().unwrap_or_else(|e| e.into_inner());
                    guard.pop_front()
                };
                let Some(idx) = next_idx else {
                    break;
                };
                let Some(target) = targets.get(idx) else {
                    continue;
                };
                let named_key = target
                    .profile
                    .credential_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(crate::vault::named_credential_key);
                let pkey = crate::vault::profile_key(&target.profile);
                let named_already_rejected = named_key.as_ref().is_some_and(|nkey| {
                    rejected_named_keys
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains(nkey)
                });
                let using_named_pwd = !named_already_rejected
                    && named_key
                        .as_ref()
                        .is_some_and(|key| passwords.get(key).is_some_and(|v| !v.is_empty()));
                let pwd = if named_already_rejected {
                    passwords.get(&pkey).map(|v| v.as_str())
                } else {
                    named_key
                        .as_ref()
                        .and_then(|key| passwords.get(key))
                        .or_else(|| passwords.get(&pkey))
                        .map(|v| v.as_str())
                };
                let pass = if named_already_rejected {
                    passphrases.get(&pkey).map(|v| v.as_str())
                } else {
                    named_key
                        .as_ref()
                        .and_then(|key| passphrases.get(key))
                        .or_else(|| passphrases.get(&pkey))
                        .map(|v| v.as_str())
                };
                let target_cmd = target_commands
                    .get(idx)
                    .map(String::as_str)
                    .unwrap_or_default();
                let result = execute_ssh_exec_with_context(
                    idx,
                    target,
                    target_cmd,
                    timeout,
                    pwd,
                    pass,
                    &transport,
                    if using_named_pwd {
                        named_key.as_deref()
                    } else {
                        None
                    },
                    Some(&rejected_named_keys),
                    &cancel,
                );
                {
                    let mut count = consecutive_auth.lock().unwrap_or_else(|e| e.into_inner());
                    if result.status == HostStatus::AuthFailed {
                        *count = count.saturating_add(1);
                        if *count >= MAX_CONSECUTIVE_AUTH_FAILURES {
                            cancel.store(true, Ordering::Release);
                        }
                    } else {
                        *count = 0;
                    }
                }
                if stop_on_first_error && !result.succeeded() {
                    cancel.store(true, Ordering::Release);
                }
                if wake_tx.send(result).is_err() {
                    break;
                }
            });
    }

    BatchHandle { receiver, cancel }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultGroup {
    pub group_id: usize,
    pub status: HostStatus,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub hosts: Vec<String>,
    pub is_baseline: bool,
}

pub fn group_results(results: &[HostResult]) -> Vec<ResultGroup> {
    let mut map: BTreeMap<(HostStatus, Option<i32>, String, String), Vec<String>> = BTreeMap::new();
    for res in results {
        let key = (
            res.status,
            res.exit_code,
            res.stdout.clone(),
            res.stderr.clone(),
        );
        map.entry(key).or_default().push(res.host_label.clone());
    }
    let mut groups: Vec<ResultGroup> = map
        .into_iter()
        .map(|((status, exit_code, stdout, stderr), mut hosts)| {
            hosts.sort();
            ResultGroup {
                group_id: 0,
                status,
                exit_code,
                stdout,
                stderr,
                hosts,
                is_baseline: false,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        b.hosts
            .len()
            .cmp(&a.hosts.len())
            .then_with(|| (b.exit_code == Some(0)).cmp(&(a.exit_code == Some(0))))
            .then_with(|| a.hosts.first().cmp(&b.hosts.first()))
    });
    for (idx, group) in groups.iter_mut().enumerate() {
        group.group_id = idx;
        group.is_baseline = idx == 0;
    }
    groups
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffTag {
    Equal,
    Delete,
    Insert,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: DiffTag,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

pub fn diff_lines(baseline: &str, other: &str) -> Vec<DiffLine> {
    let diff = TextDiff::from_lines(baseline, other);
    diff.iter_all_changes()
        .map(|change| {
            let tag = match change.tag() {
                ChangeTag::Equal => DiffTag::Equal,
                ChangeTag::Delete => DiffTag::Delete,
                ChangeTag::Insert => DiffTag::Insert,
            };
            DiffLine {
                tag,
                old_line: change.old_index().map(|i| i + 1),
                new_line: change.new_index().map(|i| i + 1),
                text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
            }
        })
        .collect()
}

pub fn combined_group_output(group: &ResultGroup) -> String {
    if group.stderr.is_empty() {
        group.stdout.clone()
    } else if group.stdout.is_empty() {
        format!("[stderr]\n{}", group.stderr)
    } else {
        format!("{}\n[stderr]\n{}", group.stdout, group.stderr)
    }
}

pub fn diff_group_against_baseline(baseline: &ResultGroup, other: &ResultGroup) -> Vec<DiffLine> {
    diff_lines(
        &combined_group_output(baseline),
        &combined_group_output(other),
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditHostSummary {
    pub host_id: String,
    pub host_label: String,
    pub is_prod: bool,
    pub status: HostStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub stdout_redacted: String,
    pub stderr_redacted: String,
    pub error_redacted: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp_utc: String,
    pub run_id: String,
    pub command_redacted: String,
    pub total_targets: usize,
    pub prod_targets: usize,
    pub deduplicated_count: usize,
    pub aborted_reason: Option<AbortReason>,
    pub results: Vec<AuditHostSummary>,
}

pub fn build_audit_entry(flow: &RunFlow) -> AuditEntry {
    let aborted_reason = match &flow.phase {
        RunPhase::Done { aborted_reason } => aborted_reason.clone(),
        _ => flow.pending_abort.clone(),
    };
    AuditEntry {
        timestamp_utc: chrono::Utc::now().to_rfc3339(),
        run_id: flow.plan.id.clone(),
        command_redacted: crate::ai_security::redact_text(&flow.plan.command),
        total_targets: flow.plan.targets.len(),
        prod_targets: flow.plan.prod_count(),
        deduplicated_count: flow.plan.deduplicated_count,
        aborted_reason,
        results: flow
            .results
            .iter()
            .map(|r| AuditHostSummary {
                host_id: r.host_id.clone(),
                host_label: r.host_label.clone(),
                is_prod: r.is_prod,
                status: r.status,
                exit_code: r.exit_code,
                duration_ms: r.duration_ms,
                stdout_redacted: crate::ai_security::redact_text(&r.stdout),
                stderr_redacted: crate::ai_security::redact_text(&r.stderr),
                error_redacted: r
                    .error_message
                    .as_deref()
                    .map(crate::ai_security::redact_text),
            })
            .collect(),
    }
}



#[allow(dead_code)]
pub fn append_audit_entry(entry: AuditEntry) -> Result<()> {
    let path = storage::path(AUDIT_FILE)?;
    append_audit_entry_at(&path, entry)
}

pub fn append_audit_entry_at(path: &std::path::Path, entry: AuditEntry) -> Result<()> {
    let mut entries: Vec<AuditEntry> = match storage::read_profile_bytes(path)? {
        None => Vec::new(),
        Some(bytes) => match serde_json::from_slice::<Vec<AuditEntry>>(&bytes) {
            Ok(existing) => existing,
            Err(_) => {
                if let Some(directory) = path.parent() {
                    std::fs::create_dir_all(directory)?;
                    let prefix = format!(
                        "{}.recovery-",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                    let mut backup = tempfile::Builder::new()
                        .prefix(&prefix)
                        .suffix(".json")
                        .tempfile_in(directory)?;
                    backup.write_all(&bytes)?;
                    backup.as_file().sync_all()?;
                    let _ = backup.keep();
                }
                Vec::new()
            }
        },
    };
    entries.push(entry);
    if entries.len() > MAX_AUDIT_ENTRIES {
        let excess = entries.len() - MAX_AUDIT_ENTRIES;
        entries.drain(0..excess);
    }
    let bytes = serde_json::to_vec_pretty(&entries)?;
    storage::write_atomic(path, &bytes, false, || Ok(()))
}

pub fn export_rows(flow: &RunFlow) -> Vec<Vec<String>> {
    let mut rows = vec![vec![
        crate::i18n::text("msg.bc490112c3f7beab").into(),
        crate::i18n::text("msg.4a6b5ae0b0efe076").into(),
        crate::i18n::text("msg.225077c6d4791e69").into(),
        crate::i18n::text("msg.38cae9c1b83b5a5b").into(),
        crate::i18n::text("msg.1f6e5a2190f2e8e0").into(),
        "stdout".into(),
        "stderr".into(),
        crate::i18n::text("msg.bf22dfeeba8b8508").into(),
    ]];
    for res in &flow.results {
        rows.push(vec![
            res.host_label.clone(),
            if res.is_prod {
                "PROD".into()
            } else {
                "NON-PROD".into()
            },
            res.status.label().into(),
            res.exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".into()),
            res.duration_ms.to_string(),
            crate::ai_security::redact_text(&res.stdout),
            crate::ai_security::redact_text(&res.stderr),
            res.error_message
                .as_deref()
                .map(crate::ai_security::redact_text)
                .unwrap_or_default(),
        ]);
    }
    rows
}

pub fn export_json(path: &Path, flow: &RunFlow) -> Result<()> {
    ensure!(
        crate::enterprise_policy::current().allow_connection_export,
        crate::i18n::text("msg.69c467057d1cf17c")
    );
    let entry = build_audit_entry(flow);
    let bytes = serde_json::to_vec_pretty(&entry)?;
    crate::export_file::write(path, &bytes)
}

pub fn export_tsv(path: &Path, flow: &RunFlow) -> Result<()> {
    ensure!(
        crate::enterprise_policy::current().allow_connection_export,
        crate::i18n::text("msg.69c467057d1cf17c")
    );
    let rows = export_rows(flow);
    let mut out = Vec::new();
    out.extend_from_slice(&[0xef, 0xbb, 0xbf]);
    for row in rows {
        for (idx, value) in row.iter().enumerate() {
            if idx > 0 {
                out.push(b'\t');
            }
            let safe = if value.starts_with(['=', '+', '-', '@', '\t', '\r', '\n'])
                || value.trim_start().starts_with(['=', '+', '-', '@'])
            {
                format!("'{value}")
            } else {
                value.clone()
            };
            let _ = write!(&mut out, "\"{}\"", safe.replace('"', "\"\""));
        }
        out.extend_from_slice(b"\r\n");
    }
    crate::export_file::write(path, &out)
}

pub fn export_xlsx(path: &Path, flow: &RunFlow) -> Result<()> {
    ensure!(
        crate::enterprise_policy::current().allow_connection_export,
        crate::i18n::text("msg.69c467057d1cf17c")
    );
    let rows = export_rows(flow);
    crate::network_xlsx::write(path, &rows)
}


