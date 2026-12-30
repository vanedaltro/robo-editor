//! What keys and mouse do in a schematic.

use super::card::{Card, NEW_ANALYSES};
use super::{Desk, Doc, Pane};
use crate::actions;
use crate::app::{App, Prompt, Tone};
use crate::picker::{Item, Pick};
use anyhow::Result;
use solder_core::own::verilog::EXAMPLES;
use solder_core::pins::Severity;
use solder_core::schematic::block::{self, Block};
use solder_core::schematic::draw::{self, Drawn};
use solder_core::schematic::edit::{self, Dot, Hit};
use solder_core::schematic::route::Router;
use solder_core::schematic::typed::Thing;
use solder_core::schematic::{Finding, Label, LabelKind, Part, Point, Setup, Sheet, Wire, pt};
use solder_core::spice::Analysis;
use solder_core::syntax::Language;
use std::sync::Arc;
use termite::widget_api::WidgetInput;
use termite::{KeySymbol, Modifiers, PointerButton, PointerKind, Session};

/// What the arrow keys and Enter do at the moment.
#[derive(Default)]
pub enum Tool {
    #[default]
    None,
    /// The corners so far, and which way the next piece goes first.
    Wire { from: Vec<Point>, router: Router, level: Option<bool>, dragged: bool },
    /// Something new at the cursor.
    Place { thing: Thing, part: Part },
    /// The selection follows the cursor. `fresh` was just pasted, so Esc takes it back.
    Move { from: Point, fresh: bool },
    /// A box from this corner to the cursor.
    Box(Point),
}

impl Doc {
    /// The sheet as it looks now, and what follows the cursor.
    pub fn picture(&mut self) -> (Arc<Vec<Drawn>>, Vec<Drawn>) {
        let drawn = match &self.tool {
            Tool::Move { from, .. } if *from != self.cursor => Arc::new(draw::sheet(&self.ed.moved(self.cursor - *from), self.ed.library())),
            _ => self.drawn(),
        };
        let ghost = match &self.tool {
            Tool::Wire { .. } => self.way().windows(2).map(|w| draw::wire(&Wire { id: 0, from: w[0], to: w[1] })).collect(),
            Tool::Place { thing, part } => match thing {
                Thing::Part { .. } => draw::part(&Part { at: self.cursor, ..part.clone() }, self.ed.library()),
                Thing::Label(kind, text) => draw::label(&Label { id: 0, kind: *kind, text: text.clone(), at: self.cursor, turn: part.turn }),
                Thing::Directive(t) | Thing::Note(t) => {
                    let what = draw::What::Text { x: self.cursor.x as f32, y: self.cursor.y as f32, text: t.clone(), side: draw::Side::Left, size: 1. };
                    vec![Drawn { id: 0, ink: draw::Ink::Note, what }]
                }
            },
            _ => Vec::new(),
        };
        (drawn, ghost)
    }

    /// All corners of the wire that is being drawn, up to the cursor.
    fn way(&self) -> Vec<Point> {
        let Tool::Wire { from, router, level, .. } = &self.tool else { return Vec::new() };
        let last = *from.last().expect("a wire starts somewhere");
        let mut way = from.clone();
        way.extend(router.route(last, self.cursor, *level).into_iter().skip(1));
        way
    }

    /// What the tool in use says in the line below.
    pub fn tool_text(&self) -> Option<String> {
        Some(match &self.tool {
            Tool::None if self.card.is_none() => return None,
            Tool::None => match self.card.as_ref()? {
                Card::Add { .. } => "Type a value, a part or a name: 10k, 100n, npn, V sin 5 1k, gnd, +5V, net out, .param r=1k, \"note".into(),
                Card::Form { .. } => "Up and Down choose, Enter takes all of it over, Esc drops it. Empty means the usual value.".into(),
                Card::Analyses { .. } => "F5 simulates those that are on.".into(),
                Card::Help(_) | Card::Read { .. } => return None,
            },
            Tool::Wire { .. } => "Wire: Enter sets a corner, or ends it at a pin or wire. Tab goes to the next pin, Space turns the corner, Esc stops.".into(),
            Tool::Place { thing: Thing::Part { .. }, part } => format!("{}: Enter puts it here, r rotates, x mirrors, Esc stops. On a wire it goes into the wire.", part.name),
            Tool::Place { .. } => "Enter puts it here, r rotates, Esc stops.".into(),
            Tool::Move { .. } => "Moving: Enter drops it here, r rotates, Esc puts it back.".into(),
            Tool::Box(_) => "Box: go to the other corner, then Enter.".into(),
        })
    }

    pub fn go(&mut self, to: Point) {
        const FAR: i32 = 4000;
        self.cursor = pt(to.x.clamp(-FAR, FAR), to.y.clamp(-FAR, FAR));
        if matches!(self.tool, Tool::None) {
            self.pick_here();
        }
    }

    fn start_wire(&mut self, dragged: bool) {
        self.tool = Tool::Wire { from: vec![self.cursor], router: Router::new(self.ed.sheet(), self.ed.library()), level: None, dragged };
        self.ed.selection.clear();
    }

    /// The names of nets that the last change joined, for a warning.
    fn joined(&self) -> Option<String> {
        let own = |n: &str| if n == "0" { "ground".to_string() } else { n.to_string() };
        let named = |n: &str| n == "0" || !n.contains('_');
        // Joining a net without a name is what wires are for.
        let pairs: Vec<String> = self.ed.joined.iter().filter(|(a, b)| named(a) && named(b)).map(|(a, b)| format!("{} and {}", own(a), own(b))).collect();
        (!pairs.is_empty()).then(|| format!("{} are connected now. u takes it back.", pairs.join(", ")))
    }

    /// Places to jump to: the pins, or the parts with whatever else has a place.
    fn stops(&self, pins: bool) -> Vec<Point> {
        let sheet = self.ed.sheet();
        let mut out: Vec<Point> = if pins {
            sheet.parts.iter().flat_map(|p| self.ed.library().get(&p.symbol).map(|s| p.pins(s).collect::<Vec<_>>()).unwrap_or_default()).collect()
        } else {
            sheet.parts.iter().map(|p| p.at).collect()
        };
        if !pins && out.is_empty() {
            out = sheet.labels.iter().map(|l| l.at).collect();
        }
        // In reading order, by bands, so that parts beside each other follow each other.
        out.sort_by_key(|p| (p.x.div_euclid(4), p.y, p.x));
        out.dedup();
        out
    }

    pub fn jump(&mut self, forward: bool, pins: bool) {
        let stops = self.stops(pins);
        if stops.is_empty() {
            return;
        }
        let key = |p: &Point| (p.x.div_euclid(4), p.y, p.x);
        let now = key(&self.cursor);
        let next = if forward { stops.iter().position(|p| key(p) > now).unwrap_or(0) } else { stops.iter().rposition(|p| key(p) < now).unwrap_or(stops.len() - 1) };
        self.held = false;
        self.go(stops[next]);
    }

    /// Ends what is going on without a change.
    fn cancel(&mut self) {
        let busy = !matches!(self.tool, Tool::None);
        if let Tool::Move { from, fresh } = std::mem::take(&mut self.tool) {
            if fresh {
                self.ed.undo();
                self.held = false;
            }
            self.cursor = from;
        }
        if !busy {
            self.held = false;
        }
        self.pick_here();
    }
}

impl App {
    /// Everything the drawing received since the last call.
    pub fn schematic_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.desk.drawing.update(|d| std::mem::take(&mut d.inputs)) {
            if self.desk.pane != Pane::Drawing {
                self.take_code();
                self.desk.pane = Pane::Drawing;
            }
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.schematic_key(key, modifiers, session)?,
                WidgetInput::Pointer { column, row, kind, modifiers } => self.schematic_mouse(column, row, kind, modifiers, session)?,
                WidgetInput::Paste { text } | WidgetInput::Text { text } => {
                    let Some(doc) = self.desk.doc() else { continue };
                    match &mut doc.card {
                        Some(c) => c.paste(&text),
                        None => self.paste_schematic(&text),
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Tab and Shift+Tab.
    pub fn schematic_jump(&mut self, forward: bool) {
        self.status = None;
        self.desk.drawing.read(|d| d.follow());
        let Some(doc) = self.desk.doc() else { return };
        if let Some(card) = &mut doc.card {
            let library = doc.ed.library().clone();
            card.key(if forward { &KeySymbol::Down } else { &KeySymbol::Up }, Modifiers::NONE, &library);
            return;
        }
        let pins = matches!(doc.tool, Tool::Wire { .. });
        doc.jump(forward, pins);
    }

    fn schematic_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        self.clear_confirm();
        self.status = None;
        self.desk.drawing.read(|d| d.follow());
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        // Terminals report Shift+U as either letter.
        let key = match key {
            KeySymbol::Character(c) if modifiers.shift => KeySymbol::Character(c.to_uppercase().next().unwrap_or(c)),
            k => k,
        };
        if doc.card.is_some() {
            return self.card_key(key, modifiers, session);
        }
        let step = if modifiers.shift { 5 } else { 1 };
        let Point { x, y } = doc.cursor;
        let to = match key {
            KeySymbol::Left | KeySymbol::Character('h') => Some(pt(x - step, y)),
            KeySymbol::Right | KeySymbol::Character('l') => Some(pt(x + step, y)),
            KeySymbol::Up | KeySymbol::Character('k') => Some(pt(x, y - step)),
            KeySymbol::Down | KeySymbol::Character('j') => Some(pt(x, y + step)),
            KeySymbol::Character('H') => Some(pt(x - 5, y)),
            KeySymbol::Character('L') => Some(pt(x + 5, y)),
            KeySymbol::Character('K') | KeySymbol::PageUp => Some(pt(x, y - 5)),
            KeySymbol::Character('J') | KeySymbol::PageDown => Some(pt(x, y + 5)),
            _ => None,
        };
        if let Some(to) = to {
            return Ok(doc.go(to));
        }
        match key {
            KeySymbol::Enter => return self.schematic_enter(false),
            KeySymbol::Escape => {
                doc.cancel();
                return Ok(());
            }
            KeySymbol::Character('.') => return Ok(doc.jump(true, true)),
            KeySymbol::Character(',') => return Ok(doc.jump(false, true)),
            KeySymbol::Character(']') => return Ok(doc.jump(true, false)),
            KeySymbol::Character('[') => return Ok(doc.jump(false, false)),
            KeySymbol::Character('g') => return self.ask(Prompt::FindPart, session),
            KeySymbol::Character(c @ ('+' | '=' | '-' | '_')) => {
                if !self.desk.drawing.read(|d| d.zoom_by(if matches!(c, '+' | '=') { 1 } else { -1 })) {
                    self.say(if matches!(c, '+' | '=') { "This is as near as it gets." } else { "This is as far as it gets." }, Tone::Hint);
                }
                return Ok(());
            }
            KeySymbol::Character('0') | KeySymbol::Home => return Ok(self.fit_drawing()),
            KeySymbol::Character('z') if !modifiers.control => return Ok(self.desk.drawing.read(|d| d.centre())),
            KeySymbol::Character('b') => return Ok(self.desk.plain ^= true),
            _ => {}
        }
        match (&mut doc.tool, &key) {
            (Tool::Wire { level, .. }, KeySymbol::Character(' ')) => {
                *level = Some(!level.unwrap_or(true));
                return Ok(());
            }
            (Tool::Wire { from, .. }, KeySymbol::Backspace) if from.len() > 1 => {
                from.pop();
                return Ok(());
            }
            (Tool::Place { part, .. }, KeySymbol::Character('r')) => return Ok(part.turn = (part.turn + 1) % 4),
            (Tool::Place { part, .. }, KeySymbol::Character('x')) => return Ok(part.mirror ^= true),
            _ => {}
        }
        // Any other command first drops what is moving, and ends the tool before.
        self.settle_move();
        self.schematic_command(key, modifiers, session)
    }

    fn schematic_command(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        let c = match key {
            KeySymbol::Character(c) => c,
            KeySymbol::Delete | KeySymbol::Backspace => 'd',
            _ => return Ok(()),
        };
        if modifiers.control {
            match c {
                'z' | 'Z' => self.schematic_history(!modifiers.shift),
                'y' | 'Y' => self.schematic_history(false),
                _ => {}
            }
            return Ok(());
        }
        match c {
            'a' => {
                let line = super::card::Line { text: String::new(), at: 0 };
                doc.card = Some(Card::Add { line, at: 0 });
            }
            'w' => doc.start_wire(false),
            'W' => {
                let said = match doc.ed.junction(doc.cursor) {
                    Dot::Nothing => ("A junction goes on a wire. Move the cursor to one first.", Tone::Hint),
                    Dot::Placed(_, true) => ("The two wires are connected here now. u takes it back.", Tone::Plain),
                    Dot::Placed(..) => ("Junction placed. w draws a wire from here.", Tone::Plain),
                    Dot::Removed(true) => ("The wires only cross here now. u takes it back.", Tone::Plain),
                    Dot::Removed(false) => ("Junction taken away.", Tone::Plain),
                };
                match doc.joined() {
                    Some(why) => self.say(why, Tone::Warning),
                    None => self.say(said.0, said.1),
                }
            }
            'u' => self.schematic_history(true),
            'U' => self.schematic_history(false),
            'm' => {
                if self.something_chosen() && let Some(doc) = self.desk.doc() {
                    doc.tool = Tool::Move { from: doc.cursor, fresh: false };
                }
            }
            'r' | 'x' => {
                if self.something_chosen() && let Some(doc) = self.desk.doc() {
                    if c == 'r' { doc.ed.rotate() } else { doc.ed.mirror() }
                    self.after_change();
                }
            }
            'd' => {
                if self.something_chosen() && let Some(doc) = self.desk.doc() {
                    let names: Vec<String> = doc.ed.selection.iter().filter_map(|id| doc.ed.sheet().part(*id)).map(|p| p.name.clone()).collect();
                    let n = doc.ed.selection.len();
                    doc.ed.delete();
                    doc.held = false;
                    doc.pick_here();
                    let what = if names.is_empty() { format!("{n} thing{}", if n == 1 { "" } else { "s" }) } else { names.join(", ") };
                    self.say(format!("Deleted {what}. u brings it back."), Tone::Plain);
                }
            }
            'y' => {
                if self.something_chosen() && let Some(doc) = self.desk.doc() {
                    let (n, text) = (doc.ed.selection.len(), doc.ed.copy());
                    session.copy_to_clipboard(text.clone())?;
                    self.desk.clip = text;
                    self.say(format!("Copied {n} thing{}. p pastes at the cursor, also in another schematic.", if n == 1 { "" } else { "s" }), Tone::Plain);
                }
            }
            'p' => {
                let clip = self.desk.clip.clone();
                if clip.is_empty() {
                    self.say("Nothing is copied yet. y copies what is chosen. Your terminal's own paste works too.", Tone::Hint);
                } else {
                    self.paste_schematic(&clip);
                }
            }
            'D' => {
                if self.something_chosen() && let Some(doc) = self.desk.doc() {
                    let text = doc.ed.copy();
                    self.paste_schematic(&text);
                }
            }
            's' => {
                let hits = doc.ed.hits(doc.cursor.x as f32, doc.cursor.y as f32, 0.3);
                if let Some(id) = hits.first().map(|h| h.id()) {
                    let had = doc.held && doc.ed.selection.remove(&id);
                    if !had {
                        doc.ed.selection.insert(id);
                    }
                    doc.held = !doc.ed.selection.is_empty();
                }
            }
            'v' => doc.tool = Tool::Box(doc.cursor),
            '*' => {
                doc.ed.select_all();
                doc.held = true;
            }
            'N' => {
                doc.ed.select_net(doc.cursor);
                doc.held = !doc.ed.selection.is_empty();
            }
            ' ' => {
                let here = doc.ed.hits(doc.cursor.x as f32, doc.cursor.y as f32, 0.3);
                let mut ids: Vec<u32> = here.iter().map(|h| h.id()).collect();
                let mut seen = Vec::new();
                ids.retain(|id| !seen.contains(id) && { seen.push(*id); true });
                let now = ids.iter().position(|id| doc.ed.selection.contains(id));
                doc.held = false;
                doc.ed.selection = ids.get(now.map_or(0, |i| (i + 1) % ids.len())).copied().into_iter().collect();
            }
            'e' => self.open_form(),
            'n' => {
                let label = doc.ed.hits(doc.cursor.x as f32, doc.cursor.y as f32, 0.3).into_iter().find(|h| matches!(h, Hit::Label(_)));
                match label.and_then(|h| Card::form(&doc.ed, h.id())) {
                    Some(form) => doc.card = Some(form),
                    None => return self.ask(Prompt::NetName, session),
                }
            }
            'i' => return self.enter_part(session),
            'o' => self.leave_sheet(),
            'f' => self.next_finding(),
            'F' => return self.list_findings(session),
            'A' => doc.card = Some(Card::analyses(&doc.ed.schematic().analyses)),
            'V' => self.next_readings(),
            'c' => return self.toggle_curves(session),
            'C' => self.curve_here(),
            't' => return self.toggle_code(session),
            '?' => doc.card = Some(Card::Help(0)),
            _ => {}
        }
        Ok(())
    }

    fn something_chosen(&mut self) -> bool {
        let some = self.desk.doc().is_some_and(|d| !d.ed.selection.is_empty());
        if !some {
            self.say("Nothing is here. Tab goes to the next part.", Tone::Hint);
        }
        some
    }

    /// After an edit: the warning about nets that got joined, and what is under the cursor now.
    fn after_change(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        doc.pick_here();
        if let Some(why) = doc.joined() {
            self.say(why, Tone::Warning);
        }
    }

    pub fn schematic_history(&mut self, back: bool) {
        let Some(doc) = self.desk.doc() else { return };
        let done = if back { doc.ed.undo() } else { doc.ed.redo() };
        doc.held = false;
        doc.pick_here();
        // The sheets above may be gone, or another one is open now.
        let open = doc.ed.sheet_index();
        if let Some(i) = doc.above.iter().position(|a| a.0 == open) {
            doc.above.truncate(i);
        }
        doc.above.retain(|a| a.0 < doc.ed.schematic().sheets.len());
        if !done {
            self.say(if back { "Nothing to undo." } else { "Nothing to redo." }, Tone::Hint);
        }
    }

    /// Drops what is being moved, and ends any other tool.
    pub fn settle_move(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        if let Tool::Move { from, .. } = std::mem::take(&mut doc.tool) {
            let by = doc.cursor - from;
            if by != pt(0, 0) {
                doc.ed.move_by(by);
                self.after_change();
            }
        }
    }

    /// Enter: ends or goes on with what is going on, or starts what fits the place. `again` keeps
    /// a wire short: a click ends it only on something.
    fn schematic_enter(&mut self, again: bool) -> Result<()> {
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        let at = doc.cursor;
        match std::mem::take(&mut doc.tool) {
            Tool::None => {
                let hits = doc.ed.hits(at.x as f32, at.y as f32, 0.3);
                match hits.first() {
                    Some(Hit::Label(id)) if doc.ed.sheet().junction(at).is_some_and(|l| l.id == *id) => doc.start_wire(false),
                    Some(Hit::Part(_) | Hit::Label(_) | Hit::Note(_) | Hit::Directive(_)) => self.open_form(),
                    _ => doc.start_wire(false),
                }
            }
            Tool::Wire { mut from, router, level, dragged } => {
                let last = *from.last().expect("a wire starts somewhere");
                let lands = doc.ed.hits(at.x as f32, at.y as f32, 0.1).iter().any(|h| match h {
                    Hit::Pin { .. } | Hit::WireEnd { .. } | Hit::Wire(_) => true,
                    Hit::Label(id) => doc.ed.sheet().label(*id).is_some_and(|l| l.at == at),
                    _ => false,
                });
                if at == last {
                    // Enter twice in one place ends the wire there.
                    if from.len() > 1 {
                        doc.ed.wire(&from);
                        self.after_change();
                    } else if again {
                        doc.tool = Tool::Wire { from, router, level, dragged };
                    }
                    return Ok(());
                }
                from.extend(router.route(last, at, level).into_iter().skip(1));
                if lands || dragged {
                    doc.ed.wire(&from);
                    self.after_change();
                } else {
                    doc.tool = Tool::Wire { from, router, level: None, dragged };
                }
            }
            Tool::Place { thing, part } => {
                match thing {
                    Thing::Part { .. } => drop(doc.ed.place(Part { at, ..part })),
                    Thing::Label(kind, text) => drop(doc.ed.place_label(kind, &text, at, part.turn)),
                    Thing::Directive(t) => drop(doc.ed.place_directive(&t, at)),
                    Thing::Note(t) => drop(doc.ed.place_note(&t, at)),
                }
                doc.held = false;
                if let Some(why) = doc.joined() {
                    self.say(why, Tone::Warning);
                }
            }
            Tool::Move { from, fresh } => {
                doc.tool = Tool::Move { from, fresh };
                self.settle_move();
            }
            Tool::Box(from) => {
                let f = |p: Point| (p.x as f32, p.y as f32);
                doc.ed.selection = edit::inside(doc.ed.sheet(), doc.ed.library(), f(from), f(at), true);
                doc.held = !doc.ed.selection.is_empty();
                doc.pick_here();
            }
        }
        Ok(())
    }

    fn paste_schematic(&mut self, text: &str) {
        let Some(doc) = self.desk.doc() else { return };
        if !matches!(doc.tool, Tool::None) {
            return;
        }
        if !doc.ed.paste(text, doc.cursor) {
            return self.say("This is neither a copied part nor a line of SPICE such as: R1 in out 1k", Tone::Error);
        }
        doc.held = true;
        doc.tool = Tool::Move { from: doc.cursor, fresh: true };
    }

    // ---- Cards ----

    fn open_form(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        let one = doc.ed.selection.first().copied().filter(|_| doc.ed.selection.len() == 1);
        match one.map(|id| Card::form(&doc.ed, id)) {
            Some(Some(form)) => doc.card = Some(form),
            Some(None) => self.say("There is nothing to set here.", Tone::Hint),
            None => self.say("Go to a part first. Tab goes to the next one.", Tone::Hint),
        }
    }

    fn card_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        let library = doc.ed.library().clone();
        let Some(card) = &mut doc.card else { return Ok(()) };
        let typing = matches!(card, Card::Analyses { line: Some(_), .. });
        match (&mut *card, &key) {
            (Card::Analyses { line, wrong, .. }, KeySymbol::Escape) if typing => {
                (*line, *wrong) = (None, None);
                return Ok(());
            }
            (_, KeySymbol::Escape) => {
                doc.card = None;
                return Ok(());
            }
            (Card::Analyses { .. }, KeySymbol::Character('a')) if !typing => {
                let simulator = self.desk.simulator.clone();
                let known = |line: &str| Analysis::parse(line).is_ok_and(|a| simulator.supports(&a));
                let items = NEW_ANALYSES.iter().filter(|(l, _)| known(l)).map(|(line, about)| Item::new(*line, *about, Pick::Analysis(line))).collect();
                return self.pick("Add an analysis", items, session);
            }
            _ => {}
        }
        // A step back and forth in the text of a card must not change the drawing.
        if modifiers.control {
            return Ok(());
        }
        if card.key(&key, modifiers, &library).is_some() {
            if let Card::Analyses { all, line: None, .. } = card {
                let all: Vec<Setup> = all.iter().filter_map(|(on, t)| Some(Setup { on: *on, analysis: Analysis::parse(t).ok()? })).collect();
                if all != doc.ed.schematic().analyses {
                    doc.ed.set_analyses(all);
                }
            }
            return Ok(());
        }
        match doc.card.take() {
            Some(card @ Card::Add { .. }) => {
                let Some(choice) = card.choice(&library) else { return Ok(()) };
                self.start_placing(choice.thing);
            }
            Some(Card::Form { id, entries, .. }) => self.take_form(id, &entries),
            _ => {}
        }
        Ok(())
    }

    pub fn start_placing(&mut self, thing: Thing) {
        let Some(doc) = self.desk.doc() else { return };
        let mut part = Part::default();
        if let Thing::Part { symbol, .. } = &thing {
            let Some(new) = doc.ed.new_part(symbol) else { return };
            part = new;
            thing.dress(&mut part);
        }
        doc.tool = Tool::Place { thing, part };
        doc.ed.selection.clear();
        doc.held = false;
    }

    /// Takes over what was typed in a form, as one step.
    fn take_form(&mut self, id: u32, entries: &[super::card::Entry]) {
        let Some(doc) = self.desk.doc() else { return };
        if doc.ed.sheet().part(id).is_none() {
            let text = entries.iter().map(|e| e.line.text.as_str()).collect::<Vec<_>>().join("\n");
            if entries.iter().any(|e| e.changed()) {
                doc.ed.set_text(id, text.trim());
            }
            return;
        }
        let name = entries.iter().find(|e| e.key == "name" && e.changed()).map(|e| e.line.text.trim().to_string());
        if let Some(name) = &name {
            let taken = doc.ed.sheet().parts.iter().any(|p| p.id != id && p.name.eq_ignore_ascii_case(name));
            if name.is_empty() || taken {
                let why = if taken { format!("Another part is called {name} already.") } else { "A part needs a name, such as R1.".into() };
                doc.card = Card::form(&doc.ed, id);
                return self.say(why, Tone::Error);
            }
        }
        doc.ed.edit(|s| {
            let Some(p) = s.sheets.iter_mut().flat_map(|s| &mut s.parts).find(|p| p.id == id) else { return };
            for e in entries.iter().filter(|e| e.changed()) {
                let text = solder_core::spice::value::clean(&e.line.text);
                match e.key.as_str() {
                    "name" => p.name = text,
                    "value" => p.value = text,
                    key if text.is_empty() => drop(p.params.remove(key)),
                    key => drop(p.params.insert(key.into(), text)),
                }
            }
        });
    }

    pub fn add_analysis(&mut self, line: &str) {
        let Some(doc) = self.desk.doc() else { return };
        let mut card = Card::analyses(&doc.ed.schematic().analyses);
        if let Card::Analyses { all, at, line: typed, .. } = &mut card {
            all.push((true, line.into()));
            *at = all.len() - 1;
            *typed = Some(super::card::Line::new(line));
        }
        doc.card = Some(card);
    }

    // ---- Names, sheets and mistakes ----

    pub fn name_net(&mut self, text: &str) {
        let Some(doc) = self.desk.doc() else { return };
        let text = text.trim();
        if !text.is_empty() {
            doc.ed.place_label(LabelKind::Net, text, doc.cursor, 0);
            self.after_change();
        }
    }

    /// Goes to a part, a net or a sheet by its name. Again goes to the next place of it.
    pub fn find_part(&mut self, text: Option<&str>) {
        if let Some(t) = text {
            self.desk.find = t.trim().into();
        }
        let find = self.desk.find.clone();
        self.desk.drawing.read(|d| d.follow());
        let Some(doc) = self.desk.doc().filter(|_| !find.is_empty()) else { return };
        let same = |t: &str| t.eq_ignore_ascii_case(&find);
        let n = doc.ed.netlist();
        let mut found: Vec<(usize, Point)> = Vec::new();
        for (i, s) in doc.ed.schematic().sheets.iter().enumerate() {
            found.extend(s.parts.iter().filter(|p| same(&p.name)).map(|p| (i, p.at)));
            found.extend(s.labels.iter().filter(|l| same(&l.text)).map(|l| (i, l.at)));
            if let Some(net) = n.connections.get(i).and_then(|c| c.named(&find)).filter(|n| !n.named) {
                found.extend(net.wires.iter().filter_map(|w| s.wire(*w)).map(|w| (i, w.from)).take(1));
            }
        }
        if found.is_empty() {
            let part = |s: &Sheet| s.parts.iter().filter(|p| p.value.to_lowercase().contains(&find.to_lowercase())).map(|p| p.at).collect::<Vec<_>>();
            found = doc.ed.schematic().sheets.iter().enumerate().flat_map(|(i, s)| part(s).into_iter().map(move |at| (i, at))).collect();
        }
        let now = found.iter().position(|f| *f == (doc.ed.sheet_index(), doc.cursor)).map_or(0, |i| i + 1);
        match found.get(now % found.len().max(1)).copied() {
            Some((sheet, at)) => {
                self.open_sheet(sheet);
                if let Some(doc) = self.desk.doc() {
                    doc.held = false;
                    doc.go(at);
                }
            }
            None => self.say(format!("Nothing here is called \"{find}\". Type the name of a part or net, such as R1 or out."), Tone::Hint),
        }
    }

    fn open_sheet(&mut self, sheet: usize) {
        let Some(doc) = self.desk.doc().filter(|d| d.ed.sheet_index() != sheet) else { return };
        doc.above = if sheet == 0 { Vec::new() } else { vec![(0, 0)] };
        doc.ed.open_sheet(sheet);
        doc.start();
        self.fit_drawing();
    }

    /// Into the sheet of a part, or to the file with its code.
    fn enter_part(&mut self, session: &mut Session) -> Result<()> {
        let file = self.desk.doc().and_then(|d| Some(d.folder().join(d.ed.file_of(*d.ed.selection.first()?)?)));
        match file {
            Some(f) => self.open(&f, None, session),
            None => {
                self.enter_sheet();
                Ok(())
            }
        }
    }

    fn enter_sheet(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        let part = doc.ed.selection.first().and_then(|id| doc.ed.sheet().part(*id)).map(|p| (p.id, p.symbol.clone()));
        let inside = part.and_then(|(id, s)| Some((id, doc.ed.schematic().sheet_named(s.strip_prefix("sheet:")?)?)));
        let Some((id, sheet)) = inside else {
            return self.say("Only a part that stands for a sheet has an inside. \"New sheet\" in Ctrl+P makes one.", Tone::Hint);
        };
        let above = std::mem::take(&mut doc.above);
        let from = doc.ed.sheet_index();
        doc.ed.open_sheet(sheet);
        doc.above = above.into_iter().chain([(from, id)]).collect();
        doc.start();
        self.fit_drawing();
    }

    fn leave_sheet(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        let Some((sheet, part)) = doc.above.pop() else {
            return self.say("This is the main sheet. i goes into the sheet of a part.", Tone::Hint);
        };
        doc.ed.open_sheet(sheet);
        doc.held = false;
        if let Some(at) = doc.ed.sheet().part(part).map(|p| p.at) {
            doc.go(at);
        }
        self.fit_drawing();
    }

    /// A new sheet, and the part that stands for it at the cursor.
    pub fn add_sheet(&mut self, name: &str) -> bool {
        let Some(doc) = self.desk.doc() else { return true };
        let name = name.trim();
        if name.is_empty() || doc.ed.schematic().sheet_named(name).is_some() {
            let why = if name.is_empty() { "A sheet needs a name, such as filter.".into() } else { format!("There is a sheet {name} already. a, then its name, places it once more.") };
            self.say(why, Tone::Error);
            return false;
        }
        let name = solder_core::schematic::nets::word(name);
        doc.ed.edit(|s| {
            let mut sheet = Sheet::named(&name);
            // Something to connect to from the beginning.
            for (i, (kind, text)) in [(LabelKind::Input, "in"), (LabelKind::Output, "out")].into_iter().enumerate() {
                sheet.labels.push(Label { id: s.next_id() + i as u32, kind, text: text.into(), at: pt(i as i32 * 12, 0), turn: if i == 0 { 2 } else { 0 } });
            }
            s.sheets.push(sheet);
        });
        self.start_placing(Thing::Part { symbol: format!("sheet:{name}"), value: String::new(), params: Default::default() });
        self.say(format!("Enter places the sheet {name}, then i goes inside. Its names of the kinds input, output and port are its pins."), Tone::Hint);
        true
    }

    pub fn choose_block(&mut self, session: &mut Session) -> Result<()> {
        let mut items: Vec<Item> = block::LANGUAGES.into_iter().map(|l| Item::new(block::title(l), block::about(l), Pick::Block(l))).collect();
        // Their shafts and what they notice mean something only on the breadboard.
        if self.view != crate::app::View::Schematic {
            items.extend(EXAMPLES.iter().enumerate().map(|(i, e)| Item::new(format!("{} in Verilog-A", e.title), e.about, Pick::BlockExample(i))));
        }
        self.pick("New block", items, session)
    }
    /// Puts a ready module into the project, and hangs it at the cursor.
    pub fn add_block_example(&mut self, ix: usize) {
        let made = EXAMPLES[ix].create(&self.project.root);
        self.place_block(made);
    }
    /// Hangs a new part of the project at the cursor.
    fn place_block(&mut self, made: Result<String, String>) -> bool {
        match made {
            Ok(id) => {
                self.sync_parts();
                if let Some(own) = self.sheet.shelf.parts().into_iter().find(|o| o.id == id) {
                    self.sheet.tool = crate::canvas::Tool::Place { kind: own.spec.kind, turns: 0 };
                }
                self.say(format!("Enter places it. Its code is in {}.", solder_core::own::path(&id)), Tone::Hint);
                true
            }
            Err(e) => {
                self.say(e, Tone::Error);
                false
            }
        }
    }
    /// Writes a new module, and hangs it at the cursor.
    pub fn add_block(&mut self, language: Language, line: &str) -> bool {
        if self.view != crate::app::View::Schematic {
            let folder = self.project.root.join(solder_core::own::FOLDER);
            let made = Block::read(line, language).and_then(|b| b.create(&folder, language));
            return self.place_block(made);
        }
        let Some(doc) = self.desk.doc() else { return true };
        let folder = doc.folder().to_path_buf();
        match Block::read(line, language).and_then(|b| b.create(&folder, language)) {
            Ok(file) => {
                self.add_part_file(&file);
                self.say(format!("Enter places it, then i opens its code in {file}."), Tone::Hint);
                true
            }
            Err(e) => {
                self.say(e, Tone::Error);
                false
            }
        }
    }

    pub fn choose_part_file(&mut self, session: &mut Session) -> Result<()> {
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        let files = solder_core::schematic::files_with_parts(doc.folder());
        if files.is_empty() {
            self.say("There is no .v, .sv, .va or .lib file in the folder of this schematic.", Tone::Hint);
            return Ok(());
        }
        self.pick("Part from a file", files.into_iter().map(|f| Item::new(f.clone(), "", Pick::PartFile(f))).collect(), session)
    }
    pub fn add_part_file(&mut self, file: &str) {
        let Some(doc) = self.desk.doc() else { return };
        let folder = doc.folder().to_path_buf();
        match doc.ed.add_file(&folder, file) {
            Ok(ids) => {
                self.start_placing(Thing::Part { symbol: ids[0].clone(), value: String::new(), params: Default::default() });
                let more = if ids.len() > 1 { format!(" {} has {} parts; a, then a name, finds the others.", file, ids.len()) } else { String::new() };
                self.say(format!("Enter places it.{more}"), Tone::Hint);
            }
            Err(e) => self.say(e, Tone::Error),
        }
    }

    fn next_finding(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        let all = doc.ed.findings();
        let here = (doc.ed.sheet_index(), doc.cursor);
        let count = all.len() + doc.problems().len();
        if count == 0 {
            return self.say("No mistakes found.", Tone::Success);
        }
        // Goes on from the last one, and starts anew from anywhere else.
        let next = match self.desk.fault {
            Some((i, at)) if at == here => (i + 1) % count,
            _ => all.iter().position(|f| f.at.is_some_and(|at| (f.sheet, at) == here)).map_or(0, |i| (i + 1) % count),
        };
        self.show_finding(next);
    }

    pub fn show_finding(&mut self, ix: usize) {
        self.desk.drawing.read(|d| d.follow());
        let all = self.desk.doc().map(|d| d.ed.findings()).unwrap_or_default();
        match all.get(ix) {
            Some(f) => self.go_to_finding(f.clone()),
            None => self.show_problem(ix - all.len()),
        }
        self.desk.fault = self.desk.doc().map(|d| (ix, (d.ed.sheet_index(), d.cursor)));
    }

    fn go_to_finding(&mut self, f: Finding) {
        self.open_sheet(f.sheet);
        let Some(doc) = self.desk.doc() else { return };
        doc.held = false;
        if let Some(at) = f.at {
            doc.go(at);
        }
        self.say(f.message, if f.severity == Severity::Error { Tone::Error } else { Tone::Warning });
    }

    pub fn list_findings(&mut self, session: &mut Session) -> Result<()> {
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        let all = doc.ed.findings();
        let more = doc.problems();
        if all.is_empty() && more.is_empty() {
            self.say("No mistakes found.", Tone::Success);
            return Ok(());
        }
        let word = |s| if s == Severity::Error { "error" } else { "warning" };
        let lines = all.iter().map(|f| (&f.message, f.severity)).chain(more.iter().map(|(p, _)| (&p.message, p.severity)));
        let items = lines.enumerate().map(|(i, (m, s))| Item::new(m.clone(), word(s), Pick::Finding(i))).collect();
        self.pick("Mistakes", items, session)
    }

    // ---- Mouse ----

    fn schematic_mouse(&mut self, column: u16, row: u16, kind: PointerKind, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        let (place, zoom, card, text) = self.desk.drawing.read(|d| (d.place(column, row), d.zoom(), d.card_row(column, row), d.text_at(column, row)));
        let at = pt(place.0.round() as i32, place.1.round() as i32);
        if let PointerKind::Wheel { x, y } = kind {
            let (x, y) = if modifiers.shift { (y, x) } else { (x, y) };
            if modifiers.control {
                self.desk.drawing.read(|d| d.zoom_by(if y < 0 { 1 } else { -1 }));
            } else if card.is_some() {
                self.schematic_jump(y > 0);
            } else {
                self.desk.drawing.read(|d| d.pan(x as i32 * zoom.0, y as i32 * zoom.1));
            }
            return Ok(());
        }
        let pulled = self.desk.pressed.is_some_and(|p| p.0 != at);
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        if let (Some(row), PointerKind::Down(PointerButton::Left)) = (card, kind) {
            match &mut doc.card {
                Some(Card::Add { at, .. }) if row > 0 => {
                    *at = row - 1;
                    return self.card_key(KeySymbol::Enter, Modifiers::NONE, session);
                }
                Some(Card::Form { entries, at, .. }) => *at = row.min(entries.len() - 1),
                Some(Card::Analyses { all, at, line: None, .. }) if row < all.len() => {
                    *at = row;
                    return self.card_key(KeySymbol::Character(' '), Modifiers::NONE, session);
                }
                _ => {}
            }
            return Ok(());
        }
        match kind {
            PointerKind::Down(PointerButton::Right) => {
                doc.card = None;
                doc.cancel();
            }
            PointerKind::Down(PointerButton::Left) => {
                self.clear_confirm();
                self.status = None;
                let Some(doc) = self.desk.doc() else { return Ok(()) };
                doc.card = None;
                if !matches!(doc.tool, Tool::None) {
                    doc.go(at);
                    return self.schematic_enter(true);
                }
                let twice = self.desk.clicked.is_some_and(|(p, t)| p == at && t.elapsed().as_millis() < 400);
                self.desk.clicked = Some((at, std::time::Instant::now()));
                let Some(doc) = self.desk.doc() else { return Ok(()) };
                // What is exactly under the mouse, not at the next point of the grid.
                let named = text.and_then(|id| if doc.ed.sheet().part(id).is_some() { Some(Hit::Part(id)) } else { doc.ed.sheet().label(id).map(|_| Hit::Label(id)) });
                let hit = named.or(doc.ed.hits(place.0, place.1, 0.5).first().copied());
                let known = hit.is_some_and(|h| doc.ed.selection.contains(&h.id()));
                if modifiers.shift || modifiers.control {
                    if let Some(h) = hit {
                        doc.held = true;
                        if !doc.ed.selection.remove(&h.id()) {
                            doc.ed.selection.insert(h.id());
                        }
                    }
                    doc.cursor = at;
                    return Ok(());
                }
                if !(doc.held && known) {
                    doc.held = false;
                    doc.go(at);
                    doc.ed.selection = hit.map(|h| h.id()).into_iter().collect();
                }
                // Beside a name the cursor belongs on the part, where Enter opens its values.
                let part = named.and_then(|h| doc.ed.sheet().part(h.id())).map(|p| p.at);
                doc.cursor = part.unwrap_or(at);
                self.desk.pressed = Some((at, hit));
                if twice && hit.is_some() {
                    self.desk.pressed = None;
                    self.open_form();
                }
            }
            PointerKind::Drag(PointerButton::Left) if !matches!(doc.tool, Tool::None) || pulled => {
                if matches!(doc.tool, Tool::None) {
                    // From a pin or the end of a wire a drag draws a wire, from a part it moves the part.
                    let dot = |at| self.desk.docs[self.desk.at].ed.sheet().junction(at).is_some();
                    match self.desk.pressed {
                        Some((from, Some(hit))) if (matches!(hit, Hit::Pin { .. } | Hit::WireEnd { .. }) || dot(from)) && self.desk.docs[self.desk.at].ed.selection.len() < 2 => {
                            let doc = &mut self.desk.docs[self.desk.at];
                            doc.cursor = from;
                            doc.start_wire(true);
                        }
                        Some((from, Some(_))) => self.desk.docs[self.desk.at].tool = Tool::Move { from, fresh: false },
                        Some((from, None)) => self.desk.docs[self.desk.at].tool = Tool::Box(from),
                        None => return Ok(()),
                    }
                }
                self.desk.docs[self.desk.at].go(at);
            }
            PointerKind::Up(PointerButton::Left) if self.desk.pressed.take().is_some_and(|(from, _)| from != at) => {
                return self.schematic_enter(false);
            }
            _ => {}
        }
        Ok(())
    }

    /// Keys that make sense right now, for the bottom line.
    pub fn schematic_hints(&self) -> Vec<(&'static str, &'static str)> {
        let Desk { docs, at, .. } = &self.desk;
        let Some(doc) = docs.get(*at) else { return vec![("^P", "Commands"), ("F2", "Code")] };
        if self.desk.pane == Pane::Code {
            let back = if doc.code.waits() { "Old text" } else { "Drawing" };
            return vec![("type", "Change values"), ("Tab", "Next value"), ("^Z", "Undo"), ("Esc", back), ("^S", "Save"), ("F5", "Simulate")];
        }
        if self.desk.pane == Pane::Curves {
            return vec![("?", "Keys"), ("←→", "Cursor"), ("b", "Second one"), ("+-0", "Zoom"), ("Tab", "Analysis"), ("s", "Choose"), ("a", "Add"), ("d", "Remove"), ("m", "Measure"), ("x", "Log"), ("e", "CSV"), ("Esc", "Drawing")];
        }
        match (&doc.card, &doc.tool) {
            (Some(Card::Add { .. }), _) => vec![("type", "10k, npn .."), ("↑↓", "Choose"), ("Enter", "Take"), ("Esc", "Close")],
            (Some(Card::Form { .. }), _) => vec![("↑↓", "Field"), ("←→", "Choice"), ("Enter", "Take over"), ("Esc", "Drop")],
            (Some(Card::Analyses { line: Some(_), .. }), _) => vec![("Enter", "Take the line"), ("Esc", "Drop")],
            (Some(Card::Analyses { .. }), _) => vec![("Space", "On or off"), ("a", "Add"), ("e", "Edit"), ("d", "Delete"), ("Esc", "Close")],
            (Some(Card::Read { .. }), _) => vec![("Esc", "Close")],
            (Some(Card::Help(_)), _) => vec![("↑↓", "More"), ("Esc", "Close")],
            (_, Tool::Wire { .. }) => vec![("Enter", "Corner or end"), ("Tab", "Next pin"), ("Space", "Other way"), ("Esc", "Stop")],
            (_, Tool::Place { .. }) => vec![("Enter", "Put here"), ("r", "Rotate"), ("x", "Mirror"), ("Esc", "Stop")],
            (_, Tool::Move { .. }) => vec![("Enter", "Drop"), ("r", "Rotate"), ("Esc", "Put back")],
            (_, Tool::Box(_)) => vec![("Enter", "Choose"), ("Esc", "Stop")],
            _ => {
                let part = !doc.ed.selection.is_empty();
                let mut keys = vec![("?", "Keys"), ("a", "Add"), ("w", "Wire"), ("F5", "Simulate")];
                if part {
                    keys.extend([("e", "Values"), ("m", "Move"), ("r", "Rotate"), ("d", "Delete")]);
                }
                keys.extend([("Tab", "Next"), ("t", "SPICE"), ("u", "Undo"), ("+-0", "Zoom"), ("^S", "Save"), ("F2", "Code")]);
                keys
            }
        }
    }

    pub fn schematic_action(&mut self, action: u64) {
        let forward = action == actions::NEXT_PIN;
        match self.desk.pane {
            Pane::Drawing => self.schematic_jump(forward),
            Pane::Code => self.next_value(forward),
            Pane::Curves => self.next_analysis(forward),
        }
    }
}

/// The question for a prompt about a schematic, and a hint for the empty field.
pub fn question(app: &App, prompt: Prompt) -> Option<(String, String)> {
    Some(match prompt {
        Prompt::NewSchematic(example) => (" New schematic: ".into(), format!("Enter for {}, or type another name", app.schematic_name(example))),
        Prompt::FindPart => (" Go to: ".into(), "a part or a net, such as R1 or out".into()),
        Prompt::NetName => (" Name of this net: ".into(), "such as out. The same name twice connects both places".into()),
        Prompt::AddCurve => (" Curve: ".into(), "such as v(out)-v(in), db(v(out)) or i(V1)".into()),
        Prompt::ExportCurves => (" Write the curves to: ".into(), format!("Enter for {}, or type another name", app.curves_file())),
        Prompt::NewBlock(l) => (format!(" New {} block: ", block::title(l)), format!("such as {}; Esc cancels", block::example(l))),
        Prompt::NewSheet => (" New sheet: ".into(), "a name such as filter; Esc cancels".into()),
        _ => return None,
    })
}
