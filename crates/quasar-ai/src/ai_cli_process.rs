use anyhow::{ensure, Result};
pub struct ManagedChild {
    child: tokio::process::Child,
    #[cfg(windows)]
    _job: super::CliProcessTree,
    #[cfg(unix)]
    pgid: Option<i32>,
}
#[cfg(unix)]
impl Drop for ManagedChild {
    fn drop(&mut self) {
        if let Some(pgid) = self.pgid {
            if pgid > 1 {
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }
        }
    }
}
impl std::ops::Deref for ManagedChild {
    type Target = tokio::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}
impl std::ops::DerefMut for ManagedChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}
pub fn spawn(command: &mut tokio::process::Command) -> Result<ManagedChild> {
    #[cfg(windows)]
    {
        let child = spawn_suspended(command)?;
        resume_initial_thread(&child)?;
        Ok(child)
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let child = command
            .spawn()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.880e94ca02aa0975")))?;
        let pgid = child.id().and_then(|id| i32::try_from(id).ok());
        Ok(ManagedChild { child, pgid })
    }
    #[cfg(not(any(windows, unix)))]
    {
        command.kill_on_drop(true);
        let child = command
            .spawn()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.880e94ca02aa0975")))?;
        Ok(ManagedChild { child })
    }
}
#[cfg(windows)]
fn spawn_suspended(command: &mut tokio::process::Command) -> Result<ManagedChild> {
    use std::os::windows::process::CommandExt;
    command
        .kill_on_drop(true)
        .as_std_mut()
        .creation_flags(0x08000000 | 0x00000004);
    let child = command
        .spawn()
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.99f80e6d061fc528")))?;
    let job = super::CliProcessTree::attach(&child)?;
    Ok(ManagedChild { child, _job: job })
}
#[cfg(windows)]
fn resume_initial_thread(child: &tokio::process::Child) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
        },
        System::{Diagnostics::ToolHelp::*, Threading::*},
    };
    struct Owned(HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    let pid = child
        .id()
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.4549bbfff84ba5c4")))?;
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        ensure!(
            raw != INVALID_HANDLE_VALUE,
            crate::i18n::text("msg.9878f43bfbba2a02")
        );
        let snapshot = Owned(raw);
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        ensure!(
            Thread32First(snapshot.0, &mut entry) != 0,
            crate::i18n::text("msg.4fdffcfc6fc5a3dc")
        );
        let mut threads = Vec::new();
        loop {
            if entry.th32OwnerProcessID == pid {
                threads.push(entry.th32ThreadID);
                ensure!(
                    threads.len() <= 1,
                    crate::i18n::text("msg.ee115aae1712ac84")
                );
            }
            if Thread32Next(snapshot.0, &mut entry) == 0 {
                ensure!(
                    GetLastError() == ERROR_NO_MORE_FILES,
                    crate::i18n::text("msg.d20711ade8c12c0d")
                );
                break;
            }
        }
        ensure!(
            threads.len() == 1,
            crate::i18n::text("msg.ccedd5f33225c5bb")
        );
        let raw = OpenThread(
            THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
            0,
            threads[0],
        );
        ensure!(!raw.is_null(), crate::i18n::text("msg.898cee463a39eac9"));
        let thread = Owned(raw);
        ensure!(
            GetProcessIdOfThread(thread.0) == pid,
            crate::i18n::text("msg.f9b0098d1c544b4a")
        );
        let process = child
            .raw_handle()
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.c9827a9260f9eee6")))?;
        let mut exit = 0;
        ensure!(
            GetExitCodeProcess(process as _, &mut exit) != 0 && exit == 259,
            crate::i18n::text("msg.9e20b6d2330af892")
        );
        ensure!(
            ResumeThread(thread.0) == 1,
            crate::i18n::text("msg.4741793241db8f3a")
        );
    }
    Ok(())
}

