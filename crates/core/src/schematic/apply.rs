//! Takes changes in the SPICE text back into the drawing: values, models, parameters, names of
//! parts, directives and analyses. What is connected can only change in the drawing.

use super::import::{self, find};
use super::netlist::{Netlist, Target};
use super::{Directive, Library, Schematic, Setup, models, pt};
use crate::spice::Analysis;
use crate::spice::parse::{self, Card, CardKind};
use std::collections::{BTreeMap, HashMap};

/// A change that does not fit into the drawing, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    /// In the new text, from zero.
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Same(usize, usize),
    Gone(usize),
    New(usize),
}

/// Compares two lists of lines, so that as many as possible stay the same.
fn difference(a: &[String], b: &[String]) -> Option<Vec<Step>> {
    let start = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (x, y) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    if x.len() * y.len() > 4_000_000 {
        return None;
    }
    let wide = y.len() + 1;
    let mut best = vec![0u32; (x.len() + 1) * wide];
    for i in (0..x.len()).rev() {
        for j in (0..y.len()).rev() {
            best[i * wide + j] = if x[i] == y[j] { best[(i + 1) * wide + j + 1] + 1 } else { best[(i + 1) * wide + j].max(best[i * wide + j + 1]) };
        }
    }
    let mut out: Vec<Step> = (0..start).map(|i| Step::Same(i, i)).collect();
    let (mut i, mut j) = (0, 0);
    while i < x.len() || j < y.len() {
        if i < x.len() && j < y.len() && x[i] == y[j] {
            out.push(Step::Same(start + i, start + j));
            (i, j) = (i + 1, j + 1);
        } else if j == y.len() || i < x.len() && best[(i + 1) * wide + j] >= best[i * wide + j + 1] {
            out.push(Step::Gone(start + i));
            i += 1;
        } else {
            out.push(Step::New(start + j));
            j += 1;
        }
    }
    out.extend((0..end).rev().map(|k| Step::Same(a.len() - 1 - k, b.len() - 1 - k)));
    Some(out)
}

fn plain(c: &Card) -> String {
    c.text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Changes `schematic` so that its netlist says what `text` says. `old` is the netlist that
/// the text started from. Returns what was done, for a message. If something does not fit, nothing
/// changes at all.
pub fn apply(schematic: &mut Schematic, old: &Netlist, text: &str) -> Result<Vec<String>, Vec<Refusal>> {
    let (before, after) = (parse::cards(&old.text, true), parse::cards(text, true));
    let lines: Vec<&str> = text.lines().collect();
    let target = |i: usize| old.at_line(before[i].line);
    let words = |c: &[Card]| c.iter().map(plain).collect::<Vec<_>>();
    let Some(steps) = difference(&words(&before), &words(&after)) else {
        return Err(vec![Refusal { line: 0, message: "Too much changed at once. Import this text as a new schematic instead".into() }]);
    };
    let mut a = Applier {
        new: schematic.clone(),
        old,
        library: Library::of(schematic),
        kinds: import::kinds(&after),
        done: Vec::new(),
        refused: Vec::new(),
        gone: Vec::new(),
        analyses: BTreeMap::new(),
        added: Vec::new(),
    };
    // The new lines of each directive, and whether they changed.
    let mut texts: HashMap<u32, (Vec<String>, bool)> = HashMap::new();
    let raw = |c: &Card| lines[c.line..=c.last].join("\n");
    let mut owner: Option<u32> = None;
    let mut i = 0;
    while i < steps.len() {
        if let Step::Same(x, y) = steps[i] {
            owner = match target(x) {
                Some(Target::Directive(d)) => {
                    texts.entry(d).or_default().0.push(raw(&after[y]));
                    Some(d)
                }
                _ => None,
            };
            i += 1;
            continue;
        }
        let end = steps[i..].iter().position(|s| matches!(s, Step::Same(..))).map_or(steps.len(), |n| i + n);
        let mut gone: Vec<usize> = steps[i..end].iter().filter_map(|s| if let Step::Gone(x) = s { Some(*x) } else { None }).collect();
        let mut new: Vec<usize> = steps[i..end].iter().filter_map(|s| if let Step::New(y) = s { Some(*y) } else { None }).collect();
        let around = match steps.get(end) {
            Some(Step::Same(x, _)) => match target(*x) { Some(Target::Directive(d)) => Some(d), _ => None },
            _ => None,
        };
        // Lines inside a directive, or in place of some of its lines, are its own.
        let own = gone.iter().find_map(|x| if let Some(Target::Directive(d)) = target(*x) { Some(d) } else { None }).or(owner.filter(|_| owner == around));
        let line = new.first().map_or_else(|| steps.get(end).map_or(lines.len().saturating_sub(1), |s| if let Step::Same(_, y) = s { after[*y].line } else { 0 }), |y| after[*y].line);

        // First what is the same thing with other values.
        gone.retain(|x| {
            let (card, what) = (&before[*x], target(*x));
            let twin = match what {
                Some(Target::Part(_)) if card.kind == CardKind::Element => new.iter().position(|y| after[*y].kind == CardKind::Element && after[*y].word() == card.word()),
                Some(Target::Part(_) | Target::Model) => new.iter().position(|y| {
                    let name = |c: &Card| (c.word(), c.text.split_whitespace().nth(1).map(str::to_lowercase));
                    name(&after[*y]) == name(card)
                }),
                Some(Target::Title) => new.iter().position(|y| after[*y].kind == CardKind::Title),
                Some(Target::Analysis(_)) => new.iter().position(|y| analysis(&after[*y]).is_some()),
                _ => None,
            };
            let Some(twin) = twin else { return true };
            let card = &after[new.remove(twin)];
            match what {
                Some(Target::Part(id)) if card.kind == CardKind::Element => a.part(id, card, false),
                Some(Target::Part(id)) => a.module(id, card),
                Some(Target::Model) => a.model(card, raw(card)),
                Some(Target::Title) => {
                    a.new.title = card.text.trim_start_matches(['*', ' ']).into();
                    a.done.push("Changed the title".into());
                }
                Some(Target::Analysis(n)) => drop(a.analyses.insert(n, analysis(card))),
                _ => {}
            }
            false
        });
        // One part went and one came: it has another name now.
        let parts: Vec<usize> = gone.iter().copied().filter(|x| matches!(target(*x), Some(Target::Part(_))) && before[*x].kind == CardKind::Element).collect();
        let elements: Vec<usize> = if own.is_some() { Vec::new() } else { new.iter().copied().filter(|y| after[*y].kind == CardKind::Element).collect() };
        if let ([x], [y]) = (&parts[..], &elements[..]) && let Some(Target::Part(id)) = target(*x) {
            a.part(id, &after[*y], true);
            gone.retain(|g| g != x);
            new.retain(|n| n != y);
        }
        for x in gone {
            match target(x) {
                Some(Target::Part(id)) => {
                    let name = a.new.part(id).map_or(String::new(), |p| p.1.name.clone());
                    a.refuse(line, format!("The line of {name} is gone. Delete the part in the drawing instead"));
                }
                Some(Target::Directive(d)) => texts.entry(d).or_default().1 = true,
                Some(Target::Analysis(n)) => drop(a.analyses.insert(n, None)),
                Some(Target::Title) => a.refuse(0, "The first line is the title. Keep a line there".into()),
                Some(Target::Model) => a.refuse(line, "This model comes with Solder and is here because a part uses it. Choose another model for the part".into()),
                Some(Target::Sheet(_) | Target::Imported(_)) => a.refuse(line, "This line comes from the sheets and files of the schematic. Change them in the drawing".into()),
                // Headings and .end come back by themselves.
                _ => {}
            }
        }
        for y in new {
            let c = &after[y];
            if let Some(d) = own {
                let t = texts.entry(d).or_default();
                t.0.push(raw(c));
                t.1 = true;
                continue;
            }
            match c.kind {
                CardKind::Element => {
                    let name = c.text.split_whitespace().next().unwrap_or("").to_string();
                    a.refuse(c.line, format!("{name} is not in the drawing. Place the part there, so that it is clear where its wires go"));
                }
                CardKind::Dot if c.word() == ".end" => {}
                CardKind::Dot => match analysis(c) {
                    Some(s) => {
                        a.new.analyses.push(s);
                        a.done.push("Added an analysis".into());
                    }
                    None if Analysis::is(&c.word()) => a.refuse(c.line, Analysis::parse(&c.text).err().unwrap_or_default()),
                    None => a.added.push(raw(c)),
                },
                CardKind::Control => a.refuse(c.line, "Commands for ngspice have no place in a schematic".into()),
                CardKind::Comment | CardKind::Title => {}
            }
        }
        i = end;
    }
    a.finish(texts);
    if a.refused.is_empty() {
        *schematic = a.new;
        Ok(a.done)
    } else {
        a.refused.sort_by_key(|r| r.line);
        a.refused.dedup();
        Err(a.refused)
    }
}

/// An analysis, also one that is switched off by a star.
fn analysis(c: &Card) -> Option<Setup> {
    let (on, line) = c.text.strip_prefix('*').map_or((true, c.text.as_str()), |l| (false, l.trim()));
    let on = on && c.kind == CardKind::Dot;
    Analysis::parse(line).ok().filter(|_| line.starts_with('.')).map(|analysis| Setup { analysis, on })
}

struct Applier<'a> {
    new: Schematic,
    old: &'a Netlist,
    library: Library,
    kinds: HashMap<String, String>,
    done: Vec<String>,
    refused: Vec<Refusal>,
    gone: Vec<u32>,
    /// Those that changed. None if one is gone.
    analyses: BTreeMap<usize, Option<Setup>>,
    /// Lines for a new directive.
    added: Vec<String>,
}

impl Applier<'_> {
    fn refuse(&mut self, line: usize, message: String) {
        self.refused.push(Refusal { line, message });
    }

    fn part(&mut self, id: u32, card: &Card, renamed: bool) {
        let e = match parse::element(&card.text) {
            Ok(e) => e,
            Err(why) => return self.refuse(card.line, why),
        };
        let Some((sheet, part)) = self.new.part(id).map(|(i, p)| (i, p.clone())) else { return };
        let Some(symbol) = self.library.get(&part.symbol) else { return self.refuse(card.line, format!("The symbol of {} is not there", part.name)) };
        // The nets of the line that Solder wrote, without the names of parts and models after them.
        let was: Vec<String> = self.old.find(Target::Part(id)).iter().find(|(_, s)| s.start == 0).and_then(|(l, _)| self.old.text.lines().nth(*l)).and_then(|l| parse::element(l).ok()).map(|e| e.nodes).unwrap_or_default();
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b) || parse::is_ground(a) && parse::is_ground(b);
        if was.len() != e.nodes.len() || !was.iter().zip(&e.nodes).all(|(a, b)| same(a, b)) {
            let message = match was.iter().zip(&e.nodes).find(|(a, b)| !same(a, b)) {
                Some((a, b)) if was.len() == e.nodes.len() => format!("{} is connected to {a}, not to {b}. Move its wire in the drawing, or rename the net there", part.name),
                _ => format!("{} has {} nets in the drawing, but {} here. Connect it in the drawing", part.name, was.len(), e.nodes.len()),
            };
            return self.refuse(card.line, message);
        }
        let mut e = e;
        if symbol.spice.module.is_some() {
            // Its values are on the .model line.
            if !e.value.eq_ignore_ascii_case(&format!("{}_model", self.old.spice_name(id).unwrap_or(""))) && !renamed {
                self.refuse(card.line, format!("{} is a Verilog-A module, and this name leads to its parameters in the next line. Change those", part.name));
            }
            return;
        }
        if symbol.spice.letter == 'M' && e.letter() == 'X' {
            // A MOSFET that a subcircuit stands for.
            e.name = format!("M{}", e.name);
        }
        let Some(found) = find(&e, &self.kinds, &self.library, Some(symbol)) else {
            return self.refuse(card.line, format!("The symbol of {} has no place for this. Use another symbol, or write the line as a directive", part.name));
        };
        if found.symbol != part.symbol {
            // Fine as long as every net finds its pin at the same place.
            let ends = |s: &super::Symbol| s.spice.nodes.iter().map(|n| s.pins[*n].at).collect::<Vec<_>>();
            if self.library.get(&found.symbol).is_none_or(|s| ends(s) != ends(symbol)) {
                return self.refuse(card.line, format!("This needs another symbol than {} has in the drawing. Replace it there", part.name));
            }
        }
        let mut name = part.name.clone();
        if renamed {
            let was = self.old.spice_name(id).unwrap_or("").to_string();
            // The letter that Solder put in front does not belong to the name.
            let added = was.len() > part.name.len();
            name = if added && e.name.len() > 1 { e.name[1..].to_string() } else { e.name.clone() };
            if self.new.sheets[sheet].parts.iter().any(|p| p.id != id && p.name.eq_ignore_ascii_case(&name)) {
                return self.refuse(card.line, format!("There is already a part called {name}"));
            }
        }
        let Some(p) = self.new.sheets[sheet].parts.iter_mut().find(|p| p.id == id) else { return };
        let mut now = p.clone();
        (now.symbol, now.value, now.params, now.name) = (found.symbol, found.value, found.params, name);
        if now != *p {
            self.done.push(if now.name != p.name { format!("Renamed {} to {}", p.name, now.name) } else { format!("Changed {}", p.name) });
            *p = now;
        }
    }

    /// The `.model` line of a Verilog-A part.
    fn module(&mut self, id: u32, card: &Card) {
        let own = self.new.part(id).and_then(|(_, p)| self.library.get(&p.symbol)?.spice.module.clone());
        let Some(m) = parse::model(&card.text).filter(|m| own.is_some_and(|o| o.eq_ignore_ascii_case(&m.kind))) else {
            return self.refuse(card.line, "This line belongs to a Verilog-A part. Only its parameters can change here".into());
        };
        if let Some(p) = self.new.sheets.iter_mut().flat_map(|s| &mut s.parts).find(|p| p.id == id) {
            p.params = m.params.into_iter().collect();
            self.done.push(format!("Changed {}", p.name));
        }
    }

    /// One of Solder's own models: the changed one becomes part of the schematic.
    fn model(&mut self, card: &Card, raw: String) {
        let Some(m) = parse::model(&card.text).filter(|m| card.word() == ".model" && models::find(&m.name).is_some_and(|m| m.kind != "x")) else {
            return self.refuse(card.line, "This subcircuit comes with Solder. To change it, copy it as a whole into a directive under another name".into());
        };
        self.added.push(raw);
        self.done.push(format!("{} is now a model of this schematic", m.name));
    }

    fn finish(&mut self, texts: HashMap<u32, (Vec<String>, bool)>) {
        for (id, (lines, _)) in texts.into_iter().filter(|(_, t)| t.1) {
            if lines.is_empty() {
                self.gone.push(id);
            } else if let Some(d) = self.new.sheets.iter_mut().flat_map(|s| &mut s.directives).find(|d| d.id == id) {
                d.text = lines.join("\n");
            }
            self.done.push("Changed a directive".into());
        }
        for s in &mut self.new.sheets {
            s.directives.retain(|d| !self.gone.contains(&d.id));
        }
        if !self.analyses.is_empty() {
            let changed = std::mem::take(&mut self.analyses);
            let all = std::mem::take(&mut self.new.analyses);
            self.new.analyses = all.into_iter().enumerate().filter_map(|(i, s)| changed.get(&i).cloned().unwrap_or(Some(s))).collect();
            self.done.push("Changed an analysis".into());
        }
        if !self.added.is_empty() {
            let id = self.new.next_id();
            let library = &self.library;
            let sheet = &mut self.new.sheets[0];
            let below = super::edit::bounds(sheet, library, &sheet.ids().collect()).map_or(pt(0, 0), |b| pt(b.0 as i32, b.3 as i32 + 2));
            sheet.directives.push(Directive { id, text: self.added.join("\n"), at: below });
            self.done.push("Added a directive".into());
        }
    }
}
