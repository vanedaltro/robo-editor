//! Step debugging, on a real board or in the simulator.
//!
//! On a board, [`plan`] works out how to debug a project with GDB, which PlatformIO starts
//! and connects. In the simulator, [`simulated::plan`] does it with a debugger for this
//! computer. Either way a [`Session`] runs the debugger.

mod dap;
pub mod mi;
mod plan;
pub mod simulated;

pub use plan::{BUILTIN, PROBES, Plan, Probe, Unavailable, hardware_breakpoints, plan, plan_with, remember_probe};

use crate::diagnostics::strip_ansi;
use crate::sim::Tether;
use crate::sim::tether::Program;
use crate::toolchain::{Step, kill_tree, read_lines};
use mi::{Kind, Record, Value, quote};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Breakpoint {
    /// Stays the same while edits move the line, so a running session knows
    /// that it already has this one.
    pub id: u64,
    pub path: PathBuf,
    /// Zero-based.
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Continue,
    Pause,
    /// To the next line, running calls without stopping in them.
    StepOver,
    StepInto,
    StepOut,
    /// All the breakpoints there should be. The program pauses briefly if it runs.
    Breakpoints(Vec<Breakpoint>),
    /// Shows another thread or another function on the call stack.
    Select { thread: u32, frame: u32 },
    /// Expressions to work out at every stop.
    Watch(Vec<String>),
    Evaluate(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub level: u32,
    pub function: String,
    pub path: Option<PathBuf>,
    /// Zero-based.
    pub line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub id: u32,
    /// The FreeRTOS task, when the debug server knows it.
    pub name: String,
    pub function: String,
}

/// An expression with its value, or why it has none.
pub type Watched = (String, Result<String, String>);

/// The program at a stop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub reason: String,
    pub threads: Vec<Thread>,
    pub thread: u32,
    pub frames: Vec<Frame>,
    /// The level of the frame that `locals` and `watches` belong to.
    pub frame: u32,
    /// Arguments first.
    pub locals: Vec<(String, String)>,
    pub watches: Vec<Watched>,
}

impl Snapshot {
    pub fn selected(&self) -> Option<&Frame> {
        self.frames.iter().find(|f| f.level == self.frame)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A line from the debugger, the debug server or the build.
    Output(String),
    /// The board holds the program and answers.
    Ready,
    Running,
    /// Also sent again when another frame, thread or watch was asked for.
    Stopped(Box<Snapshot>),
    /// Where a breakpoint really is, zero-based, or why it could not be set.
    Breakpoint { id: u64, line: Result<u32, String> },
    Value(Watched),
    /// A command failed. The session goes on.
    Error(String),
    /// The session is over, with the reason if nobody asked for it.
    Ended(Option<String>),
}

enum Input {
    Line(String),
    Error(String),
    Command(Command),
    Stop,
    Gone,
    /// From the debug adapter with this number. `None` when it has ended.
    Adapter(u32, Option<serde_json::Value>),
    /// From the simulation.
    Program(Program),
}

/// A running debugger. Dropping it ends the debugger and waits until the probe is free.
pub struct Session {
    inputs: Sender<Input>,
    hurry: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    /// Starts `debugger`, normally [`Plan::debugger`], in the project folder.
    pub fn start(
        debugger: &Step,
        root: &Path,
        breakpoints: Vec<Breakpoint>,
        watches: Vec<String>,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start_with(&[], debugger, root, breakpoints, watches, on_event)
    }

    /// Like [`Session::start`], with more variables in the debugger's environment.
    /// PlatformIO builds again if they differ from those of the build.
    pub fn start_with(
        more: &[(String, String)],
        debugger: &Step,
        root: &Path,
        breakpoints: Vec<Breakpoint>,
        watches: Vec<String>,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> std::io::Result<Self> {
        let mut cmd = crate::toolchain::command(&debugger.program);
        cmd.args(&debugger.args)
            .envs(more.iter().map(|(k, v)| (k, v)))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PYTHONUNBUFFERED", "1");
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd.spawn()?;
        let (inputs, rx) = channel();
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, tx_err) = (inputs.clone(), inputs.clone());
        std::thread::spawn(move || {
            read_lines(out, |l| drop(tx.send(Input::Line(l))));
            let _ = tx.send(Input::Gone);
        });
        std::thread::spawn(move || read_lines(err, |l| drop(tx_err.send(Input::Error(l)))));
        let hurry = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            guard: guard(child.id()),
            stdin: child.stdin.take().unwrap(),
            child,
            rx,
            hurry: hurry.clone(),
            on_event: Box::new(on_event),
            root: crate::disk::canonicalize(root).unwrap_or_else(|_| root.into()),
            token: 0,
            line: String::new(),
            queue: VecDeque::new(),
            phase: Phase::Connecting,
            running: false,
            quiet: false,
            stopped: None,
            stopping: false,
            gone: false,
            writing: false,
            trouble: None,
            hint: None,
            wanted: breakpoints,
            placed: HashMap::new(),
            watches,
            snapshot: Snapshot::default(),
        };
        let thread = std::thread::spawn(move || worker.run());
        Ok(Self { inputs, hurry, thread: Some(thread) })
    }

    /// Debugs programs that a simulation runs: the one that gets the tether. The
    /// simulation and the session end together.
    pub fn simulated(
        plan: &simulated::Plan,
        breakpoints: Vec<Breakpoint>,
        watches: Vec<String>,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> (Self, Tether) {
        let (inputs, rx) = channel();
        let hurry = Arc::new(AtomicBool::new(false));
        let tell = inputs.clone();
        let (tether, handle) = Tether::new(move |p| drop(tell.send(Input::Program(p))));
        let worker = dap::Worker::new(plan, inputs.clone(), rx, hurry.clone(), handle, breakpoints, watches, Box::new(on_event));
        let thread = std::thread::spawn(move || worker.run());
        (Self { inputs, hurry, thread: Some(thread) }, tether)
    }

    pub fn send(&self, command: Command) {
        let _ = self.inputs.send(Input::Command(command));
    }

    /// Asks for the end and returns at once. [`Event::Ended`] follows.
    pub fn stop(&self) {
        let _ = self.inputs.send(Input::Stop);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.hurry.store(true, Ordering::SeqCst);
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Connecting,
    /// PlatformIO's start script has finished.
    Ready,
}

struct Worker {
    child: Child,
    /// Ends the debugger if Solder is killed. It must go before `child` is reaped.
    guard: Option<Child>,
    stdin: ChildStdin,
    rx: Receiver<Input>,
    hurry: Arc<AtomicBool>,
    on_event: Box<dyn Fn(Event) + Send>,
    root: PathBuf,
    token: u64,
    /// Console text that has not ended its line yet.
    line: String,
    /// Commands that arrived while GDB was busy with another.
    queue: VecDeque<Command>,
    phase: Phase,
    running: bool,
    /// A short pause of our own, which the user should not see.
    quiet: bool,
    /// The last stop, until it is reported.
    stopped: Option<Value>,
    stopping: bool,
    gone: bool,
    /// The program is being written to flash.
    writing: bool,
    /// The last error line and what to do about it, for when the debugger gives up.
    trouble: Option<String>,
    hint: Option<&'static str>,
    wanted: Vec<Breakpoint>,
    /// GDB's number for each breakpoint, or `None` if it refused it.
    placed: HashMap<u64, Option<String>>,
    watches: Vec<String>,
    snapshot: Snapshot,
}

const READY: &str = "PlatformIO: Initialization completed";
const ANSWER: Duration = Duration::from_secs(15);

impl Worker {
    fn run(mut self) {
        while self.phase == Phase::Connecting && !self.over() {
            self.pump(Duration::from_secs(3600));
        }
        if !self.over() {
            self.begin();
        }
        while !self.over() {
            if !self.running && let Some(stop) = self.stopped.take() {
                self.report(&stop);
            } else if let Some(c) = self.queue.pop_front() {
                self.handle(c);
            } else {
                self.pump(Duration::from_secs(3600));
            }
        }
        let reason = self.finish();
        (self.on_event)(Event::Ended(reason));
    }

    fn over(&self) -> bool {
        self.gone || self.stopping
    }

    fn emit(&self, event: Event) {
        (self.on_event)(event);
    }

    // ---- Talking to GDB ----

    /// Handles one input. Returns the answer to a command, if that is what came.
    fn pump(&mut self, wait: Duration) -> Option<Record> {
        match self.rx.recv_timeout(wait) {
            Ok(Input::Line(l)) => {
                let mut answer = None;
                for r in mi::parse(&l) {
                    match r {
                        Record::Result { token: Some(0), ref class, ref data } if class == "error" => {
                            let text = data.text("msg").unwrap_or("The debugger refused a command.");
                            self.emit(Event::Error(explained(text)));
                        }
                        Record::Result { .. } => answer = Some(r),
                        r => self.note(r),
                    }
                }
                return answer;
            }
            Ok(Input::Error(l)) => self.log(&l),
            Ok(Input::Command(c)) => self.queue.push_back(c),
            Ok(Input::Stop) => self.stopping = true,
            Ok(Input::Gone) => self.gone = true,
            // Only for simulated programs.
            Ok(Input::Adapter(..) | Input::Program(_)) | Err(_) => {}
        }
        None
    }

    fn note(&mut self, record: Record) {
        match record {
            Record::Async { kind: Kind::Exec, class, data } => match class.as_str() {
                "running" => self.set_running(),
                "stopped" => {
                    self.running = false;
                    self.stopped = Some(data);
                }
                _ => {}
            },
            Record::Stream(text) => {
                self.line += &text;
                while let Some(end) = self.line.find('\n') {
                    let line: String = self.line.drain(..=end).collect();
                    self.log(line.trim_end());
                }
            }
            // Before the start these are the only signs of what went wrong.
            Record::Log(text) if self.phase == Phase::Connecting => self.log(text.trim_end()),
            Record::Other(text) => self.log(&text),
            _ => {}
        }
    }

    fn set_running(&mut self) {
        if !std::mem::replace(&mut self.running, true) && !self.quiet && self.phase == Phase::Ready {
            self.emit(Event::Running);
        }
    }

    fn log(&mut self, line: &str) {
        let line = strip_ansi(line);
        if line.trim().is_empty() || is_noise(&line) {
            return;
        }
        if line.contains(READY) {
            self.phase = Phase::Ready;
            self.writing = false;
            self.trouble = None;
            self.hint = None;
        }
        self.writing |= line.contains("Programming Started");
        if line.contains("Error") || line.contains("rror:") {
            self.trouble = Some(line.trim().to_string());
        }
        // At the start the first complaint is the cause and the rest follow from it.
        let hint = explain(&line);
        // The lost connection is never the cause, though it can be read before it.
        let first = self.hint.filter(|h| *h != LOST).or(hint).or(self.hint);
        self.hint = if self.phase == Phase::Connecting { first } else { hint.or(self.hint) };
        self.emit(Event::Output(line));
    }

    fn write(&mut self, command: &str) -> Result<(), String> {
        writeln!(self.stdin, "{command}")
            .and_then(|_| self.stdin.flush())
            .map_err(|_| "The debugger has ended.".into())
    }

    fn call(&mut self, command: &str) -> Result<Value, String> {
        self.token += 1;
        let sent = self.token;
        self.write(&format!("{sent}{command}"))?;
        let end = Instant::now() + ANSWER;
        while !self.gone && !self.hurry.load(Ordering::SeqCst) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("The debugger did not answer in time. If this goes on, stop and debug again.".into());
            }
            // Short waits, so that a hurried end is noticed.
            if let Some(Record::Result { token, class, data }) = self.pump(left.min(Duration::from_millis(100)))
                && token == Some(sent)
            {
                return match class.as_str() {
                    "error" => Err(explained(data.text("msg").unwrap_or("The debugger refused the command."))),
                    "running" => {
                        self.set_running();
                        Ok(data)
                    }
                    _ => Ok(data),
                };
            }
        }
        Err("The debugger has ended.".into())
    }

    fn wait_for_stop(&mut self, wait: Duration) -> bool {
        let end = Instant::now() + wait;
        while self.running && !self.gone && Instant::now() < end {
            self.pump(Duration::from_millis(50));
        }
        !self.running
    }

    /// Halts the program. What it stopped for is then in `stopped`.
    fn interrupt(&mut self) -> Result<(), String> {
        if !self.running {
            return Ok(());
        }
        let refused = self.call("-exec-interrupt").err();
        if refused.is_none() && self.wait_for_stop(Duration::from_secs(3)) {
            return Ok(());
        }
        // GDB takes Ctrl+C even when it takes no commands. PlatformIO ignores it.
        #[cfg(unix)]
        unsafe {
            libc::killpg(self.child.id() as i32, libc::SIGINT);
        }
        if self.wait_for_stop(Duration::from_secs(3)) {
            return Ok(());
        }
        Err(refused.unwrap_or_else(|| "The board does not react to a pause. Stop, press RESET and debug again.".into()))
    }

    /// Runs `work` while the program is halted, then lets it go on.
    fn while_halted(&mut self, work: impl FnOnce(&mut Self)) {
        if !self.running {
            return work(self);
        }
        self.quiet = true;
        match self.interrupt() {
            Ok(()) => {
                work(self);
                // It may have reached a breakpoint just before; that stop counts.
                if self.stopped.as_ref().is_none_or(is_pause) {
                    self.stopped = None;
                    if let Err(e) = self.call("-exec-continue") {
                        self.quiet = false;
                        self.stopped = Some(Value::Tuple(Vec::new()));
                        self.emit(Event::Error(e));
                    }
                }
            }
            Err(e) => self.emit(Event::Error(e)),
        }
        self.quiet = false;
    }

    // ---- The session ----

    /// Puts the breakpoints in place and starts the program.
    fn begin(&mut self) {
        // Set by connecting; the program has not run yet.
        self.stopped = None;
        for setting in ["print elements 64", "print repeats 8", "print frame-arguments scalars"] {
            let _ = self.call(&format!("-gdb-set {setting}"));
        }
        self.emit(Event::Ready);
        // PlatformIO asked to stop in app_main, deep in the framework. That
        // costs one of very few breakpoints, so give it up for a better place.
        let initial: Vec<String> = self
            .call("-break-list")
            .ok()
            .and_then(|d| Some(d.get("BreakpointTable")?.list("body").to_vec()))
            .unwrap_or_default()
            .iter()
            .filter(|b| b.text("disp") == Some("del") && matches!(b.text("func").map(|f| f.trim_end_matches("()")), Some("app_main" | "main")))
            .filter_map(|b| Some(b.text("number")?.to_string()))
            .collect();
        self.place_breakpoints();
        let better = self.placed.values().any(Option::is_some)
            || self.call("-break-insert -t --qualified setup").is_ok()
            || self.call("-break-insert -t setup").is_ok();
        if better {
            for number in initial {
                let _ = self.call(&format!("-break-delete {number}"));
            }
        }
        // PlatformIO starts the program itself after half a quiet second,
        // unless it sees this command first.
        if !self.running && !self.over() && let Err(e) = self.call("-exec-continue") {
            // Often too many breakpoints. Show the halted program, so that some can go.
            self.emit(Event::Error(e));
            self.stopped = Some(Value::Tuple(Vec::new()));
        }
    }

    fn go(&mut self, command: &str) {
        if let Err(e) = self.call(command) {
            self.emit(Event::Error(e));
        }
    }

    fn handle(&mut self, command: Command) {
        let at = format!("--thread {} --frame {}", self.snapshot.thread, self.snapshot.frame);
        let thread = format!("--thread {}", self.snapshot.thread);
        match command {
            Command::Breakpoints(wanted) => {
                self.wanted = wanted;
                let known = self.wanted.iter().all(|b| self.placed.contains_key(&b.id));
                if !known || self.placed.len() != self.wanted.len() {
                    self.while_halted(Self::place_breakpoints);
                }
            }
            Command::Watch(watches) => {
                self.watches = watches;
                if !self.running {
                    self.look(self.snapshot.thread, Some(self.snapshot.frame));
                }
            }
            Command::Pause => {
                if let Err(e) = self.interrupt() {
                    self.emit(Event::Error(e));
                }
            }
            Command::Evaluate(e) if self.running => {
                self.emit(Event::Value((e, Err("Pause the program to read values.".into()))));
            }
            Command::Evaluate(e) => {
                let value = self.evaluate(&e, &at);
                self.emit(Event::Value((e, value)));
            }
            // Pressed just before the program went on. There is nothing to step from.
            _ if self.running => {}
            Command::Continue => self.go("-exec-continue"),
            Command::StepOver => self.go(&format!("-exec-next {thread}")),
            Command::StepInto => self.go(&format!("-exec-step {thread}")),
            Command::StepOut => {
                let last = self.snapshot.frames.last().is_none_or(|f| f.level <= self.snapshot.frame);
                if last {
                    self.emit(Event::Error("This is the outermost function, so there is nothing to step out to.".into()));
                } else {
                    self.go(&format!("-exec-finish {at}"));
                }
            }
            Command::Select { thread, frame } => self.look(thread, Some(frame)),
        }
    }

    fn place_breakpoints(&mut self) {
        let gone: Vec<u64> = self.placed.keys().filter(|id| !self.wanted.iter().any(|b| b.id == **id)).copied().collect();
        for id in gone {
            if let Some(Some(number)) = self.placed.remove(&id) {
                let _ = self.call(&format!("-break-delete {number}"));
            }
        }
        for b in self.wanted.clone() {
            if self.placed.contains_key(&b.id) || self.gone {
                continue;
            }
            let found = self.insert(&b);
            self.placed.insert(b.id, found.as_ref().ok().map(|(number, _)| number.clone()));
            self.emit(Event::Breakpoint { id: b.id, line: found.map(|(_, line)| line) });
        }
    }

    fn insert(&mut self, b: &Breakpoint) -> Result<(String, u32), String> {
        let relative = b.path.strip_prefix(&self.root).unwrap_or(&b.path).to_path_buf();
        let mut result = Err(String::new());
        // The program may record its files with a full or a relative path.
        for path in [&b.path, &relative] {
            let source = quote(&path.to_string_lossy());
            result = self.call(&format!("-break-insert --source {source} --line {}", b.line + 1));
            if result.is_ok() {
                break;
            }
        }
        let data = result.map_err(|e| if e.contains("No source file") || e.contains("No line") || e.contains("no debug") {
            format!("No code runs at {}:{}. Choose a line with a statement that is part of the build.", relative.display(), b.line + 1)
        } else {
            e
        })?;
        let bkpt = data.get("bkpt").ok_or("The debugger answered in an unknown way.")?;
        let number = bkpt.text("number").ok_or("The debugger answered in an unknown way.")?;
        let line = bkpt.number("line").or_else(|| bkpt.list("locations").first()?.number("line")).unwrap_or(b.line + 1);
        Ok((number.into(), line.saturating_sub(1)))
    }

    fn report(&mut self, stop: &Value) {
        self.snapshot.reason = reason(stop);
        let thread = stop.number("thread-id").unwrap_or(self.snapshot.thread.max(1));
        if stop.text("reason").is_some_and(|r| r.starts_with("exited")) {
            self.stopping = true;
            return self.emit(Event::Error("The program has ended.".into()));
        }
        self.look(thread, None);
    }

    /// Reads threads, stack and values. Without a `frame` it picks the
    /// innermost one in the user's own code.
    fn look(&mut self, thread: u32, frame: Option<u32>) {
        let info = self.call("-thread-info").unwrap_or(Value::Tuple(Vec::new()));
        let threads = info.list("threads").iter().filter_map(|t| {
            let shown = t.text("name").or(t.text("details")).or(t.text("target-id")).unwrap_or("");
            Some(Thread {
                id: t.number("id")?,
                name: task_name(shown),
                function: t.get("frame").and_then(|f| f.text("func")).unwrap_or("").into(),
            })
        });
        self.snapshot.threads = threads.collect();
        let stack = self.call(&format!("-stack-list-frames --thread {thread} 0 40"));
        let frames: Vec<Frame> = match &stack {
            Ok(s) => s.list("stack").iter().map(parse_frame).collect(),
            Err(e) => {
                self.emit(Event::Error(e.clone()));
                Vec::new()
            }
        };
        let own = |f: &&Frame| f.path.as_ref().is_some_and(|p| self.is_own(p));
        let frame = frame
            .filter(|n| frames.iter().any(|f| f.level == *n))
            .or_else(|| frames.iter().find(own).map(|f| f.level))
            .unwrap_or(0);
        self.snapshot.thread = thread;
        self.snapshot.frame = frame;
        self.snapshot.frames = frames;
        let at = format!("--thread {thread} --frame {frame}");
        self.snapshot.locals = match self.call(&format!("-stack-list-variables {at} --all-values")) {
            Ok(v) => {
                let (args, locals): (Vec<_>, Vec<_>) = v.list("variables").iter().partition(|v| v.text("arg").is_some());
                args.into_iter().chain(locals)
                    .filter_map(|v| Some((v.text("name")?.into(), short(v.text("value").unwrap_or("not available")))))
                    .collect()
            }
            Err(_) => Vec::new(),
        };
        self.snapshot.watches = self.watches.clone().into_iter()
            .map(|w| {
                let value = self.evaluate(&w, &at);
                (w, value)
            })
            .collect();
        self.emit(Event::Stopped(Box::new(self.snapshot.clone())));
    }

    fn is_own(&self, path: &Path) -> bool {
        path.strip_prefix(&self.root).is_ok_and(|p| !p.starts_with(".pio"))
    }

    fn evaluate(&mut self, expression: &str, at: &str) -> Result<String, String> {
        let v = self.call(&format!("-data-evaluate-expression {at} {}", quote(expression)))?;
        Ok(short(v.text("value").unwrap_or("")))
    }

    // ---- The end ----

    /// Leaves the board running without breakpoints and ends every process.
    fn finish(&mut self) -> Option<String> {
        let by_itself = self.gone && !self.stopping;
        let connected = self.phase == Phase::Ready;
        // Looked up now, because a server that outlives GDB has no parent left to find it by.
        let started = descendants(self.child.id());
        if connected && !self.gone {
            // `call` gives up at once in a hurry, but what it wrote still counts.
            let patience = Duration::from_millis(if self.hurry.load(Ordering::SeqCst) { 700 } else { 4000 });
            self.quiet = true;
            if self.running {
                let _ = self.call("-exec-interrupt");
                self.wait_for_stop(patience / 2);
            }
            // PlatformIO adds a reset, so the board starts over on its own.
            let _ = self.write("-break-delete");
            let _ = self.write("-gdb-exit");
            let end = Instant::now() + patience;
            while !self.gone && Instant::now() < end {
                self.pump(Duration::from_millis(50));
            }
        }
        if let Some(mut g) = self.guard.take() {
            let _ = g.kill();
            let _ = g.wait();
        }
        end_processes(&mut self.child, started);
        if by_itself {
            let text = if connected { "The connection to the board was lost." } else { "The debugger could not start." };
            let detail = self.hint.map(Into::into).or(self.trouble.take());
            return Some(detail.map_or(text.into(), |d: String| format!("{text} {d}")));
        }
        self.writing.then(|| "Stopped while the program was being written. Upload it again before you use the board.".into())
    }
}

/// Turns Ctrl+C and a closed terminal into a question, for a program without
/// windows. [`Session::stop`] can then leave the board running, which the guard of
/// a killed program cannot. The answer is `true` once asked to end.
#[cfg(unix)]
pub fn catch_interrupts() -> impl Fn() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    extern "C" fn note(_: libc::c_int) {
        ASKED.store(true, Ordering::SeqCst);
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        unsafe { libc::signal(signal, note as *const () as libc::sighandler_t) };
    }
    || ASKED.load(Ordering::SeqCst)
}

// Windows sends Ctrl+C to every program in the terminal, the debugger too.
#[cfg(not(unix))]
pub fn catch_interrupts() -> impl Fn() -> bool {
    || false
}

/// Watches over the debugger from outside. PlatformIO does not notice when Solder
/// is killed: it goes on, using a processor core and the probe. This process holds
/// a pipe from Solder, which the system closes with Solder, however that ends.
#[cfg(unix)]
fn guard(pid: u32) -> Option<Child> {
    const SCRIPT: &str = r#"
tree() { echo "$1"; ps -A -o pid=,ppid= | while read -r p of; do if [ "$of" = "$1" ]; then tree "$p"; fi; done; }
cat > /dev/null
all=$(tree "$1")
born=$(for p in $all; do ps -o pid=,lstart= -p "$p"; done)
kill $all 2> /dev/null
sleep 2
for p in $all; do
  now=$(ps -o pid=,lstart= -p "$p")
  if [ -n "$now" ]; then case "$born" in *"$now"*) kill -9 "$p" 2> /dev/null;; esac; fi
done
"#;
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.args(["-c", SCRIPT, "solder-guard", &pid.to_string()]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    // Away from Ctrl+C and whatever else ends Solder's own group.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.spawn().ok()
}

#[cfg(not(unix))]
fn guard(_: u32) -> Option<Child> {
    None
}

/// Ends the debugger and everything it started. The debug server leads a group
/// of its own, so the group alone is not enough.
fn end_processes(child: &mut Child, mut all: Vec<Process>) {
    all.extend(descendants(child.id()));
    // Before the first wait: until then nothing else can get this process id.
    kill_tree(child.id());
    signal(&all, false);
    let end = Instant::now() + Duration::from_secs(2);
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    signal(&all, true);
    let _ = child.kill();
    let _ = child.wait();
}

/// A process id and when it started. The system gives the id of an ended
/// process to a new one, which must not be killed in its place.
pub(crate) type Process = (u32, String);

#[cfg(unix)]
pub(crate) fn processes() -> Vec<(u32, Process)> {
    let Ok(out) = std::process::Command::new("ps").args(["-A", "-o", "ppid=,pid=,lstart="]).output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let (parent, pid) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
            Some((parent, (pid, words.collect::<Vec<_>>().join(" "))))
        })
        .collect()
}

#[cfg(unix)]
pub(crate) fn descendants(pid: u32) -> Vec<Process> {
    let all = processes();
    let mut found = vec![(pid, String::new())];
    let mut at = 0;
    while at < found.len() {
        let parent = found[at].0;
        found.extend(all.iter().filter(|(of, p)| *of == parent && p.0 != parent).map(|(_, p)| p.clone()));
        at += 1;
    }
    found.split_off(1)
}

#[cfg(unix)]
pub(crate) fn signal(them: &[Process], force: bool) {
    if them.is_empty() {
        return;
    }
    for (_, p) in processes().iter().filter(|(_, p)| them.contains(p)) {
        unsafe { libc::kill(p.0 as i32, if force { libc::SIGKILL } else { libc::SIGTERM }) };
    }
}

// `taskkill /T` already follows the whole tree.
#[cfg(not(unix))]
fn descendants(_: u32) -> Vec<Process> {
    Vec::new()
}
#[cfg(not(unix))]
fn signal(_: &[Process], _: bool) {}

fn parse_frame(f: &Value) -> Frame {
    Frame {
        level: f.number("level").unwrap_or(0),
        function: f.text("func").or(f.text("addr")).unwrap_or("?").into(),
        path: f.text("fullname").map(PathBuf::from),
        line: f.number::<u32>("line").map(|l| l.saturating_sub(1)),
    }
}

/// "Name: loopTask, State: Running @CPU1" and similar, down to the name.
fn task_name(shown: &str) -> String {
    let name = shown.split_once("Name: ").map_or(shown, |(_, n)| n);
    name.split(", State").next().unwrap_or(name).trim().to_string()
}

fn short(value: &str) -> String {
    const MOST: usize = 300;
    match value.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}...", &value[..end]),
        None => value.into(),
    }
}

/// Whether the program stopped only because it was told to.
fn is_pause(stop: &Value) -> bool {
    stop.text("reason").is_none_or(|r| r == "signal-received")
        && stop.text("signal-name").is_none_or(|s| matches!(s, "SIGINT" | "0"))
}

fn reason(stop: &Value) -> String {
    let function = stop.get("frame").and_then(|f| f.text("func")).unwrap_or("");
    let crashed = ["panic", "abort", "esp_system_abort"].iter().any(|w| function.contains(w));
    match stop.text("reason") {
        _ if crashed => format!("The program crashed and stopped in {function}(). The call stack shows where it came from."),
        Some("breakpoint-hit") if stop.text("disp") == Some("del") => "Stopped at the start.".into(),
        Some("breakpoint-hit") => "Stopped at a breakpoint.".into(),
        Some("end-stepping-range") => "Stepped.".into(),
        Some("function-finished") => match stop.text("return-value") {
            Some(v) => format!("Stepped out. The function returned {}.", short(v)),
            None => "Stepped out.".into(),
        },
        Some("signal-received") if !is_pause(stop) && stop.text("signal-name") != Some("SIGTRAP") => format!(
            "The program stopped with {} ({}).",
            stop.text("signal-meaning").unwrap_or("an error"), stop.text("signal-name").unwrap_or("?")),
        _ => "Paused.".into(),
    }
}

/// Build data that PlatformIO prints for other programs.
pub fn is_noise(line: &str) -> bool {
    line.starts_with("{\"") && line.contains("\"prog_path\"")
}

fn explained(message: &str) -> String {
    let message = message.trim().replace('\n', " ");
    match explain(&message) {
        Some(hint) => format!("{message} {hint}"),
        None => message,
    }
}

const LOST: &str = "The debug server lost the board. Check the cable and that your code does not use the debug pins, then debug again.";

/// Plain-language help for what GDB and the debug server report.
pub fn explain(line: &str) -> Option<&'static str> {
    const BREAKPOINTS: &str = "The chip has only a few hardware breakpoints and stepping needs one too. Remove a breakpoint and try again.";
    const HINTS: &[(&str, &str)] = &[
        ("esp_usb_jtag: could not find or open device", "No chip answered over USB. Plug the cable into the connector wired to the chip (often labelled USB, not UART), and check that it carries data."),
        ("unable to open ftdi device", "The probe was not found. Check its USB cable, and that no other program is using it."),
        ("No J-Link device found", "The J-Link was not found. Check its USB cable, and that no other program is using it."),
        ("unable to find a matching CMSIS-DAP device", "The probe was not found. Check its USB cable, and that no other program is using it."),
        ("LIBUSB_ERROR_ACCESS", "Your user may not open the probe. On Linux, install PlatformIO's udev rules (docs.platformio.org, \"99-platformio-udev.rules\") and plug it in again."),
        ("LIBUSB_ERROR_NOT_SUPPORTED", "Windows has no driver for the probe. Install the WinUSB driver for its JTAG interface with Zadig."),
        ("JTAG scan chain interrogation failed", "The probe works but the chip does not answer. Check the four JTAG wires, GND and power, and that your code does not use those pins."),
        ("annot insert hardware breakpoint", BREAKPOINTS),
        ("annot set hardware breakpoint", BREAKPOINTS),
        ("ould not insert hardware breakpoints", BREAKPOINTS),
        ("can't add breakpoint: resource not available", BREAKPOINTS),
        ("Remote connection closed", LOST),
        ("Unknown debug tool", "Correct debug_tool in platformio.ini, or remove the line and let Solder choose."),
        ("Selected thread is running", "Pause the program first."),
    ];
    HINTS.iter().find(|(needle, _)| line.contains(needle)).map(|(_, hint)| *hint)
}

/// Where a breakpoint on row `line` goes when the text from (`start`, `column`)
/// to row `old_end` is replaced by text that ends on row `new_end`.
pub fn moved(line: u32, start: u32, column: u32, old_end: u32, new_end: u32) -> u32 {
    if line < start || (line == start && column > 0) {
        line
    } else if line > old_end || (line == old_end && (column == 0 || old_end > start)) {
        line - old_end + new_end
    } else {
        // Its line was replaced: stay as close as the new text allows.
        line.min(new_end)
    }
}

#[cfg(all(test, unix))]
mod tests;
