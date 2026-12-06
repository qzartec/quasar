use std::{
    ffi::c_void,
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::{self, NonNull},
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        },
        GetTokenInformation, IsValidSid, SECURITY_ATTRIBUTES, TOKEN_GROUPS, TOKEN_QUERY, TokenLogonSid,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

struct LocalAllocation(NonNull<c_void>);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: The allocation came from a Windows API with LocalFree ownership.
        unsafe { LocalFree(self.0.as_ptr()) };
    }
}

fn last_error_if_false(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn current_logon_sid() -> io::Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: token points to an output slot and the process pseudo-handle is valid.
    last_error_if_false(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: OpenProcessToken returned a new closeable handle.
    let _handle = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut needed = 0;
    // SAFETY: This is the documented size query with an empty output buffer.
    let result = unsafe { GetTokenInformation(token, TokenLogonSid, ptr::null_mut(), 0, &mut needed) };
    let error = io::Error::last_os_error();
    if result != 0 || error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
        return Err(error);
    }
    if (needed as usize) < std::mem::size_of::<TOKEN_GROUPS>() || needed > 65_536 {
        return Err(io::Error::other("unexpected token logon group size"));
    }

    let mut storage = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: The pointer is aligned and the allocation contains at least needed bytes.
    last_error_if_false(unsafe {
        GetTokenInformation(token, TokenLogonSid, storage.as_mut_ptr().cast(), needed, &mut needed)
    })?;
    // SAFETY: The kernel initialized a TOKEN_GROUPS header in the aligned buffer.
    let groups = unsafe { &*storage.as_ptr().cast::<TOKEN_GROUPS>() };
    if groups.GroupCount != 1 {
        return Err(io::Error::other("expected one token logon group"));
    }
    let sid = groups.Groups[0].Sid;
    // SAFETY: sid points into storage and was supplied by GetTokenInformation.
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
        return Err(io::Error::other("invalid logon SID"));
    }
    let mut sid_text = ptr::null_mut();
    // SAFETY: sid is a validated SID and sid_text is an output slot.
    last_error_if_false(unsafe { ConvertSidToStringSidW(sid, &mut sid_text) })?;
    let allocation =
        LocalAllocation(NonNull::new(sid_text.cast()).ok_or_else(|| io::Error::other("missing string SID"))?);
    // Logon SIDs are ASCII, short and NUL-terminated per the Win32 conversion API.
    // SAFETY: Windows owns the returned UTF-16 string until LocalFree on this scope.
    let text: Vec<u16> = unsafe { (0..).map(|i| *sid_text.add(i)).take_while(|ch| *ch != 0).collect() };
    drop(allocation);
    String::from_utf16(&text).map_err(io::Error::other)
}

fn local_pipe_security() -> io::Result<LocalAllocation> {
    let logon = current_logon_sid()?;
    let descriptor: Vec<_> = format!("D:P(A;;GA;;;{logon})\0").encode_utf16().collect();
    let mut binary = ptr::null_mut();
    // SAFETY: The SDDL input is NUL-terminated and binary is a valid output slot.
    last_error_if_false(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            descriptor.as_ptr(),
            SDDL_REVISION_1,
            &mut binary,
            ptr::null_mut(),
        )
    })?;
    NonNull::new(binary)
        .map(LocalAllocation)
        .ok_or_else(|| io::Error::other("missing pipe security descriptor"))
}

pub(super) fn create_local_pipe(label: &str) -> io::Result<NamedPipeServer> {
    if !label
        .strip_prefix("BATAT-RDP-DVC-")
        .is_some_and(|tag| tag.len() == 32 && tag.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid private pipe name"));
    }
    let security = local_pipe_security()?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0.as_ptr(),
        bInheritHandle: 0,
    };
    // SAFETY: attributes and its descriptor are valid for CreateNamedPipeW. The API
    // consumes the descriptor during the call and retains no borrowed pointers.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                format!(r"\\.\pipe\{label}"),
                (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::windows::named_pipe::ClientOptions,
    };

    #[test]
    fn private_pipe_is_exclusive_and_round_trips_for_current_logon() {
        let name = format!("BATAT-RDP-DVC-{}", uuid::Uuid::new_v4().simple());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(create_local_pipe(r"bad\path").is_err());
            let mut server = create_local_pipe(&name).unwrap();
            assert!(create_local_pipe(&name).is_err());
            let mut client = ClientOptions::new().open(format!(r"\\.\pipe\{name}")).unwrap();
            server.connect().await.unwrap();
            client.write_all(b"RDP").await.unwrap();
            let mut buffer = [0u8; 3];
            server.read_exact(&mut buffer).await.unwrap();
            assert_eq!(&buffer, b"RDP");
            server.write_all(b"DVC").await.unwrap();
            client.read_exact(&mut buffer).await.unwrap();
            assert_eq!(&buffer, b"DVC");
        });
    }

    #[test]
    fn pipe_dacl_contains_only_current_logon_sid() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE,
            Authorization::{ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        };
        let name = format!("BATAT-RDP-DVC-a{:031x}", std::process::id());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = create_local_pipe(&name).unwrap();
            let mut descriptor = ptr::null_mut();
            let mut list = ptr::null_mut();
            // SAFETY: The server handle is owned, and all output arguments are writable.
            let status = unsafe {
                GetSecurityInfo(
                    server.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut list,
                    ptr::null_mut(),
                    &mut descriptor,
                )
            };
            assert_eq!(status, 0);
            let allocation = LocalAllocation(NonNull::new(descriptor).unwrap());
            // SAFETY: list points to an ACL within the owned security descriptor.
            assert_eq!(unsafe { list.as_ref().unwrap().AceCount }, 1);
            let mut entry = ptr::null_mut();
            // SAFETY: The list has exactly one element and entry is an output slot.
            assert_ne!(unsafe { GetAce(list, 0, &mut entry) }, 0);
            // SAFETY: The sole ACL entry was constructed as an access-allowed ACE.
            let ace = unsafe { &*entry.cast::<ACCESS_ALLOWED_ACE>() };
            assert_eq!(ace.Header.AceType, 0);
            let text: Vec<_> = current_logon_sid().unwrap().encode_utf16().chain([0]).collect();
            let mut expected = ptr::null_mut();
            // SAFETY: text is a terminated SID string and expected is an output slot.
            assert_ne!(unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut expected) }, 0);
            let expected = LocalAllocation(NonNull::new(expected).unwrap());
            // SAFETY: The ACE stores its SID inline starting at SidStart.
            assert_ne!(
                unsafe { EqualSid(ptr::addr_of!(ace.SidStart).cast_mut().cast(), expected.0.as_ptr()) },
                0
            );
            drop(allocation);
        });
    }
}
