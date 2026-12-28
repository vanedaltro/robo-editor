//! Pictures of a scene in three dimensions. They are worked out here, dot by dot, so the
//! desktop app, the browser and the terminal all show the same.

use super::math::{Pose, Quat, V3, v3};
use super::edit::Item;
use super::place::{Placed, mount};
use super::scene::{Scene, Shape};
use super::shapes::{Form, Room};
use crate::circuit::{Circuit, Kind};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};

const MM: f64 = 1e-3;

/// Where the picture is taken from: it turns around a point and looks at it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: V3,
    /// Radians: 0 looks along x, and up is straight down onto the floor at a quarter turn.
    pub around: f64,
    pub above: f64,
    pub away: f64,
    /// Without perspective, as a plan.
    pub flat: bool,
}

impl Camera {
    /// Sees the whole floor.
    pub fn over(scene: &Scene) -> Self {
        let (w, d) = (scene.floor.width * MM, scene.floor.depth * MM);
        Camera { target: v3(w / 2., d / 2., 0.), around: FRAC_PI_2 * 0.86, above: 0.85, away: w.max(d * 1.3) * 1.2, flat: false }
    }
    pub fn plan(scene: &Scene) -> Self {
        Camera { around: FRAC_PI_2, above: FRAC_PI_2, flat: true, away: (scene.floor.depth + 100.).max(scene.floor.width / 1.5) * MM / 0.8, ..Self::over(scene) }
    }
    /// Shows the whole room in the middle of a picture of this size, with some room around it.
    pub fn fit(mut self, scene: &Scene, size: (f64, f64)) -> Self {
        let (w, d, h) = (scene.floor.width * MM, scene.floor.depth * MM, scene.floor.wall * MM);
        let corners: Vec<V3> = [0., h].iter().flat_map(|z| [v3(0., 0., *z), v3(w, 0., *z), v3(w, d, *z), v3(0., d, *z)]).collect();
        let free = (size.0 - 48.).max(size.0 * 0.5).min(size.0).max(1.);
        // The bar with the buttons is above.
        let (top, bottom) = if size.1 > 300. { (56., 28.) } else { (4., 4.) };
        for _ in 0..12 {
            let shown: Vec<_> = corners.iter().filter_map(|c| self.show(*c, size)).collect();
            if shown.len() < corners.len() {
                self.away *= 2.;
                continue;
            }
            let side = |f: &dyn Fn(&(f64, f64, f64)) -> f64| shown.iter().map(f).fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
            let ((l, r), (t, b)) = (side(&|p| p.0), side(&|p| p.1));
            self.pan(((l + r) / 2., (t + b) / 2.), (size.0 / 2., (size.1 + top - bottom) / 2.), size);
            self.away *= ((r - l) / free).max((b - t) / (size.1 - top - bottom));
        }
        self
    }

    /// The directions right, up and into the picture.
    pub fn axes(&self) -> (V3, V3, V3) {
        let ((sa, ca), (su, cu)) = (self.around.sin_cos(), self.above.sin_cos());
        let into = v3(ca * cu, sa * cu, -su);
        let right = v3(sa, -ca, 0.);
        (right, right.cross(into), into)
    }
    pub fn eye(&self) -> V3 {
        self.target - self.axes().2 * self.away
    }
    /// Half the height of the picture at a distance of 1.
    const SLOPE: f64 = 0.4;

    /// Where a point is in a picture of this size, and how far away, if it is in front.
    pub fn show(&self, p: V3, size: (f64, f64)) -> Option<(f64, f64, f64)> {
        let (right, up, into) = self.axes();
        let d = p - self.eye();
        let far = d.dot(into);
        let k = size.1 / 2. / Self::SLOPE / if self.flat { self.away } else if far > 0.01 { far } else { return None };
        Some((size.0 / 2. + d.dot(right) * k, size.1 / 2. - d.dot(up) * k, far))
    }

    /// From where and along which way a place in the picture looks.
    pub fn ray(&self, x: f64, y: f64, size: (f64, f64)) -> (V3, V3) {
        let (right, up, into) = self.axes();
        let k = Self::SLOPE * 2. / size.1;
        let (u, v) = ((x - size.0 / 2.) * k, (size.1 / 2. - y) * k);
        if self.flat {
            (self.eye() + (right * u + up * v) * self.away, into)
        } else {
            (self.eye(), (into + right * u + up * v).unit())
        }
    }

    /// Goes around what it looks at. It stays above the floor.
    pub fn orbit(&mut self, around: f64, above: f64) {
        self.around += around;
        self.above = (self.above + above).clamp(0.03, FRAC_PI_2);
    }

    /// Goes nearer to a place in the picture, or away from it with less than 1.
    pub fn zoom(&mut self, by: f64, at: (f64, f64), size: (f64, f64)) {
        let before = self.floor(at.0, at.1, size);
        let away = (self.away / by).clamp(0.12, 150.);
        let by = self.away / away;
        self.away = away;
        if self.flat {
            if let (Some(a), Some(b)) = (before, self.floor(at.0, at.1, size)) {
                self.target = self.target + v3(a.0 - b.0, a.1 - b.1, 0.);
            }
        } else if let Some(a) = before.filter(|a| (a.0 - self.target.x).hypot(a.1 - self.target.y) < 3. * away) {
            let part = 1. - 1. / by;
            self.target = self.target + v3(a.0 - self.target.x, a.1 - self.target.y, 0.) * part;
        }
    }

    /// Moves so that the floor follows the pointer.
    pub fn pan(&mut self, from: (f64, f64), to: (f64, f64), size: (f64, f64)) {
        if let (Some(a), Some(b)) = (self.floor(from.0, from.1, size), self.floor(to.0, to.1, size)) {
            let by = v3(a.0 - b.0, a.1 - b.1, 0.);
            // Near the horizon, a little on the screen is far on the floor.
            self.target = self.target + by * (self.away / by.length().max(1e-9)).min(1.);
        }
    }

    /// The point of the floor that a place in the picture shows.
    pub fn floor(&self, x: f64, y: f64, size: (f64, f64)) -> Option<(f64, f64)> {
        let (from, way) = self.ray(x, y, size);
        (way.z < -1e-6).then(|| {
            let p = from + way * (from.z / -way.z);
            (p.x, p.y)
        })
    }
}

/// Colours as 0xRRGGBB.
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub sky: u32,
    pub floor: u32,
    pub grid: u32,
    pub wall: u32,
    pub robot: u32,
    pub mark: u32,
    pub beam: u32,
}

pub const DARK: Paint = Paint { sky: 0x0e1512, floor: 0xb9beb4, grid: 0xa8aea4, wall: 0x7d8a86, robot: 0x2f7d5b, mark: 0xe8a33d, beam: 0x3fb6a8 };

#[derive(Clone, Copy, PartialEq)]
enum How {
    Solid,
    /// Without light and shade.
    Bright,
    /// Darkens what is there, once.
    Shadow,
    /// Lets this much of the ground through.
    Glass(f32),
}

#[derive(Clone, Copy)]
struct Triangle {
    at: [V3; 3],
    color: u32,
    how: How,
}

/// The surfaces of a scene.
#[derive(Default)]
pub struct Mesh(Vec<Triangle>);

/// From where the light comes.
const SUN: V3 = v3(-0.42, -0.3, 0.86);

impl Mesh {
    fn quad(&mut self, p: [V3; 4], color: u32, how: How) {
        self.0.push(Triangle { at: [p[0], p[1], p[2]], color, how });
        self.0.push(Triangle { at: [p[0], p[2], p[3]], color, how });
    }

    fn flat(&mut self, from: (f64, f64), to: (f64, f64), half: f64, z: f64, color: u32, how: How) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let l = dx.hypot(dy).max(1e-9);
        let (nx, ny) = (-dy / l * half, dx / l * half);
        self.quad([v3(from.0 - nx, from.1 - ny, z), v3(to.0 - nx, to.1 - ny, z), v3(to.0 + nx, to.1 + ny, z), v3(from.0 + nx, from.1 + ny, z)], color, how);
    }

    fn disc(&mut self, at: V3, r: f64, z: f64, color: u32) {
        let edge = |i: usize| { let (s, c) = (i as f64 / 16. * TAU).sin_cos(); v3(at.x + r * c, at.y + r * s, z) };
        (0..16).for_each(|i| self.0.push(Triangle { at: [v3(at.x, at.y, z), edge(i), edge(i + 1)], color, how: How::Solid }));
    }

    /// Eight corners: four below, then four above, each to the left around.
    fn block(&mut self, c: [V3; 8], color: u32) {
        for f in [[3, 2, 1, 0], [4, 5, 6, 7], [0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]] {
            self.quad(f.map(|i| c[i]), color, How::Solid);
        }
        self.shadow(&c);
    }

    /// A block around the middle of its lower side.
    fn cuboid(&mut self, pose: &Pose, size: V3, color: u32) {
        let (a, b, h) = (size.x / 2., size.y / 2., size.z);
        self.block([(-a, -b, 0.), (a, -b, 0.), (a, b, 0.), (-a, b, 0.), (-a, -b, h), (a, -b, h), (a, b, h), (-a, b, h)].map(|p| pose.point(v3(p.0, p.1, p.2))), color);
    }

    /// Along the z axis of its pose.
    fn tube(&mut self, pose: &Pose, r: f64, h: f64, color: u32, cap: u32) {
        const N: usize = 20;
        let ring = |z: f64| -> Vec<V3> { (0..N).map(|i| { let (s, c) = (i as f64 / N as f64 * TAU).sin_cos(); pose.point(v3(r * c, r * s, z)) }).collect() };
        let (low, high) = (ring(0.), ring(h));
        let (m0, m1) = (pose.point(V3::default()), pose.point(v3(0., 0., h)));
        for i in 0..N {
            let j = (i + 1) % N;
            self.quad([low[i], low[j], high[j], high[i]], color, How::Solid);
            self.0.push(Triangle { at: [m1, high[i], high[j]], color: cap, how: How::Solid });
            self.0.push(Triangle { at: [m0, low[j], low[i]], color: cap, how: How::Solid });
        }
        self.shadow(&low.into_iter().chain(high).collect::<Vec<_>>());
    }

    /// The shadow of a body without hollows, on the floor.
    fn shadow(&mut self, points: &[V3]) {
        let mut p: Vec<(f64, f64)> = points.iter().map(|p| (p.x - SUN.x / SUN.z * p.z.max(0.), p.y - SUN.y / SUN.z * p.z.max(0.))).collect();
        p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let turn = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        let half = |points: &mut dyn Iterator<Item = (f64, f64)>| {
            let mut out: Vec<(f64, f64)> = Vec::new();
            for p in points {
                while out.len() > 1 && turn(out[out.len() - 2], out[out.len() - 1], p) <= 1e-12 {
                    out.pop();
                }
                out.push(p);
            }
            out.pop();
            out
        };
        let mut hull = half(&mut p.iter().copied());
        hull.extend(half(&mut p.iter().rev().copied()));
        for i in 2..hull.len() {
            self.0.push(Triangle { at: [hull[0], hull[i - 1], hull[i]].map(|p| v3(p.0, p.1, 6e-4)), color: 0, how: How::Shadow });
        }
    }

    fn bare(scene: &Scene, chosen: Option<u32>, paint: &Paint) -> Self {
        let mut m = Mesh::default();
        let room = Room::new(scene);
        let (w, d) = room.size;
        m.quad([v3(0., 0., 0.), v3(w, 0., 0.), v3(w, d, 0.), v3(0., d, 0.)], paint.floor, How::Bright);
        // A line every 10 cm, unless the room is large.
        let gap = if w.max(d) > 12. { 1. } else { 0.1 };
        for i in 1..(w / gap).ceil() as usize {
            m.flat((i as f64 * gap, 0.), (i as f64 * gap, d), 1e-3, 1e-4, paint.grid, How::Bright);
        }
        for i in 1..(d / gap).ceil() as usize {
            m.flat((0., i as f64 * gap), (w, i as f64 * gap), 1e-3, 1e-4, paint.grid, How::Bright);
        }
        for t in &room.tapes {
            let color = if chosen == Some(t.id) { paint.mark } else { grey(t.reflection) };
            for p in t.points.windows(2) {
                m.flat(p[0], p[1], t.half, 3e-4, color, How::Bright);
            }
            for p in &t.points {
                m.disc(v3(p.0, p.1, 0.), t.half, 3e-4, color);
            }
        }
        for s in &room.solids {
            let color = if s.id == 0 { paint.wall } else if chosen == Some(s.id) { paint.mark } else { mix(0x3b4a52, 0xd8cdb8, s.reflection as f32) };
            let pose = s.pose();
            match s.form {
                Form::Box(a, b, h) => m.cuboid(&pose, v3(2. * a, 2. * b, h), color),
                Form::Post(r, h) => m.tube(&pose, r, h, color, color),
                Form::Ramp(a, b, h) => m.block([(-a, -b, 0.), (a, -b, 0.), (a, b, 0.), (-a, b, 0.), (-a, -b, 1e-4), (a, -b, h), (a, b, h), (-a, b, 1e-4)].map(|p| pose.point(v3(p.0, p.1, p.2))), color),
            }
        }
        for t in &scene.things {
            if let Shape::Lamp { height, .. } = t.shape {
                let color = if chosen == Some(t.id) { paint.mark } else { 0xffe9a8 };
                let at = v3(t.at[0] * MM, t.at[1] * MM, height * MM);
                for (a, b) in [(v3(1., 0., 0.), v3(0., 1., 0.)), (v3(0., 1., 0.), V3::UP), (V3::UP, v3(1., 0., 0.))] {
                    let r = 0.02;
                    m.quad([at + a * r, at + b * r, at - a * r, at - b * r], color, How::Bright);
                }
            }
        }
        m
    }

    /// The room without the robot, as its camera sees it.
    pub fn room(scene: &Scene, paint: &Paint) -> Self {
        Self::bare(scene, None, paint)
    }

    /// Everything there is. `placed` has the robot where it is now, or it stands at its start.
    pub fn of(scene: &Scene, circuit: &Circuit, placed: Option<&Placed>, chosen: Option<Item>, trail: &[(f64, f64)], paint: &Paint) -> Self {
        let picked = chosen;
        let mut m = Self::bare(scene, match chosen { Some(Item::Thing(id) | Item::Point(id, _)) => Some(id), _ => None }, paint);
        for p in trail.windows(2) {
            m.flat(p[0], p[1], 1.5e-3, 5e-4, paint.beam, How::Bright);
        }
        if let Some(Item::Thing(id) | Item::Point(id, _)) = picked {
            // Handles at the points of a line.
            let points = super::edit::corners(scene, id);
            for (i, p) in points.iter().enumerate() {
                let color = if picked == Some(Item::Point(id, i)) { 0xffffff } else { paint.beam };
                m.disc(v3(p[0] * MM, p[1] * MM, 0.), 0.012, 7e-4, color);
            }
        }
        m.robot(scene, circuit, placed, picked, paint);
        m
    }

    /// The real robot beside the simulated one, in blue, with the way it came.
    pub fn twin(&mut self, scene: &Scene, circuit: &Circuit, placed: &Placed, trail: &[(f64, f64)], paint: &Paint) {
        const BLUE: u32 = 0x4aa8ff;
        for p in trail.windows(2) {
            self.flat(p[0], p[1], 1.5e-3, 6e-4, BLUE, How::Bright);
        }
        let from = self.0.len();
        self.robot(scene, circuit, Some(placed), None, paint);
        for t in &mut self.0[from..] {
            t.color = mix(t.color, BLUE, 0.6);
        }
    }

    /// Something that is being drawn, on the floor.
    pub fn mark(&mut self, points: &[(f64, f64)], half: f64) {
        for p in points.windows(2) {
            self.flat(p[0], p[1], half, 9e-4, DARK.beam, How::Bright);
        }
        points.iter().for_each(|p| self.disc(v3(p.0, p.1, 0.), half * 1.3, 9e-4, DARK.mark));
    }

    fn robot(&mut self, scene: &Scene, circuit: &Circuit, placed: Option<&Placed>, chosen: Option<Item>, paint: &Paint) {
        let r = &scene.robot;
        let robot = super::edit::robot(scene, placed);
        if chosen == Some(Item::Robot) {
            // A ring around it.
            let ring = |i: usize| { let (s, c) = (i as f64 / 48. * TAU).sin_cos(); let l = (r.body.length.max(r.body.width) * 0.75 + 20.) * MM; let m = robot.point(v3(r.body.ahead * MM, 0., 0.)); (m.x + l * c, m.y + l * s) };
            (0..48).for_each(|i| self.flat(ring(i), ring(i + 1), 2e-3, 6e-4, paint.mark, How::Bright));
        }
        let none = HashMap::new();
        let servos = placed.map_or(&none, |p| &p.servos);
        let on = |x: f64, y: f64, z: f64| robot.then(&Pose { at: v3(x * MM, y * MM, z * MM), turn: Quat::NONE });
        let b = &r.body;
        // A plate below and one on top, with the board on it.
        let plate = (b.height * 0.12).max(3.);
        for z in [b.clearance, b.clearance + b.height - plate] {
            if b.round {
                self.tube(&on(b.ahead, 0., z), b.length * MM / 2., plate * MM, paint.robot, paint.robot);
            } else {
                self.cuboid(&on(b.ahead, 0., z), v3(b.length, b.width, plate) * MM, paint.robot);
            }
        }
        self.cuboid(&on(b.ahead, 0., b.clearance + plate), v3(b.length * 0.7, b.width * 0.55, b.height - 2. * plate) * MM, 0x26302c);
        let top = b.clearance + b.height;
        self.cuboid(&on(b.ahead - b.length * 0.12, 0., top), v3(55., 28., 5.) * MM, 0x1c2622);
        self.cuboid(&on(b.ahead - b.length * 0.12 + 14., 0., top + 5.), v3(18., 16., 3.) * MM, 0xb8bec0);
        // An arrow shows where its front is.
        let tip = b.ahead + b.length / 2. - 6.;
        let arrow = [(tip, 0.), (tip - 16., 11.), (tip - 16., -11.)].map(|p| robot.point(v3(p.0, p.1, top + 0.6) * MM));
        self.0.push(Triangle { at: arrow, color: paint.mark, how: How::Bright });
        for (i, w) in r.wheels.iter().enumerate() {
            let angle = placed.and_then(|p| p.motion.shafts.get(i)).map_or(0., |s| s.angle * if w.reversed { -1. } else { 1. });
            let radius = w.diameter / 2.;
            // Its axis points left, and a wheel that rolls forward turns about it.
            let axle = Quat::about(v3(1., 0., 0.), -FRAC_PI_2);
            let turn = Quat::about(V3::UP, angle);
            let at = robot.then(&Pose { at: v3(w.at[0], w.at[1] - w.width / 2., radius) * MM, turn: axle.then(turn) });
            self.tube(&at, radius * MM, w.width * MM, if chosen == Some(Item::Wheel(w.part)) { paint.mark } else { 0x1a1d1c }, 0x3a403e);
            for k in 0..3 {
                let spoke = at.then(&Pose { at: V3::default(), turn: Quat::about(V3::UP, k as f64 * TAU / 6.) });
                for z in [-0.6, w.width + 0.6] {
                    let (l, h) = (radius * 0.8, radius * 0.09);
                    let p = [(-l, -h), (l, -h), (l, h), (-l, h)].map(|p| spoke.point(v3(p.0, p.1, z) * MM));
                    self.quad(p, paint.mark, How::Bright);
                }
            }
        }
        for mt in &r.mounts {
            let Some(kind) = circuit.part(mt.part).map(|p| p.kind) else { continue };
            let at = robot.then(&mount(scene, mt.part, servos));
            let part = |x: f64, y: f64, z: f64| at.then(&Pose { at: v3(x, y, z) * MM, turn: Quat::NONE });
            let tint = |color: u32| if chosen == Some(Item::Mount(mt.part)) { paint.mark } else { color };
            match kind {
                Kind::Servo => {
                    self.cuboid(&robot.then(&Pose { at: v3(mt.at[0], mt.at[1], mt.at[2]) * MM, turn: Quat::NONE }), v3(23., 12., 18.) * MM, tint(0x3b6fb5));
                    let turned = Quat::about(V3::UP, (mt.heading + servos.get(&mt.part).copied().unwrap_or(90.) - 90.).to_radians());
                    self.cuboid(&robot.then(&Pose { at: v3(mt.at[0], mt.at[1], mt.at[2] + 18.) * MM, turn: turned }), v3(22., 6., 3.) * MM, 0xe6e6e0);
                }
                Kind::Ultrasonic => {
                    self.cuboid(&part(-3., 0., -10.), v3(2., 45., 20.) * MM, tint(0x2867a8));
                    for y in [-13., 13.] {
                        let eye = at.then(&Pose { at: v3(-2., y, 0.) * MM, turn: Quat::about(v3(0., 1., 0.), FRAC_PI_2) });
                        self.tube(&eye, 8. * MM, 11. * MM, 0xc4c9ca, 0x4a4f50);
                    }
                }
                Kind::Camera => {
                    self.cuboid(&part(-5., 0., -9.), v3(3., 20., 18.) * MM, tint(0x1c1f22));
                    self.tube(&at.then(&Pose { at: v3(-4., 0., 0.) * MM, turn: Quat::about(v3(0., 1., 0.), FRAC_PI_2) }), 4. * MM, 5. * MM, 0x30353a, 0x6fb7e8);
                }
                Kind::LaserSensor => self.cuboid(&part(-1., 0., -6.), v3(2.5, 18., 12.) * MM, tint(0x6b3fa0)),
                Kind::LineSensor => self.cuboid(&part(0., 0., 0.), v3(12., 14., 6.) * MM, tint(0x2b56a0)),
                Kind::LineArray => self.cuboid(&part(0., 0., 0.), v3(12., 76., 6.) * MM, tint(0x2b56a0)),
                Kind::Button => self.cuboid(&part(-3., 0., -5.), v3(6., 26., 10.) * MM, tint(0xd0473c)),
                Kind::LightSensor => self.tube(&part(0., 0., 0.), 4. * MM, 4. * MM, tint(0xd98a3a), tint(0xd98a3a)),
                _ => self.cuboid(&part(0., 0., 0.), v3(16., 20., 3.) * MM, tint(0x2b56a0)),
            }
        }
        for ray in placed.iter().flat_map(|p| &p.rays) {
            let way = ray.to - ray.from;
            let side = way.cross(V3::UP).unit() * 1.5e-3;
            let how = How::Glass(if ray.hit { 0.25 } else { 0.7 });
            self.quad([ray.from - side, ray.to - side, ray.to + side, ray.from + side], paint.beam, how);
            let up = V3::UP * 1.5e-3;
            self.quad([ray.from - up, ray.to - up, ray.to + up, ray.from + up], paint.beam, how);
        }
    }

    /// A picture of this size as red, green, blue and opacity. Each dot is the mean of
    /// `fine` times `fine` smaller ones.
    pub fn picture(&self, camera: &Camera, paint: &Paint, size: (usize, usize), fine: usize) -> Vec<u8> {
        self.shot(camera.eye(), camera.axes(), Camera::SLOPE, camera, paint, size, fine)
    }

    /// From a camera at `eye` that looks along its x. `slope` is half the height at a distance of 1.
    pub fn seen_from(&self, eye: &Pose, slope: f64, paint: &Paint, size: (usize, usize)) -> Vec<u8> {
        let axis = |x: f64, y: f64, z: f64| eye.turn.turn(v3(x, y, z));
        let camera = Camera { target: eye.at, around: 0., above: 0., away: 1., flat: false };
        self.shot(eye.at, (axis(0., -1., 0.), axis(0., 0., 1.), axis(1., 0., 0.)), slope, &camera, paint, size, 1)
    }

    #[allow(clippy::too_many_arguments)]
    fn shot(&self, eye: V3, (right, up, into): (V3, V3, V3), slope: f64, camera: &Camera, paint: &Paint, size: (usize, usize), fine: usize) -> Vec<u8> {
        let fine = fine.clamp(1, 4);
        let (w, h) = (size.0.clamp(1, 4096) * fine, size.1.clamp(1, 4096) * fine);
        let mut color = vec![paint.sky; w * h];
        // Nearness, so that nothing is 0 and larger is closer.
        let mut near = vec![0f32; w * h];
        let mut shaded = vec![false; w * h];
        let k = h as f64 / 2. / slope;
        // What is seen through or lies on others comes after them.
        for round in [How::Solid, How::Shadow, How::Glass(0.)] {
            for t in &self.0 {
                let mine = match t.how { How::Solid | How::Bright => How::Solid, How::Shadow => How::Shadow, How::Glass(_) => How::Glass(0.) };
                if mine != round {
                    continue;
                }
                let v = t.at.map(|p| { let d = p - eye; v3(d.dot(right), d.dot(up), d.dot(into)) });
                let normal = (t.at[1] - t.at[0]).cross(t.at[2] - t.at[0]).unit();
                let tone = if t.how == How::Solid {
                    // Turned to whoever looks, so that the order of the corners does not matter.
                    let n = if normal.dot(if camera.flat { into } else { t.at[0] - eye }) > 0. { -normal } else { normal };
                    dim(t.color, (0.55 + 0.5 * n.dot(SUN).max(0.)) as f32)
                } else {
                    t.color
                };
                fill(v, camera, k, (w, h), |i, closer| {
                    match t.how {
                        // Of two at the same place, the later one is on top.
                        How::Solid | How::Bright => if closer >= near[i] {
                            (near[i], color[i]) = (closer, tone);
                        },
                        How::Shadow => if near[i] > 0. && closer >= near[i] * 0.9999 && !shaded[i] {
                            shaded[i] = true;
                            color[i] = dim(color[i], 0.72);
                        },
                        How::Glass(clear) => if closer >= near[i] {
                            color[i] = mix(tone, color[i], clear);
                        },
                    }
                });
            }
        }
        let mut out = Vec::with_capacity(w / fine * (h / fine) * 4);
        for y in 0..h / fine {
            for x in 0..w / fine {
                let mut sum = [0u32; 3];
                for i in 0..fine * fine {
                    let c = color[(y * fine + i / fine) * w + x * fine + i % fine];
                    (sum[0], sum[1], sum[2]) = (sum[0] + (c >> 16), sum[1] + (c >> 8 & 255), sum[2] + (c & 255));
                }
                let n = (fine * fine) as u32;
                out.extend([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
            }
        }
        out
    }
}

/// Goes over the dots of a triangle, given to the right, up and into the picture.
fn fill(v: [V3; 3], camera: &Camera, k: f64, (w, h): (usize, usize), mut dot: impl FnMut(usize, f32)) {
    const NEAR: f64 = 0.02;
    // Only what is in front of the camera: up to four corners.
    let mut poly: Vec<V3> = Vec::with_capacity(4);
    for i in 0..3 {
        let (a, b) = (v[i], v[(i + 1) % 3]);
        if a.z >= NEAR {
            poly.push(a);
        }
        if (a.z < NEAR) != (b.z < NEAR) {
            poly.push(a + (b - a) * ((NEAR - a.z) / (b.z - a.z)));
        }
    }
    let shown: Vec<(f64, f64, f64)> = poly.iter().map(|p| {
        let s = k / if camera.flat { camera.away } else { p.z };
        // Even over the picture: one over the distance, or without perspective the distance itself.
        (w as f64 / 2. + p.x * s, h as f64 / 2. - p.y * s, if camera.flat { 1. / (1. + p.z) } else { 1. / p.z })
    }).collect();
    for i in 2..shown.len() {
        let (a, b, c) = (shown[0], shown[i - 1], shown[i]);
        let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        if area.abs() < 1e-9 {
            continue;
        }
        let top = a.1.min(b.1).min(c.1).max(0.).floor() as usize;
        let bottom = (a.1.max(b.1).max(c.1).min(h as f64)).ceil().max(0.) as usize;
        for y in top..bottom.min(h) {
            let py = y as f64 + 0.5;
            let (mut l, mut r) = (f64::MAX, f64::MIN);
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if (p.1 <= py) != (q.1 <= py) {
                    let x = p.0 + (py - p.1) / (q.1 - p.1) * (q.0 - p.0);
                    (l, r) = (l.min(x), r.max(x));
                }
            }
            if l >= r {
                continue;
            }
            let from = (l - 0.5).ceil().clamp(0., w as f64) as usize;
            let to = (r - 0.5).ceil().clamp(0., w as f64) as usize;
            // How the nearness changes from dot to dot.
            let dx = ((b.2 - a.2) * (c.1 - a.1) - (c.2 - a.2) * (b.1 - a.1)) / area;
            let dy = ((c.2 - a.2) * (b.0 - a.0) - (b.2 - a.2) * (c.0 - a.0)) / area;
            let start = a.2 + (py - a.1) * dy - (a.0 - 0.5) * dx;
            for x in from..to {
                dot(y * w + x, (start + x as f64 * dx) as f32);
            }
        }
    }
}

fn mix(a: u32, b: u32, k: f32) -> u32 {
    let c = |s: u32| ((a >> s & 255) as f32 * (1. - k) + (b >> s & 255) as f32 * k) as u32;
    c(16) << 16 | c(8) << 8 | c(0)
}
fn dim(a: u32, k: f32) -> u32 {
    let c = |s: u32| ((a >> s & 255) as f32 * k).min(255.) as u32;
    c(16) << 16 | c(8) << 8 | c(0)
}
fn grey(reflection: f64) -> u32 {
    let g = (reflection.sqrt() * 235.) as u32 + 10;
    g << 16 | g << 8 | g
}
