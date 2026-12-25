//! What people read off a waveform: levels, times, bandwidth, spectrum. Also fewer points
//! for drawing. `x` never falls, and the points need not be evenly spread.

use super::{Plot, Vector};

/// The value at `at`, on the line between the two points around it.
pub fn value_at(x: &[f64], y: &[f64], at: f64) -> Option<f64> {
    let n = x.len().min(y.len());
    let i = x[..n].partition_point(|v| *v < at);
    if i == n {
        return None;
    }
    if x[i] == at || i == 0 {
        return (x[i] == at).then_some(y[i]);
    }
    Some(y[i - 1] + (y[i] - y[i - 1]) * (at - x[i - 1]) / (x[i] - x[i - 1]))
}

/// Lowest and highest value, each with its place on the axis.
pub fn extremes(x: &[f64], y: &[f64]) -> Option<((f64, f64), (f64, f64))> {
    let points = || x.iter().copied().zip(y.iter().copied()).filter(|p| p.1.is_finite());
    let low = points().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let high = points().max_by(|a, b| a.1.total_cmp(&b.1))?;
    Some((low, high))
}

fn over(x: &[f64], y: &[f64], piece: impl Fn(f64, f64) -> f64) -> Option<f64> {
    let n = x.len().min(y.len());
    let width = x.get(n.checked_sub(1)?)? - x[0];
    if width <= 0. {
        return Some(piece(y[0], y[0]));
    }
    Some((1..n).map(|i| (x[i] - x[i - 1]) * piece(y[i - 1], y[i])).sum::<f64>() / width)
}

/// The mean along the axis, so that closely spaced points do not count more.
pub fn mean(x: &[f64], y: &[f64]) -> Option<f64> {
    over(x, y, |a, b| (a + b) / 2.)
}

/// The effective value.
pub fn rms(x: &[f64], y: &[f64]) -> Option<f64> {
    over(x, y, |a, b| (a * a + a * b + b * b) / 3.).map(f64::sqrt)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Rising,
    Falling,
    Either,
}

/// Where the curve goes through `level`.
pub fn crossings(x: &[f64], y: &[f64], level: f64, edge: Edge) -> Vec<f64> {
    let n = x.len().min(y.len());
    (1..n)
        .filter_map(|i| {
            let (a, b) = (y[i - 1] - level, y[i] - level);
            let (up, down) = (a < 0. && b >= 0., a > 0. && b <= 0.);
            let wanted = up && edge != Edge::Falling || down && edge != Edge::Rising;
            wanted.then(|| x[i - 1] + (x[i] - x[i - 1]) * a / (a - b))
        })
        .collect()
}

/// The time of the first full edge between 10 % and 90 % of the whole height.
fn edge_time(x: &[f64], y: &[f64], edge: Edge) -> Option<f64> {
    let ((_, low), (_, high)) = extremes(x, y)?;
    if high - low <= 0. {
        return None;
    }
    let level = |part: f64| low + (high - low) * part;
    let (first, last) = if edge == Edge::Rising { (0.1, 0.9) } else { (0.9, 0.1) };
    let starts = crossings(x, y, level(first), edge);
    let end = crossings(x, y, level(last), edge).into_iter().find(|e| starts.first().is_some_and(|s| e > s))?;
    // The last start before the end: a ripple can go through the first level several times.
    starts.into_iter().rfind(|s| *s < end).map(|s| end - s)
}

pub fn rise_time(x: &[f64], y: &[f64]) -> Option<f64> {
    edge_time(x, y, Edge::Rising)
}
pub fn fall_time(x: &[f64], y: &[f64]) -> Option<f64> {
    edge_time(x, y, Edge::Falling)
}

/// The mean time between edges through the middle. Noise around the middle does not count, and
/// neither does the start, if the curve only settles after it.
pub fn period(x: &[f64], y: &[f64]) -> Option<f64> {
    let half = x.partition_point(|v| *v < (x.first().unwrap_or(&0.) + x.last().unwrap_or(&0.)) / 2.);
    steady_period(x, y).or_else(|| steady_period(x.get(half..)?, y.get(half..)?))
}

fn steady_period(x: &[f64], y: &[f64]) -> Option<f64> {
    let ((_, low), (_, high)) = extremes(x, y)?;
    if high - low <= 0. {
        return None;
    }
    let level = |part: f64| low + (high - low) * part;
    let mut lows = crossings(x, y, level(0.25), Edge::Falling).into_iter().peekable();
    let mut rises: Vec<f64> = Vec::new();
    for r in crossings(x, y, level(0.5), Edge::Rising) {
        // It must have been low since the last one.
        let mut was_low = rises.is_empty();
        while lows.peek().is_some_and(|l| *l < r) {
            was_low = true;
            lows.next();
        }
        if was_low {
            rises.push(r);
        }
    }
    let n = rises.len().checked_sub(1).filter(|n| *n > 0)?;
    Some((rises[n] - rises[0]) / n as f64)
}

pub fn frequency(x: &[f64], y: &[f64]) -> Option<f64> {
    period(x, y).filter(|p| *p > 0.).map(|p| 1. / p)
}

/// The part of the time above the middle, 0 to 1, over whole periods.
pub fn duty(x: &[f64], y: &[f64]) -> Option<f64> {
    let ((_, low), (_, high)) = extremes(x, y)?;
    let middle = (low + high) / 2.;
    let rises = crossings(x, y, middle, Edge::Rising);
    let falls = crossings(x, y, middle, Edge::Falling);
    let (first, last) = (*rises.first()?, *rises.last()?);
    if last <= first {
        return None;
    }
    let on: f64 = rises[..rises.len() - 1].iter().filter_map(|r| falls.iter().find(|f| *f > r).map(|f| f - r)).sum();
    Some(on / (last - first))
}

/// The angle of complex values in degrees, without jumps of a full turn.
pub fn phase(values: &[[f64; 2]]) -> Vec<f64> {
    let mut turns = 0.;
    let mut last: Option<f64> = None;
    values
        .iter()
        .map(|c| {
            let angle = c[1].atan2(c[0]).to_degrees();
            if let Some(l) = last {
                if angle - l > 180. {
                    turns -= 360.;
                } else if angle - l < -180. {
                    turns += 360.;
                }
            }
            last = Some(angle);
            angle + turns
        })
        .collect()
}

fn decibels(sizes: &[f64]) -> Vec<f64> {
    sizes.iter().map(|m| 20. * m.log10()).collect()
}

/// A crossing on a logarithmic axis, where a filter's curve is straight.
fn log_crossings(f: &[f64], y: &[f64], level: f64, edge: Edge) -> Vec<f64> {
    let x: Vec<f64> = f.iter().map(|f| f.max(1e-30).ln()).collect();
    crossings(&x, y, level, edge).into_iter().map(f64::exp).collect()
}

/// Where the size is 3 dB below its highest value: under and over that peak. None on a side
/// where it never falls that far.
pub fn bandwidth(f: &[f64], sizes: &[f64]) -> Option<(Option<f64>, Option<f64>)> {
    let db = decibels(sizes);
    let (_, (at, top)) = extremes(f, &db)?;
    let level = top - 20. * 2f64.sqrt().log10();
    let low = log_crossings(f, &db, level, Edge::Rising).into_iter().rfind(|c| *c < at);
    let high = log_crossings(f, &db, level, Edge::Falling).into_iter().find(|c| *c > at);
    Some((low, high))
}

/// How far a loop is from oscillating. `gain` is the gain once around the loop.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Margins {
    /// Where the gain is 1, and how far the phase is from -180° there.
    pub crossover: Option<f64>,
    pub phase: Option<f64>,
    /// How many decibels the gain is below 1 where the phase is -180°.
    pub gain: Option<f64>,
}

pub fn margins(f: &[f64], gain: &[[f64; 2]]) -> Margins {
    let db = decibels(&gain.iter().map(|c| c[0].hypot(c[1])).collect::<Vec<_>>());
    let angle = phase(gain);
    let x: Vec<f64> = f.iter().map(|f| f.max(1e-30).ln()).collect();
    let at = |y: &[f64], f: f64| value_at(&x, y, f.ln());
    let crossover = log_crossings(f, &db, 0., Edge::Falling).first().copied();
    let turned = log_crossings(f, &angle, -180., Edge::Falling).first().copied();
    Margins { crossover, phase: crossover.and_then(|c| at(&angle, c)).map(|p| 180. + p), gain: turned.and_then(|c| at(&db, c)).map(|g| -g) }
}

/// Frequencies and the size of each (as the peak of a sine). The points are first spread evenly.
/// `window` fades both ends out, for signals that do not repeat exactly.
pub fn spectrum(x: &[f64], y: &[f64], window: bool) -> Option<(Vec<f64>, Vec<f64>)> {
    let n = x.len().min(y.len());
    if n < 4 || x[n - 1] <= x[0] {
        return None;
    }
    let size = n.next_power_of_two().clamp(256, 1 << 18);
    let dx = (x[n - 1] - x[0]) / size as f64;
    let mut re = Vec::with_capacity(size);
    let mut i = 0;
    for k in 0..size {
        let at = x[0] + dx * k as f64;
        while i + 2 < n && x[i + 1] < at {
            i += 1;
        }
        let part = if x[i + 1] > x[i] { ((at - x[i]) / (x[i + 1] - x[i])).clamp(0., 1.) } else { 0. };
        re.push(y[i] + (y[i + 1] - y[i]) * part);
    }
    if window {
        for (k, v) in re.iter_mut().enumerate() {
            // Twice the usual, which keeps the height of a peak.
            *v *= 1. - (2. * std::f64::consts::PI * k as f64 / size as f64).cos();
        }
    }
    let mut im = vec![0.; size];
    fft(&mut re, &mut im);
    let f = (0..size / 2).map(|k| k as f64 / (dx * size as f64)).collect();
    let sizes = (0..size / 2).map(|k| re[k].hypot(im[k]) / size as f64 * if k == 0 { 1. } else { 2. }).collect();
    Some((f, sizes))
}

/// In place, for a length that is a power of two.
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        let angle = -std::f64::consts::PI / half as f64;
        for k in 0..half {
            let (s, c) = (angle * k as f64).sin_cos();
            for a in (k..n).step_by(2 * half) {
                let b = a + half;
                let (r, i) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - r, im[a] - i);
                (re[a], im[a]) = (re[a] + r, im[a] + i);
            }
        }
        half *= 2;
    }
}

/// What a waveform viewer offers for a curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Min,
    Max,
    PeakToPeak,
    Mean,
    Rms,
    Frequency,
    Period,
    Duty,
    RiseTime,
    FallTime,
    /// -3 dB below the peak, on its lower and its higher side.
    LowCorner,
    HighCorner,
    PhaseMargin,
    GainMargin,
}

impl Measure {
    pub const ALL: &[Measure] = &[
        Measure::Min, Measure::Max, Measure::PeakToPeak, Measure::Mean, Measure::Rms, Measure::Frequency, Measure::Period, Measure::Duty, Measure::RiseTime, Measure::FallTime,
        Measure::LowCorner, Measure::HighCorner, Measure::PhaseMargin, Measure::GainMargin,
    ];

    /// The name in menus and for `--measure`.
    pub fn name(self) -> &'static str {
        match self {
            Measure::Min => "min",
            Measure::Max => "max",
            Measure::PeakToPeak => "peak-to-peak",
            Measure::Mean => "mean",
            Measure::Rms => "rms",
            Measure::Frequency => "frequency",
            Measure::Period => "period",
            Measure::Duty => "duty",
            Measure::RiseTime => "rise",
            Measure::FallTime => "fall",
            Measure::LowCorner => "low-corner",
            Measure::HighCorner => "high-corner",
            Measure::PhaseMargin => "phase-margin",
            Measure::GainMargin => "gain-margin",
        }
    }

    /// Whether it needs a frequency response, and not a curve over time.
    pub fn of_frequency(self) -> bool {
        matches!(self, Measure::LowCorner | Measure::HighCorner | Measure::PhaseMargin | Measure::GainMargin)
    }

    /// The value and its unit. None if the curve does not have it, such as the frequency of
    /// a straight line. `v` is a vector of the plot or an expression over it.
    pub fn of(self, plot: &Plot, v: &Vector) -> Option<(f64, String)> {
        let axis = plot.axis.as_ref()?;
        let (x, y) = (axis.data.magnitudes(), v.data.magnitudes());
        let own = |value: Option<f64>| Some((value?, v.unit.clone()));
        let frequencies = axis.unit == "Hz";
        if self.of_frequency() && !frequencies || !self.of_frequency() && frequencies && !matches!(self, Measure::Min | Measure::Max | Measure::PeakToPeak) {
            return None;
        }
        let points = || (0..v.data.len()).filter_map(|i| v.data.complex(i)).collect::<Vec<_>>();
        // A curve in decibels is measured as the size it stands for.
        let sizes = || if v.unit == "dB" { y.iter().map(|d| 10f64.powf(d / 20.)).collect() } else { y.clone() };
        let x_unit = |value: Option<f64>| Some((value?, axis.unit.clone()));
        match self {
            Measure::Min => own(extremes(&x, &y).map(|e| e.0.1)),
            Measure::Max => own(extremes(&x, &y).map(|e| e.1.1)),
            Measure::PeakToPeak => own(extremes(&x, &y).map(|e| e.1.1 - e.0.1)),
            Measure::Mean => own(mean(&x, &y)),
            Measure::Rms => own(rms(&x, &y)),
            Measure::Frequency if axis.unit == "s" => Some((frequency(&x, &y)?, "Hz".into())),
            Measure::Period => x_unit(period(&x, &y)),
            Measure::Duty => Some((duty(&x, &y)? * 100., "%".into())),
            Measure::RiseTime => x_unit(rise_time(&x, &y)),
            Measure::FallTime => x_unit(fall_time(&x, &y)),
            Measure::LowCorner => x_unit(bandwidth(&x, &sizes())?.0),
            Measure::HighCorner => x_unit(bandwidth(&x, &sizes())?.1),
            Measure::PhaseMargin => Some((margins(&x, &points()).phase?, "°".into())),
            Measure::GainMargin => Some((margins(&x, &points()).gain?, "dB".into())),
            Measure::Frequency => None,
        }
    }
}

/// The curve between `from` and `to` with at most four points for each of `columns` pixels:
/// the first, lowest, highest and last. No peak gets lost, however narrow. One point on each side
/// stays, so that the line reaches the edge. `log` spreads the columns by factors.
pub fn thin(x: &[f64], y: &[f64], from: f64, to: f64, columns: usize, log: bool) -> Vec<(f64, f64)> {
    let n = x.len().min(y.len());
    let first = x[..n].partition_point(|v| *v < from).saturating_sub(1);
    let last = (x[..n].partition_point(|v| *v <= to) + 1).min(n);
    let range = first..last.max(first);
    if range.len() <= columns * 4 || columns == 0 || to <= from {
        return range.map(|i| (x[i], y[i])).collect();
    }
    let place = |v: f64| if log && from > 0. { (v.max(from) / from).ln() / (to / from).ln() } else { (v - from) / (to - from) };
    let column = |i: usize| (place(x[i]) * columns as f64).floor().clamp(-1., columns as f64) as i64;
    let mut out = Vec::with_capacity(columns * 4 + 8);
    let mut i = range.start;
    while i < range.end {
        let c = column(i);
        let (start, mut low, mut high) = (i, i, i);
        while i < range.end && column(i) == c {
            // Comparisons with NaN are false, so gaps stay out of the extremes.
            if y[i] < y[low] || y[low].is_nan() {
                low = i;
            }
            if y[i] > y[high] || y[high].is_nan() {
                high = i;
            }
            i += 1;
        }
        let mut keep = [start, low.min(high), low.max(high), i - 1].to_vec();
        keep.dedup();
        out.extend(keep.into_iter().map(|k| (x[k], y[k])));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn wave(n: usize, end: f64, f: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
        // Uneven on purpose, as from a simulator.
        let x: Vec<f64> = (0..=n).map(|i| end * (i as f64 / n as f64 + 0.3 / n as f64 * (i as f64).sin() * (i % n).min(1) as f64)).collect();
        let y = x.iter().map(|t| f(*t)).collect();
        (x, y)
    }
    fn near(a: Option<f64>, b: f64, part: f64) {
        let a = a.expect("a value");
        assert!((a - b).abs() <= b.abs() * part, "{a} instead of {b}");
    }

    #[test]
    fn a_sine() {
        let (x, y) = wave(5000, 0.01, |t| 1. + 2. * (2. * PI * 1000. * t).sin());
        near(mean(&x, &y), 1., 1e-3);
        near(rms(&x, &y), 3f64.sqrt(), 1e-3);
        near(frequency(&x, &y), 1000., 1e-3);
        near(duty(&x, &y), 0.5, 1e-2);
        let ((_, low), (_, high)) = extremes(&x, &y).unwrap();
        near(Some(low), -1., 1e-3);
        near(Some(high), 3., 1e-3);
        near(value_at(&x, &y, 0.00025), 3., 1e-3);
        assert_eq!(value_at(&x, &y, 1.), None);
        assert_eq!(value_at(&x, &y, -1.), None);
        let (f, s) = spectrum(&x, &y, false).unwrap();
        let peak = (1..s.len()).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
        near(Some(f[peak]), 1000., 1e-3);
        near(Some(s[peak]), 2., 1e-2);
        near(Some(s[0]), 1., 1e-2);
        let (_, s) = spectrum(&x, &y, true).unwrap();
        near(Some(s[peak]), 2., 1e-2);
    }

    #[test]
    fn edges() {
        let (x, y) = wave(2000, 10., |t| 1. - (-t).exp());
        near(rise_time(&x, &y), 9f64.ln(), 1e-2);
        assert_eq!(fall_time(&x, &y), None);
        assert_eq!(period(&x, &y), None);
        assert_eq!(rise_time(&[0., 1.], &[1., 1.]), None);
        // Ripple on a square wave does not add periods.
        let (x, y) = wave(9000, 9., |t| if t.fract() < 0.3 { 1. } else { 0. } + 0.05 * (200. * t).sin());
        near(period(&x, &y), 1., 1e-2);
    }

    #[test]
    fn filters_and_loops() {
        let f: Vec<f64> = (0..=140).map(|i| 10f64.powf(i as f64 / 20.)).collect();
        let pole = |f: f64, p: f64| { let r = f / p; let d = 1. + r * r; [1. / d, -r / d] };
        let mul = |a: [f64; 2], b: [f64; 2]| [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
        let low: Vec<f64> = f.iter().map(|f| { let c = pole(*f, 1e3); c[0].hypot(c[1]) }).collect();
        let (l, h) = bandwidth(&f, &low).unwrap();
        assert_eq!(l, None);
        near(h, 1e3, 2e-3);
        let gain: Vec<_> = f.iter().map(|f| mul([1000., 0.], mul(pole(*f, 10.), mul(pole(*f, 1e4), pole(*f, 1e5))))).collect();
        let m = margins(&f, &gain);
        // Computed by hand: gain 1 at 7862 Hz, -180° at 31.6 kHz.
        near(m.crossover, 7.862e3, 2e-2);
        near(m.phase, 180. - 89.93 - 38.17 - 4.49, 2e-2);
        near(m.gain, 20. * 11f64.log10(), 2e-2);
    }

    #[test]
    fn thinning_keeps_every_peak() {
        let (x, mut y) = wave(100_000, 1., |t| (50. * t).sin());
        y[33_333] = 9.;
        y[77_777] = -9.;
        let t = thin(&x, &y, 0., 1., 500, false);
        assert!(t.len() <= 2010, "{}", t.len());
        assert!(t.iter().any(|p| p.1 == 9.) && t.iter().any(|p| p.1 == -9.));
        assert!(t.windows(2).all(|w| w[0].0 <= w[1].0));
        assert_eq!((t[0].0, t[t.len() - 1].0), (x[0], x[100_000]));
        let part = thin(&x, &y, 0.5, 0.500_1, 500, false);
        assert!(part[0].0 < 0.5 && part.last().unwrap().0 > 0.500_1);
        assert!(thin(&[], &[], 0., 1., 10, false).is_empty());
        assert!(!thin(&x, &y, 1e-3, 1., 100, true).is_empty());
    }
}
