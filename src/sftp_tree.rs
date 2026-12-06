use super::{
    check_cancel, download, empty_stat, remote_metadata, upload, verify_prefix, Event, Options,
    Request,
};
use crate::files::{local_child, remote_child};
use anyhow::{bail, Context, Result};
use ssh2::{FileStat, Sftp};
use std::{
    fs::{self, File, Metadata},
    io::ErrorKind,
    path::Path,
    sync::{atomic::AtomicBool, mpsc::Sender},
    time::UNIX_EPOCH,
};

pub(super) struct Transfer<'a> {
    pub sftp: &'a Sftp,
    pub identity: &'a str,
    pub request: &'a Request,
    pub send: &'a crate::sftp::EventSender,
    pub stop: &'a AtomicBool,
    pub options: Options,
    pub scp: Option<super::scp::Transfer<'a>>,
}

impl Transfer<'_> {
    pub(super) fn download_size(&self, remote: &str, depth: usize) -> Result<u64> {
        self.check_depth(depth)?;
        let stat = remote_metadata(self.sftp, remote)?
            .context(crate::i18n::text("msg.912196c89e3279d2"))?;
        if stat.is_file() {
            return Ok(stat.size.unwrap_or(0));
        }
        if !stat.is_dir() {
            bail!(crate::tr_format!("msg.d0d36e9768f58179", child_remote = remote));
        }
        let names = collect_remote_names(
            || Ok(self.sftp.opendir(Path::new(remote))?),
            |directory| Ok(next_remote_entry(directory)?.map(|(name, _)| name)),
            self.stop,
            &self.request.cancel,
        )?;
        let mut bytes = 0u64;
        for name in names {
            bytes = bytes.saturating_add(self.download_size(&remote_child(remote, &name)?, depth + 1)?);
        }
        Ok(bytes)
    }

    fn check_depth(&self, depth: usize) -> Result<()> {
        check_cancel(self.stop, &self.request.cancel)?;
        if depth >= 128 {
            bail!(crate::i18n::text("msg.49988e9f7b545d2b"));
        }
        Ok(())
    }

    fn show_item(&self, path: &str) -> Result<()> {
        check_cancel(self.stop, &self.request.cancel)?;
        self.send.send(Event::Item {
            id: self.request.id,
            path: path.into(),
        })?;
        Ok(())
    }

    pub(super) fn upload(&self, local: &Path, remote: &str, depth: usize) -> Result<()> {
        self.check_depth(depth)?;
        let source = fs::symlink_metadata(local)?;
        if local_link(&source) || !source.is_dir() {
            bail!(crate::tr_format!("msg.e390122b213f49e4", local.display()));
        }
        match remote_metadata(self.sftp, remote)? {
            Some(stat) if stat.is_dir() => {}
            Some(_) => bail!(crate::tr_format!("msg.ed66cec64106cd7f", remote = remote)),
            None => self.sftp.mkdir(Path::new(remote), 0o755)?,
        }
        for entry in fs::read_dir(local)? {
            check_cancel(self.stop, &self.request.cancel)?;
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f12880c419a794c7")))?;
            let child_local = entry.path();
            let stat = fs::symlink_metadata(&child_local)?;
            if local_link(&stat) {
                bail!(crate::tr_format!(
                    "msg.9ecb8226ce97ee2d",
                    child_local.display()
                ));
            }
            let child_remote = remote_child(remote, &name)?;
            let result = if stat.is_dir() {
                self.upload(&child_local, &child_remote, depth + 1)
            } else if stat.is_file() {
                self.upload_file(&child_local, &child_remote)
            } else {
                bail!(crate::tr_format!(
                    "msg.aae0f4fdb0db9178",
                    child_local.display()
                ));
            };
            result.with_context(|| {
                crate::tr_format!("msg.c98585394fc866ac", child_local.display())
            })?;
        }
        check_cancel(self.stop, &self.request.cancel)?;
        if self.options.preserve_time {
            let seconds = |time: std::io::Result<std::time::SystemTime>| {
                time.ok()?
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|duration| duration.as_secs())
            };
            if let (Some(atime), Some(mtime)) =
                (seconds(source.accessed()), seconds(source.modified()))
            {
                let mut attributes = empty_stat();
                attributes.atime = Some(atime);
                attributes.mtime = Some(mtime);
                self.sftp.setstat(Path::new(remote), attributes)?;
            }
        }
        Ok(())
    }

    pub(super) fn download(&self, remote: &str, local: &Path, depth: usize) -> Result<()> {
        self.check_depth(depth)?;
        let source = remote_metadata(self.sftp, remote)?
            .context(crate::i18n::text("msg.eaaa5f34069be26f"))?;
        if !source.is_dir() {
            bail!(crate::tr_format!("msg.efe66fa2628329a7", remote = remote));
        }
        match fs::symlink_metadata(local) {
            Ok(metadata) if metadata.is_dir() && !local_link(&metadata) => {}
            Ok(_) => bail!(crate::tr_format!("msg.25d3980109364fed", local.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => fs::create_dir(local)?,
            Err(error) => return Err(error.into()),
        }
        let names = collect_remote_names(
            || Ok(self.sftp.opendir(Path::new(remote))?),
            |directory| Ok(next_remote_entry(directory)?.map(|(name, _)| name)),
            self.stop,
            &self.request.cancel,
        )?;
        for name in names {
            check_cancel(self.stop, &self.request.cancel)?;
            let child_remote = remote_child(remote, &name)?;
            let stat = remote_metadata(self.sftp, &child_remote)?
                .context(crate::i18n::text("msg.912196c89e3279d2"))?;
            if !stat.is_dir() && !stat.is_file() {
                bail!(crate::tr_format!(
                    "msg.d0d36e9768f58179",
                    child_remote = child_remote
                ));
            }
            let child_local = local_child(local, &name)?;
            let result = if stat.is_dir() {
                self.download(&child_remote, &child_local, depth + 1)
            } else {
                self.download_file(&child_remote, &child_local)
            };
            result.with_context(|| {
                crate::tr_format!("msg.ff71257267b21656", child_remote = child_remote)
            })?;
        }
        check_cancel(self.stop, &self.request.cancel)?;
        if self.options.preserve_time {
            if let (Some(atime), Some(mtime)) = (source.atime, source.mtime) {
                let timestamp = |seconds| {
                    filetime::FileTime::from_unix_time(
                        i64::try_from(seconds).unwrap_or(i64::MAX),
                        0,
                    )
                };
                filetime::set_file_times(local, timestamp(atime), timestamp(mtime))?;
            }
        }
        Ok(())
    }

    fn upload_file(&self, local: &Path, remote: &str) -> Result<()> {
        self.show_item(remote)?;
        if self.options.resume && !self.options.overwrite {
            if let Some(stat) = remote_metadata(self.sftp, remote)? {
                if !stat.is_file() {
                    bail!(crate::i18n::text("msg.dc2b104550f0ff2a"));
                }
                return self.verify_existing(local, remote);
            }
        }
        if let Some(scp) = &self.scp {
            scp.upload(local, remote)
        } else {
            upload(
                self.sftp,
                self.identity,
                self.request,
                local,
                remote,
                self.options,
                self.send,
                self.stop,
            )
        }
    }

    fn download_file(&self, remote: &str, local: &Path) -> Result<()> {
        self.show_item(remote)?;
        if self.options.resume && !self.options.overwrite {
            match fs::symlink_metadata(local) {
                Ok(stat) if stat.is_file() && !local_link(&stat) => {
                    return self.verify_existing(local, remote)
                }
                Ok(_) => bail!(crate::i18n::text("msg.dc2b104550f0ff2a")),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(scp) = &self.scp {
            scp.download(remote, local)
        } else {
            download(
                self.sftp,
                self.identity,
                self.request,
                remote,
                local,
                self.options,
                self.send,
                self.stop,
            )
        }
    }

    fn verify_existing(&self, local: &Path, remote: &str) -> Result<()> {
        let mut local_file = File::open(local)?;
        let mut remote_file = self.sftp.open(Path::new(remote))?;
        let local_before = super::stage::local_stamp(&local_file.metadata()?);
        let remote_before = super::remote_stamp(&remote_file.stat()?)?;
        if local_before.size != remote_before.size {
            bail!(crate::i18n::text("msg.b2a32ebd634483a4"));
        }
        verify_prefix(
            &mut local_file,
            &mut remote_file,
            local_before.size,
            local_before.size,
            self.request,
            self.send,
            self.stop,
        )
        .context(crate::i18n::text("msg.187f580eef76c111"))?;
        if super::stage::local_stamp(&local_file.metadata()?) != local_before
            || super::remote_stamp(&remote_file.stat()?)? != remote_before
        {
            bail!(crate::i18n::text("msg.e153f43d45f60847"));
        }
        Ok(())
    }
}

fn collect_remote_names<H>(
    open: impl FnOnce() -> Result<H>,
    mut next: impl FnMut(&mut H) -> Result<Option<String>>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<Vec<String>> {
    let mut directory = open()?;
    let mut names = Vec::new();
    while let Some(name) = next(&mut directory)? {
        check_cancel(stop, cancel)?;
        names.push(name);
    }
    drop(directory);
    Ok(names)
}

pub(super) fn next_remote_entry(directory: &mut ssh2::File) -> Result<Option<(String, FileStat)>> {
    loop {
        match directory.readdir() {
            Ok((name, stat)) => {
                let name = name
                    .into_os_string()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.68f1758e329f39af")))?;
                if !matches!(name.as_str(), "." | "..") {
                    return Ok(Some((name, stat)));
                }
            }
            Err(error) if error.message() == "no more files" => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
}

pub(super) fn remove(
    sftp: &Sftp,
    path: &str,
    request: &Request,
    send: &crate::sftp::EventSender,
    stop: &AtomicBool,
) -> Result<()> {
    let safe_path = path.strip_prefix('/').is_some_and(|tail| {
        tail.split('/').all(|component| {
            !component.is_empty()
                && !matches!(component, "." | "..")
                && !component.contains(['\\', '\0'])
        })
    });
    if !safe_path {
        bail!(crate::i18n::text("msg.0300aea946de210f"));
    }
    check_cancel(stop, &request.cancel)?;
    if !remote_metadata(sftp, path)?.is_some_and(|stat| stat.is_dir()) {
        bail!(crate::i18n::text("msg.84141738b722c9d2"));
    }
    send.send(Event::Phase {
        id: request.id,
        label: super::Phase::DeleteTree,
    })?;
    remove_directory(sftp, path, request, send, stop, 0)
}

fn remove_directory(
    sftp: &Sftp,
    path: &str,
    request: &Request,
    send: &crate::sftp::EventSender,
    stop: &AtomicBool,
    depth: usize,
) -> Result<()> {
    check_cancel(stop, &request.cancel)?;
    if depth >= 128 {
        bail!(crate::tr_format!("msg.3ee619337a22b8af", path = path));
    }
    let resolved = super::remote_string(sftp.realpath(Path::new(path))?)?;
    if resolved != path {
        bail!(crate::tr_format!("msg.ddcc48c6e2206683", path = path));
    }
    let mut directory = sftp.opendir(Path::new(path))?;
    let mut children = Vec::new();
    while let Some((name, _)) = next_remote_entry(&mut directory)? {
        check_cancel(stop, &request.cancel)?;
        children.push(remote_child(path, &name)?);
    }
    drop(directory);

    for child in children {
        check_cancel(stop, &request.cancel)?;
        let Some(stat) = remote_metadata(sftp, &child)? else {
            continue;
        };
        if stat.is_dir() {
            remove_directory(sftp, &child, request, send, stop, depth + 1)?;
        } else {
            send.send(Event::Item {
                id: request.id,
                path: child.clone(),
            })?;
            sftp.unlink(Path::new(&child))
                .with_context(|| crate::tr_format!("msg.7c9c86035417b7e5", child = child))?;
        }
    }
    check_cancel(stop, &request.cancel)?;
    send.send(Event::Item {
        id: request.id,
        path: path.into(),
    })?;
    sftp.rmdir(Path::new(path))
        .with_context(|| crate::tr_format!("msg.362bde572084b7f6", path = path))?;
    Ok(())
}

pub(super) use crate::transfer_stage::staging_name;

pub(crate) fn local_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}




