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
    egui::Id::unique("qzartec-expiring-clipboard-overlay")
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
    #[cfg(all(
        not(any(target_os = "android", target_os = "ios")),
        feature = "arboard",
    ))]
    arboard: Option<arboard::Clipboard>,
    #[cfg(all(
        not(any(target_os = "android", target_os = "ios")),
        feature = "arboard",
    ))]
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
                #[cfg(all(
                    not(any(target_os = "android", target_os = "ios")),
                    feature = "arboard",
                ))]
                arboard: None,
                #[cfg(all(
                    not(any(target_os = "android", target_os = "ios")),
                    feature = "arboard",
                ))]
                use_os_clipboard: false,
                clipboard: text.to_owned(),
            })),
        }
    }

    /// Construct a new instance, sharing the OS clipboard handle per display on the UI thread.
    ///
    /// # Safety
    ///
    /// If `raw_display_handle` is `Some`, the display handle must remain valid for the
    /// entire lifetime of the returned `Clipboard` instance.
    #[expect(unsafe_code)]
    pub unsafe fn new(_raw_display_handle: Option<RawDisplayHandle>) -> Self {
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
            #[cfg(all(
                not(any(target_os = "android", target_os = "ios")),
                feature = "arboard",
            ))]
            arboard: init_arboard(),
            #[cfg(all(
                not(any(target_os = "android", target_os = "ios")),
                feature = "arboard",
            ))]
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
            // SAFETY: The caller guarantees that the display handle remains valid.
            smithay: if has_platform_clipboard() {
                None
            } else {
                unsafe { init_smithay_clipboard(_raw_display_handle) }
            },

            clipboard: Default::default(),
        }));
        SHARED_CLIPBOARD.with(|slot| {
            *slot.borrow_mut() = Some((_raw_display_handle, Rc::downgrade(&inner)));
        });
        Self { inner }
    }

    #[cfg_attr(
        not(feature = "clipboard"),
        expect(clippy::needless_pass_by_ref_mut, clippy::unnecessary_wraps)
    )]
    pub fn get(&mut self) -> Option<String> {
        self.inner.borrow_mut().get()
    }

    pub fn set_text(&mut self, text: String) {
        self.inner.borrow_mut().set_text(text);
    }

    /// Backwards-compatible alias for [`Self::set_text`].
    pub fn set(&mut self, text: String) {
        self.set_text(text);
    }

    /// Get an image from the clipboard, if there is one and the platform backend supports it.
    ///
    /// This mirrors [`Self::set_image`] for the opposite direction, so that a Ctrl+V/Cmd+V
    /// paste can carry an image (e.g. a screenshot or a copied image) instead of text — see
    /// [`egui::Event::PasteImage`].
    #[cfg_attr(
        not(feature = "clipboard"),
        expect(clippy::needless_pass_by_ref_mut, clippy::unused_self)
    )]
    pub fn get_image(&mut self) -> Option<egui::ColorImage> {
        self.inner.borrow_mut().get_image()
    }

    #[cfg_attr(
        not(feature = "clipboard"),
        expect(clippy::needless_pass_by_ref_mut, clippy::unused_self)
    )]
    pub fn set_image(&mut self, image: &egui::ColorImage) {
        self.inner.borrow_mut().set_image(image);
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
                // Smithay uses NotFound when no supported text MIME type is offered.
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    // Not fatal: we fall back to arboard below.
                    log::debug!("smithay paste error: {err}");
                }
            }
        }

        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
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
                        Err(err) => {
                            if !is_expected_content_absence(&err) {
                                log::error!("arboard paste error: {err}");
                            }
                            return None;
                        }
                    }
                }
            }
        }

        Some(self.clipboard.clone())
    }

    fn set_text(&mut self, text: String) {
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

        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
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

    fn get_image(&mut self) -> Option<egui::ColorImage> {
        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
        if self.use_os_clipboard {
            if let Some(clipboard) = &mut self.arboard {
                return match clipboard.get_image() {
                    Ok(image) => Some(color_image_from_arboard(&image)),
                    Err(err) => {
                        if !is_expected_content_absence(&err) {
                            log::error!("arboard paste-image error: {err}");
                        }
                        None
                    }
                };
            }
        }

        None
    }

    fn set_image(&mut self, image: &egui::ColorImage) {
        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
        if self.use_os_clipboard {
            if let Some(clipboard) = &mut self.arboard {
                if let Err(err) = clipboard.set_image(arboard_from_color_image(image)) {
                    log::error!("arboard copy/cut error: {err}");
                }
                log::debug!("Copied image to clipboard");
                return;
            }
        }

        log::error!(
            "Copying images is not supported. Enable the 'clipboard' feature of `egui-winit` to enable it."
        );
        _ = image;
    }
}

// The X11/Wayland PRIMARY selection: filled in by selecting text, pasted with the middle mouse button.
cfg_select! {
    any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ) => {
        #[cfg_attr(
            not(any(feature = "arboard", feature = "smithay-clipboard")),
            expect(
                clippy::unused_self,
                clippy::needless_pass_by_ref_mut,
                clippy::needless_pass_by_value,
                reason = "no backend to use"
            )
        )]
        impl Clipboard {
            /// Read the PRIMARY selection, if there is one.
            pub fn get_primary_text(&mut self) -> Option<String> {
                let mut inner = self.inner.borrow_mut();
                #[cfg(feature = "smithay-clipboard")]
                if let Some(clipboard) = &mut inner.smithay {
                    return clipboard
                        .load_primary()
                        .inspect_err(|err| log::debug!("smithay primary paste error: {err}"))
                        .ok();
                }

                #[cfg(feature = "arboard")]
                if inner.use_os_clipboard {
                    if let Some(clipboard) = &mut inner.arboard {
                        use arboard::GetExtLinux as _;
                        return clipboard
                            .get()
                            .clipboard(arboard::LinuxClipboardKind::Primary)
                            .text()
                            .inspect_err(|err| log::debug!("arboard primary paste error: {err}"))
                            .ok();
                    }
                }

                None
            }

            /// Set the PRIMARY selection.
            pub fn set_primary_text(&mut self, text: String) {
                let mut inner = self.inner.borrow_mut();
                #[cfg(feature = "smithay-clipboard")]
                if let Some(clipboard) = &mut inner.smithay {
                    clipboard.store_primary(text);
                    return;
                }

                #[cfg(feature = "arboard")]
                if inner.use_os_clipboard {
                    if let Some(clipboard) = &mut inner.arboard {
                        use arboard::SetExtLinux as _;
                        if let Err(err) = clipboard
                            .set()
                            .clipboard(arboard::LinuxClipboardKind::Primary)
                            .text(text)
                        {
                            log::error!("arboard primary copy error: {err}");
                        }
                        return;
                    }
                }

                _ = text;
            }
        }
    }
    _ => {
        #[expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "there is no PRIMARY selection on this platform"
        )]
        impl Clipboard {
            /// Read the PRIMARY selection. Always `None` on this platform.
            pub fn get_primary_text(&mut self) -> Option<String> {
                None
            }

            /// Set the PRIMARY selection. Does nothing on this platform.
            pub fn set_primary_text(&mut self, _text: String) {}
        }
    }
}

/// Whether an `arboard::Error` from reading the clipboard is the expected, mundane outcome
/// of the clipboard simply not holding the requested content type (e.g. text was asked for
/// but the clipboard holds an image, or vice versa, or it's just empty) — as opposed to a
/// genuine failure (permissions, a locked clipboard, a conversion error) worth an `error!` log.
///
/// Pulled out as its own pure function (rather than inlined in the two `match`es above) so it
/// can be unit-tested without touching the real OS clipboard, which CI can't rely on.
#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    feature = "arboard",
))]
fn is_expected_content_absence(err: &arboard::Error) -> bool {
    matches!(err, arboard::Error::ContentNotAvailable)
}

#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    feature = "arboard",
))]
fn color_image_from_arboard(image: &arboard::ImageData<'_>) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.bytes)
}

/// arboard expects unmultiplied alpha, but [`egui::Color32`] is premultiplied.
#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    feature = "arboard",
))]
fn arboard_from_color_image(image: &egui::ColorImage) -> arboard::ImageData<'static> {
    let bytes: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|color| color.to_srgba_unmultiplied())
        .collect();
    arboard::ImageData {
        width: image.width(),
        height: image.height(),
        bytes: bytes.into(),
    }
}

#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    feature = "arboard",
))]
fn init_arboard() -> Option<arboard::Clipboard> {
    profiling::function_scope!();

    log::trace!("Initializing arboard clipboard…");
    match arboard::Clipboard::new() {
        Ok(clipboard) => Some(clipboard),
        Err(err) => {
            log::warn!("Failed to initialize arboard clipboard: {err}");
            None
        }
    }
}

/// # Safety
///
/// The display handle in `raw_display_handle` must remain valid for the
/// lifetime of the returned `Clipboard`.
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
#[expect(unsafe_code)]
unsafe fn init_smithay_clipboard(
    raw_display_handle: Option<RawDisplayHandle>,
) -> Option<smithay_clipboard::Clipboard> {
    profiling::function_scope!();

    if let Some(RawDisplayHandle::Wayland(display)) = raw_display_handle {
        log::trace!("Initializing smithay clipboard…");
        // SAFETY: The caller guarantees that the display handle remains valid.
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

#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    feature = "arboard",
))]
#[cfg(test)]
mod tests {
    use super::{arboard_from_color_image, color_image_from_arboard, is_expected_content_absence};

    /// Regression test for the spurious `error!`-level log a maintainer caught by manually
    /// testing an image paste (nothing had exercised this distinction before): only
    /// `ContentNotAvailable` — clipboard simply doesn't hold the requested content type — is
    /// expected and should stay silent; every other `arboard::Error` variant is a real failure
    /// and must still be logged.
    #[test]
    fn only_content_not_available_is_treated_as_expected() {
        assert!(is_expected_content_absence(
            &arboard::Error::ContentNotAvailable
        ));

        assert!(!is_expected_content_absence(
            &arboard::Error::ClipboardNotSupported
        ));
        assert!(!is_expected_content_absence(
            &arboard::Error::ClipboardOccupied
        ));
        assert!(!is_expected_content_absence(
            &arboard::Error::ConversionFailure
        ));
        assert!(!is_expected_content_absence(&arboard::Error::Unknown {
            description: "anything".to_owned(),
        }));
    }

    #[test]
    fn color_image_from_arboard_converts_straight_to_premultiplied_alpha() {
        // 2x1 image: opaque red, then half-transparent white — straight (unmultiplied) alpha,
        // as arboard/the OS clipboard would hand it to us.
        let image = arboard::ImageData {
            width: 2,
            height: 1,
            bytes: std::borrow::Cow::Borrowed(&[255, 0, 0, 255, 255, 255, 255, 128]),
        };
        let color_image = color_image_from_arboard(&image);
        assert_eq!(color_image.resolution(), [2, 1]);
        assert_eq!(
            color_image.pixels()[0],
            egui::Color32::from_rgba_unmultiplied(255, 0, 0, 255)
        );
        assert_eq!(
            color_image.pixels()[1],
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 128)
        );
    }

    #[test]
    fn arboard_from_color_image_converts_premultiplied_to_straight_alpha() {
        let color_image = egui::ColorImage::new(
            [3, 1],
            vec![
                egui::Color32::from_rgba_unmultiplied(255, 0, 0, 255),
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 128),
                egui::Color32::TRANSPARENT,
            ],
        );
        let image = arboard_from_color_image(&color_image);
        assert_eq!([image.width, image.height], [3, 1]);
        assert_eq!(
            &*image.bytes,
            &[255, 0, 0, 255, 255, 255, 255, 128, 0, 0, 0, 0]
        );
    }
}
