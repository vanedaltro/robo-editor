//! Building the circuit for real: the card that shows one step at a time.

use super::*;
use crate::bench::Guide;
use gpui_component::WindowExt as _;
use gpui_component::notification::NotificationType;
use solder_core::wiring::{Progress, real, steps};

impl Workspace {
    /// Opens the guide at the first step that is still to do, or closes it.
    pub(super) fn guide_wiring(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(None, window, cx);
        self.bench.guide = match self.bench.guide.take() {
            Some(_) => None,
            None => {
                let progress = self.project.as_ref().map(|p| Progress::load(&p.root)).unwrap_or_default();
                let at = progress.next(&steps(&real(&self.bench.circuit, self.board()), self.board())).unwrap_or(0);
                Some(Guide { at, progress })
            }
        };
        cx.notify();
    }

    fn guide_step(&mut self, done: bool, window: &mut Window, cx: &mut Context<Self>) {
        let steps = steps(&real(&self.bench.circuit, self.board()), self.board());
        let Some(g) = &mut self.bench.guide else { return };
        g.at = g.at.min(steps.len().saturating_sub(1));
        let Some(step) = steps.get(g.at) else { return };
        if done {
            g.progress.set(step, true);
            // On to the next one, or back to one that was left out.
            let after = (g.at + 1..steps.len()).chain(0..g.at).find(|i| !g.progress.has(&steps[*i]));
            g.at = after.unwrap_or(g.at);
        } else {
            g.at = g.at.saturating_sub(1);
            g.progress.set(&steps[g.at], false);
        }
        self.keep_guide(window, cx);
    }

    fn keep_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let (Some(g), Some(p)) = (&self.bench.guide, &self.project) else { return };
        if let Err(e) = g.progress.save(&p.root) {
            window.push_notification((NotificationType::Error, SharedString::from(format!("The finished steps are not saved: {e}"))), cx);
        }
    }

    pub(super) fn render_wiring_guide(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let g = self.bench.guide.as_ref()?;
        let theme = cx.theme();
        let steps = steps(&real(&self.bench.circuit, self.board()), self.board());
        let at = g.at.min(steps.len().saturating_sub(1));
        let step = steps.get(at)?;
        let done = steps.iter().filter(|s| g.progress.has(s)).count();
        let all = done == steps.len();
        let title = if all { "Everything is wired".to_string() } else { format!("{} \u{b7} step {} of {}", step.stage.title(), at + 1, steps.len()) };
        Some(v_flex()
            .absolute().bottom(px(48.)).left(px(10.)).w(px(640.)).max_w(gpui::relative(0.97)).px_3().py_2().gap_1().occlude()
            .rounded(theme.radius).bg(theme.popover).border_1().border_color(theme.border).shadow_md()
            .child(h_flex().justify_between()
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(title))
                .child(Button::new("guide-close").ghost().xsmall().icon(IconName::Close).tooltip("Close. The finished steps are kept.")
                    .on_click(cx.listener(|this, _, window, cx| this.guide_wiring(window, cx)))))
            .child(div().h(px(3.)).rounded_full().bg(theme.border)
                .child(div().h_full().rounded_full().bg(theme.primary).w(gpui::relative(done as f32 / steps.len() as f32))))
            .child(if all { "Compare it with the drawing once more before you connect the battery or the USB cable.".to_string() } else { step.say.clone() })
            .children(step.mind.filter(|_| !all).map(|m| div().text_sm().text_color(theme.warning).child(m)))
            .child(h_flex().pt_1().gap_2()
                .child(Button::new("guide-back").xsmall().label("Back").disabled(at == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.guide_step(false, window, cx))))
                .when(!all, |d| d.child(Button::new("guide-done").xsmall().primary().label("Done, next")
                    .on_click(cx.listener(|this, _, window, cx| this.guide_step(true, window, cx)))))
                .when(done > 0, |d| d.child(Button::new("guide-again").xsmall().ghost().label("Start again")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(g) = &mut this.bench.guide {
                            g.progress.clear();
                            g.at = 0;
                        }
                        this.keep_guide(window, cx);
                    }))))))
    }

    /// Parts and wires that are not there yet, and the one to place now.
    pub(super) fn guided(&self) -> (std::collections::HashSet<u32>, Option<u32>) {
        let Some(g) = &self.bench.guide else { return Default::default() };
        let steps = steps(&real(&self.bench.circuit, self.board()), self.board());
        let now = steps.get(g.at.min(steps.len().saturating_sub(1))).filter(|s| !g.progress.has(s)).map(|s| s.id);
        (steps.iter().filter(|s| !g.progress.has(s) && Some(s.id) != now).map(|s| s.id).collect(), now)
    }
}
