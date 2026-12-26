//! The I2C side of a part from a file: registers that the sketch reads and writes, and commands
//! that it sends to get an answer.

use super::formula::Formula;
use crate::sketch::part::{Running, Script};
use super::{Own, Shown};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct I2c {
    pub address: Formula,
    pub sda: usize,
    pub scl: usize,
    /// Ohms from both lines to the supply, if the part has them.
    pub pullup: Option<f64>,
    /// How many bytes of a write choose the register.
    pub pointer: usize,
    /// The bits of the first byte that count for it. Some chips use the others as flags.
    pub mask: u32,
    /// An address is a whole register and not a byte of one.
    pub whole: bool,
    pub registers: Vec<Register>,
    pub commands: Vec<Command>,
}

impl I2c {
    /// The address it has with these volts at its legs.
    pub fn address(&self, shown: &Shown, dials: &[f64]) -> u8 {
        (self.address.value(&shown.values(dials)) as i64).clamp(0, 0x7f) as u8
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Register {
    pub name: String,
    pub at: u32,
    pub bytes: u32,
    pub little: bool,
    /// Kept as the sketch wrote it, from this on. Without it the sketch cannot change anything.
    pub start: Option<u64>,
    /// What the sketch reads, if that is not what is stored.
    pub value: Option<Formula>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub bytes: Vec<u8>,
    /// Seconds until the answer is there.
    pub wait: f64,
    pub answer: Vec<Field>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Value { bits: u32, value: Formula },
    /// A CRC-8 over the bytes since the last one, or over all of them.
    Check { all: bool },
}

/// The bits of a number in a register. One that does not fit stops at the end of the range.
fn fit(x: f64, bits: u32) -> u64 {
    let most = (1u64 << bits) - 1;
    let whole = (x.round() as i64).clamp(-(1i64 << (bits - 1)), most as i64);
    whole as u64 & most
}

/// As Sensirion and many others count it: polynomial 0x31, from 0xFF.
fn crc(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0xff, |crc, b| (0..8).fold(crc ^ b, |c: u8, _| if c & 0x80 != 0 { c << 1 ^ 0x31 } else { c << 1 }))
}

#[derive(Debug, PartialEq)]
pub struct Code {
    pub script: Script,
    /// Its line 0 in the file, counted from 0.
    pub line: usize,
    /// How many of its numbers are dials, which it only reads, and how many it sets.
    pub sets: usize,
    pub steps: bool,
}

/// The state of a chip, with registers, commands or code.
pub struct Chip {
    own: Own,
    dials: Vec<f64>,
    shown: Shown,
    stored: Vec<u64>,
    /// The numbers that the code sets, and the code since the power went on.
    set: Vec<f64>,
    running: Option<Running>,
    pointer: u32,
    /// The last command and when it came, and its answer once it was worked out.
    asked: Option<(usize, f64)>,
    answer: Option<Vec<u8>>,
    /// A register that the sketch wanted and the file does not have.
    pub unknown: Option<u32>,
}

impl Chip {
    pub fn new(own: Own) -> Self {
        let mut c = Self { own, dials: Vec::new(), shown: Shown::default(), stored: Vec::new(), set: Vec::new(), running: None, pointer: 0, asked: None, answer: None, unknown: None };
        c.reset();
        c
    }

    fn i2c(&self) -> &'static I2c {
        static NONE: I2c = I2c { address: Formula::Number(0.), sda: 0, scl: 0, pullup: None, pointer: 1, mask: 0xff, whole: false, registers: Vec::new(), commands: Vec::new() };
        self.own.design().i2c.as_ref().unwrap_or(&NONE)
    }

    /// After the power was off.
    pub fn reset(&mut self) {
        self.stored = self.i2c().registers.iter().map(|r| r.start.unwrap_or(0)).collect();
        (self.pointer, self.asked, self.answer) = (0, None, None);
        self.set = vec![0.; self.own.design().code.as_ref().map_or(0, |c| c.sets)];
        self.running = None;
        self.work_out();
    }

    /// Takes a new version of the file, or other settings of the dials.
    pub fn set(&mut self, own: Own, dials: Vec<f64>) {
        self.dials = dials;
        if self.own != own {
            self.own = own;
            self.unknown = None;
            self.reset();
        }
        self.work_out();
    }

    /// Whether it has power. One that names no legs for it always has.
    pub fn fed(&self, part: u32, all: &HashMap<u32, Arc<Shown>>) -> bool {
        all.get(&part).is_some_and(|s| self.own.powered(s))
    }

    /// Follows the circuit by one step, and hands back what its formulas may use.
    pub fn follow(&mut self, part: u32, all: &mut HashMap<u32, Arc<Shown>>, dt: f64, powered: bool) {
        let Some(shown) = all.get_mut(&part) else { return };
        self.shown.volts.clone_from(&shown.volts);
        self.shown.time = shown.time;
        self.work_out();
        if !powered && self.running.is_some() {
            self.reset();
        }
        if let Some(code) = self.own.design().code.as_ref().filter(|_| powered) {
            self.running.get_or_insert_with(|| Running::new(&code.script));
            if code.steps {
                let volts = std::mem::take(&mut self.shown.volts);
                self.run(|r, n| r.step(dt, &volts, n));
                self.shown.volts = volts;
            }
        }
        Arc::make_mut(shown).registers.clone_from(&self.shown.registers);
    }

    /// Lets the code do something with the numbers that it knows: the dials, the stored
    /// registers and its own.
    fn run<T>(&mut self, act: impl FnOnce(&mut Running, &mut Vec<f64>) -> T) -> Option<T> {
        let mut running = self.running.take()?;
        let i2c = self.i2c();
        let mut n: Vec<f64> = (0..self.own.dials.len()).map(|i| self.dials.get(i).copied().unwrap_or(0.)).collect();
        let kept: Vec<usize> = (0..i2c.registers.len()).filter(|i| i2c.registers[*i].start.is_some()).collect();
        n.extend(kept.iter().map(|i| self.stored[*i] as f64));
        n.extend(&self.set);
        n.push(self.shown.time);
        let r = act(&mut running, &mut n);
        let from = self.own.dials.len();
        for (i, v) in kept.iter().zip(&n[from..]) {
            self.stored[*i] = fit(*v, i2c.registers[*i].bytes * 8);
        }
        let from = from + kept.len();
        let count = self.set.len();
        self.set.copy_from_slice(&n[from..from + count]);
        self.running = Some(running);
        self.work_out();
        Some(r)
    }

    /// What is wrong with the running code.
    pub fn trouble(&self) -> Option<String> {
        let (r, code) = (self.running.as_ref()?, self.own.design().code.as_ref()?);
        if let Some((why, line)) = &r.ended {
            let at = code.line + line.map_or(0, |l| l as usize) + 1;
            return Some(format!("The code of this part stopped: {why}. Line {at} of {}.", super::path(&self.own.id)));
        }
        r.slow().then(|| "The code of this part is too slow for its steps, so it falls behind.".into())
    }

    /// The registers one after the other, because a formula may use those before it.
    fn work_out(&mut self) {
        let i2c = self.i2c();
        self.shown.registers = self.stored.iter().map(|v| *v as f64).chain(self.set.iter().copied()).collect();
        for (i, r) in i2c.registers.iter().enumerate() {
            if r.start.is_none() {
                self.shown.registers[i] = self.content(i) as f64;
            }
        }
    }

    /// What the sketch reads from a register.
    fn content(&self, i: usize) -> u64 {
        let r = &self.i2c().registers[i];
        r.value.as_ref().map_or(self.stored[i], |f| fit(f.value(&self.shown.values(&self.dials)), r.bytes * 8))
    }

    pub fn registers(&self) -> &[f64] {
        &self.shown.registers
    }

    pub fn address(&self) -> u8 {
        self.i2c().address(&self.shown, &self.dials)
    }

    /// The register at an address, and which byte of it, counted as it goes over the line.
    fn at(&self, at: u32) -> Option<(usize, u32)> {
        let i2c = self.i2c();
        i2c.registers.iter().enumerate().find_map(|(i, r)| {
            let span = if i2c.whole { 1 } else { r.bytes };
            (r.at..r.at + span).contains(&at).then(|| (i, at - r.at))
        })
    }

    fn shift(r: &Register, byte: u32) -> u32 {
        8 * if r.little { byte } else { r.bytes - 1 - byte }
    }

    pub fn write(&mut self, data: &[u8], now: f64) {
        let i2c = self.i2c();
        if data.is_empty() {
            return;
        }
        if i2c.registers.is_empty() && i2c.commands.is_empty() {
            self.run(|r, n| r.received(data, n));
            return;
        }
        // The longest command that begins like this.
        let hit = i2c.commands.iter().enumerate().filter(|(_, c)| data.starts_with(&c.bytes)).max_by_key(|(_, c)| c.bytes.len());
        if let Some((i, _)) = hit {
            (self.asked, self.answer) = (Some((i, now)), None);
            return;
        }
        if i2c.registers.is_empty() || data.len() < i2c.pointer {
            return;
        }
        (self.asked, self.answer) = (None, None);
        let (pointer, values) = data.split_at(i2c.pointer);
        self.pointer = pointer.iter().enumerate().fold(0, |p, (i, b)| p << 8 | *b as u32 & if i == 0 { i2c.mask } else { 0xff });
        for (i, b) in values.iter().enumerate() {
            let Some((ix, byte)) = self.place(i as u32) else { break };
            let r = &i2c.registers[ix];
            if r.start.is_some() {
                let shift = Self::shift(r, byte);
                self.stored[ix] = self.stored[ix] & !(0xff << shift) | (*b as u64) << shift;
            }
        }
        if !i2c.whole {
            self.pointer = self.pointer.wrapping_add(values.len() as u32);
        }
        self.work_out();
    }

    /// The byte that comes `i` after the pointer. A whole register begins again after its end.
    fn place(&self, i: u32) -> Option<(usize, u32)> {
        if self.i2c().whole {
            let (ix, _) = self.at(self.pointer)?;
            return Some((ix, i % self.i2c().registers[ix].bytes));
        }
        self.at(self.pointer.wrapping_add(i))
    }

    /// Nothing while the chip is still measuring.
    pub fn read(&mut self, want: usize, now: f64) -> Option<Vec<u8>> {
        let i2c = self.i2c();
        if i2c.registers.is_empty() && i2c.commands.is_empty() {
            let mut answer = self.run(|r, n| r.requested(want, n))??;
            answer.resize(want, 0xff);
            return Some(answer);
        }
        if let Some((c, at)) = self.asked {
            let command = &i2c.commands[c];
            if now - at < command.wait {
                return None;
            }
            // As it was then, however often the sketch asks for it.
            let mut answer = self.answer.take().unwrap_or_else(|| self.answer_to(command));
            self.answer = Some(answer.clone());
            answer.resize(want, 0xff);
            return Some(answer);
        }
        if i2c.registers.is_empty() {
            return None;
        }
        self.work_out();
        if self.at(self.pointer).is_none() {
            self.unknown = Some(self.pointer);
        }
        let out = (0..want as u32).map(|i| self.place(i).map_or(0, |(ix, byte)| {
            (self.content(ix) >> Self::shift(&i2c.registers[ix], byte)) as u8
        })).collect();
        if !i2c.whole {
            self.pointer = self.pointer.wrapping_add(want as u32);
        }
        Some(out)
    }

    fn answer_to(&self, c: &Command) -> Vec<u8> {
        let values = self.shown.values(&self.dials);
        let (mut out, mut from) = (Vec::new(), 0);
        let (mut bits, mut count) = (0u64, 0);
        for f in &c.answer {
            match f {
                Field::Value { bits: n, value } => {
                    bits = bits << n | fit(value.value(&values), *n);
                    count += n;
                    while count >= 8 {
                        count -= 8;
                        out.push((bits >> count) as u8);
                    }
                    bits &= (1 << count) - 1;
                }
                Field::Check { all } => {
                    out.push(crc(if *all { &out } else { &out[from..] }));
                    from = out.len();
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_fit_their_bits() {
        assert_eq!([fit(5., 8), fit(-1., 8), fit(300., 8), fit(-300., 8), fit(-2., 16), fit(1e30, 32), fit(-1e30, 32)], [5, 255, 255, 128, 0xfffe, 0xffff_ffff, 0x8000_0000]);
        // The example in Sensirion's data sheets.
        assert_eq!(crc(&[0xbe, 0xef]), 0x92);
    }
}
