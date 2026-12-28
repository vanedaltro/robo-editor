//! The robot builder beside the world: what the robot is to have, shown on the floor as it would
//! be, until it is put on the breadboard. What it makes is in `solder_core::robot`.

use crate::arena::{Arena, Event, number, plain};
use crate::workspace::Workspace;
use gpui::{AppContext as _, Context, Entity, Subscription, Window};
use gpui_component::WindowExt as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::notification::Notification;
use solder_core::robot::build::{self, Built};
use solder_core::robot::{FIELDS, Plan};
use solder_core::world::Placed;
use std::sync::Arc;

pub struct Builder {
    pub plan: Plan,
    pub fields: Vec<(&'static str, Entity<InputState>, Subscription)>,
    /// What it would become, or why not.
    pub built: Result<Built, String>,
    pub placed: Option<Arc<Placed>>,
    pub refused: Option<String>,
    /// Whether building it would change anything.
    pub waits: bool,
    /// Whether the project has a robot by the builder.
    pub exists: bool,
}

impl Arena {
    /// The robot as planned, while it differs from the one in the world and nothing drives.
    pub fn draft(&self) -> Option<&Builder> {
        self.builder.as_ref().filter(|b| b.waits && b.placed.is_some() && self.live.is_none())
    }

    pub fn close_builder(&mut self, cx: &mut Context<Self>) {
        self.builder = None;
        self.stale = true;
        self.refit();
        cx.notify();
    }

    pub fn choose(&mut self, key: &'static str, value: f64, cx: &mut Context<Self>) {
        let Some(b) = &mut self.builder else { return };
        b.refused = b.plan.set(key, value).err();
        cx.emit(Event::Planned);
        cx.notify();
    }

    fn open_builder(&mut self, plan: Plan, exists: bool, window: &mut Window, cx: &mut Context<Self>) {
        let fields = FIELDS.iter().map(|f| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(plain(plan.get(f.key).unwrap_or(0.))));
            let changes = cx.subscribe_in(&input, window, move |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    let Some(b) = &mut this.builder else { return };
                    match number(&text) {
                        Some(v) if b.plan.get(f.key) == Some(v) => b.refused = None,
                        Some(v) => return this.choose(f.key, v, cx),
                        None => b.refused = Some("That is not a number.".into()),
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => window.focus(&this.focus, cx),
                InputEvent::Blur => {
                    // What was refused goes back to what holds.
                    if let Some(b) = &mut this.builder {
                        let now = b.plan.get(f.key).unwrap_or(0.);
                        b.refused = None;
                        if number(&input.read(cx).value()) != Some(now) {
                            input.update(cx, |i, cx| i.set_value(plain(now), window, cx));
                        }
                        cx.notify();
                    }
                }
                _ => {}
            });
            (f.key, input, changes)
        }).collect();
        self.tool = None;
        self.builder = Some(Builder { plan, fields, built: Err(String::new()), placed: None, refused: None, waits: false, exists });
        cx.notify();
    }
}

impl Workspace {
    pub fn toggle_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.arena.read(cx).builder.is_some() {
            return self.arena.update(cx, |a, cx| a.close_builder(cx));
        }
        self.start_builder(window, cx);
    }

    pub fn start_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_builder(window, cx);
        self.arena.update(cx, |a, cx| a.look_at_robot(cx));
    }

    /// Also reads the robot again when something else changed it.
    pub fn open_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let plan = match build::current(p) {
            Ok(p) => p,
            Err(e) => return self.notify_error(e, window, cx),
        };
        let exists = p.root.join(Plan::FILE);
        let exists = solder_core::disk::is_file(&exists);
        self.arena.update(cx, |a, cx| a.open_builder(plan, exists, window, cx));
        self.plan_robot(cx);
    }

    /// Works out what the plan would become.
    pub fn plan_robot(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        self.arena.update(cx, |a, cx| {
            let Some(b) = &mut a.builder else { return };
            b.built = build::preview(p, &b.plan);
            let files = b.built.as_ref().ok().map(|built| build::files(p, built));
            if let Some(Err(why)) = &files {
                b.built = Err(why.clone());
            }
            b.waits = b.built.is_err() || files.is_some_and(|f| f.is_ok_and(|f| !f.is_empty()));
            b.placed = b.built.as_ref().ok().map(|b| Arc::new(Placed::start(&b.scene, &b.circuit)));
            a.stale = true;
            cx.notify();
        });
    }

    /// Puts the planned robot on the breadboard, in the world and in the code.
    pub fn build_robot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.arena.read(cx).builder.as_ref().map(|b| b.plan.clone()) else { return };
        // The code on the screen counts, not an older one on the disk.
        if !self.save_all(window, cx) {
            return;
        }
        // The program that runs does not know the new pins.
        self.disconnect_simulation(cx);
        let Some(p) = &self.project else { return };
        match build::apply(p, &plan) {
            Ok((built, _)) => {
                let used = build::is_used(p);
                self.take_in_changes(true, window, cx);
                self.open_builder(window, cx);
                let parts = built.plan.parts.len();
                let mut text = format!("The robot is on the breadboard, with {parts} parts and {} pins. Its functions are in robot.h.", built.pins.len());
                if !used {
                    text += " Write #include \"robot.h\" in your program, and call beginRobot() in setup().";
                }
                window.push_notification(Notification::success(text), cx);
            }
            Err(e) => self.notify_error(e, window, cx),
        }
    }

    /// After a change of the board: the same robot, wired to the new one.
    pub fn rewire_robot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        if !solder_core::disk::is_file(&p.root.join(Plan::FILE)) {
            return;
        }
        if self.tabs.iter().any(|t| t.dirty) {
            return self.notify_error("The robot still has the wires and pins of the old board. Save your files, and press Build again in the robot builder.", window, cx);
        }
        match build::current(p).and_then(|plan| build::apply(p, &plan)) {
            Ok(_) => self.take_in_changes(true, window, cx),
            Err(e) => self.notify_error(format!("The robot was not wired to the new board. {e}"), window, cx),
        }
        if self.arena.read(cx).builder.is_some() {
            self.open_builder(window, cx);
        }
    }
}
