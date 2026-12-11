use super::{
    check_cancel, copy_file, local_link, remote_metadata, remote_stamp, require_remote_destination,
    stage, transient_ssh, Checkpoint, Entry, Event, Options, Request, Transport, UnconfirmedRename,
};
use anyhow::{bail, Context, Result};
use ssh2::{Channel, ExtendedData, OpenFlags, OpenType, RenameFlags};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::{atomic::AtomicBool, mpsc::Sender},
};

pub(super) struct Transfer<'a> {
    transport: &'a Transport,
    request: &'a Request,
    send: &'a crate::sftp::EventSender,
    stop: &'a AtomicBool,
    options: Options,
}

impl<'a> Transfer<'a> {
    pub(super) fn new(
        transport: &'a Transport,
        request: &'a Request,
        send: &'a crate::sftp::EventSender,
        stop: &'a AtomicBool,
        options: Options,
    ) -> Self {
        Self {
            transport,
            request,
            send,
            stop,
            options,
        }
    }

    pub(super) fn upload(&self, local: &Path, remote: &str) -> Result<()> {
        validate_path(remote)?;
        let sftp = self
            .transport
            .sftp
            .as_ref()
            .context(crate::file_ops::LocalizedFileError("msg.ea6d7064a1373e23"))?;
        let source = fs::symlink_metadata(local)?;
        if local_link(&source) || !source.is_file() {
            bail!(crate::file_ops::LocalizedFileError("msg.3fe93842357644d1"));
        }
        let mut input = File::open(local)?;
        let before = stage::local_stamp(&input.metadata()?);
        let mode = upload_mode(&source);
        require_remote_destination(sftp, remote, self.options.overwrite)?;
        let part = Checkpoint::new(before)?.remote_path(remote);
        let reserved = sftp.open_mode(
            Path::new(&part),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )?;
        drop(reserved);
        let outcome = (|| -> Result<()> {
            let mut channel = self.channel("-t", &part)?;
            self.read_status(&mut channel)?;
            let name = validate_path(&part)?;
            writeln!(channel, "C0600 {} {name}", before.size)?;
            self.read_status(&mut channel)?;
            copy_file(
                &mut input,
                &mut channel,
                before.size,
                0,
                self.request,
                self.send,
                self.stop,
            )?;
            if stage::local_stamp(&input.metadata()?) != before {
                bail!(crate::file_ops::LocalizedFileError("msg.763fd6231598b8cd"));
            }
            channel.write_all(&[0])?;
            self.read_status(&mut channel)?;
            finish_channel(
                channel,
                &self.transport.session,
                self.stop,
                &self.request.cancel,
            )?;
            let mut attributes = super::empty_stat();
            attributes.perm = Some(mode);
            if self.options.preserve_time {
                let time = |value: std::io::Result<std::time::SystemTime>| {
                    value
                        .ok()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|value| value.as_secs())
                };
                if let (Some(atime), Some(mtime)) =
                    (time(source.accessed()), time(source.modified()))
                {
                    attributes.atime = Some(atime);
                    attributes.mtime = Some(mtime);
                }
            }
            sftp.setstat(Path::new(&part), attributes)?;
            require_remote_destination(sftp, remote, self.options.overwrite)?;
            self.saving()?;
            let target_exists = sftp.lstat(Path::new(remote)).is_ok();
            let flags = if self.options.overwrite && target_exists {
                RenameFlags::OVERWRITE | RenameFlags::ATOMIC | RenameFlags::NATIVE
            } else {
                RenameFlags::empty()
            };
            sftp.rename(Path::new(&part), Path::new(remote), Some(flags))
                .map_err(|error| {
                    if transient_ssh(&error) {
                        anyhow::Error::new(error).context(UnconfirmedRename)
                    } else {
                        error.into()
                    }
                })
        })();
        if outcome.is_err() {
            if let Err(error) = super::remove_remote(sftp, &part) {
                let _ = self.send.send(Event::Notice(crate::tr_format!(
                    "msg.e825ebcb56131fda",
                    error = error,
                    part = part
                )));
            }
        }
        outcome
    }

    pub(super) fn download(&self, remote: &str, local: &Path) -> Result<()> {
        let name = validate_path(remote)?;
        let source = if let Some(sftp) = &self.transport.sftp {
            let stat = remote_metadata(sftp, remote)?
                .context(crate::file_ops::LocalizedFileError("msg.2c6f4c614124fbf5"))?;
            if !stat.is_file() {
                bail!(crate::file_ops::LocalizedFileError("msg.3fe93842357644d1"));
            }
            Some((remote_stamp(&stat)?, stat))
        } else {
            check_cancel(self.stop, &self.request.cancel)?;
            let path = quote(remote);
            self.shell(&format!("[ ! -L {path} ] && [ -f {path} ]"))
                .context(crate::file_ops::LocalizedFileError("msg.6e48792526a2e0c8"))?;
            None
        };
        let local = stage::local_destination(local)?;
        stage::require_new_local_destination(&local, self.options.overwrite)?;
        let mut output = tempfile::NamedTempFile::new_in(
            local
                .parent()
                .context(crate::file_ops::LocalizedFileError("msg.19d11a1a74494250"))?,
        )?;
        let mut channel = self.channel(
            if self.options.preserve_time && source.is_none() {
                "-p -f"
            } else {
                "-f"
            },
            remote,
        )?;
        channel.write_all(&[0])?;
        let header = self.read_header(&mut channel)?;
        if header.name != name
            || source
                .as_ref()
                .is_some_and(|(stamp, _)| stamp.size != header.size)
        {
            bail!(crate::file_ops::LocalizedFileError("msg.ea4631455c4f55bc"));
        }
        channel.write_all(&[0])?;
        let mut input = Read::take(&mut channel, header.size);
        copy_file(
            &mut input,
            output.as_file_mut(),
            header.size,
            0,
            self.request,
            self.send,
            self.stop,
        )?;
        self.read_status(&mut channel)?;
        channel.write_all(&[0])?;
        finish_channel(
            channel,
            &self.transport.session,
            self.stop,
            &self.request.cancel,
        )?;
        if let (Some(sftp), Some((stamp, _))) = (&self.transport.sftp, &source) {
            let current = remote_metadata(sftp, remote)?
                .context(crate::file_ops::LocalizedFileError("msg.539f0ea33853dbfd"))?;
            if !current.is_file() || remote_stamp(&current)? != *stamp {
                bail!(crate::file_ops::LocalizedFileError("msg.a93a189db0a1a459"));
            }
        }
        if self.options.preserve_time {
            let time = |value: u64| {
                filetime::FileTime::from_unix_time(value.min(i64::MAX as u64) as i64, 0)
            };
            let (atime, mtime) = source
                .as_ref()
                .map(|(_, stat)| (stat.atime, stat.mtime))
                .or_else(|| {
                    header
                        .times
                        .map(|(atime, mtime)| (Some(atime), Some(mtime)))
                })
                .unwrap_or_default();
            filetime::set_file_handle_times(output.as_file(), atime.map(time), mtime.map(time))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = source
                .as_ref()
                .and_then(|(_, stat)| stat.perm)
                .unwrap_or(header.mode);
            output
                .as_file()
                .set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
        }
        output.as_file().sync_all()?;
        stage::require_new_local_destination(&local, self.options.overwrite)?;
        self.saving()?;
        let committed = if self.options.overwrite {
            output.persist(&local)
        } else {
            output.persist_noclobber(&local)
        };
        committed
            .map_err(|error| error.error)
            .context(crate::file_ops::LocalizedFileError("msg.e6c74fc07de811f6"))?;
        Ok(())
    }

    pub(super) fn upload_compat(&self, local: &Path, remote: &str) -> Result<()> {
        validate_path(remote)?;
        let source = fs::symlink_metadata(local)?;
        if local_link(&source) || !source.is_file() {
            bail!(crate::file_ops::LocalizedFileError("msg.3fe93842357644d1"));
        }
        let mut input = File::open(local)?;
        let before = stage::local_stamp(&input.metadata()?);
        let part = Checkpoint::new(before)?.remote_path(remote);
        let temporary = quote(&part);
        let destination = quote(remote);
        let check_target = if self.options.overwrite {
            format!(
                "[ ! -L {destination} ] && {{ [ ! -e {destination} ] || [ -f {destination} ]; }}"
            )
        } else {
            format!("[ ! -e {destination} ] && [ ! -L {destination} ]")
        };
        self.shell(&format!(
            "{check_target} && (umask 077; set -C; : > {temporary})"
        ))
        .context(crate::file_ops::LocalizedFileError("msg.236be60ea91c4d0c"))?;
        let outcome = (|| -> Result<()> {
            let mut channel = self.channel(
                if self.options.preserve_time {
                    "-p -t"
                } else {
                    "-t"
                },
                &part,
            )?;
            self.read_status(&mut channel)?;
            if self.options.preserve_time {
                let timestamp = |time: std::io::Result<std::time::SystemTime>| {
                    time.ok()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|value| value.as_secs())
                };
                if let (Some(atime), Some(mtime)) =
                    (timestamp(source.accessed()), timestamp(source.modified()))
                {
                    writeln!(channel, "T{mtime} 0 {atime} 0")?;
                    self.read_status(&mut channel)?;
                }
            }
            writeln!(channel, "C0600 {} {}", before.size, validate_path(&part)?)?;
            self.read_status(&mut channel)?;
            copy_file(
                &mut input,
                &mut channel,
                before.size,
                0,
                self.request,
                self.send,
                self.stop,
            )?;
            if stage::local_stamp(&input.metadata()?) != before {
                bail!(crate::file_ops::LocalizedFileError("msg.763fd6231598b8cd"));
            }
            channel.write_all(&[0])?;
            self.read_status(&mut channel)?;
            finish_channel(
                channel,
                &self.transport.session,
                self.stop,
                &self.request.cancel,
            )?;
            self.saving()?;
            let publish = publish_command(&temporary, &destination, self.options.overwrite);
            self.shell(&format!(
                "{check_target} && chmod {:03o} {temporary} && {publish}",
                upload_mode(&source)
            ))
            .context(crate::file_ops::LocalizedFileError("msg.6ee82fb7cd78af02"))
        })();
        if let Err(error) = self.shell(&format!("rm -f -- {temporary}")) {
            let _ = self.send.send(Event::Notice(crate::tr_format!(
                "msg.e825ebcb56131fda",
                error = error,
                part = part
            )));
        }
        outcome
    }

    pub(super) fn upload_tree(&self, local: &Path, remote: &str, depth: usize) -> Result<()> {
        self.check_tree(remote, depth)?;
        let source = fs::symlink_metadata(local)?;
        if !source.is_dir() || local_link(&source) {
            bail!(crate::tr_format!("msg.e390122b213f49e4", local.display()));
        }
        let directory = quote(remote);
        let (parent, _) = remote
            .rsplit_once('/')
            .context(crate::file_ops::LocalizedFileError("msg.302d7043bca7098c"))?;
        let parent = quote(if parent.is_empty() { "/" } else { parent });
        self.shell(&format!(
            "(CDPATH=; cd -P {parent} && [ \"$PWD\" = {parent} ]) && \
             [ ! -L {directory} ] && {{ [ -d {directory} ] || mkdir {directory}; }} && \
             (CDPATH=; cd -P {directory} && [ \"$PWD\" = {directory} ])"
        ))
        .with_context(|| crate::tr_format!("msg.d9366b994e884540", remote = remote))?;
        for entry in fs::read_dir(local)? {
            check_cancel(self.stop, &self.request.cancel)?;
            let entry = entry?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if local_link(&metadata) || (!metadata.is_dir() && !metadata.is_file()) {
                bail!(crate::tr_format!(
                    "msg.aae0f4fdb0db9178",
                    entry.path().display()
                ));
            }
            let name = entry.file_name();
            let name = name
                .to_str()
                .context(crate::file_ops::LocalizedFileError("msg.f12880c419a794c7"))?;
            let child = crate::files::remote_child(remote, name)?;
            if metadata.is_dir() {
                self.upload_tree(&path, &child, depth + 1)?;
            } else {
                self.show_tree_item(&child)?;
                self.upload_compat(&path, &child)
                    .with_context(|| crate::tr_format!("msg.474a829ed6b2aeb2", child = child))?;
            }
        }
        Ok(())
    }

    pub(super) fn download_size(&self, remote: &str, depth: usize) -> Result<u64> {
        self.check_tree(remote, depth)?;
        Ok(0)
    }

    pub(super) fn download_tree(&self, remote: &str, local: &Path, depth: usize) -> Result<()> {
        self.check_tree(remote, depth)?;
        let (resolved, entries) = read_directory(
            &self.transport.session,
            remote,
            self.stop,
            &self.request.cancel,
        )?;
        if resolved != remote {
            bail!(crate::tr_format!("msg.6b9ea357b28914f7", remote = remote));
        }
        for entry in &entries {
            if !entry.directory && !entry.regular {
                bail!(crate::tr_format!("msg.aae0f4fdb0db9178", entry.name));
            }
        }
        match fs::symlink_metadata(local) {
            Ok(metadata) if metadata.is_dir() && !local_link(&metadata) => {}
            Ok(_) => bail!(crate::tr_format!("msg.59bf7b532418027e", local.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::create_dir(local)?,
            Err(error) => return Err(error.into()),
        }
        for entry in entries {
            check_cancel(self.stop, &self.request.cancel)?;
            if !entry.directory && !entry.regular {
                bail!(crate::tr_format!("msg.aae0f4fdb0db9178", entry.name));
            }
            let child = crate::files::local_child(local, &entry.name)?;
            if entry.directory {
                self.download_tree(&entry.path, &child, depth + 1)?;
            } else {
                self.show_tree_item(&entry.path)?;
                self.download(&entry.path, &child)
                    .with_context(|| crate::tr_format!("msg.cfdd34ac72ef2ce9", entry.path))?;
            }
        }
        Ok(())
    }

    fn check_tree(&self, path: &str, depth: usize) -> Result<()> {
        check_cancel(self.stop, &self.request.cancel)?;
        validate_path(path)?;
        if depth >= 128 {
            bail!(crate::file_ops::LocalizedFileError("msg.49988e9f7b545d2b"));
        }
        if path[1..]
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | "..") || part.contains('\\'))
        {
            bail!(crate::file_ops::LocalizedFileError("msg.ea507de7b415aa4b"));
        }
        Ok(())
    }

    fn show_tree_item(&self, path: &str) -> Result<()> {
        self.send.send(Event::Item {
            id: self.request.id,
            path: path.into(),
        })?;
        Ok(())
    }

    fn shell(&self, command: &str) -> Result<()> {
        let wrapped = format!("sh -c {}", quote(command));
        super::run_file_command(
            &self.transport.session,
            &wrapped,
            self.stop,
            &self.request.cancel,
        )
    }

    fn channel(&self, direction: &str, path: &str) -> Result<Channel> {
        check_cancel(self.stop, &self.request.cancel)?;
        validate_path(path)?;
        let quoted = quote(path);
        let mut channel = self.transport.session.channel_session()?;
        channel.handle_extended_data(ExtendedData::Normal)?;
        channel
            .exec(&format!("scp {direction} {quoted}"))
            .context(crate::file_ops::LocalizedFileError("msg.6b23dda0deb17cf0"))?;
        Ok(channel)
    }

    fn read_status(&self, channel: &mut Channel) -> Result<()> {
        read_status_nonblocking(
            &self.transport.session,
            channel,
            self.stop,
            &self.request.cancel,
        )
    }

    fn read_header(&self, channel: &mut Channel) -> Result<Header> {
        read_header_nonblocking(
            &self.transport.session,
            channel,
            self.stop,
            &self.request.cancel,
        )
    }

    fn saving(&self) -> Result<()> {
        check_cancel(self.stop, &self.request.cancel)?;
        self.send.send(Event::Phase {
            id: self.request.id,
            label: crate::sftp::Phase::SaveFile,
        })?;
        Ok(())
    }
}

fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\"'\"'"))
}

fn publish_command(temporary: &str, destination: &str, overwrite: bool) -> String {
    if overwrite {
        format!("mv -f -- {temporary} {destination}")
    } else {
        format!(
            "(ln -- {temporary} {destination} 2>/dev/null || ([ ! -e {destination} ] && [ ! -L {destination} ] && mv -- {temporary} {destination}))"
        )
    }
}

pub(super) fn list(
    session: &ssh2::Session,
    path: &str,
    id: u64,
    send: &crate::sftp::EventSender,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    let (path, entries) = read_directory(session, path, stop, cancel)?;
    send.send(Event::Listed { id, path, entries })?;
    Ok(())
}

fn read_directory(
    session: &ssh2::Session,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(String, Vec<Entry>)> {
    if (path != "." && !path.starts_with('/')) || path.chars().any(|c| c.is_control() || c == '\\')
    {
        bail!(crate::file_ops::LocalizedFileError("msg.35786e266218bbf0"));
    }
    check_cancel(stop, cancel)?;
    let inner = format!(
        "CDPATH=; cd -P {} || exit 1; printf '%s\\000' \"$PWD\"; \
         for entry in ./* ./.[!.]* ./..?*; do \
           if [ -L \"$entry\" ]; then kind=O; \
           elif [ -d \"$entry\" ]; then kind=D; \
           elif [ -f \"$entry\" ]; then kind=F; \
           elif [ -e \"$entry\" ]; then kind=O; else continue; fi; \
           printf '%s%s\\000' \"$kind\" \"${{entry#./}}\" || exit 1; \
         done; exit 0",
        quote(path),
    );
    let command = format!("sh -c {}", quote(&inner));
    let data = super::read_file_command(session, &command, stop, cancel, 8 * 1024 * 1024)?;
    parse_directory(&data, stop, cancel)
}
fn parse_directory(
    data: &[u8],
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(String, Vec<Entry>)> {
    let data = data
        .strip_suffix(&[0])
        .context(crate::file_ops::LocalizedFileError("msg.2b83274abfb357c7"))?;
    let mut records = data.split(|&byte| byte == 0);
    let cwd = std::str::from_utf8(
        records
            .next()
            .context(crate::file_ops::LocalizedFileError("msg.7dba7d650ea9123f"))?,
    )?;
    if !cwd.starts_with('/') || cwd.chars().any(|c| c.is_control() || c == '\\') {
        bail!(crate::file_ops::LocalizedFileError("msg.c374e11a1949329c"));
    }
    let mut entries = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for record in records {
        check_cancel(stop, cancel)?;
        let Some((&kind, raw_name)) = record.split_first() else {
            bail!(crate::file_ops::LocalizedFileError("msg.bb0fe742d4d01bbf"));
        };
        if !matches!(kind, b'D' | b'F' | b'O') {
            bail!(crate::file_ops::LocalizedFileError("msg.3d58d8b0ca39570b"));
        }
        let name = std::str::from_utf8(raw_name)
            .context(crate::file_ops::LocalizedFileError("msg.e4d594a7e1ce455d"))?;
        if name.chars().any(char::is_control) {
            bail!(crate::file_ops::LocalizedFileError("msg.72fbe2d663de4b8c"));
        }
        let path = crate::files::remote_child(cwd, name)
            .context(crate::file_ops::LocalizedFileError("msg.cf14e1cc13f38b56"))?;
        if !names.insert(name) {
            bail!(crate::file_ops::LocalizedFileError("msg.0811a8af5593d709"));
        }
        if entries.len() == 100_000 {
            bail!(crate::file_ops::LocalizedFileError("msg.02ea22c97c657fdc"));
        }
        entries.push(Entry {
            name: name.into(),
            path,
            directory: kind == b'D',
            regular: kind == b'F',
            size: None,
            mode: None,
            modified: None,
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok((cwd.into(), entries))
}

fn validate_path(path: &str) -> Result<&str> {
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        bail!(crate::file_ops::LocalizedFileError("msg.6a7a598019a99fb8"));
    }
    let name = path.rsplit('/').next().unwrap_or_default();
    if name.is_empty() || matches!(name, "." | "..") {
        bail!(crate::file_ops::LocalizedFileError("msg.4730721af92f252e"));
    }
    Ok(name)
}

fn drain_channel_stderr(channel: &mut Channel) -> String {
    let mut stderr = channel.stderr();
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 512];
    while bytes.len() < 4096 {
        match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                let take = count.min(4096 - bytes.len());
                bytes.extend_from_slice(&chunk[..take]);
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

fn read_byte_nonblocking(
    session: &ssh2::Session,
    channel: &mut Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<u8> {
    let _guard = super::BlockingGuard::nonblocking(session);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut byte = [0u8; 1];
    loop {
        check_cancel(stop, cancel)?;
        match channel.read(&mut byte) {
            Ok(1) => return Ok(byte[0]),
            Ok(0) => {
                let stderr = drain_channel_stderr(channel);
                if stderr.is_empty() {
                    bail!(crate::file_ops::LocalizedFileError("msg.da73f7758733f323"));
                }
                bail!(
                    "{}: {stderr}",
                    crate::file_ops::LocalizedFileError("msg.da73f7758733f323")
                );
            }
            Ok(_) => unreachable!(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    bail!(crate::file_ops::LocalizedFileError("msg.da73f7758733f323"));
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(error) => {
                let stderr = drain_channel_stderr(channel);
                let base = anyhow::Error::new(error)
                    .context(crate::file_ops::LocalizedFileError("msg.da73f7758733f323"));
                if stderr.is_empty() {
                    return Err(base);
                }
                return Err(base.context(stderr));
            }
        }
    }
}

fn read_line_nonblocking(
    session: &ssh2::Session,
    channel: &mut Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    let mut line = Vec::new();
    while line.len() < 8192 {
        let byte = read_byte_nonblocking(session, channel, stop, cancel)?;
        if byte == b'\n' {
            return String::from_utf8(line)
                .context(crate::file_ops::LocalizedFileError("msg.1ef71a85fa41fae3"));
        }
        line.push(byte);
    }
    bail!(crate::file_ops::LocalizedFileError("msg.284be797d6060431"))
}

fn read_status_nonblocking(
    session: &ssh2::Session,
    channel: &mut Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    match read_byte_nonblocking(session, channel, stop, cancel)? {
        0 => Ok(()),
        1 | 2 => bail!(crate::tr_format!(
            "msg.31e08fe211ae7697",
            read_line_nonblocking(session, channel, stop, cancel)?
        )),
        _ => bail!(crate::file_ops::LocalizedFileError("msg.9365d3d4961d4351")),
    }
}

struct Header {
    size: u64,
    name: String,
    #[allow(dead_code)]
    mode: u32,
    times: Option<(u64, u64)>,
}

fn read_header_nonblocking(
    session: &ssh2::Session,
    channel: &mut Channel,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<Header> {
    let mut kind = read_byte_nonblocking(session, channel, stop, cancel)?;
    let times = if kind == b'T' {
        let line = read_line_nonblocking(session, channel, stop, cancel)?;
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [mtime, micros_m, atime, micros_a] = parts.as_slice() else {
            bail!(crate::file_ops::LocalizedFileError("msg.f70c6ed3c2889470"));
        };
        for value in [micros_m, micros_a] {
            if value.parse::<u32>()? >= 1_000_000 {
                bail!(crate::file_ops::LocalizedFileError("msg.f70c6ed3c2889470"));
            }
        }
        let times = (atime.parse()?, mtime.parse()?);
        channel.write_all(&[0])?;
        kind = read_byte_nonblocking(session, channel, stop, cancel)?;
        Some(times)
    } else {
        None
    };
    match kind {
        b'C' => {}
        1 | 2 => bail!(crate::tr_format!(
            "msg.31e08fe211ae7697",
            read_line_nonblocking(session, channel, stop, cancel)?
        )),
        _ => bail!(crate::file_ops::LocalizedFileError("msg.93d13c4a36a3588c")),
    }
    let line = read_line_nonblocking(session, channel, stop, cancel)?;
    let mut parts = line.splitn(3, ' ');
    let mode = parts
        .next()
        .context(crate::file_ops::LocalizedFileError("msg.fc15d2922d725c63"))?;
    if mode.len() != 4 || !mode.bytes().all(|byte| matches!(byte, b'0'..=b'7')) {
        bail!(crate::file_ops::LocalizedFileError("msg.bd0ff18b535dd599"));
    }
    let size = parts
        .next()
        .context(crate::file_ops::LocalizedFileError("msg.4a7f8b1b89315244"))?
        .parse::<u64>()
        .context(crate::file_ops::LocalizedFileError("msg.0b614147e349e764"))?;
    let name = parts
        .next()
        .context(crate::file_ops::LocalizedFileError("msg.6a10ec2f77b6a5c1"))?
        .to_owned();
    Ok(Header {
        size,
        name,
        mode: u32::from_str_radix(mode, 8)?,
        times,
    })
}

enum SendEofStep {
    Done,
    WouldBlock,
    Failed(anyhow::Error),
}

fn send_eof_without_pumping(
    stop: &AtomicBool,
    cancel: &AtomicBool,
    deadline: std::time::Instant,
    mut pump_and_check_cancel: impl FnMut() -> Result<()>,
    mut try_send_eof: impl FnMut() -> SendEofStep,
) -> Result<()> {
    let mut eof_in_flight = false;
    let mut cancel_drain_deadline: Option<std::time::Instant> = None;
    loop {
        if !eof_in_flight {
            pump_and_check_cancel()?;
        } else if stop.load(std::sync::atomic::Ordering::Relaxed)
            || cancel.load(std::sync::atomic::Ordering::Relaxed)
        {
            let drain = *cancel_drain_deadline.get_or_insert_with(|| {
                std::time::Instant::now() + std::time::Duration::from_millis(250)
            });
            if std::time::Instant::now() >= drain {
                bail!(crate::file_ops::LocalizedFileError("msg.00cbde2e74dd1cfc"));
            }
        }
        if std::time::Instant::now() >= deadline {
            bail!(crate::file_ops::LocalizedFileError("msg.2a268a4afdcb489d"));
        }
        match try_send_eof() {
            SendEofStep::Done => break,
            SendEofStep::WouldBlock => {
                eof_in_flight = true;
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            SendEofStep::Failed(error) => return Err(error),
        }
    }
    Ok(())
}

fn finish_channel(
    mut channel: Channel,
    session: &ssh2::Session,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    struct Blocking(ssh2::Session, bool);
    impl Drop for Blocking {
        fn drop(&mut self) {
            self.0.set_blocking(self.1);
        }
    }
    let _restore = Blocking(session.clone(), session.is_blocking());
    session.set_blocking(false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let result = (|| -> Result<()> {
        send_eof_without_pumping(
            stop,
            cancel,
            deadline,
            || check_cancel(stop, cancel),
            || match channel.send_eof() {
                Ok(()) => SendEofStep::Done,
                Err(error) if error.code() == ssh2::ErrorCode::Session(-37) => {
                    SendEofStep::WouldBlock
                }
                Err(error) => SendEofStep::Failed(error.into()),
            },
        )?;
        let (code, stderr) =
            super::bounded_channel_status_with_stderr(session, &mut channel, stop, cancel)?;
        if code != 0 {
            let base = crate::tr_format!("msg.e734d50f8f9502c2", code = code);
            if stderr.is_empty() {
                bail!(base);
            }
            bail!("{base}: {stderr}");
        }
        Ok(())
    })();
    drop(channel);
    result
}

fn upload_mode(metadata: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        if metadata.permissions().readonly() {
            0o444
        } else {
            0o644
        }
    }
}




