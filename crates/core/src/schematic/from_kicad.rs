//! Reads the schematics of KiCad 6 and later. The drawing stays as it is: parts that Solder
//! knows get its own symbol at the same place, with a short wire to each pin, and all others
//! become boxes with KiCad's pins. At the end, the connections are compared with what KiCad's
//! own rules say. Where they differ, a sheet gets names at its pins instead of wires.
//!
//! Made from KiCad's public description of its file format.

use super::import::{self, Import};
use super::kicad::{pin_number, symbol_name};
use super::nets::{self, word};
use super::route::{Router, corner};
use super::symbols::{FieldKind, Library, Symbol};
use super::{Directive, Imported, Label, LabelKind, Note, Part, Point, Schematic, Setup, Sheet, Wire, models, pt};
use crate::spice::parse::{self, is_ground};
use crate::spice::{Analysis, Problem};
use anyhow::{Result, bail, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The ending of KiCad's schematics.
pub const EXTENSION: &str = "kicad_sch";
/// Lists inside each other. KiCad needs about ten.
const DEEPEST: usize = 60;
/// Sheets in all, in case they contain each other.
const MOST: usize = 200;
/// No drawing gets there.
const FAR: i64 = 1 << 40;
/// Places are whole numbers of this many for a millimetre.
const MM: f64 = 10_000.;
/// The usual steps in KiCad. The first is for files that Solder wrote.
const STEPS: [i64; 3] = [25_400, 12_700, 6_350];

// ---- The text ----

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Word(String),
    List(Vec<Node>),
}

impl Node {
    fn list(&self) -> &[Node] {
        if let Node::List(l) = self { l } else { &[] }
    }
    fn head(&self) -> &str {
        self.text(0)
    }
    /// The word at this place, or nothing.
    fn text(&self, i: usize) -> &str {
        if let Some(Node::Word(w)) = self.list().get(i) { w } else { "" }
    }
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.list().iter().filter(move |n| n.head() == name)
    }
    fn get(&self, name: &str) -> Option<&Node> {
        self.list().iter().find(|n| n.head() == name)
    }
    fn number(&self, i: usize) -> f64 {
        self.text(i).parse().ok().filter(|v: &f64| v.is_finite() && v.abs() < 1e6).unwrap_or(0.)
    }
    fn spot(&self) -> Spot {
        Spot((self.number(1) * MM).round() as i64, (self.number(2) * MM).round() as i64)
    }
    /// Whether `(name yes)` or, in older files, the word alone is there.
    fn says(&self, name: &str) -> bool {
        self.get(name).is_some_and(|n| n.text(1) != "no") || self.list().iter().skip(1).any(|n| matches!(n, Node::Word(w) if w == name))
    }
    fn property(&self, name: &str) -> &str {
        self.all("property").find(|p| p.text(1) == name).map_or("", |p| p.text(2))
    }
}

fn read(text: &str) -> Result<Node> {
    let mut open: Vec<Vec<Node>> = vec![Vec::new()];
    let mut letters = text.char_indices().peekable();
    while let Some((at, c)) = letters.next() {
        match c {
            '(' => {
                ensure!(open.len() < DEEPEST, "the file is damaged: too many brackets inside each other");
                open.push(Vec::new());
            }
            ')' => {
                let done = open.pop().expect("one is always there");
                let Some(outer) = open.last_mut() else { bail!("the file is damaged: a bracket closes that never opened") };
                outer.push(Node::List(done));
            }
            '"' => {
                let mut word = String::new();
                loop {
                    match letters.next() {
                        Some((_, '"')) => break,
                        Some((_, '\\')) => match letters.next() {
                            Some((_, 'n')) => word.push('\n'),
                            Some((_, 'r')) => {}
                            Some((_, 't')) => word.push('\t'),
                            Some((_, c)) => word.push(c),
                            None => bail!("the file ends in the middle of a text"),
                        },
                        Some((_, c)) => word.push(c),
                        None => bail!("the file ends in the middle of a text"),
                    }
                }
                open.last_mut().expect("one is always there").push(Node::Word(word));
            }
            c if c.is_whitespace() => {}
            _ => {
                while letters.peek().is_some_and(|(_, c)| !c.is_whitespace() && !matches!(c, '(' | ')' | '"')) {
                    letters.next();
                }
                let end = letters.peek().map_or(text.len(), |(i, _)| *i);
                open.last_mut().expect("one is always there").push(Node::Word(text[at..end].into()));
            }
        }
    }
    ensure!(open.len() == 1, "the file ends too early");
    let first = open.remove(0).into_iter().next();
    match first {
        Some(n) if n.head() == "kicad_sch" => Ok(n),
        _ => bail!("this is no schematic of KiCad 6 or later. Open it in a newer KiCad and save it there"),
    }
}

/// KiCad writes some letters of names as words, and what is drawn above a line with a sign.
fn plain(name: &str) -> String {
    let mut t = name.to_string();
    for (from, to) in [("{slash}", "/"), ("{backslash}", "\\"), ("{brace}", "{"), ("{space}", " "), ("{colon}", ":"), ("{dblquote}", "\""), ("{lt}", "<"), ("{gt}", ">"), ("{tab}", " "), ("{return}", " ")] {
        t = t.replace(from, to);
    }
    while let Some((before, (over, after))) = t.split_once("~{").and_then(|(a, b)| Some((a, b.split_once('}')?))) {
        t = format!("{before}n{over}{after}");
    }
    t.trim().to_string()
}

/// The nets of a bus, from its name: `D[0..7]`, `SPI{SCK MOSI}` or a mix. `more` are short names
/// for several nets. Each has its name on the sheet and the one inside the bus.
#[derive(Clone, Debug, PartialEq)]
struct Bus {
    /// Numbered, so that another such bus fits by the order alone.
    numbered: bool,
    nets: Vec<(String, String)>,
}

/// The most nets in one bus.
const WIDEST: usize = 1024;

fn bus(text: &str, more: &HashMap<String, Vec<String>>) -> Option<Bus> {
    // `~{…}`, `_{…}` and `^{…}` only say how it looks, and `{slash}` is a letter.
    let opens = |i: usize| text[i..].starts_with('{') && !text[..i].ends_with(['~', '_', '^']) && !["{slash}", "{backslash}", "{brace}", "{space}", "{colon}", "{dblquote}", "{lt}", "{gt}", "{tab}", "{return}"].iter().any(|w| text[i..].starts_with(w));
    let Some(start) = (0..text.len()).filter(|i| text.is_char_boundary(*i)).find(|i| opens(*i)) else {
        let nets = numbered(text)?.into_iter().map(|n| (plain(&n), plain(&n))).collect();
        return Some(Bus { numbered: true, nets });
    };
    let body = text[start + 1..].strip_suffix('}')?;
    let (mut words, mut depth) = (vec![String::new()], 0);
    for c in body.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 && (c.is_whitespace() || c == ',') { words.push(String::new()) } else { words.last_mut()?.push(c) }
    }
    let before = plain(&text[..start]);
    let mut nets = Vec::new();
    for w in words.iter().filter(|w| !w.is_empty()) {
        let inside = more.get(w.as_str()).cloned().unwrap_or_else(|| vec![w.clone()]);
        for n in inside.iter().flat_map(|m| numbered(m).unwrap_or_else(|| vec![m.clone()])) {
            let n = plain(&n);
            nets.push((if before.is_empty() { n.clone() } else { format!("{before}.{n}") }, n));
        }
    }
    (!nets.is_empty() && nets.len() <= WIDEST).then_some(Bus { numbered: false, nets })
}

/// `D[0..2]` is D0, D1 and D2.
fn numbered(text: &str) -> Option<Vec<String>> {
    let (before, rest) = text.split_once('[')?;
    let (range, after) = rest.split_once(']')?;
    let (a, b) = range.split_once("..")?;
    let (a, b) = (a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?);
    let (a, b) = (a.min(b), a.max(b));
    (b - a < WIDEST).then(|| (a..=b).map(|i| format!("{before}{i}{after}")).collect())
}

// ---- What the file has ----

/// A place in KiCad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Spot(i64, i64);

impl Spot {
    fn on(self, (a, b): (Spot, Spot)) -> bool {
        let across = (b.0 - a.0) as i128 * (self.1 - a.1) as i128 - (b.1 - a.1) as i128 * (self.0 - a.0) as i128;
        across == 0 && a.0.min(b.0) <= self.0 && self.0 <= a.0.max(b.0) && a.1.min(b.1) <= self.1 && self.1 <= a.1.max(b.1)
    }
}

#[derive(Clone, Debug)]
struct LibPin {
    unit: u32,
    style: u32,
    number: String,
    /// The numbers of others at the same place.
    also: Vec<String>,
    name: String,
    /// With y downwards, as on a sheet.
    at: Spot,
    inner: Spot,
    /// An invisible pin for a supply joins the net of its name on all sheets.
    supply: bool,
}

#[derive(Clone, Debug, Default)]
struct LibSymbol {
    power: bool,
    pins: Vec<LibPin>,
    units: u32,
    /// What people find it by, in small letters.
    words: String,
    /// The drawing of each unit.
    boxes: Vec<(u32, Spot)>,
}

fn lib_symbol(n: &Node) -> LibSymbol {
    let nameless = n.get("pin_names").is_some_and(|p| p.says("hide"));
    let mut s = LibSymbol { power: n.get("power").is_some(), words: format!("{} {} {}", n.property("ki_keywords"), n.property("ki_description"), n.property("Description")).to_lowercase(), ..LibSymbol::default() };
    for part in n.all("symbol") {
        let mut ends = part.text(1).rsplit('_').map(|w| w.parse::<u32>().unwrap_or(0));
        let (style, unit) = (ends.next().unwrap_or(0), ends.next().unwrap_or(0));
        s.units = s.units.max(unit);
        let down = |p: Spot| Spot(p.0, -p.1);
        for p in part.all("pin") {
            let (Some(at), long) = (p.get("at"), p.get("length").map_or(0., |l| l.number(1))) else { continue };
            let (spot, long) = (down(at.spot()), (long * MM).round() as i64);
            let inner = match at.number(3).round() as i64 {
                90 => Spot(spot.0, spot.1 - long),
                180 => Spot(spot.0 - long, spot.1),
                270 => Spot(spot.0, spot.1 + long),
                _ => Spot(spot.0 + long, spot.1),
            };
            let of = |what| p.get(what).map_or("", |n| n.text(1)).to_string();
            s.pins.push(LibPin { unit, style, number: of("number"), also: Vec::new(), name: if nameless && !s.power && matches!(of("name").strip_prefix("Pin_"), Some(_)) { String::new() } else { of("name") }, at: spot, inner, supply: p.text(1) == "power_in" && p.says("hide") });
        }
        for shape in part.list() {
            let corners: Vec<Spot> = match shape.head() {
                "rectangle" => ["start", "end"].iter().filter_map(|w| shape.get(w)).map(Node::spot).collect(),
                "polyline" => shape.get("pts").into_iter().flat_map(|p| p.all("xy")).map(Node::spot).collect(),
                _ => Vec::new(),
            };
            s.boxes.extend(corners.into_iter().map(|c| (unit, down(c))));
        }
    }
    s
}

/// A symbol on a sheet, with the pins of its unit where they are there.
#[derive(Clone, Debug)]
struct Placed {
    lib: String,
    name: String,
    unit: u32,
    several: bool,
    value: String,
    fields: BTreeMap<String, String>,
    pins: Vec<(LibPin, Spot)>,
    turn: u8,
    mirror: bool,
    /// Its name in each place that uses the sheet, by the path there.
    #[cfg_attr(not(test), allow(dead_code))]
    names: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Scope {
    /// The same on every sheet.
    Global,
    Local,
}

#[derive(Clone, Debug)]
struct Tag {
    scope: Scope,
    kind: LabelKind,
    text: String,
    at: Spot,
    turn: u8,
}

#[derive(Clone, Debug)]
struct Inner {
    /// Its part of the path to what is inside.
    #[cfg_attr(not(test), allow(dead_code))]
    id: String,
    name: String,
    file: usize,
    pins: Vec<(String, Spot)>,
    at: Spot,
    /// Pins for a bus, as they are in the file, and then each net of them. Those have places far
    /// away from everything, because KiCad draws them all at one.
    buses: Vec<(String, Spot)>,
    nets: Vec<(String, Spot)>,
}

#[derive(Default)]
struct Page {
    name: String,
    #[cfg_attr(not(test), allow(dead_code))]
    id: String,
    symbols: Vec<Placed>,
    wires: Vec<(Spot, Spot)>,
    dots: Vec<Spot>,
    tags: Vec<Tag>,
    /// Lines for a bus, their names as they are in the file, and then each net of those.
    buses: Vec<(Spot, Spot)>,
    bus_tags: Vec<Tag>,
    bus_nets: Vec<Tag>,
    sheets: Vec<Inner>,
    texts: Vec<(String, Spot)>,
    title: String,
    /// Which places are one net.
    nets: Nets,
}

/// What is joined, by KiCad's rules.
#[derive(Default)]
struct Nets {
    of: HashMap<Spot, usize>,
    named: HashMap<(Scope, String), usize>,
    up: Vec<usize>,
}

impl Nets {
    fn root(&self, mut i: usize) -> usize {
        while self.up[i] != i {
            i = self.up[i];
        }
        i
    }
    fn new_one(&mut self) -> usize {
        self.up.push(self.up.len());
        self.up.len() - 1
    }
    fn spot(&mut self, at: Spot) -> usize {
        if let Some(i) = self.of.get(&at) {
            return *i;
        }
        let i = self.new_one();
        self.of.insert(at, i);
        i
    }
    fn name(&mut self, scope: Scope, text: &str) -> usize {
        if let Some(i) = self.named.get(&(scope, text.to_string())) {
            return *i;
        }
        let i = self.new_one();
        self.named.insert((scope, text.into()), i);
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.up[a.max(b)] = a.min(b);
    }
    fn at(&self, at: Spot) -> usize {
        self.root(self.of[&at])
    }

    fn of_lines(lines: &[(Spot, Spot)]) -> Self {
        let mut n = Self::default();
        for (a, b) in lines {
            let (a, b) = (n.spot(*a), n.spot(*b));
            n.join(a, b);
        }
        n
    }
    /// Names and dots join a wire anywhere, but ends of wires and pins only its ends.
    fn on_lines(&mut self, lines: &[(Spot, Spot)], at: Spot) -> usize {
        let i = self.spot(at);
        for w in lines.iter().filter(|w| at.on(**w)) {
            let w = self.of[&w.0];
            self.join(i, w);
        }
        i
    }

    fn of_page(p: &Page, more: &HashMap<String, Vec<String>>) -> Self {
        let mut n = Self::of_lines(&p.wires);
        for d in p.dots.iter().filter(|d| !p.buses.iter().any(|b| d.on(*b)) || p.wires.iter().any(|w| d.on(*w))) {
            n.on_lines(&p.wires, *d);
        }
        for t in &p.tags {
            let i = n.on_lines(&p.wires, t.at);
            let name = n.name(t.scope, &t.text);
            n.join(i, name);
        }
        for (pin, at) in p.symbols.iter().flat_map(|s| &s.pins) {
            let i = n.spot(*at);
            if pin.supply {
                let name = n.name(Scope::Global, &plain(&pin.name));
                n.join(i, name);
            }
        }
        for (_, at) in p.sheets.iter().flat_map(|s| &s.pins) {
            n.spot(*at);
        }
        n.join_buses(p, more);
        // A plain name joins a global one with the same text, on its own sheet.
        let both: Vec<(usize, usize)> = n.named.iter().filter(|(k, _)| k.0 == Scope::Local).filter_map(|(k, i)| Some((*i, *n.named.get(&(Scope::Global, k.1.clone()))?))).collect();
        both.into_iter().for_each(|(a, b)| n.join(a, b));
        n
    }

    /// A bus is no more than names for many nets. Where two of them meet, each net joins its own.
    fn join_buses(&mut self, p: &Page, more: &HashMap<String, Vec<String>>) {
        let mut lines = Self::of_lines(&p.buses);
        for d in p.dots.iter().filter(|d| p.buses.iter().any(|b| d.on(*b))) {
            lines.on_lines(&p.buses, *d);
        }
        // Each net as its name in the bus and which one it is here.
        let mut all: Vec<(usize, bool, Vec<(String, usize)>)> = Vec::new();
        for t in &p.bus_tags {
            let at = lines.on_lines(&p.buses, t.at);
            let Some(b) = bus(&t.text, more) else { continue };
            all.push((at, b.numbered, b.nets.iter().map(|(name, own)| (own.clone(), self.name(t.scope, name))).collect()));
        }
        // Names of the sheet itself come first, the longest before its parts.
        all.sort_by_key(|b| std::cmp::Reverse(b.2.len()));
        for s in &p.sheets {
            let mut nets = s.nets.iter();
            for (text, at) in &s.buses {
                let at = lines.spot(*at);
                let Some(b) = bus(text, more) else { continue };
                all.push((at, b.numbered, b.nets.iter().zip(&mut nets).map(|((_, own), (_, far))| (own.clone(), self.spot(*far))).collect()));
            }
        }
        let mut first: HashMap<usize, usize> = HashMap::new();
        for i in 0..all.len() {
            let f = *first.entry(lines.root(all[i].0)).or_insert(i);
            if f == i {
                continue;
            }
            let own: HashMap<&str, usize> = all[f].2.iter().map(|(n, i)| (n.as_str(), *i)).collect();
            let by_name = !(all[f].1 && all[i].1) || all[i].2.iter().all(|(n, _)| own.contains_key(n.as_str()));
            let pairs: Vec<(usize, usize)> = all[i].2.iter().enumerate().filter_map(|(k, (n, i))| Some((*i, if by_name { *own.get(n.as_str())? } else { all[f].2.get(k)?.1 }))).collect();
            pairs.into_iter().for_each(|(a, b)| self.join(a, b));
        }
    }
}

/// Two names for all sheets that meet on one of them, such as VCC and +5V, are one net on all.
/// Gives each name the one that stands for it.
fn one_name(pages: &[Page]) -> BTreeMap<String, String> {
    let mut all = Nets::default();
    for p in pages {
        let mut here: HashMap<usize, usize> = HashMap::new();
        for ((_, text), i) in p.nets.named.iter().filter(|(k, _)| k.0 == Scope::Global) {
            let own = all.name(Scope::Global, text);
            let first = *here.entry(p.nets.root(*i)).or_insert(own);
            all.join(own, first);
        }
    }
    let mut names: Vec<&String> = all.named.keys().map(|k| &k.1).collect();
    names.sort_by_key(|n| (!is_ground(n), *n));
    let mut best: HashMap<usize, &String> = HashMap::new();
    names.into_iter().map(|n| (n.clone(), (*best.entry(all.root(all.named[&(Scope::Global, n.clone())])).or_insert(n)).clone())).collect()
}

struct Reader<'a> {
    /// Gives the text of a file, seen from the first one.
    open: &'a mut dyn FnMut(&str) -> Option<String>,
    pages: Vec<Page>,
    files: HashMap<String, usize>,
    problems: Vec<Problem>,
    /// Short names for several nets in a bus. They count on every sheet.
    more: HashMap<String, Vec<String>>,
}

impl Reader<'_> {
    /// All sheets from the first one on, with their nets.
    fn all(text: &str, open: &mut dyn FnMut(&str) -> Option<String>) -> Result<(Vec<Page>, Vec<Problem>)> {
        let mut r = Reader { open, pages: Vec::new(), files: HashMap::new(), problems: Vec::new(), more: HashMap::new() };
        r.page(text, "Main".into(), "")?;
        let Reader { mut pages, problems, more, .. } = r;
        for p in &mut pages {
            let mut far = 0;
            for s in &mut p.sheets {
                for (name, _) in s.buses.iter().filter_map(|(text, _)| bus(text, &more)).flat_map(|b| b.nets) {
                    far += 1;
                    s.nets.push((name, Spot(FAR + far, FAR)));
                }
            }
            for t in &p.bus_tags {
                p.bus_nets.extend(bus(&t.text, &more).into_iter().flat_map(|b| b.nets).map(|(text, _)| Tag { text, ..t.clone() }));
            }
            // One name stands for all of its kind on a sheet, and a wire may have it too.
            let mut seen: HashSet<String> = p.tags.iter().filter(|t| t.scope == Scope::Local && t.kind.is_port()).map(|t| t.text.clone()).collect();
            p.bus_nets.retain(|t| t.scope == Scope::Local && t.kind.is_port() && seen.insert(t.text.clone()));
            p.nets = Nets::of_page(p, &more);
        }
        let one = one_name(&pages);
        for p in &mut pages {
            let mut here: HashMap<&String, usize> = HashMap::new();
            let all: Vec<(usize, usize)> = p.nets.named.iter().filter(|(k, _)| k.0 == Scope::Global).map(|(k, i)| (*i, *here.entry(&one[&k.1]).or_insert(*i))).collect();
            all.into_iter().for_each(|(a, b)| p.nets.join(a, b));
        }
        Ok((pages, problems))
    }

    fn note(&mut self, text: String) {
        if !self.problems.iter().any(|p| p.message == text) {
            self.problems.push(Problem::warning(text));
        }
    }

    fn page(&mut self, text: &str, name: String, folder: &str) -> Result<usize> {
        let root = read(text)?;
        let ix = self.pages.len();
        self.pages.push(Page::default());
        let library: HashMap<&str, LibSymbol> = root.get("lib_symbols").into_iter().flat_map(|l| l.all("symbol")).map(|s| (s.text(1), lib_symbol(s))).collect();
        let mut p = Page { name, id: root.get("uuid").map_or("", |u| u.text(1)).into(), title: root.get("title_block").and_then(|t| t.get("title")).map_or("", |t| t.text(1)).into(), ..Page::default() };
        let quarter = |n: &Node| ((n.number(3) / 90.).round() as i64).rem_euclid(4) as u8;
        let none = HashMap::new();
        for n in root.list() {
            match n.head() {
                "wire" => {
                    let ends: Vec<Spot> = n.get("pts").into_iter().flat_map(|p| p.all("xy")).map(Node::spot).collect();
                    p.wires.extend(ends.windows(2).filter(|w| w[0] != w[1]).map(|w| (w[0], w[1])));
                }
                "junction" => p.dots.extend(n.get("at").map(Node::spot)),
                "bus" => {
                    let ends: Vec<Spot> = n.get("pts").into_iter().flat_map(|p| p.all("xy")).map(Node::spot).collect();
                    p.buses.extend(ends.windows(2).filter(|w| w[0] != w[1]).map(|w| (w[0], w[1])));
                }
                "bus_alias" => {
                    let inside = n.get("members").map_or(&[][..], |m| &m.list()[1..]);
                    self.more.insert(n.text(1).into(), inside.iter().filter_map(|m| if let Node::Word(w) = m { Some(w.clone()) } else { None }).collect());
                }
                "text" => {
                    let at = n.get("at").map(Node::spot).unwrap_or_default();
                    p.texts.push((n.text(1).replace("{slash}", "/"), at));
                }
                kind @ ("label" | "global_label" | "hierarchical_label") => {
                    let (Some(at), text) = (n.get("at"), plain(n.text(1))) else { continue };
                    let shape = match n.get("shape").map_or("", |s| s.text(1)) {
                        "input" => LabelKind::Input,
                        "output" => LabelKind::Output,
                        _ => LabelKind::Port,
                    };
                    let (scope, kind) = match kind {
                        "label" => (Scope::Local, LabelKind::Net),
                        "global_label" => (Scope::Global, shape),
                        _ => (Scope::Local, shape),
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let tag = Tag { scope, kind, text, at: at.spot(), turn: (4 - quarter(at)) % 4 };
                    if bus(n.text(1), &none).is_some() {
                        p.bus_tags.push(Tag { text: n.text(1).into(), ..tag });
                    } else {
                        p.tags.push(tag);
                    }
                }
                "symbol" => self.symbol(n, &library, &mut p),
                "sheet" => {
                    let either = |a, b| if n.property(a).is_empty() { n.property(b) } else { n.property(a) }.to_string();
                    let (name, file) = (either("Sheetname", "Sheet name"), either("Sheetfile", "Sheet file"));
                    let Some(inner) = self.sheet(&file, folder)? else { continue };
                    let (buses, pins): (Vec<_>, Vec<_>) = n.all("pin").filter_map(|q| Some((q.text(1).to_string(), q.get("at")?.spot()))).partition(|q| bus(&q.0, &none).is_some());
                    let pins = pins.into_iter().map(|(t, at)| (plain(&t), at)).collect();
                    p.sheets.push(Inner { id: n.get("uuid").map_or("", |u| u.text(1)).into(), name, file: inner, pins, at: n.get("at").map(Node::spot).unwrap_or_default(), buses, nets: Vec::new() });
                }
                _ => {}
            }
        }
        self.pages[ix] = p;
        Ok(ix)
    }

    fn sheet(&mut self, file: &str, folder: &str) -> Result<Option<usize>> {
        let file = file.replace('\\', "/");
        for path in [if folder.is_empty() { file.clone() } else { format!("{folder}/{file}") }, file.clone()] {
            if let Some(ix) = self.files.get(&path) {
                // Still being read: it would be inside itself.
                ensure!(!self.pages[*ix].name.is_empty(), "the sheet {file} contains itself");
                return Ok(Some(*ix));
            }
            let Some(text) = (self.open)(&path) else { continue };
            ensure!(self.pages.len() < MOST, "there are more than {MOST} sheets");
            self.files.insert(path.clone(), self.pages.len());
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let stem = word(name.strip_suffix(&format!(".{EXTENSION}")).unwrap_or(name));
            return self.page(&text, stem, folder).map(Some);
        }
        self.note(format!("The sheet {file} is missing, so it is left out"));
        Ok(None)
    }

    fn symbol(&mut self, n: &Node, library: &HashMap<&str, LibSymbol>, p: &mut Page) {
        let lib = n.get("lib_id").map_or("", |l| l.text(1));
        let known = n.get("lib_name").map_or(lib, |l| l.text(1));
        let place = n.get("at");
        let origin = place.map(Node::spot).unwrap_or_default();
        let instance = n.get("instances").and_then(|i| i.get("project")).and_then(|i| i.get("path"));
        let names = n.get("instances").into_iter().flat_map(|i| i.all("project")).flat_map(|i| i.all("path")).filter_map(|i| Some((i.text(1).to_string(), i.get("reference")?.text(1).to_string()))).collect();
        let name = instance.and_then(|i| i.get("reference")).map_or(n.property("Reference"), |r| r.text(1)).to_string();
        let Some(symbol) = library.get(known) else {
            self.note(format!("{name} has no symbol in the file, so it is left out"));
            return;
        };
        let mut value = n.property("Value").to_string();
        // It can stand in another field, such as `${SIM.PARAMS}`.
        if let Some(field) = value.strip_prefix("${").and_then(|v| v.strip_suffix('}')) {
            let text = n.all("property").find(|p| p.text(1).eq_ignore_ascii_case(field)).map_or("", |p| p.text(2));
            let given = pairs(text);
            value = ["r", "c", "l"].iter().find_map(|k| given.get(*k)).cloned().unwrap_or_else(|| text.to_string());
        }
        let value = plain(&value);
        if n.says("dnp") && n.get("dnp").is_some_and(|d| d.text(1) == "yes") {
            self.note(format!("{name} is marked as not fitted, so it is left out"));
            return;
        }
        let unit = n.get("unit").map_or(1, |u| u.number(1) as u32);
        let style = ["body_style", "convert"].iter().find_map(|w| n.get(w)).map_or(1, |u| u.number(1) as u32);
        // KiCad turns the other way round, and mirrors what was turned.
        let quarter = ((place.map_or(0., |a| a.number(3)) / 90.).round() as i64).rem_euclid(4) as u8;
        let (turn, mirror) = match n.get("mirror").map_or("", |m| m.text(1)) {
            "y" => (quarter, true),
            "x" => ((quarter + 2) % 4, true),
            _ => ((4 - quarter) % 4, false),
        };
        let turned = |s: Spot| {
            let x = if mirror { -s.0 } else { s.0 };
            let (x, y) = match turn { 0 => (x, s.1), 1 => (-s.1, x), 2 => (-x, -s.1), _ => (s.1, -x) };
            Spot(origin.0 + x, origin.1 + y)
        };
        let mut pins: Vec<(LibPin, Spot)> = Vec::new();
        for q in symbol.pins.iter().filter(|q| (q.unit == 0 || q.unit == unit) && (q.style == 0 || q.style == style)) {
            let at = turned(q.at);
            // Pins that lie on each other, such as the many grounds of a module, are one.
            match pins.iter_mut().find(|(o, spot)| *spot == at && o.name == q.name) {
                Some((first, _)) => first.also.push(q.number.clone()),
                None => pins.push((q.clone(), at)),
            }
        }
        // Older files have supplies that are no more than an invisible pin.
        if !symbol.power && name.starts_with('#') && let [(pin, at)] = &pins[..] && pin.supply {
            p.tags.push(Tag { scope: Scope::Global, kind: LabelKind::Power, text: plain(&pin.name), at: *at, turn });
            return;
        }
        if symbol.power {
            if value != "PWR_FLAG" && !lib.ends_with(":PWR_FLAG") && let Some((_, at)) = pins.first() && !value.is_empty() {
                // They point down when they stand upright and mean ground.
                p.tags.push(Tag { scope: Scope::Global, kind: LabelKind::Power, text: value, at: *at, turn });
            }
            return;
        }
        if pins.is_empty() {
            return;
        }
        let fields = n.all("property").map(|q| (q.text(1).to_string(), q.text(2).to_string())).chain([("\0words".to_string(), symbol.words.clone())]).collect();
        let boxes: Vec<Spot> = symbol.boxes.iter().filter(|b| b.0 == 0 || b.0 == unit).map(|b| b.1).chain(pins.iter().map(|q| q.0.inner)).collect();
        let edge = |f: fn(&Spot) -> i64, high: bool| { let all = boxes.iter().map(f); if high { all.max() } else { all.min() }.unwrap_or(0) };
        let mut fields: BTreeMap<String, String> = fields;
        fields.insert("\0box".into(), format!("{} {} {} {}", edge(|s| s.0, false), edge(|s| s.1, false), edge(|s| s.0, true), edge(|s| s.1, true)));
        p.symbols.push(Placed { lib: lib.into(), name, unit, several: symbol.units > 1, value, fields, pins, turn, mirror, names });
    }
}

// ---- Values ----

/// A value as people write it on a drawing, such as `4k7`, `10µF/16V` or `1M`, for SPICE.
fn number(text: &str) -> Option<String> {
    let t = text.trim().replace(['µ', 'μ'], "u");
    if t.starts_with('{') {
        return Some(t);
    }
    let mut mantissa = String::new();
    let mut scale: Option<&str> = None;
    let mut rest = t.chars().peekable();
    if let Some(sign) = rest.next_if(|c| "+-".contains(*c)) && sign == '-' {
        mantissa.push('-');
    }
    let mut spaces = 0;
    while let Some(c) = rest.next() {
        let digit_next = rest.peek().is_some_and(char::is_ascii_digit);
        match c {
            '0'..='9' if spaces == 0 => mantissa.push(c),
            '.' | ',' if spaces == 0 && scale.is_none() && !mantissa.contains('.') && digit_next => mantissa.push('.'),
            ' ' if scale.is_none() && !mantissa.is_empty() => spaces += 1,
            _ if scale.is_none() => {
                let word: String = std::iter::once(c).chain(rest.clone().take_while(|c| c.is_alphabetic())).collect();
                scale = Some(match c {
                    _ if word.to_lowercase().starts_with("meg") => "meg",
                    'p' | 'P' => "p",
                    'n' | 'N' => "n",
                    'u' | 'U' => "u",
                    'm' => "m",
                    'k' | 'K' => "k",
                    'M' => "meg",
                    'G' => "g",
                    'T' => "t",
                    'R' | 'r' | '\u{2126}' | '\u{3a9}' | 'F' | 'H' | 'V' | 'A' | 'o' | 'O' | '/' | '%' | '(' => "",
                    _ => return None,
                });
                // As in `4k7`: the letter stands for the point.
                if !digit_next || mantissa.contains('.') || spaces > 0 {
                    break;
                }
                mantissa.push('.');
            }
            _ => break,
        }
    }
    let digits = mantissa.trim_end_matches('.');
    let digits = if digits.starts_with('.') { format!("0{digits}") } else { digits.replace("-.", "-0.") };
    digits.parse::<f64>().ok()?;
    Some(format!("{digits}{}", scale.unwrap_or("")))
}

/// `dc=0 ampl=1 f="1k"`.
fn pairs(text: &str) -> HashMap<String, String> {
    text.split_whitespace().filter_map(|w| w.split_once('=')).map(|(k, v)| (k.to_lowercase(), v.trim_matches('"').to_string())).collect()
}

// ---- Parts ----

/// A pin of a Solder symbol: where it is in KiCad, or somewhere else on the sheet, as for the
/// supplies of an op-amp, which KiCad draws apart.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leg {
    Here(Spot),
    Elsewhere(Spot),
}

struct Known {
    symbol: String,
    legs: Vec<Leg>,
    value: String,
    params: BTreeMap<String, String>,
}

/// What Solder has for a symbol. The others stay boxes. `all` are the symbols of its sheet.
fn known(s: &Placed, all: &[Placed], tell: &mut Vec<String>) -> Option<Known> {
    let (family, what) = s.lib.split_once(':').unwrap_or(("", &s.lib));
    let words = s.fields.get("\0words").map_or("", String::as_str);
    let by = |of: &dyn Fn(&LibPin) -> bool| {
        let mut found = s.pins.iter().filter(|p| of(&p.0));
        let first = found.next()?;
        found.next().is_none().then_some(Leg::Here(first.1))
    };
    let numbers = |n: &[&str]| n.iter().map(|n| by(&|p| p.number == *n)).collect::<Option<Vec<_>>>().filter(|l| l.len() == s.pins.len());
    let names = |n: &[&str]| n.iter().map(|n| by(&|p| p.name.eq_ignore_ascii_case(n))).collect::<Option<Vec<_>>>().filter(|l| l.len() == s.pins.len());
    let is = |stems: &[&str]| stems.iter().any(|w| what == *w || what.starts_with(&format!("{w}_")));
    let mut amount = |usual: &str| match number(&s.value) {
        Some(v) => v,
        None if s.value.is_empty() || s.value == "~" || s.value.eq_ignore_ascii_case(what) => {
            tell.push(format!("{} has no value in KiCad and gets {usual}", s.name));
            usual.into()
        }
        None => {
            tell.push(format!("The value {:?} of {} is no number", s.value, s.name));
            s.value.clone()
        }
    };
    let made = |symbol: &str, legs: Vec<Leg>, value: String| Some(Known { symbol: symbol.into(), legs, value, params: BTreeMap::new() });
    if family == "Solder" {
        let symbol = Library::builtin().iter().find(|b| symbol_name(b) == what)?;
        let legs = (0..symbol.pins.len()).map(|i| by(&|p| p.number == pin_number(symbol, i))).collect::<Option<Vec<_>>>()?;
        let own: Option<(String, BTreeMap<String, String>)> = s.fields.get("Solder").and_then(|t| serde_json::from_str(t).ok());
        let (value, params) = own.unwrap_or_default();
        let as_before = Part { value: value.clone(), params: params.clone(), ..Part::default() };
        let caption = symbol.caption(&as_before);
        // Somebody may have changed the value in KiCad.
        let value = match symbol.field("value").map(|f| &f.kind) {
            _ if caption == s.value || caption.is_empty() => value,
            Some(FieldKind::Number) if !matches!(symbol.id.as_str(), "vsine" | "isine" | "vpulse" | "ipulse" | "vac" | "iac" | "potentiometer" | "f" | "h") => number(&s.value).unwrap_or(value),
            Some(FieldKind::Model(_) | FieldKind::Text | FieldKind::Choice(_)) => s.value.clone(),
            _ => value,
        };
        return Some(Known { symbol: symbol.id.clone(), legs, value, params });
    }
    if family == "Device" || family.is_empty() {
        if is(&["R"]) && !what.contains("Potentiometer") && let Some(l) = numbers(&["1", "2"]) {
            return made("resistor", l, amount("1k"));
        }
        if (is(&["C_Polarized", "CP", "CP1"]) || what.starts_with("C_Polarized")) && let Some(l) = numbers(&["1", "2"]) {
            return made("polarized", l, amount("10u"));
        }
        if is(&["C"]) && let Some(l) = numbers(&["1", "2"]) {
            return made("capacitor", l, amount("100n"));
        }
        if is(&["L"]) && let Some(l) = numbers(&["1", "2"]) {
            return made("inductor", l, amount("10u"));
        }
        if what.starts_with("R_Potentiometer") && let Some(l) = numbers(&["1", "2", "3"]) {
            return made("potentiometer", l, amount("10k"));
        }
        if is(&["Battery", "Battery_Cell"]) && let Some(l) = numbers(&["1", "2"]) {
            return made("vdc", l, amount(if what == "Battery" { "9" } else { "1.5" }));
        }
        if what == "Transformer_1P_1S" && let Some(l) = numbers(&["1", "2", "4", "3"]) {
            return made("transformer", l, String::new());
        }
    }
    // Many have libraries of their own. Everybody calls a resistor R1, though.
    let letters = s.name.trim_end_matches(|c: char| !c.is_alphabetic());
    if !s.several && number(&s.value).is_some() && family != "Simulation_SPICE" && let Some(l) = numbers(&["1", "2"]) {
        let small = format!("{} {words}", what.to_lowercase());
        let kind = match letters {
            "R" if !small.contains("therm") && !small.contains("varistor") => "resistor",
            "C" if small.starts_with("cp") || small.contains("polari") && !small.contains("unpolari") || small.contains("electrolytic") => "polarized",
            "C" => "capacitor",
            "L" => "inductor",
            _ => "",
        };
        if !kind.is_empty() {
            return made(kind, l, amount(""));
        }
    }
    // The name of a real part, if Solder has a model for it.
    let mut model = |usual: &str, kinds: &[&str]| match models::find(&s.value).or_else(|| models::find(&format!("LED_{}", s.value))).filter(|m| kinds.contains(&m.kind)) {
        Some(m) => m.name.to_string(),
        None => {
            if !(s.value.is_empty() || s.value == "~" || s.value.eq_ignore_ascii_case(what)) {
                tell.push(format!("{} is simulated as an ordinary one, because Solder has no model of {}", s.name, s.value));
            }
            usual.into()
        }
    };
    if family == "LED" || is(&["LED", "D"]) || family == "Diode" || letters == "D" && s.pins.len() == 2 && names(&["A", "K"]).is_some() {
        let l = names(&["A", "K"])?;
        return if family == "LED" || what.to_uppercase().contains("LED") {
            made("led", l, model("LED_RED", &["led"]))
        } else if what.contains("Zener") || words.contains("zener") {
            made("zener", l, model("Z5V1", &["zener"]))
        } else if what.contains("Schottky") || words.contains("schottky") {
            made("schottky", l, model("SCHOTTKY", &["d"]))
        } else {
            made("diode", l, model("DIODE", &["d"]))
        };
    }
    if family == "Switch" && (what.starts_with("SW_Push") || what.starts_with("SW_SPST")) && let Some(l) = numbers(&["1", "2"]) {
        return made("switch", l, "open".into());
    }
    if what.starts_with("Q_") || family.starts_with("Transistor") || letters == "Q" {
        let says = |a: &str, b: &str| what.contains(a) || words.contains(b);
        if let Some(l) = names(&["C", "B", "E"]) {
            return if says("PNP", "pnp") { made("pnp", l, model("PNP", &["pnp"])) } else if says("NPN", "npn") { made("npn", l, model("NPN", &["npn"])) } else { None };
        }
        if let Some(l) = names(&["D", "G", "S"]) {
            let p = says("PMOS", "p-channel") || says("PJFET", "p-channel");
            return if what.contains("JFET") || words.contains("jfet") {
                if p { made("pjf", l, model("PJF", &["pjf"])) } else { made("njf", l, model("NJF", &["njf"])) }
            } else if p {
                made("pmos", l, model("PFET", &["pmos"]))
            } else {
                made("nmos", l, model("NFET", &["nmos"]))
            };
        }
        return None;
    }
    if family == "Timer" && what.contains("555") {
        let l = names(&["VCC", "R", "TR", "THR", "Q", "DIS", "CV", "GND"])?;
        let symbol = Library::builtin().iter().find(|b| b.id == "ne555")?;
        let order = ["VCC", "RST", "TRIG", "THR", "OUT", "DIS", "CTRL", "GND"];
        return made("ne555", symbol.pins.iter().map(|p| order.iter().position(|o| *o == p.name).map(|i| l[i])).collect::<Option<_>>()?, s.value.clone());
    }
    if matches!(family, "Amplifier_Operational" | "Comparator") || what == "OPAMP" {
        let (plus, minus) = (by(&|p| p.name == "+")?, by(&|p| p.name == "-")?);
        let out = by(&|p| matches!(p.name.as_str(), "~" | "" | "OUT"))?;
        let supply = |name: &str| by(&|p| p.name == name).or_else(|| {
            let other = all.iter().filter(|o| o.name == s.name && o.unit != s.unit).flat_map(|o| &o.pins).find(|p| p.0.name == name)?;
            Some(Leg::Elsewhere(other.1))
        });
        return match (supply("V+"), supply("V-")) {
            (Some(high), Some(low)) => made(if family == "Comparator" { "comparator" } else { "opamp" }, vec![plus, minus, high, low, out], s.value.clone()),
            _ if family == "Comparator" => None,
            _ => made("opamp3", vec![plus, minus, out], s.value.clone()),
        };
    }
    source(s, what, &numbers(&["1", "2"])?, tell)
}

/// Sources of KiCad's own simulator, through the line that it would write for SPICE.
fn source(s: &Placed, what: &str, legs: &[Leg], tell: &mut Vec<String>) -> Option<Known> {
    let field = |k: &str| s.fields.get(k).map_or("", String::as_str);
    let old = matches!(field("Spice_Primitive"), "V" | "I") && !field("Spice_Model").is_empty();
    let kind = match field("Sim.Device") { "" => what.get(..1)?, d => d };
    if !old && !(s.lib.starts_with("Simulation_SPICE:") || !field("Sim.Device").is_empty()) || !old && !matches!(kind, "V" | "I") {
        return None;
    }
    let line = if old {
        format!("{}1 a b {}", field("Spice_Primitive"), field("Spice_Model"))
    } else {
        let given = pairs(field("Sim.Params"));
        let of = |k: &str, usual: &str| given.get(k).map_or_else(|| usual.to_string(), |v| number(v).unwrap_or_else(|| v.clone()));
        let form = match field("Sim.Type") { "" => what.get(1..)?, t => t };
        let ac = given.get("ac").map(|v| format!(" AC {v}")).unwrap_or_default();
        let shape = match form.to_uppercase().as_str() {
            "SIN" => format!("SIN({} {} {} {} {})", of("dc", "0"), of("ampl", "1"), of("f", "1k"), of("td", "0"), of("theta", "0")),
            "PULSE" => format!("PULSE({} {} {} {} {} {} {})", of("y1", "0"), of("y2", "5"), of("td", "0"), of("tr", "10n"), of("tf", "10n"), of("tw", "0.5m"), of("per", "1m")),
            "PWL" => format!("PWL({})", given.get("pwl")?),
            "DC" | "" => {
                let v = given.get("dc").cloned().or_else(|| number(&s.value));
                if v.is_none() {
                    tell.push(format!("{} has no value in KiCad and gets 0", s.name));
                }
                format!("DC {}", v.map_or_else(|| "0".into(), |v| number(&v).unwrap_or(v)))
            }
            _ => return None,
        };
        format!("{kind}1 a b {shape}{ac}")
    };
    let f = import::find(&parse::element(&line).ok()?, &HashMap::new(), &Library::default(), None)?;
    Some(Known { symbol: f.symbol, legs: legs.to_vec(), value: f.value, params: f.params })
}

// ---- The drawing ----

/// Names that are one word for Solder, and the same only for the same net.
#[derive(Default, Clone)]
struct Names {
    texts: HashMap<String, String>,
    taken: HashSet<String>,
}

impl Names {
    fn give(&mut self, name: &str) -> String {
        if let Some(t) = self.texts.get(name) {
            return t.clone();
        }
        let text = self.fresh(name);
        self.texts.insert(name.into(), text.clone());
        text
    }
    fn fresh(&mut self, name: &str) -> String {
        let key = |t: &str| if is_ground(t) { "0".to_string() } else { word(t).to_lowercase() };
        let text = (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name}_{n}") }).find(|t| !self.taken.contains(&key(t))).expect("one is free");
        self.taken.insert(key(&text));
        text
    }
}

/// How places become those of Solder's grid.
#[derive(Clone, Copy)]
struct Grid {
    step: i64,
    origin: Spot,
}

impl Grid {
    fn at(&self, s: Spot) -> Point {
        let whole = |v: i64| (v as f64 / self.step as f64).round() as i32;
        pt(whole(s.0 - self.origin.0), whole(s.1 - self.origin.1))
    }
}

struct Maker<'a> {
    pages: &'a [Page],
    s: Schematic,
    next: u32,
    step: i64,
    global: Names,
    /// Global names on more than one sheet.
    everywhere: HashSet<String>,
    local: Vec<Names>,
    problems: Vec<String>,
    boxes: HashMap<(String, u32), usize>,
}

impl Maker<'_> {
    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    /// A symbol that is a box with KiCad's pins.
    fn boxed(&mut self, s: &Placed) -> (String, Vec<Leg>) {
        let whole = |v: i64, from: i64| ((v - from) as f64 / self.step as f64).round() as i32;
        let first = s.pins[0].0.at;
        let zero = Spot(first.0 - whole(first.0, 0) as i64 * self.step, first.1 - whole(first.1, 0) as i64 * self.step);
        let legs = s.pins.iter().map(|p| Leg::Here(p.1)).collect();
        let key = (format!("{} {}", s.lib, s.pins.len()), s.unit);
        if let Some(i) = self.boxes.get(&key) {
            return (self.s.symbols[*i].id(), legs);
        }
        let stem = s.lib.rsplit(':').next().unwrap_or("");
        let stem = word(&if s.several { format!("{stem}_{}", letter(s.unit)) } else { stem.to_string() });
        let taken = |t: &str| self.s.symbols.iter().any(|o| o.name.eq_ignore_ascii_case(t)) || models::find(t).is_some();
        let name = (1..).map(|n| if n == 1 { stem.clone() } else { format!("{stem}_{n}") }).find(|t| !taken(t)).expect("one is free");
        let mut pins: Vec<String> = Vec::new();
        for (p, _) in &s.pins {
            let own = plain(&p.name);
            let own = if own.is_empty() || own == "~" { p.number.clone() } else { own };
            let there = |t: &str| pins.iter().any(|o| word(o).eq_ignore_ascii_case(&word(t)));
            let mut text = own.clone();
            let mut n = 1;
            while there(&text) {
                text = if n == 1 { format!("{own}_{}", p.number) } else { format!("{own}_{}_{n}", p.number) };
                n += 1;
            }
            pins.push(text);
        }
        let places = s.pins.iter().map(|p| pt(whole(p.0.at.0, zero.0), whole(p.0.at.1, zero.1))).collect();
        let edges: Vec<i64> = s.fields.get("\0box").map_or("", String::as_str).split(' ').filter_map(|v| v.parse().ok()).collect();
        // Rounded to the inside, so that the pins stay outside.
        let inside = |v: i64, zero: i64, up: bool| { let v = (v - zero) as f64 / self.step as f64; (if up { v.ceil() } else { v.floor() }) as i32 };
        let body = match edges[..] {
            [l, t, r, b] => [inside(l, zero.0, true), inside(t, zero.1, true), inside(r, zero.0, false), inside(b, zero.1, false)],
            _ => [0; 4],
        };
        let i = Imported { name, pins, params: Vec::new(), file: String::new(), module: false, places, body: Some(body) };
        let id = i.id();
        self.boxes.insert(key, self.s.symbols.len());
        self.s.symbols.push(i);
        (id, legs)
    }

    /// Draws a page into its sheet, with KiCad's wires or with names at the pins.
    fn draw(&mut self, ix: usize, wired: bool) -> Result<bool> {
        let page = &self.pages[ix];
        let everything = page.wires.iter().flat_map(|w| [w.0, w.1]).chain(page.symbols.iter().flat_map(|s| s.pins.iter().map(|p| p.1))).chain(page.tags.iter().map(|t| t.at)).chain(page.sheets.iter().flat_map(|s| s.pins.iter().map(|p| p.1)));
        let first = everything.clone().next().unwrap_or_default();
        let (left, top) = everything.fold((first.0, first.1), |(l, t), s| (l.min(s.0), t.min(s.1)));
        let grid = Grid { step: self.step, origin: Spot(first.0 - (first.0 - left) / self.step * self.step, first.1 - (first.1 - top) / self.step * self.step) };
        let mut sheet = Sheet::named(&self.s.sheets[ix].name);
        let mut names = self.local[ix].clone();

        // A name for each net that has one, or needs one.
        let mut called: HashMap<usize, (LabelKind, String)> = HashMap::new();
        let mut keys: Vec<&(Scope, String)> = page.nets.named.keys().collect();
        keys.sort();
        for key in keys {
            let text = if key.0 == Scope::Global { self.global.texts[&key.1].clone() } else { names.texts[&key.1].clone() };
            let kind = if key.0 == Scope::Local { LabelKind::Net } else if is_ground(&text) { LabelKind::Ground } else { LabelKind::Power };
            called.entry(page.nets.root(page.nets.named[key])).or_insert((kind, text));
        }

        // What is where, so that no pin lands on another net.
        let mut there: HashMap<Point, usize> = HashMap::new();
        for spot in page.nets.of.keys().filter(|s| s.1 != FAR) {
            there.insert(grid.at(*spot), page.nets.at(*spot));
        }
        for (a, b) in page.wires.iter().filter(|_| wired) {
            let (of, a, b) = (page.nets.at(*a), grid.at(*a), grid.at(*b));
            let mid = corner(a, b, true);
            for (from, to) in [(a, mid), (mid, b)] {
                let d = pt((to.x - from.x).signum(), (to.y - from.y).signum());
                let mut at = from;
                while at != to {
                    at = at + d;
                    there.entry(at).or_insert(of);
                }
            }
        }
        let there = std::cell::RefCell::new(there);
        let clear = |leg: &Leg, at: Point| there.borrow().get(&at).is_none_or(|n| *n == page.nets.at(match leg { Leg::Here(s) | Leg::Elsewhere(s) => *s }));
        let taken = |part: &Part, pins: &[super::symbols::Pin], legs: &[Leg]| {
            for (pin, Leg::Here(s) | Leg::Elsewhere(s)) in pins.iter().zip(legs) {
                there.borrow_mut().entry(part.place(pin.at)).or_insert(page.nets.at(*s));
            }
        };

        // Parts, each with the nets of its pins.
        let mut told = Vec::new();
        let mut ends: Vec<(u32, usize, Leg)> = Vec::new();
        let known: Vec<Option<Known>> = page.symbols.iter().map(|s| known(s, &page.symbols, &mut told)).collect();
        // The part of an op-amp that has only its supplies is in the others.
        let used: HashSet<Spot> = known.iter().flatten().flat_map(|k| &k.legs).filter_map(|l| if let Leg::Elsewhere(s) = l { Some(*s) } else { None }).collect();
        let mut refs: HashSet<String> = HashSet::new();
        for (s, k) in page.symbols.iter().zip(known) {
            if k.is_none() && s.pins.iter().all(|p| used.contains(&p.1)) {
                continue;
            }
            let (symbol, legs, value, params) = match k {
                Some(k) => (k.symbol, k.legs, k.value, k.params),
                None => {
                    let (id, legs) = self.boxed(s);
                    told.push(format!("{} is a box, because Solder has no {}. Give it a model before you simulate", s.name, s.lib.rsplit(':').next().unwrap_or("")));
                    (id, legs, String::new(), BTreeMap::new())
                }
            };
            let own = if s.several { format!("{}{}", s.name, letter(s.unit)) } else { s.name.clone() };
            let stem = own.trim_end_matches(['?', '*']).to_string();
            let name = std::iter::once(own.clone()).chain((1..).map(|n| format!("{stem}{n}"))).find(|n| !n.is_empty() && !n.ends_with(['?', '*']) && !refs.contains(&n.to_lowercase())).expect("one is free");
            refs.insert(name.to_lowercase());
            let library = Library::of(&self.s);
            let shape = library.get(&symbol).expect("it was found there");
            let mut part = Part { id: self.id(), symbol, name, value, params, ..Part::default() };
            fit(&mut part, shape, &legs, grid, shape.id.contains(':').then_some((s.turn, s.mirror)), &clear, None);
            taken(&part, &shape.pins, &legs);
            ends.extend(legs.iter().enumerate().map(|(i, l)| (part.id, i, *l)));
            sheet.parts.push(part);
        }
        for inner in &page.sheets {
            let name = self.s.sheets[inner.file].name.clone();
            let library = Library::of(&self.s);
            let symbol = library.get(&format!("sheet:{name}")).expect("it is one of them");
            let texts = &self.local[inner.file].texts;
            let mut legs = vec![None; symbol.pins.len()];
            for (pin, at) in &inner.pins {
                match texts.get(pin).and_then(|t| symbol.pins.iter().position(|p| p.name.eq_ignore_ascii_case(t))) {
                    Some(i) => legs[i] = Some(Leg::Here(*at)),
                    None => told.push(format!("The pin {pin} of the sheet {} leads nowhere inside", inner.name)),
                }
            }
            for (pin, far) in &inner.nets {
                if let Some(i) = texts.get(pin).and_then(|t| symbol.pins.iter().position(|p| p.name.eq_ignore_ascii_case(t))) {
                    legs[i].get_or_insert(Leg::Elsewhere(*far));
                }
            }
            let own = word(&inner.name);
            let name = (1..).map(|n| if n == 1 { own.clone() } else { format!("{own}_{n}") }).find(|n| !refs.contains(&n.to_lowercase())).expect("one is free");
            refs.insert(name.to_lowercase());
            let mut part = Part { id: self.id(), symbol: symbol.id.clone(), name, ..Part::default() };
            let known: Vec<(usize, Leg)> = legs.iter().enumerate().filter_map(|(i, l)| Some((i, (*l)?))).collect();
            let mut shape = symbol.clone();
            shape.pins = known.iter().map(|(i, _)| symbol.pins[*i].clone()).collect();
            let ways: Vec<Leg> = known.iter().map(|k| k.1).collect();
            fit(&mut part, &shape, &ways, grid, Some((0, false)), &clear, Some(grid.at(inner.at)));
            taken(&part, &shape.pins, &ways);
            ends.extend(legs.iter().enumerate().filter_map(|(i, l)| Some((part.id, i, (*l)?))));
            sheet.parts.push(part);
        }

        let library = Library::of(&self.s);
        let net = |l: &Leg| page.nets.at(match l { Leg::Here(s) | Leg::Elsewhere(s) => *s });
        let mut uses: HashMap<usize, usize> = HashMap::new();
        ends.iter().for_each(|e| *uses.entry(net(&e.2)).or_default() += 1);
        let mut labels: Vec<(u32, usize)> = Vec::new();
        let mut tag = |id: u32, sheet: &mut Sheet, called: &mut HashMap<usize, (LabelKind, String)>, labels: &mut Vec<(u32, usize)>, at: Point, of: usize, turn: u8| {
            let (kind, text) = called.entry(of).or_insert_with(|| (LabelKind::Net, names.fresh("net"))).clone();
            // Those of supplies point up and those of ground down when they are not turned.
            let turn = match kind { LabelKind::Ground => (turn + 3) % 4, LabelKind::Power => (turn + 1) % 4, _ => turn };
            if !sheet.labels.iter().any(|l| l.at == at && l.kind == kind) {
                sheet.labels.push(Label { id, kind, text: if kind == LabelKind::Ground { String::new() } else { text }, at, turn });
                labels.push((id, of));
            }
        };
        let place = |sheet: &Sheet, part: u32, pin: usize| {
            let p = sheet.part(part).expect("it was just made");
            let symbol = library.get(&p.symbol).expect("it was found there");
            let at = p.place(symbol.pins[pin].at);
            let (l, _, r, _) = symbol.turned_body(p);
            // Away from the part.
            (at, if (at.x as f32) < l { 2 } else if at.x as f32 > r { 0 } else if at.y < p.at.y { 3 } else { 1 })
        };
        if wired {
            for (a, b) in &page.wires {
                let (a, b) = (grid.at(*a), grid.at(*b));
                let mid = corner(a, b, true);
                for (from, to) in [(a, mid), (mid, b)] {
                    if from != to {
                        let id = self.id();
                        sheet.wires.push(Wire { id, from, to });
                    }
                }
            }
            for d in &page.dots {
                let (id, at) = (self.id(), grid.at(*d));
                // Where wires only meet, they are joined without one.
                let across = sheet.wires.iter().filter(|w| w.touches(at) && !w.ends_at(at)).count();
                if across > 1 {
                    sheet.labels.push(Label { id, kind: LabelKind::Junction, text: String::new(), at, turn: 0 });
                }
            }
            // A supply at the part of an op-amp that is not drawn has nothing to do.
            for t in page.tags.iter().filter(|t| !used.contains(&t.at)) {
                let of = page.nets.at(t.at);
                let text = if t.scope == Scope::Global { self.global.texts[&t.text].clone() } else { self.local[ix].texts[&t.text].clone() };
                let kind = match t.scope {
                    Scope::Local => t.kind,
                    Scope::Global if is_ground(&text) => LabelKind::Ground,
                    Scope::Global if t.kind == LabelKind::Power || ix > 0 || self.everywhere.contains(&t.text) => LabelKind::Power,
                    Scope::Global => t.kind,
                };
                let id = self.id();
                let turn = if t.kind == LabelKind::Power || kind != LabelKind::Power && kind != LabelKind::Ground { t.turn } else { 0 };
                sheet.labels.push(Label { id, kind, text: if kind == LabelKind::Ground { String::new() } else { text }, at: grid.at(t.at), turn });
                labels.push((id, of));
            }
            // The nets of a bus that leave the sheet stand in a row beside the drawing.
            for (n, t) in page.bus_nets.iter().enumerate() {
                let id = self.id();
                sheet.labels.push(Label { id, kind: t.kind, text: self.local[ix].texts[&t.text].clone(), at: pt(-12, 3 * n as i32), turn: 2 });
                labels.push((id, page.nets.root(page.nets.named[&(Scope::Local, t.text.clone())])));
            }
            // The pins for a supply that nobody sees in KiCad.
            for (pin, at) in page.symbols.iter().flat_map(|s| &s.pins).filter(|(p, at)| p.supply && !used.contains(at)) {
                let text = self.global.texts[&plain(&pin.name)].clone();
                let kind = if is_ground(&text) { LabelKind::Ground } else { LabelKind::Power };
                let place = grid.at(*at);
                if !sheet.labels.iter().any(|l| l.at == place && l.kind == kind) {
                    let id = self.id();
                    sheet.labels.push(Label { id, kind, text: if kind == LabelKind::Ground { String::new() } else { text }, at: place, turn: 0 });
                    labels.push((id, page.nets.at(*at)));
                }
            }
            let mut router = Router::new(&sheet, &library);
            for (part, pin, leg) in &ends {
                let (at, turn) = place(&sheet, *part, *pin);
                let of = net(leg);
                let from = match leg {
                    Leg::Here(s) => grid.at(*s),
                    Leg::Elsewhere(_) => {
                        if uses[&of] > 1 || called.contains_key(&of) {
                            tag(self.id(), &mut sheet, &mut called, &mut labels, at, of, turn);
                        }
                        continue;
                    }
                };
                let (cost, way) = router.best(from, at, None);
                if cost.touches > 0 || cost.length_and_corners > 60 {
                    tag(self.id(), &mut sheet, &mut called, &mut labels, at, of, turn);
                    tag(self.id(), &mut sheet, &mut called, &mut labels, from, of, 0);
                    continue;
                }
                for w in way.windows(2) {
                    let id = self.id();
                    sheet.wires.push(Wire { id, from: w[0], to: w[1] });
                    router.add(w[0], w[1]);
                }
            }
        } else {
            // The outside sees the ports of a sheet by their labels.
            let mut ports: Vec<&Tag> = page.tags.iter().chain(&page.bus_nets).filter(|t| t.scope == Scope::Local && t.kind.is_port()).collect();
            ports.sort_by(|a, b| a.text.cmp(&b.text));
            ports.dedup_by(|a, b| a.text == b.text);
            for (n, t) in ports.into_iter().enumerate() {
                let id = self.id();
                sheet.labels.push(Label { id, kind: t.kind, text: self.local[ix].texts[&t.text].clone(), at: pt(-12, 3 * n as i32), turn: 2 });
                labels.push((id, page.nets.root(page.nets.named[&(Scope::Local, t.text.clone())])));
            }
            for (part, pin, leg) in &ends {
                let of = net(leg);
                if uses[&of] > 1 || called.contains_key(&of) {
                    let (at, turn) = place(&sheet, *part, *pin);
                    tag(self.id(), &mut sheet, &mut called, &mut labels, at, of, turn);
                }
            }
        }

        let same = {
            let c = nets::connections(&sheet, &library);
            let (mut there, mut back) = (HashMap::new(), HashMap::new());
            let mut fits = |of: usize, n: Option<&usize>| n.is_some_and(|n| *there.entry(of).or_insert(*n) == *n && *back.entry(*n).or_insert(of) == of);
            ends.iter().all(|(part, pin, leg)| fits(net(leg), c.of_pin.get(&(*part, *pin)))) && labels.iter().all(|(id, of)| fits(*of, c.of_label.get(id)))
        };
        if !same {
            return Ok(false);
        }
        for (text, at) in &page.texts {
            self.text(&mut sheet, text, grid.at(*at));
        }
        self.problems.extend(told);
        self.s.sheets[ix] = sheet;
        Ok(true)
    }

    /// A text is for people, unless its lines are commands for SPICE.
    fn text(&mut self, sheet: &mut Sheet, text: &str, at: Point) {
        let mut lines = Vec::new();
        let commands = text.lines().any(|l| l.starts_with('.') && l[1..].starts_with(|c: char| c.is_ascii_alphabetic()));
        for l in text.lines() {
            let first = l.split_whitespace().next().unwrap_or("").to_lowercase();
            if commands && Analysis::is(&first) && let Ok(analysis) = Analysis::parse(l) {
                self.s.analyses.push(Setup { analysis, on: true });
            } else {
                lines.push(l);
            }
        }
        let text = lines.join("\n");
        if text.trim().is_empty() {
            return;
        }
        let id = self.id();
        if commands {
            sheet.directives.push(Directive { id, text, at });
        } else {
            sheet.notes.push(Note { id, text, at });
        }
    }
}

fn letter(unit: u32) -> char {
    char::from_u32('A' as u32 + unit.clamp(1, 26) - 1).unwrap_or('A')
}

/// Turns and moves a part so that its pins are near those in KiCad, best in line with them.
fn fit(part: &mut Part, symbol: &Symbol, legs: &[Leg], grid: Grid, fixed: Option<(u8, bool)>, clear: &dyn Fn(&Leg, Point) -> bool, usual: Option<Point>) {
    let ends: Vec<(Point, Point)> = legs.iter().zip(&symbol.pins).filter_map(|(l, p)| if let Leg::Here(s) = l { Some((grid.at(*s), p.at)) } else { None }).collect();
    let n = ends.len().max(1) as f32;
    let mut best: Option<((usize, i32, i32, u8, i32), u8, bool, Point)> = None;
    for way in 0..8u8 {
        let (turn, mirror) = (way % 4, way > 3);
        if fixed.is_some_and(|f| f != (turn, mirror)) {
            continue;
        }
        let mut p = Part { turn, mirror, at: pt(0, 0), ..part.clone() };
        let (x, y) = ends.iter().map(|(there, own)| *there - p.place(*own)).fold((0., 0.), |(x, y), d| (x + d.x as f32 / n, y + d.y as f32 / n));
        // A sheet with nothing but buses has no pins to go by.
        let (middle, around) = match usual {
            Some(at) if ends.is_empty() => (at, 24),
            _ => (pt(x.round() as i32, y.round() as i32), 4),
        };
        for (dx, dy) in (-around..=around).flat_map(|x| (-around..=around).map(move |y| (x, y))) {
            p.at = middle + pt(dx, dy);
            let (mut slanted, mut far) = (0, 0);
            for (there, own) in &ends {
                let d = *there - p.place(*own);
                slanted += i32::from(d.x != 0 && d.y != 0);
                far += d.x.abs() + d.y.abs();
            }
            let wrong = legs.iter().zip(&symbol.pins).filter(|(l, own)| !clear(l, p.place(own.at))).count();
            let cost = (wrong, slanted, far, way, dx.abs() + dy.abs());
            if best.as_ref().is_none_or(|(c, ..)| cost < *c) {
                best = Some((cost, turn, mirror, p.at));
            }
        }
    }
    if let Some((_, turn, mirror, at)) = best {
        (part.turn, part.mirror, part.at) = (turn, mirror, at);
    }
}

/// Makes a schematic from KiCad's. `open` gives the text of the files of its other sheets.
pub fn import_kicad(text: &str, open: &mut dyn FnMut(&str) -> Option<String>) -> Result<Import> {
    let (pages, mut problems) = Reader::all(text, open)?;
    let one = one_name(&pages);

    // One step for all sheets, because they share the boxes.
    let own = pages.iter().flat_map(|p| &p.symbols).all(|s| s.lib.starts_with("Solder:"));
    let spots = |p: &Page| -> Vec<Spot> { p.wires.iter().flat_map(|w| [w.0, w.1]).chain(p.symbols.iter().flat_map(|s| s.pins.iter().map(|q| q.1))).chain(p.tags.iter().map(|t| t.at)).collect() };
    let fits = |step: i64| pages.iter().map(spots).all(|s| s.iter().all(|p| (p.0 - s[0].0) % step == 0 && (p.1 - s[0].1) % step == 0));
    let step = STEPS.into_iter().skip(usize::from(!own)).find(|s| fits(*s)).unwrap_or(STEPS[1]);

    let mut s = Schematic { title: pages[0].title.clone(), ..Schematic::default() };
    let mut taken: HashSet<String> = HashSet::from(["main".into()]);
    for p in &pages[1..] {
        let name = (1..).map(|n| if n == 1 { p.name.clone() } else { format!("{}_{n}", p.name) }).find(|n| !taken.contains(&n.to_lowercase())).expect("one is free");
        taken.insert(name.to_lowercase());
        s.sheets.push(Sheet::named(&name));
    }
    let mut global = Names::default();
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for p in &pages {
        p.nets.named.keys().filter(|k| k.0 == Scope::Global).for_each(|k| *count.entry(&k.1).or_default() += 1);
    }
    // The real ground first, so that no other name takes its place.
    let mut order: Vec<&str> = count.keys().copied().collect();
    order.sort_by_key(|n| (!is_ground(n), *n));
    order.iter().filter(|n| one[**n] == **n).for_each(|n| { global.give(n); });
    for (n, first) in one.iter().filter(|(n, first)| n != first) {
        let text = global.texts[first].clone();
        problems.push(Problem::warning(format!("{n} and {first} are one net, so both are called {text}")));
        global.texts.insert(n.clone(), text);
    }
    let local = pages.iter().map(|p| {
        let mut names = Names { taken: global.taken.clone(), ..Names::default() };
        let mut all: Vec<&str> = p.nets.named.keys().filter(|k| k.0 == Scope::Local).map(|k| k.1.as_str()).collect();
        all.sort();
        for n in all {
            // A plain name on the net of the supply with the same name is that supply.
            let same = count.contains_key(n) && p.nets.named.get(&(Scope::Global, n.to_string())).is_some_and(|g| p.nets.root(*g) == p.nets.root(p.nets.named[&(Scope::Local, n.to_string())]));
            if same {
                names.texts.insert(n.into(), global.texts[n].clone());
            } else {
                names.give(n);
            }
        }
        names
    }).collect();
    let everywhere = count.iter().filter(|c| *c.1 > 1 || one.iter().any(|(a, b)| a != b && (a == c.0 || b == c.0))).map(|c| c.0.to_string()).collect();
    // The ports have to be there before the sheets that use them.
    for (i, p) in pages.iter().enumerate().skip(1) {
        let names: &Vec<Names> = &local;
        s.sheets[i].labels = p.tags.iter().chain(&p.bus_nets).filter(|t| t.scope == Scope::Local && t.kind.is_port()).map(|t| Label { kind: t.kind, text: names[i].texts[&t.text].clone(), ..Label::default() }).collect();
    }
    let mut m = Maker { pages: &pages, s, next: 1, step, global, everywhere, local, problems: Vec::new(), boxes: HashMap::new() };
    // Inner sheets first: where their ports are decides about the pins of their symbols.
    let mut order = Vec::new();
    fn visit(pages: &[Page], i: usize, order: &mut Vec<usize>) {
        if !order.contains(&i) {
            pages[i].sheets.iter().for_each(|s| visit(pages, s.file, order));
            order.push(i);
        }
    }
    visit(&pages, 0, &mut order);
    for i in order {
        if !m.draw(i, true)? {
            m.problems.push(format!("The sheet {} is drawn with names instead of wires, because its wires would connect something else here", m.s.sheets[i].name));
            ensure!(m.draw(i, false)?, "the sheet {} has pins of different nets at the same place", m.s.sheets[i].name);
        }
    }
    let mut seen = HashSet::new();
    problems.extend(m.problems.into_iter().filter(|p| seen.insert(p.clone())).map(Problem::warning));
    Ok(Import { schematic: m.s, problems })
}

pub fn is_file(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// The same from a file, with the sheets beside it.
pub fn load(path: &std::path::Path) -> Result<Import> {
    use anyhow::Context as _;
    let text = crate::disk::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let folder = path.parent().unwrap_or(std::path::Path::new(""));
    import_kicad(&text, &mut |name| {
        let ends = name.to_lowercase().ends_with(&format!(".{EXTENSION}"));
        ends.then(|| crate::disk::read_to_string(folder.join(name)).ok()).flatten()
    })
    .with_context(|| format!("could not open {}", path.display()))
}

#[cfg(test)]
pub(super) mod tests;
