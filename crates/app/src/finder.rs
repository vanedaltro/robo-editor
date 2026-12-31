//! Three lists to choose from by typing: text in all files, files by name, and all commands.

use crate::debugger::{Debug, Pause, RunToCursor, State, StepInto, StepOut, StepOver, StopDebugging, ToggleBreakpoint};
use crate::parameters::Parameters;
use crate::workspace::*;
use crate::{DEMO, language, outline};
use gpui::prelude::*;
use gpui::{Action, App, Context, Focusable as _, Entity, FontWeight, SharedString, Task, WeakEntity, Window, actions, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::command::{Command, CommandItem, CommandState};
use gpui_component::input::{Input, InputState};
use gpui_component::kbd::Kbd;
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use solder_core::circuit::Circuit;
use solder_core::find::{self, MAX_FILE, Wanted};
use solder_core::world::Scene;
use solder_core::{disk, machine, toolchain};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

actions!(solder, [Search, Replace, GoToFile, Commands]);

/// More rows than anybody looks through. The list asks for more letters instead.
const MOST: usize = 200;

/// The path within the project, written the same on every computer.
fn name_in(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

struct Text {
    path: PathBuf,
    name: SharedString,
    text: String,
    /// Why nothing is replaced in it.
    kept: Option<&'static str>,
}

/// Why a text stays as it is when others are replaced.
fn kept(path: &Path, text: &str) -> Option<&'static str> {
    if crate::schematic::is_file(path) || machine::is_file(path) {
        return Some("a drawing");
    }
    machine::files::source_of(path, text).map(|_| "made from a state machine")
}

/// The words in these have a meaning of their own, such as the kinds of parts and `monitor_speed`,
/// so they change only when asked for.
fn left_out_at_first(name: &str) -> bool {
    [Circuit::FILE, Scene::FILE, "solder.json", "platformio.ini"].contains(&name)
}

#[derive(Clone)]
struct Row {
    file: usize,
    line: u32,
    column: u32,
    parts: [SharedString; 3],
}

/// The places with `needle`, at most `MOST`, and whether there are more.
fn rows(texts: &[Text], wanted: &Wanted) -> (Vec<Row>, bool) {
    if wanted.text.trim().is_empty() {
        return (Vec::new(), false);
    }
    let length = wanted.text.chars().count();
    let mut all = texts.iter().enumerate().flat_map(|(file, t)| {
        wanted.clone().places(&t.text).map(move |(line, column, l)| Row { file, line, column, parts: find::excerpt(l, column, length).map(Into::into) })
    });
    let rows = all.by_ref().take(MOST).collect();
    (rows, all.next().is_some())
}

/// How often each file has it, by the file's place in `texts`.
fn counts(texts: &[Text], wanted: &Wanted) -> Vec<(usize, usize)> {
    if wanted.text.trim().is_empty() {
        return Vec::new();
    }
    texts.iter().enumerate().map(|(ix, t)| (ix, wanted.spans(&t.text).len())).filter(|(_, n)| *n > 0).collect()
}

fn several(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// The search in all files, as long as its dialog is open.
struct Finder {
    state: Entity<CommandState>,
    owner: WeakEntity<Workspace>,
    /// None while the files are read.
    texts: Option<Vec<Text>>,
    rows: Vec<Row>,
    more: bool,
    exact: bool,
    words: bool,
    /// What to put there instead.
    with: Entity<InputState>,
    replacing: bool,
    /// Files with places, and how many.
    counts: Vec<(usize, usize)>,
    /// Files whose tick is gone.
    left_out: HashSet<usize>,
    _reading: Task<()>,
}

impl Finder {
    fn look(&mut self, cx: &mut Context<Self>) {
        let (wanted, texts) = (self.wanted(cx), self.texts.as_deref().unwrap_or_default());
        (self.rows, self.more) = rows(texts, &wanted);
        self.counts = if self.replacing { counts(texts, &wanted) } else { Vec::new() };
        cx.notify();
    }

    fn wanted(&self, cx: &App) -> Wanted {
        Wanted { text: self.state.read(cx).query(cx).to_string(), exact: self.exact, words: self.words }
    }

    fn begin_replacing(&mut self, cx: &mut Context<Self>) {
        self.replacing = true;
        // `LED` and `led` are two names in a program.
        self.exact = true;
        self.look(cx);
    }

    /// The files to change and the number of places in them.
    fn chosen(&self) -> (Vec<usize>, usize) {
        let texts = self.texts.as_deref().unwrap_or_default();
        let chosen: Vec<_> = self.counts.iter().filter(|(ix, _)| texts[*ix].kept.is_none() && !self.left_out.contains(ix)).collect();
        (chosen.iter().map(|c| c.0).collect(), chosen.iter().map(|c| c.1).sum())
    }

    /// Returns whether there was something to replace.
    fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (chosen, _) = self.chosen();
        if chosen.is_empty() {
            return false;
        }
        let texts = self.texts.as_deref().unwrap_or_default();
        let paths: Vec<PathBuf> = chosen.into_iter().map(|ix| texts[ix].path.clone()).collect();
        let (wanted, with) = (self.wanted(cx), self.with.read(cx).value().to_string());
        let _ = self.owner.update(cx, |this, cx| this.replace_everywhere(&wanted, &with, &paths, window, cx));
        true
    }

    /// How closely to look, and what to put there instead.
    fn render_below(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let options = h_flex()
            .gap_4()
            .child(Checkbox::new("exact").small().label("Match case").checked(self.exact).on_click(cx.listener(|this, on: &bool, _, cx| {
                this.exact = *on;
                this.look(cx);
            })))
            .child(Checkbox::new("words").small().label("Whole words").checked(self.words).on_click(cx.listener(|this, on: &bool, _, cx| {
                this.words = *on;
                this.look(cx);
            })))
            .child(div().flex_1())
            .when(!self.replacing, |d| {
                d.child(Button::new("replace").small().ghost().label("Replace…").on_click(cx.listener(|this, _, window, cx| {
                    this.begin_replacing(cx);
                    this.with.update(cx, |i, cx| i.focus(window, cx));
                })))
            });
        let below = v_flex().px_3().pt_2().gap_2().border_t_1().border_color(cx.theme().border).child(options);
        if !self.replacing {
            return below;
        }
        let (chosen, places) = self.chosen();
        let label = match places {
            0 => "Replace".into(),
            n => format!("Replace {n} in {}", several(chosen.len(), "file", "files")),
        };
        let texts = self.texts.as_deref().unwrap_or_default();
        let files = self.counts.iter().map(|&(ix, n)| {
            let t = &texts[ix];
            let name = match t.kept {
                Some(why) => format!("{} ({why}, stays)", t.name),
                None => format!("{} ({n})", t.name),
            };
            Checkbox::new(("file", ix)).small().label(name).disabled(t.kept.is_some()).checked(t.kept.is_none() && !self.left_out.contains(&ix)).on_click(cx.listener(
                move |this, on: &bool, _, cx| {
                    if *on { this.left_out.remove(&ix) } else { this.left_out.insert(ix) };
                    cx.notify();
                },
            ))
        });
        below
            .child(
                h_flex().gap_2().child(div().flex_1().child(Input::new(&self.with).small())).child(
                    Button::new("replace-all").small().primary().label(label).disabled(places == 0).on_click(cx.listener(|this, _, window, cx| {
                        if this.replace(window, cx) {
                            window.close_dialog(cx);
                        }
                    })),
                ),
            )
            .child(div().id("files").max_h(px(110.)).overflow_y_scroll().child(h_flex().flex_wrap().gap_x_4().gap_y_1().children(files)))
            .child(div().text_xs().text_color(muted).child("Nothing is saved yet after this, and each file can be undone."))
    }
}

impl Render for Finder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (weak, owner) = (cx.weak_entity(), self.owner.clone());
        let texts = self.texts.as_deref().unwrap_or_default();
        let places: Vec<_> = self.rows.iter().map(|r| (texts[r.file].path.clone(), (r.line, r.column))).collect();
        let items = self.rows.iter().map(|r| {
            let place: SharedString = format!("{}:{}", texts[r.file].name, r.line + 1).into();
            let [before, at, after] = r.parts.clone();
            CommandItem::new().label(at.clone()).child(move |_, cx| {
                h_flex()
                    .w_full()
                    .gap_4()
                    .justify_between()
                    .child(
                        h_flex()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(crate::theme::MONO)
                            .child(before.clone())
                            .child(div().font_weight(FontWeight::BOLD).text_color(cx.theme().primary).child(at.clone()))
                            .child(after.clone()),
                    )
                    .child(div().flex_none().text_xs().text_color(cx.theme().muted_foreground).child(place.clone()))
            })
        });
        let hint: SharedString = match (&self.texts, self.state.read(cx).query(cx).trim().is_empty()) {
            (None, _) => "Reading the files…".into(),
            (_, true) => "Files with unsaved changes count as you see them.".into(),
            _ => "No file of the project has this text.".into(),
        };
        let count = self.rows.len();
        let more = self.more;
        let list = Command::new(&self.state)
            .bordered(false)
            .filterable(false)
            .max_h(px(if self.replacing { 320. } else { 440. }))
            .placeholder("Text to find in all files")
            .items(items)
            .empty(move |_, _, cx| div().p_4().text_color(cx.theme().muted_foreground).child(hint.clone()))
            .footer(move |_, _, cx| {
                let text = match count {
                    0 => String::new(),
                    1 => "1 line".into(),
                    n if more => format!("The first {n} lines. Type more to see fewer"),
                    n => format!("{n} lines"),
                };
                div().px_3().py_1().text_xs().text_color(cx.theme().muted_foreground).child(text)
            })
            .on_query(move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.look(cx));
            })
            .on_confirm(move |chosen, window, cx| {
                window.close_dialog(cx);
                let Some((path, at)) = places.get(chosen.row).cloned() else { return };
                let _ = owner.update(cx, |this, cx| this.open_file(&path, Some(at), window, cx));
            });
        v_flex().child(list).child(self.render_below(cx))
    }
}

type Run = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);

/// One line in the list of all commands.
struct Entry {
    name: &'static str,
    /// Other words that people look for.
    words: &'static str,
    /// The action whose key is shown.
    key: Option<Box<dyn Action>>,
    /// Whether it makes sense now.
    when: fn(&Workspace) -> bool,
    run: Run,
}

fn entry(name: &'static str, words: &'static str, when: fn(&Workspace) -> bool, run: Run) -> Entry {
    Entry { name, words, key: None, when, run }
}

impl Entry {
    fn key(mut self, action: impl Action) -> Self {
        self.key = Some(Box::new(action));
        self
    }
}

fn project(w: &Workspace) -> bool {
    w.project.is_some()
}
fn desktop(w: &Workspace) -> bool {
    !DEMO && w.project.is_some()
}
fn idle(w: &Workspace) -> bool {
    desktop(w) && w.session.job.is_none() && w.debug.state == State::Off
}
fn file(w: &Workspace) -> bool {
    !w.show_circuit && w.active_tab().is_some()
}
fn code(w: &Workspace) -> bool {
    !w.show_circuit && w.active_tab().is_some_and(|t| !t.is_drawn())
}
fn debugging(w: &Workspace) -> bool {
    w.debug.state != State::Off
}

fn tab(w: &mut Workspace, tab: BottomTab, cx: &mut Context<Workspace>) {
    w.bottom = tab;
    cx.notify();
}

fn entries() -> Vec<Entry> {
    vec![
        entry("Save", "write", file, |w, window, cx| w.save(&Save, window, cx)).key(Save),
        entry("Save all", "write files", file, |w, window, cx| {
            w.save_all(window, cx);
        }),
        entry("Close this file", "tab", file, |w, window, cx| w.close_tab(w.active, window, cx)).key(CloseTab),
        entry("New file", "create", project, |w, window, cx| w.new_file(&NewFile, window, cx)).key(NewFile),
        entry("New schematic", "drawing spice circuit", project, |w, window, cx| w.new_schematic(None, window, cx)),
        entry("New state machine", "drawing fsm moore mealy systemverilog", project, |w, window, cx| w.new_machine(None, window, cx)),
        entry("New part of your own", "component breadboard toml", project, |w, window, cx| w.new_part(window, cx)),
        entry("Go to file", "open name", project, |w, window, cx| w.go_to_file(&GoToFile, window, cx)).key(GoToFile),
        entry("Search in all files", "find text grep", project, |w, window, cx| w.search_files(&Search, window, cx)).key(Search),
        entry("Replace in all files", "rename text change", project, |w, window, cx| w.replace_files(&Replace, window, cx)).key(Replace),
        entry("Go to symbol", "outline module function", code, |w, window, cx| w.show_outline(&outline::Outline, window, cx)).key(outline::Outline),
        entry("Go to the definition", "jump", code, |w, window, cx| w.go_to_definition(&language::Definition, window, cx)).key(language::Definition),
        entry("Comment the lines, or not", "toggle", code, |w, window, cx| w.toggle_comment(&language::Comment, window, cx)).key(language::Comment),
        entry("Select the next place with the same text", "several cursors multiple occurrence", code, |w, window, cx| w.select_next(&language::SelectNext, window, cx)).key(language::SelectNext),
        entry("Select every place with the same text", "several cursors multiple occurrences rename all", code, |w, window, cx| w.select_every(&language::SelectEvery, window, cx)).key(language::SelectEvery),
        entry("Show the parameters of this function", "signature arguments help", code, |w, window, cx| w.show_parameters(&Parameters, window, cx)).key(Parameters),
        entry("Simulate, or stop the simulation", "run start play", project, |w, window, cx| w.simulate(&Simulate, window, cx)).key(Simulate),
        entry("Build", "compile", idle, |w, window, cx| w.build(&Build, window, cx)).key(Build),
        entry("Upload to the board", "flash", idle, |w, window, cx| w.upload(&Upload, window, cx)).key(Upload),
        entry("Clean build files", "delete", idle, |w, window, cx| w.start(toolchain::Action::Clean, window, cx)),
        entry("Connect or disconnect the board", "serial monitor port", desktop, |w, window, cx| w.toggle_connection(&ToggleConnection, window, cx)).key(ToggleConnection),
        entry("Debug, or go on after a stop", "breakpoint start", desktop, |w, window, cx| w.debug(&Debug, window, cx)).key(Debug),
        entry("Debug: breakpoint on this line", "stop toggle", |w| !DEMO && code(w), |w, window, cx| w.toggle_breakpoint(&ToggleBreakpoint, window, cx)).key(ToggleBreakpoint),
        entry("Debug: pause", "stop", debugging, |w, _, cx| w.step(solder_core::debug::Command::Pause, cx)).key(Pause),
        entry("Debug: next line", "step over", debugging, |w, _, cx| w.step(solder_core::debug::Command::StepOver, cx)).key(StepOver),
        entry("Debug: step into the function", "", debugging, |w, _, cx| w.step(solder_core::debug::Command::StepInto, cx)).key(StepInto),
        entry("Debug: step out of the function", "", debugging, |w, _, cx| w.step(solder_core::debug::Command::StepOut, cx)).key(StepOut),
        entry("Debug: run to this line", "cursor", debugging, |w, window, cx| w.run_to_cursor(&RunToCursor, window, cx)).key(RunToCursor),
        entry("Debug: end", "stop", debugging, |w, window, cx| w.stop_debugging(&StopDebugging, window, cx)).key(StopDebugging),
        entry("Show the circuit", "breadboard wiring", project, |w, window, cx| w.open_circuit(window, cx)),
        entry("Show the robot's world", "3d floor walls", project, |w, window, cx| w.open_world(window, cx)),
        entry("Robot builder", "wheels motors sensors", project, |w, window, cx| {
            w.open_world(window, cx);
            w.open_builder(window, cx);
        }),
        entry("Draw the breadboard as a schematic", "convert", project, |w, window, cx| w.draw_breadboard(window, cx)),
        entry("Show problems", "errors warnings", project, |w, _, cx| tab(w, BottomTab::Problems, cx)),
        entry("Show build output", "compiler messages", desktop, |w, _, cx| tab(w, BottomTab::Output, cx)),
        entry("Show the monitor", "serial print", project, |w, _, cx| tab(w, BottomTab::Monitor, cx)),
        entry("Show the plotter", "curves values", project, |w, _, cx| tab(w, BottomTab::Plotter, cx)),
        entry("Show the scope", "signals logic analyser analyzer oscilloscope", project, |w, _, cx| tab(w, BottomTab::Scope, cx)),
        entry("Show the robot tests", "tune find best values", project, |w, window, cx| w.open_tests(window, cx)),
        entry("Show the history: changes and versions", "git commit diff go back undo keep", desktop, |w, window, cx| w.show_history(window, cx)),
        entry("Assistant", "ask ai agent", desktop, |w, window, cx| w.toggle_assistant(window, cx)),
        entry("Open folder", "project", |_| !DEMO, |w, window, cx| w.open_folder(&OpenFolder, window, cx)).key(OpenFolder),
        entry("Close project", "welcome templates", project, |w, window, cx| w.close_project(window, cx)),
        entry("Quit", "exit", |_| !DEMO, |w, window, cx| w.quit(&Quit, window, cx)).key(Quit),
    ]
}

impl Workspace {
    /// The files that are text, as they are in the editor or on disk.
    fn texts(&self, cx: &Context<Self>) -> Task<Vec<Text>> {
        let Some(project) = self.project.clone() else { return Task::ready(Vec::new()) };
        let open: Vec<(PathBuf, String)> = self.tabs.iter().filter(|t| t.dirty).map(|t| (t.path.clone(), t.text(cx))).collect();
        cx.background_spawn(async move {
            let read = |p: &PathBuf| match open.iter().find(|(path, _)| path == p) {
                Some((_, text)) => Some(text.clone()),
                None => disk::read_to_string(p).ok().filter(|t| t.len() as u64 <= MAX_FILE),
            };
            find::files(&project).into_iter().filter_map(|path| {
                let text = read(&path)?;
                Some(Text { name: name_in(&project.root, &path).into(), kept: kept(&path, &text), text, path })
            }).collect()
        })
    }

    pub fn search_files(&mut self, _: &Search, window: &mut Window, cx: &mut Context<Self>) {
        self.find_in_files(false, window, cx);
    }

    pub fn replace_files(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        self.find_in_files(true, window, cx);
    }

    fn find_in_files(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        // What is selected is likely what to look for.
        let seed = self.active_tab().filter(|t| !self.show_circuit && !t.is_drawn()).map(|t| t.editor.read(cx).selected_value().to_string());
        let seed = seed.filter(|s| !s.trim().is_empty() && !s.contains('\n') && s.chars().count() <= 100);
        let (texts, owner) = (self.texts(cx), cx.weak_entity());
        let finder = cx.new(|cx| {
            let state = cx.new(|cx| CommandState::new(window, cx));
            let with = cx.new(|cx| InputState::new(window, cx).placeholder("Replace with, or nothing to remove it"));
            let to_with = replacing && seed.is_some();
            state.update(cx, |s, cx| {
                if let Some(seed) = seed {
                    s.set_query(seed, window, cx);
                }
                s.focus(window, cx);
            });
            if to_with {
                with.update(cx, |i, cx| i.focus(window, cx));
            }
            let reading = cx.spawn(async move |this: WeakEntity<Finder>, cx| {
                let texts = texts.await;
                let _ = this.update(cx, |this, cx| {
                    this.left_out = texts.iter().enumerate().filter(|(_, t)| left_out_at_first(&t.name)).map(|(ix, _)| ix).collect();
                    this.texts = Some(texts);
                    this.look(cx);
                });
            });
            Finder { state, owner, texts: None, rows: Vec::new(), more: false, exact: replacing, words: false, with, replacing, counts: Vec::new(), left_out: HashSet::new(), _reading: reading }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            let enter = finder.clone();
            dialog.title("Search in all files").w(px(820.)).child(finder.clone()).on_ok(move |_, window, cx| {
                // Enter counts where the new text is typed, and not on a tick.
                enter.update(cx, |f, cx| f.replacing && f.with.focus_handle(cx).is_focused(window) && f.replace(window, cx))
            })
        });
    }

    /// Changes the files in the editor and saves none, so each can be looked at and undone.
    fn replace_everywhere(&mut self, wanted: &Wanted, with: &str, files: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let (mut places, mut changed, mut left) = (0, 0, Vec::new());
        for path in files {
            let Some(ix) = self.load_file(path, window, cx) else { continue };
            let tab = &self.tabs[ix];
            if tab.read_only || tab.is_drawn() {
                left.push(tab.name());
                continue;
            }
            let editor = tab.editor.clone();
            let (text, n) = wanted.replace(&editor.read(cx).value(), with);
            if n > 0 {
                put_text(&editor, &text, window, cx);
                (places, changed) = (places + n, changed + 1);
            }
        }
        let mut message = format!("Replaced {} in {}. Nothing is saved yet.", several(places, "place", "places"), several(changed, "file", "files"));
        if !left.is_empty() {
            message += &format!(" Not changed: {}.", left.join(", "));
        }
        let weak = cx.weak_entity();
        let notice = if left.is_empty() { Notification::success(message) } else { Notification::warning(message) };
        window.push_notification(
            notice.action(move |_, _, cx| {
                let weak = weak.clone();
                Button::new("save-replaced").small().primary().label("Save all").on_click(cx.listener(move |notice, _, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.save_all(window, cx);
                        this.refresh_history(window, cx);
                    });
                    notice.dismiss(window, cx);
                }))
            }),
            cx,
        );
        cx.notify();
    }

    pub fn go_to_file(&mut self, _: &GoToFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        let files = find::files(project);
        let names: Vec<SharedString> = files.iter().map(|p| name_in(&project.root, p).into()).collect();
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |s, cx| s.focus(window, cx));
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (weak, files) = (weak.clone(), files.clone());
            dialog.title("Go to file").w(px(560.)).child(
                Command::new(&state)
                    .bordered(false)
                    .highlight_matches(true)
                    .placeholder("Name of a file")
                    .items(names.iter().map(|n| CommandItem::new().label(n.clone())))
                    .on_confirm(move |chosen, window, cx| {
                        window.close_dialog(cx);
                        let Some(path) = files.get(chosen.row) else { return };
                        let _ = weak.update(cx, |this, cx| this.open_file(path, None, window, cx));
                    }),
            )
        });
    }

    pub fn show_commands(&mut self, _: &Commands, window: &mut Window, cx: &mut Context<Self>) {
        let entries: Vec<Entry> = entries().into_iter().filter(|e| (e.when)(self)).collect();
        let rows: Vec<_> = entries.iter().map(|e| (e.name, e.words, e.key.as_ref().and_then(|k| Kbd::binding_for_action(k.as_ref(), None, window)))).collect();
        let runs: Vec<Run> = entries.iter().map(|e| e.run).collect();
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |s, cx| s.focus(window, cx));
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (weak, runs) = (weak.clone(), runs.clone());
            dialog.title("All commands").w(px(560.)).child(
                Command::new(&state)
                    .bordered(false)
                    .max_h(px(440.))
                    .placeholder("What to do")
                    .items(rows.iter().cloned().map(|(name, words, key)| {
                        CommandItem::new().label(name).keywords(words.split_whitespace()).child(move |_, _| h_flex().w_full().justify_between().child(name).children(key.clone()))
                    }))
                    .on_confirm(move |chosen, window, cx| {
                        window.close_dialog(cx);
                        let Some(run) = runs.get(chosen.row).copied() else { return };
                        let weak = weak.clone();
                        // A command can open a dialog of its own, or need the editor's focus back.
                        window
                            .spawn(cx, async move |cx| {
                                cx.background_executor().timer(Duration::from_millis(1)).await;
                                let _ = weak.update_in(cx, |this, window, cx| run(this, window, cx));
                            })
                            .detach();
                    }),
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str, text: &str) -> Text {
        Text { path: Path::new("/p").join(name), name: name.to_string().into(), text: text.into(), kept: None }
    }

    fn wanted(text: &str) -> Wanted {
        Wanted { text: text.into(), ..Wanted::default() }
    }

    fn led() -> Wanted {
        wanted("led")
    }

    #[test]
    fn every_place_counts_also_those_the_list_leaves_out() {
        let texts = [text("a.cpp", &"led led\n".repeat(MOST)), text("b.cpp", "no"), text("c.cpp", "LED")];
        assert_eq!(counts(&texts, &led()), [(0, 2 * MOST), (2, 1)]);
        assert_eq!(counts(&texts, &Wanted { exact: true, ..led() }), [(0, 2 * MOST)]);
        assert!(counts(&texts, &wanted(" ")).is_empty());
    }

    #[test]
    fn drawings_and_made_code_stay_and_the_circuit_waits_for_a_tick() {
        assert_eq!(kept(Path::new("/p/a.schem"), "led"), Some("a drawing"));
        assert_eq!(kept(Path::new("/p/a.fsm"), "led"), Some("a drawing"));
        assert_eq!(kept(Path::new("/p/src/main.cpp"), "int led;"), None);
        assert!(["circuit.json", "world.json", "solder.json", "platformio.ini"].into_iter().all(left_out_at_first));
        assert!(!left_out_at_first("src/main.cpp") && !left_out_at_first("tests.json"));
    }

    #[test]
    fn a_search_names_file_line_and_the_words_around() {
        let texts = [text("a.cpp", "int led = 2;\n"), text("b.cpp", "\n  // The LED\n")];
        let (found, more) = rows(&texts, &led());
        assert!(!more);
        let found: Vec<_> = found.iter().map(|r| (r.file, r.line, r.column, r.parts.clone().map(|p| p.to_string()))).collect();
        assert_eq!(found, [(0, 0, 4, ["int ", "led", " = 2;"].map(String::from)), (1, 1, 9, ["// The ", "LED", ""].map(String::from))]);
        assert!(rows(&texts, &wanted("")).0.is_empty() && rows(&texts, &wanted("  ")).0.is_empty());
    }

    #[test]
    fn a_long_list_says_that_there_is_more() {
        let lines = |n: usize| [text("a.cpp", &"led\n".repeat(n))];
        assert_eq!({ let (r, more) = rows(&lines(MOST), &led()); (r.len(), more) }, (MOST, false));
        assert_eq!({ let (r, more) = rows(&lines(MOST + 1), &led()); (r.len(), more) }, (MOST, true));
    }

    #[test]
    fn every_command_has_a_name_of_its_own() {
        let mut names: Vec<_> = entries().iter().map(|e| e.name).collect();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
    }
}
