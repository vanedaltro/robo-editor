//! Sliders for values marked `// @tune`, as beside the plot of the desktop app.

use crate::app::{App, Connection, Tone, select};
use crate::canvas::queue;
use crate::view::{BLUE, COPPER, DIM, SILK, YELLOW};
use anyhow::Result;
use solder_core::tune::{self, Param};
use std::cell::Cell;
use std::ops::Range;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetInput};
use termite::{Color, KeySymbol, Modifiers, PointerButton, PointerKind, Rect, Session, Size};

/// Fine steps in one coarse step.
const COARSE: f64 = 10.;

/// A tunable value and where its slider stands.
#[derive(Clone)]
pub struct Knob {
    pub param: Param,
    pub live: f64,
}

/// The mounted list of sliders.
#[derive(Default)]
pub struct Sliders {
    pub knobs: Vec<Knob>,
    pub at: usize,
    pub inputs: Vec<WidgetInput>,
    top: Cell<usize>,
    size: Cell<(u16, u16)>,
}

impl Sliders {
    /// Columns of the bar.
    fn bar(width: u16) -> Range<u16> {
        let start = 17.min(width / 3);
        start..width.saturating_sub(36).max(start + 5).min(width.max(start))
    }

    /// The slider at a cell, and how far along the bar it is.
    fn hit(&self, column: u16, row: u16) -> Option<(usize, f64)> {
        let ix = self.top.get() + row as usize;
        let bar = Self::bar(self.size.get().0);
        let share = column.saturating_sub(bar.start) as f64 / (bar.len().max(2) - 1) as f64;
        (ix < self.knobs.len()).then_some((ix, if column < bar.start { -1. } else { share.min(1.) }))
    }
}

impl CustomWidget for Sliders {
    fn type_name(&self) -> &str {
        "sliders"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        self.size.set((area.width, area.height));
        let height = area.height as usize;
        if height == 0 {
            return;
        }
        let top = self.top.get().min(self.at).max((self.at + 1).saturating_sub(height)).min(self.knobs.len().saturating_sub(height));
        self.top.set(top);
        let ink = |c: Color| CellStyle::new().fg(c);
        let bar = Self::bar(area.width);
        for (i, k) in self.knobs.iter().enumerate().skip(top).take(height) {
            let p = &k.param;
            let y = area.y + (i - top) as i32;
            let here = i == self.at;
            if here && context.focused() {
                buf.set_style(Rect::new(area.x, y, area.width, 1), CellStyle::new().bg(Color::Rgb(0x16, 0x26, 0x1f)));
            }
            buf.set_stringn(area.x, y, if here { "▸" } else { " " }, 1, ink(COPPER));
            buf.set_stringn(area.x + 1, y, &p.name, (bar.start as usize).saturating_sub(2), if here { ink(SILK).bold() } else { ink(SILK) });
            let last = bar.len().max(1) as i32 - 1;
            let thumb = ((k.live - p.min) / (p.max - p.min) * last as f64).round().clamp(0., last as f64) as i32;
            for x in 0..bar.len() as i32 {
                let (glyph, color) = match x.cmp(&thumb) {
                    std::cmp::Ordering::Less => ("━", COPPER),
                    std::cmp::Ordering::Equal => ("●", if here { SILK } else { COPPER }),
                    std::cmp::Ordering::Greater => ("─", DIM),
                };
                buf.set_stringn(area.x + bar.start as i32 + x, y, glyph, 1, ink(color));
            }
            let after = area.x + bar.end as i32 + 1;
            let room = area.width.saturating_sub(bar.end + 1) as usize;
            let changed = k.live != p.value;
            buf.set_stringn(after, y, &p.format(k.live), room, ink(if changed { YELLOW } else { BLUE }).bold());
            let note = if changed { format!("in the code: {}", p.format(p.value)) } else { format!("{} to {}", p.format(p.min), p.format(p.max)) };
            // Beside the value, not over its last digits.
            let gap = 11.max(p.format(k.live).len() + 1);
            buf.set_stringn(after + gap as i32, y, &note, room.saturating_sub(gap), ink(DIM));
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 1), Size::new(80, self.knobs.len().max(1) as u16))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        // Escape goes back to the editor, as in the other panels.
        if matches!(event, WidgetInput::Paste { .. } | WidgetInput::Text { .. }) {
            return EventResult::Ignored;
        }
        queue(&mut self.inputs, event, false, context)
    }

    fn accessibility(&self) -> Accessibility {
        let now = self.knobs.get(self.at).map(|k| k.param.command(k.live)).unwrap_or_default();
        Accessibility::new(termite::accessibility::Role::Slider).label("Tuning").value(now)
    }
}

impl App {
    /// Keeps the sliders of values that are still in the code.
    pub fn set_params(&mut self, params: Vec<Param>) {
        let mut old = std::mem::take(&mut self.knobs);
        for param in params {
            let same = |k: &Knob| {
                let p = &k.param;
                (&p.name, &p.path, p.min, p.max, p.step) == (&param.name, &param.path, param.min, param.max, param.step)
            };
            let mut live = param.value;
            if let Some(ix) = old.iter().position(same) {
                let k = old.remove(ix);
                // Only a change in the code wins over the slider.
                if k.param.value == param.value {
                    live = k.live;
                }
            }
            self.knobs.push(Knob { param, live });
        }
        self.knob = self.knob.min(self.knobs.len().saturating_sub(1));
    }

    fn send_tuning(&mut self, command: &str) -> bool {
        match &self.link {
            Some(Connection::Serial(l)) => l.send(command),
            Some(Connection::Simulation(s)) => s.send(command),
            None => return false,
        }
        true
    }

    /// Moves a slider and sends its value, if that changed.
    pub fn set_knob(&mut self, ix: usize, value: f64) {
        let Some(k) = self.knobs.get_mut(ix) else { return };
        let p = &k.param;
        // The value in the code may lie outside the slider's range.
        let value = if value == p.value { value } else { value.clamp(p.min, p.max) };
        // Through text, so the code, the board and the slider agree on the digits.
        let live = p.format(value).parse().unwrap_or(value);
        if live == k.live {
            return;
        }
        k.live = live;
        let command = p.command(live);
        if !self.send_tuning(&command) {
            self.say("Nothing is connected, so the value waits here. Once the board runs, a sends all of them.", Tone::Hint);
        }
    }

    /// Goes to the next mark of the slider in a direction.
    fn step_knob(&mut self, steps: f64) {
        let Some(k) = self.knobs.get(self.knob) else { return };
        let p = &k.param;
        let mark = (k.live - p.min) / p.step;
        // From between two marks, the first step only reaches the nearest one.
        let near = mark.round();
        let from = if (mark - near).abs() < 1e-6 { near } else if steps > 0. { mark.floor() } else { mark.ceil() };
        self.set_knob(self.knob, p.min + (from + steps) * p.step);
    }

    /// Sends every value, for a board that restarted with older ones.
    fn send_all_tuning(&mut self) {
        let commands: Vec<String> = self.knobs.iter().map(|k| k.param.command(k.live)).collect();
        if commands.iter().all(|c| self.send_tuning(c)) {
            self.say(format!("Sent {}", commands.join(", ")), Tone::Success);
        } else {
            self.say("Connect a board or start the simulation first.", Tone::Hint);
        }
    }

    /// Writes a slider's value into the source, as an ordinary undoable edit.
    fn write_knob(&mut self, session: &mut Session) -> Result<()> {
        let Some(k) = self.knobs.get(self.knob) else { return Ok(()) };
        let (path, name, line, value) = (k.param.path.clone(), k.param.name.clone(), k.param.line, k.live);
        let text = k.param.format(value);
        let file = self.relative(&path);
        if !self.bring_up(&path, session) {
            return Ok(());
        }
        let key = self.next_key + 1;
        let b = &mut self.buffers[self.active];
        let source = b.editor.value().to_string();
        match tune::write_back(&source, &name, line, value) {
            None => self.say(format!("{name} is no longer in the code."), Tone::Error),
            Some((range, new)) if source[range.clone()] == new => self.say(format!("{file} already says {name} = {text}."), Tone::Hint),
            Some((range, new)) => {
                select(&mut b.editor, range);
                b.editor.insert(&new);
                let dirty = b.editor.value() != b.saved;
                // A mounted editor keeps its own text, so show it as a new one.
                b.key = key;
                self.next_key = key;
                self.edited(self.active, dirty);
                self.say(format!("Wrote {name} = {text} to {file}. Esc, then Ctrl+Z undoes it; Ctrl+S saves."), Tone::Success);
            }
        }
        self.show(session)
    }

    /// Everything the sliders received since the last call.
    pub fn slider_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.sliders.update(|s| std::mem::take(&mut s.inputs)) {
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.slider_key(key, modifiers, session)?,
                WidgetInput::Pointer { column, row, kind, modifiers } => {
                    let hit = self.sliders.read(|s| s.hit(column, row));
                    match kind {
                        PointerKind::Down(PointerButton::Left) | PointerKind::Drag(PointerButton::Left) => {
                            let Some((ix, share)) = hit else { continue };
                            // A drag that slips to another row still moves the slider it began on.
                            let ix = if matches!(kind, PointerKind::Down(_)) { ix } else { self.knob };
                            self.knob = ix;
                            if let Some(k) = self.knobs.get(ix).filter(|_| share >= 0.) {
                                let p = &k.param;
                                let steps = (share * (p.max - p.min) / p.step).round();
                                self.set_knob(ix, p.min + steps * p.step);
                            }
                        }
                        PointerKind::Wheel { y, .. } => {
                            if let Some((ix, _)) = hit {
                                self.knob = ix;
                                self.step_knob(-y.signum() as f64 * if modifiers.shift { COARSE } else { 1. });
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn slider_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        self.status = None;
        let step = if modifiers.shift { COARSE } else { 1. };
        let last = self.knobs.len().saturating_sub(1);
        match key {
            KeySymbol::Up => self.knob = self.knob.saturating_sub(1),
            KeySymbol::Down => self.knob = (self.knob + 1).min(last),
            KeySymbol::Left | KeySymbol::Character('-') => self.step_knob(-step),
            KeySymbol::Right | KeySymbol::Character('+' | '=') => self.step_knob(if key == KeySymbol::Right { step } else { 1. }),
            KeySymbol::PageDown => self.step_knob(-COARSE),
            KeySymbol::PageUp => self.step_knob(COARSE),
            KeySymbol::Home => self.set_knob(self.knob, f64::MIN),
            KeySymbol::End => self.set_knob(self.knob, f64::MAX),
            KeySymbol::Character('a' | 'A') => self.send_all_tuning(),
            KeySymbol::Character('r' | 'R') => {
                if let Some(k) = self.knobs.get(self.knob) {
                    self.set_knob(self.knob, k.param.value);
                }
            }
            KeySymbol::Character('w' | 'W') if !modifiers.control => self.write_knob(session)?,
            KeySymbol::Enter => self.write_knob(session)?,
            _ => {}
        }
        Ok(())
    }
}
