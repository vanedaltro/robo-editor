//! A signal generator: a voltage that repeats, for trying filters, inputs and interrupts.

use crate::circuit::{Device, Kind, Part, Value};
use serde::{Deserialize, Serialize};

/// Ohms in its output, as in a real one.
pub const OHMS: f64 = 50.;
/// Seconds that a jump takes.
const RISE: f64 = 1e-6;
/// Pieces of a period in which curves are followed.
const PIECES: f64 = 64.;

/// The settings beside the frequency.
pub const DIALS: &[Value] = &[
    Value { label: "Low", unit: "V", min: -12., max: 12., default: 0., live: true },
    Value { label: "High", unit: "V", min: -12., max: 12., default: 3.3, live: true },
    Value { label: "Time high", unit: "%", min: 1., max: 99., default: 50., live: true },
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Sine,
    Square,
    Triangle,
    Sawtooth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Generator {
    pub shape: Shape,
    pub hz: f64,
    pub low: f64,
    pub high: f64,
    /// Share of the period for which a square wave is high.
    pub duty: f64,
}

impl Generator {
    pub fn of(p: &Part) -> Option<Self> {
        let (Kind::Generator, Device::Wave(shape)) = (p.kind, p.device()) else { return None };
        let dials = p.dials();
        let at = |i: usize| dials[i].1;
        Some(Self { shape, hz: at(0), low: at(1), high: at(2), duty: at(3) / 100. })
    }

    /// Volts at this many periods since the start.
    pub fn volts(&self, turns: f64) -> f64 {
        let x = turns.rem_euclid(1.);
        let share = match self.shape {
            Shape::Sine => 0.5 + 0.5 * (x * std::f64::consts::TAU).sin(),
            Shape::Square => (x < self.duty) as u8 as f64,
            Shape::Triangle => 1. - (2. * x - 1.).abs(),
            Shape::Sawtooth => x,
        };
        self.low + (self.high - self.low) * share
    }

    /// The moments in `dt` seconds after `turns` at which it bends or jumps.
    fn corners(&self, turns: f64, dt: f64, out: &mut Vec<f64>) {
        let (at, jumps): (&[f64], bool) = match self.shape {
            Shape::Sine => return,
            Shape::Square => (&[0., self.duty], true),
            Shape::Triangle => (&[0., 0.5], false),
            Shape::Sawtooth => (&[0.], true),
        };
        for corner in at {
            let mut k = (turns - corner - 1e-9).ceil();
            loop {
                let t = ((k + corner - turns) / self.hz).max(0.);
                if t >= dt {
                    break;
                }
                out.push(t);
                if jumps {
                    out.push(t + RISE);
                }
                k += 1.;
            }
        }
    }
}

/// Cuts `dt` seconds into pieces in which each generator, given with its place in its
/// period, moves almost evenly. Returns the end of each piece, `dt` being the last.
pub fn pieces(all: &[(Generator, f64)], dt: f64, most: usize) -> Vec<f64> {
    let mut ends = Vec::new();
    all.iter().for_each(|(g, turns)| g.corners(*turns, dt, &mut ends));
    if ends.len() > most {
        ends.clear();
    }
    let fastest = all.iter().map(|g| g.0.hz).fold(0., f64::max);
    let even = ((dt * fastest * PIECES).ceil() as usize).clamp(1, (most - ends.len()).max(1));
    ends.extend((1..=even).map(|k| dt * k as f64 / even as f64));
    ends.retain(|t| *t > 1e-9 && *t < dt - 1e-9);
    ends.push(dt);
    ends.sort_by(f64::total_cmp);
    ends.dedup_by(|a, b| *a - *b < 1e-9);
    ends
}

/// What an input reads: between these voltages the old level stands.
const FALLS: f64 = 1.;
const RISES: f64 = 2.;

/// A voltage on a GPIO that changes too fast for one reading a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    pub gpio: u8,
    /// Volts at these shares of the step, 0 to 1. Between them it moves evenly.
    pub points: Vec<(f64, f64)>,
    /// What a digital input reads from this share of the step on. The first is its start.
    pub edges: Vec<(f64, bool)>,
}

impl Wave {
    /// `None` when the voltage stands still. `level` is what the pin read before.
    pub fn new(gpio: u8, points: &[(f64, f64)], level: bool) -> Option<Self> {
        let (least, most) = points.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        if most - least < 0.002 {
            return None;
        }
        let mut edges = vec![(0., level)];
        let mut now = level;
        for w in points.windows(2) {
            let ((t0, v0), (t1, v1)) = (w[0], w[1]);
            let limit = if now { FALLS } else { RISES };
            if if now { v1 < limit } else { v1 > limit } {
                now = !now;
                let part = if v1 == v0 { 0. } else { ((limit - v0) / (v1 - v0)).clamp(0., 1.) };
                edges.push((t0 + (t1 - t0) * part, now));
            }
        }
        Some(Self { gpio, points: thin(points), edges })
    }

    /// For the programs that run beside Solder: `gpio points {millionths millivolts} {millionths level}`.
    pub fn line(&self) -> String {
        let share = |t: f64| (t * 1e6).round() as i64;
        let mut s = format!("{} {}", self.gpio, self.points.len());
        self.points.iter().for_each(|(t, v)| s += &format!(" {} {}", share(*t), (v * 1000.).round() as i64));
        self.edges.iter().for_each(|(t, high)| s += &format!(" {} {}", share(*t), *high as u8));
        s
    }

    /// The level at the end of the step.
    pub fn last(&self) -> bool {
        self.edges.last().is_some_and(|e| e.1)
    }
}

/// Leaves out the points that lie on the line between their neighbours, to 2 mV.
pub(crate) fn thin(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let Some(first) = points.first() else { return Vec::new() };
    let mut out = vec![*first];
    // The slopes from the last kept point that pass all points since.
    let (mut least, mut most) = (f64::MIN, f64::MAX);
    for w in points.windows(2) {
        let (before, p) = (w[0], w[1]);
        let mut from = out[out.len() - 1];
        let slope = |from: (f64, f64), v: f64| (v - from.1) / (p.0 - from.0).max(1e-12);
        if before != from && !(least..=most).contains(&slope(from, p.1)) {
            out.push(before);
            from = before;
            (least, most) = (f64::MIN, f64::MAX);
        }
        (least, most) = (least.max(slope(from, p.1 - 0.002)), most.min(slope(from, p.1 + 0.002)));
    }
    if points.len() > 1 {
        out.push(points[points.len() - 1]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Generator = Generator { shape: Shape::Square, hz: 1000., low: 0., high: 3., duty: 0.25 };

    #[test]
    fn each_shape_has_its_form() {
        let at = |shape, x| Generator { shape, ..G }.volts(x);
        assert_eq!([0., 0.2, 0.3, 1.1].map(|x| at(Shape::Square, x)), [3., 3., 0., 3.]);
        assert_eq!([0., 0.25, 0.5, 0.75].map(|x| at(Shape::Triangle, x)), [0., 1.5, 3., 1.5]);
        assert_eq!([0., 0.5, -0.25].map(|x| at(Shape::Sawtooth, x)), [0., 1.5, 2.25]);
        assert!([(0., 1.5), (0.25, 3.), (0.75, 0.)].iter().all(|(x, v)| (at(Shape::Sine, *x) - v).abs() < 1e-9));
    }

    #[test]
    fn pieces_end_at_every_corner_and_are_not_too_many() {
        let ends = pieces(&[(G, 0.5)], 0.01, 400);
        for k in 0..10 {
            for t in [0.0005, 0.00075] {
                let t = t + k as f64 / 1000.;
                assert!(ends.iter().any(|e| (e - t).abs() < 1e-9), "{t}");
            }
        }
        assert!(ends.len() <= 401 && ends.windows(2).all(|w| w[0] < w[1]) && ends.last() == Some(&0.01));
        let slow = Generator { shape: Shape::Sine, hz: 0.1, ..G };
        assert_eq!(pieces(&[(slow, 0.)], 0.01, 400), [0.01]);
        assert!(pieces(&[(G, 0.), (Generator { hz: 5000., ..G }, 0.3)], 0.01, 100).len() <= 101);
    }

    #[test]
    fn a_wave_keeps_its_form_with_few_points_and_knows_its_edges() {
        let line: Vec<_> = (0..=100).map(|k| (k as f64 / 100., 3. * (1. - (k as f64 / 50. - 1.).abs()))).collect();
        let w = Wave::new(4, &line, false).unwrap();
        assert_eq!(w.points.len(), 3, "{:?}", w.points);
        let near = |i: usize, t: f64, level| (w.edges[i].0 - t).abs() < 1e-6 && w.edges[i].1 == level;
        assert!(w.edges.len() == 3 && near(0, 0., false) && near(1, 1. / 3., true) && near(2, 5. / 6., false), "{:?}", w.edges);
        assert!(!w.last());
        assert_eq!(w.line(), "4 3 0 0 500000 3000 1000000 0 0 0 333333 1 833333 0");
        assert_eq!(Wave::new(4, &[(0., 1.), (1., 1.001)], true), None);
    }
}
