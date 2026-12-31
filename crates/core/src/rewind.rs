//! The last minutes of a simulation, to look at again.
//!
//! A frame holds all that the screen shows of a moment, so a tape of them is enough. A long run
//! stays on it from the start: its older part gets coarser and coarser.

use crate::engine::Frame;

pub struct Moment {
    /// Seconds since the simulation started.
    pub at: f64,
    pub frame: Frame,
}

/// Moments that are kept: two minutes at 33 a second.
const MOST: usize = 4000;

pub struct Tape {
    moments: Vec<Moment>,
    most: usize,
}

impl Default for Tape {
    fn default() -> Self {
        Self::new(MOST)
    }
}

impl Tape {
    pub fn new(most: usize) -> Self {
        Self { moments: Vec::new(), most: most.max(8) }
    }

    pub fn push(&mut self, at: f64, mut frame: Frame) {
        // The curves of a schematic are too large to keep all of them.
        frame.beside = None;
        // A clock that starts anew belongs to another run.
        if self.moments.last().is_some_and(|m| at < m.at) {
            self.moments.clear();
        }
        self.moments.push(Moment { at, frame });
        if self.moments.len() > self.most {
            self.thin();
        }
    }

    /// Drops every other moment of the older half, but none with something new to say.
    fn thin(&mut self) {
        let half = self.moments.len() / 2;
        let keep: Vec<bool> = (0..self.moments.len()).map(|i| {
            let news = || self.moments[i].frame.alerts.len() != self.moments[i - 1].frame.alerts.len();
            i >= half || i % 2 == 0 || news()
        }).collect();
        let before = self.moments.len();
        let mut k = keep.iter();
        self.moments.retain(|_| *k.next().unwrap_or(&true));
        if self.moments.len() == before {
            self.moments.drain(..before / 4);
        }
    }

    pub fn clear(&mut self) {
        self.moments.clear();
    }
    pub fn len(&self) -> usize {
        self.moments.len()
    }
    pub fn is_empty(&self) -> bool {
        self.moments.is_empty()
    }

    /// The first and the last moment, in seconds.
    pub fn span(&self) -> Option<(f64, f64)> {
        Some((self.moments.first()?.at, self.moments.last()?.at))
    }

    /// What there was to see at this time: the last moment until then, or the first one.
    pub fn at(&self, time: f64) -> Option<&Moment> {
        self.moments.get(self.index(time))
    }
    fn index(&self, time: f64) -> usize {
        self.moments.partition_point(|m| m.at <= time + 1e-9).saturating_sub(1)
    }

    /// The moment some steps before or after this time.
    pub fn beside(&self, time: f64, steps: isize) -> Option<f64> {
        let last = self.moments.len().checked_sub(1)?;
        Some(self.moments[self.index(time).saturating_add_signed(steps).min(last)].at)
    }

    /// The way the robot took until then, in metres.
    pub fn trail(&self, time: f64) -> Vec<(f64, f64)> {
        let until = self.moments.iter().take_while(|m| m.at <= time + 1e-9);
        until.filter_map(|m| m.frame.place.as_ref()).map(|p| (p.motion.robot.at.x, p.motion.robot.at.y)).collect()
    }
}

/// The value of a variable, with as many places as say something.
pub fn number(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{v}");
    }
    let places = if (100. ..1e15).contains(&v.abs()) { 2 } else if (0.01..100.).contains(&v.abs()) { 4 } else { return format!("{v:.3e}") };
    format!("{v:.places$}").trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::circuit::Circuit;
    use crate::project::{Template, create};
    use crate::sim::{Event, Simulation, inside};
    use std::sync::{Arc, Mutex};

    fn tape(times: impl IntoIterator<Item = f64>, most: usize) -> Tape {
        let mut t = Tape::new(most);
        times.into_iter().for_each(|at| t.push(at, Frame::default()));
        t
    }

    #[test]
    fn variables_are_short_and_not_wrong() {
        assert_eq!([3., -2.25, 0.1, 1234.5678, 0.00012, 1e20, -0.5].map(number), ["3", "-2.25", "0.1", "1234.57", "1.200e-4", "1.000e20", "-0.5"].map(String::from));
    }

    #[test]
    fn a_moment_is_found_by_its_time() {
        let t = tape([1., 2., 3.], 100);
        let at = |x: f64| t.at(x).unwrap().at;
        assert_eq!((at(0.), at(1.9), at(2.), at(99.)), (1., 1., 2., 3.));
        assert_eq!((t.beside(2., -1), t.beside(2., 5), t.beside(1., -3)), (Some(1.), Some(3.), Some(1.)));
        assert_eq!(t.span(), Some((1., 3.)));
        assert!(Tape::default().at(1.).is_none() && Tape::default().beside(1., 1).is_none());
        // Another run begins at zero.
        assert_eq!(tape([5., 6., 0.1], 100).span(), Some((0.1, 0.1)));
    }

    #[test]
    fn a_long_run_stays_from_its_start_and_keeps_its_alerts() {
        let mut t = Tape::new(100);
        for i in 0..5000 {
            let mut frame = Frame::default();
            if i >= 777 {
                frame.alerts.push((1, "too hot".into()));
            }
            t.push(i as f64, frame);
        }
        assert!(t.len() <= 100);
        assert_eq!(t.span(), Some((0., 4999.)));
        assert_eq!(t.moments.iter().find(|m| !m.frame.alerts.is_empty()).unwrap().at, 777.);
        assert!(t.moments.windows(2).all(|m| m[0].at < m[1].at));
        assert!(t.moments.windows(2).last().unwrap()[0].at == 4998., "the end stays fine");
    }

    /// The variables, the pins and the place of the robot, at the same moment.
    #[test]
    fn a_moment_of_a_simulation_knows_the_variables() {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "robot", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
        let code = "#include <Arduino.h>\n\
                    enum Mode { REST, GO }; Mode mode = REST; int count; float half = 0.5; bool on; long far[3]; const int FIXED = 3; double wide = -2.25; uint8_t small = 250;\n\
                    void setup() { pinMode(2, OUTPUT); }\n\
                    void loop() { count++; half = count / 2.0; on = count % 2; far[1] = -count; mode = count > 5 ? GO : REST; digitalWrite(2, on); delay(100); }\n";
        std::fs::write(p.main_file().unwrap(), code).unwrap();
        let t = Arc::new(Mutex::new(Tape::default()));
        let sim = Simulation::inside(inside::compile(&p).unwrap(), Circuit::new(p.board), p.board, {
            let t = t.clone();
            move |at, e| if let Event::Frame(f) = e { t.lock().unwrap().push(at.as_secs_f64(), f) }
        });
        (0..200).for_each(|_| sim.tick());
        let t = t.lock().unwrap();
        let value = |at: f64, name: &str| t.at(at).unwrap().frame.values.iter().find(|v| &*v.0 == name).map(|v| v.1);
        for (at, n) in [(0.35, 4.), (1.05, 11.), (1.95, 20.)] {
            assert_eq!(value(at, "count"), Some(n));
            assert_eq!((value(at, "half"), value(at, "on")), (Some(n / 2.), Some(n % 2.)));
            assert_eq!((value(at, "far[1]"), value(at, "mode")), (Some(-n), Some(f64::from(n > 5.))));
            assert_eq!(t.at(at).unwrap().frame.gpio[&2] > 1., n % 2. == 1., "the pin is of the same moment");
        }
        assert_eq!((value(1., "wide"), value(1., "small"), value(1., "FIXED")), (Some(-2.25), Some(250.), None));
        assert_eq!(t.at(1.).unwrap().frame.values[0].0.as_ref(), "mode", "in the order of the code");
    }
}
