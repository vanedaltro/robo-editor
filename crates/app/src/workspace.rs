//! The main window's state: project, open files and analysis.

use crate::assist::Facts;
use crate::assistant::{Assistant, Start};
use crate::bench::Bench;
use crate::debugger::Debugger;
use crate::instrument::Instrument;
use crate::language::Language;
use crate::live::LivePins;
use crate::plugged::Plugged;
use crate::recent;
use crate::arena::Arena;
use crate::machine::{Changed, Mach};
use crate::schematic::{Happened, Schem};
use crate::scope::Scope;
use crate::session::Session;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, PathPromptOptions, PromptLevel,
    SharedString, Subscription, Task, Window, actions,
};
use gpui_component::WindowExt as _;
use gpui_component::highlighter::{self, DiagnosticSeverity};
use gpui_component::input::{
    self, EditorState, InputEvent, InputState, Position, TabSize,
};
use gpui_component::notification::Notification;
use gpui_component::slider::{SliderEvent, SliderState, SliderValue};
use gpui_component::tree::{TreeItem, TreeState};
use solder_core::agent::Rest;
use solder_core::board::{BOARDS, Board};
use solder_core::diagnostics::Diagnostic;
use solder_core::disk;
use solder_core::lsp::is_foreign;
use solder_core::pins::{self, Severity};
use solder_core::project::{self, Node, Project, Template};
use solder_core::machine::{self, Machine};
use solder_core::schematic::{self, Schematic, from_kicad};
use solder_core::syntax;
use solder_core::tune::{self, Param};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

actions!(solder, [Save, OpenFolder, NewFile, CloseTab, Build, Upload, ToggleConnection, Simulate, Quit]);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Problems,
    Output,
    Monitor,
    Plotter,
    Scope,
    Tests,
    History,
    Debug,
}

pub struct Tab {
    pub path: PathBuf,
    pub language: syntax::Language,
    pub editor: Entity<EditorState>,
    /// A drawing instead of text. The editor is the SPICE text beside it then.
    pub schematic: Option<Entity<Schem>>,
    /// A state machine. The editor is the code that is made from it then.
    pub machine: Option<Entity<Mach>>,
    /// The text last read from or written to disk.
    saved: String,
    pub dirty: bool,
    /// Part of a library or of a tool, so not the user's to change.
    pub read_only: bool,
    /// The user was told the file changed on disk and may now overwrite it.
    conflict: bool,
    _change: Subscription,
    /// Follows the caret of a file of text.
    _moved: Option<Subscription>,
}

impl Tab {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// Whether it is a drawing, whose editor shows other text than that of the file.
    pub fn is_drawn(&self) -> bool {
        self.schematic.is_some() || self.machine.is_some()
    }

    /// What saving writes.
    pub fn text(&self, cx: &App) -> String {
        match (&self.schematic, &self.machine) {
            (Some(s), _) => s.read(cx).text(),
            (_, Some(m)) => m.read(cx).text(),
            _ => self.editor.read(cx).value().to_string(),
        }
    }

    /// Whether another program wrote the file since it was read or saved.
    pub fn changed_on_disk(&self) -> bool {
        disk::read_to_string(&self.path).is_ok_and(|d| d != self.saved)
    }
}

/// A tunable value and its slider.
pub struct Knob {
    pub param: Param,
    pub slider: Entity<SliderState>,
    pub live: f64,
    _change: Subscription,
}

/// One row in the Problems list.
#[derive(Clone)]
pub struct Problem {
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
    pub severity: Severity,
    pub message: SharedString,
    pub source: &'static str,
    /// The part on the bench this is about, instead of a place in a file.
    pub part: Option<u32>,
}

/// The form on the welcome screen.
pub struct Welcome {
    pub name: Entity<InputState>,
    pub template: Template,
    pub board: &'static Board,
    pub parent: PathBuf,
    pub recent: Vec<PathBuf>,
}

pub struct Workspace {
    pub focus: FocusHandle,
    pub welcome: Welcome,
    pub project: Option<Project>,
    pub tree: Entity<TreeState>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub facts: Rc<RefCell<Facts>>,
    pub knobs: Vec<Knob>,
    pub selected_pin: Option<u8>,
    pub bottom: BottomTab,
    pub session: Session,
    pub bench: Bench,
    pub debug: Debugger,
    pub scope: Scope,
    pub live: LivePins,
    pub plugged: Plugged,
    pub assistant: Assistant,
    /// The user's variables that are not in Solder's environment.
    pub rest: Rest,
    /// The centre shows the circuit instead of the active file.
    pub show_circuit: bool,
    /// It is the robot's world then, and not the circuit itself.
    pub show_world: bool,
    pub trials: crate::trial::Trials,
    pub history: crate::versions::History,
    pub rewind: crate::rewind::Rewind,
    pub reality: crate::reality::Reality,
    pub arena: Entity<Arena>,
    /// world.json as last read or written.
    pub world_on_disk: Option<String>,
    /// The parts beside a schematic, or the files instead.
    pub palette: Option<Entity<crate::view::Palette>>,
    pub show_files: bool,
    /// Compiler messages from the last build.
    pub compiler: Vec<Diagnostic>,
    pub language: Language,
    /// The call whose parameters are shown.
    pub typing: crate::parameters::Typing,
    analysis: Task<()>,
    closing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(path: Option<PathBuf>, mut start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value("my-robot"));
        let monitor_input = cx.new(|cx| InputState::new(window, cx).placeholder("Send a line, such as kp=1.5"));
        let arena = cx.new(Arena::new);
        let subscriptions = vec![
            cx.subscribe_in(&arena, window, |this, _, event, window, cx| this.on_arena(event, window, cx)),
            cx.subscribe_in(&monitor_input, window, |this, input, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let text = input.read(cx).value();
                    if this.send_line(&text, cx) {
                        input.update(cx, |i, cx| i.set_value("", window, cx));
                    }
                }
            }),
            // What had the keyboard is gone, such as a menu. Shortcuts need somebody to have it.
            cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.sync_from_disk(window, cx);
                    this.refresh_history(window, cx);
                }
                this.window_came_or_went(window, cx);
            }),
        ];
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.confirm_close(window, cx)).unwrap_or(true)
        });
        let board = &BOARDS[0];
        let mut this = Self {
            focus: cx.focus_handle(),
            welcome: Welcome {
                name,
                template: Template::MotorPid,
                board,
                parent: if crate::DEMO { "/Solder".into() } else { std::env::home_dir().unwrap_or_default().join("Solder") },
                recent: recent::load(),
            },
            project: None,
            tree: cx.new(|cx| TreeState::new(cx)),
            tabs: Vec::new(),
            active: 0,
            facts: Rc::new(RefCell::new(Facts { board, report: Default::default() })),
            knobs: Vec::new(),
            selected_pin: None,
            bottom: BottomTab::Problems,
            session: Session::new(monitor_input),
            bench: Bench::new(board, cx),
            debug: Debugger::new(window, cx),
            scope: Scope::new(Instrument::new(window, cx)),
            live: LivePins::default(),
            plugged: Plugged::new(recent::instruments()),
            assistant: Assistant::new(&mut start, window, cx),
            rest: start.rest,
            show_circuit: false,
            show_world: false,
            trials: Default::default(),
            history: Default::default(),
            typing: Default::default(),
            rewind: Default::default(),
            reality: Default::default(),
            arena,
            world_on_disk: None,
            palette: None,
            show_files: false,
            compiler: Vec::new(),
            language: Language::new(),
            analysis: Task::ready(()),
            closing: false,
            _subscriptions: subscriptions,
        };
        this.watch_ports(window, cx);
        this.watch_live_pins(cx);
        this.listen_to_assistants(window, cx);
        if let Some(path) = path {
            // Notifications need the window's root view, which wraps this one later.
            cx.defer_in(window, move |this, window, cx| {
                if crate::schematic::is_file(&path) {
                    this.open_file(&path, None, window, cx);
                } else {
                    this.open_project(&path, window, cx);
                }
            });
        }
        #[cfg(target_family = "wasm")]
        this.start_demo(window, cx);
        window.focus(&this.focus, cx);
        this
    }

    pub fn board(&self) -> &'static Board {
        self.project.as_ref().map_or(self.welcome.board, |p| p.board)
    }

    pub fn notify_error(&self, message: impl ToString, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(Notification::error(message.to_string()), cx);
    }

    // ---- Projects ----

    pub fn open_project(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match Project::open(path) {
            Ok(p) => self.guard_writing(window, cx, |this, window, cx| this.show_project(p, window, cx)),
            Err(e) => self.notify_error(e, window, cx),
        }
    }

    fn show_project(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        self.end_sessions();
        recent::add(project.only.as_ref().unwrap_or(&project.root));
        window.set_window_title(&format!("{} - Solder", project.name()));
        self.tabs.clear();
        self.knobs.clear();
        self.compiler.clear();
        self.selected_pin = None;
        self.forget_probes();
        self.scope.second.joined.clear();
        self.new_probe_settings(cx);
        self.bottom = BottomTab::Problems;
        self.history = Default::default();
        let main = project.main_file();
        self.debug.restore(&project.root);
        self.project = Some(project);
        self.show_circuit = false;
        self.load_circuit(window, cx);
        self.load_world(window, cx);
        self.load_trials();
        self.load_measured();
        self.refresh_tree(cx);
        self.start_language(window, cx);
        if let Some(main) = main {
            self.open_file(&main, None, window, cx);
        }
        self.analyze_now(window, cx);
        cx.notify();
    }

    pub fn create_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = &self.welcome;
        let name = w.name.read(cx).value();
        // Visitors make several to look at, and cannot delete one.
        #[cfg(target_family = "wasm")]
        let name = crate::web::free_name(&w.parent, name.trim());
        let template = w.template;
        match project::create(&w.parent, name.trim(), w.template, w.board) {
            Ok(p) => {
                self.show_project(p, window, cx);
                match template {
                    Template::Robot => {
                        self.open_world(window, cx);
                        self.start_builder(window, cx);
                    }
                    // The breadboard is empty, and the list of files is not in view.
                    Template::Circuit => {
                        let drawing = self.project.as_ref().map(|p| p.root.join("filter.schem"));
                        drawing.into_iter().for_each(|d| self.open_file(&d, None, window, cx));
                    }
                    _ => {}
                }
            }
            Err(e) => self.notify_error(format!("{e:#}"), window, cx),
        }
    }

    pub fn pick_folder(
        &mut self,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            // A Verilog or SPICE file opens by itself, where the system's window can offer both.
            files: files && cx.can_select_mixed_files_and_dirs(),
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        then(this, p, window, cx);
                    }
                }
                Ok(Err(e)) => this.notify_error(format!("Could not open the folder picker: {e}"), window, cx),
                _ => {}
            });
        })
        .detach();
    }

    pub fn open_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.guard_unsaved(window, cx, |this, window, cx| {
            this.pick_folder(true, window, cx, |this, path, window, cx| this.open_project(&path, window, cx));
        });
    }

    pub fn close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guard_writing(window, cx, Self::close_saved);
    }

    fn close_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guard_unsaved(window, cx, |this, window, cx| {
            this.end_sessions();
            this.project = None;
            this.language.stop();
            this.tabs.clear();
            this.knobs.clear();
            this.compiler.clear();
            this.welcome.recent = recent::load();
            window.set_window_title("Solder");
            cx.notify();
        });
    }

    pub fn set_board(&mut self, board: &'static Board, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        // The switch rewrites platformio.ini, so an unsaved copy must win or lose explicitly.
        let ini = p.root.join("platformio.ini");
        if self.tabs.iter().any(|t| t.dirty && t.path == ini) {
            return self.notify_error("Save platformio.ini before switching boards.", window, cx);
        }
        let old = p.board;
        if let Err(e) = p.set_board(board) {
            return self.notify_error(e, window, cx);
        }
        self.selected_pin = None;
        self.disconnect_simulation(cx);
        self.forget_probes();
        self.live.clear();
        self.scope.second.joined.clear();
        self.new_probe_settings(cx);
        // Another program may have changed the circuit, and that must not get lost.
        if self.circuit_changed_on_disk() {
            self.adopt_circuit(window, cx);
        }
        self.bench.circuit.change_board(old, board);
        self.bench.fit.set(true);
        self.save_circuit(window, cx);
        self.sync_from_disk(window, cx);
        self.rewire_robot(window, cx);
        self.start_language(window, cx);
        self.analyze_now(window, cx);
    }

    pub fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        fn items(nodes: Vec<Node>, depth: usize) -> Vec<TreeItem> {
            nodes
                .into_iter()
                .map(|n| {
                    TreeItem::new(n.path.to_string_lossy().into_owned(), n.name.clone())
                        .folder(n.is_dir)
                        .expanded(depth == 0 && matches!(n.name.as_str(), "src" | "include" | "main"))
                        .children(items(n.children, depth + 1))
                })
                .collect()
        }
        let Some(p) = &self.project else { return };
        let items = items(p.tree(), 0);
        self.tree.update(cx, |t, cx| t.set_items(items, cx));
    }

    /// Picks up edits made by other programs. Files with unsaved changes stay as they are.
    pub fn sync_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_trials();
        self.load_measured();
        if self.project.is_some() && self.circuit_changed_on_disk() {
            self.adopt_circuit(window, cx);
        }
        if self.project.is_some() && self.world_changed_on_disk() {
            self.adopt_world(window, cx);
        }
        self.sync_parts(window, cx);
        for tab in self.tabs.iter_mut().filter(|t| !t.dirty) {
            if let Ok(text) = disk::read_to_string(&tab.path)
                && text != tab.saved
            {
                if let Some(s) = &tab.schematic {
                    // Another program may be in the middle of writing it. The next look finds it whole.
                    if let Ok(new) = Schematic::from_text(&text) {
                        tab.saved = text;
                        s.update(cx, |s, cx| s.replace(new, window, cx));
                    }
                    continue;
                }
                if let Some(m) = &tab.machine {
                    if let Ok(new) = Machine::from_text(&text) {
                        tab.saved = text;
                        m.update(cx, |m, cx| m.replace(new, window, cx));
                    }
                    continue;
                }
                // The editor reports this as an edit, which brings the rest up to date.
                tab.saved = text.clone();
                put_text(&tab.editor, &text, window, cx);
            }
        }
    }

    /// After an assistant changed a file.
    pub fn take_in_changes(&mut self, new_files: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_disk(window, cx);
        if new_files {
            self.refresh_tree(cx);
        }
        self.schedule_analysis(window, cx);
    }

    // ---- Files ----

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn open_file(&mut self, path: &Path, at: Option<(u32, u32)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.load_file(path, window, cx) else { return };
        self.active = ix;
        self.show_circuit = false;
        self.focus_schematic(window, cx);
        if self.tabs[ix].is_drawn() {
            return cx.notify();
        }
        let editor = self.tabs[ix].editor.clone();
        editor.update(cx, |e, cx| match at {
            Some((line, column)) => e.set_cursor_position(Position::new(line, column), window, cx),
            None => e.focus(window, cx),
        });
        self.show_diagnostics(cx);
        cx.notify();
    }

    /// The tab of a file, which is made without being shown if there is none yet.
    pub fn load_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        match self.tabs.iter().position(|t| t.path == path) {
            Some(ix) => Some(ix),
            None => {
                let text = match disk::read_to_string(path) {
                    Ok(t) => t,
                    Err(e) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.notify_error(format!("Cannot open {name}: {e}"), window, cx);
                        return None;
                    }
                };
                let tab = if crate::schematic::is_file(path) {
                    match Schematic::from_text(&text) {
                        Ok(s) => self.new_schematic_tab(path.to_path_buf(), text, s, window, cx),
                        Err(e) => {
                            // It can still be mended as text.
                            self.notify_error(format!("{e:#}. It opens as text"), window, cx);
                            self.new_tab(path.to_path_buf(), text, window, cx)
                        }
                    }
                } else if machine::is_file(path) {
                    match Machine::from_text(&text) {
                        Ok(m) => self.new_machine_tab(path.to_path_buf(), text, m, window, cx),
                        Err(e) => {
                            self.notify_error(format!("{e}. It opens as text"), window, cx);
                            self.new_tab(path.to_path_buf(), text, window, cx)
                        }
                    }
                } else {
                    self.new_tab(path.to_path_buf(), text, window, cx)
                };
                self.tabs.push(tab);
                self.sync_language(self.tabs.len() - 1, cx);
                Some(self.tabs.len() - 1)
            }
        }
    }

    fn new_tab(&self, path: PathBuf, text: String, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let language = syntax::Language::of(&path, &text);
        let helped = language.is_hardware() || matches!(language, syntax::Language::Cpp | syntax::Language::Rust);
        let read_only = self.project.as_ref().is_some_and(|p| is_foreign(&path, &p.root));
        let weak = cx.weak_entity();
        // It would be written again the next time the machine is saved.
        let read_only = read_only || machine::files::source_of(&path, &text).is_some();
        let editor = cx.new(|cx| {
            let mut e = EditorState::new(window, cx)
                .language(language.name())
                .line_number(true)
                .tab_size(TabSize { tab_size: language.indent(), hard_tabs: false })
                .soft_wrap(false)
                .default_value(text.clone());
            if language.is_hardware() {
                e.set_highlighter_factory(crate::colours::factory(), cx);
            }
            if helped {
                Self::connect_language(weak, self.smart(&path), &mut e);
            }
            e
        });
        let change = cx.subscribe_in(&editor, window, |this, editor, event, window, cx| {
            if let InputEvent::Change = event
                && let Some(ix) = this.tabs.iter().position(|t| t.editor == *editor)
            {
                this.sync_language(ix, cx);
                this.follow_call(editor, true, cx);
                let tab = &mut this.tabs[ix];
                tab.dirty = editor.read(cx).value().as_ref() != tab.saved;
                // Line numbers from the last build no longer match this file.
                let path = tab.path.clone();
                this.compiler.retain(|d| d.path != path);
                this.schedule_analysis(window, cx);
                cx.notify();
            }
        });
        let moved = cx.observe(&editor, |this, editor, cx| this.follow_call(&editor, false, cx));
        self.watch_breakpoints(&path, &editor, cx);
        Tab { path, language, editor, schematic: None, machine: None, saved: text, dirty: false, read_only, conflict: false, _change: change, _moved: Some(moved) }
    }

    fn new_schematic_tab(&self, path: PathBuf, text: String, schematic: Schematic, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let schem = cx.new(|cx| Schem::new(schematic, folder, window, cx));
        let editor = schem.read(cx).code.editor.clone();
        let change = cx.subscribe_in(&schem, window, |this, schem, event, window, cx| {
            if let Happened::Export { name, text } = event {
                if let Some(text) = text.take() {
                    this.export(name, text, window, cx);
                }
                return;
            }
            if let Happened::Made = event {
                return this.refresh_tree(cx);
            }
            if let Happened::Source(file) = event {
                let folder = this.tabs.iter().find(|t| t.schematic.as_ref() == Some(schem)).and_then(|t| t.path.parent()).map(Path::to_path_buf);
                if let Some(folder) = folder {
                    this.open_file(&folder.join(file), None, window, cx);
                }
                return;
            }
            if let Happened::Beside = event {
                this.told_beside(schem, window, cx);
                return;
            }
            if let Happened::Breadboard = event {
                let drawn = schem.read(cx).stage.ed.schematic().clone();
                this.build_schematic(&drawn, window, cx);
                return;
            }
            #[cfg(not(target_family = "wasm"))]
            if let Happened::Kicad = event {
                let Some(path) = this.tabs.iter().find(|t| t.schematic.as_ref() == Some(schem)).map(|t| t.path.clone()) else { return };
                let name = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
                match schematic::kicad::export(schem.read(cx).stage.ed.schematic(), &name, path.parent().unwrap_or(Path::new(""))) {
                    Ok(made) => {
                        this.refresh_tree(cx);
                        window.push_notification(Notification::success(format!("Open {} in KiCad 8 or later.", made.display())), cx);
                    }
                    Err(e) => this.notify_error(format!("Cannot export: {e:#}"), window, cx),
                }
                return;
            }
            if let Some(tab) = this.tabs.iter_mut().find(|t| t.schematic.as_ref() == Some(schem)) {
                let s = schem.read(cx);
                // A handmade file may be written in another way, which is no change.
                tab.dirty = s.text() != tab.saved && Schematic::from_text(&tab.saved).ok().as_ref() != Some(&**s.stage.ed.schematic());
                cx.notify();
            }
        });
        let read_only = self.project.as_ref().is_some_and(|p| is_foreign(&path, &p.root));
        Tab { language: syntax::Language::by_name(&path), path, editor, schematic: Some(schem), machine: None, saved: text, dirty: false, read_only, conflict: false, _change: change, _moved: None }
    }

    fn new_machine_tab(&self, path: PathBuf, text: String, m: Machine, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let clock = machine::files::clock(self.project.as_ref());
        let name = m.name.clone();
        let mach = cx.new(|cx| Mach::new(m, file, clock, window, cx));
        if let Some(state) = self.session.machines.get(&name).copied() {
            mach.update(cx, |m, cx| m.runs(Some(state), cx));
        }
        let editor = mach.read(cx).code.clone();
        let change = cx.subscribe(&mach, |this, mach, _: &Changed, cx| {
            if let Some(tab) = this.tabs.iter_mut().find(|t| t.machine.as_ref() == Some(&mach)) {
                let m = mach.read(cx);
                tab.dirty = m.text() != tab.saved && Machine::from_text(&tab.saved).ok().as_ref() != Some(m.ed.machine());
                cx.notify();
            }
        });
        let read_only = self.project.as_ref().is_some_and(|p| is_foreign(&path, &p.root));
        Tab { language: syntax::Language::by_name(&path), path, editor, schematic: None, machine: Some(mach), saved: text, dirty: false, read_only, conflict: false, _change: change, _moved: None }
    }

    /// The state machine in front, if there is one.
    pub fn active_machine(&self) -> Option<&Entity<Mach>> {
        self.active_tab().filter(|_| !self.show_circuit)?.machine.as_ref()
    }

    /// Writes a new state machine beside the program and opens it.
    pub fn new_machine(&mut self, example: Option<&'static machine::examples::Example>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        let made = example.map_or_else(machine::examples::start, |e| e.build());
        match machine::files::create(&machine::files::folder(project), made, machine::files::clock(Some(project))) {
            Ok(path) => {
                self.sync_parts(window, cx);
                self.refresh_tree(cx);
                self.open_file(&path, None, window, cx);
            }
            Err(e) => self.notify_error(e, window, cx),
        }
    }

    /// Writes the code of a machine that was just saved.
    fn write_machine(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let read = disk::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| Machine::from_text(&t));
        let clock = machine::files::clock(self.project.as_ref());
        match read.and_then(|m| machine::files::update(path, &m, clock)) {
            Ok(files) => {
                // Those that are open and gone would come back when they are saved.
                let gone = |t: &Tab| !t.dirty && !disk::is_file(&t.path) && (t.path.parent() == path.parent() || t.path.extension().is_some_and(|e| e == "sv"));
                while let Some(ix) = self.tabs.iter().position(gone) {
                    self.close_tab(ix, window, cx);
                }
                // A module is a chip for the breadboard.
                self.sync_parts(window, cx);
                self.refresh_tree(cx);
                self.sync_from_disk(window, cx);
                files.iter().for_each(|f| self.language.with(|c| c.saved(f)));
                self.schedule_analysis(window, cx);
            }
            Err(e) => self.notify_error(e, window, cx),
        }
    }

    /// Says which pins a schematic shares with the program, or what is missing for that.
    fn told_beside(&mut self, schem: &Entity<Schem>, window: &mut Window, cx: &mut Context<Self>) {
        let drawn = schem.read(cx).stage.ed.schematic().clone();
        if !drawn.beside {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.schematic.as_ref() == Some(schem)) else { return };
        let board = self.board();
        let note = match solder_core::beside::plan(&drawn, "", tab.path.parent().unwrap_or(Path::new("")), board) {
            Ok(plan) => {
                let pins: Vec<String> = plan.pins.iter().map(|(g, _)| board.pin(*g)).collect();
                Notification::success(format!("From the next simulation on, the program has {} of this circuit.", pins.join(", ")))
            }
            Err(e) => Notification::warning(format!("This cannot run with the program yet: {e}.")),
        };
        window.push_notification(note, cx);
    }

    /// The schematic in front, if there is one.
    pub fn active_schematic(&self) -> Option<&Entity<Schem>> {
        self.active_tab().filter(|_| !self.show_circuit)?.schematic.as_ref()
    }

    /// Gives a schematic in front its parts and the keys.
    fn focus_schematic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.active_machine() {
            let focus = m.read(cx).focus.clone();
            return window.focus(&focus, cx);
        }
        let Some(s) = self.active_schematic().cloned() else { return };
        if self.palette.as_ref().is_none_or(|p| p.read(cx).of() != &s) {
            self.palette = Some(cx.new(|cx| crate::view::Palette::new(s.clone(), cx)));
        }
        let focus = s.read(cx).focus.clone();
        window.focus(&focus, cx);
    }

    /// Writes a new schematic beside the other files and opens it. Without a project it goes
    /// where new projects would go.
    pub fn new_schematic(&mut self, example: Option<&'static schematic::examples::Example>, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.project.as_ref().map_or(self.welcome.parent.clone(), |p| p.root.clone());
        let made = example.map_or_else(Schematic::default, |e| (e.build)());
        match create_schematic(&folder, example.map_or("circuit", |e| e.slug), &made) {
            Ok(path) => {
                self.refresh_tree(cx);
                self.open_file(&path, None, window, cx);
            }
            Err(e) => self.notify_error(format!("{e:#}"), window, cx),
        }
    }

    /// Draws what is on the breadboard as a new schematic of the project.
    pub fn draw_breadboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let made = schematic::from_circuit(&self.bench.circuit, self.board());
        if made.sheets[0].is_empty() {
            self.notify_error("There is nothing on the breadboard yet.", window, cx);
            return;
        }
        match create_schematic(&folder, "circuit", &made) {
            Ok(path) => {
                self.refresh_tree(cx);
                self.open_file(&path, None, window, cx);
            }
            Err(e) => self.notify_error(format!("{e:#}"), window, cx),
        }
    }

    /// Puts a schematic on the breadboard, in place of what is there. Undo brings that back.
    fn build_schematic(&mut self, drawn: &Schematic, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() || self.bench.unreadable.is_some() {
            self.notify_error("Open a project first. Its breadboard takes the circuit.", window, cx);
            return;
        }
        let built = match schematic::to_circuit(drawn, self.board()) {
            Ok(b) => b,
            Err(e) => return self.notify_error(format!("Cannot build it: {e:#}"), window, cx),
        };
        let had = self.bench.circuit.parts.iter().any(|p| p.kind != solder_core::circuit::Kind::Board && p.kind.columns().is_none());
        self.replace_circuit(built.circuit, window, cx);
        self.open_circuit(window, cx);
        if had {
            window.push_notification(Notification::info("Undo brings back the circuit that was there."), cx);
        }
        if !built.notes.is_empty() {
            const SHOWN: usize = 6;
            let mut text = built.notes.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(".\n");
            if built.notes.len() > SHOWN {
                text += &format!(".\nAnd {} more", built.notes.len() - SHOWN);
            }
            window.push_notification(Notification::warning(text + "."), cx);
        }
    }

    /// Draws the circuit of a SPICE or KiCad file as a schematic beside it.
    pub fn draw_spice(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        // What is on the screen counts, also when it is not saved.
        let open = self.tabs.iter().find(|t| t.path == path && t.dirty).map(|t| t.editor.read(cx).value().to_string());
        let made = open.map_or_else(|| disk::read_to_string(path), Ok).map_err(|e| anyhow::anyhow!("Cannot read {}: {e}", path.display()));
        match made.and_then(|text| drawn_from_spice(path, &text)) {
            Ok((new, problems)) => {
                self.refresh_tree(cx);
                self.open_file(&new, None, window, cx);
                if let Some(first) = problems.first() {
                    let more = problems.len() - 1;
                    let more = if more > 0 { format!(" (and {more} more)") } else { String::new() };
                    window.push_notification(Notification::warning(format!("{}{more}", first.message)), cx);
                }
            }
            Err(e) => self.notify_error(format!("{e:#}"), window, cx),
        }
    }

    /// Opens a schematic from anywhere.
    pub fn pick_schematic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(p) if crate::schematic::is_file(&p) => this.open_file(&p, None, window, cx),
                    Some(p) if from_kicad::is_file(&p) || syntax::Language::by_name(&p) == syntax::Language::Spice => this.draw_spice(&p, window, cx),
                    Some(_) => this.notify_error("That is not a circuit. Choose a file that ends in .schem, .cir or .kicad_sch.", window, cx),
                    None => {}
                },
                Ok(Err(e)) => this.notify_error(format!("Could not open the file picker: {e}"), window, cx),
                _ => {}
            });
        })
        .detach();
    }

    pub fn save_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tab = &mut self.tabs[ix];
        let name = tab.name();
        if !tab.conflict && tab.changed_on_disk() {
            tab.conflict = true;
            self.notify_error(format!("{name} changed on disk. Save again to overwrite it."), window, cx);
            return false;
        }
        let text = tab.text(cx);
        let written = match &tab.schematic {
            Some(s) => s.read(cx).stage.ed.schematic().save(&tab.path),
            None => disk::write(&tab.path, &text).map_err(Into::into),
        };
        if let Err(e) = written {
            self.notify_error(format!("Cannot save {name}: {e:#}"), window, cx);
            return false;
        }
        tab.saved = text;
        tab.dirty = false;
        tab.conflict = false;
        let path = tab.path.clone();
        self.check_plugged();
        self.language.with(|c| c.saved(&path));
        self.debug.marks.borrow_mut().saved(&path);
        self.keep_breakpoints();
        self.drop_helper_file(cx);
        if machine::is_file(&path) {
            self.write_machine(&path, window, cx);
        }
        if name == solder_core::circuit::Circuit::FILE && self.circuit_changed_on_disk() {
            self.load_circuit(window, cx);
        }
        if name == solder_core::trial::Suite::FILE {
            self.load_trials();
        self.load_measured();
        }
        if name == solder_core::world::Scene::FILE && self.world_changed_on_disk() {
            self.adopt_world(window, cx);
        }
        self.sync_parts(window, cx);
        cx.notify();
        true
    }

    pub fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_circuit && self.active < self.tabs.len() {
            self.save_tab(self.active, window, cx);
            self.refresh_history(window, cx);
        }
    }

    /// Saves every changed file. Returns `false` if any could not be saved.
    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        (0..self.tabs.len()).all(|ix| !self.tabs[ix].dirty || self.save_tab(ix, window, cx))
    }

    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        if !tab.dirty {
            return self.remove_tab(ix, window, cx);
        }
        let path = tab.path.clone();
        let message = format!("Save changes to {}?", tab.name());
        self.ask_to_save(&message, window, cx, move |this, save, window, cx| {
            let Some(ix) = this.tabs.iter().position(|t| t.path == path) else { return };
            if !save {
                // The breakpoints moved with edits that are gone now.
                let tab = &this.tabs[ix];
                let text = tab.text(cx);
                this.debug.marks.borrow_mut().discard(&path, &text, &tab.saved);
            }
            if !save || this.save_tab(ix, window, cx) {
                this.remove_tab(ix, window, cx);
            }
        });
    }

    /// Closes unchanged files that are no longer on disk.
    pub fn close_missing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(ix) = self.tabs.iter().position(|t| !t.dirty && !t.path.exists()) {
            self.remove_tab(ix, window, cx);
        }
    }

    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.remove(ix);
        self.language.with(|c| c.close(&tab.path));
        if self.active > ix || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        match self.active_tab().map(|t| t.editor.clone()) {
            _ if self.active_tab().is_some_and(Tab::is_drawn) => self.focus_schematic(window, cx),
            Some(e) => e.update(cx, |e, cx| e.focus(window, cx)),
            None => window.focus(&self.focus, cx),
        }
        self.schedule_analysis(window, cx);
        cx.notify();
    }

    fn ask_to_save(
        &mut self,
        message: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let answer = window.prompt(PromptLevel::Warning, message, None, &["Save", "Don't save", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(choice @ (0 | 1)) = answer.await {
                let _ = this.update_in(cx, |this, window, cx| then(this, choice == 0, window, cx));
            }
        })
        .detach();
    }

    /// Runs `then` at once, or after the user decides about unsaved files.
    pub fn guard_unsaved(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let names: Vec<String> = self.tabs.iter().filter(|t| t.dirty).map(Tab::name).collect();
        if names.is_empty() {
            return then(self, window, cx);
        }
        let message = format!("Save changes to {}?", names.join(", "));
        self.ask_to_save(&message, window, cx, move |this, save, window, cx| {
            if !save || this.save_all(window, cx) {
                then(this, window, cx);
            }
        });
    }

    /// Whether the window may close now. Otherwise it closes once the user has answered.
    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.board_before_leaving(window, cx) {
            return false;
        }
        if self.closing || self.writing().is_none() && !self.tabs.iter().any(|t| t.dirty) {
            self.end_sessions();
            self.assistant.wait();
            return true;
        }
        self.guard_writing(window, cx, |this, window, cx| {
            this.guard_unsaved(window, cx, |this, window, _| {
                this.closing = true;
                this.end_sessions();
                this.assistant.wait();
                window.remove_window();
            });
        });
        false
    }

    pub fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_close(window, cx) {
            window.remove_window();
        }
    }

    pub fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("src/motor.h"));
        let weak = cx.weak_entity();
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |i, cx| i.focus(window, cx));
            }
            let (weak, root, value) = (weak.clone(), root.clone(), input.clone());
            use gpui::ParentElement as _;
            dialog
                .title("New file")
                .child(input::Input::new(&input))
                .on_ok(move |_, window, cx| {
                    let name = value.read(cx).value().trim().to_string();
                    let result = create_file(&root, &name);
                    weak.update(cx, |this, cx| match result {
                        Ok(path) => {
                            this.refresh_tree(cx);
                            this.open_file(&path, None, window, cx);
                            true
                        }
                        Err(e) => {
                            this.notify_error(e, window, cx);
                            false
                        }
                    })
                    .unwrap_or(true)
                })
        });
    }

    // ---- Analysis ----

    pub fn schedule_analysis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.analysis = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let _ = this.update_in(cx, |this, window, cx| this.analyze_now(window, cx));
        });
    }

    /// Scans the project for pins and tunable values, preferring unsaved text.
    fn analyze_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let open: Vec<(PathBuf, String)> = self
            .tabs
            .iter()
            .filter(|t| project::is_source(&t.path))
            .map(|t| (t.path.clone(), t.editor.read(cx).value().to_string()))
            .collect();
        let circuits: Vec<(PathBuf, String)> = self.tabs.iter().filter(|t| t.language.is_hardware())
            .map(|t| (t.path.clone(), t.editor.read(cx).value().to_string())).collect();
        let index = self.language.index.clone();
        let work = cx.background_executor().spawn(async move {
            let mistakes = {
                let mut index = index.lock().unwrap_or_else(|e| e.into_inner());
                index.refresh(&project, circuits);
                index.problems()
            };
            let mut files = project.sources();
            for (path, text) in open {
                if let Some(f) = files.iter_mut().find(|f| f.0 == path) {
                    f.1 = text;
                }
            }
            let report = pins::analyze(&files, project.board);
            let params: Vec<Param> = files.iter().flat_map(|(p, t)| tune::find(p, t)).collect();
            (project.root, project.board, report, params, mistakes)
        });
        self.analysis = cx.spawn_in(window, async move |this, cx| {
            let (root, board, report, params, mistakes) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The project may have changed while this ran.
                if this.project.as_ref().is_none_or(|p| p.root != root || p.board.id != board.id) {
                    return;
                }
                *this.facts.borrow_mut() = Facts { board, report };
                this.language.own = mistakes;
                this.check_circuit();
                this.check_plugged();
                this.set_params(params, window, cx);
                this.show_diagnostics(cx);
                cx.notify();
            });
        });
    }

    fn set_params(&mut self, params: Vec<Param>, window: &mut Window, cx: &mut Context<Self>) {
        let mut old = std::mem::take(&mut self.knobs);
        for param in params {
            let same = |k: &Knob| {
                let p = &k.param;
                (&p.name, &p.path, p.min, p.max, p.step) == (&param.name, &param.path, param.min, param.max, param.step)
            };
            if let Some(ix) = old.iter().position(same) {
                let mut knob = old.remove(ix);
                // The code changed, so it wins over the slider.
                if knob.param.value != param.value && knob.live != param.value {
                    knob.live = param.value;
                    knob.slider.update(cx, |s, cx| s.set_value(param.value as f32, window, cx));
                }
                knob.param = param;
                self.knobs.push(knob);
                continue;
            }
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(param.min as f32)
                    .max(param.max as f32)
                    .step(param.step as f32)
                    .default_value(param.value as f32)
            });
            let change = cx.subscribe(&slider, |this, slider, event: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = event;
                let SliderValue::Single(v) = v else { return };
                if let Some(k) = this.knobs.iter_mut().find(|k| k.slider == slider) {
                    // Through text, so 0.1f32 does not turn into 0.10000000149.
                    let live = k.param.format(*v as f64).parse().unwrap_or(*v as f64);
                    if live != k.live {
                        k.live = live;
                        let command = k.param.command(live);
                        this.send_tuning(&command);
                    }
                    cx.notify();
                }
            });
            self.knobs.push(Knob { live: param.value, param, slider, _change: change });
        }
    }

    /// Writes a slider's value into the source, as an ordinary undoable edit.
    pub fn write_knob(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(k) = self.knobs.get(ix) else { return };
        let (path, name, value, line) = (k.param.path.clone(), k.param.name.clone(), k.live, k.param.line);
        self.open_file(&path, Some((line, 0)), window, cx);
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else { return };
        tab.editor.update(cx, |e, cx| {
            let text = e.value();
            match tune::write_back(&text, &name, line, value) {
                Some((range, new)) => {
                    e.set_selected_range(range, cx);
                    e.replace(new, window, cx);
                }
                None => window.push_notification(Notification::error(format!("{name} is no longer in the code.")), cx),
            }
        });
    }

    pub fn problems(&self) -> Vec<Problem> {
        let facts = self.facts.borrow();
        let compiler = self.compiler.iter().map(|d| Problem {
            path: d.path.clone(),
            line: d.line,
            column: d.column,
            severity: d.severity,
            message: d.message.clone().into(),
            source: if crate::DEMO { "Code" } else { "Build" },
            part: None,
        });
        let live = self.live_problems().map(|d| Problem {
            path: d.path.clone(),
            line: d.line,
            column: d.column,
            severity: d.severity,
            message: d.message.clone().into(),
            source: "Code",
            part: None,
        });
        let pins = facts.report.issues.iter().map(|i| Problem {
            path: i.span.path.clone(),
            line: i.span.line,
            column: i.span.start,
            severity: i.severity,
            message: i.message.clone().into(),
            source: "Pins",
            part: None,
        });
        let mut all: Vec<Problem> = compiler.chain(live).chain(pins).chain(self.circuit_problems()).collect();
        all.sort_by_key(|p| p.severity);
        all
    }

    /// Underlines problems in the visible editor.
    pub fn show_diagnostics(&self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().filter(|t| !t.is_drawn()) else { return };
        let severity = |s| match s {
            Severity::Error => DiagnosticSeverity::Error,
            Severity::Warning => DiagnosticSeverity::Warning,
        };
        let facts = self.facts.borrow();
        let mut found = Vec::new();
        for i in facts.report.issues.iter().filter(|i| i.span.path == tab.path) {
            let range = Position::new(i.span.line, i.span.start)..Position::new(i.span.line, i.span.end);
            found.push(highlighter::Diagnostic::new(range, i.message.clone()).with_severity(severity(i.severity)));
        }
        tab.editor.update(cx, |e, cx| {
            let text = e.text().clone();
            let source = text.to_string();
            for d in self.compiler.iter().chain(self.live_problems()).filter(|d| d.path == tab.path) {
                let line = source.lines().nth(d.line as usize).unwrap_or("");
                let word = line.chars().skip(d.column as usize).take_while(|c| c.is_alphanumeric() || *c == '_').count();
                let end = d.column + word.max(1) as u32;
                let range = Position::new(d.line, d.column)..Position::new(d.line, end);
                found.push(highlighter::Diagnostic::new(range, d.message.clone()).with_severity(severity(d.severity)));
            }
            if let Some(set) = e.diagnostics_mut() {
                set.reset(&text);
                set.extend(found);
            }
            cx.notify();
        });
    }
}

/// What to replace in `old` to get `new`: one stretch, in bytes.
pub fn difference<'a>(old: &str, new: &'a str) -> (std::ops::Range<usize>, &'a str) {
    let mut start = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = old[start..].bytes().rev().zip(new[start..].bytes().rev()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
        end -= 1;
    }
    (start..old.len() - end, &new[start..new.len() - end])
}

/// Brings an editor up to date as one edit that can be undone. Cursor and view stay.
pub fn put_text(editor: &Entity<EditorState>, text: &str, window: &mut Window, cx: &mut App) {
    editor.update(cx, |e, cx| {
        let old = e.value();
        let (range, new) = difference(&old, text);
        let moved = |at: usize| match at {
            _ if at <= range.start => at,
            _ if at >= range.end => at - range.end + range.start + new.len(),
            _ => at.min(range.start + new.len()),
        };
        let selections = e.selections().into_iter().map(|(r, back)| (moved(r.start)..moved(r.end), back)).collect();
        let view = e.scroll_offset();
        e.set_selected_range(range.clone(), cx);
        e.replace(new.to_string(), window, cx);
        e.set_selections(selections, cx);
        e.set_scroll_offset(view, cx);
    });
}

/// Writes a schematic under a name that is free: `circuit.schem`, `circuit-2.schem`.
fn create_schematic(folder: &Path, name: &str, s: &Schematic) -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    disk::create_dir_all(folder).with_context(|| format!("Cannot create {}", folder.display()))?;
    let file = |n: u32| folder.join(if n == 1 { format!("{name}.{}", schematic::EXTENSION) } else { format!("{name}-{n}.{}", schematic::EXTENSION) });
    let path = (1..).map(file).find(|p| disk::read_to_string(p).is_err()).expect("one is free");
    s.save(&path)?;
    Ok(path)
}

/// Writes the schematic of a SPICE or KiCad file beside it. Also says what could not be drawn.
fn drawn_from_spice(path: &Path, text: &str) -> anyhow::Result<(PathBuf, Vec<solder_core::spice::Problem>)> {
    let made = if from_kicad::is_file(path) { from_kicad::load(path)? } else { schematic::import::import(text) };
    let empty = made.schematic.sheets.iter().all(|s| s.parts.is_empty());
    anyhow::ensure!(!empty, "There are no parts in this file. Choose one with a circuit, not only models.");
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    Ok((create_schematic(path.parent().unwrap_or(Path::new("")), &name, &made.schematic)?, made.problems))
}

/// Creates an empty file inside `root`, along with missing folders.
fn create_file(root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    use std::path::Component;
    let relative = Path::new(name);
    let inside = !name.is_empty() && relative.components().all(|c| matches!(c, Component::Normal(_)));
    anyhow::ensure!(inside, "Enter a file name inside the project, such as src/motor.h.");
    let path = root.join(relative);
    disk::create_dir_all(path.parent().unwrap_or(root))?;
    disk::File::create_new(&path).map_err(|e| anyhow::anyhow!("Cannot create {name}: {e}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::{create_file, create_schematic, difference, drawn_from_spice};
    use solder_core::schematic::Schematic;

    #[test]
    fn only_what_differs_is_replaced_also_between_letters_of_several_bytes() {
        for (old, new) in [("a\nb\nc", "a\nx\nc"), ("aa", "aaa"), ("", "x"), ("x", ""), ("é", "è"), ("xéy", "xèy"), ("ü¼", "¼"), ("same", "same")] {
            let (range, with) = difference(old, new);
            assert_eq!(format!("{}{with}{}", &old[..range.start], &old[range.end..]), new);
        }
        assert_eq!(difference("int a;\nint b;\n", "int a;\nint cc;\n"), (11..12, "cc"));
    }

    #[test]
    fn new_schematics_get_a_free_name() {
        let dir = std::env::temp_dir().join(format!("solder-schem-{}", std::process::id()));
        let name = |p: std::path::PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name(create_schematic(&dir, "circuit", &Schematic::default()).unwrap()), "circuit.schem");
        assert_eq!(name(create_schematic(&dir, "circuit", &Schematic::default()).unwrap()), "circuit-2.schem");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_spice_file_becomes_a_schematic_beside_it() {
        let dir = std::env::temp_dir().join(format!("solder-draw-{}", std::process::id()));
        let file = dir.join("rc.cir");
        let (new, problems) = drawn_from_spice(&file, "* rc\nV1 in 0 1\nR1 in out 1k\nC1 out 0 1u\n.end\n").unwrap();
        assert_eq!((new.file_name().unwrap().to_str(), problems.len()), (Some("rc.schem"), 0));
        let s = Schematic::from_text(&std::fs::read_to_string(&new).unwrap()).unwrap();
        assert_eq!(s.sheets[0].parts.len(), 3);
        assert!(drawn_from_spice(&file, "* models\n.model D D(IS=1f)\n.end\n").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_files_stay_inside_and_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("solder-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(create_file(&dir, "src/a.h").unwrap().is_file());
        for bad in ["src/a.h", "../a.h", "/tmp/a.h", ""] {
            assert!(create_file(&dir, bad).is_err(), "{bad:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
