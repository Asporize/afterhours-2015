// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motion within one visit to a placed doughnut. Evaluate lateral slip over
//! a whole revolution: grip can return for part of a sustained sliding turn.
use super::{Configuration, Error, GRACE_SECONDS, Sample, finite};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlacedTurn {
    /// Signed angle in the current revolution.
    angle: f32,
    /// Integral of lateral slip with respect to absolute angle.
    slip_angle: f32,
    warmup: f32,
    lapsed: f32,
}

impl PlacedTurn {
    pub fn step(
        &mut self,
        configuration: Configuration,
        sample: Sample,
        elapsed: f32,
    ) -> Result<bool, Error> {
        configuration.validate()?;
        if finite(elapsed)? < 0.0 {
            return Err(Error::Bound);
        }
        let slip = sample.slip()?;
        let yaw = sample.yaw_rate()?;
        if elapsed == 0.0 {
            return Ok(false);
        }
        if yaw != 0.0 && self.angle.is_sign_negative() != yaw.is_sign_negative() {
            *self = Self {
                angle: 0.0f32.copysign(yaw),
                ..Self::default()
            };
        }
        if !slip.in_window(configuration) || yaw == 0.0 {
            self.lapsed = finite(self.lapsed + elapsed)?;
            if self.lapsed > GRACE_SECONDS {
                *self = Self::default();
            }
            return Ok(false);
        }
        self.lapsed = 0.0;
        let warmup = (configuration.time_in_donut_threshold - self.warmup).clamp(0.0, elapsed);
        self.warmup += warmup;
        let swept = finite(yaw.abs() * (elapsed - warmup))?;
        let needed = TAU - self.angle.abs();
        self.slip_angle += slip.scale * swept.min(needed);
        if swept < needed {
            self.angle += swept.copysign(yaw);
            return Ok(false);
        }

        let extra = swept - needed;
        let completed = self.slip_angle / TAU >= configuration.donut_scale_threshold
            || (extra >= TAU && slip.scale >= configuration.donut_scale_threshold);
        // A sample spanning the boundary also starts the following turn.
        self.angle = (extra % TAU).copysign(yaw);
        self.slip_angle = slip.scale * self.angle.abs();
        Ok(completed)
    }
}
