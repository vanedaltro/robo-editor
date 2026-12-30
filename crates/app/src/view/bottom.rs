//! Problems, build output, serial monitor and plotter tabs.

use super::*;
use crate::log::{Log, Tone};
use gpui::{Hsla, list};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::serial::BAUD_RATES;

impl Workspace {
    pub(super) fn render_bottom(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let problems = self.problems();
        let content = match self.bottom {
            BottomTab::Problems => self.render_problems(&problems, cx).into_any_element(),
            BottomTab::Output => self.render_output(cx).into_any_element(),
            BottomTab::Monitor => self.render_monitor(cx).into_any_element(),
            BottomTab::Plotter => self.render_plotter(cx).into_any_element(),
            BottomTab::Scope => self.render_scope(cx).into_any_element(),
            BottomTab::Tests => self.render_trials(cx).into_any_element(),
            BottomTab::History => self.render_history(cx),
            BottomTab::Debug => self.render_debugger(cx).into_any_element(),
        };
        let count = if problems.is_empty() { String::new() } else { format!(" ({})", problems.len()) };
        let tabs = [
            (BottomTab::Problems, format!("Problems{count}")),
            (BottomTab::Output, "Output".into()),
            (BottomTab::Monitor, "Monitor".into()),
            (BottomTab::Plotter, "Plotter".into()),
            (BottomTab::Scope, "Scope".into()),
            (BottomTab::Tests, "Tests".into()),
            (BottomTab::History, "History".into()),
            (BottomTab::Debug, "Debug".into()),
        ];
        let tabs = tabs.into_iter().filter(|t| !DEMO || !matches!(t.0, BottomTab::Output | BottomTab::History | BottomTab::Debug));
        let tools = self.render_tools(cx);
        let time = self.render_time_bar(cx);
        let theme = cx.theme();
        v_flex()
            .size_full()
            .children(time)
            .child(
                h_flex()
                    .h(px(34.))
                    .flex_none()
                    .justify_between()
                    .pr_2()
                    .bg(theme.tab_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(h_flex().h_full().children(tabs.enumerate().map(|(ix, (tab, label))| {
                        let selected = self.bottom == tab;
                        h_flex()
                            .id(("bottom", ix))
                            .h_full()
                            .px_3()
                            .cursor_pointer()
                            .border_b_2()
                            .border_color(if selected { theme.primary } else { gpui::transparent_black() })
                            .text_color(if selected { theme.foreground } else { theme.muted_foreground })
                            .hover(|d| d.text_color(theme.foreground))
                            .child(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if tab == BottomTab::History {
                                    return this.show_history(window, cx);
                                }
                                this.bottom = tab;
                                this.refresh_scope(cx);
                                cx.notify();
                            }))
                    })))
                    .child(tools),
            )
            .child(div().flex_1().min_h_0().child(content))
    }

    /// Buttons that belong to the visible tab.
    fn render_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.session;
        let row = h_flex().gap_1();
        let tool = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new(id).ghost().xsmall().icon(icon).tooltip(tip)
        };
        let pause = Button::new("pause")
            .ghost()
            .xsmall()
            .icon(if s.paused { IconName::Play } else { IconName::Pause })
            .label(if s.paused { "Resume" } else { "Pause" })
            .disabled(s.link.is_none())
            .on_click(cx.listener(|this, _, _, cx| {
                this.session.paused = !this.session.paused;
                cx.notify();
            }));
        match self.bottom {
            BottomTab::Problems | BottomTab::History => row,
            BottomTab::Output => row.child(
                tool("copy-output", IconName::Copy, "Copy output")
                    .on_click(cx.listener(|this, _, window, cx| this.copy_log(false, window, cx))),
            ),
            BottomTab::Monitor => {
                let (weak, baud) = (cx.weak_entity(), s.baud);
                row.when(!DEMO, |d| d.child(
                    Button::new("baud").ghost().xsmall().label(format!("{baud} baud")).dropdown_caret(true).dropdown_menu(
                        move |menu, _, _| {
                            BAUD_RATES.iter().fold(menu, |menu, rate| {
                                let weak = weak.clone();
                                menu.item(PopupMenuItem::new(rate.to_string()).checked(*rate == baud).on_click(
                                    move |_, window, cx| {
                                        let _ = weak.update(cx, |this, cx| this.set_baud(*rate, window, cx));
                                    },
                                ))
                            })
                        },
                    ),
                ))
                .child(pause)
                .child(
                    tool("reset", IconName::RotateCcw, "Restart the board").disabled(s.link.is_none() || self.debug.active() && !self.debug.simulated).on_click(
                        cx.listener(|this, _, _, _| {
                            if let Some(l) = &this.session.link {
                                l.reset();
                            }
                        }),
                    ),
                )
                .child(
                    tool("copy-monitor", IconName::Copy, "Copy everything")
                        .on_click(cx.listener(|this, _, window, cx| this.copy_log(true, window, cx))),
                )
                .child(tool("clear-monitor", IconName::Eraser, "Clear").on_click(cx.listener(|this, _, _, cx| {
                    this.session.monitor.clear();
                    cx.notify();
                })))
            }
            BottomTab::Tests => row.child(self.render_trial_tools(cx)),
            BottomTab::Debug => row.child(self.render_debug_buttons(cx)),
            BottomTab::Scope => row.child(self.render_scope_tools(cx)),
            BottomTab::Plotter => row
                .child(self.render_reality_tools(cx))
                .child(pause)
                .child(
                    tool("export", IconName::Download, "Export as CSV")
                        .disabled(s.telemetry.channels.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.export_csv(window, cx))),
                )
                .child(tool("clear-plot", IconName::Eraser, "Clear").on_click(cx.listener(|this, _, _, cx| {
                    this.session.telemetry.clear();
                    cx.notify();
                }))),
        }
    }

    fn render_problems(&self, problems: &[Problem], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        if problems.is_empty() {
            return empty(if DEMO {
                "No problems. Solder checks your pins and circuit as you work, and the code when you simulate."
            } else {
                "No problems. Solder checks your pins and circuit as you work and lists mistakes in the code while you type and after a build."
            }, cx);
        }
        v_flex()
            .size_full()
            .py_1()
            .overflow_y_scrollbar()
            .children(problems.iter().enumerate().map(|(ix, p)| {
                let (icon, color) = match p.severity {
                    Severity::Error => (IconName::CircleX, theme.danger),
                    Severity::Warning => (IconName::TriangleAlert, theme.warning),
                };
                let file = p.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let (path, at, part, about) = (p.path.clone(), (p.line, p.column), p.part, p.clone());
                let place = match part {
                    Some(id) => self.bench.circuit.part(id).map_or("", |p| p.kind.spec().name).to_string(),
                    None => format!("{file}:{}", p.line + 1),
                };
                h_flex()
                    .id(("problem", ix))
                    .items_start()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(Icon::new(icon).small().mt(px(2.)).text_color(color))
                    .child(div().flex_1().min_w_0().child(p.message.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{}, {place}", p.source)),
                    )
                    .when(!DEMO, |d| d.child(Button::new(("ask-problem", ix)).ghost().xsmall().icon(IconName::Bot).tooltip("Ask the assistant about this").on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask_about(&about, window, cx);
                        }))))
                    .on_click(cx.listener(move |this, _, window, cx| match part {
                        Some(id) => this.show_part(id, window, cx),
                        None => this.open_file(&path, Some(at), window, cx),
                    }))
            }))
            .into_any_element()
    }

    fn render_output(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if self.session.output.lines.is_empty() {
            return empty("Build or upload to see what the tools report.", cx);
        }
        render_log(&self.session.output, |this| &this.session.output, cx)
    }

    fn render_monitor(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.session;
        let log = if s.monitor.lines.is_empty() {
            empty(if DEMO { "Simulate to see what your code prints." } else { "Connect to a board, or simulate, to see what your code prints." }, cx)
        } else {
            render_log(&s.monitor, |this| &this.session.monitor, cx)
        };
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(log))
            .child(
                h_flex()
                    .flex_none()
                    .p_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().child(Input::new(&s.input).small().disabled(s.link.is_none())))
                    .child(Button::new("send").small().label("Send").disabled(s.link.is_none()).on_click(cx.listener(
                        |this, _, window, cx| {
                            let input = this.session.input.clone();
                            let text = input.read(cx).value();
                            if this.send_line(&text, cx) {
                                input.update(cx, |i, cx| i.set_value("", window, cx));
                            }
                        },
                    ))),
            )
    }
}

pub(super) fn empty(text: &'static str, cx: &Context<Workspace>) -> AnyElement {
    div().p_4().max_w(px(520.)).text_color(cx.theme().muted_foreground).child(text).into_any_element()
}

pub(super) fn render_log(log: &Log, get: fn(&Workspace) -> &Log, cx: &mut Context<Workspace>) -> AnyElement {
    let row = cx.processor(move |this: &mut Workspace, ix: usize, _, cx| {
        let theme = cx.theme();
        let Some((text, tone)) = get(this).lines.get(ix).cloned() else { return div().into_any_element() };
        let color: Hsla = match tone {
            Tone::Plain => theme.foreground,
            Tone::Command | Tone::Sent => theme.info,
            Tone::Success => theme.success,
            Tone::Warning => theme.warning,
            Tone::Error => theme.danger,
            Tone::Hint => theme.muted_foreground,
        };
        let line = div().px_3().text_color(color);
        if tone == Tone::Hint {
            line.py_1().max_w(px(760.)).child(text).into_any_element()
        } else {
            line.font_family(MONO).text_size(px(12.)).line_height(px(18.)).child(text).into_any_element()
        }
    });
    div()
        .size_full()
        .py_1()
        .vertical_scrollbar(&log.list)
        .child(list(log.list.clone(), row).size_full())
        .into_any_element()
}
