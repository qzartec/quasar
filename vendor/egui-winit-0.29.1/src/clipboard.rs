use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use raw_window_handle::RawDisplayHandle;

/// An application-owned clipboard item with a lifetime independent of the
/// window. Normal copies revoke it. Secret text stays out of PlatformOutput.
pub trait ClipboardOverlay: Send + Sync {
    fn paste(&self) -> Option<String>;
    fn revoke(&self);
}

fn overlay_id() -> egui::Id {
    egui::Id::new("qzartec-expiring-clipboard-overlay")
}

pub fn set_overlay(ctx: &egui::Context, overlay: std::sync::Arc<dyn ClipboardOverlay>) {
    ctx.data_mut(|data| data.insert_temp(overlay_id(), overlay));
}

pub(crate) fn overlay(ctx: &egui::Context) -> Option<std::sync::Arc<dyn ClipboardOverlay>> {
    ctx.data(|data| data.get_temp(overlay_id()))
}

/// Main-thread platform clipboard override (used on Wayland to share `wl_data_device`).
pub trait PlatformClipboard {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: String);
}

thread_local! {
    static PLATFORM_CLIPBOARD: RefCell<Option<Rc<RefCell<dyn PlatformClipboard>>>> =
        const { RefCell::new(None) };
}

pub fn set_platform_clipboard(backend: Option<Rc<RefCell<dyn PlatformClipboard>>>) {
    PLATFORM_CLIPBOARD.with(|slot| {
        *slot.borrow_mut() = backend;
    });
}

#[cfg(all(
    any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ),
    feature = "smithay-clipboard"
))]
fn has_platform_clipboard() -> bool {
    PLATFORM_CLIPBOARD.with(|slot| slot.borrow().is_some())
}

/// Handles interfacing with the OS clipboard.
///
/// If the "clipboard" feature is off, or we cannot connect to the OS clipboard,
/// then a fallback clipboard that just works within the same app is used instead.
pub struct Clipboard {
    inner: Rc<RefCell<ClipboardInner>>,
}

struct ClipboardInner {
    #[cfg(all(feature = "arboard", not(target_os = "android")))]
    arboard: Option<arboard::Clipboard>,
    #[cfg(all(feature = "arboard", not(target_os = "android")))]
    use_os_clipboard: bool,

    #[cfg(all(
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ),
        feature = "smithay-clipboard"
    ))]
    smithay: Option<smithay_clipboard::Clipboard>,

    /// Fallback manual clipboard.
    clipboard: String,
}

type SharedEntry = (Option<RawDisplayHandle>, Weak<RefCell<ClipboardInner>>);

thread_local! {
    static SHARED_CLIPBOARD: RefCell<Option<SharedEntry>> = const { RefCell::new(None) };
}

impl Clipboard {
    #[cfg(all(test, windows))]
    pub(crate) fn for_test(text: &str) -> Self {
        Self {
            inner: Rc::new(RefCell::new(ClipboardInner {
                #[cfg(feature = "arboard")]
                arboard: None,
                #[cfg(feature = "arboard")]
                use_os_clipboard: false,
                clipboard: text.to_owned(),
            })),
        }
    }

    /// Construct a new instance, sharing the OS clipboard handle per display on the UI thread.
    pub fn new(_raw_display_handle: Option<RawDisplayHandle>) -> Self {
        let existing = SHARED_CLIPBOARD.with(|slot| {
            let slot = slot.borrow();
            let (cached_handle, weak) = slot.as_ref()?;
            (*cached_handle == _raw_display_handle)
                .then(|| weak.upgrade())
                .flatten()
        });
        if let Some(inner) = existing {
            return Self { inner };
        }

        let inner = Rc::new(RefCell::new(ClipboardInner {
            #[cfg(all(feature = "arboard", not(target_os = "android")))]
            arboard: init_arboard(),
            #[cfg(all(feature = "arboard", not(target_os = "android")))]
            use_os_clipboard: true,

            #[cfg(all(
                any(
                    target_os = "linux",
                    target_os = "dragonfly",
                    target_os = "freebsd",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ),
                feature = "smithay-clipboard"
            ))]
            smithay: if has_platform_clipboard() {
                None
            } else {
                init_smithay_clipboard(_raw_display_handle)
            },

            clipboard: Default::default(),
        }));
        SHARED_CLIPBOARD.with(|slot| {
            *slot.borrow_mut() = Some((_raw_display_handle, Rc::downgrade(&inner)));
        });
        Self { inner }
    }

    pub fn get(&mut self) -> Option<String> {
        self.inner.borrow_mut().get()
    }

    pub fn set(&mut self, text: String) {
        self.inner.borrow_mut().set(text);
    }
}

impl ClipboardInner {
    fn get(&mut self) -> Option<String> {
        let platform = PLATFORM_CLIPBOARD.with(|slot| slot.borrow().clone());
        if let Some(backend) = platform {
            if let Ok(mut guard) = backend.try_borrow_mut() {
                return guard.get();
            }
        }

        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        if let Some(clipboard) = &mut self.smithay {
            match clipboard.load() {
                Ok(text) => return Some(text),
                Err(err) => {
                    log::error!("smithay paste error: {err}");
                }
            }
        }

        #[cfg(all(feature = "arboard", not(target_os = "android")))]
        if self.use_os_clipboard {
            if self.arboard.is_none() {
                self.arboard = init_arboard();
            }
            if let Some(clipboard) = &mut self.arboard {
                const MAX_ATTEMPTS: usize = 12;
                for attempt in 0..MAX_ATTEMPTS {
                    match clipboard.get_text() {
                        Ok(text) => return Some(text),
                        Err(arboard::Error::ClipboardOccupied) if attempt + 1 < MAX_ATTEMPTS => {
                            std::thread::sleep(std::time::Duration::from_millis(15));
                        }
                        Err(arboard::Error::ContentNotAvailable) => return None,
                        Err(err) => {
                            log::error!("arboard paste error: {err}");
                            return None;
                        }
                    }
                }
            }
        }

        Some(self.clipboard.clone())
    }

    fn set(&mut self, text: String) {
        self.clipboard = text.clone();

        let platform = PLATFORM_CLIPBOARD.with(|slot| slot.borrow().clone());
        if let Some(backend) = platform {
            if let Ok(mut guard) = backend.try_borrow_mut() {
                guard.set(text);
                return;
            }
        }

        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        if let Some(clipboard) = &mut self.smithay {
            clipboard.store(text);
            return;
        }

        #[cfg(all(feature = "arboard", not(target_os = "android")))]
        if self.use_os_clipboard {
            if self.arboard.is_none() {
                self.arboard = init_arboard();
            }
            if let Some(clipboard) = &mut self.arboard {
                const MAX_ATTEMPTS: usize = 12;
                let mut last_err = None;
                for attempt in 0..MAX_ATTEMPTS {
                    match clipboard.set_text(text.clone()) {
                        Ok(()) => return,
                        Err(err) => {
                            last_err = Some(err);
                            if attempt + 1 < MAX_ATTEMPTS {
                                std::thread::sleep(std::time::Duration::from_millis(15));
                            }
                        }
                    }
                }
                if let Some(err) = last_err {
                    log::error!("arboard copy/cut error: {err}");
                }
                return;
            }
        }
    }
}

#[cfg(all(feature = "arboard", not(target_os = "android")))]
fn init_arboard() -> Option<arboard::Clipboard> {
    crate::profile_function!();

    log::trace!("Initializing arboard clipboard…");
    match arboard::Clipboard::new() {
        Ok(clipboard) => Some(clipboard),
        Err(err) => {
            log::warn!("Failed to initialize arboard clipboard: {err}");
            None
        }
    }
}

#[cfg(all(
    any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ),
    feature = "smithay-clipboard"
))]
fn init_smithay_clipboard(
    raw_display_handle: Option<RawDisplayHandle>,
) -> Option<smithay_clipboard::Clipboard> {
    #![allow(clippy::undocumented_unsafe_blocks)]

    crate::profile_function!();

    if let Some(RawDisplayHandle::Wayland(display)) = raw_display_handle {
        log::trace!("Initializing smithay clipboard…");
        #[allow(unsafe_code)]
        Some(unsafe { smithay_clipboard::Clipboard::new(display.display.as_ptr()) })
    } else {
        #[cfg(feature = "wayland")]
        log::debug!("Cannot init smithay clipboard without a Wayland display handle");
        #[cfg(not(feature = "wayland"))]
        log::debug!(
            "Cannot init smithay clipboard: the 'wayland' feature of 'egui-winit' is not enabled"
        );
        None
    }
}
