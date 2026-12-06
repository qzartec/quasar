#[derive(Default)]
pub(crate) struct RelativeMouseInput {
    captured: bool,
    remainder_x: f64,
    remainder_y: f64,
}

impl RelativeMouseInput {
    pub(crate) fn set_captured(&mut self, captured: bool) {
        if self.captured != captured {
            self.reset();
            self.captured = captured;
        }
    }

    pub(crate) fn is_captured(&self) -> bool {
        self.captured
    }

    pub(crate) fn motion(&mut self, dx: f64, dy: f64) -> Option<(i16, i16)> {
        if !self.captured || !dx.is_finite() || !dy.is_finite() {
            return None;
        }
        let x = quantize(dx, &mut self.remainder_x);
        let y = quantize(dy, &mut self.remainder_y);
        (x != 0 || y != 0).then_some((x, y))
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

fn quantize(delta: f64, remainder: &mut f64) -> i16 {
    let accumulated = delta + *remainder;
    *remainder = accumulated.fract();
    accumulated
        .trunc()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}


