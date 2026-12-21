use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::path::Path;
#[cfg(not(any(test, feature = "test-support")))]
use std::sync::OnceLock;

#[cfg(any(test, feature = "test-support"))]
use std::cell::RefCell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Preset {
    #[default]
    None,
    SshOnly,
    Airgapped,
}

impl Preset {
    pub fn parse_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" | "" => Some(Self::None),
            "ssh-only" | "ssh_only" | "sshonly" => Some(Self::SshOnly),
            "airgapped" | "air-gapped" | "air_gapped" => Some(Self::Airgapped),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SshOnly => "ssh-only",
            Self::Airgapped => "airgapped",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub managed: bool,
    pub source: Option<String>,
    pub load_error: Option<String>,
    pub preset: Preset,
    pub hide_disabled_ui: bool,
    pub allow_ssh: bool,
    pub allow_sftp: bool,
    pub allow_scp: bool,
    pub allow_rdp: bool,
    pub allow_vnc: bool,
    pub allow_ftp: bool,
    pub allow_smb: bool,
    pub allow_nfs: bool,
    pub allow_s3: bool,
    pub allow_telnet: bool,
    pub allow_serial: bool,
    #[serde(default = "default_true")]
    pub allow_winrm: bool,
    pub allow_network_scanner: bool,
    pub allow_ping: bool,
    pub allow_traceroute: bool,
    pub allow_wol: bool,
    pub allow_local_servers: bool,
    pub allow_embedded_browser: bool,
    pub allow_ai_assistant: bool,
    pub allow_auto_update: bool,
    pub allow_online_maps: bool,
    pub allow_password_saving: bool,
    pub allow_connection_export: bool,
    #[serde(default = "default_true")]
    pub local_cli_ctl: bool,
    #[serde(default = "default_true")]
    pub allow_agent_control: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self::unrestricted()
    }
}

impl Policy {
    pub fn unrestricted() -> Self {
        Self {
            managed: false,
            source: None,
            load_error: None,
            preset: Preset::None,
            hide_disabled_ui: false,
            allow_ssh: true,
            allow_sftp: true,
            allow_scp: true,
            allow_rdp: true,
            allow_vnc: true,
            allow_ftp: true,
            allow_smb: true,
            allow_nfs: true,
            allow_s3: true,
            allow_telnet: true,
            allow_serial: true,
            allow_winrm: true,
            allow_network_scanner: true,
            allow_ping: true,
            allow_traceroute: true,
            allow_wol: true,
            allow_local_servers: true,
            allow_embedded_browser: true,
            allow_ai_assistant: true,
            allow_auto_update: true,
            allow_online_maps: true,
            allow_password_saving: true,
            allow_connection_export: true,
            local_cli_ctl: true,
            allow_agent_control: true,
        }
    }

    pub fn from_preset(preset: Preset) -> Self {
        match preset {
            Preset::None => Self::unrestricted(),
            Preset::SshOnly => Self {
                managed: true,
                source: None,
                load_error: None,
                preset: Preset::SshOnly,
                hide_disabled_ui: false,
                allow_ssh: true,
                allow_sftp: true,
                allow_scp: true,
                allow_rdp: false,
                allow_vnc: false,
                allow_ftp: false,
                allow_smb: false,
                allow_nfs: false,
                allow_s3: false,
                allow_telnet: false,
                allow_serial: false,
                allow_winrm: false,
                allow_network_scanner: false,
                allow_ping: false,
                allow_traceroute: false,
                allow_wol: false,
                allow_local_servers: false,
                allow_embedded_browser: false,
                allow_ai_assistant: false,
                allow_auto_update: true,
                allow_online_maps: false,
                allow_password_saving: true,
                allow_connection_export: true,
                local_cli_ctl: true,
                allow_agent_control: false,
            },
            Preset::Airgapped => Self {
                managed: true,
                source: None,
                load_error: None,
                preset: Preset::Airgapped,
                hide_disabled_ui: false,
                allow_ssh: true,
                allow_sftp: true,
                allow_scp: true,
                allow_rdp: false,
                allow_vnc: false,
                allow_ftp: false,
                allow_smb: false,
                allow_nfs: false,
                allow_s3: false,
                allow_telnet: false,
                allow_serial: false,
                allow_winrm: false,
                allow_network_scanner: false,
                allow_ping: false,
                allow_traceroute: false,
                allow_wol: false,
                allow_local_servers: false,
                allow_embedded_browser: false,
                allow_ai_assistant: false,
                allow_auto_update: false,
                allow_online_maps: false,
                allow_password_saving: true,
                allow_connection_export: false,
                local_cli_ctl: true,
                allow_agent_control: false,
            },
        }
    }

    pub fn airgapped_fail_closed(
        source: impl Into<String>,
        error: impl Into<String>,
    ) -> Self {
        let mut policy = Self::from_preset(Preset::Airgapped);
        policy.managed = true;
        policy.source = Some(source.into());
        policy.load_error = Some(error.into());
        policy
    }

    pub fn is_managed(&self) -> bool {
        self.managed
    }

    pub fn is_airgapped(&self) -> bool {
        self.preset == Preset::Airgapped
    }

    pub fn allows_uri_scheme(&self, uri_or_scheme: &str) -> bool {
        let trimmed = uri_or_scheme.trim();
        let scheme = match trimmed.split_once(':') {
            Some((prefix, _)) => prefix.trim(),
            None => trimmed,
        }
        .to_ascii_lowercase();

        match scheme.as_str() {
            "ssh" | "mobaxterm" => self.allow_ssh,
            "sftp" => self.allow_sftp,
            "scp" => self.allow_scp,
            "rdp" | "ms-rd" => self.allow_rdp,
            "vnc" | "rfb" => self.allow_vnc,
            "ftp" | "ftps" => self.allow_ftp,
            "smb" | "cifs" => self.allow_smb,
            "nfs" => self.allow_nfs,
            "s3" => self.allow_s3,
            "telnet" => self.allow_telnet,
            "serial" => self.allow_serial,
            "winrm" | "wsman" => self.allow_winrm,
            "http" | "https" => self.allow_embedded_browser,
            _ => !self.is_airgapped(),
        }
    }

    pub fn allows_rdp_file(&self) -> bool {
        self.allow_rdp
    }

    pub fn allows_child_arg(&self, arg: &str) -> bool {
        let trimmed = arg.trim();
        if trimmed == "--webview" || trimmed.starts_with("--webview=") {
            return self.allow_embedded_browser;
        }
        #[cfg(target_os = "linux")]
        if trimmed == crate::LINUX_HELPER_ARG {
            return self.allow_online_maps;
        }
        if trimmed == "--network-webview"
            || trimmed.starts_with("--network-webview=")
            || trimmed == "--linux-network-helper"
            || trimmed.starts_with("--linux-network-helper=")
        {
            return self.allow_online_maps;
        }
        true
    }

    pub fn active_restriction_keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        let checks: [(&'static str, bool); 25] = [
            ("ssh", self.allow_ssh),
            ("sftp", self.allow_sftp),
            ("scp", self.allow_scp),
            ("rdp", self.allow_rdp),
            ("vnc", self.allow_vnc),
            ("ftp", self.allow_ftp),
            ("smb", self.allow_smb),
            ("nfs", self.allow_nfs),
            ("s3", self.allow_s3),
            ("telnet", self.allow_telnet),
            ("serial", self.allow_serial),
            ("winrm", self.allow_winrm),
            ("network_scanner", self.allow_network_scanner),
            ("ping", self.allow_ping),
            ("traceroute", self.allow_traceroute),
            ("wol", self.allow_wol),
            ("local_servers", self.allow_local_servers),
            ("embedded_browser", self.allow_embedded_browser),
            ("ai_assistant", self.allow_ai_assistant),
            ("auto_update", self.allow_auto_update),
            ("online_maps", self.allow_online_maps),
            ("password_saving", self.allow_password_saving),
            ("connection_export", self.allow_connection_export),
            ("local_cli_ctl", self.local_cli_ctl),
            ("agent_control", self.allow_agent_control),
        ];
        for (key, allowed) in checks {
            if !allowed {
                keys.push(key);
            }
        }
        keys
    }

    #[allow(dead_code)]
    pub fn summary(&self) -> String {
        let restrictions = self.active_restriction_keys();
        format!(
            "managed={} preset={} allow_winrm={} local_cli_ctl={} allow_agent_control={} restricted=[{}]",
            self.managed,
            self.preset.as_str(),
            self.allow_winrm,
            self.local_cli_ctl,
            self.allow_agent_control,
            restrictions.join(",")
        )
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawProtocols {
    ssh: Option<bool>,
    sftp: Option<bool>,
    scp: Option<bool>,
    rdp: Option<bool>,
    vnc: Option<bool>,
    ftp: Option<bool>,
    smb: Option<bool>,
    nfs: Option<bool>,
    s3: Option<bool>,
    telnet: Option<bool>,
    serial: Option<bool>,
    winrm: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawTools {
    network_scanner: Option<bool>,
    ping: Option<bool>,
    traceroute: Option<bool>,
    wol: Option<bool>,
    local_servers: Option<bool>,
    embedded_browser: Option<bool>,
    local_cli_ctl: Option<bool>,
    agent_control: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawNetwork {
    ai_assistant: Option<bool>,
    auto_update: Option<bool>,
    online_maps: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawCredentials {
    password_saving: Option<bool>,
    connection_export: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawUi {
    hide_disabled_ui: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawPolicyFile {
    preset: Option<Preset>,
    hide_disabled_ui: Option<bool>,
    allow_ssh: Option<bool>,
    allow_sftp: Option<bool>,
    allow_scp: Option<bool>,
    allow_rdp: Option<bool>,
    allow_vnc: Option<bool>,
    allow_ftp: Option<bool>,
    allow_smb: Option<bool>,
    allow_nfs: Option<bool>,
    allow_s3: Option<bool>,
    allow_telnet: Option<bool>,
    allow_serial: Option<bool>,
    allow_winrm: Option<bool>,
    allow_network_scanner: Option<bool>,
    allow_ping: Option<bool>,
    allow_traceroute: Option<bool>,
    allow_wol: Option<bool>,
    allow_local_servers: Option<bool>,
    allow_embedded_browser: Option<bool>,
    allow_ai_assistant: Option<bool>,
    allow_auto_update: Option<bool>,
    allow_online_maps: Option<bool>,
    allow_password_saving: Option<bool>,
    allow_connection_export: Option<bool>,
    allow_local_cli_ctl: Option<bool>,
    local_cli_ctl: Option<bool>,
    allow_agent_control: Option<bool>,
    protocols: Option<RawProtocols>,
    tools: Option<RawTools>,
    network: Option<RawNetwork>,
    credentials: Option<RawCredentials>,
    ui: Option<RawUi>,
}

fn parse_policy_json(json: &str, source: &str) -> Policy {
    let raw: RawPolicyFile = match serde_json::from_str(json) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::warn!(source = %source, error = %err, "Enterprise policy JSON parse failed; applying fail-closed airgapped policy");
            return Policy::airgapped_fail_closed(source, format!("invalid policy JSON: {err}"));
        }
    };

    let preset = raw.preset.unwrap_or(Preset::None);
    let mut policy = Policy::from_preset(preset);
    policy.managed = true;
    policy.source = Some(source.to_string());
    policy.preset = preset;

    if let Some(ui) = raw.ui {
        if let Some(v) = ui.hide_disabled_ui {
            policy.hide_disabled_ui = v;
        }
    }
    if let Some(v) = raw.hide_disabled_ui {
        policy.hide_disabled_ui = v;
    }

    if let Some(p) = raw.protocols {
        if let Some(v) = p.ssh {
            policy.allow_ssh = v;
        }
        if let Some(v) = p.sftp {
            policy.allow_sftp = v;
        }
        if let Some(v) = p.scp {
            policy.allow_scp = v;
        }
        if let Some(v) = p.rdp {
            policy.allow_rdp = v;
        }
        if let Some(v) = p.vnc {
            policy.allow_vnc = v;
        }
        if let Some(v) = p.ftp {
            policy.allow_ftp = v;
        }
        if let Some(v) = p.smb {
            policy.allow_smb = v;
        }
        if let Some(v) = p.nfs {
            policy.allow_nfs = v;
        }
        if let Some(v) = p.s3 {
            policy.allow_s3 = v;
        }
        if let Some(v) = p.telnet {
            policy.allow_telnet = v;
        }
        if let Some(v) = p.serial {
            policy.allow_serial = v;
        }
        if let Some(v) = p.winrm {
            policy.allow_winrm = v;
        }
    }

    if let Some(t) = raw.tools {
        if let Some(v) = t.network_scanner {
            policy.allow_network_scanner = v;
        }
        if let Some(v) = t.ping {
            policy.allow_ping = v;
        }
        if let Some(v) = t.traceroute {
            policy.allow_traceroute = v;
        }
        if let Some(v) = t.wol {
            policy.allow_wol = v;
        }
        if let Some(v) = t.local_servers {
            policy.allow_local_servers = v;
        }
        if let Some(v) = t.embedded_browser {
            policy.allow_embedded_browser = v;
        }
        if let Some(v) = t.local_cli_ctl {
            policy.local_cli_ctl = v;
        }
        if let Some(v) = t.agent_control {
            policy.allow_agent_control = v;
        }
    }

    if let Some(n) = raw.network {
        if let Some(v) = n.ai_assistant {
            policy.allow_ai_assistant = v;
        }
        if let Some(v) = n.auto_update {
            policy.allow_auto_update = v;
        }
        if let Some(v) = n.online_maps {
            policy.allow_online_maps = v;
        }
    }

    if let Some(c) = raw.credentials {
        if let Some(v) = c.password_saving {
            policy.allow_password_saving = v;
        }
        if let Some(v) = c.connection_export {
            policy.allow_connection_export = v;
        }
    }

    if let Some(v) = raw.allow_ssh {
        policy.allow_ssh = v;
    }
    if let Some(v) = raw.allow_sftp {
        policy.allow_sftp = v;
    }
    if let Some(v) = raw.allow_scp {
        policy.allow_scp = v;
    }
    if let Some(v) = raw.allow_rdp {
        policy.allow_rdp = v;
    }
    if let Some(v) = raw.allow_vnc {
        policy.allow_vnc = v;
    }
    if let Some(v) = raw.allow_ftp {
        policy.allow_ftp = v;
    }
    if let Some(v) = raw.allow_smb {
        policy.allow_smb = v;
    }
    if let Some(v) = raw.allow_nfs {
        policy.allow_nfs = v;
    }
    if let Some(v) = raw.allow_s3 {
        policy.allow_s3 = v;
    }
    if let Some(v) = raw.allow_telnet {
        policy.allow_telnet = v;
    }
    if let Some(v) = raw.allow_serial {
        policy.allow_serial = v;
    }
    if let Some(v) = raw.allow_winrm {
        policy.allow_winrm = v;
    }
    if let Some(v) = raw.allow_network_scanner {
        policy.allow_network_scanner = v;
    }
    if let Some(v) = raw.allow_ping {
        policy.allow_ping = v;
    }
    if let Some(v) = raw.allow_traceroute {
        policy.allow_traceroute = v;
    }
    if let Some(v) = raw.allow_wol {
        policy.allow_wol = v;
    }
    if let Some(v) = raw.allow_local_servers {
        policy.allow_local_servers = v;
    }
    if let Some(v) = raw.allow_embedded_browser {
        policy.allow_embedded_browser = v;
    }
    if let Some(v) = raw.allow_ai_assistant {
        policy.allow_ai_assistant = v;
    }
    if let Some(v) = raw.allow_auto_update {
        policy.allow_auto_update = v;
    }
    if let Some(v) = raw.allow_online_maps {
        policy.allow_online_maps = v;
    }
    if let Some(v) = raw.allow_password_saving {
        policy.allow_password_saving = v;
    }
    if let Some(v) = raw.allow_connection_export {
        policy.allow_connection_export = v;
    }
    if let Some(v) = raw.allow_local_cli_ctl {
        policy.local_cli_ctl = v;
    }
    if let Some(v) = raw.local_cli_ctl {
        policy.local_cli_ctl = v;
    }
    if let Some(v) = raw.allow_agent_control {
        policy.allow_agent_control = v;
    }

    policy
}

#[cfg(not(any(test, feature = "test-support")))]
static CURRENT_POLICY: OnceLock<Policy> = OnceLock::new();

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TEST_POLICY_OVERRIDE: RefCell<Option<Policy>> = const { RefCell::new(None) };
}

#[cfg(any(test, feature = "test-support"))]
struct TestPolicyGuard {
    previous: Option<Policy>,
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for TestPolicyGuard {
    fn drop(&mut self) {
        let prev = self.previous.take();
        TEST_POLICY_OVERRIDE.with(|slot| {
            *slot.borrow_mut() = prev;
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn with_test_policy<T>(policy: Policy, f: impl FnOnce() -> T) -> T {
    let previous = TEST_POLICY_OVERRIDE.with(|slot| slot.borrow_mut().replace(policy));
    let _guard = TestPolicyGuard { previous };
    f()
}

pub fn init() -> Policy {
    #[cfg(any(test, feature = "test-support"))]
    {
        current()
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        CURRENT_POLICY.get_or_init(load_system_policy).clone()
    }
}

pub fn current() -> Policy {
    #[cfg(any(test, feature = "test-support"))]
    {
        TEST_POLICY_OVERRIDE.with(|slot| {
            slot.borrow()
                .clone()
                .unwrap_or_else(Policy::unrestricted)
        })
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        CURRENT_POLICY.get_or_init(load_system_policy).clone()
    }
}

#[cfg(not(any(test, feature = "test-support")))]
fn load_system_policy() -> Policy {
    #[cfg(windows)]
    {
        if let Some(policy) = load_windows_registry_policy() {
            return policy;
        }
        if let Some(policy) = load_windows_programdata_policy() {
            return policy;
        }
        Policy::unrestricted()
    }

    #[cfg(unix)]
    {
        if let Some(policy) = load_unix_policy_file(Path::new("/etc/quasar-terminal/policy.json")) {
            return policy;
        }
        Policy::unrestricted()
    }

    #[cfg(not(any(windows, unix)))]
    {
        Policy::unrestricted()
    }
}

#[cfg(unix)]
fn is_trusted_unix_policy_metadata(uid: u32, mode: u32, is_file: bool) -> bool {
    is_file && uid == 0 && (mode & 0o022) == 0
}

#[cfg(unix)]
fn load_unix_policy_file(path: &Path) -> Option<Policy> {
    use std::os::unix::fs::MetadataExt;

    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "Failed to inspect enterprise policy file");
            return None;
        }
    };

    if !is_trusted_unix_policy_metadata(meta.uid(), meta.mode(), meta.is_file()) {
        tracing::warn!(
            path = %path.display(),
            uid = meta.uid(),
            mode = format_args!("{:o}", meta.mode() & 0o7777),
            "Rejecting untrusted enterprise policy file"
        );
        return None;
    }

    let source = path.display().to_string();
    match std::fs::read_to_string(path) {
        Ok(content) => Some(parse_policy_json(&content, &source)),
        Err(err) => {
            tracing::warn!(path = %source, error = %err, "Failed to read trusted enterprise policy file; applying fail-closed policy");
            Some(Policy::airgapped_fail_closed(
                source,
                format!("failed to read policy file: {err}"),
            ))
        }
    }
}

#[cfg(windows)]
#[allow(dead_code)]
mod win_policy {
    use super::{parse_policy_json, Policy, Preset};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{
        ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
        DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, IsWellKnownSid,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_APPEND_DATA, FILE_WRITE_DATA,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_SZ,
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    const POLICY_REG_SUBKEY: &str = "SOFTWARE\\Policies\\QZARTEC\\QUASAR";
    const POLICY_REG_SOURCE: &str = "HKLM\\SOFTWARE\\Policies\\QZARTEC\\QUASAR";
    const ERROR_FILE_NOT_FOUND_CODE: u32 = 2;
    const FILE_ATTRIBUTE_REPARSE_POINT_MASK: u32 = 0x0400;
    const ACCESS_ALLOWED_ACE_TYPE_VAL: u8 = 0;
    const ACCESS_ALLOWED_OBJECT_ACE_TYPE_VAL: u8 = 5;
    const INHERIT_ONLY_ACE_FLAG: u8 = 0x08;
    const FILE_WRITE_EA_MASK: u32 = 0x0010;
    const FILE_DELETE_CHILD_MASK: u32 = 0x0040;
    const FILE_WRITE_ATTRIBUTES_MASK: u32 = 0x0100;
    const STANDARD_DELETE: u32 = 0x0001_0000;
    const STANDARD_WRITE_DAC: u32 = 0x0004_0000;
    const STANDARD_WRITE_OWNER: u32 = 0x0008_0000;

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub(super) fn interpret_reg_bool_result(
        name: &str,
        rc: u32,
        reg_type: u32,
        size_bytes: u32,
        value: u32,
    ) -> Result<Option<bool>, String> {
        if rc == ERROR_FILE_NOT_FOUND_CODE {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS || reg_type != REG_DWORD || size_bytes != 4 {
            return Err(format!(
                "invalid registry DWORD policy value '{name}' (status={rc}, type={reg_type}, size={size_bytes})"
            ));
        }
        Ok(Some(value != 0))
    }

    fn query_reg_sz(hkey: HKEY, name: &str) -> Result<Option<String>, String> {
        let wide_name = to_wide_null(OsStr::new(name));
        let mut reg_type: u32 = 0;
        let mut size_bytes: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut size_bytes,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND_CODE {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS || reg_type != REG_SZ || size_bytes == 0 {
            return Err(format!(
                "invalid registry REG_SZ policy value '{name}' (status={rc}, type={reg_type}, size={size_bytes})"
            ));
        }
        let mut buf: Vec<u16> = vec![0; (size_bytes as usize + 1) / 2];
        let rc2 = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut size_bytes,
            )
        };
        if rc2 != ERROR_SUCCESS || reg_type != REG_SZ {
            return Err(format!(
                "failed reading registry REG_SZ policy value '{name}' (status={rc2}, type={reg_type})"
            ));
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        Ok(Some(String::from_utf16_lossy(&buf)))
    }

    fn query_reg_bool(hkey: HKEY, name: &str) -> Result<Option<bool>, String> {
        let wide_name = to_wide_null(OsStr::new(name));
        let mut reg_type: u32 = 0;
        let mut value: u32 = 0;
        let mut size_bytes: u32 = std::mem::size_of::<u32>() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                (&mut value as *mut u32) as *mut u8,
                &mut size_bytes,
            )
        };
        interpret_reg_bool_result(name, rc, reg_type, size_bytes, value)
    }

    pub fn load_registry_policy() -> Option<Policy> {
        let subkey = to_wide_null(OsStr::new(POLICY_REG_SUBKEY));
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return None;
        }

        let result = read_registry_policy_values(hkey);
        unsafe {
            RegCloseKey(hkey);
        }
        result
    }

    fn read_registry_policy_values(hkey: HKEY) -> Option<Policy> {
        let mut any_value = false;
        let preset = match query_reg_sz(hkey, "Preset") {
            Ok(Some(raw)) => {
                any_value = true;
                match Preset::parse_str(&raw) {
                    Some(p) => p,
                    None => {
                        tracing::warn!(preset = %raw, "Invalid enterprise policy Preset in registry; applying fail-closed airgapped policy");
                        return Some(Policy::airgapped_fail_closed(
                            POLICY_REG_SOURCE,
                            format!("invalid registry Preset value: {raw}"),
                        ));
                    }
                }
            }
            Ok(None) => Preset::None,
            Err(err) => {
                tracing::warn!(error = %err, "Malformed enterprise policy Preset in registry; applying fail-closed airgapped policy");
                return Some(Policy::airgapped_fail_closed(POLICY_REG_SOURCE, err));
            }
        };

        let mut policy = Policy::from_preset(preset);
        policy.managed = true;
        policy.source = Some(POLICY_REG_SOURCE.to_string());
        policy.preset = preset;

        macro_rules! apply_dword {
            ($name:literal, $field:ident) => {
                match query_reg_bool(hkey, $name) {
                    Ok(Some(v)) => {
                        any_value = true;
                        policy.$field = v;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "Malformed enterprise policy DWORD in registry; applying fail-closed airgapped policy");
                        return Some(Policy::airgapped_fail_closed(POLICY_REG_SOURCE, err));
                    }
                }
            };
        }

        apply_dword!("HideDisabledUi", hide_disabled_ui);
        apply_dword!("AllowSsh", allow_ssh);
        apply_dword!("AllowSftp", allow_sftp);
        apply_dword!("AllowScp", allow_scp);
        apply_dword!("AllowRdp", allow_rdp);
        apply_dword!("AllowVnc", allow_vnc);
        apply_dword!("AllowFtp", allow_ftp);
        apply_dword!("AllowSmb", allow_smb);
        apply_dword!("AllowNfs", allow_nfs);
        apply_dword!("AllowS3", allow_s3);
        apply_dword!("AllowTelnet", allow_telnet);
        apply_dword!("AllowSerial", allow_serial);
        apply_dword!("AllowWinRm", allow_winrm);
        apply_dword!("AllowNetworkScanner", allow_network_scanner);
        apply_dword!("AllowPing", allow_ping);
        apply_dword!("AllowTraceroute", allow_traceroute);
        apply_dword!("AllowWol", allow_wol);
        apply_dword!("AllowLocalServers", allow_local_servers);
        apply_dword!("AllowEmbeddedBrowser", allow_embedded_browser);
        apply_dword!("AllowAiAssistant", allow_ai_assistant);
        apply_dword!("AllowAutoUpdate", allow_auto_update);
        apply_dword!("AllowOnlineMaps", allow_online_maps);
        apply_dword!("AllowPasswordSaving", allow_password_saving);
        apply_dword!("AllowConnectionExport", allow_connection_export);
        apply_dword!("AllowLocalCliCtl", local_cli_ctl);
        apply_dword!("LocalCliCtl", local_cli_ctl);
        apply_dword!("AllowAgentControl", allow_agent_control);

        if any_value {
            Some(policy)
        } else {
            None
        }
    }

    fn verify_no_reparse_point(path: &Path, expect_file: bool) -> Result<(), String> {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|err| format!("symlink_metadata failed for {}: {err}", path.display()))?;
        if meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT_MASK) != 0
        {
            return Err(format!(
                "policy path '{}' is a symlink or reparse point",
                path.display()
            ));
        }
        if expect_file && !meta.is_file() {
            return Err(format!("policy path '{}' is not a regular file", path.display()));
        }
        if !expect_file && !meta.is_dir() {
            return Err(format!("policy parent '{}' is not a directory", path.display()));
        }
        Ok(())
    }

    fn verify_single_windows_object_acl(path: &Path) -> Result<(), String> {
        let wide_path = to_wide_null(path.as_os_str());
        let mut owner_sid: PSID = std::ptr::null_mut();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();

        let status = unsafe {
            GetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner_sid,
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };

        if status != ERROR_SUCCESS {
            return Err(format!("GetNamedSecurityInfoW failed with code {status}"));
        }

        let verdict = check_owner_and_dacl(owner_sid, dacl);

        if !sd.is_null() {
            unsafe {
                LocalFree(sd);
            }
        }

        verdict
    }

    pub fn verify_windows_policy_file_acl(path: &Path) -> Result<(), String> {
        verify_no_reparse_point(path, true)?;
        verify_single_windows_object_acl(path)?;

        let parent = path
            .parent()
            .ok_or_else(|| "policy file has no parent directory".to_string())?;
        verify_no_reparse_point(parent, false)?;
        verify_single_windows_object_acl(parent)?;

        if parent
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("QUASAR"))
        {
            if let Some(grandparent) = parent.parent() {
                if grandparent
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("QZARTEC"))
                {
                    verify_no_reparse_point(grandparent, false)?;
                    verify_single_windows_object_acl(grandparent)?;
                }
            }
        }

        Ok(())
    }

    fn check_owner_and_dacl(owner_sid: PSID, dacl: *mut ACL) -> Result<(), String> {
        if owner_sid.is_null() {
            return Err("policy path has null owner SID".to_string());
        }

        let owner_is_system = unsafe { IsWellKnownSid(owner_sid, WinLocalSystemSid) != 0 };
        let owner_is_admins =
            unsafe { IsWellKnownSid(owner_sid, WinBuiltinAdministratorsSid) != 0 };
        if !owner_is_system && !owner_is_admins {
            return Err("policy path owner is neither SYSTEM nor Builtin Administrators".to_string());
        }

        if dacl.is_null() {
            return Err("policy path has null DACL allowing unrestricted access".to_string());
        }

        let mut acl_info = ACL_SIZE_INFORMATION {
            AceCount: 0,
            AclBytesInUse: 0,
            AclBytesFree: 0,
        };
        let ok = unsafe {
            GetAclInformation(
                dacl as *const ACL,
                (&mut acl_info as *mut ACL_SIZE_INFORMATION) as *mut _,
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        };
        if ok == 0 {
            return Err("GetAclInformation failed".to_string());
        }

        let write_or_delete_mask: u32 = FILE_WRITE_DATA
            | FILE_APPEND_DATA
            | FILE_WRITE_EA_MASK
            | FILE_WRITE_ATTRIBUTES_MASK
            | FILE_DELETE_CHILD_MASK
            | STANDARD_DELETE
            | STANDARD_WRITE_DAC
            | STANDARD_WRITE_OWNER
            | GENERIC_WRITE
            | GENERIC_ALL;

        for idx in 0..acl_info.AceCount {
            let mut ace_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            if unsafe { GetAce(dacl as *const ACL, idx, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
                return Err(format!("GetAce failed at index {idx}"));
            }
            let header = unsafe { &*(ace_ptr as *const ACE_HEADER) };
            if (header.AceFlags & INHERIT_ONLY_ACE_FLAG) != 0 {
                continue;
            }
            if header.AceType == ACCESS_ALLOWED_ACE_TYPE_VAL {
                let ace = unsafe { &*(ace_ptr as *const ACCESS_ALLOWED_ACE) };
                if (ace.Mask & write_or_delete_mask) != 0 {
                    let sid_ptr = (&ace.SidStart as *const u32) as PSID;
                    let is_system = unsafe { IsWellKnownSid(sid_ptr, WinLocalSystemSid) != 0 };
                    let is_admins =
                        unsafe { IsWellKnownSid(sid_ptr, WinBuiltinAdministratorsSid) != 0 };
                    if !is_system && !is_admins {
                        return Err(
                            "policy path grants write or delete access to non-administrator SID"
                                .to_string(),
                        );
                    }
                }
            } else if header.AceType == ACCESS_ALLOWED_OBJECT_ACE_TYPE_VAL {
                let ace = unsafe { &*(ace_ptr as *const ACCESS_ALLOWED_ACE) };
                if (ace.Mask & write_or_delete_mask) != 0 {
                    return Err(
                        "policy path contains unexpected object-specific write/delete allow ACE"
                            .to_string(),
                    );
                }
            }
        }

        Ok(())
    }

    pub fn load_programdata_policy_at(path: &Path) -> Option<Policy> {
        match std::fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "Failed to inspect ProgramData policy metadata");
                return None;
            }
        }
        if let Err(reason) = verify_windows_policy_file_acl(path) {
            tracing::warn!(path = %path.display(), reason = %reason, "Rejecting untrusted ProgramData enterprise policy file");
            return None;
        }
        let source = path.display().to_string();
        match std::fs::read_to_string(path) {
            Ok(content) => Some(parse_policy_json(&content, &source)),
            Err(err) => {
                tracing::warn!(path = %source, error = %err, "Failed to read trusted ProgramData policy file; applying fail-closed policy");
                Some(Policy::airgapped_fail_closed(
                    source,
                    format!("failed to read policy file: {err}"),
                ))
            }
        }
    }

    pub fn load_programdata_policy() -> Option<Policy> {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let path = base.join("QZARTEC").join("QUASAR").join("policy.json");
        load_programdata_policy_at(&path)
    }
}

#[cfg(all(windows, not(any(test, feature = "test-support"))))]
fn load_windows_registry_policy() -> Option<Policy> {
    win_policy::load_registry_policy()
}

#[cfg(all(windows, not(any(test, feature = "test-support"))))]
fn load_windows_programdata_policy() -> Option<Policy> {
    win_policy::load_programdata_policy()
}


