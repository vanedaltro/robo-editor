//! Paints a sheet. It gets strokes from `solder_core::schematic::draw` and gives them colours.

use crate::schematic::readings::{self, Reading};
use crate::theme::MONO;
use gpui::{App, BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window, fill, font, point, px, quad, rgb, size};
use gpui_component::ActiveTheme as _;
use solder_core::pins::Severity;
use solder_core::schematic::draw::{Drawn, Ink, Side, What};
use solder_core::schematic::symbols::Shape;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

type P = (f32, f32);

#[derive(Clone, Copy)]
pub struct Inks {
    pub back: Hsla,
    pub symbol: Hsla,
    pub body: Hsla,
    pub wire: Hsla,
    pub lit: Hsla,
    pub label: Hsla,
    pub name: Hsla,
    pub value: Hsla,
    pub note: Hsla,
    pub accent: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub grid: Hsla,
}

impl Inks {
    pub fn of(cx: &App) -> Self {
        let t = cx.theme();
        Self {
            back: t.background,
            symbol: rgb(0xcbd6cc).into(),
            body: rgb(0x16201b).into(),
            wire: rgb(0x46a596).into(),
            lit: rgb(0x7df0dc).into(),
            label: t.info,
            name: rgb(0x93a59a).into(),
            value: rgb(0xe9d3a4).into(),
            note: t.muted_foreground,
            accent: t.primary,
            danger: t.danger,
            warning: t.warning,
            grid: t.muted_foreground.opacity(0.22),
        }
    }
    fn of_ink(&self, ink: Ink) -> Hsla {
        match ink {
            Ink::Symbol => self.symbol,
            Ink::Wire | Ink::Bus | Ink::Junction => self.wire,
            Ink::Pin | Ink::Missing => self.danger,
            Ink::Label => self.label,
            Ink::Name | Ink::PinName => self.name,
            Ink::Value => self.value,
            Ink::Directive => self.label.opacity(0.8),
            Ink::Note => self.note,
        }
    }
    /// A colour as it would look if it was let through a little. Unlike a real one, it can lie on itself.
    pub fn faint(&self, c: Hsla, share: f32) -> Hsla {
        let (a, b) = (self.back.to_rgb(), c.to_rgb());
        let mix = |a: f32, b: f32| a + (b - a) * share;
        gpui::Rgba { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b), a: 1. }.into()
    }
}

/// Paints in grid units.
pub struct Brush<'a> {
    pub window: &'a mut Window,
    pub cx: &'a mut App,
    /// Where the grid's origin is in the window.
    pub origin: Point<Pixels>,
    pub zoom: f32,
}

impl Brush<'_> {
    pub fn to(&self, (x, y): P) -> Point<Pixels> {
        self.origin + point(px(x * self.zoom), px(y * self.zoom))
    }

    /// Level and upright lines as rectangles on whole pixels, which keeps them sharp. The rest as one path.
    pub fn strokes<'s>(&mut self, shapes: impl Iterator<Item = &'s Shape>, width: f32, color: Hsla) {
        let scale = self.window.scale_factor();
        let wide = (width * scale).round().max(1.) / scale;
        let snap = |v: f32| (v * scale).round() / scale;
        let mut path = PathBuilder::stroke(px(width));
        let mut any = false;
        let mut run = |path: &mut PathBuilder, points: &mut dyn Iterator<Item = Point<Pixels>>| {
            for (i, p) in points.enumerate() {
                if i == 0 { path.move_to(p) } else { path.line_to(p) }
            }
            any = true;
        };
        for s in shapes {
            match s {
                Shape::Line(p) if p.windows(2).all(|w| w[0].0 == w[1].0 || w[0].1 == w[1].1) => {
                    for w in p.windows(2) {
                        let (a, b) = (self.to(w[0]), self.to(w[1]));
                        let (ax, ay, bx, by): (f32, f32, f32, f32) = (a.x.into(), a.y.into(), b.x.into(), b.y.into());
                        // The ends stick out by half the width, so that corners are whole.
                        let (l, t) = (snap(ax.min(bx) - wide / 2.), snap(ay.min(by) - wide / 2.));
                        let area = Bounds::new(point(px(l), px(t)), size(px(snap((ax - bx).abs()) + wide), px(snap((ay - by).abs()) + wide)));
                        self.window.paint_quad(fill(area, color));
                    }
                }
                Shape::Line(p) => run(&mut path, &mut p.iter().map(|p| self.to(*p))),
                Shape::Arc { x, y, r, from, to } => {
                    let n = ((to - from).abs() / 9.).ceil().max(4.) as usize;
                    let at = |i: usize| {
                        let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                        (x + r * a.cos(), y + r * a.sin())
                    };
                    run(&mut path, &mut (0..=n).map(|i| self.to(at(i))));
                }
                Shape::Circle { x, y, r } => {
                    let (a, b) = (self.to((x - r, y - r)), self.to((x + r, y + r)));
                    let half = point(px(width / 2.), px(width / 2.));
                    let area = Bounds::from_corners(a - half, b + half);
                    self.window.paint_quad(quad(area, area.size.width / 2., gpui::transparent_black(), px(width), color, BorderStyle::Solid));
                }
                Shape::Fill(_) | Shape::Text { .. } => {}
            }
        }
        if any && let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }
    pub fn fills<'s>(&mut self, shapes: impl Iterator<Item = &'s Shape>, color: Hsla) {
        for s in shapes {
            if let Shape::Fill(p) = s {
                let mut path = PathBuilder::fill();
                path.add_polygon(&p.iter().map(|p| self.to(*p)).collect::<Vec<_>>(), true);
                if let Ok(path) = path.build() {
                    self.window.paint_path(path, color);
                }
            }
        }
    }
    /// A dot whose radius is in pixels.
    pub fn dot(&mut self, at: P, r: f32, color: Hsla) {
        let c = self.to(at);
        let area = Bounds::from_corners(c - point(px(r), px(r)), c + point(px(r), px(r)));
        self.window.paint_quad(fill(area, color).corner_radii(px(r)));
    }
    pub fn ring(&mut self, at: P, r: f32, width: f32, color: Hsla) {
        let c = self.to(at);
        let area = Bounds::from_corners(c - point(px(r), px(r)), c + point(px(r), px(r)));
        self.window.paint_quad(quad(area, px(r), gpui::transparent_black(), px(width), color, BorderStyle::Solid));
    }
    pub fn rect(&mut self, (l, t, r, b): (f32, f32, f32, f32), inside: Hsla, edge: Hsla, radius: f32) {
        let area = Bounds::from_corners(self.to((l, t)), self.to((r, b)));
        self.window.paint_quad(quad(area, px(radius), inside, px(if edge.a > 0. { 1. } else { 0. }), edge, BorderStyle::Solid));
    }
    /// One line of text in letters of so many pixels, with its middle at `y`. `behind` puts a plate under it.
    pub fn text(&mut self, at: P, text: impl Into<SharedString>, letters: f32, side: Side, color: Hsla, behind: Option<Hsla>) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        let run = TextRun { len: text.len(), font: font(MONO), color, background_color: None, underline: None, strikethrough: None };
        let line = self.window.text_system().shape_line(text, px(letters), &[run], None);
        let high = px((letters * 1.3).round());
        let mut start = self.to(at) - point(px(0.), high / 2.);
        start.x -= match side { Side::Left => px(0.), Side::Centre => line.width() / 2., Side::Right => line.width() };
        if let Some(b) = behind {
            let area = Bounds::new(start - point(px(4.), px(1.)), size(line.width() + px(8.), high + px(2.)));
            self.window.paint_quad(fill(area, b).corner_radii(px(3.)));
        }
        let _ = line.paint(start, high, TextAlign::Left, None, self.window, self.cx);
    }
}

/// Everything that one picture of the canvas shows.
pub struct Picture {
    pub inks: Inks,
    pub zoom: f32,
    pub pan: P,
    pub drawn: Arc<Vec<Drawn>>,
    /// Bodies of parts with a filled inside, such as chips.
    pub bodies: Vec<(f32, f32, f32, f32)>,
    pub selected: HashSet<u32>,
    /// Wires, labels and parts to light, and the places of pins on a lit net.
    pub lit: HashSet<u32>,
    pub lit_pins: Vec<P>,
    /// Things with a mistake, and places with one.
    pub marks: HashMap<u32, Severity>,
    pub places: Vec<(P, Severity)>,
    pub ghost: Vec<Drawn>,
    /// A wire that is being drawn, and whether its end would connect.
    pub wire: Option<(Vec<P>, bool)>,
    /// The pin under the pointer.
    pub pin: Option<P>,
    /// All pins, while a wire is being drawn.
    pub ports: Vec<P>,
    pub frame: Option<(P, P, bool)>,
    /// Voltages and currents, and whether they are of an older circuit.
    pub readings: Arc<Vec<Reading>>,
    pub stale: bool,
    /// Too small for a grid and for words.
    pub bare: bool,
    /// A text that is being edited, so not drawn.
    pub hidden: Option<(u32, Ink)>,
}

/// The size of letters for text of a size in grid units. `LETTER` of the core is the width of one.
pub fn letters(size: f32, zoom: f32) -> f32 {
    size * zoom * solder_core::schematic::edit::LETTER / 0.6
}

impl Picture {
    /// Only the drawing.
    pub fn plain(inks: Inks, zoom: f32, pan: P, drawn: Arc<Vec<Drawn>>) -> Self {
        Self {
            inks,
            zoom,
            pan,
            drawn,
            bodies: Vec::new(),
            selected: HashSet::new(),
            lit: HashSet::new(),
            lit_pins: Vec::new(),
            marks: HashMap::new(),
            places: Vec::new(),
            ghost: Vec::new(),
            wire: None,
            pin: None,
            ports: Vec::new(),
            frame: None,
            readings: Arc::default(),
            stale: false,
            bare: true,
            hidden: None,
        }
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let mut b = Brush { window, cx, origin: bounds.origin + point(px(self.pan.0), px(self.pan.1)), zoom: self.zoom };
        let sight = {
            let (w, h): (f32, f32) = (bounds.size.width.into(), bounds.size.height.into());
            (-self.pan.0 / self.zoom - 2., -self.pan.1 / self.zoom - 2., (w - self.pan.0) / self.zoom + 2., (h - self.pan.1) / self.zoom + 2.)
        };
        if !self.bare {
            self.grid(sight, &mut b);
        }
        let i = &self.inks;
        for body in &self.bodies {
            b.rect(*body, i.body, gpui::transparent_black(), 0.);
        }
        let seen: Vec<&Drawn> = self.drawn.iter().filter(|d| visible(d, sight)).collect();
        let line = (self.zoom * 0.08).clamp(1., 2.6);
        let shape = |d: &&&Drawn| matches!(d.what, What::Shape(_));
        let shapes = |f: &dyn Fn(&Drawn) -> bool| -> Vec<&Shape> {
            seen.iter().filter(shape).filter(|d| f(d)).filter_map(|d| match &d.what { What::Shape(s) => Some(s), _ => None }).collect()
        };
        let chosen = |d: &Drawn| self.selected.contains(&d.id);
        let lit = |d: &Drawn| self.lit.contains(&d.id);
        // Halos lie under everything.
        for (severity, c) in [(Severity::Warning, i.warning), (Severity::Error, i.danger)] {
            b.strokes(shapes(&|d| self.marks.get(&d.id) == Some(&severity)).into_iter(), line + 7., i.faint(c, 0.22));
        }
        b.strokes(shapes(&|d| lit(d) && !chosen(d)).into_iter(), line + 5., i.faint(i.lit, 0.16));
        b.strokes(shapes(&chosen).into_iter(), line + 6., i.faint(i.accent, 0.24));
        for ink in [Ink::Wire, Ink::Bus, Ink::Symbol, Ink::Label, Ink::Missing, Ink::Pin] {
            let c = i.of_ink(ink);
            let group = |f: &dyn Fn(&Drawn) -> bool| shapes(&|d| d.ink == ink && f(d));
            for (set, c) in [
                (group(&|d| !chosen(d) && !lit(d)), if ink == Ink::Pin { i.warning } else { c }),
                (group(&|d| lit(d) && !chosen(d)), if ink == Ink::Symbol { i.symbol } else { i.lit }),
                (group(&chosen), i.accent),
            ] {
                b.strokes(set.iter().copied(), match ink { Ink::Wire => line * 1.1, Ink::Bus => line * 2.6, _ => line }, c);
                b.fills(set.into_iter(), c);
            }
        }
        for at in &self.lit_pins {
            b.dot(*at, (line * 1.5).max(2.), i.lit);
        }
        for d in &seen {
            if let (Ink::Junction, What::Shape(Shape::Circle { x, y, r })) = (d.ink, &d.what) {
                let on = lit(d) || self.lit_pins.contains(&(*x, *y));
                b.dot((*x, *y), (r * self.zoom).max(1.5), if chosen(d) { i.accent } else if on { i.lit } else { i.wire });
            }
        }
        for d in seen.iter().filter(|_| !self.bare).filter(|d| self.hidden != Some((d.id, d.ink))) {
            let c = if chosen(d) && d.ink != Ink::PinName { i.accent } else if lit(d) && d.ink == Ink::Label { i.lit } else { i.of_ink(d.ink) };
            self.words(d, c, &mut b);
        }
        let small = letters(readings::SIZE, self.zoom);
        for r in self.readings.iter().filter(|_| small >= 6.) {
            let c = if r.amps { i.accent } else { i.lit };
            b.text(r.at, r.text.clone(), small, r.side, i.faint(c, if self.stale { 0.4 } else { 0.9 }), Some(i.back.opacity(0.85)));
        }
        for (at, severity) in &self.places {
            let c = if *severity == Severity::Error { i.danger } else { i.warning };
            b.ring(*at, (self.zoom * 0.42).clamp(4., 11.), 1.5, c);
        }
        self.tools(line, &mut b);
    }

    fn words(&self, d: &Drawn, color: Hsla, b: &mut Brush) {
        if let What::Text { x, y, text, side, size } = &d.what {
            // Small words turn to noise from far away. Names of nets help longest.
            let small = letters(*size, self.zoom);
            let least = match d.ink { Ink::Label | Ink::Note => 4.5, Ink::PinName => 7.5, _ => 6. };
            if small >= least {
                b.text((*x, *y), text.clone(), small, *side, color, None);
            }
        }
    }

    fn tools(&self, line: f32, b: &mut Brush) {
        let i = &self.inks;
        if !self.ghost.is_empty() {
            let shapes = || self.ghost.iter().filter_map(|d| match &d.what { What::Shape(s) => Some(s), _ => None });
            b.strokes(shapes(), line + 6., i.faint(i.accent, 0.14));
            b.strokes(shapes(), line, i.accent);
            b.fills(shapes(), i.accent);
            self.ghost.iter().for_each(|d| self.words(d, i.accent, b));
        }
        for at in &self.ports {
            b.ring(*at, (self.zoom * 0.22).clamp(2.5, 6.), 1.2, i.accent.opacity(0.6));
        }
        if let Some((points, connects)) = &self.wire {
            let shape = [Shape::Line(points.clone())];
            b.strokes(shape.iter(), line + 5., i.faint(i.lit, 0.14));
            b.strokes(shape.iter(), line * 1.2, i.lit);
            if let (Some(a), Some(z)) = (points.first(), points.last()) {
                b.dot(*a, 3.5, i.lit);
                if *connects {
                    b.dot(*z, 3.5, i.accent);
                    b.ring(*z, 8., 2., i.accent);
                } else {
                    b.dot(*z, 2.5, i.lit);
                }
            }
        }
        if let Some(at) = self.pin {
            b.ring(at, (self.zoom * 0.3).clamp(4.5, 9.), 1.5, i.accent);
        }
        if let Some((p, q, touching)) = self.frame {
            let c = if touching { i.lit } else { i.accent };
            b.rect((p.0.min(q.0), p.1.min(q.1), p.0.max(q.0), p.1.max(q.1)), c.opacity(0.07), c.opacity(0.7), 2.);
        }
    }

    fn grid(&self, (l, t, r, bottom): (f32, f32, f32, f32), b: &mut Brush) {
        // At least 14 pixels apart, so that the grid stays quiet.
        let step = [1., 2., 5., 10., 20., 50.].into_iter().find(|s| s * self.zoom >= 14.).unwrap_or(100.);
        let half = if self.zoom > 30. { 1. } else { 0.75 };
        let mut y = (t / step).floor() * step;
        while y <= bottom {
            let mut x = (l / step).floor() * step;
            while x <= r {
                let strong = (x / step) as i32 % 5 == 0 && (y / step) as i32 % 5 == 0;
                b.dot((x, y), if strong { half + 0.35 } else { half }, if strong { self.inks.grid.opacity(0.42) } else { self.inks.grid });
                x += step;
            }
            y += step;
        }
    }
}

fn visible(d: &Drawn, (l, t, r, b): (f32, f32, f32, f32)) -> bool {
    let touches = |a: f32, c: f32, e: f32, f: f32| a <= r && e >= l && c <= b && f >= t;
    match &d.what {
        What::Shape(Shape::Line(p) | Shape::Fill(p)) => {
            let s = p.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |s, p| (s.0.min(p.0), s.1.min(p.1), s.2.max(p.0), s.3.max(p.1)));
            touches(s.0, s.1, s.2, s.3)
        }
        What::Shape(Shape::Circle { x, y, r } | Shape::Arc { x, y, r, .. }) => touches(x - r, y - r, x + r, y + r),
        What::Shape(Shape::Text { .. }) => false,
        What::Text { .. } => crate::schematic::stage::text_box(d).is_some_and(|(a, c, e, f)| touches(a, c, e, f)),
    }
}
