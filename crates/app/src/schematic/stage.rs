//! What the mouse and the keys do on the drawing. Knows nothing of windows: places come in as
//! pixels of the canvas, and the answer is an [`Act`] for what only the window can do.

use super::camera::Camera;
use super::quick::Thing;
use solder_core::schematic::draw::{self, Drawn, Ink, What};
use solder_core::schematic::edit::{self, Change, Dot, Hit, Ids};
use solder_core::schematic::route::{Router, corner};
use solder_core::schematic::{Editor, Label, LabelKind, Library, Netlist, Part, Point, Sheet, pt};
use std::sync::Arc;

type P = (f32, f32);

/// Farther than this, in pixels, a press is a drag.
const SLACK: f32 = 4.;

#[derive(Default)]
pub enum Tool {
    #[default]
    Select,
    Place(Ghost),
    /// Waits for the start of a wire.
    Wire,
    Wiring(Way),
    /// A click puts a dot on a wire, or takes one away.
    Junction,
    /// A click plots what it is on.
    Probe,
}

/// What hangs at the pointer.
#[derive(Clone, Debug, PartialEq)]
pub enum Ghost {
    Part(Part),
    Label(Label),
    Note(String),
    Directive(String),
}

/// A wire that is being drawn.
pub struct Way {
    /// The corners that are fixed. The first is the start.
    pub fixed: Vec<Point>,
    router: Router,
    /// Which way the last piece starts, if the user chose.
    level_first: Option<bool>,
    /// The next click after this wire starts another one.
    again: bool,
    to: Point,
    /// All corners up to the pointer.
    pub shown: Vec<Point>,
}

enum Gesture {
    Pan { from: P, pan: P },
    /// A box, in grid units.
    Box { from: P, more: Ids },
    /// A press on something that can move, with the place in pixels.
    Move { from: P, by: Point, moving: bool },
    /// A press on a pin: a drag finishes the wire, a click leaves it at the pointer.
    Wire { from: P },
}

/// What a click or key asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    /// Edit a text in its place.
    Edit(Spot),
    /// Open the sheet of a part.
    Enter(u32),
    /// Open the file with the code of a part.
    Source(String),
    /// Tell the user.
    Say(String),
    /// Plot what is here.
    Plot { hit: Hit, against: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words {
    Name,
    Value,
    /// A label, note or directive.
    Text,
}

/// A text on the drawing that can be edited there.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub id: u32,
    pub words: Words,
    pub text: String,
    /// The middle of its left edge, in grid units.
    pub at: P,
}

type SceneKey = (u64, usize, Option<Point>);

pub struct Stage {
    pub ed: Editor,
    pub camera: Camera,
    /// Where the camera was after it showed the whole sheet. The same again: nobody moved it.
    fitted: Option<Camera>,
    /// Of the canvas, in pixels.
    pub size: P,
    pub tool: Tool,
    gesture: Option<Gesture>,
    /// In grid units.
    pub mouse: Option<P>,
    pub hover: Option<Hit>,
    /// How each open sheet was reached: the sheet and the part that was entered.
    pub path: Vec<(usize, u32)>,
    /// What was copied last, for a browser that does not give the clipboard back.
    pub clip: String,
    scene: Option<(SceneKey, Arc<Vec<Drawn>>)>,
}

impl Stage {
    pub fn new(ed: Editor) -> Self {
        Self { ed, camera: Camera::default(), fitted: None, size: (0., 0.), tool: Tool::Select, gesture: None, mouse: None, hover: None, path: Vec::new(), clip: String::new(), scene: None }
    }

    /// How far off a click may be, in grid units.
    fn reach(&self) -> f32 {
        (7. / self.camera.zoom).clamp(0.2, 0.9)
    }
    fn at(&self, p: P) -> P {
        self.camera.to_grid(p)
    }
    fn place(p: P) -> Point {
        pt(p.0.round() as i32, p.1.round() as i32)
    }

    /// The place a wire would take: a pin, wire or name near the pointer, or the grid.
    pub fn snap(&self, p: P) -> (Point, bool) {
        let near = Self::place(p);
        if self.holds(near) {
            return (near, true);
        }
        let sheet = self.ed.sheet();
        let far = |q: Point| (q.x as f32 - p.0).hypot(q.y as f32 - p.1);
        // Not so far that a corner cannot lie right beside something.
        let reach = (10. / self.camera.zoom).clamp(0.7, 0.95);
        let nearest = |places: &mut dyn Iterator<Item = Point>| places.min_by(|a, b| far(*a).total_cmp(&far(*b)));
        let ends = sheet.wires.iter().flat_map(|w| [w.from, w.to]);
        let onto = sheet.wires.iter().map(|w| pt(near.x.clamp(w.from.x.min(w.to.x), w.from.x.max(w.to.x)), near.y.clamp(w.from.y.min(w.to.y), w.from.y.max(w.to.y))));
        let places = nearest(&mut self.pins().chain(ends).chain(sheet.labels.iter().map(|l| l.at))).filter(|q| far(*q) <= reach);
        if let Some(at) = places.or_else(|| nearest(&mut onto.into_iter()).filter(|q| far(*q) <= reach)) {
            return (at, true);
        }
        // On the body of a part, the wire goes to its nearest pin.
        if let Tool::Wiring(way) = &self.tool {
            for part in &sheet.parts {
                let Some(s) = self.ed.library().get(&part.symbol) else { continue };
                let (l, t, r, b) = s.turned_body(part);
                if l < p.0 && p.0 < r && t < p.1 && p.1 < b && !part.pins(s).any(|q| q == way.fixed[0]) && let Some(at) = nearest(&mut part.pins(s)) {
                    return (at, true);
                }
            }
        }
        (near, false)
    }

    /// The places of all pins.
    pub fn pins(&self) -> impl Iterator<Item = Point> {
        self.ed.sheet().parts.iter().flat_map(|p| self.ed.library().get(&p.symbol).into_iter().flat_map(|s| p.pins(s)))
    }

    /// Whether a wire that ends here would connect.
    pub fn holds(&self, at: Point) -> bool {
        self.ed.sheet().wires.iter().any(|w| w.touches(at)) || self.ed.sheet().labels.iter().any(|l| l.at == at) || self.pins().any(|p| p == at)
    }

    /// What a click here means. In free space a pin counts from farther away.
    fn look(&self, at: P) -> Option<Hit> {
        self.ed.hits(at.0, at.1, self.reach()).first().copied().or_else(|| {
            let wide = (12. / self.camera.zoom).clamp(0.4, 1.2);
            self.ed.hits(at.0, at.1, wide).first().copied().filter(|h| matches!(h, Hit::Pin { .. }))
        })
    }

    /// Where a drag from this thing starts a wire: at pins, dots and loose ends. When it is
    /// selected, a drag moves it.
    pub fn starts(&self, hit: Hit) -> Option<Point> {
        let sheet = self.ed.sheet();
        let at = match hit {
            Hit::Pin { at, .. } => at,
            Hit::Label(id) => sheet.label(id).filter(|l| l.kind == LabelKind::Junction)?.at,
            Hit::WireEnd { at, .. } => {
                let alone = sheet.wires.iter().filter(|w| w.touches(at)).count() == 1 && !sheet.labels.iter().any(|l| l.at == at);
                alone.then_some(at)?
            }
            _ => return None,
        };
        (!self.ed.selection.contains(&hit.id())).then_some(at)
    }

    /// What the wire that is being drawn would connect to.
    pub fn target(&self) -> Option<Hit> {
        let Tool::Wiring(way) = &self.tool else { return None };
        let at = way.end();
        if way.shown.len() < 2 || !self.holds(at) {
            return None;
        }
        self.ed.hits(at.x as f32, at.y as f32, 0.1).into_iter().find(|h| matches!(h, Hit::Pin { .. } | Hit::WireEnd { .. } | Hit::Wire(_) | Hit::Label(_)))
    }

    // ---- What to draw ----

    /// The sheet as strokes and texts, with what is being dragged in its new place.
    pub fn scene(&mut self) -> Arc<Vec<Drawn>> {
        let by = match self.gesture { Some(Gesture::Move { by, moving: true, .. }) if by != pt(0, 0) => Some(by), _ => None };
        let key = (self.ed.revision(), self.ed.sheet_index(), by);
        if let Some((k, s)) = &self.scene && *k == key {
            return s.clone();
        }
        let drawn = match by {
            Some(by) => draw::sheet(&self.ed.moved(by), self.ed.library()),
            None => draw::sheet(self.ed.sheet(), self.ed.library()),
        };
        let drawn = Arc::new(drawn);
        self.scene = Some((key, drawn.clone()));
        drawn
    }
    pub fn moving(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Move { moving: true, .. }))
    }
    pub fn dragging(&self) -> bool {
        self.gesture.is_some()
    }
    pub fn panning(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Pan { .. }))
    }
    /// The box that is being drawn, and whether touching is enough.
    pub fn frame(&self) -> Option<(P, P, bool)> {
        match (&self.gesture, self.mouse) {
            (Some(Gesture::Box { from, .. }), Some(to)) => Some((*from, to, to.0 < from.0)),
            _ => None,
        }
    }
    /// What hangs at the pointer, drawn there.
    pub fn ghost(&self) -> Option<Vec<Drawn>> {
        let Tool::Place(ghost) = &self.tool else { return None };
        let at = Self::place(self.mouse?);
        Some(match ghost {
            Ghost::Part(p) => draw::part(&Part { at, ..p.clone() }, self.ed.library()),
            Ghost::Label(l) => draw::label(&Label { at, ..l.clone() }),
            Ghost::Note(t) => vec![text_at(at, Ink::Note, t)],
            Ghost::Directive(t) => vec![text_at(at, Ink::Directive, t)],
        })
    }
    /// The net under the pointer.
    pub fn hover_net(&mut self) -> Option<usize> {
        let hit = self.hover?;
        self.net_of(hit)
    }
    pub fn net_of(&mut self, hit: Hit) -> Option<usize> {
        let n = self.ed.netlist();
        let c = &n.connections[self.ed.sheet_index()];
        match hit {
            Hit::Pin { part, pin, .. } => c.of_pin.get(&(part, pin)),
            Hit::Wire(id) | Hit::WireEnd { wire: id, .. } => c.of_wire.get(&id),
            Hit::Label(id) => c.of_label.get(&id),
            _ => None,
        }
        .copied()
    }

    // ---- Mouse ----

    pub fn press(&mut self, px: P, more: bool, copy: bool) -> Act {
        let at = self.at(px);
        self.mouse = Some(at);
        match &mut self.tool {
            Tool::Place(_) => {
                self.put(Self::place(at), more);
                return Act::None;
            }
            Tool::Wire => {
                let (from, _) = self.snap(at);
                self.start_wire(from);
                if let Tool::Wiring(way) = &mut self.tool {
                    way.again = true;
                }
                self.gesture = Some(Gesture::Wire { from: px });
                return Act::None;
            }
            Tool::Wiring(_) => return self.wire_click(at),
            Tool::Junction => return self.junction(at),
            Tool::Probe => {
                return match self.ed.hits(at.0, at.1, self.reach()).first() {
                    Some(hit) => Act::Plot { hit: *hit, against: copy },
                    None => {
                        self.gesture = Some(Gesture::Pan { from: px, pan: self.camera.pan });
                        Act::None
                    }
                };
            }
            Tool::Select => {}
        }
        let Some(hit) = self.look(at) else {
            if !more {
                self.ed.selection.clear();
            }
            self.gesture = Some(Gesture::Box { from: at, more: if more { self.ed.selection.clone() } else { Ids::new() } });
            return Act::None;
        };
        // A wire starts at a pin, unless the part is chosen and the user wants to drag it.
        if !more && !(copy && matches!(hit, Hit::WireEnd { .. })) && let Some(at) = self.starts(hit) {
            self.ed.selection.clear();
            self.start_wire(at);
            self.gesture = Some(Gesture::Wire { from: px });
            return Act::None;
        }
        let id = hit.id();
        if more {
            if !self.ed.selection.remove(&id) {
                self.ed.selection.insert(id);
            }
        } else if !self.ed.selection.contains(&id) {
            self.ed.selection = [id].into();
        }
        if copy {
            let clip = self.ed.copy();
            if let Some((l, t, _, _)) = self.corner() {
                self.ed.paste(&clip, pt(l, t));
            }
        }
        self.gesture = Some(Gesture::Move { from: px, by: pt(0, 0), moving: false });
        Act::None
    }

    /// The top left place of the selection, as [`Editor::paste`] counts it.
    fn corner(&self) -> Option<(i32, i32, i32, i32)> {
        let s = self.ed.sheet();
        let on = |id: &u32| self.ed.selection.contains(id);
        let parts = s.parts.iter().filter(|x| on(&x.id)).map(|x| x.at);
        let wires = s.wires.iter().filter(|x| on(&x.id)).flat_map(|w| [w.from, w.to]);
        let labels = s.labels.iter().filter(|x| on(&x.id)).map(|x| x.at);
        let texts = s.notes.iter().filter(|x| on(&x.id)).map(|x| x.at).chain(s.directives.iter().filter(|x| on(&x.id)).map(|x| x.at));
        parts.chain(wires).chain(labels).chain(texts).map(|p| (p.x, p.y, p.x, p.y)).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    }

    pub fn press_pan(&mut self, px: P) {
        self.gesture = Some(Gesture::Pan { from: px, pan: self.camera.pan });
    }

    /// Returns whether anything has to be drawn again.
    pub fn moved(&mut self, px: P) -> bool {
        let at = self.at(px);
        let before = self.mouse.replace(at).map(Self::place);
        let slack = |from: P| (px.0 - from.0).abs().max((px.1 - from.1).abs()) > SLACK;
        match &mut self.gesture {
            Some(Gesture::Pan { from, pan }) => {
                self.camera.pan = (pan.0 + px.0 - from.0, pan.1 + px.1 - from.1);
                return true;
            }
            Some(Gesture::Move { from, by, moving }) => {
                *moving |= slack(*from);
                if *moving {
                    let z = self.camera.zoom;
                    *by = pt(((px.0 - from.0) / z).round() as i32, ((px.1 - from.1) / z).round() as i32);
                }
                return *moving;
            }
            Some(Gesture::Box { .. }) => return true,
            _ => {}
        }
        let to = self.snap(at).0;
        if let Tool::Wiring(way) = &mut self.tool {
            way.aim(to);
        }
        let hover = match self.tool {
            Tool::Place(_) => None,
            _ => self.look(at),
        };
        let same = std::mem::replace(&mut self.hover, hover) == hover;
        !same || !matches!(self.tool, Tool::Select | Tool::Probe) && before != Some(Self::place(at))
    }

    pub fn leave(&mut self) {
        self.hover = None;
        if self.gesture.is_none() {
            self.mouse = None;
        }
    }

    pub fn release(&mut self, px: P) -> Act {
        let at = self.at(px);
        match self.gesture.take() {
            Some(Gesture::Move { by, moving: true, .. }) => {
                self.ed.move_by(by);
                return self.told();
            }
            Some(Gesture::Box { from, more }) => {
                let mut found = edit::inside(self.ed.sheet(), self.ed.library(), from, at, at.0 < from.0);
                found.extend(more);
                self.ed.selection = found;
            }
            Some(Gesture::Wire { from }) if (px.0 - from.0).abs().max((px.1 - from.1).abs()) > SLACK => {
                let to = self.snap(at).0;
                if let Tool::Wiring(way) = &mut self.tool {
                    way.aim(to);
                    if way.shown.len() > 1 {
                        return self.finish_wire();
                    }
                }
            }
            _ => {}
        }
        Act::None
    }

    /// A second click at the same place.
    pub fn double(&mut self, px: P) -> Act {
        let at = self.at(px);
        self.gesture = None;
        if let Tool::Wiring(way) = &mut self.tool {
            // The two clicks fixed this place already.
            way.again = false;
            if way.fixed.len() > 1 {
                return self.finish_wire();
            }
            self.tool = Tool::Select;
        }
        if matches!(self.tool, Tool::Wire) {
            self.tool = Tool::Select;
            return Act::None;
        }
        if !matches!(self.tool, Tool::Select) {
            return Act::None;
        }
        let hits = self.ed.hits(at.0, at.1, self.reach());
        // Texts beside a part count too, though they are not part of its body.
        if let Some(spot) = self.words_at(at) {
            self.ed.selection = [spot.id].into();
            return Act::Edit(spot);
        }
        let part = hits.iter().find_map(|h| match h { Hit::Part(id) | Hit::Pin { part: id, .. } => Some(*id), _ => None });
        match hits.first() {
            Some(Hit::Wire(_) | Hit::WireEnd { .. }) => {
                self.ed.select_net(Self::place(at));
                Act::None
            }
            Some(Hit::Label(id) | Hit::Note(id) | Hit::Directive(id)) => self.spot(*id, Words::Text).map_or(Act::None, Act::Edit),
            _ => match part {
                Some(id) => {
                    self.ed.selection = [id].into();
                    if self.ed.sheet().part(id).is_some_and(|p| p.symbol.starts_with("sheet:")) {
                        return Act::Enter(id);
                    }
                    if let Some(file) = self.ed.file_of(id) {
                        return Act::Source(file.into());
                    }
                    self.spot(id, Words::Value).or_else(|| self.spot(id, Words::Name)).map_or(Act::None, Act::Edit)
                }
                None => Act::None,
            },
        }
    }

    /// The name or value under the pointer.
    fn words_at(&mut self, at: P) -> Option<Spot> {
        let scene = self.scene();
        let (id, words) = scene.iter().find_map(|d| {
            let words = match d.ink { Ink::Name => Words::Name, Ink::Value => Words::Value, _ => return None };
            let (l, t, r, b) = text_box(d)?;
            (l - 0.2 <= at.0 && at.0 <= r + 0.2 && t <= at.1 && at.1 <= b).then_some((d.id, words))
        })?;
        self.spot(id, words)
    }

    /// Where a text of a thing is, for editing it there.
    pub fn spot(&mut self, id: u32, words: Words) -> Option<Spot> {
        let scene = self.scene();
        let sheet = self.ed.sheet();
        let ink = match words { Words::Name => &[Ink::Name][..], Words::Value => &[Ink::Value], Words::Text => &[Ink::Label, Ink::Note, Ink::Directive] };
        let shown = scene.iter().filter(|d| d.id == id && ink.contains(&d.ink)).find_map(text_box);
        let (text, or) = match words {
            Words::Text => {
                let l = sheet.labels.iter().find(|l| l.id == id && l.kind.has_text()).map(|l| (l.text.clone(), l.at));
                let d = sheet.directives.iter().find(|d| d.id == id).map(|d| (d.text.clone(), d.at));
                l.or(d).or_else(|| sheet.notes.iter().find(|n| n.id == id).map(|n| (n.text.clone(), n.at)))?
            }
            _ => {
                let p = sheet.part(id)?;
                let s = self.ed.library().get(&p.symbol)?;
                if words == Words::Name {
                    (p.name.clone(), p.at)
                } else {
                    s.field("value")?;
                    (s.get(p, "value").to_string(), p.at)
                }
            }
        };
        let at = shown.map_or((or.x as f32 + 0.5, or.y as f32), |(l, t, _, b)| (l, (t + b) / 2.));
        Some(Spot { id, words, text, at })
    }

    /// Takes over what was typed into a [`Spot`]. An empty value means the usual one.
    pub fn typed(&mut self, spot: &Spot, text: &str) -> Act {
        use solder_core::spice::value;
        match spot.words {
            Words::Name if text.trim().is_empty() => return Act::None,
            Words::Name => self.ed.set(spot.id, "name", text),
            Words::Value => {
                let part = self.ed.schematic().part(spot.id).map(|p| p.1.symbol.clone()).unwrap_or_default();
                let number = self.ed.library().get(&part).and_then(|s| s.field("value")).is_some_and(|f| f.kind == solder_core::schematic::symbols::FieldKind::Number);
                self.ed.set(spot.id, "value", &if number { value::clean(text) } else { text.trim().to_string() });
            }
            Words::Text if text.trim().is_empty() => {
                self.ed.selection = [spot.id].into();
                self.ed.delete();
            }
            Words::Text => self.ed.set_text(spot.id, text.trim_end()),
        }
        self.told()
    }

    /// Nets that the last change joined, in words. Easy to miss on the drawing.
    fn told(&mut self) -> Act {
        match self.ed.joined.first() {
            Some((a, b)) => {
                let more = self.ed.joined.len() - 1;
                let more = if more > 0 { format!(", and {more} more") } else { String::new() };
                Act::Say(format!("{a} and {b} are connected now{more}"))
            }
            None => Act::None,
        }
    }

    // ---- Wires ----

    pub fn start_wire(&mut self, from: Point) {
        let router = Router::new(self.ed.sheet(), self.ed.library());
        self.tool = Tool::Wiring(Way { fixed: vec![from], router, level_first: None, again: false, to: from, shown: vec![from] });
    }

    /// The key W: starts at the pin or wire under the pointer, or waits for a click.
    pub fn wire_key(&mut self) {
        self.gesture = None;
        match self.mouse.map(|m| self.snap(m)) {
            Some((at, true)) => self.start_wire(at),
            _ => self.tool = Tool::Wire,
        }
    }

    fn wire_click(&mut self, at: P) -> Act {
        let (to, holds) = self.snap(at);
        let Tool::Wiring(way) = &mut self.tool else { return Act::None };
        way.aim(to);
        if holds && way.shown.len() > 1 {
            return self.finish_wire();
        }
        if way.shown.len() > 1 {
            way.fixed = way.shown.clone();
            way.level_first = None;
        }
        Act::None
    }

    /// Ends the wire where it is.
    pub fn finish_wire(&mut self) -> Act {
        let Tool::Wiring(way) = std::mem::take(&mut self.tool) else { return Act::None };
        self.gesture = None;
        if way.shown.len() > 1 {
            self.ed.wire(&way.shown);
        }
        if way.again {
            self.tool = Tool::Wire;
        }
        self.told()
    }

    // ---- Junctions ----

    /// Puts a dot on the wire here, or takes away the one that is there.
    fn junction(&mut self, at: P) -> Act {
        let (at, _) = self.snap(at);
        match self.ed.junction(at) {
            Dot::Nothing => Act::Say("There is no wire here. A junction goes on a wire, or where two of them cross".into()),
            Dot::Removed(true) => Act::Say("The wires only cross here now".into()),
            Dot::Placed(_, true) => match self.told() {
                Act::None => Act::Say("The two wires are connected now".into()),
                told => told,
            },
            _ => self.told(),
        }
    }

    /// The key J: a dot on the wire under the pointer, or waits for a click.
    pub fn junction_key(&mut self) -> Act {
        self.gesture = None;
        match self.mouse {
            Some(m) if self.ed.sheet().wires.iter().any(|w| w.touches(self.snap(m).0)) => {
                self.tool = Tool::Select;
                self.junction(m)
            }
            _ => {
                self.tool = Tool::Junction;
                Act::None
            }
        }
    }

    /// Bends the wire the other way.
    pub fn flip_wire(&mut self) -> bool {
        let Tool::Wiring(way) = &mut self.tool else { return false };
        let level = way.shown.get(way.fixed.len() - 1..).filter(|s| s.len() > 1).is_none_or(|s| s[0].y == s[1].y);
        way.level_first = Some(!level);
        way.route();
        true
    }

    // ---- Keys ----

    /// Hangs a new thing at the pointer.
    pub fn take(&mut self, thing: &Thing) -> bool {
        let ghost = match thing {
            Thing::Part { symbol, value, params } => {
                let Some(mut p) = self.ed.new_part(symbol) else { return false };
                p.value = value.clone();
                p.params.extend(params.iter().cloned());
                Ghost::Part(p)
            }
            Thing::Label(kind, text) => {
                let usual = match kind { LabelKind::Ground | LabelKind::Junction => "", LabelKind::Power => "VCC", LabelKind::Net => "net", LabelKind::Input => "in", LabelKind::Output => "out", LabelKind::Port => "port" };
                Ghost::Label(Label { kind: *kind, text: if text.is_empty() { usual.into() } else { text.clone() }, ..Label::default() })
            }
            Thing::Note(t) => Ghost::Note(if t.is_empty() { "Note".into() } else { t.clone() }),
            Thing::Directive(t) => Ghost::Directive(if t.is_empty() { ".param x=1".into() } else { t.clone() }),
        };
        self.gesture = None;
        self.tool = Tool::Place(ghost);
        true
    }

    /// Puts down what hangs at the pointer. `again` keeps the next one there.
    fn put(&mut self, at: Point, again: bool) {
        let Tool::Place(ghost) = std::mem::take(&mut self.tool) else { return };
        let id = match &ghost {
            Ghost::Part(p) => self.ed.place(Part { at, ..p.clone() }),
            Ghost::Label(l) => self.ed.place_label(l.kind, &l.text, at, l.turn),
            Ghost::Note(t) => self.ed.place_note(t, at),
            Ghost::Directive(t) => self.ed.place_directive(t, at),
        };
        self.ed.selection = [id].into();
        if again {
            self.tool = Tool::Place(match ghost {
                Ghost::Part(p) => {
                    let name = self.ed.new_part(&p.symbol).map_or_else(|| p.name.clone(), |n| n.name);
                    Ghost::Part(Part { name, ..p })
                }
                g => g,
            });
        }
    }

    /// Turns or mirrors the ghost, or else the selection. Returns whether there was one.
    pub fn turn(&mut self, mirror: bool) -> bool {
        match &mut self.tool {
            Tool::Place(Ghost::Part(p)) => {
                let how = if mirror { Change::Mirror(pt(0, 0)) } else { Change::Turn(pt(0, 0)) };
                turn_part(p, how);
            }
            Tool::Place(Ghost::Label(l)) => l.turn = (l.turn + if mirror { 2 } else { 1 }) % 4,
            Tool::Place(_) => {}
            _ if self.ed.selection.is_empty() => return false,
            _ if mirror => self.ed.mirror(),
            _ => self.ed.rotate(),
        }
        true
    }

    /// Escape: ends the innermost thing first.
    pub fn cancel(&mut self) {
        if self.gesture.take().is_some_and(|g| !matches!(g, Gesture::Wire { .. })) {
            return;
        }
        match self.tool {
            Tool::Select => match self.ed.selection.is_empty() {
                true => self.back(),
                false => self.ed.selection.clear(),
            },
            _ => self.tool = Tool::Select,
        }
    }

    /// Ends every tool, for undo and for another sheet.
    pub fn idle(&mut self) {
        self.gesture = None;
        self.hover = None;
        if !matches!(self.tool, Tool::Probe) {
            self.tool = Tool::Select;
        }
    }
    pub fn undo(&mut self) -> bool {
        self.idle();
        self.ed.undo()
    }
    pub fn redo(&mut self) -> bool {
        self.idle();
        self.ed.redo()
    }

    /// Where a paste goes: to the pointer, or to the middle of what is in sight.
    pub fn paste(&mut self, text: &str) -> bool {
        self.idle();
        let (l, t, r, b) = self.camera.sight(self.size);
        let at = self.mouse.unwrap_or(((l + r) / 2., (t + b) / 2.));
        self.ed.paste(text, Self::place(at))
    }

    /// A copy beside the selection, or below it if that is nearer.
    pub fn duplicate(&mut self) {
        self.idle();
        let clip = self.ed.copy();
        if let (Some((l, t, _, _)), Some((left, top, right, bottom))) = (self.corner(), edit::bounds(self.ed.sheet(), self.ed.library(), &self.ed.selection)) {
            let (w, h) = ((right - left).ceil() as i32 + 2, (bottom - top).ceil() as i32 + 2);
            self.ed.paste(&clip, if w < h { pt(l + w, t) } else { pt(l, t + h) });
        }
    }

    // ---- Sheets ----

    /// Goes into the sheet that a part stands for.
    pub fn enter(&mut self, part: u32) -> bool {
        let name = self.ed.schematic().part(part).and_then(|(_, p)| p.symbol.strip_prefix("sheet:").map(String::from));
        let Some(to) = name.and_then(|n| self.ed.schematic().sheet_named(&n)) else { return false };
        self.path.push((self.ed.sheet_index(), part));
        self.show_sheet(to);
        true
    }
    /// Back to the sheet around this one, with the part selected that was entered.
    pub fn back(&mut self) {
        if let Some((sheet, part)) = self.path.pop() {
            self.show_sheet(sheet);
            if self.ed.sheet().part(part).is_some() {
                self.ed.selection = [part].into();
            }
        }
    }
    /// Opens any sheet, as from a list.
    pub fn open(&mut self, sheet: usize) {
        self.path.clear();
        self.show_sheet(sheet);
    }
    fn show_sheet(&mut self, sheet: usize) {
        self.idle();
        self.ed.open_sheet(sheet);
        self.fit();
    }

    /// Shows the whole sheet.
    pub fn fit(&mut self) {
        let all: Ids = self.ed.sheet().ids().collect();
        let bounds = edit::bounds(self.ed.sheet(), self.ed.library(), &all).unwrap_or((-10., -8., 30., 20.));
        // Names and values reach a little farther than the bodies.
        let around = (bounds.0 - 1., bounds.1 - 1.5, bounds.2 + 2., bounds.3 + 1.5);
        self.camera.fit(around, self.size, (24., 24., 24., 60.));
        self.fitted = Some(self.camera);
    }
    /// The canvas has another size, as when a panel opens. A sheet that was shown as a whole still is.
    pub fn resized(&mut self, size: P) {
        let whole = self.fitted == Some(self.camera);
        self.size = size;
        if whole {
            self.fit();
        }
    }

    /// Has the selection in sight, after it was chosen elsewhere.
    pub fn reveal(&mut self) {
        if let Some((l, t, r, b)) = edit::bounds(self.ed.sheet(), self.ed.library(), &self.ed.selection) {
            self.camera.reveal(((l + r) / 2., (t + b) / 2.), self.size);
        }
    }

    /// The name of a part or net for people, such as `R1` or `out`.
    pub fn called(&mut self, hit: Hit) -> Option<String> {
        let n: Arc<Netlist> = self.ed.netlist();
        let sheet: &Sheet = self.ed.sheet();
        match hit {
            Hit::Part(id) => sheet.part(id).map(|p| p.name.clone()),
            Hit::Pin { part, pin, .. } => {
                let p = sheet.part(part)?;
                let library: &Library = self.ed.library();
                let pin_name = library.get(&p.symbol)?.pins.get(pin)?.name.clone();
                let net = n.connections[self.ed.sheet_index()].pin(part, pin).map_or("", |n| n.name.as_str());
                Some(format!("{} pin {pin_name}, net {}", p.name, if net == "0" { "0 (ground)" } else { net }))
            }
            _ => {
                let net = self.net_of(hit)?;
                let name = n.net_name(self.ed.sheet_index(), net);
                Some(if name == "0" { "Ground".into() } else if name.contains(':') { format!("Bus {name}") } else { format!("Net {name}") })
            }
        }
    }
}

impl Way {
    fn aim(&mut self, to: Point) {
        if to != self.to {
            self.to = to;
            self.route();
        }
    }
    fn route(&mut self) {
        let from = self.fixed[self.fixed.len() - 1];
        self.shown = self.fixed.clone();
        if from == self.to {
            return;
        }
        let way = match self.level_first {
            // The user bends it by hand, so no detours.
            Some(level) => vec![from, corner(from, self.to, level), self.to],
            None => self.router.route(from, self.to, None),
        };
        for p in way {
            if self.shown.last() != Some(&p) {
                self.shown.push(p);
            }
        }
    }
    pub fn end(&self) -> Point {
        self.to
    }
}

fn turn_part(p: &mut Part, how: Change) {
    match how {
        Change::Mirror(_) => {
            p.mirror = !p.mirror;
            p.turn = (4 - p.turn) % 4;
        }
        _ => p.turn = (p.turn + 1) % 4,
    }
}

fn text_at(at: Point, ink: Ink, text: &str) -> Drawn {
    Drawn { id: 0, ink, what: What::Text { x: at.x as f32, y: at.y as f32, text: text.into(), side: draw::Side::Left, size: 1. } }
}

/// About where a text is: left, top, right, bottom.
pub fn text_box(d: &Drawn) -> Option<(f32, f32, f32, f32)> {
    let What::Text { x, y, text, side, size } = &d.what else { return None };
    let long = text.chars().count() as f32 * edit::LETTER * size;
    let left = match side { draw::Side::Left => *x, draw::Side::Centre => x - long / 2., draw::Side::Right => x - long };
    Some((left, y - size * 0.6, left + long, y + size * 0.6))
}


#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
