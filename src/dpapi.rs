
#[cfg(windows)]
mod imp {
    use anyhow::{bail, Context, Result};
    use std::{ffi::c_void, ptr};

    #[repr(C)]
    struct DataBlob {
        size: u32,
        data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            description: *const u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            data_in: *const DataBlob,
            description: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(pointer: *mut c_void) -> *mut c_void;
    }

    const ENTROPY: &[u8] = b"CodeBase/vault/auto-unlock/v1";
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    fn blob(bytes: &[u8]) -> Result<DataBlob> {
        Ok(DataBlob {
            size: u32::try_from(bytes.len()).context(crate::i18n::text("msg.926169dbe9e9e06c"))?,
            data: bytes.as_ptr() as *mut u8,
        })
    }

    struct LocalFreeGuard {
        data: *mut u8,
        size: usize,
        zeroize: bool,
    }

    impl Drop for LocalFreeGuard {
        fn drop(&mut self) {
            unsafe {
                if self.zeroize && self.size > 0 && !self.data.is_null() {
                    use zeroize::Zeroize;
                    std::slice::from_raw_parts_mut(self.data, self.size).zeroize();
                }
                if !self.data.is_null() {
                    LocalFree(self.data.cast());
                }
            }
        }
    }

    fn copy_blob_bytes(output: &DataBlob) -> Vec<u8> {
        if output.size > 0 && !output.data.is_null() {
            unsafe { std::slice::from_raw_parts(output.data, output.size as usize).to_vec() }
        } else {
            Vec::new()
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        protect_for(data, ENTROPY)
    }

    pub fn protect_for(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
        unsafe {
            let input = blob(data)?;
            let entropy = blob(purpose)?;
            let mut output = DataBlob {
                size: 0,
                data: ptr::null_mut(),
            };
            if CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ) == 0
            {
                bail!(crate::tr_format!(
                    "msg.d4c443bf2ea6a8e2",
                    std::io::Error::last_os_error()
                ));
            }
            let _guard = LocalFreeGuard {
                data: output.data,
                size: output.size as usize,
                zeroize: false,
            };
            Ok(copy_blob_bytes(&output))
        }
    }

    pub fn unprotect(data: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        unprotect_for(data, ENTROPY)
    }

    pub fn unprotect_for(data: &[u8], purpose: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        unsafe {
            let input = blob(data)?;
            let entropy = blob(purpose)?;
            let mut output = DataBlob {
                size: 0,
                data: ptr::null_mut(),
            };
            if CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ) == 0
            {
                bail!(crate::tr_format!(
                    "msg.181ca81401a8041e",
                    std::io::Error::last_os_error()
                ));
            }
            let _guard = LocalFreeGuard {
                data: output.data,
                size: output.size as usize,
                zeroize: true,
            };
            Ok(zeroize::Zeroizing::new(copy_blob_bytes(&output)))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use anyhow::{bail, Result};

    pub fn protect(_: &[u8]) -> Result<Vec<u8>> {
        bail!(crate::i18n::text("msg.63d4f8105541b328"))
    }

    pub fn unprotect(_: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        bail!(crate::i18n::text("msg.63d4f8105541b328"))
    }

    pub fn protect_for(_: &[u8], _: &[u8]) -> Result<Vec<u8>> {
        bail!(crate::i18n::text("msg.ea198ea8c24edb99"))
    }
    pub fn unprotect_for(_: &[u8], _: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        bail!(crate::i18n::text("msg.ea198ea8c24edb99"))
    }
}

pub use imp::{protect, protect_for, unprotect, unprotect_for};


