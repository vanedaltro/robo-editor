//! The view of what the program shows and does: the pictures of the simulated
//! displays, and the state of the pins below them. It is also the smallest
//! example of a full-screen view.

use crate::app::{App, View};
use crate::canvas::queue;
use crate::live::{Names, table};
use crate::view::{self, COPPER, DIM, SILK};
use anyhow::Result;
use solder_core::i2c::Screen;
use solder_core::lcd::Text;
use solder_core::spi::{Picture, rgb};
use std::sync::Arc;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetHandle, WidgetInput};
use termite::{Color, KeySymbol, Rect, Session, Size};

/// A picture as red, green and blue, with its form in braille for the rest.
#[derive(Clone)]
struct Shot {
    name: String,
    width: usize,
    pixels: Vec<u32>,
    dots: Vec<String>,
    ink: Color,
    /// One colour only, so dots lose nothing.
    plain: bool,
}

impl Shot {
    fn of_screen(name: String, s: &Screen) -> Self {
        let pixels = (0..Screen::HEIGHT).flat_map(|y| (0..Screen::WIDTH).map(move |x| if s.lit(x, y) { 0xbfe8ff } else { 0 }));
        Self { name, width: Screen::WIDTH, pixels: pixels.collect(), dots: s.braille(), ink: color(0xbfe8ff), plain: true }
    }

    fn of_picture(name: String, p: &Picture) -> Self {
        // A glass without its light is dark, whatever the pixels are.
        let light = p.brightness.clamp(0., 1.);
        let pixels = p.pixels.iter().map(|c| part(rgb(*c), light)).collect();
        Self { name, width: p.width.max(1), pixels, dots: p.braille(), ink: SILK, plain: false }
    }

    /// Dark dots on a green glass if there is room for each of them, or the letters.
    fn of_text(name: String, t: &Text) -> Self {
        let (width, pixels) = t.pixels();
        Self { name, width, pixels, dots: [t.framed(), t.drawings()].concat(), ink: SILK, plain: true }
    }

    /// In rows as the canvas of the desktop app draws them. Each LED is three pixels wide, with a gap.
    fn of_strip(name: String, colours: &[u32]) -> Self {
        let columns = solder_core::strip::columns(colours.len());
        // Dim LEDs would be black on a screen, though the eye sees them.
        let seen = |c: u32| [16, 8, 0].iter().fold(0, |all, s| all << 8 | (255. * ((c >> s & 255) as f32 / 255.).powf(0.45)) as u32);
        let (width, mut pixels) = (columns * 4, Vec::new());
        for row in colours.chunks(columns) {
            let mut line: Vec<u32> = row.iter().flat_map(|c| [seen(*c), seen(*c), seen(*c), 0]).collect();
            line.resize(width, 0);
            pixels.extend(line.repeat(2));
        }
        let dots = colours.chunks(columns).map(|row| row.iter().map(|c| if *c == 0 { '·' } else { '●' }).collect()).collect();
        Self { name, width, pixels, dots, ink: SILK, plain: false }
    }

    fn height(&self) -> usize {
        self.pixels.len() / self.width
    }

    /// The mean colour of the pixels that a small picture has one pixel for.
    fn mean(&self, x: usize, y: usize, wide: usize, high: usize) -> u32 {
        let (left, right) = (x * self.width / wide, ((x + 1) * self.width).div_ceil(wide));
        let (top, bottom) = (y * self.height() / high, ((y + 1) * self.height()).div_ceil(high));
        let mut sum = [0u32; 3];
        for row in top..bottom {
            for c in &self.pixels[row * self.width + left..row * self.width + right] {
                sum.iter_mut().zip([16, 8, 0]).for_each(|(s, shift)| *s += c >> shift & 255);
            }
        }
        let n = ((right - left) * (bottom - top)).max(1) as u32;
        sum.iter().fold(0, |all, s| all << 8 | s / n)
    }

    /// Columns and rows with two pixels in each cell, as large as fits but never enlarged.
    fn cells(&self, room: Size) -> (usize, usize) {
        let (w, h) = (self.width as f64, self.height() as f64);
        let scale = (room.columns as f64 / w).min(room.rows as f64 * 2. / h).min(1.);
        (((w * scale) as usize).max(1), ((h * scale / 2.) as usize).max(1))
    }
}

fn part(c: u32, light: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, s| all << 8 | ((c >> s & 255) as f32 * light) as u32)
}

fn color(c: u32) -> Color {
    Color::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Screens {
    shots: Vec<Shot>,
    pins: solder_core::live::Pins,
    names: Names,
    hint: &'static str,
    dots: bool,
    inputs: Vec<WidgetInput>,
}

pub struct Shown {
    pub view: WidgetHandle<Screens>,
    /// Dots of one colour instead of coloured blocks: finer, and without colours the only way.
    pub dots: bool,
}

impl Default for Shown {
    fn default() -> Self {
        Self { view: WidgetHandle::new(Screens::default()), dots: false }
    }
}

impl App {
    pub fn toggle_screens(&mut self, session: &mut Session) -> Result<()> {
        self.finish_move();
        self.prompt = None;
        self.view = if self.view == View::Screens { View::Code } else { View::Screens };
        self.show(session)?;
        self.focus_editor(session)
    }

    /// Hands the view what it shows next.
    pub fn show_screens(&self) {
        let mut shots = Vec::new();
        if let (Some(f), Some(c)) = (&self.frame, &self.circuit) {
            for p in &c.parts {
                let name = p.kind.spec().name.to_string();
                shots.extend(f.screens.get(&p.id).map(|s| Shot::of_screen(name.clone(), s)));
                shots.extend(f.pictures.get(&p.id).map(|s: &Arc<Picture>| Shot::of_picture(name.clone(), s)));
                shots.extend(f.texts.get(&p.id).map(|t| Shot::of_text(name.clone(), t)));
                shots.extend(f.strips.get(&p.id).map(|s| Shot::of_strip(name, s)));
            }
        }
        let hint = match (&self.link, self.pins.is_empty()) {
            (None, _) => "F5 starts the simulation. Its displays and pins show here, and the pins of a connected board.",
            (_, true) => "No pin reports yet. The sketch on a real board needs the helper: solder-cli pins --add-helper",
            _ => "",
        };
        self.screens.view.update(|v| {
            (v.shots, v.pins, v.hint, v.dots) = (shots, self.pins.clone(), hint, self.screens.dots);
            v.names = Names { board: Some(self.project.board), report: self.report.clone() };
        });
    }

    pub fn screens_input(&mut self) {
        for input in self.screens.view.update(|v| std::mem::take(&mut v.inputs)) {
            if matches!(input, WidgetInput::Key { key: KeySymbol::Character('b'), .. }) {
                self.screens.dots = !self.screens.dots;
            }
        }
    }

    pub fn screens_hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut keys = vec![("b", if self.screens.dots { "Colours" } else { "Fine dots" })];
        keys.extend(view::simulate(self).map(|what| ("F5", what)));
        keys.extend([("Alt+D", "Back"), ("F2", "Code"), ("F6", "Panel")]);
        keys
    }
}

impl CustomWidget for Screens {
    fn type_name(&self) -> &str {
        "screens"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _: &RenderContext<'_>) {
        let (wide, high) = (area.width as usize, area.height as usize);
        let ink = |c: Color| CellStyle::new().fg(c);
        if wide < 8 || high < 2 {
            return;
        }
        if !self.hint.is_empty() {
            for (row, line) in crate::assistant::wrap(self.hint, wide - 2).iter().take(high).enumerate() {
                buf.set_stringn(area.x + 1, area.y + row as i32, line, wide - 2, ink(DIM));
            }
            if self.shots.is_empty() && self.pins.is_empty() {
                return;
            }
        }
        // Without displays the pins have all the room.
        let pins = table(&self.pins, &self.names, wide - 2, if self.shots.is_empty() { high } else { (high / 3).max(1) });
        let above = if self.hint.is_empty() { 0 } else { 2 };
        let rows = high.saturating_sub(pins.len() + above);
        for (row, line) in pins.iter().enumerate() {
            let y = area.y + (if self.shots.is_empty() { above } else { high - pins.len() } + row) as i32;
            if y < area.y + high as i32 {
                buf.set_stringn(area.x + 1, y, line, wide - 2, ink(SILK));
            }
        }
        if rows < 2 {
            return;
        }
        let mut x = area.x + 1;
        for (ix, s) in self.shots.iter().enumerate() {
            let left = (area.x + area.width as i32 - x).max(0) as usize;
            let room = Size::new((left / (self.shots.len() - ix)).saturating_sub(2) as u16, rows as u16 - 1);
            if room.columns < 4 {
                return;
            }
            buf.set_stringn(x, area.y + above as i32, &s.name, room.columns as usize, ink(COPPER));
            let top = area.y + above as i32 + 1;
            // Small text cannot be read when it shrinks.
            if self.dots || s.plain && s.cells(room).0 < s.width {
                for (row, line) in s.dots.iter().take(room.rows as usize).enumerate() {
                    buf.set_stringn(x, top + row as i32, line, room.columns as usize, ink(s.ink));
                }
                x += s.dots.first().map_or(0, |l| l.chars().count()).min(room.columns as usize) as i32 + 2;
                continue;
            }
            let (w, h) = s.cells(room);
            for (row, col) in (0..h).flat_map(|r| (0..w).map(move |c| (r, c))) {
                let at = |y| color(s.mean(col, y, w, h * 2));
                buf.set_stringn(x + col as i32, top + row as i32, "▀", 1, CellStyle::new().fg(at(row * 2)).bg(at(row * 2 + 1)));
            }
            x += w.max(s.name.len().min(room.columns as usize)) as i32 + 2;
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(8, 2), Size::new(200, 100))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        queue(&mut self.inputs, event, false, context)
    }

    fn accessibility(&self) -> Accessibility {
        let shots: Vec<&str> = self.shots.iter().map(|s| s.name.as_str()).collect();
        Accessibility::default().label("Displays and pins").value(format!("{}\n{}", shots.join(", "), table(&self.pins, &self.names, 80, 100).join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_has_a_block_for_each_led() {
        let s = Shot::of_strip("x".into(), &[0xff0000, 0, 0x00ff00]);
        assert_eq!((s.width, s.height(), s.cells(Size::new(60, 10))), (12, 2, (12, 1)));
        assert_eq!((s.mean(1, 0, 12, 2), s.mean(3, 0, 12, 2), s.mean(9, 1, 12, 2)), (0xff0000, 0, 0x00ff00));
        assert_eq!((s.dots.join("/").as_str(), Shot::of_strip("x".into(), &[1; 40]).height()), ("●·●", 6));
    }

    #[test]
    fn a_text_display_shows_its_dots_or_its_letters() {
        let t = Text { columns: 16, rows: 2, cells: format!("{:32}", "Hi\u{1}").into_bytes(), own: [[31, 0, 0, 0, 0, 0, 0, 0]; 8], cursor: None, block: None, ink: 1., haze: 0., light: 1. };
        let s = Shot::of_text("x".into(), &t);
        assert_eq!((s.width, s.height()), (97, 19));
        assert!(s.plain && s.width > 16 * 5, "{}", s.width);
        let [glass, dark] = t.colours();
        assert!(s.pixels.contains(&glass) && s.pixels.contains(&dark));
        assert_eq!((s.dots.len(), s.dots[1].as_str()), (6, "│Hi①             │"));
        // Without contrast there is only the glass.
        assert!(!Shot::of_text("x".into(), &Text { ink: 0., ..t }).pixels.contains(&dark));
    }

    #[test]
    fn pictures_keep_their_shape_and_colours_when_they_shrink() {
        // Left half red, right half blue.
        let p = Picture { width: 128, pixels: (0..128 * 160).map(|i| if i % 128 < 64 { 0xf800 } else { 0x001f }).collect(), brightness: 1. };
        let s = Shot::of_picture("x".into(), &p);
        let (w, h) = s.cells(Size::new(76, 20));
        assert_eq!((w, h), (32, 20));
        assert_eq!((s.mean(0, 0, w, h * 2), s.mean(w - 1, h * 2 - 1, w, h * 2)), (0xff0000, 0x0000ff));
        // The light behind the glass is off.
        assert!(Shot::of_picture("x".into(), &Picture { brightness: 0., ..p }).pixels.iter().all(|c| *c == 0));
    }
}
