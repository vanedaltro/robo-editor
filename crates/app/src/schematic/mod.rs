//! The schematic editor: one entity for each open `.schem` file. What the mouse and keys do is
//! in [`stage`], and the drawing in `view/schematic`.

pub mod camera;
pub mod code;
pub mod plotting;
pub mod probe;
pub mod quick;
pub mod readings;
pub mod setup;
pub mod simulate;
pub mod slide;
pub mod stage;
pub mod waves;

use crate::bench;
use gpui::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable as _, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, ScrollDelta, ScrollEvent, SharedString, Subscription, WeakEntity, Window, actions,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, WindowExt as _};
use code::Code;
use simulate::Sim;
use plotting::Plots;
use quick::{Choice, Thing, choices};
use solder_core::clock::Instant;
use solder_core::pins::Severity;
use solder_core::schematic::block::{self, Block};
use solder_core::schematic::check::Finding;
use solder_core::schematic::edit::{Align, Hit, Ids};
use solder_core::schematic::netlist::Target;
use solder_core::schematic::symbols::FieldKind;
use solder_core::schematic::{Editor, Schematic};
use solder_core::spice::value;
use solder_core::syntax::Language;
use stage::{Act, Spot, Stage, Tool, Words};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

actions!(schematic, [Copy, Cut, Paste, Duplicate, SelectAll, Fit, Previous, Next, Leave, ToggleCode]);

/// What other parts of the window want to know.
pub enum Happened {
    /// The circuit is not what it was.
    Changed,
    /// The user wants a file of this, under this name to start with.
    Export { name: &'static str, text: Cell<Option<gpui::Task<Option<String>>>> },
    /// The user wants a folder with this for KiCad.
    #[cfg(not(target_family = "wasm"))]
    Kicad,
    /// The user wants this on the breadboard of the project.
    Breadboard,
    /// The user switched on or off that this runs with the program.
    Beside,
    /// A file of the project is new.
    Made,
    /// The user wants to see this file, seen from the folder of the schematic.
    Source(String),
}

/// The line for adding parts by typing.
pub struct Quick {
    pub input: Entity<InputState>,
    pub choices: Vec<Choice>,
    pub picked: usize,
    /// Where it opened, in pixels of the canvas.
    pub at: (f32, f32),
    _typed: Subscription,
}

/// A text that is being edited in its place.
pub struct Inline {
    pub spot: Spot,
    pub input: Entity<InputState>,
    _typed: Subscription,
}

/// The fields beside the drawing for the one thing that is selected.
#[derive(Default)]
pub struct Fields {
    of: Option<u32>,
    /// By the key of the field, with `name` and `text` besides those of the symbol.
    pub inputs: Vec<(String, Entity<InputState>, Subscription)>,
}

/// What the panel under the drawing shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Curves,
    Problems,
    Log,
}

pub struct Schem {
    pub stage: Stage,
    pub focus: FocusHandle,
    /// Where the canvas is in the window.
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Fit the drawing as soon as the size of the canvas is known.
    pub refit: Rc<Cell<bool>>,
    pub quick: Option<Quick>,
    pub inline: Option<Inline>,
    pub fields: Fields,
    pub search: Entity<InputState>,
    /// The SPICE text beside the drawing.
    pub code: Code,
    /// None until the size of the window is known, which decides then.
    pub show_code: Option<bool>,
    pub sim: Sim,
    pub panel: Option<Tab>,
    pub plots: Plots,
    pub slide: Option<slide::Slide>,
    /// Something to tell until the next change.
    pub said: Option<SharedString>,
    /// Lit from outside of the drawing.
    pub lit: Option<Target>,
    /// A part from the palette is being dragged here.
    pub carried: bool,
    seen: (u64, usize, Ids),
    /// When Enter ended a field. The same press can still arrive at the drawing after that.
    entered: Option<Instant>,
    glided: Option<Instant>,
    _search: Subscription,
}

impl EventEmitter<Happened> for Schem {}

/// Asks for the name and the pins of a new module.
pub fn ask_block(schem: WeakEntity<Schem>, language: Language, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(block::example(language)));
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            input.update(cx, |i, cx| i.focus(window, cx));
        }
        let (schem, value) = (schem.clone(), input.clone());
        use gpui::{ParentElement as _, Styled as _};
        let hint = format!("Name(inputs) -> outputs, such as {}. Press Enter to make it", block::example(language));
        dialog
            .title(format!("New block in {}", block::title(language)))
            .child(Input::new(&input))
            .child(gpui::div().pt_2().text_sm().text_color(cx.theme().muted_foreground).child(hint))
            .on_ok(move |_, window, cx| {
                let line = value.read(cx).value().to_string();
                match schem.update(cx, |s, cx| s.new_block(language, &line, window, cx)) {
                    Ok(Err(why)) => {
                        window.push_notification(Notification::warning(why), cx);
                        false
                    }
                    _ => true,
                }
            })
    });
}

pub fn is_file(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(solder_core::schematic::EXTENSION))
}

/// Keys of the editor. `modifier` is the main one of the system.
pub fn bind_keys(modifier: &str, cx: &mut App) {
    const STAGE: Option<&str> = Some("Schematic");
    const QUICK: Option<&str> = Some("SchematicQuick > Input");
    const CODE: Option<&str> = Some("SchematicCode > Input");
    // Bindings want text that stays, and there are only a few.
    let with = |key: &str| -> &'static str { format!("{modifier}-{key}").leak() };
    cx.bind_keys([
        KeyBinding::new(with("c"), Copy, STAGE),
        KeyBinding::new(with("x"), Cut, STAGE),
        KeyBinding::new(with("v"), Paste, STAGE),
        KeyBinding::new(with("d"), Duplicate, STAGE),
        KeyBinding::new(with("a"), SelectAll, STAGE),
        KeyBinding::new(with("0"), Fit, STAGE),
        KeyBinding::new("up", Previous, QUICK),
        KeyBinding::new("down", Next, QUICK),
        KeyBinding::new("escape", Leave, QUICK),
        KeyBinding::new("escape", Leave, Some("SchematicField > Input")),
        // The text follows the drawing, so the steps of the drawing count there too.
        KeyBinding::new(with("z"), bench::Undo, CODE),
        KeyBinding::new(with("shift-z"), bench::Redo, CODE),
        KeyBinding::new(with("e"), ToggleCode, Some("SchematicTab")),
    ]);
}

impl Schem {
    /// `folder` is that of the file, for the ones it includes.
    pub fn new(schematic: Schematic, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search or type 10k"));
        let searching = cx.subscribe_in(&search, window, |this, input, event, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                let text = input.read(cx).value();
                if let Some(c) = choices(this.stage.ed.library(), &text).into_iter().next() {
                    this.take(&c.thing, window, cx);
                }
            }
            _ => {}
        });
        let mut this = Self {
            stage: Stage::new(Editor::new(schematic)),
            focus: cx.focus_handle(),
            bounds: Rc::default(),
            refit: Rc::new(Cell::new(true)),
            quick: None,
            inline: None,
            fields: Fields::default(),
            search,
            code: Code::new(window, cx),
            show_code: None,
            sim: Sim::new(folder, window, cx),
            panel: None,
            plots: Plots::new(window, cx),
            slide: None,
            said: None,
            lit: None,
            carried: false,
            seen: Default::default(),
            entered: None,
            glided: None,
            _search: searching,
        };
        this.refresh_code(window, cx);
        this
    }

    pub fn text(&self) -> String {
        self.stage.ed.schematic().to_text()
    }

    /// Takes over what another program wrote, as a step that can be undone.
    pub fn replace(&mut self, new: Schematic, window: &mut Window, cx: &mut Context<Self>) {
        self.trust_no_more();
        self.act(window, cx, |s| {
            s.idle();
            s.ed.edit(|old| *old = new);
        });
    }

    /// Does something to the drawing, and brings everything else up to date.
    pub fn act<T>(&mut self, window: &mut Window, cx: &mut Context<Self>, act: impl FnOnce(&mut Stage) -> T) -> T {
        let out = act(&mut self.stage);
        self.refresh(window, cx);
        out
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = (self.stage.ed.revision(), self.stage.ed.sheet_index(), self.stage.ed.selection.clone());
        if now != self.seen {
            let changed = now.0 != self.seen.0;
            self.seen = now;
            self.fill_fields(window, cx);
            self.refresh_code(window, cx);
            if !self.code.editor.focus_handle(cx).is_focused(window) {
                self.scroll_code(cx);
            }
            if changed {
                self.said = None;
                self.fill_form(window, cx);
                self.simulate_soon(window, cx);
                cx.emit(Happened::Changed);
            }
        }
        cx.notify();
    }

    /// Does what the stage asked for.
    fn follow(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::None => {}
            Act::Edit(spot) => self.edit_inline(spot, window, cx),
            Act::Enter(part) => {
                self.act(window, cx, |s| s.enter(part));
            }
            Act::Source(file) => cx.emit(Happened::Source(file)),
            Act::Say(text) => self.said = Some(text.into()),
            Act::Plot { hit, against } => self.plot(hit, against, cx),
        }
        cx.notify();
    }

    // ---- Mouse ----

    fn at(&self, p: gpui::Point<Pixels>) -> (f32, f32) {
        let p = p - self.bounds.get().origin;
        (p.x.into(), p.y.into())
    }

    pub fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Otherwise the canvas takes the focus back from a field that opens here.
        window.prevent_default();
        // Taking the focus also ends an edit in place, and keeps what was typed.
        window.focus(&self.focus, cx);
        self.quick = None;
        let at = self.at(e.position);
        let again = e.click_count == 2 && matches!(self.stage.tool, Tool::Select | Tool::Wire | Tool::Wiring(_));
        let act = match e.button {
            MouseButton::Left if again => self.act(window, cx, |s| s.double(at)),
            MouseButton::Left => self.act(window, cx, |s| s.press(at, e.modifiers.shift, e.modifiers.alt)),
            _ => {
                self.stage.press_pan(at);
                Act::None
            }
        };
        self.follow(act, window, cx);
    }
    pub fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.stage.moved(self.at(e.position)) {
            self.mark_hover(cx);
            cx.notify();
        }
    }
    pub fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.at(e.position);
        if std::mem::take(&mut self.carried) {
            self.stage.moved(at);
            self.act(window, cx, |s| s.press(at, false, false));
            return;
        }
        let act = self.act(window, cx, |s| s.release(at));
        self.follow(act, window, cx);
    }
    /// Lets go of a drag that ended on a card or outside of the window.
    pub fn mouse_up_outside(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage.dragging() {
            self.mouse_up(e, window, cx);
        }
    }
    pub fn mouse_left(&mut self, cx: &mut Context<Self>) {
        self.stage.leave();
        self.mark_hover(cx);
        cx.notify();
    }

    pub fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.at(e.position);
        let camera = &mut self.stage.camera;
        let zooms = e.modifiers.control || e.modifiers.platform;
        match e.delta {
            // A trackpad moves the sheet, as everywhere.
            ScrollDelta::Pixels(d) if !zooms => camera.pan_by(d.x.into(), d.y.into()),
            ScrollDelta::Pixels(d) => camera.zoom_at(at, (f32::from(d.y).clamp(-60., 60.) * 0.01).exp()),
            // The wheel of a mouse zooms, and Shift moves sideways.
            ScrollDelta::Lines(d) if e.modifiers.shift => camera.pan_by((d.x + d.y) * 40., 0.),
            ScrollDelta::Lines(d) => camera.zoom_to(at, (d.y.clamp(-3., 3.) * 0.16).exp()),
        }
        cx.notify();
    }
    pub fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.stage.camera.zoom_at(self.at(e.position), 1. + e.delta);
        cx.notify();
    }
    /// The next picture of a zoom. Called when drawing.
    pub fn glide(&mut self, window: &mut Window) {
        let now = Instant::now();
        let gone = self.glided.map_or(1. / 60., |g| now.duration_since(g).as_secs_f32());
        self.glided = self.stage.camera.glide(gone).then_some(now);
        if self.glided.is_some() {
            window.request_animation_frame();
        }
    }
    pub fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let (w, h) = self.stage.size;
        self.stage.camera.zoom_to((w / 2., h / 2.), factor);
        cx.notify();
    }
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.stage.fit();
        cx.notify();
    }
    /// The canvas is as large as this now.
    pub fn sized(&mut self, cx: &mut Context<Self>) {
        let size = self.bounds.get().size;
        self.stage.resized((size.width.into(), size.height.into()));
        if self.show_code.is_none() {
            // The text takes room from the canvas, so the drawing is fitted after that.
            let wide = self.stage.size.0 > 1000.;
            self.show_code = Some(wide);
            if wide {
                return cx.notify();
            }
        }
        if self.refit.take() {
            self.stage.fit();
        }
        cx.notify();
    }

    // ---- Keys ----

    pub fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.control || k.modifiers.function {
            return;
        }
        let step = if k.modifiers.shift { 5 } else { 1 };
        let mut shift = |x: i32, y: i32| {
            if self.stage.ed.selection.is_empty() {
                self.stage.camera.pan_by(-x as f32 * 60., -y as f32 * 60.);
            } else {
                self.act(window, cx, |s| s.ed.move_by(solder_core::schematic::pt(x * step, y * step)));
            }
        };
        match k.key.as_str() {
            "left" => shift(-1, 0),
            "right" => shift(1, 0),
            "up" => shift(0, -1),
            "down" => shift(0, 1),
            "escape" => self.act(window, cx, Stage::cancel),
            "delete" | "backspace" => self.remove(window, cx),
            "enter" if self.entered.take().is_some_and(|e| e.elapsed().as_millis() < 80) => {}
            "enter" => match self.stage.tool {
                Tool::Wiring(_) => {
                    let act = self.act(window, cx, Stage::finish_wire);
                    self.follow(act, window, cx);
                }
                _ => self.edit_selected(window, cx),
            },
            "home" => self.stage.fit(),
            "space" if matches!(self.stage.tool, Tool::Wiring(_)) => drop(self.stage.flip_wire()),
            "r" | "x" if self.act(window, cx, |s| s.turn(k.key == "x")) => {}
            "w" => self.act(window, cx, Stage::wire_key),
            "j" => {
                let act = self.act(window, cx, Stage::junction_key);
                self.follow(act, window, cx);
            }
            "p" => self.toggle_probe(cx),
            key => {
                let typed = k.key_char.as_deref().unwrap_or(key);
                let seed = match typed {
                    " " | "/" | "space" => "",
                    t if t.chars().count() == 1 && t.chars().all(|c| c.is_alphanumeric() || "+-.\"".contains(c)) => t,
                    _ => return,
                };
                self.open_quick(seed, window, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn toggle_code(&mut self, _: &ToggleCode, window: &mut Window, cx: &mut Context<Self>) {
        self.show_code = Some(!self.show_code.unwrap_or(false));
        window.focus(&self.focus, cx);
        cx.notify();
    }
    pub fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |s| {
            s.idle();
            if !s.ed.selection.is_empty() {
                s.ed.delete();
            }
        });
    }
    pub fn undo(&mut self, _: &bench::Undo, window: &mut Window, cx: &mut Context<Self>) {
        // Typed text that is not in the drawing yet is the last step.
        if self.code.typed {
            return self.restore_code(window, cx);
        }
        self.act(window, cx, Stage::undo);
    }
    pub fn redo(&mut self, _: &bench::Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, Stage::redo);
    }
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        if !self.stage.ed.selection.is_empty() {
            self.stage.clip = self.stage.ed.copy();
            cx.write_to_clipboard(ClipboardItem::new_string(self.stage.clip.clone()));
        }
    }
    pub fn cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.copy(cx);
        self.remove(window, cx);
    }
    pub fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A browser does not say what the clipboard has, so there the last copy counts.
        let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_else(|| self.stage.clip.clone());
        if !text.is_empty() && !self.act(window, cx, |s| s.paste(&text)) {
            self.said = Some("The clipboard has no parts and no lines of SPICE".into());
        }
    }
    pub fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, Stage::duplicate);
    }
    pub fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |s| s.ed.select_all());
    }
    pub fn align(&mut self, how: Align, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |s| s.ed.align(how));
    }

    /// Hangs a thing at the pointer.
    pub fn take(&mut self, thing: &Thing, window: &mut Window, cx: &mut Context<Self>) {
        self.quick = None;
        self.act(window, cx, |s| s.take(thing));
        window.focus(&self.focus, cx);
    }

    /// Adds an empty sheet, and hangs the part that stands for it at the pointer.
    pub fn new_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.act(window, cx, |s| {
            let taken = s.ed.schematic().clone();
            let name = (1..).map(|n| format!("block{n}")).find(|n| taken.sheet_named(n).is_none()).expect("one is free");
            s.ed.edit(|s| s.sheets.push(solder_core::schematic::Sheet::named(&name)));
            name
        });
        self.take(&Thing::Part { symbol: format!("sheet:{name}"), value: String::new(), params: Vec::new() }, window, cx);
        self.said = Some("Click to place it, then double-click it to draw inside. Its ports become its pins".into());
    }

    /// The files beside this schematic that can have parts.
    pub fn part_files(&self) -> Vec<String> {
        solder_core::schematic::files_with_parts(self.sim.folder())
    }
    /// Offers the parts of a file, and hangs the first one at the pointer.
    pub fn add_file(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.sim.folder().to_path_buf();
        match self.act(window, cx, |s| s.ed.add_file(&folder, file)) {
            Ok(ids) => {
                self.take(&Thing::Part { symbol: ids[0].clone(), value: String::new(), params: Vec::new() }, window, cx);
                self.said = Some(match ids.len() {
                    1 => "Click to place it".into(),
                    n => format!("Click to place the first of {n} parts. The others are in the list under This schematic").into(),
                });
            }
            Err(e) => self.said = Some(e.into()),
        }
        cx.notify();
    }

    /// Writes a new module, and hangs it at the pointer. An error says what is wrong with the line.
    pub fn new_block(&mut self, language: Language, line: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let file = Block::read(line, language)?.create(self.sim.folder(), language)?;
        self.add_file(&file, window, cx);
        self.said = Some(format!("Click to place it. A double click on it then opens {file}").into());
        cx.emit(Happened::Made);
        Ok(())
    }

    // ---- Quick add ----

    pub fn open_quick(&mut self, seed: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.stage.idle();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("10k, 100n, 2n3904, opamp, V sin"));
        input.update(cx, |i, cx| {
            i.set_value(seed.to_string(), window, cx);
            i.focus(window, cx);
            i.set_selected_range(seed.len()..seed.len(), cx);
        });
        let typed = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            let Some(q) = &mut this.quick else { return };
            match event {
                InputEvent::Change => {
                    q.choices = choices(this.stage.ed.library(), &input.read(cx).value());
                    q.picked = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.entered = Some(Instant::now());
                    this.pick_quick(None, window, cx);
                }
                InputEvent::Blur => {
                    this.quick = None;
                    cx.notify();
                }
                InputEvent::Focus => {}
            }
        });
        let (w, h) = self.stage.size;
        let at = self.stage.mouse.map_or((w / 2., h / 2.), |m| self.stage.camera.to_pixels(m));
        self.quick = Some(Quick { choices: choices(self.stage.ed.library(), seed), input, picked: 0, at, _typed: typed });
        cx.notify();
    }
    pub fn move_quick(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(q) = &mut self.quick {
            let n = q.choices.len().max(1);
            q.picked = (q.picked + if down { 1 } else { n - 1 }) % n;
            cx.notify();
        }
    }
    pub fn pick_quick(&mut self, which: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = &self.quick else { return };
        if let Some(c) = q.choices.get(which.unwrap_or(q.picked)).cloned() {
            self.take(&c.thing, window, cx);
        }
    }

    /// Escape in a field.
    pub fn leave(&mut self, _: &Leave, window: &mut Window, cx: &mut Context<Self>) {
        self.quick = None;
        self.inline = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    // ---- Texts and fields ----

    fn edit_inline(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |i, cx| {
            i.set_value(spot.text.clone(), window, cx);
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let typed = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            let enter = matches!(event, InputEvent::PressEnter { .. });
            if !enter && !matches!(event, InputEvent::Blur) {
                return cx.notify();
            }
            let Some(i) = this.inline.take() else { return };
            let text = input.read(cx).value();
            if text.as_ref() != i.spot.text {
                let act = this.act(window, cx, |s| s.typed(&i.spot, &text));
                this.follow(act, window, cx);
            }
            if enter {
                this.entered = Some(Instant::now());
                window.focus(&this.focus, cx);
            }
            cx.notify();
        });
        self.inline = Some(Inline { spot, input, _typed: typed });
    }

    /// Edits the value of the one part that is selected, or its text.
    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.single() else { return };
        let spot = [Words::Value, Words::Text, Words::Name].into_iter().find_map(|w| self.stage.spot(id, w));
        if let Some(s) = spot {
            self.edit_inline(s, window, cx);
        }
    }

    pub fn single(&self) -> Option<u32> {
        let s = &self.stage.ed.selection;
        s.first().copied().filter(|_| s.len() == 1)
    }

    /// What a field says now. None if it has gone.
    fn field(&self, id: u32, key: &str) -> Option<String> {
        let sheet = self.stage.ed.sheet();
        if key == "text" {
            let label = sheet.labels.iter().find(|l| l.id == id).map(|l| &l.text);
            let note = sheet.notes.iter().find(|n| n.id == id).map(|n| &n.text);
            return label.or(note).or_else(|| sheet.directives.iter().find(|d| d.id == id).map(|d| &d.text)).cloned();
        }
        let p = sheet.part(id)?;
        Some(match key {
            "name" => p.name.clone(),
            "sheet" => p.symbol.strip_prefix("sheet:")?.into(),
            _ => self.stage.ed.library().get(&p.symbol)?.get(p, key).into(),
        })
    }

    /// Keeps the fields beside the drawing as the selection is.
    fn fill_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.single();
        if self.fields.of == id && id.is_some() {
            let now: Vec<_> = self.fields.inputs.iter().map(|(k, i, _)| (i.clone(), self.field(id.expect("checked"), k))).collect();
            for (input, text) in now {
                // Whoever types in it knows best.
                input.update(cx, |i, cx| {
                    if let Some(t) = text.filter(|t| *t != i.value().as_ref() && !i.focus_handle(cx).is_focused(window)) {
                        i.set_value(t, window, cx);
                    }
                });
            }
            return;
        }
        let mut keys: Vec<String> = Vec::new();
        if let Some(id) = id {
            let sheet = self.stage.ed.sheet();
            match sheet.part(id) {
                Some(p) => {
                    keys.push("name".into());
                    if p.symbol.starts_with("sheet:") {
                        keys.push("sheet".into());
                    }
                    let fields = self.stage.ed.library().get(&p.symbol).map(|s| s.fields.as_slice()).unwrap_or_default();
                    keys.extend(fields.iter().filter(|f| !matches!(f.kind, FieldKind::Choice(_))).map(|f| f.key.clone()));
                }
                None if sheet.wire(id).is_some() || sheet.label(id).is_some_and(|l| !l.kind.has_text()) => {}
                None => keys.push("text".into()),
            }
        }
        let inputs = keys.into_iter().map(|key| {
            let text = id.and_then(|id| self.field(id, &key)).unwrap_or_default();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
            let k = key.clone();
            let typed = cx.subscribe_in(&input, window, move |this, input, event, window, cx| match event {
                InputEvent::Change if input.focus_handle(cx).is_focused(window) => {
                    let text = input.read(cx).value();
                    if k != "sheet" {
                        this.set_field(id, &k, &text, window, cx);
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let text = input.read(cx).value();
                    this.set_field(id, &k, &text, window, cx);
                    this.entered = Some(Instant::now());
                    window.focus(&this.focus, cx);
                }
                InputEvent::Blur => {
                    let text = input.read(cx).value();
                    if k == "sheet" {
                        this.set_field(id, &k, &text, window, cx);
                    }
                    this.fill_fields(window, cx);
                }
                _ => {}
            });
            (key, input, typed)
        });
        let inputs = inputs.collect();
        self.fields = Fields { of: id, inputs };
    }

    pub fn set_field(&mut self, id: Option<u32>, key: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = id else { return };
        if self.field(id, key).is_none_or(|now| now == text.trim()) {
            return;
        }
        if key == "sheet" {
            let old = self.field(id, key).unwrap_or_default();
            if let Err(why) = self.act(window, cx, |s| rename_sheet(&mut s.ed, &old, text.trim())) {
                self.said = Some(why.into());
            }
            return;
        }
        let symbol = self.stage.ed.sheet().part(id).map(|p| p.symbol.clone()).unwrap_or_default();
        let number = self.stage.ed.library().get(&symbol).and_then(|s| s.field(key)).is_some_and(|f| f.kind == FieldKind::Number);
        let text = if number { value::clean(text) } else { text.trim_end().to_string() };
        self.act(window, cx, |s| match key {
            "name" if text.trim().is_empty() => {}
            "text" => s.ed.set_text(id, &text),
            _ => s.ed.set(id, key, &text),
        });
    }

    /// The open sheet as a picture for documents.
    pub fn export_drawing(&mut self, dark: bool, cx: &mut Context<Self>) {
        let svg = solder_core::schematic::draw::svg(self.stage.ed.schematic(), self.stage.ed.sheet_index(), dark);
        cx.emit(Happened::Export { name: "schematic.svg", text: Cell::new(Some(gpui::Task::ready(Some(svg)))) });
    }
    /// What to buy, for a spreadsheet.
    pub fn export_parts(&mut self, cx: &mut Context<Self>) {
        let text = solder_core::shopping::spreadsheet(&solder_core::shopping::schematic(self.stage.ed.schematic()));
        cx.emit(Happened::Export { name: "parts.csv", text: Cell::new(Some(gpui::Task::ready(Some(text)))) });
    }
    pub fn export_netlist(&mut self, cx: &mut Context<Self>) {
        let text = self.stage.ed.netlist().text.clone();
        cx.emit(Happened::Export { name: "circuit.cir", text: Cell::new(Some(gpui::Task::ready(Some(text)))) });
    }

    // ---- Mistakes ----

    /// The mistakes on the open sheet.
    pub fn findings(&mut self) -> Vec<Finding> {
        let sheet = self.stage.ed.sheet_index();
        self.stage.ed.findings().iter().filter(|f| f.sheet == sheet).cloned().collect()
    }
    /// What is wrong with the thing under the pointer.
    pub fn trouble_here(&mut self) -> Vec<(Severity, String)> {
        let Some(hit) = self.stage.hover else { return Vec::new() };
        let near = |f: &Finding| f.ids.contains(&hit.id()) || matches!(hit, Hit::Pin { at, .. } if f.at == Some(at));
        self.findings().into_iter().filter(near).map(|f| (f.severity, f.message)).collect()
    }
    /// Shows where a mistake is.
    pub fn go_to(&mut self, f: &Finding, window: &mut Window, cx: &mut Context<Self>) {
        self.act(window, cx, |s| {
            if s.ed.sheet_index() != f.sheet {
                s.open(f.sheet);
            }
            s.ed.selection = f.ids.iter().copied().collect();
            match f.at {
                Some(p) => s.camera.reveal((p.x as f32, p.y as f32), s.size),
                None => s.reveal(),
            }
        });
    }
}

/// Gives a sheet another name, also where it is used.
fn rename_sheet(ed: &mut Editor, old: &str, new: &str) -> Result<(), String> {
    if new.is_empty() || new.contains(|c: char| c.is_whitespace() || "(){}=,;:".contains(c)) {
        return Err("The name of a sheet is one word of letters, digits and _".into());
    }
    let Some(ix) = ed.schematic().sheet_named(old) else { return Ok(()) };
    if ed.schematic().sheet_named(new).is_some_and(|i| i != ix) {
        return Err(format!("There is a sheet {new} already"));
    }
    ed.edit(|s| {
        s.sheets[ix].name = new.into();
        for p in s.sheets.iter_mut().flat_map(|s| &mut s.parts) {
            if p.symbol.strip_prefix("sheet:").is_some_and(|n| n.eq_ignore_ascii_case(old)) {
                p.symbol = format!("sheet:{new}");
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::schematic::{Part, Sheet};

    #[test]
    fn a_sheet_keeps_its_parts_when_it_is_renamed() {
        let mut ed = Editor::new(Schematic::default());
        ed.edit(|s| s.sheets.push(Sheet::named("a")));
        ed.place(Part { symbol: "sheet:a".into(), name: "X1".into(), ..Part::default() });
        rename_sheet(&mut ed, "a", "filter").unwrap();
        assert_eq!((ed.sheet().parts[0].symbol.as_str(), ed.schematic().sheets[1].name.as_str()), ("sheet:filter", "filter"));
        assert!(rename_sheet(&mut ed, "filter", "two words").is_err());
        assert!(rename_sheet(&mut ed, "filter", "main").unwrap_err().contains("already"));
        assert!(ed.undo());
        assert_eq!(ed.schematic().sheets[1].name, "a");
    }
}
