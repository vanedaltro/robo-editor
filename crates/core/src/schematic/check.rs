//! Finds mistakes that a simulation would only report in its own words, or not at all.

use super::netlist::defined;
use super::symbols::FieldKind;
use super::nets::{Net, vector, width};
use super::{LabelKind, Library, Netlist, Part, Point, Schematic, Symbol, models, netlist};
use crate::pins::Severity;
use crate::spice::{Analysis, parse, value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    UnknownSymbol,
    DuplicateName,
    MissingName,
    Value,
    MissingModel,
    MissingPart,
    FloatingPin,
    OnePin,
    LooseWire,
    LooseLabel,
    NoGround,
    NoPathToGround,
    ShortedSource,
    ShortedPart,
    BusWidth,
    ParallelSources,
    TwoNames,
    SheetInItself,
    Directive,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub rule: Rule,
    pub severity: Severity,
    /// In plain words, with what to do.
    pub message: String,
    pub sheet: usize,
    /// Where to look.
    pub at: Option<Point>,
    /// The parts, wires and labels it is about.
    pub ids: Vec<u32>,
}

/// All mistakes, errors first.
pub fn check(schematic: &Schematic) -> Vec<Finding> {
    let library = Library::of(schematic);
    let netlist = netlist::netlist_with(schematic, &library);
    check_with(schematic, &library, &netlist)
}

/// The same with a netlist that is there already.
pub fn check_with(schematic: &Schematic, library: &Library, netlist: &Netlist) -> Vec<Finding> {
    let mut c = Checker { schematic, library, netlist, out: Vec::new(), known: defined(schematic), params: HashSet::new(), open_ended: false, sheet: 0 };
    c.directives();
    for sheet in 0..schematic.sheets.len() {
        c.sheet = sheet;
        c.names();
        for p in &schematic.sheets[sheet].parts {
            c.part(p);
        }
        c.nets();
        c.sources();
    }
    c.circles();
    c.out.sort_by_key(|f| (f.severity, f.sheet));
    c.out
}

struct Checker<'a> {
    schematic: &'a Schematic,
    library: &'a Library,
    netlist: &'a Netlist,
    out: Vec<Finding>,
    known: HashMap<String, String>,
    params: HashSet<String>,
    /// An included file can define more.
    open_ended: bool,
    sheet: usize,
}

impl Checker<'_> {
    fn add(&mut self, rule: Rule, severity: Severity, message: String, at: Option<Point>, ids: Vec<u32>) {
        self.out.push(Finding { rule, severity, message, sheet: self.sheet, at, ids });
    }
    fn error(&mut self, rule: Rule, message: String, at: Option<Point>, ids: Vec<u32>) {
        self.add(rule, Severity::Error, message, at, ids);
    }
    fn warn(&mut self, rule: Rule, message: String, at: Option<Point>, ids: Vec<u32>) {
        self.add(rule, Severity::Warning, message, at, ids);
    }

    fn directives(&mut self) {
        self.open_ended = self.schematic.symbols.iter().any(|s| !s.file.is_empty());
        for (i, s) in self.schematic.sheets.iter().enumerate() {
            self.sheet = i;
            for d in &s.directives {
                for card in parse::cards(&d.text, false) {
                    let word = card.word();
                    let wrong = match card.kind {
                        parse::CardKind::Element => parse::element(&card.text).err(),
                        parse::CardKind::Control => Some("Solder leaves out .control blocks unless you allow them, because they can start programs".into()),
                        parse::CardKind::Dot => match word.as_str() {
                            ".param" | ".params" => {
                                self.params.extend(parse::tokens(&card.text).iter().filter(|t| t.names).map(|t| t.text.to_lowercase()));
                                None
                            }
                            ".include" | ".inc" | ".incl" | ".lib" => {
                                self.open_ended = true;
                                None
                            }
                            ".func" => {
                                self.params.extend(parse::tokens(&card.text).get(1).map(|t| t.text.to_lowercase()));
                                None
                            }
                            ".step" => crate::spice::Step::parse(&card.text).err(),
                            _ if Analysis::is(&word) => Analysis::parse(&card.text).err(),
                            w if parse::CIRCUIT.contains(&w) || parse::COMMANDS.contains(&w) => None,
                            w => Some(format!("Solder does not know `{w}` and leaves this line out")),
                        },
                        _ => None,
                    };
                    if let Some(message) = wrong {
                        self.error(Rule::Directive, message, Some(d.at), vec![d.id]);
                    }
                }
            }
        }
    }

    fn names(&mut self) {
        let sheet = &self.schematic.sheets[self.sheet];
        let mut first: HashMap<String, &Part> = HashMap::new();
        for p in &sheet.parts {
            if p.name.trim().is_empty() {
                self.error(Rule::MissingName, "A part has no name. Give it one, such as R1".into(), Some(p.at), vec![p.id]);
                continue;
            }
            // SPICE sees the letters in front too.
            let name = self.netlist.spice_name(p.id).unwrap_or(&p.name).to_lowercase();
            match first.get(&name) {
                Some(other) => self.error(Rule::DuplicateName, format!("There are two parts called {}. Rename one of them", p.name), Some(p.at), vec![other.id, p.id]),
                None => drop(first.insert(name, p)),
            }
        }
    }

    fn part(&mut self, p: &Part) {
        let Some(symbol) = self.library.get(&p.symbol) else {
            let why = match p.symbol.split_once(':') {
                Some(("sheet", name)) => format!("{} stands for the sheet {name}, which is not there. Add the sheet, or delete the part", p.name),
                _ => format!("{} has a symbol that is not there ({}). Import its file again, or delete the part", p.name, p.symbol),
            };
            return self.error(Rule::UnknownSymbol, why, Some(p.at), vec![p.id]);
        };
        for f in &symbol.fields {
            let v = symbol.get(p, &f.key);
            match f.kind {
                FieldKind::Number if !v.is_empty() => self.number(p, &f.label, f.unit, v),
                FieldKind::Model(kinds) => self.model(p, kinds, v),
                FieldKind::Text if v.is_empty() && f.key == "value" => self.error(Rule::Value, format!("{} has no {}", p.name, f.label.to_lowercase()), Some(p.at), vec![p.id]),
                _ => {}
            }
        }
        // Parts that name others.
        let others: &[(&str, char)] = match p.symbol.as_str() {
            "coupling" => &[("l1", 'L'), ("l2", 'L')],
            "f" | "h" => &[("source", 'V')],
            _ => &[],
        };
        for (key, letter) in others {
            let name = symbol.get(p, key);
            let there = self.schematic.sheets[self.sheet].parts.iter().any(|o| o.name.eq_ignore_ascii_case(name) && self.library.get(&o.symbol).is_some_and(|s| s.spice.letter == *letter));
            if !there {
                let what = if *letter == 'L' { "inductor" } else { "voltage source" };
                self.error(Rule::MissingPart, format!("{} needs the {what} {name}, which is not on this sheet. Choose another", p.name), Some(p.at), vec![p.id]);
            }
        }
    }

    fn number(&mut self, p: &Part, label: &str, unit: &str, typed: &str) {
        let label = label.to_lowercase();
        let v = value::clean(typed);
        if let Some(n) = value::parse(&v) {
            if unit == "Ω" && let Some(milli) = parse::milli(&v) {
                self.warn(Rule::Value, format!("{}: SPICE reads {milli} as milliohms. Write {}meg for megaohms", p.name, milli.trim_end_matches('M')), Some(p.at), vec![p.id]);
            } else if unit == "F" && n >= 0.1 {
                self.warn(Rule::Value, format!("{} has {}. Did you mean {typed}u or {typed}n?", p.name, value::show(n, "F")), Some(p.at), vec![p.id]);
            }
            return;
        }
        if v.starts_with(|c: char| c.is_ascii_digit()) && !v.contains(['*', '+', '-', '/', '(']) {
            return self.error(Rule::Value, format!("{}: `{typed}` is not a number for the {label}. Write 4.7k, 10u or 1meg", p.name), Some(p.at), vec![p.id]);
        }
        // Names in an expression must be set somewhere.
        let inner = v.trim_matches(['{', '}', '\'']);
        let mut rest = inner;
        while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic() || c == '_') {
            // Letters right after a digit are the ending of a number.
            let ending = start > 0 && rest[..start].ends_with(|c: char| c.is_ascii_digit() || c == '.');
            rest = &rest[start..];
            let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let name = rest[..end].to_lowercase();
            let calls = rest[end..].trim_start().starts_with('(');
            rest = &rest[end..];
            if !ending && !calls && !self.open_ended && !self.params.contains(&name) && !self.known.contains_key(&name) && !["pi", "e", "temper", "time", "hertz"].contains(&name.as_str()) {
                return self.error(Rule::Value, format!("{}: `{name}` is never set. Write a number, or add a line .param {name}=1", p.name), Some(p.at), vec![p.id]);
            }
        }
    }

    fn model(&mut self, p: &Part, kinds: &[&str], name: &str) {
        let own = self.known.get(&name.to_lowercase()).cloned();
        let builtin = if own.is_none() { models::find(name) } else { None };
        // What SPICE calls the type of each kind.
        let fits = |t: &str| t == "x" || kinds.iter().any(|k| *k == t || matches!((*k, t), ("zener" | "led" | "d", "d" | "zener" | "led") | ("nmos" | "pmos", "vdmos" | "numos" | "nbjt") | ("sw", "vswitch" | "aswitch")));
        match own.as_deref().or(builtin.as_ref().map(|m| m.kind)) {
            Some(t) if fits(t) => {}
            Some(t) => self.error(Rule::MissingModel, format!("{} needs a model of type {}, but {name} is of type {t}", p.name, kinds[0].to_uppercase()), Some(p.at), vec![p.id]),
            None if self.open_ended => {}
            None => self.error(Rule::MissingModel, format!("{} uses the model {name}, which is not there. Choose another, or add its .model or the file that has it", p.name), Some(p.at), vec![p.id]),
        }
    }

    fn nets(&mut self) {
        let sheet = &self.schematic.sheets[self.sheet];
        let wired = &self.netlist.connections[self.sheet];
        let place = |pin: &(u32, usize)| -> Option<(&Part, &Symbol, Point)> {
            let p = sheet.part(pin.0)?;
            let s = self.library.get(&p.symbol)?;
            Some((p, s, p.place(s.pins[pin.1].at)))
        };
        let mut found = Vec::new();
        let mut in_bus = vec![false; wired.nets.len()];
        wired.nets.iter().flat_map(|n| &n.bits).for_each(|b| in_bus[*b] = true);
        for (i, n) in wired.nets.iter().enumerate() {
            if !n.bits.is_empty() {
                self.widths(n);
            }
            // A bit that nobody takes from a bus is no mistake.
            if in_bus[i] && n.labels.is_empty() && n.wires.is_empty() {
                continue;
            }
            let port = n.labels.iter().filter_map(|l| sheet.label(*l)).any(|l| l.kind.is_port());
            match &n.pins[..] {
                [] if n.labels.is_empty() => {
                    let at = n.wires.first().and_then(|w| sheet.wire(*w)).map(|w| w.from);
                    found.push((Rule::LooseWire, "This wire is not connected to anything".to_string(), at, n.wires.clone()));
                }
                [] if n.wires.is_empty() && !(n.global && self.schematic.sheets.len() > 1) => {
                    let l = n.labels.first().and_then(|l| sheet.label(*l));
                    let name = l.filter(|l| l.kind != LabelKind::Ground).map_or("ground symbol".into(), |l| format!("name {}", l.text));
                    found.push((Rule::LooseLabel, format!("The {name} touches nothing. Put it on a wire or a pin"), l.map(|l| l.at), n.labels.clone()));
                }
                [pin] if n.labels.is_empty() => {
                    if let Some((p, s, at)) = place(pin) {
                        let which = if s.pins.len() == 1 { String::new() } else { format!("Pin {} of ", s.pins[pin.1].name) };
                        if n.wires.is_empty() {
                            found.push((Rule::FloatingPin, format!("{which}{} is not connected", p.name), Some(at), vec![p.id]));
                        } else {
                            let ids = std::iter::once(p.id).chain(n.wires.iter().copied()).collect();
                            found.push((Rule::OnePin, format!("The wire from {}{} leads to no other part", which.to_lowercase(), p.name), Some(at), ids));
                        }
                    }
                }
                _ => {}
            }
            // A supply and a name for the same net are common, two supplies are a mistake.
            if !n.also.is_empty() && !port {
                let kinds = |name: &str| sheet.labels.iter().find(|l| n.labels.contains(&l.id) && (l.text.trim().eq_ignore_ascii_case(name) || l.kind == LabelKind::Ground && name == "0")).map(|l| l.kind);
                let supplies = |k: Option<LabelKind>| matches!(k, Some(LabelKind::Power | LabelKind::Ground));
                let at = n.labels.last().and_then(|l| sheet.label(*l)).map(|l| l.at);
                let also = n.also.join(" and ");
                if supplies(kinds(&n.name)) && n.also.iter().any(|a| supplies(kinds(a))) {
                    self.out.push(Finding { rule: Rule::TwoNames, severity: Severity::Error, message: format!("{} and {also} are connected with each other. Separate the two supplies", if n.name == "0" { "Ground" } else { &n.name }), sheet: self.sheet, at, ids: n.labels.clone() });
                } else {
                    found.push((Rule::TwoNames, format!("The net {} is also called {also}. SPICE uses only the first name", n.name), at, n.labels.clone()));
                }
            }
        }
        for (rule, message, at, ids) in found {
            self.warn(rule, message, at, ids);
        }

        // Direct current: which nets hold together.
        if sheet.parts.is_empty() {
            return;
        }
        let inner = self.sheet > 0;
        if !inner && !wired.nets.iter().any(|n| n.name == "0") {
            return self.error(Rule::NoGround, "The circuit has no ground. Put the ground symbol on the net that all voltages are measured from".into(), None, Vec::new());
        }
        let mut group: Vec<usize> = (0..wired.nets.len() + 1).collect();
        let ground = wired.nets.len();
        fn root(g: &mut [usize], mut i: usize) -> usize {
            while g[i] != i {
                g[i] = g[g[i]];
                i = g[i];
            }
            i
        }
        let mut join = |a: usize, b: usize| {
            let (a, b) = (root(&mut group, a), root(&mut group, b));
            group[a.min(b)] = a.max(b);
        };
        for (i, n) in wired.nets.iter().enumerate() {
            let port = n.labels.iter().filter_map(|l| sheet.label(*l)).any(|l| l.kind.is_port());
            // What comes from another sheet is checked there.
            // The board of the program holds its pins, whichever board that is.
            let pin = || !inner && self.schematic.beside && std::iter::once(&n.name).chain(&n.also).any(|name| crate::board::BOARDS.iter().any(|b| super::build::pad(name, b).is_some()));
            if n.name == "0" || port || n.global && self.schematic.sheets.len() > 1 || n.named && pin() {
                join(i, ground);
                n.bits.iter().for_each(|b| join(*b, ground));
            }
        }
        for p in &sheet.parts {
            let Some(s) = self.library.get(&p.symbol) else { continue };
            let nets = |pin: &usize| wired.nodes(p.id, *pin, width(&s.pins[*pin].name)).into_iter().flatten();
            for pins in &s.conducts {
                let all: Vec<usize> = pins.iter().flat_map(nets).collect();
                all.windows(2).for_each(|w| join(w[0], w[1]));
            }
            s.grounded.iter().flat_map(nets).for_each(|n| join(n, ground));
        }
        let held = root(&mut group, ground);
        let mut told = HashSet::new();
        for i in 0..wired.nets.len() {
            let r = root(&mut group, i);
            let n = &wired.nets[i];
            // A pin alone was reported already.
            if r == held || !n.bits.is_empty() || n.pins.len() < 2 || !told.insert(r) {
                continue;
            }
            let at = place(&n.pins[0]).map(|p| p.2);
            let ids = n.wires.iter().copied().chain(n.pins.iter().map(|p| p.0)).collect();
            self.error(Rule::NoPathToGround, format!("Nothing fixes the voltage of {}: no direct current can flow from it to ground. Connect a large resistor to ground, such as 10meg", n.name), at, ids);
        }
    }

    /// Everything on a bus must have as many bits as the bus.
    fn widths(&mut self, n: &Net) {
        let sheet = &self.schematic.sheets[self.sheet];
        let bits = n.bits.len();
        let first = vector(&n.name).and_then(|v| v.into_iter().next()).unwrap_or_default();
        for (part, pin) in &n.pins {
            let Some((p, s)) = sheet.part(*part).and_then(|p| Some((p, self.library.get(&p.symbol)?))) else { continue };
            let pin = &s.pins[*pin];
            let (at, own) = (Some(p.place(pin.at)), width(&pin.name));
            if own == 1 {
                self.error(Rule::BusWidth, format!("Pin {} of {} takes one wire, but {} has {bits}. Give the pin a wire of its own, and name that after the bit it needs, such as {first}", pin.name, p.name, n.name), at, vec![p.id]);
            } else if own != bits {
                self.error(Rule::BusWidth, format!("Pin {} of {} has {own} bits, but {} has {bits}. Give the pin a wire of its own with a name of {own} bits", pin.name, p.name, n.name), at, vec![p.id]);
            }
        }
        for l in n.labels.iter().filter_map(|l| sheet.label(*l)) {
            let (text, own) = (l.text.trim(), width(&l.text));
            let one = own == 1 && text.ends_with(']');
            if one || own > 1 && own != bits {
                self.error(Rule::BusWidth, format!("The name {text} is for {}, but {} has {bits}. Put it on a wire of its own", if one { "one bit".into() } else { format!("{own} bits") }, n.name), Some(l.at), vec![l.id]);
            } else if own == 1 && l.kind.is_port() {
                self.error(Rule::BusWidth, format!("The port {text} is on a bus. Call it {}, so that it has all bits outside too", n.name), Some(l.at), vec![l.id]);
            } else if l.kind == LabelKind::Ground || parse::is_ground(text) {
                self.error(Rule::BusWidth, format!("Ground is one wire, but {} has {bits}. Connect each bit by its name, such as {first}", n.name), Some(l.at), vec![l.id]);
            }
        }
    }

    fn sources(&mut self) {
        let sheet = &self.schematic.sheets[self.sheet];
        let wired = &self.netlist.connections[self.sheet];
        let mut pairs: HashMap<(usize, usize), &Part> = HashMap::new();
        for p in &sheet.parts {
            let Some(s) = self.library.get(&p.symbol) else { continue };
            let (Some(a), Some(b)) = (wired.of_pin.get(&(p.id, 0)), wired.of_pin.get(&(p.id, 1))) else { continue };
            let source = matches!(s.spice.letter, 'V' | 'E' | 'H') || p.symbol == "bv";
            if a == b && source {
                self.error(Rule::ShortedSource, format!("{} is short-circuited: both of its ends are on {}", p.name, wired.nets[*a].name), Some(p.at), vec![p.id]);
            } else if a == b && s.pins.len() == 2 {
                self.warn(Rule::ShortedPart, format!("Both ends of {} are on {}, so it does nothing", p.name, wired.nets[*a].name), Some(p.at), vec![p.id]);
            } else if source && let Some(other) = pairs.insert((*a.min(b), *a.max(b)), p) {
                self.error(Rule::ParallelSources, format!("{} and {} both fix the voltage between the same nets. Remove one, or put a small resistor in series", other.name, p.name), Some(p.at), vec![other.id, p.id]);
            }
        }
    }

    /// Sheets that contain themselves would never end.
    fn circles(&mut self) {
        let uses = |i: usize| self.schematic.sheets[i].parts.iter().filter_map(|p| Some((p, self.schematic.sheet_named(p.symbol.strip_prefix("sheet:")?)?))).collect::<Vec<_>>();
        let mut found = Vec::new();
        for start in 0..self.schematic.sheets.len() {
            for (p, first) in uses(start) {
                let (mut open, mut seen) = (vec![first], HashSet::new());
                while let Some(i) = open.pop() {
                    if i == start {
                        found.push((start, p.at, p.id, p.name.clone()));
                        break;
                    }
                    if seen.insert(i) {
                        open.extend(uses(i).into_iter().map(|u| u.1));
                    }
                }
            }
        }
        for (sheet, at, id, name) in found {
            self.sheet = sheet;
            self.error(Rule::SheetInItself, format!("{name} contains the sheet that it is on. Delete it here"), Some(at), vec![id]);
        }
    }
}
