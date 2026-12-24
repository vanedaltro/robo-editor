//! The boundary between a running sketch and the physics behind its pins.
//!
//! Everything else in Solder (sketch runner, canvas, terminal app) only knows
//! these types, so another engine can take over without changes there. See
//! `ROADMAP.md` for the plan to add one built on rustscape.

use crate::board::Board;
use crate::circuit::{Circuit, Kind};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Advances a circuit, and whatever its motors move, through time.
pub trait Engine: Send {
    /// Takes edits while running. Parts that remain keep their state.
    fn set_circuit(&mut self, circuit: Circuit);
    /// The buttons held down, by part id.
    fn set_pressed(&mut self, buttons: HashSet<u32>);
    /// Advances by `dt` seconds with the sketch's pins held as given.
    fn step(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed);
}

/// The engine used unless a caller chooses another.
pub fn builtin(circuit: Circuit, board: &'static Board) -> Box<dyn Engine> {
    Box::new(crate::solve::World::new(circuit, board))
}

/// What the sketch does with one GPIO.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pin {
    Input,
    PullUp,
    PullDown,
    /// Duty cycle 0..1 at a frequency in hertz. Plain digital levels are 0 or 1.
    Drive { duty: f64, hz: f64 },
    /// DAC output.
    Volts(f64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartState {
    /// Brightness, loudness or throttle, 0 to 1.
    pub level: f32,
    /// Shaft position in degrees.
    pub angle: f32,
    pub rpm: f32,
    /// Amps through the part, averaged over the PWM period.
    pub amps: f32,
    /// Volts across the part.
    pub volts: f32,
    pub burnt: bool,
}

impl PartState {
    /// The reading shown under a part while the simulation runs.
    pub fn reading(&self, kind: Kind) -> Option<String> {
        let current = |a: f32| if a.abs() < 0.1 { format!("{:.1} mA", a * 1000.) } else { format!("{a:.2} A") };
        Some(match kind {
            Kind::Led if self.burnt => "burned out".into(),
            Kind::Led | Kind::Resistor | Kind::Diode => current(self.amps),
            Kind::Npn | Kind::Pnp | Kind::NMosfet | Kind::PMosfet | Kind::NJfet | Kind::PJfet | Kind::Battery => current(self.amps),
            Kind::DcMotor | Kind::EncoderMotor => format!("{:.0} rpm, {}", self.rpm, current(self.amps)),
            Kind::Brushless => format!("{:.0} rpm", self.rpm),
            Kind::Servo => format!("{:.0}°", self.angle),
            _ => return None,
        })
    }
}

/// Everything the canvas shows for one moment.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub parts: HashMap<u32, PartState>,
    pub gpio: BTreeMap<u8, f64>,
    /// Light from the board's own LED, 0 to 1.
    pub onboard: f32,
    pub alerts: Vec<(u32, String)>,
}

/// What the board's pins sense, fed back to the sketch.
#[derive(Clone, Debug, Default)]
pub struct Sensed {
    pub gpio: BTreeMap<u8, f64>,
    /// (A pin, B pin, rising edges on A; negative when turning backwards)
    pub encoders: Vec<(u8, u8, i32)>,
    /// (echo pin, pulse length in microseconds)
    pub echoes: Vec<(u8, u32)>,
}
