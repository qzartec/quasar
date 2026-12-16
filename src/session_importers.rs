use crate::{
    connection_list_transfer::Profiles,
    ftp::Security as FtpSecurity,
    ftp_ui::{Profile as FtpProfile, Protocol as FtpProtocol},
    rdp_transport::Profile as RdpProfile,
    s3_browser::Profile as S3Profile,
    session::Session,
    ssh_proxy::{Kind as ProxyKind, Proxy as SshProxy},
};
use anyhow::{bail, ensure, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PROFILES: usize = 10_000;
const MAX_XML_DEPTH: usize = 32;
const MAX_DIR_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImportFormat {
    #[default]
    QuasarJson,
    MobaXterm,
    Putty,
    SecureCrt,
    OpenSsh,
    CsvTsv,
    RdcMan,
}

impl ImportFormat {
    pub const ALL: &'static [Self] = &[
        Self::QuasarJson,
        Self::MobaXterm,
        Self::Putty,
        Self::SecureCrt,
        Self::OpenSsh,
        Self::CsvTsv,
        Self::RdcMan,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::QuasarJson => "QUASAR JSON",
            Self::MobaXterm => "MobaXterm",
            Self::Putty => "PuTTY",
            Self::SecureCrt => "SecureCRT",
            Self::OpenSsh => "OpenSSH config",
            Self::CsvTsv => "CSV / TSV",
            Self::RdcMan => "RDCMan (.rdg)",
        }
    }

    pub fn supports_folder(self) -> bool {
        matches!(self, Self::Putty | Self::SecureCrt)
    }

    pub fn file_extensions(self) -> &'static [&'static str] {
        match self {
            Self::QuasarJson => &["json"],
            Self::MobaXterm => &["mxtsessions", "moba", "ini"],
            Self::Putty => &["reg"],
            Self::SecureCrt => &["xml", "ini"],
            Self::OpenSsh => &["config", "conf", "ssh"],
            Self::CsvTsv => &["csv", "tsv"],
            Self::RdcMan => &["rdg", "xml"],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedEntry {
    pub name: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtocolCounts {
    pub ssh: usize,
    pub rdp: usize,
    pub vnc: usize,
    pub ftp: usize,
    pub sftp: usize,
    pub s3: usize,
    pub serial: usize,
    pub telnet: usize,
    pub tcp: usize,
}

impl ProtocolCounts {
    

    pub fn non_zero_pairs(&self) -> Vec<(&'static str, usize)> {
        [
            ("SSH", self.ssh),
            ("RDP", self.rdp),
            ("VNC", self.vnc),
            ("SFTP", self.sftp),
            ("FTP", self.ftp),
            ("S3", self.s3),
            ("Serial", self.serial),
            ("Telnet", self.telnet),
            ("TCP", self.tcp),
        ]
        .into_iter()
        .filter(|&(_, count)| count > 0)
        .collect()
    }
}

pub struct ImportReport {
    pub format: ImportFormat,
    pub profiles: Profiles,
    pub counts: ProtocolCounts,
    pub skipped: Vec<SkippedEntry>,
    pub unsupported_fields: BTreeSet<String>,
    pub warnings: Vec<String>,
}

impl ImportReport {
    pub fn new(format: ImportFormat) -> Self {
        Self {
            format,
            profiles: Profiles::default(),
            counts: ProtocolCounts::default(),
            skipped: Vec::new(),
            unsupported_fields: BTreeSet::new(),
            warnings: Vec::new(),
        }
    }

    

    pub fn apply_root_group_prefix(&mut self, prefix: &str) {
        let prefix = normalize_group(prefix);
        if prefix.is_empty() {
            return;
        }
        let join = |group: &mut String| {
            let existing = normalize_group(group);
            *group = if existing.is_empty() {
                prefix.clone()
            } else {
                format!("{prefix}/{existing}")
            };
        };
        for p in &mut self.profiles.ssh {
            join(&mut p.group);
        }
        for p in &mut self.profiles.ftp {
            join(&mut p.group);
        }
        for p in &mut self.profiles.rdp {
            join(&mut p.group);
        }
        for p in &mut self.profiles.vnc {
            join(&mut p.group);
        }
        for p in &mut self.profiles.shares {
            join(&mut p.group);
        }
        for p in &mut self.profiles.ports {
            join(&mut p.group);
        }
        for p in &mut self.profiles.s3 {
            join(&mut p.group);
        }
    }

    pub fn recount(&mut self) {
        let mut counts = ProtocolCounts {
            ssh: self.profiles.ssh.len(),
            rdp: self.profiles.rdp.len(),
            vnc: self.profiles.vnc.len(),
            s3: self.profiles.s3.len(),
            ..ProtocolCounts::default()
        };
        for p in &self.profiles.ftp {
            if p.protocol == FtpProtocol::Sftp {
                counts.sftp += 1;
            } else {
                counts.ftp += 1;
            }
        }
        for p in &self.profiles.ports {
            if let Ok(val) = serde_json::to_value(p) {
                match val.get("protocol").and_then(|v| v.as_str()) {
                    Some("Serial") => counts.serial += 1,
                    Some("Telnet") => counts.telnet += 1,
                    _ => counts.tcp += 1,
                }
            }
        }
        self.counts = counts;
    }

    fn at_limit(&self) -> bool {
        self.profiles.len() >= MAX_PROFILES
    }
}

pub fn import_path(format: ImportFormat, path: &Path) -> Result<ImportReport> {
    match format {
        ImportFormat::QuasarJson => bail!(
            "{}",
            crate::i18n::text(
                "msg.c90c8bff72611aa5"
            )
        ),
        ImportFormat::MobaXterm => import_mobaxterm_path(path),
        ImportFormat::Putty => import_putty_path(path),
        ImportFormat::SecureCrt => import_securecrt_path(path),
        ImportFormat::OpenSsh => import_openssh_path(path),
        ImportFormat::CsvTsv => import_csv_tsv_path(path),
        ImportFormat::RdcMan => import_rdcman_path(path),
    }
}

pub fn import_openssh_path(path: &Path) -> Result<ImportReport> {
    let imported = crate::ssh_config::import_file(path)?;
    let mut report = ImportReport::new(ImportFormat::OpenSsh);
    for session in imported.sessions.into_iter().take(MAX_PROFILES) {
        report.profiles.ssh.push(session);
        report.counts.ssh += 1;
    }
    for skipped in imported.skipped {
        report.skipped.push(SkippedEntry {
            name: skipped.alias,
            reason: skipped.reason,
        });
    }
    for field in imported.unsupported_fields {
        report.unsupported_fields.insert(field);
    }
    if imported.cycle_detected {
        report.warnings.push(
            crate::i18n::text(
                "msg.69a2cf7db1eb2d6b",
            )
            .to_owned(),
        );
    }
    Ok(report)
}

pub fn import_mobaxterm_path(path: &Path) -> Result<ImportReport> {
    let bytes = read_bounded_file(path)?;
    parse_mobaxterm_bytes(&bytes)
}

pub fn parse_mobaxterm_bytes(bytes: &[u8]) -> Result<ImportReport> {
    let text = decode_text_bytes(bytes)?;
    let mut report = ImportReport::new(ImportFormat::MobaXterm);
    let mut in_bookmarks = false;
    let mut current_group = String::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            let lower = section.to_ascii_lowercase();
            in_bookmarks = lower == "bookmarks" || lower.starts_with("bookmarks_");
            current_group.clear();
            continue;
        }
        if !in_bookmarks {
            continue;
        }
        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let value = raw_value.trim();
        if key.eq_ignore_ascii_case("SubRep") {
            current_group = normalize_group(&decode_moba_tokens(value));
            continue;
        }
        if key.eq_ignore_ascii_case("ImgNum") {
            continue;
        }
        if report.at_limit() {
            report
                .warnings
                .push(crate::tr_format!("msg.74b98f4126b8314a", limit = MAX_PROFILES));
            break;
        }
        let name = sanitize_label(&decode_moba_tokens(key));
        if name.is_empty() {
            continue;
        }
        parse_mobaxterm_entry(&name, &current_group, value, &mut report);
    }
    report.recount();
    Ok(report)
}

pub fn decode_moba_tokens(raw: &str) -> String {
    raw.replace("__PIPE__", "|")
        .replace("__DIEZE__", "#")
        .replace("__PERCENT__", "%")
        .replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__EQUAL__", "=")
}

fn parse_mobaxterm_entry(name: &str, group: &str, raw_value: &str, report: &mut ImportReport) {
    let sections: Vec<&str> = raw_value.split('#').collect();
    let payload = sections
        .iter()
        .copied()
        .find(|part| part.contains('%'))
        .unwrap_or("");
    if payload.is_empty() {
        report.skipped.push(SkippedEntry {
            name: name.to_owned(),
            reason: "Malformed MobaXterm session entry".into(),
        });
        return;
    }
    let fields: Vec<&str> = payload.split('%').collect();
    let field = |idx: usize| -> String {
        fields
            .get(idx)
            .map(|s| decode_moba_tokens(s).trim().to_owned())
            .unwrap_or_default()
    };
    let kind = field(0);
    match kind.as_str() {
        "0" => {
            let host = field(1);
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SSH host".into(),
                });
                return;
            }
            let port = parse_port_or(&field(2), 22);
            let user = field(3);
            let x11 = matches!(field(4).as_str(), "1" | "2");
            let compression = field(5) == "1";
            let remote_command = strip_controls(&field(6));
            let jump = build_moba_jump_chain(&field(7), &field(8), &field(9));
            let key_candidate = field(14);
            let key = if !key_candidate.is_empty()
                && !matches!(key_candidate.as_str(), "-1" | "0" | "1")
            {
                strip_controls(&key_candidate)
            } else {
                String::new()
            };
            report.profiles.ssh.push(Session {
                name: name.to_owned(),
                group: group.to_owned(),
                host,
                port,
                user,
                key,
                jump,
                x11,
                compression,
                remote_command,
                ..Session::default()
            });
        }
        "1" => {
            let host = field(1);
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing Telnet host".into(),
                });
                return;
            }
            let port = parse_port_or(&field(2), 23);
            match build_ports_network_profile(name, group, "Telnet", &host, port) {
                Ok(profile) => report.profiles.ports.push(profile),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "4" => {
            let host = field(1);
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing RDP host".into(),
                });
                return;
            }
            let port = parse_port_or(&field(2), 3389);
            let (domain, username) = split_domain_user(&field(3));
            report.profiles.rdp.push(RdpProfile {
                name: name.to_owned(),
                group: group.to_owned(),
                host,
                port,
                username,
                domain,
                ..RdpProfile::default()
            });
        }
        "5" => {
            let host = field(1);
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing VNC host".into(),
                });
                return;
            }
            let port = parse_port_or(&field(2), 5900);
            let username = field(3);
            match build_vnc_profile(name, group, &host, port, &username) {
                Ok(profile) => report.profiles.vnc.push(profile),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "6" => {
            let host = field(1);
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing FTP host".into(),
                });
                return;
            }
            let port = parse_port_or(&field(2), 21);
            let raw_user = field(3);
            let user = if raw_user.is_empty() {
                "anonymous".into()
            } else {
                raw_user
            };
            let security = match field(5).as_str() {
                "1" => FtpSecurity::Explicit,
                "2" => FtpSecurity::Implicit,
                _ => FtpSecurity::Plain,
            };
            report.profiles.ftp.push(FtpProfile {
                name: name.to_owned(),
                group: group.to_owned(),
                host,
                port,
                user,
                security,
                protocol: FtpProtocol::Ftp,
                ..FtpProfile::default()
            });
        }
        "7" => {
            let host = field(1);
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SFTP host".into(),
                });
                return;
            }
            let port = parse_port_or(&field(2), 22);
            let user = field(3);
            if user.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "SFTP profile requires username".into(),
                });
                return;
            }
            let key_candidate = if !field(14).is_empty()
                && !matches!(field(14).as_str(), "-1" | "0" | "1")
            {
                field(14)
            } else {
                String::new()
            };
            report.profiles.ftp.push(FtpProfile {
                name: name.to_owned(),
                group: group.to_owned(),
                host,
                port,
                user,
                protocol: FtpProtocol::Sftp,
                key: strip_controls(&key_candidate),
                ..FtpProfile::default()
            });
        }
        "8" => {
            let device = field(1);
            if device.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing Serial device".into(),
                });
                return;
            }
            let baud = field(2)
                .parse::<u32>()
                .ok()
                .filter(|&b| (50..=4_000_000).contains(&b))
                .unwrap_or(9600);
            let data_bits = match field(3).as_str() {
                "5" => 5,
                "6" => 6,
                "7" => 7,
                _ => 8,
            };
            let stop_bits = match field(4).as_str() {
                "2" => 2,
                _ => 1,
            };
            let parity = match field(5).to_ascii_lowercase().as_str() {
                "1" | "odd" => "Odd",
                "2" | "even" => "Even",
                _ => "None",
            };
            let flow = match field(6).to_ascii_lowercase().as_str() {
                "1" | "hardware" | "rts/cts" => "Hardware",
                "2" | "software" | "xon/xoff" => "Software",
                _ => "None",
            };
            match build_ports_serial_profile(name, group, &device, baud, data_bits, stop_bits, parity, flow) {
                Ok(profile) => report.profiles.ports.push(profile),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "14" => {
            let bucket = field(1);
            let region = sanitize_s3_region(&field(2));
            if bucket.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing S3 bucket".into(),
                });
                return;
            }
            report.profiles.s3.push(S3Profile {
                name: name.to_owned(),
                group: group.to_owned(),
                region,
                bucket,
                credential_name: None,
                endpoint_url: String::new(),
                force_path_style: false,
            });
        }
        other => {
            report.skipped.push(SkippedEntry {
                name: name.to_owned(),
                reason: format!("Unsupported MobaXterm session type '{other}'"),
            });
        }
    }
}

fn build_moba_jump_chain(hosts_raw: &str, ports_raw: &str, users_raw: &str) -> String {
    let hosts: Vec<&str> = hosts_raw
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if hosts.is_empty() {
        return String::new();
    }
    let ports: Vec<&str> = ports_raw.split('|').map(str::trim).collect();
    let users: Vec<&str> = users_raw.split('|').map(str::trim).collect();
    let mut hops = Vec::with_capacity(hosts.len());
    for (idx, host) in hosts.iter().enumerate() {
        let user = users.get(idx).copied().unwrap_or("");
        let port = ports
            .get(idx)
            .copied()
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|&p| p > 0 && p != 22);
        let mut hop = String::new();
        if !user.is_empty() {
            hop.push_str(user);
            hop.push('@');
        }
        if host.contains(':') && !host.starts_with('[') {
            hop.push('[');
            hop.push_str(host);
            hop.push(']');
        } else {
            hop.push_str(host);
        }
        if let Some(p) = port {
            hop.push(':');
            hop.push_str(&p.to_string());
        }
        hops.push(hop);
    }
    hops.join(",")
}

pub fn import_putty_path(path: &Path) -> Result<ImportReport> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        !meta.file_type().is_symlink(),
        "{}",
        crate::i18n::text("msg.8711f6e8cd5673de")
    );
    if meta.is_dir() {
        return import_putty_directory(path);
    }
    let bytes = read_bounded_file(path)?;
    parse_putty_reg_bytes(&bytes)
}

fn import_putty_directory(dir: &Path) -> Result<ImportReport> {
    let mut report = ImportReport::new(ImportFormat::Putty);
    let mut total_bytes = 0usize;
    let mut entries: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if report.at_limit() {
            report
                .warnings
                .push(crate::i18n::text("msg.b08e031c23e21baf").to_owned());
            break;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let len = meta.len() as usize;
        if total_bytes.saturating_add(len) > MAX_INPUT_BYTES {
            report
                .warnings
                .push(crate::i18n::text("msg.ac57f66b5940fc04").to_owned());
            break;
        }
        total_bytes += len;
        let Ok(bytes) = read_bounded_file(&path) else {
            continue;
        };
        let Ok(text) = decode_text_bytes(&bytes) else {
            continue;
        };
        let raw_name = entry.file_name().to_string_lossy().into_owned();
        let name = sanitize_label(&percent_decode_lossy(&raw_name));
        let mut kv = BTreeMap::new();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                if is_secret_key(key) {
                    continue;
                }
                kv.insert(key.to_owned(), v.trim().to_owned());
            }
        }
        convert_putty_session(&name, &kv, &mut report);
    }
    report.recount();
    Ok(report)
}

pub fn parse_putty_reg_bytes(bytes: &[u8]) -> Result<ImportReport> {
    let text = decode_text_bytes(bytes)?;
    let mut report = ImportReport::new(ImportFormat::Putty);
    let unfolded = unfold_reg_lines(&text);
    let mut current_session: Option<String> = None;
    let mut current_kv: BTreeMap<String, String> = BTreeMap::new();
    for line in unfolded {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if let Some(name) = current_session.take() {
                if !report.at_limit() {
                    convert_putty_session(&name, &current_kv, &mut report);
                }
                current_kv.clear();
            }
            let header = &trimmed[1..trimmed.len() - 1];
            let lower = header.to_ascii_lowercase();
            if let Some(pos) = lower.find("\\putty\\sessions\\") {
                let raw_name = &header[pos + "\\putty\\sessions\\".len()..];
                if !raw_name.is_empty() && !raw_name.contains('\\') {
                    current_session = Some(sanitize_label(&percent_decode_lossy(raw_name)));
                }
            }
            continue;
        }
        if current_session.is_none() {
            continue;
        }
        if let Some((raw_k, raw_v)) = split_reg_kv(trimmed) {
            if is_secret_key(&raw_k) {
                continue;
            }
            if let Some(parsed_v) = parse_reg_value(raw_v) {
                current_kv.insert(raw_k, parsed_v);
            }
        }
    }
    if let Some(name) = current_session.take() {
        if !report.at_limit() {
            convert_putty_session(&name, &current_kv, &mut report);
        }
    }
    report.recount();
    Ok(report)
}

fn unfold_reg_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut buffer = String::new();
    let mut continuing = false;
    for raw in text.lines() {
        let stripped = raw.trim_end_matches('\r');
        if continuing {
            let chunk = stripped.trim_start();
            if let Some(without_slash) = chunk.strip_suffix('\\') {
                buffer.push_str(without_slash);
            } else {
                buffer.push_str(chunk);
                lines.push(std::mem::take(&mut buffer));
                continuing = false;
            }
        } else if let Some(without_slash) = stripped.strip_suffix('\\') {
            buffer.clear();
            buffer.push_str(without_slash);
            continuing = true;
        } else {
            lines.push(stripped.to_owned());
        }
    }
    if !buffer.is_empty() {
        lines.push(buffer);
    }
    lines
}

fn split_reg_kv(line: &str) -> Option<(String, &str)> {
    let rest = line.strip_prefix('"')?;
    let mut key = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, next)) = chars.next() {
                key.push(next);
            }
        } else if ch == '"' {
            let after = rest[idx + 1..].trim_start();
            let value = after.strip_prefix('=')?.trim();
            return Some((key, value));
        } else {
            key.push(ch);
        }
    }
    None
}

fn parse_reg_value(raw: &str) -> Option<String> {
    if let Some(hex) = raw.strip_prefix("dword:") {
        let val = u32::from_str_radix(hex.trim(), 16).ok()?;
        return Some(val.to_string());
    }
    if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(ch);
            }
        }
        return Some(out);
    }
    None
}

fn convert_putty_session(name: &str, kv: &BTreeMap<String, String>, report: &mut ImportReport) {
    if name.is_empty() {
        return;
    }
    let get = |k: &str| kv.get(k).map(|s| s.trim()).unwrap_or("");
    let protocol = get("Protocol").to_ascii_lowercase();
    let raw_host = get("HostName");
    let serial_line = get("SerialLine");
    if name.eq_ignore_ascii_case("Default Settings") && raw_host.is_empty() && serial_line.is_empty()
    {
        return;
    }
    let effective_proto = if protocol.is_empty() {
        if !serial_line.is_empty() && raw_host.is_empty() {
            "serial"
        } else {
            "ssh"
        }
    } else {
        protocol.as_str()
    };
    match effective_proto {
        "ssh" => {
            if raw_host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing PuTTY SSH HostName".into(),
                });
                return;
            }
            let (inline_user, host) = match raw_host.rsplit_once('@') {
                Some((u, h)) => (u.trim(), h.trim()),
                None => ("", raw_host),
            };
            let explicit_user = get("UserName");
            let user = if !explicit_user.is_empty() {
                explicit_user.to_owned()
            } else {
                inline_user.to_owned()
            };
            let port = parse_port_or(get("PortNumber"), 22);
            let key = strip_controls(get("PublicKeyFile"));
            let compression = get("Compression") == "1";
            let x11 = get("X11Forward") == "1";
            let keepalive_seconds = get("PingIntervalSecs").parse::<u16>().unwrap_or(0);
            let remote_command = strip_controls(get("RemoteCommand"));
            let proxy_method = get("ProxyMethod").parse::<u32>().unwrap_or(0);
            let mut file_proxy = None;
            let mut terminal_proxy = false;
            match proxy_method {
                0 => {}
                1 | 2 | 3 => {
                    let phost = get("ProxyHost");
                    let pport = parse_port_or(get("ProxyPort"), 1080);
                    if phost.is_empty() {
                        report.skipped.push(SkippedEntry {
                            name: name.to_owned(),
                            reason: "PuTTY proxy enabled without ProxyHost".into(),
                        });
                        return;
                    }
                    let kind = match proxy_method {
                        1 => ProxyKind::Socks4,
                        2 => ProxyKind::Socks5,
                        _ => ProxyKind::Http,
                    };
                    file_proxy = Some(SshProxy {
                        kind,
                        host: phost.to_owned(),
                        port: pport,
                        username: get("ProxyUsername").to_owned(),
                        ..SshProxy::default()
                    });
                    terminal_proxy = true;
                }
                _ => {
                    report.skipped.push(SkippedEntry {
                        name: name.to_owned(),
                        reason: format!(
                            "PuTTY ProxyMethod={proxy_method} (local/telnet proxy command) skipped to avoid bypassing proxy"
                        ),
                    });
                    return;
                }
            }
            if !get("PortForwardings").is_empty() {
                report.unsupported_fields.insert("PortForwardings".into());
            }
            report.profiles.ssh.push(Session {
                name: name.to_owned(),
                host: host.to_owned(),
                port,
                user,
                key,
                compression,
                x11,
                keepalive_seconds,
                remote_command,
                file_proxy,
                terminal_proxy,
                ..Session::default()
            });
        }
        "telnet" => {
            if raw_host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing PuTTY Telnet HostName".into(),
                });
                return;
            }
            let port = parse_port_or(get("PortNumber"), 23);
            match build_ports_network_profile(name, "", "Telnet", raw_host, port) {
                Ok(p) => report.profiles.ports.push(p),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "raw" => {
            if raw_host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing PuTTY Raw HostName".into(),
                });
                return;
            }
            let port = parse_port_or(get("PortNumber"), 23);
            match build_ports_network_profile(name, "", "Tcp", raw_host, port) {
                Ok(p) => report.profiles.ports.push(p),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "serial" => {
            if serial_line.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing PuTTY SerialLine".into(),
                });
                return;
            }
            let baud = get("SerialSpeed")
                .parse::<u32>()
                .ok()
                .filter(|&b| (50..=4_000_000).contains(&b))
                .unwrap_or(9600);
            let data_bits = match get("SerialDataBits") {
                "5" => 5,
                "6" => 6,
                "7" => 7,
                _ => 8,
            };
            let stop_bits = match get("SerialStopHalfbits") {
                "4" => 2,
                _ => 1,
            };
            let parity = match get("SerialParity") {
                "1" => "Odd",
                "2" => "Even",
                _ => "None",
            };
            let flow = match get("SerialFlowControl") {
                "1" => "Software",
                "2" => "Hardware",
                _ => "None",
            };
            match build_ports_serial_profile(
                name,
                "",
                serial_line,
                baud,
                data_bits,
                stop_bits,
                parity,
                flow,
            ) {
                Ok(p) => report.profiles.ports.push(p),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        other => {
            report.skipped.push(SkippedEntry {
                name: name.to_owned(),
                reason: format!("Unsupported PuTTY protocol '{other}'"),
            });
        }
    }
}

pub fn import_securecrt_path(path: &Path) -> Result<ImportReport> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        !meta.file_type().is_symlink(),
        "{}",
        crate::i18n::text("msg.8711f6e8cd5673de")
    );
    if meta.is_dir() {
        return import_securecrt_directory(path);
    }
    let bytes = read_bounded_file(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "ini" {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Session");
        let text = decode_text_bytes(&bytes)?;
        let mut report = ImportReport::new(ImportFormat::SecureCrt);
        let kv = parse_securecrt_ini_kv(&text);
        convert_securecrt_session(&sanitize_label(name), "", &kv, &mut report);
        report.recount();
        return Ok(report);
    }
    parse_securecrt_xml_bytes(&bytes)
}

fn import_securecrt_directory(root: &Path) -> Result<ImportReport> {
    let mut report = ImportReport::new(ImportFormat::SecureCrt);
    let mut total_bytes = 0usize;
    walk_securecrt_dir(root, root, 0, &mut total_bytes, &mut report)?;
    report.recount();
    Ok(report)
}

fn walk_securecrt_dir(
    root: &Path,
    current: &Path,
    depth: usize,
    total_bytes: &mut usize,
    report: &mut ImportReport,
) -> Result<()> {
    if depth > MAX_DIR_DEPTH || report.at_limit() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(current)?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if report.at_limit() {
            report
                .warnings
                .push(crate::i18n::text("msg.b08e031c23e21baf").to_owned());
            return Ok(());
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_securecrt_dir(root, &path, depth + 1, total_bytes, report)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let is_ini = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ini"));
        if !is_ini {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if stem.is_empty()
            || stem.eq_ignore_ascii_case("Default")
            || stem.eq_ignore_ascii_case("__FolderData__")
        {
            continue;
        }
        let len = meta.len() as usize;
        if total_bytes.saturating_add(len) > MAX_INPUT_BYTES {
            report
                .warnings
                .push(crate::i18n::text("msg.ac57f66b5940fc04").to_owned());
            return Ok(());
        }
        *total_bytes += len;
        let Ok(bytes) = read_bounded_file(&path) else {
            continue;
        };
        let Ok(text) = decode_text_bytes(&bytes) else {
            continue;
        };
        let rel_group = current
            .strip_prefix(root)
            .ok()
            .map(|p| {
                p.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let kv = parse_securecrt_ini_kv(&text);
        convert_securecrt_session(&sanitize_label(stem), &normalize_group(&rel_group), &kv, report);
    }
    Ok(())
}

fn parse_securecrt_ini_kv(text: &str) -> BTreeMap<String, String> {
    let mut kv = BTreeMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("S:\"") {
            if let Some((key, val)) = rest.split_once("\"=") {
                if !is_secret_key(key) {
                    kv.insert(key.to_owned(), val.trim().to_owned());
                }
            }
        } else if let Some(rest) = line.strip_prefix("D:\"") {
            if let Some((key, val)) = rest.split_once("\"=") {
                if !is_secret_key(key) {
                    if let Ok(num) = u32::from_str_radix(val.trim(), 16) {
                        kv.insert(key.to_owned(), num.to_string());
                    }
                }
            }
        }
    }
    kv
}

struct XmlKeyFrame {
    name: String,
    is_sessions_root: bool,
    kv: BTreeMap<String, String>,
    had_child_keys: bool,
}

pub fn parse_securecrt_xml_bytes(bytes: &[u8]) -> Result<ImportReport> {
    let text = decode_text_bytes(bytes)?;
    let lower_scan = text.to_ascii_lowercase();
    if lower_scan.contains("<!doctype") || lower_scan.contains("<!entity") {
        bail!(
            "{}",
            crate::i18n::text(
                "msg.aeb8603ca6e1ec71"
            )
        );
    }
    let mut report = ImportReport::new(ImportFormat::SecureCrt);
    let mut depth = 0usize;
    let mut key_stack: Vec<XmlKeyFrame> = Vec::new();
    let mut active_value: Option<(String, String, bool)> = None;
    let mut pos = 0usize;
    let src = text.as_bytes();
    while pos < src.len() {
        if src[pos] == b'<' {
            if text[pos..].starts_with("<!--") {
                let Some(end) = text[pos + 4..].find("-->") else {
                    bail!(
                        "{}",
                        crate::i18n::text("msg.bccc112343de919b")
                    );
                };
                pos += 4 + end + 3;
                continue;
            }
            if text[pos..].starts_with("<?") {
                let Some(end) = text[pos + 2..].find("?>") else {
                    bail!(
                        "{}",
                        crate::i18n::text("msg.6b2662270083b076")
                    );
                };
                pos += 2 + end + 2;
                continue;
            }
            if text[pos..].starts_with("<![CDATA[") {
                let Some(end) = text[pos + 9..].find("]]>") else {
                    bail!(
                        "{}",
                        crate::i18n::text("msg.0b4c7d45afc7e4d9")
                    );
                };
                let chunk = &text[pos + 9..pos + 9 + end];
                if let Some((_, buf, _)) = &mut active_value {
                    buf.push_str(chunk);
                }
                pos += 9 + end + 3;
                continue;
            }
            if text[pos..].starts_with("<!") {
                bail!(
                    "{}",
                    crate::i18n::text(
                        "msg.aeb8603ca6e1ec71"
                    )
                );
            }
            let Some(rel_end) = find_tag_end(&text[pos + 1..]) else {
                bail!("{}", crate::i18n::text("msg.0a9e404b37e1405b"));
            };
            let raw_tag = text[pos + 1..pos + 1 + rel_end].trim();
            pos += 1 + rel_end + 1;
            if raw_tag.is_empty() {
                continue;
            }
            if let Some(close_name) = raw_tag.strip_prefix('/') {
                let close_name = close_name.trim().to_ascii_lowercase();
                if depth == 0 {
                    bail!("{}", crate::i18n::text("msg.e1934b3dcd2b2a69"));
                }
                depth -= 1;
                if matches!(close_name.as_str(), "string" | "dword") {
                    if let Some((attr_name, val_buf, is_dword)) = active_value.take() {
                        if let Some(frame) = key_stack.last_mut() {
                            if !is_secret_key(&attr_name) {
                                let cleaned = if is_dword {
                                    parse_xml_dword(val_buf.trim()).unwrap_or_default()
                                } else {
                                    val_buf.trim().to_owned()
                                };
                                frame.kv.insert(attr_name, cleaned);
                            }
                        }
                    }
                } else if close_name == "key" {
                    if let Some(frame) = key_stack.pop() {
                        finalize_xml_key_frame(&key_stack, frame, &mut report);
                    }
                }
            } else {
                let self_closing = raw_tag.ends_with('/');
                let body = raw_tag.strip_suffix('/').unwrap_or(raw_tag).trim();
                let (tag_name, attrs) = split_xml_tag_name(body);
                let tag_lower = tag_name.to_ascii_lowercase();
                if !self_closing {
                    depth += 1;
                    ensure!(
                        depth <= MAX_XML_DEPTH,
                        "{}",
                        crate::tr_format!("msg.53cf1d72cfd0d014", max = MAX_XML_DEPTH)
                    );
                }
                match tag_lower.as_str() {
                    "key" => {
                        let attr_name = extract_xml_attr(attrs, "name")?;
                        if let Some(parent) = key_stack.last_mut() {
                            parent.had_child_keys = true;
                        }
                        let is_sessions_root = attr_name.eq_ignore_ascii_case("Sessions")
                            && !key_stack.iter().any(|f| f.is_sessions_root);
                        let frame = XmlKeyFrame {
                            name: attr_name,
                            is_sessions_root,
                            kv: BTreeMap::new(),
                            had_child_keys: false,
                        };
                        if self_closing {
                            finalize_xml_key_frame(&key_stack, frame, &mut report);
                        } else {
                            key_stack.push(frame);
                        }
                    }
                    "string" | "dword" => {
                        let attr_name = extract_xml_attr(attrs, "name")?;
                        if self_closing {
                            if let Some(frame) = key_stack.last_mut() {
                                if !is_secret_key(&attr_name) {
                                    frame.kv.insert(attr_name, String::new());
                                }
                            }
                        } else {
                            active_value = Some((attr_name, String::new(), tag_lower == "dword"));
                        }
                    }
                    "array" => {
                        let attr_name = extract_xml_attr(attrs, "name")?;
                        if !attr_name.is_empty() && !is_secret_key(&attr_name) {
                            report.unsupported_fields.insert(attr_name);
                        }
                    }
                    _ => {}
                }
            }
        } else {
            let next_lt = text[pos..].find('<').map(|i| pos + i).unwrap_or(text.len());
            let raw_text = &text[pos..next_lt];
            pos = next_lt;
            if let Some((_, buf, _)) = &mut active_value {
                let decoded = unescape_xml_strict(raw_text)?;
                buf.push_str(&decoded);
            } else if raw_text.contains('&') {
                let _ = unescape_xml_strict(raw_text)?;
            }
        }
    }
    report.recount();
    Ok(report)
}

fn finalize_xml_key_frame(
    parent_stack: &[XmlKeyFrame],
    frame: XmlKeyFrame,
    report: &mut ImportReport,
) {
    if frame.is_sessions_root || frame.had_child_keys || frame.kv.is_empty() {
        return;
    }
    let Some(sessions_idx) = parent_stack.iter().position(|f| f.is_sessions_root) else {
        return;
    };
    if frame.name.eq_ignore_ascii_case("Default") {
        return;
    }
    if report.at_limit() {
        return;
    }
    let group = parent_stack[sessions_idx + 1..]
        .iter()
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>()
        .join("/");
    convert_securecrt_session(
        &sanitize_label(&frame.name),
        &normalize_group(&group),
        &frame.kv,
        report,
    );
}

fn convert_securecrt_session(
    name: &str,
    group: &str,
    kv: &BTreeMap<String, String>,
    report: &mut ImportReport,
) {
    if name.is_empty() {
        return;
    }
    let get = |k: &str| kv.get(k).map(|s| s.trim()).unwrap_or("");
    let firewall = get("Firewall Name");
    if !firewall.is_empty() && !firewall.eq_ignore_ascii_case("None") {
        report.skipped.push(SkippedEntry {
            name: name.to_owned(),
            reason: format!(
                "SecureCRT session uses Firewall '{firewall}'; skipped to avoid bypassing jump/proxy"
            ),
        });
        return;
    }
    let proto = get("Protocol Name").to_ascii_lowercase();
    let host = get("Hostname");
    let com_port = if !get("Com Port").is_empty() {
        get("Com Port")
    } else if proto == "serial" {
        get("Port")
    } else {
        ""
    };
    if proto.is_empty() && host.is_empty() && com_port.is_empty() {
        return;
    }
    let effective = if proto.is_empty() {
        if !com_port.is_empty() && host.is_empty() {
            "serial"
        } else {
            "ssh2"
        }
    } else {
        proto.as_str()
    };
    match effective {
        "ssh2" | "ssh1" => {
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SecureCRT SSH Hostname".into(),
                });
                return;
            }
            let port_str = if !get("[SSH2] Port").is_empty() {
                get("[SSH2] Port")
            } else if !get("[SSH1] Port").is_empty() {
                get("[SSH1] Port")
            } else {
                get("Port")
            };
            let port = parse_port_or(port_str, 22);
            let user = get("Username").to_owned();
            let raw_key = if !get("Identity Filename V2").is_empty() {
                get("Identity Filename V2")
            } else {
                get("Identity Filename")
            };
            let key = strip_controls(raw_key);
            let x11 = get("Forward X11") == "1";
            let compression = get("Compression Level").parse::<u32>().unwrap_or(0) > 0;
            report.profiles.ssh.push(Session {
                name: name.to_owned(),
                group: group.to_owned(),
                host: host.to_owned(),
                port,
                user,
                key,
                x11,
                compression,
                ..Session::default()
            });
        }
        "sftp" => {
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SecureCRT SFTP Hostname".into(),
                });
                return;
            }
            let user = get("Username").to_owned();
            if user.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "SecureCRT SFTP session requires Username".into(),
                });
                return;
            }
            let port = parse_port_or(
                if !get("[SSH2] Port").is_empty() {
                    get("[SSH2] Port")
                } else {
                    get("Port")
                },
                22,
            );
            report.profiles.ftp.push(FtpProfile {
                name: name.to_owned(),
                group: group.to_owned(),
                host: host.to_owned(),
                port,
                user,
                protocol: FtpProtocol::Sftp,
                ..FtpProfile::default()
            });
        }
        "telnet/ssl" => {
            report.skipped.push(SkippedEntry {
                name: name.to_owned(),
                reason: "SecureCRT Telnet/SSL is not supported (refusing downgrade to unencrypted Telnet)".into(),
            });
            return;
        }
        "telnet" => {
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SecureCRT Telnet Hostname".into(),
                });
                return;
            }
            let port = parse_port_or(get("Port"), 23);
            match build_ports_network_profile(name, group, "Telnet", host, port) {
                Ok(p) => report.profiles.ports.push(p),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "raw" => {
            if host.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SecureCRT Raw Hostname".into(),
                });
                return;
            }
            let port = parse_port_or(get("Port"), 23);
            match build_ports_network_profile(name, group, "Tcp", host, port) {
                Ok(p) => report.profiles.ports.push(p),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        "serial" => {
            if com_port.is_empty() {
                report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: "Missing SecureCRT Serial port".into(),
                });
                return;
            }
            let baud = get("Baud Rate")
                .parse::<u32>()
                .ok()
                .filter(|&b| (50..=4_000_000).contains(&b))
                .unwrap_or(9600);
            let data_bits = match get("Data Bits") {
                "5" => 5,
                "6" => 6,
                "7" => 7,
                _ => 8,
            };
            let stop_bits = match get("Stop Bits") {
                "2" => 2,
                _ => 1,
            };
            let parity = match get("Parity") {
                "1" => "Odd",
                "2" => "Even",
                _ => "None",
            };
            let flow = if get("RTS/CTS Flow Control") == "1" {
                "Hardware"
            } else if get("XON Flow Control") == "1" {
                "Software"
            } else {
                "None"
            };
            match build_ports_serial_profile(
                name, group, com_port, baud, data_bits, stop_bits, parity, flow,
            ) {
                Ok(p) => report.profiles.ports.push(p),
                Err(error) => report.skipped.push(SkippedEntry {
                    name: name.to_owned(),
                    reason: error.to_string(),
                }),
            }
        }
        other => {
            report.skipped.push(SkippedEntry {
                name: name.to_owned(),
                reason: format!("Unsupported SecureCRT protocol '{other}'"),
            });
        }
    }
}

fn find_tag_end(slice: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, &b) in slice.as_bytes().iter().enumerate() {
        match b {
            b'"' | b'\'' if quote == Some(b) => quote = None,
            b'"' | b'\'' if quote.is_none() => quote = Some(b),
            b'>' if quote.is_none() => return Some(idx),
            _ => {}
        }
    }
    None
}

fn split_xml_tag_name(body: &str) -> (&str, &str) {
    match body.find(|c: char| c.is_whitespace()) {
        Some(idx) => (&body[..idx], body[idx..].trim()),
        None => (body, ""),
    }
}

fn extract_xml_attr(attrs: &str, target: &str) -> Result<String> {
    let mut rest = attrs.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else {
            break;
        };
        let key = rest[..eq].trim();
        let after_eq = rest[eq + 1..].trim_start();
        let Some(quote) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') else {
            break;
        };
        let content = &after_eq[quote.len_utf8()..];
        let Some(end_q) = content.find(quote) else {
            bail!("{}", crate::i18n::text("msg.dc31394841107007"));
        };
        let raw_val = &content[..end_q];
        if key.eq_ignore_ascii_case(target) {
            return unescape_xml_strict(raw_val);
        }
        rest = content[end_q + quote.len_utf8()..].trim_start();
    }
    Ok(String::new())
}

fn unescape_xml_strict(raw: &str) -> Result<String> {
    if !raw.contains('&') {
        return Ok(raw.to_owned());
    }
    let mut out = String::with_capacity(raw.len());
    let mut pos = 0usize;
    while pos < raw.len() {
        if let Some(amp_rel) = raw[pos..].find('&') {
            out.push_str(&raw[pos..pos + amp_rel]);
            let after = &raw[pos + amp_rel + 1..];
            let Some(semi) = after.find(';') else {
                bail!(
                    "{}",
                    crate::i18n::text("msg.bbba28c8bbfd1d1d")
                );
            };
            let entity = &after[..semi];
            match entity {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    let code = u32::from_str_radix(&entity[2..], 16).map_err(|_| {
                        anyhow::anyhow!(
                            "{}",
                            crate::i18n::text("msg.e18dcea92be83939")
                        )
                    })?;
                    let ch = char::from_u32(code).ok_or_else(|| {
                        anyhow::anyhow!(
                            "{}",
                            crate::i18n::text("msg.e18dcea92be83939")
                        )
                    })?;
                    out.push(ch);
                }
                _ if entity.starts_with('#') => {
                    let code = entity[1..].parse::<u32>().map_err(|_| {
                        anyhow::anyhow!(
                            "{}",
                            crate::i18n::text("msg.e18dcea92be83939")
                        )
                    })?;
                    let ch = char::from_u32(code).ok_or_else(|| {
                        anyhow::anyhow!(
                            "{}",
                            crate::i18n::text("msg.e18dcea92be83939")
                        )
                    })?;
                    out.push(ch);
                }
                other => {
                    bail!(
                        "{}",
                        crate::tr_format!("msg.acd7054576ae8b72", entity = other)
                    );
                }
            }
            pos += amp_rel + 1 + semi + 1;
        } else {
            out.push_str(&raw[pos..]);
            break;
        }
    }
    Ok(out)
}

fn parse_xml_dword(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok().map(|n| n.to_string())
    } else {
        trimmed.parse::<u32>().ok().map(|n| n.to_string())
    }
}

fn read_bounded_file(path: &Path) -> Result<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "{}",
        crate::i18n::text("msg.e4d6890c68281c3b")
    );
    ensure!(
        meta.len() as usize <= MAX_INPUT_BYTES,
        "{}",
        crate::i18n::text("msg.5e05bffd336eea0e")
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_INPUT_BYTES,
        "{}",
        crate::i18n::text("msg.5e05bffd336eea0e")
    );
    Ok(bytes)
}

pub fn decode_text_bytes(bytes: &[u8]) -> Result<String> {
    ensure!(
        bytes.len() <= MAX_INPUT_BYTES,
        "{}",
        crate::i18n::text("msg.5e05bffd336eea0e")
    );
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok(match std::str::from_utf8(rest) {
            Ok(s) => s.to_owned(),
            Err(_) => encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(rest)
                .0
                .into_owned(),
        });
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]));
        let decoded: String = char::decode_utf16(units)
            .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
        return Ok(decoded);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        let decoded: String = char::decode_utf16(units)
            .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
        return Ok(decoded);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(s.to_owned());
    }
    Ok(encoding_rs::WINDOWS_1252
        .decode_without_bom_handling(bytes)
        .0
        .into_owned())
}

fn build_vnc_profile(
    name: &str,
    group: &str,
    host: &str,
    port: u16,
    username: &str,
) -> Result<crate::vnc::Profile> {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "group": group,
        "host": host,
        "port": port,
        "username": username,
    }))
    .map_err(Into::into)
}

fn build_ports_network_profile(
    name: &str,
    group: &str,
    protocol: &str,
    host: &str,
    port: u16,
) -> Result<crate::ports::Profile> {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "group": group,
        "protocol": protocol,
        "host": host,
        "port": port,
    }))
    .map_err(Into::into)
}

#[allow(clippy::too_many_arguments)]
fn build_ports_serial_profile(
    name: &str,
    group: &str,
    device: &str,
    baud: u32,
    data_bits: u8,
    stop_bits: u8,
    parity: &str,
    flow: &str,
) -> Result<crate::ports::Profile> {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "group": group,
        "protocol": "Serial",
        "device": device,
        "baud": baud,
        "data_bits": data_bits,
        "stop_bits": stop_bits,
        "parity": parity,
        "flow": flow,
    }))
    .map_err(Into::into)
}

fn percent_decode_lossy(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    let src = raw.as_bytes();
    while i < src.len() {
        if src[i] == b'%' && i + 2 < src.len() {
            if let (Some(hi), Some(lo)) = (
                char::from(src[i + 1]).to_digit(16),
                char::from(src[i + 2]).to_digit(16),
            ) {
                bytes.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        bytes.push(src[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("password") || lower.contains("passphrase") || lower.contains("secret")
}

fn parse_port_or(raw: &str, default: u16) -> u16 {
    raw.trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .unwrap_or(default)
}

fn split_domain_user(raw: &str) -> (String, String) {
    match raw.split_once('\\') {
        Some((domain, user)) => (domain.trim().to_owned(), user.trim().to_owned()),
        None => (String::new(), raw.trim().to_owned()),
    }
}

fn sanitize_s3_region(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-')
        .take(64)
        .collect();
    if clean.is_empty() {
        "us-east-1".into()
    } else {
        clean
    }
}

fn strip_controls(raw: &str) -> String {
    raw.chars().filter(|ch| !ch.is_control()).collect()
}

fn sanitize_label(raw: &str) -> String {
    strip_controls(raw).trim().chars().take(256).collect()
}

pub(crate) fn normalize_group(raw: &str) -> String {
    raw.replace('\\', "/")
        .split('/')
        .map(|seg| strip_controls(seg).trim().to_owned())
        .filter(|seg| !seg.is_empty())
        .collect::<Vec<_>>()
        .join("/")
        .chars()
        .take(256)
        .collect()
}

pub fn import_csv_tsv_path(path: &Path) -> Result<ImportReport> {
    let bytes = read_bounded_file(path)?;
    parse_csv_tsv_bytes(&bytes)
}

pub fn parse_csv_tsv_bytes(bytes: &[u8]) -> Result<ImportReport> {
    let text = decode_text_bytes(bytes)?;
    let mut report = ImportReport::new(ImportFormat::CsvTsv);
    let delimiter = detect_csv_delimiter(&text);
    let records = parse_delimited_records(&text, delimiter);
    let mut rows = records
        .into_iter()
        .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    let Some(header_row) = rows.next() else {
        return Ok(report);
    };
    let headers: Vec<String> = header_row
        .into_iter()
        .map(|h| strip_controls(&h).trim().to_ascii_lowercase())
        .collect();

    let find_col = |candidates: &[&str]| -> Option<usize> {
        headers.iter().position(|h| {
            !is_secret_key(h) && candidates.iter().any(|c| h == c)
        })
    };

    let col_name = find_col(&["label", "name", "title", "alias", "session", "host label", "display name"]);
    let col_group = find_col(&["groups", "group", "folder", "path", "tags"]);
    let col_host = find_col(&["hostname/ip", "hostname", "host", "address", "ip", "server", "ip address"]);
    let col_port = find_col(&["port"]);
    let col_user = find_col(&["username", "user", "login"]);
    let col_proto = find_col(&["protocol", "type"]);
    let col_key = find_col(&["ssh key", "key", "identity", "identityfile", "key path", "private key path"]);
    let col_jump = find_col(&["jump", "proxyjump", "bastion"]);
    let col_domain = find_col(&["domain"]);

    for (row_idx, row) in rows.enumerate() {
        if report.at_limit() {
            report
                .warnings
                .push(crate::tr_format!("msg.74b98f4126b8314a", limit = MAX_PROFILES));
            break;
        }
        let get = |col: Option<usize>| -> String {
            col.and_then(|idx| row.get(idx))
                .map(|v| strip_controls(v).trim().to_owned())
                .unwrap_or_default()
        };
        let host = get(col_host);
        let raw_name = get(col_name);
        let name = if raw_name.is_empty() {
            if host.is_empty() {
                format!("Row {}", row_idx + 2)
            } else {
                sanitize_label(&host)
            }
        } else {
            sanitize_label(&raw_name)
        };
        if host.is_empty() {
            report.skipped.push(SkippedEntry {
                name,
                reason: crate::i18n::text("msg.61840376ddae30da").to_owned(),
            });
            continue;
        }
        let group = normalize_group(&get(col_group));
        let user = get(col_user);
        let proto = get(col_proto).to_ascii_lowercase();
        let effective_proto = if proto.is_empty() { "ssh" } else { proto.as_str() };
        match effective_proto {
            "ssh" | "ssh2" | "mosh" => {
                let port = parse_port_or(&get(col_port), 22);
                let key = get(col_key);
                let jump = get(col_jump);
                report.profiles.ssh.push(Session {
                    name,
                    group,
                    host,
                    port,
                    user,
                    key,
                    jump,
                    ..Session::default()
                });
            }
            "sftp" => {
                if user.is_empty() {
                    report.skipped.push(SkippedEntry {
                        name,
                        reason: crate::i18n::text("msg.26b57a0b7234b6f6").to_owned(),
                    });
                    continue;
                }
                let port = parse_port_or(&get(col_port), 22);
                let key = get(col_key);
                report.profiles.ftp.push(FtpProfile {
                    name,
                    group,
                    host,
                    port,
                    user,
                    key,
                    protocol: FtpProtocol::Sftp,
                    ..FtpProfile::default()
                });
            }
            "ftp" | "ftps" => {
                let port = parse_port_or(&get(col_port), 21);
                let effective_user = if user.is_empty() {
                    "anonymous".into()
                } else {
                    user
                };
                let security = if effective_proto == "ftps" {
                    FtpSecurity::Explicit
                } else {
                    FtpSecurity::Plain
                };
                report.profiles.ftp.push(FtpProfile {
                    name,
                    group,
                    host,
                    port,
                    user: effective_user,
                    security,
                    protocol: FtpProtocol::Ftp,
                    ..FtpProfile::default()
                });
            }
            "rdp" => {
                let port = parse_port_or(&get(col_port), 3389);
                let explicit_domain = get(col_domain);
                let (domain, username) = if !explicit_domain.is_empty() {
                    (explicit_domain, user)
                } else {
                    split_domain_user(&user)
                };
                report.profiles.rdp.push(RdpProfile {
                    name,
                    group,
                    host,
                    port,
                    username,
                    domain,
                    ..RdpProfile::default()
                });
            }
            "vnc" => {
                let port = parse_port_or(&get(col_port), 5900);
                match build_vnc_profile(&name, &group, &host, port, &user) {
                    Ok(profile) => report.profiles.vnc.push(profile),
                    Err(error) => report.skipped.push(SkippedEntry {
                        name,
                        reason: error.to_string(),
                    }),
                }
            }
            "telnet" => {
                let port = parse_port_or(&get(col_port), 23);
                match build_ports_network_profile(&name, &group, "Telnet", &host, port) {
                    Ok(profile) => report.profiles.ports.push(profile),
                    Err(error) => report.skipped.push(SkippedEntry {
                        name,
                        reason: error.to_string(),
                    }),
                }
            }
            other => {
                report.skipped.push(SkippedEntry {
                    name,
                    reason: crate::tr_format!("msg.a5c589b4d7985eeb", protocol = other),
                });
            }
        }
    }
    report.recount();
    Ok(report)
}

fn detect_csv_delimiter(text: &str) -> u8 {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut tabs = 0usize;
    let mut commas = 0usize;
    let mut semis = 0usize;
    let mut in_quotes = false;
    for b in first_line.bytes() {
        match b {
            b'"' => in_quotes = !in_quotes,
            b'\t' if !in_quotes => tabs += 1,
            b',' if !in_quotes => commas += 1,
            b';' if !in_quotes => semis += 1,
            _ => {}
        }
    }
    if tabs > 0 && tabs >= commas {
        b'\t'
    } else if commas > 0 {
        b','
    } else if semis > 0 {
        b';'
    } else {
        b','
    }
}

fn parse_delimited_records(text: &str, delimiter: u8) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    let delim_char = delimiter as char;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cell.push(ch);
            }
        } else if ch == '"' && cell.is_empty() {
            in_quotes = true;
        } else if ch == delim_char {
            row.push(std::mem::take(&mut cell));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut cell));
            records.push(std::mem::take(&mut row));
        } else if ch == '\n' {
            row.push(std::mem::take(&mut cell));
            records.push(std::mem::take(&mut row));
        } else {
            cell.push(ch);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        records.push(row);
    }
    records
}

#[derive(Default)]
struct RdgServerBuilder {
    host: String,
    display_name: String,
    username: String,
    domain: String,
    port: u16,
}

pub fn import_rdcman_path(path: &Path) -> Result<ImportReport> {
    let bytes = read_bounded_file(path)?;
    parse_rdcman_bytes(&bytes)
}

pub fn parse_rdcman_bytes(bytes: &[u8]) -> Result<ImportReport> {
    let text = decode_text_bytes(bytes)?;
    let lower_scan = text.to_ascii_lowercase();
    if lower_scan.contains("<!doctype") || lower_scan.contains("<!entity") {
        bail!("{}", crate::i18n::text("msg.aeb8603ca6e1ec71"));
    }
    let mut report = ImportReport::new(ImportFormat::RdcMan);
    let mut depth = 0usize;
    let mut tag_stack: Vec<String> = Vec::new();
    let mut group_stack: Vec<String> = Vec::new();
    let mut current_server: Option<RdgServerBuilder> = None;
    let mut text_buf = String::new();
    let mut pos = 0usize;
    let src = text.as_bytes();

    while pos < src.len() {
        if src[pos] == b'<' {
            if text[pos..].starts_with("<!--") {
                let Some(end) = text[pos + 4..].find("-->") else {
                    bail!("{}", crate::i18n::text("msg.bccc112343de919b"));
                };
                pos += 4 + end + 3;
                continue;
            }
            if text[pos..].starts_with("<?") {
                let Some(end) = text[pos + 2..].find("?>") else {
                    bail!("{}", crate::i18n::text("msg.6b2662270083b076"));
                };
                pos += 2 + end + 2;
                continue;
            }
            if text[pos..].starts_with("<![CDATA[") {
                let Some(end) = text[pos + 9..].find("]]>") else {
                    bail!("{}", crate::i18n::text("msg.0b4c7d45afc7e4d9"));
                };
                text_buf.push_str(&text[pos + 9..pos + 9 + end]);
                pos += 9 + end + 3;
                continue;
            }
            if text[pos..].starts_with("<!") {
                bail!("{}", crate::i18n::text("msg.aeb8603ca6e1ec71"));
            }
            let Some(rel_end) = find_tag_end(&text[pos + 1..]) else {
                bail!("{}", crate::i18n::text("msg.0a9e404b37e1405b"));
            };
            let raw_tag = text[pos + 1..pos + 1 + rel_end].trim();
            pos += 1 + rel_end + 1;
            if raw_tag.is_empty() {
                continue;
            }
            if let Some(close_raw) = raw_tag.strip_prefix('/') {
                let close_name = close_raw.trim().to_ascii_lowercase();
                if depth == 0 {
                    bail!("{}", crate::i18n::text("msg.e1934b3dcd2b2a69"));
                }
                depth -= 1;
                let value = strip_controls(text_buf.trim());
                text_buf.clear();
                let parent = tag_stack
                    .len()
                    .checked_sub(2)
                    .and_then(|idx| tag_stack.get(idx))
                    .map(String::as_str)
                    .unwrap_or("");
                let grand = tag_stack
                    .len()
                    .checked_sub(3)
                    .and_then(|idx| tag_stack.get(idx))
                    .map(String::as_str)
                    .unwrap_or("");

                if !is_secret_key(&close_name) {
                    if let Some(server) = current_server.as_mut() {
                        match (parent, close_name.as_str()) {
                            ("properties", "name") => server.host = value,
                            ("properties", "displayname") => server.display_name = value,
                            ("logoncredentials", "username") => server.username = value,
                            ("logoncredentials", "domain") => server.domain = value,
                            ("connectionsettings", "port") => {
                                server.port = parse_port_or(&value, 3389);
                            }
                            _ => {}
                        }
                    } else if parent == "properties"
                        && grand == "group"
                        && close_name == "name"
                    {
                        if let Some(slot) = group_stack.last_mut() {
                            *slot = sanitize_label(&value);
                        }
                    }
                }

                if close_name == "server" {
                    if let Some(server) = current_server.take() {
                        if !report.at_limit() {
                            let host = server.host.trim().to_owned();
                            let name = if server.display_name.trim().is_empty() {
                                sanitize_label(&host)
                            } else {
                                sanitize_label(&server.display_name)
                            };
                            if host.is_empty() {
                                report.skipped.push(SkippedEntry {
                                    name: if name.is_empty() {
                                        "RDCMan".into()
                                    } else {
                                        name
                                    },
                                    reason: crate::i18n::text("msg.4034622fb2b1f716").to_owned(),
                                });
                            } else {
                                let group_path = group_stack
                                    .iter()
                                    .filter(|g| !g.is_empty())
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join("/");
                                report.profiles.rdp.push(RdpProfile {
                                    name,
                                    group: normalize_group(&group_path),
                                    host,
                                    port: if server.port == 0 { 3389 } else { server.port },
                                    username: server.username,
                                    domain: server.domain,
                                    ..RdpProfile::default()
                                });
                            }
                        }
                    }
                } else if close_name == "group" {
                    group_stack.pop();
                }
                tag_stack.pop();
            } else {
                let self_closing = raw_tag.ends_with('/');
                let body = raw_tag.strip_suffix('/').unwrap_or(raw_tag).trim();
                let (tag_name, _attrs) = split_xml_tag_name(body);
                let tag_lower = tag_name.to_ascii_lowercase();
                text_buf.clear();
                if !self_closing {
                    depth += 1;
                    ensure!(
                        depth <= MAX_XML_DEPTH,
                        "{}",
                        crate::tr_format!("msg.53cf1d72cfd0d014", max = MAX_XML_DEPTH)
                    );
                    if tag_lower == "group" {
                        group_stack.push(String::new());
                    } else if tag_lower == "server" {
                        current_server = Some(RdgServerBuilder {
                            port: 3389,
                            ..RdgServerBuilder::default()
                        });
                    }
                    tag_stack.push(tag_lower);
                }
            }
        } else {
            let next_lt = text[pos..].find('<').map(|i| pos + i).unwrap_or(text.len());
            let raw_text = &text[pos..next_lt];
            pos = next_lt;
            let decoded = unescape_xml_strict(raw_text)?;
            text_buf.push_str(&decoded);
        }
    }
    report.recount();
    Ok(report)
}

#[allow(dead_code)]
fn sanitize_openssh_alias(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .map(|ch| {
            if ch.is_whitespace() || matches!(ch, '*' | '?' | '!' | '#' | '"' | '\'') {
                '-'
            } else {
                ch
            }
        })
        .collect();
    cleaned.trim_matches('-').chars().take(128).collect()
}

#[allow(dead_code)]
fn sanitize_openssh_token(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control() && !ch.is_whitespace() && *ch != '#')
        .take(512)
        .collect()
}

#[allow(dead_code)]
fn sanitize_openssh_path(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '"')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().any(|ch| ch.is_whitespace() || ch == '#') {
        format!("\"{trimmed}\"")
    } else {
        trimmed.to_owned()
    }
}

#[allow(dead_code)]
pub fn export_sessions_to_openssh_config(sessions: &[crate::session::Session]) -> String {
    let mut out = String::new();
    let mut used_aliases = BTreeSet::new();
    for session in sessions {
        let host = sanitize_openssh_token(&session.host);
        if host.is_empty() {
            continue;
        }
        let base_alias = sanitize_openssh_alias(&session.name);
        let base_alias = if base_alias.is_empty() {
            sanitize_openssh_alias(&host)
        } else {
            base_alias
        };
        if base_alias.is_empty() {
            continue;
        }
        let mut alias = base_alias.clone();
        let mut suffix = 2usize;
        while !used_aliases.insert(alias.to_ascii_lowercase()) {
            alias = format!("{base_alias}-{suffix}");
            suffix += 1;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("Host ");
        out.push_str(&alias);
        out.push('\n');
        out.push_str("    HostName ");
        out.push_str(&host);
        out.push('\n');
        if session.port != 0 && session.port != 22 {
            out.push_str(&format!("    Port {}\n", session.port));
        }
        let user = sanitize_openssh_token(&session.user);
        if !user.is_empty() {
            out.push_str("    User ");
            out.push_str(&user);
            out.push('\n');
        }
        let key = sanitize_openssh_path(&session.key);
        if !key.is_empty() {
            out.push_str("    IdentityFile ");
            out.push_str(&key);
            out.push('\n');
        }
        let jump = sanitize_openssh_token(&session.jump);
        if !jump.is_empty() {
            out.push_str("    ProxyJump ");
            out.push_str(&jump);
            out.push('\n');
        }
        if session.x11 {
            out.push_str("    ForwardX11 yes\n");
        }
        if session.compression {
            out.push_str("    Compression yes\n");
        }
        if session.keepalive_seconds > 0 {
            out.push_str(&format!(
                "    ServerAliveInterval {}\n",
                session.keepalive_seconds
            ));
        }
    }
    out
}













pub fn detect_openssh_security_partial_hosts(path: &Path) -> BTreeSet<String> {
    crate::ssh_config::import_file(path)
        .map(|report| report.security_partial_hosts)
        .unwrap_or_default()
}

pub fn is_security_partial_host(alias: &str, security_partial_hosts: &BTreeSet<String>) -> bool {
    security_partial_hosts
        .iter()
        .any(|flagged| flagged.eq_ignore_ascii_case(alias))
}

pub fn default_openssh_host_selection(
    sessions: &[Session],
    security_partial_hosts: &BTreeSet<String>,
) -> Vec<bool> {
    sessions
        .iter()
        .map(|session| !is_security_partial_host(&session.name, security_partial_hosts))
        .collect()
}


