//! Writes a schematic as SPICE, and remembers which part of the text is which part of the
//! drawing. Fast enough to run after every edit.

use super::nets::{vector, width, word};
use super::symbols::FieldKind;
use super::{Connections, Library, Part, Schematic, Symbol, connections, models};
use crate::spice::{Operating, Problem, parse, value};
use std::collections::{HashMap, HashSet};

/// What a piece of the text stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Title,
    Part(u32),
    /// The net with this index in [`Netlist::connections`] of the sheet.
    Net { sheet: usize, net: usize },
    /// A field of a part, by its index in [`Symbol::fields`].
    Field { part: u32, field: usize },
    Directive(u32),
    Analysis(usize),
    /// The start and end of the subcircuit that a sheet becomes.
    Sheet(usize),
    /// The line that brings in the file of an imported symbol.
    Imported(usize),
    /// A model that comes with Solder.
    Model,
}

/// Bytes `start..end` of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub target: Target,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// What the whole line is about. Empty lines and headings have none.
    pub target: Option<Target>,
    pub spans: Vec<Span>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Netlist {
    pub text: String,
    /// One for each line of the text.
    pub lines: Vec<Line>,
    /// For each sheet, also those that are not used.
    pub connections: Vec<Connections>,
    /// The name of each part in SPICE, such as `XU1` for `U1`.
    names: HashMap<u32, String>,
    /// The sheet of each part, and the one that a part `sheet:NAME` stands for.
    homes: HashMap<u32, (usize, Option<usize>)>,
}

impl Netlist {
    /// The target of a place in the text: the net or field under the cursor, or else what the line is about.
    pub fn at(&self, line: usize, column: usize) -> Option<Target> {
        let l = self.lines.get(line)?;
        l.spans.iter().find(|s| s.start <= column && column < s.end).map(|s| s.target).or(l.target)
    }
    pub fn at_line(&self, line: usize) -> Option<Target> {
        self.lines.get(line)?.target
    }
    /// Every piece of the text that is about a target: whole lines for parts and directives,
    /// words for nets and fields.
    pub fn find(&self, target: Target) -> Vec<(usize, Span)> {
        let mut out = Vec::new();
        for ((i, l), text) in self.lines.iter().enumerate().zip(self.text.lines()) {
            if l.target == Some(target) {
                out.push((i, Span { start: 0, end: text.len(), target }));
            }
            out.extend(l.spans.iter().filter(|s| s.target == target).map(|s| (i, *s)));
        }
        out
    }
    pub fn net_name(&self, sheet: usize, net: usize) -> &str {
        self.connections.get(sheet).and_then(|c| c.nets.get(net)).map_or("", |n| &n.name)
    }

    /// The part with a name in SPICE. Also understands ngspice's names inside subcircuits, such
    /// as `r.x1.r2` or `x1.r2`.
    pub fn part_named(&self, name: &str) -> Option<u32> {
        let mut path: Vec<&str> = name.split('.').collect();
        if path.len() > 2 && path[0].len() == 1 {
            path.remove(0);
        }
        let mut sheet = 0;
        let mut found = None;
        for name in path {
            let id = self.names.iter().filter(|(id, n)| self.homes[id].0 == sheet && n.eq_ignore_ascii_case(name)).map(|(id, _)| *id).min()?;
            found = Some(id);
            // Inside a subcircuit that is not a sheet, the part around it is the answer.
            match self.homes[&id].1 {
                Some(inner) => sheet = inner,
                None => break,
            }
        }
        found
    }
    pub fn spice_name(&self, part: u32) -> Option<&str> {
        self.names.get(&part).map(String::as_str)
    }
    /// The current through a part of the main sheet at rest: from its first pin through it, or
    /// into its collector or drain.
    pub fn current(&self, op: &Operating, part: u32) -> Option<f64> {
        op.current(self.spice_name(part)?)
    }
    /// Where a problem of a simulation belongs in the drawing.
    pub fn trace(&self, p: &Problem) -> Option<Target> {
        let by_line = p.line.and_then(|l| self.at_line(l)).filter(|t| *t != Target::Model);
        by_line.or_else(|| {
            let name = p.name.as_deref()?;
            self.part_named(name).map(Target::Part).or_else(|| {
                let net = self.connections.first()?.nets.iter().position(|n| n.name.eq_ignore_ascii_case(name))?;
                Some(Target::Net { sheet: 0, net })
            })
        })
    }
}

/// A piece of [`super::symbols::Spice::form`], read once for each kind of symbol.
enum Piece {
    Word(String),
    Field(Option<usize>, String),
    /// Left out as a whole while its field is empty.
    Optional(Vec<Piece>),
    Rest,
}

fn pieces(form: &str, symbol: &Symbol) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut rest = form;
    while let Some(c) = rest.chars().next() {
        let close = match c {
            '[' => ']',
            '{' => '}',
            _ => {
                let end = rest.find(['[', '{']).unwrap_or(rest.len());
                out.push(Piece::Word(rest[..end].into()));
                rest = &rest[end..];
                continue;
            }
        };
        let end = rest.find(close).unwrap_or(rest.len() - 1);
        let inner = &rest[1..end];
        rest = &rest[end + 1..];
        out.push(match (c, inner) {
            ('[', _) => Piece::Optional(pieces(inner, symbol)),
            (_, "*") => Piece::Rest,
            _ => Piece::Field(symbol.fields.iter().position(|f| f.key == inner), inner.into()),
        });
    }
    out
}

/// The name of a part in SPICE. Its first letter says what it is, so `LED1` becomes `DLED1`.
pub(crate) fn spice_name(letter: char, name: &str) -> String {
    let name = word(name);
    if name.starts_with([letter, letter.to_ascii_lowercase()]) { name } else { format!("{letter}{name}") }
}

/// Models and subcircuits that directives define, by name in small letters, with the model's type.
pub(crate) fn defined(schematic: &Schematic) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for d in schematic.sheets.iter().flat_map(|s| &s.directives) {
        if !d.text.contains('.') {
            continue;
        }
        for c in parse::cards(&d.text, false) {
            match c.word().as_str() {
                ".model" => out.extend(parse::model(&c.text).map(|m| (m.name.to_lowercase(), m.kind))),
                ".subckt" | ".macro" => out.extend(parse::subcircuit(&c.text).map(|s| (s.name.to_lowercase(), "x".into()))),
                _ => {}
            }
        }
    }
    out
}

struct Writer<'a> {
    out: Netlist,
    /// Where the current line starts in the text.
    start: usize,
    line: Line,
    library: &'a Library,
    forms: HashMap<&'a str, Vec<Piece>>,
    defined: HashMap<String, String>,
    used: Vec<String>,
}

impl<'a> Writer<'a> {
    fn put(&mut self, text: &str) {
        self.out.text.push_str(text);
    }
    fn mark(&mut self, text: &str, target: Target) {
        let start = self.out.text.len() - self.start;
        self.put(text);
        self.line.spans.push(Span { start, end: start + text.len(), target });
    }
    fn end(&mut self, target: Option<Target>) {
        self.out.text.push('\n');
        self.start = self.out.text.len();
        self.out.lines.push(Line { target, spans: std::mem::take(&mut self.line.spans) });
    }
    fn whole(&mut self, text: &str, target: Option<Target>) {
        self.put(text);
        self.end(target);
    }
    fn heading(&mut self, text: &str) {
        self.end(None);
        self.whole(&format!("* {text}"), None);
    }

    /// A field as SPICE reads it.
    fn value(&self, symbol: &Symbol, field: Option<usize>, key: &str, part: &Part) -> String {
        let raw = symbol.get(part, key);
        let raw = match field.map(|f| &symbol.fields[f].kind) {
            Some(FieldKind::Choice(c)) => return c.iter().find(|(shown, _)| shown.eq_ignore_ascii_case(raw)).map_or(raw, |c| c.1).to_string(),
            Some(FieldKind::Number) => {
                let v = value::clean(raw);
                // An expression needs braces, but the name of a model must not have them.
                let plain = v.is_empty() || v.starts_with(['{', '\'']) || value::parse(&v).is_some() || self.defined.contains_key(&v.to_lowercase());
                if plain { v } else { format!("{{{v}}}") }
            }
            _ => raw.to_string(),
        };
        if raw.contains(char::is_control) { raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect() } else { raw }
    }

    fn write_pieces(&mut self, pieces: &[Piece], symbol: &Symbol, part: &Part) {
        for p in pieces {
            match p {
                Piece::Word(w) => self.put(w),
                Piece::Field(f, key) => {
                    let v = self.value(symbol, *f, key, part);
                    match f {
                        Some(field) => self.mark(&v, Target::Field { part: part.id, field: *field }),
                        None => self.put(&v),
                    }
                }
                Piece::Optional(inner) => {
                    let empty = inner.iter().any(|p| matches!(p, Piece::Field(_, key) if symbol.get(part, key).is_empty()));
                    if !empty {
                        self.write_pieces(inner, symbol, part);
                    }
                }
                Piece::Rest => {
                    let mut first = true;
                    for (k, v) in part.params.iter().filter(|(k, v)| !v.trim().is_empty() && !symbol.spice.form.contains(&format!("{{{k}}}"))) {
                        if !std::mem::take(&mut first) {
                            self.put(" ");
                        }
                        self.put(&word(k));
                        self.put("=");
                        let field = symbol.fields.iter().position(|f| f.key == *k);
                        self.mark(&value::clean(v), field.map_or(Target::Part(part.id), |field| Target::Field { part: part.id, field }));
                    }
                }
            }
        }
    }

    fn part(&mut self, part: &Part, symbol: &'a Symbol, sheet: usize, wired: &Connections) {
        let spice = &symbol.spice;
        let mut nodes = spice.nodes.clone();
        let mut letter = spice.letter;
        let model = symbol.fields.iter().find(|f| matches!(f.kind, FieldKind::Model(_))).map(|_| word(symbol.get(part, "value")));
        if let Some(m) = &model {
            let kind = self.defined.get(&m.to_lowercase());
            if kind.is_some_and(|k| k == "x") {
                // The maker of a part often gives a subcircuit instead of a model.
                letter = 'X';
            }
            let power = || models::find(m).is_some_and(|m| m.text.contains(" VDMOS("));
            if letter == 'X' || spice.letter == 'M' && kind.map_or_else(power, |k| k == "vdmos") {
                // These have no pin for the bulk.
                let mut seen = HashSet::new();
                nodes.retain(|n| seen.insert(*n));
            }
            self.used.push(m.clone());
        } else if letter == 'X' && let Some(name) = spice.form.split(' ').next() {
            self.used.push(name.into());
        }
        let name = spice_name(letter, &part.name);
        self.mark(&name, Target::Part(part.id));
        for n in nodes {
            for net in wired.nodes(part.id, n, symbol.pins.get(n).map_or(1, |p| width(&p.name))) {
                self.put(" ");
                match net {
                    Some(net) => self.mark(&wired.nets[net].name, Target::Net { sheet, net }),
                    None => self.put("0"),
                }
            }
        }
        self.put(" ");
        if let Some(module) = &spice.module {
            // ngspice takes the parameters of a module from its model, so each part has its own.
            let own = format!("{name}_model");
            self.put(&own);
            self.trim();
            self.end(Some(Target::Part(part.id)));
            self.put(&format!(".model {own} {module} "));
            static ALL: &[Piece] = &[Piece::Rest];
            self.put("(");
            self.write_pieces(ALL, symbol, part);
            self.put(")");
        } else {
            let forms = std::mem::take(&mut self.forms);
            if let Some(p) = forms.get(symbol.id.as_str()) {
                self.write_pieces(p, symbol, part);
            }
            self.forms = forms;
        }
        self.trim();
        self.end(Some(Target::Part(part.id)));
        self.out.names.insert(part.id, name);
    }

    /// Fields that were left out can leave spaces.
    fn trim(&mut self) {
        let end = self.out.text.trim_end_matches(' ').len();
        self.out.text.truncate(end.max(self.start));
    }

    fn sheet(&mut self, schematic: &Schematic, i: usize) {
        let library = self.library;
        let wired = std::mem::take(&mut self.out.connections[i]);
        let sheet = &schematic.sheets[i];
        let mut parts: Vec<&Part> = sheet.parts.iter().collect();
        // Like parts together, in the order people count: R2 before R10.
        parts.sort_by_cached_key(|p| (library.get(&p.symbol).map_or('?', |s| s.spice.letter), natural(&p.name), p.id));
        for p in parts {
            let inner = p.symbol.strip_prefix("sheet:").and_then(|n| schematic.sheet_named(n));
            self.out.homes.insert(p.id, (i, inner));
            match library.get(&p.symbol) {
                Some(symbol) => {
                    self.forms.entry(symbol.id.as_str()).or_insert_with(|| pieces(&symbol.spice.form, symbol));
                    self.part(p, symbol, i, &wired);
                }
                // `check` reports it.
                None => {
                    self.out.names.insert(p.id, word(&p.name));
                    self.whole(&format!("* {} has the unknown symbol {}", word(&p.name), word(&p.symbol)), Some(Target::Part(p.id)));
                }
            }
        }
        for d in &sheet.directives {
            let mut inside = 0i32;
            for l in d.text.lines() {
                let t = l.trim();
                inside += i32::from(parse::starts(t, ".subckt")) - i32::from(parse::starts(t, ".ends"));
                // Anything after it would be lost.
                if t.eq_ignore_ascii_case(".end") || inside < 0 {
                    continue;
                }
                self.whole(l.trim_end(), Some(Target::Directive(d.id)));
            }
        }
        self.out.connections[i] = wired;
    }
}

/// Splits a name into letters and number.
pub(crate) fn natural(name: &str) -> (String, u64) {
    let cut = name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (name[..cut].to_lowercase(), name[cut..].parse().unwrap_or(0))
}

/// Sheets that the main one uses, the innermost first.
fn used_sheets(schematic: &Schematic) -> Vec<usize> {
    fn visit(s: &Schematic, i: usize, seen: &mut Vec<usize>, out: &mut Vec<usize>) {
        if seen.contains(&i) {
            return;
        }
        seen.push(i);
        for p in &s.sheets[i].parts {
            if let Some(n) = p.symbol.strip_prefix("sheet:").and_then(|n| s.sheet_named(n)) {
                visit(s, n, seen, out);
            }
        }
        out.push(i);
    }
    let (mut seen, mut out) = (Vec::new(), Vec::new());
    visit(schematic, 0, &mut seen, &mut out);
    out.retain(|i| *i != 0);
    out
}

/// The schematic as SPICE. Never fails: what is not complete yet is written as far as it is
/// known, and [`super::check`] says what is missing.
pub fn netlist(schematic: &Schematic) -> Netlist {
    netlist_with(schematic, &Library::of(schematic))
}

/// The same with a library that is there already.
pub fn netlist_with(schematic: &Schematic, library: &Library) -> Netlist {
    let mut w = Writer {
        out: Netlist { connections: schematic.sheets.iter().map(|s| connections(s, library)).collect(), ..Netlist::default() },
        start: 0,
        line: Line::default(),
        library,
        forms: HashMap::new(),
        defined: defined(schematic),
        used: Vec::new(),
    };
    let title = schematic.title.lines().next().unwrap_or("").trim();
    w.whole(&format!("* {}", if title.is_empty() { "Untitled" } else { title }), Some(Target::Title));
    let inner = used_sheets(schematic);
    // A supply is one net on every sheet, which SPICE only knows when it is told.
    if !inner.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for i in inner.iter().chain([&0]) {
            for n in w.out.connections[*i].nets.iter().filter(|n| n.global && n.name != "0") {
                if !names.iter().any(|x| x.eq_ignore_ascii_case(&n.name)) {
                    names.push(n.name.clone());
                }
            }
        }
        if !names.is_empty() {
            w.whole(&format!(".global {}", names.join(" ")), None);
        }
    }
    let mut files: HashSet<&str> = HashSet::new();
    for (i, s) in schematic.symbols.iter().enumerate() {
        if !s.file.is_empty() && files.insert(&s.file) {
            w.whole(&format!("{} \"{}\"", if s.module { ".hdl" } else { ".include" }, s.file.replace(['"', '\n', '\r'], "")), Some(Target::Imported(i)));
        }
    }
    for i in inner {
        let sheet = &schematic.sheets[i];
        w.end(None);
        w.put(&format!(".subckt {}", word(&sheet.name)));
        for port in sheet.ports().into_iter().flat_map(|(p, _)| vector(p).unwrap_or_else(|| vec![p.into()])) {
            let name = word(&port);
            // Two names on one net are still one net, and SPICE needs the one that is used inside.
            let net = w.out.connections[i].nets.iter().position(|n| n.bits.is_empty() && (n.name.eq_ignore_ascii_case(&name) || n.also.iter().any(|a| a.eq_ignore_ascii_case(&name))));
            w.put(" ");
            match net {
                Some(net) => {
                    let name = w.out.connections[i].nets[net].name.clone();
                    w.mark(&name, Target::Net { sheet: i, net });
                }
                None => w.put(&name),
            }
        }
        w.end(Some(Target::Sheet(i)));
        w.sheet(schematic, i);
        w.whole(&format!(".ends {}", word(&sheet.name)), Some(Target::Sheet(i)));
    }
    w.end(None);
    w.sheet(schematic, 0);

    let mut seen = HashSet::new();
    let known: Vec<_> = std::mem::take(&mut w.used)
        .into_iter()
        .filter(|m| !w.defined.contains_key(&m.to_lowercase()) && seen.insert(m.to_lowercase()))
        .filter_map(|m| models::find(&m))
        .collect();
    if !known.is_empty() {
        w.heading("Models that come with Solder");
        for m in known {
            m.text.lines().for_each(|l| w.whole(l, Some(Target::Model)));
        }
    }
    if !schematic.analyses.is_empty() {
        w.end(None);
        for (i, s) in schematic.analyses.iter().enumerate() {
            w.whole(&format!("{}{}", if s.on { "" } else { "* " }, s.analysis), Some(Target::Analysis(i)));
        }
    }
    w.whole(".end", None);
    // The parts of unused sheets still have names and homes.
    for (i, s) in schematic.sheets.iter().enumerate() {
        for p in &s.parts {
            w.out.homes.entry(p.id).or_insert((i, None));
            w.out.names.entry(p.id).or_insert_with(|| spice_name(library.get(&p.symbol).map_or('X', |s| s.spice.letter), &p.name));
        }
    }
    w.out
}
