use anyhow::{bail, Result};
use eframe::egui;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use zeroize::Zeroizing;

pub const DEFAULT_MAX_LINE_BYTES: usize = 4096;
pub const OUTPUT_TRIGGERS_FILE: &str = "output-triggers.json";
pub const MAX_TRIGGER_RULES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerAction {
    Notify { title: String, message: String },
    HighlightTab { color_rgb: [u8; 3] },
    RunCommand { command: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerOutcome {
    Notify {
        
        title: String,
        message: String,
    },
    HighlightTab {
        
        color_rgb: [u8; 3],
    },
    RunCommand {
        
        command: String,
    },
    BlockedProdAutoExec {
        
    },
}



fn default_cooldown_ms() -> u64 {
    1000
}

fn default_enabled() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerRuleSpec {
    pub id: String,
    pub pattern: String,
    #[serde(default = "default_cooldown_ms")]
    pub cooldown_ms: u64,
    pub action: TriggerAction,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl TriggerRuleSpec {
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            bail!("trigger id must not be empty");
        }
        let _ = crate::ai_security::validate_user_redaction_regex(&self.pattern)?;
        match &self.action {
            TriggerAction::Notify { title, message } => {
                if title.trim().is_empty() && message.trim().is_empty() {
                    bail!("notify trigger requires title or message");
                }
            }
            TriggerAction::HighlightTab { .. } => {}
            TriggerAction::RunCommand { command } => {
                if command.trim().is_empty() {
                    bail!("run command trigger requires non-empty command");
                }
            }
        }
        Ok(())
    }

    pub fn compile(&self) -> Result<TriggerRule> {
        self.validate()?;
        let mut rule = TriggerRule::new(
            self.id.clone(),
            &self.pattern,
            self.cooldown_ms,
            self.action.clone(),
        )?;
        rule.enabled = self.enabled;
        Ok(rule)
    }

    pub fn requires_enable_confirmation(&self) -> bool {
        matches!(self.action, TriggerAction::RunCommand { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerLoadOutcome {
    Loaded(OutputTriggerStore),
    NotFound,
    LoadError { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedTriggerRule {
    pub internal_id: u64,
    pub rule_revision: u64,
    pub spec: TriggerRuleSpec,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerMutationError {
    Validation(String),
    RuleLimitReached { current: usize, max: usize },
    OverflowRuleCannotEnable { max: usize },
    DuplicateUserId(String),
    RuleNotFound,
    RevisionMismatch { expected: u64, actual: u64 },
    WriteBlockedByLoadError(String),
}

impl std::fmt::Display for TriggerMutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Validation(msg) => f.write_str(msg),
            Self::RuleLimitReached { current, max } => f.write_str(&crate::tr_format!(
                "msg.04117558df3fd608",
                count = current,
                max = max
            )),
            Self::OverflowRuleCannotEnable { max } => {
                f.write_str(&crate::tr_format!("msg.57439306e1592716", max = max))
            }
            Self::DuplicateUserId(id) => {
                f.write_str(&crate::tr_format!("msg.c26637a35abf5b74", id = id))
            }
            Self::RuleNotFound => f.write_str(crate::i18n::text("msg.ff608b8147525391")),
            Self::RevisionMismatch { .. } => {
                f.write_str(crate::i18n::text("msg.ff608b8147525391"))
            }
            Self::WriteBlockedByLoadError(msg) => f.write_str(&crate::tr_format!(
                "msg.53923ce6a7022638",
                error = msg
            )),
        }
    }
}

impl std::error::Error for TriggerMutationError {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TriggerPollUpdate {
    pub store_changed: bool,
    pub save_finished: Option<std::result::Result<u64, String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputTriggerStore {
    pub rules: Vec<TriggerRuleSpec>,
}

impl OutputTriggerStore {
    pub fn load_checked() -> TriggerLoadOutcome {
        match crate::storage::path(OUTPUT_TRIGGERS_FILE) {
            Ok(path) => Self::load_checked_from_path(&path),
            Err(err) => TriggerLoadOutcome::LoadError {
                message: format!("{err:#}"),
            },
        }
    }

    pub fn load_checked_from_path(path: &Path) -> TriggerLoadOutcome {
        match crate::storage::read_profile_bytes(path) {
            Ok(None) => TriggerLoadOutcome::NotFound,
            Ok(Some(bytes)) => match serde_json::from_slice::<Self>(&bytes) {
                Ok(store) => TriggerLoadOutcome::Loaded(store),
                Err(err) => TriggerLoadOutcome::LoadError {
                    message: err.to_string(),
                },
            },
            Err(err) => TriggerLoadOutcome::LoadError {
                message: format!("{err:#}"),
            },
        }
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        crate::storage::write_atomic(path, &bytes, false, || Ok(()))
    }

    pub fn backup_and_reset() -> Result<Option<PathBuf>> {
        let path = crate::storage::path(OUTPUT_TRIGGERS_FILE)?;
        Self::backup_and_reset_at(&path)
    }

    pub fn backup_and_reset_at(path: &Path) -> Result<Option<PathBuf>> {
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
        empty.save_to_path(path)?;
        Ok(backup)
    }

    

    pub fn validate_spec(spec: &TriggerRuleSpec) -> Result<()> {
        spec.validate()
    }

    
}

struct TriggerSaveWorker {
    send: Sender<(u64, OutputTriggerStore)>,
    receive: Receiver<(u64, std::result::Result<(), String>)>,
    worker: Option<JoinHandle<()>>,
}

impl TriggerSaveWorker {
    fn start(
        ctx: Option<egui::Context>,
        save_fn: impl Fn(&OutputTriggerStore) -> std::result::Result<(), String> + Send + 'static,
    ) -> Result<Self> {
        let (send, requests) = mpsc::channel::<(u64, OutputTriggerStore)>();
        let (results, receive) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("output-triggers-save".into())
            .spawn(move || {
                while let Ok((mut rev, mut store)) = requests.recv() {
                    while let Ok((newer_rev, newer_store)) = requests.try_recv() {
                        if newer_rev >= rev {
                            rev = newer_rev;
                            store = newer_store;
                        }
                    }
                    let res = save_fn(&store);
                    let send_err = results.send((rev, res)).is_err();
                    if let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                    crate::ui_widgets::wake_ui();
                    if send_err {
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

impl Drop for TriggerSaveWorker {
    fn drop(&mut self) {
        let (replacement, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct OutputTriggerManager {
    entries: Vec<ManagedTriggerRule>,
    next_internal_id: u64,
    pub revision: u64,
    pub saved_revision: u64,
    pub initial_load_pending: bool,
    user_edited_before_load: bool,
    pub load_error: Option<String>,
    pub save_in_flight: bool,
    pub save_error: Option<String>,
    load_rx: Option<Receiver<TriggerLoadOutcome>>,
    writer: Option<TriggerSaveWorker>,
    repaint_ctx: Option<egui::Context>,
}

impl Default for OutputTriggerManager {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputTriggerManager {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_internal_id: 1,
            revision: 0,
            saved_revision: 0,
            initial_load_pending: false,
            user_edited_before_load: false,
            load_error: None,
            save_in_flight: false,
            save_error: None,
            load_rx: None,
            writer: None,
            repaint_ctx: None,
        }
    }

    

    

    fn alloc_internal_id(&mut self) -> u64 {
        let id = self.next_internal_id.max(1);
        self.next_internal_id = id.wrapping_add(1).max(1);
        id
    }

    fn replace_entries_from_store(&mut self, store: OutputTriggerStore) {
        self.entries.clear();
        for spec in store.rules {
            let id = self.alloc_internal_id();
            self.entries.push(ManagedTriggerRule {
                internal_id: id,
                rule_revision: 1,
                spec,
            });
        }
    }

    pub fn entries(&self) -> &[ManagedTriggerRule] {
        &self.entries
    }

    pub fn to_store(&self) -> OutputTriggerStore {
        OutputTriggerStore {
            rules: self.entries.iter().map(|e| e.spec.clone()).collect(),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    pub fn is_write_blocked(&self) -> bool {
        self.load_error.is_some()
    }

    pub fn active_count(&self) -> usize {
        self.entries.len().min(MAX_TRIGGER_RULES)
    }

    pub fn total_count(&self) -> usize {
        self.entries.len()
    }

    pub fn can_add_rule(&self) -> bool {
        self.entries.len() < MAX_TRIGGER_RULES
    }

    pub fn overflow_count(&self) -> usize {
        self.entries.len().saturating_sub(MAX_TRIGGER_RULES)
    }

    pub fn is_overflow_rule(&self, internal_id: u64) -> bool {
        self.entries
            .iter()
            .position(|e| e.internal_id == internal_id)
            .is_some_and(|idx| idx >= MAX_TRIGGER_RULES)
    }

    pub fn find(&self, internal_id: u64) -> Option<&ManagedTriggerRule> {
        self.entries.iter().find(|e| e.internal_id == internal_id)
    }

    pub fn next_unique_user_id(&self) -> String {
        let mut num = 1usize;
        loop {
            let candidate = format!("trigger-{num}");
            if !self
                .entries
                .iter()
                .any(|e| e.spec.id.trim().eq_ignore_ascii_case(&candidate))
            {
                return candidate;
            }
            num = num.saturating_add(1);
        }
    }

    pub fn has_duplicate_user_id(&self, user_id: &str, exclude_internal_id: Option<u64>) -> bool {
        let needle = user_id.trim();
        if needle.is_empty() {
            return false;
        }
        self.entries.iter().any(|e| {
            exclude_internal_id != Some(e.internal_id)
                && e.spec.id.trim().eq_ignore_ascii_case(needle)
        })
    }

    pub fn start_initial_load(&mut self, ctx: Option<egui::Context>) {
        if self.repaint_ctx.is_none() {
            self.repaint_ctx = ctx.clone();
        }
        self.initial_load_pending = true;
        let path = crate::storage::path(OUTPUT_TRIGGERS_FILE);
        let (tx, rx) = mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("output-triggers-load".into())
            .spawn(move || {
                let outcome = match path {
                    Ok(p) => OutputTriggerStore::load_checked_from_path(&p),
                    Err(err) => TriggerLoadOutcome::LoadError {
                        message: format!("{err:#}"),
                    },
                };
                let _ = tx.send(outcome);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                crate::ui_widgets::wake_ui();
            });
        match spawn {
            Ok(_) => self.load_rx = Some(rx),
            Err(err) => {
                self.initial_load_pending = false;
                self.load_error = Some(err.to_string());
            }
        }
    }

    pub fn apply_loaded_outcome(&mut self, outcome: TriggerLoadOutcome) -> bool {
        self.initial_load_pending = false;
        self.load_rx = None;
        if self.user_edited_before_load {
            if let TriggerLoadOutcome::LoadError { message } = outcome {
                self.load_error = Some(message);
            }
            return false;
        }
        match outcome {
            TriggerLoadOutcome::Loaded(store) => {
                self.load_error = None;
                self.save_error = None;
                self.replace_entries_from_store(store);
                self.saved_revision = self.revision;
                true
            }
            TriggerLoadOutcome::NotFound => {
                self.load_error = None;
                self.save_error = None;
                self.entries.clear();
                self.saved_revision = self.revision;
                true
            }
            TriggerLoadOutcome::LoadError { message } => {
                self.load_error = Some(message);
                false
            }
        }
    }

    fn ensure_writer(&mut self) -> Result<()> {
        if self.writer.is_some() {
            return Ok(());
        }
        let path = crate::storage::path(OUTPUT_TRIGGERS_FILE)?;
        let ctx = self.repaint_ctx.clone();
        self.writer = Some(TriggerSaveWorker::start(ctx, move |store| {
            store.save_to_path(&path).map_err(|err| format!("{err:#}"))
        })?);
        Ok(())
    }

    fn queue_save(&mut self) {
        if self.is_write_blocked() {
            return;
        }
        if let Err(err) = self.ensure_writer() {
            self.save_error = Some(format!("{err:#}"));
            self.save_in_flight = false;
            return;
        }
        let snapshot = self.to_store();
        let rev = self.revision;
        if let Some(writer) = &self.writer {
            if writer.send.send((rev, snapshot)).is_ok() {
                self.save_in_flight = true;
                self.save_error = None;
            } else {
                self.writer = None;
                self.save_in_flight = false;
                self.save_error = Some(crate::i18n::text("msg.789f940e8946b422").to_owned());
            }
        }
    }

    pub fn poll(&mut self, ctx: Option<&egui::Context>) -> TriggerPollUpdate {
        if self.repaint_ctx.is_none() {
            self.repaint_ctx = ctx.cloned();
        }
        let mut update = TriggerPollUpdate::default();
        if let Some(rx) = &self.load_rx {
            match rx.try_recv() {
                Ok(outcome) => {
                    update.store_changed |= self.apply_loaded_outcome(outcome);
                }
                Err(TryRecvError::Disconnected) => {
                    self.load_rx = None;
                    self.initial_load_pending = false;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut worker_disconnected = false;
        if let Some(writer) = &self.writer {
            loop {
                match writer.receive.try_recv() {
                    Ok((rev, Ok(()))) => {
                        if rev > self.saved_revision {
                            self.saved_revision = rev;
                        }
                        if self.saved_revision >= self.revision {
                            self.save_in_flight = false;
                            self.save_error = None;
                        }
                        update.save_finished = Some(Ok(rev));
                    }
                    Ok((rev, Err(err))) => {
                        if rev >= self.revision {
                            self.save_in_flight = false;
                        }
                        self.save_error = Some(err.clone());
                        update.save_finished = Some(Err(err));
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        worker_disconnected = true;
                        break;
                    }
                }
            }
        }
        if worker_disconnected {
            self.writer = None;
            self.save_in_flight = false;
        }
        update
    }

    fn guard_writable(&self) -> std::result::Result<(), TriggerMutationError> {
        if let Some(err) = &self.load_error {
            return Err(TriggerMutationError::WriteBlockedByLoadError(err.clone()));
        }
        Ok(())
    }

    pub fn add_rule(
        &mut self,
        spec: TriggerRuleSpec,
        allow_duplicate_id: bool,
    ) -> std::result::Result<u64, TriggerMutationError> {
        self.guard_writable()?;
        if self.entries.len() >= MAX_TRIGGER_RULES {
            return Err(TriggerMutationError::RuleLimitReached {
                current: self.entries.len(),
                max: MAX_TRIGGER_RULES,
            });
        }
        spec.validate()
            .map_err(|err| TriggerMutationError::Validation(err.to_string()))?;
        if !allow_duplicate_id && self.has_duplicate_user_id(&spec.id, None) {
            return Err(TriggerMutationError::DuplicateUserId(spec.id));
        }
        let internal_id = self.alloc_internal_id();
        self.entries.push(ManagedTriggerRule {
            internal_id,
            rule_revision: 1,
            spec,
        });
        if self.initial_load_pending {
            self.user_edited_before_load = true;
        }
        self.revision = self.revision.saturating_add(1);
        self.queue_save();
        Ok(internal_id)
    }

    pub fn update_rule(
        &mut self,
        internal_id: u64,
        expected_rule_revision: Option<u64>,
        spec: TriggerRuleSpec,
        allow_duplicate_id: bool,
    ) -> std::result::Result<(), TriggerMutationError> {
        self.guard_writable()?;
        spec.validate()
            .map_err(|err| TriggerMutationError::Validation(err.to_string()))?;
        if !allow_duplicate_id && self.has_duplicate_user_id(&spec.id, Some(internal_id)) {
            return Err(TriggerMutationError::DuplicateUserId(spec.id));
        }
        let pos = self
            .entries
            .iter()
            .position(|e| e.internal_id == internal_id)
            .ok_or(TriggerMutationError::RuleNotFound)?;
        if pos >= MAX_TRIGGER_RULES && spec.enabled {
            return Err(TriggerMutationError::OverflowRuleCannotEnable {
                max: MAX_TRIGGER_RULES,
            });
        }
        let entry = &mut self.entries[pos];
        if let Some(expected) = expected_rule_revision {
            if entry.rule_revision != expected {
                return Err(TriggerMutationError::RevisionMismatch {
                    expected,
                    actual: entry.rule_revision,
                });
            }
        }
        entry.spec = spec;
        entry.rule_revision = entry.rule_revision.saturating_add(1);
        if self.initial_load_pending {
            self.user_edited_before_load = true;
        }
        self.revision = self.revision.saturating_add(1);
        self.queue_save();
        Ok(())
    }

    pub fn set_rule_enabled(
        &mut self,
        internal_id: u64,
        enabled: bool,
    ) -> std::result::Result<(), TriggerMutationError> {
        self.guard_writable()?;
        let pos = self
            .entries
            .iter()
            .position(|e| e.internal_id == internal_id)
            .ok_or(TriggerMutationError::RuleNotFound)?;
        if pos >= MAX_TRIGGER_RULES && enabled {
            return Err(TriggerMutationError::OverflowRuleCannotEnable {
                max: MAX_TRIGGER_RULES,
            });
        }
        let entry = &mut self.entries[pos];
        if entry.spec.enabled == enabled {
            return Ok(());
        }
        entry.spec.enabled = enabled;
        entry.rule_revision = entry.rule_revision.saturating_add(1);
        if self.initial_load_pending {
            self.user_edited_before_load = true;
        }
        self.revision = self.revision.saturating_add(1);
        self.queue_save();
        Ok(())
    }

    pub fn delete_rule(
        &mut self,
        internal_id: u64,
    ) -> std::result::Result<TriggerRuleSpec, TriggerMutationError> {
        self.guard_writable()?;
        let pos = self
            .entries
            .iter()
            .position(|e| e.internal_id == internal_id)
            .ok_or(TriggerMutationError::RuleNotFound)?;
        let removed = self.entries.remove(pos).spec;
        if self.initial_load_pending {
            self.user_edited_before_load = true;
        }
        self.revision = self.revision.saturating_add(1);
        self.queue_save();
        Ok(removed)
    }

    pub fn retry_save(&mut self) {
        if self.is_dirty() && !self.is_write_blocked() {
            self.queue_save();
        }
    }

    pub fn start_reload(&mut self, ctx: Option<egui::Context>) {
        self.user_edited_before_load = false;
        self.save_error = None;
        self.start_initial_load(ctx);
    }

    pub fn discard_unsaved_and_reload(&mut self) -> Result<()> {
        self.load_rx = None;
        self.initial_load_pending = false;
        self.user_edited_before_load = false;
        let outcome = OutputTriggerStore::load_checked();
        match outcome {
            TriggerLoadOutcome::Loaded(store) => {
                self.load_error = None;
                self.save_error = None;
                self.replace_entries_from_store(store);
                self.saved_revision = self.revision;
                Ok(())
            }
            TriggerLoadOutcome::NotFound => {
                self.load_error = None;
                self.save_error = None;
                self.entries.clear();
                self.saved_revision = self.revision;
                Ok(())
            }
            TriggerLoadOutcome::LoadError { message } => {
                self.load_error = Some(message.clone());
                bail!("{message}")
            }
        }
    }

    pub fn recover_corrupt_with_backup(&mut self) -> Result<Option<PathBuf>> {
        let backup = OutputTriggerStore::backup_and_reset()?;
        self.load_rx = None;
        self.initial_load_pending = false;
        self.load_error = None;
        self.save_error = None;
        self.user_edited_before_load = false;
        self.entries.clear();
        self.revision = self.revision.saturating_add(1);
        self.saved_revision = self.revision;
        Ok(backup)
    }
}

#[derive(Clone, Debug)]
pub struct TriggerRule {
    pub id: String,
    regex: Regex,
    pub cooldown_ms: u64,
    pub action: TriggerAction,
    pub enabled: bool,
    last_fired_ms: Option<u64>,
}

impl TriggerRule {
    pub fn new(
        id: impl Into<String>,
        pattern: &str,
        cooldown_ms: u64,
        action: TriggerAction,
    ) -> Result<Self> {
        let regex = crate::ai_security::validate_user_redaction_regex(pattern)?;
        Ok(Self {
            id: id.into(),
            regex,
            cooldown_ms,
            action,
            enabled: true,
            last_fired_ms: None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct OutputTriggerEngine {
    pub max_line_bytes: usize,
    rules: Vec<TriggerRule>,
    line_buffer: Zeroizing<String>,
}

impl Default for OutputTriggerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputTriggerEngine {
    pub fn new() -> Self {
        Self {
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            rules: Vec::new(),
            line_buffer: Zeroizing::new(String::new()),
        }
    }

    

    pub fn rules_len(&self) -> usize {
        self.rules.len()
    }

    pub fn replace_rules_from_store(&mut self, store: &OutputTriggerStore) {
        let prev_fired: HashMap<String, Option<u64>> = self
            .rules
            .iter()
            .map(|r| (r.id.clone(), r.last_fired_ms))
            .collect();
        self.rules.clear();
        for spec in store.rules.iter().take(MAX_TRIGGER_RULES) {
            if let Ok(mut compiled) = spec.compile() {
                if let Some(&fired) = prev_fired.get(&compiled.id) {
                    compiled.last_fired_ms = fired;
                }
                self.rules.push(compiled);
            }
        }
    }

    pub fn feed_chunk(
        &mut self,
        chunk: &str,
        now_ms: u64,
        is_prod: bool,
    ) -> Vec<TriggerOutcome> {
        let mut outcomes = Vec::new();
        for part in chunk.split_inclusive('\n') {
            if let Some(stripped) = part.strip_suffix('\n') {
                self.push_bounded(stripped.trim_end_matches('\r'));
                let line = std::mem::replace(
                    &mut self.line_buffer,
                    Zeroizing::new(String::new()),
                );
                outcomes.extend(self.evaluate_line(&line, now_ms, is_prod));
            } else {
                self.push_bounded(part);
            }
        }
        outcomes
    }

    

    fn push_bounded(&mut self, slice: &str) {
        if self.line_buffer.len() >= self.max_line_bytes {
            return;
        }
        let remaining = self.max_line_bytes - self.line_buffer.len();
        let capped = truncate_to_utf8_bytes(slice, remaining);
        self.line_buffer.push_str(&capped);
    }

    fn evaluate_line(
        &mut self,
        line: &Zeroizing<String>,
        now_ms: u64,
        is_prod: bool,
    ) -> Vec<TriggerOutcome> {
        let cleaned = Zeroizing::new(strip_ansi_escapes(line.as_str()));
        let mut outcomes = Vec::new();
        for rule in &mut self.rules {
            if !rule.enabled {
                continue;
            }
            if let Some(prev_ms) = rule.last_fired_ms {
                if now_ms.saturating_sub(prev_ms) < rule.cooldown_ms {
                    continue;
                }
            }
            let Some(found) = rule.regex.find(cleaned.as_str()) else {
                continue;
            };
            if found.is_empty() {
                continue;
            }
            rule.last_fired_ms = Some(now_ms);
            let outcome = match &rule.action {
                TriggerAction::Notify { title, message } => TriggerOutcome::Notify {
                    
                    title: title.clone(),
                    message: message.clone(),
                },
                TriggerAction::HighlightTab { color_rgb } => TriggerOutcome::HighlightTab {
                    
                    color_rgb: *color_rgb,
                },
                TriggerAction::RunCommand { command } => {
                    if is_prod {
                        TriggerOutcome::BlockedProdAutoExec {
                            
                        }
                    } else {
                        TriggerOutcome::RunCommand {
                            
                            command: command.clone(),
                        }
                    }
                }
            };
            outcomes.push(outcome);
        }
        outcomes
    }
}

pub fn strip_ansi_escapes(input: &str) -> String {
    if !input.contains('\x1b') && !input.contains('\u{009b}') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'P' | b'X' | b'^' | b'_' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/' | b'#' => {
                    i += 1;
                    if i < bytes.len() {
                        if let Some(next_ch) = input.get(i..).and_then(|s| s.chars().next()) {
                            i += next_ch.len_utf8();
                        } else {
                            while i < bytes.len() && !input.is_char_boundary(i) {
                                i += 1;
                            }
                        }
                    }
                }
                _ => {
                    if let Some(next_ch) = input.get(i..).and_then(|s| s.chars().next()) {
                        i += next_ch.len_utf8();
                    } else {
                        i += 1;
                        while i < bytes.len() && !input.is_char_boundary(i) {
                            i += 1;
                        }
                    }
                }
            }
            while i < bytes.len() && !input.is_char_boundary(i) {
                i += 1;
            }
            continue;
        }
        let Some(ch) = input.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };
        if ch == '\u{009b}' {
            i += ch.len_utf8();
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            while i < bytes.len() && !input.is_char_boundary(i) {
                i += 1;
            }
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn truncate_to_utf8_bytes(input: &str, max_bytes: usize) -> Zeroizing<String> {
    if input.len() <= max_bytes {
        return Zeroizing::new(input.to_string());
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    Zeroizing::new(input[..end].to_string())
}


