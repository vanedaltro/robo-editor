//! Parts that people describe themselves, each in a small file in the project's `parts` folder.
//!
//! `file` reads such a file into a [`Design`], and `formula` the formulas in it. From there on
//! a part of one's own is a [`Kind`](crate::circuit::Kind) like any other: it is placed, wired,
//! drawn, saved, checked and simulated by the same code as the parts that come with Solder.
//!
//! The files are made to be shared, so they are treated as written by a stranger. A file can only
//! describe: it cannot open files, reach the network or run a program. Code in it runs in the
//! interpreter of [`sketch::part`](crate::sketch::part), on every computer, which has none of these either.

mod chip;
mod file;
mod formula;
pub mod verilog;

pub use chip::{Chip, Code, I2c};
pub use formula::{Formula, Text, Values};
pub use verilog::{Place, Verilog};

use crate::circuit::{Circuit, Kind, Part, Spec, Value};
use crate::clock::Instant;
use crate::diagnostics::tame;
use crate::disk;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub const FOLDER: &str = "parts";
/// The heading in the list of parts.
pub const GROUP: &str = "Your parts";
const MOST_FILES: usize = 200;
const MOST_BYTES: u64 = 256 * 1024;
const TOO_LONG: &str = "the file is longer than 256 KB";
/// Seconds for reading the files of a project. Files that nobody reads that long are not worth waiting for.
const MOST_TIME: f64 = 3.;

/// A part from a file. Two of them are the same only if the whole file is.
#[derive(Clone, Copy)]
pub struct Own(&'static OnceLock<Design>);

#[derive(Debug)]
pub struct Design {
    /// The name of the file without its ending.
    pub id: String,
    pub spec: Spec,
    pub dials: Vec<Value>,
    pub about: String,
    pub power: Option<Power>,
    pub i2c: Option<I2c>,
    pub code: Option<Code>,
    /// How many nodes there are beside the legs.
    pub inner: usize,
    pub elements: Vec<Element>,
    pub shapes: Vec<Shape>,
    pub color: u32,
    pub reading: Option<Text>,
    pub warnings: Vec<(Formula, Text)>,
    /// Why the file cannot be used. Then the part only has its legs, and does nothing.
    pub problem: Option<String>,
    /// The module that it is, instead of all this.
    pub verilog: Option<Verilog>,
}

/// The legs that a part gets its power from, and the volts that it takes.
#[derive(Clone, Debug, PartialEq)]
pub struct Power {
    pub plus: usize,
    pub minus: usize,
    pub least: f64,
    pub most: f64,
}

/// One piece of the circuit inside a part. Numbers below the count of legs are legs, and the
/// ones after them inner nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub nodes: [usize; 3],
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Resistor { ohms: Formula },
    /// In farads.
    Capacitor { farads: f64 },
    Voltage { volts: Formula, ohms: Formula },
    /// Out of the second node and into the first one, through the part.
    Current { amps: Formula },
    Switch { on: Formula, ohms: Formula },
    /// Volts at 10 mA.
    Diode { volts: f64 },
    /// Collector, base and emitter, +1 for NPN and -1 for PNP.
    Bipolar { gain: f64, sign: f64 },
    /// Drain, gate and source, +1 for N and -1 for P.
    Mosfet { threshold: f64, k: f64, sign: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub form: Form,
    pub color: u32,
    /// How bright it is from 0 to 1, and the colour that it then has.
    pub light: Option<(Formula, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// Left, top, right, bottom, and the radius of the corners.
    Box([f32; 4], f32),
    Circle([f32; 2], f32),
    Line(Vec<(f32, f32)>, f32),
    /// Centre, height and words.
    Text([f32; 2], f32, Text),
}

/// What a running part shows besides its [`PartState`](crate::engine::PartState).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// At each leg and inner node, against the part's own ground.
    pub volts: Vec<f64>,
    /// What the registers of its chip hold, and then the numbers that its code sets.
    pub registers: Vec<f64>,
    pub time: f64,
}

impl Shown {
    pub fn values<'a>(&'a self, dials: &'a [f64]) -> Values<'a> {
        Values { dials, volts: &self.volts, registers: &self.registers, time: self.time }
    }
}

impl std::ops::Deref for Own {
    type Target = Design;
    fn deref(&self) -> &Design {
        self.design()
    }
}
impl Own {
    pub fn design(self) -> &'static Design {
        self.0.get().expect("a description is there before anyone knows of it")
    }
}
impl PartialEq for Own {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}
impl Eq for Own {}
impl Hash for Own {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::ptr::hash(self.0, h);
    }
}
impl std::fmt::Debug for Own {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Own({})", self.id)
    }
}
// `circuit.json` only has the name. [`Circuit::fit`] finds the file for it.
impl Serialize for Own {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.id)
    }
}
impl<'de> Deserialize<'de> for Own {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let id = String::deserialize(d)?;
        if !is_id(&id) {
            return Err(serde::de::Error::custom("the name of a part in the parts folder has letters, digits, - and _"));
        }
        Ok(missing(&id, &[], None))
    }
}

/// What a description was made from.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    /// The name of a file and its text.
    File(String, String),
    /// A stand-in, with its legs and what it says.
    Missing(String, Vec<String>, String),
}

type Known = Result<Own, file::Mistake>;

fn all() -> std::sync::MutexGuard<'static, HashMap<Key, Known>> {
    static ALL: OnceLock<Mutex<HashMap<Key, Known>>> = OnceLock::new();
    ALL.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Every version of a description is read once and then kept for good: a part refers to it from
/// everywhere, also from the steps that can be undone.
fn keep(key: Key, make: impl FnOnce() -> Result<Design, file::Mistake>) -> Known {
    if let Some(known) = all().get(&key) {
        return known.clone();
    }
    let new = make().map(|mut design| {
        // The description names its own kind, so its place has to be there before it.
        let own = Own(Box::leak(Box::default()));
        design.spec.kind = Kind::Own(own);
        own.0.get_or_init(|| design);
        own
    });
    // Another thread may have been quicker, and then everyone has to use that one.
    all().entry(key).or_insert(new).clone()
}

/// Whether a file name can stand for a part, in `circuit.json` and for agents. Without its ending
/// it is a description, and one like `counter.v` is a module.
pub fn is_id(id: &str) -> bool {
    if verilog::language(id).is_some() {
        let stem = id.split('.').next().unwrap_or_default();
        return (1..=40).contains(&stem.len()) && id.matches('.').count() == 1 && stem.starts_with(|c: char| c.is_ascii_alphabetic()) && stem.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    }
    (1..=40).contains(&id.len()) && id.starts_with(|c: char| c.is_ascii_lowercase()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
}

/// A part from the text of its file. One with a mistake has the legs that it is known to have.
pub fn read(id: &str, text: &str, legs: &[String]) -> Own {
    known(id, text).unwrap_or_else(|why| missing(id, legs, Some(why)))
}

fn known(id: &str, text: &str) -> Known {
    keep(Key::File(id.into(), text.into()), || {
        if text.len() as u64 > MOST_BYTES {
            return Err(file::Mistake { line: 0, text: TOO_LONG.into() });
        }
        // It may quote the file, and is shown in terminals and to agents.
        if verilog::language(id).is_some() { verilog::read(id, text) } else { file::read(id, text) }.map_err(|m| file::Mistake { text: tame(&m.text, 300), ..m })
    })
}

/// The mistake in the text of a part's file, with its line counted from 0.
pub fn mistake(id: &str, text: &str) -> Option<(usize, String)> {
    known(id, text).err().map(|m| (m.line, m.text))
}

/// Stands in for a part whose file is gone or has a mistake, so that its wires stay.
fn missing(id: &str, legs: &[String], why: Option<file::Mistake>) -> Own {
    let why = match why {
        Some(m) => format!("{} cannot be used. Line {}: {}.", path(id), m.line + 1, m.text),
        None => format!("The file {} is missing, so this part does nothing. Copy it into the project's {FOLDER} folder.", path(id)),
    };
    let make = || file::stand_in(id, legs, why.clone());
    keep(Key::Missing(id.into(), legs.to_vec(), why.clone()), || Ok(make())).unwrap_or_else(|_| Own(Box::leak(Box::new(OnceLock::from(make())))))
}

/// Where the file of a part is, from the project's folder.
pub fn path(id: &str) -> String {
    if verilog::language(id).is_some() { format!("{FOLDER}/{id}") } else { format!("{FOLDER}/{id}.toml") }
}

/// The part that a file describes, if it is in the right folder and has a good name.
pub fn id_of(relative: &Path) -> Option<String> {
    let name = relative.file_name()?.to_str()?;
    let id = if verilog::language(name).is_some() { name } else { name.strip_suffix(".toml").filter(|id| verilog::language(id).is_none())? };
    let fits = relative.parent()?.as_os_str() == FOLDER && is_id(id);
    fits.then(|| id.to_string())
}

/// The parts in the folder of a project, by name, as their files were when it was read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf(Vec<(String, Result<Own, file::Mistake>)>);

impl Shelf {
    pub fn of(root: &Path) -> Self {
        let folder = root.join(FOLDER);
        // Links could lead anywhere, and then mistakes would tell what is there.
        #[cfg(not(target_family = "wasm"))]
        if std::fs::symlink_metadata(&folder).is_ok_and(|m| m.file_type().is_symlink()) {
            return Self::default();
        }
        let Ok(files) = disk::read_dir(&folder) else { return Self::default() };
        let mut files: Vec<(String, bool)> = files.flatten().filter_map(|f| {
            Some((id_of(&Path::new(FOLDER).join(f.file_name()))?, f.file_type().is_ok_and(|t| t.is_file())))
        }).collect();
        files.sort();
        let since = Instant::now();
        Self(files.into_iter().enumerate().map(|(i, (id, file))| {
            let path = root.join(path(&id));
            let no = |why: &str| Err(file::Mistake { line: 0, text: why.into() });
            let read = if i >= MOST_FILES {
                no("a project has at most 200 of these files")
            } else if !file {
                no("this is a link or a folder, and not a file")
            } else if disk::metadata(&path).is_ok_and(|m| m.len() > MOST_BYTES) {
                no(TOO_LONG)
            } else {
                match disk::read_to_string(&path) {
                    Ok(text) if since.elapsed().as_secs_f64() < MOST_TIME || all().contains_key(&Key::File(id.clone(), text.clone())) => known(&id, &text),
                    Ok(_) => no("the files before it took too long to read, so it was left out"),
                    Err(_) => no("the file cannot be read as text"),
                }
            };
            (id, read)
        }).collect())
    }

    /// As it would be with this file changed.
    pub fn with(mut self, id: &str, text: Option<&str>) -> Self {
        self.0.retain(|f| f.0 != id);
        self.0.extend(text.map(|t| (id.to_string(), known(id, t))));
        self
    }

    /// The parts that can be placed, by the name they show.
    pub fn parts(&self) -> Vec<Own> {
        let mut all: Vec<Own> = self.0.iter().filter_map(|f| f.1.as_ref().ok().copied()).collect();
        all.sort_by_key(|o| o.spec.name.to_lowercase());
        all
    }

    /// What is wrong in the files: the name of the part, the line counted from 0, and why.
    pub fn mistakes(&self) -> Vec<(String, usize, String)> {
        self.0.iter().filter_map(|(id, f)| f.as_ref().err().map(|m| (id.clone(), m.line, m.text.clone()))).collect()
    }

    fn part(&self, id: &str, legs: &[String]) -> Own {
        match self.0.iter().find(|f| f.0 == id) {
            Some((_, Ok(own))) => *own,
            Some((_, Err(why))) => missing(id, legs, Some(why.clone())),
            None => missing(id, legs, None),
        }
    }
}

/// Every kind of part that a circuit can have: those of Solder, and those of the project.
pub fn specs(own: &[Own]) -> impl Iterator<Item = &'static Spec> + use<> {
    let own: Vec<&'static Spec> = own.iter().map(|o| &o.design().spec).collect();
    crate::circuit::SPECS.iter().chain(own)
}

impl Circuit {
    /// Gives the parts from files the newest version of their files. Wires stay on the legs of
    /// the same name, wherever those have gone. Returns how many wires lost their leg.
    pub fn fit(&mut self, shelf: &Shelf) -> usize {
        let wires = self.wires.len();
        for p in &mut self.parts {
            let Kind::Own(old) = p.kind else { continue };
            // Without names, the wires tell how many legs there are.
            let ends = || self.wires.iter().flat_map(|w| [w.a, w.b]).filter(|e| e.part == p.id).map(|e| e.terminal + 1).max().unwrap_or(0).min(64);
            let legs = if p.legs.is_empty() && shelf.part(&old.id, &[]).problem.is_some() { (1..=ends()).map(|n| format!("leg{n}")).collect() } else { p.legs.clone() };
            let new = shelf.part(&old.id, &legs);
            if new.problem.is_some() {
                // Everything stays as it was until the file is back.
                p.kind = Kind::Own(new);
                continue;
            }
            let names = new.names();
            let knobs: Vec<String> = new.dials.iter().map(|d| d.label.to_string()).collect();
            if !p.knobs.is_empty() && p.knobs != knobs {
                let old = |n: &String| p.knobs.iter().position(|k| k == n).and_then(|i| p.more.get(i)).copied();
                p.more = new.dials.iter().map(|d| old(&d.label.to_string()).unwrap_or(d.default)).collect();
            }
            p.knobs = knobs;
            if !p.legs.is_empty() && p.legs != names {
                let id = p.id;
                let place = |e: &mut crate::circuit::End| {
                    if e.part != id {
                        return true;
                    }
                    let to = p.legs.get(e.terminal).and_then(|l| names.iter().position(|n| n == l));
                    e.terminal = to.unwrap_or(e.terminal);
                    to.is_some()
                };
                self.wires.retain_mut(|w| place(&mut w.a) & place(&mut w.b));
            }
            (p.kind, p.legs) = (Kind::Own(new), names);
        }
        wires - self.wires.len()
    }
}

impl Design {
    pub fn legs(&self) -> usize {
        self.spec.terminals.len()
    }

    /// Whether it turns a shaft, which can have a wheel.
    pub fn is_motor(&self) -> bool {
        self.verilog.as_ref().is_some_and(Verilog::is_motor)
    }

    /// What a module notices of the surroundings, with the dials for that.
    pub fn feels(&self) -> Vec<(verilog::Feel, usize)> {
        self.verilog.as_ref().map_or(Vec::new(), |v| v.feels().collect())
    }

    pub fn names(&self) -> Vec<String> {
        self.spec.terminals.iter().map(|t| t.0.to_string()).collect()
    }

    pub fn has_capacitor(&self) -> bool {
        self.elements.iter().any(|e| matches!(e.what, What::Capacitor { .. }))
    }

    /// Whether the part has the power it needs. One that does not say always has it.
    pub fn powered(&self, shown: &Shown) -> bool {
        self.power.as_ref().is_none_or(|p| shown.volts.get(p.plus).is_some_and(|v| *v >= p.least - 0.01))
    }

    /// The line under the part while the simulation runs.
    pub fn read_out(&self, p: &Part, shown: &Shown) -> Option<String> {
        if !self.powered(shown) {
            return Some("no power".into());
        }
        if let (Some(v), Kind::Own(own)) = (&self.verilog, self.spec.kind) {
            return v.reading(own, shown);
        }
        let dials = settings(p);
        self.reading.as_ref().map(|t| t.show(&shown.values(&dials)))
    }
}

/// The dials of a part, as formulas read them.
pub fn settings(p: &Part) -> Vec<f64> {
    p.dials().iter().map(|d| d.1).collect()
}

/// What a new file for this part begins with.
pub fn first_text(id: &str) -> String {
    if verilog::language(id).is_some() { verilog::example(id) } else { EXAMPLE.into() }
}

/// A part to begin with. Its comments explain the format.
pub const EXAMPLE: &str = include_str!("own/example.toml");

/// The format, for people and for assistants.
pub const FORMAT: &str = include_str!("../../../docs/parts.md");

/// Makes the file of a new part with a free name, and returns the name.
pub fn create(root: &Path, text: &str, wanted: &str) -> anyhow::Result<String> {
    disk::create_dir_all(root.join(FOLDER))?;
    let id = (1..).map(|i| if i == 1 { wanted.to_string() } else { format!("{wanted}-{i}") })
        .find(|id| disk::metadata(root.join(path(id))).is_err()).expect("some number is free");
    anyhow::ensure!(is_id(&id), "{id} cannot be the name of a part. Use small letters, digits and -.");
    disk::write(root.join(path(&id)), text)?;
    Ok(id)
}

#[cfg(test)]
mod tests;
