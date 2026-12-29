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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub logging: crate::terminal_log::SessionLogConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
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
    #[serde(default)]
    pub options: crate::ssh_options::Options,
    #[serde(default)]
    pub encoding: crate::text_codec::TextEncoding,
    #[serde(default)]
    pub tmux_auto_attach: bool,
    #[serde(default)]
    pub tmux_session_name: String,
    #[serde(default)]
    pub bind_interface: String,
    #[serde(default)]
    pub port_forwards: Vec<crate::ssh_port_forward::PortForwardRule>,
    #[serde(default)]
    pub totp_enabled: bool,
    #[serde(default)]
    pub totp_algorithm: crate::ssh_totp::TotpAlgorithm,
    #[serde(default = "totp_digits_default")]
    pub totp_digits: u32,
    #[serde(default = "totp_period_default")]
    pub totp_period: u64,
    #[serde(default)]
    pub forward_agent: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefer_agent: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub piv_smartcard: bool,
    #[serde(default, skip_serializing_if = "crate::piv_ssh::PivSlot::is_auto")]
    pub piv_slot: crate::piv_ssh::PivSlot,
}

impl std::hash::Hash for Session {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let Self {
            name,
            group,
            environment,
            logging,
            credential_id,
            icon,
            fixed_title,
            offer_reconnect,
            startup_macro,
            shortcut_id,
            host,
            user,
            port,
            key,
            certificate,
            vault_certificate,
            gssapi,
            compression,
            keepalive_seconds,
            algorithms,
            file_proxy,
            terminal_proxy,
            remote_command,
            remote_command_pty,
            keep_remote_shell,
            open_file_manager,
            jump,
            x11,
            options,
            encoding,
            tmux_auto_attach,
            tmux_session_name,
            bind_interface,
            port_forwards,
            totp_enabled,
            totp_algorithm,
            totp_digits,
            totp_period,
            forward_agent,
            prefer_agent,
            piv_smartcard,
            piv_slot,
        } = self;
        name.hash(state);
        group.hash(state);
        environment.hash(state);
        logging.hash(state);
        credential_id.hash(state);
        icon.hash(state);
        fixed_title.hash(state);
        offer_reconnect.hash(state);
        startup_macro.hash(state);
        shortcut_id.hash(state);
        host.hash(state);
        user.hash(state);
        port.hash(state);
        key.hash(state);
        certificate.hash(state);
        vault_certificate.hash(state);
        gssapi.hash(state);
        compression.hash(state);
        keepalive_seconds.hash(state);
        algorithms.hash(state);
        file_proxy.hash(state);
        terminal_proxy.hash(state);
        remote_command.hash(state);
        remote_command_pty.hash(state);
        keep_remote_shell.hash(state);
        open_file_manager.hash(state);
        jump.hash(state);
        x11.hash(state);
        options.hash(state);
        encoding.hash(state);
        tmux_auto_attach.hash(state);
        tmux_session_name.hash(state);
        bind_interface.hash(state);
        port_forwards.len().hash(state);
        for rule in port_forwards {
            rule.id.hash(state);
            let kind_tag: u8 = match rule.kind {
                crate::ssh_port_forward::ForwardKind::Local => 0,
                crate::ssh_port_forward::ForwardKind::Remote => 1,
                crate::ssh_port_forward::ForwardKind::DynamicMulti => 2,
            };
            kind_tag.hash(state);
            rule.bind_addr.hash(state);
            rule.local_port.hash(state);
            rule.remote_host.hash(state);
            rule.remote_port.hash(state);
            rule.dual_stack_loopback.hash(state);
            rule.auto_start.hash(state);
            rule.allow_lan_bind.hash(state);
        }
        totp_enabled.hash(state);
        totp_algorithm.hash(state);
        totp_digits.hash(state);
        totp_period.hash(state);
        forward_agent.hash(state);
        prefer_agent.hash(state);
        piv_smartcard.hash(state);
        piv_slot.hash(state);
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("name", &self.name)
            .field("group", &self.group)
            .field("environment", &self.environment)
            .field("host", &self.host)
            .field("user", &self.user)
            .field("port", &self.port)
            .field("jump", &self.jump)
            .finish()
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            environment: String::new(),
            logging: crate::terminal_log::SessionLogConfig::default(),
            credential_id: None,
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
            options: crate::ssh_options::Options::default(),
            encoding: crate::text_codec::TextEncoding::Utf8,
            tmux_auto_attach: false,
            tmux_session_name: String::new(),
            bind_interface: String::new(),
            port_forwards: Vec::new(),
            totp_enabled: false,
            totp_algorithm: crate::ssh_totp::TotpAlgorithm::Sha1,
            totp_digits: totp_digits_default(),
            totp_period: totp_period_default(),
            forward_agent: false,
            prefer_agent: false,
            piv_smartcard: false,
            piv_slot: crate::piv_ssh::PivSlot::Auto,
        }
    }
}

fn reconnect_default() -> bool {
    true
}

fn totp_digits_default() -> u32 {
    6
}

fn totp_period_default() -> u64 {
    30
}

fn format_openssh_host_spec(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !(trimmed.starts_with('[') && trimmed.ends_with(']')) {
        format!("[{trimmed}]")
    } else {
        trimmed.to_owned()
    }
}

fn openssh_port_forward_args(
    rule: &crate::ssh_port_forward::PortForwardRule,
) -> Result<(&'static str, String)> {
    crate::ssh_port_forward::validate_rule(rule)?;
    let bind = rule.bind_addr.trim();
    let bind_prefix = if bind.is_empty() {
        String::new()
    } else {
        format!("{}:", format_openssh_host_spec(bind))
    };
    match rule.kind {
        crate::ssh_port_forward::ForwardKind::Local => {
            let remote = format_openssh_host_spec(&rule.remote_host);
            Ok((
                "-L",
                format!("{bind_prefix}{}:{remote}:{}", rule.local_port, rule.remote_port),
            ))
        }
        crate::ssh_port_forward::ForwardKind::Remote => {
            let remote = format_openssh_host_spec(&rule.remote_host);
            Ok((
                "-R",
                format!("{bind_prefix}{}:{remote}:{}", rule.local_port, rule.remote_port),
            ))
        }
        crate::ssh_port_forward::ForwardKind::DynamicMulti => {
            Ok(("-D", format!("{bind_prefix}{}", rule.local_port)))
        }
    }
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
        !self.user.is_empty()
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
            && !crate::sftp::is_ppk_key_path(&self.key)
            && (self.bind_interface.trim().is_empty() || self.openssh_bind_argument().is_ok())
            && (!cfg!(windows) || self.options.windows_path)
    }

    pub fn separate_explorer(&self) -> bool {
        self.options.sftp_browser_enabled() && self.explorer_port() != self.port
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn totp_config(&self) -> crate::ssh_totp::TotpConfig {
        crate::ssh_totp::TotpConfig {
            algorithm: self.totp_algorithm,
            digits: self.totp_digits,
            period: self.totp_period,
            step_offset: 0,
        }
        .normalized()
    }

    pub fn is_tmux_active_for_prod(&self, is_prod: bool) -> bool {
        self.tmux_auto_attach && !is_prod && self.remote_command.trim().is_empty()
    }

    fn openssh_bind_argument(&self) -> Result<Option<(&'static str, String)>> {
        let bind_nic = self.bind_interface.trim();
        if bind_nic.is_empty() {
            return Ok(None);
        }
        if bind_nic.starts_with('-')
            || bind_nic
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            bail!(crate::i18n::text("msg.f6b56494a399565a"));
        }
        let bare = bind_nic
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(bind_nic);
        if bare.parse::<std::net::IpAddr>().is_ok() {
            return Ok(Some(("-b", bare.to_owned())));
        }
        #[cfg(target_os = "linux")]
        {
            Ok(Some(("-B", bind_nic.to_owned())))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let resolved = crate::ssh_connect::resolve_bind_ip_for_openssh(bind_nic)?;
            Ok(Some(("-b", resolved.to_string())))
        }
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
        self.remote_exec_command_with_registry(None)
    }

    pub fn remote_exec_command_with_registry(
        &self,
        registry: Option<&crate::env_labels::Registry>,
    ) -> Result<Option<String>> {
        if self.remote_command.trim().is_empty() {
            if self.tmux_auto_attach {
                let target_name = if self.tmux_session_name.trim().is_empty() {
                    "main"
                } else {
                    self.tmux_session_name.trim()
                };
                return crate::tmux_session::build_tmux_attach_command_for_environment(
                    target_name,
                    &self.environment,
                    registry,
                );
            }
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
            proxy.validate_command_option_for_session(&profile, &profile.jump)?;
            options.extend([
                "-o".into(),
                format!("HostName={bare_host}"),
                "-o".into(),
                "ProxyUseFdpass=no".into(),
            ]);
        } else {
            crate::network_proxy::validate_ssh_option_for_session(&profile)?;
        }
        profile
            .command_base(&options, !profile.terminal_proxy)
            .map(|_| ())
    }
    
    pub fn command_with_terminal_options_and_registry(
        &self,
        extra: &[String],
        registry: Option<&crate::env_labels::Registry>,
        forward_agent_prod_confirmed: bool,
    ) -> Result<CommandBuilder> {
        let is_prod = crate::env_labels::is_prod_environment(&self.environment, registry);
        let tmux_active = self.is_tmux_active_for_prod(is_prod);
        let remote = self.remote_exec_command_with_registry(registry)?;
        let mut options = extra.to_vec();
        if remote.is_none() || self.remote_command_pty || self.keep_remote_shell || tmux_active {
            options.push("-tt".into());
        }
        let has_forward_agent = options.iter().any(|arg| {
            arg == "-A"
                || arg
                    .as_bytes()
                    .get(..13)
                    .is_some_and(|head| head.eq_ignore_ascii_case(b"ForwardAgent="))
        });
        if !has_forward_agent {
            let decision = crate::ssh_agent::evaluate_forward_agent_with_registry(
                self.forward_agent,
                crate::ssh_agent::ForwardAgentTarget::EndHostShell,
                &self.environment,
                registry,
            );
            for arg in crate::ssh_agent::forward_agent_openssh_args(
                decision,
                forward_agent_prod_confirmed,
            ) {
                options.push((*arg).to_owned());
            }
        }
        let mut command = self.command_with(&options)?;
        if let Some(remote) = remote {
            command.arg(remote);
        }
        Ok(command)
    }
    pub fn command_with(&self, options: &[String]) -> Result<CommandBuilder> {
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
        let mut options = options.to_vec();
        let mut proxy_option_created: Option<String> = None;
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
            let proxy_opt = proxy.command_option_for_session(self, &self.jump)?;
            proxy_option_created = Some(proxy_opt.clone());
            options.extend([
                "-o".into(),
                proxy_opt,
                "-o".into(),
                format!("HostName={host}"),
                "-o".into(),
                "ProxyUseFdpass=no".into(),
            ]);
        }
        let mut used_global_proxy = false;
        let mut proxy_env = CommandBuilder::new("ssh");
        if !self.terminal_proxy {
            if let Some(option) = crate::network_proxy::ssh_option_for_session(
                &mut proxy_env,
                self,
            )? {
                used_global_proxy = true;
                proxy_option_created = Some(option.clone());
                options.extend(["-o".into(), option]);
            }
        }
        let mut command = match self.command_base(
            &options,
            !self.terminal_proxy && !used_global_proxy,
        ) {
            Ok(command) => command,
            Err(error) => {
                if let Some(opt) = proxy_option_created.as_deref() {
                    crate::network_proxy::cleanup_proxy_option_file(opt);
                }
                return Err(error);
            }
        };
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
        if !self.key.is_empty() {
            command.args(["-i", &self.key]);
        }
        if use_native_jump && !self.jump.is_empty() {
            command.args(["-J", &self.jump]);
        }
        if self.x11 {
            command.arg("-X");
            #[cfg(windows)]
            if let Some(xauth) = crate::x11_nested::find_xauth() {
                let escaped = xauth
                    .to_string_lossy()
                    .replace('\\', "/")
                    .replace('%', "%%");
                command.args(["-o", &format!("XAuthLocation=\"{escaped}\"")]);
            }
        } else {
            command.arg("-x");
        }
        let has_flag = |flag: &str| options.iter().any(|arg| arg == flag);
        if let Some((flag, value)) = self.openssh_bind_argument()? {
            if !has_flag(flag) {
                command.args([flag, &value]);
            }
        }
        for rule in self.port_forwards.iter().filter(|rule| rule.auto_start) {
            let (flag, spec) = openssh_port_forward_args(rule)?;
            command.args([flag, &spec]);
        }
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
        if !has_flag("-A") && !has_option("ForwardAgent=") {
            command.args(["-o", "ForwardAgent=no"]);
        }
        self.algorithms.append_to(&mut command)?;
        command.arg("--");
        command.arg(self.host.trim().trim_matches(['[', ']']));
        command.env("TERM", &self.options.term);
        Ok(command)
    }

    pub fn to_openssh_command_line(&self) -> String {
        fn escape_shell_arg(value: &str) -> String {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return "''".to_owned();
            }
            if !trimmed.starts_with('-')
                && trimmed.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || b"-_./:@+,~=".contains(&byte)
                })
            {
                trimmed.to_owned()
            } else {
                format!("'{}'", trimmed.replace('\'', "'\\''"))
            }
        }
        let mut parts = vec!["ssh".to_owned()];
        if self.port != 0 && self.port != 22 {
            parts.push("-p".to_owned());
            parts.push(self.port.to_string());
        }
        let jump = self.jump.trim();
        if !jump.is_empty() {
            parts.push("-J".to_owned());
            parts.push(escape_shell_arg(jump));
        }
        let key = self.key.trim();
        if !key.is_empty() {
            parts.push("-i".to_owned());
            parts.push(escape_shell_arg(key));
        }
        let host = self.host.trim().trim_matches(['[', ']']);
        let user = self.user.trim();
        let target = if user.is_empty() {
            host.to_owned()
        } else {
            format!("{user}@{host}")
        };
        if !target.is_empty() {
            parts.push("--".to_owned());
            parts.push(escape_shell_arg(&target));
        }
        parts.join(" ")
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
    let lock = crate::storage::retry_fs_sharing(|| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
    })?;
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

pub fn save_in_dir(dir: &std::path::Path, current: &[Session], sessions: &[Session]) -> Result<()> {
    let lock_path = dir.join("sessions.json.lock");
    let lock = crate::storage::open_lock_file(&lock_path)?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let path = dir.join("sessions.json");
    let on_disk: Vec<Session> = match crate::storage::read_profile_bytes(&path)? {
        Some(bytes) => serde_json::from_slice(&bytes)?,
        None => Vec::new(),
    };
    if on_disk != current {
        bail!(crate::i18n::text("msg.f52d0530446cda13"));
    }
    let bytes = serde_json::to_vec_pretty(sessions)?;
    let _ = crate::storage::save_valid_json_backup(&path);
    crate::storage::write_atomic(&path, &bytes, false, || Ok(()))
}


