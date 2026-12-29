//! Schematics in the terminal: the open drawings, their files and what the screen shows of
//! them. `schematic/keys.rs` has what the keys do, `scene.rs` and `pen.rs` draw. All that
//! knows about circuits is in `solder_core::schematic`.

mod card;
mod drawing;
mod graph;
pub mod keys;
mod pen;
mod scene;
pub mod simulate;
mod text;
pub mod waves;

use crate::actions;
use crate::app::{App, Prompt, Tone, View};
use crate::picker::{Item, Pick};
use crate::view::{self, DIM, SILK, severity_color};
use anyhow::Result;
use card::Card;
use drawing::Drawing;
use keys::Tool;
use solder_core::schematic::draw::{self, Drawn};
use solder_core::schematic::edit::{Hit, Ids};
use solder_core::schematic::{Editor, Point, Schematic, examples, from_kicad, pt};
use solder_core::spice::Simulator;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use termite::widget_api::WidgetHandle;
use termite::{BindingScope, Color, KeyBinding, KeySymbol, Modifiers, Node, RichText, Session, Shortcut};

/// An open schematic.
pub struct Doc {
    pub path: PathBuf,
    pub ed: Editor,
    /// As last read or written.
    saved: Arc<Schematic>,
    on_disk: Option<String>,
    pub cursor: Point,
    tool: Tool,
    card: Option<Card>,
    /// The user put this selection together, so it does not follow the cursor.
    held: bool,
    /// The sheets above the open one, each with the part that led here.
    above: Vec<(usize, u32)>,
    /// The drawing of this revision and sheet.
    drawn: Option<(u64, usize, Arc<Vec<Drawn>>)>,
    pub code: text::Side,
    pub done: Option<simulate::Done>,
    /// The circuit as it was when it began to run with the program, for as long as it does.
    live: Option<Arc<solder_core::schematic::netlist::Netlist>>,
    allowed: simulate::Allowed,
    waves: waves::Waves,
}

impl Doc {
    fn new(path: PathBuf, schematic: Schematic, on_disk: Option<String>) -> Self {
        let ed = Editor::new(schematic);
        let saved = ed.schematic().clone();
        let mut doc = Self { path, ed, saved, on_disk, cursor: pt(0, 0), tool: Tool::None, card: None, held: false, above: Vec::new(), drawn: None, code: Default::default(), done: None, live: None, allowed: Default::default(), waves: Default::default() };
        doc.start();
        doc
    }

    /// Puts the cursor on the first part.
    fn start(&mut self) {
        let sheet = self.ed.sheet();
        let first = sheet.parts.iter().map(|p| p.at).min_by_key(|p| (p.x + p.y, p.y));
        self.cursor = first.or(sheet.labels.first().map(|l| l.at)).unwrap_or_default();
        self.held = false;
        self.pick_here();
    }

    pub fn dirty(&self) -> bool {
        self.code.waits() || !Arc::ptr_eq(self.ed.schematic(), &self.saved) && **self.ed.schematic() != *self.saved
    }

    /// Everything on the sheet, or a little room if it is empty.
    fn all(&self) -> (f32, f32, f32, f32) {
        let mut ids: Ids = self.ed.sheet().ids().collect();
        let of = |ids: &Ids| solder_core::schematic::edit::bounds(self.ed.sheet(), self.ed.library(), ids);
        let whole = of(&ids);
        // Notes can be long, so the circuit alone has to do where both do not fit.
        ids.retain(|id| !self.ed.sheet().notes.iter().any(|n| n.id == *id));
        let circuit = of(&ids);
        match (whole, circuit) {
            (Some(w), Some(c)) => (c.0, c.1, c.2 + 2., c.3.max(w.3.min(c.3 + 4.))),
            (Some(w), None) => w,
            _ => (-10., -5., 10., 5.),
        }
    }

    fn drawn(&mut self) -> Arc<Vec<Drawn>> {
        let now = (self.ed.revision(), self.ed.sheet_index());
        match &self.drawn {
            Some((r, s, d)) if (*r, *s) == now => d.clone(),
            _ => {
                let d = Arc::new(draw::sheet(self.ed.sheet(), self.ed.library()));
                self.drawn = Some((now.0, now.1, d.clone()));
                d
            }
        }
    }

    fn pick_here(&mut self) {
        if !self.held {
            let hits = self.ed.hits(self.cursor.x as f32, self.cursor.y as f32, 0.3);
            self.ed.selection = hits.first().map(|h| h.id()).into_iter().collect();
        }
    }

    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// What the keys go to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Pane {
    #[default]
    Drawing,
    Code,
    Curves,
}

/// From this width on, drawing and code stand side by side.
const WIDE: u16 = 100;
/// From this height on, the curves have a place below the drawing.
const TALL: u16 = 34;

/// All open schematics, and how they are shown.
pub struct Desk {
    pub docs: Vec<Doc>,
    pub at: usize,
    drawing: WidgetHandle<Drawing>,
    code: WidgetHandle<text::Code>,
    pub pane: Pane,
    /// Shows the code beside the drawing.
    beside: bool,
    graph: WidgetHandle<graph::Graph>,
    /// Shows the curves below the drawing.
    pub curves: bool,
    /// Another one can be put here, as the tests do.
    pub simulator: Arc<dyn Simulator>,
    pub run: Option<simulate::Run>,
    /// 1 shows voltages at rest in the drawing, 2 also currents.
    rest: u8,
    /// What was copied, also for another drawing.
    clip: String,
    plain: bool,
    find: String,
    /// The mistake shown last, and where that was.
    fault: Option<(usize, (usize, Point))>,
    /// Where the mouse went down, with what is there.
    pressed: Option<(Point, Option<Hit>)>,
    pub clicked: Option<(Point, Instant)>,
}

impl Default for Desk {
    fn default() -> Self {
        Self { docs: Vec::new(), at: 0, drawing: WidgetHandle::new(Drawing::default()), code: WidgetHandle::new(Default::default()), pane: Pane::Drawing, beside: true, graph: WidgetHandle::new(Default::default()), curves: false, simulator: solder_core::spice::usual(), run: None, rest: 1, clip: String::new(), plain: false, find: String::new(), fault: None, pressed: None, clicked: None }
    }
}

impl Desk {
    pub fn doc(&mut self) -> Option<&mut Doc> {
        self.docs.get_mut(self.at)
    }

    /// The panes there is room for.
    fn shown(&self, width: u16, height: u16) -> Vec<Pane> {
        let mut left = match self.pane {
            _ if height >= TALL && self.curves => vec![Pane::Drawing, Pane::Curves],
            Pane::Curves => vec![Pane::Curves],
            _ => vec![Pane::Drawing],
        };
        if width >= WIDE && self.beside {
            left.push(Pane::Code);
        } else if self.pane == Pane::Code {
            return vec![Pane::Code];
        }
        left
    }

    fn key_of(pane: Pane) -> u64 {
        match pane {
            Pane::Drawing => view::SCHEMATIC,
            Pane::Code => view::SPICE,
            Pane::Curves => view::GRAPH,
        }
    }

    /// The widget that gets the keys.
    pub fn key(&self) -> u64 {
        Self::key_of(self.pane)
    }

    /// Terminals such as the Linux console have no braille.
    pub fn suit(&mut self, term: &str) {
        self.plain = term == "dumb" || term == "linux" || term.starts_with("vt");
    }
}

pub fn is_schematic(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(solder_core::schematic::EXTENSION))
}

impl App {
    // ---- Files ----

    /// Opens a schematic, or shows it if it is open.
    pub fn open_schematic(&mut self, path: &Path, session: &mut Session) -> Result<()> {
        let at = match self.desk.docs.iter().position(|d| d.path == path) {
            Some(at) => at,
            None => {
                let name = self.relative(path);
                let read = std::fs::read_to_string(path).map_err(anyhow::Error::from).and_then(|t| Ok((Schematic::from_text(&t)?, t)));
                match read {
                    Ok((s, text)) => self.desk.docs.push(Doc::new(path.into(), s, Some(text))),
                    Err(e) => {
                        self.say(format!("Cannot open {name}: {e:#}"), Tone::Error);
                        return Ok(());
                    }
                }
                self.desk.docs.len() - 1
            }
        };
        self.show_doc(at, session)
    }

    fn show_doc(&mut self, at: usize, session: &mut Session) -> Result<()> {
        self.stash(session);
        self.settle_move();
        self.take_code();
        self.desk.at = at;
        self.desk.pane = Pane::Drawing;
        (self.view, self.prompt) = (View::Schematic, None);
        self.fit_drawing();
        self.show(session)?;
        self.focus_editor(session)
    }

    fn fit_drawing(&mut self) {
        if let Some(doc) = self.desk.docs.get(self.desk.at) {
            let all = doc.all();
            self.desk.drawing.update(|d| d.fit(all));
        }
    }

    /// The schematic, or back to the code. Without one, the choice of a new one.
    pub fn toggle_schematic(&mut self, session: &mut Session) -> Result<()> {
        if self.view == View::Schematic {
            self.settle_move();
            self.take_code();
            self.view = View::Code;
            self.prompt = None;
            self.show(session)?;
            return self.focus_editor(session);
        }
        if !self.desk.docs.is_empty() {
            return self.show_doc(self.desk.at, session);
        }
        let files: Vec<PathBuf> = self.paths.iter().filter(|p| is_schematic(p) && p.is_file()).cloned().collect();
        match &files[..] {
            [] => self.choose_schematic(session),
            [one] => self.open_schematic(one, session),
            _ => {
                let items = files.into_iter().map(|p| Item::new(self.relative(&p), "", Pick::File(p))).collect();
                self.pick("Open schematic", items, session)
            }
        }
    }

    /// The list for a new schematic: an empty one, or an example.
    pub fn choose_schematic(&mut self, session: &mut Session) -> Result<()> {
        let empty = Item::new("Empty schematic", "", Pick::Schematic(None));
        let examples = examples::EXAMPLES.iter().map(|e| Item::new(e.name, e.description, Pick::Schematic(Some(e.slug))));
        self.pick("New schematic", std::iter::once(empty).chain(examples).collect(), session)
    }

    pub fn ask_schematic(&mut self, example: Option<&'static str>, session: &mut Session) -> Result<()> {
        self.ask(Prompt::NewSchematic(example), session)
    }

    /// The first free name for a new one.
    pub fn schematic_name(&self, example: Option<&str>) -> String {
        let base = example.unwrap_or("circuit");
        let free = |n: &String| !self.project.root.join(n).exists();
        std::iter::once(format!("{base}.schem")).chain((2..).map(|i| format!("{base}-{i}.schem"))).find(free).expect("numbers do not end")
    }

    /// Writes a new file and opens it. Returns whether that worked.
    pub fn create_schematic(&mut self, name: &str, example: Option<&'static str>, session: &mut Session) -> Result<bool> {
        let name = if name.trim().is_empty() { self.schematic_name(example) } else { name.trim().to_string() };
        let name = if is_schematic(Path::new(&name)) { name } else { format!("{name}.schem") };
        let plain = Path::new(&name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        let path = self.project.root.join(&name);
        if !plain || path.exists() {
            let why = if plain { format!("{name} is there already. Type another name.") } else { "Type a name inside the project, such as amplifier".into() };
            self.say(why, Tone::Error);
            return Ok(false);
        }
        let schematic = example.and_then(examples::by_slug).map_or_else(Schematic::default, |e| (e.build)());
        let made = path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(anyhow::Error::from).and_then(|_| schematic.save(&path));
        if let Err(e) = made {
            self.say(format!("Cannot create {name}: {e:#}"), Tone::Error);
            return Ok(false);
        }
        self.read_tree();
        self.open_schematic(&path, session)?;
        if self.desk.doc().is_some_and(|d| d.ed.sheet().is_empty()) {
            self.say("a adds a part: type 10k, npn or V sin. ? lists all keys.", Tone::Hint);
        }
        Ok(true)
    }

    /// Makes a drawing from the SPICE file in the editor.
    pub fn import_schematic(&mut self, session: &mut Session) -> Result<()> {
        let Some(path) = self.buffers.get(self.active).map(|b| b.path.clone()).filter(|_| self.view == View::Code) else {
            self.say("Open a SPICE or KiCad file first, such as filter.cir. This command makes a schematic from it.", Tone::Hint);
            return Ok(());
        };
        let text = self.text(self.active, Some(session));
        let made = if from_kicad::is_file(&path) {
            match from_kicad::load(&path) {
                Ok(m) => m,
                Err(e) => {
                    self.say(format!("{e:#}"), Tone::Error);
                    return Ok(());
                }
            }
        } else {
            solder_core::schematic::import(&text)
        };
        if made.schematic.sheets[0].is_empty() {
            self.say("This file has no parts. In SPICE, a part is a line such as: R1 in out 1k", Tone::Error);
            return Ok(());
        }
        let to = path.with_extension(solder_core::schematic::EXTENSION);
        if to.exists() {
            self.say(format!("{} is there already. Rename or delete it first.", self.relative(&to)), Tone::Error);
            return Ok(());
        }
        if let Err(e) = made.schematic.save(&to) {
            self.say(format!("Cannot create {}: {e:#}", self.relative(&to)), Tone::Error);
            return Ok(());
        }
        self.read_tree();
        self.open_schematic(&to, session)?;
        let left: Vec<&str> = made.problems.iter().map(|p| p.message.as_str()).collect();
        if !left.is_empty() {
            self.say(left.join(" "), Tone::Warning);
        }
        Ok(())
    }

    /// Returns whether it is safely on disk.
    pub fn save_schematic(&mut self, at: usize) -> bool {
        if at == self.desk.at && !self.take_code() {
            self.say("Not saved: the marked line of the code does not fit the drawing. Esc in the code brings the old text back.", Tone::Error);
            return false;
        }
        let Some(doc) = self.desk.docs.get(at) else { return true };
        let (path, name) = (doc.path.clone(), self.relative(&doc.path));
        let now = std::fs::read_to_string(&path).ok();
        if now.is_some() && now != doc.on_disk && !self.confirmed_overwrite(&path) {
            self.ask_overwrite(path);
            self.say(format!("{name} was changed by another program. Ctrl+S again replaces it with yours."), Tone::Warning);
            return false;
        }
        self.clear_confirm();
        let doc = &mut self.desk.docs[at];
        if let Err(e) = doc.ed.schematic().save(&path) {
            self.say(format!("Cannot save {name}: {e:#}"), Tone::Error);
            return false;
        }
        doc.saved = doc.ed.schematic().clone();
        doc.on_disk = std::fs::read_to_string(&path).ok();
        self.say(format!("Saved {name}"), Tone::Success);
        true
    }

    /// Saves all, and stops at the first that needs an answer.
    pub fn save_schematics(&mut self, session: &mut Session) -> Result<bool> {
        for at in 0..self.desk.docs.len() {
            if self.desk.docs[at].dirty() && !self.save_schematic(at) {
                let why = self.status.take();
                self.show_doc(at, session)?;
                self.status = why;
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Takes over what another program wrote, for drawings without changes.
    pub fn sync_schematics(&mut self) -> bool {
        let mut changed = false;
        for at in 0..self.desk.docs.len() {
            let doc = &self.desk.docs[at];
            let now = std::fs::read_to_string(&doc.path).ok();
            if now.is_none() || now == doc.on_disk || doc.dirty() || doc.card.is_some() || !matches!(doc.tool, Tool::None) {
                continue;
            }
            let Some(Ok(s)) = now.as_ref().map(|t| Schematic::from_text(t)) else { continue };
            let (path, cursor) = (doc.path.clone(), doc.cursor);
            self.desk.docs[at] = Doc { cursor, ..Doc::new(path, s, now) };
            let name = self.desk.docs[at].name();
            self.say(format!("{name} was changed by another program. This is the new version."), Tone::Hint);
            changed = true;
        }
        changed
    }

    /// Ctrl+W. Losing changes needs a second press.
    pub fn close_schematic(&mut self, session: &mut Session) -> Result<()> {
        let Some(doc) = self.desk.docs.get(self.desk.at) else { return self.toggle_schematic(session) };
        if doc.dirty() && !self.confirmed_discard(&doc.path) {
            let path = doc.path.clone();
            self.say(format!("{} is not saved. Ctrl+W again closes it without its changes.", self.relative(&path)), Tone::Warning);
            self.ask_discard(path);
            return Ok(());
        }
        self.clear_confirm();
        self.desk.docs.remove(self.desk.at);
        self.desk.at = self.desk.at.min(self.desk.docs.len().saturating_sub(1));
        if self.desk.docs.is_empty() { self.toggle_schematic(session) } else { self.show_doc(self.desk.at, session) }
    }

    /// F4 goes through the files of code, then through the drawings.
    pub fn next_schematic(&mut self, session: &mut Session) -> Result<bool> {
        let next = if self.view == View::Schematic { self.desk.at + 1 } else { 0 };
        if next < self.desk.docs.len() {
            self.show_doc(next, session)?;
            return Ok(true);
        }
        Ok(false)
    }

    // ---- Screen ----

    /// The part of the screen between the title and the key hints.
    pub fn schematic_panes(&mut self) -> Vec<Node> {
        self.show_drawing();
        self.show_code();
        self.show_curves();
        let title = match self.desk.docs.get(self.desk.at) {
            Some(d) => {
                let s = d.ed.schematic();
                let sheets: String = d.above.iter().map(|a| a.0).chain([d.ed.sheet_index()]).skip(1).map(|i| format!(" ▸ {}", s.sheets[i].name)).collect();
                format!(" {}{sheets}{} ", self.relative(&d.path), if d.dirty() { " *" } else { "" })
            }
            None => " Schematic ".into(),
        };
        let drawing = self.desk.drawing.node(view::SCHEMATIC).with_id("code").with_border_title(RichText::plain(title));
        let id = match self.width {
            0..WIDE => "spice-alone",
            WIDE..160 => "spice",
            _ => "spice-wide",
        };
        let code = self.desk.code.node(view::SPICE).with_id(id).with_border_title(RichText::plain(" SPICE "));
        let shown = self.desk.shown(self.width, self.height);
        let id = match self.height {
            _ if !shown.contains(&Pane::Drawing) => "curves-alone",
            TALL..45 => "curves",
            _ => "curves-tall",
        };
        let title = self.curves_title();
        let curves = self.desk.graph.node(view::GRAPH).with_id(id).with_border_title(RichText::plain(title));
        let left: Vec<Node> = [(Pane::Drawing, drawing), (Pane::Curves, curves)].into_iter().filter(|p| shown.contains(&p.0)).map(|p| p.1).collect();
        let mut out = if left.is_empty() { Vec::new() } else { vec![Node::column(view::STACK, left).with_id("stack")] };
        if shown.contains(&Pane::Code) {
            out.push(code);
        }
        out
    }

    /// Puts the keys into a pane, and shows it if there was no room for it.
    pub fn go_to_pane(&mut self, pane: Pane, session: &mut Session) -> Result<()> {
        // What was typed is taken over on the way out, or says why not.
        if self.desk.pane == Pane::Code && pane != Pane::Code && !self.take_code() {
            self.say("The marked lines were not taken over. F6 goes back to them, and the next change in the drawing drops them.", Tone::Warning);
        }
        self.settle_move();
        self.desk.pane = pane;
        self.show(session)?;
        self.focus_editor(session)
    }

    /// F6.
    pub fn next_pane(&mut self, session: &mut Session) -> Result<()> {
        let curves = self.desk.doc().is_some_and(|d| d.done.is_some());
        let next = match self.desk.pane {
            Pane::Drawing => Pane::Code,
            Pane::Code if curves => Pane::Curves,
            _ => Pane::Drawing,
        };
        self.desk.beside |= next == Pane::Code;
        self.desk.curves |= next == Pane::Curves;
        self.go_to_pane(next, session)
    }

    /// Shows or hides the code. Without room for both, it takes the place of the drawing.
    fn toggle_code(&mut self, session: &mut Session) -> Result<()> {
        if self.width < WIDE {
            return self.go_to_pane(Pane::Code, session);
        }
        self.desk.beside ^= true;
        self.fit_drawing();
        self.go_to_pane(Pane::Drawing, session)
    }

    /// Shows or hides the curves below the drawing, or instead of it where it is low.
    pub fn toggle_curves(&mut self, session: &mut Session) -> Result<()> {
        if self.height < TALL {
            let next = if self.desk.pane == Pane::Curves { Pane::Drawing } else { Pane::Curves };
            return self.go_to_pane(next, session);
        }
        self.desk.curves ^= true;
        self.fit_drawing();
        self.go_to_pane(if self.desk.curves { Pane::Curves } else { Pane::Drawing }, session)
    }

    fn show_drawing(&mut self) {
        let (mono, plain, rest) = (self.screens.dots, self.desk.plain, self.desk.rest);
        let words = self.schematic_info().iter().map(|s| s.0.as_str()).collect::<String>();
        let Some(doc) = self.desk.docs.get_mut(self.desk.at) else {
            return self.desk.drawing.update(|d| {
                d.scene = Default::default();
                (d.card, d.hint) = (None, "No schematic is open. Ctrl+P, \"New schematic\" makes one.".into());
            });
        };
        let faults = simulate::faults(doc);
        let readings = if rest > 0 && matches!(doc.tool, Tool::None) { doc.readings(rest > 1) } else { Vec::new() };
        let (drawn, ghost) = doc.picture();
        let empty = doc.ed.sheet().is_empty() && doc.card.is_none() && matches!(doc.tool, Tool::None);
        let card = doc.card.as_ref().map(|c| c.shown(doc.ed.library()));
        let corner = if let Tool::Box(from) = doc.tool { Some(from) } else { None };
        self.desk.drawing.update(|d| {
            d.scene = scene::Scene { drawn, ghost, chosen: doc.ed.selection.clone(), cursor: doc.cursor, corner, faults, readings, mono, plain };
            d.card = card;
            d.hint = if empty { "This sheet is empty.\na adds a part: type 10k, 100n, npn or V sin, then Enter.\nw draws a wire, ? shows all keys.".into() } else { String::new() };
            d.words = words;
        });
    }

    /// The line below the drawing: what is under the cursor, and what goes on.
    pub fn schematic_info(&mut self) -> Vec<(String, Color)> {
        if self.desk.pane == Pane::Code {
            return self.code_info();
        }
        if self.desk.pane == Pane::Curves {
            return self.curves_info();
        }
        let Some(doc) = self.desk.docs.get_mut(self.desk.at) else { return Vec::new() };
        if let Some(text) = doc.tool_text() {
            return vec![(text, view::COPPER)];
        }
        let rest = doc.ed.selection.first().copied().filter(|_| doc.ed.selection.len() == 1).and_then(|id| doc.at_rest(id));
        let mut out = Vec::new();
        let (at, sheet) = (doc.cursor, doc.ed.sheet_index());
        let hits = doc.ed.hits(at.x as f32, at.y as f32, 0.3);
        let c = doc.ed.connections();
        let findings = doc.ed.findings();
        let chosen = &doc.ed.selection;
        let fault = findings.iter().find(|f| f.sheet == sheet && (f.at == Some(at) || chosen.len() == 1 && f.ids.iter().any(|id| chosen.contains(id))));
        if chosen.len() > 1 {
            out.push((format!("{} chosen  ", chosen.len()), view::YELLOW));
        }
        if let Some(f) = fault {
            out.push((format!("{}  ", f.message), severity_color(f.severity)));
        }
        let (s, library) = (doc.ed.sheet(), doc.ed.library());
        if let Some(p) = chosen.first().filter(|_| chosen.len() == 1).and_then(|id| s.part(*id)) {
            let symbol = library.get(&p.symbol);
            let caption = symbol.map(|s| s.caption(p)).unwrap_or_default();
            out.push((format!("{} {} ", p.name, symbol.map_or(p.symbol.as_str(), |s| &s.name)), view::COPPER));
            out.push((format!("{caption}  "), SILK));
            if let Some(rest) = rest {
                out.push((format!("{rest}  "), scene::READING));
            }
            if let Some(Hit::Pin { pin, .. }) = hits.iter().find(|h| matches!(h, Hit::Pin { part, .. } if *part == p.id)) {
                out.push((format!("pin {}  ", symbol.map_or("", |s| &s.pins[*pin].name)), SILK));
            }
        }
        if let Some(n) = c.at(s, library, at).map(|n| &c.nets[n]) {
            let name = if n.name == "0" { "ground".into() } else { format!("{} {}", if n.bits.is_empty() { "net" } else { "bus" }, n.name) };
            let pins: Vec<String> = n.pins.iter().take(6).filter_map(|(id, pin)| Some(format!("{}.{}", s.part(*id)?.name, library.get(&s.part(*id)?.symbol)?.pins.get(*pin)?.name))).collect();
            out.push((format!("{name}: {}{}", pins.join(" "), if n.pins.len() > 6 { " .." } else { "" }), DIM));
        }
        if out.is_empty() {
            let errors = findings.len();
            out.push((if errors == 0 { "No mistakes found.".into() } else { format!("{errors} mistake{}: f goes to the next one", if errors == 1 { "" } else { "s" }) }, DIM));
        }
        out
    }
}

/// Keys that termite would use to change the focus. Binding them again changes nothing.
pub fn bind(session: &mut Session, app: &App) -> Result<(), termite::Error> {
    for (modifiers, action, name) in [(Modifiers::NONE, actions::NEXT_PIN, "Next part or pin"), (Modifiers::SHIFT, actions::LAST_PIN, "Previous part or pin")] {
        let shortcut = Shortcut { key: KeySymbol::Tab, modifiers };
        for pane in app.desk.shown(app.width, app.height) {
            session.bind_key(BindingScope::Component(Desk::key_of(pane)), KeyBinding::new(shortcut.clone(), action, name).with_repeat(true))?;
        }
    }
    Ok(())
}
