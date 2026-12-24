use crate::{ftp, sftp};
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::PathBuf,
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
                return Ok(ActionOutput { listing, size });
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
    connection: &ftp::Connection,
    request: &sftp::Request,
    send: &sftp::EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    use sftp::Operation;
    if let Some(result) = request.run_backup(stop, |download| execute(connection, download, send, stop)) {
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
        Operation::BackupDownload { .. } => unreachable!("backup request was prepared"),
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
            let temp = tempfile::tempdir()?;
            let checked = temp.path().join("verified-source");
            download(
                connection,
                path,
                checked.clone(),
                *directory,
                false,
                false,
                request,
                send,
                stop,
            )?;
            crate::file_ops::verify_same_tree(&checked, staged, &request.cancel)?;
            ensure!(
                !cancelled(stop, request),
                crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
            );
            let token = crate::transfer_stage::Checkpoint::new(crate::transfer_stage::Stamp {
                size: 0,
                modified_ns: None,
            })?;
            let captured = format!("{}.move", token.remote_path(path));
            let (parent, name) = split(path)?;
            let (_, capture_name) = split(&captured)?;
            let (_, items) = list(connection, &parent, request, send, stop)?;
            ensure!(
                !items.iter().any(|item| item.name == capture_name),
                crate::file_ops::LocalizedFileError("msg.b4be0c8928aa4f2f")
            );
            action(
                connection,
                ftp::Action::Rename {
                    from: name.clone(),
                    to: capture_name,
                },
                request,
                send,
                stop,
            )?;
            let result = (|| -> Result<()> {
                let checked = temp.path().join("captured-source");
                download(
                    connection,
                    &captured,
                    checked.clone(),
                    *directory,
                    false,
                    false,
                    request,
                    send,
                    stop,
                )?;
                crate::file_ops::verify_same_tree(&checked, staged, &request.cancel)?;
                let (_, items) = list(connection, &parent, request, send, stop)?;
                ensure!(
                    !items.iter().any(|item| item.name == name),
                    crate::file_ops::LocalizedFileError("msg.70777488b7259898")
                );
                ensure!(
                    !cancelled(stop, request),
                    crate::file_ops::LocalizedFileError("msg.37f35410635b4fad")
                );
                sftp::retained_backup_notice(send, &captured)?;
                Ok(())
            })();
            result.with_context(|| crate::tr_format!("msg.0e772a52bcd66da9", path = captured))?;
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
            let _name = cd_parent(connection, path, request, send, stop)?;
            action(connection, ftp::Action::WriteText, request, send, stop)?;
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
                let mut connection = ftp::Connection::start_for_adapter(
                    profile.host.clone(),
                    profile.port,
                    profile.user.clone(),
                    std::mem::take(&mut password),
                    profile.security,
                    profile.active,
                    profile.effective_ftp_keepalive(),
                );
                let mut failure = None;
                let outcome = loop {
                    ensure!(
                        !stop.load(Ordering::Relaxed),
                        crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04")
                    );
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
                            send.send(sftp::Event::Trust {
                                host,
                                fingerprint,
                                previous_fingerprint,
                                answer,
                            })?;
                        }
                        Ok(ftp::Event::Diagnostic(message)) => {
                            let _ = send.send(sftp::Event::Diagnostic {
                                message,
                                is_error: false,
                            });
                        }
                        Ok(ftp::Event::Home(home)) | Ok(ftp::Event::Listed(home, _)) => {
                            break Ok(normalize_ftp_dir(&home));
                        }
                        Ok(ftp::Event::FailureDetail(error)) => failure = Some(error),
                        Ok(ftp::Event::Failed(error)) => break Err((failure.take(), error)),
                        Ok(ftp::Event::Closed) => {
                            break Err((
                                failure.take(),
                                crate::i18n::text("msg.eb238482b89dd92a").into(),
                            ));
                        }
                        Ok(_) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(_) => {
                            bail!(crate::file_ops::LocalizedFileError("msg.ef9384b14aef0509"))
                        }
                    }
                };
                match outcome {
                    Ok(home) => break (connection, home),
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
                            connection.shutdown_and_wait();
                            continue;
                        }
                        connection.shutdown_and_wait();
                        match detail {
                            Some(detail) => return Err(anyhow::anyhow!(FtpFailure(detail))),
                            None => bail!("{error}"),
                        }
                    }
                }
            };
            send.send(sftp::Event::Connected { home })?;
            let mut idle_failure: Option<Arc<anyhow::Error>> = None;
            while !stop.load(Ordering::Relaxed) {
                let closed = match drain_idle_events(&connection, &mut idle_failure) {
                    Ok(closed) => closed,
                    Err(error) => {
                        connection.shutdown_and_wait();
                        return Err(error);
                    }
                };
                if closed || connection.is_stopped() {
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
                let (event, op_error) = match execute(&connection, &request, &send, &stop) {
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



