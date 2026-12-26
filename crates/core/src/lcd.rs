//! Text displays with an HD44780 controller, such as the common 16x2.
//!
//! The controller is the same however it is wired: a [`Backpack`] gets its lines from the bytes
//! of an I2C chip, and [`Wired`] from pins of the ESP32, edge by edge.

use crate::font::FONT;

/// Below this the controller does not start.
pub const LEAST_VOLTS: f32 = 2.7;
/// Of the light behind the glass, with the resistor that most modules have.
const LIGHT_OHMS: f64 = 100.;
const LIGHT_VOLTS: f64 = 3.;
const LIGHT_SLOPE: f64 = 0.1;
/// Seconds that the block of a blinking cursor shows, and is gone.
const BLINK: f64 = 0.4;

/// What the glass shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub columns: usize,
    pub rows: usize,
    /// The controller's code of each character, row by row.
    pub cells: Vec<u8>,
    /// The eight characters that a program can draw, one row per byte as in the display's memory.
    pub own: [[u8; 8]; 8],
    /// The cell with a line under it.
    pub cursor: Option<usize>,
    /// The cell that is a block for now, because its cursor blinks.
    pub block: Option<usize>,
    /// How dark the dots are, 0 to 1, and how much of that those have that should be clear.
    pub ink: f32,
    pub haze: f32,
    /// The light behind the glass, 0 to 1.
    pub light: f32,
}

const FULL: u8 = 0xff;

/// A character of the European and Japanese set that most displays have.
fn letter(code: u8) -> char {
    const LAST: [char; 32] = ['α', 'ä', 'β', 'ε', 'µ', 'σ', 'ρ', 'g', '√', '⁻', 'j', 'ˣ', '¢', '£', 'ñ', 'ö',
        'p', 'q', 'θ', '∞', 'Ω', 'ü', 'Σ', 'π', 'x', 'y', '千', '万', '円', '÷', ' ', '█'];
    match code {
        0..=0x0f => ['⓪', '①', '②', '③', '④', '⑤', '⑥', '⑦'][code as usize % 8],
        0x5c => '¥',
        0x7e => '→',
        0x7f => '←',
        0x20..=0x7d => code as char,
        0xdf => '°',
        // Small Japanese letters, in the order of the old Japanese standard.
        0xa1..=0xde => char::from_u32(0xff61 + u32::from(code - 0xa1)).unwrap_or(' '),
        0xe0.. => LAST[code as usize - 0xe0],
        _ => ' ',
    }
}

impl Text {
    pub const WIDE: usize = 5;
    pub const HIGH: usize = 8;

    /// What each row says. Characters of the program's own are ⓪ to ⑦.
    pub fn lines(&self) -> Vec<String> {
        let show = |c: &u8| Some(letter(*c)).filter(|_| self.ink > 0.).unwrap_or(' ');
        self.cells.chunks(self.columns).map(|row| row.iter().map(show).collect()).collect()
    }

    /// The rows in a frame, for terminals.
    pub fn framed(&self) -> Vec<String> {
        let line = "─".repeat(self.columns);
        let rows = self.lines().into_iter().map(|l| format!("│{l}│"));
        [format!("┌{line}┐")].into_iter().chain(rows).chain([format!("└{line}┘")]).collect()
    }

    /// The program's own characters that are on the glass, as two lines of braille.
    pub fn drawings(&self) -> Vec<String> {
        let used: Vec<u8> = (0..8).filter(|n| self.ink > 0. && self.cells.iter().any(|c| *c < 16 && c % 8 == *n)).collect();
        if used.is_empty() {
            return Vec::new();
        }
        const DOTS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        let on = |n: u8, x: usize, y: usize| x < Self::WIDE && self.own[n as usize][y] >> (4 - x) & 1 == 1;
        let part = |n: u8, x: usize, y: usize| {
            let bits: u32 = (0..8).filter(|i| on(n, x * 2 + i % 2, y * 4 + i / 2)).map(|i| DOTS[i / 2][i % 2]).sum();
            char::from_u32(0x2800 + bits).unwrap_or(' ')
        };
        (0..2).map(|y| {
            let one = |n: &u8| format!("{} {}", if y == 0 { letter(*n) } else { ' ' }, (0..3).map(|x| part(*n, x, y)).collect::<String>());
            used.iter().map(one).collect::<Vec<_>>().join("  ").trim_end().to_string()
        }).collect()
    }

    /// The dots of a cell, one row per byte with the left one in bit 4. `Err` has the character
    /// if its dots are not known here.
    pub fn dots(&self, cell: usize) -> Result<[u8; 8], char> {
        if self.block == Some(cell) {
            return Ok([31; 8]);
        }
        let code = self.cells.get(cell).copied().unwrap_or(b' ');
        let of = |seven: [u8; 7]| std::array::from_fn(|i| seven.get(i).copied().unwrap_or(0));
        let mut dots = match (code, letter(code)) {
            (0..=0x0f, _) => self.own[code as usize % 8],
            (FULL, _) => [31; 8],
            (_, c @ ' '..='~') => of(FONT[c as usize - 32]),
            (_, '°') => of(FONT[95]),
            (_, '¥') => of([17, 10, 31, 4, 31, 4, 4]),
            (_, '→') => of([0, 4, 2, 31, 2, 4, 0]),
            (_, '←') => of([0, 4, 8, 31, 8, 4, 0]),
            (_, 'ä') => of([10, 0, 14, 1, 15, 17, 15]),
            (_, 'ö') => of([10, 0, 14, 17, 17, 17, 14]),
            (_, 'ü') => of([10, 0, 17, 17, 17, 19, 13]),
            (_, 'ñ') => of([14, 0, 30, 17, 17, 17, 17]),
            (_, 'µ') => of([0, 17, 17, 17, 19, 29, 16]),
            (_, 'Ω') => of([0, 14, 17, 17, 10, 10, 27]),
            (_, '÷') => of([0, 4, 0, 31, 0, 4, 0]),
            (_, c) => return Err(c),
        };
        if self.cursor == Some(cell) {
            dots[7] = 31;
        }
        Ok(dots)
    }

    /// Red, green and blue of the glass and of a dark dot on it: a green display, whose text can
    /// also be read without its light.
    pub fn colours(&self) -> [u32; 2] {
        let mix = |a: u32, b: u32, x: f32| [16, 8, 0].iter().fold(0, |all, s| {
            let (a, b) = ((a >> s & 255) as f32, (b >> s & 255) as f32);
            all << 8 | (a + (b - a) * x) as u32
        });
        let glass = mix(0x5d6a45, 0xb4d334, self.light);
        [glass, mix(glass, 0x17200f, self.ink)]
    }

    /// The glass as pixels, one for each dot and one for each gap, and how many are in a row.
    pub fn pixels(&self) -> (usize, Vec<u32>) {
        let (wide, high) = (self.columns * (Self::WIDE + 1) + 1, self.rows * (Self::HIGH + 1) + 1);
        let [glass, dark] = self.colours();
        let mut out = vec![glass; wide * high];
        for cell in 0..self.columns * self.rows {
            let dots = self.dots(cell).unwrap_or([31, 17, 17, 17, 17, 17, 31, 0]);
            let (x0, y0) = (cell % self.columns * (Self::WIDE + 1) + 1, cell / self.columns * (Self::HIGH + 1) + 1);
            for (y, row) in dots.iter().enumerate() {
                (0..Self::WIDE).filter(|x| row >> (4 - x) & 1 == 1).for_each(|x| out[(y0 + y) * wide + x0 + x] = dark);
            }
        }
        (wide, out)
    }
}

/// Amps through the light behind the glass at these volts.
pub fn light_amps(volts: f64) -> f64 {
    // The same diode as in `solve.rs`, here in series with its resistor.
    let (mut low, mut high) = (0., (volts / LIGHT_OHMS).max(0.));
    for _ in 0..24 {
        let i = (low + high) / 2.;
        let used = i * LIGHT_OHMS + LIGHT_VOLTS + LIGHT_SLOPE * (i / 0.01).max(1e-12).ln();
        if used < volts { low = i } else { high = i }
    }
    low
}

/// Its resistor, and the current that the diode lets through at no volts, with its slope.
pub fn light_parts() -> (f64, f64, f64) {
    (LIGHT_OHMS, 0.01 / (LIGHT_VOLTS / LIGHT_SLOPE).exp(), LIGHT_SLOPE)
}

fn brightness(amps: f64) -> f32 {
    ((amps / 0.02).clamp(0., 1.) as f32).powf(0.6)
}

/// How dark the dots are, and the others, with these volts between supply and V0.
fn contrast(volts: f64) -> (f32, f32) {
    let ink = ((volts - 2.3) / 1.5).clamp(0., 1.);
    (ink as f32, ((volts - 4.4) / 2.).clamp(0., 0.3) as f32)
}

/// The controller. A display that is wider than 16 characters or has four rows still has one,
/// and only shows its two lines of 40 characters in pieces.
#[derive(Clone, Debug)]
struct Hd44780 {
    ram: [u8; 128],
    drawn: [u8; 64],
    /// The next place in the text, or in the program's own characters.
    at: u8,
    drawing: bool,
    /// Whether the place goes up after each character, and whether the text moves instead.
    up: bool,
    moving: bool,
    on: bool,
    cursor: bool,
    blink: bool,
    shift: i32,
    whole: bool,
    two: bool,
    /// The first half of a byte, while only four lines are used.
    half: Option<u8>,
    clock: f64,
}

impl Hd44780 {
    fn new() -> Self {
        Self {
            ram: [b' '; 128], drawn: [0; 64], at: 0, drawing: false, up: true, moving: false, on: false, cursor: false, blink: false,
            shift: 0, whole: true, two: false, half: None, clock: 0.,
        }
    }

    /// E goes low after a write. `lines` are D0 to D7.
    fn write(&mut self, text: bool, lines: u8) {
        let byte = if self.whole {
            lines
        } else if let Some(first) = self.half.take() {
            first | lines >> 4
        } else {
            self.half = Some(lines & 0xf0);
            return;
        };
        if text { self.put(byte) } else { self.order(byte) }
    }

    /// What it puts on D0 to D7 while E is high, for a program that reads.
    fn show(&self, text: bool) -> u8 {
        let byte = match (text, self.drawing) {
            (true, true) => self.drawn[self.at as usize & 63],
            (true, false) => self.ram[self.at as usize & 127],
            // Never busy, since every order is done at once.
            _ => self.at,
        };
        if self.half.is_some() { byte << 4 } else { byte }
    }

    /// E goes low after a read.
    fn shown(&mut self, text: bool) {
        if !self.whole && self.half.take().is_none() {
            self.half = Some(0);
        } else if text {
            self.step(self.up);
        }
    }

    fn step(&mut self, up: bool) {
        self.at = if self.drawing {
            (if up { self.at.wrapping_add(1) } else { self.at.wrapping_sub(1) }) & 63
        } else {
            // Two lines of 40, or one of 80, and around.
            match (up, self.two, self.at) {
                (true, true, 0x27) => 0x40,
                (true, true, 0x67) | (true, false, 0x4f) => 0,
                (false, true, 0) => 0x67,
                (false, true, 0x40) => 0x27,
                (false, false, 0) => 0x4f,
                (true, ..) => (self.at + 1) & 127,
                (false, ..) => self.at - 1,
            }
        };
    }

    fn put(&mut self, byte: u8) {
        if self.drawing {
            self.drawn[self.at as usize & 63] = byte & 31;
            self.step(self.up);
            return;
        }
        self.ram[self.at as usize & 127] = byte;
        self.step(self.up);
        if self.moving {
            self.shift += if self.up { 1 } else { -1 };
        }
    }

    fn order(&mut self, byte: u8) {
        let bit = |n: u8| byte >> n & 1 == 1;
        match byte.leading_zeros() {
            0 => (self.at, self.drawing) = (byte & 127, false),
            1 => (self.at, self.drawing) = (byte & 63, true),
            2 => (self.whole, self.two) = (bit(4), bit(3)),
            3 if bit(3) => self.shift += if bit(2) { -1 } else { 1 },
            3 => self.step(bit(2)),
            4 => (self.on, self.cursor, self.blink) = (bit(2), bit(1), bit(0)),
            5 => (self.up, self.moving) = (bit(1), bit(0)),
            6 => (self.at, self.drawing, self.shift) = (0, false, 0),
            7 => {
                self.ram.fill(b' ');
                (self.at, self.drawing, self.shift, self.up) = (0, false, 0, true);
            }
            _ => {}
        }
    }

    fn text(&self, (columns, rows): (u8, u8), volts: f64, light: f32) -> Text {
        let (columns, rows) = (columns as usize, rows as usize);
        let line = if self.two { 40 } else { 80 };
        let place = |cell: usize| {
            let (row, column) = (cell / columns, cell % columns);
            // The third and fourth row go on where the first two end.
            let along = (column + row / 2 * columns) as i32 + self.shift;
            row % 2 * 0x40 + along.rem_euclid(line) as usize
        };
        let cells = 0..columns * rows;
        let shown = |cell: usize| match cell / columns % 2 {
            // Before a program sets it up, the first row is a bar.
            0 if !self.on && !self.two => FULL,
            1 if !self.two => b' ',
            _ if self.on => self.ram[place(cell)],
            _ => b' ',
        };
        let here = cells.clone().find(|c| self.on && !self.drawing && place(*c) == self.at as usize && (self.two || c / columns % 2 == 0));
        let (ink, haze) = contrast(volts);
        Text {
            columns, rows, cells: cells.map(shown).collect(),
            own: std::array::from_fn(|n| std::array::from_fn(|y| self.drawn[n * 8 + y])),
            cursor: here.filter(|_| self.cursor),
            block: here.filter(|_| self.blink && self.clock % (2. * BLINK) >= BLINK),
            ink, haze, light,
        }
    }

    fn pass(&mut self, dt: f64) {
        self.clock = (self.clock + dt) % (2. * BLINK);
    }
    fn ready(&self) -> bool {
        self.on || self.two
    }
}

const RS: u16 = 1;
const RW: u16 = 2;
const E: u16 = 4;
const LIGHT: u8 = 8;

/// A display behind a PCF8574, whose eight outputs are RS, RW, E, the light and D4 to D7.
pub struct Backpack {
    lcd: Hd44780,
    port: u8,
    /// Share of the supply that its screw gives to the glass.
    pub contrast: f64,
    /// An address of another such chip that the program writes to, while nobody asked for this one.
    pub missed: Option<u8>,
    pub heard: bool,
}

impl Backpack {
    pub fn new() -> Self {
        Self { lcd: Hd44780::new(), port: 0xff, contrast: 0.9, missed: None, heard: false }
    }
    pub fn reset(&mut self) {
        *self = Self { contrast: self.contrast, ..Self::new() };
    }

    /// Each byte sets all outputs.
    pub fn write(&mut self, bytes: &[u8]) {
        self.heard |= !bytes.is_empty();
        for b in bytes {
            let old = std::mem::replace(&mut self.port, *b);
            let on = |bit: u16| old & bit as u8 != 0;
            if on(E) && b & E as u8 == 0 {
                // D0 to D3 hang in the air, which the controller takes as high.
                if on(RW) { self.lcd.shown(on(RS)) } else { self.lcd.write(on(RS), old | 0x0f) }
            }
        }
    }

    /// Outputs that are high only hold their line weakly, so the display can pull it down. The
    /// transistor of the light always does, by which a library knows how it is connected.
    pub fn read(&self) -> u8 {
        let on = |bit: u16| self.port & bit as u8 != 0;
        let lines = if on(E) && on(RW) { self.lcd.show(on(RS)) } else { 0xff };
        self.port & (lines | 0x0f) & !LIGHT
    }

    pub fn pass(&mut self, dt: f64) {
        self.lcd.pass(dt);
    }
    pub fn ready(&self) -> bool {
        self.lcd.ready()
    }
    pub fn text(&self, size: (u8, u8), volts: f64) -> Text {
        let light = if self.port & LIGHT != 0 { brightness(light_amps(volts)) } else { 0. };
        self.lcd.text(size, volts * self.contrast, light)
    }
}

/// The legs of a display that carry signals, in the order of the bits here.
pub const SIGNALS: [&str; 11] = ["RS", "RW", "E", "D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7"];

/// A display whose legs are wired to the ESP32 themselves.
pub struct Wired {
    pub part: u32,
    /// The GPIO that drives each leg.
    pub pins: [Option<u8>; 11],
    lcd: Hd44780,
    /// The levels of the legs.
    legs: u16,
    powered: bool,
}

impl Wired {
    pub fn new(part: u32) -> Self {
        Self { part, pins: [None; 11], lcd: Hd44780::new(), legs: !E, powered: false }
    }

    /// The sketch changes a pin, or lets go of it. Then all legs but E are pulled up.
    pub fn hear(&mut self, gpio: u8, level: Option<bool>) {
        let mine = (0..11).filter(|i| self.pins[*i] == Some(gpio));
        let next = mine.fold(self.legs, |legs, i| if level.unwrap_or(1 << i != E) { legs | 1 << i } else { legs & !(1 << i) });
        self.set(next);
    }

    fn set(&mut self, next: u16) {
        let old = std::mem::replace(&mut self.legs, next);
        if self.powered && old & E != 0 && next & E == 0 {
            if old & RW != 0 { self.lcd.shown(old & RS != 0) } else { self.lcd.write(old & RS != 0, (old >> 3) as u8) }
        }
    }

    /// After a step of the circuit: what it gives to the legs that no pin drives, whether there
    /// is power, and the seconds that passed.
    pub fn rest(&mut self, high: [bool; 11], powered: bool, dt: f64) {
        if !powered {
            self.lcd = Hd44780::new();
        }
        self.powered = powered;
        let free = (0..11).filter(|i| self.pins[*i].is_none());
        let next = free.fold(self.legs, |legs, i| if high[i] { legs | 1 << i } else { legs & !(1 << i) });
        self.set(next);
        self.lcd.pass(dt);
    }

    pub fn ready(&self) -> bool {
        self.lcd.ready()
    }
    /// `volts` are between VDD and V0, and `amps` go through its light.
    pub fn text(&self, size: (u8, u8), volts: f64, amps: f64) -> Text {
        self.lcd.text(size, volts, brightness(amps))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: (u8, u8) = (16, 2);
    const LARGE: (u8, u8) = (20, 4);

    /// As a library talks through the backpack, with the light on.
    struct Rig(Backpack);
    impl Rig {
        /// Set up for four lines and two rows, from any state.
        fn new() -> Self {
            let mut r = Self(Backpack::new());
            [0x30, 0x30, 0x30, 0x20].iter().for_each(|n| r.half(*n, false));
            [0x28, 0x0c, 0x01, 0x06].iter().for_each(|o| r.order(*o));
            r
        }
        fn half(&mut self, n: u8, text: bool) {
            let b = n & 0xf0 | 8 | text as u8;
            self.0.write(&[b]);
            self.0.write(&[b | 4]);
            self.0.write(&[b]);
        }
        fn order(&mut self, b: u8) {
            [b, b << 4].iter().for_each(|n| self.half(*n, false));
        }
        fn print(&mut self, text: &[u8]) {
            text.iter().flat_map(|b| [*b, b << 4]).for_each(|n| self.half(n, true));
        }
        fn get(&mut self, text: bool) -> u8 {
            let half = |r: &mut Self| {
                let b = 0xf0 | 8 | 2 | text as u8;
                r.0.write(&[b, b | 4]);
                let got = r.0.read() & 0xf0;
                r.0.write(&[b]);
                got
            };
            half(self) | half(self) >> 4
        }
        fn lines(&self, size: (u8, u8)) -> Vec<String> {
            self.0.text(size, 5.).lines()
        }
    }

    #[test]
    fn it_starts_in_whatever_state_it_was() {
        assert_eq!(Backpack::new().text(SMALL, 5.).lines(), ["█".repeat(16), " ".repeat(16)], "nobody has set it up");
        let mut r = Rig::new();
        assert_eq!(r.lines(SMALL), [" ".repeat(16), " ".repeat(16)]);
        // A board that restarts in the middle of a byte.
        for lost in 0..2 {
            (0..lost).for_each(|_| r.half(0x40, true));
            [0x30, 0x30, 0x30, 0x20].iter().for_each(|n| r.half(*n, false));
            [0x28, 0x0c, 0x01, 0x06].iter().for_each(|o| r.order(*o));
            r.print(b"Hello");
            assert_eq!(r.lines(SMALL)[0], "Hello           ");
        }
    }

    #[test]
    fn rows_have_the_places_of_a_real_display() {
        let mut r = Rig::new();
        // The end of a row goes on in the third one, as everybody sees sooner or later.
        r.print(&[b'a'; 21]);
        r.order(0x80 | 0x40);
        r.print(&[b'b'; 21]);
        assert_eq!(r.lines(LARGE), ["a".repeat(20), "b".repeat(20), format!("a{}", " ".repeat(19)), format!("b{}", " ".repeat(19))]);
        assert_eq!(r.lines(SMALL), ["a".repeat(16), "b".repeat(16)]);
        // After forty characters comes the other line, and then the first again.
        r.order(0x80 | 0x27);
        r.print(b"XY");
        r.order(0x80 | 0x67);
        r.print(b"XZ");
        let lines = r.lines(LARGE);
        assert!(lines[1].starts_with('Y') && lines[0].starts_with('Z') && lines[2].ends_with('X') && lines[3].ends_with('X'), "{lines:?}");
    }

    #[test]
    fn text_scrolls_and_runs_both_ways() {
        let mut r = Rig::new();
        r.print(b"scroll");
        r.order(0x18);
        assert!(r.lines(SMALL)[0].starts_with("croll "));
        (0..3).for_each(|_| r.order(0x1c));
        assert!(r.lines(SMALL)[0].starts_with("  scroll"));
        r.order(0x02);
        assert!(r.lines(SMALL)[0].starts_with("scroll"));
        // Right to left.
        r.order(0x04);
        r.order(0x80 | 5);
        r.print(b"cba");
        assert!(r.lines(SMALL)[0].starts_with("scrabc"));
        // The text moves and the cursor stays, as with autoscroll().
        r.order(0x01);
        r.order(0x07);
        r.order(0x80 | 16);
        r.print(b"123");
        assert_eq!(r.lines(SMALL)[0], format!("{}123", " ".repeat(13)));
        // Clearing also undoes the direction, but not that the text moves.
        r.order(0x01);
        r.order(0x06);
        r.order(0x10);
        assert_eq!(r.get(false), 0x67, "one back from the start is the end");
        r.order(0x14);
        assert_eq!(r.get(false), 0);
    }

    #[test]
    fn cursor_and_blinking() {
        let mut r = Rig::new();
        r.print(b"ab");
        r.order(0x0f);
        let t = r.0.text(SMALL, 5.);
        assert_eq!((t.cursor, t.block, t.dots(2).unwrap()[7]), (Some(2), None, 31));
        r.0.pass(0.5);
        let t = r.0.text(SMALL, 5.);
        assert_eq!((t.block, t.dots(2)), (Some(2), Ok([31; 8])));
        r.0.pass(0.5);
        assert_eq!(r.0.text(SMALL, 5.).block, None);
        r.order(0x08);
        let t = r.0.text(SMALL, 5.);
        assert_eq!((t.lines()[0].trim(), t.cursor), ("", None), "switched off");
        r.order(0x0c);
        assert_eq!(r.lines(SMALL)[0].trim(), "ab", "but nothing is lost");
    }

    #[test]
    fn characters_of_its_own() {
        let mut r = Rig::new();
        let heart = [0, 10, 31, 31, 14, 4, 0, 0];
        r.order(0x40 | 3 << 3);
        r.print(&heart);
        r.order(0x80);
        r.print(&[3, 11, b'!']);
        let t = r.0.text(SMALL, 5.);
        assert_eq!((t.dots(0), t.dots(1)), (Ok(heart), Ok(heart)));
        assert!(t.lines()[0].starts_with("③③!"));
        assert_eq!(t.drawings(), ["③ ⣴⣴⡄", "  ⠈⠋⠀"]);
        let (wide, pixels) = t.pixels();
        assert_eq!((wide, pixels.len() / wide), (97, 19));
        // The left dot of its second row, and the gap before it.
        assert_eq!([pixels[wide * 2 + 1], pixels[wide * 2 + 2]], t.colours());
    }

    #[test]
    fn it_can_be_read_through_the_backpack() {
        let mut r = Rig::new();
        r.print(b"Hi");
        assert_eq!(r.get(false), 2, "not busy, and at the third place");
        r.order(0x80);
        assert_eq!((r.get(true), r.get(true), r.get(false)), (b'H', b'i', 2));
        r.order(0x40);
        r.print(&[21]);
        r.order(0x40);
        assert_eq!(r.get(true), 21);
        // Without a read, the outputs read as they were set, except that of the light.
        r.0.write(&[0x5a]);
        assert_eq!(r.0.read(), 0x52);
    }

    #[test]
    fn letters_beyond_the_english_ones() {
        let mut r = Rig::new();
        r.print(&[0xdf, b'C', 0x5c, 0x7e, 0xe4, 0xf4, 0xb1, 0xff, b'~']);
        let t = r.0.text(SMALL, 5.);
        assert!(t.lines()[0].starts_with("°C¥→µΩｱ█→"), "{}", t.lines()[0]);
        assert_eq!(t.dots(6), Err('ｱ'));
        assert_eq!(t.framed()[0].chars().count(), 18);
    }

    #[test]
    fn contrast_and_light() {
        let mut r = Rig::new();
        r.print(b"x");
        let t = |r: &Rig, v| r.0.text(SMALL, v);
        assert!(t(&r, 5.).ink == 1. && t(&r, 5.).haze < 0.1 && t(&r, 5.).light > 0.9, "{:?}", t(&r, 5.));
        let weak = t(&r, 3.3);
        assert!(weak.ink > 0.3 && weak.ink < 0.6 && weak.light < 0.4, "{weak:?}");
        r.0.contrast = 0.2;
        assert_eq!((t(&r, 5.).ink, t(&r, 5.).lines()[0].trim()), (0., ""));
        r.0.write(&[0]);
        assert_eq!(t(&r, 5.).light, 0.);
    }

    #[test]
    fn eight_lines_and_one_row() {
        let mut w = Wired::new(1);
        w.pins = std::array::from_fn(|i| Some(i as u8 + 10));
        w.rest([true; 11], true, 0.01);
        let mut send = |byte: u8, text: bool| {
            (0..8).for_each(|i| w.hear(13 + i, Some(byte >> i & 1 == 1)));
            for (pin, level) in [(10, text), (11, false), (12, true), (12, false)] {
                w.hear(pin, Some(level));
            }
        };
        [0x30, 0x0c, 0x01].iter().for_each(|b| send(*b, false));
        b"one".iter().for_each(|b| send(*b, true));
        assert_eq!(w.text(SMALL, 5., 0.).lines(), [format!("one{}", " ".repeat(13)), " ".repeat(16)]);
        // Nothing survives without power.
        w.rest([true; 11], false, 0.01);
        assert!(!w.ready() && w.text(SMALL, 5., 0.).cells[0] == FULL);
    }
}
