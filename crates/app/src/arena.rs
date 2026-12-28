//! The robot's world: a plan and a view in three dimensions of `world.json`, in which things
//! are put and the simulated robot drives. What is changed and where things are is in
//! `solder_core::world`, and the controls around the picture are in `view/arena`.

use crate::bench::{Redo, Remove, Undo};
use crate::workspace::Workspace;
use gpui::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PinchEvent, Pixels, RenderImage, ScrollDelta, ScrollEvent, Subscription, Window,
};
use gpui_component::input::{InputEvent, InputState};
use solder_core::circuit::Circuit;
use solder_core::clock::Instant;
use solder_core::disk;
use solder_core::world::eye;
use solder_core::world::draw::{Camera, DARK, Mesh};
use solder_core::world::edit::{self, Editor, Item, pick};
use solder_core::world::scene::Shape;
use solder_core::world::{Placed, Scene};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub enum Event {
    /// The scene changed and is to be saved.
    Changed,
    /// The running robot was put somewhere: metres and radians.
    Put(f64, f64, f64),
    /// Connect the real robot, or let it go.
    Real,
    /// Open the robot builder, or close it.
    Builder,
    /// The plan in the builder changed.
    Planned,
    /// Make the robot that is planned.
    Build,
    /// Show the breadboard, or the program.
    Circuit,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// One of `Shape::NEW`.
    Shape(usize),
    Wall,
    Line,
}

/// What the mouse is doing. Places of the pointer are in pixels, and of the floor in metres.
#[derive(Clone, Debug, PartialEq)]
enum Drag {
    Pan((f64, f64)),
    Orbit((f64, f64)),
    /// Where the pointer took hold, where the last step of the grid was, and whether it has gone far enough.
    Move { from: (f64, f64), last: (f64, f64), far: bool },
    /// The running robot, by its distance from the pointer.
    Carry((f64, f64)),
    Wall([f64; 2], [f64; 2]),
}

/// How many dots the picture of the robot's camera has here.
const SEEN: (usize, usize) = (320, 240);
/// A picture that takes longer is not smooth when it moves.
const SLOW: Duration = Duration::from_millis(14);
/// How many places of the robot's way are kept.
pub const TRAIL: usize = 4000;

pub struct Arena {
    /// Open while someone puts a robot together.
    pub builder: Option<crate::builder::Builder>,
    /// Without one, the project has no world.
    pub ed: Option<Editor>,
    pub circuit: Circuit,
    /// A world.json that cannot be read is never overwritten.
    pub unreadable: Option<String>,
    pub live: Option<Arc<Placed>>,
    /// The robot at its start, while nothing runs.
    still: Option<Arc<Placed>>,
    trail: Vec<(f64, f64)>,
    /// The real robot, once it has said where it is, and whether it is asked to.
    pub real: Option<crate::twin::Real>,
    pub listens: bool,
    pub plan: bool,
    pub follow: bool,
    /// One for the plan and one for the view.
    cameras: [Camera; 2],
    refit: Cell<bool>,
    pub tool: Option<Tool>,
    /// Points of a line that is being drawn, in millimetres.
    pub drawn: Vec<[f64; 2]>,
    drag: Option<Drag>,
    pub hover: Option<Item>,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub focus: FocusHandle,
    /// The numbers of what is selected.
    pub fields: Vec<(&'static str, Entity<InputState>, Subscription)>,
    form: Option<Option<Item>>,
    pub refused: Option<String>,
    /// The last picture, and how large it is in pixels.
    picture: Option<(Arc<RenderImage>, (usize, usize))>,
    /// What the robot's camera sees.
    pub seen: Option<Arc<RenderImage>>,
    pub stale: bool,
    /// How long a fine picture took.
    cost: Duration,
}

impl EventEmitter<Event> for Arena {}

impl Arena {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let camera = Camera::over(&Scene::of(&Circuit::default()));
        Self {
            builder: None, ed: None, circuit: Circuit::default(), unreadable: None, live: None, still: None, trail: Vec::new(), real: None, listens: false, plan: false, follow: false, cameras: [camera; 2],
            refit: Cell::new(true), tool: None, drawn: Vec::new(), drag: None, hover: None, bounds: Rc::default(), focus: cx.focus_handle(), fields: Vec::new(),
            form: None, refused: None, picture: None, seen: None, stale: true, cost: Duration::ZERO,
        }
    }

    pub fn scene(&self) -> Option<&Scene> {
        self.ed.as_ref().map(Editor::scene)
    }
    pub fn selected(&self) -> Option<Item> {
        self.ed.as_ref()?.selected
    }
    /// The robot as it is shown.
    pub fn placed(&self) -> Option<&Arc<Placed>> {
        self.live.as_ref().or(self.still.as_ref())
    }

    // ---- From outside ----

    /// Another project, or its file was read again from the start.
    pub fn open(&mut self, scene: Option<Scene>, circuit: Circuit, window: &mut Window, cx: &mut Context<Self>) {
        self.ed = scene.map(Editor::new);
        self.builder = None;
        self.circuit = circuit;
        (self.live, self.tool, self.drag, self.hover, self.follow) = (None, None, None, None, false);
        (self.real, self.listens) = (None, false);
        self.trail.clear();
        self.drawn.clear();
        self.refit.set(true);
        self.after(window, cx);
    }

    /// The file was changed by someone else.
    pub fn replace(&mut self, scene: Scene, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.ed {
            Some(ed) => ed.replace(scene),
            None => self.ed = Some(Editor::new(scene)),
        }
        self.after(window, cx);
    }

    /// The circuit changed. Returns whether the robot did too.
    pub fn follow_circuit(&mut self, circuit: &Circuit, cx: &mut Context<Self>) -> bool {
        self.circuit = circuit.clone();
        let changed = self.ed.as_mut().is_some_and(|e| e.follow(circuit));
        if changed {
            self.form = None;
        }
        self.stand();
        cx.notify();
        changed
    }

    pub fn show(&mut self, placed: Option<Arc<Placed>>, cx: &mut Context<Self>) {
        let Some(p) = placed else { return };
        let at = p.motion.robot.at;
        if self.live.is_none() {
            self.trail.clear();
        }
        if self.trail.last().is_none_or(|l| (l.0 - at.x).hypot(l.1 - at.y) > 0.004) {
            // A robot that was carried leaves no way between.
            if self.trail.last().is_some_and(|l| (l.0 - at.x).hypot(l.1 - at.y) > 0.15) {
                self.trail.clear();
            }
            if self.trail.len() >= TRAIL {
                self.trail.drain(..TRAIL / 4);
            }
            self.trail.push((at.x, at.y));
        }
        if self.follow {
            let c = &mut self.cameras[usize::from(!self.plan)];
            c.target.x += (at.x - c.target.x) * 0.2;
            c.target.y += (at.y - c.target.y) * 0.2;
        }
        self.live = Some(p);
        self.stale = true;
        cx.notify();
    }

    /// A moment of the past, with the way until then. The camera stays.
    pub fn recall(&mut self, placed: Option<Arc<Placed>>, trail: Vec<(f64, f64)>, cx: &mut Context<Self>) {
        if placed.is_some() {
            (self.live, self.trail, self.stale) = (placed, trail, true);
            cx.notify();
        }
    }

    /// Nothing runs any more.
    pub fn idle(&mut self, cx: &mut Context<Self>) {
        if self.live.take().is_some() {
            self.stand();
            cx.notify();
        }
    }

    fn stand(&mut self) {
        self.still = self.scene().map(|s| Arc::new(Placed::start(s, &self.circuit)));
        self.stale = true;
    }

    // ---- Changes ----

    fn after(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stand();
        self.build_form(window, cx);
        cx.notify();
    }

    /// Makes the first world of a project.
    pub fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ed = Some(Editor::new(Scene::of(&self.circuit)));
        self.refit.set(true);
        self.after(window, cx);
        cx.emit(Event::Changed);
    }

    pub fn act(&mut self, window: &mut Window, cx: &mut Context<Self>, work: impl FnOnce(&mut Editor) -> bool) {
        let Some(ed) = &mut self.ed else { return };
        if work(ed) {
            self.after(window, cx);
            cx.emit(Event::Changed);
        }
    }

    pub fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, Editor::undo);
    }
    pub fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, Editor::redo);
    }
    pub fn remove(&mut self, _: &Remove, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, Editor::remove);
    }

    pub fn select(&mut self, item: Option<Item>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ed) = &mut self.ed {
            ed.select(item);
        }
        self.stale = true;
        self.build_form(window, cx);
        cx.notify();
    }

    pub fn take(&mut self, tool: Option<Tool>, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_line(window, cx);
        self.tool = if self.tool == tool { None } else { tool };
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn finish_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let points = std::mem::take(&mut self.drawn);
        self.stale = true;
        if points.len() > 1 {
            self.act(window, cx, |e| e.add_line(&points).is_some());
        }
    }

    /// Back to the start, also while it runs.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.scene().map(|s| &s.robot) else { return };
        cx.emit(Event::Put(r.at[0] / 1000., r.at[1] / 1000., r.heading.to_radians()));
        self.restart_real(cx);
        self.trail.clear();
        self.stale = true;
        cx.notify();
    }

    // ---- The form ----

    fn build_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = &self.ed else {
            self.fields.clear();
            self.form = None;
            return;
        };
        let item = ed.selected;
        let wanted = edit::fields(ed.scene(), item);
        self.refused = None;
        if self.form == Some(item) && self.fields.len() == wanted.len() {
            for ((_, input, _), f) in self.fields.iter().zip(&wanted) {
                // Someone may be typing "12." there.
                if number(&input.read(cx).value()) != Some(f.value) {
                    input.update(cx, |i, cx| i.set_value(plain(f.value), window, cx));
                }
            }
            return;
        }
        self.form = Some(item);
        self.fields = wanted.into_iter().map(|f| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(plain(f.value)));
            let changes = cx.subscribe_in(&input, window, move |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    this.typed(f.key, &text, cx);
                }
                InputEvent::PressEnter { .. } => window.focus(&this.focus, cx),
                InputEvent::Blur => {
                    if let Some(ed) = &mut this.ed {
                        ed.rest();
                    }
                    this.build_form(window, cx);
                    cx.notify();
                }
                _ => {}
            });
            (f.key, input, changes)
        }).collect();
    }

    fn typed(&mut self, key: &'static str, text: &str, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.ed else { return };
        let now = edit::fields(ed.scene(), ed.selected).into_iter().find(|f| f.key == key).map(|f| f.value);
        let done = match number(text) {
            None => Err("That is not a number.".to_string()),
            // Filling a field reports a change too.
            Some(v) if Some(v) == now => return self.refused = None,
            Some(v) => ed.set(key, v),
        };
        self.refused = done.err();
        if self.refused.is_none() {
            self.stand();
            cx.emit(Event::Changed);
        }
        cx.notify();
    }

    // ---- The camera ----

    pub fn camera(&self) -> &Camera {
        &self.cameras[usize::from(!self.plan)]
    }
    fn camera_mut(&mut self) -> &mut Camera {
        self.stale = true;
        &mut self.cameras[usize::from(!self.plan)]
    }
    fn size(&self) -> (f64, f64) {
        let s = self.bounds.get().size;
        (f64::from(f32::from(s.width)).max(1.), f64::from(f32::from(s.height)).max(1.))
    }
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft().and_then(|b| b.built.as_ref().ok()).map(|b| &b.scene);
        let Some(s) = draft.or(self.scene()) else { return };
        let (w, h) = self.size();
        self.cameras = [Camera::plan(s), Camera::over(s)].map(|c| c.fit(s, (w, h)));
        self.stale = true;
        cx.notify();
    }
    pub fn look(&mut self, plan: bool, cx: &mut Context<Self>) {
        self.plan = plan;
        self.stale = true;
        cx.notify();
    }
    pub fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        self.follow = !self.follow;
        cx.notify();
    }

    pub fn refit(&mut self) {
        self.refit.set(true);
    }

    /// From near enough to see its parts.
    pub fn look_at_robot(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft().and_then(|b| b.built.as_ref().ok()).map(|b| &b.scene);
        let Some(r) = draft.or(self.scene()).map(|s| s.robot.clone()) else { return };
        let (sin, cos) = r.heading.to_radians().sin_cos();
        let ahead = r.body.ahead;
        self.plan = false;
        self.refit.set(false);
        let c = &mut self.cameras[1];
        (c.target.x, c.target.y) = ((r.at[0] + ahead * cos) / 1000., (r.at[1] + ahead * sin) / 1000.);
        c.away = (r.body.length.max(r.body.width) / 1000. * 4.5).clamp(0.5, 3.);
        self.stale = true;
        cx.notify();
    }

    pub fn wants_fit(&self) -> bool {
        self.refit.get()
    }
    pub fn sized(&mut self, cx: &mut Context<Self>) {
        if self.refit.take() {
            self.fit(cx);
        }
        self.stale = true;
        cx.notify();
    }

    // ---- The picture ----

    /// The picture as it has to be now. A new one is made only when something changed.
    pub fn picture(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let draft = self.draft().and_then(|b| Some((b.built.as_ref().ok()?, b.placed.as_deref()?)));
        let (scene, circuit, placed, chosen) = match (draft, &self.ed) {
            (Some((b, p)), _) => (&b.scene, &b.circuit, Some(p), None),
            (None, Some(ed)) => (ed.scene(), &self.circuit, self.live.as_deref().or(self.still.as_deref()), ed.selected.or(self.hover)),
            _ => return None,
        };
        let (w, h) = self.size();
        if w < 8. || h < 8. {
            return None;
        }
        // Every dot is smooth on a screen with fine ones, or made of smaller ones. Where that
        // takes long, a picture that moves is coarser until it stands.
        let moves = self.live.is_some() || self.real.is_some() || self.drag.is_some();
        let coarse = moves && self.cost > SLOW;
        let real = f64::from(window.scale_factor());
        let scale = if coarse { 1. } else { real };
        let fine = if coarse || real >= 1.5 { 1 } else { 2 };
        let size = ((w * scale).round() as usize, (h * scale).round() as usize);
        if !self.stale && let Some((p, s)) = &self.picture && *s == size {
            return Some(p.clone());
        }
        let began = Instant::now();
        let mut mesh = Mesh::of(scene, circuit, placed, chosen, &self.trail, &DARK);
        if let Some(r) = &self.real {
            mesh.twin(scene, circuit, &r.placed, &r.trail, &DARK);
        }
        let metres = |p: &[f64; 2]| (p[0] / 1000., p[1] / 1000.);
        match &self.drag {
            Some(Drag::Wall(a, b)) => mesh.mark(&[metres(a), metres(b)], 0.01),
            _ if !self.drawn.is_empty() => mesh.mark(&self.drawn.iter().map(metres).collect::<Vec<_>>(), 0.0095),
            _ => {}
        }
        let mut dots = mesh.picture(self.camera(), &DARK, size, fine);
        if !coarse {
            self.cost = began.elapsed();
        }
        // The window wants blue first.
        dots.chunks_exact_mut(4).for_each(|c| c.swap(0, 2));
        let frame = image::Frame::new(image::RgbaImage::from_raw(size.0 as u32, size.1 as u32, dots)?);
        let new = Arc::new(RenderImage::new(vec![frame]));
        if let Some((old, _)) = self.picture.replace((new.clone(), size)) {
            cx.drop_image(old, Some(window));
        }
        let seen = self.placed().and_then(|p| eye::picture(p, SEEN)).and_then(|mut dots| {
            dots.chunks_exact_mut(4).for_each(|c| c.swap(0, 2));
            image::RgbaImage::from_raw(SEEN.0 as u32, SEEN.1 as u32, dots)
        }).map(|i| Arc::new(RenderImage::new(vec![image::Frame::new(i)])));
        if let Some(old) = std::mem::replace(&mut self.seen, seen) {
            cx.drop_image(old, Some(window));
        }
        self.stale = false;
        Some(new)
    }

    // ---- The mouse ----

    fn pixels(&self, p: gpui::Point<Pixels>) -> (f64, f64) {
        let p = p - self.bounds.get().origin;
        (f64::from(f32::from(p.x)), f64::from(f32::from(p.y)))
    }
    fn floor(&self, at: (f64, f64)) -> Option<(f64, f64)> {
        self.camera().floor(at.0, at.1, self.size())
    }
    fn under(&self, at: (f64, f64)) -> Option<Item> {
        // A robot that is not built yet cannot be taken hold of.
        let ed = self.ed.as_ref().filter(|_| self.draft().is_none())?;
        pick(ed.scene(), self.placed().map(Arc::as_ref), self.camera(), at, self.size(), 8., ed.selected)
    }

    pub fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        window.focus(&self.focus, cx);
        let at = self.pixels(e.position);
        if self.ed.is_none() && self.draft().is_none() {
            return;
        }
        if e.button != MouseButton::Left {
            self.drag = Some(if self.plan || e.button == MouseButton::Right { Drag::Pan(at) } else { Drag::Orbit(at) });
            return;
        }
        let floor = self.floor(at);
        let place = floor.map(|p| [p.0 * 1000., p.1 * 1000.]);
        match (self.tool, place) {
            (Some(Tool::Shape(ix)), Some(p)) => {
                self.act(window, cx, |e| {
                    e.add(Shape::NEW[ix].1(), p, 0.);
                    true
                });
                if !e.modifiers.shift {
                    self.tool = None;
                }
                return cx.notify();
            }
            (Some(Tool::Wall), Some(p)) => {
                self.drag = Some(Drag::Wall(p, p));
                return;
            }
            (Some(Tool::Line), Some(p)) => {
                // The second press of a double click is at the last point already.
                let closes = self.drawn.len() > 2 && (self.drawn[0][0] - p[0]).hypot(self.drawn[0][1] - p[1]) < 30.;
                if e.click_count < 2 {
                    self.drawn.push(p);
                }
                if e.click_count >= 2 || closes {
                    self.finish_line(window, cx);
                    self.tool = None;
                }
                self.stale = true;
                return cx.notify();
            }
            _ => {}
        }
        let hit = self.under(at);
        if e.click_count == 2 && let (Some(Item::Thing(id)), Some(p)) = (hit, place) {
            return self.act(window, cx, |e| e.split(id, p));
        }
        if hit != self.selected() {
            self.select(hit, window, cx);
        }
        self.drag = match (hit, floor) {
            (Some(Item::Robot), Some(f)) if self.live.is_some() => {
                let r = self.live.as_ref().map(|l| l.motion.robot.at).unwrap_or_default();
                Some(Drag::Carry((r.x - f.0, r.y - f.1)))
            }
            (Some(_), Some(f)) => Some(Drag::Move { from: at, last: f, far: false }),
            _ if self.plan => Some(Drag::Pan(at)),
            _ => Some(Drag::Orbit(at)),
        };
        cx.notify();
    }

    pub fn mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.pixels(e.position);
        let size = self.size();
        match self.drag.clone() {
            Some(Drag::Pan(from)) => {
                self.camera_mut().pan(from, at, size);
                self.drag = Some(Drag::Pan(at));
            }
            Some(Drag::Orbit(from)) => {
                self.camera_mut().orbit((from.0 - at.0) * 0.008, (at.1 - from.1) * 0.006);
                self.drag = Some(Drag::Orbit(at));
            }
            Some(Drag::Move { from, last, far }) => {
                // A click that trembles is no drag.
                let far = far || (at.0 - from.0).hypot(at.1 - from.1) > 4.;
                let (Some(f), true) = (self.floor(at), far) else { return };
                let step = match self.selected() {
                    Some(Item::Mount(_) | Item::Wheel(_)) => 1.,
                    _ => edit::GRID,
                };
                let by = [f.0 - last.0, f.1 - last.1].map(|d| (d * 1000. / step).round() * step);
                self.drag = Some(Drag::Move { from, last: (last.0 + by[0] / 1000., last.1 + by[1] / 1000.), far });
                if by != [0., 0.] {
                    self.act(window, cx, |e| e.move_by("drag", by));
                }
                return;
            }
            Some(Drag::Carry(by)) => {
                let Some(f) = self.floor(at) else { return };
                let heading = self.live.as_ref().map_or(0., |l| solder_core::world::mechanics::tilt(l.motion.robot.turn).2);
                // It did not drive there.
                self.trail.clear();
                cx.emit(Event::Put(f.0 + by.0, f.1 + by.1, heading));
                return;
            }
            Some(Drag::Wall(a, _)) => {
                let Some(f) = self.floor(at) else { return };
                let mut b = [f.0 * 1000., f.1 * 1000.];
                if !e.modifiers.shift {
                    // Nearly straight ones become straight.
                    if (b[0] - a[0]).abs() < 25. { b[0] = a[0] }
                    if (b[1] - a[1]).abs() < 25. { b[1] = a[1] }
                }
                self.drag = Some(Drag::Wall(a, b));
                self.stale = true;
            }
            None => {
                let hover = if self.tool.is_some() { None } else { self.under(at) };
                if hover == self.hover {
                    return;
                }
                self.hover = hover;
                self.stale = true;
            }
        }
        cx.notify();
    }

    pub fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Wall(a, b)) => {
                self.act(window, cx, |e| {
                    e.add_wall(a, b);
                    true
                });
                if !e.modifiers.shift {
                    self.tool = None;
                }
            }
            Some(Drag::Move { .. }) => if let Some(ed) = &mut self.ed {
                ed.rest();
            },
            _ => {}
        }
        self.stale = true;
        cx.notify();
    }

    pub fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (at, size) = (self.pixels(e.position), self.size());
        let by = match e.delta {
            // Two fingers move the plan, as in the other drawings, and zoom with a key held.
            ScrollDelta::Pixels(d) if self.plan && !e.modifiers.control && !e.modifiers.platform => {
                let to = (at.0 + f64::from(f32::from(d.x)), at.1 + f64::from(f32::from(d.y)));
                self.camera_mut().pan(at, to, size);
                return cx.notify();
            }
            ScrollDelta::Pixels(d) => f64::from(f32::from(d.y).clamp(-60., 60.)) * 0.008,
            ScrollDelta::Lines(d) => f64::from(d.y.clamp(-3., 3.)) * 0.14,
        };
        self.camera_mut().zoom(by.exp(), at, size);
        cx.notify();
    }

    pub fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (at, size) = (self.pixels(e.position), self.size());
        self.camera_mut().zoom(f64::from(1. + e.delta), at, size);
        cx.notify();
    }

    pub fn drags(&self) -> bool {
        self.drag.is_some()
    }

    // ---- Keys ----

    pub fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if self.ed.is_none() || k.modifiers.function || k.modifiers.alt {
            return;
        }
        if k.modifiers.platform || k.modifiers.control {
            if k.key == "d" {
                self.act(window, cx, Editor::duplicate);
                cx.stop_propagation();
            }
            return;
        }
        let step = if k.modifiers.shift { 1. } else { edit::GRID };
        let mut shift = |x: f64, y: f64| self.act(window, cx, |e| e.move_by("keys", [x * step, y * step]));
        match k.key.as_str() {
            "left" => shift(-1., 0.),
            "right" => shift(1., 0.),
            "up" => shift(0., 1.),
            "down" => shift(0., -1.),
            "r" => {
                let by = if k.modifiers.shift { -15. } else { 15. };
                self.act(window, cx, |e| e.turn_by("turn", by));
            }
            "escape" => {
                if self.drawn.is_empty() && self.tool.is_none() {
                    self.select(None, window, cx);
                }
                (self.tool, self.drag) = (None, None);
                self.drawn.clear();
                self.stale = true;
            }
            "enter" if !self.drawn.is_empty() => {
                self.finish_line(window, cx);
                self.tool = None;
            }
            "f" => self.fit(cx),
            "2" => self.look(true, cx),
            "3" => self.look(false, cx),
            "w" => self.take(Some(Tool::Wall), window, cx),
            "l" => self.take(Some(Tool::Line), window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

pub fn number(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse().ok().filter(|v: &f64| v.is_finite())
}

/// Without digits that say nothing.
pub fn plain(v: f64) -> String {
    let v = (v * 1000.).round() / 1000. + 0.;
    v.to_string()
}

impl Workspace {
    pub fn world_changed_on_disk(&self) -> bool {
        let Some(p) = &self.project else { return false };
        disk::read_to_string(p.root.join(Scene::FILE)).ok() != self.world_on_disk
    }

    /// Reads the world of a project that was just opened.
    pub fn load_world(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        self.world_on_disk = disk::read_to_string(p.root.join(Scene::FILE)).ok();
        let read = self.world_on_disk.as_deref().map(Scene::from_text).transpose();
        let circuit = self.bench.circuit.clone();
        self.arena.update(cx, |a, cx| {
            let (scene, wrong) = match read {
                Ok(s) => (s, None),
                Err(e) => (None, Some(e)),
            };
            a.unreadable = wrong;
            a.open(scene, circuit, window, cx);
        });
        self.give_world(cx);
    }

    /// Takes over what another program wrote.
    pub fn adopt_world(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let text = disk::read_to_string(p.root.join(Scene::FILE)).ok();
        match text.as_deref().map(Scene::from_text) {
            Some(Ok(scene)) if self.arena.read(cx).unreadable.is_none() => {
                self.world_on_disk = text;
                self.arena.update(cx, |a, cx| a.replace(scene, window, cx));
                self.give_world(cx);
            }
            _ => self.load_world(window, cx),
        }
    }

    pub fn on_arena(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Put(x, y, heading) => if let Some(s) = self.session.simulation() {
                s.put_robot(*x, *y, *heading);
            },
            Event::Changed => self.save_world(window, cx),
            Event::Real => self.toggle_real(window, cx),
            Event::Builder => self.toggle_builder(window, cx),
            Event::Planned => self.plan_robot(cx),
            Event::Build => self.build_robot(window, cx),
            Event::Circuit => (self.show_circuit, self.show_world) = (true, false),
            Event::Code => if let Some(main) = self.project.as_ref().and_then(|p| p.main_file()) {
                self.open_file(&main, None, window, cx);
            },
        }
        cx.notify();
    }

    fn save_world(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some(scene)) = (&self.project, self.arena.read(cx).scene().cloned()) else { return };
        if self.world_changed_on_disk() {
            // Its change is a step of its own, on top of the one that is not saved.
            self.adopt_world(window, cx);
            return self.notify_error("Another program changed the world just now, so your last step was not saved. Undo brings your version back.", window, cx);
        }
        let new = self.world_on_disk.is_none();
        if let Err(e) = scene.save(&p.root) {
            return self.notify_error(format!("Cannot save world.json: {e}"), window, cx);
        }
        self.world_on_disk = disk::read_to_string(p.root.join(Scene::FILE)).ok();
        self.give_world(cx);
        if new {
            self.refresh_tree(cx);
        }
        // An open world.json tab follows along.
        self.sync_from_disk(window, cx);
    }

    /// Hands the world to a running simulation.
    pub fn give_world(&self, cx: &Context<Self>) {
        if let Some(s) = self.session.simulation() {
            s.set_scene(self.arena.read(cx).scene().cloned());
        }
    }

    /// After a change of the circuit. The motors and sensors of the robot come from there.
    pub fn world_follows(&mut self, cx: &mut Context<Self>) {
        let circuit = &self.bench.circuit;
        if self.arena.update(cx, |a, cx| a.follow_circuit(circuit, cx)) {
            // It is written with the next change here, or stays as it can be worked out again.
            self.give_world(cx);
        }
    }

    pub fn open_world(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.show_circuit, self.show_world) = (true, true);
        let focus = self.arena.read(cx).focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }
}
