//! The circuit canvas: state, editing and mouse handling. Drawing is in `view/bench.rs`.

use crate::workspace::{Problem, Workspace};
use gpui::{
    AppContext as _, Bounds, Context, Entity, FocusHandle, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollEvent, Subscription, Window, actions, point, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::slider::{SliderEvent, SliderState, SliderValue};
use solder_core::board::Board;
use solder_core::check::{self, Fault};
use solder_core::circuit::{Circuit, End, Kind};
use solder_core::wiring::Progress;
use solder_core::clock::Instant;
use solder_core::disk;
pub use solder_core::edit::{format_value, parse_value};
use solder_core::edit::{self, History};
use solder_core::mishap::Mishap;
use solder_core::own::{self, Shelf};
use solder_core::pins::Severity;
use solder_core::engine::{Frame, PartState, gist};
use solder_core::scope::Point as Probe;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

actions!(bench, [Remove, Rotate, Cancel, Undo, Redo]);

pub enum Drag {
    Pan { mouse: Point<Pixels>, pan: Point<f32> },
    /// Parts moving together, with where each one started.
    Move { from: (f32, f32), parts: Vec<(u32, i32, i32)>, before: Circuit },
    Press(u32),
}

/// The value editor of the selected part.
pub struct Inspector {
    pub part: u32,
    pub input: Option<Entity<InputState>>,
    /// One for each of the part's dials.
    pub sliders: Vec<Entity<SliderState>>,
    /// In place of the sliders, for numbers from a data sheet, and which of them is not usable.
    pub fields: Vec<Entity<InputState>>,
    pub wrong: std::collections::BTreeSet<usize>,
    /// The typed text is not a usable value.
    pub invalid: bool,
    _changes: Vec<Subscription>,
}

pub struct Bench {
    pub focus: FocusHandle,
    pub circuit: Circuit,
    /// The files of the project's own parts.
    pub shelf: Shelf,
    /// A circuit.json that cannot be read is never overwritten.
    pub unreadable: Option<String>,
    /// The file as last read or written.
    on_disk: Option<String>,
    history: History,

    /// Pixels per grid step, and where the grid's origin is inside the canvas.
    pub zoom: f32,
    pub pan: Point<f32>,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Fit everything on the next paint, once the canvas size is known.
    pub fit: Rc<Cell<bool>>,

    /// A part or wire id.
    pub selected: Option<u32>,
    pub placing: Option<(Kind, u8)>,
    pub wiring: Option<End>,
    pub mouse: Option<(f32, f32)>,
    drag: Option<Drag>,
    pub inspector: Option<Inspector>,
    /// Building the circuit for real, one step at a time.
    pub guide: Option<Guide>,

    pub faults: Vec<Fault>,
    /// What is broken on purpose, in this and the next simulation. Not saved.
    pub mishaps: Vec<Mishap>,
    pub frame: Option<Frame>,
    pub alerts: Vec<(u32, String)>,
    pub pixel: Option<(u8, [u8; 3])>,
    /// How far each motor's shaft has turned on screen, in radians.
    pub spin: HashMap<u32, f32>,
    shown_at: Option<Instant>,
    pub pressed: HashSet<u32>,
}

/// Which step of building the circuit is shown, and which are done.
pub struct Guide {
    pub at: usize,
    pub progress: Progress,
}

impl Bench {
    pub fn new(board: &Board, cx: &mut Context<Workspace>) -> Self {
        Self {
            focus: cx.focus_handle(),
            circuit: Circuit::new(board),
            shelf: Shelf::default(),
            unreadable: None,
            on_disk: None,
            history: History::default(),
            zoom: 14.,
            pan: point(40., 40.),
            bounds: Rc::default(),
            fit: Rc::new(Cell::new(true)),
            selected: None,
            placing: None,
            wiring: None,
            mouse: None,
            drag: None,
            inspector: None,
            guide: None,
            faults: Vec::new(),
            mishaps: Vec::new(),
            frame: None,
            alerts: Vec::new(),
            pixel: None,
            spin: HashMap::new(),
            shown_at: None,
            pressed: HashSet::new(),
        }
    }

    pub fn state(&self, part: u32) -> Option<&PartState> {
        self.frame.as_ref()?.parts.get(&part)
    }

    /// Clears everything a simulation left on screen.
    pub fn idle(&mut self) {
        self.frame = None;
        self.alerts.clear();
        self.pixel = None;
        self.shown_at = None;
    }

    /// Takes a new frame and returns the alerts not seen before in this run.
    pub fn show(&mut self, at: Instant, frame: Frame) -> Vec<(u32, String)> {
        let dt = self.shown_at.replace(at).map_or(0., |t| at.saturating_duration_since(t).as_secs_f32()).min(0.1);
        for (id, s) in &frame.parts {
            // Slowed down, because true speed would only flicker.
            let shown = s.rpm.signum() * s.rpm.abs().min(6000.).powf(0.75);
            let angle = self.spin.entry(*id).or_default();
            *angle = (*angle + shown * dt * std::f32::consts::TAU / 60.) % std::f32::consts::TAU;
        }
        let fresh = self.hear(&frame);
        self.frame = Some(frame);
        fresh
    }

    /// The alerts of a frame that were not seen before in this run, shown or not.
    pub fn hear(&mut self, frame: &Frame) -> Vec<(u32, String)> {
        let mut fresh = Vec::new();
        for (part, message) in &frame.alerts {
            if !self.alerts.iter().any(|a| a.0 == *part && gist(&a.1) == gist(message)) {
                self.alerts.push((*part, message.clone()));
                fresh.push((*part, message.clone()));
            }
        }
        fresh
    }

    pub fn severity(&self, part: u32) -> Option<Severity> {
        let alert = self.alerts.iter().any(|a| a.0 == part).then_some(Severity::Error);
        self.faults.iter().filter(|f| f.part == part).map(|f| f.severity).chain(alert).min()
    }

    fn to_grid(&self, p: Point<Pixels>) -> (f32, f32) {
        let o = self.bounds.get().origin;
        ((f32::from(p.x - o.x) - self.pan.x) / self.zoom, (f32::from(p.y - o.y) - self.pan.y) / self.zoom)
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// The leg or hole under the mouse.
    pub fn end_near(&self, (x, y): (f32, f32), board: &Board) -> Option<End> {
        let (gx, gy) = (x.round(), y.round());
        ((x - gx).hypot(y - gy) < 0.38).then(|| self.circuit.end_at(gx as i32, gy as i32, board)).flatten()
    }

    pub fn wire_near(&self, p: (f32, f32), board: &Board) -> Option<u32> {
        self.circuit.wires.iter().rev().find_map(|w| {
            let (a, b) = (self.circuit.end_position(w.a, board)?, self.circuit.end_position(w.b, board)?);
            let c = wire_curve((a.0 as f32, a.1 as f32), (b.0 as f32, b.1 as f32));
            let near = (0..=40).any(|i| {
                let q = bezier(&c, i as f32 / 40.);
                (q.0 - p.0).hypot(q.1 - p.1) < 0.45
            });
            near.then_some(w.id)
        })
    }

    /// Where a probe put here touches: a terminal, or a wire through one of its ends.
    pub fn probe_near(&self, at: (f32, f32), board: &Board) -> Option<End> {
        let wire = || self.wire_near(at, board).and_then(|id| self.circuit.wires.iter().find(|w| w.id == id)).map(|w| w.a);
        self.end_near(at, board).or_else(wire)
    }

    fn part_near(&self, (x, y): (f32, f32), board: &Board) -> Option<u32> {
        let hit = |id: &u32| {
            let (l, t, r, b) = self.circuit.part(*id).unwrap().bounds(board);
            x >= l && x <= r && y >= t && y <= b
        };
        // Smaller things lie on top of breadboards.
        let (flat, raised): (Vec<_>, Vec<_>) = self.circuit.parts.iter().partition(|p| p.kind.columns().is_some());
        let ids: Vec<u32> = raised.into_iter().rev().chain(flat.into_iter().rev()).map(|p| p.id).collect();
        ids.into_iter().find(hit)
    }
}

/// Control points of a wire, which sags like a jumper cable.
pub fn wire_curve(a: (f32, f32), b: (f32, f32)) -> [(f32, f32); 4] {
    let reach = (a.0 - b.0).hypot(a.1 - b.1);
    let sag = (reach * 0.18).min(4.);
    let third = |t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t + sag);
    [a, third(0.25), third(0.75), b]
}

pub fn bezier(c: &[(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1. - t;
    let k = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
    let sum = |f: fn(&(f32, f32)) -> f32| c.iter().zip(k).map(|(p, k)| f(p) * k).sum();
    (sum(|p| p.0), sum(|p| p.1))
}

/// How many wires of the file have no leg to go to.
fn lost_wires(file: Option<&str>, c: &Circuit) -> usize {
    file.map_or(0, Circuit::count_wires).saturating_sub(c.wires.len())
}

impl Workspace {
    // ---- File ----

    pub fn circuit_changed_on_disk(&self) -> bool {
        let Some(p) = &self.project else { return false };
        disk::read_to_string(p.root.join(Circuit::FILE)).ok() != self.bench.on_disk
    }

    pub fn load_circuit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let mut lost = 0;
        let b = &mut self.bench;
        b.on_disk = disk::read_to_string(p.root.join(Circuit::FILE)).ok();
        b.shelf = Shelf::of(&p.root);
        match Circuit::load(&p.root, p.board) {
            Ok(c) => {
                lost = lost_wires(b.on_disk.as_deref(), &c);
                b.circuit = c;
                b.unreadable = None;
            }
            Err(e) => {
                b.circuit = Circuit::new(p.board);
                b.unreadable = Some(format!("{e:#}"));
            }
        }
        b.mishaps.clear();
        b.history.clear();
        b.drag = None;
        b.wiring = None;
        b.placing = None;
        b.fit.set(true);
        self.select(None, window, cx);
        self.circuit_edited(cx);
        self.tell_lost(lost, window, cx);
    }

    fn tell_lost(&mut self, lost: usize, window: &mut Window, cx: &mut Context<Self>) {
        if lost > 0 {
            self.notify_error(format!("{lost} wires in circuit.json end at legs that their parts no longer have, so they are left out. They are gone for good once you change the circuit."), window, cx);
        }
    }

    /// Takes over what another program wrote, as a step that can be undone.
    /// View and selection stay.
    pub fn adopt_circuit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let fresh = Circuit::load(&p.root, p.board);
        let (Ok(fresh), None) = (fresh, &self.bench.unreadable) else { return self.load_circuit(window, cx) };
        let b = &mut self.bench;
        b.on_disk = disk::read_to_string(p.root.join(Circuit::FILE)).ok();
        b.shelf = Shelf::of(&p.root);
        let before = match b.drag.take() {
            Some(Drag::Move { before, .. }) => before,
            other => {
                b.drag = other;
                b.circuit.clone()
            }
        };
        let lost = lost_wires(b.on_disk.as_deref(), &fresh);
        b.circuit = fresh;
        b.wiring = None;
        if before != b.circuit {
            b.history.remember(before.clone());
        }
        if let Some(id) = b.selected && before.part(id) != b.circuit.part(id) {
            let still = b.circuit.part(id).map(|p| p.id);
            self.select(still, window, cx);
        }
        self.circuit_edited(cx);
        self.tell_lost(lost, window, cx);
        cx.notify();
    }

    pub fn save_circuit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        if self.bench.unreadable.is_some() {
            return;
        }
        if let Err(e) = self.bench.circuit.save(&p.root) {
            return self.notify_error(format!("Cannot save circuit.json: {e}"), window, cx);
        }
        self.bench.on_disk = disk::read_to_string(p.root.join(Circuit::FILE)).ok();
        // An open circuit.json tab follows along.
        self.sync_from_disk(window, cx);
    }

    /// Rechecks the circuit and hands it to a running simulation.
    fn circuit_edited(&mut self, cx: &mut Context<Self>) {
        self.check_circuit();
        self.check_probes(cx);
        if let Some(s) = self.session.simulation() {
            s.set_circuit(self.bench.circuit.clone());
        }
        let circuit = &self.bench.circuit;
        if self.bench.mishaps.iter().any(|m| !m.fits(circuit)) {
            self.bench.mishaps.retain(|m| m.fits(circuit));
            self.give_mishaps();
        }
        self.world_follows(cx);
    }

    /// Hands what is broken to a running simulation.
    pub fn give_mishaps(&self) {
        if let Some(s) = self.session.simulation() {
            s.set_mishaps(self.bench.mishaps.clone());
        }
    }

    /// Breaks something on purpose, or mends it.
    pub fn toggle_mishap(&mut self, m: Mishap, cx: &mut Context<Self>) {
        let list = &mut self.bench.mishaps;
        match list.iter().position(|x| *x == m) {
            Some(i) => {
                list.remove(i);
            }
            None => list.push(m),
        }
        self.give_mishaps();
        cx.notify();
    }

    pub fn mend_all(&mut self, cx: &mut Context<Self>) {
        self.bench.mishaps.clear();
        self.give_mishaps();
        cx.notify();
    }

    pub fn check_circuit(&mut self) {
        let board = self.board();
        self.bench.faults = check::check(&self.bench.circuit, board, &self.facts.borrow().report);
    }

    pub fn disconnect_simulation(&mut self, cx: &mut Context<Self>) {
        if self.session.simulation().is_some() {
            self.disconnect(cx);
        }
    }

    pub fn circuit_problems(&self) -> Vec<Problem> {
        let Some(p) = &self.project else { return Vec::new() };
        let make = |part: u32, severity, message: &str, source| Problem {
            path: p.root.join(Circuit::FILE),
            line: 0,
            column: 0,
            severity,
            message: message.to_string().into(),
            source,
            part: Some(part),
        };
        let faults = self.bench.faults.iter().map(|f| make(f.part, f.severity, &f.message, "Circuit"));
        let files = self.bench.shelf.mistakes().into_iter().map(|(id, line, why)| Problem {
            path: p.root.join(own::path(&id)),
            line: line as u32,
            column: 0,
            severity: Severity::Error,
            message: why.into(),
            source: "Part",
            part: None,
        });
        let tests = self.trials.suite.as_ref().and_then(|s| s.as_ref().err()).map(|why| Problem {
            path: p.root.join(solder_core::trial::Suite::FILE),
            line: 0,
            column: 0,
            severity: Severity::Error,
            message: why.clone().into(),
            source: "Tests",
            part: None,
        });
        faults.chain(files).chain(tests).chain(self.bench.alerts.iter().map(|a| make(a.0, Severity::Error, &a.1, "Simulation"))).collect()
    }

    /// Takes over parts whose files have changed, also into a running simulation.
    pub fn sync_parts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let shelf = Shelf::of(&p.root);
        if shelf == self.bench.shelf {
            return;
        }
        let b = &mut self.bench;
        b.shelf = shelf;
        let before = b.circuit.clone();
        let lost = b.circuit.fit(&b.shelf);
        if lost > 0 {
            // They would be gone for good with the next save, so Undo has to bring them back.
            b.history.remember(before.clone());
        }
        // A drag would put the old parts back, and one that is being placed may be gone.
        b.drag = None;
        b.wiring = None;
        b.placing = b.placing.filter(|(k, _)| !matches!(k, Kind::Own(_)));
        if before != b.circuit {
            let selected = b.selected;
            self.select(selected, window, cx);
            self.circuit_edited(cx);
        }
        if lost > 0 {
            self.notify_error(format!("{lost} wires ended at legs that a part's file no longer has, so they are gone. Undo in the circuit brings them back once the legs are back."), window, cx);
        }
        self.schedule_analysis(window, cx);
        cx.notify();
    }

    /// Makes the file of a new part and opens it.
    pub fn new_part(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        match own::create(&root, own::EXAMPLE, "my-part") {
            Ok(id) => {
                self.sync_parts(window, cx);
                self.refresh_tree(cx);
                self.open_file(&root.join(own::path(&id)), None, window, cx);
            }
            Err(e) => self.notify_error(format!("Cannot make a new part: {e:#}"), window, cx),
        }
    }

    /// Writes a new block in Verilog or one of its relatives, and hangs it at the pointer.
    pub fn new_block(&mut self, language: solder_core::syntax::Language, line: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return Ok(()) };
        let id = solder_core::schematic::block::Block::read(line, language)?.create(&root.join(own::FOLDER), language)?;
        self.sync_parts(window, cx);
        self.refresh_tree(cx);
        if let Some(own) = self.bench.shelf.parts().into_iter().find(|o| o.id == id) {
            self.place(own.spec.kind, window, cx);
        }
        Ok(())
    }

    /// Puts a ready module into the project, and hangs it at the pointer.
    pub fn block_example(&mut self, example: &own::verilog::Example, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        match example.create(&root) {
            Ok(id) => {
                self.sync_parts(window, cx);
                self.refresh_tree(cx);
                if let Some(own) = self.bench.shelf.parts().into_iter().find(|o| o.id == id) {
                    self.place(own.spec.kind, window, cx);
                }
            }
            Err(e) => self.notify_error(e, window, cx),
        }
    }

    pub fn open_part_file(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.project.as_ref().map(|p| p.root.join(own::path(id))) else { return };
        // One that a state machine makes is changed there.
        let made_from = solder_core::disk::read_to_string(&path).ok().and_then(|t| solder_core::machine::files::source_of(&path, &t));
        self.open_file(&made_from.unwrap_or(path), None, window, cx);
    }

    pub fn open_circuit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.show_circuit, self.show_world) = (true, false);
        window.focus(&self.bench.focus, cx);
        cx.notify();
    }

    pub fn show_part(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.open_circuit(window, cx);
        self.select(Some(id), window, cx);
    }

    // ---- Edits ----

    /// Applies an undoable change and saves it.
    pub fn edit_circuit(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Circuit)) {
        let before = self.bench.circuit.clone();
        change(&mut self.bench.circuit);
        self.commit(before, window, cx);
    }

    /// Puts another circuit in place of this one, as a step that can be undone.
    pub fn replace_circuit(&mut self, with: Circuit, window: &mut Window, cx: &mut Context<Self>) {
        self.select(None, window, cx);
        self.bench.wiring = None;
        self.bench.drag = None;
        self.edit_circuit(window, cx, |c| *c = with);
    }

    fn commit(&mut self, before: Circuit, window: &mut Window, cx: &mut Context<Self>) {
        if before != self.bench.circuit {
            if self.overtaken("your last step was not saved. Undo brings your version back.", window, cx) {
                return;
            }
            self.bench.history.remember(before);
            self.circuit_edited(cx);
            self.save_circuit(window, cx);
        }
        cx.notify();
    }

    /// Takes over what another program just wrote, instead of writing over it.
    fn overtaken(&mut self, so: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.circuit_changed_on_disk() {
            return false;
        }
        self.adopt_circuit(window, cx);
        let why = if self.bench.unreadable.is_some() { "Another program just wrote a circuit.json that cannot be read.".into() } else { format!("Another program changed the circuit just now, so {so}") };
        self.notify_error(why, window, cx);
        true
    }

    fn step_history(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Its change is a step of its own now, and the next Undo takes that back.
        let so = if back { "nothing was undone yet. Undo again takes that change back." } else { "nothing was redone. Undo takes that change back." };
        if self.overtaken(so, window, cx) {
            return;
        }
        let b = &mut self.bench;
        if !b.history.step(back, &mut b.circuit) {
            return;
        }
        b.wiring = None;
        b.drag = None;
        // The board may have been switched since.
        let board = self.board();
        let b = &mut self.bench;
        b.circuit.fit(&b.shelf);
        b.circuit.prune(board);
        let selected = self.bench.selected.filter(|id| self.bench.circuit.part(*id).is_some());
        self.select(selected, window, cx);
        self.circuit_edited(cx);
        self.save_circuit(window, cx);
    }

    pub fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.step_history(true, window, cx);
    }
    pub fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.step_history(false, window, cx);
    }

    pub fn remove_selected(&mut self, _: &Remove, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.bench.selected else { return };
        if self.bench.circuit.part(id).is_some_and(|p| p.kind == Kind::Board) {
            return self.notify_error("The board stays on the bench. Change it with the board menu at the top.", window, cx);
        }
        self.select(None, window, cx);
        self.edit_circuit(window, cx, |c| c.remove(id));
    }

    pub fn rotate_selected(&mut self, _: &Rotate, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, turns)) = &mut self.bench.placing {
            *turns = (*turns + 1) % 4;
            return cx.notify();
        }
        let Some(id) = self.bench.selected else { return };
        self.edit_circuit(window, cx, |c| {
            if let Some(p) = c.part_mut(id).filter(|p| p.kind.columns().is_none()) {
                p.turns = (p.turns + 1) % 4;
            }
        });
    }

    pub fn cancel_tool(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.scope.probing) {
            return cx.notify();
        }
        let b = &mut self.bench;
        if b.placing.take().is_none() && b.wiring.take().is_none() {
            self.select(None, window, cx);
        }
        cx.notify();
    }

    pub fn place(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.bench.wiring = None;
        self.bench.placing = Some((kind, 0));
        window.focus(&self.bench.focus, cx);
        cx.notify();
    }

    pub fn select(&mut self, id: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.bench.selected = id;
        self.bench.inspector = None;
        cx.notify();
        let Some(part) = id.and_then(|id| self.bench.circuit.part(id)).cloned() else { return };
        let mut inspector = Inspector { part: part.id, input: None, sliders: Vec::new(), fields: Vec::new(), wrong: Default::default(), invalid: false, _changes: Vec::new() };
        for (ix, (v, now)) in part.dials().into_iter().enumerate() {
            let id = part.id;
            if solder_core::motor::is_dc(part.kind) || matches!(part.kind, Kind::Generator | Kind::Battery) {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(format_value((now * 1000.).round() / 1000.)));
                inspector._changes.push(cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                    let InputEvent::Change = event else { return };
                    let value = parse_value(&input.read(cx).value()).filter(|x| (v.min..=v.max).contains(x));
                    if let Some(i) = &mut this.bench.inspector {
                        if value.is_some() { i.wrong.remove(&ix) } else { i.wrong.insert(ix) };
                    }
                    if let Some(x) = value {
                        this.edit_circuit(window, cx, |c| {
                            if let Some(p) = c.part_mut(id) {
                                p.set_dial(ix, x);
                            }
                        });
                    }
                    cx.notify();
                }));
                inspector.fields.push(input);
                continue;
            }
            let slider = cx.new(|_| {
                SliderState::new().min(v.min as f32).max(v.max as f32).step(v.step() as f32).default_value(now as f32)
            });
            inspector._changes.push(cx.subscribe_in(&slider, window, move |this, _, event: &SliderEvent, window, cx| {
                let (SliderEvent::Change(x) | SliderEvent::Release(x)) = event;
                let SliderValue::Single(x) = *x else { return };
                // Turning a knob is not an edit worth undoing, so it only saves.
                if let Some(p) = this.bench.circuit.part_mut(id) {
                    p.set_dial(ix, x as f64);
                }
                this.circuit_edited(cx);
                if matches!(event, SliderEvent::Release(_)) && !this.overtaken("the new value was not saved. Undo brings your version back.", window, cx) {
                    this.save_circuit(window, cx);
                }
                cx.notify();
            }));
            inspector.sliders.push(slider);
        }
        if let Some(v) = part.kind.spec().value {
            let id = part.id;
            if !v.live {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(format_value(part.value)));
                inspector._changes.push(cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                    let InputEvent::Change = event else { return };
                    let value = parse_value(&input.read(cx).value()).filter(|x| (v.min..=v.max).contains(x));
                    if let Some(i) = &mut this.bench.inspector {
                        i.invalid = value.is_none();
                    }
                    if let Some(x) = value {
                        this.edit_circuit(window, cx, |c| {
                            if let Some(p) = c.part_mut(id) {
                                p.value = x;
                            }
                        });
                    }
                    cx.notify();
                }));
                inspector.input = Some(input);
            }
        }
        self.bench.inspector = Some(inspector);
    }

    // ---- Mouse ----

    pub fn bench_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.bench.focus, cx);
        let at = self.bench.to_grid(e.position);
        let board = self.board();
        let pan = Drag::Pan { mouse: e.position, pan: self.bench.pan };
        self.bench.mouse = Some(at);
        if e.button == MouseButton::Middle {
            self.bench.drag = Some(pan);
            return;
        }
        if e.button == MouseButton::Right {
            return self.cancel_tool(&Cancel, window, cx);
        }
        if self.scope.probing {
            match self.bench.probe_near(at, board) {
                Some(end) => return self.toggle_probe(Probe::Volts(end), window, cx),
                None => self.bench.drag = Some(pan),
            }
            return;
        }
        if let Some((kind, turns)) = self.bench.placing.take() {
            let mut id = 0;
            self.edit_circuit(window, cx, |c| {
                id = c.add(kind, at.0.round() as i32, at.1.round() as i32);
                c.part_mut(id).unwrap().turns = turns;
            });
            return self.select(Some(id), window, cx);
        }
        if let Some(end) = self.bench.end_near(at, board) {
            match self.bench.wiring.take() {
                Some(from) if from != end => self.finish_wire(from, end, window, cx),
                Some(_) => {}
                None => self.bench.wiring = Some(end),
            }
            return cx.notify();
        }
        if self.bench.wiring.take().is_some() {
            return cx.notify();
        }
        let part = self.bench.part_near(at, board);
        let kind = part.and_then(|id| self.bench.circuit.part(id)).map(|p| p.kind);
        let covered = kind.is_some_and(|k| k != Kind::Board && k.columns().is_none());
        if !covered && let Some(wire) = self.bench.wire_near(at, board) {
            return self.select(Some(wire), window, cx);
        }
        let Some(id) = part else {
            self.bench.drag = Some(pan);
            return self.select(None, window, cx);
        };
        if kind == Some(Kind::Button) && self.session.simulation().is_some() {
            self.bench.drag = Some(Drag::Press(id));
            return self.press(id, true, cx);
        }
        self.select(Some(id), window, cx);
        let parts = self.bench.circuit.carried(id, board);
        let parts = parts.into_iter().filter_map(|i| self.bench.circuit.part(i).map(|p| (i, p.x, p.y))).collect();
        self.bench.drag = Some(Drag::Move { from: at, parts, before: self.bench.circuit.clone() });
    }

    pub fn bench_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.bench.to_grid(e.position);
        let b = &mut self.bench;
        b.mouse = Some(at);
        match &b.drag {
            Some(Drag::Pan { mouse, pan }) => {
                b.pan = point(pan.x + f32::from(e.position.x - mouse.x), pan.y + f32::from(e.position.y - mouse.y));
            }
            Some(Drag::Move { from, parts, .. }) => {
                let (dx, dy) = ((at.0 - from.0).round() as i32, (at.1 - from.1).round() as i32);
                for (id, x, y) in parts {
                    if let Some(p) = b.circuit.part_mut(*id) {
                        (p.x, p.y) = (x + dx, y + dy);
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn bench_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.bench.drag.take() {
            Some(Drag::Move { before, .. }) => return self.commit(before, window, cx),
            Some(Drag::Press(id)) => return self.press(id, false, cx),
            _ => {}
        }
        // Dragging from one hole to another draws a wire. A plain click leaves it pending.
        let board = self.board();
        if let Some(from) = self.bench.wiring
            && e.button == MouseButton::Left
            && let Some(end) = self.bench.end_near(self.bench.to_grid(e.position), board)
            && end != from
        {
            self.bench.wiring = None;
            self.finish_wire(from, end, window, cx);
        }
    }

    fn finish_wire(&mut self, from: End, to: End, window: &mut Window, cx: &mut Context<Self>) {
        let color = edit::wire_color(&self.bench.circuit, from, to, self.board());
        self.edit_circuit(window, cx, |c| {
            c.connect(from, to, color);
        });
    }

    fn press(&mut self, id: u32, down: bool, cx: &mut Context<Self>) {
        if down {
            self.bench.pressed.insert(id);
        } else {
            self.bench.pressed.remove(&id);
        }
        if let Some(s) = self.session.simulation() {
            s.set_pressed(self.bench.pressed.clone());
        }
        cx.notify();
    }

    pub fn bench_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = f32::from(e.delta.pixel_delta(px(40.)).y);
        self.zoom_at(e.position, 1.0015f32.powf(delta), cx);
    }

    pub fn zoom_at(&mut self, at: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let b = &mut self.bench;
        let grid = b.to_grid(at);
        b.zoom = (b.zoom * factor).clamp(4., 60.);
        let local = at - b.bounds.get().origin;
        b.pan = point(f32::from(local.x) - grid.0 * b.zoom, f32::from(local.y) - grid.1 * b.zoom);
        cx.notify();
    }

    pub fn fit_circuit(&mut self, cx: &mut Context<Self>) {
        let size = self.bench.bounds.get().size;
        let board = self.board();
        let b = &mut self.bench;
        let all = b.circuit.parts.iter().map(|p| p.bounds(board)).reduce(|a, b| {
            (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
        });
        let Some((l, t, r, bottom)) = all else { return };
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        if w < 10. || h < 10. {
            return;
        }
        b.zoom = ((w - 60.) / (r - l)).min((h - 90.) / (bottom - t)).clamp(4., 26.);
        b.pan = point((w - (l + r) * b.zoom) / 2., (h - (t + bottom) * b.zoom) / 2.);
        b.fit.set(false);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wires_start_and_end_at_their_holes() {
        let c = wire_curve((1., 2.), (9., 4.));
        assert_eq!((bezier(&c, 0.), bezier(&c, 1.)), ((1., 2.), (9., 4.)));
    }
}
