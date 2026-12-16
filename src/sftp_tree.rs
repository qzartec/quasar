use super::{
    check_cancel, download, empty_stat, remote_metadata, upload, verify_tail, Event, Options,
    Request, ResumeVerifyConfig,
};
use crate::files::{local_child, remote_child};
use anyhow::{bail, Context, Result};
use ssh2::{FileStat, Sftp};
use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File, Metadata},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::UNIX_EPOCH,
};

pub(crate) const WALK_QUEUE_MAX_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_TRANSIENT_RETRIES: usize = 2;
pub(crate) const MAX_PARALLEL_LANES: usize = 3;
const SMALL_FILE_WEIGHT_FLOOR: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferErrorClass {
    Permanent,
    Transient,
    Cancelled,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct BatchFailure {
    pub path: String,
    pub class: TransferErrorClass,
    pub attempts: usize,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct BatchReport {
    pub succeeded: Vec<String>,
    pub failed: Vec<BatchFailure>,
    pub bytes_transferred: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledFile {
    pub path: String,
    pub size: u64,
}

#[derive(Debug)]
pub struct SymlinkLoopError(pub String);

impl std::fmt::Display for SymlinkLoopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::tr_format!("msg.ea8df96de36972cf", path = self.0))
    }
}

impl std::error::Error for SymlinkLoopError {}

pub struct SharedWalkBudget {
    used_bytes: usize,
    max_bytes: usize,
}

impl SharedWalkBudget {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            used_bytes: 0,
            max_bytes,
        }
    }

    pub fn reserve(&mut self, bytes: usize) -> Result<()> {
        let next = self.used_bytes.saturating_add(bytes);
        if next > self.max_bytes {
            bail!(crate::i18n::text("msg.018674244411140d"));
        }
        self.used_bytes = next;
        Ok(())
    }

    pub fn release(&mut self, bytes: usize) {
        self.used_bytes = self.used_bytes.saturating_sub(bytes);
    }

    
}

pub struct BoundedWalkQueue<T> {
    items: VecDeque<(T, usize)>,
    used_bytes: usize,
    max_bytes: usize,
}

#[allow(dead_code)]
impl<T> BoundedWalkQueue<T> {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            items: VecDeque::new(),
            used_bytes: 0,
            max_bytes,
        }
    }

    pub fn push_back(&mut self, item: T, estimated_bytes: usize) -> Result<()> {
        let next_used = self.used_bytes.saturating_add(estimated_bytes);
        if next_used > self.max_bytes {
            bail!(crate::i18n::text("msg.018674244411140d"));
        }
        self.used_bytes = next_used;
        self.items.push_back((item, estimated_bytes));
        Ok(())
    }

    pub fn pop_front(&mut self) -> Option<T> {
        let (item, est) = self.items.pop_front()?;
        self.used_bytes = self.used_bytes.saturating_sub(est);
        Some(item)
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Default)]
pub struct MadeDirCache {
    made_directories: HashSet<String>,
}

#[allow(dead_code)]
impl MadeDirCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn contains(&self, path: &str) -> bool {
        self.made_directories.contains(path)
    }

    pub fn record(&mut self, path: &str) {
        self.made_directories.insert(path.to_owned());
    }

    pub fn ensure_dir(
        &mut self,
        remote_dir: &str,
        mkdir_fn: impl FnOnce(&str) -> Result<()>,
    ) -> Result<()> {
        if self.made_directories.contains(remote_dir) {
            return Ok(());
        }
        mkdir_fn(remote_dir)?;
        self.made_directories.insert(remote_dir.to_owned());
        Ok(())
    }
}

#[derive(Default)]
pub struct SymlinkLoopGuard {
    ancestors: HashSet<String>,
}

#[allow(dead_code)]
impl SymlinkLoopGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&mut self, canonical_path: &str) -> Result<()> {
        if !self.ancestors.insert(canonical_path.to_owned()) {
            return Err(anyhow::Error::new(SymlinkLoopError(
                canonical_path.to_owned(),
            )));
        }
        Ok(())
    }

    pub fn leave(&mut self, canonical_path: &str) {
        self.ancestors.remove(canonical_path);
    }
}

pub fn classify_transfer_error(error: &anyhow::Error) -> TransferErrorClass {
    if let Some(loc) = error.downcast_ref::<crate::file_ops::LocalizedFileError>() {
        if matches!(loc.0, "msg.efdfb28539c04e04" | "msg.00cbde2e74dd1cfc") {
            return TransferErrorClass::Cancelled;
        }
    }
    if error.downcast_ref::<SymlinkLoopError>().is_some() {
        return TransferErrorClass::Permanent;
    }
    if let Some(status) = error.downcast_ref::<crate::openssh_sftp::SftpStatusError>() {
        return match status.code {
            crate::openssh_sftp::SSH_FX_NO_SUCH_FILE
            | crate::openssh_sftp::SSH_FX_PERMISSION_DENIED
            | crate::openssh_sftp::SSH_FX_OP_UNSUPPORTED => TransferErrorClass::Permanent,
            _ => TransferErrorClass::Transient,
        };
    }
    if let Some(ssh_err) = error.downcast_ref::<ssh2::Error>() {
        return match ssh_err.code() {
            ssh2::ErrorCode::SFTP(code) => match code {
                2 | 3 | 8 | 10 | 11 | 15 | 16 | 19 | 20 => TransferErrorClass::Permanent,
                _ => TransferErrorClass::Transient,
            },
            ssh2::ErrorCode::Session(_) => TransferErrorClass::Transient,
        };
    }
    if let Some(io_err) = error.downcast_ref::<std::io::Error>() {
        return match io_err.kind() {
            ErrorKind::PermissionDenied
            | ErrorKind::NotFound
            | ErrorKind::InvalidInput
            | ErrorKind::AlreadyExists
            | ErrorKind::IsADirectory
            | ErrorKind::NotADirectory => TransferErrorClass::Permanent,
            ErrorKind::TimedOut
            | ErrorKind::Interrupted
            | ErrorKind::WouldBlock
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof => TransferErrorClass::Transient,
            _ => TransferErrorClass::Permanent,
        };
    }
    let text = error.to_string().to_ascii_lowercase();
    if text.contains("symlink loop")
        || text.contains("too many levels of symbolic links")
        || text.contains("permission denied")
        || text.contains("no such file")
        || text.contains("not found")
    {
        return TransferErrorClass::Permanent;
    }
    if text.contains("timed out")
        || text.contains("timeout")
        || text.contains("connection reset")
        || text.contains("broken pipe")
        || text.contains("temporarily unavailable")
        || text.contains("transient")
    {
        return TransferErrorClass::Transient;
    }
    TransferErrorClass::Permanent
}

#[allow(dead_code)]
pub fn schedule_weighted_lanes(
    items: &[ScheduledFile],
    dedicated_connections: usize,
) -> Vec<Vec<ScheduledFile>> {
    let lane_count = dedicated_connections.clamp(1, MAX_PARALLEL_LANES);
    let mut lanes: Vec<Vec<ScheduledFile>> = (0..lane_count).map(|_| Vec::new()).collect();
    if items.is_empty() {
        return lanes;
    }
    let mut weighted: Vec<(u64, &ScheduledFile)> = items
        .iter()
        .map(|item| (item.size.max(SMALL_FILE_WEIGHT_FLOOR), item))
        .collect();
    weighted.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));

    let mut lane_loads = vec![0u64; lane_count];
    for (weight, item) in weighted {
        let best_lane = lane_loads
            .iter()
            .enumerate()
            .min_by_key(|(_, load)| **load)
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        lanes[best_lane].push(item.clone());
        lane_loads[best_lane] = lane_loads[best_lane].saturating_add(weight);
    }
    lanes
}

#[allow(dead_code)]
pub fn execute_fault_tolerant_batch<F>(
    items: &[ScheduledFile],
    stop: &AtomicBool,
    cancel: &AtomicBool,
    mut transfer_one: F,
) -> Result<BatchReport>
where
    F: FnMut(&ScheduledFile) -> Result<u64>,
{
    let mut report = BatchReport::default();
    for item in items {
        check_cancel(stop, cancel)?;
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            match transfer_one(item) {
                Ok(bytes) => {
                    report.succeeded.push(item.path.clone());
                    report.bytes_transferred = report.bytes_transferred.saturating_add(bytes);
                    break;
                }
                Err(error) => {
                    let class = classify_transfer_error(&error);
                    if class == TransferErrorClass::Cancelled {
                        return Err(error);
                    }
                    if class == TransferErrorClass::Transient && attempt <= MAX_TRANSIENT_RETRIES {
                        check_cancel(stop, cancel)?;
                        continue;
                    }
                    report.failed.push(BatchFailure {
                        path: item.path.clone(),
                        class,
                        attempts: attempt,
                        message: error.to_string(),
                    });
                    break;
                }
            }
        }
    }
    Ok(report)
}

pub(super) fn finalize_batch_report(report: &BatchReport) -> Result<()> {
    if report.failed.is_empty() {
        return Ok(());
    }
    let total = report.succeeded.len().saturating_add(report.failed.len());
    bail!(crate::tr_format!(
        "msg.28128f3802ccc70e",
        failed = report.failed.len(),
        total = total
    ));
}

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
        let mut budget = SharedWalkBudget::new(WALK_QUEUE_MAX_BYTES);
        self.download_size_budgeted(remote, depth, &mut budget)
    }

    fn download_size_budgeted(
        &self,
        remote: &str,
        depth: usize,
        budget: &mut SharedWalkBudget,
    ) -> Result<u64> {
        self.check_depth(depth)?;
        let stat = remote_metadata(self.sftp, remote)?
            .context(crate::i18n::text("msg.912196c89e3279d2"))?;
        if stat.is_file() {
            return Ok(stat.size.unwrap_or(0));
        }
        if !stat.is_dir() {
            bail!(crate::tr_format!("msg.d0d36e9768f58179", child_remote = remote));
        }
        let mut names = collect_remote_names_budgeted(
            || Ok(self.sftp.opendir(Path::new(remote))?),
            |directory| Ok(next_remote_entry(directory)?.map(|(name, _)| name)),
            budget,
            self.stop,
            &self.request.cancel,
        )?;
        let mut bytes = 0u64;
        while let Some((name, est)) = names.pop_front() {
            budget.release(est);
            bytes = bytes.saturating_add(self.download_size_budgeted(
                &remote_child(remote, &name)?,
                depth + 1,
                budget,
            )?);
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

    fn run_fault_tolerant_file<F>(
        &self,
        path_label: &str,
        report: &mut BatchReport,
        mut op: F,
    ) -> Result<()>
    where
        F: FnMut() -> Result<u64>,
    {
        let mut attempt = 0usize;
        loop {
            check_cancel(self.stop, &self.request.cancel)?;
            attempt += 1;
            match op() {
                Ok(bytes) => {
                    report.succeeded.push(path_label.to_owned());
                    report.bytes_transferred = report.bytes_transferred.saturating_add(bytes);
                    return Ok(());
                }
                Err(error) => {
                    let class = classify_transfer_error(&error);
                    if class == TransferErrorClass::Cancelled {
                        return Err(error);
                    }
                    if class == TransferErrorClass::Transient && attempt <= MAX_TRANSIENT_RETRIES {
                        check_cancel(self.stop, &self.request.cancel)?;
                        continue;
                    }
                    let message = format!("{error:#}");
                    let _ = self.send.send(Event::Notice(message.clone()));
                    report.failed.push(BatchFailure {
                        path: path_label.to_owned(),
                        class,
                        attempts: attempt,
                        message,
                    });
                    return Ok(());
                }
            }
        }
    }

    pub(super) fn upload(&self, local: &Path, remote: &str, depth: usize) -> Result<()> {
        let report = self.upload_report(local, remote, depth)?;
        finalize_batch_report(&report)
    }

    pub(super) fn upload_report(
        &self,
        local: &Path,
        remote: &str,
        depth: usize,
    ) -> Result<BatchReport> {
        let mut made_dirs = MadeDirCache::new();
        let mut loop_guard = SymlinkLoopGuard::new();
        let mut budget = SharedWalkBudget::new(WALK_QUEUE_MAX_BYTES);
        let mut report = BatchReport::default();
        self.upload_inner(
            local,
            remote,
            depth,
            &mut made_dirs,
            &mut loop_guard,
            &mut budget,
            &mut report,
        )?;
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_inner(
        &self,
        local: &Path,
        remote: &str,
        depth: usize,
        made_dirs: &mut MadeDirCache,
        loop_guard: &mut SymlinkLoopGuard,
        budget: &mut SharedWalkBudget,
        report: &mut BatchReport,
    ) -> Result<()> {
        self.check_depth(depth)?;
        let source = fs::symlink_metadata(local)?;
        if local_link(&source) || !source.is_dir() {
            bail!(crate::tr_format!("msg.e390122b213f49e4", local.display()));
        }
        let canonical = fs::canonicalize(local)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| local.to_string_lossy().into_owned());
        loop_guard.enter(&canonical)?;
        let walk_result = (|| -> Result<()> {
            made_dirs.ensure_dir(remote, |dir| match remote_metadata(self.sftp, dir)? {
                Some(stat) if stat.is_dir() => Ok(()),
                Some(_) => bail!(crate::tr_format!("msg.ed66cec64106cd7f", remote = dir)),
                None => {
                    self.sftp.mkdir(Path::new(dir), 0o755)?;
                    Ok(())
                }
            })?;

            let mut queue: VecDeque<(PathBuf, String, bool, u64, usize)> = VecDeque::new();
            let mut queued_bytes = 0usize;
            let enum_res = (|| -> Result<()> {
                for entry in fs::read_dir(local)? {
                    check_cancel(self.stop, &self.request.cancel)?;
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            let err = anyhow::Error::from(error);
                            let class = classify_transfer_error(&err);
                            if class == TransferErrorClass::Cancelled {
                                return Err(err);
                            }
                            report.failed.push(BatchFailure {
                                path: local.display().to_string(),
                                class,
                                attempts: 1,
                                message: format!("{err:#}"),
                            });
                            continue;
                        }
                    };
                    let name = match entry.file_name().into_string() {
                        Ok(name) => name,
                        Err(_) => {
                            let msg = crate::i18n::text("msg.f12880c419a794c7").to_owned();
                            report.failed.push(BatchFailure {
                                path: entry.path().display().to_string(),
                                class: TransferErrorClass::Permanent,
                                attempts: 1,
                                message: msg,
                            });
                            continue;
                        }
                    };
                    let child_local = entry.path();
                    let stat = match fs::symlink_metadata(&child_local) {
                        Ok(stat) => stat,
                        Err(error) => {
                            let err = anyhow::Error::from(error);
                            let class = classify_transfer_error(&err);
                            if class == TransferErrorClass::Cancelled {
                                return Err(err);
                            }
                            report.failed.push(BatchFailure {
                                path: child_local.display().to_string(),
                                class,
                                attempts: 1,
                                message: format!("{err:#}"),
                            });
                            continue;
                        }
                    };
                    if local_link(&stat) {
                        report.failed.push(BatchFailure {
                            path: child_local.display().to_string(),
                            class: TransferErrorClass::Permanent,
                            attempts: 1,
                            message: crate::tr_format!(
                                "msg.9ecb8226ce97ee2d",
                                child_local.display()
                            ),
                        });
                        continue;
                    }
                    let child_remote = match remote_child(remote, &name) {
                        Ok(child) => child,
                        Err(error) => {
                            report.failed.push(BatchFailure {
                                path: child_local.display().to_string(),
                                class: TransferErrorClass::Permanent,
                                attempts: 1,
                                message: format!("{error:#}"),
                            });
                            continue;
                        }
                    };
                    let (is_dir, size) = if stat.is_dir() {
                        (true, 0)
                    } else if stat.is_file() {
                        (false, stat.len())
                    } else {
                        report.failed.push(BatchFailure {
                            path: child_local.display().to_string(),
                            class: TransferErrorClass::Permanent,
                            attempts: 1,
                            message: crate::tr_format!(
                                "msg.aae0f4fdb0db9178",
                                child_local.display()
                            ),
                        });
                        continue;
                    };
                    let est = child_local.as_os_str().len()
                        + child_remote.len()
                        + std::mem::size_of::<(PathBuf, String, bool, u64, usize)>();
                    budget.reserve(est)?;
                    queued_bytes = queued_bytes.saturating_add(est);
                    queue.push_back((child_local, child_remote, is_dir, size, est));
                }
                Ok(())
            })();
            if let Err(err) = enum_res {
                budget.release(queued_bytes);
                return Err(err);
            }

            let process_res = (|| -> Result<()> {
                while let Some((child_local, child_remote, is_dir, size, est)) = queue.pop_front() {
                    budget.release(est);
                    queued_bytes = queued_bytes.saturating_sub(est);
                    check_cancel(self.stop, &self.request.cancel)?;
                    if is_dir {
                        if let Err(error) = self.upload_inner(
                            &child_local,
                            &child_remote,
                            depth + 1,
                            made_dirs,
                            loop_guard,
                            budget,
                            report,
                        ) {
                            let class = classify_transfer_error(&error);
                            if class == TransferErrorClass::Cancelled {
                                return Err(error);
                            }
                            let message = format!(
                                "{}: {error:#}",
                                crate::tr_format!("msg.c98585394fc866ac", child_local.display())
                            );
                            let _ = self.send.send(Event::Notice(message.clone()));
                            report.failed.push(BatchFailure {
                                path: child_local.display().to_string(),
                                class,
                                attempts: 1,
                                message,
                            });
                        }
                    } else {
                        let label = child_local.display().to_string();
                        self.run_fault_tolerant_file(&label, report, || {
                            self.upload_file(&child_local, &child_remote)
                                .with_context(|| {
                                    crate::tr_format!(
                                        "msg.c98585394fc866ac",
                                        child_local.display()
                                    )
                                })
                                .map(|()| size)
                        })?;
                    }
                }
                Ok(())
            })();
            if queued_bytes > 0 {
                budget.release(queued_bytes);
            }
            process_res?;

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
                    let _ = self.sftp.setstat(Path::new(remote), attributes);
                }
            }
            Ok(())
        })();
        loop_guard.leave(&canonical);
        walk_result
    }

    pub(super) fn download(&self, remote: &str, local: &Path, depth: usize) -> Result<()> {
        let report = self.download_report(remote, local, depth)?;
        finalize_batch_report(&report)
    }

    pub(super) fn download_report(
        &self,
        remote: &str,
        local: &Path,
        depth: usize,
    ) -> Result<BatchReport> {
        let mut loop_guard = SymlinkLoopGuard::new();
        let mut budget = SharedWalkBudget::new(WALK_QUEUE_MAX_BYTES);
        let mut report = BatchReport::default();
        self.download_inner(remote, local, depth, &mut loop_guard, &mut budget, &mut report)?;
        Ok(report)
    }

    fn download_inner(
        &self,
        remote: &str,
        local: &Path,
        depth: usize,
        loop_guard: &mut SymlinkLoopGuard,
        budget: &mut SharedWalkBudget,
        report: &mut BatchReport,
    ) -> Result<()> {
        self.check_depth(depth)?;
        let source = remote_metadata(self.sftp, remote)?
            .context(crate::i18n::text("msg.eaaa5f34069be26f"))?;
        if !source.is_dir() {
            bail!(crate::tr_format!("msg.efe66fa2628329a7", remote = remote));
        }
        let canonical = self
            .sftp
            .realpath(Path::new(remote))
            .ok()
            .and_then(|p| super::remote_string(p).ok())
            .unwrap_or_else(|| remote.to_owned());
        loop_guard.enter(&canonical)?;
        let walk_result = (|| -> Result<()> {
            match fs::symlink_metadata(local) {
                Ok(metadata) if metadata.is_dir() && !local_link(&metadata) => {}
                Ok(_) => bail!(crate::tr_format!("msg.25d3980109364fed", local.display())),
                Err(error) if error.kind() == ErrorKind::NotFound => fs::create_dir(local)?,
                Err(error) => return Err(error.into()),
            }
            let mut queue = collect_remote_names_budgeted(
                || Ok(self.sftp.opendir(Path::new(remote))?),
                |directory| Ok(next_remote_entry(directory)?.map(|(name, _)| name)),
                budget,
                self.stop,
                &self.request.cancel,
            )?;
            let mut queued_bytes: usize = queue.iter().map(|(_, est)| *est).sum();
            let process_res = (|| -> Result<()> {
                while let Some((name, est)) = queue.pop_front() {
                    budget.release(est);
                    queued_bytes = queued_bytes.saturating_sub(est);
                    check_cancel(self.stop, &self.request.cancel)?;
                    let child_remote = match remote_child(remote, &name) {
                        Ok(child) => child,
                        Err(error) => {
                            report.failed.push(BatchFailure {
                                path: format!("{remote}/{name}"),
                                class: TransferErrorClass::Permanent,
                                attempts: 1,
                                message: format!("{error:#}"),
                            });
                            continue;
                        }
                    };
                    let stat = match remote_metadata(self.sftp, &child_remote) {
                        Ok(Some(stat)) => stat,
                        Ok(None) => {
                            report.failed.push(BatchFailure {
                                path: child_remote,
                                class: TransferErrorClass::Permanent,
                                attempts: 1,
                                message: crate::i18n::text("msg.912196c89e3279d2").to_owned(),
                            });
                            continue;
                        }
                        Err(error) => {
                            let class = classify_transfer_error(&error);
                            if class == TransferErrorClass::Cancelled {
                                return Err(error);
                            }
                            report.failed.push(BatchFailure {
                                path: child_remote,
                                class,
                                attempts: 1,
                                message: format!("{error:#}"),
                            });
                            continue;
                        }
                    };
                    if !stat.is_dir() && !stat.is_file() {
                        report.failed.push(BatchFailure {
                            path: child_remote.clone(),
                            class: TransferErrorClass::Permanent,
                            attempts: 1,
                            message: crate::tr_format!(
                                "msg.d0d36e9768f58179",
                                child_remote = child_remote
                            ),
                        });
                        continue;
                    }
                    let child_local = match local_child(local, &name) {
                        Ok(child) => child,
                        Err(error) => {
                            report.failed.push(BatchFailure {
                                path: child_remote,
                                class: TransferErrorClass::Permanent,
                                attempts: 1,
                                message: format!("{error:#}"),
                            });
                            continue;
                        }
                    };
                    if stat.is_dir() {
                        if let Err(error) = self.download_inner(
                            &child_remote,
                            &child_local,
                            depth + 1,
                            loop_guard,
                            budget,
                            report,
                        ) {
                            let class = classify_transfer_error(&error);
                            if class == TransferErrorClass::Cancelled {
                                return Err(error);
                            }
                            let message = format!(
                                "{}: {error:#}",
                                crate::tr_format!(
                                    "msg.ff71257267b21656",
                                    child_remote = child_remote
                                )
                            );
                            let _ = self.send.send(Event::Notice(message.clone()));
                            report.failed.push(BatchFailure {
                                path: child_remote,
                                class,
                                attempts: 1,
                                message,
                            });
                        }
                    } else {
                        let size = stat.size.unwrap_or(0);
                        self.run_fault_tolerant_file(&child_remote, report, || {
                            self.download_file(&child_remote, &child_local)
                                .with_context(|| {
                                    crate::tr_format!(
                                        "msg.ff71257267b21656",
                                        child_remote = child_remote
                                    )
                                })
                                .map(|()| size)
                        })?;
                    }
                }
                Ok(())
            })();
            if queued_bytes > 0 {
                budget.release(queued_bytes);
            }
            process_res?;

            check_cancel(self.stop, &self.request.cancel)?;
            if self.options.preserve_time {
                if let (Some(atime), Some(mtime)) = (source.atime, source.mtime) {
                    let timestamp = |seconds| {
                        filetime::FileTime::from_unix_time(
                            i64::try_from(seconds).unwrap_or(i64::MAX),
                            0,
                        )
                    };
                    let _ = filetime::set_file_times(local, timestamp(atime), timestamp(mtime));
                }
            }
            Ok(())
        })();
        loop_guard.leave(&canonical);
        walk_result
    }

    fn upload_file(&self, local: &Path, remote: &str) -> Result<()> {
        self.show_item(remote)?;
        if super::active_conflict_context().is_none()
            && self.options.resume
            && !self.options.overwrite
        {
            if let Some(stat) = remote_metadata(self.sftp, remote)? {
                if !stat.is_file() {
                    bail!(crate::i18n::text("msg.dc2b104550f0ff2a"));
                }
                return self.verify_existing(local, remote);
            }
        }
        let Some((effective_remote, effective_options)) = super::resolve_upload_conflict(
            self.sftp,
            self.request.id,
            local,
            remote,
            self.options,
            || self.verify_existing(local, remote),
            self.send,
            self.stop,
            &self.request.cancel,
        )?
        else {
            return Ok(());
        };
        if let Some(scp) = &self.scp {
            if effective_options.overwrite && !self.options.overwrite {
                let staged_remote = super::short_sibling_path(&effective_remote, ".qz-scp-")?;
                let uploaded = scp.upload(local, &staged_remote);
                if let Err(err) = uploaded {
                    let _ = super::remove_remote(self.sftp, &staged_remote);
                    return Err(err);
                }
                let rename_res = self.sftp.rename(
                    Path::new(&staged_remote),
                    Path::new(&effective_remote),
                    Some(
                        ssh2::RenameFlags::OVERWRITE
                            | ssh2::RenameFlags::ATOMIC
                            | ssh2::RenameFlags::NATIVE,
                    ),
                );
                if let Err(err) = rename_res {
                    if err.code() == ssh2::ErrorCode::SFTP(8) {
                        let _ = super::remove_remote(self.sftp, &effective_remote);
                        if let Err(e2) = self.sftp.rename(
                            Path::new(&staged_remote),
                            Path::new(&effective_remote),
                            Some(ssh2::RenameFlags::empty()),
                        ) {
                            let _ = super::remove_remote(self.sftp, &staged_remote);
                            return Err(e2.into());
                        }
                        return Ok(());
                    }
                    let _ = super::remove_remote(self.sftp, &staged_remote);
                    return Err(err.into());
                }
                Ok(())
            } else {
                scp.upload(local, &effective_remote)
            }
        } else {
            upload(
                self.sftp,
                self.identity,
                self.request,
                local,
                &effective_remote,
                effective_options,
                self.send,
                self.stop,
            )
        }
    }

    fn download_file(&self, remote: &str, local: &Path) -> Result<()> {
        self.show_item(remote)?;
        if super::active_conflict_context().is_none()
            && self.options.resume
            && !self.options.overwrite
        {
            match fs::symlink_metadata(local) {
                Ok(stat) if stat.is_file() && !local_link(&stat) => {
                    return self.verify_existing(local, remote)
                }
                Ok(_) => bail!(crate::i18n::text("msg.dc2b104550f0ff2a")),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let Some((effective_local, effective_options)) = super::resolve_download_conflict(
            self.sftp,
            self.request.id,
            remote,
            local,
            self.options,
            || self.verify_existing(local, remote),
            self.send,
            self.stop,
            &self.request.cancel,
        )?
        else {
            return Ok(());
        };
        if let Some(scp) = &self.scp {
            if effective_options.overwrite && !self.options.overwrite {
                let token = super::Checkpoint::new(super::Stamp {
                    size: 0,
                    modified_ns: None,
                })?;
                let staged_local = token.local_path(&effective_local);
                let downloaded = scp.download(remote, &staged_local);
                if let Err(err) = downloaded {
                    let _ = super::stage::remove_local(&staged_local);
                    return Err(err);
                }
                if let Err(err) = super::stage::publish_local(&staged_local, &effective_local, true)
                {
                    let _ = super::stage::remove_local(&staged_local);
                    return Err(err);
                }
                Ok(())
            } else {
                scp.download(remote, &effective_local)
            }
        } else {
            download(
                self.sftp,
                self.identity,
                self.request,
                remote,
                &effective_local,
                effective_options,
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
        verify_tail(
            &mut local_file,
            &mut remote_file,
            local_before.size,
            local_before.size,
            ResumeVerifyConfig::default(),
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

fn collect_remote_names_budgeted<H>(
    open: impl FnOnce() -> Result<H>,
    mut next: impl FnMut(&mut H) -> Result<Option<String>>,
    budget: &mut SharedWalkBudget,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<VecDeque<(String, usize)>> {
    let mut directory = open()?;
    let mut names = VecDeque::new();
    let mut reserved = 0usize;
    let outcome: Result<()> = (|| {
        while let Some(name) = next(&mut directory)? {
            check_cancel(stop, cancel)?;
            let est = name.len().saturating_add(std::mem::size_of::<(String, usize)>());
            budget.reserve(est)?;
            reserved = reserved.saturating_add(est);
            names.push_back((name, est));
        }
        Ok(())
    })();
    drop(directory);
    if let Err(err) = outcome {
        budget.release(reserved);
        return Err(err);
    }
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


#[cfg(any(windows, test))]
pub(crate) fn is_reparse_tag_name_surrogate(tag: u32) -> bool {
    (tag & 0x2000_0000) != 0
}

#[cfg(windows)]
fn query_reparse_tag_handle(file: &File) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileAttributeTagInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO,
    };
    let mut info = FILE_ATTRIBUTE_TAG_INFO {
        FileAttributes: 0,
        ReparseTag: 0,
    };
    // SAFETY: `file` owns an open Win32 handle and `info` matches `FileAttributeTagInfo`.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    if (info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        Some(info.ReparseTag)
    } else {
        Some(0)
    }
}

#[cfg(windows)]
fn query_reparse_tag_path(path: &Path) -> Option<u32> {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            FindClose, FindFirstFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, WIN32_FIND_DATAW,
        },
    };
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let has_wildcard = wide.iter().any(|&c| c == b'*' as u16 || c == b'?' as u16);
    if !has_wildcard && !wide.is_empty() {
        while wide.len() > 1 && matches!(wide.last(), Some(0x005C | 0x002F)) {
            if wide.len() == 3 && wide[1] == b':' as u16 {
                break;
            }
            wide.pop();
        }
        wide.push(0);
        // SAFETY: `WIN32_FIND_DATAW` is a plain C struct valid when zero-initialized.
        let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
        // SAFETY: `wide` is NUL-terminated UTF-16 and `data` is a writable `WIN32_FIND_DATAW`.
        let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
        if handle != INVALID_HANDLE_VALUE {
            // SAFETY: `handle` is a valid search handle returned by `FindFirstFileW`.
            unsafe { FindClose(handle) };
            return Some(if (data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                data.dwReserved0
            } else {
                0
            });
        }
    }
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    query_reparse_tag_handle(&file)
}

pub(crate) fn local_link(metadata: &Metadata) -> bool {
    crate::storage::local_link(metadata)
}

pub(crate) fn local_link_handle(file: &File, metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
            return false;
        }
        if metadata.file_type().is_symlink() {
            return true;
        }
        query_reparse_tag_handle(file).map_or(true, is_reparse_tag_name_surrogate)
    }
    #[cfg(not(windows))]
    {
        let _ = file;
        local_link(metadata)
    }
}

pub(crate) fn local_link_path(path: &Path, metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
            return false;
        }
        if metadata.file_type().is_symlink() {
            return true;
        }
        query_reparse_tag_path(path).map_or(true, is_reparse_tag_name_surrogate)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        local_link(metadata)
    }
}








