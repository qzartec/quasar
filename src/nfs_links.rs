use cap_std::fs::{Dir, OpenOptions};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    path::{Path, PathBuf},
};

pub fn open(directory: &Dir, name: &OsStr) -> io::Result<File> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    #[cfg(target_os = "linux")]
    {
        use cap_std::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.follow(FollowSymlinks::No);
        options
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        directory
            .open_with(name, &options)
            .map(|file| file.into_std())
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.follow(FollowSymlinks::No);
        options
            .access_mode(0x80)
            .custom_flags(0x0020_0000 | 0x0200_0000);
        directory
            .open_with(name, &options)
            .map(|file| file.into_std())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (directory, name);
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

pub fn read(file: &File, directory: &Dir, name: &OsStr) -> io::Result<PathBuf> {
    if !file.metadata()?.file_type().is_symlink() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::{fd::AsRawFd, unix::ffi::OsStringExt};
        let _ = (directory, name);
        let mut bytes = vec![0u8; 65_537];
        // SAFETY: file owns a live descriptor; path is NUL-terminated; bytes
        let count = unsafe {
            libc::readlinkat(
                file.as_raw_fd(),
                b"\0".as_ptr().cast(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if count as usize >= bytes.len() {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        bytes.truncate(count as usize);
        Ok(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let identity = same_file::Handle::from_file(file.try_clone()?)?;
        let before = same_file::Handle::from_file(open(directory, name)?)?;
        if identity != before {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        let target = directory.read_link_contents(name)?;
        let after = same_file::Handle::from_file(open(directory, name)?)?;
        if identity != after {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        Ok(target)
    }
}

pub fn create(directory: &Dir, name: &OsStr, target: &Path) -> io::Result<()> {
    #[cfg(not(windows))]
    {
        directory.symlink_contents(target, name)
    }
    #[cfg(windows)]
    {
        if directory
            .metadata(target)
            .is_ok_and(|metadata| metadata.is_dir())
        {
            directory.symlink_dir(target, name)
        } else {
            directory.symlink_file(target, name)
        }
    }
}

pub fn set_times(
    file: &File,
    atime: Option<filetime::FileTime>,
    mtime: Option<filetime::FileTime>,
) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let convert = |time: Option<filetime::FileTime>| match time {
            Some(time) => libc::timespec {
                tv_sec: time.unix_seconds() as libc::time_t,
                tv_nsec: time.nanoseconds() as libc::c_long,
            },
            None => libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT,
            },
        };
        let times = [convert(atime), convert(mtime)];
        // SAFETY: live descriptor, valid empty C string and two initialized
        let result = unsafe {
            libc::utimensat(
                file.as_raw_fd(),
                b"\0".as_ptr().cast(),
                times.as_ptr(),
                libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        filetime::set_file_handle_times(file, atime, mtime)
    }
}


