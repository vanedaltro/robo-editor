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
    for (i, w) in sheet.wires.iter().enumerate() {
        let n = (first_wire + i) as u32;
        places.push((w.from.x, w.from.y, n));
        places.push((w.to.x, w.to.y, n));
    }
    for (i, l) in sheet.labels.iter().enumerate() {
        places.push((l.at.x, l.at.y, (first_label + i) as u32));
    }
    let mut joined = Joined((0..(first_label + sheet.labels.len()) as u32).collect());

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
        let text = word(&l.text);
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
    let mut taken: std::collections::HashSet<String> = given.iter().flatten().map(|g| g.2.to_lowercase()).collect();
    for (net, mut names) in out.nets.iter_mut().zip(given) {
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
        // Pins come in the order of their parts' age.
        let mut name = match net.pins.first() {
            Some((id, pin)) => {
                let part = parts[parts.partition_point(|p| p.id < *id)];
                let pin = library.get(&part.symbol).and_then(|s| s.pins.get(*pin)).map_or("", |p| &p.name);
                word(&format!("{}_{}", part.name, match pin { "+" => "p", "-" => "n", p => p }))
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
