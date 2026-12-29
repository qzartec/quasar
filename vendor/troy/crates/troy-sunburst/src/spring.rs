#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    pub stiffness: f32,
    pub damping: f32,
    pub epsilon: f32,
}

impl SpringParams {
    #[must_use]
    pub const fn new(stiffness: f32, damping: f32, epsilon: f32) -> Self {
        Self {
            stiffness,
            damping,
            epsilon,
        }
    }

    #[must_use]
    pub const fn blossom() -> Self {
        Self {
            stiffness: 135.0,
            damping: 19.0,
            epsilon: 0.001,
        }
    }

    #[must_use]
    pub const fn zoom() -> Self {
        Self {
            stiffness: 262.0,
            damping: 28.5,
            epsilon: 0.001,
        }
    }

    #[must_use]
    pub const fn hover_lift() -> Self {
        Self {
            stiffness: 1005.0,
            damping: 57.1,
            epsilon: 0.002,
        }
    }

    #[must_use]
    pub const fn collapse() -> Self {
        Self {
            stiffness: 376.0,
            damping: 33.4,
            epsilon: 0.001,
        }
    }

    #[must_use]
    pub const fn counter() -> Self {
        Self {
            stiffness: 225.0,
            damping: 28.5,
            epsilon: 0.01,
        }
    }

    #[must_use]
    pub fn damping_ratio(self) -> f32 {
        let stiffness = if self.stiffness.is_finite() {
            self.stiffness.max(1e-6)
        } else {
            1.0
        };
        let damping = if self.damping.is_finite() {
            self.damping.max(0.0)
        } else {
            0.0
        };
        let omega = stiffness.sqrt();
        damping / (2.0 * omega)
    }

    #[must_use]
    pub fn for_eco(self) -> Self {
        let base_stiffness = if self.stiffness.is_finite() && self.stiffness > 0.0 {
            self.stiffness.clamp(1e-4, 1e6)
        } else {
            1.0
        };
        let base_epsilon = if self.epsilon.is_finite() && self.epsilon > 0.0 {
            self.epsilon.max(1e-6)
        } else {
            0.001
        };
        let omega = (base_stiffness * 1.8).sqrt();
        Self {
            stiffness: omega * omega,
            damping: 2.0 * omega,
            epsilon: base_epsilon * 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpringState {
    pub value: f64,
    pub target: f64,
    pub velocity: f64,
}

impl SpringState {
    #[must_use]
    pub const fn new(initial: f64) -> Self {
        let safe = if initial.is_finite() { initial } else { 0.0 };
        Self {
            value: safe,
            target: safe,
            velocity: 0.0,
        }
    }

    #[must_use]
    pub const fn value_f32(&self) -> f32 {
        self.value as f32
    }

    #[must_use]
    pub const fn target_f32(&self) -> f32 {
        self.target as f32
    }

    #[must_use]
    pub const fn velocity_f32(&self) -> f32 {
        self.velocity as f32
    }

    pub fn set_target(&mut self, target: f64) {
        if !target.is_finite() {
            return;
        }
        self.target = target;
    }

    pub fn snap_to_target(&mut self) {
        if !self.target.is_finite() {
            self.target = if self.value.is_finite() {
                self.value
            } else {
                0.0
            };
        }
        self.value = self.target;
        self.velocity = 0.0;
    }

    #[must_use]
    pub fn effective_epsilon(&self, epsilon: f64) -> f64 {
        let base = if epsilon.is_finite() {
            epsilon.max(1e-7)
        } else {
            1e-7
        };
        let value_mag = if self.value.is_finite() {
            self.value.abs()
        } else {
            0.0
        };
        let target_mag = if self.target.is_finite() {
            self.target.abs()
        } else {
            0.0
        };
        let scale = target_mag.max(value_mag).max(1.0);
        base.max(scale * f64::EPSILON * 16.0)
    }

    #[must_use]
    pub fn is_settled(&self, epsilon: f64) -> bool {
        if !self.value.is_finite() || !self.target.is_finite() || !self.velocity.is_finite() {
            return true;
        }
        let eff_eps = self.effective_epsilon(epsilon);
        self.velocity.abs() < eff_eps && (self.target - self.value).abs() < eff_eps
    }

    pub fn step(&mut self, dt_sec: f32, params: SpringParams) -> bool {
        if !self.value.is_finite() || !self.target.is_finite() || !self.velocity.is_finite() {
            if !self.target.is_finite() {
                self.target = 0.0;
            }
            self.snap_to_target();
            return false;
        }

        let base_eps = if params.epsilon.is_finite() {
            f64::from(params.epsilon).max(1e-7)
        } else {
            1e-7
        };
        let eff_eps = self.effective_epsilon(base_eps);

        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return !self.is_settled(eff_eps);
        }
        if self.is_settled(eff_eps) {
            self.snap_to_target();
            return false;
        }

        let dt = f64::from(dt_sec.min(0.5));
        let prev_value = self.value;
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        let stiffness = if params.stiffness.is_finite() {
            f64::from(params.stiffness).max(1e-4)
        } else {
            1.0
        };
        let damping = if params.damping.is_finite() {
            f64::from(params.damping).max(0.0)
        } else {
            0.0
        };
        let omega = stiffness.sqrt();
        let zeta = damping / (2.0 * omega);

        let (x_next, v_next) = if zeta < 1.0 - 1e-4 {
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let (sin_t, cos_t) = (omega_d * dt).sin_cos();
            let c1 = x0;
            let c2 = (v0 + zeta * omega * x0) / omega_d;
            let x = decay * (c1 * cos_t + c2 * sin_t);
            let v = decay
                * ((-zeta * omega * c1 + omega_d * c2) * cos_t
                    + (-zeta * omega * c2 - omega_d * c1) * sin_t);
            (x, v)
        } else if zeta > 1.0 + 1e-4 {
            let root = (zeta * zeta - 1.0).sqrt();
            let r1 = -omega * (zeta - root);
            let r2 = -omega * (zeta + root);
            let c2 = (v0 - r1 * x0) / (r2 - r1);
            let c1 = x0 - c2;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            let x = c1 * e1 + c2 * e2;
            let v = c1 * r1 * e1 + c2 * r2 * e2;
            (x, v)
        } else {
            let decay = (-omega * dt).exp();
            let c1 = x0;
            let c2 = v0 + omega * x0;
            let x = decay * (c1 + c2 * dt);
            let v = decay * (c2 - omega * (c1 + c2 * dt));
            (x, v)
        };

        if !x_next.is_finite() || !v_next.is_finite() {
            self.snap_to_target();
            return false;
        }

        self.value = self.target + x_next;
        self.velocity = v_next;

        if self.value == prev_value || self.is_settled(eff_eps) {
            self.snap_to_target();
            false
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_expected_damping_ratios() {
        assert!((SpringParams::blossom().damping_ratio() - 0.82).abs() < 0.02);
        assert!((SpringParams::zoom().damping_ratio() - 0.88).abs() < 0.02);
        assert!((SpringParams::hover_lift().damping_ratio() - 0.90).abs() < 0.02);
        assert!((SpringParams::collapse().damping_ratio() - 0.86).abs() < 0.02);
        assert!((SpringParams::counter().damping_ratio() - 0.95).abs() < 0.02);

        let eco = SpringParams::blossom().for_eco();
        assert!((eco.damping_ratio() - 1.0).abs() < 1e-4);
        assert!(eco.stiffness > SpringParams::blossom().stiffness);
    }

    #[test]
    fn underdamped_spring_converges_and_auto_sleeps() {
        let mut s = SpringState::new(0.0);
        s.set_target(1.0);
        let params = SpringParams::blossom();

        let mut active = true;
        let mut steps = 0;
        let mut max_val = 0.0f64;
        while active && steps < 300 {
            active = s.step(1.0 / 120.0, params);
            max_val = max_val.max(s.value);
            steps += 1;
        }
        assert!(!active, "spring did not auto-sleep");
        assert_eq!(s.value, 1.0);
        assert_eq!(s.velocity, 0.0);
        assert_eq!(s.value_f32(), 1.0);
        assert_eq!(s.target_f32(), 1.0);
        assert_eq!(s.velocity_f32(), 0.0);
        assert!(max_val > 1.0);
    }

    #[test]
    fn frame_rate_independence_across_regimes() {
        let regimes = [
            SpringParams::blossom(),
            SpringParams::new(225.0, 30.0, 0.001),
            SpringParams::new(100.0, 30.0, 0.001),
        ];

        for params in regimes {
            let mut coarse = SpringState::new(0.0);
            coarse.set_target(10.0);
            coarse.step(0.16, params);

            let mut fine = SpringState::new(0.0);
            fine.set_target(10.0);
            for _ in 0..16 {
                fine.step(0.01, params);
            }

            assert!(
                (coarse.value - fine.value).abs() < 1e-3,
                "value drift for zeta={}: {} vs {}",
                params.damping_ratio(),
                coarse.value,
                fine.value
            );
            assert!(
                (coarse.velocity - fine.velocity).abs() < 1e-2,
                "velocity drift for zeta={}: {} vs {}",
                params.damping_ratio(),
                coarse.velocity,
                fine.velocity
            );
        }
    }

    #[test]
    fn handles_non_positive_dt_and_snap_to_target() {
        let mut s = SpringState::new(0.0);
        s.set_target(5.0);
        assert!(s.step(0.0, SpringParams::zoom()));
        assert!(s.step(-0.1, SpringParams::zoom()));
        assert!(s.step(f32::NAN, SpringParams::zoom()));
        assert!(s.step(f32::INFINITY, SpringParams::zoom()));

        s.snap_to_target();
        assert_eq!(s.value, 5.0);
        assert_eq!(s.velocity, 0.0);
        assert!(!s.step(0.016, SpringParams::zoom()));
    }

    #[test]
    fn rejects_nan_and_inf_everywhere() {
        let mut s = SpringState::new(f64::NAN);
        assert_eq!(s.value, 0.0);
        assert_eq!(s.target, 0.0);

        s.set_target(42.0);
        s.set_target(f64::NAN);
        s.set_target(f64::INFINITY);
        s.set_target(f64::NEG_INFINITY);
        assert_eq!(s.target, 42.0);

        s.value = f64::NAN;
        assert!(s.is_settled(0.01));
        assert!(!s.step(0.016, SpringParams::zoom()));
        assert_eq!(s.value, 42.0);
        assert_eq!(s.velocity, 0.0);

        s.target = f64::INFINITY;
        s.snap_to_target();
        assert_eq!(s.value, 42.0);
        assert_eq!(s.target, 42.0);

        s.value = f64::NAN;
        s.target = f64::NAN;
        s.snap_to_target();
        assert_eq!(s.value, 0.0);
        assert_eq!(s.target, 0.0);

        s.target = f64::NAN;
        assert!(!s.step(0.016, SpringParams::zoom()));
        assert_eq!(s.value, 0.0);

        let bad_params = SpringParams::new(f32::NAN, f32::INFINITY, f32::NAN);
        assert!(bad_params.damping_ratio().is_finite());
        let eco = bad_params.for_eco();
        assert!(eco.stiffness.is_finite() && eco.stiffness > 0.0);
        assert!(eco.damping.is_finite() && eco.damping > 0.0);
        assert!(eco.epsilon.is_finite() && eco.epsilon > 0.0);

        let mut s2 = SpringState::new(0.0);
        s2.set_target(10.0);
        let _ = s2.step(0.016, bad_params);
        assert!(s2.value.is_finite() && s2.velocity.is_finite());
    }

    #[test]
    fn converges_above_262gb_and_at_extreme_scales_without_ulp_stagnation() {
        let targets_mb = [262_144.0, 400_000.0, 20_000_000.0, 1e16];
        let params = SpringParams::counter();
        for target in targets_mb {
            for fps in [60.0f32, 240.0f32] {
                let mut s = SpringState::new(0.0);
                s.set_target(target);
                let dt = 1.0 / fps;
                let max_frames = (fps * 3.0) as usize;
                let mut frames = 0;
                while s.step(dt, params) && frames < max_frames {
                    frames += 1;
                }
                assert!(
                    frames < max_frames,
                    "spring failed to settle for target={target} at {fps}fps"
                );
                assert_eq!(s.value, target);
                assert_eq!(s.velocity, 0.0);
            }
        }
    }
}
