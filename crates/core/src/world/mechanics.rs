//! What moves the robot. The circuit gives the torque of each motor, and this gives back how
//! fast its shaft turns and where the bodies are. Nothing else in Solder knows how that is
//! worked out, so rustscape's mechanisms can take over behind [`Mechanics`].

use super::math::{Pose, Quat, V3, v3};
use super::scene::Scene;
use super::shapes::{Form, Room, STEP, Solid};

pub const GRAVITY: f64 = 9.80665;

/// What a motor does to its shaft: one port of the mechanism, named by the part in the circuit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drive {
    /// Newton metres in the rotor, averaged over the step, before any friction. The inertia
    /// and the friction of the rotor and its gears are up to the mechanics.
    Torque(f64),
    /// Radians a second, for motors that hold their speed whatever the load.
    Speed(f64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shaft {
    pub part: u32,
    /// Radians a second, and radians through all turns.
    pub speed: f64,
    pub angle: f64,
}

/// The robot at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// The point that its parts count from, on the ground.
    pub robot: Pose,
    /// In the robot's own axes: metres a second, and radians a second to the left.
    pub speed: (f64, f64),
    pub spin: f64,
    /// The wheels, in the order of the scene.
    pub shafts: Vec<Shaft>,
    /// It touches something with its body.
    pub touches: bool,
    /// Wheels that spin or slide.
    pub slips: Vec<bool>,
}

/// Moves a robot through a scene.
pub trait Mechanics: Send {
    /// Takes edits while running. The robot stays where it is, unless its start has moved.
    fn set_scene(&mut self, scene: &Scene);
    /// Puts the robot somewhere, at rest.
    fn put(&mut self, x: f64, y: f64, heading: f64);
    /// Advances by `dt` seconds with the motors as given, by part. A wheel without one rolls freely.
    fn step(&mut self, drives: &[(u32, Drive)], dt: f64) -> Motion;
    fn motion(&self) -> Motion;
}

/// The inertia of a small gear motor with its wheel, in kg m², and its dry friction in N m,
/// both at the shaft of the wheel. The same motor as in the circuit.
const ROTOR: f64 = 1.86e-3;
const DRAG: f64 = 0.0195;
/// The part of a wheel's load that rolling costs.
const ROLLING: f64 = 0.015;
/// Tyres and the ground move against each other a little even where they grip, in m/s.
const CREEP: f64 = 0.004;
const TICK: f64 = 5e-4;

#[derive(Clone, Copy, Debug)]
struct Tyre {
    part: u32,
    at: (f64, f64),
    radius: f64,
    sign: f64,
    speed: f64,
    angle: f64,
    slips: bool,
}

/// Solder's own model: one stiff body that stays on its wheels, with tyres that grip up to a
/// limit. It drives, turns, slides, climbs ramps and runs into things. It does not tip over,
/// and nothing in the room moves but the robot.
pub struct Rover {
    room: Room,
    start: (f64, f64, f64),
    mass: f64,
    inertia: f64,
    grip: f64,
    /// Half its length and width, how far ahead its middle is, and its underside.
    body: (f64, f64, f64, f64),
    round: bool,
    tyres: Vec<Tyre>,
    at: (f64, f64),
    heading: f64,
    /// In the axes of the room.
    speed: (f64, f64),
    spin: f64,
    height: f64,
    pitch: f64,
    roll: f64,
    touches: bool,
}

impl Rover {
    pub fn new(scene: &Scene) -> Self {
        let mut r = Rover {
            room: Room::default(), start: (f64::NAN, 0., 0.), mass: 1., inertia: 1., grip: 1., body: (0.1, 0.1, 0., 0.), round: false,
            tyres: Vec::new(), at: (0., 0.), heading: 0., speed: (0., 0.), spin: 0., height: 0., pitch: 0., roll: 0., touches: false,
        };
        r.set_scene(scene);
        r
    }

    fn turned(&self, x: f64, y: f64) -> (f64, f64) {
        let (s, c) = self.heading.sin_cos();
        (x * c - y * s, x * s + y * c)
    }

    /// How fast a point of the robot moves, given from its point in the axes of the room.
    fn moves(&self, arm: (f64, f64)) -> (f64, f64) {
        (self.speed.0 - self.spin * arm.1, self.speed.1 + self.spin * arm.0)
    }

    fn middle(&self) -> (f64, f64) {
        self.turned(self.body.2, 0.)
    }

    /// Pushes at a point, for as long as the impulse says.
    fn push(&mut self, arm: (f64, f64), by: (f64, f64)) {
        let m = self.middle();
        // Speed is kept for the robot's point, but the mass is around the middle.
        let lever = (arm.0 - m.0, arm.1 - m.1);
        let spin = (lever.0 * by.1 - lever.1 * by.0) / self.inertia;
        self.speed.0 += by.0 / self.mass + spin * m.1;
        self.speed.1 += by.1 / self.mass - spin * m.0;
        self.spin += spin;
    }

    /// How much speed along a direction a push of one newton second gives a point.
    fn ease(&self, arm: (f64, f64), way: (f64, f64)) -> f64 {
        let m = self.middle();
        let lever = (arm.0 - m.0) * way.1 - (arm.1 - m.1) * way.0;
        1. / self.mass + lever * lever / self.inertia
    }

    fn roll_on(&mut self, drives: &[(u32, Drive)], dt: f64) {
        // Along a slope, the weight pulls.
        let (sp, sr) = (self.pitch.sin(), self.roll.sin());
        let pull = self.turned(-sp * GRAVITY * dt, -sr * GRAVITY * dt);
        self.speed.0 += pull.0;
        self.speed.1 += pull.1;
        // A caster or a second pair carries its share. The load is spread evenly.
        let load = self.mass * GRAVITY * self.pitch.cos() * self.roll.cos() / self.tyres.len().max(2) as f64;
        let (ahead, left) = (self.turned(1., 0.), self.turned(0., 1.));
        // All wheels push at once, so that none is ahead of the others.
        let mut pushes = Vec::with_capacity(self.tyres.len());
        for i in 0..self.tyres.len() {
            let mut t = self.tyres[i];
            let drive = drives.iter().find(|d| d.0 == t.part).map(|d| d.1);
            let given = matches!(drive, Some(Drive::Speed(_)));
            let free = 1. / ROTOR;
            match drive {
                Some(Drive::Speed(w)) => t.speed = w * t.sign,
                Some(Drive::Torque(n)) => t.speed += n * t.sign * dt * free,
                None => {}
            }
            if !given {
                // Dry friction slows down, but never turns anything round.
                let drag = (DRAG + ROLLING * load * t.radius) * dt * free;
                t.speed -= t.speed.clamp(-drag, drag);
            }
            let arm = self.turned(t.at.0, t.at.1);
            let v = self.moves(arm);
            let along = t.speed * t.radius - (v.0 * ahead.0 + v.1 * ahead.1);
            let aside = -(v.0 * left.0 + v.1 * left.1);
            let slip = along.hypot(aside);
            let most = self.grip * load * dt;
            // The push that would end the slip at once, for this wheel alone. All wheels are
            // tied to one body, so each does its part.
            let n = self.tyres.len() as f64;
            let turn = if given { 0. } else { t.radius * t.radius * free };
            let stop = |gap: f64, ease: f64| gap / (ease * n.max(1.));
            let want = (stop(along, self.ease(arm, ahead) + turn), stop(aside, self.ease(arm, left)));
            let limit = most * (slip / CREEP).min(1.);
            let size = want.0.hypot(want.1);
            let k = if size > limit { limit / size } else { 1. };
            let by = (want.0 * k, want.1 * k);
            pushes.push((arm, (ahead.0 * by.0 + left.0 * by.1, ahead.1 * by.0 + left.1 * by.1)));
            if !given {
                t.speed -= by.0 * t.radius * free;
            }
            t.slips = slip > CREEP * 5.;
            t.angle += t.speed * dt;
            self.tyres[i] = t;
        }
        pushes.into_iter().for_each(|(arm, by)| self.push(arm, by));
        if self.tyres.is_empty() {
            // Its body lies on the floor.
            let v = self.speed.0.hypot(self.speed.1);
            let k = 1. - (self.grip * GRAVITY * dt / v.max(1e-9)).min(1.);
            self.speed = (self.speed.0 * k, self.speed.1 * k);
            self.spin *= k;
        }
    }

    /// The robot's outline as a solid.
    fn hull(&self) -> Solid {
        let (a, b, ..) = self.body;
        let m = self.middle();
        let form = if self.round { Form::Post(a, 1.) } else { Form::Box(a, b, 1.) };
        Solid { id: 0, form, at: (self.at.0 + m.0, self.at.1 + m.1), turn: self.heading, reflection: 0. }
    }

    /// Points where the body or a wheel is inside something: where, how deep, and the way out.
    fn contacts(&self) -> Vec<((f64, f64), f64, (f64, f64))> {
        let hull = self.hull();
        // Of the body above a point, as it leans.
        let bottom = |x: f64, y: f64| {
            let (x, y) = (x - self.at.0, y - self.at.1);
            let (s, c) = self.heading.sin_cos();
            self.height + self.body.3 + self.pitch.sin() * (x * c + y * s) + self.roll.sin() * (y * c - x * s)
        };
        let mut out = Vec::new();
        for s in &self.room.solids {
            let reach = |f: &Form| match f { Form::Box(a, b, _) | Form::Ramp(a, b, _) => a.hypot(*b), Form::Post(r, _) => *r };
            if (s.at.0 - hull.at.0).hypot(s.at.1 - hull.at.1) > reach(&s.form) + reach(&hull.form) {
                continue;
            }
            // What the body can drive over does not stop it.
            let blocks = |x: f64, y: f64| s.top(x, y).is_some_and(|t| t > bottom(x, y));
            if let Form::Post(r, _) = hull.form {
                let nearest = match s.form {
                    Form::Post(o, _) => {
                        let (dx, dy) = (hull.at.0 - s.at.0, hull.at.1 - s.at.1);
                        let l = dx.hypot(dy).max(1e-9);
                        (s.at.0 + dx / l * o, s.at.1 + dy / l * o)
                    }
                    Form::Box(a, b, _) | Form::Ramp(a, b, _) => {
                        let (u, v) = s.inward(hull.at.0, hull.at.1);
                        let (x, y) = s.outward(u.clamp(-a, a), v.clamp(-b, b));
                        (s.at.0 + x, s.at.1 + y)
                    }
                };
                let (dx, dy) = (hull.at.0 - nearest.0, hull.at.1 - nearest.1);
                let l = dx.hypot(dy);
                let inside = nearest.0 - (nearest.0 - s.at.0) * 1e-6;
                if l < r && l > 1e-9 && blocks(inside, nearest.1 - (nearest.1 - s.at.1) * 1e-6) {
                    out.push((nearest, r - l, (dx / l, dy / l)));
                }
                continue;
            }
            for (x, y) in hull.corners() {
                if let Some((deep, way)) = s.depth(x, y).filter(|_| blocks(x, y)) {
                    out.push(((x, y), deep, way));
                }
            }
            for (x, y) in s.corners() {
                if let Some((deep, way)) = hull.depth(x, y).filter(|_| blocks(x - (x - s.at.0) * 1e-6, y - (y - s.at.1) * 1e-6)) {
                    out.push(((x, y), deep, (-way.0, -way.1)));
                }
            }
            if let Form::Post(r, h) = s.form
                && h > bottom(s.at.0, s.at.1)
            {
                let (a, b, ..) = self.body;
                let (u, v) = hull.inward(s.at.0, s.at.1);
                let (cu, cv) = (u.clamp(-a, a), v.clamp(-b, b));
                let l = (u - cu).hypot(v - cv);
                let (x, y) = hull.outward(cu, cv);
                let at = (hull.at.0 + x, hull.at.1 + y);
                if l < r && l > 1e-9 {
                    let way = hull.outward((cu - u) / l, (cv - v) / l);
                    out.push((at, r - l, way));
                } else if l <= 1e-9 && let Some((deep, way)) = hull.depth(s.at.0, s.at.1) {
                    out.push((at, deep + r, (-way.0, -way.1)));
                }
            }
        }
        // A step that is too high for a wheel, under a body that would pass.
        for t in &self.tyres {
            let arm = self.turned(t.at.0, t.at.1);
            let (x, y) = (self.at.0 + arm.0, self.at.1 + arm.1);
            let under = self.height + self.pitch.sin() * t.at.0 + self.roll.sin() * t.at.1;
            for s in &self.room.solids {
                if s.top(x, y).is_some_and(|h| h > under + STEP && h <= (self.height + self.body.3).max(under + STEP)) && let Some((deep, way)) = s.depth(x, y) {
                    out.push(((x, y), deep, way));
                }
            }
        }
        out
    }

    fn collide(&mut self) {
        let found = self.contacts();
        self.touches = !found.is_empty();
        for _ in 0..4 {
            for (at, _, way) in &found {
                let arm = (at.0 - self.at.0, at.1 - self.at.1);
                let v = self.moves(arm);
                let into = v.0 * way.0 + v.1 * way.1;
                if into >= 0. {
                    continue;
                }
                let push = -into / self.ease(arm, *way);
                self.push(arm, (way.0 * push, way.1 * push));
                // Its side rubs along the wall.
                let side = (-way.1, way.0);
                let v = self.moves(arm);
                let along = v.0 * side.0 + v.1 * side.1;
                let rub = (along / self.ease(arm, side)).clamp(-0.25 * push, 0.25 * push);
                self.push(arm, (-side.0 * rub, -side.1 * rub));
            }
        }
        if let Some((_, deep, way)) = found.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
            // Out of it again, but not in one jump.
            let by = ((deep - 2e-4) * 0.2).max(0.);
            self.at.0 += way.0 * by;
            self.at.1 += way.1 * by;
        }
    }

    /// Lays the robot on the ground below its wheels and its other end.
    fn settle(&mut self) {
        let mut feet: Vec<(f64, f64)> = self.tyres.iter().map(|t| t.at).collect();
        let (a, _, ahead, ..) = self.body;
        let mean = feet.iter().map(|f| f.0).sum::<f64>() / feet.len().max(1) as f64;
        if feet.iter().all(|f| (f.0 - mean).abs() < 0.01) {
            // A caster at the end that is further away from the axle.
            feet.push((if ahead >= mean { ahead + a * 0.8 } else { ahead - a * 0.8 }, 0.));
        }
        if feet.len() < 3 {
            feet.extend([(ahead - a * 0.8, self.body.1), (ahead - a * 0.8, -self.body.1)]);
        }
        let heights: Vec<f64> = feet.iter().map(|f| {
            let (x, y) = self.turned(f.0, f.1);
            let now = self.height + self.pitch.sin() * f.0 + self.roll.sin() * f.1;
            self.room.ground(self.at.0 + x, self.at.1 + y, now)
        }).collect();
        // The plane that fits them best: height, and slopes along x and y.
        let n = feet.len() as f64;
        let mean = |f: &dyn Fn(usize) -> f64| (0..feet.len()).map(f).sum::<f64>() / n;
        let (mx, my, mz) = (mean(&|i| feet[i].0), mean(&|i| feet[i].1), mean(&|i| heights[i]));
        let (mut xx, mut xy, mut yy, mut xz, mut yz) = (1e-9, 0., 1e-9, 0., 0.);
        for (f, h) in feet.iter().zip(&heights) {
            let (x, y, z) = (f.0 - mx, f.1 - my, h - mz);
            (xx, xy, yy, xz, yz) = (xx + x * x, xy + x * y, yy + y * y, xz + x * z, yz + y * z);
        }
        let d = xx * yy - xy * xy;
        let (sx, sy) = if d.abs() < 1e-12 { (0., 0.) } else { ((xz * yy - yz * xy) / d, (yz * xx - xz * xy) / d) };
        (self.pitch, self.roll) = (sx.atan().clamp(-0.8, 0.8), sy.atan().clamp(-0.8, 0.8));
        self.height = mz - sx * mx - sy * my;
    }
}

impl Mechanics for Rover {
    fn set_scene(&mut self, scene: &Scene) {
        const MM: f64 = 1e-3;
        let (r, b) = (&scene.robot, &scene.robot.body);
        self.room = Room::new(scene);
        self.mass = (r.mass * MM).max(0.001);
        let (l, w) = ((b.length * MM).abs().max(0.01), (b.width * MM).abs().max(0.01));
        // Of a solid block. Nobody knows better where the weight is.
        self.inertia = self.mass * if b.round { l * l / 8. } else { (l * l + w * w) / 12. };
        self.grip = r.grip.clamp(0., 3.);
        self.body = (l / 2., w / 2., b.ahead * MM, (b.clearance * MM).max(0.));
        self.round = b.round;
        let old = std::mem::take(&mut self.tyres);
        self.tyres = r.wheels.iter().map(|w| {
            let was = old.iter().find(|t| t.part == w.part);
            Tyre {
                part: w.part, at: (w.at[0] * MM, w.at[1] * MM), radius: (w.diameter * MM / 2.).abs().max(0.002), sign: if w.reversed { -1. } else { 1. },
                speed: was.map_or(0., |t| t.speed), angle: was.map_or(0., |t| t.angle), slips: false,
            }
        }).collect();
        let start = (r.at[0] * MM, r.at[1] * MM, r.heading.to_radians());
        if start != self.start {
            self.start = start;
            self.put(start.0, start.1, start.2);
        }
    }

    fn put(&mut self, x: f64, y: f64, heading: f64) {
        (self.at, self.heading, self.speed, self.spin) = ((x, y), heading, (0., 0.), 0.);
        (self.height, self.pitch, self.roll) = (0., 0., 0.);
        self.tyres.iter_mut().for_each(|t| t.speed = 0.);
        self.settle();
    }

    fn step(&mut self, drives: &[(u32, Drive)], dt: f64) -> Motion {
        let steps = (dt / TICK).ceil().clamp(1., 1000.) as usize;
        let h = dt / steps as f64;
        for _ in 0..steps {
            self.roll_on(drives, h);
            self.collide();
            // The point is not the middle of the mass, so it swings around that.
            let m = self.middle();
            self.speed.0 += self.spin * self.spin * m.0 * h;
            self.speed.1 += self.spin * self.spin * m.1 * h;
            self.at.0 += self.speed.0 * h;
            self.at.1 += self.speed.1 * h;
            self.heading += self.spin * h;
        }
        self.settle();
        self.motion()
    }

    fn motion(&self) -> Motion {
        let (s, c) = self.heading.sin_cos();
        Motion {
            robot: Pose { at: v3(self.at.0, self.at.1, self.height), turn: Quat::facing(self.heading, self.pitch, self.roll) },
            speed: (self.speed.0 * c + self.speed.1 * s, self.speed.1 * c - self.speed.0 * s),
            spin: self.spin,
            shafts: self.tyres.iter().map(|t| Shaft { part: t.part, speed: t.speed * t.sign, angle: t.angle * t.sign }).collect(),
            touches: self.touches,
            slips: self.tyres.iter().map(|t| t.slips).collect(),
        }
    }
}

/// Pitch, roll and heading in radians, as `Quat::facing` takes them.
pub fn tilt(turn: Quat) -> (f64, f64, f64) {
    let (ahead, left) = (turn.turn(v3(1., 0., 0.)), turn.turn(v3(0., 1., 0.)));
    let up = turn.turn(V3::UP);
    (ahead.z.clamp(-1., 1.).asin(), left.z.atan2(up.z), ahead.y.atan2(ahead.x))
}
