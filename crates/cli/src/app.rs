//! State and behaviour of the interactive editor.

use crate::batch::{self, Problem};
use crate::view;
use anyhow::{Context as _, Result, bail};
use solder_core::circuit::{Circuit, Kind};
use solder_core::diagnostics::{self, Diagnostic, Severity};
use solder_core::engine::Frame;
use solder_core::pins::{self, Report};
use solder_core::project::{Node as FileNode, Project};
use solder_core::serial::{self, Link, SIMULATOR};
use solder_core::sim::{self, Simulation};
use solder_core::telemetry::Telemetry;
use solder_core::toolchain::{self, Action, Running, Step};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use termite::{
    EditEvent, EditMode, Editor, Event as Outcome, InputModes, InteractionInput, KeyPhase, KeySymbol, Modifiers, PointerKind, Session,
    SessionOptions, Theme, WidgetOutcome,
};

/// The editor refuses larger documents.
const MAX_FILE: usize = 1 << 20;
const LOG_LINES: usize = 5000;
const POINTS: usize = 4000;
/// Quiet time after typing before the code is checked again.
const SETTLE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Problems,
    Output,
    Monitor,
    Plot,
    Bench,
}

impl Panel {
    pub const ALL: [Panel; 5] = [Panel::Problems, Panel::Output, Panel::Monitor, Panel::Plot, Panel::Bench];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Plain,
    Command,
    Error,
    Warning,
    Success,
    Hint,
}

/// A log and the number of lines ever added, so a view can follow it.
#[derive(Default)]
pub struct Log {
    pub lines: VecDeque<(String, Tone)>,
    pub total: usize,
    /// Goes up when the log is emptied.
    pub cleared: usize,
}

impl Log {
    fn clear(&mut self) {
        self.lines.clear();
        self.cleared += 1;
    }

    fn push(&mut self, text: impl Into<String>, tone: Tone) {
        if self.lines.len() == LOG_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back((text.into(), tone));
        self.total += 1;
    }
}

/// An open file. The text being edited lives in the session under `key`.
pub struct Buffer {
    pub path: PathBuf,
    pub key: u64,
    /// The editor to mount, kept up to date only while the file is in the background.
    pub editor: Editor,
    /// The text last read from or written to disk, with `\n` line ends.
    saved: String,
    crlf: bool,
    pub dirty: bool,
}

#[derive(Clone, PartialEq)]
enum Task {
    Tool(Action),
    Simulate(PathBuf),
}

pub struct Job {
    task: Task,
    pub label: &'static str,
    pub progress: Option<u8>,
    started: Instant,
    running: Running,
}

pub enum Connection {
    Serial(Link),
    Simulation(Simulation),
}

pub enum Incoming {
    Tool(toolchain::Event),
    Serial(serial::Event),
    Simulation(sim::Event),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prompt {
    Find,
    NewFile,
}

/// A question answered by pressing the same key again.
#[derive(Clone, PartialEq, Debug)]
enum Confirm {
    Quit,
    Overwrite(PathBuf),
}

pub struct App {
    pub project: Project,
    pub files: Vec<FileNode>,
    /// Row keys of the file tree, by position.
    pub paths: Vec<PathBuf>,
    pub buffers: Vec<Buffer>,
    pub active: usize,
    pub panel: Panel,
    pub report: Report,
    compiler: Vec<Diagnostic>,
    pub problems: Vec<Problem>,
    pub output: Log,
    pub monitor: Log,
    pub telemetry: Telemetry,
    pub job: Option<Job>,
    pub link: Option<Connection>,
    pub port: Option<String>,
    pub circuit: Option<Circuit>,
    pub pressed: HashSet<u32>,
    pub frame: Option<Frame>,
    warned: Vec<(u32, String)>,
    pub status: Option<(String, Tone)>,
    pub prompt: Option<Prompt>,
    find: String,
    confirm: Option<Confirm>,
    opened_at: Instant,
    pub next_key: u64,
    /// The monitor's input field; a new key gives an empty field.
    pub input: u64,
    /// What the mounted log shows: its panel, how often it was cleared, and the line count.
    pub shown: Option<(Panel, usize, usize)>,
    /// Number of the running job or connection; older events are dropped.
    epoch: [usize; 2],
    tx: Sender<(Instant, usize, Incoming)>,
    rx: Receiver<(Instant, usize, Incoming)>,
    changed_at: Option<Instant>,
    /// Rows of the terminal.
    pub height: u16,
    resized: bool,
    pub quit: bool,
}

pub fn press(key: KeySymbol) -> InteractionInput {
    press_with(key, Modifiers::NONE)
}

pub fn press_with(key: KeySymbol, modifiers: Modifiers) -> InteractionInput {
    InteractionInput::Key { key, phase: KeyPhase::Press, modifiers }
}

pub fn run(project: Project, port: Option<String>) -> Result<()> {
    let mut app = App::new(project, port)?;
    let options = SessionOptions::new().with_input(InputModes::NONE.with_mouse(true).with_paste(true));
    let mut session = Session::open(options, Theme::default()).context("this needs an interactive terminal")?;
    view::prepare(&mut session)?;
    app.show(&mut session)?;
    let main = app.buffers.get(app.active).map(|b| b.key);
    session.focus(main.unwrap_or(view::FILES))?;
    while !app.quit {
        app.fit(session.draw()?.size().rows);
        app.turn(&mut session, Duration::from_millis(30))?;
    }
    // Stop the sketch and free the port before the terminal is restored.
    app.link = None;
    app.job = None;
    session.close()?;
    Ok(())
}

impl App {
    pub fn new(project: Project, port: Option<String>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let mut status = None;
        let circuit = Circuit::load(&project.root, project.board)
            .map_err(|e| status = Some((format!("{e:#}"), Tone::Error)))
            .ok();
        let mut app = Self {
            files: Vec::new(),
            paths: Vec::new(),
            buffers: Vec::new(),
            active: 0,
            panel: Panel::Problems,
            report: Report::default(),
            compiler: Vec::new(),
            problems: Vec::new(),
            output: Log::default(),
            monitor: Log::default(),
            telemetry: Telemetry::new(POINTS),
            job: None,
            link: None,
            port,
            circuit,
            pressed: HashSet::new(),
            frame: None,
            warned: Vec::new(),
            status,
            prompt: None,
            find: String::new(),
            confirm: None,
            opened_at: Instant::now(),
            next_key: view::EDITORS,
            input: view::INPUTS,
            shown: None,
            epoch: [0; 2],
            tx,
            rx,
            changed_at: None,
            height: 24,
            resized: false,
            quit: false,
            project,
        };
        app.read_tree();
        if let Some(main) = app.project.main_file() {
            app.load(&main)?;
        }
        app.analyze(None);
        Ok(app)
    }

    pub fn show(&mut self, session: &mut Session) -> Result<()> {
        view::submit(self, session)?;
        Ok(())
    }

    pub fn fit(&mut self, height: u16) {
        self.resized |= self.height != height;
        self.height = height;
    }

    /// Handles at most one input and everything that arrived in the background.
    pub fn turn(&mut self, session: &mut Session, timeout: Duration) -> Result<()> {
        let mut changed = std::mem::take(&mut self.resized);
        let mut clicked = false;
        if let Some(routed) = session.poll_interaction(timeout)? {
            clicked = matches!(routed.input, InteractionInput::Pointer { pointer: PointerKind::Down(_), .. });
            match routed.outcome {
                Outcome::Action(action) => {
                    self.act(action, session)?;
                    changed = true;
                }
                // Escape. The interrupt key only shows how to quit.
                Outcome::Quit => {
                    self.prompt = None;
                    self.confirm = None;
                    self.status = None;
                    self.show(session)?;
                    self.focus_editor(session)?;
                }
                Outcome::Resized(_) => changed = true,
                _ => {}
            }
        }
        while let Some(event) = session.poll_widget()? {
            changed = true;
            let outcome = match event.outcome {
                // One click opens a file; the arrow keys only move through the tree.
                WidgetOutcome::Cursor { item: Some(item) } if clicked && event.key == view::FILES => {
                    WidgetOutcome::Activated { item }
                }
                other => other,
            };
            self.on_widget(event.key, outcome, session)?;
        }
        while let Ok((at, epoch, event)) = self.rx.try_recv() {
            changed = true;
            self.on_incoming(at, epoch, event);
        }
        if self.changed_at.is_some_and(|t| t.elapsed() >= SETTLE) {
            self.changed_at = None;
            self.analyze(Some(session));
            changed = true;
        }
        if changed {
            self.show(session)?;
        }
        Ok(())
    }

    fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.status = Some((text.into(), tone));
    }

    // ---- Files ----

    fn read_tree(&mut self) {
        fn walk(nodes: &[FileNode], out: &mut Vec<PathBuf>) {
            for n in nodes {
                out.push(n.path.clone());
                walk(&n.children, out);
            }
        }
        self.files = self.project.tree();
        // Files keep their row key while the program runs, so the tree keeps its state.
        let mut now = Vec::new();
        walk(&self.files, &mut now);
        for p in now {
            if !self.paths.contains(&p) {
                self.paths.push(p);
            }
        }
    }

    /// Reads a file into a new buffer, unless it is already open.
    fn load(&mut self, path: &Path) -> Result<usize> {
        if let Some(ix) = self.buffers.iter().position(|b| b.path == path) {
            return Ok(ix);
        }
        let name = self.relative(path);
        let bytes = std::fs::read(path).with_context(|| format!("cannot read {name}"))?;
        if bytes.len() > MAX_FILE {
            bail!("{name} is larger than 1 MB");
        }
        let Ok(raw) = String::from_utf8(bytes) else { bail!("{name} is not a text file") };
        let crlf = raw.contains("\r\n");
        let text = raw.replace("\r\n", "\n");
        let mut editor = Editor::new(EditMode::Document, text.clone());
        // Never save a file back differently than it was read.
        if editor.value() != text {
            bail!("{name} has characters this editor would change");
        }
        view::dress(&mut editor, path);
        go_to(&mut editor, 0, 0);
        self.next_key += 1;
        self.buffers.push(Buffer { path: path.into(), key: self.next_key, editor, saved: text, crlf, dirty: false });
        Ok(self.buffers.len() - 1)
    }

    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.project.root).unwrap_or(path).display().to_string()
    }

    /// Copies the mounted editor back before another one takes its place.
    fn stash(&mut self, session: &Session) {
        if let Some(b) = self.buffers.get_mut(self.active)
            && let Ok(live) = session.widget_value(b.key)
        {
            b.editor = live.clone();
        }
    }

    fn open(&mut self, path: &Path, at: Option<(u32, u32)>, session: &mut Session) -> Result<()> {
        self.stash(session);
        match self.load(path) {
            Ok(ix) => self.active = ix,
            Err(e) => {
                self.say(format!("{e:#}"), Tone::Error);
                return Ok(());
            }
        }
        if let Some((line, column)) = at {
            // A mounted editor keeps its own caret, so show it as a new one.
            self.next_key += 1;
            let b = &mut self.buffers[self.active];
            b.key = self.next_key;
            go_to(&mut b.editor, line, column);
        }
        self.show(session)?;
        self.focus_editor(session)
    }

    pub fn focus_editor(&mut self, session: &mut Session) -> Result<()> {
        let key = self.buffers.get(self.active).map_or(view::FILES, |b| b.key);
        Ok(session.focus(key)?)
    }

    fn text(&self, ix: usize, session: Option<&Session>) -> String {
        let b = &self.buffers[ix];
        let live = session.filter(|_| ix == self.active).and_then(|s| s.widget_value(b.key).ok());
        live.unwrap_or(&b.editor).value().to_string()
    }

    /// Returns whether the file is safely on disk.
    fn save(&mut self, ix: usize, session: &Session) -> bool {
        let text = self.text(ix, Some(session));
        let b = &self.buffers[ix];
        let (path, crlf) = (b.path.clone(), b.crlf);
        let name = self.relative(&path);
        let on_disk = std::fs::read_to_string(&path).map(|t| t.replace("\r\n", "\n"));
        let overwrite = Confirm::Overwrite(path.clone());
        if on_disk.is_ok_and(|t| t != b.saved && t != text) && self.confirm.as_ref() != Some(&overwrite) {
            self.confirm = Some(overwrite);
            self.say(format!("{name} was changed by another program. Ctrl+S again replaces it with yours."), Tone::Warning);
            return false;
        }
        self.confirm = None;
        let bytes = if crlf { text.replace('\n', "\r\n") } else { text.clone() };
        if let Err(e) = std::fs::write(&path, bytes) {
            self.say(format!("Cannot save {name}: {e}"), Tone::Error);
            return false;
        }
        let b = &mut self.buffers[ix];
        b.saved = text;
        b.dirty = false;
        self.say(format!("Saved {name}"), Tone::Success);
        true
    }

    fn save_all(&mut self, session: &Session) -> bool {
        (0..self.buffers.len()).all(|ix| !self.buffers[ix].dirty || self.save(ix, session))
    }

    fn create_file(&mut self, name: &str, session: &mut Session) -> Result<()> {
        let relative = Path::new(name.trim());
        // Only plain names, so nothing lands outside the project.
        let plain = relative.components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if relative.as_os_str().is_empty() || !plain {
            self.say("Type a name inside the project, such as src/motor.h", Tone::Error);
            return Ok(());
        }
        let path = self.project.root.join(relative);
        let made = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::OpenOptions::new().write(true).create_new(true).open(&path));
        match made {
            Ok(_) => {
                self.read_tree();
                self.open(&path, None, session)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => self.open(&path, None, session)?,
            Err(e) => self.say(format!("Cannot create {name}: {e}"), Tone::Error),
        }
        Ok(())
    }

    // ---- Checks ----

    pub fn analyze(&mut self, session: Option<&Session>) {
        let mut files = self.project.sources();
        for ix in 0..self.buffers.len() {
            if let Some(f) = files.iter_mut().find(|f| f.0 == self.buffers[ix].path) {
                f.1 = self.text(ix, session);
            }
        }
        self.report = pins::analyze(&files, self.project.board);
        self.list_problems();
    }

    fn list_problems(&mut self) {
        self.problems = batch::problems(&self.report, &self.compiler, self.circuit.as_ref(), &self.project);
    }

    // ---- Input ----

    fn act(&mut self, action: u64, session: &mut Session) -> Result<()> {
        if action != view::QUIT && action != view::SAVE {
            self.confirm = None;
        }
        match action {
            view::SAVE => {
                if self.active < self.buffers.len() {
                    self.save(self.active, session);
                    self.changed_at = Some(Instant::now());
                }
            }
            view::BUILD => self.start(Action::Build, session),
            view::UPLOAD => self.start(Action::Upload, session),
            view::SIMULATE => self.simulate(session),
            view::CONNECT => self.toggle_monitor(),
            view::PORT => self.next_port(),
            view::RESET => match &self.link {
                Some(Connection::Serial(l)) => l.reset(),
                Some(Connection::Simulation(s)) => s.reset(),
                None => self.say("Nothing is connected to restart.", Tone::Hint),
            },
            view::NEXT_PANEL => {
                let ix = Panel::ALL.iter().position(|p| *p == self.panel).unwrap_or(0);
                self.panel = Panel::ALL[(ix + 1) % Panel::ALL.len()];
                self.show(session)?;
                if let Some(key) = view::panel_focus(self) {
                    session.focus(key)?;
                } else {
                    self.focus_editor(session)?;
                }
            }
            view::FOCUS_FILES => session.focus(view::FILES)?,
            view::NEXT_FILE => {
                if self.buffers.len() > 1 {
                    let path = self.buffers[(self.active + 1) % self.buffers.len()].path.clone();
                    self.open(&path, None, session)?;
                }
            }
            view::FIND | view::NEW_FILE => {
                self.prompt = Some(if action == view::FIND { Prompt::Find } else { Prompt::NewFile });
                self.status = None;
                self.show(session)?;
                session.focus(view::PROMPT)?;
            }
            view::FIND_NEXT => self.find_next(session)?,
            view::RAISE => self.adjust(0.05, session),
            view::LOWER => self.adjust(-0.05, session),
            view::QUIT => {
                let unsaved: Vec<String> =
                    self.buffers.iter().filter(|b| b.dirty).map(|b| self.relative(&b.path)).collect();
                if unsaved.is_empty() || self.confirm == Some(Confirm::Quit) {
                    self.quit = true;
                } else {
                    self.confirm = Some(Confirm::Quit);
                    let names = unsaved.join(", ");
                    self.say(format!("Not saved: {names}. Ctrl+Q again discards the changes."), Tone::Warning);
                }
            }
            a if (view::TABS..view::TABS + 5).contains(&a) => self.panel = Panel::ALL[(a - view::TABS) as usize],
            _ => {}
        }
        Ok(())
    }

    fn on_widget(&mut self, key: u64, outcome: WidgetOutcome, session: &mut Session) -> Result<()> {
        match outcome {
            WidgetOutcome::Edit { event: EditEvent::Submitted(text) } => match key {
                view::PROMPT => {
                    let prompt = self.prompt.take();
                    self.show(session)?;
                    match prompt {
                        Some(Prompt::Find) => {
                            self.find = text;
                            self.find_next(session)?;
                        }
                        Some(Prompt::NewFile) => self.create_file(&text, session)?,
                        None => {}
                    }
                }
                _ => {
                    match &self.link {
                        Some(Connection::Serial(l)) => l.send(&text),
                        Some(Connection::Simulation(s)) => s.send(&text),
                        None => {
                            self.say("Connect a board or start the simulation first.", Tone::Hint);
                            return Ok(());
                        }
                    }
                    self.monitor.push(format!("> {text}"), Tone::Command);
                    self.input += 1;
                    self.show(session)?;
                    session.focus(self.input)?;
                }
            },
            WidgetOutcome::Edit { event: EditEvent::Changed | EditEvent::Cut(_) } => {
                self.confirm = None;
                if let Some(ix) = self.buffers.iter().position(|b| b.key == key) {
                    let dirty = session.widget_value(key).is_ok_and(|e| e.value() != self.buffers[ix].saved);
                    self.buffers[ix].dirty = dirty;
                    self.changed_at = Some(Instant::now());
                    self.status = None;
                }
            }
            WidgetOutcome::Activated { item } => match key {
                view::FILES => {
                    let path = self.paths.get((item - view::PATHS) as usize).cloned();
                    if let Some(path) = path.filter(|p| p.is_file()) {
                        self.open(&path, None, session)?;
                    }
                }
                view::PROBLEMS => {
                    let at = self.problems.get((item - view::ITEMS) as usize).and_then(|p| p.at.clone());
                    match at {
                        Some((path, line, column)) => self.open(&path, Some((line, column)), session)?,
                        None => self.say("Circuit problems are fixed in circuit.json, or on the canvas of the desktop app.", Tone::Hint),
                    }
                }
                view::BENCH => self.toggle_button((item - view::ITEMS) as u32),
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn find_next(&mut self, session: &mut Session) -> Result<()> {
        if self.find.is_empty() || self.buffers.is_empty() {
            return Ok(());
        }
        let text = self.text(self.active, Some(session)).to_ascii_lowercase();
        let needle = self.find.to_ascii_lowercase();
        let key = self.buffers[self.active].key;
        let from = session.widget_value(key).map_or(0, |e| e.selection().end);
        let found = text[from..].find(&needle).map(|i| i + from).or_else(|| text.find(&needle));
        let Some(start) = found else {
            self.say(format!("\"{}\" is not in this file.", self.find), Tone::Hint);
            return self.focus_editor(session);
        };
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        let line = text[..start].matches('\n').count() as u32;
        let column = text[line_start..start].chars().count() as u32;
        let path = self.buffers[self.active].path.clone();
        self.open(&path, Some((line, column)), session)?;
        // Select the match, so the next search starts after it.
        for _ in needle.chars() {
            session.inject_interaction(press_with(KeySymbol::Right, Modifiers::SHIFT))?;
        }
        Ok(())
    }

    // ---- Build, upload and simulation ----

    fn start(&mut self, action: Action, session: &Session) {
        if let Some(job) = &self.job {
            return job.running.cancel();
        }
        if action == Action::Upload {
            if self.port.is_none() {
                self.port = serial::ports().into_iter().find(|p| p.likely_esp).map(|p| p.name);
            }
            match self.port.as_deref() {
                None => return self.say("No ESP32 found. Plug one in with a data-capable USB cable.", Tone::Error),
                Some(SIMULATOR) => return self.say("The simulated motor only plays data. Ctrl+P chooses a real board.", Tone::Error),
                _ => {}
            }
        }
        if !self.save_all(session) {
            return;
        }
        self.begin();
        match toolchain::steps(&self.project, self.project.board, action, self.port.as_deref()) {
            Ok(steps) => {
                if action == Action::Upload && matches!(self.link, Some(Connection::Serial(_))) {
                    self.disconnect();
                }
                self.run_job(Task::Tool(action), action.label(), steps);
            }
            Err(m) => {
                self.output.push(format!("{} is not installed.", m.tool), Tone::Error);
                self.output.push(m.install, Tone::Hint);
            }
        }
    }

    fn begin(&mut self) {
        self.panel = Panel::Output;
        self.output.clear();
        self.compiler.clear();
        self.list_problems();
        self.status = None;
    }

    fn sender<T: 'static>(&mut self, slot: usize, wrap: fn(T) -> Incoming) -> impl Fn(T) + Send + Sync + 'static {
        self.epoch[slot] += 1;
        let (tx, epoch) = (self.tx.clone(), self.epoch[slot]);
        move |e| drop(tx.send((Instant::now(), epoch, wrap(e))))
    }

    fn run_job(&mut self, task: Task, label: &'static str, steps: Vec<Step>) {
        let send = self.sender(0, Incoming::Tool);
        let running = toolchain::run(steps, self.project.root.clone(), send);
        self.job = Some(Job { task, label, progress: None, started: Instant::now(), running });
    }

    fn simulate(&mut self, session: &Session) {
        if matches!(self.link, Some(Connection::Simulation(_))) {
            return self.disconnect();
        }
        if let Some(job) = &self.job {
            return job.running.cancel();
        }
        // The desktop app may have changed the wiring since.
        match Circuit::load(&self.project.root, self.project.board) {
            Ok(c) => self.circuit = Some(c),
            Err(e) => return self.say(format!("{e:#}"), Tone::Error),
        }
        if !self.save_all(session) {
            return;
        }
        self.begin();
        match sim::plan(&self.project) {
            Ok(plan) => self.run_job(Task::Simulate(plan.program), "Simulation build", plan.steps),
            Err(why) => self.output.push(batch::unavailable(why), Tone::Error),
        }
    }

    fn attach(&mut self) {
        self.telemetry.clear();
        self.frame = None;
        self.warned.clear();
        self.pressed.clear();
        self.opened_at = Instant::now();
        self.panel = Panel::Monitor;
    }

    pub fn disconnect(&mut self) {
        self.epoch[1] += 1;
        if self.link.take().is_some() {
            self.monitor.push("Disconnected.", Tone::Hint);
        }
        self.frame = None;
    }

    fn toggle_monitor(&mut self) {
        if self.link.is_some() {
            return self.disconnect();
        }
        if self.job.as_ref().is_some_and(|j| j.task == Task::Tool(Action::Upload)) {
            return self.say("The upload is using the port. Try again when it finishes.", Tone::Hint);
        }
        if self.port.is_none() {
            self.port = serial::ports().into_iter().find(|p| p.likely_esp).map(|p| p.name);
        }
        let Some(port) = self.port.clone() else {
            return self.say("No ESP32 found. F5 simulates one; Ctrl+P chooses another port.", Tone::Error);
        };
        self.attach();
        let send = self.sender(1, Incoming::Serial);
        self.link = Some(Connection::Serial(Link::open(&port, 115200, send)));
    }

    fn next_port(&mut self) {
        if self.link.is_some() || self.job.is_some() {
            return self.say("Stop what is running before changing the port.", Tone::Hint);
        }
        let mut names: Vec<String> = serial::ports().into_iter().map(|p| p.name).collect();
        names.push(SIMULATOR.into());
        let now = self.port.as_ref().and_then(|p| names.iter().position(|n| n == p));
        let next = names[now.map_or(0, |i| (i + 1) % names.len())].clone();
        self.say(format!("Port: {}", view::port_name(&next)), Tone::Plain);
        self.port = Some(next);
    }

    fn on_incoming(&mut self, at: Instant, epoch: usize, event: Incoming) {
        let slot = if matches!(event, Incoming::Tool(_)) { 0 } else { 1 };
        if epoch != self.epoch[slot] {
            return;
        }
        match event {
            Incoming::Tool(toolchain::Event::Line(l)) => self.on_output(l),
            Incoming::Tool(toolchain::Event::Finished(r)) => self.on_finished(r),
            Incoming::Serial(serial::Event::Connected) => {
                let name = self.port.as_deref().map(view::port_name).unwrap_or_default();
                self.monitor.push(format!("Connected to {name} at 115200 baud."), Tone::Success);
            }
            Incoming::Serial(serial::Event::Line(l)) | Incoming::Simulation(sim::Event::Line(l)) => self.on_line(at, l),
            Incoming::Serial(serial::Event::Lost(why)) | Incoming::Simulation(sim::Event::Ended(why)) => {
                self.monitor.push(why, Tone::Error);
                self.link = None;
                self.frame = None;
            }
            Incoming::Simulation(sim::Event::Pixel(..)) => {}
            Incoming::Simulation(sim::Event::Frame(f)) => {
                for a in &f.alerts {
                    if !self.warned.contains(a) {
                        let name = self.circuit.as_ref().and_then(|c| c.part(a.0)).map_or("Circuit", |p| p.kind.spec().name);
                        self.monitor.push(format!("{name}: {}", a.1), Tone::Warning);
                        self.warned.push(a.clone());
                    }
                }
                self.frame = Some(f);
            }
        }
    }

    fn on_line(&mut self, at: Instant, line: String) {
        self.telemetry.push_line(at.saturating_duration_since(self.opened_at).as_secs_f64(), &line);
        let hint = diagnostics::explain(&line);
        self.monitor.push(line, Tone::Plain);
        if let Some(h) = hint {
            self.monitor.push(h, Tone::Hint);
        }
    }

    fn on_output(&mut self, line: String) {
        if let (Some(p), Some(job)) = (diagnostics::progress(&line), &mut self.job) {
            job.progress = Some(p);
        }
        let tone = match diagnostics::parse(&line) {
            _ if line.starts_with("$ ") => Tone::Command,
            Some(d) if d.severity == Severity::Error => Tone::Error,
            Some(_) => Tone::Warning,
            None if line.starts_with("error") || line.contains("fatal error") => Tone::Error,
            None => Tone::Plain,
        };
        if let Some(d) = diagnostics::in_project(&line, &self.project.root)
            && !self.compiler.contains(&d)
        {
            self.compiler.push(d);
        }
        let hint = diagnostics::explain(&line);
        self.output.push(line, tone);
        if let Some(h) = hint {
            self.output.push(h, Tone::Hint);
        }
    }

    fn on_finished(&mut self, result: Option<bool>) {
        let Some(job) = self.job.take() else { return };
        let seconds = job.started.elapsed().as_secs_f32();
        self.list_problems();
        self.read_tree();
        match result {
            Some(true) => self.output.push(format!("{} finished in {seconds:.1} s.", job.label), Tone::Success),
            Some(false) => {
                self.output.push(format!("{} failed.", job.label), Tone::Error);
                if self.compiler.iter().any(|d| d.severity == Severity::Error) {
                    self.panel = Panel::Problems;
                }
            }
            None => self.output.push(format!("{} cancelled.", job.label), Tone::Warning),
        }
        if result != Some(true) {
            return;
        }
        match job.task {
            Task::Simulate(program) => {
                let Some(circuit) = self.circuit.clone() else { return };
                self.disconnect();
                self.attach();
                self.monitor.push(format!("Running on a simulated {}.", self.project.board.name), Tone::Success);
                let send = self.sender(1, Incoming::Simulation);
                self.link = Some(Connection::Simulation(Simulation::start(program, circuit, self.project.board, send)));
            }
            Task::Tool(Action::Upload) if self.link.is_none() => self.toggle_monitor(),
            Task::Tool(_) => {}
        }
    }

    // ---- Bench ----

    fn toggle_button(&mut self, id: u32) {
        let Some(part) = self.circuit.as_ref().and_then(|c| c.part(id)) else { return };
        let Some(Connection::Simulation(s)) = &self.link else {
            return self.say("Start the simulation with F5 first.", Tone::Hint);
        };
        if part.kind != Kind::Button {
            return;
        }
        if !self.pressed.remove(&id) {
            self.pressed.insert(id);
        }
        s.set_pressed(self.pressed.clone());
    }

    /// Turns the knob selected on the bench by a share of its range.
    fn adjust(&mut self, share: f64, session: &Session) {
        let id = view::selected_part(session);
        let Some(circuit) = &mut self.circuit else { return };
        let Some(part) = id.and_then(|id| circuit.part_mut(id)) else { return };
        let Some(v) = part.kind.spec().value.as_ref().filter(|v| v.live) else { return };
        part.value = (part.value + share * (v.max - v.min)).clamp(v.min, v.max);
        if let Some(Connection::Simulation(s)) = &self.link {
            s.set_circuit(circuit.clone());
        }
    }
}

/// Moves the caret with the editor's own keys, so undo history is kept.
fn go_to(editor: &mut Editor, line: u32, column: u32) {
    let above = editor.value()[..editor.cursor()].matches('\n').count() as u32;
    let (step, count) = if above > line { (KeySymbol::Up, above - line) } else { (KeySymbol::Down, line - above) };
    for _ in 0..count {
        editor.handle_input(&press(step.clone()));
    }
    editor.handle_input(&press(KeySymbol::Home));
    for _ in 0..column {
        editor.handle_input(&press(KeySymbol::Right));
    }
}
