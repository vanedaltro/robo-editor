//! The symbols: what they look like, where their pins are, what can be set, and how
//! SPICE writes them. All drawing data is in grid units around the symbol's own origin.

use super::{Imported, LabelKind, Part, Point, Schematic, pt};
use crate::spice::parse::Element;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub name: String,
    pub at: Point,
    /// Whether to write the name beside it, as on a chip.
    pub shown: bool,
}

/// Strokes and fills. Front ends choose colours and widths.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line(Vec<(f32, f32)>),
    /// Closed and filled, such as the head of an arrow.
    Fill(Vec<(f32, f32)>),
    Circle { x: f32, y: f32, r: f32 },
    /// Degrees, clockwise on the screen, from the direction to the right.
    Arc { x: f32, y: f32, r: f32, from: f32, to: f32 },
    /// Centred on its place. Always upright.
    Text { x: f32, y: f32, text: String },
}

/// Something that can be set on a part.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// `value` for [`Part::value`], otherwise the key in [`Part::params`].
    pub key: String,
    pub label: String,
    pub unit: &'static str,
    /// Used as long as the part has nothing of its own. Empty means that it stays out.
    pub default: String,
    pub kind: FieldKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Number,
    /// Free text, such as an expression or the points of a curve.
    Text,
    /// The name of a model of one of these kinds. See `models::names`.
    Model(&'static [&'static str]),
    /// What people see, and what SPICE gets.
    Choice(&'static [(&'static str, &'static str)]),
}

/// How a symbol becomes a line of SPICE.
#[derive(Clone, Debug, PartialEq)]
pub struct Spice {
    pub letter: char,
    /// Which pins, in SPICE's order. One can come twice.
    pub nodes: Vec<usize>,
    /// What follows the nets. `{key}` is a field, `[...]` is left out if its field is empty,
    /// and `{*}` stands for parameters that no other place takes.
    pub form: String,
    /// A Verilog-A module, which needs a `.model` line of its own.
    pub module: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub id: String,
    pub name: String,
    /// Where a palette lists it. Empty for those that belong to one schematic.
    pub group: &'static str,
    /// More words to find it by.
    pub words: &'static str,
    /// References start with it.
    pub prefix: String,
    pub pins: Vec<Pin>,
    pub shapes: Vec<Shape>,
    /// Left, top, right, bottom of the drawing without its pins.
    pub body: (f32, f32, f32, f32),
    pub fields: Vec<Field>,
    pub spice: Spice,
    /// Groups of pins that direct current can flow between.
    pub conducts: Vec<Vec<usize>>,
    /// Pins with a path to ground inside, such as the output of an op-amp.
    pub grounded: Vec<usize>,
}

impl Symbol {
    pub fn field(&self, key: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.key == key)
    }
    /// What a field of a part is, with the usual value where the part has none.
    pub fn get<'a>(&'a self, part: &'a Part, key: &str) -> &'a str {
        let own = if key == "value" { Some(part.value.as_str()) } else { part.params.get(key).map(String::as_str) };
        own.map(str::trim).filter(|v| !v.is_empty()).or_else(|| Some(self.field(key)?.default.as_str())).unwrap_or("")
    }
    /// The short text beside the part, such as `1k` or `5 V, 1kHz`.
    pub fn caption(&self, part: &Part) -> String {
        let of = |key: &str| self.get(part, key).to_string();
        match self.id.as_str() {
            "vsine" | "isine" => format!("{} {}Hz", of("value"), of("freq")),
            "vpulse" | "ipulse" => format!("{} to {}", of("low"), of("value")),
            "vpwl" | "ipwl" => "PWL".into(),
            "vac" | "iac" => format!("AC {}", of("value")),
            "potentiometer" => format!("{} at {}", of("value"), of("pos")),
            "ammeter" => String::new(),
            "f" | "h" => format!("{} × {}", of("value"), of("source")),
            _ if self.field("value").is_some() => of("value"),
            _ if self.id.starts_with(BUSES) => self.id[BUSES.len()..].into(),
            _ if self.id.contains(':') => self.name.clone(),
            _ => String::new(),
        }
    }
    /// How far it reaches with its pins, turned as the part is: left, top, right, bottom.
    pub fn extent(&self, part: &Part) -> (f32, f32, f32, f32) {
        let (l, t, r, b) = self.body;
        let corners = [(l, t), (r, b)].into_iter().chain(self.pins.iter().map(|p| (p.at.x as f32, p.at.y as f32)));
        around(corners.map(|(x, y)| part.turned(x, y)), part.at)
    }
    /// The same for the body alone.
    pub fn turned_body(&self, part: &Part) -> (f32, f32, f32, f32) {
        let (l, t, r, b) = self.body;
        around([(l, t), (r, b)].into_iter().map(|(x, y)| part.turned(x, y)), part.at)
    }
}

fn around(points: impl Iterator<Item = (f32, f32)>, at: Point) -> (f32, f32, f32, f32) {
    let start = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let (l, t, r, b) = points.fold(start, |(l, t, r, b), (x, y)| (l.min(x), t.min(y), r.max(x), b.max(y)));
    let (x, y) = (at.x as f32, at.y as f32);
    (l + x, t + y, r + x, b + y)
}

/// All symbols that a schematic can use: Solder's own, its sheets and what it imported.
/// Make a new one when sheets, ports or imported symbols changed.
#[derive(Clone, Debug, Default)]
pub struct Library {
    own: HashMap<String, Symbol>,
}

static BUILTIN: LazyLock<(Vec<Symbol>, HashMap<String, usize>)> = LazyLock::new(|| {
    let all = builtin();
    let by_id = all.iter().enumerate().map(|(i, s)| (s.id.clone(), i)).collect();
    (all, by_id)
});

impl Library {
    pub fn of(schematic: &Schematic) -> Self {
        let sheets = schematic.sheets.iter().skip(1).map(|s| {
            let ports = s.ports();
            let side = |right: bool| ports.iter().filter(|p| (p.1 == LabelKind::Output) == right).map(|p| p.0.to_string()).collect::<Vec<_>>();
            chip(&format!("sheet:{}", s.name), &s.name, &side(false), &side(true), &ports.iter().map(|p| p.0.to_string()).collect::<Vec<_>>())
        });
        let imported = schematic.symbols.iter().flat_map(|i| std::iter::once(imported(i)).chain(with_buses(i)));
        Self { own: sheets.chain(imported).map(|s| (s.id.to_lowercase(), s)).collect() }
    }
    pub fn get(&self, id: &str) -> Option<&Symbol> {
        BUILTIN.1.get(id).map(|i| &BUILTIN.0[*i]).or_else(|| self.own.get(id).or_else(|| self.own.get(&id.to_lowercase())))
    }
    /// Solder's own symbols in the order of a palette. Each `group` is in one piece.
    pub fn builtin() -> &'static [Symbol] {
        &BUILTIN.0
    }
    /// Those of this schematic.
    pub fn own(&self) -> Vec<&Symbol> {
        let mut all: Vec<_> = self.own.values().collect();
        // A module with buses comes after the same one without.
        all.sort_by_key(|s| s.id.strip_prefix(BUSES).map_or((s.id.clone(), false), |name| (format!("va:{name}"), true)));
        all
    }
    /// Symbols whose name, reference letter or words match, best first. For a palette with typing.
    pub fn search(&self, text: &str) -> Vec<&Symbol> {
        let text = text.trim().to_lowercase();
        let mut found: Vec<(u8, &Symbol)> = BUILTIN
            .0
            .iter()
            .chain(self.own())
            .filter_map(|s| {
                let name = s.name.to_lowercase();
                let rank = if s.prefix.eq_ignore_ascii_case(&text) || name == text { 0 } else if name.starts_with(&text) { 1 } else if name.contains(&text) { 2 } else if s.words.contains(&text) || s.id.to_lowercase().contains(&text) { 3 } else { return None };
                Some((rank, s))
            })
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, s)| s).collect()
    }
}

/// What [`Part::symbol`] starts with for a module whose vectors are buses. Otherwise it is `va:`.
pub const BUSES: &str = "bus:";
/// The field that chooses between them. No parameter of a module can be called that.
pub const VECTORS: &str = "[:]";
const EACH_BIT: &str = "one for each bit";
const EACH_VECTOR: &str = "one thick wire";

/// The symbol for a choice of [`VECTORS`].
pub(crate) fn drawn_as(symbol: &str, choice: &str) -> Option<String> {
    let (_, name) = symbol.split_once(':').filter(|_| !choice.is_empty())?;
    Some(format!("{}{name}", if choice.eq_ignore_ascii_case(EACH_VECTOR) { BUSES } else { "va:" }))
}

/// A module with one pin for each vector, if it has any.
fn with_buses(i: &Imported) -> Option<Symbol> {
    let pins = i.module.then(|| grouped(&i.pins)).filter(|p| p.len() < i.pins.len())?;
    let mut s = imported(&Imported { pins, places: Vec::new(), body: None, ..i.clone() });
    s.id = format!("{BUSES}{}", i.name);
    s.name = format!("{} with buses", i.name);
    s.words = "bus vector";
    Some(s)
}

/// `q[1] q[0] clk` as `q[1:0] clk`.
fn grouped(pins: &[String]) -> Vec<String> {
    let bit = |p: &str| -> Option<(String, i32)> {
        let (base, n) = p.strip_suffix(']')?.split_once('[')?;
        Some((base.into(), n.parse().ok()?))
    };
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while at < pins.len() {
        let mut n = 1;
        if let Some((base, first)) = bit(&pins[at]) {
            let next = |n: usize| pins.get(at + n).and_then(|p| bit(p)).filter(|b| b.0 == base).map(|b| b.1);
            if let Some(step) = next(1).map(|b| b - first).filter(|s| s.abs() == 1) {
                while next(n) == Some(first + step * n as i32) {
                    n += 1;
                }
                out.push(format!("{base}[{first}:{}]", first + step * (n as i32 - 1)));
                at += n;
                continue;
            }
        }
        out.push(pins[at].clone());
        at += n;
    }
    out
}

fn imported(i: &Imported) -> Symbol {
    let half = i.pins.len().div_ceil(2);
    let mut s = chip(&i.id(), &i.name, &i.pins[..half], &i.pins[half..], &i.pins);
    if let Some([l, t, r, b]) = i.body.filter(|_| i.places.len() == i.pins.len()) {
        // A line of pins has a box all the same.
        let (l, r) = if r - l < 1 { (l as f32 - 0.5, r as f32 + 0.5) } else { (l as f32, r as f32) };
        let (t, b) = if b - t < 1 { (t as f32 - 0.5, b as f32 + 0.5) } else { (t as f32, b as f32) };
        // Names stand inside. Beside pins on one side only there is always room for them.
        let long = i.pins.iter().map(|p| p.chars().count()).max().unwrap_or(0) as f32 / 2. + 0.5;
        let (to_left, to_right) = (i.places.iter().any(|p| (p.x as f32) < l), i.places.iter().any(|p| p.x as f32 > r));
        let (l, r) = if to_left && !to_right { (l, r.max(l + long)) } else if to_right && !to_left { (l.min(r - long), r) } else { (l, r) };
        s.body = (l, t, r, b);
        s.shapes = vec![line(&[(l, t), (r, t), (r, b), (l, b), (l, t)])];
        for (pin, at) in s.pins.iter_mut().zip(&i.places) {
            pin.at = *at;
            let (x, y) = (at.x as f32, at.y as f32);
            let edge = (x.clamp(l.min(r), r), y.clamp(t.min(b), b));
            if edge != (x, y) {
                s.shapes.push(line(&[(x, y), edge]));
            }
        }
    }
    s.fields = i.params.iter().map(|(k, v)| Field { key: k.clone(), label: k.clone(), unit: "", default: String::new(), kind: FieldKind::Text }.hint(v)).collect();
    let buses = i.pins.iter().any(|p| p.contains(':'));
    if i.module && (buses || grouped(&i.pins).len() < i.pins.len()) {
        let kind = FieldKind::Choice(&[(EACH_BIT, EACH_BIT), (EACH_VECTOR, EACH_VECTOR)]);
        s.fields.push(Field { key: VECTORS.into(), label: "Pins of a vector".into(), unit: "", default: if buses { EACH_VECTOR } else { EACH_BIT }.into(), kind });
    }
    if i.module {
        s.prefix = "N".into();
        s.spice = Spice { letter: 'N', nodes: (0..i.pins.len()).collect(), form: String::new(), module: Some(i.name.clone()) };
    }
    s
}

impl Field {
    /// The usual value is only known to the file, so it goes into the label.
    fn hint(mut self, usual: &str) -> Self {
        if !usual.is_empty() {
            self.label = format!("{} (usually {usual})", self.label);
        }
        self
    }
}

/// A box with pins on both sides, for a subcircuit. `order` has all names as SPICE wants them.
fn chip(id: &str, name: &str, left: &[String], right: &[String], order: &[String]) -> Symbol {
    let longest = |side: &[String]| side.iter().map(|n| n.chars().count()).max().unwrap_or(0) as i32;
    // A letter is about half a grid unit wide.
    // The names of buses are long enough to meet in the middle.
    let between = if order.iter().any(|n| n.contains(':')) { 8 } else { 3 };
    let half = ((longest(left) + longest(right) + between) / 4).max(name.chars().count() as i32 / 4 + 1).max(2);
    let rows = left.len().max(right.len()).max(1) as i32;
    let top = -(rows - 1);
    let place = |n: &String| {
        let l = left.iter().position(|x| x == n);
        let y = l.or_else(|| right.iter().position(|x| x == n)).unwrap_or(0) as i32 * 2 + top;
        pt(if l.is_some() { -half - 1 } else { half + 1 }, y)
    };
    let pins: Vec<Pin> = order.iter().map(|n| Pin { name: n.clone(), at: place(n), shown: true }).collect();
    let (w, t, b) = (half as f32, top as f32 - 1.5, top as f32 + 2. * (rows - 1) as f32 + 1.);
    let mut shapes = vec![Shape::Line(vec![(-w, t), (w, t), (w, b), (-w, b), (-w, t)])];
    shapes.extend(pins.iter().map(|p| {
        let (x, y) = (p.at.x as f32, p.at.y as f32);
        Shape::Line(vec![(x, y), (w * x.signum(), y)])
    }));
    let n = pins.len();
    Symbol {
        id: id.into(),
        name: name.into(),
        group: "",
        words: "",
        prefix: "X".into(),
        pins,
        shapes,
        body: (-w, t, w, b),
        fields: Vec::new(),
        spice: Spice { letter: 'X', nodes: (0..n).collect(), form: format!("{} {{*}}", super::nets::word(name)), module: None },
        conducts: vec![(0..n).collect()],
        grounded: Vec::new(),
    }
}

/// The value and parameters of an element of SPICE for a symbol with this form.
/// None if something does not fit into it.
pub(crate) fn read_form(symbol: &Symbol, element: &Element) -> Option<(String, std::collections::BTreeMap<String, String>)> {
    use crate::spice::parse::tokens;
    let mut value = String::new();
    let mut params = std::collections::BTreeMap::new();
    let mut left = element.params.clone();
    let form = symbol.spice.form.replace("{*}", "").replace(['[', ']'], " ");
    let words = tokens(&form);
    // SPICE has the value after the names of other parts, but before a model.
    let mut plain = element.others.clone();
    let at = if "KFHW".contains(element.letter()) { plain.len() } else { 0 };
    plain.insert(at, element.value.clone());
    let mut positional = plain.into_iter().filter(|v| !v.is_empty());
    let mut set = |key: &str, v: String| {
        let field = symbol.field(key);
        let v = match field.map(|f| &f.kind) {
            Some(FieldKind::Choice(c)) => c.iter().find(|(_, s)| s.eq_ignore_ascii_case(&v)).map_or(v, |(shown, _)| shown.to_string()),
            _ => v,
        };
        if key == "value" {
            value = v;
        } else if field.is_none_or(|f| f.default != v) {
            params.insert(key.to_string(), v);
        }
    };
    let mut i = 0;
    while let Some(w) = words.get(i) {
        let key = |t: &str| t.strip_prefix('{').and_then(|t| t.strip_suffix('}')).map(String::from);
        if w.names {
            let v = words.get(i + 1)?;
            if let Some(at) = left.iter().position(|(n, _)| n.eq_ignore_ascii_case(w.text)) {
                let (_, given) = left.remove(at);
                match key(v.text) {
                    Some(k) => set(&k, given),
                    None if v.text.eq_ignore_ascii_case(&given) => {}
                    None => return None,
                }
            }
            i += 2;
            continue;
        }
        if let Some(k) = key(w.text) {
            if let Some(v) = positional.next() {
                set(&k, v);
            } else if let Some(at) = left.iter().position(|(n, _)| n.eq_ignore_ascii_case(&k)) {
                set(&k, left.remove(at).1);
            } else if k == "value" {
                return None;
            }
        } else if !positional.next()?.eq_ignore_ascii_case(w.text) {
            return None;
        }
        i += 1;
    }
    if positional.next().is_some() {
        return None;
    }
    if !left.is_empty() && !symbol.spice.form.contains("{*}") {
        return None;
    }
    params.extend(left);
    Some((value, params))
}

// ---- The built-in symbols ----

fn line(points: &[(f32, f32)]) -> Shape {
    Shape::Line(points.to_vec())
}
fn fill(points: &[(f32, f32)]) -> Shape {
    Shape::Fill(points.to_vec())
}
fn circle(x: f32, y: f32, r: f32) -> Shape {
    Shape::Circle { x, y, r }
}
fn text(x: f32, y: f32, text: &str) -> Shape {
    Shape::Text { x, y, text: text.into() }
}
fn field(key: &str, label: &str, unit: &'static str, default: &str) -> Field {
    Field { key: key.into(), label: label.into(), unit, default: default.into(), kind: FieldKind::Number }
}
fn words(key: &str, label: &str, default: &str) -> Field {
    Field { kind: FieldKind::Text, ..field(key, label, "", default) }
}
fn model(kinds: &'static [&'static str], default: &str) -> Field {
    Field { kind: FieldKind::Model(kinds), ..field("value", "Model", "", default) }
}

const TWO: &[(&str, i32, i32)] = &[("1", 0, -2), ("2", 0, 2)];
const PLUS_MINUS: &[(&str, i32, i32)] = &[("+", 0, -2), ("-", 0, 2)];
const DIODE: &[(&str, i32, i32)] = &[("A", 0, -2), ("K", 0, 2)];
const CONTROLLED: &[(&str, i32, i32)] = &[("+", 0, -2), ("-", 0, 2), ("C+", -2, -1), ("C-", -2, 1)];
const AMP: &[(&str, i32, i32)] = &[("+", -3, 1), ("-", -3, -1), ("V+", 0, -2), ("V-", 0, 2), ("OUT", 3, 0)];

struct Maker {
    all: Vec<Symbol>,
    group: &'static str,
}

impl Maker {
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, id: &str, name: &str, prefix: &str, words: &'static str, pins: &[(&str, i32, i32)], letter: char, nodes: &[usize], form: &str, body: (f32, f32, f32, f32), shapes: Vec<Shape>, fields: Vec<Field>, conducts: &[&[usize]]) {
        self.all.push(Symbol {
            id: id.into(),
            name: name.into(),
            group: self.group,
            words,
            prefix: prefix.into(),
            pins: pins.iter().map(|(n, x, y)| Pin { name: n.to_string(), at: pt(*x, *y), shown: false }).collect(),
            shapes,
            body,
            fields,
            spice: Spice { letter, nodes: nodes.to_vec(), form: form.into(), module: None },
            conducts: conducts.iter().map(|g| g.to_vec()).collect(),
            grounded: match id {
                // See their models: large resistors at the inputs, and an output from ground.
                "opamp" | "comparator" => vec![0, 1, 4],
                "opamp3" => vec![0, 1, 2],
                _ => Vec::new(),
            },
        });
    }
}

fn zigzag() -> Shape {
    line(&[(0., -2.), (0., -1.2), (0.5, -1.), (-0.5, -0.6), (0.5, -0.2), (-0.5, 0.2), (0.5, 0.6), (-0.5, 1.), (0., 1.2), (0., 2.)])
}
fn coil(x: f32, side: f32) -> Vec<Shape> {
    let (from, to) = if side > 0. { (-90., 90.) } else { (90., 270.) };
    (0..4).map(|i| Shape::Arc { x, y: -0.9 + 0.6 * i as f32, r: 0.3, from, to }).collect()
}
fn arrow(from: (f32, f32), to: (f32, f32)) -> Vec<Shape> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let n = dx.hypot(dy);
    let (dx, dy) = (dx / n * 0.45, dy / n * 0.45);
    let back = (to.0 - dx, to.1 - dy);
    vec![line(&[from, back]), fill(&[to, (back.0 - dy * 0.45, back.1 + dx * 0.45), (back.0 + dy * 0.45, back.1 - dx * 0.45)])]
}
fn join(parts: impl IntoIterator<Item = Vec<Shape>>) -> Vec<Shape> {
    parts.into_iter().flatten().collect()
}
fn diode(bar: &[(f32, f32)]) -> Vec<Shape> {
    vec![line(&[(0., -2.), (0., -0.6)]), line(&[(-0.7, -0.6), (0.7, -0.6), (0., 0.6), (-0.7, -0.6)]), line(bar), line(&[(0., 0.6), (0., 2.)])]
}
/// The leads and circle of a source.
fn round() -> Vec<Shape> {
    vec![line(&[(0., -2.), (0., -1.)]), circle(0., 0., 1.), line(&[(0., 1.), (0., 2.)])]
}
fn diamond() -> Vec<Shape> {
    vec![line(&[(0., -2.), (0., -1.1)]), line(&[(0., -1.1), (1.1, 0.), (0., 1.1), (-1.1, 0.), (0., -1.1)]), line(&[(0., 1.1), (0., 2.)])]
}
fn signs() -> Vec<Shape> {
    vec![line(&[(-0.2, -0.5), (0.2, -0.5)]), line(&[(0., -0.7), (0., -0.3)]), line(&[(-0.2, 0.5), (0.2, 0.5)])]
}
fn sense() -> Vec<Shape> {
    vec![line(&[(-2., -1.), (-1.5, -1.)]), line(&[(-2., 1.), (-1.5, 1.)]), text(-1.6, -0.6, "+"), text(-1.6, 0.6, "-")]
}
fn triangle() -> Vec<Shape> {
    vec![
        line(&[(-2., -2.), (2., 0.), (-2., 2.), (-2., -2.)]),
        line(&[(-3., -1.), (-2., -1.)]),
        line(&[(-3., 1.), (-2., 1.)]),
        line(&[(2., 0.), (3., 0.)]),
        line(&[(-1.75, -1.), (-1.35, -1.)]),
        line(&[(-1.75, 1.), (-1.35, 1.)]),
        line(&[(-1.55, 0.8), (-1.55, 1.2)]),
    ]
}
fn supplies() -> Vec<Shape> {
    vec![line(&[(0., -2.), (0., -1.)]), line(&[(0., 1.), (0., 2.)])]
}
/// The leads from the channel at x = -0.2 to the pins at (1, -2) and (1, 2).
fn channel() -> Vec<Shape> {
    vec![line(&[(-0.2, -0.8), (1., -0.8), (1., -2.)]), line(&[(-0.2, 0.8), (1., 0.8), (1., 2.)])]
}
fn mosfet(n: bool, bulk: bool) -> Vec<Shape> {
    let mut s = channel();
    s.extend([line(&[(-0.2, -1.1), (-0.2, -0.5)]), line(&[(-0.2, -0.3), (-0.2, 0.3)]), line(&[(-0.2, 0.5), (-0.2, 1.1)]), line(&[(-0.55, -0.9), (-0.55, 0.9)]), line(&[(-2., 0.), (-0.55, 0.)])]);
    let end = if bulk { 2. } else { 1. };
    s.extend(if n { arrow((end, 0.), (-0.2, 0.)) } else { arrow((-0.2, 0.), (0.8, 0.)) });
    if bulk && !n {
        s.push(line(&[(0.5, 0.), (2., 0.)]));
    }
    if !bulk {
        // The source is below for N and above for P.
        s.extend([line(&[(0.5, 0.), (1., 0.)]), line(&[(1., 0.), (1., if n { 0.8 } else { -0.8 })])]);
    }
    s
}

fn builtin() -> Vec<Symbol> {
    let mut m = Maker { all: Vec::new(), group: "Basics" };
    let slim = (-0.6, -1.2, 0.6, 1.2);
    let disc = (-1., -1., 1., 1.);
    let both: &[&[usize]] = &[&[0, 1]];
    m.add("resistor", "Resistor", "R", "ohm widerstand resistance", TWO, 'R', &[0, 1], "{value} {*}", slim, vec![zigzag()], vec![field("value", "Resistance", "Ω", "1k")], both);
    m.add("capacitor", "Capacitor", "C", "farad condenser", TWO, 'C', &[0, 1], "{value} [IC={ic}] {*}", (-0.8, -0.4, 0.8, 0.4),
        vec![line(&[(0., -2.), (0., -0.25)]), line(&[(-0.8, -0.25), (0.8, -0.25)]), line(&[(-0.8, 0.25), (0.8, 0.25)]), line(&[(0., 0.25), (0., 2.)])],
        vec![field("value", "Capacitance", "F", "100n"), field("ic", "Voltage at the start", "V", "")], &[]);
    m.add("polarized", "Electrolytic capacitor", "C", "polarised farad elco", PLUS_MINUS, 'C', &[0, 1], "{value} [IC={ic}] {*}", (-0.8, -0.6, 0.8, 0.5),
        vec![line(&[(0., -2.), (0., -0.25)]), line(&[(-0.8, -0.25), (0.8, -0.25)]), Shape::Arc { x: 0., y: 1.35, r: 1.1, from: 227., to: 313. }, line(&[(0., 0.25), (0., 2.)]), text(-0.55, -0.7, "+")],
        vec![field("value", "Capacitance", "F", "10u"), field("ic", "Voltage at the start", "V", "")], &[]);
    m.add("inductor", "Inductor", "L", "coil henry", TWO, 'L', &[0, 1], "{value} [IC={ic}] {*}", (-0.2, -1.2, 0.5, 1.2),
        join([vec![line(&[(0., -2.), (0., -1.2)]), line(&[(0., 1.2), (0., 2.)])], coil(0., 1.)]), vec![field("value", "Inductance", "H", "10u"), field("ic", "Current at the start", "A", "")], both);
    m.add("coupling", "Coupled inductors", "K", "transformer mutual magnetic", &[], 'K', &[], "{l1} {l2} {value}", (-1.5, -0.6, 1.5, 0.6),
        vec![line(&[(-1.5, -0.6), (1.5, -0.6), (1.5, 0.6), (-1.5, 0.6), (-1.5, -0.6)]), text(0., 0., "K")],
        vec![field("value", "Coupling, 0 to 1", "", "0.99"), words("l1", "First inductor", "L1"), words("l2", "Second inductor", "L2")], &[]);
    m.add("transformer", "Transformer", "T", "coupled coils mains", &[("1", -2, -2), ("2", -2, 2), ("3", 2, -2), ("4", 2, 2)], 'X', &[0, 1, 2, 3], "TRANSFORMER [ratio={value}] [lp={lp}] [k={k}]", (-1., -1.4, 1., 1.4),
        join([vec![line(&[(-2., -2.), (-0.7, -2.), (-0.7, -1.2)]), line(&[(-0.7, 1.2), (-0.7, 2.), (-2., 2.)]), line(&[(2., -2.), (0.7, -2.), (0.7, -1.2)]), line(&[(0.7, 1.2), (0.7, 2.), (2., 2.)]),
            line(&[(-0.12, -1.2), (-0.12, 1.2)]), line(&[(0.12, -1.2), (0.12, 1.2)]), circle(-1.1, -1.4, 0.08), circle(1.1, -1.4, 0.08)], coil(-0.7, 1.), coil(0.7, -1.)]),
        vec![field("value", "Turns, first to second coil", "", "1"), field("lp", "Inductance of the first coil", "H", "10m"), field("k", "Coupling, 0 to 1", "", "0.999")], &[&[0, 1], &[2, 3]]);
    m.add("potentiometer", "Potentiometer", "RV", "trimmer variable resistor pot", &[("1", 0, -2), ("W", 2, 0), ("2", 0, 2)], 'X', &[0, 1, 2], "POT [r={value}] [pos={pos}]", (-0.6, -1.2, 1., 1.2),
        join([vec![zigzag()], arrow((2., 0.), (0.5, 0.))]), vec![field("value", "Resistance", "Ω", "10k"), field("pos", "Position from pin 2, 0 to 1", "", "0.5")], &[&[0, 1, 2]]);
    m.add("switch", "Switch", "SW", "button key contact", TWO, 'R', &[0, 1], "{value}", (-0.3, -1., 0.9, 1.),
        vec![line(&[(0., -2.), (0., -0.9)]), circle(0., -0.8, 0.1), circle(0., 0.8, 0.1), line(&[(0., 0.9), (0., 2.)]), line(&[(0.05, 0.72), (0.8, -0.7)])],
        vec![Field { kind: FieldKind::Choice(&[("open", "1g"), ("closed", "1m")]), ..field("value", "Position", "", "open") }], both);
    m.add("vswitch", "Switch controlled by a voltage", "S", "relay analog", &[("1", 0, -2), ("2", 0, 2), ("C+", -2, -1), ("C-", -2, 1)], 'S', &[0, 1, 2, 3], "{value}", (-1.5, -1.2, 0.9, 1.2),
        join([vec![line(&[(0., -2.), (0., -0.9)]), circle(0., -0.8, 0.1), circle(0., 0.8, 0.1), line(&[(0., 0.9), (0., 2.)]), line(&[(0.05, 0.72), (0.8, -0.7)])], sense()]), vec![model(&["sw"], "SWITCH")], both);

    m.group = "Sources";
    let ac = || field("ac", "Size for a frequency response", "V", "");
    for (v, letter, unit, kind, name) in [(true, 'V', "V", "v", "Voltage"), (false, 'I', "A", "i", "Current")] {
        let mark = || if v { signs() } else { arrow((0., -0.6), (0., 0.6)) };
        let prefix = letter.to_string();
        // Nothing flows through a current source by itself.
        let flows = if v { both } else { &[] };
        let mut add = |id: &str, label: &str, words: &'static str, form: &str, shapes: Vec<Shape>, fields: Vec<Field>| {
            m.add(&format!("{kind}{id}"), &format!("{name} source{label}"), &prefix, words, PLUS_MINUS, letter, &[0, 1], form, disc, join([round(), shapes]), fields, flows);
        };
        add("dc", "", "supply battery direct", "DC {value} [AC {ac}]", mark(), vec![field("value", name, unit, if v { "5" } else { "1m" }), ac()]);
        let wave = vec![Shape::Arc { x: -0.3, y: 0., r: 0.3, from: 180., to: 360. }, Shape::Arc { x: 0.3, y: 0., r: 0.3, from: 0., to: 180. }];
        add("sine", ", sine", "alternating generator wave", "[DC {dc}] [AC {ac}] SIN({offset} {value} {freq} {delay} {damping})", wave, vec![
            field("value", "Amplitude", unit, "1"), field("freq", "Frequency", "Hz", "1k"), field("offset", "Offset", unit, "0"), field("delay", "Delay", "s", "0"), field("damping", "Damping", "1/s", "0"), ac(), field("dc", "Value at rest", unit, "")]);
        add("pulse", ", pulse", "square clock pwm digital rectangle", "[DC {dc}] [AC {ac}] PULSE({low} {value} {delay} {rise} {fall} {width} {period})",
            vec![line(&[(-0.6, 0.35), (-0.3, 0.35), (-0.3, -0.35), (0.2, -0.35), (0.2, 0.35), (0.6, 0.35)])], vec![
            field("value", "High level", unit, "5"), field("low", "Low level", unit, "0"), field("width", "Time at the high level", "s", "0.5m"), field("period", "Period", "s", "1m"), field("rise", "Rise time", "s", "10n"),
            field("fall", "Fall time", "s", "10n"), field("delay", "Delay", "s", "0"), ac(), field("dc", "Value at rest", unit, "")]);
        add("pwl", ", points", "piecewise linear arbitrary curve", "[DC {dc}] [AC {ac}] PWL({value})", vec![line(&[(-0.6, 0.4), (-0.3, -0.2), (0.1, 0.1), (0.6, -0.4)])],
            vec![Field { kind: FieldKind::Text, ..field("value", "Times and values", "", "0 0 1m 1") }, ac(), field("dc", "Value at rest", unit, "")]);
        add("ac", ", frequency response", "ac bode small signal", "DC {dc} AC {value} {phase}", vec![text(0., 0., "AC")], vec![field("value", "Size", unit, "1"), field("phase", "Phase", "°", "0"), field("dc", "Value at rest", unit, "0")]);
    }
    let mut add = |id: &str, name: &str, words: &'static str, letter: char, form: &str, shapes: Vec<Shape>, value: Field| {
        m.add(id, name, "B", words, PLUS_MINUS, letter, &[0, 1], form, (-1.1, -1.1, 1.1, 1.1), join([diamond(), shapes]), vec![value], if id == "bv" { both } else { &[] });
    };
    add("bv", "Voltage from an expression", "behavioural arbitrary function math", 'B', "V={value}", signs(), words("value", "Expression, such as v(in)*2", "0"));
    add("bi", "Current from an expression", "behavioural arbitrary function math", 'B', "I={value}", arrow((0., -0.6), (0., 0.6)), words("value", "Expression, such as v(in)/1k", "0"));
    for (id, letter, name, unit, value, volts) in [("e", 'E', "Voltage controlled by a voltage", "V/V", "1", true), ("g", 'G', "Current controlled by a voltage", "A/V", "1m", false)] {
        let mark = if volts { signs() } else { arrow((0., -0.6), (0., 0.6)) };
        m.add(id, name, &letter.to_string(), "dependent source gain vcvs vccs amplifier", CONTROLLED, letter, &[0, 1, 2, 3], "{value}", (-1.5, -1.2, 1.1, 1.2), join([diamond(), mark, sense()]), vec![field("value", "Gain", unit, value)], if volts { both } else { &[] });
    }
    for (id, letter, name, unit, value, volts) in [("f", 'F', "Current controlled by a current", "A/A", "1", false), ("h", 'H', "Voltage controlled by a current", "V/A", "1k", true)] {
        let mark = if volts { signs() } else { arrow((0., -0.6), (0., 0.6)) };
        m.add(id, name, &letter.to_string(), "dependent source gain cccs ccvs", PLUS_MINUS, letter, &[0, 1], "{source} {value}", (-1.1, -1.1, 1.1, 1.1), join([diamond(), mark]),
            vec![field("value", "Gain", unit, value), words("source", "Voltage source that measures the current", "V1")], if volts { both } else { &[] });
    }
    m.add("ammeter", "Current meter", "V", "probe measure amperes", PLUS_MINUS, 'V', &[0, 1], "0", disc, join([round(), vec![text(0., 0., "A")]]), Vec::new(), both);

    m.group = "Semiconductors";
    let wide = (-0.7, -0.7, 0.7, 0.7);
    m.add("diode", "Diode", "D", "rectifier 1n4148 1n4007", DIODE, 'D', &[0, 1], "{value} {*}", wide, diode(&[(-0.7, 0.6), (0.7, 0.6)]), vec![model(&["d"], "DIODE")], both);
    m.add("schottky", "Schottky diode", "D", "rectifier 1n5819", DIODE, 'D', &[0, 1], "{value} {*}", wide, diode(&[(-0.45, 0.4), (-0.7, 0.4), (-0.7, 0.6), (0.7, 0.6), (0.7, 0.8), (0.45, 0.8)]), vec![model(&["d"], "SCHOTTKY")], both);
    m.add("zener", "Zener diode", "D", "reference breakdown", DIODE, 'D', &[0, 1], "{value} {*}", wide, diode(&[(-0.9, 0.85), (-0.7, 0.6), (0.7, 0.6), (0.9, 0.35)]), vec![model(&["zener"], "Z5V1")], both);
    m.add("led", "LED", "D", "light emitting diode lamp", DIODE, 'D', &[0, 1], "{value} {*}", (-0.7, -0.7, 1.5, 0.7),
        join([diode(&[(-0.7, 0.6), (0.7, 0.6)]), arrow((0.7, -0.1), (1.4, -0.6)), arrow((0.6, 0.4), (1.3, -0.1))]), vec![model(&["led"], "LED_RED")], both);
    let three = (-0.6, -1.1, 1.1, 1.1);
    let bipolar = |lead: Vec<Shape>| join([vec![line(&[(-2., 0.), (-0.2, 0.)]), line(&[(-0.2, -0.9), (-0.2, 0.9)]), circle(0.3, 0., 1.3)], lead]);
    let mut npn = arrow((-0.2, 0.4), (1., 1.2));
    npn.extend([line(&[(-0.2, -0.4), (1., -1.2), (1., -2.)]), line(&[(1., 1.2), (1., 2.)])]);
    let mut pnp = arrow((1., -1.2), (-0.2, -0.4));
    pnp.extend([line(&[(-0.2, 0.4), (1., 1.2), (1., 2.)]), line(&[(1., -1.2), (1., -2.)])]);
    let ball = (-1., -1.3, 1.6, 1.3);
    let all: &[&[usize]] = &[&[0, 1, 2]];
    m.add("npn", "NPN transistor", "Q", "bipolar bjt 2n3904 bc547", &[("C", 1, -2), ("B", -2, 0), ("E", 1, 2)], 'Q', &[0, 1, 2], "{value} [{area}] {*}", ball, bipolar(npn), vec![model(&["npn"], "NPN"), field("area", "Size factor", "", "")], all);
    m.add("pnp", "PNP transistor", "Q", "bipolar bjt 2n3906 bc557", &[("C", 1, 2), ("B", -2, 0), ("E", 1, -2)], 'Q', &[0, 1, 2], "{value} [{area}] {*}", ball, bipolar(pnp), vec![model(&["pnp"], "PNP"), field("area", "Size factor", "", "")], all);
    let size = |w: &str, l: &str| vec![field("w", "Width", "m", w), field("l", "Length", "m", l)];
    // The gate carries no direct current.
    let ends: &[&[usize]] = &[&[0, 2]];
    const D_G_S: &[(&str, i32, i32)] = &[("D", 1, -2), ("G", -2, 0), ("S", 1, 2)];
    const D_G_S_UP: &[(&str, i32, i32)] = &[("D", 1, 2), ("G", -2, 0), ("S", 1, -2)];
    const D_G_S_B: &[(&str, i32, i32)] = &[("D", 1, -2), ("G", -2, 0), ("S", 1, 2), ("B", 2, 0)];
    const D_G_S_B_UP: &[(&str, i32, i32)] = &[("D", 1, 2), ("G", -2, 0), ("S", 1, -2), ("B", 2, 0)];
    let form = "{value} [W={w}] [L={l}] {*}";
    m.add("nmos", "N-channel MOSFET", "M", "power fet transistor irlz44n 2n7002", D_G_S, 'M', &[0, 1, 2, 2], form, three, mosfet(true, false), join2(model(&["nmos"], "NFET"), size("", "")), ends);
    m.add("pmos", "P-channel MOSFET", "M", "power fet transistor", D_G_S_UP, 'M', &[0, 1, 2, 2], form, three, mosfet(false, false), join2(model(&["pmos"], "PFET"), size("", "")), ends);
    let ends_bulk: &[&[usize]] = &[&[0, 2, 3]];
    m.add("nmos4", "NMOS with bulk", "M", "chip transistor body", D_G_S_B, 'M', &[0, 1, 2, 3], form, three, mosfet(true, true), join2(model(&["nmos"], "NMOS"), size("10u", "1u")), ends_bulk);
    m.add("pmos4", "PMOS with bulk", "M", "chip transistor body", D_G_S_B_UP, 'M', &[0, 1, 2, 3], form, three, mosfet(false, true), join2(model(&["pmos"], "PMOS"), size("20u", "1u")), ends_bulk);
    let mut njf = channel();
    njf.push(line(&[(-0.2, -1.1), (-0.2, 1.1)]));
    let mut pjf = njf.clone();
    njf.extend(arrow((-2., 0.), (-0.2, 0.)));
    pjf.extend(arrow((-0.2, 0.), (-0.8, 0.)));
    pjf.push(line(&[(-2., 0.), (-0.8, 0.)]));
    m.add("njf", "N-channel JFET", "J", "transistor junction", D_G_S, 'J', &[0, 1, 2], "{value} [{area}] {*}", three, njf, vec![model(&["njf"], "NJF"), field("area", "Size factor", "", "")], all);
    m.add("pjf", "P-channel JFET", "J", "transistor junction", D_G_S_UP, 'J', &[0, 1, 2], "{value} [{area}] {*}", three, pjf, vec![model(&["pjf"], "PJF"), field("area", "Size factor", "", "")], all);

    m.group = "Chips";
    let tri = (-2., -2., 2., 2.);
    m.add("opamp", "Op-amp", "U", "operational amplifier lm358 tl072", AMP, 'X', &[0, 1, 2, 3, 4], "OPAMP [gain={gain}] [gbw={gbw}] [slew={slew}] [rout={rout}] [top={top}] [low={low}]", tri, join([triangle(), supplies()]), vec![
        field("gain", "Gain without feedback", "", "100k"), field("gbw", "Gain × bandwidth", "Hz", "1meg"), field("slew", "Fastest change of the output", "V/s", "1meg"), field("rout", "Output resistance", "Ω", "50"),
        field("top", "Output stays below V+ by", "V", ""), field("low", "Output stays above V- by", "V", "")], &[]);
    m.add("opamp3", "Op-amp without supply pins", "U", "ideal operational amplifier", &[("+", -3, 1), ("-", -3, -1), ("OUT", 3, 0)], 'X', &[0, 1, 2], "OPAMP_IDEAL [gain={gain}] [gbw={gbw}]", tri, triangle(),
        vec![field("gain", "Gain without feedback", "", "1meg"), field("gbw", "Gain × bandwidth", "Hz", "10meg")], &[]);
    m.add("comparator", "Comparator", "U", "lm393 schmitt", AMP, 'X', &[0, 1, 2, 3, 4], "COMPARATOR [delay={delay}] [rout={rout}] [open={open}]", tri,
        join([triangle(), supplies(), vec![line(&[(-0.9, 0.35), (-0.5, 0.35), (-0.5, -0.35), (-0.1, -0.35)])]]), vec![field("delay", "Delay", "s", "100n"), field("rout", "Output resistance", "Ω", "50"), field("open", "Only pulls down, as an LM393", "1 or 0", "")], &[]);
    let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let mut timer = chip("ne555", "Timer 555", &names(&["VCC", "RST", "TRIG", "THR"]), &names(&["OUT", "DIS", "CTRL", "GND"]), &names(&["GND", "TRIG", "OUT", "RST", "CTRL", "THR", "DIS", "VCC"]));
    (timer.group, timer.words, timer.prefix, timer.spice.form) = (m.group, "ne555 oscillator astable monostable", "U".into(), "NE555".into());
    m.all.push(timer);
    m.add("line", "Transmission line", "T", "cable coax delay", &[("1", -3, -1), ("2", -3, 1), ("3", 3, -1), ("4", 3, 1)], 'T', &[0, 1, 2, 3], "Z0={value} TD={td}", (-2., -0.6, 2., 0.6),
        vec![line(&[(-3., -1.), (-2., -1.), (-2., -0.4)]), line(&[(3., -1.), (2., -1.), (2., -0.4)]), line(&[(-3., 1.), (-1.8, 1.), (-1.8, 0.4)]), line(&[(3., 1.), (1.8, 1.), (1.8, 0.4)]),
            line(&[(-2., -0.4), (2., -0.4)]), line(&[(-2., 0.4), (2., 0.4)]), Shape::Arc { x: -2., y: 0., r: 0.4, from: 90., to: 270. }, Shape::Arc { x: 2., y: 0., r: 0.4, from: -90., to: 90. }],
        vec![field("value", "Impedance", "Ω", "50"), field("td", "Delay", "s", "1n")], &[&[0, 2], &[1, 3]]);
    m.all
}

fn join2(first: Field, rest: Vec<Field>) -> Vec<Field> {
    std::iter::once(first).chain(rest).collect()
}
