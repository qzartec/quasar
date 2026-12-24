use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use egui::{Context, Id, ViewportId};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use winit::window::{CursorGrabMode, Window};

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn capture_id(viewport: ViewportId) -> Id {
    Id::unique(("batat-rdp-cursor-capture", viewport))
}

#[derive(Clone, Copy)]
struct Request {
    generation: u64,
    enable: bool,
    result: Option<bool>,
}

#[derive(Clone, Copy)]
struct Slot {
    instance: u64,
    hwnd: isize,
    request: Option<Request>,
}

/// Asks the native viewport to acquire or release the RDP cursor lock.
/// The call returns a generation once the exact native window is registered.
pub fn request_rdp_cursor_capture(
    ctx: &Context,
    viewport: ViewportId,
    hwnd: isize,
    enable: bool,
) -> Option<u64> {
    change_request(ctx, viewport, hwnd, enable, None)
}

/// Releases this request if it still owns the native window's capture slot.
pub fn release_rdp_cursor_capture(
    ctx: &Context,
    viewport: ViewportId,
    hwnd: isize,
    generation: u64,
) {
    change_request(ctx, viewport, hwnd, false, Some(generation));
}

fn change_request(
    ctx: &Context,
    viewport: ViewportId,
    hwnd: isize,
    enable: bool,
    previous: Option<u64>,
) -> Option<u64> {
    let generation = ctx.data_mut(|data| {
        let mut slot = data.get_temp::<Slot>(capture_id(viewport))?;
        if slot.hwnd != hwnd
            || previous.is_some_and(|previous| {
                slot.request.map(|request| request.generation) != Some(previous)
            })
        {
            return None;
        }
        let generation = generation();
        slot.request = Some(Request {
            generation,
            enable,
            result: None,
        });
        data.insert_temp(capture_id(viewport), slot);
        Some(generation)
    })?;
    ctx.request_repaint_of(viewport);
    Some(generation)
}

/// Returns whether the requested window actually acquired the cursor lock.
/// Pending, superseded, and invalidated requests have no result.
pub fn rdp_cursor_capture_result(
    ctx: &Context,
    viewport: ViewportId,
    hwnd: isize,
    generation: u64,
) -> Option<bool> {
    ctx.data(|data| {
        let slot = data.get_temp::<Slot>(capture_id(viewport))?;
        let request = slot.request?;
        if slot.hwnd != hwnd || request.generation != generation {
            return None;
        }
        request.result
    })
}

fn finish(
    ctx: &Context,
    viewport: ViewportId,
    instance: u64,
    generation: u64,
    result: bool,
) -> bool {
    ctx.data_mut(|data| {
        let id = capture_id(viewport);
        let Some(mut slot) = data
            .get_temp::<Slot>(id)
            .filter(|slot| slot.instance == instance)
        else {
            return false;
        };
        let Some(request) = slot
            .request
            .as_mut()
            .filter(|request| request.generation == generation)
        else {
            return false;
        };
        request.result = Some(result);
        data.insert_temp(id, slot);
        true
    })
}

/// Registers an in-memory native binding and returns its acknowledgement function.
#[cfg(feature = "rdp-cursor-test-support")]
pub fn rdp_cursor_capture_fixture(
    ctx: &Context,
    viewport: ViewportId,
    hwnd: isize,
) -> impl Fn(u64) -> bool {
    let instance = generation();
    ctx.data_mut(|data| {
        data.insert_temp(capture_id(viewport), Slot { instance, hwnd, request: None });
    });
    let ctx = ctx.clone();
    move |request| finish(&ctx, viewport, instance, request, true)
}

#[derive(Default)]
pub(crate) struct NativeCursorCapture {
    binding: Option<Binding>,
    grabbed: Option<Arc<Window>>,
}

struct Binding {
    ctx: Context,
    viewport: ViewportId,
    instance: u64,
    hwnd: isize,
}

impl NativeCursorCapture {
    pub(crate) fn process(&mut self, ctx: &Context, viewport: ViewportId, window: &Arc<Window>) {
        let Ok(handle) = window.window_handle() else {
            self.clear();
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get();
        if self
            .binding
            .as_ref()
            .map_or(true, |binding| binding.hwnd != hwnd)
        {
            self.clear();
            let instance = generation();
            ctx.data_mut(|data| {
                data.insert_temp(
                    capture_id(viewport),
                    Slot {
                        instance,
                        hwnd,
                        request: None,
                    },
                );
            });
            self.binding = Some(Binding {
                ctx: ctx.clone(),
                viewport,
                instance,
                hwnd,
            });
        }

        let binding = self
            .binding
            .as_ref()
            .expect("native capture window is bound");
        let instance = binding.instance;
        let request = ctx.data(|data| {
            data.get_temp::<Slot>(capture_id(viewport))
                .filter(|slot| slot.instance == instance)?
                .request
        });
        if request.is_some_and(|request| request.result == Some(true)) {
            if !window.has_focus() {
                self.invalidate();
            }
            return;
        }
        if !self.release() {
            ctx.request_repaint_after_for(std::time::Duration::from_millis(50), viewport);
            return;
        }
        let Some(request) = request.filter(|request| request.result.is_none()) else {
            return;
        };

        let grabbed = request.enable && self.acquire(window);
        if !finish(ctx, viewport, instance, request.generation, grabbed) && grabbed {
            self.release();
        }
        ctx.request_repaint_of(viewport);
    }

    pub(crate) fn invalidate(&mut self) {
        let released = self.release();
        if let Some(binding) = &self.binding {
            binding.ctx.data_mut(|data| {
                let id = capture_id(binding.viewport);
                if let Some(mut slot) = data
                    .get_temp::<Slot>(id)
                    .filter(|slot| slot.instance == binding.instance)
                {
                    slot.request = None;
                    data.insert_temp(id, slot);
                }
            });
            if !released {
                binding.ctx.request_repaint_after_for(
                    std::time::Duration::from_millis(50),
                    binding.viewport,
                );
            }
        }
    }

    fn acquire(&mut self, window: &Arc<Window>) -> bool {
        if !window.has_focus() {
            return false;
        }
        if let Err(error) = window.set_cursor_grab(CursorGrabMode::Locked) {
            log::warn!("RDP cursor capture failed: {error}");
            return false;
        }
        self.grabbed = Some(Arc::clone(window));
        if window.has_focus() {
            return true;
        }
        self.release();
        false
    }

    fn release(&mut self) -> bool {
        if let Some(window) = self.grabbed.take() {
            if let Err(error) = window.set_cursor_grab(CursorGrabMode::None) {
                log::warn!("RDP cursor release failed: {error}");
                self.grabbed = Some(window);
                return false;
            }
        }
        true
    }

    pub(crate) fn clear(&mut self) {
        self.release();
        if let Some(binding) = self.binding.take() {
            binding.ctx.data_mut(|data| {
                let id = capture_id(binding.viewport);
                if data
                    .get_temp::<Slot>(id)
                    .is_some_and(|slot| slot.instance == binding.instance)
                {
                    data.remove::<Slot>(id);
                }
            });
        }
    }
}

impl Drop for NativeCursorCapture {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledgment_belongs_to_the_latest_request_and_native_window() {
        let ctx = Context::default();
        let viewport = ViewportId::ROOT;
        let other = ViewportId::from_hash_of("other");
        let hwnd = 10;
        let first = generation();
        assert_eq!(request_rdp_cursor_capture(&ctx, viewport, hwnd, true), None);
        ctx.data_mut(|data| {
            data.insert_temp(
                capture_id(viewport),
                Slot {
                    instance: first,
                    hwnd,
                    request: None,
                },
            );
        });
        assert_eq!(request_rdp_cursor_capture(&ctx, other, hwnd, true), None);
        assert_eq!(
            request_rdp_cursor_capture(&ctx, viewport, hwnd + 1, true),
            None
        );
        let second = generation();
        ctx.data_mut(|data| {
            data.insert_temp(
                capture_id(other),
                Slot {
                    instance: second,
                    hwnd: hwnd + 1,
                    request: None,
                },
            );
        });
        let other_grab = request_rdp_cursor_capture(&ctx, other, hwnd + 1, true).unwrap();

        let grab = request_rdp_cursor_capture(&ctx, viewport, hwnd, true).unwrap();
        let release = request_rdp_cursor_capture(&ctx, viewport, hwnd, false).unwrap();
        assert!(!finish(&ctx, other, second, release, false));
        assert!(!finish(&ctx, viewport, first, grab, true));
        assert!(finish(&ctx, viewport, first, release, false));
        assert_eq!(
            rdp_cursor_capture_result(&ctx, viewport, hwnd, release),
            Some(false)
        );
        assert_eq!(rdp_cursor_capture_result(&ctx, viewport, hwnd, grab), None);

        let grab = request_rdp_cursor_capture(&ctx, viewport, hwnd, true).unwrap();
        let mut native = NativeCursorCapture {
            binding: Some(Binding {
                ctx: ctx.clone(),
                viewport,
                instance: first,
                hwnd,
            }),
            grabbed: None,
        };
        assert!(finish(&ctx, viewport, first, grab, true));
        assert_eq!(
            rdp_cursor_capture_result(&ctx, viewport, hwnd, grab),
            Some(true)
        );
        native.invalidate();
        assert_eq!(rdp_cursor_capture_result(&ctx, viewport, hwnd, grab), None);
        assert!(!finish(&ctx, viewport, first, grab, true));
        assert!(finish(&ctx, other, second, other_grab, true));
        assert_eq!(
            rdp_cursor_capture_result(&ctx, other, hwnd + 1, other_grab),
            Some(true)
        );
        drop(native);
        assert_eq!(request_rdp_cursor_capture(&ctx, viewport, hwnd, true), None);

        let next = generation();
        ctx.data_mut(|data| {
            data.insert_temp(
                capture_id(viewport),
                Slot {
                    instance: next,
                    hwnd,
                    request: None,
                },
            );
        });
        let reused = request_rdp_cursor_capture(&ctx, viewport, hwnd, true).unwrap();
        assert!(!finish(&ctx, viewport, first, reused, true));
        assert!(finish(&ctx, viewport, next, reused, true));
        release_rdp_cursor_capture(&ctx, viewport, hwnd, grab);
        assert_eq!(
            rdp_cursor_capture_result(&ctx, viewport, hwnd, reused),
            Some(true)
        );
        release_rdp_cursor_capture(&ctx, viewport, hwnd, reused);
        assert_eq!(
            rdp_cursor_capture_result(&ctx, viewport, hwnd, reused),
            None
        );
    }
}
