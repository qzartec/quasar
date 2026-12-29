use anyhow::{ensure, Result};

#[derive(Clone, Copy, Debug)]
pub struct SpawnOptions {
    pub stdin_piped: bool,
    pub stdout_piped: bool,
    pub stderr_piped: bool,
    pub clear_env: bool,
}

impl Default for SpawnOptions {
    fn default() -> Self {
        Self {
            stdin_piped: false,
            stdout_piped: true,
            stderr_piped: false,
            clear_env: false,
        }
    }
}

#[cfg_attr(not(any(unix, test)), allow(dead_code))]
pub(crate) fn should_kill_process_group(pgid: Option<i32>, reaped: bool) -> bool {
    !reaped && pgid.is_some_and(|id| id > 1)
}

#[cfg(windows)]
mod win_pipes {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    enum ReaderState {
        Idle(std::io::PipeReader),
        Reading(tokio::task::JoinHandle<(std::io::PipeReader, std::io::Result<Vec<u8>>)>),
    }

    pub struct ChildPipeReader {
        state: Option<ReaderState>,
    }

    impl ChildPipeReader {
        pub(super) fn new(pipe: std::io::PipeReader) -> Self {
            Self {
                state: Some(ReaderState::Idle(pipe)),
            }
        }
    }

    impl tokio::io::AsyncRead for ChildPipeReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            loop {
                match self.state.take() {
                    None => return Poll::Ready(Ok(())),
                    Some(ReaderState::Idle(mut pipe)) => {
                        let max_len = buf.remaining().min(8192);
                        let handle = tokio::task::spawn_blocking(move || {
                            let mut tmp = vec![0u8; max_len];
                            let res = std::io::Read::read(&mut pipe, &mut tmp).map(|n| {
                                tmp.truncate(n);
                                tmp
                            });
                            (pipe, res)
                        });
                        self.state = Some(ReaderState::Reading(handle));
                    }
                    Some(ReaderState::Reading(mut handle)) => match Pin::new(&mut handle).poll(cx) {
                        Poll::Pending => {
                            self.state = Some(ReaderState::Reading(handle));
                            return Poll::Pending;
                        }
                        Poll::Ready(Ok((pipe, Ok(data)))) => {
                            buf.put_slice(&data);
                            self.state = Some(ReaderState::Idle(pipe));
                            return Poll::Ready(Ok(()));
                        }
                        Poll::Ready(Ok((pipe, Err(err)))) => {
                            self.state = Some(ReaderState::Idle(pipe));
                            return Poll::Ready(Err(err));
                        }
                        Poll::Ready(Err(_)) => {
                            return Poll::Ready(Err(std::io::Error::other(
                                "pipe reader task failed",
                            )));
                        }
                    },
                }
            }
        }
    }

    enum WriterState {
        Idle(std::io::PipeWriter),
        Writing(tokio::task::JoinHandle<(std::io::PipeWriter, std::io::Result<usize>)>),
    }

    pub struct ChildPipeWriter {
        state: Option<WriterState>,
    }

    impl ChildPipeWriter {
        pub(super) fn new(pipe: std::io::PipeWriter) -> Self {
            Self {
                state: Some(WriterState::Idle(pipe)),
            }
        }
    }

    impl tokio::io::AsyncWrite for ChildPipeWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if buf.is_empty() {
                return Poll::Ready(Ok(0));
            }
            loop {
                match self.state.take() {
                    None => {
                        return Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "pipe closed",
                        )));
                    }
                    Some(WriterState::Idle(mut pipe)) => {
                        let chunk = buf[..buf.len().min(8192)].to_vec();
                        let handle = tokio::task::spawn_blocking(move || {
                            let res = std::io::Write::write(&mut pipe, &chunk);
                            (pipe, res)
                        });
                        self.state = Some(WriterState::Writing(handle));
                    }
                    Some(WriterState::Writing(mut handle)) => match Pin::new(&mut handle).poll(cx) {
                        Poll::Pending => {
                            self.state = Some(WriterState::Writing(handle));
                            return Poll::Pending;
                        }
                        Poll::Ready(Ok((pipe, res))) => {
                            self.state = Some(WriterState::Idle(pipe));
                            return Poll::Ready(res);
                        }
                        Poll::Ready(Err(_)) => {
                            return Poll::Ready(Err(std::io::Error::other(
                                "pipe writer task failed",
                            )));
                        }
                    },
                }
            }
        }

        fn poll_flush(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            match self.state.take() {
                Some(WriterState::Writing(mut handle)) => match Pin::new(&mut handle).poll(cx) {
                    Poll::Pending => {
                        self.state = Some(WriterState::Writing(handle));
                        Poll::Pending
                    }
                    Poll::Ready(Ok((pipe, Ok(_)))) => {
                        self.state = Some(WriterState::Idle(pipe));
                        Poll::Ready(Ok(()))
                    }
                    Poll::Ready(Ok((pipe, Err(err)))) => {
                        self.state = Some(WriterState::Idle(pipe));
                        Poll::Ready(Err(err))
                    }
                    Poll::Ready(Err(_)) => {
                        Poll::Ready(Err(std::io::Error::other("pipe writer task failed")))
                    }
                },
                other => {
                    self.state = other;
                    Poll::Ready(Ok(()))
                }
            }
        }

        fn poll_shutdown(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            match self.state.take() {
                Some(WriterState::Writing(mut handle)) => match Pin::new(&mut handle).poll(cx) {
                    Poll::Pending => {
                        self.state = Some(WriterState::Writing(handle));
                        Poll::Pending
                    }
                    Poll::Ready(Ok((_pipe, Ok(_)))) => Poll::Ready(Ok(())),
                    Poll::Ready(Ok((_pipe, Err(err)))) => Poll::Ready(Err(err)),
                    Poll::Ready(Err(_)) => {
                        Poll::Ready(Err(std::io::Error::other("pipe writer task failed")))
                    }
                },
                _ => Poll::Ready(Ok(())),
            }
        }
    }
}

#[cfg(windows)]
pub struct ManagedChild {
    pub stdin: Option<win_pipes::ChildPipeWriter>,
    pub stdout: Option<win_pipes::ChildPipeReader>,
    pub stderr: Option<win_pipes::ChildPipeReader>,
    _job: super::CliProcessTree,
    initial_thread: Option<std::os::windows::io::OwnedHandle>,
    process: std::os::windows::io::OwnedHandle,
    pid: u32,
    reaped: bool,
}

#[cfg(windows)]
impl ManagedChild {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn id(&self) -> Option<u32> {
        (!self.reaped).then_some(self.pid)
    }

    

    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use std::os::windows::process::ExitStatusExt;
        use windows_sys::Win32::{
            Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE},
            System::Threading::{
                GetCurrentProcess, GetExitCodeProcess, WaitForSingleObject, INFINITE,
            },
        };

        let mut dup: HANDLE = std::ptr::null_mut();
        // SAFETY: `self.process` is a valid owned process handle; duplicating it into the current process yields an independent owned handle for the blocking wait task.
        let ok = unsafe {
            let current = GetCurrentProcess();
            DuplicateHandle(
                current,
                self.process.as_raw_handle() as _,
                current,
                &mut dup,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 || dup.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `DuplicateHandle` succeeded and returned a unique owned handle `dup`.
        let wait_handle = unsafe { OwnedHandle::from_raw_handle(dup as _) };
        let code = tokio::task::spawn_blocking(move || -> std::io::Result<u32> {
            // SAFETY: `wait_handle` is a valid owned process handle for the duration of this call.
            let waited = unsafe { WaitForSingleObject(wait_handle.as_raw_handle() as _, INFINITE) };
            if waited != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut exit_code = 0u32;
            // SAFETY: `wait_handle` is a valid owned process handle and `exit_code` is writable.
            if unsafe { GetExitCodeProcess(wait_handle.as_raw_handle() as _, &mut exit_code) } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(exit_code)
        })
        .await
        .map_err(|_| std::io::Error::other("process wait task failed"))??;
        self.reaped = true;
        Ok(std::process::ExitStatus::from_raw(code))
    }

    pub async fn kill(&mut self) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::TerminateProcess;

        if !self.reaped {
            // SAFETY: `self.process` is a valid owned process handle with terminate rights.
            let _ = unsafe { TerminateProcess(self.process.as_raw_handle() as _, 1) };
            let _ = self.wait().await?;
        }
        Ok(())
    }
}

#[cfg(unix)]
pub struct ManagedChild {
    pub stdin: Option<tokio::process::ChildStdin>,
    pub stdout: Option<tokio::process::ChildStdout>,
    pub stderr: Option<tokio::process::ChildStderr>,
    child: tokio::process::Child,
    pgid: Option<i32>,
    reaped: bool,
}

#[cfg(unix)]
impl ManagedChild {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn id(&self) -> Option<u32> {
        if self.reaped {
            None
        } else {
            self.child.id()
        }
    }

    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.child.wait().await?;
        self.reaped = true;
        Ok(status)
    }

    pub async fn kill(&mut self) -> std::io::Result<()> {
        if !self.reaped {
            self.child.kill().await?;
            self.reaped = true;
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for ManagedChild {
    fn drop(&mut self) {
        if should_kill_process_group(self.pgid, self.reaped) {
            if let Some(pgid) = self.pgid {
                // SAFETY: `pgid > 1` is the dedicated process group created for this child and the child has not been reaped yet.
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }
        }
    }
}

#[cfg(not(any(windows, unix)))]
pub struct ManagedChild {
    pub stdin: Option<tokio::process::ChildStdin>,
    pub stdout: Option<tokio::process::ChildStdout>,
    pub stderr: Option<tokio::process::ChildStderr>,
    child: tokio::process::Child,
}

#[cfg(not(any(windows, unix)))]
impl ManagedChild {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait().await
    }

    pub async fn kill(&mut self) -> std::io::Result<()> {
        self.child.kill().await
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn spawn(command: &mut tokio::process::Command) -> Result<ManagedChild> {
    spawn_with_options(command, SpawnOptions::default())
}

pub fn spawn_with_options(
    command: &mut tokio::process::Command,
    options: SpawnOptions,
) -> Result<ManagedChild> {
    #[cfg(windows)]
    {
        let mut child = spawn_suspended(command, options)?;
        resume_initial_thread(&mut child)?;
        Ok(child)
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let _ = options;
        command.kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command
            .spawn()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.880e94ca02aa0975")))?;
        let pgid = child.id().and_then(|id| i32::try_from(id).ok());
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        Ok(ManagedChild {
            stdin,
            stdout,
            stderr,
            child,
            pgid,
            reaped: false,
        })
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = options;
        command.kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.880e94ca02aa0975")))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        Ok(ManagedChild {
            stdin,
            stdout,
            stderr,
            child,
        })
    }
}

#[cfg(windows)]
fn push_windows_arg(cmdline: &mut Vec<u16>, arg: &std::ffi::OsStr) {
    use std::os::windows::ffi::OsStrExt;
    let units: Vec<u16> = arg.encode_wide().collect();
    let needs_quotes = units.is_empty()
        || units
            .iter()
            .any(|&u| u == b' ' as u16 || u == b'\t' as u16 || u == b'"' as u16);
    if !needs_quotes {
        cmdline.extend_from_slice(&units);
        return;
    }
    cmdline.push(b'"' as u16);
    let mut backslashes = 0usize;
    for unit in units {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            for _ in 0..(backslashes * 2 + 1) {
                cmdline.push(b'\\' as u16);
            }
            cmdline.push(b'"' as u16);
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                cmdline.push(b'\\' as u16);
            }
            cmdline.push(unit);
            backslashes = 0;
        }
    }
    for _ in 0..(backslashes * 2) {
        cmdline.push(b'\\' as u16);
    }
    cmdline.push(b'"' as u16);
}

#[cfg(windows)]
fn build_windows_command_line(cmd: &std::process::Command) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut cmdline = Vec::new();
    let program: Vec<u16> = cmd.get_program().encode_wide().collect();
    let quote_program = program.is_empty()
        || program
            .iter()
            .any(|&u| u == b' ' as u16 || u == b'\t' as u16);
    if quote_program && !program.contains(&(b'"' as u16)) {
        cmdline.push(b'"' as u16);
        cmdline.extend_from_slice(&program);
        cmdline.push(b'"' as u16);
    } else {
        cmdline.extend_from_slice(&program);
    }
    for arg in cmd.get_args() {
        cmdline.push(b' ' as u16);
        push_windows_arg(&mut cmdline, arg);
    }
    cmdline.push(0);
    cmdline
}

#[cfg(windows)]
fn build_windows_env_block(
    cmd: &std::process::Command,
    clear_env: bool,
) -> Option<Vec<u16>> {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt;

    if !clear_env && cmd.get_envs().next().is_none() {
        return None;
    }
    let mut vars: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    if !clear_env {
        for (key, value) in std::env::vars_os() {
            let sort_key = key.to_string_lossy().to_uppercase();
            vars.insert(sort_key, (key, value));
        }
    }
    for (key, value) in cmd.get_envs() {
        let sort_key = key.to_string_lossy().to_uppercase();
        if let Some(val) = value {
            vars.insert(sort_key, (key.to_os_string(), val.to_os_string()));
        } else {
            vars.remove(&sort_key);
        }
    }
    let mut block = Vec::new();
    for (key, value) in vars.into_values() {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Some(block)
}

#[cfg(windows)]
fn set_handle_inheritable(handle: *mut std::ffi::c_void) -> Result<()> {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    // SAFETY: `handle` is a valid owned OS handle created in this function before child spawn.
    let ok = unsafe { SetHandleInformation(handle as _, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    ensure!(ok != 0, crate::i18n::text("msg.99f80e6d061fc528"));
    Ok(())
}

#[cfg(windows)]
fn open_nul_handle() -> Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("NUL")
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.99f80e6d061fc528")))
}

#[cfg(windows)]
fn spawn_suspended(
    command: &mut tokio::process::Command,
    options: SpawnOptions,
) -> Result<ManagedChild> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{
        TerminateProcess, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
        PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateProcessW(
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *const std::ffi::c_void,
            lp_thread_attributes: *const std::ffi::c_void,
            b_inherit_handles: i32,
            dw_creation_flags: u32,
            lp_environment: *const std::ffi::c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const STARTUPINFOW,
            lp_process_information: *mut PROCESS_INFORMATION,
        ) -> i32;
    }

    let std_cmd = command.as_std();
    let mut cmdline = build_windows_command_line(std_cmd);
    let env_block = build_windows_env_block(std_cmd, options.clear_env);
    let cwd_wide: Option<Vec<u16>> = std_cmd.get_current_dir().map(|dir| {
        dir.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    });

    enum ChildStdHandle {
        Reader(std::io::PipeReader),
        Writer(std::io::PipeWriter),
        Nul(std::fs::File),
    }
    impl ChildStdHandle {
        fn as_raw(&self) -> *mut std::ffi::c_void {
            match self {
                Self::Reader(h) => h.as_raw_handle(),
                Self::Writer(h) => h.as_raw_handle(),
                Self::Nul(h) => h.as_raw_handle(),
            }
        }
    }

    let (parent_stdin, child_stdin) = if options.stdin_piped {
        let (r, w) = std::io::pipe()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.99f80e6d061fc528")))?;
        (
            Some(win_pipes::ChildPipeWriter::new(w)),
            ChildStdHandle::Reader(r),
        )
    } else {
        (None, ChildStdHandle::Nul(open_nul_handle()?))
    };
    let (parent_stdout, child_stdout) = if options.stdout_piped {
        let (r, w) = std::io::pipe()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.99f80e6d061fc528")))?;
        (
            Some(win_pipes::ChildPipeReader::new(r)),
            ChildStdHandle::Writer(w),
        )
    } else {
        (None, ChildStdHandle::Nul(open_nul_handle()?))
    };
    let (parent_stderr, child_stderr) = if options.stderr_piped {
        let (r, w) = std::io::pipe()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.99f80e6d061fc528")))?;
        (
            Some(win_pipes::ChildPipeReader::new(r)),
            ChildStdHandle::Writer(w),
        )
    } else {
        (None, ChildStdHandle::Nul(open_nul_handle()?))
    };

    set_handle_inheritable(child_stdin.as_raw())?;
    set_handle_inheritable(child_stdout.as_raw())?;
    set_handle_inheritable(child_stderr.as_raw())?;

    // SAFETY: `STARTUPINFOW` and `PROCESS_INFORMATION` are plain C structs safe to zero-initialize.
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = child_stdin.as_raw() as _;
    si.hStdOutput = child_stdout.as_raw() as _;
    si.hStdError = child_stderr.as_raw() as _;
    // SAFETY: `PROCESS_INFORMATION` is a plain C struct safe to zero-initialize.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    let mut flags = CREATE_NO_WINDOW | CREATE_SUSPENDED;
    if env_block.is_some() {
        flags |= CREATE_UNICODE_ENVIRONMENT;
    }

    // SAFETY: `cmdline` is a mutable NUL-terminated UTF-16 buffer, optional `env_block` and `cwd_wide` are NUL-terminated UTF-16 buffers valid for this call, and `si`/`pi` point to initialized stack structs.
    let created = unsafe {
        CreateProcessW(
            std::ptr::null(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            flags,
            env_block
                .as_ref()
                .map_or(std::ptr::null(), |block| block.as_ptr().cast()),
            cwd_wide
                .as_ref()
                .map_or(std::ptr::null(), |dir| dir.as_ptr()),
            &si,
            &mut pi,
        )
    };
    drop(child_stdin);
    drop(child_stdout);
    drop(child_stderr);

    ensure!(
        created != 0 && !pi.hProcess.is_null() && !pi.hThread.is_null(),
        crate::i18n::text("msg.99f80e6d061fc528")
    );

    // SAFETY: `CreateProcessW` succeeded and transferred ownership of `pi.hProcess` and `pi.hThread` to this caller.
    let process = unsafe { OwnedHandle::from_raw_handle(pi.hProcess as _) };
    // SAFETY: `CreateProcessW` succeeded and transferred ownership of `pi.hThread` to this caller.
    let initial_thread = unsafe { OwnedHandle::from_raw_handle(pi.hThread as _) };

    let job = match super::CliProcessTree::attach_raw_handle(process.as_raw_handle()) {
        Ok(job) => job,
        Err(error) => {
            // SAFETY: `process` is a valid owned process handle created suspended above.
            unsafe {
                TerminateProcess(process.as_raw_handle() as _, 1);
            }
            return Err(error);
        }
    };

    Ok(ManagedChild {
        stdin: parent_stdin,
        stdout: parent_stdout,
        stderr: parent_stderr,
        _job: job,
        initial_thread: Some(initial_thread),
        process,
        pid: pi.dwProcessId,
        reaped: false,
    })
}

#[cfg(windows)]
fn resume_initial_thread(child: &mut ManagedChild) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::ResumeThread;

    let thread = child
        .initial_thread
        .take()
        .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.898cee463a39eac9")))?;
    // SAFETY: `thread` is the valid owned initial thread handle returned by `CreateProcessW` and will be closed on drop.
    let previous = unsafe { ResumeThread(thread.as_raw_handle() as _) };
    ensure!(
        previous != u32::MAX && previous >= 1,
        crate::i18n::text("msg.4741793241db8f3a")
    );
    Ok(())
}




