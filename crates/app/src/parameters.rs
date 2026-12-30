//! Shows the parameters of a function above the line while its call is typed.

use crate::theme::MONO;
use crate::workspace::Workspace;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Element, ElementId, Entity, Focusable as _, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, Point, SharedString, Size, Style, Task, WeakEntity, Window, actions, deferred, div, px,
};
use gpui_component::input::EditorState;
use gpui_component::{ActiveTheme as _, ThemeStyled as _, h_flex, v_flex};
use solder_core::call::{self, Call, Help};
use std::path::PathBuf;

actions!(solder, [Parameters]);

/// Between the box and the line.
const GAP: Pixels = px(4.);

/// The call that is being typed, and what is known about its function.
#[derive(Default)]
pub struct Typing {
    call: Option<Call>,
    path: PathBuf,
    caret: usize,
    help: Option<Help>,
    asking: Option<Task<()>>,
}

/// Whether what was just typed starts a call or its next argument.
fn starts(before: &str) -> bool {
    before.trim_end_matches(' ').ends_with(['(', ','])
}

/// The first paragraph, without the marks of Markdown.
fn brief(doc: &str) -> String {
    let paragraph = doc.split("\n\n").map(str::trim).find(|p| !p.is_empty() && !p.starts_with("```") && *p != "---").unwrap_or("");
    paragraph.split_whitespace().collect::<Vec<_>>().join(" ").replace("**", "").replace('`', "")
}

impl Workspace {
    /// Follows the caret of an editor. `typed` when its text changed.
    pub fn follow_call(&mut self, editor: &Entity<EditorState>, typed: bool, cx: &mut Context<Self>) {
        let open = self.typing.call.is_some();
        // The caret blinks, and most of the time nothing is shown.
        if !typed && (!open || editor.read(cx).cursor() == self.typing.caret) {
            return;
        }
        let Some(tab) = self.active_tab().filter(|t| t.editor == *editor) else { return };
        let (path, e) = (tab.path.clone(), editor.read(cx));
        let (text, at) = (e.value(), e.cursor());
        let single = e.selections().len() == 1;
        if single && (open || starts(&text[..at])) {
            self.show_call(path, &text, at, cx);
        } else if open {
            self.close_call(cx);
        }
    }

    fn show_call(&mut self, path: PathBuf, text: &str, at: usize, cx: &mut Context<Self>) {
        let Some(call) = call::around(text, at) else { return self.close_call(cx) };
        let t = &mut self.typing;
        let same = t.path == path && t.call.as_ref().is_some_and(|c| c.open == call.open && c.name == call.name);
        let asked = same && t.call.as_ref().is_some_and(|c| c.argument == call.argument);
        (t.path, t.caret) = (path, at);
        if !same {
            t.help = None;
        }
        if !asked {
            let smart = self.smart(&self.typing.path);
            let answer = smart.parameters(text, at, &call, self.project.as_ref(), cx);
            self.typing.asking = Some(cx.spawn(async move |this, cx| {
                let help = answer.await;
                let _ = this.update(cx, |this, cx| {
                    // Between two arguments the server may have nothing to say.
                    if help.is_some() {
                        this.typing.help = help;
                        cx.notify();
                    }
                });
            }));
        }
        self.typing.call = Some(call);
        cx.notify();
    }

    pub fn close_call(&mut self, cx: &mut Context<Self>) {
        self.typing = Typing::default();
        cx.notify();
    }

    /// Shows the parameters of the call around the caret, when asked for.
    pub fn show_parameters(&mut self, _: &Parameters, _: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().filter(|t| !self.show_circuit && !t.is_drawn()) else { return };
        let (path, e) = (tab.path.clone(), tab.editor.read(cx));
        let (text, at) = (e.value(), e.cursor());
        self.typing = Typing::default();
        self.show_call(path, &text, at, cx);
    }

    /// The box, if the caret of the file on screen is in a call that is known.
    pub fn render_parameters(&self, window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
        let t = &self.typing;
        let tab = self.active_tab().filter(|tab| tab.path == t.path)?;
        let (call, help) = (t.call.clone()?, t.help.clone().filter(|h| !h.signatures.is_empty())?);
        if !tab.editor.focus_handle(cx).is_focused(window) {
            return None;
        }
        let build = move |_: &mut Window, cx: &mut App| explain(&help, call.argument, cx);
        Some(deferred(AboveLine { editor: tab.editor.downgrade(), open: call.open, build: Box::new(build), content: None }))
    }
}

fn explain(help: &Help, argument: usize, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let ix = help.shown(argument);
    let s = &help.signatures[ix];
    let [before, at, after] = s.parts(argument).map(|p| SharedString::from(p.to_string()));
    let whole = gpui::StyledText::new(format!("{before}{at}{after}"))
        .with_highlights([(before.len()..before.len() + at.len(), gpui::HighlightStyle { color: Some(theme.primary), font_weight: Some(gpui::FontWeight::BOLD), ..Default::default() })]);
    let about = s.parameter(argument).and_then(|p| s.about.get(p)).map(|a| brief(a)).filter(|a| !a.is_empty());
    let doc = Some(brief(&s.doc)).filter(|d| !d.is_empty());
    let many = help.signatures.len();
    v_flex()
        .popover_style(cx)
        .max_w(px(620.))
        .px_2()
        .py_1()
        .gap_0p5()
        .text_xs()
        .child(h_flex().items_start().gap_2()
            .child(div().min_w_0().font_family(MONO).child(whole))
            .when(many > 1, |d| d.child(div().flex_none().text_color(theme.muted_foreground).child(format!("{} of {many}", ix + 1)))))
        .children(about.into_iter().chain(doc).map(|text| div().text_color(theme.muted_foreground).child(text)))
        .into_any_element()
}

/// Stands above the line with the caret, or below it where there is no room.
struct AboveLine {
    editor: WeakEntity<EditorState>,
    open: usize,
    build: Box<dyn Fn(&mut Window, &mut App) -> AnyElement>,
    content: Option<AnyElement>,
}

/// Where a box of this size goes. `line` is the caret, and `x` where the call opens.
fn origin(line: Bounds<Pixels>, x: Pixels, size: Size<Pixels>, room: Size<Pixels>) -> Point<Pixels> {
    let above = line.top() - GAP - size.height;
    let y = if above >= px(0.) { above } else { line.bottom() + GAP };
    Point::new(x.min(room.width - size.width).max(px(0.)), y)
}

impl Element for AboveLine {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    /// Deferred, so the editor already knows where its caret is in this frame.
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let Some(editor) = self.editor.upgrade() else { return };
        let e = editor.read(cx);
        let Some(caret) = e.prepaint_caret_geometry() else { return };
        let top = Point::new(caret.cursor_bounds().origin.x, caret.cursor_bounds().origin.y + caret.scroll_offset().y);
        let line = Bounds::new(top, Size::new(px(1.), caret.line_height()));
        // Scrolled out of sight.
        if line.bottom() <= caret.input_bounds().top() || line.top() >= caret.input_bounds().bottom() {
            return;
        }
        // It stays where the call opens while the arguments grow.
        let x = e.range_to_bounds(&(self.open..self.open)).filter(|b| (b.top() - line.top()).abs() < caret.line_height() / 2.).map_or(line.left(), |b| b.left());
        let mut content = (self.build)(window, cx);
        let room = window.viewport_size();
        let size = content.layout_as_root(Size::new(AvailableSpace::Definite(room.width), AvailableSpace::Definite(room.height)), window, cx);
        content.prepaint_at(origin(line, x, size, room), window, cx);
        self.content = Some(content);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        if let Some(content) = &mut self.content {
            content.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_starts_with_its_parenthesis_and_each_comma() {
        assert!(starts("pinMode(") && starts("pinMode(2,") && starts("pinMode(2, "));
        assert!(!starts("pinMode(2") && !starts("") && !starts("f(2)"));
    }

    #[test]
    fn only_the_first_words_of_an_explanation_are_shown() {
        assert_eq!(brief("```cpp\nint f();\n```\n\nSets `INPUT`\nor **not**.\n\nMore."), "Sets INPUT or not.");
        assert_eq!(brief(""), "");
    }

    #[test]
    fn the_box_stays_in_the_window() {
        let line = |y: f32| Bounds::new(Point::new(px(300.), px(y)), Size::new(px(1.), px(20.)));
        let (size, room) = (Size::new(px(200.), px(40.)), Size::new(px(400.), px(300.)));
        assert_eq!(origin(line(100.), px(50.), size, room), Point::new(px(50.), px(56.)));
        assert_eq!(origin(line(10.), px(390.), size, room), Point::new(px(200.), px(34.)));
    }
}
