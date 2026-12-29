use anyhow::{bail, ensure, Result};
use eframe::egui;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{
    mpsc::{self, Receiver, Sender, TryRecvError},
    Arc, Mutex,
};
use std::thread::JoinHandle;
use zeroize::Zeroize;

pub const MAX_SNIPPETS: usize = 2000;
const STORAGE_FILE: &str = "snippets.json";
const SECRET_MASK: &str = "****";

#[cfg(any(test, feature = "test-support"))]
static SAVE_SERIAL: Mutex<u64> = Mutex::new(0);
#[cfg(any(test, feature = "test-support"))]
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetRisk {
    Low,
    Medium,
    High,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SnippetContext<'a> {
    pub host: Option<&'a str>,
    pub port: Option<u16>,
    pub cwd: Option<&'a str>,
    pub selection: Option<&'a str>,
    pub in_running_process_osc133c: bool,
    pub is_prod: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetParam {
    pub name: String,
    pub default: Option<String>,
    pub is_secret: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnippetEntry {
    pub id: String,
    pub title: String,
    pub description: String,
    pub folder: String,
    pub tags: Vec<String>,
    pub template: String,
    #[allow(dead_code)]
    pub auto_run: bool,
    pub secret_params: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnippetStore {
    pub entries: Vec<SnippetEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalInsertion {
    pub payload: String,
    #[allow(dead_code)]
    pub executed: bool,
    #[allow(dead_code)]
    pub risk: SnippetRisk,
    #[allow(dead_code)]
    pub requires_confirmation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetUiAction {
    Insert(TerminalInsertion),
    #[allow(dead_code)]
    ApplyCommand(String),
    ApplyPlanTemplate {
        entry_id: String,
        title: String,
        template: String,
    },
    SelectTarget(u64),
    OpenLibrary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetTargetInfo {
    pub tab_id: u64,
    pub tab_label: String,
    pub host: Option<String>,
    pub environment: String,
    pub is_prod: bool,
    pub detached: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SnippetTargetBinding {
    #[default]
    Unbound,
    Bound(SnippetTargetInfo),
    Lost {
        last_label: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetTargetChoice {
    pub tab_id: u64,
    pub label: String,
    pub host: Option<String>,
    pub environment: String,
    pub is_prod: bool,
    pub detached: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnippetUiMode {
    #[default]
    TerminalLibrary,
    RunOnHostsPicker,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmationBinding {
    pub snapshot_hash: [u8; 32],
    pub target_tab_id: Option<u64>,
    pub run_mode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSnippetSnapshot {
    pub entry_id: String,
    pub target_tab_id: Option<u64>,
    pub is_prod: bool,
    pub run_mode: bool,
    pub frozen_uuid: String,
    pub frozen_time: String,
    pub final_payload: String,
    pub masked_preview: String,
    pub risk: SnippetRisk,
    pub requires_confirmation: bool,
    pub executed: bool,
    pub snapshot_hash: [u8; 32],
}

impl ResolvedSnippetSnapshot {
    pub fn to_terminal_insertion(&self) -> TerminalInsertion {
        TerminalInsertion {
            payload: self.final_payload.clone(),
            executed: self.executed,
            risk: self.risk,
            requires_confirmation: self.requires_confirmation,
        }
    }

    pub fn confirmation_binding(&self) -> ConfirmationBinding {
        ConfirmationBinding {
            snapshot_hash: self.snapshot_hash,
            target_tab_id: self.target_tab_id,
            run_mode: self.run_mode,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateResolveError {
    MissingVariables(Vec<String>),
    SecretNotAllowed,
    SecretDefaultForbidden,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SnippetLoadState {
    #[default]
    Loaded,
    NotFound,
    LoadError(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnippetStoreLoadResult {
    pub store: SnippetStore,
    pub state: SnippetLoadState,
    pub disk_sha256: Option<[u8; 32]>,
}

enum SnippetSaveJob {
    Save {
        revision: u64,
        snapshot: SnippetStore,
        expected_disk_sha256: Option<[u8; 32]>,
    },
}

enum SnippetSaveReply {
    Saved {
        revision: u64,
        new_disk_sha256: Option<[u8; 32]>,
    },
    Conflict,
    Failed {
        revision: u64,
        error: String,
    },
}

struct SnippetSaveWorker {
    send: Sender<SnippetSaveJob>,
    receive: Receiver<SnippetSaveReply>,
    worker: Option<JoinHandle<()>>,
}

impl SnippetSaveWorker {
    fn start(
        path: PathBuf,
        repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
    ) -> Result<Self> {
        let (send, requests) = mpsc::channel::<SnippetSaveJob>();
        let (results, receive) = mpsc::channel::<SnippetSaveReply>();
        let worker = std::thread::Builder::new()
            .name("quasar-snippets-controller".into())
            .spawn(move || {
                let mut tracked_disk_sha: Option<Option<[u8; 32]>> = None;
                while let Ok(mut job) = requests.recv() {
                    while let Ok(newer) = requests.try_recv() {
                        job = newer;
                    }
                    let SnippetSaveJob::Save {
                        revision,
                        snapshot,
                        expected_disk_sha256,
                    } = job;
                    let expected = tracked_disk_sha.unwrap_or(expected_disk_sha256);
                    let reply = save_snippets_checked_at(&path, revision, &snapshot, expected);
                    if let SnippetSaveReply::Saved {
                        new_disk_sha256, ..
                    } = &reply
                    {
                        tracked_disk_sha = Some(*new_disk_sha256);
                    }
                    let done = results.send(reply).is_err();
                    if let Ok(guard) = repaint_ctx.lock() {
                        if let Some(ctx) = guard.as_ref() {
                            ctx.request_repaint();
                        }
                    }
                    crate::ui_widgets::wake_ui();
                    if done {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            worker: Some(worker),
        })
    }
}

impl Drop for SnippetSaveWorker {
    fn drop(&mut self) {
        let (replacement, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct SnippetStoreController {
    pub store: SnippetStore,
    pub revision: u64,
    pub saved_revision: u64,
    pub load_state: SnippetLoadState,
    pub dirty: bool,
    pub save_in_flight: bool,
    pub save_error: Option<String>,
    pub conflict_detected: bool,
    disk_sha256: Option<[u8; 32]>,
    storage_path: Option<PathBuf>,
    load_rx: Option<Receiver<SnippetStoreLoadResult>>,
    worker: Option<SnippetSaveWorker>,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl Default for SnippetStoreController {
    fn default() -> Self {
        Self {
            store: SnippetStore::default(),
            revision: 0,
            saved_revision: 0,
            load_state: SnippetLoadState::NotFound,
            dirty: false,
            save_in_flight: false,
            save_error: None,
            conflict_detected: false,
            disk_sha256: None,
            storage_path: None,
            load_rx: None,
            worker: None,
            repaint_ctx: Arc::new(Mutex::new(None)),
        }
    }
}

#[derive(Default)]
pub struct SnippetLibraryUi {
    pub search: String,
    pub selected_id: Option<String>,
    pub param_values: BTreeMap<String, String>,
    pub confirm_high_risk: bool,
    pub high_risk_run_mode: bool,
    pub editor_open: bool,
    pub draft: SnippetEntry,
    pub error: String,
    pub draft_tags: String,
    pub confirm_delete_id: Option<String>,
    pub store_dirty: bool,
    pub save_error: Option<String>,
    pub save_in_flight: bool,
    pub save_rx: Option<Receiver<std::result::Result<(), String>>>,
    pub repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
    target_binding: SnippetTargetBinding,
    active_ephemeral: Option<(String, String, String)>,
    confirmed_binding: Option<ConfirmationBinding>,
}

pub fn is_builtin_var(name: &str) -> bool {
    matches!(
        name,
        "connection.host"
            | "connection.port"
            | "terminal.cwd"
            | "terminal.selection"
            | "time"
            | "uuid"
    )
}

pub fn is_secret_param_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.starts_with("secret.") || lower.starts_with("vault.") {
        return true;
    }
    const MARKERS: &[&str] = &[
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "passphrase",
        "credential",
    ];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

fn generate_uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

enum TemplateSegment<'a> {
    Literal(&'a str),
    EscapedVar(&'a str),
    Param {
        name: &'a str,
        default: Option<&'a str>,
    },
}

fn tokenize_template(template: &str) -> Vec<TemplateSegment<'_>> {
    let mut segments = Vec::new();
    let bytes = template.as_bytes();
    let mut i = 0;
    let mut lit_start = 0;

    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 2 < bytes.len()
            && bytes[i + 1] == b'$'
            && bytes[i + 2] == b'{'
        {
            if let Some(close_rel) = template[i + 3..].find('}') {
                if lit_start < i {
                    segments.push(TemplateSegment::Literal(&template[lit_start..i]));
                }
                let end = i + 3 + close_rel + 1;
                segments.push(TemplateSegment::EscapedVar(&template[i + 1..end]));
                i = end;
                lit_start = i;
                continue;
            }
        }
        if bytes[i] == b'$'
            && i + 2 < bytes.len()
            && bytes[i + 1] == b'$'
            && bytes[i + 2] == b'{'
        {
            if let Some(close_rel) = template[i + 3..].find('}') {
                if lit_start < i {
                    segments.push(TemplateSegment::Literal(&template[lit_start..i]));
                }
                let end = i + 3 + close_rel + 1;
                segments.push(TemplateSegment::EscapedVar(&template[i + 1..end]));
                i = end;
                lit_start = i;
                continue;
            }
        }
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            if let Some(close_rel) = template[i + 2..].find('}') {
                let inner = &template[i + 2..i + 2 + close_rel];
                let (raw_name, raw_default) = match inner.split_once(':') {
                    Some((name, default)) => (name.trim(), Some(default)),
                    None => (inner.trim(), None),
                };
                if !raw_name.is_empty() {
                    if lit_start < i {
                        segments.push(TemplateSegment::Literal(&template[lit_start..i]));
                    }
                    segments.push(TemplateSegment::Param {
                        name: raw_name,
                        default: raw_default,
                    });
                    i = i + 2 + close_rel + 1;
                    lit_start = i;
                    continue;
                }
            }
        }
        i += 1;
    }

    if lit_start < bytes.len() {
        segments.push(TemplateSegment::Literal(&template[lit_start..]));
    }
    segments
}

pub fn parse_template_params(template: &str) -> Vec<SnippetParam> {
    let mut params: Vec<SnippetParam> = Vec::new();
    let mut index_by_name: BTreeMap<String, usize> = BTreeMap::new();

    for segment in tokenize_template(template) {
        if let TemplateSegment::Param { name, default } = segment {
            if is_builtin_var(name) {
                continue;
            }
            if let Some(&idx) = index_by_name.get(name) {
                if params[idx].default.is_none() {
                    params[idx].default = default.map(str::to_owned);
                }
            } else {
                let idx = params.len();
                index_by_name.insert(name.to_owned(), idx);
                params.push(SnippetParam {
                    name: name.to_owned(),
                    default: default.map(str::to_owned),
                    is_secret: is_secret_param_name(name),
                });
            }
        }
    }

    params
}

pub fn classify_snippet_risk(rendered: &str) -> SnippetRisk {
    let normalized = rendered
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();

    let high_patterns = [
        "rm -rf",
        "rm -fr",
        "rm -r -f",
        "rm -f -r",
        "kubectl delete",
        "systemctl stop",
        "systemctl disable",
        "mkfs",
        "dd of=",
        "wipefs",
        "shutdown",
        "poweroff",
        "reboot",
        "drop database",
        "drop table",
        "truncate table",
        "chmod -r 777",
        ":(){ :|:& };:",
        "> /dev/sd",
        "> /dev/nvme",
    ];
    if high_patterns.iter().any(|p| normalized.contains(p)) {
        return SnippetRisk::High;
    }
    if (normalized.contains("dd ") && normalized.contains(" of="))
        || ((normalized.contains("curl ") || normalized.contains("wget "))
            && (normalized.contains("| sh") || normalized.contains("| bash")))
    {
        return SnippetRisk::High;
    }

    let medium_patterns = [
        "sudo ",
        "systemctl restart",
        "systemctl reload",
        "kubectl apply",
        "kubectl patch",
        "kubectl scale",
        "docker rm",
        "docker stop",
        "kill -9",
        "pkill ",
        "iptables ",
        "ufw ",
        "chmod ",
        "chown ",
        "rm ",
        "mv ",
    ];
    if medium_patterns.iter().any(|p| normalized.contains(p)) {
        return SnippetRisk::Medium;
    }

    SnippetRisk::Low
}

fn hash_bytes_opt(bytes: Option<&[u8]>) -> Option<[u8; 32]> {
    bytes.map(|data| {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    })
}

fn lock_snippets_file(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension("json.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))?;
    Ok(lock)
}

fn save_snippets_checked_at(
    path: &Path,
    revision: u64,
    snapshot: &SnippetStore,
    expected_disk_sha256: Option<[u8; 32]>,
) -> SnippetSaveReply {
    if snapshot.entries.len() > MAX_SNIPPETS {
        return SnippetSaveReply::Failed {
            revision,
            error: crate::i18n::text("msg.339ba1a806181b8c").to_owned(),
        };
    }
    for entry in &snapshot.entries {
        if let Err(err) = entry.validate_for_storage() {
            return SnippetSaveReply::Failed {
                revision,
                error: err.to_string(),
            };
        }
    }
    let _lock = match lock_snippets_file(path) {
        Ok(lock) => lock,
        Err(err) => {
            return SnippetSaveReply::Failed {
                revision,
                error: format!("{err:#}"),
            };
        }
    };
    let current_bytes = match crate::storage::read_profile_bytes(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            return SnippetSaveReply::Failed {
                revision,
                error: format!("{err:#}"),
            };
        }
    };
    let current_sha = hash_bytes_opt(current_bytes.as_deref());
    if current_sha != expected_disk_sha256 {
        return SnippetSaveReply::Conflict;
    }
    let bytes = match serde_json::to_vec_pretty(snapshot) {
        Ok(bytes) => bytes,
        Err(err) => {
            return SnippetSaveReply::Failed {
                revision,
                error: err.to_string(),
            };
        }
    };
    if let Err(err) = crate::storage::write_atomic(path, &bytes, false, || Ok(())) {
        return SnippetSaveReply::Failed {
            revision,
            error: format!("{err:#}"),
        };
    }
    SnippetSaveReply::Saved {
        revision,
        new_disk_sha256: hash_bytes_opt(Some(&bytes)),
    }
}

pub fn has_template_variables(template: &str) -> bool {
    tokenize_template(template)
        .iter()
        .any(|seg| matches!(seg, TemplateSegment::Param { .. }))
}

pub fn substitute_custom_params_preserving_builtins(
    template: &str,
    declared_secrets: &BTreeSet<&str>,
    values: &BTreeMap<String, String>,
) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let parsed_defaults: BTreeMap<String, String> = parse_template_params(template)
        .into_iter()
        .filter_map(|p| p.default.map(|d| (p.name, d)))
        .collect();
    for segment in tokenize_template(template) {
        match segment {
            TemplateSegment::Literal(lit) => out.push_str(lit),
            TemplateSegment::EscapedVar(raw) => {
                out.push('$');
                out.push_str(raw);
            }
            TemplateSegment::Param { name, default } => {
                if is_builtin_var(name) {
                    out.push_str("${");
                    out.push_str(name);
                    if let Some(def) = default {
                        out.push(':');
                        out.push_str(def);
                    }
                    out.push('}');
                } else {
                    let secret = declared_secrets.contains(name) || is_secret_param_name(name);
                    if secret {
                        if default.is_some_and(|d| !d.is_empty()) {
                            bail!("{}", crate::i18n::text("msg.4d0a7c53770a9eb2"));
                        }
                        bail!("{}", crate::i18n::text("msg.a1b679f588d10883"));
                    }
                    if let Some(val) = values.get(name).filter(|v| !v.is_empty()) {
                        out.push_str(val);
                    } else if let Some(def) = default.filter(|d| !d.is_empty()) {
                        out.push_str(def);
                    } else if let Some(def) = parsed_defaults.get(name).filter(|d| !d.is_empty()) {
                        out.push_str(def);
                    } else {
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
            }
        }
    }
    Ok(out)
}

pub fn render_template_strict(
    template: &str,
    declared_secrets: &BTreeSet<&str>,
    values: &BTreeMap<String, String>,
    ctx: &SnippetContext<'_>,
    frozen_uuid: &str,
    frozen_time: &str,
) -> std::result::Result<String, TemplateResolveError> {
    let mut out = String::with_capacity(template.len());
    let mut missing: Vec<String> = Vec::new();
    let parsed_defaults: BTreeMap<String, String> = parse_template_params(template)
        .into_iter()
        .filter_map(|p| p.default.map(|d| (p.name, d)))
        .collect();
    let mut record_missing = |name: &str| {
        if !missing.iter().any(|existing| existing == name) {
            missing.push(name.to_owned());
        }
    };

    for segment in tokenize_template(template) {
        match segment {
            TemplateSegment::Literal(lit) => out.push_str(lit),
            TemplateSegment::EscapedVar(raw) => out.push_str(raw),
            TemplateSegment::Param { name, default } => match name {
                "connection.host" => match ctx.host.map(str::trim).filter(|h| !h.is_empty()) {
                    Some(host) => out.push_str(host),
                    None => record_missing("connection.host"),
                },
                "connection.port" => match ctx.port.filter(|&p| p > 0) {
                    Some(port) => out.push_str(&port.to_string()),
                    None => record_missing("connection.port"),
                },
                "terminal.cwd" => match ctx.cwd.map(str::trim).filter(|c| !c.is_empty()) {
                    Some(cwd) => out.push_str(cwd),
                    None => record_missing("terminal.cwd"),
                },
                "terminal.selection" => match ctx.selection.filter(|s| !s.is_empty()) {
                    Some(sel) => out.push_str(sel),
                    None => record_missing("terminal.selection"),
                },
                "time" => out.push_str(frozen_time),
                "uuid" => out.push_str(frozen_uuid),
                _ => {
                    let secret = declared_secrets.contains(name) || is_secret_param_name(name);
                    if secret {
                        if default.is_some_and(|d| !d.is_empty()) {
                            return Err(TemplateResolveError::SecretDefaultForbidden);
                        }
                        if !ctx.in_running_process_osc133c {
                            return Err(TemplateResolveError::SecretNotAllowed);
                        }
                        match values.get(name).filter(|v| !v.is_empty()) {
                            Some(val) => out.push_str(val),
                            None => record_missing(name),
                        }
                    } else if let Some(val) = values.get(name).filter(|v| !v.is_empty()) {
                        out.push_str(val);
                    } else if let Some(def) = default.filter(|d| !d.is_empty()) {
                        out.push_str(def);
                    } else if let Some(def) = parsed_defaults.get(name).filter(|d| !d.is_empty()) {
                        out.push_str(def);
                    } else {
                        record_missing(name);
                    }
                }
            },
        }
    }

    if !missing.is_empty() {
        return Err(TemplateResolveError::MissingVariables(missing));
    }

    if ctx.is_prod {
        while out.ends_with('\n') || out.ends_with('\r') {
            out.pop();
        }
    }
    Ok(out)
}

pub fn new_ephemeral_tokens() -> (String, String) {
    (generate_uuid_v4(), chrono::Utc::now().to_rfc3339())
}

fn risk_rank(risk: SnippetRisk) -> u8 {
    match risk {
        SnippetRisk::Low => 0,
        SnippetRisk::Medium => 1,
        SnippetRisk::High => 2,
    }
}

fn max_risk(a: SnippetRisk, b: SnippetRisk) -> SnippetRisk {
    if risk_rank(a) >= risk_rank(b) {
        a
    } else {
        b
    }
}

pub fn resolve_snippet_snapshot(
    entry: &SnippetEntry,
    values: &BTreeMap<String, String>,
    ctx: &SnippetContext<'_>,
    run: bool,
    target_tab_id: Option<u64>,
    frozen_uuid: &str,
    frozen_time: &str,
) -> Result<ResolvedSnippetSnapshot> {
    let declared_secrets: BTreeSet<&str> =
        entry.secret_params.iter().map(String::as_str).collect();
    let parsed_defaults: BTreeMap<String, String> = parse_template_params(&entry.template)
        .into_iter()
        .filter_map(|p| p.default.map(|d| (p.name, d)))
        .collect();

    let mut raw_final = String::with_capacity(entry.template.len());
    let mut raw_masked = String::with_capacity(entry.template.len());

    for segment in tokenize_template(&entry.template) {
        match segment {
            TemplateSegment::Literal(lit) => {
                raw_final.push_str(lit);
                raw_masked.push_str(lit);
            }
            TemplateSegment::EscapedVar(raw) => {
                raw_final.push_str(raw);
                raw_masked.push_str(raw);
            }
            TemplateSegment::Param { name, default } => match name {
                "connection.host" => {
                    let v = ctx.host.unwrap_or("");
                    raw_final.push_str(v);
                    raw_masked.push_str(v);
                }
                "connection.port" => {
                    if let Some(port) = ctx.port {
                        let s = port.to_string();
                        raw_final.push_str(&s);
                        raw_masked.push_str(&s);
                    }
                }
                "terminal.cwd" => {
                    let v = ctx.cwd.unwrap_or("");
                    raw_final.push_str(v);
                    raw_masked.push_str(v);
                }
                "terminal.selection" => {
                    let v = ctx.selection.unwrap_or("");
                    raw_final.push_str(v);
                    raw_masked.push_str(v);
                }
                "time" => {
                    raw_final.push_str(frozen_time);
                    raw_masked.push_str(frozen_time);
                }
                "uuid" => {
                    raw_final.push_str(frozen_uuid);
                    raw_masked.push_str(frozen_uuid);
                }
                _ => {
                    let secret = declared_secrets.contains(name) || is_secret_param_name(name);
                    if secret {
                        if default.is_some_and(|d| !d.is_empty()) {
                            bail!("{}", crate::i18n::text("msg.4d0a7c53770a9eb2"));
                        }
                        if !ctx.in_running_process_osc133c {
                            bail!("{}", crate::i18n::text("msg.a1b679f588d10883"));
                        }
                    }
                    if let Some(val) = values.get(name) {
                        raw_final.push_str(val);
                        if secret {
                            if !val.is_empty() {
                                raw_masked.push_str(SECRET_MASK);
                            }
                        } else {
                            raw_masked.push_str(val);
                        }
                    } else if let Some(def) = default {
                        raw_final.push_str(def);
                        raw_masked.push_str(def);
                    } else if let Some(def) = parsed_defaults.get(name) {
                        raw_final.push_str(def);
                        raw_masked.push_str(def);
                    }
                }
            },
        }
    }

    let trimmed_final = raw_final.trim_end_matches(['\r', '\n']);
    let trimmed_masked = raw_masked.trim_end_matches(['\r', '\n']);
    let effective_run = run && !ctx.is_prod;

    let (final_payload, masked_preview, executed) = if ctx.is_prod {
        (
            crate::paste_guard::strip_newlines_and_hidden(trimmed_final),
            crate::paste_guard::strip_newlines_and_hidden(trimmed_masked),
            false,
        )
    } else if effective_run {
        let mut with_nl = trimmed_final.to_owned();
        with_nl.push('\n');
        (with_nl, trimmed_masked.to_owned(), true)
    } else {
        (trimmed_final.to_owned(), trimmed_masked.to_owned(), false)
    };

    let risk = max_risk(
        classify_snippet_risk(&raw_final),
        classify_snippet_risk(&final_payload),
    );

    let mut hasher = Sha256::new();
    hasher.update(entry.id.as_bytes());
    hasher.update(b"\0");
    hasher.update(target_tab_id.unwrap_or(0).to_le_bytes());
    hasher.update([u8::from(ctx.is_prod), u8::from(effective_run)]);
    hasher.update(final_payload.as_bytes());
    let digest = hasher.finalize();
    let mut snapshot_hash = [0u8; 32];
    snapshot_hash.copy_from_slice(&digest);

    Ok(ResolvedSnippetSnapshot {
        entry_id: entry.id.clone(),
        target_tab_id,
        is_prod: ctx.is_prod,
        run_mode: effective_run,
        frozen_uuid: frozen_uuid.to_owned(),
        frozen_time: frozen_time.to_owned(),
        final_payload,
        masked_preview,
        risk,
        requires_confirmation: risk == SnippetRisk::High,
        executed,
        snapshot_hash,
    })
}

fn render_template_internal(
    template: &str,
    declared_secrets: &BTreeSet<&str>,
    values: &BTreeMap<String, String>,
    ctx: &SnippetContext<'_>,
    mask_secrets: bool,
) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut uuid_cache: Option<String> = None;
    let mut time_cache: Option<String> = None;
    let parsed_defaults: BTreeMap<String, String> = parse_template_params(template)
        .into_iter()
        .filter_map(|p| p.default.map(|d| (p.name, d)))
        .collect();

    for segment in tokenize_template(template) {
        match segment {
            TemplateSegment::Literal(lit) => out.push_str(lit),
            TemplateSegment::EscapedVar(raw) => out.push_str(raw),
            TemplateSegment::Param { name, default } => match name {
                "connection.host" => out.push_str(ctx.host.unwrap_or("")),
                "connection.port" => {
                    if let Some(port) = ctx.port {
                        out.push_str(&port.to_string());
                    }
                }
                "terminal.cwd" => out.push_str(ctx.cwd.unwrap_or("")),
                "terminal.selection" => out.push_str(ctx.selection.unwrap_or("")),
                "time" => {
                    let value = time_cache.get_or_insert_with(|| chrono::Utc::now().to_rfc3339());
                    out.push_str(value);
                }
                "uuid" => {
                    let value = uuid_cache.get_or_insert_with(generate_uuid_v4);
                    out.push_str(value);
                }
                _ => {
                    let secret = declared_secrets.contains(name) || is_secret_param_name(name);
                    if secret {
                        if default.is_some_and(|d| !d.is_empty()) {
                            bail!("{}", crate::i18n::text("msg.4d0a7c53770a9eb2"));
                        }
                        if !ctx.in_running_process_osc133c {
                            bail!("{}", crate::i18n::text("msg.a1b679f588d10883"));
                        }
                    }
                    if secret && mask_secrets {
                        if values.get(name).is_some_and(|val| !val.is_empty()) {
                            out.push_str(SECRET_MASK);
                        }
                    } else if let Some(val) = values.get(name) {
                        out.push_str(val);
                    } else if let Some(def) = default {
                        out.push_str(def);
                    } else if let Some(def) = parsed_defaults.get(name) {
                        out.push_str(def);
                    }
                }
            },
        }
    }

    if ctx.is_prod {
        while out.ends_with('\n') || out.ends_with('\r') {
            out.pop();
        }
    }

    Ok(out)
}

pub fn render_snippet(
    template: &str,
    values: &BTreeMap<String, String>,
    ctx: &SnippetContext<'_>,
) -> Result<String> {
    let empty = BTreeSet::new();
    render_template_internal(template, &empty, values, ctx, false)
}

pub fn render_snippet_entry(
    entry: &SnippetEntry,
    values: &BTreeMap<String, String>,
    ctx: &SnippetContext<'_>,
) -> Result<String> {
    let declared_secrets: BTreeSet<&str> =
        entry.secret_params.iter().map(String::as_str).collect();
    render_template_internal(&entry.template, &declared_secrets, values, ctx, false)
}

#[cfg(any(test, feature = "test-support"))]
pub fn render_snippet_preview(
    entry: &SnippetEntry,
    values: &BTreeMap<String, String>,
    ctx: &SnippetContext<'_>,
) -> Result<String> {
    let declared_secrets: BTreeSet<&str> =
        entry.secret_params.iter().map(String::as_str).collect();
    render_template_internal(&entry.template, &declared_secrets, values, ctx, true)
}

pub fn prepare_terminal_insertion(
    rendered: &str,
    run: bool,
    ctx: &SnippetContext<'_>,
) -> TerminalInsertion {
    let risk = classify_snippet_risk(rendered);
    let trimmed = rendered.trim_end_matches(['\r', '\n']);
    let (payload, executed) = if ctx.is_prod {
        let safe = crate::paste_guard::strip_newlines_and_hidden(trimmed);
        (safe, false)
    } else if run {
        let mut with_nl = trimmed.to_owned();
        with_nl.push('\n');
        (with_nl, true)
    } else {
        (trimmed.to_owned(), false)
    };
    TerminalInsertion {
        payload,
        executed,
        risk,
        requires_confirmation: risk == SnippetRisk::High,
    }
}

impl SnippetEntry {
    pub fn validate_for_storage(&self) -> Result<()> {
        ensure!(
            !self.title.trim().is_empty(),
            "{}",
            crate::i18n::text("msg.af548e9e9a2ad5c3")
        );
        ensure!(
            !self.template.trim().is_empty(),
            "{}",
            crate::i18n::text("msg.297aa41ea71ea0a4")
        );
        let declared_secrets: BTreeSet<&str> =
            self.secret_params.iter().map(String::as_str).collect();
        for segment in tokenize_template(&self.template) {
            if let TemplateSegment::Param { name, default } = segment {
                if (declared_secrets.contains(name) || is_secret_param_name(name))
                    && default.is_some_and(|d| !d.is_empty())
                {
                    bail!("{}", crate::i18n::text("msg.4d0a7c53770a9eb2"));
                }
            }
        }
        Ok(())
    }

    pub fn has_secret_params(&self) -> bool {
        if !self.secret_params.is_empty() {
            return true;
        }
        parse_template_params(&self.template)
            .iter()
            .any(|param| param.is_secret)
    }
}

impl SnippetStore {
    pub fn load_detailed_from_path(path: &Path) -> SnippetStoreLoadResult {
        match crate::storage::read_profile_bytes(path) {
            Ok(None) => SnippetStoreLoadResult {
                store: Self::default(),
                state: SnippetLoadState::NotFound,
                disk_sha256: None,
            },
            Ok(Some(bytes)) => {
                let disk_sha256 = hash_bytes_opt(Some(&bytes));
                match serde_json::from_slice::<Self>(&bytes) {
                    Ok(mut store) => {
                        if store.entries.len() > MAX_SNIPPETS {
                            store.entries.truncate(MAX_SNIPPETS);
                        }
                        SnippetStoreLoadResult {
                            store,
                            state: SnippetLoadState::Loaded,
                            disk_sha256,
                        }
                    }
                    Err(err) => SnippetStoreLoadResult {
                        store: Self::default(),
                        state: SnippetLoadState::LoadError(err.to_string()),
                        disk_sha256,
                    },
                }
            }
            Err(err) => SnippetStoreLoadResult {
                store: Self::default(),
                state: SnippetLoadState::LoadError(format!("{err:#}")),
                disk_sha256: None,
            },
        }
    }

    pub fn load_detailed() -> SnippetStoreLoadResult {
        match crate::storage::path(STORAGE_FILE) {
            Ok(path) => Self::load_detailed_from_path(&path),
            Err(err) => SnippetStoreLoadResult {
                store: Self::default(),
                state: SnippetLoadState::LoadError(format!("{err:#}")),
                disk_sha256: None,
            },
        }
    }

    pub fn recover_corrupt_with_backup_at(path: &Path) -> Result<(Option<PathBuf>, Option<[u8; 32]>)> {
        let _lock = lock_snippets_file(path)?;
        let directory = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.d15507d58d8a0ddf")))?;
        std::fs::create_dir_all(directory)?;
        let old = crate::storage::read_profile_bytes(path)?;
        let backup = if let Some(bytes) = old {
            let prefix = format!(
                "{}.recovery-",
                path.file_name().unwrap_or_default().to_string_lossy()
            );
            let mut file = tempfile::Builder::new()
                .prefix(&prefix)
                .suffix(".json")
                .tempfile_in(directory)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            Some(file.keep().map_err(|e| e.error)?.1)
        } else {
            None
        };
        let empty = Self::default();
        let bytes = serde_json::to_vec_pretty(&empty)?;
        crate::storage::write_atomic(path, &bytes, false, || Ok(()))?;
        Ok((backup, hash_bytes_opt(Some(&bytes))))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn save(&self) -> Result<()> {
        ensure!(
            self.entries.len() <= MAX_SNIPPETS,
            "{}",
            crate::i18n::text("msg.339ba1a806181b8c")
        );
        for entry in &self.entries {
            entry.validate_for_storage()?;
        }
        crate::storage::save(STORAGE_FILE, self)
    }

    #[allow(dead_code)]
    pub fn snippets(&self) -> &[SnippetEntry] {
        &self.entries
    }

    pub fn upsert(&mut self, mut entry: SnippetEntry) -> Result<()> {
        entry.validate_for_storage()?;
        if entry.id.trim().is_empty() {
            entry.id = generate_uuid_v4();
        }
        if let Some(existing) = self.entries.iter_mut().find(|item| item.id == entry.id) {
            *existing = entry;
            return Ok(());
        }
        ensure!(
            self.entries.len() < MAX_SNIPPETS,
            "{}",
            crate::i18n::text("msg.339ba1a806181b8c")
        );
        self.entries.push(entry);
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        self.entries.len() != before
    }

    pub fn search(&self, query: &str) -> Vec<&SnippetEntry> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|entry| {
                entry.title.to_ascii_lowercase().contains(&needle)
                    || entry.description.to_ascii_lowercase().contains(&needle)
                    || entry.folder.to_ascii_lowercase().contains(&needle)
                    || entry.template.to_ascii_lowercase().contains(&needle)
                    || entry
                        .tags
                        .iter()
                        .any(|tag| tag.to_ascii_lowercase().contains(&needle))
            })
            .collect()
    }
}

fn parse_tags_input(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect()
}

impl SnippetStoreController {
    pub fn load_sync() -> Self {
        let storage_path = crate::storage::path(STORAGE_FILE).ok();
        let loaded = SnippetStore::load_detailed();
        Self {
            store: loaded.store,
            revision: 0,
            saved_revision: 0,
            load_state: loaded.state,
            dirty: false,
            save_in_flight: false,
            save_error: None,
            conflict_detected: false,
            disk_sha256: loaded.disk_sha256,
            storage_path,
            load_rx: None,
            worker: None,
            repaint_ctx: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn load_from_path(path: PathBuf) -> Self {
        let loaded = SnippetStore::load_detailed_from_path(&path);
        Self {
            store: loaded.store,
            revision: 0,
            saved_revision: 0,
            load_state: loaded.state,
            dirty: false,
            save_in_flight: false,
            save_error: None,
            conflict_detected: false,
            disk_sha256: loaded.disk_sha256,
            storage_path: Some(path),
            load_rx: None,
            worker: None,
            repaint_ctx: Arc::new(Mutex::new(None)),
        }
    }

    pub fn is_write_blocked(&self) -> bool {
        matches!(self.load_state, SnippetLoadState::LoadError(_)) || self.conflict_detected
    }

    fn effective_path(&self) -> Result<PathBuf> {
        if let Some(path) = &self.storage_path {
            Ok(path.clone())
        } else {
            crate::storage::path(STORAGE_FILE)
        }
    }

    fn ensure_worker(&mut self) -> Result<()> {
        if self.worker.is_some() {
            return Ok(());
        }
        let path = self.effective_path()?;
        self.worker = Some(SnippetSaveWorker::start(path, Arc::clone(&self.repaint_ctx))?);
        Ok(())
    }

    fn queue_save(&mut self) {
        if self.is_write_blocked() {
            return;
        }
        if let Err(err) = self.ensure_worker() {
            self.save_error = Some(format!("{err:#}"));
            self.save_in_flight = false;
            return;
        }
        let job = SnippetSaveJob::Save {
            revision: self.revision,
            snapshot: self.store.clone(),
            expected_disk_sha256: self.disk_sha256,
        };
        if let Some(worker) = &self.worker {
            if worker.send.send(job).is_ok() {
                self.save_in_flight = true;
                self.save_error = None;
            } else {
                self.worker = None;
                self.save_in_flight = false;
                self.save_error = Some(crate::i18n::text("msg.789f940e8946b422").to_owned());
            }
        }
    }

    pub fn poll(&mut self, ctx: Option<&egui::Context>) -> bool {
        if let (Some(c), Ok(mut slot)) = (ctx, self.repaint_ctx.lock()) {
            if slot.is_none() {
                *slot = Some(c.clone());
            }
        }
        let mut store_changed = false;
        if let Some(rx) = &self.load_rx {
            match rx.try_recv() {
                Ok(loaded) => {
                    self.load_rx = None;
                    if !self.dirty {
                        self.store = loaded.store;
                        self.load_state = loaded.state;
                        self.disk_sha256 = loaded.disk_sha256;
                        self.conflict_detected = false;
                        self.save_error = None;
                        self.worker = None;
                        store_changed = true;
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.load_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut worker_dead = false;
        if let Some(worker) = &self.worker {
            loop {
                match worker.receive.try_recv() {
                    Ok(SnippetSaveReply::Saved {
                        revision,
                        new_disk_sha256,
                    }) => {
                        self.disk_sha256 = new_disk_sha256;
                        if revision > self.saved_revision {
                            self.saved_revision = revision;
                        }
                        if self.saved_revision >= self.revision {
                            self.dirty = false;
                            self.save_in_flight = false;
                            self.save_error = None;
                        }
                    }
                    Ok(SnippetSaveReply::Conflict) => {
                        self.conflict_detected = true;
                        self.save_in_flight = false;
                        self.save_error =
                            Some(crate::i18n::text("msg.e722d5ab2f814e1f").to_owned());
                        worker_dead = true;
                    }
                    Ok(SnippetSaveReply::Failed { revision, error }) => {
                        if revision >= self.revision {
                            self.save_in_flight = false;
                        }
                        self.save_error = Some(error);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        worker_dead = true;
                        break;
                    }
                }
            }
        }
        if worker_dead {
            self.worker = None;
            self.save_in_flight = false;
        }
        store_changed
    }

    pub fn upsert(&mut self, entry: SnippetEntry) -> Result<u64> {
        if self.is_write_blocked() {
            bail!("{}", crate::i18n::text("msg.8d76d52ef710c00f"));
        }
        self.store.upsert(entry)?;
        self.revision = self.revision.saturating_add(1);
        self.dirty = true;
        self.queue_save();
        Ok(self.revision)
    }

    pub fn remove(&mut self, id: &str) -> Result<bool> {
        if self.is_write_blocked() {
            bail!("{}", crate::i18n::text("msg.8d76d52ef710c00f"));
        }
        if !self.store.remove(id) {
            return Ok(false);
        }
        self.revision = self.revision.saturating_add(1);
        self.dirty = true;
        self.queue_save();
        Ok(true)
    }

    pub fn retry_save(&mut self) {
        if self.dirty && !self.is_write_blocked() {
            self.queue_save();
        }
    }

    pub fn reload_from_disk(&mut self) -> Result<()> {
        let path = self.effective_path()?;
        let loaded = SnippetStore::load_detailed_from_path(&path);
        self.load_rx = None;
        self.worker = None;
        self.save_in_flight = false;
        self.conflict_detected = false;
        self.save_error = None;
        self.load_state = loaded.state.clone();
        self.disk_sha256 = loaded.disk_sha256;
        match loaded.state {
            SnippetLoadState::Loaded | SnippetLoadState::NotFound => {
                self.store = loaded.store;
                self.dirty = false;
                self.revision = self.revision.saturating_add(1);
                self.saved_revision = self.revision;
                Ok(())
            }
            SnippetLoadState::LoadError(err) => bail!("{err}"),
        }
    }

    pub fn backup_and_reset(&mut self) -> Result<Option<PathBuf>> {
        let path = self.effective_path()?;
        let (backup, new_sha) = SnippetStore::recover_corrupt_with_backup_at(&path)?;
        self.load_rx = None;
        self.worker = None;
        self.save_in_flight = false;
        self.conflict_detected = false;
        self.save_error = None;
        self.load_state = SnippetLoadState::Loaded;
        self.store = SnippetStore::default();
        self.disk_sha256 = new_sha;
        self.dirty = false;
        self.revision = self.revision.saturating_add(1);
        self.saved_revision = self.revision;
        Ok(backup)
    }
}

impl SnippetLibraryUi {
    pub fn bind_target(&mut self, target: SnippetTargetInfo) {
        let changed = match &self.target_binding {
            SnippetTargetBinding::Bound(prev) => {
                prev.tab_id != target.tab_id || prev.is_prod != target.is_prod
            }
            SnippetTargetBinding::Unbound | SnippetTargetBinding::Lost { .. } => true,
        };
        if changed {
            self.reset_confirmation();
        }
        if target.is_prod {
            self.high_risk_run_mode = false;
        }
        self.target_binding = SnippetTargetBinding::Bound(target);
    }

    pub fn set_unbound(&mut self) {
        if !matches!(self.target_binding, SnippetTargetBinding::Unbound) {
            self.reset_confirmation();
        }
        self.target_binding = SnippetTargetBinding::Unbound;
    }

    pub fn on_target_closed(&mut self, closed_tab_id: u64) -> bool {
        let last_label = match &self.target_binding {
            SnippetTargetBinding::Bound(info) if info.tab_id == closed_tab_id => {
                info.tab_label.clone()
            }
            _ => return false,
        };
        self.target_binding = SnippetTargetBinding::Lost { last_label };
        self.reset_confirmation();
        true
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn target_binding(&self) -> &SnippetTargetBinding {
        &self.target_binding
    }

    pub fn bound_tab_id(&self) -> Option<u64> {
        match &self.target_binding {
            SnippetTargetBinding::Bound(info) => Some(info.tab_id),
            SnippetTargetBinding::Unbound | SnippetTargetBinding::Lost { .. } => None,
        }
    }

    pub fn reset_confirmation(&mut self) {
        self.confirm_high_risk = false;
        self.confirmed_binding = None;
    }

    fn ensure_ephemeral_for(&mut self, entry_id: &str) -> (String, String) {
        let needs_new = self
            .active_ephemeral
            .as_ref()
            .is_none_or(|(id, _, _)| id != entry_id);
        if needs_new {
            let (uuid, time) = new_ephemeral_tokens();
            self.active_ephemeral = Some((entry_id.to_owned(), uuid.clone(), time.clone()));
            return (uuid, time);
        }
        let (_, uuid, time) = self.active_ephemeral.as_ref().unwrap();
        (uuid.clone(), time.clone())
    }

    fn sync_confirmation_binding(&mut self, binding: &ConfirmationBinding) {
        if self.confirmed_binding.as_ref() != Some(binding) {
            self.confirm_high_risk = false;
            self.confirmed_binding = None;
        }
    }

    pub fn commit_draft_in_controller(&mut self, controller: &mut SnippetStoreController) -> bool {
        self.draft.tags = parse_tags_input(&self.draft_tags);
        let mut entry = self.draft.clone();
        if entry.id.trim().is_empty() {
            entry.id = generate_uuid_v4();
        }
        let saved_id = entry.id.clone();
        match controller.upsert(entry) {
            Ok(_) => {
                self.selected_id = Some(saved_id);
                self.editor_open = false;
                self.confirm_delete_id = None;
                self.reset_confirmation();
                self.active_ephemeral = None;
                self.error.clear();
                self.clear_param_values();
                self.store_dirty = true;
                true
            }
            Err(err) => {
                self.error = err.to_string();
                false
            }
        }
    }

    pub fn confirm_delete_in_controller(&mut self, controller: &mut SnippetStoreController) -> bool {
        let Some(id) = self.confirm_delete_id.take() else {
            return false;
        };
        match controller.remove(&id) {
            Ok(true) => {
                if self.selected_id.as_deref() == Some(id.as_str()) {
                    self.selected_id = None;
                }
                self.reset_confirmation();
                self.active_ephemeral = None;
                self.error.clear();
                self.clear_param_values();
                self.store_dirty = true;
                true
            }
            Ok(false) => false,
            Err(err) => {
                self.error = err.to_string();
                false
            }
        }
    }

    pub fn show_with_targets(
        &mut self,
        ui: &mut egui::Ui,
        controller: &mut SnippetStoreController,
        ctx: &SnippetContext<'_>,
        available_targets: &[SnippetTargetChoice],
        mode: SnippetUiMode,
    ) -> Option<SnippetUiAction> {
        let _ = controller.poll(Some(ui.ctx()));
        let mut action = None;

        if mode == SnippetUiMode::TerminalLibrary {
            let current_label: String = match &self.target_binding {
                SnippetTargetBinding::Bound(info) => info.tab_label.clone(),
                SnippetTargetBinding::Unbound | SnippetTargetBinding::Lost { .. } => {
                    crate::i18n::text("msg.e94349b7d6de39d6").to_owned()
                }
            };
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.1d6ae78731cd7fb1"));
                egui::ComboBox::from_id_salt("snippets-target-picker")
                    .selected_text(&current_label)
                    .width(ui.available_width().max(140.0))
                    .show_ui(ui, |ui| {
                        for choice in available_targets {
                            let is_sel = self.bound_tab_id() == Some(choice.tab_id);
                            let label = match &choice.host {
                                Some(host) if !host.is_empty() && !choice.label.contains(host) => {
                                    format!("{} ({host})", choice.label)
                                }
                                _ => choice.label.clone(),
                            };
                            if ui.selectable_label(is_sel, label).clicked() && !is_sel {
                                self.bind_target(SnippetTargetInfo {
                                    tab_id: choice.tab_id,
                                    tab_label: choice.label.clone(),
                                    host: choice.host.clone(),
                                    environment: choice.environment.clone(),
                                    is_prod: choice.is_prod,
                                    detached: choice.detached,
                                });
                                action = Some(SnippetUiAction::SelectTarget(choice.tab_id));
                            }
                        }
                    });
            });
            match &self.target_binding {
                SnippetTargetBinding::Bound(info) => {
                    ui.horizontal_wrapped(|ui| {
                        if info.is_prod {
                            ui.colored_label(egui::Color32::LIGHT_RED, "[PROD]");
                        } else if !info.environment.is_empty() {
                            ui.colored_label(
                                egui::Color32::from_rgb(130, 195, 145),
                                format!("[{}]", info.environment),
                            );
                        }
                        if let Some(host) = info.host.as_deref().filter(|h| !h.is_empty()) {
                            ui.small(host);
                        }
                        if info.detached {
                            ui.small(format!("[{}]", crate::i18n::text("msg.27f5af40e3b33836")));
                        }
                    });
                }
                SnippetTargetBinding::Lost { last_label } => {
                    ui.colored_label(
                        egui::Color32::from_rgb(245, 166, 35),
                        crate::tr_format!("msg.330908ad0c0f94af", label = last_label),
                    );
                }
                SnippetTargetBinding::Unbound => {
                    ui.colored_label(
                        egui::Color32::from_rgb(245, 166, 35),
                        crate::i18n::text("msg.5a2e1149e16ce2f1"),
                    );
                }
            }
            ui.add_space(crate::ui_widgets::GAP);
        }

        if let SnippetLoadState::LoadError(load_err) = &controller.load_state {
            let load_err = load_err.clone();
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    crate::i18n::text("msg.27a9a1ad7a1d3695"),
                );
                ui.small(&load_err);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(crate::i18n::text("msg.da28911d8b6db75c"))
                        .clicked()
                    {
                        if let Err(err) = controller.reload_from_disk() {
                            self.error = err.to_string();
                        } else {
                            self.error.clear();
                            self.store_dirty = true;
                        }
                    }
                    if ui
                        .button(crate::i18n::text("msg.bebf4bbe6b2fb7a6"))
                        .clicked()
                    {
                        if let Err(err) = controller.backup_and_reset() {
                            self.error = err.to_string();
                        } else {
                            self.error.clear();
                            self.store_dirty = true;
                        }
                    }
                });
            });
            ui.add_space(crate::ui_widgets::GAP);
        } else if controller.conflict_detected {
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.colored_label(
                    egui::Color32::from_rgb(245, 166, 35),
                    crate::i18n::text("msg.e722d5ab2f814e1f"),
                );
                if ui
                    .button(crate::i18n::text("msg.da28911d8b6db75c"))
                    .clicked()
                {
                    if let Err(err) = controller.reload_from_disk() {
                        self.error = err.to_string();
                    } else {
                        self.error.clear();
                        self.store_dirty = true;
                    }
                }
            });
            ui.add_space(crate::ui_widgets::GAP);
        } else if let Some(save_err) = controller.save_error.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(egui::Color32::LIGHT_RED, save_err);
                if ui
                    .small_button(crate::i18n::text("msg.3c320d7fe3f06ae7"))
                    .clicked()
                {
                    controller.retry_save();
                }
            });
            ui.add_space(crate::ui_widgets::GAP);
        }

        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9e4f1242ea552b3a"));
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(f32::INFINITY)
                    .hint_text(crate::i18n::text("msg.1d9fc3cc66ec4fd6")),
            );
        });

        egui::CollapsingHeader::new(crate::i18n::text("msg.3e202cd422f5fdfa"))
            .id_salt("snippets-help-header")
            .default_open(controller.store.entries.is_empty())
            .show(ui, |ui| {
                ui.small(crate::i18n::text("msg.2353d45d1a0b031b"));
            });

        ui.add_space(crate::ui_widgets::GAP);

        let selected_entry = self
            .selected_id
            .as_deref()
            .and_then(|id| controller.store.entries.iter().find(|entry| entry.id == id))
            .cloned();
        let can_mutate = !controller.is_write_blocked();

        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    can_mutate,
                    egui::Button::new(crate::i18n::text("msg.d8818ff5b4937016")),
                )
                .clicked()
            {
                self.begin_new();
            }
            if ui
                .add_enabled(
                    can_mutate && selected_entry.is_some(),
                    egui::Button::new(crate::i18n::text("msg.43315697c90b4e62")),
                )
                .clicked()
            {
                if let Some(entry) = &selected_entry {
                    self.begin_edit(entry);
                }
            }
            if ui
                .add_enabled(
                    can_mutate && selected_entry.is_some(),
                    egui::Button::new(crate::i18n::text("msg.52feb150be44a26a")),
                )
                .clicked()
            {
                self.confirm_delete_id = self.selected_id.clone();
                self.editor_open = false;
                self.error.clear();
            }
            if mode == SnippetUiMode::RunOnHostsPicker
                && ui
                    .button(crate::i18n::text("msg.149d703d2009eb70"))
                    .clicked()
            {
                action = Some(SnippetUiAction::OpenLibrary);
            }
            if controller.save_in_flight {
                ui.spinner();
            }
        });

        if self.confirm_delete_id.is_some() {
            ui.add_space(crate::ui_widgets::GAP);
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.label(crate::i18n::text("msg.cf4eeca6ca2118c9"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            can_mutate,
                            egui::Button::new(crate::i18n::text("msg.be99b13612015a48")),
                        )
                        .clicked()
                    {
                        self.confirm_delete_in_controller(controller);
                    }
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        self.confirm_delete_id = None;
                    }
                });
            });
        }

        if !self.error.is_empty() {
            ui.add_space(crate::ui_widgets::GAP);
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
        }

        ui.add_space(crate::ui_widgets::GAP);

        if self.editor_open {
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.0918b4ba92684eaa"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft.title)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.907efbd4ce48253b"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft.folder)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.332521edfc3ee9da"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft_tags)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.b3680f2cba5f35d0"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft.description)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.8b372c12c268cc55"));
                crate::ui_widgets::pasteable_multiline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::multiline(&mut self.draft.template)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .code_editor(),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    self.editor_open = false;
                    self.error.clear();
                }
                if crate::ui_widgets::primary_enabled(
                    ui,
                    crate::i18n::text("msg.4ff37ff7ca6d79f7"),
                    can_mutate,
                )
                .clicked()
                {
                    self.commit_draft_in_controller(controller);
                }
            });
            return action;
        }

        let matched_ids: Vec<(String, String, String)> = controller
            .store
            .search(&self.search)
            .into_iter()
            .map(|e| (e.id.clone(), e.title.clone(), e.folder.clone()))
            .collect();

        egui::ScrollArea::vertical()
            .id_salt("snippets-library-list")
            .max_height(180.0)
            .show(ui, |ui| {
                for (id, title, folder) in &matched_ids {
                    let selected = self.selected_id.as_deref() == Some(id.as_str());
                    let label = if folder.is_empty() {
                        title.clone()
                    } else {
                        format!("[{folder}] {title}")
                    };
                    if ui.selectable_label(selected, label).clicked() {
                        self.selected_id = Some(id.clone());
                        self.clear_param_values();
                        self.reset_confirmation();
                        self.high_risk_run_mode = false;
                        self.active_ephemeral = None;
                        self.confirm_delete_id = None;
                        self.error.clear();
                    }
                }
            });

        if let Some(selected_id) = self.selected_id.clone() {
            if let Some(entry) = controller
                .store
                .entries
                .iter()
                .find(|e| e.id == selected_id)
                .cloned()
            {
                ui.separator();
                if !entry.description.is_empty() {
                    ui.small(&entry.description);
                }
                let params = parse_template_params(&entry.template);
                let has_secret = entry.has_secret_params();
                let declared_secrets: BTreeSet<&str> =
                    entry.secret_params.iter().map(String::as_str).collect();

                let mut any_param_changed = false;
                for param in &params {
                    let is_secret =
                        param.is_secret || declared_secrets.contains(param.name.as_str());
                    let value = self
                        .param_values
                        .entry(param.name.clone())
                        .or_insert_with(|| param.default.clone().unwrap_or_default());
                    let before = value.clone();
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(ui, &param.name);
                        if is_secret {
                            crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                ui.make_persistent_id((
                                    "snippet-param-secret",
                                    &entry.id,
                                    &param.name,
                                )),
                                None,
                                value,
                            );
                        } else {
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(value).desired_width(f32::INFINITY),
                            );
                        }
                    });
                    if *value != before {
                        any_param_changed = true;
                    }
                }
                if any_param_changed {
                    self.reset_confirmation();
                }

                if mode == SnippetUiMode::RunOnHostsPicker {
                    if has_secret {
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            crate::i18n::text("msg.a1b679f588d10883"),
                        );
                    }
                    let plan_template = substitute_custom_params_preserving_builtins(
                        &entry.template,
                        &declared_secrets,
                        &self.param_values,
                    );
                    if let Ok(preview_tpl) = &plan_template {
                        if !preview_tpl.is_empty() {
                            ui.group(|ui| {
                                ui.set_width(ui.available_width());
                                ui.monospace(preview_tpl);
                            });
                        }
                    }
                    let mut applied = false;
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.a8277af9bb9911aa"),
                            !has_secret && plan_template.is_ok(),
                        )
                        .clicked()
                        {
                            if let Ok(tpl) = &plan_template {
                                action = Some(SnippetUiAction::ApplyPlanTemplate {
                                    entry_id: entry.id.clone(),
                                    title: entry.title.clone(),
                                    template: tpl.clone(),
                                });
                                applied = true;
                            }
                        }
                    });
                    if applied {
                        self.clear_param_values();
                        self.reset_confirmation();
                    }
                    return action;
                }

                let secret_blocked = has_secret && !ctx.in_running_process_osc133c;
                if secret_blocked {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.a1b679f588d10883"),
                    );
                }

                if ctx.is_prod {
                    self.high_risk_run_mode = false;
                }
                let (frozen_uuid, frozen_time) = self.ensure_ephemeral_for(&entry.id);
                let bound_tab_id = self.bound_tab_id();
                let preview_snapshot = resolve_snippet_snapshot(
                    &entry,
                    &self.param_values,
                    ctx,
                    self.high_risk_run_mode,
                    bound_tab_id,
                    &frozen_uuid,
                    &frozen_time,
                );

                let (risk, preview_text, current_binding) = match &preview_snapshot {
                    Ok(snap) => (
                        snap.risk,
                        snap.masked_preview.as_str(),
                        Some(snap.confirmation_binding()),
                    ),
                    Err(_) => (SnippetRisk::Low, "", None),
                };

                if !preview_text.is_empty() {
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.monospace(preview_text);
                    });
                }

                let mut mode_changed = false;
                if risk == SnippetRisk::High {
                    ui.horizontal_wrapped(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.e3207f42f42211e0"),
                        );
                        if ui
                            .selectable_label(
                                !self.high_risk_run_mode,
                                crate::i18n::text("msg.27aff91a1380b890"),
                            )
                            .clicked()
                            && self.high_risk_run_mode
                        {
                            self.high_risk_run_mode = false;
                            mode_changed = true;
                        }
                        if ui
                            .add_enabled(
                                !ctx.is_prod,
                                egui::Button::selectable(
                                    self.high_risk_run_mode && !ctx.is_prod,
                                    crate::i18n::text("msg.ab0a1f2291f64ff3"),
                                ),
                            )
                            .clicked()
                            && !self.high_risk_run_mode
                        {
                            self.high_risk_run_mode = true;
                            mode_changed = true;
                        }
                    });
                }
                if mode_changed {
                    self.reset_confirmation();
                }

                let active_snapshot = if mode_changed {
                    resolve_snippet_snapshot(
                        &entry,
                        &self.param_values,
                        ctx,
                        self.high_risk_run_mode,
                        bound_tab_id,
                        &frozen_uuid,
                        &frozen_time,
                    )
                } else {
                    preview_snapshot
                };

                let binding_for_confirm = if mode_changed {
                    active_snapshot
                        .as_ref()
                        .ok()
                        .map(ResolvedSnippetSnapshot::confirmation_binding)
                } else {
                    current_binding
                };

                if let Some(binding) = &binding_for_confirm {
                    self.sync_confirmation_binding(binding);
                } else {
                    self.reset_confirmation();
                }

                if risk == SnippetRisk::High {
                    let prev_confirm = self.confirm_high_risk;
                    ui.checkbox(
                        &mut self.confirm_high_risk,
                        crate::i18n::text("msg.10b48ebdb4557bb0"),
                    );
                    if self.confirm_high_risk != prev_confirm {
                        self.confirmed_binding = if self.confirm_high_risk {
                            binding_for_confirm.clone()
                        } else {
                            None
                        };
                    }
                }

                let target_bound = matches!(self.target_binding, SnippetTargetBinding::Bound(_));
                let confirmed_ok = risk != SnippetRisk::High
                    || (self.confirm_high_risk
                        && binding_for_confirm.is_some()
                        && self.confirmed_binding == binding_for_confirm);
                let base_ready =
                    target_bound && active_snapshot.is_ok() && !secret_blocked && confirmed_ok;
                let can_insert = base_ready && (risk != SnippetRisk::High || !self.high_risk_run_mode);
                let can_run = base_ready
                    && !ctx.is_prod
                    && (risk != SnippetRisk::High || self.high_risk_run_mode);

                let mut inserted = false;
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            can_insert,
                            egui::Button::new(crate::i18n::text("msg.ec79f4d0c884351f")),
                        )
                        .clicked()
                    {
                        if let Ok(snap) = resolve_snippet_snapshot(
                            &entry,
                            &self.param_values,
                            ctx,
                            false,
                            bound_tab_id,
                            &frozen_uuid,
                            &frozen_time,
                        ) {
                            action = Some(SnippetUiAction::Insert(snap.to_terminal_insertion()));
                            inserted = true;
                        }
                    }

                    if crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.ab0a1f2291f64ff3"),
                        can_run,
                    )
                    .clicked()
                    {
                        if let Ok(snap) = resolve_snippet_snapshot(
                            &entry,
                            &self.param_values,
                            ctx,
                            true,
                            bound_tab_id,
                            &frozen_uuid,
                            &frozen_time,
                        ) {
                            action = Some(SnippetUiAction::Insert(snap.to_terminal_insertion()));
                            inserted = true;
                        }
                    }
                });

                if inserted {
                    self.clear_param_values();
                    self.reset_confirmation();
                    self.active_ephemeral = None;
                }
            }
        }

        action
    }
    pub fn clear_param_values(&mut self) {
        let taken = std::mem::take(&mut self.param_values);
        for (_, mut value) in taken {
            value.zeroize();
        }
    }

    #[allow(dead_code)]
    pub fn take_store_dirty(&mut self) -> bool {
        std::mem::take(&mut self.store_dirty)
    }

    #[allow(dead_code)]
    pub fn is_store_dirty(&self) -> bool {
        self.store_dirty
    }

    #[allow(dead_code)]
    pub fn take_save_error(&mut self) -> Option<String> {
        self.save_error.take()
    }

    #[allow(dead_code)]
    pub fn save_in_flight(&self) -> bool {
        self.save_in_flight
    }

    pub fn poll_background_save(&mut self, ctx: &egui::Context) {
        if let Ok(mut slot) = self.repaint_ctx.lock() {
            if slot.is_none() {
                *slot = Some(ctx.clone());
            }
        }
        let Some(rx) = self.save_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(())) => {
                self.save_rx = None;
                self.save_in_flight = false;
            }
            Ok(Err(err)) => {
                self.save_rx = None;
                self.save_in_flight = false;
                self.error = err.clone();
                self.save_error = Some(err);
            }
            Err(TryRecvError::Disconnected) => {
                self.save_rx = None;
                self.save_in_flight = false;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn spawn_background_save(&mut self, snapshot: SnippetStore) {
        let (tx, rx) = mpsc::channel();
        let wake_tx = crate::ui_widgets::WakeSender::new(tx);
        let repaint_ctx = Arc::clone(&self.repaint_ctx);
        let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        match std::thread::Builder::new()
            .name("quasar-snippets-save".into())
            .spawn(move || {
                let result = {
                    let mut last_written = SAVE_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
                    if seq < *last_written {
                        Ok(())
                    } else {
                        let res = snapshot.save().map_err(|err| err.to_string());
                        if res.is_ok() {
                            *last_written = seq;
                        }
                        res
                    }
                };
                let _ = wake_tx.send(result);
                if let Ok(guard) = repaint_ctx.lock() {
                    if let Some(ctx) = guard.as_ref() {
                        ctx.request_repaint();
                    }
                }
            }) {
            Ok(_) => {
                self.save_rx = Some(rx);
                self.save_in_flight = true;
            }
            Err(err) => {
                let message = err.to_string();
                self.error = message.clone();
                self.save_error = Some(message);
                self.save_in_flight = false;
            }
        }
    }

    pub fn begin_new(&mut self) {
        self.clear_param_values();
        self.draft = SnippetEntry::default();
        self.draft_tags.clear();
        self.editor_open = true;
        self.confirm_delete_id = None;
        self.confirm_high_risk = false;
        self.error.clear();
    }

    pub fn begin_edit(&mut self, entry: &SnippetEntry) {
        self.clear_param_values();
        self.draft = entry.clone();
        self.draft_tags = entry.tags.join(", ");
        self.editor_open = true;
        self.confirm_delete_id = None;
        self.confirm_high_risk = false;
        self.error.clear();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn commit_draft(&mut self, store: &mut SnippetStore) -> bool {
        self.draft.tags = parse_tags_input(&self.draft_tags);
        let mut entry = self.draft.clone();
        if entry.id.trim().is_empty() {
            entry.id = generate_uuid_v4();
        }
        let saved_id = entry.id.clone();
        match store.upsert(entry) {
            Ok(()) => {
                self.selected_id = Some(saved_id);
                self.editor_open = false;
                self.confirm_delete_id = None;
                self.confirm_high_risk = false;
                self.error.clear();
                self.clear_param_values();
                self.store_dirty = true;
                self.spawn_background_save(store.clone());
                true
            }
            Err(err) => {
                self.error = err.to_string();
                false
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn confirm_delete(&mut self, store: &mut SnippetStore) -> bool {
        let Some(id) = self.confirm_delete_id.take() else {
            return false;
        };
        if store.remove(&id) {
            if self.selected_id.as_deref() == Some(id.as_str()) {
                self.selected_id = None;
            }
            self.confirm_high_risk = false;
            self.error.clear();
            self.clear_param_values();
            self.store_dirty = true;
            self.spawn_background_save(store.clone());
            true
        } else {
            false
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut SnippetStore,
        ctx: &SnippetContext<'_>,
    ) -> Option<SnippetUiAction> {
        self.poll_background_save(ui.ctx());
        let mut action = None;

        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9e4f1242ea552b3a"));
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(f32::INFINITY)
                    .hint_text(crate::i18n::text("msg.1d9fc3cc66ec4fd6")),
            );
        });

        egui::CollapsingHeader::new(crate::i18n::text("msg.3e202cd422f5fdfa"))
            .id_salt("snippets-help-header-lib")
            .default_open(store.entries.is_empty())
            .show(ui, |ui| {
                ui.small(crate::i18n::text("msg.2353d45d1a0b031b"));
            });

        ui.add_space(crate::ui_widgets::GAP);

        let selected_entry = self
            .selected_id
            .as_deref()
            .and_then(|id| store.entries.iter().find(|entry| entry.id == id))
            .cloned();

        ui.horizontal_wrapped(|ui| {
            if ui
                .button(crate::i18n::text("msg.d8818ff5b4937016"))
                .clicked()
            {
                self.begin_new();
            }
            if ui
                .add_enabled(
                    selected_entry.is_some(),
                    egui::Button::new(crate::i18n::text("msg.43315697c90b4e62")),
                )
                .clicked()
            {
                if let Some(entry) = &selected_entry {
                    self.begin_edit(entry);
                }
            }
            if ui
                .add_enabled(
                    selected_entry.is_some(),
                    egui::Button::new(crate::i18n::text("msg.52feb150be44a26a")),
                )
                .clicked()
            {
                self.confirm_delete_id = self.selected_id.clone();
                self.editor_open = false;
                self.error.clear();
            }
            if self.save_in_flight {
                ui.spinner();
            }
        });

        if self.confirm_delete_id.is_some() {
            ui.add_space(crate::ui_widgets::GAP);
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.label(crate::i18n::text("msg.cf4eeca6ca2118c9"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(crate::i18n::text("msg.be99b13612015a48"))
                        .clicked()
                    {
                        self.confirm_delete(store);
                    }
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        self.confirm_delete_id = None;
                    }
                });
            });
        }

        if !self.error.is_empty() {
            ui.add_space(crate::ui_widgets::GAP);
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
        }

        ui.add_space(crate::ui_widgets::GAP);

        if self.editor_open {
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.0918b4ba92684eaa"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft.title)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.907efbd4ce48253b"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft.folder)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.332521edfc3ee9da"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft_tags)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.b3680f2cba5f35d0"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.draft.description)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.8b372c12c268cc55"));
                crate::ui_widgets::pasteable_multiline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::multiline(&mut self.draft.template)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .code_editor(),
                );
            });
            ui.add_space(crate::ui_widgets::GAP);
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    self.editor_open = false;
                    self.error.clear();
                }
                if crate::ui_widgets::primary_action(
                    ui,
                    crate::i18n::text("msg.4ff37ff7ca6d79f7"),
                )
                .clicked()
                {
                    self.commit_draft(store);
                }
            });
            return action;
        }

        let matched_ids: Vec<(String, String, String)> = store
            .search(&self.search)
            .into_iter()
            .map(|e| (e.id.clone(), e.title.clone(), e.folder.clone()))
            .collect();

        egui::ScrollArea::vertical()
            .id_salt("snippets-library-list")
            .max_height(180.0)
            .show(ui, |ui| {
                for (id, title, folder) in &matched_ids {
                    let selected = self.selected_id.as_deref() == Some(id.as_str());
                    let label = if folder.is_empty() {
                        title.clone()
                    } else {
                        format!("[{folder}] {title}")
                    };
                    if ui.selectable_label(selected, label).clicked() {
                        self.selected_id = Some(id.clone());
                        self.clear_param_values();
                        self.confirm_high_risk = false;
                        self.confirm_delete_id = None;
                        self.error.clear();
                    }
                }
            });

        if let Some(selected_id) = self.selected_id.clone() {
            if let Some(entry) = store.entries.iter().find(|e| e.id == selected_id).cloned() {
                ui.separator();
                if !entry.description.is_empty() {
                    ui.small(&entry.description);
                }
                let params = parse_template_params(&entry.template);
                let has_secret = entry.has_secret_params();
                let declared_secrets: BTreeSet<&str> =
                    entry.secret_params.iter().map(String::as_str).collect();

                let mut any_param_changed = false;
                for param in &params {
                    let is_secret =
                        param.is_secret || declared_secrets.contains(param.name.as_str());
                    let value = self
                        .param_values
                        .entry(param.name.clone())
                        .or_insert_with(|| param.default.clone().unwrap_or_default());
                    let before = value.clone();
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(ui, &param.name);
                        if is_secret {
                            crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                ui.make_persistent_id((
                                    "snippet-param-secret",
                                    &entry.id,
                                    &param.name,
                                )),
                                None,
                                value,
                            );
                        } else {
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(value).desired_width(f32::INFINITY),
                            );
                        }
                    });
                    if *value != before {
                        any_param_changed = true;
                    }
                }
                if any_param_changed {
                    self.reset_confirmation();
                }

                let secret_blocked = has_secret && !ctx.in_running_process_osc133c;
                if secret_blocked {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.a1b679f588d10883"),
                    );
                }

                if ctx.is_prod {
                    self.high_risk_run_mode = false;
                }
                let (frozen_uuid, frozen_time) = self.ensure_ephemeral_for(&entry.id);
                let bound_tab_id = self.bound_tab_id();
                let snapshot = resolve_snippet_snapshot(
                    &entry,
                    &self.param_values,
                    ctx,
                    self.high_risk_run_mode,
                    bound_tab_id,
                    &frozen_uuid,
                    &frozen_time,
                );
                let (risk, preview_text, binding) = match &snapshot {
                    Ok(snap) => (
                        snap.risk,
                        snap.masked_preview.as_str(),
                        Some(snap.confirmation_binding()),
                    ),
                    Err(_) => (SnippetRisk::Low, "", None),
                };

                if let Some(binding_ref) = &binding {
                    self.sync_confirmation_binding(binding_ref);
                } else {
                    self.reset_confirmation();
                }

                if !preview_text.is_empty() {
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.monospace(preview_text);
                    });
                }

                if risk == SnippetRisk::High {
                    let prev_confirm = self.confirm_high_risk;
                    ui.checkbox(
                        &mut self.confirm_high_risk,
                        crate::i18n::text("msg.10b48ebdb4557bb0"),
                    );
                    if self.confirm_high_risk != prev_confirm {
                        self.confirmed_binding = if self.confirm_high_risk {
                            binding.clone()
                        } else {
                            None
                        };
                    }
                }

                let can_insert = snapshot.is_ok()
                    && !secret_blocked
                    && (risk != SnippetRisk::High
                        || (self.confirm_high_risk && self.confirmed_binding == binding));
                let can_run = can_insert && !ctx.is_prod;

                let mut inserted = false;
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            can_insert,
                            egui::Button::new(crate::i18n::text("msg.ec79f4d0c884351f")),
                        )
                        .clicked()
                    {
                        if let Ok(snap) = resolve_snippet_snapshot(
                            &entry,
                            &self.param_values,
                            ctx,
                            false,
                            bound_tab_id,
                            &frozen_uuid,
                            &frozen_time,
                        ) {
                            action = Some(SnippetUiAction::Insert(snap.to_terminal_insertion()));
                            inserted = true;
                        }
                    }

                    if crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.ab0a1f2291f64ff3"),
                        can_run,
                    )
                    .clicked()
                    {
                        if let Ok(snap) = resolve_snippet_snapshot(
                            &entry,
                            &self.param_values,
                            ctx,
                            true,
                            bound_tab_id,
                            &frozen_uuid,
                            &frozen_time,
                        ) {
                            action = Some(SnippetUiAction::Insert(snap.to_terminal_insertion()));
                            inserted = true;
                        }
                    }
                });

                if inserted {
                    self.clear_param_values();
                    self.reset_confirmation();
                    self.active_ephemeral = None;
                }
            }
        }

        action
    }
}


