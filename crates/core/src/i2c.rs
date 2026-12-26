//! The I2C bus of a running sketch: which chips hear it, and what they answer.
//!
//! The engine only supplies power, as the volts across each part. Everything
//! digital happens here, so another engine needs to know nothing about I2C.

mod mpu6050;
mod ssd1306;
mod vl53l0x;

pub use ssd1306::Screen;

use crate::board::Board;
use crate::check::{Pads, pads};
use crate::clock::Instant;
use crate::circuit::{Circuit, Device, Kind, Nets, Part};
use crate::engine::{Frame, Pin};
use mpu6050::Mpu6050;
use ssd1306::Ssd1306;
use std::collections::BTreeMap;
use vl53l0x::Vl53l0x;

/// `Wire.endTransmission` results.
pub const OK: u8 = 0;
pub const NO_ANSWER: u8 = 2;
/// A line is held low, so the bus never becomes free.
pub const TIMEOUT: u8 = 5;

/// Below this neither chip starts.
const ENOUGH: f64 = 2.5;
/// Seconds that a transaction takes at least. ST's driver looks 200 times for a result and then
/// gives up, which on a chip is time enough for the usual measurements, also with a fast bus.
const SHORTEST: f64 = 1e-4;

enum Chip {
    Oled(Ssd1306),
    Motion(Mpu6050),
    Laser(Vl53l0x),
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
    /// A GPIO on XSHUT, which switches the part off.
    shut: Option<u8>,
    powered: bool,
    /// It has a supply, whether it is switched off or not.
    fed: bool,
    chip: Chip,
}

pub struct Bus {
    board: &'static Board,
    pads: Pads,
    modules: Vec<Module>,
    gpio: BTreeMap<u8, f64>,
    /// The levels that the sketch gives its pins, and for how many steps they count. The
    /// voltages come up to two steps later.
    driven: BTreeMap<u8, (bool, u32)>,
    since: Instant,
    /// Seconds that the circuit has run, the last step, and when that was.
    clock: (f64, f64, Instant),
    /// The same clock at the last transaction.
    asked: f64,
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
        // Until the sketch gives it another one.
        (Kind::LaserSensor, _) => Some(vl53l0x::ADDRESS),
        _ => None,
    }
}

impl Bus {
    pub fn new(circuit: &Circuit, board: &'static Board) -> Self {
        let none = Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None };
        let mut bus = Self { board, pads: none, modules: Vec::new(), gpio: BTreeMap::new(), driven: BTreeMap::new(), since: Instant::now(), clock: (0., 0., Instant::now()), asked: 0. };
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
            let (powered, fed, mut chip) = match kept {
                Some(m) => (m.powered, m.fed, m.chip),
                None if p.kind == Kind::Oled => (false, false, Chip::Oled(Ssd1306::new())),
                None if p.kind == Kind::LaserSensor => (false, false, Chip::Laser(Vl53l0x::new(p.id))),
                None => (false, false, Chip::Motion(Mpu6050::new())),
            };
            let dial = |i: usize| p.dials().get(i).map_or(0., |d| d.1);
            match &mut chip {
                Chip::Oled(_) => {}
                Chip::Motion(m) => m.motion.aim(dial(0), dial(1), dial(2), dial(3) / 100.),
                Chip::Laser(m) => m.aim(dial(0), dial(1) / 100., dial(2) / 100.),
            }
            let at = |name| net(p, name, &nets, self.board);
            let gpio = |leg: usize| self.pads.gpio.iter().find(|(_, n)| **n == leg).map(|(g, _)| *g);
            self.modules.push(Module {
                part: p.id,
                sda: at("SDA"),
                scl: at("SCL"),
                grounded: self.pads.gnd == Some(at("GND")),
                address,
                select: gpio(at("AD0")),
                shut: gpio(at("XSHUT")),
                powered,
                fed,
                chip,
            });
        }
    }

    /// The board restarts and lets go of its pins. The parts keep their power, and their registers.
    pub fn restart(&mut self) {
        self.driven.clear();
    }

    /// Takes what the sketch does with a pin at once. It may switch a part off and talk to
    /// another one within a step.
    pub fn pin(&mut self, gpio: u8, pin: Pin) {
        let level = match (pin, self.driven.get(&gpio)) {
            (Pin::Drive { duty, .. }, _) => (duty >= 0.5, u32::MAX),
            // The board of the part pulls the line up when the sketch lets go of it.
            (_, Some(_)) => (true, 2),
            _ => return,
        };
        self.driven.insert(gpio, level);
        for m in self.modules.iter_mut().filter(|m| m.shut == Some(gpio)) {
            if let Chip::Laser(c) = &mut m.chip {
                m.powered = m.fed && level.0;
                if !level.0 {
                    c.reset();
                }
            }
        }
    }

    /// Seconds on the circuit's clock, which a busy computer slows down.
    fn now(&self) -> f64 {
        let (at, step, since) = self.clock;
        at + since.elapsed().as_secs_f64().min(step)
    }

    /// Follows the engine by one step: takes the supply voltages from the frame
    /// and adds what the chips show to it.
    pub fn follow(&mut self, frame: &mut Frame, dt: f64) {
        self.gpio.clone_from(&frame.gpio);
        self.clock = (self.clock.0 + self.clock.1, dt, Instant::now());
        let now = self.clock.0;
        for m in &mut self.modules {
            let Some(state) = frame.parts.get_mut(&m.part) else { continue };
            let mut powered = state.volts as f64 > ENOUGH;
            if let Chip::Laser(_) = m.chip {
                // The engine says whether XSHUT is high.
                m.fed = powered;
                powered &= m.shut.and_then(|g| self.driven.get(&g)).map_or(state.level > 0., |d| d.0);
            }
            if powered && !m.powered {
                // Registers do not survive without power.
                match &mut m.chip {
                    Chip::Oled(c) => *c = Ssd1306::new(),
                    Chip::Motion(c) => c.reset(),
                    Chip::Laser(c) => c.reset(),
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
                Chip::Laser(c) => {
                    c.advance(now);
                    state.level = if !powered { 0. } else if c.measuring() { 1. } else { 0.5 };
                }
            }
            let trouble = match &m.chip {
                Chip::Oled(c) => c.trouble(),
                Chip::Motion(c) => c.trouble(),
                Chip::Laser(c) => c.doubled.then_some(
                    "Two laser sensors answered at the same address. Hold all but one off with XSHUT low, and give each its own address before the next one goes on."),
            };
            frame.alerts.extend(trouble.filter(|_| powered).map(|t| (m.part, t.to_string())));
        }
        self.driven.retain(|_, (_, steps)| {
            *steps -= (*steps < u32::MAX) as u32;
            *steps > 0
        });
    }

    /// The parts whose interrupt output is on, for [`crate::engine::Engine::hold_low`].
    pub fn low(&self) -> Vec<u32> {
        self.modules.iter().filter(|m| m.powered && matches!(&m.chip, Chip::Laser(c) if c.holds_low())).map(|m| m.part).collect()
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
        let now = self.now().max(self.asked + SHORTEST);
        self.asked = now;
        let hears = |m: &&mut Module| {
            let high = m.select.is_some_and(|g| gpio.get(&g).is_some_and(|v| *v > 2.));
            let own = if let Chip::Laser(c) = &m.chip { c.address() } else { m.address | high as u8 };
            m.powered && m.grounded && (m.sda, m.scl) == (d, c) && own == address
        };
        let mut answer: Option<Vec<u8>> = None;
        let lasers = self.modules.iter_mut().filter(hears).filter(|m| matches!(m.chip, Chip::Laser(_))).count();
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
                Chip::Laser(c) => {
                    // A bus scanner may well find several at one address.
                    c.doubled |= lasers > 1 && !data.is_empty();
                    c.write(data, now);
                    if want > 0 { c.read(want, now) } else { Vec::new() }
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

    /// Two laser sensors with XSHUT on GPIO16 and GPIO17.
    fn lasers() -> (Rig, [u32; 2]) {
        let mut ids = [0; 2];
        let r = Rig::new(|c, b| {
            let esp = c.board_part().unwrap().id;
            for (id, gpio) in ids.iter_mut().zip(["GPIO16", "GPIO17"]) {
                *id = c.add(Kind::LaserSensor, 60, 0);
                for (leg, pad) in [("VIN", "3V3"), ("GND", "GND"), ("SDA", "GPIO21"), ("SCL", "GPIO22"), ("XSHUT", gpio)] {
                    let (x, y) = (end(c, b, *id, leg), end(c, b, esp, pad));
                    assert!(c.connect(x, y, 0));
                }
            }
        });
        (r, ids)
    }
    const LOW: Pin = Pin::Drive { duty: 0., hz: 1000. };
    const HIGH: Pin = Pin::Drive { duty: 1., hz: 1000. };

    #[test]
    fn xshut_lets_several_laser_sensors_share_the_bus() {
        let (mut r, ids) = lasers();
        assert_eq!(r.found(), [0x29, 0x3c, 0x68]);
        assert!(r.settle().alerts.is_empty(), "looking for parts is no mistake");
        // All of it between two steps of the circuit.
        r.bus.pin(16, LOW);
        r.bus.pin(17, LOW);
        assert_eq!(r.found(), [0x3c, 0x68]);
        for (gpio, address) in [(16, 0x30), (17, 0x31)] {
            r.bus.pin(gpio, HIGH);
            assert_eq!(r.bus.transfer(21, 22, 0x29, &[0x8a, address], 0).0, OK);
        }
        assert_eq!(r.found(), [0x30, 0x31, 0x3c, 0x68]);
        // A step may still know the old levels, and here it knows no pins at all.
        let frame = r.settle();
        assert_eq!(r.found(), [0x30, 0x31, 0x3c, 0x68]);
        assert!(frame.alerts.is_empty() && frame.parts[&ids[0]].level == 0.5);
        // Off and on again: the address is the first one.
        r.bus.pin(17, LOW);
        assert_eq!(r.settle().parts[&ids[1]].level, 0.);
        // Letting go is enough, since the part pulls the line up.
        r.bus.pin(17, Pin::Input);
        assert_eq!(r.found(), [0x29, 0x30, 0x3c, 0x68]);
        (0..4).for_each(|_| drop(r.settle()));
        assert_eq!(r.found(), [0x29, 0x30, 0x3c, 0x68]);
        r.bus.restart();
        r.settle();
        assert_eq!(r.found(), [0x29, 0x30, 0x3c, 0x68], "a restarted board does not reset them");
    }

    #[test]
    fn laser_sensors_at_one_address_are_noticed() {
        let (mut r, ids) = lasers();
        r.bus.transfer(21, 22, 0x29, &[0xc0], 1);
        let alerts = r.settle().alerts;
        assert!(alerts.len() == 2 && alerts[0].0 == ids[0] && alerts[0].1.contains("same address"), "{alerts:?}");
    }

    #[test]
    fn a_laser_sensor_measures_with_its_dials_while_the_circuit_runs() {
        let (mut r, ids) = lasers();
        r.bus.pin(17, LOW);
        let get = |r: &mut Rig, at: u8, n: usize| r.bus.transfer(21, 22, 0x29, &[at], n).1;
        r.bus.transfer(21, 22, 0x29, &[0, 2], 0);
        assert_eq!(get(&mut r, 0x13, 1), [0], "not yet");
        for mm in [456u16, 789] {
            let mut c = r.c.clone();
            c.part_mut(ids[0]).unwrap().value = mm as f64;
            c.part_mut(ids[0]).unwrap().set_dial(2, 0.);
            r.bus.set_circuit(&c);
            (0..12).for_each(|_| drop(r.settle()));
            assert_eq!((get(&mut r, 0x13, 1), get(&mut r, 0x1e, 2)), (vec![4], mm.to_be_bytes().to_vec()));
            r.bus.transfer(21, 22, 0x29, &[0x0b, 1], 0);
        }
        assert_eq!(r.settle().parts[&ids[0]].level, 1.);
    }

    #[test]
    fn requests_from_the_sketch_are_text() {
        let mut r = Rig::new(|_, _| {});
        assert_eq!(r.bus.answer("7 21 22 104 1 75").as_deref(), Some("7 0 68"));
        assert_eq!(r.bus.answer("8 21 22 80 0 ").as_deref(), Some("8 2 "));
        assert_eq!(r.bus.answer("nonsense"), None);
    }
}
