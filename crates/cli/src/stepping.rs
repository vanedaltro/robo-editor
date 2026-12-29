//! Step debugging inside the editor, on a board or in the simulation, and the
//! Debug panel with the call stack, the tasks, the values and the breakpoints.

use solder_core::board::PinSet;
use crate::app::{App, Connection, Incoming, Panel, Prompt, Task, Tone, View};
use crate::canvas::queue;
use crate::picker::{Item, Pick};
use crate::view::{self, BLUE, COPPER, DIM, SILK, YELLOW};
use anyhow::Result;
use solder_core::debug::{self, Command, Event, PROBES, Rule, Session as Debugger, Snapshot, Unavailable, simulated};
use solder_core::project::is_source;
use solder_core::serial::{self, SIMULATED_BOARD};
use solder_core::sim::Simulation;
use std::cell::Cell;
use std::path::PathBuf;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetHandle, WidgetInput};
use termite::{Color, KeySymbol, PointerButton, PointerKind, Rect, Session, Size};

/// Below this width only one of the two lists is shown.
const WIDE: usize = 70;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Off,
    /// Asking the tools about the project.
    Preparing,
    Building,
    /// Writing the program and connecting.
    Starting,
    Running,
    Stopped,
    Ending,
}

/// What a debug build is for.
pub enum Planned {
    Board(debug::Plan),
    Simulated(simulated::Plan),
}

#[derive(Default)]
pub struct Stepping {
    pub state: State,
    /// This session is with the simulation and not with a board.
    simulated: bool,
    session: Option<Debugger>,
    pub snapshot: Snapshot,
    pub watches: Vec<String>,
    /// The values whose parts are shown.
    open: Vec<String>,
    /// The GPIOs that stop a simulated sketch when it changes them, a bit for each.
    pub pins: PinSet,
    /// The line and the variable that a question is about.
    line: Option<(PathBuf, u32)>,
    value: Option<(String, String)>,
    /// The code changed after the program was built, so lines may be off.
    edited: bool,
    /// Whether the keys act on the right list, and the row in each.
    right: bool,
    at: [usize; 2],
    pub panel: Shown,
}

/// `WidgetHandle` has no default of its own.
pub struct Shown(pub WidgetHandle<Lists>);

impl Default for Shown {
    fn default() -> Self {
        Self(WidgetHandle::new(Lists::default()))
    }
}

/// What a row of the panel is about.
#[derive(Clone, PartialEq, Debug)]
enum About {
    Title,
    Frame(u32),
    Task(u32),
    Breakpoint(PathBuf, u32),
    Watch(usize),
    /// A path, its value, and whether it has parts.
    Value(String, String, bool),
    Pin(u8),
}

#[derive(Clone)]
struct Row {
    text: String,
    detail: String,
    about: About,
    /// The function or task whose values are shown.
    shown: bool,
}

impl Row {
    fn new(text: impl Into<String>, detail: impl Into<String>, about: About) -> Self {
        Self { text: text.into(), detail: detail.into(), about, shown: false }
    }
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Lists {
    head: String,
    sides: [Vec<Row>; 2],
    at: [usize; 2],
    right: bool,
    inputs: Vec<WidgetInput>,
    top: [Cell<usize>; 2],
    /// Where the right list starts, or 0 if only one is shown.
    split: Cell<usize>,
}

impl App {
    /// Whether a debug session is on or being prepared.
    pub fn busy_debugging(&self) -> bool {
        self.debug.state != State::Off
    }

    pub fn stopped(&self) -> bool {
        self.debug.state == State::Stopped
    }

    // ---- Breakpoints ----

    pub fn toggle_breakpoint(&mut self, line: Option<u32>, session: &Session) {
        let Some(path) = self.buffers.get(self.active).filter(|_| self.view == View::Code).map(|b| b.path.clone()) else {
            return self.say("Breakpoints are set in the code. F2 goes back to it.", Tone::Hint);
        };
        if !is_source(&path) {
            return self.say("Only code files can have breakpoints.", Tone::Hint);
        }
        let line = line.unwrap_or_else(|| self.caret(session).line);
        self.marks.flip(&path, line);
        self.send_breakpoints();
    }

    /// The code line of the caret, or why there is none.
    fn caret_line(&mut self, session: &Session) -> Option<(PathBuf, u32)> {
        let path = self.buffers.get(self.active).filter(|_| self.view == View::Code).map(|b| b.path.clone()).filter(|p| is_source(p));
        if path.is_none() {
            self.say("This is about a line of code. F2 goes back to the code.", Tone::Hint);
        }
        path.map(|p| (p, self.caret(session).line))
    }

    /// Asks when the breakpoint on a line counts and what it does.
    pub fn ask_rule(&mut self, at: Option<(PathBuf, u32)>, session: &mut Session) -> Result<()> {
        let Some(at) = at.or_else(|| self.caret_line(session)) else { return Ok(()) };
        self.debug.line = Some(at);
        self.ask(Prompt::Rule, session)
    }

    /// The label, the hint and the first text of a question about debugging.
    pub fn debug_question(&self, prompt: Prompt) -> Option<(String, String, String)> {
        let d = &self.debug;
        Some(match prompt {
            Prompt::Rule => {
                let (path, line) = d.line.as_ref()?;
                let now = self.marks.rule(path, *line).map(Rule::to_string).unwrap_or_default();
                (format!(" Breakpoint at line {}: ", line + 1), "if speed > 100, from 5, say speed is {speed}; empty always stops".into(), now)
            }
            Prompt::SetValue => {
                let (name, now) = d.value.as_ref()?;
                (format!(" New value of {name}: "), "a number or an expression".into(), now.clone())
            }
            Prompt::Pins => {
                let now: Vec<String> = debug::pin_list(d.pins).iter().map(u8::to_string).collect();
                (" Stop when the sketch changes pin: ".into(), "such as 4, 18; empty stops at none".into(), now.join(", "))
            }
            _ => return None,
        })
    }

    /// Takes the answer. `false` asks again, with the reason in the status.
    pub fn debug_answer(&mut self, prompt: Prompt, text: &str) -> bool {
        match prompt {
            Prompt::Rule => {
                let Some((path, line)) = self.debug.line.clone() else { return true };
                match Rule::read(text) {
                    Ok(rule) => {
                        self.marks.set_rule(&path, line, rule);
                        self.send_breakpoints();
                    }
                    Err(why) => {
                        self.say(why, Tone::Error);
                        return false;
                    }
                }
            }
            Prompt::SetValue => {
                if let Some((name, _)) = self.debug.value.clone().filter(|_| !text.trim().is_empty()) {
                    self.step(Command::Set { name, value: text.trim().into() });
                }
            }
            _ => match debug::pins(text, self.project.board) {
                Ok(pins) => {
                    self.debug.pins = pins;
                    if self.debug.simulated || !self.busy_debugging() {
                        self.send_debugger(Command::Pins(pins));
                    } else {
                        self.say("Only the simulation can stop when a pin changes.", Tone::Hint);
                    }
                }
                Err(why) => {
                    self.say(why, Tone::Error);
                    return false;
                }
            },
        }
        true
    }

    /// Lets the stopped program run to the caret.
    pub fn run_to_caret(&mut self, session: &Session) {
        if let Some((path, line)) = self.caret_line(session) {
            self.step(Command::RunTo { path, line });
        }
    }

    /// Remembers the breakpoints for the next time that the project is opened.
    pub fn keep_breakpoints(&self) {
        debug::marks::keep(&self.project.root, &self.marks.list());
    }

    fn flip_value(&mut self, path: &str) {
        let open = &mut self.debug.open;
        let before = open.len();
        open.retain(|p| p != path);
        if open.len() == before {
            open.push(path.into());
        }
        self.step(Command::Open(self.debug.open.clone()));
    }

    fn send_breakpoints(&self) {
        self.keep_breakpoints();
        self.send_debugger(Command::Breakpoints(self.marks.list()));
    }

    fn send_debugger(&self, command: Command) {
        if let Some(s) = &self.debug.session {
            s.send(command);
        }
    }

    // ---- Starting ----

    /// Ctrl+D: starts debugging, or lets a stopped program go on.
    pub fn debug(&mut self, session: &mut Session) -> Result<()> {
        match self.debug.state {
            State::Off => self.prepare_debug(None, session),
            State::Stopped => {
                self.send_debugger(Command::Continue);
                Ok(())
            }
            State::Running => {
                self.say("The program is running. It stops at a breakpoint; p in the Debug panel pauses it, q ends debugging.", Tone::Hint);
                Ok(())
            }
            _ => {
                self.say("The debugger is still starting. q in the Debug panel ends it.", Tone::Hint);
                Ok(())
            }
        }
    }

    /// The answer to the question for a probe. An empty name means none.
    pub fn debug_with(&mut self, probe: &'static str, session: &mut Session) -> Result<()> {
        if probe.is_empty() {
            self.port = Some(SIMULATED_BOARD.into());
            return self.prepare_debug(None, session);
        }
        self.prepare_debug(Some(probe), session)
    }

    fn prepare_debug(&mut self, probe: Option<&'static str>, session: &mut Session) -> Result<()> {
        if self.job.is_some() {
            self.say_busy();
            return Ok(());
        }
        if !self.save_all(session)? {
            return Ok(());
        }
        let running = matches!(self.link, Some(Connection::Simulation(_)));
        let chosen = self.port.as_deref() == Some(SIMULATED_BOARD);
        let nothing = self.port.is_none() && !serial::ports().iter().any(|p| p.is_board());
        let simulated = probe.is_none() && (running || chosen || nothing);
        if simulated {
            self.sync_circuit();
            if self.circuit.is_none() {
                self.say(self.sheet.unreadable.clone(), Tone::Error);
                return Ok(());
            }
        }
        self.begin();
        if nothing && simulated && !running {
            self.output.push("No board is plugged in, so this debugs in the simulation.", Tone::Hint);
        }
        self.output.push("Reading the project's settings.", Tone::Hint);
        self.debug.edited = false;
        self.debug.simulated = simulated;
        self.debug.state = State::Preparing;
        if !simulated {
            self.language.build_starts();
        }
        let send = self.sender(2, Incoming::Planned);
        let (project, report) = (self.project.clone(), self.report.clone());
        // It asks other programs, which can take seconds.
        std::thread::spawn(move || {
            send(if simulated {
                simulated::plan(&project).map(Planned::Simulated)
            } else {
                let kept = probe.map_or(Ok(()), |id| debug::remember_probe(&project.root, id));
                kept.map_err(|e| Unavailable::Other(format!("{e:#}"))).and_then(|_| debug::plan(&project, &report, probe)).map(Planned::Board)
            });
        });
        Ok(())
    }

    pub fn on_planned(&mut self, planned: Result<Planned, Unavailable>, session: &mut Session) -> Result<()> {
        if self.debug.state != State::Preparing {
            return Ok(());
        }
        let why = match planned {
            Ok(planned) => {
                let (notes, steps, root) = match &planned {
                    Planned::Board(p) => (&p.notes, &p.build, &p.root),
                    Planned::Simulated(p) => (&p.notes, &p.build, &p.root),
                };
                let (steps, root) = (steps.clone(), root.clone());
                for n in notes {
                    self.output.push(n.as_str(), if n.starts_with("Warning") { Tone::Warning } else { Tone::Hint });
                }
                self.debug.state = State::Building;
                self.run_job(Task::Debug(Box::new(planned)), "Debug build", steps, root);
                return Ok(());
            }
            Err(why) => why,
        };
        self.debugging_over();
        match why {
            Unavailable::Missing(m) => {
                self.output.push(format!("{} is not installed.", m.tool), Tone::Error);
                self.output.push(m.install, Tone::Hint);
            }
            Unavailable::Other(why) => self.output.push(why, Tone::Error),
            Unavailable::ChooseProbe(why) => {
                self.output.push(why, Tone::Hint);
                let mut items: Vec<Item> = PROBES.iter().map(|p| Item::new(p.name, p.id, Pick::Probe(p.id))).collect();
                items.push(Item::new("None: debug in the simulation", "", Pick::Probe("")));
                self.pick("Which debug probe do you have", items, session)?;
            }
        }
        Ok(())
    }

    /// The build is done, so the debugger can start.
    pub fn launch_debugger(&mut self, planned: Planned) {
        self.debug.snapshot = Snapshot::default();
        let (breakpoints, watches) = (self.marks.list(), self.debug.watches.clone());
        let started = match planned {
            Planned::Board(plan) => {
                if plan.needs_port && matches!(self.link, Some(Connection::Serial(_))) {
                    self.disconnect();
                }
                self.output.push(format!("$ {}", plan.debugger.display()), Tone::Command);
                self.output.push("Writing the program to the board and connecting the debugger.", Tone::Hint);
                let send = self.sender(2, Incoming::Debugger);
                Debugger::start_with(&self.assistant.start.rest.kept.clone(), &plan.debugger, &plan.root, breakpoints, watches, send)
            }
            Planned::Simulated(plan) => {
                let Some(circuit) = self.circuit.clone() else {
                    self.output.push(format!("The simulation did not start. {}", self.sheet.unreadable), Tone::Error);
                    return self.debugging_over();
                };
                self.output.push("Starting the simulation and connecting the debugger.", Tone::Hint);
                self.disconnect();
                self.attach();
                let send = self.sender(2, Incoming::Debugger);
                let (debugger, tether) = Debugger::simulated(&plan, breakpoints, watches, send);
                self.monitor.push(format!("Debugging on a simulated {}.", self.project.board.name), Tone::Success);
                let send = self.sender(1, Incoming::Simulation);
                let beside = self.schematic_beside();
                let simulation = Simulation::debugged(plan.program, (circuit, beside), self.project.board, Some(tether), send);
                simulation.set_scene(self.world_scene());
                self.forget_trail();
                self.link = Some(Connection::Simulation(simulation));
                self.place_probes();
                Ok(debugger)
            }
        };
        match started {
            Ok(s) => {
                self.debug.session = Some(s);
                self.debug.state = State::Starting;
                if self.debug.simulated && self.debug.pins != 0 {
                    self.send_debugger(Command::Pins(self.debug.pins));
                }
                self.send_debugger(Command::Open(self.debug.open.clone()));
                self.panel = Panel::Output;
            }
            Err(e) => {
                self.output.push(format!("Could not start the debugger: {e}"), Tone::Error);
                self.debugging_over();
            }
        }
    }

    /// Forgets the session, without waiting for a word from it.
    pub fn debugging_over(&mut self) {
        let was = std::mem::take(&mut self.debug.state);
        self.stop_listening(2);
        // Waits until the probe is free.
        self.debug.session = None;
        self.marks.current = None;
        self.marks.breakpoints.iter_mut().for_each(|m| m.refused = None);
        if was != State::Off && !self.debug.simulated {
            self.language.build_finished(false);
        }
    }

    /// The simulation that was being debugged goes, so the debugger goes first.
    pub fn end_simulated_debugging(&mut self) {
        if self.debug.simulated && self.debug.session.is_some() {
            self.debugging_over();
        }
    }

    // ---- The session ----

    pub fn on_debugger(&mut self, event: Event, session: &mut Session) -> Result<()> {
        match event {
            Event::Output(line) => {
                let hint = debug::explain(&line);
                let failed = hint.is_some() || line.starts_with("Error");
                self.output.push(line, if failed { Tone::Error } else { Tone::Plain });
                if let Some(h) = hint {
                    self.output.push(h, Tone::Hint);
                }
            }
            Event::Ready => {
                let what = if self.debug.simulated { "The debugger holds the simulation." } else { "Connected to the board." };
                self.output.push(what, Tone::Success);
            }
            Event::Running => {
                if self.debug.state != State::Ending {
                    self.debug.state = State::Running;
                }
                self.marks.current = None;
            }
            Event::Stopped(s) => {
                // The same stop again, for another watch, moves nothing.
                let place = |s: &Snapshot| (s.thread, s.frame);
                let first = self.debug.state != State::Stopped;
                let moved = first || place(&s) != place(&self.debug.snapshot);
                if self.debug.state != State::Ending {
                    self.debug.state = State::Stopped;
                }
                self.debug.snapshot = *s;
                if first {
                    (self.debug.at, self.debug.right) = ([1, 1], false);
                }
                if moved {
                    self.panel = Panel::Debug;
                    self.show_frame(session)?;
                }
            }
            Event::Breakpoint { id, line } => {
                if let Some(m) = self.marks.breakpoints.iter_mut().find(|m| m.at.id == id) {
                    match line {
                        // The debugger may take the next line with code. After edits its
                        // lines are those of the older text, so the mark stays.
                        Ok(line) if !self.debug.edited => m.at.line = line,
                        Ok(_) => {}
                        Err(why) => {
                            self.output.push(why.as_str(), Tone::Warning);
                            m.refused = Some(why);
                        }
                    }
                }
            }
            Event::Value(_) => {}
            Event::Error(why) => {
                self.output.push(why.as_str(), Tone::Error);
                self.say(why, Tone::Error);
            }
            Event::Ended(why) => {
                let wanted = self.debug.state == State::Ending;
                let simulated = self.debug.simulated;
                self.debugging_over();
                // A simulation that ended by itself still says why.
                if simulated && (wanted || why.is_some()) {
                    self.disconnect();
                }
                if let Some(why) = why {
                    self.output.push(why.as_str(), Tone::Error);
                    self.panel = Panel::Output;
                    self.say(why, Tone::Error);
                } else {
                    let text = match (simulated, wanted) {
                        (true, _) => "Debugging ended, and the simulation with it.",
                        (_, true) => "Debugging ended. The board runs your code from the start.",
                        _ => "Debugging ended.",
                    };
                    self.output.push(text, Tone::Success);
                    self.say(text, Tone::Success);
                }
            }
        }
        Ok(())
    }

    /// Opens the selected function's file, if it is one of the project. The keys
    /// stay where they were, so stepping from the panel goes on in the panel.
    fn show_frame(&mut self, session: &mut Session) -> Result<()> {
        let s = &self.debug.snapshot;
        let place = s.selected().and_then(|f| Some((f.path.clone()?, f.line?)));
        self.marks.current = place.filter(|(p, _)| p.starts_with(&self.project.root) && p.is_file());
        let Some((path, line)) = self.marks.current.clone() else { return Ok(()) };
        let in_panel = session.focused_key() == Some(view::DEBUGGER);
        self.open(&path, Some((line, 0)), session)?;
        if in_panel {
            session.focus(view::DEBUGGER)?;
        }
        Ok(())
    }

    pub fn step(&mut self, command: Command) {
        let ready = if command == Command::Pause { State::Running } else { State::Stopped };
        if self.debug.state == ready {
            return self.send_debugger(command);
        }
        let why = match self.debug.state {
            State::Off => "Nothing is being debugged. Ctrl+D starts it.",
            State::Running => "The program is running. Pause it first, or wait for a breakpoint.",
            State::Stopped => "The program has already stopped.",
            _ => "The debugger is not ready yet.",
        };
        self.say(why, Tone::Hint);
    }

    pub fn stop_debugging(&mut self) {
        match self.debug.state {
            State::Off => self.say("Nothing is being debugged.", Tone::Hint),
            State::Preparing => {
                self.debugging_over();
                self.output.push("Debugging cancelled.", Tone::Warning);
            }
            State::Building => self.cancel_job(),
            _ => {
                self.debug.state = State::Ending;
                if let Some(s) = &self.debug.session {
                    s.stop();
                }
            }
        }
    }

    pub fn add_watch(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.debug.watches.iter().any(|w| w == text) {
            return;
        }
        self.debug.watches.push(text.into());
        self.panel = Panel::Debug;
        self.send_debugger(Command::Watch(self.debug.watches.clone()));
    }

    /// The code has changed while the older program may still run.
    pub fn debug_edited(&mut self) {
        self.debug.edited = self.busy_debugging();
    }

    // ---- The panel ----

    fn debug_rows(&self) -> [Vec<Row>; 2] {
        let (d, s) = (&self.debug, &self.debug.snapshot);
        let title = |t: &str| Row::new(t, "", About::Title);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        if self.stopped() {
            left.push(title("CALL STACK"));
            for f in &s.frames {
                let place = match (&f.path, f.line) {
                    (Some(p), Some(l)) => format!("{}:{}", p.file_name().unwrap_or_default().to_string_lossy(), l + 1),
                    _ => String::new(),
                };
                left.push(Row { shown: f.level == s.frame, ..Row::new(f.function.as_str(), place, About::Frame(f.level)) });
            }
            if s.threads.len() > 1 {
                left.push(title("TASKS"));
                for t in &s.threads {
                    left.push(Row { shown: t.id == s.thread, ..Row::new(t.name.as_str(), t.function.as_str(), About::Task(t.id)) });
                }
            }
        }
        left.push(title("BREAKPOINTS"));
        for m in &self.marks.breakpoints {
            let text = format!("{}:{}", self.relative(&m.at.path), m.at.line + 1);
            left.push(Row::new(text, m.refused.clone().unwrap_or_else(|| m.at.rule.to_string()), About::Breakpoint(m.at.path.clone(), m.at.line)));
        }
        if self.marks.breakpoints.is_empty() {
            left.push(Row::new("none; Ctrl+K sets one on the line", "", About::Title));
        }
        if d.pins != 0 {
            left.push(title("STOP WHEN A PIN CHANGES"));
            left.extend(debug::pin_list(d.pins).into_iter().map(|p| Row::new(self.project.board.pin(p), "", About::Pin(p))));
        }
        right.push(title("WATCHES"));
        for (ix, w) in d.watches.iter().enumerate() {
            let known = s.watches.iter().find(|(n, _)| n == w).filter(|_| self.stopped());
            let value = known.map_or("read at the next stop".into(), |(_, v)| v.clone().unwrap_or_else(|e| e));
            right.push(Row::new(w.as_str(), value, About::Watch(ix)));
        }
        if d.watches.is_empty() {
            right.push(Row::new("none; w adds one, such as speed * 2", "", About::Title));
        }
        if self.stopped() {
            right.push(title("VALUES HERE"));
            right.extend(s.values().into_iter().map(|v| {
                let sign = if v.open { "▾ " } else if v.more { "▸ " } else { "" };
                Row::new(format!("{}{sign}{}", "  ".repeat(v.depth), v.name), v.value, About::Value(v.path.into(), v.value.into(), v.more))
            }));
        }
        [left, right]
    }

    /// Hands the panel what it shows next.
    pub fn show_debugger(&self) {
        let d = &self.debug;
        let state = match d.state {
            State::Off => "Ctrl+D runs until a breakpoint; without a board, in the simulation.",
            State::Preparing | State::Building => "Building for the debugger",
            State::Starting => "Connecting",
            State::Running => "Running",
            State::Ending => "Ending",
            State::Stopped => d.snapshot.reason.as_str(),
        };
        let older = if d.edited && self.busy_debugging() { " (the code was changed since the build, so lines may be off)" } else { "" };
        let sides = self.debug_rows();
        d.panel.0.update(|p| {
            p.head = format!("{state}{older}");
            p.at = [0, 1].map(|i| d.at[i].min(sides[i].len().saturating_sub(1)));
            p.right = d.right;
            p.sides = sides;
        });
    }

    pub fn debug_hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut keys = match self.debug.state {
            State::Off => vec![("^D", "Debug")],
            State::Running => vec![("p", "Pause"), ("q", "End")],
            State::Stopped => vec![("c", "Go on"), ("n", "Next line"), ("s", "Into"), ("f", "Out"), ("h", "To the caret"), ("q", "End")],
            _ => vec![("q", "End")],
        };
        keys.extend([("w", "Watch"), ("e", "Change"), ("i", "Pins"), ("↑↓←→", "Choose"), ("Enter", "Show"), ("d", "Remove"), ("Esc", "Editor"), ("F6", "Panel")]);
        keys
    }

    pub fn debug_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.debug.panel.0.update(|v| std::mem::take(&mut v.inputs)) {
            match input {
                WidgetInput::Key { key, .. } => self.debug_key(key, session)?,
                WidgetInput::Pointer { kind: PointerKind::Wheel { y, .. }, .. } => self.move_in_panel(y as isize),
                WidgetInput::Pointer { column, row, kind: PointerKind::Down(PointerButton::Left), .. } if row > 0 => {
                    let (right, ix) = self.debug.panel.0.read(|p| {
                        let split = p.split.get();
                        let right = if split == 0 { p.right } else { column as usize >= split };
                        (right, p.top[right as usize].get() + row as usize - 1)
                    });
                    if ix < self.debug_rows()[right as usize].len() {
                        self.debug.right = right;
                        self.debug.at[right as usize] = ix;
                        self.debug_key(KeySymbol::Enter, session)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Moves over the titles, which cannot be chosen.
    fn move_in_panel(&mut self, by: isize) {
        let side = self.debug.right as usize;
        let rows = &self.debug_rows()[side];
        let mut at = self.debug.at[side].min(rows.len().saturating_sub(1)) as isize;
        while let Some(next) = rows.get((at + by.signum()).max(-1) as usize) {
            at += by.signum();
            if next.about != About::Title {
                self.debug.at[side] = at as usize;
                return;
            }
        }
    }

    fn debug_key(&mut self, key: KeySymbol, session: &mut Session) -> Result<()> {
        self.status = None;
        let side = self.debug.right as usize;
        let here = self.debug_rows()[side].get(self.debug.at[side]).map(|r| r.about.clone());
        match key {
            KeySymbol::Up => self.move_in_panel(-1),
            KeySymbol::Down => self.move_in_panel(1),
            KeySymbol::Left => self.debug.right = false,
            KeySymbol::Right => self.debug.right = true,
            KeySymbol::Character('c') => return self.debug(session),
            KeySymbol::Character('n') => self.step(Command::StepOver),
            KeySymbol::Character('s') => self.step(Command::StepInto),
            KeySymbol::Character('f') => self.step(Command::StepOut),
            KeySymbol::Character('p') => self.step(Command::Pause),
            KeySymbol::Character('q') => self.stop_debugging(),
            KeySymbol::Character('w') => return self.ask(Prompt::Watch, session),
            KeySymbol::Character('i') => return self.ask(Prompt::Pins, session),
            KeySymbol::Character('h') => self.run_to_caret(session),
            KeySymbol::Character('e') => match here {
                Some(About::Breakpoint(path, line)) => return self.ask_rule(Some((path, line)), session),
                Some(About::Value(path, now, false)) if !path.is_empty() => {
                    self.debug.value = Some((path, now));
                    return self.ask(Prompt::SetValue, session);
                }
                Some(About::Value(..)) => self.say("Open it with Enter and change one of its parts.", Tone::Hint),
                _ => self.say("Choose a value or a breakpoint to change.", Tone::Hint),
            },
            KeySymbol::Enter => match here {
                Some(About::Frame(frame)) => self.step(Command::Select { thread: self.debug.snapshot.thread, frame }),
                Some(About::Task(thread)) => self.step(Command::Select { thread, frame: 0 }),
                Some(About::Breakpoint(path, line)) => return self.open(&path, Some((line, 0)), session),
                Some(About::Value(path, _, true)) => self.flip_value(&path),
                _ => {}
            },
            KeySymbol::Character('d') | KeySymbol::Delete => match here {
                Some(About::Breakpoint(path, line)) => {
                    self.marks.flip(&path, line);
                    self.send_breakpoints();
                }
                Some(About::Watch(ix)) => {
                    self.debug.watches.remove(ix);
                    self.send_debugger(Command::Watch(self.debug.watches.clone()));
                }
                Some(About::Pin(p)) => {
                    self.debug.pins &= !(1 << p);
                    self.send_debugger(Command::Pins(self.debug.pins));
                }
                _ => self.say("Choose a breakpoint, a pin or a watch to remove.", Tone::Hint),
            },
            _ => {}
        }
        Ok(())
    }
}

impl CustomWidget for Lists {
    fn type_name(&self) -> &str {
        "debugger"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        let (width, height) = (area.width as usize, area.height as usize);
        if width < 4 || height == 0 {
            return;
        }
        let ink = |c: Color| CellStyle::new().fg(c);
        buf.set_stringn(area.x, area.y, &self.head, width, ink(COPPER));
        let wide = width >= WIDE;
        let split = if wide { width / 2 } else { 0 };
        self.split.set(split);
        for side in 0..2 {
            let active = side == self.right as usize;
            if !wide && !active {
                continue;
            }
            let (x, width) = if wide { (area.x + (side * split) as i32, if side == 0 { split - 1 } else { width - split }) } else { (area.x, width) };
            let rows = height - 1;
            let at = self.at[side];
            // The title above the first row stays in sight with it.
            let top = self.top[side].get().min(at.saturating_sub(1)).max((at + 1).saturating_sub(rows));
            self.top[side].set(top);
            for (n, (ix, row)) in self.sides[side].iter().enumerate().skip(top).take(rows).enumerate() {
                let y = area.y + 1 + n as i32;
                if row.about == About::Title {
                    buf.set_stringn(x + 1, y, &row.text, width - 1, ink(DIM));
                    continue;
                }
                let here = active && context.focused() && ix == at;
                if here {
                    buf.set_style(Rect::new(x, y, width as u16, 1), CellStyle::new().bg(Color::Rgb(0x2a, 0x6a, 0x50)));
                    buf.set_stringn(x, y, "▸", 1, ink(COPPER));
                }
                let name = if side == 1 { ink(BLUE) } else if row.shown { ink(YELLOW).bold() } else { ink(SILK) };
                let text = if row.shown { format!("{} ◂", row.text) } else { row.text.clone() };
                let end = buf.set_stringn(x + 2, y, &text, width - 2, name);
                let room = (x + width as i32 - end - 2).max(0) as usize;
                if side == 1 {
                    buf.set_stringn(end + 2, y, &row.detail, room, ink(SILK));
                } else {
                    let long = row.detail.chars().count().min(room);
                    buf.set_stringn(x + (width - long) as i32, y, &row.detail, long, ink(DIM));
                }
            }
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 2), Size::new(80, 10))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        let control = matches!(event, WidgetInput::Key { modifiers, .. } if modifiers.control);
        if control || matches!(event, WidgetInput::Paste { .. } | WidgetInput::Text { .. }) {
            return EventResult::Ignored;
        }
        queue(&mut self.inputs, event, false, context)
    }

    fn accessibility(&self) -> Accessibility {
        let row = self.sides[self.right as usize].get(self.at[self.right as usize]);
        let row = row.map(|r| format!("{} {}", r.text, r.detail)).unwrap_or_default();
        Accessibility::default().label("Debugger").value(format!("{}. {row}", self.head))
    }
}
