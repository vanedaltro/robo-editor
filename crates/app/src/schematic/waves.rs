//! What the waveform panel shows: curves over a shared axis, in plots under each other, with
//! zoom, cursors and measurements. Drawing is in `view/schematic/waves.rs`.

use solder_core::spice::measure::{self, Measure};
use solder_core::spice::{Data, Plot, PlotKind, Results, Vector, expression, value};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// Something to draw, as an expression over the vectors of a result. It stays when the circuit
/// is simulated again, and shows in every kind of plot that has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    pub id: u32,
    pub text: String,
    /// See `theme::probe`.
    pub color: usize,
    /// In a plot of its own, and not with the others of its unit.
    pub alone: bool,
    pub visible: bool,
}

/// One line. A trace has several if a parameter was stepped.
#[derive(Clone, Debug)]
pub struct Curve {
    pub trace: usize,
    /// Which step, counted from zero, and its name: `R1 = 2k`.
    pub step: usize,
    pub label: String,
    pub x: Arc<Vec<f64>>,
    pub y: Arc<Vec<f64>>,
    pub unit: String,
    /// The phase of a frequency response, for the lower plot.
    pub phase: bool,
}

/// One of the plots under each other.
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub unit: String,
    /// Indices of [`Waves::curves`].
    pub curves: Vec<usize>,
    /// Remembers a height that the user chose.
    pub key: String,
    /// The values are spread by factors.
    pub log: bool,
}

/// How many colours `theme::probe` has.
const COLORS: usize = 8;
/// Steps of a family fade from strong to weak. More than this many get no line in the legend.
pub const NAMED_STEPS: usize = 12;

#[derive(Default)]
pub struct Waves {
    pub results: Option<Arc<Results>>,
    pub kind: Option<PlotKind>,
    pub traces: Vec<Trace>,
    pub curves: Vec<Curve>,
    /// Why a trace has no curve here, by its id.
    pub trouble: HashMap<u32, String>,
    /// Curves over time as their frequencies.
    pub spectrum: bool,
    /// What is in sight of the axis. None is all of it.
    range: Option<(f64, f64)>,
    heights: HashMap<String, (f64, f64)>,
    /// The two cursors, as places on the axis.
    pub cursors: [Option<f64>; 2],
    /// Changes with the curves, for those who keep something about them.
    pub version: u64,
    next: u32,
    thin: std::cell::RefCell<HashMap<(usize, u64), Thinned>>,
}

type Thinned = Arc<Vec<(f64, f64)>>;

/// The kinds with curves, in the order of the tabs.
const KINDS: [PlotKind; 4] = [PlotKind::Tran, PlotKind::Ac, PlotKind::Dc, PlotKind::Noise];

impl Waves {
    /// The kinds of the results that have curves.
    pub fn kinds(&self) -> Vec<PlotKind> {
        let has = |k: &PlotKind| self.results.as_ref().is_some_and(|r| r.plots.iter().any(|p| p.kind == *k && p.axis.is_some()));
        KINDS.into_iter().filter(has).collect()
    }
    /// The plots of the open kind: one, or one for each step.
    fn plots(&self) -> Vec<&Plot> {
        let (Some(r), Some(k)) = (&self.results, self.kind) else { return Vec::new() };
        r.plots.iter().filter(|p| p.kind == k && p.axis.is_some()).collect()
    }
    pub fn axis(&self) -> (&str, &str) {
        if self.is_spectrum() {
            return ("frequency", "Hz");
        }
        self.plots().first().and_then(|p| p.axis.as_ref()).map_or(("", ""), |a| (a.name.as_str(), a.unit.as_str()))
    }
    fn is_spectrum(&self) -> bool {
        self.spectrum && self.kind == Some(PlotKind::Tran)
    }
    /// Whether the axis is spread by factors, as frequencies are.
    pub fn log_axis(&self) -> bool {
        matches!(self.kind, Some(PlotKind::Ac | PlotKind::Noise)) && self.whole().0 > 0. || self.is_spectrum()
    }

    /// Takes a new result. Traces, zoom and cursors stay if they still make sense.
    pub fn show(&mut self, results: Arc<Results>) {
        let before = self.whole();
        let had = self.kinds();
        self.results = Some(results);
        let kinds = self.kinds();
        // Who adds an analysis wants to see what it says.
        let new = kinds.iter().find(|k| !had.is_empty() && !had.contains(k)).copied();
        if new.is_some() || self.kind.is_none_or(|k| !kinds.contains(&k)) {
            self.kind = new.or(kinds.first().copied());
            self.range = None;
            self.cursors = [None; 2];
        }
        self.compute();
        if self.whole() != before {
            self.range = None;
        }
        let (from, to) = self.whole();
        for c in &mut self.cursors {
            *c = c.filter(|c| (from..=to).contains(c));
        }
    }
    pub fn open(&mut self, kind: PlotKind) {
        if self.kind != Some(kind) {
            self.kind = Some(kind);
            self.start_over();
        }
    }
    pub fn set_spectrum(&mut self, on: bool) {
        self.spectrum = on;
        self.start_over();
    }
    fn start_over(&mut self) {
        self.range = None;
        self.heights.clear();
        self.cursors = [None; 2];
        self.compute();
    }

    // ---- Traces ----

    /// Adds a curve, or takes it away if it is there. The error says why it cannot be.
    pub fn toggle(&mut self, text: &str) -> Result<bool, String> {
        let same = |t: &Trace| plain(&t.text) == plain(text);
        if let Some(i) = self.traces.iter().position(same) {
            self.traces.remove(i);
            self.compute();
            return Ok(false);
        }
        self.add(text).map(|()| true)
    }
    pub fn add(&mut self, text: &str) -> Result<(), String> {
        if let Some(p) = self.plots().first() {
            expression::evaluate(p, text)?;
        }
        self.push(text);
        self.compute();
        Ok(())
    }
    fn push(&mut self, text: &str) {
        let used: Vec<usize> = self.traces.iter().map(|t| t.color).collect();
        let color = (0..COLORS).min_by_key(|c| (used.iter().filter(|u| *u == c).count(), *c)).unwrap_or(0);
        self.next += 1;
        self.traces.push(Trace { id: self.next, text: text.trim().into(), color, alone: false, visible: true });
    }
    pub fn change(&mut self, id: u32, change: impl FnOnce(&mut Trace)) {
        if let Some(t) = self.traces.iter_mut().find(|t| t.id == id) {
            change(t);
            self.compute();
        }
    }
    pub fn remove(&mut self, id: u32) {
        self.traces.retain(|t| t.id != id);
        self.compute();
    }
    /// Curves for somebody who has not chosen any: `wanted`, as far as they are there, or else the first voltages.
    pub fn suggest(&mut self, wanted: &[String]) {
        if !self.curves.is_empty() || self.results.is_none() {
            return;
        }
        let Some(p) = self.plots().first().copied() else { return };
        let mut names: Vec<String> = wanted.iter().filter(|w| p.vector(w).is_some()).take(3).cloned().collect();
        if self.kind == Some(PlotKind::Noise) || names.is_empty() {
            names = p.vectors.iter().filter(|v| !v.name.starts_with('@') && v.unit != "A").take(2).map(|v| v.name.clone()).collect();
        }
        for n in names.iter().filter(|n| !self.traces.iter().any(|t| plain(&t.text) == plain(n))).cloned().collect::<Vec<_>>() {
            self.push(&n);
        }
        self.compute();
    }

    /// Evaluates all traces. Everything else only reads the curves.
    fn compute(&mut self) {
        let mut curves = Vec::new();
        let mut trouble = HashMap::new();
        let bode = self.kind == Some(PlotKind::Ac);
        let spectrum = self.is_spectrum();
        for (trace, t) in self.traces.iter().enumerate() {
            for (step, p) in self.plots().into_iter().enumerate() {
                let v = match expression::evaluate(p, &t.text) {
                    Ok(v) => v,
                    Err(e) => {
                        trouble.insert(t.id, e);
                        break;
                    }
                };
                let label = p.step.iter().map(|(n, v)| format!("{n} = {}", value::format_with(*v, 4))).collect::<Vec<_>>().join(", ");
                let x = p.axis.as_ref().map(|a| a.data.magnitudes()).unwrap_or_default();
                let mut push = |x: Vec<f64>, y: Vec<f64>, unit: &str, phase: bool| {
                    let (x, y) = rising(x, y);
                    curves.push(Curve { trace, step, label: label.clone(), x: Arc::new(x), y: Arc::new(y), unit: unit.into(), phase });
                };
                match &v.data {
                    Data::Complex(points) if bode => {
                        push(x.clone(), points.iter().map(|c| 20. * c[0].hypot(c[1]).log10()).collect(), "dB", false);
                        push(x, measure::phase(points), "°", true);
                    }
                    data if spectrum => {
                        let (x, y) = rising(x, data.magnitudes());
                        if let Some((f, s)) = measure::spectrum(&x, &y, true) {
                            // The part that does not change has no place on an axis of factors.
                            let db = s[1..].iter().map(|s| 20. * s.max(1e-15).log10()).collect();
                            push(f[1..].to_vec(), db, &format!("dB{}", v.unit), false);
                        }
                    }
                    data => push(x, data.magnitudes(), &v.unit, false),
                }
            }
        }
        (self.curves, self.trouble) = (curves, trouble);
        self.version += 1;
        self.thin.borrow_mut().clear();
    }

    /// The plots under each other.
    pub fn panes(&self) -> Vec<Pane> {
        let mut out: Vec<Pane> = Vec::new();
        let noise = self.kind == Some(PlotKind::Noise);
        for (i, c) in self.curves.iter().enumerate() {
            let t = &self.traces[c.trace];
            if !t.visible {
                continue;
            }
            let own = if t.alone { t.id.to_string() } else { String::new() };
            let key = format!("{} {own}", c.unit);
            match out.iter_mut().find(|p| p.key == key) {
                Some(p) => p.curves.push(i),
                None => out.push(Pane { unit: c.unit.clone(), curves: vec![i], key, log: noise && !c.unit.starts_with("dB") }),
            }
        }
        // Sizes above their phases.
        out.sort_by_key(|p| p.unit == "°");
        out
    }

    // ---- Axis ----

    /// From the first to the last point of all curves.
    pub fn whole(&self) -> (f64, f64) {
        let ends = self.curves.iter().filter_map(|c| Some((*c.x.first()?, *c.x.last()?)));
        ends.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or((0., 1.))
    }
    pub fn range(&self) -> (f64, f64) {
        self.range.unwrap_or_else(|| self.whole())
    }
    pub fn zoomed(&self) -> bool {
        self.range.is_some() || !self.heights.is_empty()
    }
    pub fn show_all(&mut self) {
        self.range = None;
        self.heights.clear();
    }
    /// Where a value of the axis is, 0 at the left edge and 1 at the right one.
    pub fn place(&self, x: f64) -> f64 {
        let (a, b) = self.range();
        place(x, a, b, self.log_axis())
    }
    pub fn unplace(&self, part: f64) -> f64 {
        let (a, b) = self.range();
        unplace(part, a, b, self.log_axis())
    }
    /// Shows more or less around a place, 0 to 1.
    pub fn zoom(&mut self, at: f64, factor: f64) {
        let (from, to) = (at - at * factor, at + (1. - at) * factor);
        self.set_range(self.unplace(from), self.unplace(to));
    }
    /// Moves by a part of what is in sight, from where it was when a drag started.
    pub fn slide(&mut self, start: (f64, f64), by: f64) {
        let log = self.log_axis();
        let (a, b) = (unplace(by, start.0, start.1, log), unplace(1. + by, start.0, start.1, log));
        let (low, high) = self.whole();
        // It stops at the ends and does not shrink there.
        if a >= low && b <= high {
            self.range = Some((a, b));
        } else if a < low {
            let shift = place(low, start.0, start.1, log);
            self.range = Some((low, unplace(1. + shift, start.0, start.1, log).min(high)));
        } else {
            let shift = place(high, start.0, start.1, log) - 1.;
            self.range = Some((unplace(shift, start.0, start.1, log).max(low), high));
        }
    }
    pub fn set_range(&mut self, from: f64, to: f64) {
        let (low, high) = self.whole();
        let (from, to) = (from.max(low), to.min(high));
        // Beyond this, numbers have no digits left to tell places apart.
        if to - from < (high - low) * 1e-9 {
            return;
        }
        self.range = (from > low || to < high).then_some((from, to));
    }

    /// The lowest and highest value to show in a plot.
    pub fn height(&self, pane: &Pane, columns: usize) -> (f64, f64) {
        if let Some(h) = self.heights.get(&pane.key) {
            return *h;
        }
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for c in &pane.curves {
            for (_, y) in self.points(*c, columns).iter().filter(|p| p.1.is_finite() && (!pane.log || p.1 > 0.)) {
                (low, high) = (low.min(*y), high.max(*y));
            }
        }
        if low > high {
            return if pane.log { (0.1, 1.) } else { (-1., 1.) };
        }
        if pane.log {
            return (low / 1.3, high * 1.3);
        }
        // What the calculation got wrong shows far below every signal.
        if self.is_spectrum() {
            low = low.max(high - 140.);
        }
        // Noise of the calculation is not a signal, and its numbers would not fit beside the plot.
        let least = (high.abs().max(low.abs()) * 2e-5).max(1e-15);
        let room = if high - low < least { least.max(high.abs() * 0.05) } else { (high - low) * 0.07 };
        (low - room, high + room)
    }
    /// Zooms the values of one plot around a place, 0 at the bottom and 1 at the top.
    pub fn zoom_height(&mut self, pane: &Pane, at: f64, factor: f64, columns: usize) {
        let (a, b) = self.height(pane, columns);
        let (from, to) = (unplace(at - at * factor, a, b, pane.log), unplace(at + (1. - at) * factor, a, b, pane.log));
        if to > from && (to - from).is_finite() {
            self.heights.insert(pane.key.clone(), (from, to));
        }
    }

    /// The points of a curve that a plot of so many pixels needs, with every peak.
    pub fn points(&self, curve: usize, columns: usize) -> Thinned {
        let (from, to) = self.range();
        // The zoom is part of the key, because several can follow each other quickly.
        let key = (curve, from.to_bits() ^ to.to_bits().rotate_left(21) ^ (columns as u64) << 7);
        if let Some(t) = self.thin.borrow().get(&key) {
            return t.clone();
        }
        let c = &self.curves[curve];
        let points = Arc::new(measure::thin(&c.x, &c.y, from, to, columns, self.log_axis()));
        let mut kept = self.thin.borrow_mut();
        if kept.len() > 4 * self.curves.len().max(8) {
            kept.clear();
        }
        kept.insert(key, points.clone());
        points
    }

    // ---- Cursors and numbers ----

    pub fn value(&self, curve: usize, at: f64) -> Option<f64> {
        let c = &self.curves[curve];
        measure::value_at(&c.x, &c.y, at)
    }
    pub fn put_cursor(&mut self, at: f64, second: bool) {
        self.cursors[usize::from(second)] = Some(at);
    }
    /// The cursor within `reach` (as a part of the width) of a place.
    pub fn cursor_near(&self, part: f64, reach: f64) -> Option<usize> {
        let far = |i: usize| self.cursors[i].map(|c| (self.place(c) - part).abs()).filter(|d| *d <= reach);
        (0..2).filter_map(|i| Some((far(i)?, i))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|n| n.1)
    }

    /// Measurements of a curve over what is in sight, those that it has.
    #[cfg(test)]
    pub fn measure(&self, curve: usize) -> Vec<(Measure, String)> {
        self.measuring(curve)()
    }
    /// The same as work that can be done elsewhere, because it looks at every point.
    pub fn measuring(&self, curve: usize) -> impl FnOnce() -> Vec<(Measure, String)> + Send + use<> {
        let c = self.curves[curve].clone();
        let (from, to) = self.range();
        let (axis, unit) = (self.axis().0.to_string(), self.axis().1.to_string());
        let kind = self.kind.unwrap_or(PlotKind::Tran);
        move || measure(&c, (from, to), kind, &axis, &unit)
    }

    /// All visible curves as comma-separated values, with a column for each step parameter. The
    /// text is made by calling the answer, elsewhere if there are many points.
    pub fn csv(&self) -> impl FnOnce() -> String + Send + use<> {
        let quote = |t: &str| if t.contains([',', '"']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t.to_string() };
        let plots = self.plots();
        let visible: Vec<Curve> = self.curves.iter().filter(|c| self.traces[c.trace].visible).cloned().collect();
        let mut head: Vec<String> = plots.first().map(|p| p.step.iter().map(|s| quote(&s.0)).collect()).unwrap_or_default();
        head.push(self.axis().0.into());
        head.extend(visible.iter().filter(|c| c.step == 0).map(|c| {
            let t = &self.traces[c.trace].text;
            quote(&match (c.unit.as_str(), c.phase) {
                (_, true) => format!("ph({t})"),
                ("dB", _) if !t.starts_with("db(") => format!("db({t})"),
                _ => t.clone(),
            })
        }));
        let starts: Vec<String> = plots.iter().map(|p| p.step.iter().map(|(_, v)| format!("{v:e},")).collect()).collect();
        move || {
            use std::fmt::Write as _;
            let mut out = head.join(",") + "\n";
            for (step, start) in starts.iter().enumerate() {
                let own: Vec<&Curve> = visible.iter().filter(|c| c.step == step).collect();
                let Some(first) = own.first() else { continue };
                for i in 0..first.x.len() {
                    let _ = write!(out, "{start}{:e}", first.x[i]);
                    for c in &own {
                        out.push(',');
                        if let Some(y) = c.y.get(i) {
                            let _ = write!(out, "{y:e}");
                        }
                    }
                    out.push('\n');
                }
            }
            out
        }
    }

    /// The curve of a plot that is nearest to a place in it, both from 0 to 1 and `y` upwards, if it
    /// is not farther than `reach`.
    pub fn nearest(&self, pane: &Pane, (x, y): (f64, f64), columns: usize, reach: f64) -> Option<usize> {
        let (low, high) = self.height(pane, columns);
        let at = self.unplace(x);
        let far = |c: usize| self.value(c, at).map(|v| (place(v, low, high, pane.log) - y).abs()).filter(|d| *d <= reach);
        pane.curves.iter().filter_map(|c| Some((far(*c)?, *c))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|n| n.1)
    }
}

/// Where the plots are under each other, from the top: start and height in pixels. `high` is without the axis.
pub fn stack(panes: &[Pane], high: f32) -> Vec<(f32, f32)> {
    const GAP: f32 = 8.;
    // A phase needs less detail than a size.
    let weight = |p: &Pane| if p.unit == "°" { 0.7 } else { 1. };
    let all: f32 = panes.iter().map(weight).sum();
    let free = (high - GAP * panes.len().saturating_sub(1) as f32).max(1.);
    let mut top = 0.;
    panes.iter().map(|p| {
        let h = free * weight(p) / all;
        let at = (top, h);
        top += h + GAP;
        at
    }).collect()
}

fn measure(c: &Curve, (from, to): (f64, f64), kind: PlotKind, axis: &str, unit: &str) -> Vec<(Measure, String)> {
    let r = within(&c.x, from, to);
    let part = |v: &[f64], name: &str, unit: &str| Vector { name: name.into(), unit: unit.into(), data: Data::Real(v[r.clone()].to_vec()) };
    let y = part(&c.y, "", &c.unit);
    let plot = Plot { kind: kind, title: String::new(), step: Vec::new(), axis: Some(part(&c.x, axis, unit)), vectors: Vec::new() };
    let wanted = Measure::ALL.iter().filter(|m| !matches!(m, Measure::PhaseMargin | Measure::GainMargin));
    wanted.filter_map(|m| m.of(&plot, &y).map(|(v, unit)| (*m, value::show(v, &unit)))).collect()
}

/// A sweep can go down, but a curve is easier to look at from left to right.
fn rising(mut x: Vec<f64>, mut y: Vec<f64>) -> (Vec<f64>, Vec<f64>) {
    let n = x.len().min(y.len());
    x.truncate(n);
    y.truncate(n);
    if n > 1 && x[n - 1] < x[0] {
        x.reverse();
        y.reverse();
    }
    (x, y)
}

fn within(x: &[f64], from: f64, to: f64) -> Range<usize> {
    let a = x.partition_point(|v| *v < from);
    a..x.partition_point(|v| *v <= to).max(a)
}

pub fn place(v: f64, a: f64, b: f64, log: bool) -> f64 {
    if log && a > 0. && b > a { (v.max(a * 1e-6) / a).ln() / (b / a).ln() } else if b > a { (v - a) / (b - a) } else { 0.5 }
}
pub fn unplace(part: f64, a: f64, b: f64, log: bool) -> f64 {
    if log && a > 0. && b > a { a * (b / a).powf(part) } else { a + (b - a) * part }
}

/// Lines of a grid: the value, and whether it gets a number.
pub fn ticks(a: f64, b: f64, count: usize, log: bool) -> Vec<(f64, bool)> {
    if log && a > 0. && b / a > 8. {
        let (first, last) = (a.log10().floor() as i32, b.log10().ceil() as i32);
        let each = ((last - first) as usize).div_ceil(count.max(1)).max(1) as i32;
        let mut out = Vec::new();
        for d in first..=last {
            for n in 1..10 {
                let v = n as f64 * 10f64.powi(d);
                if (a..=b).contains(&v) && (n == 1 || each == 1) {
                    out.push((v, n == 1 && d.rem_euclid(each) == 0));
                }
            }
        }
        return out;
    }
    solder_core::telemetry::ticks(a, b, count).into_iter().map(|v| (v, true)).collect()
}

/// Lines of a grid for the values of a unit. Decibels and degrees have steps that people know.
pub fn levels(a: f64, b: f64, count: usize, log: bool, unit: &str) -> Vec<(f64, bool)> {
    let steps: &[f64] = match unit {
        "°" => &[1., 5., 15., 30., 45., 90., 180., 360., 720.],
        _ if unit.starts_with("dB") => &[0.1, 0.5, 1., 3., 10., 20., 40., 60., 100., 200.],
        _ => &[],
    };
    let Some(step) = steps.iter().find(|s| (b - a) / *s <= count.max(1) as f64).filter(|s| (b - a) / *s >= 1.) else { return ticks(a, b, count, log) };
    ((a / step).ceil() as i64..=(b / step).floor() as i64).map(|n| (n as f64 * step, true)).collect()
}

/// The number at a line of the grid, with as many digits as the lines are apart.
pub fn tick_text(v: f64, step: f64, unit: &str) -> String {
    let v = if step > 0. && v.abs() < step * 1e-6 { 0. } else { v };
    if v == 0. && unit != "°" && !unit.starts_with("dB") {
        return value::show(0., unit);
    }
    let digits = if step > 0. { ((v.abs() / step).log10().floor() as i32 + 2).clamp(2, 9) as usize } else { 3 };
    let text = value::format_with(v, digits);
    let cut = text.find(|c: char| c.is_alphabetic() && c != 'e').unwrap_or(text.len());
    let ending = match &text[cut..] { "meg" => "M", "u" => "µ", "g" => "G", "t" => "T", e => e };
    match unit {
        // These do not go with letters for a thousand.
        "°" | "%" => format!("{}{unit}", round(v, step)),
        _ if unit.starts_with("dB") => format!("{} {unit}", round(v, step)),
        "" => format!("{}{ending}", &text[..cut]),
        _ => format!("{} {ending}{unit}", &text[..cut]),
    }
}

fn round(v: f64, step: f64) -> String {
    let digits = if step > 0. { (-step.log10().floor()).clamp(0., 6.) as usize } else { 1 };
    format!("{v:.digits$}")
}

fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase()
}

/// The nets and parts that an expression is about, for lighting them in the drawing.
pub fn about(text: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let small = text.to_lowercase();
    for (i, _) in small.char_indices() {
        let before = small[..i].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        if let Some(of) = small[i..].strip_prefix("bus(") {
            out.extend(of.split([',', ')']).next().map(|n| (true, n.trim().to_string())));
            continue;
        }
        let net = small[i..].starts_with("v(");
        if !net && !small[i..].starts_with("i(") {
            continue;
        }
        let Some(end) = small[i..].find(')') else { continue };
        out.extend(small[i + 2..i + end].split(',').map(|n| (net, n.trim().to_string())));
    }
    out
}

#[cfg(test)]
#[path = "waves_tests.rs"]
mod tests;
