//! The boundary between a running sketch and the physics behind its pins.
//!
//! Everything else in Solder (sketch runner, canvas, terminal app) only knows
//! these types, so another engine can take over without changes there. See
//! `ROADMAP.md` for the plan to add one built on rustscape.

use crate::board::Board;
use crate::circuit::{Circuit, End, Kind, Part};
use crate::i2c::Screen;
use crate::lcd::Text;
use crate::logic::Answer;
use crate::mishap::Mishap;
use crate::own::Shown;
use crate::power::{self, Sleep};
use crate::spi::Picture;
use crate::world::Scene;
use crate::world::place::{Placed, Sense};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Advances a circuit, and whatever its motors move, through time.
/// Which alert it is, however its numbers change.
pub fn gist(alert: &str) -> String {
    alert.chars().filter(|c| !c.is_ascii_digit() && !matches!(c, '.' | '-')).collect()
}

pub trait Engine: Send {
    /// Takes edits while running. Parts that remain keep their state.
    fn set_circuit(&mut self, circuit: Circuit);
    /// The buttons held down, by part id.
    fn set_pressed(&mut self, buttons: HashSet<u32>);
    /// Advances by `dt` seconds with the sketch's pins held as given.
    fn step(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed);
    /// How long the steps are that this engine wants. Shorter ones answer the sketch sooner.
    /// They fit into [`crate::sim::TICK`] without a rest.
    fn pace(&self) -> std::time::Duration {
        crate::sim::TICK
    }
    /// The pins, as bits, of which this engine needs every edge, as stepper motors do.
    fn listens(&self) -> crate::board::PinSet {
        0
    }
    /// What those pins did over the last `dt` seconds of the sketch: the seconds, the pin and
    /// what it became, in order. `Drive` is always fully on or off. It may come later than the
    /// `step` of the same time.
    fn follow(&mut self, _changes: &[(f64, u8, Pin)], _dt: f64) {}
    /// Bytes for addressable LEDs that the sketch sent on a pin. False if no LED is there to take them.
    fn light(&mut self, _gpio: u8, _data: &[u8]) -> bool {
        false
    }
    /// The parts whose interrupt output holds its line low from now on. The I2C bus knows them.
    fn hold_low(&mut self, _parts: Vec<u32>) {}
    /// What the registers of parts from files hold, for the formulas in their circuits.
    fn set_registers(&mut self, _parts: Vec<(u32, Vec<f64>)>) {}
    /// Motors whose shafts something else turns from now on, with radians a second: the wheels of a
    /// robot. The motor then has no inertia or friction of its own, and only its current is
    /// looked for. All others turn freely.
    fn set_shafts(&mut self, _speeds: &[(u32, f64)]) {}
    /// What sensors notice around them, in place of what is set by hand.
    fn set_senses(&mut self, _senses: &HashMap<u32, Sense>) {}
    /// What is broken from now on. Lost contacts come with the circuit instead.
    fn set_mishaps(&mut self, _: &[Mishap]) {}
    /// Whether the chip sleeps from now on, which changes what it takes from its supply.
    fn set_sleep(&mut self, _: Sleep) {}
    /// Lets time pass in which nothing happens, as in a long sleep: only batteries run down.
    /// False if something still moves, and then no time has passed.
    fn rest(&mut self, _seconds: f64) -> bool {
        false
    }
    /// The surroundings of the robot, or none. Only [`crate::world::World`] has them.
    fn set_scene(&mut self, _scene: Option<Scene>) {}
    /// Puts the robot somewhere: metres, and radians to the left.
    fn put_robot(&mut self, _x: f64, _y: f64, _heading: f64) {}
    /// Chooses the terminals that `trace` measures. They stay through `set_circuit`.
    fn set_probes(&mut self, _ends: &[End]) {}
    /// The voltages at the probes over `dt` seconds, for the oscilloscope. Unlike
    /// `step`, this sees every edge: the pins start as given and change at these
    /// seconds, in order, and `Drive` is always fully on or off. The parts are as
    /// `step` left them. An engine without this leaves the scope's voltages empty.
    fn trace(&mut self, _pins: &BTreeMap<u8, Pin>, _changes: &[(f64, u8, Pin)], _dt: f64) -> Vec<Reading> {
        Vec::new()
    }
}

/// The voltages at the probes at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub at: f64,
    /// The voltages jumped here. Otherwise they moved evenly since the last reading.
    pub jump: bool,
    /// One for each probe. `None` where the probe touches nothing.
    pub volts: Vec<Option<f64>>,
}

/// The engine used unless a caller chooses another.
pub fn builtin(circuit: Circuit, board: &'static Board) -> Box<dyn Engine> {
    let world = crate::solve::World::new(circuit.clone(), board);
    Box::new(crate::world::World::new(Box::new(world), &circuit))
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
    /// Brightness, loudness or throttle, 0 to 1. For a battery the share of its charge that is left. For the board 1 while it is awake, 0.5 in light sleep and 0 in deep sleep. For a regulator its heat, 1 being all it can bear. The I2C bus sets it for its own parts. For a text display the light behind the glass.
    pub level: f32,
    /// Shaft position in degrees. For a battery the hours that it lasts with what it gave on average since the start, or 0 while that is not known. For a stepper motor, counted on through all turns. For a shift register the byte it holds. For a text display its contrast from 0 to 1, or -1 until a program sets it up.
    pub angle: f32,
    pub rpm: f32,
    /// Newton metres that a motor in Verilog-A gives, before friction.
    pub torque: f32,
    /// Amps through the part, averaged over the PWM period.
    pub amps: f32,
    /// Volts across the part, or between its supply pins. I2C parts only answer with enough of it.
    pub volts: f32,
    pub burnt: bool,
}

impl PartState {
    /// The reading shown under a part while the simulation runs.
    pub fn reading(&self, kind: Kind) -> Option<String> {
        let current = |a: f32| if a.abs() < 1e-4 && a.abs() > 5e-8 { format!("{:.1} µA", a * 1e6) } else if a.abs() < 0.1 { format!("{:.1} mA", a * 1000.) } else { format!("{a:.2} A") };
        Some(match kind {
            Kind::Led if self.burnt => "burned out".into(),
            Kind::Led | Kind::Resistor | Kind::Diode | Kind::Coil => current(self.amps),
            Kind::Npn | Kind::Pnp | Kind::NMosfet | Kind::PMosfet | Kind::NJfet | Kind::PJfet | Kind::Generator => current(self.amps),
            Kind::Battery if self.level <= 0. => "empty".into(),
            Kind::Battery if self.angle > 0. => format!("{}, lasts {}", current(self.amps), power::lasts(self.angle as f64)),
            Kind::Battery => current(self.amps),
            Kind::Board => format!("{}, {}", if self.level == 0. { "deep sleep" } else if self.level < 1. { "light sleep" } else { "awake" }, current(self.amps)),
            Kind::DcMotor | Kind::EncoderMotor => format!("{:.0} rpm, {}", self.rpm, current(self.amps)),
            Kind::Brushless => format!("{:.0} rpm", self.rpm),
            Kind::Stepper | Kind::GearedStepper => {
                // Without a minus before zero.
                let round = |x: f32, by: f32| (x * by).round() / by + 0.;
                format!("{:.2} turns, {:.0} rpm", round(self.angle / 360., 100.), round(self.rpm, 1.))
            },
            Kind::StepperDriver => if self.level > 0. { "awake" } else if self.volts < 1. { "no power" } else { "asleep" }.into(),
            Kind::Gates | Kind::ShiftRegister if self.volts < 1.8 => "no power".into(),
            Kind::Gates => current(self.amps),
            Kind::OpAmp | Kind::Comparator | Kind::Timer if self.volts < 1.6 => "no power".into(),
            Kind::Timer => format!("{}, {}", if self.level > 0. { "high" } else { "low" }, current(self.amps)),
            Kind::OpAmp | Kind::Comparator => current(self.amps),
            // From A to H.
            Kind::ShiftRegister => format!("A to H: {:08b}", (self.angle as u8).reverse_bits()),
            Kind::Servo => format!("{:.0}°", self.angle),
            Kind::LedStrip if self.volts < crate::strip::LEAST_VOLTS => "no power".into(),
            Kind::LedStrip => format!("{}, {}", if self.level > 0. { "lit" } else { "dark" }, current(self.amps)),
            Kind::Relay if self.volts < 1. => "no power".into(),
            Kind::Relay => if self.level > 0. { "on" } else { "off" }.into(),
            Kind::Regulator => format!("{:.1} V, {}", self.volts, current(self.amps)),
            Kind::Oled | Kind::MotionSensor | Kind::LaserSensor | Kind::Tft | Kind::LineSensor | Kind::LineArray if self.volts < 2.5 => "no power".into(),
            Kind::LcdI2c | Kind::Lcd if self.volts < crate::lcd::LEAST_VOLTS => "no power".into(),
            Kind::LcdI2c | Kind::Lcd => format!("{}, light {}",
                if self.angle < 0. { "not set up yet".into() } else if self.angle < 0.1 { "no contrast, nothing to see".into() } else { format!("contrast {:.0}%", self.angle * 100.) },
                if self.level > 0.05 { "on" } else { "off" }),
            Kind::Oled if self.level > 0. => format!("on, {:.0}% lit", self.level * 100.),
            Kind::Oled => "dark".into(),
            Kind::Tft if self.level > 0. => format!("on, {:.0}% bright", self.level * 100.),
            Kind::Tft => "dark".into(),
            Kind::LineSensor => if self.level > 0. { "sees white" } else { "sees black" }.into(),
            Kind::LineArray if self.level == 0. => "its lights are off".into(),
            Kind::LaserSensor => if self.level == 0. { "off, XSHUT is low" } else if self.level < 1. { "waiting" } else { "measuring" }.into(),
            Kind::MotionSensor => if self.level > 0. { "measuring" } else { "asleep" }.into(),
            _ => return None,
        })
    }
}

/// What the simulator knows about a pin besides its voltage.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Activity {
    /// The level the sketch gives the pin, or reads from it.
    pub high: bool,
    /// Duty 0 to 1, and hertz. Only from the PWM hardware, not for a pin the sketch toggles.
    pub pwm: Option<(f64, f64)>,
    pub driven: bool,
    /// Changed since the last frame, even if it is back where it was.
    pub moved: bool,
}

/// Everything the canvas shows for one moment.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub parts: HashMap<u32, PartState>,
    pub gpio: BTreeMap<u8, f64>,
    /// Light from the board's own LED, 0 to 1.
    pub onboard: f32,
    pub alerts: Vec<(u32, String)>,
    /// What each display shows. The I2C bus fills this in, so engines leave it empty.
    pub screens: HashMap<u32, Screen>,
    /// The same for colour displays, from the SPI bus.
    pub pictures: HashMap<u32, Arc<Picture>>,
    /// The colours of each LED strip, as 0xRRGGBB from its first LED on.
    pub strips: HashMap<u32, Arc<Vec<u32>>>,
    /// What each text display shows.
    pub texts: HashMap<u32, Arc<Text>>,
    /// What each part from a file shows.
    pub own: HashMap<u32, Arc<Shown>>,
    /// What the sketch does with each GPIO. The simulator fills this in, so engines leave it empty.
    pub pins: BTreeMap<u8, Activity>,
    /// The robot in its world, if it has one. Engines leave it empty.
    pub place: Option<Arc<Placed>>,
    /// The schematic that runs beside the program, if there is one. Only [`crate::beside`] has it.
    pub beside: Option<Arc<crate::beside::Seen>>,
    /// The sketch's global variables, where the simulator can see them. Engines leave it empty.
    pub values: Arc<Vec<(Arc<str>, f64)>>,
}

impl Frame {
    /// The reading shown under a part.
    pub fn reading(&self, p: &Part) -> Option<String> {
        match p.kind {
            Kind::Own(own) if own.is_motor() => {
                let s = self.parts.get(&p.id)?;
                Some(format!("{:.0} rpm, {:.3} N m", s.rpm, s.torque))
            }
            Kind::Own(own) => own.read_out(p, self.own.get(&p.id)?),
            kind => self.parts.get(&p.id)?.reading(kind),
        }
    }
}

/// What the board's pins sense, fed back to the sketch.
#[derive(Clone, Debug, Default)]
pub struct Sensed {
    pub gpio: BTreeMap<u8, f64>,
    /// (A pin, B pin, rising edges on A; negative when turning backwards)
    pub encoders: Vec<(u8, u8, i32)>,
    /// (echo pin, trigger pin, pulse length in microseconds). A sensor that is gone or
    /// without power is not in the list.
    pub echoes: Vec<(u8, u8, u32)>,
    /// What shift registers with inputs will answer. One that is gone is not in the list.
    pub answers: Vec<Answer>,
    /// Inputs whose voltage changes within the step. `gpio` has what they end with.
    pub waves: Vec<crate::generator::Wave>,
}
