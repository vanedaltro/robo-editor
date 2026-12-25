//! The drawing as a widget: which part of the sheet is seen, what lies under the mouse, and
//! the card on top of it, such as the form of a part.

use super::card::Shown;
use super::pen::{Pen, ZOOMS, Zoom};
use super::scene::Scene;
use crate::canvas::queue;
use crate::view::{COPPER, DIM, RED, SILK};
use std::cell::{Cell, RefCell};
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetInput};
use termite::{Color, Rect, Size};

const BACK: Color = Color::Rgb(0x10, 0x20, 0x1a);
const HERE: Color = Color::Rgb(0x2a, 0x6a, 0x50);

/// Which cells of the drawing the screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Camera {
    zoom: usize,
    left: i32,
    top: i32,
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Drawing {
    pub scene: Scene,
    pub card: Option<Shown>,
    /// What to read when there is nothing to draw.
    pub hint: String,
    /// In words, for screen readers.
    pub words: String,
    pub inputs: Vec<WidgetInput>,
    camera: Cell<Camera>,
    size: Cell<(i32, i32)>,
    /// Shows all of this box in the next frame: left, top, right, bottom.
    fit: Cell<Option<(f32, f32, f32, f32)>>,
    /// Keeps the cursor in sight. Off after scrolling with the mouse.
    follow: Cell<bool>,
    /// Where the card was drawn, and its first row.
    card_at: Cell<(i32, i32, i32, i32)>,
    card_top: Cell<usize>,
    texts: RefCell<Vec<(i32, i32, i32, u32)>>,
}

impl Drawing {
    pub fn zoom(&self) -> Zoom {
        ZOOMS[self.camera.get().zoom]
    }

    pub fn fit(&self, around: (f32, f32, f32, f32)) {
        self.fit.set(Some(around));
    }

    pub fn follow(&self) {
        self.follow.set(true);
    }

    /// A step nearer or further away, with the cursor in the middle.
    pub fn zoom_by(&self, by: isize) -> bool {
        let c = self.camera.get();
        let zoom = c.zoom.saturating_add_signed(by).min(ZOOMS.len() - 1);
        self.camera.set(Camera { zoom, ..c });
        self.centre();
        zoom != c.zoom
    }

    pub fn centre(&self) {
        let (c, z, (w, h)) = (self.camera.get(), self.zoom(), self.size.get());
        let at = self.scene.cursor;
        self.camera.set(Camera { left: at.x * z.0 - w / 2, top: at.y * z.1 - h / 2, ..c });
    }

    pub fn pan(&self, columns: i32, rows: i32) {
        let c = self.camera.get();
        self.camera.set(Camera { left: c.left + columns, top: c.top + rows, ..c });
        self.follow.set(false);
    }

    /// The place on the grid under a cell, with its fractions.
    pub fn place(&self, column: u16, row: u16) -> (f32, f32) {
        let (c, z) = (self.camera.get(), self.zoom());
        ((column as i32 + c.left) as f32 / z.0 as f32, (row as i32 + c.top) as f32 / z.1 as f32)
    }

    /// Whose name or value is written there.
    pub fn text_at(&self, column: u16, row: u16) -> Option<u32> {
        let (column, row) = (column as i32, row as i32);
        self.texts.borrow().iter().find(|t| t.1 == row && (t.0..t.0 + t.2).contains(&column)).map(|t| t.3).filter(|id| *id != 0)
    }

    /// The row of the card under a cell. None beside the card.
    pub fn card_row(&self, column: u16, row: u16) -> Option<usize> {
        let (x, y, w, h) = self.card_at.get();
        let (column, row) = (column as i32 - x, row as i32 - y);
        (self.card.is_some() && (0..w).contains(&column) && (1..h).contains(&row)).then(|| self.card_top.get() + row as usize - 1)
    }

    fn aim(&self, wide: i32, high: i32) {
        let mut c = self.camera.get();
        if let Some((l, t, r, b)) = self.fit.take() {
            // Names stand beside the parts, so there is more on the right.
            let (l, t, r, b) = (l - 1., t - 1., r + 1., b + 1.);
            let fits = |z: &Zoom| ((r - l) * z.0 as f32) < wide as f32 && ((b - t) * z.1 as f32) < high as f32 + 1.;
            // The nearest step is for a close look, not for a small circuit.
            c.zoom = ZOOMS[..2].iter().rposition(fits).unwrap_or(0);
            let z = ZOOMS[c.zoom];
            c.left = ((l + r) / 2. * z.0 as f32) as i32 - wide / 2;
            c.top = ((t + b) / 2. * z.1 as f32).round() as i32 - high / 2;
            self.follow.set(true);
        }
        if self.follow.get() {
            let z = ZOOMS[c.zoom];
            let reveal = |from: i32, at: i32, size: i32, margin: i32| {
                let margin = margin.min((size - 1) / 2).max(0);
                from.min(at - margin).max(at + margin + 1 - size)
            };
            // Beside the card, if there is room for both.
            let card = self.card.as_ref().map_or(0, |c| c.wide() + 1);
            let seen = if wide - card > 24 { wide - card } else { wide };
            c.left = reveal(c.left, self.scene.cursor.x * z.0, seen, z.0 * 2);
            c.top = reveal(c.top, self.scene.cursor.y * z.1, high, z.1);
        }
        self.camera.set(c);
    }

    fn paint_card(&self, card: &Shown, area: Rect, buf: &mut Buffer) {
        let (wide, high) = (area.width as i32, area.height as i32);
        let w = card.wide().min(wide);
        let h = (card.rows.len() as i32 + 1).min(high);
        if w < 8 || h < 2 {
            return;
        }
        let (x, y) = (area.x + wide - w, area.y);
        self.card_at.set((wide - w, 0, w, h));
        buf.fill(Rect::new(x, y, w as u16, h as u16), " ", CellStyle::new().fg(SILK).bg(BACK));
        let ink = |c: Color| CellStyle::new().fg(c);
        buf.set_stringn(x + 1, y, &card.title, w as usize - 2, ink(COPPER).bold());
        let rows = h as usize - 1;
        let top = self.card_top.get().min(card.at).max((card.at + 1).saturating_sub(rows));
        self.card_top.set(top);
        for (i, r) in card.rows.iter().enumerate().skip(top).take(rows) {
            let y = y + 1 + (i - top) as i32;
            if i == card.at && !card.reads {
                buf.set_style(Rect::new(x, y, w as u16, 1), CellStyle::new().bg(HERE));
                buf.set_stringn(x, y, "▸", 1, ink(COPPER));
            }
            let room = w as usize - 2;
            let detail = r.right.chars().count().min(room / 2);
            let left = room - if detail > 0 { detail + 1 } else { 0 };
            let after = buf.set_stringn(x + 1, y, &r.left, left, if r.wrong { ink(RED) } else if r.head { ink(DIM) } else { ink(SILK) });
            if let Some((text, caret)) = &r.typed {
                let room = (x + w - 1 - after).max(1) as usize;
                // The caret stays in sight in a long text.
                let skip = (caret + 1).saturating_sub(room);
                let shown: String = text.chars().skip(skip).take(room).collect();
                buf.set_stringn(after, y, &shown, room, ink(if r.dim { DIM } else { SILK }).bold());
                if i == card.at {
                    buf.set_style(Rect::new(after + (caret - skip) as i32, y, 1, 1), CellStyle::new().reversed());
                }
            }
            buf.set_stringn(x + w - 1 - detail as i32, y, &r.right, detail, ink(DIM));
        }
    }
}

impl CustomWidget for Drawing {
    fn type_name(&self) -> &str {
        "schematic"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        let (wide, high) = (area.width as i32, area.height as i32);
        self.size.set((wide, high));
        self.aim(wide, high);
        let c = self.camera.get();
        let mut pen = Pen::new(wide, high, ZOOMS[c.zoom], (c.left, c.top), self.scene.plain);
        self.texts.replace(self.scene.paint(&mut pen, ZOOMS[c.zoom], context.focused()));
        pen.show(area, buf);
        for (i, line) in self.hint.lines().enumerate() {
            buf.set_stringn(area.x + 2, area.y + 1 + i as i32, line, (wide - 3).max(0) as usize, CellStyle::new().fg(DIM));
        }
        if let Some(card) = &self.card {
            self.paint_card(card, area, buf);
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 5), Size::new(200, 60))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        queue(&mut self.inputs, event, true, context)
    }

    fn accessibility(&self) -> Accessibility {
        Accessibility::default().label("Schematic").value(self.words.clone())
    }
}
