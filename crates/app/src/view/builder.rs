//! Draws the robot builder. What it does is in `crate::builder`.

use super::{mono, panel_header};
use crate::arena::{Arena, Event};
use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use solder_core::project::Project;
use solder_core::robot::{CHOICES, FIELDS};

impl Arena {
    pub fn render_builder(&mut self, project: Option<&Project>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = self.builder.as_ref()?;
        let board = project?.board;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let heading = |t: &'static str| div().px_3().pt_3().pb_1().text_xs().text_color(muted).child(t);
        let pick = |id: &'static str, label: &'static str, key: &'static str, value: f64| Button::new(id).outline().xsmall().label(label).selected(b.plan.get(key) == Some(value))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(key, value, cx)));
        let pair = |label: &'static str, one: Button, two: Button| h_flex().px_3().py_0p5().gap_1().child(div().flex_1().child(label)).child(one).child(two);
        let mut rows: Vec<AnyElement> = vec![
            heading("Base").into_any_element(),
            pair("Wheels", pick("two", "2", "wheels", 2.), pick("four", "4", "wheels", 4.)).into_any_element(),
            pair("Shape", pick("box", "Box", "round", 0.), pick("disc", "Round", "round", 1.)).into_any_element(),
        ];
        for (f, (_, input, _)) in FIELDS.iter().zip(&b.fields) {
            // A disc is as wide as it is long.
            if f.key == "width" && b.plan.round {
                continue;
            }
            match f.key {
                "wheel" => rows.push(heading("Wheels, and their motors at 6 V").into_any_element()),
                "battery" => rows.push(heading("Battery").into_any_element()),
                _ => {}
            }
            rows.push(h_flex().px_3().py_0p5().gap_2()
                .child(div().flex_1().min_w_0().truncate().child(if f.key == "length" && b.plan.round { "Diameter" } else { f.short }))
                .child(div().w(px(66.)).flex_none().child(Input::new(input).xsmall()))
                .child(div().w(px(26.)).flex_none().whitespace_nowrap().text_xs().text_color(muted).child(f.unit)).into_any_element());
        }
        rows.push(heading("Parts").into_any_element());
        for c in CHOICES {
            let on = b.plan.has(c.key);
            rows.push(h_flex().px_3().py_0p5().gap_2().items_start()
                .child(v_flex().flex_1().min_w_0().child(c.label).child(div().text_xs().text_color(muted).child(c.about)))
                .child(Button::new(c.key).outline().xsmall().label(if on { "Yes" } else { "No" }).selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(c.key, if on { 0. } else { 1. }, cx)))).into_any_element());
        }
        if let Ok(built) = &b.built {
            rows.push(heading("Pins").into_any_element());
            rows.push(v_flex().px_3().text_xs().children(built.pins.iter().map(|(name, pin)| {
                h_flex().child(mono().flex_1().text_color(muted).child(*name)).child(mono().child(board.pin(*pin)))
            })).into_any_element());
        }
        let trouble = b.refused.clone().or(b.built.as_ref().err().cloned()).filter(|t| !t.is_empty());
        let advice = b.plan.advice(board);
        let ready = trouble.is_none() && b.waits;
        let label = if !b.exists { "Put it on the breadboard" } else if b.waits { "Build again" } else { "Built" };
        let foot = v_flex().flex_none().p_3().gap_1p5().border_t_1().border_color(theme.border).text_xs()
            .child(b.plan.sums_up())
            .child(div().text_color(muted).child(b.plan.power(board)))
            .children(advice.into_iter().map(|a| div().text_color(theme.warning).child(a)))
            .children(trouble.map(|t| div().text_color(theme.danger).child(t)))
            .child(Button::new("build").primary().small().label(label).disabled(!ready).on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Build))))
            .when(b.exists && !b.waits, |d| d.child(h_flex().gap_1()
                .child(Button::new("see").outline().xsmall().label("Breadboard").tooltip("See how it is wired").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Circuit))))
                .child(Button::new("code").outline().xsmall().label("Code").tooltip("Go on with the program").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Code))))))
            .when(b.waits && b.exists, |d| d.child(div().text_color(muted).child("Your own program, other parts and what you moved stay as they are.")));
        let head = h_flex().w_full().child(div().flex_1().child(panel_header("Robot builder", cx)))
            .child(Button::new("close-builder").ghost().xsmall().mr_2().icon(IconName::X).tooltip("Back to the world").on_click(cx.listener(|this, _, _, cx| this.close_builder(cx))));
        Some(v_flex().size_full().bg(theme.sidebar).child(head)
            .child(v_flex().flex_1().min_h_0().pb_3().overflow_y_scrollbar().children(rows)).child(foot).into_any_element())
    }
}
