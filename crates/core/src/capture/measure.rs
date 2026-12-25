//! Numbers read off a stretch of signal. `None` means the data cannot tell.

use super::{Analog, Digital, Edge, Ns, Sample, Schmitt};

/// Taken over whole periods only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timing {
    /// Hertz.
    pub frequency: Option<f64>,
    /// Seconds.
    pub period: Option<f64>,
    /// Share of the time spent high, 0 to 1.
    pub duty: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measures {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub peak_to_peak: Option<f64>,
    /// Weighted by time, so uneven sampling does not shift it.
    pub mean: Option<f64>,
    pub rms: Option<f64>,
    pub timing: Timing,
    /// Seconds from 10 % to 90 % of the way from `min` to `max`, averaged.
    /// `None` when an edge falls between two samples.
    pub rise: Option<f64>,
    pub fall: Option<f64>,
}

/// Below this swing, in volts, a signal counts as flat.
const FLAT: f64 = 1e-3;

impl Timing {
    /// From alternating edges. Needs three of them, which is one period.
    fn of(edges: impl Iterator<Item = Edge>) -> Self {
        let edges: Vec<Edge> = edges.collect();
        let periods = edges.len().saturating_sub(1) / 2;
        if periods == 0 {
            return Self::default();
        }
        let edges = &edges[..=periods * 2];
        let length = |from: Edge, to: Edge| (to.at - from.at) as f64;
        let total = length(edges[0], edges[periods * 2]);
        if total <= 0. {
            return Self::default();
        }
        let high: f64 = edges.windows(2).filter(|w| w[0].rising).map(|w| length(w[0], w[1])).sum();
        let period = total / periods as f64 / 1e9;
        Self { frequency: Some(1. / period), period: Some(period), duty: Some(high / total) }
    }
}

impl Digital {
    pub fn timing(&self, from: Ns, to: Ns) -> Timing {
        Timing::of(self.edges(from, to))
    }
}

impl Analog {
    /// Reads every sample in `from..=to`, so call it a few times a second
    /// rather than for each drawn frame when the window is large.
    pub fn measure(&self, from: Ns, to: Ns) -> Measures {
        let samples = self.within(from, to);
        let mut m = Measures::default();
        let Some(start) = samples.clone().next() else { return m };
        let (mut lo, mut hi, mut area, mut square, mut count) = (start.volts, start.volts, 0., 0., 0usize);
        let mut p = start;
        for s in samples.clone() {
            let (a, b, dt) = (p.volts, s.volts, (s.at - p.at) as f64);
            (lo, hi) = (lo.min(b), hi.max(b));
            area += (a + b) / 2. * dt;
            square += (a * a + a * b + b * b) / 3. * dt;
            count += 1;
            p = s;
        }
        let time = (p.at - start.at) as f64;
        (m.min, m.max) = (Some(lo), Some(hi));
        if count < 2 {
            return m;
        }
        m.peak_to_peak = Some(hi - lo);
        (m.mean, m.rms) = (Some(area / time), Some((square / time).sqrt()));
        let swing = hi - lo;
        if swing < FLAT {
            return m;
        }
        let mut gate = Schmitt::new((lo + hi) / 2., swing * 0.1);
        let edges: Vec<Edge> = samples.clone().filter_map(|s| gate.feed(s)).collect();
        if let [first, .., last] = edges[..] {
            // Fewer than four samples a period cannot be told from a faster signal.
            let seen = self.within(first.at, last.at).count();
            if seen >= (edges.len() - 1) * 2 {
                m.timing = Timing::of(edges.into_iter());
            }
        }
        let (low, high) = (lo + swing * 0.1, hi - swing * 0.1);
        m.rise = rise(samples.clone(), start.at, low, high);
        m.fall = rise(samples.map(|s| Sample { volts: -s.volts, ..s }), start.at, -high, -low);
        m
    }
}

/// Mean time from `low` up to `high` in seconds.
fn rise(samples: impl Iterator<Item = Sample>, base: Ns, low: f64, high: f64) -> Option<f64> {
    let (mut begun, mut between, mut last) = (None, false, None::<Sample>);
    let (mut sum, mut count) = (0., 0);
    for s in samples {
        if let Some(p) = last.replace(s) {
            let cross = |v: f64| (p.at - base) as f64 + (s.at - p.at) as f64 * (v - p.volts) / (s.volts - p.volts);
            if s.volts < low {
                begun = None;
            } else if p.volts < low {
                (begun, between) = (Some(cross(low)), false);
            }
            if s.volts < high {
                between = true;
            } else if let Some(b) = begun.take() {
                if !between {
                    return None;
                }
                sum += cross(high) - b;
                count += 1;
            }
        }
    }
    (count > 0).then(|| sum / count as f64 / 1e9)
}

/// Two moments the user marked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursors {
    pub a: Ns,
    pub b: Ns,
}

impl Cursors {
    /// From `a` to `b`; negative when `b` comes first.
    pub fn delta(&self) -> Ns {
        self.b.saturating_sub(self.a)
    }
    /// The frequency whose period is the distance, in hertz.
    pub fn rate(&self) -> Option<f64> {
        (self.a != self.b).then(|| 1e9 / self.delta().unsigned_abs() as f64)
    }
    /// Voltage change from `a` to `b`.
    pub fn volts(&self, on: &Analog) -> Option<f64> {
        Some(on.volts_at(self.b)? - on.volts_at(self.a)?)
    }
}
