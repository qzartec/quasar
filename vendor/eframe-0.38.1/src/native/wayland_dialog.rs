//! Attach immediate modal viewports to their owner on the Winit Wayland connection.

use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry::WlRegistry,
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols::xdg::{
    dialog::v1::client::{xdg_dialog_v1::XdgDialogV1, xdg_wm_dialog_v1::XdgWmDialogV1},
    shell::client::xdg_toplevel::XdgToplevel,
};
use winit::{
    platform::wayland::WindowExtWayland,
    raw_window_handle::{HasDisplayHandle, RawDisplayHandle},
    window::Window,
};

pub(super) struct Dialogs {
    connection: Connection,
    queue: EventQueue<Self>,
    manager: Option<XdgWmDialogV1>,
    // Keep the native display alive through destruction of the guest connection.
    _root: std::sync::Arc<Window>,
}

impl Dialogs {
    #[allow(unsafe_code)]
    pub(super) fn new(root: std::sync::Arc<Window>) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = root.display_handle().ok()?.as_raw() else {
            return None;
        };
        // Winit exposes a live libwayland display. This is a guest backend on
        // that connection, since both toplevels must belong to the same client.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<Self>(&connection).ok()?;
        let manager = globals.bind(&queue.handle(), 1..=1, ()).ok();
        Some(Self {
            connection,
            queue,
            manager,
            _root: root,
        })
    }

    #[allow(unsafe_code)]
    fn toplevel(&self, window: &Window) -> Option<XdgToplevel> {
        let pointer = window.xdg_toplevel()?;
        // Winit owns the proxy. Borrow its identity without taking ownership or
        // changing the event handler, while the caller holds the native window.
        let id =
            unsafe { ObjectId::from_ptr(XdgToplevel::interface(), pointer.as_ptr().cast()) }.ok()?;
        XdgToplevel::from_id(&self.connection, id).ok()
    }

    pub(super) fn attach(&self, window: &Window, parent: &Window) -> Option<Dialog> {
        let toplevel = self.toplevel(window)?;
        toplevel.set_parent(Some(&self.toplevel(parent)?));
        // A compositor without xdg-dialog still knows the stacking relationship
        // through xdg-shell. QUASAR separately blocks input to its other windows.
        let role = self.manager.as_ref().map(|manager| {
            let role = manager.get_xdg_dialog(&toplevel, &self.queue.handle(), ());
            role.set_modal();
            role
        });
        Some(Dialog { toplevel, role })
    }

    pub(super) fn reparent(&self, dialog: &Dialog, parent: &Window) {
        if let Some(parent) = self.toplevel(parent) {
            dialog.toplevel.set_parent(Some(&parent));
        }
    }
}

impl Drop for Dialogs {
    fn drop(&mut self) {
        if let Some(manager) = &self.manager {
            manager.destroy();
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Dialogs {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {}
}

wayland_client::delegate_noop!(Dialogs: ignore XdgWmDialogV1);
wayland_client::delegate_noop!(Dialogs: ignore XdgDialogV1);

pub(super) struct Dialog {
    toplevel: XdgToplevel,
    role: Option<XdgDialogV1>,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(role) = &self.role {
            role.destroy();
        }
        if self.toplevel.is_alive() {
            self.toplevel.set_parent(None);
        }
    }
}
