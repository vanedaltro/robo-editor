//! The session with a program of the simulator, over the Debug Adapter Protocol.
//!
//! Solder starts the program itself, because the circuit talks to it through its input and
//! output, and the debugger attaches to it before the sketch begins. When the simulated
//! board restarts, that is a new program and needs a new debugger.

use super::simulated::{Dialect, Plan};
use super::{ANSWER, Breakpoint, CURSOR, Command, Event, Frame, Input, PARTS, Rule, Snapshot, Thread, Variable, descendants, end_processes, guard, said, short};
use crate::diagnostics::strip_ansi;
use crate::sim::tether::{Handle, Program};
use crate::toolchain::read_lines;
use serde_json::{Value as Json, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

/// The name of the threads that belong to the simulator. See `name` in `runtime.cpp`.
const INTERNAL: &str = "solder-runtime";
/// Tells the sketch's clock that the program stood still. The next one who asks for the time
/// leaves that out. The simulator's own code has no debug information, hence the cast.
const HALTED: &str = "*(int *)&solderHalted = 1";
/// The simulator calls this when a pin changes that `solderWatched` has a bit for. See `runtime.cpp`.
const CHANGED: &str = "solderPinWatched";
/// Steps that Solder adds to one of the user's. More means that something is wrong.
const MOST: u32 = 60;

/// Reads one message. Anything that is not part of one is skipped.
pub(super) fn receive(from: &mut impl BufRead) -> Option<Json> {
    loop {
        let mut line = Vec::new();
        if from.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        let line = String::from_utf8_lossy(&line);
        let Some(length) = line.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")) else { continue };
        let length: usize = length.1.trim().parse().ok()?;
        loop {
            let mut rest = Vec::new();
            if from.read_until(b'\n', &mut rest).ok()? == 0 {
                return None;
            }
            if rest.trim_ascii().is_empty() {
                break;
            }
        }
        let mut body = Vec::new();
        from.take(length as u64).read_to_end(&mut body).ok()?;
        match serde_json::from_slice(&body) {
            Ok(m) => return Some(m),
            Err(_) => continue,
        }
    }
}

pub(super) fn send(to: &mut impl Write, message: &Json) -> std::io::Result<()> {
    let text = message.to_string();
    write!(to, "Content-Length: {}\r\n\r\n{text}", text.len())?;
    to.flush()
}

fn text<'a>(v: &'a Json, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn list<'a>(v: &'a Json, key: &str) -> &'a [Json] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

/// A running debug adapter.
struct Adapter {
    child: Child,
    guard: Option<Child>,
    stdin: ChildStdin,
}

/// A step of the user's, until it arrives.
#[derive(Clone)]
struct Goal {
    /// `next`, `stepIn` or `stepOut`.
    how: &'static str,
    thread: u32,
    /// The user's functions on the call stack at the start, and the line in the last of them.
    depth: usize,
    line: Option<u32>,
    /// The last move was only the way back from a place that is not the user's.
    returning: bool,
    moves: u32,
}

pub(super) struct Worker {
    plan: Plan,
    inputs: Sender<Input>,
    rx: Receiver<Input>,
    hurry: Arc<AtomicBool>,
    tether: Handle,
    on_event: Box<dyn Fn(Event) + Send>,
    /// The project as the compiler wrote it down.
    real: PathBuf,
    adapter: Option<Adapter>,
    /// Counts the adapters, so that the last words of an old one are not mistaken.
    number: u32,
    sequence: u64,
    queue: VecDeque<Command>,
    /// The request to attach, until it is answered.
    attaching: Option<u64>,
    attached: Option<Result<(), String>>,
    initialized: bool,
    /// Ready was reported, and a start without breakpoints stopped in setup().
    greeted: bool,
    running: bool,
    /// A short pause of our own, which the user should not see.
    quiet: bool,
    /// The user asked for a pause.
    asked: bool,
    stopped: Option<Json>,
    goal: Option<Goal>,
    /// The function that has a breakpoint of our own.
    aim: Option<&'static str>,
    stopping: bool,
    /// The program has ended or must.
    leaving: bool,
    /// The adapter has ended.
    gone: bool,
    /// The simulation is over.
    over: bool,
    trouble: Option<String>,
    wanted: Vec<Breakpoint>,
    /// The files that have breakpoints in the program.
    sources: Vec<PathBuf>,
    /// The line of each breakpoint in the program, which edits do not move.
    placed: HashMap<u64, u32>,
    /// The adapter's numbers for breakpoints, and whether they are in place.
    known: HashMap<u64, (u64, bool)>,
    watches: Vec<String>,
    /// Values whose parts are shown.
    open: Vec<String>,
    /// The pins that stop the program when they change.
    pins: crate::board::PinSet,
    /// The program may still watch pins above 63.
    far: bool,
    snapshot: Snapshot,
    /// The whole call stack, of which the snapshot shows a part, and the adapter's number for
    /// each frame.
    all: Vec<Frame>,
    frames: Vec<u64>,
    /// It has crashed and cannot go on.
    fallen: bool,
}

impl Worker {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plan: &Plan, inputs: Sender<Input>, rx: Receiver<Input>, hurry: Arc<AtomicBool>, tether: Handle,
        wanted: Vec<Breakpoint>, watches: Vec<String>, on_event: Box<dyn Fn(Event) + Send>,
    ) -> Self {
        // Windows has another spelling for full paths, which compilers do not use.
        let real = crate::disk::canonicalize(&plan.root).unwrap_or_else(|_| plan.root.clone());
        Self {
            plan: plan.clone(), inputs, rx, hurry, tether, on_event, real, adapter: None, number: 0, sequence: 0, queue: VecDeque::new(),
            attaching: None, attached: None, initialized: false, greeted: false, running: false, quiet: false, asked: false, stopped: None,
            goal: None, aim: None, stopping: false, leaving: false, gone: false, over: false, trouble: None, wanted, sources: Vec::new(), placed: HashMap::new(),
            known: HashMap::new(), watches, open: Vec::new(), pins: 0, far: false, snapshot: Snapshot::default(), all: Vec::new(), frames: Vec::new(), fallen: false,
        }
    }

    pub fn run(mut self) {
        let mut reason = None;
        while !self.stopping && !self.over && reason.is_none() {
            match self.rx.recv() {
                Ok(Input::Program(Program::Started(pid))) => {
                    reason = self.debug(pid).err();
                    self.close();
                    self.tether.released();
                }
                Ok(Input::Command(c)) => self.idle(c),
                Ok(i) => drop(self.take(i)),
                Err(_) => break,
            }
        }
        self.tether.end();
        self.emit(Event::Ended(reason.filter(|_| !self.stopping && !self.over)));
    }

    /// A command while there is no program.
    fn idle(&mut self, command: Command) {
        match command {
            Command::Breakpoints(b) => self.wanted = b,
            Command::Watch(w) => self.watches = w,
            Command::Open(o) => self.open = o,
            Command::Pins(p) => self.pins = p,
            Command::Evaluate(e) => self.emit(Event::Value((e, Err("The program does not run.".into())))),
            _ => {}
        }
    }

    fn done(&self) -> bool {
        self.gone || self.stopping || self.leaving || self.over
    }

    fn emit(&self, event: Event) {
        (self.on_event)(event);
    }

    // ---- Talking to the adapter ----

    /// Handles one input. Returns an answer, if that is what came.
    fn take(&mut self, input: Input) -> Option<Json> {
        match input {
            Input::Adapter(n, message) if n == self.number => match message {
                None => self.gone = true,
                Some(m) => match text(&m, "type") {
                    "event" => self.note(text(&m, "event"), &m["body"]),
                    "response" if self.attaching.is_some() && m["request_seq"].as_u64() == self.attaching => {
                        self.attaching = None;
                        self.attached = Some(outcome(&m).map(|_| ()));
                    }
                    "response" => return Some(m),
                    _ => {}
                },
            },
            Input::Error(l) => self.log(&l),
            Input::Command(c) => self.queue.push_back(c),
            Input::Stop => self.stopping = true,
            Input::Program(Program::Leaving) => self.leaving = true,
            Input::Program(Program::Over) => self.over = true,
            _ => {}
        }
        None
    }

    fn pump(&mut self, wait: Duration) -> Option<Json> {
        let input = self.rx.recv_timeout(wait).ok()?;
        self.take(input)
    }

    fn note(&mut self, event: &str, body: &Json) {
        match event {
            "initialized" => self.initialized = true,
            "stopped" => {
                // LLDB sends one for each thread that has something to say about the same stop.
                let known = match &self.stopped {
                    Some(s) => weight(s),
                    None if self.running => 0,
                    None => TOLD,
                };
                self.running = false;
                if weight(body) >= known {
                    self.stopped = Some(body.clone());
                }
            }
            "exited" | "terminated" => self.leaving = true,
            "output" if text(body, "category") != "telemetry" => text(body, "output").lines().for_each(|l| self.log(l)),
            "breakpoint" => {
                let b = &body["breakpoint"];
                if let Some(id) = b["id"].as_u64().and_then(|n| Some(self.known.get(&n)?.0)) {
                    self.placed_at(id, b);
                }
            }
            _ => {}
        }
    }

    fn log(&mut self, line: &str) {
        let line = strip_ansi(line);
        let line = line.trim_end();
        // LLDB greets with advice on a console that Solder does not have.
        if line.trim().is_empty() || line.contains("debug console") {
            return;
        }
        if line.contains("rror:") {
            self.trouble = Some(line.trim().into());
        }
        self.emit(Event::Output(line.into()));
    }

    fn request(&mut self, command: &str, arguments: Json) -> Result<u64, String> {
        self.sequence += 1;
        let message = json!({"seq": self.sequence, "type": "request", "command": command, "arguments": arguments});
        let adapter = self.adapter.as_mut().ok_or("The debugger has ended.")?;
        send(&mut adapter.stdin, &message).map_err(|_| "The debugger has ended.")?;
        Ok(self.sequence)
    }

    fn call(&mut self, command: &str, arguments: Json) -> Result<Json, String> {
        let sent = self.request(command, arguments)?;
        let end = Instant::now() + ANSWER;
        while !self.gone && !self.hurry.load(Ordering::SeqCst) {
            if Instant::now() > end {
                return Err("The debugger did not answer in time. If this goes on, stop and debug again.".into());
            }
            // Short waits, so that a hurried end is noticed.
            if let Some(m) = self.pump(Duration::from_millis(100)).filter(|m| m["request_seq"].as_u64() == Some(sent)) {
                return outcome(&m);
            }
        }
        Err("The debugger has ended.".into())
    }

    fn wait_for_stop(&mut self, wait: Duration) -> bool {
        let end = Instant::now() + wait;
        while self.running && !self.done() && Instant::now() < end {
            self.pump(Duration::from_millis(50));
        }
        !self.running
    }

    // ---- One program ----

    /// Debugs one program until it ends. Fails when the debugger does.
    fn debug(&mut self, pid: u32) -> Result<(), String> {
        (self.initialized, self.attached, self.gone, self.leaving, self.running) = (false, None, false, false, true);
        (self.stopped, self.goal, self.aim, self.trouble, self.fallen) = (None, None, None, None, false);
        self.known.clear();
        self.start().map_err(|e| format!("Could not start the debugger: {e}"))?;
        self.connect(pid).map_err(|e| match self.trouble.take().filter(|t| self.gone && !e.contains(t)) {
            Some(t) => format!("{e} {t}"),
            None => e,
        })?;
        while !self.done() {
            if !self.running && self.stopped.as_ref().is_some_and(|s| weight(s) < TOLD) {
                // What matters more comes before the next answer.
                let _ = self.call("threads", json!({}));
            }
            if !self.running && let Some(stop) = self.stopped.take() {
                self.report(&stop);
            } else if let Some(c) = self.queue.pop_front() {
                self.handle(c);
            } else {
                self.pump(Duration::from_secs(3600));
            }
        }
        // An adapter says that the program has ended before it goes.
        if self.gone && !self.leaving && !self.stopping {
            let detail = self.trouble.take().map(|t| format!(" {t}")).unwrap_or_default();
            return Err(format!("The debugger ended by itself.{detail}"));
        }
        Ok(())
    }

    fn start(&mut self) -> std::io::Result<()> {
        let mut cmd = crate::toolchain::command(&self.plan.adapter.program);
        cmd.args(&self.plan.adapter.args).current_dir(&self.plan.root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd.spawn()?;
        self.number += 1;
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, tx_err, number) = (self.inputs.clone(), self.inputs.clone(), self.number);
        std::thread::spawn(move || {
            let mut out = BufReader::new(out);
            while let Some(m) = receive(&mut out) {
                let _ = tx.send(Input::Adapter(number, Some(m)));
            }
            let _ = tx.send(Input::Adapter(number, None));
        });
        std::thread::spawn(move || read_lines(err, |l| drop(tx_err.send(Input::Error(l)))));
        self.adapter = Some(Adapter { guard: guard(child.id()), stdin: child.stdin.take().unwrap(), child });
        Ok(())
    }

    /// Attaches to the program, sets the breakpoints and lets the simulation begin.
    fn connect(&mut self, pid: u32) -> Result<(), String> {
        self.call("initialize", json!({
            "clientID": "solder", "clientName": "Solder", "adapterID": "solder", "pathFormat": "path",
            "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true,
        }))?;
        let program = self.plan.program.to_string_lossy().into_owned();
        self.attaching = Some(self.request("attach", json!({
            "pid": pid, "program": program, "stopOnEntry": true, "enableAutoVariableSummaries": true,
        }))?);
        // Without an end to the wait: macOS may be asking for the password.
        while !self.initialized && !matches!(self.attached, Some(Err(_))) && !self.done() {
            self.pump(Duration::from_secs(1));
        }
        self.refused()?;
        if self.done() {
            return Ok(());
        }
        self.place_breakpoints(true);
        let first = !self.greeted;
        // Who waits for a pin does not want to stop at the start.
        self.aim_at(if first && self.pins == 0 && !self.known.values().any(|k| k.1) { Some("setup") } else { None });
        self.call("configurationDone", json!({})).or_else(|e| if self.done() { Ok(Json::Null) } else { Err(e) })?;
        while self.attached.is_none() && !self.done() {
            self.pump(Duration::from_secs(1));
        }
        self.refused()?;
        if self.done() {
            return Ok(());
        }
        // Attaching stops the program. It waits for the circuit now, not yet for the user.
        self.running = self.stopped.is_none();
        if self.wait_for_stop(Duration::from_secs(1)) || self.plan.dialect == Dialect::Gdb {
            let thread = self.stopped.take().and_then(|s| s["threadId"].as_u64());
            let thread = thread.or_else(|| self.call("threads", json!({})).ok()?["threads"][0]["id"].as_u64()).unwrap_or(1);
            if self.pins != 0 {
                self.tell_pins();
            }
            let _ = self.call("continue", json!({"threadId": thread}));
            self.running = true;
        }
        for (id, _) in self.known.values().filter(|k| !k.1).copied().collect::<Vec<_>>() {
            self.refuse(id);
        }
        if first {
            self.greeted = true;
            self.emit(Event::Ready);
        }
        self.emit(Event::Running);
        self.tether.go();
        Ok(())
    }

    fn refused(&mut self) -> Result<(), String> {
        match &self.attached {
            Some(Err(e)) if !self.done() || self.gone => Err(explained(e)),
            _ if self.gone && !self.stopping && !self.leaving => Err("The debugger could not start.".into()),
            _ => Ok(()),
        }
    }

    /// Ends the program, then the debugger and everything it started.
    fn close(&mut self) {
        self.queue.retain(|c| matches!(c, Command::Breakpoints(_) | Command::Watch(_) | Command::Open(_) | Command::Pins(_)));
        for c in std::mem::take(&mut self.queue) {
            self.idle(c);
        }
        let Some(mut adapter) = self.adapter.take() else { return };
        // Looked up now, because a server that outlives the adapter has no parent left to find it by.
        let started = descendants(adapter.child.id());
        if !self.gone {
            self.sequence += 1;
            let goodbye = json!({"seq": self.sequence, "type": "request", "command": "disconnect", "arguments": {"terminateDebuggee": true}});
            let _ = send(&mut adapter.stdin, &goodbye);
            let end = Instant::now() + Duration::from_millis(if self.hurry.load(Ordering::SeqCst) { 700 } else { 4000 });
            while !self.gone && Instant::now() < end {
                // Some stay after the answer until their input ends.
                if self.pump(Duration::from_millis(50)).is_some_and(|m| m["request_seq"].as_u64() == Some(self.sequence)) {
                    break;
                }
            }
        }
        if let Some(mut g) = adapter.guard.take() {
            let _ = g.kill();
            let _ = g.wait();
        }
        end_processes(&mut adapter.child, started);
        self.gone = true;
    }

    // ---- Breakpoints ----

    /// Sends the breakpoints of each file. At the `start` some may be found only once the
    /// program is there.
    fn place_breakpoints(&mut self, start: bool) {
        // Files whose last breakpoint is gone need to hear that too.
        let mut files = std::mem::take(&mut self.sources);
        files.extend(self.wanted.iter().map(|b| b.path.clone()));
        files.sort();
        files.dedup();
        self.sources = self.wanted.iter().map(|b| b.path.clone()).collect();
        self.placed.retain(|id, _| self.wanted.iter().any(|b| b.id == *id));
        for file in files {
            let of_file: Vec<Breakpoint> = self.wanted.iter().filter(|b| b.path == file).cloned().collect();
            let fresh: Vec<u64> = of_file.iter().map(|b| b.id).filter(|id| start || !self.placed.contains_key(id)).collect();
            let lines: Vec<u32> = of_file.iter().map(|b| *self.placed.entry(b.id).or_insert(b.line)).collect();
            let known = |id: &u64| of_file.iter().any(|b| b.id == *id);
            self.known.retain(|_, k| !known(&k.0) && self.wanted.iter().any(|b| b.id == k.0));
            let path = self.within(&file).map_or(file.clone(), |p| self.real.join(p));
            let answer = self.call("setBreakpoints", json!({
                "source": {"path": path, "name": path.file_name().unwrap_or_default().to_string_lossy()},
                "breakpoints": of_file.iter().zip(&lines).map(|(b, l)| self.asked_for(b, *l)).collect::<Vec<_>>(),
                "sourceModified": false,
            }));
            match answer {
                Ok(body) => {
                    for (ix, (b, found)) in of_file.iter().zip(list(&body, "breakpoints")).enumerate() {
                        let number = found["id"].as_u64().unwrap_or(u64::MAX - ix as u64);
                        self.known.insert(number, (b.id, found["verified"] == true));
                        if !fresh.contains(&b.id) {
                            continue;
                        }
                        if found["verified"] == true {
                            self.placed_at(b.id, found);
                        } else if !start {
                            self.refuse_for(b.id, text(found, "message"));
                        }
                    }
                }
                Err(e) if !self.done() => self.emit(Event::Error(e)),
                Err(_) => {}
            }
        }
    }

    fn placed_at(&mut self, id: u64, found: &Json) {
        if found["verified"] != true {
            return;
        }
        let Some(line) = found["line"].as_u64().or_else(|| Some(*self.placed.get(&id)? as u64 + 1)) else { return };
        for k in self.known.values_mut().filter(|k| k.0 == id) {
            k.1 = true;
        }
        if id != CURSOR {
            self.emit(Event::Breakpoint { id, line: Ok((line as u32).saturating_sub(1)) });
        }
    }

    /// A breakpoint for the adapter.
    fn asked_for(&self, b: &Breakpoint, line: u32) -> Json {
        let mut out = json!({"line": line + 1});
        if !b.rule.when.is_empty() {
            out["condition"] = b.rule.when.clone().into();
        }
        if b.rule.from > 1 {
            // GDB takes it as how often to pass, LLDB as the time to stop.
            let n = if self.plan.dialect == Dialect::Gdb { b.rule.from - 1 } else { b.rule.from };
            out["hitCondition"] = n.to_string().into();
        }
        out
    }

    /// Like [`Self::refuse`], when it can be the condition that is wrong.
    fn refuse_for(&mut self, id: u64, message: &str) {
        let Some(b) = self.wanted.iter().find(|b| b.id == id && !b.rule.when.is_empty()) else { return self.refuse(id) };
        if message.is_empty() || message.contains("No line") || message.contains("No source") || message.contains("pending") {
            return self.refuse(id);
        }
        let why = format!("The condition \"{}\" does not work: {}", b.rule.when, complaint(message));
        self.emit(Event::Breakpoint { id, line: Err(why) });
    }

    fn refuse(&mut self, id: u64) {
        let Some(b) = self.wanted.iter().find(|b| b.id == id) else { return };
        let file = self.within(&b.path).unwrap_or(b.path.clone());
        let why = format!("No code runs at {}:{}. Choose a line with a statement that is part of the build.", file.display(), b.line + 1);
        self.emit(if id == CURSOR { Event::Error(why) } else { Event::Breakpoint { id, line: Err(why) } });
    }

    /// Stops at the next call of this function, or no longer.
    fn aim_at(&mut self, function: impl Into<Option<&'static str>>) {
        self.aim = function.into();
        let pins = (self.pins != 0).then_some(CHANGED);
        let breakpoints: Vec<Json> = self.aim.into_iter().chain(pins).map(|f| json!({"name": f})).collect();
        let _ = self.call("setFunctionBreakpoints", json!({"breakpoints": breakpoints}));
    }

    /// Tells the stopped program which pins matter.
    fn tell_pins(&mut self) {
        let frame = self.frames.first().copied();
        let (low, high) = (self.pins as u64, (self.pins >> 64) as u64);
        let mut sets = vec![format!("*(unsigned long long *)&solderWatched = {low}ull")];
        if high != 0 || self.far {
            sets.push(format!("*((unsigned long long *)&solderWatched + 1) = {high}ull"));
        }
        self.far = high != 0;
        for set in sets {
            if let Err(e) = self.call("evaluate", json!({"expression": set, "context": "watch", "frameId": frame})) {
                self.emit(Event::Error(e));
            }
        }
    }

    /// Runs `work` while the program is stopped, then lets it go on.
    fn while_halted(&mut self, work: impl FnOnce(&mut Self)) {
        if !self.running {
            return work(self);
        }
        self.quiet = true;
        let done = self.interrupt();
        work(self);
        self.quiet = false;
        match done {
            // It may have reached a breakpoint just before; that stop counts.
            Ok(()) if self.stopped.as_ref().is_some_and(is_pause) => {
                self.stopped = None;
                self.go("continue", self.snapshot.thread);
            }
            Ok(()) => {}
            Err(e) => self.emit(Event::Error(e)),
        }
    }

    /// The path inside the project.
    fn within(&self, path: &Path) -> Option<PathBuf> {
        path.strip_prefix(&self.plan.root).or_else(|_| path.strip_prefix(&self.real)).ok().map(Into::into)
    }

    // ---- Running ----

    fn go(&mut self, command: &str, thread: u32) {
        // Nobody else could tell the sketch how long it stood still.
        let frame = self.frames.first().copied();
        let _ = self.call("evaluate", json!({"expression": HALTED, "context": "watch", "frameId": frame}));
        // Before the answer, which can come after the next stop.
        self.running = true;
        self.stopped = None;
        if let Err(e) = self.call(command, json!({"threadId": thread})) {
            self.running = false;
            self.goal = None;
            if !self.done() {
                self.emit(Event::Error(explained(&e)));
            }
        }
    }

    fn interrupt(&mut self) -> Result<(), String> {
        if !self.running {
            return Ok(());
        }
        let thread = match self.snapshot.thread {
            0 => self.call("threads", json!({}))?["threads"][0]["id"].as_u64().unwrap_or(1) as u32,
            t => t,
        };
        self.call("pause", json!({"threadId": thread}))?;
        if self.wait_for_stop(Duration::from_secs(5)) { Ok(()) } else { Err("The program does not react to a pause. Stop and debug again.".into()) }
    }

    fn handle(&mut self, command: Command) {
        let thread = self.snapshot.thread;
        match command {
            Command::Breakpoints(wanted) => {
                self.wanted.retain(|b| b.id == CURSOR);
                self.wanted.extend(wanted);
                let known = self.wanted.iter().all(|b| self.placed.contains_key(&b.id));
                if known && self.placed.len() == self.wanted.len() {
                    return;
                }
                // LLDB does this by itself.
                let pause = self.running && self.plan.dialect == Dialect::Gdb;
                if !pause {
                    return self.place_breakpoints(false);
                }
                self.while_halted(|w| w.place_breakpoints(false));
            }
            Command::Pins(pins) => {
                if self.pins != pins {
                    self.pins = pins;
                    self.while_halted(|w| {
                        w.aim_at(w.aim);
                        w.tell_pins();
                    });
                }
            }
            Command::Open(open) => {
                self.open = open;
                if !self.running {
                    self.look(thread, Some(self.snapshot.frame));
                }
            }
            Command::Watch(watches) => {
                self.watches = watches;
                if !self.running {
                    self.look(thread, Some(self.snapshot.frame));
                }
            }
            Command::Pause => {
                self.asked = self.running;
                if let Err(e) = self.interrupt() {
                    self.asked = false;
                    self.emit(Event::Error(e));
                }
            }
            Command::Evaluate(e) => {
                let value = if self.running { Err("Pause the program to read values.".into()) } else { self.evaluate(&e, self.snapshot.frame) };
                self.emit(Event::Value((e, value)));
            }
            // Pressed just before the program went on. There is nothing to step from.
            _ if self.running => {}
            Command::Select { thread, frame } => self.look(thread, Some(frame)),
            _ if self.fallen => {
                // The simulation then says why. Going on would only repeat the same fault.
                self.leaving = true;
            }
            Command::Set { name, value } => {
                match self.evaluate(&format!("{name} = {value}"), self.snapshot.frame) {
                    Ok(_) => self.look(thread, Some(self.snapshot.frame)),
                    Err(e) => self.emit(Event::Error(e)),
                }
            }
            Command::RunTo { path, line } => {
                self.wanted.push(Breakpoint { id: CURSOR, path, line, rule: Rule::default() });
                self.place_breakpoints(false);
                if !self.known.values().any(|k| *k == (CURSOR, true)) {
                    return self.forget_cursor();
                }
                self.go("continue", thread);
                if self.running {
                    self.emit(Event::Running);
                }
            }
            Command::Continue => {
                self.go("continue", thread);
                if self.running {
                    self.emit(Event::Running);
                }
            }
            Command::StepOver => self.step("next"),
            Command::StepInto => self.step("stepIn"),
            Command::StepOut => self.step("stepOut"),
        }
    }

    fn forget_cursor(&mut self) {
        if self.wanted.iter().any(|b| b.id == CURSOR) {
            self.wanted.retain(|b| b.id != CURSOR);
            self.place_breakpoints(false);
        }
    }

    // ---- Steps ----

    /// Begins a step of the user's. It may take several of the debugger's, because the
    /// program can be in the simulator's code, or get there at the end of a function.
    fn step(&mut self, how: &'static str) {
        let own: Vec<&Frame> = self.all.iter().filter(|f| f.path.is_some()).collect();
        let below = own.iter().filter(|f| f.level >= self.snapshot.frame).count();
        if how == "stepOut" && below <= 1 {
            return self.emit(Event::Error("This is the outermost function, so there is nothing to step out to.".into()));
        }
        let depth = if how == "stepOut" { below - 1 } else { own.len() };
        let line = own.first().and_then(|f| f.line);
        let inside = self.all.first().is_some_and(|f| f.path.is_none());
        self.goal = Some(Goal { how, thread: self.snapshot.thread, depth, line, returning: false, moves: 0 });
        self.emit(Event::Running);
        if inside {
            self.back();
        } else {
            self.go(how, self.snapshot.thread);
        }
    }

    /// Leaves code that is not the user's.
    fn back(&mut self) {
        let Some(goal) = &mut self.goal else { return };
        goal.returning = true;
        let thread = goal.thread;
        if self.all.iter().any(|f| f.path.is_some()) {
            return self.go("stepOut", thread);
        }
        // The function was called by the simulator, so the next one of the user's is loop().
        self.goal = None;
        self.aim_at("loop");
        self.go("continue", thread);
    }

    /// Whether the user's step goes on after this stop.
    fn goes_on(&mut self, stop: &Json) -> bool {
        let thread = stop["threadId"].as_u64().map_or(self.snapshot.thread, |t| t as u32);
        let Some(goal) = self.goal.as_mut().filter(|g| g.thread == thread && text(stop, "reason") == "step") else {
            self.goal = None;
            return false;
        };
        goal.moves += 1;
        if goal.moves > MOST {
            self.goal = None;
            return false;
        }
        let goal = goal.clone();
        self.all = self.stack(thread, 200).unwrap_or_default();
        let own: Vec<&Frame> = self.all.iter().filter(|f| f.path.is_some()).collect();
        if self.all.first().is_none_or(|f| f.path.is_none()) {
            self.back();
        } else if goal.how == "stepOut" && own.len() > goal.depth {
            self.go("stepOut", thread);
        } else if goal.how != "stepOut" && goal.returning && own.len() == goal.depth && own[0].line == goal.line {
            // Back in the middle of the line, whose rest is still to come.
            if let Some(g) = &mut self.goal {
                g.returning = false;
            }
            self.go(goal.how, thread);
        } else {
            self.goal = None;
            return false;
        }
        true
    }

    fn report(&mut self, stop: &Json) {
        let step = self.goal.as_ref().map(|g| g.how);
        if self.goes_on(stop) || self.done() {
            return;
        }
        let asked = std::mem::take(&mut self.asked);
        let thread = stop["threadId"].as_u64().map_or(self.snapshot.thread, |t| t as u32);
        // Attaching, or a pause of our own that came late.
        if is_pause(stop) && !asked && step.is_none() {
            return self.go("continue", thread);
        }
        let mut reason: Option<String> = None;
        let numbers: Vec<u64> = list(stop, "hitBreakpointIds").iter().filter_map(Json::as_u64).collect();
        let hit: Vec<u64> = numbers.iter().filter_map(|n| Some(self.known.get(n)?.0)).collect();
        let rules: Vec<Rule> = self.wanted.iter().filter(|b| hit.contains(&b.id)).map(|b| b.rule.clone()).collect();
        // Those that only write something, unless another one stops here too.
        if !rules.is_empty() && rules.iter().all(|r| !r.say.is_empty()) {
            self.all = self.stack(thread, 1).unwrap_or_default();
            for rule in &rules {
                let said = said(rule, |e| self.evaluate(e, 0));
                self.emit(Event::Output(said));
            }
            if step.is_none() {
                return self.go("continue", thread);
            }
            reason = Some("Stepped.".into());
        }
        if hit.contains(&CURSOR) && hit.len() == 1 {
            reason = Some("Stopped at the cursor.".into());
        }
        if self.pins != 0 && text(stop, "reason").contains("breakpoint") && hit.is_empty() {
            self.all = self.stack(thread, 1).unwrap_or_default();
            if self.all.first().is_some_and(|f| f.function.split('(').next() == Some(CHANGED)) {
                let mut read = |name: &str| self.evaluate(&format!("*(int *)&{name}"), 0).unwrap_or_default();
                let (pin, level) = (read("solderPin"), read("solderLevel"));
                reason = Some(format!("GPIO{pin} changed to {level}."));
            }
        }
        if reason.is_none() && let Some(function) = self.aim && text(stop, "reason").contains("breakpoint") {
            let top = self.stack(thread, 1).unwrap_or_default();
            let here = top.first().is_some_and(|f| f.function.split('(').next() == Some(function));
            let users = list(stop, "hitBreakpointIds").iter().filter_map(Json::as_u64).any(|n| self.known.contains_key(&n));
            if !here && !users {
                // A function of the same name in a class.
                return self.go("continue", thread);
            }
            reason = (!users).then(|| if function == "setup" { "Stopped at the start." } else { "Stepped." }.into());
        }
        if self.aim.is_some() {
            self.aim_at(None);
        }
        self.forget_cursor();
        let crash = crash(stop);
        if let Some(why) = &crash {
            self.tether.crashed(format!("The sketch crashed: {why}. A real board would restart here."));
        }
        self.fallen = crash.is_some();
        self.snapshot.reason = match (reason, crash) {
            (Some(r), _) => r,
            (_, Some(why)) => format!("The program crashed: {why}. Continue ends the simulation."),
            _ => reason_of(stop, asked, step),
        };
        self.look(thread, None);
        self.tether.stopped();
    }

    // ---- Looking ----

    /// The call stack. Only functions of the user's have a path.
    fn stack(&mut self, thread: u32, levels: u32) -> Result<Vec<Frame>, String> {
        let body = self.call("stackTrace", json!({"threadId": thread, "startFrame": 0, "levels": levels}))?;
        let found = list(&body, "stackFrames");
        self.frames = found.iter().map(|f| f["id"].as_u64().unwrap_or(0)).collect();
        Ok(found.iter().enumerate().map(|(level, f)| {
            let path = self.within(Path::new(text(&f["source"], "path"))).filter(|p| !p.starts_with(".solder") && !p.starts_with(".pio"));
            Frame {
                level: level as u32,
                function: text(f, "name").into(),
                line: path.as_ref().and_then(|_| f["line"].as_u64()).map(|l| (l as u32).saturating_sub(1)),
                path: path.map(|p| self.plan.root.join(p)),
            }
        }).collect())
    }

    /// Reads tasks, stack and values. Without a `frame` it picks the innermost one in the
    /// user's own code.
    fn look(&mut self, thread: u32, frame: Option<u32>) {
        let threads = self.call("threads", json!({})).unwrap_or_default();
        let ids: Vec<(u32, String)> = list(&threads, "threads").iter()
            .filter(|t| !text(t, "name").contains(INTERNAL))
            .filter_map(|t| Some((t["id"].as_u64()? as u32, text(t, "name").to_string()))).collect();
        self.snapshot.threads.clear();
        let mut stacks = HashMap::new();
        for (id, name) in ids {
            let all = self.stack(id, 200).unwrap_or_default();
            let function = all.iter().find(|f| f.path.is_some()).map(|f| f.function.clone()).unwrap_or_default();
            self.snapshot.threads.push(Thread { id, name, function });
            stacks.insert(id, (all, std::mem::take(&mut self.frames)));
        }
        // A pause can find any thread, so choose one that says something.
        let busy = |id: &u32| stacks.get(id).is_some_and(|s| s.0.iter().any(|f| f.path.is_some()));
        let thread = if frame.is_some() || busy(&thread) {
            thread
        } else {
            let mut all = self.snapshot.threads.iter().map(|t| t.id);
            Some(self.snapshot.thread).filter(busy).or_else(|| all.clone().find(busy)).or_else(|| all.find(|t| *t == thread))
                .or(self.snapshot.threads.first().map(|t| t.id)).unwrap_or(thread)
        };
        (self.all, self.frames) = stacks.remove(&thread).unwrap_or_default();
        self.snapshot.thread = thread;
        self.snapshot.frames = shown(&self.all);
        let own = self.all.iter().find(|f| f.path.is_some()).map(|f| f.level);
        self.snapshot.frame = frame.filter(|n| self.snapshot.frames.iter().any(|f| f.level == *n)).or(own).unwrap_or(0);
        self.snapshot.deep.clear();
        self.snapshot.locals = if own.is_some() { self.locals(self.snapshot.frame) } else { Vec::new() };
        self.snapshot.inside = self.open.clone().into_iter().map(|path| {
            let parts = self.parts(&path, self.snapshot.frame);
            (path, parts)
        }).collect();
        self.snapshot.watches = self.watches.clone().into_iter().map(|w| {
            let value = self.evaluate(&w, self.snapshot.frame);
            (w, value)
        }).collect();
        if !self.done() {
            self.emit(Event::Stopped(Box::new(self.snapshot.clone())));
        }
    }

    fn locals(&mut self, frame: u32) -> Vec<(String, String)> {
        let Some(id) = self.frames.get(frame as usize).copied() else { return Vec::new() };
        let scopes = self.call("scopes", json!({"frameId": id})).unwrap_or_default();
        let wanted = |s: &&Json| {
            let kind = [text(s, "presentationHint").to_lowercase(), text(s, "name").to_lowercase()];
            kind.iter().any(|k| k.starts_with("arg") || k.starts_with("local"))
        };
        let scopes: Vec<u64> = list(&scopes, "scopes").iter().filter(wanted).filter_map(|s| s["variablesReference"].as_u64()).filter(|r| *r > 0).collect();
        let mut out = Vec::new();
        for reference in scopes {
            for v in self.variables(reference, 100) {
                let value = self.value(text(&v, "value"), &v);
                if v["variablesReference"].as_u64().is_some_and(|r| r > 0) {
                    self.snapshot.deep.push(text(&v, "name").into());
                }
                out.push((text(&v, "name").to_string(), value));
            }
        }
        out
    }

    /// The parts of a structure or an array.
    fn parts(&mut self, path: &str, frame: u32) -> Vec<Variable> {
        let frame = self.frames.get(frame as usize).copied();
        let Ok(body) = self.call("evaluate", json!({"expression": path, "context": "watch", "frameId": frame})) else { return Vec::new() };
        let Some(reference) = body["variablesReference"].as_u64().filter(|r| *r > 0) else { return Vec::new() };
        self.variables(reference, PARTS).iter().map(|v| {
            let name = text(v, "name").to_string();
            let own = text(v, "evaluateName");
            let index = name.trim_matches(['[', ']']);
            let path = match () {
                _ if !own.is_empty() => own.into(),
                _ if !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) => format!("{path}[{index}]"),
                // What a pointer points at.
                _ if name.starts_with('*') => format!("*({path})"),
                _ => format!("({path}).{name}"),
            };
            Variable { path, value: self.value(text(v, "value"), v), more: v["variablesReference"].as_u64().is_some_and(|r| r > 0), name }
        }).collect()
    }

    fn variables(&mut self, reference: u64, most: usize) -> Vec<Json> {
        let body = self.call("variables", json!({"variablesReference": reference})).unwrap_or_default();
        list(&body, "variables").iter().take(most).cloned().collect()
    }

    /// A value as text. Where the debugger only says that there is more, this looks one level in.
    fn value(&mut self, value: &str, of: &Json) -> String {
        let reference = of["variablesReference"].as_u64().unwrap_or(0);
        if reference == 0 || !(value.is_empty() || value == "{...}" || value.contains(" @ 0x")) {
            return short(value);
        }
        let parts: Vec<String> = self.variables(reference, 9).iter().enumerate().map(|(ix, v)| match text(v, "value") {
            _ if ix == 8 => "...".into(),
            "" => format!("{}: {{...}}", text(v, "name")),
            value => format!("{}: {value}", text(v, "name")),
        }).collect();
        short(&format!("{{{}}}", parts.join(", ")))
    }

    fn evaluate(&mut self, expression: &str, frame: u32) -> Result<String, String> {
        let frame = self.frames.get(frame as usize).copied();
        let body = self.call("evaluate", json!({"expression": expression, "context": "watch", "frameId": frame}))?;
        Ok(self.value(text(&body, "result"), &body))
    }
}

fn outcome(answer: &Json) -> Result<Json, String> {
    if answer["success"] == true {
        return Ok(answer["body"].clone());
    }
    let format = text(&answer["body"]["error"], "format");
    Err(complaint(if format.is_empty() { text(answer, "message") } else { format }))
}

/// The one line that matters in what a debugger complains, without the place in the expression.
fn complaint(message: &str) -> String {
    let line = message.lines().find_map(|l| Some(l.split_once("error: ")?.1)).or(message.lines().find(|l| !l.trim().is_empty()));
    let line = line.unwrap_or("The debugger refused the command.").trim();
    let line = line.strip_prefix("<user expression ").and_then(|l| l.split_once(": ")).map_or(line, |(_, l)| l);
    line.into()
}

/// The user's functions, and the one that the innermost of them has called.
fn shown(all: &[Frame]) -> Vec<Frame> {
    match all.iter().position(|f| f.path.is_some()) {
        Some(first) => all.iter().filter(|f| f.path.is_some() || f.level as usize + 1 == first).cloned().collect(),
        None => all.to_vec(),
    }
}

/// Whether the program stopped only because it was told to, or because of the debugger.
fn is_pause(stop: &Json) -> bool {
    match text(stop, "reason") {
        "breakpoint" | "function breakpoint" | "data breakpoint" | "instruction breakpoint" | "step" | "goto" => false,
        _ => crash(stop).is_none(),
    }
}

/// The weight of a stop in the thread that the debugger looks at.
const TOLD: u8 = 2;

/// Which of several messages about one stop counts. A crash always does. LLDB on Linux also
/// leaves its own trap signal in threads that only slept.
fn weight(stop: &Json) -> u8 {
    let trap = ["description", "text"].iter().any(|k| text(stop, k).contains("SIGTRAP"));
    match (crash(stop).is_some(), stop["preserveFocusHint"] == true) {
        (true, _) if !trap => 3,
        (_, false) => TOLD,
        (false, true) => 1,
        (true, true) => 0,
    }
}

/// Why the program cannot go on, if so.
fn crash(stop: &Json) -> Option<&'static str> {
    const FAULTS: &[(&[&str], &str)] = &[
        (&["EXC_BAD_ACCESS", "SIGSEGV", "SIGBUS", "Segmentation fault", "Bus error"], "it used a bad pointer or an array index out of range"),
        (&["EXC_ARITHMETIC", "SIGFPE", "Arithmetic exception"], "it divided an integer by zero"),
        (&["SIGABRT", "Aborted"], "it aborted, often from an uncaught exception or a double free"),
        (&["EXC_BAD_INSTRUCTION", "EXC_BREAKPOINT", "SIGILL", "SIGTRAP", "Illegal instruction"], "it reached code that must never run, such as the end of a function without its return"),
    ];
    if text(stop, "reason").contains("breakpoint") {
        return None;
    }
    let said = ["description", "text"].map(|k| text(stop, k));
    FAULTS.iter().find(|(words, _)| words.iter().any(|w| said.iter().any(|s| s.contains(w)))).map(|f| f.1)
}

fn reason_of(stop: &Json, asked: bool, step: Option<&str>) -> String {
    match text(stop, "reason") {
        r if r.contains("breakpoint") => "Stopped at a breakpoint.",
        "step" if step == Some("stepOut") => "Stepped out.",
        "step" => "Stepped.",
        _ if asked || step.is_none() => "Paused.",
        _ => "Stepped.",
    }.into()
}

/// Adds what to do about a refusal.
fn explained(message: &str) -> String {
    const HINTS: &[(&[&str], &str)] = &[
        (&["Not allowed to attach", "attach failed", "not allowed", "Developer mode"], "macOS did not allow the debugger. Allow it once in a terminal with: sudo DevToolsSecurity -enable, then debug again."),
        (&["ptrace", "Operation not permitted"], "The system does not allow the debugger. On Linux, see /proc/sys/kernel/yama/ptrace_scope; in a container, allow ptrace."),
    ];
    let hint = HINTS.iter().find(|(words, _)| words.iter().any(|w| message.contains(w)));
    hint.map_or(message.into(), |(_, h)| format!("{message} {h}"))
}

#[cfg(all(test, unix))]
mod tests;
