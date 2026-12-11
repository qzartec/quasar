use ironrdp_cliprdr::pdu::ClipboardFormatId;
use tracing::error;
use windows::Win32::Foundation::{GetLastError, GlobalFree, HANDLE, HGLOBAL, WIN32_ERROR};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC};
use windows::Win32::System::DataExchange::SetClipboardData;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};

use crate::windows::WinCliprdrResult;

/// Safe wrapper around windows global memory buffer.
pub(crate) struct GlobalMemoryBuffer(HGLOBAL);

impl GlobalMemoryBuffer {
    /// Creates new global memory buffer and copies data into it.
    pub(crate) fn from_slice(data: &[u8]) -> WinCliprdrResult<Self> {
        // A zero-byte allocation can't be locked, so empty data still gets one byte, zeroed so
        // that no uninitialized memory is handed out.
        //
        // SAFETY: GlobalAlloc will return null only if there is not enough memory to allocate
        // `windows` crate will catch this error via internal invalid handle check
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len().max(1))? };

        // SAFETY: We created the handle and ensured it wasn’t null just above.
        let dst = unsafe { GlobalLock(handle) };
        if dst.is_null() {
            // SAFETY: We own `handle` and `GlobalLock` failed, so we must free it.
            let _ = unsafe { GlobalFree(Some(handle)) };
            return Err(crate::windows::WinCliprdrError::Alloc);
        }

        // SAFETY:
        // - `data` is valid for reads of `data.len()` bytes.
        // - `dst` is valid for writes of `data.len()` bytes, we allocated enough above.
        // - Both `data` and `dst` are properly aligned: u8 alignment is 1
        // - Memory regions are not overlapping, `dst` was allocated by us just above.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), dst.cast::<u8>(), data.len()) };

        // SAFETY: We called `GlobalLock` on this handle just above.
        if let Err(error) = unsafe { GlobalUnlock(handle) }
            && error.code().is_err()
        {
            error!(%error, "Failed to unlock memory");
        }

        Ok(Self(handle))
    }

    fn as_raw(&self) -> HGLOBAL {
        self.0
    }

    /// Releases ownership of the handle, e.g. to a `STGMEDIUM` handed to an OLE caller.
    pub(crate) fn into_raw(self) -> HGLOBAL {
        core::mem::ManuallyDrop::new(self).0
    }
}

impl Drop for GlobalMemoryBuffer {
    fn drop(&mut self) {
        // SAFETY: It is safe to call GlobalFree on a valid handle
        if let Err(err) = unsafe { GlobalFree(Some(self.0)) } {
            error!("Failed to free global clipboard data handle: {}", err);
        }
    }
}

/// Render data format into the clipboard.
///
/// # Safety
///
/// This function should only be called in the context of processing
/// `WM_RENDERFORMAT` or `WM_RENDERALLFORMATS` messages inside WinAPI message loop.
pub(crate) unsafe fn render_format(format: ClipboardFormatId, data: &[u8]) -> WinCliprdrResult<()> {
    // Allocate buffer and copy data into it
    let global_data = GlobalMemoryBuffer::from_slice(data)?;

    // Cast HGLOBAL to HANDLE
    let handle = HANDLE(global_data.as_raw().0);

    // SAFETY: If described above safety requirements of `render_format` call are met, then
    // `SetClipboardData` is safe to call.
    if let Err(error) = unsafe { SetClipboardData(format.value(), Some(handle)) } {
        error!(%error, format = format.value(), "SetClipboardData failed");
        return Err(crate::windows::WinCliprdrError::SetClipboardData);
    }

    // We successfully transferred ownership of the data to the clipboard, we don't need to
    // call drop on handle
    let _ = global_data.into_raw();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_format_returns_error_when_clipboard_is_not_open() {
        // Without OpenClipboard, SetClipboardData must fail and return SetClipboardData
        // without leaking the HGLOBAL (dropped by GlobalMemoryBuffer::drop).
        let res = unsafe { render_format(ClipboardFormatId::CF_UNICODETEXT, &[0u8, 0u8]) };
        assert!(matches!(res, Err(crate::windows::WinCliprdrError::SetClipboardData)));
    }
}

/// Return last WinAPI error code.
pub(crate) fn get_last_winapi_error() -> WIN32_ERROR {
    // SAFETY: `GetLastError` is always safe to call.
    unsafe { GetLastError() }
}

/// A `FORMATETC` for `format` in `tymed`, for the whole content (`lindex` -1) or one item of it.
pub(crate) fn format_etc(format: u16, lindex: i32, tymed: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed: tymed.cast_unsigned(),
    }
}
