use std::collections::HashMap;
use std::path::PathBuf;

use troy_model::{DiskInfo, DriveMediaType, SourceKind};

pub trait VolumeMonitor: Send + Sync {
    fn list_volumes(&self) -> Vec<DiskInfo>;
}

#[derive(Debug, Clone, Default)]
pub struct MockVolumeMonitor {
    volumes: Vec<DiskInfo>,
}

impl MockVolumeMonitor {
    #[must_use]
    pub fn new(volumes: Vec<DiskInfo>) -> Self {
        Self { volumes }
    }
}

impl VolumeMonitor for MockVolumeMonitor {
    fn list_volumes(&self) -> Vec<DiskInfo> {
        self.volumes.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub mount_point: PathBuf,
    pub filesystem: String,
    pub source: String,
}

#[must_use]
pub fn parse_drive_strings_utf16(buf: &[u16]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut start = 0;
    for (idx, &unit) in buf.iter().enumerate() {
        if unit == 0 {
            if idx == start {
                break;
            }
            let s = String::from_utf16_lossy(&buf[start..idx]);
            out.push(PathBuf::from(s));
            start = idx + 1;
        }
    }
    out
}

#[must_use]
pub fn unescape_mountinfo_field(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            if let Ok(oct) = std::str::from_utf8(&bytes[i + 1..i + 4]) {
                if let Ok(val) = u8::from_str_radix(oct, 8) {
                    out.push(val);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[must_use]
pub fn is_real_filesystem(fs_type: &str) -> bool {
    !matches!(
        fs_type,
        "proc"
            | "sysfs"
            | "devtmpfs"
            | "devpts"
            | "tmpfs"
            | "cgroup"
            | "cgroup2"
            | "pstore"
            | "bpf"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "selinuxfs"
            | "configfs"
            | "fusectl"
            | "hugetlbfs"
            | "mqueue"
            | "autofs"
            | "rpc_pipefs"
            | "efivarfs"
            | "squashfs"
            | "overlay"
    )
}

#[must_use]
pub fn is_network_or_fuse_filesystem(fs_type: &str) -> bool {
    matches!(fs_type, "nfs" | "nfs4" | "cifs" | "smb3" | "sshfs")
        || fs_type.starts_with("fuse.")
}

#[must_use]
pub fn parse_mountinfo(contents: &str) -> Vec<MountEntry> {
    let mut entries = Vec::new();
    for line in contents.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let left_fields: Vec<&str> = left.split_whitespace().collect();
        let right_fields: Vec<&str> = right.split_whitespace().collect();
        if left_fields.len() < 5 || right_fields.len() < 2 {
            continue;
        }
        let fs_type = right_fields[0];
        if !is_real_filesystem(fs_type) {
            continue;
        }
        let mount_point = PathBuf::from(unescape_mountinfo_field(left_fields[4]));
        let source = unescape_mountinfo_field(right_fields[1]);
        entries.push(MountEntry {
            mount_point,
            filesystem: fs_type.to_string(),
            source,
        });
    }
    deduplicate_btrfs_mounts(entries)
}

#[must_use]
pub fn deduplicate_btrfs_mounts(entries: Vec<MountEntry>) -> Vec<MountEntry> {
    let mut best_btrfs_index: HashMap<String, usize> = HashMap::new();
    let mut keep = vec![true; entries.len()];

    for (idx, entry) in entries.iter().enumerate() {
        if entry.filesystem != "btrfs" {
            continue;
        }
        if let Some(&prev_idx) = best_btrfs_index.get(&entry.source) {
            let prev_len = entries[prev_idx].mount_point.as_os_str().len();
            let cur_len = entry.mount_point.as_os_str().len();
            if cur_len < prev_len {
                keep[prev_idx] = false;
                best_btrfs_index.insert(entry.source.clone(), idx);
            } else {
                keep[idx] = false;
            }
        } else {
            best_btrfs_index.insert(entry.source.clone(), idx);
        }
    }

    entries
        .into_iter()
        .enumerate()
        .filter_map(|(i, e)| keep[i].then_some(e))
        .collect()
}

#[must_use]
pub fn resolve_windows_system_drive_prefix(env_value: Option<&str>) -> String {
    let trimmed = env_value.map(str::trim).unwrap_or("");
    if trimmed.len() >= 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.as_bytes()[1] == b':' {
        trimmed[..2].to_ascii_lowercase()
    } else {
        "c:".to_string()
    }
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_disk_info(
    mount_path: PathBuf,
    label: String,
    filesystem: String,
    total_bytes: u64,
    available_bytes: u64,
    media_type: DriveMediaType,
    is_system: bool,
    is_removable: bool,
) -> DiskInfo {
    build_disk_info_with_total_free(
        mount_path,
        label,
        filesystem,
        total_bytes,
        available_bytes,
        available_bytes,
        media_type,
        is_system,
        is_removable,
    )
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_disk_info_with_total_free(
    mount_path: PathBuf,
    label: String,
    filesystem: String,
    total_bytes: u64,
    total_free_bytes: u64,
    available_bytes: u64,
    media_type: DriveMediaType,
    is_system: bool,
    is_removable: bool,
) -> DiskInfo {
    let used_bytes = total_bytes.saturating_sub(total_free_bytes);
    let id = mount_path.to_string_lossy().into_owned();
    let name = if label.trim().is_empty() {
        id.clone()
    } else {
        label
    };
    DiskInfo {
        id,
        name,
        mount_path,
        source_kind: SourceKind::LocalVolume,
        media_type,
        total_bytes,
        used_bytes,
        available_bytes,
        purgeable_bytes: 0,
        is_system,
        is_removable,
        is_starred: false,
        filesystem,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsVolumeMonitor;

impl VolumeMonitor for OsVolumeMonitor {
    fn list_volumes(&self) -> Vec<DiskInfo> {
        os_list_volumes()
    }
}

#[must_use]
pub const fn should_skip_drive_type(drive_type: u32) -> bool {
    matches!(drive_type, 0 | 1 | 4 | 5)
}

#[cfg(windows)]
fn os_list_volumes() -> Vec<DiskInfo> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use troy_scanner::{DeviceProbe, OsDeviceProbe};
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    };

    const DRIVE_REMOVABLE: u32 = 2;

    let mut buf = vec![0u16; 256];
    let mut len = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) };
    if len as usize >= buf.len() {
        buf.resize(len as usize + 1, 0);
        len = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) };
    }
    if len == 0 {
        return Vec::new();
    }
    let valid_len = (len as usize).min(buf.len());
    let roots = parse_drive_strings_utf16(&buf[..valid_len]);
    let probe = OsDeviceProbe;
    let sys_drive_env = std::env::var("SystemDrive").ok();
    let sys_drive = resolve_windows_system_drive_prefix(sys_drive_env.as_deref());

    let mut out = Vec::new();
    for root in roots {
        let mut wide: Vec<u16> = OsStr::new(&root).encode_wide().collect();
        wide.push(0);

        let drive_type = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if should_skip_drive_type(drive_type) {
            continue;
        }

        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        let space_ok = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
        };
        if space_ok == 0 || total == 0 {
            continue;
        }

        let mut vol_name = [0u16; 261];
        let mut fs_name = [0u16; 64];
        let info_ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                vol_name.as_mut_ptr(),
                vol_name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        };
        let label = if info_ok != 0 {
            utf16_nul_to_string(&vol_name)
        } else {
            String::new()
        };
        let filesystem = if info_ok != 0 {
            utf16_nul_to_string(&fs_name)
        } else {
            String::new()
        };

        let is_removable = drive_type == DRIVE_REMOVABLE;
        let media_type = probe.probe_media_type(&root);
        let root_lower = root.to_string_lossy().to_ascii_lowercase();
        let is_system = root_lower.starts_with(&sys_drive);

        out.push(build_disk_info_with_total_free(
            root,
            label,
            filesystem,
            total,
            total_free,
            free_avail,
            media_type,
            is_system,
            is_removable,
        ));
    }
    out
}

#[cfg(windows)]
fn utf16_nul_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(not(windows))]
fn statvfs_with_timeout(
    mount_point: &std::path::Path,
    timeout: std::time::Duration,
) -> Option<(u64, u64, u64)> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let path = mount_point.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("troy-statvfs".to_string())
        .spawn(move || {
            if let Ok(st) = rustix::fs::statvfs(&path) {
                let frsize = if st.f_frsize > 0 {
                    st.f_frsize
                } else {
                    st.f_bsize
                };
                let total = st.f_blocks.saturating_mul(frsize);
                let total_free = st.f_bfree.saturating_mul(frsize);
                let available = st.f_bavail.saturating_mul(frsize);
                let _ = tx.send((total, total_free, available));
            }
        });
    rx.recv_timeout(timeout).ok()
}

#[cfg(not(windows))]
fn os_list_volumes() -> Vec<DiskInfo> {
    use rustix::fs::statvfs;
    use troy_scanner::{DeviceProbe, OsDeviceProbe};

    let Ok(contents) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let probe = OsDeviceProbe;
    let mut out = Vec::new();
    for entry in parse_mountinfo(&contents) {
        let stats = if is_network_or_fuse_filesystem(&entry.filesystem) {
            statvfs_with_timeout(&entry.mount_point, std::time::Duration::from_millis(500))
        } else {
            statvfs(&entry.mount_point).ok().map(|st| {
                let frsize = if st.f_frsize > 0 {
                    st.f_frsize
                } else {
                    st.f_bsize
                };
                (
                    st.f_blocks.saturating_mul(frsize),
                    st.f_bfree.saturating_mul(frsize),
                    st.f_bavail.saturating_mul(frsize),
                )
            })
        };
        let Some((total, total_free, available)) = stats else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let is_system = entry.mount_point == std::path::Path::new("/");
        let media_type = probe.probe_media_type(&entry.mount_point);
        out.push(build_disk_info_with_total_free(
            entry.mount_point,
            String::new(),
            entry.filesystem,
            total,
            total_free,
            available,
            media_type,
            is_system,
            false,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_windows_drive_strings_handles_empty_and_multiple() {
        let empty = [0u16, 0u16];
        assert!(parse_drive_strings_utf16(&empty).is_empty());

        let mut buf: Vec<u16> = "C:\\\0D:\\\0J:\\\0\0".encode_utf16().collect();
        let parsed = parse_drive_strings_utf16(&buf);
        assert_eq!(
            parsed,
            vec![
                PathBuf::from(r"C:\"),
                PathBuf::from(r"D:\"),
                PathBuf::from(r"J:\"),
            ]
        );

        buf.pop();
        assert_eq!(parse_drive_strings_utf16(&buf).len(), 3);
    }

    #[test]
    fn parse_linux_mountinfo_filters_deduplicates_btrfs_and_unescapes() {
        let sample = "\
22 1 0:21 / /proc rw,nosuid - proc proc rw
23 1 0:22 / /sys rw,nosuid - sysfs sysfs rw
24 1 0:23 / /snap/core rw - squashfs /dev/loop0 ro
25 1 0:24 / /var/lib/docker/overlay2 rw - overlay overlay rw
35 1 259:2 / /home rw,relatime - btrfs /dev/nvme0n1p2 rw,subvol=/home
36 1 259:2 / / rw,relatime - btrfs /dev/nvme0n1p2 rw,subvol=/root
41 35 259:1 / /boot/efi rw - vfat /dev/nvme0n1p1 rw
42 35 8:1 / /mnt/My\\040Drive rw - ext4 /dev/sda1 rw
malformed line without separator
1 2 3 - btrfs
";
        let entries = parse_mountinfo(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].mount_point, PathBuf::from("/"));
        assert_eq!(entries[0].filesystem, "btrfs");
        assert_eq!(entries[1].mount_point, PathBuf::from("/boot/efi"));
        assert_eq!(entries[1].filesystem, "vfat");
        assert_eq!(entries[2].mount_point, PathBuf::from("/mnt/My Drive"));
        assert_eq!(entries[2].source, "/dev/sda1");

        assert!(is_network_or_fuse_filesystem("nfs4"));
        assert!(is_network_or_fuse_filesystem("cifs"));
        assert!(is_network_or_fuse_filesystem("fuse.sshfs"));
        assert!(!is_network_or_fuse_filesystem("ext4"));
    }

    #[test]
    fn unescape_mountinfo_handles_octal_and_literal() {
        assert_eq!(unescape_mountinfo_field("/a\\040b\\011c\\134d"), "/a b\tc\\d");
        assert_eq!(unescape_mountinfo_field("/plain\\zzz"), "/plain\\zzz");
        assert_eq!(unescape_mountinfo_field("/mnt/\\Папка\\0401"), "/mnt/\\Папка 1");
    }

    #[test]
    fn build_disk_info_uses_total_free_for_used_and_handles_system_drive_fallback() {
        let d = build_disk_info_with_total_free(
            PathBuf::from("/"),
            String::new(),
            "ext4".to_string(),
            1000,
            300,
            250,
            DriveMediaType::Ssd,
            true,
            false,
        );
        assert_eq!(d.used_bytes, 700);
        assert_eq!(d.available_bytes, 250);

        let d2 = build_disk_info(
            PathBuf::from(r"D:\"),
            String::new(),
            "NTFS".to_string(),
            1000,
            250,
            DriveMediaType::Hdd,
            false,
            false,
        );
        assert_eq!(d2.name, r"D:\");
        assert_eq!(d2.used_bytes, 750);

        assert_eq!(resolve_windows_system_drive_prefix(Some("")), "c:");
        assert_eq!(resolve_windows_system_drive_prefix(None), "c:");
        assert_eq!(resolve_windows_system_drive_prefix(Some("D:")), "d:");

        let mock = MockVolumeMonitor::new(vec![d.clone(), d2.clone()]);
        assert_eq!(mock.list_volumes(), vec![d, d2]);
    }

    #[test]
    fn should_skip_drive_type_filters_non_local_and_invalid() {
        assert!(should_skip_drive_type(0));
        assert!(should_skip_drive_type(1));
        assert!(should_skip_drive_type(4));
        assert!(should_skip_drive_type(5));
        assert!(!should_skip_drive_type(2));
        assert!(!should_skip_drive_type(3));
        assert!(!should_skip_drive_type(6));
    }

    #[test]
    fn os_volume_monitor_runs_on_host() {
        let start = std::time::Instant::now();
        let vols = OsVolumeMonitor.list_volumes();
        let elapsed = start.elapsed();
        assert!(!vols.is_empty(), "host should expose at least one volume");
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "list_volumes took {elapsed:?}, expected < 2s"
        );
    }
}
