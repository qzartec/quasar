use crate::rdp_transport::{AudioQuality, CredentialGuard, GatewayMode, Profile, RdpText, DESKTOP_SCALES};
use anyhow::{bail, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

const MAX_BYTES: u64 = 1024 * 1024;

fn parse_line_error(line: usize, reason: &str) -> anyhow::Error {
    anyhow::anyhow!(crate::tr_format!(
        "msg.3aafa983595c8147",
        line = line,
        reason = reason
    ))
}

pub struct Imported {
    pub profile: Profile,
    pub skipped: BTreeSet<String>,
}

pub fn import(path: &Path) -> Result<Imported> {
    if !std::fs::metadata(path)?.is_file() {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    }
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    }
    let mut bytes = Vec::new();
    file
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    }
    let text = if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if rest.len() % 2 != 0 {
            bail!(RdpText("msg.267e67b9cf59c6b8"));
        }
        let units: Vec<_> = rest
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        String::from_utf16(&units).map_err(|_| RdpText("msg.267e67b9cf59c6b8"))?
    } else {
        std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
            .map_err(|_| RdpText("msg.267e67b9cf59c6b8"))?
            .to_owned()
    };
    let mut result = parse(&text)?;
    if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
        result.profile.name = name.into();
    }
    Ok(result)
}

fn decimal_port(value: &str) -> Option<u16> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn address(value: &str) -> Option<(&str, Option<u16>)> {
    if value.starts_with('[') {
        let (host, tail) = value[1..].split_once(']')?;
        host.parse::<std::net::Ipv6Addr>().ok()?;
        return if tail.is_empty() {
            Some((host, None))
        } else {
            Some((host, Some(decimal_port(tail.strip_prefix(':')?)?)))
        };
    }
    if value.parse::<std::net::Ipv6Addr>().is_ok() {
        return Some((value, None));
    }
    match value.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => Some((host, Some(decimal_port(port)?))),
        None => Some((value, None)),
        _ => None,
    }
}

#[cfg(windows)]
fn parse_drive_letters(value: &str) -> Option<Vec<char>> {
    let mut letters = BTreeSet::new();
    for drive in value.trim_end_matches(';').split(';') {
        let [letter, b':', b'\\'] = *drive.as_bytes() else {
            return None;
        };
        if !letter.is_ascii_alphabetic() {
            return None;
        }
        letters.insert(char::from(letter.to_ascii_uppercase()));
    }
    Some(letters.into_iter().collect())
}

fn parse(text: &str) -> Result<Imported> {
    parse_with_monitors(text, cfg!(any(windows, target_os = "linux")), |ids| {
        #[cfg(any(windows, target_os = "linux"))]
        {
            crate::rdp_transport::local_monitor_names(ids, crate::rdp_transport::local_monitors())
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = ids;
            None
        }
    })
}

fn monitor_ids(value: &str) -> Option<Vec<u32>> {
    let mut ids = Vec::new();
    for id in value.split(',') {
        let id = id.trim();
        if !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let id = id.parse().ok()?;
        if ids.len() == 16 || ids.contains(&id) {
            return None;
        }
        ids.push(id);
    }
    Some(ids)
}

fn parse_with_monitors(
    text: &str,
    local_monitors_supported: bool,
    resolve: impl FnOnce(&[u32]) -> Option<Vec<String>>,
) -> Result<Imported> {
    let mut profile = Profile {
        clipboard: false,
        ..Profile::default()
    };
    let mut skipped = BTreeSet::new();
    let mut entries = BTreeMap::new();
    let mut address_port = None;
    let mut gateway_enabled = None;
    let mut multimon = false;
    let mut selected_monitor_ids = None;
    let mut remote_mode = false;
    let mut app = crate::rdp_transport::RemoteApp::default();
    for (index, raw_line) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw_line.trim_start();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let mut parts = line.splitn(3, ':');
        let key = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        if key.is_empty()
            || key.len() > 80
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-' | b'_'))
        {
            return Err(parse_line_error(
                line_no,
                crate::i18n::text("msg.71f9d8dacbfa7d89"),
            ));
        }
        let (Some(kind), Some(value)) = (parts.next(), parts.next()) else {
            return Err(parse_line_error(
                line_no,
                crate::i18n::text("msg.1dabbd50af40cf55"),
            ));
        };
        if value.chars().any(char::is_control) {
            return Err(parse_line_error(
                line_no,
                crate::i18n::text("msg.ef31106ac74a3ee9"),
            ));
        }
        let kind = kind.to_ascii_lowercase();
        if !matches!(kind.as_str(), "s" | "i" | "b") {
            return Err(parse_line_error(
                line_no,
                crate::i18n::text("msg.1dabbd50af40cf55"),
            ));
        }
        entries.insert(key, (line_no, kind, value));
    }
    let has_gateway_mode = entries.contains_key("gatewayusagemethod");
    let has_monitor_selection = entries.contains_key("selectedmonitors");
    let remote_properties = ["remoteapplicationprogram", "remoteapplicationcmdline"]
        .into_iter()
        .filter(|key| entries.contains_key(*key))
        .collect::<Vec<_>>();
    for (key, (line_no, kind, value)) in entries {
        let num = if kind == "i" {
            let value = value.trim();
            match value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
                Some(hex) if key == "server port" => u32::from_str_radix(hex, 16).ok(),
                _ => value.parse::<u32>().ok(),
            }
        } else {
            None
        };
        match (key.as_str(), kind.as_str(), num) {
            ("full address", "s", _) => {
                let (host, port) = address(value).ok_or_else(|| {
                    parse_line_error(
                        line_no,
                        crate::i18n::text("msg.b4ae17583e752fa5"),
                    )
                })?;
                profile.host = host.into();
                address_port = port;
            }
            ("server port", _, Some(port @ 1..=65535)) => profile.port = port as u16,
            ("username", "s", _) => profile.username = value.into(),
            ("domain", "s", _) => profile.domain = value.into(),
            ("desktopwidth", _, Some(value @ 200..=16384)) => profile.width = value as u16,
            ("desktopheight", _, Some(value @ 200..=16384)) => profile.height = value as u16,
            ("desktopscalefactor", _, Some(value)) if DESKTOP_SCALES.contains(&value) => {
                profile.scale = value
            }
            ("session bpp", _, Some(value @ (16 | 32))) => profile.color_depth = value,
            ("session bpp", _, Some(24)) => {
                skipped.insert(key);
            }
            ("gatewayhostname", "s", _) => profile.gateway_endpoint = value.into(),
            ("gatewayusagemethod", _, Some(0 | 4)) => gateway_enabled = Some(GatewayMode::Disabled),
            ("gatewayusagemethod", _, Some(1)) => gateway_enabled = Some(GatewayMode::Always),
            ("gatewayusagemethod", _, Some(2)) => gateway_enabled = Some(GatewayMode::Detect),
            ("administrative session", _, Some(value @ 0..=1)) => {
                profile.administrative = value == 1;
            }
            ("promptcredentialonce", _, Some(value @ 0..=1)) => {
                profile.gateway_same_account = value == 1
            }
            ("gatewayusername", "s", _) => profile.gateway_username = value.into(),
            ("gatewaydomain", "s", _) => profile.gateway_domain = value.into(),
            ("redirectclipboard", _, Some(value @ 0..=1)) => profile.clipboard = value == 1,
            ("compression", _, Some(value @ 0..=1)) => profile.bulk_compression = value == 1,
            ("keyboardhook", _, Some(0)) => {}
            #[cfg(windows)]
            ("keyboardhook", _, Some(2)) => profile.fullscreen_shortcuts = true,
            ("audiomode", _, Some(value @ 0..=2)) => {
                profile.sound = value == 0;
                profile.sound_on_server = value == 1;
            }
            ("audioqualitymode", _, Some(value @ 0..=2)) => {
                profile.audio_quality = [
                    AudioQuality::Dynamic,
                    AudioQuality::Medium,
                    AudioQuality::High,
                ][value as usize]
            }
            ("audiocapturemode", _, Some(0)) => {}
            ("alternate shell", "s", _) => profile.alternate_shell = value.into(),
            ("shell working directory", "s", _) => profile.work_dir = value.into(),
            ("loadbalanceinfo", "s", _) => profile.load_balance_info = value.into(),
            ("use multimon", _, Some(value @ 0..=1)) => multimon = value == 1,
            ("selectedmonitors", "s", _) => selected_monitor_ids = Some(value),
            ("redirectdrives", _, Some(0)) => {}
            ("drivestoredirect", "s", _) if value.is_empty() => {}
            #[cfg(windows)]
            ("drivestoredirect", "s", _) => {
                if let Some(letters) = parse_drive_letters(value) {
                    profile.drive_letters = letters;
                } else {
                    skipped.insert(key);
                }
            }
            ("redirectprinters" | "redirectcomports" | "redirectsmartcards", _, Some(0)) => {}
            ("remoteapplicationmode", _, Some(mode @ 0..=1)) => remote_mode = mode == 1,
            ("remoteapplicationmode", _, _) => {
                return Err(parse_line_error(
                    line_no,
                    crate::i18n::text("msg.ea9ce4552f2194e8"),
                ));
            }
            ("remoteapplicationprogram", "s", _) => app.program = value.into(),
            ("remoteapplicationcmdline", "s", _) => app.arguments = value.into(),
            ("batat monitor columns", _, Some(value @ 1..=4)) => {
                profile.monitor_columns = value as u8
            }
            ("batat monitor rows", _, Some(value @ 1..=4)) => profile.monitor_rows = value as u8,
            _ => {
                skipped.insert(key);
            }
        }
    }
    if profile.host.is_empty()
        || profile
            .host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    }
    profile.port = address_port.unwrap_or(profile.port);
    if profile.port == 0 {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    }
    profile.gateway_mode = gateway_enabled.unwrap_or(if has_gateway_mode || profile.gateway_endpoint.is_empty() {
        GatewayMode::Disabled
    } else {
        GatewayMode::Always
    });
    if multimon && local_monitors_supported {
        if !has_monitor_selection || selected_monitor_ids == Some("") {
            profile.all_local_monitors = true;
        } else if let Some(names) = selected_monitor_ids
            .and_then(monitor_ids)
            .and_then(|ids| resolve(&ids))
        {
            profile.primary_local_monitor = names.first().cloned();
            profile.local_monitors = names;
        }
    }
    if !profile.uses_local_monitors() {
        if multimon {
            skipped.insert("use multimon".into());
        }
        if has_monitor_selection {
            skipped.insert("selectedmonitors".into());
        }
    }
    if remote_mode {
        if profile.fullscreen_shortcuts {
            profile.fullscreen_shortcuts = false;
            skipped.insert("keyboardhook".into());
        }
        app.directory = std::mem::take(&mut profile.work_dir);
        app.validate()?;
        profile.remote_app = Some(app);
        if !profile.alternate_shell.is_empty() {
            skipped.insert("alternate shell".into());
        }
        profile.alternate_shell.clear();
    } else {
        skipped.extend(
            remote_properties.into_iter().map(str::to_owned),
        );
    }
    profile.validate_import()?;
    Ok(Imported { profile, skipped })
}

pub fn export(path: &Path, profile: &Profile) -> Result<()> {
    let text = encode(profile)?;
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    crate::storage::write_atomic(path, &bytes, true, || Ok(()))
}

fn encode(profile: &Profile) -> Result<String> {
    encode_with_monitors(profile, |profile| {
        #[cfg(any(windows, target_os = "linux"))]
        {
            crate::rdp_transport::profile_local_monitors(profile, crate::rdp_transport::local_monitors())?
                .into_iter()
                .map(|monitor| monitor.rdp_id.ok_or_else(|| RdpText("msg.99379237b59c3804").into()))
                .collect()
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = profile;
            bail!(RdpText("msg.99379237b59c3804"));
        }
    })
}

fn encode_with_monitors(
    profile: &Profile,
    resolve: impl FnOnce(&Profile) -> Result<Vec<u32>>,
) -> Result<String> {
    if profile.uses_gateway_smartcard() {
        bail!(RdpText("msg.c47a159cc823ec9f"));
    }
    if profile.credential_guard != CredentialGuard::Disabled
        || profile.smartcard_login
        || profile.gateway_rpch
    {
        bail!(RdpText("msg.ae080c70d5d32ec4"));
    }
    if profile.ssh_forward_port.is_some() {
        bail!(RdpText("msg.aaea9bbe1ce02448"));
    }
    if profile.vmconnect.is_some() {
        bail!(RdpText("msg.8514a9e6e226c136"));
    }
    for value in [
        &profile.host,
        &profile.username,
        &profile.domain,
        &profile.gateway_endpoint,
        &profile.gateway_username,
        &profile.gateway_domain,
        &profile.load_balance_info,
    ] {
        if value.chars().any(char::is_control) {
            bail!(RdpText("msg.267e67b9cf59c6b8"));
        }
    }
    let Some((host, None)) = address(&profile.host) else {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    };
    if host.is_empty()
        || host.chars().any(|c| c.is_whitespace() || matches!(c, '[' | ']'))
        || profile.port == 0
    {
        bail!(RdpText("msg.267e67b9cf59c6b8"));
    }
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let gateway_mode = match profile.gateway_mode {
        GatewayMode::Disabled => 0,
        GatewayMode::Always => 1,
        GatewayMode::Detect => 2,
    };
    let audio_mode = if profile.sound_on_server {
        1
    } else if profile.sound {
        0
    } else {
        2
    };
    let quality = match profile.audio_quality {
        AudioQuality::Dynamic => 0,
        AudioQuality::Medium => 1,
        AudioQuality::High => 2,
    };
    let mut lines = vec![format!("full address:s:{host}:{}", profile.port)];
    lines.push(format!("use multimon:i:{}", u8::from(profile.uses_local_monitors())));
    if profile.uses_local_monitors() && !profile.all_local_monitors {
        let selected = resolve(profile)?;
        let ids: Vec<_> = selected.iter().map(u32::to_string).collect();
        lines.push(format!("selectedmonitors:s:{}", ids.join(",")));
    }
    let mut drive_list = String::new();
    #[cfg(windows)]
    for letter in profile.drive_letters.iter().copied().collect::<BTreeSet<_>>() {
        if !letter.is_ascii_uppercase() {
            bail!(RdpText("msg.267e67b9cf59c6b8"));
        }
        drive_list.push_str(&format!(r"{letter}:\;"));
    }
    lines.push(format!("drivestoredirect:s:{drive_list}"));
    for (key, value) in [
        ("username", &profile.username),
        ("domain", &profile.domain),
        ("gatewayhostname", &profile.gateway_endpoint),
        ("gatewayusername", &profile.gateway_username),
        ("gatewaydomain", &profile.gateway_domain),
        ("loadbalanceinfo", &profile.load_balance_info),
    ] {
        lines.push(format!("{key}:s:{value}"));
    }
    if let Some(app) = &profile.remote_app {
        app.validate()?;
        lines.push("remoteapplicationmode:i:1".into());
        for (key, value) in [
            ("remoteapplicationprogram", &app.program),
            ("remoteapplicationcmdline", &app.arguments),
            ("shell working directory", &app.directory),
        ] {
            lines.push(format!("{key}:s:{value}"));
        }
    } else {
        if profile
            .alternate_shell
            .chars()
            .chain(profile.work_dir.chars())
            .any(char::is_control)
        {
            bail!(RdpText("msg.267e67b9cf59c6b8"));
        }
        lines.push(format!("alternate shell:s:{}", profile.alternate_shell));
        lines.push(format!("shell working directory:s:{}", profile.work_dir));
    }
    for (key, value) in [
        ("desktopwidth", u32::from(profile.width)),
        ("desktopheight", u32::from(profile.height)),
        ("desktopscalefactor", profile.scale),
        ("session bpp", profile.color_depth),
        ("gatewayusagemethod", gateway_mode),
        ("administrative session", u32::from(profile.administrative)),
        (
            "promptcredentialonce",
            u32::from(profile.gateway_same_account),
        ),
        (
            "redirectclipboard",
            u32::from(profile.clipboard && !profile.has_clipboard_restrictions()),
        ),
        ("audiomode", audio_mode),
        ("audioqualitymode", quality),
        ("compression", u32::from(profile.bulk_compression)),
        (
            "keyboardhook",
            if cfg!(windows) && profile.remote_app.is_none() && profile.fullscreen_shortcuts { 2 } else { 0 },
        ),
        ("redirectprinters", 0),
        ("redirectcomports", 0),
        ("redirectsmartcards", 0),
        ("batat monitor columns", u32::from(profile.monitor_columns)),
        ("batat monitor rows", u32::from(profile.monitor_rows)),
    ] {
        lines.push(format!("{key}:i:{value}"));
    }
    Ok(lines.join("\r\n") + "\r\n")
}


