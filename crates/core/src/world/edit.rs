//! Changing a scene, step by step, with undo: what is where, dragging, and the numbers of
//! each thing. Shared by the apps.

use super::draw::Camera;
use super::math::{V3, v3};
use super::place::{Placed, mount};
use super::scene::{Mount, Scene, Shape, Wheel};
use super::shapes::Room;
use std::collections::HashMap;

const STEPS: usize = 200;
const MM: f64 = 1e-3;
/// Things are put onto this grid by hand, in millimetres. Exact numbers go into the form.
pub const GRID: f64 = 10.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Item {
    Robot,
    /// Parts on the robot, by their number in the circuit.
    Wheel(u32),
    Mount(u32),
    Thing(u32),
    /// A point of a line.
    Point(u32, usize),
}

/// A number that can be typed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub value: f64,
    pub least: f64,
    pub most: f64,
}

/// A switch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub key: &'static str,
    pub label: &'static str,
    pub on: bool,
}

const FAR: f64 = 50_000.;

/// A number of something: how it is called, its limits, and where it is.
type Access<'a> = (&'static str, &'static str, &'static str, f64, f64, &'a mut f64);

fn numbers(s: &mut Scene, item: Option<Item>) -> Vec<Access<'_>> {
    let place = |at: &'static str| if at == "x" { ("x", "x", "mm", -FAR, FAR) } else { ("y", "y", "mm", -FAR, FAR) };
    fn with<'a>(a: (&'static str, &'static str, &'static str, f64, f64), v: &'a mut f64) -> Access<'a> {
        (a.0, a.1, a.2, a.3, a.4, v)
    }
    match item {
        None => {
            let f = &mut s.floor;
            vec![
                with(("width", "Width", "mm", 100., FAR), &mut f.width),
                with(("depth", "Depth", "mm", 100., FAR), &mut f.depth),
                with(("wall", "Wall", "mm", 0., 5000.), &mut f.wall),
                with(("reflection", "Brightness", "%", 0., 100.), &mut f.reflection),
            ]
        }
        Some(Item::Robot) => {
            let r = &mut s.robot;
            let [x, y] = &mut r.at;
            vec![
                with(place("x"), x),
                with(place("y"), y),
                with(("heading", "Heading", "°", -360., 360.), &mut r.heading),
                with(("length", "Length", "mm", 10., 2000.), &mut r.body.length),
                with(("width", "Width", "mm", 10., 2000.), &mut r.body.width),
                with(("height", "Height", "mm", 1., 2000.), &mut r.body.height),
                with(("clearance", "Underside", "mm", 0., 1000.), &mut r.body.clearance),
                with(("ahead", "Ahead", "mm", -1000., 1000.), &mut r.body.ahead),
                with(("mass", "Mass", "g", 10., 100_000.), &mut r.mass),
                with(("grip", "Grip", "", 0., 3.), &mut r.grip),
            ]
        }
        Some(Item::Wheel(part)) => match s.robot.wheels.iter_mut().find(|w| w.part == part) {
            Some(Wheel { at: [x, y], diameter, width, .. }) => vec![
                with(("x", "Ahead", "mm", -2000., 2000.), x),
                with(("y", "Left", "mm", -2000., 2000.), y),
                with(("diameter", "Diameter", "mm", 5., 1000.), diameter),
                with(("width", "Width", "mm", 1., 500.), width),
            ],
            None => Vec::new(),
        },
        Some(Item::Mount(part)) => match s.robot.mounts.iter_mut().find(|m| m.part == part) {
            Some(Mount { at: [x, y, z], heading, tilt, .. }) => vec![
                with(("x", "Ahead", "mm", -2000., 2000.), x),
                with(("y", "Left", "mm", -2000., 2000.), y),
                with(("z", "Height", "mm", -100., 2000.), z),
                with(("heading", "Turned", "°", -360., 360.), heading),
                with(("tilt", "Tilted down", "°", -90., 90.), tilt),
            ],
            None => Vec::new(),
        },
        Some(Item::Point(id, ix)) => match s.thing_mut(id).map(|t| &mut t.shape) {
            Some(Shape::Line { points, .. }) if ix < points.len() => {
                let [x, y] = &mut points[ix];
                vec![with(place("x"), x), with(place("y"), y)]
            }
            _ => Vec::new(),
        },
        Some(Item::Thing(id)) => {
            let Some(t) = s.thing_mut(id) else { return Vec::new() };
            let [x, y] = &mut t.at;
            let mut out = vec![with(place("x"), x), with(place("y"), y)];
            if !matches!(t.shape, Shape::Post { .. } | Shape::Lamp { .. }) {
                out.push(with(("turn", "Turned", "°", -360., 360.), &mut t.turn));
            }
            const LONG: (&str, &str, &str, f64, f64) = ("length", "Length", "mm", 1., FAR);
            const WIDE: (&str, &str, &str, f64, f64) = ("width", "Width", "mm", 1., FAR);
            const HIGH: (&str, &str, &str, f64, f64) = ("height", "Height", "mm", 1., 5000.);
            const BRIGHT: (&str, &str, &str, f64, f64) = ("reflection", "Brightness", "%", 0., 100.);
            out.extend(match &mut t.shape {
                Shape::Box { length, width, height, reflection } | Shape::Ramp { length, width, height, reflection } => {
                    vec![with(LONG, length), with(WIDE, width), with(HIGH, height), with(BRIGHT, reflection)]
                }
                Shape::Post { diameter, height, reflection } => vec![with(("diameter", "Diameter", "mm", 1., FAR), diameter), with(HIGH, height), with(BRIGHT, reflection)],
                Shape::Line { width, reflection, .. } => vec![with(WIDE, width), with(BRIGHT, reflection)],
                Shape::Lamp { height, light } => vec![with(HIGH, height), with(("light", "Light", "%", 0., 100.), light)],
            });
            out
        }
    }
}

pub fn fields(s: &Scene, item: Option<Item>) -> Vec<Field> {
    numbers(&mut s.clone(), item).into_iter().map(|(key, label, unit, least, most, v)| Field { key, label, unit, value: *v, least, most }).collect()
}

fn flags(s: &mut Scene, item: Option<Item>) -> Vec<(&'static str, &'static str, &mut bool)> {
    match item {
        Some(Item::Robot) => vec![("round", "Round body", &mut s.robot.body.round)],
        Some(Item::Wheel(part)) => s.robot.wheels.iter_mut().find(|w| w.part == part).map(|w| ("reversed", "Turns the other way", &mut w.reversed)).into_iter().collect(),
        Some(Item::Thing(id)) => match s.thing_mut(id).map(|t| &mut t.shape) {
            Some(Shape::Line { closed, .. }) => vec![("closed", "Closed", closed)],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub fn choices(s: &Scene, item: Option<Item>) -> Vec<Choice> {
    flags(&mut s.clone(), item).into_iter().map(|(key, label, on)| Choice { key, label, on: *on }).collect()
}

/// Sets a number or a switch (0 or 1) by its key. Values beyond the limits are refused.
pub fn set(s: &mut Scene, item: Option<Item>, key: &str, value: f64) -> Result<(), String> {
    if let Some(f) = flags(s, item).into_iter().find(|f| f.0 == key) {
        *f.2 = value != 0.;
        return Ok(());
    }
    let all = numbers(s, item);
    let known = all.iter().map(|n| n.0).collect::<Vec<_>>().join(", ");
    let Some((_, label, unit, least, most, v)) = all.into_iter().find(|n| n.0 == key) else {
        return Err(if known.is_empty() { "That is not in the world.".into() } else { format!("There is no \"{key}\" here, only {known}.") });
    };
    if !(least..=most).contains(&value) {
        return Err(format!("{label} goes from {least} to {most} {unit}").trim_end().to_string() + ".");
    }
    *v = value;
    Ok(())
}

fn exists(s: &Scene, item: Item) -> bool {
    match item {
        Item::Robot => true,
        Item::Wheel(p) => s.robot.wheels.iter().any(|w| w.part == p),
        Item::Mount(p) => s.robot.mounts.iter().any(|m| m.part == p),
        Item::Thing(id) => s.thing(id).is_some(),
        Item::Point(id, ix) => matches!(s.thing(id).map(|t| &t.shape), Some(Shape::Line { points, .. }) if ix < points.len()),
    }
}

fn round(v: f64) -> f64 {
    (v / GRID).round() * GRID
}

/// Turns a point by degrees.
fn turned(p: [f64; 2], degrees: f64) -> [f64; 2] {
    let (s, c) = degrees.to_radians().sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c]
}

/// Points of a line in the room, in millimetres.
pub fn corners(s: &Scene, id: u32) -> Vec<[f64; 2]> {
    let Some(t) = s.thing(id) else { return Vec::new() };
    let Shape::Line { points, .. } = &t.shape else { return Vec::new() };
    points.iter().map(|p| turned(*p, t.turn)).map(|p| [p[0] + t.at[0], p[1] + t.at[1]]).collect()
}

#[derive(Clone)]
pub struct Editor {
    scene: Scene,
    pub selected: Option<Item>,
    undo: Vec<(Scene, Option<Item>)>,
    redo: Vec<(Scene, Option<Item>)>,
    /// What the last change was about. The next one of the same kind belongs to it.
    going: String,
    /// Places of parts that left the circuit. Undo there brings them back.
    gone: (Vec<Wheel>, Vec<Mount>),
}

impl Editor {
    pub fn new(scene: Scene) -> Self {
        Self { scene, selected: None, undo: Vec::new(), redo: Vec::new(), going: String::new(), gone: Default::default() }
    }
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Changes something as one step. Steps with the same `about` that follow each other are
    /// one for undo, such as a drag. An empty one always stands alone.
    pub fn change(&mut self, about: &str, work: impl FnOnce(&mut Scene)) -> bool {
        let before = self.scene.clone();
        work(&mut self.scene);
        if self.scene == before {
            return false;
        }
        if about.is_empty() || self.going != about {
            self.undo.push((before, self.selected));
            if self.undo.len() > STEPS {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.going = about.into();
        true
    }
    /// The next change is a step of its own.
    pub fn rest(&mut self) {
        self.going.clear();
    }
    fn swap(&mut self, back: bool) -> bool {
        self.rest();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((scene, selected)) = from.pop() else { return false };
        to.push((std::mem::replace(&mut self.scene, scene), std::mem::replace(&mut self.selected, selected)));
        self.keep_selection();
        true
    }
    pub fn undo(&mut self) -> bool {
        self.swap(true)
    }
    pub fn redo(&mut self) -> bool {
        self.swap(false)
    }
    pub fn can(&self) -> (bool, bool) {
        (!self.undo.is_empty(), !self.redo.is_empty())
    }
    /// Takes a scene from outside, such as the file on disk, as one step.
    pub fn replace(&mut self, scene: Scene) {
        self.change("", |s| *s = scene);
        self.keep_selection();
    }
    fn keep_selection(&mut self) {
        self.selected = self.selected.filter(|i| exists(&self.scene, *i));
    }
    pub fn select(&mut self, item: Option<Item>) {
        self.rest();
        self.selected = item.filter(|i| exists(&self.scene, *i));
    }

    pub fn set(&mut self, key: &str, value: f64) -> Result<(), String> {
        let item = self.selected;
        let mut out = Ok(());
        self.change(key, |s| out = set(s, item, key, value));
        out
    }

    /// Puts something new somewhere, in millimetres, and selects it.
    pub fn add(&mut self, shape: Shape, at: [f64; 2], turn: f64) -> u32 {
        let mut id = 0;
        self.change("", |s| id = s.add(shape, at.map(round), turn));
        self.selected = Some(Item::Thing(id));
        id
    }

    /// A wall from one place to another.
    pub fn add_wall(&mut self, from: [f64; 2], to: [f64; 2]) -> u32 {
        let (from, to) = (from.map(round), to.map(round));
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let long = dx.hypot(dy);
        let Shape::Box { width, height, reflection, length } = Shape::NEW[0].1() else { unreachable!("a wall is a box") };
        let length = if long < 30. { length } else { long + width };
        let mut id = 0;
        let turn = (dy.atan2(dx).to_degrees() * 10.).round() / 10.;
        self.change("", |s| id = s.add(Shape::Box { length: (length * 10.).round() / 10., width, height, reflection }, [(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.], turn));
        self.selected = Some(Item::Thing(id));
        id
    }

    /// A line through these places. With its end at its start, it is closed.
    pub fn add_line(&mut self, places: &[[f64; 2]]) -> Option<u32> {
        let mut points: Vec<[f64; 2]> = places.iter().map(|p| p.map(round)).collect();
        points.dedup();
        let closed = points.len() > 3 && points.first().zip(points.last()).is_some_and(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]) < 30.);
        if closed {
            points.pop();
        }
        if points.len() < 2 {
            return None;
        }
        let side = |i: usize| points.iter().map(|p| p[i]).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
        let middle = [0, 1].map(|i| round((side(i).0 + side(i).1) / 2.));
        points.iter_mut().for_each(|p| *p = [p[0] - middle[0], p[1] - middle[1]]);
        let Shape::Line { width, reflection, .. } = Shape::NEW[3].1() else { unreachable!("a line") };
        let mut id = 0;
        self.change("", |s| id = s.add(Shape::Line { points, width, closed, reflection }, middle, 0.));
        self.selected = Some(Item::Thing(id));
        Some(id)
    }

    /// Moves what is selected, in millimetres of the room.
    pub fn move_by(&mut self, about: &str, by: [f64; 2]) -> bool {
        let Some(item) = self.selected else { return false };
        self.change(about, |s| {
            let heading = s.robot.heading;
            match item {
                Item::Robot => s.robot.at = [s.robot.at[0] + by[0], s.robot.at[1] + by[1]],
                Item::Thing(id) => if let Some(t) = s.thing_mut(id) {
                    t.at = [t.at[0] + by[0], t.at[1] + by[1]];
                },
                // These count in the axes of the robot, or of the line.
                Item::Wheel(p) => if let Some(w) = s.robot.wheels.iter_mut().find(|w| w.part == p) {
                    let by = turned(by, -heading);
                    w.at = [tidy(w.at[0] + by[0]), tidy(w.at[1] + by[1])];
                },
                Item::Mount(p) => if let Some(m) = s.robot.mounts.iter_mut().find(|m| m.part == p) {
                    let by = turned(by, -heading);
                    (m.at[0], m.at[1]) = (tidy(m.at[0] + by[0]), tidy(m.at[1] + by[1]));
                },
                Item::Point(id, ix) => if let Some(t) = s.thing_mut(id) {
                    let by = turned(by, -t.turn);
                    if let Shape::Line { points, .. } = &mut t.shape && let Some(p) = points.get_mut(ix) {
                        *p = [tidy(p[0] + by[0]), tidy(p[1] + by[1])];
                    }
                },
            }
        })
    }

    /// Turns what is selected to the left.
    pub fn turn_by(&mut self, about: &str, degrees: f64) -> bool {
        let Some(item) = self.selected else { return false };
        let key = match item {
            Item::Robot | Item::Mount(_) => "heading",
            Item::Thing(_) => "turn",
            _ => return false,
        };
        let Some(now) = fields(&self.scene, Some(item)).into_iter().find(|f| f.key == key) else { return false };
        let to = (now.value + degrees + 180.).rem_euclid(360.) - 180.;
        self.change(about, |s| drop(set(s, Some(item), key, tidy(to))))
    }

    /// Takes away what is selected. Wheels and sensors go with their part of the circuit.
    pub fn remove(&mut self) -> bool {
        match self.selected {
            Some(Item::Thing(id)) => {
                self.change("", |s| s.things.retain(|t| t.id != id));
                self.selected = None;
                true
            }
            Some(Item::Point(id, ix)) => {
                let done = self.change("", |s| if let Some(Shape::Line { points, .. }) = s.thing_mut(id).map(|t| &mut t.shape) && points.len() > 2 {
                    points.remove(ix);
                });
                self.selected = Some(Item::Thing(id));
                done
            }
            _ => false,
        }
    }

    pub fn duplicate(&mut self) -> bool {
        let Some(Item::Thing(id)) = self.selected else { return false };
        let Some(t) = self.scene.thing(id).cloned() else { return false };
        self.change("", |s| {
            let new = s.add(t.shape, [t.at[0] + 5. * GRID, t.at[1] - 5. * GRID], t.turn);
            s.thing_mut(new).expect("it was just added").extra = t.extra;
        });
        self.selected = self.scene.things.last().map(|t| Item::Thing(t.id));
        true
    }

    /// A new point of a line at a place on it, in millimetres.
    pub fn split(&mut self, id: u32, at: [f64; 2]) -> bool {
        let points = corners(&self.scene, id);
        let Some(t) = self.scene.thing(id) else { return false };
        let Shape::Line { closed, .. } = t.shape else { return false };
        let n = points.len();
        let away = |i: usize| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            super::shapes::Tape { id: 0, points: vec![(a[0], a[1]), (b[0], b[1])], half: 0., reflection: 0. }.away(at[0], at[1])
        };
        let Some(after) = (0..if closed { n } else { n - 1 }).min_by(|a, b| away(*a).total_cmp(&away(*b))) else { return false };
        let new = turned([round(at[0]) - t.at[0], round(at[1]) - t.at[1]], -t.turn).map(tidy);
        self.change("", |s| if let Some(Shape::Line { points, .. }) = s.thing_mut(id).map(|t| &mut t.shape) {
            points.insert(after + 1, new);
        });
        self.selected = Some(Item::Point(id, after + 1));
        true
    }

    /// Cuts the corners of a line, so that a robot can follow it.
    pub fn smooth(&mut self, id: u32) -> bool {
        self.change("", |s| if let Some(Shape::Line { points, closed, .. }) = s.thing_mut(id).map(|t| &mut t.shape) && points.len() > 2 && points.len() < 400 {
            let n = points.len();
            let between = |a: [f64; 2], b: [f64; 2], k: f64| [tidy(a[0] + (b[0] - a[0]) * k), tidy(a[1] + (b[1] - a[1]) * k)];
            let mut new = Vec::with_capacity(2 * n);
            for i in 0..if *closed { n } else { n - 1 } {
                let (a, b) = (points[i], points[(i + 1) % n]);
                // The ends of an open line stay.
                new.push(if i == 0 && !*closed { a } else { between(a, b, 0.25) });
                new.push(if i == n - 2 && !*closed { b } else { between(a, b, 0.75) });
            }
            *points = new;
        })
    }

    /// Follows the circuit: new motors and sensors get a place, and gone ones leave theirs.
    /// This is no step for undo, because the circuit has its own.
    pub fn follow(&mut self, circuit: &crate::circuit::Circuit) -> bool {
        let before = self.scene.robot.clone();
        let gone = self.scene.drop_missing(circuit);
        let r = &mut self.scene.robot;
        self.gone.0.extend(before.wheels.into_iter().filter(|w| !r.wheels.iter().any(|o| o.part == w.part)));
        self.gone.1.extend(before.mounts.into_iter().filter(|m| !r.mounts.iter().any(|o| o.part == m.part)));
        let back = |part: u32, ok: fn(crate::circuit::Kind) -> bool| circuit.part(part).is_some_and(|p| ok(p.kind));
        let mut new = false;
        for w in self.gone.0.extract_if(.., |w| back(w.part, super::scene::drives)) {
            r.wheels.push(w);
            new = true;
        }
        for m in self.gone.1.extract_if(.., |m| back(m.part, super::scene::senses)) {
            r.mounts.push(m);
            new = true;
        }
        let new = self.scene.adopt(circuit) || new;
        self.keep_selection();
        gone || new
    }
}

fn tidy(v: f64) -> f64 {
    (v * 100.).round() / 100.
}

/// What is under the pointer, and the point of the floor there or of its surface, in metres.
/// `near` is how far beside something still counts, in the same measure as `at`.
pub fn pick(scene: &Scene, placed: Option<&Placed>, camera: &Camera, at: (f64, f64), size: (f64, f64), near: f64, chosen: Option<Item>) -> Option<Item> {
    let (from, way) = camera.ray(at.0, at.1, size);
    let shown = |p: V3, reach: f64| camera.show(p, size).is_some_and(|q| (q.0 - at.0).hypot(q.1 - at.1) <= reach);
    // The points of a chosen line come first, then the parts of a chosen robot.
    if let Some(Item::Thing(id) | Item::Point(id, _)) = chosen {
        let points = corners(scene, id);
        if let Some(ix) = points.iter().position(|p| shown(v3(p[0] * MM, p[1] * MM, 0.), near)) {
            return Some(Item::Point(id, ix));
        }
    }
    let robot = robot(scene, placed);
    if matches!(chosen, Some(Item::Robot | Item::Wheel(_) | Item::Mount(_))) {
        let none = HashMap::new();
        let servos = placed.map_or(&none, |p| &p.servos);
        let best = scene.robot.mounts.iter().map(|m| (Item::Mount(m.part), robot.then(&mount(scene, m.part, servos)).at))
            .chain(scene.robot.wheels.iter().map(|w| (Item::Wheel(w.part), robot.point(v3(w.at[0], w.at[1], w.diameter / 2.) * MM))))
            .filter_map(|(i, p)| camera.show(p, size).map(|q| (i, (q.0 - at.0).hypot(q.1 - at.1)))).filter(|b| b.1 <= near * 1.5)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((item, _)) = best {
            return Some(item);
        }
    }
    for t in &scene.things {
        if let Shape::Lamp { height, .. } = t.shape && shown(v3(t.at[0], t.at[1], height) * MM, near * 1.5) {
            return Some(Item::Thing(t.id));
        }
    }
    let room = Room::new(scene);
    let hit = room.first(from, way, f64::MAX);
    let b = &scene.robot.body;
    let (_, _, heading) = super::mechanics::tilt(robot.turn);
    let middle = robot.point(v3(b.ahead * MM, 0., 0.));
    let wide = scene.robot.wheels.iter().map(|w| w.at[1].abs() + w.width / 2.).fold(b.width / 2., f64::max);
    let hull = super::shapes::Solid {
        id: 0, at: (middle.x, middle.y), turn: heading, reflection: 0.,
        form: super::shapes::Form::Box(b.length / 2. * MM, wide * MM, (b.clearance + b.height) * MM + robot.at.z + 0.005),
    };
    if let Some((away, _)) = hull.hit(from, way) && hit.is_none_or(|h| away < h.1) {
        return Some(Item::Robot);
    }
    if let Some((id, _)) = hit.filter(|h| h.0 != 0) {
        return Some(Item::Thing(id));
    }
    let (x, y) = camera.floor(at.0, at.1, size)?;
    // How much of the floor lies beside the pointer that still counts.
    let slack = camera.floor(at.0 + near, at.1, size).map_or(0., |p| (p.0 - x).hypot(p.1 - y)) * 0.6;
    room.tapes.iter().rev().find(|t| t.away(x, y) <= t.half + slack).map(|t| Item::Thing(t.id))
}

/// Where the robot is, or starts.
pub fn robot(scene: &Scene, placed: Option<&Placed>) -> super::math::Pose {
    let r = &scene.robot;
    placed.map_or_else(|| super::math::Pose { at: v3(r.at[0] * MM, r.at[1] * MM, 0.), turn: super::math::Quat::about(V3::UP, r.heading.to_radians()) }, |p| p.motion.robot)
}
