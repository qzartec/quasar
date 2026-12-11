
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    marker::PhantomData,
    mem::{MaybeUninit, size_of},
    ptr,
    rc::Rc,
    time::Instant,
};

use ironrdp_rdpei::{
    contact::{ContactSample, TouchPhase},
    pdu::PenFlags,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::{Pointer::*, Touch::*},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

use crate::rdp_touch_input::{
    DesktopRect, NativeId, NativeSample, PenAttributes, Routed, ToolSample, TouchInput,
};
use ironrdp_rdpei::{RdpeiInputState, pdu::RdpeiPdu};

const SUBCLASS_ID: usize = 0x42415450;
const MAX_OBSERVATIONS: usize = 256;

#[derive(Clone, Copy, Debug)]
pub enum Observation {
    Sample(NativeSample),
    CancelPointer(u32),
}

#[derive(Default)]
pub struct Batch {
    pub interrupted: bool,
    pub observations: VecDeque<Observation>,
}

impl Batch {
    fn push(&mut self, observation: Observation) -> bool {
        if self.observations.len() == MAX_OBSERVATIONS {
            self.interrupt();
            false
        } else {
            self.observations.push_back(observation);
            true
        }
    }

    fn interrupt(&mut self) {
        self.observations.clear();
        self.interrupted = true;
    }
}

struct Entry {
    generation: usize,
    armed: bool,
    epoch: Instant,
    batch: Batch,
    route: Option<(DesktopRect, RdpeiInputState)>,
    mapper: Option<TouchInput>,
    claims: VecDeque<(u32, bool)>,
    seen_pointer_frames: VecDeque<(u32, u32, u32)>,
    wake: Rc<dyn Fn()>,
}

const MAX_SEEN_POINTER_FRAMES: usize = 64;

impl Entry {
    fn is_duplicate_pointer_frame(&mut self, key: (u32, u32, u32)) -> bool {
        if self.seen_pointer_frames.contains(&key) {
            return true;
        }
        if self.seen_pointer_frames.len() >= MAX_SEEN_POINTER_FRAMES {
            self.seen_pointer_frames.pop_front();
        }
        self.seen_pointer_frames.push_back(key);
        false
    }
    fn interrupt(&mut self) {
        self.batch.interrupt();
        self.map_observations(false, false);
    }

    fn map_observations(&mut self, produces_egui_touch: bool, consume_complete: bool) -> bool {
        let batch = std::mem::take(&mut self.batch);
        let timestamp = u64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(u64::MAX);
        let Some(mapper) = &mut self.mapper else {
            return false;
        };
        if batch.interrupted {
            mapper.cancel_all(timestamp);
        }
        let Some((rect, _)) = self.route else {
            return false;
        };
        let mut saw_sample = false;
        let mut all_handled = true;
        let mut handled_pen = false;
        let mut claims = Vec::new();
        for observation in batch.observations {
            match observation {
                Observation::CancelPointer(id) => mapper.cancel_pointer(id, timestamp),
                Observation::Sample(sample) => {
                    saw_sample = true;
                    let accepted = match mapper.push(sample, rect) {
                        Routed::Rdpei => true,
                        Routed::Unhandled => false,
                        Routed::Backpressure => {
                            mapper.cancel_all(timestamp);
                            true
                        }
                    };
                    all_handled &= accepted;
                    handled_pen |= accepted && matches!(sample.tool, ToolSample::Pen { .. });
                    if produces_egui_touch && matches!(sample.tool, ToolSample::Finger(_)) {
                        claims.push((sample.id.pointer, accepted));
                    }
                }
            }
        }
        if consume_complete && (handled_pen || (saw_sample && all_handled)) {
            return true;
        }
        for claim in claims {
            if self.claims.len() == MAX_OBSERVATIONS {
                self.claims.pop_front();
            }
            self.claims.push_back(claim);
        }
        false
    }
}

#[derive(Default)]
struct Observers {
    next_generation: usize,
    windows: BTreeMap<isize, Entry>,
}

impl Observers {
    fn remove_instance(&mut self, hwnd: isize, generation: usize) -> Option<Entry> {
        if self.windows.get(&hwnd)?.generation != generation {
            return None;
        }
        self.windows.remove(&hwnd)
    }
}

thread_local! {
    static OBSERVERS: RefCell<Observers> = RefCell::new(Observers::default());
}

pub struct DigitizerObserver {
    hwnd: isize,
    generation: usize,
    _ui_thread: PhantomData<Rc<()>>,
}

impl DigitizerObserver {
    pub fn attach(hwnd: isize, wake: impl Fn() + 'static) -> Option<Self> {
        let window = hwnd as HWND;
        if window.is_null()
            || unsafe { GetWindowThreadProcessId(window, ptr::null_mut()) != GetCurrentThreadId() }
        {
            return None;
        }
        let generation = OBSERVERS.with(|observers| {
            let mut observers = observers.borrow_mut();
            if observers.windows.contains_key(&hwnd) {
                return None;
            }
            let generation = observers.next_generation.checked_add(1)?;
            observers.next_generation = generation;
            observers.windows.insert(
                hwnd,
                Entry {
                    generation,
                    armed: false,
                    epoch: Instant::now(),
                    batch: Batch::default(),
                    route: None,
                    mapper: None,
                    claims: VecDeque::new(),
                    seen_pointer_frames: VecDeque::new(),
                    wake: Rc::new(wake),
                },
            );
            Some(generation)
        })?;
        if unsafe { SetWindowSubclass(window, Some(observe), SUBCLASS_ID, generation) } == 0 {
            OBSERVERS.with(|observers| observers.borrow_mut().windows.remove(&hwnd));
            return None;
        }
        Some(Self {
            hwnd,
            generation,
            _ui_thread: PhantomData,
        })
    }

    pub fn set_armed(&self, requested: bool) {
        self.with_entry(|entry| {
            let armed = requested && unsafe { GetForegroundWindow() as isize == self.hwnd };
            if !armed && entry.armed {
                entry.interrupt();
            }
            entry.armed = armed;
        });
    }

    pub fn route(&self, rect: DesktopRect, state: RdpeiInputState) {
        self.with_entry(|entry| {
            if entry.route.is_some_and(|(old, _)| old != rect) {
                entry.interrupt();
            }
            entry.route = Some((rect, state));
            if entry.mapper.is_none() {
                entry.mapper = Some(TouchInput::new(
                    if state.touch {
                        ironrdp_client::rdp::RDPEI_MAX_TOUCH_CONTACTS
                    } else {
                        0
                    },
                    state.pen,
                    state.multipen,
                ));
            }
        });
    }

    pub fn generation(&self) -> usize {
        self.generation
    }

    pub fn is_live(&self) -> bool {
        self.with_entry(|_| ()).is_some()
    }

    pub fn claim(hwnd: isize, generation: usize, id: u64) -> bool {
        OBSERVERS
            .try_with(|observers| {
                let mut observers = observers.try_borrow_mut().ok()?;
                let entry = observers.windows.get_mut(&hwnd)?;
                if entry.generation != generation {
                    return None;
                }
                let index = entry
                    .claims
                    .iter()
                    .position(|(claimed, _)| u64::from(*claimed) == id)?;
                entry.claims.remove(index).map(|(_, mapped)| mapped)
            })
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    pub fn has_active_contact(&self) -> bool {
        self.with_entry(|entry| entry.mapper.as_ref().is_some_and(TouchInput::has_active_contact))
            .unwrap_or(false)
    }

    pub fn next_packet(&self) -> Option<RdpeiPdu> {
        self.with_entry(|entry| entry.mapper.as_ref()?.next().cloned())
            .flatten()
    }

    pub fn packet_sent(&self) {
        self.with_entry(|entry| {
            if let Some(mapper) = &mut entry.mapper {
                mapper.sent();
            }
        });
    }

    pub fn stop(&self) {
        self.with_entry(|entry| {
            entry.armed = false;
            entry.interrupt();
        });
    }

    fn with_entry<T>(&self, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        OBSERVERS.with(|observers| {
            let mut observers = observers.borrow_mut();
            observers
                .windows
                .get_mut(&self.hwnd)
                .filter(|entry| entry.generation == self.generation)
                .map(f)
        })
    }
}

impl Drop for DigitizerObserver {
    fn drop(&mut self) {
        let removed = OBSERVERS
            .try_with(|observers| {
                observers
                    .borrow_mut()
                    .remove_instance(self.hwnd, self.generation)
                    .is_some()
            })
            .unwrap_or(false);
        if removed {
            unsafe { RemoveWindowSubclass(self.hwnd as HWND, Some(observe), SUBCLASS_ID) };
        }
    }
}

unsafe extern "system" fn observe(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    generation: usize,
) -> LRESULT {
    let wake = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if message == WM_NCDESTROY {
            let removed = OBSERVERS
                .try_with(|observers| {
                    observers
                        .try_borrow_mut()
                        .ok()?
                        .remove_instance(window as isize, generation)
                })
                .ok()
                .flatten();
            if removed.is_some() {
                unsafe { RemoveWindowSubclass(window, Some(observe), SUBCLASS_ID) };
            }
            return removed.map(|entry| (entry.wake, false));
        }

        OBSERVERS
            .try_with(|observers| {
                let mut observers = observers.try_borrow_mut().ok()?;
                let entry = observers.windows.get_mut(&(window as isize))?;
                if entry.generation != generation || !entry.armed {
                    return None;
                }
                let active = unsafe { GetForegroundWindow() == window };
                let lost_focus = matches!(message, WM_KILLFOCUS | WM_CANCELMODE)
                    || message == WM_ACTIVATE && wparam as u16 == WA_INACTIVE as u16;
                if lost_focus || !active {
                    entry.armed = false;
                    entry.interrupt();
                    return Some((Rc::clone(&entry.wake), false));
                }
                if message == WM_POINTERCAPTURECHANGED {
                    entry
                        .batch
                        .push(Observation::CancelPointer(wparam as u16 as u32));
                    entry.map_observations(false, false);
                    return Some((Rc::clone(&entry.wake), false));
                }

                let now_us = u64::try_from(entry.epoch.elapsed().as_micros()).unwrap_or(u64::MAX);
                let samples: Option<Vec<(Option<(u32, u32, u32)>, NativeSample)>> = match message {
                    WM_TOUCH => read_touch(window, wparam as u16 as usize, lparam, now_us)
                        .map(|v| v.into_iter().map(|s| (None, s)).collect()),
                    WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERENTER
                    | WM_POINTERLEAVE => {
                        read_pointer(window, wparam as u16 as u32, message, now_us)
                    }
                    _ => return None,
                };
                match samples {
                    Some(samples) if samples.is_empty() => return None,
                    Some(samples) => {
                        for (frame_key, sample) in samples {
                            if let Some(key) = frame_key {
                                if entry.is_duplicate_pointer_frame(key) {
                                    continue;
                                }
                            }
                            if !entry.batch.push(Observation::Sample(sample)) {
                                break;
                            }
                        }
                    }
                    None => entry.batch.interrupt(),
                }
                let produces_egui_touch = matches!(
                    message,
                    WM_TOUCH | WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP
                );
                let handled = entry.map_observations(produces_egui_touch, true);
                Some((Rc::clone(&entry.wake), handled))
            })
            .ok()
            .flatten()
    }))
    .ok()
    .flatten();
    if let Some((wake, handled)) = wake {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
        if handled {
            if message == WM_TOUCH {
                unsafe { CloseTouchInputHandle(lparam as HTOUCHINPUT) };
            } else if matches!(message, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP) {
                unsafe { SkipPointerFrameMessages(wparam as u16 as u32) };
            }
            return 0;
        }
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

fn read_history<T: Copy>(
    mut read: impl FnMut(*mut u32, *mut u32, *mut T) -> i32,
) -> Option<Vec<T>> {
    let (mut entries, mut pointers) = (0u32, 0u32);
    if read(&mut entries, &mut pointers, ptr::null_mut()) == 0 {
        return None;
    }
    let capacity = entries.checked_mul(pointers)? as usize;
    if capacity == 0 || capacity > MAX_OBSERVATIONS {
        return None;
    }
    let mut storage = vec![MaybeUninit::<T>::uninit(); capacity];
    if read(&mut entries, &mut pointers, storage.as_mut_ptr().cast()) == 0 {
        return None;
    }
    let count = entries.checked_mul(pointers)? as usize;
    if count > storage.len() {
        return None;
    }
    let row_width = pointers.max(1) as usize;
    Some(
        storage[..count]
            .chunks(row_width)
            .rev()
            .flatten()
            .map(|sample| {
                unsafe { sample.assume_init() }
            })
            .collect(),
    )
}

fn read_pointer(
    window: HWND,
    id: u32,
    message: u32,
    now_us: u64,
) -> Option<Vec<(Option<(u32, u32, u32)>, NativeSample)>> {
    let mut kind = PT_POINTER;
    if unsafe { GetPointerType(id, &mut kind) } == 0 {
        return None;
    }
    match kind {
        PT_TOUCH => {
            if matches!(message, WM_POINTERENTER | WM_POINTERLEAVE) {
                return Some(Vec::new());
            }
            let mut history = read_history(|entries, pointers, buffer| unsafe {
                GetPointerFrameTouchInfoHistory(id, entries, pointers, buffer)
            })?;
            let latest = history.last()?.pointerInfo.dwTime;
            Some(
                history
                    .drain(..)
                    .filter_map(|row| {
                        let info = row.pointerInfo;
                        let pressure = (row.touchMask & TOUCH_MASK_PRESSURE != 0)
                            .then(|| f64::from(row.pressure) / 1024.0);
                        let tool = ToolSample::Finger(finger_phase(info.pointerFlags)?);
                        pointer_sample(
                            window,
                            info,
                            tool,
                            pressure,
                            timestamp(now_us, latest, info.dwTime),
                        )
                        .map(|sample| (Some((info.frameId, info.pointerId, info.dwTime)), sample))
                    })
                    .collect(),
            )
        }
        PT_PEN => {
            let history = if matches!(message, WM_POINTERENTER | WM_POINTERLEAVE) {
                let mut row = MaybeUninit::<POINTER_PEN_INFO>::uninit();
                if unsafe { GetPointerPenInfo(id, row.as_mut_ptr()) } == 0 {
                    return None;
                }
                vec![unsafe { row.assume_init() }]
            } else {
                read_history(|entries, pointers, buffer| unsafe {
                    GetPointerFramePenInfoHistory(id, entries, pointers, buffer)
                })?
            };
            let latest = history.last()?.pointerInfo.dwTime;
            Some(
                history
                    .into_iter()
                    .filter_map(|row| {
                        let flags = row.pointerInfo.pointerFlags;
                        let leaving = message == WM_POINTERLEAVE;
                        let state = ContactSample {
                            in_range: !leaving && flags & POINTER_FLAG_INRANGE != 0,
                            in_contact: !leaving && flags & POINTER_FLAG_INCONTACT != 0,
                            canceled: flags & POINTER_FLAG_CANCELED != 0,
                        };
                        let (attributes, pressure) = pen_fields(row);
                        let tool = ToolSample::Pen {
                            state,
                            begins_contact: flags & POINTER_FLAG_DOWN != 0,
                            attributes,
                        };
                        pointer_sample(
                            window,
                            row.pointerInfo,
                            tool,
                            pressure,
                            timestamp(now_us, latest, row.pointerInfo.dwTime),
                        )
                        .map(|sample| {
                            (
                                Some((
                                    row.pointerInfo.frameId,
                                    row.pointerInfo.pointerId,
                                    row.pointerInfo.dwTime,
                                )),
                                sample,
                            )
                        })
                    })
                    .collect(),
            )
        }
        _ => Some(Vec::new()),
    }
}

fn timestamp(now_us: u64, newest_ms: u32, sample_ms: u32) -> u64 {
    now_us.saturating_sub(u64::from(newest_ms.wrapping_sub(sample_ms)) * 1000)
}

fn pointer_sample(
    window: HWND,
    info: POINTER_INFO,
    tool: ToolSample,
    pressure: Option<f64>,
    timestamp_us: u64,
) -> Option<NativeSample> {
    let mut point = info.ptPixelLocation;
    if info.hwndTarget != window || unsafe { ScreenToClient(window, &mut point) } == 0 {
        return None;
    }
    Some(NativeSample {
        id: NativeId {
            device: info.sourceDevice as usize as u64,
            pointer: info.pointerId,
        },
        tool,
        position: (f64::from(point.x), f64::from(point.y)),
        pressure,
        timestamp_us,
    })
}

fn finger_phase(flags: u32) -> Option<TouchPhase> {
    if flags & POINTER_FLAG_CANCELED != 0 {
        Some(TouchPhase::Canceled)
    } else if flags & POINTER_FLAG_DOWN != 0 {
        Some(TouchPhase::Started)
    } else if flags & POINTER_FLAG_UP != 0 {
        Some(TouchPhase::Ended)
    } else if flags & POINTER_FLAG_UPDATE != 0 && flags & POINTER_FLAG_INCONTACT != 0 {
        Some(TouchPhase::Moved)
    } else {
        None
    }
}

fn pen_fields(row: POINTER_PEN_INFO) -> (PenAttributes, Option<f64>) {
    let mut flags = PenFlags::empty();
    flags.set(
        PenFlags::BARREL_PRESSED,
        row.penFlags & PEN_FLAG_BARREL != 0,
    );
    flags.set(
        PenFlags::ERASER_PRESSED,
        row.penFlags & PEN_FLAG_ERASER != 0,
    );
    flags.set(PenFlags::INVERTED, row.penFlags & PEN_FLAG_INVERTED != 0);
    let attributes = PenAttributes {
        flags: Some(flags),
        rotation: (row.penMask & PEN_MASK_ROTATION != 0).then(|| (row.rotation % 360) as u16),
        tilt: (row.penMask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y) != 0).then(|| {
            let x = if row.penMask & PEN_MASK_TILT_X != 0 {
                row.tiltX.clamp(-90, 90)
            } else {
                0
            };
            let y = if row.penMask & PEN_MASK_TILT_Y != 0 {
                row.tiltY.clamp(-90, 90)
            } else {
                0
            };
            (x as i16, y as i16)
        }),
    };
    let pressure = (row.penMask & PEN_MASK_PRESSURE != 0).then(|| f64::from(row.pressure) / 1024.0);
    (attributes, pressure)
}

fn read_touch(
    window: HWND,
    count: usize,
    lparam: LPARAM,
    timestamp_us: u64,
) -> Option<Vec<NativeSample>> {
    if count == 0 || count > MAX_OBSERVATIONS {
        return None;
    }
    let mut rows = vec![MaybeUninit::<TOUCHINPUT>::uninit(); count];
    if unsafe {
        GetTouchInputInfo(
            lparam as HTOUCHINPUT,
            count as u32,
            rows.as_mut_ptr().cast(),
            size_of::<TOUCHINPUT>() as i32,
        )
    } == 0
    {
        return None;
    }
    Some(
        rows.into_iter()
            .filter_map(|row| {
                let row = unsafe { row.assume_init() };
                let flags = row.dwFlags;
                let mut point = POINT {
                    x: row.x.div_euclid(100),
                    y: row.y.div_euclid(100),
                };
                if unsafe { ScreenToClient(window, &mut point) } == 0 {
                    return None;
                }
                let tool = if flags & TOUCHEVENTF_PEN != 0 {
                    ToolSample::Pen {
                        state: ContactSample {
                            in_range: flags & TOUCHEVENTF_UP == 0,
                            in_contact: flags & TOUCHEVENTF_UP == 0,
                            canceled: flags & TOUCHEVENTF_PALM != 0,
                        },
                        begins_contact: flags & TOUCHEVENTF_DOWN != 0,
                        attributes: PenAttributes::default(),
                    }
                } else {
                    let phase = if flags & TOUCHEVENTF_PALM != 0 {
                        TouchPhase::Canceled
                    } else if flags & TOUCHEVENTF_UP != 0 {
                        TouchPhase::Ended
                    } else if flags & TOUCHEVENTF_DOWN != 0 {
                        TouchPhase::Started
                    } else if flags & TOUCHEVENTF_MOVE != 0 {
                        TouchPhase::Moved
                    } else {
                        return None;
                    };
                    ToolSample::Finger(phase)
                };
                Some(NativeSample {
                    id: NativeId {
                        device: row.hSource as usize as u64,
                        pointer: row.dwID,
                    },
                    tool,
                    position: (
                        f64::from(point.x) + f64::from(row.x.rem_euclid(100)) / 100.0,
                        f64::from(point.y) + f64::from(row.y.rem_euclid(100)) / 100.0,
                    ),
                    pressure: None,
                    timestamp_us,
                })
            })
            .collect(),
    )
}


