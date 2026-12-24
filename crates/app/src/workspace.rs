//! The main window's state: project, open files and analysis.

use crate::assist::{Assist, Facts};
use crate::bench::Bench;
use crate::recent;
use crate::session::Session;
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, PathPromptOptions, PromptLevel,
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
use solder_core::board::{BOARDS, Board};
use solder_core::diagnostics::Diagnostic;
use solder_core::pins::{self, Severity};
use solder_core::project::{self, Node, Project, Template};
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
}

pub struct Tab {
    pub path: PathBuf,
    pub editor: Entity<EditorState>,
    /// The text last read from or written to disk.
    saved: String,
    pub dirty: bool,
    /// The user was told the file changed on disk and may now overwrite it.
    conflict: bool,
    _change: Subscription,
}

impl Tab {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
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
    /// The centre shows the circuit instead of the active file.
    pub show_circuit: bool,
    /// Compiler messages from the last build.
    pub compiler: Vec<Diagnostic>,
    analysis: Task<()>,
    closing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value("my-robot"));
        let monitor_input = cx.new(|cx| InputState::new(window, cx).placeholder("Send a line, such as kp=1.5"));
        let subscriptions = vec![
            cx.subscribe_in(&monitor_input, window, |this, input, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let text = input.read(cx).value();
                    if this.send_line(&text, cx) {
                        input.update(cx, |i, cx| i.set_value("", window, cx));
                    }
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.sync_from_disk(window, cx);
                }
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
                parent: std::env::home_dir().unwrap_or_default().join("Solder"),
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
            show_circuit: false,
            compiler: Vec::new(),
            analysis: Task::ready(()),
            closing: false,
            _subscriptions: subscriptions,
        };
        this.watch_ports(cx);
        if let Some(path) = path {
            // Notifications need the window's root view, which wraps this one later.
            cx.defer_in(window, move |this, window, cx| this.open_project(&path, window, cx));
        }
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
            Ok(p) => self.show_project(p, window, cx),
            Err(e) => self.notify_error(e, window, cx),
        }
    }

    fn show_project(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        self.end_sessions();
        recent::add(&project.root);
        window.set_window_title(&format!("{} - Solder", project.name()));
        self.tabs.clear();
        self.knobs.clear();
        self.compiler.clear();
        self.selected_pin = None;
        self.bottom = BottomTab::Problems;
        let main = project.main_file();
        self.project = Some(project);
        self.show_circuit = false;
        self.load_circuit(window, cx);
        self.refresh_tree(cx);
        if let Some(main) = main {
            self.open_file(&main, None, window, cx);
        }
        self.analyze_now(window, cx);
        cx.notify();
    }

    pub fn create_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = &self.welcome;
        let name = w.name.read(cx).value();
        match project::create(&w.parent, name.trim(), w.template, w.board) {
            Ok(p) => self.show_project(p, window, cx),
            Err(e) => self.notify_error(format!("{e:#}"), window, cx),
        }
    }

    pub fn pick_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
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
            this.pick_folder(window, cx, |this, path, window, cx| this.open_project(&path, window, cx));
        });
    }

    pub fn close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guard_unsaved(window, cx, |this, window, cx| {
            this.end_sessions();
            this.project = None;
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
        if let Err(e) = p.set_board(board) {
            return self.notify_error(e, window, cx);
        }
        self.selected_pin = None;
        self.disconnect_simulation(cx);
        self.bench.circuit.prune(board);
        self.save_circuit(window, cx);
        self.sync_from_disk(window, cx);
        self.analyze_now(window, cx);
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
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
        if self.project.is_none() {
            return;
        }
        if self.circuit_changed_on_disk() {
            self.load_circuit(window, cx);
        }
        let mut changed = false;
        for tab in self.tabs.iter_mut().filter(|t| !t.dirty) {
            if let Ok(text) = std::fs::read_to_string(&tab.path)
                && text != tab.saved
            {
                tab.saved = text.clone();
                tab.editor.update(cx, |e, cx| e.set_value(text, window, cx));
                changed = true;
            }
        }
        if changed {
            self.schedule_analysis(window, cx);
        }
    }

    // ---- Files ----

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn open_file(&mut self, path: &Path, at: Option<(u32, u32)>, window: &mut Window, cx: &mut Context<Self>) {
        let ix = match self.tabs.iter().position(|t| t.path == path) {
            Some(ix) => ix,
            None => {
                let text = match std::fs::read_to_string(path) {
                    Ok(t) => t,
                    Err(e) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        return self.notify_error(format!("Cannot open {name}: {e}"), window, cx);
                    }
                };
                self.tabs.push(self.new_tab(path.to_path_buf(), text, window, cx));
                self.tabs.len() - 1
            }
        };
        self.active = ix;
        self.show_circuit = false;
        let editor = self.tabs[ix].editor.clone();
        editor.update(cx, |e, cx| match at {
            Some((line, column)) => e.set_cursor_position(Position::new(line, column), window, cx),
            None => e.focus(window, cx),
        });
        self.show_diagnostics(cx);
        cx.notify();
    }

    fn new_tab(&self, path: PathBuf, text: String, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let language = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
            "c" | "cc" | "cpp" | "h" | "hpp" | "ino" => "cpp",
            "rs" => "rust",
            "toml" | "ini" => "toml",
            "json" => "json",
            "md" => "markdown",
            "py" => "python",
            "yml" | "yaml" => "yaml",
            "cmake" => "cmake",
            _ if path.ends_with("CMakeLists.txt") => "cmake",
            _ => "text",
        };
        let assist = matches!(language, "cpp" | "rust").then(|| Rc::new(Assist(self.facts.clone())));
        let tab_size = if language == "rust" { 4 } else { 2 };
        let editor = cx.new(|cx| {
            let mut e = EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .tab_size(TabSize { tab_size, hard_tabs: false })
                .soft_wrap(false)
                .default_value(text.clone());
            if let Some(a) = assist {
                e.lsp_mut().completion_provider = Some(a.clone());
                e.lsp_mut().hover_provider = Some(a);
            }
            e
        });
        let change = cx.subscribe_in(&editor, window, |this, editor, event, window, cx| {
            if let InputEvent::Change = event
                && let Some(tab) = this.tabs.iter_mut().find(|t| t.editor == *editor)
            {
                tab.dirty = editor.read(cx).value().as_ref() != tab.saved;
                // Line numbers from the last build no longer match this file.
                let path = tab.path.clone();
                this.compiler.retain(|d| d.path != path);
                this.schedule_analysis(window, cx);
                cx.notify();
            }
        });
        Tab { path, editor, saved: text, dirty: false, conflict: false, _change: change }
    }

    fn save_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tab = &mut self.tabs[ix];
        let name = tab.name();
        let on_disk = std::fs::read_to_string(&tab.path).ok();
        if !tab.conflict && on_disk.is_some_and(|d| d != tab.saved) {
            tab.conflict = true;
            self.notify_error(format!("{name} changed on disk. Save again to overwrite it."), window, cx);
            return false;
        }
        let text = tab.editor.read(cx).value().to_string();
        if let Err(e) = std::fs::write(&tab.path, &text) {
            self.notify_error(format!("Cannot save {name}: {e}"), window, cx);
            return false;
        }
        tab.saved = text;
        tab.dirty = false;
        tab.conflict = false;
        if name == solder_core::circuit::Circuit::FILE && self.circuit_changed_on_disk() {
            self.load_circuit(window, cx);
        }
        cx.notify();
        true
    }

    pub fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_circuit && self.active < self.tabs.len() {
            self.save_tab(self.active, window, cx);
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
            if !save || this.save_tab(ix, window, cx) {
                this.remove_tab(ix, window, cx);
            }
        });
    }

    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(ix);
        if self.active > ix || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        match self.active_tab().map(|t| t.editor.clone()) {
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
        if self.closing || !self.tabs.iter().any(|t| t.dirty) {
            self.end_sessions();
            return true;
        }
        self.guard_unsaved(window, cx, |this, window, _| {
            this.closing = true;
            this.end_sessions();
            window.remove_window();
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

    fn schedule_analysis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let work = cx.background_executor().spawn(async move {
            let mut files = project.sources();
            for (path, text) in open {
                if let Some(f) = files.iter_mut().find(|f| f.0 == path) {
                    f.1 = text;
                }
            }
            let report = pins::analyze(&files, project.board);
            let params: Vec<Param> = files.iter().flat_map(|(p, t)| tune::find(p, t)).collect();
            (project.root, project.board, report, params)
        });
        self.analysis = cx.spawn_in(window, async move |this, cx| {
            let (root, board, report, params) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The project may have changed while this ran.
                if this.project.as_ref().is_none_or(|p| p.root != root || p.board.id != board.id) {
                    return;
                }
                *this.facts.borrow_mut() = Facts { board, report };
                this.check_circuit();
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
                let mut knob = old.swap_remove(ix);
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
            match tune::write_back(&text, &name, value) {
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
            source: "Build",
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
        let mut all: Vec<Problem> = compiler.chain(pins).chain(self.circuit_problems()).collect();
        all.sort_by_key(|p| p.severity);
        all
    }

    /// Underlines problems in the visible editor.
    pub fn show_diagnostics(&self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else { return };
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
            for d in self.compiler.iter().filter(|d| d.path == tab.path) {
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

/// Creates an empty file inside `root`, along with missing folders.
fn create_file(root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    use std::path::Component;
    let relative = Path::new(name);
    let inside = !name.is_empty() && relative.components().all(|c| matches!(c, Component::Normal(_)));
    anyhow::ensure!(inside, "Enter a file name inside the project, such as src/motor.h.");
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap_or(root))?;
    std::fs::File::create_new(&path).map_err(|e| anyhow::anyhow!("Cannot create {name}: {e}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::create_file;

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
