use anyhow::{bail, Context, Result};
use chrono::{Datelike, Local, NaiveDateTime, Offset, TimeZone, Timelike};
use eframe::egui;
use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const FILE_NAME: &str = "crontab.json";
const CONFIG_FILE_NAME: &str = "scheduler-config.json";
const MAX_CATCHUP_MINUTES: i64 = 180;
pub const DEFAULT_MAX_RUNTIME_SECS: u64 = 300;

fn default_max_runtime_secs() -> u64 {
    DEFAULT_MAX_RUNTIME_SECS
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JobRuntimeConfig {
    #[serde(default = "default_max_runtime_secs")]
    pub max_runtime_secs: u64,
}

impl Default for JobRuntimeConfig {
    fn default() -> Self {
        Self {
            max_runtime_secs: DEFAULT_MAX_RUNTIME_SECS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct JobKey {
    minute: u64,
    hour: u64,
    day: u64,
    month: u64,
    weekday: u64,
    day_wildcard: bool,
    weekday_wildcard: bool,
    command: String,
}

struct Job {
    line: usize,
    minute: u64,
    hour: u64,
    day: u64,
    month: u64,
    weekday: u64,
    day_wildcard: bool,
    weekday_wildcard: bool,
    command: String,
    max_runtime_secs: Option<u64>,
}

impl Job {
    fn key(&self) -> JobKey {
        JobKey {
            minute: self.minute,
            hour: self.hour,
            day: self.day,
            month: self.month,
            weekday: self.weekday,
            day_wildcard: self.day_wildcard,
            weekday_wildcard: self.weekday_wildcard,
            command: self.command.clone(),
        }
    }

    fn matches_naive(&self, now: NaiveDateTime) -> bool {
        let contains = |mask, value| mask & (1u64 << value) != 0u64;
        let day = contains(self.day, now.day());
        let weekday = contains(self.weekday, now.weekday().num_days_from_sunday());
        let date = if self.day_wildcard || self.weekday_wildcard {
            day && weekday
        } else {
            day || weekday
        };
        contains(self.minute, now.minute())
            && contains(self.hour, now.hour())
            && contains(self.month, now.month())
            && date
    }

    
}

fn truncate_minute(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_second(0)
        .and_then(|dt| dt.with_nanosecond(0))
        .unwrap_or(dt)
}

struct Running {
    line: usize,
    key: JobKey,
    child: Child,
    started_at: Instant,
    max_runtime_secs: u64,
    #[cfg(windows)]
    _process_tree: Option<crate::process_tree::ProcessTree>,
}

impl Running {
    fn terminate(&mut self) {
        #[cfg(windows)]
        {
            self._process_tree.take();
        }
        #[cfg(unix)]
        {
            let pid = self.child.id();
            if pid > 0 {
                unsafe {
                    libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            }
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        for mut job in self.running.drain(..) {
            job.terminate();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingDiscard {
    Close,
    Reload,
}

pub struct Manager {
    pub visible: bool,
    draft: String,
    saved: String,
    jobs: Vec<Job>,
    config: JobRuntimeConfig,
    enabled: Option<File>,
    running: Vec<Running>,
    history: VecDeque<String>,
    last_local: NaiveDateTime,
    last_offset_secs: i32,
    next_poll: Instant,
    error: String,
    load_failed: bool,
    pending_discard: Option<PendingDiscard>,
}

impl Default for Manager {
    fn default() -> Self {
        let (saved, jobs, error, load_failed) = match crate::storage::load::<String>(FILE_NAME) {
            Ok(saved) => match parse(&saved) {
                Ok(jobs) => (saved, jobs, String::new(), false),
                Err(error) => (saved, Vec::new(), format!("{error:#}"), false),
            },
            Err(error) => (
                String::new(),
                Vec::new(),
                crate::tr_format!("msg.d6a13c82429d835b", error = error),
                true,
            ),
        };
        let config = crate::storage::load::<JobRuntimeConfig>(CONFIG_FILE_NAME).unwrap_or_default();
        let now = Local::now();
        Self {
            visible: false,
            draft: saved.clone(),
            saved,
            jobs,
            config,
            enabled: None,
            running: Vec::new(),
            history: VecDeque::new(),
            last_local: truncate_minute(now.naive_local()),
            last_offset_secs: now.offset().fix().local_minus_utc(),
            next_poll: Instant::now(),
            error,
            load_failed,
            pending_discard: None,
        }
    }
}

impl Manager {
    fn save(&mut self) {
        let result = (|| -> Result<Vec<Job>> {
            let jobs = parse(&self.draft)?;
            let _run_lock = if self.enabled.is_none() {
                Some(run_lock().context(crate::i18n::text("msg.97be522a382eb301"))?)
            } else {
                None
            };
            let lock_path = crate::storage::path("crontab-write.lock")?;
            fs::create_dir_all(
                lock_path
                    .parent()
                    .context(crate::i18n::text("msg.1d2db6e2fa5c6e0a"))?,
            )?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(lock_path)?;
            crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_millis(250))?;
            if crate::storage::load::<String>(FILE_NAME)? != self.saved {
                bail!(crate::i18n::text("msg.cadd11952447729a"));
            }
            crate::storage::save(FILE_NAME, &self.draft)?;
            Ok(jobs)
        })();
        match result {
            Ok(jobs) => {
                self.jobs = jobs;
                self.saved.clone_from(&self.draft);
                self.error.clear();
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    fn reload(&mut self) {
        match crate::storage::load::<String>(FILE_NAME) {
            Ok(saved) => {
                self.load_failed = false;
                self.saved = saved.clone();
                self.draft = saved;
                match parse(&self.saved) {
                    Ok(jobs) => {
                        self.jobs = jobs;
                        self.error.clear();
                    }
                    Err(error) => {
                        self.jobs.clear();
                        self.error = format!("{error:#}");
                    }
                }
            }
            Err(error) => {
                self.load_failed = true;
                self.error = crate::tr_format!("msg.d6a13c82429d835b", error = error);
            }
        }
    }

    fn reset_corrupt_with_backup(&mut self) {
        let result = (|| -> Result<()> {
            let path = crate::storage::path(FILE_NAME)?;
            if path.exists() {
                let ts = chrono::Utc::now().timestamp();
                let backup = path.with_file_name(format!("{FILE_NAME}.corrupt-{ts}.bak"));
                let _ = fs::copy(&path, &backup);
            }
            crate::storage::save(FILE_NAME, &String::new())?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.saved.clear();
                self.draft.clear();
                self.jobs.clear();
                self.load_failed = false;
                self.error.clear();
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    fn enable(&mut self) {
        if crate::enterprise_policy::current().is_airgapped() {
            self.enabled = None;
            self.error = crate::i18n::text("msg.596ebff47c93b467").to_owned();
            return;
        }
        let result = (|| -> Result<File> {
            let lock = run_lock().context(crate::i18n::text("msg.f0a89f80ba6711d8"))?;
            if crate::storage::load::<String>(FILE_NAME)? != self.saved {
                bail!(crate::i18n::text("msg.f00b7000069a8a7f"));
            }
            Ok(lock)
        })();
        match result {
            Ok(lock) => {
                let now = Local::now();
                self.enabled = Some(lock);
                self.last_local = truncate_minute(now.naive_local());
                self.last_offset_secs = now.offset().fix().local_minus_utc();
                self.error.clear();
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    fn effective_max_runtime_secs(&self, job_override: Option<u64>) -> u64 {
        job_override.unwrap_or(self.config.max_runtime_secs)
    }

    pub fn stop_running_job(&mut self, index: usize) -> bool {
        if index >= self.running.len() {
            return false;
        }
        let mut job = self.running.remove(index);
        job.terminate();
        self.record(crate::tr_format!("msg.c3790f59b4bd63dd", line = job.line));
        true
    }

    pub fn stop_all_running(&mut self) {
        let lines: Vec<usize> = self
            .running
            .drain(..)
            .map(|mut job| {
                job.terminate();
                job.line
            })
            .collect();
        for line in lines {
            self.record(crate::tr_format!("msg.ce1f74c4c56c4c6e", line = line));
        }
    }

    pub fn disable(&mut self) {
        self.enabled = None;
        self.stop_all_running();
    }

    fn collect_due_jobs<Tz: TimeZone>(
        &mut self,
        now: &chrono::DateTime<Tz>,
    ) -> Vec<(usize, JobKey, String, Option<u64>)> {
        let now_local = truncate_minute(now.naive_local());
        let now_offset = now.offset().fix().local_minus_utc();
        let delta_mins = now_local
            .signed_duration_since(self.last_local)
            .num_minutes();
        if delta_mins == 0 {
            self.last_offset_secs = now_offset;
            return Vec::new();
        }
        if delta_mins < 0 {
            let is_dst_fallback = now_offset < self.last_offset_secs
                && (self.last_offset_secs - now_offset) <= 7200;
            self.last_offset_secs = now_offset;
            if !is_dst_fallback || delta_mins < -MAX_CATCHUP_MINUTES {
                self.last_local = now_local;
            }
            return Vec::new();
        }
        let prev_local = self.last_local;
        self.last_local = now_local;
        self.last_offset_secs = now_offset;
        let minutes: Vec<NaiveDateTime> = if delta_mins <= MAX_CATCHUP_MINUTES {
            (1..=delta_mins)
                .filter_map(|m| prev_local.checked_add_signed(chrono::Duration::minutes(m)))
                .collect()
        } else {
            vec![now_local]
        };
        let mut seen = HashSet::new();
        let mut due = Vec::new();
        for minute in minutes {
            for job in &self.jobs {
                if job.matches_naive(minute) {
                    let key = job.key();
                    if seen.insert(key.clone()) {
                        due.push((job.line, key, job.command.clone(), job.max_runtime_secs));
                    }
                }
            }
        }
        due
    }

    fn is_job_running(&self, key: &JobKey) -> bool {
        self.running.iter().any(|job| &job.key == key)
    }

    fn record(&mut self, message: String) {
        if self.history.len() == 80 {
            self.history.pop_back();
        }
        self.history
            .push_front(format!("{} · {message}", Local::now().format("%H:%M:%S")));
    }

    pub fn poll(&mut self) {
        let clock = Instant::now();
        if clock < self.next_poll {
            return;
        }
        self.next_poll = clock + Duration::from_millis(250);
        let mut index = 0;
        while index < self.running.len() {
            match self.running[index].child.try_wait() {
                Ok(Some(status)) => {
                    let job = self.running.swap_remove(index);
                    self.record(crate::tr_format!(
                        "msg.12f91b38f05f956b",
                        job.line,
                        status = status
                    ));
                }
                Ok(None) => {
                    let limit = self.running[index].max_runtime_secs;
                    if limit > 0
                        && clock.saturating_duration_since(self.running[index].started_at)
                            >= Duration::from_secs(limit)
                    {
                        let mut job = self.running.swap_remove(index);
                        job.terminate();
                        self.record(crate::tr_format!(
                            "msg.76a597656ed672f5",
                            line = job.line,
                            secs = limit
                        ));
                    } else {
                        index += 1;
                    }
                }
                Err(error) => {
                    let mut job = self.running.swap_remove(index);
                    job.terminate();
                    self.record(crate::tr_format!(
                        "msg.961570f41b4f2606",
                        job.line,
                        error = error
                    ));
                }
            }
        }
        if crate::enterprise_policy::current().is_airgapped() {
            self.disable();
            return;
        }
        if self.enabled.is_none() {
            return;
        }
        let now = Local::now();
        let due = self.collect_due_jobs(&now);
        for (line, key, command, job_timeout) in due {
            if self.running.len() == 8 || self.is_job_running(&key) {
                self.record(crate::tr_format!("msg.469bd236d42700b7", line = line));
                continue;
            }
            let max_runtime_secs = self.effective_max_runtime_secs(job_timeout);
            match spawn_with_tree(&command) {
                Ok((child, process_tree)) => {
                    self.running.push(Running {
                        line,
                        key,
                        child,
                        started_at: clock,
                        max_runtime_secs,
                        #[cfg(windows)]
                        _process_tree: process_tree,
                    });
                    #[cfg(not(windows))]
                    let _ = process_tree;
                    self.record(crate::tr_format!("msg.0a9db34f13cec4ef", line = line));
                }
                Err(error) => self.record(crate::tr_format!(
                    "msg.43b6a228dac07f15",
                    error = error,
                    line = line
                )),
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let mut visible = self.visible;
        let mut request_reload = false;
        let mut request_save_shortcut = false;
        let dirty = self.draft != self.saved;
        let save_confirm_id = egui::Id::unique("scheduler-save-confirm");
        crate::ui_dialogs::Window::new("msg.0fa1b7cf60e1047d")
            .independent(true)
            .open(&mut visible)
            .default_size([700.0, 430.0])
            .show(ctx, |ui| {
                if self.pending_discard.is_none() && !crate::ui_dialogs::modal_is_open(ui.ctx()) {
                    if !self.load_failed
                        && ui.input_mut(|input| {
                            input.consume_shortcut(&egui::KeyboardShortcut::new(
                                egui::Modifiers::COMMAND,
                                egui::Key::S,
                            ))
                        })
                    {
                        request_save_shortcut = true;
                    }
                    if ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::F5)
                    }) {
                        request_reload = true;
                    }
                }
                let airgapped = crate::enterprise_policy::current().is_airgapped();
                if airgapped {
                    crate::ui_widgets::error_notification(
                        ui,
                        crate::i18n::text("msg.596ebff47c93b467"),
                    );
                }
                ui.label(crate::i18n::text("msg.d5cbc572ceb61b13"));
                ui.small(crate::i18n::text("msg.54730e59e2f88024"));
                egui::ScrollArea::vertical()
                    .id_salt("cron-editor")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        crate::ui_widgets::pasteable_multiline(
                            ui,
                            egui::TextEdit::multiline(&mut self.draft)
                                .code_editor()
                                .hint_text(crate::i18n::text("msg.4784ff30555571f4"))
                                .desired_rows(8),
                        );
                    });
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::tr_format!(
                        "msg.d2e5d12df339f2a5",
                        self.jobs.len(),
                        self.running.len()
                    ));
                    ui.label(crate::i18n::text("msg.58024c6dccbe3986"));
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.config.max_runtime_secs)
                                .range(0..=86_400)
                                .suffix(" с"),
                        )
                        .changed()
                    {
                        let _ = crate::storage::save(CONFIG_FILE_NAME, &self.config);
                    }
                    if self.draft != self.saved {
                        ui.small(crate::i18n::text("msg.5688d5d6c239249d"));
                    }
                });
                if !self.running.is_empty() {
                    let mut stop_idx = None;
                    egui::ScrollArea::vertical()
                        .id_salt("cron-running")
                        .max_height(110.0)
                        .show(ui, |ui| {
                            for (idx, job) in self.running.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let elapsed = job.started_at.elapsed().as_secs();
                                    let limit_text = if job.max_runtime_secs == 0 {
                                        "∞".to_owned()
                                    } else {
                                        format!("{} с", job.max_runtime_secs)
                                    };
                                    let preview: String =
                                        job.key.command.chars().take(60).collect();
                                    ui.label(format!(
                                        "#{} · {} с / {} · {}",
                                        job.line, elapsed, limit_text, preview
                                    ));
                                    if ui
                                        .button(crate::i18n::text("msg.44e56520e6c71027"))
                                        .clicked()
                                    {
                                        stop_idx = Some(idx);
                                    }
                                });
                            }
                        });
                    if let Some(idx) = stop_idx {
                        self.stop_running_job(idx);
                    }
                }
                crate::ui_widgets::error_notification(ui, &self.error);
                egui::ScrollArea::vertical()
                    .id_salt("cron-history")
                    .max_height(150.0)
                    .show(ui, |ui| {
                        for item in &self.history {
                            ui.label(item);
                        }
                    });
                let mut save_clicked = false;
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if self.enabled.is_some() {
                        if ui
                            .button(crate::i18n::text("msg.75bbb8c36d4fde10"))
                            .clicked()
                        {
                            self.disable();
                        }
                    } else if ui
                        .add_enabled(
                            !airgapped && !self.jobs.is_empty() && self.draft == self.saved,
                            egui::Button::new(crate::i18n::text("msg.a54eaf37858d1a30")),
                        )
                        .clicked()
                    {
                        self.enable();
                    }
                    if self.load_failed
                        && ui
                            .button(crate::i18n::text("msg.de3eec674f5115d9"))
                            .clicked()
                    {
                        self.reset_corrupt_with_backup();
                    }
                    let reload_label = crate::i18n::text("msg.603e460bf59cac0f");
                    if ui
                        .button(reload_label)
                        .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(reload_label, "F5"))
                        .clicked()
                    {
                        request_reload = true;
                    }
                    let save_label = crate::i18n::text("msg.d5c911ec8d623a33");
                    let save_resp = crate::ui_widgets::primary_enabled(
                        ui,
                        save_label,
                        !self.load_failed,
                    )
                    .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                        save_label, "Ctrl+S",
                    ));
                    save_clicked = save_resp.clicked();
                });
                if crate::ui_widgets::confirm_save(
                    ui.ctx(),
                    save_confirm_id,
                    save_clicked || request_save_shortcut,
                ) {
                    self.save();
                }
            });
        if request_reload {
            if dirty {
                self.pending_discard = Some(PendingDiscard::Reload);
            } else {
                self.reload();
            }
        }
        if !visible {
            if self.draft != self.saved {
                self.pending_discard = Some(PendingDiscard::Close);
                visible = true;
            } else {
                self.pending_discard = None;
            }
        }
        if let Some(action) = self.pending_discard {
            let mut dialog_open = true;
            let mut save_and_proceed = false;
            let mut discard_and_proceed = false;
            let mut cancel = false;
            crate::ui_dialogs::Window::new("msg.1a271400d5dc8ba2")
                .id(egui::Id::unique("scheduler-unsaved-changes"))
                .open(&mut dialog_open)
                .collapsible(false)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.35fb6e3c2ae97d6b"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        discard_and_proceed = ui
                            .button(crate::i18n::text("msg.1811b4de6890b7ab"))
                            .clicked();
                        save_and_proceed = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.b4d30cae52894cf0"),
                            !self.load_failed,
                        )
                        .clicked();
                    });
                    if !cancel && !self.load_failed && crate::ui_widgets::modal_enter_pressed(ui) {
                        save_and_proceed = true;
                    }
                });
            if !dialog_open || cancel {
                self.pending_discard = None;
            } else if save_and_proceed {
                self.save();
                if self.error.is_empty() {
                    self.pending_discard = None;
                    match action {
                        PendingDiscard::Close => visible = false,
                        PendingDiscard::Reload => self.reload(),
                    }
                }
            } else if discard_and_proceed {
                self.pending_discard = None;
                match action {
                    PendingDiscard::Close => {
                        self.draft.clone_from(&self.saved);
                        visible = false;
                    }
                    PendingDiscard::Reload => self.reload(),
                }
            }
        }
        self.visible = visible;
    }
}

fn parse(text: &str) -> Result<Vec<Job>> {
    if text.len() > 256 * 1024 {
        bail!(crate::i18n::text("msg.f993ab736dd28085"));
    }
    let mut jobs = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let line = index + 1;
        if jobs.len() >= 256 {
            bail!(crate::i18n::text("msg.290b01355047ba07"));
        }
        let job = parse_line(raw, line)
            .with_context(|| crate::tr_format!("msg.fe76e8d47135a7ac", line = line))?;
        jobs.push(job);
    }
    Ok(jobs)
}

fn run_lock() -> Result<File> {
    let path = crate::storage::path("crontab-run.lock")?;
    fs::create_dir_all(
        path.parent()
            .context(crate::i18n::text("msg.1d2db6e2fa5c6e0a"))?,
    )?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, Duration::from_secs(2))?;
    Ok(lock)
}

fn parse_line(mut rest: &str, line: usize) -> Result<Job> {
    let mut max_runtime_secs = None;
    if let Some(after_prefix) = rest.strip_prefix("timeout=") {
        let end = after_prefix
            .find(char::is_whitespace)
            .context(crate::i18n::text("msg.ed3ef6e90779b79a"))?;
        let secs = after_prefix[..end]
            .parse::<u64>()
            .context(crate::i18n::text("msg.ed3ef6e90779b79a"))?;
        max_runtime_secs = Some(secs);
        rest = after_prefix[end..].trim_start();
    }
    let mut parts = [""; 5];
    for part in &mut parts {
        let end = rest
            .find(char::is_whitespace)
            .context(crate::i18n::text("msg.ed3ef6e90779b79a"))?;
        *part = &rest[..end];
        rest = rest[end..].trim_start();
    }
    if rest.is_empty() || rest.contains('\0') {
        bail!(crate::i18n::text("msg.fbcd2052097e63e6"));
    }
    let [minute, hour, day, month, weekday] = parts;
    let weekday_mask = field(weekday, 0, 7)?;
    let weekday_mask = (weekday_mask & 0x7f) | ((weekday_mask >> 7) & 1);
    Ok(Job {
        line,
        minute: field(minute, 0, 59)?,
        hour: field(hour, 0, 23)?,
        day: field(day, 1, 31)?,
        month: field(month, 1, 12)?,
        weekday: weekday_mask,
        day_wildcard: day == "*",
        weekday_wildcard: weekday == "*",
        command: rest.into(),
        max_runtime_secs,
    })
}

const WEEKDAYS: [(&str, u8); 7] = [
    ("sun", 0),
    ("mon", 1),
    ("tue", 2),
    ("wed", 3),
    ("thu", 4),
    ("fri", 5),
    ("sat", 6),
];
const MONTHS: [(&str, u8); 12] = [
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];

fn field(text: &str, minimum: u8, maximum: u8) -> Result<u64> {
    let names: &[(&str, u8)] = match (minimum, maximum) {
        (0, 7) => &WEEKDAYS,
        (1, 12) => &MONTHS,
        _ => &[],
    };
    let number = |value: &str| -> Result<u8> {
        let lower = value.to_ascii_lowercase();
        if let Some((_, number)) = names.iter().find(|(name, _)| *name == lower) {
            return Ok(*number);
        }
        let number = value
            .parse::<u8>()
            .with_context(|| crate::tr_format!("msg.7eac1070b9d4914c", text = text))?;
        if !(minimum..=maximum).contains(&number) {
            bail!(crate::tr_format!(
                "msg.3740e96a731adb65",
                maximum = maximum,
                minimum = minimum,
                number = number
            ));
        }
        Ok(number)
    };
    let is_weekday = (minimum, maximum) == (0, 7);
    let effective_max = if is_weekday { 6 } else { maximum };
    let mut mask = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => (
                range,
                step.parse::<usize>()
                    .context(crate::i18n::text("msg.082c5805eba5f0b2"))?,
            ),
            None => (item, 1),
        };
        if step == 0 || step > 60 {
            bail!(crate::i18n::text("msg.29773881824f0ca4"));
        }
        let (start, end) = if range == "*" {
            (minimum, effective_max)
        } else if let Some((start, end)) = range.split_once('-') {
            let start = number(start)?;
            let mut end = number(end)?;
            if is_weekday && end == 0 && start > 0 {
                end = 7;
            }
            (start, end)
        } else {
            let mut value = number(range)?;
            if item.contains('/') {
                if is_weekday && value == 7 {
                    value = 0;
                }
                (value, effective_max)
            } else {
                (value, value)
            }
        };
        if start > end {
            bail!(crate::tr_format!("msg.79428cac0094a052", range = range));
        }
        for value in (start..=end).step_by(step) {
            mask |= 1u64 << value;
        }
    }
    Ok(mask)
}

#[cfg(windows)]
fn powershell_path() -> std::path::PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = vec![0u16; 260];
    let mut len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if len as usize >= buffer.len() {
        buffer.resize(len as usize + 1, 0);
        len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    }
    if len > 0 && (len as usize) < buffer.len() {
        let dir = std::ffi::OsString::from_wide(&buffer[..len as usize]);
        return std::path::PathBuf::from(dir).join("WindowsPowerShell\\v1.0\\powershell.exe");
    }
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::PathBuf::from(root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}

#[cfg(windows)]
fn spawn_with_tree(
    source: &str,
) -> Result<(Child, Option<crate::process_tree::ProcessTree>)> {
    let mut command = Command::new(powershell_path());
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", source])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(base) = directories::BaseDirs::new() {
        command.current_dir(base.home_dir());
    }
    let (child, tree) = crate::process_tree::ProcessTree::spawn_with_flags(&mut command, 0x0800_0000)?;
    Ok((child, Some(tree)))
}

#[cfg(not(windows))]
fn spawn_with_tree(source: &str) -> Result<(Child, ())> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", source])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    if let Some(base) = directories::BaseDirs::new() {
        command.current_dir(base.home_dir());
    }
    Ok((command.spawn()?, ()))
}


