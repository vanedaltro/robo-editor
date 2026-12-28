//! The SPI bus of a running sketch: which parts hear it, and what they answer.
//!
//! To add a part for SPI: write its chip in a file under `spi/`, and name its legs
//! and its chip in `legs` and `chip` here. Power, wiring and selection are common to all.

mod st7735;

use crate::board::Board;
use crate::check::{Pads, pads};
use crate::circuit::{Circuit, Kind, Nets, Part};
use crate::engine::{Frame, PartState};
use st7735::St7735;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Below this no chip starts.
const ENOUGH: f64 = 2.5;

/// The terminals of a part that belong to the bus.
pub struct Legs {
    pub sck: &'static str,
    pub mosi: &'static str,
    pub miso: Option<&'static str>,
    /// Low while the part is meant.
    pub select: &'static str,
    /// Further inputs, with their level while nothing is connected.
    pub signals: &'static [(&'static str, bool)],
}

/// `None` if it is not an SPI part.
pub fn legs(kind: Kind) -> Option<&'static Legs> {
    match kind {
        Kind::Tft => Some(&Legs { sck: "SCK", mosi: "MOSI", miso: None, select: "CS", signals: &[("RES", true), ("DC", false)] }),
        _ => None,
    }
}

fn chip(p: &Part) -> Option<Box<dyn Chip>> {
    match p.kind {
        Kind::Tft => Some(Box::new(St7735::new(p.device()))),
        _ => None,
    }
}

/// What a chip does with the bus. A new one is made whenever the power comes on.
trait Chip: Send {
    /// A level on one of `Legs::signals`, only when it changes.
    fn signal(&mut self, name: &str, high: bool);
    /// The select line went low or high.
    fn select(&mut self, _on: bool) {}
    /// Takes a byte and gives the one that goes back at the same time.
    fn transfer(&mut self, byte: u8) -> u8;
    /// What there is to see. `volts` gives the voltage at a terminal, if something is connected.
    fn show(&mut self, state: &mut PartState, volts: &dyn Fn(&str) -> Option<f64>) -> Option<Arc<Picture>>;
}

/// What a colour display shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: usize,
    /// Row by row, with five bits of red, six of green and five of blue.
    pub pixels: Vec<u16>,
    /// 0 to 1, from the light behind the glass.
    pub brightness: f32,
}

/// Neighbouring pixels of one colour: left, top, right, bottom, 0xRRGGBB.
pub type Block = (usize, usize, usize, usize, u32);

pub fn rgb(pixel: u16) -> u32 {
    let (r, g, b) = (pixel as u32 >> 11, pixel as u32 >> 5 & 63, pixel as u32 & 31);
    (r * 255 / 31) << 16 | (g * 255 / 63) << 8 | (b * 255 / 31)
}

impl Picture {
    pub fn height(&self) -> usize {
        self.pixels.len() / self.width.max(1)
    }

    /// Everything that is not black, in few pieces, which draws faster than single dots.
    pub fn blocks(&self) -> Vec<Block> {
        let mut done: Vec<Block> = Vec::new();
        // Those that end at the row above, from left to right.
        let mut open: Vec<Block> = Vec::new();
        for (y, row) in self.pixels.chunks(self.width.max(1)).enumerate() {
            let mut now = Vec::new();
            let mut above = std::mem::take(&mut open).into_iter().peekable();
            let mut x = 0;
            while x < row.len() {
                let start = x;
                while x < row.len() && row[x] == row[start] {
                    x += 1;
                }
                if row[start] == 0 {
                    continue;
                }
                while above.peek().is_some_and(|b| b.0 < start) {
                    done.extend(above.next());
                }
                let color = rgb(row[start]);
                match above.next_if(|b| (b.0, b.2, b.4) == (start, x, color)) {
                    Some(b) => now.push((b.0, b.1, b.2, y + 1, b.4)),
                    None => now.push((start, y, x, y + 1, color)),
                }
            }
            done.extend(above);
            open = now;
        }
        done.extend(open);
        done
    }

    /// Lines of braille characters, two by four pixels each, for terminals. The most
    /// common colour is the background, so that text shows on any of them.
    pub fn braille(&self) -> Vec<String> {
        const DOTS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        let back = self.colors().first().map_or(0, |c| c.0);
        let on = |x: usize, y: usize| x < self.width && self.pixels.get(y * self.width + x).is_some_and(|p| rgb(*p) != back);
        let cell = |cx: usize, cy: usize| {
            let bits: u32 = (0..8).filter(|i| on(cx * 2 + i % 2, cy * 4 + i / 2)).map(|i| DOTS[i / 2][i % 2]).sum();
            char::from_u32(0x2800 + bits).unwrap_or(' ')
        };
        (0..self.height().div_ceil(4)).map(|y| (0..self.width.div_ceil(2)).map(|x| cell(x, y)).collect()).collect()
    }

    /// The colours and their share of the glass, the most common first.
    pub fn colors(&self) -> Vec<(u32, f32)> {
        let mut count: BTreeMap<u32, usize> = BTreeMap::new();
        for p in &self.pixels {
            *count.entry(rgb(*p)).or_default() += 1;
        }
        let mut out: Vec<(u32, f32)> = count.into_iter().map(|(c, n)| (c, n as f32 / self.pixels.len() as f32)).collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    /// The colours in words, for terminals and assistants, which show no colours.
    pub fn palette(&self) -> String {
        let named: Vec<String> = self.colors().iter().take(6).map(|(c, share)| format!("#{c:06x} {:.0}%", share * 100.)).collect();
        named.join(", ")
    }
}

struct Module {
    part: Part,
    legs: &'static Legs,
    sck: usize,
    mosi: usize,
    miso: Option<usize>,
    select: usize,
    grounded: bool,
    powered: bool,
    selected: bool,
    /// As the chip was told last.
    signals: Vec<bool>,
    /// Bits of a byte that is not complete yet, and how many.
    bits: (u8, u8),
    /// The mode of a message that it could not understand.
    misread: Option<u8>,
    chip: Box<dyn Chip>,
}

pub struct Bus {
    board: &'static Board,
    nets: Option<Nets>,
    pads: Pads,
    modules: Vec<Module>,
    /// Voltages from the engine, and the levels of the pins that the sketch drives.
    /// The sketch tells those itself, because they change much faster.
    volts: BTreeMap<u8, f64>,
    levels: BTreeMap<u8, bool>,
}

impl Bus {
    pub fn new(circuit: &Circuit, board: &'static Board) -> Self {
        let none = Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None, vin: None };
        let mut bus = Self { board, nets: None, pads: none, modules: Vec::new(), volts: BTreeMap::new(), levels: BTreeMap::new() };
        bus.set_circuit(circuit);
        bus
    }

    /// Takes edits while running. Chips that remain keep their registers.
    pub fn set_circuit(&mut self, circuit: &Circuit) {
        let nets = circuit.nets(self.board);
        self.pads = pads(circuit, &nets, self.board);
        let mut old = std::mem::take(&mut self.modules);
        for p in &circuit.parts {
            let (Some(legs), Some(chip)) = (legs(p.kind), chip(p)) else { continue };
            let at = |name| p.terminal(name, self.board).map_or(usize::MAX, |t| nets.of(p.id, t));
            let kept = old.iter().position(|m| m.part.id == p.id && m.part.model == p.model).map(|i| old.swap_remove(i));
            let (sck, mosi, miso, select, grounded) = (at(legs.sck), at(legs.mosi), legs.miso.map(at), at(legs.select), self.pads.gnd == Some(at("GND")));
            self.modules.push(match kept {
                Some(m) => Module { part: p.clone(), sck, mosi, miso, select, grounded, ..m },
                None => Module {
                    part: p.clone(), legs, sck, mosi, miso, select, grounded, powered: false, selected: false,
                    signals: legs.signals.iter().map(|s| s.1).collect(), bits: (0, 0), misread: None, chip,
                },
            });
        }
        self.nets = Some(nets);
        self.settle();
    }

    /// A sketch that starts again has not set any pin.
    pub fn restart(&mut self) {
        self.levels.clear();
        self.settle();
    }

    /// The clock and data pins of each part, for sketches that move them by themselves.
    pub fn wires(&self) -> String {
        let gpio = |n: usize| self.pads.gpio.iter().find(|(_, x)| **x == n).map(|(g, _)| *g);
        let mut out: Vec<String> = self.modules.iter().filter_map(|m| Some(format!("{} {}", gpio(m.sck)?, gpio(m.mosi)?))).collect();
        out.sort();
        out.dedup();
        out.join(" ")
    }

    /// The level at a net, if anything sets it.
    fn level(pads: &Pads, volts: &BTreeMap<u8, f64>, levels: &BTreeMap<u8, bool>, net: usize) -> Option<bool> {
        if pads.gnd == Some(net) {
            return Some(false);
        }
        if [pads.v3, pads.v5].contains(&Some(net)) {
            return Some(true);
        }
        let on = |(_, n): &(&u8, &usize)| **n == net;
        // Of several pins on one net, one that the sketch drives counts.
        pads.gpio.iter().filter(on).find_map(|(g, _)| levels.get(g).copied())
            .or_else(|| pads.gpio.iter().find(on).and_then(|(g, _)| volts.get(g)).and_then(|v| (*v > 2.).then_some(true)))
    }

    /// Tells the chips the levels of their inputs.
    fn settle(&mut self) {
        let Some(nets) = &self.nets else { return };
        for m in self.modules.iter_mut().filter(|m| m.powered) {
            let level = |n: usize| Self::level(&self.pads, &self.volts, &self.levels, n);
            for (i, (name, idle)) in m.legs.signals.iter().enumerate() {
                let net = m.part.terminal(name, self.board).map_or(usize::MAX, |t| nets.of(m.part.id, t));
                let now = level(net).unwrap_or(*idle);
                if m.signals[i] != now {
                    m.signals[i] = now;
                    m.chip.signal(name, now);
                }
            }
            let selected = level(m.select) == Some(false);
            if m.selected != selected {
                m.selected = selected;
                m.bits = (0, 0);
                m.chip.select(selected);
            }
        }
    }

    /// Follows the engine by one step: takes the voltages from the frame and adds
    /// what the parts show to it.
    pub fn follow(&mut self, frame: &mut Frame) {
        self.volts.clone_from(&frame.gpio);
        for m in &mut self.modules {
            let Some(state) = frame.parts.get(&m.part.id) else { continue };
            let powered = state.volts as f64 > ENOUGH;
            if powered && !m.powered && let Some(new) = chip(&m.part) {
                m.chip = new;
                m.signals = m.legs.signals.iter().map(|s| s.1).collect();
                (m.selected, m.bits) = (false, (0, 0));
            }
            m.powered = powered;
        }
        self.settle();
        let Some(nets) = &self.nets else { return };
        for m in self.modules.iter_mut().filter(|m| m.powered) {
            let Some(state) = frame.parts.get_mut(&m.part.id) else { continue };
            let volts = |name: &str| {
                let net = m.part.terminal(name, self.board).map(|t| nets.of(m.part.id, t))?;
                if self.pads.gnd == Some(net) {
                    return Some(0.);
                }
                if [self.pads.v3, self.pads.v5].contains(&Some(net)) {
                    return Some(3.3);
                }
                self.pads.gpio.iter().find(|(_, n)| **n == net).and_then(|(g, _)| self.volts.get(g).copied())
            };
            if let Some(picture) = m.chip.show(state, &volts) {
                frame.pictures.insert(m.part.id, picture);
            }
            if let Some(mode) = m.misread {
                frame.alerts.push((m.part.id, format!("This part needs SPI mode 0 or 3, but the code sends in mode {mode}, so it understands nothing.")));
            }
        }
    }

    /// One byte on the wires. Parts that are selected and hear the clock take it.
    fn byte(&mut self, sck: usize, miso: Option<usize>, mosi: usize, mode: u8, byte: u8) -> u8 {
        let mut back = 0xff;
        for m in self.modules.iter_mut().filter(|m| m.powered && m.grounded && m.selected && m.sck == sck) {
            m.misread = (mode == 1 || mode == 2).then_some(mode);
            if m.misread.is_some() {
                continue;
            }
            // A data line that goes elsewhere floats.
            let answer = m.chip.transfer(if m.mosi == mosi { byte } else { 0xff });
            if m.miso.is_some() && m.miso == miso {
                back &= answer;
            }
        }
        back
    }

    fn bit(&mut self, sck: usize, mosi: usize, high: bool) {
        for m in self.modules.iter_mut().filter(|m| m.powered && m.grounded && m.selected && m.sck == sck) {
            m.bits = (m.bits.0 << 1 | (high && m.mosi == mosi) as u8, m.bits.1 + 1);
            if m.bits.1 == 8 {
                m.chip.transfer(m.bits.0);
                m.bits = (0, 0);
            }
        }
    }

    /// Takes the sketch's `number sck miso mosi mode low {event}`, as spi.inc describes
    /// it. The answer is `number data`, unless the number is 0.
    pub fn answer(&mut self, request: &str) -> Option<String> {
        let mut words = request.split_ascii_whitespace();
        let number = words.next()?;
        let mut pin = || words.next()?.parse::<i32>().ok();
        let (sck, miso, mosi, mode, low) = (pin()?, pin()?, pin()?, pin()?, pin()? == 1);
        // Without a pad there can be no wire, so nobody hears the pin.
        let net = |pads: &Pads, g: i32| u8::try_from(g).ok().and_then(|g| pads.gpio.get(&g).copied());
        let (clock, back, data) = (net(&self.pads, sck), net(&self.pads, miso), net(&self.pads, mosi).unwrap_or(usize::MAX));
        let mut reply = String::new();
        for w in words {
            match w.as_bytes() {
                [b'p', ..] => {
                    let (g, level) = w[1..].split_once('=')?;
                    self.levels.insert(g.parse().ok()?, level == "1");
                    self.settle();
                }
                [b'b', bits @ ..] => {
                    let Some(clock) = clock else { continue };
                    for b in bits {
                        self.bit(clock, data, *b == b'1');
                    }
                }
                [b'w', hex @ ..] => {
                    for pair in hex.chunks_exact(2) {
                        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
                        let mut byte = digit(pair[0])? << 4 | digit(pair[1])?;
                        if low {
                            byte = byte.reverse_bits();
                        }
                        let answer = clock.map_or(0xff, |c| self.byte(c, back, data, mode as u8, byte));
                        if number != "0" {
                            reply += &format!("{:02x}", if low { answer.reverse_bits() } else { answer });
                        }
                    }
                }
                _ => return None,
            }
        }
        (number != "0").then(|| format!("{number} {reply}"))
    }
}

#[cfg(test)]
mod tests;
