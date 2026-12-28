//! Runs a compiled sketch in simulated time.
//!
//! Each operation takes the sketch as long as it might on a chip, and functions of the
//! library take what is noted there. So a loop without end only uses up its step.

use super::Step;
use super::code::*;
use super::hw::Hardware;
use super::memory::{Crash, Memory};
use super::native::{self, Flow};
use super::types::Cell;
use crate::engine::Sensed;
use crate::i2c::Bus;
use crate::power::{Nap, Sleep};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Nanoseconds for one operation.
const PACE: i64 = 40;
/// How long a task runs when others want to.
const SLICE: i64 = 1_000_000;
/// For local variables that are in memory, in bytes. A chip has a little less for loop().
pub const STACK: u32 = 32 * 1024;
const TASK_STACK: u32 = 8 * 1024;
/// What all variables and the heap share.
const MEMORY: u32 = 360 * 1024;
const REGISTERS: usize = 32 * 1024;
const TASK_REGISTERS: usize = 8 * 1024;
const DEEPEST: usize = 2000;
const TASKS: usize = 20;
const MOST_INPUT: usize = 64 * 1024;
/// A line that never ends is shown in parts.
const LONGEST_LINE: usize = 16 * 1024;

pub enum Wait {
    No,
    Until(i64),
    /// For something typed.
    Input(i64),
    /// Until the circuit changes a pin.
    Edge { pin: usize, seen: i64, until: i64 },
    /// For the next step, because the circuit has not seen yet how a pin is set up.
    Readings,
}

/// Where `pulseIn` is.
pub struct Pulse {
    pub until: i64,
    pub phase: u8,
    pub rose: i64,
}

struct Frame {
    f: u32,
    pc: usize,
    base: usize,
    fp: u32,
}

/// What a task is besides its registers.
pub struct State {
    f: u32,
    pc: usize,
    base: usize,
    /// Its local variables in memory, and where those of its functions must end.
    fp: u32,
    limit: u32,
    /// What to free when it ends.
    block: u32,
    frames: Vec<Frame>,
    pub wait: Wait,
    pub critical: i32,
    /// The sketch's pointer to it, or zero for loop().
    pub handle: u32,
    pub over: bool,
    pub pulse: Option<Pulse>,
}

struct Task {
    regs: Vec<u64>,
    s: State,
}

impl Task {
    fn new(regs: usize, stack: u32, size: u32, handle: u32) -> Self {
        let s = State {
            f: 0, pc: 0, base: 0, fp: stack.next_multiple_of(8), limit: stack + size, block: 0, frames: Vec::new(), wait: Wait::No, critical: 0, handle, over: true, pulse: None,
        };
        Self { regs: vec![0; regs], s }
    }
}

pub struct Machine {
    pub program: Arc<Program>,
    pub mem: Memory,
    pub hw: Hardware,
    /// The first is for the handlers of interrupts, the second for setup() and loop().
    tasks: Vec<Task>,
    current: usize,
    /// While a handler runs.
    pub handling: bool,
    /// Simulated time, and how much of it the sketch's own clock leaves out.
    pub now: i64,
    lost: i64,
    /// What the function that was just called costs, in nanoseconds.
    pub debt: i64,
    /// The sketch stands still for the rest of the step.
    pub held: bool,
    pub restart: bool,
    /// The sleep that it is in, and why the last one ended: the number of the cause, and the pins.
    pub nap: Option<Nap>,
    pub woke: (u64, u64),
    pub input: VecDeque<u8>,
    text: Vec<u8>,
    written: i64,
    lines: Vec<String>,
    dice: u64,
    /// Whether the circuit has power yet.
    started: bool,
    ended: Option<String>,
    /// For the code of a part.
    pub port: Option<Box<super::part::Port>>,
}

/// So that two runs differ, as on a chip.
static RUNS: AtomicU64 = AtomicU64::new(1);

fn fresh(p: &Program) -> (Memory, Vec<Task>) {
    let used = p.image.len() as u32;
    let interrupts = 4 * 1024;
    let mem = Memory::new(&p.image, &p.open, STACK + interrupts, MEMORY.saturating_sub(used).max(48 * 1024));
    let stack = used.next_multiple_of(16);
    let handler = Task::new(TASK_REGISTERS, stack + STACK, interrupts, 0);
    let mut main = Task::new(REGISTERS, stack, STACK, 0);
    let code = &p.funcs[p.main as usize];
    (main.s.f, main.s.pc, main.s.over) = (p.main, code.entry as usize, false);
    (mem, vec![handler, main])
}

impl Machine {
    pub fn new(program: impl Into<Arc<Program>>) -> Self {
        let program = program.into();
        let (mem, tasks) = fresh(&program);
        let mut m = Self {
            program, mem, hw: Hardware::new(), tasks, current: 1, handling: false, now: 0, lost: 0, debt: 0, held: false, restart: false, nap: None, woke: (0, 0), input: VecDeque::new(),
            text: Vec::new(), written: 0, lines: Vec::new(), dice: 0, started: false, ended: None, port: None,
        };
        m.seed(RUNS.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        m
    }

    /// The sketch's clock.
    pub fn clock(&self) -> i64 {
        self.now - self.lost
    }
    pub fn seed(&mut self, s: u64) {
        self.dice = s;
    }
    /// Splitmix, which is short and good enough for games.
    pub fn dice(&mut self) -> u32 {
        self.dice = self.dice.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.dice;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ z >> 31) as u32
    }
    pub fn extras(&self, x: u32) -> &[bool] {
        self.program.extras.get(x as usize).map_or(&[], |e| e)
    }

    pub fn send(&mut self, line: &str) {
        if self.input.len() + line.len() < MOST_INPUT {
            self.input.extend(line.bytes().map(|c| if c == 1 || c == b'\n' { b' ' } else { c }));
            self.input.push_back(b'\n');
        }
    }
    pub fn print(&mut self, bytes: &[u8]) {
        self.text.extend(bytes.iter().filter(|c| !matches!(c, 1 | b'\r')));
        self.written = self.now;
        if self.text.len() > LONGEST_LINE {
            self.flush(true);
        }
    }
    /// Hands over whole lines, and the rest if it has waited for long enough.
    fn flush(&mut self, all: bool) {
        let whole = if all { self.text.len() } else { self.text.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1) };
        let rest = self.text.split_off(whole);
        let done = std::mem::replace(&mut self.text, rest);
        for line in done.split(|c| *c == b'\n').filter(|l| !l.is_empty()) {
            self.lines.push(crate::diagnostics::strip_ansi(&String::from_utf8_lossy(line)));
        }
    }

    // ---- Tasks ----

    /// Starts a function as the first of a task.
    fn begin(&mut self, ix: usize, f: u32, arg: u64) -> Result<(), Crash> {
        let id = f.wrapping_sub(FUNCTIONS);
        let code = self.program.funcs.get(id as usize).filter(|c| c.entry != u32::MAX).ok_or("it called a bad pointer to a function")?;
        let s = &mut self.tasks[ix].s;
        if s.fp + code.frame > s.limit || code.regs as usize > TASK_REGISTERS {
            return Err("a task or interrupt handler has too many local variables".into());
        }
        (s.f, s.pc, s.base, s.over, s.wait, s.critical, s.pulse) = (id, code.entry as usize, 0, false, Wait::No, 0, None);
        s.frames.clear();
        self.tasks[ix].regs[0] = arg;
        Ok(())
    }
    pub fn start_task(&mut self, f: u32, arg: u64, handle: u32) -> Result<bool, Crash> {
        // The place of the current task is empty while it runs.
        let current = self.current;
        let old = (2..self.tasks.len()).find(|i| *i != current && self.tasks[*i].s.over);
        if old.is_none() && self.tasks.len() >= TASKS {
            return Ok(false);
        }
        let Some(stack) = self.mem.allocate(TASK_STACK, 1) else { return Ok(false) };
        let mut task = Task::new(TASK_REGISTERS, stack, TASK_STACK, handle);
        task.s.block = stack;
        let ix = match old {
            Some(i) => {
                self.tasks[i] = task;
                i
            }
            None => {
                self.tasks.push(task);
                self.tasks.len() - 1
            }
        };
        self.begin(ix, f, arg)?;
        Ok(true)
    }
    /// Ends another task than the current one.
    pub fn end_task(&mut self, handle: u32) {
        let current = self.current;
        if let Some(i) = (1..self.tasks.len()).find(|i| *i != current && !self.tasks[*i].s.over && self.tasks[*i].s.handle == handle) {
            self.tasks[i].s.over = true;
            self.bury(i);
        }
    }
    fn bury(&mut self, ix: usize) {
        let block = std::mem::take(&mut self.tasks[ix].s.block);
        // It came from the heap, so this cannot fail.
        let _ = self.mem.free(block);
    }

    /// When a task can go on.
    fn wakes(&self, ix: usize) -> i64 {
        let s = &self.tasks[ix].s;
        match s.wait {
            _ if s.over => i64::MAX,
            Wait::No => self.now,
            Wait::Until(t) => t.max(self.now),
            Wait::Input(t) => if self.input.is_empty() { t.max(self.now) } else { self.now },
            Wait::Edge { pin, seen, until } => if self.hw.pins[pin].moved == seen { until.max(self.now) } else { self.now },
            Wait::Readings => i64::MAX,
        }
    }

    // ---- Steps ----

    pub fn advance(&mut self, dt: f64, sensed: &Sensed, bus: &mut Bus) -> Step {
        let start = self.now;
        let end = start + if dt > 0. { (dt.min(10.) * 1e9).round() as i64 } else { 0 };
        let pins = self.hw.shown();
        self.hw.changes.clear();
        self.hw.pixels.clear();
        self.hw.machines.clear();
        // The first step comes before the circuit has seen anything. A sketch that ran now
        // would find its displays without power and its sensors at zero.
        if !std::mem::replace(&mut self.started, true) && sensed.gpio.is_empty() {
            self.lost += end - start;
        } else if self.ended.is_none() {
            self.hw.take(sensed, start, end);
            for t in &mut self.tasks {
                if matches!(t.s.wait, Wait::Readings) {
                    t.s.wait = Wait::No;
                }
            }
            if let Err((task, why)) = self.live(end, bus) {
                self.flush(true);
                self.ended = Some(format!("The sketch crashed{}: {why}. A real board would restart here.", self.line(task)));
            }
        }
        self.now = end;
        self.flush(self.now - self.written > 1_000_000_000);
        Step {
            pins,
            changes: std::mem::take(&mut self.hw.changes),
            lines: std::mem::take(&mut self.lines),
            ended: self.ended.clone(),
            pixels: std::mem::take(&mut self.hw.pixels),
            machines: std::mem::take(&mut self.hw.machines),
            sleep: self.nap.as_ref().map_or(Sleep::Awake, Nap::sleep),
        }
    }

    /// Works, and sleeps in between.
    fn live(&mut self, end: i64, bus: &mut Bus) -> Result<(), (usize, Crash)> {
        loop {
            if let Some(nap) = &mut self.nap {
                let room = (end - self.now) as f64 / 1e9;
                let dt = nap.left().map_or(room, |l| l.min(room));
                let woke = nap.step(dt, |g| self.hw.pins[g as usize].read());
                self.now = (self.now + (dt * 1e9).round() as i64).min(end);
                let Some((cause, pins)) = woke else {
                    self.now = end;
                    self.hw.serve(end);
                    return Ok(());
                };
                let deep = self.nap.take().is_some_and(|n| n.deep);
                if deep {
                    let kept: Vec<Vec<u8>> = self.program.kept.iter().map(|(at, n)| self.mem.bytes(*at, *n).to_vec()).collect();
                    self.reboot(&format!("Simulated board woke up by {}.", cause.name()));
                    for ((at, n), bytes) in self.program.kept.iter().zip(kept) {
                        self.mem.bytes(*at, *n).copy_from_slice(&bytes);
                    }
                } else {
                    self.hw.wake(self.now);
                }
                self.woke = (cause as u64, pins);
            }
            self.work(end, bus)?;
            let Some(nap) = &self.nap else { return Ok(()) };
            self.hw.sleep(nap, self.now);
            if nap.deep {
                let story = nap.story();
                self.flush(true);
                self.lines.push(story);
            }
        }
    }
    pub fn doze(&mut self, seconds: f64) {
        if let Some(n) = &mut self.nap {
            n.slept += seconds;
            self.now += (seconds * 1e9) as i64;
        }
    }

    fn work(&mut self, end: i64, bus: &mut Bus) -> Result<(), (usize, Crash)> {
        while self.now < end {
            if self.nap.is_some() {
                return Ok(());
            }
            self.hw.serve(self.now);
            if std::mem::take(&mut self.restart) {
                self.reboot("Simulated board restarted.");
                self.woke = (0, 0);
            }
            if std::mem::take(&mut self.held) {
                self.lost += end - self.now;
                self.now = end;
                break;
            }
            let calm = self.tasks[self.current].s.critical == 0 || self.tasks[self.current].s.over;
            if !self.handling && self.hw.raised != 0 && calm {
                let pin = self.hw.raised.trailing_zeros() as usize;
                self.hw.raised &= !(1 << pin);
                if let Some((f, arg)) = self.hw.pins[pin].handler {
                    self.begin(0, f, u64::from(arg.unwrap_or(0))).map_err(|e| (self.current, e))?;
                    self.handling = true;
                    // The way into a handler takes a moment.
                    self.tasks[0].s.wait = Wait::Until(self.now + 2000);
                }
                continue;
            }
            // The current task goes on if it can, and then the one behind it.
            let count = self.tasks.len();
            let order = |i: usize| 1 + (self.current - 1 + i) % (count - 1);
            let ready = |m: &Self, i: usize| m.wakes(i) <= m.now;
            let next = if self.handling { Some(0).filter(|_| ready(self, 0)) } else { (0..count - 1).map(order).find(|i| ready(self, *i)) };
            let Some(ix) = next else {
                let wake = if self.handling { self.wakes(0) } else { (1..count).map(|i| self.wakes(i)).min().unwrap_or(i64::MAX) };
                self.now = wake.min(self.hw.next).clamp(self.now + 1, end);
                continue;
            };
            let mut until = end;
            if !self.handling {
                self.current = ix;
                if (1..count).any(|i| i != ix && ready(self, i)) && self.tasks[ix].s.critical == 0 {
                    until = until.min(self.now + SLICE);
                }
            }
            let sliced = until < end;
            self.run(ix, until, bus).map_err(|e| (ix, e))?;
            if self.tasks[ix].s.over {
                if ix == 0 {
                    self.handling = false;
                } else {
                    self.bury(ix);
                }
            }
            // Its time is over, or it waits.
            if ix > 0 && count > 2 && (sliced && self.now >= until || !ready(self, ix)) && self.tasks[ix].s.critical == 0 {
                self.current = 1 + ix % (count - 1);
            }
        }
        self.hw.serve(end);
        Ok(())
    }

    fn reboot(&mut self, why: &str) {
        self.flush(true);
        self.lines.push(why.into());
        (self.mem, self.tasks) = fresh(&self.program);
        self.hw.reset(self.now);
        (self.current, self.handling, self.held, self.lost) = (1, false, false, self.now);
        self.input.clear();
    }

    /// Runs for some simulated time, without a circuit. For the code of a part.
    pub fn turn(&mut self, span: i64, bus: &mut Bus) -> Result<(), (usize, Crash)> {
        for t in &mut self.tasks {
            if matches!(t.s.wait, Wait::Readings) {
                t.s.wait = Wait::No;
            }
        }
        let end = self.now + span;
        let r = self.work(end, bus);
        self.now = end;
        // Nobody looks at these.
        self.hw.changes.clear();
        self.hw.pixels.clear();
        self.hw.machines.clear();
        self.text.clear();
        self.lines.clear();
        r
    }
    /// The line that a task is at in one of the files.
    pub fn line_in(&self, ix: usize, file: u16) -> Option<u32> {
        let s = &self.tasks[ix].s;
        let mut at = std::iter::once(s.pc).chain(s.frames.iter().rev().map(|f| f.pc)).filter_map(|pc| self.program.places.get(pc.wrapping_sub(1)));
        at.find(|a| a.file == file && a.line != u32::MAX).map(|a| a.line)
    }

    /// The line of the sketch that a task is at, in its own code.
    fn line(&self, ix: usize) -> String {
        let p = &self.program;
        let s = &self.tasks[ix].s;
        let mut at = std::iter::once(s.pc).chain(s.frames.iter().rev().map(|f| f.pc)).filter_map(|pc| p.places.get(pc.wrapping_sub(1)));
        match at.find(|a| a.file < p.own && a.line != u32::MAX) {
            Some(a) if p.own > 1 => format!(" on line {} of {}", a.line + 1, p.files[a.file as usize]),
            Some(a) => format!(" on line {}", a.line + 1),
            None => String::new(),
        }
    }

    /// Runs one task until then, or until it waits.
    fn run(&mut self, ix: usize, until: i64, bus: &mut Bus) -> Result<(), Crash> {
        // Taken out, so that functions of the library can use everything else.
        let nothing = Task { regs: Vec::new(), s: State { frames: Vec::new(), over: false, pulse: None, wait: Wait::Readings, ..self.tasks[ix].s } };
        let mut task = std::mem::replace(&mut self.tasks[ix], nothing);
        task.s.wait = Wait::No;
        let r = self.execute(&mut task, until, bus);
        self.tasks[ix] = task;
        r
    }

    fn execute(&mut self, task: &mut Task, end: i64, bus: &mut Bus) -> Result<(), Crash> {
        let p = self.program.clone();
        let ops = &p.ops[..];
        let (regs, s) = (&mut task.regs[..], &mut task.s);
        let (mut pc, mut base, mut fp) = (s.pc, s.base, s.fp);
        // Time as operations that are left, since `from`.
        let mut from = self.now;
        let mut until = end.min(self.hw.next.max(self.now + 1));
        let left = |from: i64, until: i64| (until - from + PACE - 1).max(0) / PACE;
        let mut whole = left(from, until);
        let mut fuel = whole;
        macro_rules! r {
            ($i:expr) => {
                regs[base + $i as usize]
            };
        }
        // Where it is, for messages and for later.
        macro_rules! leave {
            ($r:expr) => {{
                (s.pc, s.base, s.fp) = (pc, base, fp);
                self.now = (from + (whole - fuel) * PACE).min(end);
                return $r;
            }};
        }
        macro_rules! check {
            ($r:expr) => {
                match $r {
                    Ok(v) => v,
                    Err(e) => leave!(Err(e.into())),
                }
            };
        }
        macro_rules! jump {
            ($yes:expr, $to:expr) => {
                if $yes {
                    pc = $to as usize;
                }
            };
        }
        loop {
            if fuel <= 0 {
                leave!(Ok(()));
            }
            fuel -= 1;
            let op = ops[pc];
            pc += 1;
            match op {
                Op::Int { d, v } => r!(d) = i64::from(v) as u64,
                Op::Wide { d, ix } => r!(d) = p.wide[ix as usize],
                Op::Move { d, a } => r!(d) = r!(a),
                Op::Calc(c, d, a, b) => r!(d) = calc(c, r!(a), r!(b)),
                Op::AddI { d, a, v } => r!(d) = i64::from((r!(a) as u32).wrapping_add(v as u32) as i32) as u64,
                Op::Conv(c, d, a) => r!(d) = conv(c, r!(a)),
                Op::MathF(m, d, a, b) => {
                    let (x, y) = (f32::from_bits(r!(a) as u32), f32::from_bits(r!(b) as u32));
                    r!(d) = u64::from((m.of(f64::from(x), f64::from(y)) as f32).to_bits());
                    fuel -= 4;
                }
                Op::MathD(m, d, a, b) => {
                    r!(d) = m.of(f64::from_bits(r!(a)), f64::from_bits(r!(b))).to_bits();
                    fuel -= 8;
                }
                Op::Divisor { a } => {
                    if r!(a) == 0 {
                        leave!(Err("it divided a whole number by zero".into()));
                    }
                }
                Op::Jump { to } => pc = to as usize,
                Op::IfTrue { a, to } => jump!(r!(a) != 0, to),
                Op::IfFalse { a, to } => jump!(r!(a) == 0, to),
                Op::IfEq { a, b, to } => jump!(r!(a) == r!(b), to),
                Op::IfNe { a, b, to } => jump!(r!(a) != r!(b), to),
                Op::IfLt { a, b, to } => jump!((r!(a) as i64) < r!(b) as i64, to),
                Op::IfLe { a, b, to } => jump!(r!(a) as i64 <= r!(b) as i64, to),
                Op::IfEqI { a, v, to } => jump!(r!(a) as i64 == i64::from(v), to),
                Op::IfNeI { a, v, to } => jump!(r!(a) as i64 != i64::from(v), to),
                Op::IfLtI { a, v, to } => jump!((r!(a) as i64) < i64::from(v), to),
                Op::IfGeI { a, v, to } => jump!(r!(a) as i64 >= i64::from(v), to),
                Op::Get { c, d, at } => r!(d) = self.mem.get(c, at),
                Op::Put { c, a, at } => self.mem.put(c, at, r!(a)),
                Op::GetF { c, d, off } => r!(d) = self.mem.get(c, fp + off),
                Op::PutF { c, a, off } => self.mem.put(c, fp + off, r!(a)),
                Op::Load { c, d, p, off } => r!(d) = check!(self.mem.load(c, (r!(p) as u32).wrapping_add(off as u32))),
                Op::Store { c, a, p, off } => check!(self.mem.store(c, (r!(p) as u32).wrapping_add(off as u32), r!(a))),
                Op::Local { d, off } => r!(d) = u64::from(fp + off),
                Op::Elem { d, p, i, size, n } => {
                    let i = r!(i);
                    if i >= u64::from(n) {
                        leave!(Err(outside(i, u32::from(n))));
                    }
                    r!(d) = u64::from((r!(p) as u32).wrapping_add(i as u32 * u32::from(size)));
                }
                Op::Bound { i, n } => {
                    let i = r!(i);
                    if i >= u64::from(n) {
                        leave!(Err(outside(i, n)));
                    }
                }
                Op::Shift { d, p, i, size } => r!(d) = u64::from((r!(p) as u32).wrapping_add((r!(i) as u32).wrapping_mul(size))),
                Op::Copy { to, from, n } => {
                    check!(self.mem.copy(r!(to) as u32, r!(from) as u32, n));
                    fuel -= i64::from(n / 32);
                }
                Op::Zero { p, n } => {
                    check!(self.mem.fill(r!(p) as u32, n, 0));
                    fuel -= i64::from(n / 32);
                }
                Op::Fence { off, n } => self.mem.fence(fp + off, u32::from(n), true),
                Op::Call { .. } | Op::CallPtr { .. } | Op::CallVirtual { .. } => {
                    let (f, at) = match op {
                        Op::Call { f, at } => (f, at),
                        Op::CallPtr { p, at } => {
                            let a = r!(p) as u32;
                            if a < FUNCTIONS {
                                leave!(Err(if a == 0 { "it called a function through a null pointer" } else { "it called something that is no function" }.into()));
                            }
                            (a - FUNCTIONS, at)
                        }
                        Op::CallVirtual { this, at, slot, off } => {
                            let class = check!(self.mem.load(Cell::U32, (r!(this) as u32).wrapping_add(u32::from(off)))) as usize;
                            let f = class.checked_sub(1).and_then(|c| p.tables.get(c)).and_then(|t| t.get(slot as usize));
                            (check!(f.copied().ok_or("it used an object that was never created")), at)
                        }
                        _ => (0, 0),
                    };
                    let code = check!(p.funcs.get(f as usize).filter(|c| c.entry != u32::MAX).ok_or("it called a function that has no body"));
                    let next = fp + p.funcs[s.f as usize].frame;
                    let first = base + at as usize;
                    if first + code.regs as usize > regs.len() || next + code.frame > s.limit || s.frames.len() >= DEEPEST {
                        leave!(Err("its functions call each other too deeply, which overflows the stack".into()));
                    }
                    s.frames.push(Frame { f: s.f, pc, base, fp });
                    (s.f, pc, base, fp) = (f, code.entry as usize, first, next);
                }
                Op::Return { a } => {
                    let v = r!(a);
                    let code = &p.funcs[s.f as usize];
                    if code.fences {
                        self.mem.fence(fp, code.frame, false);
                        fuel -= i64::from(code.frame / 64);
                    }
                    r!(0) = v;
                    match s.frames.pop() {
                        Some(f) => (s.f, pc, base, fp) = (f.f, f.pc, f.base, f.fp),
                        None => {
                            s.over = true;
                            leave!(Ok(()));
                        }
                    }
                }
                Op::Native { n, at, x } => {
                    self.now = (from + (whole - fuel) * PACE).min(end);
                    self.debt = 0;
                    let flow = check!(native::call(self, s, n, x, &mut regs[base + at as usize..], bus));
                    let debt = std::mem::take(&mut self.debt);
                    let begun = self.now;
                    match flow {
                        Flow::Next => {
                            // Something may happen sooner now than before.
                            from = begun + debt;
                            until = end.min(self.hw.next.max(begun + 1));
                            if from >= until {
                                // It takes longer than this step.
                                s.wait = Wait::Until(from);
                                (from, whole, fuel) = (begun.min(end), 0, 0);
                                leave!(Ok(()));
                            }
                            whole = left(from, until);
                            fuel = whole;
                        }
                        Flow::Stop | Flow::Again => {
                            if matches!(flow, Flow::Again) {
                                pc -= 1;
                            } else if matches!(s.wait, Wait::No) && debt > 0 {
                                s.wait = Wait::Until(begun + debt);
                            }
                            (from, whole, fuel) = (begun.min(end), 0, 0);
                            leave!(Ok(()));
                        }
                    }
                }
            }
        }
    }
}

#[cold]
fn outside(i: u64, n: u32) -> Crash {
    format!("it used element {} of an array that has only {n}, from 0 to {}", i as i64, n.saturating_sub(1))
}
