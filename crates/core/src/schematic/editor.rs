//! A schematic that is being edited: the open sheet, the selection, undo, and results that are
//! computed again only after a change.

use super::edit::{self, Align, Change, Hit, Ids};
use super::{Connections, Finding, Label, LabelKind, Library, Netlist, Note, Directive, Part, Point, Schematic, Setup, Sheet, Target, apply, check, import, netlist, nets, pt};
use super::symbols::{VECTORS, drawn_as};
use std::path::Path;
use std::sync::Arc;

/// Enough to go back, without filling the memory with a large schematic.
const STEPS: usize = 200;

/// Every method that changes something makes one step of undo, unless it changed nothing.
pub struct Editor {
    schematic: Arc<Schematic>,
    sheet: usize,
    pub selection: Ids,
    undo: Vec<(Arc<Schematic>, usize)>,
    redo: Vec<(Arc<Schematic>, usize)>,
    /// Changes of the same field in a row are one step.
    same: Option<(u32, String)>,
    revision: u64,
    library: Arc<Library>,
    netlist: Option<Arc<Netlist>>,
    findings: Option<Arc<Vec<Finding>>>,
    /// Pairs of nets that the last change joined.
    pub joined: Vec<(String, String)>,
}

impl Editor {
    pub fn new(schematic: Schematic) -> Self {
        let library = Arc::new(Library::of(&schematic));
        Self {
            schematic: Arc::new(schematic),
            sheet: 0,
            selection: Ids::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            same: None,
            revision: 0,
            library,
            netlist: None,
            findings: None,
            joined: Vec::new(),
        }
    }

    pub fn schematic(&self) -> &Arc<Schematic> {
        &self.schematic
    }
    pub fn library(&self) -> &Arc<Library> {
        &self.library
    }
    /// Changes with each edit, undo and redo. Compare it to know whether to draw, save or simulate again.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// The index of the open sheet.
    pub fn sheet_index(&self) -> usize {
        self.sheet
    }
    pub fn sheet(&self) -> &Sheet {
        &self.schematic.sheets[self.sheet]
    }
    pub fn open_sheet(&mut self, index: usize) {
        self.sheet = index.min(self.schematic.sheets.len() - 1);
        self.selection.clear();
    }

    /// The SPICE text beside the drawing. Computed once for each change.
    pub fn netlist(&mut self) -> Arc<Netlist> {
        self.netlist.get_or_insert_with(|| Arc::new(netlist::netlist_with(&self.schematic, &self.library))).clone()
    }
    pub fn connections(&mut self) -> Connections {
        self.netlist().connections[self.sheet].clone()
    }
    /// Mistakes on all sheets.
    pub fn findings(&mut self) -> Arc<Vec<Finding>> {
        let n = self.netlist();
        self.findings.get_or_insert_with(|| Arc::new(check::check_with(&self.schematic, &self.library, &n))).clone()
    }

    /// Any change as one step. For what has no method of its own.
    pub fn edit<T>(&mut self, change: impl FnOnce(&mut Schematic) -> T) -> T {
        self.same = None;
        self.step(change)
    }

    fn step<T>(&mut self, change: impl FnOnce(&mut Schematic) -> T) -> T {
        let mut new = (*self.schematic).clone();
        let out = change(&mut new);
        if new.sheets.is_empty() {
            new.sheets.push(Sheet::named("Main"));
        }
        if new == *self.schematic {
            return out;
        }
        let before = self.netlist.take();
        self.undo.push((std::mem::replace(&mut self.schematic, Arc::new(new)), self.sheet));
        if self.undo.len() > STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed();
        if let Some(before) = before && before.connections.len() == self.schematic.sheets.len() {
            let after = self.netlist();
            self.joined = nets::joined(&before.connections[self.sheet], &after.connections[self.sheet]);
        }
        out
    }

    fn changed(&mut self) {
        self.revision += 1;
        self.library = Arc::new(Library::of(&self.schematic));
        (self.netlist, self.findings) = (None, None);
        self.joined.clear();
        self.sheet = self.sheet.min(self.schematic.sheets.len() - 1);
        let there: Ids = self.sheet().ids().collect();
        self.selection.retain(|id| there.contains(id));
    }

    /// A change of the open sheet.
    fn on_sheet<T>(&mut self, change: impl FnOnce(&mut Sheet, &Library, &mut u32) -> T) -> T {
        let (sheet, library) = (self.sheet, self.library.clone());
        self.edit(|s| {
            let mut next = s.next_id();
            change(&mut s.sheets[sheet], &library, &mut next)
        })
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) -> bool {
        let Some((s, sheet)) = self.undo.pop() else { return false };
        self.redo.push((std::mem::replace(&mut self.schematic, s), self.sheet));
        self.sheet = sheet;
        self.same = None;
        self.changed();
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some((s, sheet)) = self.redo.pop() else { return false };
        self.undo.push((std::mem::replace(&mut self.schematic, s), self.sheet));
        self.sheet = sheet;
        self.same = None;
        self.changed();
        true
    }

    /// Offers the parts of a file, and returns their symbols. Those that the drawing has from it
    /// already become what the file says now. `file` is seen from the folder of the schematic.
    pub fn add_file(&mut self, folder: &Path, file: &str) -> Result<Vec<String>, String> {
        let bytes = crate::disk::read(folder.join(file)).map_err(|e| format!("Cannot read {file}: {e}"))?;
        let found = super::import::symbols_in(&String::from_utf8_lossy(&bytes), file);
        if found.is_empty() {
            return Err(format!("{file} has no part. A part is a .subckt with nodes, or a module with ports"));
        }
        let ids = found.iter().map(|f| f.id()).collect();
        self.edit(|s| {
            for f in found {
                match s.symbols.iter_mut().find(|o| o.id().eq_ignore_ascii_case(&f.id())) {
                    Some(old) => *old = f,
                    None => s.symbols.push(f),
                }
            }
        });
        Ok(ids)
    }

    /// The file with the module or subcircuit that a part stands for, seen from the folder of
    /// the schematic.
    pub fn file_of(&self, part: u32) -> Option<&str> {
        let symbol = &self.sheet().part(part)?.symbol;
        let id = symbol.strip_prefix(super::symbols::BUSES).map_or(symbol.clone(), |name| format!("va:{name}"));
        let found = self.schematic.symbols.iter().find(|s| s.id().eq_ignore_ascii_case(&id))?;
        Some(found.file.as_str()).filter(|f| !f.is_empty())
    }

    /// A part to show at the cursor before it is placed.
    pub fn new_part(&self, symbol: &str) -> Option<Part> {
        Some(edit::new_part(&self.schematic, self.library.get(symbol)?, pt(0, 0)))
    }
    /// Places a part, in a wire if it lies on one, and selects it.
    pub fn place(&mut self, part: Part) -> u32 {
        let id = self.on_sheet(|s, l, next| edit::place(s, l, next, part));
        self.selection = [id].into();
        id
    }
    pub fn place_label(&mut self, kind: LabelKind, text: &str, at: Point, turn: u8) -> u32 {
        let id = self.on_sheet(|s, _, next| {
            s.labels.push(Label { id: *next, kind, text: text.into(), at, turn: turn % 4 });
            *next
        });
        self.selection = [id].into();
        id
    }
    pub fn place_note(&mut self, text: &str, at: Point) -> u32 {
        self.on_sheet(|s, _, next| {
            s.notes.push(Note { id: *next, text: text.into(), at });
            *next
        })
    }
    pub fn place_directive(&mut self, text: &str, at: Point) -> u32 {
        self.on_sheet(|s, _, next| {
            s.directives.push(Directive { id: *next, text: text.into(), at });
            *next
        })
    }
    /// Puts a dot on a wire, joins two that cross, or takes away the one that is there.
    pub fn junction(&mut self, at: Point) -> edit::Dot {
        self.on_sheet(|s, l, next| edit::junction(s, l, next, at))
    }
    /// Draws a wire along these places, for example from `Router::route`.
    pub fn wire(&mut self, points: &[Point]) {
        self.on_sheet(|s, l, next| edit::add_wire(s, l, next, points));
    }

    /// The sheet as it would be after moving the selection. For drawing while the mouse
    /// moves, before [`Self::move_by`].
    pub fn moved(&self, by: Point) -> Sheet {
        let (mut sheet, mut next) = (self.sheet().clone(), self.schematic.next_id());
        edit::change(&mut sheet, &self.library, &mut next, &self.selection, Change::Shift(by));
        sheet
    }
    pub fn move_by(&mut self, by: Point) {
        self.change(|_| Change::Shift(by));
    }
    /// A quarter turn clockwise.
    pub fn rotate(&mut self) {
        self.change(Change::Turn);
    }
    /// Left to right.
    pub fn mirror(&mut self) {
        self.change(Change::Mirror);
    }
    fn change(&mut self, how: impl Fn(Point) -> Change) {
        let ids = self.selection.clone();
        let Some(middle) = edit::middle(self.sheet(), &self.library, &ids) else { return };
        self.on_sheet(|s, l, next| edit::change(s, l, next, &ids, how(middle)));
    }
    pub fn align(&mut self, how: Align) {
        let ids = self.selection.clone();
        self.on_sheet(|s, l, next| edit::align(s, l, next, &ids, how));
    }
    pub fn delete(&mut self) {
        let ids = std::mem::take(&mut self.selection);
        self.on_sheet(|s, _, next| edit::delete(s, next, &ids));
    }

    pub fn copy(&self) -> String {
        edit::copy(self.sheet(), &self.selection)
    }
    /// Pastes copied things or lines of SPICE, and selects them. False if the text is neither.
    pub fn paste(&mut self, text: &str, at: Point) -> bool {
        let clip = if text.trim_start().starts_with('{') { Some(text.to_string()) } else { import::as_clip(text) };
        let Some(clip) = clip else { return false };
        let sheet = self.sheet;
        let Some(ids) = self.edit(|s| {
            let ids = edit::paste(s, sheet, &clip, at)?;
            let mut next = s.next_id();
            edit::tidy(&mut s.sheets[sheet], &mut next);
            Some(ids)
        }) else {
            return false;
        };
        let there: Ids = self.sheet().ids().collect();
        self.selection = ids.into_iter().filter(|id| there.contains(id)).collect();
        true
    }
    /// A copy beside the selection, selected.
    pub fn duplicate(&mut self) {
        let clip = self.copy();
        if let Some((l, t, _, _)) = edit::bounds(self.sheet(), &self.library, &self.selection) {
            self.paste(&clip, pt(l.round() as i32 + 2, t.round() as i32 + 2));
        }
    }

    pub fn select_all(&mut self) {
        self.selection = self.sheet().ids().collect();
    }
    /// All wires and names of the net at a place.
    pub fn select_net(&mut self, at: Point) {
        let c = self.connections();
        if let Some(n) = c.at(self.sheet(), &self.library, at) {
            self.selection = c.with(n).into_iter().flat_map(|n| c.nets[n].wires.iter().chain(&c.nets[n].labels)).copied().collect();
        }
    }
    pub fn hits(&self, x: f32, y: f32, reach: f32) -> Vec<Hit> {
        edit::hits(self.sheet(), &self.library, x, y, reach)
    }

    /// Sets a field of a part: `value`, `name`, or one of the symbol's others. Empty means the usual value.
    pub fn set(&mut self, part: u32, key: &str, text: &str) {
        let again = self.same.take() == Some((part, key.to_string())) && self.can_undo();
        let set = |s: &mut Schematic| {
            let Some(p) = s.sheets.iter_mut().flat_map(|s| &mut s.parts).find(|p| p.id == part) else { return };
            match key {
                "value" => p.value = text.into(),
                "name" => p.name = text.trim().into(),
                VECTORS => p.symbol = drawn_as(&p.symbol, text.trim()).unwrap_or_else(|| p.symbol.clone()),
                _ if text.trim().is_empty() => drop(p.params.remove(key)),
                _ => drop(p.params.insert(key.into(), text.into())),
            }
        };
        let steps = self.undo.len();
        self.step(set);
        if again && self.undo.len() > steps {
            self.undo.pop();
        }
        self.same = Some((part, key.into()));
    }
    pub fn set_text(&mut self, id: u32, text: &str) {
        self.edit(|s| {
            for s in &mut s.sheets {
                s.labels.iter_mut().filter(|l| l.id == id).for_each(|l| l.text = text.into());
                s.notes.iter_mut().filter(|n| n.id == id).for_each(|n| n.text = text.into());
                s.directives.iter_mut().filter(|d| d.id == id).for_each(|d| d.text = text.into());
            }
        });
    }
    pub fn set_analyses(&mut self, analyses: Vec<Setup>) {
        self.edit(|s| s.analyses = analyses);
    }

    /// Takes over what the user changed in the SPICE text, as one step. Changes nothing if a part of
    /// it does not fit, and says why.
    pub fn apply_text(&mut self, text: &str) -> Result<Vec<String>, Vec<apply::Refusal>> {
        let before = self.netlist();
        let mut new = (*self.schematic).clone();
        let done = apply::apply(&mut new, &before, text)?;
        self.edit(|s| *s = new);
        Ok(done)
    }

    /// Opens the sheet of a target from the SPICE text and selects it there.
    pub fn reveal(&mut self, target: Target) {
        let n = self.netlist();
        let ids: Vec<u32> = match target {
            Target::Part(id) | Target::Field { part: id, .. } | Target::Directive(id) => vec![id],
            Target::Net { sheet, net } => n.connections.get(sheet).filter(|c| net < c.nets.len()).map(|c| c.with(net).into_iter().flat_map(|n| c.nets[n].wires.iter().chain(&c.nets[n].labels)).copied().collect()).unwrap_or_default(),
            _ => return,
        };
        if let Some(sheet) = self.schematic.sheets.iter().position(|s| s.ids().any(|id| ids.contains(&id))) {
            self.open_sheet(sheet);
            self.selection = ids.into_iter().collect();
        }
    }
    /// The places in the SPICE text that belong to the selection.
    pub fn selected_text(&mut self) -> Vec<(usize, netlist::Span)> {
        let n = self.netlist();
        let c = &n.connections[self.sheet];
        let mut out = Vec::new();
        let mut nets = Ids::new();
        for id in &self.selection {
            match c.of_wire.get(id).or_else(|| c.of_label.get(id)) {
                // SPICE has only the bits of a bus.
                Some(net) => nets.extend(std::iter::once(net).chain(&c.nets[*net].bits).map(|n| *n as u32)),
                None => {
                    // The whole line says it all.
                    out.extend(n.find(Target::Part(*id)).into_iter().filter(|(_, s)| s.start == 0));
                    out.extend(n.find(Target::Directive(*id)));
                }
            }
        }
        nets.iter().for_each(|net| out.extend(n.find(Target::Net { sheet: self.sheet, net: *net as usize })));
        out.sort_by_key(|(l, s)| (*l, s.start, s.end));
        out.dedup();
        out
    }
}
