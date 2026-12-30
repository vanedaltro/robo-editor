//! Puts a schematic on a breadboard: each symbol becomes a real part, parts that share a net
//! share a row of holes where they can, and jumper wires do the rest. At the end, the
//! connections are compared with the drawing.

use super::nets::{self, word};
use super::{Library, Part as Drawn, Schematic};
use crate::board::Board;
use crate::circuit::{Circuit, Device, End, HOLE_ROWS, Kind, Part, SPECS};
use crate::generator::Shape;
use crate::spice::value;
use anyhow::{Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A breadboard made from a schematic.
#[derive(Debug)]
pub struct Built {
    pub circuit: Circuit,
    /// Each part of the drawing that is there, and its number on the breadboard.
    pub parts: Vec<(String, u32)>,
    /// What is different from the drawing, or missing, for people.
    pub notes: Vec<String>,
}

/// Sheets inside each other.
const DEEPEST: usize = 20;
/// Breadboards for the parts, beside the one of the ESP32.
const MOST_BOARDS: usize = 6;
/// The net of the 5 V pin, as long as the drawing has no other name for it.
const OWN_5V: &str = "5v";
const RED: usize = 0;
const BLACK: usize = 1;

/// A symbol with the net of each pin, by a name that is the same for all sheets.
struct Flat {
    name: String,
    part: Drawn,
    group: String,
    pins: Vec<(String, String)>,
}

fn flat(s: &Schematic, library: &Library, ix: usize, path: &str, outer: &HashMap<String, String>, deep: usize, out: &mut Vec<Flat>) -> Result<()> {
    ensure!(deep < DEEPEST, "a sheet contains itself");
    let c = nets::connections(&s.sheets[ix], library);
    let name = |i: usize| {
        let n = &c.nets[i];
        let port = std::iter::once(&n.name).chain(&n.also).find_map(|n| outer.get(&word(n).to_lowercase()));
        // A label in a sheet has its own name there, so the path tells them apart.
        if n.global || n.name == "0" { n.name.to_lowercase() } else { port.cloned().unwrap_or_else(|| format!("{path}{}", n.name.to_lowercase())) }
    };
    for p in &s.sheets[ix].parts {
        let Some(symbol) = library.get(&p.symbol) else { continue };
        let pins: Vec<(String, String)> = symbol.pins.iter().enumerate().flat_map(|(i, pin)| {
            let bits = nets::vector(&pin.name).unwrap_or_else(|| vec![pin.name.clone()]);
            let nodes = c.nodes(p.id, i, bits.len());
            bits.into_iter().zip(nodes).filter_map(|(bit, net)| Some((bit, name(net?)))).collect::<Vec<_>>()
        }).collect();
        match p.symbol.strip_prefix("sheet:").and_then(|n| s.sheet_named(n)) {
            Some(inner) => {
                let ports = pins.into_iter().map(|(pin, net)| (word(&pin).to_lowercase(), net)).collect();
                flat(s, library, inner, &format!("{path}{}.", p.name.to_lowercase()), &ports, deep + 1, out)?;
            }
            None => out.push(Flat { name: format!("{}{}", path.to_uppercase(), p.name), part: p.clone(), group: symbol.group.to_string(), pins }),
        }
    }
    Ok(())
}

/// A real part for a symbol, and the net on each of its legs that has one.
struct Real {
    name: String,
    part: Part,
    legs: Vec<(usize, String)>,
    /// The second amplifier of the same chip.
    twin: Option<String>,
}

enum Found {
    Real(Real),
    /// Pads of the ESP32 board, each with its net.
    Board(Vec<(String, String)>),
    /// Both nets are one.
    Join(String, String),
    /// Not for a breadboard, and why.
    None(String),
}

/// A value with its unit, as people write it.
fn amount_of(v: f64, unit: &str) -> String {
    match unit {
        "µF" => value::show(v * 1e-6, "F"),
        "%" => format!("{v:.0} %"),
        _ => value::show(v, unit),
    }
}

fn with_article(name: &str) -> String {
    // As it is spoken: an I, an L, an N.
    format!("{} {name}", if name.starts_with(['A', 'E', 'F', 'I', 'L', 'M', 'N', 'O', 'R', 'S']) { "an" } else { "a" })
}

/// `GND_2` is the second pin called GND.
pub(crate) fn bare(pin: &str) -> &str {
    pin.rsplit_once('_').filter(|(a, n)| !a.is_empty() && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).map_or(pin, |(a, _)| a)
}

/// The pad of the board that a net or pin is called after, such as `GPIO4`, `IO4` or `+3V3`.
pub(crate) fn pad(name: &str, board: &Board) -> Option<String> {
    let n = name.trim_start_matches('+').to_uppercase();
    let number = n.strip_prefix("GPIO").or_else(|| n.strip_prefix("IO")).filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
    let vin = if board.is_arduino() { "VIN" } else { "5V" };
    let pad = match n.as_str() {
        "0" | "GND" => "GND".to_string(),
        "3V3" | "3.3V" | "3V3V" | "3V" => "3V3".into(),
        "5V" | "VBUS" | "VUSB" => "5V".into(),
        "VIN" => vin.into(),
        "EN" | "RESET" => if board.is_arduino() { "RESET".into() } else { "EN".into() },
        // An own rule for the names on Arduino boards: a mere number would be a net like any other.
        _ if board.is_arduino() && number.is_none() => board.pin(board.pin_named(&n).filter(|_| !n.starts_with(|c: char| c.is_ascii_digit()))?),
        _ if board.is_arduino() => board.pin(number?.parse().ok()?),
        _ => format!("GPIO{}", number?),
    };
    Part::new(Kind::Board).terminal(&pad, board).map(|_| pad)
}

/// `drawn` says that the ESP32 is in the drawing, so that its sources are others.
fn real(f: &Flat, board: &Board, drawn: bool, notes: &mut Vec<String>) -> Found {
    let name = f.name.clone();
    let p = &f.part;
    let net = |i: usize| f.pins[i].1.clone();
    let given = |key: &str, usual: f64| p.params.get(key).filter(|v| !v.is_empty()).map_or(Some(usual), |v| value::parse(v));
    // Legs by the names of the real part, in the order of the symbol's pins.
    let made = |mut part: Part, legs: &[&str], amount: Option<f64>, notes: &mut Vec<String>| {
        if let Some(range) = part.kind.spec().value {
            match amount {
                Some(v) if (range.min..=range.max).contains(&v) || (v - range.min).abs() < range.min * 1e-6 => part.value = v.clamp(range.min, range.max),
                Some(v) => {
                    part.value = v.clamp(range.min, range.max);
                    notes.push(format!("{name} has {} here instead of {}", amount_of(part.value, range.unit), amount_of(v, range.unit)));
                }
                None => notes.push(format!("The value {:?} of {name} is no number, so it has {} here", p.value, amount_of(part.value, range.unit))),
            }
        }
        let legs = legs.iter().enumerate().filter_map(|(i, l)| Some((part.terminal(l, board)?, net(i)))).collect();
        Found::Real(Real { name: name.clone(), part, legs, twin: None })
    };
    // The same model if there is one, by the first word of its name.
    let modelled = |kind: Kind, alike: &[(&str, &str)], notes: &mut Vec<String>| {
        let mut part = Part::new(kind);
        let want = p.value.to_uppercase();
        let short = |m: &'static str| m.split(' ').next().unwrap_or("").to_uppercase();
        let models = kind.spec().models;
        let want_as = alike.iter().find(|(a, _)| want.starts_with(a)).map_or(want.as_str(), |a| a.1);
        match models.iter().position(|m| want_as.starts_with(&short(m.name))) {
            Some(i) => {
                part.model = i;
                if want_as != want {
                    notes.push(format!("{name} is {} here, which is much like the {}", with_article(models[i].name), p.value));
                }
            }
            None => notes.push(format!("{name} is {} here instead of {}", with_article(models[0].name), if p.value.is_empty() { "a part without a name" } else { &p.value })),
        }
        part
    };
    let new = Part::new;
    let number = value::parse(&p.value);
    match p.symbol.as_str() {
        "resistor" => made(new(Kind::Resistor), &["1", "2"], number, notes),
        "capacitor" | "polarized" => made(new(Kind::Capacitor), &["+", "-"], number.map(|v| v * 1e6), notes),
        "inductor" => made(new(Kind::Coil), &["1", "2"], number.map(|v| v * 1e6), notes),
        "potentiometer" => {
            if number.is_none_or(|v| (v / 10e3 - 1.).abs() > 0.01) {
                notes.push(format!("{name} has 10 kΩ here instead of {}", p.value));
            }
            made(new(Kind::Potentiometer), &["1", "W", "2"], given("pos", 0.5).map(|v| (1. - v.clamp(0., 1.)) * 100.), notes)
        }
        "switch" => {
            if p.value == "closed" {
                notes.push(format!("{name} is a push button here, so it is open until you press it"));
            }
            made(new(Kind::Button), &["1", "2"], None, notes)
        }
        "led" => {
            let mut part = new(Kind::Led);
            let want = p.value.to_uppercase();
            match part.kind.spec().models.iter().position(|m| want.contains(&m.name.to_uppercase())) {
                Some(i) => part.model = i,
                None => notes.push(format!("{name} is a red LED here")),
            }
            made(part, &["A", "K"], None, notes)
        }
        "diode" => made(modelled(Kind::Diode, &[("1N4148", "1N4007"), ("1N400", "1N4007"), ("DIODE", "1N4007")], notes), &["A", "K"], None, notes),
        "schottky" => made(modelled(Kind::Diode, &[("1N58", "1N5819"), ("BAT", "1N5819"), ("SS", "1N5819"), ("SCHOTTKY", "1N5819")], notes), &["A", "K"], None, notes),
        "npn" => made(modelled(Kind::Npn, &[("2N3904", "2N2222"), ("BC54", "BC547"), ("NPN", "2N2222")], notes), &["C", "B", "E"], None, notes),
        "pnp" => made(modelled(Kind::Pnp, &[("BC55", "BC557"), ("PNP", "2N3906")], notes), &["C", "B", "E"], None, notes),
        "nmos" => made(modelled(Kind::NMosfet, &[("2N7002", "2N7000"), ("IRLZ", "IRLZ44N"), ("IRF5", "IRF540N"), ("BS170", "2N7000"), ("NFET", "IRLZ44N")], notes), &["D", "G", "S"], None, notes),
        "pmos" => made(modelled(Kind::PMosfet, &[("PFET", "NDP6020P")], notes), &["D", "G", "S"], None, notes),
        "njf" => made(modelled(Kind::NJfet, &[("NJF", "2N5457")], notes), &["D", "G", "S"], None, notes),
        "pjf" => made(modelled(Kind::PJfet, &[("PJF", "2N5460")], notes), &["D", "G", "S"], None, notes),
        "opamp" | "comparator" | "opamp3" => {
            let (three, value) = (p.symbol == "opamp3", p.value.to_uppercase());
            let mut part = new(if p.symbol == "comparator" { Kind::Comparator } else { Kind::OpAmp });
            if part.kind == Kind::OpAmp {
                let known = part.kind.spec().models.iter().position(|m| !value.is_empty() && value.starts_with(m.name.split(',').next().unwrap_or("")));
                // One that stays away from its supply is more like the LM358.
                part.model = known.unwrap_or(usize::from(given("top", 0.).is_none_or(|v| v < 0.5)));
            }
            let is = part.model().map_or("", |m| m.name.split(',').next().unwrap_or(""));
            if !value.starts_with(is) {
                notes.push(format!("{name} is {} here{}", with_article(is), if p.value.is_empty() { String::new() } else { format!(" instead of {}", p.value) }));
            }
            if three {
                notes.push(format!("{name} has no supply in the drawing. Here it runs on the ESP32's 5 V, and its output stays above 0 V"));
            }
            let pins: Vec<(&str, String)> = if three { vec![("1IN+", net(0)), ("1IN-", net(1)), ("VCC", OWN_5V.into()), ("GND", "0".into()), ("1OUT", net(2))] }
                else { ["1IN+", "1IN-", "VCC", "GND", "1OUT"].into_iter().enumerate().map(|(i, l)| (l, net(i))).collect() };
            let legs = pins.into_iter().filter_map(|(l, n)| Some((part.terminal(l, board)?, n))).collect();
            Found::Real(Real { name: name.clone(), part, legs, twin: None })
        }
        "ne555" => {
            let mut part = new(Kind::Timer);
            let value = p.value.to_uppercase();
            // Those made with CMOS run on less and take less.
            part.model = usize::from(["TLC", "LMC", "ICM", "TS555", "7555"].iter().any(|m| value.contains(m)));
            let is = part.model().map_or("", |m| m.name.split(',').next().unwrap_or(""));
            if !value.is_empty() && !value.starts_with(is) {
                notes.push(format!("{name} is {} here instead of {}", with_article(is), p.value));
            }
            let legs: Vec<&str> = f.pins.iter().map(|p| p.0.as_str()).collect();
            made(part, &legs, None, notes)
        }
        "ammeter" => Found::Join(net(0), net(1)),
        "vdc" => {
            let Some(v) = number else { return Found::None(format!("the voltage {:?} is no number", p.value)) };
            if v == 0. {
                return Found::Join(net(0), net(1));
            }
            let (plus, minus) = if v > 0. { (net(0), net(1)) } else { (net(1), net(0)) };
            let own = if (v - 3.3).abs() < 0.05 { "3V3" } else if (v - 5.).abs() < 0.05 { "5V" } else { "" };
            if !drawn && !own.is_empty() && minus == "0" && new(Kind::Board).terminal(own, board).is_some() {
                notes.push(format!("{name} is the {own} pin of the ESP32"));
                return Found::Board(vec![(own.into(), plus), ("GND".into(), minus)]);
            }
            let legs: &[&str] = if v > 0. { &["+", "-"] } else { &["-", "+"] };
            made(new(Kind::Battery), legs, Some(v.abs()), notes)
        }
        "vsine" | "vpulse" => {
            let sine = p.symbol == "vsine";
            let (Some(top), Some(low)) = (number, given(if sine { "offset" } else { "low" }, 0.)) else { return Found::None("its settings are no numbers".into()) };
            let (rise, fall, width, period) = (given("rise", 0.), given("fall", 0.), given("width", 0.5e-3), given("period", 1e-3));
            let hz = if sine { given("freq", 1e3) } else { period.filter(|t| *t > 0.).map(|t| 1. / t) };
            let share = |t: Option<f64>| t.zip(period).map_or(0., |(t, all)| t / all);
            let shape = match (share(rise), share(fall)) {
                _ if sine => Shape::Sine,
                (r, _) if r > 0.75 => Shape::Sawtooth,
                (r, f) if r > 0.25 && f > 0.25 => Shape::Triangle,
                _ => Shape::Square,
            };
            let mut part = new(Kind::Generator);
            part.model = part.kind.spec().models.iter().position(|m| m.device == Device::Wave(shape)).unwrap_or(0);
            let (low, high) = if sine { (low - top, low + top) } else { (low, top) };
            let settings = [low, high, share(width) * 100.];
            for (i, v) in settings.into_iter().enumerate().take(if shape == Shape::Square { 3 } else { 2 }) {
                part.set_dial(i + 1, v);
                let (dial, is) = part.dials()[i + 1];
                if (is - v).abs() > 1e-6 {
                    notes.push(format!("{} of {name} is {} here instead of {}", dial.label, amount_of(is, dial.unit), amount_of(v, dial.unit)));
                }
            }
            made(part, &["OUT", "GND"], hz, notes)
        }
        id => match id.strip_prefix("sub:") {
            Some(own) => boxed(f, own, board),
            None if f.group == "Sources" => Found::None("there is no such source for the breadboard".into()),
            None => Found::None("the breadboard has no such part yet".into()),
        },
    }
}

/// Two amplifiers with the same supply share a chip.
fn pair(reals: &mut Vec<Real>, board: &Board) {
    let mut i = 0;
    while i < reals.len() {
        let twins = matches!(reals[i].part.kind, Kind::OpAmp | Kind::Comparator);
        let supply = |r: &Real| ["VCC", "GND"].map(|n| r.legs.iter().find(|l| Some(l.0) == r.part.terminal(n, board)).map(|l| l.1.clone()));
        let other = (i + 1..reals.len()).filter(|_| twins).find(|j| {
            let (a, b) = (&reals[i], &reals[*j]);
            (a.part.kind, a.part.model) == (b.part.kind, b.part.model) && supply(a) == supply(b)
        });
        if let Some(j) = other {
            let second = reals.remove(j);
            for (from, to) in [("1IN+", "2IN+"), ("1IN-", "2IN-"), ("1OUT", "2OUT")] {
                let leg = |n: &str| second.part.terminal(n, board);
                if let (Some(a), Some(b)) = (leg(from), leg(to)) {
                    let nets: Vec<_> = second.legs.iter().filter(|l| l.0 == a).map(|l| (b, l.1.clone())).collect();
                    reals[i].legs.extend(nets);
                }
            }
            reals[i].twin = Some(second.name);
        }
        i += 1;
    }
}

/// Whether a box stands for the board of the project, by its name.
pub(crate) fn is_board(own: &str, board: &Board) -> bool {
    let own = plain(own);
    own == key(board.name) || own.starts_with("esp32") || own.starts_with("arduino")
}

fn key(t: &str) -> String {
    word(&t.replace(" (", " ").replace([')', ','], "")).to_lowercase()
}

/// The name of a box without the number that tells it from others of its kind.
fn plain(own: &str) -> String {
    own.rsplit_once("_v").filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit())).map_or(own, |o| o.0).to_lowercase()
}

/// A box, such as those that a schematic of the breadboard has for modules.
fn boxed(f: &Flat, own: &str, board: &Board) -> Found {
    let of_board = is_board(own, board);
    let own = plain(own);
    if of_board {
        let pads: Vec<(String, String)> = f.pins.iter().filter_map(|(pin, net)| Some((pad(bare(pin), board)?, net.clone()))).collect();
        if !pads.is_empty() {
            return Found::Board(pads);
        }
    }
    let mut choice: Option<(bool, Part)> = None;
    for spec in SPECS.iter().filter(|s| s.kind != Kind::Board && s.kind.columns().is_none() && !s.terminals.is_empty()) {
        for model in 0..spec.models.len().max(1) {
            let part = Part { model, ..Part::new(spec.kind) };
            let first = part.model().map_or("", |m| m.name.split(' ').next().unwrap_or(""));
            let digits = first.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            let named = own == key(spec.name) || !first.is_empty() && (own == key(first) || digits.len() > 3 && own.contains(&digits.to_lowercase()));
            let names: Vec<String> = (0..part.terminal_count(board)).map(|t| part.terminal_name(t, board)).collect();
            let all_there = f.pins.iter().all(|(p, _)| names.iter().any(|n| is_leg(p, n)));
            // Without the name, all pins have to say the same, and enough of them.
            let alike = names.len() > 3 && names.iter().all(|n| f.pins.iter().any(|(p, _)| is_leg(p, n)));
            if all_there && (named || alike) && choice.as_ref().is_none_or(|(by_name, _)| named && !by_name) {
                choice = Some((named, part));
            }
        }
    }
    let Some((_, part)) = choice else { return Found::None("the breadboard has no such part yet".into()) };
    let mut legs: Vec<(usize, String)> = Vec::new();
    let count = part.terminal_count(board);
    for (pin, net) in &f.pins {
        let free = |t: &usize| !legs.iter().any(|l| l.0 == *t);
        if let Some(t) = (0..count).filter(free).find(|t| is_leg(pin, &part.terminal_name(*t, board))) {
            legs.push((t, net.clone()));
        }
    }
    // Several legs with one name, of which the drawing shows one.
    for t in 0..count {
        let name = part.terminal_name(t, board);
        let same = legs.iter().find(|(o, _)| part.terminal_name(*o, board) == name).map(|l| l.1.clone());
        if let Some(net) = same.filter(|_| !legs.iter().any(|l| l.0 == t)) {
            legs.push((t, net));
        }
    }
    Found::Real(Real { name: f.name.clone(), part, legs, twin: None })
}

/// Whether a pin of a box is this leg. Regulators call theirs by several names.
fn is_leg(pin: &str, leg: &str) -> bool {
    let same = |p: &str| word(p).eq_ignore_ascii_case(&word(leg));
    let other = match pin.to_uppercase().as_str() {
        "VI" | "VIN" => "IN",
        "VO" | "VOUT" => "OUT",
        _ => "",
    };
    same(pin) || same(bare(pin)) || same(other)
}

/// Whether it stands in the holes. The others lie beside the breadboard, with wires to them.
fn plugs(kind: Kind) -> bool {
    use Kind::*;
    matches!(kind, Resistor | Coil | Capacitor | Diode | Led | Buzzer | Button | Potentiometer | LightSensor | Npn | Pnp | NMosfet | PMosfet | NJfet | PJfet | Regulator | MotorDriver | StepperDriver | Gates | ShiftRegister | OpAmp | Comparator | Timer)
}

/// Holes that are joined inside a breadboard: which board, which column or none for a rail,
/// and which half or rail.
type Strip = (u32, i32, usize);

struct Table<'a> {
    board: &'a Board,
    c: Circuit,
    /// The breadboards for parts.
    bases: Vec<u32>,
    holes: HashMap<(i32, i32), (End, Strip)>,
    of: HashMap<Strip, String>,
    taken: HashSet<(i32, i32)>,
    /// The nets on the red and on the blue rails.
    rails: [Option<String>; 2],
    /// How many legs of each net are still to come.
    open: HashMap<String, usize>,
    outlines: Vec<(f32, f32, f32, f32)>,
}

impl Table<'_> {
    fn strip(end: End) -> Strip {
        let (row, column) = (end.terminal % HOLE_ROWS.len(), (end.terminal / HOLE_ROWS.len()) as i32);
        match row {
            0 | 1 | 12 | 13 => (end.part, -1, row),
            _ => (end.part, column, usize::from(row > 6)),
        }
    }

    fn base(&mut self, kind: Kind) {
        let y = 20 * (self.bases.len() as i32 + 1);
        let id = self.c.add(kind, 0, y);
        let p = self.c.part(id).expect("it was just added").clone();
        for t in 0..p.terminal_count(self.board) {
            let end = End { part: id, terminal: t };
            self.holes.insert(p.position(t, self.board), (end, Self::strip(end)));
        }
        for (row, rail) in [(0, 0), (1, 1), (12, 0), (13, 1)] {
            if let Some(n) = &self.rails[rail] {
                self.of.insert((id, -1, row), n.clone());
            }
        }
        self.bases.push(id);
    }

    fn free(&self, strip: Strip) -> usize {
        self.spots(strip).filter(|at| !self.taken.contains(at)).count()
    }

    fn spots(&self, (part, column, half): Strip) -> impl Iterator<Item = (i32, i32)> + '_ {
        let y = 20 * (self.bases.iter().position(|b| *b == part).map_or(0, |i| i as i32 + 1));
        let columns = self.c.part(part).and_then(|p| p.kind.columns()).unwrap_or(0);
        let (xs, rows) = match column {
            -1 => (0..columns, half..half + 1),
            x => (x..x + 1, if half == 0 { 2..7 } else { 7..12 }),
        };
        xs.flat_map(move |x| rows.clone().map(move |r| (x, y + HOLE_ROWS[r])))
    }

    /// Finds the best place for a part, or none if everything is full.
    fn place(&mut self, r: &Real) -> Option<u32> {
        let mut best: Option<(f32, Part)> = None;
        let own: Vec<(i32, i32)> = self.holes.keys().copied().collect();
        let mut here: HashMap<&str, Vec<(i32, i32)>> = HashMap::new();
        for (strip, net) in &self.of {
            let at = self.spots(*strip).next().unwrap_or_default();
            if strip.1 >= 0 {
                here.entry(net).or_default().push(at);
            }
        }
        let is_rail = |net: &str| self.rails.iter().flatten().any(|r| r == net);
        for turns in 0..4u8 {
            'places: for (x, y) in &own {
                let part = Part { x: *x, y: *y, turns, ..r.part.clone() };
                let mut strips: Vec<(Strip, Option<&String>)> = Vec::new();
                for t in 0..part.terminal_count(self.board) {
                    let at = part.position(t, self.board);
                    let Some((_, strip)) = self.holes.get(&at).filter(|_| !self.taken.contains(&at)) else { continue 'places };
                    let net = r.legs.iter().find(|l| l.0 == t).map(|l| &l.1);
                    // A leg with nothing on it needs a row for itself.
                    let clash = match (self.of.get(strip), net) {
                        (Some(a), Some(b)) => a != b,
                        (Some(_), None) => true,
                        (None, _) => strip.1 < 0,
                    };
                    if clash || strips.iter().any(|(s, n)| s == strip && (*n != net || net.is_none())) {
                        continue 'places;
                    }
                    strips.push((*strip, net));
                }
                let b = part.bounds(self.board);
                if self.outlines.iter().any(|o| b.0 < o.2 && o.0 < b.2 && b.1 < o.3 && o.1 < b.3) {
                    continue;
                }
                // Wires are what costs, then their length, and then the way it looks.
                let mut cost = *x as f32 * 0.03 + *y as f32 * 0.02 + [0., 0.25, 0.4, 0.25][turns as usize];
                for (strip, net) in &strips {
                    let Some(net) = net else { continue };
                    let more = self.open.get(*net).copied().unwrap_or(0) > 1;
                    if self.of.contains_key(strip) {
                        if more && strip.1 >= 0 && self.free(*strip) < 3 {
                            cost += 1.5;
                        }
                        continue;
                    }
                    let near = here.get(net.as_str()).into_iter().flatten().map(|p| (p.0 - strip.1).abs() as f32).reduce(f32::min);
                    cost += match near {
                        _ if is_rail(net) => 3.,
                        Some(d) => 4. + d * 0.06,
                        None => 1.,
                    };
                }
                if best.as_ref().is_none_or(|(c, p)| cost < *c || cost == *c && (part.x, part.y, part.turns) < (p.x, p.y, p.turns)) {
                    best = Some((cost, part));
                }
            }
        }
        let (_, part) = best?;
        for t in 0..part.terminal_count(self.board) {
            let at = part.position(t, self.board);
            self.taken.insert(at);
            let strip = self.holes[&at].1;
            let net = r.legs.iter().find(|l| l.0 == t).map_or_else(|| format!("\0{at:?}"), |l| l.1.clone());
            self.of.entry(strip).or_insert(net);
        }
        self.outlines.push(part.bounds(self.board));
        for (_, net) in &r.legs {
            *self.open.entry(net.clone()).or_insert(1) -= 1;
        }
        Some(self.keep(part))
    }

    fn keep(&mut self, part: Part) -> u32 {
        let id = self.c.add(part.kind, 0, 0);
        *self.c.part_mut(id).expect("it was just added") = Part { id, ..part };
        id
    }

    /// Puts a part beside the breadboards.
    fn aside(&mut self, r: &Real) -> u32 {
        let outline = |p: &Part| {
            (0..p.terminal_count(self.board)).map(|t| p.position(t, self.board)).fold(p.bounds(self.board), |o, (x, y)| {
                (o.0.min(x as f32), o.1.min(y as f32), o.2.max(x as f32), o.3.max(y as f32))
            })
        };
        let mut part = r.part.clone();
        let edge = self.c.parts.iter().filter(|p| p.kind.columns().is_some()).map(|p| p.bounds(self.board).2 as i32).max().unwrap_or(30);
        let others: Vec<_> = self.c.parts.iter().map(outline).collect();
        'all: for column in 0.. {
            for y in (-1..18 + 20 * self.bases.len() as i32).step_by(2) {
                // By its outline, because legs are at different places of it.
                (part.x, part.y) = (0, 0);
                let o = outline(&part);
                (part.x, part.y) = (edge + 4 + column * 4 - o.0.floor() as i32, y - o.1.floor() as i32);
                let a = outline(&part);
                if others.iter().all(|b| a.0 >= b.2 + 2. || b.0 >= a.2 + 2. || a.1 >= b.3 + 2. || b.1 >= a.3 + 2.) {
                    break 'all;
                }
            }
        }
        self.keep(part)
    }

    /// The free hole of a strip that is nearest to a place, best not under a part.
    fn hole(&self, strip: Strip, to: (i32, i32)) -> Option<((i32, i32), f32)> {
        let under = |(x, y): (i32, i32)| self.outlines.iter().any(|o| (o.0..=o.2).contains(&(x as f32)) && (o.1..=o.3).contains(&(y as f32)));
        let cost = |at: (i32, i32)| ((at.0 - to.0).abs() + (at.1 - to.1).abs()) as f32 + if under(at) { 9. } else { 0. };
        self.spots(strip).filter(|at| !self.taken.contains(at)).map(|at| (at, cost(at))).min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
    }
}

/// What a wire can go to.
#[derive(Clone, Debug)]
enum Node {
    Strip(Strip),
    /// A leg beside the breadboards, or the hole next to a pad of the board.
    Leg(End, (i32, i32)),
}

/// The hole beside a pad, which stays free.
fn beside(c: &Circuit, name: &str, board: &Board, used: &mut HashSet<usize>) -> Option<End> {
    let b = c.board_part()?;
    let t = (0..b.terminal_count(board)).filter(|t| b.terminal_name(*t, board) == name).find(|t| !used.contains(t))?;
    used.insert(t);
    c.at_pad(b, t, board)
}

/// Puts a schematic on breadboards, with the ESP32 of the project on its own.
pub fn to_circuit(s: &Schematic, board: &Board) -> Result<Built> {
    let library = Library::of(s);
    let mut all = Vec::new();
    flat(s, &library, 0, "", &HashMap::new(), 0, &mut all)?;
    let (mut notes, mut reals, mut pads, mut joins) = (Vec::new(), Vec::new(), Vec::<(String, String)>::new(), Vec::new());
    let drawn = all.iter().any(|f| f.part.symbol.strip_prefix("sub:").is_some_and(|own| matches!(boxed(f, own, board), Found::Board(_))));
    for f in &all {
        match real(f, board, drawn, &mut notes) {
            Found::Real(r) => reals.push(r),
            Found::Board(p) => pads.extend(p),
            Found::Join(a, b) => joins.push((a, b)),
            Found::None(why) => notes.push(format!("{} is left out: {why}", f.name)),
        }
    }
    if reals.is_empty() {
        bail!("nothing in this schematic has a part for the breadboard{}", notes.first().map_or(String::new(), |n| format!(". {n}")));
    }
    if let Some(net) = pads.iter().find(|p| p.0 == "5V").map(|p| p.1.clone()) {
        reals.iter_mut().flat_map(|r| &mut r.legs).filter(|l| l.1 == OWN_5V).for_each(|l| l.1.clone_from(&net));
    }
    pair(&mut reals, board);
    // Current meters are wires here.
    for i in 0..joins.len() {
        let (a, b) = joins[i].clone();
        let (from, to) = if a == "0" { (b, a) } else { (a, b) };
        let change = |n: &mut String| if *n == from { n.clone_from(&to) };
        reals.iter_mut().flat_map(|r| &mut r.legs).for_each(|l| change(&mut l.1));
        pads.iter_mut().for_each(|p| change(&mut p.1));
        joins.iter_mut().for_each(|j| { change(&mut j.0); change(&mut j.1) });
    }
    // A net may be called after a pin of the ESP32, or its supply.
    let names: BTreeSet<String> = reals.iter().flat_map(|r| &r.legs).map(|l| l.1.clone()).collect();
    let powered = |net: &str, reals: &[Real]| reals.iter().any(|r| r.legs.iter().any(|(t, n)| n == net && (r.part.kind == Kind::Battery && *t == 0 || r.part.terminal_name(*t, board) == "OUT" && r.part.kind == Kind::Regulator)));
    for n in names.iter().filter(|n| *n != "0") {
        if let Some(p) = pad(n, board).filter(|p| p != "GND" && !pads.iter().any(|q| q.1 == *n || q.0 == *p) && !powered(n, &reals)) {
            pads.push((p, n.clone()));
        }
    }
    // Nothing works without a common ground.
    if !pads.iter().any(|p| p.0 == "GND") && names.contains("0") {
        pads.push(("GND".into(), "0".into()));
    }
    let mut on: BTreeMap<String, String> = BTreeMap::new();
    for (p, net) in &pads {
        if let Some(other) = on.insert(p.clone(), net.clone()).filter(|o| o != net) {
            bail!("the pin {p} of the ESP32 is on two nets, {other} and {net}");
        }
    }

    let mut count: HashMap<String, usize> = HashMap::new();
    reals.iter().flat_map(|r| &r.legs).map(|l| &l.1).chain(on.values()).for_each(|n| *count.entry(n.clone()).or_default() += 1);
    // A leg that is alone on its net has nothing to be joined to.
    let many = |n: &str| count.get(n).is_some_and(|c| *c > 1);
    let supply = on.iter().filter(|(p, n)| matches!(p.as_str(), "3V3" | "5V") && many(n)).map(|(_, n)| n.clone())
        .chain(reals.iter().filter(|r| r.part.kind == Kind::Battery).flat_map(|r| r.legs.iter().filter(|l| l.0 == 0).map(|l| l.1.clone())))
        .chain(names.iter().filter(|n| powered(n, &reals)).cloned())
        .filter(|n| n != "0" && count[n] > 2).max_by_key(|n| (count[n], std::cmp::Reverse(n.clone())));
    let ground = many("0").then(|| "0".to_string());

    let mut t = Table { board, c: Circuit::new(board), bases: Vec::new(), holes: HashMap::new(), of: HashMap::new(), taken: HashSet::new(), rails: [supply, ground], open: count.clone(), outlines: Vec::new() };
    let legs: usize = reals.iter().filter(|r| plugs(r.part.kind)).map(|r| r.part.terminal_count(board)).sum();
    let size = if legs > 24 { Kind::LongBreadboard } else { Kind::Breadboard };
    let mut parts: Vec<(String, u32)> = Vec::new();
    let mut placed: Vec<(u32, usize)> = Vec::new();
    let mut left: Vec<usize> = (0..reals.len()).filter(|i| plugs(reals[*i].part.kind)).collect();
    if !left.is_empty() {
        t.base(size);
    }
    let mut met: HashSet<&str> = HashSet::new();
    while !left.is_empty() {
        // Big ones first, and then always what has most to do with those that are there.
        let known = |i: usize| reals[i].legs.iter().filter(|l| met.contains(l.1.as_str()) && !t.rails.contains(&Some(l.1.clone()))).count();
        let big = |i: usize| { let n = reals[i].part.terminal_count(board); if n > 3 { n } else { 0 } };
        let next = left.iter().enumerate().max_by_key(|(k, i)| (big(**i), known(**i), std::cmp::Reverse(*k))).map(|(k, _)| k).expect("some are left");
        let i = left.remove(next);
        let id = loop {
            match t.place(&reals[i]) {
                Some(id) => break id,
                None => {
                    ensure!(t.bases.len() < MOST_BOARDS, "this is too much for {MOST_BOARDS} breadboards");
                    t.base(size);
                }
            }
        };
        met.extend(reals[i].legs.iter().map(|l| l.1.as_str()));
        placed.push((id, i));
    }
    for i in (0..reals.len()).filter(|i| !plugs(reals[*i].part.kind)) {
        let id = t.aside(&reals[i]);
        placed.push((id, i));
    }
    placed.sort_by_key(|p| p.1);
    parts.extend(placed.iter().flat_map(|(id, i)| std::iter::once(&reals[*i].name).chain(&reals[*i].twin).map(|n| (n.clone(), *id))));

    // Then the wires, net by net.
    let mut used = HashSet::new();
    let nets: BTreeSet<&String> = count.iter().filter(|c| *c.1 > 1).map(|c| c.0).collect();
    for (k, net) in nets.into_iter().enumerate() {
        let color = if *net == "0" { BLACK } else if t.rails[0].as_ref() == Some(net) { RED } else { 2 + k % 5 };
        let mut nodes: Vec<Node> = Vec::new();
        for (p, _) in on.iter().filter(|p| p.1 == net) {
            let Some(end) = beside(&t.c, p, board, &mut used) else { bail!("the pin {p} has no free hole beside it") };
            nodes.push(Node::Leg(end, t.c.end_position(end, board).unwrap_or_default()));
        }
        for (id, i) in &placed {
            let part = t.c.part(*id).expect("it was placed");
            for (terminal, _) in reals[*i].legs.iter().filter(|l| l.1 == *net && !plugs(part.kind)) {
                nodes.push(Node::Leg(End { part: *id, terminal: *terminal }, part.position(*terminal, board)));
            }
        }
        let rail = t.rails.iter().any(|r| r.as_ref() == Some(net));
        let mut strips: Vec<Strip> = t.of.iter().filter(|(_, n)| *n == net).map(|(s, _)| *s).collect();
        strips.sort();
        // Rails that no leg is in are only there to help.
        let bare = |s: &Strip| s.1 < 0 && t.spots(*s).all(|at| !t.taken.contains(&at));
        let mut helpers: Vec<Strip> = strips.iter().copied().filter(bare).collect();
        nodes.extend(strips.into_iter().filter(|s| !bare(s)).map(Node::Strip));
        // Three legs that lie beside each other meet in an empty row.
        if !rail && nodes.len() > 2 && nodes.iter().all(|n| matches!(n, Node::Leg(..))) {
            if t.bases.is_empty() {
                t.base(Kind::Breadboard);
            }
            let row = t.holes.values().map(|h| h.1).filter(|s| s.1 >= 0 && !t.of.contains_key(s)).min().map(|s| (s.0, s.1, s.2));
            let Some(row) = row else { bail!("no row is free for the net {net}") };
            t.of.insert(row, net.clone());
            nodes.push(Node::Strip(row));
        }
        wire(&mut t, nodes, &mut helpers, color)?;
    }
    check(&t.c, board, &reals, &placed, &on)?;
    let esp = all.iter().find(|f| drawn && f.part.symbol.strip_prefix("sub:").is_some_and(|own| matches!(boxed(f, own, board), Found::Board(_)))).map(|f| f.name.clone());
    let mut circuit = t.c;
    let esp = esp.zip(circuit.board_part().map(|b| b.id));
    let new = renumber(&mut circuit, parts.iter().chain(&esp));
    parts.iter_mut().for_each(|p| p.1 = new[&p.1]);
    Ok(Built { circuit, parts, notes })
}

/// Joins all of them with the shortest wires. `helpers` are rails of the same net that can join in.
fn wire(t: &mut Table, mut nodes: Vec<Node>, helpers: &mut Vec<Strip>, color: usize) -> Result<()> {
    if nodes.len() < 2 {
        return Ok(());
    }
    let mut busy: HashSet<End> = HashSet::new();
    // Start in the middle of things: a rail, or the row with the most room.
    let room = |t: &Table, n: &Node| if let Node::Strip(s) = n { t.free(*s) } else { 0 };
    let first = match helpers.first().copied() {
        Some(h) if !nodes.iter().any(|n| matches!(n, Node::Strip(s) if s.1 < 0)) => {
            helpers.remove(0);
            Node::Strip(h)
        }
        _ => {
            let i = (0..nodes.len()).max_by_key(|i| (room(t, &nodes[*i]), std::cmp::Reverse(*i))).expect("there are two");
            nodes.remove(i)
        }
    };
    let mut done = vec![first];
    while !nodes.is_empty() {
        type Way = (f32, (End, (i32, i32)), (End, (i32, i32)));
        let mut best: Option<(Way, usize)> = None;
        let way = |t: &Table, a: &Node, b: &Node, busy: &HashSet<End>| -> Option<Way> {
            let place = |n: &Node, to: (i32, i32)| match n {
                Node::Leg(e, at) => Some((*e, *at, ((at.0 - to.0).abs() + (at.1 - to.1).abs()) as f32 + if busy.contains(e) { 40. } else { 0. })),
                Node::Strip(s) => t.hole(*s, to).map(|(at, cost)| (t.holes[&at].0, at, cost)),
            };
            let about = |n: &Node| match n {
                Node::Leg(_, at) => Some(*at),
                Node::Strip(s) if s.1 >= 0 => t.spots(*s).nth(2),
                Node::Strip(_) => None,
            };
            let middle = about(a).or_else(|| about(b)).unwrap_or((0, 20));
            let (from, to) = if about(a).is_none() { let q = place(b, middle)?; (place(a, q.1)?, q) } else { let p = place(a, about(b).unwrap_or(middle))?; let q = place(b, p.1)?; (p, q) };
            let cost = ((from.1.0 - to.1.0).abs() + (from.1.1 - to.1.1).abs()) as f32 + if busy.contains(&from.0) { 40. } else { 0. };
            Some((cost, (from.0, from.1), (to.0, to.1)))
        };
        for (i, n) in nodes.iter().enumerate() {
            for d in &done {
                // The last hole of a row is for its own wire, so that others can still be reached.
                let tight = matches!(d, Node::Strip(s) if t.free(*s) < 2) && nodes.len() > 1;
                if let Some(mut w) = way(t, d, n, &busy) {
                    w.0 += if tight { 15. } else { 0. };
                    if best.as_ref().is_none_or(|(b, _)| w.0 < b.0) {
                        best = Some((w, i));
                    }
                }
            }
        }
        let Some(((cost, a, b), i)) = best else { bail!("a row on the breadboard is full, so not every wire has a hole") };
        // A rail on the way is better than a long wire.
        let helper = helpers.iter().enumerate().filter_map(|(h, s)| {
            let w = way(t, &Node::Strip(*s), &nodes[i], &busy)?;
            Some((w.0, h))
        }).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|h| h.0 + 8. < cost);
        if let Some((_, h)) = helper {
            nodes.push(Node::Strip(helpers.remove(h)));
            // Its own wire to the others comes first.
            let last = nodes.len() - 1;
            let w = done.iter().filter_map(|d| way(t, d, &nodes[last], &busy)).min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, a, b)) = w else { bail!("a row on the breadboard is full, so not every wire has a hole") };
            let n = nodes.remove(last);
            join(t, a, b, color, &mut busy);
            done.push(n);
            continue;
        }
        join(t, a, b, color, &mut busy);
        done.push(nodes.remove(i));
    }
    Ok(())
}

fn join(t: &mut Table, a: (End, (i32, i32)), b: (End, (i32, i32)), color: usize, busy: &mut HashSet<End>) {
    t.c.connect(a.0, b.0, color);
    for (end, at) in [a, b] {
        busy.insert(end);
        t.taken.insert(at);
    }
}

/// `R2` becomes `resistor2` where the number is free, as it was before if this was drawn from a
/// breadboard. The robot's world and the tests know the parts by their numbers.
fn renumber<'a>(c: &mut Circuit, names: impl Iterator<Item = &'a (String, u32)>) -> HashMap<u32, u32> {
    let mut new: HashMap<u32, u32> = HashMap::new();
    let mut taken: HashSet<u32> = HashSet::new();
    for (name, id) in names {
        // `U3A` and `U3B` are one chip.
        let name = name.strip_suffix(['A', 'B']).filter(|n| n.ends_with(|c: char| c.is_ascii_digit())).unwrap_or(name);
        let digits = &name[name.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
        if let Some(n) = digits.parse::<u32>().ok().filter(|n| (1..100_000).contains(n) && !new.contains_key(id)) && taken.insert(n) {
            new.insert(*id, n);
        }
    }
    let mut next = 1;
    let mut fresh = |id: u32| *new.entry(id).or_insert_with(|| {
        while !taken.insert(next) {
            next += 1;
        }
        next
    });
    for p in &mut c.parts {
        p.id = fresh(p.id);
    }
    for w in &mut c.wires {
        w.id = fresh(w.id);
        (w.a.part, w.b.part) = (fresh(w.a.part), fresh(w.b.part));
    }
    new
}

/// The breadboard has to join the same legs as the drawing, no more and no less.
fn check(c: &Circuit, board: &Board, reals: &[Real], placed: &[(u32, usize)], on: &BTreeMap<String, String>) -> Result<()> {
    let nets = c.nets(board);
    let pins = c.board_part().map(|b| (b.id, b));
    let of_board = on.iter().filter_map(|(p, net)| { let (id, b) = pins?; Some((nets.of(id, b.terminal(p, board)?), net)) });
    let of_parts = placed.iter().flat_map(|(id, i)| reals[*i].legs.iter().map(|(t, net)| (nets.of(*id, *t), net)));
    let (mut there, mut back): (HashMap<usize, &String>, HashMap<&String, usize>) = Default::default();
    for (n, net) in of_board.chain(of_parts) {
        ensure!(*there.entry(n).or_insert(net) == net && *back.entry(net).or_insert(n) == n, "the wires for the net {net} did not come out right. Please report this");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BOARDS, by_id};
    use crate::project::Template;
    use crate::schematic::{examples, from_circuit, kicad, import};

    fn build(s: &Schematic, board: &Board) -> Built {
        let b = to_circuit(s, board).unwrap();
        tidy(&b.circuit, board);
        b
    }

    /// One hole holds one thing, nothing lies on something else, and no leg misses its hole.
    fn tidy(c: &Circuit, board: &Board) {
        let (bases, parts): (Vec<&Part>, Vec<&Part>) = c.parts.iter().partition(|p| p.kind.columns().is_some());
        let holes: HashSet<(i32, i32)> = bases.iter().flat_map(|b| (0..b.terminal_count(board)).map(|t| b.position(t, board))).collect();
        let mut taken: HashMap<(i32, i32), String> = HashMap::new();
        for p in &parts {
            let legs: Vec<_> = (0..p.terminal_count(board)).map(|t| p.position(t, board)).collect();
            let inside = legs.iter().filter(|l| holes.contains(l)).count();
            assert!(inside == 0 || inside == legs.len(), "{:?} is half in", p.kind);
            for (t, l) in legs.into_iter().enumerate() {
                let new = format!("{:?}{}.{}", p.kind, p.id, p.terminal_name(t, board));
                assert_eq!(taken.insert(l, new.clone()), None, "{new}");
            }
            for q in parts.iter().filter(|q| q.id < p.id) {
                let (a, b) = (p.bounds(board), q.bounds(board));
                assert!(a.0 >= b.2 || b.0 >= a.2 || a.1 >= b.3 || b.1 >= a.3, "{:?} lies on {:?}", p.kind, q.kind);
            }
        }
        for w in &c.wires {
            for e in [w.a, w.b].into_iter().filter(|e| c.part(e.part).unwrap().kind.columns().is_some()) {
                let at = c.end_position(e, board).unwrap();
                assert_eq!(taken.insert(at, format!("wire {}", w.id)), None, "wire {}", w.id);
            }
        }
    }

    fn kinds(c: &Circuit) -> BTreeMap<String, usize> {
        let mut all = BTreeMap::new();
        c.parts.iter().filter(|p| p.kind.columns().is_none()).for_each(|p| *all.entry(format!("{:?} {} {}", p.kind, p.model, (p.value * 1e3).round() / 1e3)).or_default() += 1);
        all
    }

    /// Breadboard, drawing, breadboard: the same parts with the same connections.
    #[test]
    fn a_drawing_of_the_breadboard_goes_back_onto_one() {
        for board in BOARDS {
            for t in Template::ALL.into_iter().filter(|t| t.fits(board)) {
                let first = Circuit::starter(t, board);
                if first.parts.len() < 3 || first.parts.iter().all(|p| p.kind.columns().is_some() || matches!(p.kind, Kind::Board | Kind::Camera)) {
                    continue;
                }
                let drawn = from_circuit(&first, board);
                let b = to_circuit(&drawn, board).unwrap_or_else(|e| panic!("{t:?} on {}: {e:#}", board.id));
                tidy(&b.circuit, board);
                let mut want = kinds(&first);
                // Parts from the project's own files are left out, and that is told.
                let own = |k: &Kind| matches!(k, Kind::Own(_));
                want.retain(|k, _| !k.starts_with("Camera") && !k.starts_with("Own"));
                if first.parts.iter().any(|p| own(&p.kind)) {
                    assert!(b.notes.iter().any(|n| n.contains("is left out")), "{t:?} on {}: {:?}", board.id, b.notes);
                    assert_eq!(kinds(&b.circuit).keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "{t:?} on {}", board.id);
                    continue;
                }
                assert_eq!(kinds(&b.circuit).keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "{t:?} on {}", board.id);
                for p in first.parts.iter().filter(|p| p.kind.columns().is_none() && p.kind != Kind::Camera) {
                    assert_eq!(b.circuit.part(p.id).map(|q| q.kind), Some(p.kind), "{t:?} on {}: number {}", board.id, p.id);
                }
                let mut ids = HashSet::new();
                assert!(b.circuit.parts.iter().map(|p| p.id).chain(b.circuit.wires.iter().map(|w| w.id)).all(|id| ids.insert(id)));
                // The same nets, whatever they are called.
                let nets = |s: &Schematic| {
                    let count = |set: BTreeSet<BTreeSet<String>>| { let mut n: Vec<usize> = set.into_iter().map(|s| s.len()).collect(); n.sort(); n };
                    count(kicad::tests::joined(s))
                };
                assert_eq!(nets(&from_circuit(&b.circuit, board)), nets(&drawn), "{t:?} on {}", board.id);
            }
        }
    }

    #[test]
    fn a_small_circuit_needs_few_wires() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let s = import("LED\nV1 vcc 0 9\nR1 vcc a 470\nD1 a c LED_GREEN\nQ1 c b 0 BC547\nR2 gpio4 b 1k\n.end\n").schematic;
        let b = build(&s, board);
        assert_eq!(b.parts.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["V1", "R1", "D1", "Q1", "R2"]);
        let c = &b.circuit;
        assert_eq!(c.part(b.parts[2].1).unwrap().model().unwrap().name, "Green");
        assert_eq!(c.part(b.parts[0].1).unwrap().value, 9.);
        // Two from the battery, one for the pin, one for its ground, and few more.
        assert!((4..=7).contains(&c.wires.len()), "{} wires", c.wires.len());
        let nets = c.nets(board);
        let of = |part: usize, leg: &str| { let p = c.part(b.parts[part].1).unwrap(); nets.of(p.id, p.terminal(leg, board).unwrap()) };
        let esp = c.board_part().unwrap();
        assert_eq!(of(4, "1"), nets.of(esp.id, esp.terminal("GPIO4", board).unwrap()));
        assert_eq!(of(3, "E"), nets.of(esp.id, esp.terminal("GND", board).unwrap()));
        assert_eq!(of(1, "2"), of(2, "A"));
        assert!(b.notes.is_empty(), "{:?}", b.notes);
    }

    #[test]
    fn what_is_different_is_said() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let s = import("Many\nV1 in 0 3.3\nVS sig 0 SIN(1 0.5 2k)\nR1 in out 10meg\nC1 out 0 10n\nI1 out x 1m\nQ1 x sig 0 2N3904\nVM x y 0\nR2 y in 1k\n.model 2N3904 NPN\n.end\n").schematic;
        let b = build(&s, board);
        let all = b.notes.join("\n");
        for part in ["V1 is the 3V3 pin of the ESP32", "R1 has 1 MΩ here instead of 10 MΩ", "C1 has 100 nF here instead of 10 nF", "I1 is left out", "Q1 is a 2N2222 here"] {
            assert!(all.contains(part), "{part} is not in\n{all}");
        }
        assert!(!b.parts.iter().any(|p| p.0 == "I1" || p.0 == "V1" || p.0 == "VM"));
        // The meter is no more than a wire.
        let (nets, c) = (b.circuit.nets(board), &b.circuit);
        let leg = |name: &str, leg: &str| { let p = c.part(b.parts.iter().find(|p| p.0 == name).unwrap().1).unwrap(); nets.of(p.id, p.terminal(leg, board).unwrap()) };
        assert_eq!(leg("Q1", "C"), leg("R2", "1"));
        let empty = to_circuit(&import("Only a source\nI1 a 0 1m\n.end\n").schematic, board).unwrap_err();
        assert!(empty.to_string().contains("I1 is left out"), "{empty}");
    }

    /// Four op-amps take two chips, a 555 finds its legs, and all of it comes back.
    #[test]
    fn two_op_amps_share_a_chip() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let mut c = Circuit::new(board);
        let esp = c.board_part().unwrap().id;
        let ids: Vec<u32> = [(Kind::OpAmp, 0), (Kind::OpAmp, 1), (Kind::Comparator, 0), (Kind::Timer, 0), (Kind::Timer, 1)].into_iter().map(|(kind, model)| {
            let id = c.add(kind, 100, 20 * c.parts.len() as i32);
            c.part_mut(id).unwrap().model = model;
            let last = c.add(Kind::Resistor, 200, 20 * c.parts.len() as i32);
            for t in 0..8 {
                let pad = match c.part(id).unwrap().terminal_name(t, board).as_str() { "VCC" => "5V", "GND" => "GND", _ => ["GPIO25", "GPIO26", "GPIO27", "GPIO32", "GPIO33"][t % 5] };
                let pad = c.part(esp).unwrap().terminal(pad, board).unwrap();
                c.connect(End { part: id, terminal: t }, End { part: esp, terminal: pad }, 0);
            }
            c.connect(End { part: id, terminal: 0 }, End { part: last, terminal: 0 }, 0);
            c.connect(End { part: id, terminal: 1 }, End { part: last, terminal: 1 }, 0);
            id
        }).collect();
        let drawn = from_circuit(&c, board);
        let b = build(&drawn, board);
        assert!(b.notes.is_empty(), "{:?}", b.notes);
        for id in &ids {
            let (old, new) = (c.part(*id).unwrap(), b.circuit.part(*id).unwrap());
            assert_eq!((old.kind, old.model), (new.kind, new.model));
        }
        assert_eq!(kinds(&b.circuit), kinds(&c));
        assert_eq!(kicad::tests::joined(&from_circuit(&b.circuit, board)).len(), kicad::tests::joined(&drawn).len());
        assert!(b.parts.iter().filter(|p| p.1 == ids[0]).map(|p| p.0.clone()).eq([format!("U{}A", ids[0]), format!("U{}B", ids[0])]));
        // The examples of the schematic editor, on the breadboard.
        for (slug, kind) in [("active-filter", Kind::OpAmp), ("timer-555", Kind::Timer), ("buck-converter", Kind::Coil)] {
            let b = build(&(examples::EXAMPLES.iter().find(|e| e.slug == slug).unwrap().build)(), board);
            assert!(b.circuit.parts.iter().any(|p| p.kind == kind), "{slug}: {:?}", b.notes);
            assert!(!b.notes.iter().any(|n| n.starts_with("U1 is left out")), "{:?}", b.notes);
        }
    }

    /// Every example and a large ladder find their places.
    #[test]
    fn all_sizes_fit() {
        let board = by_id("esp32-devkit-v1").unwrap();
        for e in examples::EXAMPLES {
            build(&(e.build)(), board);
        }
        let ladder: String = (0..70).map(|i| format!("R{i} n{i} n{} 1k\nC{i} n{} 0 1u\n", i + 1, i + 1)).collect();
        let b = build(&import(&format!("Ladder\nV1 n0 0 9\n{ladder}.end\n")).schematic, board);
        assert_eq!(b.parts.len(), 141);
    }

    #[test]
    fn pictures() {
        let Some(to) = std::env::var_os("SOLDER_BUILT") else { return };
        let board = by_id("esp32-devkit-v1").unwrap();
        let s = import("LED\nV1 vcc 0 9\nR1 vcc a 470\nD1 a c LED_GREEN\nQ1 c b 0 BC547\nR2 gpio4 b 1k\n.end\n").schematic;
        for (name, s) in [("led".to_string(), s)].into_iter().chain(examples::EXAMPLES.iter().map(|e| (e.slug.to_string(), (e.build)()))).chain([("line".to_string(), from_circuit(&Circuit::starter(Template::LineFollower, board), board))]) {
            let Ok(b) = to_circuit(&s, board) else { continue };
            println!("{name}: {} parts, {} wires, {:?}", b.parts.len(), b.circuit.wires.len(), b.notes);
            std::fs::write(std::path::Path::new(&to).join(format!("{name}.json")), serde_json::to_string_pretty(&b.circuit).unwrap()).unwrap();
        }
    }
}
