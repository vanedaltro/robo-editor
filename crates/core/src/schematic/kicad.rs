//! Writes a schematic for KiCad 8 and later. All symbols are inside the files, so that they
//! look and connect the same everywhere.
//!
//! Made from KiCad's public description of its file format.

use super::draw::{self, Side};
use super::nets::word;
use super::symbols::{Library, Shape, Symbol};
use super::{Label, LabelKind, Part, Point, Schematic};
use crate::spice::parse::is_ground;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
#[cfg(not(target_family = "wasm"))]
use {anyhow::{Context as _, Result}, std::path::{Path, PathBuf}};

/// Millimetres of a step of the grid. Half of it would be enough for KiCad, but not for its letters.
const STEP: f64 = 2.54;
/// Sheets inside each other at most, in case one contains itself.
const DEEPEST: usize = 20;
/// Width and height in millimetres.
const PAPERS: &[(&str, f64, f64)] = &[("A4", 297., 210.), ("A3", 420., 297.), ("A2", 594., 420.), ("A1", 841., 594.), ("A0", 1189., 841.)];

/// The files for a schematic, with their names. The first one is the one to open.
pub fn files(s: &Schematic, name: &str) -> Vec<(String, String)> {
    // Pins of parts are single wires there.
    let s = &*super::flatten::without_buses(s);
    let name = &tidy(name);
    let mut all = Uses { s, places: vec![Vec::new(); s.sheets.len()], names: HashMap::new(), taken: BTreeSet::new() };
    all.visit(0, &format!("/{}", id(name, "root")), 0);
    let library = Library::of(s);
    let used: Vec<usize> = (0..s.sheets.len()).filter(|i| !all.places[*i].is_empty()).collect();
    used.into_iter().map(|i| (file(s, name, i), Writer { s, library: &library, all: &all, project: name, ix: i, sheet: id(name, &format!("sheet{i}")), out: String::new() }.write())).collect()
}

/// Writes them into a new folder beside the others, such as `filter-kicad`, and gives the file to open.
/// An older export stays as it is, because somebody may have worked on it in KiCad.
#[cfg(not(target_family = "wasm"))]
pub fn export(s: &Schematic, name: &str, beside: &Path) -> Result<PathBuf> {
    let folder = |n: u32| beside.join(if n == 1 { format!("{}-kicad", tidy(name)) } else { format!("{}-kicad-{n}", tidy(name)) });
    let to = (1..).map(folder).find(|f| !f.exists()).expect("one is free");
    export_to(s, name, &to)
}

/// The same into this folder, which must be new or empty.
#[cfg(not(target_family = "wasm"))]
pub fn export_to(s: &Schematic, name: &str, to: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(to).with_context(|| format!("could not create {}", to.display()))?;
    let empty = std::fs::read_dir(to).with_context(|| format!("could not read {}", to.display()))?.next().is_none();
    anyhow::ensure!(empty, "{} has files already, and an export would replace work that was done in KiCad", to.display());
    let files = files(s, name);
    for (name, text) in &files {
        std::fs::write(to.join(name), text).with_context(|| format!("could not write {}", to.join(name).display()))?;
    }
    Ok(to.join(&files[0].0))
}

fn file(s: &Schematic, name: &str, ix: usize) -> String {
    if ix == 0 { format!("{name}.kicad_sch") } else { format!("{name}-{}.kicad_sch", tidy(&s.sheets[ix].name)) }
}

/// Fit for a file name.
fn tidy(name: &str) -> String {
    let t: String = name.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    if t.is_empty() { "circuit".into() } else { t }
}

/// The same thing has the same id each time, so that a new export differs only where the drawing does.
fn id(project: &str, what: &str) -> String {
    let half = |salt: u8| {
        let mut h = std::hash::DefaultHasher::new();
        (salt, project, what).hash(&mut h);
        h.finish()
    };
    let (a, b) = (half(1), half(2));
    format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}", a >> 32, a >> 16 & 0xffff, a & 0xfff, b >> 48 & 0x3fff | 0x8000, b & 0xffff_ffff_ffff)
}

/// Where each sheet is used, and what its parts are called there.
struct Uses<'a> {
    s: &'a Schematic,
    places: Vec<Vec<String>>,
    names: HashMap<(String, u32), String>,
    taken: BTreeSet<String>,
}

impl Uses<'_> {
    fn visit(&mut self, ix: usize, path: &str, depth: usize) {
        self.places[ix].push(path.into());
        for p in &self.s.sheets[ix].parts {
            if let Some(inner) = self.inner(p) {
                if depth < DEEPEST {
                    self.visit(inner, &format!("{path}/{}", sheet_id(ix, p.id)), depth + 1);
                }
                continue;
            }
            // KiCad wants a number at the end, and each name once in all sheets.
            let stem = p.name.trim_end_matches(|c: char| c.is_ascii_digit());
            let mut name = p.name.clone();
            let mut n = 1;
            while name == stem || self.taken.contains(&name) {
                name = format!("{stem}{n}");
                n += 1;
            }
            self.taken.insert(name.clone());
            self.names.insert((path.into(), p.id), name);
        }
    }

    fn inner(&self, p: &Part) -> Option<usize> {
        p.symbol.strip_prefix("sheet:").and_then(|n| self.s.sheet_named(n))
    }
}

/// What KiCad calls the pin of a footprint. Where makers differ, such as for transistors, it
/// is the letter, so that nobody gets a wrong one without noticing.
pub(super) fn pin_number(symbol: &Symbol, ix: usize) -> String {
    let name = &symbol.pins[ix].name;
    match symbol.id.as_str() {
        "led" | "diode" | "schottky" | "zener" => if name == "K" { "1" } else { "2" }.into(),
        "potentiometer" => (ix + 1).to_string(),
        _ if symbol.pins.len() == 2 && !symbol.id.contains(':') => (ix + 1).to_string(),
        _ => name.clone(),
    }
}

fn quoted(t: &str) -> String {
    format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', ""))
}

/// In names, KiCad writes these letters as words.
fn net(t: &str) -> String {
    quoted(&t.replace('{', "{brace}").replace('/', "{slash}"))
}

fn mm(steps: f64) -> String {
    let t = format!("{:.4}", steps * STEP);
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0".into() } else { t.into() }
}

fn effects(size: f64, side: Side, more: &str) -> String {
    let side = match side { Side::Left => " (justify left)", Side::Right => " (justify right)", Side::Centre => "" };
    format!("(effects (font (size {size} {size})){side}{more})")
}

struct Writer<'a> {
    s: &'a Schematic,
    library: &'a Library,
    all: &'a Uses<'a>,
    project: &'a str,
    ix: usize,
    sheet: String,
    out: String,
}

impl Writer<'_> {
    fn write(mut self) -> String {
        let sheet = &self.s.sheets[self.ix];
        // Everything goes onto the paper, by whole steps, and above its table.
        let ids = sheet.ids().collect();
        let (l, t, r, b) = super::edit::bounds(sheet, self.library, &ids).unwrap_or((0., 0., 10., 10.));
        let move_by = Point { x: 10 - l.floor() as i32, y: 10 - t.floor() as i32 };
        let (w, h) = ((r - l) as f64 + 20., (b - t) as f64 + 25.);
        let paper = PAPERS.iter().find(|p| p.1 >= w * STEP && p.2 >= h * STEP).map_or_else(|| format!("\"User\" {} {}", mm(w), mm(h)), |p| quoted(p.0));
        let root = if self.ix == 0 { id(self.project, "root") } else { self.sheet.clone() };
        self.out = format!("(kicad_sch (version 20231120) (generator \"solder\") (generator_version \"8.0\")\n(uuid \"{root}\")\n(paper {paper})\n");
        if !self.s.title.is_empty() {
            self.out += &format!("(title_block (title {}))\n", quoted(&self.s.title));
        }

        self.out += "(lib_symbols\n";
        let mut once = HashSet::new();
        for p in &sheet.parts {
            if let Some(symbol) = self.library.get(&p.symbol).filter(|_| self.all.inner(p).is_none())
                && once.insert(symbol.id.clone())
            {
                self.symbol(symbol);
            }
        }
        // Names are the same in any case here, but not in KiCad.
        let key = |t: &str| word(t).to_lowercase();
        let mut spelled: HashMap<String, String> = HashMap::new();
        for l in self.s.sheets.iter().flat_map(|s| &s.labels) {
            spelled.entry(key(&l.text)).or_insert(l.text.trim().into());
        }
        let is_ground = |l: &Label| l.kind == LabelKind::Ground || is_ground(l.text.trim());
        let spell = |l: &Label| if is_ground(l) { "GND".into() } else { spelled[&key(&l.text)].clone() };
        let labels: Vec<&Label> = sheet.labels.iter().filter(|l| l.kind != LabelKind::Junction && (is_ground(l) || !l.text.trim().is_empty())).collect();
        for l in labels.iter().filter(|l| is_ground(l) || l.kind == LabelKind::Power) {
            let name = spell(l);
            if once.insert(format!("power {name}")) {
                self.power(&name, is_ground(l));
            }
        }
        self.out += ")\n";

        let at = |p: Point| ((p.x + move_by.x) as f64, (p.y + move_by.y) as f64);
        let show = |p: Point| format!("{} {}", mm(at(p).0), mm(at(p).1));
        let mut dots: BTreeSet<Point> = draw::junctions(sheet, self.library).into_iter().collect();
        dots.extend(sheet.labels.iter().filter(|l| l.kind == LabelKind::Junction).map(|l| l.at));
        for p in &dots {
            let p = *p;
            self.out += &format!("(junction (at {}) (diameter 0) (color 0 0 0 0) (uuid \"{}\"))\n", show(p), self.id(&format!("dot {p:?}")));
        }
        let wire = |from: String, to: String, id: String| format!("(wire (pts (xy {from}) (xy {to})) (stroke (width 0) (type default)) (uuid \"{id}\"))\n");
        for w in &sheet.wires {
            // A dot joins only the ends of wires, so a wire that goes on is cut there.
            let mut stops: Vec<Point> = dots.iter().copied().filter(|p| w.touches(*p)).chain([w.from, w.to]).collect();
            stops.sort();
            stops.dedup();
            for (i, ends) in stops.windows(2).enumerate() {
                self.out += &wire(show(ends[0]), show(ends[1]), self.id(&format!("{} {i}", w.id)));
            }
        }
        let texts = sheet.directives.iter().map(|d| (d.id, &d.text, d.at, "no")).chain(sheet.notes.iter().map(|n| (n.id, &n.text, n.at, "yes")));
        for (id, text, p, out) in texts {
            let (x, y) = at(p);
            self.out += &format!("(text {} (exclude_from_sim {out}) (at {} {} 0) (effects (font (size 1.27 1.27)) (justify left top)) (uuid \"{}\"))\n", quoted(text), mm(x), mm(y - 0.5), self.id(&id.to_string()));
        }
        for (n, l) in labels.iter().enumerate() {
            // The same name as another kind of label joins here. For KiCad it is there as a plain one too.
            if l.kind != LabelKind::Net && !is_ground(l) && labels.iter().any(|o| o.kind != l.kind && key(&o.text) == key(&l.text)) {
                self.out += &format!("(label {} (at {} 0) {} (uuid \"{}\"))\n", net(&spell(l)), show(l.at), effects(1.27, Side::Left, ""), self.id(&format!("{} plain", l.id)));
            }
            let uuid = self.id(&l.id.to_string());
            // KiCad turns the other way round.
            let turn = (360 - 90 * (l.turn as i32 % 4)) % 360;
            let side = if turn == 180 || turn == 270 { Side::Right } else { Side::Left };
            if is_ground(l) || l.kind == LabelKind::Power {
                let turn = if l.kind == LabelKind::Ground || !is_ground(l) { turn } else { 0 };
                self.supply(is_ground(l), &spell(l), n, at(l.at), turn, l.id);
                continue;
            }
            let shape = match l.kind {
                LabelKind::Net => {
                    self.out += &format!("(label {} (at {} {turn}) (fields_autoplaced yes) {} (uuid \"{uuid}\"))\n", net(&spell(l)), show(l.at), effects(1.27, side, ""));
                    continue;
                }
                LabelKind::Input => "input",
                LabelKind::Output => "output",
                _ => "bidirectional",
            };
            // The first sheet has no outside.
            let what = if self.ix == 0 { "global_label" } else { "hierarchical_label" };
            self.out += &format!("({what} {} (shape {shape}) (at {} {turn}) (fields_autoplaced yes) {} (uuid \"{uuid}\"))\n", net(&spell(l)), show(l.at), effects(1.27, side, ""));
        }
        for p in &sheet.parts {
            let Some(symbol) = self.library.get(&p.symbol) else { continue };
            match self.all.inner(p) {
                Some(inner) => {
                    let (l, t, r, b) = symbol.turned_body(p);
                    let place = |x: f32, y: f32| ((x + move_by.x as f32) as f64, (y + move_by.y as f32) as f64);
                    let ((x, y), (w, h)) = (place(l, t), ((r - l) as f64, (b - t) as f64));
                    let mut text = format!("(sheet (at {} {}) (size {} {}) (stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0))\n(uuid \"{}\")\n", mm(x), mm(y), mm(w), mm(h), sheet_id(self.ix, p.id));
                    text += &format!("(property \"Sheetname\" {} (at {} {} 0) {})\n", quoted(&p.name), mm(x), mm(y - 0.6), effects(1.27, Side::Left, ""));
                    text += &format!("(property \"Sheetfile\" {} (at {} {} 0) {})\n", quoted(&file(self.s, self.project, inner)), mm(x), mm(y + h + 0.6), effects(1.27, Side::Left, ""));
                    let mut leads = String::new();
                    for (pin, end) in symbol.pins.iter().zip(p.pins(symbol)) {
                        let (px, py) = (end.x as f32, end.y as f32);
                        let (edge, turn, side) = if px < l { ((l, py), 180, Side::Left) } else if px > r { ((r, py), 0, Side::Right) } else if py < t { ((px, t), 90, Side::Right) } else { ((px, b), 270, Side::Left) };
                        let kind = self.s.sheets[inner].labels.iter().find(|l| l.kind.is_port() && l.text.eq_ignore_ascii_case(&pin.name)).map_or("bidirectional", |l| match l.kind {
                            LabelKind::Input => "input",
                            LabelKind::Output => "output",
                            _ => "bidirectional",
                        });
                        let (ex, ey) = place(edge.0, edge.1);
                        let name = spelled.get(&key(&pin.name)).unwrap_or(&pin.name);
                        text += &format!("(pin {} {kind} (at {} {} {turn}) {} (uuid \"{}\"))\n", net(name), mm(ex), mm(ey), effects(1.27, side, ""), self.id(&format!("{} {}", p.id, pin.name)));
                        leads += &wire(format!("{} {}", mm(ex), mm(ey)), show(end), self.id(&format!("{} {} lead", p.id, pin.name)));
                    }
                    let paths: String = self.all.places[self.ix].iter().enumerate().map(|(i, path)| format!("(path {} (page \"{}\"))", quoted(path), p.id as usize + i * 1000 + 1)).collect();
                    text += &format!("(instances (project {} {paths})))\n", quoted(self.project));
                    self.out += &text;
                    self.out += &leads;
                }
                None => {
                    let names: Vec<(String, String)> = self.all.places[self.ix].iter().map(|path| (path.clone(), self.all.names[&(path.clone(), p.id)].clone())).collect();
                    let caption = symbol.caption(p);
                    let value = if caption.is_empty() { symbol.name.clone() } else { caption };
                    // Sources stand for a supply or an instrument, and belong on no board.
                    let real = symbol.group != "Sources" && !symbol.pins.is_empty();
                    // The other way round, unless it is mirrored: KiCad mirrors what was turned already.
                    let turn = if p.mirror { 90 * (p.turn as i32 % 4) } else { (360 - 90 * (p.turn as i32 % 4)) % 360 };
                    let places = draw::captions(p, symbol).map(|(x, y, side)| ((x + move_by.x as f32) as f64, (y + move_by.y as f32) as f64, side));
                    // For reading it again: the caption is not all that it has.
                    let own = if p.value.is_empty() && p.params.is_empty() { String::new() } else { serde_json::to_string(&(&p.value, &p.params)).expect("plain data") };
                    let pins: Vec<String> = (0..symbol.pins.len()).map(|i| pin_number(symbol, i)).collect();
                    self.instance(&symbol_name(symbol), at(p.at), turn, p.mirror, real, &names, &value, places, &pins, &p.id.to_string(), &own);
                }
            }
        }
        if self.ix == 0 {
            self.out += "(sheet_instances (path \"/\" (page \"1\")))\n";
        }
        self.out += ")\n";
        self.out
    }

    fn id(&self, what: &str) -> String {
        id(&self.sheet, what)
    }

    #[allow(clippy::too_many_arguments)]
    fn instance(&mut self, symbol: &str, (x, y): (f64, f64), turn: i32, mirror: bool, real: bool, names: &[(String, String)], value: &str, places: [(f64, f64, Side); 2], pins: &[String], key: &str, own: &str) {
        let yes = |b: bool| if b { "yes" } else { "no" };
        self.out += &format!("(symbol (lib_id {}) (at {} {} {turn}){} (unit 1) (exclude_from_sim no) (in_bom {}) (on_board {}) (dnp no)\n(uuid \"{}\")\n",
            quoted(&format!("Solder:{symbol}")), mm(x), mm(y), if mirror { " (mirror y)" } else { "" }, yes(real), yes(real), self.id(key));
        // Texts turn with their part. This turns them back.
        let upright = if turn % 180 == 90 { 90 } else { 0 };
        let flipped = matches!((turn, mirror), (180, false) | (90, false) | (0, true) | (270, true));
        for (what, text, (x, y, side)) in [("Reference", names[0].1.as_str(), places[0]), ("Value", value, places[1])] {
            let side = match side {
                Side::Left if flipped => Side::Right,
                Side::Right if flipped => Side::Left,
                s => s,
            };
            let hide = if text.starts_with('#') { " (hide yes)" } else { "" };
            self.out += &format!("(property \"{what}\" {} (at {} {} {upright}) {})\n", quoted(text), mm(x), mm(y), effects(1.27, side, hide));
        }
        for (what, text) in [("Footprint", ""), ("Datasheet", ""), ("Solder", own)].into_iter().filter(|w| w.0 != "Solder" || !w.1.is_empty()) {
            self.out += &format!("(property \"{what}\" {} (at {} {} 0) {})\n", quoted(text), mm(x), mm(y), effects(1.27, Side::Centre, " (hide yes)"));
        }
        for p in pins {
            self.out += &format!("(pin {} (uuid \"{}\"))", quoted(p), self.id(&format!("{key} pin {p}")));
        }
        let paths: String = names.iter().map(|(path, name)| format!("(path {} (reference {}) (unit 1))", quoted(path), quoted(name))).collect();
        self.out += &format!("\n(instances (project {} {paths})))\n", quoted(self.project));
    }

    fn supply(&mut self, ground: bool, name: &str, n: usize, at: (f64, f64), turn: i32, key: u32) {
        // Away from the wire, in the direction in which it points.
        let away = if ground { (0., 1.6) } else { (0., -1.) };
        let (dx, dy) = match turn { 90 => (away.1, -away.0), 180 => (-away.0, -away.1), 270 => (-away.1, away.0), _ => away };
        let side = if dx > 0.5 { Side::Left } else if dx < -0.5 { Side::Right } else { Side::Centre };
        let names: Vec<(String, String)> = self.all.places[self.ix].iter().enumerate().map(|(i, path)| (path.clone(), format!("#PWR{:02}{:02}{n:03}", self.ix, i))).collect();
        let place = (at.0 + dx, at.1 + dy, side);
        self.instance(&power_name(name), at, turn, false, false, &names, name, [place, place], &["1".into()], &key.to_string(), "");
    }

    fn head(&mut self, name: &str, prefix: &str, value: &str, power: bool, named: bool) {
        self.out += &format!("(symbol {}{} (pin_numbers hide) (pin_names (offset 0.4){}) (exclude_from_sim no) (in_bom yes) (on_board yes)\n",
            quoted(&format!("Solder:{name}")), if power { " (power)" } else { "" }, if named { "" } else { " hide" });
        for (what, text, hide) in [("Reference", prefix, power), ("Value", value, false), ("Footprint", "", true), ("Datasheet", "", true)] {
            self.out += &format!("(property \"{what}\" {} (at 0 0 0) {})\n", quoted(text), effects(1.27, Side::Centre, if hide { " (hide yes)" } else { "" }));
        }
    }

    fn symbol(&mut self, s: &Symbol) {
        let name = symbol_name(s);
        let named = s.pins.iter().any(|p| p.shown);
        self.head(&name, &s.prefix, &s.name, false, named);
        self.shapes(&name, &s.shapes);
        self.out += &format!("(symbol {}\n", quoted(&format!("{name}_1_1")));
        for (i, p) in s.pins.iter().enumerate() {
            // A name stands behind the pin, so the pin reaches to the edge there.
            let (x, y) = (p.at.x as f32, p.at.y as f32);
            let (turn, long) = if !p.shown { (0, 0.) } else if x < s.body.0 { (0, s.body.0 - x) } else if x > s.body.2 { (180, x - s.body.2) } else if y < s.body.1 { (270, s.body.1 - y) } else { (90, y - s.body.3) };
            self.out += &format!("(pin passive line (at {} {} {turn}) (length {}) (name {} {}) (number {} {}))\n",
                mm(x as f64), mm(-y as f64), mm(long as f64), quoted(&p.name), effects(1.27, Side::Centre, ""), quoted(&pin_number(s, i)), effects(1.27, Side::Centre, ""));
        }
        self.out += "))\n";
    }

    fn power(&mut self, value: &str, ground: bool) {
        let name = power_name(value);
        self.head(&name, "#PWR", value, true, false);
        let shapes = if ground {
            vec![Shape::Line(vec![(0., 0.), (0., 0.5)]), Shape::Line(vec![(-0.7, 0.5), (0.7, 0.5)]), Shape::Line(vec![(-0.42, 0.8), (0.42, 0.8)]), Shape::Line(vec![(-0.15, 1.1), (0.15, 1.1)])]
        } else {
            vec![Shape::Line(vec![(0., 0.), (0., -0.6)]), Shape::Line(vec![(-0.6, -0.6), (0.6, -0.6)])]
        };
        self.shapes(&name, &shapes);
        self.out += &format!("(symbol {} (pin power_in line (at 0 0 {}) (length 0) (name {} {}) (number \"1\" {}))))\n",
            quoted(&format!("{name}_1_1")), if ground { 270 } else { 90 }, quoted(value), effects(1.27, Side::Centre, ""), effects(1.27, Side::Centre, ""));
    }

    /// Symbols have their y axis upwards.
    fn shapes(&mut self, name: &str, shapes: &[Shape]) {
        self.out += &format!("(symbol {}\n", quoted(&format!("{name}_0_1")));
        let xy = |x: f32, y: f32| format!("{} {}", mm(x as f64), mm(-y as f64));
        let ink = |fill: bool| format!("(stroke (width 0) (type default)) (fill (type {}))", if fill { "outline" } else { "none" });
        for s in shapes {
            self.out += &match s {
                Shape::Line(p) | Shape::Fill(p) => {
                    let mut points: String = p.iter().map(|(x, y)| format!("(xy {})", xy(*x, *y))).collect();
                    let fill = matches!(s, Shape::Fill(_));
                    if fill && let Some((x, y)) = p.first() {
                        points += &format!("(xy {})", xy(*x, *y));
                    }
                    format!("(polyline (pts {points}) {})\n", ink(fill))
                }
                Shape::Circle { x, y, r } => format!("(circle (center {}) (radius {}) {})\n", xy(*x, *y), mm(*r as f64), ink(false)),
                Shape::Arc { x, y, r, from, to } => {
                    let on = |a: f32| xy(x + r * a.to_radians().cos(), y + r * a.to_radians().sin());
                    format!("(arc (start {}) (mid {}) (end {}) {})\n", on(*from), on((from + to) / 2.), on(*to), ink(false))
                }
                Shape::Text { x, y, text } => format!("(text {} (at {} 0) {})\n", quoted(text), xy(*x, *y), effects(1.27, Side::Centre, "")),
            };
        }
        self.out += ")\n";
    }
}

/// The id of a sheet where it is used. It is a part of the path to what is inside.
fn sheet_id(within: usize, part: u32) -> String {
    id("sheet", &format!("{within} {part}"))
}

pub(super) fn symbol_name(s: &Symbol) -> String {
    tidy(&s.id)
}
fn power_name(name: &str) -> String {
    format!("supply_{}", name.chars().map(|c| if c.is_alphanumeric() || "+-_.".contains(c) { c } else { '_' }).collect::<String>())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::circuit::Circuit;
    use crate::project::Template;
    use crate::schematic::{Sheet, Wire, connections, examples, from_circuit, pt};
    use std::collections::BTreeMap;

    /// Which pins are joined through all sheets, as `R1.2`, under the names that KiCad gets.
    pub(crate) fn joined(s: &Schematic) -> BTreeSet<BTreeSet<String>> {
        let mut all = Uses { s, places: vec![Vec::new(); s.sheets.len()], names: HashMap::new(), taken: BTreeSet::new() };
        all.visit(0, "/", 0);
        let mut nets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        fn walk(s: &Schematic, all: &Uses, ix: usize, path: &str, outer: &HashMap<String, String>, nets: &mut BTreeMap<String, BTreeSet<String>>) {
            let library = Library::of(s);
            let c = connections(&s.sheets[ix], &library);
            let name = |i: usize| {
                let n = &c.nets[i];
                let port = std::iter::once(&n.name).chain(&n.also).find_map(|n| outer.get(&n.to_lowercase()));
                if n.global { n.name.to_lowercase() } else { port.cloned().unwrap_or_else(|| format!("{path} {i}")) }
            };
            for p in &s.sheets[ix].parts {
                let Some(symbol) = library.get(&p.symbol) else { continue };
                let on = |i: usize| name(c.of_pin[&(p.id, i)]);
                if let Some(inner) = all.inner(p) {
                    let ports = symbol.pins.iter().enumerate().map(|(i, pin)| (word(&pin.name).to_lowercase(), on(i))).collect();
                    walk(s, all, inner, &format!("{path}/{}", sheet_id(ix, p.id)), &ports, nets);
                    continue;
                }
                // KiCad's list is for a board, where no sources go.
                for i in (0..symbol.pins.len()).filter(|_| symbol.group != "Sources") {
                    nets.entry(on(i)).or_default().insert(format!("{}.{}", all.names[&(path.to_string(), p.id)], pin_number(symbol, i)));
                }
            }
        }
        walk(s, &all, 0, "/", &HashMap::new(), &mut nets);
        nets.into_values().filter(|n| n.len() > 1).collect()
    }

    /// Every symbol in all eight ways to lie, with a name at each pin that two parts share.
    fn all_ways() -> Schematic {
        let mut s = Schematic::default();
        let library = Library::of(&s);
        let mut n = 0;
        for (row, symbol) in Library::builtin().iter().filter(|s| !s.pins.is_empty()).enumerate() {
            for way in 0..8u8 {
                n += 1;
                let p = Part { id: n, symbol: symbol.id.clone(), name: format!("{}{n}", symbol.prefix), at: pt(way as i32 * 24, row as i32 * 24), turn: way % 4, mirror: way > 3, ..Part::default() };
                let pins: Vec<Point> = p.pins(library.get(&symbol.id).unwrap()).collect();
                s.sheets[0].parts.push(p);
                for (i, at) in pins.into_iter().enumerate() {
                    n += 1;
                    s.sheets[0].labels.push(Label { id: n, text: format!("{}_{i}_{}", symbol.id, way / 2), at, ..Label::default() });
                }
            }
        }
        s
    }

    /// Sheets in sheets, supplies inside them, names in other letters, and wires that meet.
    fn nested() -> Schematic {
        let part = |id, symbol: &str, name: &str, x, y| Part { id, symbol: symbol.into(), name: name.into(), at: pt(x, y), ..Part::default() };
        let label = |id, kind, text: &str, x, y| Label { id, kind, text: text.into(), at: pt(x, y), turn: 0 };
        let mut s = Schematic::default();
        s.sheets.push(Sheet {
            parts: vec![part(20, "resistor", "R1", 0, 0), part(21, "capacitor", "Cload", 10, 0), part(22, "sheet:deep", "X9", 30, 0)],
            wires: vec![Wire { id: 23, from: pt(0, 2), to: pt(10, 2) }, Wire { id: 24, from: pt(5, 2), to: pt(5, 6) }],
            labels: vec![label(25, LabelKind::Input, "in", 0, -2), label(26, LabelKind::Power, "+5V", 10, -2), label(27, LabelKind::Output, "out", 5, 6), label(28, LabelKind::Net, "OUT", 40, 40), label(29, LabelKind::Net, "OUT", 27, 0)],
            ..Sheet::named("stage")
        });
        s.sheets.push(Sheet {
            parts: vec![part(40, "resistor", "R1", 0, 0)],
            labels: vec![label(41, LabelKind::Port, "a/b", 0, -2), label(42, LabelKind::Net, "gnd", 0, 2)],
            ..Sheet::named("deep")
        });
        let library = Library::of(&s);
        let deep = library.get("sheet:deep").unwrap().pins[0].at;
        s.sheets[1].labels[4].at = pt(30 + deep.x, deep.y);
        let pins: Vec<Point> = library.get("sheet:stage").unwrap().pins.iter().map(|p| p.at).collect();
        s.sheets[0].parts = vec![part(1, "sheet:stage", "X1", 0, 0), Part { turn: 1, mirror: true, ..part(2, "sheet:stage", "X2", 40, 0) }, part(3, "resistor", "R1", 80, 0), part(4, "vdc", "V1", 90, 0)];
        let second = |p: Point| s.sheets[0].parts[1].place(p);
        let (a, b) = (second(pins[0]), second(pins[1]));
        s.sheets[0].labels = vec![
            label(5, LabelKind::Net, "mid", pins[1].x, pins[1].y), label(6, LabelKind::Net, "Mid", a.x, a.y), label(7, LabelKind::Output, "end", b.x, b.y), label(8, LabelKind::Net, "END", 80, -2),
            label(9, LabelKind::Ground, "", 80, 2), label(10, LabelKind::Power, "+5v", 90, -2), label(11, LabelKind::Ground, "", 90, 2), label(12, LabelKind::Net, "GND", pins[0].x, pins[0].y),
        ];
        s
    }

    pub(crate) fn samples() -> Vec<(String, Schematic)> {
        let board = by_id("esp32-devkit-v1").unwrap();
        let mut all: Vec<(String, Schematic)> = examples::EXAMPLES.iter().map(|e| (e.slug.to_string(), (e.build)())).collect();
        all.extend(Template::ALL.into_iter().filter(|t| t.fits(board)).map(|t| (format!("{t:?}"), from_circuit(&Circuit::starter(t, board), board))));
        all.push(("all-ways".into(), all_ways()));
        all.push(("nested".into(), nested()));
        all
    }

    /// KiCad itself checks this in `.github/workflows/kicad.yml`, with what goes to `SOLDER_KICAD`.
    #[test]
    fn files_are_whole_and_say_who_is_who() {
        for (name, s) in samples() {
            let files = files(&s, &name);
            assert_eq!(files[0].0, format!("{name}.kicad_sch"));
            let mut ids = HashSet::new();
            for (_, text) in &files {
                let (mut depth, mut inside, mut escaped) = (0, false, false);
                for c in text.chars() {
                    match c {
                        _ if escaped => escaped = false,
                        '\\' => escaped = true,
                        '"' => inside = !inside,
                        '(' if !inside => depth += 1,
                        ')' if !inside => depth -= 1,
                        _ => {}
                    }
                    assert!(depth >= 0, "{name}");
                }
                assert!(depth == 0 && !inside, "{name}");
                for id in text.split("(uuid \"").skip(1) {
                    assert!(ids.insert(id[..36].to_string()), "{name}: {} twice", &id[..36]);
                }
            }
            if let Some(to) = std::env::var_os("SOLDER_KICAD") {
                let to = std::path::Path::new(&to).join(&name);
                std::fs::create_dir_all(&to).unwrap();
                files.iter().for_each(|(f, text)| std::fs::write(to.join(f), text).unwrap());
                std::fs::write(to.join("nets.json"), serde_json::to_string(&joined(&s)).unwrap()).unwrap();
            }
        }
    }

    #[test]
    fn an_older_export_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let first = export(&nested(), "a", dir.path()).unwrap();
        std::fs::write(&first, "mine").unwrap();
        let second = export(&nested(), "a", dir.path()).unwrap();
        assert_eq!((first, second.clone()), (dir.path().join("a-kicad/a.kicad_sch"), dir.path().join("a-kicad-2/a.kicad_sch")));
        assert_eq!(std::fs::read_to_string(dir.path().join("a-kicad/a.kicad_sch")).unwrap(), "mine");
        assert!(second.with_file_name("a-deep.kicad_sch").exists());
        assert!(export_to(&nested(), "a", second.parent().unwrap()).unwrap_err().to_string().contains("files already"));
    }

    #[test]
    fn parts_in_sheets_get_their_own_names() {
        let nets = joined(&nested());
        let with = |pin: &str| nets.iter().find(|n| n.contains(pin)).unwrap_or_else(|| panic!("{pin} in {nets:?}")).iter().cloned().collect::<Vec<_>>().join(" ");
        // The first stage is grounded at its input, and the second one gets what comes out of it.
        assert_eq!(with("Cload1.1"), "Cload1.1 Cload2.1");
        assert_eq!(with("Cload1.2"), "Cload1.2 R1.2 R2.1 R3.1");
        assert_eq!(files(&nested(), "a b").iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["a_b.kicad_sch", "a_b-stage.kicad_sch", "a_b-deep.kicad_sch"]);
    }
}
