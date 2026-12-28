//! The Debug tab: call stack, tasks, values, watches and breakpoints.

use super::bottom::empty;
use super::*;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::debug::Frame;

impl Workspace {
    /// Says on a drawing that it stands still with the program.
    pub(super) fn render_standstill(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        self.debug.holds_simulation().then(|| {
            h_flex().absolute().top(px(10.)).left_0().w_full().justify_center().child(
                div().px_2().py_0p5().rounded(theme.radius).bg(theme.popover).border_1().border_color(theme.warning)
                    .text_xs().text_color(theme.warning).child("Paused with the program"))
        })
    }

    pub(super) fn debug_status(&self) -> &str {
        match self.debug.state {
            State::Off => "Not debugging",
            State::Preparing => "Preparing to debug",
            State::Starting => "Connecting the debugger",
            State::Running if self.debug.simulated => "Debugging, the simulation runs",
            State::Running => "Debugging, the program runs",
            State::Stopped => &self.debug.snapshot.reason,
            State::Ending => "Ending the debugger",
        }
    }

    pub(super) fn render_debug_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.debug.state;
        let halted = state == State::Stopped;
        let tool = |id: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon);
        let run = if state == State::Running {
            tool("debug-pause", IconName::Pause)
                .label("Pause")
                .tooltip_with_action("Halt the program where it is", &Pause, None)
                .on_click(cx.listener(|this, _, _, cx| this.step(Command::Pause, cx)))
        } else {
            tool("debug-run", IconName::Play)
                .label(if state == State::Off { "Debug" } else { "Continue" })
                .disabled(self.session.job.is_some() || !(halted || state == State::Off))
                .tooltip_with_action("Run to the next breakpoint", &Debug, None)
                .on_click(cx.listener(|this, _, window, cx| this.debug(&Debug, window, cx)))
        };
        h_flex()
            .gap_1()
            .child(run)
            .child(
                tool("step-over", IconName::RedoDot)
                    .disabled(!halted)
                    .tooltip_with_action("Step over: run this line", &StepOver, None)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Command::StepOver, cx))),
            )
            .child(
                tool("step-into", IconName::ArrowDownToDot)
                    .disabled(!halted)
                    .tooltip_with_action("Step into the function on this line", &StepInto, None)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Command::StepInto, cx))),
            )
            .child(
                tool("step-out", IconName::ArrowUpFromDot)
                    .disabled(!halted)
                    .tooltip_with_action("Step out: finish this function", &StepOut, None)
                    .on_click(cx.listener(|this, _, _, cx| this.step(Command::StepOut, cx))),
            )
            .child(
                tool("run-to-cursor", IconName::ListEnd)
                    .disabled(!halted)
                    .tooltip_with_action("Run to the line of the cursor", &RunToCursor, None)
                    .on_click(cx.listener(|this, _, window, cx| this.run_to_cursor(&RunToCursor, window, cx))),
            )
            .child(
                tool("debug-stop", IconName::Square)
                    .disabled(matches!(state, State::Off | State::Ending))
                    .tooltip_with_action("Stop debugging", &StopDebugging, None)
                    .on_click(cx.listener(|this, _, window, cx| this.stop_debugging(&StopDebugging, window, cx))),
            )
    }

    pub(super) fn render_debugger(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let marks = self.debug.marks.borrow().breakpoints.clone();
        if !self.debug.active() && marks.is_empty() && self.debug.watches.is_empty() && self.debug.pins == 0 && !self.debugs_simulation() {
            return empty("Click beside a line number to set a breakpoint, then press Debug. A right click there gives it a condition. The program stops there and shows its values. An ESP32-S3 or C3 needs only its USB cable; the classic ESP32 needs a debug probe. Without a board, choose Simulated ESP32 in the port menu.", cx);
        }
        let halted = self.debug.state == State::Stopped;
        let s = &self.debug.snapshot;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let title = |t: &'static str| div().px_3().pt_2().pb_1().text_xs().text_color(muted).child(t);
        let row = |id: (&'static str, usize), selected: bool| {
            h_flex()
                .id(id)
                .px_3()
                .py_0p5()
                .gap_2()
                .cursor_pointer()
                .when(selected, |d| d.bg(theme.list_active))
                .hover(|d| d.bg(theme.list_hover))
        };
        let value = |name: String, value: Result<String, String>| {
            h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .gap_2()
                .child(mono().flex_none().text_color(theme.info).child(name))
                .child(match value {
                    Ok(v) => mono().flex_1().min_w_0().child(v),
                    Err(e) => div().flex_1().min_w_0().text_color(muted).child(e),
                })
        };
        let place = |f: &Frame| match (&f.path, f.line) {
            (Some(p), Some(l)) => format!("{}:{}", p.file_name().unwrap_or_default().to_string_lossy(), l + 1),
            _ => String::new(),
        };

        let thread = s.thread;
        let stack = v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(title("Call stack"))
            .when(halted, |d| {
                d.children(s.frames.iter().enumerate().map(|(ix, f)| {
                    let level = f.level;
                    row(("frame", ix), f.level == s.frame)
                        .justify_between()
                        .child(mono().min_w_0().truncate().child(f.function.clone()))
                        .child(div().flex_none().text_xs().text_color(muted).child(place(f)))
                        .on_click(cx.listener(move |this, _, _, _| this.select_frame(thread, level)))
                }))
                .child(title("Tasks"))
                .children(s.threads.iter().enumerate().map(|(ix, t)| {
                    let id = t.id;
                    row(("thread", ix), t.id == s.thread)
                        .justify_between()
                        .child(div().min_w_0().truncate().child(t.name.clone()))
                        .child(mono().flex_none().text_xs().text_color(muted).child(t.function.clone()))
                        .on_click(cx.listener(move |this, _, _, _| this.select_frame(id, 0)))
                }))
            });

        let locals = v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(title("Values in this function"))
            .when(halted && s.locals.is_empty(), |d| d.child(div().px_3().text_color(muted).child("None")))
            .when(halted, |d| {
                d.children(s.values().into_iter().enumerate().map(|(ix, v)| {
                    let (path, open) = (v.path.to_string(), v.path.to_string());
                    let now = v.value.to_string();
                    let arrow = if v.open { IconName::ChevronDown } else { IconName::ChevronRight };
                    h_flex()
                        .id(("value", ix))
                        .group("value")
                        .pr_3()
                        .pl(px(12. + 14. * v.depth as f32))
                        .py_0p5()
                        .gap_1()
                        .items_start()
                        .when(v.more, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(theme.list_hover))
                                .child(gpui_component::Icon::new(arrow).size(px(14.)).mt(px(3.)).text_color(muted))
                                .on_click(cx.listener(move |this, _, _, _| this.flip_value(&open)))
                        })
                        .when(!v.more, |d| d.child(div().flex_none().w(px(14.))))
                        .child(value(v.name.into(), Ok(v.value.into())))
                        .when(!v.more && !v.path.is_empty(), |d| {
                            d.child(div().flex_none().invisible().group_hover("value", |d| d.visible()).child(
                                Button::new(("change-value", ix)).ghost().xsmall().icon(IconName::Pencil).tooltip("Give it another value")
                                    .on_click(cx.listener(move |this, _, window, cx| this.change_value(path.clone(), now.clone(), window, cx)))))
                        })
                }))
            });

        let watches = v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(title("Watches"))
            .children(self.debug.watches.iter().enumerate().map(|(ix, w)| {
                let known = s.watches.iter().find(|(n, _)| n == w).filter(|_| halted);
                h_flex()
                    .px_3()
                    .py_0p5()
                    .gap_2()
                    .child(value(w.clone(), known.map_or(Err("Read at the next stop".into()), |(_, v)| v.clone())))
                    .child(
                        Button::new(("remove-watch", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_watch(ix, cx))),
                    )
            }))
            .child(div().px_3().py_1().child(Input::new(&self.debug.watch_input).small()))
            .child(title("Breakpoints"))
            .children(marks.into_iter().enumerate().map(|(ix, m)| {
                let file = m.at.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let (at, gone, ruled) = (m.at.clone(), m.at.clone(), m.at.clone());
                let color = if m.refused.is_some() { muted } else if m.at.rule.say.is_empty() { theme.danger } else { theme.info };
                let said = m.refused.unwrap_or_else(|| m.at.rule.to_string());
                row(("breakpoint", ix), false)
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(color))
                    .child(div().flex_none().child(format!("{file}:{}", m.at.line + 1)))
                    .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(said))
                    .child(
                        Button::new(("rule-breakpoint", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Pencil)
                            .tooltip("A condition, a count or a text to write")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.ask_rule(ruled.path.clone(), ruled.line, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("remove-breakpoint", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.flip_breakpoint(gone.path.clone(), gone.line, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.show_breakpoint(&at, window, cx)))
            }))
            .when(if self.debug.active() { self.debug.simulated } else { self.debugs_simulation() }, |d| {
                d.child(title("Stop when the sketch changes a pin"))
                    .child(h_flex().px_3().gap_1().flex_wrap().children(solder_core::debug::pin_list(self.debug.pins).into_iter().map(|p| {
                        Button::new(("watched-pin", p as usize)).outline().xsmall().label(self.board().pin(p)).icon(IconName::X).tooltip("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| this.set_pins(this.debug.pins & !(1 << p), cx)))
                    })))
                    .child(div().px_3().py_1().child(Input::new(&self.debug.pin_input).small()))
            });

        let status = h_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_4()
            .border_b_1()
            .border_color(theme.border)
            .child(self.debug_status().to_string())
            .when(self.debugs_older_code(), |d| {
                d.child(div().text_color(theme.warning).child("The code has changed. Stop and debug again so that lines match."))
            });
        let column = |c: gpui::AnyElement| div().flex_1().min_w_0().h_full().border_r_1().border_color(theme.border).child(c);
        v_flex()
            .size_full()
            .child(status)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(column(stack.into_any_element()))
                    .child(column(locals.into_any_element()))
                    .child(column(watches.into_any_element())),
            )
            .into_any_element()
    }
}
