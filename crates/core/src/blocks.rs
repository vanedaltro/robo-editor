//! Blocks in Verilog, SystemVerilog, Verilog-A and Verilog-AMS on the breadboard.
//!
//! All blocks of a circuit run together in one circuit of Ohmic, so that signals between them
//! have their exact times. For each net with a leg of a block on it, the breadboard tells Ohmic
//! what it does there, as volts behind ohms. Ohmic answers with the voltage over time, and the
//! breadboard repeats what the blocks did as it does with a signal generator.

use crate::circuit::Part;
use crate::generator::thin;
use crate::own::{Own, Verilog};
use crate::spice::live::{EDGE, Live, Outside, Source, Stretch};
use crate::spice::pace::{Paced, between};
use crate::spice::veriloga::{Way, digital};
use crate::diagnostics::Severity;
use crate::spice::{Job, Problem};
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

/// Not on any node of the solver, but on ground.
const GROUND: usize = usize::MAX;
/// Ohms of a digital output, as of a pin of the board, and of an analog one.
const DIGITAL: f64 = 30.;
const ANALOG: f64 = 1.;
/// Ohms of a digital output in Ohmic, which the breadboard replaces by its own.
const INSIDE: f64 = 50.;
/// What an open leg has to ground.
pub const OPEN: f64 = 1e8;
/// Pieces in which one step of the breadboard follows the blocks.
const PIECES: usize = 150;
const COARSE: usize = 40;
/// Amps of one output that are too much for a real chip.
const TOO_MUCH: f64 = 0.04;

/// One block, with the solver's node for each of its legs.
#[derive(Clone, PartialEq)]
pub struct Placed {
    pub part: u32,
    pub own: Own,
    settings: Vec<(String, f64)>,
    nodes: Vec<usize>,
}

impl Placed {
    pub fn new(p: &Part, own: Own, nodes: Vec<usize>) -> Option<Self> {
        Some(Self { part: p.id, own, settings: own.verilog.as_ref()?.settings(p), nodes })
    }
    fn verilog(&self) -> &'static Verilog {
        self.own.design().verilog.as_ref().expect("only blocks are placed")
    }
    /// The nodes of its supply.
    fn supply(&self) -> Option<(usize, usize)> {
        self.own.power.as_ref().map(|p| (self.nodes[p.plus], self.nodes[p.minus]))
    }
}

/// A net that blocks and the breadboard share.
struct Net {
    node: usize,
    /// All legs of blocks on it are high or low, and nothing between.
    digital: bool,
    /// A block drives it all the time.
    driven: bool,
    /// The block that gives it its voltage, or takes it.
    owner: usize,
}

#[derive(Default)]
enum Run {
    /// Until the first solution of the breadboard says which blocks have power.
    #[default]
    Waiting,
    Live(Box<Live>),
    Over(Vec<Problem>),
}

#[derive(Default)]
pub struct Blocks {
    parts: Vec<Placed>,
    nets: Vec<Net>,
    /// For each leg of each block its net. What stays the same can go on running.
    wires: Vec<Vec<Option<usize>>>,
    run: Run,
    /// The volts of each block's supply as the run began, or none without power, and now.
    high: Vec<Option<f64>>,
    now: Vec<f64>,
    sources: Vec<Source>,
    pub pace: Paced,
    /// Volts of what the blocks drive the nets with, for the time that the sketch told last.
    heard: Stretch,
    fresh: bool,
    /// The same for the step that the breadboard makes, from 0 on.
    playing: Option<Stretch>,
    crowded: bool,
    /// Volts for the moment that is being solved, and the ohms behind them if anything is there.
    aim: Vec<f64>,
    ohms: Vec<Option<f64>>,
    /// Mean amps out of the outputs of each block, and the most of one.
    amps: Vec<(f64, f64)>,
}

impl Blocks {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
    pub fn nodes(&self) -> impl Iterator<Item = usize> + '_ {
        self.nets.iter().map(|n| n.node)
    }

    /// Takes the blocks of an edited circuit. As long as nothing changes about them and the
    /// wires between them, they go on as they are.
    pub fn wire(&mut self, parts: Vec<Placed>) {
        let mut nets: Vec<Net> = Vec::new();
        let mut wires: Vec<Vec<Option<usize>>> = Vec::new();
        for (owner, p) in parts.iter().enumerate() {
            wires.push(p.verilog().ports.iter().map(|port| {
                let node = p.nodes[port.leg];
                if node == GROUND {
                    return None;
                }
                let at = nets.iter().position(|n| n.node == node).unwrap_or_else(|| {
                    nets.push(Net { node, digital: true, driven: false, owner });
                    nets.len() - 1
                });
                let net = &mut nets[at];
                net.digital &= !port.analog;
                if port.way == Way::Output && !net.driven {
                    (net.driven, net.owner) = (true, owner);
                }
                Some(at)
            }).collect());
        }
        let same = wires == self.wires && parts.len() == self.parts.len()
            && parts.iter().zip(&self.parts).all(|(a, b)| a.part == b.part && a.own == b.own && a.settings == b.settings);
        (self.parts, self.nets, self.wires) = (parts, nets, wires);
        self.playing = None;
        if !same {
            self.restart();
        }
    }

    fn restart(&mut self) {
        let (n, m) = (self.nets.len(), self.parts.len());
        self.run = Run::Waiting;
        (self.high, self.now, self.amps) = (vec![None; m], vec![0.; m], vec![(0., 0.); m]);
        self.sources = vec![Source { volts: 0., siemens: 1. / OPEN }; n];
        (self.aim, self.ohms) = (vec![0.; n], vec![None; n]);
        (self.pace.due, self.heard, self.playing) = (Stretch::default(), Stretch::default(), None);
    }

    /// The breadboard has been solved. A block that gets or loses its power starts again, as a
    /// real one forgets everything without it.
    pub fn feel(&mut self, volt: impl Fn(usize) -> f64) {
        let supply = |p: &Placed| p.supply().map_or(1., |(plus, minus)| volt(plus) - volt(minus));
        self.now = self.parts.iter().map(supply).collect();
        let least = |p: &Placed, before: bool| p.own.power.as_ref().map_or(0., |w| w.least - if before { 0.1 } else { 0. });
        let changed = self.parts.iter().zip(&self.now).zip(&self.high).any(|((p, v), high)| (*v >= least(p, high.is_some())) != high.is_some());
        if changed {
            let now = std::mem::take(&mut self.now);
            self.restart();
            self.high = self.parts.iter().zip(&now).map(|(p, v)| (*v >= least(p, false)).then_some(*v)).collect();
            self.now = now;
        }
    }

    /// By how much a voltage of the breadboard is smaller in Ohmic, where the supply of a block
    /// always is as it was in the beginning.
    fn scale(&self, net: &Net) -> f64 {
        match self.high.get(net.owner) {
            Some(Some(high)) if net.digital && self.parts[net.owner].supply().is_some() => high / self.now[net.owner].max(0.5),
            _ => 1.,
        }
    }

    /// Ohms behind what the blocks do to a net, first in Ohmic and then on the breadboard.
    fn behind(net: &Net) -> Option<(f64, f64)> {
        net.driven.then_some(if net.digital { (INSIDE, DIGITAL) } else { (ANALOG, ANALOG) })
    }

    /// The circuit for Ohmic.
    fn job(&self) -> Job {
        let (mut text, mut files) = (String::from("Blocks\n"), Vec::new());
        for (i, p) in self.parts.iter().enumerate() {
            let (Some(high), v) = (self.high[i], p.verilog()) else { continue };
            let nets: Vec<String> = self.wires[i].iter().map(|n| n.map_or("0".into(), net_name)).collect();
            card(&mut text, &mut files, v, i, &nets, &p.settings, high);
        }
        Job { inside: files, currents: false, ..Job::new(text, FOLDER) }
    }

    /// Whether somebody still has to call [`Blocks::start`].
    pub fn waits(&self) -> bool {
        matches!(self.run, Run::Waiting) && self.high.iter().any(Option::is_some)
    }

    pub fn start(&mut self, sources: Vec<Source>) {
        self.sources = self.scaled(sources);
        let outside: Vec<Outside> = self.sources.iter().enumerate().map(|(i, s)| Outside { net: net_name(i), source: *s }).collect();
        self.run = match Live::start(&self.job(), &outside) {
            Ok(live) => Run::Live(Box::new(live)),
            Err(why) => Run::Over(why.into_iter().filter(|p| p.severity == Severity::Error).collect()),
        };
    }

    fn scaled(&self, sources: Vec<Source>) -> Vec<Source> {
        sources.into_iter().zip(&self.nets).map(|(s, n)| Source { volts: s.volts * self.scale(n), ..s }).collect()
    }

    /// Lets time pass in the blocks. From each of these seconds on, the breadboard does this to
    /// the nets.
    pub fn advance(&mut self, changes: Vec<(f64, Vec<Source>)>, dt: f64) {
        let dt = dt.max(1e-6);
        let changes: Vec<(f64, Vec<Source>)> = changes.into_iter().map(|(at, s)| (at, self.scaled(s))).collect();
        let Run::Live(live) = &mut self.run else { return };
        let list: Vec<(f64, usize, Source)> = changes.iter().flat_map(|(at, all)| all.iter().enumerate().map(|(i, s)| (*at, i, *s))).collect();
        let begin = live.time();
        let mut done = match live.advance(&list, dt) {
            Ok(done) => done,
            Err(why) => {
                self.run = Run::Over(why);
                (self.pace.due, self.heard, self.playing) = (Stretch::default(), Stretch::default(), None);
                self.ohms.fill(None);
                self.amps.fill((0., 0.));
                return;
            }
        };
        live.said();
        self.amps.iter_mut().for_each(|a| *a = (0., 0.));
        for (i, net) in self.nets.iter().enumerate() {
            // Amps that the blocks give to the net at each time.
            let mut line: Vec<(f64, Source)> = vec![(0., self.sources[i])];
            for (at, all) in &changes {
                let last = line[line.len() - 1].1;
                if all[i] != last {
                    line.extend([(*at, last), (at + EDGE, all[i])]);
                }
            }
            let mut k = 0;
            let amps: Vec<f64> = done.times.iter().zip(&done.volts[i]).map(|(t, v)| {
                let t = t - begin;
                while line.get(k + 1).is_some_and(|l| l.0 <= t) {
                    k += 1;
                }
                let (since, from) = line[k];
                let volts = line.get(k + 1).filter(|l| l.1 != from).map_or(from.volts, |l| from.volts + (l.1.volts - from.volts) * ((t - since) / EDGE).clamp(0., 1.));
                (v - volts) * from.siemens
            }).collect();
            let scale = self.scale(net);
            // An edge moves within nanoseconds, where the amps are not worth a look.
            let most = done.times.windows(2).zip(amps.windows(2)).filter(|(t, _)| t[1] - t[0] > 10. * EDGE).map(|(_, a)| a[0].abs().min(a[1].abs())).fold(0., f64::max);
            let (within, ohms) = match Self::behind(net) {
                Some((within, ohms)) => (within, Some(ohms)),
                // It takes what it needs, but does not hold the net.
                None if most < 1e-9 => (0., None),
                None => {
                    let ohms = (5. / most).clamp(ANALOG, 1e6);
                    (ohms, Some(ohms))
                }
            };
            self.ohms[i] = ohms;
            for (v, a) in done.volts[i].iter_mut().zip(&amps) {
                *v = (*v + a * within) / scale;
            }
            let given = done.times.windows(2).zip(amps.windows(2)).map(|(t, a)| (t[1] - t[0]) * (a[0] + a[1]).max(0.) / 2.).sum::<f64>() / dt / scale;
            if net.digital && net.driven {
                let sum = &mut self.amps[net.owner];
                *sum = (sum.0 + given, sum.1.max(most / scale));
            }
        }
        if let Some((_, last)) = changes.into_iter().next_back() {
            self.sources = last;
        }
        self.pace.due.append(&done);
        if self.fresh {
            self.heard.append(&done);
        } else {
            self.heard = done;
        }
        self.fresh = true;
    }

    /// The next `dt` seconds of the breadboard. Returns the seconds at which the blocks change
    /// something in them.
    pub fn play(&mut self, dt: f64) -> Vec<f64> {
        self.fresh = false;
        self.playing = self.pace.play(dt).map(|mut s| {
            let (first, last) = (s.times[0], s.times[s.times.len() - 1]);
            let share = dt / (last - first).max(1e-12);
            s.times.iter_mut().for_each(|t| *t = (*t - first) * share);
            s
        });
        let ends = self.playing.as_ref().map(|s| self.corners(s));
        self.crowded = ends.as_ref().is_some_and(Option::is_none);
        match ends {
            Some(Some(ends)) => ends,
            // Too many to follow each. What a pin reads still has them all.
            Some(None) => (1..=COARSE).map(|k| dt * k as f64 / COARSE as f64).collect(),
            None => Vec::new(),
        }
    }

    /// The same for the time that the sketch told last.
    pub fn told(&self) -> Vec<f64> {
        let first = self.heard.times.first().copied().unwrap_or(0.);
        self.corners(&self.heard).unwrap_or_default().into_iter().map(|t| t - first).collect()
    }

    /// The times at which something other than a straight line begins. None if there are too many.
    fn corners(&self, s: &Stretch) -> Option<Vec<f64>> {
        let mut all = Vec::new();
        for (volts, _) in s.volts.iter().zip(&self.ohms).filter(|v| v.1.is_some()) {
            let points: Vec<(f64, f64)> = s.times.iter().copied().zip(volts.iter().copied()).collect();
            let few = thin(&points);
            // A line that stands still has only its ends.
            if few.iter().any(|p| (p.1 - points[0].1).abs() > 0.002) {
                all.extend(few.iter().map(|p| p.0));
            }
        }
        all.sort_by(f64::total_cmp);
        // Both ends of an edge are one place, the later one.
        let (count, next) = (all.len(), all.clone());
        let mut k = 0;
        all.retain(|_| {
            k += 1;
            k == count || next[k] - next[k - 1] > 3. * EDGE
        });
        (all.len() <= PIECES).then_some(all)
    }

    /// From now on [`Blocks::sources`] are those between these seconds of the step.
    pub fn aim(&mut self, from: f64, to: f64) {
        let Some(s) = &self.playing else { return };
        self.aim = s.volts.iter().map(|v| mean(&s.times, v, from, to)).collect();
    }
    /// The same at one moment of the time that the sketch told last.
    pub fn aim_told(&mut self, at: f64) {
        let Some(first) = self.heard.times.first() else { return };
        self.aim = self.heard.volts.iter().map(|v| between(&self.heard.times, v, first + at).unwrap_or(0.)).collect();
    }
    pub fn aimed(&self) -> Vec<f64> {
        self.aim.clone()
    }
    pub fn aim_back(&mut self, to: Vec<f64>) {
        self.aim = to;
    }

    /// What drives each net at that moment: its node, the volts, and the ohms unless it is open.
    pub fn drives(&self) -> impl Iterator<Item = (usize, f64, Option<f64>)> + '_ {
        self.nets.iter().zip(&self.aim).zip(&self.ohms).map(|((n, v), ohms)| (n.node, *v, *ohms))
    }

    /// What the outputs take from the supply of each block, as a resistor.
    pub fn loads(&self) -> impl Iterator<Item = (usize, usize, f64)> + '_ {
        self.parts.iter().zip(&self.amps).zip(&self.now).filter_map(|((p, amps), volts)| {
            let (plus, minus) = p.supply()?;
            Some((plus, minus, (volts.max(0.5) / amps.0.max(1e-6)).max(1.)))
        })
    }

    /// The voltage of a node over the step, as shares of it, if the breadboard could not follow.
    pub fn wave(&self, node: usize) -> Option<Vec<(f64, f64)>> {
        let s = self.playing.as_ref().filter(|_| self.crowded)?;
        let i = self.nets.iter().position(|n| n.node == node && n.driven)?;
        let dt = s.times[s.times.len() - 1];
        Some(s.times.iter().zip(&s.volts[i]).map(|(t, v)| (t / dt, *v)).collect())
    }

    /// What is wrong, by part.
    pub fn alerts(&self) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        if let (Run::Over(why), Some(first)) = (&self.run, self.parts.first()) {
            for p in why {
                let part = self.parts.iter().find(|b| p.message.contains(&b.verilog().file)).unwrap_or(first);
                let who = if self.parts.len() > 1 { "The blocks have stopped" } else { "This block has stopped" };
                out.push((part.part, format!("{who}: {}.", tidy(&p.message))));
            }
        }
        for (p, amps) in self.parts.iter().zip(&self.amps).filter(|a| a.1.1 > TOO_MUCH) {
            out.push((p.part, format!("An output of this block gives {:.0} mA, and a real chip about 25 mA at most. Put a resistor in series.", amps.1 * 1000.)));
        }
        out
    }
}

/// Where the files of blocks are for Ohmic. It is no place on the disk.
const FOLDER: &str = "/solder-blocks";

fn net_name(i: usize) -> String {
    format!("net{}", i + 1)
}

/// Adds the lines of one block, and its file.
fn card(text: &mut String, files: &mut Vec<(std::path::PathBuf, String)>, v: &Verilog, i: usize, nets: &[String], settings: &[(String, f64)], high: f64) {
    if !files.iter().any(|f| f.0 == Path::new(&v.file)) {
        files.push((v.file.clone().into(), v.source.clone()));
        *text += &format!(".hdl \"{}\"\n", v.file);
    }
    let mut params: Vec<String> = settings.iter().map(|(n, v)| format!("{n}={v}")).collect();
    if digital(Path::new(&v.file)) {
        params.push(format!("vhigh={high}"));
    }
    *text += &format!("N{0} {1} block{0}\n.model block{0} {2} ({3})\n", i + 1, nets.join(" "), v.module, params.join(" "));
}

fn tidy(message: &str) -> String {
    message.replace(&format!("{FOLDER}/"), "").trim_end_matches('.').into()
}

/// Whether Ohmic can use a block, and if not, the line counted from 0 and why.
pub fn mistake(v: &Verilog) -> Option<(Option<usize>, String)> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:in )?\S+, line (\d+): ").unwrap());
    let (mut text, mut files) = (String::from("Block\n"), Vec::new());
    let nets: Vec<String> = (0..v.ports.len()).map(net_name).collect();
    card(&mut text, &mut files, v, 0, &nets, &[], 3.3);
    let job = Job { inside: files, currents: false, ..Job::new(text, FOLDER) };
    let problem = Live::check(&job, &nets).into_iter().find(|p| p.severity == Severity::Error)?;
    let said = tidy(&problem.message);
    let line = LINE.captures(&said).and_then(|c| c[1].parse::<usize>().ok());
    Some((line.map(|l| l.saturating_sub(1)), LINE.replace(&said, "").into_owned()))
}

/// The mean of a line of points between two times.
fn mean(times: &[f64], volts: &[f64], from: f64, to: f64) -> f64 {
    let at = |t: f64| between(times, volts, t).unwrap_or(0.);
    if to - from < 1e-12 {
        return at(to);
    }
    let (a, b) = (times.partition_point(|t| *t <= from), times.partition_point(|t| *t < to));
    let (mut sum, mut last) = (0., (from, at(from)));
    for p in times[a..b.max(a)].iter().copied().zip(volts[a..b.max(a)].iter().copied()).chain([(to, at(to))]) {
        sum += (p.0 - last.0) * (p.1 + last.1) / 2.;
        last = p;
    }
    sum / (to - from)
}

#[cfg(test)]
#[path = "blocks_tests.rs"]
mod tests;
