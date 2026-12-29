//! Draws the schematic editor. What it does is in `crate::schematic`.

mod fields;
pub(super) mod paint;
mod palette;
mod simulate;
mod waves;

pub use palette::Palette;

use super::mono;
use crate::bench::{Redo, Undo};
use crate::schematic::probe::Probe;
use crate::schematic::stage::{Ghost, Tool, Words};
use crate::schematic::*;
use gpui::prelude::*;
use gpui::{AnyElement, Context, CursorStyle, FontWeight, IntoElement, MouseButton, Render, SharedString, Window, canvas, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor as CodeEditor, Input};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, h_resizable, resizable_panel, v_flex, v_resizable};
use gpui_kit_assets::IconName;
use paint::{Inks, Picture};
use solder_core::pins::Severity;
use solder_core::schematic::check::Rule;
use solder_core::schematic::draw::Ink;
use solder_core::schematic::edit::Hit;
use solder_core::schematic::netlist::Target;

/// A schematic drawn small, for choosing one.
pub fn thumbnail(example: Option<&'static solder_core::schematic::examples::Example>, cx: &gpui::App) -> impl IntoElement + use<> {
    use solder_core::schematic::{Library, draw, edit};
    let inks = Inks::of(cx);
    let (drawn, bounds) = match example.map(|e| (e.build)()) {
        Some(s) => {
            let (library, sheet) = (Library::of(&s), &s.sheets[0]);
            (draw::sheet(sheet, &library), edit::bounds(sheet, &library, &sheet.ids().collect()))
        }
        None => Default::default(),
    };
    let (l, t, r, b) = bounds.unwrap_or((-4., -2., 4., 2.));
    let drawn = std::sync::Arc::new(drawn);
    canvas(|_, _, _| {}, move |area, _, window, cx| {
        let (w, h): (f32, f32) = (area.size.width.into(), area.size.height.into());
        let zoom = (w / (r - l + 2.)).min(h / (b - t + 2.)).min(9.);
        let pan = ((w - (l + r) * zoom) / 2., (h - (t + b) * zoom) / 2.);
        window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| Picture::plain(inks, zoom, pan, drawn).paint(area, window, cx));
    })
    .w_full()
    .h(px(84.))
}

impl Render for Schem {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.glide(window);
        let bar = self.render_bar(cx);
        let form = self.render_form(cx);
        let canvas = self.render_canvas(cx);
        let work = if self.show_code == Some(true) {
            h_resizable("schematic-and-code")
                .child(resizable_panel().child(canvas))
                .child(resizable_panel().size(px(400.)).size_range(px(220.)..px(900.)).child(self.render_code(cx)))
                .into_any_element()
        } else {
            canvas
        };
        let panel = self.render_panel(cx);
        v_flex()
            .key_context("SchematicTab")
            .size_full()
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::leave))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.move_quick(false, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.move_quick(true, cx)))
            .on_action(cx.listener(Self::toggle_code))
            .child(bar)
            .children(form)
            .child(div().flex_1().min_h_0().child(match panel {
                Some(panel) => v_resizable("schematic-and-panel").child(resizable_panel().child(work)).child(resizable_panel().size(px(300.)).size_range(px(120.)..px(900.)).child(panel)).into_any_element(),
                None => work,
            }))
    }
}

impl Schem {
    /// The SPICE text, with what the drawing says about typing in it.
    fn render_code(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let refused = self.code.refused.first().map(|(line, why)| format!("Line {}: {why}", line + 1));
        let more = self.code.refused.len().saturating_sub(1);
        let foot = h_flex()
            .flex_none()
            .min_h(px(28.))
            .px_3()
            .py_1()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground);
        let foot = match (refused, self.code.typed) {
            (Some(why), _) => foot
                .items_start()
                .child(div().flex_1().min_w_0().text_color(theme.danger).child(if more > 0 { format!("{why} (and {more} more)") } else { why }))
                .child(Button::new("restore").outline().xsmall().label("Undo typing").on_click(cx.listener(|this, _, window, cx| this.restore_code(window, cx)))),
            (None, true) => foot.child("The drawing follows when you pause"),
            (None, false) => foot.child("Values, models and analyses can be edited here"),
        };
        v_flex()
            .key_context("SchematicCode")
            .size_full()
            .bg(theme.background)
            .child(
                div()
                    .id("code")
                    .flex_1()
                    .min_h_0()
                    .on_mouse_move(cx.listener(Self::hover_code))
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        if !on {
                            this.lit = None;
                            cx.notify();
                        }
                    }))
                    .child(CodeEditor::new(&self.code.editor).bordered(false).appearance(false).size_full()),
            )
            .child(foot)
    }

    /// The way from the circuit to the open sheet, and a list of all if there are more.
    fn render_path(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let s = self.stage.ed.schematic();
        let name = |i: usize| s.sheets.get(i).map_or(String::new(), |s| if i == 0 { "Circuit".into() } else { s.name.clone() });
        let mut steps: Vec<(String, usize)> = self.stage.path.iter().map(|(sheet, _)| (name(*sheet), *sheet)).collect();
        let open = self.stage.ed.sheet_index();
        if steps.is_empty() && open != 0 {
            steps.push((name(0), 0));
        }
        let here = match self.stage.path.last().and_then(|(_, part)| s.part(*part)) {
            Some((_, p)) => format!("{} ({})", name(open), p.name),
            None => name(open),
        };
        let depth = steps.len();
        h_flex()
            .gap_1()
            .children(steps.into_iter().enumerate().map(|(i, (label, sheet))| {
                h_flex()
                    .gap_1()
                    .child(Button::new(("path", i)).ghost().small().label(label).tooltip("Back to this sheet").on_click(cx.listener(move |this, _, window, cx| {
                        this.act(window, cx, |s| {
                            for _ in i..depth {
                                s.back();
                            }
                            if s.ed.sheet_index() != sheet {
                                s.open(sheet);
                            }
                        });
                    })))
                    .child(Icon::new(IconName::ChevronRight).xsmall().text_color(theme.muted_foreground))
            }))
            .child(div().px_2().font_weight(FontWeight::SEMIBOLD).child(here))
    }

    /// Everything about one picture of the canvas.
    fn picture(&mut self, cx: &mut Context<Self>) -> Picture {
        let inks = Inks::of(cx);
        let (readings, stale, traced) = (self.readings(), self.stale(), self.traced());
        let s = &mut self.stage;
        let drawn = s.scene();
        let findings = {
            let sheet = s.ed.sheet_index();
            let all = s.ed.findings();
            all.iter().filter(|f| f.sheet == sheet).cloned().collect::<Vec<_>>()
        };
        let mut marks = std::collections::HashMap::new();
        let mut places = Vec::new();
        marks.extend(traced);
        // Errors come first, and stay.
        for f in &findings {
            match f.at {
                // An open pin has its own small circle. More would be noise while somebody is still drawing.
                Some(_) if matches!(f.rule, Rule::FloatingPin | Rule::OnePin) => {}
                // A ring in the middle of a part would look like a piece of its symbol.
                Some(p) if !f.ids.iter().any(|id| s.ed.sheet().part(*id).is_some()) => places.push(((p.x as f32, p.y as f32), f.severity)),
                _ => {
                    for id in &f.ids {
                        marks.entry(*id).or_insert(f.severity);
                    }
                }
            }
        }
        if s.moving() {
            (marks, places) = Default::default();
        }
        let net = match self.lit {
            Some(Target::Net { sheet, net }) if sheet == s.ed.sheet_index() => Some(net),
            _ => s.hover_net(),
        };
        let mut lit = std::collections::HashSet::new();
        let mut lit_pins = Vec::new();
        if let Some(net) = net.filter(|_| !s.moving()) {
            let n = s.ed.netlist();
            let c = &n.connections[s.ed.sheet_index()];
            for net in c.with(net).into_iter().filter_map(|i| c.nets.get(i)) {
                lit.extend(net.wires.iter().chain(&net.labels));
                let library = s.ed.library();
                lit_pins.extend(net.pins.iter().filter_map(|(part, pin)| {
                    let p = s.ed.sheet().part(*part)?;
                    let at = p.pins(library.get(&p.symbol)?).nth(*pin)?;
                    Some((at.x as f32, at.y as f32))
                }));
            }
        }
        match self.lit {
            Some(Target::Part(id) | Target::Field { part: id, .. } | Target::Directive(id)) => drop(lit.insert(id)),
            _ => {}
        }
        if let Some(Hit::Part(id) | Hit::Note(id) | Hit::Directive(id)) = s.hover {
            lit.insert(id);
        }
        let shift = s.ed.library().clone();
        let bodies = s.ed.sheet().parts.iter().filter(|p| !(s.moving() && s.ed.selection.contains(&p.id))).filter_map(|p| {
            let symbol = shift.get(&p.symbol)?;
            (symbol.pins.len() > 5 || symbol.id.contains(':')).then(|| symbol.turned_body(p))
        });
        let bodies = bodies.collect();
        let wire = match &s.tool {
            Tool::Wiring(way) => Some((way.shown.iter().map(|p| (p.x as f32, p.y as f32)).collect(), way.shown.len() > 1 && s.holds(way.end()))),
            _ => None,
        };
        let pin = match s.hover {
            Some(Hit::Pin { at, .. } | Hit::WireEnd { at, .. }) if !s.moving() => Some((at.x as f32, at.y as f32)),
            Some(hit @ Hit::Label(_)) if !s.moving() && let Some(at) = s.starts(hit) => Some((at.x as f32, at.y as f32)),
            _ => match (&s.tool, s.mouse) {
                (Tool::Wire | Tool::Junction, Some(m)) => Some(s.snap(m)).filter(|n| n.1).map(|n| (n.0.x as f32, n.0.y as f32)),
                _ => None,
            },
        };
        // While a wire is drawn, everything that it can go to shows itself.
        let ports = if matches!(s.tool, Tool::Wire | Tool::Wiring(_)) { s.pins().map(|p| (p.x as f32, p.y as f32)).collect() } else { Vec::new() };
        Picture {
            inks,
            zoom: s.camera.zoom,
            pan: s.camera.pan,
            bodies,
            selected: s.ed.selection.iter().copied().collect(),
            lit,
            lit_pins,
            marks,
            places,
            ghost: s.ghost().unwrap_or_default(),
            wire,
            pin,
            ports,
            frame: s.frame(),
            readings,
            stale,
            bare: false,
            hidden: self.inline.as_ref().map(|i| {
                let ink = match i.spot.words { Words::Name => Ink::Name, Words::Value => Ink::Value, Words::Text => drawn.iter().find(|d| d.id == i.spot.id && matches!(d.ink, Ink::Label | Ink::Note | Ink::Directive)).map_or(Ink::Label, |d| d.ink) };
                (i.spot.id, ink)
            }),
            drawn,
        }
    }

    fn render_canvas(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let picture = self.picture(cx);
        let (bounds, refit, weak) = (self.bounds.clone(), self.refit.clone(), cx.weak_entity());
        let drawing = canvas(
            move |b, window, _| {
                if bounds.replace(b).size != b.size || refit.get() {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| this.sized(cx));
                    });
                }
            },
            move |b, _, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| picture.paint(b, window, cx));
            },
        )
        .size_full();
        let cursor = match &self.stage.tool {
            _ if self.stage.panning() => CursorStyle::ClosedHand,
            Tool::Select if self.stage.moving() => CursorStyle::ClosedHand,
            Tool::Select => match self.stage.hover {
                Some(hit) if self.stage.starts(hit).is_some() => CursorStyle::Crosshair,
                Some(_) => CursorStyle::PointingHand,
                None => CursorStyle::Arrow,
            },
            _ => CursorStyle::Crosshair,
        };
        let stage = div()
            .id("schematic")
            .key_context("Schematic")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Cut, window, cx| this.cut(window, cx)))
            .on_action(cx.listener(|this, _: &Paste, window, cx| this.paste(window, cx)))
            .on_action(cx.listener(|this, _: &Duplicate, window, cx| this.duplicate(window, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| this.select_all(window, cx)))
            .on_action(cx.listener(|this, _: &Fit, _, cx| this.fit(cx)))
            .on_key_down(cx.listener(Self::key))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up_outside))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up_outside))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up_outside))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if !on {
                    this.mouse_left(cx);
                }
            }))
            .on_scroll(cx.listener(Self::scroll))
            .on_pinch(cx.listener(Self::pinch))
            .child(drawing);
        let empty = self.stage.ed.sheet().is_empty() && matches!(self.stage.tool, Tool::Select) && self.quick.is_none();
        let tools = self.render_tools(cx);
        let tip = self.render_tip(cx);
        let card = self.render_fields(cx);
        let quick = self.render_quick(cx);
        let inline = self.render_inline(cx);
        // The cards stay outside the stage, so that typing in them does not press its keys.
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(stage)
            .when(empty, |d| d.child(self.render_empty(cx)))
            .child(tools)
            .children(self.when().filter(|_| self.sim.numbers).map(|when| {
                let theme = cx.theme();
                h_flex()
                    .absolute()
                    .top(px(10.))
                    .left(px(10.))
                    .px_2()
                    .py_0p5()
                    .gap_1p5()
                    .rounded(theme.radius)
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().size(px(6.)).rounded_full().bg(theme.primary))
                    .child(when)
            }))
            .children(card)
            .children(tip)
            .children(inline)
            .children(quick)
            .into_any_element()
    }

    fn render_empty(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let key = |k: &'static str, what: &'static str| {
            h_flex()
                .gap_3()
                .child(div().w(px(92.)).flex().justify_end().child(mono().px_1p5().rounded(px(4.)).border_1().border_color(theme.border).bg(theme.popover).text_xs().text_color(theme.foreground).child(k)))
                .child(what)
        };
        v_flex()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .items_center()
            .justify_center()
            .text_color(theme.muted_foreground)
            .child(
                v_flex()
                    .gap_2()
                    .child(div().pb_2().text_lg().text_color(theme.foreground).child("Type to add the first part"))
                    .child(key("10k", "a resistor"))
                    .child(key("9V", "a battery"))
                    .child(key("V sin 1kHz", "a signal"))
                    .child(key("gnd", "ground, which every circuit needs"))
                    .child(div().pt_2().child("Then drag from pin to pin to wire them.")),
            )
    }

    fn render_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hint = self.hint();
        let theme = cx.theme();
        let ed = &self.stage.ed;
        let tool = |id: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon);
        let wiring = matches!(self.stage.tool, Tool::Wire | Tool::Wiring(_));
        h_flex()
            .absolute()
            .left(px(10.))
            .bottom(px(10.))
            .max_w(gpui::relative(0.94))
            .p_1()
            .gap_1()
            .occlude()
            .rounded(theme.radius)
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .child(tool("undo", IconName::Undo2).disabled(!ed.can_undo()).tooltip_with_action("Undo", &Undo, Some("Solder")).on_click(cx.listener(|this, _, window, cx| this.undo(&Undo, window, cx))))
            .child(tool("redo", IconName::Redo2).disabled(!ed.can_redo()).tooltip_with_action("Redo", &Redo, Some("Solder")).on_click(cx.listener(|this, _, window, cx| this.redo(&Redo, window, cx))))
            .child(tool("add", IconName::Plus).tooltip("Add a part by typing (Space, or just type)").on_click(cx.listener(|this, _, window, cx| {
                this.stage.mouse = None;
                this.open_quick("", window, cx);
            })))
            .child(tool("wire", IconName::Spline).selected(wiring).tooltip("Draw a wire (W)").on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.stage.idle();
                this.stage.tool = if wiring { Tool::Select } else { Tool::Wire };
                cx.notify();
            })))
            .child(tool("junction", IconName::Dot).selected(matches!(self.stage.tool, Tool::Junction)).tooltip("Put a junction on a wire, or join two that cross (J)").on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                let on = matches!(this.stage.tool, Tool::Junction);
                this.stage.idle();
                this.stage.tool = if on { Tool::Select } else { Tool::Junction };
                cx.notify();
            })))
            .child(tool("zoom-out", IconName::Minus).tooltip("Smaller").on_click(cx.listener(|this, _, _, cx| this.zoom_by(0.7, cx))))
            .child(tool("fit", IconName::Maximize).tooltip_with_action("Show everything (Home)", &Fit, Some("Schematic")).on_click(cx.listener(|this, _, _, cx| this.fit(cx))))
            .child(div().px_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(hint))
    }

    /// One line on what the pointer is over, or what the tool expects.
    fn hint(&mut self) -> SharedString {
        if let Some(said) = &self.said {
            return said.clone();
        }
        match &self.stage.tool {
            Tool::Place(Ghost::Part(p)) => return format!("Click to place {}. R turns, X mirrors, Shift-click places several, Esc ends", p.name).into(),
            Tool::Place(_) => return "Click to place it. R turns, Esc ends".into(),
            Tool::Wire => return "Click a pin or a wire to start from. Esc ends".into(),
            Tool::Junction => return "Click a wire for a junction, or a crossing to join the two wires. A second click takes it away, Esc ends".into(),
            Tool::Wiring(_) if let Some(hit) = self.stage.target() => return format!("Connects to {}", self.stage.called(hit).unwrap_or_else(|| "this".into())).into(),
            Tool::Wiring(_) => return "Click a pin or wire to connect, or anywhere for a corner. Space bends it the other way, Enter ends it here".into(),
            _ => {}
        }
        let probing = matches!(self.stage.tool, Tool::Probe);
        let over = self.stage.hover.and_then(|h| self.stage.called(h));
        match over {
            Some(_) if probing && self.stage.hover.is_some() => {
                let what = self.stage.hover.and_then(|h| self.probed(h));
                match what {
                    Some(Probe::Net(n)) => match &self.plots.against {
                        Some(a) => format!("Click to plot v({n},{a})"),
                        None => format!("Click to plot v({n}), Alt-click to measure from it"),
                    },
                    Some(Probe::Current(t) | Probe::Bus(t)) => format!("Click to plot {t}"),
                    None => "No single current here. Click a pin or a wire".into(),
                }
                .into()
            }
            Some(o) => match self.stage.hover {
                Some(Hit::Wire(_)) => format!("{o}. J puts a junction here, W starts a wire").into(),
                Some(hit @ (Hit::Label(_) | Hit::WireEnd { .. })) if self.stage.starts(hit).is_some() => format!("{o}. Drag to wire from here").into(),
                _ => o.into(),
            },
            None if probing => "Click a net for its voltage or a part for its current. Esc ends".into(),
            None => match self.stage.ed.selection.len() {
                0 => "Type to add a part, drag from a pin to wire, scroll to move, pinch or Ctrl-scroll to zoom".into(),
                1 => "R turns, X mirrors, double-click edits the value".into(),
                n => format!("{n} selected. R turns, X mirrors, drag moves").into(),
            },
        }
    }

    /// What is wrong with the thing under the pointer, beside it.
    fn render_tip(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.stage.moving() || !matches!(self.stage.tool, Tool::Select) {
            return None;
        }
        let trouble = self.trouble_here();
        let (x, y) = self.stage.camera.to_pixels(self.stage.mouse?);
        let theme = cx.theme();
        let (w, h) = self.stage.size;
        (!trouble.is_empty()).then(|| {
            v_flex()
                .absolute()
                .map(|d| if x > w - 330. { d.right(px(w - x + 14.)) } else { d.left(px(x + 14.)) })
                .map(|d| if y > h - 130. { d.bottom(px(h - y + 14.)) } else { d.top(px(y + 14.)) })
                .max_w(px(300.))
                .p_2()
                .gap_1()
                .rounded(theme.radius)
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .shadow_md()
                .text_xs()
                .children(trouble.into_iter().take(4).map(|(s, text)| {
                    let c = if s == Severity::Error { theme.danger } else { theme.warning };
                    h_flex().items_start().gap_2().child(div().mt(px(5.)).flex_none().size(px(6.)).rounded_full().bg(c)).child(div().min_w_0().child(text))
                }))
        })
    }

    fn render_inline(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let i = self.inline.as_ref()?;
        let (x, y) = self.stage.camera.to_pixels(i.spot.at);
        let theme = cx.theme();
        let long = i.input.read(cx).value().chars().count().max(5) as f32;
        let (w, h) = self.stage.size;
        let wide = (long * 8.4 + 30.).min(420.);
        Some(
            div()
                .key_context("SchematicField")
                .absolute()
                .left(px((x - 9.).min(w - wide - 8.).max(8.)))
                .top(px((y - 14.).clamp(4., (h - 32.).max(4.))))
                .w(px(wide))
                .occlude()
                .rounded(theme.radius)
                .bg(theme.popover)
                .shadow_md()
                .child(mono().child(Input::new(&i.input).small())),
        )
    }

    fn render_quick(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let q = self.quick.as_ref()?;
        let theme = cx.theme();
        let (w, h) = self.stage.size;
        const WIDE: f32 = 320.;
        let high = 50. + q.choices.len().max(1) as f32 * 34.;
        let library = self.stage.ed.library();
        let rows = q.choices.iter().enumerate().map(|(i, c)| {
            h_flex()
                .id(("choice", i))
                .h(px(34.))
                .px_2()
                .gap_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(i == q.picked, |d| d.bg(theme.primary.opacity(0.16)))
                .hover(|d| d.bg(theme.list_hover))
                .child(palette::picture(&c.thing, library, cx))
                .child(div().flex_none().child(c.title.clone()))
                .child(mono().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(c.note.clone()))
                // On the press, because the line closes when it loses the focus.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.pick_quick(Some(i), window, cx);
                }))
        });
        Some(
            v_flex()
                .key_context("SchematicQuick")
                .absolute()
                .left(px((q.at.0 - 20.).min(w - WIDE - 10.).max(10.)))
                .top(px((q.at.1 - 18.).min(h - high - 10.).max(10.)))
                .w(px(WIDE))
                .p_1()
                .gap_1()
                .occlude()
                .rounded(theme.radius)
                .bg(theme.popover)
                .border_1()
                .border_color(theme.primary.opacity(0.5))
                .shadow_lg()
                .child(mono().child(Input::new(&q.input).appearance(false)))
                .children(rows)
                .when(q.choices.is_empty(), |d| d.child(div().p_2().text_xs().text_color(theme.muted_foreground).child("Nothing fits. Try a value such as 4k7, a type such as bc547, or a word such as diode"))),
        )
    }
}
