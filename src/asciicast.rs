use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MIN_PLAYBACK_SPEED: f64 = 0.5;
pub const MAX_PLAYBACK_SPEED: f64 = 4.0;
const MAX_CAST_EVENTS: usize = 500_000;
pub const MAX_CAST_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXCLUSIVE_CAST_ATTEMPTS: u32 = 9_999;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AsciicastHeader {
    pub version: u8,
    pub width: u16,
    pub height: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_time_limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsciicastEventKind {
    Output,
    Input,
}

impl AsciicastEventKind {
    pub fn as_code(self) -> &'static str {
        match self {
            Self::Output => "o",
            Self::Input => "i",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "o" => Some(Self::Output),
            "i" => Some(Self::Input),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AsciicastEvent {
    pub time: f64,
    pub kind: AsciicastEventKind,
    pub data: String,
}

#[derive(Clone, Debug)]
pub struct AsciicastRecorder {
    header: AsciicastHeader,
    events: Vec<AsciicastEvent>,
    utf8_carry: [u8; 4],
    utf8_carry_len: usize,
    last_raw_time: Option<f64>,
    adjusted_time: f64,
}

impl AsciicastRecorder {
    pub fn new(width: u16, height: u16, idle_time_limit: Option<f64>, title: Option<String>) -> Self {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs());
        let sanitized_limit = idle_time_limit.filter(|limit| limit.is_finite() && *limit > 0.0);
        Self {
            header: AsciicastHeader {
                version: 2,
                width: width.max(1),
                height: height.max(1),
                timestamp: now_unix,
                idle_time_limit: sanitized_limit,
                title,
            },
            events: Vec::new(),
            utf8_carry: [0u8; 4],
            utf8_carry_len: 0,
            last_raw_time: None,
            adjusted_time: 0.0,
        }
    }

    pub fn record_output_bytes(&mut self, bytes: &[u8], raw_elapsed_secs: f64) {
        if bytes.is_empty() && self.utf8_carry_len == 0 {
            return;
        }
        let decoded = self.decode_with_utf8_carry(bytes);
        if decoded.is_empty() {
            return;
        }
        let timestamp = self.advance_clock(raw_elapsed_secs);
        self.push_event(timestamp, AsciicastEventKind::Output, decoded);
    }

    pub fn flush(&mut self, raw_elapsed_secs: f64) {
        if self.utf8_carry_len > 0 {
            self.utf8_carry_len = 0;
            let timestamp = self.advance_clock(raw_elapsed_secs);
            self.push_event(
                timestamp,
                AsciicastEventKind::Output,
                String::from('\u{FFFD}'),
            );
        }
    }

    pub fn export_cast_v2(&self, redact_secrets: bool) -> Result<String> {
        let mut out = String::new();
        let header_line = serde_json::to_string(&self.header)
            .context("failed to serialize asciicast v2 header")?;
        out.push_str(&header_line);
        out.push('\n');

        for event in &self.events {
            let payload = if redact_secrets {
                crate::ai_security::redact_text(&event.data)
            } else {
                event.data.clone()
            };
            let tuple = (round_millis(event.time), event.kind.as_code(), payload);
            let line =
                serde_json::to_string(&tuple).context("failed to serialize asciicast v2 event")?;
            out.push_str(&line);
            out.push('\n');
        }
        Ok(out)
    }

    

    #[allow(dead_code)]
    pub fn export_to_file_and_return(&self, path: &Path, redact_secrets: bool) -> Result<String> {
        let content = self.export_cast_v2(redact_secrets)?;
        export_cast_v2_to_file_from_string(path, &content)?;
        Ok(content)
    }

    pub fn export_to_exclusive_file_and_return(
        &self,
        base_path: &Path,
        redact_secrets: bool,
    ) -> Result<(String, Result<PathBuf>)> {
        let content = self.export_cast_v2(redact_secrets)?;
        let saved_path = export_cast_v2_to_file_exclusive(base_path, &content);
        Ok((content, saved_path))
    }

    fn advance_clock(&mut self, raw_elapsed_secs: f64) -> f64 {
        let clamped_raw = if raw_elapsed_secs.is_finite() && raw_elapsed_secs >= 0.0 {
            raw_elapsed_secs
        } else {
            self.last_raw_time.unwrap_or(0.0)
        };
        let prev_raw = self.last_raw_time.unwrap_or(0.0);
        let delta = (clamped_raw - prev_raw).max(0.0);
        let effective_delta = match self.header.idle_time_limit {
            Some(limit) => delta.min(limit),
            None => delta,
        };
        self.adjusted_time += effective_delta;
        self.last_raw_time = Some(clamped_raw.max(prev_raw));
        self.adjusted_time
    }

    fn push_event(&mut self, time: f64, kind: AsciicastEventKind, data: String) {
        if self.events.len() >= MAX_CAST_EVENTS {
            return;
        }
        self.events.push(AsciicastEvent { time, kind, data });
    }

    fn decode_with_utf8_carry(&mut self, incoming: &[u8]) -> String {
        let mut combined = Vec::with_capacity(self.utf8_carry_len + incoming.len());
        combined.extend_from_slice(&self.utf8_carry[..self.utf8_carry_len]);
        combined.extend_from_slice(incoming);
        self.utf8_carry_len = 0;

        let mut output = String::new();
        let mut slice = combined.as_slice();

        while !slice.is_empty() {
            match std::str::from_utf8(slice) {
                Ok(valid) => {
                    output.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        if let Ok(valid) = std::str::from_utf8(&slice[..valid_up_to]) {
                            output.push_str(valid);
                        }
                    }
                    let rest = &slice[valid_up_to..];
                    match err.error_len() {
                        None => {
                            let take = rest.len().min(4);
                            self.utf8_carry[..take].copy_from_slice(&rest[..take]);
                            self.utf8_carry_len = take;
                            break;
                        }
                        Some(invalid_len) => {
                            output.push('\u{FFFD}');
                            slice = &rest[invalid_len..];
                        }
                    }
                }
            }
        }

        output
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Paused,
    Playing,
}

#[derive(Clone, Debug)]
pub struct AsciicastPlayer {
    header: AsciicastHeader,
    events: Vec<AsciicastEvent>,
    state: PlaybackState,
    current_time: f64,
    speed: f64,
    cursor_idx: usize,
}

impl AsciicastPlayer {
    pub fn from_cast_v2(input: &str) -> Result<Self> {
        let mut lines = input.lines().filter(|line| !line.trim().is_empty());
        let header_line = lines
            .next()
            .ok_or_else(|| anyhow!("empty asciicast v2 stream"))?;
        let header: AsciicastHeader =
            serde_json::from_str(header_line).context("invalid asciicast v2 header JSON")?;
        if header.version != 2 {
            bail!("unsupported asciicast version {}", header.version);
        }

        let mut events = Vec::new();
        for line in lines {
            if events.len() >= MAX_CAST_EVENTS {
                break;
            }
            let (time, code, data): (f64, String, String) =
                serde_json::from_str(line).context("invalid asciicast v2 event tuple")?;
            let Some(kind) = AsciicastEventKind::from_code(&code) else {
                continue;
            };
            if !time.is_finite() || time < 0.0 {
                continue;
            }
            events.push(AsciicastEvent { time, kind, data });
        }

        Ok(Self {
            header,
            events,
            state: PlaybackState::Paused,
            current_time: 0.0,
            speed: 1.0,
            cursor_idx: 0,
        })
    }

    #[allow(dead_code)]
    pub fn load_from_file(path: &Path) -> Result<Self> {
        let content = read_cast_v2_file(path)?;
        Self::from_cast_v2(&content)
    }

    pub fn header(&self) -> &AsciicastHeader {
        &self.header
    }

    pub fn state(&self) -> PlaybackState {
        self.state
    }

    pub fn current_time(&self) -> f64 {
        self.current_time
    }

    pub fn duration(&self) -> f64 {
        self.events.last().map_or(0.0, |ev| ev.time)
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    

    

    pub fn play_or_restart(&mut self) -> bool {
        let restarted = self.cursor_idx >= self.events.len() && !self.events.is_empty();
        if restarted {
            self.current_time = 0.0;
            self.cursor_idx = 0;
        }
        self.state = PlaybackState::Playing;
        restarted
    }

    pub fn pause(&mut self) {
        self.state = PlaybackState::Paused;
    }

    pub fn set_speed(&mut self, speed: f64) {
        if speed.is_finite() {
            self.speed = speed.clamp(MIN_PLAYBACK_SPEED, MAX_PLAYBACK_SPEED);
        }
    }

    pub fn advance(&mut self, wall_dt_secs: f64) -> Vec<&AsciicastEvent> {
        if self.state != PlaybackState::Playing || !wall_dt_secs.is_finite() || wall_dt_secs <= 0.0
        {
            return Vec::new();
        }
        let duration = self.duration();
        self.current_time = (self.current_time + wall_dt_secs * self.speed).min(duration);
        let start = self.cursor_idx;
        while self.cursor_idx < self.events.len()
            && self.events[self.cursor_idx].time <= self.current_time + 1e-9
        {
            self.cursor_idx += 1;
        }
        if self.cursor_idx >= self.events.len() {
            self.state = PlaybackState::Paused;
        }
        self.events[start..self.cursor_idx].iter().collect()
    }

    pub fn seek(&mut self, target_secs: f64) -> Vec<&AsciicastEvent> {
        let clamped = if target_secs.is_finite() {
            target_secs.clamp(0.0, self.duration())
        } else {
            0.0
        };
        self.current_time = clamped;
        self.cursor_idx = self
            .events
            .partition_point(|ev| ev.time <= self.current_time + 1e-9);
        self.events[..self.cursor_idx].iter().collect()
    }
}

pub fn read_cast_v2_file(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path)
        .with_context(|| format!("failed to stat asciicast file {}", path.display()))?;
    if meta.len() > MAX_CAST_FILE_BYTES {
        bail!(
            "asciicast file exceeds maximum size ({} bytes)",
            MAX_CAST_FILE_BYTES
        );
    }
    std::fs::read_to_string(path)
        .with_context(|| format!("failed to read asciicast file {}", path.display()))
}

fn exclusive_cast_candidate(base: &Path, index: u32) -> PathBuf {
    if index == 0 {
        return base.to_path_buf();
    }
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("quasar-recording");
    let ext = base.extension().and_then(|s| s.to_str());
    let name = match ext {
        Some(ext) if !ext.is_empty() => format!("{stem}-{index}.{ext}"),
        _ => format!("{stem}-{index}"),
    };
    base.with_file_name(name)
}

pub fn export_cast_v2_to_file_exclusive(base_path: &Path, content: &str) -> Result<PathBuf> {
    if let Some(parent) = base_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| {
            format!(
                "failed to create parent directory for asciicast file {}",
                base_path.display()
            )
        })?;
    }
    for index in 0..=MAX_EXCLUSIVE_CAST_ATTEMPTS {
        let candidate = exclusive_cast_candidate(base_path, index);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(mut file) => {
                file.write_all(content.as_bytes()).with_context(|| {
                    format!(
                        "failed to write asciicast output file {}",
                        candidate.display()
                    )
                })?;
                file.flush().with_context(|| {
                    format!(
                        "failed to flush asciicast output file {}",
                        candidate.display()
                    )
                })?;
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to create asciicast output file {}",
                        candidate.display()
                    )
                });
            }
        }
    }
    bail!(
        "exhausted unique filenames for asciicast file {}",
        base_path.display()
    )
}

pub fn export_cast_v2_to_file_from_string(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).with_context(|| {
            format!(
                "failed to create parent directory for asciicast file {}",
                path.display()
            )
        })?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .with_context(|| format!("failed to open asciicast output file {}", path.display()))?;
    file.write_all(content.as_bytes())
        .with_context(|| format!("failed to write asciicast output file {}", path.display()))?;
    file.flush()
        .with_context(|| format!("failed to flush asciicast output file {}", path.display()))?;
    Ok(())
}

fn round_millis(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}


