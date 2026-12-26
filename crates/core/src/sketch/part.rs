//! Runs the code inside a part of one's own, which may come from a stranger.
//!
//! It is C++ like a sketch, and never compiled for this computer: also the desktop app runs it
//! in the interpreter, which has no files, no network and no clock. It sees the volts at its
//! part and some numbers by name, and can change those that are its own. What it takes too
//! long for goes on in the next step, so it cannot stop the simulation.

use super::code::Program;
use super::native::{Flow, Native};
use super::vm::{Machine, State, Wait};
use super::{Problem, compile_with};
use crate::clock::Instant;
use crate::i2c::Bus;
use std::collections::VecDeque;
use std::fmt::Write;
use std::sync::Arc;

/// Simulated nanoseconds for one call, which are some 60 000 operations.
const TURN: i64 = 2_500_000;
/// Messages that wait for code that is too slow for them.
const MOST_WAITING: usize = 8;
/// Bytes of the code.
const MOST_TEXT: usize = 32 * 1024;
/// Bytes of one I2C message.
const LONGEST: usize = 256;

/// Checked and ready to run.
pub struct Script {
    program: Arc<Program>,
    text: String,
    nodes: Vec<String>,
}
impl PartialEq for Script {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.nodes == other.nodes
    }
}
impl std::fmt::Debug for Script {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Script({} bytes)", self.text.len())
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Start,
    Step(f64),
    Received(Vec<u8>),
    /// How many bytes, and which of the requests it is.
    Requested(usize, u64),
}

/// What the running code and Solder hand to each other.
#[derive(Default)]
pub struct Port {
    nodes: Vec<String>,
    volts: Vec<f64>,
    numbers: Vec<f64>,
    waiting: VecDeque<Event>,
    busy: Option<Event>,
    answer: Option<Vec<u8>>,
    /// The request that somebody waits for.
    wanted: u64,
    /// The numbers as the code got them.
    given: Vec<f64>,
}

/// The code of one part on the breadboard.
pub struct Running {
    machine: Machine,
    /// The interpreter wants one. Nothing is on it.
    bus: Box<Bus>,
    /// Why it stopped, and in which line of the code, counted from 0.
    pub ended: Option<(String, Option<u32>)>,
    /// For how many steps in a row it has not got done in time.
    late: u32,
    /// How often it kept this computer busy for far too long.
    long: u32,
}

/// Whether the code has a function of this name. A comment may fool it, and then the compiler
/// says what is missing.
pub fn has(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && text[i + name.len()..].trim_start().starts_with('(')
    })
}

impl Script {
    /// `numbers` are the names of everything in [`Running::numbers`], and `nodes` those of the
    /// volts. A mistake comes with its line, counted from 0, if it is in the text.
    pub fn new(text: &str, numbers: &[String], nodes: &[String]) -> Result<Self, (Option<u32>, String)> {
        if text.len() > MOST_TEXT {
            return Err((None, format!("the code is longer than {} KB", MOST_TEXT / 1024)));
        }
        #[cfg(target_family = "wasm")]
        return Self::compile(text, numbers, nodes);
        // On a thread of its own. The compiler goes down as deep as the code is nested, and
        // within the limits for that, this is enough wherever a part is read.
        #[cfg(not(target_family = "wasm"))]
        std::thread::scope(|s| {
            let work = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, || Self::compile(text, numbers, nodes));
            work.ok().and_then(|w| w.join().ok()).unwrap_or_else(|| Err((None, "this code could not be understood".into())))
        })
    }

    fn compile(text: &str, numbers: &[String], nodes: &[String]) -> Result<Self, (Option<u32>, String)> {
        let mut before = format!(
            "{}\n[[part_volts]] double V(const char *leg);\ninline double V(const char *a, const char *b) {{ return V(a) - V(b); }}\n\
             [[part_next]] int solder_next();\n[[part_get]] double solder_get(int i);\n[[part_set]] void solder_set(int i, double x);\n\
             [[part_take]] int solder_take(uint8_t *data, int most);\n[[part_give]] void solder_give(const uint8_t *data, int count);\n\
             [[part_done]] void solder_done();\n[[part_span]] double solder_span();\nuint8_t solder_data[256];\n", super::LIBRARY[0].1);
        let (mut load, mut store) = (String::new(), String::new());
        for (i, n) in numbers.iter().enumerate() {
            let _ = writeln!(before, "double {n};");
            let _ = writeln!(load, "{n} = solder_get({i});");
            let _ = writeln!(store, "solder_set({i}, {n});");
        }
        let call = |name: &str, line: &'static str| if has(text, name) { line } else { "" };
        let after = format!(
            "void solder_load() {{ {load} }}\nvoid solder_store() {{ {store} }}\nvoid setup() {{}}\nvoid loop() {{\nint what = solder_next();\nsolder_load();\n\
             if (what == 1) {{ {} }}\nif (what == 2) {{ {} }}\nif (what == 3) {{ {} }}\nif (what == 4) {{ {} }}\nsolder_store();\nsolder_done();\n}}\n",
            call("start", "start();"), call("step", "step(solder_span());"), call("received", "int n = solder_take(solder_data, 256); received(solder_data, n);"),
            call("requested", "solder_give(solder_data, requested(solder_data, solder_take(solder_data, 256)));"));
        let named = |n: &str, t: &str| (n.to_string(), t.to_string());
        let program = compile_with(&[named("part.cpp", text), named("after.cpp", &after)], "SOLDER_PART 1\n", &[named("part.h", &before)]).map_err(|all| {
            let p: &Problem = all.iter().find(|p| p.file == "part.cpp").unwrap_or(&all[0]);
            let words = p.message.replace(super::NOT_HERE, "").replace("the browser demo", "the code of a part").replace("This sketch", "This code");
            let words = words.trim().trim_end_matches('.').to_string();
            if p.file == "part.cpp" { (Some(p.line), words) } else { (None, format!("{words}. Its functions are void start(), void step(double seconds), void received(const uint8_t *data, int count) and int requested(uint8_t *data, int most)")) }
        })?;
        Ok(Self { program: Arc::new(program), text: text.into(), nodes: nodes.to_vec() })
    }
}

impl Running {
    pub fn new(s: &Script) -> Self {
        let mut machine = Machine::new(s.program.clone());
        machine.port = Some(Box::new(Port { nodes: s.nodes.clone(), waiting: [Event::Start].into(), ..Default::default() }));
        let board = &crate::board::BOARDS[0];
        Self { machine, bus: Box::new(Bus::new(&crate::circuit::Circuit { parts: Vec::new(), ..crate::circuit::Circuit::new(board) }, board)), ended: None, late: 0, long: 0 }
    }

    fn port(&mut self) -> &mut Port {
        self.machine.port.get_or_insert_default()
    }

    /// Lets it work on what waits, with these numbers, and takes back what it made of them.
    fn work(&mut self, numbers: &mut Vec<f64>) {
        if self.ended.is_some() {
            return;
        }
        self.port().numbers.clone_from(numbers);
        let since = Instant::now();
        if let Err((task, why)) = self.machine.turn(TURN, &mut self.bus) {
            self.ended = Some((why, self.machine.line_in(task, 0)));
        }
        // Its operations are counted, so this is only for what nobody thought of.
        self.long += (since.elapsed().as_secs_f64() > 0.5) as u32;
        if self.long > 2 && self.ended.is_none() {
            self.ended = Some(("it keeps this computer busy for too long".into(), self.machine.line_in(1, 0)));
        }
        numbers.clone_from(&self.port().numbers);
    }

    pub fn step(&mut self, seconds: f64, volts: &[f64], numbers: &mut Vec<f64>) {
        let port = self.port();
        port.volts.clear();
        port.volts.extend(volts);
        // Those that it was too slow for count as one longer step.
        let late = port.waiting.iter_mut().find_map(|e| if let Event::Step(s) = e { Some(s) } else { None });
        match late {
            Some(s) => *s = (*s + seconds).min(1.),
            None => port.waiting.push_back(Event::Step(seconds)),
        }
        self.work(numbers);
        self.late = if self.port().waiting.is_empty() { 0 } else { self.late + 1 };
    }

    /// It falls behind. A moment is nothing to tell, such as for tables that it makes at the start.
    pub fn slow(&self) -> bool {
        self.late > 10
    }

    pub fn received(&mut self, data: &[u8], numbers: &mut Vec<f64>) {
        let port = self.port();
        if port.waiting.len() < MOST_WAITING {
            port.waiting.push_back(Event::Received(data[..data.len().min(LONGEST)].to_vec()));
        }
        self.work(numbers);
    }

    /// Nothing if it has no answer, or none in time.
    pub fn requested(&mut self, want: usize, numbers: &mut Vec<f64>) -> Option<Vec<u8>> {
        let port = self.port();
        port.answer = None;
        port.wanted += 1;
        let request = Event::Requested(want, port.wanted);
        port.waiting.push_back(request);
        self.work(numbers);
        let port = self.port();
        port.waiting.retain(|e| !matches!(e, Event::Requested(..)));
        port.answer.take().filter(|a| !a.is_empty())
    }
}

/// The functions that only code in a part has.
pub fn call(v: &mut Machine, t: &mut State, n: Native, a: &mut [u64]) -> Result<Flow, String> {
    let Some(mut port) = v.port.take() else { return Err("only the code of a part can do this".into()) };
    let r = with(v, t, n, a, &mut port);
    v.port = Some(port);
    r
}

fn with(v: &mut Machine, t: &mut State, n: Native, a: &mut [u64], port: &mut Port) -> Result<Flow, String> {
    match n {
        Native::part_next => {
            let Some(e) = port.waiting.pop_front() else {
                t.wait = Wait::Readings;
                return Ok(Flow::Again);
            };
            a[0] = match e {
                Event::Start => 1,
                Event::Step(_) => 2,
                Event::Received(_) => 3,
                Event::Requested(..) => 4,
            };
            port.busy = Some(e);
        }
        Native::part_done => port.busy = None,
        Native::part_span => a[0] = if let Some(Event::Step(s)) = port.busy { s } else { 0. }.to_bits(),
        Native::part_volts => {
            let name = String::from_utf8_lossy(v.mem.text(a[0] as u32)?).into_owned();
            let i = port.nodes.iter().position(|n| *n == name).ok_or_else(|| format!("there is no leg {}", name.chars().take(20).collect::<String>()))?;
            a[0] = port.volts.get(i).copied().unwrap_or(0.).to_bits();
        }
        Native::part_get => {
            let i = a[0] as usize;
            let x = port.numbers.get(i).copied().unwrap_or(0.);
            port.given.resize(port.numbers.len(), 0.);
            if let Some(g) = port.given.get_mut(i) {
                *g = x;
            }
            a[0] = x.to_bits();
        }
        Native::part_set => {
            let x = f64::from_bits(a[1]);
            // Only what it changed. The sketch may have written the others since.
            let same = port.given.get(a[0] as usize).is_some_and(|g| g.to_bits() == a[1]);
            if let Some(to) = port.numbers.get_mut(a[0] as usize).filter(|_| !same) {
                *to = if x.is_finite() { x.clamp(-1e12, 1e12) } else { 0. };
            }
        }
        Native::part_take => {
            let (at, most) = (a[0] as u32, (a[1] as i64).clamp(0, LONGEST as i64) as usize);
            a[0] = match &port.busy {
                Some(Event::Received(data)) => {
                    let n = data.len().min(most);
                    v.mem.write(at, &data[..n])?;
                    n
                }
                Some(Event::Requested(want, _)) => (*want).min(most),
                _ => 0,
            } as u64;
        }
        Native::part_give => {
            let count = (a[1] as i64).clamp(0, LONGEST as i64) as u32;
            // One that comes too late is not for the next request.
            if !matches!(port.busy, Some(Event::Requested(_, n)) if n == port.wanted) {
                return Ok(Flow::Next);
            }
            port.answer = Some(if count == 0 { Vec::new() } else { v.mem.read(a[0] as u32, count)?.to_vec() });
        }
        _ => {}
    }
    Ok(Flow::Next)
}
