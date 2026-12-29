use crate::{ftp, sftp};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
        Arc,
    },
    time::Duration,
};
use zeroize::Zeroizing;

pub(super) use crate::ftp_ui::Profile;
#[derive(Debug)]
struct FtpFailure(Arc<anyhow::Error>);
impl std::fmt::Display for FtpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::connection_errors::describe(
            "FTP",
            &format!("{:#}", self.0),
        ))
    }
}
impl std::error::Error for FtpFailure {}
pub(in crate::files) fn is_auth_tls_rejected(error: &anyhow::Error) -> bool {
    ftp::is_auth_tls_rejected(error)
        || error.chain().any(|cause| {
            cause
                .downcast_ref::<FtpFailure>()
                .is_some_and(|failure| ftp::is_auth_tls_rejected(&failure.0))
        })
}
fn cancelled(stop: &AtomicBool, request: &sftp::Request) -> bool {
    stop.load(Ordering::Relaxed) || request.cancel.load(Ordering::Relaxed)
}
fn split(path: &str) -> Result<(String, String)> {
    ftp::validate_arg(path)?;
    ensure!(
        path.starts_with('/'),
        crate::file_ops::LocalizedFileError("msg.ed82a130456c56a9")
    );
    let path = path.trim_end_matches('/');
    let (directory, name) = path
        .rsplit_once('/')
        .context(crate::file_ops::LocalizedFileError("msg.5c83977c844334a0"))?;
    ftp::validate_name(name)?;
    ensure!(
        !(directory.is_empty()
            && name.len() == 2
            && name.as_bytes()[0].is_ascii_alphabetic()
            && name.as_bytes()[1] == b':'),
        crate::file_ops::LocalizedFileError("msg.5c83977c844334a0")
    );
    ensure!(
        !path.split('/').any(|s| s == ".." || s == "."),
        crate::file_ops::LocalizedFileError("msg.1d758251cfa13c78")
    );
    Ok((
        if directory.is_empty() { "/" } else { directory }.into(),
        name.into(),
    ))
}
fn entries(directory: &str, values: Vec<ftp::Entry>) -> Result<Vec<sftp::Entry>> {
    values
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| {
            ftp::validate_name(&e.name)?;
            Ok(sftp::Entry {
                path: format!("{}/{}", directory.trim_end_matches('/'), e.name),
                name: e.name,
                directory: e.directory == Some(true),
                regular: e.directory == Some(false),
                size: e.size,
                mode: None,
                modified: None,
            })
        })
        .collect()
}
fn is_rename_unsupported_error(error: &anyhow::Error) -> bool {
    if ftp::is_rename_unsupported(error) {
        return true;
    }
    error.chain().any(|cause| {
        cause
            .downcast_ref::<FtpFailure>()
            .is_some_and(|failure| ftp::is_rename_unsupported(&failure.0))
    })
}

fn normalize_ftp_dir(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return "/".into();
    }
    if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && (trimmed.len() == 2 || matches!(trimmed.as_bytes()[2], b'/' | b'\\'))
    {
        let normalized = trimmed.replace('\\', "/");
        if normalized.len() == 2 {
            return format!("/{normalized}/");
        }
        return format!("/{normalized}");
    }
    if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{}", trimmed.trim_start_matches('/'))
    }
}

fn ftp_wire_path(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        if bytes.len() == 3 {
            return format!("{}/", &path[1..]);
        }
        if bytes[3] == b'/' {
            return path[1..].to_owned();
        }
    }
    path.to_owned()
}

struct ActionOutput {
    listing: Option<(String, Vec<ftp::Entry>)>,
    size: Option<u64>,
    stat: Option<(Option<u64>, Option<String>)>,
}

struct ReconnectContext<'a> {
    profile: &'a Profile,
    password: &'a Zeroizing<String>,
    send: &'a sftp::EventSender,
    stop: &'a AtomicBool,
}

fn is_reconnectable_adapter_error(error: &anyhow::Error) -> bool {
    if ftp::is_reconnectable_error(error) {
        return true;
    }
    error.chain().any(|cause| {
        cause
            .downcast_ref::<FtpFailure>()
            .is_some_and(|failure| ftp::is_reconnectable_error(&failure.0))
    })
}

fn sleep_with_cancel(delay: Duration, stop: &AtomicBool, cancel: Option<&AtomicBool>) -> bool {
    if delay.is_zero() {
        return !stop.load(Ordering::Relaxed)
            && !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
    }
    let deadline = std::time::Instant::now() + delay;
    while std::time::Instant::now() < deadline {
        if stop.load(Ordering::Relaxed)
            || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return false;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
    !stop.load(Ordering::Relaxed) && !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

fn connect_ftp_once(
    profile: &Profile,
    password: &Zeroizing<String>,
    send: &sftp::EventSender,
    stop: &AtomicBool,
    cancel: Option<&AtomicBool>,
) -> std::result::Result<(ftp::Connection, String), (Option<Arc<anyhow::Error>>, String)> {
    let mut connection = ftp::Connection::start_for_adapter(
        profile.host.clone(),
        profile.port,
        profile.user.clone(),
        password.clone(),
        profile.security,
        profile.active,
        profile.effective_ftp_keepalive(),
    );
    let mut failure = None;
    loop {
        if stop.load(Ordering::Relaxed)
            || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            connection.shutdown_and_wait();
            return Err((
                None,
                crate::i18n::text("msg.efdfb28539c04e04").to_owned(),
            ));
        }
        match connection.events.recv_timeout(Duration::from_millis(50)) {
            Ok(ftp::Event::Trust {
                host,
                fingerprint,
                previous_fingerprint,
                answer,
            }) => {
                let _ = send.send(sftp::Event::Diagnostic {
                    message: format!("FTPS certificate verification requested for {host}"),
                    is_error: false,
                });
                if send
                    .send(sftp::Event::Trust {
                        host,
                        fingerprint,
                        previous_fingerprint,
                        answer,
                    })
                    .is_err()
                {
                    connection.shutdown_and_wait();
                    return Err((
                        None,
                        crate::i18n::text("msg.ef9384b14aef0509").to_owned(),
                    ));
                }
            }
            Ok(ftp::Event::Diagnostic(message)) => {
                let _ = send.send(sftp::Event::Diagnostic {
                    message,
                    is_error: false,
                });
            }
            Ok(ftp::Event::Home(home)) | Ok(ftp::Event::Listed(home, _)) => {
                return Ok((connection, normalize_ftp_dir(&home)));
            }
            Ok(ftp::Event::FailureDetail(error)) => failure = Some(error),
            Ok(ftp::Event::Failed(error)) => {
                connection.shutdown_and_wait();
                return Err((failure.take(), error));
            }
            Ok(ftp::Event::Closed) => {
                connection.shutdown_and_wait();
                return Err((
                    failure.take(),
                    crate::i18n::text("msg.eb238482b89dd92a").into(),
                ));
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => {
                connection.shutdown_and_wait();
                return Err((
                    None,
                    crate::i18n::text("msg.ef9384b14aef0509").into(),
                ));
            }
        }
    }
}

fn reconnect_ftp_session(
    connection: &mut ftp::Connection,
    ctx: &ReconnectContext<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    const DELAYS_MS: [u64; 4] = [0, 500, 1_500, 4_000];
    connection.shutdown_and_wait();
    let mut last_error: Option<anyhow::Error> = None;
    for (idx, delay_ms) in DELAYS_MS.iter().enumerate() {
        if !sleep_with_cancel(Duration::from_millis(*delay_ms), ctx.stop, cancel) {
            bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
        }
        let _ = ctx.send.send(sftp::Event::Diagnostic {
            message: format!("Reconnecting FTP (attempt {}/{})", idx + 1, DELAYS_MS.len()),
            is_error: false,
        });
        match connect_ftp_once(ctx.profile, ctx.password, ctx.send, ctx.stop, cancel) {
            Ok((new_conn, _home)) => {
                *connection = new_conn;
                let _ = ctx.send.send(sftp::Event::Diagnostic {
                    message: format!("FTP reconnected on attempt {}", idx + 1),
                    is_error: false,
                });
                return Ok(());
            }
            Err((detail, error)) => {
                let is_auth = detail.as_ref().is_some_and(|e| ftp::is_auth_failure(e));
                let err = match detail {
                    Some(d) => anyhow::anyhow!(FtpFailure(d)),
                    None => anyhow::anyhow!("{error}"),
                };
                if is_auth {
                    return Err(err);
                }
                last_error = Some(err);
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.8d389fb153a3682e"))))
}

fn hash_local_file(path: &Path, cancel: &AtomicBool) -> Result<(u64, [u8; 32])> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !crate::sftp::local_link(&meta),
        crate::file_ops::LocalizedFileError("msg.439456a514bdf91b")
    );
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
        );
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hasher.finalize().into()))
}

fn hash_local_tree(
    root: &Path,
    rel: &str,
    depth: usize,
    cancel: &AtomicBool,
    hasher: &mut Sha256,
    total_bytes: &mut u64,
) -> Result<()> {
    ensure!(
        depth <= 128,
        crate::file_ops::LocalizedFileError("msg.fd8e03f3545ab423")
    );
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
    );
    let mut entries = std::fs::read_dir(root)?
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_path = entry.path();
        let child_rel = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let meta = std::fs::symlink_metadata(&child_path)?;
        ensure!(
            !crate::sftp::local_link(&meta),
            crate::file_ops::LocalizedFileError("msg.439456a514bdf91b")
        );
        if meta.is_dir() {
            hasher.update(b"D:");
            hasher.update(child_rel.as_bytes());
            hasher.update(b"\0");
            hash_local_tree(&child_path, &child_rel, depth + 1, cancel, hasher, total_bytes)?;
        } else if meta.is_file() {
            let (sz, digest) = hash_local_file(&child_path, cancel)?;
            *total_bytes = total_bytes.saturating_add(sz);
            hasher.update(b"F:");
            hasher.update(child_rel.as_bytes());
            hasher.update(b"\0");
            hasher.update(sz.to_le_bytes());
            hasher.update(digest);
        } else {
            bail!(crate::file_ops::LocalizedFileError("msg.439456a514bdf91b"));
        }
    }
    Ok(())
}

fn staged_digest(path: &Path, directory: bool, cancel: &AtomicBool) -> Result<(u64, [u8; 32])> {
    if !directory {
        return hash_local_file(path, cancel);
    }
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !crate::sftp::local_link(&meta),
        crate::file_ops::LocalizedFileError("msg.439456a514bdf91b")
    );
    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;
    hash_local_tree(path, "", 0, cancel, &mut hasher, &mut total_bytes)?;
    Ok((total_bytes, hasher.finalize().into()))
}

fn remote_stat(
    connection: &ftp::Connection,
    parent: &str,
    name: &str,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<(Option<u64>, Option<String>)> {
    action(
        connection,
        ftp::Action::Cwd(ftp_wire_path(parent)),
        request,
        send,
        stop,
    )?;
    let output = action(
        connection,
        ftp::Action::Stat(name.to_owned()),
        request,
        send,
        stop,
    )?;
    Ok(output.stat.unwrap_or((None, None)))
}

fn action(
    connection: &ftp::Connection,
    action: ftp::Action,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<ActionOutput> {
    ensure!(
        !cancelled(stop, request),
        crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc")
    );
    connection.clear_cancel();
    connection
        .requests
        .try_send(action)
        .context(crate::file_ops::LocalizedFileError("msg.12f63ca8eb2e8956"))?;
    let mut listing = None;
    let mut size = None;
    let mut stat = None;
    let mut failure = None;
    let mut cancelling = false;
    let mut cancel_deadline = None;
    loop {
        if !cancelling && cancelled(stop, request) {
            cancelling = true;
            connection.cancel_current();
            cancel_deadline = Some(std::time::Instant::now() + Duration::from_secs(3));
        }
        if cancel_deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            connection.abort_connection();
            bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
        }
        match connection.events.recv_timeout(Duration::from_millis(50)) {
            Ok(ftp::Event::Trust {
                host,
                fingerprint,
                previous_fingerprint,
                answer,
            }) => {
                let _ = send.send(sftp::Event::Trust {
                    host,
                    fingerprint,
                    previous_fingerprint,
                    answer,
                });
            }
            Ok(ftp::Event::Listed(path, values)) if !cancelling => {
                listing = Some((normalize_ftp_dir(&path), values));
            }
            Ok(ftp::Event::Listed(..)) => {}
            Ok(ftp::Event::Size(value)) if !cancelling => size = value,
            Ok(ftp::Event::Size(_)) => {}
            Ok(ftp::Event::Stat { size: s, mtime }) if !cancelling => stat = Some((s, mtime)),
            Ok(ftp::Event::Stat { .. }) => {}
            Ok(ftp::Event::Progress(done)) if !cancelling => {
                let _ = send.send(sftp::Event::Progress {
                    id: request.id,
                    done,
                    total: 0,
                });
            }
            Ok(ftp::Event::Progress(_)) => {}
            Ok(ftp::Event::Item(path)) if !cancelling => {
                let _ = send.send(sftp::Event::Item {
                    id: request.id,
                    path,
                });
            }
            Ok(ftp::Event::Item(_)) => {}
            Ok(ftp::Event::Notice(message)) if !cancelling => {
                let _ = send.send(sftp::Event::Notice(message));
            }
            Ok(ftp::Event::Notice(_)) => {}
            Ok(ftp::Event::NoticeDetail {
                kind,
                error,
                original,
            }) if !cancelling => {
                let _ = send.send(sftp::Event::NoticeDetail {
                    kind,
                    error,
                    original,
                });
            }
            Ok(ftp::Event::NoticeDetail { .. }) => {}
            Ok(ftp::Event::Finished) => {
                if cancelling {
                    bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
                }
                return Ok(ActionOutput {
                    listing,
                    size,
                    stat,
                });
            }
            Ok(ftp::Event::FailureDetail(error)) if !cancelling => failure = Some(error),
            Ok(ftp::Event::FailureDetail(_)) => {}
            Ok(ftp::Event::Failed(error)) => {
                if cancelling {
                    bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
                }
                match failure.take() {
                    Some(detail) => return Err(anyhow::anyhow!(FtpFailure(detail))),
                    None => bail!("{error}"),
                }
            }
            Ok(ftp::Event::Closed) => {
                if cancelling {
                    bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
                }
                bail!(crate::file_ops::LocalizedFileError("msg.646f87b15b1efb05"))
            }
            Ok(ftp::Event::Diagnostic(message)) => {
                let _ = send.send(sftp::Event::Diagnostic {
                    message,
                    is_error: false,
                });
            }
            Ok(ftp::Event::Ready | ftp::Event::Home(_)) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if cancelling {
                    bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
                }
                bail!(crate::file_ops::LocalizedFileError("msg.ef9384b14aef0509"))
            }
        }
    }
}
fn list(
    connection: &ftp::Connection,
    path: &str,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<(String, Vec<sftp::Entry>)> {
    ftp::validate_arg(path)?;
    ensure!(
        path.starts_with('/'),
        crate::file_ops::LocalizedFileError("msg.ba2b31a596f32011")
    );
    let (cwd, values) = action(
        connection,
        ftp::Action::List(Some(ftp_wire_path(path))),
        request,
        send,
        stop,
    )?
    .listing
    .context(crate::file_ops::LocalizedFileError("msg.43e1e0bafbc16b49"))?;
    Ok((cwd.clone(), entries(&cwd, values)?))
}
fn cd_parent(
    connection: &ftp::Connection,
    path: &str,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<String> {
    let (parent, name) = split(path)?;
    action(
        connection,
        ftp::Action::Cwd(ftp_wire_path(&parent)),
        request,
        send,
        stop,
    )?;
    Ok(name)
}
fn download(
    connection: &ftp::Connection,
    remote: &str,
    local: PathBuf,
    directory: bool,
    overwrite: bool,
    resume: bool,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let name = if directory {
        if let Some(total) = directory_size(connection, remote, request, send, stop, 0)? {
            send.send(sftp::Event::TransferSize { id: request.id, total })?;
        }
        cd_parent(connection, remote, request, send, stop)?
    } else {
        let name = cd_parent(connection, remote, request, send, stop)?;
        if let Ok(output) = action(
            connection,
            ftp::Action::Size(name.clone()),
            request,
            send,
            stop,
        ) {
            if let Some(total) = output.size {
                send.send(sftp::Event::TransferSize {
                    id: request.id,
                    total,
                })?;
            }
        }
        name
    };
    action(
        connection,
        ftp::Action::Download {
            remote: name,
            local,
            directory,
            overwrite,
            resume,
        },
        request,
        send,
        stop,
    )?;
    Ok(())
}
fn directory_size(
    connection: &ftp::Connection,
    remote: &str,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
    depth: usize,
) -> Result<Option<u64>> {
    ensure!(depth < 128, crate::file_ops::LocalizedFileError("msg.49988e9f7b545d2b"));
    let (_, entries) = list(connection, remote, request, send, stop)?;
    let mut bytes = 0u64;
    for entry in entries {
        let size = if entry.directory {
            directory_size(connection, &entry.path, request, send, stop, depth + 1)?
        } else {
            entry.size
        };
        let Some(size) = size else { return Ok(None) };
        bytes = bytes.saturating_add(size);
    }
    Ok(Some(bytes))
}
fn upload(
    connection: &ftp::Connection,
    local: PathBuf,
    remote: &str,
    directory: bool,
    overwrite: bool,
    resume: bool,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let total = crate::file_ops::local_copy_size(&local, &|| cancelled(stop, request), 0)?;
    send.send(sftp::Event::TransferSize {
        id: request.id,
        total,
    })?;
    let name = cd_parent(connection, remote, request, send, stop)?;
    action(
        connection,
        ftp::Action::Upload {
            local,
            remote: name,
            directory,
            overwrite,
            resume,
        },
        request,
        send,
        stop,
    )?;
    Ok(())
}
fn read_text(
    connection: &ftp::Connection,
    path: &str,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<String> {
    let (parent, name) = split(path)?;
    let (_, values) = list(connection, &parent, request, send, stop)?;
    let entry = values
        .iter()
        .find(|e| e.name == name)
        .context(crate::file_ops::LocalizedFileError("msg.9c2939b961b3a547"))?;
    ensure!(
        entry.regular && entry.size.is_some_and(|n| n <= 4 * 1024 * 1024),
        crate::file_ops::LocalizedFileError("msg.f973d790624e1a63")
    );
    let temp = tempfile::tempdir()?;
    let local = temp.path().join("document");
    action(
        connection,
        ftp::Action::DownloadText {
            remote: name,
            local: local.clone(),
        },
        request,
        send,
        stop,
    )?;
    let bytes = std::fs::read(local)?;
    ensure!(
        bytes.len() <= 4 * 1024 * 1024 && !bytes.contains(&0),
        crate::file_ops::LocalizedFileError("msg.ebae55740c17ac59")
    );
    Ok(String::from_utf8(bytes)
        .context(crate::file_ops::LocalizedFileError("msg.ecfd8b806625cef8"))?)
}
fn remove(
    connection: &ftp::Connection,
    path: &str,
    directory: bool,
    recursive: bool,
    depth: usize,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    ensure!(
        depth <= 128,
        crate::file_ops::LocalizedFileError("msg.fd8e03f3545ab423")
    );
    if directory && recursive {
        let (_, children) = list(connection, path, request, send, stop)?;
        for child in children {
            ensure!(
                child.directory || child.regular,
                crate::file_ops::LocalizedFileError("msg.3253e91a2f498ec7")
            );
            remove(
                connection,
                &child.path,
                child.directory,
                true,
                depth + 1,
                request,
                send,
                stop,
            )?;
        }
    }
    let name = cd_parent(connection, path, request, send, stop)?;
    action(
        connection,
        ftp::Action::Remove { name, directory },
        request,
        send,
        stop,
    )?;
    Ok(())
}
fn execute(
    connection: &mut ftp::Connection,
    ctx: &ReconnectContext<'_>,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    use sftp::Operation;
    if let Some(result) =
        request.run_backup(stop, |download| execute(connection, ctx, download, send, stop))
    {
        return result;
    }
    match &request.operation {
        Operation::List(path) => {
            let (path, entries) = list(connection, path, request, send, stop)?;
            send.send(sftp::Event::Listed {
                id: request.id,
                path,
                entries,
            })?;
        }
        Operation::SearchNames { root, query } => {
            let (entries, warnings) = crate::file_ops::search_names(
                root,
                query,
                || cancelled(stop, request),
                |path| list(connection, path, request, send, stop).map(|(_, entries)| entries),
            )?;
            send.send(sftp::Event::SearchResults {
                id: request.id,
                entries,
                warnings,
            })?;
        }
        Operation::BackupDownload { .. } => {
            bail!(crate::file_ops::LocalizedFileError("msg.ef9384b14aef0509"))
        }
        Operation::Download {
            remote,
            local,
            directory,
            options,
            ..
        } => download(
            connection,
            remote,
            local.clone(),
            *directory,
            options.overwrite,
            options.resume,
            request,
            send,
            stop,
        )?,
        Operation::Upload {
            local,
            remote,
            directory,
            options,
            ..
        } => upload(
            connection,
            local.clone(),
            remote,
            *directory,
            options.overwrite,
            options.resume,
            request,
            send,
            stop,
        )?,
        Operation::Mkdir(path) => {
            let name = cd_parent(connection, path, request, send, stop)?;
            action(connection, ftp::Action::Mkdir(name), request, send, stop)?;
        }
        Operation::Rename { from, to } => {
            let (parent, name) = split(from)?;
            let (destination, new_name) = split(to)?;
            if parent == destination {
                let (_, items) = list(connection, &parent, request, send, stop)?;
                ensure!(
                    !items.iter().any(|e| e.name == new_name),
                    crate::file_ops::LocalizedFileError("msg.b4be0c8928aa4f2f")
                );
                action(
                    connection,
                    ftp::Action::Rename {
                        from: name,
                        to: new_name,
                    },
                    request,
                    send,
                    stop,
                )?;
            } else {
                let from_trimmed = from.trim_end_matches('/');
                ensure!(
                    destination != from_trimmed
                        && !destination.starts_with(&format!("{from_trimmed}/")),
                    crate::file_ops::LocalizedFileError("msg.a4158a9a7f9da8fc")
                );
                let (_, source_items) = list(connection, &parent, request, send, stop)?;
                let source_entry = source_items
                    .iter()
                    .find(|e| e.name == name)
                    .cloned()
                    .context(crate::file_ops::LocalizedFileError("msg.43e1e0bafbc16b49"))?;
                ensure!(
                    source_entry.directory || source_entry.regular,
                    crate::file_ops::LocalizedFileError("msg.af6f902e0515b407")
                );
                let (_, dest_items) = list(connection, &destination, request, send, stop)?;
                ensure!(
                    !dest_items.iter().any(|e| e.name == new_name),
                    crate::file_ops::LocalizedFileError("msg.b4be0c8928aa4f2f")
                );
                let to_trimmed = to.trim_end_matches('/');
                match action(
                    connection,
                    ftp::Action::RenamePath {
                        from: ftp_wire_path(from_trimmed),
                        to: ftp_wire_path(to_trimmed),
                    },
                    request,
                    send,
                    stop,
                ) {
                    Ok(_) => {}
                    Err(rename_err) if is_rename_unsupported_error(&rename_err) => {
                        let temp = tempfile::tempdir()?;
                        let staged = temp.path().join("staged-move");
                        download(
                            connection,
                            from,
                            staged.clone(),
                            source_entry.directory,
                            false,
                            false,
                            request,
                            send,
                            stop,
                        )?;
                        upload(
                            connection,
                            staged.clone(),
                            to,
                            source_entry.directory,
                            true,
                            false,
                            request,
                            send,
                            stop,
                        )?;
                        let checked = temp.path().join("verified-move");
                        download(
                            connection,
                            from,
                            checked.clone(),
                            source_entry.directory,
                            false,
                            false,
                            request,
                            send,
                            stop,
                        )?;
                        crate::file_ops::verify_same_tree(&checked, &staged, &request.cancel)?;
                        ensure!(
                            !cancelled(stop, request),
                            crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
                        );
                        remove(
                            connection,
                            from,
                            source_entry.directory,
                            source_entry.directory,
                            0,
                            request,
                            send,
                            stop,
                        )?;
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        Operation::RemoveVerified {
            path,
            staged,
            directory,
        } => {
            let local_before = staged_digest(staged, *directory, &request.cancel)?;
            ensure!(
                !cancelled(stop, request),
                crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
            );
            let (parent, name) = split(path)?;
            let (_, items) = list(connection, &parent, request, send, stop)?;
            let source_entry = items
                .iter()
                .find(|item| item.name == name)
                .cloned()
                .context(crate::file_ops::LocalizedFileError("msg.43e1e0bafbc16b49"))?;
            ensure!(
                source_entry.directory == *directory
                    && (*directory || source_entry.regular),
                crate::file_ops::LocalizedFileError("msg.af6f902e0515b407")
            );
            if !*directory {
                ensure!(
                    source_entry
                        .size
                        .is_none_or(|sz| sz == local_before.0),
                    crate::file_ops::LocalizedFileError("msg.966464da2bb4c253")
                );
            }
            let before_stat = if !*directory {
                let stat = remote_stat(connection, &parent, &name, request, send, stop)?;
                ensure!(
                    stat.0.is_none_or(|sz| sz == local_before.0),
                    crate::file_ops::LocalizedFileError("msg.966464da2bb4c253")
                );
                Some(stat)
            } else {
                None
            };
            let token = crate::transfer_stage::Checkpoint::new(crate::transfer_stage::Stamp {
                size: local_before.0,
                modified_ns: None,
            })?;
            let captured = format!("{}.move", token.remote_path(path));
            let (_, capture_name) = split(&captured)?;
            ensure!(
                !items.iter().any(|item| item.name == capture_name),
                crate::file_ops::LocalizedFileError("msg.b4be0c8928aa4f2f")
            );
            cd_parent(connection, path, request, send, stop)?;
            action(
                connection,
                ftp::Action::Rename {
                    from: name.clone(),
                    to: capture_name.clone(),
                },
                request,
                send,
                stop,
            )?;
            let result = (|| -> Result<()> {
                if let Some(expected_stat) = &before_stat {
                    let after_stat =
                        remote_stat(connection, &parent, &capture_name, request, send, stop)?;
                    ensure!(
                        after_stat == *expected_stat
                            && after_stat.0.is_none_or(|sz| sz == local_before.0),
                        crate::file_ops::LocalizedFileError("msg.966464da2bb4c253")
                    );
                }
                let (_, after_items) = list(connection, &parent, request, send, stop)?;
                ensure!(
                    !after_items.iter().any(|item| item.name == name),
                    crate::file_ops::LocalizedFileError("msg.70777488b7259898")
                );
                ensure!(
                    after_items.iter().any(|item| item.name == capture_name),
                    crate::file_ops::LocalizedFileError("msg.43e1e0bafbc16b49")
                );
                ensure!(
                    staged_digest(staged, *directory, &request.cancel)? == local_before,
                    crate::file_ops::LocalizedFileError("msg.966464da2bb4c253")
                );
                ensure!(
                    !cancelled(stop, request),
                    crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
                );
                remove(
                    connection,
                    &captured,
                    *directory,
                    *directory,
                    0,
                    request,
                    send,
                    stop,
                )?;
                Ok(())
            })();
            if let Err(err) = result {
                let rollback_req = sftp::Request {
                    id: request.id,
                    operation: sftp::Operation::List(parent.clone()),
                    cancel: Arc::new(AtomicBool::new(false)),
                    completion: None,
                };
                let try_rollback = |conn: &ftp::Connection| -> Result<()> {
                    action(
                        conn,
                        ftp::Action::Cwd(ftp_wire_path(&parent)),
                        &rollback_req,
                        send,
                        stop,
                    )?;
                    action(
                        conn,
                        ftp::Action::Rename {
                            from: capture_name.clone(),
                            to: name.clone(),
                        },
                        &rollback_req,
                        send,
                        stop,
                    )?;
                    Ok(())
                };
                let rolled_back = if !connection.is_stopped() && try_rollback(connection).is_ok() {
                    true
                } else if !stop.load(Ordering::Relaxed)
                    && reconnect_ftp_session(connection, ctx, None).is_ok()
                {
                    try_rollback(connection).is_ok()
                } else {
                    false
                };
                if rolled_back {
                    return Err(err);
                }
                return Err(err).with_context(|| {
                    crate::tr_format!("msg.0e772a52bcd66da9", path = captured)
                });
            }
        }
        Operation::Remove {
            path,
            directory,
            recursive,
        } => remove(
            connection, path, *directory, *recursive, 0, request, send, stop,
        )?,
        Operation::ReadText(path) => {
            let text = read_text(connection, path, request, send, stop)?;
            send.send(sftp::Event::Text {
                path: path.clone(),
                text,
            })?;
        }
        Operation::WriteText {
            path,
            text,
            original,
            ..
        } => {
            ensure!(
                text.len() <= 4 * 1024 * 1024,
                crate::file_ops::LocalizedFileError("msg.4b0676849d7bfcb2")
            );
            ensure!(
                read_text(connection, path, request, send, stop)? == *original,
                crate::file_ops::LocalizedFileError("msg.402a437ce6a1ef86")
            );
            let temp = tempfile::tempdir()?;
            let local = temp.path().join("document");
            std::fs::write(&local, text.as_bytes())?;
            let name = cd_parent(connection, path, request, send, stop)?;
            action(
                connection,
                ftp::Action::WriteText {
                    local,
                    remote: name,
                },
                request,
                send,
                stop,
            )?;
            send.send(sftp::Event::TextSaved(path.clone()))?;
        }
        Operation::CopyRemote {
            paths,
            directory,
            overwrite,
        } => {
            let temp = tempfile::tempdir()?;
            for (i, path) in paths.iter().enumerate() {
                let (parent, name) = split(path)?;
                let (_, values) = list(connection, &parent, request, send, stop)?;
                let entry = values
                    .into_iter()
                    .find(|e| e.name == name)
                    .context(crate::file_ops::LocalizedFileError("msg.e426061427a2e07f"))?;
                ensure!(
                    entry.directory || entry.regular,
                    crate::file_ops::LocalizedFileError("msg.1c9315d9c85cc6fa")
                );
                let target = format!("{}/{}", directory.trim_end_matches('/'), name);
                ensure!(
                    target != *path
                        && (!entry.directory
                            || !target.starts_with(&format!("{}/", path.trim_end_matches('/')))),
                    crate::file_ops::LocalizedFileError("msg.672b1e8cbd4e0419")
                );
                let local = temp.path().join(i.to_string());
                download(
                    connection,
                    path,
                    local.clone(),
                    entry.directory,
                    false,
                    false,
                    request,
                    send,
                    stop,
                )?;
                upload(
                    connection,
                    local,
                    &target,
                    entry.directory,
                    *overwrite,
                    false,
                    request,
                    send,
                    stop,
                )?;
            }
        }
        Operation::CreateFile(_) => {
            bail!(crate::file_ops::LocalizedFileError("msg.8a84d0fca0ad8a6c"))
        }
        Operation::Chmod { .. } | Operation::Archive { .. } | Operation::Compress { .. } => {
            bail!(crate::file_ops::LocalizedFileError("msg.dbacfd4ba0355676"))
        }
    }
    Ok(())
}
fn prompt_ftp_password(
    profile: &Profile,
    retry: bool,
    retry_reason: Option<&str>,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<Zeroizing<String>> {
    let (answer, result) = mpsc::channel();
    let instructions = if retry {
        let retry_text = crate::i18n::text("msg.80fa428cb9f34ae4");
        let mut parts = vec![retry_text.to_owned()];
        if let Some(reason) = retry_reason.map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(reason.to_owned());
        }
        if profile.security == ftp::Security::Plain {
            parts.push(crate::i18n::text("msg.51deb0a86ad07dd6").to_owned());
        }
        parts.join("\n")
    } else if profile.security == ftp::Security::Plain {
        crate::i18n::text("msg.51deb0a86ad07dd6").into()
    } else {
        crate::i18n::text("msg.6936ed406867a72c").into()
    };
    send.send(sftp::Event::Authentication {
        source: sftp::AuthSource::Password,
        host: format!("{}:{}", profile.host, profile.port),
        username: profile.user.clone(),
        instructions,
        prompts: vec![sftp::AuthPrompt {
            text: crate::i18n::text("msg.cb1a2074b3a027ff").into(),
            echo: false,
        }],
        answer,
    })?;
    loop {
        ensure!(
            !stop.load(Ordering::Relaxed),
            crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")
        );
        match result.recv_timeout(Duration::from_millis(50)) {
            Ok(Some(mut values)) if values.len() == 1 => return Ok(values.remove(0)),
            Ok(_) => bail!(crate::file_ops::LocalizedFileError("msg.16a549eb1277b86f")),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => bail!(crate::file_ops::LocalizedFileError("msg.823d4984ac98867c")),
        }
    }
}

fn drain_idle_events(
    connection: &ftp::Connection,
    idle_failure: &mut Option<Arc<anyhow::Error>>,
) -> Result<bool> {
    loop {
        match connection.events.try_recv() {
            Ok(ftp::Event::FailureDetail(error)) => *idle_failure = Some(error),
            Ok(ftp::Event::Failed(message)) => match idle_failure.take() {
                Some(detail) => return Err(anyhow::anyhow!(FtpFailure(detail))),
                None => bail!("{message}"),
            },
            Ok(ftp::Event::Closed) | Err(mpsc::TryRecvError::Disconnected) => return Ok(true),
            Ok(_) => {}
            Err(mpsc::TryRecvError::Empty) => return Ok(false),
        }
    }
}

pub(super) fn start(profile: Profile, mut password: Zeroizing<String>) -> sftp::Connection {
    sftp::Connection::adapter(move |receive, send, stop| {
        let mut work = || -> Result<()> {
            let mut auth_retries = 0usize;
            let mut retrying_auth = false;
            let mut last_auth_reason: Option<String> = None;
            let (mut connection, home) = loop {
                if password.is_empty() && (!ftp::is_anonymous_user(&profile.user) || retrying_auth)
                {
                    password = prompt_ftp_password(
                        &profile,
                        retrying_auth,
                        last_auth_reason.as_deref(),
                        &send,
                        &stop,
                    )?;
                }
                match connect_ftp_once(&profile, &password, &send, &stop, None) {
                    Ok((connection, home)) => break (connection, home),
                    Err((detail, error)) => {
                        let is_530 = detail.as_ref().is_some_and(|e| ftp::is_auth_failure(e));
                        if is_530 && auth_retries < 8 && !stop.load(Ordering::Relaxed) {
                            let server_reply = detail
                                .as_ref()
                                .and_then(|e| ftp::reply_detail(e))
                                .map(|(code, text)| {
                                    if text.is_empty() {
                                        format!("FTP {code}")
                                    } else {
                                        format!("FTP {code}: {text}")
                                    }
                                });
                            let _ = send.send(sftp::Event::Diagnostic {
                                message: format!(
                                    "FTP login rejected (attempt {}): {}",
                                    auth_retries + 1,
                                    server_reply.as_deref().unwrap_or(&error)
                                ),
                                is_error: true,
                            });
                            last_auth_reason = server_reply;
                            let _ = send.send(sftp::Event::AuthRejected {
                                profile: profile.ssh_profile(),
                            });
                            auth_retries += 1;
                            retrying_auth = true;
                            password = Zeroizing::new(String::new());
                            continue;
                        }
                        match detail {
                            Some(detail) => return Err(anyhow::anyhow!(FtpFailure(detail))),
                            None => bail!("{error}"),
                        }
                    }
                }
            };
            let reconnect_ctx = ReconnectContext {
                profile: &profile,
                password: &password,
                send: &send,
                stop: &stop,
            };
            send.send(sftp::Event::Connected { home })?;
            let mut idle_failure: Option<Arc<anyhow::Error>> = None;
            while !stop.load(Ordering::Relaxed) {
                let closed = match drain_idle_events(&connection, &mut idle_failure) {
                    Ok(closed) => closed,
                    Err(error) => {
                        if !stop.load(Ordering::Relaxed) && is_reconnectable_adapter_error(&error) {
                            idle_failure = None;
                            if reconnect_ftp_session(&mut connection, &reconnect_ctx, None).is_ok()
                            {
                                continue;
                            }
                            connection.shutdown_and_wait();
                            return Err(error);
                        }
                        connection.shutdown_and_wait();
                        return Err(error);
                    }
                };
                if closed || connection.is_stopped() {
                    if !stop.load(Ordering::Relaxed) {
                        let _ = drain_idle_events(&connection, &mut idle_failure);
                        let can_reconnect = idle_failure
                            .as_ref()
                            .is_none_or(|detail| ftp::is_reconnectable_error(detail));
                        if can_reconnect {
                            let prev_failure = idle_failure.take();
                            if let Err(reconnect_err) =
                                reconnect_ftp_session(&mut connection, &reconnect_ctx, None)
                            {
                                return Err(match prev_failure {
                                    Some(detail) => anyhow::anyhow!(FtpFailure(detail)),
                                    None => reconnect_err,
                                });
                            }
                            continue;
                        }
                    }
                    connection.shutdown_and_wait();
                    let _ = drain_idle_events(&connection, &mut idle_failure)?;
                    match idle_failure.take() {
                        Some(detail) => return Err(anyhow::anyhow!(FtpFailure(detail))),
                        None => {
                            bail!(crate::file_ops::LocalizedFileError("msg.8d389fb153a3682e"))
                        }
                    }
                }
                let request = match receive.recv_timeout(Duration::from_millis(50)) {
                    Ok(request) => request,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                };
                send.send(sftp::Event::Started(request.id))?;
                let first_result =
                    execute(&mut connection, &reconnect_ctx, &request, &send, &stop);
                let mut reconnect_attempted = false;
                let final_result = match first_result {
                    Ok(()) => Ok(()),
                    Err(error)
                        if !cancelled(&stop, &request)
                            && (connection.is_stopped()
                                || is_reconnectable_adapter_error(&error)) =>
                    {
                        reconnect_attempted = true;
                        match &request.operation {
                            sftp::Operation::List(_)
                            | sftp::Operation::SearchNames { .. }
                            | sftp::Operation::ReadText(_) => {
                                match reconnect_ftp_session(
                                    &mut connection,
                                    &reconnect_ctx,
                                    Some(&request.cancel),
                                ) {
                                    Ok(()) => execute(
                                        &mut connection,
                                        &reconnect_ctx,
                                        &request,
                                        &send,
                                        &stop,
                                    ),
                                    Err(_) => Err(error),
                                }
                            }
                            sftp::Operation::Download {
                                remote,
                                local,
                                directory,
                                options,
                                protocol,
                            } => {
                                match reconnect_ftp_session(
                                    &mut connection,
                                    &reconnect_ctx,
                                    Some(&request.cancel),
                                ) {
                                    Ok(()) => {
                                        let mut resumed_opts = *options;
                                        resumed_opts.resume = true;
                                        let resumed_req = sftp::Request {
                                            id: request.id,
                                            operation: sftp::Operation::Download {
                                                remote: remote.clone(),
                                                local: local.clone(),
                                                directory: *directory,
                                                options: resumed_opts,
                                                protocol: *protocol,
                                            },
                                            cancel: request.cancel.clone(),
                                            completion: None,
                                        };
                                        execute(
                                            &mut connection,
                                            &reconnect_ctx,
                                            &resumed_req,
                                            &send,
                                            &stop,
                                        )
                                    }
                                    Err(_) => Err(error),
                                }
                            }
                            sftp::Operation::Upload {
                                local,
                                remote,
                                directory,
                                options,
                                protocol,
                            } => {
                                match reconnect_ftp_session(
                                    &mut connection,
                                    &reconnect_ctx,
                                    Some(&request.cancel),
                                ) {
                                    Ok(()) => {
                                        let mut resumed_opts = *options;
                                        resumed_opts.resume = true;
                                        let resumed_req = sftp::Request {
                                            id: request.id,
                                            operation: sftp::Operation::Upload {
                                                local: local.clone(),
                                                remote: remote.clone(),
                                                directory: *directory,
                                                options: resumed_opts,
                                                protocol: *protocol,
                                            },
                                            cancel: request.cancel.clone(),
                                            completion: None,
                                        };
                                        execute(
                                            &mut connection,
                                            &reconnect_ctx,
                                            &resumed_req,
                                            &send,
                                            &stop,
                                        )
                                    }
                                    Err(_) => Err(error),
                                }
                            }
                            _ => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                };
                let (event, op_error) = match final_result {
                    Ok(()) => (sftp::Event::Finished { id: request.id }, None),
                    Err(error) => {
                        let error = std::sync::Arc::new(error);
                        send.send(sftp::Event::FailureDetail {
                            id: request.id,
                            error: error.clone(),
                        })?;
                        (
                            sftp::Event::Failed {
                                id: request.id,
                                message: format!("{error:#}"),
                            },
                            Some(error),
                        )
                    }
                };
                if stop.load(Ordering::Relaxed) || connection.is_stopped() {
                    if !reconnect_attempted
                        && !stop.load(Ordering::Relaxed)
                        && connection.is_stopped()
                    {
                        if reconnect_ftp_session(&mut connection, &reconnect_ctx, None).is_ok() {
                            send.send(event)?;
                            drop(request);
                            continue;
                        }
                    }
                    connection.shutdown_and_wait();
                    send.send(event)?;
                    drop(request);
                    if !stop.load(Ordering::Relaxed) {
                        let _ = drain_idle_events(&connection, &mut idle_failure)?;
                        if let Some(detail) = idle_failure.take() {
                            return Err(anyhow::anyhow!(FtpFailure(detail)));
                        }
                        if let Some(error) = op_error {
                            let _ = send.send(sftp::Event::ConnectionFailureDetail(error.clone()));
                            let _ = send.send(sftp::Event::ConnectionFailed(format!("{error:#}")));
                            return Ok(());
                        }
                        bail!(crate::file_ops::LocalizedFileError("msg.8d389fb153a3682e"));
                    }
                    return Ok(());
                }
                send.send(event)?;
                drop(request);
            }
            Ok(())
        };
        if let Err(error) = work() {
            let error = std::sync::Arc::new(error);
            let _ = send.send(sftp::Event::ConnectionFailureDetail(error.clone()));
            let _ = send.send(sftp::Event::ConnectionFailed(format!("{error:#}")));
        }
        let _ = send.send(sftp::Event::Disconnected);
    })
}



