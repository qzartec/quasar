use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

static ACTIVE_DIRECTORY: OnceLock<(PathBuf, LocationMode)> = OnceLock::new();
static KEYRING_MIGRATION_HOOK: OnceLock<fn(&Path, &Path)> = OnceLock::new();

pub fn register_keyring_migration_hook(hook: fn(&Path, &Path)) {
    let _ = KEYRING_MIGRATION_HOOK.set(hook);
}

fn run_keyring_migration_hook(old_dir: &Path, new_dir: &Path) {
    if let Some(hook) = KEYRING_MIGRATION_HOOK.get() {
        hook(old_dir, new_dir);
    }
}

pub fn local_link(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
pub fn protect_directory(path: &Path) -> std::io::Result<()> {
    windows_acl::protect_directory(path)
}

#[cfg(windows)]
mod windows_acl {
    use std::{
        ffi::c_void,
        fs::{self, File},
        os::windows::{
            ffi::OsStrExt,
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::Path,
    };
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SE_FILE_OBJECT,
            },
            GetAce, GetSecurityDescriptorControl, GetTokenInformation, IsValidAcl,
            SetFileSecurityW, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER,
            DACL_SECURITY_INFORMATION, INHERITED_ACE, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::FILE_ALL_ACCESS,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    struct LocalMemory(*mut c_void);
    impl Drop for LocalMemory {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    fn current_user_sid() -> std::io::Result<String> {
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(token as _);
            let mut required = 0;
            GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut required,
            );
            if required == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut storage =
                vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                storage.as_mut_ptr() as _,
                required,
                &mut required,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let user = &*(storage.as_ptr() as *const TOKEN_USER);
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let memory = LocalMemory(text as _);
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    crate::i18n::text("msg.574c35f8096bc28c"),
                )
            })?;
            drop(memory);
            Ok(sid)
        }
    }

    fn sid_text(sid: PSID) -> std::io::Result<String> {
        unsafe {
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let memory = LocalMemory(text as _);
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let value =
                String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        crate::i18n::text("msg.0829eff9a3085071"),
                    )
                })?;
            drop(memory);
            Ok(value)
        }
    }

    fn permission_error() -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            crate::i18n::text("msg.060a083a58f0ad5d"),
        )
    }

    fn validate(file: &File, user: &str) -> std::io::Result<()> {
        unsafe {
            let mut owner = std::ptr::null_mut();
            let mut acl = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            let result = GetSecurityInfo(
                file.as_raw_handle() as _,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut descriptor,
            );
            if result != 0 {
                return Err(std::io::Error::from_raw_os_error(result as i32));
            }
            let descriptor = LocalMemory(descriptor);
            let mut control = 0;
            let mut revision = 0;
            if GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if owner.is_null()
                || acl.is_null()
                || IsValidAcl(acl) == 0
                || control & SE_DACL_PROTECTED == 0
                || sid_text(owner)? != user
                || (*acl).AceCount != 3
            {
                return Err(permission_error());
            }
            let mut expected = vec![user, "S-1-5-18", "S-1-5-32-544"];
            for index in 0..u32::from((*acl).AceCount) {
                let mut raw = std::ptr::null_mut();
                if GetAce(acl, index, &mut raw) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let header = &*(raw as *const ACE_HEADER);
                if header.AceType != 0
                    || usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>()
                    || u32::from(header.AceFlags) & INHERITED_ACE != 0
                {
                    return Err(permission_error());
                }
                let ace = &*(raw as *const ACCESS_ALLOWED_ACE);
                if ace.Mask != FILE_ALL_ACCESS {
                    return Err(permission_error());
                }
                let trustee = sid_text(&ace.SidStart as *const _ as _)?;
                let Some(position) = expected.iter().position(|value| *value == trustee) else {
                    return Err(permission_error());
                };
                expected.remove(position);
            }
            if !expected.is_empty() {
                return Err(permission_error());
            }
            Ok(())
        }
    }

    pub(super) fn protect_directory(path: &Path) -> std::io::Result<()> {
        let user = current_user_sid()?;
        let sddl: Vec<u16> =
            format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")
                .encode_utf16()
                .chain(Some(0))
                .collect();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let descriptor = LocalMemory(descriptor);
            if SetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION
                    | OWNER_SECURITY_INFORMATION,
                descriptor.0,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        let handle = fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x02000000 | 0x00200000)
            .open(path)?;
        validate(&handle, &user)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum LocationMode {
    #[default]
    Profile,
    Portable,
    Temporary,
    Custom,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Location {
    pub mode: LocationMode,
    pub custom: PathBuf,
    pub acknowledged_legacy: Vec<PathBuf>,
}

impl Location {
    pub fn resolve(&self) -> Result<PathBuf> {
        match self.mode {
            LocationMode::Profile => {
                validate_external(&profile_directory()?, &installation_roots()?)
            }
            LocationMode::Portable => anyhow::bail!(crate::i18n::text("msg.34cc530415beba23")),
            LocationMode::Temporary => {
                anyhow::bail!(crate::i18n::text("msg.250e626ac50d2c4e"))
            }
            LocationMode::Custom => {
                anyhow::ensure!(
                    self.custom.is_absolute(),
                    crate::i18n::text("msg.1c018a40ce7bbe3d")
                );
                validate_external(&self.custom, &installation_roots()?)
            }
        }
    }

    pub fn load() -> Result<Self> {
        read_json(&profile_directory()?.join("storage-location.json"))
    }

    pub fn save(&self) -> Result<()> {
        let control_directory = validate_external(&profile_directory()?, &installation_roots()?)?;
        let previous = path("credentials.vault.json")
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let directory = self.resolve()?;
        std::fs::create_dir_all(&directory)
            .with_context(|| crate::tr_format!("msg.4f15266a276fb71a", directory.display()))?;
        if let Some(old_dir) = previous {
            if !same_resolved_path(&old_dir, &directory)
                && directory.join("credentials.vault.json").is_file()
            {
                crate::dpapi::migrate_profile_key(&old_dir, &directory);
                run_keyring_migration_hook(&old_dir, &directory);
            }
        }
        write_json(&control_directory.join("storage-location.json"), self)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum HomeMode {
    #[default]
    System,
    DataDirectory,
    Custom,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ShellHome {
    pub mode: HomeMode,
    pub custom: PathBuf,
}

impl ShellHome {
    pub fn load() -> Result<Self> {
        load("shell-home.json")
    }

    pub fn save(&self) -> Result<()> {
        self.directory()?;
        save("shell-home.json", self)
    }

    pub fn directory(&self) -> Result<Option<PathBuf>> {
        let directory = match self.mode {
            HomeMode::System => return Ok(None),
            HomeMode::DataDirectory => path("home")?,
            HomeMode::Custom => {
                anyhow::ensure!(
                    self.custom.is_absolute(),
                    crate::i18n::text("msg.2741964795cf47f5")
                );
                self.custom.clone()
            }
        };
        std::fs::create_dir_all(&directory)
            .with_context(|| crate::tr_format!("msg.423236cdd3cf6c3e", directory.display()))?;
        Ok(Some(directory))
    }
}

#[derive(Debug)]
pub struct RecoveryRequired {
    pub source: Option<PathBuf>,
    pub message: String,
}
impl std::fmt::Display for RecoveryRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for RecoveryRequired {}

pub fn default_directory() -> Result<PathBuf> {
    profile_directory()
}

fn installation_roots() -> Result<Vec<PathBuf>> {
    let executable = std::env::current_exe()?.canonicalize()?;
    let directory = executable
        .parent()
        .context(crate::i18n::text("msg.64c7f92a2e738039"))?
        .to_owned();
    let mut roots = vec![directory.clone()];
    for ancestor in directory.ancestors() {
        if ancestor
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("releases"))
        {
            roots.push(ancestor.to_owned());
        }
        if ancestor
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("target"))
        {
            if let Some(project) = ancestor.parent() {
                roots.push(project.to_owned());
            }
            break;
        }
    }
    Ok(roots)
}

fn resolved_path(path: &Path) -> Result<PathBuf> {
    anyhow::ensure!(
        path.is_absolute(),
        crate::i18n::text("msg.9421f4beccb25cc0")
    );
    anyhow::ensure!(
        !path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir)),
        crate::i18n::text("msg.ee1d6b608dae703b")
    );
    let mut ancestor = path.to_owned();
    let mut tail = Vec::new();
    while !ancestor.try_exists()? {
        tail.push(
            ancestor
                .file_name()
                .context(crate::i18n::text("msg.8d208342ba866ff2"))?
                .to_owned(),
        );
        ancestor.pop();
    }
    let mut result = ancestor.canonicalize()?;
    for part in tail.into_iter().rev() {
        result.push(part);
    }
    Ok(result)
}

pub fn within(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let path = path.to_string_lossy().to_lowercase();
        let root = root
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase();
        path == root || path.starts_with(&(root + "\\"))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

pub fn same_resolved_path(left: &Path, right: &Path) -> bool {
    match (resolved_path(left), resolved_path(right)) {
        (Ok(a), Ok(b)) => within(&a, &b) && within(&b, &a),
        _ => false,
    }
}

fn validate_external(path: &Path, roots: &[PathBuf]) -> Result<PathBuf> {
    let resolved = resolved_path(path)?;
    for root in roots {
        let root = resolved_path(root)?;
        anyhow::ensure!(
            !within(&resolved, &root) && !within(&root, &resolved),
            crate::tr_format!("msg.ecbe2be2b4ecfb28", path.display())
        );
    }
    Ok(resolved)
}

fn guard_directories(path: &Path) -> Result<Vec<std::fs::File>> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut guards = Vec::new();
        for directory in path.ancestors() {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x02000000 | 0x00200000)
                .open(directory)?;
            anyhow::ensure!(
                !is_link(&file.metadata()?),
                crate::i18n::text("msg.25c0343170c7c686")
            );
            guards.push(file);
        }
        Ok(guards)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(Vec::new())
    }
}

pub fn initialize(_portable: bool, sandbox: bool) -> Result<Option<tempfile::TempDir>> {
    let location = if sandbox {
        Location::default()
    } else {
        Location::load()?
    };
    if !sandbox {
        let source = std::env::current_exe()?
            .parent()
            .context(crate::i18n::text("msg.64c7f92a2e738039"))?
            .join("CodeBase-data");
        if source.try_exists()?
            && !location
                .acknowledged_legacy
                .iter()
                .any(|known| same_resolved_path(known, &source))
        {
            return Err(RecoveryRequired {
                source: Some(source),
                message: crate::i18n::text("msg.f11cdd843987ecf9").into(),
            }
            .into());
        }
    }
    let (directory, temporary) = if sandbox {
        let directory = tempfile::Builder::new().prefix("codebase-").tempdir()?;
        (directory.path().to_owned(), Some(directory))
    } else {
        let directory = location.resolve().map_err(|error| RecoveryRequired {
            source: if location.mode == LocationMode::Custom {
                Some(location.custom.clone())
            } else {
                None
            },
            message: crate::tr_format!("msg.ae0a4360efd4a88e", error = error),
        })?;
        std::fs::create_dir_all(&directory)
            .with_context(|| crate::tr_format!("msg.75fc99771017a3c5", directory.display()))?;
        (directory, None)
    };
    anyhow::ensure!(
        ACTIVE_DIRECTORY
            .set((
                directory,
                if sandbox {
                    LocationMode::Temporary
                } else {
                    location.mode
                }
            ))
            .is_ok(),
        crate::i18n::text("msg.6ef80de6a6efa51b")
    );
    Ok(temporary)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct MigrationFile {
    path: PathBuf,
    bytes: u64,
    sha256: String,
    directory: bool,
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub fn migration_manifest(root: &Path, cancel: &AtomicBool) -> Result<Vec<MigrationFile>> {
    use sha2::{Digest, Sha256};
    anyhow::ensure!(
        !is_link(&std::fs::symlink_metadata(root)?),
        crate::i18n::text("msg.1318c10f7c9c9d78")
    );
    let rollback_path = root.join("credentials.vault.rollback");
    anyhow::ensure!(
        !rollback_path.try_exists().unwrap_or(false),
        crate::i18n::text("msg.3a249e48ab4c90e7")
    );
    let _vault_lock = if root.join("credentials.vault.json").is_file() {
        let lock_path = root.join("credentials.vault.lock");
        let file = open_lock_file(&lock_path)?;
        lock_exclusive_with_timeout(&file, std::time::Duration::from_secs(2))
            .context(crate::i18n::text("msg.80efbbe4313d6175"))?;
        Some(file)
    } else {
        None
    };
    let capability = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let mut pending = vec![(root.to_owned(), 0usize)];
    let mut files = Vec::new();
    while let Some((directory, depth)) = pending.pop() {
        anyhow::ensure!(depth < 128, crate::i18n::text("msg.059594314d2112a8"));
        for entry in std::fs::read_dir(directory)? {
            anyhow::ensure!(
                !cancel.load(Ordering::Relaxed),
                crate::i18n::text("msg.87e918a5adbd9b96")
            );
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            anyhow::ensure!(
                !is_link(&metadata),
                crate::tr_format!("msg.e3d118df9dc62dda", path.display())
            );
            if metadata.is_dir() {
                files.push(MigrationFile {
                    path: path.strip_prefix(root)?.to_owned(),
                    bytes: 0,
                    sha256: String::new(),
                    directory: true,
                });
                pending.push((path, depth + 1));
                continue;
            }
            anyhow::ensure!(
                metadata.is_file(),
                crate::i18n::text("msg.bde3c2439b161769")
            );
            let relative = path.strip_prefix(root)?.to_owned();
            if relative == Path::new("storage-location.json")
                || relative
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("lock"))
            {
                continue;
            }
            let mut file = capability.open(&relative)?;
            let mut hash = Sha256::new();
            let mut bytes = 0u64;
            let mut buffer = [0u8; 65536];
            loop {
                anyhow::ensure!(
                    !cancel.load(Ordering::Relaxed),
                    crate::i18n::text("msg.87e918a5adbd9b96")
                );
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                bytes += count as u64;
                hash.update(&buffer[..count]);
            }
            anyhow::ensure!(
                bytes == metadata.len(),
                crate::i18n::text("msg.15cc5d4a64d99328")
            );
            if relative
                .extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("json"))
            {
                anyhow::ensure!(
                    bytes <= 64 * 1024 * 1024,
                    crate::i18n::text("msg.fb3e6aa95593f58f")
                );
                let mut json = Vec::new();
                capability
                    .open(&relative)?
                    .take(64 * 1024 * 1024 + 1)
                    .read_to_end(&mut json)?;
                anyhow::ensure!(
                    json.len() <= 64 * 1024 * 1024,
                    crate::i18n::text("msg.8edb9874f7e20618")
                );
                serde_json::from_slice::<serde_json::Value>(&json)
                    .context(crate::i18n::text("msg.9af0853cb1c639fb"))?;
            }
            files.push(MigrationFile {
                path: relative,
                bytes,
                sha256: format!("{:x}", hash.finalize()),
                directory: false,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn copy_snapshot(
    source: &Path,
    destination: &Path,
    manifest: &[MigrationFile],
    cancel: &AtomicBool,
) -> Result<()> {
    let source = cap_std::fs::Dir::open_ambient_dir(source, cap_std::ambient_authority())?;
    for record in manifest {
        anyhow::ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::i18n::text("msg.87e918a5adbd9b96")
        );
        let path = destination.join(&record.path);
        if record.directory {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        std::fs::create_dir_all(
            path.parent()
                .context(crate::i18n::text("msg.76cb16c621768a6f"))?,
        )?;
        let mut input = source.open(&record.path)?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let mut buffer = [0u8; 65536];
        loop {
            anyhow::ensure!(
                !cancel.load(Ordering::Relaxed),
                crate::i18n::text("msg.87e918a5adbd9b96")
            );
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count])?;
        }
        output.sync_all()?;
    }
    anyhow::ensure!(
        migration_manifest(destination, cancel)? == manifest,
        crate::i18n::text("msg.a6dafd0cd240800d")
    );
    Ok(())
}

#[derive(Clone)]
pub struct MigrationReady {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub backup: PathBuf,
    manifest: Vec<MigrationFile>,
}

impl MigrationReady {
    pub fn activate(&self, cancel: &AtomicBool) -> Result<()> {
        self.activate_with(cancel, || {
            activate_external(&self.destination, Some(&self.source))
        })
    }
    pub fn activate_with(
        &self,
        cancel: &AtomicBool,
        commit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let _source_guards = guard_directories(&self.source)?;
        let _destination_guards = guard_directories(&self.destination)?;
        let _backup_guards = guard_directories(&self.backup)?;
        anyhow::ensure!(
            migration_manifest(&self.source, cancel)? == self.manifest,
            crate::i18n::text("msg.7a6d4a899a25262e")
        );
        anyhow::ensure!(
            migration_manifest(&self.backup, cancel)? == self.manifest,
            crate::i18n::text("msg.3ca07c3a9fb314c3")
        );
        anyhow::ensure!(
            migration_manifest(&self.destination, cancel)? == self.manifest,
            crate::i18n::text("msg.004da55830c13d8a")
        );
        anyhow::ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::i18n::text("msg.dc15485802780033")
        );
        commit()
    }
}

pub fn activate_external(destination: &Path, retained_source: Option<&Path>) -> Result<()> {
    validate_external(&profile_directory()?, &installation_roots()?)?;
    let destination = validate_external(destination, &installation_roots()?)?;
    let mut location = match Location::load() {
        Ok(location) => location,
        Err(_) => {
            let control = profile_directory()?.join("storage-location.json");
            let original = read_profile_bytes(&control)?.context(crate::tr_format!(
                "msg.1d23a66be294d193",
                path = control.display()
            ))?;
            let mut backup = tempfile::Builder::new()
                .prefix("storage-location-recovery-")
                .suffix(".bin")
                .tempfile_in(
                    control
                        .parent()
                        .context(crate::i18n::text("msg.d15507d58d8a0ddf"))?,
                )?;
            backup.write_all(&original)?;
            backup.as_file().sync_all()?;
            anyhow::ensure!(
                read_profile_bytes(backup.path())?.as_deref() == Some(original.as_slice())
                    && read_profile_bytes(&control)?.as_deref() == Some(original.as_slice()),
                crate::i18n::text("msg.ed615cb0cc579582")
            );
            let _ = backup.keep().map_err(|error| error.error)?;
            Location::default()
        }
    };
    location.mode = if same_resolved_path(&destination, &profile_directory()?) {
        LocationMode::Profile
    } else {
        LocationMode::Custom
    };
    location.custom = destination;
    if let Some(source) = retained_source {
        let source = resolved_path(source)?;
        crate::dpapi::migrate_profile_key(&source, &location.custom);
        run_keyring_migration_hook(&source, &location.custom);
        if !location
            .acknowledged_legacy
            .iter()
            .any(|known| same_resolved_path(known, &source))
        {
            location.acknowledged_legacy.push(source);
        }
    }
    location.save()
}

pub fn migrate_profile(
    source: &Path,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<MigrationReady> {
    migrate_profile_with_roots(source, destination, &installation_roots()?, cancel)
}

pub fn migrate_profile_with_roots(
    source: &Path,
    destination: &Path,
    roots: &[PathBuf],
    cancel: &AtomicBool,
) -> Result<MigrationReady> {
    anyhow::ensure!(
        !is_link(&std::fs::symlink_metadata(source)?),
        crate::i18n::text("msg.c68478a6cf714847")
    );
    let source = resolved_path(source)?;
    let destination = validate_external(destination, roots)?;
    anyhow::ensure!(
        !within(&source, &destination) && !within(&destination, &source),
        crate::i18n::text("msg.3719d124387d118f")
    );
    anyhow::ensure!(
        !destination.try_exists()?,
        crate::i18n::text("msg.aae02c6d7ce3eadf")
    );
    let manifest = migration_manifest(&source, cancel)?;
    let _source_guards = guard_directories(&source)?;
    anyhow::ensure!(
        !manifest.is_empty(),
        crate::i18n::text("msg.b76566b40f6c3b9d")
    );
    let parent = destination
        .parent()
        .context(crate::i18n::text("msg.029fdee04f541408"))?;
    std::fs::create_dir_all(parent)?;
    let _destination_guards = guard_directories(parent)?;
    validate_external(&destination, roots)?;
    let backup = tempfile::Builder::new()
        .prefix("qzartec-profile-backup-")
        .tempdir_in(parent)?;
    copy_snapshot(&source, backup.path(), &manifest, cancel)?;
    let backup = backup.keep();
    let staging = tempfile::Builder::new()
        .prefix(".qzartec-migration-")
        .tempdir_in(parent)?;
    copy_snapshot(&backup, staging.path(), &manifest, cancel)?;
    anyhow::ensure!(
        migration_manifest(&source, cancel)? == manifest,
        crate::i18n::text("msg.a44afec2b18faa88")
    );
    anyhow::ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text("msg.55f0d8d44b122596")
    );
    anyhow::ensure!(
        !destination.try_exists()?,
        crate::i18n::text("msg.3c215ea59a64cf1a")
    );
    retry_fs_sharing(|| std::fs::rename(staging.path(), &destination))
        .context(crate::i18n::text("msg.20bd08eda8f2c042"))?;
    Ok(MigrationReady {
        source,
        destination,
        backup,
        manifest,
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn child_root() -> Result<Option<PathBuf>> {
    const ENV: &str = "QZARTEC_STORAGE_CHILD_ROOT";
    const MARKER: &[u8] = b"Qzartec owned isolated storage update fixture v1";
    let Some(value) = std::env::var_os(ENV) else {
        return Ok(None);
    };
    let root = PathBuf::from(value).canonicalize()?;
    anyhow::ensure!(
        root.starts_with(std::env::temp_dir().canonicalize()?),
        "Fixture outside temporary directory"
    );
    anyhow::ensure!(
        root.file_name()
            .is_some_and(|v| v.to_string_lossy().starts_with("qzartec-storage-process-")),
        "Invalid fixture root"
    );
    anyhow::ensure!(
        std::fs::read(root.join("owned-marker"))? == MARKER,
        "Missing owned fixture marker"
    );
    let exe = std::env::current_exe()?.canonicalize()?;
    let parent = exe.parent().context("Missing child installation")?;
    anyhow::ensure!(
        parent == root.join("install-a") || parent == root.join("install-b"),
        "Not an isolated child installation"
    );
    anyhow::ensure!(
        std::env::args().any(|a| a.ends_with("external_selection_child")),
        "Not the exact child helper"
    );
    Ok(Some(root))
}

#[cfg(any(test, feature = "test-support"))]
fn profile_directory() -> Result<PathBuf> {
    if let Some(root) = child_root()? {
        return Ok(root.join("control"));
    }
    static PROFILE: OnceLock<tempfile::TempDir> = OnceLock::new();
    Ok(PROFILE
        .get_or_init(|| {
            tempfile::Builder::new()
                .prefix("codebase-unit-profile-")
                .tempdir()
                .expect("isolated test profile")
        })
        .path()
        .to_owned())
}

#[cfg(not(any(test, feature = "test-support")))]
fn profile_directory() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("ru", "CodeBase", "CodeBase")
        .context(crate::i18n::text("msg.cebaa01b5dc730c9"))?;
    Ok(dirs.config_dir().to_owned())
}

pub fn path(name: &str) -> Result<PathBuf> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(path) = SCOPED_TEST_PROFILE.with(|profile| {
        profile.borrow().as_ref().map(|directory| directory.path().join(name))
    }) {
        return Ok(path);
    }
    Ok(match ACTIVE_DIRECTORY.get() {
        Some((directory, _)) => directory.join(name),
        None => profile_directory()?.join(name),
    })
}

pub fn is_portable() -> bool {
    ACTIVE_DIRECTORY
        .get()
        .is_some_and(|(_, mode)| *mode == LocationMode::Portable)
}

#[cfg_attr(test, allow(dead_code))]
pub fn is_temporary() -> bool {
    ACTIVE_DIRECTORY
        .get()
        .is_some_and(|(_, mode)| *mode == LocationMode::Temporary)
}

pub fn instance_directory() -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let data = path("")?.canonicalize()?;
    let id = Sha256::digest(data.as_os_str().as_encoded_bytes());
    let base = directories::BaseDirs::new().context(crate::i18n::text("msg.45a279a38222e34d"))?;
    Ok(base
        .runtime_dir()
        .unwrap_or_else(|| base.data_local_dir())
        .join("codebase-instance")
        .join(format!("{id:x}")))
}

pub fn load<T: DeserializeOwned + Default>(name: &str) -> Result<T> {
    read_json(&path(name)?)
}

pub fn read_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match read_profile_bytes(path)? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| crate::tr_format!("msg.18bd8d36fdf68cf9", path.display())),
        None => Ok(T::default()),
    }
}

const MAX_PROFILE_JSON_BYTES: u64 = 16 * 1024 * 1024;
pub const FS_SHARING_RETRY_DELAYS_MS: [u64; 7] = [10, 20, 40, 80, 120, 160, 200];

pub fn is_transient_fs_sharing_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(err.raw_os_error(), Some(5) | Some(32))
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        false
    }
}

pub fn retry_fs_sharing_with_delays<T, F>(delays_ms: &[u64], mut op: F) -> std::io::Result<T>
where
    F: FnMut() -> std::io::Result<T>,
{
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(err) if is_transient_fs_sharing_error(&err) && attempt < delays_ms.len() => {
                std::thread::sleep(std::time::Duration::from_millis(delays_ms[attempt]));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn retry_fs_sharing<T, F>(op: F) -> std::io::Result<T>
where
    F: FnMut() -> std::io::Result<T>,
{
    retry_fs_sharing_with_delays(&FS_SHARING_RETRY_DELAYS_MS, op)
}

pub fn open_lock_file(path: &Path) -> std::io::Result<std::fs::File> {
    retry_fs_sharing(|| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
    })
}

pub fn backup_path_for(destination: &Path) -> PathBuf {
    let mut os = destination.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

pub fn is_profile_backup_target(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower == "sessions.json"
        || lower == "workspace-tabs.json"
        || lower == "pinned-tabs.json"
        || lower == "macros.json"
        || lower.ends_with("-profiles.json")
}

pub fn save_valid_json_backup(destination: &Path) -> Result<Option<PathBuf>> {
    let Some(existing) = read_profile_bytes(destination)? else {
        return Ok(None);
    };
    if serde_json::from_slice::<serde_json::Value>(&existing).is_err() {
        return Ok(None);
    }
    let backup = backup_path_for(destination);
    write_atomic(&backup, &existing, false, || Ok(()))?;
    Ok(Some(backup))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreFromBackupResult {
    pub restored_path: PathBuf,
    pub backup_path: PathBuf,
    pub corrupt_quarantine_path: Option<PathBuf>,
}

fn quarantine_bytes_with_tag(destination: &Path, tag: &str) -> Result<Option<PathBuf>> {
    let Some(bytes) = read_profile_bytes(destination)? else {
        return Ok(None);
    };
    let directory = destination
        .parent()
        .context(crate::i18n::text("msg.d15507d58d8a0ddf"))?;
    let file_name = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let ts = chrono::Utc::now().timestamp_millis();
    let prefix = format!("{file_name}.{tag}-{ts}-");
    let mut file = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".json")
        .tempfile_in(directory)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    let (_, path) = file.keep().map_err(|error| error.error)?;
    anyhow::ensure!(
        read_profile_bytes(&path)?.as_deref() == Some(bytes.as_slice()),
        crate::i18n::text("msg.ed615cb0cc579582")
    );
    Ok(Some(path))
}

pub fn quarantine_corrupt_json(destination: &Path) -> Result<Option<PathBuf>> {
    quarantine_bytes_with_tag(destination, "recovery")
}

pub fn quarantine_corrupt_json_and_reset<T: Serialize>(
    destination: &Path,
    replacement: &T,
) -> Result<Option<PathBuf>> {
    let quarantine = quarantine_bytes_with_tag(destination, "recovery")?;
    let bytes = serde_json::to_vec_pretty(replacement)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_PROFILE_JSON_BYTES,
        crate::tr_format!("msg.1d23a66be294d193", path = destination.display())
    );
    write_atomic(destination, &bytes, false, || Ok(()))?;
    Ok(quarantine)
}

pub fn restore_json_from_backup<T: DeserializeOwned>(
    destination: &Path,
) -> Result<RestoreFromBackupResult> {
    let backup = backup_path_for(destination);
    let backup_bytes = read_profile_bytes(&backup)?.context(crate::tr_format!(
        "msg.1d23a66be294d193",
        path = backup.display()
    ))?;
    serde_json::from_slice::<T>(&backup_bytes)
        .with_context(|| crate::tr_format!("msg.18bd8d36fdf68cf9", backup.display()))?;
    let corrupt_quarantine_path = quarantine_bytes_with_tag(destination, "corrupt")?;
    write_atomic(destination, &backup_bytes, false, || Ok(()))?;
    Ok(RestoreFromBackupResult {
        restored_path: destination.to_path_buf(),
        backup_path: backup,
        corrupt_quarantine_path,
    })
}

pub fn read_profile_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    const LIMIT: u64 = MAX_PROFILE_JSON_BYTES;
    let invalid = || crate::tr_format!("msg.1d23a66be294d193", path = path.display());
    match retry_fs_sharing(|| std::fs::symlink_metadata(path)) {
        Ok(metadata) => {
            anyhow::ensure!(
                metadata.is_file() && !is_link(&metadata) && metadata.len() <= LIMIT,
                invalid()
            );
            let file = retry_fs_sharing(|| {
                let mut options = std::fs::OpenOptions::new();
                options.read(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::OpenOptionsExt;
                    options.custom_flags(0x00200000);
                }
                options.open(path)
            })?;
            let metadata = file.metadata()?;
            anyhow::ensure!(
                metadata.is_file() && !is_link(&metadata) && metadata.len() <= LIMIT,
                invalid()
            );
            #[cfg(any(test, feature = "test-support"))]
            PROFILE_READ_HOOK.with(|hook| {
                if let Some(hook) = hook.borrow_mut().take() {
                    hook(path);
                }
            });
            let mut bytes = Vec::with_capacity(metadata.len() as usize);
            let mut reader = file.take(LIMIT + 1);
            let mut block = [0u8; 65536];
            loop {
                let count = reader.read(&mut block)?;
                if count == 0 {
                    break;
                }
                anyhow::ensure!(bytes.len() + count <= LIMIT as usize, invalid());
                if bytes.capacity() < bytes.len() + count {
                    bytes.try_reserve_exact(count)?;
                }
                bytes.extend_from_slice(&block[..count]);
                #[cfg(any(test, feature = "test-support"))]
                PROFILE_READ_CAPACITY
                    .with(|capacity| capacity.set(capacity.get().max(bytes.capacity())));
            }
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static SCOPED_TEST_PROFILE: std::cell::RefCell<Option<tempfile::TempDir>> = const { std::cell::RefCell::new(None) };
    static PROFILE_READ_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce(&Path)>>> = Default::default();
    static PROFILE_READ_CAPACITY: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};
}

#[cfg(any(test, feature = "test-support"))]
pub fn with_test_profile<T>(test: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            SCOPED_TEST_PROFILE.with(|profile| profile.replace(None));
        }
    }

    SCOPED_TEST_PROFILE.with(|profile| {
        assert!(profile.borrow().is_none(), "test profiles cannot be nested");
        profile.replace(Some(tempfile::tempdir().expect("isolated test profile")));
    });
    let _reset = Reset;
    test()
}

pub fn lock_exclusive_with_timeout(
    file: &std::fs::File,
    timeout: std::time::Duration,
) -> std::io::Result<()> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match fs2::FileExt::try_lock_exclusive(file) {
            Ok(()) => return Ok(()),
            Err(error) => {
                if std::time::Instant::now() >= deadline {
                    return Err(error);
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
}

pub struct JsonSnapshot {
    bytes: Option<Vec<u8>>,
    readable: bool,
}
impl JsonSnapshot {
    pub fn is_blocked(&self) -> bool {
        !self.readable
    }
    pub fn load<T: DeserializeOwned + Default>(name: &str) -> (Self, Result<T>) {
        match path(name).and_then(|path| read_profile_bytes(&path)) {
            Ok(bytes) => {
                let value = bytes.as_ref().map_or_else(
                    || Ok(T::default()),
                    |bytes| serde_json::from_slice(bytes).map_err(Into::into),
                );
                let readable = value.is_ok();
                (Self { bytes, readable }, value)
            }
            Err(error) => (
                Self {
                    bytes: None,
                    readable: false,
                },
                Err(error),
            ),
        }
    }
    pub fn block(&mut self) {
        self.readable = false;
    }
    pub fn save<T: Serialize>(&mut self, name: &str, value: &T) -> Result<()> {
        anyhow::ensure!(self.readable, crate::i18n::text("msg.ff608b8147525391"));
        let destination = path(name)?;
        let lock_path = destination.with_extension("json.lock");
        std::fs::create_dir_all(
            destination
                .parent()
                .context(crate::i18n::text("msg.d15507d58d8a0ddf"))?,
        )?;
        let lock = open_lock_file(&lock_path)?;
        lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))?;
        if read_profile_bytes(&destination)? != self.bytes {
            self.readable = false;
            anyhow::bail!(crate::i18n::text("msg.ff608b8147525391"));
        }
        let bytes = write_json_bytes(&destination, value)?;
        self.bytes = Some(bytes);
        Ok(())
    }

    pub fn replace_with_backup<T: Serialize>(
        &mut self,
        name: &str,
        value: &T,
    ) -> Result<Option<PathBuf>> {
        let destination = path(name)?;
        let directory = destination
            .parent()
            .context(crate::i18n::text("msg.d15507d58d8a0ddf"))?;
        std::fs::create_dir_all(directory)?;
        let lock = open_lock_file(&destination.with_extension("json.lock"))?;
        lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))?;
        let old = read_profile_bytes(&destination)?;
        let backup = if let Some(bytes) = old {
            let prefix = format!(
                "{}.recovery-",
                destination
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            );
            let mut file = tempfile::Builder::new()
                .prefix(&prefix)
                .suffix(".json")
                .tempfile_in(directory)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            Some(file.keep().map_err(|error| error.error)?.1)
        } else {
            None
        };
        let bytes = write_json_bytes(&destination, value)?;
        self.bytes = Some(bytes);
        self.readable = true;
        Ok(backup)
    }
}

pub fn save<T: Serialize + ?Sized>(name: &str, value: &T) -> Result<()> {
    write_json(&path(name)?, value)
}

pub fn write_json<T: Serialize + ?Sized>(destination: &Path, value: &T) -> Result<()> {
    write_json_bytes(destination, value).map(|_| ())
}

fn write_json_bytes<T: Serialize + ?Sized>(destination: &Path, value: &T) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(value)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_PROFILE_JSON_BYTES,
        crate::tr_format!("msg.1d23a66be294d193", path = destination.display())
    );
    if is_profile_backup_target(destination) {
        let _ = save_valid_json_backup(destination);
    }
    write_atomic(destination, &bytes, false, || Ok(()))?;
    Ok(bytes)
}

#[cfg(windows)]
fn to_wide_null(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn flush_directory_best_effort(directory: &Path) {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FlushFileBuffers, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
    };

    let wide = to_wide_null(directory);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // SAFETY: wide is a valid NUL-terminated UTF-16 path and all parameters are valid Win32 constants.
    let mut handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            share,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        // SAFETY: wide is a valid NUL-terminated UTF-16 path; fallback open with FILE_READ_ATTRIBUTES.
        handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                share,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
    }
    if handle != INVALID_HANDLE_VALUE {
        // SAFETY: handle is a valid open directory handle from CreateFileW.
        unsafe {
            let _ = FlushFileBuffers(handle);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(unix)]
fn flush_directory_best_effort(directory: &Path) {
    if let Ok(dir_file) = std::fs::File::open(directory) {
        let _ = dir_file.sync_all();
    }
}

#[cfg(not(any(windows, unix)))]
fn flush_directory_best_effort(_directory: &Path) {}

pub fn write_atomic(
    destination: &Path,
    bytes: &[u8],
    exclusive: bool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let directory = destination
        .parent()
        .context(crate::i18n::text("msg.d15507d58d8a0ddf"))?;
    std::fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    before_commit()?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let temp_path = temporary.into_temp_path();
        let src_w = to_wide_null(temp_path.as_ref());
        let dst_w = to_wide_null(destination);
        let flags = if exclusive {
            MOVEFILE_WRITE_THROUGH
        } else {
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
        };
        let mut attempt = 0usize;
        loop {
            // SAFETY: src_w and dst_w are valid NUL-terminated UTF-16 paths and the temp file handle is closed.
            let moved = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), flags) };
            if moved != 0 {
                let _ = temp_path.keep();
                break;
            }
            let err = std::io::Error::last_os_error();
            let can_retry_exclusive = !exclusive || !destination.exists();
            if can_retry_exclusive
                && is_transient_fs_sharing_error(&err)
                && attempt < FS_SHARING_RETRY_DELAYS_MS.len()
            {
                std::thread::sleep(std::time::Duration::from_millis(
                    FS_SHARING_RETRY_DELAYS_MS[attempt],
                ));
                attempt += 1;
            } else {
                return Err(err.into());
            }
        }
        flush_directory_best_effort(directory);
    }
    #[cfg(not(windows))]
    {
        if exclusive {
            temporary.persist_noclobber(destination).map_err(|e| e.error)?;
        } else {
            temporary.persist(destination).map_err(|e| e.error)?;
        }
        flush_directory_best_effort(directory);
    }
    Ok(())
}



#[cfg(any(test, feature = "test-support"))]
pub fn use_test_directory(directory: &Path) {
    assert!(
        ACTIVE_DIRECTORY
            .set((directory.to_path_buf(), LocationMode::Temporary))
            .is_ok(),
        "test storage initialized only once per process"
    );
}
