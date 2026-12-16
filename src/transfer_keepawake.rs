use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(any(windows, target_os = "linux"))]
use std::sync::{mpsc, OnceLock};

static ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(any(windows, target_os = "linux"))]
#[allow(dead_code)]
enum KeepAwakeMsg {
    Sync(&'static str),
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}

#[cfg(windows)]
const ES_CONTINUOUS: u32 = 0x8000_0000;
#[cfg(windows)]
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

#[cfg(any(windows, target_os = "linux"))]
fn keepawake_sender() -> &'static mpsc::Sender<KeepAwakeMsg> {
    static SENDER: OnceLock<mpsc::Sender<KeepAwakeMsg>> = OnceLock::new();
    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<KeepAwakeMsg>();
        let _ = std::thread::Builder::new()
            .name("quasar-keepawake".to_owned())
            .spawn(move || run_keepawake_worker(rx));
        tx
    })
}

#[cfg(windows)]
fn run_keepawake_worker(rx: mpsc::Receiver<KeepAwakeMsg>) {
    let mut asserted = false;
    while rx.recv().is_ok() {
        let should_assert = ACTIVE_COUNT.load(Ordering::SeqCst) > 0;
        if should_assert && !asserted {
            // SAFETY: SetThreadExecutionState is a kernel32 API taking a u32 bitmask and returning the previous state.
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
            }
            asserted = true;
        } else if !should_assert && asserted {
            // SAFETY: SetThreadExecutionState is a kernel32 API taking a u32 bitmask and returning the previous state.
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
            asserted = false;
        }
    }
    if asserted {
        // SAFETY: SetThreadExecutionState is a kernel32 API taking a u32 bitmask and returning the previous state.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

#[cfg(target_os = "linux")]
fn run_keepawake_worker(rx: mpsc::Receiver<KeepAwakeMsg>) {
    use std::process::{Child, Command, Stdio};

    let mut inhibitor: Option<Child> = None;
    while let Ok(KeepAwakeMsg::Sync(reason)) = rx.recv() {
        let should_assert = ACTIVE_COUNT.load(Ordering::SeqCst) > 0;
        if let Some(child) = inhibitor.as_mut() {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                inhibitor = None;
            }
        }
        if should_assert && inhibitor.is_none() {
            let safe_reason = if reason.is_empty() {
                "SFTP transfer"
            } else {
                reason
            };
            if let Ok(child) = Command::new("systemd-inhibit")
                .args([
                    "--what=sleep",
                    "--mode=block",
                    "--who=QUASAR",
                    "--why",
                    safe_reason,
                    "cat",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                inhibitor = Some(child);
            }
        } else if !should_assert {
            if let Some(mut child) = inhibitor.take() {
                drop(child.stdin.take());
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    if let Some(mut child) = inhibitor.take() {
        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub struct KeepAwakeGuard {
    reason: &'static str,
    released: bool,
}

#[allow(dead_code)]
impl KeepAwakeGuard {
    pub fn acquire(reason: &'static str) -> Self {
        ACTIVE_COUNT.fetch_add(1, Ordering::SeqCst);
        #[cfg(any(windows, target_os = "linux"))]
        {
            let _ = keepawake_sender().send(KeepAwakeMsg::Sync(reason));
        }
        Self {
            reason,
            released: false,
        }
    }

    pub fn reason(&self) -> &'static str {
        self.reason
    }

    pub fn active_count() -> usize {
        ACTIVE_COUNT.load(Ordering::SeqCst)
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        let prev = ACTIVE_COUNT.fetch_sub(1, Ordering::SeqCst);
        debug_assert!(prev > 0);
        #[cfg(any(windows, target_os = "linux"))]
        {
            let _ = keepawake_sender().send(KeepAwakeMsg::Sync(self.reason));
        }
    }
}


