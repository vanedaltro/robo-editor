//! Reads the file of a part, and says what is wrong with it in which line.

use super::chip::{Code, Command, Field, I2c, Register};
use crate::diagnostics::deceives;
use crate::sketch::part;
use super::formula::{self, Formula, Names, Text};
use super::{Design, Element, Form, GROUP, Power, Shape, What};
use crate::circuit::{Kind, Spec, Value};
use serde::Deserialize;
use toml::Spanned;

const MOST_LEGS: usize = 64;
const MOST_INNER: usize = 24;
const MOST_ELEMENTS: usize = 100;
const MOST_DIALS: usize = 12;
const MOST_SHAPES: usize = 200;
const MOST_VALUES: usize = 50;
const MOST_REGISTERS: usize = 256;
const MOST_COMMANDS: usize = 64;
const MOST_WARNINGS: usize = 20;
/// Steps of the grid from the first leg.
const FAR: f32 = 80.;

/// The line counts from 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Mistake {
    pub line: usize,
    pub text: String,
}
/// Where in the text something is wrong.
type R<T> = Result<T, (usize, String)>;

#[derive(Deserialize)]
#[serde(untagged)]
enum Amount {
    Number(f64),
    Formula(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LegX {
    Name(String),
    At { name: String, at: [i32; 2] },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileX {
    name: Spanned<String>,
    #[serde(default)]
    about: Option<Spanned<String>>,
    legs: Spanned<Vec<Spanned<LegX>>>,
    #[serde(default)]
    nodes: Vec<Spanned<String>>,
    reading: Option<Spanned<String>>,
    power: Option<Spanned<PowerX>>,
    i2c: Option<Spanned<I2cX>>,
    #[serde(default)]
    dial: Vec<Spanned<DialX>>,
    code: Option<Spanned<CodeX>>,
    #[serde(default)]
    value: Vec<Spanned<ValueX>>,
    #[serde(default)]
    element: Vec<Spanned<ElementX>>,
    #[serde(default)]
    warning: Vec<Spanned<WarningX>>,
    #[serde(default)]
    look: LookX,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PowerX {
    plus: Spanned<String>,
    minus: Spanned<String>,
    least: f64,
    most: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct I2cX {
    address: Spanned<Amount>,
    sda: Option<Spanned<String>>,
    scl: Option<Spanned<String>>,
    pullup: Option<Spanned<f64>>,
    pointer: Option<Spanned<usize>>,
    mask: Option<Spanned<u32>>,
    addressing: Option<Spanned<String>>,
    #[serde(default)]
    register: Vec<Spanned<RegisterX>>,
    #[serde(default)]
    command: Vec<Spanned<CommandX>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterX {
    at: Spanned<u32>,
    name: Spanned<String>,
    #[serde(default)]
    bits: Option<Spanned<u32>>,
    #[serde(default)]
    order: Option<Spanned<String>>,
    value: Option<Spanned<Amount>>,
    start: Option<Spanned<i64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandX {
    bytes: Spanned<Vec<u8>>,
    #[serde(default)]
    wait: Option<Spanned<f64>>,
    #[serde(default)]
    answer: Vec<Spanned<FieldX>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldX {
    bits: Option<Spanned<u32>>,
    value: Option<Spanned<Amount>>,
    crc: Option<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DialX {
    name: Spanned<String>,
    #[serde(default)]
    unit: String,
    min: f64,
    max: f64,
    start: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeX {
    #[serde(default)]
    sets: Vec<Spanned<String>>,
    text: Spanned<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValueX {
    name: Spanned<String>,
    value: Spanned<Amount>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WarningX {
    when: Spanned<String>,
    say: Spanned<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ElementX {
    kind: Spanned<String>,
    legs: Spanned<Vec<Spanned<String>>>,
    ohms: Option<Spanned<Amount>>,
    volts: Option<Spanned<Amount>>,
    amps: Option<Spanned<Amount>>,
    on: Option<Spanned<Amount>>,
    microfarads: Option<Spanned<f64>>,
    gain: Option<Spanned<f64>>,
    threshold: Option<Spanned<f64>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LookX {
    color: Option<Spanned<String>>,
    size: Option<Spanned<[f32; 4]>>,
    #[serde(default)]
    shape: Vec<Spanned<ShapeX>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShapeX {
    kind: Spanned<String>,
    at: Option<Spanned<Vec<f32>>>,
    points: Option<Spanned<Vec<[f32; 2]>>>,
    radius: Option<f32>,
    width: Option<f32>,
    height: Option<f32>,
    text: Option<Spanned<String>>,
    color: Option<Spanned<String>>,
    light: Option<Spanned<Amount>>,
    lit: Option<Spanned<String>>,
}

pub fn read(id: &str, text: &str) -> Result<Design, Mistake> {
    let line = |at: usize| text.get(..at).map_or(0, |t| t.matches('\n').count());
    let x: FileX = toml::from_str(text).map_err(|e| {
        let why = e.message().trim().trim_end_matches('.').replace('\n', ", ");
        Mistake { line: e.span().map_or(0, |s| line(s.start)), text: why.replace("missing field", "this is missing:") }
    })?;
    design(id, &x, text).map_err(|(at, text)| Mistake { line: line(at), text })
}

fn at<T>(s: &Spanned<T>) -> usize {
    s.span().start
}

/// Words that Solder shows as its own, so they stay on one line and in one direction.
fn words(s: &Spanned<String>, what: &str, most: usize) -> R<String> {
    let t = s.get_ref().trim();
    if t.is_empty() {
        return Err((at(s), format!("{what} is empty")));
    }
    if t.chars().count() > most {
        return Err((at(s), format!("{what} is longer than {most} characters")));
    }
    if t.chars().any(deceives) {
        return Err((at(s), format!("{what} has a character that cannot be seen")));
    }
    Ok(t.into())
}

/// For good, as everything that a [`Spec`] holds.
pub(super) fn forever(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn color(s: &Spanned<String>) -> R<u32> {
    let t = s.get_ref().trim();
    let named = match t {
        "black" => 0x1c2023, "white" => 0xf4f6f7, "grey" | "gray" => 0x8d979c, "silver" => 0xc9d2da, "gold" => 0xc9a13b, "red" => 0xd9534a, "orange" => 0xe88a3c,
        "yellow" => 0xe8cf3c, "green" => 0x1f6b45, "blue" => 0x2456a8, "purple" => 0x8a4fb0, "brown" => 0x7a4a24,
        _ => {
            let hex = t.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii()).and_then(|h| u32::from_str_radix(h, 16).ok());
            return hex.ok_or_else(|| (at(s), format!("{t} is not a colour. Write one like \"#1f6b45\" or \"green\"")));
        }
    };
    Ok(named)
}

fn near(s: usize, all: &[f32]) -> R<()> {
    if all.iter().all(|v| v.abs() <= FAR) { Ok(()) } else { Err((s, format!("a place is more than {FAR} steps from the first leg"))) }
}

fn formula(s: &Spanned<Amount>, names: Names) -> R<Formula> {
    match s.get_ref() {
        Amount::Number(n) if n.is_finite() => Ok(Formula::Number(*n)),
        Amount::Number(_) => Err((at(s), "this is not a number that can be used".into())),
        Amount::Formula(f) => Formula::read(f, names).map_err(|e| (at(s), format!("in \"{f}\", {e}"))),
    }
}

fn design(id: &str, x: &FileX, source: &str) -> R<Design> {
    let name = words(&x.name, "the name", 40)?;
    let about = x.about.as_ref().map(|a| words(a, "about", 300)).transpose()?.unwrap_or_default();

    let legs = x.legs.get_ref();
    if legs.is_empty() || legs.len() > MOST_LEGS {
        return Err((at(&x.legs), format!("a part has 1 to {MOST_LEGS} legs")));
    }
    let mut terminals: Vec<(String, i32, i32)> = Vec::new();
    for (i, leg) in legs.iter().enumerate() {
        let (name, place) = match leg.get_ref() {
            LegX::Name(n) => (n, [i as i32, 0]),
            LegX::At { name, at } => (name, *at),
        };
        let name = words(&Spanned::new(leg.span(), name.clone()), "the name of a leg", 12)?;
        if name.contains(['(', ')', ',', '"', '\'', '.', ' ']) {
            return Err((at(leg), format!("the leg {name} has a sign or a space in its name that a formula cannot have")));
        }
        near(at(leg), &place.map(|v| v as f32))?;
        if terminals.iter().any(|t| t.0 == name) {
            return Err((at(leg), format!("two legs are called {name}. Call the second one {name}2")));
        }
        if terminals.iter().any(|t| (t.1, t.2) == (place[0], place[1])) {
            return Err((at(leg), format!("the leg {name} is in the same place as another one")));
        }
        terminals.push((name, place[0], place[1]));
    }
    let mut nodes: Vec<String> = terminals.iter().map(|t| t.0.clone()).collect();
    if x.nodes.len() > MOST_INNER {
        return Err((at(&x.nodes[0]), format!("a part has at most {MOST_INNER} inner nodes")));
    }
    for n in &x.nodes {
        let name = words(n, "the name of a node", 12)?;
        if nodes.contains(&name) || !formula::is_word(&name) {
            return Err((at(n), format!("{name} cannot be the name of an inner node. It needs one of its own, of letters and digits")));
        }
        nodes.push(name);
    }
    let node = |s: &Spanned<String>| {
        let name = s.get_ref().trim();
        nodes.iter().position(|n| n == name).ok_or_else(|| (at(s), format!("there is no leg {name}. There is: {}", nodes.join(", "))))
    };

    if x.dial.len() > MOST_DIALS {
        return Err((at(&x.dial[MOST_DIALS]), format!("a part has at most {MOST_DIALS} dials")));
    }
    let (mut dials, mut dial_words) = (Vec::new(), Vec::<String>::new());
    for d in &x.dial {
        let (here, d) = (at(d), d.get_ref());
        let name = words(&d.name, "the name of a dial", 24)?;
        let word = formula::word(&name);
        if !formula::is_word(&word) || formula::taken(&word) {
            return Err((at(&d.name), format!("{name} cannot be the name of a dial, because a formula would not know it")));
        }
        if dial_words.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
            return Err((at(&d.name), format!("two dials are called {name}")));
        }
        if ![d.min, d.max, d.start].iter().all(|v| v.abs() <= 1e12) || d.max - d.min <= 1e-6 * d.min.abs().max(d.max.abs()) || !(d.min..=d.max).contains(&d.start) {
            return Err((here, format!("the dial {name} needs a min below its max, and a start between them")));
        }
        let unit = if d.unit.is_empty() { String::new() } else { words(&Spanned::new(here..here, d.unit.clone()), "the unit", 8)? };
        dial_words.push(word);
        dials.push(Value { label: forever(name), unit: forever(unit), min: d.min, max: d.max, default: d.start, live: true });
    }
    let mut register_words = Vec::<String>::new();
    for r in x.i2c.iter().flat_map(|i| &i.get_ref().register) {
        let name = words(&r.get_ref().name, "the name of a register", 24)?;
        let word = formula::word(&name);
        if !formula::is_word(&word) || formula::taken(&word) || dial_words.iter().chain(&register_words).any(|w| w.eq_ignore_ascii_case(&word)) {
            return Err((at(&r.get_ref().name), format!("{name} cannot be the name of a register. It needs one of its own, of letters, digits and _")));
        }
        register_words.push(word);
    }
    // What a register shows that is worked out may itself come from a named value.
    let stored: Vec<String> = x.i2c.iter().flat_map(|i| &i.get_ref().register).zip(&register_words)
        .map(|(r, w)| if r.get_ref().start.is_some() { w.clone() } else { String::new() }).collect();
    // Behind the registers come the numbers that the code sets.
    let registers = register_words.len();
    for n in x.code.iter().flat_map(|c| &c.get_ref().sets) {
        let word = formula::word(&words(n, "the name of a number", 24)?);
        if !formula::is_word(&word) || formula::taken(&word) || dial_words.iter().chain(&register_words).any(|w| w.eq_ignore_ascii_case(&word)) {
            return Err((at(n), format!("{} cannot be the name of a number. It needs one of its own, of letters, digits and _", n.get_ref())));
        }
        register_words.push(word);
    }
    if register_words.len() - registers > MOST_VALUES {
        return Err((x.code.as_ref().map_or(0, at), format!("the code of a part sets at most {MOST_VALUES} numbers")));
    }
    let stored: Vec<String> = stored.into_iter().chain(register_words[registers..].iter().cloned()).collect();
    if x.value.len() > MOST_VALUES {
        return Err((at(&x.value[MOST_VALUES]), format!("a part has at most {MOST_VALUES} values")));
    }
    let mut named: Vec<(String, Formula)> = Vec::new();
    let total = std::cell::Cell::new(0);
    for v in &x.value {
        let v = v.get_ref();
        let name = words(&v.name, "the name of a value", 24)?;
        let word = formula::word(&name);
        let used = dial_words.iter().chain(&register_words).chain(named.iter().map(|n| &n.0)).any(|w| w.eq_ignore_ascii_case(&word));
        if used || !formula::is_word(&word) || formula::taken(&word) {
            return Err((at(&v.name), format!("{name} cannot be the name of a value. It needs one of its own, of letters, digits and _")));
        }
        let f = formula(&v.value, Names { dials: &dial_words, nodes: &nodes, registers: &stored, named: &named, total: Some(&total) })?;
        named.push((word, f));
    }
    let names = Names { dials: &dial_words, nodes: &nodes, registers: &register_words, named: &named, total: Some(&total) };
    let text = |s: &Spanned<String>, what: &str, most: usize| {
        Text::read(&words(s, what, most)?, names).map_err(|e| (at(s), format!("in \"{}\", {e}", s.get_ref())))
    };

    let power = x.power.as_ref().map(|p| {
        let (here, p) = (at(p), p.get_ref());
        let power = Power { plus: node(&p.plus)?, minus: node(&p.minus)?, least: p.least, most: p.most };
        if power.plus.max(power.minus) >= terminals.len() || power.plus == power.minus {
            return Err((here, "power comes in through two different legs".into()));
        }
        if !(0. ..=p.most).contains(&p.least) || p.most > 1000. {
            return Err((here, "power needs its least volts below the most volts".into()));
        }
        Ok(power)
    }).transpose()?;

    let i2c = x.i2c.as_ref().map(|i| {
        if power.is_none() {
            return Err((at(i), "a part with I2C needs [power], because its chip only answers with it".into()));
        }
        bus(i, terminals.len(), &node, names, x.code.is_some())
    }).transpose()?;

    let code = x.code.as_ref().map(|c| {
        let c = c.get_ref();
        let text = c.text.get_ref();
        // Where the text begins: behind its quotes, and the end of their line.
        let from = at(&c.text);
        let quotes = if source[from..].starts_with("'''") || source[from..].starts_with("\"\"\"") { 3 } else { 1 };
        let rest = &source[from + quotes..];
        let from = from + quotes + if rest.starts_with("\r\n") { 2 } else { rest.starts_with('\n') as usize };
        let line = |n: u32| from + source[from..].split_inclusive('\n').take(n as usize).map(str::len).sum::<usize>();
        let numbers: Vec<String> = dial_words.iter().chain(stored.iter().filter(|w| !w.is_empty())).cloned().chain(["time".into()]).collect();
        let has = |name| part::has(text, name);
        let talks = i2c.as_ref().is_some_and(|i: &I2c| i.registers.is_empty() && i.commands.is_empty());
        if talks && !has("received") && !has("requested") {
            return Err((at(&c.text), "[i2c] has no registers and no commands, so the code needs received() or requested()".into()));
        }
        if !talks && (has("received") || has("requested")) {
            return Err((at(&c.text), "received() and requested() need an [i2c] without registers and commands".into()));
        }
        if !talks && !has("step") {
            return Err((at(&c.text), "the code needs void step(double seconds), which is called a hundred times a second".into()));
        }
        let script = part::Script::new(text, &numbers, &nodes).map_err(|(l, why)| (l.map_or(at(&c.text), line), format!("in the code, {why}")))?;
        Ok(Code { script, line: source[..from].matches('\n').count(), sets: register_words.len() - registers, steps: has("step") })
    }).transpose()?;

    if x.element.len() > MOST_ELEMENTS {
        return Err((at(&x.element[MOST_ELEMENTS]), format!("a part has at most {MOST_ELEMENTS} elements")));
    }
    let elements = x.element.iter().map(|e| element(e, &node, names)).collect::<R<Vec<_>>>()?;
    if let Some(i) = (terminals.len()..nodes.len()).find(|i| !elements.iter().any(|e| e.nodes.contains(i))) {
        return Err((at(&x.nodes[i - terminals.len()]), format!("no element is wired to the inner node {}", nodes[i])));
    }

    if x.warning.len() > MOST_WARNINGS {
        return Err((at(&x.warning[MOST_WARNINGS]), format!("a part has at most {MOST_WARNINGS} warnings")));
    }
    let warnings = x.warning.iter().map(|w| {
        let w = w.get_ref();
        let when = Formula::read(w.when.get_ref(), names).map_err(|e| (at(&w.when), format!("in \"{}\", {e}", w.when.get_ref())))?;
        Ok((when, text(&w.say, "a warning", 300)?))
    }).collect::<R<Vec<_>>>()?;

    let look = &x.look;
    let body = match &look.size {
        Some(s) => {
            let [l, t, r, b] = *s.get_ref();
            near(at(s), s.get_ref())?;
            if !(l < r && t < b) {
                return Err((at(s), "size is left, top, right and bottom, with left before right and top above bottom".into()));
            }
            (l, t, r, b)
        }
        None => body(&terminals),
    };
    if look.shape.len() > MOST_SHAPES {
        return Err((at(&look.shape[MOST_SHAPES]), format!("a drawing has at most {MOST_SHAPES} shapes")));
    }
    let shapes = look.shape.iter().map(|s| shape(s, names, &text)).collect::<R<Vec<_>>>()?;
    let color = look.color.as_ref().map(color).transpose()?.unwrap_or(0x1f4f9a);
    let reading = x.reading.as_ref().map(|r| text(r, "the reading", 200)).transpose()?;
    let inner = nodes.len() - terminals.len();
    Ok(Design { id: id.into(), spec: spec(name, terminals, body), dials, about, power, i2c, code, inner, elements, shapes, color, reading, warnings, problem: None, verilog: None })
}

pub(super) fn spec(name: String, terminals: Vec<(String, i32, i32)>, body: (f32, f32, f32, f32)) -> Spec {
    let terminals: Vec<(&'static str, i32, i32)> = terminals.into_iter().map(|(n, x, y)| (forever(n), x, y)).collect();
    // `keep` puts the right kind in.
    Spec { kind: Kind::Board, name: forever(name), group: GROUP, terminals: Box::leak(terminals.into_boxed_slice()), body, models: &[], value: None }
}

/// Above a single row of legs like a small board, or around them all.
fn body(legs: &[(String, i32, i32)]) -> (f32, f32, f32, f32) {
    let of = |f: fn(&(String, i32, i32)) -> i32| {
        let all = legs.iter().map(f);
        (all.clone().min().unwrap_or(0) as f32, all.max().unwrap_or(0) as f32)
    };
    let ((l, r), (t, b)) = (of(|x| x.1), of(|x| x.2));
    if t == b { (l - 0.7, t - 5., r + 0.7, t - 0.5) } else { (l - 0.6, t - 0.6, r + 0.6, b + 0.6) }
}

fn bus(here: &Spanned<I2cX>, legs: usize, node: &impl Fn(&Spanned<String>) -> R<usize>, names: Names, coded: bool) -> R<I2c> {
    let (start, x) = (at(here), here.get_ref());
    let line = |given: &Option<Spanned<String>>, usual: &str| {
        let s = given.clone().unwrap_or_else(|| Spanned::new(here.span(), usual.into()));
        node(&s).and_then(|n| if n < legs { Ok(n) } else { Err((at(&s), format!("{} is an inner node, and the bus needs a leg", s.get_ref()))) })
    };
    let (sda, scl) = (line(&x.sda, "SDA")?, line(&x.scl, "SCL")?);
    if sda == scl {
        return Err((start, "SDA and SCL are the same leg".into()));
    }
    // Which address it has can only depend on how it is wired.
    let address = formula(&x.address, Names { registers: &[], ..names })?;
    if let Formula::Number(n) = address && !(n.fract() == 0. && (1. ..=127.).contains(&n)) {
        return Err((at(&x.address), "an I2C address is a whole number from 0x01 to 0x7F, without the bit for reading".into()));
    }
    let limit = |given: &Option<Spanned<f64>>, range: (f64, f64)| match given {
        Some(v) if !(range.0..=range.1).contains(v.get_ref()) => Err((at(v), format!("this has to be a number from {} to {}", range.0, range.1))),
        v => Ok(v.as_ref().map(|v| *v.get_ref())),
    };
    let pullup = limit(&x.pullup, (100., 1e6))?;
    let pointer = x.pointer.as_ref().map_or(1, |p| *p.get_ref());
    if let Some(p) = x.pointer.as_ref().filter(|_| pointer > 2) {
        return Err((at(p), "0, 1 or 2 bytes choose the register".into()));
    }
    let whole = match x.addressing.as_ref().map(|a| a.get_ref().as_str()) {
        None | Some("byte") => false,
        Some("register") => true,
        Some(_) => return Err((x.addressing.as_ref().map_or(start, at), "addressing is \"byte\", when each byte has an address, or \"register\", when each register has one".into())),
    };
    // Without a pointer each read and write begins at the only register.
    let whole = whole || pointer == 0;
    if x.register.is_empty() && x.command.is_empty() && !coded {
        return Err((start, "[i2c] needs a [[i2c.register]], an [[i2c.command]] or [code]".into()));
    }
    if x.register.len() > MOST_REGISTERS || x.command.len() > MOST_COMMANDS {
        return Err((start, format!("a part has at most {MOST_REGISTERS} registers and {MOST_COMMANDS} commands")));
    }
    let size = |bits: &Option<Spanned<u32>>, usual: u32| match bits {
        Some(b) if ![8, 16, 24, 32].contains(b.get_ref()) => Err((at(b), "a register has 8, 16, 24 or 32 bits".to_string())),
        b => Ok(b.as_ref().map_or(usual, |b| *b.get_ref())),
    };

    let mut registers: Vec<Register> = Vec::new();
    // A formula may use what is stored, and what was worked out before it.
    let mut known: Vec<String> = names.registers.to_vec();
    for (i, _) in x.register.iter().enumerate().filter(|r| r.1.get_ref().start.is_none()) {
        known[i].clear();
    }
    for (i, r) in x.register.iter().enumerate() {
        let (here, r) = (at(r), r.get_ref());
        let bytes = size(&r.bits, 8)? / 8;
        let little = match r.order.as_ref().map(|o| o.get_ref().as_str()) {
            None | Some("big") => false,
            Some("little") => true,
            Some(_) => return Err((r.order.as_ref().map_or(here, at), "order is \"big\", when the high byte comes first, or \"little\"".into())),
        };
        let value = r.value.as_ref().map(|v| formula(v, Names { registers: &known, ..names })).transpose()?;
        let start = r.start.as_ref().map(|s| {
            let most = 1i64 << (8 * bytes);
            if !(-most / 2..most).contains(s.get_ref()) {
                return Err((at(s), format!("this does not fit into {} bits", bytes * 8)));
            }
            Ok(*s.get_ref() as u64 & (most as u64 - 1))
        }).transpose()?;
        if value.is_none() && start.is_none() {
            return Err((here, "a register needs value, a formula that the sketch reads, or start, for one that the sketch can write".into()));
        }
        let place = *r.at.get_ref();
        let span = if whole { 1 } else { bytes };
        if place as u64 + span as u64 > 1 << (8 * pointer) {
            return Err((at(&r.at), if pointer == 0 { "without a pointer there is only the register at 0".into() } else { format!("0x{place:02X} is more than the {pointer} bytes of a pointer can choose") }));
        }
        if let Some(other) = registers.iter().find(|o| place < o.at + if whole { 1 } else { o.bytes } && o.at < place + span) {
            let hint = if whole || other.at == place { "" } else { ". If each address is a whole register, write addressing = \"register\"" };
            return Err((at(&r.at), format!("{} and {} have the same address{hint}", other.name, names.registers[i])));
        }
        known[i] = names.registers[i].clone();
        registers.push(Register { name: names.registers[i].clone(), at: place, bytes, little, start, value });
    }

    let mut commands: Vec<Command> = Vec::new();
    for c in &x.command {
        let (here, c) = (at(c), c.get_ref());
        let bytes = c.bytes.get_ref().clone();
        if bytes.is_empty() || bytes.len() > 32 {
            return Err((at(&c.bytes), "a command has 1 to 32 bytes".into()));
        }
        if commands.iter().any(|o| o.bytes == bytes) {
            return Err((at(&c.bytes), "there is another command with these bytes".into()));
        }
        let wait = limit(&c.wait, (0., 60_000.))?.unwrap_or(0.) / 1000.;
        let (mut answer, mut bits, mut total) = (Vec::new(), 0, 0);
        for f in &c.answer {
            let (here, f) = (at(f), f.get_ref());
            let field = match (&f.bits, &f.value, &f.crc) {
                (n, Some(v), None) => {
                    let n = n.as_ref().map_or(8, |n| *n.get_ref());
                    if !(1..=32).contains(&n) {
                        return Err((here, "a value in an answer has 1 to 32 bits".into()));
                    }
                    bits += n;
                    total += n;
                    Field::Value { bits: n, value: formula(v, names)? }
                }
                (None, None, Some(over)) => {
                    if bits % 8 != 0 {
                        return Err((here, "the bits before a crc do not make whole bytes".into()));
                    }
                    total += 8;
                    match over.get_ref().as_str() {
                        "last" => Field::Check { all: false },
                        "all" => Field::Check { all: true },
                        _ => return Err((at(over), "crc is \"last\", over the bytes since the crc before it, or \"all\"".into())),
                    }
                }
                _ => return Err((here, "each piece of an answer is { bits = 16, value = \"...\" } or { crc = \"last\" }".into())),
            };
            answer.push(field);
            if total > 8 * 256 {
                return Err((here, "an answer has at most 256 bytes".into()));
            }
        }
        if bits % 8 != 0 {
            return Err((here, "the bits of an answer have to make whole bytes".into()));
        }
        commands.push(Command { bytes, wait, answer });
    }
    let mask = x.mask.as_ref().map_or(0xff, |m| *m.get_ref());
    if mask == 0 || mask > 0xff {
        return Err((x.mask.as_ref().map_or(start, at), "mask is a number from 0x01 to 0xFF".into()));
    }
    Ok(I2c { address, sda, scl, pullup, pointer, mask, whole, registers, commands })
}

fn element(e: &Spanned<ElementX>, node: &impl Fn(&Spanned<String>) -> R<usize>, names: Names) -> R<Element> {
    let (here, e) = (at(e), e.get_ref());
    let kind = e.kind.get_ref().as_str();
    // The kind, its legs, and the fields it needs and may have.
    let (legs, needs, may): (&str, &[&str], &[&str]) = match kind {
        "resistor" => ("two legs", &["ohms"], &[]),
        "capacitor" => ("+ and -", &["microfarads"], &[]),
        "voltage" => ("+ and -", &["volts"], &["ohms"]),
        "current" => ("where it goes in and where it comes out", &["amps"], &[]),
        "switch" => ("two legs", &["on"], &["ohms"]),
        "diode" => ("anode and cathode", &[], &["volts"]),
        "npn" | "pnp" => ("collector, base and emitter", &[], &["gain"]),
        "nmos" | "pmos" => ("drain, gate and source", &["threshold"], &["ohms"]),
        _ => return Err((at(&e.kind), format!("there is no element called {kind}. There are resistor, capacitor, voltage, current, switch, diode, npn, pnp, nmos and pmos"))),
    };
    let given = [
        ("ohms", e.ohms.as_ref().map(at)), ("volts", e.volts.as_ref().map(at)), ("amps", e.amps.as_ref().map(at)), ("on", e.on.as_ref().map(at)),
        ("microfarads", e.microfarads.as_ref().map(at)), ("gain", e.gain.as_ref().map(at)), ("threshold", e.threshold.as_ref().map(at)),
    ];
    for (field, place) in given {
        match place {
            Some(p) if !needs.contains(&field) && !may.contains(&field) => return Err((p, format!("a {kind} has no {field}"))),
            None if needs.contains(&field) => return Err((here, format!("this {kind} needs {field}"))),
            _ => {}
        }
    }
    let count = if matches!(kind, "npn" | "pnp" | "nmos" | "pmos") { 3 } else { 2 };
    let all = e.legs.get_ref();
    if all.len() != count {
        return Err((at(&e.legs), format!("the legs of a {kind} are {legs}")));
    }
    let mut nodes = [0; 3];
    for (n, l) in nodes.iter_mut().zip(all) {
        *n = node(l)?;
    }
    if nodes[0] == nodes[1] {
        return Err((at(&e.legs), format!("both ends of this {kind} are the same leg")));
    }
    let amount = |x: &Option<Spanned<Amount>>, usual: f64| x.as_ref().map_or(Ok(Formula::Number(usual)), |x| formula(x, names));
    // One that has to stay the same while the circuit runs.
    let fixed = |x: &Option<Spanned<Amount>>, usual: f64, range: (f64, f64)| match (x, amount(x, usual)?) {
        (_, Formula::Number(n)) if (range.0..=range.1).contains(&n) => Ok(n),
        (Some(x), _) => Err((at(x), format!("this has to be a number from {} to {}", range.0, range.1))),
        _ => Ok(usual),
    };
    let number = |x: &Option<Spanned<f64>>, usual: f64, range: (f64, f64)| match x {
        Some(x) if !(range.0..=range.1).contains(x.get_ref()) => Err((at(x), format!("this has to be a number from {} to {}", range.0, range.1))),
        x => Ok(x.as_ref().map_or(usual, |x| *x.get_ref())),
    };
    let what = match kind {
        "resistor" => What::Resistor { ohms: amount(&e.ohms, 0.)? },
        "capacitor" => What::Capacitor { farads: number(&e.microfarads, 0., (1e-6, 1e6))? * 1e-6 },
        "voltage" => What::Voltage { volts: amount(&e.volts, 0.)?, ohms: amount(&e.ohms, 50.)? },
        "current" => What::Current { amps: amount(&e.amps, 0.)? },
        "switch" => What::Switch { on: amount(&e.on, 0.)?, ohms: amount(&e.ohms, 0.1)? },
        "diode" => What::Diode { volts: fixed(&e.volts, 0.65, (0.1, 5.))? },
        "npn" | "pnp" => What::Bipolar { gain: number(&e.gain, 200., (1., 1e5))?, sign: if kind == "npn" { 1. } else { -1. } },
        _ => {
            let threshold = number(&e.threshold, 2., (0.2, 9.))?;
            // The resistance is meant with 10 V at the gate, as data sheets give it.
            let ohms = fixed(&e.ohms, 0.05, (1e-3, 1e5))?;
            What::Mosfet { threshold, k: 1. / (ohms * (10. - threshold)), sign: if kind == "nmos" { 1. } else { -1. } }
        }
    };
    Ok(Element { nodes, what })
}

fn shape(s: &Spanned<ShapeX>, names: Names, text: &impl Fn(&Spanned<String>, &str, usize) -> R<Text>) -> R<Shape> {
    let (here, s) = (at(s), s.get_ref());
    let kind = s.kind.get_ref().as_str();
    let fields: &[&str] = match kind {
        "box" => &["at", "radius"],
        "circle" => &["at", "radius"],
        "line" => &["points", "width"],
        "text" => &["at", "height", "text"],
        _ => return Err((at(&s.kind), format!("there is no shape called {kind}. There are box, circle, line and text"))),
    };
    let given = [
        ("at", s.at.is_some()), ("points", s.points.is_some()), ("radius", s.radius.is_some()), ("width", s.width.is_some()), ("height", s.height.is_some()), ("text", s.text.is_some()),
    ];
    if let Some((field, _)) = given.iter().find(|(f, on)| *on && !fields.contains(f)) {
        return Err((here, format!("a {kind} has no {field}")));
    }
    let place = |n: usize, what: &str| match &s.at {
        Some(p) if p.get_ref().len() == n => near(at(p), p.get_ref()).map(|()| p.get_ref().clone()),
        Some(p) => Err((at(p), format!("the place of a {kind} is {what}"))),
        None => Err((here, format!("this {kind} needs at, which is {what}"))),
    };
    let size = |x: Option<f32>, usual: f32| match x {
        Some(v) if !(0. ..=40.).contains(&v) => Err((here, format!("a size of this {kind} is not between 0 and 40"))),
        v => Ok(v.unwrap_or(usual)),
    };
    let form = match kind {
        "box" => {
            let p = place(4, "[left, top, right, bottom]")?;
            if !(p[0] < p[2] && p[1] < p[3]) {
                return Err((here, "a box is [left, top, right, bottom], with left before right and top above bottom".into()));
            }
            Form::Box([p[0], p[1], p[2], p[3]], size(s.radius, 0.1)?)
        }
        "circle" => {
            let p = place(2, "[x, y] of its centre")?;
            Form::Circle([p[0], p[1]], size(s.radius, 0.5)?)
        }
        "line" => {
            let points = s.points.as_ref().ok_or((here, "this line needs points, such as [[0, 0], [2, -1]]".to_string()))?;
            if !(2..=200).contains(&points.get_ref().len()) {
                return Err((at(points), "a line has 2 to 200 points".into()));
            }
            points.get_ref().iter().try_for_each(|p| near(at(points), p))?;
            Form::Line(points.get_ref().iter().map(|p| (p[0], p[1])).collect(), size(s.width, 0.12)?)
        }
        _ => {
            let p = place(2, "[x, y] of its centre")?;
            let t = s.text.as_ref().ok_or((here, "this text needs text".to_string()))?;
            Form::Text([p[0], p[1]], size(s.height, 0.6)?, text(t, "a text", 80)?)
        }
    };
    let own = s.color.as_ref().map(color).transpose()?.unwrap_or(if kind == "text" { 0xffffff } else { 0x1c2023 });
    let light = match (&s.light, &s.lit) {
        (Some(l), lit) => Some((formula(l, names)?, lit.as_ref().map(color).transpose()?.unwrap_or(0xffe08a))),
        (None, Some(lit)) => return Err((at(lit), "lit is the colour for light, and this shape has no light".into())),
        _ => None,
    };
    Ok(Shape { form, color: own, light })
}

/// Only the legs, for a part whose file cannot be used.
pub fn stand_in(id: &str, legs: &[String], why: String) -> Design {
    // These names come from `circuit.json`, where nobody checked them.
    let name = |i: usize, l: &String| if l.is_empty() || l.chars().count() > 12 || l.chars().any(deceives) { format!("leg{}", i + 1) } else { l.clone() };
    let terminals: Vec<_> = legs.iter().take(MOST_LEGS).enumerate().map(|(i, l)| (name(i, l), i as i32, 0)).collect();
    let body = body(&terminals);
    Design {
        id: id.into(), spec: spec(id.into(), terminals, body), dials: Vec::new(), about: String::new(), power: None, i2c: None, code: None, inner: 0, elements: Vec::new(), shapes: Vec::new(),
        color: 0x5b4a4a, reading: None, warnings: Vec::new(), problem: Some(why), verilog: None,
    }
}
