#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    #[default]
    Ssh,
    Sftp,
    Scp,
    Rdp,
    Vnc,
    Ftp,
    Ftps,
    Smb,
    Nfs,
    S3,
    Telnet,
    RawTcp,
    Serial,
    NamedPipe,
    WinRm,
    LocalPty,
    PortForward,
    SshTunnel,
    RunOnHosts,
    LocalServer,
    AiProvider,
    AgentIpc,
    Updater,
    StorageVault,
    X11,
}

impl ProtocolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
            Self::Scp => "SCP",
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Ftp => "FTP",
            Self::Ftps => "FTP/FTPS",
            Self::Smb => "SMB",
            Self::Nfs => "NFS",
            Self::S3 => "S3",
            Self::Telnet => "Telnet",
            Self::RawTcp => "TCP",
            Self::Serial => "Serial",
            Self::NamedPipe => "Named Pipe",
            Self::WinRm => "WinRM",
            Self::LocalPty => "PTY",
            Self::PortForward => "Port Forward",
            Self::SshTunnel => "Tunnel",
            Self::RunOnHosts => "Run on Hosts",
            Self::LocalServer => "Local Server",
            Self::AiProvider => "AI",
            Self::AgentIpc => "Agent IPC",
            Self::Updater => "UPDATE",
            Self::StorageVault => "Storage",
            Self::X11 => "X11",
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label.trim().to_ascii_lowercase().as_str() {
            "ssh" | "ssh / sftp" => Self::Ssh,
            "sftp" => Self::Sftp,
            "scp" => Self::Scp,
            "rdp" => Self::Rdp,
            "vnc" => Self::Vnc,
            "ftp" => Self::Ftp,
            "ftp/ftps" | "ftps" => Self::Ftps,
            "smb" | "smb / nfs" => Self::Smb,
            "nfs" => Self::Nfs,
            "s3" => Self::S3,
            "telnet" => Self::Telnet,
            "tcp" | "raw tcp" => Self::RawTcp,
            "serial" | "serial / telnet / tcp" => Self::Serial,
            "named pipe" | "namedpipe" => Self::NamedPipe,
            "winrm" => Self::WinRm,
            "pty" | "local pty" => Self::LocalPty,
            "port forward" | "port_forward" => Self::PortForward,
            "tunnel" | "ssh tunnel" => Self::SshTunnel,
            "run on hosts" | "run_on_hosts" => Self::RunOnHosts,
            "local server" | "local_server" => Self::LocalServer,
            "ai" | "ai provider" => Self::AiProvider,
            "agent ipc" | "agent_ipc" => Self::AgentIpc,
            "update" | "updater" => Self::Updater,
            "storage" | "vault" => Self::StorageVault,
            "x11" => Self::X11,
            _ => Self::Ssh,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EndpointSide {
    Source,
    Destination,
    #[default]
    Remote,
    Local,
}

impl EndpointSide {
    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Destination => "destination",
            Self::Remote => "remote",
            Self::Local => "local",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
    DnsResolve,
    LocalBind,
    ProxyTcpConnect {
        #[serde(default)]
        proxy_host: String,
    },
    ProxyHandshake {
        #[serde(default)]
        scheme: String,
    },
    ProxyTargetDial {
        #[serde(default)]
        target: String,
    },
    JumpHopConnect {
        #[serde(default)]
        hop_index: u8,
        #[serde(default)]
        hop_endpoint: String,
    },
    JumpHopAuth {
        #[serde(default)]
        hop_index: u8,
        #[serde(default)]
        hop_endpoint: String,
    },
    TcpConnect,
    TlsHandshake,
    TlsCertificateVerify,
    ProtocolBanner,
    KeyExchange,
    HostKeyVerify,
    ProtocolNegotiation,
    Authentication {
        #[serde(default)]
        method: String,
    },
    SessionChannelOpen,
    DataChannelConnect,
    DataChannelTlsReuse,
    #[default]
    ActiveSessionIo,
    KeepaliveDeadPeer,
    FileStat {
        #[serde(default)]
        side: EndpointSide,
        #[serde(default)]
        path: String,
    },
    FileOpenStaging {
        #[serde(default)]
        side: EndpointSide,
        #[serde(default)]
        path: String,
    },
    FileTransferIo {
        #[serde(default)]
        side: EndpointSide,
        #[serde(default)]
        path: String,
        #[serde(default)]
        offset: u64,
    },
    FileAtomicCommit {
        #[serde(default)]
        side: EndpointSide,
        #[serde(default)]
        path: String,
    },
    DeviceIo {
        #[serde(default)]
        device: String,
    },
    LocalDiskIo {
        #[serde(default)]
        path: String,
    },
}

impl FailureStage {
    pub fn label(&self) -> String {
        match self {
            Self::DnsResolve => "dns_resolve".into(),
            Self::LocalBind => "local_bind".into(),
            Self::ProxyTcpConnect { proxy_host } => format!("proxy_tcp_connect({proxy_host})"),
            Self::ProxyHandshake { scheme } => format!("proxy_handshake({scheme})"),
            Self::ProxyTargetDial { target } => format!("proxy_target_dial({target})"),
            Self::JumpHopConnect {
                hop_index,
                hop_endpoint,
            } => format!("jump_hop_connect(#{hop_index} {hop_endpoint})"),
            Self::JumpHopAuth {
                hop_index,
                hop_endpoint,
            } => format!("jump_hop_auth(#{hop_index} {hop_endpoint})"),
            Self::TcpConnect => "tcp_connect".into(),
            Self::TlsHandshake => "tls_handshake".into(),
            Self::TlsCertificateVerify => "tls_certificate_verify".into(),
            Self::ProtocolBanner => "protocol_banner".into(),
            Self::KeyExchange => "key_exchange".into(),
            Self::HostKeyVerify => "host_key_verify".into(),
            Self::ProtocolNegotiation => "protocol_negotiation".into(),
            Self::Authentication { method } => {
                if method.is_empty() {
                    "authentication".into()
                } else {
                    format!("authentication({method})")
                }
            }
            Self::SessionChannelOpen => "session_channel_open".into(),
            Self::DataChannelConnect => "data_channel_connect".into(),
            Self::DataChannelTlsReuse => "data_channel_tls_reuse".into(),
            Self::ActiveSessionIo => "active_session_io".into(),
            Self::KeepaliveDeadPeer => "keepalive_dead_peer".into(),
            Self::FileStat { side, path } => format!("file_stat({}: {path})", side.label()),
            Self::FileOpenStaging { side, path } => {
                format!("file_open_staging({}: {path})", side.label())
            }
            Self::FileTransferIo { side, path, offset } => {
                format!("file_transfer_io({}: {path} @{offset})", side.label())
            }
            Self::FileAtomicCommit { side, path } => {
                format!("file_atomic_commit({}: {path})", side.label())
            }
            Self::DeviceIo { device } => format!("device_io({device})"),
            Self::LocalDiskIo { path } => format!("local_disk_io({path})"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCategory {
    TransientNetwork,
    DeadPeerTimeout,
    ProxyServerFailure,
    ProxyAuthRequired,
    TargetRefusedOrUnreachable,
    DnsFailure,
    RateLimited {
        #[serde(default)]
        retry_after_ms: Option<u64>,
    },
    ProtocolModeMismatch,
    TlsCertificateUntrusted,
    HostKeyMismatch,
    AuthInvalidCredentials,
    AuthAccountLockedOrDisabled,
    AuthPasswordExpired,
    AuthTokenExpiredRefreshable,
    PermissionOrPolicyDenied,
    DeviceDisconnected,
    ResourceSharingBusy,
    QuotaOrDiskFull,
    DataConflictOrModified,
    UserCancelled,
    #[default]
    InternalOrProtocolViolation,
}

impl FailureCategory {
    pub fn is_non_retryable_stop_guard(&self) -> bool {
        matches!(
            self,
            Self::AuthInvalidCredentials
                | Self::AuthAccountLockedOrDisabled
                | Self::AuthPasswordExpired
                | Self::HostKeyMismatch
                | Self::TlsCertificateUntrusted
                | Self::UserCancelled
        )
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::TransientNetwork
                | Self::DeadPeerTimeout
                | Self::ProxyServerFailure
                | Self::TargetRefusedOrUnreachable
                | Self::DnsFailure
                | Self::RateLimited { .. }
                | Self::ProtocolModeMismatch
                | Self::DeviceDisconnected
                | Self::ResourceSharingBusy
        )
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_ms } => *retry_after_ms,
            _ => None,
        }
    }

    pub fn code_label(&self) -> &'static str {
        match self {
            Self::TransientNetwork => "transient_network",
            Self::DeadPeerTimeout => "dead_peer_timeout",
            Self::ProxyServerFailure => "proxy_server_failure",
            Self::ProxyAuthRequired => "proxy_auth_required",
            Self::TargetRefusedOrUnreachable => "target_refused_or_unreachable",
            Self::DnsFailure => "dns_failure",
            Self::RateLimited { .. } => "rate_limited",
            Self::ProtocolModeMismatch => "protocol_mode_mismatch",
            Self::TlsCertificateUntrusted => "tls_certificate_untrusted",
            Self::HostKeyMismatch => "host_key_mismatch",
            Self::AuthInvalidCredentials => "auth_invalid_credentials",
            Self::AuthAccountLockedOrDisabled => "auth_account_locked_or_disabled",
            Self::AuthPasswordExpired => "auth_password_expired",
            Self::AuthTokenExpiredRefreshable => "auth_token_expired_refreshable",
            Self::PermissionOrPolicyDenied => "permission_or_policy_denied",
            Self::DeviceDisconnected => "device_disconnected",
            Self::ResourceSharingBusy => "resource_sharing_busy",
            Self::QuotaOrDiskFull => "quota_or_disk_full",
            Self::DataConflictOrModified => "data_conflict_or_modified",
            Self::UserCancelled => "user_cancelled",
            Self::InternalOrProtocolViolation => "internal_or_protocol_violation",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RecoveryAttemptRecord {
    pub attempt: u16,
    pub delay_ms: u64,
    pub action_summary: String,
    pub outcome_code: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiagnosticEnvelope {
    pub protocol: ProtocolKind,
    pub profile_name: String,
    pub endpoint: String,
    pub stage: FailureStage,
    pub category: FailureCategory,
    pub raw_code: Option<String>,
    pub sanitized_raw_error: String,
    pub attempts: Vec<RecoveryAttemptRecord>,
    pub auto_recovered: bool,
}

impl DiagnosticEnvelope {
    pub fn new(
        protocol: ProtocolKind,
        profile_name: impl Into<String>,
        endpoint: impl Into<String>,
        stage: FailureStage,
        category: FailureCategory,
        raw_error: &str,
    ) -> Self {
        Self {
            protocol,
            profile_name: profile_name.into(),
            endpoint: endpoint.into(),
            stage,
            category,
            raw_code: None,
            sanitized_raw_error: crate::ai_security::redact_text(raw_error),
            attempts: Vec::new(),
            auto_recovered: false,
        }
    }

    pub fn with_raw_code(mut self, code: impl Into<String>) -> Self {
        self.raw_code = Some(code.into());
        self
    }

    pub fn with_attempts(mut self, attempts: Vec<RecoveryAttemptRecord>) -> Self {
        self.attempts = attempts;
        self
    }

    pub fn mark_auto_recovered(mut self) -> Self {
        self.auto_recovered = true;
        self
    }

    pub fn format_structured(&self) -> String {
        let mut out = String::new();
        let target = if self.profile_name.trim().is_empty() {
            self.endpoint.as_str()
        } else if self.endpoint.trim().is_empty() {
            self.profile_name.as_str()
        } else {
            ""
        };
        if target.is_empty() {
            out.push_str(&format!(
                "[1] {} · {} ({}) · {}\n",
                self.protocol.label(),
                self.profile_name.trim(),
                self.endpoint.trim(),
                self.stage.label()
            ));
        } else {
            out.push_str(&format!(
                "[1] {} · {} · {}\n",
                self.protocol.label(),
                target.trim(),
                self.stage.label()
            ));
        }

        if let Some(code) = self.raw_code.as_deref().filter(|c| !c.trim().is_empty()) {
            out.push_str(&format!(
                "[2] {} ({}) · {}\n",
                self.category.code_label(),
                code.trim(),
                self.sanitized_raw_error.trim()
            ));
        } else {
            out.push_str(&format!(
                "[2] {} · {}\n",
                self.category.code_label(),
                self.sanitized_raw_error.trim()
            ));
        }

        if self.attempts.is_empty() {
            out.push_str("[3] 0\n");
        } else {
            let steps: Vec<String> = self
                .attempts
                .iter()
                .map(|item| {
                    format!(
                        "#{} (+{}ms): {} -> {}",
                        item.attempt, item.delay_ms, item.action_summary, item.outcome_code
                    )
                })
                .collect();
            out.push_str(&format!("[3] {}\n", steps.join("; ")));
        }

        let recommendation = describe(self.protocol.label(), &self.sanitized_raw_error);
        out.push_str(&format!("[4] {recommendation}"));
        out
    }

    pub fn format_recovery_summary(&self) -> String {
        let total_delay_ms: u64 = self.attempts.iter().map(|a| a.delay_ms).sum();
        format!(
            "{} · {} ({}) · recovered after {} attempt(s), {}ms · {}",
            self.protocol.label(),
            self.profile_name.trim(),
            self.endpoint.trim(),
            self.attempts.len(),
            total_delay_ms,
            self.stage.label()
        )
    }
}

pub fn has_standalone_token(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(offset) = haystack_lower[start..].find(needle_lower) {
        let idx = start + offset;
        let end = idx + needle_lower.len();
        let before_ok = haystack_lower[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'));
        let after_ok = haystack_lower[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'));
        if before_ok && after_ok {
            return true;
        }
        start = idx + needle_lower.len();
    }
    false
}

pub fn classify_failure_category(protocol: ProtocolKind, raw: &str) -> FailureCategory {
    let text = raw.to_ascii_lowercase();
    if text.contains("cancelled") || text.contains("canceled") || text.contains("user aborted") {
        return FailureCategory::UserCancelled;
    }
    if text.contains("0xc0000234")
        || text.contains("0xc0000072")
        || text.contains("0xc0000193")
        || text.contains("account locked")
        || text.contains("account disabled")
        || text.contains("too many authentication failures")
    {
        return FailureCategory::AuthAccountLockedOrDisabled;
    }
    if text.contains("0xc0000071")
        || text.contains("0xc0000224")
        || text.contains("password expired")
        || text.contains("password must change")
    {
        return FailureCategory::AuthPasswordExpired;
    }
    if text.contains("expiredtoken") || text.contains("tokenrefreshrequired") {
        return FailureCategory::AuthTokenExpiredRefreshable;
    }
    if text.contains("host key") || text.contains("known_hosts") {
        return FailureCategory::HostKeyMismatch;
    }
    if text.contains("stalltimeout")
        || text.contains("transfer stalled")
        || text.contains("keepalive")
        || text.contains("dead peer")
    {
        return FailureCategory::DeadPeerTimeout;
    }
    if text.contains("unexpected eof")
        || text.contains("close_notify")
        || text.contains("connection reset")
        || text.contains("broken pipe")
        || text.contains("timed out")
        || text.contains("timeout")
        || text.contains("os error 10054")
        || text.contains("os error 10060")
        || text.contains("os error 104")
        || text.contains("os error 110")
        || text.contains("network is unreachable")
        || text.contains("no route to host")
    {
        return FailureCategory::TransientNetwork;
    }
    if text.contains("unknownissuer")
        || text.contains("self-signed")
        || text.contains("self signed")
        || text.contains("invalid peer certificate")
        || text.contains("certificate verify failed")
        || text.contains("certexpired")
        || text.contains("notvalidforname")
        || text.contains("untrusted certificate")
        || text.contains("bad certificate")
    {
        return FailureCategory::TlsCertificateUntrusted;
    }
    if text.contains("407") || text.contains("proxy authentication required") {
        return FailureCategory::ProxyAuthRequired;
    }
    if text.contains("502 bad gateway") || text.contains("proxy connection failed") {
        return FailureCategory::ProxyServerFailure;
    }
    if text.contains("failed to lookup")
        || text.contains("name or service not known")
        || text.contains("os error 11001")
        || text.contains("nxdomain")
    {
        return FailureCategory::DnsFailure;
    }
    if text.contains("connection refused")
        || text.contains("os error 10061")
        || text.contains("os error 111")
    {
        return FailureCategory::TargetRefusedOrUnreachable;
    }
    if text.contains("status_logon_failure")
        || text.contains("logon_failure")
        || text.contains("0xc000006d")
        || text.contains("0xc000006a")
        || text.contains("wrong password")
        || text.contains("invalid credentials")
        || text.contains("authentication failed")
    {
        return FailureCategory::AuthInvalidCredentials;
    }
    if text.contains("os error 32") && matches!(protocol, ProtocolKind::StorageVault | ProtocolKind::Serial)
        || text.contains("sharing violation")
        || text.contains("pipe busy")
    {
        return FailureCategory::ResourceSharingBusy;
    }
    if text.contains("enospc") || text.contains("no space left") || text.contains("sftp(14)") {
        return FailureCategory::QuotaOrDiskFull;
    }
    if text.contains("0xc000015b")
        || text.contains("administratively prohibited")
        || text.contains("sftp(3)")
        || text.contains("accessdenied")
    {
        return FailureCategory::PermissionOrPolicyDenied;
    }
    FailureCategory::InternalOrProtocolViolation
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RdpFailureKind {
    NlaCredSspRejected,
    TlsCertificateUntrusted,
    AuthOrDomainFormat,
    PortUnreachableOrTimeout,
    GatewayRejected,
    ProtocolNegotiationXrdp,
    Other,
}

pub fn classify_rdp_error_text(raw: &str) -> RdpFailureKind {
    classify_rdp_error_text_with_context(raw, false)
}

pub fn classify_rdp_error_text_with_context(raw: &str, gateway_enabled: bool) -> RdpFailureKind {
    let text = raw.to_ascii_lowercase();
    if text.contains("unknownissuer")
        || text.contains("self-signed")
        || text.contains("self signed")
        || text.contains("invalid peer certificate")
        || text.contains("certificate verify failed")
        || text.contains("certexpired")
        || text.contains("notvalidforname")
        || text.contains("certificate expired")
        || text.contains("certificate untrusted")
        || text.contains("certificate mismatch")
        || text.contains("bad certificate")
        || text.contains("certificate_unknown")
        || text.contains("untrusted certificate")
        || text.contains("untrusted root")
    {
        return RdpFailureKind::TlsCertificateUntrusted;
    }
    if text.contains("timed out")
        || text.contains("timeout")
        || text.contains("connection refused")
        || text.contains("connection reset")
        || text.contains("broken pipe")
        || text.contains("unexpected eof")
        || text.contains("close_notify")
        || text.contains("host unreachable")
        || text.contains("network unreachable")
        || text.contains("network is unreachable")
        || text.contains("no route to host")
        || text.contains("failed to lookup")
        || text.contains("name or service not known")
        || text.contains("os error 10060")
        || text.contains("os error 10061")
        || text.contains("os error 10054")
        || text.contains("os error 110")
        || text.contains("os error 111")
        || text.contains("os error 104")
    {
        return RdpFailureKind::PortUnreachableOrTimeout;
    }
    if text.contains("status_logon_failure")
        || text.contains("logon_failure")
        || text.contains("0xc000006d")
        || text.contains("0xc000006a")
        || text.contains("wrong password")
        || text.contains("invalid credentials")
        || text.contains("bad username")
        || text.contains("access denied")
        || text.contains("accessdenied")
        || text.contains("authentication failed")
    {
        return RdpFailureKind::AuthOrDomainFormat;
    }
    if text.contains("credssp")
        || text.contains("hybrid_required_by_server")
        || text.contains("hybrid_ex")
        || text.contains("ssl_not_allowed_by_server")
        || has_standalone_token(&text, "nla")
    {
        return RdpFailureKind::NlaCredSspRejected;
    }
    if text.contains("rd gateway")
        || has_standalone_token(&text, "tsg")
        || text.contains("0x800759d8")
        || text.contains("0x800759d9")
        || text.contains("0x800759da")
        || text.contains("0x800759db")
        || text.contains("0x800759dc")
        || text.contains("0x800759dd")
        || text.contains("0x800759de")
        || text.contains("0x800759df")
        || (gateway_enabled
            && has_standalone_token(&text, "gateway")
            && !text.contains("bad gateway"))
    {
        return RdpFailureKind::GatewayRejected;
    }
    if text.contains("xrdp")
        || text.contains("negotiation")
        || text.contains("security protocol")
        || has_standalone_token(&text, "nego")
    {
        return RdpFailureKind::ProtocolNegotiationXrdp;
    }
    if has_standalone_token(&text, "dns") {
        return RdpFailureKind::PortUnreachableOrTimeout;
    }
    RdpFailureKind::Other
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshConnectionErrorClass {
    JumpChannelRejected,
    StallTimeout,
}

pub const JUMP_CHANNEL_REJECTED_HINT_KEY: &str = "msg.8377b4a3318189cc";
pub const STALL_TIMEOUT_HINT_KEY: &str = "msg.1def8274a1869212";

pub fn classify_ssh_error(protocol: &str, original: &str) -> Option<SshConnectionErrorClass> {
    classify_ssh_error_with_context(protocol, original, false)
}

pub fn classify_ssh_error_with_context(
    protocol: &str,
    original: &str,
    has_jump_or_forward: bool,
) -> Option<SshConnectionErrorClass> {
    if !matches!(protocol, "SSH / SFTP" | "SSH" | "SFTP") {
        return None;
    }
    let text = original.to_lowercase();
    if text.contains("stalltimeout") || text.contains("transfer stalled") {
        return Some(SshConnectionErrorClass::StallTimeout);
    }
    if text.contains("direct-tcpip") || text.contains("channel_direct_tcpip") {
        return Some(SshConnectionErrorClass::JumpChannelRejected);
    }
    let explicit_forward_marker = text.contains("port-forward")
        || text.contains("port forward")
        || text.contains("proxyjump");
    let contextual_jump_marker = has_jump_or_forward
        && (text.contains("jumpserver")
            || has_standalone_token(&text, "bastion")
            || has_standalone_token(&text, "jump"));
    let mentions_rejection = text.contains("administratively prohibited")
        || text.contains("open failed")
        || text.contains("rejected")
        || text.contains("refused")
        || text.contains("denied")
        || text.contains("session(-22)");
    if (explicit_forward_marker || contextual_jump_marker) && mentions_rejection {
        return Some(SshConnectionErrorClass::JumpChannelRejected);
    }
    None
}

fn extract_s3_bucket_region(lower_text: &str) -> Option<&str> {
    let rest = lower_text.split("x-amz-bucket-region=").nth(1)?;
    let region = rest
        .trim_start()
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .next()?;
    (!region.is_empty() && region.len() <= 64).then_some(region)
}

pub fn describe(protocol: &str, original: &str) -> String {
    if original.is_empty() {
        return String::new();
    }
    if crate::i18n::Language::ALL.into_iter().any(|language| {
        let template = crate::i18n::text_in(language, "msg.b08006928a0ccf84");
        let prefix = template.replace("{protocol}", protocol);
        let generic_marker = template.replace("{protocol}", "");
        original.contains(&prefix)
            || (!generic_marker.trim().is_empty() && original.contains(&generic_marker))
    }) {
        return original.into();
    }
    let text = original.to_lowercase();
    let mut numbers = Vec::new();
    let trimmed = text.trim();
    let leading_digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if leading_digits > 0
        && !matches!(trimmed.as_bytes().get(leading_digits), Some(&b'.' | &b':'))
    {
        if let Ok(number) = trimmed[..leading_digits].parse::<u32>() {
            numbers.push(number);
        }
    }
    for marker in [
        "код windows ",
        "code windows ",
        "código de windows ",
        "код ",
        "код:",
        "code ",
        "code:",
        "código ",
        "código:",
        "代码 ",
        "代码:",
        "os error ",
        "reply ",
        "windows error ",
        "win32 error ",
        "вернул ошибку ",
        "client error ",
        "fehler ",
        "devolvió error ",
        "l’erreur ",
        "l'erreur ",
        "返回错误 ",
        "error(",
        "http/1.1 ",
        "http/1.0 ",
        "http ",
        "вернул ",
    ] {
        for suffix in text.split(marker).skip(1) {
            if let Some(number) = suffix
                .trim_start_matches([' ', ':', '='])
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|s| s.parse::<u32>().ok())
            {
                numbers.push(number);
            }
        }
    }
    for (idx, _) in text.match_indices('(') {
        let prefix = text[..idx].trim_end();
        if prefix.ends_with("sftp") || prefix.ends_with("session") {
            continue;
        }
        let has_error_prefix = [
            "error",
            "network",
            "win32",
            "windows",
            "code",
            "код",
            "código",
            "代码",
        ]
        .iter()
        .any(|kw| prefix.ends_with(kw));
        if !has_error_prefix {
            continue;
        }
        let rest = &text[idx + 1..];
        let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 && rest.as_bytes().get(digits_len) == Some(&b')') {
            if let Ok(number) = rest[..digits_len].parse::<u32>() {
                numbers.push(number);
            }
        }
    }
    for sep in [": ", "："] {
        for (idx, _) in text.match_indices(sep) {
            let prefix = &text[..idx];
            let segment = prefix.rsplit([':', '：']).next().unwrap_or(prefix);
            let has_keyword = segment.contains("code")
                || segment.contains("код")
                || segment.contains("código")
                || segment.contains("代码");
            if has_keyword && !segment.bytes().any(|b| b.is_ascii_digit()) {
                let suffix = text[idx + sep.len()..].trim_start_matches([' ', ':', '=']);
                let digits_len = suffix.bytes().take_while(|b| b.is_ascii_digit()).count();
                let next_char = suffix[digits_len..].chars().next();
                let word_boundary =
                    next_char.is_none_or(|ch| ch != '_' && !ch.is_alphanumeric());
                if digits_len > 0 && word_boundary {
                    if let Ok(number) = suffix[..digits_len].parse::<u32>() {
                        numbers.push(number);
                    }
                }
            }
        }
    }
    let code = |n| numbers.contains(&n);
    if protocol == "SSH / SFTP" || protocol == "SSH" || protocol == "SFTP" {
        match classify_ssh_error(protocol, original) {
            Some(SshConnectionErrorClass::JumpChannelRejected) => {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = crate::i18n::text(JUMP_CHANNEL_REJECTED_HINT_KEY),
                    original = original,
                    protocol = protocol
                );
            }
            Some(SshConnectionErrorClass::StallTimeout) => {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = crate::i18n::text(STALL_TIMEOUT_HINT_KEY),
                    original = original,
                    protocol = protocol
                );
            }
            None => {}
        }
        for (number, hint) in [
            (2, crate::i18n::text("msg.94ea4b91a25a6477")),
            (3, crate::i18n::text("msg.f13ace60e61eb169")),
            (4, crate::i18n::text("msg.053e94142fa0b947")),
            (5, crate::i18n::text("msg.4146350008a5b577")),
            (6, crate::i18n::text("msg.12eaccb666110278")),
            (7, crate::i18n::text("msg.4c558919b6b6b3ba")),
            (8, crate::i18n::text("msg.143bc7b0650072a7")),
            (9, crate::i18n::text("msg.57141730793b4957")),
            (10, crate::i18n::text("msg.f13ace60e61eb169")),
            (11, crate::i18n::text("msg.57141730793b4957")),
            (12, crate::i18n::text("msg.aff9cd22d07a7b83")),
            (13, crate::i18n::text("msg.aff9cd22d07a7b83")),
            (14, crate::i18n::text("msg.aff9cd22d07a7b83")),
            (15, crate::i18n::text("msg.2214a5cb431a9a7b")),
            (16, crate::i18n::text("msg.4146350008a5b577")),
            (17, crate::i18n::text("msg.4c558919b6b6b3ba")),
            (18, crate::i18n::text("msg.4c558919b6b6b3ba")),
            (19, crate::i18n::text("msg.143bc7b0650072a7")),
            (20, crate::i18n::text("msg.4146350008a5b577")),
            (21, crate::i18n::text("msg.94ea4b91a25a6477")),
            (22, crate::i18n::text("msg.57141730793b4957")),
            (23, crate::i18n::text("msg.f13ace60e61eb169")),
        ] {
            if text.contains(&format!("sftp({number})")) {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = hint,
                    original = original,
                    protocol = protocol
                );
            }
        }
        if text.contains("failed getting banner") || text.contains("session(-2)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.07df6e382d222d43"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-13)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.11f8dfcd1b50d76f"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-15)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.156bece3200ebdb9"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-20)")
            || text.contains("session(-21)")
            || text.contains("session(-22)")
            || text.contains("session(-23)")
            || text.contains("session(-24)")
            || text.contains("session(-25)")
            || text.contains("session(-26)")
            || text.contains("session(-27)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.5d517a149198f3a8"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-30)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.6f11bebcbcb1829e"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-36)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.e3b09224739cb983"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-16)")
            || text.contains("session(-17)")
            || text.contains("session(-18)")
            || text.contains("session(-19)")
            || text.contains("session(-48)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.553faae10f4314ca"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-4)")
            || text.contains("session(-5)")
            || text.contains("session(-8)")
            || text.contains("session(-40)")
            || text.contains("session(-51)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.7cca69456258643b"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-9)") || text.contains("session(-37)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.277eca5b1057d762"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-1)")
            || text.contains("session(-7)")
            || text.contains("session(-43)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.f6d7d9a5ac329a7b"),
                original = original,
                protocol = protocol
            );
        }
    }
    if text.contains("socks") {
        let socks_hint = if text.contains("not allowed") || code(2) {
            Some(crate::i18n::text("msg.fa87926df4f46ec5"))
        } else if text.contains("unreachable") || code(3) || code(4) {
            Some(crate::i18n::text("msg.67d062fb6e2ca308"))
        } else if text.contains("refused") || code(5) {
            Some(crate::i18n::text("msg.d3821ec49dec9aac"))
        } else if text.contains("ttl expired") || code(6) {
            Some(crate::i18n::text("msg.277eca5b1057d762"))
        } else if text.contains("auth") {
            Some(crate::i18n::text("msg.93b26e8ce8569c2e"))
        } else {
            None
        };
        if let Some(hint) = socks_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if code(407)
        || text.contains("unsuccessful tunnel")
        || text.contains("proxy authentication required")
        || text.contains("proxy connection failed")
        || (code(502)
            && (text.contains("proxy")
                || text.contains("прокси")
                || text.contains("http")
                || text.contains("tunnel")
                || text.contains("туннел")
                || !matches!(protocol, "FTP" | "FTP/FTPS")))
    {
        return crate::tr_format!(
            "msg.1c374a2fda904bbc",
            hint = crate::i18n::text("msg.ccdd403eb0d33acd"),
            original = original,
            protocol = protocol
        );
    }
    if matches!(protocol, "SMB / NFS" | "SMB" | "NFS") {
        for (marker, hint) in [
            ("nfs3err_noent", crate::i18n::text("msg.dc4b5bfb5b5e5f68")),
            ("nfs3err_acces", crate::i18n::text("msg.d4952cc990bf307b")),
            ("nfs3err_rofs", crate::i18n::text("msg.e1ceebdc778c4433")),
            ("nfs3err_stale", crate::i18n::text("msg.54baac047ad40f7f")),
            ("nfs3err_nospc", crate::i18n::text("msg.9cfcd4fe77424c2a")),
        ] {
            if text.contains(marker) {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = hint,
                    original = original,
                    protocol = protocol
                );
            }
        }
        let smb_hint = if code(1326) || text.contains("logon_failure") {
            Some(crate::i18n::text("msg.cb4a4238238aae87"))
        } else if code(53) || code(67) || text.contains("mount error(2)") {
            Some(crate::i18n::text("msg.10dd89bb7b61e918"))
        } else if code(1219) {
            Some(crate::i18n::text("msg.1c84057bba14a2e8"))
        } else if code(64) || code(121) {
            Some(crate::i18n::text("msg.a0f8e0fd86053de1"))
        } else if code(86) || code(1330) || code(1909) {
            Some(crate::i18n::text("msg.e86dd23254f5982d"))
        } else if code(2250) {
            Some(crate::i18n::text("msg.07d12cbca5214e13"))
        } else if code(1231) || code(1232) {
            Some(crate::i18n::text("msg.4bc52f8a8a1d964c"))
        } else if code(1311) {
            Some(crate::i18n::text("msg.9f3a02f1454f8e87"))
        } else if code(1385) {
            Some(crate::i18n::text("msg.728bf53374c54055"))
        } else if code(1907) {
            Some(crate::i18n::text("msg.77e3a6b3589ea70c"))
        } else if code(384) {
            Some(crate::i18n::text("msg.9af895c565a55fa1"))
        } else if code(1272) {
            Some(crate::i18n::text("msg.48039c76ef1cd936"))
        } else if code(2148073478) || text.contains("0x80090306") {
            Some(crate::i18n::text("msg.5b2824318b5a517e"))
        } else if code(58) || code(59) {
            Some(crate::i18n::text("msg.de3e244abecbf222"))
        } else if code(13) || text.contains("mount error(13)") || text.contains("permission denied") {
            Some(crate::i18n::text("msg.c890c7621e49ff20"))
        } else if code(112) || text.contains("mount error(112)") {
            Some(crate::i18n::text("msg.cec08e3c142ed134"))
        } else if text.contains("mount error(115)") {
            Some(crate::i18n::text("msg.277eca5b1057d762"))
        } else if text.contains("volume doesn't implement mount")
            || text.contains("volume doesn’t implement mount")
            || text.contains("operation not supported")
        {
            Some(crate::i18n::text("msg.523495806e46f3d1"))
        } else if code(5) || text.contains("access denied") {
            Some(crate::i18n::text("msg.cbcc766d79f504f3"))
        } else if code(1208) {
            Some(crate::i18n::text("msg.3267237870d9cf2b"))
        } else {
            None
        };
        if let Some(hint) = smb_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if protocol == "RDP" {
        for (marker, hint) in [
            (
                "errinfo_idle_timeout",
                crate::i18n::text("msg.505f23961c40e67c"),
            ),
            (
                "errinfo_logon_timeout",
                crate::i18n::text("msg.d56a66e528b9cfd4"),
            ),
            ("errinfo_license", crate::i18n::text("msg.a2e29eb9620d1973")),
            (
                "errinfo_rpc_initiated_disconnect",
                crate::i18n::text("msg.5ff63cc3dcbae6b6"),
            ),
            (
                "errinfo_disconnected_by_otherconnection",
                crate::i18n::text("msg.5ff63cc3dcbae6b6"),
            ),
            (
                "errinfo_server_denied_connection",
                crate::i18n::text("msg.55720a135c10b1eb"),
            ),
            (
                "0x800759d8",
                crate::i18n::text("msg.55720a135c10b1eb"),
            ),
            (
                "0x800759db",
                crate::i18n::text("msg.55720a135c10b1eb"),
            ),
            (
                "errinfo_server_fresh_credentials_required",
                crate::i18n::text("msg.9926e02a099e8504"),
            ),
        ] {
            if text.contains(marker) {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = hint,
                    original = original,
                    protocol = protocol
                );
            }
        }
        let rdp_hint = match classify_rdp_error_text(&text) {
            RdpFailureKind::NlaCredSspRejected => {
                Some(crate::i18n::text("msg.9b14797e58f2d916"))
            }
            RdpFailureKind::TlsCertificateUntrusted => {
                Some(crate::i18n::text("msg.d49183fa4fc9f543"))
            }
            RdpFailureKind::AuthOrDomainFormat => {
                Some(crate::i18n::text("msg.0412a45f5ffd9793"))
            }
            RdpFailureKind::PortUnreachableOrTimeout => {
                if code(10061)
                    || code(111)
                    || code(10054)
                    || code(104)
                    || text.contains("connection reset")
                    || text.contains("broken pipe")
                    || text.contains("unexpected eof")
                    || text.contains("close_notify")
                {
                    None
                } else {
                    Some(crate::i18n::text("msg.131b3a7150ac7b0f"))
                }
            }
            RdpFailureKind::GatewayRejected => {
                Some(crate::i18n::text("msg.cffe8c0169f9f5f1"))
            }
            RdpFailureKind::ProtocolNegotiationXrdp => {
                Some(crate::i18n::text("msg.545c3d6e8e9da938"))
            }
            RdpFailureKind::Other => None,
        };
        if let Some(hint) = rdp_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if matches!(protocol, "FTP" | "FTP/FTPS") {
        let ftp_hint = if code(530) {
            Some(crate::i18n::text("msg.e6988474b2065bf0"))
        } else if code(425) || code(426) {
            Some(crate::i18n::text("msg.1f8949d8ae108ef2"))
        } else if code(332) || code(532) {
            Some(crate::i18n::text("msg.32ee41abf4a1234e"))
        } else if code(430) {
            Some(crate::i18n::text("msg.e17b99b94921c7c5"))
        } else if code(434) {
            Some(crate::i18n::text("msg.21dd473219873c5e"))
        } else if code(522) {
            Some(crate::i18n::text("msg.227833532f85f05f"))
        } else if code(534) || code(535) || code(536) || code(537) {
            Some(crate::i18n::text("msg.4c3271eb11e768cd"))
        } else if code(551) {
            Some(crate::i18n::text("msg.81eaa2e23f47692f"))
        } else if code(552) {
            Some(crate::i18n::text("msg.346a794476478eae"))
        } else if code(553) {
            Some(crate::i18n::text("msg.012eb008c72d496b"))
        } else if code(503) {
            Some(crate::i18n::text("msg.0021dd2cd896f753"))
        } else if code(550) {
            Some(crate::i18n::text("msg.1d9db54987cdd938"))
        } else if code(421) {
            Some(crate::i18n::text("msg.8060c6711571cc75"))
        } else if code(450) || code(451) || code(452) {
            Some(crate::i18n::text("msg.21a5e4bb2b1c6a23"))
        } else if code(500) || code(501) || code(502) || code(504) {
            Some(crate::i18n::text("msg.f8d15054d773f93b"))
        } else {
            None
        };
        if let Some(hint) = ftp_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if protocol == "S3" {
        if let Some(region) = extract_s3_bucket_region(&text) {
            let hint = crate::tr_format!("msg.487c97359a016b7d", region = region);
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
        let s3_hint = if text.contains("signaturedoesnotmatch") {
            Some(crate::i18n::text("msg.00700629ea950e8f"))
        } else if text.contains("invalidaccesskeyid") {
            Some(crate::i18n::text("msg.7ae56bafd919b913"))
        } else if text.contains("invalidtoken") || text.contains("tokenrefreshrequired") {
            Some(crate::i18n::text("msg.0ba248baf451d1ea"))
        } else if text.contains("expiredtoken") {
            Some(crate::i18n::text("msg.a95fe440020efa9a"))
        } else if code(412) || text.contains("preconditionfailed") {
            Some(crate::i18n::text("msg.da6e9874885a9410"))
        } else if text.contains("entitytoolarge") || text.contains("entitytoosmall") {
            Some(crate::i18n::text("msg.19622aa0b52b1bab"))
        } else if text.contains("invalidbucketname") {
            Some(crate::i18n::text("msg.9fcd2829b6b2f078"))
        } else if text.contains("bucketalreadyexists")
            || text.contains("bucketalreadyownedbyyou")
        {
            Some(crate::i18n::text("msg.fdf2ee03d33adcfe"))
        } else if text.contains("slowdown") || code(429) || code(503) {
            Some(crate::i18n::text("msg.fbc63794ee8453a8"))
        } else if text.contains("permanentredirect")
            || text.contains("authorizationheadermalformed")
        {
            Some(crate::i18n::text("msg.e85c544cfdc57edd"))
        } else if text.contains("requesttimetoolskewed") || text.contains("requesttimetooskewed") {
            Some(crate::i18n::text("msg.df9faa0641789f88"))
        } else if text.contains("nosuchkey") {
            Some(crate::i18n::text("msg.1bf908437cc3c48e"))
        } else if text.contains("nosuchbucket") {
            Some(crate::i18n::text("msg.d15220bfe3c30c9e"))
        } else if text.contains("accessdenied") || code(403) {
            Some(crate::i18n::text("msg.f744f622e1acb8fe"))
        } else {
            None
        };
        if let Some(hint) = s3_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if protocol == "VNC" {
        let is_network_or_tls = text.contains("timed out")
            || text.contains("timeout")
            || text.contains("connection reset")
            || text.contains("broken pipe")
            || text.contains("connection refused")
            || text.contains("unexpected eof")
            || text.contains("close_notify")
            || text.contains("certificate")
            || text.contains("сертификат");
        let vnc_hint = if is_network_or_tls {
            None
        } else if text.contains("too many") {
            Some(crate::i18n::text("msg.cc6e5f5d23580ac9"))
        } else if text.contains("unsupported") || text.contains("version") {
            Some(crate::i18n::text("msg.22c43179a0361cd9"))
        } else if text.contains("auth") || text.contains("password") || text.contains("security") {
            Some(crate::i18n::text("msg.c512116db6f60d5e"))
        } else {
            None
        };
        if let Some(hint) = vnc_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if matches!(protocol, "Serial / Telnet / TCP" | "Serial")
        && !text.contains("broken pipe")
    {
        let serial_hint = if code(2) || code(3) {
            Some(crate::i18n::text("msg.8e08814a2d27f3e2"))
        } else if code(87) {
            Some(crate::i18n::text("msg.8876d0f9b316e4b9"))
        } else if code(5) || code(32) || text.contains("access denied") || text.contains("busy") {
            Some(crate::i18n::text("msg.9952cfdcf8e5e399"))
        } else {
            None
        };
        if let Some(hint) = serial_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    let hint = if code(10061) || code(111) || text.contains("connection refused") {
        crate::i18n::text("msg.d3821ec49dec9aac")
    } else if code(10013)
        || code(10048)
        || code(98)
        || (code(13) && !matches!(protocol, "SMB / NFS" | "SMB" | "NFS"))
    {
        crate::i18n::text("msg.fa87926df4f46ec5")
    } else if code(10053) || code(10052) || code(103) {
        crate::i18n::text("msg.eb39ba7862bb09a0")
    } else if code(10060) || code(110) || text.contains("timed out") || text.contains("timeout") {
        crate::i18n::text("msg.277eca5b1057d762")
    } else if code(11001)
        || text.contains("failed to lookup")
        || text.contains("name or service not known")
    {
        crate::i18n::text("msg.5954be468605e339")
    } else if code(10054)
        || code(104)
        || text.contains("connection reset")
        || text.contains("broken pipe")
    {
        crate::i18n::text("msg.f6d7d9a5ac329a7b")
    } else if code(10051)
        || code(10065)
        || code(101)
        || code(113)
        || text.contains("network is unreachable")
        || text.contains("no route to host")
    {
        crate::i18n::text("msg.67d062fb6e2ca308")
    } else if text.contains("certificate") || text.contains("сертификат") {
        crate::i18n::text("msg.9b58e9f297e4f227")
    } else if protocol == "S3" {
        crate::i18n::text("msg.a814dc43f48373a8")
    } else if matches!(protocol, "FTP" | "FTP/FTPS") {
        crate::i18n::text("msg.9d03c924d5485f0e")
    } else if matches!(protocol, "SMB / NFS" | "SMB" | "NFS") {
        crate::i18n::text("msg.c05e1e8ecef49a7a")
    } else if protocol == "RDP" {
        if text.contains("logon")
            || text.contains("credssp")
            || text.contains("authentication")
            || text.contains("0xc000006d")
        {
            crate::i18n::text("msg.9926e02a099e8504")
        } else {
            return original.into();
        }
    } else if protocol == "VNC" {
        crate::i18n::text("msg.6d7b362741271509")
    } else if matches!(protocol, "Serial / Telnet / TCP" | "Serial" | "Telnet" | "TCP") {
        crate::i18n::text("msg.283c6398ffd57a1e")
    } else if text.contains("authentication")
        || text.contains("auth fail")
        || text.contains("permission denied")
    {
        crate::i18n::text("msg.93b26e8ce8569c2e")
    } else if text.contains("host key") || text.contains("known_hosts") {
        crate::i18n::text("msg.c378ed39cbf19f19")
    } else {
        crate::i18n::text("msg.4f12b1c538cc6149")
    };
    crate::tr_format!(
        "msg.1c374a2fda904bbc",
        hint = hint,
        original = original,
        protocol = protocol
    )
}








