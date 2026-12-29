//! One run of one test, and many of them at the same time.

use super::judge::{Judge, Outcome};
use super::search::Work;
use super::{Step, Test};
use crate::agent::{dial, find_part};
use crate::beside;
use crate::board::Board;
use crate::circuit::{Circuit, Kind};
use crate::mishap::Mishap;
use crate::project::Project;
#[cfg(not(target_family = "wasm"))]
use crate::sim::Event;
use crate::sim::{Simulation, inside};
use crate::tune::Param;
use crate::world::Scene;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How the program is run.
#[derive(Clone, Debug)]
pub enum Code {
    /// In the interpreter, as fast as the computer can.
    Quick(inside::Program),
    /// Compiled for this computer, in real time.
    Real(PathBuf),
}

/// What all runs have in common.
#[derive(Clone)]
pub struct Bench {
    pub board: &'static Board,
    pub circuit: Circuit,
    pub scene: Option<Scene>,
    pub code: Code,
    /// The schematic that runs with the program, or why it cannot.
    pub beside: Result<Option<beside::Plan>, String>,
}

impl Bench {
    /// `scene` gets a place for new parts, as when it is opened.
    pub fn new(project: &Project, circuit: Circuit, scene: Option<Scene>, code: Code) -> Self {
        let scene = scene.map(|mut s| {
            s.drop_missing(&circuit);
            s.adopt(&circuit);
            s
        });
        Self { board: project.board, circuit, scene, code, beside: beside::of(project) }
    }

    /// With the interpreter, or why it cannot run this program.
    pub fn quickly(project: &Project, circuit: Circuit, scene: Option<Scene>) -> Result<Self, String> {
        let program = inside::compile(project).map_err(|found| {
            let Some(d) = found.first() else { return "it has no code".to_string() };
            let file = d.path.strip_prefix(&project.root).unwrap_or(&d.path);
            format!("{}:{}: {}", file.display(), d.line + 1, d.message)
        })?;
        Ok(Self::new(project, circuit, scene, Code::Quick(program)))
    }

    pub fn quick(&self) -> bool {
        matches!(self.code, Code::Quick(_))
    }
}

/// A run that is to be done: which setting, which test, and which of its starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Order {
    pub setting: usize,
    pub test: usize,
    pub start: u32,
}

enum Deed {
    Press(u32, bool),
    Send(String),
    Turn(u32, usize, f64),
    Move([f64; 3]),
    Break(Mishap),
    Mend(Mishap),
}

/// What the runs change with their hands.
#[derive(Default)]
struct Hands {
    held: HashSet<u32>,
    broken: Vec<Mishap>,
    circuit: Circuit,
}

fn deeds(steps: &[Step], board: &Board, c: &Circuit, scene: Option<&Scene>) -> Result<Vec<(f64, Deed)>, String> {
    let mut out = Vec::new();
    for s in steps {
        if let Some(name) = &s.press {
            let p = find_part(c, name).map_err(|e| e.to_string())?;
            if p.kind != Kind::Button {
                return Err(format!("{name} is not a button."));
            }
            out.push((s.at, Deed::Press(p.id, true)));
            out.push((s.at + s.hold.unwrap_or(0.3), Deed::Press(p.id, false)));
        }
        out.extend(s.send.iter().map(|l| (s.at, Deed::Send(l.clone()))));
        if let Some(name) = &s.turn {
            let p = find_part(c, name).map_err(|e| e.to_string())?;
            let value = s.value.unwrap_or(0.);
            out.push((s.at, Deed::Turn(p.id, dial(p, s.setting.as_deref(), value).map_err(|e| e.to_string())?, value)));
        }
        if let Some(place) = s.place {
            if scene.is_none() {
                return Err("move needs a world, and this project has none.".into());
            }
            out.push((s.at, Deed::Move(place)));
        }
        if let Some(what) = &s.breaks {
            let m = Mishap::parse(what, c, board)?;
            out.push((s.at, Deed::Break(m)));
            out.extend(s.hold.map(|h| (s.at + h, Deed::Mend(m))));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// Names that a test uses and the project does not have.
pub fn check(suite: &super::Suite, board: &Board, circuit: &Circuit, scene: Option<&Scene>) -> Result<(), String> {
    for t in &suite.tests {
        let goal = suite.tune.as_ref().map(|t| t.goal.as_str());
        let wrong = Judge::new(&t.expect, goal, circuit, scene, true).err().or_else(|| deeds(&t.steps, board, circuit, scene).err());
        if let Some(why) = wrong {
            return Err(format!("In the test \"{}\": {why}", t.name));
        }
    }
    Ok(())
}

/// Ahead, to the left, and turned to the left: how far a repeated test starts from its
/// place, in millimetres and degrees. Nobody puts a robot down in the same place twice.
fn nudge(start: u32) -> [f64; 3] {
    if start == 0 {
        return [0.; 3];
    }
    // Spread evenly, and the same on every computer.
    let spread = |base: u32| {
        let (mut n, mut f, mut r) = (start, 1., 0.);
        while n > 0 {
            f /= base as f64;
            r += f * (n % base) as f64;
            n /= base;
        }
        r * 2. - 1.
    };
    [15. * spread(5), 15. * spread(3), 6. * spread(2)]
}

fn nudged(scene: &Scene, start: u32) -> Scene {
    let mut s = scene.clone();
    let [ahead, left, turn] = nudge(start);
    let (sin, cos) = s.robot.heading.to_radians().sin_cos();
    s.robot.at[0] += ahead * cos - left * sin;
    s.robot.at[1] += ahead * sin + left * cos;
    s.robot.heading += turn;
    s
}

/// A run that goes on in steps, so that a page in a browser can draw in between.
pub struct Run {
    sim: Simulation,
    judge: Arc<Mutex<Judge>>,
    hands: Hands,
    due: std::iter::Peekable<std::vec::IntoIter<(f64, Deed)>>,
    seconds: f64,
    now: f64,
}

const TICK: f64 = 0.01;

impl Run {
    /// `values` belong to `params` and take the place of those in the code.
    pub fn new(bench: &Bench, test: &Test, start: u32, goal: Option<&str>, params: &[Param], values: &[f64]) -> Result<Self, String> {
        let judge = Judge::new(&test.expect, goal, &bench.circuit, bench.scene.as_ref(), test.overloads_allowed)?;
        let judge = Arc::new(Mutex::new(judge));
        let due = deeds(&test.steps, bench.board, &bench.circuit, bench.scene.as_ref())?.into_iter().peekable();
        let Code::Quick(program) = &bench.code else { return Err("This program runs in real time only.".into()) };
        let program = program.with(params, values);
        let sim = Simulation::watched(program, (bench.circuit.clone(), bench.beside.clone()?), bench.board, {
            let judge = judge.clone();
            move |at, e| judge.lock().unwrap().take(at.as_secs_f64(), e)
        });
        if let Some(s) = &bench.scene {
            sim.set_scene(Some(nudged(s, start)));
        }
        Ok(Self { sim, judge, hands: Hands { circuit: bench.circuit.clone(), ..Hands::default() }, due, seconds: test.seconds, now: 0. })
    }

    /// Goes on for this much simulated time at most. Returns whether the run is over.
    pub fn go(&mut self, seconds: f64) -> bool {
        let end = (self.now + seconds).min(self.seconds);
        while self.now < end - 1e-9 {
            while let Some((_, deed)) = self.due.next_if(|d| d.0 <= self.now + 1e-9) {
                act(&self.sim, deed, &mut self.hands);
            }
            self.sim.tick();
            self.now += TICK;
        }
        self.now >= self.seconds - 1e-9 || self.judge.lock().unwrap().ended()
    }

    pub fn finish(self) -> Outcome {
        self.judge.lock().unwrap().finish()
    }
}

fn act(sim: &Simulation, deed: Deed, Hands { held, broken, circuit }: &mut Hands) {
    match deed {
        Deed::Press(id, down) => {
            if down { held.insert(id) } else { held.remove(&id) };
            sim.set_pressed(held.clone());
        }
        Deed::Send(l) => sim.send(&l),
        Deed::Turn(id, dial, value) => {
            if let Some(p) = circuit.part_mut(id) {
                p.set_dial(dial, value);
            }
            sim.set_circuit(circuit.clone());
        }
        Deed::Move([x, y, heading]) => sim.put_robot(x / 1000., y / 1000., heading.to_radians()),
        Deed::Break(m) => {
            broken.push(m);
            sim.set_mishaps(broken.clone());
        }
        Deed::Mend(m) => {
            if let Some(i) = broken.iter().position(|b| *b == m) {
                broken.remove(i);
            }
            sim.set_mishaps(broken.clone());
        }
    }
}

/// Runs a compiled program in real time. `None` if it was cancelled.
#[cfg(not(target_family = "wasm"))]
fn in_real_time(program: PathBuf, bench: &Bench, test: &Test, start: u32, goal: Option<&str>, cancel: &(dyn Fn() -> bool + Sync)) -> Result<Option<Outcome>, String> {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Instant;
    let mut judge = Judge::new(&test.expect, goal, &bench.circuit, bench.scene.as_ref(), test.overloads_allowed)?;
    let mut due = deeds(&test.steps, bench.board, &bench.circuit, bench.scene.as_ref())?.into_iter().peekable();
    let mut hands = Hands { circuit: bench.circuit.clone(), ..Hands::default() };
    let (tx, rx) = channel();
    let sim = Simulation::program(program, (bench.circuit.clone(), bench.beside.clone()?), bench.board, move |e| drop(tx.send((Instant::now(), e))));
    if let Some(s) = &bench.scene {
        sim.set_scene(Some(nudged(s, start)));
    }
    // Time counts from the moment the program begins.
    let launched = Instant::now();
    let mut begun = None;
    loop {
        if cancel() {
            return Ok(None);
        }
        if begun.is_none() && launched.elapsed() > Duration::from_secs(30) {
            return Err("The program did not start within 30 seconds.".into());
        }
        let now = begun.map_or(0., |b: Instant| b.elapsed().as_secs_f64());
        if begun.is_some() {
            while let Some((_, deed)) = due.next_if(|d| d.0 <= now) {
                act(&sim, deed, &mut hands);
            }
        }
        if now >= test.seconds {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok((at, Event::Started)) => begun = Some(at),
            Ok((_, Event::Frame(_))) if begun.is_none() => {}
            Ok((at, e)) => {
                let over = matches!(e, Event::Ended(_));
                judge.take(begun.map_or(0., |b| at.saturating_duration_since(b).as_secs_f64()), e);
                if over {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(Some(judge.finish()))
}

/// Does the work in small steps on one thread, for a page in a browser.
pub struct Alone {
    pub work: Work,
    orders: std::collections::VecDeque<Order>,
    now: Option<(Order, Run)>,
    found: Vec<(Order, Outcome)>,
    done: usize,
}

impl Alone {
    pub fn new(work: Work) -> Self {
        Self { work, orders: Default::default(), now: None, found: Vec::new(), done: 0 }
    }

    pub fn done(&self) -> usize {
        self.done
    }

    /// Goes on for about this long. Returns whether everything is done.
    pub fn go(&mut self, patience: Duration) -> Result<bool, String> {
        let from = crate::clock::Instant::now();
        while from.elapsed() < patience {
            if let Some((order, mut run)) = self.now.take() {
                if run.go(0.1) {
                    self.found.push((order, run.finish()));
                    self.done += 1;
                } else {
                    self.now = Some((order, run));
                }
                continue;
            }
            if self.orders.is_empty() {
                if !self.found.is_empty() {
                    self.work.take(std::mem::take(&mut self.found));
                }
                self.orders = self.work.next().into();
            }
            let Some(o) = self.orders.pop_front() else { return Ok(true) };
            let w = &self.work;
            self.now = Some((o, Run::new(&w.bench, &w.test(&o), o.start, w.goal(), &w.params, &w.tried[o.setting].values)?));
        }
        Ok(false)
    }
}

/// How many runs to do at once: half of the computer, which people go on using.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 8)
}

/// Does all the work that is left. `told` hears after each run how it goes. Stops early
/// when `cancel` says so, and then keeps only settings that were tried completely.
#[cfg(not(target_family = "wasm"))]
pub fn drive(work: &mut Work, threads: usize, cancel: &(dyn Fn() -> bool + Sync), told: &(dyn Fn(usize) + Sync)) -> Result<(), String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let done = AtomicUsize::new(work.done());
    // Programs in real time would take the processor from each other.
    let threads = if work.bench.quick() { threads.max(1) } else { 1 };
    loop {
        let orders = work.next();
        if orders.is_empty() || cancel() {
            return Ok(());
        }
        let next = AtomicUsize::new(0);
        let one = |o: &Order| -> Result<Option<Outcome>, String> {
            let test = &*work.test(o);
            let goal = work.goal();
            if let Code::Real(program) = &work.bench.code {
                return in_real_time(program.clone(), &work.bench, test, o.start, goal, cancel);
            }
            let mut run = Run::new(&work.bench, test, o.start, goal, &work.params, &work.tried[o.setting].values)?;
            while !run.go(1.) {
                if cancel() {
                    return Ok(None);
                }
            }
            Ok(Some(run.finish()))
        };
        let found = std::thread::scope(|s| {
            let hands: Vec<_> = (0..threads.min(orders.len())).map(|_| s.spawn(|| {
                let mut mine = Vec::new();
                while let Some(o) = orders.get(next.fetch_add(1, Ordering::SeqCst)) {
                    match one(o) {
                        Ok(Some(found)) => mine.push((*o, found)),
                        Ok(None) => break,
                        Err(e) => return Err(e),
                    }
                    told(done.fetch_add(1, Ordering::SeqCst) + 1);
                }
                Ok(mine)
            })).collect();
            hands.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("A run of the simulator failed.".into()))).collect::<Result<Vec<_>, _>>()
        })?;
        work.take(found.into_iter().flatten().collect());
        if cancel() {
            return Ok(());
        }
    }
}
