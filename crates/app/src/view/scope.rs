//! Draws the scope: signals on one time axis, their settings, and the set-up of
//! the second ESP32.

use super::bottom::empty;
use super::*;
use crate::instrument::Phase;
use crate::log::Tone;
use crate::scope::{
    COLUMNS, Channel, Feed, Fire, Grab, Layout, Look, Picture, Protocol, ROWS, Tip, Trace, axis_time, duration, grab, hertz, rounder, step,
    waits_for,
};
use crate::theme;
use gpui::{
    App, Bounds, CursorStyle, Hsla, MouseButton, PathBuilder, Pixels, Point, TextAlign, TextRun, canvas, fill, font, point, size,
};
use gpui_component::Selectable as _;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::capture::{Cursors, Ns, Status};
use solder_core::probe::{Divider, INPUT_LIMIT, SAFETY, When, wiring};

/// Pixels of one letter of the small mono text on the screen.
const LETTER: f32 = 6.;

/// Everything one paint of the screen needs.
struct Screen {
    layout: Layout,
    picture: Picture,
    channels: Vec<Channel>,
    colors: Vec<Hsla>,
    window: (Ns, Ns),
    selected: Option<u32>,
    /// Where the trigger is or will be, as a share of the width.
    mark: Option<f64>,
    /// Voltage of the trigger, with the channel it belongs to.
    level: Option<(usize, f64)>,
    cursors: Option<Cursors>,
    grid: Hsla,
    muted: Hsla,
    text: Hsla,
    danger: Hsla,
    warning: Hsla,
    panel: Hsla,
    accent: Hsla,
}

/// Draws in pixels from the corner of the screen.
struct Pen<'a> {
    window: &'a mut Window,
    cx: &'a mut App,
    origin: Point<Pixels>,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        self.origin + point(px(x), px(y))
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Hsla) {
        let q = fill(Bounds::new(self.at(x, y), size(px(w), px(h))), c);
        self.window.paint_quad(q);
    }
    fn dashes(&mut self, x: f32, y: f32, length: f32, across: bool, c: Hsla) {
        let mut d = 0.;
        while d < length {
            let l = (length - d).min(4.);
            if across { self.rect(x + d, y, l, 1., c) } else { self.rect(x, y + d, 1., l, c) }
            d += 7.;
        }
    }
    fn shape(&mut self, points: &[(f32, f32)], c: Hsla) {
        let points: Vec<_> = points.iter().map(|p| self.at(p.0, p.1)).collect();
        let mut path = PathBuilder::fill();
        path.add_polygon(&points, true);
        if let Ok(path) = path.build() {
            self.window.paint_path(path, c);
        }
    }
    fn line(&mut self, points: &[(f32, f32)], c: Hsla) {
        let mut path = PathBuilder::stroke(px(1.5));
        for (i, (x, y)) in points.iter().enumerate() {
            let at = self.at(*x, *y);
            if i == 0 { path.move_to(at) } else { path.line_to(at) }
        }
        if points.len() > 1 && let Ok(path) = path.build() {
            self.window.paint_path(path, c);
        }
    }
    fn text(&mut self, x: f32, y: f32, align: TextAlign, c: Hsla, text: String) {
        if text.is_empty() {
            return;
        }
        let run = TextRun { len: text.len(), font: font(MONO), color: c, background_color: None, underline: None, strikethrough: None };
        let line = self.window.text_system().shape_line(text.into(), px(10.), &[run], None);
        let shift = match align { TextAlign::Left => 0., TextAlign::Center => 0.5, TextAlign::Right => 1. };
        let at = self.at(x, y) - point(line.width() * shift, px(0.));
        let _ = line.paint(at, px(14.), TextAlign::Left, None, self.window, self.cx);
    }
    fn clipped(&mut self, x: f32, y: f32, w: f32, h: f32, draw: impl FnOnce(&mut Pen)) {
        let bounds = Bounds::new(self.at(x, y), size(px(w), px(h)));
        let origin = self.origin;
        let cx = &mut *self.cx;
        self.window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| draw(&mut Pen { window, cx, origin }));
    }
}

fn cut(text: &str, room: f32) -> String {
    let letters = (room / LETTER).max(1.) as usize;
    if text.chars().count() <= letters { text.into() } else { text.chars().take(letters - 1).chain(['…']).collect() }
}

impl Screen {
    fn x(&self, t: Ns) -> f32 {
        let (from, to) = self.window;
        self.layout.left + ((t - from) as f64 / (to - from).max(1) as f64) as f32 * self.layout.width
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let mut pen = Pen { window, cx, origin: bounds.origin };
        let l = &self.layout;
        let height = l.bottom - crate::scope::TOP;
        self.paint_grid(&mut pen);
        pen.clipped(l.left, 0., l.width, l.bottom, |pen| {
            for (from, to) in self.picture.blind.iter().filter(|b| b.1 >= self.window.0 && b.0 <= self.window.1) {
                let x = self.x(*from);
                pen.rect(x, crate::scope::TOP, (self.x(*to) - x).max(1.), height, self.warning.opacity(0.18));
            }
            let mut lane = 0;
            for (i, c) in self.channels.iter().enumerate() {
                let (trace, color) = (self.picture.traces.get(i).unwrap_or(&Trace::Nothing), self.colors[i]);
                if c.analog {
                    self.paint_volts(pen, c, trace, color);
                } else if let Some((top, h)) = l.lanes.get(lane) {
                    lane += 1;
                    self.paint_levels(pen, *top, *h, trace, color);
                }
            }
            self.paint_rows(pen);
            self.paint_marks(pen, height);
        });
    }

    fn paint_grid(&self, pen: &mut Pen) {
        let l = &self.layout;
        let (from, to) = self.window;
        let highest = (from - self.picture.zero).abs().max((to - self.picture.zero).abs()) as f64;
        for i in 0..=COLUMNS {
            let x = l.left + l.width * i as f32 / COLUMNS as f32;
            pen.rect(x, crate::scope::TOP, 1., l.bottom - crate::scope::TOP, self.grid.opacity(if i == 0 { 1. } else { 0.6 }));
            if i % 2 == 0 {
                let t = from + (to - from) / COLUMNS * i - self.picture.zero;
                let align = if i == COLUMNS { TextAlign::Right } else { TextAlign::Center };
                pen.text(x, l.bottom + 3., align, self.muted, axis_time(t as f64, highest, (to - from) as f64 / 5.));
            }
        }
        if let Some((top, bottom)) = l.volts {
            for i in 0..=ROWS as usize {
                let y = top + (bottom - top) * i as f32 / ROWS as f32;
                pen.rect(l.left, y, l.width, 1., self.grid.opacity(if i == ROWS as usize / 2 { 1. } else { 0.6 }));
            }
            if let Some(i) = self.channels.iter().position(|c| Some(c.id) == self.selected) {
                let c = &self.channels[i];
                let every = if bottom - top < 90. { 4 } else { 2 };
                for i in (0..=ROWS as usize).step_by(every) {
                    let y = top + (bottom - top) * i as f32 / ROWS as f32;
                    let volts = c.centre + (ROWS / 2. - i as f64) * c.per_div;
                    pen.text(l.left - 12., y - 7., TextAlign::Right, self.colors[self.index(c.id)], format!("{volts:.2} V"));
                }
            }
            // A pointer at the 0 V of each channel.
            for (i, c) in self.channels.iter().enumerate().filter(|(_, c)| c.analog) {
                let y = l.y_of(c, 0.);
                if (top..=bottom).contains(&y) {
                    pen.shape(&[(l.left - 9., y - 4.), (l.left - 1., y), (l.left - 9., y + 4.)], self.colors[i]);
                }
            }
        }
        for (i, (top, h)) in self.channels.iter().enumerate().filter(|(_, c)| !c.analog).map(|c| c.0).zip(&l.lanes) {
            pen.rect(l.left, top + h - 1., l.width, 1., self.grid.opacity(0.6));
            pen.text(l.left - 6., top + h / 2. - 7., TextAlign::Right, self.colors[i], cut(&self.channels[i].name, l.left - 8.));
        }
        for (row, (top, h)) in self.picture.rows.iter().zip(&l.rows) {
            pen.text(l.left - 6., top + h / 2. - 7., TextAlign::Right, self.muted, cut(&row.label, l.left - 8.));
        }
    }

    fn index(&self, id: u32) -> usize {
        self.channels.iter().position(|c| c.id == id).unwrap_or(0)
    }

    /// The left edge of a column of the picture, which may be older than the window.
    fn column(&self, i: usize, of: usize) -> f32 {
        let (a, b) = (self.x(self.picture.from), self.x(self.picture.to));
        a + (b - a) * i as f32 / of.max(1) as f32
    }

    fn paint_volts(&self, pen: &mut Pen, c: &Channel, trace: &Trace, color: Hsla) {
        let l = &self.layout;
        let Some((top, bottom)) = l.volts else { return };
        // Far outside the screen the exact place does not matter, and huge numbers draw badly.
        let y = |v: f64| l.y_of(c, v).clamp(top - 20., bottom + 20.);
        let points: Vec<(f32, f32)> = match trace {
            Trace::Line(samples) => samples.iter().map(|(t, v)| (self.x(*t).clamp(-1e4, 1e5), y(*v))).collect(),
            Trace::Columns(columns) => {
                let filled = columns.iter().enumerate().filter_map(|(i, c)| Some((i, c.as_ref()?)));
                filled.flat_map(|(i, c)| {
                    let x = self.column(i, columns.len());
                    let steep = c.min != c.max;
                    let all = [c.first, c.min, c.max, c.last].map(|v| (x, y(v)));
                    if steep { all.to_vec() } else { all[..1].to_vec() }
                }).collect()
            }
            _ => return,
        };
        pen.clipped(l.left, top, l.width, bottom - top, |pen| {
            pen.line(&points, color);
            // With room between them, the samples themselves are worth seeing.
            if matches!(trace, Trace::Line(s) if s.len() as f32 * 10. < l.width) {
                points.iter().for_each(|(x, y)| pen.rect(x - 1.5, y - 1.5, 3., 3., color));
            }
        });
    }

    fn paint_levels(&self, pen: &mut Pen, top: f32, h: f32, trace: &Trace, color: Hsla) {
        let Trace::Levels(cells) = trace else { return };
        let (high, low) = (top + 4., top + h - 6.);
        let n = cells.len();
        let mut i = 0;
        while i < n {
            let (c, start) = (cells[i], i);
            i += 1;
            while i < n && c.edges != 1 && cells[i].edges != 1 && (cells[i].edges > 1) == (c.edges > 1) && cells[i].level == c.level {
                i += 1;
            }
            let (x, w) = (self.column(start, n), self.column(i, n) - self.column(start, n));
            let Some(level) = c.level else { continue };
            if c.edges > 1 {
                // More changes than pixels: a filled block says so without inventing any.
                pen.rect(x, high, w, low - high + 1.5, color.opacity(0.5));
                continue;
            }
            if level {
                pen.rect(x, high, w, low - high, color.opacity(0.14));
            }
            pen.rect(x, if level { high } else { low }, w, 1.5, color);
            if c.edges == 1 {
                pen.rect(x, high, 1.5, low - high + 1.5, color);
            }
        }
    }

    fn paint_rows(&self, pen: &mut Pen) {
        for (row, (top, h)) in self.picture.rows.iter().zip(&self.layout.rows) {
            for t in &row.tags {
                let (a, b) = (self.x(t.from), self.x(t.to));
                let w = (b - a).max(2.);
                let color = match t.look {
                    Look::Good => self.accent,
                    Look::Error => self.danger,
                    Look::Unsure | Look::Packed => self.muted,
                };
                pen.rect(a, top + 2., w, h - 4., color.opacity(0.28));
                pen.rect(a, top + 2., 1., h - 4., color);
                if t.look != Look::Packed && w > LETTER * 2. {
                    // The text stays in sight while its block is partly outside.
                    let (a, b) = (a.max(self.layout.left), b.min(self.layout.left + self.layout.width));
                    let text = cut(&t.text, b - a - 4.);
                    if text != "…" {
                        pen.text((a + b) / 2., top + h / 2. - 7., TextAlign::Center, self.text, text);
                    }
                }
            }
        }
    }

    fn paint_marks(&self, pen: &mut Pen, height: f32) {
        let (l, top) = (&self.layout, crate::scope::TOP);
        if let Some(share) = self.mark.filter(|s| (0. ..=1.).contains(s)) {
            let x = l.left + share as f32 * l.width;
            pen.dashes(x, top, height, false, self.warning.opacity(0.7));
            pen.shape(&[(x - 6., 2.), (x + 6., 2.), (x, top - 1.)], self.warning);
        }
        if let (Some((ix, volts)), Some((a, b))) = (self.level, l.volts) {
            let y = l.y_of(&self.channels[ix], volts).clamp(a, b);
            let right = l.left + l.width;
            pen.dashes(l.left, y, l.width, true, self.warning.opacity(0.7));
            pen.shape(&[(right, y - 5.), (right - 8., y), (right, y + 5.)], self.warning);
            pen.text(right - 11., y - 15., TextAlign::Right, self.warning, format!("{volts:.2} V"));
        }
        for (name, t) in self.cursors.into_iter().flat_map(|c| [("A", c.a), ("B", c.b)]) {
            let x = self.x(t + self.picture.zero);
            pen.rect(x, top, 1., height, self.text.opacity(0.85));
            pen.rect(x - 6., 0., 13., top, self.text.opacity(0.85));
            pen.text(x + 0.5, -0.5, TextAlign::Center, self.panel, name.into());
        }
    }
}

fn status_text(status: Option<Status>, waits: &str, single: bool, rolls: bool) -> String {
    match status {
        None => "Starting.".into(),
        Some(Status::Stopped) if single => "Took one picture and stopped.".into(),
        Some(Status::Stopped) => "Stopped. Drag to move, scroll to zoom, double-click to go back.".into(),
        Some(Status::Rolling | Status::Waiting) if rolls => "Rolling without a trigger.".into(),
        Some(Status::Rolling) => format!("Rolling, and waiting for {waits}."),
        Some(Status::Waiting) => format!("Waiting for {waits}."),
        Some(Status::Filling) => "Triggered. Recording the rest of the picture.".into(),
    }
}

fn section(title: &'static str) -> gpui::Div {
    v_flex().gap_1p5().child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(title))
}

impl Workspace {
    // ---- Buttons beside the tabs

    pub(super) fn render_scope_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (scope, weak) = (&self.scope, cx.weak_entity());
        let (feed, bank) = (scope.feed, scope.bank());
        let running = match feed {
            Feed::Simulation => bank.follows() && self.session.simulation().is_some(),
            Feed::Instrument => scope.second.capturing(),
        };
        let ready = match feed {
            Feed::Simulation => self.session.simulation().is_some() && !bank.channels.is_empty(),
            Feed::Instrument => scope.second.ready().is_some() && !bank.channels.is_empty(),
        };
        let name = |f| match f { Feed::Simulation => "Simulation", Feed::Instrument => "Second ESP32" };
        let source = Button::new("scope-source").outline().xsmall().label(name(feed)).dropdown_caret(true)
            .tooltip("Where the signals come from")
            .dropdown_menu({
                let weak = weak.clone();
                move |menu, _, _| [Feed::Simulation, Feed::Instrument].into_iter().fold(menu, |menu, f| {
                    let weak = weak.clone();
                    menu.item(PopupMenuItem::new(name(f)).checked(f == feed).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| this.set_feed(f, cx));
                    }))
                })
            });
        let run = Button::new("scope-run").xsmall()
            .icon(if running { IconName::Square } else { IconName::Play })
            .label(if running { "Stop" } else { "Run" })
            .disabled(!ready)
            .on_click(cx.listener(move |this, _, _, cx| if running { this.stop_scope(cx) } else { this.run_scope(false, cx) }));
        let (volts, levels) = (bank.channels.iter().any(|c| c.analog), bank.digital().next().is_some());
        let empty = bank.picture.traces.is_empty();
        let export = Button::new("scope-export").ghost().xsmall().icon(IconName::Download).tooltip("Save the recording to a file").disabled(empty)
            .dropdown_menu(move |menu, _, _| {
                let item = |label: &'static str, on: bool, as_volts: bool| {
                    let weak = weak.clone();
                    PopupMenuItem::new(label).disabled(!on).on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.export_scope(as_volts, window, cx));
                    })
                };
                menu.item(item("Voltages as CSV…", volts, true)).item(item("Digital signals as VCD…", levels, false))
            });
        h_flex()
            .gap_1()
            .when(!DEMO, |d| d.child(source))
            .child(run)
            .child(Button::new("scope-single").ghost().xsmall().label("Single").disabled(!ready || feed == Feed::Simulation && bank.fire.on.is_none())
                .tooltip("Wait for one trigger, then stop")
                .on_click(cx.listener(|this, _, _, cx| this.run_scope(true, cx))))
            .child(Button::new("scope-cursors").ghost().xsmall().icon(IconName::Ruler).disabled(empty)
                .selected(bank.cursors.is_some())
                .tooltip("Two cursors to measure between")
                .on_click(cx.listener(|this, _, _, cx| this.tune_scope(cx, |b| b.toggle_cursors()))))
            .child(export)
            .child(Button::new("scope-large").ghost().xsmall()
                .icon(if scope.large { IconName::Minimize } else { IconName::Maximize })
                .tooltip(if scope.large { "Show the code or circuit again" } else { "Use the whole middle of the window" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.scope.large = !this.scope.large;
                    cx.notify();
                })))
    }

    // ---- The tab

    pub(super) fn render_scope(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let second = &self.scope.second;
        let main = match self.scope.feed {
            Feed::Instrument if second.guide || second.ready().is_none() => self.render_guide(cx),
            Feed::Instrument if self.scope.bank().channels.is_empty() => empty("Choose at least one pin on the right.", cx),
            Feed::Simulation if self.scope.bank().channels.is_empty() => empty(
                "Press Add probe, then click a pin on the board drawing for its level, or a leg or wire in the circuit for its voltage. Then simulate.", cx),
            _ => self.render_screen(cx),
        };
        h_flex()
            .size_full()
            .items_start()
            .child(div().flex_1().min_w_0().h_full().child(main))
            .child(self.render_scope_panel(cx))
    }

    fn scope_status(&self) -> (String, Tone) {
        let (scope, bank) = (&self.scope, self.scope.bank());
        let waits = waits_for(bank);
        if scope.feed == Feed::Simulation {
            return match self.session.simulation() {
                None if bank.held.is_none() => ("Start the simulation to see these signals.".into(), Tone::Plain),
                None => ("The simulation has ended. This is what it recorded.".into(), Tone::Plain),
                Some(_) if self.debug.holds_simulation() => ("Paused with the program. The signals go on without a gap.".into(), Tone::Plain),
                Some(_) => (status_text(bank.picture.status, &waits, bank.single, bank.fire.on.is_none()), Tone::Plain),
            };
        }
        let s = &scope.second;
        if let Some((text, tone)) = &s.message {
            return (text.to_string(), *tone);
        }
        let text = match (s.progress, s.capturing(), bank.fire.on) {
            (Some((got, all)), ..) => format!("Reading the capture: {}%.", got * 100 / all.max(1)),
            (_, true, Some(_)) if bank.fire.auto && !bank.single => format!("Capturing. Waits a moment for {waits}, then shows the signal anyway."),
            (_, true, Some(_)) => format!("Waiting for {waits}."),
            (_, true, None) => "Capturing.".into(),
            (_, false, _) if bank.held.is_some() => "Done. Drag to move, scroll to zoom, double-click to go back.".into(),
            _ => "Press Run or Single to capture.".into(),
        };
        (text, Tone::Plain)
    }

    fn render_screen(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (scope, theme) = (&self.scope, cx.theme());
        let bank = scope.bank();
        let window = bank.shown();
        let mark = match bank.picture.trigger {
            Some(t) if !bank.follows() || bank.picture.status == Some(Status::Stopped) => Some((t - window.0) as f64 / (window.1 - window.0).max(1) as f64),
            _ if bank.follows() && bank.fire.on.is_some() => Some(bank.pre),
            _ => None,
        };
        let screen = Screen {
            layout: scope.layout(),
            picture: bank.picture.clone(),
            channels: bank.channels.clone(),
            colors: bank.channels.iter().map(|c| theme::probe(c.color, cx)).collect(),
            window,
            selected: bank.selected,
            mark,
            level: bank.fire.on.and_then(|id| bank.channels.iter().position(|c| c.id == id && c.analog)).map(|i| (i, bank.fire.level)),
            cursors: bank.cursors,
            grid: theme.border,
            muted: theme.muted_foreground,
            text: theme.foreground,
            danger: theme.danger,
            warning: theme.warning,
            panel: theme.background,
            accent: theme.info,
        };
        let (bounds, weak) = (scope.bounds.clone(), cx.weak_entity());
        let drawing = canvas(
            move |b, window, _| {
                // The number of columns follows the width.
                if bounds.replace(b).size.width != b.size.width {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| this.refresh_scope(cx));
                    });
                }
            },
            move |b, _, window, cx| {
                // Laid out again, because the size may have changed since the state was read.
                let mut screen = screen;
                let (lanes, rows) = (screen.layout.lanes.len(), screen.layout.rows.len());
                let analog = screen.channels.iter().any(|c| c.analog);
                screen.layout = crate::scope::layout(f32::from(b.size.width), f32::from(b.size.height), analog, lanes, rows);
                window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| screen.paint(b, window, cx));
            },
        )
        .size_full();
        let (text, tone) = self.scope_status();
        let color = match tone { Tone::Error => theme.danger, Tone::Warning => theme.warning, _ => theme.muted_foreground };
        let cursors = bank.cursors.map(|c| {
            let rate = c.rate().map(|r| format!("  =  {}", hertz(r))).unwrap_or_default();
            mono().flex_none().child(format!("B − A: {}{rate}", duration(c.delta() as f64)))
        });
        let force = (scope.feed == Feed::Instrument && scope.second.capturing() && !bank.fire.auto || bank.single && scope.second.capturing())
            .then(|| Button::new("scope-force").ghost().xsmall().label("Capture now").on_click(cx.listener(|this, _, _, _| this.force_capture())));
        let over = window_cursor(self, cx);
        v_flex()
            .size_full()
            .child(
                h_flex().flex_none().h(px(26.)).px_3().gap_3().text_xs()
                    .child(div().flex_1().min_w_0().truncate().text_color(color).child(text))
                    .children(force)
                    .children(cursors),
            )
            .child(
                div()
                    .id("scope-screen")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .cursor(over)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::scope_mouse_down))
                    .on_mouse_move(cx.listener(Self::scope_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::scope_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::scope_mouse_up))
                    .on_scroll(cx.listener(Self::scope_scroll))
                    .child(drawing),
            )
            .into_any_element()
    }

    // ---- Settings

    fn render_scope_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let feed = self.scope.feed;
        let ready = feed == Feed::Simulation || self.scope.second.ready().is_some();
        let source = match feed {
            Feed::Simulation => self.render_probes(cx).into_any_element(),
            Feed::Instrument => self.render_second(cx).into_any_element(),
        };
        let any = ready && !self.scope.bank().channels.is_empty();
        let (time, trigger, decoders) = (self.render_time(cx), self.render_trigger(cx), self.render_decoders(cx));
        let channels: Vec<AnyElement> = (0..self.scope.bank().channels.len()).map(|ix| self.render_channel(ix, cx)).collect();
        let theme = cx.theme();
        let note = match feed {
            Feed::Simulation => "Simulated signals are calculated, not measured. PWM is drawn from its duty cycle and frequency.",
            Feed::Instrument => "The converter of an ESP32 is not a multimeter. Check important voltages with one.",
        };
        div()
            .w(px(290.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .child(
                v_flex().size_full().p_3().gap_4().overflow_y_scrollbar()
                    .child(source)
                    .when(any, |d| d.child(time).child(trigger).child(section("Signals").children(channels)).children(decoders))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(note)),
            )
    }

    fn render_probes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = self.scope.probing;
        let hint = "Click a pin on the board drawing for its level, or a leg or wire in the circuit for its voltage. Click it again to remove the probe.";
        v_flex().gap_2()
            .child(Button::new("add-probe").small().w_full().icon(IconName::Crosshair)
                .label(if on { "Done" } else { "Add probe" })
                .when(on, |b| b.primary())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.scope.probing = !on;
                    if !on {
                        // The circuit has to be in sight to be clicked.
                        this.scope.large = false;
                        this.open_circuit(window, cx);
                    }
                    cx.notify();
                })))
            .when(on, |d| d.child(div().text_xs().text_color(cx.theme().warning).child(hint)))
    }

    /// Minus and plus around a value.
    fn stepper(
        &self,
        id: impl Into<SharedString>,
        text: String,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, bool, &mut Context<Self>) + Clone + 'static,
    ) -> gpui::Div {
        let id: SharedString = id.into();
        let button = |up: bool, icon: IconName, cx: &mut Context<Self>| {
            let change = change.clone();
            Button::new(SharedString::from(format!("{id}-{up}"))).ghost().xsmall().icon(icon)
                .on_click(cx.listener(move |this, _, _, cx| change(this, up, cx)))
        };
        h_flex().child(button(false, IconName::Minus, cx))
            .child(mono().min_w(px(66.)).text_xs().text_center().child(text))
            .child(button(true, IconName::Plus, cx))
    }

    fn render_time(&self, cx: &mut Context<Self>) -> gpui::Div {
        let (from, to) = self.scope.bank().shown();
        let each = (to - from) as f64 / COLUMNS as f64;
        let text = format!("{}/div", duration(each));
        h_flex().justify_between().text_xs().child(div().font_weight(FontWeight::SEMIBOLD).child("Time"))
            .child(self.stepper("time", text, cx, move |this, up, cx| {
                let span = (step(each, up) * COLUMNS as f64).clamp(100., 100e9) as Ns;
                this.tune_scope(cx, |b| b.set_span(span));
            }))
    }

    fn render_trigger(&self, cx: &mut Context<Self>) -> gpui::Div {
        let (feed, bank, weak) = (self.scope.feed, self.scope.bank(), cx.weak_entity());
        let fire = bank.fire;
        let on = fire.on.and_then(|id| bank.channel(id));
        let channels: Vec<(u32, String)> = bank.channels.iter().map(|c| (c.id, c.name.clone())).collect();
        let set = move |weak: &gpui::WeakEntity<Self>, change: Fire, cx: &mut App| {
            let _ = weak.update(cx, |this, cx| this.tune_scope(cx, |b| b.fire = change));
        };
        let channel = Button::new("trigger-channel").outline().xsmall().dropdown_caret(true)
            .label(on.map_or("None".into(), |c| cut(&c.name, 100.)))
            .dropdown_menu({
                let weak = weak.clone();
                move |menu, _, _| {
                    let item = |label: String, to: Option<u32>| {
                        let weak = weak.clone();
                        PopupMenuItem::new(label).checked(fire.on == to).on_click(move |_, _, cx| set(&weak, Fire { on: to, ..fire }, cx))
                    };
                    channels.iter().fold(menu.item(item("None".into(), None)), |m, (id, name)| m.item(item(name.clone(), Some(*id))))
                }
            });
        let word = |w| match w {
            When::Rising => "rises",
            When::Falling => "falls",
            When::Either => "changes",
            When::High => "is high",
            When::Low => "is low",
        };
        // Only the firmware of the second ESP32 can wait for a level.
        let kinds: &[When] = if feed == Feed::Instrument {
            &[When::Rising, When::Falling, When::Either, When::High, When::Low]
        } else {
            &[When::Rising, When::Falling, When::Either]
        };
        let when = Button::new("trigger-when").outline().xsmall().dropdown_caret(true).label(word(fire.when)).disabled(on.is_none())
            .dropdown_menu(move |menu, _, _| kinds.iter().fold(menu, |m, w| {
                let (weak, w) = (weak.clone(), *w);
                m.item(PopupMenuItem::new(word(w)).checked(w == fire.when).on_click(move |_, _, cx| set(&weak, Fire { when: w, ..fire }, cx)))
            }));
        let analog = on.filter(|c| c.analog).map(|c| c.per_div / 5.);
        section("Trigger")
            .child(h_flex().flex_wrap().gap_1().text_xs().child("When").child(channel).child(when))
            .children(analog.map(|by| h_flex().justify_between().text_xs().child("through")
                .child(self.stepper("level", format!("{:.2} V", fire.level), cx, move |this, up, cx| {
                    this.tune_scope(cx, |b| b.fire.level += if up { by } else { -by });
                }))))
            .when(on.is_some(), |d| {
                let at = format!("{:.0}%", bank.pre * 100.);
                let place = self.stepper("position", at, cx, |this, up, cx| {
                    this.tune_scope(cx, |b| b.pre = (b.pre + if up { 0.1 } else { -0.1 }).clamp(0., 1.));
                });
                let d = d.child(h_flex().justify_between().text_xs().child("shown before it").child(place));
                let mode = |id: &'static str, label: &'static str, tip: &'static str, auto: bool, cx: &mut Context<Self>| {
                    Button::new(id).ghost().xsmall().label(label).tooltip(tip).selected(fire.auto == auto)
                        .on_click(cx.listener(move |this, _, _, cx| this.tune_scope(cx, |b| b.fire.auto = auto)))
                };
                d.child(h_flex().gap_1()
                    .child(mode("mode-auto", "Auto", "Show the signal anyway when no trigger comes", true, cx))
                    .child(mode("mode-normal", "Wait", "Keep the last picture until the next trigger", false, cx)))
            })
    }

    fn render_channel(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let bank = self.scope.bank();
        let (c, theme, radius) = (&bank.channels[ix], cx.theme().colors, cx.theme().radius);
        let (id, tip, per_div) = (c.id, c.tip, c.per_div);
        let numbers = bank.picture.numbers.get(ix).copied().unwrap_or_default();
        let mut lines = Vec::new();
        if let (Some(lo), Some(hi)) = (numbers.volts.min, numbers.volts.max) {
            lines.push(format!("{lo:.2} to {hi:.2} V, p-p {:.2} V", hi - lo));
        }
        if let (Some(mean), Some(rms)) = (numbers.volts.mean, numbers.volts.rms) {
            lines.push(format!("mean {mean:.2} V, rms {rms:.2} V"));
        }
        if let (Some(hz), Some(duty)) = (numbers.timing.frequency, numbers.timing.duty) {
            lines.push(format!("{}, high {:.1}%", hertz(hz), duty * 100.));
        }
        if let (Some(rise), Some(fall)) = (numbers.volts.rise, numbers.volts.fall) {
            lines.push(format!("rise {}, fall {}", duration(rise * 1e9), duration(fall * 1e9)));
        }
        if let (Some(a), Some(b)) = numbers.at {
            lines.push(match c.analog {
                true => format!("A {a:.2} V, B {b:.2} V, B − A {:.2} V", b - a),
                false => format!("A {}, B {}", if a > 0.5 { "high" } else { "low" }, if b > 0.5 { "high" } else { "low" }),
            });
        }
        let remove = matches!(tip, Tip::Point(_)).then(|| {
            Button::new(("remove-probe", ix)).ghost().xsmall().icon(IconName::X).tooltip("Remove this probe")
                .on_click(cx.listener(move |this, _, window, cx| if let Tip::Point(p) = tip { this.toggle_probe(p, window, cx) }))
        });
        let selected = c.analog && bank.selected == Some(id);
        let scale = c.analog.then(|| {
            h_flex().justify_between().text_xs()
                .child(self.stepper(format!("scale-{id}"), format!("{}/div", volts(per_div)), cx, move |this, up, cx| {
                    this.tune_scope(cx, |b| if let Some(c) = b.channels.iter_mut().find(|c| c.id == id) {
                        c.per_div = step(rounder(c.per_div), up).clamp(0.005, 100.);
                    });
                }))
                .child(Button::new(("fit-channel", ix)).ghost().xsmall().label("Fit").tooltip("Scale and move it to fill the screen")
                    .on_click(cx.listener(move |this, _, _, cx| this.tune_scope(cx, |b| b.fit(id)))))
        });
        let offset = c.analog.then(|| {
            let (by, centre) = (per_div / 2., c.centre);
            h_flex().justify_between().text_xs().text_color(theme.muted_foreground).child("Middle")
                .child(self.stepper(format!("offset-{id}"), format!("{centre:.2} V"), cx, move |this, up, cx| {
                    this.tune_scope(cx, |b| if let Some(c) = b.channels.iter_mut().find(|c| c.id == id) {
                        c.centre += if up { by } else { -by };
                    });
                }))
        });
        v_flex()
            .id(("signal", ix))
            .p_2()
            .gap_1()
            .rounded(radius)
            .border_1()
            .border_color(if selected { theme::probe(c.color, cx) } else { theme.border })
            .child(h_flex().gap_2().text_xs()
                .child(div().flex_none().size(px(8.)).rounded(px(2.)).bg(theme::probe(c.color, cx)))
                .child(div().flex_1().min_w_0().truncate().child(c.name.clone()))
                .children(remove))
            .children(scale)
            .children(offset)
            .children(lines.into_iter().map(|l| mono().text_size(px(10.5)).text_color(theme.muted_foreground).child(l)))
            .when(c.analog, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                this.scope.bank_mut().selected = Some(id);
                cx.notify();
            })))
            .into_any_element()
    }

    fn render_decoders(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (bank, weak) = (self.scope.bank(), cx.weak_entity());
        let lines: Vec<(u32, String)> = bank.digital().map(|c| (c.id, c.name.clone())).collect();
        let first = lines.first()?.0;
        let at = |i: usize| lines.get(i).map_or(first, |l| l.0);
        let new = [
            Protocol::Uart { line: first, baud: None },
            Protocol::I2c { scl: at(1), sda: first },
            Protocol::Spi { clock: first, data: at(1), select: lines.get(2).map(|l| l.0), mode: 0 },
        ];
        let add = Button::new("add-decoder").outline().xsmall().icon(IconName::Plus).label("Decode").dropdown_caret(true).dropdown_menu({
            let (weak, many) = (weak.clone(), lines.len() > 1);
            move |menu, _, _| new.iter().fold(menu, |m, p| {
                let (weak, p) = (weak.clone(), *p);
                let label = if matches!(p, Protocol::Uart { .. }) || many { p.name().to_string() } else { format!("{} (needs two digital signals)", p.name()) };
                m.item(PopupMenuItem::new(label).disabled(!matches!(p, Protocol::Uart { .. }) && !many).on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.tune_scope(cx, |b| b.protocols.push(p)));
                }))
            })
        });
        let rows = bank.protocols.iter().enumerate().map(|(ix, p)| self.render_decoder(ix, *p, &lines, cx)).collect::<Vec<_>>();
        Some(section("Decoders").children(rows).child(h_flex().child(add)))
    }

    fn render_decoder(&self, ix: usize, p: Protocol, lines: &[(u32, String)], cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        // One menu for each thing that can be chosen: what it is called, its choices and which decoder each gives.
        let menu = |n: usize, label: &'static str, choices: Vec<(String, Protocol)>| {
            let now = choices.iter().find(|c| c.1 == p).map_or("?".to_string(), |c| c.0.clone());
            let weak = weak.clone();
            h_flex().gap_1().child(label).child(
                Button::new(SharedString::from(format!("decoder-{ix}-{n}"))).outline().xsmall().dropdown_caret(true).label(cut(&now, 90.))
                    .dropdown_menu(move |menu, _, _| choices.iter().fold(menu, |m, (name, to)| {
                        let (weak, to) = (weak.clone(), *to);
                        m.item(PopupMenuItem::new(name.clone()).checked(to == p).on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| this.tune_scope(cx, |b| if let Some(old) = b.protocols.get_mut(ix) { *old = to }));
                        }))
                    })),
            )
        };
        let each = |make: &dyn Fn(u32) -> Protocol| lines.iter().map(|(id, name)| (name.clone(), make(*id))).collect::<Vec<_>>();
        let menus = match p {
            Protocol::Uart { line, baud } => vec![
                menu(0, "on", each(&|line| Protocol::Uart { line, baud })),
                menu(1, "at", [None, Some(9600), Some(19200), Some(38400), Some(57600), Some(115_200), Some(230_400), Some(460_800), Some(921_600)]
                    .into_iter().map(|b: Option<u32>| (b.map_or("estimated rate".into(), |b| b.to_string()), Protocol::Uart { line, baud: b })).collect()),
            ],
            Protocol::I2c { scl, sda } => vec![
                menu(0, "SCL", each(&|scl| Protocol::I2c { scl, sda })),
                menu(1, "SDA", each(&|sda| Protocol::I2c { scl, sda })),
            ],
            Protocol::Spi { clock, data, select, mode } => {
                let mut selects = vec![("none".to_string(), Protocol::Spi { clock, data, select: None, mode })];
                selects.extend(each(&|s| Protocol::Spi { clock, data, select: Some(s), mode }));
                vec![
                    menu(0, "clock", each(&|clock| Protocol::Spi { clock, data, select, mode })),
                    menu(1, "data", each(&|data| Protocol::Spi { clock, data, select, mode })),
                    menu(2, "select", selects),
                    menu(3, "mode", (0..4).map(|mode| (mode.to_string(), Protocol::Spi { clock, data, select, mode })).collect()),
                ]
            }
        };
        let remove = Button::new(("remove-decoder", ix)).ghost().xsmall().icon(IconName::X).tooltip("Remove this decoder")
            .on_click(cx.listener(move |this, _, _, cx| this.tune_scope(cx, |b| if ix < b.protocols.len() { b.protocols.remove(ix); })));
        v_flex().p_2().gap_1().text_xs().rounded(cx.theme().radius).border_1().border_color(cx.theme().border)
            .child(h_flex().justify_between().child(p.name()).child(remove))
            .child(h_flex().flex_wrap().gap_1().children(menus))
            .into_any_element()
    }

    // ---- The second ESP32

    fn port_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (weak, s) = (cx.weak_entity(), &self.scope.second);
        let (ports, chosen, robot) = (self.session.ports.clone(), s.port.clone(), self.session.port.clone());
        Button::new("second-port").outline().small().icon(IconName::Usb).dropdown_caret(true)
            .label(chosen.as_deref().map_or("Choose its port".to_string(), |p| p.trim_start_matches("/dev/").into()))
            .disabled(self.installing_probe())
            .dropdown_menu(move |menu, _, _| {
                let menu = if ports.is_empty() { menu.label("No USB serial devices found") } else { menu };
                ports.iter().fold(menu, |m, p| {
                    let (weak, name) = (weak.clone(), p.name.clone());
                    let mine = robot.as_ref() == Some(&p.name);
                    let label = format!("{}  {}{}", p.name, p.description, if mine { "  (robot board)" } else { "" });
                    m.item(PopupMenuItem::new(label).checked(chosen.as_ref() == Some(&p.name)).on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.choose_instrument(name.clone(), window, cx));
                    }))
                })
            })
    }

    fn connect_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.scope.second;
        let on = !matches!(s.phase, Phase::Off);
        Button::new("second-connect").small()
            .label(match s.phase { Phase::Off => "Connect", Phase::Connecting => "Cancel", Phase::Ready(_) => "Disconnect" })
            .disabled(!on && s.port.is_none() || self.installing_probe())
            .on_click(cx.listener(move |this, _, window, cx| if on { this.disconnect_instrument(cx) } else { this.connect_instrument(window, cx) }))
    }

    /// Safety first, then the wiring of the chosen board, then the buttons in the order to press them.
    fn render_guide(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (s, theme, radius, weak) = (&self.scope.second, cx.theme().colors, cx.theme().radius, cx.weak_entity());
        let muted = theme.muted_foreground;
        let (board, w) = (s.board, wiring(s.board));
        let list = |pins: &[u8]| pins.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
        let boards = Button::new("second-board").outline().small().icon(IconName::CircuitBoard).label(board.name).dropdown_caret(true)
            .disabled(s.ready().is_some())
            .dropdown_menu(move |menu, _, _| BOARDS.iter().filter(|b| b.can_measure()).fold(menu, |m, b| {
                let weak = weak.clone();
                m.item(PopupMenuItem::new(b.name).checked(b.id == board.id).on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.scope.second.board = b;
                        cx.notify();
                    });
                }))
            }));
        let state = match (&s.message, &s.phase) {
            (Some((text, tone)), _) => Some((text.clone(), if *tone == Tone::Error { theme.danger } else { muted })),
            (None, Phase::Connecting) => Some(("Listening for the measuring board. This takes up to five seconds.".into(), muted)),
            _ => None,
        };
        let numbered = |n: usize, text: &'static str| h_flex().items_start().gap_2()
            .child(div().flex_none().text_color(theme.primary).child(format!("{n}.")))
            .child(div().flex_1().min_w_0().child(text));
        let install = Button::new("second-install").small().label("Install firmware").disabled(s.port.is_none() || self.busy())
            .on_click(cx.listener(|this, _, window, cx| this.install_probe(window, cx)));
        let steps = v_flex().flex_1().min_w(px(280.)).gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Use a second ESP32 as instrument"))
            .child(numbered(1, "Plug in the second ESP32. Choose which board it is and its port. This is a separate setting from the robot's port at the top."))
            .child(h_flex().flex_wrap().gap_2().child(boards).child(self.port_menu(cx)))
            .child(numbered(2, "Install the measuring firmware, once for each board. It replaces the program on the second ESP32."))
            .child(h_flex().child(install))
            .child(numbered(3, "Wire it as described here, then connect."))
            .child(v_flex().p_2().gap_0p5().rounded(radius).bg(theme.muted).text_xs()
                .child("GND to GND of the robot board, first")
                .child(format!("Digital signals: GPIO {}", list(w.digital)))
                .child(format!("Voltages: GPIO {}", list(w.analog)))
                .child(format!("Test signal comes out of GPIO {}", w.test)))
            .child(h_flex().gap_2().child(self.connect_button(cx)).when(s.ready().is_some(), |d| {
                d.child(Button::new("guide-done").small().primary().label("Show the signals").on_click(cx.listener(|this, _, _, cx| {
                    this.scope.second.guide = false;
                    cx.notify();
                })))
            }))
            .children(state.map(|(text, color)| div().text_xs().text_color(color).child(text)));
        let safety = v_flex().flex_1().min_w(px(280.)).gap_2()
            .child(h_flex().gap_2().font_weight(FontWeight::SEMIBOLD).child(Icon::new(IconName::ShieldAlert).small().text_color(theme.warning)).child("Before you connect a wire"))
            .children(SAFETY.iter().map(|t| div().text_xs().child(*t)));
        div().size_full()
            .child(v_flex().size_full().overflow_y_scrollbar()
                .child(h_flex().items_start().flex_wrap().p_4().gap_6().child(steps).child(safety)))
            .into_any_element()
    }

    fn render_second(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (s, theme) = (&self.scope.second, cx.theme().colors);
        let muted = theme.muted_foreground;
        let Some(i) = s.ready() else {
            return v_flex().gap_1().text_xs().child(div().font_weight(FontWeight::SEMIBOLD).child("Second ESP32"))
                .child(div().text_color(muted).child("Not connected. Follow the steps on the left."));
        };
        let kind = |id: &'static str, label: &'static str, analog: bool, cx: &mut Context<Self>| {
            Button::new(id).ghost().xsmall().label(label).selected(s.analog == analog)
                .on_click(cx.listener(move |this, _, _, cx| this.set_probe_kind(analog, cx)))
        };
        let all = if s.analog { &i.analog } else { &i.digital };
        let pins = all.iter().map(|p| {
            let (p, on) = (*p, s.pins().contains(p));
            Button::new(("probe-pin", p as usize)).outline().xsmall().label(p.to_string()).selected(on)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_probe_pin(p, cx)))
        }).collect::<Vec<_>>();
        let facts = self.facts.borrow();
        let board = self.board();
        let mut robot: Vec<(u8, String)> = board.pads().filter_map(|p| match p {
            solder_core::board::Pad::Io(g) => Some((g, facts.report.label(g).map_or(board.pin(g), |n| format!("{}, {n}", board.pin(g))))),
            _ => None,
        }).collect();
        robot.sort();
        let robot = std::rc::Rc::new(robot);
        let joined = s.pins().iter().map(|p| {
            let (p, now, weak, robot) = (*p, s.joined.get(p).copied(), cx.weak_entity(), robot.clone());
            h_flex().justify_between().text_xs().child(format!("GPIO{p} is wired to")).child(
                Button::new(("joined", p as usize)).outline().xsmall().dropdown_caret(true)
                    .label(now.map_or("another place".to_string(), |g| format!("robot {}", board.pin(g))))
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: String, to: Option<u8>| {
                            let weak = weak.clone();
                            PopupMenuItem::new(label).checked(now == to).on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| this.join_probe_pin(p, to, cx));
                            })
                        };
                        robot.iter().fold(menu.scrollable(true).max_h(px(320.)).item(item("another place".into(), None)), |m, (g, name)| m.item(item(name.clone(), Some(*g))))
                    }),
            )
        }).collect::<Vec<_>>();
        drop(facts);
        let ratio = match s.divider {
            Err(why) => (why.to_string(), theme.danger),
            Ok(Some(d)) => (format!("Shown voltages are {:.2} times those at the pin. Up to {:.1} V is safe.", d.ratio(), 3.3 * d.ratio()), muted),
            Ok(None) => ("Without resistors the pins take 0 to 3.3 V.".into(), muted),
        };
        let (top, bottom, weak) = (s.top.clone(), s.bottom.clone(), cx.weak_entity());
        let suggest = Button::new("divider-suggest").ghost().xsmall().label("Suggest").dropdown_caret(true).dropdown_menu(move |menu, _, _| {
            [5., 9., 12., 24.].into_iter().filter_map(|v| Some((v, Divider::for_highest(v)?))).fold(menu, |m, (v, d)| {
                let (weak, top, bottom) = (weak.clone(), top.clone(), bottom.clone());
                let show = crate::bench::format_value;
                m.item(PopupMenuItem::new(format!("Up to {v} V: {} and {}", show(d.top), show(d.bottom))).on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |_, cx| {
                        top.update(cx, |i, cx| i.set_value(show(d.top), window, cx));
                        bottom.update(cx, |i, cx| i.set_value(show(d.bottom), window, cx));
                    });
                }))
            })
        });
        let resistors = s.analog.then(|| {
            section("Voltage divider")
                .child(h_flex().gap_1().text_xs()
                    .child(div().w(px(72.)).child(Input::new(&s.top).xsmall()))
                    .child("to signal")
                    .child(div().w(px(72.)).child(Input::new(&s.bottom).xsmall()))
                    .child("to GND"))
                .child(h_flex().child(suggest))
                .child(div().text_xs().text_color(ratio.1).child(ratio.0))
        });
        v_flex().gap_3()
            .child(v_flex().gap_1()
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(format!("Measuring with {}", i.name())))
                .child(h_flex().gap_1().child(self.connect_button(cx)).child(
                    Button::new("show-guide").ghost().small().label("Safety, wiring").on_click(cx.listener(|this, _, _, cx| {
                        this.scope.second.guide = !this.scope.second.guide;
                        cx.notify();
                    }))))
                .child(div().text_xs().text_color(theme.warning).child(INPUT_LIMIT)))
            .child(section("Pins of the second ESP32")
                .child(h_flex().gap_1().child(kind("kind-digital", "Digital", false, cx)).child(kind("kind-analog", "Voltage", true, cx)))
                .child(h_flex().flex_wrap().gap_1().children(pins))
                .children(joined))
            .children(resistors)
            .when(!s.notes.is_empty(), |d| {
                d.child(section("About this capture").children(s.notes.iter().map(|n| div().text_xs().text_color(muted).child(n.clone()))))
            })
    }
}

fn volts(v: f64) -> String {
    if v < 0.9995 { format!("{:.0} mV", v * 1e3) } else { format!("{} V", (v * 100.).round() / 100.) }
}

/// The mouse pointer says what a press would take hold of.
fn window_cursor(this: &Workspace, _: &Context<Workspace>) -> CursorStyle {
    let Some((x, y)) = this.scope.hover else { return CursorStyle::Arrow };
    match grab(&this.scope.layout(), this.scope.bank(), x, y) {
        Grab::Level => CursorStyle::ResizeUpDown,
        Grab::CursorA | Grab::CursorB | Grab::Position => CursorStyle::ResizeLeftRight,
        Grab::Time => CursorStyle::Arrow,
    }
}
