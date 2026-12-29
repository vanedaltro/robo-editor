//! A schematic that runs beside the program: the pins of the board drive it and read from it.
//!
//! Nets that are called after a pin, such as `GPIO25`, belong to that pin, as when a schematic
//! goes onto the breadboard. A schematic says in its file that it wants to run this way. The
//! rest of the board's world, on the breadboard, stays with its own solver.

use crate::board::{Board, Pad, PinSet};
use crate::circuit::{Circuit, End, Kind};
use crate::engine::{Engine, Frame, Pin, Reading, Sensed};
use crate::mishap::Mishap;
use crate::power::Sleep;
use crate::project::Project;
use crate::schematic::{self, Library, Schematic, build, netlist};
use crate::spice::{Job, Results, parse};
use crate::world::Scene;
use crate::world::place::Sense;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A schematic with the pins that it shares with the board.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The name of its file, for people.
    pub file: String,
    pub job: Job,
    /// Each pin and its net.
    pub pins: Vec<(u8, String)>,
    /// Nets that the board gives its supply to, with the volts.
    pub supplies: Vec<(String, f64)>,
}

/// What to say when no net belongs to a pin.
fn unnamed(board: &Board) -> String {
    let pin = board.pads().find_map(|p| if let Pad::Io(g) = p { Some(board.pin(g)) } else { None }).unwrap_or_default();
    format!("no net is called after a pin of the {}. Give a net the name of the pin it belongs to, such as {pin}", board.brain())
}

/// Finds out which nets belong to which pins. `folder` is where the schematic's files are.
pub fn plan(s: &Schematic, file: &str, folder: &Path, board: &Board) -> Result<Plan, String> {
    let library = Library::of(s);
    let list = netlist::netlist_with(s, &library);
    let sheet = &s.sheets[0];
    let connections = &list.connections[0];
    let mut on: BTreeMap<String, String> = BTreeMap::new();
    let mut put = |pad: String, net: &str| match on.insert(pad.clone(), net.to_string()) {
        Some(other) if other != net => Err(format!("the pin {pad} is on two nets, {other} and {net}")),
        _ => Ok(()),
    };
    // The board as a box, as in a schematic of the breadboard. It has its supplies inside.
    let mut drawn = false;
    for p in &sheet.parts {
        let Some(symbol) = p.symbol.strip_prefix("sub:").filter(|own| build::is_board(own, board)).and_then(|_| library.get(&p.symbol)) else { continue };
        drawn = true;
        for (i, pin) in symbol.pins.iter().enumerate() {
            if let (Some(pad), Some(net)) = (build::pad(build::bare(&pin.name), board), connections.pin(p.id, i)) {
                put(pad, &net.name)?;
            }
        }
    }
    for net in connections.nets.iter().filter(|n| n.named && !n.pins.is_empty()) {
        // One net can have the names of two pins, which are then joined.
        for name in std::iter::once(&net.name).chain(&net.also) {
            if let Some(pad) = build::pad(name, board) {
                put(pad, &net.name)?;
            }
        }
    }
    let gpio = |pad: &str| board.pads().find_map(|p| if let Pad::Io(g) = p { Some(g).filter(|g| board.pin(*g) == pad) } else { None });
    let mut pins: Vec<(u8, String)> = on.iter().filter_map(|(pad, net)| Some((gpio(pad)?, net.clone()))).filter(|(_, net)| !parse::is_ground(net)).collect();
    pins.sort();
    if pins.is_empty() {
        return Err(unnamed(board));
    }
    // A source of the drawing at the same net stays the only one.
    let held: HashSet<String> = parse::cards(&list.text, true).iter().filter(|c| c.word().starts_with('v')).filter_map(|c| c.text.split_whitespace().nth(1).map(str::to_lowercase)).collect();
    let volts = |pad: &str| match pad { "3V3" => Some(3.3), "5V" => Some(5.), _ => None };
    let supplies = on.iter().filter(|(_, net)| !drawn && !held.contains(&net.to_lowercase())).filter_map(|(pad, net)| Some((net.clone(), volts(pad)?))).collect();
    let mut job = Job::new(list.text, folder);
    job.analyses = s.analyses.iter().filter(|a| a.on).map(|a| a.analysis.clone()).collect();
    Ok(Plan { file: file.into(), job, pins, supplies })
}

/// The schematics of a project that want to run beside its program.
pub fn wanted(project: &Project) -> Vec<(PathBuf, Schematic)> {
    let files = project.sources_of(|p| p.extension().is_some_and(|e| e == schematic::EXTENSION));
    files.into_iter().filter_map(|(path, text)| Some((path, Schematic::from_text(&text).ok()?))).filter(|(_, s)| s.beside).collect()
}

/// The schematic that runs beside this project's program, if one wants to. An error says why
/// it cannot. The program runs without it then.
pub fn of(project: &Project) -> Result<Option<Plan>, String> {
    let mut all = wanted(project);
    let name = |p: &Path| p.strip_prefix(&project.root).unwrap_or(p).display().to_string();
    if let [(a, _), (b, _), ..] = &all[..] {
        return Err(format!("Both {} and {} want to run with the program, and only one can. Switch it off in the others.", name(a), name(b)));
    }
    let Some((path, s)) = all.pop() else { return Ok(None) };
    let file = name(&path);
    if cfg!(target_family = "wasm") {
        return Err(format!("{file} cannot run with the program in a browser, only in the Solder app or its terminal version."));
    }
    let folder = path.parent().unwrap_or(&project.root);
    plan(&s, &file, folder, project.board).map(Some).map_err(|e| format!("{file} does not run with the program: {e}."))
}

/// The circuit on the breadboard, and what runs beside the program.
pub struct Setting {
    pub circuit: Circuit,
    pub beside: Option<Plan>,
}

impl From<Circuit> for Setting {
    fn from(circuit: Circuit) -> Self {
        Self { circuit, beside: None }
    }
}

impl From<(Circuit, Option<Plan>)> for Setting {
    fn from((circuit, beside): (Circuit, Option<Plan>)) -> Self {
        Self { circuit, beside }
    }
}

/// What the schematic shows at one moment.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub file: String,
    /// Seconds since it began.
    pub at: f64,
    /// Each pin of the board with its volts.
    pub pins: Vec<(u8, f64)>,
    /// Every net now, and its last moments, up to 0 as the present. With the problems.
    pub results: Arc<Results>,
    /// It has ended before the program, because of the problems.
    pub over: bool,
}

/// How much of the past a picture has, in seconds.
pub const WINDOW: f64 = 0.2;

/// The engine for a setting.
pub fn engine(setting: Setting, board: &'static Board) -> Box<dyn Engine> {
    let inner = crate::engine::builtin(setting.circuit.clone(), board);
    match setting.beside {
        #[cfg(not(target_family = "wasm"))]
        Some(plan) => Box::new(joined::Joined::new(inner, plan, &setting.circuit, board)),
        _ => inner,
    }
}

#[cfg(not(target_family = "wasm"))]
mod joined {
    use super::*;
    use crate::generator::Wave;
    use crate::spice::Problem;
    use crate::spice::live::{Live, Outside, Source, Stretch};
    use crate::sim::reads_high;
    use std::time::Duration;

    /// Without news from the program for so long, as while it sleeps, the time goes on without it.
    const SILENCE: f64 = 0.05;
    /// The length of a step. The sketch tells what it did about every 2 ms.
    const PACE: Duration = Duration::from_millis(2);
    /// Pictures are made this often, in seconds.
    const PICTURE: f64 = 0.05;

    enum Run {
        /// It starts with the first step, on the thread of the simulation.
        Ready,
        Live(Box<Live>),
        Over,
    }

    pub struct Joined {
        inner: Box<dyn Engine>,
        plan: Plan,
        board: &'static Board,
        /// Where messages belong on the breadboard.
        part: u32,
        run: Run,
        problems: Vec<Problem>,
        now: Vec<f64>,
        levels: Vec<bool>,
        /// What the pins saw at last, and whether the next step still has to come.
        heard: Stretch,
        fresh: bool,
        /// What the sketch has not seen of it yet. The reports of the sketch do not come at the
        /// pace of the steps, and a signal must not run faster or slower because of that.
        due: Stretch,
        silence: f64,
        /// Time that has passed already without the program.
        ahead: f64,
        probes: Vec<End>,
        seen: Arc<Seen>,
        drawn: f64,
    }

    fn source(pin: Pin, board: &Board) -> Source {
        let high = board.chip.volts();
        let of = |volts: f64, ohms: f64| Source { volts, siemens: 1. / ohms };
        match pin {
            Pin::Input => of(0., 1e8),
            Pin::PullUp => of(high, board.chip.pull_ohms()),
            Pin::PullDown => of(0., board.chip.pull_ohms()),
            Pin::Drive { duty, .. } => of(high * duty, 30.),
            Pin::Volts(v) => of(v, 250.),
        }
    }

    /// The value of one line of points at a time.
    fn between(times: &[f64], volts: &[f64], t: f64) -> Option<f64> {
        let i = times.partition_point(|x| *x <= t);
        Some(match (i.checked_sub(1), times.get(i)) {
            (Some(a), Some(t1)) => volts[a] + (volts[i] - volts[a]) * (t - times[a]) / (t1 - times[a]),
            (Some(a), None) => volts[a],
            (None, _) => *volts.first()?,
        })
    }

    impl Joined {
        pub fn new(inner: Box<dyn Engine>, plan: Plan, circuit: &Circuit, board: &'static Board) -> Self {
            let part = circuit.parts.iter().find(|p| p.kind == Kind::Board).map_or(0, |p| p.id);
            let n = plan.pins.len();
            let seen = Arc::new(Seen { file: plan.file.clone(), ..Seen::default() });
            Self { inner, plan, board, part, run: Run::Ready, problems: Vec::new(), now: vec![0.; n], levels: vec![false; n], heard: Stretch::default(), fresh: false, due: Stretch::default(), silence: 0., ahead: 0., probes: Vec::new(), seen, drawn: -1. }
        }

        fn mask(&self) -> PinSet {
            self.plan.pins.iter().fold(0, |m, (g, _)| m | 1 << g)
        }

        fn start(&mut self) {
            let pins = self.plan.pins.iter().map(|(_, net)| Outside { net: net.clone(), source: source(Pin::Input, self.board) });
            // The regulator of the board.
            let supplies = self.plan.supplies.iter().map(|(net, volts)| Outside { net: net.clone(), source: Source { volts: *volts, siemens: 20. } });
            match Live::start(&self.plan.job, &pins.chain(supplies).collect::<Vec<_>>()) {
                Ok(live) => {
                    self.now = live.volts()[..self.plan.pins.len()].to_vec();
                    self.levels = self.now.iter().map(|v| reads_high(*v, self.board.reads(), None)).collect();
                    self.run = Run::Live(Box::new(live));
                }
                Err(why) => self.end(why),
            }
            self.draw();
        }

        fn end(&mut self, why: Vec<Problem>) {
            self.problems = why;
            self.run = Run::Over;
            (self.heard, self.due) = (Stretch::default(), Stretch::default());
        }

        /// The voltages for the next `dt` seconds of the sketch, and where they end. Nothing
        /// while less than that is there.
        fn play(&mut self, dt: f64) -> Option<Stretch> {
            let (first, last) = (*self.due.times.first()?, *self.due.times.last()?);
            let there = last - first;
            if there < dt * 0.999 {
                return None;
            }
            // Behind, as after a pause of the computer: a tenth faster until it has caught up, or
            // all but the last step at once if that would take long.
            let end = if there > 6. * dt { last - dt } else { (first + if there > 2. * dt { 1.1 } else { 1. } * dt).min(last) };
            let cut = self.due.times.partition_point(|t| *t < end - 1e-12);
            let ends: Vec<f64> = self.due.volts.iter().map(|v| between(&self.due.times, v, end).unwrap_or(0.)).collect();
            let part = |mut all: Vec<f64>, last: f64| {
                all.push(last);
                all
            };
            let now = Stretch {
                times: part(self.due.times[..cut].to_vec(), end),
                volts: self.due.volts.iter().zip(&ends).map(|(v, e)| part(v[..cut].to_vec(), *e)).collect(),
            };
            let rest = self.due.times.partition_point(|t| *t <= end + 1e-12);
            self.due.times.splice(..rest, [end]);
            self.due.volts.iter_mut().zip(ends).for_each(|(v, e)| drop(v.splice(..rest, [e])));
            Some(now)
        }

        fn advance(&mut self, changes: &[(f64, usize, Source)], dt: f64) {
            let Run::Live(live) = &mut self.run else { return };
            match live.advance(changes, dt) {
                Ok(s) => {
                    self.now = live.volts()[..self.plan.pins.len()].to_vec();
                    if self.due.times.is_empty() {
                        self.due = s.clone();
                    } else {
                        self.due.times.extend(&s.times[1..]);
                        self.due.volts.iter_mut().zip(&s.volts).for_each(|(a, b)| a.extend(&b[1..]));
                    }
                    if self.fresh && !self.heard.times.is_empty() {
                        // Two in one step belong together.
                        self.heard.times.extend(&s.times[1..]);
                        self.heard.volts.iter_mut().zip(&s.volts).for_each(|(a, b)| a.extend(&b[1..]));
                    } else {
                        self.heard = s;
                    }
                    self.fresh = true;
                }
                Err(why) => {
                    self.end(why);
                    self.draw();
                }
            }
        }

        fn draw(&mut self) {
            let (at, results, over) = match &self.run {
                Run::Live(l) => (l.time(), l.results(WINDOW), false),
                // The last picture stays.
                _ => (self.seen.at, Results { problems: self.problems.clone(), ..(*self.seen.results).clone() }, matches!(self.run, Run::Over)),
            };
            self.drawn = at;
            let pins = self.plan.pins.iter().zip(&self.now).map(|((g, _), v)| (*g, *v)).collect();
            self.seen = Arc::new(Seen { file: self.plan.file.clone(), at, pins, results: Arc::new(results), over });
        }
    }

    impl Engine for Joined {
        fn step(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed) {
            if let Run::Ready = self.run {
                self.start();
            }
            let (mut frame, mut sensed) = self.inner.step(pins, dt);
            self.silence += dt;
            if self.silence > SILENCE {
                let pass = std::mem::take(&mut self.silence);
                self.ahead += pass;
                self.advance(&[], pass);
            }
            if let Run::Live(live) = &self.run {
                if live.time() - self.drawn >= PICTURE {
                    self.draw();
                }
                self.fresh = false;
                let played = self.play(dt);
                let span = played.as_ref().map_or(0., |p| p.times[p.times.len() - 1] - p.times[0]);
                for (i, (g, _)) in self.plan.pins.iter().enumerate() {
                    frame.gpio.insert(*g, self.now[i]);
                    // What the sketch has come to, which can be a little before that.
                    let volts = self.due.volts.get(i).and_then(|v| v.first()).copied().unwrap_or(self.now[i]);
                    sensed.gpio.insert(*g, volts);
                    sensed.waves.retain(|w| w.gpio != *g);
                    let before = self.levels[i];
                    self.levels[i] = reads_high(volts, self.board.reads(), Some(before));
                    if matches!(pins.get(g), Some(Pin::Drive { .. } | Pin::Volts(_))) || span <= 0. {
                        continue;
                    }
                    let Some(played) = &played else { continue };
                    let points: Vec<(f64, f64)> = played.times.iter().zip(&played.volts[i]).map(|(t, v)| ((t - played.times[0]) / span, *v)).collect();
                    if let Some(w) = Wave::new(*g, &points, before) {
                        self.levels[i] = w.last();
                        sensed.waves.push(w);
                    }
                }
            }
            for p in &self.problems {
                frame.alerts.push((self.part, format!("{} has stopped: {}", self.plan.file, p.message)));
            }
            frame.beside = Some(self.seen.clone());
            (frame, sensed)
        }

        fn pace(&self) -> Duration {
            PACE
        }

        fn listens(&self) -> PinSet {
            self.inner.listens() | self.mask()
        }

        fn follow(&mut self, changes: &[(f64, u8, Pin)], dt: f64) {
            let own = self.inner.listens();
            if own != 0 {
                let theirs: Vec<_> = changes.iter().filter(|c| own >> c.1 & 1 == 1).copied().collect();
                self.inner.follow(&theirs, dt);
            }
            if dt > 0. {
                self.silence = 0.;
            }
            // What a program did while it was held for long is not worth waiting for.
            let late = (dt - 0.5).max(0.) + self.ahead.min(dt);
            self.ahead = (self.ahead - dt).max(0.);
            let ours: Vec<_> = changes.iter().filter_map(|(at, g, pin)| {
                let i = self.plan.pins.iter().position(|p| p.0 == *g)?;
                Some(((at - late).max(0.), i, source(*pin, self.board)))
            }).collect();
            if dt - late > 1e-7 || !ours.is_empty() {
                self.advance(&ours, (dt - late).max(1e-6));
            }
        }

        fn trace(&mut self, pins: &BTreeMap<u8, Pin>, changes: &[(f64, u8, Pin)], dt: f64) -> Vec<Reading> {
            let readings = self.inner.trace(pins, changes, dt);
            let board = crate::circuit::Part::new(Kind::Board);
            let ours: Vec<Option<usize>> = self.probes.iter().map(|e| {
                let name = (e.part == self.part).then(|| board.terminal_name(e.terminal, self.board))?;
                self.plan.pins.iter().position(|(g, _)| self.board.pin(*g) == name)
            }).collect();
            let heard = &self.heard;
            if ours.iter().all(Option::is_none) || heard.times.is_empty() {
                return readings;
            }
            let first = heard.times[0];
            let times: Vec<f64> = heard.times.iter().map(|t| t - first).collect();
            // Every moment that either of the two has something to say about.
            let mut all: Vec<(f64, Option<usize>)> = readings.iter().enumerate().map(|(i, r)| (r.at, Some(i))).chain(times.iter().map(|t| (*t, None))).collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut last: Option<usize> = None;
            all.into_iter().map(|(t, own)| {
                last = own.or(last);
                let volts = ours.iter().enumerate().map(|(c, pin)| match (pin, last) {
                    (Some(i), _) => between(&times, &heard.volts[*i], t),
                    (None, None) => readings.first().and_then(|r| r.volts[c]),
                    (None, Some(a)) => match readings.get(a + 1).filter(|b| !b.jump && own.is_none() && b.at > readings[a].at) {
                        Some(b) => readings[a].volts[c].zip(b.volts[c]).map(|(x, y)| x + (y - x) * (t - readings[a].at) / (b.at - readings[a].at)),
                        None => readings[a].volts[c],
                    },
                }).collect();
                Reading { at: t, jump: own.is_some_and(|i| readings[i].jump), volts }
            }).collect()
        }

        fn rest(&mut self, seconds: f64) -> bool {
            // A circuit of its own can always have something going on.
            !matches!(self.run, Run::Live(_)) && self.inner.rest(seconds)
        }
        fn set_probes(&mut self, ends: &[End]) {
            self.probes = ends.to_vec();
            self.inner.set_probes(ends);
        }
        fn set_circuit(&mut self, circuit: Circuit) {
            self.inner.set_circuit(circuit);
        }
        fn set_pressed(&mut self, buttons: HashSet<u32>) {
            self.inner.set_pressed(buttons);
        }
        fn light(&mut self, gpio: u8, data: &[u8]) -> bool {
            self.inner.light(gpio, data)
        }
        fn hold_low(&mut self, parts: Vec<u32>) {
            self.inner.hold_low(parts);
        }
        fn set_registers(&mut self, parts: Vec<(u32, Vec<f64>)>) {
            self.inner.set_registers(parts);
        }
        fn set_shafts(&mut self, speeds: &[(u32, f64)]) {
            self.inner.set_shafts(speeds);
        }
        fn set_senses(&mut self, senses: &HashMap<u32, Sense>) {
            self.inner.set_senses(senses);
        }
        fn set_mishaps(&mut self, list: &[Mishap]) {
            self.inner.set_mishaps(list);
        }
        fn set_sleep(&mut self, how: Sleep) {
            self.inner.set_sleep(how);
        }
        fn set_scene(&mut self, scene: Option<Scene>) {
            self.inner.set_scene(scene);
        }
        fn put_robot(&mut self, x: f64, y: f64, heading: f64) {
            self.inner.put_robot(x, y, heading);
        }
    }
}

#[cfg(test)]
#[path = "beside_tests.rs"]
mod tests;
