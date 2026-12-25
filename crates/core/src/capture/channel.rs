//! Bounded recordings of one signal, and the queries drawing needs.

use super::Ns;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: Ns,
    pub volts: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub at: Ns,
    pub rising: bool,
}

/// The samples behind one pixel column. Draw a line from `min` to `max`, and
/// one from the last column's `last` to this one's `first`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    pub min: f64,
    pub max: f64,
    pub first: f64,
    pub last: f64,
}

/// A digital signal within one pixel column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Level at the end of the column. `None` where nothing was recorded.
    pub level: Option<bool>,
    /// With two or more, the column holds pulses too narrow to draw.
    pub edges: usize,
}

/// Where each of `width` equal columns of `from..to` ends.
fn column_ends(from: Ns, to: Ns, width: usize) -> impl Iterator<Item = Ns> {
    let (span, width) = (to as i128 - from as i128, if to > from { width } else { 0 });
    (1..=width).map(move |i| (from as i128 + span * i as i128 / width as i128) as Ns)
}

/// Samples summed up by one block, so wide views need not visit each sample.
const BLOCK: u64 = 64;

/// Voltage over time. Samples need not be evenly spaced.
#[derive(Clone, Debug)]
pub struct Analog {
    pub name: String,
    samples: VecDeque<Sample>,
    /// Lowest and highest volts of every 64 samples, counted from the first ever.
    blocks: VecDeque<(f64, f64)>,
    /// How many samples were dropped from the front.
    first: u64,
    capacity: usize,
    /// Time of the newest input, which may lie before the newest sample.
    heard: Ns,
    /// Samples refused because they came out of order.
    pub late: u64,
}

impl Analog {
    pub fn new(name: impl Into<String>, capacity: usize) -> Self {
        Self {
            name: name.into(),
            samples: VecDeque::new(),
            blocks: VecDeque::new(),
            first: 0,
            capacity: capacity.max(2),
            heard: Ns::MIN,
            late: 0,
        }
    }

    /// Returns whether the sample was kept. Late ones are counted and refused.
    /// A second value for the same moment is a step, and lands 1 ns later.
    pub fn push(&mut self, at: Ns, volts: f64) -> bool {
        if !volts.is_finite() {
            return false;
        }
        let mut place = at;
        if let Some(last) = self.samples.back() {
            if at < self.heard || last.at == Ns::MAX {
                self.late += 1;
                return false;
            }
            if at <= last.at {
                if volts == last.volts {
                    return false;
                }
                place = last.at + 1;
            }
        }
        self.heard = at;
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
            self.first += 1;
            if self.first.is_multiple_of(BLOCK) {
                self.blocks.pop_front();
            }
        }
        if (self.first + self.samples.len() as u64).is_multiple_of(BLOCK) || self.blocks.is_empty() {
            self.blocks.push_back((volts, volts));
        } else if let Some(b) = self.blocks.back_mut() {
            *b = (b.0.min(volts), b.1.max(volts));
        }
        self.samples.push_back(Sample { at: place, volts });
        true
    }

    /// Records a jump: the old voltage holds until just before `at`. Without
    /// this, a line drawn between two samples would show a slow ramp.
    pub fn step(&mut self, at: Ns, volts: f64) -> bool {
        if let Some(last) = self.samples.back().copied()
            && last.at < at.saturating_sub(1)
            && last.volts != volts
        {
            self.push(at - 1, last.volts);
        }
        self.push(at, volts)
    }

    pub fn clear(&mut self) {
        // The numbering goes on, so a trigger does not mistake new samples for old.
        let gone = self.first + self.samples.len() as u64;
        self.first = gone.next_multiple_of(BLOCK);
        self.samples.clear();
        self.blocks.clear();
        self.heard = Ns::MIN;
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
    /// Times of the oldest and newest sample.
    pub fn extent(&self) -> Option<(Ns, Ns)> {
        Some((self.samples.front()?.at, self.samples.back()?.at))
    }

    /// Index of the first sample at or after `at`.
    fn find(&self, at: Ns) -> usize {
        self.samples.partition_point(|s| s.at < at)
    }

    /// Samples in `from..=to`.
    pub fn within(&self, from: Ns, to: Ns) -> impl Iterator<Item = Sample> + Clone + '_ {
        let start = self.find(from);
        let end = self.samples.partition_point(|s| s.at <= to).max(start);
        self.samples.range(start..end).copied()
    }

    /// Samples in `from..=to` and one more on each side, so a line drawn
    /// through them reaches the edges. For views with fewer samples than pixels.
    pub fn line(&self, from: Ns, to: Ns) -> impl Iterator<Item = Sample> + Clone + '_ {
        let start = self.find(from).saturating_sub(1);
        let end = (self.samples.partition_point(|s| s.at <= to) + 1).min(self.samples.len());
        self.samples.range(start..end.max(start)).copied()
    }

    /// Splits `from..to` into `width` columns. A spike of one sample always
    /// shows in its column. Columns between two samples are empty.
    pub fn columns(&self, from: Ns, to: Ns, width: usize) -> Vec<Option<Column>> {
        let mut start = self.find(from);
        column_ends(from, to, width)
            .map(|end| {
                let range = start..self.find(end);
                start = range.end;
                (!range.is_empty()).then(|| {
                    let (min, max) = self.extremes(range.clone());
                    Column { min, max, first: self.samples[range.start].volts, last: self.samples[range.end - 1].volts }
                })
            })
            .collect()
    }

    fn extremes(&self, range: std::ops::Range<usize>) -> (f64, f64) {
        let (mut i, end) = (self.first + range.start as u64, self.first + range.end as u64);
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        while i < end {
            let (a, b, n) = if i.is_multiple_of(BLOCK) && i + BLOCK <= end {
                let (a, b) = self.blocks[(i / BLOCK - self.first / BLOCK) as usize];
                (a, b, BLOCK)
            } else {
                let v = self.samples[(i - self.first) as usize].volts;
                (v, v, 1)
            };
            (lo, hi) = (lo.min(a), hi.max(b));
            i += n;
        }
        (lo, hi)
    }

    /// Volts at one moment, on the line between its neighbours. `None` outside the recording.
    pub fn volts_at(&self, at: Ns) -> Option<f64> {
        let i = self.find(at);
        let after = *self.samples.get(i)?;
        if after.at == at {
            return Some(after.volts);
        }
        let before = self.samples[i.checked_sub(1)?];
        let x = (at as f64 - before.at as f64) / (after.at as f64 - before.at as f64);
        Some(before.volts + (after.volts - before.volts) * x)
    }

    /// The signal as a logic analyser would see it, for the decoders.
    pub fn to_digital(&self, level: f64, hysteresis: f64) -> Digital {
        let mut out = Digital::new(self.name.clone(), self.samples.len());
        let mut gate = Schmitt::new(level, hysteresis);
        for s in &self.samples {
            let unknown = gate.state().is_none();
            if let Some(e) = gate.feed(*s) {
                out.push(e.at, e.rising);
            } else if unknown && let Some(level) = gate.state() {
                out.push(s.at, level);
            }
        }
        if let Some(s) = self.samples.back() {
            out.advance(s.at);
        }
        out
    }

    pub(super) fn slice(&self, from: Ns, to: Ns) -> Self {
        let line = self.line(from, to);
        let mut out = Self::new(self.name.clone(), line.clone().count());
        for s in line {
            out.push(s.at, s.volts);
        }
        out
    }

    /// Samples from number `*next` on and not after `upto`, one per call.
    /// Returns whether samples were missed since the last call.
    pub(super) fn poll(&self, next: &mut u64, upto: Ns) -> (bool, Option<Sample>) {
        let missed = *next < self.first;
        *next = (*next).max(self.first);
        let s = self.samples.get((*next - self.first) as usize).copied().filter(|s| s.at <= upto);
        *next += s.is_some() as u64;
        (missed, s)
    }
}

/// A level over time, stored as the moments it changed.
#[derive(Clone, Debug)]
pub struct Digital {
    pub name: String,
    /// Levels alternate, so the times alone tell the signal.
    edges: VecDeque<Ns>,
    /// When the recording starts, and the level there.
    since: Option<(Ns, bool)>,
    until: Ns,
    first: u64,
    capacity: usize,
    heard: Ns,
    /// Changes refused because they came out of order.
    pub late: u64,
}

impl Digital {
    pub fn new(name: impl Into<String>, capacity: usize) -> Self {
        Self {
            name: name.into(),
            edges: VecDeque::new(),
            since: None,
            until: Ns::MIN,
            first: 0,
            capacity: capacity.max(2),
            heard: Ns::MIN,
            late: 0,
        }
    }

    /// Says that the signal has this level from `at` on. Returns whether that
    /// was a change. The first call sets the level and is not an edge. Late
    /// input is counted and refused. Two changes at the same moment both stay,
    /// 1 ns apart, so a pulse shorter than the clock's resolution still shows.
    pub fn push(&mut self, at: Ns, level: bool) -> bool {
        let Some((since, base)) = self.since else {
            self.since = Some((at, level));
            (self.until, self.heard) = (at, at);
            return false;
        };
        let last = self.edges.back().copied().unwrap_or(since);
        if at < self.heard || last == Ns::MAX {
            self.late += 1;
            return false;
        }
        self.heard = at;
        let changed = self.last_level() != Some(level);
        if changed {
            if self.edges.len() == self.capacity {
                // The recording now starts at its oldest edge, with the level after it.
                self.since = self.edges.pop_front().map(|t| (t, !base));
                self.first += 1;
            }
            self.edges.push_back(at.max(last + 1));
        }
        self.until = self.until.max(at).max(self.edges.back().copied().unwrap_or(at));
        changed
    }

    /// Says that nothing changed until `upto`.
    pub fn advance(&mut self, upto: Ns) {
        if self.since.is_some() {
            self.until = self.until.max(upto);
        }
    }

    /// Forgets the past and starts over, for when changes went missing.
    pub fn restart(&mut self, at: Ns, level: bool) {
        self.clear();
        self.push(at, level);
    }

    pub fn clear(&mut self) {
        // One extra, so a trigger notices the gap even if it had seen every edge.
        self.first += self.edges.len() as u64 + 1;
        self.edges.clear();
        self.since = None;
        (self.until, self.heard) = (Ns::MIN, Ns::MIN);
    }

    /// The number of edges in memory.
    pub fn len(&self) -> usize {
        self.edges.len()
    }
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }
    /// When the recording starts and until when it is known.
    pub fn extent(&self) -> Option<(Ns, Ns)> {
        self.since.map(|(at, _)| (at, self.until))
    }
    pub(super) fn until(&self) -> Option<Ns> {
        self.since.map(|_| self.until)
    }

    /// The level after the first `n` edges.
    fn level_after(&self, n: usize) -> Option<bool> {
        self.since.map(|(_, base)| base ^ (n % 2 == 1))
    }
    pub fn last_level(&self) -> Option<bool> {
        self.level_after(self.edges.len())
    }
    /// The level at one moment, after any change there. `None` outside the recording.
    pub fn level(&self, at: Ns) -> Option<bool> {
        let (since, until) = self.extent()?;
        if at < since || at > until {
            return None;
        }
        self.level_after(self.edges.partition_point(|t| *t <= at))
    }

    fn edge(&self, i: usize) -> Option<Edge> {
        Some(Edge { at: *self.edges.get(i)?, rising: self.level_after(i + 1)? })
    }

    /// Edges in `from..=to`.
    pub fn edges(&self, from: Ns, to: Ns) -> impl Iterator<Item = Edge> + Clone + '_ {
        let start = self.edges.partition_point(|t| *t < from);
        let end = self.edges.partition_point(|t| *t <= to).max(start);
        (start..end).filter_map(|i| self.edge(i))
    }

    /// The first edge of this kind at or after `at`.
    pub fn next_edge(&self, at: Ns, rising: bool) -> Option<Ns> {
        let i = self.edges.partition_point(|t| *t < at);
        let e = self.edge(i)?;
        if e.rising == rising { Some(e.at) } else { self.edge(i + 1).map(|e| e.at) }
    }

    /// Splits `from..to` into `width` columns. The time this takes does not
    /// grow with the number of edges in a column.
    pub fn columns(&self, from: Ns, to: Ns, width: usize) -> Vec<Cell> {
        let (since, until) = self.extent().unwrap_or((Ns::MAX, Ns::MIN));
        let mut begin = from;
        let mut start = self.edges.partition_point(|t| *t < from);
        column_ends(from, to, width)
            .map(|end| {
                let next = self.edges.partition_point(|t| *t < end);
                let known = end > since && begin <= until;
                let cell = Cell { level: self.level_after(next).filter(|_| known), edges: next - start };
                (begin, start) = (end, next);
                cell
            })
            .collect()
    }

    pub(super) fn slice(&self, from: Ns, to: Ns) -> Self {
        let mut out = Self::new(self.name.clone(), 0);
        let Some((since, until)) = self.extent() else { return out };
        let (from, to) = (from.max(since), to.min(until));
        if let Some(level) = self.level(from).filter(|_| from <= to) {
            out.push(from, level);
            out.edges = self.edges(from.saturating_add(1), to).map(|e| e.at).collect();
            out.capacity = out.edges.len().max(2);
            out.heard = out.edges.back().copied().unwrap_or(from);
            out.until = to;
        }
        out
    }

    /// Like [`Analog::poll`].
    pub(super) fn poll(&self, next: &mut u64, upto: Ns) -> (bool, Option<Edge>) {
        let missed = *next < self.first;
        *next = (*next).max(self.first);
        let e = self.edge((*next - self.first) as usize).filter(|e| e.at <= upto);
        *next += e.is_some() as u64;
        (missed, e)
    }
}

/// Turns volts into clean edges. The level counts as crossed once the signal
/// is `hysteresis` volts beyond it, but the edge is dated at the crossing.
#[derive(Clone, Debug)]
pub struct Schmitt {
    level: f64,
    hysteresis: f64,
    state: Option<bool>,
    crossed: Option<Ns>,
    last: Option<Sample>,
}

impl Schmitt {
    pub fn new(level: f64, hysteresis: f64) -> Self {
        Self { level, hysteresis: hysteresis.max(0.), state: None, crossed: None, last: None }
    }

    /// `None` until the signal has been clearly on one side.
    pub fn state(&self) -> Option<bool> {
        self.state
    }

    pub fn feed(&mut self, s: Sample) -> Option<Edge> {
        if let Some(p) = self.last.replace(s)
            && (p.volts >= self.level) != (s.volts >= self.level)
        {
            let x = (self.level - p.volts) / (s.volts - p.volts);
            self.crossed = Some(p.at + ((s.at as f64 - p.at as f64) * x).round() as Ns);
        }
        let now = match s.volts {
            v if v >= self.level + self.hysteresis => true,
            v if v < self.level - self.hysteresis => false,
            _ => return None,
        };
        let before = self.state.replace(now)?;
        (before != now).then(|| Edge { at: self.crossed.unwrap_or(s.at), rising: now })
    }
}
