use crate::{i18n, storage, ui_dialogs, ui_widgets};
use eframe::egui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant};

const LAYOUT_FILE: &str = "remote-processes-layout.json";
const SPLITTER_SIZE: f32 = 8.0;
const ACTION_COL_WIDTH: f32 = 28.0;

pub const DEFAULT_COL_WIDTHS: [f32; 10] = [
    54.0,  // PID
    82.0,  // USER
    42.0,  // STAT
    52.0,  // CPU%
    52.0,  // MEM%
    58.0,  // RSS
    72.0,  // TIME+
    118.0, // NAME
    220.0, // PATH
    260.0, // Command
];

pub const MIN_COL_WIDTHS: [f32; 10] = [
    36.0, 48.0, 32.0, 40.0, 40.0, 42.0, 48.0, 56.0, 64.0, 80.0,
];
const MAX_COL_WIDTH: f32 = 1600.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcessLayoutConfig {
    pub col_widths: [f32; 10],
    pub dashboard_ratio: f32,
    pub charts_v_ratio: f32,
    pub charts_top_h_ratio: f32,
    pub charts_bottom_h_ratio: f32,
}

impl Default for ProcessLayoutConfig {
    fn default() -> Self {
        Self {
            col_widths: DEFAULT_COL_WIDTHS,
            dashboard_ratio: 0.42,
            charts_v_ratio: 0.50,
            charts_top_h_ratio: 0.50,
            charts_bottom_h_ratio: 0.50,
        }
    }
}

impl ProcessLayoutConfig {
    pub fn sanitize(&mut self) {
        for (i, w) in self.col_widths.iter_mut().enumerate() {
            if !w.is_finite() {
                *w = DEFAULT_COL_WIDTHS[i];
            } else {
                *w = w.clamp(MIN_COL_WIDTHS[i], MAX_COL_WIDTH);
            }
        }
        let clamp_ratio = |v: &mut f32, default: f32, lo: f32, hi: f32| {
            if !v.is_finite() {
                *v = default;
            } else {
                *v = v.clamp(lo, hi);
            }
        };
        clamp_ratio(&mut self.dashboard_ratio, 0.42, 0.18, 0.80);
        clamp_ratio(&mut self.charts_v_ratio, 0.50, 0.20, 0.80);
        clamp_ratio(&mut self.charts_top_h_ratio, 0.50, 0.20, 0.80);
        clamp_ratio(&mut self.charts_bottom_h_ratio, 0.50, 0.20, 0.80);
    }
}

pub fn fallback_connection_key(label: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"remote-processes:");
    hash.update(label.trim().to_ascii_lowercase().as_bytes());
    format!("{:x}", hash.finalize())
}

/// Maximum telemetry samples kept in the rolling history ring buffer.
pub const MAX_TELEMETRY_SAMPLES: usize = 120;

/// Base refresh interval for active telemetry polling.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

/// Reserved request ID prefix so process-window SSH exec requests never collide
/// with `HostTools` request IDs.
pub const REQ_ID_BASE: u64 = 0x5052_4F43_0000_0000;

/// Returns `true` if `req_id` belongs to the Processes & Telemetry window.
#[inline]
pub fn is_process_req_id(req_id: u64) -> bool {
    (req_id & 0xFFFF_FFFF_0000_0000) == REQ_ID_BASE
}

/// 2×4 Braille subpixel dot bitmasks (Unicode U+2800..U+28FF).
/// Left column: (0,0)=0x01, (0,1)=0x02, (0,2)=0x04, (0,3)=0x40
/// Right column: (1,0)=0x08, (1,1)=0x10, (1,2)=0x20, (1,3)=0x80
const BRAILLE_BITS: [[u8; 4]; 2] = [
    [0x01, 0x02, 0x04, 0x40],
    [0x08, 0x10, 0x20, 0x80],
];

/// High-contrast neon palette matching the dashboard specification.
pub mod palette {
    use eframe::egui::Color32;

    pub const GRID: Color32 = Color32::from_rgb(58, 70, 84);
    pub const CPU_LOW: Color32 = Color32::from_rgb(74, 222, 128); // neon green
    pub const CPU_MED: Color32 = Color32::from_rgb(250, 204, 21); // neon yellow
    pub const CPU_HIGH: Color32 = Color32::from_rgb(248, 113, 113); // neon red
    pub const RAM: Color32 = Color32::from_rgb(56, 189, 248); // sky blue
    pub const SWAP: Color32 = Color32::from_rgb(192, 132, 252); // lavender
    pub const DISK_READ: Color32 = Color32::from_rgb(45, 212, 191); // teal
    pub const DISK_WRITE: Color32 = Color32::from_rgb(251, 146, 60); // orange
    pub const NET_RX: Color32 = Color32::from_rgb(74, 222, 128); // green
    pub const NET_TX: Color32 = Color32::from_rgb(250, 204, 21); // yellow
    pub const TUN_RX: Color32 = Color32::from_rgb(34, 211, 238); // cyan
    pub const TUN_TX: Color32 = Color32::from_rgb(232, 121, 249); // magenta
    pub const PANEL_BG: Color32 = Color32::from_rgb(12, 16, 22);
    pub const PANEL_BORDER: Color32 = Color32::from_rgb(38, 50, 64);

    pub fn cpu_color(percent: f64) -> Color32 {
        if percent >= 80.0 {
            CPU_HIGH
        } else if percent >= 50.0 {
            CPU_MED
        } else {
            CPU_LOW
        }
    }
}

/// 2×4 subpixel Braille canvas (`cols × rows` terminal characters).
#[derive(Clone, Debug)]
pub struct BrailleCanvas {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<u8>,
}

impl BrailleCanvas {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![0u8; cols * rows],
        }
    }

    #[inline]
    pub fn subpixel_width(&self) -> usize {
        self.cols * 2
    }

    #[inline]
    pub fn subpixel_height(&self) -> usize {
        self.rows * 4
    }

    /// Sets a single subpixel `(x, y)` where `y = 0` is the top edge.
    #[inline]
    pub fn set_subpixel(&mut self, x: usize, y: usize) {
        if x >= self.subpixel_width() || y >= self.subpixel_height() {
            return;
        }
        let col = x / 2;
        let row = y / 4;
        let dx = x % 2;
        let dy = y % 4;
        self.cells[row * self.cols + col] |= BRAILLE_BITS[dx][dy];
    }

    /// Returns the raw dot mask at `(col, row)`.
    #[inline]
    pub fn cell_mask(&self, col: usize, row: usize) -> u8 {
        self.cells[row * self.cols + col]
    }

    /// Draws an upward-growing series with full-column (2-subpixel) density and
    /// linear interpolation on the left subpixel toward the previous sample.
    pub fn draw_upward_series(&mut self, samples: &[f64], max_val: f64) {
        if samples.is_empty() || max_val <= 0.0 {
            return;
        }
        let sp_h = self.subpixel_height();
        let visible = samples.len().min(self.cols);
        let start_col = self.cols - visible;
        let src_start = samples.len() - visible;
        for i in 0..visible {
            let curr = (samples[src_start + i] / max_val).clamp(0.0, 1.0);
            let prev = if i > 0 {
                (samples[src_start + i - 1] / max_val).clamp(0.0, 1.0)
            } else if src_start > 0 {
                (samples[src_start - 1] / max_val).clamp(0.0, 1.0)
            } else {
                curr
            };
            let left_val = 0.5 * (prev + curr);
            let col = start_col + i;
            self.fill_subpixel_up(col * 2, left_val, sp_h);
            self.fill_subpixel_up(col * 2 + 1, curr, sp_h);
        }
    }

    /// Draws a downward-growing series (mirrored lower half) with linear
    /// interpolation on the left subpixel toward the previous sample.
    pub fn draw_downward_series(&mut self, samples: &[f64], max_val: f64) {
        if samples.is_empty() || max_val <= 0.0 {
            return;
        }
        let sp_h = self.subpixel_height();
        let visible = samples.len().min(self.cols);
        let start_col = self.cols - visible;
        let src_start = samples.len() - visible;
        for i in 0..visible {
            let curr = (samples[src_start + i] / max_val).clamp(0.0, 1.0);
            let prev = if i > 0 {
                (samples[src_start + i - 1] / max_val).clamp(0.0, 1.0)
            } else if src_start > 0 {
                (samples[src_start - 1] / max_val).clamp(0.0, 1.0)
            } else {
                curr
            };
            let left_val = 0.5 * (prev + curr);
            let col = start_col + i;
            self.fill_subpixel_down(col * 2, left_val, sp_h);
            self.fill_subpixel_down(col * 2 + 1, curr, sp_h);
        }
    }

    fn fill_subpixel_up(&mut self, x: usize, normalized: f64, sp_h: usize) {
        if normalized <= 0.0001 {
            return;
        }
        let dots = ((normalized * sp_h as f64).round() as usize).clamp(1, sp_h);
        let top_y = sp_h - dots;
        for y in top_y..sp_h {
            self.set_subpixel(x, y);
        }
    }

    fn fill_subpixel_down(&mut self, x: usize, normalized: f64, sp_h: usize) {
        if normalized <= 0.0001 {
            return;
        }
        let dots = ((normalized * sp_h as f64).round() as usize).clamp(1, sp_h);
        for y in 0..dots {
            self.set_subpixel(x, y);
        }
    }

    /// Converts a canvas row to a `LayoutJob` with Bold neon active cells and
    /// muted grid baseline (`⣀` bottom / `⠉` top) + vertical dots (`⠄` every 8 cols).
    pub fn append_row_to_job(
        &self,
        job: &mut egui::text::LayoutJob,
        row: usize,
        active_color: egui::Color32,
        font_id: &egui::FontId,
        mirrored_lower: bool,
    ) {
        let is_baseline_row = if mirrored_lower {
            row == 0
        } else {
            row + 1 == self.rows
        };
        let baseline_char = if mirrored_lower { '\u{2809}' } else { '\u{28C0}' }; // ⠉ or ⣀
        let grid_dot = '\u{2804}'; // ⠄

        let mut run_active: Option<bool> = None;
        let mut buf = String::with_capacity(self.cols * 3);
        let flush = |job: &mut egui::text::LayoutJob, buf: &mut String, active: bool| {
            if buf.is_empty() {
                return;
            }
            let fmt = if active {
                egui::TextFormat {
                    font_id: font_id.clone(),
                    color: active_color,
                    extra_letter_spacing: 0.0,
                    ..Default::default()
                }
            } else {
                egui::TextFormat {
                    font_id: font_id.clone(),
                    color: palette::GRID,
                    ..Default::default()
                }
            };
            job.append(buf, 0.0, fmt);
            buf.clear();
        };

        for col in 0..self.cols {
            let mask = self.cell_mask(col, row);
            let active = mask != 0;
            let ch = if active {
                char::from_u32(0x2800 + u32::from(mask)).unwrap_or('\u{2800}')
            } else if is_baseline_row {
                baseline_char
            } else if col % 8 == 0 {
                grid_dot
            } else {
                '\u{2800}'
            };
            if run_active != Some(active) {
                if let Some(prev) = run_active {
                    flush(job, &mut buf, prev);
                }
                run_active = Some(active);
            }
            buf.push(ch);
        }
        if let Some(prev) = run_active {
            flush(job, &mut buf, prev);
        }
    }
}

/// Stepped auto-scale ceiling for percentage metrics: `10 / 25 / 50 / 100`.
pub fn stepped_percent_ceiling(samples: &[f64]) -> f64 {
    let max_val = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(0.0_f64, f64::max);
    if max_val <= 10.0 {
        10.0
    } else if max_val <= 25.0 {
        25.0
    } else if max_val <= 50.0 {
        50.0
    } else {
        100.0
    }
}

/// Formats a byte rate into a compact human-readable string (`B/s`, `KB/s`, `MB/s`, `GB/s`).
pub fn format_rate(bytes_per_sec: f64) -> String {
    let v = bytes_per_sec.max(0.0);
    if v >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} GB/s", v / (1024.0 * 1024.0 * 1024.0))
    } else if v >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", v / (1024.0 * 1024.0))
    } else if v >= 1024.0 {
        format!("{:.1} KB/s", v / 1024.0)
    } else {
        format!("{:.0} B/s", v)
    }
}

/// Formats KiB into compact `MiB`/`GiB`.
pub fn format_kib(kib: u64) -> String {
    if kib >= 1024 * 1024 {
        format!("{:.1}G", kib as f64 / (1024.0 * 1024.0))
    } else if kib >= 1024 {
        format!("{:.0}M", kib as f64 / 1024.0)
    } else {
        format!("{kib}K")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TelemetryCounters {
    pub cpu_total: u64,
    pub cpu_idle: u64,
    pub disk_read_sectors: u64,
    pub disk_write_sectors: u64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub tun_rx_bytes: u64,
    pub tun_tx_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteProcessRow {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub stat: String,
    pub cpu_percent: f32,
    pub mem_percent: f32,
    pub rss_kib: u64,
    pub elapsed: String,
    pub comm: String,
    pub exe_path: String,
    pub args: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessSortColumn {
    Pid,
    User,
    Stat,
    Cpu,
    Mem,
    Rss,
    Time,
    Name,
    Path,
    Command,
}

impl Default for ProcessSortColumn {
    fn default() -> Self {
        Self::Cpu
    }
}

/// Batched non-interactive command collecting CPU (aggregate + per-core count),
/// RAM/SWAP, disk I/O, real vs tunnel network traffic, exact process names (`comm`),
/// and process list.
pub const COLLECT_COMMAND: &str = concat!(
    "env LC_ALL=C sh -c '",
    "echo ===CPU===; grep \"^cpu\" /proc/stat 2>/dev/null; ",
    "echo ===MEM===; cat /proc/meminfo 2>/dev/null; ",
    "echo ===DISK===; cat /proc/diskstats 2>/dev/null; ",
    "echo ===NET===; cat /proc/net/dev 2>/dev/null; ",
    "echo ===COMM===; ps -eo pid=,comm= 2>/dev/null; ",
    "echo ===PS===; ps -eo pid,ppid,user:20,stat,pcpu,pmem,rss,etime,args 2>/dev/null || ps -eo pid,ppid,user,stat,pcpu,pmem,rss,etime,args 2>/dev/null",
    "'"
);

/// Timeout after which an unanswered in-flight process telemetry request is
/// considered lost so polling resumes automatically.
pub const IN_FLIGHT_TIMEOUT: Duration = Duration::from_secs(10);

/// Parses POSIX `ps` `etime` (`[[dd-]hh:]mm:ss`) into total elapsed seconds
/// for numeric sorting of the `TIME+` column.
pub fn parse_etime_seconds(raw: &str) -> u64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let (days, hms) = match trimmed.split_once('-') {
        Some((d, rest)) => (d.trim().parse::<u64>().unwrap_or(0), rest.trim()),
        None => (0, trimmed),
    };
    let parts: Vec<u64> = hms
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    let hms_secs = match parts.as_slice() {
        [secs] => *secs,
        [mins, secs] => mins.saturating_mul(60).saturating_add(*secs),
        [hours, mins, secs] => hours
            .saturating_mul(3600)
            .saturating_add(mins.saturating_mul(60))
            .saturating_add(*secs),
        _ => 0,
    };
    days.saturating_mul(86_400).saturating_add(hms_secs)
}

#[cfg(not(test))]
fn enqueue_layout_save(snapshot: BTreeMap<String, ProcessLayoutConfig>) {
    use std::sync::{mpsc, OnceLock};
    static LAYOUT_SAVE_TX: OnceLock<mpsc::Sender<BTreeMap<String, ProcessLayoutConfig>>> =
        OnceLock::new();
    let tx = LAYOUT_SAVE_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<BTreeMap<String, ProcessLayoutConfig>>();
        let _ = std::thread::Builder::new()
            .name("remote-processes-layout-save".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    let _ = storage::save(LAYOUT_FILE, &latest);
                }
            });
        tx
    });
    let _ = tx.send(snapshot);
}

/// Returns `true` if a `/proc/diskstats` device name is a partition or virtual
/// loopback/optical device rather than a whole physical disk, preventing
/// double-counting when summing sectors read/written.
fn is_partition_or_virtual_disk(dev: &str) -> bool {
    if dev.starts_with("loop")
        || dev.starts_with("ram")
        || dev.starts_with("sr")
        || dev.starts_with("fd")
        || dev.starts_with("zram")
    {
        return true;
    }
    if (dev.starts_with("nvme") || dev.starts_with("mmcblk") || dev.starts_with("nbd"))
        && dev.rsplit_once('p').is_some_and(|(_, suffix)| {
            !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
        })
    {
        return true;
    }
    if (dev.starts_with("sd")
        || dev.starts_with("vd")
        || dev.starts_with("hd")
        || dev.starts_with("xvd"))
        && dev.chars().last().is_some_and(|c| c.is_ascii_digit())
    {
        return true;
    }
    false
}

pub fn is_tunnel_interface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("wg")
        || lower.starts_with("tailscale")
        || lower.starts_with("utun")
        || lower.starts_with("ppp")
        || lower.starts_with("ipsec")
        || lower.starts_with("zt")
}

#[derive(Clone, Debug, Default)]
pub struct ParsedSnapshot {
    pub counters: TelemetryCounters,
    pub cpu_cores: u32,
    pub ram_percent: f64,
    pub ram_used_kib: u64,
    pub ram_total_kib: u64,
    pub swap_percent: f64,
    pub swap_used_kib: u64,
    pub swap_total_kib: u64,
    pub has_tunnel_iface: bool,
    pub processes: Vec<RemoteProcessRow>,
}

pub fn parse_collect_output(output: &str) -> ParsedSnapshot {
    let mut snap = ParsedSnapshot::default();
    let mut section = "";
    let mut mem_available_seen = false;
    let mut mem_free_kib = 0u64;
    let mut mem_buffers_kib = 0u64;
    let mut mem_cached_kib = 0u64;
    let mut phys_disk_read = 0u64;
    let mut phys_disk_write = 0u64;
    let mut phys_disk_seen = false;
    let mut fallback_disk_read = 0u64;
    let mut fallback_disk_write = 0u64;
    let mut exe_by_pid: HashMap<u32, String> = HashMap::new();
    let mut comm_by_pid: HashMap<u32, String> = HashMap::new();

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line == "===CPU===" {
            section = "cpu";
            continue;
        } else if line == "===MEM===" {
            section = "mem";
            continue;
        } else if line == "===DISK===" {
            section = "disk";
            continue;
        } else if line == "===NET===" {
            section = "net";
            continue;
        } else if line == "===EXE===" {
            section = "exe";
            continue;
        } else if line == "===COMM===" {
            section = "comm";
            continue;
        } else if line == "===PS===" {
            section = "ps";
            continue;
        }
        if line.is_empty() {
            continue;
        }
        match section {
            "cpu" => {
                if let Some(rest) = line.strip_prefix("cpu ") {
                    let nums: Vec<u64> = rest
                        .split_whitespace()
                        .filter_map(|s| s.parse::<u64>().ok())
                        .collect();
                    if nums.len() >= 4 {
                        let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
                        let total: u64 = nums.iter().copied().sum();
                        snap.counters.cpu_total = total;
                        snap.counters.cpu_idle = idle;
                    }
                } else if let Some(rest) = line.strip_prefix("cpu") {
                    if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        snap.cpu_cores = snap.cpu_cores.saturating_add(1);
                    }
                }
            }
            "mem" => {
                if let Some((key, rest)) = line.split_once(':') {
                    let val = rest
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    match key.trim() {
                        "MemTotal" => snap.ram_total_kib = val,
                        "MemAvailable" => {
                            mem_available_seen = true;
                            snap.ram_used_kib = snap.ram_total_kib.saturating_sub(val);
                        }
                        "MemFree" => mem_free_kib = val,
                        "Buffers" => mem_buffers_kib = val,
                        "Cached" => mem_cached_kib = val,
                        "SwapTotal" => snap.swap_total_kib = val,
                        "SwapFree" => {
                            snap.swap_used_kib = snap.swap_total_kib.saturating_sub(val);
                        }
                        _ => {}
                    }
                }
            }
            "disk" => {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 10 {
                    let dev = parts[2];
                    if is_partition_or_virtual_disk(dev) {
                        continue;
                    }
                    if let (Ok(read_sec), Ok(write_sec)) =
                        (parts[5].parse::<u64>(), parts[9].parse::<u64>())
                    {
                        if dev.starts_with("dm-") || dev.starts_with("md") {
                            fallback_disk_read = fallback_disk_read.saturating_add(read_sec);
                            fallback_disk_write = fallback_disk_write.saturating_add(write_sec);
                        } else {
                            phys_disk_seen = true;
                            phys_disk_read = phys_disk_read.saturating_add(read_sec);
                            phys_disk_write = phys_disk_write.saturating_add(write_sec);
                        }
                    }
                }
            }
            "net" => {
                let Some((iface_raw, stats_raw)) = line.split_once(':') else {
                    continue;
                };
                let iface = iface_raw.trim();
                if iface == "lo" || iface.is_empty() {
                    continue;
                }
                let cols: Vec<u64> = stats_raw
                    .split_whitespace()
                    .filter_map(|s| s.parse::<u64>().ok())
                    .collect();
                if cols.len() >= 9 {
                    if is_tunnel_interface(iface) {
                        snap.has_tunnel_iface = true;
                        snap.counters.tun_rx_bytes =
                            snap.counters.tun_rx_bytes.saturating_add(cols[0]);
                        snap.counters.tun_tx_bytes =
                            snap.counters.tun_tx_bytes.saturating_add(cols[8]);
                    } else {
                        snap.counters.net_rx_bytes =
                            snap.counters.net_rx_bytes.saturating_add(cols[0]);
                        snap.counters.net_tx_bytes =
                            snap.counters.net_tx_bytes.saturating_add(cols[8]);
                    }
                }
            }
            "exe" => {
                if let Some((left, target)) = line.split_once("->") {
                    if let Some(proc_pos) = left.rfind("/proc/") {
                        let after = &left[proc_pos + "/proc/".len()..];
                        if let Some(pid_str) = after.split('/').next() {
                            if let Ok(pid) = pid_str.parse::<u32>() {
                                let cleaned = target.trim().to_owned();
                                if !cleaned.is_empty() {
                                    exe_by_pid.insert(pid, cleaned);
                                }
                            }
                        }
                    }
                }
            }
            "comm" => {
                let mut parts = line.splitn(2, char::is_whitespace);
                if let (Some(pid_s), Some(comm_s)) = (parts.next(), parts.next()) {
                    if let Ok(pid) = pid_s.trim().parse::<u32>() {
                        let name = comm_s.trim();
                        if !name.is_empty() {
                            comm_by_pid.insert(pid, name.to_owned());
                        }
                    }
                }
            }
            "ps" => {
                if let Some(row) = parse_ps_line(line) {
                    snap.processes.push(row);
                }
            }
            _ => {}
        }
    }

    if snap.cpu_cores == 0 {
        snap.cpu_cores = 1;
    }
    if !mem_available_seen && snap.ram_total_kib > 0 {
        let avail = mem_free_kib
            .saturating_add(mem_buffers_kib)
            .saturating_add(mem_cached_kib)
            .min(snap.ram_total_kib);
        snap.ram_used_kib = snap.ram_total_kib.saturating_sub(avail);
    }
    if snap.ram_total_kib > 0 {
        snap.ram_percent =
            (snap.ram_used_kib as f64 / snap.ram_total_kib as f64 * 100.0).clamp(0.0, 100.0);
    }
    if snap.swap_total_kib > 0 {
        snap.swap_percent =
            (snap.swap_used_kib as f64 / snap.swap_total_kib as f64 * 100.0).clamp(0.0, 100.0);
    }
    if phys_disk_seen {
        snap.counters.disk_read_sectors = phys_disk_read;
        snap.counters.disk_write_sectors = phys_disk_write;
    } else {
        snap.counters.disk_read_sectors = fallback_disk_read;
        snap.counters.disk_write_sectors = fallback_disk_write;
    }

    let cores_f = snap.cpu_cores.max(1) as f32;
    for row in &mut snap.processes {
        row.cpu_percent = (row.cpu_percent / cores_f).clamp(0.0, 100.0);
        if let Some(exact_comm) = comm_by_pid.remove(&row.pid) {
            row.comm = exact_comm;
        }
        if let Some(exe) = exe_by_pid.remove(&row.pid) {
            row.exe_path = exe;
        } else {
            let first = row.args.split_whitespace().next().unwrap_or("");
            let trimmed = first.trim_end_matches(':');
            if trimmed.starts_with('/') {
                row.exe_path = trimmed.to_owned();
            } else {
                row.exe_path = "-".to_owned();
            }
        }
    }
    snap
}

fn parse_ps_line(line: &str) -> Option<RemoteProcessRow> {
    let mut iter = line.split_whitespace();
    let pid_s = iter.next()?;
    let pid = pid_s.parse::<u32>().ok()?;
    let ppid = iter.next()?.parse::<u32>().ok().unwrap_or(0);
    let user = iter.next()?.to_owned();
    let stat = iter.next()?.to_owned();
    let cpu_percent = iter.next()?.replace(',', ".").parse::<f32>().unwrap_or(0.0);
    let mem_percent = iter.next()?.replace(',', ".").parse::<f32>().unwrap_or(0.0);
    let rss_kib = iter.next()?.parse::<u64>().unwrap_or(0);
    let elapsed = iter.next()?.to_owned();
    let rest: Vec<&str> = iter.collect();
    let args = rest.join(" ");
    let first_tok = rest.first().copied().unwrap_or("").trim_end_matches(':');
    let comm = first_tok
        .rsplit('/')
        .next()
        .unwrap_or(first_tok)
        .trim_matches(|c| c == '[' || c == ']')
        .to_owned();
    Some(RemoteProcessRow {
        pid,
        ppid,
        user,
        stat,
        cpu_percent,
        mem_percent,
        rss_kib,
        elapsed,
        comm,
        exe_path: String::new(),
        args,
    })
}

#[derive(Clone, Debug, Default)]
pub struct PendingKill {
    pub pid: u32,
    pub comm: String,
    pub signal: &'static str, // "TERM" or "KILL"
}

pub struct RemoteProcessesWindow {
    pub visible: bool,
    pub tab_id: Option<u64>,
    pub connection_key: String,
    pub host_label: String,
    pub is_prod: bool,
    pub paused: bool,
    pub filter: String,
    pub sort_col: ProcessSortColumn,
    pub sort_desc: bool,
    pub selected_pid: Option<u32>,
    pub pending_kill: Option<PendingKill>,
    pub last_error: Option<String>,
    pub next_req_id: u64,
    pub in_flight_req: Option<u64>,
    pub in_flight_since: Option<Instant>,
    pub last_poll: Option<Instant>,
    pub layout: ProcessLayoutConfig,
    saved_layouts: BTreeMap<String, ProcessLayoutConfig>,
    layouts_loaded: bool,
    prev_counters: Option<(TelemetryCounters, Instant)>,
    pub cpu_history: VecDeque<f64>,
    pub ram_history: VecDeque<f64>,
    pub swap_history: VecDeque<f64>,
    pub disk_read_history: VecDeque<f64>,
    pub disk_write_history: VecDeque<f64>,
    pub net_rx_history: VecDeque<f64>,
    pub net_tx_history: VecDeque<f64>,
    pub tun_rx_history: VecDeque<f64>,
    pub tun_tx_history: VecDeque<f64>,
    pub has_tunnel_iface: bool,
    pub ram_used_kib: u64,
    pub ram_total_kib: u64,
    pub swap_used_kib: u64,
    pub swap_total_kib: u64,
    pub processes: Vec<RemoteProcessRow>,
}

impl Default for RemoteProcessesWindow {
    fn default() -> Self {
        Self {
            visible: false,
            tab_id: None,
            connection_key: String::new(),
            host_label: String::new(),
            is_prod: false,
            paused: false,
            filter: String::new(),
            sort_col: ProcessSortColumn::Cpu,
            sort_desc: true,
            selected_pid: None,
            pending_kill: None,
            last_error: None,
            next_req_id: 1,
            in_flight_req: None,
            in_flight_since: None,
            last_poll: None,
            layout: ProcessLayoutConfig::default(),
            saved_layouts: BTreeMap::new(),
            layouts_loaded: false,
            prev_counters: None,
            cpu_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            ram_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            swap_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            disk_read_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            disk_write_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            net_rx_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            net_tx_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            tun_rx_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            tun_tx_history: VecDeque::with_capacity(MAX_TELEMETRY_SAMPLES),
            has_tunnel_iface: false,
            ram_used_kib: 0,
            ram_total_kib: 0,
            swap_used_kib: 0,
            swap_total_kib: 0,
            processes: Vec::new(),
        }
    }
}

impl RemoteProcessesWindow {
    fn ensure_layouts_loaded(&mut self) {
        if self.layouts_loaded {
            return;
        }
        self.layouts_loaded = true;
        if let Ok(mut map) = storage::load::<BTreeMap<String, ProcessLayoutConfig>>(LAYOUT_FILE) {
            for cfg in map.values_mut() {
                cfg.sanitize();
            }
            self.saved_layouts = map;
        }
    }

    pub fn persist_current_layout(&mut self) {
        if self.connection_key.is_empty() {
            return;
        }
        self.ensure_layouts_loaded();
        self.layout.sanitize();
        self.saved_layouts
            .insert(self.connection_key.clone(), self.layout.clone());
        let snapshot = self.saved_layouts.clone();
        
        #[cfg(not(test))]
        {
            enqueue_layout_save(snapshot);
        }
    }

    pub fn open_for_tab(
        &mut self,
        tab_id: u64,
        connection_key: String,
        host_label: String,
        is_prod: bool,
    ) {
        self.ensure_layouts_loaded();
        let key = if connection_key.trim().is_empty() {
            fallback_connection_key(&host_label)
        } else {
            connection_key
        };
        if self.tab_id != Some(tab_id) {
            self.cpu_history.clear();
            self.ram_history.clear();
            self.swap_history.clear();
            self.disk_read_history.clear();
            self.disk_write_history.clear();
            self.net_rx_history.clear();
            self.net_tx_history.clear();
            self.tun_rx_history.clear();
            self.tun_tx_history.clear();
            self.prev_counters = None;
            self.processes.clear();
            self.selected_pid = None;
            self.pending_kill = None;
            self.last_error = None;
            self.in_flight_req = None;
            self.in_flight_since = None;
            self.last_poll = None;
        }
        if self.connection_key != key {
            self.layout = self
                .saved_layouts
                .get(&key)
                .cloned()
                .unwrap_or_default();
            self.layout.sanitize();
            self.connection_key = key;
        }
        self.tab_id = Some(tab_id);
        self.host_label = host_label;
        self.is_prod = is_prod;
        self.visible = true;
    }

    pub fn alloc_req_id(&mut self) -> u64 {
        let id = REQ_ID_BASE | (self.next_req_id & 0xFFFF_FFFF);
        self.next_req_id = self.next_req_id.wrapping_add(1).max(1);
        id
    }

    #[allow(dead_code)]
    pub fn mark_in_flight(&mut self, req_id: u64, now: Instant) {
        self.in_flight_req = Some(req_id);
        self.in_flight_since = Some(now);
        self.last_poll = Some(now);
    }

    pub fn should_poll_now(&self, now: Instant) -> bool {
        if !self.visible || self.paused {
            return false;
        }
        if self.in_flight_req.is_some() {
            let started = self.in_flight_since.or(self.last_poll);
            if started.is_none_or(|at| now.saturating_duration_since(at) < IN_FLIGHT_TIMEOUT) {
                return false;
            }
            return true;
        }
        match self.last_poll {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= REFRESH_INTERVAL,
        }
    }

    pub fn ingest_result(&mut self, req_id: u64, result: Result<String, String>) {
        if self.in_flight_req == Some(req_id) {
            self.in_flight_req = None;
            self.in_flight_since = None;
        }
        match result {
            Ok(output) => {
                self.last_error = None;
                let now = Instant::now();
                let parsed = parse_collect_output(&output);
                self.apply_snapshot(parsed, now);
            }
            Err(err) => {
                self.last_error = Some(err);
            }
        }
    }

    pub fn apply_snapshot(&mut self, snap: ParsedSnapshot, now: Instant) {
        self.ram_used_kib = snap.ram_used_kib;
        self.ram_total_kib = snap.ram_total_kib;
        self.swap_used_kib = snap.swap_used_kib;
        self.swap_total_kib = snap.swap_total_kib;
        self.has_tunnel_iface |= snap.has_tunnel_iface;
        self.processes = snap.processes;
        self.reconcile_selection_and_pending_kill();

        Self::push_sample(&mut self.ram_history, snap.ram_percent);
        Self::push_sample(&mut self.swap_history, snap.swap_percent);

        if let Some((prev, prev_t)) = self.prev_counters.replace((snap.counters.clone(), now)) {
            let dt = now.saturating_duration_since(prev_t).as_secs_f64().max(0.25);
            let total_d = snap.counters.cpu_total.saturating_sub(prev.cpu_total);
            let idle_d = snap.counters.cpu_idle.saturating_sub(prev.cpu_idle);
            let cpu_pct = if total_d > 0 {
                (total_d.saturating_sub(idle_d) as f64 / total_d as f64 * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            Self::push_sample(&mut self.cpu_history, cpu_pct);

            let disk_r = snap
                .counters
                .disk_read_sectors
                .saturating_sub(prev.disk_read_sectors) as f64
                * 512.0
                / dt;
            let disk_w = snap
                .counters
                .disk_write_sectors
                .saturating_sub(prev.disk_write_sectors) as f64
                * 512.0
                / dt;
            Self::push_sample(&mut self.disk_read_history, disk_r);
            Self::push_sample(&mut self.disk_write_history, disk_w);

            let net_rx = snap.counters.net_rx_bytes.saturating_sub(prev.net_rx_bytes) as f64 / dt;
            let net_tx = snap.counters.net_tx_bytes.saturating_sub(prev.net_tx_bytes) as f64 / dt;
            Self::push_sample(&mut self.net_rx_history, net_rx);
            Self::push_sample(&mut self.net_tx_history, net_tx);

            let tun_rx = snap.counters.tun_rx_bytes.saturating_sub(prev.tun_rx_bytes) as f64 / dt;
            let tun_tx = snap.counters.tun_tx_bytes.saturating_sub(prev.tun_tx_bytes) as f64 / dt;
            Self::push_sample(&mut self.tun_rx_history, tun_rx);
            Self::push_sample(&mut self.tun_tx_history, tun_tx);
        } else {
            self.prev_counters = Some((snap.counters, now));
        }
    }

    fn push_sample(buf: &mut VecDeque<f64>, val: f64) {
        if buf.len() >= MAX_TELEMETRY_SAMPLES {
            buf.pop_front();
        }
        buf.push_back(val);
    }

    pub fn filtered_sorted_processes(&self) -> Vec<&RemoteProcessRow> {
        let needle = self.filter.trim().to_ascii_lowercase();
        let mut rows: Vec<&RemoteProcessRow> = self
            .processes
            .iter()
            .filter(|r| {
                if needle.is_empty() {
                    return true;
                }
                r.pid.to_string().contains(&needle)
                    || r.user.to_ascii_lowercase().contains(&needle)
                    || r.comm.to_ascii_lowercase().contains(&needle)
                    || r.exe_path.to_ascii_lowercase().contains(&needle)
                    || r.args.to_ascii_lowercase().contains(&needle)
            })
            .collect();
        rows.sort_by(|a, b| {
            let ord = match self.sort_col {
                ProcessSortColumn::Pid => a.pid.cmp(&b.pid),
                ProcessSortColumn::User => a.user.cmp(&b.user),
                ProcessSortColumn::Stat => a.stat.cmp(&b.stat),
                ProcessSortColumn::Cpu => a
                    .cpu_percent
                    .partial_cmp(&b.cpu_percent)
                    .unwrap_or(std::cmp::Ordering::Equal),
                ProcessSortColumn::Mem => a
                    .mem_percent
                    .partial_cmp(&b.mem_percent)
                    .unwrap_or(std::cmp::Ordering::Equal),
                ProcessSortColumn::Rss => a.rss_kib.cmp(&b.rss_kib),
                ProcessSortColumn::Time => {
                    parse_etime_seconds(&a.elapsed).cmp(&parse_etime_seconds(&b.elapsed))
                }
                ProcessSortColumn::Name => a.comm.cmp(&b.comm),
                ProcessSortColumn::Path => a.exe_path.cmp(&b.exe_path),
                ProcessSortColumn::Command => a.args.cmp(&b.args),
            };
            if self.sort_desc { ord.reverse() } else { ord }
        });
        rows
    }

    /// Shows the independent Processes & Telemetry native window.
    /// Returns `(request_refresh, Option<(pid, signal)>)`.
    pub fn show(&mut self, ctx: &egui::Context) -> (bool, Option<(u32, &'static str)>) {
        if !self.visible {
            return (false, None);
        }
        let mut open = self.visible;
        let mut request_refresh = false;
        let mut confirmed_kill: Option<(u32, &'static str)> = None;

        ui_dialogs::Window::new("msg.42abc45e6a364a34")
            .id(egui::Id::unique("remote-processes-window"))
            .independent(true)
            .default_size([1120.0, 660.0])
            .open(&mut open)
            .show(ctx, |ui| {
                // Header toolbar
                ui.horizontal_wrapped(|ui| {
                    if !self.host_label.is_empty() {
                        ui.strong(&self.host_label);
                    }
                    if self.is_prod {
                        ui.colored_label(egui::Color32::from_rgb(248, 113, 113), "[PROD]");
                    }
                    ui.separator();
                    let pause_label = if self.paused {
                        i18n::text("msg.a42aee58d60a7d2a")
                    } else {
                        i18n::text("msg.65530fd463eac0be")
                    };
                    if ui.button(pause_label).clicked() {
                        self.paused = !self.paused;
                    }
                    if ui.button(i18n::text("msg.603e460bf59cac0f")).clicked() {
                        request_refresh = true;
                    }
                    ui.separator();
                    ui_widgets::field_label(ui, i18n::text("msg.b38fe2f03dd3103e"));
                    let filter_w = (ui.available_width() - 220.0).max(160.0);
                    let filter_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .desired_width(filter_w),
                    );
                    let filter_focused = filter_resp.has_focus();
                    if !filter_focused && self.pending_kill.is_none() {
                        if let Some(pid) = self.selected_pid {
                            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
                                let comm = self
                                    .processes
                                    .iter()
                                    .find(|p| p.pid == pid)
                                    .map(|p| p.comm.clone())
                                    .unwrap_or_default();
                                self.pending_kill = Some(PendingKill {
                                    pid,
                                    comm,
                                    signal: "TERM",
                                });
                            }
                        }
                    }
                    let has_sel = self.selected_pid.is_some();
                    let sel_comm = self
                        .selected_pid
                        .and_then(|pid| self.processes.iter().find(|p| p.pid == pid))
                        .map(|p| p.comm.clone())
                        .unwrap_or_default();
                    ui.separator();
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(i18n::text("msg.302aef3a90cf5266")),
                        )
                        .clicked()
                    {
                        if let Some(pid) = self.selected_pid {
                            self.pending_kill = Some(PendingKill {
                                pid,
                                comm: sel_comm.clone(),
                                signal: "TERM",
                            });
                        }
                    }
                    if ui
                        .add_enabled(
                            has_sel,
                            egui::Button::new(
                                egui::RichText::new(i18n::text("msg.efa925e2eecfa04f"))
                                    .color(egui::Color32::from_rgb(248, 113, 113)),
                            ),
                        )
                        .clicked()
                    {
                        if let Some(pid) = self.selected_pid {
                            self.pending_kill = Some(PendingKill {
                                pid,
                                comm: sel_comm,
                                signal: "KILL",
                            });
                        }
                    }
                });

                if let Some(err) = &self.last_error {
                    ui.colored_label(egui::Color32::from_rgb(248, 113, 113), err);
                }

                // Resizable Braille telemetry dashboard + splitter + process table.
                let mut layout_commit = false;
                let body_h = ui.available_height().max(260.0);
                let usable_h = (body_h - SPLITTER_SIZE).max(160.0);
                let min_dash_h = 128.0_f32.min(usable_h * 0.45);
                let max_dash_h = (usable_h - 96.0).max(min_dash_h);
                let dash_h = (usable_h * self.layout.dashboard_ratio).clamp(min_dash_h, max_dash_h);
                ui.allocate_ui(egui::vec2(ui.available_width(), dash_h), |ui| {
                    layout_commit |= self.render_dashboard_fixed_box(ui, dash_h);
                });

                // Draggable horizontal splitter between Telemetry Dashboard and Process Table.
                let (dash_delta, dash_reset, dash_done) = draw_horizontal_splitter(
                    ui,
                    ui.scope_id().with("remote-proc-dash-table-split"),
                    ui.available_width(),
                );
                if dash_reset {
                    self.layout.dashboard_ratio = ProcessLayoutConfig::default().dashboard_ratio;
                    layout_commit = true;
                } else if dash_delta.abs() > 0.01 && usable_h > 1.0 {
                    self.layout.dashboard_ratio =
                        ((dash_h + dash_delta) / usable_h).clamp(0.18, 0.80);
                }
                if dash_done {
                    layout_commit = true;
                }

                layout_commit |= self.render_process_table(ui);
                if layout_commit {
                    self.persist_current_layout();
                }
            });

        // Kill confirmation modal (guarded by PID + comm identity so vanished/reused PIDs cannot be killed)
        self.reconcile_selection_and_pending_kill();
        if let Some(pk) = self.pending_kill.clone() {
            let mut keep_open = true;
            let mut do_signal: Option<&'static str> = None;
            let mut cancel_kill = false;
            ui_dialogs::Window::new("msg.302aef3a90cf5266")
                .id(egui::Id::unique("remote-process-kill-confirm"))
                .modal(true)
                .compact_modal()
                .default_width(390.0)
                .open(&mut keep_open)
                .show(ctx, |ui| {
                    if self.is_prod {
                        ui.colored_label(
                            egui::Color32::from_rgb(248, 113, 113),
                            "[PROD]",
                        );
                    }
                    ui.label(crate::tr_format!(
                        "msg.e86806be11d5ec02",
                        name = pk.comm,
                        pid = pk.pid
                    ));
                    ui.small(format!("kill -{} {}", pk.signal, pk.pid));
                    ui_widgets::dialog_actions(ui, |ui| {
                        if ui.button(i18n::text("msg.8fbe9b75cbdfbfa6")).clicked() {
                            cancel_kill = true;
                        }
                        if ui_widgets::destructive_enabled(
                            ui,
                            true,
                            i18n::text("msg.efa925e2eecfa04f"),
                        )
                        .clicked()
                        {
                            do_signal = Some("KILL");
                        }
                        if pk.signal != "KILL"
                            && ui_widgets::button_enabled(
                                ui,
                                true,
                                i18n::text("msg.302aef3a90cf5266"),
                            )
                            .clicked()
                        {
                            do_signal = Some("TERM");
                        }
                    });
                });
            if let Some(sig) = do_signal {
                if self.process_matches_identity(pk.pid, &pk.comm) {
                    confirmed_kill = Some((pk.pid, sig));
                }
                self.pending_kill = None;
            } else if cancel_kill || !keep_open {
                self.pending_kill = None;
            }
        }

        self.visible = open;
        (request_refresh, confirmed_kill)
    }

    fn render_dashboard_fixed_box(&mut self, ui: &mut egui::Ui, total_h: f32) -> bool {
        let mut layout_commit = false;
        let total_w = ui.available_width().max(320.0);
        let usable_h = (total_h - SPLITTER_SIZE).max(112.0);
        let min_row_h = 56.0_f32.min(usable_h * 0.45);
        let max_row_h = (usable_h - min_row_h).max(min_row_h);
        let top_row_h = (usable_h * self.layout.charts_v_ratio).clamp(min_row_h, max_row_h);
        let bot_row_h = (usable_h - top_row_h).max(min_row_h);

        let usable_w = (total_w - SPLITTER_SIZE).max(240.0);
        let min_col_w = 120.0_f32.min(usable_w * 0.45);
        let max_col_w = (usable_w - min_col_w).max(min_col_w);
        let cpu_w = (usable_w * self.layout.charts_top_h_ratio).clamp(min_col_w, max_col_w);
        let ram_w = (usable_w - cpu_w).max(min_col_w);
        let disk_w = (usable_w * self.layout.charts_bottom_h_ratio).clamp(min_col_w, max_col_w);
        let net_w = (usable_w - disk_w).max(min_col_w);

        let mono_font = egui::FontId::monospace(11.0);
        let braille_cell = ui
            .painter()
            .layout_no_wrap("\u{28FF}".to_owned(), mono_font.clone(), egui::Color32::WHITE)
            .size();
        let blank_cell = ui
            .painter()
            .layout_no_wrap("\u{2800}".to_owned(), mono_font.clone(), egui::Color32::WHITE)
            .size();
        let char_w = braille_cell.x.max(blank_cell.x).max(6.0);
        let char_h = braille_cell.y.max(blank_cell.y).max(11.0);

        let calc_cols = |w: f32| -> usize { ((w - 16.0) / char_w).floor().max(8.0) as usize };
        let calc_rows = |h: f32| -> usize {
            let inner_h = (h - 20.0).max(char_h * 3.0);
            (inner_h / char_h).floor().max(3.0) as usize
        };

        let cpu_cols = calc_cols(cpu_w);
        let ram_cols = calc_cols(ram_w);
        let disk_cols = calc_cols(disk_w);
        let net_cols = calc_cols(net_w);
        let top_rows = calc_rows(top_row_h);
        let bot_rows = calc_rows(bot_row_h);

        let cpu_slice: Vec<f64> = self.cpu_history.iter().copied().collect();
        let ram_slice: Vec<f64> = self.ram_history.iter().copied().collect();
        let swap_slice: Vec<f64> = self.swap_history.iter().copied().collect();
        let disk_r: Vec<f64> = self.disk_read_history.iter().copied().collect();
        let disk_w_data: Vec<f64> = self.disk_write_history.iter().copied().collect();
        let net_rx: Vec<f64> = self.net_rx_history.iter().copied().collect();
        let net_tx: Vec<f64> = self.net_tx_history.iter().copied().collect();
        let tun_rx: Vec<f64> = self.tun_rx_history.iter().copied().collect();
        let tun_tx: Vec<f64> = self.tun_tx_history.iter().copied().collect();

        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);

        // Top row: CPU | vertical splitter | RAM (+ SWAP)
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            let cpu_vis = &cpu_slice[cpu_slice.len().saturating_sub(cpu_cols)..];
            let cpu_ceil = stepped_percent_ceiling(cpu_vis);
            let cpu_now = cpu_slice.last().copied().unwrap_or(0.0);
            render_single_braille_card(
                ui,
                egui::vec2(cpu_w, top_row_h),
                &format!("CPU {cpu_now:.1}% [0..{cpu_ceil:.0}%]"),
                &cpu_slice,
                cpu_ceil,
                palette::cpu_color(cpu_now),
                cpu_cols,
                top_rows,
                &mono_font,
            );

            let (top_h_delta, top_h_reset, top_h_done) = draw_vertical_splitter(
                ui,
                ui.scope_id().with("remote-proc-charts-top-split"),
                top_row_h,
            );
            if top_h_reset {
                self.layout.charts_top_h_ratio = 0.50;
                layout_commit = true;
            } else if top_h_delta.abs() > 0.01 && usable_w > 1.0 {
                self.layout.charts_top_h_ratio =
                    ((cpu_w + top_h_delta) / usable_w).clamp(0.20, 0.80);
            }
            if top_h_done {
                layout_commit = true;
            }

            let ram_now = ram_slice.last().copied().unwrap_or(0.0);
            let swap_now = swap_slice.last().copied().unwrap_or(0.0);
            if self.swap_total_kib > 0 && top_rows >= 4 {
                let ram_title = format!(
                    "RAM {ram_now:.1}% ({}/{}) · SWAP {swap_now:.0}% [0..100%]",
                    format_kib(self.ram_used_kib),
                    format_kib(self.ram_total_kib),
                );
                render_dual_upward_braille_card(
                    ui,
                    egui::vec2(ram_w, top_row_h),
                    &ram_title,
                    &ram_slice,
                    &swap_slice,
                    100.0,
                    palette::RAM,
                    palette::SWAP,
                    swap_now,
                    ram_cols,
                    top_rows,
                    &mono_font,
                );
            } else {
                let ram_title = format!(
                    "RAM {ram_now:.1}% ({}/{}) [0..100%]",
                    format_kib(self.ram_used_kib),
                    format_kib(self.ram_total_kib),
                );
                render_single_braille_card(
                    ui,
                    egui::vec2(ram_w, top_row_h),
                    &ram_title,
                    &ram_slice,
                    100.0,
                    palette::RAM,
                    ram_cols,
                    top_rows,
                    &mono_font,
                );
            }
        });

        // Draggable horizontal splitter between top chart row and bottom chart row.
        let (v_delta, v_reset, v_done) = draw_horizontal_splitter(
            ui,
            ui.scope_id().with("remote-proc-charts-v-split"),
            total_w,
        );
        if v_reset {
            self.layout.charts_v_ratio = 0.50;
            layout_commit = true;
        } else if v_delta.abs() > 0.01 && usable_h > 1.0 {
            self.layout.charts_v_ratio =
                ((top_row_h + v_delta) / usable_h).clamp(0.20, 0.80);
        }
        if v_done {
            layout_commit = true;
        }

        // Bottom row: Disk R/W | vertical splitter | NET/TUN RX/TX
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            let disk_peak = disk_r
                .iter()
                .rev()
                .take(disk_cols)
                .chain(disk_w_data.iter().rev().take(disk_cols))
                .copied()
                .fold(0.0_f64, f64::max)
                .max(1024.0);
            let disk_title = format!("Disk R/W [peak {}]", format_rate(disk_peak));
            render_mirrored_braille_card(
                ui,
                egui::vec2(disk_w, bot_row_h),
                &disk_title,
                &disk_r,
                &disk_w_data,
                disk_peak,
                palette::DISK_READ,
                palette::DISK_WRITE,
                "▲R",
                "▼W",
                disk_cols,
                bot_rows,
                &mono_font,
            );

            let (bot_h_delta, bot_h_reset, bot_h_done) = draw_vertical_splitter(
                ui,
                ui.scope_id().with("remote-proc-charts-bot-split"),
                bot_row_h,
            );
            if bot_h_reset {
                self.layout.charts_bottom_h_ratio = 0.50;
                layout_commit = true;
            } else if bot_h_delta.abs() > 0.01 && usable_w > 1.0 {
                self.layout.charts_bottom_h_ratio =
                    ((disk_w + bot_h_delta) / usable_w).clamp(0.20, 0.80);
            }
            if bot_h_done {
                layout_commit = true;
            }

            let (rx_data, tx_data, rx_col, tx_col, prefix) = if self.has_tunnel_iface
                && (tun_rx.iter().rev().take(net_cols).any(|&v| v > 0.0)
                    || tun_tx.iter().rev().take(net_cols).any(|&v| v > 0.0))
            {
                (&tun_rx, &tun_tx, palette::TUN_RX, palette::TUN_TX, "TUN")
            } else {
                (&net_rx, &net_tx, palette::NET_RX, palette::NET_TX, "NET")
            };
            let net_peak = rx_data
                .iter()
                .rev()
                .take(net_cols)
                .chain(tx_data.iter().rev().take(net_cols))
                .copied()
                .fold(0.0_f64, f64::max)
                .max(1024.0);
            let net_title = format!("{prefix} RX/TX [peak {}]", format_rate(net_peak));
            render_mirrored_braille_card(
                ui,
                egui::vec2(net_w, bot_row_h),
                &net_title,
                rx_data,
                tx_data,
                net_peak,
                rx_col,
                tx_col,
                "▲RX",
                "▼TX",
                net_cols,
                bot_rows,
                &mono_font,
            );
        });

        layout_commit
    }

    pub(crate) fn process_matches_identity(&self, pid: u32, comm: &str) -> bool {
        self.processes
            .iter()
            .any(|p| p.pid == pid && p.comm == comm)
    }

    pub(crate) fn reconcile_selection_and_pending_kill(&mut self) {
        if let Some(sel) = self.selected_pid {
            if !self.processes.iter().any(|p| p.pid == sel) {
                self.selected_pid = None;
            }
        }
        if let Some(pk) = &self.pending_kill {
            if !self.process_matches_identity(pk.pid, &pk.comm) {
                self.pending_kill = None;
            }
        }
    }

    fn render_process_table(&mut self, ui: &mut egui::Ui) -> bool {
        let mut layout_commit = false;
        let avail_w = ui.available_width().max(320.0);
        let mono = egui::FontId::monospace(PROCESS_TABLE_FONT_SIZE);
        let row_h = process_table_row_height(ui, &mono);
        let widths = self.layout.col_widths;
        let col_specs: [(ProcessSortColumn, &str); 10] = [
            (ProcessSortColumn::Pid, "PID"),
            (ProcessSortColumn::User, "USER"),
            (ProcessSortColumn::Stat, "STAT"),
            (ProcessSortColumn::Cpu, "CPU%"),
            (ProcessSortColumn::Mem, "MEM%"),
            (ProcessSortColumn::Rss, "RSS"),
            (ProcessSortColumn::Time, "TIME+"),
            (ProcessSortColumn::Name, "NAME"),
            (ProcessSortColumn::Path, "PATH"),
            (ProcessSortColumn::Command, "Command"),
        ];

        // Compute exact column x-ranges from saved per-connection widths.
        let mut col_x = [0.0_f32; 11];
        let mut cur_x = 0.0_f32;
        for (i, &w) in widths.iter().enumerate() {
            col_x[i] = cur_x;
            cur_x += w;
        }
        col_x[10] = cur_x;
        let table_w = (cur_x + ACTION_COL_WIDTH).max(avail_w);

        let rows: Vec<RemoteProcessRow> = self
            .filtered_sorted_processes()
            .into_iter()
            .cloned()
            .collect();
        let mut clicked_pid = None;
        let mut kill_request: Option<PendingKill> = None;
        let red_close = egui::Color32::from_rgb(235, 72, 72);

        // Horizontal scroll wraps BOTH sticky header and vertical row list so columns
        // stay 100% locked together even when columns are widened past viewport width.
        egui::ScrollArea::horizontal()
            .id_salt("remote-processes-table-hscroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Sticky crisp htop header bar with draggable column dividers.
                let header_rect = ui.allocate_space(egui::vec2(table_w, row_h)).1;
                ui.painter()
                    .rect_filled(header_rect, 2.0, egui::Color32::from_rgb(20, 82, 76));

                for (i, (col, label)) in col_specs.iter().enumerate() {
                    let w = widths[i];
                    let btn_rect = egui::Rect::from_min_size(
                        egui::pos2(header_rect.left() + col_x[i], header_rect.top()),
                        egui::vec2((w - 4.0).max(16.0), row_h),
                    );
                    let arrow = if self.sort_col == *col {
                        if self.sort_desc { " ▼" } else { " ▲" }
                    } else {
                        ""
                    };
                    if ui
                        .put(
                            btn_rect,
                            egui::Button::new(
                                egui::RichText::new(format!("{label}{arrow}"))
                                    .strong()
                                    .monospace()
                                    .size(PROCESS_TABLE_FONT_SIZE)
                                    .color(egui::Color32::WHITE),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        if self.sort_col == *col {
                            self.sort_desc = !self.sort_desc;
                        } else {
                            self.sort_col = *col;
                            self.sort_desc = matches!(
                                col,
                                ProcessSortColumn::Cpu
                                    | ProcessSortColumn::Mem
                                    | ProcessSortColumn::Rss
                            );
                        }
                    }

                    // Draggable column divider on right edge of column i.
                    let edge_x = header_rect.left() + col_x[i] + w;
                    let handle_rect = egui::Rect::from_center_size(
                        egui::pos2(edge_x, header_rect.center().y),
                        egui::vec2(8.0, row_h),
                    );
                    let sep_resp = ui.interact(
                        handle_rect,
                        ui.scope_id().with(("proc-col-resize", i)),
                        egui::Sense::click_and_drag(),
                    );
                    if sep_resp.hovered() || sep_resp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    let div_color = if sep_resp.hovered() || sep_resp.dragged() {
                        egui::Color32::from_rgb(125, 211, 252)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 48)
                    };
                    ui.painter().line_segment(
                        [
                            egui::pos2(edge_x, header_rect.top() + 3.0),
                            egui::pos2(edge_x, header_rect.bottom() - 3.0),
                        ],
                        egui::Stroke::new(if sep_resp.dragged() { 2.0 } else { 1.0 }, div_color),
                    );
                    if sep_resp.double_clicked() {
                        self.layout.col_widths[i] = DEFAULT_COL_WIDTHS[i];
                        layout_commit = true;
                    } else if sep_resp.dragged() {
                        let dx = sep_resp.drag_delta().x;
                        if dx.abs() > 0.01 {
                            self.layout.col_widths[i] = (self.layout.col_widths[i] + dx)
                                .clamp(MIN_COL_WIDTHS[i], MAX_COL_WIDTH);
                        }
                    }
                    if sep_resp.drag_stopped() {
                        layout_commit = true;
                    }
                }

                egui::ScrollArea::vertical()
                    .id_salt("remote-processes-table-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (idx, row) in rows.iter().enumerate() {
                            let is_sel = self.selected_pid == Some(row.pid);
                            let bg = if is_sel {
                                egui::Color32::from_rgb(30, 64, 96)
                            } else if idx % 2 == 0 {
                                egui::Color32::from_rgb(15, 20, 27)
                            } else {
                                egui::Color32::from_rgb(20, 27, 36)
                            };
                            let row_rect = ui.allocate_space(egui::vec2(table_w, row_h)).1;
                            let painter = ui.painter();
                            painter.rect_filled(row_rect, 0.0, bg);

                            // Subtle vertical column guides for crisp visual structure.
                            let guide_stroke = egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                            );
                            for &x in &col_x[1..=10] {
                                let gx = row_rect.left() + x;
                                painter.line_segment(
                                    [
                                        egui::pos2(gx, row_rect.top()),
                                        egui::pos2(gx, row_rect.bottom()),
                                    ],
                                    guide_stroke,
                                );
                            }

                            // Interactive area covering columns 0..10 (click to select, right-click menu).
                            let click_rect = egui::Rect::from_min_max(
                                row_rect.min,
                                egui::pos2(row_rect.left() + col_x[10], row_rect.bottom()),
                            );
                            let row_resp = ui.interact(
                                click_rect,
                                ui.scope_id().with(("proc-row", row.pid)),
                                egui::Sense::click(),
                            );
                            if row_resp.clicked() {
                                clicked_pid = Some(row.pid);
                            }
                            if row_resp.hovered()
                                && (!row.exe_path.is_empty() || !row.args.is_empty())
                            {
                                row_resp.clone().on_hover_text(format!(
                                    "{} (PID {})\n{}\n{}",
                                    row.comm, row.pid, row.exe_path, row.args
                                ));
                            }
                            row_resp.context_menu(|ui| {
                                clicked_pid = Some(row.pid);
                                if ui.button(i18n::text("msg.302aef3a90cf5266")).clicked() {
                                    kill_request = Some(PendingKill {
                                        pid: row.pid,
                                        comm: row.comm.clone(),
                                        signal: "TERM",
                                    });
                                    ui.close();
                                }
                                if ui
                                    .button(
                                        egui::RichText::new(i18n::text("msg.efa925e2eecfa04f"))
                                            .color(red_close),
                                    )
                                    .clicked()
                                {
                                    kill_request = Some(PendingKill {
                                        pid: row.pid,
                                        comm: row.comm.clone(),
                                        signal: "KILL",
                                    });
                                    ui.close();
                                }
                            });

                            // Paint each cell directly at exact pixel coordinates for zero column drift.
                            let paint_cell = |col_idx: usize,
                                              text: &str,
                                              align: egui::Align,
                                              color: egui::Color32| {
                                let cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(row_rect.left() + col_x[col_idx], row_rect.top()),
                                    egui::vec2(widths[col_idx], row_h),
                                )
                                .shrink2(egui::vec2(4.0, 0.0));
                                let galley =
                                    painter.layout_no_wrap(text.to_owned(), mono.clone(), color);
                                let pos_x = match align {
                                    egui::Align::Max => {
                                        (cell_rect.right() - galley.size().x).max(cell_rect.left())
                                    }
                                    egui::Align::Center => {
                                        cell_rect.center().x - galley.size().x * 0.5
                                    }
                                    _ => cell_rect.left(),
                                };
                                let pos_y = cell_rect.center().y - galley.size().y * 0.5;
                                painter
                                    .with_clip_rect(cell_rect)
                                    .galley(egui::pos2(pos_x, pos_y), galley, color);
                            };

                            let stat_color = if row.stat.starts_with('R') {
                                egui::Color32::from_rgb(74, 222, 128)
                            } else if row.stat.starts_with('Z') {
                                egui::Color32::from_rgb(248, 113, 113)
                            } else {
                                egui::Color32::from_rgb(150, 160, 175)
                            };
                            let cpu_color = if row.cpu_percent >= 50.0 {
                                egui::Color32::from_rgb(248, 113, 113)
                            } else if row.cpu_percent >= 15.0 {
                                egui::Color32::from_rgb(250, 204, 21)
                            } else if row.cpu_percent > 0.0 {
                                egui::Color32::from_rgb(74, 222, 128)
                            } else {
                                egui::Color32::from_rgb(130, 140, 155)
                            };
                            let mem_color = if row.mem_percent >= 25.0 {
                                egui::Color32::from_rgb(250, 204, 21)
                            } else {
                                egui::Color32::from_rgb(180, 215, 245)
                            };

                            paint_cell(
                                0,
                                &row.pid.to_string(),
                                egui::Align::Max,
                                egui::Color32::from_rgb(220, 226, 234),
                            );
                            paint_cell(
                                1,
                                &row.user,
                                egui::Align::Min,
                                egui::Color32::from_rgb(125, 211, 252),
                            );
                            paint_cell(2, &row.stat, egui::Align::Center, stat_color);
                            paint_cell(
                                3,
                                &format!("{:.1}", row.cpu_percent),
                                egui::Align::Max,
                                cpu_color,
                            );
                            paint_cell(
                                4,
                                &format!("{:.1}", row.mem_percent),
                                egui::Align::Max,
                                mem_color,
                            );
                            paint_cell(
                                5,
                                &format_kib(row.rss_kib),
                                egui::Align::Max,
                                egui::Color32::from_rgb(200, 208, 218),
                            );
                            paint_cell(
                                6,
                                &row.elapsed,
                                egui::Align::Min,
                                egui::Color32::from_rgb(175, 184, 196),
                            );
                            paint_cell(
                                7,
                                &row.comm,
                                egui::Align::Min,
                                egui::Color32::from_rgb(253, 224, 71),
                            );
                            paint_cell(
                                8,
                                &row.exe_path,
                                egui::Align::Min,
                                egui::Color32::from_rgb(148, 163, 184),
                            );
                            paint_cell(
                                9,
                                &row.args,
                                egui::Align::Min,
                                egui::Color32::from_rgb(240, 244, 248),
                            );

                            // Red X kill button in the Action column.
                            let action_rect = egui::Rect::from_min_size(
                                egui::pos2(row_rect.left() + col_x[10], row_rect.top()),
                                egui::vec2(ACTION_COL_WIDTH, row_h),
                            );
                            let kill_tip = i18n::text("msg.302aef3a90cf5266");
                            let x_resp = ui
                                .interact(
                                    action_rect,
                                    ui.scope_id().with(("proc-kill-x", row.pid)),
                                    egui::Sense::click(),
                                )
                                .on_hover_text(kill_tip);
                            x_resp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::Role::Button,
                                    true,
                                    format!("{kill_tip}: {} (PID {})", row.comm, row.pid),
                                )
                            });
                            if x_resp.has_focus() {
                                ui_widgets::paint_button_focus_ring(
                                    ui,
                                    action_rect.shrink(1.0),
                                    4.0,
                                );
                            }
                            let icon_rect = egui::Rect::from_center_size(
                                action_rect.center(),
                                egui::vec2(12.0, 12.0),
                            );
                            ui_widgets::paint_icon(
                                ui,
                                icon_rect,
                                ui_widgets::Icon::Close,
                                egui::Stroke::new(
                                    if x_resp.hovered() { 2.0 } else { 1.6 },
                                    if x_resp.hovered() {
                                        egui::Color32::from_rgb(255, 100, 100)
                                    } else {
                                        red_close
                                    },
                                ),
                            );
                            if x_resp.clicked() {
                                kill_request = Some(PendingKill {
                                    pid: row.pid,
                                    comm: row.comm.clone(),
                                    signal: "TERM",
                                });
                            }
                        }
                    });
            });
        if let Some(pid) = clicked_pid {
            self.selected_pid = Some(pid);
        }
        if let Some(pk) = kill_request {
            self.selected_pid = Some(pk.pid);
            self.pending_kill = Some(pk);
        }
        layout_commit
    }
}

/// Interactive horizontal drag splitter (adjusts vertical heights).
/// Returns `(drag_delta_y, reset_double_clicked, drag_stopped)`.
fn draw_horizontal_splitter(ui: &mut egui::Ui, id: egui::Id, width: f32) -> (f32, bool, bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width.max(16.0), SPLITTER_SIZE), egui::Sense::hover());
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    let active = resp.hovered() || resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let color = if resp.dragged() {
        egui::Color32::from_rgb(56, 189, 248)
    } else if resp.hovered() {
        egui::Color32::from_rgb(100, 148, 186)
    } else {
        egui::Color32::from_rgb(44, 56, 70)
    };
    let y = rect.center().y;
    ui.painter().line_segment(
        [egui::pos2(rect.left() + 2.0, y), egui::pos2(rect.right() - 2.0, y)],
        egui::Stroke::new(if active { 2.0 } else { 1.0 }, color),
    );
    let grip_half = 18.0_f32.min(rect.width() * 0.25);
    ui.painter().line_segment(
        [
            egui::pos2(rect.center().x - grip_half, y),
            egui::pos2(rect.center().x + grip_half, y),
        ],
        egui::Stroke::new(if active { 3.0 } else { 2.0 }, color),
    );
    let delta = if resp.dragged() { resp.drag_delta().y } else { 0.0 };
    (delta, resp.double_clicked(), resp.drag_stopped())
}

/// Interactive vertical drag splitter (adjusts horizontal widths).
/// Returns `(drag_delta_x, reset_double_clicked, drag_stopped)`.
fn draw_vertical_splitter(ui: &mut egui::Ui, id: egui::Id, height: f32) -> (f32, bool, bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(SPLITTER_SIZE, height.max(16.0)), egui::Sense::hover());
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    let active = resp.hovered() || resp.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let color = if resp.dragged() {
        egui::Color32::from_rgb(56, 189, 248)
    } else if resp.hovered() {
        egui::Color32::from_rgb(100, 148, 186)
    } else {
        egui::Color32::from_rgb(44, 56, 70)
    };
    let x = rect.center().x;
    ui.painter().line_segment(
        [egui::pos2(x, rect.top() + 8.0), egui::pos2(x, rect.bottom() - 4.0)],
        egui::Stroke::new(if active { 2.0 } else { 1.0 }, color),
    );
    let grip_half = 14.0_f32.min(rect.height() * 0.25);
    ui.painter().line_segment(
        [
            egui::pos2(x, rect.center().y - grip_half),
            egui::pos2(x, rect.center().y + grip_half),
        ],
        egui::Stroke::new(if active { 3.0 } else { 2.0 }, color),
    );
    let delta = if resp.dragged() { resp.drag_delta().x } else { 0.0 };
    (delta, resp.double_clicked(), resp.drag_stopped())
}

fn render_single_braille_card(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    title: &str,
    data: &[f64],
    ceiling: f64,
    color: egui::Color32,
    cols: usize,
    rows: usize,
    font_id: &egui::FontId,
) {
    let (card_rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let border_top = card_rect.top() + 7.0;
    let border_rect = egui::Rect::from_min_max(
        egui::pos2(card_rect.left(), border_top),
        card_rect.max,
    );
    let painter = ui.painter();
    painter.rect_filled(border_rect, 4.0, palette::PANEL_BG);
    painter.rect_stroke(
        border_rect,
        4.0,
        egui::Stroke::new(1.0, palette::PANEL_BORDER),
        egui::StrokeKind::Inside,
    );
    let title_font = egui::FontId::monospace(11.0);
    let title_galley = painter.layout_no_wrap(title.to_owned(), title_font, color);
    let title_x = card_rect.left() + 10.0;
    let title_h = title_galley.size().y;
    let erase_rect = egui::Rect::from_min_size(
        egui::pos2(title_x - 3.0, border_top - title_h * 0.5),
        egui::vec2(title_galley.size().x + 6.0, title_h),
    );
    painter.rect_filled(erase_rect, 0.0, palette::PANEL_BG);
    painter.galley(
        egui::pos2(title_x, border_top - title_h * 0.5),
        title_galley,
        color,
    );
    let inner = egui::Rect::from_min_max(
        egui::pos2(border_rect.left() + 6.0, border_top + title_h * 0.5 + 2.0),
        egui::pos2(border_rect.right() - 6.0, border_rect.bottom() - 4.0),
    );
    let mut canvas = BrailleCanvas::new(cols, rows);
    canvas.draw_upward_series(data, ceiling);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for r in 0..rows {
        canvas.append_row_to_job(&mut job, r, color, font_id, false);
        if r + 1 < rows {
            job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
        }
    }
    let galley = painter.layout_job(job);
    painter.with_clip_rect(inner).galley(inner.min, galley, color);
}

#[allow(clippy::too_many_arguments)]
fn render_dual_upward_braille_card(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    title: &str,
    primary: &[f64],
    secondary: &[f64],
    ceiling: f64,
    primary_color: egui::Color32,
    secondary_color: egui::Color32,
    swap_now: f64,
    cols: usize,
    rows: usize,
    font_id: &egui::FontId,
) {
    let usable = rows.saturating_sub(1);
    let top_rows = ((usable * 2) / 3).max(2).min(usable.saturating_sub(1).max(1));
    let bot_rows = usable.saturating_sub(top_rows).max(1);
    let (card_rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let border_top = card_rect.top() + 7.0;
    let border_rect = egui::Rect::from_min_max(
        egui::pos2(card_rect.left(), border_top),
        card_rect.max,
    );
    let painter = ui.painter();
    painter.rect_filled(border_rect, 4.0, palette::PANEL_BG);
    painter.rect_stroke(
        border_rect,
        4.0,
        egui::Stroke::new(1.0, palette::PANEL_BORDER),
        egui::StrokeKind::Inside,
    );
    let title_font = egui::FontId::monospace(11.0);
    let title_galley = painter.layout_no_wrap(title.to_owned(), title_font, primary_color);
    let title_x = card_rect.left() + 10.0;
    let title_h = title_galley.size().y;
    let erase_rect = egui::Rect::from_min_size(
        egui::pos2(title_x - 3.0, border_top - title_h * 0.5),
        egui::vec2(title_galley.size().x + 6.0, title_h),
    );
    painter.rect_filled(erase_rect, 0.0, palette::PANEL_BG);
    painter.galley(
        egui::pos2(title_x, border_top - title_h * 0.5),
        title_galley,
        primary_color,
    );
    let inner = egui::Rect::from_min_max(
        egui::pos2(border_rect.left() + 6.0, border_top + title_h * 0.5 + 2.0),
        egui::pos2(border_rect.right() - 6.0, border_rect.bottom() - 4.0),
    );
    let mut top_canvas = BrailleCanvas::new(cols, top_rows);
    top_canvas.draw_upward_series(primary, ceiling);
    let mut bot_canvas = BrailleCanvas::new(cols, bot_rows);
    bot_canvas.draw_upward_series(secondary, ceiling);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for r in 0..top_rows {
        top_canvas.append_row_to_job(&mut job, r, primary_color, font_id, false);
        job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
    }
    let sep_label = format!("── SWAP {swap_now:.0}% ");
    let sep_pad_len = cols.saturating_sub(sep_label.chars().count());
    let sep_pad: String = std::iter::repeat_n('─', sep_pad_len).collect();
    job.append(
        &sep_label,
        0.0,
        egui::TextFormat::simple(font_id.clone(), secondary_color),
    );
    job.append(
        &sep_pad,
        0.0,
        egui::TextFormat::simple(font_id.clone(), palette::GRID),
    );
    job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
    for r in 0..bot_rows {
        bot_canvas.append_row_to_job(&mut job, r, secondary_color, font_id, false);
        if r + 1 < bot_rows {
            job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
        }
    }
    let galley = painter.layout_job(job);
    painter.with_clip_rect(inner).galley(inner.min, galley, primary_color);
}

#[allow(clippy::too_many_arguments)]
fn render_mirrored_braille_card(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    title: &str,
    up_data: &[f64],
    down_data: &[f64],
    peak: f64,
    up_color: egui::Color32,
    down_color: egui::Color32,
    up_label: &str,
    down_label: &str,
    cols: usize,
    rows: usize,
    font_id: &egui::FontId,
) {
    let half_rows = (rows.saturating_sub(1) / 2).max(1);
    let (card_rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let border_top = card_rect.top() + 7.0;
    let border_rect = egui::Rect::from_min_max(
        egui::pos2(card_rect.left(), border_top),
        card_rect.max,
    );
    let painter = ui.painter();
    painter.rect_filled(border_rect, 4.0, palette::PANEL_BG);
    painter.rect_stroke(
        border_rect,
        4.0,
        egui::Stroke::new(1.0, palette::PANEL_BORDER),
        egui::StrokeKind::Inside,
    );
    let title_font = egui::FontId::monospace(11.0);
    let title_galley = painter.layout_no_wrap(title.to_owned(), title_font, up_color);
    let title_x = card_rect.left() + 10.0;
    let title_h = title_galley.size().y;
    let erase_rect = egui::Rect::from_min_size(
        egui::pos2(title_x - 3.0, border_top - title_h * 0.5),
        egui::vec2(title_galley.size().x + 6.0, title_h),
    );
    painter.rect_filled(erase_rect, 0.0, palette::PANEL_BG);
    painter.galley(
        egui::pos2(title_x, border_top - title_h * 0.5),
        title_galley,
        up_color,
    );
    let inner = egui::Rect::from_min_max(
        egui::pos2(border_rect.left() + 6.0, border_top + title_h * 0.5 + 2.0),
        egui::pos2(border_rect.right() - 6.0, border_rect.bottom() - 4.0),
    );
    let mut up_canvas = BrailleCanvas::new(cols, half_rows);
    up_canvas.draw_upward_series(up_data, peak);
    let mut down_canvas = BrailleCanvas::new(cols, half_rows);
    down_canvas.draw_downward_series(down_data, peak);

    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for r in 0..half_rows {
        up_canvas.append_row_to_job(&mut job, r, up_color, font_id, false);
        job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
    }
    let axis_text_up = format!("── {up_label} ");
    let axis_text_mid = "─── ";
    let axis_text_down = format!("{down_label} ──");
    job.append(
        &axis_text_up,
        0.0,
        egui::TextFormat::simple(font_id.clone(), up_color),
    );
    job.append(
        axis_text_mid,
        0.0,
        egui::TextFormat::simple(font_id.clone(), palette::GRID),
    );
    job.append(
        &axis_text_down,
        0.0,
        egui::TextFormat::simple(font_id.clone(), down_color),
    );
    job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
    for r in 0..half_rows {
        down_canvas.append_row_to_job(&mut job, r, down_color, font_id, true);
        if r + 1 < half_rows {
            job.append("\n", 0.0, egui::TextFormat::simple(font_id.clone(), palette::GRID));
        }
    }
    let galley = painter.layout_job(job);
    painter.with_clip_rect(inner).galley(inner.min, galley, up_color);
}



const PROCESS_TABLE_FONT_SIZE: f32 = 12.0;

fn process_table_row_height(ui: &egui::Ui, font: &egui::FontId) -> f32 {
    let text_h = ui
        .painter()
        .layout_no_wrap("Ag01".to_owned(), font.clone(), egui::Color32::WHITE)
        .size()
        .y;
    (text_h + 8.0).ceil().max(24.0)
}
