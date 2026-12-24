//! Fast performance and resource budget checks for `troy-model` and `troy-scanner`.
//!
//! All tests are self-contained, use isolated `TempDir` fixtures, and are safe
//! to execute concurrently with `--test-threads 20`.

use std::fs;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use troy_model::{Node, NodeFlags, NodeId, ScanTree, SourceKind};
use troy_scanner::{scan, CancellationToken, OsDeviceProbe, OsFsBackend, ScanOptions};

#[test]
fn large_directory_chunks_preserve_children_hardlinks_and_cancellation() {
    use troy_model::{DriveMediaType, ScanStreamEvent};
    use troy_scanner::traits::{DirReadOptions, MetadataOrder};
    use troy_scanner::{FsBackend, MockDeviceProbe, ScanError};

    let tmp = TempDir::new().unwrap();
    let path = tmp.path();
    const ITEMS: u64 = 3200;
    for i in 0..ITEMS {
        let name = path.join(format!("item_{i:04}"));
        if i % 100 == 0 {
            fs::create_dir(&name).unwrap();
            fs::write(name.join("leaf"), b"abc").unwrap();
        } else {
            fs::write(name, b"abc").unwrap();
        }
    }
    fs::hard_link(path.join("item_0001"), path.join("zz_link")).unwrap();
    let opts = ScanOptions {
        include_hidden_space: false,
        progress_interval: Duration::ZERO,
        ..ScanOptions::default()
    };
    let mut allocated = None;
    for media in [DriveMediaType::Hdd, DriveMediaType::Ssd] {
        let probe = MockDeviceProbe::new();
        probe.insert(path, media, "test");
        let (tx, rx) = crossbeam_channel::unbounded();
        let result = scan(
            path,
            &OsFsBackend,
            &probe,
            &opts,
            &CancellationToken::new(),
            Some(&tx),
        )
        .unwrap();
        assert_eq!(
            (result.scanned_files, result.scanned_dirs),
            (ITEMS + 1, ITEMS / 100)
        );
        assert_eq!(
            result.tree.node(NodeId::ROOT).unwrap().logical_bytes,
            (ITEMS + 1) * 3
        );
        let bytes = result.tree.scanned_unique_bytes;
        assert_eq!(*allocated.get_or_insert(bytes), bytes);
        assert!(rx.try_iter().any(|event| matches!(event,
            ScanStreamEvent::Progress { progress, .. }
                if progress.current_path == path.to_string_lossy() && progress.scanned_files < 1100
        )));
    }

    // Force the inode-buffered path on Linux even if the test runs on an SSD.
    let read_options = DirReadOptions {
        order: MetadataOrder::Inode,
        ..DirReadOptions::default()
    };
    let err = OsFsBackend.read_dir_chunked(path, read_options, &mut |batch| {
        assert!(batch.entries.len() >= 512);
        Err(ScanError::Cancelled)
    });
    assert_eq!(err, Err(ScanError::Cancelled));
    assert_eq!(
        OsFsBackend.read_dir_batch(path).unwrap().entries.len(),
        ITEMS as usize + 1
    );
}

#[test]
fn tree_50k_nodes_build_and_recompute_within_budget() {
    const DIR_COUNT: usize = 50;
    const FILES_PER_DIR: usize = 999; // 1 root + 50 dirs + 49,950 files = 50,001 nodes

    let start = Instant::now();
    let mut tree = ScanTree::new("/perf-root", SourceKind::LocalVolume);

    let mut expected_bytes = 0u64;
    let mut expected_files = 0u32;

    for d in 0..DIR_COUNT {
        let dir_name = format!("dir_{d:02}");
        let dir_id = tree
            .add_child(NodeId::ROOT, &dir_name, NodeFlags::DIR, 0, 0)
            .expect("insert dir");

        for f in 0..FILES_PER_DIR {
            let file_name = format!("file_{f:04}.bin");
            let size = ((d * FILES_PER_DIR + f) % 4096 + 1) as u64;
            tree.add_child(dir_id, &file_name, NodeFlags::FILE, size, size)
                .expect("insert file");
            expected_bytes += size;
            expected_files += 1;
        }
    }

    tree.recompute_aggregates();
    let elapsed = start.elapsed();

    assert_eq!(tree.len(), 1 + DIR_COUNT + DIR_COUNT * FILES_PER_DIR);
    let root = tree.node(NodeId::ROOT).expect("root node");
    assert_eq!(root.allocated_bytes, expected_bytes);
    assert_eq!(root.logical_bytes, expected_bytes);
    assert_eq!(root.file_count, expected_files);
    assert_eq!(root.dir_count, DIR_COUNT as u32);

    // Budget: < 100 ms in optimized builds; allow extra headroom under
    // unoptimized / llvm-cov instrumented test runs while still catching
    // quadratic regressions.
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(500)
    } else {
        Duration::from_millis(100)
    };
    assert!(
        elapsed < budget,
        "50k-node build + recompute took {elapsed:?} (budget: {budget:?})"
    );
}

#[test]
fn memory_usage_projection_for_one_million_nodes_within_120_mb() {
    const SAMPLE_NODES: usize = 10_000;
    const TARGET_NODES: usize = 1_000_000;
    const BUDGET_BYTES: usize = 120 * 1024 * 1024;
    const HARD_CEILING_BYTES: usize = 150 * 1024 * 1024;

    let mut tree = ScanTree::new("/mem-root", SourceKind::LocalVolume);
    for i in 0..SAMPLE_NODES {
        // Realistic ~16-20 byte filenames.
        let name = format!("asset_{i:06}.dat");
        tree.add_child(NodeId::ROOT, &name, NodeFlags::FILE, 4096, 4096)
            .expect("insert sample node");
    }

    let sample_bytes = tree.memory_usage_bytes();
    let per_node_bytes = sample_bytes as f64 / tree.len() as f64;
    let projected_bytes = (per_node_bytes * TARGET_NODES as f64).ceil() as usize;

    assert!(
        std::mem::size_of::<Node>() <= 64,
        "Node struct size {} exceeds 64 bytes",
        std::mem::size_of::<Node>()
    );
    assert!(
        projected_bytes < HARD_CEILING_BYTES,
        "projected 1M nodes = {} MiB exceeds hard ceiling 150 MiB",
        projected_bytes / (1024 * 1024)
    );
    assert!(
        projected_bytes <= BUDGET_BYTES,
        "projected 1M nodes = {} MiB exceeds target budget 120 MiB",
        projected_bytes / (1024 * 1024)
    );
}

#[test]
fn os_scan_tempdir_1000_files_50_dirs_accuracy_and_speed() {
    const DIRS: usize = 50;
    const FILES_PER_DIR: usize = 20;
    const TOTAL_FILES: usize = DIRS * FILES_PER_DIR;

    let tmp = TempDir::new().expect("create tempdir");
    let mut expected_logical = 0u64;

    for d in 0..DIRS {
        let dir_path = tmp.path().join(format!("d_{d:02}"));
        fs::create_dir(&dir_path).expect("create subdir");
        for f in 0..FILES_PER_DIR {
            let payload_len = (d + f + 1) * 16;
            let payload = vec![0xA5u8; payload_len];
            fs::write(dir_path.join(format!("f_{f:02}.bin")), &payload).expect("write file");
            expected_logical += payload_len as u64;
        }
    }

    let backend = OsFsBackend;
    let probe = OsDeviceProbe;
    let opts = ScanOptions {
        include_hidden_space: false,
        ..ScanOptions::default()
    };
    let cancel = CancellationToken::new();

    let start = Instant::now();
    let result = scan(tmp.path(), &backend, &probe, &opts, &cancel, None).expect("scan tempdir");
    let elapsed = start.elapsed();

    assert_eq!(result.scanned_files, TOTAL_FILES as u64);
    assert_eq!(result.scanned_dirs, DIRS as u64);
    assert_eq!(result.access_denied_count, 0);

    let root = result.tree.node(NodeId::ROOT).expect("root node");
    assert_eq!(root.file_count, TOTAL_FILES as u32);
    assert_eq!(root.dir_count, DIRS as u32);
    assert_eq!(root.logical_bytes, expected_logical);
    assert!(
        root.allocated_bytes >= expected_logical,
        "allocated ({}) should be >= logical ({})",
        root.allocated_bytes,
        expected_logical
    );

    let budget = Duration::from_secs(2);
    assert!(
        elapsed < budget,
        "1000-file/50-dir scan took {elapsed:?} (budget: {budget:?})"
    );
}
