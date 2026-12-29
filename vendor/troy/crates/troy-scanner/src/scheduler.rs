use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
use std::time::{Duration, Instant};

use rayon::prelude::*;
use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};
use troy_model::DriveMediaType;

use crate::engine::CancellationToken;
use crate::traits::DeviceProbe;

pub const NETWORK_DEFAULT_CONCURRENCY: usize = 6;
pub const NETWORK_MIN_CONCURRENCY: usize = 2;
pub const NETWORK_MAX_CONCURRENCY: usize = 6;
pub const NETWORK_STALL_THRESHOLD: Duration = Duration::from_millis(750);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermitOutcome {
    Success,
    Error,
    Abandoned,
}

pub struct NetworkThrottleController {
    min_concurrency: usize,
    max_concurrency: usize,
    stall_threshold: Duration,
    state: Mutex<ThrottleState>,
    cv: Condvar,
}

struct ThrottleState {
    limit: usize,
    in_flight: usize,
    clean_streak: u32,
}

impl Default for NetworkThrottleController {
    fn default() -> Self {
        Self::new(
            NETWORK_DEFAULT_CONCURRENCY,
            NETWORK_MIN_CONCURRENCY,
            NETWORK_MAX_CONCURRENCY,
            NETWORK_STALL_THRESHOLD,
        )
    }
}

impl NetworkThrottleController {
    #[must_use]
    pub fn new(
        initial: usize,
        min_concurrency: usize,
        max_concurrency: usize,
        stall_threshold: Duration,
    ) -> Self {
        let min_c = min_concurrency.max(1);
        let max_c = max_concurrency.max(min_c);
        let init = initial.clamp(min_c, max_c);
        Self {
            min_concurrency: min_c,
            max_concurrency: max_c,
            stall_threshold,
            state: Mutex::new(ThrottleState {
                limit: init,
                in_flight: 0,
                clean_streak: 0,
            }),
            cv: Condvar::new(),
        }
    }

    #[must_use]
    pub fn current_limit(&self) -> usize {
        lock_unpoisoned(&self.state).limit
    }

    pub fn record_stall_or_error(&self) {
        let mut st = lock_unpoisoned(&self.state);
        st.clean_streak = 0;
        st.limit = st.limit.saturating_sub(2).max(self.min_concurrency);
    }

    pub fn record_fast_success(&self) {
        let mut st = lock_unpoisoned(&self.state);
        st.clean_streak = st.clean_streak.saturating_add(1);
        if st.clean_streak >= 16 && st.limit < self.max_concurrency {
            st.limit += 1;
            st.clean_streak = 0;
            self.cv.notify_one();
        }
    }

    pub fn acquire(&self, is_stopping: impl Fn() -> bool) -> Option<NetworkPermit<'_>> {
        let mut st = lock_unpoisoned(&self.state);
        while st.in_flight >= st.limit {
            if is_stopping() {
                return None;
            }
            let (guard, _) = self
                .cv
                .wait_timeout(st, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
        }
        if is_stopping() {
            return None;
        }
        st.in_flight += 1;
        Some(NetworkPermit {
            ctrl: self,
            started: Instant::now(),
            released: false,
        })
    }

    fn release_inner(&self, elapsed: Duration, outcome: PermitOutcome) {
        let mut st = lock_unpoisoned(&self.state);
        st.in_flight = st.in_flight.saturating_sub(1);
        match outcome {
            PermitOutcome::Error => {
                st.clean_streak = 0;
                st.limit = st.limit.saturating_sub(2).max(self.min_concurrency);
            }
            PermitOutcome::Abandoned => {
                st.clean_streak = 0;
                if elapsed >= self.stall_threshold {
                    st.limit = st.limit.saturating_sub(1).max(self.min_concurrency);
                }
            }
            PermitOutcome::Success => {
                if elapsed >= self.stall_threshold {
                    st.clean_streak = 0;
                    st.limit = st.limit.saturating_sub(1).max(self.min_concurrency);
                } else {
                    st.clean_streak = st.clean_streak.saturating_add(1);
                    if st.clean_streak >= 16 && st.limit < self.max_concurrency {
                        st.limit += 1;
                        st.clean_streak = 0;
                    }
                }
            }
        }
        self.cv.notify_all();
    }
}

pub struct NetworkPermit<'a> {
    ctrl: &'a NetworkThrottleController,
    started: Instant,
    released: bool,
}

impl NetworkPermit<'_> {
    pub fn finish(mut self, had_error: bool) {
        self.released = true;
        let outcome = if had_error {
            PermitOutcome::Error
        } else {
            PermitOutcome::Success
        };
        self.ctrl.release_inner(self.started.elapsed(), outcome);
    }
}

impl Drop for NetworkPermit<'_> {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            self.ctrl
                .release_inner(self.started.elapsed(), PermitOutcome::Abandoned);
        }
    }
}

#[must_use]
pub fn network_host_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::ExtendedUnc {
            server_and_share_tail,
        }
        | WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => {
            if let Some(host) = server_and_share_tail
                .split(['\\', '/'])
                .find(|seg| !seg.is_empty())
            {
                return format!("unc:{}", host.to_ascii_lowercase());
            }
        }
        WindowsPathKind::ExtendedDrive { drive_letter, .. } => {
            return format!("drive:{}", (drive_letter as char).to_ascii_lowercase());
        }
        _ => {}
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("drive:{}", (bytes[0] as char).to_ascii_lowercase());
    }
    if let Some(scheme_pos) = raw.find("://") {
        let tail = &raw[scheme_pos + 3..];
        let host = tail.split(['/', '\\']).next().unwrap_or(tail);
        if !host.is_empty() {
            return format!("uri:{}", host.to_ascii_lowercase());
        }
    }
    raw.to_ascii_lowercase()
}

pub fn network_throttle_for_path(path: &Path) -> Arc<NetworkThrottleController> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<NetworkThrottleController>>>> =
        OnceLock::new();
    let key = network_host_key(path);
    let mut map = lock_unpoisoned(REGISTRY.get_or_init(|| Mutex::new(HashMap::new())));
    if map.len() >= 128 && !map.contains_key(&key) {
        map.retain(|_, v| Arc::strong_count(v) > 1);
    }
    map.entry(key)
        .or_insert_with(|| Arc::new(NetworkThrottleController::default()))
        .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanTask<T> {
    pub id: u64,
    pub path: PathBuf,
    pub payload: T,
}

#[derive(Debug)]
pub struct ScheduledPlan<T> {
    pub parallel_tasks: Vec<ScanTask<T>>,
    pub hdd_queues: BTreeMap<String, Vec<ScanTask<T>>>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ScanScheduler;

impl ScanScheduler {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub const fn is_sequential_media(media_type: DriveMediaType) -> bool {
        matches!(media_type, DriveMediaType::Hdd)
    }

    #[must_use]
    pub const fn is_network_media(media_type: DriveMediaType) -> bool {
        matches!(media_type, DriveMediaType::Network)
    }

    #[must_use]
    pub fn recommended_concurrency(media_type: DriveMediaType) -> usize {
        match media_type {
            DriveMediaType::Hdd => 1,
            DriveMediaType::Network => NETWORK_DEFAULT_CONCURRENCY,
            DriveMediaType::Ssd | DriveMediaType::Cloud | DriveMediaType::Unknown => {
                std::thread::available_parallelism()
                    .map(std::num::NonZeroUsize::get)
                    .unwrap_or(4)
                    .clamp(4, 16)
            }
        }
    }

    #[must_use]
    pub fn plan<T>(tasks: Vec<ScanTask<T>>, probe: &dyn DeviceProbe) -> ScheduledPlan<T> {
        let mut parallel_tasks = Vec::new();
        let mut hdd_queues: BTreeMap<String, Vec<ScanTask<T>>> = BTreeMap::new();

        for task in tasks {
            let media = probe.probe_media_type(&task.path);
            if Self::is_sequential_media(media) {
                let disk_id = probe.physical_disk_id(&task.path);
                hdd_queues.entry(disk_id).or_default().push(task);
            } else {
                parallel_tasks.push(task);
            }
        }

        ScheduledPlan {
            parallel_tasks,
            hdd_queues,
        }
    }

    pub fn execute<T, R, F>(
        tasks: Vec<ScanTask<T>>,
        probe: &dyn DeviceProbe,
        f: F,
    ) -> Vec<(u64, R)>
    where
        T: Send,
        R: Send,
        F: Fn(ScanTask<T>) -> R + Send + Sync,
    {
        let never_cancelled = CancellationToken::new();
        Self::execute_cancellable(tasks, probe, &never_cancelled, f)
    }

    pub fn execute_cancellable<T, R, F>(
        tasks: Vec<ScanTask<T>>,
        probe: &dyn DeviceProbe,
        cancel: &CancellationToken,
        f: F,
    ) -> Vec<(u64, R)>
    where
        T: Send,
        R: Send,
        F: Fn(ScanTask<T>) -> R + Send + Sync,
    {
        if cancel.is_stopping() {
            return Vec::new();
        }
        let plan = Self::plan(tasks, probe);
        let hdd_groups: Vec<Vec<ScanTask<T>>> = plan.hdd_queues.into_values().collect();
        let parallel_tasks = plan.parallel_tasks;

        let (mut par_results, hdd_results) = rayon::join(
            || {
                parallel_tasks
                    .into_par_iter()
                    .filter_map(|task| {
                        if cancel.is_stopping() {
                            return None;
                        }
                        let id = task.id;
                        Some((id, f(task)))
                    })
                    .collect::<Vec<_>>()
            },
            || {
                hdd_groups
                    .into_par_iter()
                    .flat_map(|queue| {
                        let mut out = Vec::with_capacity(queue.len());
                        for task in queue {
                            if cancel.is_stopping() {
                                break;
                            }
                            let id = task.id;
                            out.push((id, f(task)));
                        }
                        out
                    })
                    .collect::<Vec<_>>()
            },
        );

        par_results.extend(hdd_results);
        par_results
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::mock::MockDeviceProbe;

    #[test]
    fn plan_separates_ssd_and_groups_hdd_by_physical_disk_id() {
        let probe = MockDeviceProbe::new();
        probe.insert("C:/", DriveMediaType::Ssd, "PhysicalDrive0");
        probe.insert("D:/", DriveMediaType::Hdd, "PhysicalDrive1");
        probe.insert("E:/", DriveMediaType::Hdd, "PhysicalDrive1");
        probe.insert("F:/", DriveMediaType::Hdd, "PhysicalDrive2");

        let tasks = vec![
            ScanTask {
                id: 1,
                path: PathBuf::from("C:/Users"),
                payload: "c",
            },
            ScanTask {
                id: 2,
                path: PathBuf::from("D:/Movies"),
                payload: "d1",
            },
            ScanTask {
                id: 3,
                path: PathBuf::from("E:/Backups"),
                payload: "e1",
            },
            ScanTask {
                id: 4,
                path: PathBuf::from("F:/Archive"),
                payload: "f1",
            },
            ScanTask {
                id: 5,
                path: PathBuf::from("D:/Photos"),
                payload: "d2",
            },
        ];

        let plan = ScanScheduler::plan(tasks, &probe);
        assert_eq!(plan.parallel_tasks.len(), 1);
        assert_eq!(plan.parallel_tasks[0].id, 1);

        let disk1: Vec<u64> = plan.hdd_queues["PhysicalDrive1"]
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(disk1, vec![2, 3, 5]);

        let disk2: Vec<u64> = plan.hdd_queues["PhysicalDrive2"]
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(disk2, vec![4]);
    }

    #[test]
    fn execute_runs_same_hdd_strictly_fifo_with_max_concurrency_one() {
        let probe = MockDeviceProbe::new();
        probe.insert("/hdd", DriveMediaType::Hdd, "sda");
        probe.insert("/ssd", DriveMediaType::Ssd, "nvme0n1");

        let active_hdd = Arc::new(AtomicUsize::new(0));
        let max_hdd = Arc::new(AtomicUsize::new(0));
        let hdd_order = Arc::new(Mutex::new(Vec::new()));

        let tasks: Vec<ScanTask<&'static str>> = vec![
            ScanTask {
                id: 10,
                path: PathBuf::from("/hdd/a"),
                payload: "hdd-a",
            },
            ScanTask {
                id: 11,
                path: PathBuf::from("/ssd/x"),
                payload: "ssd-x",
            },
            ScanTask {
                id: 12,
                path: PathBuf::from("/hdd/b"),
                payload: "hdd-b",
            },
            ScanTask {
                id: 13,
                path: PathBuf::from("/hdd/c"),
                payload: "hdd-c",
            },
            ScanTask {
                id: 14,
                path: PathBuf::from("/ssd/y"),
                payload: "ssd-y",
            },
        ];

        let results = ScanScheduler::execute(tasks, &probe, |task| {
            if task.path.starts_with("/hdd") {
                let cur = active_hdd.fetch_add(1, Ordering::SeqCst) + 1;
                max_hdd.fetch_max(cur, Ordering::SeqCst);
                hdd_order.lock().expect("lock poisoned").push(task.id);
                thread::sleep(Duration::from_millis(10));
                active_hdd.fetch_sub(1, Ordering::SeqCst);
            }
            task.payload
        });

        assert_eq!(results.len(), 5);
        assert_eq!(max_hdd.load(Ordering::SeqCst), 1);
        assert_eq!(*hdd_order.lock().expect("lock poisoned"), vec![10, 12, 13]);
    }

    #[test]
    fn execute_cancellable_stops_remaining_tasks() {
        let probe = MockDeviceProbe::new();
        probe.insert("/hdd", DriveMediaType::Hdd, "sda");
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let tasks: Vec<ScanTask<u64>> = (1..=6)
            .map(|id| ScanTask {
                id,
                path: PathBuf::from(format!("/hdd/t{id}")),
                payload: id,
            })
            .collect();

        let results = ScanScheduler::execute_cancellable(tasks, &probe, &cancel, move |task| {
            if task.id == 2 {
                cancel_clone.cancel();
            }
            task.payload
        });
        assert_eq!(results.len(), 2);

        let already_cancelled = CancellationToken::new();
        already_cancelled.cancel();
        let empty = ScanScheduler::execute_cancellable(
            vec![ScanTask {
                id: 1,
                path: PathBuf::from("/ssd/a"),
                payload: 1,
            }],
            &probe,
            &already_cancelled,
            |t| t.payload,
        );
        assert!(empty.is_empty());
    }

    #[test]
    fn network_profile_concurrency_and_abandoned_drop_never_ramps_up() {
        assert!(ScanScheduler::is_network_media(DriveMediaType::Network));
        assert!(!ScanScheduler::is_network_media(DriveMediaType::Ssd));
        assert_eq!(ScanScheduler::recommended_concurrency(DriveMediaType::Hdd), 1);
        assert_eq!(
            ScanScheduler::recommended_concurrency(DriveMediaType::Network),
            NETWORK_DEFAULT_CONCURRENCY
        );
        assert!(ScanScheduler::recommended_concurrency(DriveMediaType::Ssd) >= 4);

        let ctrl = NetworkThrottleController::new(6, 2, 6, Duration::from_millis(50));
        assert_eq!(ctrl.current_limit(), 6);

        ctrl.record_stall_or_error();
        assert_eq!(ctrl.current_limit(), 4);
        ctrl.record_stall_or_error();
        assert_eq!(ctrl.current_limit(), 2);
        ctrl.record_stall_or_error();
        assert_eq!(ctrl.current_limit(), 2);

        for _ in 0..32 {
            let p = ctrl.acquire(|| false).expect("permit");
            drop(p);
        }
        assert_eq!(ctrl.current_limit(), 2);

        for _ in 0..16 {
            ctrl.record_fast_success();
        }
        assert_eq!(ctrl.current_limit(), 3);

        let permit = ctrl.acquire(|| false).expect("permit");
        permit.finish(true);
        assert_eq!(ctrl.current_limit(), 2);
        assert!(ctrl.acquire(|| true).is_none());

        {
            let _p1 = ctrl.acquire(|| false).expect("p1");
            let _p2 = ctrl.acquire(|| false).expect("p2");
            assert!(ctrl.acquire(|| true).is_none());
        }
        assert!(ctrl.acquire(|| false).is_some());
    }

    #[test]
    fn per_host_network_throttle_isolates_distinct_servers() {
        assert_eq!(
            network_host_key(Path::new(r"\\NAS1\media\movies")),
            "unc:nas1"
        );
        assert_eq!(
            network_host_key(Path::new(r"\\?\UNC\NAS1\docs")),
            "unc:nas1"
        );
        assert_eq!(
            network_host_key(Path::new(r"\\?\Z:\folder")),
            "drive:z"
        );
        assert_eq!(network_host_key(Path::new(r"Z:\folder")), "drive:z");
        assert_eq!(
            network_host_key(Path::new("s3://bucket-a/path")),
            "uri:bucket-a"
        );

        let c1 = network_throttle_for_path(Path::new(r"\\isolated-a\share"));
        let c1_same = network_throttle_for_path(Path::new(r"\\ISOLATED-A\other"));
        let c2 = network_throttle_for_path(Path::new(r"\\isolated-b\share"));
        assert!(Arc::ptr_eq(&c1, &c1_same));
        assert!(!Arc::ptr_eq(&c1, &c2));

        let _sched = ScanScheduler::new();
        let def_ctrl = NetworkThrottleController::default();
        assert_eq!(def_ctrl.current_limit(), NETWORK_DEFAULT_CONCURRENCY);
        let stall_ctrl = NetworkThrottleController::new(6, 2, 6, Duration::from_millis(1));
        {
            let _p = stall_ctrl.acquire(|| false).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(stall_ctrl.current_limit(), 5);
        {
            let p = stall_ctrl.acquire(|| false).unwrap();
            thread::sleep(Duration::from_millis(5));
            p.finish(false);
        }
        assert_eq!(stall_ctrl.current_limit(), 4);
    }
}
