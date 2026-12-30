//! The History tab: changes and versions at the left, their lines at the right.

use super::bottom::{empty, render_log};
use super::*;
use crate::versions::{Shown, ago};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::versions::What;
use std::time::SystemTime;

impl Workspace {
    pub(super) fn render_history(&self, cx: &mut Context<Self>) -> AnyElement {
        let h = &self.history;
        if let Some(why) = &h.trouble {
            return div().p_4().max_w(px(620.)).text_color(cx.theme().danger).child(why.clone()).into_any_element();
        }
        if !h.looked {
            return empty("Reading the versions of this project…", cx);
        }
        if h.repo.is_none() {
            return v_flex()
                .p_4()
                .gap_3()
                .items_start()
                .child(div().max_w(px(620.)).text_color(cx.theme().muted_foreground).child(
                    "Keep versions of this project, so that you can see what you changed and go back to a version that worked. Solder uses git for it, in the project's folder. Nothing leaves this computer.",
                ))
                .child(Button::new("begin-versions").small().primary().label("Keep versions of this project").disabled(h.busy).on_click(cx.listener(|this, _, window, cx| this.begin_versions(window, cx))))
                .into_any_element();
        }
        let theme = cx.theme();
        let (muted, line, hover, good, bad, warn) = (theme.muted_foreground, theme.border, theme.list_hover, theme.success, theme.danger, theme.warning);
        let title = |text: String| div().flex_none().px_3().pt_2().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(text);
        let changes: Vec<_> = h.changes.iter().enumerate().map(|(ix, c)| {
            let color = match c.what { What::New => good, What::Deleted => bad, What::Conflict => warn, What::Changed => muted };
            let (show, choose, open) = (c.clone(), c.clone(), c.clone());
            let here = h.shown == Some(Shown::Change(c.clone()));
            h_flex().id(("change", ix)).flex_none().px_3().py(px(3.)).gap_2().cursor_pointer().hover(move |d| d.bg(hover)).when(here, |d| d.bg(hover))
                .child(Checkbox::new(("choose", ix)).checked(!h.left_out.contains(&c.path)).on_click(cx.listener(move |this, _: &bool, _, cx| {
                    cx.stop_propagation();
                    this.leave_out(&choose, cx);
                })))
                .child(div().flex_1().min_w_0().truncate().child(c.path.to_string_lossy().into_owned()))
                .child(div().flex_none().text_xs().text_color(color).child(c.what.label()))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    if e.click_count() > 1 {
                        return this.open_change(&open, window, cx);
                    }
                    this.show_lines(Some(Shown::Change(show.clone())), cx);
                }))
        }).collect();
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let versions: Vec<_> = h.versions.iter().enumerate().map(|(ix, v)| {
            let (show, back) = (v.clone(), v.clone());
            let here = h.shown == Some(Shown::Version(v.clone()));
            h_flex().id(("version", ix)).flex_none().px_3().py(px(3.)).gap_2().cursor_pointer().hover(move |d| d.bg(hover)).when(here, |d| d.bg(hover))
                .child(div().flex_1().min_w_0().truncate().child(v.about.clone()))
                .child(div().flex_none().text_xs().text_color(muted).child(format!("{}, {}", v.author, ago(now - v.time))))
                .child(Button::new(("go-back", ix)).ghost().xsmall().icon(IconName::RotateCcw).tooltip("Make the files as they were in this version").disabled(h.busy).on_click(
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.go_back_to(back.clone(), window, cx);
                    })))
                .on_click(cx.listener(move |this, _, _, cx| this.show_lines(Some(Shown::Version(show.clone())), cx)))
        }).collect();
        let chosen = h.chosen().len();
        let left = v_flex().w(px(460.)).flex_none().h_full().border_r_1().border_color(line).pb_2().overflow_y_scrollbar()
            .child(title(match h.changes.len() {
                0 => "Nothing changed since the last version".into(),
                1 => "1 file changed".into(),
                n => format!("{n} files changed"),
            }))
            .children(changes)
            .when(!h.changes.is_empty(), |d| d.children(h.about.as_ref().map(|input| {
                h_flex().flex_none().px_3().py_2().gap_2()
                    .child(div().flex_1().child(Input::new(input).small()))
                    .child(Button::new("keep-version").small().primary().label("Keep version").disabled(chosen == 0 || h.busy).on_click(cx.listener(|this, _, window, cx| this.keep_version(window, cx))))
            })))
            .when(!versions.is_empty(), |d| d.child(title("Versions".into())))
            .children(versions);
        let right = match &h.lines {
            Some(log) if !log.lines.is_empty() => render_log(log, |this| this.history.lines.as_ref().unwrap_or(&this.session.output), cx),
            Some(_) => empty("No line is different.", cx),
            None => empty("Click a file or a version to see its lines. Green ones are new, red ones are gone.", cx),
        };
        h_flex().size_full().items_start().child(left).child(div().flex_1().min_w_0().h_full().child(right)).into_any_element()
    }
}
