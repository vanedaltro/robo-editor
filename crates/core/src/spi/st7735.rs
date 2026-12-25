//! An ST7735 controller on the common 1.8 inch module with 128x160 pixels.

use super::{Chip, Picture};
use crate::circuit::Device;
use crate::engine::PartState;
use std::sync::Arc;

const WIDTH: usize = 128;
const HEIGHT: usize = 160;

pub struct St7735 {
    /// The memory may be larger than the glass, which then shows its middle.
    columns: usize,
    rows: usize,
    /// The colour filters are in the order blue, green, red.
    bgr: bool,
    ram: Vec<u16>,
    command: u8,
    /// What came after the command so far.
    arguments: Vec<u8>,
    data: bool,
    /// Held in reset.
    reset: bool,
    awake: bool,
    on: bool,
    inverted: bool,
    /// Turning and mirroring, as the MADCTL command sets them.
    order: u8,
    /// Bits for each pixel on the wire: 12, 16 or 18.
    depth: u8,
    x: (usize, usize),
    y: (usize, usize),
    at: (usize, usize),
    shown: Option<Arc<Picture>>,
}

const MIRROR_Y: u8 = 0x80;
const MIRROR_X: u8 = 0x40;
const SWAP: u8 = 0x20;
const BGR: u8 = 0x08;

impl St7735 {
    pub fn new(device: Device) -> Self {
        let (margin, bgr) = if let Device::Panel { margin, bgr } = device { (margin, bgr) } else { ((0, 0), false) };
        let (columns, rows) = (WIDTH + 2 * margin.0 as usize, HEIGHT + 2 * margin.1 as usize);
        Self {
            columns, rows, bgr, ram: vec![0; columns * rows], command: 0, arguments: Vec::new(), data: false, reset: false,
            awake: false, on: false, inverted: false, order: 0, depth: 18, x: (0, columns - 1), y: (0, rows - 1), at: (0, 0), shown: None,
        }
    }

    /// What a reset does. The memory keeps its picture.
    fn restart(&mut self) {
        let ram = std::mem::take(&mut self.ram);
        let (columns, rows, bgr, data, reset) = (self.columns, self.rows, self.bgr, self.data, self.reset);
        *self = Self { columns, rows, data, reset, ram, x: (0, columns - 1), y: (0, rows - 1), ..Self::new(Device::Panel { margin: (0, 0), bgr }) };
    }

    fn accept(&mut self, command: u8) {
        self.command = command;
        self.arguments.clear();
        self.shown = None;
        match command {
            0x01 => self.restart(),
            0x10 => self.awake = false,
            0x11 => self.awake = true,
            0x20 | 0x21 => self.inverted = command == 0x21,
            0x28 | 0x29 => self.on = command == 0x29,
            0x2c => self.at = (self.x.0, self.y.0),
            _ => {}
        }
    }

    fn argument(&mut self, byte: u8) {
        self.arguments.push(byte);
        let a = &self.arguments;
        let range = || (u16::from_be_bytes([a[0], a[1]]) as usize, u16::from_be_bytes([a[2], a[3]]) as usize);
        match (self.command, a.len()) {
            (0x2a, 4) => self.x = range(),
            (0x2b, 4) => self.y = range(),
            (0x36, 1) => self.order = byte,
            (0x3a, 1) => {
                self.depth = match byte & 7 {
                    3 => 12,
                    5 => 16,
                    _ => 18,
                }
            }
            (0x2c, n) => {
                let mix = |r: u8, g: u8, b: u8| (r as u16 >> 3) << 11 | (g as u16 >> 2) << 5 | b as u16 >> 3;
                let (first, second) = match (self.depth, n) {
                    (16, 2) => (u16::from_be_bytes([a[0], a[1]]), None),
                    (18, 3) => (mix(a[0], a[1], a[2]), None),
                    (12, 3) => (mix(a[0] & 0xf0, a[0] << 4, a[1] & 0xf0), Some(mix(a[1] << 4, a[2] & 0xf0, a[2] << 4))),
                    _ => return,
                };
                self.arguments.clear();
                self.put(first);
                if let Some(p) = second {
                    self.put(p);
                }
            }
            _ => {}
        }
    }

    fn put(&mut self, pixel: u16) {
        let (x, y) = self.at;
        let (column, row) = if self.order & SWAP != 0 { (y, x) } else { (x, y) };
        if column < self.columns && row < self.rows {
            let column = if self.order & MIRROR_X != 0 { self.columns - 1 - column } else { column };
            let row = if self.order & MIRROR_Y != 0 { self.rows - 1 - row } else { row };
            let swapped = (self.order & BGR != 0) != self.bgr;
            self.ram[row * self.columns + column] = if swapped { pixel << 11 | pixel & 0x7e0 | pixel >> 11 } else { pixel };
            self.shown = None;
        }
        self.at = if x < self.x.1 { (x + 1, y) } else { (self.x.0, if y < self.y.1 { y + 1 } else { self.y.0 }) };
    }
}

impl Chip for St7735 {
    fn signal(&mut self, name: &str, high: bool) {
        match name {
            "DC" => self.data = high,
            _ => {
                self.reset = !high;
                self.restart();
            }
        }
    }

    fn transfer(&mut self, byte: u8) -> u8 {
        if !self.reset {
            if self.data { self.argument(byte) } else { self.accept(byte) }
        }
        0xff
    }

    fn show(&mut self, state: &mut PartState, volts: &dyn Fn(&str) -> Option<f64>) -> Option<Arc<Picture>> {
        // The module lights up by itself. BLK low turns it off.
        let light = (volts("BLK").unwrap_or(3.3) / 3.3).clamp(0., 1.) as f32;
        state.level = if self.awake && self.on { light } else { 0. };
        if state.level <= 0. {
            return None;
        }
        if let Some(p) = self.shown.as_ref().filter(|p| p.brightness == light) {
            return Some(p.clone());
        }
        // The glass is mounted upside down, so upright has both mirrors on.
        let pixels = (0..WIDTH * HEIGHT).map(|i| {
            let (x, y) = (i % WIDTH + (self.columns - WIDTH) / 2, i / WIDTH + (self.rows - HEIGHT) / 2);
            let pixel = self.ram[(self.rows - 1 - y) * self.columns + self.columns - 1 - x];
            if self.inverted { !pixel } else { pixel }
        });
        self.shown = Some(Arc::new(Picture { width: WIDTH, pixels: pixels.collect(), brightness: light }));
        self.shown.clone()
    }
}
