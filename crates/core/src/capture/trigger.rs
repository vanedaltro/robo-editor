//! Finds the moment that lines pictures up.

use super::{Channels, Ns, Schmitt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Analog(usize),
    Digital(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slope {
    Rising,
    Falling,
    Either,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Edge(Slope),
    /// A pulse of this level lasting `min..=max`. Triggers where the pulse ends.
    Pulse { high: bool, min: Ns, max: Ns },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Shows the newest data when no trigger comes.
    Auto,
    /// Keeps the last picture until the next trigger.
    Normal,
    /// Takes one picture and stops.
    Single,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trigger {
    pub source: Source,
    pub when: When,
    pub mode: Mode,
    /// Volts, for analog sources.
    pub level: f64,
    /// Volts the signal must pass the level by, so noise does not trigger.
    pub hysteresis: f64,
    /// Share of the picture before the trigger, 0 to 1. A trigger soon after
    /// the start still counts, and its picture begins empty.
    pub pre: f64,
    /// Shortest time from one trigger to the next.
    pub holdoff: Ns,
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            source: Source::Digital(0),
            when: When::Edge(Slope::Rising),
            mode: Mode::Auto,
            level: 1.65,
            hysteresis: 0.1,
            pre: 0.5,
            holdoff: 0,
        }
    }
}

/// How far the search has come, so each sample is looked at once.
#[derive(Default)]
pub(super) struct Scan {
    next: u64,
    gate: Option<Schmitt>,
    /// The last edge, where a pulse may have begun.
    begun: Option<Ns>,
    /// Data up to here only sets the state.
    after: Option<Ns>,
}

impl Scan {
    pub fn skip_to(now: Option<Ns>) -> Self {
        Self { after: now, ..Self::default() }
    }

    /// The next trigger not before `ready`, in data up to `upto`.
    pub fn next(&mut self, t: &Trigger, channels: &Channels, ready: Ns, upto: Ns) -> Option<Ns> {
        loop {
            let (missed, edge) = match t.source {
                Source::Digital(i) => {
                    let (missed, edge) = channels.digital.get(i)?.poll(&mut self.next, upto);
                    (missed, Some(edge?))
                }
                Source::Analog(i) => {
                    let (missed, sample) = channels.analog.get(i)?.poll(&mut self.next, upto);
                    if missed {
                        self.gate = None;
                    }
                    let gate = self.gate.get_or_insert_with(|| Schmitt::new(t.level, t.hysteresis));
                    (missed, gate.feed(sample?))
                }
            };
            if missed {
                self.begun = None;
            }
            let Some(e) = edge else { continue };
            let begun = self.begun.replace(e.at);
            let hit = match t.when {
                When::Edge(Slope::Either) => true,
                When::Edge(s) => e.rising == (s == Slope::Rising),
                When::Pulse { high, min, max } => {
                    e.rising != high && begun.is_some_and(|b| (min..=max).contains(&e.at.saturating_sub(b)))
                }
            };
            if hit && e.at >= ready && self.after.is_none_or(|a| e.at > a) {
                return Some(e.at);
            }
        }
    }
}
