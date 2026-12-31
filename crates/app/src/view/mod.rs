//! Rendering. State lives in `workspace` and `session`.

mod arena;
#[cfg(not(target_family = "wasm"))]
mod assistant;
mod bench;
mod board;
mod bottom;
mod builder;
mod debugger;
mod plot;
mod plugged;
mod machine;
mod rewind;
mod schematic;
mod scope;
mod trial;
mod versions;
mod welcome;
mod wiring;

pub use schematic::Palette;

use crate::{DEMO, DESKTOP};
use crate::debugger::{Debug, Pause, RunToCursor, State, StepInto, StepOut, StepOver, StopDebugging};
use crate::session::LinkState;
use crate::theme::MONO;
use crate::workspace::*;
use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, IntoElement, Render, SharedString, Window, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Editor;
use gpui_component::list::ListItem;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::tree::tree;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, TitleBar, h_flex, h_resizable,
    resizable_panel, v_flex, v_resizable,
};
use gpui_kit_assets::IconName;
use solder_core::board::BOARDS;
use solder_core::debug::Command;
use solder_core::pins::Severity;
use solder_core::schematic::examples::{EXAMPLES, Example};
use solder_core::serial::{SIMULATED_BOARD, SIMULATOR};
use solder_core::toolchain::Action;
use std::path::PathBuf;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.active_schematic().is_some() || self.active_machine().is_some() {
            self.render_schematic(cx).into_any_element()
        } else if self.project.is_some() {
            self.render_project(window, cx).into_any_element()
        } else {
            self.render_welcome(cx).into_any_element()
        };
        v_flex()
            .key_context("Solder")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_tab(this.active, window, cx)))
            .on_action(cx.listener(Self::build))
            .on_action(cx.listener(Self::upload))
            .on_action(cx.listener(Self::toggle_connection))
            .on_action(cx.listener(Self::simulate))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::show_outline))
            .on_action(cx.listener(Self::search_files))
            .on_action(cx.listener(Self::replace_files))
            .on_action(cx.listener(Self::go_to_file))
            .on_action(cx.listener(Self::show_commands))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_every))
            .on_action(cx.listener(Self::show_parameters))
            .on_action(cx.listener(Self::debug))
            .on_action(cx.listener(Self::stop_debugging))
            .on_action(cx.listener(Self::toggle_breakpoint))
            .on_action(cx.listener(Self::edit_breakpoint))
            .on_action(cx.listener(Self::run_to_cursor))
            .on_action(cx.listener(|this, _: &Pause, _, cx| this.step(Command::Pause, cx)))
            .on_action(cx.listener(|this, _: &StepOver, _, cx| this.step(Command::StepOver, cx)))
            .on_action(cx.listener(|this, _: &StepInto, _, cx| this.step(Command::StepInto, cx)))
            .on_action(cx.listener(|this, _: &StepOut, _, cx| this.step(Command::StepOut, cx)))
            .when(self.show_circuit && !self.show_world && self.project.is_some(), |d| {
                d.on_action(cx.listener(Self::remove_selected))
                    .on_action(cx.listener(Self::undo))
                    .on_action(cx.listener(Self::redo))
            })
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .child(self.render_title_bar(cx))
            .child(body)
    }
}

impl Workspace {
    fn render_title_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        let bar = TitleBar::new().on_close_window({
            let weak = weak.clone();
            move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| this.quit(&Quit, window, cx));
            }
        });
        let Some(project) = &self.project else {
            if !self.tabs.is_empty() {
                return bar.child(
                    h_flex().gap_2().child(div().font_weight(FontWeight::SEMIBOLD).child("Solder")).child(self.new_schematic_menu(Button::new("new-schematic").ghost().small().label("New schematic").dropdown_caret(true), cx))
                        .child(Button::new("back").ghost().small().label("Close all").on_click(cx.listener(|this, _, window, cx| this.close_project(window, cx)))),
                );
            }
            return bar.child(div().font_weight(FontWeight::SEMIBOLD).child("Solder"));
        };
        let board = project.board;
        let s = &self.session;
        // Either way the port is taken.
        let uploading = s.uploading() || self.plugged.question().is_some();
        let simulating = s.simulation().is_some();
        let debugging = self.debug.state;
        let connected = s.link_state != LinkState::Closed && s.simulation().is_none();

        let project_menu = Button::new("project")
            .ghost()
            .small()
            .label(project.name())
            .dropdown_caret(true)
            .dropdown_menu({
                let weak = weak.clone();
                move |menu, _, _| {
                    let (weak, clean) = (weak.clone(), weak.clone());
                    let menu = menu
                        .menu("All commands…", Box::new(crate::finder::Commands))
                        .menu("Search in all files…", Box::new(crate::finder::Search))
                        .menu("Replace in all files…", Box::new(crate::finder::Replace))
                        .menu("Go to file…", Box::new(crate::finder::GoToFile))
                        .separator()
                        .menu("New file…", Box::new(NewFile));
                    let drawing = weak.clone();
                    let states = weak.clone();
                    let menu = menu.item(PopupMenuItem::new("New state machine").on_click(move |_, window, cx| {
                        let _ = states.update(cx, |this, cx| this.new_machine(None, window, cx));
                    }));
                    let menu = menu.item(PopupMenuItem::new("New schematic").on_click(move |_, window, cx| {
                        let _ = drawing.update(cx, |this, cx| this.new_schematic(None, window, cx));
                    }));
                    if DEMO {
                        return menu.item(PopupMenuItem::new("Other templates…").on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_project(window, cx));
                        }));
                    }
                    menu.menu("Open folder…", Box::new(OpenFolder))
                        .menu("Go to symbol…", Box::new(crate::outline::Outline))
                        .item(PopupMenuItem::new("Clean build files").on_click(move |_, window, cx| {
                            let _ = clean.update(cx, |this, cx| this.start(Action::Clean, window, cx));
                        }))
                        .separator()
                        .item(PopupMenuItem::new("Close project").on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_project(window, cx));
                        }))
                }
            });

        let board_menu = Button::new("board")
            .outline()
            .small()
            .icon(IconName::CircuitBoard)
            .label(board.name)
            .dropdown_caret(true)
            .disabled(s.job.is_some() || debugging != State::Off)
            .dropdown_menu({
                let weak = weak.clone();
                move |menu, _, _| {
                    BOARDS.iter().fold(menu, |menu, b| {
                        let weak = weak.clone();
                        // The ESP32 boards, a line, then those by Arduino.
                        menu.when(b.id == "arduino-uno", |m| m.separator()).item(PopupMenuItem::new(b.name).checked(b.id == board.id).on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.set_board(b, window, cx));
                        }))
                    })
                }
            });

        let ports: Vec<_> = s.ports.iter().map(|p| {
            let measures = self.plugged.measures(&p.name) || self.scope.second.owns(&p.name);
            (p.name.clone(), format!("{}  {}{}", p.name, p.description, if measures { "  (measuring board)" } else { "" }))
        }).collect();
        let port = s.port.clone();
        let port_menu = Button::new("port")
            .outline()
            .small()
            .icon(IconName::Usb)
            .label(s.port_label())
            .dropdown_caret(true)
            .disabled(uploading)
            .dropdown_menu({
                let weak = weak.clone();
                move |menu, _, _| {
                    let item = |label: String, name: String| {
                        let weak = weak.clone();
                        PopupMenuItem::new(label).checked(port.as_deref() == Some(&name)).on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.select_port(name.clone(), window, cx));
                        })
                    };
                    let menu = if ports.is_empty() { menu.label("No USB serial devices found") } else { menu };
                    ports
                        .iter()
                        .fold(menu, |m, p| m.item(item(p.1.clone(), p.0.clone())))
                        .separator()
                        .item(item("Simulated board (no hardware)".into(), SIMULATED_BOARD.into()))
                        .item(item("Simulated motor (no hardware)".into(), SIMULATOR.into()))
                }
            });

        let run = match &s.job {
            Some(job) => {
                let label = match job.progress {
                    Some(p) => format!("Stop upload ({p}%)"),
                    None => format!("Stop {}", job.task.label().to_lowercase()),
                };
                h_flex().child(
                    Button::new("stop")
                        .small()
                        .danger()
                        .icon(IconName::Square)
                        .label(label)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_job(cx))),
                )
            }
            None => h_flex()
                .gap_2()
                .child(
                    Button::new("simulate")
                        .small()
                        .icon(if simulating { IconName::Square } else { IconName::Play })
                        .label(if simulating { "Stop simulation" } else { "Simulate" })
                        .when(simulating, |b| b.danger())
                        .tooltip_with_action("Run the code on the simulated circuit", &Simulate, None)
                        .on_click(cx.listener(|this, _, window, cx| this.simulate(&Simulate, window, cx))),
                )
                .when(!DEMO, |d| d.child(
                    Button::new("build")
                        .small()
                        .icon(IconName::Hammer)
                        .label("Build")
                        .tooltip_with_action("Compile without uploading", &Build, None)
                        .on_click(cx.listener(|this, _, window, cx| this.start(Action::Build, window, cx))),
                ))
                .when(!DEMO, |d| d.child(
                    Button::new("upload")
                        .small()
                        .primary()
                        .icon(IconName::Upload)
                        .label("Upload")
                        .tooltip_with_action("Compile and run on the board", &Upload, None)
                        .disabled(debugging != State::Off || uploading)
                        .on_click(cx.listener(|this, _, window, cx| this.start(Action::Upload, window, cx))),
                ))
                .when(!DEMO, |d| d.child(if debugging == State::Off {
                    Button::new("debug")
                        .small()
                        .icon(IconName::Bug)
                        .label("Debug")
                        .disabled(uploading)
                        .tooltip_with_action(if self.debugs_simulation() { "Run on the simulated circuit and stop at breakpoints" } else { "Run on the board and stop at breakpoints" }, &Debug, None)
                        .on_click(cx.listener(|this, _, window, cx| this.debug(&Debug, window, cx)))
                } else {
                    Button::new("stop-debugging")
                        .small()
                        .danger()
                        .icon(IconName::Square)
                        .label("Stop debugging")
                        .disabled(debugging == State::Ending)
                        .tooltip_with_action(if self.debug.simulated { "End the debugger and the simulation" } else { "End the debugger and restart the board" }, &StopDebugging, None)
                        .on_click(cx.listener(|this, _, window, cx| this.stop_debugging(&StopDebugging, window, cx)))
                })),
        };

        let connect = Button::new("connect")
            .small()
            .icon(if connected { IconName::Unplug } else { IconName::Plug })
            .label(if connected { "Disconnect" } else { "Connect" })
            .disabled(uploading || simulating)
            .tooltip_with_action("Open or close the serial port", &ToggleConnection, None)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_connection(&ToggleConnection, window, cx)));

        let waits = !self.assistant.questions.is_empty();
        let assistant = Button::new("assistant")
            .small()
            .icon(IconName::Bot)
            .label(if waits { "Assistant asks" } else { "Assistant" })
            .when(waits, |b| b.warning())
            .selected(self.assistant.open)
            .tooltip("Ask about the project, or let another assistant work on it")
            .on_click(cx.listener(|this, _, window, cx| this.toggle_assistant(window, cx)));

        // The ESP32 has nothing to do with most schematics, but what runs can be stopped.
        let drawing = self.active_schematic().is_some_and(|s| !s.read(cx).stage.ed.schematic().beside);
        let busy = simulating || s.job.is_some() || debugging != State::Off;
        // The bar drags the window, so controls must keep their own mouse presses.
        bar.child(
            h_flex()
                .flex_1()
                .justify_between()
                .pr_2()
                .child(h_flex().gap_2().child(project_menu).when(!drawing, |d| d.child(board_menu)))
                .child(if DEMO {
                    // Says here once what every missing button would have to say.
                    let desktop = Button::new("desktop").small().primary().icon(IconName::Download).label("Get the desktop app")
                        .tooltip("Building, uploading, debugging, real boards and the assistant are not in the browser demo")
                        .on_click(|_, _, cx| cx.open_url(DESKTOP));
                    h_flex().gap_2().when(!drawing || busy, |d| d.child(run)).child(desktop)
                } else {
                    h_flex().gap_2().when(!drawing, |d| d.child(port_menu).child(connect)).when(!drawing || busy, |d| d.child(run)).child(assistant)
                }),
        )
    }

    /// The menu of a button for an empty schematic and the examples.
    fn new_schematic_menu(&self, button: Button, cx: &Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        button.dropdown_menu(move |menu, _, _| {
            let item = |label: &'static str, example: Option<&'static Example>| {
                let weak = weak.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.new_schematic(example, window, cx));
                })
            };
            EXAMPLES.iter().fold(menu.item(item("Empty schematic", None)).separator(), |m, e| m.item(item(e.name, Some(e))))
        })
    }

    /// The menu of a button for a new state machine and the examples.
    fn new_machine_menu(&self, button: Button, cx: &Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        button.dropdown_menu(move |menu, _, _| {
            use solder_core::machine::examples::{EXAMPLES, Example};
            let item = |label: &'static str, example: Option<&'static Example>| {
                let weak = weak.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.new_machine(example, window, cx));
                })
            };
            EXAMPLES.iter().fold(menu.item(item("Empty state machine", None)).separator(), |m, e| m.item(item(e.name, Some(e))))
        })
    }

    /// A schematic has the whole width: the ESP32 beside it would only take room.
    fn render_schematic(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = (self.show_files || self.active_machine().is_some()) && self.project.is_some();
        let left = match &self.palette {
            Some(p) if !files && self.active_schematic().is_some() => p.clone().into_any_element(),
            _ => self.render_files(cx).into_any_element(),
        };
        let theme = cx.theme();
        let switch = |id: &'static str, label: &'static str, on: bool, files: bool| {
            div().id(id).px_2().py_0p5().rounded(theme.radius).cursor_pointer()
                .map(|d| if on { d.bg(theme.list_active).text_color(theme.foreground).font_weight(FontWeight::SEMIBOLD) } else { d.text_color(theme.muted_foreground).hover(|d| d.text_color(theme.foreground)) })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_files = files;
                    cx.notify();
                }))
        };
        let head = h_flex().h(px(34.)).flex_none().px_2().gap_1().border_b_1().border_color(theme.border)
            .child(switch("parts", "Parts", !files, false))
            .when(self.project.is_some(), |d| d.child(switch("files", "Files", files, true)));
        let left = v_flex().size_full().bg(theme.sidebar).when(!files, |d| d.child(head)).child(div().flex_1().min_h_0().child(left));
        let schematic = self.active_schematic().cloned();
        let machine = self.active_machine().cloned();
        let tabs = self.render_tabs(cx);
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("columns-schematic")
                        .child(resizable_panel().size(px(200.)).size_range(px(150.)..px(420.)).child(left))
                        .child(resizable_panel().child(v_flex().size_full().child(tabs).child(div().flex_1().min_h_0().children(schematic).children(machine)))),
                ),
            )
            .child(self.render_status_bar(cx))
    }

    fn render_project(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (files, editor) = if self.show_circuit && self.show_world {
            (self.render_world_side(cx), self.arena.clone().into_any_element())
        } else if self.show_circuit {
            (self.render_palette(cx).into_any_element(), self.render_bench(cx).into_any_element())
        } else {
            (self.render_files(cx).into_any_element(), self.render_editor(window, cx))
        };
        let tabs = self.render_tabs(cx);
        let editor = v_flex().size_full().child(tabs).child(div().flex_1().min_h_0().child(editor));
        let bottom = self.render_bottom(cx);
        let middle = if self.scope.large && self.bottom == BottomTab::Scope {
            bottom.into_any_element()
        } else {
            v_resizable("rows")
                .child(resizable_panel().child(editor))
                .child(resizable_panel().size(px(290.)).size_range(px(120.)..px(700.)).child(bottom))
                .into_any_element()
        };
        let assistant = self.assistant.open;
        let side = if assistant { self.render_assistant(cx).into_any_element() } else { self.render_board(cx).into_any_element() };
        let width = if assistant { resizable_panel().size(px(480.)).size_range(px(340.)..px(900.)) } else { resizable_panel().size(px(350.)).size_range(px(300.)..px(520.)) };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div().flex_1().min_h_0().child(
                    // A conversation needs more room than the board, so each keeps its own width.
                    h_resizable(if assistant { "columns-assistant" } else { "columns" })
                        .child(resizable_panel().size(px(210.)).size_range(px(150.)..px(420.)).child(files))
                        .child(resizable_panel().child(middle))
                        .child(width.child(side)),
                ),
            )
            .child(self.render_status_bar(cx))
    }

    fn render_files(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                panel_header("Files", cx).child(h_flex()
                    .when(self.active_schematic().is_some(), |d| d.child(Button::new("to-parts").ghost().xsmall().label("Parts").on_click(cx.listener(|this, _, _, cx| {
                        this.show_files = false;
                        cx.notify();
                    }))))
                    .child(self.new_schematic_menu(Button::new("new-schematic-file").ghost().xsmall().icon(IconName::CircuitBoard).tooltip("New schematic"), cx))
                    .when(self.project.as_ref().is_some_and(|p| !matches!(p.kind, solder_core::project::Kind::Rust | solder_core::project::Kind::Hardware)), |d| {
                        d.child(self.new_machine_menu(Button::new("new-machine-file").ghost().xsmall().icon(IconName::Workflow).tooltip("New state machine"), cx))
                    })
                    .child(Button::new("new-file")
                        .ghost()
                        .xsmall()
                        .icon(IconName::FilePlus)
                        .tooltip_with_action("New file", &NewFile, None)
                        .on_click(cx.listener(|this, _, window, cx| this.new_file(&NewFile, window, cx))),
                )),
            )
            .child(div().flex_1().min_h_0().px_1().child(tree(&self.tree, move |ix, entry, selected, _, _| {
                let item = entry.item();
                let icon = match (entry.is_folder(), entry.is_expanded()) {
                    (true, true) => IconName::FolderOpen,
                    (true, false) => IconName::Folder,
                    _ if crate::schematic::is_file(item.id.as_ref().as_ref()) => IconName::CircuitBoard,
                    _ if solder_core::machine::is_file(item.id.as_ref().as_ref()) => IconName::Workflow,
                    _ if solder_core::project::is_source(item.id.as_ref().as_ref()) => IconName::FileCode,
                    _ => IconName::File,
                };
                let (weak, path, folder) = (weak.clone(), PathBuf::from(item.id.as_ref()), entry.is_folder());
                let draw = (!folder && (solder_core::schematic::from_kicad::is_file(&path) || solder_core::syntax::Language::by_name(&path) == solder_core::syntax::Language::Spice)).then(|| {
                    let (weak, path) = (weak.clone(), path.clone());
                    Button::new(("draw", ix)).ghost().xsmall().icon(IconName::CircuitBoard).tooltip("Draw it as a schematic").on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = weak.update(cx, |this, cx| this.draw_spice(&path, window, cx));
                    })
                });
                ListItem::new(ix)
                    .selected(selected)
                    .py_0p5()
                    .pl(px(8. + 14. * entry.depth() as f32))
                    .child(h_flex().gap_2().child(Icon::new(icon).small()).child(div().flex_1().min_w_0().truncate().child(item.label.clone())).children(draw))
                    .on_click(move |_, window, cx| {
                        if !folder {
                            let _ = weak.update(cx, |this, cx| this.open_file(&path, None, window, cx));
                        }
                    })
            })))
    }

    fn render_editor(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(active) = self.active_tab() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child("Choose a file to edit.")
                .into_any_element();
        };
        div()
            .size_full()
            .capture_any_mouse_down(cx.listener(Self::press_editor))
            .child(Editor::new(&active.editor).readonly(active.read_only).bordered(false).appearance(false).size_full())
            // The editor hears it as well, and closes its own lists.
            .capture_action(cx.listener(|this, _: &gpui_component::input::Escape, _, cx| this.close_call(cx)))
            .children(self.render_parameters(window, cx))
            .into_any_element()
    }

    fn render_tabs(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let fixed = |id: &'static str, name: &'static str, icon: IconName, on: bool| h_flex()
            .id(id)
            .h_full()
            .flex_none()
            .px_3()
            .gap_1p5()
            .border_r_1()
            .border_color(theme.border)
            .map(|d| if on {
                d.bg(theme.background).text_color(theme.foreground)
            } else {
                d.text_color(theme.muted_foreground).hover(|d| d.text_color(theme.foreground))
            })
            .child(Icon::new(icon).small())
            .child(name);
        let circuit = fixed("circuit-tab", "Circuit", IconName::Cable, self.show_circuit && !self.show_world)
            .on_click(cx.listener(|this, _, window, cx| this.open_circuit(window, cx)));
        let world = fixed("world-tab", "World", IconName::Box, self.show_circuit && self.show_world)
            .on_click(cx.listener(|this, _, window, cx| this.open_world(window, cx)));
        let tabs = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let selected = ix == self.active && !self.show_circuit;
            h_flex()
                .id(("tab", ix))
                .group("tab")
                .h_full()
                .flex_none()
                .pl_3()
                .pr_1()
                .gap_1p5()
                .border_r_1()
                .border_color(theme.border)
                .map(|d| if selected {
                    d.bg(theme.background).text_color(theme.foreground)
                } else {
                    d.text_color(theme.muted_foreground).hover(|d| d.text_color(theme.foreground))
                })
                .child(tab.name())
                .when(tab.read_only, |d| d.child(div().text_xs().child("read only")))
                .child(
                    Button::new(("close", ix))
                        .ghost()
                        .xsmall()
                        .icon(if tab.dirty { IconName::Dot } else { IconName::X })
                        .tooltip(if tab.dirty { "Close (unsaved changes)" } else { "Close" })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(ix, window, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(path) = this.tabs.get(ix).map(|t| t.path.clone()) {
                        this.open_file(&path, None, window, cx);
                    }
                }))
        });
        h_flex()
            .id("tabs")
            .h(px(34.))
            .flex_none()
            .overflow_x_scroll()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .when(self.project.is_some(), |d| d.child(circuit).child(world))
            .children(tabs)
    }

    fn render_status_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let problems = self.problems();
        let count = |s| problems.iter().filter(|p| p.severity == s).count();
        let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
        let theme = cx.theme();
        let s = &self.session;
        let (dot, link) = match s.link_state {
            _ if self.debug.active() => (theme.warning, self.debug_status().to_string()),
            LinkState::Open if s.simulation().is_some() => (theme.success, "Simulating".into()),
            LinkState::Open => (theme.success, format!("{} at {}", s.port_label(), s.baud)),
            LinkState::Opening => (theme.warning, format!("Opening {}", s.port_label())),
            LinkState::Closed => (theme.muted_foreground, if DEMO { "Not simulating" } else { "Not connected" }.into()),
        };
        let cursor = self.active_tab().filter(|t| !self.show_circuit && !t.is_drawn()).map(|t| {
            let p = t.editor.read(cx).cursor_position();
            format!("Line {}, column {}", p.line + 1, p.character + 1)
        });
        let gauge = |label: &str, (used, total): (u64, u64)| {
            let percent = used as f64 / total.max(1) as f64 * 100.;
            div()
                .when(percent > 90., |d| d.text_color(theme.warning))
                .child(format!("{label} {percent:.0}% of {} KB", total / 1024))
        };
        h_flex()
            .h(px(26.))
            .flex_none()
            .px_3()
            .gap_5()
            .text_xs()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .child(h_flex().gap_2().child(div().size(px(7.)).rounded_full().bg(dot)).child(link))
            .child(
                h_flex()
                    .id("problem-count")
                    .cursor_pointer()
                    .gap_3()
                    .hover(|d| d.text_color(theme.foreground))
                    .child(match (errors, warnings) {
                        (0, 0) => "No problems".to_string(),
                        _ => format!("{}, {}", plural(errors, "error"), plural(warnings, "warning")),
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bottom = BottomTab::Problems;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .when(self.reports_usage(), |d| {
                d.children(s.usage.flash.map(|u| gauge("Flash", u))).children(s.usage.ram.map(|u| gauge("RAM", u)))
            })
            .when(self.project.is_some(), |d| {
                d.child(
                    div()
                        .id("language")
                        .cursor_pointer()
                        .hover(|d| d.text_color(theme.foreground))
                        .child(self.language_label())
                        .on_click(cx.listener(|this, _, window, cx| this.explain_language(window, cx))),
                )
            })
            .children(cursor)
            .children(self.project.as_ref().map(|p| p.kind.label()))
    }
}

fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// The title row of a side panel.
fn panel_header<T>(title: impl Into<SharedString>, cx: &Context<T>) -> gpui::Div {
    h_flex()
        .h(px(34.))
        .flex_none()
        .pl_3()
        .pr_2()
        .justify_between()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.into()))
}

fn mono() -> gpui::Div {
    div().font_family(MONO)
}
