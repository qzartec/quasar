use crate::{
    run_on_hosts::{connect_authenticated_ssh2_session, HostStatus, TransportContext},
    session::Session,
};
use anyhow::{bail, ensure, Context, Result};
use ssh_key::{HashAlg, PublicKey};
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct DeployAuthFailed;

impl std::fmt::Display for DeployAuthFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text("msg.b42139c3d0ac477e"))
    }
}

impl std::error::Error for DeployAuthFailed {}

pub const EXIT_ALREADY_INSTALLED: i32 = 10;
pub const EXIT_INSTALLED: i32 = 20;
const MAX_DEPLOY_OUTPUT_BYTES: usize = 16 * 1024;

pub const DEPLOY_SCRIPT: &str = r##"sh -c 'set -f; umask 077 && IFS= read -r key && [ -n "$key" ] || exit 11; set -- $key; [ $# -ge 2 ] || exit 12; field=$2; mkdir -p "$HOME/.ssh" && chmod 700 "$HOME/.ssh" || exit 13; ak="$HOME/.ssh/authorized_keys"; touch "$ak" && chmod 600 "$ak" || exit 14; while IFS= read -r line || [ -n "$line" ]; do case "$line" in ""|"#"*) continue;; esac; for tok in $line; do if [ "$tok" = "$field" ]; then exit 10; fi; done; done < "$ak"; if [ -s "$ak" ]; then last=$(tail -c 1 "$ak" 2>/dev/null); if [ -n "$last" ]; then printf "\n" >> "$ak" || exit 15; fi; fi; printf "%s\n" "$key" >> "$ak" || exit 16; if command -v restorecon >/dev/null 2>&1; then restorecon -F "$HOME/.ssh" "$ak" >/dev/null 2>&1 || true; fi; exit 20'"##;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedPublicKey {
    pub algorithm: String,
    pub fingerprint: String,
    pub openssh_line: String,
    pub base64_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployOutcome {
    Installed {
        algorithm: String,
        fingerprint: String,
    },
    AlreadyInstalled {
        algorithm: String,
        fingerprint: String,
    },
}

pub fn validate_public_key(raw: &str) -> Result<ValidatedPublicKey> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty(),
        crate::i18n::text("msg.3eec6699d4d711ba")
    );
    ensure!(
        !trimmed.chars().any(char::is_control),
        crate::i18n::text("msg.c04a9d1bd13e95b4")
    );
    let parsed = PublicKey::from_openssh(trimmed)
        .context(crate::i18n::text("msg.227e7cdf3d2eb95a"))?;
    let algorithm = parsed.algorithm().as_str().to_owned();
    ensure!(
        !algorithm.is_empty(),
        crate::i18n::text("msg.da31e9a5fdacd2d2")
    );
    let openssh_line = parsed
        .to_openssh()
        .context(crate::i18n::text("msg.f31a98886c531cd7"))?;
    ensure!(
        !openssh_line.chars().any(char::is_control),
        crate::i18n::text("msg.c04a9d1bd13e95b4")
    );
    let mut parts = openssh_line.split_whitespace();
    let _alg = parts
        .next()
        .context(crate::i18n::text("msg.afda584e70e60c59"))?;
    let base64_key = parts
        .next()
        .context(crate::i18n::text("msg.afda584e70e60c59"))?
        .to_owned();
    ensure!(
        !base64_key.is_empty(),
        crate::i18n::text("msg.afda584e70e60c59")
    );
    let fingerprint = parsed.fingerprint(HashAlg::Sha256).to_string();
    Ok(ValidatedPublicKey {
        algorithm,
        fingerprint,
        openssh_line,
        base64_key,
    })
}

pub fn interpret_exit_status(
    exit_code: i32,
    stdout: &str,
    stderr: &str,
    key: &ValidatedPublicKey,
) -> Result<DeployOutcome> {
    match exit_code {
        EXIT_INSTALLED => Ok(DeployOutcome::Installed {
            algorithm: key.algorithm.clone(),
            fingerprint: key.fingerprint.clone(),
        }),
        EXIT_ALREADY_INSTALLED => Ok(DeployOutcome::AlreadyInstalled {
            algorithm: key.algorithm.clone(),
            fingerprint: key.fingerprint.clone(),
        }),
        0 => bail!(crate::i18n::text(
            "msg.f122a850b4cf3175"
        )),
        code => {
            let detail = crate::ai_security::redact_text(if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            });
            if detail.is_empty() {
                bail!("{}", crate::tr_format!("msg.58e3b3a2b0647c43", code = code));
            } else {
                let snippet: String = detail.chars().take(240).collect();
                bail!(
                    "{}",
                    crate::tr_format!("msg.3a158f69b7583d47", code = code, detail = snippet)
                );
            }
        }
    }
}

pub fn apply_private_key_to_profile(profile: &mut Session, private_key_path: &Path) {
    profile.key = private_key_path.to_string_lossy().into_owned();
}

pub fn deploy_on_ssh2_session(
    session: &ssh2::Session,
    key: &ValidatedPublicKey,
    timeout: Duration,
) -> Result<DeployOutcome> {
    let previous_blocking = session.is_blocking();
    let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    session.set_timeout(timeout_ms);
    session.set_blocking(true);

    let result = (|| -> Result<DeployOutcome> {
        let mut channel = session
            .channel_session()
            .context(crate::i18n::text("msg.8e68c8f82427110a"))?;
        channel
            .exec(DEPLOY_SCRIPT)
            .context(crate::i18n::text("msg.00ab206f8a1ed740"))?;
        let payload = format!("{}\n", key.openssh_line);
        channel
            .write_all(payload.as_bytes())
            .context(crate::i18n::text("msg.e343fd0e5acffdf4"))?;
        channel.flush()?;
        channel.send_eof()?;

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let _ = (&mut channel)
            .take(MAX_DEPLOY_OUTPUT_BYTES as u64)
            .read_to_end(&mut stdout);
        let _ = channel
            .stderr()
            .take(MAX_DEPLOY_OUTPUT_BYTES as u64)
            .read_to_end(&mut stderr);
        let _ = channel.wait_close();
        let code = channel.exit_status()?;
        let stdout_text = String::from_utf8_lossy(&stdout);
        let stderr_text = String::from_utf8_lossy(&stderr);
        interpret_exit_status(code, &stdout_text, &stderr_text, key)
    })();

    session.set_blocking(previous_blocking);
    result
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn deploy_to_profile(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    public_key_raw: &str,
    timeout: Duration,
) -> Result<DeployOutcome> {
    let default_ctx = TransportContext::default();
    deploy_to_profile_with_context(
        profile,
        password,
        passphrase,
        public_key_raw,
        timeout,
        &default_ctx,
    )
}

pub fn deploy_to_profile_with_context(
    profile: &Session,
    password: Option<&str>,
    passphrase: Option<&str>,
    public_key_raw: &str,
    timeout: Duration,
    transport: &TransportContext,
) -> Result<DeployOutcome> {
    ensure!(
        crate::enterprise_policy::current().allow_ssh,
        crate::i18n::text("msg.c1412715ab2ece66")
    );
    let key = validate_public_key(public_key_raw)?;
    let host = profile
        .host
        .trim()
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(profile.host.trim());
    let port = if profile.port == 0 { 22 } else { profile.port };
    ensure!(
        !host.is_empty() && !profile.user.trim().is_empty(),
        crate::i18n::text("msg.3c68d1e9c6e9001d")
    );

    let mut normalized_profile = profile.clone();
    normalized_profile.port = port;
    let deadline = Instant::now() + timeout;
    let cancel = AtomicBool::new(false);
    let mut tried_pw = false;
    let connected = match connect_authenticated_ssh2_session(
        &normalized_profile,
        deadline,
        password,
        passphrase,
        transport,
        &cancel,
        || true,
        &mut tried_pw,
    ) {
        Ok(conn) => conn,
        Err((HostStatus::AuthFailed, _)) => return Err(DeployAuthFailed.into()),
        Err((HostStatus::HostKeyChanged, _)) => {
            bail!(crate::i18n::text("msg.96b7c213212567fb"));
        }
        Err((HostStatus::UntrustedHostKey, detail)) => {
            if let Some(msg) = detail.filter(|s| !s.is_empty()) {
                bail!("{msg}");
            }
            bail!(crate::i18n::text("msg.d91daf9a9f076a57"));
        }
        Err((HostStatus::PolicyDisallowed, _)) => {
            bail!(crate::i18n::text("msg.c1412715ab2ece66"));
        }
        Err((_, Some(msg))) => bail!("{msg}"),
        Err((_, None)) => bail!(crate::i18n::text("msg.5a45929d57160291")),
    };

    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_secs(2));
    deploy_on_ssh2_session(&connected.session, &key, remaining)
}


