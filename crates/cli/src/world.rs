//! The robot's world in the terminal: a plan and a 3D view to build in and to watch
//! the simulated robot drive, and the same world in words for scripts.

use crate::app::{App, Connection, Prompt, Tone, View};
use crate::canvas::queue;
use crate::view::{self, DIM, SILK, YELLOW};
use anyhow::{Result, bail};
use solder_core::agent::label;
use solder_core::circuit::Circuit;
use solder_core::project::Project;
use solder_core::sim::Simulation;
use solder_core::world::check::check;
use solder_core::world::draw::{Camera, DARK, Mesh};
use solder_core::world::edit::{Editor, Item, choices, fields, pick, robot, set};
use solder_core::world::place::Placed;
use solder_core::world::scene::{Scene, Shape};
use solder_core::world::story::{describe, name};
use std::sync::Arc;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetHandle, WidgetInput};
use termite::{Color, KeySymbol, Modifiers, PointerButton, PointerKind, Rect, Session, Size};

/// Corners of the robot's way that are kept.
const TRAIL: usize = 2000;
const NONE: &str = "This project has no world yet. n makes one, with the robot of your circuit in it. b builds a robot: you choose, it is wired for you.";
pub const HELP: [&str; 19] = [
    "arrows      move what is chosen by 1 cm (Shift: 10 cm), or look around",
    "Tab [ ]     choose the next or the last thing",
    ", .         turn what is chosen by 15°",
    "e           set a number of what is chosen, such as length 300",
    "o           put a sensor on the next servo, or back on the body",
    "b           robot builder: wheels, motors and sensors",
    "a           add: w wall, b box, p post, l line, r ramp, i lamp",
    "c           copy what is chosen",
    "d Del       take it away",
    "u U         undo, redo",
    "v           plan or 3D",
    "+ -         nearer, farther",
    "0           the whole room",
    "f           follow the robot",
    "s           put the running robot back to its start",
    "L           load world.json again, without your changes",
    "mouse       click to choose, drag to move; drag the floor to look around",
    "Ctrl+S      save",
    "Esc         nothing chosen",
];

/// What the arrows and the mouse work on. The rest is in the core.
pub struct Arena {
    pub editor: Option<Editor>,
    saved: Option<Scene>,
    on_disk: Option<String>,
    /// A version by another program that the user was told about.
    theirs: Option<Option<String>>,
    /// Why world.json cannot be read. Such a file is never written.
    unreadable: Option<String>,
    pub plan: bool,
    follow: bool,
    /// For the view and for the plan. Without one, the whole room is shown.
    cameras: [Option<Camera>; 2],
    pub trail: Vec<(f64, f64)>,
    adding: bool,
    help: bool,
    /// Where the pointer was, and whether it moves the chosen thing.
    drag: Option<((f64, f64), bool)>,
    pub view: WidgetHandle<Stage>,
}

impl Default for Arena {
    fn default() -> Self {
        Self {
            editor: None, saved: None, on_disk: None, theirs: None, unreadable: None, plan: false, follow: false, cameras: [None; 2],
            trail: Vec::new(), adding: false, help: false, drag: None, view: WidgetHandle::new(Stage::default()),
        }
    }
}

/// The scene of a project with a place for each motor and sensor of its circuit.
pub fn of(project: &Project, circuit: &Circuit) -> Result<Option<Scene>> {
    let Some(read) = Scene::load(&project.root) else { return Ok(None) };
    let mut scene = read.map_err(anyhow::Error::msg)?;
    scene.drop_missing(circuit);
    scene.adopt(circuit);
    Ok(Some(scene))
}

/// Puts a simulation into the project's world, if there is one.
pub fn enter(simulation: &Simulation, scene: &Option<Scene>) {
    if scene.is_some() {
        simulation.set_scene(scene.clone());
    }
}

fn part(circuit: &Circuit, id: u32) -> String {
    circuit.part(id).map_or_else(|| format!("part {id}"), label)
}

/// `solder-cli world`: the world in words.
pub fn run(project: &Project, new: bool) -> Result<bool> {
    let circuit = Circuit::load(&project.root, project.board)?;
    if new {
        if Scene::load(&project.root).is_some() {
            bail!("this project has a world already, in {}", Scene::FILE);
        }
        Scene::of(&circuit).save(&project.root)?;
        println!("Made {}. solder-cli {} shows it: Alt+W. solder-cli simulate drives in it.", Scene::FILE, project.root.display());
    }
    let Some(scene) = of(project, &circuit)? else {
        println!("This project has no world. solder-cli world --new makes one.");
        return Ok(true);
    };
    println!("Millimetres and degrees; x to the right and y up on the plan, angles to the left from x.");
    describe(&scene, &circuit, &|id| part(&circuit, id)).iter().for_each(|l| println!("{l}"));
    let wrong = check(&scene, &circuit);
    wrong.iter().for_each(|w| println!("{w} [warning]"));
    Ok(wrong.is_empty())
}

fn items(s: &Scene) -> Vec<Item> {
    let robot = [Item::Robot].into_iter().chain(s.robot.wheels.iter().map(|w| Item::Wheel(w.part))).chain(s.robot.mounts.iter().map(|m| Item::Mount(m.part)));
    robot.chain(s.things.iter().map(|t| Item::Thing(t.id))).collect()
}

impl App {
    fn world_text(&self) -> Option<String> {
        std::fs::read_to_string(self.project.root.join(Scene::FILE)).ok()
    }

    pub fn world_dirty(&self) -> bool {
        self.arena.editor.as_ref().map(Editor::scene) != self.arena.saved.as_ref()
    }

    /// Reads world.json. Undo brings back what was on screen.
    pub fn load_world(&mut self) {
        self.arena.on_disk = self.world_text();
        self.arena.theirs = None;
        self.arena.unreadable = None;
        let read = self.arena.on_disk.as_deref().map(Scene::from_text).transpose();
        match read {
            Ok(None) => (self.arena.editor, self.arena.saved) = (None, None),
            Ok(Some(scene)) => {
                match &mut self.arena.editor {
                    Some(e) => e.replace(scene),
                    None => self.arena.editor = Some(Editor::new(scene)),
                }
                self.fit_world();
                // Places for new parts are no change of the user's.
                self.arena.saved = self.arena.editor.as_ref().map(|e| e.scene().clone());
            }
            Err(e) => {
                (self.arena.editor, self.arena.saved) = (None, None);
                self.say(e.clone(), Tone::Error);
                self.arena.unreadable = Some(e);
            }
        }
        self.world_edited();
    }

    /// Takes a newer world.json, unless there are changes here that it would replace.
    pub fn sync_world(&mut self) -> bool {
        let now = self.world_text();
        if now == self.arena.on_disk {
            return self.arena.theirs.take().is_some();
        }
        if !self.world_dirty() {
            self.load_world();
            if self.arena.unreadable.is_none() {
                self.say("world.json was changed by another program. This is the new version.", Tone::Hint);
            }
            return true;
        }
        if self.arena.theirs.as_ref() == Some(&now) {
            return false;
        }
        self.arena.theirs = Some(now);
        self.say("world.json was changed by another program. Ctrl+S in the world keeps yours, L there loads theirs.", Tone::Warning);
        true
    }

    pub fn save_world(&mut self) {
        let Some(scene) = self.arena.editor.as_ref().map(|e| e.scene().clone()) else {
            return self.say(self.arena.unreadable.clone().unwrap_or(NONE.into()), Tone::Hint);
        };
        let path = self.project.root.join(Scene::FILE);
        if self.world_text() != self.arena.on_disk && !self.confirmed_overwrite(&path) {
            self.ask_overwrite(path);
            return self.say("world.json was changed by another program. Ctrl+S again replaces it with yours, L loads theirs.", Tone::Warning);
        }
        self.clear_confirm();
        if let Err(e) = scene.save(&self.project.root) {
            return self.say(format!("Cannot save world.json: {e}"), Tone::Error);
        }
        self.arena.saved = Some(scene);
        self.arena.on_disk = self.world_text();
        self.arena.theirs = None;
        self.say("Saved world.json", Tone::Success);
    }

    /// New motors and sensors get a place, and gone ones leave theirs. Returns whether that changed anything.
    fn fit_world(&mut self) -> bool {
        match (&mut self.arena.editor, &self.circuit) {
            (Some(e), Some(c)) => e.follow(c),
            _ => false,
        }
    }

    pub fn world_follows_circuit(&mut self) {
        let clean = !self.world_dirty();
        if self.fit_world() {
            if clean {
                self.arena.saved = self.arena.editor.as_ref().map(|e| e.scene().clone());
            }
            self.world_edited();
        }
    }

    pub fn world_scene(&self) -> Option<Scene> {
        self.arena.editor.as_ref().map(|e| e.scene().clone())
    }

    fn world_edited(&mut self) {
        if let Some(Connection::Simulation(s)) = &self.link {
            s.set_scene(self.world_scene());
        }
    }

    pub fn toggle_world(&mut self, session: &mut Session) -> Result<()> {
        self.finish_move();
        self.prompt = None;
        self.view = if self.view == View::World { View::Code } else { View::World };
        self.show(session)?;
        self.focus_editor(session)
    }

    fn placed(&self) -> Option<&Arc<Placed>> {
        self.frame.as_ref().and_then(|f| f.place.as_ref())
    }

    /// Hears where the robot is now.
    pub fn robot_moved(&mut self) {
        let Some(at) = self.placed().map(|p| p.motion.robot.at) else { return };
        self.walk_trail(at.x, at.y);
        self.follow_robot(at.x, at.y);
    }

    /// The way the robot took until a moment of the simulation.
    pub fn recall_trail(&mut self, until: f64) {
        self.arena.trail.clear();
        let way = self.rewind.tape.trail(until);
        way.iter().for_each(|&(x, y)| self.walk_trail(x, y));
        if let Some(&(x, y)) = way.last() {
            self.follow_robot(x, y);
        }
    }

    fn walk_trail(&mut self, x: f64, y: f64) {
        let t = &mut self.arena.trail;
        match t.last().map(|l| (l.0 - x).hypot(l.1 - y)) {
            Some(d) if d < 0.004 => {}
            d => {
                // A robot that was put somewhere leaves no way between.
                if d.is_some_and(|d| d > 0.15) {
                    t.clear();
                }
                if t.len() >= TRAIL {
                    t.drain(..TRAIL / 4);
                }
                t.push((x, y));
            }
        }
    }

    fn follow_robot(&mut self, x: f64, y: f64) {
        if self.arena.follow && let Some(c) = &mut self.arena.cameras[usize::from(self.arena.plan)] {
            (c.target.x, c.target.y) = (x, y);
        }
    }

    pub fn forget_trail(&mut self) {
        self.arena.trail.clear();
    }

    /// The camera and the dots of the picture, for the size of the view when it was last drawn.
    fn sight(&self) -> Option<(Camera, (f64, f64))> {
        let size = self.arena.view.update(|v| v.size);
        let scene = self.arena.editor.as_ref()?.scene();
        let camera = self.arena.cameras[usize::from(self.arena.plan)];
        let whole = || (if self.arena.plan { Camera::plan(scene) } else { Camera::over(scene) }).fit(scene, size);
        Some((camera.unwrap_or_else(whole), size))
    }

    fn aim(&mut self, change: impl FnOnce(&mut Camera, (f64, f64))) {
        if let Some((mut c, size)) = self.sight() {
            change(&mut c, size);
            self.arena.cameras[usize::from(self.arena.plan)] = Some(c);
        }
    }

    /// Hands the view what it shows next.
    pub fn show_world(&self) {
        let a = &self.arena;
        let mut lines = Vec::new();
        let mut shown = None;
        if let (Some(e), Some(c)) = (&a.editor, &self.circuit) {
            let (scene, live) = (e.scene(), self.placed());
            let named = e.selected.map(|i| match i {
                Item::Thing(id) => scene.thing(id).map_or("", |t| t.shape.name()).to_string(),
                i => name(i, &|id| part(c, id)),
            });
            lines.push((match named {
                Some(n) => format!("{n}: {}", fields(scene, e.selected).iter().map(|f| format!("{} {}{}", f.key, solder_core::edit::format_value((f.value * 10.).round() / 10.), f.unit)).collect::<Vec<_>>().join("  ")),
                None => "Tab chooses something, a adds, ? shows all keys".into(),
            }, SILK));
            if let Some(p) = live {
                let m = &p.motion;
                let (speed, turning) = m.speed;
                let mut now = format!("x {:.0}  y {:.0} mm  {speed:.2} m/s  {:.0}°/s", m.robot.at.x * 1000., m.robot.at.y * 1000., turning.to_degrees());
                now += if m.touches { "  touches something" } else { "" };
                now += if m.slips.contains(&true) { "  slips" } else { "" };
                let says = scene.robot.mounts.iter().filter_map(|o| Some(format!("{}: {}", part(c, o.part), p.says(o.part, c.part(o.part)?.kind)?)));
                lines.push((says.fold(now, |all, s| all + "  " + &s), YELLOW));
            } else if let Some(w) = check(scene, c).first() {
                lines.push((w.clone(), YELLOW));
            }
            let mesh = Mesh::of(scene, c, live.map(|p| &**p), e.selected, &a.trail, &DARK);
            shown = Some((mesh, self.sight().map(|s| s.0), a.plan, scene.clone()));
        } else {
            lines.push((a.unreadable.clone().unwrap_or(NONE.into()), DIM));
        }
        if a.adding {
            lines[0] = ("Add: w wall  b box  p post  l line  r ramp  i lamp".into(), SILK);
        }
        let fixed = a.cameras[usize::from(a.plan)].is_some();
        a.view.update(|v| {
            v.shown = shown.map(|(mesh, camera, plan, scene)| Shown { mesh, camera: camera.filter(|_| fixed), plan, scene });
            v.lines = lines;
            v.help = a.help;
        });
    }

    pub fn world_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.arena.view.update(|v| std::mem::take(&mut v.inputs)) {
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.world_key(key, modifiers, session)?,
                WidgetInput::Pointer { column, row, kind, modifiers } => self.world_mouse(column, row, kind, modifiers),
                _ => {}
            }
        }
        Ok(())
    }

    /// Does something with the scene and tells a running simulation.
    fn edit_world<R>(&mut self, work: impl FnOnce(&mut Editor) -> R) -> Option<R> {
        let out = self.arena.editor.as_mut().map(work);
        self.world_edited();
        out
    }

    fn world_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        self.clear_confirm();
        self.status = None;
        let key = match key {
            KeySymbol::Character(c) if modifiers.shift => KeySymbol::Character(c.to_ascii_uppercase()),
            k => k,
        };
        let help = std::mem::take(&mut self.arena.help);
        if key == KeySymbol::Character('b') && !self.arena.adding {
            self.robot = None;
            return self.show_robot("", session);
        }
        if self.arena.editor.is_none() {
            match (key, &self.circuit) {
                (KeySymbol::Character('n'), Some(c)) if self.arena.unreadable.is_none() => {
                    self.arena.editor = Some(Editor::new(Scene::of(c)));
                    self.world_edited();
                    self.say("A new world. Ctrl+S saves it as world.json.", Tone::Success);
                }
                (KeySymbol::Character('L'), _) => self.load_world(),
                _ => {}
            }
            return Ok(());
        }
        if std::mem::take(&mut self.arena.adding) {
            let ix = match key { KeySymbol::Character(c) => "wbplri".find(c.to_ascii_lowercase()), _ => None };
            if let Some(ix) = ix {
                // In the middle of what is on screen.
                let at = self.sight().map_or([0., 0.], |(c, _)| [c.target.x * 1000., c.target.y * 1000.]);
                self.edit_world(|e| {
                    let f = &e.scene().floor;
                    let at = [at[0].clamp(0., f.width), at[1].clamp(0., f.depth)];
                    e.add(Shape::NEW[ix].1(), at, 0.)
                });
                self.say(format!("Added a {}. The arrows move it, e sets its size.", Shape::NEW[ix].0.to_lowercase()), Tone::Plain);
            }
            return Ok(());
        }
        let far = if modifiers.shift { 100. } else { 10. };
        let chosen = self.arena.editor.as_ref().and_then(|e| e.selected);
        match key {
            KeySymbol::Left | KeySymbol::Right | KeySymbol::Up | KeySymbol::Down => {
                let (x, y) = match key { KeySymbol::Left => (-1., 0.), KeySymbol::Right => (1., 0.), KeySymbol::Up => (0., 1.), _ => (0., -1.) };
                if chosen.is_some() {
                    self.edit_world(|e| e.move_by("keys", [x * far, y * far]));
                } else if self.arena.plan {
                    self.aim(|c, size| c.pan((size.0 / 2., size.1 / 2.), (size.0 / 2. - x * size.0 / 10., size.1 / 2. + y * size.1 / 10.), size));
                } else {
                    self.aim(|c, _| c.orbit(x * 0.15, y * 0.1));
                }
            }
            KeySymbol::Tab | KeySymbol::Character('[' | ']') => {
                let back = modifiers.shift || matches!(key, KeySymbol::Character('['));
                if let Some(e) = &mut self.arena.editor {
                    let all = items(e.scene());
                    let now = chosen.and_then(|c| all.iter().position(|i| *i == c));
                    let n = all.len();
                    let next = match now { Some(i) if back => (i + n - 1) % n, Some(i) => (i + 1) % n, None if back => n - 1, None => 0 };
                    e.select(Some(all[next]));
                }
            }
            KeySymbol::Character(c @ (',' | '.')) => {
                if self.edit_world(|e| e.turn_by("turn", if c == ',' { 15. } else { -15. })) != Some(true) {
                    self.say("Choose something with a direction first: Tab.", Tone::Hint);
                }
            }
            KeySymbol::Character('o') => self.reseat(),
            KeySymbol::Character('e') => return self.ask(Prompt::World, session),
            KeySymbol::Character('a') => self.arena.adding = true,
            KeySymbol::Character('c') => {
                if self.edit_world(Editor::duplicate) != Some(true) {
                    self.say("Choose a wall, a line or another thing first: Tab.", Tone::Hint);
                }
            }
            KeySymbol::Character('d') | KeySymbol::Delete | KeySymbol::Backspace => {
                if self.edit_world(Editor::remove) != Some(true) {
                    self.say("Motors and sensors leave the robot with their part of the circuit: F2.", Tone::Hint);
                }
            }
            KeySymbol::Character('z' | 'y' | 'Z') if modifiers.control => self.world_history(!modifiers.shift && key == KeySymbol::Character('z')),
            KeySymbol::Character('u') => self.world_history(true),
            KeySymbol::Character('U') => self.world_history(false),
            KeySymbol::Character('v') => self.arena.plan ^= true,
            KeySymbol::Character('+' | '=') => self.aim(|c, s| c.zoom(1.25, (s.0 / 2., s.1 / 2.), s)),
            KeySymbol::Character('-' | '_') => self.aim(|c, s| c.zoom(0.8, (s.0 / 2., s.1 / 2.), s)),
            KeySymbol::Character('0') => self.arena.cameras[usize::from(self.arena.plan)] = None,
            KeySymbol::Character('f') => {
                self.arena.follow ^= true;
                let place = self.arena.editor.as_ref().map(|e| robot(e.scene(), self.placed().map(|p| &**p)).at);
                if self.arena.follow && let Some(at) = place {
                    self.aim(|c, _| (c.target.x, c.target.y) = (at.x, at.y));
                }
                self.say(if self.arena.follow { "The view follows the robot." } else { "The view stays where it is." }, Tone::Plain);
            }
            KeySymbol::Character('s') => match (&self.link, self.arena.editor.as_ref().map(|e| e.scene().robot.clone())) {
                (Some(Connection::Simulation(s)), Some(r)) => {
                    s.put_robot(r.at[0] / 1000., r.at[1] / 1000., r.heading.to_radians());
                    self.arena.trail.clear();
                }
                _ => self.say("F5 starts the simulation, and the robot at its start.", Tone::Hint),
            },
            KeySymbol::Character('L') => self.load_world(),
            KeySymbol::Character('?') => self.arena.help = !help,
            KeySymbol::Escape => if let Some(e) = &mut self.arena.editor {
                e.select(None);
            },
            _ => {}
        }
        Ok(())
    }

    /// The chosen sensor goes from the body to one servo after the other, and back.
    fn reseat(&mut self) {
        let (Some(e), Some(c)) = (&mut self.arena.editor, &self.circuit) else { return };
        let servos = e.scene().servos(c);
        let Some(Item::Mount(part)) = e.selected.filter(|i| !matches!(i, Item::Mount(p) if servos.contains(p))) else {
            return self.say("Choose a sensor first: Tab.", Tone::Hint);
        };
        if servos.is_empty() {
            return self.say("The circuit has no servo to sit on.", Tone::Hint);
        }
        let now = e.scene().robot.mounts.iter().find(|m| m.part == part).and_then(|m| m.on);
        let next = match now { None => servos.first(), Some(s) => servos.iter().position(|o| *o == s).and_then(|i| servos.get(i + 1)) }.copied();
        e.change("", |s| s.seat(part, next));
        self.world_edited();
        self.say(if next.is_some() { "It sits on a servo now and turns with it." } else { "It sits on the body now." }, Tone::Plain);
    }

    fn world_history(&mut self, back: bool) {
        if self.edit_world(|e| if back { e.undo() } else { e.redo() }) != Some(true) {
            self.say(if back { "Nothing to undo." } else { "Nothing to redo." }, Tone::Hint);
        }
        self.fit_world();
    }

    fn world_mouse(&mut self, column: u16, row: u16, kind: PointerKind, modifiers: Modifiers) {
        let Some((camera, size)) = self.sight() else { return };
        // The middle of the cell, which is two dots high.
        let at = (column as f64 + 0.5, row as f64 * 2. + 1.);
        match kind {
            PointerKind::Wheel { y, .. } => self.aim(|c, s| c.zoom(0.85f64.powi(y.into()), at, s)),
            PointerKind::Down(PointerButton::Left) => {
                let live = self.placed().cloned();
                let Some(e) = &mut self.arena.editor else { return };
                let item = pick(e.scene(), live.as_deref(), &camera, at, size, 1.5, e.selected);
                e.select(item);
                self.arena.drag = Some((at, item.is_some()));
            }
            PointerKind::Drag(PointerButton::Left) => {
                let Some((from, holds)) = self.arena.drag.replace((at, self.arena.drag.is_some_and(|d| d.1))) else { return };
                if !holds {
                    let plan = self.arena.plan || modifiers.shift;
                    self.aim(|c, s| if plan { c.pan(from, at, s) } else { c.orbit((from.0 - at.0) * 0.03, (at.1 - from.1) * 0.02) });
                } else if let (Some(a), Some(b)) = (camera.floor(from.0, from.1, size), camera.floor(at.0, at.1, size)) {
                    let by = [(b.0 - a.0) * 1000., (b.1 - a.1) * 1000.].map(f64::round);
                    self.edit_world(|e| e.move_by("drag", by));
                }
            }
            PointerKind::Up(_) => {
                self.arena.drag = None;
                if let Some(e) = &mut self.arena.editor {
                    e.rest();
                }
            }
            _ => {}
        }
    }

    /// Takes "length 300" or "length=300 width=20". Returns false when it cannot be used, so it is asked again.
    pub fn set_in_world(&mut self, text: &str) -> bool {
        let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || matches!(c, '=' | ',')).filter(|w| !w.is_empty()).collect();
        let Some(e) = &mut self.arena.editor else { return true };
        let item = e.selected;
        let mut scene = e.scene().clone();
        let mut done = if words.len() % 2 == 1 { Err("Type a name and a number, such as length 300.".to_string()) } else { Ok(()) };
        for pair in words.chunks_exact(2) {
            done = done.and_then(|_| {
                let value: f64 = pair[1].parse().map_err(|_| format!("{} is no number.", pair[1]))?;
                set(&mut scene, item, pair[0], value)
            });
        }
        if let Err(why) = done {
            self.say(why, Tone::Error);
            return false;
        }
        e.change("", |s| *s = scene);
        self.world_edited();
        true
    }

    pub fn world_question(&self) -> Option<(String, String)> {
        let e = self.arena.editor.as_ref()?;
        let mut keys: Vec<&str> = fields(e.scene(), e.selected).iter().map(|f| f.key).collect();
        keys.extend(choices(e.scene(), e.selected).iter().map(|c| c.key));
        Some((if e.selected.is_some() { " Set: " } else { " Set for the floor: " }.into(), format!("a name and a number: {}", keys.join(", "))))
    }

    pub fn world_hints(&self) -> Vec<(&'static str, &'static str)> {
        let Some(e) = &self.arena.editor else { return vec![("n", "New world"), ("b", "Robot"), ("Alt+W", "Back"), ("F2", "Code")] };
        if self.arena.adding {
            return vec![("w b p l r i", "What to add"), ("Esc", "Stop")];
        }
        let mut keys = vec![("?", "Keys"), ("Tab", "Choose"), ("a", "Add"), ("b", "Robot")];
        keys.extend(if e.selected.is_some() { [("↑↓←→", "Move"), (", .", "Turn"), ("e", "Set")] } else { [("↑↓←→", "Look"), ("+ -", "Zoom"), ("f", "Follow")] });
        keys.push(("v", if self.arena.plan { "3D" } else { "Plan" }));
        keys.extend(view::simulate(self).map(|what| ("F5", what)));
        keys.extend([("^S", "Save"), ("Alt+W", "Back")]);
        keys
    }
}

struct Shown {
    mesh: Mesh,
    /// Without one, the whole room is shown.
    camera: Option<Camera>,
    plan: bool,
    scene: Scene,
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
pub struct Stage {
    shown: Option<Shown>,
    lines: Vec<(String, Color)>,
    help: bool,
    /// In dots: one cell is one dot wide and two high.
    size: (f64, f64),
    drawn: std::cell::Cell<(u16, u16)>,
    inputs: Vec<WidgetInput>,
}

impl Default for Stage {
    fn default() -> Self {
        Self { shown: None, lines: Vec::new(), help: false, size: (80., 40.), drawn: Default::default(), inputs: Vec::new() }
    }
}

impl CustomWidget for Stage {
    fn type_name(&self) -> &str {
        "world"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _: &RenderContext<'_>) {
        let (wide, high) = (area.width as usize, area.height as usize);
        if wide < 4 || high < 2 {
            return;
        }
        if self.help {
            for (row, line) in HELP.iter().take(high).enumerate() {
                buf.set_stringn(area.x + 1, area.y + row as i32, line, wide - 1, CellStyle::new().fg(SILK));
            }
            return;
        }
        let rows = high - self.lines.len().min(high - 1);
        self.drawn.set((area.width, rows as u16));
        if let Some(s) = &self.shown {
            let size = (wide as f64, rows as f64 * 2.);
            let camera = s.camera.unwrap_or_else(|| (if s.plan { Camera::plan(&s.scene) } else { Camera::over(&s.scene) }).fit(&s.scene, size));
            let dots = s.mesh.picture(&camera, &DARK, (wide, rows * 2), 3);
            let at = |x: usize, y: usize| {
                let i = (y * wide + x) * 4;
                Color::Rgb(dots[i], dots[i + 1], dots[i + 2])
            };
            for (y, x) in (0..rows).flat_map(|y| (0..wide).map(move |x| (y, x))) {
                buf.set_stringn(area.x + x as i32, area.y + y as i32, "▀", 1, CellStyle::new().fg(at(x, y * 2)).bg(at(x, y * 2 + 1)));
            }
        }
        for (i, (line, color)) in self.lines.iter().enumerate().take(high - 1) {
            let row = if self.shown.is_some() { rows + i } else { i };
            buf.set_stringn(area.x + 1, area.y + row as i32, line, wide - 1, CellStyle::new().fg(*color));
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(8, 2), Size::new(300, 200))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        // What was on screen is what the user points at.
        let (w, h) = self.drawn.get();
        if w > 0 {
            self.size = (w as f64, h as f64 * 2.);
        }
        queue(&mut self.inputs, event, true, context)
    }

    fn accessibility(&self) -> Accessibility {
        Accessibility::default().label("The robot's world").value(self.lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join("\n"))
    }
}
