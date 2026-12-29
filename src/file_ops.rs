use anyhow::{bail, Context, Result};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Debug)]
pub(crate) struct LocalizedFileError(pub &'static str);
impl std::fmt::Display for LocalizedFileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for LocalizedFileError {}

pub fn reduced_paths(paths: &[String], remote: bool) -> Vec<String> {
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();
    paths
        .iter()
        .filter(|path| {
            !paths.iter().any(|parent| {
                parent != *path
                    && if remote {
                        path.strip_prefix(parent.trim_end_matches('/'))
                            .is_some_and(|tail| tail.starts_with('/'))
                    } else {
                        Path::new(path).starts_with(Path::new(parent))
                    }
            })
        })
        .cloned()
        .collect()
}
pub fn archive_name(name: &str) -> Result<String> {
    let name = name.trim();
    crate::files::remote_child("/", name)?;
    Ok(if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        name.to_owned()
    } else {
        format!("{name}.tar.gz")
    })
}
#[cfg_attr(not(test), allow(dead_code))]
pub fn copy_local(source: &Path, destination: &Path, overwrite: bool) -> Result<()> {
    copy_local_cancellable(
        source,
        destination,
        overwrite,
        true,
        &AtomicBool::new(false),
    )
}
pub(crate) fn write_backup(
    destination: &Path,
    copy: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let parent = destination
        .parent()
        .context(LocalizedFileError("msg.19d11a1a74494250"))?;
    let home = parent.parent().context(LocalizedFileError("msg.19d11a1a74494250"))?
        .canonicalize()?;
    let parent = home.join("backups");
    let name = destination.file_name().context(LocalizedFileError("msg.19d11a1a74494250"))?;
    let destination = parent.join(name);
    let home = &home;
    let _home_guard = guard_destination(home)?;
    match fs::create_dir(&parent) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let _backup_guard = guard_destination(&parent)?;
    let staging = tempfile::Builder::new().prefix(".qz-backup-").tempdir_in(&parent)?;
    let staged = staging.path().join("data");
    copy(&staged)?;
    publish_backup(&staged, &destination)
}

pub(crate) fn is_metadata_unsupported_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        if code == libc::EOPNOTSUPP
            || code == libc::ENOTSUP
            || code == libc::ENOSYS
            || code == libc::EINVAL
            || code == libc::EPERM
            || code == libc::EACCES
        {
            return true;
        }
    }
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(1 | 5 | 50 | 87)) {
        return true;
    }
    false
}

pub(crate) fn apply_handle_times_best_effort(
    file: &fs::File,
    atime: Option<filetime::FileTime>,
    mtime: Option<filetime::FileTime>,
) -> io::Result<bool> {
    match filetime::set_file_handle_times(file, atime, mtime) {
        Ok(()) => Ok(true),
        Err(error) if is_metadata_unsupported_error(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn apply_path_times_best_effort(
    path: &Path,
    atime: Option<filetime::FileTime>,
    mtime: Option<filetime::FileTime>,
) -> io::Result<()> {
    let result = match (atime, mtime) {
        (Some(atime), Some(mtime)) => filetime::set_file_times(path, atime, mtime),
        (None, Some(mtime)) => filetime::set_file_mtime(path, mtime),
        (Some(atime), None) => filetime::set_file_atime(path, atime),
        (None, None) => return Ok(()),
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if is_metadata_unsupported_error(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
pub(crate) fn apply_handle_permissions_best_effort(file: &fs::File, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match file.set_permissions(fs::Permissions::from_mode(mode)) {
        Ok(()) => Ok(()),
        Err(error) if is_metadata_unsupported_error(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(any(target_os = "linux", test))]
fn is_rename_noreplace_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        if code == libc::EINVAL
            || code == libc::ENOSYS
            || code == libc::EOPNOTSUPP
            || code == libc::ENOTSUP
        {
            return true;
        }
    }
    matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
    )
}

#[cfg(any(unix, test))]
fn is_hard_link_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        if code == libc::EOPNOTSUPP
            || code == libc::ENOTSUP
            || code == libc::ENOSYS
            || code == libc::EXDEV
            || code == libc::EPERM
            || code == libc::EINVAL
        {
            return true;
        }
    }
    matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
    )
}

#[cfg(any(unix, test))]
fn publish_noclobber_fallback(staged: &Path, destination: &Path) -> io::Result<()> {
    match fs::symlink_metadata(destination) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination exists",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if staged.is_dir() {
        return fs::rename(staged, destination);
    }
    match fs::hard_link(staged, destination) {
        Ok(()) => {
            let _ = fs::remove_file(staged);
            return Ok(());
        }
        Err(error) if !is_hard_link_unsupported(&error) => return Err(error),
        Err(_) => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let marker = options.open(destination)?;
    drop(marker);
    if let Err(error) = fs::rename(staged, destination) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn publish_noclobber_with_renameat2<F>(
    staged: &Path,
    destination: &Path,
    rename_noreplace: F,
) -> io::Result<()>
where
    F: FnOnce(&Path, &Path) -> io::Result<()>,
{
    match rename_noreplace(staged, destination) {
        Ok(()) => Ok(()),
        Err(error) if is_rename_noreplace_unsupported(&error) => {
            publish_noclobber_fallback(staged, destination)
        }
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn publish_backup(staged: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |path: &Path| path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let src = wide(staged);
    let dst = wide(destination);
    // SAFETY: `src` and `dst` are valid NUL-terminated UTF-16 paths alive for `MoveFileW`.
    if unsafe { MoveFileW(src.as_ptr(), dst.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn publish_backup(staged: &Path, destination: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    publish_noclobber_with_renameat2(staged, destination, |src, dst| {
        let src = CString::new(src.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior nul"))?;
        let dst = CString::new(dst.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior nul"))?;
        // SAFETY: `src` and `dst` are valid NUL-terminated paths alive for `renameat2`.
        if unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                src.as_ptr(),
                libc::AT_FDCWD,
                dst.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
fn publish_backup(staged: &Path, destination: &Path) -> Result<()> {
    publish_noclobber_fallback(staged, destination)?;
    Ok(())
}

#[cfg(not(any(windows, unix)))]
fn publish_backup(staged: &Path, destination: &Path) -> Result<()> {
    if staged.is_dir() {
        fs::create_dir(destination)?;
        copy_local(staged, destination, false)
    } else {
        fs::hard_link(staged, destination)?;
        Ok(())
    }
}

fn publish_temp_file(
    temporary: tempfile::NamedTempFile,
    destination: &Path,
    overwrite: bool,
) -> Result<()> {
    let temp_path = temporary.into_temp_path();
    if overwrite {
        temp_path
            .persist(destination)
            .map_err(|error| error.error)?;
        return Ok(());
    }
    #[cfg(unix)]
    {
        let mut temp_path = temp_path;
        publish_backup(temp_path.as_ref(), destination)?;
        temp_path.disable_cleanup(true);
        Ok(())
    }
    #[cfg(not(unix))]
    {
        temp_path
            .persist_noclobber(destination)
            .map_err(|error| error.error)?;
        Ok(())
    }
}

pub fn copy_local_cancellable(
    source: &Path,
    destination: &Path,
    overwrite: bool,
    preserve_time: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    copy_local_with_progress(source, destination, overwrite, preserve_time, cancel, None)
}

#[derive(Default)]
pub(crate) struct CopyProgress {
    done: AtomicU64,
    total: AtomicU64,
    file_done: AtomicU64,
    file_total: AtomicU64,
}

impl CopyProgress {
    pub(crate) fn amounts(&self) -> (u64, u64) {
        (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
    }
    pub(crate) fn file_amounts(&self) -> (u64, u64) {
        (
            self.file_done.load(Ordering::Relaxed),
            self.file_total.load(Ordering::Relaxed),
        )
    }
}

pub(crate) fn local_copy_size(path: &Path, cancelled: &impl Fn() -> bool, depth: usize) -> Result<u64> {
    if cancelled() {
        bail!(LocalizedFileError("msg.3ec9783cba7c1d4b"));
    }
    if depth >= 128 {
        bail!(LocalizedFileError("msg.20a70e3706fd52aa"));
    }
    let metadata = fs::symlink_metadata(path)?;
    if crate::sftp::local_link_path(path, &metadata) {
        bail!(crate::tr_format!("msg.a464d23b49e3d1ab", path.display()));
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if !metadata.is_dir() {
        bail!(LocalizedFileError("msg.d9a68856153e815b"));
    }
    let mut total = 0u64;
    for entry in fs::read_dir(path)? {
        total = total.saturating_add(local_copy_size(&entry?.path(), cancelled, depth + 1)?);
    }
    Ok(total)
}

pub(crate) fn copy_local_with_progress(
    source: &Path,
    destination: &Path,
    overwrite: bool,
    preserve_time: bool,
    cancel: &AtomicBool,
    progress: Option<&CopyProgress>,
) -> Result<()> {
    if source == destination {
        bail!(LocalizedFileError("msg.50675c6dc6af8d45"));
    }
    if crate::sftp::local_link_path(source, &fs::symlink_metadata(source)?) {
        bail!(LocalizedFileError("msg.af6f902e0515b407"));
    }
    let source = source.canonicalize()?;
    if destination.exists() && destination.canonicalize()? == source {
        bail!(LocalizedFileError("msg.50675c6dc6af8d45"));
    }
    let raw_parent = match destination.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        Some(_) => Path::new("."),
        None => bail!(LocalizedFileError("msg.19d11a1a74494250")),
    };
    let parent = raw_parent.canonicalize()?;
    if parent.starts_with(&source) {
        bail!(LocalizedFileError("msg.a4158a9a7f9da8fc"));
    }
    let _guards = guard_destination(raw_parent)?;
    if let Some(progress) = progress {
        let total = local_copy_size(&source, &|| cancel.load(Ordering::Relaxed), 0)?;
        progress.total.store(total, Ordering::Relaxed);
    }
    copy_inner(&source, destination, overwrite, preserve_time, cancel, progress, 0)
}
fn copy_inner(
    source: &Path,
    destination: &Path,
    overwrite: bool,
    preserve_time: bool,
    cancel: &AtomicBool,
    progress: Option<&CopyProgress>,
    depth: usize,
) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!(LocalizedFileError("msg.3ec9783cba7c1d4b"));
    }
    reject_link(destination)?;
    if depth >= 128 {
        bail!(LocalizedFileError("msg.20a70e3706fd52aa"));
    }
    let metadata = fs::symlink_metadata(source)?;
    if crate::sftp::local_link_path(source, &metadata) {
        bail!(crate::tr_format!("msg.a464d23b49e3d1ab", source.display()));
    }
    if metadata.is_dir() {
        if destination.exists() {
            if !destination.is_dir() {
                bail!(LocalizedFileError("msg.b4be0c8928aa4f2f"));
            }
        } else {
            fs::create_dir(destination)?;
        }
        let _guard = guard_destination(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!(LocalizedFileError("msg.d729ae2a568cc47b")))?;
            copy_inner(
                &entry.path(),
                &crate::files::local_child(destination, &name)?,
                overwrite,
                preserve_time,
                cancel,
                progress,
                depth + 1,
            )?;
        }
    } else if metadata.is_file() {
        let parent = destination
            .parent()
            .context(LocalizedFileError("msg.19d11a1a74494250"))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        let mut input = fs::File::open(source)?;
        if let Some(progress) = progress {
            progress.file_done.store(0, Ordering::Relaxed);
            progress.file_total.store(metadata.len(), Ordering::Relaxed);
        }
        let mut buffer = [0u8; 65536];
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!(LocalizedFileError("msg.3ec9783cba7c1d4b"));
            }
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            temporary.write_all(&buffer[..n])?;
            if let Some(progress) = progress {
                progress.done.fetch_add(n as u64, Ordering::Relaxed);
                progress.file_done.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
        let mut deferred_times = None;
        if preserve_time {
            let atime = filetime::FileTime::from_last_access_time(&metadata);
            let mtime = filetime::FileTime::from_last_modification_time(&metadata);
            if !apply_handle_times_best_effort(temporary.as_file(), Some(atime), Some(mtime))? {
                deferred_times = Some((atime, mtime));
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = metadata.permissions().mode() & 0o777;
            apply_handle_permissions_best_effort(temporary.as_file(), mode)?;
        }
        temporary.as_file().sync_all()?;
        if cancel.load(Ordering::Relaxed) {
            bail!(LocalizedFileError("msg.3ec9783cba7c1d4b"));
        }
        reject_link(destination)?;
        publish_temp_file(temporary, destination, overwrite)?;
        if let Some((atime, mtime)) = deferred_times {
            apply_path_times_best_effort(destination, Some(atime), Some(mtime))?;
        }
    } else {
        bail!(LocalizedFileError("msg.d9a68856153e815b"));
    }
    if metadata.is_dir() && preserve_time {
        apply_path_times_best_effort(
            destination,
            Some(filetime::FileTime::from_last_access_time(&metadata)),
            Some(filetime::FileTime::from_last_modification_time(&metadata)),
        )?;
    }
    Ok(())
}
fn reject_link(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if crate::sftp::local_link_path(path, &meta) => {
            bail!(crate::tr_format!("msg.02c99a8b76f9b39b", path.display()))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn is_unc_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _))
        )
    }
    #[cfg(not(windows))]
    {
        let text = path.to_string_lossy();
        (text.starts_with(r"\\") && !text.starts_with(r"\\?\")) || text.starts_with(r"\\?\UNC\")
    }
}
fn should_skip_abe_ancestor(target: &Path, is_intermediate: bool, error: &io::Error) -> bool {
    is_intermediate && is_unc_path(target) && error.kind() == io::ErrorKind::PermissionDenied
}
pub(crate) fn guard_destination(path: &Path) -> Result<Vec<fs::File>> {
    let target = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut guards = Vec::new();
    let ancestors: Vec<_> = target
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .collect();
    let count = ancestors.len();
    for (index, ancestor) in ancestors.into_iter().rev().enumerate() {
        let is_intermediate = index + 1 < count;
        if let Err(err) = reject_link(ancestor) {
            if err
                .downcast_ref::<io::Error>()
                .is_some_and(|io_err| should_skip_abe_ancestor(&target, is_intermediate, io_err))
            {
                continue;
            }
            return Err(err);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_LIST_DIRECTORY: u32 = 0x0001;
            const FILE_READ_ATTRIBUTES: u32 = 0x0080;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            let handle = match fs::OpenOptions::new()
                .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
                .share_mode(3)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(ancestor)
            {
                Ok(handle) => handle,
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    match fs::OpenOptions::new()
                        .access_mode(FILE_READ_ATTRIBUTES)
                        .share_mode(3)
                        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                        .open(ancestor)
                    {
                        Ok(handle) => handle,
                        Err(err) if should_skip_abe_ancestor(&target, is_intermediate, &err) => {
                            continue;
                        }
                        Err(err) => return Err(err.into()),
                    }
                }
                Err(err) => return Err(err.into()),
            };
            if crate::sftp::local_link_handle(&handle, &handle.metadata()?) {
                bail!(LocalizedFileError("msg.8d4377bd56c697fd"));
            }
            guards.push(handle);
        }
    }
    Ok(guards)
}
pub fn remove_local(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.parent().is_none() {
        bail!(LocalizedFileError("msg.64f23bb721a1b2b4"));
    }
    let metadata = fs::symlink_metadata(path)?;
    if crate::sftp::local_link_path(path, &metadata) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.is_dir() || (metadata.file_attributes() & 0x10) != 0 {
                fs::remove_dir(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        #[cfg(not(windows))]
        {
            fs::remove_file(path)?;
        }
    } else if metadata.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}
pub fn compress_local(paths: &[String], destination: &Path) -> Result<()> {
    let paths = reduced_paths(paths, false);
    let parent = destination
        .parent()
        .context(LocalizedFileError("msg.1b51dacd1778e7bb"))?;
    let temporary = tempfile::NamedTempFile::new_in(parent)?;
    let mut base = Path::new(
        paths
            .first()
            .context(LocalizedFileError("msg.0783f5c587a12b5b"))?,
    )
    .parent()
    .context(LocalizedFileError("msg.a9cd1c1c8870bd6f"))?
    .to_path_buf();
    while paths.iter().any(|path| !Path::new(path).starts_with(&base)) {
        base = base
            .parent()
            .context(LocalizedFileError("msg.55e23cf602f3b2c5"))?
            .to_path_buf();
    }
    let mut command = Command::new(tar_program());
    command
        .arg("-czf")
        .arg(temporary.path())
        .arg("-C")
        .arg(&base)
        .arg("--");
    for path in &paths {
        command.arg(Path::new(path).strip_prefix(&base)?);
    }
    let output = command.output()?;
    if !output.status.success() {
        bail!(crate::tr_format!(
            "msg.bbe5e2ea50ed3dfe",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    publish_temp_file(temporary, destination, false)?;
    Ok(())
}
fn tar_program() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let system_tar = PathBuf::from(root).join("System32").join("tar.exe");
            if system_tar.is_file() {
                return system_tar;
            }
        }
        PathBuf::from("tar.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("tar")
    }
}

fn validate_archive_entry_path(entry: &str) -> Result<PathBuf> {
    let entry = entry.trim_end_matches('\r');
    if entry.is_empty()
        || entry.starts_with('/')
        || entry.starts_with('\\')
        || entry.contains('\\')
        || entry.chars().any(char::is_control)
    {
        bail!(LocalizedFileError("msg.2138aa322edc18d3"));
    }
    let bytes = entry.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        bail!(LocalizedFileError("msg.2138aa322edc18d3"));
    }
    let mut relative = PathBuf::new();
    for segment in entry.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        relative.push(segment);
    }
    Ok(relative)
}

fn validate_tar_archive(tar: &Path, archive: &Path) -> Result<()> {
    let names_output = Command::new(tar).arg("-tf").arg(archive).output()?;
    if !names_output.status.success() {
        bail!(crate::tr_format!(
            "msg.bbe5e2ea50ed3dfe",
            String::from_utf8_lossy(&names_output.stderr)
        ));
    }
    let names_text = std::str::from_utf8(&names_output.stdout)
        .context(LocalizedFileError("msg.2138aa322edc18d3"))?;
    for raw_line in names_text.lines() {
        let trimmed = raw_line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        validate_archive_entry_path(trimmed)?;
    }

    let modes_output = Command::new(tar).arg("-tvf").arg(archive).output()?;
    if !modes_output.status.success() {
        bail!(crate::tr_format!(
            "msg.bbe5e2ea50ed3dfe",
            String::from_utf8_lossy(&modes_output.stderr)
        ));
    }
    for raw_line in modes_output.stdout.split(|&b| b == b'\n') {
        let bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if bytes.len() >= 10
            && matches!(bytes[0], b'l' | b'h' | b'c' | b'b' | b'p')
            && bytes[1..10]
                .iter()
                .all(|b| matches!(b, b'r' | b'w' | b'x' | b'-' | b's' | b'S' | b't' | b'T'))
        {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
    }
    Ok(())
}

fn extract_zip_archive(archive: &Path, destination: &Path) -> Result<()> {
    use std::io::{Seek, SeekFrom};

    let mut file = fs::File::open(archive)?;
    let file_len = file.metadata()?.len();
    if file_len < 22 {
        bail!(LocalizedFileError("msg.2138aa322edc18d3"));
    }
    let tail_len = file_len.min(65_557) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;

    let eocd_pos = (0..=tail_len.saturating_sub(22))
        .rev()
        .find(|&i| tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .context(LocalizedFileError("msg.2138aa322edc18d3"))?;
    let eocd = &tail[eocd_pos..];
    let mut entry_count = u16::from_le_bytes([eocd[10], eocd[11]]) as u64;
    let mut cd_size = u32::from_le_bytes([eocd[12], eocd[13], eocd[14], eocd[15]]) as u64;
    let mut cd_offset = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]) as u64;

    let eocd_abs_pos = tail_start.saturating_add(eocd_pos as u64);
    let needs_zip64 =
        entry_count == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF;
    if eocd_abs_pos >= 20 {
        let mut locator = [0u8; 20];
        file.seek(SeekFrom::Start(eocd_abs_pos - 20))?;
        file.read_exact(&mut locator)?;
        if locator[0..4] == [0x50, 0x4b, 0x06, 0x07] {
            let eocd64_offset = u64::from_le_bytes([
                locator[8],
                locator[9],
                locator[10],
                locator[11],
                locator[12],
                locator[13],
                locator[14],
                locator[15],
            ]);
            if eocd64_offset.saturating_add(56) > file_len {
                bail!(LocalizedFileError("msg.2138aa322edc18d3"));
            }
            file.seek(SeekFrom::Start(eocd64_offset))?;
            let mut eocd64 = [0u8; 56];
            file.read_exact(&mut eocd64)?;
            if eocd64[0..4] != [0x50, 0x4b, 0x06, 0x06] {
                bail!(LocalizedFileError("msg.2138aa322edc18d3"));
            }
            let count64 = u64::from_le_bytes([
                eocd64[32], eocd64[33], eocd64[34], eocd64[35], eocd64[36], eocd64[37],
                eocd64[38], eocd64[39],
            ]);
            let size64 = u64::from_le_bytes([
                eocd64[40], eocd64[41], eocd64[42], eocd64[43], eocd64[44], eocd64[45],
                eocd64[46], eocd64[47],
            ]);
            let offset64 = u64::from_le_bytes([
                eocd64[48], eocd64[49], eocd64[50], eocd64[51], eocd64[52], eocd64[53],
                eocd64[54], eocd64[55],
            ]);
            if entry_count == 0xFFFF {
                entry_count = count64;
            }
            if cd_size == 0xFFFF_FFFF {
                cd_size = size64;
            }
            if cd_offset == 0xFFFF_FFFF {
                cd_offset = offset64;
            }
        } else if needs_zip64 {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
    } else if needs_zip64 {
        bail!(LocalizedFileError("msg.2138aa322edc18d3"));
    }

    const MAX_ZIP_CD_BYTES: u64 = 256 * 1024 * 1024;
    if cd_size > MAX_ZIP_CD_BYTES || cd_offset.saturating_add(cd_size) > file_len {
        bail!(LocalizedFileError("msg.2138aa322edc18d3"));
    }
    let cd_size_usize = usize::try_from(cd_size)
        .map_err(|_| anyhow::anyhow!(LocalizedFileError("msg.2138aa322edc18d3")))?;
    let entry_count_usize = usize::try_from(entry_count)
        .map_err(|_| anyhow::anyhow!(LocalizedFileError("msg.2138aa322edc18d3")))?;

    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size_usize];
    file.read_exact(&mut cd)?;

    const MAX_ZIP_TOTAL_UNCOMPRESSED: u64 = 16 * 1024 * 1024 * 1024;
    let mut total_uncompressed = 0u64;
    let mut cursor = 0usize;
    for _ in 0..entry_count_usize {
        if cursor + 46 > cd.len() || cd[cursor..cursor + 4] != [0x50, 0x4b, 0x01, 0x02] {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        let version_made_by = u16::from_le_bytes([cd[cursor + 4], cd[cursor + 5]]);
        let flags = u16::from_le_bytes([cd[cursor + 8], cd[cursor + 9]]);
        let method = u16::from_le_bytes([cd[cursor + 10], cd[cursor + 11]]);
        let expected_crc32 = u32::from_le_bytes([
            cd[cursor + 16],
            cd[cursor + 17],
            cd[cursor + 18],
            cd[cursor + 19],
        ]);
        let mut compressed_size = u32::from_le_bytes([
            cd[cursor + 20],
            cd[cursor + 21],
            cd[cursor + 22],
            cd[cursor + 23],
        ]) as u64;
        let mut uncompressed_size = u32::from_le_bytes([
            cd[cursor + 24],
            cd[cursor + 25],
            cd[cursor + 26],
            cd[cursor + 27],
        ]) as u64;
        let name_len = u16::from_le_bytes([cd[cursor + 28], cd[cursor + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[cursor + 30], cd[cursor + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[cursor + 32], cd[cursor + 33]]) as usize;
        let external_attr = u32::from_le_bytes([
            cd[cursor + 38],
            cd[cursor + 39],
            cd[cursor + 40],
            cd[cursor + 41],
        ]);
        let mut local_offset = u32::from_le_bytes([
            cd[cursor + 42],
            cd[cursor + 43],
            cd[cursor + 44],
            cd[cursor + 45],
        ]) as u64;

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let extra_end = name_end + extra_len;
        let next_cursor = extra_end + comment_len;
        if next_cursor > cd.len() {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        let extra = &cd[name_end..extra_end];
        if uncompressed_size == 0xFFFF_FFFF
            || compressed_size == 0xFFFF_FFFF
            || local_offset == 0xFFFF_FFFF
        {
            let mut parsed = false;
            let mut ex = 0usize;
            while ex + 4 <= extra.len() {
                let id = u16::from_le_bytes([extra[ex], extra[ex + 1]]);
                let sz = u16::from_le_bytes([extra[ex + 2], extra[ex + 3]]) as usize;
                let data_start = ex + 4;
                let data_end = data_start.saturating_add(sz);
                if data_end > extra.len() {
                    bail!(LocalizedFileError("msg.2138aa322edc18d3"));
                }
                if id == 0x0001 {
                    let field = &extra[data_start..data_end];
                    let mut pos = 0usize;
                    if uncompressed_size == 0xFFFF_FFFF {
                        if pos + 8 > field.len() {
                            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
                        }
                        uncompressed_size = u64::from_le_bytes([
                            field[pos],
                            field[pos + 1],
                            field[pos + 2],
                            field[pos + 3],
                            field[pos + 4],
                            field[pos + 5],
                            field[pos + 6],
                            field[pos + 7],
                        ]);
                        pos += 8;
                    }
                    if compressed_size == 0xFFFF_FFFF {
                        if pos + 8 > field.len() {
                            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
                        }
                        compressed_size = u64::from_le_bytes([
                            field[pos],
                            field[pos + 1],
                            field[pos + 2],
                            field[pos + 3],
                            field[pos + 4],
                            field[pos + 5],
                            field[pos + 6],
                            field[pos + 7],
                        ]);
                        pos += 8;
                    }
                    if local_offset == 0xFFFF_FFFF {
                        if pos + 8 > field.len() {
                            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
                        }
                        local_offset = u64::from_le_bytes([
                            field[pos],
                            field[pos + 1],
                            field[pos + 2],
                            field[pos + 3],
                            field[pos + 4],
                            field[pos + 5],
                            field[pos + 6],
                            field[pos + 7],
                        ]);
                    }
                    parsed = true;
                    break;
                }
                ex = data_end;
            }
            if !parsed {
                bail!(LocalizedFileError("msg.2138aa322edc18d3"));
            }
        }
        cursor = next_cursor;

        if flags & 1 != 0 {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        let unix_mode = if (version_made_by >> 8) == 3 {
            Some(external_attr >> 16)
        } else {
            None
        };
        if let Some(mode) = unix_mode {
            let file_type = mode & 0o170000;
            if file_type == 0o120000
                || file_type == 0o020000
                || file_type == 0o060000
                || file_type == 0o010000
                || file_type == 0o140000
            {
                bail!(LocalizedFileError("msg.2138aa322edc18d3"));
            }
        }

        let raw_name = std::str::from_utf8(&cd[name_start..name_end])
            .context(LocalizedFileError("msg.2138aa322edc18d3"))?;
        let is_dir = raw_name.ends_with('/');
        let rel = validate_archive_entry_path(raw_name)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out_path = destination.join(&rel);
        reject_link(&out_path)?;

        if is_dir {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        if local_offset.saturating_add(30) > file_len {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        file.seek(SeekFrom::Start(local_offset))?;
        let mut local_header = [0u8; 30];
        file.read_exact(&mut local_header)?;
        if local_header[0..4] != [0x50, 0x4b, 0x03, 0x04] {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        let local_name_len = u16::from_le_bytes([local_header[26], local_header[27]]) as u64;
        let local_extra_len = u16::from_le_bytes([local_header[28], local_header[29]]) as u64;
        let data_offset = local_offset
            .saturating_add(30)
            .saturating_add(local_name_len)
            .saturating_add(local_extra_len);
        if data_offset.saturating_add(compressed_size) > file_len {
            bail!(LocalizedFileError("msg.2138aa322edc18d3"));
        }
        file.seek(SeekFrom::Start(data_offset))?;

        total_uncompressed = total_uncompressed
            .checked_add(uncompressed_size)
            .filter(|&sum| sum <= MAX_ZIP_TOTAL_UNCOMPRESSED)
            .context(LocalizedFileError("msg.2138aa322edc18d3"))?;

        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out_path)?;
        let copy_and_verify = |reader: &mut dyn Read, output: &mut fs::File| -> Result<()> {
            let mut crc = flate2::Crc::new();
            let mut written = 0u64;
            let mut buf = [0u8; 65536];
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                written = written.saturating_add(n as u64);
                if written > uncompressed_size {
                    bail!(LocalizedFileError("msg.2138aa322edc18d3"));
                }
                crc.update(&buf[..n]);
                output.write_all(&buf[..n])?;
            }
            if written != uncompressed_size || crc.sum() != expected_crc32 {
                bail!(LocalizedFileError("msg.2138aa322edc18d3"));
            }
            Ok(())
        };
        let extract_res = match method {
            0 => {
                if compressed_size != uncompressed_size {
                    Err(anyhow::anyhow!(LocalizedFileError("msg.2138aa322edc18d3")))
                } else {
                    let mut reader = (&mut file).take(uncompressed_size);
                    copy_and_verify(&mut reader, &mut output)
                }
            }
            8 => {
                let limited = (&mut file).take(compressed_size);
                let mut decoder =
                    flate2::read::DeflateDecoder::new(limited).take(uncompressed_size.saturating_add(1));
                copy_and_verify(&mut decoder, &mut output)
            }
            _ => Err(anyhow::anyhow!(LocalizedFileError("msg.2138aa322edc18d3"))),
        };
        if let Err(err) = extract_res {
            drop(output);
            let _ = fs::remove_file(&out_path);
            return Err(err);
        }
        #[cfg(unix)]
        if let Some(mode) = unix_mode {
            let perm = mode & 0o777;
            if perm != 0 {
                apply_handle_permissions_best_effort(&output, perm)?;
            }
        }
        output.sync_all()?;
    }
    Ok(())
}

pub fn extract_local(path: &Path) -> Result<()> {
    reject_link(path)?;
    let parent = path
        .parent()
        .context(LocalizedFileError("msg.19d11a1a74494250"))?;
    let _guards = guard_destination(parent)?;
    let mut name = path.as_os_str().to_os_string();
    name.push(".extracted");
    let destination = PathBuf::from(name);
    reject_link(&destination)?;
    if destination.exists() {
        bail!(LocalizedFileError("msg.b4be0c8928aa4f2f"));
    }

    let staging = tempfile::Builder::new()
        .prefix(".qz-extract-")
        .tempdir_in(parent)?;
    let staged = staging.path().join("content");
    fs::create_dir(&staged)?;

    let is_zip = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".zip"));

    if is_zip {
        extract_zip_archive(path, &staged)?;
    } else {
        let tar = tar_program();
        validate_tar_archive(&tar, path)?;
        let output = Command::new(&tar)
            .arg("-xkf")
            .arg(path)
            .arg("-C")
            .arg(&staged)
            .arg("--no-same-owner")
            .arg("--no-same-permissions")
            .output()?;
        if !output.status.success() {
            bail!(crate::tr_format!(
                "msg.bbe5e2ea50ed3dfe",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }

    publish_backup(&staged, &destination)?;
    Ok(())
}
pub(crate) fn search_names(
    root: &str,
    query: &str,
    cancelled: impl Fn() -> bool,
    mut list: impl FnMut(&str) -> Result<Vec<crate::sftp::Entry>>,
) -> Result<(Vec<crate::sftp::Entry>, Vec<String>)> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        bail!(LocalizedFileError("msg.eaeb08a8b80d46df"));
    }
    let mut pending = vec![(root.to_owned(), 0usize)];
    let mut visited = std::collections::HashSet::new();
    let mut found = Vec::new();
    let mut warnings = Vec::new();
    let mut scanned = 0usize;
    while let Some((directory, depth)) = pending.pop() {
        if cancelled() {
            bail!(LocalizedFileError("msg.c1a883622f70b797"));
        }
        if !visited.insert(directory.clone()) {
            continue;
        }
        if depth > 128 {
            if warnings.len() < 100 {
                warnings.push(crate::tr_format!(
                    "msg.9688f02acfe6a55a",
                    directory = directory
                ));
            }
            continue;
        }
        let entries = match list(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                if warnings.len() < 100 {
                    warnings.push(format!("{directory}: {error}"));
                }
                continue;
            }
        };
        for entry in entries {
            if cancelled() {
                bail!(LocalizedFileError("msg.c1a883622f70b797"));
            }
            scanned += 1;
            if scanned > 1_000_000 || found.len() >= 20_000 {
                warnings.push(crate::i18n::text("msg.0741a1290969f2af").into());
                pending.clear();
                break;
            }
            if entry.name.to_lowercase().contains(&query) {
                found.push(entry.clone());
            }
            if entry.directory {
                pending.push((entry.path, depth + 1));
            }
        }
    }
    found.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    Ok((found, warnings))
}
pub(crate) fn search_local(
    root: &str,
    query: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(Vec<crate::sftp::Entry>, Vec<String>)> {
    search_names(
        root,
        query,
        || cancel.load(std::sync::atomic::Ordering::Relaxed),
        |directory| {
            std::fs::read_dir(directory)?
                .map(|item| {
                    let item = item?;
                    let path = item.path();
                    let file_type = item.file_type()?;
                    let stat = item.metadata()?;
                    let link = file_type.is_symlink() || crate::sftp::local_link(&stat);
                    Ok(crate::sftp::Entry {
                        path: path.to_string_lossy().into_owned(),
                        name: item.file_name().to_string_lossy().into_owned(),
                        directory: !link && file_type.is_dir(),
                        regular: !link && file_type.is_file(),
                        size: Some(stat.len()),
                        mode: None,
                        modified: None,
                    })
                })
                .collect()
        },
    )
}




pub(crate) fn verify_same_tree(source: &Path, staged: &Path, cancel: &AtomicBool) -> Result<()> {
    use std::io::Read;
    if cancel.load(Ordering::Relaxed) {
        bail!(LocalizedFileError("msg.37f35410635b4fad"));
    }
    let metadata = std::fs::symlink_metadata(source)?;
    
    if crate::sftp::local_link_path(source, &metadata) {
        bail!(LocalizedFileError("msg.68827dfe8d538a9c"));
    }
    if metadata.is_dir() {
        let mut source_names = std::fs::read_dir(source)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut staged_names = std::fs::read_dir(staged)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        source_names.sort();
        staged_names.sort();
        if source_names != staged_names {
            bail!(LocalizedFileError("msg.325f8411acbf5079"));
        }
        for name in source_names {
            verify_same_tree(&source.join(&name), &staged.join(&name), cancel)?;
        }
    } else {
        if !metadata.is_file() || metadata.len() != std::fs::metadata(staged)?.len() {
            bail!(LocalizedFileError("msg.325f8411acbf5079"));
        }
        let mut left = std::fs::File::open(source)?;
        let mut right = std::fs::File::open(staged)?;
        let mut a = [0u8; 65536];
        let mut b = [0u8; 65536];
        let expected = metadata.len();
        let mut compared = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!(LocalizedFileError("msg.37f35410635b4fad"));
            }
            let n = left.read(&mut a)?;
            right.read_exact(&mut b[..n])?;
            if a[..n] != b[..n] {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            if n == 0 {
                break;
            }
            compared += n as u64;
        }
        if compared != expected
            || left.metadata()?.len() != expected
            || right.metadata()?.len() != expected
            || right.read(&mut b[..1])? != 0
        {
            bail!(LocalizedFileError("msg.325f8411acbf5079"));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn remove_verified_local(
    source: &Path,
    staged: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
    };
    fn collect(
        source: &Path,
        staged: &Path,
        cancel: &AtomicBool,
        nodes: &mut Vec<fs::File>,
    ) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            bail!(LocalizedFileError("msg.37f35410635b4fad"));
        }
        let metadata = fs::symlink_metadata(source)?;
        if crate::sftp::local_link_path(source, &metadata) {
            bail!(LocalizedFileError("msg.68827dfe8d538a9c"));
        }
        let mut options = fs::OpenOptions::new();
        options
            .read(true)
            .access_mode(0x80000000 | 0x00010000)
            .share_mode(if metadata.is_dir() { 3 } else { 1 })
            .custom_flags(0x02000000 | 0x00200000);
        let mut handle = options.open(source)?;
        let pinned = handle.metadata()?;
        if crate::sftp::local_link_handle(&handle, &pinned) || pinned.is_dir() != metadata.is_dir() {
            bail!(LocalizedFileError("msg.325f8411acbf5079"));
        }
        if pinned.is_dir() {
            let names = |path: &Path| -> Result<Vec<std::ffi::OsString>> {
                let mut names = fs::read_dir(path)?
                    .map(|e| e.map(|e| e.file_name()))
                    .collect::<io::Result<Vec<_>>>()?;
                names.sort();
                Ok(names)
            };
            let expected = names(staged)?;
            if names(source)? != expected {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            for name in &expected {
                collect(&source.join(name), &staged.join(name), cancel, nodes)?;
            }
            if names(source)? != expected {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
        } else {
            let mut expected = fs::File::open(staged)?;
            let length = expected.metadata()?.len();
            if !pinned.is_file() || pinned.len() != length {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            let mut a = [0u8; 65536];
            let mut b = [0u8; 65536];
            let mut count = 0u64;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    bail!(LocalizedFileError("msg.37f35410635b4fad"));
                }
                let n = handle.read(&mut a)?;
                if n == 0 {
                    break;
                }
                expected.read_exact(&mut b[..n])?;
                if a[..n] != b[..n] {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                count += n as u64;
            }
            if count != length || expected.read(&mut b[..1])? != 0 {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
        }
        nodes.push(handle);
        Ok(())
    }
    let mut nodes = Vec::new();
    collect(source, staged, cancel, &mut nodes)?;
    
    if cancel.load(Ordering::Relaxed) {
        bail!(LocalizedFileError("msg.37f35410635b4fad"));
    }
    for handle in nodes {
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        if unsafe {
            SetFileInformationByHandle(
                handle.as_raw_handle() as _,
                FileDispositionInfo,
                &disposition as *const _ as _,
                std::mem::size_of_val(&disposition) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        drop(handle);
    }
    Ok(())
}



#[cfg(unix)]
pub(crate) fn remove_verified_local(
    source: &Path,
    staged: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    use std::{
        ffi::{CStr, CString, OsStr, OsString},
        os::unix::{
            ffi::OsStrExt,
            io::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        },
    };

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct StatIdentity {
        dev: libc::dev_t,
        ino: libc::ino_t,
        size: libc::off_t,
        mtime: libc::time_t,
        mtime_nsec: libc::c_long,
        ctime: libc::time_t,
        ctime_nsec: libc::c_long,
        is_dir: bool,
    }

    impl StatIdentity {
        fn from_stat(st: &libc::stat) -> Self {
            Self {
                dev: st.st_dev,
                ino: st.st_ino,
                size: st.st_size,
                mtime: st.st_mtime,
                mtime_nsec: st.st_mtime_nsec as libc::c_long,
                ctime: st.st_ctime,
                ctime_nsec: st.st_ctime_nsec as libc::c_long,
                is_dir: (st.st_mode & libc::S_IFMT) == libc::S_IFDIR,
            }
        }

        fn matches(&self, other: &Self, allow_synthetic_ino: bool) -> bool {
            if self.dev != other.dev || self.is_dir != other.is_dir {
                return false;
            }
            if self.is_dir {
                return allow_synthetic_ino || self.ino == other.ino;
            }
            let base = self.size == other.size
                && self.mtime == other.mtime
                && self.mtime_nsec == other.mtime_nsec;
            if allow_synthetic_ino {
                base
            } else {
                base && self.ino == other.ino
                    && self.ctime == other.ctime
                    && self.ctime_nsec == other.ctime_nsec
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn fd_has_synthetic_inodes(fd: RawFd) -> bool {
        // SAFETY: `libc::statfs` is a plain C struct valid when zero-initialized.
        let mut info: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is an open directory descriptor and `info` is a writable `libc::statfs`.
        if unsafe { libc::fstatfs(fd, &mut info) } != 0 {
            return false;
        }
        const FUSE_SUPER_MAGIC: u64 = 0x6573_5546;
        const CIFS_SUPER_MAGIC: u64 = 0xFF53_4D42;
        const SMB2_SUPER_MAGIC: u64 = 0xFE53_4D42;
        const SMB_SUPER_MAGIC: u64 = 0x517B;
        matches!(
            info.f_type as u64,
            FUSE_SUPER_MAGIC | CIFS_SUPER_MAGIC | SMB2_SUPER_MAGIC | SMB_SUPER_MAGIC
        )
    }

    #[cfg(not(target_os = "linux"))]
    fn fd_has_synthetic_inodes(_fd: RawFd) -> bool {
        false
    }

    enum VerifiedNode {
        File {
            name: CString,
            identity: StatIdentity,
        },
        Dir {
            name: CString,
            identity: StatIdentity,
            expected_names: Vec<OsString>,
            children: Vec<VerifiedNode>,
        },
    }

    fn path_to_cstring(path: &OsStr) -> Result<CString> {
        CString::new(path.as_bytes()).map_err(|_| anyhow::anyhow!(LocalizedFileError("msg.325f8411acbf5079")))
    }

    fn fstat_fd(fd: RawFd) -> io::Result<libc::stat> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(st)
    }

    fn fstatat_nofollow(dir_fd: RawFd, name: &CStr) -> io::Result<libc::stat> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(dir_fd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(st)
    }

    fn openat_nofollow(dir_fd: RawFd, name: &CStr, directory: bool) -> Result<OwnedFd> {
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        if directory {
            flags |= libc::O_DIRECTORY;
        }
        let fd = unsafe { libc::openat(dir_fd, name.as_ptr(), flags) };
        if fd < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ELOOP) {
                bail!(LocalizedFileError("msg.68827dfe8d538a9c"));
            }
            return Err(err.into());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn clear_errno() {
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        unsafe {
            *libc::__error() = 0;
        }
    }

    fn read_dir_names_fd(dir_fd: RawFd) -> io::Result<Vec<OsString>> {
        let dot = b".\0";
        let fresh_fd = unsafe {
            libc::openat(
                dir_fd,
                dot.as_ptr().cast::<libc::c_char>(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fresh_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let dirp = unsafe { libc::fdopendir(fresh_fd) };
        if dirp.is_null() {
            let err = io::Error::last_os_error();
            unsafe { libc::close(fresh_fd) };
            return Err(err);
        }
        struct DirGuard(*mut libc::DIR);
        impl Drop for DirGuard {
            fn drop(&mut self) {
                unsafe { libc::closedir(self.0) };
            }
        }
        let guard = DirGuard(dirp);
        unsafe { libc::rewinddir(guard.0) };
        let mut names = Vec::new();
        loop {
            clear_errno();
            let entry = unsafe { libc::readdir(guard.0) };
            if entry.is_null() {
                let err = io::Error::last_os_error();
                if err.raw_os_error().unwrap_or(0) != 0 {
                    return Err(err);
                }
                break;
            }
            let c_name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let bytes = c_name.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            names.push(OsStr::from_bytes(bytes).to_os_string());
        }
        names.sort();
        Ok(names)
    }

    fn verify_node(
        parent_fd: RawFd,
        name: &OsStr,
        staged: &Path,
        cancel: &AtomicBool,
        depth: usize,
        allow_synthetic_ino: bool,
    ) -> Result<VerifiedNode> {
        if cancel.load(Ordering::Relaxed) {
            bail!(LocalizedFileError("msg.37f35410635b4fad"));
        }
        if depth >= 128 {
            bail!(LocalizedFileError("msg.20a70e3706fd52aa"));
        }
        let c_name = path_to_cstring(name)?;
        let lstat = fstatat_nofollow(parent_fd, &c_name)?;
        let kind = lstat.st_mode & libc::S_IFMT;
        if kind == libc::S_IFLNK {
            bail!(LocalizedFileError("msg.68827dfe8d538a9c"));
        }
        let is_dir = kind == libc::S_IFDIR;
        if !is_dir && kind != libc::S_IFREG {
            bail!(LocalizedFileError("msg.325f8411acbf5079"));
        }
        let fd = openat_nofollow(parent_fd, &c_name, is_dir)?;
        let st = fstat_fd(fd.as_raw_fd())?;
        let lstat_identity = StatIdentity::from_stat(&lstat);
        let identity = StatIdentity::from_stat(&st);
        if (st.st_mode & libc::S_IFMT) != kind
            || !lstat_identity.matches(&identity, allow_synthetic_ino)
        {
            bail!(LocalizedFileError("msg.325f8411acbf5079"));
        }
        if is_dir {
            let mut staged_names = fs::read_dir(staged)?
                .map(|entry| entry.map(|e| e.file_name()))
                .collect::<io::Result<Vec<_>>>()?;
            staged_names.sort();
            let source_names = read_dir_names_fd(fd.as_raw_fd())?;
            if source_names != staged_names {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            let mut children = Vec::with_capacity(staged_names.len());
            for child_name in &staged_names {
                children.push(verify_node(
                    fd.as_raw_fd(),
                    child_name,
                    &staged.join(child_name),
                    cancel,
                    depth + 1,
                    allow_synthetic_ino,
                )?);
            }
            if read_dir_names_fd(fd.as_raw_fd())? != staged_names {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            Ok(VerifiedNode::Dir {
                name: c_name,
                identity,
                expected_names: staged_names,
                children,
            })
        } else {
            let mut expected = fs::File::open(staged)?;
            let expected_meta = expected.metadata()?;
            if !expected_meta.is_file() || (st.st_size as u64) != expected_meta.len() {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            let mut left = fs::File::from(fd);
            let mut a = [0u8; 65536];
            let mut b = [0u8; 65536];
            let length = expected_meta.len();
            let mut compared = 0u64;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    bail!(LocalizedFileError("msg.37f35410635b4fad"));
                }
                let n = left.read(&mut a)?;
                if n == 0 {
                    break;
                }
                expected.read_exact(&mut b[..n])?;
                if a[..n] != b[..n] {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                compared += n as u64;
            }
            let after_read = fstat_fd(left.as_raw_fd())?;
            if compared != length
                || !identity.matches(&StatIdentity::from_stat(&after_read), allow_synthetic_ino)
                || expected.read(&mut b[..1])? != 0
            {
                bail!(LocalizedFileError("msg.325f8411acbf5079"));
            }
            Ok(VerifiedNode::File {
                name: c_name,
                identity,
            })
        }
    }

    fn recheck_node(
        parent_fd: RawFd,
        node: &VerifiedNode,
        cancel: &AtomicBool,
        allow_synthetic_ino: bool,
    ) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            bail!(LocalizedFileError("msg.37f35410635b4fad"));
        }
        match node {
            VerifiedNode::File { name, identity } => {
                let st = fstatat_nofollow(parent_fd, name)?;
                if (st.st_mode & libc::S_IFMT) != libc::S_IFREG
                    || !identity.matches(&StatIdentity::from_stat(&st), allow_synthetic_ino)
                {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                Ok(())
            }
            VerifiedNode::Dir {
                name,
                identity,
                expected_names,
                children,
            } => {
                let dir_fd = openat_nofollow(parent_fd, name, true)?;
                let st = fstat_fd(dir_fd.as_raw_fd())?;
                if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR
                    || !identity.matches(&StatIdentity::from_stat(&st), allow_synthetic_ino)
                {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                if read_dir_names_fd(dir_fd.as_raw_fd())? != *expected_names {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                for child in children {
                    recheck_node(dir_fd.as_raw_fd(), child, cancel, allow_synthetic_ino)?;
                }
                Ok(())
            }
        }
    }

    fn unlink_node(
        parent_fd: RawFd,
        node: &VerifiedNode,
        cancel: &AtomicBool,
        allow_synthetic_ino: bool,
    ) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            bail!(LocalizedFileError("msg.37f35410635b4fad"));
        }
        match node {
            VerifiedNode::File { name, identity } => {
                let st = fstatat_nofollow(parent_fd, name)?;
                if (st.st_mode & libc::S_IFMT) != libc::S_IFREG
                    || !identity.matches(&StatIdentity::from_stat(&st), allow_synthetic_ino)
                {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), 0) } != 0 {
                    return Err(io::Error::last_os_error().into());
                }
                Ok(())
            }
            VerifiedNode::Dir {
                name,
                identity,
                expected_names,
                children,
            } => {
                let dir_fd = openat_nofollow(parent_fd, name, true)?;
                let st = fstat_fd(dir_fd.as_raw_fd())?;
                if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR
                    || !identity.matches(&StatIdentity::from_stat(&st), allow_synthetic_ino)
                {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                if read_dir_names_fd(dir_fd.as_raw_fd())? != *expected_names {
                    bail!(LocalizedFileError("msg.325f8411acbf5079"));
                }
                for child in children {
                    unlink_node(dir_fd.as_raw_fd(), child, cancel, allow_synthetic_ino)?;
                }
                drop(dir_fd);
                if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
                    return Err(io::Error::last_os_error().into());
                }
                Ok(())
            }
        }
    }

    let file_name = source
        .file_name()
        .context(LocalizedFileError("msg.64f23bb721a1b2b4"))?;
    let parent_path = match source.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent_cstr = path_to_cstring(parent_path.as_os_str())?;
    let raw_parent = unsafe {
        libc::open(
            parent_cstr.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if raw_parent < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let parent_fd = unsafe { OwnedFd::from_raw_fd(raw_parent) };
    let allow_synthetic_ino = fd_has_synthetic_inodes(parent_fd.as_raw_fd());

    let tree = verify_node(
        parent_fd.as_raw_fd(),
        file_name,
        staged,
        cancel,
        0,
        allow_synthetic_ino,
    )?;
    
    recheck_node(parent_fd.as_raw_fd(), &tree, cancel, allow_synthetic_ino)?;
    unlink_node(parent_fd.as_raw_fd(), &tree, cancel, allow_synthetic_ino)?;
    Ok(())
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn remove_verified_local(
    source: &Path,
    staged: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    verify_same_tree(source, staged, cancel)?;
    bail!(LocalizedFileError("msg.325f8411acbf5079"))
}


