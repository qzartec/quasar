use anyhow::{ensure, Context, Result};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};
const CAPACITY: usize = 64;
static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static WORKER_ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static FAILURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
use std::sync::atomic::Ordering;
const MARKER: &str = ".owned-qzartec-browser-runtime";
#[derive(Debug)]
struct InternalFailure {
    message: &'static str,
    translation_key: &'static str,
}
impl std::fmt::Display for InternalFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for InternalFailure {}
pub(crate) fn internal_failure(
    message: &'static str,
    translation_key: &'static str,
) -> impl std::error::Error + Send + Sync + 'static {
    InternalFailure {
        message,
        translation_key,
    }
}
#[derive(Clone, serde::Serialize)]
struct CleanupDiagnostic {
    stage: &'static str,
    os_error: Option<i32>,
    kind: String,
    message: String,
    fatal: bool,
    #[serde(skip)]
    translation_key: Option<&'static str>,
}
static FIRST_FAILURE: OnceLock<CleanupDiagnostic> = OnceLock::new();
static DIAGNOSTICS: OnceLock<Mutex<Vec<CleanupDiagnostic>>> = OnceLock::new();
fn record(stage: &'static str, error: &anyhow::Error, fatal: bool) {
    let io = raw_io(error.as_ref());
    let diagnostic = CleanupDiagnostic {
        stage,
        os_error: io.and_then(std::io::Error::raw_os_error),
        kind: io
            .map(|e| format!("{:?}", e.kind()))
            .unwrap_or_else(|| "Invariant".into()),
        message: io
            .map(ToString::to_string)
            .unwrap_or_else(|| error.to_string()),
        fatal,
        translation_key: if let Some(io) = io {
            io.get_ref()
                .and_then(|cause| cause.downcast_ref::<InternalFailure>())
                .map(|cause| cause.translation_key)
        } else {
            error
                .chain()
                .next()
                .and_then(|cause| cause.downcast_ref::<InternalFailure>())
                .map(|cause| cause.translation_key)
        },
    };
    if fatal {
        let _ = FIRST_FAILURE.set(diagnostic.clone());
    }
    let mut list = DIAGNOSTICS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if list.len() == 16 {
        list.remove(0);
    }
    list.push(diagnostic);
    drop(list);
    if fatal {
        FAILURES.fetch_add(1, Ordering::AcqRel);
    }
}


pub(super) struct CleanupPermit {
    queue: mpsc::SyncSender<Cleanup>,
    tokens: mpsc::SyncSender<()>,
}
struct Reaper {
    queue: mpsc::SyncSender<Cleanup>,
    tokens: mpsc::SyncSender<()>,
    available: Mutex<mpsc::Receiver<()>>,
}
fn reaper() -> Result<&'static Reaper> {
    static REAPER: OnceLock<std::result::Result<Reaper, String>> = OnceLock::new();
    REAPER
        .get_or_init(|| {
            let (queue, work) = mpsc::sync_channel::<Cleanup>(CAPACITY);
            let (tokens, available) = mpsc::sync_channel(CAPACITY);
            for _ in 0..CAPACITY {
                tokens
                    .try_send(())
                    .map_err(|_| crate::i18n::text("msg.efe10283b7355997").to_string())?;
            }
            std::thread::Builder::new()
                .name("browser-bounded-reaper".into())
                .spawn(move || {
                    while let Ok(cleanup) = work.recv() {
                        WORKER_ACTIVE.fetch_add(1, Ordering::AcqRel);
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cleanup.run()))
                            .is_err()
                        {
                            record(
                                "reaper.panic",
                                &anyhow::anyhow!(InternalFailure {
                                    message: "Browser cleanup worker panicked; cache retained",
                                    translation_key: "msg.02be17dc1192da1f"
                                }),
                                true,
                            );
                        }
                        WORKER_ACTIVE.fetch_sub(1, Ordering::AcqRel);
                    }
                })
                .map_err(|_| crate::i18n::text("msg.473fd6042584ebe6").to_string())?;
            Ok(Reaper {
                queue,
                tokens,
                available: Mutex::new(available),
            })
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!(error.clone()))
}
impl CleanupPermit {
    pub(super) fn reserve() -> Result<Self> {
        let reaper = reaper()?;
        reaper
            .available
            .lock()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9d3f8495f50d7b14")))?
            .try_recv()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9ef8e1939aa7029e")))?;
        IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
        Ok(Self {
            queue: reaper.queue.clone(),
            tokens: reaper.tokens.clone(),
        })
    }
    fn submit(self, make: impl FnOnce(Self) -> Cleanup) {
        let queue = self.queue.clone();
        if let Err(error) = queue.try_send(make(self)) {
            match error {
                mpsc::TrySendError::Full(value) | mpsc::TrySendError::Disconnected(value) => value,
            }
            .retain_fail_closed();
        }
    }
}
impl Drop for CleanupPermit {
    fn drop(&mut self) {
        let _ = self.tokens.try_send(());
        IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(super) struct BrowserRuntime {
    pub(super) data: Option<tempfile::TempDir>,
    pub(super) path: PathBuf,
    parent: PathBuf,
    marker: Vec<u8>,
    identity: CacheFileIdentity,
    pub(super) bridge: Option<crate::network_proxy::HttpBridge>,
    proxy_binding: String,
    pub(super) tree: Mutex<Option<Arc<crate::process_tree::ProcessTree>>>,
    permit: Option<CleanupPermit>,
    uncertain_child: std::sync::atomic::AtomicBool,
}
impl BrowserRuntime {
    fn new_private() -> Result<Self> {
        let permit = CleanupPermit::reserve()?;
        let data = tempfile::Builder::new()
            .prefix("qzartec-browser-private-")
            .tempdir()?;
        let path = data.path().canonicalize()?;
        let parent = path
            .parent()
            .context(crate::i18n::text("msg.b3ab9b226cf682e8"))?
            .canonicalize()?;
        let marker = format!(
            "Qzartec private BrowserRuntime pid={} path={}\n",
            std::process::id(),
            path.display()
        )
        .into_bytes();
        std::fs::write(path.join(MARKER), &marker)?;
        let identity = cache_identity(&cache_guard(&path, true)?)?;
        let proxy_active = crate::network_proxy::connection_proxy_active()?;
        let proxy_binding = crate::network_proxy::connection_binding();
        let bridge = if proxy_active {
            Some(crate::network_proxy::HttpBridge::start()?)
        } else {
            None
        };
        Ok(Self {
            data: Some(data),
            path,
            parent,
            marker,
            identity,
            bridge,
            proxy_binding,
            tree: Mutex::new(None),
            permit: Some(permit),
            uncertain_child: std::sync::atomic::AtomicBool::new(false),
        })
    }
    pub(super) fn port(&self) -> Option<u16> {
        self.bridge.as_ref().map(|bridge| bridge.port())
    }
    pub(super) fn token(&self) -> Option<&str> {
        self.bridge.as_ref().map(|bridge| bridge.token())
    }
    pub(super) fn attach(&self, pid: u32) -> Result<()> {
        #[cfg(windows)]
        {
            let mut tree = self
                .tree
                .lock()
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.979c32199c4c8595")))?;
            if let Some(tree) = &*tree {
                tree.add_pid(pid)?;
            } else {
                *tree = Some(Arc::new(crate::process_tree::ProcessTree::attach_pid(pid)?));
            }
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
        }
        Ok(())
    }
}
pub(super) fn shared_runtime() -> Result<Arc<BrowserRuntime>> {
    let _ = crate::network_proxy::connection_proxy_active()?;
    let current_binding = crate::network_proxy::connection_binding();
    static RUNTIME: OnceLock<Mutex<Weak<BrowserRuntime>>> = OnceLock::new();
    let mut slot = RUNTIME
        .get_or_init(|| Mutex::new(Weak::new()))
        .lock()
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.6dc81ed7b9ea8823")))?;
    if let Some(runtime) = slot.upgrade() {
        if runtime.proxy_binding == current_binding {
            return Ok(runtime);
        }
    }
    let runtime = Arc::new(BrowserRuntime::new_private()?);
    *slot = Arc::downgrade(&runtime);
    Ok(runtime)
}
struct RuntimeCleanup {
    data: Option<tempfile::TempDir>,
    path: PathBuf,
    parent: PathBuf,
    marker: Vec<u8>,
    identity: CacheFileIdentity,
    bridge: Option<crate::network_proxy::HttpBridge>,
    tree: Option<Arc<crate::process_tree::ProcessTree>>,
    _permit: CleanupPermit,
    uncertain_child: bool,
}
impl RuntimeCleanup {
    fn run(mut self) {
        let Some(data) = self.data.take() else { return };
        let _retained = data.keep();
        let result = (|| -> Result<()> {
            if self.uncertain_child {
                anyhow::bail!(InternalFailure {
                    message: "Browser child exit was not confirmed; retain private cache",
                    translation_key: "msg.08e081380ca5ba17"
                });
            }
            if let Some(tree) = &self.tree {
                #[cfg(windows)]
                tree.terminate_and_wait(Duration::from_secs(5))?;
                #[cfg(not(windows))]
                anyhow::bail!(InternalFailure {
                    message: "Owned browser job unavailable",
                    translation_key: "msg.06ec33de34cef5b6"
                });
            }
            remove_owned_cache(
                &self.path,
                &self.parent,
                &self.marker,
                self.identity,
                Duration::from_secs(5),
                || {
                    if let Some(tree) = &self.tree {
                        #[cfg(windows)]
                        tree.confirm_empty()?;
                        #[cfg(not(windows))]
                        anyhow::bail!(InternalFailure {
                            message: "Owned browser job unavailable",
                            translation_key: "msg.06ec33de34cef5b6"
                        });
                    }
                    Ok(())
                },
            )
        })();
        if let Err(error) = result {
            record("cache.guarded_cleanup", &error, true);
        }
        drop(self.tree.take());
        drop(self.bridge.take());
    }
    fn retain(mut self) {
        if let Some(data) = self.data.take() {
            let _ = data.keep();
        }
        drop(self.tree.take());
    }
}
impl Drop for RuntimeCleanup {
    fn drop(&mut self) {
        if let Some(data) = self.data.take() {
            let _ = data.keep();
        }
    }
}
impl Drop for BrowserRuntime {
    fn drop(&mut self) {
        if let Some(permit) = self.permit.take() {
            let data = self.data.take();
            let tree = self
                .tree
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            let cleanup = RuntimeCleanup {
                data,
                path: self.path.clone(),
                parent: self.parent.clone(),
                marker: self.marker.clone(),
                identity: self.identity,
                bridge: self.bridge.take(),
                tree,
                _permit: permit,
                uncertain_child: self.uncertain_child.load(Ordering::Acquire),
            };
            let queue = cleanup._permit.queue.clone();
            if let Err(error) = queue.try_send(Cleanup::Runtime(cleanup)) {
                match error {
                    mpsc::TrySendError::Full(value) | mpsc::TrySendError::Disconnected(value) => {
                        value
                    }
                }
                .retain_fail_closed();
            }
        }
    }
}
enum Cleanup {
    Child {
        child: std::process::Child,
        log: tempfile::NamedTempFile,
        runtime: Arc<BrowserRuntime>,
        _permit: CleanupPermit,
    },
    Runtime(RuntimeCleanup),
}
impl Cleanup {
    fn run(self) {
        match self {
            Self::Child {
                mut child,
                log,
                runtime,
                _permit,
            } => {
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut query_error = None;
                let mut kill_error = None;
                let mut confirmed = match child.try_wait() {
                    Ok(Some(_)) => true,
                    Ok(None) => false,
                    Err(error) => {
                        query_error = Some(error);
                        false
                    }
                };
                if !confirmed && query_error.is_none() {
                    #[cfg(unix)]
                    {
                        let pgid = child.id() as libc::pid_t;
                        if pgid > 1 {
                            unsafe {
                                let _ = libc::kill(-pgid, libc::SIGTERM);
                            }
                            let term_deadline = Instant::now() + Duration::from_millis(400);
                            while Instant::now() < term_deadline {
                                match child.try_wait() {
                                    Ok(Some(_)) => {
                                        confirmed = true;
                                        break;
                                    }
                                    Err(error) => {
                                        query_error = Some(error);
                                        break;
                                    }
                                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                                }
                            }
                            if !confirmed && query_error.is_none() {
                                unsafe {
                                    let _ = libc::kill(-pgid, libc::SIGKILL);
                                }
                            }
                        }
                    }
                    if !confirmed && query_error.is_none() {
                        kill_error = child.kill().err();
                        while Instant::now() < deadline {
                            match child.try_wait() {
                                Ok(Some(_)) => {
                                    confirmed = true;
                                    break;
                                }
                                Err(error) => {
                                    query_error = Some(error);
                                    break;
                                }
                                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                            }
                        }
                    }
                }
                if !confirmed || query_error.is_some() {
                    let error = query_error
                        .map(anyhow::Error::from)
                        .or_else(|| kill_error.map(anyhow::Error::from))
                        .unwrap_or_else(|| {
                            anyhow::anyhow!(InternalFailure {
                                message: "Browser child exit confirmation timed out",
                                translation_key: "msg.58dfeaec4220ef6c"
                            })
                        });
                    record("child.reap", &error, true);
                    runtime.uncertain_child.store(true, Ordering::Release);
                } else if let Some(error) = kill_error {
                    record("child.kill_confirmed_exit_race", &error.into(), false);
                }
                drop(log);
                drop(runtime);
            }
            Self::Runtime(cleanup) => cleanup.run(),
        }
    }
    fn retain_fail_closed(self) {
        record(
            "reaper.queue_unavailable",
            &anyhow::anyhow!(InternalFailure {
                message: "Bounded cleanup queue unavailable; cache retained",
                translation_key: "msg.67e22c87a7371456"
            }),
            true,
        );
        match self {
            Self::Runtime(cleanup) => cleanup.retain(),
            Self::Child {
                mut child,
                log,
                runtime,
                _permit,
            } => {
                let _ = child.kill();
                drop(child);
                drop(log);
                drop(runtime);
            }
        }
    }
}
pub(super) fn retire_child(
    child: std::process::Child,
    log: tempfile::NamedTempFile,
    runtime: Arc<BrowserRuntime>,
    permit: CleanupPermit,
) {
    permit.submit(|permit| Cleanup::Child {
        child,
        log,
        runtime,
        _permit: permit,
    });
}

pub(super) fn wait_for_cleanup(timeout: Duration) -> Result<()> {
    ensure!(
        timeout <= Duration::from_secs(30),
        crate::i18n::text("msg.bf0575cf78e48379")
    );
    let deadline = Instant::now() + timeout;
    while IN_FLIGHT.load(Ordering::Acquire) != 0 || WORKER_ACTIVE.load(Ordering::Acquire) != 0 {
        ensure!(
            Instant::now() < deadline,
            crate::i18n::text("msg.adec46a24948bed0")
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    if FAILURES.load(Ordering::Acquire) != 0 {
        if let Some(error) = FIRST_FAILURE.get() {
            anyhow::bail!(crate::tr_format!(
                "msg.06982afbd553e2d4",
                error.stage,
                error
                    .translation_key
                    .map(crate::i18n::text)
                    .unwrap_or(&error.message),
                error.os_error
            ));
        }
        anyhow::bail!(crate::i18n::text("msg.cc26f2ad8509df16"));
    }
    Ok(())
}



type CacheFileIdentity = (u64, u64, u64);
fn raw_io<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a std::io::Error> {
    fn visit<'a>(
        error: &'a (dyn std::error::Error + 'static),
        depth: usize,
    ) -> Option<&'a std::io::Error> {
        if depth > 16 {
            return None;
        }
        let own = error.downcast_ref::<std::io::Error>();
        if own.is_some_and(|io| io.raw_os_error().is_some()) {
            return own;
        }
        if let Some(inner) = own.and_then(std::io::Error::get_ref) {
            if let Some(found) = visit(inner, depth + 1) {
                return Some(found);
            }
        }
        if let Some(inner) = error.source() {
            if let Some(found) = visit(inner, depth + 1) {
                return Some(found);
            }
        }
        own
    }
    visit(error, 0)
}
fn cache_guard(path: &Path, directory: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(3).custom_flags(0x02000000 | 0x00200000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = libc::O_NOFOLLOW | if directory { libc::O_DIRECTORY } else { 0 };
        options.custom_flags(flags);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if cache_reparse(&metadata) || metadata.is_dir() != directory {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            InternalFailure {
                message: "Unexpected browser cache link or type",
                translation_key: "msg.ed9939388516ab1a",
            },
        ));
    }
    Ok(file)
}
fn cache_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return metadata.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
fn cache_identity(file: &std::fs::File) -> std::io::Result<CacheFileIdentity> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Ok((
            info.dwVolumeSerialNumber as u64,
            info.nFileIndexHigh as u64,
            info.nFileIndexLow as u64,
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        Ok((meta.dev(), meta.ino(), 0))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = file;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            InternalFailure {
                message: "Cache identity unsupported",
                translation_key: "msg.15c560becb99d37c",
            },
        ))
    }
}
fn cache_deadline(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            InternalFailure {
                message: "Browser cache cleanup deadline exceeded",
                translation_key: "msg.3cb81827b1e9f9b0",
            },
        )
        .into());
    }
    Ok(())
}
fn check_marker(root: &Path, expected: &[u8]) -> Result<std::fs::File> {
    let mut file = cache_guard(&root.join(MARKER), false)?;
    let mut bytes = Vec::new();
    use std::io::Read;
    file.by_ref()
        .take((expected.len() + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes == expected,
        InternalFailure {
            message: "Browser cache marker changed",
            translation_key: "msg.c021762b99095ffb"
        }
    );
    Ok(file)
}
fn remove_cache_children(
    directory: &Path,
    root: &Path,
    depth: usize,
    count: &mut usize,
    deadline: Instant,
) -> Result<()> {
    ensure!(
        depth < 64,
        InternalFailure {
            message: "Browser cache cleanup depth exceeded",
            translation_key: "msg.2fb0ac78a1ae513c"
        }
    );
    for entry in std::fs::read_dir(directory)? {
        cache_deadline(deadline)?;
        let entry = entry?;
        let path = entry.path();
        if directory == root && entry.file_name() == MARKER {
            continue;
        }
        *count += 1;
        ensure!(
            *count <= 100000,
            InternalFailure {
                message: "Browser cache cleanup entry bound exceeded",
                translation_key: "msg.e6f22ed39a54355f"
            }
        );
        ensure!(
            path.starts_with(root) && path != root,
            InternalFailure {
                message: "Browser cache entry escaped owned root",
                translation_key: "msg.58be7326cbc2eced"
            }
        );
        let metadata = std::fs::symlink_metadata(&path)?;
        ensure!(
            !cache_reparse(&metadata),
            InternalFailure {
                message: "Browser cache contains reparse entry; retained without traversal",
                translation_key: "msg.2ee3d453b4962d6a"
            }
        );
        if metadata.is_dir() {
            let guard = cache_guard(&path, true)?;
            remove_cache_children(&path, root, depth + 1, count, deadline)?;
            drop(guard);
            std::fs::remove_dir(&path)?;
        } else {
            ensure!(
                metadata.is_file(),
                InternalFailure {
                    message: "Unexpected browser cache entry type",
                    translation_key: "msg.197cdc72a8f39c0e"
                }
            );
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}
fn restore_cache_marker(root: &Path, identity: CacheFileIdentity, marker: &[u8]) -> Result<()> {
    let guard = cache_guard(root, true)?;
    ensure!(
        cache_identity(&guard)? == identity,
        InternalFailure {
            message: "Browser cache identity changed before marker recovery",
            translation_key: "msg.ffd9ba74fc2d5a86"
        }
    );
    if root.join(MARKER).try_exists()? {
        let _marker = check_marker(root, marker)?;
    } else {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(MARKER))?;
        file.write_all(marker)?;
        file.sync_all()?;
    }
    Ok(())
}
fn remove_owned_cache(
    path: &Path,
    parent: &Path,
    marker: &[u8],
    identity: CacheFileIdentity,
    timeout: Duration,
    confirm_empty: impl Fn() -> Result<()>,
) -> Result<()> {
    ensure!(
        timeout <= Duration::from_secs(5),
        InternalFailure {
            message: "Browser cache retry timeout exceeds bound",
            translation_key: "msg.a72461f607eeafe8"
        }
    );
    let deadline = Instant::now() + timeout;
    let mut count = 0;
    let mut last_transient = None;
    let mut ancestors = Vec::new();
    for ancestor in path
        .parent()
        .context(InternalFailure {
            message: "Missing cache parent",
            translation_key: "msg.8851cdf543a576a2",
        })?
        .ancestors()
    {
        ancestors.push(cache_guard(ancestor, true)?);
    }
    loop {
        if Instant::now() >= deadline {
            return Err(last_transient.unwrap_or_else(|| {
                anyhow::anyhow!(InternalFailure {
                    message: "Browser cache cleanup deadline exceeded",
                    translation_key: "msg.3cb81827b1e9f9b0"
                })
            }));
        }
        confirm_empty()?;
        let attempt = (|| -> Result<()> {
            cache_deadline(deadline)?;
            let root_guard = cache_guard(path, true)?;
            ensure!(
                cache_identity(&root_guard)? == identity
                    && path.canonicalize()? == path
                    && path
                        .parent()
                        .context(InternalFailure {
                            message: "Missing cache parent",
                            translation_key: "msg.8851cdf543a576a2"
                        })?
                        .canonicalize()?
                        == parent,
                InternalFailure {
                    message: "Browser cache identity changed",
                    translation_key: "msg.3765c22aebae136e"
                }
            );
            ensure!(
                path.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("qzartec-browser-private-")),
                InternalFailure {
                    message: "Unexpected browser cache name",
                    translation_key: "msg.2244f1f1419be143"
                }
            );
            let marker_guard = check_marker(path, marker)?;
            remove_cache_children(path, path, 0, &mut count, deadline)?;
            cache_deadline(deadline)?;
            ensure!(
                std::fs::read_dir(path)?.all(|entry| entry.is_ok_and(|e| e.file_name() == MARKER)),
                InternalFailure {
                    message: "Browser cache gained entries before final removal",
                    translation_key: "msg.760317e205116303"
                }
            );
            drop(marker_guard);
            std::fs::remove_file(path.join(MARKER))?;
            drop(root_guard);
            if let Err(error) = std::fs::remove_dir(path) {
                restore_cache_marker(path, identity, marker).context(InternalFailure {
                    message: "Browser marker recovery failed after empty-root removal",
                    translation_key: "msg.4dac79c2a2fb5bab",
                })?;
                return Err(error.into());
            }
            Ok(())
        })();
        match attempt {
            Ok(()) => return Ok(()),
            Err(error) => {
                if raw_io(error.as_ref())
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::TimedOut)
                {
                    return Err(last_transient.unwrap_or(error));
                }
                let retry = {
                    #[cfg(windows)]
                    {
                        matches!(
                            raw_io(error.as_ref()).and_then(std::io::Error::raw_os_error),
                            Some(32 | 33 | 145)
                        )
                    }
                    #[cfg(unix)]
                    {
                        matches!(
                            raw_io(error.as_ref()).and_then(std::io::Error::raw_os_error),
                            Some(libc::EBUSY | libc::ENOTEMPTY | libc::EAGAIN)
                        )
                    }
                    #[cfg(not(any(windows, unix)))]
                    {
                        false
                    }
                };
                if !retry || Instant::now() >= deadline {
                    return Err(error);
                }
                record("cache.retry_transient_io", &error, false);
                last_transient = Some(error);
                std::thread::sleep(
                    Duration::from_millis(50)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
        }
    }
}






