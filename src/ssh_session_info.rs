use crate::session::Session;
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authentication {
    Key,
    Agent,
    Password,
    Interactive,
    Gssapi,
    Unknown,
}

#[derive(Debug)]
pub struct Info {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub authentication: Authentication,
    pub indirect: bool,
    pub compression: String,
    pub sftp: Option<bool>,
    pub x11_requested: bool,
}

fn safe(value: &str) -> String {
    value
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(*ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(160)
        .collect()
}

pub fn expand_user_path(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(base) = directories::BaseDirs::new() {
            return base.home_dir().to_path_buf();
        }
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(base) = directories::BaseDirs::new() {
            let mut path = base.home_dir().to_path_buf();
            if !rest.is_empty() {
                path.push(rest);
            }
            return path;
        }
    }
    std::path::PathBuf::from(trimmed)
}

pub fn normalize_profile(mut profile: Session) -> anyhow::Result<Session> {
    if profile.vault_certificate.is_none()
        && profile.key.is_empty()
        && !profile.certificate.is_empty()
    {
        let mut prefix = zeroize::Zeroizing::new([0u8; 256]);
        let mut file = std::fs::File::open(expand_user_path(&profile.certificate))?;
        let count = file.read(&mut prefix[..])?;
        if is_private_key(&prefix[..count]) {
            profile.key = std::mem::take(&mut profile.certificate);
        }
    }
    Ok(profile)
}
fn is_private_key(prefix: &[u8]) -> bool {
    [
        b"-----BEGIN OPENSSH PRIVATE KEY-----".as_slice(),
        b"-----BEGIN RSA PRIVATE KEY-----",
        b"-----BEGIN EC PRIVATE KEY-----",
        b"-----BEGIN DSA PRIVATE KEY-----",
        b"-----BEGIN PRIVATE KEY-----",
        b"-----BEGIN ENCRYPTED PRIVATE KEY-----",
        b"PuTTY-User-Key-File-2:",
        b"PuTTY-User-Key-File-3:",
    ]
    .iter()
    .any(|header| prefix.starts_with(header))
}

pub fn sanitize_userauth_banner(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(8192));
    let mut chars = raw.chars().peekable();
    let mut lines = 0usize;
    while let Some(ch) = chars.next() {
        if out.len() >= 8192 || lines >= 128 {
            break;
        }
        if ch == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    for next in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('X') | Some('^') | Some('_') => {
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if ch == '\r' {
            if chars.peek() != Some(&'\n') {
                out.push('\n');
                lines += 1;
            }
            continue;
        }
        if ch == '\n' {
            out.push('\n');
            lines += 1;
            continue;
        }
        if ch == '\t' {
            out.push('\t');
            continue;
        }
        if ch.is_control()
            || matches!(
                ch,
                '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
            )
        {
            continue;
        }
        out.push(ch);
    }
    out.trim_matches('\n').to_owned()
}

pub fn extract_banner_urls(raw: &str) -> Vec<String> {
    let clean = sanitize_userauth_banner(raw);
    let mut urls = Vec::new();
    for token in clean.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | ';'));
        if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            && url::Url::parse(trimmed).is_ok()
            && !urls.iter().any(|existing| existing == trimmed)
        {
            urls.push(trimmed.to_owned());
        }
    }
    urls
}

pub fn format_preauth_banner_for_terminal(raw: &str) -> Option<String> {
    let clean = sanitize_userauth_banner(raw);
    if clean.trim().is_empty() {
        return None;
    }
    Some(format!("{}\r\n", clean.replace('\n', "\r\n")))
}

impl Info {
    pub fn new(
        profile: &Session,
        authentication: Authentication,
        compression: String,
        sftp: Option<bool>,
    ) -> Self {
        Self {
            user: safe(&profile.user),
            host: safe(&profile.host),
            port: profile.port,
            authentication,
            indirect: !profile.jump.trim().is_empty()
                || profile.terminal_proxy
                || profile.file_proxy.is_some()
                || crate::network_proxy::connection_enabled(),
            compression: safe(&compression),
            sftp,
            x11_requested: profile.x11,
        }
    }
    pub fn render(&self) -> String {
        let text = crate::i18n::text;
        let method = match self.authentication {
            Authentication::Key => text("msg.3676c5f09b6747d2"),
            Authentication::Agent => text("msg.f52047cfdae22307"),
            Authentication::Password => text("msg.cb1a2074b3a027ff"),
            Authentication::Interactive => text("msg.57abb54182250963"),
            Authentication::Gssapi => "GSSAPI / Kerberos",
            Authentication::Unknown => text("msg.773a16f5248ad233"),
        };
        let route = text(if self.indirect {
            "msg.657fb27b7e194bab"
        } else {
            "msg.a84cac774fc63e03"
        });
        let sftp = text(match self.sftp {
            Some(true) => "msg.4d1d43042e73c2dc",
            Some(false) => "msg.20494f41aba31c1b",
            None => "msg.773a16f5248ad233",
        });
        let x11 = text(if self.x11_requested {
            "msg.ec778bbc4eb28c25"
        } else {
            "msg.20494f41aba31c1b"
        });
        let lines = [
            crate::tr_format!(
                "msg.b1392c802559b132",
                user = self.user,
                host = self.host,
                port = self.port
            ),
            crate::tr_format!("msg.9edc2d6547dede8a", method = method),
            crate::tr_format!("msg.87903ac083de7744", route = route),
            crate::tr_format!("msg.aa184644cd9c262c", compression = self.compression),
            crate::tr_format!("msg.8ed03bfce7530aa4", state = sftp),
            crate::tr_format!("msg.832bd2e6afef95ab", state = x11),
        ];
        format!(
            "\r\n\x1b[38;2;255;95;0mQUASAR\x1b[0m\r\n{}\r\n\r\n",
            lines.join("\r\n")
        )
    }
}

pub struct OpenSsh {
    directory: tempfile::TempDir,
    profile: Session,
    done: bool,
    known_hosts: bool,
}
impl OpenSsh {
    pub fn new(profile: &Session) -> anyhow::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("qzartec-ssh-info-")
            .tempdir()?;
        let record = crate::sftp::openssh_host_record(profile)?;
        if let Some(record) = &record {
            std::fs::write(directory.path().join("known_hosts"), record)?;
        }
        Ok(Self {
            directory,
            profile: profile.clone(),
            done: false,
            known_hosts: record.is_some(),
        })
    }
    pub fn options(&self) -> Vec<String> {
        let mut options = vec![
            "-v".into(),
            "-E".into(),
            self.directory
                .path()
                .join("transport.log")
                .to_string_lossy()
                .into_owned(),
        ];
        if self.known_hosts {
            if let Ok(exe) = std::env::current_exe() {
                let quote = |path: &std::path::Path| {
                    format!(
                        "\"{}\"",
                        path.to_string_lossy().replace('\\', "/").replace('%', "%%")
                    )
                };
                options.extend([
                    "-o".into(),
                    format!(
                        "KnownHostsCommand={} --ssh-known-hosts {}",
                        quote(&exe),
                        quote(&self.directory.path().join("known_hosts"))
                    ),
                ]);
            }
        }
        options
    }
    pub fn install_certificate(&self, certificate: &str) -> anyhow::Result<String> {
        use std::io::Write;
        let path = self.directory.path().join("user-cert.pub");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        writeln!(file, "{certificate}")?;
        Ok(path.to_string_lossy().replace('%', "%%"))
    }
    pub fn poll(&mut self) -> Option<Info> {
        if self.done {
            return None;
        }
        let file = std::fs::File::open(self.directory.path().join("transport.log")).ok()?;
        let mut bytes = Vec::new();
        file.take(256 * 1024).read_to_end(&mut bytes).ok()?;
        let log = String::from_utf8_lossy(&bytes);
        let info = Self::parse(&self.profile, &log)?;
        self.done = true;
        Some(info)
    }
    pub fn failure(&self) -> Option<String> {
        if self.done {
            return None;
        }
        let mut file = std::fs::File::open(self.directory.path().join("transport.log")).ok()?;
        let max_bytes: u64 = 256 * 1024;
        if let Ok(meta) = file.metadata() {
            if meta.len() > max_bytes {
                let _ = file.seek(SeekFrom::End(-(max_bytes as i64)));
            }
        }
        let mut bytes = Vec::new();
        file.take(max_bytes).read_to_end(&mut bytes).ok()?;
        let log = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<String> = log
            .lines()
            .rev()
            .filter(|line| {
                let trimmed = line.trim();
                !trimmed.is_empty()
                    && !trimmed.starts_with("debug")
                    && !trimmed.starts_with("Authenticated ")
            })
            .take(18)
            .map(|line| {
                line.chars()
                    .filter(|ch| !ch.is_control())
                    .take(256)
                    .collect()
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        lines.reverse();
        Some(lines.join("\n").chars().take(1536).collect())
    }
    fn parse(profile: &Session, log: &str) -> Option<Info> {
        let line = log
            .lines()
            .find(|line| line.starts_with("Authenticated to ") && line.contains(" using \""))?;
        let method = line.split(" using \"").nth(1)?.split('"').next()?;
        let authentication = match method {
            "publickey" => Authentication::Key,
            "password" => Authentication::Password,
            "keyboard-interactive" => Authentication::Interactive,
            "gssapi-with-mic" => Authentication::Gssapi,
            _ => Authentication::Unknown,
        };
        let compression = ["server->client", "client->server"]
            .map(|direction| {
                log.lines()
                    .find(|line| line.starts_with(&format!("debug1: kex: {direction} cipher:")))
                    .and_then(|line| line.split(" compression: ").nth(1))
                    .map(safe)
                    .unwrap_or_else(|| crate::i18n::text("msg.773a16f5248ad233").into())
            })
            .join(" / ");
        let mut info = Info::new(profile, authentication, compression, None);
        if info.user.is_empty() {
            if let Some(user) = log
                .lines()
                .find(|line| line.starts_with("debug1: Authenticating to "))
                .and_then(|line| line.split(" as '").nth(1))
                .and_then(|value| value.split('\'').next())
            {
                info.user = safe(user);
            }
        }
        Some(info)
    }
}

pub fn print_known_hosts(path: &std::path::Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.file_name() == Some(std::ffi::OsStr::new("known_hosts")),
        "Invalid host-key projection"
    );
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Invalid host-key projection"))?;
    anyhow::ensure!(
        parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("qzartec-ssh-info-")),
        "Invalid host-key projection"
    );
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(16 * 1024).read_to_end(&mut bytes)?;
    use std::io::Write;
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}


