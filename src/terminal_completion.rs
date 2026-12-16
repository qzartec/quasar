use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{Key, Modifiers};
use serde::{Deserialize, Serialize};

pub const COMMAND_HISTORY_FILE: &str = "command-history.json";
const MAX_HISTORY_ENTRIES: usize = 2000;
const MAX_COMMAND_LEN: usize = 4096;
const MAX_DIR_ENTRIES: usize = 512;
const MAX_GIT_REFS: usize = 512;
const MAX_CANDIDATES: usize = 64;
const LOCAL_FS_CACHE_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionMode {
    Off,
    Inline,
    List,
    #[default]
    Hybrid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompletionGate {
    pub alternate_screen: bool,
    pub password_prompt_active: bool,
    pub ime_composing: bool,
    pub zmodem_active: bool,
    pub copy_mode_active: bool,
    pub command_running: bool,
}

impl CompletionGate {
    pub fn allows(&self) -> bool {
        !self.alternate_screen
            && !self.password_prompt_active
            && !self.ime_composing
            && !self.zmodem_active
            && !self.copy_mode_active
            && !self.command_running
    }
}



#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionCandidate {
    pub text: String,
    pub display: String,
    
    pub score: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionKeyAction {
    PassThrough,
    Consumed,
    OpenPopup,
    AcceptFull(String),
    AcceptWord(String),
    AcceptCandidate(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub command: String,
    pub count: u32,
    pub last_used_unix: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandHistory {
    pub entries: Vec<HistoryEntry>,
}

impl CommandHistory {
    pub fn load() -> Self {
        crate::storage::load(COMMAND_HISTORY_FILE).unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        crate::storage::save(COMMAND_HISTORY_FILE, self)
    }

    

    

    pub fn record(&mut self, raw_command: &str) -> bool {
        self.record_at(raw_command, now_unix_secs())
    }

    pub fn record_at(&mut self, raw_command: &str, timestamp_unix: u64) -> bool {
        if !should_record_command(raw_command) {
            return false;
        }
        let cleaned = raw_command.trim_end_matches(['\r', '\n']);
        if let Some(pos) = self.entries.iter().position(|e| e.command == cleaned) {
            let mut entry = self.entries.remove(pos);
            entry.count = entry.count.saturating_add(1);
            entry.last_used_unix = timestamp_unix;
            self.entries.push(entry);
        } else {
            self.entries.push(HistoryEntry {
                command: cleaned.to_string(),
                count: 1,
                last_used_unix: timestamp_unix,
            });
            if self.entries.len() > MAX_HISTORY_ENTRIES {
                let overflow = self.entries.len() - MAX_HISTORY_ENTRIES;
                self.entries.drain(0..overflow);
            }
        }
        true
    }

    pub fn matching_prefix<'a>(&'a self, prefix: &str) -> Vec<&'a HistoryEntry> {
        if prefix.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .rev()
            .filter(|e| e.command.starts_with(prefix) && e.command.len() > prefix.len())
            .collect()
    }
}

pub fn should_record_command(raw_command: &str) -> bool {
    if raw_command.is_empty() {
        return false;
    }
    if raw_command.starts_with(char::is_whitespace) {
        return false;
    }
    let cleaned = raw_command.trim_end_matches(['\r', '\n']);
    if cleaned.is_empty() || cleaned.len() > MAX_COMMAND_LEN {
        return false;
    }
    !is_command_secret(cleaned)
}

pub fn is_command_secret(command: &str) -> bool {
    let mut guard = crate::ai_security::ContextGuard::default();
    let sanitized = guard.sanitize(command);
    sanitized.blocked || sanitized.redactions > 0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedPathEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ExplorerDirCache {
    directories: HashMap<String, Vec<CachedPathEntry>>,
}

impl ExplorerDirCache {
    pub fn insert_dir(&mut self, remote_dir: &str, entries: Vec<CachedPathEntry>) {
        self.directories
            .insert(normalize_remote_dir(remote_dir), entries);
    }

    pub fn entries_for_dir(&self, remote_dir: &str) -> &[CachedPathEntry] {
        let key = normalize_remote_dir(remote_dir);
        self.directories.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn normalize_remote_dir(dir: &str) -> String {
    let trimmed = dir.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }
    trimmed.trim_end_matches('/').to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalCwdSnapshot {
    pub cwd: PathBuf,
    pub entries: Vec<CachedPathEntry>,
    pub subdir_entries: HashMap<String, Vec<CachedPathEntry>>,
    pub git_refs: Vec<String>,
    pub project_scripts: ProjectScripts,
}

impl LocalCwdSnapshot {
    pub fn collect_blocking(cwd: &Path) -> Self {
        Self {
            cwd: cwd.to_path_buf(),
            entries: read_local_dir_entries_blocking(cwd),
            subdir_entries: HashMap::new(),
            git_refs: parse_git_refs(cwd),
            project_scripts: parse_project_scripts(cwd),
        }
    }
}

#[derive(Default)]
struct LocalFsCache {
    snapshot: Option<(LocalCwdSnapshot, Instant)>,
    pending_cwd: Option<PathBuf>,
    pending_rx: Option<mpsc::Receiver<LocalCwdSnapshot>>,
    pending_subdir: Option<(PathBuf, String)>,
    pending_subdir_rx: Option<mpsc::Receiver<(PathBuf, String, Vec<CachedPathEntry>)>>,
}

impl Clone for LocalFsCache {
    fn clone(&self) -> Self {
        Self {
            snapshot: self.snapshot.clone(),
            pending_cwd: None,
            pending_rx: None,
            pending_subdir: None,
            pending_subdir_rx: None,
        }
    }
}

impl std::fmt::Debug for LocalFsCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalFsCache")
            .field("snapshot", &self.snapshot.as_ref().map(|(s, _)| &s.cwd))
            .field("pending_cwd", &self.pending_cwd)
            .finish()
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompletionContext {
    pub is_remote: bool,
    pub local_cwd: Option<PathBuf>,
    pub remote_cwd: Option<String>,
    pub ssh_explorer_cache: ExplorerDirCache,
    pub saved_hosts: Vec<String>,
    pub wsl_distros: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct CompletionEngine {
    pub mode: CompletionMode,
    pub history: CommandHistory,
    pub popup_open: bool,
    pub candidates: Vec<CompletionCandidate>,
    pub selected: usize,
    pub ghost_suffix: Option<String>,
    local_cache: LocalFsCache,
}

impl CompletionEngine {
    

    pub fn refresh_local_cwd_async(&mut self, cwd: Option<PathBuf>) {
        self.refresh_local_cwd_async_with_ctx(cwd, None);
    }

    pub fn refresh_local_cwd_async_with_ctx(
        &mut self,
        cwd: Option<PathBuf>,
        repaint_ctx: Option<eframe::egui::Context>,
    ) {
        self.poll_local_cache();
        let Some(target_cwd) = cwd else {
            self.local_cache.pending_cwd = None;
            self.local_cache.pending_rx = None;
            return;
        };
        if let Some((snap, fetched_at)) = &self.local_cache.snapshot {
            if snap.cwd == target_cwd && fetched_at.elapsed() < LOCAL_FS_CACHE_TTL {
                return;
            }
        }
        if self.local_cache.pending_cwd.as_ref() == Some(&target_cwd) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let worker_cwd = target_cwd.clone();
        if std::thread::Builder::new()
            .name("completion-fs".into())
            .spawn(move || {
                let snapshot = LocalCwdSnapshot::collect_blocking(&worker_cwd);
                let _ = tx.send(snapshot);
                if let Some(ctx) = repaint_ctx {
                    ctx.request_repaint();
                }
            })
            .is_ok()
        {
            self.local_cache.pending_cwd = Some(target_cwd);
            self.local_cache.pending_rx = Some(rx);
        }
    }

    pub fn request_local_subdir_async(
        &mut self,
        base_cwd: PathBuf,
        sub_prefix: String,
        repaint_ctx: Option<eframe::egui::Context>,
    ) {
        if sub_prefix.is_empty() {
            return;
        }
        if let Some((snap, fetched_at)) = &self.local_cache.snapshot {
            if snap.cwd == base_cwd
                && fetched_at.elapsed() < LOCAL_FS_CACHE_TTL
                && snap.subdir_entries.contains_key(&sub_prefix)
            {
                return;
            }
        }
        if self.local_cache.pending_subdir.as_ref() == Some(&(base_cwd.clone(), sub_prefix.clone()))
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let worker_base = base_cwd.clone();
        let worker_sub = sub_prefix.clone();
        if std::thread::Builder::new()
            .name("completion-fs-sub".into())
            .spawn(move || {
                let sub_path = Path::new(&worker_sub);
                let target = if sub_path.is_absolute() {
                    sub_path.to_path_buf()
                } else {
                    worker_base.join(sub_path)
                };
                let entries = read_local_dir_entries_blocking(&target);
                let _ = tx.send((worker_base, worker_sub, entries));
                if let Some(ctx) = repaint_ctx {
                    ctx.request_repaint();
                }
            })
            .is_ok()
        {
            self.local_cache.pending_subdir = Some((base_cwd, sub_prefix));
            self.local_cache.pending_subdir_rx = Some(rx);
        }
    }

    pub fn poll_local_cache(&mut self) -> bool {
        let mut updated = false;
        if let Some(rx) = &self.local_cache.pending_rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.local_cache.snapshot = Some((snapshot, Instant::now()));
                    self.local_cache.pending_cwd = None;
                    self.local_cache.pending_rx = None;
                    updated = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.local_cache.pending_cwd = None;
                    self.local_cache.pending_rx = None;
                }
            }
        }
        if let Some(rx) = &self.local_cache.pending_subdir_rx {
            match rx.try_recv() {
                Ok((base_cwd, sub_prefix, entries)) => {
                    if let Some((snap, _)) = &mut self.local_cache.snapshot {
                        if snap.cwd == base_cwd {
                            snap.subdir_entries.insert(sub_prefix, entries);
                            updated = true;
                        }
                    }
                    self.local_cache.pending_subdir = None;
                    self.local_cache.pending_subdir_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.local_cache.pending_subdir = None;
                    self.local_cache.pending_subdir_rx = None;
                }
            }
        }
        updated
    }

    pub fn cached_local_snapshot(&self) -> Option<&LocalCwdSnapshot> {
        self.local_cache.snapshot.as_ref().map(|(snap, _)| snap)
    }

    pub fn invalidate_local_cache(&mut self) {
        self.local_cache.snapshot = None;
        self.local_cache.pending_cwd = None;
        self.local_cache.pending_rx = None;
        self.local_cache.pending_subdir = None;
        self.local_cache.pending_subdir_rx = None;
    }

    pub fn clear(&mut self) {
        self.popup_open = false;
        self.candidates.clear();
        self.selected = 0;
        self.ghost_suffix = None;
    }

    pub fn update(&mut self, input: &str, ctx: &CompletionContext, gate: &CompletionGate) {
        self.poll_local_cache();
        if !gate.allows() || self.mode == CompletionMode::Off || input.is_empty() {
            self.clear();
            return;
        }
        if !ctx.is_remote {
            if let Some(cwd) = ctx.local_cwd.as_ref() {
                self.refresh_local_cwd_async(Some(cwd.clone()));
                let (_, token) = split_last_token(input);
                if let Some(pos) = token.rfind(['/', '\\']) {
                    let sub_prefix = token[..=pos].to_string();
                    self.request_local_subdir_async(cwd.clone(), sub_prefix, None);
                }
            }
        }
        let candidates = gather_candidates_with_local_cache(
            input,
            &self.history,
            ctx,
            self.cached_local_snapshot(),
        );
        self.ghost_suffix = match self.mode {
            CompletionMode::Inline | CompletionMode::Hybrid => {
                compute_ghost_suffix(input, &candidates)
            }
            CompletionMode::Off | CompletionMode::List => None,
        };
        self.candidates = candidates;
        if self.candidates.is_empty() {
            self.selected = 0;
            self.popup_open = false;
        } else if self.selected >= self.candidates.len() {
            self.selected = 0;
        }
    }

    pub fn handle_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        gate: &CompletionGate,
    ) -> CompletionKeyAction {
        if !gate.allows() || self.mode == CompletionMode::Off {
            return CompletionKeyAction::PassThrough;
        }
        if key == Key::Space && modifiers.ctrl && !modifiers.alt && !modifiers.shift {
            if matches!(self.mode, CompletionMode::List | CompletionMode::Hybrid) {
                if !self.candidates.is_empty() {
                    self.popup_open = !self.popup_open;
                    self.selected = 0;
                    return CompletionKeyAction::OpenPopup;
                }
            }
            return CompletionKeyAction::PassThrough;
        }
        if self.popup_open {
            match key {
                Key::ArrowDown if !modifiers.ctrl && !modifiers.alt => {
                    if !self.candidates.is_empty() {
                        self.selected = (self.selected + 1) % self.candidates.len();
                    }
                    return CompletionKeyAction::Consumed;
                }
                Key::ArrowUp if !modifiers.ctrl && !modifiers.alt => {
                    if !self.candidates.is_empty() {
                        self.selected = if self.selected == 0 {
                            self.candidates.len() - 1
                        } else {
                            self.selected - 1
                        };
                    }
                    return CompletionKeyAction::Consumed;
                }
                Key::Tab | Key::Enter if !modifiers.ctrl && !modifiers.alt => {
                    if let Some(candidate) = self.candidates.get(self.selected).cloned() {
                        self.popup_open = false;
                        return CompletionKeyAction::AcceptCandidate(candidate.text);
                    }
                    return CompletionKeyAction::PassThrough;
                }
                Key::Escape if !modifiers.ctrl && !modifiers.alt => {
                    self.popup_open = false;
                    return CompletionKeyAction::Consumed;
                }
                _ => {}
            }
        }
        if matches!(self.mode, CompletionMode::Inline | CompletionMode::Hybrid) {
            if let Some(suffix) = self.ghost_suffix.as_deref() {
                if !suffix.is_empty() {
                    if key == Key::ArrowRight && modifiers.ctrl && !modifiers.alt && !modifiers.shift
                    {
                        let word = take_next_word(suffix);
                        if !word.is_empty() {
                            return CompletionKeyAction::AcceptWord(word);
                        }
                    }
                    if matches!(key, Key::ArrowRight | Key::End)
                        && !modifiers.ctrl
                        && !modifiers.alt
                        && !modifiers.shift
                    {
                        let full = suffix.to_string();
                        self.ghost_suffix = None;
                        return CompletionKeyAction::AcceptFull(full);
                    }
                }
            }
        }
        CompletionKeyAction::PassThrough
    }
}

fn take_next_word(suffix: &str) -> String {
    let mut end = 0usize;
    let mut seen_non_space = false;
    for (idx, ch) in suffix.char_indices() {
        if ch.is_whitespace() || matches!(ch, '/' | '\\' | '-' | '.') {
            if seen_non_space {
                end = idx + ch.len_utf8();
                break;
            }
        } else {
            seen_non_space = true;
        }
        end = idx + ch.len_utf8();
    }
    suffix[..end].to_string()
}

fn compute_ghost_suffix(input: &str, candidates: &[CompletionCandidate]) -> Option<String> {
    candidates
        .iter()
        .find_map(|c| c.text.strip_prefix(input).filter(|s| !s.is_empty()))
        .map(str::to_string)
}



pub fn gather_candidates_with_local_cache(
    input: &str,
    history: &CommandHistory,
    ctx: &CompletionContext,
    local_cache: Option<&LocalCwdSnapshot>,
) -> Vec<CompletionCandidate> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    for entry in history.matching_prefix(input).into_iter().take(16) {
        if seen.insert(entry.command.clone()) {
            out.push(CompletionCandidate {
                text: entry.command.clone(),
                display: entry.command.clone(),
                
                score: 1000u32.saturating_add(entry.count.min(200)),
            });
        }
    }

    let (line_prefix, token) = split_last_token(input);
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let first_cmd = tokens.first().copied().unwrap_or("");
    let ends_with_space = input.ends_with(char::is_whitespace);

    if tokens.len() > 1 || (tokens.len() == 1 && ends_with_space) {
        for item in builtin_subcommands_and_flags(first_cmd, token) {
            let full = format!("{line_prefix}{item}");
            if seen.insert(full.clone()) {
                out.push(CompletionCandidate {
                    text: full,
                    display: item.to_string(),
                    
                    score: 750,
                });
            }
        }

        if first_cmd == "git" && !ctx.is_remote {
            if let Some(snap) = matching_local_snapshot(ctx, local_cache) {
                for git_ref in &snap.git_refs {
                    if git_ref.starts_with(token) {
                        let full = format!("{line_prefix}{git_ref}");
                        if seen.insert(full.clone()) {
                            out.push(CompletionCandidate {
                                text: full,
                                display: git_ref.clone(),
                                
                                score: 820,
                            });
                        }
                    }
                }
            }
        }

        if !ctx.is_remote {
            if let Some(snap) = matching_local_snapshot(ctx, local_cache) {
                let scripts = &snap.project_scripts;
                let matching_scripts = match first_cmd {
                    "cargo" => scripts.cargo.as_slice(),
                    "npm" | "pnpm" | "yarn" | "bun" => scripts.package_json.as_slice(),
                    "make" => scripts.makefile.as_slice(),
                    "just" => scripts.justfile.as_slice(),
                    _ => &[],
                };
                for target in matching_scripts {
                    if target.starts_with(token) {
                        let full = format!("{line_prefix}{target}");
                        if seen.insert(full.clone()) {
                            out.push(CompletionCandidate {
                                text: full,
                                display: target.clone(),
                                
                                score: 840,
                            });
                        }
                    }
                }
            }
        }

        if matches!(
            first_cmd,
            "ssh" | "scp" | "sftp" | "rsync" | "ping" | "mosh" | "telnet"
        ) {
            for host in &ctx.saved_hosts {
                if host.starts_with(token) {
                    let full = format!("{line_prefix}{host}");
                    if seen.insert(full.clone()) {
                        out.push(CompletionCandidate {
                            text: full,
                            display: host.clone(),
                            
                            score: 860,
                        });
                    }
                }
            }
        }

        if first_cmd == "wsl" || first_cmd == "wsl.exe" {
            let prev = if ends_with_space {
                tokens.last().copied().unwrap_or("")
            } else {
                tokens.len().checked_sub(2).and_then(|i| tokens.get(i).copied()).unwrap_or("")
            };
            if matches!(prev, "-d" | "--distribution" | "-t" | "--terminate") {
                for distro in &ctx.wsl_distros {
                    if distro.starts_with(token) {
                        let full = format!("{line_prefix}{distro}");
                        if seen.insert(full.clone()) {
                            out.push(CompletionCandidate {
                                text: full,
                                display: distro.clone(),
                                
                                score: 850,
                            });
                        }
                    }
                }
            }
        }

        for entry in list_path_entries(ctx, local_cache, token) {
            let suffix = if entry.is_dir { "/" } else { "" };
            let display = format!("{}{}", entry.name, suffix);
            let full = format!("{line_prefix}{display}");
            if seen.insert(full.clone()) {
                out.push(CompletionCandidate {
                    text: full,
                    display,
                    
                    score: 700,
                });
            }
        }
    } else {
        for cmd in BUILTIN_TOP_COMMANDS {
            if cmd.starts_with(token) && cmd.len() > token.len() {
                let full = format!("{line_prefix}{cmd}");
                if seen.insert(full.clone()) {
                    out.push(CompletionCandidate {
                        text: full,
                        display: (*cmd).to_string(),
                        
                        score: 650,
                    });
                }
            }
        }
    }

    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.text.cmp(&b.text)));
    out.truncate(MAX_CANDIDATES);
    out
}

fn split_last_token(input: &str) -> (&str, &str) {
    match input.rfind(char::is_whitespace) {
        Some(idx) => {
            let split = idx + input[idx..].chars().next().map_or(1, char::len_utf8);
            (&input[..split], &input[split..])
        }
        None => ("", input),
    }
}

fn matching_local_snapshot<'a>(
    ctx: &CompletionContext,
    local_cache: Option<&'a LocalCwdSnapshot>,
) -> Option<&'a LocalCwdSnapshot> {
    let snap = local_cache?;
    match ctx.local_cwd.as_deref() {
        Some(cwd) if snap.cwd == cwd => Some(snap),
        None => Some(snap),
        _ => None,
    }
}

fn read_local_dir_entries_blocking(dir: &Path) -> Vec<CachedPathEntry> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in read_dir.flatten().take(MAX_DIR_ENTRIES) {
        let name = item.file_name().to_string_lossy().into_owned();
        let is_dir = item.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        entries.push(CachedPathEntry { name, is_dir });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn list_path_entries(
    ctx: &CompletionContext,
    local_cache: Option<&LocalCwdSnapshot>,
    token: &str,
) -> Vec<CachedPathEntry> {
    if ctx.is_remote {
        let Some(remote_cwd) = ctx.remote_cwd.as_deref() else {
            return Vec::new();
        };
        let (sub_prefix, leaf_prefix) = match token.rfind('/') {
            Some(pos) => (&token[..=pos], &token[pos + 1..]),
            None => ("", token),
        };
        let lookup_dir = if sub_prefix.is_empty() {
            remote_cwd.to_string()
        } else if sub_prefix.starts_with('/') {
            sub_prefix.to_string()
        } else {
            format!("{}/{}", normalize_remote_dir(remote_cwd), sub_prefix)
        };
        return ctx
            .ssh_explorer_cache
            .entries_for_dir(&lookup_dir)
            .iter()
            .filter(|e| e.name.starts_with(leaf_prefix))
            .take(MAX_DIR_ENTRIES)
            .map(|e| CachedPathEntry {
                name: format!("{sub_prefix}{}", e.name),
                is_dir: e.is_dir,
            })
            .collect();
    }

    let Some(snap) = matching_local_snapshot(ctx, local_cache) else {
        return Vec::new();
    };
    let (sub_prefix, leaf_prefix) = match token.rfind(['/', '\\']) {
        Some(pos) => (&token[..=pos], &token[pos + 1..]),
        None => ("", token),
    };
    let source_entries = if sub_prefix.is_empty() {
        snap.entries.as_slice()
    } else {
        snap.subdir_entries
            .get(sub_prefix)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    };
    source_entries
        .iter()
        .filter(|e| e.name.starts_with(leaf_prefix))
        .take(MAX_DIR_ENTRIES)
        .map(|e| CachedPathEntry {
            name: format!("{sub_prefix}{}", e.name),
            is_dir: e.is_dir,
        })
        .collect()
}

pub fn find_git_dir(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        let candidate = dir.join(".git");
        if candidate.is_dir() {
            return Some(candidate);
        }
        if candidate.is_file() {
            if let Ok(text) = std::fs::read_to_string(&candidate) {
                if let Some(rest) = text.trim().strip_prefix("gitdir:") {
                    let target = PathBuf::from(rest.trim());
                    return Some(if target.is_absolute() {
                        target
                    } else {
                        dir.join(target)
                    });
                }
            }
        }
        current = dir.parent();
    }
    None
}

pub fn parse_git_refs(start: &Path) -> Vec<String> {
    let Some(git_dir) = find_git_dir(start) else {
        return Vec::new();
    };
    let mut refs = BTreeSet::new();

    if let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) {
        let trimmed = head.trim();
        if let Some(target) = trimmed.strip_prefix("ref:") {
            if let Some(short) = shorten_git_ref(target.trim()) {
                refs.insert(short);
            }
        }
    }

    if let Ok(packed) = std::fs::read_to_string(git_dir.join("packed-refs")) {
        for line in packed.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            if let Some((_, ref_name)) = line.split_once(char::is_whitespace) {
                if let Some(short) = shorten_git_ref(ref_name.trim()) {
                    refs.insert(short);
                    if refs.len() >= MAX_GIT_REFS {
                        break;
                    }
                }
            }
        }
    }

    for subdir in ["refs/heads", "refs/tags", "refs/remotes"] {
        let root = git_dir.join(subdir);
        if root.is_dir() {
            collect_loose_refs(&root, &root, &mut refs, 0);
        }
    }

    refs.into_iter().take(MAX_GIT_REFS).collect()
}

fn shorten_git_ref(full: &str) -> Option<String> {
    for prefix in ["refs/heads/", "refs/tags/", "refs/remotes/"] {
        if let Some(rest) = full.strip_prefix(prefix) {
            if !rest.is_empty() && !rest.ends_with("/HEAD") {
                return Some(rest.to_string());
            }
        }
    }
    None
}

fn collect_loose_refs(root: &Path, dir: &Path, out: &mut BTreeSet<String>, depth: usize) {
    if depth > 4 || out.len() >= MAX_GIT_REFS {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        if out.len() >= MAX_GIT_REFS {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_loose_refs(root, &path, out, depth + 1);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let name = rel.to_string_lossy().replace('\\', "/");
                if !name.is_empty() && !name.ends_with("/HEAD") && name != "HEAD" {
                    out.insert(name);
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectScripts {
    pub cargo: Vec<String>,
    pub package_json: Vec<String>,
    pub makefile: Vec<String>,
    pub justfile: Vec<String>,
}

pub fn parse_project_scripts(dir: &Path) -> ProjectScripts {
    let mut scripts = ProjectScripts::default();

    let cargo_path = dir.join("Cargo.toml");
    if let Ok(content) = std::fs::read_to_string(&cargo_path) {
        scripts.cargo = parse_cargo_toml_targets(&content);
    }

    let pkg_path = dir.join("package.json");
    if let Ok(content) = std::fs::read_to_string(&pkg_path) {
        scripts.package_json = parse_package_json_scripts(&content);
    }

    for name in ["Makefile", "makefile", "GNUmakefile"] {
        let path = dir.join(name);
        if let Ok(content) = std::fs::read_to_string(&path) {
            scripts.makefile = parse_makefile_targets(&content);
            break;
        }
    }

    for name in ["justfile", "Justfile", ".justfile"] {
        let path = dir.join(name);
        if let Ok(content) = std::fs::read_to_string(&path) {
            scripts.justfile = parse_justfile_recipes(&content);
            break;
        }
    }

    scripts
}

pub fn parse_cargo_toml_targets(content: &str) -> Vec<String> {
    let mut items = BTreeSet::new();
    let mut section = String::new();
    for raw_line in content.lines() {
        let line = strip_hash_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line.trim_matches(['[', ']']).trim().to_string();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            match section.as_str() {
                "bin" | "example" | "bench" | "test" if key == "name" => {
                    if let Some(parsed) = unquote_toml_string(value) {
                        items.insert(parsed);
                    }
                }
                "features" if !key.is_empty() && key != "default" => {
                    items.insert(key.to_string());
                }
                _ => {}
            }
        }
    }
    items.into_iter().collect()
}

pub fn parse_package_json_scripts(content: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(content) else {
        return Vec::new();
    };
    let Some(map) = val.get("scripts").and_then(serde_json::Value::as_object) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = map.keys().cloned().collect();
    keys.sort();
    keys
}

pub fn parse_makefile_targets(content: &str) -> Vec<String> {
    let mut targets = BTreeSet::new();
    for line in content.lines() {
        if line.is_empty() || line.starts_with([' ', '\t', '#']) {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        if rhs.starts_with('=') {
            continue;
        }
        let lhs = lhs.trim();
        if lhs.is_empty() || lhs.contains('=') || lhs.contains('$') {
            continue;
        }
        for target in lhs.split_whitespace() {
            if !target.starts_with('.')
                && target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                targets.insert(target.to_string());
            }
        }
    }
    targets.into_iter().collect()
}

pub fn parse_justfile_recipes(content: &str) -> Vec<String> {
    let mut recipes = BTreeSet::new();
    for line in content.lines() {
        if line.is_empty() || line.starts_with([' ', '\t', '#']) {
            continue;
        }
        let trimmed = line.trim_start_matches('@');
        if trimmed.starts_with("set ")
            || trimmed.starts_with("alias ")
            || trimmed.starts_with("export ")
            || trimmed.starts_with("import ")
            || trimmed.starts_with("mod ")
        {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            continue;
        };
        if rhs.starts_with('=') {
            continue;
        }
        if let Some(name) = lhs.split_whitespace().next() {
            if !name.is_empty()
                && name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                recipes.insert(name.to_string());
            }
        }
    }
    recipes.into_iter().collect()
}

fn strip_hash_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_string(val: &str) -> Option<String> {
    if val.len() >= 2
        && ((val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\'')))
    {
        Some(val[1..val.len() - 1].to_string())
    } else {
        None
    }
}

const BUILTIN_TOP_COMMANDS: &[&str] = &[
    "git",
    "docker",
    "kubectl",
    "systemctl",
    "journalctl",
    "cargo",
    "ssh",
    "scp",
    "sftp",
    "wsl",
    "make",
    "just",
    "npm",
];

pub fn builtin_subcommands_and_flags(command: &str, token_prefix: &str) -> Vec<&'static str> {
    let dict: &[&str] = match command {
        "git" => &[
            "status",
            "diff",
            "add",
            "commit",
            "checkout",
            "switch",
            "branch",
            "merge",
            "rebase",
            "pull",
            "push",
            "fetch",
            "log",
            "stash",
            "reset",
            "restore",
            "cherry-pick",
            "tag",
            "worktree",
            "clone",
            "init",
            "--amend",
            "--no-edit",
            "--force-with-lease",
            "--oneline",
            "--graph",
            "--stat",
            "--staged",
            "--cached",
            "--all",
            "--hard",
            "--soft",
            "--rebase",
            "--autostash",
            "--prune",
            "--tags",
        ],
        "docker" => &[
            "ps",
            "images",
            "run",
            "exec",
            "logs",
            "build",
            "compose",
            "pull",
            "push",
            "stop",
            "start",
            "restart",
            "rm",
            "rmi",
            "inspect",
            "network",
            "volume",
            "system",
            "cp",
            "stats",
            "--rm",
            "-it",
            "--name",
            "--follow",
            "--tail",
            "--all",
            "--prune",
            "--no-cache",
        ],
        "kubectl" => &[
            "get",
            "describe",
            "logs",
            "exec",
            "apply",
            "delete",
            "edit",
            "scale",
            "rollout",
            "port-forward",
            "top",
            "config",
            "cp",
            "events",
            "explain",
            "pods",
            "deployments",
            "services",
            "nodes",
            "namespaces",
            "ingresses",
            "configmaps",
            "statefulsets",
            "daemonsets",
            "jobs",
            "cronjobs",
            "--namespace",
            "--all-namespaces",
            "--output",
            "--watch",
            "--selector",
            "--previous",
            "--tail",
        ],
        "systemctl" => &[
            "status",
            "start",
            "stop",
            "restart",
            "reload",
            "enable",
            "disable",
            "is-active",
            "is-enabled",
            "daemon-reload",
            "list-units",
            "list-unit-files",
            "list-timers",
            "failed",
            "cat",
            "edit",
            "mask",
            "unmask",
            "--user",
            "--now",
            "--no-pager",
            "--type=service",
            "--state=failed",
            "--all",
        ],
        "journalctl" => &[
            "-u",
            "--unit",
            "-f",
            "--follow",
            "-n",
            "--lines",
            "-e",
            "--pager-end",
            "-b",
            "--boot",
            "-p",
            "--priority",
            "--since",
            "--until",
            "--user",
            "--no-pager",
            "--disk-usage",
            "--vacuum-time",
            "-k",
            "--dmesg",
            "-o",
            "--output",
        ],
        _ => &[],
    };
    dict.iter()
        .copied()
        .filter(|entry| entry.starts_with(token_prefix))
        .collect()
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}


