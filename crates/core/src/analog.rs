//! Op-amps, comparators and the 555: what their outputs do for the volts at their inputs.
//! Between two solutions each output stands still, at its lowest, at its highest, or, for an
//! op-amp, as an amplifier between them. `solve.rs` asks again until all of them agree.

/// Ground, among the nodes of the solver.
const GROUND: usize = usize::MAX;
/// Of an op-amp without feedback. Real ones have more, but their inputs differ by a few
/// millivolts, so nobody would see it.
const GAIN: f64 = 2e4;
/// Volts by which the inputs of a comparator have to differ.
const APART: f64 = 1e-6;
const OPEN: f64 = 1e8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    OpAmp,
    /// Its output only pulls down.
    Comparator,
    Timer,
}
use What::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chip {
    pub what: What,
    /// Volts of its supply.
    pub least: f64,
    pub most: f64,
    /// How far the output stays below the supply and above ground.
    pub top: f64,
    pub low: f64,
    /// Ohms behind the output, and the most amps, when it is high and when it is low.
    pub ohms: (f64, f64),
    pub amps: (f64, f64),
    /// How far below the supply one of two inputs has to be.
    pub room: f64,
    /// What it takes for itself, as ohms. For a timer the chain of three resistors adds to it.
    pub idle: f64,
    /// Each of the three resistors that make the thresholds of a timer.
    pub chain: f64,
}

pub const LM358: Chip = Chip { what: OpAmp, least: 3., most: 32., top: 1.3, low: 0.005, ohms: (40., 40.), amps: (0.03, 0.015), room: 1.5, idle: 7000., chain: 0. };
pub const MCP6002: Chip = Chip { what: OpAmp, least: 1.8, most: 6., top: 0.025, low: 0.025, ohms: (150., 150.), amps: (0.02, 0.02), room: 0., idle: 25_000., chain: 0. };
pub const LM393: Chip = Chip { what: Comparator, least: 2., most: 36., top: 0., low: 0., ohms: (OPEN, 40.), amps: (1., 0.016), room: 1.5, idle: 12_000., chain: 0. };
pub const NE555: Chip = Chip { what: Timer, least: 4.5, most: 16., top: 1.3, low: 0.05, ohms: (8., 8.), amps: (0.2, 0.2), room: 0., idle: 2500., chain: 5000. };
pub const TLC555: Chip = Chip { what: Timer, least: 2., most: 15., top: 0.02, low: 0.02, ohms: (150., 10.), amps: (0.01, 0.1), room: 0., idle: 25_000., chain: 100_000. };

/// Legs are numbered from 1, as in the datasheets. All of these chips have eight.
pub const GND: usize = 4;
pub const VCC: usize = 8;
const TRIG: usize = 2;
const RST: usize = 4;
const CTRL: usize = 5;
const THR: usize = 6;
const DIS: usize = 7;

impl Chip {
    /// Legs for ground and supply.
    pub fn supply(&self) -> (usize, usize) {
        if self.what == Timer { (1, VCC) } else { (GND, VCC) }
    }
    /// The legs of each amplifier: input that turns around, the other input, and output.
    pub fn units(&self) -> &'static [[usize; 3]] {
        if self.what == Timer { &[[TRIG, THR, 3]] } else { &[[2, 3, 1], [6, 5, 7]] }
    }
    /// Inputs that need something to hold them, if the output is in use.
    pub fn inputs(&self, unit: usize) -> Vec<usize> {
        let [a, b, _] = self.units()[unit];
        // Inside a bipolar 555, RST is held high.
        if self.what == Timer && self.chain > 1e4 { vec![a, b, RST] } else { vec![a, b] }
    }
}

/// What an output does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Out {
    #[default]
    Low,
    High,
    /// An amplifier between the two, with its current from the supply or else from ground.
    Between { up: bool },
}

/// What the solver has between its nodes.
#[derive(Clone, Copy, Debug)]
pub enum Piece {
    Resistor(usize, usize, f64),
    /// plus, minus, volts, ohms
    Supply(usize, usize, f64, f64),
    /// out, plus, minus, ground, where its current comes from, gain, ohms
    Amp(usize, usize, usize, usize, usize, f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
struct Placed {
    part: u32,
    chip: Chip,
    nodes: Vec<usize>,
    powered: bool,
    outs: [Out; 2],
    /// Whether an output has left its lowest or highest level while this moment is solved.
    left: [[bool; 2]; 2],
    /// Amps out of each output, over the step. Below zero they flow in.
    amps: [f64; 2],
}

fn at(v: &[f64], node: usize) -> f64 {
    if node == GROUND { 0. } else { v.get(node).copied().unwrap_or(0.) }
}

impl Placed {
    fn node(&self, leg: usize) -> usize {
        self.nodes[leg - 1]
    }
    fn volts(&self, v: &[f64]) -> (f64, f64) {
        let (ground, supply) = self.chip.supply();
        (at(v, self.node(ground)), at(v, self.node(supply)))
    }

    /// What an output wants to do in this solution.
    fn next(&self, unit: usize, v: &[f64]) -> Out {
        let (ground, supply) = self.volts(v);
        let ([minus, plus, out], now) = (self.chip.units()[unit].map(|l| at(v, self.node(l))), self.outs[unit]);
        match self.chip.what {
            Comparator => if plus - minus > APART { Out::High } else if minus - plus > APART { Out::Low } else { now },
            Timer => {
                let threshold = at(v, self.node(CTRL)) - ground;
                // The trigger is stronger than the threshold, and reset is stronger than both.
                if at(v, self.node(RST)) - ground < 0.7 { Out::Low }
                    else if minus - ground < threshold / 2. { Out::High }
                    else if plus - ground > threshold { Out::Low }
                    else { now }
            }
            OpAmp => {
                let (wish, low, high) = (GAIN * (plus - minus), self.chip.low, supply - ground - self.chip.top);
                // If it cannot stay at one end nor at the other, its feedback holds it in between.
                // With feedback to the other input it stays at one of them.
                match now {
                    Out::Low if wish > low => if self.left[unit][1] { Out::Between { up: true } } else { Out::High },
                    Out::High if wish < high => if self.left[unit][0] { Out::Between { up: true } } else { Out::Low },
                    Out::Between { .. } if wish > high => Out::High,
                    Out::Between { .. } if wish < low => Out::Low,
                    Out::Between { up } => {
                        let amps = (ground + wish - out) / self.chip.ohms.0;
                        Out::Between { up: if up { amps > -2e-5 } else { amps > 2e-5 } }
                    }
                    _ => now,
                }
            }
        }
    }

    /// Amps out of an output.
    fn gives(&self, unit: usize, v: &[f64]) -> f64 {
        if !self.powered {
            return 0.;
        }
        let (ground, supply) = self.volts(v);
        let [minus, plus, out] = self.chip.units()[unit].map(|l| at(v, self.node(l)));
        match self.outs[unit] {
            Out::Low => (ground + self.chip.low - out) / self.chip.ohms.1,
            Out::High if self.chip.what == Comparator => 0.,
            Out::High => (supply - self.chip.top - out) / self.chip.ohms.0,
            Out::Between { .. } => (ground + GAIN * (plus - minus) - out) / self.chip.ohms.0,
        }
    }
}

/// All of these chips in a circuit.
#[derive(Clone, Debug, Default)]
pub struct Analog {
    chips: Vec<Placed>,
    /// A chip whose output never came to rest in the last solution.
    pub restless: Option<u32>,
}

impl Analog {
    pub fn is_empty(&self) -> bool {
        self.chips.is_empty()
    }

    /// Takes the chips of an edited circuit. Those that remain keep what they do.
    pub fn wire(&mut self, chips: Vec<(u32, Chip, Vec<usize>)>) {
        let old = std::mem::take(&mut self.chips);
        self.chips = chips.into_iter().map(|(part, chip, nodes)| {
            let mut c = Placed { part, chip, nodes, powered: false, outs: [Out::Low; 2], left: [[false; 2]; 2], amps: [0.; 2] };
            // Its feedback may be another now, so an amplifier finds its place again.
            if let Some(o) = old.iter().find(|c| c.part == part && c.chip == chip) {
                (c.powered, c.outs) = (o.powered, o.outs.map(|o| if matches!(o, Out::Between { .. }) { Out::Low } else { o }));
            }
            c
        }).collect();
        self.restless = None;
    }

    pub fn pieces(&self) -> Vec<Piece> {
        let mut all = Vec::new();
        for c in &self.chips {
            let (ground, supply) = c.chip.supply();
            let (ground, supply) = (c.node(ground), c.node(supply));
            all.push(Piece::Resistor(supply, ground, c.chip.idle));
            for (i, [a, b, out]) in c.chip.units().iter().enumerate() {
                let [a, b, out] = [*a, *b, *out].map(|l| c.node(l));
                all.extend([a, b].map(|n| Piece::Resistor(n, ground, OPEN)));
                all.push(match c.outs[i] {
                    _ if !c.powered => Piece::Resistor(out, ground, OPEN),
                    Out::Low => Piece::Supply(out, ground, c.chip.low, c.chip.ohms.1),
                    Out::High if c.chip.what == Comparator => Piece::Resistor(out, ground, OPEN),
                    Out::High => Piece::Supply(out, supply, -c.chip.top, c.chip.ohms.0),
                    Out::Between { up } => Piece::Amp(out, b, a, ground, if up { supply } else { ground }, GAIN, c.chip.ohms.0),
                });
            }
            if c.chip.what == Timer {
                all.push(Piece::Resistor(supply, c.node(CTRL), c.chip.chain));
                all.push(Piece::Resistor(c.node(CTRL), ground, 2. * c.chip.chain));
                all.push(if c.chip.chain < 1e4 { Piece::Resistor(c.node(RST), supply, 100_000.) } else { Piece::Resistor(c.node(RST), ground, OPEN) });
                let on = c.powered && c.outs[0] == Out::Low;
                all.push(Piece::Resistor(c.node(DIS), ground, if on { 10. } else { OPEN }));
            }
        }
        all
    }

    /// Another moment is to be solved.
    pub fn begin(&mut self) {
        self.chips.iter_mut().for_each(|c| c.left = [[false; 2]; 2]);
    }

    /// How often the circuit may be solved until all outputs agree with their inputs, and from
    /// when on only one of them changes at a time.
    pub fn patience(&self) -> (usize, usize) {
        let n = self.chips.iter().map(|c| c.chip.units().len()).sum::<usize>();
        if n == 0 { (0, 0) } else if self.restless.is_some() { (3, 8) } else { (3 * n + 1, 8 * n + 4) }
    }

    /// Reads the inputs from a solution. Returns a chip whose outputs change by that, after
    /// which the solution is not true any more. With `one`, no more than one of them changes.
    pub fn read(&mut self, v: &[f64], one: bool) -> Option<u32> {
        let mut changed = None;
        for c in &mut self.chips {
            let (ground, supply) = c.volts(v);
            let powered = supply - ground > c.chip.least.min(2.) * 0.8;
            if powered != c.powered {
                (c.powered, changed) = (powered, changed.or(Some(c.part)));
                if !powered {
                    c.outs = [Out::Low; 2];
                }
            }
            if !powered {
                continue;
            }
            for i in 0..c.chip.units().len() {
                let (now, next) = (c.outs[i], c.next(i, v));
                if now == next {
                    continue;
                }
                match now {
                    Out::Low => c.left[i][0] = true,
                    Out::High => c.left[i][1] = true,
                    Out::Between { .. } => {}
                }
                c.outs[i] = next;
                changed = changed.or(Some(c.part));
                if one {
                    return changed;
                }
            }
        }
        changed
    }

    /// Whether an output has jumped from one end to the other since `before`.
    pub fn jumped(&self, before: &Self) -> bool {
        self.chips.iter().zip(&before.chips).any(|(a, b)| a.outs.iter().zip(&b.outs).any(|o| matches!(o, (Out::Low, Out::High) | (Out::High, Out::Low))))
    }

    /// Adds the currents of a solution that lasts for `share` of a step.
    pub fn weigh(&mut self, v: &[f64], share: f64) {
        for c in &mut self.chips {
            for i in 0..c.chip.units().len() {
                c.amps[i] += c.gives(i, v) * share;
            }
        }
    }
    pub fn unload(&mut self) {
        self.chips.iter_mut().for_each(|c| c.amps = [0.; 2]);
    }

    /// Amps out of each output, and whether the first is high.
    pub fn load(&self, part: u32) -> ([f64; 2], bool) {
        self.chips.iter().find(|c| c.part == part).map_or(([0.; 2], false), |c| (c.amps, c.powered && c.outs[0] == Out::High))
    }

    /// Comparators' outputs that nothing pulls up.
    pub fn slack(&self, part: u32, v: &[f64], used: impl Fn(usize) -> bool) -> Vec<usize> {
        let Some(c) = self.chips.iter().find(|c| c.part == part && c.powered && c.chip.what == Comparator) else { return Vec::new() };
        let ground = c.volts(v).0;
        c.chip.units().iter().enumerate().filter(|(i, u)| c.outs[*i] == Out::High && used(u[2] - 1) && at(v, c.node(u[2])) - ground < 0.05).map(|(_, u)| u[2]).collect()
    }
}
