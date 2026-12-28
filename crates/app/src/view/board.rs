//! The pinout panel: a drawing of the board that shows what the code does with each pin.

use super::*;
use crate::live::{Age, ORIGINS, Origin};
use crate::scope::hertz;
use crate::theme::{self, pcb};
use gpui::Hsla;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::board::{Board, Pad, Shape};
use solder_core::clock::Instant;
use solder_core::live::{Pin, Pins};
use solder_core::scope::Point;

const ROW: f32 = 23.;

/// The live pins as one drawing shows them.
struct Live {
    pins: Pins,
    /// Volts of a high pin.
    full: f64,
    /// How much of the colour is left; stale values keep a trace.
    strength: f32,
    stale: bool,
    blinks: Vec<u8>,
}

impl Live {
    fn color(&self, gpio: u8) -> Option<Hsla> {
        let p = self.pins.get(&gpio).filter(|_| !self.stale)?;
        // Between the levels, as with PWM, the colour is between them too.
        let share = match (p.pwm, p.volts) {
            (Some((duty, _)), _) => duty as f32,
            (None, Some(v)) => (v / self.full) as f32,
            (None, None) => p.high as u8 as f32,
        };
        Some(theme::level(share).opacity(0.25 + 0.75 * self.strength))
    }
}

/// The shortest text that tells the state of a pin.
fn brief(p: &Pin) -> String {
    match (p.pwm, p.volts) {
        (Some((duty, _)), _) => format!("{:.0}%", duty * 100.),
        (None, Some(v)) => format!("{v:.1}V"),
        (None, None) => if p.high { "high" } else { "low" }.into(),
    }
}

fn in_full(p: &Pin) -> String {
    let mut parts = vec![if p.between && p.pwm.is_none() { "Between low and high" } else if p.high { "High" } else { "Low" }.to_string()];
    parts.extend(p.volts.map(|v| format!("{v:.2} V")));
    parts.extend(p.pwm.map(|(duty, hz)| format!("PWM {:.0}% at {}", duty * 100., hertz(hz))));
    parts.extend(p.driven.map(|d| if d { "driven by the board" } else { "not driven by the board" }.to_string()));
    parts.join(", ")
}

impl Workspace {
    pub(super) fn render_board(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let board = self.board();
        let live = self.live_pins();
        // Both rows of an Arduino board end at the same edge, so the shorter one starts lower.
        let gap = if board.shape == Shape::Shield { board.right.len().saturating_sub(board.left.len()) } else { 0 };
        let left: Vec<Option<Pad>> = vec![None; gap].into_iter().chain(board.left.iter().map(|p| Some(*p))).collect();
        let right: Vec<Option<Pad>> = board.right.iter().map(|p| Some(*p)).collect();
        if self.plugged.open {
            return self.render_plugged(cx).into_any_element();
        }
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(panel_header("Pins", cx).child(self.render_legend(cx)))
            .when(!DEMO, |d| d.child(self.render_plugged_row(cx)))
            .child(self.render_live(live.is_some(), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        h_flex()
                            .items_start()
                            .justify_center()
                            .px_2()
                            .py_4()
                            .child(self.render_labels(&left, true, live.as_ref(), cx))
                            .child(draw_board(board, &left, &right, false, self, live.as_ref(), cx))
                            .child(self.render_labels(&right, false, live.as_ref(), cx)),
                    )
                    .when(!board.tail.is_empty(), |d| {
                        // The double row at the end of a Mega or Due, turned like the rest.
                        let side = |n: usize| board.tail.iter().skip(n).step_by(2).map(|p| Some(*p)).collect::<Vec<_>>();
                        let (left, right) = (side(0), side(1));
                        d.child(
                            h_flex()
                                .items_start()
                                .justify_center()
                                .px_2()
                                .pb_4()
                                .child(self.render_labels(&left, true, live.as_ref(), cx))
                                .child(draw_board(board, &left, &right, true, self, live.as_ref(), cx))
                                .child(self.render_labels(&right, false, live.as_ref(), cx)),
                        )
                    })
                    .child(self.render_pin_details(live.as_ref(), cx)),
            )
            .into_any_element()
    }

    fn live_pins(&self) -> Option<Live> {
        let now = Instant::now();
        let (origin, pins, age) = self.live.shown(now)?;
        let strength = match age { Age::Fresh => 1., Age::Fading(left) => left, Age::Stale => 0. };
        let blinks = pins.keys().copied().filter(|g| self.live.blinks(origin, *g, now)).collect();
        Some(Live { pins: pins.clone(), full: self.board().chip.volts(), strength, stale: age == Age::Stale, blinks })
    }

    /// Which source the live levels come from, how old they are, and what to do without one.
    fn render_live(&self, any: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = self.live.shown(Instant::now());
        let choice = self.live.choice;
        let source = choice.or(shown.map(|s| s.0));
        let theme = cx.theme();
        let (text, color): (SharedString, Hsla) = match (shown.map(|s| s.2), source) {
            (Some(_), Some(crate::live::Origin::Simulation)) if self.rewind.back.is_some() => (format!("as they were at {:.2} s", self.rewind.back.unwrap_or(0.)).into(), theme.primary),
            (Some(_), Some(o)) if self.live.stands(o) => ("paused with the program".into(), theme.warning),
            (Some(Age::Fresh), _) => ("now".into(), theme.success),
            (Some(Age::Fading(_)), _) => ("no new reports".into(), theme.warning),
            (Some(Age::Stale), Some(Origin::Instrument)) => ("stale: from the last capture".into(), theme.muted_foreground),
            (Some(Age::Stale), _) => ("stale: reports stopped".into(), theme.muted_foreground),
            _ if DEMO => ("start the simulation".into(), theme.muted_foreground),
            (None, Some(Origin::Simulation)) => ("start the simulation".into(), theme.muted_foreground),
            (None, Some(Origin::Robot)) => ("add to sketch, upload, connect".into(), theme.muted_foreground),
            (None, Some(Origin::Instrument)) => ("capture in Scope first".into(), theme.muted_foreground),
            (None, None) => ("simulate, or use this menu".into(), theme.muted_foreground),
        };
        let weak = cx.weak_entity();
        let menu = Button::new("live-source").ghost().xsmall().icon(IconName::Activity).dropdown_caret(true)
            .label(source.map_or("Live pins: off".to_string(), |o| format!("Live: {}", o.label())))
            .tooltip("Where the levels on the board come from")
            .dropdown_menu(move |menu, _, cx| {
                let (has_helper, missing) = weak.read_with(cx, |this, cx| this.has_helper(cx)).unwrap_or_default();
                let pick = |label: String, to: Option<Origin>| {
                    let weak = weak.clone();
                    PopupMenuItem::new(label).checked(choice == to).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.live.choice = to;
                            cx.notify();
                        });
                    })
                };
                let helper = |label: &'static str, add: bool| {
                    let weak = weak.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.offer_helper(add, window, cx));
                    })
                };
                ORIGINS.iter().fold(menu.item(pick("Automatic".into(), None)), |m, o| {
                    m.item(pick(format!("From the {}", o.label()), Some(*o)))
                })
                .separator()
                .map(|m| if has_helper { m.item(helper("Remove live pins from the sketch…", false)) } else { m.item(helper("Add live pins to the sketch…", true)) })
                .when(missing, |m| {
                    let weak = weak.clone();
                    m.item(PopupMenuItem::new("Put SolderPins.h back").on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.restore_helper_file(window, cx));
                    }))
                })
            });
        let key = |c: Hsla, text: &'static str| h_flex().gap_1().child(div().size(px(7.)).rounded_full().bg(c)).child(text);
        h_flex()
            .flex_none()
            .h(px(28.))
            .pl_1()
            .pr_3()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .map(|d| if DEMO { d.pl_3().child("Live pins:") } else { d.child(menu) })
            .child(div().flex_1().min_w_0().truncate().text_color(color).child(text))
            .when(any, |d| d.child(key(theme::level(1.), "high")).child(key(theme::level(0.), "low")))
    }

    fn render_legend(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let key = |color: Hsla, text: &'static str| {
            h_flex().gap_1().child(div().size(px(7.)).rounded_full().bg(color)).child(text)
        };
        h_flex()
            .gap_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(key(theme.success, "in use"))
            .child(key(theme.warning, "check"))
            .child(key(theme.danger, "won't work"))
    }

    /// Green when used without problems, amber or red when the checker objects.
    fn pin_color(&self, gpio: u8, cx: &Context<Self>) -> Option<Hsla> {
        let facts = self.facts.borrow();
        match facts.report.severity(gpio) {
            Some(Severity::Error) => Some(cx.theme().danger),
            Some(Severity::Warning) => Some(cx.theme().warning),
            None => facts.report.uses.iter().any(|u| u.gpio == gpio).then_some(cx.theme().success),
        }
    }

    /// The column beside the board: what the code calls each pin, else what the pin can do.
    fn render_labels(&self, pads: &[Option<Pad>], left: bool, live: Option<&Live>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let board = self.board();
        let rows = pads.iter().enumerate().map(|(ix, pad)| {
            let row = h_flex()
                .id((if left { "left" } else { "right" }, ix + pads.len() * 100))
                .h(px(ROW))
                .w_full()
                .px_1p5()
                .text_xs()
                .rounded(px(3.))
                .when(left, |d| d.justify_end());
            let Some(Pad::Io(gpio)) = *pad else { return row.into_any_element() };
            let used = self.facts.borrow().report.label(gpio);
            let (text, color) = match (&used, self.pin_color(gpio, cx)) {
                (Some(name), Some(color)) => (name.clone(), color),
                _ => {
                    let special = if board.flash(gpio) {
                        "flash"
                    } else if board.input_only(gpio) {
                        "input only"
                    } else if board.strapping(gpio).is_some() {
                        "strapping"
                    } else {
                        ""
                    };
                    (special.to_string(), theme.muted_foreground.opacity(0.75))
                }
            };
            // Pins that nothing uses would only add zeros and noise. Their colour stays.
            let value = live.and_then(|l| Some((l.pins.get(&gpio)?, l)))
                .filter(|(p, _)| used.is_some() || p.driven == Some(true) || p.volts.is_some_and(|v| v > 0.05))
                .map(|(p, l)| {
                    let strength = if l.stale { 0.4 } else { 0.4 + 0.6 * l.strength };
                    mono().flex_none().text_size(px(9.)).line_height(px(10.)).text_color(theme.foreground.opacity(strength)).child(brief(p))
                });
            let probe = self.scope.probe_at(|p| *p == Point::Level(gpio))
                .map(|c| div().flex_none().size(px(8.)).rounded(px(2.)).bg(theme::probe(c, cx)).into_any_element());
            // Under the name, because beside it neither would fit.
            let name = v_flex().min_w_0().when(left, |d| d.items_end())
                .child(div().max_w_full().truncate().when(value.is_some(), |d| d.text_size(px(11.)).line_height(px(12.))).text_color(color).child(text))
                .children(value)
                .into_any_element();
            let mut cells: Vec<AnyElement> = [name].into_iter().chain(probe).collect();
            if !left {
                cells.reverse();
            }
            row.cursor_pointer()
                .gap_1p5()
                .hover(|d| d.bg(theme.list_hover))
                .when(self.selected_pin == Some(gpio), |d| d.bg(theme.list_active))
                .children(cells)
                .on_click(cx.listener(move |this, _, window, cx| this.select_pin(gpio, window, cx)))
                .into_any_element()
        });
        v_flex().w(px(96.)).flex_none().pt(px(14.)).children(rows.collect::<Vec<_>>())
    }

    fn select_pin(&mut self, gpio: u8, window: &mut Window, cx: &mut Context<Self>) {
        if self.scope.probing {
            return self.toggle_probe(Point::Level(gpio), window, cx);
        }
        self.selected_pin = if self.selected_pin == Some(gpio) { None } else { Some(gpio) };
        cx.notify();
    }

    fn render_pin_details(&self, live: Option<&Live>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let board = self.board();
        let block = v_flex().mx_3().mb_4().pt_3().gap_2().border_t_1().border_color(theme.border);
        let facts = self.facts.borrow();

        let Some(gpio) = self.selected_pin else {
            let hidden: Vec<String> = {
                let mut pins: Vec<u8> = facts.report.uses.iter().map(|u| u.gpio).filter(|g| !board.has_pad(*g)).collect();
                pins.sort();
                pins.dedup();
                pins.iter().map(|g| board.pin(*g)).collect()
            };
            return block
                .text_xs()
                .text_color(muted)
                .when(!hidden.is_empty(), |d| {
                    d.child(format!("Your code also uses {}, which this board does not bring out to a pad.", hidden.join(", ")))
                })
                .child("Select a pin to see what it can do and where your code uses it.")
                .into_any_element();
        };

        let caps = board.capabilities(gpio).into_iter().map(|c| {
            div().px_1p5().py_0p5().rounded(px(3.)).bg(theme.muted).text_xs().child(c)
        });
        let issues = facts.report.issues.iter().filter(|i| i.gpio == gpio).map(|i| {
            let color = if i.severity == Severity::Error { theme.danger } else { theme.warning };
            div().text_xs().text_color(color).child(i.message.clone())
        });
        let flagged = facts.report.severity(gpio).is_some();
        let strapping = board.strapping(gpio).filter(|_| !flagged);
        let uses = facts.report.uses.iter().filter(|u| u.gpio == gpio).enumerate().map(|(ix, u)| {
            let span = u.span.clone();
            let file = span.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            h_flex()
                .id(("use", ix))
                .gap_2()
                .text_xs()
                .cursor_pointer()
                .hover(|d| d.text_color(theme.link))
                .child(div().w(px(104.)).flex_none().text_color(muted).child(u.role.label()))
                .child(mono().child(format!("{file}:{}", span.line + 1)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_file(&span.path, Some((span.line, span.start)), window, cx);
                }))
        });
        let unused = !facts.report.uses.iter().any(|u| u.gpio == gpio);
        block
            .child(div().font_weight(FontWeight::SEMIBOLD).child(match facts.report.uses.iter().find_map(|u| {
                (u.gpio == gpio).then_some(u.name.as_ref()).flatten()
            }) {
                Some(name) => format!("{}, {name}", board.pin(gpio)),
                None => board.pin(gpio),
            }))
            .children(live.and_then(|l| Some((l.pins.get(&gpio)?, l.stale))).map(|(p, stale)| {
                mono().text_xs().when(stale, |d| d.text_color(muted)).child(if stale { format!("{} (stale)", in_full(p)) } else { in_full(p) })
            }))
            .child(h_flex().flex_wrap().gap_1().children(caps))
            .children(issues)
            .children(strapping.map(|s| div().text_xs().text_color(muted).child(format!("Strapping pin: {s}."))))
            .children(uses)
            .when(unused, |d| d.child(div().text_xs().text_color(muted).child("Not used in this project.")))
            .into_any_element()
    }
}

/// The rows of pads with the board between them. `tail` leaves out what is in the middle.
fn draw_board(board: &'static Board, left: &[Option<Pad>], right: &[Option<Pad>], tail: bool, workspace: &Workspace, live: Option<&Live>, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let wide = if board.is_arduino() { 7. } else { 0. };
    let pads = |pads: &[Option<Pad>], left: bool, cx: &mut Context<Workspace>| {
        let rows = pads.iter().enumerate().map(|(ix, pad)| {
            let Some(pad) = *pad else { return div().id(("no-pad", ix)).h(px(ROW)) };
            let text = board.pad_mark(pad);
            let gpio = if let Pad::Io(n) = pad { Some(n) } else { None };
            // The label keeps the checker's colour, so the hole is free to show the level.
            let status = match live {
                Some(l) => gpio.and_then(|g| l.color(g)),
                None => gpio.and_then(|g| workspace.pin_color(g, cx)),
            };
            let blinks = gpio.zip(live).is_some_and(|(g, l)| l.blinks.contains(&g));
            let selected = gpio.is_some() && gpio == workspace.selected_pin;
            // A gold ring around a drilled hole; the hole fills when the pin is in use.
            let ring = div()
                .size(px(13.))
                .flex_none()
                .rounded_full()
                .border(px(3.))
                .border_color(if selected || blinks { pcb::silk() } else { pcb::gold() })
                .bg(status.unwrap_or(pcb::hole()));
            let label = mono()
                .text_size(px(10.5))
                .text_color(if gpio.is_some() { pcb::silk() } else { pcb::silk().opacity(0.6) })
                .child(text);
            let row = h_flex()
                .id((if left { "pad-left" } else { "pad-right" }, ix + pads.len() * 100))
                .h(px(ROW))
                .gap_1()
                .map(|d| if left { d.child(ring).child(label) } else { d.justify_end().child(label).child(ring) });
            match gpio {
                Some(g) => row.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.select_pin(g, window, cx))),
                None => row,
            }
        });
        v_flex().flex_none().w(px(42. + wide)).children(rows.collect::<Vec<_>>())
    };
    let usb = || div().w(px(30.)).h(px(16.)).rounded(px(3.)).bg(pcb::shield()).border_1().border_color(pcb::hole());
    let height = left.len().max(right.len()) as f32 * ROW;
    // The metal can that covers the chip, with the antenna at the end away from USB.
    let compact = height < 220.;
    let (name, more) = match (board.chip.name(), board.chip.is_esp()) {
        (n, true) => ("ESP32", n.strip_prefix("ESP32-").unwrap_or_default()),
        (n, _) if n.len() > 7 => n.split_at(6),
        (n, _) => (n, ""),
    };
    let module = v_flex()
        .w(px(46.))
        .h(px(if compact { 58. } else { 104. }))
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .map(|d| if board.chip.is_esp() { d.bg(pcb::shield()).text_color(pcb::hole()) } else { d.bg(pcb::hole()).text_color(pcb::silk()) })
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .child(name)
        .when(!more.is_empty(), |d| d.child(div().text_size(px(if board.chip.is_esp() { 13. } else { 10. })).child(more)));
    let antenna = v_flex()
        .w(px(46.))
        .gap(px(3.))
        .children((0..3).map(|_| div().h(px(2.)).w_full().bg(pcb::gold().opacity(0.8))));
    let middle = v_flex().h(px(height)).flex_1().items_center().justify_between().map(|d| {
        if tail {
            d
        } else if board.usb_on_top {
            d.child(usb().mt(px(-22.))).child(module).map(|d| if board.chip.is_esp() { d.child(antenna) } else { d.child(div()) })
        } else {
            // The ESP32-CAM has none.
            d.child(v_flex().gap_2().child(antenna).child(module)).when(!board.has_camera(), |d| d.child(usb().mb(px(-22.))))
        }
    });
    h_flex()
        .w(px(142. + 2. * wide))
        .flex_none()
        .items_start()
        .px(px(4.))
        .py(px(14.))
        .rounded(px(7.))
        .bg(pcb::mask())
        .border_1()
        .border_color(pcb::mask_edge())
        .child(pads(left, true, cx))
        .child(middle)
        .child(pads(right, false, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_shows_only_what_its_source_knows() {
        let p = Pin { high: true, ..Pin::default() };
        assert_eq!((brief(&p), in_full(&p)), ("high".into(), "High".into()));
        let p = Pin { between: true, volts: Some(1.65), ..Pin::default() };
        assert_eq!((brief(&p), in_full(&p)), ("1.6V".into(), "Between low and high, 1.65 V".into()));
        let p = Pin { high: true, pwm: Some((0.25, 5000.)), driven: Some(true), ..Pin::default() };
        assert_eq!((brief(&p), in_full(&p)), ("25%".into(), "High, PWM 25% at 5 kHz, driven by the board".into()));
    }

    #[test]
    fn stale_levels_lose_their_colour() {
        let live = |stale| Live { pins: Pins::from([(4, Pin::default())]), full: 3.3, strength: 0., stale, blinks: Vec::new() };
        assert!(live(false).color(4).is_some() && live(true).color(4).is_none());
        assert!(live(false).color(5).is_none(), "a pin nobody measures has no level");
    }
}
