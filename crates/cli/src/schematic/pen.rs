//! Draws strokes and texts in terminal cells. Straight lines along the grid become box
//! characters, which join without gaps. Everything else is made of braille dots, eight to a
//! cell. A cell that has both is drawn with dots alone, so that nothing is lost.

use solder_core::schematic::symbols::Shape;
use termite::immediate::{Buffer, CellStyle};
use termite::{Color, Rect};

const UP: u8 = 1;
const RIGHT: u8 = 2;
const DOWN: u8 = 4;
const LEFT: u8 = 8;

/// The bit of each braille dot, by row and column.
const DOTS: [[u8; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];

/// How something looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub ink: Color,
    pub back: Option<Color>,
    pub bold: bool,
    /// For terminals without colours.
    pub reverse: bool,
}

impl Look {
    pub fn new(ink: Color) -> Self {
        Self { ink, back: None, bold: false, reverse: false }
    }

    fn style(self) -> CellStyle {
        let s = CellStyle::new().fg(self.ink);
        let s = if self.bold { s.bold() } else { s };
        let s = if self.reverse { s.reversed() } else { s };
        self.back.map_or(s, |b| s.bg(b))
    }
}

#[derive(Clone, Copy, Default)]
struct Cell {
    /// Directions in which a line leaves the middle.
    line: u8,
    /// Dots of what is not a straight line.
    dots: u8,
    /// Dots of the straight lines, for a cell that needs both.
    also: u8,
    sign: Option<char>,
    text: bool,
    /// The sign gives way to everything else.
    under: bool,
    look: Option<Look>,
}

/// Columns and rows for one unit of the grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom(pub i32, pub i32);

pub const ZOOMS: [Zoom; 3] = [Zoom(2, 1), Zoom(4, 2), Zoom(6, 3)];

/// A drawing in the making. Cells count from its top left corner.
pub struct Pen {
    wide: i32,
    high: i32,
    cells: Vec<Cell>,
    zoom: Zoom,
    /// The cell of the grid's origin.
    origin: (i32, i32),
    /// Only characters that every terminal has.
    plain: bool,
}

impl Pen {
    /// `left` and `top` say which cell of the drawing is in the top left corner.
    pub fn new(wide: i32, high: i32, zoom: Zoom, (left, top): (i32, i32), plain: bool) -> Self {
        let (wide, high) = (wide.max(0), high.max(0));
        Self { wide, high, cells: vec![Cell::default(); (wide * high) as usize], zoom, origin: (-left, -top), plain }
    }

    /// The cell of a place on the grid.
    pub fn cell(&self, x: f32, y: f32) -> (i32, i32) {
        ((x * self.zoom.0 as f32).round() as i32 + self.origin.0, (y * self.zoom.1 as f32).round() as i32 + self.origin.1)
    }

    pub fn size(&self) -> (i32, i32) {
        (self.wide, self.high)
    }

    /// The place on the grid at the top left corner, or just outside.
    pub fn corner(&self, zoom: Zoom) -> (i32, i32) {
        ((-self.origin.0).div_euclid(zoom.0), (-self.origin.1).div_euclid(zoom.1))
    }

    /// Marks a sign as background, over which lines and texts go.
    pub fn lift(&mut self, x: i32, y: i32) {
        if let Some(c) = self.at(x, y) {
            c.under = true;
        }
    }

    fn at(&mut self, x: i32, y: i32) -> Option<&mut Cell> {
        let inside = (0..self.wide).contains(&x) && (0..self.high).contains(&y);
        inside.then(|| &mut self.cells[(y * self.wide + x) as usize])
    }

    /// In dots, two across and four down in each cell. The middle of a cell is its place on the grid.
    fn dots(&self, x: f32, y: f32) -> (f32, f32) {
        ((x * self.zoom.0 as f32 + self.origin.0 as f32 + 0.5) * 2., (y * self.zoom.1 as f32 + self.origin.1 as f32 + 0.5) * 4.)
    }

    fn dot(&mut self, x: i32, y: i32, look: Look, straight: bool) {
        if let Some(c) = self.at(x.div_euclid(2), y.div_euclid(4)) {
            let bit = DOTS[y.rem_euclid(4) as usize][x.rem_euclid(2) as usize];
            if straight {
                c.also |= bit;
            } else {
                c.dots |= bit;
                c.look = Some(look);
            }
        }
    }

    fn stroke(&mut self, a: (f32, f32), b: (f32, f32), look: Look, straight: bool) {
        let ((ax, ay), (bx, by)) = (self.dots(a.0, a.1), self.dots(b.0, b.1));
        // A little more than the last dot of a line that ends on the edge of a cell would spill over.
        let n = ((bx - ax).abs().max((by - ay).abs()) * 1.5).ceil().clamp(1., 4000.);
        for i in 0..=n as i32 {
            let t = i as f32 / n;
            self.dot((ax + (bx - ax) * t - 0.01).floor() as i32, (ay + (by - ay) * t - 0.01).floor() as i32, look, straight);
        }
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), look: Look) {
        let level = a.1 == b.1;
        // Along the line and across it, in cells.
        let (along, across) = if level { (self.zoom.0 as f32, self.zoom.1 as f32) } else { (self.zoom.1 as f32, self.zoom.0 as f32) };
        let (from, to, off) = if level { (a.0.min(b.0) * along, a.0.max(b.0) * along, a.1 * across) } else { (a.1.min(b.1) * along, a.1.max(b.1) * along, a.0 * across) };
        if !level && a.0 != b.0 || (off - off.round()).abs() > 0.15 || to - from < 0.7 {
            return self.stroke(a, b, look, false);
        }
        self.stroke(a, b, look, true);
        for i in from.round() as i32..=to.round() as i32 {
            let middle = i as f32;
            let covers = |l: f32, r: f32| to.min(r) - from.max(l) > 0.24;
            let (before, after) = (covers(middle - 0.5, middle), covers(middle, middle + 0.5));
            let bits = match level {
                true => u8::from(before) * LEFT | u8::from(after) * RIGHT,
                false => u8::from(before) * UP | u8::from(after) * DOWN,
            };
            let (x, y) = if level { (i, off.round() as i32) } else { (off.round() as i32, i) };
            let (ox, oy) = self.origin;
            if bits != 0 && let Some(c) = self.at(x + ox, y + oy) {
                c.line |= bits;
                c.look = Some(look);
            }
        }
    }

    pub fn shape(&mut self, shape: &Shape, look: Look) {
        match shape {
            Shape::Line(p) if self.zoom.0 < 4 && p.len() > 5 && self.zigzag(p, look) => {}
            Shape::Line(p) => p.windows(2).for_each(|w| self.line(w[0], w[1], look)),
            Shape::Fill(p) => self.fill(p, look),
            Shape::Circle { x, y, r } => self.arc(*x, *y, *r, 0., 360., look),
            Shape::Arc { x, y, r, from, to } => self.arc(*x, *y, *r, *from, *to, look),
            Shape::Text { .. } => {}
        }
    }

    /// The teeth of a resistor run together where a unit is only four dots, so this draws fewer
    /// of them. Returns false for any other line.
    fn zigzag(&mut self, p: &[(f32, f32)], look: Look) -> bool {
        const TEETH: [i32; 4] = [0, 1, 0, -1];
        let (a, b) = (p[0], p[p.len() - 1]);
        let ((ax, ay), (bx, by)) = (self.dots(a.0, a.1), self.dots(b.0, b.1));
        if (a.0 != b.0) == (a.1 != b.1) {
            return false;
        }
        let (x, y) = (ax.min(bx).floor() as i32, ay.min(by).floor() as i32);
        let long = (ax - bx).abs().max((ay - by).abs()).round() as i32;
        if self.plain {
            let (columns, rows) = if a.0 == b.0 { (0, long / 4) } else { (long / 2, 0) };
            for i in 0..columns + rows + 1 {
                let at = if rows > 0 { (x / 2, y / 4 + i) } else { (x / 2 + i, y / 4) };
                let end = i == 0 || i == columns + rows;
                self.sign(at.0, at.1, if end { if rows > 0 { '|' } else { '-' } } else if i % 2 == 0 { '/' } else { '\\' }, look);
            }
            return true;
        }
        for i in 0..=long {
            // The ends stay straight, to meet the wires.
            let off = if (3..=long - 3).contains(&i) { TEETH[i as usize % 4] } else { 0 };
            // Two dots for a tooth, or the line would look dotted.
            for off in [off, off * 2] {
                if a.0 == b.0 { self.dot(x + off, y + i, look, false) } else { self.dot(x + i, y + off, look, false) }
            }
        }
        true
    }

    fn arc(&mut self, x: f32, y: f32, r: f32, from: f32, to: f32, look: Look) {
        let steps = ((to - from).abs() / 360. * 6.3 * r * self.zoom.0 as f32 * 3.).ceil().max(6.);
        let at = |i: f32| {
            let a = (from + (to - from) * i / steps).to_radians();
            (x + r * a.cos(), y + r * a.sin())
        };
        for i in 0..steps as i32 {
            self.stroke(at(i as f32), at(i as f32 + 1.), look, false);
        }
    }

    fn fill(&mut self, points: &[(f32, f32)], look: Look) {
        let p: Vec<(f32, f32)> = points.iter().map(|p| self.dots(p.0, p.1)).collect();
        let (top, bottom) = p.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
        let (left, right) = p.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
        if !(bottom - top < 400. && right - left < 400.) {
            return;
        }
        for y in top.floor() as i32..=bottom.ceil() as i32 {
            for x in left.floor() as i32..=right.ceil() as i32 {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let ring = p.iter().zip(p.iter().cycle().skip(1));
                let inside = ring.filter(|(a, b)| (a.1 > cy) != (b.1 > cy) && cx < (b.0 - a.0) * (cy - a.1) / (b.1 - a.1) + a.0).count() % 2 == 1;
                if inside {
                    self.dot(x, y, look, false);
                }
            }
        }
        // A small head has no dot in its middle.
        for w in points.windows(2) {
            self.stroke(w[0], w[1], look, false);
        }
    }

    /// One character in place of whatever is there, such as a junction.
    pub fn sign(&mut self, x: i32, y: i32, sign: char, look: Look) {
        let sign = if self.plain { plain_sign(sign) } else { sign };
        if let Some(c) = self.at(x, y) {
            (c.sign, c.look, c.under) = (Some(sign), Some(look), false);
        }
    }

    pub fn text(&mut self, x: i32, y: i32, text: &str, look: Look) {
        for (i, ch) in text.chars().enumerate() {
            if let Some(c) = self.at(x + i as i32, y) {
                (c.sign, c.text, c.look, c.under) = (Some(ch), true, Some(look), false);
            }
        }
    }

    /// Changes how a cell looks without a change of what is in it.
    pub fn tint(&mut self, x: i32, y: i32, change: impl FnOnce(&mut Look)) {
        if let Some(c) = self.at(x, y) {
            let mut look = c.look.unwrap_or(Look::new(Color::Default));
            change(&mut look);
            c.look = Some(look);
        }
    }

    /// What a text would hide: much for other texts, little for lines. A place outside is worst.
    pub fn cost(&self, x: i32, y: i32, long: i32) -> u32 {
        // Two texts without a space between them read as one: `5` and `10` are not 510.
        let text = |x: i32| (0..self.wide).contains(&x) && (0..self.high).contains(&y) && self.cells[(y * self.wide + x) as usize].text;
        let touches = u32::from(text(x - 1)) + u32::from(text(x + long));
        touches * 20 + (x..x + long).map(|x| {
            if !(0..self.wide).contains(&x) || !(0..self.high).contains(&y) {
                return 0;
            }
            let c = &self.cells[(y * self.wide + x) as usize];
            if c.text { 20 } else if c.sign.is_some() && !c.under { 30 } else { u32::from(c.line | c.dots != 0) * 4 }
        }).sum::<u32>()
    }

    pub fn show(&self, area: Rect, buf: &mut Buffer) {
        for (i, c) in self.cells.iter().enumerate() {
            let Some(look) = c.look else { continue };
            let empty = c.line | c.dots == 0;
            let glyph = match c.sign.filter(|_| !c.under || empty) {
                Some(s) => s,
                None if self.plain => plain(c),
                None if c.dots != 0 => char::from_u32(0x2800 + u32::from(c.dots | c.also)).unwrap_or(' '),
                None => joined(c.line, look.bold),
            };
            let (x, y) = (i as i32 % self.wide, i as i32 / self.wide);
            buf.set_string(area.x + x, area.y + y, glyph.encode_utf8(&mut [0; 4]), look.style());
        }
    }
}

fn joined(line: u8, bold: bool) -> char {
    const THIN: [char; 16] = [' ', '╵', '╶', '└', '╷', '│', '┌', '├', '╴', '┘', '─', '┴', '┐', '┤', '┬', '┼'];
    const HEAVY: [char; 16] = [' ', '╹', '╺', '┗', '╻', '┃', '┏', '┣', '╸', '┛', '━', '┻', '┓', '┫', '┳', '╋'];
    if bold { HEAVY[line as usize & 15] } else { THIN[line as usize & 15] }
}

fn plain_sign(sign: char) -> char {
    match sign {
        '●' | '◆' => '*',
        '·' => '.',
        '○' => 'o',
        c if c.is_ascii() => c,
        _ => '?',
    }
}

/// The letter that looks most like the dots.
fn plain(c: &Cell) -> char {
    if c.dots == 0 {
        return match c.line {
            0 => ' ',
            l if l & (UP | DOWN) == 0 => '-',
            l if l & (LEFT | RIGHT) == 0 => '|',
            _ => '+',
        };
    }
    const SHAPES: [(char, u8); 12] = [
        ('/', 0b0101_1100), ('\\', 0b1010_0011), ('|', 0b0100_0111), ('|', 0b1011_1000), ('-', 0b0001_0010), ('-', 0b0010_0100), ('_', 0b1100_0000), ('\'', 0b0000_1001),
        ('.', 0b0100_0000), ('\'', 0b0000_0001), ('.', 0b1000_0000), ('\'', 0b0000_1000),
    ];
    let dots = c.dots | c.also;
    if dots.count_ones() > 5 {
        return '#';
    }
    SHAPES.iter().min_by_key(|(_, s)| (s ^ dots).count_ones()).map_or(' ', |s| s.0)
}
