use crate::session::Session;

const MAX_URI: usize = 8192;

pub const BASH_HOOK: &str = r#"if ! declare -F __codebase_report_pwd >/dev/null; then
    __codebase_report_pwd() {
        local LC_ALL=C path=$PWD escaped='' byte char i
        for ((i = 0; i < ${#path}; i++)); do
            char=${path:i:1}
            case $char in
                [a-zA-Z0-9._~/\-]) escaped+=$char ;;
                *) printf -v byte '%%%02X' "'$char"; escaped+=$byte ;;
            esac
        done
        printf '\033]7;file://%s\007' "$escaped"
    }
    __codebase_report_session() {
        local LC_ALL=C line number command encoded='' byte i
        local load='-' memory='-' disk='-' uptime='-' rest total=0 available=0 key value
        local -i last=${__batat_history_id:-0}
        if [[ -o history ]]; then
            line=$(HISTTIMEFORMAT= builtin history 1)
            if [[ $line =~ ^[[:space:]]*([0-9]+)[[:space:]][[:space:]](.*)$ ]]; then
                number=${BASH_REMATCH[1]} command=${BASH_REMATCH[2]}
                if [[ $last != 0 && $number != "$last" && ${#command} -le 2048 ]]; then
                    for ((i = 0; i < ${#command}; i++)); do
                        printf -v byte '%02X' "'${command:i:1}"
                        encoded+=$byte
                    done
                    printf '\033]777;batat-history;%s\007' "$encoded"
                fi
                __batat_history_id=$number
            elif [[ $last == 0 ]]; then
                __batat_history_id=-1
            fi
        fi
        if (( SECONDS >= ${__batat_stats_due:-0} )); then
            if [[ -z ${__batat_stats_seen:-} ]]; then
                __batat_stats_seen=1
                __batat_stats_due=$((SECONDS + 3))
            else
                __batat_stats_due=$((SECONDS + 15))
            fi
            [[ ! -r /proc/loadavg ]] || read -r load rest </proc/loadavg
            [[ ! -r /proc/uptime ]] || read -r uptime rest </proc/uptime
            if [[ -r /proc/meminfo ]]; then
                while read -r key value rest; do
                    case $key in MemTotal:) total=$value ;; MemAvailable:) available=$value; break ;; esac
                done </proc/meminfo
            fi
            if (( total > 0 && available > 0 && available <= total )); then
                memory=$(((total - available) * 100 / total))
            fi
            if command -v timeout >/dev/null 2>&1 && command -v df >/dev/null 2>&1; then
                while read -r rest rest rest rest value rest; do
                    [[ $value =~ ^([0-9]+)%$ ]] && disk=${BASH_REMATCH[1]}
                done < <(LC_ALL=C command timeout -k 1 1 df -P -- / 2>/dev/null)
            fi
            local cpu_total='-' cpu_idle='-' user nice system idle iowait irq softirq steal
            if [[ -r /proc/stat ]] && read -r key user nice system idle iowait irq softirq steal rest </proc/stat && [[ $key == cpu ]]; then
                cpu_idle=$((idle + iowait))
                cpu_total=$((user + nice + system + cpu_idle + irq + softirq + steal))
            fi
            local host='-' ip='-'
            if [[ -n ${HOSTNAME:-} ]]; then
                host=${HOSTNAME%%.*}
            elif [[ -r /proc/sys/kernel/hostname ]]; then
                read -r host </proc/sys/kernel/hostname
                host=${host%%.*}
            fi
            if [[ -n ${SSH_CONNECTION:-} ]]; then
                read -r rest rest ip rest <<<"$SSH_CONNECTION"
            fi
            host=${host//,/}
            ip=${ip//,/}
            printf '\033]777;batat-stats;%s,%s,%s,%s,%s,%s,%s,%s\007' "$load" "$memory" "$disk" "${uptime%%.*}" "$cpu_total" "$cpu_idle" "${host:--}" "${ip:--}"
        fi
        printf '\033]777;batat-prompt;1\007'
    }
    if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -a '* ]]; then
        PROMPT_COMMAND+=(__codebase_report_pwd __codebase_report_session)
    else
        PROMPT_COMMAND=("${PROMPT_COMMAND-}" __codebase_report_pwd __codebase_report_session)
    fi
fi"#;

pub const ZSH_HOOK: &str = r#"if ! typeset -f __codebase_report_pwd >/dev/null 2>&1; then
    __codebase_report_pwd() {
        emulate -L zsh
        local LC_ALL=C dir=$PWD escaped='' byte char i
        for ((i = 1; i <= ${#dir}; i++)); do
            char=${dir[i]}
            case $char in
                [a-zA-Z0-9._~/-]) escaped+=$char ;;
                *) printf -v byte '%%%02X' "'$char"; escaped+=$byte ;;
            esac
        done
        printf '\033]7;file://%s\007' "$escaped"
    }
    __codebase_report_stats() {
        emulate -L zsh
        local LC_ALL=C load='-' memory='-' disk='-' uptime='-' rest total=0 available=0 key value
        if (( SECONDS >= ${__batat_stats_due:-0} )); then
            if [[ -z ${__batat_stats_seen:-} ]]; then
                __batat_stats_seen=1
                __batat_stats_due=$((SECONDS + 3))
            else
                __batat_stats_due=$((SECONDS + 15))
            fi
            [[ ! -r /proc/loadavg ]] || read -r load rest </proc/loadavg
            [[ ! -r /proc/uptime ]] || read -r uptime rest </proc/uptime
            if [[ -r /proc/meminfo ]]; then
                while read -r key value rest; do
                    case $key in MemTotal:) total=$value ;; MemAvailable:) available=$value; break ;; esac
                done </proc/meminfo
            fi
            if (( total > 0 && available > 0 && available <= total )); then
                memory=$(((total - available) * 100 / total))
            fi
            local cpu_total='-' cpu_idle='-' user nice system idle iowait irq softirq steal
            if [[ -r /proc/stat ]] && read -r key user nice system idle iowait irq softirq steal rest </proc/stat && [[ $key == cpu ]]; then
                cpu_idle=$((idle + iowait))
                cpu_total=$((user + nice + system + cpu_idle + irq + softirq + steal))
            fi
            local host=${HOST%%.*} ip='-'
            if [[ -n ${SSH_CONNECTION:-} ]]; then
                read -r rest rest ip rest <<<"$SSH_CONNECTION"
            fi
            host=${host//,/}
            ip=${ip//,/}
            printf '\033]777;batat-stats;%s,%s,%s,%s,%s,%s,%s,%s\007' "$load" "$memory" "$disk" "${uptime%%.*}" "$cpu_total" "$cpu_idle" "${host:--}" "${ip:--}"
        fi
    }
    autoload -Uz add-zsh-hook
    add-zsh-hook chpwd __codebase_report_pwd
    add-zsh-hook precmd __codebase_report_pwd
    add-zsh-hook precmd __codebase_report_stats
fi"#;

pub const FISH_HOOK: &str = r#"function __codebase_report_pwd --on-variable PWD
    set -l escaped (string escape --style=url -- $PWD | string replace -a '%2F' '/' | string replace -a '%2f' '/')
    printf '\e]7;file://%s\a' $escaped
end
__codebase_report_pwd"#;

pub fn banner_prefers_plain_shell(banner: Option<&str>) -> bool {
    let Some(banner) = banner else {
        return false;
    };
    let lower = banner.to_ascii_lowercase();
    lower.contains("openssh_for_windows")
        || lower.contains("winssh")
        || lower.contains("rosssh")
        || lower.contains("cisco")
        || lower.contains("huawei")
        || lower.contains("junos")
}

pub fn generate_session_nonce() -> String {
    use rand_core::RngCore;
    use std::fmt::Write;
    let mut bytes = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub fn shell_command() -> String {
    shell_command_with_nonce("")
}

fn flatten_posix_lines(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    for raw in script.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let needs_space_only = out.ends_with('{')
                || out.ends_with(";;")
                || out.ends_with(" then")
                || out == "then"
                || out.ends_with(" do")
                || out == "do"
                || out.ends_with(" else")
                || out == "else"
                || out.ends_with(" in")
                || out == "in";
            if needs_space_only {
                out.push(' ');
            } else {
                out.push_str("; ");
            }
        }
        out.push_str(line);
    }
    out
}

pub fn shell_command_with_nonce(nonce: &str) -> String {
    let valid_nonce = !nonce.is_empty() && nonce.bytes().all(|b| b.is_ascii_alphanumeric());
    let start = BASH_HOOK
        .find("__codebase_report_pwd()")
        .expect("Bash reporter");
    let end = BASH_HOOK
        .find("    if [[ $(declare -p PROMPT_COMMAND")
        .expect("Bash reporter registration");
    let mut bash_body = BASH_HOOK[start..end].trim_end().to_owned();
    let mut zsh_body = ZSH_HOOK.to_owned();
    if valid_nonce {
        bash_body = bash_body
            .replace(
                r"printf '\033]777;batat-history;%s\007'",
                &format!(r"printf '\033]777;batat-history;{nonce};%s\007'"),
            )
            .replace(
                r"printf '\033]777;batat-stats;%s,%s,%s,%s,%s,%s,%s,%s\007'",
                &format!(r"printf '\033]777;batat-stats;{nonce};%s,%s,%s,%s,%s,%s,%s,%s\007'"),
            )
            .replace(
                r"printf '\033]777;batat-prompt;1\007'",
                &format!(r"printf '\033]777;batat-prompt;{nonce};1\007'"),
            );
        zsh_body = zsh_body.replace(
            r"printf '\033]777;batat-stats;%s,%s,%s,%s,%s,%s,%s,%s\007'",
            &format!(r"printf '\033]777;batat-stats;{nonce};%s,%s,%s,%s,%s,%s,%s,%s\007'"),
        );
    }
    let bash_body = flatten_posix_lines(&bash_body);
    let zsh_body = flatten_posix_lines(&zsh_body);
    let fish_init = FISH_HOOK
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    let bash_rc = format!(
        "rm -f -- \"${{BASH_SOURCE[0]}}\" 2>/dev/null; \
         [ -r /etc/profile ] && . /etc/profile; \
         if [ -r ~/.bash_profile ]; then . ~/.bash_profile; \
         elif [ -r ~/.bash_login ]; then . ~/.bash_login; \
         elif [ -r ~/.profile ]; then . ~/.profile; \
         elif [ -r ~/.bashrc ]; then . ~/.bashrc; fi; \
         {bash_body}; \
         if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -a '* ]]; then \
         PROMPT_COMMAND+=(__codebase_report_pwd __codebase_report_session); \
         else \
         PROMPT_COMMAND=\"${{PROMPT_COMMAND:+$PROMPT_COMMAND; }}__codebase_report_pwd; __codebase_report_session\"; \
         fi"
    );
    let zshenv = "_q_t=\"$__QUASAR_TMP_ZDOTDIR\"; [ -r \"${__QUASAR_ORIG_ZDOTDIR:-$HOME}/.zshenv\" ] && . \"${__QUASAR_ORIG_ZDOTDIR:-$HOME}/.zshenv\"; if [ \"${ZDOTDIR:-}\" != \"$_q_t\" ]; then __QUASAR_ORIG_ZDOTDIR=\"${ZDOTDIR:-}\"; ZDOTDIR=\"$_q_t\"; fi; unset _q_t";
    let zprofile = "[ -r \"${__QUASAR_ORIG_ZDOTDIR:-$HOME}/.zprofile\" ] && . \"${__QUASAR_ORIG_ZDOTDIR:-$HOME}/.zprofile\"";
    let zshrc = format!(
        "if [ -n \"${{__QUASAR_ORIG_ZDOTDIR:-}}\" ]; then export ZDOTDIR=\"$__QUASAR_ORIG_ZDOTDIR\"; else unset ZDOTDIR; fi; \
         rm -rf -- \"$__QUASAR_TMP_ZDOTDIR\" 2>/dev/null; \
         unset __QUASAR_ORIG_ZDOTDIR __QUASAR_TMP_ZDOTDIR; \
         [ -r \"${{ZDOTDIR:-$HOME}}/.zshrc\" ] && . \"${{ZDOTDIR:-$HOME}}/.zshrc\"; \
         {zsh_body}"
    );
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\"'\"'"));
    let motd = "if [ ! -e \"$HOME/.hushlogin\" ]; then if [ -r /run/motd.dynamic ]; then cat /run/motd.dynamic; elif [ -r /etc/motd ]; then cat /etc/motd; fi; fi";
    let inner = format!(
        "{motd}; case \"${{SHELL##*/}}\" in \
         bash) _q=$(mktemp \"${{TMPDIR:-/tmp}}/quasar-bash.XXXXXX\" 2>/dev/null); \
         if [ -n \"$_q\" ] && printf '%s\\n' {bash_rc} >\"$_q\" 2>/dev/null; then \
         exec \"$SHELL\" --rcfile \"$_q\" -i; \
         else exec \"$SHELL\" --login -i; fi ;; \
         zsh) _q=$(mktemp -d \"${{TMPDIR:-/tmp}}/quasar-zsh.XXXXXX\" 2>/dev/null); \
         if [ -n \"$_q\" ] && printf '%s\\n' {zshenv} >\"$_q/.zshenv\" 2>/dev/null \
         && printf '%s\\n' {zprofile} >\"$_q/.zprofile\" 2>/dev/null \
         && printf '%s\\n' {zshrc} >\"$_q/.zshrc\" 2>/dev/null; then \
         export __QUASAR_ORIG_ZDOTDIR=\"${{ZDOTDIR:-}}\" __QUASAR_TMP_ZDOTDIR=\"$_q\" ZDOTDIR=\"$_q\"; \
         exec \"$SHELL\" -il; \
         else exec \"$SHELL\" -il; fi ;; \
         fish) exec \"$SHELL\" --login --interactive --init-command {fish_init} ;; \
         csh|tcsh) exec \"$SHELL\" -l ;; \
         *) exec \"${{SHELL:-/bin/sh}}\" -l 2>/dev/null || exec \"${{SHELL:-/bin/sh}}\" ;; \
         esac",
        bash_rc = quote(&bash_rc),
        zshenv = quote(zshenv),
        zprofile = quote(zprofile),
        zshrc = quote(&zshrc),
        fish_init = quote(&fish_init),
    );
    format!("/bin/sh -c {}", quote(&inner))
}

pub struct Directory {
    pub profile: Session,
    parser: vte::Parser<{ MAX_URI + 8 }>,
    state: OscDirectory,
}

impl Directory {
    pub fn new(profile: Session) -> Self {
        let history_key = profile_history_key(&profile);
        let mut history = std::collections::VecDeque::new();
        if let Some(key) = history_key.as_deref() {
            for entry in load_persisted_history(key) {
                history.push_back(entry);
            }
            history.truncate(50);
        }
        Self {
            profile,
            parser: vte::Parser::default(),
            state: OscDirectory {
                history,
                history_limit: 50,
                history_key,
                ..OscDirectory::default()
            },
        }
    }

    pub fn with_nonce(profile: Session, nonce: String) -> Self {
        let mut directory = Self::new(profile);
        directory.set_session_nonce(nonce);
        directory
    }

    pub fn set_session_nonce(&mut self, nonce: String) {
        if !nonce.is_empty() && nonce.bytes().all(|b| b.is_ascii_alphanumeric()) {
            self.state.session_nonce = Some(nonce);
        }
    }

    pub fn session_nonce(&self) -> Option<&str> {
        self.state.session_nonce.as_deref()
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.state, bytes);
    }

    pub fn prompt_revision(&self) -> u64 {
        self.state.prompt_revision
    }

    pub fn history(&self) -> &std::collections::VecDeque<String> {
        &self.state.history
    }

    pub(crate) fn record_local_history(&mut self, command: &str) {
        self.state.store_history(command);
    }

    pub fn set_history_limit(&mut self, limit: usize) {
        let previous_limit = self.state.history_limit;
        self.state.history_limit = limit;
        if limit > previous_limit {
            if let Some(key) = self.state.history_key.as_deref() {
                let mut merged = self.state.history.clone();
                for entry in load_persisted_history(key) {
                    if !merged.contains(&entry) {
                        merged.push_back(entry);
                    }
                }
                self.state.history = merged;
            }
        }
        self.state.history.truncate(limit);
    }

    pub fn clear_history(&mut self) {
        self.state.history.clear();
        if let Some(key) = self.state.history_key.as_deref() {
            save_persisted_history(key, &[]);
        }
    }

    pub fn cpu_samples(&self) -> &std::collections::VecDeque<u8> {
        &self.state.cpu_samples
    }

    pub fn cpu_sample_times(&self) -> &std::collections::VecDeque<i64> {
        &self.state.cpu_sample_times
    }

    pub fn metrics(&self) -> &Metrics {
        &self.state.metrics
    }

    pub fn record_host_metrics(&mut self, metrics: crate::terminal_io::HostMetrics) {
        self.state.record_host_metrics(metrics);
    }

    pub fn path(&self) -> Option<&str> {
        self.state.path.as_deref()
    }
}

#[derive(Default)]
struct OscDirectory {
    path: Option<String>,
    pending: Option<String>,
    history: std::collections::VecDeque<String>,
    history_limit: usize,
    history_key: Option<String>,
    session_nonce: Option<String>,
    history_rate_window: Option<std::time::Instant>,
    history_rate_count: u16,
    prompt_revision: u64,
    metrics: Metrics,
    cpu_previous: Option<(u64, u64)>,
    cpu_samples: std::collections::VecDeque<u8>,
    cpu_sample_times: std::collections::VecDeque<i64>,
}

impl vte::Perform for OscDirectory {
    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.pending = None;
        if let [number, kind, nonce, payload] = params {
            if *number == b"777" && bell_terminated && self.matches_nonce(nonce) {
                self.dispatch_osc777(kind, payload);
            }
            return;
        }
        if let [number, kind, payload] = params {
            if *number == b"777" && bell_terminated && self.session_nonce.is_none() {
                self.dispatch_osc777(kind, payload);
            }
            return;
        }
        let [number, uri] = params else {
            return;
        };
        if *number != b"7" || uri.len() > MAX_URI {
            return;
        }
        if let Some(path) = file_uri_path(uri) {
            if bell_terminated {
                self.path = Some(path);
            } else {
                self.pending = Some(path);
            }
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if let Some(path) = self.pending.take() {
            if intermediates.is_empty() && !ignore && byte == b'\\' {
                self.path = Some(path);
            }
        }
    }

    fn execute(&mut self, _: u8) {
        self.pending = None;
    }
    fn print(&mut self, _: char) {
        self.pending = None;
    }
    fn csi_dispatch(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {
        self.pending = None;
    }
}

impl OscDirectory {
    fn matches_nonce(&self, candidate: &[u8]) -> bool {
        use subtle::ConstantTimeEq;
        let Some(expected) = self.session_nonce.as_deref() else {
            return false;
        };
        let expected = expected.as_bytes();
        expected.len() == candidate.len() && bool::from(expected.ct_eq(candidate))
    }

    fn dispatch_osc777(&mut self, kind: &[u8], payload: &[u8]) {
        match kind {
            b"batat-history" => self.record_history(payload),
            b"batat-stats" => self.record_metrics(payload),
            b"batat-prompt" if payload == b"1" => {
                self.prompt_revision = self.prompt_revision.wrapping_add(1);
            }
            _ => {}
        }
    }

    fn allow_osc_history_event(&mut self) -> bool {
        let now = std::time::Instant::now();
        let reset = self
            .history_rate_window
            .is_none_or(|start| now.saturating_duration_since(start) >= std::time::Duration::from_secs(1));
        if reset {
            self.history_rate_window = Some(now);
            self.history_rate_count = 0;
        }
        if self.history_rate_count >= HISTORY_OSC_RATE_LIMIT_PER_SEC {
            return false;
        }
        self.history_rate_count += 1;
        true
    }

    fn push_cpu_ticks(&mut self, current: Option<(u64, u64)>) {
        const MIN_CPU_TICK_DELTA: u64 = 10;
        if let (Some((total, idle)), Some((old_total, old_idle))) = (current, self.cpu_previous) {
            if let (Some(delta_total), Some(delta_idle)) =
                (total.checked_sub(old_total), idle.checked_sub(old_idle))
            {
                if delta_total < MIN_CPU_TICK_DELTA {
                    return;
                }
                if delta_idle <= delta_total {
                    let sample = (((delta_total - delta_idle) as u128 * 100
                        + delta_total as u128 / 2)
                        / delta_total as u128)
                        .min(100) as u8;
                    self.cpu_samples.push_back(sample);
                    self.cpu_sample_times
                        .push_back(chrono::Utc::now().timestamp());
                    if self.cpu_samples.len() > 60 {
                        self.cpu_samples.pop_front();
                    }
                    if self.cpu_sample_times.len() > 60 {
                        self.cpu_sample_times.pop_front();
                    }
                }
            }
        }
        if current.is_some() {
            self.cpu_previous = current;
        }
    }

    fn record_metrics(&mut self, payload: &[u8]) {
        self.metrics = Metrics::parse(payload);
        let current = self.metrics.cpu_ticks;
        self.push_cpu_ticks(current);
    }

    fn record_host_metrics(&mut self, metrics: crate::terminal_io::HostMetrics) {
        if let Some(load) = metrics.load.filter(|v| v.is_finite() && *v >= 0.0) {
            self.metrics.load = Some(load);
        }
        if let Some(memory) = metrics.memory.filter(|v| *v <= 100) {
            self.metrics.memory = Some(memory);
        }
        if let Some(uptime) = metrics.uptime {
            self.metrics.uptime = Some(uptime);
        }
        if let Some(hostname) = metrics.hostname.as_deref().and_then(sanitize_host_field) {
            self.metrics.hostname = Some(hostname);
        }
        let ticks = metrics.cpu_ticks.filter(|(total, idle)| total >= idle);
        if ticks.is_some() {
            self.metrics.cpu_ticks = ticks;
        }
        self.push_cpu_ticks(ticks);
    }

    fn record_history(&mut self, bytes: &[u8]) {
        if !self.allow_osc_history_event() {
            return;
        }
        if bytes.is_empty() || bytes.len() > 4096 || bytes.len() % 2 != 0 {
            return;
        }
        let decoded = bytes
            .chunks_exact(2)
            .map(|pair| {
                Some(
                    (char::from(pair[0]).to_digit(16)? as u8) << 4
                        | char::from(pair[1]).to_digit(16)? as u8,
                )
            })
            .collect::<Option<Vec<_>>>();
        let Some(command) = decoded.and_then(|bytes| String::from_utf8(bytes).ok()) else {
            return;
        };
        self.store_history(&command);
    }

    fn store_history(&mut self, command: &str) {
        if command.trim().is_empty()
            || command
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            return;
        }
        if crate::ai_security::redact_text(command) != command {
            return;
        }
        if self.history.front().is_some_and(|item| item == command) {
            return;
        }
        if let Some(existing) = self.history.iter().position(|item| item == command) {
            self.history.remove(existing);
        }
        self.history.push_front(command.to_owned());
        self.history.truncate(self.history_limit);
        if let Some(key) = self.history_key.as_deref() {
            save_persisted_history(key, &[command.to_owned()]);
        }
    }
}

const HISTORY_FILE: &str = "ssh-command-history.json";
const HISTORY_MAX_HOSTS: usize = 200;
const HISTORY_MAX_PER_HOST: usize = 500;
const HISTORY_OSC_RATE_LIMIT_PER_SEC: u16 = 64;
const HISTORY_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
type History = std::collections::BTreeMap<String, Vec<String>>;

enum PendingUpdate {
    Merge(Vec<String>),
    Replace(Vec<String>),
}

#[derive(Default)]
struct PendingHistory {
    updates: std::collections::HashMap<String, PendingUpdate>,
    flush_waiters: Vec<std::sync::mpsc::Sender<()>>,
    flush_requested: bool,
    shutdown: bool,
}

struct HistoryBatcher {
    pending: std::sync::Arc<(std::sync::Mutex<PendingHistory>, std::sync::Condvar)>,
}

impl HistoryBatcher {
    fn spawn(
        debounce: std::time::Duration,
        mut persist: impl FnMut(std::collections::HashMap<String, PendingUpdate>) + Send + 'static,
    ) -> Self {
        let pending = std::sync::Arc::new((
            std::sync::Mutex::new(PendingHistory::default()),
            std::sync::Condvar::new(),
        ));
        let worker = std::sync::Arc::clone(&pending);
        std::thread::spawn(move || loop {
            let (batch, waiters, shutdown) = {
                let mut guard = worker
                    .0
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                while guard.updates.is_empty() && !guard.flush_requested && !guard.shutdown {
                    guard = worker
                        .1
                        .wait(guard)
                        .unwrap_or_else(|error| error.into_inner());
                }
                if !guard.flush_requested && !guard.shutdown && !debounce.is_zero() {
                    let (updated, _) = worker
                        .1
                        .wait_timeout_while(guard, debounce, |state| {
                            !state.flush_requested && !state.shutdown
                        })
                        .unwrap_or_else(|error| error.into_inner());
                    guard = updated;
                }
                let batch = std::mem::take(&mut guard.updates);
                let waiters = std::mem::take(&mut guard.flush_waiters);
                let shutdown = guard.shutdown;
                guard.flush_requested = false;
                (batch, waiters, shutdown)
            };
            if !batch.is_empty() {
                persist(batch);
            }
            for done in waiters {
                let _ = done.send(());
            }
            if shutdown {
                break;
            }
        });
        Self { pending }
    }

    fn enqueue(&self, key: &str, items: &[String]) {
        let mut guard = self
            .pending
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if items.is_empty() {
            guard
                .updates
                .insert(key.to_owned(), PendingUpdate::Replace(Vec::new()));
        } else {
            let prepend = |existing: &mut Vec<String>| {
                let mut merged: Vec<String> =
                    items.iter().take(HISTORY_MAX_PER_HOST).cloned().collect();
                for older in existing.iter() {
                    if merged.len() >= HISTORY_MAX_PER_HOST {
                        break;
                    }
                    if !merged.contains(older) {
                        merged.push(older.clone());
                    }
                }
                *existing = merged;
            };
            match guard.updates.get_mut(key) {
                Some(PendingUpdate::Merge(existing)) | Some(PendingUpdate::Replace(existing)) => {
                    prepend(existing);
                }
                None => {
                    guard.updates.insert(
                        key.to_owned(),
                        PendingUpdate::Merge(
                            items.iter().take(HISTORY_MAX_PER_HOST).cloned().collect(),
                        ),
                    );
                }
            }
            while guard.updates.len() > HISTORY_MAX_HOSTS {
                let Some(other) = guard
                    .updates
                    .keys()
                    .find(|candidate| candidate.as_str() != key)
                    .cloned()
                else {
                    break;
                };
                guard.updates.remove(&other);
            }
        }
        self.pending.1.notify_one();
    }

    fn flush(&self, timeout: std::time::Duration) -> bool {
        let (done, receiver) = std::sync::mpsc::channel();
        {
            let mut guard = self
                .pending
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.flush_waiters.push(done);
            guard.flush_requested = true;
            self.pending.1.notify_one();
        }
        receiver.recv_timeout(timeout).is_ok()
    }
}

impl Drop for HistoryBatcher {
    fn drop(&mut self) {
        let mut guard = self
            .pending
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.shutdown = true;
        self.pending.1.notify_one();
    }
}

#[cfg(not(test))]
struct HistoryStore {
    cache: std::sync::Mutex<History>,
    batcher: HistoryBatcher,
}

#[cfg(not(test))]
static HISTORY_STORE: std::sync::OnceLock<HistoryStore> = std::sync::OnceLock::new();

#[cfg(not(test))]
fn history_store() -> &'static HistoryStore {
    HISTORY_STORE.get_or_init(|| {
        let cache = std::sync::Mutex::new(crate::storage::load(HISTORY_FILE).unwrap_or_default());
        let batcher = HistoryBatcher::spawn(HISTORY_DEBOUNCE, write_history_batch);
        HistoryStore { cache, batcher }
    })
}

pub(crate) fn flush_history() {
    #[cfg(not(test))]
    if let Some(store) = HISTORY_STORE.get() {
        let _ = store.batcher.flush(std::time::Duration::from_secs(3));
    }
}

pub(crate) fn format_host_port(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if bare.parse::<std::net::Ipv6Addr>().is_ok() || bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

fn profile_history_key(profile: &Session) -> Option<String> {
    let host = profile.host.trim();
    if host.is_empty() {
        return None;
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let normalized = bare
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|_| bare.to_ascii_lowercase());
    Some(format!(
        "{}@{}",
        profile.user.trim(),
        format_host_port(&normalized, profile.port)
    ))
}

fn load_persisted_history(key: &str) -> Vec<String> {
    #[cfg(not(test))]
    let map = history_store()
        .cache
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    
    map.get(key)
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    !item.trim().is_empty()
                        && item.len() <= 2048
                        && !item
                            .chars()
                            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                })
                .take(HISTORY_MAX_PER_HOST)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn save_persisted_history(key: &str, items: &[String]) {
    #[cfg(not(test))]
    {
        let store = history_store();
        let mut cache = store
            .cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        merge_history(&mut cache, key, items);
        store.batcher.enqueue(key, items);
    }
    
}

#[cfg(not(test))]
fn write_history_batch(batch: std::collections::HashMap<String, PendingUpdate>) {
    for _ in 0..3 {
        let (mut snapshot, result) = crate::storage::JsonSnapshot::load::<History>(HISTORY_FILE);
        let Ok(mut history) = result else { return };
        for (key, update) in &batch {
            match update {
                PendingUpdate::Merge(items) => merge_history(&mut history, key, items),
                PendingUpdate::Replace(items) => {
                    history.remove(key);
                    if !items.is_empty() {
                        merge_history(&mut history, key, items);
                    }
                }
            }
        }
        if snapshot.save(HISTORY_FILE, &history).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}



fn merge_history(map: &mut History, key: &str, items: &[String]) {
    if items.is_empty() {
        map.remove(key);
    } else {
        let mut bounded: Vec<String> = items.iter().take(HISTORY_MAX_PER_HOST).cloned().collect();
        if let Some(existing) = map.get(key) {
            for older in existing {
                if bounded.len() >= HISTORY_MAX_PER_HOST {
                    break;
                }
                if !bounded.contains(older) {
                    bounded.push(older.clone());
                }
            }
        }
        map.insert(key.to_owned(), bounded);
        while map.len() > HISTORY_MAX_HOSTS {
            let Some(other) = map.keys().find(|item| item.as_str() != key).cloned() else {
                break;
            };
            map.remove(&other);
        }
    }
}

#[derive(Default)]
pub struct Metrics {
    pub load: Option<f32>,
    pub memory: Option<u8>,
    pub disk: Option<u8>,
    pub uptime: Option<u64>,
    pub hostname: Option<String>,
    pub ip: Option<String>,
    cpu_ticks: Option<(u64, u64)>,
}

fn sanitize_host_field(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "-" || trimmed.len() > 64 {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

impl Metrics {
    fn parse(payload: &[u8]) -> Self {
        let Ok(text) = std::str::from_utf8(payload) else {
            return Self::default();
        };
        let values: Vec<_> = text.split(',').collect();
        let [load, memory, disk, uptime, extra @ ..] = values.as_slice() else {
            return Self::default();
        };
        let percent = |value: &str| value.parse::<u8>().ok().filter(|number| *number <= 100);
        let (cpu_ticks, hostname, ip) = match extra {
            [total, idle] => (
                total
                    .parse::<u64>()
                    .ok()
                    .zip(idle.parse::<u64>().ok())
                    .filter(|(total, idle)| total >= idle),
                None,
                None,
            ),
            [total, idle, host, ip, ..] => (
                total
                    .parse::<u64>()
                    .ok()
                    .zip(idle.parse::<u64>().ok())
                    .filter(|(total, idle)| total >= idle),
                sanitize_host_field(host),
                sanitize_host_field(ip).filter(|v| v.parse::<std::net::IpAddr>().is_ok()),
            ),
            _ => (None, None, None),
        };
        Self {
            load: load
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite() && *value >= 0.),
            memory: percent(memory),
            disk: percent(disk),
            uptime: uptime.parse().ok(),
            hostname,
            ip,
            cpu_ticks,
        }
    }
}

fn file_uri_path(uri: &[u8]) -> Option<String> {
    let authority_and_path = uri.strip_prefix(b"file://")?;
    let start = authority_and_path.iter().position(|&byte| byte == b'/')?;
    let authority = &authority_and_path[..start];
    if !authority
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || b".-_[]:%".contains(byte))
    {
        return None;
    }
    let mut path = Vec::new();
    let mut bytes = authority_and_path[start..].iter().copied();
    while let Some(byte) = bytes.next() {
        let byte = match byte {
            b'%' => {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                ((high << 4) | low) as u8
            }
            b'#' | b'?' => return None,
            _ => byte,
        };
        path.push(byte);
    }
    let path = String::from_utf8(path).ok()?;
    if path.starts_with("//") || path.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    Some(path)
}


