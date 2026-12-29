use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

#[derive(Debug)]
enum ProxyFailure {
    Phrase(&'static str),
    Http(u16),
    Socks4(u8),
    Socks5(u8),
}
impl std::fmt::Display for ProxyFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Http(status) => crate::tr_format!("msg.b75819e4f9194f6d", status = status),
            Self::Socks4(code) => crate::tr_format!("msg.343906a54db35445", code),
            Self::Socks5(code) => crate::tr_format!("msg.65bc4bddb5522387", code),
        };
        f.write_str(&text)
    }
}
impl std::error::Error for ProxyFailure {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Http,
    Socks4,
    Socks4a,
    Socks5,
    Telnet,
    LocalCommand,
    SshForward,
    SshCommand,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP CONNECT",
            Self::Socks4 => "SOCKS4",
            Self::Socks4a => "SOCKS4a",
            Self::Socks5 => "SOCKS5",
            Self::Telnet => crate::i18n::text("msg.8aa009e27a3a066f"),
            Self::LocalCommand => crate::i18n::text("msg.0fb4af6638dd3b77"),
            Self::SshForward => crate::i18n::text("msg.62a654113992a533"),
            Self::SshCommand => crate::i18n::text("msg.501873de2152bc7e"),
        }
    }
    pub fn is_ssh(self) -> bool {
        matches!(self, Self::SshForward | Self::SshCommand)
    }
    pub fn uses_stdio(self) -> bool {
        self == Self::LocalCommand || self.is_ssh()
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Proxy {
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default)]
    pub ssh_key: String,
    #[serde(default)]
    pub ssh_command: String,
    #[serde(default = "default_telnet_command")]
    pub telnet_command: String,
    #[serde(default)]
    pub username: String,
}

fn default_telnet_command() -> String {
    r"connect %h %p\r\n".into()
}

impl Default for Proxy {
    fn default() -> Self {
        Self {
            kind: Kind::Http,
            host: String::new(),
            port: 8080,
            program: String::new(),
            arguments: Vec::new(),
            ssh_user: String::new(),
            ssh_key: String::new(),
            ssh_command: String::new(),
            telnet_command: default_telnet_command(),
            username: String::new(),
        }
    }
}

impl Proxy {
    pub fn validate(&self) -> Result<()> {
        if self.kind == Kind::LocalCommand {
            ensure!(
                !self.program.trim().is_empty()
                    && self.program.len() <= 4096
                    && !self.program.chars().any(char::is_control),
                ProxyFailure::Phrase("msg.5951589e0e2b359b")
            );
            ensure!(
                self.arguments.len() <= 64
                    && self.arguments.iter().map(String::len).sum::<usize>() <= 16_384,
                ProxyFailure::Phrase("msg.ac555e68905bf6f2")
            );
            for argument in &self.arguments {
                ensure!(
                    !argument.contains('\0'),
                    ProxyFailure::Phrase("msg.eafc7ee245a82356")
                );
                expand_argument(argument, "example.invalid", 22)?;
            }
            return Ok(());
        }
        validate_host(&self.host).context(ProxyFailure::Phrase("msg.e31b36a585be3873"))?;
        ensure!(self.port > 0, ProxyFailure::Phrase("msg.a23dccbda3f3c388"));
        if self.kind == Kind::Telnet {
            ensure!(
                !self.telnet_command.is_empty()
                    && self.telnet_command.len() <= 4096
                    && !self.telnet_command.contains('\0'),
                ProxyFailure::Phrase("msg.30ba567bfd2bb001")
            );
            render_telnet_command(&self.telnet_command, "example.invalid", 22)?;
        }
        if self.kind.is_ssh() {
            ensure!(
                !self.ssh_user.is_empty()
                    && self.ssh_user.len() <= 256
                    && !self
                        .ssh_user
                        .chars()
                        .any(|ch| ch.is_control() || ch.is_whitespace()),
                ProxyFailure::Phrase("msg.8b4e4a743011f799")
            );
            ensure!(
                self.ssh_key.len() <= 4096 && !self.ssh_key.chars().any(char::is_control),
                ProxyFailure::Phrase("msg.0ed5bd8dcd67e24e")
            );
            if self.kind == Kind::SshCommand {
                ensure!(
                    !self.ssh_command.trim().is_empty()
                        && self.ssh_command.len() <= 8192
                        && !self.ssh_command.contains('\0'),
                    ProxyFailure::Phrase("msg.6834f1b0235dfe7f")
                );
                expand_argument(&self.ssh_command, "example.invalid", 22)?;
            }
        }
        Ok(())
    }

    pub fn negotiate(&self, stream: &mut TcpStream, host: &str, port: u16) -> Result<()> {
        self.negotiate_with_credentials(stream, host, port, None)
    }

    pub fn negotiate_with_credentials(
        &self,
        stream: &mut TcpStream,
        host: &str,
        port: u16,
        password: Option<&str>,
    ) -> Result<()> {
        let host = validate_host(host).context(ProxyFailure::Phrase("msg.a64717deecaf0021"))?;
        let mut io = ProxyIo {
            stream,
            deadline: Instant::now() + Duration::from_secs(10),
        };
        let auth = (!self.username.is_empty()).then(|| (self.username.as_str(), password.unwrap_or("")));
        match self.kind {
            Kind::Http => http_connect(&mut io, host, port, auth)?,
            Kind::Socks4 => socks4_connect(&mut io, host, port, false)?,
            Kind::Socks4a => socks4_connect(&mut io, host, port, true)?,
            Kind::Socks5 => socks5_connect(&mut io, host, port, auth)?,
            Kind::Telnet => {
                let command = render_telnet_command(&self.telnet_command, host, port)?;
                io.write_all(&command)
                    .context(ProxyFailure::Phrase("msg.a5a99a046d033707"))?;
                io.flush()?;
            }
            Kind::LocalCommand | Kind::SshForward | Kind::SshCommand => {
                bail!(ProxyFailure::Phrase("msg.dbb76b79c7910539"))
            }
        }
        io.stream.set_read_timeout(None)?;
        io.stream.set_write_timeout(None)?;
        Ok(())
    }

    pub fn gateway(&self) -> Result<crate::session::Session> {
        self.validate()?;
        ensure!(
            self.kind.is_ssh(),
            ProxyFailure::Phrase("msg.63caeb730c2ade08")
        );
        Ok(crate::session::Session {
            name: crate::i18n::text("msg.d55ea10005abecd9").into(),
            host: self.host.clone(),
            port: self.port,
            user: self.ssh_user.clone(),
            key: self.ssh_key.clone(),
            ..Default::default()
        })
    }

    pub fn remote_command(&self, host: &str, port: u16) -> Result<String> {
        self.validate()?;
        ensure!(
            self.kind == Kind::SshCommand && port > 0,
            ProxyFailure::Phrase("msg.bc057e4d5302459c")
        );
        expand_argument(&self.ssh_command, validate_host(host)?, port)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn stdio_command(&self, host: &str, port: u16) -> Result<std::process::Command> {
        self.stdio_command_with_ssh_options(host, port, &[])
    }

    fn stdio_command_with_ssh_options(
        &self,
        host: &str,
        port: u16,
        extra_ssh_options: &[&str],
    ) -> Result<std::process::Command> {
        if self.kind == Kind::LocalCommand {
            return self.local_command(host, port);
        }
        self.validate()?;
        ensure!(
            self.kind.is_ssh() && port > 0,
            ProxyFailure::Phrase("msg.0e1b0e61e8b974ea")
        );
        let target = validate_host(host)?;
        let gateway = validate_host(&self.host)?;
        let mut command = std::process::Command::new("ssh");
        command.args([
            "-T",
            "-p",
            &self.port.to_string(),
            "-l",
            &self.ssh_user,
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "TCPKeepAlive=yes",
        ]);
        if !self.ssh_key.is_empty() {
            command
                .arg("-i")
                .arg(crate::ssh_session_info::expand_user_path(&self.ssh_key));
        }
        command.arg("-o").arg(format!("HostName={gateway}"));
        if self.kind == Kind::SshForward {
            let destination = if target.contains(':') {
                format!("[{target}]:{port}")
            } else {
                format!("{target}:{port}")
            };
            command.args(["-W", &destination]);
        }
        if !extra_ssh_options.is_empty() {
            command.args(extra_ssh_options);
        }
        command.arg("--").arg(gateway);
        if self.kind == Kind::SshCommand {
            command.arg(self.remote_command(host, port)?);
        }
        Ok(command)
    }

    pub fn local_command(&self, host: &str, port: u16) -> Result<std::process::Command> {
        self.validate()?;
        ensure!(
            self.kind == Kind::LocalCommand,
            ProxyFailure::Phrase("msg.ed7ec7ac300508ad")
        );
        let host = validate_host(host)?;
        ensure!(port > 0, ProxyFailure::Phrase("msg.46156fd2c46f89f0"));
        let mut command = std::process::Command::new(&self.program);
        for argument in &self.arguments {
            command.arg(expand_argument(argument, host, port)?);
        }
        Ok(command)
    }

    #[allow(dead_code)]
    pub fn validate_command_option(&self, host: &str, port: u16, jump: &str) -> Result<()> {
        let target = crate::session::Session {
            host: host.into(),
            port,
            ..Default::default()
        };
        self.validate_command_option_for_session(&target, jump)
    }

    pub fn validate_command_option_for_session(
        &self,
        target: &crate::session::Session,
        jump: &str,
    ) -> Result<()> {
        let hops = crate::sftp::jump::parse_for_target(jump, target)?
            .into_iter()
            .map(|profile| Hop {
                host: profile.host,
                port: profile.port,
                user: profile.user,
            })
            .collect();
        let route = Route {
            proxy: self.clone(),
            host: target.host.clone(),
            port: target.port,
            hops,
            global_proxy: None,
            proxy_password: None,
        };
        route.validate()?;
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_str()
            .context(ProxyFailure::Phrase("msg.cc53cf0e3942ef40"))?;
        let _ = crate::network_proxy::quote_proxy_command_arg(executable)?;
        let encoded = Zeroizing::new(serde_json::to_vec(&route)?);
        ensure!(
            encoded.len() <= 64 * 1024,
            ProxyFailure::Phrase("msg.a0052d785f95f248")
        );
        Ok(())
    }

    pub fn command_option(&self, host: &str, port: u16, jump: &str) -> Result<String> {
        let target = crate::session::Session {
            host: host.into(),
            port,
            ..Default::default()
        };
        self.command_option_for_session(&target, jump)
    }

    pub fn command_option_for_session(
        &self,
        target: &crate::session::Session,
        jump: &str,
    ) -> Result<String> {
        self.command_option_for_session_with_password(target, jump, None)
    }

    pub fn command_option_for_session_with_password(
        &self,
        target: &crate::session::Session,
        jump: &str,
        proxy_password: Option<&str>,
    ) -> Result<String> {
        let hops = crate::sftp::jump::parse_for_target(jump, target)?
            .into_iter()
            .map(|profile| Hop {
                host: profile.host,
                port: profile.port,
                user: profile.user,
            })
            .collect();
        let global_proxy = if self.kind != Kind::LocalCommand {
            let gateway_host = self.host.trim().trim_matches(['[', ']']);
            crate::network_proxy::current_connection_route()?.and_then(|(route, password)| {
                if route.bypasses(gateway_host) {
                    None
                } else {
                    Some(GlobalProxy {
                        route,
                        password: password.as_str().to_owned(),
                    })
                }
            })
        } else {
            None
        };
        let route = Route {
            proxy: self.clone(),
            host: target.host.clone(),
            port: target.port,
            hops,
            global_proxy,
            proxy_password: proxy_password.filter(|p| !p.is_empty()).map(str::to_owned),
        };
        route.validate()?;
        route.command_option()
    }
}

pub(crate) struct TempRouteFile {
    path: Option<std::path::PathBuf>,
}

impl TempRouteFile {
    pub(crate) fn new(path: std::path::PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(crate) fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn disarm(&mut self) -> Option<std::path::PathBuf> {
        self.path.take()
    }
}

impl Drop for TempRouteFile {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            wipe_and_remove_temp_file(&path);
        }
    }
}

fn wipe_and_remove_temp_file(path: &std::path::Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        let len = meta.len().min(64 * 1024) as usize;
        if len > 0 {
            if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(path) {
                let zeros = vec![0u8; len];
                let _ = file.write_all(&zeros);
                let _ = file.flush();
            }
        }
    }
    let _ = std::fs::remove_file(path);
}

#[derive(Serialize, Deserialize)]
struct GlobalProxy {
    route: crate::network_proxy::Route,
    password: String,
}

impl Drop for GlobalProxy {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
struct Hop {
    host: String,
    port: u16,
    user: String,
}

#[derive(Serialize, Deserialize)]
struct Route {
    proxy: Proxy,
    host: String,
    port: u16,
    hops: Vec<Hop>,
    #[serde(default)]
    global_proxy: Option<GlobalProxy>,
    #[serde(default)]
    proxy_password: Option<String>,
}

impl Drop for Route {
    fn drop(&mut self) {
        if let Some(pw) = self.proxy_password.as_mut() {
            pw.zeroize();
        }
    }
}

impl Route {
    fn validate(&self) -> Result<()> {
        self.proxy.validate()?;
        validate_host(&self.host)?;
        ensure!(
            self.port > 0 && self.hops.len() <= 8,
            ProxyFailure::Phrase("msg.9ed3f537aa9fb916")
        );
        for hop in &self.hops {
            validate_host(&hop.host)?;
            ensure!(
                hop.port > 0
                    && !hop.user.is_empty()
                    && !hop
                        .user
                        .chars()
                        .any(|ch| ch.is_control() || ch.is_whitespace()),
                ProxyFailure::Phrase("msg.49f44840d575c997")
            );
        }
        Ok(())
    }

    fn command_option_with_guard(&self) -> Result<(String, TempRouteFile)> {
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_str()
            .context(ProxyFailure::Phrase("msg.cc53cf0e3942ef40"))?;
        let executable = crate::network_proxy::quote_proxy_command_arg(executable)?;
        let encoded = Zeroizing::new(serde_json::to_vec(self)?);
        ensure!(
            encoded.len() <= 64 * 1024,
            ProxyFailure::Phrase("msg.a0052d785f95f248")
        );
        let payload_path =
            crate::network_proxy::write_one_time_secret_file("qzartec-ssh-proxy", &encoded)?;
        let guard = TempRouteFile::new(payload_path);
        let payload_str = guard
            .path()
            .and_then(std::path::Path::to_str)
            .context(ProxyFailure::Phrase("msg.cc53cf0e3942ef40"))?;
        let quoted_path = crate::network_proxy::quote_proxy_command_arg(payload_str)?;
        Ok((
            format!("ProxyCommand={executable} --ssh-proxy-stdio {quoted_path}"),
            guard,
        ))
    }

    fn command_option(&self) -> Result<String> {
        let (option, mut guard) = self.command_option_with_guard()?;
        if let Some(path) = guard.disarm() {
            let _ = std::thread::Builder::new()
                .name("quasar-proxy-temp-gc".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_secs(30));
                    wipe_and_remove_temp_file(&path);
                });
        }
        Ok(option)
    }

    fn forward_hop(mut self, hop: Hop) -> Result<()> {
        use std::process::{Command, Stdio};

        let host = validate_host(&self.host)?;
        let destination = if host.contains(':') {
            format!("[{host}]:{}", self.port)
        } else {
            format!("{host}:{}", self.port)
        };
        self.host = hop.host;
        self.port = hop.port;
        let mut command = Command::new("ssh");
        command
            .args([
                "-W",
                &destination,
                "-p",
                &hop.port.to_string(),
                "-l",
                &hop.user,
            ])
            .arg("-o")
            .arg(self.command_option()?)
            .args([
                "-o",
                "ProxyUseFdpass=no",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "TCPKeepAlive=yes",
                "-o",
            ])
            .arg(format!("HostName={}", validate_host(&self.host)?))
            .arg("--")
            .arg(&self.host)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            Err(command.exec()).context(ProxyFailure::Phrase("msg.71066f0079be7cf9"))
        }
        #[cfg(not(unix))]
        {
            crate::process_tree::run_stdio_child(command)
        }
    }
}

fn read_stdio_route(token: &str) -> Result<Route> {
    ensure!(
        !token.is_empty() && token.len() <= 8192,
        ProxyFailure::Phrase("msg.a0df636d620a08c0")
    );
    let raw = crate::network_proxy::read_and_delete_one_time_secret_file(
        std::path::Path::new(token),
        64 * 1024,
    )?;
    let route: Route = serde_json::from_slice(&raw)?;
    route.validate()?;
    Ok(route)
}

pub fn run_stdio(token: &str) -> Result<()> {
    

    let mut route = read_stdio_route(token)?;
    crate::network_proxy::own_stdio_process_tree()?;
    if let Some(hop) = route.hops.pop() {
        return route.forward_hop(hop);
    }
    let proxy = route.proxy.clone();
    let host = route.host.clone();
    let port = route.port;
    let global_proxy = route.global_proxy.take();
    let proxy_password = route.proxy_password.take();
    if proxy.kind.uses_stdio() {
        use std::process::Stdio;
        let mut _temp_proxy_guard: Option<TempRouteFile> = None;
        let mut extra_proxy_option = None;
        if proxy.kind.is_ssh() {
            if let Some(global) = global_proxy.as_ref() {
                let gateway = validate_host(&proxy.host)?;
                let (option, path) = crate::network_proxy::ssh_option_for_route(
                    &global.route,
                    &global.password,
                    gateway,
                    proxy.port,
                )?;
                extra_proxy_option = Some(option);
                _temp_proxy_guard = Some(TempRouteFile::new(path));
            }
        }
        let extra_args: Vec<&str> = match extra_proxy_option.as_deref() {
            Some(option) => vec!["-o", "ProxyUseFdpass=no", "-o", option],
            None => Vec::new(),
        };
        let mut command = proxy.stdio_command_with_ssh_options(&host, port, &extra_args)?;
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let err = command.exec();
            return Err(err).context(ProxyFailure::Phrase("msg.b3a267650b82c173"));
        }
        #[cfg(not(unix))]
        {
            return crate::process_tree::run_stdio_child(command);
        }
    }
    let proxy_host = validate_host(&proxy.host)?;
    let mut stream = if let Some(global) = global_proxy.as_ref() {
        crate::network_proxy::connect_route(
            &global.route,
            &global.password,
            proxy_host,
            proxy.port,
            Duration::from_secs(8),
        )?
    } else {
        crate::network_proxy::connect_gateway(proxy_host, proxy.port, Duration::from_secs(8))?
    };
    proxy.negotiate_with_credentials(&mut stream, &host, port, proxy_password.as_deref())?;
    let _ = crate::sftp::enable_tcp_keepalive(&stream, crate::session::DEFAULT_KEEPALIVE_SECONDS);
    crate::network_proxy::relay_stdio(stream)
}

fn expand_argument(argument: &str, host: &str, port: u16) -> Result<String> {
    let mut expanded = String::new();
    let mut chars = argument.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            expanded.push(ch);
            continue;
        }
        match chars.next() {
            Some('h') => expanded.push_str(host),
            Some('p') => expanded.push_str(&port.to_string()),
            Some('%') => expanded.push('%'),
            _ => bail!(ProxyFailure::Phrase("msg.5877a7816dabfad3")),
        }
    }
    Ok(expanded)
}

fn render_telnet_command(
    template: &str,
    host: &str,
    port: u16,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let expanded = zeroize::Zeroizing::new(expand_argument(template, host, port)?);
    let mut output = zeroize::Zeroizing::new(Vec::new());
    let mut chars = expanded.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            let mut encoded = [0u8; 4];
            output.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
            continue;
        }
        let byte = match chars.next() {
            Some('r') => b'\r',
            Some('n') => b'\n',
            Some('t') => b'\t',
            Some('\\') => b'\\',
            Some('x') => {
                let high = chars
                    .next()
                    .and_then(|ch| ch.to_digit(16))
                    .context(ProxyFailure::Phrase("msg.fba57b012d2b3e6b"))?;
                let low = chars
                    .next()
                    .and_then(|ch| ch.to_digit(16))
                    .context(ProxyFailure::Phrase("msg.fba57b012d2b3e6b"))?;
                let byte = (high * 16 + low) as u8;
                ensure!(byte != 0, ProxyFailure::Phrase("msg.33b2807c697b0615"));
                byte
            }
            _ => bail!(ProxyFailure::Phrase("msg.c53e31f31550d33d")),
        };
        output.push(byte);
    }
    ensure!(
        output.len() <= 8192,
        ProxyFailure::Phrase("msg.c96bb91f11ff172b")
    );
    Ok(output)
}

fn validate_host(host: &str) -> Result<&str> {
    let value = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    ensure!(
        value.parse::<IpAddr>().is_ok()
            || (value == host
                && !value.is_empty()
                && !value.starts_with('-')
                && value.len() <= 253
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))),
        ProxyFailure::Phrase("msg.c06ea8ce2b70431b")
    );
    Ok(value)
}

struct ProxyIo<'a> {
    stream: &'a mut TcpStream,
    deadline: Instant,
}

impl ProxyIo<'_> {
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    ProxyFailure::Phrase("msg.d9064182411ab27d"),
                )
            })
    }
}

impl Read for ProxyIo<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(buf)
    }
}

impl Write for ProxyIo<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn http_connect(
    io: &mut ProxyIo<'_>,
    host: &str,
    port: u16,
    auth: Option<(&str, &str)>,
) -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    if let Some((user, pass)) = auth {
        let raw = Zeroizing::new(format!("{user}:{pass}"));
        let encoded = Zeroizing::new(STANDARD.encode(raw.as_bytes()));
        write!(
            io,
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Basic {}\r\n\r\n",
            encoded.as_str()
        )?;
    } else {
        write!(
            io,
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n"
        )?;
    }
    for _ in 0..4 {
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            ensure!(
                header.len() < 16_384,
                ProxyFailure::Phrase("msg.57842304e3e14a32")
            );
            let mut byte = [0];
            io.read_exact(&mut byte)?;
            header.push(byte[0]);
        }
        let mut fields = [httparse::EMPTY_HEADER; 64];
        let mut response = httparse::Response::new(&mut fields);
        ensure!(
            response.parse(&header)?.is_complete(),
            ProxyFailure::Phrase("msg.3b14fcd8b67711d1")
        );
        let status = response
            .code
            .context(ProxyFailure::Phrase("msg.3ced2aee7ef4646d"))?;
        match status {
            100..=199 if status != 101 => continue,
            200..=299 => return Ok(()),
            407 => bail!(ProxyFailure::Phrase("msg.e05ef952d31ad153")),
            _ => bail!(ProxyFailure::Http(status)),
        }
    }
    bail!(ProxyFailure::Phrase("msg.1e92ddf5be09de91"))
}

fn socks4_connect(io: &mut ProxyIo<'_>, host: &str, port: u16, proxy_dns: bool) -> Result<()> {
    let (address, domain) = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => (address, None),
        Ok(IpAddr::V6(_)) => bail!(ProxyFailure::Phrase("msg.68158c347d0069f1")),
        Err(_) if proxy_dns => (Ipv4Addr::new(0, 0, 0, 1), Some(host)),
        Err(_) => {
            let address = (host, port)
                .to_socket_addrs()?
                .find_map(|address| match address.ip() {
                    IpAddr::V4(address) => Some(address),
                    IpAddr::V6(_) => None,
                })
                .context(ProxyFailure::Phrase("msg.2835779e23a2229d"))?;
            (address, None)
        }
    };
    ensure!(
        domain.is_some() || !address.octets().starts_with(&[0, 0, 0]) || address.is_unspecified(),
        ProxyFailure::Phrase("msg.d6377beeae3a068a")
    );
    let mut request = vec![4, 1];
    request.extend_from_slice(&port.to_be_bytes());
    request.extend_from_slice(&address.octets());
    request.push(0);
    if let Some(domain) = domain {
        request.extend_from_slice(domain.as_bytes());
        request.push(0);
    }
    io.write_all(&request)?;
    let mut response = [0; 8];
    io.read_exact(&mut response)?;
    ensure!(
        response[0] == 0,
        ProxyFailure::Phrase("msg.ab938b27fbf50d1f")
    );
    ensure!(response[1] == 90, ProxyFailure::Socks4(response[1]));
    Ok(())
}

fn socks5_connect(
    io: &mut ProxyIo<'_>,
    host: &str,
    port: u16,
    auth: Option<(&str, &str)>,
) -> Result<()> {
    if let Some((user, pass)) = auth {
        io.write_all(&[5, 2, 0, 2])?;
        let mut method = [0; 2];
        io.read_exact(&mut method)?;
        ensure!(method[0] == 5, ProxyFailure::Phrase("msg.082e6e1ff9db793d"));
        match method[1] {
            0 => {}
            2 => {
                ensure!(
                    user.len() <= 255 && pass.len() <= 255,
                    ProxyFailure::Phrase("msg.082e6e1ff9db793d")
                );
                let mut auth_req = Zeroizing::new(Vec::with_capacity(3 + user.len() + pass.len()));
                auth_req.push(1);
                auth_req.push(user.len() as u8);
                auth_req.extend_from_slice(user.as_bytes());
                auth_req.push(pass.len() as u8);
                auth_req.extend_from_slice(pass.as_bytes());
                io.write_all(&auth_req)?;
                let mut auth_resp = [0; 2];
                io.read_exact(&mut auth_resp)?;
                ensure!(
                    auth_resp == [1, 0],
                    ProxyFailure::Phrase("msg.082e6e1ff9db793d")
                );
            }
            _ => bail!(ProxyFailure::Phrase("msg.082e6e1ff9db793d")),
        }
    } else {
        io.write_all(&[5, 1, 0])?;
        let mut method = [0; 2];
        io.read_exact(&mut method)?;
        ensure!(
            method == [5, 0],
            ProxyFailure::Phrase("msg.082e6e1ff9db793d")
        );
    }
    let mut request = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(addr)) => {
            request.push(1);
            request.extend_from_slice(&addr.octets());
        }
        Ok(IpAddr::V6(addr)) => {
            request.push(4);
            request.extend_from_slice(&addr.octets());
        }
        Err(_) => {
            request.extend_from_slice(&[3, host.len() as u8]);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    io.write_all(&request)?;
    let mut response = [0; 4];
    io.read_exact(&mut response)?;
    ensure!(
        response[0] == 5 && response[2] == 0,
        ProxyFailure::Phrase("msg.14a3837002ab7471")
    );
    ensure!(response[1] == 0, ProxyFailure::Socks5(response[1]));
    let address_length = match response[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut length = [0];
            io.read_exact(&mut length)?;
            usize::from(length[0])
        }
        _ => bail!(ProxyFailure::Phrase("msg.66791fb1a985aac9")),
    };
    io.read_exact(&mut [0; 257][..address_length + 2])?;
    Ok(())
}


