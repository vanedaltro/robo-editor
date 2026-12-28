//! Logic chips: what they do with the levels at their legs, and how levels run through
//! several of them. Volts are the business of `solve.rs`.
//!
//! A level of the solver is the one after a step of 10 ms. Shift registers need every edge
//! of the sketch in between, so chips also follow the pins edge by edge, without volts.
//! Leg masks have bit 0 for leg 1. Legs are numbered as in the datasheets.

use std::collections::HashMap;

/// Ground, among the nodes of the solver.
const GROUND: usize = usize::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Function {
    Nand,
    Nor,
    And,
    Or,
    Xor,
    Not,
    /// Passes a level on while its enable input is low.
    Buffer,
    /// 74HC595: serial in, eight outputs that change together.
    ShiftOut,
    /// 74HC165: takes eight inputs together, serial out.
    ShiftIn,
}
use Function::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chip {
    pub function: Function,
    /// HCT and AHCT: 2 V is high, whatever the supply. It needs 5 V.
    pub ttl: bool,
    /// Rises and falls at different levels, for slow signals.
    pub schmitt: bool,
}

const fn bit(leg: usize) -> u32 {
    1 << (leg - 1)
}
fn mask(legs: &[usize]) -> u32 {
    legs.iter().fold(0, |m, l| m | bit(*l))
}
/// `old` with those bits of `new` that are in `part`.
fn mix(old: u32, new: u32, part: u32) -> u32 {
    old & !part | new & part
}

/// QA to QH of the 74HC595.
const Q: [usize; 8] = [15, 1, 2, 3, 4, 5, 6, 7];
const CARRY: usize = 9;
const CLEAR: usize = 10;
const SHIFT: usize = 11;
const LATCH: usize = 12;
const DISABLE: usize = 13;
const DATA: usize = 14;
/// A to H of the 74HC165.
const IN: [usize; 8] = [11, 12, 13, 14, 3, 4, 5, 6];
const LOAD: usize = 1;
const CLOCK: usize = 2;
const NOT_OUT: usize = 7;
const OUT: usize = 9;
const SERIAL: usize = 10;
const INHIBIT: usize = 15;

/// What a shift register remembers. QA, or A, is the lowest bit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Register {
    shift: u8,
    pub store: u8,
    /// The legs as it has seen them last.
    legs: u32,
}

impl Chip {
    pub const fn hc(function: Function) -> Self {
        Self { function, ttl: false, schmitt: false }
    }
    /// Legs for ground and supply.
    pub fn supply(&self) -> (usize, usize) {
        if self.clocked() { (8, 16) } else { (7, 14) }
    }
    pub fn clocked(&self) -> bool {
        matches!(self.function, ShiftOut | ShiftIn)
    }
    /// The legs of each gate: two inputs and the output. A buffer's second is its enable.
    pub fn gates(&self) -> &'static [[usize; 3]] {
        match self.function {
            Nand | And | Or | Xor => &[[1, 2, 3], [4, 5, 6], [9, 10, 8], [12, 13, 11]],
            Nor => &[[2, 3, 1], [5, 6, 4], [8, 9, 10], [11, 12, 13]],
            Not => &[[1, 1, 2], [3, 3, 4], [5, 5, 6], [9, 9, 8], [11, 11, 10], [13, 13, 12]],
            Buffer => &[[2, 1, 3], [5, 4, 6], [9, 10, 8], [12, 13, 11]],
            ShiftOut | ShiftIn => &[],
        }
    }
    pub fn outputs(&self) -> Vec<usize> {
        match self.function {
            ShiftOut => Q.into_iter().chain([CARRY]).collect(),
            ShiftIn => vec![NOT_OUT, OUT],
            _ => self.gates().iter().map(|g| g[2]).collect(),
        }
    }
    pub fn inputs(&self) -> Vec<usize> {
        match self.function {
            ShiftOut => vec![CLEAR, SHIFT, LATCH, DISABLE, DATA],
            ShiftIn => IN.into_iter().chain([LOAD, CLOCK, SERIAL, INHIBIT]).collect(),
            Not => self.gates().iter().map(|g| g[0]).collect(),
            _ => self.gates().iter().flat_map(|g| [g[0], g[1]]).collect(),
        }
    }
    /// The input legs that act together: those of a gate, or of a shift register.
    fn groups(&self) -> Vec<u32> {
        if self.clocked() { vec![mask(&self.inputs())] } else { self.gates().iter().map(|g| bit(g[0]) | bit(g[1])).collect() }
    }
    /// The most volts it runs on.
    pub fn most(&self) -> f64 {
        if self.ttl { 5.5 } else { 6. }
    }
    /// The most milliamps through one output and through the whole chip.
    pub fn limits(&self) -> (f64, f64) {
        if self.function == ShiftOut { (35., 70.) } else { (25., 50.) }
    }
    /// Ohms behind an output, from the typical volts lost at its rated current.
    fn ohms(&self) -> f64 {
        if self.function == ShiftOut || self.ttl { 30. } else { 45. }
    }
    /// Whether an input counts as high. Chips differ around half of the supply, so
    /// this is where most of them switch and not what the datasheet promises.
    fn high(&self, was: bool, volts: f64, supply: f64) -> bool {
        let (up, down) = if self.schmitt { (0.55 * supply, 0.36 * supply) }
            else if self.ttl { (1.45, 1.35) }
            else { (0.51 * supply, 0.49 * supply) };
        volts > if was { down } else { up }
    }

    /// The outputs that drive their leg, and those that are high.
    fn drive(&self, register: &Register, legs: u32) -> (u32, u32) {
        let on = |leg: usize| legs & bit(leg) != 0;
        let pick = |byte: u8| (0..8).filter(|i| byte >> i & 1 == 1).fold(0, |m, i| m | bit(Q[i]));
        match self.function {
            ShiftOut => {
                let carry = if register.shift & 0x80 != 0 { bit(CARRY) } else { 0 };
                (bit(CARRY) | if on(DISABLE) { 0 } else { pick(0xff) }, pick(register.store) | carry)
            }
            ShiftIn => (bit(OUT) | bit(NOT_OUT), if register.shift & 0x80 != 0 { bit(OUT) } else { bit(NOT_OUT) }),
            _ => self.gates().iter().fold((0, 0), |(driven, high), [a, b, y]| {
                let (a, b) = (on(*a), on(*b));
                let up = match self.function {
                    Nand => !(a && b),
                    Nor => !(a || b),
                    And => a && b,
                    Or => a || b,
                    Xor => a != b,
                    Not => !a,
                    _ => a,
                };
                (if self.function == Buffer && b { driven } else { driven | bit(*y) }, if up { high | bit(*y) } else { high })
            }),
        }
    }

    /// Takes the next levels of the legs.
    fn take(&self, r: &mut Register, legs: u32) {
        let on = |leg: usize| legs & bit(leg) != 0;
        let old = r.legs;
        let was = |leg: usize| old & bit(leg) != 0;
        match self.function {
            ShiftOut => {
                // With both clocks on one wire, the outputs are one step behind.
                if on(LATCH) && !was(LATCH) {
                    r.store = r.shift;
                }
                if !on(CLEAR) {
                    r.shift = 0;
                } else if on(SHIFT) && !was(SHIFT) {
                    r.shift = r.shift << 1 | u8::from(on(DATA));
                }
            }
            ShiftIn => {
                if !on(LOAD) {
                    r.shift = (0..8).fold(0, |m, i| m | u8::from(on(IN[i])) << i);
                } else if (on(CLOCK) || on(INHIBIT)) && !(was(CLOCK) || was(INHIBIT)) {
                    r.shift = r.shift << 1 | u8::from(on(SERIAL));
                }
            }
            _ => {}
        }
        r.legs = legs;
    }
}

/// A 74HC165 that answers the sketch between two of its own edges, which is too fast for the
/// solver. So the sketch gets the levels in advance and does the shifting itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// The GPIO that reads. `clock` is `None` if no edge can shift.
    pub data: u8,
    pub clock: Option<u8>,
    pub load: u8,
    pub inhibit: Option<u8>,
    /// `0` or `1` for each bit in the order they come out, and one more for all after them.
    pub bits: String,
}

impl Answer {
    /// As the sketch is told: data clock load inhibit bits, with -1 for no pin.
    pub fn line(&self) -> String {
        let pin = |g: Option<u8>| g.map_or(-1, i32::from);
        format!("{} {} {} {} {}", self.data, pin(self.clock), self.load, pin(self.inhibit), self.bits)
    }
}

/// A chip in the circuit.
#[derive(Clone, Debug, PartialEq)]
struct Placed {
    part: u32,
    chip: Chip,
    /// The solver's node of each leg.
    nodes: Vec<usize>,
    powered: bool,
    /// Levels as the solver has them, and those for legs that no pin or chip drives.
    seen: u32,
    still: u32,
    register: Register,
    /// Amps out of the outputs and into them, and the most of one.
    load: [f64; 3],
}

impl Placed {
    fn node(&self, leg: usize) -> usize {
        self.nodes[leg - 1]
    }
    fn drive(&self) -> (u32, u32) {
        if self.powered { self.chip.drive(&self.register, self.seen) } else { (0, 0) }
    }
    fn volts(&self, v: &[f64]) -> (f64, f64) {
        let (ground, supply) = self.chip.supply();
        (at(v, self.node(ground)), at(v, self.node(supply)))
    }
}

fn at(v: &[f64], node: usize) -> f64 {
    if node == GROUND { 0. } else { v.get(node).copied().unwrap_or(0.) }
}

/// All logic chips of a circuit.
#[derive(Clone, Debug, Default)]
pub struct Logic {
    chips: Vec<Placed>,
    /// GPIOs and their nodes, and what the sketch puts on them if it drives them.
    pins: Vec<(u8, usize)>,
    heard: HashMap<u8, bool>,
    nodes: usize,
    /// GPIOs that reach a shift register.
    listens: crate::board::PinSet,
    /// Outputs that can matter to another chip.
    used: usize,
    /// A chip whose outputs never came to rest in the last solution.
    pub restless: Option<u32>,
}

impl Logic {
    pub fn is_empty(&self) -> bool {
        self.chips.is_empty()
    }
    pub fn listens(&self) -> crate::board::PinSet {
        self.listens
    }

    /// Takes the chips of an edited circuit. Those that remain keep what they hold.
    pub fn wire(&mut self, chips: Vec<(u32, Chip, Vec<usize>)>, pins: Vec<(u8, usize)>, nodes: usize) {
        let old = std::mem::take(&mut self.chips);
        self.chips = chips.into_iter().map(|(part, chip, nodes)| match old.iter().find(|c| c.part == part && c.chip == chip) {
            Some(c) => Placed { nodes, ..c.clone() },
            None => Placed { part, chip, nodes, powered: false, seen: 0, still: 0, register: Register::default(), load: [0.; 3] },
        }).collect();
        (self.pins, self.nodes, self.restless) = (pins, nodes, None);
        // Back from the inputs of shift registers through the gates before them.
        let mut wanted: Vec<usize> = Vec::new();
        let inputs = |c: &Placed| c.chip.inputs().into_iter().map(|l| c.node(l)).collect::<Vec<_>>();
        self.chips.iter().filter(|c| c.chip.clocked()).for_each(|c| wanted.extend(inputs(c)));
        loop {
            let before = wanted.len();
            for c in &self.chips {
                for [a, b, y] in c.chip.gates() {
                    if wanted.contains(&c.node(*y)) {
                        for n in [c.node(*a), c.node(*b)] {
                            if !wanted.contains(&n) {
                                wanted.push(n);
                            }
                        }
                    }
                }
            }
            if wanted.len() == before {
                break;
            }
        }
        self.listens = self.pins.iter().filter(|(g, n)| *g < crate::board::PINS && *n != GROUND && wanted.contains(n)).fold(0, |m, (g, _)| m | 1 << g);
        self.heard.retain(|g, _| self.listens >> g & 1 == 1);
        let all: Vec<usize> = self.chips.iter().flat_map(&inputs).filter(|n| *n != GROUND).collect();
        self.used = self.chips.iter().flat_map(|c| c.chip.outputs().into_iter().map(|l| c.node(l))).filter(|n| all.contains(n)).count();
    }

    /// Everything between two nodes that is a resistor: supplies, inputs and outputs.
    pub fn resistors(&self) -> Vec<(usize, usize, f64)> {
        let mut out = Vec::new();
        for c in &self.chips {
            let (ground, supply) = c.chip.supply();
            let (ground, supply) = (c.node(ground), c.node(supply));
            out.push((supply, ground, 1e6));
            out.extend(c.chip.inputs().into_iter().map(|l| (c.node(l), ground, 1e8)));
            let (driven, high) = c.drive();
            for leg in c.chip.outputs() {
                out.push(match (driven & bit(leg) != 0, high & bit(leg) != 0) {
                    (true, true) => (c.node(leg), supply, c.chip.ohms()),
                    (true, false) => (c.node(leg), ground, c.chip.ohms()),
                    _ => (c.node(leg), ground, 1e8),
                });
            }
        }
        out
    }

    /// How often the circuit may be solved until all gates agree with their inputs: once for
    /// each in the longest row of them. The same again with only one gate changing at a time,
    /// because two gates of a latch that change together would go on forever.
    pub fn patience(&self) -> (usize, usize) {
        let row = if self.restless.is_some() { 1 } else { self.used + 1 };
        (row, 2 * row + 1)
    }

    /// Reads the inputs from a solution. Returns a chip whose outputs change by that, after
    /// which the solution is not true any more. With `one`, no more than one gate changes.
    pub fn read(&mut self, v: &[f64], one: bool) -> Option<u32> {
        let mut changed = None;
        for c in &mut self.chips {
            let (ground, supply) = c.volts(v);
            let volts = supply - ground;
            let next = c.chip.inputs().into_iter().fold(0, |m, leg| {
                let high = c.chip.high(c.seen & bit(leg) != 0, at(v, c.node(leg)) - ground, volts);
                if high { m | bit(leg) } else { m }
            });
            let mut before = c.drive();
            c.powered = volts > 1.8;
            for group in c.chip.groups() {
                c.seen = mix(c.seen, next, group);
                let after = c.drive();
                if (after.0, after.0 & after.1) != (before.0, before.0 & before.1) {
                    changed = changed.or(Some(c.part));
                    before = after;
                    if one {
                        return changed;
                    }
                }
            }
        }
        changed
    }

    /// Adds the currents of a solution that lasts for `share` of a step.
    pub fn weigh(&mut self, v: &[f64], share: f64) {
        for c in &mut self.chips {
            let ((ground, supply), (driven, high)) = (c.volts(v), c.drive());
            let mut sums = [0f64; 3];
            for leg in c.chip.outputs().into_iter().filter(|l| driven & bit(*l) != 0) {
                let up = high & bit(leg) != 0;
                let amps = (if up { supply } else { ground } - at(v, c.node(leg))) / c.chip.ohms();
                sums[usize::from(amps < 0.)] += amps.abs();
                sums[2] = sums[2].max(amps.abs());
            }
            c.load.iter_mut().zip(sums).for_each(|(l, s)| *l += s * share);
        }
    }
    pub fn unload(&mut self) {
        self.chips.iter_mut().for_each(|c| c.load = [0.; 3]);
    }
    /// Amps through the chip, and the most through one output.
    pub fn load(&self, part: u32) -> (f64, f64) {
        self.chips.iter().find(|c| c.part == part).map_or((0., 0.), |c| (c.load[0].max(c.load[1]), c.load[2]))
    }

    /// The step is over. Levels that come from no pin or chip change only now. `drives` says
    /// whether the sketch drives a GPIO. Its edges tell more than the solver knows.
    pub fn rest(&mut self, drives: impl Fn(u8) -> bool) {
        let pins: Vec<usize> = self.pins.iter().filter(|(g, _)| drives(*g)).map(|p| p.1).collect();
        for c in &mut self.chips {
            if !c.powered {
                (c.register, c.still) = (Register::default(), 0);
                continue;
            }
            let free: Vec<usize> = c.chip.inputs().into_iter().filter(|l| !pins.contains(&c.node(*l))).collect();
            c.still = mix(c.still, c.seen, mask(&free));
        }
        self.ripple();
    }

    /// The sketch changes a pin, or lets go of it.
    pub fn hear(&mut self, gpio: u8, level: Option<bool>) {
        if self.listens >> gpio.min(crate::board::PINS) & 1 == 0 {
            return;
        }
        let before = match level {
            Some(l) => self.heard.insert(gpio, l),
            None => self.heard.remove(&gpio),
        };
        if before != level {
            self.ripple();
        }
    }

    /// Lets levels run through the chips. All of them look at the same moment before any
    /// changes, so that a register in a chain shifts what the one before it had until now.
    fn ripple(&mut self) {
        for round in 0..64 {
            let mut levels: Vec<Option<bool>> = vec![None; self.nodes];
            for c in self.chips.iter().filter(|c| c.powered) {
                let (driven, high) = c.chip.drive(&c.register, c.register.legs);
                for leg in c.chip.outputs().into_iter().filter(|l| driven & bit(*l) != 0 && c.node(*l) != GROUND) {
                    levels[c.node(leg)] = Some(high & bit(leg) != 0);
                }
            }
            for (g, node) in self.pins.iter().filter(|p| p.1 != GROUND) {
                levels[*node] = self.heard.get(g).copied().or(levels[*node]);
            }
            let mut changed = false;
            for c in self.chips.iter_mut().filter(|c| c.powered) {
                let legs = c.chip.inputs().into_iter().fold(0, |m, leg| {
                    let level = levels.get(c.node(leg)).copied().flatten();
                    if level.unwrap_or(c.still & bit(leg) != 0) && c.node(leg) != GROUND { m | bit(leg) } else { m }
                });
                // A latch of two gates only comes to rest if they change one after the other.
                for group in c.chip.groups() {
                    let next = mix(c.register.legs, legs, group);
                    if next != c.register.legs && !(changed && round >= 32) {
                        c.chip.take(&mut c.register, next);
                        changed = true;
                    }
                }
            }
            if !changed {
                return;
            }
        }
    }

    /// What a shift register holds: the outputs of a 74HC595, or the inputs of a 74HC165.
    pub fn byte(&self, part: u32) -> u8 {
        self.chips.iter().find(|c| c.part == part).map_or(0, |c| match c.chip.function {
            ShiftIn => (0..8).fold(0, |m, i| m | u8::from(c.seen & bit(IN[i]) != 0) << i),
            _ => c.register.store,
        })
    }

    /// The node before an enabled buffer whose output is on this one, as in a level shifter.
    pub fn before(&self, node: usize) -> Option<usize> {
        self.chips.iter().filter(|c| c.chip.function == Buffer && c.powered && node != GROUND).find_map(|c| {
            let [a, enable, _] = c.chip.gates().iter().find(|g| c.node(g[2]) == node)?;
            (c.seen & bit(*enable) == 0).then(|| c.node(*a))
        })
    }

    /// Makes the answer of a 74HC165 to the sketch. `reads` gives the GPIO that hears a node, and
    /// `drives` the one that drives it.
    pub fn answer(&self, part: u32, reads: impl Fn(usize) -> Option<u8>, drives: impl Fn(usize) -> Option<u8>) -> Option<Answer> {
        let first = self.chips.iter().find(|c| c.part == part && c.powered && c.chip.function == ShiftIn)?;
        let data = reads(first.node(OUT))?;
        let load = drives(first.node(LOAD))?;
        let inhibit = drives(first.node(INHIBIT));
        let stuck = inhibit.is_none() && first.seen & bit(INHIBIT) != 0;
        let clock = drives(first.node(CLOCK)).filter(|_| !stuck);
        let (mut bits, mut c, mut left) = (String::new(), first, self.chips.len());
        let digit = |c: &Placed, leg: usize| if c.seen & bit(leg) != 0 { '1' } else { '0' };
        loop {
            bits.extend(IN.iter().rev().map(|l| digit(c, *l)));
            left -= 1;
            // The one before it in a chain, if it goes along with the same signals.
            let next = self.chips.iter().find(|d| {
                d.powered && d.chip.function == ShiftIn && d.node(OUT) == c.node(SERIAL) && [LOAD, CLOCK].iter().all(|l| d.node(*l) == c.node(*l))
            });
            match next.filter(|_| left > 0 && c.node(SERIAL) != GROUND) {
                Some(d) => c = d,
                None => break,
            }
        }
        bits.push(digit(c, SERIAL));
        Some(Answer { data, clock, load, inhibit, bits })
    }

    /// What tells one state of all chips from another.
    pub fn state(&self) -> Vec<(Register, u32)> {
        self.chips.iter().map(|c| (c.register, c.seen)).collect()
    }
    /// Takes over how the gates stand, from before or from the same chips elsewhere.
    pub fn recall(&mut self, state: &[(Register, u32)]) {
        self.chips.iter_mut().zip(state).for_each(|(c, s)| c.seen = s.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIGH: f64 = 3.3;

    /// A chip on nodes of its own: node 0 is its supply, and leg n is node n.
    fn alone(chip: Chip) -> (Logic, Vec<f64>) {
        let (ground, supply) = chip.supply();
        let mut logic = Logic::default();
        let nodes = (1..=supply).map(|l| if l == ground { GROUND } else if l == supply { 0 } else { l }).collect();
        logic.wire(vec![(1, chip, nodes)], (1..=supply as u8).map(|l| (l, l as usize)).collect(), supply + 1);
        let mut v = vec![0.; supply + 1];
        v[0] = HIGH;
        logic.read(&v, false);
        logic.rest(|_| false);
        (logic, v)
    }

    #[test]
    fn gates_follow_their_truth_tables() {
        let table = [(Nand, [1, 1, 1, 0]), (Nor, [1, 0, 0, 0]), (And, [0, 0, 0, 1]), (Or, [0, 1, 1, 1]), (Xor, [0, 1, 1, 0])];
        for (function, want) in table {
            let chip = Chip::hc(function);
            for gate in chip.gates() {
                for (i, want) in want.into_iter().enumerate() {
                    let (mut logic, mut v) = alone(chip);
                    (v[gate[0]], v[gate[1]]) = ((i & 1) as f64 * HIGH, (i >> 1) as f64 * HIGH);
                    logic.read(&v, false);
                    let (driven, high) = logic.chips[0].drive();
                    assert_eq!(driven, mask(&chip.outputs()));
                    assert_eq!(high & bit(gate[2]) != 0, want == 1, "{function:?} {gate:?} {i}");
                }
            }
        }
        for schmitt in [false, true] {
            let (mut logic, mut v) = alone(Chip { schmitt, ..Chip::hc(Not) });
            v[13] = HIGH;
            logic.read(&v, false);
            assert_eq!(logic.chips[0].drive().1, mask(&[2, 4, 6, 8, 10]));
            // Below the middle only one of them has changed its mind.
            v[13] = HIGH * 0.45;
            logic.read(&v, false);
            assert_eq!(logic.chips[0].drive().1 & bit(12) != 0, !schmitt);
        }
    }

    #[test]
    fn a_buffer_lets_go_when_it_is_disabled() {
        let (mut logic, mut v) = alone(Chip { function: Buffer, ttl: true, schmitt: false });
        v[0] = 5.;
        // Channel 1 is on and high, 2 on and low, 3 and 4 off.
        (v[2], v[10], v[13], v[12]) = (2., 5., 5., 5.);
        logic.read(&v, false);
        assert_eq!(logic.chips[0].drive(), (mask(&[3, 6]), mask(&[3, 11])));
        assert_eq!((logic.before(3), logic.before(8)), (Some(2), None));
        assert!(logic.resistors().contains(&(3, 0, 30.)));
    }

    #[test]
    fn no_leg_is_used_twice() {
        for function in [Nand, Nor, And, Or, Xor, Not, Buffer, ShiftOut, ShiftIn] {
            let chip = Chip::hc(function);
            let (ground, supply) = chip.supply();
            let mut legs = [chip.inputs(), chip.outputs(), vec![ground, supply]].concat();
            legs.sort();
            assert_eq!(legs, (1..=supply).collect::<Vec<_>>(), "{function:?}");
        }
    }

    fn pulse(l: &mut Logic, pin: usize) {
        l.hear(pin as u8, Some(true));
        l.hear(pin as u8, Some(false));
    }

    #[test]
    fn a_595_takes_bits_and_shows_them_all_at_once() {
        let (mut l, _) = alone(Chip::hc(ShiftOut));
        l.hear(CLEAR as u8, Some(true));
        for i in (0..8).rev() {
            l.hear(DATA as u8, Some(0b1010_0110 >> i & 1 == 1));
            pulse(&mut l, SHIFT);
        }
        assert_eq!(l.byte(1), 0);
        pulse(&mut l, LATCH);
        // The first bit has gone on to QH, as with `shiftOut(..., MSBFIRST, ...)`.
        assert_eq!(l.byte(1), 0b1010_0110);
        assert_eq!(l.chips[0].drive(), (mask(&Q) | bit(CARRY), mask(&[Q[1], Q[2], Q[5], Q[7], CARRY])));
        l.hear(CLEAR as u8, Some(false));
        assert_eq!(l.byte(1), 0b1010_0110);
        pulse(&mut l, LATCH);
        assert_eq!(l.byte(1), 0);
        // With both clocks on one wire, the outputs are a clock behind.
        l.hear(CLEAR as u8, Some(true));
        l.hear(DATA as u8, Some(true));
        let r = &mut Register { legs: mask(&[CLEAR, DATA]), ..Default::default() };
        for want in [0, 1, 3] {
            l.chips[0].chip.take(r, mask(&[CLEAR, DATA, SHIFT, LATCH]));
            l.chips[0].chip.take(r, mask(&[CLEAR, DATA]));
            assert_eq!(r.store, want);
        }
    }

    #[test]
    fn a_165_gives_h_first() {
        let (mut l, mut v) = alone(Chip::hc(ShiftIn));
        for leg in [IN[7], IN[4], IN[0], SERIAL] {
            v[leg] = HIGH;
        }
        l.read(&v, false);
        l.rest(|_| false);
        let gpio = |n: usize| Some(n as u8);
        let a = l.answer(1, gpio, gpio).unwrap();
        assert_eq!(a.line(), "9 2 1 15 100100011");
        l.hear(LOAD as u8, Some(false));
        l.hear(LOAD as u8, Some(true));
        let out: String = (0..10).map(|_| {
            let high = l.chips[0].chip.drive(&l.chips[0].register, 0).1;
            assert_eq!(high & bit(OUT) != 0, high & bit(NOT_OUT) == 0);
            pulse(&mut l, CLOCK);
            if high & bit(OUT) != 0 { '1' } else { '0' }
        }).collect();
        assert_eq!(out, "1001000111");
        // While one clock input is high, the other does nothing.
        l.hear(LOAD as u8, Some(false));
        l.hear(LOAD as u8, Some(true));
        l.hear(INHIBIT as u8, Some(true));
        let before = l.chips[0].register.shift;
        pulse(&mut l, CLOCK);
        assert_eq!(l.chips[0].register.shift, before);
    }
}
