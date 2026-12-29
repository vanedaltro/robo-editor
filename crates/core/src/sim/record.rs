//! Turns what a running sketch does with its pins into the signals of the scope.
//!
//! All times are nanoseconds since the sketch started. The sketch stamps each
//! edge when it happens and says how far its report is complete, so neither the
//! solver's clock nor the delay of the pipe between them matters here.

use crate::capture::{Capture, Edge, Ns, Pwm};
use crate::engine::{Engine, Pin};
use crate::scope::Point;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum State {
    Level(bool),
    /// From the PWM hardware, so the edges between two reports are computed.
    Pwm { duty: f64, hz: f64 },
    Volts(f64),
    /// An input, and the level the sketch reads from it.
    Input(Pin, bool),
}

impl State {
    /// `high` is what the sketch reads from an input.
    pub fn of(pin: Pin, high: bool) -> Self {
        match pin {
            Pin::Drive { duty, hz } if duty > 0. && duty < 1. => Self::Pwm { duty, hz },
            Pin::Drive { duty, .. } => Self::Level(duty >= 1.),
            Pin::Volts(v) => Self::Volts(v),
            input => Self::Input(input, high),
        }
    }

    fn parse(word: &str) -> Option<Self> {
        let rest = word.get(1..)?;
        Some(match word.as_bytes()[0] {
            b'0' => Self::Level(false),
            b'1' => Self::Level(true),
            b'p' => {
                let (duty, hz) = rest.split_once('@')?;
                Self::Pwm { duty: duty.parse().ok()?, hz: hz.parse().ok()? }
            }
            b'v' => Self::Volts(rest.parse().ok()?),
            b'i' => Self::Input(Pin::Input, rest == "1"),
            b'u' => Self::Input(Pin::PullUp, rest == "1"),
            b'd' => Self::Input(Pin::PullDown, rest == "1"),
            _ => return None,
        })
    }
}

/// A `G` line of the sketch. See `runtime.cpp`.
#[derive(Debug, PartialEq)]
pub(super) struct Report {
    number: u32,
    until: Ns,
    fresh: bool,
    changes: Vec<(Ns, u8, State)>,
}

impl Report {
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split(' ');
        let (number, until) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
        let fresh = words.next()? == "1";
        let (mut at, mut changes) = (0, Vec::new());
        while let Some(delay) = words.next() {
            at += delay.parse::<Ns>().ok()?;
            changes.push((at, words.next()?.parse().ok()?, State::parse(words.next()?)?));
        }
        Some(Self { number, until, fresh, changes })
    }
}

/// The recording and the points it shows. Both change together.
pub(super) struct Shown {
    pub capture: Arc<Mutex<Capture>>,
    pub points: Mutex<(u32, Vec<Point>)>,
}

impl Shown {
    /// The recording, unless the user has chosen other points than those of `number`.
    fn capture(&self, number: u32) -> Option<MutexGuard<'_, Capture>> {
        let points = self.points.lock().unwrap();
        (points.0 == number).then(|| self.capture.lock().unwrap())
    }
}

/// One pin as far as it has been played.
struct Line {
    level: bool,
    /// While PWM runs: the generator, the duty and the frequency.
    pwm: Option<(Pwm, f64, f64)>,
}

struct Change {
    at: Ns,
    gpio: u8,
    level: bool,
    pin: Pin,
    /// Earlier edges of this pin are missing.
    gap: bool,
}

pub(super) struct Recorder {
    shown: Arc<Shown>,
    pub reports: Arc<Mutex<Vec<Report>>>,
    /// Those that the engine has heard, and that are not recorded yet.
    heard: Vec<Report>,
    number: u32,
    points: Vec<Point>,
    lines: BTreeMap<u8, Line>,
    /// What the pins do at `now`, for the engine.
    pins: BTreeMap<u8, Pin>,
    now: Option<Ns>,
    /// The pins of which the engine needs every edge, and how they have been played for it.
    listened: crate::board::PinSet,
    motors: (BTreeMap<u8, Line>, Option<Ns>),
    /// The last voltage of each analog channel.
    volts: Vec<Option<(Ns, f64)>>,
}

const fn drive(high: bool) -> Pin {
    Pin::Drive { duty: if high { 1. } else { 0. }, hz: 1000. }
}

impl Recorder {
    pub fn new(shown: Arc<Shown>) -> Self {
        Self { shown, reports: Arc::default(), heard: Vec::new(), number: 0, points: Vec::new(), lines: BTreeMap::new(), pins: BTreeMap::new(), now: None, listened: 0, motors: Default::default(), volts: Vec::new() }
    }

    /// Takes over the user's choice of points. Returns whether it changed.
    pub fn choose(&mut self, world: &mut dyn Engine) -> bool {
        let heard = std::mem::replace(&mut self.listened, world.listens());
        let points = self.shown.points.lock().unwrap();
        if points.0 == self.number {
            return self.listened != heard;
        }
        (self.number, self.points) = points.clone();
        drop(points);
        let ends: Vec<_> = self.points.iter().filter_map(|p| if let Point::Volts(e) = p { Some(*e) } else { None }).collect();
        world.set_probes(&ends);
        self.forget();
        true
    }

    /// The order for the sketch: which pins to watch. Voltages depend on all of them.
    pub fn order(&self) -> String {
        let mask = self.points.iter().fold(0, |m, p| m | match p {
            Point::Level(gpio) => 1u128.checked_shl(*gpio as u32).unwrap_or(0),
            Point::Volts(_) => crate::board::PinSet::MAX,
        });
        format!("{} {:x} {:x}", self.number, mask | self.listened, self.listened)
    }

    /// The sketch starts over, and its clock with it.
    pub fn restart(&mut self) {
        self.forget();
        self.motors = Default::default();
        self.reports.lock().unwrap().clear();
        self.heard.clear();
        if let Some(mut c) = self.shown.capture(self.number) {
            c.clear();
        }
    }

    fn forget(&mut self) {
        self.lines.clear();
        self.pins.clear();
        self.now = None;
        self.volts = vec![None; self.points.len()];
    }

    /// Notes what the pins did until `until`, in order, for the next `feed`. A `fresh`
    /// report begins a recording and has the state of every pin first.
    pub fn take(&mut self, until: Ns, fresh: bool, changes: Vec<(Ns, u8, State)>) {
        self.reports.lock().unwrap().push(Report { number: self.number, until, fresh, changes });
    }

    /// Tells the engine what the sketch reported since the last call. Before its next step, so
    /// that the step already answers to it.
    pub fn hear(&mut self, world: &mut dyn Engine) {
        let mut reports = std::mem::take(&mut *self.reports.lock().unwrap());
        self.follow(&reports, world);
        self.heard.append(&mut reports);
    }

    /// Records what the engine has heard, after its step.
    pub fn feed(&mut self, world: &mut dyn Engine) {
        // What came in the meantime waits for the next step, so that both know the same.
        if self.heard.is_empty() {
            self.hear(world);
        }
        let reports = std::mem::take(&mut self.heard);
        if self.points.is_empty() {
            return;
        }
        let (mut changes, mut fresh, mut edges, mut until) = (Vec::new(), false, Vec::new(), None);
        let number = self.number;
        for r in reports.into_iter().filter(|r| r.number == number) {
            if r.fresh {
                self.forget();
                changes.clear();
                fresh = true;
                self.now = Some(r.changes.first().map_or(r.until, |c| c.0));
            }
            // The rest of a recording whose beginning was dropped.
            if self.now.is_none() {
                continue;
            }
            for (at, gpio, state) in r.changes {
                change(&mut self.lines, at, gpio, state, &mut edges, &mut changes);
            }
            for (gpio, line) in &mut self.lines {
                line.play(*gpio, r.until, &mut edges, &mut changes);
            }
            until = Some(r.until);
        }
        let (Some(start), Some(until)) = (self.now, until) else { return };
        changes.sort_by_key(|c| c.at);

        // The sums are done before the lock is taken, because the interface draws from it.
        let mut readings = Vec::new();
        if self.points.iter().any(|p| matches!(p, Point::Volts(_))) {
            let seconds = |at: Ns| (at - start) as f64 * 1e-9;
            let list: Vec<_> = changes.iter().map(|c| (seconds(c.at), c.gpio, c.pin)).collect();
            readings = world.trace(&self.pins, &list, seconds(until));
        }
        self.pins.extend(changes.iter().map(|c| (c.gpio, c.pin)));
        self.now = Some(until);

        let Some(mut capture) = self.shown.capture(self.number) else { return };
        if fresh {
            capture.forget();
        }
        let channels = self.points.iter().filter_map(|p| if let Point::Level(g) = p { Some(*g) } else { None });
        for (channel, gpio) in channels.enumerate() {
            for c in changes.iter().filter(|c| c.gpio == gpio) {
                if c.gap {
                    capture.restart(channel, c.at, c.level);
                } else {
                    capture.push_level(channel, c.at, c.level);
                }
            }
        }
        for r in readings {
            let at = start + (r.at * 1e9).round() as Ns;
            for (channel, (v, last)) in r.volts.iter().zip(&mut self.volts).enumerate() {
                if let (true, Some((before, old)), Some(new)) = (r.jump, *last, *v)
                    && before < at - 1 && old != new
                {
                    // A line between the two would show a ramp.
                    capture.push_volts(channel, at - 1, old);
                }
                if let Some(v) = *v {
                    capture.push_volts(channel, at, v);
                }
                *last = v.map(|v| (at, v));
            }
        }
        capture.commit(until);
    }

    /// Tells the engine every edge it needs. The order they answer does not matter here.
    fn follow(&mut self, reports: &[Report], world: &mut dyn Engine) {
        if self.listened == 0 {
            self.motors = Default::default();
            return;
        }
        let (lines, now) = &mut self.motors;
        let (mut changes, mut edges) = (Vec::new(), Vec::new());
        let start = *now;
        for r in reports {
            for (at, gpio, state) in r.changes.iter().filter(|c| self.listened >> c.1 & 1 == 1) {
                change(lines, *at, *gpio, *state, &mut edges, &mut changes);
            }
            for (gpio, line) in lines.iter_mut() {
                line.play(*gpio, r.until, &mut edges, &mut changes);
            }
            *now = Some(r.until);
        }
        let Some(until) = *now else { return };
        let start = start.or(changes.first().map(|c| c.at)).unwrap_or(until);
        changes.sort_by_key(|c| c.at);
        let seconds = |at: Ns| (at - start).max(0) as f64 * 1e-9;
        let list: Vec<_> = changes.iter().map(|c| (seconds(c.at), c.gpio, c.pin)).collect();
        world.follow(&list, seconds(until));
    }
}

fn change(lines: &mut BTreeMap<u8, Line>, at: Ns, gpio: u8, state: State, edges: &mut Vec<Edge>, out: &mut Vec<Change>) {
    {
        let known = lines.contains_key(&gpio);
        let line = lines.entry(gpio).or_insert(Line { level: false, pwm: None });
        line.play(gpio, at, edges, out);
        let (level, pin) = match state {
            State::Pwm { duty, hz } => {
                if !known {
                    line.level = duty > 0.;
                    out.push(Change { at, gpio, level: line.level, pin: drive(line.level), gap: false });
                }
                let start = Pwm::new(at, line.level);
                let pwm = line.pwm.get_or_insert((start, duty, hz));
                (pwm.1, pwm.2) = (duty, hz);
                return;
            }
            State::Level(high) => (high, drive(high)),
            State::Volts(v) => (v > 1.65, Pin::Volts(v)),
            State::Input(pin, high) => (high, pin),
        };
        (line.level, line.pwm) = (level, None);
        out.push(Change { at, gpio, level, pin, gap: false });
    }
}

impl Line {
    /// Draws the edges of the PWM hardware until `until`. A steady level needs nothing.
    fn play(&mut self, gpio: u8, until: Ns, edges: &mut Vec<Edge>, out: &mut Vec<Change>) {
        let Some((pwm, duty, hz)) = &mut self.pwm else { return };
        let skipped = pwm.advance(*duty, *hz, until, edges);
        self.level = pwm.level();
        if let Some(at) = skipped {
            // The level just after the gap is the opposite of the next edge.
            let level = edges.first().map_or(self.level, |e| !e.rising);
            out.push(Change { at, gpio, level, pin: drive(level), gap: true });
        }
        out.extend(edges.iter().map(|e| Change { at: e.at, gpio, level: e.rising, pin: drive(e.rising), gap: false }));
    }
}

#[cfg(test)]
mod tests;
