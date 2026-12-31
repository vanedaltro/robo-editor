//! State and behaviour of the interactive editor.

use crate::actions;
use crate::assistant::{self, Assistant};
use crate::batch::{self, Problem};
use crate::circuit::Sheet;
use crate::knobs::{Knob, Sliders};
use crate::language::Language;
use crate::marks::Marks;
use crate::panel::Scope;
use crate::picker::{Item, Pick, Popup};
use crate::schematic::{self, Desk};
use crate::screens::Shown;
use crate::stepping::{Planned, Stepping};
use crate::{projects, terminal, view};
use anyhow::{Context as _, Result, bail};
use solder_core::circuit::{Circuit, Kind};
use solder_core::diagnostics::{self, Diagnostic, Severity};
use solder_core::engine::Frame;
use solder_core::live::Pins;
use solder_core::machine::{self, Machine};
use solder_core::lsp::{Position, Span, is_foreign};
use solder_core::pins::{self, Report};
use solder_core::project::{Node as FileNode, Project};
use solder_core::debug::{self, Command};
use solder_core::serial::{self, BAUD_RATES, Link, SIMULATED_BOARD, SIMULATOR};
use solder_core::sim::{self, Simulation};
use solder_core::telemetry::Telemetry;
use solder_core::trial::Aim;
use solder_core::toolchain::{self, Action, Flashing, Interrupts, Running, Step};
use solder_core::tune;
use std::collections::{HashSet, VecDeque};
use std::io::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use termite::widget_api::WidgetHandle;
use termite::{
    EditEvent, EditMode, Editor, Event as Outcome, InputModes, InteractionInput, KeyPhase, KeySymbol, Layer, Modifiers, PointerKind, Session,
    SessionOptions, Size, Theme, WidgetOutcome,
};

/// The editor refuses larger documents.
pub const MAX_FILE: usize = 1 << 20;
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
    Scope,
    Bench,
    Tune,
    Debug,
    Ask,
}

impl Panel {
    pub const ALL: [Panel; 9] =
        [Panel::Problems, Panel::Output, Panel::Monitor, Panel::Plot, Panel::Scope, Panel::Bench, Panel::Tune, Panel::Debug, Panel::Ask];
}

/// What fills the screen above the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    /// The file tree and the text.
    Code,
    Circuit,
    /// The simulated displays and the live pins.
    Screens,
    /// The robot's world, as a plan or in 3D.
    World,
    /// Schematics for SPICE.
    Schematic,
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
    pub fn clear(&mut self) {
        self.lines.clear();
        self.cleared += 1;
    }

    pub fn push(&mut self, text: impl Into<String>, tone: Tone) {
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
    pub saved: String,
    /// The same text as it is on disk, with the line ends it has there.
    raw: String,
    pub dirty: bool,
    /// The text when the marks were last moved.
    pub seen: String,
    /// The first line to show when the file is mounted again. By default the caret is mid-screen.
    pub scroll: Option<u16>,
}

pub enum Task {
    Tool(Action),
    Simulate(PathBuf),
    /// A build that the debugger waits for.
    Debug(Box<Planned>),
}

pub struct Job {
    task: Task,
    pub label: &'static str,
    pub progress: Option<u8>,
    started: Instant,
    running: Running,
    written: Flashing,
}

impl Job {
    pub fn uploads(&self) -> bool {
        matches!(self.task, Task::Tool(Action::Upload))
    }

    /// Whether this only prepares a simulation.
    pub fn simulates(&self) -> bool {
        matches!(self.task, Task::Simulate(_))
    }
}

pub enum Connection {
    Serial(Link),
    Simulation(Simulation),
}

pub enum Incoming {
    Tool(toolchain::Event),
    Serial(serial::Event),
    Simulation(sim::Event),
    Planned(Result<Planned, debug::Unavailable>),
    Debugger(debug::Event),
    Assistant(assistant::Say),
    Spice(solder_core::spice::Event),
    Trials(crate::trial::Said),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prompt {
    /// A number for the robot builder.
    Robot(&'static str),
    Find,
    NewFile,
    /// The value of a part.
    Value(u32),
    /// A place in the circuit.
    GoTo,
    /// A place to put a scope probe on.
    Probe,
    Line,
    /// Words to look for in all files.
    Search,
    Replace,
    ReplaceWith,
    /// An expression to show at every stop.
    Watch,
    /// When a breakpoint counts, a new value, and pins to stop at.
    Rule,
    SetValue,
    Pins,
    /// The folder of a new project, or of one that exists.
    NewProject,
    Folder,
    /// The file of a new schematic, made from an example or empty.
    NewSchematic(Option<&'static str>),
    /// A part or net to go to.
    FindPart,
    NetName,
    /// An expression over the results of a simulation.
    AddCurve,
    /// The file for the points of the curves.
    ExportCurves,
    NewSheet,
    /// The name and pins of a new block in this language.
    NewBlock(solder_core::syntax::Language),
    /// Numbers of what is chosen in the world.
    World,
}

/// A question answered by pressing the same key again.
#[derive(Clone, PartialEq, Debug)]
enum Confirm {
    Quit,
    Overwrite(PathBuf),
    /// Closing a file and losing its changes.
    Discard(PathBuf),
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
    pub compiler: Vec<Diagnostic>,
    pub problems: Vec<Problem>,
    pub output: Log,
    pub monitor: Log,
    /// Lines of the monitor before this connection.
    pub begun: usize,
    /// The conversation with the assistant.
    pub talked: Log,
    pub assistant: Assistant,
    pub telemetry: Telemetry,
    pub job: Option<Job>,
    pub trials: Option<crate::trial::Trials>,
    /// What the real robot did, to compare with.
    pub measured: Option<solder_core::reality::Recording>,
    pub link: Option<Connection>,
    pub port: Option<String>,
    pub baud: u32,
    pub view: View,
    pub circuit: Option<Circuit>,
    pub sheet: Sheet,
    pub screens: Shown,
    pub arena: crate::world::Arena,
    /// What is chosen in the robot builder, until it is built.
    pub robot: Option<solder_core::robot::Plan>,
    pub desk: Desk,
    pub knobs: Vec<Knob>,
    /// The slider the keys move.
    pub knob: usize,
    pub sliders: WidgetHandle<Sliders>,
    pub pressed: HashSet<u32>,
    /// The moment of the simulation on screen: the present one, or an earlier one.
    pub frame: Option<Frame>,
    pub rewind: crate::rewind::Rewind,
    /// The state of the board's pins now, simulated or reported. Empty if unknown.
    pub pins: Pins,
    pub scope: Scope,
    warned: HashSet<(u32, String)>,
    pub language: Language,
    pub status: Option<(String, Tone)>,
    pub prompt: Option<Prompt>,
    pub popup: Popup,
    pub marks: Marks,
    pub debug: Stepping,
    /// Text to replace everywhere, with how often and in how many files it is.
    pub replacing: Option<(String, usize, usize)>,
    /// The new project whose folder is being asked for.
    pub wanted: Option<projects::Wanted>,
    /// Opened projects go to the list of recent ones. Off in tests.
    pub remembers: bool,
    pub find: String,
    confirm: Option<Confirm>,
    opened_at: Instant,
    pub next_key: u64,
    /// The monitor's input field; a new key gives an empty field.
    pub input: u64,
    /// What the mounted log shows: its panel, how often it was cleared, and the line count.
    pub shown: Option<(Panel, usize, usize)>,
    /// Number of the running job or connection; older events are dropped.
    epoch: [usize; 6],
    tx: Sender<(Instant, usize, Incoming)>,
    rx: Receiver<(Instant, usize, Incoming)>,
    pub changed_at: Option<Instant>,
    /// Files of code changed beside a state machine that was saved.
    machine_written: bool,
    /// Columns and rows of the terminal.
    pub width: u16,
    pub height: u16,
    /// What had focus when the key hints were drawn.
    focused: Option<u64>,
    resized: bool,
    pub quit: bool,
}

pub fn press(key: KeySymbol) -> InteractionInput {
    press_with(key, Modifiers::NONE)
}

pub fn press_with(key: KeySymbol, modifiers: Modifiers) -> InteractionInput {
    InteractionInput::Key { key, phase: KeyPhase::Press, modifiers }
}

pub fn run(project: Project, port: Option<String>, start: assistant::Start) -> Result<()> {
    let mut app = App::new(project, port)?;
    if !start.rest.lost.is_empty() {
        app.output.push(format!("Too long to pass on from your environment: {}.", start.rest.lost.join(", ")), Tone::Hint);
    }
    app.assistant = Assistant::of_user(start);
    app.start_language();
    app.remembers = true;
    app.remember();
    app.mention_rescued();
    let options = SessionOptions::new().with_input(InputModes::NONE.with_mouse(true).with_paste(true));
    // A closed terminal must not leave an upload running that nobody sees.
    let _held = Interrupts::catch();
    let mut session = Session::open(options, Theme::default()).context("this needs an interactive terminal")?;
    terminal::watch();
    let ran = terminal::guarded(|| app.live(&mut session));
    // Nobody could be asked, as after a lost connection or a crash.
    let rescued = if app.quit { None } else { terminal::rescue(&app, &session) };
    // Stop the sketch and free the port before the terminal is restored.
    app.disconnect();
    app.debugging_over();
    app.assistant.leave();
    let left = app.end_job();
    let closed = session.close();
    // After a lost connection there is nobody to read this, which is no error.
    let mut tell = |line: String| drop(writeln!(std::io::stderr(), "{line}"));
    left.into_iter().for_each(&mut tell);
    if let Some(folder) = rescued {
        tell(format!("Your unsaved text is in {}", folder.display()));
    }
    let said = terminal::said();
    said.iter().for_each(|l| tell(l.clone()));
    match ran {
        Some(ran) => ran.and(closed.map_err(Into::into)),
        None => bail!("Solder stopped because of a mistake in Solder itself, described above"),
    }
}

impl App {
    /// The editor from its first picture to its end.
    fn live(&mut self, session: &mut Session) -> Result<()> {
        self.screens.dots = terminal::suit(session)? == termite::ColorDepth::Monochrome;
        self.desk.suit(&std::env::var("TERM").unwrap_or_default());
        view::prepare(session)?;
        self.show(session)?;
        self.focus_editor(session)?;
        let mut draw = true;
        while !self.quit && !terminal::gone() && toolchain::interrupted().is_none() {
            // Every drawing moves the terminal's cursor, so an idle editor
            // draws nothing: over a slow connection even that adds up.
            if draw {
                self.paint_marks(session)?;
                self.fit(session.draw()?.size());
            }
            draw = self.turn(session, Duration::from_millis(30))? || self.resized;
            // For the test of what a crash leaves behind.
            #[cfg(debug_assertions)]
            if std::env::var_os("SOLDER_TEST_PANIC").is_some() && self.buffers.iter().any(|b| b.dirty) {
                panic!("asked for by a test");
            }
        }
        Ok(())
    }

    pub fn new(project: Project, port: Option<String>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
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
            begun: 0,
            talked: Log::default(),
            assistant: Assistant::new(Default::default(), None),
            telemetry: Telemetry::new(POINTS),
            job: None,
            link: None,
            port,
            baud: 115200,
            view: View::Code,
            circuit: None,
            sheet: Sheet::new(project.board),
            screens: Shown::default(),
            arena: Default::default(),
            robot: None,
            desk: Desk::default(),
            knobs: Vec::new(),
            knob: 0,
            sliders: WidgetHandle::new(Sliders::default()),
            pressed: HashSet::new(),
            frame: None,
            rewind: Default::default(),
            trials: None,
            measured: None,
            pins: Pins::new(),
            scope: Scope::default(),
            warned: HashSet::new(),
            language: Language::default(),
            status: None,
            prompt: None,
            popup: Popup::default(),
            marks: Marks::default(),
            debug: Stepping::default(),
            replacing: None,
            wanted: None,
            remembers: false,
            find: String::new(),
            confirm: None,
            opened_at: Instant::now(),
            next_key: view::EDITORS,
            input: view::INPUTS,
            shown: None,
            epoch: [0; 6],
            tx,
            rx,
            changed_at: None,
            machine_written: false,
            width: 80,
            height: 24,
            focused: None,
            resized: false,
            quit: false,
            project,
        };
        app.marks.restore(&app.project.root);
        app.read_tree();
        app.load_circuit();
        app.load_measured();
        app.load_world();
        if let Some(main) = app.project.main_file() {
            app.load(&main)?;
        }
        app.analyze(None);
        Ok(app)
    }

    /// What lies over the screen: a question first, or a list to choose from.
    pub fn layer(&self) -> Option<Layer> {
        self.assistant.layer(self.width, self.height).or_else(|| self.popup.layer(self.width, self.height))
    }

    pub fn show(&mut self, session: &mut Session) -> Result<()> {
        self.follow_probes();
        view::submit(self, session)?;
        Ok(())
    }

    pub fn fit(&mut self, size: Size) {
        self.resized |= (self.width, self.height) != (size.columns, size.rows);
        (self.width, self.height) = (size.columns, size.rows);
    }

    /// Handles at most one input and everything that arrived in the background.
    /// Returns whether the screen may look different now.
    pub fn turn(&mut self, session: &mut Session, timeout: Duration) -> Result<bool> {
        let mut changed = std::mem::take(&mut self.resized);
        let (mut clicked, mut touched) = (false, false);
        if let Some(routed) = session.poll_interaction(timeout)? {
            touched = true;
            if let InteractionInput::Pointer { column, row, pointer: PointerKind::Down(_), .. } = routed.input {
                clicked = true;
                if self.popup.open && !self.popup.covers(column, row, self.width, self.height) {
                    self.close_picker(session)?;
                }
                if let Some(line) = self.margin_line(column, row, session) {
                    self.toggle_breakpoint(Some(line), session);
                    changed = true;
                }
            }
            match routed.outcome {
                Outcome::Action(action) => {
                    self.act(action, session)?;
                    changed = true;
                }
                // Escape. The interrupt key only shows how to quit.
                Outcome::Quit => {
                    self.prompt = None;
                    self.language.close_list();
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
            self.on_incoming(at, epoch, event, session)?;
        }
        changed |= self.poll_language(session)?;
        changed |= self.follow_code();
        changed |= self.watch_circuit() | self.follow_circuit_file(session)?;
        if self.changed_at.is_some_and(|t| t.elapsed() >= SETTLE) {
            self.changed_at = None;
            self.analyze(Some(session));
            changed = true;
        }
        changed |= std::mem::replace(&mut self.focused, session.focused_key()) != session.focused_key();
        if changed {
            self.show(session)?;
            // A new simulation has no past yet, so its bar is gone, and the focus with it.
            if self.focused == Some(view::TIME) && !self.has_time_bar() {
                self.focus_editor(session)?;
            }
        }
        Ok(changed || touched)
    }

    pub fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.status = Some((text.into(), tone));
    }

    // ---- Files ----

    pub fn read_tree(&mut self) {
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
    pub fn load(&mut self, path: &Path) -> Result<usize> {
        if let Some(ix) = self.buffers.iter().position(|b| b.path == path) {
            return Ok(ix);
        }
        let name = self.relative(path);
        let bytes = std::fs::read(path).with_context(|| format!("cannot read {name}"))?;
        if bytes.len() > MAX_FILE {
            bail!("{name} is larger than 1 MB");
        }
        let Ok(raw) = String::from_utf8(bytes) else { bail!("{name} is not a text file") };
        let text = raw.replace("\r\n", "\n");
        let mut editor = Editor::new(EditMode::Document, text.clone());
        // Never save a file back differently than it was read.
        if editor.value() != text {
            bail!("{name} has characters this editor would change");
        }
        view::dress(&mut editor, path);
        go_to(&mut editor, 0, 0);
        editor.read_only = is_foreign(path, &self.project.root);
        self.next_key += 1;
        self.buffers.push(Buffer { path: path.into(), key: self.next_key, editor, seen: text.clone(), saved: text, raw, dirty: false, scroll: None });
        Ok(self.buffers.len() - 1)
    }

    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.project.root).unwrap_or(path).display().to_string()
    }

    /// Copies the mounted editor back before another one takes its place.
    pub fn stash(&mut self, session: &Session) {
        if let Some(b) = self.buffers.get_mut(self.active)
            && let Ok(live) = session.widget_value(b.key)
        {
            b.editor = live.clone();
        }
    }

    /// Makes a file the one being edited, in place of the circuit. Returns whether it could be read.
    pub fn bring_up(&mut self, path: &Path, session: &Session) -> bool {
        self.stash(session);
        match self.load(path) {
            Ok(ix) => self.active = ix,
            Err(e) => {
                self.say(format!("{e:#}"), Tone::Error);
                return false;
            }
        }
        self.finish_move();
        self.view = View::Code;
        self.prompt = None;
        true
    }

    pub fn open(&mut self, path: &Path, at: Option<(u32, u32)>, session: &mut Session) -> Result<()> {
        if schematic::is_schematic(path) {
            return self.open_schematic(path, session);
        }
        if !self.bring_up(path, session) {
            return Ok(());
        }
        if let Some((line, column)) = at {
            // A mounted editor keeps its own caret, so show it as a new one.
            self.next_key += 1;
            let b = &mut self.buffers[self.active];
            b.key = self.next_key;
            b.scroll = None;
            go_to(&mut b.editor, line, column);
        }
        self.show(session)?;
        self.focus_editor(session)
    }

    pub fn focus_editor(&mut self, session: &mut Session) -> Result<()> {
        let key = self.buffers.get(self.active).map_or(view::FILES, |b| b.key);
        let key = match self.view {
            View::Code => key,
            View::Circuit => view::CIRCUIT,
            View::Screens => view::SCREENS,
            View::World => view::WORLD,
            View::Schematic => self.desk.key(),
        };
        Ok(session.focus(key)?)
    }

    pub fn text(&self, ix: usize, session: Option<&Session>) -> String {
        let b = &self.buffers[ix];
        let live = session.filter(|_| ix == self.active).and_then(|s| s.widget_value(b.key).ok());
        live.unwrap_or(&b.editor).value().to_string()
    }

    /// Returns whether the file is safely on disk.
    pub fn save(&mut self, ix: usize, session: &Session) -> bool {
        let text = self.text(ix, Some(session));
        let b = &self.buffers[ix];
        let path = b.path.clone();
        let name = self.relative(&path);
        let on_disk = std::fs::read_to_string(&path).ok();
        let plain = on_disk.as_ref().map(|t| t.replace("\r\n", "\n"));
        let overwrite = Confirm::Overwrite(path.clone());
        if plain.as_ref().is_some_and(|t| *t != b.saved && *t != text) && self.confirm.as_ref() != Some(&overwrite) {
            self.confirm = Some(overwrite);
            self.say(format!("{name} was changed by another program. Ctrl+S again replaces it with yours."), Tone::Warning);
            return false;
        }
        self.confirm = None;
        // Another program may have changed nothing but the line ends.
        let known = on_disk.filter(|_| plain.is_some_and(|t| t == b.saved));
        let raw = with_line_ends(known.as_ref().unwrap_or(&b.raw), &text);
        if let Err(e) = std::fs::write(&path, &raw) {
            self.say(format!("Cannot save {name}: {e}"), Tone::Error);
            return false;
        }
        let b = &mut self.buffers[ix];
        (b.saved, b.raw) = (text, raw);
        b.dirty = false;
        self.language.saved(&path);
        self.keep_breakpoints();
        self.say(format!("Saved {name}"), Tone::Success);
        if machine::is_file(&path) {
            self.write_machine(&path);
        }
        self.sync_parts();
        true
    }

    /// Writes the code of a state machine that was just saved.
    fn write_machine(&mut self, path: &Path) {
        let read = std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| Machine::from_text(&t));
        let name = self.relative(path);
        match read.and_then(|m| machine::files::update(path, &m, machine::files::clock(Some(&self.project))).map(|f| (m, f))) {
            Ok((m, files)) => {
                let files: Vec<String> = files.iter().map(|f| self.relative(f)).collect();
                match machine::check::check(&m).into_iter().find(|f| f.severity == machine::check::Severity::Warning) {
                    Some(f) => self.say(format!("Wrote {}. {}", files.join(" and "), f.message), Tone::Warning),
                    None => self.say(format!("Saved {name} and wrote {}", files.join(" and ")), Tone::Success),
                }
                self.machine_written = true;
            }
            Err(e) => self.say(format!("Saved {name}. {e}"), Tone::Error),
        }
    }

    pub fn confirmed_overwrite(&self, path: &Path) -> bool {
        matches!(&self.confirm, Some(Confirm::Overwrite(p)) if p == path)
    }

    pub fn ask_overwrite(&mut self, path: PathBuf) {
        self.confirm = Some(Confirm::Overwrite(path));
    }

    pub fn confirmed_discard(&self, path: &Path) -> bool {
        matches!(&self.confirm, Some(Confirm::Discard(p)) if p == path)
    }

    pub fn ask_discard(&mut self, path: PathBuf) {
        self.confirm = Some(Confirm::Discard(path));
    }

    pub fn clear_confirm(&mut self) {
        self.confirm = None;
    }

    /// An open circuit.json without changes follows what the circuit view or another program wrote.
    fn follow_circuit_file(&mut self, session: &mut Session) -> Result<bool> {
        if self.sheet.theirs.is_some() {
            return Ok(false);
        }
        let path = self.circuit_path();
        let Some(ix) = self.buffers.iter().position(|b| b.path == path && !b.dirty) else { return Ok(false) };
        let Some(text) = self.sheet.on_disk.as_ref().map(|t| t.replace("\r\n", "\n")) else { return Ok(false) };
        if text == self.buffers[ix].saved || std::fs::read_to_string(&path).is_ok_and(|t| t.replace("\r\n", "\n") != text) {
            return Ok(false);
        }
        let old = self.buffers.remove(ix);
        match self.load(&path) {
            Ok(_) => {
                // Back to its place among the open files.
                let new = self.buffers.pop().expect("load adds a buffer");
                self.buffers.insert(ix, new);
                self.show(session)?;
                if ix == self.active && self.view == View::Code && session.focused_key().is_none_or(|k| k == old.key) {
                    self.focus_editor(session)?;
                }
                Ok(true)
            }
            // The editor cannot show it, so the old text stays and saving it will ask.
            Err(_) => {
                self.buffers.insert(ix, old);
                Ok(false)
            }
        }
    }

    pub fn save_all(&mut self, session: &mut Session) -> Result<bool> {
        for ix in 0..self.buffers.len() {
            if self.buffers[ix].dirty && !self.save(ix, session) {
                // The answer to the question is Ctrl+S, which is about the file on screen.
                let path = self.buffers[ix].path.clone();
                self.open(&path, None, session)?;
                return Ok(false);
            }
        }
        self.take_machines(session)?;
        self.save_schematics(session)
    }

    /// Shows the code that saving a machine wrote.
    fn take_machines(&mut self, session: &mut Session) -> Result<()> {
        if std::mem::take(&mut self.machine_written) { self.reload_unchanged(session) } else { Ok(()) }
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
            .and_then(|_| std::fs::OpenOptions::new().write(true).create_new(true).open(&path))
            // A part of one's own begins with an example that explains itself, and a machine with a state.
            .and_then(|mut f| {
                let text = if let Some(id) = solder_core::own::id_of(relative) {
                    solder_core::own::first_text(&id)
                } else if machine::is_file(relative) {
                    let mut m = machine::examples::start();
                    let wish = machine::tidy_name(&relative.file_stem().unwrap_or_default().to_string_lossy());
                    if machine::check::bad_name(&wish).is_none() {
                        m.name = wish;
                    }
                    m.to_text()
                } else {
                    return Ok(());
                };
                f.write_all(text.as_bytes())
            });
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
        (0..self.buffers.len()).for_each(|ix| self.language.sync(&self.buffers[ix].path, &self.text(ix, session)));
        self.read_circuits(session);
        self.set_params(files.iter().flat_map(|(path, text)| tune::find(path, text)).collect());
        self.list_problems();
    }

    /// Replaces a few characters of the active file, as one undoable edit.
    pub fn replace(&mut self, span: &Span, text: &str, session: &mut Session) -> Result<()> {
        self.stash(session);
        // A mounted editor keeps its own text, so show it as a new one.
        self.next_key += 1;
        let b = &mut self.buffers[self.active];
        b.key = self.next_key;
        let at = |p: Position| offset(b.editor.value(), p.line, p.column);
        let range = at(span.start)..at(span.end);
        select(&mut b.editor, range);
        b.editor.insert(text);
        let dirty = b.editor.value() != b.saved;
        let now = b.editor.value().to_string();
        self.marks_follow(self.active, &now);
        self.edited(self.active, dirty);
        self.show(session)?;
        self.focus_editor(session)
    }

    /// The text of a file has changed.
    pub fn edited(&mut self, ix: usize, dirty: bool) {
        // Whatever was asked was about the text before.
        self.confirm = None;
        self.debug_edited();
        let b = &mut self.buffers[ix];
        b.dirty = dirty;
        // Line numbers from the last build no longer match this file.
        self.compiler.retain(|d| d.path != b.path);
        self.changed_at = Some(Instant::now());
    }

    pub fn list_problems(&mut self) {
        self.problems = batch::problems(&self.report, &self.compiler, self.circuit.as_ref(), &self.project);
        self.language.add_problems(&self.compiler, &mut self.problems);
    }

    // ---- Input ----

    pub fn act(&mut self, action: u64, session: &mut Session) -> Result<()> {
        if !matches!(action, actions::QUIT | actions::SAVE | actions::CLOSE_FILE) {
            self.confirm = None;
        }
        self.close_picker(session)?;
        if !matches!(action, actions::ASK | actions::STOP_ASK) {
            self.put_aside(session)?;
        }
        if self.language.close_list() {
            // The list had the focus, which would otherwise fall to the file tree.
            self.show(session)?;
            self.focus_editor(session)?;
        }
        match action {
            actions::SAVE if self.view == View::Schematic => drop(self.save_schematic(self.desk.at)),
            actions::SAVE if self.view == View::World => self.save_world(),
            actions::SAVE if self.view != View::Code => self.save_circuit(),
            actions::SAVE => {
                if self.active < self.buffers.len() {
                    self.save(self.active, session);
                    self.take_machines(session)?;
                    self.changed_at = Some(Instant::now());
                }
            }
            actions::BUILD => self.start(Action::Build, session)?,
            actions::UPLOAD => self.start(Action::Upload, session)?,
            actions::SIMULATE if self.view == View::Schematic => self.simulate_schematic(),
            actions::SIMULATE if self.busy_debugging() => self.debug(session)?,
            actions::SIMULATE => self.simulate(session)?,
            actions::CLEAN => self.start(Action::Clean, session)?,
            actions::CONNECT => self.toggle_monitor(),
            actions::PORT => self.choose_port(session)?,
            actions::RESET if self.stopped() => self.step(Command::StepOver),
            actions::RESET if self.busy_debugging() => self.say("The debugger holds the program. End debugging first: q in the Debug panel.", Tone::Hint),
            actions::RESET => match &self.link {
                Some(Connection::Serial(l)) => l.reset(),
                Some(Connection::Simulation(s)) => s.reset(),
                None => self.say("Nothing is connected to restart.", Tone::Hint),
            },
            actions::NEXT_PANEL if self.view == View::Schematic => self.next_pane(session)?,
            // It opens by itself at a stop, so the first press goes into it, not past it.
            actions::NEXT_PANEL if self.panel == Panel::Debug && self.stopped() && session.focused_key() != view::panel_focus(self) => {
                if let Some(key) = view::panel_focus(self) {
                    session.focus(key)?;
                }
            }
            actions::NEXT_PANEL => {
                let ix = Panel::ALL.iter().position(|p| *p == self.panel).unwrap_or(0);
                self.panel = Panel::ALL[(ix + 1) % Panel::ALL.len()];
                self.show(session)?;
                if let Some(key) = view::panel_focus(self) {
                    session.focus(key)?;
                } else {
                    self.focus_editor(session)?;
                }
            }
            actions::TEST => self.try_robot(Aim::Test, session)?,
            actions::KEEP => self.keep_measured(),
            actions::MATCH => self.match_motors(session)?,
            actions::TUNE => self.try_robot(Aim::Tune, session)?,
            actions::WEAK => self.try_robot(Aim::Weak, session)?,
            actions::SHOW_WORLD => self.toggle_world(session)?,
            actions::SHOW_SCREENS => self.toggle_screens(session)?,
            actions::REWIND => self.go_to_time(session)?,
            actions::SHOW_SCHEMATIC => self.toggle_schematic(session)?,
            actions::NEW_SCHEMATIC => self.choose_schematic(session)?,
            actions::IMPORT_SCHEMATIC => self.import_schematic(session)?,
            actions::NEXT_PIN | actions::LAST_PIN => self.schematic_action(action),
            actions::NEW_BLOCK if matches!(self.view, View::Schematic | View::Circuit) => self.choose_block(session)?,
            actions::NEW_BLOCK => self.say("Open the circuit or a schematic first: Alt+C.", Tone::Hint),
            actions::PART_FILE if self.view == View::Schematic => self.choose_part_file(session)?,
            actions::PART_FILE => self.say("Open a schematic first: Alt+C.", Tone::Hint),
            actions::BESIDE if self.view == View::Schematic => self.switch_beside(),
            actions::BESIDE => self.say("Open a schematic first: Alt+C.", Tone::Hint),
            actions::SIMULATOR => self.choose_simulator(session)?,
            actions::NEW_SHEET if self.view == View::Schematic => self.ask(Prompt::NewSheet, session)?,
            actions::NEW_SHEET => self.say("Open a schematic first: Alt+C.", Tone::Hint),
            actions::FIND | actions::FIND_NEXT | actions::GO_TO_LINE if matches!(self.view, View::Screens | View::World) => {
                self.say("There is nothing to search here. F2 goes back to the code.", Tone::Hint);
            }
            actions::SHOW_CIRCUIT => self.toggle_circuit(session)?,
            actions::FOCUS_FILES => {
                self.finish_move();
                self.view = View::Code;
                self.prompt = None;
                self.show(session)?;
                session.focus(view::FILES)?;
            }
            actions::NEXT_FILE if self.view == View::Schematic || self.active + 1 >= self.buffers.len() && !self.desk.docs.is_empty() => {
                if !self.next_schematic(session)? && let Some(path) = self.buffers.first().map(|b| b.path.clone()) {
                    self.open(&path, None, session)?;
                }
            }
            actions::NEXT_FILE => {
                if self.buffers.len() > 1 {
                    let path = self.buffers[(self.active + 1) % self.buffers.len()].path.clone();
                    self.open(&path, None, session)?;
                }
            }
            actions::FIND | actions::GO_TO_LINE if self.view == View::Schematic => self.ask(Prompt::FindPart, session)?,
            actions::FIND_NEXT if self.view == View::Schematic => self.find_part(None),
            actions::FIND if self.view != View::Code => self.ask(Prompt::GoTo, session)?,
            actions::FIND_NEXT if self.view != View::Code => self.go_to_name(None),
            actions::FIND => self.ask(Prompt::Find, session)?,
            actions::NEW_FILE => self.ask(Prompt::NewFile, session)?,
            actions::FIND_NEXT => self.find_next(session)?,
            actions::DEFINITION | actions::COMPLETE | actions::OUTLINE if self.view != View::Code => {
                self.say("Completion and definitions work in the code. F2 goes back to it.", Tone::Hint);
            }
            actions::DEFINITION | actions::COMPLETE => self.ask_language(action, session),
            actions::OUTLINE => self.show_outline(session)?,
            actions::HOVER if self.view != View::Code => self.say("Names are explained in the code. F2 goes back to it.", Tone::Hint),
            actions::HOVER => self.ask_language(action, session),
            actions::COMMANDS => self.show_commands(session)?,
            actions::OPEN_FILE => self.pick_file(session)?,
            actions::CLOSE_FILE => self.close_file(session)?,
            actions::SAVE_ALL => {
                if self.save_all(session)? {
                    self.say("Saved all files", Tone::Success);
                }
                self.changed_at = Some(Instant::now());
            }
            actions::GO_TO_LINE if self.view == View::Code => self.ask(Prompt::Line, session)?,
            actions::GO_TO_LINE => self.ask(Prompt::GoTo, session)?,
            actions::SEARCH => self.ask(Prompt::Search, session)?,
            actions::REPLACE => self.ask(Prompt::Replace, session)?,
            actions::BAUD => {
                let detail = |b: u32| if b == self.baud { "now" } else { "" };
                let items = BAUD_RATES.iter().map(|b| Item::new(b.to_string(), detail(*b), Pick::Baud(*b))).collect();
                self.pick("Speed of the monitor", items, session)?;
            }
            actions::BOARD => projects::choose_board(self, session)?,
            actions::NEW_PROJECT => projects::choose_template(self, session)?,
            actions::RECENT => projects::choose_recent(self, session)?,
            actions::OPEN_FOLDER => self.ask(Prompt::Folder, session)?,
            actions::PAGE_UP | actions::PAGE_DOWN | actions::FILE_START | actions::FILE_END => self.page(action, session)?,
            actions::DEBUG => self.debug(session)?,
            actions::BREAKPOINT => self.toggle_breakpoint(None, session),
            actions::STEP_OVER => self.step(Command::StepOver),
            actions::STEP_INTO => self.step(Command::StepInto),
            actions::STEP_OUT => self.step(Command::StepOut),
            actions::RULE => self.ask_rule(None, session)?,
            actions::RUN_TO => self.run_to_caret(session),
            actions::PINS => self.ask(Prompt::Pins, session)?,
            actions::PAUSE => self.step(Command::Pause),
            actions::STOP_DEBUG => self.stop_debugging(),
            actions::WATCH => self.ask(Prompt::Watch, session)?,
            actions::ASK => self.show_assistant(session)?,
            actions::ASK_PROBLEM => self.ask_about_problem(session)?,
            actions::STOP_ASK => self.stop_assistant(session)?,
            actions::NEW_TALK => self.new_conversation(session)?,
            actions::UNDO_ASK => self.undo_assistant(session)?,
            actions::RAISE => self.adjust(0.05, session),
            actions::LOWER => self.adjust(-0.05, session),
            actions::NEXT_VALUE => {
                if let Some(id) = view::selected_part(session) {
                    self.next_setting(id);
                }
            }
            actions::QUIT => {
                let mut unsaved: Vec<String> =
                    self.buffers.iter().filter(|b| b.dirty).map(|b| self.relative(&b.path)).collect();
                if self.circuit_dirty() {
                    unsaved.push("the circuit".into());
                }
                if self.world_dirty() {
                    unsaved.push("the world".into());
                }
                unsaved.extend(self.desk.docs.iter().filter(|d| d.dirty()).map(|d| self.relative(&d.path)));
                let uploads = self.job.as_ref().is_some_and(Job::uploads);
                if unsaved.is_empty() && !uploads || self.confirm == Some(Confirm::Quit) {
                    self.quit = true;
                } else {
                    self.confirm = Some(Confirm::Quit);
                    let names = unsaved.join(", ");
                    let warning = match (unsaved.is_empty(), uploads) {
                        (_, false) => format!("Not saved: {names}. Ctrl+Q again discards the changes."),
                        (true, true) => "The upload is still running. Ctrl+Q again stops it, which can leave half a program on the board.".into(),
                        (false, true) => format!("Not saved: {names}. Ctrl+Q again discards the changes and stops the upload, which can leave half a program on the board."),
                    };
                    self.say(warning, Tone::Warning);
                }
            }
            a if (view::TABS..view::TABS + Panel::ALL.len() as u64).contains(&a) => self.panel = Panel::ALL[(a - view::TABS) as usize],
            _ => {}
        }
        Ok(())
    }

    /// Asks for a line of text at the bottom of the screen.
    pub fn ask(&mut self, prompt: Prompt, session: &mut Session) -> Result<()> {
        self.popup.open = false;
        self.prompt = Some(prompt);
        self.status = None;
        self.show(session)?;
        Ok(session.focus(view::PROMPT)?)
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
                        Some(Prompt::Value(id)) => {
                            if !text.trim().is_empty() && !self.set_value(id, &text) {
                                let why = self.status.take();
                                self.ask(Prompt::Value(id), session)?;
                                self.status = why;
                                return Ok(());
                            }
                            self.focus_editor(session)?;
                        }
                        Some(Prompt::Robot(key)) => {
                            if !text.trim().is_empty() && !self.set_robot(key, &text) {
                                let why = self.status.take();
                                self.ask(Prompt::Robot(key), session)?;
                                self.status = why;
                                return Ok(());
                            }
                            self.show_robot(key, session)?;
                        }
                        Some(Prompt::World) => {
                            if !text.trim().is_empty() && !self.set_in_world(&text) {
                                let why = self.status.take();
                                self.ask(Prompt::World, session)?;
                                self.status = why;
                                return Ok(());
                            }
                            self.focus_editor(session)?;
                        }
                        Some(Prompt::Probe) => {
                            if !text.trim().is_empty() && !self.add_probe(&text) {
                                let why = self.status.take();
                                self.ask(Prompt::Probe, session)?;
                                self.status = why;
                                return Ok(());
                            }
                            session.focus(view::SCOPE)?;
                        }
                        Some(Prompt::GoTo) => {
                            self.go_to_name(Some(&text));
                            self.focus_editor(session)?;
                        }
                        Some(Prompt::Line) => self.go_to_line(&text, session)?,
                        Some(Prompt::Search) => self.search(&text, session)?,
                        Some(Prompt::Replace) => self.ask_replacement(&text, session)?,
                        Some(Prompt::ReplaceWith) => self.replace_everywhere(&text, session)?,
                        Some(prompt @ (Prompt::Rule | Prompt::SetValue | Prompt::Pins)) => {
                            if self.debug_answer(prompt, &text) {
                                self.show(session)?;
                                session.focus(if self.panel == Panel::Debug { view::DEBUGGER } else { self.buffers.get(self.active).map_or(view::FILES, |b| b.key) })?;
                            } else {
                                let why = self.status.take();
                                self.ask(prompt, session)?;
                                self.status = why;
                            }
                        }
                        Some(Prompt::Watch) => {
                            self.add_watch(&text);
                            self.show(session)?;
                            session.focus(if self.panel == Panel::Debug { view::DEBUGGER } else { self.buffers.get(self.active).map_or(view::FILES, |b| b.key) })?;
                        }
                        Some(Prompt::NewProject) => {
                            if !projects::create(self, &text, session)? {
                                let why = self.status.take();
                                self.ask(Prompt::NewProject, session)?;
                                self.status = why;
                            }
                        }
                        Some(Prompt::Folder) => {
                            let folder = projects::folder(self, &text);
                            projects::switch(self, &folder, session)?;
                            self.focus_editor(session)?;
                        }
                        Some(Prompt::NewSchematic(example)) => {
                            if !self.create_schematic(&text, example, session)? {
                                let why = self.status.take();
                                self.ask(Prompt::NewSchematic(example), session)?;
                                self.status = why;
                            }
                        }
                        Some(Prompt::FindPart) => {
                            self.find_part(Some(&text));
                            self.focus_editor(session)?;
                        }
                        Some(Prompt::NetName) => {
                            self.name_net(&text);
                            self.focus_editor(session)?;
                        }
                        Some(Prompt::AddCurve | Prompt::ExportCurves) => {
                            let export = prompt == Some(Prompt::ExportCurves);
                            if if export { self.export_curves(&text) } else { self.add_curve(&text) } {
                                self.focus_editor(session)?;
                            } else {
                                let why = self.status.take();
                                self.ask(if export { Prompt::ExportCurves } else { Prompt::AddCurve }, session)?;
                                self.status = why;
                            }
                        }
                        Some(Prompt::NewBlock(language)) => {
                            if self.add_block(language, &text) {
                                self.focus_editor(session)?;
                            } else {
                                let why = self.status.take();
                                self.ask(Prompt::NewBlock(language), session)?;
                                self.status = why;
                            }
                        }
                        Some(Prompt::NewSheet) => {
                            if self.add_sheet(&text) {
                                self.focus_editor(session)?;
                            } else {
                                let why = self.status.take();
                                self.ask(Prompt::NewSheet, session)?;
                                self.status = why;
                            }
                        }
                        None => {}
                    }
                }
                _ if key == self.assistant.field => self.ask_assistant(&text, session)?,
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
            WidgetOutcome::Edit { event: event @ (EditEvent::Changed | EditEvent::Cut(_)) } => {
                if let EditEvent::Cut(text) = event && !text.is_empty() {
                    session.copy_to_clipboard(text)?;
                }
                self.confirm = None;
                if let Some(ix) = self.buffers.iter().position(|b| b.key == key) {
                    let now = session.widget_value(key).map(|e| e.value()).unwrap_or_default();
                    let dirty = now != self.buffers[ix].saved;
                    self.marks_follow(ix, now);
                    self.edited(ix, dirty);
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
                    let found = self.problems.get((item - view::ITEMS) as usize).map(|p| (p.at.clone(), p.part));
                    match found {
                        Some((Some((path, line, column)), _)) => self.open(&path, Some((line, column)), session)?,
                        Some((_, Some(part))) => {
                            self.view = View::Circuit;
                            self.select(part);
                            self.show(session)?;
                            self.focus_editor(session)?;
                        }
                        _ => {}
                    }
                }
                view::BENCH => self.toggle_button((item - view::ITEMS) as u32),
                view::SYMBOLS => self.go_to_symbol((item - view::ITEMS) as usize, session)?,
                view::OFFERS => self.accept_offer((item - view::ITEMS) as usize, session)?,
                _ => {}
            },
            WidgetOutcome::Edit { event: EditEvent::Copied(text) } if !text.is_empty() => {
                // Over the terminal to the user's own computer, where it can be pasted.
                session.copy_to_clipboard(text)?;
            }
            WidgetOutcome::CustomMessage { .. } if key == view::PICKER => self.picker_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::QUESTION => self.question_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::SCHEMATIC => self.schematic_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::SPICE => self.code_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::GRAPH => self.curves_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::WORLD => self.world_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::TIME => self.time_input(),
            WidgetOutcome::CustomMessage { .. } if key == view::SCREENS => self.screens_input(),
            WidgetOutcome::CustomMessage { .. } if key == view::DEBUGGER => self.debug_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::CIRCUIT => self.circuit_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::SLIDERS => self.slider_input(session)?,
            WidgetOutcome::CustomMessage { .. } if key == view::SCOPE => self.scope_input(session)?,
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
        self.stash(session);
        // A mounted editor keeps its own caret, so show it as a new one.
        self.next_key += 1;
        let b = &mut self.buffers[self.active];
        b.key = self.next_key;
        b.scroll = None;
        // Select the match, so the next search starts after it.
        select(&mut b.editor, start..start + needle.len());
        self.show(session)?;
        self.focus_editor(session)
    }

    /// Moves by a screen, or to an end of the file.
    fn page(&mut self, action: u64, session: &mut Session) -> Result<()> {
        if self.view != View::Code || self.active >= self.buffers.len() {
            return Ok(());
        }
        let line = self.caret(session).line;
        let scroll = match session.widget(self.buffers[self.active].key) {
            Some(termite::Widget::Editor(e)) => e.scroll_y,
            _ => 0,
        };
        let page = view::text_area(self).height.saturating_sub(1).max(1);
        self.stash(session);
        self.next_key += 1;
        let b = &mut self.buffers[self.active];
        b.key = self.next_key;
        let last = b.editor.value().matches('\n').count() as u32;
        let (to, scroll) = match action {
            actions::PAGE_UP => (line.saturating_sub(page as u32), Some(scroll.saturating_sub(page))),
            actions::PAGE_DOWN => ((line + page as u32).min(last), Some((scroll + page).min(last as u16))),
            actions::FILE_START => (0, None),
            _ => (last, None),
        };
        go_to(&mut b.editor, to, if action == actions::FILE_END { u32::MAX } else { 0 });
        b.scroll = scroll;
        self.show(session)?;
        self.focus_editor(session)
    }

    fn go_to_line(&mut self, text: &str, session: &mut Session) -> Result<()> {
        let mut parts = text.trim().split(':').map(|n| n.trim().parse::<u32>().ok().filter(|n| *n > 0));
        let Some(line) = parts.next().flatten() else {
            if !text.trim().is_empty() {
                self.say("Type a line number, such as 120 or 120:8", Tone::Error);
            }
            return self.focus_editor(session);
        };
        let Some(path) = self.buffers.get(self.active).map(|b| b.path.clone()) else { return Ok(()) };
        let column = parts.next().flatten().unwrap_or(1);
        self.open(&path, Some((line - 1, column - 1)), session)
    }

    /// The breakpoints of a file stay on their lines when its text becomes `now`.
    fn marks_follow(&mut self, ix: usize, now: &str) {
        let b = &mut self.buffers[ix];
        if self.marks.concern(&b.path) {
            self.marks.follow(&b.path, &b.seen, now);
        }
        b.seen.clear();
        b.seen.push_str(now);
    }

    /// Ctrl+W. Losing changes needs a second press.
    fn close_file(&mut self, session: &mut Session) -> Result<()> {
        if self.view == View::Schematic {
            return self.close_schematic(session);
        }
        if self.view != View::Code {
            return self.toggle_circuit(session);
        }
        let Some(b) = self.buffers.get(self.active) else { return Ok(()) };
        let path = b.path.clone();
        if b.dirty && self.confirm.as_ref() != Some(&Confirm::Discard(path.clone())) {
            let name = self.relative(&path);
            self.confirm = Some(Confirm::Discard(path));
            self.say(format!("{name} is not saved. Ctrl+W again closes it without its changes."), Tone::Warning);
            return Ok(());
        }
        self.confirm = None;
        let saved = b.saved.clone();
        self.marks_follow(self.active, &saved);
        self.buffers.remove(self.active);
        self.active = self.active.min(self.buffers.len().saturating_sub(1));
        self.language.close(&path);
        self.changed_at = Some(Instant::now());
        self.show(session)?;
        self.focus_editor(session)
    }

    /// Reads files again that another part of Solder has written. Those with changes stay.
    pub fn reload_unchanged(&mut self, session: &mut Session) -> Result<()> {
        self.read_tree();
        for ix in 0..self.buffers.len() {
            let (path, dirty) = (self.buffers[ix].path.clone(), self.buffers[ix].dirty);
            let now = std::fs::read_to_string(&path).map(|t| t.replace("\r\n", "\n"));
            if dirty || now.is_ok_and(|t| t == self.buffers[ix].saved) || !path.is_file() {
                continue;
            }
            let old = self.buffers.remove(ix);
            match self.load(&path) {
                Ok(_) => {
                    let new = self.buffers.pop().expect("load adds a buffer");
                    self.buffers.insert(ix, new);
                    let text = self.buffers[ix].saved.clone();
                    if self.marks.concern(&path) {
                        self.marks.follow(&path, &old.saved, &text);
                    }
                }
                Err(_) => self.buffers.insert(ix, old),
            }
        }
        self.changed_at = Some(Instant::now());
        self.show(session)
    }

    // ---- Build, upload and simulation ----

    fn start(&mut self, action: Action, session: &mut Session) -> Result<()> {
        if let Some(why) = self.project.kind.no_program() {
            self.say(why, Tone::Hint);
            return Ok(());
        }
        if let Some(job) = &self.job {
            // One key cancels. A second press of F8 must not leave half a program on the board.
            if action == Action::Build {
                job.running.cancel();
            } else {
                self.say_busy();
            }
            return Ok(());
        }
        if self.busy_debugging() {
            self.say("The debugger is using the program. End debugging first: q in the Debug panel.", Tone::Hint);
            return Ok(());
        }
        if action == Action::Upload {
            if self.port.is_none() {
                self.port = serial::ports().into_iter().find(|p| p.is_board()).map(|p| p.name);
            }
            let why = match self.port.as_deref() {
                None => "No board found. Plug one in with a data-capable USB cable.",
                Some(p) if !serial::is_real(p) => "That needs a real board. The command \"Choose the port\" in Ctrl+P chooses one.",
                _ => "",
            };
            if !why.is_empty() {
                self.say(why, Tone::Error);
                return Ok(());
            }
        }
        if !self.save_all(session)? {
            return Ok(());
        }
        self.begin();
        match toolchain::steps(&self.project, self.project.board, action, self.port.as_deref()) {
            Ok(steps) => {
                if action == Action::Upload && matches!(self.link, Some(Connection::Serial(_))) {
                    self.disconnect();
                }
                self.run_job(Task::Tool(action), action.label(), steps, self.project.root.clone());
            }
            Err(m) => {
                self.output.push(format!("{} is not installed.", m.tool), Tone::Error);
                self.output.push(m.install, Tone::Hint);
            }
        }
        Ok(())
    }

    pub fn say_busy(&mut self) {
        let Some(job) = &self.job else { return };
        self.say(format!("{} is still running. F7 cancels it.", job.label), Tone::Hint);
    }

    /// Ends the job and waits for its tools. Returns what that means for the board.
    fn end_job(&mut self) -> Option<String> {
        let job = self.job.take()?;
        let (uploads, mut written) = (job.uploads(), job.written);
        drop(job);
        // What the tool printed last still counts.
        for (_, epoch, event) in self.rx.try_iter() {
            if let Incoming::Tool(toolchain::Event::Line(l)) = event && epoch == self.epoch[0] {
                written.watch(&l);
            }
        }
        let left = written.left_behind(true).filter(|_| uploads)?;
        Some(format!("Upload cancelled. {left}"))
    }

    pub fn begin(&mut self) {
        self.panel = Panel::Output;
        self.output.clear();
        self.compiler.clear();
        self.list_problems();
        self.status = None;
    }

    pub fn sender<T: 'static>(&mut self, slot: usize, wrap: fn(T) -> Incoming) -> impl Fn(T) + Send + Sync + 'static {
        self.epoch[slot] += 1;
        let (tx, epoch) = (self.tx.clone(), self.epoch[slot]);
        move |e| drop(tx.send((Instant::now(), epoch, wrap(e))))
    }

    /// Events of what runs in this slot no longer count.
    pub fn stop_listening(&mut self, slot: usize) {
        self.epoch[slot] += 1;
    }

    pub fn cancel_job(&self) {
        self.job.iter().for_each(|j| j.running.cancel());
    }

    pub fn run_job(&mut self, task: Task, label: &'static str, steps: Vec<Step>, dir: PathBuf) {
        // Simulating does not use PlatformIO, so its flags can still be read meanwhile.
        if matches!(task, Task::Tool(_)) {
            self.language.build_starts();
        }
        let send = self.sender(0, Incoming::Tool);
        let running = self.run_tools(steps, &dir, send);
        self.job = Some(Job { task, label, progress: None, started: Instant::now(), running, written: Flashing::default() });
    }

    /// Runs a script as if it was the upload tool. It must not succeed, because
    /// Solder then opens the port of a board that is plugged in.
    #[cfg(test)]
    pub fn pretend_upload(&mut self, script: &str) {
        let step = Step { program: "/bin/sh".into(), args: vec!["-c".into(), format!("{script}; exit 1")] };
        self.run_job(Task::Tool(Action::Upload), Action::Upload.label(), vec![step], self.project.root.clone());
    }

    #[cfg(test)]
    pub fn leave(&mut self) -> Option<String> {
        self.end_job()
    }

    fn simulate(&mut self, session: &mut Session) -> Result<()> {
        if matches!(self.link, Some(Connection::Simulation(_))) {
            self.disconnect();
            return Ok(());
        }
        if let Some(job) = &self.job {
            if job.simulates() {
                job.running.cancel();
            } else {
                self.say_busy();
            }
            return Ok(());
        }
        self.finish_move();
        // First, because circuit.json may be one of the open files.
        if !self.save_all(session)? {
            return Ok(());
        }
        // The desktop app may have changed the wiring since. Changes made here run as they are.
        self.sync_circuit();
        self.sync_world();
        if self.circuit.is_none() {
            self.say(self.sheet.unreadable.clone(), Tone::Error);
            return Ok(());
        }
        self.begin();
        match sim::plan(&self.project) {
            Ok(plan) => {
                plan.notes.into_iter().for_each(|n| self.output.push(n, Tone::Hint));
                self.run_job(Task::Simulate(plan.program), "Simulation build", plan.steps, plan.dir);
            }
            Err(why) => self.output.push(batch::unavailable(why), Tone::Error),
        }
        Ok(())
    }

    pub fn attach(&mut self) {
        self.telemetry.clear();
        self.rewind.clear();
        self.frame = None;
        self.pins.clear();
        self.warned.clear();
        self.pressed.clear();
        self.opened_at = Instant::now();
        self.begun = self.monitor.total;
        self.panel = Panel::Monitor;
    }

    pub fn disconnect(&mut self) {
        self.end_simulated_debugging();
        self.epoch[1] += 1;
        if self.link.take().is_some() {
            self.monitor.push("Disconnected.", Tone::Hint);
        }
        self.leave_past();
        self.frame = None;
        self.pins.clear();
        self.beside_over();
    }

    fn toggle_monitor(&mut self) {
        if self.link.is_some() {
            return self.disconnect();
        }
        if self.busy_debugging() {
            return self.say("The debugger is using the board. To see Serial output while you debug, press F9 before Ctrl+D.", Tone::Hint);
        }
        if self.port.as_deref() == Some(SIMULATED_BOARD) {
            return self.say("The simulated board is chosen. F5 starts it.", Tone::Hint);
        }
        if self.job.as_ref().is_some_and(Job::uploads) {
            return self.say("The upload is using the port. Try again when it finishes.", Tone::Hint);
        }
        if self.port.is_none() {
            self.port = serial::ports().into_iter().find(|p| p.is_board()).map(|p| p.name);
        }
        let Some(port) = self.port.clone() else {
            return self.say("No board found. F5 simulates one; \"Choose the port\" in Ctrl+P takes another.", Tone::Error);
        };
        self.attach();
        let send = self.sender(1, Incoming::Serial);
        self.link = Some(Connection::Serial(Link::open(&port, self.baud, self.project.board.is_arduino(), send)));
    }

    fn choose_port(&mut self, session: &mut Session) -> Result<()> {
        if self.link.is_some() || self.job.is_some() || self.busy_debugging() {
            self.say("Stop what is running before changing the port.", Tone::Hint);
            return Ok(());
        }
        let item = |name: &str, about: &str| {
            let now = if self.port.as_deref() == Some(name) { ", now" } else { "" };
            Item::new(view::port_name(name), format!("{about}{now}"), Pick::Port(name.into()))
        };
        let mut items: Vec<Item> = serial::ports()
            .iter()
            .map(|p| item(&p.name, &p.looks()))
            .collect();
        items.push(item(SIMULATED_BOARD, "runs the sketch here, also for the debugger"));
        items.push(item(SIMULATOR, "plays data for the plot"));
        self.pick("Port", items, session)
    }

    pub fn set_baud(&mut self, baud: u32) {
        self.baud = baud;
        self.say(format!("Monitor: {baud} baud"), Tone::Plain);
        // An open port gets the new speed at once.
        if matches!(self.link, Some(Connection::Serial(_))) {
            self.disconnect();
            self.toggle_monitor();
        }
    }

    fn on_incoming(&mut self, at: Instant, epoch: usize, event: Incoming, session: &mut Session) -> Result<()> {
        let slot = match event {
            Incoming::Tool(_) => 0,
            Incoming::Serial(_) | Incoming::Simulation(_) => 1,
            Incoming::Planned(_) | Incoming::Debugger(_) => 2,
            Incoming::Assistant(_) => 3,
            Incoming::Spice(_) => 4,
            Incoming::Trials(_) => 5,
        };
        if epoch != self.epoch[slot] {
            if let Incoming::Assistant(assistant::Say::Result(tool, _, wrong)) = event {
                self.changed_by(tool, wrong, session)?;
            }
            return Ok(());
        }
        match event {
            Incoming::Assistant(say) => self.on_assistant(say, session)?,
            Incoming::Trials(said) => self.on_trials(said),
            Incoming::Spice(e) => self.on_simulated(e, session)?,
            Incoming::Planned(p) => self.on_planned(p, session)?,
            Incoming::Debugger(e) => self.on_debugger(e, session)?,
            Incoming::Tool(toolchain::Event::Line(l)) => self.on_output(l),
            Incoming::Tool(toolchain::Event::Finished(r)) => self.on_finished(r),
            Incoming::Serial(serial::Event::Connected) => {
                let name = self.port.as_deref().map(view::port_name).unwrap_or_default();
                self.monitor.push(format!("Connected to {name} at {} baud.", self.baud), Tone::Success);
            }
            Incoming::Serial(serial::Event::Line(l)) | Incoming::Simulation(sim::Event::Line(l)) => self.on_line(at, l),
            Incoming::Serial(serial::Event::Pins(p)) => self.pins = p,
            Incoming::Serial(serial::Event::Lost(why)) | Incoming::Simulation(sim::Event::Ended(why)) => {
                self.monitor.push(why, Tone::Error);
                self.link = None;
                self.leave_past();
                self.frame = None;
                self.pins.clear();
                self.beside_over();
            }
            Incoming::Simulation(sim::Event::Pixel(..) | sim::Event::Started | sim::Event::Machine(..)) => {}
            Incoming::Simulation(sim::Event::Frame(f)) => {
                for a in &f.alerts {
                    if self.warned.insert((a.0, solder_core::engine::gist(&a.1))) {
                        let name = self.circuit.as_ref().and_then(|c| c.part(a.0)).map_or("Circuit", |p| p.kind.spec().name);
                        self.monitor.push(format!("{name}: {}", a.1), Tone::Warning);
                    }
                }
                if let Some(b) = &f.beside {
                    self.show_beside(b);
                }
                self.on_frame(at.saturating_duration_since(self.opened_at).as_secs_f64(), f);
            }
            // Events of a newer serial module.
            #[allow(unreachable_patterns)]
            Incoming::Serial(_) => {}
        }
        Ok(())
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
        if let Some(job) = &mut self.job {
            job.progress = diagnostics::progress(&line).or(job.progress);
            job.written.watch(&line);
        }
        if debug::is_noise(&line) {
            return;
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

    /// The schematic that runs with the program, if one wants to. Says so.
    pub fn schematic_beside(&mut self) -> Option<solder_core::beside::Plan> {
        let (plan, line) = match solder_core::beside::of(&self.project) {
            Ok(None) => return None,
            Ok(Some(plan)) => (Some(plan.clone()), (format!("{} runs with the program.", plan.file), Tone::Hint)),
            Err(why) => (None, (why, Tone::Warning)),
        };
        self.monitor.push(line.0, line.1);
        plan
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
        if let Some(left) = job.written.left_behind(result.is_none()).filter(|_| job.uploads() && result != Some(true)) {
            self.output.push(left, Tone::Warning);
        }
        if let Task::Tool(action) = &job.task {
            self.language.build_finished(result == Some(true) && *action != Action::Clean);
        }
        if result != Some(true) {
            if matches!(job.task, Task::Debug(_)) {
                self.debugging_over();
            }
            return;
        }
        match job.task {
            Task::Simulate(program) => {
                let Some(circuit) = self.circuit.clone() else {
                    self.output.push(format!("The simulation did not start. {}", self.sheet.unreadable), Tone::Error);
                    return self.output.push("Fix circuit.json in the editor, then press F5 again.", Tone::Hint);
                };
                self.disconnect();
                self.attach();
                self.monitor.push(format!("Running on a simulated {}.", self.project.board.name), Tone::Success);
                let send = self.sender(1, Incoming::Simulation);
                let beside = self.schematic_beside();
                let simulation = Simulation::start(program, (circuit, beside), self.project.board, send);
                simulation.set_scene(self.world_scene());
                if !self.sheet.mishaps.is_empty() {
                    simulation.set_mishaps(self.sheet.mishaps.clone());
                }
                self.forget_trail();
                self.link = Some(Connection::Simulation(simulation));
                self.place_probes();
            }
            Task::Debug(planned) => self.launch_debugger(*planned),
            Task::Tool(action) => {
                if action == Action::Upload && self.link.is_none() {
                    self.toggle_monitor();
                }
            }
        }
    }

    // ---- Bench ----

    pub fn toggle_button(&mut self, id: u32) {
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
        if let Some(id) = view::selected_part(session) {
            self.turn_knob(id, share);
        }
    }
}

/// Gives `text` the line ends of `raw`, the version on disk. In a file that has
/// both kinds, each line that is still there keeps its own, and a new one gets
/// that of the line before.
fn with_line_ends(raw: &str, text: &str) -> String {
    if !raw.contains("\r\n") {
        return text.into();
    }
    if raw.matches("\r\n").count() == raw.matches('\n').count() {
        return text.replace('\n', "\r\n");
    }
    // A last line without an end counts like the one before it.
    let mut crlf = false;
    let old: Vec<(&str, bool)> = raw.split_inclusive('\n').map(|l| {
        crlf = if l.ends_with('\n') { l.ends_with("\r\n") } else { crlf };
        (l.strip_suffix('\n').map_or(l, |l| l.strip_suffix('\r').unwrap_or(l)), crlf)
    }).collect();
    let new: Vec<&str> = text.split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l)).collect();
    let (mut i, mut j, mut ends) = (0, 0, Vec::with_capacity(new.len()));
    crlf = old[0].1;
    while j < new.len() {
        let (mut gone, mut added) = (1, 1);
        if old.get(i).is_none_or(|o| o.0 != new[j]) {
            // The nearest place where both go on alike for a few lines.
            let alike = |a: usize, b: usize| (0..3).all(|n| match (old.get(a + n), new.get(b + n)) {
                (Some(x), Some(y)) => x.0 == *y,
                (x, y) => x.is_none() && y.is_none() && n > 0,
            });
            let left = (old.len() - i, new.len() - j);
            let near = (1..=(left.0 + left.1).min(4000)).find_map(|d| (0..=d).find(|b| alike(i + d - b, j + b)).map(|b| (d - b, b)));
            (gone, added) = near.unwrap_or(left);
        }
        for n in 0..added {
            // Lines that were changed in place keep their ends too.
            crlf = old.get(i + n).filter(|_| n < gone).map_or(crlf, |o| o.1);
            ends.push(crlf);
        }
        (i, j) = (i + gone, j + added);
    }
    text.split_inclusive('\n').zip(ends).map(|(l, crlf)| match l.strip_suffix('\n') {
        Some(line) if crlf => format!("{line}\r\n"),
        _ => l.into(),
    }).collect()
}

/// The byte where a line and character column are, at most the line's end.
fn offset(text: &str, line: u32, column: u32) -> usize {
    let start = match line {
        0 => 0,
        n => text.match_indices('\n').nth(n as usize - 1).map_or(text.len(), |(i, _)| i + 1),
    };
    let rest = text[start..].split('\n').next().unwrap_or("");
    start + rest.char_indices().nth(column as usize).map_or(rest.len(), |(i, _)| i)
}

/// Moves the caret with the editor's own keys, so undo history is kept.
pub fn go_to(editor: &mut Editor, line: u32, column: u32) {
    let at = offset(editor.value(), line, column);
    select(editor, at..at);
}

/// Selects a byte range in the same way. One key press moves over a whole visible
/// character, which can be several `char`s, so this counts bytes instead.
pub fn select(editor: &mut Editor, range: Range<usize>) {
    let line = |editor: &Editor, at: usize| editor.value()[..at].matches('\n').count();
    let (from, to) = (line(editor, editor.cursor()), line(editor, range.start));
    let step = if from > to { KeySymbol::Up } else { KeySymbol::Down };
    for _ in 0..from.abs_diff(to) {
        editor.handle_input(&press(step.clone()));
    }
    editor.handle_input(&press(KeySymbol::Home));
    let mut walk = |modifiers: Modifiers, end: usize| {
        while editor.cursor() < end {
            let before = editor.cursor();
            editor.handle_input(&press_with(KeySymbol::Right, modifiers));
            if editor.cursor() == before {
                break;
            }
        }
    };
    walk(Modifiers::NONE, range.start);
    walk(Modifiers::SHIFT, range.end);
}

#[cfg(test)]
mod tests {
    use super::with_line_ends;

    #[test]
    fn lines_that_were_not_touched_keep_their_ends() {
        for (raw, text, wants) in [
            ("a\nb\n", "x\na\nb\n", "x\na\nb\n"),
            ("a\r\nb\r\n", "a\nx\nb\n", "a\r\nx\r\nb\r\n"),
            ("a\r\nb\nc\n", "xa\nb\nc\n", "xa\r\nb\nc\n"),
            ("a\r\nb\nc\n", "b\nc\n", "b\nc\n"),
            ("a\nb\r\nc\nd\r\n", "a\nb\nx\ny\nc\nd\n", "a\nb\r\nx\r\ny\r\nc\nd\r\n"),
            ("a\r\n\n\r\nb\nc\r\nd\n", "A\n\n\nb\nC\nd\n", "A\r\n\n\r\nb\nC\r\nd\n"),
            ("a\nb\r\nc", "a\nb\nc\nd", "a\nb\r\nc\r\nd"),
            ("a\r\nb\n", "", ""),
            ("a\r\nb\n", "x\ny\nz\n", "x\r\ny\nz\n"),
        ] {
            assert_eq!(with_line_ends(raw, text), wants, "{raw:?} to {text:?}");
        }
        // Two changes far apart in a long file, and one that shares nothing with it.
        let line = |i: usize| format!("line {}{}", i % 7, if i % 3 == 0 { "\r\n" } else { "\n" });
        let raw: String = (0..20_000).map(line).collect();
        let edited = |s: &str| s.replacen("line 0", "first", 1) + "last\n";
        assert_eq!(with_line_ends(&raw, &edited(&raw.replace("\r\n", "\n"))), edited(&raw), "the last line ends in \\n");
        let other: String = (0..20_000).map(|i| format!("{i}\n")).collect();
        assert_eq!(with_line_ends(&raw, &other).replace("\r\n", "\n"), other);
    }
}
