use anyhow::{bail, Context, Result};
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Algorithms {
    pub ciphers: String,
    pub key_exchange: String,
    pub macs: String,
    pub host_keys: String,
    pub public_keys: String,
}

impl Algorithms {
    fn append_to(&self, command: &mut CommandBuilder) -> Result<()> {
        for (option, configured) in [
            ("Ciphers", &self.ciphers),
            ("KexAlgorithms", &self.key_exchange),
            ("MACs", &self.macs),
            ("HostKeyAlgorithms", &self.host_keys),
            ("PubkeyAcceptedAlgorithms", &self.public_keys),
        ] {
            let configured = configured.trim();
            if configured.is_empty() {
                continue;
            }
            let removal = configured.starts_with('-');
            let list = configured
                .strip_prefix(['+', '-', '^'])
                .unwrap_or(configured);
            let names = list.split(',').map(str::trim).collect::<Vec<_>>();
            if names.iter().any(|name| {
                name.is_empty()
                    || !name.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || b"-_.@".contains(&byte)
                            || (removal && matches!(byte, b'*' | b'?'))
                    })
            }) {
                bail!(crate::tr_format!("msg.e4908f5c5d1cd468", option = option));
            }
            let prefix = &configured[..configured.len() - list.len()];
            command.arg("-o");
            command.arg(format!("{option}={prefix}{}", names.join(",")));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Session {
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub icon: crate::profile_icon::ProfileIcon,
    #[serde(default)]
    pub fixed_title: String,
    #[serde(default = "reconnect_default")]
    pub offer_reconnect: bool,
    #[serde(default)]
    pub startup_macro: Option<crate::macros::Startup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_id: Option<String>,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub key: String,
    #[serde(default)]
    pub certificate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_certificate: Option<String>,
    #[serde(default)]
    pub gssapi: bool,
    #[serde(default)]
    pub compression: bool,
    #[serde(default)]
    pub keepalive_seconds: u16,
    #[serde(default)]
    pub algorithms: Algorithms,
    #[serde(default)]
    pub file_proxy: Option<crate::ssh_proxy::Proxy>,
    #[serde(default)]
    pub terminal_proxy: bool,
    #[serde(default)]
    pub remote_command: String,
    #[serde(default)]
    pub remote_command_pty: bool,
    #[serde(default)]
    pub keep_remote_shell: bool,
    #[serde(default)]
    pub open_file_manager: bool,
    pub jump: String,
    pub x11: bool,
    /// Sign in with a key held by Pageant or the OpenSSH agent.
    /// The private key can stay on a PIV token such as a YubiKey.
    #[serde(default)]
    pub agent_key: bool,
    #[serde(default)]
    pub options: crate::ssh_options::Options,
    #[serde(default)]
    pub encoding: crate::text_codec::TextEncoding,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            icon: crate::profile_icon::ProfileIcon::default(),
            fixed_title: String::new(),
            offer_reconnect: true,
            startup_macro: None,
            shortcut_id: None,
            host: String::new(),
            user: String::new(),
            port: 22,
            key: String::new(),
            certificate: String::new(),
            vault_certificate: None,
            gssapi: false,
            compression: false,
            keepalive_seconds: 0,
            algorithms: Algorithms::default(),
            file_proxy: None,
            terminal_proxy: false,
            remote_command: String::new(),
            remote_command_pty: false,
            keep_remote_shell: false,
            open_file_manager: false,
            jump: String::new(),
            x11: false,
            agent_key: false,
            options: crate::ssh_options::Options::default(),
            encoding: crate::text_codec::TextEncoding::Utf8,
        }
    }
}

fn reconnect_default() -> bool {
    true
}

pub const DEFAULT_KEEPALIVE_SECONDS: u16 = 20;

impl Session {
    pub fn effective_keepalive_seconds(&self) -> u16 {
        if self.keepalive_seconds == 0 {
            DEFAULT_KEEPALIVE_SECONDS
        } else {
            self.keepalive_seconds
        }
    }

    pub fn apply_connection_defaults(&mut self) {
        if self.port == 0 {
            self.port = 22;
        }
        if self.options.term.trim().is_empty() {
            self.options.term = "xterm-256color".into();
        }
        if self.options.browser_port == Some(0) {
            self.options.browser_port = None;
        }
    }

    pub fn uses_openssh(&self) -> bool {
        // The built-in client signs a PIV token and also talks to Pageant.
        // System ssh.exe does neither, so this profile stays on libssh2.
        if self.agent_key {
            return false;
        }
        self.user.is_empty()
            || self.x11
            || self.gssapi
            || self.vault_certificate.is_some()
            || !self.certificate.is_empty()
            || self.terminal_proxy
            || self.algorithms != Algorithms::default()
            || self.options.client != crate::ssh_options::Client::Automatic
            || self.options.connect_method.is_openssh()
            || (cfg!(windows) && !self.options.windows_path)
    }

    pub fn can_auto_fallback_to_openssh(&self) -> bool {
        !self.agent_key
            && !self.user.is_empty()
            && !self.x11
            && !self.gssapi
            && self.vault_certificate.is_none()
            && self.certificate.is_empty()
            && self.file_proxy.is_none()
            && !self.terminal_proxy
            && self.jump.trim().is_empty()
            && self.algorithms == Algorithms::default()
            && self.options.client == crate::ssh_options::Client::Automatic
            && !crate::network_proxy::connection_enabled()
            && (!cfg!(windows) || self.options.windows_path)
    }

    pub fn separate_explorer(&self) -> bool {
        self.options.browser != crate::ssh_options::Browser::Disabled
            && self.explorer_port() != self.port
    }

    fn explorer_port(&self) -> u16 {
        self.options.browser_port.unwrap_or(self.port)
    }

    pub fn explorer_profile(&self) -> std::borrow::Cow<'_, Self> {
        let port = self.explorer_port();
        if port == self.port {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut profile = self.clone();
        profile.port = port;
        std::borrow::Cow::Owned(profile)
    }

    pub fn validate_file_proxy(&self) -> Result<()> {
        if let Some(proxy) = &self.file_proxy {
            proxy.validate()?;
        }
        Ok(())
    }

    pub fn remote_exec_command(&self) -> Result<Option<String>> {
        if self.remote_command.trim().is_empty() {
            return Ok(None);
        }
        if self.remote_command.contains('\0') {
            bail!(crate::i18n::text("msg.b160bf85a46b8fa0"));
        }
        if self.keep_remote_shell {
            let script = self.remote_command.replace('\'', "'\\''");
            Ok(Some(format!(
                r#"sh -c 'sh -c "$1"; exec "${{SHELL:-/bin/sh}}" -i' codebase '{script}'"#
            )))
        } else {
            Ok(Some(self.remote_command.clone()))
        }
    }

    pub fn command(&self) -> Result<CommandBuilder> {
        self.command_with_terminal_options(&[])
    }
    pub fn validate_command(&self) -> Result<()> {
        let mut profile = self.clone();
        profile.vault_certificate = None;
        let _ = profile.remote_exec_command()?;
        let mut options = Vec::new();
        let bare_host = profile
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&profile.host);
        if profile.terminal_proxy {
            let proxy = profile
                .file_proxy
                .as_ref()
                .context(crate::i18n::text("msg.569b6f3de8884745"))?;
            proxy.validate_command_option(bare_host, profile.port, &profile.jump)?;
            options.extend([
                "-o".into(),
                format!("HostName={bare_host}"),
                "-o".into(),
                "ProxyUseFdpass=no".into(),
            ]);
        } else {
            crate::network_proxy::validate_ssh_option(bare_host, profile.port, &profile.jump)?;
        }
        profile
            .command_base(&options, !profile.terminal_proxy)
            .map(|_| ())
    }
    pub fn command_with_terminal_options(&self, extra: &[String]) -> Result<CommandBuilder> {
        let remote = self.remote_exec_command()?;
        let mut options = extra.to_vec();
        if remote.is_none() || self.remote_command_pty || self.keep_remote_shell {
            options.push("-tt".into());
        }
        let mut command = self.command_with(&options)?;
        if let Some(remote) = remote {
            command.arg(remote);
        }
        Ok(command)
    }
    pub fn command_with(&self, options: &[String]) -> Result<CommandBuilder> {
        let mut options = options.to_vec();
        if self.terminal_proxy {
            let proxy = self
                .file_proxy
                .as_ref()
                .context(crate::i18n::text("msg.569b6f3de8884745"))?;
            let host = self
                .host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'))
                .unwrap_or(&self.host);
            options.extend([
                "-o".into(),
                proxy.command_option(host, self.port, &self.jump)?,
                "-o".into(),
                format!("HostName={host}"),
                "-o".into(),
                "ProxyUseFdpass=no".into(),
            ]);
        }
        let mut used_global_proxy = false;
        let mut proxy_env = CommandBuilder::new("ssh");
        if !self.terminal_proxy {
            let bare_host = self
                .host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'))
                .unwrap_or(&self.host);
            if let Some(option) = crate::network_proxy::ssh_option(
                &mut proxy_env,
                bare_host,
                self.port,
                &self.jump,
            )? {
                used_global_proxy = true;
                options.extend(["-o".into(), option]);
            }
        }
        let mut command = self.command_base(
            &options,
            !self.terminal_proxy && !used_global_proxy,
        )?;
        if !self.terminal_proxy {
            if used_global_proxy {
                command.env_remove("QZARTEC_PROXY_PASSWORD");
                command.env_remove("QZARTEC_PROXY_ROUTE");
                command.env_remove("QZARTEC_PROXY_HOPS");
                command.env_remove("QZARTEC_PROXY_TARGET");
            } else {
                for key in ["QZARTEC_PROXY_ROUTE", "QZARTEC_PROXY_PASSWORD"] {
                    if let Some(value) = proxy_env.get_env(key) {
                        command.env(key, value);
                    }
                }
            }
        }
        Ok(command)
    }

    pub fn validate_endpoint(&self) -> Result<()> {
        crate::session_catalog::validate_host_endpoint(&self.host)?;
        if self.port == 0 {
            bail!(crate::i18n::text("msg.2af34bb75ec9e63f"));
        }
        Ok(())
    }

    fn command_base(&self, options: &[String], use_native_jump: bool) -> Result<CommandBuilder> {
        self.validate_endpoint()?;
        crate::session_catalog::validate_user(&self.user)?;
        crate::session_catalog::validate_jump(&self.jump)?;
        crate::session_catalog::validate_key(&self.key)?;
        self.options.validate()?;
        if self.vault_certificate.is_some() {
            bail!(crate::i18n::text("msg.909f7edeecda4263"));
        }
        if self.certificate.chars().any(char::is_control) {
            bail!(crate::i18n::text("msg.d022ad3874509767"));
        }
        let mut command = CommandBuilder::new("ssh");
        #[cfg(windows)]
        if !self.options.windows_path {
            let system = std::env::var_os("SystemRoot")
                .context(crate::i18n::text("msg.644f4d2ba1a84302"))?;
            let system = std::path::PathBuf::from(system);
            let system32 = system.join("System32");
            let openssh = system32.join("OpenSSH");
            command = CommandBuilder::new(openssh.join("ssh.exe"));
            command.env("PATH", std::env::join_paths([openssh, system32, system])?);
        }
        command.args(["-p", &self.port.to_string()]);
        if !self.user.is_empty() {
            command.args(["-l", &self.user]);
        }
        if let Some(key) = self.openssh_identity_file() {
            command.args(["-i", key]);
        }
        if use_native_jump && !self.jump.is_empty() {
            command.args(["-J", &self.jump]);
        }
        if self.x11 {
            command.arg("-X");
        } else {
            command.arg("-x");
        }
        let has_flag = |flag: &str| options.iter().any(|arg| arg == flag);
        match self.options.connect_method {
            crate::ssh_options::ConnectMethod::OpenSshBypassVpn => {
                if !has_flag("-4") {
                    command.arg("-4");
                }
                if !has_flag("-b") {
                    if let Some(local_ip) = crate::ssh_connect::primary_physical_ipv4() {
                        command.args(["-b", &local_ip.to_string()]);
                    }
                }
                #[cfg(target_os = "linux")]
                if !has_flag("-B") {
                    if let Some(iface) = crate::ssh_connect::primary_physical_interface() {
                        command.args(["-B", &iface]);
                    }
                }
            }
            crate::ssh_options::ConnectMethod::DirectIpv4 => {
                if !has_flag("-4") {
                    command.arg("-4");
                }
            }
            _ => {}
        }
        command.args(options);
        if !self.certificate.is_empty() {
            let path = self.certificate.replace('\\', "\\\\").replace('"', "\\\"");
            command.arg("-o");
            command.arg(format!("CertificateFile=\"{path}\""));
        }
        if self.compression {
            command.arg("-C");
        } else {
            command.args(["-o", "Compression=no"]);
        }
        if self.gssapi {
            command.args(["-o", "GSSAPIAuthentication=yes", "-o", "GSSAPIDelegateCredentials=no"]);
        }
        if self.options.client == crate::ssh_options::Client::InteractiveFirst {
            let order = if self.gssapi {
                "PreferredAuthentications=keyboard-interactive,gssapi-with-mic,publickey,password"
            } else {
                "PreferredAuthentications=keyboard-interactive,publickey,password"
            };
            command.args(["-o", "BatchMode=no", "-o", "KbdInteractiveAuthentication=yes", "-o", order]);
        } else if self.gssapi {
            command.args(["-o", "BatchMode=no", "-o", "PreferredAuthentications=gssapi-with-mic,publickey,keyboard-interactive,password"]);
        }
        let has_option = |prefix: &str| {
            options.iter().any(|arg| {
                arg.as_bytes()
                    .get(..prefix.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
            })
        };
        let keepalive = self.effective_keepalive_seconds();
        if !has_option("ServerAliveInterval=") {
            command.arg("-o");
            command.arg(format!("ServerAliveInterval={keepalive}"));
        }
        if !has_option("ServerAliveCountMax=") {
            command.args(["-o", "ServerAliveCountMax=3"]);
        }
        if !has_option("TCPKeepAlive=") {
            command.args(["-o", "TCPKeepAlive=yes"]);
        }
        if !has_option("ConnectTimeout=") {
            command.args(["-o", "ConnectTimeout=10"]);
        }
        self.algorithms.append_to(&mut command)?;
        command.arg("--");
        command.arg(self.host.trim().trim_matches(['[', ']']));
        command.env("TERM", &self.options.term);
        Ok(command)
    }

    /// Identity file passed to OpenSSH. A YubiKey or other agent key is not a file:
    /// passing `-i` would skip the agent and ask for a key that is not on disk.
    pub(crate) fn openssh_identity_file(&self) -> Option<&str> {
        if self.agent_key || self.key.is_empty() {
            None
        } else {
            Some(self.key.as_str())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Session;

    fn profile(agent_key: bool) -> Session {
        Session {
            host: "example.com".into(),
            user: "user".into(),
            port: 22,
            key: "id_ed25519".into(),
            agent_key,
            ..Session::default()
        }
    }

    #[test]
    fn yubikey_agent_does_not_pass_an_identity_file() {
        assert!(profile(true).openssh_identity_file().is_none());
        assert_eq!(profile(false).openssh_identity_file(), Some("id_ed25519"));
    }

    #[test]
    fn yubikey_profile_stays_on_the_builtin_client() {
        let mut session = profile(true);
        session.user.clear();
        assert!(!session.uses_openssh());
        assert!(!session.can_auto_fallback_to_openssh());
    }
}

pub fn load() -> Result<Vec<Session>> {
    crate::storage::load("sessions.json")
}

pub(crate) fn clear_vault_certificate_references(profiles: &mut [Session], removed: &[String]) {
    for profile in profiles {
        if profile.vault_certificate.as_ref().is_some_and(|id| removed.contains(id)) {
            profile.vault_certificate = None;
        }
    }
}

fn lock_saved_profiles() -> Result<std::fs::File> {
    let path = crate::storage::path("sessions.lock")?;
    std::fs::create_dir_all(
        path.parent()
            .context(crate::i18n::text("msg.a47b52aff8799e8e"))?,
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))?;
    Ok(lock)
}

pub(crate) fn with_locked_profiles<T>(operation: impl FnOnce(&[Session]) -> Result<T>) -> Result<T> {
    let _lock = lock_saved_profiles()?;
    operation(&load()?)
}

pub fn save(current: &[Session], sessions: &[Session]) -> Result<()> {
    let _lock = lock_saved_profiles()?;
    if load()? != current {
        bail!(crate::i18n::text("msg.f52d0530446cda13"));
    }
    crate::storage::save("sessions.json", sessions)
}


