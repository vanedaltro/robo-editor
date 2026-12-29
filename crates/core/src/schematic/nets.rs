//! What is connected with what on a sheet, and what each net is called.

use super::{LabelKind, Library, Part, Point, Sheet};
use crate::spice::parse::is_ground;
use std::collections::HashMap;

/// Everything that is joined together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    /// As SPICE gets it: `0` for ground, a name from the drawing, or one after the pin that was
    /// placed first, such as `R1_2`. New parts do not change the names of old nets.
    pub name: String,
    /// The name comes from a label.
    pub named: bool,
    /// It is the same net on every sheet.
    pub global: bool,
    /// Parts, and which of their pins.
    pub pins: Vec<(u32, usize)>,
    pub wires: Vec<u32>,
    pub labels: Vec<u32>,
    /// Other names that labels give it.
    pub also: Vec<String>,
    /// Of a bus, the net of each bit, in the order of its name: `q[3:0]` starts with `q[3]`.
    /// SPICE knows only these. Empty for a single wire.
    pub bits: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Connections {
    pub nets: Vec<Net>,
    /// The index of the net of each pin, wire and label.
    pub of_pin: HashMap<(u32, usize), usize>,
    pub of_wire: HashMap<u32, usize>,
    pub of_label: HashMap<u32, usize>,
}

impl Connections {
    pub fn pin(&self, part: u32, pin: usize) -> Option<&Net> {
        self.of_pin.get(&(part, pin)).map(|n| &self.nets[*n])
    }
    pub fn wire(&self, wire: u32) -> Option<&Net> {
        self.of_wire.get(&wire).map(|n| &self.nets[*n])
    }
    /// The nets that a pin of this width is on: one, or one for each bit. The lowest bits meet
    /// if a bus has another width, which [`super::check`] reports.
    pub fn nodes(&self, part: u32, pin: usize, width: usize) -> Vec<Option<usize>> {
        let Some(net) = self.of_pin.get(&(part, pin)) else { return vec![None; width] };
        let one = [*net];
        let bits = if self.nets[*net].bits.is_empty() { &one[..] } else { &self.nets[*net].bits };
        (0..width).rev().map(|i| bits.len().checked_sub(i + 1).map(|at| bits[at])).collect()
    }
    /// A net with what carries the same: the bits of a bus, and the buses that a bit is in.
    pub fn with(&self, net: usize) -> Vec<usize> {
        let mut out = vec![net];
        let bits = self.nets.get(net).map_or(&[][..], |n| &n.bits);
        out.extend(bits);
        out.extend((0..self.nets.len()).filter(|i| self.nets[*i].bits.iter().any(|b| *b == net || bits.contains(b)) && *i != net));
        out
    }
    pub fn named(&self, name: &str) -> Option<&Net> {
        self.nets.iter().find(|n| n.name.eq_ignore_ascii_case(name))
    }
    /// The net that touches a place: under the cursor, for example.
    pub fn at(&self, sheet: &Sheet, library: &Library, p: Point) -> Option<usize> {
        if let Some(w) = sheet.wires.iter().find(|w| w.touches(p)) {
            return self.of_wire.get(&w.id).copied();
        }
        let pin = sheet.parts.iter().find_map(|part| {
            let i = part.pins(library.get(&part.symbol)?).position(|at| at == p)?;
            self.of_pin.get(&(part.id, i)).copied()
        });
        pin.or_else(|| sheet.labels.iter().find(|l| l.at == p).and_then(|l| self.of_label.get(&l.id).copied()))
    }
}

/// The names of the bits of a vector such as `q[3:0]`, in its order. None for any other name.
pub fn vector(name: &str) -> Option<Vec<String>> {
    let (base, range) = name.trim().strip_suffix(']')?.split_once('[')?;
    let (a, b) = range.split_once(':')?;
    let (a, b): (i32, i32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    let base = base.trim();
    if base.is_empty() || a < 0 || b < 0 || a == b || a.abs_diff(b) >= WIDEST {
        return None;
    }
    let step = if a > b { -1 } else { 1 };
    Some((0..=(b - a).abs()).map(|i| format!("{base}[{}]", a + i * step)).collect())
}
/// More bits than this are no wire to draw.
const WIDEST: u32 = 256;

/// How many wires a pin or name stands for.
pub fn width(name: &str) -> usize {
    vector(name).map_or(1, |v| v.len())
}

/// The wires that are drawn thick. Quick for a sheet without buses.
pub fn bus_wires(sheet: &Sheet, library: &Library) -> std::collections::HashSet<u32> {
    let some = sheet.labels.iter().any(|l| vector(&l.text).is_some()) || sheet.parts.iter().filter_map(|p| library.get(&p.symbol)).any(|s| s.id.contains(':') && s.pins.iter().any(|p| vector(&p.name).is_some()));
    if !some {
        return Default::default();
    }
    connections(sheet, library).nets.into_iter().filter(|n| !n.bits.is_empty()).flat_map(|n| n.wires).collect()
}

/// What a bus says, from the voltages of its bits, the highest first: `0x2A`, with an `x` for
/// four bits of which one is neither high nor low. `high` is the voltage of a one.
pub fn number(volts: &[f64], high: f64) -> String {
    let bit = |v: &f64| if *v >= high * 0.6 { Some(1) } else if *v <= high * 0.4 { Some(0) } else { None };
    let digit = |four: &[f64]| four.iter().try_fold(0u32, |n, v| Some(n * 2 + bit(v)?)).and_then(|n| char::from_digit(n, 16)).map_or('x', |c| c.to_ascii_uppercase());
    let (first, rest) = volts.split_at(volts.len() % 4);
    let digits = Some(first).filter(|f| !f.is_empty()).into_iter().chain(rest.chunks(4)).map(digit);
    format!("0x{}", digits.collect::<String>())
}

/// What plots a bus as a number. `path` leads to its sheet, such as `X1.`, and `bits` are the
/// names of its nets for the simulator.
pub fn curve(path: &str, name: &str, bits: &[String], high: f64) -> String {
    let own = vector(&format!("{path}{name}")).filter(|v| v.len() == bits.len() && v.iter().zip(bits).all(|(a, b)| word(a).eq_ignore_ascii_case(b)));
    let of = if own.is_some() { format!("{path}{name}") } else { bits.join(", ") };
    if high == 5. { format!("bus({of})") } else { format!("bus({of}, {high})") }
}

/// The voltage of a one on a bus: `vhigh` of the first module on it.
pub fn high(sheet: &Sheet, net: &Net) -> f64 {
    let given = |id: u32| crate::spice::value::parse(sheet.part(id)?.params.iter().find(|p| p.0.eq_ignore_ascii_case("vhigh"))?.1);
    net.pins.iter().find_map(|p| given(p.0)).unwrap_or(5.)
}

/// A name that SPICE reads as one word.
pub fn word(name: &str) -> String {
    let t: String = name.trim().chars().map(|c| if c.is_whitespace() || c.is_control() || "(){}[],;='\"*/$#:|\\".contains(c) { '_' } else { c }).collect();
    match t.to_lowercase().as_str() {
        "" => "_".into(),
        // The simulator would take these for the axis of a plot.
        "time" | "frequency" => t + "_",
        _ => t,
    }
}

/// A place and a number in one integer, which sorts by the first coordinate, then by the
/// second. Much faster than a tuple where the compiler does not optimise.
fn packed(a: i32, b: i32, n: u32) -> u128 {
    let part = |v: i32| (v as u32 ^ 0x8000_0000) as u128;
    part(a) << 64 | part(b) << 32 | n as u128
}

struct Joined(Vec<u32>);

impl Joined {
    fn root(&mut self, mut i: u32) -> u32 {
        while self.0[i as usize] != i {
            self.0[i as usize] = self.0[self.0[i as usize] as usize];
            i = self.0[i as usize];
        }
        i
    }
    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b) as usize] = a.min(b);
    }
}

/// Wires that touch each other and stand for more than one.
struct Bus {
    /// The first pin, wire or label of it.
    first: u32,
    /// Where its bits are, behind all labels.
    at: usize,
    /// The end of its longest name, such as `[3:0]`.
    range: String,
    /// What labels call each bit: how much that counts, which label, and the name.
    names: Vec<Vec<(u8, u32, String)>>,
}

/// Finds the buses, by the pins and names that are vectors, and joins their bits with what has
/// the same name.
#[allow(clippy::too_many_arguments)]
fn buses(sheet: &Sheet, library: &Library, pins: &[(u32, usize)], parts: &[&Part], joined: &mut Joined, names: &mut HashMap<String, u32>, (first_label, first_bit): (usize, usize)) -> HashMap<u32, Bus> {
    // The longest vector on each, and where it is.
    let mut wide: HashMap<u32, Vec<String>> = HashMap::new();
    let mut found = |joined: &mut Joined, n: usize, name: &str| {
        if let Some(v) = vector(name) {
            let old = wide.entry(joined.root(n as u32)).or_default();
            if v.len() > old.len() {
                *old = v;
            }
        }
    };
    for (i, l) in sheet.labels.iter().enumerate().filter(|(_, l)| l.text.contains(':')) {
        found(joined, first_label + i, &l.text);
    }
    for part in parts {
        let Some(s) = library.get(&part.symbol).filter(|s| s.pins.iter().any(|p| p.name.contains(':'))) else { continue };
        let first = pins.partition_point(|p| p.0 < part.id);
        s.pins.iter().enumerate().for_each(|(i, p)| found(joined, first + i, &p.name));
    }
    let mut wide: Vec<_> = wide.into_iter().collect();
    wide.sort();
    let mut out = HashMap::new();
    let mut at = 0;
    for (first, bits) in wide {
        joined.0.extend((0..bits.len()).map(|i| (first_bit + at + i) as u32));
        let number = |b: &String| b[b.rfind('[').unwrap_or(0)..].trim_matches(['[', ']']).to_string();
        let range = format!("[{}:{}]", number(&bits[0]), number(&bits[bits.len() - 1]));
        out.insert(first, Bus { first, at, range, names: vec![Vec::new(); bits.len()] });
        at += bits.len();
        for (i, l) in sheet.labels.iter().enumerate().filter(|(_, l)| l.kind.has_text() && !l.text.trim().is_empty() && !is_ground(l.text.trim())) {
            if joined.root((first_label + i) as u32) != first {
                continue;
            }
            // A plain name on a bus names all of it.
            let own = vector(&l.text).unwrap_or_else(|| bits.iter().map(|b| format!("{}{}", l.text.trim(), &b[b.rfind('[').unwrap_or(0)..])).collect());
            let rank = match l.kind { LabelKind::Power => 1, LabelKind::Net => 3, _ => 2 };
            let bus = out.get_mut(&first).expect("just put there");
            for (name, given) in own.into_iter().rev().zip(bus.names.iter_mut().rev()) {
                given.push((rank, l.id, name));
            }
        }
    }
    for bus in out.values() {
        for (i, name) in bus.names.iter().enumerate().flat_map(|(i, names)| names.iter().map(move |n| (i, &n.2))) {
            let bit = (first_bit + bus.at + i) as u32;
            let same = names.entry(word(name).to_lowercase()).or_insert(bit);
            // The name of one bit on a whole bus is a mistake, and must not make it that bit.
            if out.contains_key(&joined.root(*same)) {
                *same = bit;
            }
            joined.join(*same, bit);
        }
    }
    out
}

/// Works out the nets of one sheet.
pub fn connections(sheet: &Sheet, library: &Library) -> Connections {
    // One number for each pin, wire and label, in this order.
    let mut parts: Vec<&Part> = sheet.parts.iter().collect();
    // The order of age, so that names and numbers do not depend on edits.
    parts.sort_by_key(|p| p.id);
    let mut pins: Vec<(u32, usize)> = Vec::new();
    let mut places: Vec<(i32, i32, u32)> = Vec::with_capacity(3 * sheet.parts.len() + 2 * sheet.wires.len() + sheet.labels.len());
    for part in &parts {
        for (i, at) in library.get(&part.symbol).into_iter().flat_map(|s| part.pins(s)).enumerate() {
            places.push((at.x, at.y, pins.len() as u32));
            pins.push((part.id, i));
        }
    }
    let first_wire = pins.len();
    let first_label = first_wire + sheet.wires.len();
    let first_bit = first_label + sheet.labels.len();
    for (i, w) in sheet.wires.iter().enumerate() {
        let n = (first_wire + i) as u32;
        places.push((w.from.x, w.from.y, n));
        places.push((w.to.x, w.to.y, n));
    }
    for (i, l) in sheet.labels.iter().enumerate() {
        places.push((l.at.x, l.at.y, (first_label + i) as u32));
    }
    let mut joined = Joined((0..first_bit as u32).collect());

    // Sorted by columns, then by rows: each wire finds what lies on it in one of them.
    let mut columns: Vec<u128> = places.iter().map(|(x, y, n)| packed(*x, *y, *n)).collect();
    let mut rows: Vec<u128> = places.iter().map(|(x, y, n)| packed(*y, *x, *n)).collect();
    columns.sort_unstable();
    rows.sort_unstable();
    let mut last = u128::MAX;
    for p in &columns {
        if p >> 32 == last >> 32 {
            joined.join(last as u32, *p as u32);
        }
        last = *p;
    }
    for (i, w) in sheet.wires.iter().enumerate() {
        let (list, line, a, b) = if w.level() { (&rows, w.from.y, w.from.x, w.to.x) } else { (&columns, w.from.x, w.from.y, w.to.y) };
        let (first, last) = (packed(line, a.min(b), 0), packed(line, a.max(b), u32::MAX));
        let mut at = list.partition_point(|p| *p < first);
        while at < list.len() && list[at] <= last {
            joined.join(list[at] as u32, (first_wire + i) as u32);
            at += 1;
        }
    }
    // The same name joins, wherever it is.
    let mut names: HashMap<String, u32> = HashMap::new();
    for (i, l) in sheet.labels.iter().enumerate() {
        let n = (first_label + i) as u32;
        let text = l.text.trim();
        let key = if l.kind == LabelKind::Ground || is_ground(text) { "0".into() } else { word(text).to_lowercase() };
        if key == "_" || l.kind == LabelKind::Junction {
            continue;
        }
        let same = *names.entry(key).or_insert(n);
        joined.join(same, n);
    }

    let buses = buses(sheet, library, &pins, &parts, &mut joined, &mut names, (first_label, first_bit));

    let mut out = Connections::default();
    let mut index: HashMap<u32, usize> = HashMap::new();
    let mut net_of = |out: &mut Connections, joined: &mut Joined, n: usize| {
        let root = joined.root(n as u32);
        *index.entry(root).or_insert_with(|| {
            out.nets.push(Net::default());
            out.nets.len() - 1
        })
    };
    for (n, pin) in pins.iter().enumerate() {
        let net = net_of(&mut out, &mut joined, n);
        out.nets[net].pins.push(*pin);
        out.of_pin.insert(*pin, net);
    }
    for (i, w) in sheet.wires.iter().enumerate() {
        let net = net_of(&mut out, &mut joined, first_wire + i);
        out.nets[net].wires.push(w.id);
        out.of_wire.insert(w.id, net);
    }
    let mut given: Vec<Vec<(u8, u32, String)>> = vec![Vec::new(); out.nets.len()];
    for (i, l) in sheet.labels.iter().enumerate() {
        let net = net_of(&mut out, &mut joined, first_label + i);
        out.of_label.insert(l.id, net);
        given.resize(out.nets.len(), Vec::new());
        if l.kind == LabelKind::Junction {
            continue;
        }
        out.nets[net].labels.push(l.id);
        // SPICE never sees the name of a bus, so it stays as somebody wrote it.
        let text = match buses.get(&joined.root((first_label + i) as u32)) {
            Some(bus) if !l.text.trim().is_empty() => match vector(&l.text) {
                Some(_) => l.text.trim().to_string(),
                None => format!("{}{}", l.text.trim(), bus.range),
            },
            _ => word(&l.text),
        };
        // Ground wins over a supply, that over a port, and that over a plain name.
        let rank = match l.kind {
            _ if l.kind == LabelKind::Ground || is_ground(&text) => 0,
            LabelKind::Power => 1,
            LabelKind::Net => 3,
            _ => 2,
        };
        if rank == 0 || text != "_" {
            given[net].push((rank, l.id, if rank == 0 { "0".into() } else { text }));
        }
    }
    // The bits, in the order of the drawing, so that the same circuit has the same text.
    // What each of these pins calls the bit.
    let mut called: HashMap<(usize, u32, usize), String> = HashMap::new();
    let mut order: Vec<&Bus> = buses.values().collect();
    order.sort_by_key(|b| b.first);
    for bus in order {
        let net = net_of(&mut out, &mut joined, bus.first as usize);
        for (i, name) in bus.names.iter().enumerate() {
            let bit = net_of(&mut out, &mut joined, first_bit + bus.at + i);
            given.resize(out.nets.len(), Vec::new());
            out.nets[net].bits.push(bit);
            given[bit].extend(name.iter().map(|(rank, id, text)| (*rank, *id, word(text))));
        }
        let own = std::mem::take(&mut out.nets[net].pins);
        for (part, pin) in &own {
            let symbol = library.get(&parts[parts.partition_point(|p| p.id < *part)].symbol);
            let name = symbol.map_or("", |s| &s.pins[*pin].name);
            let bits = vector(name).unwrap_or_else(|| vec![name.into()]);
            for (bit, name) in out.nodes(*part, *pin, bits.len()).into_iter().zip(bits) {
                let Some(bit) = bit else { continue };
                out.nets[bit].pins.push((*part, *pin));
                called.insert((bit, *part, *pin), name);
            }
        }
        out.nets[net].pins = own;
    }
    given.resize(out.nets.len(), Vec::new());
    // A pin of a bus is as old as its part.
    if !buses.is_empty() {
        out.nets.iter_mut().for_each(|n| n.pins.sort());
    }
    let mut taken: std::collections::HashSet<String> = given.iter().flatten().map(|g| g.2.to_lowercase()).collect();
    for (i, (net, mut names)) in out.nets.iter_mut().zip(given).enumerate() {
        names.sort();
        if let Some((rank, _, name)) = names.first() {
            (net.name, net.named, net.global) = (name.clone(), true, *rank < 2);
            for (_, _, other) in &names[1..] {
                if !other.eq_ignore_ascii_case(&net.name) && !net.also.iter().any(|a| a.eq_ignore_ascii_case(other)) {
                    net.also.push(other.clone());
                }
            }
            continue;
        }
        // No name for SPICE, so it can have brackets and be there twice.
        if !net.bits.is_empty() {
            let pin = net.pins.first().and_then(|(id, pin)| {
                let part = parts[parts.partition_point(|p| p.id < *id)];
                Some(format!("{}_{}", part.name, library.get(&part.symbol)?.pins.get(*pin)?.name))
            });
            net.name = pin.unwrap_or_else(|| format!("wire_{}", net.wires.iter().min().unwrap_or(&0)));
            continue;
        }
        // Pins come in the order of their parts' age.
        let mut name = match net.pins.first() {
            Some((id, pin)) => {
                let part = parts[parts.partition_point(|p| p.id < *id)];
                let own = library.get(&part.symbol).and_then(|s| s.pins.get(*pin)).map_or("", |p| &p.name);
                let own = called.get(&(i, *id, *pin)).map_or(own, |bit| bit);
                word(&format!("{}_{}", part.name, match own { "+" => "p", "-" => "n", p => p }))
            }
            None => format!("wire_{}", net.wires.iter().min().unwrap_or(&0)),
        };
        while !taken.insert(name.to_lowercase()) {
            name.push('_');
        }
        net.name = name;
    }
    out
}

/// Pairs of nets that an edit joined, by their names before. For a warning after a move
/// or a wire that touches more than it should.
pub fn joined(before: &Connections, after: &Connections) -> Vec<(String, String)> {
    let mut first: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut pins: Vec<_> = before.of_pin.iter().collect();
    pins.sort();
    for (pin, old) in pins {
        let Some(new) = after.of_pin.get(pin) else { continue };
        let same = *first.entry(*new).or_insert(*old);
        // A net with one pin was not connected yet, and connecting it is what people want.
        if same != *old && before.nets[same].pins.len() > 1 && before.nets[*old].pins.len() > 1 {
            let pair = (before.nets[same].name.clone(), before.nets[*old].name.clone());
            if !out.contains(&pair) {
                out.push(pair);
            }
        }
    }
    out
}
