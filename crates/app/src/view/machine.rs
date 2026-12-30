//! Draws the editor for state machines. What it does is in `crate::machine`.

use super::schematic::paint::{Brush, Inks};
use super::mono;
use crate::machine::*;
use crate::theme::MONO;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, BorderStyle, Bounds, Context, CursorStyle, FontWeight, Hsla, IntoElement, MouseButton, PathBuilder, Pixels, Render, SharedString, TextAlign, TextRun, Window,
    canvas, div, fill, font, point, px, quad, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor as CodeEditor, Input};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, h_resizable, resizable_panel, v_flex, v_resizable};
use gpui_kit_assets::IconName;
use solder_core::machine::check::Severity;
use solder_core::machine::draw::{self, Area, Item, Point};
use solder_core::machine::{ANY, Language, Machine, Style};
use std::collections::BTreeSet;

struct Picture {
    machine: Machine,
    selected: BTreeSet<Item>,
    hover: Option<Item>,
    wrong: Vec<Item>,
    /// A transition that is being drawn.
    pulled: Option<(String, Point)>,
    /// The state of the running program, the transition that led to it, and how lit that is.
    live: Option<(usize, Option<usize>, f32)>,
    inks: Inks,
    zoom: f32,
    pan: (f32, f32),
}

impl Picture {
    fn text(b: &mut Brush, at: Point, text: &str, letters: f32, middle: bool, bold: bool, family: &'static str, color: Hsla, behind: Option<Hsla>) {
        // Letters this small are noise.
        if letters < 4.5 || text.is_empty() {
            return;
        }
        let text = SharedString::from(text.to_string());
        let mut font = font(family);
        if bold {
            font.weight = FontWeight::SEMIBOLD;
        }
        let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
        let line = b.window.text_system().shape_line(text, px(letters), &[run], None);
        let high = px((letters * 1.3).round());
        let mut start = b.to((at[0], at[1])) - point(px(0.), high / 2.);
        if middle {
            start.x -= line.width() / 2.;
        }
        if let Some(c) = behind {
            let area = Bounds::new(start - point(px(5.), px(1.)), size(line.width() + px(10.), high + px(2.)));
            b.window.paint_quad(fill(area, c).corner_radii(px(4.)));
        }
        let _ = line.paint(start, high, TextAlign::Left, None, b.window, b.cx);
    }

    fn line(b: &mut Brush, points: &[Point], width: f32, color: Hsla) {
        let mut path = PathBuilder::stroke(px(width));
        for (i, p) in points.iter().enumerate() {
            let p = b.to((p[0], p[1]));
            if i == 0 { path.move_to(p) } else { path.line_to(p) }
        }
        if let Ok(p) = path.build() {
            b.window.paint_path(p, color);
        }
    }

    fn head(b: &mut Brush, tip: [Point; 3], color: Hsla) {
        let mut path = PathBuilder::fill();
        for (i, p) in tip.iter().enumerate() {
            let p = b.to((p[0], p[1]));
            if i == 0 { path.move_to(p) } else { path.line_to(p) }
        }
        path.close();
        if let Ok(p) = path.build() {
            b.window.paint_path(p, color);
        }
    }

    fn area(b: &Brush, a: Area) -> Bounds<Pixels> {
        Bounds::new(b.to((a.x, a.y)), size(px(a.w * b.zoom), px(a.h * b.zoom)))
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let i = self.inks;
        let family = cx_family(cx);
        let mut b = Brush { window, cx, origin: bounds.origin + point(px(self.pan.0), px(self.pan.1)), zoom: self.zoom };
        let z = self.zoom;
        self.grid(bounds, &mut b);
        let m = &self.machine;
        let arrows = draw::arrows(m);
        let line = (1.6 * z).clamp(1., 3.);
        let lit = |item: &Item| self.selected.contains(item) || self.hover.as_ref() == Some(item);
        for (ix, a) in arrows.iter().enumerate() {
            let Some(a) = a else { continue };
            let item = Item::Transition(ix);
            let mut color = if self.wrong.contains(&item) { i.danger } else if lit(&item) { i.accent } else { i.symbol.opacity(0.75) };
            let mut wide = if self.selected.contains(&item) { line + 1.2 } else { line };
            if let Some((_, Some(way), share)) = self.live
                && way == ix
                && share > 0.
            {
                (color, wide) = (i.lit, line + 3. * share);
            }
            Self::line(&mut b, &a.points, wide, color);
            Self::head(&mut b, draw::tip(a, 11.), color);
        }
        for (ix, s) in m.states.iter().enumerate() {
            let a = draw::area(s);
            let item = Item::State(s.name.clone());
            let runs = self.live.is_some_and(|l| l.0 == ix);
            let edge = if runs { i.lit } else if self.wrong.contains(&item) { i.danger } else if lit(&item) { i.accent } else { i.name.opacity(0.7) };
            let inside = if runs { i.faint(i.lit, 0.22) } else { i.body };
            let wide = if runs || self.selected.contains(&item) { 2. } else { 1.2 };
            let place = Self::area(&b, a);
            b.window.paint_quad(quad(place, px(10. * z), inside, px(wide), edge, BorderStyle::Solid));
            if s.name == m.start {
                // An arrow from a dot leads to the first state, as in every drawing of this kind.
                let (x, y) = (a.x, a.y + 17.);
                let dot = b.to((x - 34., y));
                let r = px(5. * z);
                b.window.paint_quad(fill(Bounds::new(dot - point(r, r), size(r * 2., r * 2.)), i.symbol).corner_radii(r));
                Self::line(&mut b, &[[x - 30., y], [x - 8., y]], line, i.symbol);
                Self::head(&mut b, [[x - 1., y], [x - 11., y - 5.], [x - 11., y + 5.]], i.symbol);
            }
            let lines = draw::lines(s);
            Self::text(&mut b, [a.center()[0], a.y + if lines.is_empty() { a.h / 2. } else { 17. }], &s.name, 14.5 * z, true, true, family, if runs { i.lit } else { i.symbol }, None);
            for (n, (word, code)) in lines.iter().enumerate() {
                let y = a.y + draw::HEAD + 8. + n as f32 * draw::LINE;
                Self::text(&mut b, [a.x + 10., y], word, 10.5 * z, false, false, family, i.name, None);
                Self::text(&mut b, [a.x + 54., y], code, 11. * z, false, false, MONO, i.value, None);
            }
        }
        if let Some(a) = draw::any_area(m) {
            let edge = if lit(&Item::Any) { i.accent } else { i.name };
            let place = Self::area(&b, a);
            b.window.paint_quad(quad(place, px(17. * z), i.faint(i.name, 0.25), px(1.2), edge, BorderStyle::Solid));
            Self::text(&mut b, a.center(), "Any state", 12.5 * z, true, true, family, i.symbol, None);
        }
        for (ix, a) in arrows.iter().enumerate() {
            let Some(a) = a else { continue };
            let (t, item) = (&m.transitions[ix], Item::Transition(ix));
            // Which one is tried first matters where there is more than one.
            let rivals = m.transitions.iter().filter(|o| o.from == t.from).count();
            let rank = m.transitions[..=ix].iter().filter(|o| o.from == t.from).count();
            let label = self.machine.line(t);
            let label = if rivals > 1 { format!("{rank}  {label}") } else { label };
            let color = if self.wrong.contains(&item) { i.danger } else if lit(&item) { i.accent } else { i.symbol };
            Self::text(&mut b, a.label, label.trim_end(), 12. * z, true, false, family, color, Some(i.back));
        }
        if self.pulled.is_none() {
            let shown = m.states.iter().map(|s| (Item::State(s.name.clone()), draw::area(s))).chain(draw::any_area(m).map(|a| (Item::Any, a)));
            for (_, a) in shown.filter(|(item, _)| lit(item)) {
                for h in Mach::handles(a) {
                    let (at, r) = (b.to((h[0], h[1])), px(4.5));
                    b.window.paint_quad(quad(Bounds::new(at - point(r, r), size(r * 2., r * 2.)), r, i.back, px(1.5), i.accent, BorderStyle::Solid));
                }
            }
        }
        if let Some((from, to)) = &self.pulled
            && let Some(a) = draw::end_area(m, from)
        {
            let c = a.center();
            Self::line(&mut b, &[c, *to], line, i.accent);
            let (dx, dy) = (to[0] - c[0], to[1] - c[1]);
            let l = dx.hypot(dy).max(1.);
            Self::head(&mut b, draw::tip(&draw::Arrow { points: vec![c, *to], label: c, heading: [dx / l, dy / l] }, 11.), i.accent);
        }
    }

    fn grid(&self, bounds: Bounds<Pixels>, b: &mut Brush) {
        let step = 40. * self.zoom;
        if step < 14. {
            return;
        }
        let (w, h): (f32, f32) = (bounds.size.width.into(), bounds.size.height.into());
        let mut y = self.pan.1.rem_euclid(step);
        while y < h {
            let mut x = self.pan.0.rem_euclid(step);
            while x < w {
                let at = bounds.origin + point(px(x), px(y));
                b.window.paint_quad(fill(Bounds::new(at, size(px(1.5), px(1.5))), self.inks.grid));
                x += step;
            }
            y += step;
        }
    }
}

/// The letters of the window.
fn cx_family(cx: &App) -> &'static str {
    // Fonts are asked for by a name that stays.
    if cx.theme().font_family.as_ref() == "IBM Plex Sans" { "IBM Plex Sans" } else { ".SystemUIFont" }
}

impl Render for Mach {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.glide(window);
        let canvas = self.render_canvas(cx);
        let form = self.render_form(cx);
        let code = self.render_code(cx);
        div().size_full().key_context("MachineTab").on_action(cx.listener(Self::undo)).on_action(cx.listener(Self::redo)).child(
            h_resizable("machine-and-form")
                .child(resizable_panel().child(canvas))
                .child(resizable_panel().size(px(390.)).size_range(px(260.)..px(900.)).child(
                    v_resizable("form-and-code").child(resizable_panel().child(form)).child(resizable_panel().child(code)))))
    }
}

impl Mach {
    fn picture(&self, cx: &App) -> Picture {
        let m = self.ed.machine();
        let live = self.live.map(|(now, before, since)| {
            let name = |ix: usize| m.states.get(ix).map(|s| s.name.as_str());
            let way = before.and_then(|b| m.transitions.iter().position(|t| Some(t.to.as_str()) == name(now) && (Some(t.from.as_str()) == name(b)))
                .or_else(|| m.transitions.iter().position(|t| Some(t.to.as_str()) == name(now) && t.from == ANY)));
            (now, way, 1. - (since.elapsed().as_secs_f32() / FLASH.as_secs_f32()).min(1.))
        });
        let wrong = self.findings.iter().filter(|f| f.severity == Severity::Error).filter_map(|f| match &f.about {
            solder_core::machine::check::About::State(n) => Some(Item::State(n.clone())),
            solder_core::machine::check::About::Transition(ix) => Some(Item::Transition(*ix)),
            _ => None,
        }).collect();
        Picture {
            machine: m.clone(), selected: self.ed.selected.clone(), hover: self.hover.clone(), wrong, live,
            pulled: match &self.drag { Some(Drag::Connect(from, to)) => Some((from.clone(), *to)), _ => None },
            inks: Inks::of(cx), zoom: self.camera.zoom / UNIT, pan: self.camera.pan,
        }
    }

    fn render_canvas(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let picture = self.picture(cx);
        let (bounds, first, weak) = (self.bounds.clone(), self.wants_fit(), cx.weak_entity());
        let drawing = canvas(
            move |b, window, _| {
                if bounds.replace(b).size != b.size || first {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| this.sized(cx));
                    });
                }
            },
            move |b, _, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| picture.paint(b, window, cx));
            },
        ).size_full();
        let cursor = match (&self.drag, &self.hover) {
            (Some(Drag::Pan(_) | Drag::Move(_)), _) => CursorStyle::ClosedHand,
            (Some(Drag::Connect(..)), _) => CursorStyle::Crosshair,
            _ if self.connecting => CursorStyle::Crosshair,
            (_, Some(_)) => CursorStyle::PointingHand,
            _ => CursorStyle::Arrow,
        };
        let stage = div()
            .id("machine")
            .key_context("Machine")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(|this, _: &Fit, _, cx| this.fit(cx)))
            .on_key_down(cx.listener(Self::key))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .on_pinch(cx.listener(Self::pinch))
            .child(drawing);
        let theme = cx.theme();
        let tool = |id: &'static str, icon: IconName, tip: &'static str| Button::new(id).ghost().small().icon(icon).tooltip(tip);
        let (undo, redo) = self.ed.can();
        let language = self.ed.machine().language;
        let tongue = |id: &'static str, label: &'static str, of: Language| {
            Button::new(id).ghost().small().label(label).selected(language == of).on_click(cx.listener(move |this, _, window, cx| this.set_language(of, window, cx)))
        };
        let bar = h_flex()
            .absolute().top(px(10.)).left(px(10.)).p_0p5().gap_0p5()
            .rounded(theme.radius).bg(theme.popover).border_1().border_color(theme.border)
            .child(tool("add-state", IconName::Plus, "Add a state (S, or a double click)").label("State").on_click(cx.listener(|this, _, window, cx| this.add_state_somewhere(window, cx))))
            .child(tool("add-transition", IconName::Spline, "Draw a transition (T): press on a state and drag to another one. Or drag from the circles at its edge.").label("Transition").selected(self.connecting).on_click(cx.listener(|this, _, _, cx| {
                this.connecting = !this.connecting;
                cx.notify();
            })))
            .child(tool("add-any", IconName::Zap, "Transitions from here leave every state, such as for an emergency stop").label("Any state").on_click(cx.listener(|this, _, window, cx| this.add_any(window, cx))))
            .child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border))
            .child(tool("undo", IconName::Undo2, "Undo").disabled(!undo).on_click(cx.listener(|this, _, window, cx| this.undo(&crate::bench::Undo, window, cx))))
            .child(tool("redo", IconName::Redo2, "Redo").disabled(!redo).on_click(cx.listener(|this, _, window, cx| this.redo(&crate::bench::Redo, window, cx))))
            .child(tool("arrange", IconName::Workflow, "Arrange the states").on_click(cx.listener(|this, _, window, cx| this.arrange(window, cx))))
            .child(tool("fit", IconName::Maximize, "Show everything (F)").on_click(cx.listener(|this, _, _, cx| this.fit(cx))))
            .child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border))
            .child(tongue("cpp", "C++", Language::Cpp))
            .child(tongue("c", "C", Language::C))
            .child(tongue("sv", "SystemVerilog", Language::SystemVerilog).tooltip("A chip for the breadboard and for schematics"))
            .when(language == Language::SystemVerilog, |d| {
                let now = self.ed.machine().style;
                let style = |id: &'static str, of: Style, about: &'static str| Button::new(id).ghost().small().label(id).selected(now == of).tooltip(about)
                    .on_click(cx.listener(move |this, _, window, cx| this.set_style(of, window, cx)));
                d.child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border))
                    .child(style("Moore", Style::Moore, "The outputs depend only on the state"))
                    .child(style("Mealy", Style::Mealy, "The outputs depend on the state and, at once, on the inputs"))
            });
        let hint = match (&self.drag, self.connecting) {
            (Some(Drag::Connect(..)), _) => "Let go on a state, or in free space for a new one",
            (_, true) => "Press on a state and drag to where it leads",
            _ if self.ed.machine().transitions.is_empty() => "Double click for a state. Drag from a circle at its edge to draw a transition.",
            _ => "",
        };
        let findings = v_flex().absolute().bottom(px(10.)).left(px(10.)).max_w(px(560.)).gap_0p5().text_xs()
            .children(self.findings.iter().take(4).enumerate().map(|(ix, f)| {
                let color = match f.severity { Severity::Error => theme.danger, Severity::Warning => theme.warning, Severity::Hint => theme.muted_foreground };
                let about = f.about.clone();
                div().id(("finding", ix)).px_2().py_0p5().rounded(theme.radius).bg(theme.popover).text_color(color).cursor_pointer().child(f.message.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.open(&about, window, cx)))
            }))
            .when(self.findings.len() > 4, |d| d.child(div().px_2().text_color(theme.muted_foreground).child(format!("and {} more", self.findings.len() - 4))));
        div().relative().size_full().overflow_hidden().bg(theme.background)
            .child(stage)
            .child(bar)
            .when(!hint.is_empty(), |d| d.child(div().absolute().top(px(54.)).left(px(12.)).text_xs().text_color(theme.muted_foreground).child(hint)))
            .child(findings)
            .into_any_element()
    }

    fn render_field(&self, field: Field, label: &'static str, about: &'static str, height: f32, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let input = match self.field(field)? {
            Box_::Line(i) => Input::new(&i).small().into_any_element(),
            Box_::Code(e) => div().h(px(height)).border_1().border_color(theme.input).rounded(theme.radius).overflow_hidden()
                .child(CodeEditor::new(&e).bordered(false).appearance(false).size_full()).into_any_element(),
        };
        Some(v_flex().gap_1()
            .child(h_flex().gap_2().items_baseline().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label)).child(div().text_xs().text_color(theme.muted_foreground).child(about)))
            .child(input).into_any_element())
    }

    fn render_form(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let m = self.ed.machine();
        let (chip, mealy) = (m.language == Language::SystemVerilog, m.style == Style::Mealy);
        let or = |code: &'static str, module: &'static str| if chip { module } else { code };
        let field = |f, label, about, height| self.render_field(f, label, about, height, cx);
        let refused = self.refused.clone().map(|why| div().text_xs().text_color(theme.danger).child(why));
        let title = |t: String| div().font_weight(FontWeight::SEMIBOLD).child(t);
        let body = v_flex().gap_3();
        let body = match &self.form {
            _ if self.ed.selected.len() > 1 => body.child(title(format!("{} things are selected", self.ed.selected.len()))).child(div().text_color(muted).child("Drag them, move them with the arrow keys, or press Delete.")),
            Some(Item::State(name)) => {
                let first = m.start == *name;
                let own = name.clone();
                body.child(h_flex().justify_between().child(title("State".into())).child(
                        Button::new("first").outline().xsmall().label(if first { "First state" } else { "Make it the first" }).disabled(first)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let own = own.clone();
                                this.act(window, cx, |e| e.change("", |m| m.start = own));
                            }))))
                    .children(field(Field::Name, "Name", "", 0.)).children(refused)
                    .when(chip, |d| d.children(field(Field::Note, "Note", "a comment in the module", 0.)).children(field(Field::During, "During", "the outputs while it lasts", 78.)))
                    .children(field(Field::Enter, "Enter", or("once, when it begins", "variables, at the clock that begins it"), 78.))
                    .when(!chip, |d| d.children(field(Field::During, "During", "on every update() while it lasts", 64.)))
                    .children(field(Field::Exit, "Exit", or("once, when it ends", "variables, at the clock that ends it"), 52.))
                    .when(!chip, |d| d.children(field(Field::Note, "Note", "", 0.)))
            }
            Some(Item::Transition(ix)) => {
                let ix = *ix;
                let Some(t) = m.transitions.get(ix) else { return div().into_any_element() };
                let event = if t.event.is_empty() { "No event".to_string() } else { t.event.clone() };
                let (events, weak) = (m.events.clone(), cx.weak_entity());
                let choose = Button::new("event").outline().small().label(event).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                    let item = |label: String, value: String| {
                        let weak = weak.clone();
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            let value = value.clone();
                            let _ = weak.update(cx, |this, cx| this.act(window, cx, |e| e.change("", |m| if let Some(t) = m.transitions.get_mut(ix) { t.event = value })));
                        })
                    };
                    let menu = menu.item(item("No event".into(), String::new()));
                    if events.is_empty() {
                        return menu.item(PopupMenuItem::new("Add events in the form of the machine").disabled(true));
                    }
                    events.iter().fold(menu.separator(), |menu, e| menu.item(item(e.clone(), e.clone())))
                });
                let (rank, of) = self.ed.rank(ix).unwrap_or((1, 1));
                let order = |id: &'static str, icon: IconName, earlier: bool| Button::new(id).ghost().xsmall().icon(icon).disabled(if earlier { rank == 1 } else { rank == of })
                    .tooltip(if earlier { "Try it earlier" } else { "Try it later" })
                    .on_click(cx.listener(move |this, _, window, cx| this.act(window, cx, |e| e.reorder(ix, earlier))));
                body.child(title(format!("{} → {}", if t.from == ANY { "Any state" } else { &t.from }, t.to)))
                    .when(of > 1, |d| d.child(h_flex().gap_1().text_xs().text_color(muted).child(format!("Tried as number {rank} of {of}")).child(order("earlier", IconName::ChevronUp, true)).child(order("later", IconName::ChevronDown, false))))
                    .child(v_flex().gap_1().child(h_flex().gap_2().items_baseline().child(div().text_sm().font_weight(FontWeight::MEDIUM).child("On event")).child(div().text_xs().text_color(muted).child(or("when the program sent it", "when its input rises")))).child(h_flex().child(choose)))
                    .children(field(Field::When, "Only if", "this is true", 0.))
                    .children(field(Field::After, "After", "milliseconds in the state", 0.))
                    .when(!chip || mealy || !t.action.is_empty(), |d| d.children(field(Field::Action, "Do", or("on the way", "outputs, as soon as this is true"), 64.)))
                    .when(chip, |d| d.children(field(Field::Note, "Note", "a comment in the module", 0.)))
                    .child(div().text_xs().text_color(muted).child("All that is given has to be true. With nothing given, it happens at once."))
            }
            Some(Item::Any) => body.child(title("Any state".into())).child(div().text_color(muted).child("A transition from here leaves whatever state the machine is in. It is tried before the others. Drag from a circle at its edge to a state.")),
            None => body.child(title("Machine".into()))
                .children(field(Field::Name, "Name", or("of the class and the files", "of the module and its file"), 0.))
                .when(chip, |d| d.children(field(Field::Note, "Note", "a comment in the module", 0.)))
                .child(v_flex().gap_1()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Events"))
                    .child(h_flex().gap_1().flex_wrap().children(m.events.iter().enumerate().map(|(ix, e)| {
                        let e = e.clone();
                        Button::new(("event", ix)).outline().xsmall().label(e.clone()).icon(IconName::X).tooltip("Remove it, with its transitions")
                            .on_click(cx.listener(move |this, _, window, cx| this.act(window, cx, |ed| ed.remove_event(&e))))
                    }))))
                .children(field(Field::NewEvent, "New event", "press Enter", 0.)).children(refused)
                .children(field(Field::Inputs, "Inputs", "level[7:0] has eight bits", 0.))
                .children(field(Field::Outputs, "Outputs", "and what they are otherwise", 0.))
                .children(field(Field::Clock, "Clock", "beats in a second, for the times", 0.))
                .children(field(Field::Variables, "Variables", or("and functions of the machine", "that change with the clock"), 110.))
                .children(field(Field::Begin, "Begin", "once, before the first state", 58.))
                .children(field(Field::Includes, "Include", "headers that the code needs", 0.)),
        };
        div().size_full().key_context("MachineForm")
            .on_action(cx.listener(|this, _: &LeaveField, window, cx| window.focus(&this.focus, cx)))
            .bg(theme.sidebar)
            .child(div().size_full().overflow_y_scrollbar().child(body.p_3()))
            .into_any_element()
    }

    fn render_code(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let m = self.ed.machine();
        let file = solder_core::machine::write::file_name(m);
        let sound = solder_core::machine::check::is_sound(&self.findings);
        let tab = |id: &'static str, name: String, header: bool| {
            Button::new(id).ghost().xsmall().label(name).selected(self.header == header).on_click(cx.listener(move |this, _, window, cx| this.show_header(header, window, cx)))
        };
        v_flex().size_full().bg(theme.background)
            .child(h_flex().flex_none().h(px(32.)).px_2().gap_1().border_b_1().border_color(theme.border)
                .child(tab("source", format!("{file}.{}", match m.language { Language::C => "c", Language::Cpp => "cpp", Language::SystemVerilog => "sv" }), false))
                .when(m.language != Language::SystemVerilog, |d| d.child(tab("header", format!("{file}.h"), true)))
                .child(div().flex_1())
                .child(mono().text_xs().text_color(if sound { theme.muted_foreground } else { theme.danger }).child(if !sound { "not written until it is mended" } else if m.language == Language::SystemVerilog { "a chip in your parts when you save" } else { "written when you save" })))
            .child(div().flex_1().min_h_0().child(CodeEditor::new(&self.code).readonly(true).bordered(false).appearance(false).size_full()))
            .into_any_element()
    }
}
