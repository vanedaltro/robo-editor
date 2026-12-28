//! Editing circuit.json in the terminal: keys, mouse, undo and the file.

use solder_core::board::Pad;
use solder_core::circuit::board_pad;
use crate::app::{App, Connection, Prompt, Tone, View};
use crate::canvas::{Canvas, HELP, Hit, Spot, Tool, WIRE_NAMES, end_name, ghost, menu, part_title, things_at, wire_ink};
use crate::view::{self, COPPER, DIM, RED, SILK, severity_color};
use anyhow::Result;
use solder_core::circuit::{Circuit, End, Kind, Part, Value};
use solder_core::mishap::Mishap;
use solder_core::own::Shelf;
use solder_core::edit::{History, format_value, parse_value, wire_color};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use termite::widget_api::{WidgetHandle, WidgetInput};
use termite::{KeySymbol, Modifiers, PointerButton, PointerKind, Session};

/// How often circuit.json is compared with what was last read.
const WATCH: Duration = Duration::from_secs(1);
/// How far the cursor may leave the drawn parts.
const MARGIN: i32 = 20;

/// The circuit view. The circuit itself is `App::circuit`.
pub struct Sheet {
    pub cursor: Spot,
    /// A part or wire id.
    pub selected: Option<u32>,
    pub tool: Tool,
    pub canvas: WidgetHandle<Canvas>,
    /// The parts from the project's own files.
    shelf: Shelf,
    history: History,
    /// The circuit as last read or written, to tell whether there are changes.
    saved: Option<Circuit>,
    /// The text of the file at that time.
    pub on_disk: Option<String>,
    /// A version by another program the user was told about.
    pub theirs: Option<Option<String>>,
    /// Why there is no circuit. Such a file is never written.
    pub unreadable: String,
    /// What is broken on purpose, in this and the next simulation. Not saved.
    pub mishaps: Vec<Mishap>,
    listing: bool,
    looked_at: Instant,
    /// The hole or leg where the mouse went down.
    pressed_on: Option<End>,
    find: String,
    /// The part whose values the user went through, and the value they stopped at.
    setting: (u32, usize),
}

/// The values of a part that can be set. Every form and key goes through these two.
pub fn settings(p: &Part) -> Vec<(Value, f64)> {
    fixed(p).map(|v| (v, p.value)).into_iter().chain(p.dials()).collect()
}

/// A value that belongs to the part itself, such as ohms. It comes before the dials.
fn fixed(p: &Part) -> Option<Value> {
    p.kind.spec().value.filter(|v| !v.live)
}

fn set_setting(p: &mut Part, ix: usize, to: f64) {
    match (fixed(p), ix) {
        (Some(_), 0) => p.value = to,
        (Some(_), ix) => p.set_dial(ix - 1, to),
        (None, ix) => p.set_dial(ix, to),
    }
}

impl Sheet {
    pub fn new(app_board: &'static solder_core::board::Board) -> Self {
        Self {
            cursor: (0, 0),
            selected: None,
            tool: Tool::None,
            canvas: WidgetHandle::new(Canvas::new(app_board)),
            shelf: Shelf::default(),
            history: History::default(),
            saved: None,
            on_disk: None,
            theirs: None,
            unreadable: String::new(),
            mishaps: Vec::new(),
            listing: false,
            looked_at: Instant::now(),
            pressed_on: None,
            find: String::new(),
            setting: (0, 0),
        }
    }
}

impl App {
    // ---- File ----

    pub fn circuit_path(&self) -> PathBuf {
        self.project.root.join(Circuit::FILE)
    }

    fn circuit_text(&self) -> Option<String> {
        std::fs::read_to_string(self.circuit_path()).ok()
    }

    /// Reads circuit.json. What was on screen can still be brought back with undo,
    /// and changes stay on screen if the file cannot be read.
    pub fn load_circuit(&mut self) {
        let now = self.circuit_text();
        self.sheet.shelf = Shelf::of(&self.project.root);
        self.sheet.tool = Tool::None;
        if !self.sheet.mishaps.is_empty() {
            self.sheet.mishaps.clear();
            self.give_mishaps();
        }
        let read = Circuit::load(&self.project.root, self.project.board);
        if let Err(e) = &read
            && self.circuit_dirty()
        {
            // `on_disk` stays as it was, so saving still asks before it replaces the file.
            self.sheet.theirs = Some(now);
            return self.say(format!("circuit.json on disk cannot be read, so your version stays. Ctrl+S replaces the file with it. ({e:#})"), Tone::Error);
        }
        self.sheet.on_disk = now;
        self.sheet.theirs = None;
        let old = self.circuit.take();
        match read {
            Ok(c) => {
                let written = self.sheet.on_disk.as_ref().map_or(c.wires.len(), |t| Circuit::count_wires(t));
                if written > c.wires.len() {
                    let lost = written - c.wires.len();
                    self.say(
                        format!("{lost} wires in circuit.json end on legs this board does not have. Saving the circuit removes them."),
                        Tone::Warning,
                    );
                }
                self.sheet.saved = Some(c.clone());
                if let Some(old) = old.filter(|old| *old != c) {
                    self.sheet.history.remember(old);
                }
                self.circuit = Some(c);
            }
            Err(e) => {
                self.sheet.unreadable = format!("{e:#}");
                self.say(format!("{e:#}"), Tone::Error);
            }
        }
        let known = |id: &u32| self.circuit.as_ref().is_some_and(|c| c.part(*id).is_some() || c.wires.iter().any(|w| w.id == *id));
        self.sheet.selected = self.sheet.selected.filter(known);
        self.circuit_edited();
    }

    /// The project got another board, which may have fewer legs.
    pub fn retarget_circuit(&mut self, old: &'static solder_core::board::Board, board: &'static solder_core::board::Board) {
        // The file is still one for the old board.
        self.project.board = old;
        self.load_circuit();
        self.project.board = board;
        self.sheet.canvas.update(|c| c.board = board);
        if let Some(c) = &mut self.circuit {
            c.change_board(old, board);
            self.save_circuit();
        }
    }

    pub fn circuit_dirty(&self) -> bool {
        self.circuit.is_some() && self.circuit != self.sheet.saved
    }

    /// Looks for changes by another program, about once a second. Returns whether the screen changed.
    pub fn watch_circuit(&mut self) -> bool {
        if self.sheet.looked_at.elapsed() < WATCH {
            return false;
        }
        self.sync_schematics() | self.sync_circuit() | self.sync_world()
    }

    /// Takes a newer circuit.json, unless there are changes here that it would replace.
    pub fn sync_circuit(&mut self) -> bool {
        self.sheet.looked_at = Instant::now();
        let parts = self.sync_parts();
        let now = self.circuit_text();
        if now == self.sheet.on_disk {
            return self.sheet.theirs.take().is_some() || parts;
        }
        if !self.circuit_dirty() {
            self.load_circuit();
            if self.circuit.is_some() {
                self.say("circuit.json was changed by another program. This is the new version.", Tone::Hint);
            }
            return true;
        }
        if self.sheet.theirs.as_ref() == Some(&now) {
            return parts;
        }
        self.sheet.theirs = Some(now);
        self.say("circuit.json was changed by another program. Ctrl+S keeps yours, L in the circuit loads theirs.", Tone::Warning);
        true
    }

    /// Takes over parts whose files have changed, also into a running simulation.
    pub fn sync_parts(&mut self) -> bool {
        let shelf = Shelf::of(&self.project.root);
        if shelf == self.sheet.shelf {
            return false;
        }
        self.sheet.shelf = shelf;
        // A part that is being placed may be gone, and so may the one a list pointed at.
        if matches!(self.sheet.tool, Tool::Place { kind: Kind::Own(_), .. } | Tool::Choose { .. }) {
            self.sheet.tool = Tool::None;
        }
        self.finish_move();
        let clean = !self.circuit_dirty();
        if let Some(c) = &mut self.circuit {
            let before = c.clone();
            let lost = c.fit(&self.sheet.shelf);
            if lost > 0 {
                self.sheet.history.remember(before);
                self.say(format!("{lost} wires ended at legs that a part's file no longer has, so they are gone. u in the circuit brings them back once the legs are back."), Tone::Warning);
            } else if clean {
                self.sheet.saved = self.circuit.clone();
            }
        }
        self.circuit_edited();
        true
    }

    pub fn save_circuit(&mut self) {
        self.finish_move();
        let Some(circuit) = self.circuit.clone() else {
            return self.say("circuit.json cannot be read, so it is left as it is. Fix it in the editor first.", Tone::Error);
        };
        let now = self.circuit_text();
        if now != self.sheet.on_disk && !self.confirmed_overwrite(&self.circuit_path()) {
            self.ask_overwrite(self.circuit_path());
            return self.say("circuit.json was changed by another program. Ctrl+S again replaces it with yours, L loads theirs.", Tone::Warning);
        }
        self.clear_confirm();
        if let Err(e) = circuit.save(&self.project.root) {
            return self.say(format!("Cannot save circuit.json: {e}"), Tone::Error);
        }
        self.sheet.saved = Some(circuit);
        self.sheet.on_disk = self.circuit_text();
        self.sheet.theirs = None;
        self.say("Saved circuit.json", Tone::Success);
    }

    /// Rechecks the circuit and hands it to a running simulation.
    fn circuit_edited(&mut self) {
        self.list_problems();
        if let (Some(Connection::Simulation(s)), Some(c)) = (&self.link, &self.circuit) {
            s.set_circuit(c.clone());
        }
        if let Some(c) = &self.circuit
            && self.sheet.mishaps.iter().any(|m| !m.fits(c))
        {
            self.sheet.mishaps.retain(|m| m.fits(c));
            self.give_mishaps();
        }
        self.world_follows_circuit();
    }

    /// Hands what is broken to a running simulation.
    pub fn give_mishaps(&self) {
        if let Some(Connection::Simulation(s)) = &self.link {
            s.set_mishaps(self.sheet.mishaps.clone());
        }
    }

    /// Breaks the chosen part or wire in the next way it can fail, and mends it after the last.
    fn break_next(&mut self) {
        let (Some(id), Some(c)) = (self.sheet.selected, &self.circuit) else {
            return self.say("Move to a part or a wire to break it.", Tone::Hint);
        };
        let all = Mishap::of(c, id, self.project.board);
        if all.is_empty() {
            return self.say("Nothing to break here. Choose a wire or another part.", Tone::Hint);
        }
        let now = all.iter().position(|m| self.sheet.mishaps.contains(m));
        self.sheet.mishaps.retain(|m| m.at() != id);
        let next = all.get(now.map_or(0, |i| i + 1)).copied();
        let text = match next {
            Some(m) => format!("{}, only in the simulation. x tries the next, X mends all.", m.title(c, self.project.board)),
            None => "Mended.".into(),
        };
        self.sheet.mishaps.extend(next);
        self.give_mishaps();
        self.say(text, if next.is_some() { Tone::Warning } else { Tone::Success });
    }

    // ---- Edits ----

    /// Applies an undoable change.
    pub fn edit_circuit(&mut self, change: impl FnOnce(&mut Circuit)) {
        let Some(c) = &mut self.circuit else { return };
        let before = c.clone();
        change(c);
        self.commit(before);
    }

    fn commit(&mut self, before: Circuit) {
        if self.circuit.as_ref() != Some(&before) {
            self.sheet.history.remember(before);
            self.circuit_edited();
        }
    }

    fn step_history(&mut self, back: bool) {
        let board = self.project.board;
        let Some(c) = &mut self.circuit else { return };
        if !self.sheet.history.step(back, c) {
            return self.say(if back { "Nothing to undo." } else { "Nothing to redo." }, Tone::Hint);
        }
        c.fit(&self.sheet.shelf);
        c.prune(board);
        self.circuit_edited();
        self.select_here();
    }

    /// Drops parts being moved where they are now, and ends any other tool.
    pub fn finish_move(&mut self) {
        if let Tool::Move { before, .. } = std::mem::take(&mut self.sheet.tool) {
            self.commit(before);
        }
    }

    fn cancel_tool(&mut self) {
        if let Tool::Move { parts, before, from, chosen } = std::mem::take(&mut self.sheet.tool) {
            // Only the places: knobs may have been turned on the bench meanwhile.
            for id in parts {
                if let (Some(p), Some(old)) = (self.circuit.as_mut().and_then(|c| c.part_mut(id)), before.part(id)) {
                    (p.x, p.y) = (old.x, old.y);
                }
            }
            self.sheet.cursor = from;
            self.sheet.selected = Some(chosen);
            // A simulation started meanwhile has the moved parts.
            self.circuit_edited();
        }
    }

    /// Turns a knob by a share of its range. As on the desktop, this cannot be undone.
    pub fn turn_knob(&mut self, id: u32, share: f64) -> bool {
        let Some((ix, v, now)) = self.setting(id).filter(|s| s.1.live) else { return false };
        let Some(part) = self.circuit.as_mut().and_then(|c| c.part_mut(id)) else { return false };
        set_setting(part, ix, (now + share * (v.max - v.min)).clamp(v.min, v.max));
        self.circuit_edited();
        true
    }

    /// The value the keys change: its position, what it is and where it stands.
    pub fn setting(&self, id: u32) -> Option<(usize, Value, f64)> {
        let all = settings(self.circuit.as_ref()?.part(id)?);
        let ix = if self.sheet.setting.0 == id { self.sheet.setting.1 % all.len().max(1) } else { 0 };
        all.get(ix).map(|(v, now)| (ix, *v, *now))
    }

    /// Goes to the next value of a part that has several, such as the axes of a sensor.
    pub fn next_setting(&mut self, id: u32) {
        let Some((ix, ..)) = self.setting(id) else {
            return self.say("This part has no value to set.", Tone::Hint);
        };
        self.sheet.setting = (id, ix + 1);
        if let Some((_, v, now)) = self.setting(id) {
            self.say(format!("Now setting {}: {} {}", v.label, format_value(now), v.unit), Tone::Plain);
        }
    }

    /// Stores a typed value. Returns false when it cannot be used, so it is asked again.
    pub fn set_value(&mut self, id: u32, text: &str) -> bool {
        let Some((ix, v, _)) = self.setting(id) else { return true };
        // The unit may be typed as well.
        let number = text.trim().strip_suffix(v.unit).unwrap_or(text.trim());
        let Some(x) = parse_value(number).filter(|x| (v.min..=v.max).contains(x)) else {
            self.say(format!("Type a number from {} to {} {}.", format_value(v.min), format_value(v.max), v.unit), Tone::Error);
            return false;
        };
        self.edit_circuit(|c| {
            if let Some(p) = c.part_mut(id) {
                set_setting(p, ix, x);
            }
        });
        true
    }

    fn chosen_part(&mut self) -> Option<u32> {
        let id = self.sheet.selected.filter(|id| self.circuit.as_ref().is_some_and(|c| c.part(*id).is_some()));
        if id.is_none() {
            self.say("Move to a part first. [ and ] go from one to the next.", Tone::Hint);
        }
        id
    }

    fn rotate(&mut self) {
        if let Tool::Place { turns, .. } = &mut self.sheet.tool {
            *turns = (*turns + 1) % 4;
            return;
        }
        let Some(id) = self.chosen_part() else { return };
        if self.circuit.as_ref().and_then(|c| c.part(id)).is_some_and(|p| p.kind.columns().is_some()) {
            return self.say("A breadboard cannot be rotated.", Tone::Hint);
        }
        self.edit_circuit(|c| {
            if let Some(p) = c.part_mut(id) {
                p.turns = (p.turns + 1) % 4;
            }
        });
    }

    fn remove(&mut self) {
        let Some(c) = &self.circuit else { return };
        let Some(id) = self.sheet.selected else {
            return self.say("Move to a part or a wire first.", Tone::Hint);
        };
        let name = match c.part(id) {
            Some(p) if p.kind == Kind::Board => {
                return self.say("The ESP32 board stays in the circuit. To use another one, set the board of the project.", Tone::Hint);
            }
            Some(p) => part_title(p),
            None => "the wire".into(),
        };
        self.edit_circuit(|c| c.remove(id));
        self.select_here();
        self.say(format!("Deleted {name}. u brings it back."), Tone::Plain);
    }

    /// The next colour of a wire, or the next type of a part.
    fn recolor(&mut self) {
        let Some(id) = self.sheet.selected else {
            return self.say("Move to a part or a wire first.", Tone::Hint);
        };
        let models = self.circuit.as_ref().and_then(|c| c.part(id)).map(|p| p.kind.spec().models.len());
        if models.is_some_and(|n| n < 2) {
            return self.say("This part comes in one type only.", Tone::Hint);
        }
        self.edit_circuit(|c| {
            if let Some(p) = c.part_mut(id) {
                p.model = (p.model + 1) % models.unwrap_or(1);
            } else if let Some(w) = c.wires.iter_mut().find(|w| w.id == id) {
                w.color = (w.color + 1) % WIRE_NAMES.len();
            }
        });
    }

    fn start_move(&mut self) {
        let Some(id) = self.chosen_part() else { return };
        let Some(c) = &self.circuit else { return };
        self.sheet.tool = Tool::Move { parts: c.carried(id, self.project.board), before: c.clone(), from: self.sheet.cursor, chosen: id };
    }

    /// Enter: ends what is going on, or starts a wire.
    fn enter(&mut self) {
        let board = self.project.board;
        let Some(c) = &self.circuit else { return };
        let end = c.end_at(self.sheet.cursor.0, self.sheet.cursor.1, board);
        match std::mem::take(&mut self.sheet.tool) {
            Tool::Help(_) => {}
            Tool::None => match end {
                Some(e) => self.sheet.tool = Tool::Wire(e),
                None => self.say("Wires start at a hole or at the leg of a part.", Tone::Hint),
            },
            Tool::Wire(from) => match end {
                Some(to) if to != from => {
                    let color = wire_color(c, from, to, board);
                    let mut joined = false;
                    self.edit_circuit(|c| joined = c.connect(from, to, color));
                    self.select_here();
                    if !joined {
                        self.say("A wire already joins these two.", Tone::Hint);
                    }
                }
                // Pressing Enter twice in one place takes the wire back.
                Some(_) => {}
                None => {
                    self.sheet.tool = Tool::Wire(from);
                    self.say("Wires end at a hole or at the leg of a part.", Tone::Hint);
                }
            },
            Tool::Choose { filter, at } => match menu(&filter, &self.sheet.shelf.parts()).get(at) {
                Some(s) => self.sheet.tool = Tool::Place { kind: s.kind, turns: 0 },
                None => self.sheet.tool = Tool::Choose { filter, at },
            },
            Tool::Place { kind, turns } => {
                let (x, y) = self.sheet.cursor;
                let mut id = 0;
                self.edit_circuit(|c| {
                    id = c.add(kind, x, y);
                    if let Some(p) = c.part_mut(id) {
                        p.turns = turns;
                    }
                });
                self.sheet.selected = Some(id);
            }
            Tool::Move { before, .. } => self.commit(before),
        }
    }

    // ---- Cursor ----

    fn go(&mut self, to: Spot) {
        let Some(c) = &mut self.circuit else { return };
        let board = self.project.board;
        let edges = c.parts.iter().map(|p| p.bounds(board));
        let (l, t, r, b) = edges.fold((0f32, 0f32, 0f32, 0f32), |a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
        let to = (to.0.clamp(l as i32 - MARGIN, r as i32 + MARGIN), to.1.clamp(t as i32 - MARGIN, b as i32 + MARGIN));
        let (dx, dy) = (to.0 - self.sheet.cursor.0, to.1 - self.sheet.cursor.1);
        self.sheet.cursor = to;
        if let Tool::Move { parts, .. } = &self.sheet.tool {
            for id in parts {
                if let Some(p) = c.part_mut(*id) {
                    (p.x, p.y) = (p.x + dx, p.y + dy);
                }
            }
        } else {
            self.select_here();
        }
    }

    fn select_here(&mut self) {
        let c = self.circuit.as_ref();
        self.sheet.selected = c.and_then(|c| things_at(c, self.sheet.cursor, self.project.board).first().copied());
    }

    /// Selects a part or wire and goes to it.
    pub fn select(&mut self, id: u32) {
        let Some(c) = &self.circuit else { return };
        let at = c.part(id).map(|p| (p.x, p.y)).or_else(|| {
            let w = c.wires.iter().find(|w| w.id == id)?;
            c.end_position(w.a, self.project.board)
        });
        if let Some(at) = at {
            self.go(at);
            if !matches!(self.sheet.tool, Tool::Move { .. }) {
                self.sheet.selected = Some(id);
            }
        }
    }

    fn step_selection(&mut self, forward: bool) {
        let Some(c) = &self.circuit else { return };
        let ids: Vec<u32> = c.parts.iter().map(|p| p.id).chain(c.wires.iter().map(|w| w.id)).collect();
        let now = self.sheet.selected.and_then(|id| ids.iter().position(|i| *i == id));
        let next = match now {
            Some(i) => (i + if forward { 1 } else { ids.len() - 1 }) % ids.len(),
            None if forward => 0,
            None => ids.len().saturating_sub(1),
        };
        if let Some(id) = ids.get(next) {
            self.select(*id);
        }
    }

    /// Goes to the next place with this name: a pin, a hole, `LED A`, a part or `#7`.
    pub fn go_to_name(&mut self, text: Option<&str>) {
        if let Some(t) = text {
            self.sheet.find = t.trim().to_lowercase();
        }
        let find = self.sheet.find.clone();
        let Some(c) = self.circuit.as_ref().filter(|_| !find.is_empty()) else { return };
        let board = self.project.board;
        let pin = format!("gpio{find}");
        let ends = c.parts.iter().flat_map(|p| (0..p.terminal_count(board)).map(move |t| (p, t)));
        let mut found: Vec<Spot> = ends
            .filter(|(p, t)| {
                let name = p.terminal_name(*t, board).to_lowercase();
                name == find || (p.kind == Kind::Board && name == pin) || end_name(c, End { part: p.id, terminal: *t }, board).to_lowercase() == find
            })
            .map(|(p, t)| p.position(t, board))
            .collect();
        if found.is_empty() {
            let parts = c.parts.iter().filter(|p| format!("#{}", p.id) == find || part_title(p).to_lowercase().contains(&find));
            found = parts.map(|p| (p.x, p.y)).collect();
        }
        let next = found.iter().position(|at| *at == self.sheet.cursor).map_or(0, |i| i + 1);
        match found.get(next % found.len().max(1)) {
            Some(at) => self.go(*at),
            None => self.say(format!("Nothing here is called \"{find}\". Try GPIO4, GND, a12 or LED."), Tone::Hint),
        }
    }

    // ---- Input ----

    /// Everything the view received since the last call.
    pub fn circuit_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.sheet.canvas.update(|c| std::mem::take(&mut c.inputs)) {
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.circuit_key(key, modifiers, session)?,
                WidgetInput::Pointer { column, row, kind, modifiers } => self.circuit_mouse(column, row, kind, modifiers),
                WidgetInput::Paste { text } | WidgetInput::Text { text } => {
                    if let Tool::Choose { filter, at } = &mut self.sheet.tool {
                        filter.push_str(&text);
                        *at = 0;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn circuit_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        self.clear_confirm();
        self.status = None;
        if self.circuit.is_none() {
            return Ok(());
        }
        // Terminals report Shift+U as either letter.
        let key = match key {
            KeySymbol::Character(c) if modifiers.shift => KeySymbol::Character(c.to_ascii_uppercase()),
            k => k,
        };
        if let Tool::Choose { filter, at } = &mut self.sheet.tool {
            let count = menu(filter, &self.sheet.shelf.parts()).len();
            match key {
                KeySymbol::Up => *at = at.saturating_sub(1),
                KeySymbol::Down => *at = (*at + 1).min(count.saturating_sub(1)),
                KeySymbol::Backspace => {
                    filter.pop();
                    *at = 0;
                }
                KeySymbol::Character(c) if !modifiers.control => {
                    filter.push(c);
                    *at = 0;
                }
                KeySymbol::Enter => self.enter(),
                KeySymbol::Escape => self.sheet.tool = Tool::None,
                _ => {}
            }
            return Ok(());
        }
        if let Tool::Help(top) = &mut self.sheet.tool {
            match key {
                KeySymbol::Up => return Ok(*top = top.saturating_sub(1)),
                KeySymbol::Down => return Ok(*top = (*top + 1).min(HELP.len() - 1)),
                _ => {}
            }
        }
        let step = if modifiers.shift { 5 } else { 1 };
        let (x, y) = self.sheet.cursor;
        match key {
            KeySymbol::Left => return Ok(self.go((x - step, y))),
            KeySymbol::Right => return Ok(self.go((x + step, y))),
            KeySymbol::Up => return Ok(self.go((x, y - step))),
            KeySymbol::Down => return Ok(self.go((x, y + step))),
            KeySymbol::PageUp => return Ok(self.go((x, y - 5))),
            KeySymbol::PageDown => return Ok(self.go((x, y + 5))),
            KeySymbol::Enter => return Ok(self.enter()),
            KeySymbol::Escape => {
                self.cancel_tool();
                self.prompt = None;
                return Ok(());
            }
            KeySymbol::Character('g') => return self.ask(Prompt::GoTo, session),
            KeySymbol::Character('[') => return Ok(self.step_selection(false)),
            KeySymbol::Character(']') => return Ok(self.step_selection(true)),
            KeySymbol::Character('l') => {
                self.sheet.listing ^= true;
                return Ok(());
            }
            KeySymbol::Character('r') if matches!(self.sheet.tool, Tool::Place { .. }) => return Ok(self.rotate()),
            KeySymbol::Character('?') if !matches!(self.sheet.tool, Tool::Help(_)) => {
                self.finish_move();
                self.sheet.tool = Tool::Help(0);
                return Ok(());
            }
            _ => {}
        }
        // Any other command first ends the one before.
        self.finish_move();
        match key {
            KeySymbol::Character('z' | 'y' | 'Z' | 'Y') if modifiers.control => {
                self.step_history(!modifiers.shift && matches!(key, KeySymbol::Character('z')));
            }
            KeySymbol::Character('u') => self.step_history(true),
            KeySymbol::Character('U') => self.step_history(false),
            KeySymbol::Character('a') => self.sheet.tool = Tool::Choose { filter: String::new(), at: 0 },
            KeySymbol::Character('m') => self.start_move(),
            KeySymbol::Character('r') => self.rotate(),
            KeySymbol::Character('d') | KeySymbol::Delete | KeySymbol::Backspace => self.remove(),
            KeySymbol::Character('c') => self.recolor(),
            KeySymbol::Character('x') => self.break_next(),
            KeySymbol::Character('X') => {
                self.sheet.mishaps.clear();
                self.give_mishaps();
                self.say("Everything is mended.", Tone::Success);
            }
            KeySymbol::Character('e') => {
                let Some(id) = self.chosen_part() else { return Ok(()) };
                if self.setting(id).is_some() {
                    return self.ask(Prompt::Value(id), session);
                }
                self.say("This part has no value to set.", Tone::Hint);
            }
            KeySymbol::Character(sign @ ('+' | '=' | '-' | '_')) => {
                let share = if matches!(sign, '+' | '=') { 0.05 } else { -0.05 };
                let turned = self.sheet.selected.is_some_and(|id| self.turn_knob(id, share));
                if !turned {
                    self.say("Move to a knob or a sensor to turn it. e sets the value of other parts.", Tone::Hint);
                }
            }
            KeySymbol::Character('v') => {
                if let Some(id) = self.chosen_part() {
                    self.next_setting(id);
                }
            }
            KeySymbol::Character('h') => match self.sheet.selected {
                Some(id) if self.circuit.as_ref().and_then(|c| c.part(id)).is_some_and(|p| p.kind == Kind::Button) => self.toggle_button(id),
                _ => self.say("Move to a push button to hold it down.", Tone::Hint),
            },
            KeySymbol::Character(' ') => {
                let Some(c) = &self.circuit else { return Ok(()) };
                let here = things_at(c, self.sheet.cursor, self.project.board);
                let now = here.iter().position(|id| Some(*id) == self.sheet.selected);
                self.sheet.selected = here.get(now.map_or(0, |i| (i + 1) % here.len())).copied();
            }
            KeySymbol::Character('L') => {
                let lost = self.circuit_dirty();
                self.load_circuit();
                if self.circuit.is_some() && self.status.is_none() {
                    self.say(if lost { "Loaded circuit.json from disk. u brings your version back." } else { "Loaded circuit.json from disk." }, Tone::Plain);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn circuit_mouse(&mut self, column: u16, row: u16, kind: PointerKind, modifiers: Modifiers) {
        let Some(c) = &self.circuit else { return };
        let board = self.project.board;
        let hit = self.sheet.canvas.read(|c| c.hit(column, row));
        match (kind, hit) {
            (PointerKind::Wheel { x, y }, _) => {
                let (x, y) = if modifiers.shift { (y, x) } else { (x, y) };
                if let Tool::Choose { filter, at } = &mut self.sheet.tool {
                    let last = menu(filter, &self.sheet.shelf.parts()).len().saturating_sub(1);
                    *at = at.saturating_add_signed(y as isize).min(last);
                    return;
                }
                let to = self.sheet.canvas.read(|c| c.scroll(x as i32 * 2, y as i32 * 2));
                if to != self.sheet.cursor {
                    self.go(to);
                }
            }
            (PointerKind::Down(PointerButton::Right), _) => self.cancel_tool(),
            (PointerKind::Down(PointerButton::Left), Hit::Grid(at)) => {
                // A hole below the body of a part cannot be seen, so the part is meant.
                let over = things_at(c, at, board).first().and_then(|id| c.part(*id)).filter(|p| p.kind.columns().is_none());
                let end = c.end_at(at.0, at.1, board).filter(|e| over.is_none_or(|p| p.id == e.part));
                self.clear_confirm();
                self.status = None;
                self.sheet.pressed_on = None;
                let busy = matches!(self.sheet.tool, Tool::Wire(_) | Tool::Place { .. } | Tool::Move { .. });
                self.go(at);
                if busy {
                    self.enter();
                } else {
                    self.sheet.tool = Tool::None;
                    self.sheet.pressed_on = end;
                }
            }
            (PointerKind::Down(PointerButton::Left), Hit::Item(id)) => self.select(id),
            (PointerKind::Down(PointerButton::Left), Hit::Menu(ix)) => {
                if let Tool::Choose { at, .. } = &mut self.sheet.tool {
                    *at = ix;
                }
                self.enter();
            }
            // From a hole a drag draws a wire, from the body of a part it moves the part.
            (PointerKind::Drag(PointerButton::Left), Hit::Grid(at)) if at != self.sheet.cursor => {
                if self.sheet.tool == Tool::None {
                    match self.sheet.pressed_on {
                        Some(from) => self.sheet.tool = Tool::Wire(from),
                        None if self.sheet.selected.is_some_and(|id| c.part(id).is_some()) => self.start_move(),
                        None => return,
                    }
                }
                self.go(at);
            }
            (PointerKind::Up(PointerButton::Left), Hit::Grid(at)) => match self.sheet.tool {
                Tool::Move { .. } => self.finish_move(),
                Tool::Wire(from) if self.sheet.pressed_on == Some(from) && c.end_at(at.0, at.1, board) != Some(from) => {
                    self.enter();
                    self.sheet.tool = Tool::None;
                }
                _ => {}
            },
            _ => {}
        }
    }

    // ---- Screen ----

    /// Hands the view what it shows next.
    pub fn show_circuit(&self) {
        let info = self.circuit_info();
        let faults = self.problems.iter().filter_map(|p| Some((p.part?, p.severity))).collect();
        self.sheet.canvas.update(|v| {
            v.circuit = self.circuit.clone();
            v.own = self.sheet.shelf.parts();
            v.cursor = self.sheet.cursor;
            v.selected = self.sheet.selected;
            v.tool = self.sheet.tool.clone();
            v.frame = self.frame.clone();
            v.pins = self.pins.clone();
            v.faults = faults;
            v.broken = self.circuit.iter().flat_map(|c| self.sheet.mishaps.iter().map(|m| (m.at(), m.title(c, self.project.board)))).collect();
            v.info = info;
            v.listing = self.sheet.listing;
        });
    }

    fn circuit_info(&self) -> [(String, termite::Color); 2] {
        let board = self.project.board;
        let Some(c) = &self.circuit else {
            return [
                (self.sheet.unreadable.clone(), RED),
                ("The file is left as it is. Ctrl+E lists the files to fix it, or update Solder if a newer version wrote it.".into(), DIM),
            ];
        };
        let (x, y) = self.sheet.cursor;
        let here = match c.end_at(x, y, board) {
            Some(e) => {
                let nets = c.nets(board);
                let net = nets.of(e.part, e.terminal);
                let mut joined: Vec<String> = Vec::new();
                for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
                    for terminal in (0..p.terminal_count(board)).filter(|t| nets.of(p.id, *t) == net) {
                        let other = End { part: p.id, terminal };
                        let name = end_name(c, other, board);
                        if other != e && !joined.contains(&name) {
                            joined.push(name);
                        }
                    }
                }
                let joined = if joined.is_empty() { "not connected".into() } else { format!("joined to {}", joined.join(", ")) };
                let name = end_name(c, e, board);
                let pad = c.part(e.part).filter(|p| p.kind == Kind::Board).and_then(|_| board_pad(board, e.terminal));
                let live = if let Some(Pad::Io(n)) = pad { self.pins.get(&n) } else { None };
                let live = live.map(|p| format!("now {}, ", crate::live::state(p))).unwrap_or_default();
                format!("{name}: {live}{joined}")
            }
            None => "No hole here".into(),
        };
        let tool = |text: String| (text, COPPER);
        let second = match &self.sheet.tool {
            Tool::Wire(from) => tool(format!("Wire from {}. Go to the other end and press Enter, or Esc to stop.", end_name(c, *from, board))),
            Tool::Choose { .. } => tool("Type part of a name, choose with the arrows, then Enter.".into()),
            Tool::Place { kind, .. } => {
                let first = ghost(*kind, (0, 0), 0).terminal_name(0, board);
                let leg = if first.is_empty() || kind.columns().is_some() { String::new() } else { format!(" Leg {first} is at the cursor.") };
                tool(format!("{}: Enter puts it here, r rotates, Esc stops.{leg}", kind.spec().name))
            }
            Tool::Move { .. } => tool("Moving. Enter drops it here, Esc puts it back.".into()),
            Tool::Help(_) => tool("Up and Down show more keys, Esc closes them.".into()),
            Tool::None => match self.sheet.selected {
                Some(id) => self.describe(c, id),
                None => ("Nothing selected".into(), DIM),
            },
        };
        [(here, SILK), second]
    }

    fn describe(&self, c: &Circuit, id: u32) -> (String, termite::Color) {
        let board = self.project.board;
        let broken: String = self.sheet.mishaps.iter().filter(|m| m.at() == id).map(|m| format!(". {}, on purpose", m.title(c, board))).collect();
        if let Some(w) = c.wires.iter().find(|w| w.id == id) {
            let color = WIRE_NAMES[w.color % WIRE_NAMES.len()];
            return (format!("Wire from {} to {}, {color}{broken}", end_name(c, w.a, board), end_name(c, w.b, board)), wire_ink(w.color));
        }
        let Some(p) = c.part(id) else { return (String::new(), DIM) };
        let mut text = format!("{} #{id}", part_title(p));
        for (v, now) in settings(p).iter().skip(1) {
            text += &format!(", {} {} {}", v.label, format_value(*now), v.unit);
        }
        if let Some(r) = self.frame.as_ref().and_then(|f| f.reading(p)) {
            text += &format!(", {r}");
        }
        text += &broken;
        match self.problems.iter().find(|f| f.part == Some(id)) {
            Some(f) => (format!("{text}. {}", f.message), severity_color(f.severity)),
            None => (text, SILK),
        }
    }

    /// Keys that make sense right now, for the bottom line.
    pub fn circuit_hints(&self) -> Vec<(&'static str, &'static str)> {
        let part = self.sheet.selected.and_then(|id| self.circuit.as_ref()?.part(id));
        let wire = self.sheet.selected.is_some() && part.is_none();
        match &self.sheet.tool {
            _ if self.circuit.is_none() => vec![("^E", "Files"), ("F2", "Code")],
            Tool::Help(_) => vec![("↑↓", "More"), ("Esc", "Close")],
            Tool::Wire(_) => vec![("Enter", "End wire"), ("g", "Go to"), ("Esc", "Stop")],
            Tool::Choose { .. } => vec![("Enter", "Choose"), ("↑↓", "Move"), ("Esc", "Stop")],
            Tool::Place { .. } => vec![("Enter", "Put here"), ("r", "Rotate"), ("g", "Go to"), ("Esc", "Stop")],
            Tool::Move { .. } => vec![("Enter", "Drop"), ("g", "Go to"), ("Esc", "Put back")],
            Tool::None => {
                let mut keys = vec![("?", "Keys"), ("Enter", "Wire"), ("a", "Add")];
                if let Some(p) = part {
                    let spec = p.kind.spec();
                    keys.push(("m", "Move"));
                    if p.kind.columns().is_none() {
                        keys.push(("r", "Rotate"));
                    }
                    if let Some((_, v, _)) = self.setting(p.id) {
                        keys.push(("e", v.label));
                        if v.live {
                            keys.push(("+ -", "Turn"));
                        }
                        if settings(p).len() > 1 {
                            keys.push(("v", "Next value"));
                        }
                    }
                    if spec.models.len() > 1 {
                        keys.push(("c", "Type"));
                    }
                    if p.kind == Kind::Button && matches!(self.link, Some(Connection::Simulation(_))) {
                        keys.push(("h", "Hold"));
                    }
                }
                if wire {
                    keys.push(("c", "Colour"));
                }
                if wire || part.is_some_and(|p| p.kind != Kind::Board) {
                    keys.push(("d", "Delete"));
                }
                if (wire || part.is_some_and(|p| p.kind != Kind::Board && p.kind.columns().is_none())) && matches!(self.link, Some(Connection::Simulation(_))) {
                    keys.push(("x", "Break"));
                }
                keys.extend([("u", "Undo"), ("g", "Go to"), ("^S", "Save"), ("F2", "Code")]);
                keys.extend(view::simulate(self).map(|what| ("F5", what)));
                keys
            }
        }
    }

    /// F2: shows the circuit, or goes back to the code.
    pub fn toggle_circuit(&mut self, session: &mut Session) -> Result<()> {
        self.finish_move();
        self.prompt = None;
        self.view = if self.view == View::Code { View::Circuit } else { View::Code };
        if self.view == View::Circuit && self.sheet.selected.is_none() {
            // Start at the board, where most wires begin.
            let board = self.circuit.as_ref().and_then(|c| c.board_part()).map(|p| p.id);
            if let Some(id) = board {
                self.select(id);
            }
        }
        self.show(session)?;
        self.focus_editor(session)
    }
}

/// The question for a prompt about the circuit, and a hint for the empty field.
pub fn question(app: &App, prompt: Prompt) -> Option<(String, String)> {
    match prompt {
        Prompt::GoTo => Some((" Go to: ".into(), "a pin, hole or part: 4, GND, a12, LED A".into())),
        Prompt::Value(id) => {
            let (_, v, now) = app.setting(id)?;
            let range = format!("now {}; from {} to {}", format_value(now), format_value(v.min), format_value(v.max));
            Some((format!(" {} ({}): ", v.label, v.unit), range))
        }
        _ => None,
    }
}
