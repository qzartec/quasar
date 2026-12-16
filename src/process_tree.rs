#[cfg(not(windows))]
use anyhow::bail;
use anyhow::{Context, Result};
#[cfg(windows)]
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};

pub struct ProcessTree {
    #[cfg(windows)]
    _handle: OwnedHandle,
}
#[cfg_attr(not(test), allow(dead_code))]
impl ProcessTree {
    #[cfg(windows)]
    fn create_job() -> Result<Self> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error())
                    .context(crate::i18n::text("msg.70193f191591f93c"));
            }
            let handle = OwnedHandle::from_raw_handle(handle as _);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle.as_raw_handle() as _,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(std::io::Error::last_os_error())
                    .context(crate::i18n::text("msg.7b7b0721631da5ec"));
            }
            Ok(Self { _handle: handle })
        }
    }

    #[cfg(windows)]
    pub fn add_handle(&self, process: BorrowedHandle<'_>) -> Result<()> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let assigned = unsafe {
            AssignProcessToJobObject(
                self._handle.as_raw_handle() as _,
                process.as_raw_handle() as _,
            )
        };
        if assigned == 0 {
            return Err(std::io::Error::last_os_error())
                .context(crate::i18n::text("msg.32ba70bdb0c5b43b"));
        }
        Ok(())
    }

    #[allow(dead_code)]
    #[cfg(windows)]
    pub fn attach_handle(process: BorrowedHandle<'_>) -> Result<Self> {
        let tree = Self::create_job()?;
        tree.add_handle(process)
            .context(crate::i18n::text("msg.40e57a4cc3ee35cc"))?;
        Ok(tree)
    }

    #[allow(dead_code)]
    #[cfg(windows)]
    pub fn spawn(command: &mut std::process::Command) -> Result<(std::process::Child, Self)> {
        Self::spawn_with_flags(command, 0)
    }

    #[cfg(windows)]
    pub fn spawn_with_flags(
        command: &mut std::process::Command,
        creation_flags: u32,
    ) -> Result<(std::process::Child, Self)> {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_SUSPENDED;
        let tree = Self::create_job()?;
        command.creation_flags(creation_flags | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        if let Err(error) = tree.add_handle(child.as_handle()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error).context(crate::i18n::text("msg.40e57a4cc3ee35cc"));
        }
        if let Err(error) = resume_process_threads(child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((child, tree))
    }

    #[cfg(windows)]
    pub fn add_pid(&self, pid: u32) -> Result<()> {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };
        unsafe {
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return Err(std::io::Error::last_os_error())
                    .context(crate::i18n::text("msg.17b202fd61b31f8d"));
            }
            let process = OwnedHandle::from_raw_handle(process as _);
            self.add_handle(process.as_handle())
        }
    }
    #[cfg(windows)]
    pub fn attach_pid(pid: u32) -> Result<Self> {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };
        let tree = Self::create_job()?;
        unsafe {
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return Err(std::io::Error::last_os_error())
                    .context(crate::i18n::text("msg.822de327b7e222d1"));
            }
            let process = OwnedHandle::from_raw_handle(process as _);
            tree.add_handle(process.as_handle())
                .context(crate::i18n::text("msg.40e57a4cc3ee35cc"))?;
            Ok(tree)
        }
    }
    #[cfg(windows)]
    pub(crate) fn confirm_empty(&self) -> Result<()> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe {
            QueryInformationJobObject(
                self._handle.as_raw_handle() as _,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as _,
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error()).context("Browser job accounting failed");
        }
        anyhow::ensure!(
            info.ActiveProcesses == 0,
            crate::browser::runtime::internal_failure(
                "Browser job is not empty before cache cleanup",
                "msg.49451d9476b706a7"
            )
        );
        Ok(())
    }
    #[cfg(windows)]
    pub(crate) fn terminate_and_wait(&self, timeout: std::time::Duration) -> Result<()> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject, TerminateJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        unsafe {
            if TerminateJobObject(self._handle.as_raw_handle() as _, 1) == 0 {
                return Err(std::io::Error::last_os_error())
                    .context("Browser job termination failed");
            }
            let deadline = std::time::Instant::now() + timeout;
            loop {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                if QueryInformationJobObject(
                    self._handle.as_raw_handle() as _,
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as _,
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                ) == 0
                {
                    return Err(std::io::Error::last_os_error())
                        .context("Browser job accounting failed");
                }
                if info.ActiveProcesses == 0 {
                    return Ok(());
                }
                anyhow::ensure!(
                    std::time::Instant::now() < deadline,
                    crate::browser::runtime::internal_failure(
                        "Browser job did not become empty before cleanup deadline",
                        "msg.6bc850df1d4b3c06"
                    )
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
    
    #[cfg(not(windows))]
    pub fn attach_pid(_pid: u32) -> Result<Self> {
        bail!(crate::i18n::text("msg.f45652c6ead61a23"));
    }
}

#[cfg(windows)]
fn resume_process_threads(pid: u32) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error())
                .context("Failed to enumerate threads for suspended child");
        }
        let _snapshot = OwnedHandle::from_raw_handle(snapshot as _);
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = 0usize;
        if Thread32First(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if thread.is_null() {
                        return Err(std::io::Error::last_os_error())
                            .context("Failed to open primary thread of suspended child");
                    }
                    let _thread = OwnedHandle::from_raw_handle(thread as _);
                    if ResumeThread(thread) == u32::MAX {
                        return Err(std::io::Error::last_os_error())
                            .context("Failed to resume suspended child thread");
                    }
                    resumed += 1;
                }
                if Thread32Next(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        anyhow::ensure!(resumed > 0, "No threads found to resume for child PID {pid}");
        Ok(())
    }
}

pub fn run_stdio_child(command: std::process::Command) -> Result<()> {
    run_piped_child(command, std::io::stdin(), std::io::stdout())
}
fn run_piped_child(
    mut command: std::process::Command,
    input: impl std::io::Read + Send + 'static,
    output: impl std::io::Write + Send + 'static,
) -> Result<()> {
    use std::{
        io::Read,
        process::Stdio,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
        time::Duration,
    };
    struct ChildGuard {
        child: std::process::Child,
        terminated: bool,
        reaped: bool,
        #[cfg(windows)]
        process_tree: Option<ProcessTree>,
    }
    impl ChildGuard {
        fn terminate_tree(&mut self) {
            if self.terminated {
                return;
            }
            self.terminated = true;
            #[cfg(windows)]
            {
                self.process_tree.take();
            }
            #[cfg(unix)]
            if !self.reaped {
                let pid = self.child.id();
                if pid > 0 {
                    unsafe {
                        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                    }
                }
            }
            if !self.reaped {
                let _ = self.child.kill();
                let _ = self.child.wait();
                self.reaped = true;
            }
        }
    }
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            self.terminate_tree();
        }
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    #[cfg(windows)]
    let mut child = {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let (spawned, tree) = ProcessTree::spawn_with_flags(&mut command, CREATE_NO_WINDOW)
            .context(crate::i18n::text("msg.9e07ff26a6c86714"))?;
        ChildGuard {
            child: spawned,
            terminated: false,
            reaped: false,
            process_tree: Some(tree),
        }
    };
    #[cfg(not(windows))]
    let mut child = {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let spawned = command
            .spawn()
            .context(crate::i18n::text("msg.9e07ff26a6c86714"))?;
        ChildGuard {
            child: spawned,
            terminated: false,
            reaped: false,
        }
    };
    let mut child_input = child
        .child
        .stdin
        .take()
        .context(crate::i18n::text("msg.0b1e990843769df5"))?;
    let mut child_output = child
        .child
        .stdout
        .take()
        .context(crate::i18n::text("msg.d35379562b9d6132"))?;
    let downstream_broken = Arc::new(AtomicBool::new(false));
    std::thread::Builder::new()
        .name("proxy-child-input".into())
        .spawn(move || {
            let mut input = input;
            let _ = std::io::copy(&mut input, &mut child_input);
            drop(child_input);
        })
        .context(crate::i18n::text("msg.ae58a5fcab6b3974"))?;
    let output_broken = downstream_broken.clone();
    let output_writing = Arc::new(AtomicBool::new(false));
    let output_writing_flag = output_writing.clone();
    let (output_done_tx, output_done_rx) = mpsc::channel();
    let output_thread = std::thread::Builder::new()
        .name("proxy-child-output".into())
        .spawn(move || {
            let mut output = output;
            let mut bytes = [0u8; 32768];
            loop {
                match child_output.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => {
                        output_writing_flag.store(true, Ordering::Release);
                        let write_res = output
                            .write_all(&bytes[..count])
                            .and_then(|_| output.flush());
                        output_writing_flag.store(false, Ordering::Release);
                        if write_res.is_err() {
                            output_broken.store(true, Ordering::Release);
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = output_done_tx.send(());
        })
        .context(crate::i18n::text("msg.04cf9967bff88a15"))?;
    const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
    loop {
        if let Some(status) = child
            .child
            .try_wait()
            .context(crate::i18n::text("msg.fe8900af98d417bf"))?
        {
            child.reaped = true;
            loop {
                if output_done_rx.recv_timeout(OUTPUT_DRAIN_TIMEOUT).is_ok() {
                    let _ = output_thread.join();
                    break;
                }
                if output_writing.load(Ordering::Acquire) {
                    continue;
                }
                child.terminate_tree();
                if output_done_rx.recv_timeout(OUTPUT_DRAIN_TIMEOUT).is_ok() {
                    let _ = output_thread.join();
                }
                break;
            }
            anyhow::ensure!(
                status.success(),
                crate::tr_format!("msg.766f119974207bb1", status = status)
            );
            return Ok(());
        }
        if downstream_broken.load(Ordering::Acquire) {
            child.terminate_tree();
            if output_done_rx.recv_timeout(OUTPUT_DRAIN_TIMEOUT).is_ok() {
                let _ = output_thread.join();
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}




