//! The card with what can be set on the selection.

use super::*;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use solder_core::schematic::LabelKind;
use solder_core::schematic::edit::Align;
use solder_core::schematic::models;
use solder_core::schematic::symbols::FieldKind;
use solder_core::spice::value;
use std::cell::Cell;
use std::rc::Rc;

impl Schem {
    pub(super) fn render_fields(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.stage.ed.selection.len();
        if count == 0 || self.stage.moving() {
            return None;
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let card = v_flex()
            .key_context("SchematicField")
            .absolute()
            .top(px(10.))
            .right(px(10.))
            .w(px(236.))
            .max_h(gpui::relative(0.86))
            .p_3()
            .gap_2()
            .occlude()
            .rounded(theme.radius)
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_md();
        let tool = |id: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon);
        let buttons = h_flex()
            .child(tool("turn", IconName::RotateCw).tooltip("Turn (R)").on_click(cx.listener(|this, _, window, cx| { this.act(window, cx, |s| s.turn(false)); })))
            .child(tool("mirror", IconName::FlipHorizontal2).tooltip("Mirror (X)").on_click(cx.listener(|this, _, window, cx| { this.act(window, cx, |s| s.turn(true)); })))
            .child(tool("duplicate", IconName::Copy).tooltip_with_action("Duplicate", &Duplicate, Some("Schematic")).on_click(cx.listener(|this, _, window, cx| this.duplicate(window, cx))))
            .child(tool("remove", IconName::Trash).tooltip("Remove (Delete)").on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))));
        let head = |title: String| h_flex().justify_between().gap_1().child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title));

        let sheet = self.stage.ed.sheet().clone();
        let Some(id) = self.single() else {
            let wires = self.stage.ed.selection.iter().filter(|id| sheet.wire(**id).is_some()).count();
            // The wires and names of one net are chosen by a double click, or from the text.
            let chosen: Vec<Hit> = self.stage.ed.selection.iter().map(|id| if sheet.label(*id).is_some() { Hit::Label(*id) } else if sheet.wire(*id).is_some() { Hit::Wire(*id) } else { Hit::Part(*id) }).collect();
            let nets: std::collections::HashSet<_> = chosen.iter().map(|h| self.stage.net_of(*h)).collect();
            let whole = if nets.len() == 1 && !nets.contains(&None) { self.stage.called(chosen[0]) } else { None };
            let align = |id: &'static str, label: &'static str, how: Align| Button::new(id).outline().xsmall().label(label).on_click(cx.listener(move |this, _, window, cx| this.align(how, window, cx)));
            let parts = if whole.is_some() { 0 } else { count - wires };
            return Some(card.child(head(whole.unwrap_or(format!("{count} selected"))).child(buttons)).when(parts > 1, |d| {
                d.child(div().text_xs().text_color(muted).child("Line up")).child(h_flex().flex_wrap().gap_1()
                    .child(align("al", "Left", Align::Left)).child(align("ac", "Centre", Align::Centre)).child(align("ar", "Right", Align::Right))
                    .child(align("at", "Top", Align::Top)).child(align("am", "Middle", Align::Middle)).child(align("ab", "Bottom", Align::Bottom)))
            }).into_any_element());
        };
        let input = |key: &str| self.fields.inputs.iter().find(|i| i.0 == key).map(|i| i.1.clone());
        let label = |text: String| div().text_xs().text_color(muted).child(text);
        let findings: Vec<_> = self.stage.ed.findings().iter().filter(|f| f.ids.contains(&id)).map(|f| {
            div().text_xs().text_color(if f.severity == Severity::Error { theme.danger } else { theme.warning }).child(f.message.clone())
        }).collect();

        let Some(part) = sheet.part(id) else {
            let kind = sheet.label(id).map(|l| l.kind);
            let title = match kind {
                Some(k) => crate::schematic::quick::label_name(k).to_string(),
                None if sheet.wire(id).is_some() => self.stage.called(Hit::Wire(id)).unwrap_or("Wire".into()),
                None if sheet.notes.iter().any(|n| n.id == id) => "Text".into(),
                None => "SPICE line".into(),
            };
            let kinds = kind.filter(|k| *k != LabelKind::Ground).map(|now| {
                h_flex().flex_wrap().gap_1().children([LabelKind::Net, LabelKind::Power, LabelKind::Input, LabelKind::Output, LabelKind::Port].into_iter().map(|k| {
                    Button::new(("kind", k as usize)).outline().xsmall().selected(k == now).label(crate::schematic::quick::label_name(k)).on_click(cx.listener(move |this, _, window, cx| {
                        this.act(window, cx, |s| s.ed.edit(|s| s.sheets.iter_mut().flat_map(|s| &mut s.labels).filter(|l| l.id == id).for_each(|l| l.kind = k)));
                    }))
                }))
            });
            return Some(card.child(head(title).child(buttons)).children(input("text").map(|i| mono().child(Input::new(&i).small()))).children(kinds).children(findings).into_any_element());
        };

        let library = self.stage.ed.library().clone();
        let symbol = library.get(&part.symbol);
        let title = symbol.map_or("Unknown part".to_string(), |s| s.name.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(i) = input("name") {
            rows.push(row(label("Name".into()), mono().child(Input::new(&i).small())).into_any_element());
        }
        if let Some(i) = input("sheet") {
            rows.push(row(label("Sheet".into()), mono().child(Input::new(&i).small())).into_any_element());
            rows.push(Button::new("enter").outline().small().label("Open the sheet").icon(IconName::CornerDownRight).on_click(cx.listener(move |this, _, window, cx| { this.act(window, cx, |s| s.enter(id)); })).into_any_element());
        }
        for (n, f) in symbol.map(|s| s.fields.as_slice()).unwrap_or_default().iter().enumerate() {
            let now = symbol.map_or("", |s| s.get(part, &f.key)).to_string();
            let key = f.key.clone();
            let field = match (&f.kind, input(&f.key)) {
                (FieldKind::Choice(all), _) => {
                    let (all, weak) = (*all, cx.weak_entity());
                    let shown = all.iter().find(|c| c.1 == now).map_or(now.clone(), |c| c.0.to_string());
                    Button::new(("choice-of", n)).outline().small().w_full().dropdown_caret(true).label(shown).dropdown_menu(move |menu, _, _| {
                        all.iter().fold(menu, |menu, (shown, spice)| {
                            let (weak, key) = (weak.clone(), key.clone());
                            menu.item(PopupMenuItem::new(*shown).checked(*spice == now).on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| this.set_field(Some(id), &key, spice, window, cx));
                            }))
                        })
                    }).into_any_element()
                }
                (FieldKind::Model(kinds), Some(i)) => {
                    let (kinds, weak) = (*kinds, cx.weak_entity());
                    h_flex().gap_1().child(mono().flex_1().min_w_0().child(Input::new(&i).small())).child(
                        Button::new(("models", n)).outline().small().icon(IconName::ChevronDown).tooltip("Known types").dropdown_menu(move |menu, _, _| {
                            models::names(kinds).into_iter().fold(menu.scrollable(true).max_h(px(360.)), |menu, m| {
                                let (weak, key) = (weak.clone(), key.clone());
                                let name = m.0.to_string();
                                let shown = if m.1.is_empty() { name.clone() } else { format!("{name}  {}", m.1) };
                                menu.item(PopupMenuItem::new(shown).checked(name.eq_ignore_ascii_case(&now)).on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |this, cx| this.set_field(Some(id), &key, &name, window, cx));
                                }))
                            })
                        }),
                    ).into_any_element()
                }
                (FieldKind::Number, Some(i)) => {
                    // Braces hold an expression, which has no value before SPICE sees it.
                    let bad = !now.is_empty() && !now.starts_with(['{', '\'']) && value::parse(&now).is_none();
                    let input = Input::new(&i).small().suffix(div().text_xs().text_color(muted).child(f.unit));
                    let slider = crate::schematic::slide::slides(&now).map(|_| self.render_slider(id, f.key.clone(), n, cx));
                    v_flex().child(mono().child(if bad { input.border_color(theme.danger) } else { input })).children(slider).into_any_element()
                }
                (_, Some(i)) => mono().child(Input::new(&i).small()).into_any_element(),
                _ => continue,
            };
            rows.push(row(label(f.label.clone()), field).into_any_element());
        }
        let extra = self.render_extra(id, cx);
        Some(card.child(head(title).child(buttons)).child(v_flex().id("fields").min_h_0().overflow_y_scroll().gap_2().children(rows).children(extra).children(findings)).into_any_element())
    }

    /// Turns a value while the curves follow. It rests in the middle, which is the value now.
    fn render_slider(&self, part: u32, key: String, n: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let held = self.slide.as_ref().filter(|s| s.part == part && s.key == key);
        let (on, at) = (held.is_some(), held.map_or(0., |s| s.at));
        let (line, knob) = (theme.border, if on { theme.primary } else { theme.muted_foreground });
        let place = Rc::new(Cell::new(gpui::Bounds::default()));
        let (seen, weak) = (place.clone(), cx.weak_entity());
        div()
            .id(("slider", n))
            .h(px(16.))
            .cursor(CursorStyle::ResizeLeftRight)
            .tooltip(|window, cx| gpui_component::tooltip::Tooltip::new("Drag to change the value. After a run, the curves follow").build(window, cx))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                this.slide_from(part, &key, e.position.x.into(), f32::from(place.get().size.width) / 2., cx);
            }))
            .child(
                canvas(
                    move |b, _, _| seen.set(b),
                    move |b, _, window, _| {
                        let (w, y) = (b.size.width, b.origin.y + b.size.height / 2.);
                        let middle = b.origin.x + w / 2.;
                        let mut bar = |x, long, high: f32, c| window.paint_quad(gpui::fill(gpui::Bounds::new(gpui::point(x, y - px(high / 2.)), gpui::size(long, px(high))), c).corner_radii(px(high / 2.)));
                        bar(b.origin.x, w, 2., line);
                        let x = middle + (w / 2. - px(5.)) * at;
                        bar(middle.min(x), (x - middle).abs(), 2., knob);
                        bar(x - px(5.), px(10.), 10., knob);
                        if on {
                            // The mouse may leave the slider while it is held.
                            let mover = weak.clone();
                            window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    let _ = mover.update(cx, |this, cx| if e.pressed_button.is_some() { this.slide_to(e.position.x.into(), window, cx) } else { this.slide_end(cx) });
                                    cx.stop_propagation();
                                }
                            });
                            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    let _ = weak.update(cx, |this, cx| this.slide_end(cx));
                                }
                            });
                        }
                    },
                )
                .size_full(),
            )
    }

    /// What a simulation says about the part.
    fn render_extra(&mut self, id: u32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let facts = self.facts(id);
        if facts.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let faded = self.stale();
        Some(
            v_flex()
                .pt_2()
                .gap_1()
                .border_t_1()
                .border_color(theme.border)
                .text_xs()
                .when(faded, |d| d.opacity(0.5))
                .children(facts.into_iter().map(|(what, value)| h_flex().justify_between().child(div().text_color(theme.muted_foreground).child(what)).child(mono().child(value))))
                .into_any_element(),
        )
    }
}

fn row(label: impl IntoElement, field: impl IntoElement) -> impl IntoElement {
    h_flex().gap_2().child(div().w(px(74.)).flex_none().child(label)).child(div().flex_1().min_w_0().child(field))
}
