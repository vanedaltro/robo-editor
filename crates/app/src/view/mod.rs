//! Rendering. State lives in `workspace` and `session`.

mod bench;
mod board;
mod bottom;
mod plot;
mod welcome;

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
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar, h_flex, h_resizable,
    resizable_panel, v_flex, v_resizable,
};
use gpui_kit_assets::IconName;
use solder_core::board::BOARDS;
use solder_core::pins::Severity;
use solder_core::serial::SIMULATOR;
use solder_core::toolchain::Action;
use std::path::PathBuf;

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.project.is_some() {
            self.render_project(cx).into_any_element()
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
            .when(self.show_circuit && self.project.is_some(), |d| {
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
            return bar.child(div().font_weight(FontWeight::SEMIBOLD).child("Solder"));
        };
        let board = project.board;
        let s = &self.session;
        let uploading = s.uploading();
        let simulating = s.simulation().is_some();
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
                    menu.menu("New file…", Box::new(NewFile))
                        .menu("Open folder…", Box::new(OpenFolder))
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
            .disabled(s.job.is_some())
            .dropdown_menu({
                let weak = weak.clone();
                move |menu, _, _| {
                    BOARDS.iter().fold(menu, |menu, b| {
                        let weak = weak.clone();
                        menu.item(PopupMenuItem::new(b.name).checked(b.id == board.id).on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.set_board(b, window, cx));
                        }))
                    })
                }
            });

        let (ports, port) = (s.ports.clone(), s.port.clone());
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
                        .fold(menu, |m, p| m.item(item(format!("{}  {}", p.name, p.description), p.name.clone())))
                        .separator()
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
                .child(
                    Button::new("build")
                        .small()
                        .icon(IconName::Hammer)
                        .label("Build")
                        .tooltip_with_action("Compile without uploading", &Build, None)
                        .on_click(cx.listener(|this, _, window, cx| this.start(Action::Build, window, cx))),
                )
                .child(
                    Button::new("upload")
                        .small()
                        .primary()
                        .icon(IconName::Upload)
                        .label("Upload")
                        .tooltip_with_action("Compile and run on the board", &Upload, None)
                        .on_click(cx.listener(|this, _, window, cx| this.start(Action::Upload, window, cx))),
                ),
        };

        let connect = Button::new("connect")
            .small()
            .icon(if connected { IconName::Unplug } else { IconName::Plug })
            .label(if connected { "Disconnect" } else { "Connect" })
            .disabled(uploading || simulating)
            .tooltip_with_action("Open or close the serial port", &ToggleConnection, None)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_connection(&ToggleConnection, window, cx)));

        // The bar drags the window, so controls must keep their own mouse presses.
        bar.child(
            h_flex()
                .flex_1()
                .justify_between()
                .pr_2()
                .child(h_flex().gap_2().child(project_menu).child(board_menu))
                .child(h_flex().gap_2().child(port_menu).child(connect).child(run)),
        )
    }

    fn render_project(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (files, editor) = if self.show_circuit {
            (self.render_palette(cx).into_any_element(), self.render_bench(cx).into_any_element())
        } else {
            (self.render_files(cx).into_any_element(), self.render_editor(cx))
        };
        let tabs = self.render_tabs(cx);
        let editor = v_flex().size_full().child(tabs).child(div().flex_1().min_h_0().child(editor));
        let bottom = self.render_bottom(cx);
        let board = self.render_board(cx);
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("columns")
                        .child(resizable_panel().size(px(210.)).size_range(px(150.)..px(420.)).child(files))
                        .child(
                            resizable_panel().child(
                                v_resizable("rows")
                                    .child(resizable_panel().child(editor))
                                    .child(resizable_panel().size(px(290.)).size_range(px(120.)..px(700.)).child(bottom)),
                            ),
                        )
                        .child(resizable_panel().size(px(350.)).size_range(px(300.)..px(520.)).child(board)),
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
                panel_header("Files", cx).child(
                    Button::new("new-file")
                        .ghost()
                        .xsmall()
                        .icon(IconName::FilePlus)
                        .tooltip_with_action("New file", &NewFile, None)
                        .on_click(cx.listener(|this, _, window, cx| this.new_file(&NewFile, window, cx))),
                ),
            )
            .child(div().flex_1().min_h_0().px_1().child(tree(&self.tree, move |ix, entry, selected, _, _| {
                let item = entry.item();
                let icon = match (entry.is_folder(), entry.is_expanded()) {
                    (true, true) => IconName::FolderOpen,
                    (true, false) => IconName::Folder,
                    _ if solder_core::project::is_source(item.id.as_ref().as_ref()) => IconName::FileCode,
                    _ => IconName::File,
                };
                let (weak, path, folder) = (weak.clone(), PathBuf::from(item.id.as_ref()), entry.is_folder());
                ListItem::new(ix)
                    .selected(selected)
                    .py_0p5()
                    .pl(px(8. + 14. * entry.depth() as f32))
                    .child(h_flex().gap_2().child(Icon::new(icon).small()).child(item.label.clone()))
                    .on_click(move |_, window, cx| {
                        if !folder {
                            let _ = weak.update(cx, |this, cx| this.open_file(&path, None, window, cx));
                        }
                    })
            })))
    }

    fn render_editor(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
        Editor::new(&active.editor).bordered(false).appearance(false).size_full().into_any_element()
    }

    fn render_tabs(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let circuit = h_flex()
            .id("circuit-tab")
            .h_full()
            .flex_none()
            .px_3()
            .gap_1p5()
            .border_r_1()
            .border_color(theme.border)
            .map(|d| if self.show_circuit {
                d.bg(theme.background).text_color(theme.foreground)
            } else {
                d.text_color(theme.muted_foreground).hover(|d| d.text_color(theme.foreground))
            })
            .child(Icon::new(IconName::Cable).small())
            .child("Circuit")
            .on_click(cx.listener(|this, _, window, cx| this.open_circuit(window, cx)));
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
            .child(circuit)
            .children(tabs)
    }

    fn render_status_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let problems = self.problems();
        let count = |s| problems.iter().filter(|p| p.severity == s).count();
        let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
        let theme = cx.theme();
        let s = &self.session;
        let (dot, link) = match s.link_state {
            LinkState::Open if s.simulation().is_some() => (theme.success, "Simulating".into()),
            LinkState::Open => (theme.success, format!("{} at {}", s.port_label(), s.baud)),
            LinkState::Opening => (theme.warning, format!("Opening {}", s.port_label())),
            LinkState::Closed => (theme.muted_foreground, "Not connected".into()),
        };
        let cursor = self.active_tab().filter(|_| !self.show_circuit).map(|t| {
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
            .children(cursor)
            .children(self.project.as_ref().map(|p| p.kind.label()))
    }
}

fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// The title row of a side panel.
fn panel_header(title: impl Into<SharedString>, cx: &Context<Workspace>) -> gpui::Div {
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
