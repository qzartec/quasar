use super::{AuthPrompt, AuthSource, Event};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_KEY: u64 = 1024 * 1024;

fn encrypted(path: &Path) -> Result<bool> {
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)
        .context(crate::i18n::text("msg.69d9620a2b6a1e0c"))?
        .take(MAX_KEY + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_KEY,
        crate::i18n::text("msg.fda38de57d5df9f2")
    );
    let bytes = bytes.trim_ascii();
    if bytes.starts_with(b"-----BEGIN OPENSSH PRIVATE KEY-----") {
        ensure!(
            bytes.ends_with(b"-----END OPENSSH PRIVATE KEY-----"),
            crate::i18n::text("msg.60a92acb013b8eef")
        );
        let mut body = Zeroizing::new(Vec::new());
        for line in bytes.split(|byte| *byte == b'\n') {
            let line = line.trim_ascii();
            if !line.starts_with(b"-----") {
                body.extend_from_slice(line);
            }
        }
        let mut decoded = Zeroizing::new(Vec::new());
        STANDARD
            .decode_vec(body.as_slice(), &mut decoded)
            .context(crate::i18n::text("msg.1d4af5bf60a8fcdd"))?;
        let content = decoded
            .strip_prefix(b"openssh-key-v1\0")
            .context(crate::i18n::text("msg.9471a446bc9e9165"))?;
        let size: [u8; 4] = content
            .get(..4)
            .context(crate::i18n::text("msg.7aae97bd96344b61"))?
            .try_into()?;
        let size = u32::from_be_bytes(size) as usize;
        ensure!(
            (1..=128).contains(&size),
            crate::i18n::text("msg.83a79f23599a34c6")
        );
        let cipher = content
            .get(4..4 + size)
            .context(crate::i18n::text("msg.9e908b37152609c0"))?;
        ensure!(
            cipher.iter().all(u8::is_ascii_graphic),
            crate::i18n::text("msg.862e0724e72a6c87")
        );
        return Ok(cipher != b"none");
    }
    if bytes.starts_with(b"PuTTY-User-Key-File-2:") || bytes.starts_with(b"PuTTY-User-Key-File-3:") {
        let header = &bytes[..bytes.len().min(4096)];
        for line in header.split(|byte| *byte == b'\n') {
            let line = line.trim_ascii();
            if let Some(enc) = line.strip_prefix(b"Encryption:") {
                return Ok(enc.trim_ascii() != b"none");
            }
        }
        return Ok(false);
    }
    if bytes.starts_with(b"-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        return Ok(true);
    }
    let legacy = [
        b"-----BEGIN RSA PRIVATE KEY-----".as_slice(),
        b"-----BEGIN EC PRIVATE KEY-----".as_slice(),
        b"-----BEGIN DSA PRIVATE KEY-----".as_slice(),
    ];
    if legacy.iter().any(|header| bytes.starts_with(header)) {
        let header = &bytes[..bytes.len().min(4096)];
        return Ok(header
            .split(|byte| *byte == b'\n')
            .any(|line| line.trim_ascii() == b"Proc-Type: 4,ENCRYPTED"));
    }
    Ok(false)
}

pub(super) fn is_encrypted(path: &Path) -> Result<bool> {
    encrypted(path)
}

pub(super) fn is_fido2_sk_key(path: &Path) -> bool {
    let mut pub_candidate = path.as_os_str().to_os_string();
    if path.extension().is_none_or(|ext| ext != "pub") {
        pub_candidate.push(".pub");
    }
    let pub_path = std::path::PathBuf::from(pub_candidate);
    if let Ok(text) = std::fs::read_to_string(&pub_path) {
        if text
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .any(crate::ssh_agent::is_fido2_key_type)
        {
            return true;
        }
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut buf = Zeroizing::new(Vec::new());
    if file.take(4096).read_to_end(&mut buf).is_err() {
        return false;
    }
    if let Ok(text) = std::str::from_utf8(&buf) {
        let lower = text.to_ascii_lowercase();
        if lower.contains("sk-ssh-ed25519") || lower.contains("sk-ecdsa-sha2-nistp256") {
            return true;
        }
    }
    false
}

pub(crate) fn fido2_touch_notice_for_key(path: &Path) -> Option<&'static str> {
    is_fido2_sk_key(path).then(crate::ssh_agent::fido2_touch_notice)
}

pub(super) fn fido2_touch_indicator(path: &Path) -> Option<&'static str> {
    fido2_touch_notice_for_key(path)
}

pub(super) fn request(
    profile: &crate::session::Session,
    supplied: &str,
    reconnect: bool,
    events: &Sender<Event>,
    stop: &AtomicBool,
) -> Result<Option<Zeroizing<String>>> {
    request_with_retry(profile, supplied, reconnect, false, events, stop)
}

pub(super) fn request_with_retry(
    profile: &crate::session::Session,
    supplied: &str,
    reconnect: bool,
    retry: bool,
    events: &Sender<Event>,
    stop: &AtomicBool,
) -> Result<Option<Zeroizing<String>>> {
    if profile.key.is_empty() || !supplied.is_empty() || reconnect {
        return Ok(None);
    }
    if stop.load(Ordering::Relaxed) {
        bail!(crate::i18n::text("msg.efdfb28539c04e04"));
    }
    let expanded_path = crate::ssh_session_info::expand_user_path(&profile.key);
    if !encrypted(&expanded_path)? {
        return Ok(None);
    }
    let (answer, receive) = mpsc::channel();
    let base_instructions = crate::i18n::phrase(
        "msg.e79f4df6a8a1b1bd",
        &[("path", profile.key.clone())],
    );
    let mut instructions = if retry {
        format!(
            "{}\n{}",
            crate::i18n::text("msg.bdb4db3b943eb9ef"),
            base_instructions
        )
    } else {
        base_instructions
    };
    if let Some(notice) = fido2_touch_indicator(&expanded_path) {
        instructions.push('\n');
        instructions.push_str(notice);
    }
    events
        .send(Event::Authentication {
            source: AuthSource::PrivateKey,
            host: format!("{}:{}", profile.host, profile.port),
            username: profile.user.clone(),
            instructions,
            prompts: vec![AuthPrompt {
                text: crate::i18n::text("msg.c7ee0f49d1e4cba0").into(),
                echo: false,
            }],
            answer,
        })
        .context(crate::i18n::text("msg.4447de0bfc0ab429"))?;
    let deadline = Instant::now() + Duration::from_secs(180);
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        match receive.recv_timeout(Duration::from_millis(200)) {
            Ok(Some(mut answers)) if answers.len() == 1 => return Ok(answers.pop()),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => bail!(crate::i18n::text("msg.fc61fa3ddbcc5509")),
        }
    }
    bail!(crate::i18n::text("msg.42d42111e16f65da"))
}


