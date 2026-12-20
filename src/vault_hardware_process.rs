use super::*;
use std::{
    io::{self, Write},
    os::windows::{
        io::{AsHandle, AsRawHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
};
use windows_sys::Win32::{
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
    System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW},
};

pub(crate) const HELPER_ARG: &str = "--vault-hardware-stdio";
const POLICY_REJECTED: i32 = 2;
const OPERATION_FAILED: i32 = 3;
const TIMEOUT: Duration = Duration::from_secs(90);
const MAX_RESULT: usize = 512;

struct Helper(Child);

impl Drop for Helper {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            unsafe { WaitForSingleObject(self.0.as_raw_handle() as _, 250) };
        }
    }
}

pub(super) fn crypt(
    provider: Provider,
    key: &str,
    input: &[u8],
    decrypt: bool,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<Vec<u8>>> {
    check_cancelled()?;
    let unavailable = || anyhow::anyhow!(crate::i18n::text(HARDWARE_ERROR));
    let exe = std::env::current_exe().map_err(|_| unavailable())?;
    let mut command = Command::new(exe);
    
    #[cfg(not(test))]
    let mock = false;
    if !mock {
        command.arg(HELPER_ARG);
    }
    let deadline = Instant::now() + TIMEOUT;
    let mut helper = Helper(command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|_| unavailable())?);
    let job = crate::process_tree::ProcessTree::attach_pid(helper.0.id())
        .map_err(|_| unavailable())?;
    check_cancelled()?;

    let mut pipe = helper.0.stdin.take().ok_or_else(unavailable)?;
    let provider_byte = match provider { Provider::SmartCard => 0, Provider::Tpm => 1 };
    pipe.write_all(&[provider_byte, u8::from(decrypt)]).map_err(|_| unavailable())?;
    pipe.write_all(&(key.len() as u16).to_le_bytes()).map_err(|_| unavailable())?;
    pipe.write_all(&(input.len() as u16).to_le_bytes()).map_err(|_| unavailable())?;
    pipe.write_all(key.as_bytes()).map_err(|_| unavailable())?;
    pipe.write_all(input).map_err(|_| unavailable())?;
    drop(pipe);
    

    let status = loop {
        check_cancelled()?;
        if let Some(status) = helper.0.try_wait().map_err(|_| unavailable())? {
            break status;
        }
        anyhow::ensure!(Instant::now() < deadline, crate::i18n::text("msg.87fac3cf2998037d"));
        thread::sleep(Duration::from_millis(20));
    };
    drop(job);
    if status.code() == Some(POLICY_REJECTED) {
        bail!(crate::i18n::text(KEY_POLICY_ERROR));
    }
    anyhow::ensure!(status.success(), crate::i18n::text(HARDWARE_ERROR));
    let mut result = Zeroizing::new(Vec::with_capacity(MAX_RESULT + 1));
    helper.0.stdout.take().ok_or_else(unavailable)?.take((MAX_RESULT + 1) as u64)
        .read_to_end(&mut result).map_err(|_| unavailable())?;
    let valid = if decrypt { result.len() == 32 } else { (256..=MAX_RESULT).contains(&result.len()) };
    anyhow::ensure!(valid, crate::i18n::text(HARDWARE_ERROR));
    check_cancelled()?;
    Ok(result)
}

struct Request {
    provider: Provider,
    key: String,
    input: Zeroizing<Vec<u8>>,
    decrypt: bool,
}

fn read_request(mut input: impl Read) -> Result<Request> {
    let mut header = [0; 6];
    input.read_exact(&mut header)?;
    let provider = match header[0] {
        0 => Provider::SmartCard,
        1 => Provider::Tpm,
        _ => bail!("invalid hardware provider"),
    };
    let size = u16::from_le_bytes([header[4], header[5]]) as usize;
    let decrypt = match header[1] {
        0 if size == 32 => false,
        1 if (256..=MAX_RESULT).contains(&size) => true,
        _ => bail!("invalid hardware request"),
    };
    let name_len = u16::from_le_bytes([header[2], header[3]]) as usize;
    anyhow::ensure!((1..=256).contains(&name_len));
    let mut key = vec![0; name_len];
    input.read_exact(&mut key)?;
    let key = String::from_utf8(key)?;
    anyhow::ensure!(valid_key_name(&key));
    let mut bytes = Zeroizing::new(vec![0; size]);
    input.read_exact(&mut bytes)?;
    anyhow::ensure!(input.read(&mut [0])? == 0);
    Ok(Request { provider, key, input: bytes, decrypt })
}

fn stdio_file(stream: impl AsHandle) -> Result<File> {
    let handle = stream.as_handle();
    anyhow::ensure!(unsafe { GetFileType(handle.as_raw_handle() as _) } == FILE_TYPE_PIPE);
    Ok(File::from(handle.try_clone_to_owned()?))
}

pub(crate) fn run_helper() -> i32 {
    let (Ok(input), Ok(mut output)) = (stdio_file(io::stdin()), stdio_file(io::stdout())) else {
        return OPERATION_FAILED;
    };
    let Ok(request) = read_request(input) else {
        return OPERATION_FAILED;
    };
    let result = platform::crypt(request.provider, &request.key, &request.input, request.decrypt);
    drop(request);
    match result {
        Ok(bytes) => if output.write_all(&bytes).is_ok() { 0 } else { OPERATION_FAILED },
        Err(platform::Failure::UnsuitableKey) => POLICY_REJECTED,
        Err(platform::Failure::Unavailable) => OPERATION_FAILED,
    }
}




