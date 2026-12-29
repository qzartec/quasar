use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

fn rw_read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn rw_write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

use troy_model::DriveMediaType;

use crate::traits::{
    DeviceProbe, DirEntryMeta, FileIdentity, FsBackend, SameFsMatcher, ScanError, VolumeStats,
};

#[derive(Debug, Default)]
struct MockFsState {
    dirs: HashMap<PathBuf, Vec<DirEntryMeta>>,
    roots: HashMap<PathBuf, DirEntryMeta>,
    volume_stats: HashMap<PathBuf, VolumeStats>,
    default_volume_stats: VolumeStats,
    virtual_paths: HashSet<PathBuf>,
    same_fs_paths: HashSet<PathBuf>,
    same_fs_devs: HashSet<u64>,
    errors: HashMap<PathBuf, ScanError>,
    root_errors: HashMap<PathBuf, ScanError>,
    default_dev_id: Option<u64>,
    read_dir_calls: HashMap<PathBuf, usize>,
}

struct MockSameFsMatcher {
    allowed_paths: HashSet<PathBuf>,
    allowed_devs: HashSet<u64>,
}

impl SameFsMatcher for MockSameFsMatcher {
    fn is_same_fs_dir(&self, child_path: &Path, entry_dev: u64) -> bool {
        self.allowed_paths.contains(child_path) || self.allowed_devs.contains(&entry_dev)
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockFs {
    state: Arc<RwLock<MockFsState>>,
}

impl MockFs {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_default_dev_id(&self, dev_id: u64) {
        rw_write(&self.state).default_dev_id = Some(dev_id);
    }

    pub fn set_root(&self, meta: DirEntryMeta) {
        let mut st = rw_write(&self.state);
        let path = meta.path.clone();
        st.dirs.entry(path.clone()).or_default();
        st.roots.insert(path, meta);
    }

    pub fn add_dir(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut st = rw_write(&self.state);
        let dev_id = st.default_dev_id;
        let mut meta = DirEntryMeta::dir(name, path.clone());
        meta.dev_id = dev_id;
        st.dirs.entry(path.clone()).or_default();
        st.dirs
            .entry(parent.as_ref().to_path_buf())
            .or_default()
            .push(meta);
        path
    }

    pub fn add_entry(&self, parent: impl AsRef<Path>, entry: DirEntryMeta) {
        let mut st = rw_write(&self.state);
        if entry.is_dir && !entry.is_symlink && !entry.is_reparse_point {
            st.dirs.entry(entry.path.clone()).or_default();
        }
        st.dirs
            .entry(parent.as_ref().to_path_buf())
            .or_default()
            .push(entry);
    }

    pub fn add_file(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        allocated_bytes: u64,
        logical_bytes: u64,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let dev_id = rw_read(&self.state).default_dev_id;
        let mut entry = DirEntryMeta::file(name, path.clone(), allocated_bytes, logical_bytes);
        entry.dev_id = dev_id;
        self.add_entry(parent, entry);
        path
    }

    pub fn add_hardlink(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        allocated_bytes: u64,
        logical_bytes: u64,
        file_id: FileIdentity,
        nlink: u32,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::file(name, path.clone(), allocated_bytes, logical_bytes);
        entry.file_id = Some(file_id);
        entry.dev_id = Some(file_id.dev);
        entry.nlink = nlink;
        self.add_entry(parent, entry);
        path
    }

    pub fn add_symlink(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let entry = DirEntryMeta::symlink(name, path.clone());
        self.add_entry(parent, entry);
        path
    }

    pub fn add_reparse_dir(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::dir(name, path.clone());
        entry.is_reparse_point = true;
        self.add_entry(parent, entry);
        path
    }

    pub fn add_cloud_only_file(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        logical_bytes: u64,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::file(name, path.clone(), 0, logical_bytes);
        entry.is_cloud_only = true;
        self.add_entry(parent, entry);
        path
    }

    pub fn add_access_denied_dir(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::dir(name, path.clone());
        entry.access_denied = true;
        self.add_entry(parent, entry);
        self.inject_error(path.clone(), ScanError::AccessDenied { path: path.clone() });
        path
    }

    pub fn add_mount_point(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        other_dev_id: u64,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::dir(name, path.clone());
        entry.dev_id = Some(other_dev_id);
        self.add_entry(parent, entry);
        path
    }

    pub fn mark_virtual_fs(&self, path: impl Into<PathBuf>) {
        rw_write(&self.state).virtual_paths.insert(path.into());
    }

    pub fn mark_same_fs_path(&self, path: impl Into<PathBuf>) {
        rw_write(&self.state).same_fs_paths.insert(path.into());
    }

    pub fn mark_same_fs_dev(&self, dev_id: u64) {
        rw_write(&self.state).same_fs_devs.insert(dev_id);
    }

    pub fn inject_error(&self, path: impl Into<PathBuf>, error: ScanError) {
        rw_write(&self.state).errors.insert(path.into(), error);
    }

    pub fn inject_root_error(&self, path: impl Into<PathBuf>, error: ScanError) {
        rw_write(&self.state).root_errors.insert(path.into(), error);
    }

    pub fn replace_dir_entries(&self, dir: impl Into<PathBuf>, entries: Vec<DirEntryMeta>) {
        rw_write(&self.state).dirs.insert(dir.into(), entries);
    }

    pub fn set_volume_stats(&self, path: impl Into<PathBuf>, stats: VolumeStats) {
        rw_write(&self.state)
            .volume_stats
            .insert(path.into(), stats);
    }

    pub fn set_default_volume_stats(&self, stats: VolumeStats) {
        rw_write(&self.state).default_volume_stats = stats;
    }

    #[must_use]
    pub fn read_dir_call_count(&self, path: impl AsRef<Path>) -> usize {
        rw_read(&self.state)
            .read_dir_calls
            .get(path.as_ref())
            .copied()
            .unwrap_or(0)
    }
}

impl FsBackend for MockFs {
    fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
        let mut st = rw_write(&self.state);
        *st.read_dir_calls.entry(path.to_path_buf()).or_insert(0) += 1;
        if let Some(err) = st.errors.get(path) {
            return Err(err.clone());
        }
        st.dirs
            .get(path)
            .cloned()
            .ok_or_else(|| ScanError::NotFound {
                path: path.to_path_buf(),
            })
    }

    fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
        let st = rw_read(&self.state);
        if let Some(err) = st.root_errors.get(path) {
            return Err(err.clone());
        }
        if let Some(root) = st.roots.get(path) {
            return Ok(root.clone());
        }
        if st.dirs.contains_key(path) {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_str().unwrap_or("/"));
            let mut meta = DirEntryMeta::dir(name, path.to_path_buf());
            meta.dev_id = st.default_dev_id;
            return Ok(meta);
        }
        Err(ScanError::NotFound {
            path: path.to_path_buf(),
        })
    }

    fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError> {
        let st = rw_read(&self.state);
        Ok(st
            .volume_stats
            .get(path)
            .copied()
            .unwrap_or(st.default_volume_stats))
    }

    fn is_virtual_fs_path(&self, path: &Path) -> bool {
        let st = rw_read(&self.state);
        st.virtual_paths.iter().any(|vp| path.starts_with(vp))
    }

    fn same_fs_matcher(
        &self,
        _root_path: &Path,
        _root_dev_id: Option<u64>,
    ) -> Option<Box<dyn SameFsMatcher>> {
        let st = rw_read(&self.state);
        if st.same_fs_paths.is_empty() && st.same_fs_devs.is_empty() {
            return None;
        }
        Some(Box::new(MockSameFsMatcher {
            allowed_paths: st.same_fs_paths.clone(),
            allowed_devs: st.same_fs_devs.clone(),
        }))
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockDeviceProbe {
    mappings: Arc<RwLock<HashMap<PathBuf, (DriveMediaType, String)>>>,
}

impl MockDeviceProbe {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(
        &self,
        path: impl Into<PathBuf>,
        media_type: DriveMediaType,
        physical_disk_id: impl Into<String>,
    ) {
        rw_write(&self.mappings).insert(path.into(), (media_type, physical_disk_id.into()));
    }

    fn resolve(&self, path: &Path) -> Option<(DriveMediaType, String)> {
        let map = rw_read(&self.mappings);
        map.iter()
            .filter(|(prefix, _)| path.starts_with(prefix.as_path()))
            .max_by_key(|(prefix, _)| prefix.as_os_str().len())
            .map(|(_, val)| val.clone())
    }
}

impl DeviceProbe for MockDeviceProbe {
    fn probe_media_type(&self, path: &Path) -> DriveMediaType {
        self.resolve(path)
            .map_or(DriveMediaType::Unknown, |(kind, _)| kind)
    }

    fn physical_disk_id(&self, path: &Path) -> String {
        self.resolve(path)
            .map_or_else(|| "unknown".to_string(), |(_, id)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_fs_supports_all_entry_types_and_errors() {
        let fs = MockFs::new();
        fs.set_default_dev_id(10);
        let root = PathBuf::from("/root");
        let mut root_meta = DirEntryMeta::dir("root", &root);
        root_meta.dev_id = Some(10);
        fs.set_root(root_meta);

        let sub = fs.add_dir(&root, "sub");
        let f = fs.add_file(&sub, "a.bin", 4096, 3000);
        let hl = fs.add_hardlink(&root, "hl1", 4096, 4096, FileIdentity::new(10, 99), 2);
        let sym = fs.add_symlink(&root, "link");
        let rep = fs.add_reparse_dir(&root, "junc");
        let cloud = fs.add_cloud_only_file(&root, "cloud.pdf", 8192);
        let denied = fs.add_access_denied_dir(&root, "secret");
        let mnt = fs.add_mount_point(&root, "mnt", 20);
        fs.mark_virtual_fs("/proc");

        assert!(fs.stat_root(&root).is_ok());
        assert!(matches!(
            fs.stat_root(Path::new("/nope")),
            Err(ScanError::NotFound { .. })
        ));
        assert!(matches!(
            fs.read_dir(&denied),
            Err(ScanError::AccessDenied { .. })
        ));
        assert_eq!(fs.read_dir_call_count(&denied), 1);

        let entries = fs.read_dir(&root).unwrap();
        assert!(entries.iter().any(|e| e.path == hl && e.nlink == 2));
        assert!(entries.iter().any(|e| e.path == sym && e.is_symlink));
        assert!(entries.iter().any(|e| e.path == rep && e.is_reparse_point));
        assert!(entries.iter().any(|e| e.path == cloud && e.is_cloud_only));
        assert!(entries.iter().any(|e| e.path == mnt && e.dev_id == Some(20)));
        assert_eq!(fs.read_dir(&sub).unwrap()[0].path, f);

        assert!(fs.is_virtual_fs_path(Path::new("/proc/self")));
        assert!(!fs.is_virtual_fs_path(&root));

        let stats = VolumeStats {
            total_bytes: 1000,
            free_bytes: 400,
            used_bytes: 600,
            purgeable_bytes: 50,
            other_volumes_bytes: 10,
        };
        fs.set_volume_stats(&root, stats);
        assert_eq!(fs.volume_stats(&root).unwrap(), stats);
        fs.set_default_volume_stats(stats);
        assert_eq!(fs.volume_stats(Path::new("/other")).unwrap(), stats);

        fs.inject_root_error(
            &root,
            ScanError::DeviceDisconnected {
                path: root.clone(),
                message: "unplugged".to_string(),
            },
        );
        assert!(matches!(
            fs.stat_root(&root),
            Err(ScanError::DeviceDisconnected { .. })
        ));

        fs.replace_dir_entries(&sub, Vec::new());
        assert!(fs.read_dir(&sub).unwrap().is_empty());
    }

    #[test]
    fn mock_device_probe_longest_prefix_match() {
        let probe = MockDeviceProbe::new();
        probe.insert("/", DriveMediaType::Hdd, "sda");
        probe.insert("/fast", DriveMediaType::Ssd, "nvme0n1");

        assert_eq!(probe.probe_media_type(Path::new("/home/user")), DriveMediaType::Hdd);
        assert_eq!(probe.physical_disk_id(Path::new("/home/user")), "sda");
        assert_eq!(probe.probe_media_type(Path::new("/fast/data")), DriveMediaType::Ssd);
        assert_eq!(probe.physical_disk_id(Path::new("/fast/data")), "nvme0n1");
        assert_eq!(probe.probe_media_type(Path::new("Z:\\")), DriveMediaType::Unknown);
        assert_eq!(probe.physical_disk_id(Path::new("Z:\\")), "unknown");
    }
}
