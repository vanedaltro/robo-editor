//! Questions with a few answers. A browser has no window for them, and the plain
//! white one that GPUI would draw lets clicks through to what is behind it.

use gpui::prelude::*;
use gpui::{App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, PromptButton, PromptResponse, Window, black, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};

struct Ask {
    message: String,
    detail: Option<String>,
    answers: Vec<PromptButton>,
    focus: FocusHandle,
}

pub fn install(cx: &mut App) {
    cx.set_prompt_builder(|_, message, detail, answers, handle, window, cx| {
        let ask = cx.new(|cx| Ask {
            message: message.into(),
            detail: detail.map(Into::into),
            answers: answers.to_vec(),
            focus: cx.focus_handle(),
        });
        handle.with_view(ask, window, cx)
    });
}

impl EventEmitter<PromptResponse> for Ask {}

impl Focusable for Ask {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Ask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let last = self.answers.len().saturating_sub(1);
        div()
            .absolute().inset_0().occlude().flex().items_center().justify_center()
            .bg(black().opacity(0.5))
            .track_focus(&self.focus)
            // The way out is always the last answer.
            .on_key_down(cx.listener(move |_, e: &KeyDownEvent, _, cx| {
                cx.stop_propagation();
                if e.keystroke.key == "escape" {
                    cx.emit(PromptResponse(last));
                }
            }))
            .child(v_flex()
                .w(px(400.)).p_4().gap_4().rounded(theme.radius_lg).border_1().border_color(theme.border)
                .bg(theme.popover).text_color(theme.popover_foreground).text_sm()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(self.message.clone()))
                .children(self.detail.clone().map(|d| div().text_color(theme.muted_foreground).child(d)))
                .child(h_flex().justify_end().gap_2().children(self.answers.iter().enumerate().rev().map(|(ix, a)| {
                    Button::new(("answer", ix)).small().label(a.label().clone()).when(ix == 0, |b| b.primary())
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(ix))))
                }))))
    }
}
