//! Builds, uploads and the serial connection.

use crate::log::{Log, Tone};
use crate::workspace::{BottomTab, Build, Simulate, ToggleConnection, Upload, Workspace};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{ClipboardItem, Context, Entity, Window};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use gpui_component::notification::Notification;
use solder_core::diagnostics::{self, Usage};
use solder_core::pins::Severity;
use solder_core::project::Kind;
use solder_core::serial::{self, Link, Port, SIMULATOR};
use solder_core::sim::{self, Simulation};
use solder_core::telemetry::Telemetry;
use solder_core::toolchain::{self, Action, Running, Step};
use std::path::PathBuf;
use std::time::{Duration, Instant};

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
    Simulate(PathBuf),
}

impl Task {
    pub fn label(&self) -> &'static str {
        match self {
            Task::Tool(a) => a.label(),
            Task::Simulate(_) => "Simulation build",
        }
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
    /// Reopen the port once the upload that needed it has finished.
    reconnect: bool,
    /// Events from older jobs and links carry an older number and are ignored.
    epoch: usize,
    link_epoch: usize,

    pub monitor: Log,
    pub input: Entity<InputState>,
    pub telemetry: Telemetry,
    pub paused: bool,
    opened_at: Instant,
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
            reconnect: false,
            epoch: 0,
            link_epoch: 0,
            monitor: Log::new(),
            input,
            telemetry: Telemetry::new(POINTS),
            paused: false,
            opened_at: Instant::now(),
        }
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

    pub fn port_label(&self) -> String {
        if self.simulation().is_some() {
            return "Simulated ESP32".into();
        }
        match self.port.as_deref() {
            Some(SIMULATOR) => "Simulated motor".into(),
            Some(p) => p.trim_start_matches("/dev/").into(),
            None => "No board".into(),
        }
    }
}

/// Takes everything already queued after `first`, so bursts cost one redraw.
fn drain<T>(first: T, rx: &mut UnboundedReceiver<T>) -> Vec<T> {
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
        let s = &mut self.session;
        s.epoch += 1;
        s.link_epoch += 1;
        s.job = None;
        s.link = None;
        s.link_state = LinkState::Closed;
        s.reconnect = false;
        s.usage = Usage::default();
        s.output.clear();
        s.monitor.clear();
        s.telemetry.clear();
        self.bench.idle();
    }

    pub fn watch_ports(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let ports = cx.background_executor().spawn(async { serial::ports() }).await;
                let alive = this.update(cx, |this, cx| {
                    let s = &mut this.session;
                    if s.ports == ports {
                        return;
                    }
                    let gone = |p: &String| p != SIMULATOR && !ports.iter().any(|x| x.name == *p);
                    if s.port.as_ref().is_some_and(gone) && s.link.is_none() && s.job.is_none() {
                        s.port = None;
                    }
                    if s.port.is_none() {
                        s.port = ports.iter().find(|p| p.likely_esp).map(|p| p.name.clone());
                    }
                    s.ports = ports;
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
        })
        .detach();
    }

    // ---- Build and upload ----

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

    pub fn start(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        if self.session.job.is_some() {
            return;
        }
        let port = self.session.port.clone().filter(|p| p != SIMULATOR);
        if action == Action::Upload && port.is_none() {
            let why = if self.session.port.is_some() {
                "The simulated motor only plays data. Choose a real board to upload."
            } else {
                "No board found. Plug one in with a data-capable USB cable, then choose its port."
            };
            return self.notify_error(why, window, cx);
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
            Err(m) => {
                s.output.push(format!("{} is not installed.", m.tool), Tone::Error);
                s.output.push(m.install, Tone::Hint);
                return;
            }
        };
        if action == Action::Upload && matches!(s.link, Some(Connection::Serial(_))) {
            if let Some(link) = s.link.take() {
                link.close();
            }
            s.link_state = LinkState::Closed;
            s.link_epoch += 1;
            s.reconnect = true;
        }
        self.run_job(Task::Tool(action), steps, project.root, window, cx);
    }

    fn run_job(&mut self, task: Task, steps: Vec<Step>, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.session;
        let (tx, mut rx) = unbounded();
        let running = toolchain::run(steps, root, move |e| drop(tx.unbounded_send(e)));
        s.job = Some(Job { task, progress: None, started: Instant::now(), running });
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
        let s = &mut self.session;
        s.usage.update(&line);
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
        if let Some(p) = &self.project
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
        self.show_diagnostics(cx);
        if let (Task::Simulate(program), Some(true)) = (job.task, result) {
            self.launch(program, window, cx);
        }
        if std::mem::take(&mut self.session.reconnect) {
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
        if self.session.simulation().is_some() {
            self.session.port = Some(port);
            return cx.notify();
        }
        let was_open = self.session.link.is_some();
        self.disconnect(cx);
        self.session.port = Some(port);
        if was_open {
            self.connect(window, cx);
        }
        cx.notify();
    }

    pub fn set_baud(&mut self, baud: u32, window: &mut Window, cx: &mut Context<Self>) {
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
        if self.session.uploading() {
            return self.notify_error("The upload is using the port. Try again when it finishes.", window, cx);
        }
        if self.session.port.is_none() {
            return self.notify_error(
                "No board found. Plug one in, or choose the simulated motor from the port menu.", window, cx);
        }
        if !matches!(self.bottom, BottomTab::Monitor | BottomTab::Plotter) {
            self.bottom = BottomTab::Monitor;
        }
        self.connect(window, cx);
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.session.port.clone() else { return };
        let baud = self.session.baud;
        self.attach(window, cx, move |send| {
            Connection::Serial(Link::open(&port, baud, move |e| send(Incoming::Serial(e))))
        });
    }

    /// Opens a connection and feeds what it reports to the monitor, plot and bench.
    fn attach(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(Box<dyn Fn(Incoming) + Send + Sync>) -> Connection,
    ) {
        let s = &mut self.session;
        s.link_epoch += 1;
        let epoch = s.link_epoch;
        s.telemetry.clear();
        s.paused = false;
        s.opened_at = Instant::now();
        s.link_state = LinkState::Opening;
        let (tx, mut rx) = unbounded();
        // Stamped on arrival, so batching does not distort the plot.
        s.link = Some(open(Box::new(move |e| drop(tx.unbounded_send((Instant::now(), e))))));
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
                            Incoming::Serial(e) => this.on_serial(at, e),
                            Incoming::Simulation(e) => this.on_simulation(at, e),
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
        if let Some(link) = self.session.link.take() {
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
        let time = at.saturating_duration_since(s.opened_at).as_secs_f64();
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
            return self.disconnect(cx);
        }
        let Some(project) = self.project.clone() else { return };
        if self.session.job.is_some() || !self.save_all(window, cx) {
            return;
        }
        self.compiler.clear();
        self.show_diagnostics(cx);
        self.session.output.clear();
        cx.notify();
        match sim::plan(&project) {
            Ok(plan) => self.run_job(Task::Simulate(plan.program), plan.steps, project.root, window, cx),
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

    fn launch(&mut self, program: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect(cx);
        self.bench.idle();
        self.show_circuit = true;
        if !matches!(self.bottom, BottomTab::Monitor | BottomTab::Plotter) {
            self.bottom = BottomTab::Monitor;
        }
        let (circuit, board) = (self.bench.circuit.clone(), self.board());
        self.attach(window, cx, move |send| {
            Connection::Simulation(Simulation::start(program, circuit, board, move |e| send(Incoming::Simulation(e))))
        });
        self.session.link_state = LinkState::Open;
        self.session.monitor.push("Simulation started.", Tone::Success);
    }

    fn on_simulation(&mut self, at: Instant, event: sim::Event) {
        match event {
            sim::Event::Line(line) => self.on_line(at, line),
            sim::Event::Pixel(gpio, rgb) => self.bench.pixel = Some((gpio, rgb)),
            sim::Event::Frame(frame) => {
                for (part, message) in self.bench.show(at, frame) {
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
        let Some(p) = &self.project else { return };
        let csv = self.session.telemetry.to_csv();
        let path = cx.prompt_for_new_path(&p.root, Some("telemetry.csv"));
        cx.spawn_in(window, async move |this, cx| {
            let picked = path.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(path))) => match std::fs::write(&path, csv) {
                    Ok(()) => window.push_notification(
                        Notification::success(format!("Exported to {}.", path.display())), cx),
                    Err(e) => this.notify_error(format!("Cannot export: {e}"), window, cx),
                },
                Ok(Err(e)) => this.notify_error(format!("Could not open the save dialog: {e}"), window, cx),
                _ => {}
            });
        })
        .detach();
    }
}
