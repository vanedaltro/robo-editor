//! The panel with the robot's tests, and what a search for better values found.

use super::bottom::empty;
use super::*;
use crate::trial::{Search, Weakness};
use gpui::{Bounds, Hsla, Pixels, canvas, fill, point, size};
use gpui_component::scroll::ScrollableElement as _;
use solder_core::trial::Aim;
use solder_core::trial::report::Mark;

impl Workspace {
    pub(super) fn render_trial_tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = h_flex().gap_1();
        if let Some(r) = &self.trials.running {
            let what = r.aim.label();
            return row
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{what}, run {} of {}", r.done, r.total.max(r.done))))
                .child(Button::new("stop-trials").ghost().xsmall().icon(IconName::Square).label("Stop").on_click(cx.listener(|this, _, _, cx| this.stop_trials(cx))));
        }
        let blocked = self.project.is_none() || self.busy();
        row.child(Button::new("run-tests").ghost().xsmall().icon(IconName::Play).label("Run tests").disabled(blocked)
                .on_click(cx.listener(|this, _, window, cx| this.try_robot(Aim::Test, window, cx))))
            .child(Button::new("tune-robot").ghost().xsmall().icon(IconName::SlidersHorizontal).label("Tune")
                .tooltip("Try many settings of the values marked with @tune, and find the best that passes all tests").disabled(blocked)
                .on_click(cx.listener(|this, _, window, cx| this.try_robot(Aim::Tune, window, cx))))
            .child(Button::new("weak-spots").ghost().xsmall().icon(IconName::Zap).label("Weak spots")
                .tooltip("Let each wire, sensor and motor fail once, and see which failures make a test fail").disabled(blocked)
                .on_click(cx.listener(|this, _, window, cx| this.try_robot(Aim::Weak, window, cx))))
            .child(Button::new("edit-tests").ghost().xsmall().icon(IconName::Pencil).label("Edit tests").tooltip("Open tests.json").disabled(self.project.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.open_tests(window, cx))))
    }

    pub(super) fn render_trials(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, good, bad) = (theme.muted_foreground, theme.success, theme.danger);
        let t = &self.trials;
        let trouble = t.trouble.clone().or_else(|| t.suite.as_ref().and_then(|s| s.as_ref().err().cloned()));
        let list = v_flex().flex_1().min_w_0().h_full().py_1().overflow_y_scrollbar();
        let list = if let Some(why) = trouble {
            list.child(h_flex().items_start().px_3().py_1().gap_2()
                .child(Icon::new(IconName::CircleX).small().mt(px(2.)).text_color(bad))
                .child(div().flex_1().min_w_0().child(why)))
        } else if let Some(f) = &t.found {
            list.children(f.results.iter().map(|r| {
                let (icon, color) = if r.passed { (IconName::CircleCheck, good) } else { (IconName::CircleX, bad) };
                let starts = (r.starts.1 > 1).then(|| format!("{} of {} starts", r.starts.0, r.starts.1));
                v_flex().flex_none().px_3().py_1().gap_0p5()
                    .child(h_flex().gap_2()
                        .child(Icon::new(icon).small().text_color(color))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(r.name.clone()))
                        .children(starts.map(|s| div().text_xs().text_color(muted).child(s))))
                    .children(r.lines.iter().map(|l| h_flex().items_start().pl(px(22.)).gap_3()
                        .child(mono().text_xs().text_color(if l.passed { muted } else { bad }).child(l.rule.clone()))
                        .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(l.detail.clone()))))
            }))
        } else if let Some(Ok(s)) = &t.suite {
            list.children(s.tests.iter().map(|test| v_flex().flex_none().px_3().py_1().gap_0p5()
                .child(h_flex().gap_2()
                    .child(Icon::new(IconName::Dot).small().text_color(muted))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(test.name.clone()))
                    .child(div().text_xs().text_color(muted).child(format!("{} s", test.seconds))))
                .children(test.expect.iter().map(|e| mono().pl(px(22.)).text_xs().text_color(muted).child(e.clone())))))
        } else {
            return empty("Tests say what your robot has to do, such as always robot.line < 40. Press Run tests, and Solder writes a first one for you to change.", cx);
        };
        let search = t.found.as_ref().and_then(|f| f.search.as_ref());
        h_flex().size_full().items_start().child(list).children(search.map(|s| self.render_search(s, cx)))
            .children(t.found.as_ref().and_then(|f| f.weak.as_ref()).map(|w| self.render_weak(w, cx))).into_any_element()
    }

    /// Each failure selects its part or wire in the circuit.
    fn render_weak(&self, w: &Weakness, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, good, bad, hover, line) = (theme.muted_foreground, theme.success, theme.danger, theme.accent, theme.border);
        let color = match w.verdict.0 { Mark::Good => good, Mark::Bad => bad, Mark::Plain => muted };
        let several = self.trials.suite.as_ref().is_some_and(|s| s.as_ref().is_ok_and(|s| s.tests.len() > 1));
        let row = |n: usize, id: u32, cx: &mut Context<Self>| v_flex().id(("weak", n)).flex_none().px_3().py_1().gap_0p5().cursor_pointer().hover(move |d| d.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select(Some(id), window, cx);
                cx.notify();
            }));
        let weak: Vec<_> = w.found.weak.iter().enumerate().map(|(n, x)| row(n, x.mishap.at(), cx)
            .child(h_flex().items_start().gap_2()
                .child(Icon::new(IconName::Zap).small().mt(px(2.)).text_color(bad))
                .child(div().flex_1().min_w_0().text_sm().child(x.what.clone())))
            .children(x.broke.iter().map(|(test, rule, detail)| h_flex().items_start().pl(px(22.)).gap_3()
                .child(mono().text_xs().text_color(bad).child(if several { format!("{test}: {rule}") } else { rule.clone() }))
                .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(detail.clone()))))
            .into_any_element()).collect();
        let quiet: Vec<_> = w.found.unnoticed.iter().enumerate().map(|(n, (m, what))| row(w.found.weak.len() + n, m.at(), cx)
            .child(div().text_xs().text_color(muted).child(what.clone())).into_any_element()).collect();
        v_flex().flex_1().min_w_0().h_full().border_l_1().border_color(line).py_1().overflow_y_scrollbar()
            .child(div().flex_none().px_3().py_1().text_color(color).child(w.verdict.1.clone()))
            .children(weak)
            .when(!quiet.is_empty(), |d| d.child(div().flex_none().px_3().pt_2().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child("No test noticed")))
            .children(quiet)
    }

    fn render_search(&self, s: &Search, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, good, bad) = (theme.muted_foreground, theme.success, theme.danger);
        let words = s.words.iter().map(|(mark, line)| {
            let color = match mark { Mark::Good => good, Mark::Bad => bad, Mark::Plain => muted };
            if line.starts_with(' ') { mono().text_xs().child(line.trim().to_string()).into_any_element() } else { div().text_xs().text_color(color).child(line.clone()).into_any_element() }
        }).collect::<Vec<_>>();
        v_flex().w(px(380.)).flex_none().h_full().border_l_1().border_color(theme.border).px_3().py_2().gap_2().overflow_y_scrollbar()
            .child(h_flex().flex_none().justify_between()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Search"))
                .when(!s.changes.is_empty(), |d| d.child(Button::new("write-found").primary().xsmall().label("Write to code")
                    .tooltip("Put these values into the code. Undo takes them back")
                    .on_click(cx.listener(|this, _, window, cx| this.write_found(window, cx))))))
            .child(v_flex().flex_none().gap_0p5().children(words))
            .child(dots(s, good, bad, theme.primary, theme.border))
            .child(h_flex().flex_none().gap_3().text_xs().text_color(muted)
                .child(h_flex().gap_1().child(div().size(px(6.)).rounded_full().bg(good)).child("passes"))
                .child(h_flex().gap_1().child(div().size(px(6.)).rounded_full().bg(bad.opacity(0.6))).child("fails a test"))
                .child(if s.most { "Higher is better" } else { "Lower is better" }))
    }
}

/// Each setting that was tried, in order, and the best one until then.
fn dots(s: &Search, good: Hsla, bad: Hsla, line: Hsla, grid: Hsla) -> impl IntoElement + use<> {
    let (tries, best, most) = (s.tries.clone(), s.best, s.most);
    canvas(|_, _, _| {}, move |b: Bounds<Pixels>, _, window, _| {
        // Those that pass give the scale, or one that went astray would flatten them.
        // What lies outside is drawn at the edge.
        let range = |passing: bool| tries.iter().filter(|t| t.0 || !passing).filter_map(|t| t.1).fold(None, |r: Option<(f64, f64)>, v| Some(r.map_or((v, v), |r| (r.0.min(v), r.1.max(v)))));
        let Some((mut lo, mut hi)) = range(true).filter(|r| r.1 > r.0).or_else(|| range(false)) else { return };
        let room = ((hi - lo) * 0.1).max(1e-9);
        (lo, hi) = if most { (lo - room * 4., hi + room) } else { (lo - room, hi + room * 4.) };
        let x = |i: usize| b.left() + px(4.) + (b.size.width - px(8.)) * ((i as f32 + 0.5) / tries.len().max(1) as f32);
        let y = |v: f64| b.bottom() - b.size.height * ((v.clamp(lo, hi) - lo) / (hi - lo)) as f32;
        window.paint_quad(fill(Bounds::new(point(b.left(), b.bottom() - px(1.)), size(b.size.width, px(1.))), grid));
        let mut reached: Option<f64> = None;
        for (i, (passed, v)) in tries.iter().enumerate() {
            let Some(v) = *v else { continue };
            if *passed {
                reached = Some(reached.map_or(v, |r| if most { r.max(v) } else { r.min(v) }));
            }
            if let Some(r) = reached {
                let from = x(i);
                let to = if i + 1 < tries.len() { x(i + 1) } else { b.right() };
                window.paint_quad(fill(Bounds::new(point(from, y(r) - px(0.75)), size(to - from, px(1.5))), line.opacity(0.7)));
            }
        }
        for (i, (passed, v)) in tries.iter().enumerate() {
            let Some(v) = *v else { continue };
            let r = if i == best { px(4.5) } else { px(2.5) };
            let color = if i == best { line } else if *passed { good } else { bad.opacity(0.6) };
            window.paint_quad(fill(Bounds::new(point(x(i) - r, y(v) - r), size(r * 2., r * 2.)), color).corner_radii(r));
        }
    })
    .flex_none().w_full().h(px(100.))
}
