//! An SSD1306 controller on the common 128x64 OLED module.

const WIDTH: usize = 128;
const HEIGHT: usize = 64;

/// What the glass shows, after inversion, mirroring and scrolling.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// One bit per pixel, row by row, the leftmost pixel in the lowest bit.
    rows: Vec<u128>,
    /// 0 to 1, from the contrast setting.
    pub brightness: f32,
}

impl Screen {
    pub const WIDTH: usize = WIDTH;
    pub const HEIGHT: usize = HEIGHT;

    pub fn lit(&self, x: usize, y: usize) -> bool {
        x < WIDTH && self.rows.get(y).is_some_and(|r| r >> x & 1 == 1)
    }

    pub fn share_lit(&self) -> f32 {
        self.rows.iter().map(|r| r.count_ones()).sum::<u32>() as f32 / (WIDTH * HEIGHT) as f32
    }

    /// Neighbouring lit pixels of a row as (start, end), which draws faster than single dots.
    pub fn runs(&self, y: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut x = 0;
        while x < WIDTH {
            let start = (x..WIDTH).find(|x| self.lit(*x, y)).unwrap_or(WIDTH);
            x = (start..WIDTH).find(|x| !self.lit(*x, y)).unwrap_or(WIDTH);
            if start < x {
                out.push((start, x));
            }
        }
        out
    }

    /// The picture as 16 lines of 64 braille characters, for terminals.
    pub fn braille(&self) -> Vec<String> {
        const DOTS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        let cell = |cx: usize, cy: usize| {
            let on = |i: usize| self.lit(cx * 2 + i % 2, cy * 4 + i / 2);
            let bits: u32 = (0..8).filter(|i| on(*i)).map(|i| DOTS[i / 2][i % 2]).sum();
            char::from_u32(0x2800 + bits).unwrap_or(' ')
        };
        (0..HEIGHT / 4).map(|y| (0..WIDTH / 2).map(|x| cell(x, y)).collect()).collect()
    }
}

pub struct Ssd1306 {
    /// Eight pages of 128 columns, in the order of the glass. The lowest bit of
    /// a byte is its top pixel.
    ram: [u8; WIDTH * HEIGHT / 8],
    /// A command and the arguments received so far.
    command: Vec<u8>,
    /// 0 horizontal, 1 vertical, 2 page addressing.
    mode: u8,
    columns: (u8, u8),
    pages: (u8, u8),
    column: u8,
    page: u8,
    on: bool,
    /// Makes the panel's 7 V from the supply. Without it nothing lights.
    pump: bool,
    contrast: u8,
    inverted: bool,
    all_on: bool,
    start: u8,
    offset: u8,
    mirrored: bool,
    flipped: bool,
    lines: u8,
    /// The panel's rows are wired alternately to both sides of the chip.
    alternate: bool,
    scrolling: bool,
}

/// How many bytes follow a command.
fn arguments(command: u8) -> usize {
    match command {
        0x20 | 0x81 | 0x8d | 0xa8 | 0xd3 | 0xd5 | 0xd9 | 0xda | 0xdb => 1,
        0x21 | 0x22 | 0xa3 => 2,
        0x26 | 0x27 => 6,
        0x29 | 0x2a => 5,
        _ => 0,
    }
}

impl Ssd1306 {
    pub fn new() -> Self {
        Self {
            ram: [0; 1024],
            command: Vec::new(),
            mode: 2,
            columns: (0, 127),
            pages: (0, 7),
            column: 0,
            page: 0,
            on: false,
            pump: false,
            contrast: 0x7f,
            inverted: false,
            all_on: false,
            start: 0,
            offset: 0,
            mirrored: false,
            flipped: false,
            lines: 63,
            alternate: true,
            scrolling: false,
        }
    }

    /// Control bytes say whether commands or pixels follow, and for how long.
    pub fn write(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let [control, tail @ ..] = rest {
            let single = control & 0x80 != 0;
            let (now, later) = tail.split_at(if single { tail.len().min(1) } else { tail.len() });
            for b in now {
                if control & 0x40 != 0 { self.data(*b) } else { self.accept(*b) }
            }
            rest = later;
        }
    }

    pub fn status(&self) -> u8 {
        if self.on { 0 } else { 0x40 }
    }

    fn data(&mut self, byte: u8) {
        // Mirroring decides where new data goes and leaves the picture alone.
        // The module is mounted so that mirrored is upright.
        let x = if self.mirrored { self.column as usize } else { WIDTH - 1 - self.column as usize };
        self.ram[self.page as usize * WIDTH + x] = byte;
        let next = |at: &mut u8, (first, last): (u8, u8), most: u8| {
            let wrapped = *at == last || *at >= most;
            *at = if wrapped { first } else { *at + 1 };
            wrapped
        };
        match self.mode {
            0 => {
                if next(&mut self.column, self.columns, 127) {
                    next(&mut self.page, self.pages, 7);
                }
            }
            1 => {
                if next(&mut self.page, self.pages, 7) {
                    next(&mut self.column, self.columns, 127);
                }
            }
            _ => {
                next(&mut self.column, (0, 127), 127);
            }
        }
    }

    fn accept(&mut self, byte: u8) {
        self.command.push(byte);
        if self.command.len() <= arguments(self.command[0]) {
            return;
        }
        let c = std::mem::take(&mut self.command);
        let arg = |i: usize| c.get(i).copied().unwrap_or(0);
        match c[0] {
            // The datasheet has these for page mode only, but the chip takes them in
            // every mode, and U8g2 places its tiles with them in horizontal mode.
            n @ 0x00..=0x0f => self.column = self.column & 0x70 | n,
            n @ 0x10..=0x1f => self.column = self.column & 0x0f | (n & 7) << 4,
            n @ 0xb0..=0xb7 => self.page = n & 7,
            0x20 => self.mode = (arg(1) & 3).min(2),
            0x21 => {
                self.columns = (arg(1) & 127, arg(2) & 127);
                self.column = self.columns.0;
            }
            0x22 => {
                self.pages = (arg(1) & 7, arg(2) & 7);
                self.page = self.pages.0;
            }
            0x2e => self.scrolling = false,
            0x2f => self.scrolling = true,
            n @ 0x40..=0x7f => self.start = n & 63,
            0x81 => self.contrast = arg(1),
            0x8d => self.pump = arg(1) & 4 != 0,
            n @ 0xa0..=0xa1 => self.mirrored = n & 1 != 0,
            n @ 0xa4..=0xa5 => self.all_on = n & 1 != 0,
            n @ 0xa6..=0xa7 => self.inverted = n & 1 != 0,
            // Fewer than 16 lines are not allowed.
            0xa8 if arg(1) & 63 >= 15 => self.lines = arg(1) & 63,
            n @ 0xae..=0xaf => self.on = n & 1 != 0,
            n @ 0xc0..=0xcf => self.flipped = n & 8 != 0,
            0xd3 => self.offset = arg(1) & 63,
            0xda => self.alternate = arg(1) & 0x10 != 0,
            _ => {}
        }
    }

    pub fn trouble(&self) -> Option<&'static str> {
        if self.on && !self.pump {
            Some("The display is on, but its charge pump is off, so it stays dark. Pass SSD1306_SWITCHCAPVCC to begin().")
        } else if self.scrolling {
            Some("Hardware scrolling is not simulated, so the picture stands still here. A real display moves it.")
        } else {
            None
        }
    }

    pub fn screen(&self) -> Screen {
        let mut rows = vec![0u128; HEIGHT];
        if self.on && self.pump {
            for (y, row) in rows.iter_mut().enumerate() {
                // Unlike mirroring, this turns the picture at once. Flipped is upright.
                let y = if self.flipped { y } else { HEIGHT - 1 - y };
                // Set up for a 32-line panel, every other row stays dark.
                let line = if self.alternate { y } else { y / 2 + y % 2 * 32 };
                if line > self.lines as usize {
                    continue;
                }
                let r = (line + self.start as usize + self.offset as usize) % HEIGHT;
                for x in 0..WIDTH {
                    let lit = self.all_on || (self.ram[r / 8 * WIDTH + x] >> (r % 8) & 1 == 1) != self.inverted;
                    *row |= (lit as u128) << x;
                }
            }
        }
        // Even the lowest contrast stays readable.
        Screen { rows, brightness: 0.35 + 0.65 * self.contrast as f32 / 255. }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Switched on and upright, as every library sets it up.
    fn ready() -> Ssd1306 {
        let mut d = Ssd1306::new();
        d.write(&[0x00, 0x8d, 0x14, 0xa1, 0xc8, 0xaf]);
        d
    }

    #[test]
    fn dark_until_switched_on_with_the_pump() {
        let mut d = Ssd1306::new();
        d.write(&[0x40, 0xff]);
        assert_eq!(d.screen().share_lit(), 0.);
        d.write(&[0x00, 0xaf]);
        assert!(d.screen().share_lit() == 0. && d.trouble().unwrap().contains("charge pump"));
        d.write(&[0x00, 0x8d, 0x14]);
        assert!(d.screen().share_lit() > 0. && d.trouble().is_none());
    }

    #[test]
    fn horizontal_mode_fills_a_window_and_wraps() {
        let mut d = ready();
        d.write(&[0x00, 0x20, 0, 0x21, 10, 12, 0x22, 2, 3]);
        d.write(&[0x40, 1, 2, 3, 4, 5, 6, 7]);
        let s = d.screen();
        assert!(s.lit(11, 17) && !s.lit(11, 16) && s.lit(11, 24) && !s.lit(11, 25));
        assert!(s.lit(10, 18), "the seventh byte is back at the window's start");
        assert_eq!(d.ram[3 * 128 + 10..3 * 128 + 13], [4, 5, 6]);
    }

    #[test]
    fn vertical_mode_goes_down_first() {
        let mut d = ready();
        d.write(&[0x00, 0x20, 1, 0x21, 0, 127, 0x22, 0, 7]);
        d.write(&[0x40, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!((d.ram[0], d.ram[7 * 128], d.ram[1]), (1, 8, 9));
    }

    #[test]
    fn page_mode_stays_on_its_page() {
        let mut d = ready();
        d.write(&[0x00, 0xb3, 0x0e, 0x17]);
        d.write(&[0x40, 1, 2, 3]);
        assert_eq!((d.ram[3 * 128 + 126], d.ram[3 * 128 + 127], d.ram[3 * 128]), (1, 2, 3));
    }

    #[test]
    fn tiles_are_placed_in_horizontal_mode_as_u8g2_does() {
        let mut d = ready();
        d.write(&[0x00, 0x20, 0, 0x10, 0x08, 0xb3]);
        d.write(&[0x40, 1, 2]);
        assert_eq!(d.ram[3 * 128 + 8..3 * 128 + 10], [1, 2]);
    }

    #[test]
    fn single_byte_controls_mix_commands_and_data() {
        let mut d = ready();
        d.write(&[0x80, 0xb1, 0x80, 0x05, 0xc0, 0xaa, 0x40, 0xbb]);
        assert_eq!(d.ram[128 + 5..128 + 7], [0xaa, 0xbb]);
        // Arguments may come in a later transaction.
        d.write(&[0x00, 0x81]);
        d.write(&[0x00, 0xff]);
        assert_eq!(d.screen().brightness, 1.);
    }

    #[test]
    fn invert_turn_and_start_line() {
        let mut d = ready();
        d.write(&[0x40, 1]);
        assert!(d.screen().lit(0, 0));
        d.write(&[0x00, 0xa0, 0xc0]);
        assert!(d.screen().lit(0, 63) && !d.screen().lit(0, 0), "upside down");
        assert!(!d.screen().lit(127, 63), "mirroring waits for new data");
        d.write(&[0x40, 1]);
        assert!(d.screen().lit(126, 63), "the second column, from the right");
        d.write(&[0x00, 0xa1, 0xc8, 0x41]);
        assert!(d.screen().lit(0, 63), "started one line down");
        d.write(&[0x00, 0x40, 0xa7]);
        assert!(!d.screen().lit(0, 0) && d.screen().lit(5, 5));
        d.write(&[0x00, 0xae]);
        assert_eq!(d.screen().share_lit(), 0.);
    }

    #[test]
    fn runs_and_braille_match_the_pixels() {
        let mut d = ready();
        d.write(&[0x40, 0xff, 0, 1, 1]);
        let s = d.screen();
        assert_eq!(s.runs(0), [(0, 1), (2, 4)]);
        assert_eq!(s.braille()[0].chars().take(3).collect::<String>(), "\u{2847}\u{2809}\u{2800}");
        assert_eq!((s.braille().len(), s.braille()[0].chars().count()), (16, 64));
    }
}
