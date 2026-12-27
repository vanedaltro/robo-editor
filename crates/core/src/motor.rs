//! A small brushed gear motor, from the numbers that a shop or data sheet gives.

use crate::circuit::{Kind, Part, Value};

/// The voltage that the numbers are for.
const RATED: f64 = 6.;
/// Current and time constant of the motor that everything starts with, a common yellow one.
const IDLE: f64 = 500. / 7.;

/// The settings of a motor, by their place in `dials`.
pub const DIALS: &[Value] = &[
    Value { label: "Speed at 6 V", unit: "rpm", min: 10., max: 3000., default: 200., live: true },
    Value { label: "Stall current at 6 V", unit: "A", min: 0.1, max: 10., default: 1.5, live: true },
    Value { label: "No-load current", unit: "mA", min: 5., max: 1000., default: IDLE, live: true },
    Value { label: "Spin-up time", unit: "s", min: 0.02, max: 2., default: 0.1, live: true },
];
pub const ENCODER_DIALS: &[Value] = &[
    DIALS[0], DIALS[1], DIALS[2], DIALS[3],
    Value { label: "Steps per turn", unit: "", min: 4., max: 10000., default: 330., live: true },
];

pub fn is_dc(kind: Kind) -> bool {
    matches!(kind, Kind::DcMotor | Kind::EncoderMotor)
}

/// What the motor's wheel feels of the motor itself, at the shaft.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rotor {
    /// kg m², with the gears and the wheel.
    pub inertia: f64,
    /// N m of dry friction.
    pub drag: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motor {
    /// Volts at one turn a minute.
    pub volts_per_rpm: f64,
    pub ohms: f64,
    pub henry: f64,
    /// Amps that turning without a load takes.
    pub idle: f64,
    /// Seconds to reach 63 % of its speed.
    pub spin_up: f64,
    /// Steps of the encoder in one turn.
    pub counts: f64,
}

impl Default for Motor {
    fn default() -> Self {
        Self::new([DIALS[0].default, DIALS[1].default, DIALS[2].default, DIALS[3].default])
    }
}

impl Motor {
    /// From the first four of `DIALS`.
    pub fn new([rpm, stall, idle, spin_up]: [f64; 4]) -> Self {
        // One that needs more just to turn than it can take would never start.
        let (stall, idle) = (stall.max(1e-3), (idle / 1000.).min(stall * 0.8));
        let ohms = RATED / stall;
        Self { volts_per_rpm: (RATED - idle * ohms) / rpm.max(1e-3), ohms, henry: 5e-4 * ohms, idle, spin_up: spin_up.max(1e-3), counts: ENCODER_DIALS[4].default }
    }

    pub fn of(p: &Part) -> Self {
        let dials = p.dials();
        let at = |i: usize| dials.get(i).map_or(ENCODER_DIALS[i].default, |d| d.1);
        Self { counts: at(4), ..Self::new([at(0), at(1), at(2), at(3)]) }
    }

    /// N m for each amp, which is also volts for each radian a second.
    pub fn torque(&self) -> f64 {
        self.volts_per_rpm * 60. / std::f64::consts::TAU
    }

    /// The speed in rpm that this current could hold, before friction.
    pub fn holds(&self, amps: f64) -> f64 {
        amps * self.ohms / self.volts_per_rpm
    }

    pub fn rotor(&self) -> Rotor {
        let k = self.torque();
        Rotor { inertia: self.spin_up * k * k / self.ohms, drag: k * self.idle }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_motor_is_the_one_from_before() {
        let m = Motor::default();
        let near = |a: f64, b: f64| (a - b).abs() < b * 2e-3;
        assert!(near(m.volts_per_rpm, 6. / 210.) && near(m.ohms, 4.) && near(m.henry, 0.002) && near(m.holds(m.idle), 10.));
        assert!(near(m.rotor().inertia, 1.86e-3) && near(m.rotor().drag, 0.0195), "{:?}", m.rotor());
        // Without a load it runs as fast as the label says.
        let m = Motor::new([90., 0.7, 120., 0.2]);
        assert!(near((6. - m.idle * m.ohms) / m.volts_per_rpm, 90.));
    }
}
