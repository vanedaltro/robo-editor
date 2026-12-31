//! Goes back in a simulation: the circuit, the displays, the pins, the world and the plot as
//! they were then. The simulation itself runs on meanwhile, and what it does goes on the tape.

use crate::app::{App, Connection, Tone, View};
use crate::canvas::queue;
use crate::view::{COPPER, DIM, SILK, TIME};
use anyhow::Result;
use solder_core::engine::Frame;
use solder_core::live;
use solder_core::rewind::Tape;
use std::cell::Cell;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetHandle, WidgetInput};
use termite::{Color, KeySymbol, Modifiers, PointerButton, PointerKind, Rect, Session, Size};

pub struct Rewind {
    pub tape: Tape,
    /// The moment on screen, in seconds, while it is not the present.
    pub back: Option<f64>,
    pub bar: WidgetHandle<Bar>,
}

impl Default for Rewind {
    fn default() -> Self {
        Self { tape: Tape::default(), back: None, bar: WidgetHandle::new(Bar::default()) }
    }
}

impl Rewind {
    /// For a new simulation or connection.
    pub fn clear(&mut self) {
        self.tape.clear();
        self.back = None;
    }

    /// The first and the last moment, once there is something to go back to.
    pub fn span(&self) -> Option<(f64, f64)> {
        self.tape.span().filter(|s| s.1 - s.0 > 0.5)
    }

    /// The sketch's variables at the moment on screen, and whether each had just changed.
    pub fn values(&self) -> Vec<(String, f64, bool)> {
        let Some((m, back)) = self.back.and_then(|t| Some((self.tape.at(t)?, t))) else { return Vec::new() };
        let earlier = self.tape.beside(back, -1).and_then(|t| self.tape.at(t));
        let before = |i: usize| earlier.and_then(|e| e.frame.values.get(i)).map(|v| v.1);
        m.frame.values.iter().enumerate().map(|(i, (name, v))| (name.to_string(), *v, before(i).is_some_and(|b| b != *v))).collect()
    }
}

/// The mounted time bar. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Bar {
    pub span: (f64, f64),
    pub back: Option<f64>,
    pub inputs: Vec<WidgetInput>,
    /// Where the line begins, and its cells.
    track: Cell<(u16, u16)>,
}

const LABEL: u16 = 14;
const CLOCK: u16 = 20;

impl Bar {
    /// How far along the line a column is.
    fn share(&self, column: u16) -> f64 {
        let (from, cells) = self.track.get();
        (f64::from(column.saturating_sub(from)) / f64::from(cells.max(2) - 1)).min(1.)
    }
}

impl CustomWidget for Bar {
    fn type_name(&self) -> &str {
        "time"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        if area.height == 0 {
            return;
        }
        let ink = |c: Color| CellStyle::new().fg(c);
        let past = self.back.is_some();
        // In a narrow terminal the line matters more than its name.
        let label = if area.width >= 60 { LABEL } else { 1 };
        let cells = area.width.saturating_sub(label + CLOCK);
        self.track.set((label, cells));
        if context.focused() {
            buf.set_style(area, CellStyle::new().bg(Color::Rgb(0x16, 0x26, 0x1f)));
        }
        buf.set_stringn(area.x, area.y, if past { " Looking back" } else { " Alt+Z Rewind" }, label as usize, ink(if past { COPPER } else { DIM }));
        let (first, last) = self.span;
        let share = self.back.map_or(1., |t| (t - first) / (last - first).max(1e-9));
        let handle = (share * f64::from(cells.max(1) - 1)).round() as i32;
        for x in 0..i32::from(cells) {
            let (glyph, color) = match x.cmp(&handle) {
                std::cmp::Ordering::Less => ("━", if past { COPPER } else { DIM }),
                std::cmp::Ordering::Equal => ("●", if past { COPPER } else { SILK }),
                std::cmp::Ordering::Greater => ("─", DIM),
            };
            buf.set_stringn(area.x + i32::from(label) + x, area.y, glyph, 1, ink(color));
        }
        let clock = format!("{:>8.2} of {last:.1} s", self.back.unwrap_or(last));
        buf.set_stringn(area.x + i32::from(label + cells), area.y, &clock, CLOCK as usize, ink(if past { SILK } else { DIM }));
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 1), Size::new(80, 1))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        if matches!(event, WidgetInput::Paste { .. } | WidgetInput::Text { .. }) {
            return EventResult::Ignored;
        }
        queue(&mut self.inputs, event, false, context)
    }

    fn accessibility(&self) -> Accessibility {
        let now = self.back.map_or("now".into(), |t| format!("{t:.2} s"));
        Accessibility::new(termite::accessibility::Role::Slider).label("Rewind").value(now)
    }
}

impl App {
    fn simulates(&self) -> bool {
        matches!(self.link, Some(Connection::Simulation(_)))
    }

    /// Whether the time bar is on screen. A schematic has the whole height.
    pub fn has_time_bar(&self) -> bool {
        self.view != View::Schematic && self.rewind.span().is_some()
    }

    /// What the simulation does now, also while an earlier moment is on screen.
    pub fn present(&self) -> Option<&Frame> {
        match (self.rewind.back, self.rewind.tape.span()) {
            (Some(_), Some((_, last))) => self.rewind.tape.at(last).map(|m| &m.frame),
            _ => self.frame.as_ref(),
        }
    }

    /// Takes in what the simulation shows now.
    pub fn on_frame(&mut self, at: f64, frame: Frame) {
        self.rewind.tape.push(at, frame.clone());
        if self.rewind.back.is_none() {
            self.pins = live::from_simulation(&frame, self.project.board);
            self.frame = Some(frame);
            self.robot_moved();
        }
    }

    /// Goes to the time bar.
    pub fn go_to_time(&mut self, session: &mut Session) -> Result<()> {
        if self.view == View::Schematic {
            self.say("The time bar is beside the code, the circuit and the world. Alt+C goes back to them.", Tone::Hint);
        } else if !self.has_time_bar() {
            self.say("F5 starts a simulation. After that you can go back in it.", Tone::Hint);
        } else {
            self.finish_move();
            self.prompt = None;
            self.say("The arrows go back in the simulation. The Values panel shows the variables of that moment.", Tone::Hint);
            self.show(session)?;
            session.focus(TIME)?;
        }
        Ok(())
    }

    /// Shows a moment, or the present again.
    pub fn look_back(&mut self, time: Option<f64>) {
        let Some((first, last)) = self.rewind.tape.span() else { return };
        self.rewind.back = time.map(|t| t.clamp(first, last));
        if time.is_none() && !self.simulates() {
            // The present is that nothing runs.
            self.frame = None;
            self.pins.clear();
            return self.recall_trail(last);
        }
        let at = self.rewind.back.unwrap_or(last);
        let Some(frame) = self.rewind.tape.at(at).map(|m| m.frame.clone()) else { return };
        self.pins = live::from_simulation(&frame, self.project.board);
        self.frame = Some(frame);
        self.recall_trail(at);
    }

    /// When the simulation ends. What is on the tape can still be looked at.
    pub fn leave_past(&mut self) {
        if self.rewind.back.take().is_some() && let Some((_, last)) = self.rewind.tape.span() {
            self.recall_trail(last);
        }
    }

    /// After the last moment comes the present, as long as there is one.
    fn go_to_moment(&mut self, time: f64) {
        let last = self.rewind.tape.span().map_or(0., |s| s.1);
        self.look_back((time < last || !self.simulates()).then_some(time));
    }

    fn step_time(&mut self, steps: isize) {
        let from = self.rewind.back.unwrap_or(f64::MAX);
        if let Some(to) = self.rewind.tape.beside(from, steps) {
            self.go_to_moment(to);
        }
    }

    fn jump_time(&mut self, seconds: f64) {
        if let Some((_, last)) = self.rewind.tape.span() {
            self.go_to_moment(self.rewind.back.unwrap_or(last) + seconds);
        }
    }

    /// Everything the time bar received since the last call.
    pub fn time_input(&mut self) {
        for input in self.rewind.bar.update(|b| std::mem::take(&mut b.inputs)) {
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.time_key(key, modifiers),
                WidgetInput::Pointer { column, kind, .. } => match kind {
                    PointerKind::Down(PointerButton::Left) | PointerKind::Drag(PointerButton::Left) => {
                        let (share, (first, last)) = self.rewind.bar.read(|b| (b.share(column), b.span));
                        self.status = None;
                        // The bar was drawn a little earlier, so its end is where the present was.
                        self.go_to_moment(if share >= 1. { f64::MAX } else { first + share * (last - first) });
                    }
                    PointerKind::Wheel { y, .. } => self.step_time(-(y.signum() as isize)),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn time_key(&mut self, key: KeySymbol, modifiers: Modifiers) {
        self.status = None;
        match key {
            KeySymbol::Left if modifiers.shift => self.jump_time(-1.),
            KeySymbol::Right if modifiers.shift => self.jump_time(1.),
            KeySymbol::Left => self.step_time(-1),
            KeySymbol::Right => self.step_time(1),
            KeySymbol::PageUp => self.jump_time(-10.),
            KeySymbol::PageDown => self.jump_time(10.),
            KeySymbol::Home => self.look_back(Some(0.)),
            KeySymbol::End => self.go_to_moment(f64::MAX),
            KeySymbol::Character('n' | 'N') => self.look_back(None),
            _ => {}
        }
    }

    pub fn time_hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut keys = vec![("←→", "One moment"), ("Shift+←→", "One second"), ("Home", "Start")];
        match self.simulates() {
            true => keys.push(("n", "Now")),
            false => keys.extend([("End", "Last moment"), ("n", "Close")]),
        }
        keys.extend([("Esc", if self.view == View::Code { "Editor" } else { "Above" }), ("F6", "Panel"), ("F5", crate::view::simulate(self).unwrap_or_default())]);
        keys
    }
}
