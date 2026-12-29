use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};
#[cfg(windows)]
#[path = "network_shares_windows.rs"]
mod native;
#[cfg(target_os = "linux")]
#[path = "network_shares_linux.rs"]
mod native;

const FILE: &str = "network-shares.json";
const MAX_ABANDONED_PENDING: usize = 4;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Protocol {
    #[default]
    Smb,
    Nfs,
}
impl Protocol {
    fn label(self) -> &'static str {
        if self == Self::Smb {
            "SMB"
        } else {
            "NFS"
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Security {
    #[default]
    Sys,
    Krb5,
    Krb5i,
    Krb5p,
}
impl Security {
    fn value(self) -> &'static str {
        match self {
            Self::Sys => "sys",
            Self::Krb5 => "krb5",
            Self::Krb5i => "krb5i",
            Self::Krb5p => "krb5p",
        }
    }
}
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub(crate) name: String,
    pub(crate) group: String,
    protocol: Protocol,
    pub(crate) host: String,
    share: String,
    pub(crate) user: String,
    pub(crate) domain: String,
    drive: String,
    pub(crate) anonymous: bool,
    security: Security,
    hard: bool,
    timeout: u16,
    retry: u8,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            protocol: Protocol::Smb,
            host: String::new(),
            share: String::new(),
            user: String::new(),
            domain: String::new(),
            drive: String::new(),
            anonymous: false,
            security: Security::Sys,
            hard: false,
            timeout: 10,
            retry: 1,
        }
    }
}
impl Profile {
    fn normalize(&mut self) {
        self.name = self.name.trim().into();
        self.group = self.group.trim().into();
        self.host = self.host.trim().into();
        self.share = self.share.trim().into();
        self.user = self.user.trim().into();
        self.domain = self.domain.trim().into();
        self.drive = self.drive.trim().into();
        if self.protocol == Protocol::Smb {
            self.apply_pasted_smb_address();
        }
    }
    fn apply_pasted_smb_address(&mut self) -> bool {
        if self.protocol != Protocol::Smb {
            return false;
        }
        if let Some(parsed) = parse_smb_address(&self.host) {
            self.host = parsed.host;
            if self.share.trim().is_empty() {
                if let Some(share) = parsed.share {
                    self.share = share;
                }
            }
            if self.user.trim().is_empty() {
                if let Some(user) = parsed.user {
                    self.user = user;
                }
            }
            if self.domain.trim().is_empty() {
                if let Some(domain) = parsed.domain {
                    self.domain = domain;
                }
            }
            return true;
        }
        if self.host.trim().is_empty() {
            if let Some(parsed) = parse_smb_address(&self.share) {
                self.host = parsed.host;
                self.share = parsed.share.unwrap_or_default();
                if self.user.trim().is_empty() {
                    if let Some(user) = parsed.user {
                        self.user = user;
                    }
                }
                if self.domain.trim().is_empty() {
                    if let Some(domain) = parsed.domain {
                        self.domain = domain;
                    }
                }
                return true;
            }
        }
        false
    }
    fn canonical_host(&self) -> Option<&str> {
        if self.host.is_empty()
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        let inner = if let Some(rest) = self.host.strip_prefix('[') {
            let inner = rest.strip_suffix(']')?;
            inner.parse::<std::net::Ipv6Addr>().ok()?;
            return Some(inner);
        } else if self.host.contains('[') || self.host.contains(']') {
            return None;
        } else {
            self.host.as_str()
        };
        if inner.parse::<std::net::Ipv6Addr>().is_ok() {
            return Some(inner);
        }
        if !inner.starts_with('-')
            && inner != "."
            && inner != ".."
            && !inner.chars().any(|c| "\\/:@<>\"|?*".contains(c))
        {
            Some(inner)
        } else {
            None
        }
    }
    fn validate_fields(&self, require_name: bool) -> Result<()> {
        if require_name {
            ensure!(
                !self.name.trim().is_empty(),
                ShareText("msg.be6e502c9ef15a0d")
            );
        }
        ensure!(
            self.name.len() <= 256
                && self.group.len() <= 256
                && !self
                    .name
                    .chars()
                    .chain(self.group.chars())
                    .any(char::is_control),
            ShareText("msg.be6e502c9ef15a0d")
        );
        ensure!(
            self.host.len() <= 512 && self.canonical_host().is_some(),
            ShareText("msg.552a7333152a4482")
        );
        ensure!(self.share.len() <= 512, ShareText("msg.07122c8f87ec9afd"));
        let share_trimmed = self.share.trim();
        let parts = share_trimmed
            .trim_matches(['/', '\\'])
            .split(['/', '\\'])
            .collect::<Vec<_>>();
        ensure!(
            (self.protocol == Protocol::Nfs && share_trimmed == "/")
                || (!share_trimmed.is_empty()
                    && parts.iter().all(|part| !part.is_empty()
                        && *part != "."
                        && *part != ".."
                        && !part
                            .chars()
                            .any(|c| c.is_control() || ":<>\"|?*".contains(c)))),
            ShareText("msg.07122c8f87ec9afd")
        );
        ensure!(
            self.user.len() <= 256
                && self.domain.len() <= 256
                && !self
                    .user
                    .chars()
                    .chain(self.domain.chars())
                    .any(char::is_control),
            ShareText("msg.3225b341eaa47ea9")
        );
        ensure!(
            self.drive.len() <= 16 && !self.drive.chars().any(char::is_control),
            ShareText("msg.abf05b6b9c8215c0")
        );
        if self.protocol == Protocol::Smb {
            ensure!(
                !share_trimmed.starts_with("\\\\") && !share_trimmed.starts_with("//"),
                ShareText("msg.36a9a62a963c7d7b")
            );
            ensure!(
                self.anonymous || self.domain.trim().is_empty() || !self.user.trim().is_empty(),
                ShareText("msg.5c0fa91a0cd03e2d")
            );
        }
        if self.protocol == Protocol::Nfs {
            ensure!(
                share_trimmed.starts_with('/') && !share_trimmed.contains('\\'),
                ShareText("msg.3c7e36780ddf363a")
            );
            ensure!(
                (1..=60).contains(&self.timeout) && (1..=10).contains(&self.retry),
                ShareText("msg.e204d84eebe8b87e")
            );
            ensure!(
                !self.anonymous || self.security == Security::Sys,
                ShareText("msg.12fc496872e1c3d6")
            );
            if !self.drive.trim().is_empty() {
                ensure!(
                    parse_drive(self.drive.trim()).is_some(),
                    ShareText("msg.abf05b6b9c8215c0")
                );
            }
        }
        Ok(())
    }
    pub(crate) fn validate(&self) -> Result<()> {
        self.validate_fields(true)
    }
    pub(super) fn validate_for_connect(&self) -> Result<()> {
        self.validate_fields(false)
    }
    fn account(&self) -> String {
        let user = self.user.trim();
        let domain = self.domain.trim();
        if user.is_empty() || domain.is_empty() || user.contains(['\\', '@']) {
            user.to_owned()
        } else {
            format!("{domain}\\{user}")
        }
    }
    fn legacy_account(&self) -> String {
        if self.user.is_empty() || self.domain.is_empty() || self.user.contains(['\\', '@']) {
            self.user.clone()
        } else {
            format!("{}\\{}", self.domain, self.user)
        }
    }
    fn smb_host(&self) -> String {
        let host = self
            .canonical_host()
            .unwrap_or_else(|| self.host.trim().trim_matches(['[', ']']));
        if host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("{}.ipv6-literal.net", host.replace(':', "-"))
        } else {
            host.to_owned()
        }
    }
    fn nfs_target(&self) -> String {
        let host = self
            .canonical_host()
            .unwrap_or_else(|| self.host.trim().trim_matches(['[', ']']));
        let nfs_host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        format!("{nfs_host}:{}", self.share.trim())
    }
    fn unc(&self) -> String {
        format!(
            r"\\{}\{}",
            self.smb_host(),
            self.share.trim().trim_matches(['/', '\\']).replace('/', "\\")
        )
    }
    fn smb_root(&self) -> String {
        let (root_share, _) = split_smb_share(&self.share);
        format!(r"\\{}\{}", self.smb_host(), root_share)
    }
    fn mount_args(&self, drive: char) -> Result<Vec<String>> {
        self.validate_for_connect()?;
        ensure!(
            self.protocol == Protocol::Nfs,
            ShareText("msg.974d4465ebf6425e")
        );
        ensure!(
            ('D'..='Z').contains(&drive),
            ShareText("msg.e7d22f4f603a2be9")
        );
        let mut args = vec![
            "-o".into(),
            format!("mtype={}", if self.hard { "hard" } else { "soft" }),
            "-o".into(),
            format!("timeout={}", self.timeout),
            "-o".into(),
            format!("retry={}", self.retry),
            "-o".into(),
            format!("sec={}", self.security.value()),
        ];
        if self.anonymous {
            args.extend(["-o".into(), "anon".into()]);
        }
        args.extend([self.nfs_target(), format!("{drive}:")]);
        Ok(args)
    }
}

struct ParsedSmbAddress {
    host: String,
    share: Option<String>,
    user: Option<String>,
    domain: Option<String>,
}

fn percent_decode_uri_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_smb_host_port(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_open) = trimmed.strip_prefix('[') {
        let (ipv6, tail) = after_open.split_once(']')?;
        ipv6.parse::<std::net::Ipv6Addr>().ok()?;
        if !tail.is_empty() {
            let port_str = tail.strip_prefix(':')?;
            port_str.parse::<u16>().ok()?;
        }
        return Some(ipv6.to_owned());
    }
    if trimmed.parse::<std::net::Ipv6Addr>().is_ok() {
        return Some(trimmed.to_owned());
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if !host.is_empty() && !host.contains(':') && port_str.parse::<u16>().is_ok() {
            return Some(host.to_owned());
        }
    }
    Some(trimmed.to_owned())
}

fn parse_smb_address(raw: &str) -> Option<ParsedSmbAddress> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if trimmed
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("smb://"))
    {
        let rest = &trimmed[6..];
        let (authority, path_raw) = match rest.find(['/', '\\']) {
            Some(pos) => (&rest[..pos], Some(&rest[pos + 1..])),
            None => (rest, None),
        };
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((info, host)) => (Some(info), host),
            None => (None, authority),
        };
        let host = strip_smb_host_port(hostport)?;
        let (domain, user) = match userinfo {
            Some(info) if !info.is_empty() => {
                let info_no_pass = info.split_once(':').map_or(info, |(u, _)| u);
                if let Some((dom, usr)) = info_no_pass.split_once(';') {
                    (
                        (!dom.is_empty()).then(|| percent_decode_uri_component(dom)),
                        (!usr.is_empty()).then(|| percent_decode_uri_component(usr)),
                    )
                } else if let Some((dom, usr)) = info_no_pass.split_once('\\') {
                    (
                        (!dom.is_empty()).then(|| percent_decode_uri_component(dom)),
                        (!usr.is_empty()).then(|| percent_decode_uri_component(usr)),
                    )
                } else {
                    (None, Some(percent_decode_uri_component(info_no_pass)))
                }
            }
            _ => (None, None),
        };
        let share = path_raw.and_then(|p| {
            let decoded: Vec<String> = p
                .trim_matches(['/', '\\'])
                .split(['/', '\\'])
                .filter(|seg| !seg.is_empty())
                .map(percent_decode_uri_component)
                .collect();
            (!decoded.is_empty()).then(|| decoded.join("/"))
        });
        return Some(ParsedSmbAddress {
            host,
            share,
            user,
            domain,
        });
    }
    let unc_rest = trimmed
        .strip_prefix("\\\\")
        .or_else(|| trimmed.strip_prefix("//"))?;
    let (host_raw, path_raw) = match unc_rest.find(['\\', '/']) {
        Some(pos) => (&unc_rest[..pos], Some(&unc_rest[pos + 1..])),
        None => (unc_rest, None),
    };
    let host = strip_smb_host_port(host_raw)?;
    let share = path_raw.and_then(|p| {
        let joined = p
            .trim_matches(['/', '\\'])
            .split(['/', '\\'])
            .filter(|seg| !seg.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        (!joined.is_empty()).then_some(joined)
    });
    Some(ParsedSmbAddress {
        host,
        share,
        user: None,
        domain: None,
    })
}

pub(super) fn split_smb_share(share: &str) -> (String, Option<PathBuf>) {
    let mut parts = share
        .trim()
        .trim_matches(['/', '\\'])
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty());
    let root = parts.next().unwrap_or("").to_owned();
    let mut sub = PathBuf::new();
    for segment in parts {
        sub.push(segment);
    }
    let subdir = (!sub.as_os_str().is_empty()).then_some(sub);
    (root, subdir)
}

pub(super) fn tcp_preflight(
    host: &str,
    port: u16,
    budget: Duration,
    cancel: &AtomicBool,
    timeout_key: &'static str,
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        ShareText("msg.efdfb28539c04e04")
    );
    let target_host = host.trim().trim_matches(['[', ']']).to_owned();
    let worker_cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel_ref = worker_cancel.clone();
    let (tx, rx) = mpsc::channel::<Result<()>>();
    std::thread::Builder::new()
        .name("network-share-preflight".into())
        .spawn(move || {
            let addrs: Vec<SocketAddr> = if let Ok(ip) = target_host.parse::<IpAddr>() {
                vec![SocketAddr::new(ip, port)]
            } else {
                match (target_host.as_str(), port).to_socket_addrs() {
                    Ok(iter) => iter.take(4).collect(),
                    Err(err) => {
                        let _ = tx.send(Err(err.into()));
                        return;
                    }
                }
            };
            if addrs.is_empty() {
                let _ = tx.send(Err(anyhow::anyhow!(ShareText("msg.552a7333152a4482"))));
                return;
            }
            let started = Instant::now();
            let mut last_err: Option<std::io::Error> = None;
            for addr in addrs {
                if worker_cancel_ref.load(Ordering::Acquire) {
                    return;
                }
                let remaining = budget.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    break;
                }
                let step = remaining.min(Duration::from_secs(2));
                match TcpStream::connect_timeout(&addr, step) {
                    Ok(stream) => {
                        drop(stream);
                        let _ = tx.send(Ok(()));
                        return;
                    }
                    Err(err) => last_err = Some(err),
                }
            }
            let _ = tx.send(match last_err {
                Some(err) if err.kind() != std::io::ErrorKind::TimedOut => Err(err.into()),
                _ => Err(anyhow::anyhow!(ShareText(timeout_key))),
            });
        })?;
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) {
            worker_cancel.store(true, Ordering::Release);
            bail!(ShareText("msg.efdfb28539c04e04"));
        }
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(res) => return res,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if started.elapsed() >= budget {
                    worker_cancel.store(true, Ordering::Release);
                    bail!(ShareText(timeout_key));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!(ShareText(timeout_key));
            }
        }
    }
}
fn parse_drive(value: &str) -> Option<char> {
    let value = value.strip_suffix(':').unwrap_or(value);
    let [letter] = value.as_bytes() else {
        return None;
    };
    let letter = letter.to_ascii_uppercase() as char;
    ('D'..='Z').contains(&letter).then_some(letter)
}
fn choose_drive(value: &str, used: u32) -> Result<char> {
    if !value.is_empty() {
        let letter = parse_drive(value).context(ShareText("msg.de2343ab2a5c57fa"))?;
        ensure!(
            used & (1 << (letter as u8 - b'A')) == 0,
            ShareText("msg.e878a51d5121d531")
        );
        return Ok(letter);
    }
    ('D'..='Z')
        .rev()
        .find(|letter| used & (1 << (*letter as u8 - b'A')) == 0)
        .context(ShareText("msg.897151defd1dee6b"))
}
fn nfs_tools() -> Option<(PathBuf, PathBuf)> {
    static CACHED: std::sync::OnceLock<Option<(PathBuf, PathBuf)>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            #[cfg(windows)]
            {
                let mut buffer = vec![0u16; 32768];
                // SAFETY: buffer is a valid writable UTF-16 slice with length buffer.len().
                let length = unsafe {
                    windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                        buffer.as_mut_ptr(),
                        buffer.len() as u32,
                    )
                } as usize;
                if length == 0 || length >= buffer.len() {
                    return None;
                }
                let root = PathBuf::from(String::from_utf16_lossy(&buffer[..length]));
                let mount = root.join("mount.exe");
                let umount = root.join("umount.exe");
                (mount.is_file() && umount.is_file()).then_some((mount, umount))
            }
            #[cfg(target_os = "linux")]
            {
                let mount = ["/usr/bin/mount", "/bin/mount"]
                    .into_iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file());
                let umount = ["/usr/bin/umount", "/bin/umount"]
                    .into_iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file());
                mount.zip(umount)
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                None
            }
        })
        .clone()
}

pub fn release_all_leases_with_timeout(timeout: std::time::Duration) {
    #[cfg(any(windows, target_os = "linux"))]
    native::release_all_leases_with_timeout(timeout);
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = timeout;
}
fn nfs_button(ui: &mut egui::Ui, available: bool) -> egui::Response {
    #[cfg(windows)]
    let disabled_hover = crate::i18n::text("msg.3fb683f36513dd99");
    #[cfg(not(windows))]
    let disabled_hover = crate::i18n::text("msg.4622763183c09b76");
    crate::ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.faac003e19c039cd"), available)
        .on_disabled_hover_text(disabled_hover)
}
struct Connected {
    profile: Profile,
    path: PathBuf,
    #[cfg(any(windows, target_os = "linux"))]
    _lease: native::Lease,
}
enum ConnectOutcome {
    New(Connected),
    Reused(PathBuf),
}
struct ConnectWorkerResult {
    result: Result<ConnectOutcome>,
    existing_dead: bool,
    attempted: Profile,
}
struct PendingConnect {
    receiver: mpsc::Receiver<ConnectWorkerResult>,
    cancel: Arc<AtomicBool>,
    #[allow(dead_code)]
    profile: Profile,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct TestTarget {
    protocol: Protocol,
    host: String,
    port: u16,
    share: String,
}

impl TestTarget {
    fn from_profile(profile: &Profile) -> Self {
        let mut normalized = profile.clone();
        normalized.normalize();
        let host = normalized
            .canonical_host()
            .unwrap_or(normalized.host.trim())
            .trim()
            .to_ascii_lowercase();
        let port = if normalized.protocol == Protocol::Smb {
            445
        } else {
            2049
        };
        let share = if normalized.protocol == Protocol::Smb {
            normalized
                .share
                .trim_matches(['/', '\\'])
                .replace('\\', "/")
                .to_ascii_lowercase()
        } else {
            normalized.share.trim().to_owned()
        };
        Self {
            protocol: normalized.protocol,
            host,
            port,
            share,
        }
    }
}

fn format_host_port(host: &str, port: u16) -> String {
    let trimmed = host.trim().trim_matches(['[', ']']);
    if trimmed.contains(':') {
        format!("[{trimmed}]:{port}")
    } else {
        format!("{trimmed}:{port}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ShareStatus {
    Phrase(&'static str),
    TestingPort { address: String, revision: u64 },
    PortReachable { address: String, revision: u64 },
}

impl ShareStatus {
    fn is_test_status(&self) -> bool {
        matches!(self, Self::TestingPort { .. } | Self::PortReachable { .. })
    }

    fn display(&self) -> String {
        match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::TestingPort { address, .. } => {
                crate::tr_format!("msg.b3023b049be7b658", address = address)
            }
            Self::PortReachable { address, .. } => {
                crate::tr_format!("msg.bb2bfc5d2f674f8e", address = address)
            }
        }
    }
}

struct PendingTest {
    receiver: mpsc::Receiver<Result<()>>,
    cancel: Arc<AtomicBool>,
    revision: u64,
    target: TestTarget,
    address: String,
}
enum Ready {
    New(Connected),
    Existing(PathBuf),
}
impl Ready {
    fn path(&self) -> &Path {
        match self {
            Self::New(connection) => &connection.path,
            Self::Existing(path) => path,
        }
    }
}
#[derive(Debug)]
struct ShareText(&'static str);
impl std::fmt::Display for ShareText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for ShareText {}
enum ShareError {
    Empty,
    Local(anyhow::Error),
    Detailed(anyhow::Error),
    PortUnreachable {
        address: String,
        error: anyhow::Error,
    },
    External(String),
}
fn validate_smb_password(password: &str) -> Result<()> {
    ensure!(
        !password.chars().any(char::is_control),
        ShareText("msg.a93a27d70c8baccd")
    );
    Ok(())
}

impl ShareError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    fn is_network(&self) -> bool {
        matches!(
            self,
            Self::Detailed(_) | Self::PortUnreachable { .. } | Self::External(_)
        )
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Local(error) | Self::Detailed(error) => format!("{error:#}"),
            Self::PortUnreachable { address, error } => {
                let prefix = crate::tr_format!("msg.1bdb94f4c5e33a9d", address = address);
                format!("{prefix} ({error:#})")
            }
            Self::External(error) => error.clone(),
        }
    }
}
struct PendingKeyMigration {
    old_key: String,
    old_legacy_key: String,
    new_key: String,
    label: String,
    clone_source: bool,
    legacy_clone_source: bool,
}
struct LoggedShareError {
    protocol: Protocol,
    profile: String,
    endpoint: String,
    details: String,
}
pub(crate) struct Manager {
    credentials: crate::saved_connections::PasswordState,
    pub visible: bool,
    pub(crate) profiles: Vec<Profile>,
    snapshot: crate::storage::JsonSnapshot,
    load_error: Option<String>,
    pending_peer_reload: bool,
    draft: Profile,
    draft_revision: u64,
    last_observed_target: TestTarget,
    editing: Option<crate::saved_connections::Entry>,
    editing_original: Option<Profile>,
    password: Zeroizing<String>,
    pending: Option<PendingConnect>,
    abandoned_pending: Vec<mpsc::Receiver<ConnectWorkerResult>>,
    test_pending: Option<PendingTest>,
    ready: Option<Ready>,
    ready_profile: Option<Profile>,
    last_opened_profile: Option<Profile>,
    open_requested: bool,
    connections: Vec<Connected>,
    error: ShareError,
    error_from_test: bool,
    status: Option<ShareStatus>,
    nfs_available: bool,
    pending_key_migration: Option<PendingKeyMigration>,
    pending_legacy_migration: Option<PendingKeyMigration>,
    pending_logged_errors: VecDeque<LoggedShareError>,
    pending_lifecycle_logs: VecDeque<LoggedShareError>,
}
impl Manager {
    pub(crate) fn has_active_connection(&self) -> bool {
        !self.connections.is_empty() || self.pending.is_some() || self.ready.is_some()
    }

    #[allow(dead_code)]
    pub(crate) fn active_connection_count(&self) -> usize {
        self.connections.len()
    }

    #[allow(dead_code)]
    pub(crate) fn startup_load_error(&self) -> Option<String> {
        self.load_error.clone()
    }

    const WINDOW_ID: &'static str = "network-share-profile";

    fn same_connection_profile(left: &Profile, right: &Profile) -> bool {
        let mut a = left.clone();
        let mut b = right.clone();
        a.normalize();
        b.normalize();
        if a.protocol != b.protocol || a.anonymous != b.anonymous {
            return false;
        }
        let host_a = a
            .canonical_host()
            .unwrap_or(a.host.as_str())
            .to_ascii_lowercase();
        let host_b = b
            .canonical_host()
            .unwrap_or(b.host.as_str())
            .to_ascii_lowercase();
        if host_a != host_b {
            return false;
        }
        if a.protocol == Protocol::Smb {
            let share_a = a
                .share
                .trim_matches(['/', '\\'])
                .replace('\\', "/")
                .to_ascii_lowercase();
            let share_b = b
                .share
                .trim_matches(['/', '\\'])
                .replace('\\', "/")
                .to_ascii_lowercase();
            share_a == share_b && a.account() == b.account()
        } else {
            a.share == b.share
        }
    }

    pub(crate) fn is_profile_connected(&self, profile: &Profile) -> bool {
        self.connections
            .iter()
            .any(|c| Self::same_connection_profile(&c.profile, profile))
    }

    #[allow(dead_code)]
    pub(crate) fn is_saved_connected(&self, index: usize) -> bool {
        self.profiles
            .get(index)
            .is_some_and(|profile| self.is_profile_connected(profile))
    }

    pub(crate) fn disconnect_profile(&mut self, profile: &Profile) -> bool {
        let mut disconnected = false;
        let mut remaining = Vec::with_capacity(self.connections.len());
        for mut conn in self.connections.drain(..) {
            if Self::same_connection_profile(&conn.profile, profile) {
                #[cfg(any(windows, target_os = "linux"))]
                conn._lease.set_interactive_release(true);
                drop(conn);
                disconnected = true;
            } else {
                remaining.push(conn);
            }
        }
        self.connections = remaining;
        if self
            .ready_profile
            .as_ref()
            .is_some_and(|p| Self::same_connection_profile(p, profile))
        {
            if let Some(Ready::New(mut conn)) = self.ready.take() {
                #[cfg(any(windows, target_os = "linux"))]
                conn._lease.set_interactive_release(true);
                drop(conn);
            } else {
                self.ready = None;
            }
            self.ready_profile = None;
            self.open_requested = false;
            disconnected = true;
        }
        if disconnected {
            self.error.clear();
            self.error_from_test = false;
            self.status = None;
        }
        disconnected
    }

    #[allow(dead_code)]
    pub(crate) fn disconnect_saved(&mut self, index: usize) -> bool {
        let Some(profile) = self.profiles.get(index).cloned() else {
            return false;
        };
        self.disconnect_profile(&profile)
    }

    #[allow(dead_code)]
    pub(crate) fn disconnect_all(&mut self) -> usize {
        let mut count = 0usize;
        for mut conn in self.connections.drain(..) {
            #[cfg(any(windows, target_os = "linux"))]
            conn._lease.set_interactive_release(true);
            drop(conn);
            count += 1;
        }
        if let Some(Ready::New(mut conn)) = self.ready.take() {
            #[cfg(any(windows, target_os = "linux"))]
            conn._lease.set_interactive_release(true);
            drop(conn);
            count += 1;
        } else {
            self.ready = None;
        }
        self.ready_profile = None;
        self.open_requested = false;
        if count > 0 {
            self.error.clear();
            self.error_from_test = false;
            self.status = None;
        }
        count
    }

    fn rebind_editing_after_reload(&mut self) {
        let Some(orig) = &self.editing_original else {
            self.editing = None;
            return;
        };
        if let Some(index) = self.profiles.iter().position(|p| p == orig).or_else(|| {
            self.profiles.iter().position(|p| {
                p.protocol == orig.protocol
                    && p.group.trim() == orig.group.trim()
                    && p.name.trim() == orig.name.trim()
            })
        }) {
            self.editing_original = Some(self.profiles[index].clone());
            self.editing = Some(self.entry(index));
        } else {
            self.editing = None;
            self.editing_original = None;
        }
    }

    fn sync_profiles_from_disk(&mut self) -> bool {
        let (snapshot, loaded) = crate::storage::JsonSnapshot::load::<Vec<Profile>>(FILE);
        match loaded {
            Ok(profiles) => {
                self.snapshot = snapshot;
                self.profiles = profiles;
                self.load_error = None;
                self.rebind_editing_after_reload();
                true
            }
            Err(error) => {
                self.snapshot = snapshot;
                self.load_error = Some(crate::tr_format!("msg.8dd6e13256606bb2", error = error));
                false
            }
        }
    }

    fn reset_snapshot_with_backup(&mut self) {
        let empty: Vec<Profile> = Vec::new();
        match self.snapshot.replace_with_backup(FILE, &empty) {
            Ok(_) => {
                self.profiles.clear();
                self.editing = None;
                self.editing_original = None;
                self.load_error = None;
            }
            Err(error) => {
                self.load_error = Some(crate::tr_format!("msg.8dd6e13256606bb2", error = error));
            }
        }
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible {
            if !self.sync_profiles_from_disk() {
                self.pending_peer_reload = true;
            }
            return;
        }
        self.pending_peer_reload = false;
        let _ = self.sync_profiles_from_disk();
    }

    #[allow(dead_code)]
    pub(crate) fn append_transferred_profiles(&mut self, imported: Vec<Profile>) {
        if imported.is_empty() {
            return;
        }
        self.profiles.extend(imported);
        let (snapshot, loaded) = crate::storage::JsonSnapshot::load::<Vec<Profile>>(FILE);
        if let Ok(disk_profiles) = loaded {
            self.snapshot = snapshot;
            if !disk_profiles.is_empty() {
                self.profiles = disk_profiles;
            }
            self.rebind_editing_after_reload();
        }
        self.load_error = None;
    }

    pub(crate) fn focus_form(ctx: &egui::Context) {
        crate::ui_dialogs::focus_existing_dialog(ctx, egui::Id::unique(Self::WINDOW_ID));
    }

    pub(crate) fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol as Log;
        while let Some(item) = self.pending_lifecycle_logs.pop_front() {
            let protocol = if item.protocol == Protocol::Nfs {
                Log::Nfs
            } else {
                Log::Smb
            };
            journal.record_raw(protocol, &item.profile, &item.endpoint, &item.details);
        }
        while let Some(item) = self.pending_logged_errors.pop_front() {
            let protocol = if item.protocol == Protocol::Nfs {
                Log::Nfs
            } else {
                Log::Smb
            };
            journal.record(protocol, &item.profile, &item.endpoint, &item.details);
        }
    }

    fn record_lifecycle(&mut self, profile: &Profile, details: String) {
        if details.trim().is_empty() || profile.host.trim().is_empty() {
            return;
        }
        let name = if profile.name.trim().is_empty() {
            profile.host.trim().to_owned()
        } else {
            profile.name.trim().to_owned()
        };
        let endpoint = format!("{}/{}", profile.host.trim(), profile.share.trim());
        self.pending_lifecycle_logs.push_back(LoggedShareError {
            protocol: profile.protocol,
            profile: name,
            endpoint,
            details,
        });
        while self.pending_lifecycle_logs.len() > 64 {
            self.pending_lifecycle_logs.pop_front();
        }
    }

    fn record_network_error(&mut self, profile: &Profile, details: String) {
        if details.trim().is_empty() || profile.host.trim().is_empty() {
            return;
        }
        let name = if profile.name.trim().is_empty() {
            profile.host.trim().to_owned()
        } else {
            profile.name.trim().to_owned()
        };
        let endpoint = format!("{}/{}", profile.host.trim(), profile.share.trim());
        self.pending_logged_errors.push_back(LoggedShareError {
            protocol: profile.protocol,
            profile: name,
            endpoint,
            details,
        });
    }

    pub fn new() -> Self {
        let (snapshot, loaded) = crate::storage::JsonSnapshot::load::<Vec<Profile>>(FILE);
        let (profiles, load_error) = match loaded {
            Ok(profiles) => (profiles, None),
            Err(error) => (
                Vec::new(),
                Some(crate::tr_format!("msg.8dd6e13256606bb2", error = error)),
            ),
        };
        let draft = Profile::default();
        let last_observed_target = TestTarget::from_profile(&draft);
        Self {
            credentials: Default::default(),
            visible: false,
            profiles,
            snapshot,
            load_error,
            pending_peer_reload: false,
            draft,
            draft_revision: 0,
            last_observed_target,
            editing: None,
            editing_original: None,
            password: Zeroizing::new(String::new()),
            pending: None,
            abandoned_pending: Vec::new(),
            test_pending: None,
            ready: None,
            ready_profile: None,
            last_opened_profile: None,
            open_requested: false,
            connections: Vec::new(),
            error: ShareError::Empty,
            error_from_test: false,
            status: None,
            nfs_available: nfs_tools().is_some(),
            pending_key_migration: None,
            pending_legacy_migration: None,
            pending_logged_errors: VecDeque::new(),
            pending_lifecycle_logs: VecDeque::new(),
        }
    }

    pub(crate) fn profile_credential_key(profile: &Profile) -> String {
        let host = profile
            .canonical_host()
            .unwrap_or_else(|| profile.host.trim().trim_matches(['[', ']']))
            .to_ascii_lowercase();
        let share = profile
            .share
            .trim()
            .trim_matches(['/', '\\'])
            .replace('\\', "/");
        crate::saved_connections::credential_key("smb", (host, profile.account(), share))
    }

    pub(crate) fn legacy_profile_credential_key(profile: &Profile) -> String {
        crate::saved_connections::credential_key(
            "smb",
            (
                profile.host.trim(),
                profile.legacy_account(),
                profile.share.trim(),
            ),
        )
    }

    fn credential_key(&self) -> String {
        Self::profile_credential_key(&self.draft)
    }

    fn legacy_credential_key(&self) -> String {
        Self::legacy_profile_credential_key(&self.draft)
    }

    fn draft_uses_vault(&self) -> bool {
        self.draft.protocol == Protocol::Smb
            && !self.draft.anonymous
            && (!self.draft.user.trim().is_empty() || !self.password.is_empty())
    }

    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.credentials.connect
    }

    fn protocol_allowed_by_policy(protocol: Protocol) -> bool {
        let policy = crate::enterprise_policy::current();
        match protocol {
            Protocol::Smb => policy.allow_smb,
            Protocol::Nfs => policy.allow_nfs,
        }
    }

    pub(crate) fn connect_saved(&mut self) {
        if !Self::protocol_allowed_by_policy(self.draft.protocol) {
            self.credentials.connect = false;
            self.error = ShareError::Local(ShareText("msg.596ebff47c93b467").into());
            self.error_from_test = false;
            return;
        }
        self.credentials.arm_connect();
    }

    fn build_key_migration(
        &self,
        old: &Profile,
        exclude_index: Option<usize>,
    ) -> Option<PendingKeyMigration> {
        if old.protocol != Protocol::Smb || self.draft.protocol != Protocol::Smb || self.draft.anonymous {
            return None;
        }
        let old_key = Self::profile_credential_key(old);
        let old_legacy_key = Self::legacy_profile_credential_key(old);
        let new_key = self.credential_key();
        if old_key == new_key && old_legacy_key == new_key {
            return None;
        }
        let clone_source = self.profiles.iter().enumerate().any(|(i, p)| {
            Some(i) != exclude_index
                && p.protocol == Protocol::Smb
                && Self::profile_credential_key(p) == old_key
        });
        let legacy_clone_source = self.profiles.iter().enumerate().any(|(i, p)| {
            Some(i) != exclude_index
                && p.protocol == Protocol::Smb
                && Self::legacy_profile_credential_key(p) == old_legacy_key
        });
        Some(PendingKeyMigration {
            old_key,
            old_legacy_key,
            new_key,
            label: format!("SMB · {} · {}", self.draft.name.trim(), self.draft.host.trim()),
            clone_source,
            legacy_clone_source,
        })
    }

    fn flush_key_migrations(&mut self, vault: &mut crate::vault::Manager) {
        if let Some(migration) = self.pending_key_migration.take() {
            if vault.is_unlocked() {
                if migration.old_key != migration.new_key && vault.has_key(&migration.old_key) {
                    vault.offer_key_migration(
                        migration.old_key,
                        migration.new_key,
                        migration.label,
                        migration.clone_source,
                    );
                } else if migration.old_legacy_key != migration.new_key
                    && vault.has_key(&migration.old_legacy_key)
                {
                    vault.offer_key_migration(
                        migration.old_legacy_key,
                        migration.new_key,
                        migration.label,
                        migration.legacy_clone_source,
                    );
                }
            } else if vault.may_have_vault() {
                if migration.old_key != migration.new_key {
                    vault.offer_key_migration(
                        migration.old_key.clone(),
                        migration.new_key.clone(),
                        migration.label.clone(),
                        migration.clone_source,
                    );
                }
                if migration.old_legacy_key != migration.old_key
                    && migration.old_legacy_key != migration.new_key
                {
                    self.pending_legacy_migration = Some(migration);
                }
            }
        }
        if vault.is_unlocked() && !vault.is_busy() && !vault.has_pending_writes() {
            if let Some(migration) = self.pending_legacy_migration.take() {
                if !vault.has_key(&migration.new_key)
                    && !vault.has_key(&migration.old_key)
                    && vault.has_key(&migration.old_legacy_key)
                {
                    vault.offer_key_migration(
                        migration.old_legacy_key,
                        migration.new_key,
                        migration.label,
                        migration.legacy_clone_source,
                    );
                }
            }
        }
    }

    pub(crate) fn process_vault(&mut self, vault: &mut crate::vault::Manager) {
        self.flush_key_migrations(vault);
        if !self.draft_uses_vault() {
            let connect = std::mem::take(&mut self.credentials.connect);
            self.credentials = Default::default();
            if connect {
                let mut check = self.draft.clone();
                check.normalize();
                if let Err(e) = check.validate_for_connect() {
                    self.error = ShareError::Local(e);
                    self.error_from_test = false;
                    return;
                }
                if let Err(error) = self.connect() {
                    self.error = ShareError::Local(error);
                    self.error_from_test = false;
                }
            }
            return;
        }
        if self.credentials.connect {
            let mut check = self.draft.clone();
            check.normalize();
            if let Err(e) = check.validate_for_connect() {
                self.error = ShareError::Local(e);
                self.error_from_test = false;
                self.credentials.connect = false;
                return;
            }
        }
        let new_key = self.credential_key();
        let legacy_key = self.legacy_credential_key();
        let editing_old_keys = self
            .editing_original
            .as_ref()
            .filter(|orig| orig.protocol == Protocol::Smb && !orig.anonymous)
            .map(|orig| {
                (
                    Self::profile_credential_key(orig),
                    Self::legacy_profile_credential_key(orig),
                )
            });
        let fallback_key = if vault.is_unlocked() {
            if legacy_key != new_key && vault.has_key(&legacy_key) {
                Some(legacy_key.clone())
            } else if let Some((ref old_k, ref old_legacy)) = editing_old_keys {
                if old_k != &new_key && vault.has_key(old_k) {
                    Some(old_k.clone())
                } else if old_legacy != &new_key && vault.has_key(old_legacy) {
                    Some(old_legacy.clone())
                } else {
                    None
                }
            } else {
                None
            }
        } else if legacy_key != new_key {
            Some(legacy_key.clone())
        } else {
            editing_old_keys
                .as_ref()
                .and_then(|(old_k, _)| (old_k != &new_key).then(|| old_k.clone()))
        };
        let label = format!(
            "SMB · {} · {}",
            self.draft.name.trim(),
            self.draft.host.trim()
        );
        let save_clicked = self.credentials.save;
        let ready_to_open = self.credentials.prepare_without_store_with_fallback(
            vault,
            self.visible,
            new_key.clone(),
            fallback_key.as_deref(),
            &mut self.password,
        );
        if self.visible && (save_clicked || ready_to_open) {
            if let Some(orig) = self.editing_original.clone() {
                let exclude = self.editing.as_ref().map(|e| e.index);
                if self.pending_key_migration.is_none() {
                    self.pending_key_migration = self.build_key_migration(&orig, exclude);
                }
            }
            self.flush_key_migrations(vault);
            if !self.password.is_empty() {
                vault.store_other_password(
                    new_key,
                    label,
                    Zeroizing::new((*self.password).clone()),
                );
            }
        }
        if ready_to_open {
            if let Err(error) = self.connect() {
                self.error = ShareError::Local(error);
                self.error_from_test = false;
            }
        }
    }

    pub(crate) fn fill_saved(&mut self, key: &str, credentials: &crate::vault::Credentials) {
        if !self.visible {
            return;
        }
        let matches_draft =
            self.credential_key() == key || self.legacy_credential_key() == key;
        let matches_editing_old = self.editing_original.as_ref().is_some_and(|orig| {
            orig.protocol == Protocol::Smb
                && (Self::profile_credential_key(orig) == key
                    || Self::legacy_profile_credential_key(orig) == key)
        });
        if matches_draft || matches_editing_old {
            self.credentials.fill(key, credentials, &mut self.password);
        }
    }

    pub(crate) fn can_open(&self, protocol: Protocol) -> bool {
        Self::protocol_allowed_by_policy(protocol)
            && self.abandoned_pending.len() < MAX_ABANDONED_PENDING
            && (self.pending.is_none() || self.draft.protocol == protocol)
    }

    pub(crate) fn can_open_nfs(&self) -> bool {
        self.can_open(Protocol::Nfs) && self.nfs_available
    }

    pub fn open(&mut self, protocol: Protocol) {
        if !Self::protocol_allowed_by_policy(protocol) {
            self.error = ShareError::Local(ShareText("msg.596ebff47c93b467").into());
            self.error_from_test = false;
            return;
        }
        if !self.can_open(protocol) {
            return;
        }
        if self.pending.is_some() || (self.visible && self.draft.protocol == protocol) {
            self.visible = true;
            return;
        }
        self.cancel_test();
        self.ready = None;
        self.ready_profile = None;
        self.open_requested = false;
        self.editing = None;
        self.editing_original = None;
        self.password.zeroize();
        self.credentials = Default::default();
        self.error.clear();
        self.error_from_test = false;
        self.status = None;
        self.draft = Profile {
            protocol,
            ..Default::default()
        };
        self.bump_draft_revision();
        self.visible = true;
    }

    pub(crate) fn set_draft_group(&mut self, group: &str) {
        self.draft.group = group.to_owned();
    }

    pub fn nfs_menu_button(&mut self, ui: &mut egui::Ui) -> egui::Response {
        self.nfs_available = nfs_tools().is_some();
        if self.nfs_available && !self.can_open(Protocol::Nfs) {
            let reason = if self.abandoned_pending.len() >= MAX_ABANDONED_PENDING {
                "msg.75af6e2cdf055573"
            } else if self.pending.is_some() {
                "msg.021fc68cb9c9fcd8"
            } else {
                "msg.596ebff47c93b467"
            };
            return crate::ui_widgets::tree_menu_item(
                ui,
                crate::i18n::text("msg.faac003e19c039cd"),
                false,
            )
            .on_disabled_hover_text(crate::i18n::text(reason));
        }
        nfs_button(ui, self.nfs_available)
    }

    fn persist_profiles(&mut self, updated: &[Profile]) -> Result<()> {
        match self.snapshot.save(FILE, &updated) {
            Ok(()) => {
                self.load_error = None;
                Ok(())
            }
            Err(error) => {
                if self.snapshot.is_blocked() {
                    self.load_error = Some(crate::tr_format!("msg.8dd6e13256606bb2", error = error));
                }
                Err(error)
            }
        }
    }

    fn draft_is_valid_for_save(&self) -> bool {
        let mut normalized = self.draft.clone();
        normalized.normalize();
        normalized.validate().is_ok()
    }

    fn draft_can_connect(&self) -> bool {
        let mut normalized = self.draft.clone();
        normalized.normalize();
        normalized.validate_for_connect().is_ok()
    }

    fn is_dirty_for_save(&self) -> bool {
        let mut cur = self.draft.clone();
        cur.normalize();
        if let Some(orig) = &self.editing_original {
            let mut base = orig.clone();
            base.normalize();
            cur != base || (!self.password.is_empty() && !self.credentials.is_autofilled())
        } else {
            !cur.name.is_empty() || !cur.host.is_empty() || !cur.share.is_empty()
        }
    }

    fn save(&mut self) -> Result<()> {
        self.draft.normalize();
        self.draft.validate()?;
        let mut profiles = self.profiles.clone();
        let index = if let Some(entry) = &self.editing {
            crate::saved_connections::checked(&profiles, entry)?;
            entry.index
        } else {
            ensure!(
                !profiles.iter().any(|p| p.protocol == self.draft.protocol
                    && p.group == self.draft.group
                    && p.name == self.draft.name),
                ShareText("msg.4915fdd3f3862449")
            );
            profiles.len()
        };
        ensure!(
            !profiles.iter().enumerate().any(|(other, p)| other != index
                && p.protocol == self.draft.protocol
                && p.group == self.draft.group
                && p.name == self.draft.name),
            ShareText("msg.484c8effa11f0725")
        );
        let old_profile = if index < profiles.len() {
            Some(profiles[index].clone())
        } else {
            None
        };
        if index == profiles.len() {
            profiles.push(self.draft.clone());
        } else {
            profiles[index] = self.draft.clone();
        }
        self.persist_profiles(&profiles)?;
        self.profiles = profiles;
        self.editing_original = Some(self.draft.clone());
        self.editing = Some(self.entry(index));
        self.status = Some(ShareStatus::Phrase("msg.2fe8f2fd72439d26"));
        if let Some(old) = old_profile {
            if self.password.is_empty() {
                if let Some(migration) = self.build_key_migration(&old, Some(index)) {
                    self.pending_key_migration = Some(migration);
                }
            }
        }
        Ok(())
    }

    fn entry(&self, index: usize) -> crate::saved_connections::Entry {
        let profile = &self.profiles[index];
        crate::saved_connections::entry(
            if profile.protocol == Protocol::Smb {
                crate::saved_connections::Kind::Smb
            } else {
                crate::saved_connections::Kind::Nfs
            },
            index,
            profile,
            if profile.protocol == Protocol::Smb {
                profile.unc()
            } else {
                format!("{}:{}", profile.host, profile.share)
            },
        )
    }

    pub fn saved_entries(&self) -> Vec<crate::saved_connections::Entry> {
        (0..self.profiles.len())
            .map(|index| self.entry(index))
            .collect()
    }

    fn profile_reachability_endpoint(profile: &Profile) -> Option<(String, u16)> {
        let raw = profile.host.trim().trim_start_matches(['\\', '/']);
        if raw.is_empty() {
            return None;
        }
        let default_port = match profile.protocol {
            Protocol::Smb => 445,
            Protocol::Nfs => 2049,
        };
        let host_part = raw.split(['\\', '/']).next().unwrap_or("").trim();
        if host_part.is_empty() {
            return None;
        }
        if let Some(after_bracket) = host_part.strip_prefix('[') {
            if let Some((host, tail)) = after_bracket.split_once(']') {
                let host = host.trim();
                if host.is_empty() {
                    return None;
                }
                let port = tail
                    .strip_prefix(':')
                    .and_then(|p| p.trim().parse::<u16>().ok())
                    .filter(|&p| p != 0)
                    .unwrap_or(default_port);
                return Some((host.to_owned(), port));
            }
        }
        if host_part.bytes().filter(|&b| b == b':').count() == 1 {
            if let Some((host, port_str)) = host_part.rsplit_once(':') {
                let host = host.trim();
                if !host.is_empty() {
                    if let Ok(port) = port_str.trim().parse::<u16>() {
                        return Some((
                            host.to_owned(),
                            if port != 0 { port } else { default_port },
                        ));
                    }
                }
            }
        }
        Some((host_part.to_owned(), default_port))
    }

    pub(crate) fn saved_endpoint(&self, index: usize) -> Option<(String, u16)> {
        self.profiles
            .get(index)
            .and_then(Self::profile_reachability_endpoint)
    }

    pub(crate) fn reachability_endpoints(&self) -> Vec<(String, u16)> {
        self.profiles
            .iter()
            .filter_map(Self::profile_reachability_endpoint)
            .collect()
    }

    pub fn edit_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        self.credentials = Default::default();
        ensure!(self.pending.is_none(), ShareText("msg.021fc68cb9c9fcd8"));
        let draft = crate::saved_connections::checked(&self.profiles, entry)?;
        ensure!(
            Self::protocol_allowed_by_policy(draft.protocol),
            ShareText("msg.596ebff47c93b467")
        );
        self.cancel_test();
        self.editing_original = Some(draft.clone());
        self.draft = draft;
        self.editing = Some(entry.clone());
        self.password.zeroize();
        self.ready = None;
        self.ready_profile = None;
        self.open_requested = false;
        self.error.clear();
        self.error_from_test = false;
        self.status = None;
        self.bump_draft_revision();
        self.nfs_available = nfs_tools().is_some();
        self.visible = true;
        Ok(())
    }

    pub(crate) fn duplicate_saved(
        &mut self,
        entry: &crate::saved_connections::Entry,
    ) -> Result<crate::saved_connections::Entry> {
        let (updated, duplicate) =
            crate::saved_connections::duplicate_profiles(&self.profiles, entry)?;
        self.persist_profiles(&updated)?;
        self.profiles = updated;
        Ok(duplicate)
    }

    pub fn remove_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        let removed = crate::saved_connections::checked(&self.profiles, entry)?;
        let mut updated = self.profiles.clone();
        updated.remove(entry.index);
        self.persist_profiles(&updated)?;
        self.profiles = updated;
        self.disconnect_profile(&removed);
        if let Some(editing_index) = self.editing.as_ref().map(|e| e.index) {
            if editing_index == entry.index {
                self.editing = None;
                self.editing_original = None;
            } else if editing_index > entry.index {
                self.editing = Some(self.entry(editing_index - 1));
            }
        }
        Ok(())
    }

    fn detach_pending(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Release);
            self.abandoned_pending.push(pending.receiver);
            self.status = Some(ShareStatus::Phrase("msg.23a2a9bfcf74c4a1"));
        }
    }

    fn cancel_test(&mut self) {
        if let Some(test) = self.test_pending.take() {
            test.cancel.store(true, Ordering::Release);
        }
    }

    fn bump_draft_revision(&mut self) {
        self.last_observed_target = TestTarget::from_profile(&self.draft);
        self.draft_revision = self.draft_revision.wrapping_add(1);
    }

    fn sync_draft_revision(&mut self) {
        let current = TestTarget::from_profile(&self.draft);
        if current != self.last_observed_target {
            self.last_observed_target = current;
            self.draft_revision = self.draft_revision.wrapping_add(1);
            self.cancel_test();
            if self.status.as_ref().is_some_and(ShareStatus::is_test_status) {
                self.status = None;
            }
            if self.error_from_test {
                self.error.clear();
                self.error_from_test = false;
            }
        }
    }

    fn start_test_connection(&mut self) {
        self.sync_draft_revision();
        self.error.clear();
        self.error_from_test = false;
        self.status = None;
        self.draft.normalize();
        self.sync_draft_revision();
        if !Self::protocol_allowed_by_policy(self.draft.protocol) {
            self.error = ShareError::Local(ShareText("msg.596ebff47c93b467").into());
            self.error_from_test = false;
            return;
        }
        if let Err(err) = self.draft.validate_for_connect() {
            self.error = ShareError::Local(err);
            self.error_from_test = false;
            return;
        }
        let host = self
            .draft
            .canonical_host()
            .unwrap_or(self.draft.host.trim())
            .to_owned();
        let protocol = self.draft.protocol;
        let port = if protocol == Protocol::Smb { 445 } else { 2049 };
        let address = format_host_port(&host, port);
        let target = TestTarget::from_profile(&self.draft);
        let revision = self.draft_revision;
        let timeout_key = if protocol == Protocol::Smb {
            "msg.2666fcef2984ebf0"
        } else {
            "msg.ddc88f42005876ae"
        };
        self.cancel_test();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        if let Err(err) = std::thread::Builder::new()
            .name("network-share-test".into())
            .spawn(move || {
                let res = (|| -> Result<()> {
                    crate::network_proxy::require_direct_transport(&host, protocol.label())?;
                    tcp_preflight(&host, port, Duration::from_secs(5), &worker_cancel, timeout_key)
                })();
                let _ = tx.send(res);
            })
        {
            self.error = ShareError::Local(err.into());
            self.error_from_test = true;
            return;
        }
        self.test_pending = Some(PendingTest {
            receiver: rx,
            cancel,
            revision,
            target,
            address: address.clone(),
        });
        self.status = Some(ShareStatus::TestingPort { address, revision });
    }

    fn connect(&mut self) -> Result<()> {
        ensure!(
            Self::protocol_allowed_by_policy(self.draft.protocol),
            ShareText("msg.596ebff47c93b467")
        );
        ensure!(self.pending.is_none(), ShareText("msg.e49ac61e5228c63d"));
        ensure!(
            self.abandoned_pending.len() < MAX_ABANDONED_PENDING,
            ShareText("msg.75af6e2cdf055573")
        );
        self.cancel_test();
        self.error.clear();
        self.error_from_test = false;
        self.status = None;
        self.draft.normalize();
        self.sync_draft_revision();
        self.draft.validate_for_connect()?;
        if !self.snapshot.is_blocked()
            && !self.draft.name.trim().is_empty()
            && self.is_dirty_for_save()
        {
            self.save()?;
        }
        if self.draft.protocol == Protocol::Nfs {
            #[cfg(windows)]
            ensure!(self.nfs_available, ShareText("msg.26a3ff08e6e63d06"));
            #[cfg(not(windows))]
            ensure!(self.nfs_available, ShareText("msg.d97084bf3ba2cf66"));
        }
        if !self.draft.anonymous {
            ensure!(
                self.password.is_empty() || !self.draft.user.is_empty(),
                ShareText("msg.979b9feb891a0902")
            );
            validate_smb_password(&self.password)?;
        }
        let can_reuse = self.password.is_empty()
            || self.credentials.is_autofilled()
            || self.draft.anonymous;
        #[cfg(any(windows, target_os = "linux"))]
        let existing_probe = if can_reuse {
            self.connections
                .iter()
                .find(|c| Self::same_connection_profile(&c.profile, &self.draft))
                .map(|c| c._lease.reuse_candidate(&c.path))
        } else {
            None
        };
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = can_reuse;
        let profile = self.draft.clone();
        self.record_lifecycle(
            &profile,
            format!(
                "Connecting {} share {}/{}",
                profile.protocol.label(),
                profile.host.trim(),
                profile.share.trim()
            ),
        );
        let worker_profile = profile.clone();
        let password = if self.draft.anonymous {
            self.password.zeroize();
            Zeroizing::new(String::new())
        } else {
            std::mem::replace(&mut self.password, Zeroizing::new(String::new()))
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("network-share-connect".into())
            .spawn(move || {
                #[cfg(any(windows, target_os = "linux"))]
                let outcome = {
                    if let Some(candidate) = existing_probe {
                        if native::is_connection_alive(&candidate, &worker_cancel) {
                            ConnectWorkerResult {
                                result: Ok(ConnectOutcome::Reused(candidate.path)),
                                existing_dead: false,
                                attempted: worker_profile,
                            }
                        } else {
                            native::cancel_stale_connection(&candidate);
                            let res = native::connect(
                                worker_profile.clone(),
                                password,
                                &worker_cancel,
                            )
                            .map(ConnectOutcome::New);
                            ConnectWorkerResult {
                                result: res,
                                existing_dead: true,
                                attempted: worker_profile,
                            }
                        }
                    } else {
                        let res =
                            native::connect(worker_profile.clone(), password, &worker_cancel)
                                .map(ConnectOutcome::New);
                        ConnectWorkerResult {
                            result: res,
                            existing_dead: false,
                            attempted: worker_profile,
                        }
                    }
                };
                #[cfg(not(any(windows, target_os = "linux")))]
                let outcome = {
                    let _ = (password, worker_cancel);
                    ConnectWorkerResult {
                        result: Err(anyhow::anyhow!(ShareText("msg.32fb748422777f72"))),
                        existing_dead: false,
                        attempted: worker_profile,
                    }
                };
                let _ = send.send(outcome);
            })?;
        self.pending = Some(PendingConnect {
            receiver: receive,
            cancel,
            profile,
        });
        self.status = Some(ShareStatus::Phrase("msg.e2449ea8e46ec3c3"));
        Ok(())
    }

    fn poll(&mut self) {
        self.sync_draft_revision();
        self.abandoned_pending.retain(|rx| match rx.try_recv() {
            Ok(finished) => {
                drop(finished);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        if let Some(test) = self.test_pending.take() {
            match test.receiver.try_recv() {
                Ok(res) => {
                    let cancelled = test.cancel.load(Ordering::Acquire);
                    let current_target = TestTarget::from_profile(&self.draft);
                    let matches_current = !cancelled
                        && test.revision == self.draft_revision
                        && test.target == current_target;
                    if matches_current {
                        match res {
                            Ok(()) => {
                                self.error.clear();
                                self.error_from_test = false;
                                self.status = Some(ShareStatus::PortReachable {
                                    address: test.address,
                                    revision: test.revision,
                                });
                            }
                            Err(err) => {
                                self.status = None;
                                self.error_from_test = true;
                                self.error = ShareError::PortUnreachable {
                                    address: test.address,
                                    error: err,
                                };
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.test_pending = Some(test);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !test.cancel.load(Ordering::Acquire)
                        && test.revision == self.draft_revision
                        && self.status.as_ref().is_some_and(ShareStatus::is_test_status)
                    {
                        self.status = None;
                    }
                }
            }
        }
        let Some(pending) = &self.pending else {
            return;
        };
        let worker_result = match pending.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => ConnectWorkerResult {
                result: Err(anyhow::anyhow!(ShareText("msg.531f51a0667e6b04"))),
                existing_dead: false,
                attempted: pending.profile.clone(),
            },
        };
        let cancelled = pending.cancel.load(Ordering::Acquire);
        self.pending = None;
        if worker_result.existing_dead {
            self.connections.retain_mut(|conn| {
                if Self::same_connection_profile(&conn.profile, &worker_result.attempted) {
                    #[cfg(any(windows, target_os = "linux"))]
                    conn._lease.disarm();
                    false
                } else {
                    true
                }
            });
        }
        if cancelled {
            drop(worker_result);
            self.status = Some(ShareStatus::Phrase("msg.23a2a9bfcf74c4a1"));
            return;
        }
        match worker_result.result {
            Ok(ConnectOutcome::New(connection)) => {
                self.record_lifecycle(
                    &connection.profile,
                    format!("Connected {} share", connection.profile.protocol.label()),
                );
                self.ready_profile = Some(connection.profile.clone());
                self.ready = Some(Ready::New(connection));
                self.open_requested = true;
                self.error.clear();
                self.error_from_test = false;
                self.status = Some(ShareStatus::Phrase("msg.105fe2f786c38e99"));
            }
            Ok(ConnectOutcome::Reused(path)) => {
                self.record_lifecycle(
                    &worker_result.attempted,
                    format!(
                        "Reused active {} share connection",
                        worker_result.attempted.protocol.label()
                    ),
                );
                self.ready_profile = Some(worker_result.attempted);
                self.ready = Some(Ready::Existing(path));
                self.open_requested = true;
                self.error.clear();
                self.error_from_test = false;
                self.status = Some(ShareStatus::Phrase("msg.105fe2f786c38e99"));
            }
            Err(error) => {
                self.status = None;
                self.error_from_test = false;
                let details = format!("{error:#}");
                self.record_network_error(&worker_result.attempted, details);
                self.error = ShareError::Detailed(error);
            }
        }
    }

    pub fn take_open_path(&mut self) -> Option<PathBuf> {
        if !self.open_requested {
            return None;
        }
        self.open_requested = false;
        self.last_opened_profile = self.ready_profile.clone();
        self.ready.as_ref().map(|ready| ready.path().to_owned())
    }

    pub fn opened(&mut self) {
        if let Some(Ready::New(mut connection)) = self.ready.take() {
            if let Some(pos) = self.connections.iter().position(|existing| {
                Self::same_connection_profile(&existing.profile, &connection.profile)
            }) {
                let mut old = self.connections.remove(pos);
                #[cfg(any(windows, target_os = "linux"))]
                connection._lease.adopt_from(&mut old._lease);
                drop(old);
            }
            self.connections.push(connection);
        }
        self.ready_profile = None;
        self.visible = false;
        self.error.clear();
        self.error_from_test = false;
        self.status = None;
    }

    pub fn open_failed(&mut self, error: String) {
        let profile = self
            .last_opened_profile
            .clone()
            .unwrap_or_else(|| self.draft.clone());
        self.record_network_error(&profile, error.clone());
        self.error = ShareError::External(error);
        self.error_from_test = false;
        self.visible = true;
    }

    fn connection_fields(&mut self, ui: &mut egui::Ui) {
        use crate::ui_widgets::{
            connection_field_with_width as field_w, connection_pair as pair,
            measure_caption_width, pasteable_singleline,
        };
        ui.add_enabled_ui(self.pending.is_none() && self.ready.is_none(), |ui| {
            if self.draft.protocol == Protocol::Smb {
                let left_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.907efbd4ce48253b"),
                        crate::i18n::text("msg.5a03382f1926059f"),
                        crate::i18n::text("msg.2a5c42af7c00743b"),
                        crate::i18n::text("msg.d4a6795c199fb461"),
                    ],
                );
                let right_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.1da7e9372e2f45a2"),
                        crate::i18n::text("msg.7ad4b7be8f9b03c5"),
                        crate::i18n::text("msg.6d0b5e48e0409bb4"),
                        crate::i18n::text("msg.cb1a2074b3a027ff"),
                    ],
                );
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.907efbd4ce48253b"), left_w, |ui| {
                            crate::saved_connections::group_selector(ui, &mut self.draft.group);
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.1da7e9372e2f45a2"), right_w, |ui| {
                            let resp = pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.name)
                                    .desired_width(f32::INFINITY),
                            );
                            crate::ui_dialogs::focus_first_field_if_new(ui, &resp);
                        })
                    },
                );
                let mut host_changed = false;
                let mut share_changed = false;
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.5a03382f1926059f"), left_w, |ui| {
                            let resp = pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.host)
                                    .desired_width(f32::INFINITY),
                            );
                            host_changed = resp.changed() || resp.lost_focus();
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.7ad4b7be8f9b03c5"), right_w, |ui| {
                            let resp = pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.share)
                                    .hint_text(crate::i18n::text("msg.d4358d250dc47060"))
                                    .desired_width(f32::INFINITY),
                            );
                            share_changed = resp.changed() || resp.lost_focus();
                        })
                    },
                );
                if host_changed || share_changed {
                    self.draft.apply_pasted_smb_address();
                }
                if ui
                    .checkbox(
                        &mut self.draft.anonymous,
                        crate::i18n::text("msg.f95e21724dc8e9d8"),
                    )
                    .changed()
                    && self.draft.anonymous
                {
                    self.password.zeroize();
                    self.credentials.mark_manual();
                }
                #[cfg(windows)]
                let user_hint = crate::i18n::text("msg.56140d90193c0122");
                #[cfg(not(windows))]
                let user_hint = crate::i18n::text("msg.f2362d9a41a76d57");
                ui.add_enabled_ui(!self.draft.anonymous, |ui| {
                    pair(
                        ui,
                        |ui| {
                            field_w(ui, crate::i18n::text("msg.2a5c42af7c00743b"), left_w, |ui| {
                                pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(&mut self.draft.user)
                                        .hint_text(user_hint)
                                        .desired_width(f32::INFINITY),
                                );
                            })
                        },
                        |ui| {
                            field_w(ui, crate::i18n::text("msg.6d0b5e48e0409bb4"), right_w, |ui| {
                                pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(&mut self.draft.domain)
                                        .hint_text(crate::i18n::text("msg.f6d959d4c72b589e"))
                                        .desired_width(f32::INFINITY),
                                );
                            })
                        },
                    );
                });
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.d4a6795c199fb461"), left_w, |ui| {
                            ui.label("SMB");
                        })
                    },
                    |ui| {
                        ui.add_enabled_ui(!self.draft.anonymous, |ui| {
                            field_w(ui, crate::i18n::text("msg.cb1a2074b3a027ff"), right_w, |ui| {
                                self.credentials.field(ui, &mut self.password);
                            });
                        });
                    },
                );
            } else {
                #[cfg(windows)]
                let left_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.907efbd4ce48253b"),
                        crate::i18n::text("msg.5a03382f1926059f"),
                        crate::i18n::text("msg.c32bb1037683f7be"),
                    ],
                );
                #[cfg(not(windows))]
                let left_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.907efbd4ce48253b"),
                        crate::i18n::text("msg.5a03382f1926059f"),
                        crate::i18n::text("msg.d90121745924a07f"),
                    ],
                );
                let right_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.1da7e9372e2f45a2"),
                        crate::i18n::text("msg.0a9d626e88d256de"),
                        crate::i18n::text("msg.d90121745924a07f"),
                    ],
                );
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.907efbd4ce48253b"), left_w, |ui| {
                            crate::saved_connections::group_selector(ui, &mut self.draft.group);
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.1da7e9372e2f45a2"), right_w, |ui| {
                            let resp = pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.name)
                                    .hint_text(crate::i18n::text("msg.024b3a8953487c5b"))
                                    .desired_width(f32::INFINITY),
                            );
                            crate::ui_dialogs::focus_first_field_if_new(ui, &resp);
                        })
                    },
                );
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.5a03382f1926059f"), left_w, |ui| {
                            pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.host)
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.0a9d626e88d256de"), right_w, |ui| {
                            pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.share)
                                    .hint_text("/export/data")
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                );
                #[cfg(windows)]
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.c32bb1037683f7be"), left_w, |ui| {
                            pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.draft.drive)
                                    .hint_text(crate::i18n::text("msg.353cf589e95b3c85"))
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.d90121745924a07f"), right_w, |ui| {
                            egui::ComboBox::from_id_salt("nfs-security")
                                .width(ui.available_width().max(80.0))
                                .selected_text(self.draft.security.value())
                                .show_ui(ui, |ui| {
                                    for security in [
                                        Security::Sys,
                                        Security::Krb5,
                                        Security::Krb5i,
                                        Security::Krb5p,
                                    ] {
                                        ui.selectable_value(
                                            &mut self.draft.security,
                                            security,
                                            security.value(),
                                        );
                                    }
                                });
                        })
                    },
                );
                #[cfg(not(windows))]
                field_w(ui, crate::i18n::text("msg.d90121745924a07f"), left_w, |ui| {
                    egui::ComboBox::from_id_salt("nfs-security")
                        .width(ui.available_width().max(80.0))
                        .selected_text(self.draft.security.value())
                        .show_ui(ui, |ui| {
                            for security in [
                                Security::Sys,
                                Security::Krb5,
                                Security::Krb5i,
                                Security::Krb5p,
                            ] {
                                ui.selectable_value(
                                    &mut self.draft.security,
                                    security,
                                    security.value(),
                                );
                            }
                        });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(
                        &mut self.draft.anonymous,
                        crate::i18n::text("msg.62d04fc64c901e56"),
                    );
                    ui.checkbox(
                        &mut self.draft.hard,
                        crate::i18n::text("msg.d2009473a4e92d34"),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.da774b21d828751b"));
                    ui.add(
                        egui::DragValue::new(&mut self.draft.timeout)
                            .range(1..=60)
                            .suffix(crate::i18n::text("msg.ddae8eb8bf21eb5d")),
                    );
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.68c9613d06369b6f"));
                    ui.add(egui::DragValue::new(&mut self.draft.retry).range(1..=10));
                });
                #[cfg(windows)]
                let nfs_note = crate::i18n::text("msg.6d174d6e0f02f358");
                #[cfg(not(windows))]
                let nfs_note = crate::i18n::text("msg.4d3dc06178c27e73");
                ui.add(egui::Label::new(egui::RichText::new(nfs_note).weak()).wrap());
                if !self.nfs_available {
                    #[cfg(windows)]
                    let missing_note = crate::i18n::text("msg.e5e73a5bf6e9a673");
                    #[cfg(not(windows))]
                    let missing_note = crate::i18n::text("msg.d97084bf3ba2cf66");
                    ui.add(egui::Label::new(egui::RichText::new(missing_note).weak()).wrap());
                }
            }
        });
        self.sync_draft_revision();
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll();
        if !self.visible {
            if self.pending_peer_reload {
                self.pending_peer_reload = false;
                let _ = self.sync_profiles_from_disk();
            }
            if self.pending.is_some()
                || !self.abandoned_pending.is_empty()
                || self.test_pending.is_some()
            {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new_display(crate::tr_format!(
            "msg.b559ce32964ab249",
            self.draft.protocol.label()
        ))
        .id(egui::Id::unique(Self::WINDOW_ID))
        .owner_modal(true)
        .open(&mut open)
        .default_width(if self.draft.protocol == Protocol::Smb {
            860.
        } else {
            720.
        })
        .show(ctx, |ui| {
            if self.snapshot.is_blocked() || self.load_error.is_some() {
                if let Some(load_error) = self.load_error.clone() {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(load_error).color(ui.visuals().error_fg_color),
                        )
                        .wrap(),
                    );
                }
                let recovery = crate::ui_widgets::snapshot_recovery_actions_with_label(
                    ui,
                    crate::i18n::text("msg.f9e6ac1b8a435aaf"),
                );
                if recovery.reload {
                    let _ = self.sync_profiles_from_disk();
                }
                if recovery.reset {
                    self.reset_snapshot_with_backup();
                }
                ui.separator();
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    self.connection_fields(ui);
                    crate::ui_widgets::reveal_focused_child(ui);
                });
            if !self.error.is_empty() {
                let text = if self.error.is_network() {
                    crate::connection_errors::describe("SMB / NFS", &self.error.display())
                } else {
                    self.error.display()
                };
                crate::ui_widgets::error_notification(ui, &text);
            }
            if let Some(status) = &self.status {
                match status {
                    ShareStatus::TestingPort { revision, .. }
                    | ShareStatus::PortReachable { revision, .. }
                        if *revision != self.draft_revision => {}
                    other => {
                        ui.label(other.display());
                    }
                }
            }
            let available = (self.draft.protocol == Protocol::Smb || self.nfs_available)
                && Self::protocol_allowed_by_policy(self.draft.protocol);
            let cap_reached = self.abandoned_pending.len() >= MAX_ABANDONED_PENDING;
            let can_connect = available && self.pending.is_none() && !cap_reached;
            let can_save = self.pending.is_none()
                && self.ready.is_none()
                && !self.snapshot.is_blocked()
                && self.draft_is_valid_for_save()
                && self.is_dirty_for_save();
            let can_test = available
                && self.pending.is_none()
                && self.test_pending.is_none()
                && self.ready.is_none()
                && self.draft_can_connect();
            let is_connected =
                self.pending.is_none() && self.is_profile_connected(&self.draft);
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    self.visible = false;
                }
                if self.pending.is_some() {
                    if ui
                        .button(crate::i18n::text("msg.0343402ba682c036"))
                        .clicked()
                    {
                        self.detach_pending();
                    }
                } else if self.ready.is_some() {
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.c3ce8af18a39b4c6"),
                    )
                    .clicked()
                    {
                        self.open_requested = true;
                    }
                } else {
                    let mut connect_btn = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                        can_connect,
                    )
                    .on_hover_text(crate::i18n::text("msg.03aca69eeb54b98b"));
                    if cap_reached {
                        connect_btn = connect_btn
                            .on_disabled_hover_text(crate::i18n::text("msg.75af6e2cdf055573"));
                    }
                    if connect_btn.clicked() {
                        self.credentials.arm_connect();
                    }
                }
                if crate::ui_widgets::profile_save_button(
                    ui,
                    self.editing.is_some(),
                    crate::i18n::text("msg.45c18dd6b9035529"),
                    can_save,
                ) {
                    self.error.clear();
                    self.error_from_test = false;
                    match self.save() {
                        Ok(()) => self.credentials.save = true,
                        Err(error) => {
                            self.error = ShareError::Local(error);
                            self.error_from_test = false;
                        }
                    }
                }
                if ui
                    .add_enabled(
                        can_test,
                        egui::Button::new(crate::i18n::text("msg.f938a731f61dc215")),
                    )
                    .on_hover_text(crate::i18n::text("msg.5b4ab67d2a6c0f1c"))
                    .clicked()
                {
                    self.start_test_connection();
                }
                if is_connected
                    && ui
                        .button(crate::i18n::text("msg.bb5bdd176cdf98df"))
                        .clicked()
                {
                    let profile = self.draft.clone();
                    self.disconnect_profile(&profile);
                }
            });
            if can_connect && crate::ui_widgets::modal_enter_pressed(ui) {
                if self.ready.is_some() {
                    self.open_requested = true;
                } else {
                    self.credentials.arm_connect();
                }
            }
        });
        self.visible &= open;
        if !self.visible {
            self.detach_pending();
            self.cancel_test();
            self.ready = None;
            self.ready_profile = None;
            self.open_requested = false;
            self.password.zeroize();
            self.error.clear();
            self.error_from_test = false;
            self.status = None;
            if self.pending_peer_reload {
                self.pending_peer_reload = false;
                let _ = self.sync_profiles_from_disk();
            }
        }
        if self.pending.is_some()
            || !self.abandoned_pending.is_empty()
            || self.test_pending.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        self.detach_pending();
        self.cancel_test();
    }
}


