use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use nfsserve::{
    nfs::*,
    vfs::{DirEntry, NFSFileSystem, ReadDirResult, VFSCapabilities},
};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_HANDLES: usize = 16_384;

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FileIdentity {
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
impl FileIdentity {
    fn from_file(file: &File) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        Ok(Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FileIdentity {
    volume_serial: u32,
    file_index_high: u32,
    file_index_low: u32,
}

#[cfg(windows)]
impl FileIdentity {
    fn from_file(file: &File) -> std::io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            volume_serial: info.dwVolumeSerialNumber,
            file_index_high: info.nFileIndexHigh,
            file_index_low: info.nFileIndexLow,
        })
    }
}

struct Node {
    identity: FileIdentity,
    parent: u64,
    name: OsString,
}

struct Slot {
    generation: u32,
    node: Option<Node>,
}

struct Namespace {
    root: Dir,
    nodes: Vec<Slot>,
    free_slots: Vec<usize>,
    identities: HashMap<(u64, OsString), u64>,
}

fn encode_id(index: usize, generation: u32) -> u64 {
    ((generation as u64) << 32) | (index as u64)
}

fn decode_id(id: u64) -> Option<(usize, u32)> {
    let index = (id & 0xffff_ffff) as usize;
    let generation = (id >> 32) as u32;
    (index > 0).then_some((index, generation))
}

pub struct FileSystem {
    namespace: Mutex<Namespace>,
    writable: bool,
}

fn io_error(error: std::io::Error) -> nfsstat3 {
    use std::io::ErrorKind;
    #[cfg(unix)]
    match error.raw_os_error() {
        Some(libc::ENAMETOOLONG) => return nfsstat3::NFS3ERR_NAMETOOLONG,
        Some(libc::ELOOP) => return nfsstat3::NFS3ERR_INVAL,
        Some(libc::EPERM) => return nfsstat3::NFS3ERR_PERM,
        _ => {}
    }
    match error.kind() {
        ErrorKind::NotFound => nfsstat3::NFS3ERR_NOENT,
        ErrorKind::PermissionDenied => nfsstat3::NFS3ERR_ACCES,
        ErrorKind::AlreadyExists => nfsstat3::NFS3ERR_EXIST,
        ErrorKind::InvalidInput | ErrorKind::InvalidData => nfsstat3::NFS3ERR_INVAL,
        ErrorKind::NotADirectory => nfsstat3::NFS3ERR_NOTDIR,
        ErrorKind::IsADirectory => nfsstat3::NFS3ERR_ISDIR,
        ErrorKind::DirectoryNotEmpty => nfsstat3::NFS3ERR_NOTEMPTY,
        ErrorKind::StorageFull => nfsstat3::NFS3ERR_NOSPC,
        ErrorKind::Unsupported => nfsstat3::NFS3ERR_NOTSUPP,
        _ => nfsstat3::NFS3ERR_IO,
    }
}

fn filename(bytes: &[u8]) -> Result<OsString, nfsstat3> {
    if bytes.is_empty() || bytes.len() > 255 || bytes.iter().any(|b| matches!(b, 0 | b'/')) {
        return Err(nfsstat3::NFS3ERR_INVAL);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(bytes.to_vec()))
    }
    #[cfg(not(unix))]
    {
        let value = std::str::from_utf8(bytes).map_err(|_| nfsstat3::NFS3ERR_INVAL)?;
        let stem = value.split('.').next().unwrap_or("").to_ascii_uppercase();
        if value.contains([':', '\\'])
            || value.ends_with([' ', '.']) && !matches!(value, "." | "..")
            || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return Err(nfsstat3::NFS3ERR_INVAL);
        }
        Ok(OsString::from(value))
    }
}

fn wire_name(name: &std::ffi::OsStr) -> Result<Vec<u8>, nfsstat3> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(name.as_bytes().to_vec())
    }
    #[cfg(not(unix))]
    {
        name.to_str()
            .map(|name| name.as_bytes().to_vec())
            .ok_or(nfsstat3::NFS3ERR_INVAL)
    }
}

fn mutable_name(name: &filename3) -> Result<OsString, nfsstat3> {
    let result = filename(name.as_ref())?;
    if result == "." || result == ".." {
        return Err(nfsstat3::NFS3ERR_INVAL);
    }
    Ok(result)
}

fn link_target(bytes: &[u8]) -> Result<PathBuf, nfsstat3> {
    if bytes.is_empty() || bytes.len() > 65_536 || bytes.contains(&0) {
        return Err(nfsstat3::NFS3ERR_INVAL);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
    }
    #[cfg(not(unix))]
    {
        let text = std::str::from_utf8(bytes).map_err(|_| nfsstat3::NFS3ERR_INVAL)?;
        let path = PathBuf::from(text);
        if text.contains('\\')
            || path.components().any(|part| {
                !matches!(
                    part,
                    std::path::Component::Normal(_)
                        | std::path::Component::CurDir
                        | std::path::Component::ParentDir
                )
            })
        {
            return Err(nfsstat3::NFS3ERR_INVAL);
        }
        for component in text.split('/').filter(|part| !part.is_empty()) {
            filename(component.as_bytes())?;
        }
        Ok(path)
    }
}

fn regular_options(options: &mut OpenOptions) {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    options.follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
}

fn nfs_time(time: SystemTime) -> nfstime3 {
    let time = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    nfstime3 {
        seconds: time.as_secs().min(u32::MAX as u64) as u32,
        nseconds: time.subsec_nanos(),
    }
}

fn attributes(file: &File, id: u64, writable: bool) -> Result<fattr3, nfsstat3> {
    let metadata = file.metadata().map_err(io_error)?;
    let mut attr = fattr3 {
        fileid: id,
        fsid: 1,
        ftype: if metadata.file_type().is_symlink() {
            ftype3::NF3LNK
        } else if metadata.is_dir() {
            ftype3::NF3DIR
        } else {
            ftype3::NF3REG
        },
        mode: if metadata.file_type().is_symlink() {
            0o777
        } else if metadata.is_dir() {
            0o755
        } else {
            0o644
        },
        nlink: 1,
        size: metadata.len(),
        used: metadata.len(),
        atime: nfs_time(metadata.accessed().unwrap_or(UNIX_EPOCH)),
        mtime: nfs_time(metadata.modified().unwrap_or(UNIX_EPOCH)),
        ctime: nfs_time(
            metadata
                .created()
                .or_else(|_| metadata.modified())
                .unwrap_or(UNIX_EPOCH),
        ),
        ..Default::default()
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        attr.mode = metadata.mode() & 0o7777;
        attr.uid = metadata.uid();
        attr.gid = metadata.gid();
        attr.nlink = metadata.nlink().min(u32::MAX as u64) as u32;
        attr.used = metadata.blocks().saturating_mul(512);
        attr.ctime = nfstime3 {
            seconds: metadata.ctime().clamp(0, u32::MAX as i64) as u32,
            nseconds: metadata.ctime_nsec().clamp(0, 999_999_999) as u32,
        };
    }
    if !writable || metadata.permissions().readonly() {
        attr.mode &= !0o222;
    }
    Ok(attr)
}

impl Namespace {
    fn reserve_entry(&self, parent: u64, name: &OsString) -> Result<(), nfsstat3> {
        if self.free_slots.is_empty()
            && self.nodes.len() >= MAX_HANDLES
            && !self.identities.contains_key(&(parent, name.clone()))
        {
            Err(nfsstat3::NFS3ERR_NOSPC)
        } else {
            Ok(())
        }
    }

    fn node(&self, id: u64) -> Result<&Node, nfsstat3> {
        let (index, generation) = decode_id(id).ok_or(nfsstat3::NFS3ERR_STALE)?;
        let slot = self.nodes.get(index).ok_or(nfsstat3::NFS3ERR_STALE)?;
        if slot.generation != generation {
            return Err(nfsstat3::NFS3ERR_STALE);
        }
        slot.node.as_ref().ok_or(nfsstat3::NFS3ERR_STALE)
    }

    fn release_slot(&mut self, id: u64) {
        if let Some((index, generation)) = decode_id(id) {
            if index > 1 {
                if let Some(slot) = self.nodes.get_mut(index) {
                    if slot.generation == generation && slot.node.is_some() {
                        slot.node = None;
                        slot.generation = slot.generation.wrapping_add(1);
                        self.free_slots.push(index);
                    }
                }
            }
        }
    }

    fn open_child_in_dir(dir: &Dir, name: &OsString) -> Result<File, nfsstat3> {
        let metadata = dir.symlink_metadata(name).map_err(io_error)?;
        if metadata.file_type().is_symlink() {
            let file = crate::nfs_links::open(dir, name).map_err(io_error)?;
            if !file.metadata().map_err(io_error)?.file_type().is_symlink() {
                return Err(nfsstat3::NFS3ERR_STALE);
            }
            Ok(file)
        } else if metadata.is_dir() {
            Ok(dir.open_dir(name).map_err(io_error)?.into_std_file())
        } else if metadata.is_file() {
            let mut options = OpenOptions::new();
            options.read(true);
            regular_options(&mut options);
            Ok(dir.open_with(name, &options).map_err(io_error)?.into_std())
        } else {
            Err(nfsstat3::NFS3ERR_NOTSUPP)
        }
    }

    fn directory(&self, id: u64) -> Result<Dir, nfsstat3> {
        if id == 1 {
            return self.root.try_clone().map_err(io_error);
        }
        let target = self.node(id)?;
        let mut chain = Vec::new();
        let mut current = id;
        for _ in 0..MAX_HANDLES {
            if current == 1 {
                break;
            }
            let node = self.node(current)?;
            chain.push(&node.name);
            if node.parent == current {
                return Err(nfsstat3::NFS3ERR_STALE);
            }
            current = node.parent;
        }
        if current != 1 {
            return Err(nfsstat3::NFS3ERR_STALE);
        }
        let mut dir = self.root.try_clone().map_err(io_error)?;
        for component in chain.into_iter().rev() {
            let metadata = dir.symlink_metadata(component).map_err(io_error)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(nfsstat3::NFS3ERR_NOTDIR);
            }
            dir = dir.open_dir(component).map_err(io_error)?;
        }
        let check = dir.try_clone().map_err(io_error)?.into_std_file();
        if FileIdentity::from_file(&check).map_err(io_error)? != target.identity {
            return Err(nfsstat3::NFS3ERR_STALE);
        }
        Ok(dir)
    }

    fn open_node(&self, id: u64) -> Result<File, nfsstat3> {
        if id == 1 {
            return Ok(self.root.try_clone().map_err(io_error)?.into_std_file());
        }
        let node = self.node(id)?;
        let parent = self.directory(node.parent)?;
        let file = Self::open_child_in_dir(&parent, &node.name)?;
        if FileIdentity::from_file(&file).map_err(io_error)? != node.identity {
            return Err(nfsstat3::NFS3ERR_STALE);
        }
        Ok(file)
    }

    fn open_child(&self, parent: u64, name: &OsString) -> Result<File, nfsstat3> {
        let dir = self.directory(parent)?;
        Self::open_child_in_dir(&dir, name)
    }

    fn register(&mut self, parent: u64, name: OsString, file: &File) -> Result<u64, nfsstat3> {
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_file() && !metadata.is_dir() && !metadata.file_type().is_symlink() {
            return Err(nfsstat3::NFS3ERR_NOTSUPP);
        }
        let identity = FileIdentity::from_file(file).map_err(io_error)?;
        let key = (parent, name.clone());
        if let Some(id) = self.identities.get(&key).copied() {
            if self.node(id).is_ok_and(|node| node.identity == identity) {
                return Ok(id);
            }
            self.release_slot(id);
            self.identities.remove(&key);
        }
        let id = if let Some(index) = self.free_slots.pop() {
            let slot = &mut self.nodes[index];
            slot.node = Some(Node {
                identity,
                parent,
                name,
            });
            encode_id(index, slot.generation)
        } else {
            if self.nodes.len() >= MAX_HANDLES {
                return Err(nfsstat3::NFS3ERR_NOSPC);
            }
            let index = self.nodes.len();
            self.nodes.push(Slot {
                generation: 0,
                node: Some(Node {
                    identity,
                    parent,
                    name,
                }),
            });
            encode_id(index, 0)
        };
        self.identities.insert(key, id);
        Ok(id)
    }

    fn invalidate(&mut self, parent: u64, name: &OsString) {
        if let Some(id) = self.identities.remove(&(parent, name.clone())) {
            self.release_slot(id);
        }
    }

    fn writable_file(&self, id: u64) -> Result<File, nfsstat3> {
        let node = self.node(id)?;
        let parent = self.directory(node.parent)?;
        let metadata = parent.symlink_metadata(&node.name).map_err(io_error)?;
        if metadata.is_dir() {
            return Err(nfsstat3::NFS3ERR_ISDIR);
        }
        if !metadata.is_file() {
            return Err(nfsstat3::NFS3ERR_INVAL);
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        regular_options(&mut options);
        let file = parent
            .open_with(&node.name, &options)
            .map_err(io_error)?
            .into_std();
        let candidate = FileIdentity::from_file(&file).map_err(io_error)?;
        if candidate != node.identity {
            return Err(nfsstat3::NFS3ERR_STALE);
        }
        Ok(file)
    }

    #[cfg(windows)]
    fn attribute_file(&self, id: u64) -> Result<File, nfsstat3> {
        use cap_std::fs::OpenOptionsExt;
        let node = self.node(id)?;
        let mut options = OpenOptions::new();
        options
            .access_mode(0x80 | 0x100)
            .custom_flags(0x0200_0000 | 0x0020_0000);
        let file = self
            .directory(node.parent)?
            .open_with(&node.name, &options)
            .map_err(io_error)?
            .into_std();
        let candidate = FileIdentity::from_file(&file).map_err(io_error)?;
        if candidate != node.identity {
            return Err(nfsstat3::NFS3ERR_STALE);
        }
        Ok(file)
    }
}

impl FileSystem {
    pub fn new(root: &Path, writable: bool) -> anyhow::Result<Self> {
        let root_dir = Dir::open_ambient_dir(root, ambient_authority())?;
        let root_file = root_dir.try_clone()?.into_std_file();
        let identity = FileIdentity::from_file(&root_file)?;
        drop(root_file);
        let mut identities = HashMap::new();
        identities.insert((1, OsString::from(".")), 1);
        Ok(Self {
            namespace: Mutex::new(Namespace {
                root: root_dir,
                nodes: vec![
                    Slot {
                        generation: 0,
                        node: None,
                    },
                    Slot {
                        generation: 0,
                        node: Some(Node {
                            identity,
                            parent: 1,
                            name: OsString::from("."),
                        }),
                    },
                ],
                free_slots: Vec::new(),
                identities,
            }),
            writable,
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Namespace>, nfsstat3> {
        self.namespace
            .lock()
            .map_err(|_| nfsstat3::NFS3ERR_SERVERFAULT)
    }

    fn allow_write(&self) -> Result<(), nfsstat3> {
        if self.writable {
            Ok(())
        } else {
            Err(nfsstat3::NFS3ERR_ROFS)
        }
    }

    fn apply_attr(&self, ns: &Namespace, id: u64, attr: sattr3) -> Result<fattr3, nfsstat3> {
        #[cfg(not(windows))]
        let handle = ns.open_node(id)?;
        #[cfg(windows)]
        let handle = ns.attribute_file(id)?;
        let file = &handle;
        let metadata = file.metadata().map_err(io_error)?;
        let symlink = metadata.file_type().is_symlink();
        if symlink
            && (!matches!(attr.size, set_size3::Void)
                || matches!(attr.mode, set_mode3::mode(mode) if mode & 0o777 != 0o777))
        {
            return Err(nfsstat3::NFS3ERR_NOTSUPP);
        }
        let current = attributes(file, id, self.writable)?;
        if matches!(attr.uid, set_uid3::uid(uid) if uid != current.uid)
            || matches!(attr.gid, set_gid3::gid(gid) if gid != current.gid)
        {
            return Err(nfsstat3::NFS3ERR_PERM);
        }
        if let set_size3::size(size) = attr.size {
            if metadata.is_dir() {
                return Err(nfsstat3::NFS3ERR_ISDIR);
            }
            ns.writable_file(id)?.set_len(size).map_err(io_error)?;
        }
        let time = |time: nfstime3| -> Result<filetime::FileTime, nfsstat3> {
            if time.nseconds >= 1_000_000_000 {
                return Err(nfsstat3::NFS3ERR_INVAL);
            }
            Ok(filetime::FileTime::from_unix_time(
                time.seconds as i64,
                time.nseconds,
            ))
        };
        let atime = match attr.atime {
            set_atime::DONT_CHANGE => None,
            set_atime::SET_TO_SERVER_TIME => Some(filetime::FileTime::now()),
            set_atime::SET_TO_CLIENT_TIME(value) => Some(time(value)?),
        };
        let mtime = match attr.mtime {
            set_mtime::DONT_CHANGE => None,
            set_mtime::SET_TO_SERVER_TIME => Some(filetime::FileTime::now()),
            set_mtime::SET_TO_CLIENT_TIME(value) => Some(time(value)?),
        };
        if atime.is_some() || mtime.is_some() {
            if symlink {
                crate::nfs_links::set_times(file, atime, mtime).map_err(io_error)?;
            } else {
                filetime::set_file_handle_times(file, atime, mtime).map_err(io_error)?;
            }
        }
        if let set_mode3::mode(mode) = attr.mode {
            if !symlink {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))
                        .map_err(io_error)?;
                }
                #[cfg(not(unix))]
                {
                    let mut permissions = metadata.permissions();
                    permissions.set_readonly(mode & 0o222 == 0);
                    file.set_permissions(permissions).map_err(io_error)?;
                }
            }
        }
        attributes(file, id, self.writable)
    }
}

#[async_trait::async_trait]
impl NFSFileSystem for FileSystem {
    fn capabilities(&self) -> VFSCapabilities {
        if self.writable {
            VFSCapabilities::ReadWrite
        } else {
            VFSCapabilities::ReadOnly
        }
    }
    fn root_dir(&self) -> u64 {
        1
    }

    async fn lookup(&self, dirid: u64, name: &filename3) -> Result<u64, nfsstat3> {
        let name = filename(name.as_ref())?;
        let mut ns = self.lock()?;
        ns.directory(dirid)?;
        if name == "." {
            return Ok(dirid);
        }
        if name == ".." {
            return Ok(ns.node(dirid)?.parent);
        }
        let file = ns.open_child(dirid, &name)?;
        ns.register(dirid, name, &file)
    }

    async fn getattr(&self, id: u64) -> Result<fattr3, nfsstat3> {
        let file = self.lock()?.open_node(id)?;
        attributes(&file, id, self.writable)
    }

    async fn setattr(&self, id: u64, attr: sattr3) -> Result<fattr3, nfsstat3> {
        self.allow_write()?;
        let namespace = self.lock()?;
        self.apply_attr(&namespace, id, attr)
    }

    async fn read(&self, id: u64, offset: u64, count: u32) -> Result<(Vec<u8>, bool), nfsstat3> {
        let mut file = self.lock()?.open_node(id)?;
        tokio::task::spawn_blocking(move || {
            let meta = file.metadata().map_err(io_error)?;
            if meta.is_dir() {
                return Err(nfsstat3::NFS3ERR_ISDIR);
            }
            if !meta.is_file() {
                return Err(nfsstat3::NFS3ERR_INVAL);
            }
            file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            let mut data = vec![0; count.min(1024 * 1024) as usize];
            let mut read = 0;
            while read < data.len() {
                let size = file.read(&mut data[read..]).map_err(io_error)?;
                if size == 0 {
                    break;
                }
                read += size;
            }
            data.truncate(read);
            Ok((data, offset.saturating_add(read as u64) >= meta.len()))
        })
        .await
        .map_err(|_| nfsstat3::NFS3ERR_IO)?
    }

    async fn write(&self, id: u64, offset: u64, data: &[u8]) -> Result<fattr3, nfsstat3> {
        self.allow_write()?;
        if data.len() > 1024 * 1024 || offset.checked_add(data.len() as u64).is_none() {
            return Err(nfsstat3::NFS3ERR_INVAL);
        }
        let mut file = self.lock()?.writable_file(id)?;
        let payload = data.to_vec();
        let writable = self.writable;
        tokio::task::spawn_blocking(move || {
            file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            file.write_all(&payload).map_err(io_error)?;
            attributes(&file, id, writable)
        })
        .await
        .map_err(|_| nfsstat3::NFS3ERR_IO)?
    }

    async fn create(
        &self,
        dirid: u64,
        name: &filename3,
        attr: sattr3,
    ) -> Result<(u64, fattr3), nfsstat3> {
        self.allow_write()?;
        let name = mutable_name(name)?;
        let mut ns = self.lock()?;
        ns.reserve_entry(dirid, &name)?;
        let directory = ns.directory(dirid)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        regular_options(&mut options);
        let file = directory
            .open_with(&name, &options)
            .map_err(io_error)?
            .into_std();
        if !file.metadata().map_err(io_error)?.is_file() {
            return Err(nfsstat3::NFS3ERR_INVAL);
        }
        let id = ns.register(dirid, name, &file)?;
        drop(file);
        Ok((id, self.apply_attr(&ns, id, attr)?))
    }

    async fn create_exclusive(&self, dirid: u64, name: &filename3) -> Result<u64, nfsstat3> {
        self.allow_write()?;
        let name = mutable_name(name)?;
        let mut ns = self.lock()?;
        ns.reserve_entry(dirid, &name)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        regular_options(&mut options);
        let file = ns
            .directory(dirid)?
            .open_with(&name, &options)
            .map_err(io_error)?
            .into_std();
        ns.register(dirid, name, &file)
    }

    async fn mkdir(&self, dirid: u64, name: &filename3) -> Result<(u64, fattr3), nfsstat3> {
        self.allow_write()?;
        let name = mutable_name(name)?;
        let mut ns = self.lock()?;
        ns.reserve_entry(dirid, &name)?;
        let directory = ns.directory(dirid)?;
        directory.create_dir(&name).map_err(io_error)?;
        let file = directory.open_dir(&name).map_err(io_error)?.into_std_file();
        let id = ns.register(dirid, name, &file)?;
        Ok((id, attributes(&file, id, self.writable)?))
    }

    async fn remove(&self, dirid: u64, name: &filename3) -> Result<(), nfsstat3> {
        self.allow_write()?;
        let name = mutable_name(name)?;
        let mut ns = self.lock()?;
        let directory = ns.directory(dirid)?;
        let file = ns.open_child(dirid, &name)?;
        let metadata = file.metadata().map_err(io_error)?;
        let is_dir = metadata.is_dir();
        #[cfg(windows)]
        let is_dir = {
            use std::os::windows::fs::FileTypeExt;
            is_dir || metadata.file_type().is_symlink_dir()
        };
        drop(file);
        if is_dir {
            directory.remove_dir(&name).map_err(io_error)?;
        } else {
            directory.remove_file(&name).map_err(io_error)?;
        }
        ns.invalidate(dirid, &name);
        Ok(())
    }

    async fn rename(
        &self,
        from: u64,
        name: &filename3,
        to: u64,
        new_name: &filename3,
    ) -> Result<(), nfsstat3> {
        self.allow_write()?;
        let name = mutable_name(name)?;
        let new_name = mutable_name(new_name)?;
        let mut ns = self.lock()?;
        let source = ns.directory(from)?;
        let target = ns.directory(to)?;
        let file = ns.open_child(from, &name)?;
        let is_dir = file.metadata().map_err(io_error)?.is_dir();
        let id = ns.register(from, name.clone(), &file)?;
        drop(file);
        if is_dir {
            let mut ancestor = to;
            for _ in 0..MAX_HANDLES {
                if ancestor == id {
                    return Err(nfsstat3::NFS3ERR_INVAL);
                }
                let parent = ns.node(ancestor)?.parent;
                if ancestor == parent {
                    break;
                }
                ancestor = parent;
            }
        }
        let old = match ns.open_child(to, &new_name) {
            Ok(file) => Some(FileIdentity::from_file(&file).map_err(io_error)?),
            Err(nfsstat3::NFS3ERR_NOENT) => None,
            Err(error) => return Err(error),
        };
        let identity = ns.node(id)?.identity;
        if old.is_some_and(|old| old == identity) {
            return Ok(());
        }
        source.rename(&name, &target, &new_name).map_err(io_error)?;
        if old.is_some() {
            ns.invalidate(to, &new_name);
        }
        ns.identities.remove(&(from, name));
        ns.identities.insert((to, new_name.clone()), id);
        if let Some((index, generation)) = decode_id(id) {
            if let Some(slot) = ns.nodes.get_mut(index) {
                if slot.generation == generation {
                    if let Some(node) = &mut slot.node {
                        node.parent = to;
                        node.name = new_name;
                    }
                }
            }
        }
        Ok(())
    }

    async fn readdir(
        &self,
        dirid: u64,
        start_after: u64,
        max_entries: usize,
    ) -> Result<ReadDirResult, nfsstat3> {
        let mut ns = self.lock()?;
        let directory = ns.directory(dirid)?;
        let mut names = Vec::new();
        for entry in directory.entries().map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let Ok(bytes) = wire_name(&name) else {
                continue;
            };
            if filename(&bytes).is_err() {
                continue;
            }
            let kind = entry.file_type().map_err(io_error)?;
            if !kind.is_file() && !kind.is_dir() && !kind.is_symlink() {
                continue;
            }
            if names.len() >= MAX_HANDLES {
                return Err(nfsstat3::NFS3ERR_NOSPC);
            }
            names.push((bytes, name));
        }
        names.sort_by(|a, b| a.0.cmp(&b.0));
        let mut entries = Vec::new();
        for (bytes, name) in names {
            let file = match Namespace::open_child_in_dir(&directory, &name) {
                Ok(file) => file,
                Err(nfsstat3::NFS3ERR_NOENT) => continue,
                Err(error) => return Err(error),
            };
            let id = ns.register(dirid, name, &file)?;
            let attr = attributes(&file, id, self.writable)?;
            drop(file);
            entries.push(DirEntry {
                fileid: id,
                name: bytes.into(),
                attr,
            });
        }
        entries.sort_by_key(|entry| entry.fileid);
        if start_after != 0 && !entries.iter().any(|entry| entry.fileid == start_after) {
            return Err(nfsstat3::NFS3ERR_BAD_COOKIE);
        }
        entries.retain(|entry| entry.fileid > start_after);
        let end = entries.len() <= max_entries;
        entries.truncate(max_entries);
        Ok(ReadDirResult { entries, end })
    }

    async fn symlink(
        &self,
        dirid: u64,
        name: &filename3,
        target: &nfspath3,
        attr: &sattr3,
    ) -> Result<(u64, fattr3), nfsstat3> {
        self.allow_write()?;
        let name = mutable_name(name)?;
        let target = link_target(target.as_ref())?;
        if !matches!(attr.size, set_size3::Void)
            || matches!(attr.mode, set_mode3::mode(mode) if mode & 0o777 != 0o777)
        {
            return Err(nfsstat3::NFS3ERR_NOTSUPP);
        }
        let mut ns = self.lock()?;
        ns.reserve_entry(dirid, &name)?;
        let directory = ns.directory(dirid)?;
        crate::nfs_links::create(&directory, &name, &target).map_err(io_error)?;
        let file = ns.open_child(dirid, &name)?;
        let id = ns.register(dirid, name, &file)?;
        drop(file);
        Ok((id, self.apply_attr(&ns, id, *attr)?))
    }
    async fn readlink(&self, id: u64) -> Result<nfspath3, nfsstat3> {
        let ns = self.lock()?;
        let file = ns.open_node(id)?;
        let node = ns.node(id)?;
        let directory = ns.directory(node.parent)?;
        let target =
            crate::nfs_links::read(&file, &directory, &node.name).map_err(io_error)?;
        let bytes = wire_name(target.as_os_str())?;
        #[cfg(windows)]
        let bytes = String::from_utf8(bytes)
            .map_err(|_| nfsstat3::NFS3ERR_INVAL)?
            .replace('\\', "/")
            .into_bytes();
        Ok(bytes.into())
    }

    async fn fsinfo(&self, id: u64) -> Result<fsinfo3, nfsstat3> {
        Ok(fsinfo3 {
            obj_attributes: post_op_attr::attributes(self.getattr(id).await?),
            rtmax: 1024 * 1024,
            rtpref: 128 * 1024,
            rtmult: 4096,
            wtmax: 1024 * 1024,
            wtpref: 128 * 1024,
            wtmult: 4096,
            dtpref: 64 * 1024,
            maxfilesize: i64::MAX as u64,
            time_delta: nfstime3 {
                seconds: 0,
                nseconds: 1_000_000,
            },
            properties: FSF_HOMOGENEOUS | FSF_CANSETTIME | FSF_SYMLINK,
        })
    }
}


