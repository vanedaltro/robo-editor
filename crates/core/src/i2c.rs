//! The I2C bus of a running sketch: which chips hear it, and what they answer.
//!
//! The engine only supplies power, as the volts across each part. Everything
//! digital happens here, so another engine needs to know nothing about I2C.

mod mpu6050;
mod ssd1306;

pub use ssd1306::Screen;

use crate::board::Board;
use crate::check::{Pads, pads};
use crate::clock::Instant;
use crate::circuit::{Circuit, Device, Kind, Nets, Part};
use crate::engine::Frame;
use mpu6050::Mpu6050;
use ssd1306::Ssd1306;
use std::collections::BTreeMap;

/// `Wire.endTransmission` results.
pub const OK: u8 = 0;
pub const NO_ANSWER: u8 = 2;
/// A line is held low, so the bus never becomes free.
pub const TIMEOUT: u8 = 5;

/// Below this neither chip starts.
const ENOUGH: f64 = 2.5;

enum Chip {
    Oled(Ssd1306),
    Motion(Mpu6050),
}

struct Module {
    part: u32,
    sda: usize,
    scl: usize,
    /// Signals mean nothing without the ground they refer to.
    grounded: bool,
    address: u8,
    /// A GPIO on AD0, which chooses the address by its level.
    select: Option<u8>,
    powered: bool,
    chip: Chip,
}

pub struct Bus {
    board: &'static Board,
    pads: Pads,
    modules: Vec<Module>,
    gpio: BTreeMap<u8, f64>,
    since: Instant,
}

fn net(p: &Part, name: &str, nets: &Nets, board: &Board) -> usize {
    p.terminal(name, board).map_or(usize::MAX, |t| nets.of(p.id, t))
}

/// The address a part has as wired, or `None` if it is not an I2C part.
pub fn address(p: &Part, nets: &Nets, pads: &Pads, board: &Board) -> Option<u8> {
    match (p.kind, p.device()) {
        (_, Device::I2c { address }) => Some(address),
        (Kind::MotionSensor, _) => {
            let select = net(p, "AD0", nets, board);
            let high = select == net(p, "VCC", nets, board) || [pads.v3, pads.v5].contains(&Some(select));
            Some(if high { 0x69 } else { 0x68 })
        }
        _ => None,
    }
}

impl Bus {
    pub fn new(circuit: &Circuit, board: &'static Board) -> Self {
        let none = Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None };
        let mut bus = Self { board, pads: none, modules: Vec::new(), gpio: BTreeMap::new(), since: Instant::now() };
        bus.set_circuit(circuit);
        bus
    }

    /// Takes edits while running. Chips that remain keep their registers.
    pub fn set_circuit(&mut self, circuit: &Circuit) {
        let nets = circuit.nets(self.board);
        self.pads = pads(circuit, &nets, self.board);
        let mut old = std::mem::take(&mut self.modules);
        for p in &circuit.parts {
            let Some(address) = address(p, &nets, &self.pads, self.board) else { continue };
            let kept = old.iter().position(|m| m.part == p.id).map(|i| old.swap_remove(i));
            let (powered, mut chip) = match kept {
                Some(m) => (m.powered, m.chip),
                None if p.kind == Kind::Oled => (false, Chip::Oled(Ssd1306::new())),
                None => (false, Chip::Motion(Mpu6050::new())),
            };
            if let Chip::Motion(m) = &mut chip {
                let dial = |i: usize| p.dials().get(i).map_or(0., |d| d.1);
                m.motion.aim(dial(0), dial(1), dial(2), dial(3) / 100.);
            }
            let at = |name| net(p, name, &nets, self.board);
            let select = at("AD0");
            self.modules.push(Module {
                part: p.id,
                sda: at("SDA"),
                scl: at("SCL"),
                grounded: self.pads.gnd == Some(at("GND")),
                address,
                select: self.pads.gpio.iter().find(|(_, n)| **n == select).map(|(g, _)| *g),
                powered,
                chip,
            });
        }
    }

    /// Follows the engine by one step: takes the supply voltages from the frame
    /// and adds what the chips show to it.
    pub fn follow(&mut self, frame: &mut Frame, dt: f64) {
        self.gpio.clone_from(&frame.gpio);
        for m in &mut self.modules {
            let Some(state) = frame.parts.get_mut(&m.part) else { continue };
            let powered = state.volts as f64 > ENOUGH;
            if powered && !m.powered {
                // Registers do not survive without power.
                match &mut m.chip {
                    Chip::Oled(c) => *c = Ssd1306::new(),
                    Chip::Motion(c) => c.reset(),
                }
            }
            m.powered = powered;
            match &mut m.chip {
                Chip::Oled(c) if powered => {
                    let screen = c.screen();
                    state.level = screen.share_lit();
                    frame.screens.insert(m.part, screen);
                }
                Chip::Oled(_) => {}
                Chip::Motion(c) => {
                    c.motion.advance(dt);
                    state.level = if powered && c.awake() { 1. } else { 0. };
                }
            }
            let trouble = match &m.chip {
                Chip::Oled(c) => c.trouble(),
                Chip::Motion(c) => c.trouble(),
            };
            frame.alerts.extend(trouble.filter(|_| powered).map(|t| (m.part, t.to_string())));
        }
    }

    /// One transaction: writes, then reads after a repeated start.
    pub fn transfer(&mut self, sda: u8, scl: u8, address: u8, data: &[u8], want: usize) -> (u8, Vec<u8>) {
        // Without a pad there can be no wire, so nobody hears the pin.
        let (Some(&d), Some(&c)) = (self.pads.gpio.get(&sda), self.pads.gpio.get(&scl)) else {
            return (NO_ANSWER, Vec::new());
        };
        if d == c || [d, c].iter().any(|n| self.pads.gnd == Some(*n)) {
            return (TIMEOUT, Vec::new());
        }
        let (gpio, seconds) = (&self.gpio, self.since.elapsed().as_secs_f64());
        let hears = |m: &&mut Module| {
            let high = m.select.is_some_and(|g| gpio.get(&g).is_some_and(|v| *v > 2.));
            m.powered && m.grounded && (m.sda, m.scl) == (d, c) && (m.address | high as u8) == address
        };
        let mut answer: Option<Vec<u8>> = None;
        for m in self.modules.iter_mut().filter(hears) {
            let bytes = match &mut m.chip {
                Chip::Oled(c) => {
                    c.write(data);
                    vec![c.status(); want]
                }
                Chip::Motion(c) => {
                    c.write(data);
                    if want > 0 { c.read(want, seconds) } else { Vec::new() }
                }
            };
            // Chips sharing an address all pull the line down for their zeros.
            answer = Some(match answer {
                Some(old) => old.iter().zip(&bytes).map(|(a, b)| a & b).collect(),
                None => bytes,
            });
        }
        answer.map_or((NO_ANSWER, Vec::new()), |a| (OK, a))
    }

    /// Answers the sketch's `number sda scl address count data` with
    /// `number result data`, both with the data in hexadecimal.
    pub fn answer(&mut self, request: &str) -> Option<String> {
        let w: Vec<&str> = request.split(' ').collect();
        let [number, sda, scl, address, want, data] = w[..] else { return None };
        let data: Option<Vec<u8>> =
            (0..data.len() / 2).map(|i| u8::from_str_radix(data.get(2 * i..2 * i + 2)?, 16).ok()).collect();
        let want = want.parse::<u16>().ok()? as usize;
        let (result, bytes) = self.transfer(sda.parse().ok()?, scl.parse().ok()?, address.parse().ok()?, &data?, want);
        Some(format!("{number} {result} {}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::circuit::End;
    use crate::engine::Pin;
    use crate::project::Template;
    use crate::solve::World;

    /// The tilt level's circuit with its real supply voltages.
    struct Rig {
        c: Circuit,
        b: &'static Board,
        bus: Bus,
    }

    impl Rig {
        fn new(change: impl FnOnce(&mut Circuit, &Board)) -> Self {
            let b = by_id("esp32-devkit-v1").unwrap();
            let mut c = Circuit::starter(Template::Level, b);
            change(&mut c, b);
            let mut r = Self { bus: Bus::new(&c, b), c, b };
            r.settle();
            r
        }
        fn settle(&mut self) -> Frame {
            let mut w = World::new(self.c.clone(), self.b);
            let pins = [(21, Pin::PullUp), (22, Pin::PullUp)].into();
            let mut frame = w.step(&pins, 0.01).0;
            self.bus.follow(&mut frame, 0.01);
            frame
        }
        fn ping(&mut self, address: u8) -> u8 {
            self.bus.transfer(21, 22, address, &[], 0).0
        }
        fn found(&mut self) -> Vec<u8> {
            (1..127).filter(|a| self.ping(*a) == OK).collect()
        }
    }

    fn id(c: &Circuit, kind: Kind) -> u32 {
        c.parts.iter().find(|p| p.kind == kind).unwrap().id
    }
    fn end(c: &Circuit, b: &Board, part: u32, name: &str) -> End {
        End { part, terminal: c.part(part).unwrap().terminal(name, b).unwrap() }
    }
    fn unplug(c: &mut Circuit, b: &Board, kind: Kind, name: &str) {
        let e = end(c, b, id(c, kind), name);
        c.wires.retain(|w| w.a != e && w.b != e);
    }

    #[test]
    fn only_powered_parts_on_the_right_pins_answer() {
        assert_eq!(Rig::new(|_, _| {}).found(), [0x3c, 0x68]);
        assert_eq!(Rig::new(|c, b| unplug(c, b, Kind::Oled, "VCC")).found(), [0x68], "no power");
        assert_eq!(Rig::new(|c, b| unplug(c, b, Kind::Oled, "GND")).found(), [0x68], "no ground");
        assert_eq!(Rig::new(|c, b| unplug(c, b, Kind::MotionSensor, "SCL")).found(), [0x3c], "no clock");
        let mut r = Rig::new(|_, _| {});
        assert_eq!(r.bus.transfer(22, 21, 0x3c, &[], 0).0, NO_ANSWER, "swapped lines");
    }

    #[test]
    fn a_line_on_ground_hangs_the_bus() {
        let mut r = Rig::new(|c, b| {
            let (a, g) = (end(c, b, id(c, Kind::Oled), "SDA"), end(c, b, id(c, Kind::Oled), "GND"));
            c.connect(a, g, 0);
        });
        assert_eq!(r.ping(0x3c), TIMEOUT);
    }

    #[test]
    fn jumpers_change_the_addresses() {
        let mut r = Rig::new(|c, b| {
            let (oled, motion) = (id(c, Kind::Oled), id(c, Kind::MotionSensor));
            c.part_mut(oled).unwrap().model = 1;
            let (a, v) = (end(c, b, motion, "AD0"), end(c, b, motion, "VCC"));
            c.connect(a, v, 0);
        });
        assert_eq!(r.found(), [0x3d, 0x69]);
    }

    #[test]
    fn losing_power_clears_the_registers() {
        let mut r = Rig::new(|_, _| {});
        let read = |r: &mut Rig| r.bus.transfer(21, 22, 0x68, &[0x6b], 1).1;
        assert_eq!(read(&mut r), [0x40], "asleep after power-up");
        r.bus.transfer(21, 22, 0x68, &[0x6b, 0], 0);
        r.settle();
        assert_eq!(read(&mut r), [0]);
        let mut off = Frame::default();
        off.parts.insert(id(&r.c, Kind::MotionSensor), Default::default());
        r.bus.follow(&mut off, 0.01);
        assert_eq!(r.ping(0x68), NO_ANSWER);
        r.settle();
        assert_eq!(read(&mut r), [0x40]);
    }

    #[test]
    fn requests_from_the_sketch_are_text() {
        let mut r = Rig::new(|_, _| {});
        assert_eq!(r.bus.answer("7 21 22 104 1 75").as_deref(), Some("7 0 68"));
        assert_eq!(r.bus.answer("8 21 22 80 0 ").as_deref(), Some("8 2 "));
        assert_eq!(r.bus.answer("nonsense"), None);
    }
}
