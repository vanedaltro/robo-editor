//! The time bar of a simulation, and the variables of a past moment.

use super::*;
use gpui::{Bounds, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, canvas, fill, point, size};
use gpui_component::scroll::ScrollableElement as _;

impl Workspace {
    /// Nothing while there is nothing to go back to.
    pub(super) fn render_time_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let r = &self.rewind;
        let (first, last) = r.tape.span().filter(|s| s.1 - s.0 > 0.5)?;
        let theme = cx.theme();
        let (line, past, muted, handle) = (theme.border, theme.primary, theme.muted_foreground, theme.foreground);
        let share = r.back.map_or(1., |t| ((t - first) / (last - first)) as f32);
        let back = r.back.is_some();
        let bounds = r.bar.clone();
        let bar = canvas(move |b, _, _| bounds.set(b), move |b: Bounds<Pixels>, (), window, _| {
            let y = b.center().y;
            let at = b.left() + b.size.width * share;
            window.paint_quad(fill(Bounds::new(point(b.left(), y - px(1.5)), size(b.size.width, px(3.))), line).corner_radii(px(1.5)));
            window.paint_quad(fill(Bounds::new(point(b.left(), y - px(1.5)), size(at - b.left(), px(3.))), if back { past } else { muted.opacity(0.5) }).corner_radii(px(1.5)));
            window.paint_quad(fill(Bounds::new(point(at - px(6.), y - px(6.)), size(px(12.), px(12.))), if back { past } else { handle }).corner_radii(px(6.)));
        });
        let step = |id: &'static str, icon: IconName, tip: &'static str| Button::new(id).ghost().xsmall().icon(icon).tooltip(tip);
        let runs = self.session.simulation().is_some();
        Some(h_flex().flex_none().h(px(30.)).px_3().gap_2().bg(theme.tab_bar).border_b_1().border_color(theme.border)
            .child(div().w(px(80.)).text_xs().text_color(if back { past } else { muted }).child(if back { "Looking back" } else { "Rewind" }))
            .child(step("earlier", IconName::ChevronLeft, "One moment back").on_click(cx.listener(|this, _, _, cx| this.step_back(-1, cx))))
            .child(div().id("time-bar").flex_1().h_full().px(px(6.)).cursor_pointer().child(bar.size_full())
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.look_at_bar(e.position.x, cx)))
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| if e.pressed_button == Some(MouseButton::Left) {
                    this.look_at_bar(e.position.x, cx);
                })))
            .child(step("later", IconName::ChevronRight, "One moment on").disabled(!back).on_click(cx.listener(|this, _, _, cx| this.step_back(1, cx))))
            // Fixed width, so the bar does not jitter as the time goes on.
            .child(mono().w(px(110.)).text_xs().text_color(muted).child(format!("{:.2} of {last:.1} s", r.back.unwrap_or(last))))
            .child(Button::new("now").ghost().xsmall().label(if runs { "Now" } else { "Close" }).disabled(!back)
                .tooltip("Leave the past").on_click(cx.listener(|this, _, _, cx| this.look_back(None, cx)))))
    }

    /// The sketch's variables at the moment on screen, in place of the sliders.
    pub(super) fn render_values(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let values = self.rewind.frame().map(|f| f.values.clone()).filter(|v| !v.is_empty())?;
        let theme = cx.theme();
        let (muted, changed) = (theme.muted_foreground, theme.primary);
        let earlier = self.rewind.back.and_then(|t| self.rewind.tape.beside(t, -1)).and_then(|t| self.rewind.tape.at(t)).map(|m| m.frame.values.clone());
        Some(v_flex().w(px(290.)).flex_none().h_full().border_l_1().border_color(theme.border)
            .child(h_flex().flex_none().px_3().pt_2().child(div().font_weight(FontWeight::SEMIBOLD).child("Variables")))
            .child(v_flex().flex_1().min_h_0().py_1().overflow_y_scrollbar().children(values.iter().enumerate().map(|(i, (name, v))| {
                // What changed in this moment stands out.
                let new = earlier.as_ref().and_then(|e| e.get(i)).is_some_and(|e| e.1 != *v);
                h_flex().flex_none().px_3().py_0p5().justify_between().gap_3()
                    .child(mono().text_xs().text_color(muted).child(name.to_string()))
                    .child(mono().text_xs().when(new, |d| d.text_color(changed)).child(shown(*v)))
            }))))
    }
}

/// As many places as say something.
fn shown(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{v}");
    }
    let places = if (100. ..1e15).contains(&v.abs()) { 2 } else if (0.01..100.).contains(&v.abs()) { 4 } else { return format!("{v:.3e}") };
    format!("{v:.places$}").trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn variables_are_short_and_not_wrong() {
        assert_eq!([3., -2.25, 0.1, 1234.5678, 0.00012, 1e20, -0.5].map(shown), ["3", "-2.25", "0.1", "1234.57", "1.200e-4", "1.000e20", "-0.5"].map(String::from));
    }
}
