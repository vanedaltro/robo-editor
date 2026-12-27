//! A recording from the real robot beside the simulation: how far they are apart, and the
//! motors that bring them together.

use crate::circuit::Circuit;
use crate::motor;
use crate::sim::{Event, Simulation};
use crate::telemetry;
use crate::trial::{Bench, Code};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// What the real program printed as `name:value`, over time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recording {
    pub curves: Vec<Curve>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    pub name: String,
    /// Seconds and values, in order. The first of a recording is at 0.
    pub points: Vec<(f64, f64)>,
}

/// More would not make a comparison better.
const LONGEST: f64 = 30.;
const MOST_POINTS: usize = 200_000;

impl Recording {
    pub const FILE: &'static str = "measured.csv";

    pub fn new(curves: impl IntoIterator<Item = Curve>) -> Self {
        let mut curves: Vec<Curve> = curves.into_iter().filter(|c| !c.points.is_empty()).collect();
        curves.iter_mut().for_each(|c| c.points.sort_by(|a, b| a.0.total_cmp(&b.0)));
        let start = curves.iter().map(|c| c.points[0].0).fold(f64::INFINITY, f64::min);
        curves.iter_mut().flat_map(|c| &mut c.points).for_each(|p| p.0 -= start);
        Self { curves }
    }

    pub fn of(t: &telemetry::Telemetry) -> Self {
        Self::new(t.channels.iter().map(|c| Curve { name: c.name.clone(), points: c.points.iter().copied().collect() }))
    }

    /// Reads what the plot exports, or a table with the time in the first column and a name
    /// above each other one.
    pub fn from_csv(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).filter(|l| !l.1.is_empty());
        let split = |l: &str| -> Vec<String> { l.split([',', ';', '\t']).map(|f| f.trim().trim_matches('"').to_string()).collect() };
        let Some((_, head)) = lines.next() else { return Err("The recording is empty.".into()) };
        let head = split(head);
        if head.len() < 2 || head[0].parse::<f64>().is_ok() {
            return Err("The first line has to name the columns, such as: time_s,rpm,power".into());
        }
        // Loggers often write milliseconds.
        let first = head[0].to_lowercase();
        let unit = if first.ends_with("us") { 1e-6 } else if first.ends_with("ms") || first.contains("milli") { 1e-3 } else { 1. };
        let long = head[1..] == ["channel", "value"];
        let mut curves: Vec<Curve> = if long { Vec::new() } else { head[1..].iter().map(|n| Curve { name: n.clone(), points: Vec::new() }).collect() };
        let mut count = 0;
        for (n, l) in lines {
            let f = split(l);
            let number = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite());
            let Some(t) = number(&f[0]) else { return Err(format!("Line {n} does not begin with a time.")) };
            let mut add = |c: &mut Curve, v: &str| -> Result<(), String> {
                if v.is_empty() {
                    return Ok(());
                }
                c.points.push((t * unit, number(v).ok_or_else(|| format!("In line {n}, {v} is not a number."))?));
                count += 1;
                Ok(())
            };
            if long {
                let (Some(name), Some(v)) = (f.get(1), f.get(2)) else { return Err(format!("Line {n} needs a time, a name and a value.")) };
                let i = curves.iter().position(|c| c.name == *name).unwrap_or_else(|| {
                    curves.push(Curve { name: name.clone(), points: Vec::new() });
                    curves.len() - 1
                });
                add(&mut curves[i], v)?;
            } else {
                for (c, v) in curves.iter_mut().zip(&f[1..]) {
                    add(c, v)?;
                }
            }
            if count > MOST_POINTS {
                return Err(format!("The recording has more than {MOST_POINTS} values. Keep a shorter piece of it."));
            }
        }
        if count == 0 {
            return Err("The recording has no values.".into());
        }
        Ok(Self::new(curves))
    }

    pub fn to_csv(&self) -> String {
        let mut out = String::from("time_s,channel,value\n");
        for c in &self.curves {
            c.points.iter().for_each(|(t, v)| out.push_str(&format!("{t:.4},{},{v}\n", c.name)));
        }
        out
    }

    /// The one of this project, if it has any.
    pub fn load(root: &Path) -> Option<Result<Self, String>> {
        let text = match crate::disk::read_to_string(root.join(Self::FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => return Some(Err(format!("measured.csv: {e}"))),
        };
        Some(Self::from_csv(&text).map_err(|e| format!("measured.csv: {e}")))
    }

    /// Writes it into the project. An older one is kept beside it, which this returns.
    pub fn save(&self, root: &Path) -> std::io::Result<bool> {
        let file = root.join(Self::FILE);
        let old = crate::disk::read_to_string(&file).ok();
        if let Some(old) = &old {
            crate::disk::write(root.join("measured.old.csv"), old)?;
        }
        crate::disk::write(&file, self.to_csv())?;
        Ok(old.is_some())
    }

    pub fn seconds(&self) -> f64 {
        self.curves.iter().filter_map(|c| c.points.last()).map(|p| p.0).fold(0., f64::max)
    }
}

/// The value of a curve at a moment, between its points.
fn at(points: &[(f64, f64)], t: f64) -> Option<f64> {
    let i = points.partition_point(|p| p.0 < t);
    let (a, b) = (points.get(i.checked_sub(1).unwrap_or(0))?, points.get(i)?);
    if i == 0 {
        return (b.0 - t < 1e-9).then_some(b.1);
    }
    Some(a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0).max(1e-9))
}

/// Without the ripple that never falls on the same moment twice.
fn smooth(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let (mut from, mut to, mut sum) = (0, 0, 0.);
    points.iter().map(|(t, _)| {
        while to < points.len() && points[to].0 <= t + 0.05 {
            sum += points[to].1;
            to += 1;
        }
        while points[from].0 < t - 0.05 {
            sum -= points[from].1;
            from += 1;
        }
        (*t, sum / (to - from) as f64)
    }).collect()
}

/// How far a simulation is from a recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    /// Of each curve that both have and that changes: its name and the usual difference, as a
    /// share of how far the real one goes up and down.
    pub curves: Vec<(String, f64)>,
    /// How much later a moment of the recording comes in the simulation.
    pub shift: f64,
}

impl Gap {
    pub fn total(&self) -> f64 {
        self.curves.iter().map(|c| c.1).sum::<f64>() / self.curves.len().max(1) as f64
    }
}

/// `None` if they have no changing curve in common.
pub fn compare(real: &Recording, simulated: &Recording) -> Option<Gap> {
    let spread = |p: &[(f64, f64)]| {
        let (lo, hi) = p.iter().fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v.1), a.1.max(v.1)));
        (hi - lo, lo.abs().max(hi.abs()))
    };
    let pairs: Vec<_> = real.curves.iter().filter_map(|r| {
        let s = simulated.curves.iter().find(|s| s.name == r.name)?;
        let ((range, size), (other, _)) = (spread(&r.points), spread(&s.points));
        // A target that stays the same tells nothing.
        let scale = range.max(size * 0.1);
        (scale > 1e-9 && range.max(other) > size * 0.01).then(|| (r.name.clone(), smooth(&r.points), smooth(&s.points), scale))
    }).collect();
    let gap = |shift: f64| -> Option<Gap> {
        let curves: Option<Vec<_>> = pairs.iter().map(|(name, r, s, scale)| {
            let (mut sum, mut n) = (0., 0);
            for (t, v) in r.iter().take_while(|p| p.0 <= LONGEST) {
                if let Some(w) = at(s, t + shift) {
                    (sum, n) = (sum + (v - w) * (v - w), n + 1);
                }
            }
            let all = r.partition_point(|p| p.0 <= LONGEST);
            (n * 5 >= all * 4 && n > 0).then(|| (name.clone(), (sum / n as f64).sqrt() / scale))
        }).collect();
        curves.filter(|c| !c.is_empty()).map(|curves| Gap { curves, shift })
    };
    // Whoever recorded may have begun a little before or after the program.
    let best = |shifts: &mut dyn Iterator<Item = f64>| shifts.filter_map(&gap).min_by(|a, b| a.total().total_cmp(&b.total()));
    let rough = best(&mut (-10..=40).map(|i| i as f64 * 0.05))?;
    best(&mut (-5..=5).map(|i| rough.shift + i as f64 * 0.01))
}

/// Runs the program for as long as the recording, and takes down what it prints.
pub fn simulate(bench: &Bench, circuit: &Circuit, seconds: f64, cancel: &dyn Fn() -> bool) -> Result<Option<Recording>, String> {
    let Code::Quick(program) = &bench.code else { return Err("Comparing needs the quick simulator, which cannot run this program.".into()) };
    let seen = Arc::new(Mutex::new((Vec::<Curve>::new(), None)));
    let sim = Simulation::watched(program.clone(), circuit.clone(), bench.board, {
        let seen = seen.clone();
        move |t, e| match e {
            Event::Line(l) => {
                let curves = &mut seen.lock().unwrap().0;
                for (name, v) in telemetry::parse(&l) {
                    let i = curves.iter().position(|c| c.name == name).unwrap_or_else(|| {
                        curves.push(Curve { name, points: Vec::new() });
                        curves.len() - 1
                    });
                    curves[i].points.push((t.as_secs_f64(), v));
                }
            }
            Event::Ended(why) => seen.lock().unwrap().1 = Some(format!("{why:?}")),
            _ => {}
        }
    });
    if let Some(s) = &bench.scene {
        sim.set_scene(Some(s.clone()));
    }
    // Room for a recording that began late.
    for i in 0..((seconds.min(LONGEST) + 2.2) * 100.) as usize {
        if i % 100 == 0 && cancel() {
            return Ok(None);
        }
        sim.tick();
    }
    drop(sim);
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    match seen.1 {
        Some(why) => Err(format!("The simulated program ended early: {why}")),
        None => Ok(Some(Recording::new(seen.0))),
    }
}

/// Speed, stall current, idle current and spin-up time.
pub type Values = [f64; 4];
const ROUND: usize = 16;
const TRIES: usize = 192;
/// A difference that nobody would see.
const ALIKE: f64 = 0.003;
/// Of a change by a factor of e, for each setting.
const COSTS: [f64; 4] = [0.01, 0.05, 0.05, 0.01];
/// Which goes back first at the end.
const ORDER: [usize; 4] = [1, 2, 3, 0];

/// The search for motors that behave as the recording says. All brushed motors of the
/// circuit are taken to be alike.
pub struct Match {
    pub bench: Bench,
    pub real: Recording,
    pub tried: Vec<(Values, Option<Gap>)>,
    motors: Vec<u32>,
    tries: usize,
    reach: f64,
    random: u64,
    asked: bool,
    /// The setting that the search ended with, and which of its values was put back last to
    /// see whether it matters.
    end: Option<(usize, usize)>,
    silent: Vec<usize>,
}

/// What a search found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub before: Gap,
    pub after: Gap,
    pub motors: Vec<u32>,
    pub values: Values,
    /// The settings that changed: name, unit, and the value before and after.
    pub changes: Vec<(&'static str, &'static str, f64, f64)>,
    /// Settings that make no difference to this recording.
    pub silent: Vec<&'static str>,
}

fn digits(v: f64) -> f64 {
    let k = 10f64.powf(2. - v.abs().max(1e-9).log10().floor());
    (v * k).round() / k
}

impl Match {
    pub fn new(bench: Bench, real: Recording) -> Result<Self, String> {
        let motors: Vec<_> = bench.circuit.parts.iter().filter(|p| motor::is_dc(p.kind)).collect();
        let Some(first) = motors.first() else { return Err("The circuit has no DC motor that could be matched.".into()) };
        if !bench.quick() {
            return Err("Matching needs hundreds of runs, and this program runs only in real time.".into());
        }
        let dials = first.dials();
        let now = std::array::from_fn(|i| dials[i].1);
        let motors = motors.iter().map(|p| p.id).collect();
        Ok(Self { bench, real, tried: vec![(now, None)], motors, tries: TRIES, reach: 0.12, random: 0x9e37_79b9_7f4a_7c15, asked: false, end: None, silent: Vec::new() })
    }

    pub fn total(&self) -> usize {
        self.tries + 4
    }

    fn dice(&mut self) -> f64 {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Each value as a share of its range, by factors and not by steps.
    fn share(i: usize, v: f64) -> f64 {
        let d = &motor::DIALS[i];
        (v / d.min).ln() / (d.max / d.min).ln()
    }
    fn value(i: usize, share: f64) -> f64 {
        let d = &motor::DIALS[i];
        digits(d.min * (d.max / d.min).powf(share.clamp(0., 1.))).clamp(d.min, d.max)
    }

    fn score(&self, i: usize) -> f64 {
        self.tried[i].1.as_ref().map_or(f64::INFINITY, Gap::total)
    }

    /// Several motors can give nearly the same curves. The one closest to what is in the
    /// circuit is then the likeliest, so each change costs a little. The currents cost
    /// more: with little load on the motor, they look the same as another speed.
    fn cost(&self, i: usize) -> f64 {
        let far: f64 = self.tried[i].0.iter().zip(&self.tried[0].0).zip(COSTS).map(|((v, now), c)| c * (v / now).ln().abs()).sum();
        self.score(i) + far
    }

    fn top(&self) -> usize {
        (0..self.tried.len()).min_by(|a, b| self.cost(*a).total_cmp(&self.cost(*b))).unwrap_or(0)
    }

    pub fn circuit(&self, values: &Values) -> Circuit {
        let mut c = self.bench.circuit.clone();
        apply(&mut c, &self.motors, values);
        c
    }

    /// A difference that is not worth a change.
    fn little(&self) -> f64 {
        ((self.score(0) - self.score(self.top())) * 0.02).max(0.002)
    }

    /// The settings to try now, in any order. None are left at the end.
    pub fn next(&mut self) -> std::ops::Range<usize> {
        let old = self.tried.len();
        if !self.asked {
            self.asked = true;
            return 0..1;
        }
        // Nothing to compare, or nothing to gain.
        if self.score(0).is_infinite() || self.score(0) < ALIKE {
            return old..old;
        }
        let now = self.tried[0].0;
        if old >= self.tries {
            // One after the other goes back to what it was, and stays there if that does not matter.
            let (best, dial) = match self.end {
                None => (self.top(), 0),
                Some((best, dial)) if self.score(old - 1) <= self.score(best) + self.little() => {
                    self.silent.push(ORDER[dial]);
                    (old - 1, dial + 1)
                }
                Some((best, dial)) => (best, dial + 1),
            };
            self.end = Some((best, dial));
            if dial >= 4 {
                return old..old;
            }
            let mut back = self.tried[best].0;
            back[ORDER[dial]] = now[ORDER[dial]];
            self.tried.push((back, None));
            return old..old + 1;
        }
        let best = self.top();
        let wide = old < self.tries / 4;
        if !wide {
            self.reach = if best + ROUND >= old { (self.reach * 1.2).min(0.2) } else { (self.reach * 0.7).max(0.004) };
        }
        let centre: [f64; 4] = std::array::from_fn(|i| Self::share(i, self.tried[best].0[i]));
        let start: [f64; 4] = std::array::from_fn(|i| Self::share(i, now[i]));
        for _ in 0..ROUND.min(self.tries - old) {
            let only = (self.dice() * 8.) as usize;
            let back = (self.dice() * 16.) as usize;
            // At first speed and spin-up alone, then any of the values together.
            let some = if old < self.tries / 2 { 0b1001 } else { 0b1111 };
            let new = std::array::from_fn(|i| {
                // Most motors are within a factor of a few of the one in the circuit.
                let s = if some >> i & 1 == 0 || back == i { start[i] }
                    else if wide { start[i] + (self.dice() + self.dice() - 1.) * 0.45 }
                    else if only >= 4 || only == i { centre[i] + (self.dice() + self.dice() - 1.) * 2. * self.reach }
                    else { centre[i] };
                Self::value(i, s)
            });
            self.tried.push((new, None));
        }
        old..self.tried.len()
    }

    /// Runs one of the settings.
    pub fn run(&self, i: usize, cancel: &dyn Fn() -> bool) -> Result<Option<Gap>, String> {
        let ran = simulate(&self.bench, &self.circuit(&self.tried[i].0), self.real.seconds(), cancel)?;
        let gap = ran.and_then(|r| compare(&self.real, &r));
        if gap.is_none() && i == 0 && !cancel() {
            return Err("The recording and the simulated program have no changing curve in common. Both have to print the same names, such as rpm:120.".into());
        }
        Ok(gap)
    }

    pub fn take(&mut self, i: usize, gap: Option<Gap>) {
        self.tried[i].1 = gap;
    }

    /// The best motors, with every value left alone that makes no difference.
    pub fn found(&self) -> Option<Found> {
        let before = self.tried[0].1.clone()?;
        let best = self.end.map_or_else(|| self.top(), |e| e.0);
        let now = self.tried[0].0;
        // Hardly better is no reason to change anything.
        let best = if self.score(0) - self.score(best) < ALIKE { 0 } else { best };
        let values = self.tried[best].0;
        let changes = (0..4).filter(|i| values[*i] != now[*i]).map(|i| (motor::DIALS[i].label, motor::DIALS[i].unit, now[i], values[i])).collect();
        let after = self.tried[best].1.clone()?;
        let silent = self.silent.iter().map(|i| motor::DIALS[*i].label).collect();
        Some(Found { before, after, motors: self.motors.clone(), values, changes, silent })
    }
}

/// Gives these motors new settings.
pub fn apply(c: &mut Circuit, motors: &[u32], values: &Values) {
    for id in motors {
        if let Some(p) = c.part_mut(*id) {
            values.iter().enumerate().for_each(|(i, v)| p.set_dial(i, *v));
        }
    }
}

/// Runs a whole search on several threads. Stops early when `cancel` says so.
#[cfg(not(target_family = "wasm"))]
pub fn drive(m: &mut Match, threads: usize, cancel: &(dyn Fn() -> bool + Sync), told: &(dyn Fn(usize) + Sync)) -> Result<(), String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let done = AtomicUsize::new(0);
    loop {
        let orders = m.next();
        if orders.is_empty() || cancel() {
            return Ok(());
        }
        let next = AtomicUsize::new(orders.start);
        let shared = &*m;
        let found = std::thread::scope(|s| {
            let hands: Vec<_> = (0..threads.clamp(1, orders.len())).map(|_| s.spawn(|| {
                let mut mine = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= orders.end || cancel() {
                        return Ok(mine);
                    }
                    mine.push((i, shared.run(i, &|| cancel())?));
                    told(done.fetch_add(1, Ordering::SeqCst) + 1);
                }
            })).collect();
            hands.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("A run of the simulator failed.".into()))).collect::<Result<Vec<_>, String>>()
        })?;
        found.into_iter().flatten().for_each(|(i, g)| m.take(i, g));
    }
}

fn percent(x: f64) -> String {
    format!("{:.*} %", if x < 0.0995 { 1 } else { 0 }, x * 100.)
}

/// How far apart they are, a line for each curve.
pub fn told(gap: &Gap) -> Vec<String> {
    gap.curves.iter().map(|(name, g)| format!("{name}: {} apart", percent(*g))).collect()
}

impl Found {
    pub fn told(&self) -> Vec<String> {
        let mut out = vec![if self.changes.is_empty() {
            format!("The motors match as well as they can: {} apart.", percent(self.before.total()))
        } else {
            format!("With other motors the simulation is {} from the recording instead of {}.", percent(self.after.total()), percent(self.before.total()))
        }];
        out.extend(self.changes.iter().map(|(name, unit, from, to)| format!("{name}: {} {unit} instead of {} {unit}", digits(*to), digits(*from))));
        if !self.silent.is_empty() && !self.changes.is_empty() {
            out.push(format!("The recording gives no reason to change: {}.", self.silent.iter().map(|s| s[..1].to_lowercase() + &s[1..]).collect::<Vec<_>>().join(", ")));
        }
        if self.after.total() > 0.1 {
            out.push("They are still far apart. Something other than the motors differs, such as the battery, the load or the wiring.".into());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::{Project, Template, create};

    fn bench(change: impl FnOnce(&Project)) -> (tempfile::TempDir, Bench) {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "motor", Template::MotorPid, by_id("esp32-devkit-v1").unwrap()).unwrap();
        change(&p);
        let c = Circuit::load(&p.root, p.board).unwrap();
        (dir, Bench::quickly(&p, c, None).unwrap())
    }

    fn real(b: &Bench, v: Values, seconds: f64) -> Recording {
        let ids: Vec<u32> = b.circuit.parts.iter().filter(|p| motor::is_dc(p.kind)).map(|p| p.id).collect();
        let mut c = b.circuit.clone();
        apply(&mut c, &ids, &v);
        simulate(b, &c, seconds, &|| false).unwrap().unwrap()
    }

    #[test]
    fn both_tables_are_read() {
        let long = "time_s,channel,value\n5.0,rpm,1\n5.5,rpm,2\n5.0,power,9\n";
        let r = Recording::from_csv(long).unwrap();
        assert_eq!(r.curves[0], Curve { name: "rpm".into(), points: vec![(0., 1.), (0.5, 2.)] });
        assert_eq!(Recording::from_csv(&r.to_csv()).unwrap(), r);
        let wide = Recording::from_csv("time_ms;rpm;power\n1000;1;9\n1500;2;\n").unwrap();
        assert_eq!(wide.curves[0], r.curves[0]);
        for (t, why) in [("", "empty"), ("1,2\n", "name the columns"), ("t,rpm\nx,2\n", "Line 2"), ("t,rpm\n1,fast\n", "not a number"), ("t,rpm\n", "no values")] {
            assert!(Recording::from_csv(t).unwrap_err().contains(why), "{t}");
        }
    }

    #[test]
    fn a_later_start_is_found_and_a_flat_curve_ignored() {
        let curve = |from: f64, k: f64| Recording::new([
            Curve { name: "v".into(), points: (0..300).map(|i| i as f64 * 0.01).map(|t| (t, k * (1. - (-(t + from) / 0.3).exp()))).collect() },
            Curve { name: "target".into(), points: (0..300).map(|i| (i as f64 * 0.01, 5.)).collect() },
        ]);
        let g = compare(&curve(0.4, 100.), &curve(0., 100.)).unwrap();
        assert!((g.shift - 0.4).abs() < 0.03 && g.total() < 0.02 && g.curves.len() == 1, "{g:?}");
        assert!(compare(&curve(0., 130.), &curve(0., 100.)).unwrap().total() > 0.1);
        assert!(compare(&curve(0., 1.), &Recording::default()).is_none());
    }

    #[test]
    fn another_motor_is_recognised_from_what_it_did() {
        let (_dir, b) = bench(|_| {});
        let r = real(&b, [140., 1.5, 500. / 7., 0.25], 2.);
        let mut m = Match::new(b, r).unwrap();
        m.tries = 96;
        drive(&mut m, 4, &|| false, &|_| {}).unwrap();
        let f = m.found().unwrap();
        println!("{f:#?}\n{}", f.told().join("\n"));
        assert!(f.after.total() < f.before.total() * 0.25);
        assert!((f.values[0] / 140. - 1.).abs() < 0.12 && (f.values[3] / 0.25 - 1.).abs() < 0.3, "{:?}", f.values);
    }

    #[test]
    fn the_right_motor_is_left_alone_and_strangers_are_refused() {
        let (_dir, b) = bench(|_| {});
        let r = simulate(&b, &b.circuit, 1.5, &|| false).unwrap().unwrap();
        let mut m = Match::new(b.clone(), r).unwrap();
        drive(&mut m, 4, &|| false, &|_| {}).unwrap();
        assert!(m.found().unwrap().changes.is_empty(), "{:?}", m.found());
        let other = Recording::from_csv("t,height\n0,1\n1,2\n").unwrap();
        let mut m = Match::new(b, other).unwrap();
        assert!(drive(&mut m, 2, &|| false, &|_| {}).unwrap_err().contains("in common"));
    }
}
