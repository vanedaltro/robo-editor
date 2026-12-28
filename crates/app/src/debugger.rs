//! Step debugging: breakpoints in the editor and the session with the board.

use solder_core::board::PinSet;
use crate::log::Tone;
use crate::session::{Connection, Next, Task};
use crate::workspace::{BottomTab, Tab, Workspace};
use futures::StreamExt as _;
use futures::channel::{mpsc::{UnboundedReceiver, unbounded}, oneshot};
use gpui::{
    App, AppContext as _, AssetSource, Context, Entity, Hsla, MouseButton, MouseDownEvent, ParentElement as _, SharedString,
    Styled as _, Subscription, Task as Work, Window, actions,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{
    EditorState, GutterColumn, InlayHintProvider, Input, InputEditsEvent, InputEvent, InputHitArea, InputState, LineDecoration,
    LineDecorationProvider, Rope, RopeExt as _,
};
use lsp_types::{InlayHint, InlayHintLabel};
use gpui_component::{ActiveTheme as _, WindowExt as _, v_flex};
use solder_core::clock::Instant;
use solder_core::disk;
use solder_core::debug::{self, Breakpoint, Command, Event, PROBES, Plan, Rule, Session, Snapshot, Unavailable, simulated};
use solder_core::project::is_source;
use solder_core::serial::SIMULATED_BOARD;
use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

actions!(solder_debug, [Debug, EditBreakpoint, Pause, RunToCursor, StepOver, StepInto, StepOut, StopDebugging, ToggleBreakpoint]);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Off,
    /// Reading the project's settings.
    Preparing,
    /// Writing the program and connecting.
    Starting,
    Running,
    Stopped,
    Ending,
}

/// A breakpoint as the editor shows it.
#[derive(Clone)]
pub struct Mark {
    pub at: Breakpoint,
    /// Its line in the file on disk, unless it was set in text not saved yet.
    pub saved: Option<u32>,
    /// Why the debugger could not set it.
    pub refused: Option<String>,
}

/// What the gutters of all editors show.
#[derive(Default)]
pub struct Marks {
    pub breakpoints: Vec<Mark>,
    /// Where the program is, and whether that is the innermost function.
    current: Option<(PathBuf, u32, bool)>,
    /// What the names in that function stand for.
    values: Vec<(String, String)>,
}

impl Marks {
    /// The file on disk is now what the editor shows.
    pub fn saved(&mut self, path: &Path) {
        self.breakpoints.iter_mut().filter(|m| m.at.path == path).for_each(|m| m.saved = Some(m.at.line));
    }

    /// Edits are thrown away, so breakpoints go back to their lines in the file
    /// on disk. `now` is the text that goes, `then` the one that stays.
    pub fn discard(&mut self, path: &Path, now: &str, then: &str) {
        for m in self.breakpoints.iter_mut().filter(|m| m.at.path == path) {
            m.at.line = m.saved.unwrap_or_else(|| line_before(m.at.line, now, then));
            m.saved = Some(m.at.line);
        }
        self.join();
    }

    /// Two on one line would need two clicks to remove.
    fn join(&mut self) {
        let mut seen = Vec::new();
        self.breakpoints.retain(|m| {
            let place = (m.at.path.clone(), m.at.line);
            !seen.contains(&place) && { seen.push(place); true }
        });
    }
}

/// Where a line of `now` is in `then`, going by the equal lines above and below the changes.
fn line_before(line: u32, now: &str, then: &str) -> u32 {
    let (now, then): (Vec<&str>, Vec<&str>) = (now.split('\n').collect(), then.split('\n').collect());
    let above = now.iter().zip(&then).take_while(|(a, b)| a == b).count();
    let most = now.len().min(then.len()) - above;
    let below = now.iter().rev().zip(then.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
    let line = line as usize;
    let at = if line < above {
        line
    } else if line >= now.len() - below {
        line + then.len() - now.len()
    } else {
        // In text that never was on disk: the nearest line that stays.
        line.min(then.len() - below)
    };
    at.min(then.len() - 1) as u32
}

/// What a debug build is for.
enum Planned {
    Board(Plan),
    Simulated(simulated::Plan),
}

pub struct Debugger {
    pub state: State,
    /// This session is, or the last one was, with the simulation and not with a board.
    pub simulated: bool,
    pub marks: Rc<RefCell<Marks>>,
    pub snapshot: Snapshot,
    pub watches: Vec<String>,
    pub watch_input: Entity<InputState>,
    /// The values whose parts are shown.
    open: Vec<String>,
    /// The GPIOs that stop a simulated sketch when it changes them, a bit for each.
    pub pins: PinSet,
    pub pin_input: Entity<InputState>,
    /// Who waits for the value of an expression.
    asked: Vec<(String, oneshot::Sender<Result<String, String>>)>,
    session: Option<Session>,
    /// Events of older sessions carry an older number and are ignored.
    epoch: usize,
    next_id: u64,
    /// The code changed after the program was built, so lines may be off.
    edited: bool,
    _submit: [Subscription; 2],
}

impl Debugger {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let watch_input = cx.new(|cx| InputState::new(window, cx).placeholder("Watch a value, such as speed or buffer[0]"));
        let submit = cx.subscribe_in(&watch_input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.add_watch(window, cx);
            }
        });
        let pin_input = cx.new(|cx| InputState::new(window, cx).placeholder("A pin, such as 4"));
        let submit_pin = cx.subscribe_in(&pin_input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.add_pins(window, cx);
            }
        });
        Self {
            open: Vec::new(),
            pins: 0,
            pin_input,
            asked: Vec::new(),
            state: State::Off,
            simulated: false,
            marks: Rc::default(),
            snapshot: Snapshot::default(),
            watches: Vec::new(),
            watch_input,
            session: None,
            epoch: 0,
            next_id: 1,
            edited: false,
            _submit: [submit, submit_pin],
        }
    }

    pub fn active(&self) -> bool {
        self.state != State::Off
    }

    /// Whether the circuit stands still because the program does.
    pub fn holds_simulation(&self) -> bool {
        self.simulated && self.state == State::Stopped
    }

    pub fn send(&self, command: Command) {
        if let Some(s) = &self.session {
            s.send(command);
        }
    }

    /// Ends the session and waits until the probe is free.
    pub fn end(&mut self) {
        self.epoch += 1;
        self.session = None;
        self.state = State::Off;
        self.asked.clear();
        self.marks.borrow_mut().current = None;
        for m in &mut self.marks.borrow_mut().breakpoints {
            m.refused = None;
        }
    }

    /// For another project: breakpoints and watches belong to the old one.
    pub fn forget(&mut self) {
        self.end();
        self.marks.borrow_mut().breakpoints.clear();
        self.watches.clear();
        self.open.clear();
        self.pins = 0;
        self.snapshot = Snapshot::default();
    }

    /// Sets the breakpoints of the last time that this project was open.
    pub fn restore(&mut self, root: &Path) {
        let kept = debug::marks::kept(root, self.next_id);
        self.next_id += kept.len() as u64;
        self.marks.borrow_mut().breakpoints = kept.into_iter().map(|at| Mark { saved: Some(at.line), at, refused: None }).collect();
    }

    /// What a new session needs to know besides the breakpoints and watches.
    fn send_wishes(&self) {
        if self.pins != 0 && self.simulated {
            self.send(Command::Pins(self.pins));
        }
        if !self.open.is_empty() {
            self.send(Command::Open(self.open.clone()));
        }
    }

    fn breakpoints(&self) -> Vec<Breakpoint> {
        self.marks.borrow().breakpoints.iter().map(|m| m.at.clone()).collect()
    }

    fn send_breakpoints(&self) {
        self.send(Command::Breakpoints(self.breakpoints()));
    }
}

/// Draws breakpoints and the current line in one editor.
struct Gutter {
    marks: Rc<RefCell<Marks>>,
    path: PathBuf,
}

/// Writes the values behind the lines while the program stands in this file.
struct Beside {
    marks: Rc<RefCell<Marks>>,
    path: PathBuf,
}

impl InlayHintProvider for Beside {
    fn inlay_hints(&self, text: &Rope, _: Range<usize>, _: &mut Window, _: &mut App) -> Work<anyhow::Result<Vec<InlayHint>>> {
        let marks = self.marks.borrow();
        let line = marks.current.as_ref().filter(|c| c.0 == self.path).map(|c| c.1);
        let found = line.map(|l| debug::beside(&text.to_string(), l, &marks.values)).unwrap_or_default();
        Work::ready(Ok(found.into_iter().map(|(line, said)| InlayHint {
            position: text.offset_to_position(text.line_end_offset(line as usize)),
            label: InlayHintLabel::String(format!("   {said}")),
            kind: None,
            text_edits: None,
            tooltip: None,
            padding_left: Some(true),
            padding_right: None,
            data: None,
        }).collect()))
    }
}

const ICON: &str = "solder/breakpoint.svg";
/// With a rule, and one that only writes.
const RULED: &str = "solder/breakpoint-rule.svg";
const SAYS: &str = "solder/breakpoint-says.svg";

impl LineDecorationProvider for Gutter {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let (marks, theme) = (self.marks.borrow(), cx.theme());
        let current = marks.current.iter().filter(|(p, ..)| *p == self.path).map(|(_, line, innermost)| {
            let color: Hsla = if *innermost { theme.warning } else { theme.info };
            LineDecoration::new(*line as usize).with_background(color.opacity(0.22))
        });
        let breakpoints = marks.breakpoints.iter().filter(|m| m.at.path == self.path).map(|m| {
            let color = if m.refused.is_some() { theme.muted_foreground } else if m.at.rule.say.is_empty() { theme.danger } else { theme.info };
            let icon = if !m.at.rule.say.is_empty() { SAYS } else if m.at.rule == Rule::default() { ICON } else { RULED };
            LineDecoration::new(m.at.line as usize).with_gutter_icon(icon, color)
        });
        current.chain(breakpoints).filter(|d| rows.contains(&d.row())).collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

#[cfg(target_family = "wasm")]
use crate::web::Icons;
#[cfg(not(target_family = "wasm"))]
use gpui_kit_assets::AllAssets as Icons;

/// The icon catalogue and Solder's own breakpoint dot.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        match path {
            ICON => Ok(Some(Cow::Borrowed(include_bytes!("../assets/icons/breakpoint.svg")))),
            RULED => Ok(Some(Cow::Borrowed(include_bytes!("../assets/icons/breakpoint-rule.svg")))),
            SAYS => Ok(Some(Cow::Borrowed(include_bytes!("../assets/icons/breakpoint-says.svg")))),
            _ => Icons.load(path),
        }
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Icons.list(path)
    }
}

impl Workspace {
    // ---- Breakpoints ----

    /// Shows breakpoints in a new editor and keeps them on their lines as it changes.
    pub fn watch_breakpoints(&self, path: &Path, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        if !is_source(path) {
            return;
        }
        let gutter = Rc::new(Gutter { marks: self.debug.marks.clone(), path: path.into() });
        let beside = Rc::new(Beside { marks: self.debug.marks.clone(), path: path.into() });
        editor.update(cx, |e, cx| {
            e.create_line_decorations_collection(gutter, cx);
            e.lsp_mut().inlay_hint_provider = Some(beside);
        });
        let path = path.to_path_buf();
        // Ends with the editor.
        cx.subscribe(editor, move |this, _, event: &InputEditsEvent, _| {
            let mut marks = this.debug.marks.borrow_mut();
            let Marks { breakpoints, current, .. } = &mut *marks;
            for (edit, _) in event.edits() {
                let (start, old, new) = (edit.start_position, edit.old_end_position, edit.new_end_position);
                let shift = |line: &mut u32| {
                    *line = debug::moved(*line, start.row as u32, start.column as u32, old.row as u32, new.row as u32);
                };
                breakpoints.iter_mut().filter(|m| m.at.path == path).for_each(|m| shift(&mut m.at.line));
                current.iter_mut().filter(|c| c.0 == path).for_each(|c| shift(&mut c.1));
            }
            marks.join();
            drop(marks);
            this.debug.edited = true;
        })
        .detach();
    }

    /// A press in the gutter of the open file, before the editor sees it.
    pub fn press_editor(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(event.button, MouseButton::Left | MouseButton::Right) || crate::DEMO {
            return;
        }
        let Some((path, hit)) = self.active_tab().and_then(|t| Some((t.path.clone(), t.editor.read(cx).hit_test(event.position)?)))
        else {
            return;
        };
        if let (InputHitArea::Gutter { column, .. }, Some(row)) = (hit.area, hit.row)
            && column != Some(GutterColumn::FoldIcons)
            && is_source(&path)
        {
            if event.button == MouseButton::Left {
                self.flip_breakpoint(path, row as u32, cx);
            } else {
                self.ask_rule(path, row as u32, window, cx);
            }
            cx.stop_propagation();
        }
    }

    /// The line of the cursor, if code is in front.
    fn cursor_line(&self, cx: &App) -> Option<(PathBuf, u32)> {
        let tab = self.active_tab().filter(|t| !self.show_circuit && is_source(&t.path))?;
        Some((tab.path.clone(), tab.editor.read(cx).cursor_position().line))
    }

    pub fn toggle_breakpoint(&mut self, _: &ToggleBreakpoint, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, line)) = self.cursor_line(cx) {
            self.flip_breakpoint(path, line, cx);
        }
    }

    pub fn edit_breakpoint(&mut self, _: &EditBreakpoint, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, line)) = self.cursor_line(cx) {
            self.ask_rule(path, line, window, cx);
        }
    }

    pub fn run_to_cursor(&mut self, _: &RunToCursor, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line)) = self.cursor_line(cx) else { return };
        match self.debug.state {
            State::Stopped => self.step(Command::RunTo { path, line }, cx),
            State::Off => self.notify_error("Start debugging first. While the program stands still, this lets it run to the cursor.", window, cx),
            _ => self.notify_error("Pause the program first.", window, cx),
        }
    }

    /// Asks when a breakpoint counts and what it does, and sets it if there is none.
    pub fn ask_rule(&mut self, path: PathBuf, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.debug.marks.borrow().breakpoints.iter().find(|m| m.at.path == path && m.at.line == line).map(|m| m.at.rule.clone()).unwrap_or_default();
        let from = if old.from > 1 { old.from.to_string() } else { String::new() };
        let mut field = |hint: &'static str, value: String| cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value));
        let fields = [field("Always, or such as speed > 100", old.when), field("1", from), field("Nothing, or such as: speed is {speed}", old.say)];
        let place = format!("{}:{}", path.file_name().unwrap_or_default().to_string_lossy(), line + 1);
        let weak = cx.weak_entity();
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                fields[0].update(cx, |i, cx| i.focus(window, cx));
            }
            let (weak, path, values) = (weak.clone(), path.clone(), fields.clone());
            let apply = Rc::new(move |window: &mut Window, cx: &mut App| {
                let [when, from, say] = values.each_ref().map(|f| f.read(cx).value().trim().to_string());
                let from = if from.is_empty() { Ok(0) } else { from.parse() };
                weak.update(cx, |this, cx| match from {
                    Ok(from) => {
                        this.set_rule(path.clone(), line, Rule { when, from, say }, cx);
                        true
                    }
                    Err(_) => {
                        this.notify_error("The count is a number, such as 5.", window, cx);
                        false
                    }
                }).unwrap_or(true)
            });
            let ok = apply.clone();
            let muted = cx.theme().muted_foreground;
            let row = |label: &'static str, ix: usize| v_flex().gap_1().child(label).child(Input::new(&fields[ix]));
            dialog
                .title(format!("Breakpoint at {place}"))
                .child(v_flex().gap_3()
                    .child(row("Only if this is true", 0))
                    .child(row("From which time on that the program gets here", 1))
                    .child(row("Write this to the output and go on, instead of stopping", 2))
                    .child(gpui::div().text_xs().text_color(muted).child("Values are in braces. Conditions and texts are C++ expressions that may use everything the function sees. Each check halts the program for a moment."))
                    .child(Button::new("set-rule").primary().label("Set breakpoint").on_click(move |_, window, cx| {
                        if ok(window, cx) {
                            window.close_dialog(cx);
                        }
                    })))
                .on_ok(move |_, window, cx| apply(window, cx))
        });
    }

    pub fn set_rule(&mut self, path: PathBuf, line: u32, rule: Rule, cx: &mut Context<Self>) {
        let there = self.debug.marks.borrow().breakpoints.iter().any(|m| m.at.path == path && m.at.line == line);
        if !there {
            self.flip_breakpoint(path.clone(), line, cx);
        }
        let d = &mut self.debug;
        if let Some(m) = d.marks.borrow_mut().breakpoints.iter_mut().find(|m| m.at.path == path && m.at.line == line) {
            // A new number, so that the debugger takes it as another one.
            (m.at.rule, m.at.id, m.refused) = (rule, d.next_id, None);
        }
        d.next_id += 1;
        self.breakpoints_changed(cx);
    }

    fn breakpoints_changed(&mut self, cx: &mut Context<Self>) {
        self.debug.send_breakpoints();
        self.keep_breakpoints();
        self.redraw_editors(cx);
        cx.notify();
    }

    /// Remembers the breakpoints for the next time that the project is opened.
    pub fn keep_breakpoints(&self) {
        if let Some(p) = &self.project {
            debug::marks::keep(&p.root, &self.debug.breakpoints());
        }
    }

    pub fn flip_breakpoint(&mut self, path: PathBuf, line: u32, cx: &mut Context<Self>) {
        let dirty = self.tabs.iter().any(|t| t.path == path && t.dirty);
        let d = &mut self.debug;
        {
            let list = &mut d.marks.borrow_mut().breakpoints;
            let before = list.len();
            list.retain(|m| m.at.path != path || m.at.line != line);
            if list.len() == before {
                list.push(Mark { at: Breakpoint { id: d.next_id, path, line, rule: Rule::default() }, saved: (!dirty).then_some(line), refused: None });
                d.next_id += 1;
            }
        }
        self.breakpoints_changed(cx);
    }

    fn redraw_editors(&self, cx: &mut Context<Self>) {
        for Tab { editor, .. } in &self.tabs {
            editor.update(cx, |_, cx| cx.notify());
        }
    }

    // ---- Starting ----

    /// Starts debugging, or lets a halted program go on.
    pub fn debug(&mut self, _: &Debug, window: &mut Window, cx: &mut Context<Self>) {
        // The same key simulates the schematic in front, unless a program waits to go on.
        if self.debug.state == State::Off && let Some(s) = self.active_schematic().cloned() {
            return s.update(cx, |s, cx| s.run(window, cx));
        }
        match self.debug.state {
            State::Off => self.prepare_debug(None, window, cx),
            State::Stopped => self.debug.send(Command::Continue),
            _ => {}
        }
    }

    /// Whether Debug means the simulated board, as the port menu shows it.
    pub fn debugs_simulation(&self) -> bool {
        self.session.port.as_deref() == Some(SIMULATED_BOARD) || self.session.simulation().is_some()
    }

    /// Works out what debugging needs, away from the UI thread.
    pub fn prepare_debug(&mut self, probe: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        if self.asks_board(window, cx) || self.session.job.is_some() || self.debug.active() || !self.save_all(window, cx) {
            return;
        }
        // From here on: the build uses what was just saved.
        self.debug.edited = false;
        self.bottom = BottomTab::Output;
        self.compiler.clear();
        self.show_diagnostics(cx);
        self.session.output.clear();
        self.debug.state = State::Preparing;
        let in_simulator = probe.is_none() && self.debugs_simulation();
        self.debug.simulated = in_simulator;
        if !in_simulator {
            self.language.with(|c| c.build_starts());
        }
        self.debug.epoch += 1;
        let epoch = self.debug.epoch;
        let report = self.facts.borrow().report.clone();
        let own = self.rest.kept.clone();
        let work = cx.background_executor().spawn(async move {
            if in_simulator {
                return simulated::plan(&project).map(Planned::Simulated);
            }
            if let Some(id) = probe {
                debug::remember_probe(&project.root, id).map_err(|e| Unavailable::Other(format!("{e:#}")))?;
            }
            debug::plan_with(&own, &project, &report, probe).map(Planned::Board)
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let plan = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.debug.epoch != epoch || this.debug.state != State::Preparing {
                    return;
                }
                this.debug.state = State::Off;
                if plan.is_err() {
                    this.language.with(|c| c.build_finished(false));
                }
                match plan {
                    Ok(Planned::Board(plan)) => this.build_for_debug(plan, window, cx),
                    Ok(Planned::Simulated(plan)) => {
                        plan.notes.iter().for_each(|n| this.session.output.push(n.clone(), Tone::Hint));
                        let (steps, root) = (plan.build.clone(), plan.root.clone());
                        this.run_job(Task::DebugSimulated(Box::new(plan)), steps, root, window, cx);
                    }
                    Err(Unavailable::Missing(m)) => this.missing_tool(m, Next::Debug, window, cx),
                    Err(Unavailable::ChooseProbe(why)) => this.ask_for_probe(why, window, cx),
                    Err(Unavailable::Other(why)) => this.session.output.push(why, Tone::Error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_for_probe(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.session.output.push("Choose a debug probe to go on.", Tone::Hint);
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let choices = PROBES.iter().map(|p| {
                let weak = weak.clone();
                Button::new(p.id).outline().label(format!("Debug with {}", p.name)).on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    let _ = weak.update(cx, |this, cx| this.prepare_debug(Some(p.id), window, cx));
                })
            });
            let weak = weak.clone();
            let without = Button::new("no-probe").outline().label("None: debug in the simulation").on_click(move |_, window, cx| {
                window.close_dialog(cx);
                let _ = weak.update(cx, |this, cx| {
                    this.select_port(SIMULATED_BOARD.into(), window, cx);
                    this.prepare_debug(None, window, cx);
                });
            });
            dialog
                .title("Which debug probe do you have?")
                .child(v_flex().gap_3().children(why.split("\n\n").map(|p| p.to_string())))
                .child(v_flex().gap_2().pt_3().children(choices).child(without))
                .child("Solder remembers this in solder.json. For another probe, set debug_tool in platformio.ini.")
        });
    }

    fn build_for_debug(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(why) = self.debugger_may_confuse(plan.needs_port) {
            return self.session.output.push(why, Tone::Error);
        }
        for n in &plan.notes {
            let tone = if n.starts_with("Warning") { Tone::Warning } else { Tone::Hint };
            self.session.output.push(n.clone(), tone);
        }
        let (steps, root) = (plan.build.clone(), plan.root.clone());
        self.run_job(Task::Debug(Box::new(plan)), steps, root, window, cx);
    }

    /// The build is done: connect to the board.
    pub fn launch_debugger(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        if plan.needs_port && matches!(self.session.link, Some(Connection::Serial(_))) {
            self.disconnect(cx);
        }
        let output = &mut self.session.output;
        output.push(format!("$ {}", plan.debugger.display()), Tone::Command);
        output.push("Writing the program to the board and connecting the debugger.", Tone::Hint);
        let d = &mut self.debug;
        d.epoch += 1;
        d.snapshot = Snapshot::default();
        let (tx, rx) = unbounded();
        let session = Session::start_with(&self.rest.kept, &plan.debugger, &plan.root, d.breakpoints(), d.watches.clone(), move |e| {
            drop(tx.unbounded_send((Instant::now(), e)));
        });
        match session {
            Ok(s) => {
                d.session = Some(s);
                d.state = State::Starting;
                d.send_wishes();
            }
            Err(e) => {
                self.language.with(|c| c.build_finished(false));
                return output.push(format!("Could not start the debugger: {e}"), Tone::Error);
            }
        }
        self.follow_debugger(rx, window, cx);
    }

    /// The build for the simulator is done: run it with a debugger attached.
    pub fn launch_simulated_debugger(&mut self, plan: simulated::Plan, window: &mut Window, cx: &mut Context<Self>) {
        let output = &mut self.session.output;
        output.push(format!("$ {}", plan.adapter.display()), Tone::Command);
        output.push("Starting the simulation and connecting the debugger.", Tone::Hint);
        let d = &mut self.debug;
        d.epoch += 1;
        d.snapshot = Snapshot::default();
        let (tx, rx) = unbounded();
        let (session, tether) = Session::simulated(&plan, d.breakpoints(), d.watches.clone(), move |e| {
            drop(tx.unbounded_send((Instant::now(), e)));
        });
        // Ends an older simulation, which must not take the new session with it.
        self.launch_tied(plan.program, tether, window, cx);
        self.debug.session = Some(session);
        self.debug.send_wishes();
        self.debug.state = State::Starting;
        self.follow_debugger(rx, window, cx);
    }

    /// Takes what the session reports, with the time of each event.
    fn follow_debugger(&mut self, mut rx: UnboundedReceiver<(Instant, Event)>, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.debug.epoch;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = rx.next().await {
                let batch = crate::session::drain(first, &mut rx);
                let ok = this.update_in(cx, |this, window, cx| {
                    if this.debug.epoch != epoch {
                        return false;
                    }
                    for (at, e) in batch {
                        this.on_debug(at, e, window, cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(16)).await;
            }
        })
        .detach();
    }

    // ---- The session ----

    fn on_debug(&mut self, at: Instant, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug.simulated && let Event::Running | Event::Stopped(_) = event {
            let still = event != Event::Running;
            self.live.hold(still, at);
            self.session.clock.hold(still, at);
        }
        match event {
            Event::Output(line) => {
                let hint = debug::explain(&line);
                let failed = hint.is_some() || line.starts_with("Error");
                self.session.output.push(line, if failed { Tone::Error } else { Tone::Plain });
                if let Some(h) = hint {
                    self.session.output.push(h, Tone::Hint);
                }
            }
            Event::Ready => {
                let text = if self.debug.simulated { "The debugger holds the simulation." } else { "Connected to the board." };
                self.session.output.push(text, Tone::Success);
            }
            Event::Running => {
                if self.debug.state != State::Ending {
                    self.debug.state = State::Running;
                }
                self.debug.asked.clear();
                self.show_current(None, cx);
            }
            Event::Stopped(s) => {
                // The same stop again, for another frame or watch, moves nothing.
                let place = |s: &Snapshot| (s.thread, s.frame);
                let moved = self.debug.state != State::Stopped || place(&s) != place(&self.debug.snapshot);
                if self.debug.state != State::Ending {
                    self.debug.state = State::Stopped;
                }
                self.debug.snapshot = *s;
                {
                    let s = &self.debug.snapshot;
                    let watched = s.watches.iter().filter_map(|(n, v)| Some((n.clone(), v.clone().ok()?))).filter(|(n, _)| !s.locals.iter().any(|l| l.0 == *n));
                    self.debug.marks.borrow_mut().values = s.locals.iter().cloned().chain(watched).collect();
                }
                if moved {
                    self.bottom = BottomTab::Debug;
                    self.show_frame(window, cx);
                } else {
                    let place = self.debug.marks.borrow().current.clone();
                    self.show_current(place, cx);
                }
            }
            Event::Breakpoint { id, line } => {
                let list = &mut self.debug.marks.borrow_mut().breakpoints;
                if let Some(m) = list.iter_mut().find(|m| m.at.id == id) {
                    match line {
                        // GDB may pick the next line with code. After edits its
                        // lines are those of the older text, so leave the mark.
                        Ok(line) if !self.debug.edited => (m.at.line, m.saved) = (line, Some(line)),
                        Ok(_) => {}
                        Err(why) => {
                            self.session.output.push(why.clone(), Tone::Warning);
                            m.refused = Some(why);
                        }
                    }
                }
                self.keep_breakpoints();
                self.redraw_editors(cx);
            }
            Event::Value((what, value)) => {
                if let Some(ix) = self.debug.asked.iter().position(|a| a.0 == what) {
                    let _ = self.debug.asked.remove(ix).1.send(value);
                }
            }
            Event::Error(why) => {
                self.session.output.push(why.clone(), Tone::Error);
                self.notify_error(why, window, cx);
            }
            Event::Ended(why) => {
                let wanted = self.debug.state == State::Ending;
                self.debugging_over(cx);
                // A simulation that ended by itself still says why.
                if self.debug.simulated && (wanted || why.is_some()) {
                    self.disconnect_simulation(cx);
                }
                match why {
                    Some(why) => {
                        self.session.output.push(why.clone(), Tone::Error);
                        self.bottom = BottomTab::Output;
                        self.notify_error(why, window, cx);
                    }
                    None if self.debug.simulated => self.session.output.push("Debugging ended, and the simulation with it.", Tone::Success),
                    None if wanted => self.session.output.push("Debugging ended. The board runs your code from the start.", Tone::Success),
                    None => self.session.output.push("Debugging ended.", Tone::Success),
                }
            }
        }
    }

    /// Ends the session and what shows it.
    pub fn debugging_over(&mut self, cx: &mut Context<Self>) {
        self.show_current(None, cx);
        self.debug.end();
        self.language.with(|c| c.build_finished(false));
    }

    /// Opens the selected frame's file, if it is the user's.
    fn show_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &self.debug.snapshot;
        let place = s.selected().and_then(|f| Some((f.path.clone()?, f.line?, f.level == 0)));
        let own = |p: &Path| self.project.as_ref().is_some_and(|x| p.starts_with(&x.root)) && disk::is_file(p);
        let place = place.filter(|(p, ..)| own(p));
        if let Some((path, line, _)) = &place {
            self.open_file(path, Some((*line, 0)), window, cx);
        }
        self.show_current(place, cx);
    }

    fn show_current(&mut self, place: Option<(PathBuf, u32, bool)>, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.debug.marks.borrow_mut().current, place.clone());
        for Tab { editor, path, .. } in &self.tabs {
            let concerned = [&old, &place].into_iter().flatten().any(|c| c.0 == *path);
            editor.update(cx, |e, cx| if concerned { e.refresh(cx) } else { cx.notify() });
        }
    }

    /// Asks for a value while the program stands still. The answer is short to come.
    pub fn ask_value(&mut self, what: &str) -> Option<oneshot::Receiver<Result<String, String>>> {
        if self.debug.state != State::Stopped {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        self.debug.asked.push((what.into(), tx));
        self.debug.send(Command::Evaluate(what.into()));
        Some(rx)
    }

    /// Shows or hides the parts of a value.
    pub fn flip_value(&mut self, path: &str) {
        let open = &mut self.debug.open;
        let before = open.len();
        open.retain(|p| p != path);
        if open.len() == before {
            open.push(path.into());
        }
        self.debug.send(Command::Open(self.debug.open.clone()));
    }

    /// Asks for a new value for a variable.
    pub fn change_value(&mut self, name: String, now: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(now));
        let weak = cx.weak_entity();
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |i, cx| i.focus(window, cx));
            }
            let (weak, name, value) = (weak.clone(), name.clone(), input.clone());
            let title = format!("New value of {name}");
            let apply = Rc::new(move |cx: &mut App| {
                let value = value.read(cx).value().trim().to_string();
                let _ = weak.update(cx, |this, cx| if !value.is_empty() {
                    this.step(Command::Set { name: name.clone(), value }, cx);
                });
            });
            let ok = apply.clone();
            dialog.title(title).child(v_flex().gap_3().child(Input::new(&input)).child(
                Button::new("set-value").primary().label("Set").on_click(move |_, window, cx| {
                    ok(cx);
                    window.close_dialog(cx);
                })))
                .on_ok(move |_, _, cx| {
                    apply(cx);
                    true
                })
        });
    }

    pub fn add_pins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = self.project.as_ref().map(|p| p.board) else { return };
        let input = self.debug.pin_input.clone();
        match debug::pins(&input.read(cx).value(), board) {
            Ok(pins) => {
                input.update(cx, |i, cx| i.set_value("", window, cx));
                self.set_pins(self.debug.pins | pins, cx);
            }
            Err(why) => self.notify_error(why, window, cx),
        }
    }

    pub fn set_pins(&mut self, pins: PinSet, cx: &mut Context<Self>) {
        self.debug.pins = pins;
        if self.debug.simulated {
            self.debug.send(Command::Pins(pins));
        }
        cx.notify();
    }

    pub fn select_frame(&mut self, thread: u32, frame: u32) {
        self.debug.send(Command::Select { thread, frame });
    }

    /// Whether lines in the editor may differ from those in the running program.
    pub fn debugs_older_code(&self) -> bool {
        self.debug.edited && self.debug.active()
    }

    pub fn step(&mut self, command: Command, cx: &mut Context<Self>) {
        let ready = if command == Command::Pause { State::Running } else { State::Stopped };
        if self.debug.state == ready {
            self.debug.send(command);
            cx.notify();
        }
    }

    pub fn stop_debugging(&mut self, _: &StopDebugging, _: &mut Window, cx: &mut Context<Self>) {
        match self.debug.state {
            State::Off => {
                if matches!(self.session.job.as_ref().map(|j| &j.task), Some(Task::Debug(_) | Task::DebugSimulated(_))) {
                    self.cancel_job(cx);
                }
            }
            State::Preparing => {
                self.debug.end();
                self.language.with(|c| c.build_finished(false));
            }
            _ => {
                self.debug.state = State::Ending;
                if let Some(s) = &self.debug.session {
                    s.stop();
                }
            }
        }
        cx.notify();
    }

    /// Explains why the serial port cannot be opened now, if so. Opening it
    /// toggles the lines that restart the board, under the debugger's feet.
    pub fn debugger_holds_board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let held = self.debug.active() && !self.debug.simulated;
        if held {
            self.notify_error("The debugger is using the board. Stop debugging first. To see Serial output while you debug, press Connect before Debug.", window, cx);
        }
        held
    }

    pub fn add_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.debug.watch_input.clone();
        let text = input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if !self.debug.watches.contains(&text) {
            self.debug.watches.push(text);
            self.debug.send(Command::Watch(self.debug.watches.clone()));
        }
        input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    pub fn remove_watch(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.debug.watches.remove(ix);
        self.debug.send(Command::Watch(self.debug.watches.clone()));
        cx.notify();
    }

    /// Shows a breakpoint in the editor.
    pub fn show_breakpoint(&mut self, at: &Breakpoint, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(&at.path, Some((at.line, 0)), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(marks: &Marks) -> Vec<u32> {
        marks.breakpoints.iter().map(|m| m.at.line).collect()
    }

    #[test]
    fn breakpoints_go_back_when_edits_are_thrown_away() {
        let path = PathBuf::from("main.cpp");
        let mark = |line, saved| Mark { at: Breakpoint { id: line as u64, path: path.clone(), line, rule: Rule::default() }, saved, refused: None };
        // Two lines were added at the top and one before `d`.
        let (now, then) = ("x\ny\na\nb\nc\nz\nd\ne", "a\nb\nc\nd\ne");
        let mut marks = Marks { breakpoints: vec![mark(3, Some(1)), mark(7, None)], ..Marks::default() };
        marks.discard(&path, now, then);
        assert_eq!(lines(&marks), [1, 4]);
        // Saving makes the shifted lines the right ones.
        let mut marks = Marks { breakpoints: vec![mark(3, Some(1))], ..Marks::default() };
        marks.saved(&path);
        marks.discard(&path, now, now);
        assert_eq!(lines(&marks), [3]);
        // Both were on one line of the old text.
        let mut marks = Marks { breakpoints: vec![mark(3, Some(1)), mark(4, Some(1))], ..Marks::default() };
        marks.discard(&path, now, then);
        assert_eq!(lines(&marks), [1]);
    }

    #[test]
    fn a_line_is_found_in_the_older_text() {
        assert_eq!([0, 1, 2].map(|l| line_before(l, "a\nnew\nb", "a\nb")), [0, 1, 1]);
        assert_eq!([0, 5].map(|l| line_before(l, "a\nb\nc\nd\ne\nf", "")), [0, 0]);
        assert_eq!(line_before(0, "", "a\nb"), 0);
        assert_eq!(line_before(2, "a\na\na", "a\na"), 1);
    }
}
