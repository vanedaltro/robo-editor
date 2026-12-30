//! The editor for state machines: one entity for each open `.fsm` file. What is changed and
//! where things are is in `solder_core::machine`, and the drawing in `view/machine`.

use crate::bench;
use crate::schematic::camera::Camera;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PinchEvent, Pixels, ScrollDelta, ScrollEvent, Subscription, Window, actions,
};
use gpui_component::input::{EditorState, InputEvent, InputState, TabSize};
use solder_core::clock::Instant;
use solder_core::machine::check::{self, Finding};
use solder_core::machine::draw::{self, Item, Point};
use solder_core::machine::edit::Editor;
use solder_core::machine::write::{Clock, write};
use solder_core::machine::{ANY, Language, Machine, Style, tidy_name};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

actions!(machine, [SelectAll, Fit, LeaveField]);

/// The camera counts in units of the schematic's grid.
pub const UNIT: f32 = 20.;
/// Boxes stay on this grid.
const GRID: i32 = 10;
/// How long a change of the state is lit.
pub const FLASH: Duration = Duration::from_millis(700);

pub struct Changed;

/// What the mouse is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    Pan((f32, f32)),
    /// Where the last whole step of the grid was.
    Move(Point),
    Bend(usize),
    /// From a state or the sign for all of them, to where the pointer is.
    Connect(String, Point),
}

/// What a field of the form is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Name,
    Enter,
    During,
    Exit,
    Note,
    When,
    After,
    Action,
    Includes,
    Inputs,
    Outputs,
    Clock,
    Variables,
    Begin,
    NewEvent,
}

#[derive(Clone)]
pub enum Box_ {
    Line(Entity<InputState>),
    Code(Entity<EditorState>),
}

pub struct Mach {
    pub ed: Editor,
    pub camera: Camera,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub focus: FocusHandle,
    pub drag: Option<Drag>,
    pub hover: Option<Item>,
    /// The next press on a state starts a transition.
    pub connecting: bool,
    pub findings: Vec<Finding>,
    /// Why a name was refused, while it stands in its field.
    pub refused: Option<String>,
    /// What the fields show. `None` is the machine itself.
    pub form: Option<Item>,
    pub fields: Vec<(Field, Box_, Subscription)>,
    /// The code that is written, and whether it is the header that is shown.
    pub code: Entity<EditorState>,
    pub header: bool,
    /// The language that the editors are for.
    colours: Language,
    clock: Clock,
    file: String,
    refit: Cell<bool>,
    glided: Option<Instant>,
    /// When Enter ended typing in a field. The same key arrives at the drawing a moment later.
    entered: Option<Instant>,
    /// The state of the program that runs, the one before, and since when.
    pub live: Option<(usize, Option<usize>, Instant)>,
}

impl EventEmitter<Changed> for Mach {}

/// An editor for code in the language of a machine.
fn code_editor(language: Language, window: &mut Window, cx: &mut Context<EditorState>) -> EditorState {
    let e = EditorState::new(window, cx);
    if language != Language::SystemVerilog {
        return e.language("cpp");
    }
    let mut e = e.language("systemverilog");
    e.set_highlighter_factory(crate::colours::factory(), cx);
    e
}

/// The pins or files in a line with commas.
fn listed(text: &str) -> Vec<String> {
    text.split(',').map(|i| i.trim().to_string()).filter(|i| !i.is_empty()).collect()
}

pub fn bind_keys(modifier: &str, cx: &mut App) {
    const STAGE: Option<&str> = Some("Machine");
    const FORM: Option<&str> = Some("MachineForm > Input");
    let with = |key: &str| -> &'static str { format!("{modifier}-{key}").leak() };
    cx.bind_keys([
        KeyBinding::new(with("a"), SelectAll, STAGE),
        KeyBinding::new(with("0"), Fit, STAGE),
        KeyBinding::new("escape", LeaveField, FORM),
        // What is typed in a field is a step of the machine.
        KeyBinding::new(with("z"), bench::Undo, FORM),
        KeyBinding::new(with("shift-z"), bench::Redo, FORM),
    ]);
}

impl Mach {
    /// `file` is the name of the machine's file.
    pub fn new(machine: Machine, file: String, clock: Clock, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // An editor colours what it has when it is first drawn, so it begins with the code.
        let text = write(&machine, &file, clock, false).source.1;
        let language = machine.language;
        let code = cx.new(|cx| code_editor(language, window, cx).line_number(true).soft_wrap(false).default_value(text));
        let mut this = Self {
            ed: Editor::new(machine),
            camera: Camera::default(),
            bounds: Rc::default(),
            focus: cx.focus_handle(),
            drag: None,
            hover: None,
            connecting: false,
            findings: Vec::new(),
            refused: None,
            form: None,
            fields: Vec::new(),
            code,
            header: false,
            colours: language,
            clock,
            file,
            refit: Cell::new(true),
            glided: None,
            entered: None,
            live: None,
        };
        this.build_form(window, cx);
        this.look(window, cx);
        this
    }

    pub fn text(&self) -> String {
        self.ed.machine().to_text()
    }

    pub fn replace(&mut self, machine: Machine, window: &mut Window, cx: &mut Context<Self>) {
        self.ed.replace(machine);
        self.after(window, cx);
    }

    // ---- After a change ----

    /// Works out what follows from the machine: findings and code.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.findings = check::check(self.ed.machine());
        let made = write(self.ed.machine(), &self.file, self.clock, false);
        let text = if self.header && !made.header.0.is_empty() { made.header.1 } else { made.source.1 };
        crate::workspace::put_text(&self.code, &text, window, cx);
    }

    /// The machine changed other than through a field, so those are filled again.
    fn after(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Undo can bring the other language back.
        if self.colours != self.ed.machine().language {
            self.recolour(window, cx);
        }
        self.build_form(window, cx);
        self.look(window, cx);
        cx.emit(Changed);
        cx.notify();
    }

    pub fn show_header(&mut self, header: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.header = header;
        self.look(window, cx);
        cx.notify();
    }

    pub fn undo(&mut self, _: &bench::Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.ed.undo() {
            self.stepped(window, cx);
        }
    }

    pub fn redo(&mut self, _: &bench::Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.ed.redo() {
            self.stepped(window, cx);
        }
    }

    fn stepped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.form.clone();
        self.after(window, cx);
        if self.form != form {
            // The field that had the keys is gone.
            window.focus(&self.focus, cx);
        }
    }

    /// Changes the machine from a button.
    pub fn act<R>(&mut self, window: &mut Window, cx: &mut Context<Self>, work: impl FnOnce(&mut Editor) -> R) {
        work(&mut self.ed);
        self.after(window, cx);
    }

    pub fn select(&mut self, item: Option<Item>, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.ed.select(item, more);
        self.build_form(window, cx);
        cx.notify();
    }

    // ---- The form ----

    fn wanted(&self) -> Vec<(Field, bool, &'static str, String)> {
        let m = self.ed.machine();
        let chip = m.language == Language::SystemVerilog;
        let or = |code: &'static str, module: &'static str| if chip { module } else { code };
        match &self.form {
            Some(Item::State(name)) => m.state(name).map(|s| vec![
                (Field::Name, false, "Opening", s.name.clone()),
                (Field::During, true, or("blink();", "led = 1;"), s.during.clone()),
                (Field::Enter, true, or("digitalWrite(LED, HIGH);", "count <= count + 1;"), s.enter.clone()),
                (Field::Exit, true, or("digitalWrite(LED, LOW);", "count <= 0;"), s.exit.clone()),
                (Field::Note, false, "For people who read this", s.note.clone()),
            ]).unwrap_or_default(),
            Some(Item::Transition(ix)) => m.transitions.get(*ix).map(|t| vec![
                (Field::When, false, or("digitalRead(4) == LOW", "enable && level > 3"), t.when.clone()),
                (Field::After, false, "1000", t.after.clone()),
                (Field::Action, true, or("count++;", "pulse = 1;"), t.action.clone()),
                (Field::Note, false, "For people who read this", t.note.clone()),
            ]).unwrap_or_default(),
            Some(Item::Any) => Vec::new(),
            None if chip => vec![
                (Field::Name, false, "Door", m.name.clone()),
                (Field::Note, false, "What it is for", m.note.clone()),
                (Field::NewEvent, false, "Add an event, such as Button", String::new()),
                (Field::Inputs, false, "enable, level[7:0]", m.inputs.join(", ")),
                (Field::Outputs, false, "led, motor[1:0] = 0", m.outputs.join(", ")),
                (Field::Clock, false, "1000", m.clock.to_string()),
                (Field::Variables, true, "logic [7:0] count = 0;", m.variables.clone()),
                (Field::Begin, true, "count <= 0;", m.begin.clone()),
            ],
            None => vec![
                (Field::Name, false, "Door", m.name.clone()),
                (Field::NewEvent, false, "Add an event, such as Button", String::new()),
                (Field::Includes, false, "motor.h, <Wire.h>", m.includes.join(", ")),
                (Field::Variables, true, "int tries = 0;", m.variables.clone()),
                (Field::Begin, true, "pinMode(4, INPUT_PULLUP);", m.begin.clone()),
            ],
        }
    }

    /// Makes the fields for what is selected, or fills those that are there.
    fn build_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.ed.single().cloned();
        let same = form == self.form && !self.fields.is_empty();
        self.form = form;
        self.refused = None;
        let wanted = self.wanted();
        if same {
            for (field, _, _, text) in wanted {
                match self.field(field) {
                    Some(Box_::Line(i)) if i.read(cx).value().as_ref() != text => i.update(cx, |i, cx| i.set_value(text, window, cx)),
                    Some(Box_::Code(e)) if e.read(cx).value().as_ref() != text => crate::workspace::put_text(&e, &text, window, cx),
                    _ => {}
                }
            }
            return;
        }
        let language = self.ed.machine().language;
        self.fields = wanted.into_iter().map(|(field, code, hint, text)| {
            if code {
                let e = cx.new(|cx| code_editor(language, window, cx).line_number(false).soft_wrap(true)
                    .tab_size(TabSize { tab_size: 2, hard_tabs: false }).placeholder(hint).default_value(text));
                let s = cx.subscribe_in(&e, window, move |this, e, event, window, cx| if let InputEvent::Change = event {
                    let text = e.read(cx).value().to_string();
                    this.typed(field, text, window, cx);
                });
                (field, Box_::Code(e), s)
            } else {
                let i = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text));
                let s = cx.subscribe_in(&i, window, move |this, i, event, window, cx| match event {
                    InputEvent::Change => {
                        let text = i.read(cx).value().to_string();
                        this.typed(field, text, window, cx);
                    }
                    InputEvent::PressEnter { .. } if field == Field::NewEvent => this.add_event(window, cx),
                    InputEvent::PressEnter { .. } => {
                        this.entered = Some(Instant::now());
                        window.focus(&this.focus, cx);
                    }
                    // A name that cannot be is not kept.
                    InputEvent::Blur if field == Field::Name && this.refused.is_some() => {
                        this.build_form(window, cx);
                        cx.notify();
                    }
                    _ => {}
                });
                (field, Box_::Line(i), s)
            }
        }).collect();
    }

    pub fn field(&self, field: Field) -> Option<Box_> {
        self.fields.iter().find(|f| f.0 == field).map(|f| f.1.clone())
    }

    fn typed(&mut self, field: Field, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let about = format!("{field:?}");
        // Filling a field reports a change too.
        if self.wanted().iter().any(|w| w.0 == field && w.3 == text) || field == Field::NewEvent {
            if field == Field::Name && self.refused.take().is_some() {
                cx.notify();
            }
            return;
        }
        match (&self.form.clone(), field) {
            (Some(Item::State(old)), Field::Name) => match self.ed.rename_state(old, text.trim()) {
                Ok(()) => {
                    self.form = Some(Item::State(text.trim().into()));
                    self.refused = None;
                }
                Err(why) => {
                    self.refused = Some(why);
                    return cx.notify();
                }
            },
            (Some(Item::State(name)), _) => drop(self.ed.change(&about, |m| if let Some(s) = m.state_mut(name) {
                match field {
                    Field::Enter => s.enter = text,
                    Field::During => s.during = text,
                    Field::Exit => s.exit = text,
                    _ => s.note = text,
                }
            })),
            (Some(Item::Transition(ix)), _) => drop(self.ed.change(&about, |m| if let Some(t) = m.transitions.get_mut(*ix) {
                match field {
                    Field::When => t.when = text,
                    Field::After => t.after = text,
                    Field::Note => t.note = text,
                    _ => t.action = text,
                }
            })),
            _ => drop(self.ed.change(&about, |m| match field {
                Field::Name => m.name = text.trim().into(),
                Field::Includes => m.includes = listed(&text),
                Field::Inputs => m.inputs = listed(&text),
                Field::Outputs => m.outputs = listed(&text),
                Field::Clock => m.clock = text.trim().parse().unwrap_or(0),
                Field::Note => m.note = text,
                Field::Begin => m.begin = text,
                _ => m.variables = text,
            })),
        }
        self.look(window, cx);
        cx.emit(Changed);
        cx.notify();
    }

    pub fn add_event(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Box_::Line(i)) = self.field(Field::NewEvent) else { return };
        let name = tidy_name(&i.read(cx).value());
        if name.is_empty() {
            return;
        }
        match self.ed.add_event(&name) {
            Ok(()) => self.after(window, cx),
            Err(why) => {
                self.refused = Some(why);
                cx.notify();
            }
        }
    }

    fn focus_field(&self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        match self.field(field) {
            Some(Box_::Line(i)) => i.update(cx, |i, cx| i.focus(window, cx)),
            Some(Box_::Code(e)) => e.update(cx, |e, cx| e.focus(window, cx)),
            None => {}
        }
    }

    /// Lets a transition be chosen in another way than by clicking on it.
    pub fn open(&mut self, about: &check::About, window: &mut Window, cx: &mut Context<Self>) {
        let item = match about {
            check::About::Machine => None,
            check::About::State(n) => Some(Item::State(n.clone())),
            check::About::Transition(ix) => Some(Item::Transition(*ix)),
        };
        self.select(item, false, window, cx);
        let m = self.ed.machine();
        let at = match about {
            check::About::Machine => None,
            check::About::State(n) => m.state(n).map(|s| draw::area(s).center()),
            check::About::Transition(ix) => draw::arrows(m).into_iter().nth(*ix).flatten().map(|a| a.label),
        };
        if let Some([x, y]) = at {
            let size = self.bounds.get().size;
            self.camera.reveal((x / UNIT, y / UNIT), (size.width.into(), size.height.into()));
        }
    }

    // ---- The simulation ----

    /// The program is in this state now, or not running.
    pub fn runs(&mut self, state: Option<usize>, cx: &mut Context<Self>) {
        self.live = state.map(|s| (s, self.live.map(|l| l.0), Instant::now()));
        cx.notify();
    }

    // ---- The mouse ----

    fn pixels(&self, p: gpui::Point<Pixels>) -> (f32, f32) {
        let p = p - self.bounds.get().origin;
        (p.x.into(), p.y.into())
    }

    fn place(&self, p: (f32, f32)) -> Point {
        let (x, y) = self.camera.to_grid(p);
        [x * UNIT, y * UNIT]
    }

    /// How far off a line can be, in the units of the drawing.
    fn near(&self) -> f32 {
        9. * UNIT / self.camera.zoom
    }

    /// The small circles on the edges of a state, from which transitions are drawn.
    pub fn handles(a: draw::Area) -> [Point; 4] {
        let [x, y] = a.center();
        [[a.x + a.w, y], [x, a.y + a.h], [a.x, y], [x, a.y]]
    }

    /// The state or sign whose circle is at a point.
    fn handle(&self, p: Point) -> Option<String> {
        let m = self.ed.machine();
        let near = self.near().max(7.);
        let on = |a: draw::Area| Self::handles(a).iter().any(|h| (h[0] - p[0]).hypot(h[1] - p[1]) <= near);
        // Only where they are shown: at the state under the pointer or selected.
        let shown = |i: Item| self.hover.as_ref() == Some(&i) || self.ed.selected.contains(&i);
        if shown(Item::Any) && draw::any_area(m).is_some_and(on) {
            return Some(ANY.into());
        }
        m.states.iter().rev().find(|s| shown(Item::State(s.name.clone())) && on(draw::area(s))).map(|s| s.name.clone())
    }

    fn end_at(&self, p: Point) -> Option<String> {
        match draw::hit(self.ed.machine(), p, 0.)? {
            Item::State(n) => Some(n),
            Item::Any => Some(ANY.into()),
            Item::Transition(_) => None,
        }
    }

    pub fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        window.focus(&self.focus, cx);
        let at = self.pixels(e.position);
        if e.button != MouseButton::Left {
            self.drag = Some(Drag::Pan(at));
            return;
        }
        let p = self.place(at);
        if self.connecting {
            if let Some(from) = self.end_at(p) {
                self.drag = Some(Drag::Connect(from, p));
            } else {
                self.connecting = false;
            }
            return cx.notify();
        }
        if let Some(from) = self.handle(p).filter(|_| e.click_count == 1) {
            self.drag = Some(Drag::Connect(from, p));
            return cx.notify();
        }
        let hit = draw::hit(self.ed.machine(), p, self.near());
        if e.click_count == 2 {
            return match hit {
                None => self.add_state(p, window, cx),
                Some(Item::Transition(_)) => self.focus_field(Field::When, window, cx),
                Some(_) => self.focus_field(Field::Name, window, cx),
            };
        }
        match &hit {
            Some(i) if self.ed.selected.contains(i) && !e.modifiers.shift => self.ed.rest(),
            _ => self.select(hit.clone(), e.modifiers.shift, window, cx),
        }
        self.drag = match hit {
            Some(Item::Transition(ix)) => Some(Drag::Bend(ix)),
            Some(_) => Some(Drag::Move(p)),
            None => Some(Drag::Pan(at)),
        };
        cx.notify();
    }

    pub fn mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.pixels(e.position);
        let p = self.place(at);
        match self.drag.clone() {
            Some(Drag::Pan(from)) => {
                self.camera.pan_by(at.0 - from.0, at.1 - from.1);
                self.drag = Some(Drag::Pan(at));
            }
            Some(Drag::Move(from)) => {
                let by = [0, 1].map(|i| ((p[i] - from[i]) / GRID as f32).round() as i32 * GRID);
                if by == [0, 0] {
                    return;
                }
                self.ed.move_selected(by);
                self.drag = Some(Drag::Move([from[0] + by[0] as f32, from[1] + by[1] as f32]));
                cx.emit(Changed);
            }
            Some(Drag::Bend(ix)) => {
                // A click that trembles is no drag.
                let here = draw::arrows(self.ed.machine()).into_iter().nth(ix).flatten();
                let far = here.is_some_and(|a| (a.label[0] - p[0]).hypot(a.label[1] - p[1]) > 14.);
                if let Some(bend) = draw::bend_to(self.ed.machine(), ix, p).filter(|_| far && e.pressed_button.is_some()) {
                    self.ed.change("bend", |m| m.transitions[ix].bend = bend);
                    cx.emit(Changed);
                }
            }
            Some(Drag::Connect(from, _)) => {
                self.drag = Some(Drag::Connect(from, p));
                self.hover = self.end_at(p).filter(|n| n != ANY).map(Item::State);
            }
            None => {
                let hit = draw::hit(self.ed.machine(), p, self.near());
                // The circles stick out a little.
                let hover = hit.or_else(|| self.hover.clone().filter(|_| self.handle(p).is_some()));
                if hover == self.hover {
                    return;
                }
                self.hover = hover;
            }
        }
        let _ = window;
        cx.notify();
    }

    pub fn mouse_up(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Connect(from, p)) => self.finish(&from, p, window, cx),
            Some(Drag::Move(_) | Drag::Bend(_)) => {
                self.ed.rest();
                self.look(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Ends a transition on a state, or on a new one in free space.
    fn finish(&mut self, from: &str, p: Point, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.ed.machine();
        let to = self.end_at(p).filter(|n| n != ANY);
        let start = draw::end_area(m, from);
        match to {
            // A press on a circle without a drag means nothing.
            Some(to) if to == from && !self.connecting && start.is_some_and(|a| Self::handles(a).iter().any(|h| (h[0] - p[0]).hypot(h[1] - p[1]) < self.near().max(7.) * 1.5)) => return,
            Some(to) => drop(self.ed.connect(from, &to)),
            None if start.is_some_and(|a| a.contains(p, 30.)) => return,
            None => {
                let name = self.ed.add_state([snap(p[0] - 65.), snap(p[1] - 23.)], "State");
                self.ed.connect(from, &name);
                self.ed.select(Some(Item::State(name)), false);
            }
        }
        self.connecting = false;
        self.after(window, cx);
        let field = if matches!(self.form, Some(Item::State(_))) { Field::Name } else { Field::When };
        self.focus_field(field, window, cx);
    }

    fn add_state(&mut self, p: Point, window: &mut Window, cx: &mut Context<Self>) {
        self.ed.add_state([snap(p[0] - 65.), snap(p[1] - 23.)], "State");
        self.after(window, cx);
        self.focus_field(Field::Name, window, cx);
    }

    /// A new state in free room in the middle of what is seen.
    pub fn add_state_somewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.bounds.get().size;
        let mut p = self.place((f32::from(size.width) / 2., f32::from(size.height) / 2.));
        while self.ed.machine().states.iter().any(|s| draw::area(s).contains(p, 70.)) {
            p = [p[0] + 40., p[1] + 60.];
        }
        self.add_state(p, window, cx);
    }

    pub fn add_any(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |e| {
            e.change("", |m| if m.any_at.is_none() {
                let area = draw::bounds(m);
                m.any_at = Some(area.map_or([0, 0], |a| [snap(a.x), snap(a.y - 90.)]));
            });
            e.select(Some(Item::Any), false);
        });
        self.fit(cx);
    }

    pub fn arrange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |e| e.change("", |m| {
            m.transitions.iter_mut().for_each(|t| t.bend = 0);
            m.arrange(true);
        }));
        self.fit(cx);
    }

    pub fn set_language(&mut self, language: Language, window: &mut Window, cx: &mut Context<Self>) {
        self.ed.change("", |m| m.language = language);
        self.recolour(window, cx);
        self.after(window, cx);
    }

    pub fn set_style(&mut self, style: Style, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |e| e.change("", |m| m.style = style));
    }

    /// Editors for another language than the one that they were made for.
    fn recolour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let language = self.ed.machine().language;
        self.colours = language;
        self.header = false;
        self.fields.clear();
        let text = write(self.ed.machine(), &self.file, self.clock, false).source.1;
        self.code = cx.new(|cx| code_editor(language, window, cx).line_number(true).soft_wrap(false).default_value(text));
    }

    // ---- The camera ----

    pub fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.pixels(e.position);
        let zooms = e.modifiers.control || e.modifiers.platform;
        match e.delta {
            ScrollDelta::Pixels(d) if !zooms => self.camera.pan_by(d.x.into(), d.y.into()),
            ScrollDelta::Pixels(d) => self.camera.zoom_at(at, (f32::from(d.y).clamp(-60., 60.) * 0.01).exp()),
            ScrollDelta::Lines(d) if e.modifiers.shift => self.camera.pan_by((d.x + d.y) * 40., 0.),
            ScrollDelta::Lines(d) => self.camera.zoom_to(at, (d.y.clamp(-3., 3.) * 0.16).exp()),
        }
        cx.notify();
    }

    pub fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.camera.zoom_at(self.pixels(e.position), 1. + e.delta);
        cx.notify();
    }

    /// The next picture of a zoom or of a lit transition. Called when drawing.
    pub fn glide(&mut self, window: &mut Window) {
        let now = Instant::now();
        let gone = self.glided.map_or(1. / 60., |g| now.duration_since(g).as_secs_f32());
        self.glided = self.camera.glide(gone).then_some(now);
        if self.glided.is_some() || self.live.is_some_and(|l| l.2.elapsed() < FLASH) {
            window.request_animation_frame();
        }
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let size = self.bounds.get().size;
        if let Some(a) = draw::bounds(self.ed.machine()) {
            let of = |v: f32| v / UNIT;
            self.camera.fit((of(a.x), of(a.y), of(a.x + a.w), of(a.y + a.h)), (size.width.into(), size.height.into()), (50., 64., 50., 60.));
        }
        cx.notify();
    }

    pub fn sized(&mut self, cx: &mut Context<Self>) {
        if self.refit.take() {
            self.fit(cx);
        }
    }

    pub fn wants_fit(&self) -> bool {
        self.refit.get()
    }

    // ---- Keys ----

    pub fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.control || k.modifiers.function {
            return;
        }
        let step = if k.modifiers.shift { 5 * GRID } else { GRID };
        let mut shift = |x: i32, y: i32| {
            if self.ed.selected.is_empty() {
                self.camera.pan_by(-x as f32 * 60., -y as f32 * 60.);
            } else {
                self.ed.move_selected([x * step, y * step]);
                cx.emit(Changed);
            }
        };
        match k.key.as_str() {
            "left" => shift(-1, 0),
            "right" => shift(1, 0),
            "up" => shift(0, -1),
            "down" => shift(0, 1),
            "escape" => {
                (self.drag, self.connecting) = (None, false);
                self.select(None, false, window, cx);
            }
            "delete" | "backspace" => self.act(window, cx, |e| e.remove_selected()),
            "s" => self.add_state_somewhere(window, cx),
            "t" => self.connecting = true,
            "f" => self.fit(cx),
            "enter" if self.entered.take().is_some_and(|e| e.elapsed().as_millis() < 80) => {}
            "enter" | "f2" => {
                let field = if matches!(self.form, Some(Item::Transition(_))) { Field::When } else { Field::Name };
                self.focus_field(field, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.ed.selected = self.ed.machine().states.iter().map(|s| Item::State(s.name.clone())).collect();
        self.build_form(window, cx);
        cx.notify();
    }
}

fn snap(v: f32) -> i32 {
    (v / GRID as f32).round() as i32 * GRID
}
