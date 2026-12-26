//! Stepper motors: a rotor that is pulled after a field, and the field that a driver turns.
//!
//! Positions count full steps. The pull depends on how far the rotor is behind, and repeats
//! every four steps. So a motor that is asked too much slips and stays behind by a
//! multiple of four, as a real one does.

use std::f64::consts::FRAC_PI_2;

/// The time is worked out in pieces of at most this many seconds.
const PIECE: f64 = 5e-5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motor {
    pub steps_per_turn: f64,
    /// What the full field does to the rotor with its load, in steps/s².
    pub pull: f64,
    /// The speed at which the coils have lost a third of that, in steps/s at 12 V.
    pub fade: f64,
    pub friction: f64,
}

impl Motor {
    /// A NEMA 17 of 1.8° with a light load.
    pub const NEMA17: Self = Self { steps_per_turn: 200., pull: 4e5, fade: 3000., friction: 1.5e4 };
    /// The small geared one. Steps are those of its output shaft, with the 64:1 its makers name.
    pub const GEARED: Self = Self { steps_per_turn: 2048., pull: 1.3e5, fade: 1200., friction: 1e4 };
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rotor {
    /// Where the field points, counted on through all turns.
    pub field: f64,
    /// How strong it is, 0 to 1.
    pub strength: f64,
    pub at: f64,
    /// Steps per second.
    pub speed: f64,
    slipped: i64,
    /// Seconds for which lost steps are still mentioned.
    pub lost: f64,
}

impl Rotor {
    /// Points the field to a place within four steps, the short way.
    pub fn point(&mut self, to: f64) {
        self.field += (to - self.field + 2.).rem_euclid(4.) - 2.;
    }

    /// Lets the field pull for `dt` seconds. `volts` are those of the driver's supply.
    pub fn turn(&mut self, m: &Motor, volts: f64, dt: f64) {
        self.lost = (self.lost - dt).max(0.);
        let mut left = dt;
        while left > 0. {
            let h = left.min(PIECE);
            left -= h;
            let fade = (1. + (self.speed / (m.fade * volts.max(1.) / 12.)).powi(2)).sqrt();
            let pull = self.strength * m.pull / fade * ((self.field - self.at) * FRAC_PI_2).sin();
            if self.speed == 0. && pull.abs() <= m.friction {
                break;
            }
            // Moving in the field brakes the rotor, and moving at all rubs.
            let speed = self.speed + h * (pull - 100. * self.strength * self.speed);
            let rub = h * m.friction;
            self.speed = if speed.abs() <= rub { 0. } else { speed - rub * speed.signum() };
            self.at += self.speed * h;
        }
        let slipped = ((self.field - self.at) / 4.).round() as i64;
        if std::mem::replace(&mut self.slipped, slipped) != slipped && self.strength > 0. {
            self.lost = 1.;
        }
    }
}

/// Where four coils in a circle pull, and how strongly. `None` if they pull nowhere.
pub fn coils(on: [bool; 4]) -> Option<(f64, f64)> {
    let side = |a: usize, b: usize| f64::from(u8::from(on[a])) - f64::from(u8::from(on[b]));
    let (x, y) = (side(0, 2), side(1, 3));
    (x != 0. || y != 0.).then(|| ((y.atan2(x) / FRAC_PI_2).rem_euclid(4.), x.hypot(y).min(1.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turns the field step by step at this rate, and says how many steps the rotor made.
    fn drive(m: &Motor, rate: impl Fn(usize) -> f64, steps: usize, size: f64) -> (f64, bool) {
        let (mut r, mut lost) = (Rotor { strength: 1., ..Default::default() }, false);
        for i in 0..steps {
            r.field += size;
            r.turn(m, 12., 1. / rate(i));
            lost |= r.lost > 0.;
        }
        r.turn(m, 12., 0.3);
        (r.at, lost)
    }

    #[test]
    fn a_motor_follows_at_a_fitting_speed_and_slips_when_started_too_fast() {
        for (m, fine, wild) in [(Motor::NEMA17, 500., 3000.), (Motor::GEARED, 400., 2000.)] {
            let (at, lost) = drive(&m, |_| fine, 400, 1.);
            assert!((at - 400.).abs() < 0.1 && !lost, "{at}");
            let (at, lost) = drive(&m, |_| wild, 400, 1.);
            assert!(at < 300. && lost, "{at}");
            // What is missing is whole rounds of four steps.
            assert!(((400. - at) / 4. - ((400. - at) / 4.).round()).abs() < 0.05, "{at}");
        }
    }

    #[test]
    fn speeding_up_slowly_reaches_speeds_that_cannot_be_started_at() {
        let ramp = |i: usize| (4e4 + 4000. * i.min(3000 - i) as f64).sqrt().min(1800.);
        let (at, lost) = drive(&Motor::NEMA17, ramp, 3000, 1.);
        assert!((at - 3000.).abs() < 0.1 && !lost, "{at}");
        let (at, _) = drive(&Motor::NEMA17, |i| ramp(i.min(1500)), 3000, 1.);
        assert!(at > 3000.5, "stopped at once it runs past the place: {at}");
        assert!(drive(&Motor::NEMA17, |_| 1800., 3000, 1.).1, "without the ramp it slips");
    }

    #[test]
    fn small_steps_move_by_their_size() {
        let (at, _) = drive(&Motor::NEMA17, |_| 1600., 160, 1. / 16.);
        assert!((at - 10.).abs() < 0.1, "{at}");
    }

    #[test]
    fn coils_pull_in_order() {
        let on = |t: &str| coils(std::array::from_fn(|i| t.as_bytes()[i] == b'1')).map(|c| c.0);
        assert_eq!(["1000", "0100", "0010", "0001"].map(on), [0., 1., 2., 3.].map(Some));
        assert_eq!((on("1100"), on("0011")), (Some(0.5), Some(2.5)));
        assert_eq!((on("1010"), on("0000"), on("1111")), (None, None, None), "opposite ones cancel");
    }

    #[test]
    fn without_a_field_it_stays_where_it_is() {
        let mut r = Rotor { field: 1.9, ..Default::default() };
        r.turn(&Motor::NEMA17, 12., 1.);
        assert_eq!((r.at, r.speed), (0., 0.));
    }
}
