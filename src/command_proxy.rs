use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    net::{Shutdown, TcpStream},
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const TRUST_ALLOWLIST_FILE: &str = "proxy_command_trust.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyCommandTrustEntry {
    pub program: String,
    #[serde(default)]
    pub args_prefix: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyCommandTrustStore {
    #[serde(default)]
    pub allowed: Vec<ProxyCommandTrustEntry>,
}

pub fn validate_proxy_token(token: &str) -> Result<()> {
    if token.is_empty() || token.len() > 255 {
        bail!("invalid proxy token length");
    }
    if token.starts_with('-') {
        bail!("proxy token must not start with '-'");
    }
    for ch in token.chars() {
        if ch.is_control()
            || ch.is_whitespace()
            || crate::paste_guard::is_bidi_override(ch)
            || crate::paste_guard::is_zero_width(ch)
            || matches!(
                ch,
                ';' | '|'
                    | '&'
                    | '$'
                    | '`'
                    | '<'
                    | '>'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '\''
                    | '"'
                    | '\\'
            )
        {
            bail!("proxy token contains disallowed character");
        }
    }
    Ok(())
}

pub fn validate_proxy_port(port: u16) -> Result<()> {
    if port == 0 {
        bail!("proxy port must be non-zero");
    }
    Ok(())
}

pub fn expand_proxy_args(
    args: &[String],
    host: &str,
    original_host: &str,
    port: u16,
    user: &str,
) -> Result<Vec<String>> {
    validate_proxy_token(host)?;
    validate_proxy_token(original_host)?;
    validate_proxy_port(port)?;
    if !user.is_empty() {
        validate_proxy_token(user)?;
    }
    let port_str = port.to_string();
    let mut expanded = Vec::with_capacity(args.len());
    for arg in args {
        let mut out = String::with_capacity(arg.len());
        let mut chars = arg.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '%' {
                match chars.next() {
                    Some('%') => out.push('%'),
                    Some('h') => out.push_str(host),
                    Some('n') => out.push_str(original_host),
                    Some('p') => out.push_str(&port_str),
                    Some('r') => {
                        if user.is_empty() {
                            bail!("proxy token %r requires a username");
                        }
                        out.push_str(user);
                    }
                    _ => bail!("unsupported proxy command token"),
                }
            } else {
                out.push(ch);
            }
        }
        expanded.push(out);
    }
    Ok(expanded)
}

pub fn is_supported_external_proxy_program(program: &str) -> bool {
    let base = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(program)
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    matches!(base, "cloudflared" | "tsh")
}

pub fn external_proxy_commands_allowed_by_policy(policy: &crate::enterprise_policy::Policy) -> bool {
    !policy.is_airgapped() && policy.allow_ssh
}

pub fn load_trust_store() -> ProxyCommandTrustStore {
    let policy = crate::enterprise_policy::current();
    if !external_proxy_commands_allowed_by_policy(&policy) {
        return ProxyCommandTrustStore::default();
    }
    crate::storage::load::<ProxyCommandTrustStore>(TRUST_ALLOWLIST_FILE).unwrap_or_default()
}

#[allow(dead_code)]
pub fn save_trust_store(store: &ProxyCommandTrustStore) -> Result<()> {
    let policy = crate::enterprise_policy::current();
    if !external_proxy_commands_allowed_by_policy(&policy) {
        bail!(crate::i18n::text("msg.596ebff47c93b467"));
    }
    crate::storage::save(TRUST_ALLOWLIST_FILE, store)
}

pub fn is_trusted_external_proxy(
    program: &str,
    args: &[String],
    store: &ProxyCommandTrustStore,
    policy: &crate::enterprise_policy::Policy,
) -> bool {
    if !external_proxy_commands_allowed_by_policy(policy) {
        return false;
    }
    if !is_supported_external_proxy_program(program) {
        return false;
    }
    store.allowed.iter().any(|entry| {
        let prog_matches = if cfg!(windows) {
            entry.program.eq_ignore_ascii_case(program)
        } else {
            entry.program == program
        };
        prog_matches
            && args.len() >= entry.args_prefix.len()
            && args[..entry.args_prefix.len()] == entry.args_prefix[..]
    })
}

#[allow(dead_code)]
pub fn build_trusted_proxy_command(
    program: &str,
    args: &[String],
    host: &str,
    original_host: &str,
    port: u16,
    user: &str,
    store: &ProxyCommandTrustStore,
    policy: &crate::enterprise_policy::Policy,
) -> Result<Command> {
    if !is_trusted_external_proxy(program, args, store, policy) {
        bail!(crate::i18n::text("msg.596ebff47c93b467"));
    }
    let expanded = expand_proxy_args(args, host, original_host, port, user)?;
    let mut cmd = Command::new(program);
    cmd.args(expanded);
    Ok(cmd)
}

pub struct Bridge {
    cancel: Arc<AtomicBool>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    socket: TcpStream,
    #[cfg(windows)]
    _process_tree: Arc<Mutex<Option<crate::process_tree::ProcessTree>>>,
    worker: Option<JoinHandle<()>>,
}

impl Bridge {
    pub fn start(
        command: Command,
        stop: &AtomicBool,
        events: mpsc::Sender<crate::sftp::Event>,
    ) -> Result<(TcpStream, Self)> {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::i18n::text("msg.efdfb28539c04e04"));
        }
        let (client, relay) = crate::sftp::jump::socket_pair()?;
        let socket = relay.try_clone()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let flag = Arc::new(AtomicBool::new(false));
        let worker_flag = flag.clone();
        #[cfg(windows)]
        let process_tree: Arc<Mutex<Option<crate::process_tree::ProcessTree>>> =
            Arc::new(Mutex::new(None));
        #[cfg(windows)]
        let worker_tree = process_tree.clone();
        let worker = thread::Builder::new().name("codebase-command-proxy".into()).spawn(move || {
            let diagnostics = Arc::new(Mutex::new(VecDeque::<u8>::new()));
            let result: Result<()> = runtime.block_on(async {
                let mut command = tokio::process::Command::from(command);
                command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
                #[cfg(windows)]
                command.creation_flags(0x0800_0000);
                #[cfg(unix)]
                command.process_group(0);
                let mut child = command.spawn().context(crate::i18n::text("msg.b3a267650b82c173"))?;
                #[cfg(windows)]
                if let Some(pid) = child.id() {
                    if let Ok(tree) = crate::process_tree::ProcessTree::attach_pid(pid) {
                        let mut guard = worker_tree
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        *guard = Some(tree);
                    }
                }
                #[cfg(unix)]
                let child_pgid = child.id().and_then(|pid| i32::try_from(pid).ok());
                let mut input = child.stdin.take().context(crate::i18n::text("msg.71fa6c1b3d0a0707"))?;
                let mut output = child.stdout.take().context(crate::i18n::text("msg.67d515342f639d95"))?;
                let mut errors = child.stderr.take().context(crate::i18n::text("msg.13c932763ce39bf6"))?;
                let mut peer = tokio::net::TcpStream::from_std(relay)?;
                let log = diagnostics.clone();
                let mut logger = tokio::spawn(async move {
                    let mut buffer = [0u8; 1024];
                    while let Ok(count) = errors.read(&mut buffer).await {
                        if count == 0 { break; }
                        let mut log = log
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        log.extend(&buffer[..count]);
                        let excess = log.len().saturating_sub(4096);
                        log.drain(..excess);
                    }
                });
                let _ = ready.send(Ok(()));
                let outcome = {
                    let (mut reader, mut writer) = peer.split();
                    let upstream = async {
                        let result = tokio::io::copy(&mut reader, &mut input).await;
                        drop(input);
                        result
                    };
                    let downstream = async {
                        let result = tokio::io::copy(&mut output, &mut writer).await;
                        let _ = writer.shutdown().await;
                        result
                    };
                    tokio::select! {
                        result = async { tokio::try_join!(upstream, downstream) } => result.map(|_| ()).context(crate::i18n::text("msg.36f51f81813f7b6c")),
                        _ = cancelled => Ok(()),
                    }
                };
                let mut status = child.try_wait()?;
                if status.is_none() && !worker_flag.load(Ordering::Relaxed) {
                    if let Ok(Ok(exited)) =
                        tokio::time::timeout(Duration::from_millis(400), child.wait()).await
                    {
                        status = Some(exited);
                    }
                }
                if status.is_none() {
                    #[cfg(unix)]
                    if let Some(pgid) = child_pgid {
                        // SAFETY: pgid is the process group leader created via process_group(0) for our spawned child.
                        unsafe {
                            libc::killpg(pgid, libc::SIGTERM);
                        }
                        if let Ok(Ok(exited)) =
                            tokio::time::timeout(Duration::from_millis(300), child.wait()).await
                        {
                            status = Some(exited);
                        }
                        if status.is_none() {
                            // SAFETY: pgid is the process group leader created via process_group(0) for our spawned child.
                            unsafe {
                                libc::killpg(pgid, libc::SIGKILL);
                            }
                        }
                    }
                    if status.is_none() {
                        let _ = tokio::time::timeout(Duration::from_secs(2), child.kill()).await;
                        if let Ok(Ok(exited)) =
                            tokio::time::timeout(Duration::from_millis(200), child.wait()).await
                        {
                            status = Some(exited);
                        }
                    }
                }
                let _ = tokio::time::timeout(Duration::from_millis(200), &mut logger).await;
                logger.abort();
                outcome?;
                if let Some(status) = status {
                    if !status.success() {
                        bail!(crate::tr_format!("msg.f592cad7a66e8ae6", status = status));
                    }
                } else if !worker_flag.load(Ordering::Relaxed) {
                    let has_stderr = !diagnostics
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .is_empty();
                    if has_stderr {
                        bail!(crate::i18n::text("msg.36f51f81813f7b6c"));
                    }
                }
                Ok(())
            });
            if let Err(error) = result {
                let _ = ready.try_send(Err(format!("{error:#}")));
                if !worker_flag.load(Ordering::Relaxed) {
                    let bytes: Vec<u8> = diagnostics
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .iter()
                        .copied()
                        .collect();
                    let tail = String::from_utf8_lossy(&bytes);
                    let sanitized_tail = crate::ai_security::redact_text(tail.trim());
                    let _ = events.send(crate::sftp::Event::Notice(crate::tr_format!("msg.d98bc7eeab9f496e", sanitized_tail.as_str(), error = error)));
                }
            }
        })?;
        let bridge = Self {
            cancel: flag,
            stop: Some(cancel),
            socket,
            #[cfg(windows)]
            _process_tree: process_tree,
            worker: Some(worker),
        };
        loop {
            if stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            match started.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(())) => return Ok((client, bridge)),
                Ok(Err(error)) => bail!(error),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!(crate::i18n::text("msg.3c044ffd29ce50a4"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        #[cfg(windows)]
        {
            let mut guard = self
                ._process_tree
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.take();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}


