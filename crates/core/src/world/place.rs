//! Puts a circuit on a robot: an engine that wraps another one. The inner one solves the
//! circuit, the mechanics move the robot with its motors, and its sensors see the room.

use super::math::{Pose, Quat, V3, v3};
use super::mechanics::{Drive, Mechanics, Motion, Rover};
pub use super::sense::{Ray, Sense};
use super::sense::sense;
use super::scene::Scene;
use super::shapes::Room;
use crate::circuit::{Circuit, End, Kind};
use crate::engine::{Engine, Frame, Pin, Reading, Sensed};
use crate::mishap::{self, Mishap};
use crate::motor::{self, Motor, Rotor};
use crate::own::verilog::Feel;
use crate::power::Sleep;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// How high a sensor on a servo sits over the servo's own place.
const MM: f64 = 1e-3;

/// What the world looks like at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    pub motion: Motion,
    pub rays: Vec<Ray>,
    /// What each sensor on the robot notices.
    pub senses: HashMap<u32, Sense>,
    /// How far each servo has turned, in degrees.
    pub servos: HashMap<u32, f64>,
    /// The cameras on the robot, and where they look along x.
    pub eyes: Vec<(u32, Pose)>,
    /// What they see, only with a camera.
    pub scene: Option<Arc<Scene>>,
}

impl Placed {
    fn look(scene: &Scene, room: &Room, kinds: &HashMap<u32, Kind>, motion: Motion, servos: HashMap<u32, f64>) -> Self {
        let mut p = Placed { motion, servos, ..Placed::default() };
        for m in &scene.robot.mounts {
            let Some(kind) = kinds.get(&m.part) else { continue };
            let at = p.motion.robot.then(&mount(scene, m.part, &p.servos));
            if *kind == Kind::Camera {
                p.eyes.push((m.part, at));
                continue;
            }
            let (seen, ray) = sense(*kind, room, m.part, &at, &p.motion.robot, p.motion.spin);
            p.senses.extend(seen.map(|s| (m.part, s)));
            p.rays.extend(ray);
        }
        p
    }

    /// A robot that something else moves, with what its sensors would notice there.
    pub fn seen(scene: &Scene, circuit: &Circuit, motion: Motion) -> Self {
        Self::look(scene, &Room::new(scene), &kinds(circuit), motion, HashMap::new())
    }

    /// The robot at its start, with what its sensors notice there.
    pub fn start(scene: &Scene, circuit: &Circuit) -> Self {
        let mut p = Self::look(scene, &Room::new(scene), &kinds(circuit), Rover::new(scene).motion(), HashMap::new());
        p.scene = (!p.eyes.is_empty()).then(|| Arc::new(scene.clone()));
        p
    }

    /// What a sensor says, for people: "43 cm".
    pub fn says(&self, part: u32, kind: Kind) -> Option<String> {
        if kind == Kind::Servo {
            return self.servos.get(&part).map(|a| format!("{a:.0}°"));
        }
        Some(match self.senses.get(&part)? {
            Sense::Held(on) => if *on { "pressed" } else { "free" }.into(),
            Sense::Dark(d) => d.iter().map(|d| if *d > 0.66 { '█' } else if *d > 0.33 { '▒' } else { '·' }).collect(),
            Sense::Dials(d) => {
                let v = |i: usize| d.get(i).map_or(0., |d| d.1);
                match kind {
                    Kind::Own(own) => own.feels().iter().zip(d).map(|((feel, _), (_, v))| match feel {
                        Feel::Distance => format!("{v:.0} cm"),
                        Feel::Brightness => format!("{v:.0} % light"),
                    }).collect::<Vec<_>>().join(", "),
                    Kind::Ultrasonic if v(0) >= 399.9 => "nothing near".into(),
                    Kind::Ultrasonic => format!("{:.0} cm", v(0)),
                    Kind::LaserSensor => format!("{:.0} mm", v(0)),
                    Kind::MotionSensor => format!("pitch {:.0}°, roll {:.0}°, {:.0}°/s", v(0) + 0., v(1) + 0., v(2) + 0.),
                    Kind::LineSensor => format!("{:.0} % light", v(0)),
                    _ => format!("{:.0} %", v(0)),
                }
            }
        })
    }
}

/// Makes the mechanics of a scene. Another crate's may stand here.
pub type Make = fn(&Scene) -> Box<dyn Mechanics>;

pub fn builtin(scene: &Scene) -> Box<dyn Mechanics> {
    Box::new(Rover::new(scene))
}

struct Stage {
    scene: Arc<Scene>,
    room: Room,
    mechanics: Box<dyn Mechanics>,
    /// Shaft angles of motors that hold their speed, to follow every step they make.
    last: HashMap<u32, f64>,
}

pub struct World {
    inner: Box<dyn Engine>,
    make: Make,
    kinds: HashMap<u32, Kind>,
    motors: HashMap<u32, Motor>,
    /// Of motors in Verilog-A.
    rotors: HashMap<u32, Rotor>,
    stage: Option<Stage>,
    /// Buttons that the user holds, and those that the room does.
    fingers: HashSet<u32>,
    bumped: HashSet<u32>,
    mishaps: Vec<Mishap>,
    time: f64,
}

impl World {
    pub fn new(inner: Box<dyn Engine>, circuit: &Circuit) -> Self {
        Self::with(inner, circuit, builtin)
    }

    pub fn with(inner: Box<dyn Engine>, circuit: &Circuit, make: Make) -> Self {
        Self { inner, make, kinds: kinds(circuit), motors: motors(circuit), rotors: rotors(circuit), stage: None, fingers: HashSet::new(), bumped: HashSet::new(), mishaps: Vec::new(), time: 0. }
    }

    fn play(&mut self, frame: &mut Frame, dt: f64) {
        let Some(stage) = &mut self.stage else { return };
        let mut drives = Vec::new();
        for w in &stage.scene.robot.wheels {
            let (Some(kind), Some(s)) = (self.kinds.get(&w.part), frame.parts.get(&w.part)) else { continue };
            match kind {
                Kind::DcMotor | Kind::EncoderMotor => {
                    let m = self.motors.get(&w.part).copied().unwrap_or_default();
                    drives.push((w.part, Drive::Torque(s.amps as f64 * m.torque(), m.rotor())));
                }
                Kind::Stepper | Kind::GearedStepper => {
                    let now = (s.angle as f64).to_radians();
                    let before = stage.last.insert(w.part, now).unwrap_or(now);
                    drives.push((w.part, Drive::Speed((now - before) / dt)));
                }
                Kind::Brushless => drives.push((w.part, Drive::Speed((s.rpm as f64 / 60.) * std::f64::consts::TAU))),
                Kind::Own(_) => drives.extend(self.rotors.get(&w.part).map(|r| (w.part, Drive::Torque(s.torque as f64, *r)))),
                _ => {}
            }
        }
        // Whatever turns a stuck wheel, it stands still.
        for d in &mut drives {
            if self.mishaps.contains(&Mishap::Stuck(d.0)) {
                d.1 = Drive::Speed(0.);
            }
        }
        self.time += dt;
        let motion = stage.mechanics.step(&drives, dt);
        let speeds: Vec<(u32, f64)> = motion.shafts.iter()
            .filter(|s| drives.iter().any(|d| d.0 == s.part && matches!(d.1, Drive::Torque(..))))
            .map(|s| (s.part, s.speed)).collect();
        self.inner.set_shafts(&speeds);
        let servos = frame.parts.iter().filter(|(id, _)| self.kinds.get(id) == Some(&Kind::Servo)).map(|(id, s)| (*id, s.angle as f64)).collect();
        let mut placed = Placed::look(&stage.scene, &stage.room, &self.kinds, motion, servos);
        placed.scene = (!placed.eyes.is_empty()).then(|| stage.scene.clone());
        for m in &self.mishaps {
            let Mishap::Noisy(id, amount) = m else { continue };
            match (placed.senses.get_mut(id), self.kinds.get(id)) {
                (Some(Sense::Dials(dials)), Some(kind)) => dials.iter_mut().for_each(|(i, v)| *v = mishap::jitter(*kind, *id, *i, *v, *amount, self.time)),
                (Some(Sense::Dark(dark)), _) => mishap::blur(*id, dark, *amount, self.time),
                _ => {}
            }
        }
        let bumped: HashSet<u32> = placed.senses.iter().filter(|(_, s)| **s == Sense::Held(true)).map(|(id, _)| *id).collect();
        if bumped != self.bumped {
            self.bumped = bumped;
            self.inner.set_pressed(self.fingers.union(&self.bumped).copied().collect());
        }
        self.inner.set_senses(&placed.senses);
        frame.place = Some(Arc::new(placed));
    }
}

/// Where a part sits on the robot, with its servo turned as given.
pub fn mount(scene: &Scene, part: u32, servos: &HashMap<u32, f64>) -> Pose {
    let Some(m) = scene.robot.mounts.iter().find(|m| m.part == part) else { return Pose::default() };
    let own = Pose { at: v3(m.at[0] * MM, m.at[1] * MM, m.at[2] * MM), turn: Quat::about(V3::UP, m.heading.to_radians()).then(Quat::about(v3(0., 1., 0.), m.tilt.to_radians())) };
    // A servo cannot sit on another one.
    match m.on.and_then(|s| scene.robot.mounts.iter().find(|o| o.part == s && o.part != part)) {
        Some(s) => {
            // Servos turn to the left as their angle grows, and look ahead at 90.
            let turned = s.heading + servos.get(&s.part).copied().unwrap_or(90.) - 90.;
            Pose { at: v3(s.at[0] * MM, s.at[1] * MM, s.at[2] * MM), turn: Quat::about(V3::UP, turned.to_radians()) }.then(&own)
        }
        None => own,
    }
}

fn motors(circuit: &Circuit) -> HashMap<u32, Motor> {
    circuit.parts.iter().filter(|p| motor::is_dc(p.kind)).map(|p| (p.id, Motor::of(p))).collect()
}

fn rotors(circuit: &Circuit) -> HashMap<u32, Rotor> {
    circuit.parts.iter().filter_map(|p| {
        let Kind::Own(own) = p.kind else { return None };
        Some((p.id, own.verilog.as_ref()?.rotor(p)?))
    }).collect()
}

fn kinds(circuit: &Circuit) -> HashMap<u32, Kind> {
    circuit.parts.iter().map(|p| (p.id, p.kind)).collect()
}

impl Engine for World {
    fn set_mishaps(&mut self, list: &[Mishap]) {
        self.mishaps = list.to_vec();
        self.inner.set_mishaps(list);
    }
    fn set_scene(&mut self, scene: Option<Scene>) {
        match (scene, &mut self.stage) {
            (Some(scene), Some(stage)) => {
                stage.room = Room::new(&scene);
                stage.mechanics.set_scene(&scene);
                stage.scene = Arc::new(scene);
            }
            (Some(scene), None) => self.stage = Some(Stage { room: Room::new(&scene), mechanics: (self.make)(&scene), scene: Arc::new(scene), last: HashMap::new() }),
            (None, _) => {
                self.stage = None;
                self.bumped.clear();
                self.inner.set_shafts(&[]);
                self.inner.set_senses(&HashMap::new());
                self.inner.set_pressed(self.fingers.clone());
            }
        }
    }
    fn put_robot(&mut self, x: f64, y: f64, heading: f64) {
        if let Some(s) = &mut self.stage {
            s.mechanics.put(x, y, heading);
        }
    }
    fn set_circuit(&mut self, circuit: Circuit) {
        (self.kinds, self.motors, self.rotors) = (kinds(&circuit), motors(&circuit), rotors(&circuit));
        self.inner.set_circuit(circuit);
    }
    fn set_pressed(&mut self, buttons: HashSet<u32>) {
        self.fingers = buttons;
        self.inner.set_pressed(self.fingers.union(&self.bumped).copied().collect());
    }
    fn step(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed) {
        let (mut frame, sensed) = self.inner.step(pins, dt);
        self.play(&mut frame, dt);
        (frame, sensed)
    }
    fn pace(&self) -> std::time::Duration {
        self.inner.pace()
    }
    fn listens(&self) -> crate::board::PinSet {
        self.inner.listens()
    }
    fn follow(&mut self, changes: &[(f64, u8, Pin)], dt: f64) {
        self.inner.follow(changes, dt);
    }
    fn light(&mut self, gpio: u8, data: &[u8]) -> bool {
        self.inner.light(gpio, data)
    }
    fn hold_low(&mut self, parts: Vec<u32>) {
        self.inner.hold_low(parts);
    }
    fn set_registers(&mut self, parts: Vec<(u32, Vec<f64>)>) {
        self.inner.set_registers(parts);
    }
    fn set_sleep(&mut self, sleep: Sleep) {
        self.inner.set_sleep(sleep);
    }
    fn rest(&mut self, seconds: f64) -> bool {
        let still = |m: &crate::world::mechanics::Motion| m.speed.0.abs() < 1e-3 && m.speed.1.abs() < 1e-3;
        self.stage.as_ref().is_none_or(|s| still(&s.mechanics.motion())) && self.inner.rest(seconds)
    }
    fn set_probes(&mut self, ends: &[End]) {
        self.inner.set_probes(ends);
    }
    fn trace(&mut self, pins: &BTreeMap<u8, Pin>, changes: &[(f64, u8, Pin)], dt: f64) -> Vec<Reading> {
        self.inner.trace(pins, changes, dt)
    }
}
