//! Parts whose file is a module in Verilog, SystemVerilog, Verilog-A or Verilog-AMS. Ohmic
//! simulates what is inside, and [`blocks`](crate::blocks) joins it with the breadboard.

use super::file::{self, Mistake};
use super::{Design, Form, Own, Power, Shape, Shown, Text};
use crate::circuit::{Part, Value};
use crate::motor::{Motor, Rotor};
use crate::schematic::block;
use crate::spice::value;
use crate::spice::veriloga::{self, Module, Way};
use crate::syntax::Language;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

const MOST_DIALS: usize = 12;
const MOST_LEGS: usize = 64;
/// Volts at which digital chips work.
const LEAST: f64 = 1.8;
const MOST: f64 = 5.5;

#[derive(Clone, Debug, PartialEq)]
pub struct Verilog {
    /// The name of the file, and what is in it.
    pub file: String,
    pub source: String,
    pub module: String,
    /// In the order of the module.
    pub ports: Vec<Port>,
    /// The parameter behind each dial, and whether it is a whole number.
    pub params: Vec<(String, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub at: Place,
    /// A voltage, and not just high or low.
    pub analog: bool,
    pub way: Way,
}

/// Where a port of the module leads to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Leg(usize),
    /// Radians a second of the shaft, as volts. Solder's mechanics know them.
    Speed,
    /// Newton metres on the shaft, as volts, before friction.
    Torque,
    /// Something of the surroundings, by its place in the dials of the part.
    Feel(Feel, usize),
}

/// What a module can notice of the world around a robot. Without one, a dial says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feel {
    /// Centimetres to the next thing ahead.
    Distance,
    /// Per cent of the brightest light.
    Brightness,
}

impl Feel {
    const ALL: [Feel; 2] = [Feel::Distance, Feel::Brightness];

    pub fn name(self) -> &'static str {
        match self {
            Feel::Distance => "distance",
            Feel::Brightness => "brightness",
        }
    }
    fn dial(self) -> Value {
        match self {
            Feel::Distance => Value { label: "Distance", unit: "cm", min: 1., max: 400., default: 30., live: true },
            Feel::Brightness => Value { label: "Brightness", unit: "%", min: 0., max: 100., default: 50., live: true },
        }
    }
}

/// The ports that make a module a motor, and the parameters that say what its shaft is like.
const SPEED: &str = "speed";
const TORQUE: &str = "torque";
const INERTIA: &str = "inertia";
const FRICTION: &str = "friction";

/// The language of a file by its ending, which is part of the name of such a part.
pub fn language(id: &str) -> Option<Language> {
    let (_, ending) = id.rsplit_once('.')?;
    match ending {
        "v" => Some(Language::Verilog),
        "sv" => Some(Language::SystemVerilog),
        "va" => Some(Language::VerilogA),
        "vams" => Some(Language::VerilogAms),
        _ => None,
    }
}

static ELECTRICAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:electrical|voltage)\b([^;)]*)").unwrap());
static CURRENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bI\s*\(").unwrap());
static VOLTAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bV\s*\(").unwrap());
static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfrom\s*[\[(]([^:;]*):([^\])]*)[\])]").unwrap());

fn number(text: &str) -> Option<f64> {
    value::parse(&text.trim().replace('_', "")).filter(|v| v.is_finite())
}

/// The line, from 0, in which a word stands for the first time.
fn line_of(source: &str, word: &str) -> usize {
    let whole = |l: &str| l.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == word);
    source.lines().position(whole).unwrap_or(0)
}

/// A dial for each parameter that is a number.
fn dials(m: &Module, plain: &str, analog: bool) -> (Vec<Value>, Vec<(String, bool)>) {
    m.params.iter().filter_map(|(name, usual)| {
        let start = number(usual)?;
        let declared = Regex::new(&format!(r"(?s)\bparameter\b([^;]*?)\b{name}\s*=([^;]*);")).ok()?.captures(plain);
        let (kind, rest) = declared.as_ref().map_or(("", ""), |c| (c.get(1).map_or("", |m| m.as_str()), c.get(2).map_or("", |m| m.as_str())));
        let whole = start.fract() == 0. && !kind.contains("real") && (!analog || kind.contains("integer"));
        let range = RANGE.captures(rest).map(|r| (number(&r[1]), number(&r[2])));
        let (low, high) = range.unwrap_or_default();
        let size = if start == 0. { 10. } else { start.abs() * 10. };
        let min = low.unwrap_or(if start < 0. { -size } else { 0. }).min(start);
        let max = high.unwrap_or(size).max(start);
        (max > min).then(|| (Value { label: file::forever(name.clone()), unit: "", min, max, default: start, live: true }, (name.clone(), whole)))
    }).take(MOST_DIALS).unzip()
}

/// The module that is the part: the one called like the file, or the last one that no other uses.
fn top(source: &str, plain: &str, stem: &str) -> Result<Module, Mistake> {
    let all = veriloga::modules(source);
    let with: Vec<&Module> = all.iter().filter(|m| !m.ports.is_empty()).collect();
    let uses = |name: &str| plain.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').filter(|w| *w == name).count();
    let found = with.iter().find(|m| m.name.eq_ignore_ascii_case(stem)).or_else(|| with.iter().rev().find(|m| uses(&m.name) == 1)).or(with.last());
    found.map(|m| Module::clone(m)).ok_or_else(|| Mistake { line: 0, text: "there is no module with ports in this file. Write one like module counter(input clk, output reg [3:0] q); and end it with endmodule".into() })
}

pub fn read(id: &str, source: &str) -> Result<Design, Mistake> {
    let language = language(id).unwrap_or(Language::Verilog);
    let stem = Path::new(id).file_stem().and_then(|s| s.to_str()).unwrap_or(id);
    let plain = veriloga::plain(source);
    let m = top(source, &plain, stem)?;
    let here = |text: String| Mistake { line: line_of(source, &m.name), text };
    let digital = language != Language::VerilogA;
    let body = veriloga::text_of(&plain, &m.name).unwrap_or_default();
    let electrical: Vec<&str> = ELECTRICAL.captures_iter(body).flat_map(|c| c.get(1).map_or("", |m| m.as_str()).split([',', ' ', '\n', '\t'])).map(str::trim).collect();
    let analog = |port: &str| !digital || language == Language::VerilogAms && electrical.contains(&port.split('[').next().unwrap_or(port));
    let has_digital = m.ports.iter().any(|p| !analog(p));
    let is = |name: &str, way: Way| m.ports.iter().any(|p| p == name && analog(p) && m.way(p) == way);
    let motor = is(SPEED, Way::Input) && is(TORQUE, Way::Output);
    let feels: Vec<Feel> = Feel::ALL.into_iter().filter(|f| is(f.name(), Way::Input)).collect();
    let inner = |p: &str| motor && (p == SPEED || p == TORQUE) || feels.iter().any(|f| f.name() == p);
    if m.ports.iter().all(|p| inner(p)) {
        return Err(here("a part needs legs, and not only ports for what Solder tells it".into()));
    }

    let supplies = if has_digital { 2 } else { 0 };
    if m.ports.len() + supplies > MOST_LEGS {
        return Err(here(format!("a part has at most {MOST_LEGS} legs, and {} has {}", m.name, m.ports.len() + supplies)));
    }
    if let Some(p) = m.ports.iter().find(|p| p.chars().count() > 12) {
        return Err(Mistake { line: line_of(source, p.split('[').next().unwrap_or(p)), text: format!("{p} is too long for the name of a leg, which has at most 12 characters") });
    }
    // Two legs that differ only in the size of their letters would be one net in SPICE.
    let taken = |n: &str| m.ports.iter().any(|p| p.eq_ignore_ascii_case(n));
    let pair = [("VCC", "GND"), ("VDD", "VSS"), ("V+", "0V")].into_iter().find(|(a, b)| !taken(a) && !taken(b)).unwrap_or(("V+", "0V"));

    // Outputs in the row above, and everything else below, as wide as the names need.
    let step = if m.ports.iter().any(|p| p.chars().count() > 4) { 2 } else { 1 };
    let (mut below, mut above): (Vec<String>, Vec<String>) = m.ports.iter().filter(|p| !inner(p)).cloned().partition(|p| m.way(p) != Way::Output);
    if below.is_empty() || above.is_empty() {
        let mut all = [below, above].concat();
        above = all.split_off(all.len().div_ceil(2));
        below = all;
    }
    if has_digital {
        below.push(pair.1.into());
        above.push(pair.0.into());
    }
    let place = |row: &[String], y: i32| row.iter().enumerate().map(|(i, n)| (n.clone(), i as i32 * step, y)).collect::<Vec<_>>();
    let terminals = [place(&below, 0), place(&above, -3)].concat();
    let leg = |name: &str| terminals.iter().position(|t| t.0 == name).unwrap_or(0);
    let (mut dials, params) = dials(&m, &plain, language == Language::VerilogA);
    dials.extend(feels.iter().map(|f| f.dial()));
    let ports = m.ports.iter().map(|p| Port { at: match p.as_str() { SPEED if motor => Place::Speed, TORQUE if motor => Place::Torque, _ => feels.iter().position(|f| f.name() == p).map_or_else(|| Place::Leg(leg(p)), |i| Place::Feel(feels[i], params.len() + i)) }, analog: analog(p), way: m.way(p) }).collect();
    let right = below.len().max(above.len()).saturating_sub(1) as f32 * step as f32;
    let body = (-0.6, -2.7, right.max(2.) + 0.6, -0.3);
    let power = has_digital.then(|| Power { plus: leg(pair.0), minus: leg(pair.1), least: LEAST, most: MOST });

    let verilog = Verilog { file: id.into(), source: source.into(), module: m.name.clone(), ports, params };
    if let Some((line, why)) = crate::blocks::mistake(&verilog) {
        return Err(Mistake { line: line.unwrap_or_else(|| line_of(source, &m.name)), text: why });
    }
    let middle = [(body.0 + body.2) / 2., (body.1 + body.3) / 2.];
    // As much as fits between the legs.
    let most = ((body.2 - body.0) / 0.32) as usize;
    let words: String = if m.name.chars().count() > most { m.name.chars().take(most.max(2) - 1).chain(['…']).collect() } else { m.name.clone() };
    let shapes = vec![Shape { form: Form::Text(middle, 0.5, Text::plain(&words)), color: 0xe8a33d, light: None }];
    Ok(Design {
        id: id.into(),
        spec: file::spec(m.name.clone(), terminals, body),
        dials,
        about: format!("A {} in {} from {}", if motor { "motor" } else { "block" }, block::title(language), super::path(id)),
        power, i2c: None, code: None, inner: 0, elements: Vec::new(), shapes, color: 0x1c2329, reading: None, warnings: Vec::new(), problem: None,
        verilog: Some(verilog),
    })
}

impl Verilog {
    /// What it notices of the surroundings, with the dials for that.
    pub fn feels(&self) -> impl Iterator<Item = (Feel, usize)> + '_ {
        self.ports.iter().filter_map(|p| if let Place::Feel(f, dial) = p.at { Some((f, dial)) } else { None })
    }

    /// Whether there may be a coil in it, whose current goes on by itself.
    pub fn has_coil(&self) -> bool {
        let plain = veriloga::plain(&self.source);
        let holds = |word: &str, coil: fn(&str) -> bool| plain.match_indices(word).any(|(i, _)| {
            let rest = plain[i + word.len()..].trim_start();
            let Some(rest) = rest.strip_prefix('(') else { return false };
            let mut open = 1;
            let end = rest.find(|c| {
                open += match c { '(' => 1, ')' => -1, _ => 0 };
                open == 0
            });
            coil(&rest[..end.unwrap_or(rest.len())])
        });
        // Volts from a change of current, or a current from volts over time. The other way
        // round it is a capacitor, or something that only counts.
        holds("ddt", |x| CURRENT.is_match(x) || !VOLTAGE.is_match(x)) || holds("idt", |x| VOLTAGE.is_match(x))
    }

    /// Whether it turns a shaft.
    pub fn is_motor(&self) -> bool {
        self.ports.iter().any(|p| p.at == Place::Speed)
    }

    /// What the shaft feels of a motor. What the module does not tell is as in a common one.
    pub fn rotor(&self, p: &Part) -> Option<Rotor> {
        let all = self.settings(p);
        let usual = Motor::default().rotor();
        let of = |name: &str, usual: f64| all.iter().find(|s| s.0 == name).map_or(usual, |s| s.1);
        self.is_motor().then(|| Rotor { inertia: of(INERTIA, usual.inertia).max(1e-9), drag: of(FRICTION, usual.drag).max(0.) })
    }

    /// The parameters with what the dials of a part say.
    pub fn settings(&self, p: &Part) -> Vec<(String, f64)> {
        self.params.iter().zip(p.dials()).map(|((name, whole), d)| (name.clone(), if *whole { d.1.round() } else { d.1 })).collect()
    }

    /// What the outputs are, for the line under the part.
    pub fn reading(&self, own: Own, shown: &Shown) -> Option<String> {
        let high = own.power.as_ref().and_then(|p| shown.volts.get(p.plus)).copied().unwrap_or(0.) / 2.;
        let mut out: Vec<(String, String)> = Vec::new();
        let mut last: Option<(&str, u64)> = None;
        for p in self.ports.iter().filter(|p| p.way == Way::Output) {
            let Place::Leg(leg) = p.at else { continue };
            let (name, volts) = (own.spec.terminals[leg].0, shown.volts.get(leg).copied()?);
            if p.analog {
                out.push((name.into(), format!("{volts:.2} V")));
                last = None;
                continue;
            }
            let base = name.split('[').next().unwrap_or(name);
            let before = last.filter(|l| l.0 == base && name.contains('[')).map(|l| l.1);
            let bits = before.unwrap_or(0) << 1 | u64::from(volts > high);
            if before.is_some() {
                out.pop();
            }
            out.push((base.into(), bits.to_string()));
            last = Some((base, bits));
        }
        let words: Vec<String> = out.iter().take(3).map(|(n, v)| format!("{n} {v}")).collect();
        (!words.is_empty()).then(|| words.join(", "))
    }
}

/// A module to begin with, for more than a line can say.
pub struct Example {
    pub title: &'static str,
    pub about: &'static str,
    module: &'static str,
    pub text: &'static str,
}

pub const MOTOR: Example = Example { title: "Motor", about: "with a shaft for a wheel of the robot", module: "gear_motor", text: include_str!("../../assets/blocks/gear_motor.va") };
pub const SENSOR: Example = Example { title: "Distance sensor", about: "that looks into the robot's world", module: "ir_distance", text: include_str!("../../assets/blocks/ir_distance.va") };
pub const BATTERY: Example = Example { title: "Battery", about: "that gets empty", module: "pack", text: include_str!("../../assets/blocks/pack.va") };
pub static EXAMPLES: [Example; 3] = [MOTOR, SENSOR, BATTERY];

impl Example {
    /// Writes it into the parts of a project, with a free name, and returns that.
    pub fn create(&self, root: &Path) -> Result<String, String> {
        let folder = root.join(super::FOLDER);
        crate::disk::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let name = (1..).map(|i| if i == 1 { self.module.to_string() } else { format!("{}{i}", self.module) })
            .find(|n| crate::disk::metadata(folder.join(format!("{n}.va"))).is_err()).expect("some number is free");
        let id = format!("{name}.va");
        crate::disk::write(folder.join(&id), self.text.replace(&format!("module {}(", self.module), &format!("module {name}("))).map_err(|e| e.to_string())?;
        Ok(id)
    }
}

/// The text of a new file: a module that already does something.
pub fn example(id: &str) -> String {
    let language = language(id).unwrap_or(Language::Verilog);
    let stem: String = id.split('.').next().unwrap_or("block").replace('-', "_");
    let line = block::example(language);
    let rest = &line[line.find('(').unwrap_or(0)..];
    block::Block::read(&format!("{stem}{rest}"), language).or_else(|_| block::Block::read(line, language)).map(|b| b.source(language)).unwrap_or_default()
}
