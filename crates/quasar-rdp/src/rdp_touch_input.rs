use std::collections::{BTreeMap, VecDeque};

use ironrdp_rdpei::{
    contact::{ContactSample, ContactState, TouchFrameBuilder, TouchPhase, transition},
    pdu::{PenContact, PenContactFlags, PenEventPdu, PenFlags, PenFrame, RdpeiPdu},
};

const MAX_QUEUED_INPUT: usize = 64;
const MAX_COORDINATE: i32 = 0x1fff_ffff;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NativeId {
    pub device: u64,
    pub pointer: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PenAttributes {
    pub flags: Option<PenFlags>,
    pub rotation: Option<u16>,
    pub tilt: Option<(i16, i16)>,
}

#[derive(Clone, Copy, Debug)]
pub enum ToolSample {
    Finger(TouchPhase),
    Pen {
        state: ContactSample,
        begins_contact: bool,
        attributes: PenAttributes,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct NativeSample {
    pub id: NativeId,
    pub tool: ToolSample,
    pub position: (f64, f64),
    pub pressure: Option<f64>,
    pub timestamp_us: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopRect {
    pub min: (f64, f64),
    pub max: (f64, f64),
    pub remote_origin: (i32, i32),
    pub remote_size: (u16, u16),
}

impl DesktopRect {
    fn map(self, position: (f64, f64), allow_outside: bool) -> Option<(i32, i32)> {
        let map_axis = |axis: f64, from: f64, to: f64, origin: i32, size: u16| {
            if !axis.is_finite()
                || !from.is_finite()
                || !to.is_finite()
                || to <= from
                || size == 0
                || (!allow_outside && (axis < from || axis >= to))
            {
                return None;
            }
            let unit = ((axis - from) / (to - from)).clamp(0.0, 1.0);
            if !unit.is_finite() {
                return None;
            }
            let pixel = ((unit * f64::from(size)) as u16).min(size - 1);
            let coordinate = origin.checked_add(i32::from(pixel))?;
            (-MAX_COORDINATE..=MAX_COORDINATE)
                .contains(&coordinate)
                .then_some(coordinate)
        };
        Some((
            map_axis(
                position.0,
                self.min.0,
                self.max.0,
                self.remote_origin.0,
                self.remote_size.0,
            )?,
            map_axis(
                position.1,
                self.min.1,
                self.max.1,
                self.remote_origin.1,
                self.remote_size.1,
            )?,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routed {
    Rdpei,
    Unhandled,
    Backpressure,
}

#[derive(Clone, Copy)]
struct Pen {
    id: u8,
    state: ContactState,
    position: (i32, i32),
    pressure: Option<u32>,
    attributes: PenAttributes,
}

impl Pen {
    fn contact(self, flags: PenContactFlags) -> PenContact {
        let mut contact = PenContact::new(self.id, self.position.0, self.position.1, flags);
        if let Some(flags) = self.attributes.flags {
            contact = contact.with_pen_flags(flags);
        }
        if let Some(pressure) = self.pressure {
            contact = contact.with_pressure(pressure);
        }
        if let Some(rotation) = self.attributes.rotation {
            contact = contact.with_rotation(rotation % 360);
        }
        if let Some((x, y)) = self.attributes.tilt {
            contact = contact.with_tilt(x.clamp(-90, 90), y.clamp(-90, 90));
        }
        contact
    }

    fn steady(self) -> PenContact {
        let mut flags = PenContactFlags::UPDATE | PenContactFlags::INRANGE;
        if self.state == ContactState::Engaged {
            flags |= PenContactFlags::INCONTACT;
        }
        self.contact(flags)
    }

    fn canceled(self) -> PenContact {
        let flags = match self.state {
            ContactState::Engaged => PenContactFlags::UP,
            ContactState::Hovering => PenContactFlags::UPDATE,
        };
        PenContact::new(
            self.id,
            self.position.0,
            self.position.1,
            flags | PenContactFlags::CANCELED,
        )
    }
}

pub struct TouchInput {
    touch: TouchFrameBuilder,
    finger_ids: BTreeMap<NativeId, u8>,
    max_fingers: u16,
    pens: BTreeMap<NativeId, Pen>,
    max_pens: u8,
    last_pen_frame_us: Option<u64>,
    pending: VecDeque<RdpeiPdu>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl TouchInput {
    pub fn new(max_fingers: u16, pen: bool, multipen: bool) -> Self {
        let max_fingers = max_fingers.min(256);
        Self {
            touch: TouchFrameBuilder::new(max_fingers),
            finger_ids: BTreeMap::new(),
            max_fingers,
            pens: BTreeMap::new(),
            max_pens: if !pen {
                0
            } else if multipen {
                4
            } else {
                1
            },
            last_pen_frame_us: None,
            pending: VecDeque::new(),
        }
    }

    pub fn has_active_contact(&self) -> bool {
        !self.finger_ids.is_empty()
            || self.pens.values().any(|pen| pen.state == ContactState::Engaged)
    }

    pub fn push(&mut self, sample: NativeSample, rect: DesktopRect) -> Routed {
        if self.pending.len() >= MAX_QUEUED_INPUT {
            return Routed::Backpressure;
        }
        let pressure = sample
            .pressure
            .filter(|value| value.is_finite())
            .map(|value| (value.clamp(0.0, 1.0) * 1024.0).round() as u32);
        match sample.tool {
            ToolSample::Finger(phase) => self.finger(sample, phase, rect, pressure),
            ToolSample::Pen {
                state,
                begins_contact,
                attributes,
            } => self.pen(sample, state, begins_contact, attributes, rect, pressure),
        }
    }

    pub fn next(&self) -> Option<&RdpeiPdu> {
        self.pending.front()
    }

    pub fn sent(&mut self) {
        self.pending.pop_front();
    }

    pub fn cancel_pointer(&mut self, pointer: u32, timestamp_us: u64) {
        let fingers: Vec<_> = self
            .finger_ids
            .iter()
            .filter(|(key, _)| key.pointer == pointer)
            .map(|(key, &id)| (*key, id))
            .collect();
        for (key, id) in fingers {
            self.touch.push(
                u64::from(id),
                TouchPhase::Canceled,
                0,
                0,
                None,
                timestamp_us,
            );
            self.finger_ids.remove(&key);
        }
        self.take_touch(timestamp_us);
        let mut contacts = Vec::new();
        self.pens.retain(|key, pen| {
            if key.pointer != pointer {
                return true;
            }
            contacts.push(pen.canceled());
            false
        });
        if !contacts.is_empty() {
            contacts.extend(self.pens.values().map(|pen| pen.steady()));
            self.queue_pen(timestamp_us, contacts);
        }
    }

    pub fn cancel_all(&mut self, timestamp_us: u64) {
        self.touch.cancel_all(timestamp_us);
        self.finger_ids.clear();
        self.take_touch(timestamp_us);
        if self.pens.is_empty() {
            return;
        }
        let contacts = std::mem::take(&mut self.pens)
            .into_values()
            .map(Pen::canceled)
            .collect();
        self.queue_pen(timestamp_us, contacts);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset(&mut self) {
        self.touch.reset();
        self.finger_ids.clear();
        self.pens.clear();
        self.last_pen_frame_us = None;
        self.pending.clear();
    }

    fn take_touch(&mut self, timestamp: u64) {
        if let Some(event) = self.touch.take_event(timestamp) {
            self.pending.push_back(RdpeiPdu::Touch(event));
        }
    }

    fn finger(
        &mut self,
        sample: NativeSample,
        phase: TouchPhase,
        rect: DesktopRect,
        pressure: Option<u32>,
    ) -> Routed {
        let previous = self.finger_ids.get(&sample.id).copied();
        let ending = matches!(phase, TouchPhase::Ended | TouchPhase::Canceled);
        let position = rect.map(sample.position, previous.is_some());
        let (id, (x, y)) = match (previous, position) {
            (Some(id), Some(position)) => (id, position),
            (Some(id), None) if ending => (id, (0, 0)),
            (Some(_), None) => return Routed::Rdpei,
            (None, Some(position)) if phase == TouchPhase::Started => {
                let Some(id) = (0..self.max_fingers)
                    .map(|id| id as u8)
                    .find(|id| !self.finger_ids.values().any(|in_use| in_use == id))
                else {
                    return Routed::Unhandled;
                };
                self.finger_ids.insert(sample.id, id);
                (id, position)
            }
            _ => return Routed::Unhandled,
        };
        self.touch
            .push(u64::from(id), phase, x, y, pressure, sample.timestamp_us);
        self.take_touch(sample.timestamp_us);
        if ending {
            self.finger_ids.remove(&sample.id);
        }
        Routed::Rdpei
    }

    fn pen(
        &mut self,
        sample: NativeSample,
        local: ContactSample,
        begins_contact: bool,
        attributes: PenAttributes,
        rect: DesktopRect,
        pressure: Option<u32>,
    ) -> Routed {
        let previous = self.pens.get(&sample.id).copied();
        if previous.is_none() && local.in_contact && !begins_contact {
            return Routed::Unhandled;
        }
        let Some(change) = transition(previous.map(|pen| pen.state), local) else {
            return Routed::Unhandled;
        };
        let position = rect.map(sample.position, previous.is_some());
        let mut pen = match previous {
            Some(pen) => pen,
            None => {
                let Some(position) = position else {
                    return Routed::Unhandled;
                };
                let Some(id) =
                    (0..self.max_pens).find(|id| !self.pens.values().any(|pen| pen.id == *id))
                else {
                    return Routed::Unhandled;
                };
                let Some(state) = change.next else {
                    return Routed::Unhandled;
                };
                Pen {
                    id,
                    state,
                    position,
                    pressure,
                    attributes,
                }
            }
        };
        if !change.keeps_position() && !local.canceled {
            if let Some(position) = position {
                pen.position = position;
            }
        }
        pen.attributes = attributes;
        pen.pressure = pressure;
        let mut contacts = vec![pen.contact(change.pen_flags())];
        contacts.extend(
            self.pens
                .iter()
                .filter(|(id, _)| **id != sample.id)
                .map(|(_, pen)| pen.steady()),
        );
        if let Some(state) = change.next {
            pen.state = state;
            self.pens.insert(sample.id, pen);
        } else {
            self.pens.remove(&sample.id);
        }
        self.queue_pen(sample.timestamp_us, contacts);
        Routed::Rdpei
    }

    fn queue_pen(&mut self, timestamp_us: u64, contacts: Vec<PenContact>) {
        let offset = self
            .last_pen_frame_us
            .map_or(0, |last| timestamp_us.saturating_sub(last));
        self.last_pen_frame_us = (!self.pens.is_empty()).then_some(timestamp_us);
        self.pending.push_back(RdpeiPdu::Pen(PenEventPdu::new(
            0,
            vec![PenFrame::new(offset, contacts)],
        )));
    }
}


