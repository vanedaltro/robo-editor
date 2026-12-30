//! Things that break on purpose: a loose wire, an empty battery, a noisy sensor, a stuck motor.
//!
//! They belong to a running simulation and are never saved with the circuit. All of it follows
//! the simulated time, so a run with the same mishaps goes the same way again.

use crate::agent::{end_name, find_end, find_part, label};
use crate::board::Board;
use crate::circuit::{Circuit, End, Kind, Part};
use crate::engine::Engine;

/// Where a contact is lost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    Wire(u32),
    /// A leg of a part or a hole, with every wire and plug on it.
    Leg(End),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mishap {
    /// The contact comes and goes.
    Loose(Spot),
    /// No contact at all.
    Cut(Spot),
    /// A battery with this share of its charge left.
    Weak(u32, f64),
    /// A sensor that is off by up to this share of its range.
    Noisy(u32, f64),
    /// A motor whose shaft something holds.
    Stuck(u32),
}

const CHARGE: f64 = 0.2;
const NOISE: f64 = 0.05;
/// The words that begin each kind, for messages.
const WORDS: &str = "loose, cut, weak, noisy or stuck";

/// Even between 0 and 1, and always the same for the same numbers.
fn dice(seed: u64, throw: u64) -> f64 {
    let mut x = (seed << 32 ^ throw).wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x ^ x >> 31) as f64 / u64::MAX as f64
}

/// Whether a loose contact is open now. It has good and bad spells, as when a robot shakes.
fn open(seed: u64, time: f64) -> bool {
    let bad = dice(seed, (time / 0.7) as u64) < 0.5;
    dice(seed ^ 0x5eed, (time / 0.04) as u64) < if bad { 0.6 } else { 0.05 }
}

/// The dials of a sensor that are what it measures, and not how it is set.
fn measures(kind: Kind) -> usize {
    match kind {
        Kind::Ultrasonic | Kind::LaserSensor | Kind::LineSensor | Kind::LineArray | Kind::LightSensor | Kind::Potentiometer => 1,
        Kind::MotionSensor => 3,
        Kind::Own(own) => own.dials.len(),
        _ => 0,
    }
}

fn turns(kind: Kind) -> bool {
    matches!(kind, Kind::DcMotor | Kind::EncoderMotor | Kind::Stepper | Kind::GearedStepper | Kind::Servo | Kind::Brushless) || matches!(kind, Kind::Own(own) if own.is_motor())
}

/// The volts of a battery without load, and the ohms in it, when this share of the charge is left.
pub fn cell(volts: f64, charge: f64) -> (f64, f64) {
    let gone = 1. - charge.clamp(0., 1.);
    (volts * (1. - 0.22 * gone), 0.1 + 2. * gone)
}

/// A value as a noisy sensor sees it.
pub fn jitter(kind: Kind, part: u32, dial: usize, value: f64, amount: f64, time: f64) -> f64 {
    let Some((v, _)) = (dial < measures(kind)).then(|| Part::new(kind).dials().get(dial).copied()).flatten() else { return value };
    let throw = (time / 0.01).round() as u64 * 8 + dial as u64;
    (value + (dice(part as u64 ^ 0x4015e, throw) * 2. - 1.) * amount * (v.max - v.min)).clamp(v.min, v.max)
}

/// How dark a line sensor array finds the ground, when it is noisy.
pub fn blur(part: u32, dark: &mut [f64; 8], amount: f64, time: f64) {
    let throw = (time / 0.01).round() as u64 * 8;
    for (i, d) in dark.iter_mut().enumerate() {
        *d = (*d + (dice(part as u64 ^ 0xb1f2, throw + i as u64) * 2. - 1.) * amount * 2.).clamp(0., 1.);
    }
}

impl Mishap {
    /// Reads such as `loose motor3.M+`, `cut wire12`, `weak battery2 10%` or `stuck motor3`.
    pub fn parse(text: &str, c: &Circuit, board: &Board) -> Result<Self, String> {
        let text = text.trim();
        let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let rest = rest.trim();
        let word = word.to_lowercase();
        if !["loose", "cut", "weak", "noisy", "stuck"].contains(&word.as_str()) {
            return Err(format!("\"{text}\" does not begin with {WORDS}."));
        }
        if rest.is_empty() {
            return Err(format!("{word} needs a name after it, such as {}.", if matches!(word.as_str(), "loose" | "cut") { "wire12 or motor3.M+" } else { "motor3" }));
        }
        if matches!(word.as_str(), "loose" | "cut") {
            let spot = spot(rest, c, board)?;
            return Ok(if word == "cut" { Mishap::Cut(spot) } else { Mishap::Loose(spot) });
        }
        let (name, amount) = match rest.rsplit_once(char::is_whitespace) {
            Some((name, last)) => {
                let share = last.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()).filter(|n| (0. ..=100.).contains(n));
                (name.trim(), Some(share.ok_or_else(|| format!("After {name} comes a share from 0% to 100%, not {last}."))? / 100.))
            }
            None => (rest, None),
        };
        let p = find_part(c, name).map_err(|e| e.to_string())?;
        match word.as_str() {
            "weak" if p.kind == Kind::Battery => Ok(Mishap::Weak(p.id, amount.unwrap_or(CHARGE))),
            "weak" => Err(format!("{name} is not a battery, so it cannot be weak.")),
            "noisy" if measures(p.kind) > 0 => Ok(Mishap::Noisy(p.id, amount.unwrap_or(NOISE))),
            "noisy" => Err(format!("{name} measures nothing that could be noisy.")),
            _ if amount.is_some() => Err("stuck takes no share.".into()),
            _ if turns(p.kind) => Ok(Mishap::Stuck(p.id)),
            _ => Err(format!("{name} is not a motor, so it cannot be stuck.")),
        }
    }

    /// The same words that `parse` reads.
    pub fn text(&self, c: &Circuit, board: &Board) -> String {
        let name = |id: u32| c.part(id).map_or_else(|| format!("part{id}"), label);
        let at = |s: &Spot| match s {
            Spot::Wire(id) => format!("wire{id}"),
            Spot::Leg(e) => end_name(c, *e, board),
        };
        match self {
            Mishap::Loose(s) => format!("loose {}", at(s)),
            Mishap::Cut(s) => format!("cut {}", at(s)),
            Mishap::Weak(id, share) => format!("weak {} {:.0}%", name(*id), share * 100.),
            Mishap::Noisy(id, share) => format!("noisy {} {:.0}%", name(*id), share * 100.),
            Mishap::Stuck(id) => format!("stuck {}", name(*id)),
        }
    }

    /// What to call it beside the part or wire it belongs to.
    pub fn title(&self, c: &Circuit, board: &Board) -> String {
        let leg = |e: &End| c.part(e.part).map(|p| p.terminal_name(e.terminal, board)).unwrap_or_default();
        match self {
            Mishap::Loose(Spot::Wire(_)) => "Loose contact".into(),
            Mishap::Cut(Spot::Wire(_)) => "Broken wire".into(),
            Mishap::Loose(Spot::Leg(e)) => format!("Loose at {}", leg(e)),
            Mishap::Cut(Spot::Leg(e)) => format!("No contact at {}", leg(e)),
            Mishap::Weak(_, share) => format!("Only {:.0} % charged", share * 100.),
            Mishap::Noisy(..) => "Noisy".into(),
            Mishap::Stuck(_) => "Stuck".into(),
        }
    }

    /// The part or wire it belongs to.
    pub fn at(&self) -> u32 {
        match self {
            Mishap::Loose(Spot::Wire(id)) | Mishap::Cut(Spot::Wire(id)) => *id,
            Mishap::Loose(Spot::Leg(e)) | Mishap::Cut(Spot::Leg(e)) => e.part,
            Mishap::Weak(id, _) | Mishap::Noisy(id, _) | Mishap::Stuck(id) => *id,
        }
    }

    /// Whether what it breaks is still there.
    pub fn fits(&self, c: &Circuit) -> bool {
        c.part(self.at()).is_some() || c.wires.iter().any(|w| w.id == self.at())
    }

    /// What can go wrong with a part or wire, the likeliest first.
    pub fn of(c: &Circuit, id: u32, board: &Board) -> Vec<Self> {
        if c.wires.iter().any(|w| w.id == id) {
            return vec![Mishap::Loose(Spot::Wire(id)), Mishap::Cut(Spot::Wire(id))];
        }
        let Some(p) = c.part(id) else { return Vec::new() };
        // The wires of a board and a breadboard can be chosen by themselves.
        if p.kind == Kind::Board || p.kind.columns().is_some() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if p.kind == Kind::Battery {
            out.push(Mishap::Weak(id, CHARGE));
        }
        if measures(p.kind) > 0 {
            out.push(Mishap::Noisy(id, NOISE));
        }
        if turns(p.kind) {
            out.push(Mishap::Stuck(id));
        }
        let held = |e: End| {
            let at = c.end_position(e, board);
            c.wires.iter().any(|w| w.a == e || w.b == e) || c.parts.iter().filter(|b| b.kind.columns().is_some())
                .any(|b| (0..b.terminal_count(board)).any(|t| Some(b.position(t, board)) == at))
        };
        out.extend((0..p.terminal_count(board)).map(|terminal| End { part: id, terminal }).filter(|e| held(*e)).map(|e| Mishap::Loose(Spot::Leg(e))));
        out
    }
}

fn spot(name: &str, c: &Circuit, board: &Board) -> Result<Spot, String> {
    if let Some(id) = name.strip_prefix("wire").and_then(|n| n.parse::<u32>().ok()) {
        return c.wires.iter().find(|w| w.id == id).map(|w| Spot::Wire(w.id)).ok_or_else(|| format!("There is no {name}."));
    }
    let end = |n: &str| find_end(c, board, n.trim()).map_err(|e| e.to_string());
    if let Some((a, b)) = name.split_once(" to ") {
        let (a, b) = (end(a)?, end(b)?);
        let w = c.wires.iter().find(|w| (w.a, w.b) == (a, b) || (w.a, w.b) == (b, a));
        return w.map(|w| Spot::Wire(w.id)).ok_or_else(|| format!("There is no wire from {name}."));
    }
    Ok(Spot::Leg(end(name)?))
}

/// Keeps the circuit as it was drawn, and tells how it is right now.
#[derive(Default)]
pub struct Wear {
    whole: Option<Circuit>,
    list: Vec<Mishap>,
    time: f64,
    ticks: u64,
    open: Vec<bool>,
}

impl Wear {
    /// Takes an edit and new mishaps, then lets `dt` seconds pass. Returns the circuit when it is not
    /// the same as before.
    pub fn step(&mut self, edited: Option<Circuit>, mishaps: Option<(Circuit, Vec<Mishap>)>, world: &mut dyn Engine, dt: f64) -> Option<Circuit> {
        let mut new = edited.is_some();
        if let Some((whole, list)) = mishaps {
            new = true;
            world.set_mishaps(&list);
            (self.whole, self.list) = (Some(whole), list);
        }
        if self.list.is_empty() {
            // Mended just now, or never broken.
            let whole = self.whole.take();
            return edited.or(whole);
        }
        if edited.is_some() {
            self.whole = edited;
        }
        (self.time, self.ticks) = (self.time + dt, self.ticks + 1);
        let now: Vec<bool> = self.list.iter().map(|m| match m {
            Mishap::Cut(_) => true,
            Mishap::Loose(Spot::Wire(id)) => open(*id as u64, self.time),
            Mishap::Loose(Spot::Leg(e)) => open((e.part as u64) << 12 ^ e.terminal as u64 ^ 0x1e6000, self.time),
            _ => false,
        }).collect();
        // A sensor in a world gets its noise there, in every step.
        let noisy = self.list.iter().any(|m| matches!(m, Mishap::Noisy(..))) && self.ticks.is_multiple_of(3);
        if !new && !noisy && now == self.open {
            return None;
        }
        self.open = now;
        let mut c = self.whole.clone()?;
        for (m, open) in self.list.iter().zip(&self.open) {
            match m {
                Mishap::Loose(s) | Mishap::Cut(s) if *open => match s {
                    Spot::Wire(id) => c.wires.retain(|w| w.id != *id),
                    Spot::Leg(e) => c.open.push(*e),
                },
                Mishap::Noisy(id, amount) => if let Some(p) = c.part_mut(*id) {
                    for (i, (_, value)) in p.dials().into_iter().enumerate().take(measures(p.kind)) {
                        p.set_dial(i, jitter(p.kind, *id, i, value, *amount, self.time));
                    }
                },
                _ => {}
            }
        }
        Some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::engine::{self, Frame, Pin};
    use std::collections::BTreeMap;

    struct Rig {
        c: Circuit,
        board: &'static Board,
    }

    impl Rig {
        fn new() -> Self {
            let board = by_id("esp32-devkit-v1").unwrap();
            Self { c: Circuit::new(board), board }
        }
        fn end(&self, name: &str) -> End {
            find_end(&self.c, self.board, name).unwrap()
        }
        fn wire(&mut self, a: &str, b: &str) -> u32 {
            let (a, b) = (self.end(a), self.end(b));
            self.c.connect(a, b, 0);
            self.c.wires.last().unwrap().id
        }
        /// The frames of so many steps of 10 ms.
        fn run(&self, words: &[&str], pins: &[(u8, Pin)], steps: usize) -> Vec<Frame> {
            let list: Vec<Mishap> = words.iter().map(|w| Mishap::parse(w, &self.c, self.board).unwrap()).collect();
            let (mut world, mut wear) = (engine::builtin(self.c.clone(), self.board), Wear::default());
            let mut asked = Some((self.c.clone(), list));
            let pins: BTreeMap<u8, Pin> = pins.iter().copied().collect();
            (0..steps).map(|_| {
                if let Some(c) = wear.step(None, asked.take(), &mut *world, 0.01) {
                    world.set_circuit(c);
                }
                world.step(&pins, 0.01).0
            }).collect()
        }
    }

    /// A battery with a motor on it.
    fn motor() -> (Rig, u32, u32, u32) {
        let mut r = Rig::new();
        let (b, m) = (r.c.add(Kind::Battery, 60, 0), r.c.add(Kind::DcMotor, 60, 20));
        r.c.part_mut(b).unwrap().value = 6.;
        let w = r.wire(&format!("battery{b}.+"), &format!("dc_motor{m}.+"));
        r.wire(&format!("battery{b}.-"), &format!("dc_motor{m}.-"));
        (r, b, m, w)
    }

    #[test]
    fn a_loose_wire_comes_and_goes_and_a_cut_one_stays_away() {
        let (r, _, m, w) = motor();
        let flows = |words: &[&str]| -> Vec<bool> { r.run(words, &[], 1000).iter().map(|f| f.parts[&m].amps.abs() > 1e-3).collect() };
        assert!(flows(&[]).iter().all(|on| *on));
        for what in [format!("loose wire{w}"), format!("loose dc_motor{m}.+")] {
            let on = flows(&[&what]);
            let share = on.iter().filter(|x| **x).count();
            assert!((400..900).contains(&share), "{what}: {share}");
            assert!(on.windows(2).filter(|p| p[0] != p[1]).count() > 10);
            assert_eq!(on, flows(&[&what]), "the same again");
        }
        assert!(flows(&[&format!("cut dc_motor{m}.-")]).iter().skip(1).all(|on| !on));
    }

    #[test]
    fn a_leg_in_a_breadboard_loses_its_hole() {
        let mut r = Rig::new();
        let (l, led) = (r.c.add(Kind::Resistor, 40, 40), r.c.add(Kind::Led, 40, 50));
        r.c.part_mut(l).unwrap().value = 220.;
        r.wire("board.GPIO4", &format!("resistor{l}.1"));
        r.wire(&format!("resistor{l}.2"), &format!("led{led}.A"));
        r.wire(&format!("led{led}.K"), "board.GND");
        let high = [(4, Pin::Drive { duty: 1., hz: 0. })];
        let lit = |words: &[&str]| r.run(words, &high, 5).last().unwrap().parts[&led].amps > 1e-3;
        assert!(lit(&[]) && !lit(&["cut board.GPIO4"]) && !lit(&[&format!("cut led{led}.K")]));
        assert_eq!(serde_json::to_string(&Circuit { open: vec![r.end("board.GPIO4")], ..r.c.clone() }).unwrap(), serde_json::to_string(&r.c).unwrap(), "never saved");
        // The board itself sits in the breadboard.
        let whole = r.c.nets(r.board);
        let hole = r.c.parts.iter().find(|p| p.kind == Kind::Breadboard).unwrap();
        let pin = r.end("board.GPIO4");
        let at = r.c.end_position(pin, r.board);
        let t = (0..hole.terminal_count(r.board)).find(|t| Some(hole.position(*t, r.board)) == at).unwrap();
        assert_eq!(whole.of(pin.part, pin.terminal), whole.of(hole.id, t));
        let broken = Circuit { open: vec![pin], ..r.c.clone() }.nets(r.board);
        assert_ne!(broken.of(pin.part, pin.terminal), broken.of(hole.id, t));
    }

    #[test]
    fn a_weak_battery_sags_and_a_stuck_motor_draws_more() {
        let (r, b, m, _) = motor();
        let end = |words: &[&str]| r.run(words, &[], 200).pop().unwrap();
        let (well, weak, stuck) = (end(&[]), end(&[&format!("weak battery{b} 10%")]), end(&[&format!("stuck dc_motor{m}")]));
        assert!(well.parts[&b].volts > 5.9 && weak.parts[&b].volts < 5., "{:?}", weak.parts[&b]);
        assert!(weak.parts[&m].rpm < well.parts[&m].rpm * 0.9);
        assert!(stuck.parts[&m].rpm == 0. && stuck.parts[&m].angle == 0. && stuck.parts[&m].amps > 3. * well.parts[&m].amps);
    }

    #[test]
    fn everything_is_well_after_mending() {
        let (r, b, m, w) = motor();
        let (mut world, mut wear) = (engine::builtin(r.c.clone(), r.board), Wear::default());
        let list = [format!("cut wire{w}"), format!("weak battery{b}"), format!("stuck dc_motor{m}")].iter().map(|t| Mishap::parse(t, &r.c, r.board).unwrap()).collect();
        let mut step = |mishaps: Option<Vec<Mishap>>| {
            if let Some(c) = wear.step(None, mishaps.map(|l| (r.c.clone(), l)), &mut *world, 0.01) {
                world.set_circuit(c);
            }
            world.step(&BTreeMap::new(), 0.01).0
        };
        assert!(step(Some(list)).parts[&m].amps.abs() < 1e-3);
        step(Some(Vec::new()));
        let f = (0..300).map(|_| step(None)).last().unwrap();
        assert!(f.parts[&m].rpm > 50. && f.parts[&b].volts > 5.9);
    }

    #[test]
    fn noise_stays_in_its_share_of_the_range() {
        let seen: Vec<f64> = (0..500).map(|i| jitter(Kind::Ultrasonic, 6, 0, 100., 0.05, i as f64 * 0.01)).collect();
        let (lo, hi) = seen.iter().fold((f64::MAX, f64::MIN), |a, v| (a.0.min(*v), a.1.max(*v)));
        assert!(lo < 85. && hi > 115. && lo >= 79. && hi <= 121., "{lo} {hi}");
        assert_eq!(jitter(Kind::LineSensor, 6, 1, 50., 0.5, 1.), 50., "a threshold is no measurement");
        let mut dark = [0.5; 8];
        blur(6, &mut dark, 0.1, 0.3);
        assert!(dark.iter().all(|d| (0.3..=0.7).contains(d)) && dark[0] != dark[1]);
    }

    #[test]
    fn the_words_are_read_and_written() {
        let (r, b, m, w) = motor();
        for t in [format!("loose wire{w}"), format!("cut dc_motor{m}.+"), format!("weak battery{b} 20%"), format!("stuck dc_motor{m}")] {
            assert_eq!(Mishap::parse(&t, &r.c, r.board).unwrap().text(&r.c, r.board), t);
        }
        assert_eq!(Mishap::parse(&format!("CUT battery{b}.+ to dc_motor{m}.+"), &r.c, r.board), Ok(Mishap::Cut(Spot::Wire(w))));
        for (t, why) in [("broken wire1".to_string(), "begin with"), ("loose".into(), "needs a name"), ("loose wire999".into(), "no wire999"), (format!("weak dc_motor{m}"), "not a battery"),
            (format!("weak battery{b} lots"), "0% to 100%"), (format!("noisy battery{b}"), "measures nothing"), (format!("stuck battery{b}"), "not a motor"), ("loose dc_motor99.+".into(), "no part")] {
            let said = Mishap::parse(&t, &r.c, r.board).unwrap_err();
            assert!(said.contains(why), "{t}: {said}");
        }
        let all: Vec<String> = Mishap::of(&r.c, m, r.board).iter().map(|x| x.title(&r.c, r.board)).collect();
        assert_eq!(all, ["Stuck", "Loose at +", "Loose at -"]);
        assert_eq!(Mishap::of(&r.c, w, r.board).len(), 2);
    }
}
