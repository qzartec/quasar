use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorExecMode {
    PersistentNonPtyShell,
    OneShotExec,
}

pub fn choose_monitor_exec_mode(login_shell: &str) -> MonitorExecMode {
    let first_token = login_shell.split_whitespace().next().unwrap_or("");
    let basename = first_token
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let normalized = basename.strip_suffix(".exe").unwrap_or(&basename);
    match normalized {
        "fish" | "nu" | "nushell" | "pwsh" | "powershell" => MonitorExecMode::OneShotExec,
        _ => MonitorExecMode::PersistentNonPtyShell,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MonitorEndpoint {
    pub host: String,
    pub port: u16,
    pub user: String,
}

impl MonitorEndpoint {
    pub fn new(host: &str, port: u16, user: &str) -> Self {
        Self {
            host: host.trim().to_ascii_lowercase(),
            port,
            user: user.trim().to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct LeaseAcquisition {
    pub refcount: usize,
    pub should_start_poller: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MonitoringLeases {
    leases: HashMap<MonitorEndpoint, usize>,
    stopped_agents: HashSet<MonitorEndpoint>,
}

impl MonitoringLeases {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn acquire(&mut self, host: &str, port: u16, user: &str) -> LeaseAcquisition {
        let endpoint = MonitorEndpoint::new(host, port, user);
        let entry = self.leases.entry(endpoint.clone()).or_insert(0);
        let was_zero = *entry == 0;
        *entry = entry.saturating_add(1);
        let refcount = *entry;
        let stopped = self.stopped_agents.contains(&endpoint);
        LeaseAcquisition {
            refcount,
            should_start_poller: was_zero && !stopped,
        }
    }

    pub fn release(&mut self, host: &str, port: u16, user: &str) -> usize {
        let endpoint = MonitorEndpoint::new(host, port, user);
        if let Some(count) = self.leases.get_mut(&endpoint) {
            if *count <= 1 {
                self.leases.remove(&endpoint);
                return 0;
            }
            *count -= 1;
            return *count;
        }
        0
    }

    #[allow(dead_code)]
    pub fn refcount(&self, host: &str, port: u16, user: &str) -> usize {
        let endpoint = MonitorEndpoint::new(host, port, user);
        self.leases.get(&endpoint).copied().unwrap_or(0)
    }

    pub fn active_pollers(&self) -> usize {
        self.leases
            .iter()
            .filter(|(ep, &count)| count > 0 && !self.stopped_agents.contains(*ep))
            .count()
    }

    #[allow(dead_code)]
    pub fn mark_agent_stopped(&mut self, host: &str, port: u16, user: &str) {
        let endpoint = MonitorEndpoint::new(host, port, user);
        self.stopped_agents.insert(endpoint);
    }

    #[allow(dead_code)]
    pub fn is_agent_stopped(&self, host: &str, port: u16, user: &str) -> bool {
        let endpoint = MonitorEndpoint::new(host, port, user);
        self.stopped_agents.contains(&endpoint)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteOs {
    Linux,
    FreeBsd,
    MacOs,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RemoteEnvInfo {
    pub os: RemoteOs,
    pub login_shell: String,
    pub exec_mode: MonitorExecMode,
}

#[derive(Clone, Debug)]
pub struct MonitorPollerState {
    pub env_info: Option<RemoteEnvInfo>,
    pub agent_stopped: bool,
    pub process_list_requested: bool,
}

impl Default for MonitorPollerState {
    fn default() -> Self {
        Self {
            env_info: None,
            agent_stopped: false,
            process_list_requested: false,
        }
    }
}

impl MonitorPollerState {
    #[allow(dead_code)]
    pub fn on_agent_refusal(&mut self) {
        self.agent_stopped = true;
    }

    pub fn should_poll(&self) -> bool {
        !self.agent_stopped
    }

    pub fn should_fetch_processes(&self) -> bool {
        !self.agent_stopped && self.process_list_requested
    }
}

pub const PHASE1_ENV_PROBE_CMD: &str =
    "env LC_ALL=C uname -s; env LC_ALL=C printf '%s\\n' \"$SHELL\"";

#[allow(dead_code)]
pub fn build_c_locale_command(command: &str) -> String {
    let trimmed = command.trim();
    if trimmed.starts_with("env LC_ALL=C ") {
        trimmed.to_string()
    } else {
        format!("env LC_ALL=C {trimmed}")
    }
}

pub fn parse_remote_env_info(probe_output: &str) -> RemoteEnvInfo {
    let mut lines = probe_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let os_line = lines.next().unwrap_or("");
    let shell_line = lines.next().unwrap_or("");
    let os = match os_line.to_ascii_lowercase().as_str() {
        "linux" => RemoteOs::Linux,
        "freebsd" => RemoteOs::FreeBsd,
        "darwin" => RemoteOs::MacOs,
        _ => RemoteOs::Unknown,
    };
    let exec_mode = choose_monitor_exec_mode(shell_line);
    RemoteEnvInfo {
        os,
        login_shell: shell_line.to_string(),
        exec_mode,
    }
}

pub fn phase2_metrics_command(env: &RemoteEnvInfo, include_processes: bool) -> String {
    let base = match env.os {
        RemoteOs::Linux => {
            "env LC_ALL=C sh -c 'cat /proc/stat; echo ===MEM===; cat /proc/meminfo; echo ===DF===; df -kP -x tmpfs; echo ===NET===; cat /proc/net/dev'"
        }
        RemoteOs::FreeBsd => {
            "env LC_ALL=C sh -c 'sysctl -n kern.cp_time; echo ===MEM===; sysctl hw.physmem vm.stats.vm.v_page_size vm.stats.vm.v_free_count vm.stats.vm.v_inactive_count kstat.zfs.misc.arcstats.size 2>/dev/null; echo ===DF===; df -kP'"
        }
        RemoteOs::MacOs => {
            "env LC_ALL=C sh -c 'top -l 1 -n 0; echo ===DF===; df -kP'"
        }
        RemoteOs::Unknown => "env LC_ALL=C df -kP",
    };
    if include_processes {
        format!("{base}; env LC_ALL=C ps -eo pid,pcpu,pmem,comm")
    } else {
        base.to_string()
    }
}

pub fn parse_decimal_f64(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().trim_end_matches('%').trim().replace(',', ".");
    let value = cleaned.parse::<f64>().ok()?;
    if value.is_finite() {
        Some(value)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuCoreSample {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuCoreSample {
    pub fn total(&self) -> u64 {
        self.user
            .saturating_add(self.nice)
            .saturating_add(self.system)
            .saturating_add(self.idle)
            .saturating_add(self.iowait)
            .saturating_add(self.irq)
            .saturating_add(self.softirq)
            .saturating_add(self.steal)
    }

    pub fn idle_total(&self) -> u64 {
        self.idle.saturating_add(self.iowait)
    }

    pub fn usage_percent_since(&self, previous: &Self) -> f64 {
        let total_delta = self.total().saturating_sub(previous.total());
        if total_delta == 0 {
            return 0.0;
        }
        let idle_delta = self.idle_total().saturating_sub(previous.idle_total());
        let busy_delta = total_delta.saturating_sub(idle_delta);
        ((busy_delta as f64) / (total_delta as f64) * 100.0).clamp(0.0, 100.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct MemoryMetrics {
    pub total_kib: u64,
    pub available_kib: u64,
    pub used_kib: u64,
    pub swap_used_kib: u64,
    pub zfs_arc_kib: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct DiskMetrics {
    pub used_percent: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct NetInterfaceSample {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

pub fn parse_linux_proc_stat(output: &str) -> Vec<CpuCoreSample> {
    let mut cores = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let Some(label) = parts.next() else {
            continue;
        };
        if !label.starts_with("cpu") {
            continue;
        }
        let nums: Vec<u64> = parts.filter_map(|p| p.parse::<u64>().ok()).collect();
        if nums.len() < 4 {
            continue;
        }
        cores.push(CpuCoreSample {
            user: nums[0],
            nice: nums[1],
            system: nums[2],
            idle: nums[3],
            iowait: nums.get(4).copied().unwrap_or(0),
            irq: nums.get(5).copied().unwrap_or(0),
            softirq: nums.get(6).copied().unwrap_or(0),
            steal: nums.get(7).copied().unwrap_or(0),
        });
    }
    cores
}

pub fn parse_linux_proc_meminfo(output: &str) -> MemoryMetrics {
    let mut total_kib = 0u64;
    let mut available_kib = None;
    let mut free_kib = 0u64;
    let mut buffers_kib = 0u64;
    let mut cached_kib = 0u64;
    let mut swap_total_kib = 0u64;
    let mut swap_free_kib = 0u64;

    for line in output.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let value = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        match key.trim() {
            "MemTotal" => total_kib = value,
            "MemAvailable" => available_kib = Some(value),
            "MemFree" => free_kib = value,
            "Buffers" => buffers_kib = value,
            "Cached" => cached_kib = value,
            "SwapTotal" => swap_total_kib = value,
            "SwapFree" => swap_free_kib = value,
            _ => {}
        }
    }

    let available = available_kib.unwrap_or_else(|| {
        free_kib
            .saturating_add(buffers_kib)
            .saturating_add(cached_kib)
            .min(total_kib)
    });
    let used_kib = total_kib.saturating_sub(available);
    let swap_used_kib = swap_total_kib.saturating_sub(swap_free_kib);

    MemoryMetrics {
        total_kib,
        available_kib: available,
        used_kib,
        swap_used_kib,
        zfs_arc_kib: None,
    }
}

pub fn parse_df_kp(output: &str) -> Vec<DiskMetrics> {
    let mut disks = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Filesystem") {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 6 {
            continue;
        }
        let filesystem = parts[0];
        if filesystem == "tmpfs" || filesystem == "devtmpfs" {
            continue;
        }
        let Ok(total_kib) = parts[1].parse::<u64>() else {
            continue;
        };
        let Ok(used_kib) = parts[2].parse::<u64>() else {
            continue;
        };
        if parts[3].parse::<u64>().is_err() {
            continue;
        }
        let used_percent = parse_decimal_f64(parts[4]).unwrap_or_else(|| {
            if total_kib == 0 {
                0.0
            } else {
                (used_kib as f64) / (total_kib as f64) * 100.0
            }
        });
        disks.push(DiskMetrics { used_percent });
    }
    disks
}

pub fn parse_linux_proc_net_dev(output: &str) -> Vec<NetInterfaceSample> {
    let mut samples = Vec::new();
    for line in output.lines() {
        let Some((iface_raw, stats_raw)) = line.split_once(':') else {
            continue;
        };
        let interface = iface_raw.trim();
        if interface.is_empty() {
            continue;
        }
        let cols: Vec<u64> = stats_raw
            .split_whitespace()
            .filter_map(|v| v.parse::<u64>().ok())
            .collect();
        if cols.len() < 9 {
            continue;
        }
        samples.push(NetInterfaceSample {
            rx_bytes: cols[0],
            tx_bytes: cols[8],
        });
    }
    samples
}

pub fn parse_freebsd_cp_time(output: &str) -> Option<CpuCoreSample> {
    let payload = output
        .split_once(':')
        .map(|(_, right)| right)
        .unwrap_or(output);
    let nums: Vec<u64> = payload
        .split_whitespace()
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if nums.len() < 5 {
        return None;
    }
    Some(CpuCoreSample {
        user: nums[0],
        nice: nums[1],
        system: nums[2],
        irq: nums[3],
        idle: nums[4],
        iowait: 0,
        softirq: 0,
        steal: 0,
    })
}

pub fn parse_freebsd_memory_and_zfs(output: &str) -> MemoryMetrics {
    let mut physmem_bytes = 0u64;
    let mut page_size = 4096u64;
    let mut free_pages = 0u64;
    let mut inactive_pages = 0u64;
    let mut zfs_arc_bytes: Option<u64> = None;

    for line in output.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let parsed = val.trim().parse::<u64>().ok();
        let Some(num) = parsed else {
            continue;
        };
        match key.trim() {
            "hw.physmem" => physmem_bytes = num,
            "vm.stats.vm.v_page_size" => page_size = num,
            "vm.stats.vm.v_free_count" => free_pages = num,
            "vm.stats.vm.v_inactive_count" => inactive_pages = num,
            "kstat.zfs.misc.arcstats.size" => zfs_arc_bytes = Some(num),
            _ => {}
        }
    }

    let total_kib = physmem_bytes / 1024;
    let free_kib = free_pages.saturating_mul(page_size) / 1024;
    let inactive_kib = inactive_pages.saturating_mul(page_size) / 1024;
    let zfs_arc_kib = zfs_arc_bytes.map(|b| b / 1024);
    let available_kib = free_kib
        .saturating_add(inactive_kib)
        .saturating_add(zfs_arc_kib.unwrap_or(0))
        .min(total_kib);
    let used_kib = total_kib.saturating_sub(available_kib);

    MemoryMetrics {
        total_kib,
        available_kib,
        used_kib,
        swap_used_kib: 0,
        zfs_arc_kib,
    }
}

pub fn parse_macos_cpu_line(output: &str) -> Option<(f64, f64, f64)> {
    for line in output.lines() {
        let Some(rest) = line.strip_prefix("CPU usage:") else {
            continue;
        };
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let mut user = None;
        let mut sys = None;
        let mut idle = None;
        for pair in tokens.chunks_exact(2) {
            let Some(val) = parse_decimal_f64(pair[0]) else {
                continue;
            };
            match pair[1].trim_end_matches(',') {
                "user" => user = Some(val),
                "sys" => sys = Some(val),
                "idle" => idle = Some(val),
                _ => {}
            }
        }
        if let (Some(u), Some(s), Some(i)) = (user, sys, idle) {
            return Some((u, s, i));
        }
    }
    None
}


