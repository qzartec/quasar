//! Client-side window ownership for the Windows WebAuthn DVC plugin.
//!
//! The interface and layout follow the Microsoft IDL pinned in QZARTEC-PROVENANCE.json.

use core::ffi::c_void;
use std::sync::Weak;

use windows::Win32::Foundation::{E_HANDLE, E_NOTIMPL, E_POINTER, HWND, RECT, S_OK};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClientRect, GetWindowThreadProcessId,
};
use windows_core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, implement, interface};

pub(crate) const WINDOW_INFO_SERVICE: GUID =
    GUID::from_u128(0xa9a17a6b_cdb3_4e81_b5c8_bd63822a8d6c);

#[derive(Default)]
#[repr(C)]
struct WindowInfo {
    hwnd: HWND,
    height: i32,
    width: i32,
    view_width: i32,
    view_height: i32,
    view_offset_x: i32,
    view_offset_y: i32,
    scale: f32,
}

#[repr(i32)]
enum SessionType {
    Desktop = 0,
    RemoteApp = 1,
}

#[interface("2a002c7b-0120-4d04-bfb1-3c73110c8581")]
unsafe trait IWTSWindowInfoService: IUnknown {
    fn get_window_info(&self, remote_hwnd: HWND, info: *mut WindowInfo) -> HRESULT;
    fn get_rdp_client_process_id(&self, pid: *mut u32) -> HRESULT;
    fn get_rdp_session_type(&self, session_type: *mut SessionType) -> HRESULT;
    fn subscribe_window_changed(&self, remote_hwnd: HWND, callback: *mut c_void) -> HRESULT;
    fn unsubscribe_window_changed(&self, remote_hwnd: HWND, callback: *mut c_void) -> HRESULT;
}

#[implement(IWTSWindowInfoService)]
pub(crate) struct WindowOwner {
    hwnd: isize,
    thread: u32,
    remote_app: bool,
    lease: Weak<()>,
}

impl WindowOwner {
    pub(crate) fn new(hwnd: isize, remote_app: bool, lease: Weak<()>) -> Option<Self> {
        let thread = local_root_window_thread(HWND(hwnd as *mut c_void))?;
        Some(Self {
            hwnd,
            thread,
            remote_app,
            lease,
        })
    }

    fn window_info(&self) -> Option<WindowInfo> {
        let hwnd = HWND(self.hwnd as *mut c_void);
        if self.lease.strong_count() == 0 || local_root_window_thread(hwnd) != Some(self.thread) {
            return None;
        }
        let mut rect = RECT::default();
        // SAFETY: GetClientRect validates the HWND and writes to a local RECT.
        unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
        let height = rect.bottom - rect.top;
        let width = rect.right - rect.left;
        Some(WindowInfo {
            hwnd,
            height,
            width,
            view_width: width,
            view_height: height,
            scale: 1.0,
            ..Default::default()
        })
    }
}

fn local_root_window_thread(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: these functions accept HWND values and report invalid windows.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    (thread != 0 && pid == std::process::id() && hwnd == root).then_some(thread)
}

impl IWTSWindowInfoService_Impl for WindowOwner_Impl {
    unsafe fn get_window_info(&self, _remote_hwnd: HWND, info: *mut WindowInfo) -> HRESULT {
        if info.is_null() {
            return E_POINTER;
        }
        // Remote window tokens never select an unrelated local owner.
        let result = self.window_info();
        let status = if result.is_some() { S_OK } else { E_HANDLE };
        // SAFETY: the non-null output is owned by the caller under the COM contract.
        unsafe { info.write(result.unwrap_or_default()) };
        status
    }

    unsafe fn get_rdp_client_process_id(&self, pid: *mut u32) -> HRESULT {
        if pid.is_null() {
            return E_POINTER;
        }
        // SAFETY: the non-null output is owned by the caller under the COM contract.
        unsafe { pid.write(std::process::id()) };
        S_OK
    }

    unsafe fn get_rdp_session_type(&self, session_type: *mut SessionType) -> HRESULT {
        if session_type.is_null() {
            return E_POINTER;
        }
        // SAFETY: the non-null output is owned by the caller under the COM contract.
        let session = if self.remote_app {
            SessionType::RemoteApp
        } else {
            SessionType::Desktop
        };
        unsafe { session_type.write(session) };
        S_OK
    }

    unsafe fn subscribe_window_changed(
        &self,
        _remote_hwnd: HWND,
        _callback: *mut c_void,
    ) -> HRESULT {
        E_NOTIMPL
    }

    unsafe fn unsubscribe_window_changed(
        &self,
        _remote_hwnd: HWND,
        _callback: *mut c_void,
    ) -> HRESULT {
        E_NOTIMPL
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use windows::Win32::Foundation::E_NOINTERFACE;
    use windows::Win32::System::RemoteDesktop::{
        IWTSPluginServiceProvider, IWTSVirtualChannelManager,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_POPUP,
    };
    use windows_core::{Interface, w};

    use super::*;
    use crate::com::ChannelManager;

    struct FixtureWindow(HWND);

    impl FixtureWindow {
        fn new() -> Self {
            // SAFETY: use the system STATIC class without WS_VISIBLE or activation.
            Self(
                unsafe {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE,
                        w!("STATIC"),
                        w!("RDP WebAuthn owner fixture"),
                        WS_POPUP,
                        0,
                        0,
                        80,
                        60,
                        None,
                        None,
                        None,
                        None,
                    )
                }
                .unwrap(),
            )
        }

        fn manager(
            &self,
            remote_app: bool,
            lease: &std::sync::Arc<()>,
        ) -> IWTSVirtualChannelManager {
            let window = WindowOwner::new(
                self.0.0 as isize,
                remote_app,
                std::sync::Arc::downgrade(lease),
            )
            .unwrap();
            ChannelManager::new(Rc::new(RefCell::new(Default::default())))
                .into_interface(Some(window))
        }
    }

    impl Drop for FixtureWindow {
        fn drop(&mut self) {
            // SAFETY: the fixture owns this window and drops on its creating thread.
            unsafe { DestroyWindow(self.0) }.unwrap();
        }
    }

    #[test]
    fn plugin_service_uses_only_its_session_window_and_rejects_a_destroyed_owner() {
        assert!(WindowOwner::new(0, false, Weak::new()).is_none());
        let plain =
            ChannelManager::new(Rc::new(RefCell::new(Default::default()))).into_interface(None);
        assert_eq!(
            plain
                .cast::<IWTSPluginServiceProvider>()
                .unwrap_err()
                .code(),
            E_NOINTERFACE
        );
        let first = FixtureWindow::new();
        let second = FixtureWindow::new();
        let first_lease = std::sync::Arc::new(());
        let second_lease = std::sync::Arc::new(());
        let manager = first.manager(false, &first_lease);
        let provider = manager.cast::<IWTSPluginServiceProvider>().unwrap();
        let other_provider = second
            .manager(true, &second_lease)
            .cast::<IWTSPluginServiceProvider>()
            .unwrap();

        // SAFETY: both service providers and their outputs are created by the fixture.
        unsafe {
            assert_eq!(
                provider.GetService(GUID::zeroed()).unwrap_err().code(),
                E_NOINTERFACE
            );
            let service = provider
                .GetService(WINDOW_INFO_SERVICE)
                .unwrap()
                .cast::<IWTSWindowInfoService>()
                .unwrap();
            let other_service = other_provider
                .GetService(WINDOW_INFO_SERVICE)
                .unwrap()
                .cast::<IWTSWindowInfoService>()
                .unwrap();
            let mut info = WindowInfo::default();
            assert_eq!(service.get_window_info(second.0, &mut info), S_OK);
            assert_eq!(info.hwnd, first.0);
            assert!(info.width > 0 && info.height > 0);
            assert_eq!(other_service.get_window_info(first.0, &mut info), S_OK);
            assert_eq!(info.hwnd, second.0);

            let mut pid = 0;
            assert_eq!(service.get_rdp_client_process_id(&mut pid), S_OK);
            assert_eq!(pid, std::process::id());
            let mut session = SessionType::Desktop;
            assert_eq!(other_service.get_rdp_session_type(&mut session), S_OK);
            assert!(matches!(session, SessionType::RemoteApp));

            drop(first);
            assert_eq!(service.get_window_info(second.0, &mut info), E_HANDLE);
            assert_eq!(info.hwnd, HWND::default());
            assert_eq!(
                service.get_window_info(second.0, core::ptr::null_mut()),
                E_POINTER
            );
            drop(second_lease);
            assert_eq!(other_service.get_window_info(second.0, &mut info), E_HANDLE);
            assert_eq!(info.hwnd, HWND::default());
        }
    }
}
