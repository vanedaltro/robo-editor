//! The robot builder. A plan says what the robot has: wheels, motors, sensors, a battery. Building
//! it puts the parts and wires in the circuit, the wheels and sensors in the world, and the
//! functions that drive them in `robot.h` and `robot.cpp`. The owner's own code is never touched.

pub mod build;
mod code;
mod pins;
mod wire;
#[cfg(test)]
mod tests;

use crate::board::Board;
use crate::circuit::{Circuit, Extra, Kind};
use crate::motor::Motor;
use crate::world::scene::Scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// What the robot has. Lengths are in millimetres, and the mass in grams.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub solder_robot: u32,
    #[serde(default)]
    pub round: bool,
    pub wheels: u8,
    pub length: f64,
    pub width: f64,
    pub mass: f64,
    /// The diameter of the wheels.
    pub wheel: f64,
    /// Of the motors at 6 V: turns a minute without a load, and amps when they are stuck.
    pub rpm: f64,
    pub stall: f64,
    #[serde(default)]
    pub encoders: bool,
    /// In volts.
    pub battery: f64,
    #[serde(default)]
    pub distance: bool,
    /// The distance sensor sits on a servo and looks around.
    #[serde(default)]
    pub looks: bool,
    #[serde(default)]
    pub line: bool,
    #[serde(default)]
    pub bumpers: bool,
    #[serde(default)]
    pub motion: bool,
    /// The parts of the circuit that belong to it, by what they do.
    #[serde(default)]
    pub parts: BTreeMap<String, u32>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A number of the plan that its owner sets.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    /// For a narrow place, under a heading that says what it is about.
    pub short: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
}

/// Something the robot has or has not.
#[derive(Clone, Copy, Debug)]
pub struct Choice {
    pub key: &'static str,
    pub label: &'static str,
    pub about: &'static str,
}

const fn f(key: &'static str, label: &'static str, short: &'static str, unit: &'static str, min: f64, max: f64) -> Field {
    Field { key, label, short, unit, min, max }
}

pub const FIELDS: &[Field] = &[
    f("length", "Length", "Length", "mm", 80., 600.),
    f("width", "Width", "Width", "mm", 60., 500.),
    f("mass", "Weight", "Weight", "g", 100., 10000.),
    f("wheel", "Wheel diameter", "Diameter", "mm", 25., 200.),
    f("rpm", "Motor speed at 6 V", "Speed", "rpm", 10., 3000.),
    f("stall", "Stall current at 6 V", "Stall", "A", 0.1, 10.),
    f("battery", "Battery", "Voltage", "V", 4.5, 13.5),
];

pub const CHOICES: &[Choice] = &[
    Choice { key: "encoders", label: "Encoders on the motors", about: "They count how far each wheel turned" },
    Choice { key: "distance", label: "Distance sensor", about: "An HC-SR04 at the front sees walls and boxes" },
    Choice { key: "looks", label: "Servo that turns it", about: "The distance sensor looks left and right" },
    Choice { key: "line", label: "Line sensors", about: "Three TCRT5000 follow a dark line on the floor" },
    Choice { key: "bumpers", label: "Bumpers", about: "Two buttons at the front feel what the robot touches" },
    Choice { key: "motion", label: "Motion sensor", about: "An MPU-6050 measures how fast the robot turns" },
];

impl Default for Plan {
    fn default() -> Self {
        let m = crate::motor::DIALS;
        Plan {
            solder_robot: Self::VERSION, round: false, wheels: 2, length: 180., width: 120., mass: 600., wheel: 65., rpm: m[0].default, stall: m[1].default,
            encoders: false, battery: 7.4, distance: true, looks: false, line: false, bumpers: false, motion: false, parts: BTreeMap::new(), extra: Extra::new(),
        }
    }
}

/// A setting as someone types it.
pub fn value(text: &str) -> Option<f64> {
    match text.trim().to_lowercase().as_str() {
        "yes" | "on" | "true" => Some(1.),
        "no" | "off" | "false" => Some(0.),
        t => t.replace(',', ".").parse().ok().filter(|v: &f64| v.is_finite()),
    }
}

/// How well it will drive, from the numbers of its motors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drive {
    /// Metres a second on a flat floor at full power.
    pub speed: f64,
    /// Degrees of the steepest ramp it starts on.
    pub climbs: f64,
    /// Amps of one motor that is stuck.
    pub amps: f64,
}

/// What the TB6612 takes for a moment, and all the time.
const PEAK: f64 = 3.2;
const STEADY: f64 = 1.2;

impl Plan {
    pub const FILE: &'static str = "robot.json";
    pub const VERSION: u32 = 1;

    pub fn from_text(text: &str) -> Result<Self, String> {
        let p: Plan = serde_json::from_str(text).map_err(|e| format!("robot.json cannot be read: {e}"))?;
        if p.solder_robot > Self::VERSION {
            return Err("robot.json was made by a newer Solder.".into());
        }
        if !matches!(p.wheels, 2 | 4) {
            return Err(format!("robot.json asks for {} wheels. A robot here has 2 or 4.", p.wheels));
        }
        for f in FIELDS {
            let v = p.get(f.key).unwrap_or(0.);
            if !(f.min..=f.max).contains(&v) {
                return Err(format!("In robot.json, {} is {v}. {}", f.key, f.limits()));
            }
        }
        Ok(p)
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    pub fn load(root: &Path) -> Option<Result<Self, String>> {
        crate::disk::read_to_string(root.join(Self::FILE)).ok().map(|t| Self::from_text(&t))
    }

    pub fn get(&self, key: &str) -> Option<f64> {
        let yes = |b: bool| f64::from(u8::from(b));
        Some(match key {
            "wheels" => self.wheels.into(),
            "round" => yes(self.round),
            "length" => self.length,
            "width" => self.width,
            "mass" => self.mass,
            "wheel" => self.wheel,
            "rpm" => self.rpm,
            "stall" => self.stall,
            "battery" => self.battery,
            "encoders" => yes(self.encoders),
            "distance" => yes(self.distance),
            "looks" => yes(self.looks),
            "line" => yes(self.line),
            "bumpers" => yes(self.bumpers),
            "motion" => yes(self.motion),
            _ => return None,
        })
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| v != 0.)
    }

    pub fn set(&mut self, key: &str, value: f64) -> Result<(), String> {
        if let Some(f) = FIELDS.iter().find(|f| f.key == key)
            && !(f.min..=f.max).contains(&value)
        {
            return Err(f.limits());
        }
        let on = value != 0.;
        match key {
            "wheels" if value == 2. || value == 4. => self.wheels = value as u8,
            "wheels" => return Err("A robot here has 2 or 4 wheels.".into()),
            "round" => self.round = on,
            "length" => self.length = value,
            "width" => self.width = value,
            "mass" => self.mass = value,
            "wheel" => self.wheel = value,
            "rpm" => self.rpm = value,
            "stall" => self.stall = value,
            "battery" => self.battery = value,
            "encoders" => self.encoders = on,
            // The servo has nothing to turn without the sensor.
            "distance" => (self.distance, self.looks) = (on, self.looks && on),
            "looks" => (self.looks, self.distance) = (on, self.distance || on),
            "line" => self.line = on,
            "bumpers" => self.bumpers = on,
            "motion" => self.motion = on,
            _ => return Err(format!("A robot has no setting {key}.")),
        }
        Ok(())
    }

    /// Each setting with its value and what it may be.
    pub fn listed(&self) -> Vec<String> {
        let yes = |on: bool| if on { "yes" } else { "no" };
        let mut out = vec![format!("wheels={} (2 or 4)", self.wheels), format!("round={} (a disc, as wide as it is long)", yes(self.round))];
        out.extend(FIELDS.iter().map(|f| format!("{}={} ({} in {}, {} to {})", f.key, self.get(f.key).unwrap_or(0.), f.label, f.unit, f.min, f.max)));
        out.extend(CHOICES.iter().map(|c| format!("{}={} ({}: {})", c.key, yes(self.has(c.key)), c.label, c.about)));
        out
    }

    /// Takes over what its owner changed in the circuit and the world since it was built.
    pub fn follow(&mut self, circuit: &Circuit, scene: Option<&Scene>) {
        self.parts.retain(|_, id| circuit.part(*id).is_some());
        let part = |role: &str| self.parts.get(role).and_then(|id| circuit.part(*id));
        // Nothing is left of it, so this is a plan for a new one.
        if self.parts.is_empty() {
            return;
        }
        let clamp = |key: &str, v: f64| FIELDS.iter().find(|f| f.key == key).map_or(v, |f| v.clamp(f.min, f.max));
        if let Some(b) = part("battery") {
            self.battery = clamp("battery", b.value);
        }
        if let Some(m) = part("left motor") {
            let dials = m.dials();
            if let [speed, stall, ..] = &dials[..] {
                (self.rpm, self.stall) = (clamp("rpm", speed.1), clamp("stall", stall.1));
            }
            self.encoders = m.kind == Kind::EncoderMotor;
        }
        (self.distance, self.looks) = (part("distance").is_some(), part("distance").is_some() && part("servo").is_some());
        self.line = part("line middle").is_some();
        self.bumpers = part("bumper left").is_some() || part("bumper right").is_some();
        self.motion = part("motion").is_some();
        let Some(r) = scene.map(|s| &s.robot) else { return };
        let b = &r.body;
        (self.round, self.length, self.width, self.mass) = (b.round, clamp("length", b.length), clamp("width", b.width), clamp("mass", r.mass));
        if let Some(w) = self.parts.get("left motor").and_then(|id| r.wheels.iter().find(|w| w.part == *id)) {
            self.wheel = clamp("wheel", w.diameter);
        }
    }

    pub fn drive(&self) -> Drive {
        let m = Motor::new([self.rpm, self.stall, crate::motor::DIALS[2].default, crate::motor::DIALS[3].default]);
        // The driver keeps a little for itself.
        let volts = self.battery - 0.3;
        let (radius, weight) = (self.wheel / 2000., self.mass / 1000. * 9.81);
        let speed = ((volts - m.idle * m.ohms) / m.volts_per_rpm).max(0.) * std::f64::consts::TAU / 60. * radius;
        let force = f64::from(self.wheels) * (m.torque() * (volts / m.ohms - m.idle)).max(0.) / radius;
        let strong = (force / weight - 0.02).clamp(0., 1.).asin();
        // The tyres hold only so much, and two wheels carry about half of the weight.
        let grip = (0.8 * if self.wheels == 4 { 1. } else { 0.5 } - 0.02_f64).atan();
        Drive { speed, climbs: strong.min(grip).to_degrees(), amps: volts / m.ohms }
    }

    /// In a few words, for the builder.
    pub fn sums_up(&self) -> String {
        let d = self.drive();
        format!("Up to {:.2} m/s, climbs {:.0}°", d.speed, d.climbs)
    }

    /// What will not work well. Nothing here keeps it from being built.
    pub fn advice(&self) -> Vec<String> {
        let d = self.drive();
        let mut out = Vec::new();
        if d.climbs < 3. {
            out.push("The motors are too weak for this weight. Take slower motors with more current, smaller wheels or a lighter robot.".into());
        }
        if d.speed > 2. {
            out.push(format!("At full power it drives {:.1} m/s, which is hard to steer indoors. Slower motors make it easier.", d.speed));
        }
        if d.amps > PEAK {
            out.push(format!("A motor that is stuck takes {:.1} A. The TB6612 bears {PEAK} A for a moment and {STEADY} A for long.", d.amps));
        }
        if self.battery > 9. {
            out.push(format!("Small gear motors are made for about 6 V. With {} V, keep the speed in your code below {:.0}.", self.battery, 255. * 7.4 / self.battery));
        }
        if self.looks && self.battery > 6.5 && self.battery < 7. {
            out.push(format!("{} V is too much for the servo, and too little for a 5 V regulator. Take up to 6.5 V, or 7 V and more.", self.battery));
        }
        if self.wheels == 4 && self.wheel + 6. > self.base() {
            out.push(format!("The wheels touch each other. Make the robot at least {:.0} mm long, or the wheels smaller.", ((self.wheel + 6.) / BASE).ceil()));
        }
        out
    }

    /// Where the board gets its power from.
    pub fn power(&self, board: &Board) -> String {
        if self.runs_from_battery(board) {
            "The battery runs the board too, through VIN.".into()
        } else if board.pads().any(|p| p == crate::board::Pad::Vin) {
            format!("The board runs from USB. From {} V on, the battery can run it too.", board.vin().0)
        } else {
            "The board runs from USB. To drive without the cable, give its 5V pin 5 V from a regulator, but never together with USB.".into()
        }
    }

    /// Between the axles of four wheels.
    fn base(&self) -> f64 {
        self.length * BASE
    }

    /// Whether the board gets its power from the robot's battery too.
    fn runs_from_battery(&self, board: &Board) -> bool {
        let (least, most) = board.vin();
        board.pads().any(|p| p == crate::board::Pad::Vin) && (least..=most).contains(&self.battery)
    }
}

/// How much of the length is between the axles.
const BASE: f64 = 0.6;

impl Field {
    fn limits(&self) -> String {
        format!("{} goes from {} to {} {}.", self.label, self.min, self.max, self.unit)
    }
}
