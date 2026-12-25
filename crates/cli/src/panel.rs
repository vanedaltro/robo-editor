//! The Scope panel of the editor: signals of the running simulation, lane by lane.

use crate::app::{App, Connection, Prompt, Tone};
use crate::canvas::queue;
use crate::scope::{channel, untriggered, usual_points};
use crate::traces::{analog_rows, analog_text, column, digital_rows, digital_text, parse_point, point_name, time_text};
use crate::view::{self, COPPER, CURVES, DIM, SILK, YELLOW};
use anyhow::Result;
use solder_core::capture::{Capture, Mode, Ns, Slope, Source, Status, Trigger, When};
use solder_core::scope::Point;
use std::cell::Cell;
use std::sync::{Arc, Mutex};
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetHandle, WidgetInput};
use termite::{Color, KeySymbol, PointerButton, PointerKind, Rect, Session, Size};

/// More lanes would leave no room for their names.
const MOST: usize = 8;
const SPANS: [Ns; 13] = [
    100_000, 200_000, 500_000, 1_000_000, 2_000_000, 5_000_000, 10_000_000, 20_000_000, 50_000_000,
    100_000_000, 200_000_000, 500_000_000, 1_000_000_000,
];

/// What the user chose. It stays when the simulation ends.
pub struct Scope {
    pub points: Vec<Point>,
    /// The user chose the points, so they no longer follow the code.
    chosen: bool,
    pub at: usize,
    /// Index into `SPANS`.
    span: usize,
    /// The point that triggers, the direction and the level in volts.
    pub trigger: Option<(Point, Slope, f64)>,
    single: bool,
    /// Kept after the end, so the last picture can still be read.
    pub recording: Option<Arc<Mutex<Capture>>>,
    pub traces: WidgetHandle<Traces>,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            chosen: false,
            at: 0,
            span: 9,
            trigger: None,
            single: false,
            recording: None,
            traces: WidgetHandle::new(Traces::default()),
        }
    }
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Traces {
    recording: Option<Arc<Mutex<Capture>>>,
    /// Name and channel of each lane.
    lanes: Vec<(String, Source)>,
    at: usize,
    head: String,
    inputs: Vec<WidgetInput>,
    top: Cell<usize>,
    /// Rows of one lane, as last drawn.
    tall: Cell<usize>,
}

impl App {
    /// Follows the running simulation and the circuit. Runs before each frame.
    pub fn follow_probes(&mut self) {
        let before = self.scope.points.clone();
        if !self.scope.chosen {
            self.scope.points = usual_points(&self.report, 4);
        }
        if let Some(c) = &self.circuit {
            self.scope.points.retain(|p| if let Point::Volts(e) = p { c.part(e.part).is_some() } else { true });
        }
        if self.scope.points != before {
            self.place_probes();
        }
        if let Some(Connection::Simulation(s)) = &self.link {
            self.scope.recording = Some(s.recording());
            self.arm();
        }
    }

    /// Puts the probes on the circuit, which starts a new recording.
    pub fn place_probes(&mut self) {
        let s = &mut self.scope;
        s.at = s.at.min(s.points.len().saturating_sub(1));
        s.trigger = s.trigger.filter(|t| s.points.contains(&t.0));
        s.single &= s.trigger.is_some();
        // The old recording has other channels than the lanes now.
        s.recording = None;
        if let Some(Connection::Simulation(sim)) = &self.link {
            sim.set_probes(s.points.clone());
            s.recording = Some(sim.recording());
        }
        self.arm();
    }

    /// Hands time and trigger to the recording, if they are not what it has.
    fn arm(&self) {
        let s = &self.scope;
        let Some(recording) = &s.recording else { return };
        let source = s.trigger.and_then(|(p, ..)| s.points.iter().position(|q| *q == p)).map(|ix| channel(&s.points, ix));
        let trigger = match (s.trigger, source) {
            (Some((_, slope, level)), Some(source)) => Trigger {
                source,
                when: When::Edge(slope),
                mode: if s.single { Mode::Single } else { Mode::Auto },
                level,
                pre: 0.2,
                ..Trigger::default()
            },
            _ => untriggered(),
        };
        let mut c = recording.lock().unwrap();
        if c.span() != SPANS[s.span] {
            c.set_span(SPANS[s.span]);
        }
        if *c.trigger() != trigger {
            c.set_trigger(trigger);
        }
    }

    pub fn add_probe(&mut self, text: &str) -> bool {
        let Some(c) = &self.circuit else {
            self.say(self.sheet.unreadable.clone(), Tone::Error);
            return false;
        };
        let point = match parse_point(text, false, c, self.project.board) {
            Ok(p) => p,
            Err(why) => {
                self.say(why, Tone::Hint);
                return false;
            }
        };
        self.status = None;
        let s = &mut self.scope;
        s.chosen = true;
        if let Some(ix) = s.points.iter().position(|p| *p == point) {
            s.at = ix;
        } else if s.points.len() == MOST {
            self.say(format!("The panel shows up to {MOST} signals. d removes one."), Tone::Hint);
        } else {
            s.points.push(point);
            s.at = s.points.len() - 1;
            self.place_probes();
        }
        true
    }

    /// Hands the view what it shows next.
    pub fn show_scope(&self) {
        let s = &self.scope;
        let names: Vec<String> = s.points.iter().map(|p| point_name(*p, self.circuit.as_ref(), self.project.board)).collect();
        let running = matches!(self.link, Some(Connection::Simulation(_)));
        let now = s.recording.as_ref().map(|r| {
            let c = r.lock().unwrap();
            (c.status(), c.view().map(|v| v.to - v.from))
        });
        let status = now.map(|n| n.0);
        // A held picture keeps the time it was taken with.
        let shown = now.and_then(|n| n.1).unwrap_or(SPANS[s.span]);
        let next = if shown == SPANS[s.span] { String::new() } else { format!(", then {}", time_text(SPANS[s.span])) };
        let state = match status {
            _ if s.points.is_empty() => "a adds a signal, such as 4 or LED A",
            None => "F5 starts the simulation, whose signals show here",
            Some(_) if !running => "the simulation ended, this is the last picture",
            Some(Status::Stopped) => "stopped, Space goes on",
            Some(Status::Waiting) => "waiting for the trigger",
            Some(Status::Filling) => "triggered, filling",
            Some(Status::Rolling) if s.trigger.is_some() => "no trigger yet, newest data",
            Some(Status::Rolling) => "newest data",
        };
        let trigger = s.trigger.map_or("no trigger".into(), |(p, slope, level)| {
            let way = match slope {
                Slope::Rising => "rising",
                Slope::Falling => "falling",
                Slope::Either => "changing",
            };
            let volts = if matches!(p, Point::Volts(_)) { format!(" through {level:.2} V") } else { String::new() };
            format!("trigger: {} {way}{volts}{}", point_name(p, self.circuit.as_ref(), self.project.board), if s.single { ", once" } else { "" })
        });
        s.traces.update(|v| {
            v.recording = s.recording.clone();
            v.lanes = names.into_iter().enumerate().map(|(i, n)| (n, channel(&s.points, i))).collect();
            v.at = s.at;
            v.head = format!("{}{next} | {trigger} | {state}", time_text(shown));
        });
    }

    pub fn scope_hints(&self) -> Vec<(&'static str, &'static str)> {
        let s = &self.scope;
        let mut keys = vec![("a", "Add signal")];
        if !s.points.is_empty() {
            keys.extend([("↑↓", "Choose"), ("←→", "Time"), ("t", "Trigger"), ("d", "Remove")]);
            if matches!(s.trigger, Some((Point::Volts(_), ..))) {
                keys.push(("+ -", "Level"));
            }
            if matches!(self.link, Some(Connection::Simulation(_))) {
                let running = s.recording.as_ref().is_none_or(|r| r.lock().unwrap().is_running());
                keys.push(("Space", if running { "Hold" } else { "Go on" }));
                if s.trigger.is_some() {
                    keys.push(("s", "Once"));
                }
            }
        }
        keys.extend(view::simulate(self).map(|what| ("F5", what)));
        keys.extend([("Esc", "Editor"), ("F6", "Panel")]);
        keys
    }

    /// Everything the panel received since the last call.
    pub fn scope_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.scope.traces.update(|v| std::mem::take(&mut v.inputs)) {
            match input {
                WidgetInput::Key { key, .. } => self.scope_key(key, session)?,
                WidgetInput::Pointer { row, kind: PointerKind::Down(PointerButton::Left), .. } => {
                    let ix = self.scope.traces.read(|v| v.top.get() + (row as usize).saturating_sub(1) / v.tall.get().max(1));
                    self.scope.at = ix.min(self.scope.points.len().saturating_sub(1));
                }
                WidgetInput::Pointer { kind: PointerKind::Wheel { y, .. }, .. } => self.zoom(y.signum() as isize),
                _ => {}
            }
        }
        Ok(())
    }

    fn zoom(&mut self, by: isize) {
        self.scope.span = self.scope.span.saturating_add_signed(by).min(SPANS.len() - 1);
        self.arm();
    }

    fn scope_key(&mut self, key: KeySymbol, session: &mut Session) -> Result<()> {
        self.status = None;
        let running = matches!(self.link, Some(Connection::Simulation(_)));
        let here = self.scope.points.get(self.scope.at).copied();
        let s = &mut self.scope;
        match key {
            KeySymbol::Up => s.at = s.at.saturating_sub(1),
            KeySymbol::Down => s.at = (s.at + 1).min(s.points.len().saturating_sub(1)),
            KeySymbol::Left => self.zoom(-1),
            KeySymbol::Right => self.zoom(1),
            KeySymbol::Character('a' | 'A') => return self.ask(Prompt::Probe, session),
            KeySymbol::Character('d' | 'D') | KeySymbol::Delete if here.is_some() => {
                s.points.remove(s.at);
                s.chosen = true;
                self.place_probes();
            }
            // Rising, falling, then none. On another lane it starts over there.
            KeySymbol::Character('t' | 'T') => {
                let Some(p) = here else { return Ok(()) };
                s.trigger = match s.trigger {
                    Some((q, Slope::Rising, level)) if q == p => Some((p, Slope::Falling, level)),
                    Some((q, ..)) if q == p => None,
                    _ => Some((p, Slope::Rising, 1.65)),
                };
                s.single = false;
                self.go_on();
            }
            KeySymbol::Character(sign @ ('+' | '=' | '-')) => {
                if let Some((Point::Volts(_), _, level)) = &mut s.trigger {
                    let by = if sign == '-' { -0.1 } else { 0.1 };
                    *level = ((*level + by) * 100.).round() / 100.;
                    self.arm();
                }
            }
            KeySymbol::Character('s' | 'S') if running => {
                if s.trigger.is_none() {
                    self.say("Taking one picture needs a trigger. t sets one on this signal.", Tone::Hint);
                } else {
                    s.single = true;
                    self.go_on();
                }
            }
            KeySymbol::Character(' ') if running => {
                let recording = s.recording.clone();
                let stopped = recording.is_none_or(|r| {
                    let mut c = r.lock().unwrap();
                    let running = c.is_running();
                    if running {
                        c.stop();
                    }
                    !running
                });
                if stopped {
                    s.single = false;
                    self.go_on();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn go_on(&mut self) {
        self.arm();
        if let (Some(r), Some(Connection::Simulation(_))) = (&self.scope.recording, &self.link) {
            r.lock().unwrap().run();
        }
    }
}

impl CustomWidget for Traces {
    fn type_name(&self) -> &str {
        "scope"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        let (width, height) = (area.width as usize, area.height as usize);
        if height == 0 || width == 0 {
            return;
        }
        let ink = |c: Color| CellStyle::new().fg(c);
        buf.set_stringn(area.x, area.y, &self.head, width, ink(COPPER));
        let digital = |s: &Source| matches!(s, Source::Digital(_));
        // How sure the picture is matters more than its last row, unless there is only one.
        let foot = height >= 4 && !self.lanes.is_empty();
        let room = height - 1 - foot as usize;
        if foot {
            let text = if self.lanes.iter().all(|l| digital(&l.1)) {
                "Simulated. PWM edges are redrawn from duty and frequency."
            } else {
                "Simulated. Voltages at every pin change; PWM edges are redrawn."
            };
            buf.set_stringn(area.x, area.y + height as i32 - 1, text, width, ink(DIM));
        }
        if room == 0 || self.lanes.is_empty() {
            return;
        }
        let tall = (room / self.lanes.len()).clamp(1, 6);
        let fits = room / tall;
        let top = self.top.get().min(self.at).max((self.at + 1).saturating_sub(fits)).min(self.lanes.len().saturating_sub(fits));
        self.top.set(top);
        self.tall.set(tall);
        let names = 16.min(width / 3);
        // Measurements stand beside the trace, or give way to it.
        let aside = if width >= 90 { 36 } else if width >= 56 { 20 } else { 0 };
        let wide = width.saturating_sub(names + aside + 1);
        let capture = self.recording.as_ref().map(|r| r.lock().unwrap());
        let view = capture.as_ref().and_then(|c| c.view());
        for (i, (name, source)) in self.lanes.iter().enumerate().skip(top).take(fits) {
            let y = area.y + 1 + ((i - top) * tall) as i32;
            let here = i == self.at;
            if here && context.focused() {
                buf.set_style(Rect::new(area.x, y, area.width, tall as u16), CellStyle::new().bg(Color::Rgb(0x16, 0x26, 0x1f)));
            }
            let color = CURVES[i % CURVES.len()];
            buf.set_stringn(area.x, y, if here { "▸" } else { " " }, 1, ink(COPPER));
            buf.set_stringn(area.x + 1, y, name, names.saturating_sub(2), if here { ink(SILK).bold() } else { ink(color) });
            let Some(v) = view else { continue };
            let (rows, text) = match source {
                Source::Digital(n) => match v.channels.digital.get(*n) {
                    Some(c) => (digital_rows(c, v.from, v.to, wide, tall > 1), digital_text(c, v.from, v.to)),
                    None => continue,
                },
                Source::Analog(n) => match v.channels.analog.get(*n) {
                    Some(c) => (analog_rows(c, v.from, v.to, wide, tall), analog_text(c, v.from, v.to)),
                    None => continue,
                },
            };
            for (r, row) in rows.iter().enumerate() {
                buf.set_stringn(area.x + names as i32, y + r as i32, row, wide, ink(color));
            }
            if let Some(t) = v.trigger.filter(|_| wide > 0) {
                let x = area.x + (names + column(t, v.from, v.to, wide)) as i32;
                buf.set_style(Rect::new(x, y, 1, tall as u16), CellStyle::new().bg(DIM).fg(YELLOW));
            }
            if aside > 0 {
                // Whole measurements only, in as many rows as the lane has.
                let mut lines = vec![String::new()];
                for part in text.split(", ") {
                    let last = lines.last_mut().expect("never empty");
                    if last.is_empty() {
                        *last = part.into();
                    } else if last.chars().count() + part.chars().count() + 2 < aside {
                        *last += &format!(", {part}");
                    } else {
                        lines.push(part.into());
                    }
                }
                for (r, l) in lines.iter().take(tall).enumerate() {
                    buf.set_stringn(area.x + (names + wide + 1) as i32, y + r as i32, l, aside, ink(SILK));
                }
            }
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 2), Size::new(80, 10))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        // Ctrl+Z and Ctrl+Y mean nothing here, and Escape goes back to the editor.
        let control = matches!(event, WidgetInput::Key { modifiers, .. } if modifiers.control);
        if control || matches!(event, WidgetInput::Paste { .. } | WidgetInput::Text { .. }) {
            return EventResult::Ignored;
        }
        queue(&mut self.inputs, event, false, context)
    }

    fn accessibility(&self) -> Accessibility {
        let name = self.lanes.get(self.at).map(|l| l.0.as_str()).unwrap_or("no signal");
        Accessibility::default().label("Scope").value(format!("{name}. {}", self.head))
    }
}
