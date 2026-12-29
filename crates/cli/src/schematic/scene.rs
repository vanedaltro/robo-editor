//! Puts a sheet on the screen: symbols, wires and names, and what the editor adds to them,
//! such as the cursor and the voltages of a simulation.

use super::pen::{Look, Pen, Zoom};
use crate::view::{BLUE, COPPER, DIM, GREEN, RED, SILK, YELLOW};
use solder_core::pins::Severity;
use solder_core::schematic::draw::{Drawn, Ink, Side, What};
use solder_core::schematic::edit::Ids;
use solder_core::schematic::symbols::Shape;
use solder_core::schematic::{Point, pt};
use std::sync::Arc;
use termite::Color;

pub const SYMBOL: Color = Color::Rgb(0xf0, 0xa0, 0x75);
const CHOSEN: Color = Color::Rgb(0x6a, 0x4a, 0x12);
const FAR: Color = Color::Rgb(0x3a, 0x50, 0x46);
pub const READING: Color = Color::Rgb(0xc3, 0x9b, 0xf0);

/// Everything that is drawn. The app fills it before each frame.
#[derive(Clone, Default)]
pub struct Scene {
    pub drawn: Arc<Vec<Drawn>>,
    /// What follows the cursor: a new part, or a wire on its way.
    pub ghost: Vec<Drawn>,
    pub chosen: Ids,
    pub cursor: Point,
    /// The other corner of a box that chooses what is in it.
    pub corner: Option<Point>,
    pub faults: Vec<(Point, Severity)>,
    /// Voltages and currents, each at the place it belongs to.
    pub readings: Vec<(f32, f32, String)>,
    /// Without colours, what is chosen is shown in reverse.
    pub mono: bool,
    pub plain: bool,
}

fn colour(ink: Ink) -> Color {
    match ink {
        Ink::Symbol => SYMBOL,
        Ink::Wire | Ink::Bus | Ink::Junction => GREEN,
        Ink::Label => BLUE,
        Ink::Name => COPPER,
        Ink::Value => SILK,
        Ink::PinName | Ink::Directive | Ink::Note => DIM,
        Ink::Pin | Ink::Missing => RED,
    }
}

struct Text<'a> {
    id: u32,
    x: i32,
    y: i32,
    text: &'a str,
    look: Look,
    /// Names may move out of the way, but only a little.
    free: bool,
}

impl Scene {
    fn look(&self, id: u32, ink: Ink) -> Look {
        let mut look = Look::new(colour(ink));
        // Bold lines are thick ones.
        look.bold = matches!(ink, Ink::Name | Ink::Bus | Ink::Junction);
        if id != 0 && self.chosen.contains(&id) {
            (look.ink, look.bold, look.reverse) = (YELLOW, true, self.mono && matches!(ink, Ink::Name | Ink::Label | Ink::Value));
        }
        look
    }

    /// Returns where the texts went, for the mouse: column, row, length and whose it is.
    pub fn paint(&self, pen: &mut Pen, zoom: Zoom, focused: bool) -> Vec<(i32, i32, i32, u32)> {
        let mut spots = Vec::new();
        self.paint_dots(pen, zoom);
        let mut texts = Vec::new();
        for (list, ghost) in [(&*self.drawn, false), (&self.ghost, true)] {
            for d in list {
                let mut look = self.look(d.id, d.ink);
                if ghost {
                    (look.ink, look.bold) = (YELLOW, true);
                }
                match &d.what {
                    What::Shape(Shape::Circle { x, y, .. }) if matches!(d.ink, Ink::Junction | Ink::Pin) => {
                        let (x, y) = pen.cell(*x, *y);
                        pen.sign(x, y, if d.ink == Ink::Pin { '○' } else { '●' }, look);
                    }
                    What::Shape(s) => pen.shape(s, look),
                    What::Text { x, y, text, side, .. } => texts.push(self.placed(pen, zoom, d, (*x, *y), text, *side, look)),
                }
            }
        }
        // First those that stay where they are, so that the others see them.
        texts.sort_by_key(|t| t.free);
        for t in &texts {
            let long = t.text.chars().count() as i32;
            let ways = [(0, 0), (1, 0), (0, -1), (0, 1), (2, 0), (-1, 0), (1, -1), (1, 1), (-long - 6, 0)];
            let to = if t.free { ways.into_iter().min_by_key(|(x, y)| pen.cost(t.x + x, t.y + y, long)).unwrap_or_default() } else { (0, 0) };
            pen.text(t.x + to.0, t.y + to.1, t.text, t.look);
            spots.push((t.x + to.0, t.y + to.1, long, t.id));
        }
        for (x, y, text) in &self.readings {
            let (x, y) = pen.cell(*x, *y);
            let long = text.chars().count() as i32;
            let ways = [(0, 0), (1, 0), (0, -1), (0, 1), (2, -1), (-long, -1), (2, 1), (-long, 1), (0, -2), (0, 2)];
            let (dx, dy) = ways.into_iter().min_by_key(|(dx, dy)| pen.cost(x + dx - 1, y + dy, long + 2)).unwrap_or_default();
            pen.text(x + dx, y + dy, text, Look { back: None, ..Look::new(READING) });
        }
        for (at, severity) in &self.faults {
            let (x, y) = pen.cell(at.x as f32, at.y as f32);
            let mut look = Look::new(crate::view::severity_color(*severity));
            (look.bold, look.reverse) = (true, true);
            pen.sign(x, y, '!', look);
        }
        if let Some(c) = self.corner {
            self.paint_box(pen, c);
        }
        let (x, y) = pen.cell(self.cursor.x as f32, self.cursor.y as f32);
        if focused {
            // Something to see also where the drawing is empty.
            pen.tint(x, y, |l| (l.ink, l.back, l.reverse) = (Color::Rgb(0x0b, 0x11, 0x0e), Some(COPPER), false));
            if self.mono {
                pen.tint(x, y, |l| (l.back, l.reverse) = (None, true));
            }
        } else {
            pen.tint(x, y, |l| l.back = Some(CHOSEN));
        }
        spots
    }

    /// The grid, every few units, so that places can be compared.
    fn paint_dots(&self, pen: &mut Pen, zoom: Zoom) {
        let every = if zoom.0 < 4 { 4 } else { 2 };
        let (columns, rows) = pen.size();
        let (left, top) = pen.corner(zoom);
        let first = |v: i32| v.div_euclid(every) * every;
        for y in (first(top)..=top + rows / zoom.1 + every).step_by(every as usize) {
            for x in (first(left)..=left + columns / zoom.0 + every).step_by(every as usize) {
                let (cx, cy) = pen.cell(x as f32, y as f32);
                pen.sign(cx, cy, '·', Look::new(FAR));
                pen.lift(cx, cy);
            }
        }
    }

    fn paint_box(&self, pen: &mut Pen, corner: Point) {
        let (a, b) = (pt(corner.x.min(self.cursor.x), corner.y.min(self.cursor.y)), pt(corner.x.max(self.cursor.x), corner.y.max(self.cursor.y)));
        let ((l, t), (r, d)) = (pen.cell(a.x as f32, a.y as f32), pen.cell(b.x as f32, b.y as f32));
        for y in t..=d {
            for x in l..=r {
                if self.mono { pen.tint(x, y, |k| k.reverse = true) } else { pen.tint(x, y, |k| k.back = Some(CHOSEN)) }
            }
        }
    }

    fn placed<'a>(&self, pen: &Pen, zoom: Zoom, d: &Drawn, (x, y): (f32, f32), text: &'a str, side: Side, look: Look) -> Text<'a> {
        let (cx, mut cy) = pen.cell(x, y);
        let long = text.chars().count() as i32;
        // One row for each unit is not enough for a name above its value.
        if zoom.1 == 1 && side == Side::Left && (y - y.round()).abs() > 0.3 && matches!(d.ink, Ink::Name | Ink::Value) {
            cy = pen.cell(x, y.floor()).1;
        }
        let cx = match side {
            Side::Left => cx,
            Side::Centre => cx - long / 2,
            Side::Right => cx - long + 1,
        };
        Text { id: d.id, x: cx, y: cy, text, look, free: matches!(d.ink, Ink::Name | Ink::Value | Ink::Label) }
    }
}
