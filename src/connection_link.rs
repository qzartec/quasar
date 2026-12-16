use crate::session::Session;
use anyhow::{bail, ensure, Context, Result};
use std::net::{Ipv4Addr, Ipv6Addr};

const MAX_INPUT_LEN: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuickProtocol {
    Ssh,
    Sftp,
    Rdp,
    Vnc,
    Telnet,
}

impl QuickProtocol {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Ssh | Self::Sftp => 22,
            Self::Rdp => 3389,
            Self::Vnc => 5900,
            Self::Telnet => 23,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Telnet => "Telnet",
        }
    }

    pub fn is_allowed_by_policy(self, policy: &crate::enterprise_policy::Policy) -> bool {
        match self {
            Self::Ssh => policy.allow_ssh,
            Self::Sftp => policy.allow_sftp,
            Self::Rdp => policy.allow_rdp,
            Self::Vnc => policy.allow_vnc,
            Self::Telnet => policy.allow_telnet,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickTarget {
    pub protocol: QuickProtocol,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub jump: String,
    pub key: String,
    pub path: String,
    pub password_stripped: bool,
}

impl QuickTarget {
    pub fn parse(input: &str) -> Result<Self> {
        let target = Self::parse_unchecked(input)?;
        let policy = crate::enterprise_policy::current();
        ensure!(
            target.protocol.is_allowed_by_policy(&policy),
            crate::i18n::text("msg.596ebff47c93b467")
        );
        Ok(target)
    }

    pub fn parse_unchecked(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        ensure!(
            !trimmed.is_empty() && trimmed.len() <= MAX_INPUT_LEN,
            crate::i18n::text("msg.77ac07c4b10263b1")
        );
        ensure!(
            !trimmed.chars().any(char::is_control),
            crate::i18n::text("msg.0271b8388f819e97")
        );
        if trimmed.contains("://") {
            return parse_quick_uri(trimmed);
        }
        if let Some(rest) = strip_ssh_command_prefix(trimmed) {
            return parse_ssh_command(rest);
        }
        if trimmed.contains('@') {
            return parse_shorthand_authority(trimmed, QuickProtocol::Ssh);
        }
        if trimmed.starts_with('[') || trimmed.contains(':') {
            return parse_shorthand_host_port(trimmed, QuickProtocol::Ssh);
        }
        if trimmed.parse::<Ipv4Addr>().is_ok() {
            return Ok(Self {
                protocol: QuickProtocol::Ssh,
                host: trimmed.to_owned(),
                port: 22,
                user: String::new(),
                jump: String::new(),
                key: String::new(),
                path: String::new(),
                password_stripped: false,
            });
        }
        bail!(crate::i18n::text("msg.7aab5bc86855e6fd"))
    }

    pub fn display_endpoint(&self) -> String {
        let host_part = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut out = String::new();
        if !self.user.is_empty() {
            out.push_str(&self.user);
            out.push('@');
        }
        out.push_str(&host_part);
        if self.port != self.protocol.default_port() {
            out.push(':');
            out.push_str(&self.port.to_string());
        }
        if self.protocol == QuickProtocol::Sftp && !self.path.is_empty() {
            out.push_str(&self.path);
        }
        if !self.jump.is_empty() {
            out.push_str(" via ");
            out.push_str(&self.jump);
        }
        out
    }

    pub fn protocol_label(&self) -> &'static str {
        self.protocol.label()
    }

    pub fn to_ssh_session(&self) -> Option<Session> {
        if self.protocol != QuickProtocol::Ssh {
            return None;
        }
        let name = if self.user.is_empty() {
            self.host.clone()
        } else {
            format!("{}@{}", self.user, self.host)
        };
        Some(Session {
            name,
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            jump: self.jump.clone(),
            key: self.key.clone(),
            open_file_manager: false,
            ..Session::default()
        })
    }

    pub fn to_sftp_profile(&self) -> Option<crate::ftp_ui::Profile> {
        if self.protocol != QuickProtocol::Sftp {
            return None;
        }
        Some(crate::ftp_ui::Profile {
            name: self.display_endpoint(),
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            protocol: crate::ftp_ui::Protocol::Sftp,
            key: self.key.clone(),
            initial_path: self.path.clone(),
            ..crate::ftp_ui::Profile::default()
        })
    }

    pub fn to_rdp_profile(&self) -> Option<crate::rdp_transport::Profile> {
        if self.protocol != QuickProtocol::Rdp {
            return None;
        }
        let (domain, username) = match self.user.split_once('\\') {
            Some((d, u)) => (d.to_owned(), u.to_owned()),
            None => (String::new(), self.user.clone()),
        };
        Some(crate::rdp_transport::Profile {
            name: self.display_endpoint(),
            host: self.host.clone(),
            port: self.port,
            username,
            domain,
            ..crate::rdp_transport::Profile::default()
        })
    }

    pub fn to_vnc_profile(&self) -> Option<crate::vnc::Profile> {
        if self.protocol != QuickProtocol::Vnc {
            return None;
        }
        serde_json::from_value(serde_json::json!({
            "name": self.display_endpoint(),
            "host": self.host,
            "port": self.port,
            "username": self.user,
        }))
        .ok()
    }

    pub fn to_telnet_profile(&self) -> Option<crate::ports::Profile> {
        if self.protocol != QuickProtocol::Telnet {
            return None;
        }
        serde_json::from_value(serde_json::json!({
            "name": self.display_endpoint(),
            "protocol": "Telnet",
            "host": self.host,
            "port": self.port,
        }))
        .ok()
    }
}

fn strip_ssh_command_prefix(input: &str) -> Option<&str> {
    let mut chars = input.char_indices();
    let end = chars
        .find(|&(_, ch)| ch.is_whitespace())
        .map(|(idx, _)| idx)?;
    let cmd = &input[..end];
    if cmd.eq_ignore_ascii_case("ssh") {
        let rest = input[end..].trim();
        (!rest.is_empty()).then_some(rest)
    } else {
        None
    }
}

fn parse_quick_uri(uri: &str) -> Result<QuickTarget> {
    let (scheme, rest) = uri
        .split_once("://")
        .context(crate::i18n::text("msg.7aab5bc86855e6fd"))?;
    let protocol = match scheme.to_ascii_lowercase().as_str() {
        "ssh" => QuickProtocol::Ssh,
        "sftp" => QuickProtocol::Sftp,
        "rdp" => QuickProtocol::Rdp,
        "vnc" => QuickProtocol::Vnc,
        "telnet" => QuickProtocol::Telnet,
        "mobaxterm" => bail!(crate::i18n::text("msg.bda7d13b4198790c")),
        _ => bail!(crate::i18n::text("msg.8a5d50fabc49b974")),
    };
    if matches!(protocol, QuickProtocol::Ssh | QuickProtocol::Sftp) {
        let before_query_or_frag = rest.find(['?', '#']).unwrap_or(rest.len());
        let authority_end = match rest[..before_query_or_frag].rfind('@') {
            Some(at_pos) => rest[at_pos + 1..before_query_or_frag]
                .find('/')
                .map_or(before_query_or_frag, |rel| at_pos + 1 + rel),
            None => rest[..before_query_or_frag]
                .find('/')
                .unwrap_or(before_query_or_frag),
        };
        let authority = &rest[..authority_end];
        let tail = &rest[authority_end..];
        let before_fragment = tail.split_once('#').map_or(tail, |(before, _)| before);
        let raw_path = before_fragment
            .split_once('?')
            .map_or(before_fragment, |(before, _)| before);
        let path = normalize_uri_path(raw_path)?;
        let mut target = parse_authority_with_password_strip(authority, protocol)?;
        target.path = path;
        return Ok(target);
    }
    ensure!(
        !rest.contains(['?', '#']),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    ensure!(
        !authority.contains('/'),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    parse_authority_with_password_strip(authority, protocol)
}

fn normalize_uri_path(raw_path: &str) -> Result<String> {
    if raw_path.is_empty() || raw_path == "/" {
        return Ok(String::new());
    }
    ensure!(
        !raw_path.contains('\\') && !raw_path.chars().any(char::is_control),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    let decoded = percent_decode_user(raw_path)
        .context(crate::i18n::text("msg.0271b8388f819e97"))?;
    ensure!(
        !decoded.contains('\0')
            && !decoded.contains('\\')
            && !decoded.chars().any(char::is_control),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    let trimmed = decoded.trim_end_matches('/');
    if trimmed.is_empty() {
        Ok(String::new())
    } else {
        Ok(trimmed.to_owned())
    }
}

fn parse_shorthand_authority(input: &str, protocol: QuickProtocol) -> Result<QuickTarget> {
    ensure!(
        !input.contains(['?', '#', ' ']),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    if let Some((_, endpoint)) = input.rsplit_once('@') {
        ensure!(
            !endpoint.contains('/'),
            crate::i18n::text("msg.0271b8388f819e97")
        );
    } else {
        ensure!(
            !input.contains('/'),
            crate::i18n::text("msg.0271b8388f819e97")
        );
    }
    parse_authority_with_password_strip(input, protocol)
}

fn parse_shorthand_host_port(input: &str, protocol: QuickProtocol) -> Result<QuickTarget> {
    ensure!(
        !input.contains(['/', '?', '#', ' ']),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    let (host, port) = parse_host_and_port(input, protocol.default_port(), true)?;
    Ok(QuickTarget {
        protocol,
        host,
        port,
        user: String::new(),
        jump: String::new(),
        key: String::new(),
        path: String::new(),
        password_stripped: false,
    })
}

fn parse_authority_with_password_strip(
    authority: &str,
    protocol: QuickProtocol,
) -> Result<QuickTarget> {
    ensure!(
        !authority.is_empty(),
        crate::i18n::text("msg.7e53a70a4888ca5d")
    );
    let (user, endpoint, password_stripped) =
        if let Some((raw_userinfo, endpoint)) = authority.rsplit_once('@') {
            let (raw_user, stripped) = match raw_userinfo.split_once(':') {
                Some((u, _secret)) => (u, true),
                None => (raw_userinfo, false),
            };
            let decoded_user = if raw_user.is_empty() {
                ensure!(stripped, crate::i18n::text("msg.2a8ed262f98c38b9"));
                String::new()
            } else {
                let decoded = percent_decode_user(raw_user)
                    .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
                validate_quick_user(&decoded)?;
                decoded
            };
            (decoded_user, endpoint, stripped)
        } else {
            (String::new(), authority, false)
        };
    let (host, port) = parse_host_and_port(endpoint, protocol.default_port(), false)?;
    Ok(QuickTarget {
        protocol,
        host,
        port,
        user,
        jump: String::new(),
        key: String::new(),
        path: String::new(),
        password_stripped,
    })
}

fn parse_ssh_command(rest: &str) -> Result<QuickTarget> {
    let tokens = tokenize_ssh_args(rest)?;
    ensure!(!tokens.is_empty(), crate::i18n::text("msg.7e53a70a4888ca5d"));
    let mut idx = 0usize;
    let mut explicit_port: Option<u16> = None;
    let mut explicit_user: Option<String> = None;
    let mut jump = String::new();
    let mut key = String::new();
    let mut destination: Option<String> = None;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if tok == "-p" {
            let val = tokens
                .get(idx + 1)
                .context(crate::i18n::text("msg.fcaa86f14cf572d0"))?;
            explicit_port = Some(parse_port(val)?);
            idx += 2;
        } else if let Some(val) = tok.strip_prefix("-p") {
            explicit_port = Some(parse_port(val)?);
            idx += 1;
        } else if tok == "-l" {
            let val = tokens
                .get(idx + 1)
                .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
            validate_quick_user(val)?;
            explicit_user = Some(val.clone());
            idx += 2;
        } else if let Some(val) = tok.strip_prefix("-l") {
            validate_quick_user(val)?;
            explicit_user = Some(val.to_owned());
            idx += 1;
        } else if tok == "-J" {
            let val = tokens
                .get(idx + 1)
                .context(crate::i18n::text("msg.efa5810c0962c6e7"))?;
            crate::session_catalog::validate_jump(val)?;
            jump = val.clone();
            idx += 2;
        } else if let Some(val) = tok.strip_prefix("-J") {
            crate::session_catalog::validate_jump(val)?;
            jump = val.to_owned();
            idx += 1;
        } else if tok == "-i" {
            let val = tokens
                .get(idx + 1)
                .context(crate::i18n::text("msg.0785be38b84734cc"))?;
            crate::session_catalog::validate_key(val)?;
            key = val.clone();
            idx += 2;
        } else if let Some(val) = tok.strip_prefix("-i") {
            crate::session_catalog::validate_key(val)?;
            key = val.to_owned();
            idx += 1;
        } else if matches!(
            tok.as_str(),
            "-4" | "-6" | "-A" | "-C" | "-X" | "-Y" | "-t" | "-T" | "-N" | "-v" | "-q"
        ) {
            idx += 1;
        } else if tok.starts_with('-') {
            bail!(crate::i18n::text("msg.0271b8388f819e97"));
        } else {
            ensure!(
                destination.is_none(),
                crate::i18n::text("msg.0271b8388f819e97")
            );
            destination = Some(tok.clone());
            idx += 1;
        }
    }
    let dest = destination.context(crate::i18n::text("msg.7e53a70a4888ca5d"))?;
    let mut target = if dest.contains("://") {
        let t = parse_quick_uri(&dest)?;
        ensure!(
            t.protocol == QuickProtocol::Ssh,
            crate::i18n::text("msg.8a5d50fabc49b974")
        );
        t
    } else {
        parse_authority_with_password_strip(&dest, QuickProtocol::Ssh)?
    };
    if let Some(p) = explicit_port {
        target.port = p;
    }
    if target.user.is_empty() {
        if let Some(u) = explicit_user {
            target.user = u;
        }
    }
    target.jump = jump;
    target.key = key;
    Ok(target)
}

fn tokenize_ssh_args(input: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                '|' | ';' | '&' | '`' | '$' | '>' | '<' | '(' | ')' => {
                    bail!(crate::i18n::text("msg.0271b8388f819e97"));
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }
    ensure!(quote.is_none(), crate::i18n::text("msg.0271b8388f819e97"));
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn validate_quick_user(user: &str) -> Result<()> {
    ensure!(
        !user.is_empty()
            && !user.starts_with('-')
            && !user.starts_with('/')
            && !user.ends_with('/')
            && !user.contains("..")
            && user
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-@\\+=/".contains(&byte)),
        crate::i18n::text("msg.2a8ed262f98c38b9")
    );
    Ok(())
}

fn parse_host_and_port(
    endpoint: &str,
    default_port: u16,
    require_port_for_bare_host: bool,
) -> Result<(String, u16)> {
    if let Some(rest) = endpoint.strip_prefix('[') {
        let (host, suffix) = rest
            .split_once(']')
            .context(crate::i18n::text("msg.9610773e7e5f318e"))?;
        let host = host
            .parse::<Ipv6Addr>()
            .context(crate::i18n::text("msg.a222858f69183dae"))?;
        let port = if suffix.is_empty() {
            default_port
        } else {
            parse_port(
                suffix
                    .strip_prefix(':')
                    .context(crate::i18n::text("msg.83aca8d84809c760"))?,
            )?
        };
        Ok((host.to_string(), port))
    } else {
        let (host, port) = match endpoint.split_once(':') {
            Some((host, port)) => (host, parse_port(port)?),
            None => {
                ensure!(
                    !require_port_for_bare_host,
                    crate::i18n::text("msg.fcaa86f14cf572d0")
                );
                (endpoint, default_port)
            }
        };
        ensure!(
            !host.is_empty()
                && !host.starts_with('-')
                && host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
            crate::i18n::text("msg.7e53a70a4888ca5d")
        );
        Ok((host.to_owned(), port))
    }
}

pub fn ssh_profile(uri: &str) -> Result<Session> {
    ensure!(uri.len() <= MAX_INPUT_LEN, crate::i18n::text("msg.77ac07c4b10263b1"));
    let (scheme, address) = uri
        .split_once("://")
        .context(crate::i18n::text("msg.7aab5bc86855e6fd"))?;
    if scheme.eq_ignore_ascii_case("mobaxterm") {
        bail!(crate::i18n::text("msg.bda7d13b4198790c"));
    }
    ensure!(
        scheme.eq_ignore_ascii_case("ssh"),
        crate::i18n::text("msg.8a5d50fabc49b974")
    );
    let authority = address.strip_suffix('/').unwrap_or(address);
    ensure!(
        !authority.contains(['?', '#']),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    let (user, endpoint) = if let Some((raw_user, endpoint)) = authority.rsplit_once('@') {
        ensure!(
            !endpoint.contains('/'),
            crate::i18n::text("msg.0271b8388f819e97")
        );
        let decoded_user = percent_decode_user(raw_user)
            .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
        validate_quick_user(&decoded_user)?;
        (decoded_user, endpoint)
    } else {
        ensure!(
            !authority.contains('/'),
            crate::i18n::text("msg.0271b8388f819e97")
        );
        (String::new(), authority)
    };
    let (host, port) = parse_host_and_port(endpoint, 22, false)?;
    let name = if user.is_empty() {
        host.clone()
    } else {
        format!("{user}@{host}")
    };
    Ok(Session {
        name,
        host,
        port,
        user,
        ..Session::default()
    })
}

fn percent_decode_user(raw: &str) -> Result<String> {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hi = iter
                .next()
                .and_then(|c| char::from(c).to_digit(16))
                .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
            let lo = iter
                .next()
                .and_then(|c| char::from(c).to_digit(16))
                .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
            bytes.push(((hi << 4) | lo) as u8);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.2a8ed262f98c38b9")))
}

fn parse_port(value: &str) -> Result<u16> {
    ensure!(
        value.bytes().all(|byte| byte.is_ascii_digit()),
        crate::i18n::text("msg.c8219f7bce31e321")
    );
    value
        .parse::<u16>()
        .ok()
        .filter(|&port| port != 0)
        .context(crate::i18n::text("msg.fcaa86f14cf572d0"))
}


