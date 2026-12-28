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
use crate::lcd::Backpack;
use crate::own;
use crate::world::place::Sense;
use mpu6050::Mpu6050;
use ssd1306::Ssd1306;
use std::collections::BTreeMap;
use std::sync::Arc;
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
    Text(Backpack),
    Own(Box<own::Chip>),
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
    /// Columns and rows of a text display.
    size: (u8, u8),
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
    /// Whether the circuit has a camera, and where it is in the robot's world.
    camera: bool,
    place: Option<std::sync::Arc<crate::world::Placed>>,
}

fn net(p: &Part, name: &str, nets: &Nets, board: &Board) -> usize {
    p.terminal(name, board).map_or(usize::MAX, |t| nets.of(p.id, t))
}

/// The address a part has as wired, or `None` if it is not an I2C part.
pub fn address(p: &Part, nets: &Nets, pads: &Pads, board: &Board) -> Option<u8> {
    match (p.kind, p.device()) {
        (_, Device::I2c { address }) => Some(address),
        (_, Device::Text { address, .. }) => address,
        (Kind::MotionSensor, _) => {
            let select = net(p, "AD0", nets, board);
            let high = select == net(p, "VCC", nets, board) || [pads.v3, pads.v5].contains(&Some(select));
            Some(if high { 0x69 } else { 0x68 })
        }
        (Kind::Own(own), _) => {
            // As far as the wires tell. A pin of the board may change it later.
            let net = |t: usize| nets.of(p.id, t);
            let ground = own.power.as_ref().map(|w| net(w.minus));
            let volts = (0..own.legs()).map(|t| match Some(net(t)) {
                n if n == ground => 0.,
                n if n == pads.v3 => 3.3,
                n if n == pads.v5 => 5.,
                _ => 0.,
            }).collect();
            let shown = own::Shown { volts, ..Default::default() };
            Some(own.i2c.as_ref()?.address(&shown, &own::settings(p)))
        }
        // Until the sketch gives it another one.
        (Kind::LaserSensor, _) => Some(vl53l0x::ADDRESS),
        _ => None,
    }
}

impl Bus {
    pub fn new(circuit: &Circuit, board: &'static Board) -> Self {
        let none = Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None, vin: None };
        let mut bus = Self { board, pads: none, modules: Vec::new(), gpio: BTreeMap::new(), driven: BTreeMap::new(), since: Instant::now(), clock: (0., 0., Instant::now()), asked: 0., camera: false, place: None };
        bus.set_circuit(circuit);
        bus
    }

    /// Takes edits while running. Chips that remain keep their registers.
    pub fn set_circuit(&mut self, circuit: &Circuit) {
        self.camera = circuit.parts.iter().any(|p| p.kind == Kind::Camera);
        let nets = circuit.nets(self.board);
        self.pads = pads(circuit, &nets, self.board);
        let mut old = std::mem::take(&mut self.modules);
        for p in &circuit.parts {
            // Code in a part runs here too, beside the chips, and needs no address.
            let code = matches!(p.kind, Kind::Own(own) if own.code.is_some());
            let Some(address) = address(p, &nets, &self.pads, self.board).or(code.then_some(0)) else { continue };
            let kept = old.iter().position(|m| m.part == p.id).map(|i| old.swap_remove(i));
            let (powered, fed, mut chip) = match kept {
                Some(m) => (m.powered, m.fed, m.chip),
                None if let Kind::Own(own) = p.kind => (false, false, Chip::Own(Box::new(own::Chip::new(own)))),
                None if p.kind == Kind::Oled => (false, false, Chip::Oled(Ssd1306::new())),
                None if p.kind == Kind::LaserSensor => (false, false, Chip::Laser(Vl53l0x::new(p.id))),
                None if p.kind == Kind::LcdI2c => (false, false, Chip::Text(Backpack::new())),
                None => (false, false, Chip::Motion(Mpu6050::new())),
            };
            let dial = |i: usize| p.dials().get(i).map_or(0., |d| d.1);
            match &mut chip {
                Chip::Oled(_) => {}
                Chip::Motion(m) => m.motion.aim(dial(0), dial(1), dial(2), dial(3) / 100.),
                Chip::Laser(m) => m.aim(dial(0), dial(1) / 100., dial(2) / 100.),
                Chip::Text(m) => m.contrast = dial(0) / 100.,
                Chip::Own(m) => {
                    if let Kind::Own(own) = p.kind {
                        m.set(own, own::settings(p));
                    }
                }
            }
            let at = |name| net(p, name, &nets, self.board);
            let gpio = |leg: usize| self.pads.gpio.iter().find(|(_, n)| **n == leg).map(|(g, _)| *g);
            let (sda, scl, ground) = match p.kind {
                Kind::Own(own) => {
                    let leg = |t: Option<usize>| t.map_or(usize::MAX, |t| nets.of(p.id, t));
                    (leg(own.i2c.as_ref().map(|b| b.sda)), leg(own.i2c.as_ref().map(|b| b.scl)), leg(own.power.as_ref().map(|w| w.minus)))
                }
                _ => (at("SDA"), at("SCL"), at("GND")),
            };
            self.modules.push(Module {
                part: p.id,
                sda,
                scl,
                grounded: self.pads.gnd == Some(ground),
                address,
                select: gpio(at("AD0")),
                shut: gpio(at("XSHUT")),
                powered,
                fed,
                size: if let Device::Text { columns, rows, .. } = p.device() { (columns, rows) } else { (0, 0) },
                chip,
            });
        }
    }

    /// The board restarts and lets go of its pins. The parts keep their power, and their registers.
    pub fn restart(&mut self) {
        self.driven.clear();
        for m in &mut self.modules {
            if let Chip::Text(c) = &mut m.chip {
                (c.missed, c.heard) = (None, false);
            }
        }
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
        let place = frame.place.clone();
        self.place.clone_from(&place);
        for m in &mut self.modules {
            if let Some(Sense::Dials(dials)) = place.as_ref().and_then(|p| p.senses.get(&m.part)) {
                let dial = |i: usize| dials.iter().find(|d| d.0 == i).map_or(0., |d| d.1);
                match &mut m.chip {
                    Chip::Motion(c) => c.motion.aim(dial(0), dial(1), dial(2), 0.),
                    Chip::Laser(c) => c.see(dial(0), dial(1) / 100.),
                    _ => {}
                }
            }
            let Some(state) = frame.parts.get_mut(&m.part) else { continue };
            let mut powered = state.volts as f64 > ENOUGH;
            if let Chip::Own(c) = &mut m.chip {
                // The engine knows what its file says about power.
                powered = state.level > 0. && c.fed(m.part, &frame.own);
            }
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
                    Chip::Text(c) => c.reset(),
                    Chip::Own(c) => c.reset(),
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
                Chip::Text(c) if powered => {
                    c.pass(dt);
                    let text = c.text(m.size, state.volts as f64);
                    (state.level, state.angle) = (text.light, if c.ready() { text.ink } else { -1. });
                    frame.texts.insert(m.part, Arc::new(text));
                }
                Chip::Text(_) => {}
                Chip::Own(c) => c.follow(m.part, &mut frame.own, dt, powered),
            }
            if let (Chip::Own(c), true) = (&m.chip, powered)
                && let Some(at) = c.unknown
            {
                frame.alerts.push((m.part, format!("The sketch reads register 0x{at:02X}, which the file of this part does not describe. It gets 0.")));
            }
            if let (Chip::Own(c), true) = (&m.chip, powered) {
                frame.alerts.extend(c.trouble().map(|t| (m.part, t)));
            }
            if let (Chip::Text(Backpack { heard: false, missed: Some(at), .. }), true) = (&m.chip, powered) {
                frame.alerts.push((m.part, format!("The sketch writes to address 0x{at:02X}, and this display has 0x{:02X}, so it shows nothing. Change the address in the sketch.", m.address)));
            }
            let trouble = match &m.chip {
                Chip::Oled(c) => c.trouble(),
                Chip::Motion(c) => c.trouble(),
                Chip::Laser(c) => c.doubled.then_some(
                    "Two laser sensors answered at the same address. Hold all but one off with XSHUT low, and give each its own address before the next one goes on."),
                Chip::Text(_) | Chip::Own(_) => None,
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

    /// What the chips of parts from files hold, for [`crate::engine::Engine::set_registers`].
    pub fn registers(&self) -> Vec<(u32, Vec<f64>)> {
        self.modules.iter().filter_map(|m| if let Chip::Own(c) = &m.chip { Some((m.part, c.registers().to_vec())) } else { None }).collect()
    }

    /// One transaction: writes, then reads after a repeated start.
    /// No chip has this address, so the camera's pictures come over it.
    pub const CAMERA: &str = "1000";
    pub fn see(&self, ask: &[u8], want: usize) -> (u8, Vec<u8>) {
        crate::world::eye::answer(self.place.as_deref(), self.camera, ask, want)
    }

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
            let own = match &m.chip {
                Chip::Laser(c) => c.address(),
                Chip::Own(c) => c.address(),
                _ => m.address | high as u8,
            };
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
                Chip::Text(c) => {
                    c.write(data);
                    vec![c.read(); want]
                }
                Chip::Own(c) => {
                    c.write(data, now);
                    if want == 0 {
                        Vec::new()
                    } else if let Some(bytes) = c.read(want, now) {
                        bytes
                    } else {
                        continue;
                    }
                }
            };
            // Chips sharing an address all pull the line down for their zeros.
            answer = Some(match answer {
                Some(old) => old.iter().zip(&bytes).map(|(a, b)| a & b).collect(),
                None => bytes,
            });
        }
        // Other addresses of such boards, but not those of small graphic displays.
        if answer.is_none() && !data.is_empty() && matches!(address, 0x20..=0x27 | 0x38..=0x3b | 0x3e | 0x3f) {
            for m in self.modules.iter_mut().filter(|m| (m.sda, m.scl) == (d, c)) {
                if let Chip::Text(c) = &mut m.chip {
                    c.missed = Some(address);
                }
            }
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
        let want = want.parse::<u32>().ok()? as usize;
        let (result, bytes) = if address == Self::CAMERA { self.see(&data?, want) } else { self.transfer(sda.parse().ok()?, scl.parse().ok()?, address.parse().ok()?, &data?, want.min(65535)) };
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
    fn text_displays_answer_and_a_wrong_address_is_explained() {
        let mut lcd = 0;
        let mut r = Rig::new(|c, b| {
            let esp = c.board_part().unwrap().id;
            lcd = c.add(Kind::LcdI2c, 60, 0);
            for (leg, pad) in [("VCC", "3V3"), ("GND", "GND"), ("SDA", "GPIO21"), ("SCL", "GPIO22")] {
                let (x, y) = (end(c, b, lcd, leg), end(c, b, esp, pad));
                assert!(c.connect(x, y, 0));
            }
        });
        assert_eq!(r.found(), [0x27, 0x3c, 0x68]);
        assert_eq!(r.settle().parts[&lcd].reading(Kind::LcdI2c).unwrap(), "not set up yet, light on");
        r.bus.transfer(21, 22, 0x3f, &[0], 0);
        let alerts = r.settle().alerts;
        assert!(alerts.len() == 1 && alerts[0].0 == lcd && alerts[0].1.contains("writes to address 0x3F, and this display has 0x27"), "{alerts:?}");
        // The light goes off, and the outputs can be read.
        assert_eq!(r.bus.transfer(21, 22, 0x27, &[0x52], 1), (OK, vec![0x52]));
        let f = r.settle();
        assert!(f.alerts.is_empty() && f.texts[&lcd].light == 0., "{:?}", f.alerts);
        r.c.part_mut(lcd).unwrap().model = 3;
        r.bus.set_circuit(&r.c.clone());
        assert_eq!(r.found(), [0x3c, 0x3f, 0x68]);
        assert_eq!((r.settle().texts[&lcd].columns, r.settle().texts[&lcd].rows), (20, 4));
        let (c, b) = (&mut r.c.clone(), r.b);
        unplug(c, b, Kind::LcdI2c, "GND");
        assert_eq!(Rig::new(|x, _| *x = c.clone()).found(), [0x3c, 0x68]);
    }

    #[test]
    fn requests_from_the_sketch_are_text() {
        let mut r = Rig::new(|_, _| {});
        assert_eq!(r.bus.answer("7 21 22 104 1 75").as_deref(), Some("7 0 68"));
        assert_eq!(r.bus.answer("8 21 22 80 0 ").as_deref(), Some("8 2 "));
        assert_eq!(r.bus.answer("nonsense"), None);
    }
}
