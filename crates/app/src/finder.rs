//! Three lists to choose from by typing: text in all files, files by name, and all commands.

use crate::debugger::{Debug, Pause, RunToCursor, State, StepInto, StepOut, StepOver, StopDebugging, ToggleBreakpoint};
use crate::parameters::Parameters;
use crate::workspace::*;
use crate::{DEMO, language, outline};
use gpui::prelude::*;
use gpui::{Action, Context, Entity, FontWeight, SharedString, Task, WeakEntity, Window, actions, div, px};
use gpui_component::command::{Command, CommandItem, CommandState};
use gpui_component::kbd::Kbd;
use gpui_component::{ActiveTheme as _, WindowExt as _, h_flex};
use solder_core::find::{self, MAX_FILE};
use solder_core::{disk, toolchain};
use std::path::{Path, PathBuf};
use std::time::Duration;

actions!(solder, [Search, GoToFile, Commands]);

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
}

#[derive(Clone)]
struct Row {
    file: usize,
    line: u32,
    column: u32,
    parts: [SharedString; 3],
}

/// The places with `needle`, at most `MOST`, and whether there are more.
fn rows(texts: &[Text], needle: &str) -> (Vec<Row>, bool) {
    if needle.trim().is_empty() {
        return (Vec::new(), false);
    }
    let length = needle.chars().count();
    let mut all = texts.iter().enumerate().flat_map(|(file, t)| {
        find::places(&t.text, needle).map(move |(line, column, l)| Row { file, line, column, parts: find::excerpt(l, column, length).map(Into::into) })
    });
    let rows = all.by_ref().take(MOST).collect();
    (rows, all.next().is_some())
}

/// The search in all files, as long as its dialog is open.
struct Finder {
    state: Entity<CommandState>,
    owner: WeakEntity<Workspace>,
    /// None while the files are read.
    texts: Option<Vec<Text>>,
    rows: Vec<Row>,
    more: bool,
    _reading: Task<()>,
}

impl Finder {
    fn look(&mut self, cx: &mut Context<Self>) {
        let needle = self.state.read(cx).query(cx);
        (self.rows, self.more) = rows(self.texts.as_deref().unwrap_or_default(), &needle);
        cx.notify();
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
            (_, true) => "Capital and small letters are the same. Files with unsaved changes count as you see them.".into(),
            _ => "No file of the project has this text.".into(),
        };
        let count = self.rows.len();
        let more = self.more;
        Command::new(&self.state)
            .bordered(false)
            .filterable(false)
            .max_h(px(440.))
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
            })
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
            find::files(&project).into_iter().filter_map(|path| Some(Text { name: name_in(&project.root, &path).into(), text: read(&path)?, path })).collect()
        })
    }

    pub fn search_files(&mut self, _: &Search, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        // What is selected is likely what to look for.
        let seed = self.active_tab().filter(|t| !self.show_circuit && !t.is_drawn()).map(|t| t.editor.read(cx).selected_value().to_string());
        let seed = seed.filter(|s| !s.trim().is_empty() && !s.contains('\n') && s.chars().count() <= 100);
        let (texts, owner) = (self.texts(cx), cx.weak_entity());
        let finder = cx.new(|cx| {
            let state = cx.new(|cx| CommandState::new(window, cx));
            state.update(cx, |s, cx| {
                if let Some(seed) = seed {
                    s.set_query(seed, window, cx);
                }
                s.focus(window, cx);
            });
            let reading = cx.spawn(async move |this: WeakEntity<Finder>, cx| {
                let texts = texts.await;
                let _ = this.update(cx, |this, cx| {
                    this.texts = Some(texts);
                    this.look(cx);
                });
            });
            Finder { state, owner, texts: None, rows: Vec::new(), more: false, _reading: reading }
        });
        window.open_dialog(cx, move |dialog, _, _| dialog.title("Search in all files").w(px(820.)).child(finder.clone()));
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
        Text { path: Path::new("/p").join(name), name: name.to_string().into(), text: text.into() }
    }

    #[test]
    fn a_search_names_file_line_and_the_words_around() {
        let texts = [text("a.cpp", "int led = 2;\n"), text("b.cpp", "\n  // The LED\n")];
        let (found, more) = rows(&texts, "led");
        assert!(!more);
        let found: Vec<_> = found.iter().map(|r| (r.file, r.line, r.column, r.parts.clone().map(|p| p.to_string()))).collect();
        assert_eq!(found, [(0, 0, 4, ["int ", "led", " = 2;"].map(String::from)), (1, 1, 9, ["// The ", "LED", ""].map(String::from))]);
        assert!(rows(&texts, "").0.is_empty() && rows(&texts, "  ").0.is_empty());
    }

    #[test]
    fn a_long_list_says_that_there_is_more() {
        let lines = |n: usize| [text("a.cpp", &"led\n".repeat(n))];
        assert_eq!({ let (r, more) = rows(&lines(MOST), "led"); (r.len(), more) }, (MOST, false));
        assert_eq!({ let (r, more) = rows(&lines(MOST + 1), "led"); (r.len(), more) }, (MOST, true));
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
