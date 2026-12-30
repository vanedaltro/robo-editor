//! Schematics: parts, wires and names on sheets, for simulation with SPICE.
//!
//! This is separate from the breadboard in `circuit.rs`, which shows real parts around an
//! ESP32. Front ends use [`Editor`] to change a schematic, [`Library`] to draw its symbols,
//! [`netlist`] for the SPICE text beside it and [`crate::spice`] to simulate that. See
//! docs/schematic-api.md.
//!
//! Places are on a grid of whole numbers, with y pointing down. A pin, wire or name connects
//! with whatever touches it: the end of a wire on another wire is a junction, while two wires
//! that only cross are not connected. [`LabelKind::Junction`] is one that somebody put there.

pub mod apply;
pub mod bench;
pub mod block;
pub mod build;
pub mod check;
pub mod draw;
pub mod edit;
pub mod editor;
pub mod examples;
pub mod flatten;
pub mod from_kicad;
pub mod import;
pub mod kicad;
pub mod models;
pub mod nets;
pub mod netlist;
pub mod route;
pub mod symbols;
pub mod typed;

pub use apply::apply;
pub use bench::from_circuit;
pub use build::{Built, to_circuit};
pub use check::{Finding, check};
pub use editor::Editor;
pub use from_kicad::import_kicad;
pub use import::{files_with_parts, import};
pub use netlist::{Netlist, Target, netlist};
pub use nets::{Connections, connections};
pub use symbols::{Library, Symbol};

use crate::disk;
use crate::spice::Analysis;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The ending of schematic files.
pub const EXTENSION: &str = "schem";
/// Higher than this was written by a newer Solder.
const FORMAT: u32 = 4;

/// A place on the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "[i32; 2]", into = "[i32; 2]")]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

pub const fn pt(x: i32, y: i32) -> Point {
    Point { x, y }
}

impl From<[i32; 2]> for Point {
    fn from([x, y]: [i32; 2]) -> Self {
        // Far beyond any drawing, so that sums cannot overflow.
        pt(x.clamp(-FAR, FAR), y.clamp(-FAR, FAR))
    }
}
const FAR: i32 = 1 << 24;

impl From<Point> for [i32; 2] {
    fn from(p: Point) -> Self {
        [p.x, p.y]
    }
}
impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        pt(self.x + o.x, self.y + o.y)
    }
}
impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        pt(self.x - o.x, self.y - o.y)
    }
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}
fn is_false(b: &bool) -> bool {
    !b
}

/// A part: a symbol at a place, with its name and values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Unique in the whole schematic, also among wires and labels.
    pub id: u32,
    /// See [`Library::get`]: `resistor`, `sheet:filter` or `sub:LM358`.
    pub symbol: String,
    /// The reference, such as `R1`.
    pub name: String,
    /// The main value, model or expression, as typed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// The other values. Those that are not here have the usual value of the symbol.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    pub at: Point,
    /// Quarter turns clockwise, 0 to 3. A mirrored part is mirrored left to right first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turn: u8,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mirror: bool,
}

impl Part {
    /// Where a place of the symbol lies on the sheet.
    pub fn place(&self, p: Point) -> Point {
        let (x, y) = self.turned(p.x as f32, p.y as f32);
        self.at + pt(x as i32, y as i32)
    }
    /// Turns and mirrors a place of the symbol, without moving it.
    pub fn turned(&self, x: f32, y: f32) -> (f32, f32) {
        let x = if self.mirror { -x } else { x };
        match self.turn % 4 {
            0 => (x, y),
            1 => (-y, x),
            2 => (-x, -y),
            _ => (y, -x),
        }
    }
    /// The places of its pins, in the order of the symbol.
    pub fn pins(&self, symbol: &Symbol) -> impl Iterator<Item = Point> {
        symbol.pins.iter().map(|p| self.place(p.at))
    }
}

/// A straight piece of wire, along the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    pub id: u32,
    pub from: Point,
    pub to: Point,
}

impl Wire {
    pub fn level(&self) -> bool {
        self.from.y == self.to.y
    }
    /// Whether a place is on the wire, ends included.
    pub fn touches(&self, p: Point) -> bool {
        let between = |a: i32, b: i32, v: i32| a.min(b) <= v && v <= a.max(b);
        between(self.from.x, self.to.x, p.x) && between(self.from.y, self.to.y, p.y)
    }
    pub fn ends_at(&self, p: Point) -> bool {
        self.from == p || self.to == p
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelKind {
    /// Names the net on this sheet. The same name twice joins both places.
    #[default]
    Net,
    /// The net 0. Its text does not count.
    Ground,
    /// A supply such as `+5V`, the same net on every sheet.
    Power,
    /// A connection to the outside when this sheet is used as a part.
    Input,
    Output,
    Port,
    /// No name, only a dot on a wire. Where two wires cross it connects them.
    Junction,
}

impl LabelKind {
    /// Whether its text says something.
    pub fn has_text(self) -> bool {
        !matches!(self, LabelKind::Ground | LabelKind::Junction)
    }
    pub fn is_port(self) -> bool {
        matches!(self, LabelKind::Input | LabelKind::Output | LabelKind::Port)
    }
}

/// Names the net that it touches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: u32,
    #[serde(default)]
    pub kind: LabelKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub at: Point,
    /// Which way it points, in quarter turns. Has no meaning for the circuit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turn: u8,
}

/// Text for people.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: u32,
    pub text: String,
    pub at: Point,
}

/// Lines of SPICE that belong to the sheet, such as `.model` or `.param`. In a sheet used
/// as a part they count inside its subcircuit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Directive {
    pub id: u32,
    pub text: String,
    pub at: Point,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub parts: Vec<Part>,
    pub wires: Vec<Wire>,
    pub labels: Vec<Label>,
    pub directives: Vec<Directive>,
    pub notes: Vec<Note>,
}

impl Sheet {
    pub fn named(name: &str) -> Self {
        Self { name: name.into(), ..Self::default() }
    }
    pub fn part(&self, id: u32) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }
    /// By its reference, in any case.
    pub fn part_named(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }
    pub fn wire(&self, id: u32) -> Option<&Wire> {
        self.wires.iter().find(|w| w.id == id)
    }
    pub fn label(&self, id: u32) -> Option<&Label> {
        self.labels.iter().find(|l| l.id == id)
    }
    /// The dot that somebody put at this place.
    pub fn junction(&self, at: Point) -> Option<&Label> {
        self.labels.iter().find(|l| l.kind == LabelKind::Junction && l.at == at)
    }
    /// The ids of everything on it.
    pub fn ids(&self) -> impl Iterator<Item = u32> {
        self.parts
            .iter()
            .map(|p| p.id)
            .chain(self.wires.iter().map(|w| w.id))
            .chain(self.labels.iter().map(|l| l.id))
            .chain(self.directives.iter().map(|d| d.id))
            .chain(self.notes.iter().map(|n| n.id))
    }
    pub fn is_empty(&self) -> bool {
        self.ids().next().is_none()
    }
    /// The names a parent sheet connects to, in reading order: inputs, then outputs, then the rest.
    pub fn ports(&self) -> Vec<(&str, LabelKind)> {
        let mut found: Vec<&Label> = self.labels.iter().filter(|l| l.kind.is_port() && !l.text.trim().is_empty()).collect();
        found.sort_by_key(|l| (l.kind != LabelKind::Input, l.kind != LabelKind::Output, l.at.y, l.at.x));
        let mut out: Vec<(&str, LabelKind)> = Vec::new();
        for l in found {
            if !out.iter().any(|(n, _)| n.eq_ignore_ascii_case(l.text.trim())) {
                out.push((l.text.trim(), l.kind));
            }
        }
        out
    }
}

/// An analysis of the schematic. The others are kept, but not run.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub analysis: Analysis,
    pub on: bool,
}

/// A symbol made from a subcircuit or a Verilog-A module, kept in the schematic so that
/// it can be drawn without that file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imported {
    pub name: String,
    pub pins: Vec<String>,
    /// Parameters with their usual values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<(String, String)>,
    /// The file that has it, seen from the schematic. Empty if a directive has it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// A Verilog-A module and not a `.subckt`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub module: bool,
    /// Where its pins are, if another program drew it. Otherwise they stand in two rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Point>,
    /// Left, top, right and bottom of its box then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<[i32; 4]>,
}

impl Imported {
    /// What [`Part::symbol`] says for it.
    pub fn id(&self) -> String {
        format!("{}:{}", if self.module { "va" } else { "sub" }, self.name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schematic {
    pub title: String,
    pub analyses: Vec<Setup>,
    pub symbols: Vec<Imported>,
    /// The first is the circuit. The others count where a part `sheet:NAME` uses them.
    /// There is always one.
    pub sheets: Vec<Sheet>,
    /// It runs beside the program of its project. See [`crate::beside`].
    pub beside: bool,
}

impl Default for Schematic {
    fn default() -> Self {
        Self { title: String::new(), analyses: Vec::new(), symbols: Vec::new(), sheets: vec![Sheet::named("Main")], beside: false }
    }
}

impl Schematic {
    /// The lowest id that is free in all sheets, with everything above it.
    pub fn next_id(&self) -> u32 {
        self.sheets.iter().flat_map(Sheet::ids).max().map_or(1, |n| n + 1)
    }
    pub fn sheet_named(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }
    /// The sheet and part with this id.
    pub fn part(&self, id: u32) -> Option<(usize, &Part)> {
        self.sheets.iter().enumerate().find_map(|(i, s)| Some((i, s.part(id)?)))
    }

    /// The text of a `.schem` file: JSON with one line for each part and wire, always in the
    /// same order, so that version control shows what changed.
    pub fn to_text(&self) -> String {
        fn list<T: Serialize>(out: &mut String, indent: &str, name: &str, items: &[T], last: bool) {
            let comma = if last { "" } else { "," };
            if items.is_empty() {
                out.push_str(&format!("{indent}\"{name}\": []{comma}\n"));
                return;
            }
            out.push_str(&format!("{indent}\"{name}\": [\n"));
            for (i, item) in items.iter().enumerate() {
                let line = serde_json::to_string(item).expect("plain data");
                out.push_str(&format!("{indent}  {line}{}\n", if i + 1 < items.len() { "," } else { "" }));
            }
            out.push_str(&format!("{indent}]{comma}\n"));
        }
        let text = |t: &str| serde_json::to_string(t).expect("text");
        // Older versions of Solder can read it as long as nothing in it is new to them.
        let buses = self.sheets.iter().any(|s| s.parts.iter().any(|p| p.symbol.starts_with(symbols::BUSES)) || s.labels.iter().any(|l| nets::vector(&l.text).is_some()));
        let format = if buses { FORMAT } else if self.symbols.iter().any(|s| !s.places.is_empty()) { 3 } else if self.sheets.iter().flat_map(|s| &s.labels).any(|l| l.kind == LabelKind::Junction) { 2 } else { 1 };
        let mut out = format!("{{\n  \"solder_schematic\": {format},\n  \"title\": {},\n", text(&self.title));
        let analyses: Vec<String> = self.analyses.iter().map(|s| format!("{}{}", if s.on { "" } else { "* " }, s.analysis)).collect();
        list(&mut out, "  ", "analyses", &analyses, false);
        if self.beside {
            out.push_str("  \"with_program\": true,\n");
        }
        if !self.symbols.is_empty() {
            list(&mut out, "  ", "symbols", &self.symbols, false);
        }
        out.push_str("  \"sheets\": [\n");
        for (i, s) in self.sheets.iter().enumerate() {
            out.push_str(&format!("    {{\n      \"name\": {},\n", text(&s.name)));
            let indent = "      ";
            // By id, and not by when they were touched last.
            macro_rules! sorted {
                ($($name:ident $last:literal)*) => { $(
                    let mut items: Vec<_> = s.$name.iter().collect();
                    items.sort_by_key(|x| x.id);
                    list(&mut out, indent, stringify!($name), &items, $last);
                )* };
            }
            sorted!(parts false wires false labels false directives false notes true);
            out.push_str(if i + 1 < self.sheets.len() { "    },\n" } else { "    }\n" });
        }
        out.push_str("  ]\n}\n");
        out
    }

    pub fn from_text(text: &str) -> Result<Self> {
        #[derive(Deserialize)]
        struct File {
            solder_schematic: u32,
            #[serde(default)]
            title: String,
            #[serde(default)]
            analyses: Vec<String>,
            #[serde(default)]
            symbols: Vec<Imported>,
            #[serde(default)]
            sheets: Vec<FileSheet>,
            #[serde(default)]
            with_program: bool,
        }
        #[derive(Deserialize)]
        #[serde(default)]
        #[derive(Default)]
        struct FileSheet {
            name: String,
            parts: Vec<Part>,
            wires: Vec<Wire>,
            labels: Vec<Label>,
            directives: Vec<Directive>,
            notes: Vec<Note>,
        }
        // A version from the future can have anything else in it, so this comes first.
        #[derive(Deserialize)]
        struct Head {
            solder_schematic: u32,
        }
        let head: Head = serde_json::from_str(text).context("this is not a schematic of Solder, or it is damaged")?;
        if head.solder_schematic > FORMAT {
            bail!("a newer version of Solder made this schematic. Update Solder to open it");
        }
        let file: File = serde_json::from_str(text).context("the schematic is damaged")?;
        debug_assert_eq!(file.solder_schematic, head.solder_schematic);
        let analyses = file
            .analyses
            .iter()
            .map(|line| {
                let (on, line) = line.strip_prefix('*').map_or((true, line.as_str()), |l| (false, l));
                Ok(Setup { analysis: Analysis::parse(line.trim()).map_err(anyhow::Error::msg)?, on })
            })
            .collect::<Result<_>>()?;
        let sheets = file.sheets.into_iter().map(|s| Sheet { name: s.name, parts: s.parts, wires: s.wires, labels: s.labels, directives: s.directives, notes: s.notes }).collect();
        let mut out = Self { title: file.title, analyses, symbols: file.symbols, sheets, beside: file.with_program };
        if out.sheets.is_empty() {
            out.sheets.push(Sheet::named("Main"));
        }
        out.repair();
        Ok(out)
    }

    /// Mends what a merge or another program can leave: ids that are there twice, wires that
    /// are slanted or have no length, and turns beyond a circle.
    fn repair(&mut self) {
        let mut next = self.next_id();
        let mut seen = std::collections::HashSet::new();
        let mut own = |id: &mut u32| {
            if *id == 0 || !seen.insert(*id) {
                *id = next;
                seen.insert(next);
                next += 1;
            }
        };
        for s in &mut self.sheets {
            s.parts.iter_mut().for_each(|p| {
                own(&mut p.id);
                p.turn %= 4;
            });
            let slanted: Vec<Wire> = s.wires.iter().filter(|w| w.from.x != w.to.x && w.from.y != w.to.y).copied().collect();
            for w in slanted {
                let corner = pt(w.to.x, w.from.y);
                s.wires.push(Wire { id: 0, from: corner, to: w.to });
                if let Some(first) = s.wires.iter_mut().find(|o| **o == w) {
                    first.to = corner;
                }
            }
            s.wires.retain(|w| w.from != w.to);
            s.wires.iter_mut().for_each(|w| own(&mut w.id));
            s.labels.iter_mut().for_each(|l| own(&mut l.id));
            s.directives.iter_mut().for_each(|d| own(&mut d.id));
            s.notes.iter_mut().for_each(|n| own(&mut n.id));
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = disk::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
        Self::from_text(&text).with_context(|| format!("could not open {}", path.display()))
    }

    /// Writes beside the file first, so that a full disk does not cost the old version.
    #[cfg(not(target_family = "wasm"))]
    pub fn save(&self, path: &Path) -> Result<()> {
        // A link stays a link.
        let path = &disk::canonicalize(path).unwrap_or_else(|_| path.into());
        let name = path.file_name().context("give the schematic a file name")?.to_string_lossy();
        let beside = path.with_file_name(format!(".{name}.new"));
        disk::write(&beside, self.to_text()).and_then(|()| disk::rename(&beside, path)).with_context(|| {
            let _ = disk::remove_file(&beside);
            format!("could not write {}", path.display())
        })
    }
    #[cfg(target_family = "wasm")]
    pub fn save(&self, path: &Path) -> Result<()> {
        disk::write(path, self.to_text()).with_context(|| format!("could not write {}", path.display()))
    }
}

#[cfg(test)]
mod bus_tests;
#[cfg(test)]
mod tests;
