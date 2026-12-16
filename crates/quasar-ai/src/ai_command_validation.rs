use crate::ai_runtime::ResolvedSelection;
use anyhow::{bail, Result};
use std::{
    fs::{File, OpenOptions},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex, TryLockError,
    },
    time::{Duration, Instant},
};

const LOCK_NAMES: [&str; 3] = [
    "ai-catalog-v1.lock",
    "ai-connections-v2.lock",
    "ai-credentials-v2.lock",
];
const ACQUIRE_BUDGET: Duration = Duration::from_millis(750);
const TOTAL_BUDGET: Duration = Duration::from_secs(2);
const READY_TTL: Duration = Duration::from_millis(750);
const POLL: Duration = Duration::from_millis(5);
const MAX_WORKERS: usize = 16;
struct Capacity {
    active: AtomicUsize,
}
impl Capacity {
    const fn new() -> Self {
        Self {
            active: AtomicUsize::new(0),
        }
    }
    fn acquire(&'static self) -> Result<WorkerPermit> {
        let mut active = self.active.load(Ordering::Acquire);
        loop {
            if active >= MAX_WORKERS {
                bail!(crate::i18n::text("msg.43276c1a32265790"));
            }
            match self.active.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(WorkerPermit { capacity: self }),
                Err(actual) => active = actual,
            }
        }
    }
}
static WORKER_CAPACITY: Capacity = Capacity::new();
struct WorkerPermit {
    capacity: &'static Capacity,
}
impl Drop for WorkerPermit {
    fn drop(&mut self) {
        self.capacity.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Pending,
    Ready,
    Rejected(String),
    Consumed,
}
enum Phase {
    Pending,
    Ready(Instant),
    Rejected(&'static str),
    Consumed,
}
struct Shared {
    phase: Mutex<Phase>,
    changed: Condvar,
    cancelled: AtomicBool,
    finished: AtomicBool,
}
pub struct Job {
    shared: Arc<Shared>,
}
#[cfg_attr(not(test), allow(dead_code))]
impl Job {
    pub fn spawn(selection: ResolvedSelection) -> Result<Self> {
        let permit = WORKER_CAPACITY.acquire()?;
        let shared = Arc::new(Shared {
            phase: Mutex::new(Phase::Pending),
            changed: Condvar::new(),
            cancelled: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("qzartec-ai-command-check".into())
            .spawn(move || {
                let _permit = permit;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker_run(&selection, &worker)
                }));
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => reject(&worker, "msg.9db6e080c57fd03c"),
                    Err(_) => reject(&worker, "msg.18588a91991b3af3"),
                }
                worker.finished.store(true, Ordering::Release);
                worker.changed.notify_all();
            })
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3062b70d8da9a763")))?;
        Ok(Self { shared })
    }
    pub fn cancel(&self) {
        self.shared.cancelled.store(true, Ordering::Release);
        self.shared.changed.notify_all();
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn status(&self) -> Status {
        if self.shared.cancelled.load(Ordering::Acquire) {
            return Status::Rejected(crate::i18n::text("msg.9c9d7603f5c29a4f").into());
        }
        let phase = match self.shared.phase.try_lock() {
            Ok(phase) => phase,
            Err(TryLockError::WouldBlock) => return Status::Pending,
            Err(TryLockError::Poisoned(_)) => {
                self.cancel();
                return Status::Rejected(crate::i18n::text("msg.11df553f7d94c689").into());
            }
        };
        match &*phase {
            Phase::Pending => Status::Pending,
            Phase::Ready(expires) if Instant::now() < *expires => Status::Ready,
            Phase::Ready(_) => {
                self.shared.changed.notify_all();
                Status::Rejected(crate::i18n::text("msg.0fc94ce22a9de21f").into())
            }
            Phase::Rejected(message) => Status::Rejected(crate::i18n::text(message).to_owned()),
            Phase::Consumed => Status::Consumed,
        }
    }
    pub fn run_if_ready<T>(&self, action: impl FnOnce() -> T) -> Result<Option<T>> {
        let mut phase = match self.shared.phase.try_lock() {
            Ok(phase) => phase,
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Poisoned(_)) => {
                self.cancel();
                bail!(crate::i18n::text("msg.11df553f7d94c689"));
            }
        };
        if self.shared.cancelled.load(Ordering::Acquire) {
            bail!(crate::i18n::text("msg.9c9d7603f5c29a4f"));
        }
        match &*phase {
            Phase::Pending => return Ok(None),
            Phase::Rejected(message) => bail!("{}", crate::i18n::text(message)),
            Phase::Consumed => bail!(crate::i18n::text("msg.7b224386415d4fc5")),
            Phase::Ready(expires) if Instant::now() >= *expires => {
                *phase = Phase::Rejected("msg.0fc94ce22a9de21f");
                self.shared.changed.notify_all();
                bail!(crate::i18n::text("msg.0fc94ce22a9de21f"));
            }
            Phase::Ready(_) => {}
        }
        *phase = Phase::Consumed;
        self.shared.changed.notify_all();
        let result = action();
        drop(phase);
        self.shared.changed.notify_all();
        Ok(Some(result))
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}
fn reject(shared: &Shared, message: &'static str) {
    let mut phase = shared
        .phase
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !matches!(*phase, Phase::Consumed) {
        *phase = Phase::Rejected(message);
    }
    shared.changed.notify_all();
}
fn stopped(shared: &Shared, deadline: Instant) -> Result<()> {
    if shared.cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
        bail!(crate::ai_runtime::RuntimePhrase("msg.ac8ee2a78c1ace6a"));
    }
    Ok(())
}
fn open_locks() -> Result<Vec<File>> {
    LOCK_NAMES
        .iter()
        .map(|name| {
            let path = crate::storage::path(name)?;
            std::fs::create_dir_all(path.parent().ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.2482f091197bf5c8"))
            })?)?;
            Ok(OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?)
        })
        .collect()
}
fn contended(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
        || error
            .raw_os_error()
            .zip(fs2::lock_contended_error().raw_os_error())
            .is_some_and(|(actual, expected)| actual == expected)
}
fn acquire(shared: &Shared, deadline: Instant) -> Result<Vec<File>> {
    loop {
        stopped(shared, deadline)?;
        let locks = open_locks()?;
        let mut busy = false;
        for file in &locks {
            match fs2::FileExt::try_lock_shared(file) {
                Ok(()) => {}
                Err(error) if contended(&error) => {
                    busy = true;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        if !busy {
            return Ok(locks);
        }
        drop(locks);
        std::thread::sleep(POLL);
    }
}
fn worker_run(selection: &ResolvedSelection, shared: &Shared) -> Result<()> {
    let start = Instant::now();
    let total = start + TOTAL_BUDGET;
    let guards = acquire(shared, start + ACQUIRE_BUDGET)?;
    stopped(shared, total)?;
    crate::ai_runtime::validate_selection_for_command(selection)?;
    stopped(shared, total)?;
    let expires = (Instant::now() + READY_TTL).min(total);
    let mut phase = shared
        .phase
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    stopped(shared, total)?;
    *phase = Phase::Ready(expires);
    shared.changed.notify_all();
    loop {
        if matches!(*phase, Phase::Consumed | Phase::Rejected(_)) {
            break;
        }
        if shared.cancelled.load(Ordering::Acquire) {
            *phase = Phase::Rejected("msg.9c9d7603f5c29a4f");
            break;
        }
        match &*phase {
            Phase::Consumed | Phase::Rejected(_) => break,
            Phase::Ready(_) if Instant::now() >= expires => {
                *phase = Phase::Rejected("msg.0fc94ce22a9de21f");
                break;
            }
            _ => {}
        }
        let wait = expires.saturating_duration_since(Instant::now()).min(POLL);
        let (next, _) = shared
            .changed
            .wait_timeout(phase, wait)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        phase = next;
    }
    drop(phase);
    drop(guards);
    Ok(())
}


