use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use rand_core::OsRng;
use ssh_key::{Algorithm, HashAlg, LineEnding, PrivateKey, PublicKey};
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug)]
struct KeySaveError(std::io::Error);
impl std::fmt::Display for KeySaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::tr_format!("msg.102821cb5aae4a94", self.0))
    }
}
impl std::error::Error for KeySaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

#[derive(Default)]
enum ServerFeedback {
    #[default]
    None,
    Unconfirmed(String),
    Failure(String),
    Check(std::io::Error),
    Start(anyhow::Error),
}
impl ServerFeedback {
    fn display(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Unconfirmed(details) => {
                format!("{}{}", crate::i18n::text("msg.3e5545c193cdab49"), details)
            }
            Self::Failure(details) => details.clone(),
            Self::Check(error) => crate::tr_format!("msg.4256b7d29c391c4e", error = error),
            Self::Start(error) => format!("{error:#}"),
        }
    }
}

pub struct Settings {
    exposure: crate::server_exposure::Consent,
    address: String,
    account: String,
    key: String,
    minutes: u16,
    sftp_only: bool,
    password: bool,
    server: Option<Server>,
    status: &'static str,
    error: ServerFeedback,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            exposure: Default::default(),
            address: "127.0.0.1:2222".into(),
            account: std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" })
                .unwrap_or_default(),
            key: String::new(),
            minutes: 60,
            sftp_only: true,
            password: false,
            server: None,
            status: "msg.39e74d43c11a72f1",
            error: ServerFeedback::None,
        }
    }
}

impl Settings {
    pub fn poll(&mut self) {
        let Some(server) = &mut self.server else {
            return;
        };
        if server.deadline <= Instant::now() {
            self.server = None;
            self.status = "msg.0f02e2a2b68db7f4";
            return;
        }
        match server.child.try_wait() {
            Ok(Some(status)) => {
                server.reaped = true;
                if !server.ready || !status.success() {
                    self.error = ServerFeedback::Failure(server.failure(status.to_string()));
                }
                self.server = None;
                self.status = "msg.e610a45b062b5211";
            }
            Ok(None) => {
                if !server.ready {
                    let log = server.diagnostics();
                    if log.contains("Server listening on") {
                        server.ready = true;
                        self.status = "msg.32a5f0aa64a7c31e";
                    } else if server.started.elapsed() >= Duration::from_secs(8) {
                        self.error = ServerFeedback::Unconfirmed(server.failure(String::new()));
                        self.server = None;
                        self.status = "msg.39e74d43c11a72f1";
                    }
                } else if !server.connected && server.diagnostics().contains("Connection from ") {
                    server.connected = true;
                    self.status = "msg.e000c32c9cb6b0f6";
                }
            }
            Err(error) => {
                self.error = ServerFeedback::Check(error);
                self.server = None;
                self.status = "msg.39e74d43c11a72f1";
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.heading("SSH / SFTP");
        ui.add_enabled_ui(self.server.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.fdee5c189713e390"));
                ui.text_edit_singleline(&mut self.address);
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9b73536613e9aea0"));
                ui.add(egui::DragValue::new(&mut self.minutes).range(1..=1440));
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.account)
                    .hint_text(crate::i18n::text("msg.6b722b8bfca8f24a")),
            );
            ui.checkbox(
                &mut self.sftp_only,
                crate::i18n::text("msg.09b99e3eb947a83c"),
            );
            ui.checkbox(
                &mut self.password,
                crate::i18n::text("msg.b083d94ab2161727"),
            );
            if !self.password {
                ui.add(
                    egui::TextEdit::singleline(&mut self.key)
                        .hint_text(crate::i18n::text("msg.67c6e1357bf1b668"))
                        .desired_width(f32::INFINITY)
                        .char_limit(16_384),
                );
            }
            self.exposure.show(ui, "SSH / SFTP", &self.address, false);
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .add_enabled(
                        sshd_program().is_file()
                            && self.address.parse::<SocketAddr>().is_ok()
                            && !self.account.trim().is_empty()
                            && (self.password || sanitize_authorized_key(&self.key).is_ok()),
                        egui::Button::new(crate::i18n::text("msg.05047b6fdc98b1bb")),
                    )
                    .clicked()
                {
                    self.error = ServerFeedback::None;
                    match Server::start_authorized(
                        &self.address,
                        &self.account,
                        &self.key,
                        self.password,
                        self.sftp_only,
                        self.minutes,
                        self.address
                            .trim()
                            .parse()
                            .ok()
                            .and_then(|address| self.exposure.permit(address)),
                    ) {
                        Ok(server) => {
                            self.server = Some(server);
                            self.status = "msg.e80d70c7a179a365";
                        }
                        Err(error) => self.error = ServerFeedback::Start(error),
                    }
                }
            });
        });
        if let Some(server) = &self.server {
            ui.horizontal_wrapped(|ui| {
                ui.monospace(&server.fingerprint);
                if ui
                    .small_button(crate::i18n::text("msg.4e9145e8a1113e2f"))
                    .clicked()
                {
                    ui.ctx().copy_text(server.fingerprint.clone());
                }
            });
            crate::ui_widgets::right_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.fc8084133a83a8cd"))
                    .clicked()
                {
                    self.server = None;
                    self.status = "msg.39e74d43c11a72f1";
                }
            });
        }
        ui.label(crate::i18n::text(self.status));
        ui.small(crate::i18n::text("msg.73d614a04450edd3"));
        crate::ui_widgets::error_notification(ui, &self.error.display());
    }
}

struct Server {
    child: Child,
    reaped: bool,
    #[cfg(windows)]
    _process_tree: crate::process_tree::ProcessTree,
    log: PathBuf,
    _work: tempfile::TempDir,
    started: Instant,
    deadline: Instant,
    fingerprint: String,
    ready: bool,
    connected: bool,
}

fn sanitize_authorized_key(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty(),
        crate::server_text::Text("msg.428916e3e4fc894a")
    );
    ensure!(
        !trimmed.chars().any(char::is_control),
        crate::server_text::Text("msg.868a88895321eb02")
    );
    let parsed = PublicKey::from_openssh(trimmed)
        .map_err(|_| anyhow::anyhow!(crate::server_text::Text("msg.868a88895321eb02")))?;
    let canonical = PublicKey::new(parsed.key_data().clone(), "")
        .to_openssh()
        .map_err(|_| anyhow::anyhow!(crate::server_text::Text("msg.868a88895321eb02")))?;
    ensure!(
        !canonical.contains(['\r', '\n']) && !canonical.chars().any(char::is_control),
        crate::server_text::Text("msg.868a88895321eb02")
    );
    Ok(canonical)
}

impl Server {
    fn start(
        address: &str,
        account: &str,
        key: &str,
        password: bool,
        sftp_only: bool,
        minutes: u16,
    ) -> Result<Self> {
        Self::start_authorized(address, account, key, password, sftp_only, minutes, None)
    }

    pub(crate) fn start_authorized(
        address: &str,
        account: &str,
        key: &str,
        password: bool,
        sftp_only: bool,
        minutes: u16,
        permit: Option<crate::server_exposure::Permit>,
    ) -> Result<Self> {
        let address: SocketAddr = address
            .trim()
            .parse()
            .context(crate::server_text::Text("msg.efe54eb9e7171cb3"))?;
        crate::server_exposure::require("SSH / SFTP", address, permit)?;
        ensure!(
            address.port() != 0,
            crate::server_text::Text("msg.fcaa86f14cf572d0")
        );
        let account = account.trim();
        ensure!(
            !account.is_empty()
                && account
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
            crate::server_text::Text("msg.fec1d563f75a51d6")
        );
        let account = if cfg!(windows) {
            account.to_ascii_lowercase()
        } else {
            account.to_owned()
        };
        let work = tempfile::Builder::new()
            .prefix("codebase-sshd-")
            .tempdir()?;
        #[cfg(windows)]
        private_key_windows::protect_directory(work.path())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(work.path(), fs::Permissions::from_mode(0o700))?;
        }
        let authorized = work.path().join("authorized_keys");
        let authorized_option = if password {
            String::from("none")
        } else {
            let canonical = sanitize_authorized_key(key)?;
            let mut file = create_private_key_file(&authorized)?;
            file.write_all(format!("{canonical}\n").as_bytes())?;
            file.sync_all()?;
            config_path(&authorized)?
        };
        let sshd = sshd_program();
        ensure!(
            sshd.is_absolute() && sshd.is_file(),
            crate::server_text::Text("msg.81dec5c0150cd9c9")
        );
        let sftp_commands = sftp_commands(&sshd);
        let (host_key, fingerprint) = host_key()?;
        let configuration = work.path().join("sshd_config");
        let log = work.path().join("sshd.log");
        let password_value = if password { "yes" } else { "no" };
        let public_value = if password { "no" } else { "yes" };
        let mut config = format!(
            "Port {}\nListenAddress {}\nAllowUsers {account}\nAuthorizedKeysFile {authorized_option}\nPasswordAuthentication {password_value}\nPubkeyAuthentication {public_value}\nKbdInteractiveAuthentication no\nPermitEmptyPasswords no\nDisableForwarding yes\nPermitUserEnvironment no\nSubsystem sftp {}\n",
            address.port(), address.ip(), sftp_commands.subsystem,
        );
        config.push_str(&format!(
            "PidFile {}\n",
            config_path(&work.path().join("sshd.pid"))?
        ));
        if !password {
            config.push_str("StrictModes yes\n");
        }
        #[cfg(target_os = "linux")]
        config.push_str(if password {
            "UsePAM yes\n"
        } else {
            "UsePAM no\n"
        });
        if sftp_only {
            config.push_str(&format!("ForceCommand {}\n", sftp_commands.forced));
        }
        
        fs::write(&configuration, config)?;
        let mut command = Command::new(sshd);
        command
            .args(["-D", "-e", "-f"])
            .arg(&configuration)
            .arg("-h")
            .arg(&host_key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(File::create(&log)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
            #[cfg(target_os = "linux")]
            {
                let parent_pid = unsafe { libc::getpid() };
                unsafe {
                    command.pre_exec(move || {
                        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        if libc::getppid() != parent_pid {
                            libc::_exit(1);
                        }
                        Ok(())
                    });
                }
            }
        }
        let mut child = command
            .spawn()
            .context(crate::server_text::Text("msg.81dec5c0150cd9c9"))?;
        #[cfg(windows)]
        let process_tree = match crate::process_tree::ProcessTree::attach_pid(child.id()) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let started = Instant::now();
        Ok(Self {
            child,
            reaped: false,
            #[cfg(windows)]
            _process_tree: process_tree,
            log,
            _work: work,
            started,
            deadline: started + Duration::from_secs(u64::from(minutes.clamp(1, 1440)) * 60),
            fingerprint,
            ready: false,
            connected: false,
        })
    }

    fn diagnostics(&self) -> String {
        let mut bytes = Vec::new();
        let _ = File::open(&self.log).and_then(|file| file.take(16_384).read_to_end(&mut bytes));
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn failure(&self, status: String) -> String {
        let log = self.diagnostics();
        let lines = log.lines().rev().take(5).collect::<Vec<_>>();
        let details = lines.into_iter().rev().collect::<Vec<_>>().join("\n");
        if details.is_empty() {
            status
        } else {
            format!("{status}\n{details}")
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        if let Ok(Some(_)) = self.child.try_wait() {
            self.reaped = true;
            return;
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.reaped = true;
    }
}

fn sshd_program() -> PathBuf {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let path = PathBuf::from(root)
            .join("System32")
            .join("OpenSSH")
            .join("sshd.exe");
        if path.is_file() {
            return path;
        }
    }
    #[cfg(unix)]
    {
        for candidate in ["/usr/sbin/sshd", "/usr/bin/sshd", "/sbin/sshd"] {
            if Path::new(candidate).is_file() {
                return candidate.into();
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join("sshd");
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    #[cfg(windows)]
    {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32/OpenSSH/sshd.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/sbin/sshd")
    }
}

struct SftpCommands {
    subsystem: String,
    forced: String,
}
impl SftpCommands {
    fn internal() -> Self {
        Self {
            subsystem: String::from("internal-sftp"),
            forced: String::from("internal-sftp"),
        }
    }
}
#[cfg(not(windows))]
fn sftp_commands(_: &Path) -> SftpCommands {
    SftpCommands::internal()
}
#[cfg(windows)]
fn sftp_commands(sshd: &Path) -> SftpCommands {
    select_windows_sftp_commands(sshd, windows_default_shell_values_absent())
}
#[cfg(windows)]
fn windows_default_shell_values_absent() -> bool {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
        System::Registry::{
            RegGetValueW, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_ANY, RRF_SUBKEY_WOW6464KEY,
        },
    };
    let key = "SOFTWARE\\OpenSSH"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    ["DefaultShell", "DefaultShellCommandOption"]
        .iter()
        .all(|name| {
            let value = name
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect::<Vec<_>>();
            let mut bytes = 0;
            let result = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    key.as_ptr(),
                    value.as_ptr(),
                    RRF_RT_ANY | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut bytes,
                )
            };
            result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND
        })
}
#[cfg(windows)]
fn quote_windows_sftp_helper(path: &Path) -> Option<SftpCommands> {
    let input = path.to_str()?;
    let input = input.strip_prefix("\\\\?\\").unwrap_or(input);
    let bytes = input.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return None;
    }
    if input
        .chars()
        .any(|c| c.is_control() || "\"%!^&|<>()".contains(c))
    {
        return None;
    }
    let normal = input.replace('/', "\\");
    Some(SftpCommands {
        subsystem: format!("\"{}\"", normal.replace('\\', "/")),
        forced: format!("\"{normal}\""),
    })
}
#[cfg(windows)]
fn select_windows_sftp_commands(sshd: &Path, default_shell_values_absent: bool) -> SftpCommands {
    let absolute = (|| -> Option<SftpCommands> {
        if !default_shell_values_absent || !sshd.is_absolute() {
            return None;
        }
        let daemon = sshd.canonicalize().ok()?;
        let directory = daemon.parent()?;
        let helper = directory.join("sftp-server.exe");
        let metadata = fs::symlink_metadata(&helper).ok()?;
        use std::os::windows::fs::MetadataExt;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.file_attributes() & 0x400 != 0
        {
            return None;
        }
        let helper = helper.canonicalize().ok()?;
        if helper.parent() != Some(directory) {
            return None;
        }
        quote_windows_sftp_helper(&helper)
    })();
    absolute.unwrap_or_else(SftpCommands::internal)
}

fn config_path(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .context(crate::server_text::Text("msg.6585d1991a917f64"))?;
    ensure!(
        !path.chars().any(|ch| ch.is_control() || ch == '"'),
        crate::server_text::Text("msg.4e1809314b2f3659")
    );
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.replace('\\', "\\\\")
    };
    Ok(format!("\"{}\"", path.replace('%', "%%")))
}

fn private_key_temporary(directory: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".host-key-")
        .make_in(directory, create_private_key_file)
}

pub(crate) fn private_factor_temporary(directory: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    #[cfg(windows)]
    let create = |path: &Path| private_key_windows::create_with_policy(path, true);
    #[cfg(not(windows))]
    let create = create_private_key_file;
    tempfile::Builder::new().prefix(".batat-factor-").make_in(directory, create)
}

pub(crate) fn private_recovery_factor_temporary(
    directory: &Path,
) -> std::io::Result<tempfile::NamedTempFile> {
    #[cfg(windows)]
    let create = |path: &Path| private_key_windows::create_with_policy(path, false);
    #[cfg(not(windows))]
    let create = create_private_key_file;
    tempfile::Builder::new().prefix(".batat-factor-").make_in(directory, create)
}

#[cfg(windows)]
pub(crate) fn protect_directory(path: &Path) -> std::io::Result<()> {
    private_key_windows::protect_directory(path)
}

#[cfg(windows)]
pub(crate) fn validate_factor_directory(path: &Path) -> std::io::Result<()> {
    private_key_windows::validate_factor_directory(path)
}





#[cfg(unix)]
pub(crate) fn validate_factor_directory(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = path.metadata()?;
    if metadata.is_dir()
        && metadata.mode() & 0o022 == 0
        && [0, unsafe { libc::geteuid() }].contains(&metadata.uid())
    {
        return Ok(());
    }
    Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn validate_factor_directory(_: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}
#[cfg(unix)]
fn create_private_key_file(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}
#[cfg(not(any(unix, windows)))]
fn create_private_key_file(_: &Path) -> std::io::Result<File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        crate::server_text::Text("msg.85210fb7ef1e2334"),
    ))
}
#[cfg(windows)]
fn create_private_key_file(path: &Path) -> std::io::Result<File> {
    private_key_windows::create(path)
}
#[cfg(windows)]
mod private_key_windows {
    use super::*;
    use std::{
        ffi::c_void,
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
    };
    use windows_sys::Win32::{
        Foundation::{LocalFree, INVALID_HANDLE_VALUE},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    struct LocalMemory(*mut c_void);
    impl Drop for LocalMemory {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }
    fn current_user_sid() -> std::io::Result<String> {
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(token as _);
            let mut required = 0;
            GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut required,
            );
            if required == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut storage =
                vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                storage.as_mut_ptr() as _,
                required,
                &mut required,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let user = &*(storage.as_ptr() as *const TOKEN_USER);
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let memory = LocalMemory(text as _);
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    crate::i18n::text("msg.574c35f8096bc28c"),
                )
            })?;
            drop(memory);
            Ok(sid)
        }
    }
    pub(super) fn protect_directory(path: &Path) -> std::io::Result<()> {
        use windows_sys::Win32::Security::{
            SetFileSecurityW, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION,
        };
        let user = current_user_sid()?;
        let sddl: Vec<u16> =
            format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")
                .encode_utf16()
                .chain(Some(0))
                .collect();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let descriptor = LocalMemory(descriptor);
            if SetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION
                    | OWNER_SECURITY_INFORMATION,
                descriptor.0,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        use std::os::windows::fs::OpenOptionsExt;
        let handle = fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x02000000 | 0x00200000)
            .open(path)?;
        validate(&handle, &user)
    }
    pub(super) fn create(path: &Path) -> std::io::Result<File> {
        create_with_policy(path, false)
    }

    pub(super) fn create_with_policy(path: &Path, user_only: bool) -> std::io::Result<File> {
        let user = current_user_sid()?;
        let services = if user_only { "" } else { "(A;;FA;;;SY)(A;;FA;;;BA)" };
        let sddl = format!("O:{user}D:P(A;;FA;;;{user}){services}");
        let sddl = sddl
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let wide = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        if wide[..wide.len() - 1].contains(&0) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                crate::i18n::text("msg.d62d350b2e7297fa"),
            ));
        }
        unsafe {
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let descriptor = LocalMemory(descriptor);
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: 0,
            };
            let handle = CreateFileW(
                wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error());
            }
            let file = File::from_raw_handle(handle as _);
            validate_with_policy(&file, &user, user_only)?;
            Ok(file)
        }
    }
    fn sid_text(sid: windows_sys::Win32::Security::PSID) -> std::io::Result<String> {
        unsafe {
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let memory = LocalMemory(text as _);
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1
            }
            let value =
                String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        crate::i18n::text("msg.0829eff9a3085071"),
                    )
                })?;
            drop(memory);
            Ok(value)
        }
    }
    fn permission_error() -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            crate::i18n::text("msg.060a083a58f0ad5d"),
        )
    }
    fn validate(file: &File, user: &str) -> std::io::Result<()> {
        validate_with_policy(file, user, false)
    }

    fn validate_with_policy(file: &File, user: &str, user_only: bool) -> std::io::Result<()> {
        use windows_sys::Win32::{
            Security::{
                Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
                GetAce, GetSecurityDescriptorControl, IsValidAcl, ACCESS_ALLOWED_ACE, ACE_HEADER,
                DACL_SECURITY_INFORMATION, INHERITED_ACE, OWNER_SECURITY_INFORMATION,
                SE_DACL_PROTECTED,
            },
            Storage::FileSystem::FILE_ALL_ACCESS,
        };
        unsafe {
            let mut owner = std::ptr::null_mut();
            let mut acl = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            let result = GetSecurityInfo(
                file.as_raw_handle() as _,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut descriptor,
            );
            if result != 0 {
                return Err(std::io::Error::from_raw_os_error(result as i32));
            }
            let descriptor = LocalMemory(descriptor);
            let mut control = 0;
            let mut revision = 0;
            if GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if owner.is_null()
                || acl.is_null()
                || IsValidAcl(acl) == 0
                || control & SE_DACL_PROTECTED == 0
                || sid_text(owner)? != user
                || (*acl).AceCount != if user_only { 1 } else { 3 }
            {
                return Err(permission_error());
            }
            let mut expected = vec![user];
            if !user_only {
                expected.extend(["S-1-5-18", "S-1-5-32-544"]);
            }
            for index in 0..u32::from((*acl).AceCount) {
                let mut raw = std::ptr::null_mut();
                if GetAce(acl, index, &mut raw) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let header = &*(raw as *const ACE_HEADER);
                if header.AceType != 0
                    || usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>()
                    || u32::from(header.AceFlags) & INHERITED_ACE != 0
                {
                    return Err(permission_error());
                }
                let ace = &*(raw as *const ACCESS_ALLOWED_ACE);
                if ace.Mask != FILE_ALL_ACCESS {
                    return Err(permission_error());
                }
                let trustee = sid_text(&ace.SidStart as *const _ as _)?;
                let Some(position) = expected.iter().position(|value| *value == trustee) else {
                    return Err(permission_error());
                };
                expected.remove(position);
            }
            if !expected.is_empty() {
                return Err(permission_error());
            }
            Ok(())
        }
    }

    

    fn volume_supports_acls(file: &File) -> std::io::Result<bool> {
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationByHandleW;
        const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
        let mut flags = 0u32;
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle() as _,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                std::ptr::null_mut(),
                0,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(flags & FILE_PERSISTENT_ACLS != 0)
    }

    pub(super) fn validate_factor_directory(path: &Path) -> std::io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::{
            Foundation::{GENERIC_ALL, GENERIC_WRITE},
            Security::{
                Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
                ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, GetAce,
                INHERIT_ONLY_ACE, IsValidAcl, OWNER_SECURITY_INFORMATION,
            },
            Storage::FileSystem::{
                DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_DELETE_CHILD,
                FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES, FILE_WRITE_EA,
                READ_CONTROL, WRITE_DAC, WRITE_OWNER,
            },
        };
        let user = current_user_sid()?;
        let trusted = [user.as_str(), "S-1-5-18", "S-1-5-32-544"];
        let file = fs::OpenOptions::new().access_mode(READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        if !file.metadata()?.is_dir() {
            return Err(permission_error());
        }
        if !volume_supports_acls(&file)? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                crate::i18n::text("msg.4d9c169f1ba3824e"),
            ));
        }
        unsafe {
            let mut owner = std::ptr::null_mut();
            let mut acl = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            let result = GetSecurityInfo(
                file.as_raw_handle() as _, SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner, std::ptr::null_mut(), &mut acl, std::ptr::null_mut(),
                &mut descriptor,
            );
            if result != 0 {
                return Err(std::io::Error::from_raw_os_error(result as i32));
            }
            let _descriptor = LocalMemory(descriptor);
            if owner.is_null() || acl.is_null() || IsValidAcl(acl) == 0
                || !trusted.contains(&sid_text(owner)?.as_str())
            {
                return Err(permission_error());
            }
            let writable = GENERIC_ALL | GENERIC_WRITE | DELETE | WRITE_DAC | WRITE_OWNER
                | FILE_DELETE_CHILD | FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY
                | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES;
            for index in 0..u32::from((*acl).AceCount) {
                let mut raw = std::ptr::null_mut();
                if GetAce(acl, index, &mut raw) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let header = &*(raw as *const ACE_HEADER);
                if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 || header.AceType == 1 {
                    continue;
                }
                if header.AceType != 0
                    || usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>()
                {
                    return Err(permission_error());
                }
                let ace = &*(raw as *const ACCESS_ALLOWED_ACE);
                if ace.Mask & writable != 0
                    && !trusted.contains(&sid_text(&ace.SidStart as *const _ as _)?.as_str())
                {
                    return Err(permission_error());
                }
            }
        }
        Ok(())
    }
    
    
}
fn persist_new_host_key(path: &Path, key: &PrivateKey) -> Result<()> {
    let directory = path
        .parent()
        .context(crate::server_text::Text("msg.966e332ae2a4014a"))?;
    let mut temporary = private_key_temporary(directory)?;
    temporary.write_all(key.to_openssh(LineEnding::LF)?.as_bytes())?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => bail!(KeySaveError(error.error)),
    }
}
fn host_key_at(path: &Path) -> Result<(PathBuf, String)> {
    if !path.try_exists()? {
        let directory = path
            .parent()
            .context(crate::server_text::Text("msg.966e332ae2a4014a"))?;
        fs::create_dir_all(directory)?;
        let key = PrivateKey::random(&mut OsRng, Algorithm::Ed25519)?;
        persist_new_host_key(path, &key)?;
    }
    let key = PrivateKey::read_openssh_file(path)
        .context(crate::server_text::Text("msg.efdb3e825f914447"))?;
    Ok((
        path.to_owned(),
        key.public_key().fingerprint(HashAlg::Sha256).to_string(),
    ))
}
fn host_key() -> Result<(PathBuf, String)> {
    host_key_at(&crate::storage::path("ssh-server-ed25519")?)
}






