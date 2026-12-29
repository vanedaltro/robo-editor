//! Builds, uploads and the serial connection.

use crate::debugger::{State, StopDebugging};
use crate::live::Origin;
use crate::instrument::refuse_robot;
use crate::log::{Log, Tone};
use crate::workspace::{BottomTab, Build, Simulate, ToggleConnection, Upload, Workspace};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{ClipboardItem, Context, Entity, PromptLevel, Window};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use gpui_component::notification::Notification;
use solder_core::clock::Instant;
use solder_core::debug::{self, Plan, simulated};
use solder_core::diagnostics::{self, Usage};
use solder_core::live;
use solder_core::pins::Severity;
use solder_core::project::Kind;
use solder_core::serial::{self, Link, Port, SIMULATED_BOARD, SIMULATOR};
use solder_core::setup;
use solder_core::sim::{self, Simulation};
use solder_core::telemetry::Telemetry;
use solder_core::toolchain::{self, Action, Flashing, Missing, Running, Step};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Closed,
    Opening,
    Open,
}

#[derive(Clone, PartialEq)]
pub enum Task {
    Tool(Action),
    /// Compiles the sketch for this computer into the given program, then runs it.
    Simulate(sim::Program),
    /// The same, and then runs the robot's tests with it.
    #[cfg(not(target_family = "wasm"))]
    Test(PathBuf),
    /// Compiles for the debugger, then starts it.
    Debug(Box<Plan>),
    /// The same for the program of the simulator.
    DebugSimulated(Box<simulated::Plan>),
    /// Installs PlatformIO, then does what the user asked for.
    Install(Next),
    /// Puts the measuring firmware on the second ESP32.
    Probe,
}

/// What to go on with once a missing tool is there.
#[derive(Clone, Copy, PartialEq)]
pub enum Next {
    Tool(Action),
    Debug,
    /// Asks again before the second ESP32 is written.
    Probe,
}

impl Task {
    pub fn label(&self) -> &'static str {
        match self {
            Task::Tool(a) => a.label(),
            Task::Simulate(_) => "Simulation build",
            #[cfg(not(target_family = "wasm"))]
            Task::Test(_) => "Test build",
            Task::Debug(_) | Task::DebugSimulated(_) => "Debug build",
            Task::Install(_) => "Installation",
            Task::Probe => "Measuring firmware installation",
        }
    }

    /// Whether it replaces the program on a board.
    fn writes(&self) -> bool {
        matches!(self, Task::Tool(Action::Upload) | Task::Probe)
    }

    /// What the board may hold after it was stopped or has failed.
    fn left_behind(&self, written: Flashing, stopped: bool) -> Option<String> {
        let text = written.left_behind(stopped).filter(|_| self.writes())?;
        Some(match self {
            Task::Probe => text.replace("Upload again", "Install the firmware again").replace("upload again", "install the firmware again"),
            _ => text.into(),
        })
    }
}

/// Whatever is running the user's code.
pub enum Connection {
    Serial(Link),
    Simulation(Simulation),
}

impl Connection {
    pub fn send(&self, line: &str) {
        match self {
            Connection::Serial(l) => l.send(line),
            Connection::Simulation(s) => s.send(line),
        }
    }
    pub fn reset(&self) {
        match self {
            Connection::Serial(l) => l.reset(),
            Connection::Simulation(s) => s.reset(),
        }
    }
    /// Returns once the port is free or the sketch has stopped.
    fn close(self) {
        match self {
            Connection::Serial(l) => l.close(),
            Connection::Simulation(s) => drop(s),
        }
    }
}

enum Incoming {
    Serial(serial::Event),
    Simulation(sim::Event),
}

pub struct Job {
    pub task: Task,
    pub progress: Option<u8>,
    started: Instant,
    running: Running,
    written: Flashing,
}

pub struct Session {
    pub output: Log,
    pub job: Option<Job>,
    pub usage: Usage,

    pub ports: Vec<Port>,
    pub port: Option<String>,
    pub baud: u32,
    pub link: Option<Connection>,
    pub link_state: LinkState,
    /// The real robot beside a simulation that has `link`.
    pub real: Option<Link>,
    pub real_epoch: usize,
    /// Reopen the port once the upload that needed it has finished.
    reconnect: bool,
    /// Events from older jobs and links carry an older number and are ignored.
    epoch: usize,
    link_epoch: usize,

    pub monitor: Log,
    pub input: Entity<InputState>,
    pub telemetry: Telemetry,
    /// The state each machine of the simulated program is in, by the machine's name.
    pub machines: std::collections::HashMap<String, usize>,
    pub paused: bool,
    pub clock: Clock,
}

/// The time on the plot. It leaves out what a debugger took from the simulation.
pub struct Clock {
    began: Instant,
    stood: Duration,
    /// Since when the simulation stands still.
    held: Option<Instant>,
}

impl Clock {
    fn new() -> Self {
        Self { began: Instant::now(), stood: Duration::ZERO, held: None }
    }

    /// The simulation stops, or goes on.
    pub fn hold(&mut self, still: bool, at: Instant) {
        if still {
            self.held.get_or_insert(at);
        } else if let Some(since) = self.held.take() {
            self.stood += at.saturating_duration_since(since);
        }
    }

    fn seconds(&self, at: Instant) -> f64 {
        let at = self.held.map_or(at, |h| h.min(at));
        at.saturating_duration_since(self.began).saturating_sub(self.stood).as_secs_f64()
    }
}


/// Points kept per channel: 80 seconds at 50 Hz.
const POINTS: usize = 4000;

impl Session {
    pub fn new(input: Entity<InputState>) -> Self {
        Self {
            output: Log::new(),
            job: None,
            usage: Usage::default(),
            ports: Vec::new(),
            port: None,
            baud: 115200,
            link: None,
            link_state: LinkState::Closed,
            real: None,
            real_epoch: 0,
            reconnect: false,
            epoch: 0,
            link_epoch: 0,
            monitor: Log::new(),
            input,
            telemetry: Telemetry::new(POINTS),
            machines: Default::default(),
            paused: false,
            clock: Clock::new(),
        }
    }

    /// Whether this is still the connection with that number.
    #[cfg(target_family = "wasm")]
    pub fn is_link(&self, epoch: usize) -> bool {
        self.link_epoch == epoch
    }

    pub fn uploading(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.task == Task::Tool(Action::Upload))
    }

    pub fn simulation(&self) -> Option<&Simulation> {
        match &self.link {
            Some(Connection::Simulation(s)) => Some(s),
            _ => None,
        }
    }

    /// Closes the monitor for something else that needs the port. Returns whether it was open.
    pub fn pause_link(&mut self) -> bool {
        self.close_real();
        if !matches!(self.link, Some(Connection::Serial(_))) {
            return false;
        }
        if let Some(link) = self.link.take() {
            link.close();
        }
        self.link_state = LinkState::Closed;
        self.link_epoch += 1;
        true
    }

    /// Returns once the port is free.
    pub fn close_real(&mut self) {
        if let Some(link) = self.real.take() {
            link.close();
        }
    }

    pub fn port_label(&self) -> String {
        if self.simulation().is_some() {
            return "Simulated board".into();
        }
        match self.port.as_deref() {
            Some(SIMULATOR) => "Simulated motor".into(),
            Some(SIMULATED_BOARD) => "Simulated board".into(),
            Some(p) => p.trim_start_matches("/dev/").into(),
            None => "No board".into(),
        }
    }
}

/// Takes everything already queued after `first`, so bursts cost one redraw.
pub fn drain<T>(first: T, rx: &mut UnboundedReceiver<T>) -> Vec<T> {
    let mut batch = vec![first];
    while batch.len() < 2000
        && let Ok(e) = rx.try_recv()
    {
        batch.push(e);
    }
    batch
}

const FRAME: Duration = Duration::from_millis(16);

impl Workspace {
    /// Stops any job and closes the port, for example before leaving a project.
    pub fn end_sessions(&mut self) {
        self.trials.forget();
        self.rewind.clear();
        self.reality.forget();
        // First, because a simulation cannot end while a debugger holds it.
        self.debug.forget();
        let s = &mut self.session;
        s.epoch += 1;
        s.link_epoch += 1;
        s.job = None;
        s.link = None;
        s.real = None;
        s.link_state = LinkState::Closed;
        s.reconnect = false;
        s.usage = Usage::default();
        s.output.clear();
        s.monitor.clear();
        s.telemetry.clear();
        self.plugged.resume = false;
        self.bench.idle();
        self.live.clear();
        self.scope.second.close();
        self.scope.instrument.reset();
        self.assistant.leave();
    }

    // ---- Build and upload ----

    /// Runs `then` at once, or after the user agreed to stop what is writing to a
    /// board. It goes on while the question is open.
    pub fn guard_writing(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(what) = self.writing() else { return then(self, window, cx) };
        let detail = "Stopping it now can leave half a program on the board, which then does not start until you upload again.";
        let answer = window.prompt(PromptLevel::Warning, what, Some(detail), &["Keep it running", "Stop it"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(1) = answer.await {
                let _ = this.update_in(cx, |this, window, cx| then(this, window, cx));
            }
        })
        .detach();
    }

    /// What is writing to a board now, if anything.
    pub fn writing(&self) -> Option<&'static str> {
        match self.session.job.as_ref().map(|j| &j.task) {
            Some(Task::Probe) => Some("The measuring firmware is still being installed."),
            Some(t) if t.writes() => Some("The upload is still running."),
            _ => (self.debug.state == State::Starting && !self.debug.simulated).then_some("The debugger is still writing the program to the board."),
        }
    }

    pub fn build(&mut self, _: &Build, window: &mut Window, cx: &mut Context<Self>) {
        self.start(Action::Build, window, cx);
    }

    pub fn upload(&mut self, _: &Upload, window: &mut Window, cx: &mut Context<Self>) {
        self.start(Action::Upload, window, cx);
    }

    pub fn cancel_job(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = &self.session.job {
            job.running.cancel();
            cx.notify();
        }
    }

    /// Whether the job slot is taken, or about to be by a debug build, or a board is being asked.
    pub fn busy(&self) -> bool {
        self.session.job.is_some() || self.debug.state == State::Preparing || self.plugged.question().is_some()
    }

    pub fn start(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        if let Some(why) = project.kind.no_program() {
            return self.notify_error(why, window, cx);
        }
        if self.asks_board(window, cx) || self.busy() {
            return;
        }
        if action == Action::Upload && self.debugger_holds_board(window, cx) {
            return;
        }
        let port = self.session.port.clone().filter(|p| serial::is_real(p));
        if action == Action::Upload && port.is_none() {
            let why = match self.session.port.as_deref() {
                Some(SIMULATED_BOARD) => "The simulated board runs on this computer: press Simulate. To upload, choose a real board.",
                Some(_) => "The simulated motor only plays data. Choose a real board to upload.",
                None => self.plugged.no_board(),
            };
            return self.notify_error(why, window, cx);
        }
        // Choosing the port already refuses this. A wrong upload is worth a second look.
        if action == Action::Upload && let Some(p) = port.as_ref().filter(|p| self.scope.second.owns(p)) {
            return self.notify_error(refuse_robot(p), window, cx);
        }
        if !self.save_all(window, cx) {
            return;
        }
        self.bottom = BottomTab::Output;
        self.compiler.clear();
        self.show_diagnostics(cx);
        let s = &mut self.session;
        s.output.clear();
        cx.notify();

        let steps = match toolchain::steps(&project, project.board, action, port.as_deref()) {
            Ok(steps) => steps,
            Err(m) => return self.missing_tool(m, Next::Tool(action), window, cx),
        };
        if action == Action::Upload && s.pause_link() {
            s.reconnect = true;
        }
        self.language.with(|c| c.build_starts());
        self.run_job(Task::Tool(action), steps, project.root, window, cx);
    }

    /// Reports a missing tool. PlatformIO can be installed from here, if the user agrees.
    pub fn missing_tool(&mut self, m: Missing, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        let output = &mut self.session.output;
        output.push(format!("{} is not installed.", m.tool), Tone::Error);
        if !m.is_platformio() {
            return output.push(m.install, Tone::Hint);
        }
        output.push("Solder can install it for you. Press the same button again to see the offer.", Tone::Hint);
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            alert
                .confirm()
                .title("Install PlatformIO?")
                .description("This needs PlatformIO, which is not on this computer. Solder can download it into its own folder, .platformio in your home folder, without touching the rest of the system. It takes about a minute. The first build then downloads the ESP32 compiler, which is a few GB.")
                .ok_text("Install")
                .cancel_text("Not now")
                .on_ok(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.install_platformio(next, window, cx));
                    true
                })
        });
    }

    fn install_platformio(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if self.busy() {
            return;
        }
        self.bottom = BottomTab::Output;
        self.session.output.clear();
        match setup::platformio() {
            Ok(steps) => self.run_job(Task::Install(next), steps, root, window, cx),
            Err(m) => {
                self.session.output.push(format!("{} is not installed.", m.tool), Tone::Error);
                self.session.output.push(m.install, Tone::Hint);
            }
        }
    }

    pub fn run_job(&mut self, task: Task, steps: Vec<Step>, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.session;
        let (tx, mut rx) = unbounded();
        // The user started this, so it gets the variables that Solder took out
        // of its environment. What an assistant starts does not.
        if !self.rest.lost.is_empty() {
            s.output.push(format!("Too long to pass on from your environment: {}.", self.rest.lost.join(", ")), Tone::Hint);
        }
        let running = toolchain::run_with(self.rest.kept.clone(), steps, root, move |e| drop(tx.unbounded_send(e)));
        s.job = Some(Job { task, progress: None, started: Instant::now(), running, written: Flashing::default() });
        let epoch = s.epoch;
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = rx.next().await {
                let batch = drain(first, &mut rx);
                let ok = this.update_in(cx, |this, window, cx| {
                    if this.session.epoch != epoch {
                        return false;
                    }
                    for e in batch {
                        match e {
                            toolchain::Event::Line(l) => this.on_output(l),
                            toolchain::Event::Finished(r) => this.on_finished(r, window, cx),
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(FRAME).await;
            }
        })
        .detach();
    }

    fn on_output(&mut self, line: String) {
        if let Some(job) = &mut self.session.job {
            job.written.watch(&line);
        }
        if debug::is_noise(&line) {
            return;
        }
        // The firmware of the second board has its own files and size.
        let robot = self.session.job.as_ref().is_none_or(|j| j.task != Task::Probe);
        let s = &mut self.session;
        if robot {
            s.usage.update(&line);
        }
        if let (Some(p), Some(job)) = (diagnostics::progress(&line), &mut s.job) {
            job.progress = Some(p);
        }
        let found = diagnostics::parse(&line);
        let tone = if line.starts_with("$ ") {
            Tone::Command
        } else if let Some(d) = &found {
            if d.severity == Severity::Error { Tone::Error } else { Tone::Warning }
        } else if line.starts_with("error") || line.contains(" error occurred") || line.contains("fatal error") {
            Tone::Error
        } else {
            Tone::Plain
        };
        let hint = diagnostics::explain(&line);
        s.output.push(line.clone(), tone);
        if let Some(h) = hint {
            s.output.push(h, Tone::Hint);
        }
        if robot
            && let Some(p) = &self.project
            && let Some(d) = diagnostics::in_project(&line, &p.root)
            && !self.compiler.contains(&d)
        {
            self.compiler.push(d);
        }
    }

    fn on_finished(&mut self, result: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.session.job.take() else { return };
        let what = job.task.label();
        let seconds = job.started.elapsed().as_secs_f32();
        match result {
            Some(true) => {
                self.session.output.push(format!("{what} finished in {seconds:.1} s."), Tone::Success);
                if job.task == Task::Tool(Action::Upload) {
                    window.push_notification(Notification::success("Uploaded. The board is running your code."), cx);
                }
            }
            Some(false) => {
                self.session.output.push(format!("{what} failed."), Tone::Error);
                if self.compiler.iter().any(|d| d.severity == Severity::Error) {
                    self.bottom = BottomTab::Problems;
                }
            }
            None => self.session.output.push(format!("{what} cancelled."), Tone::Warning),
        }
        if result != Some(true) && let Some(left) = job.task.left_behind(job.written, result.is_none()) {
            self.session.output.push(left.clone(), Tone::Warning);
            window.push_notification(Notification::warning(left).autohide(false), cx);
        }
        match job.task {
            Task::Tool(action) => {
                let built = result == Some(true) && action != Action::Clean;
                self.language.with(|c| c.build_finished(built));
            }
            // After a good build the debugger follows, and it is PlatformIO too.
            Task::Debug(_) if result != Some(true) => self.language.with(|c| c.build_finished(false)),
            _ => {}
        }
        self.show_diagnostics(cx);
        // Read first: an upload that starts below sets it again, for its own end.
        let reconnect = std::mem::take(&mut self.session.reconnect);
        match (job.task, result) {
            (Task::Simulate(program), Some(true)) => self.launch(program, window, cx),
            #[cfg(not(target_family = "wasm"))]
            (Task::Test(program), Some(true)) => self.test_compiled(program, cx),
            (Task::Debug(plan), Some(true)) => self.launch_debugger(*plan, window, cx),
            (Task::DebugSimulated(plan), Some(true)) => self.launch_simulated_debugger(*plan, window, cx),
            (Task::Install(Next::Tool(action)), Some(true)) => self.start(action, window, cx),
            (Task::Install(Next::Debug), Some(true)) => self.prepare_debug(None, window, cx),
            (Task::Install(Next::Probe), Some(true)) => self.install_probe(window, cx),
            (Task::Probe, Some(true)) => self.probe_installed(window, cx),
            _ => {}
        }
        if reconnect {
            self.connect(window, cx);
            if result == Some(true) {
                self.bottom = BottomTab::Monitor;
            }
        }
    }

    /// Whether the size shown after a build is known for this project type.
    pub fn reports_usage(&self) -> bool {
        self.project.as_ref().is_some_and(|p| p.kind == Kind::PlatformIo)
    }

    // ---- Serial ----

    pub fn select_port(&mut self, port: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.link.is_some() && self.debugger_holds_board(window, cx) {
            return;
        }
        if self.scope.second.owns(&port) {
            return self.notify_error(refuse_robot(&port), window, cx);
        }
        if self.asks_board(window, cx) {
            return;
        }
        self.plugged.is_robot(&port);
        self.end_real(cx);
        if self.session.simulation().is_some() {
            self.session.port = Some(port);
            return cx.notify();
        }
        let was_open = self.session.link.is_some();
        self.disconnect(cx);
        self.session.port = Some(port);
        if was_open && self.session.port.as_deref() != Some(SIMULATED_BOARD) {
            self.connect(window, cx);
        }
        cx.notify();
    }

    pub fn set_baud(&mut self, baud: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.link.is_some() && self.debugger_holds_board(window, cx) {
            return;
        }
        self.session.baud = baud;
        if matches!(self.session.link, Some(Connection::Serial(_))) {
            self.disconnect(cx);
            self.connect(window, cx);
        }
        cx.notify();
    }

    pub fn toggle_connection(&mut self, _: &ToggleConnection, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        if self.session.link.is_some() {
            return self.disconnect(cx);
        }
        if self.asks_board(window, cx) {
            return;
        }
        if self.session.port.as_deref() == Some(SIMULATED_BOARD) {
            return self.simulate(&Simulate, window, cx);
        }
        if self.session.port.as_deref() != Some(SIMULATOR) && self.debugger_holds_board(window, cx) {
            return;
        }
        if self.session.uploading() {
            return self.notify_error("The upload is using the port. Try again when it finishes.", window, cx);
        }
        if self.session.port.is_none() {
            return self.notify_error(
                format!("{} The port menu also has a simulated board and a simulated motor.", self.plugged.no_board()), window, cx);
        }
        if !matches!(self.bottom, BottomTab::Monitor | BottomTab::Plotter) {
            self.bottom = BottomTab::Monitor;
        }
        self.connect(window, cx);
    }

    pub fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.session.port.clone() else { return };
        self.end_real(cx);
        let (baud, arduino) = (self.session.baud, self.board().is_arduino());
        self.attach(window, cx, move |send| {
            Connection::Serial(Link::open(&port, baud, arduino, move |e| send(Instant::now(), Incoming::Serial(e))))
        });
    }

    /// Opens a connection and feeds what it reports to the monitor, plot and bench.
    fn attach(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(Box<dyn Fn(Instant, Incoming) + Send + Sync>) -> Connection,
    ) {
        let s = &mut self.session;
        s.link_epoch += 1;
        let epoch = s.link_epoch;
        s.telemetry.clear();
        s.paused = false;
        s.clock = Clock::new();
        s.link_state = LinkState::Opening;
        let (tx, mut rx) = unbounded();
        // Stamped on arrival, so batching does not distort the plot.
        s.link = Some(open(Box::new(move |at, e| drop(tx.unbounded_send((at, e))))));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = rx.next().await {
                let batch = drain(first, &mut rx);
                let ok = this.update(cx, |this, cx| {
                    if this.session.link_epoch != epoch {
                        return false;
                    }
                    for (at, e) in batch {
                        match e {
                            Incoming::Serial(e) => {
                                if let serial::Event::Line(line) = &e {
                                    let seconds = this.session.clock.seconds(at);
                                    this.arena.update(cx, |a, cx| a.hear(seconds, line, cx));
                                }
                                this.on_serial(at, e);
                            }
                            Incoming::Simulation(e) => this.on_simulation(at, e, cx),
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(FRAME).await;
            }
        })
        .detach();
    }

    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        if self.debug.simulated && self.debug.active() && self.session.simulation().is_some() {
            self.debugging_over(cx);
        }
        if let Some(link) = self.session.link.take() {
            if matches!(link, Connection::Simulation(_)) {
                self.simulation_over(cx);
                self.refresh_scope(cx);
            }
            if matches!(link, Connection::Serial(_)) {
                self.arena.update(cx, |a, _| (a.real, a.stale) = (None, true));
            }
            link.close();
            self.bench.idle();
            self.session.monitor.push("Disconnected.", Tone::Hint);
        }
        self.session.link_state = LinkState::Closed;
        self.session.link_epoch += 1;
        cx.notify();
    }

    fn on_serial(&mut self, at: Instant, event: serial::Event) {
        let s = &mut self.session;
        match event {
            serial::Event::Connected => {
                s.link_state = LinkState::Open;
                let label = s.port_label();
                s.monitor.push(format!("Connected to {label} at {} baud.", s.baud), Tone::Success);
            }
            serial::Event::Line(line) => self.on_line(at, line),
            serial::Event::Pins(pins) => self.live.take(Origin::Robot, pins, at),
            serial::Event::Lost(why) => {
                s.monitor.push(why, Tone::Error);
                s.link = None;
                s.link_state = LinkState::Closed;
            }
        }
    }

    fn on_line(&mut self, at: Instant, line: String) {
        let s = &mut self.session;
        if s.paused {
            return;
        }
        // Lines and stops arrive on two ways, so one can be a moment early.
        let time = s.clock.seconds(at).max(s.telemetry.latest_time());
        s.telemetry.push_line(time, &line);
        let hint = diagnostics::explain(&line);
        s.monitor.push(line, if hint.is_some() { Tone::Error } else { Tone::Plain });
        if let Some(h) = hint {
            s.monitor.push(h, Tone::Hint);
        }
    }

    // ---- Simulation ----

    pub fn simulate(&mut self, _: &Simulate, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.simulation().is_some() {
            // The debugger lets go of the sketch first, which can take a moment.
            return if self.debug.simulated && self.debug.active() { self.stop_debugging(&StopDebugging, window, cx) } else { self.disconnect(cx) };
        }
        let Some(project) = self.project.clone() else { return };
        if self.asks_board(window, cx) || self.busy() || !self.save_all(window, cx) {
            return;
        }
        self.compiler.clear();
        self.show_diagnostics(cx);
        self.session.output.clear();
        cx.notify();
        #[cfg(target_family = "wasm")]
        match sim::compile(&project) {
            Ok(program) => self.launch(program, window, cx),
            Err(found) => {
                self.compiler = found;
                self.show_diagnostics(cx);
                self.bottom = BottomTab::Problems;
            }
        }
        #[cfg(not(target_family = "wasm"))]
        match sim::plan(&project) {
            Ok(plan) => {
                plan.notes.into_iter().for_each(|n| self.session.output.push(n, Tone::Hint));
                self.run_job(Task::Simulate(plan.program), plan.steps, plan.dir, window, cx);
            }
            Err(why) => {
                self.bottom = BottomTab::Output;
                let output = &mut self.session.output;
                match why {
                    sim::Unavailable::Missing(m) => {
                        output.push(format!("{} is not installed.", m.tool), Tone::Error);
                        output.push(m.install, Tone::Hint);
                    }
                    sim::Unavailable::Other(text) => output.push(text, Tone::Error),
                }
            }
        }
    }

    /// The schematic that runs with the program, and what to say about it.
    fn beside(&self) -> (Option<solder_core::beside::Plan>, Option<(String, Tone)>) {
        match self.project.as_ref().map(solder_core::beside::of) {
            None | Some(Ok(None)) => (None, None),
            Some(Ok(Some(plan))) => {
                let said = (format!("{} runs with the program.", plan.file), Tone::Hint);
                (Some(plan), Some(said))
            }
            Some(Err(why)) => (None, Some((why, Tone::Warning))),
        }
    }

    /// Runs the debug build for a debugger.
    pub fn launch_tied(&mut self, program: PathBuf, tether: sim::Tether, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect(cx);
        self.bench.idle();
        self.rewind.clear();
        let (circuit, board) = (self.bench.circuit.clone(), self.board());
        let (beside, said) = self.beside();
        let setting = (circuit, beside);
        self.attach(window, cx, move |send| {
            Connection::Simulation(Simulation::debugged(program, setting, board, Some(tether), move |e| send(Instant::now(), Incoming::Simulation(e))))
        });
        self.session.link_state = LinkState::Open;
        self.session.monitor.begin("Simulation started.");
        if let Some((text, tone)) = said {
            self.session.monitor.push(text, tone);
        }
        self.give_world(cx);
        if !self.bench.mishaps.is_empty() {
            self.give_mishaps();
        }
        self.connect_probes(cx);
    }

    fn launch(&mut self, program: sim::Program, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect(cx);
        self.bench.idle();
        self.rewind.clear();
        // Someone who looks at a state machine wants to see it run, or at a schematic that does.
        let drawing = self.active_schematic().is_some_and(|s| s.read(cx).stage.ed.schematic().beside);
        if self.active_machine().is_none() && !drawing {
            // The one of the two that was in front stays, and a robot is shown in its world.
            self.show_world = if self.show_circuit { self.show_world } else { self.arena.read(cx).scene().is_some_and(|s| !s.robot.wheels.is_empty()) };
            self.show_circuit = true;
        }
        if !matches!(self.bottom, BottomTab::Monitor | BottomTab::Plotter | BottomTab::Scope) {
            self.bottom = BottomTab::Monitor;
        }
        let (circuit, board) = (self.bench.circuit.clone(), self.board());
        let (beside, said) = self.beside();
        let setting = (circuit, beside);
        self.attach(window, cx, move |send| {
            #[cfg(target_family = "wasm")]
            return Connection::Simulation(Simulation::inside(program, setting, board, {
                // By the clock of the simulation, which a slow computer does not distort.
                let began = Instant::now();
                move |at, e| send(began + at, Incoming::Simulation(e))
            }));
            #[cfg(not(target_family = "wasm"))]
            Connection::Simulation(Simulation::start(program, setting, board, move |e| send(Instant::now(), Incoming::Simulation(e))))
        });
        #[cfg(target_family = "wasm")]
        self.keep_simulating(self.session.link_epoch, cx);
        self.session.link_state = LinkState::Open;
        self.session.monitor.begin("Simulation started.");
        if let Some((text, tone)) = said {
            self.session.monitor.push(text, tone);
        }
        self.give_world(cx);
        if !self.bench.mishaps.is_empty() {
            self.give_mishaps();
        }
        self.connect_probes(cx);
    }

    /// The simulated pins are gone at once, while the recording stays to look at.
    fn simulation_over(&mut self, cx: &mut Context<Self>) {
        // What was on the tape can still be looked at.
        self.rewind.back = None;
        self.arena.update(cx, |a, cx| a.idle(cx));
        for name in std::mem::take(&mut self.session.machines).into_keys() {
            self.show_machine(&name, None, cx);
        }
        for s in self.tabs.iter().filter_map(|t| t.schematic.as_ref()) {
            s.update(cx, |s, cx| s.live_over(cx));
        }
        self.live.hold(false, Instant::now());
        self.live.forget(Origin::Simulation);
        self.freeze_probes();
    }

    /// Lights the state that a machine is in, where it is open.
    fn show_machine(&mut self, name: &str, state: Option<usize>, cx: &mut Context<Self>) {
        for m in self.tabs.iter().filter_map(|t| t.machine.as_ref()) {
            m.update(cx, |m, cx| if m.ed.machine().name == name {
                m.runs(state, cx);
            });
        }
    }

    fn on_simulation(&mut self, at: Instant, event: sim::Event, cx: &mut Context<Self>) {
        match event {
            sim::Event::Line(line) => self.on_line(at, line),
            sim::Event::Started => {}
            sim::Event::Machine(name, state) => {
                self.session.machines.insert(name.clone(), state);
                self.show_machine(&name, Some(state), cx);
            }
            sim::Event::Pixel(gpio, rgb) => {
                if self.project.as_ref().is_some_and(|p| matches!(p.board.led, solder_core::board::Led::Rgb(g) if g == gpio)) {
                    self.bench.pixel = Some((gpio, rgb));
                }
            }
            sim::Event::Frame(frame) => {
                if let Some(b) = &frame.beside {
                    let path = self.project.as_ref().map(|p| p.root.join(&b.file));
                    if let Some(s) = self.tabs.iter().find(|t| Some(&t.path) == path.as_ref()).and_then(|t| t.schematic.as_ref()) {
                        s.update(cx, |s, cx| s.show_live(b, cx));
                    }
                }
                self.rewind.tape.push(self.session.clock.seconds(at), frame.clone());
                let fresh = if self.rewind.back.is_some() {
                    self.bench.hear(&frame)
                } else {
                    self.live.take(Origin::Simulation, live::from_simulation(&frame, self.board()), if crate::DEMO { Instant::now() } else { at });
                    let place = frame.place.clone();
                    self.arena.update(cx, |a, cx| a.show(place, cx));
                    self.bench.show(at, frame)
                };
                for (part, message) in fresh {
                    let name = self.bench.circuit.part(part).map_or("Circuit", |p| p.kind.spec().name);
                    self.session.monitor.push(format!("{name}: {message}"), Tone::Warning);
                }
            }
            sim::Event::Ended(why) => {
                let s = &mut self.session;
                s.monitor.push(why, Tone::Error);
                s.link = None;
                s.link_state = LinkState::Closed;
                self.bench.idle();
                self.simulation_over(cx);
            }
        }
    }

    /// Sends a line typed by the user. Returns whether there was a connection.
    pub fn send_line(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(link) = &self.session.link else { return false };
        link.send(text);
        self.session.monitor.push(format!("> {text}"), Tone::Sent);
        cx.notify();
        true
    }

    /// Sends a slider change. Quiet, because dragging sends many.
    pub fn send_tuning(&mut self, command: &str) {
        if let Some(link) = &self.session.link {
            link.send(command);
        }
    }

    /// Sends every slider value, for a board that restarted with older defaults.
    pub fn send_all_tuning(&mut self, cx: &mut Context<Self>) {
        let commands: Vec<String> = self.knobs.iter().map(|k| k.param.command(k.live)).collect();
        for c in commands {
            self.send_tuning(&c);
        }
        cx.notify();
    }

    pub fn copy_log(&self, monitor: bool, window: &mut Window, cx: &mut Context<Self>) {
        let log = if monitor { &self.session.monitor } else { &self.session.output };
        cx.write_to_clipboard(ClipboardItem::new_string(log.text()));
        window.push_notification(Notification::success("Copied to the clipboard."), cx);
    }

    pub fn export_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let csv = self.session.telemetry.to_csv();
        self.export("telemetry.csv", gpui::Task::ready(Some(csv)), window, cx);
    }

    /// Asks where to save a text, and does.
    #[cfg(not(target_family = "wasm"))]
    pub fn export(&mut self, name: &'static str, text: gpui::Task<Option<String>>, window: &mut Window, cx: &mut Context<Self>) {
        // A schematic can be open without a project.
        let beside = self.active_tab().and_then(|t| t.path.parent()).map(|p| p.to_path_buf());
        let Some(folder) = self.project.as_ref().map(|p| p.root.clone()).or(beside) else { return };
        let path = cx.prompt_for_new_path(&folder, Some(name));
        cx.spawn_in(window, async move |this, cx| {
            let Some(text) = text.await else { return };
            let picked = path.await;
            let Ok(Ok(Some(path))) = picked else {
                if let Ok(Err(e)) = picked {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.notify_error(format!("Could not open the save dialog: {e}"), window, cx)
                    });
                }
                return;
            };
            let to = path.clone();
            let result = cx.background_executor().spawn(async move { std::fs::write(&to, text) }).await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => window.push_notification(Notification::success(format!("Exported to {}.", path.display())), cx),
                Err(e) => this.notify_error(format!("Cannot export: {e}"), window, cx),
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plot_leaves_out_the_time_at_a_breakpoint() {
        let mut c = Clock::new();
        let [one, two, five, six] = [1, 2, 5, 6].map(|s| c.began + Duration::from_secs(s));
        c.hold(true, two);
        // The same stop again, and a line that was still on its way.
        c.hold(true, five);
        assert_eq!([one, five].map(|t| c.seconds(t)), [1., 2.]);
        c.hold(false, five);
        assert_eq!(c.seconds(six), 3.);
    }

    #[test]
    fn a_stopped_upload_or_installation_says_what_the_board_may_hold() {
        let (upload, build) = (Task::Tool(Action::Upload), Task::Tool(Action::Build));
        let mut written = Flashing::default();
        assert!(upload.left_behind(written, true).unwrap().contains("old program"));
        written.watch("Writing at 0x00010000... (10 %)");
        for stopped in [true, false] {
            assert!(upload.left_behind(written, stopped).unwrap().contains("only a part of it. Upload again"));
            assert!(Task::Probe.left_behind(written, stopped).unwrap().contains("only a part of it. Install the firmware again"));
            assert_eq!(build.left_behind(written, stopped), None);
        }
    }
}
