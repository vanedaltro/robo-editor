//! The list of parts beside the drawing.

use super::paint::{Brush, Inks};
use crate::schematic::{Schem, ask_block};
use crate::schematic::quick::{Thing, choices, label_name};
use crate::schematic::stage::{Ghost, Tool};
use crate::theme::MONO;
use gpui::prelude::*;
use gpui::{Context, Entity, IntoElement, MouseButton, Render, SharedString, Subscription, Window, canvas, div, point, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use solder_core::schematic::block::{self, LANGUAGES};
use solder_core::schematic::draw::{self, Drawn, Side, What};
use solder_core::schematic::{Label, LabelKind, Library, Part};

pub struct Palette {
    schem: Entity<Schem>,
    _changes: Subscription,
}

impl Palette {
    pub fn new(schem: Entity<Schem>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&schem, |_, _, cx| cx.notify());
        Self { schem, _changes: changes }
    }
    pub fn of(&self) -> &Entity<Schem> {
        &self.schem
    }

    fn row(&self, thing: Thing, title: SharedString, note: SharedString, library: &Library, armed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let taken = thing.clone();
        h_flex()
            .id(SharedString::from(format!("{title}{note}")))
            .mx_1()
            .px_2()
            .h(px(32.))
            .gap_2()
            .rounded(theme.radius)
            .cursor_pointer()
            .when(armed, |d| d.bg(theme.list_active))
            .hover(|d| d.bg(theme.list_hover))
            .child(picture(&thing, library, cx))
            .child(div().min_w_0().truncate().child(title))
            .child(div().flex_1().min_w_0().truncate().font_family(MONO).text_xs().text_color(theme.muted_foreground).child(note))
            // On the press, so that it can be dragged onto the drawing.
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                window.prevent_default();
                this.schem.update(cx, |s, cx| {
                    s.take(&taken, window, cx);
                    s.carried = true;
                });
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.schem.update(cx, |s, _| s.carried = false)))
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.schem.read(cx);
        let (library, search) = (s.stage.ed.library().clone(), s.search.clone());
        let typed = search.read(cx).value();
        let armed = match &s.stage.tool {
            Tool::Place(Ghost::Part(p)) => p.symbol.clone(),
            _ => String::new(),
        };
        let muted = cx.theme().muted_foreground;
        let heading = |text: &str| div().px_3().pt_3().pb_1().text_xs().text_color(muted).child(text.to_string()).into_any_element();
        let mut rows = Vec::new();
        if typed.trim().is_empty() {
            rows.push(heading("Connections"));
            for kind in [LabelKind::Ground, LabelKind::Power, LabelKind::Net, LabelKind::Input, LabelKind::Output, LabelKind::Port] {
                rows.push(self.row(Thing::Label(kind, String::new()), label_name(kind).into(), "".into(), &library, false, cx).into_any_element());
            }
            let part = |id: &str| Thing::Part { symbol: id.into(), value: String::new(), params: Vec::new() };
            let mut group = "";
            for s in Library::builtin() {
                if s.group != group {
                    group = s.group;
                    rows.push(heading(group));
                }
                // What tells the sources apart comes last in their names, where there is no room for it.
                let name = s.name.replace("Voltage source, ", "V ").replace("Current source, ", "I ");
                rows.push(self.row(part(&s.id), name.into(), "".into(), &library, armed == s.id, cx).into_any_element());
            }
            rows.push(heading("This schematic"));
            for s in library.own() {
                rows.push(self.row(part(&s.id), s.name.clone().into(), "".into(), &library, armed == s.id, cx).into_any_element());
            }
            rows.push(self.row(Thing::Note(String::new()), "Text".into(), "".into(), &library, false, cx).into_any_element());
            rows.push(self.row(Thing::Directive(String::new()), "SPICE line".into(), "".into(), &library, false, cx).into_any_element());
            let theme = cx.theme();
            rows.push(
                h_flex()
                    .id("new-sheet")
                    .mx_1()
                    .px_2()
                    .h(px(32.))
                    .gap_2()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(div().w(px(34.)).flex().justify_center().child(Icon::new(IconName::Plus).small().text_color(muted)))
                    .child("New sheet")
                    .on_click(cx.listener(|this, _, window, cx| this.schem.update(cx, |s, cx| s.new_sheet(window, cx))))
                    .into_any_element(),
            );
            let schem = self.schem.downgrade();
            let plus = |text: &'static str| h_flex().w_full().gap_2().child(div().w(px(34.)).flex().justify_center().child(Icon::new(IconName::Plus).small().text_color(muted))).child(text);
            let new = Button::new("new-block").ghost().w_full().h(px(32.)).px_2().child(plus("New block")).tooltip("A module of your own in Verilog or a relative of it");
            rows.push(div().mx_1().child(new.dropdown_menu({
                let schem = schem.clone();
                move |menu, _, _| {
                    LANGUAGES.into_iter().fold(menu, |menu, l| {
                        let schem = schem.clone();
                        menu.item(PopupMenuItem::new(format!("{}: {}", block::title(l), block::about(l))).on_click(move |_, window, cx| {
                            let schem = schem.clone();
                            ask_block(l, window, cx, move |line, window, cx| schem.update(cx, |s, cx| s.new_block(l, line, window, cx)).unwrap_or(Ok(())));
                        }))
                    })
                }
            })).into_any_element());
            let file = Button::new("part-file").ghost().w_full().h(px(32.)).px_2().child(plus("Part from a file")).tooltip("A module in Verilog or Verilog-A, or a .subckt, from a file beside this schematic");
            rows.push(div().mx_1().child(file.dropdown_menu(move |menu, _, cx| {
                let files = schem.upgrade().map(|s| s.read(cx).part_files()).unwrap_or_default();
                if files.is_empty() {
                    return menu.item(PopupMenuItem::new("No .v, .va or .lib file is in this folder").disabled(true));
                }
                files.into_iter().fold(menu.scrollable(true).max_h(px(320.)), |menu, f| {
                    let schem = schem.clone();
                    menu.item(PopupMenuItem::new(f.clone()).on_click(move |_, window, cx| {
                        let _ = schem.update(cx, |s, cx| s.add_file(&f, window, cx));
                    }))
                })
            })).into_any_element());
        } else {
            let found = choices(&library, &typed);
            if found.is_empty() {
                rows.push(div().p_3().text_xs().text_color(muted).child("Nothing fits. Try a value, a type or a word").into_any_element());
            }
            for c in found {
                rows.push(self.row(c.thing, c.title.into(), c.note.into(), &library, false, cx).into_any_element());
            }
        }
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .child(div().p_2().flex_none().child(Input::new(&search).small().cleanable(true).prefix(Icon::new(IconName::Search).xsmall().text_color(muted))))
            .child(v_flex().flex_1().min_h_0().pb_3().overflow_y_scrollbar().children(rows))
    }
}

/// The thing itself, drawn small.
pub fn picture(thing: &Thing, library: &Library, cx: &gpui::App) -> impl IntoElement + use<> {
    const WIDE: f32 = 34.;
    const HIGH: f32 = 26.;
    let drawn: Vec<Drawn> = match thing {
        Thing::Part { symbol, .. } => {
            // Texts are not readable at this size.
            let part = Part { symbol: symbol.clone(), ..Part::default() };
            library.get(symbol).map(|s| draw::shapes(s, &part)).unwrap_or_default().into_iter().map(|s| Drawn { id: 0, ink: draw::Ink::Symbol, what: What::Shape(s) }).collect()
        }
        Thing::Label(kind, _) => draw::label(&Label { kind: *kind, text: if *kind == LabelKind::Net { "net".into() } else { "a".into() }, ..Label::default() }),
        Thing::Note(_) | Thing::Directive(_) => Vec::new(),
    };
    let letters = match thing { Thing::Note(_) => "Aa", Thing::Directive(_) => ".sp", Thing::Label(LabelKind::Net, _) => "net", _ => "" };
    let inks = Inks::of(cx);
    canvas(|_, _, _| {}, move |b, _, window, cx| {
        let points = drawn.iter().flat_map(|d| match &d.what {
            What::Shape(solder_core::schematic::symbols::Shape::Line(p) | solder_core::schematic::symbols::Shape::Fill(p)) => p.clone(),
            What::Shape(solder_core::schematic::symbols::Shape::Circle { x, y, r } | solder_core::schematic::symbols::Shape::Arc { x, y, r, .. }) => vec![(x - r, y - r), (x + r, y + r)],
            _ => Vec::new(),
        });
        let (l, t, r, bottom) = points.fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |s, p| (s.0.min(p.0), s.1.min(p.1), s.2.max(p.0), s.3.max(p.1)));
        let middle = b.origin + point(px(WIDE / 2.), px(HIGH / 2.));
        window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| {
            if !letters.is_empty() {
                let mut brush = Brush { window, cx, origin: middle, zoom: 1. };
                return brush.text((0., 0.), letters, 11., Side::Centre, inks.label, None);
            }
            if l > r {
                return;
            }
            let zoom = ((WIDE - 4.) / (r - l).max(0.1)).min((HIGH - 4.) / (bottom - t).max(0.1)).min(8.);
            let origin = middle - point(px((l + r) / 2. * zoom), px((t + bottom) / 2. * zoom));
            let mut brush = Brush { window, cx, origin, zoom };
            let c = if drawn.first().is_some_and(|d| d.ink == draw::Ink::Label) { inks.label } else { inks.symbol };
            let shapes = || drawn.iter().filter_map(|d| match &d.what { What::Shape(s) => Some(s), _ => None });
            brush.strokes(shapes(), 1.2, c);
            brush.fills(shapes(), c);
        });
    })
    .flex_none()
    .w(px(WIDE))
    .h(px(HIGH))
}
