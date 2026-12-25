//! An analog oscilloscope and a digital logic analyser, without the drawing.
//!
//! Feed a [`Capture`] with samples, edges or PWM settings, then call
//! [`Capture::commit`] to say how far the data is complete. Only then does the
//! trigger look at it, so channels may arrive one after the other.
//!
//! Times are nanoseconds in the clock of whoever feeds the capture. When that
//! clock starts over, as after a reset of the board, call [`Capture::clear`].

mod channel;
mod decode;
mod export;
mod measure;
mod pwm;
mod trigger;

pub use channel::{Analog, Cell, Column, Digital, Edge, Sample, Schmitt};
pub use decode::{I2c, Mark, Note, Order, Parity, Spi, Uart, estimate_baud};
pub use export::{csv, vcd};
pub use measure::{Cursors, Measures, Timing};
pub use pwm::{MAX_EDGES, Pwm};
pub use trigger::{Mode, Slope, Source, Trigger, When};

use std::sync::Arc;
use trigger::Scan;

/// Nanoseconds. Signed, so a window may start before the first sample.
pub type Ns = i64;

/// The signals of one capture, all on the same clock.
#[derive(Clone, Debug, Default)]
pub struct Channels {
    pub analog: Vec<Analog>,
    pub digital: Vec<Digital>,
}

impl Channels {
    /// A copy of one stretch of time, to keep or to export.
    pub fn slice(&self, from: Ns, to: Ns) -> Self {
        Self {
            analog: self.analog.iter().map(|c| c.slice(from, to)).collect(),
            digital: self.digital.iter().map(|c| c.slice(from, to)).collect(),
        }
    }
}

/// One triggered picture. It is a copy, so it stays while new data flows by.
#[derive(Clone, Debug)]
pub struct Sweep {
    pub channels: Channels,
    pub from: Ns,
    pub to: Ns,
    pub trigger: Ns,
}

/// What to draw now.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub channels: &'a Channels,
    pub from: Ns,
    pub to: Ns,
    /// Absent while the picture rolls without a trigger.
    pub trigger: Option<Ns>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Stopped,
    /// No trigger yet, or none since the last picture.
    Waiting,
    /// Triggered; the rest of the picture is still arriving.
    Filling,
    /// Auto mode found no trigger and shows the newest data.
    Rolling,
}

/// Auto mode waits at least this long for a trigger.
const PATIENCE: Ns = 50_000_000;

/// Records channels and picks the moments worth showing.
pub struct Capture {
    channels: Channels,
    /// One for each digital channel: its PWM generator, and the level it has while stopped.
    drives: Vec<(Option<Pwm>, Option<bool>)>,
    capacity: usize,
    trigger: Trigger,
    span: Ns,
    running: bool,
    now: Option<Ns>,
    scan: Scan,
    pending: Option<Ns>,
    /// Triggers before this moment are ignored.
    ready: Ns,
    sweep: Option<Arc<Sweep>>,
    edges: Vec<Edge>,
}

impl Capture {
    /// Keeps up to `capacity` samples or edges for each channel: 16 bytes for
    /// a sample, 8 for an edge, and as much again for the picture held.
    pub fn new(capacity: usize) -> Self {
        Self {
            channels: Channels::default(),
            drives: Vec::new(),
            capacity,
            trigger: Trigger::default(),
            span: 10_000_000,
            running: true,
            now: None,
            scan: Scan::default(),
            pending: None,
            ready: Ns::MIN,
            sweep: None,
            edges: Vec::new(),
        }
    }

    /// Returns the number to feed the channel by.
    pub fn add_analog(&mut self, name: impl Into<String>) -> usize {
        self.channels.analog.push(Analog::new(name, self.capacity));
        self.channels.analog.len() - 1
    }

    /// Returns the number to feed the channel by.
    pub fn add_digital(&mut self, name: impl Into<String>) -> usize {
        self.channels.digital.push(Digital::new(name, self.capacity));
        self.drives.push((None, None));
        self.channels.digital.len() - 1
    }

    /// Everything still in memory, for scrolling back while stopped.
    pub fn channels(&self) -> &Channels {
        &self.channels
    }

    pub fn push_volts(&mut self, channel: usize, at: Ns, volts: f64) {
        if self.running && let Some(c) = self.channels.analog.get_mut(channel) {
            c.push(at, volts);
        }
    }

    pub fn push_level(&mut self, channel: usize, at: Ns, level: bool) {
        let Some(c) = self.channels.digital.get_mut(channel) else { return };
        self.drives[channel].0 = None;
        if self.running {
            c.push(at, level);
        } else {
            self.drives[channel].1 = Some(level);
        }
    }

    /// Draws a pin that is only known as a duty cycle and a frequency, from
    /// where this channel ended until `until`. See [`Pwm`] for its limits.
    pub fn push_pwm(&mut self, channel: usize, duty: f64, hz: f64, until: Ns) {
        let Some(c) = self.channels.digital.get_mut(channel) else { return };
        let (drive, idle) = &mut self.drives[channel];
        // With nothing to continue from, the past stays unknown.
        let start = c.until().max(self.now).unwrap_or(until).min(until);
        let level = if self.running { c.last_level() } else { *idle };
        let pwm = drive.get_or_insert_with(|| Pwm::new(start, level.unwrap_or(duty > 0.)));
        let (from, before) = (pwm.at(), pwm.level());
        let skipped = pwm.advance(duty, hz, until, &mut self.edges);
        if !self.running {
            *idle = Some(pwm.level());
            return;
        }
        match skipped {
            // The level just after the gap is the opposite of the next edge.
            Some(at) => c.restart(at, self.edges.first().map_or(pwm.level(), |e| !e.rising)),
            None if c.last_level().is_none() => _ = c.push(from, before),
            None => {}
        }
        for e in &self.edges {
            c.push(e.at, e.rising);
        }
        c.advance(until);
    }

    /// Starts one digital channel anew, because changes before `at` went missing.
    pub fn restart(&mut self, channel: usize, at: Ns, level: bool) {
        self.push_level(channel, at, level);
        if self.running && let Some(c) = self.channels.digital.get_mut(channel) {
            c.restart(at, level);
        }
    }

    /// Forgets every signal but not the clock or the last picture, for a gap
    /// that no line should cross.
    pub fn forget(&mut self) {
        if self.running {
            self.channels.analog.iter_mut().for_each(Analog::clear);
            self.channels.digital.iter_mut().for_each(Digital::clear);
        }
    }

    /// Declares every channel complete until `upto`, and looks for triggers.
    pub fn commit(&mut self, upto: Ns) {
        if self.now.is_some_and(|now| upto < now) {
            return;
        }
        self.now = Some(upto);
        if !self.running {
            return;
        }
        for c in &mut self.channels.digital {
            c.advance(upto);
        }
        let (before, after) = self.shares();
        let mut done = None;
        loop {
            if let Some(t) = self.pending {
                if t.saturating_add(after) > upto {
                    break;
                }
                done = self.pending.take();
                if self.trigger.mode == Mode::Single {
                    break;
                }
            }
            self.pending = self.scan.next(&self.trigger, &self.channels, self.ready, upto);
            let Some(t) = self.pending else { break };
            // At least half a picture apart, so copying costs less than recording.
            self.ready = t.saturating_add(self.trigger.holdoff.max(after).max(self.span / 2).max(1));
        }
        // Several pictures may fit in one commit. Only the last would be seen.
        if let Some(t) = done {
            let (from, to) = (t.saturating_sub(before), t.saturating_add(after));
            self.sweep = Some(Arc::new(Sweep { channels: self.channels.slice(from, to), from, to, trigger: t }));
            if self.trigger.mode == Mode::Single {
                self.stop();
            }
        }
    }

    /// Time shown before and after the trigger.
    fn shares(&self) -> (Ns, Ns) {
        let before = (self.span as f64 * self.trigger.pre.clamp(0., 1.)) as Ns;
        (before, self.span - before)
    }

    pub fn trigger(&self) -> &Trigger {
        &self.trigger
    }

    /// Changes the trigger and arms it again, from the data that comes next.
    pub fn set_trigger(&mut self, trigger: Trigger) {
        self.trigger = trigger;
        self.rearm();
    }

    pub fn span(&self) -> Ns {
        self.span
    }

    /// Changes the length of the picture and arms the trigger again.
    pub fn set_span(&mut self, span: Ns) {
        self.span = span.max(1);
        self.rearm();
    }

    fn rearm(&mut self) {
        self.scan = Scan::skip_to(self.now);
        self.pending = None;
        self.ready = self.now.unwrap_or(Ns::MIN);
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Starts recording again, also after a single picture. The old data goes,
    /// because nobody knows what happened while recording was off.
    pub fn run(&mut self) {
        if std::mem::replace(&mut self.running, true) {
            return;
        }
        for c in &mut self.channels.analog {
            c.clear();
        }
        for (c, (_, idle)) in self.channels.digital.iter_mut().zip(&self.drives) {
            c.clear();
            if let (Some(level), Some(now)) = (*idle, self.now) {
                c.push(now, level);
            }
        }
        self.rearm();
    }

    /// Stops recording and keeps what is there.
    pub fn stop(&mut self) {
        if self.rolling() {
            // The picture on screen is the newest data, not the last trigger.
            self.sweep = None;
        }
        if std::mem::replace(&mut self.running, false) {
            for (c, (_, idle)) in self.channels.digital.iter().zip(&mut self.drives) {
                *idle = c.last_level();
            }
            self.pending = None;
        }
    }

    /// Forgets all data and the clock, but not the channels and settings.
    pub fn clear(&mut self) {
        for c in &mut self.channels.analog {
            c.clear();
        }
        for c in &mut self.channels.digital {
            c.clear();
        }
        self.drives.fill_with(Default::default);
        self.now = None;
        self.sweep = None;
        self.rearm();
    }

    /// The last triggered picture. Cheap to take out of a lock.
    pub fn sweep(&self) -> Option<Arc<Sweep>> {
        self.sweep.clone()
    }

    pub fn status(&self) -> Status {
        match () {
            _ if !self.running => Status::Stopped,
            _ if self.rolling() => Status::Rolling,
            _ if self.pending.is_some() => Status::Filling,
            _ => Status::Waiting,
        }
    }

    fn rolling(&self) -> bool {
        let Some(now) = self.now else { return false };
        self.trigger.mode == Mode::Auto
            && match &self.sweep {
                Some(s) => {
                    let wait = self.span.max(self.trigger.holdoff).max(PATIENCE);
                    self.pending.is_none() && now.saturating_sub(s.to) > wait
                }
                None => true,
            }
    }

    /// What to draw now. Nothing while normal or single mode waits for its first trigger.
    pub fn view(&self) -> Option<View<'_>> {
        let now = self.now?;
        match &self.sweep {
            Some(s) if !(self.running && self.rolling()) => {
                Some(View { channels: &s.channels, from: s.from, to: s.to, trigger: Some(s.trigger) })
            }
            _ if self.running && !self.rolling() => None,
            _ => Some(View { channels: &self.channels, from: now.saturating_sub(self.span), to: now, trigger: None }),
        }
    }
}

#[cfg(test)]
mod tests;
