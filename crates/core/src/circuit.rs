//! Breadboard circuits: parts on a 0.1 inch grid, joined by wires and breadboard strips.

use crate::analog;
use crate::board::{Board, Led, Pad, Shape};
use crate::logic::{Chip, Function};
use crate::own::{Own, Shelf};
use crate::project::Template;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Board,
    Breadboard,
    LongBreadboard,
    Battery,
    Led,
    Resistor,
    Capacitor,
    Diode,
    Button,
    Potentiometer,
    LightSensor,
    Npn,
    Pnp,
    NMosfet,
    PMosfet,
    NJfet,
    PJfet,
    DcMotor,
    EncoderMotor,
    MotorDriver,
    Servo,
    Esc,
    Brushless,
    Ultrasonic,
    Buzzer,
    Oled,
    MotionSensor,
    Tft,
    Relay,
    Regulator,
    LineSensor,
    LineArray,
    Camera,
    Stepper,
    StepperDriver,
    GearedStepper,
    LedStrip,
    Gates,
    ShiftRegister,
    OpAmp,
    Comparator,
    Timer,
    Coil,
    LaserSensor,
    LcdI2c,
    Lcd,
    Generator,
    /// From a file in the project's `parts` folder.
    Own(Own),
}

/// Electrical data of a real part, for kinds that come in several.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Device {
    None,
    Led { vf: f64, rgb: u32 },
    Diode { vf: f64 },
    Bjt { beta: f64, darlington: bool },
    /// `k` in A/V²: on-resistance is about 1 / (k * (Vgs - vth)).
    Mosfet { vth: f64, k: f64 },
    Jfet { idss: f64, vp: f64 },
    /// A chip whose address is set by a jumper on its board.
    I2c { address: u8 },
    /// A colour display. The memory of its chip is this much larger than the glass on each
    /// side, and the order of its colours differs between makers.
    Panel { margin: (u8, u8), bgr: bool },
    /// A relay board that switches on with a low or a high signal.
    Relay { low: bool },
    /// A driver for steppers: the least and the most volts of its motor supply.
    Steps { least: f64, most: f64 },
    /// Volts out, how much more it needs at its input, the most it takes there, and its most amps.
    Regulator { volts: f64, drop: f64, most: f64, amps: f64 },
    Logic(Chip),
    /// An op-amp, a comparator or a 555.
    Analog(crate::analog::Chip),
    /// What a signal generator makes.
    Wave(crate::generator::Shape),
    /// A text display, with its address if it has an I2C board on its back.
    Text { columns: u8, rows: u8, address: Option<u8> },
}

#[derive(Debug)]
pub struct Model {
    pub name: &'static str,
    /// Terminal names in leg order, seen from the front. Empty when the kind fixes them.
    pub legs: &'static [&'static str],
    pub device: Device,
}

/// The adjustable value of a part.
#[derive(Clone, Copy, Debug)]
pub struct Value {
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// Can be changed while the circuit runs, such as turning a knob.
    pub live: bool,
}

impl Value {
    /// How finely a slider moves it.
    pub fn step(&self) -> f64 {
        10f64.powf(((self.max - self.min) / 50.).log10().floor()).min(1.)
    }

    /// With as many decimals as its slider gives.
    pub fn show(&self, x: f64) -> String {
        format!("{x:.*}", (-self.step().log10()).round().clamp(0., 9.) as usize)
    }
}

#[derive(Debug)]
pub struct Spec {
    pub kind: Kind,
    pub name: &'static str,
    pub group: &'static str,
    pub terminals: &'static [(&'static str, i32, i32)],
    /// Body outline in grid units: left, top, right, bottom.
    pub body: (f32, f32, f32, f32),
    pub models: &'static [Model],
    pub value: Option<Value>,
}

const fn m(name: &'static str, legs: &'static [&'static str], device: Device) -> Model {
    Model { name, legs, device }
}
const fn v(label: &'static str, unit: &'static str, min: f64, max: f64, default: f64, live: bool) -> Option<Value> {
    Some(Value { label, unit, min, max, default, live })
}
/// Live values of the motion sensor beside its pitch.
const MOVES: &[Value] = &[
    Value { label: "Roll", unit: "°", min: -180., max: 180., default: 0., live: true },
    Value { label: "Turning", unit: "°/s", min: -360., max: 360., default: 0., live: true },
    Value { label: "Shaking", unit: "%", min: 0., max: 100., default: 0., live: true },
];
/// Where the single line sensor's comparator switches. A screw on the real one.
const THRESHOLD: &[Value] = &[Value { label: "Threshold", unit: "%", min: 5., max: 95., default: 50., live: true }];
/// No width means no line, and a wide one is a crossing.
const LINE_WIDTH: &[Value] = &[Value { label: "Line width", unit: "mm", min: 0., max: 90., default: 19., live: true }];
/// White paper, unless it is changed, and how much of the usual noise a laser sensor has.
const TARGET: &[Value] = &[
    Value { label: "Reflection", unit: "%", min: 3., max: 100., default: 88., live: true },
    Value { label: "Noise", unit: "%", min: 0., max: 300., default: 100., live: true },
];
/// What a coil's data sheet says besides its inductance.
const COIL: &[Value] = &[
    Value { label: "Resistance", unit: "Ω", min: 0.01, max: 200., default: 0.2, live: true },
    Value { label: "Most current", unit: "A", min: 0.02, max: 20., default: 1., live: true },
];
const TWO: &[(&str, i32, i32)] = &[("1", 0, 0), ("2", 4, 0)];
const THREE: &[(&str, i32, i32)] = &[("1", 0, 0), ("2", 1, 0), ("3", 2, 0)];
/// Boards of text displays with two rows, and with four.
const LCD: (f32, f32, f32, f32) = (-3., -14.7, 28.5, -0.5);
const LARGE_LCD: (f32, f32, f32, f32) = (-3., -24.1, 35.6, -0.5);
const LEGGED: (f32, f32, f32, f32) = (-0.6, -2.6, 2.6, -0.5);

macro_rules! spec {
    ($kind:ident, $name:literal, $group:literal, $terms:expr, $body:expr, $models:expr, $value:expr) => {
        Spec { kind: Kind::$kind, name: $name, group: $group, terminals: $terms, body: $body, models: $models, value: $value }
    };
}

pub static SPECS: &[Spec] = &[
    spec!(Board, "Board", "", &[], (0., 0., 0., 0.), &[], None),
    spec!(Breadboard, "Breadboard", "Basics", &[], (-1., -1., 30., 18.), &[], None),
    spec!(LongBreadboard, "Long breadboard", "Basics", &[], (-1., -1., 63., 18.), &[], None),
    spec!(Battery, "Battery", "Basics", &[("+", 0, 0), ("-", 0, 2)], (-6., -1., -0.4, 3.), &[],
        v("Voltage", "V", 1.5, 24., 7.4, false)),
    spec!(Resistor, "Resistor", "Basics", TWO, (0.7, -0.5, 3.3, 0.5), &[], v("Resistance", "Ω", 1., 1e6, 220., false)),
    spec!(Capacitor, "Capacitor", "Basics", &[("+", 0, 0), ("-", 1, 0)], (-0.6, -2.6, 1.6, -0.4), &[],
        v("Capacitance", "µF", 0.1, 4700., 470., false)),
    spec!(Coil, "Coil", "Basics", TWO, (0.6, -0.8, 3.4, 0.6), &[], v("Inductance", "µH", 1., 1e5, 100., false)),
    spec!(Diode, "Diode", "Basics", &[("A", 0, 0), ("K", 4, 0)], (0.9, -0.5, 3.1, 0.5), &[
        m("1N4007", &[], Device::Diode { vf: 0.75 }),
        m("1N5819 Schottky", &[], Device::Diode { vf: 0.35 }),
    ], None),
    spec!(Generator, "Signal generator", "Basics", &[("OUT", 0, 0), ("GND", 0, 2)], (-7.4, -1.6, -0.4, 3.6), &[
        m("Sine", &[], Device::Wave(crate::generator::Shape::Sine)),
        m("Square", &[], Device::Wave(crate::generator::Shape::Square)),
        m("Triangle", &[], Device::Wave(crate::generator::Shape::Triangle)),
        m("Sawtooth", &[], Device::Wave(crate::generator::Shape::Sawtooth)),
    ], v("Frequency", "Hz", 0.1, 5000., 100., true)),
    spec!(Led, "LED", "Lights and sound", &[("A", 0, 0), ("K", 1, 0)], (-0.5, -2.4, 1.5, -0.4), &[
        m("Red", &[], Device::Led { vf: 1.9, rgb: 0xff4a3d }),
        m("Green", &[], Device::Led { vf: 2.1, rgb: 0x4dff6a }),
        m("Yellow", &[], Device::Led { vf: 2.0, rgb: 0xffd23d }),
        m("Blue", &[], Device::Led { vf: 2.9, rgb: 0x4d8dff }),
        m("White", &[], Device::Led { vf: 3.0, rgb: 0xf4f6ff }),
    ], None),
    spec!(Buzzer, "Buzzer", "Lights and sound", &[("+", 0, 0), ("-", 2, 0)], (-0.6, -3.2, 2.6, -0.4), &[], None),
    spec!(LedStrip, "LED strip WS2812B", "Lights and sound", &[("GND", 0, 0), ("DIN", 1, 0), ("5V", 2, 0), ("DOUT", 3, 0)],
        (-7., -7.4, 10., -0.5), &[], v("LEDs", "", 1., 144., 8., false)),
    spec!(Oled, "OLED display SSD1306", "Lights and sound", &[("GND", 0, 0), ("VCC", 1, 0), ("SCL", 2, 0), ("SDA", 3, 0)],
        (-3.9, -9.4, 6.9, -0.5), &[
        m("Address 0x3C", &[], Device::I2c { address: 0x3c }),
        m("Address 0x3D", &[], Device::I2c { address: 0x3d }),
    ], None),
    spec!(LcdI2c, "LCD text display with I2C", "Lights and sound", &[("GND", 0, 0), ("VCC", 1, 0), ("SDA", 2, 0), ("SCL", 3, 0)], LCD, &[
        m("16x2, address 0x27", &[], Device::Text { columns: 16, rows: 2, address: Some(0x27) }),
        m("16x2, address 0x3F", &[], Device::Text { columns: 16, rows: 2, address: Some(0x3f) }),
        m("20x4, address 0x27", &[], Device::Text { columns: 20, rows: 4, address: Some(0x27) }),
        m("20x4, address 0x3F", &[], Device::Text { columns: 20, rows: 4, address: Some(0x3f) }),
    ], v("Contrast", "%", 0., 100., 90., true)),
    spec!(Lcd, "LCD text display", "Lights and sound", &[
        ("VSS", 0, 0), ("VDD", 1, 0), ("V0", 2, 0), ("RS", 3, 0), ("RW", 4, 0), ("E", 5, 0), ("D0", 6, 0), ("D1", 7, 0),
        ("D2", 8, 0), ("D3", 9, 0), ("D4", 10, 0), ("D5", 11, 0), ("D6", 12, 0), ("D7", 13, 0), ("A", 14, 0), ("K", 15, 0),
    ], LCD, &[
        m("16x2", &[], Device::Text { columns: 16, rows: 2, address: None }),
        m("20x4", &[], Device::Text { columns: 20, rows: 4, address: None }),
    ], None),
    spec!(Tft, "Colour display ST7735", "Lights and sound",
        &[("GND", 0, 0), ("VCC", 1, 0), ("SCK", 2, 0), ("MOSI", 3, 0), ("RES", 4, 0), ("DC", 5, 0), ("CS", 6, 0), ("BLK", 7, 0)],
        (-2.9, -19.4, 9.9, -0.5), &[
        m("Black tab", &[], Device::Panel { margin: (0, 0), bgr: false }),
        m("Green tab", &[], Device::Panel { margin: (2, 1), bgr: true }),
    ], None),
    spec!(Button, "Push button", "Inputs", &[("1", 0, 0), ("2", 2, 0)], (-0.5, -2.4, 2.5, -0.4), &[], None),
    spec!(Potentiometer, "Potentiometer", "Inputs", &[("1", 0, 0), ("W", 1, 0), ("2", 2, 0)], (-0.7, -3.2, 2.7, -0.4), &[],
        v("Position", "%", 0., 100., 50., true)),
    spec!(LightSensor, "Light sensor", "Inputs", &[("1", 0, 0), ("2", 1, 0)], (-0.5, -2.2, 1.5, -0.4), &[],
        v("Light", "%", 0., 100., 50., true)),
    spec!(Ultrasonic, "Ultrasonic HC-SR04", "Inputs", &[("VCC", 0, 0), ("TRIG", 1, 0), ("ECHO", 2, 0), ("GND", 3, 0)],
        (-3.5, -6., 6.5, -0.5), &[], v("Distance", "cm", 2., 400., 60., true)),
    spec!(LaserSensor, "Laser distance sensor VL53L0X", "Inputs",
        &[("VIN", 0, 0), ("GND", 1, 0), ("SCL", 2, 0), ("SDA", 3, 0), ("GPIO1", 4, 0), ("XSHUT", 5, 0)],
        (-0.7, -5.4, 5.7, -0.5), &[], v("Distance", "mm", 20., 2500., 300., true)),
    spec!(MotionSensor, "Motion sensor MPU-6050", "Inputs",
        &[("VCC", 0, 0), ("GND", 1, 0), ("SCL", 2, 0), ("SDA", 3, 0), ("XDA", 4, 0), ("XCL", 5, 0), ("AD0", 6, 0), ("INT", 7, 0)],
        (-0.7, -6.4, 7.7, -0.5), &[], v("Pitch", "°", -90., 90., 0., true)),
    spec!(LineSensor, "Line sensor TCRT5000", "Inputs", &[("VCC", 0, 0), ("GND", 1, 0), ("DO", 2, 0), ("AO", 3, 0)],
        (-0.6, -10., 3.6, -0.5), &[], v("Reflection", "%", 0., 100., 90., true)),
    spec!(LineArray, "Line sensor array QTR-8A", "Inputs", &[
        ("VCC", 0, 0), ("GND", 1, 0), ("LEDON", 2, 0), ("1", 3, 0), ("2", 4, 0), ("3", 5, 0), ("4", 6, 0), ("5", 7, 0), ("6", 8, 0),
        ("7", 9, 0), ("8", 10, 0),
    ], (-9.7, -5.6, 19.7, -0.5), &[], v("Line position", "mm", -45., 45., 0., true)),
    // It sits in the socket of the board, so there is nothing to wire.
    spec!(Camera, "Camera OV2640", "Inputs", &[], (-2., -2., 2., 2.), &[], None),
    spec!(Npn, "NPN transistor", "Transistors", THREE, LEGGED, &[
        m("2N2222", &["E", "B", "C"], Device::Bjt { beta: 150., darlington: false }),
        m("BC547", &["C", "B", "E"], Device::Bjt { beta: 300., darlington: false }),
        m("TIP120 Darlington", &["B", "C", "E"], Device::Bjt { beta: 50., darlington: true }),
    ], None),
    spec!(Pnp, "PNP transistor", "Transistors", THREE, LEGGED, &[
        m("2N3906", &["E", "B", "C"], Device::Bjt { beta: 150., darlington: false }),
        m("BC557", &["C", "B", "E"], Device::Bjt { beta: 300., darlington: false }),
    ], None),
    spec!(NMosfet, "N-channel MOSFET", "Transistors", THREE, LEGGED, &[
        m("IRLZ44N", &["G", "D", "S"], Device::Mosfet { vth: 1.6, k: 12. }),
        m("2N7000", &["S", "G", "D"], Device::Mosfet { vth: 2.1, k: 0.07 }),
        m("IRF540N", &["G", "D", "S"], Device::Mosfet { vth: 3.5, k: 3.5 }),
    ], None),
    spec!(PMosfet, "P-channel MOSFET", "Transistors", THREE, LEGGED, &[
        m("NDP6020P", &["G", "D", "S"], Device::Mosfet { vth: 0.7, k: 5. }),
        m("IRF9540N", &["G", "D", "S"], Device::Mosfet { vth: 3.4, k: 1.3 }),
    ], None),
    spec!(NJfet, "N-channel JFET", "Transistors", THREE, LEGGED, &[
        m("2N5457", &["D", "S", "G"], Device::Jfet { idss: 0.003, vp: 1.8 }),
        m("J113", &["D", "S", "G"], Device::Jfet { idss: 0.01, vp: 1.5 }),
    ], None),
    spec!(PJfet, "P-channel JFET", "Transistors", THREE, LEGGED, &[
        m("2N5460", &["D", "S", "G"], Device::Jfet { idss: 0.003, vp: 2.0 }),
    ], None),
    spec!(Regulator, "Voltage regulator", "Power", THREE, LEGGED, &[
        m("L7805 5 V", &["IN", "GND", "OUT"], Device::Regulator { volts: 5., drop: 2., most: 35., amps: 1.5 }),
        m("L7806 6 V", &["IN", "GND", "OUT"], Device::Regulator { volts: 6., drop: 2., most: 35., amps: 1.5 }),
        m("LD1117V33 3.3 V", &["GND", "OUT", "IN"], Device::Regulator { volts: 3.3, drop: 1.1, most: 15., amps: 0.8 }),
        m("LD1117V50 5 V", &["GND", "OUT", "IN"], Device::Regulator { volts: 5., drop: 1.1, most: 15., amps: 0.8 }),
    ], None),
    spec!(Relay, "Relay module", "Power",
        &[("VCC", 0, 0), ("GND", 1, 0), ("IN", 2, 0), ("NC", -1, -10), ("COM", 1, -10), ("NO", 3, -10)],
        (-2., -9.4, 4., -0.5), &[
        m("On when IN is low", &[], Device::Relay { low: true }),
        m("On when IN is high", &[], Device::Relay { low: false }),
    ], None),
    spec!(DcMotor, "DC motor", "Motors", &[("+", 0, 0), ("-", 2, 0)], (-2., -6., 4., -0.6), &[], None),
    spec!(EncoderMotor, "DC motor with encoder", "Motors",
        &[("M+", 0, 0), ("M-", 1, 0), ("VCC", 2, 0), ("GND", 3, 0), ("A", 4, 0), ("B", 5, 0)], (-1., -7., 6., -0.6), &[], None),
    spec!(MotorDriver, "Motor driver TB6612", "Motors", &[
        ("PWMA", 0, 0), ("AIN2", 1, 0), ("AIN1", 2, 0), ("STBY", 3, 0), ("BIN1", 4, 0), ("BIN2", 5, 0), ("PWMB", 6, 0), ("GND", 7, 0),
        ("VM", 0, 6), ("VCC", 1, 6), ("GND", 2, 6), ("AO1", 3, 6), ("AO2", 4, 6), ("BO2", 5, 6), ("BO1", 6, 6), ("GND", 7, 6),
    ], (-0.6, -0.6, 7.6, 6.6), &[], None),
    spec!(Stepper, "Stepper motor NEMA 17", "Motors", &[("A+", 0, 0), ("A-", 1, 0), ("B+", 2, 0), ("B-", 3, 0)],
        (-2.6, -9., 5.6, -0.6), &[], None),
    spec!(StepperDriver, "Stepper driver", "Motors", &[
        ("EN", 0, 0), ("MS1", 1, 0), ("MS2", 2, 0), ("MS3", 3, 0), ("RST", 4, 0), ("SLP", 5, 0), ("STEP", 6, 0), ("DIR", 7, 0),
        ("VMOT", 0, 5), ("GND", 1, 5), ("2B", 2, 5), ("2A", 3, 5), ("1A", 4, 5), ("1B", 5, 5), ("VDD", 6, 5), ("GND", 7, 5),
    ], (-0.6, -0.6, 7.6, 5.6), &[
        m("A4988", &[], Device::Steps { least: 8., most: 35. }),
        m("DRV8825", &["EN", "M0", "M1", "M2", "RST", "SLP", "STEP", "DIR", "VMOT", "GND", "B2", "B1", "A1", "A2", "FLT", "GND"],
            Device::Steps { least: 8.2, most: 45. }),
    ], None),
    spec!(GearedStepper, "Stepper 28BYJ-48 with driver", "Motors",
        &[("IN1", 0, 0), ("IN2", 1, 0), ("IN3", 2, 0), ("IN4", 3, 0), ("GND", 4, 0), ("VCC", 5, 0)], (-1., -11., 6., -0.6), &[], None),
    spec!(Servo, "Servo", "Motors", &[("GND", 0, 0), ("V+", 1, 0), ("SIG", 2, 0)], (-2., -7., 4., -0.8), &[], None),
    spec!(Esc, "ESC for brushless motor", "Motors",
        &[("BAT+", 0, 0), ("BAT-", 0, 2), ("U", 8, 0), ("V", 8, 1), ("W", 8, 2), ("SIG", 3, 5), ("GND", 4, 5)],
        (0.8, -1., 7.2, 3.6), &[], None),
    spec!(Brushless, "Brushless motor", "Motors", &[("U", 0, 0), ("V", 0, 1), ("W", 0, 2)], (1.2, -2.5, 8.2, 4.5), &[],
        v("Speed constant", "KV", 100., 3000., 1000., false)),
    // Leg 1 is at the lower left, and they are numbered against the clock.
    spec!(Gates, "Logic gates", "Logic", &[
        ("1A", 0, 0), ("1B", 1, 0), ("1Y", 2, 0), ("2A", 3, 0), ("2B", 4, 0), ("2Y", 5, 0), ("GND", 6, 0),
        ("3Y", 6, -3), ("3A", 5, -3), ("3B", 4, -3), ("4Y", 3, -3), ("4A", 2, -3), ("4B", 1, -3), ("VCC", 0, -3),
    ], (-0.6, -3.3, 6.6, 0.3), &[
        m("74HC00 NAND", &[], Device::Logic(Chip::hc(Function::Nand))),
        m("74HC02 NOR", &["1Y", "1A", "1B", "2Y", "2A", "2B", "GND", "3A", "3B", "3Y", "4A", "4B", "4Y", "VCC"], Device::Logic(Chip::hc(Function::Nor))),
        m("74HC04 NOT", INVERTER, Device::Logic(Chip::hc(Function::Not))),
        m("74HC08 AND", &[], Device::Logic(Chip::hc(Function::And))),
        m("74HC14 NOT, Schmitt trigger", INVERTER, Device::Logic(Chip { function: Function::Not, ttl: false, schmitt: true })),
        m("74HC32 OR", &[], Device::Logic(Chip::hc(Function::Or))),
        m("74HC86 XOR", &[], Device::Logic(Chip::hc(Function::Xor))),
        m("74AHCT125 level shifter", &["1OE", "1A", "1Y", "2OE", "2A", "2Y", "GND", "3Y", "3A", "3OE", "4Y", "4A", "4OE", "VCC"],
            Device::Logic(Chip { function: Function::Buffer, ttl: true, schmitt: false })),
    ], None),
    spec!(ShiftRegister, "Shift register", "Logic", &[
        ("QB", 0, 0), ("QC", 1, 0), ("QD", 2, 0), ("QE", 3, 0), ("QF", 4, 0), ("QG", 5, 0), ("QH", 6, 0), ("GND", 7, 0),
        ("QH'", 7, -3), ("SRCLR", 6, -3), ("SRCLK", 5, -3), ("RCLK", 4, -3), ("OE", 3, -3), ("SER", 2, -3), ("QA", 1, -3), ("VCC", 0, -3),
    ], (-0.6, -3.3, 7.6, 0.3), &[
        m("74HC595 with 8 outputs", &[], Device::Logic(Chip::hc(Function::ShiftOut))),
        m("74HCT595 with 8 outputs, 5 V", &[], Device::Logic(Chip { function: Function::ShiftOut, ttl: true, schmitt: false })),
        m("74HC165 with 8 inputs", &["SH/LD", "CLK", "E", "F", "G", "H", "QH'", "GND", "QH", "SER", "A", "B", "C", "D", "INH", "VCC"],
            Device::Logic(Chip::hc(Function::ShiftIn))),
    ], None),
    spec!(OpAmp, "Op-amp", "Analog chips", TWIN, EIGHT, &[
        m("LM358", &[], Device::Analog(analog::LM358)),
        m("MCP6002, reaches both supplies", &[], Device::Analog(analog::MCP6002)),
    ], None),
    spec!(Comparator, "Comparator", "Analog chips", TWIN, EIGHT, &[m("LM393", &[], Device::Analog(analog::LM393))], None),
    spec!(Timer, "Timer 555", "Analog chips", &[
        ("GND", 0, 0), ("TRIG", 1, 0), ("OUT", 2, 0), ("RST", 3, 0), ("CTRL", 3, -3), ("THR", 2, -3), ("DIS", 1, -3), ("VCC", 0, -3),
    ], EIGHT, &[
        m("NE555", &[], Device::Analog(analog::NE555)),
        m("TLC555, from 2 V", &[], Device::Analog(analog::TLC555)),
    ], None),
];

/// Two amplifiers in one chip.
const TWIN: &[(&str, i32, i32)] = &[
    ("1OUT", 0, 0), ("1IN-", 1, 0), ("1IN+", 2, 0), ("GND", 3, 0), ("2IN+", 3, -3), ("2IN-", 2, -3), ("2OUT", 1, -3), ("VCC", 0, -3),
];
const EIGHT: (f32, f32, f32, f32) = (-0.6, -3.3, 3.6, 0.3);
const INVERTER: &[&str] = &["1A", "1Y", "2A", "2Y", "3A", "3Y", "GND", "4Y", "4A", "5Y", "5A", "6Y", "6A", "VCC"];

impl Kind {
    pub fn spec(self) -> &'static Spec {
        if let Kind::Own(own) = self {
            return &own.design().spec;
        }
        SPECS.iter().find(|s| s.kind == self).expect("every kind has a spec")
    }

    /// Live values beyond `Spec::value`, for parts with several.
    pub fn more(self) -> &'static [Value] {
        match self {
            Kind::MotionSensor => MOVES,
            Kind::LineSensor => THRESHOLD,
            Kind::LineArray => LINE_WIDTH,
            Kind::LaserSensor => TARGET,
            Kind::Generator => crate::generator::DIALS,
            Kind::Coil => COIL,
            Kind::Battery => crate::power::DIALS,
            Kind::DcMotor => crate::motor::DIALS,
            Kind::EncoderMotor => crate::motor::ENCODER_DIALS,
            Kind::Own(own) => &own.design().dials,
            _ => &[],
        }
    }

    pub fn columns(self) -> Option<i32> {
        match self {
            Kind::Breadboard => Some(30),
            Kind::LongBreadboard => Some(63),
            _ => None,
        }
    }
}

/// Vertical positions of breadboard holes: rail pair, a-e, f-j, rail pair.
pub const HOLE_ROWS: [i32; 14] = [0, 1, 3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 16, 17];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub id: u32,
    pub kind: Kind,
    pub x: i32,
    pub y: i32,
    /// Quarter turns clockwise.
    #[serde(default)]
    pub turns: u8,
    #[serde(default)]
    pub model: usize,
    #[serde(default)]
    pub value: f64,
    /// Values of `Kind::more` that were changed. Missing ones are at their default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<f64>,
    /// The names of the legs that the wires count by, for a part from a file, which may change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub legs: Vec<String>,
    /// And of its dials, which `more` counts by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knobs: Vec<String>,
    /// Fields written by a newer version, kept as they are.
    #[serde(flatten)]
    pub extra: Extra,
}

pub type Extra = serde_json::Map<String, serde_json::Value>;

/// One leg of a part, or one hole of a breadboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct End {
    pub part: u32,
    pub terminal: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub id: u32,
    pub a: End,
    pub b: End,
    /// Index into the wire palette.
    #[serde(default)]
    pub color: usize,
    #[serde(flatten)]
    pub extra: Extra,
}

pub const WIRE_COLORS: [u32; 7] = [0xe5534b, 0x2b2f33, 0xe8b93c, 0x4aa8ff, 0x58c27d, 0xe88a3c, 0xb98cf0];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Circuit {
    pub parts: Vec<Part>,
    pub wires: Vec<Wire>,
    /// Legs and holes that have lost contact in a simulation. Never saved.
    #[serde(skip)]
    pub open: Vec<End>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Height between the two pin rows, in grid units.
pub fn board_width(board: &Board) -> i32 {
    // As far apart as the sockets of an Uno.
    if let Shape::Plug(width) = board.shape { width } else { 19 }
}

impl Part {
    /// At the origin and with everything at its default.
    pub fn new(kind: Kind) -> Self {
        let value = kind.spec().value.map_or(0., |v| v.default);
        let legs = if let Kind::Own(own) = kind { own.names() } else { Vec::new() };
        let knobs = if let Kind::Own(own) = kind { own.dials.iter().map(|d| d.label.to_string()).collect() } else { Vec::new() };
        Part { id: 0, kind, x: 0, y: 0, turns: 0, model: 0, value, more: Vec::new(), legs, knobs, extra: Extra::new() }
    }

    pub fn model(&self) -> Option<&'static Model> {
        let models = self.kind.spec().models;
        models.get(self.model).or(models.first())
    }

    pub fn device(&self) -> Device {
        self.model().map_or(Device::None, |m| m.device)
    }

    /// Outline before rotation. Text displays come in two sizes.
    pub fn body(&self) -> (f32, f32, f32, f32) {
        if matches!(self.device(), Device::Text { rows: 4, .. }) { LARGE_LCD } else { self.kind.spec().body }
    }

    /// Everything that can be changed while the circuit runs, with its setting.
    pub fn dials(&self) -> Vec<(Value, f64)> {
        let more = self.kind.more().iter().enumerate().map(|(i, v)| (*v, self.more.get(i).copied().unwrap_or(v.default)));
        let first = self.kind.spec().value.filter(|v| v.live).map(|v| (v, self.value));
        first.into_iter().chain(more).map(|(v, x)| (v, x.clamp(v.min, v.max))).collect()
    }

    /// How dark the ground is under each sensor of a line sensor array, 0 to 1.
    /// They are 9.525 mm apart, and each sees a spot of about 6 mm.
    pub fn darkness(&self) -> [f64; 8] {
        let dial = |i: usize| self.dials().get(i).map_or(0., |d| d.1);
        let (at, width) = (dial(0), dial(1));
        std::array::from_fn(|i| {
            let away = ((i as f64 - 3.5) * 9.525 - at).abs();
            ((width / 2. - away) / 6. + 0.5).clamp(0., (width / 6.).min(1.))
        })
    }

    /// Sets a dial by its position in `dials`, within its range.
    pub fn set_dial(&mut self, ix: usize, to: f64) {
        let Some((v, _)) = self.dials().get(ix).copied() else { return };
        let to = to.clamp(v.min, v.max);
        let extra = ix as i32 - self.kind.spec().value.is_some_and(|v| v.live) as i32;
        if extra < 0 {
            self.value = to;
        } else {
            let defaults = self.kind.more().iter().map(|v| v.default);
            self.more.extend(defaults.skip(self.more.len()));
            self.more[extra as usize] = to;
        }
    }

    pub fn terminal_count(&self, board: &Board) -> usize {
        match (self.kind, self.kind.columns()) {
            (_, Some(cols)) => cols as usize * HOLE_ROWS.len(),
            (Kind::Board, _) => board.pads().count(),
            _ => self.kind.spec().terminals.len(),
        }
    }

    fn local(&self, t: usize, board: &Board) -> (i32, i32) {
        if self.kind.columns().is_some() {
            return ((t / HOLE_ROWS.len()) as i32, HOLE_ROWS[t % HOLE_ROWS.len()]);
        }
        if self.kind == Kind::Board {
            // The pinout turned a quarter: its right column becomes the top row.
            let (n, m) = (board.right.len(), board.left.len());
            return match t {
                t if t < n => (t as i32, 0),
                // Both rows of an Arduino board end at the same edge.
                t if t < n + m => ((t - n + if board.is_shield() { n - m } else { 0 }) as i32, board_width(board)),
                t => ((n + 1 + (t - n - m) % 2) as i32, ((t - n - m) / 2) as i32),
            };
        }
        self.kind.spec().terminals.get(t).map_or((0, 0), |t| (t.1, t.2))
    }

    pub fn position(&self, t: usize, board: &Board) -> (i32, i32) {
        let (x, y) = self.local(t, board);
        let (x, y) = match self.turns % 4 {
            0 => (x, y),
            1 => (-y, x),
            2 => (-x, -y),
            _ => (y, -x),
        };
        (self.x + x, self.y + y)
    }

    pub fn terminal_name(&self, t: usize, board: &Board) -> String {
        if self.kind.columns().is_some() {
            let row = ["+", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "+", "-"][t % HOLE_ROWS.len()];
            return format!("{row}{}", t / HOLE_ROWS.len() + 1);
        }
        if self.kind == Kind::Board {
            return board_pad(board, t).map_or(String::new(), |p| board.pad_name(p));
        }
        self.leg(t).into()
    }

    /// The name of a leg of a part that is neither a board nor a breadboard.
    fn leg(&self, t: usize) -> &'static str {
        let legs = self.model().map_or(&[][..], |m| m.legs);
        legs.get(t).copied().or(self.kind.spec().terminals.get(t).map(|t| t.0)).unwrap_or("")
    }

    /// Finds a terminal by name, such as `G` or `AIN1`.
    pub fn terminal(&self, name: &str, board: &Board) -> Option<usize> {
        let count = self.terminal_count(board);
        if self.kind == Kind::Board || self.kind.columns().is_some() {
            return (0..count).find(|t| self.terminal_name(*t, board) == name);
        }
        // The solver asks for every leg in every step, so without making a text for each.
        (0..count).find(|t| self.leg(*t) == name)
    }

    /// Outline after rotation: left, top, right, bottom, in grid units.
    pub fn bounds(&self, board: &Board) -> (f32, f32, f32, f32) {
        let (l, t, r, b) = match self.kind {
            Kind::Board if board.is_shield() => (-3.2, -1.2, board.right.len() as f32 + if board.tail.is_empty() { 0.8 } else { 3.7 }, board_width(board) as f32 + 1.2),
            Kind::Board => (-1.2, -0.7, board.left.len() as f32 + 0.2, board_width(board) as f32 + 0.7),
            _ => self.body(),
        };
        let turn = |x: f32, y: f32| match self.turns % 4 {
            0 => (x, y),
            1 => (-y, x),
            2 => (-x, -y),
            _ => (y, -x),
        };
        let ((x0, y0), (x1, y1)) = (turn(l, t), turn(r, b));
        let (x, y) = (self.x as f32, self.y as f32);
        (x + x0.min(x1), y + y0.min(y1), x + x0.max(x1), y + y0.max(y1))
    }
}

pub fn board_pad(board: &Board, t: usize) -> Option<Pad> {
    board.pads().nth(t)
}

/// Which terminals are electrically joined.
#[derive(Clone, Debug, Default)]
pub struct Nets {
    net: HashMap<End, usize>,
    pub count: usize,
}

impl Nets {
    pub fn of(&self, part: u32, terminal: usize) -> usize {
        self.net.get(&End { part, terminal }).copied().unwrap_or(usize::MAX)
    }
}

impl Circuit {
    pub const FILE: &'static str = "circuit.json";

    /// An empty circuit still shows the project's board, plugged into a breadboard.
    pub fn new(board: &Board) -> Self {
        let mut c = Self::default();
        c.add(Kind::Breadboard, 0, 0);
        match board.shape {
            Shape::Plug(9) => c.add(Kind::Board, 1, 4),
            Shape::Plug(_) => c.add(Kind::Board, 1, 6),
            Shape::Shield => c.add(Kind::Board, 3, -22),
        };
        c
    }

    pub fn load(root: &Path, board: &Board) -> anyhow::Result<Self> {
        match crate::disk::read_to_string(root.join(Self::FILE)) {
            Ok(s) => {
                let mut c: Self = serde_json::from_str(&s)
                    .map_err(|e| anyhow::anyhow!("circuit.json could not be read: {e}"))?;
                c.settle_ids();
                c.fit(&Shelf::of(root));
                c.prune(board);
                Ok(c)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::new(board)),
            Err(e) => Err(e.into()),
        }
    }

    /// Gives everything a number of its own that leaves room for more. A file that was
    /// written by hand or put together from two may have some twice.
    fn settle_ids(&mut self) {
        const MOST: u32 = 1 << 30;
        let mut seen = std::collections::HashSet::new();
        let clean = self.parts.iter().map(|p| p.id).chain(self.wires.iter().map(|w| w.id)).all(|id| id < MOST && seen.insert(id));
        if clean {
            return;
        }
        // Wires belong to the first part with a number.
        let mut new = HashMap::new();
        for (i, p) in self.parts.iter_mut().enumerate() {
            let id = i as u32 + 1;
            new.entry(p.id).or_insert(id);
            p.id = id;
        }
        let parts = self.parts.len() as u32;
        self.wires.retain_mut(|w| {
            let (Some(a), Some(b)) = (new.get(&w.a.part), new.get(&w.b.part)) else { return false };
            (w.a.part, w.b.part) = (*a, *b);
            true
        });
        for (i, w) in self.wires.iter_mut().enumerate() {
            w.id = parts + 1 + i as u32;
        }
    }

    /// Wires in the text of a circuit file, including those `load` drops.
    pub fn count_wires(text: &str) -> usize {
        serde_json::from_str::<Self>(text).map_or(0, |c| c.wires.len())
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        crate::disk::write(root.join(Self::FILE), serde_json::to_string_pretty(self)? + "\n")?;
        Ok(())
    }

    /// Drops wires that point at legs which no longer exist, for example after
    /// switching to a smaller board.
    pub fn prune(&mut self, board: &Board) {
        let parts = &self.parts;
        let ok = |e: &End| parts.iter().any(|p| p.id == e.part && e.terminal < p.terminal_count(board));
        self.wires.retain(|w| ok(&w.a) && ok(&w.b));
    }

    /// Puts another board in the place of the old one. Wires on its pads go to the pads with the
    /// same names, or away. Those in the breadboard stay in their holes.
    pub fn change_board(&mut self, old: &Board, new: &Board) {
        let Some((ix, id)) = self.parts.iter().enumerate().find(|(_, p)| p.kind == Kind::Board).map(|(ix, p)| (ix, p.id)) else { return };
        let pads: Vec<Pad> = new.pads().collect();
        let mut used = Vec::new();
        let mut moved = |e: &mut End| {
            if e.part != id {
                return true;
            }
            let Some(pad) = board_pad(old, e.terminal) else { return false };
            // Several pads are GND. Two wires on two of them stay apart while there are enough.
            let same = |free: bool| (0..pads.len()).find(|t| pads[*t] == pad && !(free && used.contains(t)));
            let there = Some(e.terminal).filter(|t| pads.get(*t) == Some(&pad));
            let Some(to) = there.or_else(|| same(true)).or_else(|| same(false)) else { return false };
            used.push(to);
            e.terminal = to;
            true
        };
        self.wires.retain_mut(|w| moved(&mut w.a) && moved(&mut w.b));
        if old.is_shield() != new.is_shield() {
            let bench = self.parts.iter().find(|p| p.kind.columns().is_some()).map(|p| (p.x, p.y));
            let top = self.parts.iter().filter(|p| p.id != id).map(|p| p.bounds(new).1).fold(f32::MAX, f32::min);
            let board = &mut self.parts[ix];
            board.turns = 0;
            (board.x, board.y) = match (new.shape, bench) {
                (Shape::Shield, at) if top < f32::MAX => (at.map_or(board.x, |b| b.0 + 3), (top - 2.2).floor() as i32 - board_width(new)),
                (Shape::Plug(width), Some((x, y))) => (x + 1, y + if width == 9 { 4 } else { 6 }),
                _ => (board.x, board.y),
            };
        }
        self.prune(new);
    }

    fn next_id(&self) -> u32 {
        self.parts.iter().map(|p| p.id).chain(self.wires.iter().map(|w| w.id)).max().unwrap_or(0) + 1
    }

    pub fn add(&mut self, kind: Kind, x: i32, y: i32) -> u32 {
        let id = self.next_id();
        self.parts.push(Part { id, x, y, ..Part::new(kind) });
        id
    }

    pub fn connect(&mut self, a: End, b: End, color: usize) -> bool {
        let same = |w: &Wire| (w.a, w.b) == (a, b) || (w.a, w.b) == (b, a);
        if a == b || self.wires.iter().any(same) {
            return false;
        }
        let id = self.next_id();
        self.wires.push(Wire { id, a, b, color, extra: Extra::new() });
        true
    }

    /// Removes a part with its wires, or a single wire.
    pub fn remove(&mut self, id: u32) {
        self.parts.retain(|p| p.id != id);
        self.wires.retain(|w| w.id != id && w.a.part != id && w.b.part != id);
    }

    pub fn part(&self, id: u32) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }

    pub fn part_mut(&mut self, id: u32) -> Option<&mut Part> {
        self.parts.iter_mut().find(|p| p.id == id)
    }

    pub fn board_part(&self) -> Option<&Part> {
        self.parts.iter().find(|p| p.kind == Kind::Board)
    }

    pub fn end_position(&self, e: End, board: &Board) -> Option<(i32, i32)> {
        Some(self.part(e.part)?.position(e.terminal, board))
    }

    /// The leg or hole at a grid point. Legs win over the holes they sit in.
    pub fn end_at(&self, x: i32, y: i32, board: &Board) -> Option<End> {
        let hit = |p: &Part| {
            (0..p.terminal_count(board)).find(|t| p.position(*t, board) == (x, y)).map(|terminal| End { part: p.id, terminal })
        };
        let (boards, legs): (Vec<&Part>, Vec<&Part>) = self.parts.iter().partition(|p| p.kind.columns().is_some());
        legs.into_iter().rev().chain(boards.into_iter().rev()).find_map(hit)
    }

    /// Moves a part to the first free place right of or below everything else.
    pub fn set_aside(&mut self, id: u32, board: &Board) {
        let Some(mut p) = self.part(id).cloned() else { return };
        for (y, x) in (0..24).flat_map(|r| (0..14).map(move |c| (8 + r * 5, 36 + c * 8))) {
            (p.x, p.y) = (x, y);
            if self.is_free(&p, board) {
                break;
            }
        }
        if let Some(place) = self.part_mut(id) {
            *place = p;
        }
    }

    /// Whether nothing else is where this part is or would be, with a little space around it.
    pub fn is_free(&self, p: &Part, board: &Board) -> bool {
        // Legs stick out of the body of some parts.
        let outline = |p: &Part| {
            (0..p.terminal_count(board)).map(|t| p.position(t, board)).fold(p.bounds(board), |o, (x, y)| {
                let (x, y) = (x as f32, y as f32);
                (o.0.min(x), o.1.min(y), o.2.max(x), o.3.max(y))
            })
        };
        let a = outline(p);
        self.parts.iter().filter(|q| q.id != p.id).map(outline).all(|b| a.0 >= b.2 + 1. || b.0 >= a.2 + 1. || a.1 >= b.3 + 1. || b.1 >= a.3 + 1.)
    }

    /// The parts that move with `id`: a breadboard carries whatever is plugged into it.
    pub fn carried(&self, id: u32, board: &Board) -> Vec<u32> {
        let Some(base) = self.part(id).filter(|p| p.kind.columns().is_some()) else { return vec![id] };
        let holes: std::collections::HashSet<_> =
            (0..base.terminal_count(board)).map(|t| base.position(t, board)).collect();
        let plugged = self.parts.iter().filter(|p| {
            p.kind.columns().is_none() && (0..p.terminal_count(board)).any(|t| holes.contains(&p.position(t, board)))
        });
        std::iter::once(id).chain(plugged.map(|p| p.id)).collect()
    }

    pub fn nets(&self, board: &Board) -> Nets {
        fn root(up: &mut [usize], mut i: usize) -> usize {
            while up[i] != i {
                up[i] = up[up[i]];
                i = up[i];
            }
            i
        }
        let mut index: HashMap<End, usize> = HashMap::new();
        let mut up: Vec<usize> = Vec::new();
        let mut holes: HashMap<(i32, i32), usize> = HashMap::new();
        for p in &self.parts {
            let mut strips: HashMap<(i32, i32), usize> = HashMap::new();
            for t in 0..p.terminal_count(board) {
                let i = up.len();
                up.push(i);
                index.insert(End { part: p.id, terminal: t }, i);
                if p.kind.columns().is_some() {
                    let row = t % HOLE_ROWS.len();
                    // Rails run the whole length; the rest joins in fives.
                    let strip = match row {
                        0 | 1 | 12 | 13 => (-1, row as i32),
                        2..=6 => ((t / HOLE_ROWS.len()) as i32, 0),
                        _ => ((t / HOLE_ROWS.len()) as i32, 1),
                    };
                    up[i] = *strips.entry(strip).or_insert(i);
                    holes.insert(p.position(t, board), i);
                }
            }
        }
        let mut joins: Vec<(usize, usize)> = Vec::new();
        let lost = |e: &End| self.open.contains(e);
        for p in self.parts.iter().filter(|p| p.kind.columns().is_none()) {
            for t in 0..p.terminal_count(board) {
                if let Some(h) = holes.get(&p.position(t, board)) && !lost(&End { part: p.id, terminal: t }) && !self.open.iter().any(|e| index.get(e) == Some(h)) {
                    joins.push((index[&End { part: p.id, terminal: t }], *h));
                }
            }
        }
        joins.extend(self.wires.iter().filter(|w| !lost(&w.a) && !lost(&w.b)).filter_map(|w| Some((*index.get(&w.a)?, *index.get(&w.b)?))));
        // All ground pads of a board, and equal supply pads, are one net.
        if let Some(b) = self.board_part() {
            let mut first: HashMap<String, usize> = HashMap::new();
            for t in 0..b.terminal_count(board) {
                let i = index[&End { part: b.id, terminal: t }];
                let name = b.terminal_name(t, board);
                joins.push((i, *first.entry(if name == "IOREF" { board.rail().into() } else { name }).or_insert(i)));
            }
        }
        for p in self.parts.iter().filter(|p| p.kind == Kind::MotorDriver) {
            for t in [10, 15] {
                joins.push((index[&End { part: p.id, terminal: 7 }], index[&End { part: p.id, terminal: t }]));
            }
        }
        for (a, b) in joins {
            let (a, b) = (root(&mut up, a), root(&mut up, b));
            up[a] = b;
        }
        let mut names: HashMap<usize, usize> = HashMap::new();
        let mut net = HashMap::with_capacity(index.len());
        for (end, i) in index {
            let r = root(&mut up, i);
            let n = names.len();
            net.insert(end, *names.entry(r).or_insert(n));
        }
        Nets { net, count: names.len() }
    }

    /// Whether two holes of one breadboard are joined inside it.
    pub fn same_strip(&self, a: usize, b: usize) -> bool {
        let rows = HOLE_ROWS.len();
        let strip = |t: usize| match t % rows {
            row @ (0 | 1 | 12 | 13) => (usize::MAX, row),
            row => (t / rows, usize::from(row > 6)),
        };
        strip(a) == strip(b)
    }

    /// The leg that sits in the same row of five holes, or on the same rail. The board first.
    pub fn end_strip(&self, hole: End, board: &Board) -> Option<End> {
        let base = self.part(hole.part).filter(|p| p.kind.columns().is_some())?;
        let same: std::collections::HashSet<_> = (0..base.terminal_count(board)).filter(|t| self.same_strip(*t, hole.terminal)).map(|t| base.position(t, board)).collect();
        let legs = self.parts.iter().filter(|p| p.kind.columns().is_none())
            .flat_map(|p| (0..p.terminal_count(board)).map(move |t| (p, t))).filter(|(p, t)| same.contains(&p.position(*t, board)));
        legs.min_by_key(|(p, _)| p.kind != Kind::Board).map(|(p, terminal)| End { part: p.id, terminal })
    }

    /// The hole beside a board pad that stays free, so a wire can go there. Boards that lie
    /// beside the breadboard have sockets of their own.
    fn beside(&self, name: &str, board: &Board) -> Option<End> {
        let b = self.board_part()?;
        let t = b.terminal(name, board)?;
        self.at_pad(b, t, board)
    }

    pub fn at_pad(&self, b: &Part, t: usize, board: &Board) -> Option<End> {
        if board.is_shield() {
            return Some(End { part: b.id, terminal: t });
        }
        let (x, y) = b.position(t, board);
        let out = if t < board.right.len() { -1 } else { 1 };
        self.end_at(x, y + out, board)
    }

    /// The circuit a template's comments describe.
    pub fn starter(template: Template, board: &Board) -> Self {
        let mut c = Self::new(board);
        let s = board.suggested;
        let g = |n: u8| board.pin(n);
        // Chips that talk to the board take the volts of its logic.
        let rail = board.rail();
        let tolerant = rail == "5V";
        let (red, black, yellow, blue, green, orange, violet) = (0, 1, 2, 3, 4, 5, 6);
        // (part, terminal) to board pad.
        let pad = |c: &mut Self, part: u32, term: &str, pad: &str, color| {
            let a = c.part(part).and_then(|p| p.terminal(term, board));
            if let (Some(terminal), Some(b)) = (a, c.beside(pad, board)) {
                c.connect(End { part, terminal }, b, color);
            }
        };
        let join = |c: &mut Self, a: (u32, &str), b: (u32, &str), color| {
            let end = |c: &Self, (part, term): (u32, &str)| {
                Some(End { part, terminal: c.part(part)?.terminal(term, board)? })
            };
            if let (Some(a), Some(b)) = (end(c, a), end(c, b)) {
                c.connect(a, b, color);
            }
        };
        match template {
            // The builder adds its parts, and the other one has them in a schematic.
            Template::Robot | Template::Circuit => {}
            Template::Blink | Template::Web | Template::RustBlink => {
                if template == Template::Blink && !matches!(board.led, Led::None) {
                    return c;
                }
                let r = c.add(Kind::Resistor, 34, 6);
                let led = c.add(Kind::Led, 41, 6);
                pad(&mut c, r, "1", &g(s.led), yellow);
                join(&mut c, (r, "2"), (led, "A"), yellow);
                pad(&mut c, led, "K", "GND", black);
            }
            Template::MotorPid => {
                let d = c.add(Kind::MotorDriver, 36, 5);
                let motor = c.add(Kind::EncoderMotor, 51, 8);
                let bat = c.add(Kind::Battery, 40, 17);
                for (t, p, color) in [("PWMA", g(s.pwm), yellow), ("AIN1", g(s.dir_a), blue), ("AIN2", g(s.dir_b), green),
                    ("STBY", rail.into(), red), ("VCC", rail.into(), red)] {
                    pad(&mut c, d, t, &p, color);
                }
                pad(&mut c, d, "GND", "GND", black);
                for (t, p, color) in [("A", g(s.enc_a), orange), ("B", g(s.enc_b), violet), ("VCC", rail.into(), red),
                    ("GND", "GND".into(), black)] {
                    pad(&mut c, motor, t, &p, color);
                }
                join(&mut c, (d, "AO1"), (motor, "M+"), orange);
                join(&mut c, (d, "AO2"), (motor, "M-"), blue);
                join(&mut c, (bat, "+"), (d, "VM"), red);
                let gnd = End { part: d, terminal: 10 };
                c.connect(End { part: bat, terminal: 1 }, gnd, black);
            }
            Template::LineFollower | Template::CameraRobot => {
                let d = c.add(Kind::MotorDriver, 36, 5);
                let (left, right) = (c.add(Kind::DcMotor, 50, 8), c.add(Kind::DcMotor, 58, 8));
                let bat = c.add(Kind::Battery, 40, 17);
                c.part_mut(bat).unwrap().value = 5.0;
                for (t, p, color) in [("PWMA", g(s.pwm), yellow), ("PWMB", g(s.servo), orange), ("AIN1", rail.into(), red), ("BIN1", rail.into(), red),
                    ("AIN2", "GND".into(), black), ("BIN2", "GND".into(), black), ("STBY", rail.into(), red), ("VCC", rail.into(), red), ("GND", "GND".into(), black)] {
                    pad(&mut c, d, t, &p, color);
                }
                for (motor, a, b) in [(left, "AO1", "AO2"), (right, "BO1", "BO2")] {
                    join(&mut c, (d, a), (motor, "+"), orange);
                    join(&mut c, (d, b), (motor, "-"), blue);
                }
                join(&mut c, (bat, "+"), (d, "VM"), red);
                c.connect(End { part: bat, terminal: 1 }, End { part: d, terminal: 10 }, black);
                if template == Template::CameraRobot {
                    c.add(Kind::Camera, 24, 3);
                    return c;
                }
                // Middle, left and right, in the order in which a robot gets them.
                for (x, y, pin) in [(8, 30, s.dir_b), (1, 30, s.dir_a), (15, 30, s.enc_a)] {
                    let eye = c.add(Kind::LineSensor, x, y);
                    for (t, p, color) in [("VCC", rail.into(), red), ("GND", "GND".into(), black), ("DO", g(pin), violet)] {
                        pad(&mut c, eye, t, &p, color);
                    }
                }
                let sonar = c.add(Kind::Ultrasonic, 52, 19);
                join(&mut c, (bat, "+"), (sonar, "VCC"), red);
                join(&mut c, (bat, "-"), (sonar, "GND"), black);
                pad(&mut c, sonar, "TRIG", &g(s.trig), blue);
                if tolerant {
                    pad(&mut c, sonar, "ECHO", &g(s.enc_b), green);
                    return c;
                }
                let (r1, r2) = (c.add(Kind::Resistor, 48, 24), c.add(Kind::Resistor, 54, 24));
                c.part_mut(r1).unwrap().value = 1000.;
                c.part_mut(r2).unwrap().value = 2000.;
                join(&mut c, (sonar, "ECHO"), (r1, "1"), green);
                join(&mut c, (r1, "2"), (r2, "1"), green);
                pad(&mut c, r1, "2", &g(s.enc_b), green);
                join(&mut c, (r2, "2"), (bat, "-"), black);
            }
            Template::Rover => {
                let servo = c.add(Kind::Servo, 37, 8);
                let sonar = c.add(Kind::Ultrasonic, 52, 8);
                let bat = c.add(Kind::Battery, 42, 16);
                c.part_mut(bat).unwrap().value = 5.0;
                pad(&mut c, servo, "SIG", &g(s.servo), yellow);
                pad(&mut c, servo, "GND", "GND", black);
                join(&mut c, (bat, "+"), (servo, "V+"), red);
                join(&mut c, (bat, "-"), (servo, "GND"), black);
                join(&mut c, (bat, "+"), (sonar, "VCC"), red);
                join(&mut c, (bat, "-"), (sonar, "GND"), black);
                pad(&mut c, sonar, "TRIG", &g(s.trig), blue);
                if tolerant {
                    pad(&mut c, sonar, "ECHO", &g(s.echo), green);
                    return c;
                }
                // The divider brings the 5 V echo down to 3.3 V.
                let (r1, r2) = (c.add(Kind::Resistor, 48, 12), c.add(Kind::Resistor, 54, 12));
                c.part_mut(r1).unwrap().value = 1000.;
                c.part_mut(r2).unwrap().value = 2000.;
                join(&mut c, (sonar, "ECHO"), (r1, "1"), green);
                join(&mut c, (r1, "2"), (r2, "1"), green);
                pad(&mut c, r1, "2", &g(s.echo), green);
                join(&mut c, (r2, "2"), (bat, "-"), black);
            }
            Template::Verilog => {
                let n = c.add(Kind::Own(crate::own::read("counter.v", &crate::own::first_text("counter.v"), &[])), 36, 11);
                pad(&mut c, n, "VCC", rail, red);
                pad(&mut c, n, "GND", "GND", black);
                pad(&mut c, n, "clk", &g(s.pwm), yellow);
                pad(&mut c, n, "q[3]", &g(s.echo), blue);
                let mut last = None;
                for (i, leg) in ["q[3]", "q[2]", "q[1]", "q[0]"].into_iter().enumerate() {
                    let y = 3 + 4 * i as i32;
                    let (r, led) = (c.add(Kind::Resistor, 46, y), c.add(Kind::Led, 53, y));
                    join(&mut c, (n, leg), (r, "1"), green);
                    join(&mut c, (r, "2"), (led, "A"), green);
                    match last {
                        None => pad(&mut c, led, "K", "GND", black),
                        Some(before) => join(&mut c, (before, "K"), (led, "K"), black),
                    }
                    last = Some(led);
                }
            }
            Template::Sensor => {
                let p = c.add(Kind::Potentiometer, 36, 8);
                pad(&mut c, p, "1", "GND", black);
                pad(&mut c, p, "W", &g(s.analog), yellow);
                pad(&mut c, p, "2", rail, red);
            }
            Template::Level => {
                let above = if board.is_shield() { 30 } else { -3 };
                // Above the breadboard, where neither wires nor the sensor's sliders cover the display.
                let oled = c.add(Kind::Oled, 4, above);
                let motion = c.add(Kind::MotionSensor, 14, above);
                for part in [oled, motion] {
                    for (t, p, color) in [("VCC", rail.into(), red), ("GND", "GND".into(), black), ("SDA", g(s.sda), blue),
                        ("SCL", g(s.scl), yellow)] {
                        pad(&mut c, part, t, &p, color);
                    }
                }
            }
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BOARDS;

    #[test]
    fn another_board_takes_its_place_with_its_wires() {
        let of = |id| crate::board::by_id(id).unwrap();
        let (uno, mega, nano, devkit) = (of("arduino-uno"), of("arduino-mega"), of("arduino-nano"), &BOARDS[0]);
        let mut c = Circuit::new(uno);
        let led = c.add(Kind::Led, 40, 5);
        let id = c.board_part().unwrap().id;
        let end = |c: &Circuit, name: &str, b: &Board| End { part: id, terminal: c.part(id).unwrap().terminal(name, b).unwrap() };
        for (pad, leg) in [("D13", 0), ("GND", 1)] {
            let a = end(&c, pad, uno);
            assert!(c.connect(a, End { part: led, terminal: leg }, 0));
        }
        let names = |c: &Circuit, b: &Board| c.wires.iter().map(|w| c.part(id).unwrap().terminal_name(if w.a.part == id { w.a } else { w.b }.terminal, b)).collect::<Vec<_>>();
        let apart = |c: &Circuit, b: &Board| {
            let (x, y) = (c.part(id).unwrap().bounds(b), c.parts[0].bounds(b));
            x.3 < y.1
        };
        assert!(apart(&c, uno));
        c.change_board(uno, mega);
        assert!(names(&c, mega) == ["D13", "GND"] && apart(&c, mega));
        c.change_board(mega, nano);
        assert_eq!(names(&c, nano), ["D13", "GND"]);
        assert_eq!(c.part(id).unwrap().position(0, nano), Circuit::new(nano).board_part().unwrap().position(0, nano), "in the breadboard");
        c.change_board(nano, devkit);
        assert_eq!(names(&c, devkit), ["GPIO13", "GND"], "the code still says 13");
        c.change_board(devkit, uno);
        assert!(names(&c, uno) == ["D13", "GND"] && apart(&c, uno));
        c.change_board(uno, of("xiao-esp32s3"));
        assert_eq!(names(&c, of("xiao-esp32s3")), ["GND"], "it has no 13");
    }

    #[test]
    fn strips_join_and_the_gap_separates() {
        let b = &BOARDS[0];
        let mut c = Circuit::default();
        let bb = c.add(Kind::Breadboard, 0, 0);
        let r = c.add(Kind::Resistor, 2, 5); // legs in columns 3 and 7
        let n = c.nets(b);
        let hole = |col: usize, row: usize| n.of(bb, col * 14 + row);
        assert_eq!(n.of(r, 0), hole(2, 2));
        assert_eq!(n.of(r, 1), hole(6, 6));
        assert_ne!(hole(2, 6), hole(2, 7), "centre gap");
        assert_eq!(hole(0, 0), hole(29, 0), "rail");
        assert_ne!(hole(0, 0), hole(0, 1));
        assert_eq!(c.carried(bb, b), [bb, r]);
    }

    #[test]
    fn rotation_keeps_the_origin_and_removal_cleans_wires() {
        let b = &BOARDS[0];
        let mut c = Circuit::default();
        let r = c.add(Kind::Resistor, 5, 5);
        c.part_mut(r).unwrap().turns = 1;
        assert_eq!(c.part(r).unwrap().position(1, b), (5, 9));
        let l = c.add(Kind::Led, 0, 0);
        assert!(c.connect(End { part: r, terminal: 0 }, End { part: l, terminal: 0 }, 0));
        assert!(!c.connect(End { part: l, terminal: 0 }, End { part: r, terminal: 0 }, 0));
        c.remove(l);
        assert!(c.wires.is_empty());
    }

    #[test]
    fn boards_plug_in_without_shorting_their_rows() {
        for b in BOARDS {
            let c = Circuit::new(b);
            let p = c.board_part().unwrap();
            let n = c.nets(b);
            let mut seen: HashMap<usize, String> = HashMap::new();
            for t in 0..p.terminal_count(b) {
                let name = p.terminal_name(t, b);
                let old = seen.entry(n.of(p.id, t)).or_insert(name.clone());
                // IOREF is a second name for the rail that the chip runs on.
                let rail = |n: &str| if n == "IOREF" { b.rail().to_string() } else { n.to_string() };
                assert_eq!(rail(old), rail(&name), "{} shorts pads", b.id);
            }
        }
    }

    #[test]
    fn chips_sit_across_the_gap_of_a_breadboard() {
        let b = &BOARDS[0];
        for (kind, legs) in [(Kind::Gates, 14), (Kind::ShiftRegister, 16), (Kind::OpAmp, 8), (Kind::Comparator, 8), (Kind::Timer, 8)] {
            let mut c = Circuit::new(b);
            c.parts.retain(|p| p.kind == Kind::Board);
            let board = c.add(Kind::Breadboard, 0, 0);
            let p = c.add(kind, 5, 10);
            assert_eq!(c.part(p).unwrap().terminal_count(b), legs);
            let n = c.nets(b);
            let mut nets: Vec<usize> = (0..legs).map(|t| n.of(p, t)).collect();
            let rows = |t: usize| (0..c.part(board).unwrap().terminal_count(b)).filter(|h| n.of(board, *h) == n.of(p, t)).count();
            assert!((0..legs).all(|t| rows(t) == 5), "{kind:?}: a leg is in no hole");
            nets.sort();
            nets.dedup();
            assert_eq!(nets.len(), legs, "{kind:?}: legs are joined");
        }
    }

    #[test]
    fn survives_json() {
        let c = Circuit::starter(Template::MotorPid, &BOARDS[0]);
        assert_eq!(serde_json::from_str::<Circuit>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
        assert_eq!(c.wires.len(), 14);
    }

    #[test]
    fn parts_of_a_group_stand_together_in_the_list() {
        let mut groups: Vec<_> = SPECS.iter().map(|s| s.group).collect();
        groups.dedup();
        let once: std::collections::HashSet<_> = groups.iter().collect();
        assert_eq!(once.len(), groups.len(), "a heading comes twice: {groups:?}");
    }

    #[test]
    fn dials_cover_every_live_value_and_older_files_still_load() {
        let old = r#"{"parts":[{"id":1,"kind":"potentiometer","x":0,"y":0,"value":30.0}],"wires":[]}"#;
        let mut c: Circuit = serde_json::from_str(old).unwrap();
        let text = serde_json::to_string(&c).unwrap();
        assert!(!text.contains("more"), "other parts are written as before: {text}");
        c.parts[0].set_dial(0, 80.);
        c.parts[0].set_dial(1, 5.);
        assert_eq!((c.parts[0].value, c.parts[0].dials().len()), (80., 1));

        let id = c.add(Kind::MotionSensor, 0, 0);
        let p = c.part_mut(id).unwrap();
        let set = |p: &Part| p.dials().iter().map(|d| d.1).collect::<Vec<_>>();
        assert_eq!(set(p), [0.; 4]);
        p.set_dial(0, 20.);
        p.set_dial(2, -9999.);
        assert_eq!(set(p), [20., 0., -360., 0.]);
        assert_eq!(serde_json::from_str::<Circuit>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn fields_of_a_newer_version_are_kept() {
        let text = r#"{"parts":[{"id":1,"kind":"led","x":2,"y":3,"tilt":[1,2.5]}],
            "wires":[{"id":2,"a":{"part":1,"terminal":0},"b":{"part":1,"terminal":1},"route":"flat"}],"format":9}"#;
        let c: Circuit = serde_json::from_str(text).unwrap();
        let old: serde_json::Value = serde_json::from_str(text).unwrap();
        let new = serde_json::to_value(&c).unwrap();
        for (pointer, want) in [("/parts/0/tilt", &old["parts"][0]["tilt"]), ("/wires/0/route", &old["wires"][0]["route"]), ("/format", &old["format"])] {
            assert_eq!(new.pointer(pointer), Some(want), "{pointer}");
        }
    }
}
