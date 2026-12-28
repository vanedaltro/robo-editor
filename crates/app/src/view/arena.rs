//! Draws the robot's world and the controls around it. What it does is in `crate::arena`.

use super::{mono, panel_header};
use crate::arena::{Arena, Tool};
use crate::workspace::Workspace;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Corners, CursorStyle, FontWeight, IntoElement, MouseButton, Render, SharedString, Window, canvas, div, px, rgb};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;
use solder_core::world::check::check;
use solder_core::world::draw::DARK;
use solder_core::world::edit::{self, Item};
use solder_core::world::mechanics::tilt;
use solder_core::world::twin;
use solder_core::world::scene::{Shape, short};

impl Render for Arena {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.ed.is_none() && self.draft().is_none() {
            return self.render_empty(cx);
        }
        let picture = self.picture(window, cx);
        let (bounds, first, weak) = (self.bounds.clone(), self.wants_fit() || picture.is_none(), cx.weak_entity());
        let drawing = canvas(
            move |b, window, _| {
                if bounds.replace(b).size != b.size || first {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| this.sized(cx));
                    });
                }
            },
            move |b, _, window, _| {
                if let Some(p) = picture {
                    let _ = window.paint_image(b, b, Corners::default(), p, 0, false);
                }
            },
        ).size_full();
        let cursor = match (self.tool, self.hover, self.drags()) {
            (Some(_), ..) => CursorStyle::Crosshair,
            (_, _, true) => CursorStyle::ClosedHand,
            (_, Some(_), _) => CursorStyle::PointingHand,
            _ => CursorStyle::Arrow,
        };
        let stage = div()
            .id("world")
            .key_context("World")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(rgb(DARK.sky))
            .cursor(cursor)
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
        let bar = self.render_bar(cx);
        let theme = cx.theme();
        let hint = match self.tool {
            Some(Tool::Wall) => "Drag from one end of the wall to the other",
            Some(Tool::Line) if self.drawn.is_empty() => "Click where the line begins",
            Some(Tool::Line) => "Click for each corner. End with a double click, or at the start to close it.",
            Some(Tool::Shape(_)) => "Click where it goes. Hold Shift for more than one.",
            None => "",
        };
        let wrong = self.scene().filter(|_| self.draft().is_none()).map(|s| check(s, &self.circuit)).unwrap_or_default();
        let messages = v_flex().absolute().bottom(px(10.)).left(px(10.)).max_w(px(520.)).gap_0p5().text_xs()
            .children(wrong.into_iter().take(4).map(|w| div().px_2().py_0p5().rounded(theme.radius).bg(theme.popover).text_color(theme.warning).child(w)));
        let speed = self.live.as_ref().map(|l| {
            let m = &l.motion;
            let mut text = format!("{:.2} m/s", m.speed.0);
            if m.spin.abs() > 0.05 {
                text += &format!("   {:.0}°/s", m.spin.to_degrees());
            }
            let (pitch, roll, _) = tilt(m.robot.turn);
            if pitch.abs().max(roll.abs()) > 0.01 {
                text += &format!("   slope {:.0}°", pitch.abs().max(roll.abs()).to_degrees());
            }
            if m.touches { text += "   touches something" }
            if m.slips.contains(&true) { text += "   wheels slip" }
            div().absolute().bottom(px(10.)).right(px(10.)).px_2().py_0p5().rounded(theme.radius).bg(theme.popover).text_xs().font_family(crate::theme::MONO).child(text)
        });
        let seen = self.seen.clone().map(|p| {
            v_flex().absolute().bottom(px(38.)).right(px(10.)).rounded(theme.radius).overflow_hidden().border_1().border_color(theme.border).bg(theme.popover).text_xs()
                .child(div().px_2().py_0p5().child("What the camera sees"))
                .child(canvas(|_, _, _| {}, move |b, _, window, _| {
                    let _ = window.paint_image(b, b, Corners::default(), p, 0, false);
                }).w(px(224.)).h(px(168.)))
        });
        let real = (self.listens || self.real.is_some()).then(|| {
            let text = match &self.real {
                Some(r) => {
                    let source = r.twin.source.map_or("", |s| s.title());
                    let apart = self.live.as_ref().map(|l| format!(", {:.0} cm from the simulated one", twin::apart(&l.motion.robot, &r.placed.motion.robot) * 100.)).unwrap_or_default();
                    format!("Real robot: {source}{apart}")
                }
                None => format!("The real robot has not said where it is. {}", twin::HELP),
            };
            div().absolute().top(px(10.)).right(px(10.)).max_w(px(360.)).px_2().py_1().rounded(theme.radius).bg(theme.popover).border_1().border_color(rgb(0x4aa8ff)).text_xs().child(text)
        });
        div().relative().size_full().overflow_hidden()
            .on_action(cx.listener(Self::undo)).on_action(cx.listener(Self::redo)).on_action(cx.listener(Self::remove))
            .child(stage)
            .child(bar)
            .when(!hint.is_empty(), |d| d.child(div().absolute().top(px(54.)).left(px(12.)).px_2().py_0p5().rounded(theme.radius).bg(theme.popover).text_xs().child(hint)))
            .child(messages)
            .children(seen)
            .children(real)
            .children(speed)
            .into_any_element()
    }
}

impl Arena {
    fn render_empty(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        v_flex().size_full().items_center().justify_center().gap_3().p_6()
            .map(|d| match &self.unreadable {
                Some(why) => d.child(div().text_color(theme.danger).child(why.clone())).child(div().text_color(muted).child("Repair the file, and the world appears here.")),
                None => d
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Give the robot a world"))
                    .child(div().max_w(px(460.)).text_center().text_color(muted).child(
                        "A floor with walls, boxes, ramps and lines, seen from above and in 3D. In the simulation, the motors of the circuit drive the robot there, and its sensors see what is around it."))
                    .child(h_flex().gap_2()
                        .child(Button::new("begin").primary().label("Make a world").on_click(cx.listener(|this, _, window, cx| this.begin(window, cx))))
                        .child(Button::new("builder").outline().label("Build a robot").on_click(cx.listener(|_, _, _, cx| cx.emit(crate::arena::Event::Builder)))))
                    .child(div().max_w(px(460.)).text_center().text_xs().text_color(muted).child("The robot builder starts without a circuit: choose wheels, motors and sensors, and it wires them for you.")),
            })
            .into_any_element()
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let tool = |id: &'static str, icon: IconName, tip: &'static str| Button::new(id).ghost().small().icon(icon).tooltip(tip);
        let split = || div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border);
        let (undo, redo) = self.ed.as_ref().map_or((false, false), |e| e.can());
        h_flex()
            .absolute().top(px(10.)).left(px(10.)).p_0p5().gap_0p5()
            .rounded(theme.radius).bg(theme.popover).border_1().border_color(theme.border)
            .child(Button::new("plan").ghost().small().label("2D").tooltip("From above (2)").selected(self.plan).on_click(cx.listener(|this, _, _, cx| this.look(true, cx))))
            .child(Button::new("room").ghost().small().label("3D").tooltip("From the side (3). Drag to turn it, with the right button to move it.").selected(!self.plan).on_click(cx.listener(|this, _, _, cx| this.look(false, cx))))
            .child(tool("fit", IconName::Maximize, "Show everything (F)").on_click(cx.listener(|this, _, _, cx| this.fit(cx))))
            .child(tool("follow", IconName::Crosshair, "Keep the robot in the middle").selected(self.follow).on_click(cx.listener(|this, _, _, cx| this.toggle_follow(cx))))
            .child(split())
            .child(tool("builder", IconName::Bot, "Choose wheels, motors and sensors. Solder wires them.").label("Robot builder").selected(self.builder.is_some())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(crate::arena::Event::Builder))))
            .child(split())
            .child(tool("undo", IconName::Undo2, "Undo").disabled(!undo).on_click(cx.listener(|this, _, window, cx| this.undo(&crate::bench::Undo, window, cx))))
            .child(tool("redo", IconName::Redo2, "Redo").disabled(!redo).on_click(cx.listener(|this, _, window, cx| this.redo(&crate::bench::Redo, window, cx))))
            .when(!cfg!(target_family = "wasm"), |d| d.child(split()).child(tool("real", IconName::Usb, "Show the real robot too, in blue").label("Real robot").selected(self.listens)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(crate::arena::Event::Real)))))
            .when(self.live.is_some() || self.real.is_some(), |d| d.child(split()).child(tool("reset", IconName::RotateCcw, "Put the robot back to its start").label("To the start").on_click(cx.listener(|this, _, _, cx| this.reset(cx)))))
    }

    /// What is beside the picture: things to add, the parts of the robot, and numbers.
    pub fn render_side(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some(ed) = &self.ed else {
            return v_flex().size_full().bg(theme.sidebar).child(panel_header("World", cx)).into_any_element();
        };
        let scene = ed.scene();
        let heading = |t: &'static str| div().px_3().pt_3().pb_1().text_xs().text_color(muted).child(t);
        let row = |id: SharedString, on: bool| h_flex().id(id).mx_1().px_2().py_0p5().gap_2().rounded(theme.radius).cursor_pointer()
            .when(on, |d| d.bg(theme.list_active)).hover(|d| d.bg(theme.list_hover));
        let mut rows: Vec<AnyElement> = vec![heading("Add").into_any_element()];
        let tools = Shape::NEW.iter().enumerate().map(|(ix, (name, _))| (*name, match *name { "Wall" => Tool::Wall, "Line" => Tool::Line, _ => Tool::Shape(ix) }));
        rows.push(h_flex().px_2().gap_1().flex_wrap().children(tools.map(|(name, tool)| {
            Button::new(name).outline().xsmall().label(name).selected(self.tool == Some(tool)).on_click(cx.listener(move |this, _, window, cx| this.take(Some(tool), window, cx)))
        })).into_any_element());

        let selected = ed.selected;
        let placed = self.placed().cloned();
        rows.push(heading("Robot").into_any_element());
        let item = |item: Item, name: String, says: String| {
            row(format!("{item:?}").into(), selected == Some(item))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(mono().child(says).text_xs().text_color(muted))
                .on_click(cx.listener(move |this, _, window, cx| this.select(Some(item), window, cx)))
                .into_any_element()
        };
        rows.push(item(Item::Robot, "Body".into(), format!("{:.0} g", scene.robot.mass)));
        // Two of a kind are told apart by where they are.
        let name = |part: u32, y: f64| {
            let kind = self.circuit.part(part).map(|p| p.kind);
            let short = kind.map_or("Part that is gone", short);
            let twins = self.circuit.parts.iter().filter(|p| Some(p.kind) == kind).count() > 1;
            if !twins { short.to_string() } else if y > 0.5 { format!("{short}, left") } else if y < -0.5 { format!("{short}, right") } else { format!("{short}, middle") }
        };
        for (i, w) in scene.robot.wheels.iter().enumerate() {
            let turns = self.live.as_ref().and_then(|l| l.motion.shafts.get(i)).map_or(String::new(), |s| format!("{:.0} rpm", s.speed * 60. / std::f64::consts::TAU + 0.));
            rows.push(item(Item::Wheel(w.part), format!("Wheel, {}", if w.at[1] > 0. { "left" } else { "right" }), turns));
        }
        for m in &scene.robot.mounts {
            let says = self.circuit.part(m.part).and_then(|p| placed.as_ref()?.says(m.part, p.kind)).unwrap_or_default();
            // On a servo, all are in the middle.
            rows.push(item(Item::Mount(m.part), name(m.part, m.at[1]), says));
        }

        let title = match selected {
            None => "Floor",
            Some(Item::Robot) => "Body of the robot",
            Some(Item::Wheel(_)) => "Wheel",
            Some(Item::Mount(_)) => "Place of the sensor",
            Some(Item::Point(..)) => "Point of the line",
            Some(Item::Thing(id)) => scene.thing(id).map_or("", |t| t.shape.name()),
        };
        rows.push(heading(title).into_any_element());
        for (f, (_, input, _)) in edit::fields(scene, selected).into_iter().zip(&self.fields) {
            rows.push(h_flex().px_3().py_0p5().gap_2()
                .child(div().flex_1().min_w_0().truncate().child(f.label))
                .child(div().w(px(66.)).flex_none().child(Input::new(input).xsmall()))
                .child(div().w(px(26.)).flex_none().whitespace_nowrap().text_xs().text_color(muted).child(f.unit)).into_any_element());
        }
        for c in edit::choices(scene, selected) {
            let on = c.on;
            rows.push(h_flex().px_3().py_0p5().child(div().flex_1().child(c.label)).child(
                Button::new(c.key).outline().xsmall().label(if on { "Yes" } else { "No" }).selected(on)
                    .on_click(cx.listener(move |this, _, window, cx| this.act(window, cx, |e| e.set(c.key, if on { 0. } else { 1. }).is_ok())))).into_any_element());
        }
        if let Some(Item::Mount(part)) = selected && let servos = scene.servos(&self.circuit) && !servos.is_empty() && !servos.contains(&part) {
            let now = scene.robot.mounts.iter().find(|m| m.part == part).and_then(|m| m.on);
            let seat = |on: Option<u32>, label: String| Button::new(SharedString::from(format!("seat{on:?}"))).outline().xsmall().label(label).selected(now == on)
                .on_click(cx.listener(move |this, _, window, cx| this.act(window, cx, |e| e.change("", |s| s.seat(part, on)))));
            rows.push(h_flex().px_3().py_0p5().gap_1().flex_wrap().child(div().flex_1().child("Sits on")).child(seat(None, "Body".into()))
                .children(servos.iter().enumerate().map(|(i, s)| seat(Some(*s), if servos.len() > 1 { format!("Servo {}", i + 1) } else { "Servo".into() }))).into_any_element());
        }
        rows.extend(self.refused.clone().map(|why| div().px_3().py_1().text_xs().text_color(theme.danger).child(why).into_any_element()));
        if let Some(Item::Thing(id)) = selected {
            let line = matches!(scene.thing(id).map(|t| &t.shape), Some(Shape::Line { .. }));
            rows.push(h_flex().px_3().pt_2().gap_1().flex_wrap()
                .child(Button::new("double").outline().xsmall().label("Duplicate").on_click(cx.listener(|this, _, window, cx| this.act(window, cx, |e| e.duplicate()))))
                .child(Button::new("remove").outline().xsmall().label("Remove").on_click(cx.listener(|this, _, window, cx| this.act(window, cx, |e| e.remove()))))
                .when(line, |d| d.child(Button::new("smooth").outline().xsmall().label("Smooth").tooltip("Cut the corners, so that a robot can follow it").on_click(cx.listener(move |this, _, window, cx| this.act(window, cx, |e| e.smooth(id))))))
                .into_any_element());
        }
        let about = match selected {
            Some(Item::Robot) if self.live.is_some() => "Drag it to carry the running robot. The numbers are for its start.",
            Some(Item::Thing(id)) if matches!(scene.thing(id).map(|t| &t.shape), Some(Shape::Line { .. })) => "Drag its points. A double click on the line adds one.",
            Some(Item::Mount(_)) => "The part itself is in the circuit.",
            _ => "",
        };
        rows.push(div().px_3().pt_2().text_xs().text_color(muted).child(about).into_any_element());
        v_flex().size_full().bg(theme.sidebar)
            .child(panel_header("World", cx))
            .child(v_flex().flex_1().min_h_0().pb_3().overflow_y_scrollbar().children(rows))
            .into_any_element()
    }
}

impl Workspace {
    pub(super) fn render_world_side(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let project = self.project.as_ref();
        self.arena.clone().update(cx, |a, cx| a.render_builder(project, cx).unwrap_or_else(|| a.render_side(cx)))
    }
}
