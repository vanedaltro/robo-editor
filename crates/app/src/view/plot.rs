//! The live plot, with tuning sliders beside it.

use super::bottom::empty;
use super::*;
use crate::theme;
use gpui::{Bounds, Hsla, PathBuilder, Pixels, TextAlign, TextRun, canvas, fill, font, point, size};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::slider::Slider;
use solder_core::telemetry::ticks;

/// Seconds of history on screen.
const WINDOW: f64 = 10.;

impl Workspace {
    pub(super) fn render_plotter(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let plot = if self.session.telemetry.channels.is_empty() {
            empty(
                if DEMO {
                    "Print lines such as speed:12.5,target:20 and each name becomes a curve. Simulate the motor template to see some."
                } else {
                    "Print lines such as speed:12.5,target:20 and each name becomes a curve. No board at hand? Choose Simulated motor from the port menu, then connect."
                },
                cx,
            )
        } else {
            v_flex()
                .relative()
                .size_full()
                .child(self.render_channels(cx))
                .child(self.render_plot(cx))
                .children(self.render_standstill(cx))
                .into_any_element()
        };
        h_flex()
            .size_full()
            .items_start()
            .child(div().flex_1().min_w_0().h_full().child(plot))
            .child(self.render_knobs(cx))
    }

    fn render_channels(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        h_flex().flex_none().flex_wrap().px_3().pt_2().gap_1().children(
            self.session.telemetry.channels.iter().enumerate().map(|(ix, c)| {
                let color = theme::series(ix, cx);
                let latest = c.points.back().map_or(0., |p| p.1);
                h_flex()
                    .id(("channel", ix))
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(|d| d.bg(cx.theme().list_hover))
                    .when(!c.visible, |d| d.opacity(0.45))
                    .child(div().w(px(12.)).h(px(3.)).rounded_full().bg(color))
                    .child(c.name.clone())
                    // Fixed width, so the row does not jitter as numbers change.
                    .child(mono().w(px(64.)).text_xs().text_color(muted).child(format!("{latest:.2}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(c) = this.session.telemetry.channels.get_mut(ix) {
                            c.visible = !c.visible;
                        }
                        cx.notify();
                    }))
            }),
        )
    }

    fn render_plot(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = &self.session.telemetry;
        let end = t.latest_time().max(WINDOW);
        let start = end - WINDOW;
        let range = t.range(start);
        let series: Vec<(Hsla, Vec<(f64, f64)>)> = t
            .channels
            .iter()
            .enumerate()
            .filter(|(_, c)| c.visible)
            .map(|(ix, c)| {
                let first = c.points.partition_point(|p| p.0 < start);
                (theme::series(ix, cx), c.points.range(first..).copied().collect())
            })
            .collect();
        let (grid, label) = (cx.theme().border, cx.theme().muted_foreground);
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, cx| {
                let Some((lo, hi)) = range else { return };
                let (gutter, footer) = (px(52.), px(18.));
                let area = Bounds::new(
                    bounds.origin + point(gutter, px(6.)),
                    size(bounds.size.width - gutter - px(12.), bounds.size.height - footer - px(8.)),
                );
                if area.size.width <= px(20.) || area.size.height <= px(20.) {
                    return;
                }
                let x = |t: f64| area.left() + area.size.width * ((t - start) / (end - start)) as f32;
                let y = |v: f64| area.bottom() - area.size.height * ((v - lo) / (hi - lo)) as f32;
                let text = |s: String, at: gpui::Point<Pixels>, align, window: &mut Window, cx: &mut gpui::App| {
                    let run = TextRun {
                        len: s.len(),
                        font: font(MONO),
                        color: label,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(s.into(), px(10.), &[run], None);
                    let at = if align == TextAlign::Right { at - point(line.width, px(0.)) } else { at };
                    let _ = line.paint(at, px(14.), TextAlign::Left, None, window, cx);
                };
                let rows = (f32::from(area.size.height) / 36.).clamp(2., 8.) as usize;
                for v in ticks(lo, hi, rows) {
                    window.paint_quad(fill(Bounds::new(point(area.left(), y(v)), size(area.size.width, px(1.))), grid));
                    text(tick_label(v), point(area.left() - px(8.), y(v) - px(7.)), TextAlign::Right, window, cx);
                }
                for t in ticks(start, end, 5) {
                    // Kept clear of the panel to the right.
                    let left = x(t).min(area.right() - px(26.));
                    text(format!("{t:.0} s"), point(left, area.bottom() + px(4.)), TextAlign::Left, window, cx);
                }
                window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
                    for (color, points) in &series {
                        let mut path = PathBuilder::stroke(px(1.75));
                        for (i, (t, v)) in points.iter().enumerate() {
                            let at = point(x(*t), y(*v));
                            if i == 0 { path.move_to(at) } else { path.line_to(at) }
                        }
                        if points.len() > 1
                            && let Ok(path) = path.build()
                        {
                            window.paint_path(path, *color);
                        }
                    }
                });
            },
        )
        .flex_1()
        .min_h_0()
        .w_full()
    }

    fn render_knobs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let connected = self.session.link.is_some();
        let panel = v_flex()
            .w(px(290.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .pt_2()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Tune"))
                    .when(!self.knobs.is_empty(), |d| {
                        d.child(
                            Button::new("send-all")
                                .ghost()
                                .xsmall()
                                .label("Send all")
                                .tooltip("Send every value again, for example after the board restarts")
                                .disabled(!connected)
                                .on_click(cx.listener(|this, _, _, cx| this.send_all_tuning(cx))),
                        )
                    }),
            );
        if self.knobs.is_empty() {
            return panel.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child("Mark a value in your code to get a slider for it:")
                    .child(mono().text_color(theme.foreground).child("float kp = 1.2; // @tune 0..10"))
                    .child("Moving the slider sends kp=1.5 over serial. The motor template shows how to read it."),
            );
        }
        panel.child(v_flex().flex_1().min_h_0().px_3().py_2().gap_3().overflow_y_scrollbar().children(
            self.knobs.iter().enumerate().map(|(ix, k)| {
                let changed = k.live != k.param.value;
                v_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        h_flex()
                            .h(px(22.))
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(k.param.name.clone())
                                    .child(mono().text_color(theme.primary).child(k.param.format(k.live))),
                            )
                            .when(changed, |d| {
                                d.child(
                                    Button::new(("write", ix))
                                        .ghost()
                                        .xsmall()
                                        .label("Write to code")
                                        .on_click(cx.listener(move |this, _, window, cx| this.write_knob(ix, window, cx))),
                                )
                            }),
                    )
                    .child(Slider::new(&k.slider).horizontal())
            }),
        ))
    }
}

fn tick_label(v: f64) -> String {
    if v.abs() >= 1000. || v == v.trunc() { format!("{v:.0}") } else { format!("{v:.2}") }
}
