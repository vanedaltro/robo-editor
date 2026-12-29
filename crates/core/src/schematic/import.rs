//! Makes a schematic from a SPICE file, with a simple layout: signals run from left to
//! right, supplies are above, ground is below. Where a wire would run into something, both
//! ends get the name of the net instead, so the result is always the same circuit.

use super::edit::{self, Ids};
use super::netlist::natural;
use super::route::Router;
use super::symbols::{Library, Symbol, read_form};
use super::{Directive, Imported, Label, LabelKind, Part, Point, Schematic, Setup, models, nets, pt};
use crate::spice::parse::{self, CardKind, Element, Source, is_ground};
use crate::spice::{Analysis, Problem, value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

pub struct Import {
    pub schematic: Schematic,
    /// What could not become a part, and what was left out.
    pub problems: Vec<Problem>,
}

/// An element as a part, with the nets in the order of the symbol's pins.
pub(crate) struct Found {
    pub symbol: String,
    pub value: String,
    pub params: BTreeMap<String, String>,
    pub nets: Vec<String>,
}

/// The types of models by name, both in small letters. P-channel power MOSFETs count as `pmos`.
pub(crate) fn kinds(cards: &[parse::Card]) -> HashMap<String, String> {
    let models = cards.iter().filter(|c| c.word() == ".model").filter_map(|c| parse::model(&c.text).map(|m| (c, m)));
    models
        .map(|(c, m)| {
            let p_channel = m.kind == "vdmos" && c.text.to_lowercase().contains("pchan");
            (m.name.to_lowercase(), if p_channel { "pmos".into() } else { m.kind })
        })
        .collect()
}

/// Finds the symbol for an element. `current` is tried first, so that a changed value does not
/// turn an electrolytic capacitor into another one.
pub(crate) fn find(e: &Element, kinds: &HashMap<String, String>, library: &Library, current: Option<&Symbol>) -> Option<Found> {
    let kind = |name: &str| kinds.get(&name.to_lowercase()).cloned().or_else(|| models::find(name).map(|m| m.kind.to_string())).unwrap_or_default();
    let same_letter = |s: &&Symbol| s.spice.letter == e.letter() && s.spice.module.is_none();
    let model = kind(&e.value);
    let id: String = match e.letter() {
        'V' | 'I' => return source(e, e.source.as_ref()?, current),
        'R' => "resistor".into(),
        'C' => "capacitor".into(),
        'L' => "inductor".into(),
        'K' => "coupling".into(),
        'D' => match model.as_str() {
            "zener" => "zener",
            "led" => "led",
            _ => "diode",
        }
        .into(),
        'Q' => if model == "pnp" { "pnp" } else { "npn" }.into(),
        'J' => if model == "pjf" { "pjf" } else { "njf" }.into(),
        'M' => {
            let own_bulk = e.nodes.len() == 4 && !e.nodes[3].eq_ignore_ascii_case(&e.nodes[2]);
            format!("{}{}", if model == "pmos" { "pmos" } else { "nmos" }, if own_bulk { "4" } else { "" })
        }
        'S' => "vswitch".into(),
        'B' => if e.param("V").is_some() { "bv" } else { "bi" }.into(),
        'E' => "e".into(),
        'G' => "g".into(),
        'F' => "f".into(),
        'H' => "h".into(),
        'T' => "line".into(),
        'X' => {
            let word = |s: &Symbol| s.spice.form.split(' ').next().unwrap_or("").to_string();
            let own = library.own().into_iter().find(|s| s.spice.letter == 'X' && word(s).eq_ignore_ascii_case(&e.value));
            // A subcircuit in the file wins over Solder's own of the same name.
            own.or_else(|| Library::builtin().iter().find(|s| s.spice.letter == 'X' && word(s).eq_ignore_ascii_case(&e.value)))?.id.clone()
        }
        _ => return None,
    };
    let fits = |s: &Symbol| -> Option<Found> {
        let nodes = &s.spice.nodes;
        let mut nets = vec![String::new(); s.pins.len()];
        // A MOSFET can come without its bulk, which is at the source then.
        if e.nodes.len() > nodes.len() || e.nodes.len() < nodes.len() && !(e.letter() == 'M' && e.nodes.len() == 3 && s.pins.len() == 3) {
            return None;
        }
        for (pin, net) in nodes.iter().zip(&e.nodes) {
            if !nets[*pin].is_empty() && !nets[*pin].eq_ignore_ascii_case(net) {
                return None;
            }
            nets[*pin] = net.clone();
        }
        let (value, params) = read_form(s, e)?;
        Some(Found { symbol: s.id.clone(), value, params, nets })
    };
    // Another diode is a diode too, but another transistor may be of the wrong type.
    let current = current.filter(same_letter).filter(|s| !matches!(e.letter(), 'Q' | 'M' | 'J' | 'B' | 'X') || s.id == id);
    current.and_then(fits).or_else(|| fits(library.get(&id)?))
}

fn source(e: &Element, s: &Source, current: Option<&Symbol>) -> Option<Found> {
    let small = if e.letter() == 'V' { "v" } else { "i" };
    let found = |id: &str, value: String, params: Vec<(&str, Option<String>)>| {
        let id = if id == "ammeter" { id.to_string() } else { format!("{small}{id}") };
        let symbol = Library::builtin().iter().find(|s| s.id == id)?;
        let usual = |k: &str| symbol.field(k).map(|f| f.default.clone()).unwrap_or_default();
        let params = params.into_iter().filter_map(|(k, v)| Some((k.to_string(), v?))).filter(|(k, v)| *v != usual(k)).collect();
        Some(Found { symbol: id, value, params, nets: e.nodes.clone() })
    };
    let now = current.map_or("", |c| c.id.as_str());
    let ac = s.ac.as_ref().map(|a| a.0.clone());
    let Some((wave, args)) = &s.wave else {
        if now == "ammeter" && ac.is_none() && s.dc.as_deref() == Some("0") {
            return found("ammeter", String::new(), Vec::new());
        }
        let dc = s.dc.clone().unwrap_or_else(|| "0".into());
        return match &s.ac {
            Some((size, phase)) if phase.is_some() || now.ends_with("ac") || value::parse(&dc) == Some(0.) && !now.ends_with("dc") => {
                found("ac", size.clone(), vec![("phase", phase.clone()), ("dc", Some(dc))])
            }
            _ => found("dc", dc, vec![("ac", ac)]),
        };
    };
    // A phase has no place in the other symbols.
    if s.ac.as_ref().is_some_and(|a| a.1.is_some()) {
        return None;
    }
    let mut more = vec![("ac", ac), ("dc", s.dc.clone())];
    // SPICE takes 0 for what is not there.
    let arg = |i: usize| Some(args.get(i).cloned().unwrap_or_else(|| "0".into()));
    match wave.as_str() {
        "SIN" if args.len() <= 5 => {
            more.extend([("offset", arg(0)), ("freq", arg(2)), ("delay", arg(3)), ("damping", arg(4))]);
            found("sine", args[1].clone(), more)
        }
        "PULSE" if args.len() <= 7 => {
            more.extend([("low", arg(0)), ("delay", arg(2)), ("rise", arg(3)), ("fall", arg(4)), ("width", arg(5)), ("period", arg(6))]);
            found("pulse", args[1].clone(), more)
        }
        "PWL" => found("pwl", args.join(" "), more),
        _ => None,
    }
}

pub(super) struct Item {
    pub part: Part,
    pub nets: Vec<String>,
}

/// Reads a SPICE file. What Solder has no symbol for stays as text on the sheet, where it
/// takes part in the simulation all the same.
pub fn import(text: &str) -> Import {
    let cards = parse::cards(text, true);
    let kinds = kinds(&cards);
    let mut s = Schematic::default();
    let mut problems = Vec::new();
    let mut directives: Vec<String> = Vec::new();
    let mut inside = 0;
    let mut elements = Vec::new();
    let mut told = false;
    for c in &cards {
        let word = c.word();
        if word == ".end" && c.kind == CardKind::Dot {
            break;
        }
        match c.kind {
            CardKind::Title => s.title = c.text.trim_start_matches(['*', ' ']).into(),
            CardKind::Comment => {}
            CardKind::Control => {
                if !std::mem::replace(&mut told, true) {
                    problems.push(Problem::warning("Left out the .control block, which has commands for ngspice and no parts").at(c.line));
                }
            }
            _ if matches!(word.as_str(), ".subckt" | ".macro") => {
                inside += 1;
                directives.push(c.text.clone());
                if let Some(sub) = parse::subcircuit(&c.text).filter(|_| inside == 1) {
                    s.symbols.push(Imported { name: sub.name, pins: sub.ports, params: sub.params, file: String::new(), module: false, places: Vec::new(), body: None });
                }
            }
            _ if matches!(word.as_str(), ".ends" | ".eom") => {
                inside -= 1;
                directives.push(c.text.clone());
            }
            _ if inside > 0 => directives.push(c.text.clone()),
            CardKind::Element => elements.push(c),
            CardKind::Dot if Analysis::is(&word) => match Analysis::parse(&c.text) {
                Ok(analysis) => s.analyses.push(Setup { analysis, on: true }),
                Err(e) => problems.push(Problem::error(e).at(c.line)),
            },
            CardKind::Dot if [".save", ".print", ".plot", ".probe", ".width", ".title", ".four", ".endl"].contains(&word.as_str()) => {}
            CardKind::Dot => directives.push(c.text.clone()),
        }
    }
    let mut directives = without_builtin(directives, &mut s.symbols);
    let mut parsed = Vec::new();
    for c in elements {
        match parse::element(&c.text) {
            Ok(e) => parsed.push((c, e)),
            Err(e) => problems.push(Problem::error(e).at(c.line)),
        }
    }
    // Subcircuits from included files: the pins have no names here, only numbers.
    for (_, e) in parsed.iter().filter(|(_, e)| e.letter() == 'X') {
        let known = s.symbols.iter().any(|i| i.name.eq_ignore_ascii_case(&e.value)) || models::find(&e.value).is_some_and(|m| m.kind == "x");
        if !known {
            s.symbols.push(Imported { name: e.value.clone(), pins: (1..=e.nodes.len()).map(|n| n.to_string()).collect(), params: Vec::new(), file: String::new(), module: false, places: Vec::new(), body: None });
        }
    }
    let library = Library::of(&s);
    let mut items = Vec::new();
    for (c, e) in parsed {
        match find(&e, &kinds, &library, None) {
            Some(f) => {
                // `XU1` was `U1` before Solder wrote it.
                let prefix = library.get(&f.symbol).map(|s| s.prefix.clone()).unwrap_or_default();
                let short = e.name[1..].to_string();
                let name = if !prefix.is_empty() && !prefix.starts_with(e.letter()) && short.to_uppercase().starts_with(&prefix) { short } else { e.name.clone() };
                items.push(Item { part: Part { symbol: f.symbol, name, value: f.value, params: f.params, ..Part::default() }, nets: f.nets });
            }
            None => {
                problems.push(Problem::warning(format!("{} stays as text, because Solder has no symbol for it. It is simulated all the same", e.name)).at(c.line));
                directives.push(c.text.clone());
            }
        }
    }
    draw(&mut s, &mut items, directives, HashSet::new());
    Import { schematic: s, problems }
}

/// A net with one end, which needs no name. No file can have such a name.
pub(super) fn loose(number: usize) -> String {
    format!("\0{number}")
}

/// Places the parts and connects them. These nets, in small letters, are supplies in any case.
pub(super) fn draw(s: &mut Schematic, items: &mut [Item], directives: Vec<String>, supplies: HashSet<String>) {
    let library = Library::of(s);
    let plain = s.clone();
    lay_out(s, &library, items, true, supplies.clone());
    if !same(s, &library, items) {
        // Names on every pin cannot go wrong.
        *s = plain;
        lay_out(s, &library, items, false, supplies);
    }
    if !directives.is_empty() {
        let id = s.next_id();
        let low = edit::bounds(&s.sheets[0], &library, &s.sheets[0].ids().collect()).unwrap_or((0., 0., 0., 0.));
        s.sheets[0].directives.push(Directive { id, text: directives.join("\n"), at: pt(low.0 as i32, low.3 as i32 + 3) });
    }
}

/// The symbols that a file offers: its modules if it is Verilog-A or Verilog by its name, or else its
/// subcircuits. `file` is its place seen from the schematic, for the netlist. Add the chosen one to
/// [`Schematic::symbols`], and place a part with its [`Imported::id`].
pub fn symbols_in(text: &str, file: &str) -> Vec<Imported> {
    let digital = crate::spice::veriloga::digital(file.as_ref());
    if digital || file.to_lowercase().ends_with(".va") {
        // A test bench has no ports, and is no part.
        let all = crate::spice::veriloga::modules(text).into_iter().filter(|m| !m.ports.is_empty());
        return all.map(|m| {
            let (places, body) = if digital { sides(&m.ports, &m.outputs, &m.name) } else { (Vec::new(), None) };
            let mut params = m.params;
            if digital && !file.to_lowercase().ends_with(".vams") {
                // Not of the module, but of its pins.
                params.push(("vhigh".into(), "5".into()));
            }
            Imported { name: m.name, pins: m.ports, params, file: file.into(), module: true, places, body }
        }).collect();
    }
    let (mut inside, mut out) = (0, Vec::new());
    for c in parse::cards(text, false) {
        match c.word().as_str() {
            ".subckt" | ".macro" => {
                // Those inside another one cannot be used from outside.
                if inside == 0 && let Some(s) = parse::subcircuit(&c.text) {
                    out.push(Imported { name: s.name, pins: s.ports, params: s.params, file: file.into(), module: false, places: Vec::new(), body: None });
                }
                inside += 1;
            }
            ".ends" | ".eom" => inside -= 1,
            _ => {}
        }
    }
    out
}

/// Outputs stand on the right, and all others on the left.
fn sides(ports: &[String], outputs: &[String], name: &str) -> (Vec<Point>, Option<[i32; 4]>) {
    let right = |p: &String| outputs.contains(p);
    let longest = |side: bool| ports.iter().filter(|p| right(p) == side).map(|p| p.chars().count()).max().unwrap_or(0) as i32;
    let half = ((longest(false) + longest(true) + 3) / 4).max(name.chars().count() as i32 / 4 + 1).max(2);
    let rows = ports.iter().filter(|p| right(p)).count().max(ports.iter().filter(|p| !right(p)).count()) as i32;
    let mut next = [1 - rows; 2];
    let places = ports.iter().map(|p| {
        let y = &mut next[usize::from(right(p))];
        *y += 2;
        pt(if right(p) { half + 1 } else { -half - 1 }, *y - 2)
    }).collect();
    (places, Some([-half, -rows, half, rows]))
}

/// The endings of files with parts.
const WITH_PARTS: &[&str] = &["v", "sv", "va", "vams", "lib", "sub", "subckt", "mod", "inc", "cir", "sp", "spice"];

/// The files in a folder and those inside it that can have parts for a drawing, as names seen
/// from there. Looks at names only.
pub fn files_with_parts(folder: &Path) -> Vec<String> {
    const MOST: usize = 200;
    let (mut out, mut todo) = (Vec::new(), vec![(folder.to_path_buf(), String::new(), 0)]);
    while let Some((at, before, depth)) = todo.pop() {
        for e in crate::disk::read_dir(&at).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if name.starts_with('.') || out.len() >= MOST {
                continue;
            }
            if kind.is_dir() && depth < 3 && !["target", "build", "node_modules"].contains(&name.as_str()) {
                todo.push((e.path(), format!("{before}{name}/"), depth + 1));
            } else if kind.is_file() && Path::new(&name).extension().and_then(|e| e.to_str()).is_some_and(|e| WITH_PARTS.iter().any(|w| w.eq_ignore_ascii_case(e))) {
                out.push(format!("{before}{name}"));
            }
        }
    }
    out.sort_by_key(|n| (n.matches('/').count(), n.to_lowercase()));
    out
}

/// Leaves out models and subcircuits that are Solder's own, word for word: Solder adds them again.
fn without_builtin(lines: Vec<String>, symbols: &mut Vec<Imported>) -> Vec<String> {
    let words = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut rest = &lines[..];
    while let Some(first) = rest.first() {
        let name = first.split_whitespace().nth(1).unwrap_or("").to_string();
        let own = models::find(&name).map(|m| parse::cards(&m.text, false).into_iter().filter(|c| c.kind != CardKind::Comment).map(|c| words(&c.text)).collect::<Vec<_>>());
        match own.filter(|own| rest.len() >= own.len() && own.iter().zip(rest).all(|(a, b)| *a == words(b))) {
            Some(own) => {
                symbols.retain(|s| !s.name.eq_ignore_ascii_case(&name));
                rest = &rest[own.len()..];
            }
            None => {
                out.push(first.clone());
                rest = &rest[1..];
            }
        }
    }
    out
}

/// Lines of SPICE as a clip that `edit::paste` takes. None if the text is something else.
pub(crate) fn as_clip(text: &str) -> Option<String> {
    let cards = parse::cards(text, false);
    let part = |c: &parse::Card| parse::element(&c.text).is_ok_and(|e| e.name.contains(|c: char| c.is_ascii_digit()));
    let fine = cards.iter().all(|c| match c.kind {
        CardKind::Element => part(c),
        CardKind::Control => false,
        _ => true,
    });
    if !fine || !cards.iter().any(|c| c.kind == CardKind::Element) {
        return None;
    }
    let s = import(&format!("*\n{text}")).schematic;
    // Its own symbols cannot travel in a clip.
    s.symbols.is_empty().then(|| edit::copy(&s.sheets[0], &s.sheets[0].ids().collect::<Ids>()))
}

/// Whether the drawing connects what the file connects.
fn same(s: &Schematic, library: &Library, items: &[Item]) -> bool {
    let wired = nets::connections(&s.sheets[0], library);
    let mut there: HashMap<usize, String> = HashMap::new();
    let mut back: HashMap<String, usize> = HashMap::new();
    let mut parts: Vec<&Part> = s.sheets[0].parts.iter().collect();
    parts.sort_by_key(|p| p.id);
    parts.iter().zip(items).all(|(p, item)| {
        item.nets.iter().enumerate().all(|(pin, net)| {
            let Some(n) = wired.of_pin.get(&(p.id, pin)) else { return false };
            let key = if is_ground(net) { "0".into() } else { net.to_lowercase() };
            *there.entry(*n).or_insert(key.clone()) == key && *back.entry(key).or_insert(*n) == *n
        })
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Ground,
    Supply,
    Signal,
}

fn lay_out(s: &mut Schematic, library: &Library, items: &mut [Item], wired: bool, mut supplies: HashSet<String>) {
    let low = |n: &str| n.to_lowercase();
    let mut uses: HashMap<String, usize> = HashMap::new();
    items.iter().flat_map(|i| &i.nets).for_each(|n| *uses.entry(low(n)).or_default() += 1);
    // A net that a plain source holds against ground, and that several parts use.
    for i in items.iter() {
        if i.part.symbol == "vdc" && !i.part.params.contains_key("ac") && is_ground(&i.nets[1]) != is_ground(&i.nets[0]) {
            let net = low(if is_ground(&i.nets[1]) { &i.nets[0] } else { &i.nets[1] });
            let name = net.trim_start_matches(['+', '-']);
            if uses[&net] > 2 && (uses[&net] > 3 || name.starts_with(['v', '5', '3', '1']) && net != "vin") {
                supplies.insert(net);
            }
        }
    }
    let class = |n: &str| if is_ground(n) { Class::Ground } else if supplies.contains(&low(n)) { Class::Supply } else { Class::Signal };

    // How many parts away from the sources each net is.
    let mut level: HashMap<String, usize> = HashMap::new();
    let mut open: Vec<String> = Vec::new();
    let is_source = |i: &Item| i.part.symbol.starts_with(['v', 'i']) && i.part.symbol != "inductor" && i.part.symbol != "vswitch";
    for i in items.iter().filter(|i| is_source(i)) {
        open.extend(i.nets.iter().filter(|n| class(n) == Class::Signal).map(|n| low(n)));
    }
    loop {
        for n in &open {
            level.entry(n.clone()).or_insert(0);
        }
        let mut now = std::mem::take(&mut open);
        let mut depth = 0;
        while !now.is_empty() {
            depth += 1;
            let mut later = Vec::new();
            for i in items.iter().filter(|i| i.nets.iter().any(|n| now.contains(&low(n)))) {
                for n in i.nets.iter().filter(|n| class(n) == Class::Signal).map(|n| low(n)) {
                    if !level.contains_key(&n) {
                        level.insert(n.clone(), depth);
                        later.push(n);
                    }
                }
            }
            now = later;
        }
        // Another circuit that is not connected with the first.
        match items.iter().flat_map(|i| &i.nets).find(|n| class(n) == Class::Signal && !level.contains_key(&low(n))) {
            Some(n) => open.push(low(n)),
            None => break,
        }
    }

    // One column for each level: supplies on top, the signal in the middle, ground below.
    let columns = level.values().max().map_or(1, |m| m + 1);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_cached_key(|i| (items[*i].part.symbol.clone(), natural(&items[*i].part.name)));
    let mut next = s.next_id();
    items.iter_mut().for_each(|i| {
        i.part.id = next;
        next += 1;
    });
    let mut x = 0;
    for column in 0..columns {
        let of = |n: &String| level.get(&low(n)).copied();
        let signals = |i: &Item| i.nets.iter().filter(|n| class(n) == Class::Signal).map(|n| low(n)).collect::<HashSet<_>>();
        // What leads on to the right stands to the right of what leads to ground, and next to
        // it what it is connected with.
        let on: HashSet<String> = items.iter().map(signals).filter(|s| s.len() > 1).flatten().collect();
        let mut here: Vec<usize> = order.iter().copied().filter(|i| items[*i].nets.iter().filter_map(of).min().unwrap_or(0) == column).collect();
        here.sort_by_key(|i| {
            let s = signals(&items[*i]);
            (s.len() > 1, s.iter().any(|n| on.contains(n)))
        });
        let (mut above, mut below, mut middle, mut widest) = (x, x, 0, x);
        // Where the lowest part in the middle ends.
        let mut floor = i32::MIN;
        for i in here {
            let item = &mut items[i];
            let Some(symbol) = library.get(&item.part.symbol) else { continue };
            let two = item.nets.len() == 2 && !symbol.id.contains(':');
            let has = |c: Class| item.nets.iter().position(|n| class(n) == c);
            // Turned so that the higher voltage is on top.
            let upright = |p: &mut Part, top: usize| p.turn = if top == 0 { 0 } else { 2 };
            let wide = 6 + symbol.caption(&item.part).chars().count().min(12) as i32 / 3;
            if two && let Some(g) = has(Class::Ground) {
                upright(&mut item.part, 1 - g);
                item.part.at = pt(below, 8);
                below += wide;
            } else if two && let Some(v) = has(Class::Supply) {
                upright(&mut item.part, v);
                item.part.at = pt(above, -8);
                above += wide;
            } else {
                let (l, t, r, b) = symbol.extent(&Part::default());
                // Two ends: along the signal, with the first net on the left.
                let forward = !two || level.get(&low(&item.nets[0])) <= level.get(&low(&item.nets[1]));
                if two {
                    item.part.turn = if forward { 3 } else { 1 };
                }
                let row = match middle { 0 => 0, n => 10 + 7 * n };
                let (over, under) = if two { (-1, 1) } else { (t.floor() as i32, b.ceil() as i32) };
                let row = if floor == i32::MIN { row } else { row.max(floor + 3 - over) };
                floor = row + under;
                let (half, tall) = if two { (2, 0) } else { ((r - l) as i32 / 2 + 1, ((b - t) as i32 - 5).max(0)) };
                let from = above.max(below).max(x + 3);
                item.part.at = pt(from + half, row);
                middle += 1 + tall / 7;
                widest = widest.max(from + 2 * half);
            }
        }
        x = widest.max(above).max(below) + 3;
    }

    s.sheets[0].parts = items.iter().map(|i| i.part.clone()).collect();
    let mut router = Router::new(&s.sheets[0], library);
    let mut places: BTreeMap<String, Vec<(Point, Point, String)>> = BTreeMap::new();
    // The room for a name or a supply in front of the pins of boxes.
    let mut fronts: Vec<(Point, i32, String)> = Vec::new();
    for i in items.iter() {
        let Some(symbol) = library.get(&i.part.symbol) else { continue };
        for ((at, pin), net) in i.part.pins(symbol).zip(&symbol.pins).zip(&i.nets) {
            // Which way the pin points.
            let (dx, dy) = i.part.turned(pin.at.x as f32, pin.at.y as f32);
            let (l, _, r, _) = symbol.turned_body(&i.part);
            let side = if (at.x as f32) < l || at.x as f32 > r { pt(dx.signum() as i32, 0) } else { pt(0, dy.signum() as i32) };
            if side.x != 0 && symbol.pins.len() > 4 {
                fronts.push((at, side.x, low(net)));
            }
            places.entry(low(net)).or_default().push((at, side, net.clone()));
        }
    }
    let label = |s: &mut Schematic, next: &mut u32, kind: LabelKind, text: &str, at: Point, turn: u8| {
        s.sheets[0].labels.push(Label { id: *next, kind, text: text.into(), at, turn });
        *next += 1;
    };
    for (net, pins) in &places {
        let name = &pins[0].2;
        let hides = |way: &[Point]| way.windows(2).filter(|w| w[0].x == w[1].x).any(|w| {
            fronts.iter().any(|(at, side, of)| of != net && (0..=4).contains(&((w[0].x - at.x) * side)) && (w[0].y.min(w[1].y)..=w[0].y.max(w[1].y)).contains(&at.y))
        });
        match class(name) {
            Class::Ground => pins.iter().for_each(|(at, side, _)| label(s, &mut next, LabelKind::Ground, "", *at, match (side.x, side.y) { (0, -1) => 2, (0, _) => 0, (x, _) => (2 + x) as u8 })),
            Class::Supply => pins.iter().for_each(|(at, side, _)| label(s, &mut next, LabelKind::Power, name, *at, match (side.x, side.y) { (0, 1) => 2, (0, _) => 0, (x, _) => (2 - x) as u8 })),
            Class::Signal if name.starts_with('\0') => {}
            Class::Signal => {
                // Each pin joins the nearest one that is connected already, if a wire can go there.
                let mut groups: Vec<Vec<usize>> = Vec::new();
                let mut left: Vec<usize> = (0..pins.len()).collect();
                left.sort_by_key(|i| (pins[*i].0.x, pins[*i].0.y));
                for i in left {
                    let mut best = None;
                    for (g, group) in groups.iter().enumerate().filter(|_| wired && pins.len() <= 12) {
                        for j in group {
                            let (cost, way) = router.best(pins[*j].0, pins[i].0, None);
                            let clean = cost.touches == 0 && cost.bodies == 0 && cost.length_and_corners < 60 && !hides(&way);
                            if clean && best.as_ref().is_none_or(|(c, _, _)| cost < *c) {
                                best = Some((cost, g, way));
                            }
                        }
                    }
                    match best {
                        Some((_, g, way)) => {
                            groups[g].push(i);
                            for w in way.windows(2) {
                                s.sheets[0].wires.push(super::Wire { id: next, from: w[0], to: w[1] });
                                next += 1;
                                router.add(w[0], w[1]);
                            }
                        }
                        None => groups.push(vec![i]),
                    }
                }
                // The name is always there, so that `v(out)` still means the same.
                for g in groups {
                    let (at, side, _) = &pins[*g.iter().max_by_key(|i| pins[**i].1.x).expect("not empty")];
                    label(s, &mut next, LabelKind::Net, name, *at, if side.x < 0 { 2 } else { 0 });
                }
            }
        }
    }
    edit::tidy(&mut s.sheets[0], &mut next);
}
