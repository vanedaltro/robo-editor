//! What lies over the drawing: the list of parts while typing, the form of a part, the
//! analyses and the keys.

use solder_core::schematic::symbols::FieldKind;
use solder_core::schematic::typed::{Typed, typed};
use solder_core::schematic::{Editor, Library, Setup, models};
use solder_core::spice::Analysis;
use termite::{KeySymbol, Modifiers};

/// A line of text with a caret.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,
    /// In characters.
    pub at: usize,
}

impl Line {
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), at: text.chars().count() }
    }

    fn byte(&self, at: usize) -> usize {
        self.text.char_indices().nth(at).map_or(self.text.len(), |c| c.0)
    }

    pub fn insert(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.byte(self.at), &text);
        self.at += text.chars().count();
    }

    /// Whether the key was one for a line of text.
    pub fn key(&mut self, key: &KeySymbol, modifiers: Modifiers) -> bool {
        let long = self.text.chars().count();
        match key {
            KeySymbol::Character(c) if !modifiers.control && !modifiers.alt => self.insert(c.encode_utf8(&mut [0; 4])),
            KeySymbol::Left => self.at = self.at.saturating_sub(1),
            KeySymbol::Right => self.at = (self.at + 1).min(long),
            KeySymbol::Home => self.at = 0,
            KeySymbol::End => self.at = long,
            KeySymbol::Backspace if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.byte(self.at));
            }
            KeySymbol::Delete if self.at < long => drop(self.text.remove(self.byte(self.at))),
            KeySymbol::Backspace | KeySymbol::Delete => {}
            _ => return false,
        }
        true
    }
}

/// One thing to fill in.
#[derive(Clone, Debug)]
pub struct Entry {
    pub key: String,
    label: String,
    unit: &'static str,
    /// Used when nothing is typed.
    default: String,
    /// To go through with the left and right arrows, with a word about each.
    choices: Vec<(String, String)>,
    pub line: Line,
    before: String,
}

impl Entry {
    fn new(key: &str, label: &str, text: &str) -> Self {
        Self { key: key.into(), label: label.into(), unit: "", default: String::new(), choices: Vec::new(), line: Line::new(text), before: text.into() }
    }

    pub fn changed(&self) -> bool {
        self.line.text != self.before
    }

    fn turn(&mut self, by: isize) {
        let now = if self.line.text.is_empty() { &self.default } else { &self.line.text };
        let at = self.choices.iter().position(|c| c.0.eq_ignore_ascii_case(now));
        let n = self.choices.len() as isize;
        let next = at.map_or(0, |i| (i as isize + by).rem_euclid(n));
        self.line = Line::new(&self.choices[next as usize].0);
    }
}

#[derive(Clone, Debug)]
pub enum Card {
    /// Choosing what to place, by typing.
    Add { line: Line, at: usize },
    /// The values of a part, or the text of a name or note.
    Form { id: u32, title: String, entries: Vec<Entry>, at: usize },
    /// The analyses. A line that is being typed is in `line`.
    Analyses { all: Vec<(bool, String)>, at: usize, line: Option<Line>, wrong: Option<String> },
    /// Something to read, such as how to install the simulator.
    Read { title: String, text: String },
    /// The keys, from this row on.
    Help(usize),
}

/// A row as it is drawn.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub left: String,
    pub right: String,
    /// Text that can be changed, with its caret.
    pub typed: Option<(String, usize)>,
    pub dim: bool,
    pub head: bool,
    pub wrong: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub title: String,
    pub rows: Vec<Row>,
    pub at: usize,
    /// Only to be read, so no row is marked.
    pub reads: bool,
}

impl Shown {
    pub fn wide(&self) -> i32 {
        let long = |r: &Row| r.left.chars().count() + r.right.chars().count() + r.typed.as_ref().map_or(0, |t| t.0.chars().count().max(12) + 2);
        (self.rows.iter().map(long).max().unwrap_or(0).max(self.title.chars().count()) as i32 + 4).clamp(34, 60)
    }
}

pub const HELP: &[(&str, &str)] = &[
    ("Arrows hjkl", "Move; with Shift, five steps"),
    ("Tab Shift+Tab", "Next or previous part, or pin while wiring"),
    (". ,", "Next or previous pin"),
    ("g", "Go to a part or net by name"),
    ("a", "Add: 10k, 100n, npn, V sin 5 1k, gnd, +5V"),
    ("w Enter", "Wire from here; Enter sets a corner or ends it"),
    ("W", "Junction: a dot on a wire, or join two that cross; again takes it away"),
    ("e", "Values of the part, or the text"),
    ("n", "Name the net here"),
    ("m", "Move, and the wires follow"),
    ("r x", "Rotate, mirror"),
    ("d D", "Delete, duplicate"),
    ("y p", "Copy, paste (also lines of SPICE)"),
    ("s v", "Choose one more, choose with a box"),
    ("* N", "Choose everything, or the whole net"),
    ("Space", "Choose what lies underneath"),
    ("u U", "Undo, redo"),
    ("+ - 0", "Nearer, further, show all"),
    ("z", "Cursor to the middle"),
    ("i o", "Into the sheet of this part, and out"),
    ("f F", "Next mistake, list of mistakes"),
    ("A", "Analyses: what to simulate"),
    ("F5", "Simulate, or stop it"),
    ("V", "Voltages and currents at rest"),
    ("t", "SPICE code beside the drawing"),
    ("c C", "Curves; the net here as a curve"),
    ("b", "Plain characters or fine ones"),
    ("F6", "Drawing, code, curves in turn"),
    ("Ctrl+S", "Save"),
    ("F2", "Back to the code"),
    ("In the curves", ""),
    ("Left Right", "Cursor; with Shift, ten steps"),
    ("Up Down", "Choose a curve"),
    ("b", "Leave a second cursor here, or take it away"),
    ("+ - 0", "Nearer, further, show all"),
    ("PgUp PgDn", "Earlier, later"),
    ("Tab", "Next analysis"),
    ("s a d", "Choose, add an expression, remove"),
    ("m x", "Measurements, logarithmic axis"),
    ("e", "Write the points to a CSV file"),
    ("Enter", "Show the net in the drawing"),
];

pub const NEW_ANALYSES: &[(&str, &str)] = &[
    (".tran 10u 10m", "Over time: step, end"),
    (".ac dec 20 10 1meg", "Over frequency: points for each factor of ten, from, to"),
    (".op", "At rest"),
    (".dc V1 0 5 0.1", "Over a source: from, to, step"),
    (".noise v(out) V1 dec 20 10 1meg", "Noise at a net, seen from a source"),
    (".tf v(out) V1", "Gain and resistances for direct current"),
];

impl Card {
    /// The form of whatever has this id.
    pub fn form(ed: &Editor, id: u32) -> Option<Card> {
        let (sheet, library) = (ed.sheet(), ed.library());
        if let Some(p) = sheet.part(id) {
            let mut entries = vec![Entry::new("name", "Name", &p.name)];
            let symbol = library.get(&p.symbol);
            for f in symbol.iter().flat_map(|s| &s.fields) {
                let own = if f.key == "value" { p.value.as_str() } else { p.params.get(&f.key).map_or("", String::as_str) };
                let mut e = Entry::new(&f.key, &f.label, own);
                (e.unit, e.default) = (f.unit, f.default.clone());
                e.choices = match &f.kind {
                    FieldKind::Choice(all) => all.iter().map(|c| (c.0.to_string(), String::new())).collect(),
                    FieldKind::Model(kinds) => {
                        let own = ed.schematic().sheets.iter().flat_map(|s| &s.directives).flat_map(|d| d.text.lines()).filter_map(solder_core::spice::parse::model);
                        let own = own.filter(|m| kinds.contains(&m.kind.as_str())).map(|m| (m.name, "In this schematic".into()));
                        models::names(kinds).into_iter().map(|(n, about)| (n.to_string(), about.to_string())).chain(own).collect()
                    }
                    _ => Vec::new(),
                };
                entries.push(e);
            }
            // Parameters that the symbol does not know, as from an imported file.
            for (k, v) in p.params.iter().filter(|(k, _)| symbol.is_none_or(|s| s.field(k).is_none())) {
                entries.push(Entry::new(k, k, v));
            }
            let title = format!("{} {}", p.name, symbol.map_or(p.symbol.as_str(), |s| &s.name));
            // Most often it is the value that changes.
            let at = usize::from(entries.len() > 1);
            return Some(Card::Form { id, title, entries, at });
        }
        let (title, text) = if let Some(l) = sheet.label(id) {
            if !l.kind.has_text() {
                return None;
            }
            ("Name of the net", &l.text)
        } else if let Some(d) = sheet.directives.iter().find(|d| d.id == id) {
            ("Lines of SPICE", &d.text)
        } else {
            ("Text", &sheet.notes.iter().find(|n| n.id == id)?.text)
        };
        let entries = text.lines().chain(text.is_empty().then_some("")).map(|l| Entry::new("text", "", l)).collect();
        Some(Card::Form { id, title: title.into(), entries, at: 0 })
    }

    pub fn analyses(setups: &[Setup]) -> Card {
        Card::Analyses { all: setups.iter().map(|s| (s.on, s.analysis.to_string())).collect(), at: 0, line: None, wrong: None }
    }

    pub fn shown(&self, library: &Library) -> Shown {
        match self {
            Card::Add { line, at } => {
                let found = typed(&line.text, library);
                let mut rows = vec![Row { left: "Add: ".into(), typed: Some((line.text.clone(), line.at)), ..Row::default() }];
                if found.is_empty() {
                    rows.push(Row { left: "Nothing fits. Try 10k, npn or V sin".into(), head: true, ..Row::default() });
                }
                rows.extend(found.iter().map(|t| Row { left: t.name.clone(), right: t.about.clone(), ..Row::default() }));
                Shown { title: "Enter takes it, Esc closes".into(), rows, at: if found.is_empty() { 0 } else { at + 1 }, reads: false }
            }
            Card::Form { title, entries, at, .. } => {
                let wide = entries.iter().map(|e| e.label.chars().count()).max().unwrap_or(0);
                let mut rows = Vec::new();
                for (i, e) in entries.iter().enumerate() {
                    // Without anything typed the usual value counts, which is shown dimmed.
                    let usual = e.line.text.is_empty() && !e.default.is_empty();
                    let typed = if usual { (e.default.clone(), 0) } else { (e.line.text.clone(), e.line.at) };
                    let left = if wide == 0 { String::new() } else { format!("{:<wide$}  ", e.label) };
                    let note = e.choices.iter().find(|c| !c.1.is_empty() && i == *at && c.0.eq_ignore_ascii_case(&typed.0)).map(|c| c.1.clone());
                    let right = if e.choices.is_empty() { e.unit.into() } else { "◂ ▸".to_string() };
                    rows.push(Row { left, right, typed: Some(typed), dim: usual, ..Row::default() });
                    if let Some(note) = note {
                        rows.push(Row { left: format!("  {note}"), head: true, ..Row::default() });
                    }
                }
                Shown { title: title.clone(), rows, at: *at, reads: false }
            }
            Card::Analyses { all, at, line, wrong } => {
                let mut rows: Vec<Row> = Vec::new();
                for (i, (on, text)) in all.iter().enumerate() {
                    let left = if *on { "[x] " } else { "[ ] " }.to_string();
                    rows.push(match line {
                        Some(l) if i == *at => Row { left, typed: Some((l.text.clone(), l.at)), ..Row::default() },
                        _ => Row { left: left + text, right: Analysis::parse(text).map_or(String::new(), |a| a.name().into()), ..Row::default() },
                    });
                }
                if all.is_empty() {
                    rows.push(Row { left: "None yet. a adds one".into(), head: true, ..Row::default() });
                }
                // What a wrong line should look like takes several rows.
                for l in wrong.iter().flat_map(|w| crate::assistant::wrap(w, 54)) {
                    rows.push(Row { left: l, wrong: true, ..Row::default() });
                }
                let title = if line.is_some() { "Enter takes the line, Esc drops it" } else { "Analyses: Space on/off, e edit, a add, d delete" };
                Shown { title: title.into(), rows, at: *at, reads: all.is_empty() }
            }
            Card::Read { title, text } => {
                let rows = text.lines().flat_map(|l| crate::assistant::wrap(l, 56)).map(|left| Row { left, ..Row::default() }).collect();
                Shown { title: title.clone(), rows, at: 0, reads: true }
            }
            Card::Help(top) => {
                let rows = HELP.iter().skip(*top).map(|(k, what)| Row { left: format!("{k:<14}{what}"), ..Row::default() }).collect();
                Shown { title: "Keys. Up and Down for more, Esc closes".into(), rows, at: 0, reads: true }
            }
        }
    }

    /// A key inside the card. `None` if the card is done with Enter.
    pub fn key(&mut self, key: &KeySymbol, modifiers: Modifiers, library: &Library) -> Option<()> {
        match self {
            Card::Add { line, at } => {
                let count = typed(&line.text, library).len();
                match key {
                    KeySymbol::Up => *at = at.saturating_sub(1),
                    KeySymbol::Down => *at = (*at + 1).min(count.saturating_sub(1)),
                    KeySymbol::PageDown => *at = (*at + 8).min(count.saturating_sub(1)),
                    KeySymbol::PageUp => *at = at.saturating_sub(8),
                    KeySymbol::Enter => return (count == 0).then_some(()),
                    _ => {
                        let before = line.text.clone();
                        line.key(key, modifiers);
                        if line.text != before {
                            *at = 0;
                        }
                    }
                }
            }
            Card::Form { entries, at, .. } => {
                let last = entries.len() - 1;
                let e = &mut entries[*at];
                match key {
                    KeySymbol::Up => *at = at.saturating_sub(1),
                    KeySymbol::Down => *at = (*at + 1).min(last),
                    KeySymbol::Enter => return None,
                    KeySymbol::Left if !e.choices.is_empty() => e.turn(-1),
                    KeySymbol::Right if !e.choices.is_empty() => e.turn(1),
                    _ => drop(e.line.key(key, modifiers)),
                }
            }
            Card::Analyses { all, at, line, wrong } => {
                if let Some(l) = line {
                    if *key != KeySymbol::Enter {
                        l.key(key, modifiers);
                        *wrong = None;
                        return Some(());
                    }
                    match Analysis::parse(l.text.trim()) {
                        Ok(a) => {
                            all[*at] = (true, a.to_string());
                            (*line, *wrong) = (None, None);
                        }
                        Err(why) => *wrong = Some(why),
                    }
                    return Some(());
                }
                match key {
                    KeySymbol::Up => *at = at.saturating_sub(1),
                    KeySymbol::Down => *at = (*at + 1).min(all.len().saturating_sub(1)),
                    KeySymbol::Character(' ') => all.iter_mut().skip(*at).take(1).for_each(|a| a.0 = !a.0),
                    KeySymbol::Character('e') => *line = all.get(*at).map(|a| Line::new(&a.1)),
                    KeySymbol::Character('d') | KeySymbol::Delete if *at < all.len() => {
                        all.remove(*at);
                        *at = (*at).min(all.len().saturating_sub(1));
                    }
                    KeySymbol::Enter => return None,
                    _ => {}
                }
            }
            Card::Read { .. } => return None,
            Card::Help(top) => match key {
                KeySymbol::Up => *top = top.saturating_sub(1),
                KeySymbol::Down => *top = (*top + 1).min(HELP.len() - 1),
                KeySymbol::PageDown => *top = (*top + 10).min(HELP.len() - 1),
                KeySymbol::PageUp => *top = top.saturating_sub(10),
                _ => return None,
            },
        }
        Some(())
    }

    pub fn paste(&mut self, text: &str) {
        match self {
            Card::Add { line, at } => {
                line.insert(text);
                *at = 0;
            }
            Card::Form { entries, at, .. } => entries[*at].line.insert(text),
            Card::Analyses { line: Some(l), .. } => l.insert(text),
            _ => {}
        }
    }

    /// What `Add` stands on now.
    pub fn choice(&self, library: &Library) -> Option<Typed> {
        let Card::Add { line, at } = self else { return None };
        typed(&line.text, library).into_iter().nth(*at)
    }
}
