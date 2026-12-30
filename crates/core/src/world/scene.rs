//! The file `world.json`, in millimetres and degrees.

use crate::circuit::{Circuit, Extra, Kind};
use crate::disk;
use crate::project::Template;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    /// The version of the format.
    pub solder_world: u32,
    pub floor: Floor,
    #[serde(default)]
    pub things: Vec<Thing>,
    pub robot: Robot,
    /// Fields of a newer version, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
}

/// A rectangle from (0, 0) to its size, with a wall around it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Floor {
    pub width: f64,
    pub depth: f64,
    /// Height of the wall around it. 0 for none.
    #[serde(default = "wall")]
    pub wall: f64,
    /// How much light it reflects, in percent.
    #[serde(default = "light")]
    pub reflection: f64,
    #[serde(flatten)]
    pub extra: Extra,
}

fn wall() -> f64 {
    100.
}
fn light() -> f64 {
    85.
}
fn dark() -> f64 {
    5.
}
fn line() -> f64 {
    19.
}
fn grip() -> f64 {
    0.8
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thing {
    pub id: u32,
    #[serde(flatten)]
    pub shape: Shape,
    /// Its middle on the floor.
    #[serde(default)]
    pub at: [f64; 2],
    /// Degrees to the left.
    #[serde(default)]
    pub turn: f64,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Shape {
    /// A wall or a box. `length` goes along its x.
    Box { length: f64, width: f64, height: f64, #[serde(default = "light")] reflection: f64 },
    Post { diameter: f64, height: f64, #[serde(default = "light")] reflection: f64 },
    /// Tape on the floor through these points, which count from the middle.
    Line { points: Vec<[f64; 2]>, #[serde(default = "line")] width: f64, #[serde(default)] closed: bool, #[serde(default = "dark")] reflection: f64 },
    /// Goes up along its x, from the floor to its height.
    Ramp { length: f64, width: f64, height: f64, #[serde(default = "light")] reflection: f64 },
    /// Shines down from its height, as bright as this many percent right below it.
    Lamp { height: f64, light: f64 },
}

impl Shape {
    pub const NEW: [(&'static str, fn() -> Shape); 6] = [
        ("Wall", || Shape::Box { length: 400., width: 20., height: 100., reflection: 85. }),
        ("Box", || Shape::Box { length: 120., width: 120., height: 100., reflection: 60. }),
        ("Post", || Shape::Post { diameter: 80., height: 150., reflection: 85. }),
        ("Line", || Shape::Line { points: vec![[-200., 0.], [200., 0.]], width: 19., closed: false, reflection: 5. }),
        ("Ramp", || Shape::Ramp { length: 400., width: 300., height: 50., reflection: 85. }),
        ("Lamp", || Shape::Lamp { height: 400., light: 100. }),
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Shape::Box { width, length, .. } if width.min(*length) <= 40. => "Wall",
            Shape::Box { .. } => "Box",
            Shape::Post { .. } => "Post",
            Shape::Line { .. } => "Line",
            Shape::Ramp { .. } => "Ramp",
            Shape::Lamp { .. } => "Lamp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Robot {
    /// Where it starts: the point halfway between its wheels, or wherever its parts count from.
    pub at: [f64; 2],
    /// Degrees to the left of the x axis.
    #[serde(default)]
    pub heading: f64,
    pub body: Body,
    /// In grams, with everything on it.
    pub mass: f64,
    /// How well its tyres grip. Rubber on a smooth floor has about 0.8.
    #[serde(default = "grip")]
    pub grip: f64,
    #[serde(default)]
    pub wheels: Vec<Wheel>,
    #[serde(default)]
    pub mounts: Vec<Mount>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Body {
    pub length: f64,
    pub width: f64,
    pub height: f64,
    /// Between the floor and its underside.
    pub clearance: f64,
    /// How far its middle is ahead of the point that the parts count from.
    #[serde(default)]
    pub ahead: f64,
    /// A disc with `length` as its diameter instead of a box.
    #[serde(default)]
    pub round: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A wheel on the shaft of a motor in the circuit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wheel {
    /// The motor's number in circuit.json.
    pub part: u32,
    /// Ahead of and left of the robot's point.
    pub at: [f64; 2],
    pub diameter: f64,
    #[serde(default = "tyre")]
    pub width: f64,
    /// Drives backwards when the motor turns forwards. Swapped wires do the same.
    #[serde(default)]
    pub reversed: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

fn level(v: &f64) -> bool {
    *v == 0.
}

fn tyre() -> f64 {
    26.
}

/// Where a sensor sits on the robot, and where it looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mount {
    /// The sensor's number in circuit.json.
    pub part: u32,
    /// Ahead of, left of and above the robot's point on the floor. On a servo it counts from
    /// the servo's shaft.
    pub at: [f64; 3],
    /// Degrees to the left of straight ahead.
    #[serde(default)]
    pub heading: f64,
    /// Degrees down from level.
    #[serde(default, skip_serializing_if = "level")]
    pub tilt: f64,
    /// The servo it turns with. At 90 degrees it looks along `heading`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<u32>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Motors that can drive a wheel.
pub fn drives(kind: Kind) -> bool {
    matches!(kind, Kind::DcMotor | Kind::EncoderMotor | Kind::Stepper | Kind::GearedStepper | Kind::Brushless) || matches!(kind, Kind::Own(own) if own.is_motor())
}

/// Parts that notice something of the surroundings, or carry one that does.
pub fn senses(kind: Kind) -> bool {
    matches!(kind, Kind::Ultrasonic | Kind::LaserSensor | Kind::LineSensor | Kind::LineArray | Kind::MotionSensor | Kind::LightSensor | Kind::Button | Kind::Servo | Kind::Camera) || matches!(kind, Kind::Own(own) if !own.feels().is_empty())
}

/// A short name for a part on the robot.
pub fn short(kind: Kind) -> &'static str {
    match kind {
        Kind::Ultrasonic => "Distance",
        Kind::LaserSensor => "Laser",
        Kind::LineSensor => "Line",
        Kind::LineArray => "Lines",
        Kind::MotionSensor => "Motion",
        Kind::LightSensor => "Light",
        Kind::Camera => "Camera",
        Kind::Button => "Bumper",
        k => k.spec().name,
    }
}

impl Scene {
    pub const FILE: &'static str = "world.json";
    pub const VERSION: u32 = 1;

    /// An empty floor, and a robot with the motors and sensors of a circuit in usual places.
    pub fn of(circuit: &Circuit) -> Self {
        let mut s = Scene {
            solder_world: Self::VERSION,
            floor: Floor { width: 2000., depth: 1500., wall: wall(), reflection: light(), extra: Extra::new() },
            things: Vec::new(),
            robot: Robot {
                at: [500., 750.],
                heading: 0.,
                body: Body { length: 180., width: 120., height: 50., clearance: 15., ahead: 45., round: false, extra: Extra::new() },
                mass: 600.,
                grip: grip(),
                wheels: Vec::new(),
                mounts: Vec::new(),
                extra: Extra::new(),
            },
            extra: Extra::new(),
        };
        s.adopt(circuit);
        s
    }

    /// The world that a template comes with.
    pub fn starter(template: Template, circuit: &Circuit) -> Option<Self> {
        if !matches!(template, Template::LineFollower | Template::CameraRobot) {
            return None;
        }
        let mut s = Self::of(circuit);
        s.add_track();
        s.furnish();
        s.robot.at = [1000., 240.];
        Some(s)
    }

    pub fn has_line(&self) -> bool {
        self.things.iter().any(|t| matches!(t.shape, Shape::Line { .. }))
    }

    /// A line around the floor for robots that follow one, in the middle of a floor of 2 by 1.5 m.
    pub fn add_track(&mut self) -> u32 {
        // A bean: round, with one bend the other way.
        let track = (0..60).map(|i| {
            let a = i as f64 * std::f64::consts::TAU / 60.;
            [(680. * a.cos()).round(), (400. * a.sin() + 110. * (2. * a).cos()).round()]
        }).collect();
        self.add(Shape::Line { points: track, width: line(), closed: true, reflection: dark() }, [1000., 750.], 0.)
    }

    /// A few things to drive around, clear of that line.
    pub fn furnish(&mut self) {
        self.add(Shape::Box { length: 160., width: 120., height: 100., reflection: 60. }, [1000., 700.], 20.);
        self.add(Shape::Post { diameter: 80., height: 150., reflection: 85. }, [180., 1330.], 0.);
        self.add(Shape::Post { diameter: 80., height: 150., reflection: 85. }, [1820., 1330.], 0.);
    }

    /// Gives motors and sensors that have no place yet one that is usual for them.
    /// Returns whether there were any.
    pub fn adopt(&mut self, circuit: &Circuit) -> bool {
        let before = (self.robot.wheels.len(), self.robot.mounts.len());
        let r = &mut self.robot;
        // The ones on the robot already, so that a taken place is not given twice.
        for p in circuit.parts.iter().filter(|p| drives(p.kind)) {
            if r.wheels.iter().any(|w| w.part == p.id) {
                continue;
            }
            let n = r.wheels.len();
            let left = n % 2 == 0;
            let side = r.body.width / 2. + tyre() / 2. + 2.;
            // The second pair in front, and further ones between.
            let along = [0., r.body.ahead * 2., r.body.ahead][n / 2 % 3];
            r.wheels.push(Wheel { part: p.id, at: [along, if left { side } else { -side }], diameter: 65., width: tyre(), reversed: false, extra: Extra::new() });
        }
        let front = r.body.ahead + r.body.length / 2.;
        let servo = circuit.parts.iter().find(|p| p.kind == Kind::Servo).map(|p| p.id);
        let mut turned = r.mounts.iter().any(|m| m.on.is_some());
        for p in circuit.parts.iter().filter(|p| senses(p.kind)) {
            if r.mounts.iter().any(|m| m.part == p.id) {
                continue;
            }
            let same = circuit.parts.iter().filter(|o| o.kind == p.kind && r.mounts.iter().any(|m| m.part == o.id)).count();
            // Side by side: middle, left, right, further left, ...
            let aside = (same as f64 / 2.).ceil() * if same % 2 == 1 { 1. } else { -1. };
            let top = r.body.clearance + r.body.height;
            let (at, heading, on) = match p.kind {
                Kind::Servo => ([front - 15., aside * 40., top], 0., None),
                Kind::Ultrasonic | Kind::LaserSensor => match servo {
                    // The first one turns with the servo.
                    Some(s) if !turned => {
                        turned = true;
                        ([15., 0., 20.], 0., Some(s))
                    }
                    _ => ([front, aside * 40., top - 20.], aside * 45., None),
                },
                Kind::LineSensor | Kind::LineArray => ([front + 5., aside * 20., 4.], 0., None),
                Kind::Button => ([front, aside * 40., r.body.clearance + 15.], 0., None),
                Kind::Camera => ([front, aside * 30., top + 12.], 0., None),
                Kind::LightSensor => ([front - 10., aside * 40., top], 0., None),
                // One ray, which must not go over a low wall.
                Kind::Own(_) => ([front, aside * 40., r.body.clearance + 20.], aside * 45., None),
                _ => ([r.body.ahead, 0., top], 0., None),
            };
            let tilt = if p.kind == Kind::Camera { 45. } else { 0. };
            r.mounts.push(Mount { part: p.id, at, heading, tilt, on, extra: Extra::new() });
        }
        before != (r.wheels.len(), r.mounts.len())
    }

    /// The servos on the robot, which a sensor can sit on.
    pub fn servos(&self, circuit: &Circuit) -> Vec<u32> {
        self.robot.mounts.iter().map(|m| m.part).filter(|p| circuit.part(*p).is_some_and(|p| p.kind == Kind::Servo)).collect()
    }

    /// Puts a sensor on a servo, or back on the body where it is now.
    pub fn seat(&mut self, part: u32, on: Option<u32>) {
        let now = super::place::mount(self, part, &Default::default());
        let Some(m) = self.robot.mounts.iter_mut().find(|m| m.part == part && m.on != on && Some(part) != on) else { return };
        (m.at, m.heading) = match on {
            Some(_) => ([15., 0., 20.], 0.),
            None => {
                let tidy = |v: f64| (v * 100.).round() / 100.;
                ([now.at.x, now.at.y, now.at.z].map(|v| tidy(v * 1000.)), tidy(super::mechanics::tilt(now.turn).2.to_degrees()))
            }
        };
        m.on = on;
    }

    /// Takes off what is no longer in the circuit. Returns whether there was anything.
    pub fn drop_missing(&mut self, circuit: &Circuit) -> bool {
        let before = (self.robot.wheels.len(), self.robot.mounts.len());
        let is = |id: u32, ok: fn(Kind) -> bool| circuit.part(id).is_some_and(|p| ok(p.kind));
        self.robot.wheels.retain(|w| is(w.part, drives));
        self.robot.mounts.retain(|m| is(m.part, senses));
        for m in &mut self.robot.mounts {
            m.on = m.on.filter(|s| circuit.part(*s).is_some_and(|p| p.kind == Kind::Servo));
        }
        before != (self.robot.wheels.len(), self.robot.mounts.len())
    }

    pub fn thing(&self, id: u32) -> Option<&Thing> {
        self.things.iter().find(|t| t.id == id)
    }
    pub fn thing_mut(&mut self, id: u32) -> Option<&mut Thing> {
        self.things.iter_mut().find(|t| t.id == id)
    }
    pub fn add(&mut self, shape: Shape, at: [f64; 2], turn: f64) -> u32 {
        let id = self.things.iter().map(|t| t.id).max().map_or(1, |n| n.saturating_add(1));
        self.things.push(Thing { id, shape, at, turn, extra: Extra::new() });
        id
    }

    pub fn from_text(text: &str) -> Result<Self, String> {
        let mut s: Scene = serde_json::from_str(text).map_err(|e| format!("world.json is not right: {e}"))?;
        for t in &mut s.things {
            // The fields of a shape lie beside the others, so both have taken them.
            if let Ok(serde_json::Value::Object(own)) = serde_json::to_value(&t.shape) {
                t.extra.retain(|k, _| !own.contains_key(k));
            }
        }
        if s.solder_world > Self::VERSION {
            return Err("This world.json was made by a newer version of Solder. Please update.".into());
        }
        let numbers = serde_json::to_value(&s).map_err(|e| e.to_string())?;
        if let Some(n) = far(&numbers) {
            return Err(format!("world.json has the number {n}, which is too large."));
        }
        if s.floor.width < 100. || s.floor.depth < 100. {
            return Err("The floor in world.json is smaller than 100 mm.".into());
        }
        if s.robot.mass < 1. {
            return Err("The robot in world.json has no mass.".into());
        }
        if s.things.len() > 1000 || s.robot.wheels.len() > 16 || s.robot.mounts.len() > 64 {
            return Err("world.json has more than 1000 things, 16 wheels or 64 sensors.".into());
        }
        Ok(s)
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    /// The world of a project, if it has one.
    pub fn load(root: &Path) -> Option<Result<Self, String>> {
        let file = root.join(Self::FILE);
        disk::is_file(&file).then(|| disk::read_to_string(&file).map_err(|e| format!("Cannot read world.json: {e}")).and_then(|t| Self::from_text(&t)))
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        Ok(disk::write(root.join(Self::FILE), self.to_text())?)
    }
}

/// A number with which nothing sensible can be calculated. 100 m is a large room.
fn far(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64().filter(|n| n.abs() > 1e5),
        serde_json::Value::Array(a) => a.iter().find_map(far),
        serde_json::Value::Object(o) => o.values().find_map(far),
        _ => None,
    }
}
