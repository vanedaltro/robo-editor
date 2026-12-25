//! Draws curves over time, frequency or a swept source in braille dots. Curves with the same
//! unit share a strip, so volts and amperes, or gain and phase, stand above each other.

use crate::canvas::queue;
use crate::view::{BLUE, COPPER, DIM, GREEN, RED, SILK, YELLOW};
use solder_core::spice::{measure, value};
use std::cell::Cell;
use std::sync::Arc;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetInput};
use termite::{Color, Rect, Size};

const COLOURS: [Color; 7] = [YELLOW, BLUE, GREEN, RED, super::scene::READING, super::scene::SYMBOL, SILK];
/// For terminals without colours, and those without braille.
const SIGNS: [char; 7] = ['*', 'o', '+', 'x', '#', '%', '@'];
const GRID: Color = Color::Rgb(0x2b, 0x3d, 0x35);
/// Room for the numbers at the left.
const SIDE: i32 = 9;

pub struct Curve {
    pub name: String,
    /// The one of [`Shown::chosen`] it belongs to, for its colour and the keys.
    pub of: usize,
    pub unit: String,
    pub y: Vec<f64>,
    /// Curves with other values of a stepped parameter have points of their own.
    pub x: Arc<Vec<f64>>,
}

#[derive(Clone, Default)]
pub struct Shown {
    pub curves: Arc<Vec<Curve>>,
    /// The curve that the keys are about.
    pub at: usize,
    pub unit: String,
    pub range: (f64, f64),
    pub log: bool,
    /// The two cursors.
    pub a: Option<f64>,
    pub b: Option<f64>,
    /// Lines of the table beside the curves, the first ones as headings.
    pub table: Vec<(String, Option<usize>)>,
    pub hint: String,
    pub mono: bool,
    pub plain: bool,
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Graph {
    pub shown: Shown,
    pub inputs: Vec<WidgetInput>,
    /// Where the curves were drawn: left, top, width and height in cells.
    plot: Cell<(i32, i32, i32, i32)>,
}

/// Round numbers over a range, about `most` of them.
fn ticks(from: f64, to: f64, most: i32) -> Vec<f64> {
    let found = steps(from, to, most, &[1., 2., 5., 10.]);
    // One number does not make a scale.
    if found.len() < 2 { steps(from, to, most * 3, &[1., 2., 5., 10.]) } else { found }
}

/// Angles in parts of a turn.
fn angles(from: f64, to: f64, most: i32) -> Vec<f64> {
    let raw = (to - from) / f64::from(most.max(1));
    if raw < 15. {
        return ticks(from, to, most);
    }
    let step = [45., 90., 180., 360.].into_iter().find(|s| *s >= raw).unwrap_or(720.);
    ((from / step).ceil() as i64..).map(|i| i as f64 * step).take_while(|v| *v <= to).collect()
}

fn steps(from: f64, to: f64, most: i32, sizes: &[f64]) -> Vec<f64> {
    let raw = (to - from) / f64::from(most.max(1));
    if !(raw.is_finite() && raw > 0.) {
        return Vec::new();
    }
    let size = 10f64.powf(raw.log10().floor());
    let step = sizes.iter().map(|m| m * size).find(|s| *s >= raw * 0.999).unwrap_or(raw);
    let first = (from / step - 1e-9).ceil();
    (0..=most * 3).map(|i| (first + f64::from(i)) * step).take_while(|v| *v <= to + step * 1e-9).map(|v| if v.abs() < step * 1e-9 { 0. } else { v }).collect()
}

/// Powers of ten, with 2 and 5 between them where there are few.
fn decades(from: f64, to: f64, most: i32) -> Vec<f64> {
    let (first, last) = (from.log10().floor() as i32, to.log10().ceil() as i32);
    let every = ((last - first) / most.max(1)).max(1);
    let between: &[f64] = if last - first <= most / 3 { &[1., 2., 5.] } else { &[1.] };
    (first..=last).filter(|e| (e - first) % every == 0).flat_map(|e| between.iter().map(move |m| m * 10f64.powi(e))).filter(|v| *v >= from * 0.999 && *v <= to * 1.001).collect()
}

/// A number at an axis, without a space, so that it is one word.
pub fn mark(v: f64, unit: &str) -> String {
    let text = match unit {
        // `1 kdB` helps nobody.
        "dB" | "°" => value::format_with(v, 4) + unit,
        _ => value::show(v, unit),
    };
    text.replace(' ', "")
}

impl Shown {
    pub fn place(&self, x: f64) -> f64 {
        let (from, to) = self.range;
        if self.log { (x.max(1e-300) / from).ln() / (to / from).ln() } else { (x - from) / (to - from) }
    }

    pub fn value(&self, place: f64) -> f64 {
        let (from, to) = self.range;
        if self.log { from * (to / from).powf(place) } else { from + (to - from) * place }
    }

    /// The units, in the order of their strips.
    fn units(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for c in self.curves.iter() {
            if !out.contains(&c.unit.as_str()) {
                out.push(&c.unit);
            }
        }
        out
    }

    fn legend(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for c in self.curves.iter() {
            // One name for all steps of a curve, and the value at the cursor for a single one.
            if self.curves.iter().filter(|o| o.of == c.of && o.unit == c.unit).count() > 1 {
                let name = c.name.split(", ").next().unwrap_or(&c.name).to_string();
                if !out.iter().any(|(n, of)| *of == c.of && *n == name) {
                    out.push((name, c.of));
                }
                continue;
            }
            let here = self.a.and_then(|a| measure::value_at(&c.x, &c.y, a)).map(|v| format!(" {}", mark(v, &c.unit))).unwrap_or_default();
            out.push((format!("{}{here}", c.name), c.of));
        }
        out
    }

    fn ink(&self, of: usize) -> Color {
        COLOURS[of % COLOURS.len()]
    }
}

struct Canvas {
    wide: i32,
    high: i32,
    cells: Vec<(u8, usize)>,
}

impl Canvas {
    fn dot(&mut self, x: i32, y: i32, of: usize) {
        const BITS: [[u8; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];
        if (0..self.wide * 2).contains(&x) && (0..self.high * 4).contains(&y) {
            let c = &mut self.cells[(y / 4 * self.wide + x / 2) as usize];
            *c = (c.0 | BITS[(y % 4) as usize][(x % 2) as usize], of);
        }
    }

    fn line(&mut self, a: (f64, f64), b: (f64, f64), of: usize) {
        // What lies far outside is cut, or a steep line would take for ever.
        let limit = |v: f64, most: i32| v.clamp(-1., f64::from(most) + 1.);
        let n = (limit(b.0, self.wide * 2) - limit(a.0, self.wide * 2)).abs().max((limit(b.1, self.high * 4) - limit(a.1, self.high * 4)).abs()).ceil().max(1.);
        for i in 0..=n as i32 {
            let t = f64::from(i) / n;
            self.dot((a.0 + (b.0 - a.0) * t).floor() as i32, (a.1 + (b.1 - a.1) * t).floor() as i32, of);
        }
    }
}

impl Graph {
    /// The value under a column, which can lie outside of the curves.
    pub fn value_at(&self, column: u16) -> f64 {
        let (left, _, wide, _) = self.plot.get();
        self.shown.value((f64::from(i32::from(column) - left) + 0.5) / f64::from(wide.max(1)))
    }

    /// How much of the range one cell is.
    pub fn cells(&self) -> i32 {
        self.plot.get().2.max(1)
    }

    fn strip(&self, unit: &str, area: Rect, buf: &mut Buffer) {
        let s = &self.shown;
        let (wide, high) = (area.width as i32, area.height as i32);
        let curves: Vec<&Curve> = s.curves.iter().filter(|c| c.unit == unit).collect();
        let (from, to) = s.range;
        // The chosen curve comes last, on top of the others.
        let mut thin: Vec<(usize, Vec<(f64, f64)>)> = curves.iter().map(|c| (c.of, measure::thin(&c.x, &c.y, from, to, wide as usize * 2, s.log))).collect();
        thin.sort_by_key(|t| t.0 == s.at);
        let seen = || thin.iter().flat_map(|t| &t.1).filter(|p| p.0 >= from && p.0 <= to && p.1.is_finite()).map(|p| p.1);
        // Two points far apart can both lie outside of what is seen.
        let all = || thin.iter().flat_map(|t| &t.1).filter(|p| p.1.is_finite()).map(|p| p.1);
        let limits = |v: &mut dyn Iterator<Item = f64>| v.fold(None, |a: Option<(f64, f64)>, y| Some(a.map_or((y, y), |a| (a.0.min(y), a.1.max(y)))));
        let Some((mut low, mut high_y)) = limits(&mut seen()).or_else(|| limits(&mut all())) else { return };
        let room = if high_y - low <= 1e-9 * high_y.abs().max(1e-12) { if high_y == 0. { 1. } else { high_y.abs() * 0.1 } } else { (high_y - low) * 0.04 };
        (low, high_y) = (low - room, high_y + room);
        let y_of = |v: f64| (high_y - v) / (high_y - low) * f64::from(high * 4) - 0.5;
        let x_of = |v: f64| s.place(v) * f64::from(wide * 2);

        let dim = CellStyle::new().fg(GRID);
        let dot = if s.plain { "." } else { "┈" };
        let bar = if s.plain { ":" } else { "┊" };
        for v in if s.log { decades(from, to, wide / 9) } else { ticks(from, to, wide / 12) } {
            let x = (x_of(v) / 2.) as i32;
            for y in (0..high).filter(|_| (0..wide).contains(&x)) {
                buf.set_string(area.x + x, area.y + y, bar, dim);
            }
        }
        let rows = (high / 3).max(2);
        for v in if unit == "°" { angles(low, high_y, rows) } else { ticks(low, high_y, rows) } {
            let y = (y_of(v) / 4.).floor() as i32;
            if (0..high).contains(&y) {
                buf.set_string(area.x, area.y + y, &dot.repeat(wide as usize), dim);
                let text = mark(v, unit);
                buf.set_stringn(area.x - 1 - (text.chars().count() as i32).min(SIDE - 1), area.y + y, &text, SIDE as usize - 1, CellStyle::new().fg(DIM));
            }
        }
        let mut canvas = Canvas { wide, high, cells: vec![(0, 0); (wide * high).max(0) as usize] };
        for (of, points) in &thin {
            for w in points.windows(2).filter(|w| w[0].1.is_finite() && w[1].1.is_finite()) {
                canvas.line((x_of(w[0].0), y_of(w[0].1)), (x_of(w[1].0), y_of(w[1].1)), *of);
            }
        }
        let signs = s.plain || s.mono;
        for (i, (dots, of)) in canvas.cells.iter().enumerate().filter(|(_, c)| c.0 != 0) {
            let glyph = if signs { SIGNS[of % SIGNS.len()] } else { char::from_u32(0x2800 + u32::from(*dots)).unwrap_or(' ') };
            let style = CellStyle::new().fg(s.ink(*of));
            buf.set_string(area.x + i as i32 % wide, area.y + i as i32 / wide, glyph.encode_utf8(&mut [0; 4]), if *of == s.at { style.bold() } else { style });
        }
        for (at, ink, name) in [(s.b, BLUE, "B"), (s.a, COPPER, "A")] {
            let Some(x) = at.map(|v| (x_of(v) / 2.) as i32).filter(|x| (0..wide).contains(x)) else { continue };
            for y in 0..high {
                if canvas.cells[(y * wide + x) as usize].0 == 0 {
                    buf.set_string(area.x + x, area.y + y, if s.plain { "|" } else { "│" }, CellStyle::new().fg(ink));
                } else if !s.mono {
                    buf.set_style(Rect::new(area.x + x, area.y + y, 1, 1), CellStyle::new().bg(Color::Rgb(0x3a, 0x3a, 0x2a)));
                }
            }
            buf.set_string(area.x + x, area.y, name, CellStyle::new().fg(ink).bold());
        }
    }
}

impl CustomWidget for Graph {
    fn type_name(&self) -> &str {
        "curves"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _: &RenderContext<'_>) {
        let s = &self.shown;
        let (wide, high) = (area.width as i32, area.height as i32);
        self.plot.set((SIDE, 0, wide - SIDE, high));
        for (i, l) in s.hint.lines().enumerate().take(high.max(0) as usize) {
            buf.set_stringn(area.x + 2, area.y + 1 + i as i32, l, (wide - 3).max(0) as usize, CellStyle::new().fg(DIM));
        }
        if s.curves.is_empty() || wide < 24 || high < 5 {
            return;
        }
        // The table takes the right side, or everything where there is little room.
        let table = s.table.iter().map(|t| t.0.chars().count() as i32).max().map_or(0, |w| w + 2);
        let (table, wide) = if table == 0 { (0, wide) } else if wide - table >= 40 { (table, wide - table) } else { (wide, 0) };
        for (i, (text, of)) in s.table.iter().enumerate().take(if table > 0 { high as usize } else { 0 }) {
            let ink = of.map_or(SILK, |of| s.ink(of));
            let style = if of.is_some() { CellStyle::new().fg(ink).bold() } else { CellStyle::new().fg(ink) };
            let cut = i as i32 == high - 1 && s.table.len() as i32 > high;
            let text = if cut { ".. more: Up, Down" } else { text };
            buf.set_stringn(area.x + wide + 1, area.y + i as i32, text, (table - 1).max(0) as usize, style);
        }
        if wide == 0 {
            return;
        }
        // The names, on as many lines as they need.
        let (mut x, mut y) = (0, 0);
        for (text, of) in s.legend() {
            let long = text.chars().count() as i32 + 4;
            if x > 0 && x + long > wide {
                (x, y) = (0, y + 1);
            }
            if y > (high / 5).min(3) {
                break;
            }
            let style = CellStyle::new().fg(s.ink(of));
            let sign = if s.plain || s.mono { SIGNS[of % SIGNS.len()] } else if of == s.at { '◆' } else { '─' };
            buf.set_string(area.x + x, area.y + y, sign.encode_utf8(&mut [0; 4]), style);
            buf.set_stringn(area.x + x + 2, area.y + y, &text, (wide - x - 2).max(0) as usize, if of == s.at { style.bold().underlined() } else { style });
            x += long;
        }
        let top = y + 1;
        let units = s.units();
        // A strip with fewer rows would say nothing.
        let count = (units.len() as i32).min(((high - top - 1) / 3).max(1));
        let inner = Rect::new(area.x + SIDE, area.y + top, (wide - SIDE) as u16, (high - top - 1).max(1) as u16);
        self.plot.set((SIDE, top, inner.width as i32, inner.height as i32));
        let gaps = count - 1;
        let each = (inner.height as i32 - gaps) / count;
        for (i, unit) in units.iter().take(count as usize).enumerate() {
            let y = inner.y + i as i32 * (each + 1);
            let rows = if i as i32 == count - 1 { inner.y + inner.height as i32 - y } else { each };
            self.strip(unit, Rect::new(inner.x, y, inner.width, rows.max(1) as u16), buf);
        }
        // The numbers below, with what does not fit left out.
        let mut free = 0;
        let (from, to) = s.range;
        for v in if s.log { decades(from, to, inner.width as i32 / 9) } else { ticks(from, to, inner.width as i32 / 12) } {
            let text = mark(v, &s.unit);
            let long = text.chars().count() as i32;
            let x = ((s.place(v) * f64::from(inner.width)) as i32 - long / 2).clamp(0, (inner.width as i32 - long).max(0));
            if x >= free {
                buf.set_string(inner.x + x, area.y + high - 1, &text, CellStyle::new().fg(DIM));
                free = x + long + 1;
            }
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
        let words = self.shown.legend().into_iter().map(|l| l.0).collect::<Vec<_>>().join(", ");
        Accessibility::default().label("Curves").value(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_have_round_numbers() {
        assert_eq!(ticks(0., 5e-3, 5).iter().map(|v| mark(*v, "s")).collect::<Vec<_>>(), ["0s", "1ms", "2ms", "3ms", "4ms", "5ms"]);
        assert_eq!(ticks(-1.04, 1.04, 4), [-1., 0., 1.]);
        assert_eq!(decades(10., 1e6, 8).len(), 6);
        assert_eq!(decades(100., 1000., 9), [100., 200., 500., 1000.]);
        assert!(ticks(1., 1., 5).is_empty() && ticks(0., f64::NAN, 5).is_empty());
    }
}
