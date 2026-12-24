//! The pinout panel: a drawing of the board that shows what the code does with each pin.

use super::*;
use crate::theme::pcb;
use gpui::Hsla;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::board::{Board, Pad};

const ROW: f32 = 23.;

impl Workspace {
    pub(super) fn render_board(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let board = self.board();
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(panel_header("Pins", cx).child(self.render_legend(cx)))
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
                            .child(self.render_labels(board.left, true, cx))
                            .child(draw_board(board, self, cx))
                            .child(self.render_labels(board.right, false, cx)),
                    )
                    .child(self.render_pin_details(cx)),
            )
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
    fn render_labels(&self, pads: &'static [Pad], left: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let chip = self.board().chip;
        let rows = pads.iter().enumerate().map(|(ix, pad)| {
            let row = h_flex()
                .id((if left { "left" } else { "right" }, ix))
                .h(px(ROW))
                .w_full()
                .px_1p5()
                .text_xs()
                .rounded(px(3.))
                .when(left, |d| d.justify_end());
            let Pad::Io(gpio) = *pad else { return row.into_any_element() };
            let used = self.facts.borrow().report.label(gpio);
            let (text, color) = match (&used, self.pin_color(gpio, cx)) {
                (Some(name), Some(color)) => (name.clone(), color),
                _ => {
                    let special = if chip.flash(gpio) {
                        "flash"
                    } else if chip.input_only(gpio) {
                        "input only"
                    } else if chip.strapping(gpio).is_some() {
                        "strapping"
                    } else {
                        ""
                    };
                    (special.to_string(), theme.muted_foreground.opacity(0.75))
                }
            };
            row.cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .when(self.selected_pin == Some(gpio), |d| d.bg(theme.list_active))
                .child(div().truncate().text_color(color).child(text))
                .on_click(cx.listener(move |this, _, _, cx| this.select_pin(gpio, cx)))
                .into_any_element()
        });
        v_flex().w(px(96.)).flex_none().pt(px(14.)).children(rows)
    }

    fn select_pin(&mut self, gpio: u8, cx: &mut Context<Self>) {
        self.selected_pin = if self.selected_pin == Some(gpio) { None } else { Some(gpio) };
        cx.notify();
    }

    fn render_pin_details(&self, cx: &mut Context<Self>) -> AnyElement {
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
                pins.iter().map(|g| format!("GPIO{g}")).collect()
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

        let caps = board.chip.capabilities(gpio).into_iter().map(|c| {
            div().px_1p5().py_0p5().rounded(px(3.)).bg(theme.muted).text_xs().child(c)
        });
        let issues = facts.report.issues.iter().filter(|i| i.gpio == gpio).map(|i| {
            let color = if i.severity == Severity::Error { theme.danger } else { theme.warning };
            div().text_xs().text_color(color).child(i.message.clone())
        });
        let flagged = facts.report.severity(gpio).is_some();
        let strapping = board.chip.strapping(gpio).filter(|_| !flagged);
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
                Some(name) => format!("GPIO{gpio}, {name}"),
                None => format!("GPIO{gpio}"),
            }))
            .child(h_flex().flex_wrap().gap_1().children(caps))
            .children(issues)
            .children(strapping.map(|s| div().text_xs().text_color(muted).child(format!("Strapping pin: {s}."))))
            .children(uses)
            .when(unused, |d| d.child(div().text_xs().text_color(muted).child("Not used in this project.")))
            .into_any_element()
    }
}

fn draw_board(board: &'static Board, workspace: &Workspace, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let pads = |pads: &'static [Pad], left: bool, cx: &mut Context<Workspace>| {
        let rows = pads.iter().enumerate().map(|(ix, pad)| {
            let (text, gpio) = match pad {
                Pad::Io(n) => (n.to_string(), Some(*n)),
                Pad::V3 => ("3V3".into(), None),
                Pad::V5 => ("5V".into(), None),
                Pad::Gnd => ("GND".into(), None),
                Pad::Reset => ("EN".into(), None),
            };
            let status = gpio.and_then(|g| workspace.pin_color(g, cx));
            let selected = gpio.is_some() && gpio == workspace.selected_pin;
            // A gold ring around a drilled hole; the hole fills when the pin is in use.
            let ring = div()
                .size(px(13.))
                .flex_none()
                .rounded_full()
                .border(px(3.))
                .border_color(if selected { pcb::silk() } else { pcb::gold() })
                .bg(status.unwrap_or(pcb::hole()));
            let label = mono()
                .text_size(px(10.5))
                .text_color(if gpio.is_some() { pcb::silk() } else { pcb::silk().opacity(0.6) })
                .child(text);
            let row = h_flex()
                .id((if left { "pad-left" } else { "pad-right" }, ix))
                .h(px(ROW))
                .gap_1()
                .map(|d| if left { d.child(ring).child(label) } else { d.justify_end().child(label).child(ring) });
            match gpio {
                Some(g) => row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.select_pin(g, cx))),
                None => row,
            }
        });
        v_flex().w(px(42.)).children(rows.collect::<Vec<_>>())
    };
    let usb = || div().w(px(30.)).h(px(16.)).rounded(px(3.)).bg(pcb::shield()).border_1().border_color(pcb::hole());
    let height = board.left.len().max(board.right.len()) as f32 * ROW;
    // The metal can that covers the chip, with the antenna at the end away from USB.
    let compact = height < 220.;
    let module = v_flex()
        .w(px(46.))
        .h(px(if compact { 58. } else { 104. }))
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .bg(pcb::shield())
        .text_color(pcb::hole())
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .child("ESP32")
        .children(board.chip.name().strip_prefix("ESP32-").map(|v| div().text_size(px(13.)).child(v)));
    let antenna = v_flex()
        .w(px(46.))
        .gap(px(3.))
        .children((0..3).map(|_| div().h(px(2.)).w_full().bg(pcb::gold().opacity(0.8))));
    let middle = v_flex().h(px(height)).flex_1().items_center().justify_between().map(|d| {
        if board.usb_on_top {
            d.child(usb().mt(px(-22.))).child(module).child(antenna)
        } else {
            d.child(v_flex().gap_2().child(antenna).child(module)).child(usb().mb(px(-22.)))
        }
    });
    h_flex()
        .w(px(142.))
        .flex_none()
        .items_start()
        .px(px(4.))
        .py(px(14.))
        .rounded(px(7.))
        .bg(pcb::mask())
        .border_1()
        .border_color(pcb::mask_edge())
        .child(pads(board.left, true, cx))
        .child(middle)
        .child(pads(board.right, false, cx))
}
