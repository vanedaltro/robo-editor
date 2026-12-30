//! A small nonlinear circuit solver (nodal analysis with Newton's method) and
//! the slower physics of motors on top of it.

use crate::analog::{Analog, Piece};
use crate::blocks::{self, Around, Ask, Blocks, Placed};
use crate::board::{Board, Led};
use crate::check::{Pads, pads};
use crate::circuit::{Circuit, Device, End, Kind, Nets, Part};
use crate::generator::{Generator, Wave, pieces};
use crate::engine::{Engine, Frame, PartState, Pin, Reading, Sensed};
use crate::mishap::Mishap;
use crate::motor::{self, Motor as Brushed};
use crate::lcd;
use crate::logic::Logic;
use crate::own::{self, Formula, Own, Shown, What};
use crate::power::{self, Feed, Sleep};
use crate::spice::live::Source;
use crate::stepper::{Motor, Rotor, coils};
use crate::world::place::Sense;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

const VT: f64 = 0.02585;
const GMIN: f64 = 1e-9;
const NONE: usize = usize::MAX;

struct System {
    n: usize,
    g: Vec<f64>,
    i: Vec<f64>,
}

impl System {
    fn new(n: usize) -> Self {
        Self { n, g: vec![0.; n * n], i: vec![0.; n] }
    }
    fn clear(&mut self) {
        self.g.fill(0.);
        self.i.fill(0.);
        for k in 0..self.n {
            self.g[k * self.n + k] = GMIN;
        }
    }
    fn at(&mut self, r: usize, c: usize, v: f64) {
        if r != NONE && c != NONE {
            self.g[r * self.n + c] += v;
        }
    }
    fn conductance(&mut self, a: usize, b: usize, g: f64) {
        self.at(a, a, g);
        self.at(b, b, g);
        self.at(a, b, -g);
        self.at(b, a, -g);
    }
    /// A fixed current leaving `a` and entering `b`.
    fn current(&mut self, a: usize, b: usize, i: f64) {
        if a != NONE {
            self.i[a] -= i;
        }
        if b != NONE {
            self.i[b] += i;
        }
    }
    /// A source of `v` volts from `minus` to `plus` behind a small resistance.
    fn supply(&mut self, plus: usize, minus: usize, v: f64, ohms: f64) {
        self.conductance(plus, minus, 1. / ohms);
        self.current(minus, plus, v / ohms);
    }
    /// Current `gm * (c - d)` from `a` to `b`.
    fn transfer(&mut self, a: usize, b: usize, c: usize, d: usize, gm: f64) {
        self.at(a, c, gm);
        self.at(a, d, -gm);
        self.at(b, c, -gm);
        self.at(b, d, gm);
    }
    /// The volts at each of these nodes for one ampere into it, with one elimination for all.
    fn answers(&mut self, nodes: &[usize]) -> Option<Vec<f64>> {
        let (n, m) = (self.n, nodes.len());
        // The right sides, a row for each row of the matrix.
        let mut right = vec![0.; n * m];
        nodes.iter().enumerate().for_each(|(k, node)| right[node * m + k] = 1.);
        for k in 0..n {
            let p = (k..n).max_by(|a, b| self.g[a * n + k].abs().total_cmp(&self.g[b * n + k].abs()))?;
            if self.g[p * n + k].abs() < 1e-18 {
                return None;
            }
            if p != k {
                (k..n).for_each(|c| self.g.swap(k * n + c, p * n + c));
                (0..m).for_each(|c| right.swap(k * m + c, p * m + c));
            }
            for r in k + 1..n {
                let f = self.g[r * n + k] / self.g[k * n + k];
                if f != 0. {
                    (k..n).for_each(|c| self.g[r * n + c] -= f * self.g[k * n + c]);
                    (0..m).for_each(|c| right[r * m + c] -= f * right[k * m + c]);
                }
            }
        }
        for k in (0..n).rev() {
            for c in 0..m {
                let s: f64 = (k + 1..n).map(|j| self.g[k * n + j] * right[j * m + c]).sum();
                right[k * m + c] = (right[k * m + c] - s) / self.g[k * n + k];
            }
        }
        Some(nodes.iter().enumerate().map(|(k, node)| right[node * m + k]).collect())
    }
    /// Gaussian elimination with partial pivoting. Leaves the answer in `i`.
    fn solve(&mut self) -> bool {
        let n = self.n;
        for k in 0..n {
            let p = (k..n).max_by(|a, b| self.g[a * n + k].abs().total_cmp(&self.g[b * n + k].abs())).unwrap();
            if self.g[p * n + k].abs() < 1e-18 {
                return false;
            }
            if p != k {
                for c in k..n {
                    self.g.swap(k * n + c, p * n + c);
                }
                self.i.swap(k, p);
            }
            // As slices, because this is where a simulation spends its time.
            let (above, below) = self.g.split_at_mut((k + 1) * n);
            let pivot = &above[k * n + k..];
            for (r, row) in below.chunks_exact_mut(n).enumerate() {
                let row = &mut row[k..];
                // Most entries are zero, and dividing is slow.
                if row[0] != 0. {
                    let f = row[0] / pivot[0];
                    row.iter_mut().zip(pivot).for_each(|(a, b)| *a -= f * b);
                    self.i[k + 1 + r] -= f * self.i[k];
                }
            }
        }
        for k in (0..n).rev() {
            let s: f64 = self.g[k * n + k + 1..(k + 1) * n].iter().zip(&self.i[k + 1..]).map(|(g, i)| g * i).sum();
            self.i[k] = (self.i[k] - s) / self.g[k * n + k];
        }
        true
    }
}

/// Solver elements, with node numbers. `NONE` is ground.
#[derive(Clone, Copy, Debug)]
enum El {
    Resistor(usize, usize, f64),
    /// plus, minus, volts, ohms
    Supply(usize, usize, f64, f64),
    /// anode, cathode, saturation current, emission coefficient
    Junction(usize, usize, f64, f64),
    /// collector, base, emitter, beta, +1 for NPN or -1 for PNP
    Bjt(usize, usize, usize, f64, f64),
    /// drain, gate, source, threshold, k, +1 for N or -1 for P
    Fet(usize, usize, usize, f64, f64, f64),
    /// out, supply, ground, [pwm, in1, in2, standby], logic supply. The other output swaps in1 and in2.
    Bridge(usize, usize, usize, [usize; 4], usize),
    /// in, ground, out, volts, dropout, most amps
    Regulator(usize, usize, usize, f64, f64, f64),
    /// out, plus, minus, ground, where its current comes from, gain, ohms
    Amp(usize, usize, usize, usize, usize, f64, f64),
}

/// Adds more ends to those of the pieces of a step.
fn join(ends: &mut Vec<f64>, more: Vec<f64>, dt: f64) {
    if more.is_empty() {
        return;
    }
    ends.extend(more.into_iter().filter(|t| *t > 1e-9 && *t < dt - 1e-9).chain([dt]));
    ends.sort_by(f64::total_cmp);
    ends.dedup_by(|a, b| *a - *b < 1e-9);
}

fn volt(v: &[f64], n: usize) -> f64 {
    if n == NONE { 0. } else { v[n] }
}

/// A light sensor below a fixed resistor: `out` is at this share of the supply.
fn divider(els: &mut Vec<El>, supply: usize, out: usize, gnd: usize, ohms: f64, share: f64) {
    els.push(El::Resistor(supply, out, ohms));
    els.push(El::Resistor(out, gnd, ohms * share / (1. - share)));
}

/// Keeps a junction's exponential from exploding between iterations.
fn limit(new: f64, old: f64, nvt: f64) -> f64 {
    if new > 10. * nvt && (new - old).abs() > 2. * nvt {
        if old > 0. { old + (new - old).signum() * nvt * (1. + (new - old).abs() / nvt).ln() } else { nvt * (new / nvt).ln() }
    } else {
        new
    }
}

/// Junction current and conductance.
fn junction(v: f64, is: f64, nvt: f64) -> (f64, f64) {
    let e = (v / nvt).min(80.).exp();
    (is * (e - 1.), (is * e / nvt).max(1e-12))
}

/// Square-law channel for vds >= 0: current, gm, gds.
fn channel(vgs: f64, vds: f64, vth: f64, k: f64) -> (f64, f64, f64) {
    let ov = vgs - vth;
    if ov <= 0. {
        (0., 0., 1e-9)
    } else if vds < ov {
        (k * (ov * vds - vds * vds / 2.), k * vds, k * (ov - vds) + 1e-9)
    } else {
        (k * ov * ov / 2., k * ov, 1e-6)
    }
}

/// Whether the high-side and low-side switches of one half bridge conduct.
fn half_bridge(v: &[f64], c: [usize; 4], logic: usize, gnd: usize) -> (bool, bool) {
    let on = |n: usize| n != NONE && volt(v, n) - volt(v, gnd) > 1.5;
    if !on(logic) || !on(c[3]) {
        return (false, false);
    }
    let (pwm, a, b) = (on(c[0]), on(c[1]), on(c[2]));
    match (a, b) {
        (false, false) => (false, false),
        (true, false) if pwm => (true, false),
        _ => (false, true),
    }
}

/// What a linear regulator's output is short of, in volts, and whether its input holds it back.
fn shortfall(v: &[f64], [input, gnd, out]: [usize; 3], volts: f64, drop: f64) -> (f64, bool) {
    let (full, starved) = (volts - (volt(v, out) - volt(v, gnd)), volt(v, input) - drop - volt(v, out));
    if starved < full { (starved, true) } else { (full, false) }
}

/// The level the sketch puts on a pin, if it drives it.
fn level(pin: Pin) -> Option<bool> {
    match pin {
        Pin::Drive { duty, .. } => Some(duty >= 0.5),
        Pin::Volts(v) => Some(v > 1.65),
        Pin::Input | Pin::PullUp | Pin::PullDown => None,
    }
}

/// Ohms behind a regulator's output.
const REGULATOR_OHMS: f64 = 0.05;
/// Of a relay's contacts.
const CONTACT_OHMS: f64 = 0.05;

/// Channel current from drain to source of an N (+1) or P (-1) device.
fn fet_amps(vgs: f64, vds: f64, vth: f64, k: f64, sign: f64) -> f64 {
    let (gs, ds) = (sign * vgs, sign * vds);
    if ds >= 0. { channel(gs, ds, vth, k).0 } else { -channel(gs - ds, -ds, vth, k).0 }
}

/// Current into the collectors tied to node `c`. A Darlington has two.
fn collector_amps(els: &[El], v: &[f64], c: usize) -> f64 {
    els.iter()
        .filter_map(|el| match *el {
            El::Bjt(n, b, e, _, s) if n == c => {
                let ie = junction(s * (volt(v, b) - volt(v, e)), 1e-14, VT).0;
                let ic = junction(s * (volt(v, b) - volt(v, c)), 1e-14, VT).0;
                Some(ie - ic * 1.5)
            }
            _ => None,
        })
        .sum()
}

/// Which way a motor turns on a driver with these outputs, if each of its coils is on one pair.
pub(crate) fn coil_order(out: [usize; 4], ends: [usize; 4]) -> Option<f64> {
    let on = |a: usize, b: usize| match (out[..2] == [a, b], out[..2] == [b, a], out[2..] == [a, b], out[2..] == [b, a]) {
        (true, ..) => Some((0, 1.)),
        (_, true, ..) => Some((0, -1.)),
        (_, _, true, _) => Some((1, 1.)),
        (.., true) => Some((1, -1.)),
        _ => None,
    };
    let ((a, x), (b, y)) = (on(ends[0], ends[1])?, on(ends[2], ends[3])?);
    (a != b && ends[0] != ends[1] && ends[2] != ends[3]).then(|| if a == 0 { x * y } else { -x * y })
}

/// The ohms that each of these nodes has to ground, all else included, for small changes around
/// these voltages. None if the circuit cannot be solved.
fn slopes(els: &[El], n: usize, v: &[f64], nodes: &[usize]) -> Option<Vec<f64>> {
    let mut sys = System::new(n);
    let mut mem = vec![[0.; 2]; els.len()];
    for _ in 0..60 {
        if !stamp(&mut sys, els, v, &mut mem) {
            break;
        }
    }
    sys.answers(nodes)
}

struct Solution {
    v: Vec<f64>,
    settled: bool,
}

/// Whether one round finds the answer.
fn linear(els: &[El]) -> bool {
    els.iter().all(|e| matches!(e, El::Resistor(..) | El::Supply(..) | El::Amp(..)))
}

/// Writes the circuit into the system as it is around these voltages. `mem` has the junction and
/// gate voltages of the last round. Returns whether a device was held back.
fn stamp(sys: &mut System, els: &[El], v: &[f64], mem: &mut [[f64; 2]]) -> bool {
    sys.clear();
    // While a device is held back, small voltage changes do not mean the end.
    let mut held = false;
    let mut hold = |wanted: f64, used: f64| held |= (wanted - used).abs() > 1e-4;
    for (el, mem) in els.iter().zip(mem) {
        match *el {
            El::Resistor(a, b, r) => sys.conductance(a, b, 1. / r),
            El::Supply(p, m, volts, r) => sys.supply(p, m, volts, r),
            El::Junction(a, k, is, ne) => {
                let wanted = volt(v, a) - volt(v, k);
                let vd = limit(wanted, mem[0], ne * VT);
                hold(wanted, vd);
                mem[0] = vd;
                let (i, g) = junction(vd, is, ne * VT);
                sys.conductance(a, k, g);
                sys.current(a, k, i - g * vd);
            }
            El::Bjt(c, b, e, beta, s) => {
                let is = 1e-14;
                let (wbe, wbc) = (s * (volt(v, b) - volt(v, e)), s * (volt(v, b) - volt(v, c)));
                let (be, bc) = (limit(wbe, mem[0], VT), limit(wbc, mem[1], VT));
                hold(wbe, be);
                hold(wbc, bc);
                *mem = [be, bc];
                let (ie, ge) = junction(be, is, VT);
                let (ic, gc) = junction(bc, is, VT);
                // Base current through the two junctions, reverse beta 2.
                for (n, vj, i, g, div) in [(e, be, ie, ge, beta), (c, bc, ic, gc, 2.)] {
                    sys.conductance(b, n, g / div);
                    sys.current(b, n, s * (i - g * vj) / div);
                }
                sys.transfer(c, e, b, e, ge);
                sys.transfer(c, e, b, c, -gc);
                sys.current(c, e, s * ((ie - ic) - ge * be + gc * bc));
            }
            El::Fet(d, g, src, vth, k, s) => {
                // The channel conducts both ways; the lower end acts as the source.
                let (d, src) = if s * (volt(v, d) - volt(v, src)) < 0. { (src, d) } else { (d, src) };
                let wanted = s * (volt(v, g) - volt(v, src));
                let gs = mem[0] + (wanted - mem[0]).clamp(-1.5, 1.5);
                hold(wanted, gs);
                let ds = s * (volt(v, d) - volt(v, src));
                mem[0] = gs;
                let (i, gm, gds) = channel(gs, ds, vth, k);
                sys.conductance(d, src, gds);
                sys.transfer(d, src, g, src, gm);
                sys.current(d, src, s * (i - gm * gs - gds * ds));
            }
            El::Regulator(input, gnd, out, volts, drop, most) => {
                let (wanted, starved) = shortfall(v, [input, gnd, out], volts, drop);
                // Between off and full current is a narrow range. Going half way to its other
                // end lands inside it, and from there the next round is exact.
                let full = most * REGULATOR_OHMS;
                let inside = (0. ..full).contains(&wanted);
                let wanted = wanted.clamp(-0.1 * full, 1.1 * full);
                let used = if inside { wanted } else { (mem[0] + wanted) / 2. };
                hold(wanted, used);
                mem[0] = used;
                let i = used / REGULATOR_OHMS;
                let (i, g) = if i <= 0. { (0., 1e-9) } else if i >= most { (most, 1e-6) } else { (i, 1. / REGULATOR_OHMS) };
                if starved {
                    sys.conductance(input, out, g);
                    sys.current(input, out, i - g * (used + drop));
                } else {
                    sys.transfer(input, out, gnd, out, g);
                    sys.current(input, out, i - g * (used - volts));
                }
            }
            El::Amp(out, plus, minus, gnd, from, gain, ohms) => {
                sys.transfer(from, out, gnd, out, 1. / ohms);
                sys.transfer(from, out, plus, minus, gain / ohms);
            }
            El::Bridge(out, vm, gnd, inputs, logic) => {
                let (high, low) = half_bridge(v, inputs, logic, gnd);
                sys.conductance(out, vm, if high { 4. } else { 1e-7 });
                sys.conductance(out, gnd, if low { 4. } else { 1e-7 });
            }
        }
    }
    held
}

fn newton(els: &[El], n: usize, guess: &[f64]) -> Solution {
    let linear = linear(els);
    let mut sys = System::new(n);
    let mut v = guess.to_vec();
    v.resize(n, 0.);
    // Remembered junction or gate voltages, up to two per element.
    let mut mem: Vec<[f64; 2]> = vec![[0.; 2]; els.len()];
    for round in 0..150 {
        let held = stamp(&mut sys, els, &v, &mut mem);
        if !sys.solve() {
            return Solution { v, settled: false };
        }
        let change = sys.i.iter().zip(&v).map(|(a, b)| (a - b).abs()).fold(0., f64::max);
        v.copy_from_slice(&sys.i);
        if linear || change < 1e-5 && !held && round > 2 {
            return Solution { v, settled: true };
        }
    }
    Solution { v, settled: false }
}

impl Engine for World {
    fn set_mishaps(&mut self, list: &[Mishap]) {
        self.weak = list.iter().filter_map(|m| if let Mishap::Weak(id, charge) = m { Some((*id, *charge)) } else { None }).collect();
        self.stuck = list.iter().filter_map(|m| if let Mishap::Stuck(id) = m { Some(*id) } else { None }).collect();
    }
    fn set_circuit(&mut self, circuit: Circuit) {
        World::set_circuit(self, circuit);
    }
    fn set_pressed(&mut self, buttons: std::collections::HashSet<u32>) {
        self.pressed = buttons;
    }
    fn step(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed) {
        World::step(self, pins, dt)
    }
    fn pace(&self) -> std::time::Duration {
        if self.blocks.is_empty() { crate::sim::TICK } else { crate::spice::pace::PACE }
    }
    fn listens(&self) -> crate::board::PinSet {
        self.reaching | self.steppers.iter().flat_map(|s| s.pins()).chain(self.texts.iter().flat_map(|t| t.pins.into_iter().flatten().filter(|g| *g < crate::board::PINS)))
            .fold(self.logic.listens(), |m, g| m | 1 << g)
    }
    fn follow(&mut self, changes: &[(f64, u8, Pin)], dt: f64) {
        World::follow(self, changes, dt);
    }
    fn set_shafts(&mut self, speeds: &[(u32, f64)]) {
        self.shafts = speeds.iter().map(|(id, w)| (*id, w * 60. / std::f64::consts::TAU)).collect();
    }
    fn set_senses(&mut self, senses: &HashMap<u32, Sense>) {
        self.senses.clone_from(senses);
        self.notice();
    }
    fn set_registers(&mut self, parts: Vec<(u32, Vec<f64>)>) {
        self.registers = parts.into_iter().collect();
    }
    fn hold_low(&mut self, parts: Vec<u32>) {
        self.low = parts;
    }
    fn set_sleep(&mut self, sleep: Sleep) {
        self.sleep = sleep;
    }
    fn rest(&mut self, seconds: f64) -> bool {
        if self.states.values().any(|s| s.rpm.abs() > 0.5) || self.circuit.parts.iter().any(|p| p.kind == Kind::Generator) || !self.blocks.is_empty() {
            return false;
        }
        if self.coils.values().any(|a| a.abs() > 1e-6) || !self.analog.is_empty() && self.circuit.parts.iter().any(|p| p.kind == Kind::Capacitor) {
            return false;
        }
        for (id, (used, time)) in &mut self.used {
            *used += self.states.get(id).map_or(0., |s| s.amps as f64) * seconds;
            *time += seconds;
        }
        self.time += seconds;
        true
    }
    fn light(&mut self, gpio: u8, data: &[u8]) -> bool {
        World::light(self, gpio, data)
    }
    fn set_probes(&mut self, ends: &[End]) {
        self.probes = ends.to_vec();
        (self.fine, self.traced) = (None, None);
    }
    fn trace(&mut self, pins: &BTreeMap<u8, Pin>, changes: &[(f64, u8, Pin)], dt: f64) -> Vec<Reading> {
        World::trace(self, pins, changes, dt)
    }
}

fn of_strips(c: &Circuit) -> impl Iterator<Item = &Part> {
    c.parts.iter().filter(|p| p.kind == Kind::LedStrip)
}

/// Seconds after which opposite coils are a mistake.
const OPPOSED: f64 = 5e-4;

/// What turns a stepper motor.
#[derive(Clone, Debug, PartialEq)]
enum Driven {
    /// A driver that is told each step, and its direction.
    Steps { driver: u32, step: Option<u8>, dir: Option<u8> },
    /// Four switches on pins.
    Coils([Option<u8>; 4]),
}

/// A stepper motor with its driver.
struct Stepping {
    motor: u32,
    kind: &'static Motor,
    driven: Driven,
    /// -1 if its coils are connected so that it turns the other way.
    sign: f64,
    rotor: Rotor,
    /// Seconds for which opposite coils have pulled against each other.
    against: f64,
}

impl Stepping {
    fn pins(&self) -> impl Iterator<Item = u8> {
        let all = match self.driven {
            Driven::Steps { step, dir, .. } => [step, dir, None, None],
            Driven::Coils(pins) => pins,
        };
        all.into_iter().flatten().filter(|g| *g < crate::board::PINS)
    }
}

/// What a driver's settings are, from the voltages at its pins.
#[derive(Clone, Copy, Debug, Default)]
struct Driver {
    awake: bool,
    /// Full steps for each pulse.
    size: f64,
    volts: f64,
}

/// A circuit prepared for repeated solving, with its moving parts.
pub struct World {
    circuit: Circuit,
    board: &'static Board,
    nets: Nets,
    pads: Pads,
    /// Nets with more than one leg on them.
    shared: std::collections::HashSet<usize>,
    /// Net number to solver node.
    node: Vec<usize>,
    nodes: usize,
    guess: Vec<f64>,
    states: HashMap<u32, PartState>,
    /// Amps in each coil, from its first leg to its second.
    coils: HashMap<u32, f64>,
    /// While a period of PWM is solved: the most amps in each coil and volts across it.
    peaks: HashMap<u32, (f64, f64)>,
    lap: Lap,
    /// Volts of each capacitor: the part, and which of its own elements it is.
    capacitors: HashMap<(u32, usize), f64>,
    /// Winding current at this point of the PWM period.
    windings: HashMap<u32, f64>,
    /// While the scope follows single moments.
    tracing: bool,
    /// Fractional encoder counts, LED overload time and ESC arming time.
    fraction: HashMap<u32, f64>,
    /// Nodes of each resistor, and phase nodes of each ESC.
    resistors: Vec<(usize, usize)>,
    escs: Vec<(u32, [usize; 3])>,
    has_motor: bool,
    steppers: Vec<Stepping>,
    drivers: HashMap<u32, Driver>,
    /// The colours that each LED strip has taken.
    strips: HashMap<u32, Vec<u32>>,
    /// Parts whose interrupt output holds its line low.
    low: Vec<u32>,
    /// Text displays that are wired to pins.
    texts: Vec<lcd::Wired>,
    /// Pins that steppers listen to, as far as they have been followed.
    heard: HashMap<u8, bool>,
    pressed: std::collections::HashSet<u32>,
    /// Motors that a world turns, in rpm, and what sensors notice there.
    shafts: HashMap<u32, f64>,
    senses: HashMap<u32, Sense>,
    /// How each brushed motor is built.
    motors: HashMap<u32, Brushed>,
    /// Whether the last solution had no semiconductors in it.
    linear: bool,
    /// Batteries with the charge they have left, and motors that something holds.
    weak: HashMap<u32, f64>,
    stuck: std::collections::HashSet<u32>,
    probes: Vec<End>,
    /// Capacitor volts and winding amps as `trace` left them. It follows every
    /// edge, so between them its values swing around those of `step`.
    #[allow(clippy::type_complexity)]
    fine: Option<(HashMap<(u32, usize), f64>, HashMap<u32, f64>, HashMap<u32, f64>)>,
    logic: Logic,
    analog: Analog,
    blocks: Blocks,
    /// The pins as the sketch told last, for the blocks, and those that reach one.
    told: BTreeMap<u8, Pin>,
    reaching: crate::board::PinSet,
    /// As `trace` left them.
    traced_analog: Option<Analog>,
    stride: Stride,
    /// What the probes saw in the last step, if it was solved in small ones.
    recorded: Option<Vec<Reading>>,
    /// The chips before the last edges that they followed, and as `trace` left them.
    earlier: Option<Logic>,
    traced: Option<Logic>,
    /// Parts from files: their first inner node, and what they show.
    inner: HashMap<u32, usize>,
    shown: HashMap<u32, Arc<Shown>>,
    registers: HashMap<u32, Vec<f64>>,
    /// Where each signal generator is in its period, and how many seconds from there
    /// the circuit is solved for.
    phases: HashMap<u32, f64>,
    offset: f64,
    /// Seconds by which `trace` is behind.
    behind: f64,
    /// Volts and level that the pins ended with, while there is a generator.
    ended: BTreeMap<u8, (f64, bool)>,
    /// Seconds since the start.
    time: f64,
    /// Seconds for which some gates have kept changing.
    ringing: f64,
    sleep: Sleep,
    feed: Feed,
    /// Volts at the pin that feeds the board, and amps that the 3.3 V side gives to the circuit,
    /// both as they were last.
    fed: f64,
    given: f64,
    /// Ampere-seconds that each battery has given, and in how many seconds.
    used: HashMap<u32, (f64, f64)>,
}

/// How a circuit with op-amps, comparators or timers is followed through a step.
#[derive(Clone, Debug, Default)]
struct Stride {
    /// While such small steps are made. Capacitors then remember their current as well.
    fine: bool,
    /// While periods of PWM are followed. Solutions are then for the middle of each piece, so
    /// that a current that ripples loses no energy by the way it is calculated.
    middle: bool,
    /// Seconds of the next step, as far as is known.
    next: f64,
    /// An output jumps within so many seconds from here.
    due: Option<f64>,
    /// Seconds since the last jump.
    since: f64,
    /// How often the circuit may still be solved in this step.
    left: usize,
    /// Volts across what is a coil in each coil, for the same purpose. Only without semiconductors.
    volts: HashMap<u32, f64>,
    /// Amps into each capacitor. Without one, its next step only looks at the end.
    amps: HashMap<u32, f64>,
}

/// Something that goes on from one period of PWM into the next.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Store {
    Coil(u32),
    Capacitor(u32),
    Winding(u32),
}

/// How the end of a period depends on its start, kept because it changes slowly.
#[derive(Clone, Debug, Default)]
struct Lap {
    stores: Vec<Store>,
    slopes: Vec<f64>,
}

/// The weight of the end of a small step against its start. A half would be most exact, and
/// a little more keeps very fast capacitors from swinging.
const END: f64 = 0.52;
/// Solutions for one step of the simulation, and seconds of the smallest part of it.
const SOLUTIONS: usize = 1500;
const SMALLEST: f64 = 2e-7;

/// How much of a winding's first current is in its average over `h` seconds, and how much is left at the end.
fn lag(m: &Brushed, h: f64) -> (f64, f64) {
    let x = (m.ohms * h / m.henry).max(1e-6);
    (-(-x).exp_m1() / x, (-x).exp())
}

impl World {
    pub fn new(circuit: Circuit, board: &'static Board) -> Self {
        let mut w = Self {
            nets: Nets::default(),
            pads: Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None, vin: None },
            shared: Default::default(),
            node: Vec::new(),
            nodes: 0,
            guess: Vec::new(),
            states: HashMap::new(),
            coils: HashMap::new(),
            peaks: HashMap::new(),
            lap: Lap::default(),
            capacitors: HashMap::new(),
            windings: HashMap::new(),
            tracing: false,
            fraction: HashMap::new(),
            resistors: Vec::new(),
            escs: Vec::new(),
            has_motor: false,
            steppers: Vec::new(),
            drivers: HashMap::new(),
            strips: HashMap::new(),
            low: Vec::new(),
            texts: Vec::new(),
            heard: HashMap::new(),
            pressed: Default::default(),
            shafts: HashMap::new(),
            senses: HashMap::new(),
            motors: HashMap::new(),
            linear: false,
            weak: HashMap::new(),
            stuck: Default::default(),
            probes: Vec::new(),
            fine: None,
            logic: Logic::default(),
            analog: Analog::default(),
            blocks: Blocks::default(),
            told: BTreeMap::new(),
            reaching: 0,
            traced_analog: None,
            stride: Stride::default(),
            recorded: None,
            earlier: None,
            traced: None,
            inner: HashMap::new(),
            shown: HashMap::new(),
            registers: HashMap::new(),
            phases: HashMap::new(),
            offset: 0.,
            behind: 0.,
            ended: BTreeMap::new(),
            time: 0.,
            ringing: 0.,
            sleep: Sleep::Awake,
            feed: Feed::Usb,
            fed: 5.,
            given: 0.,
            used: HashMap::new(),
            circuit: Circuit::default(),
            board,
        };
        w.set_circuit(circuit);
        w
    }

    /// Takes edits while running. Parts that remain keep their motion.
    /// Turns the dials of sensors to what they notice in a world.
    fn notice(&mut self) {
        for (id, sense) in &self.senses {
            if let (Sense::Dials(dials), Some(p)) = (sense, self.circuit.part_mut(*id)) {
                dials.iter().for_each(|(ix, to)| p.set_dial(*ix, *to));
            }
        }
    }

    fn darkness(&self, p: &Part) -> [f64; 8] {
        match self.senses.get(&p.id) {
            Some(Sense::Dark(dark)) => *dark,
            _ => p.darkness(),
        }
    }

    pub fn set_circuit(&mut self, circuit: Circuit) {
        self.nets = circuit.nets(self.board);
        self.pads = pads(&circuit, &self.nets, self.board);
        self.node = vec![NONE; self.nets.count];
        self.nodes = 0;
        let mut once = std::collections::HashSet::new();
        self.shared = circuit.parts.iter().filter(|p| p.kind.columns().is_none())
            .flat_map(|p| (0..p.terminal_count(self.board)).map(|t| self.nets.of(p.id, t)).collect::<Vec<_>>()).filter(|n| !once.insert(*n)).collect();
        for p in circuit.parts.iter().filter(|p| p.kind.columns().is_none()) {
            for t in 0..p.terminal_count(self.board) {
                let net = self.nets.of(p.id, t);
                if Some(net) != self.pads.gnd && self.node[net] == NONE {
                    self.node[net] = self.nodes;
                    self.nodes += 1;
                }
            }
        }
        self.inner.clear();
        for p in &circuit.parts {
            if let Kind::Own(own) = p.kind {
                self.inner.insert(p.id, self.nodes);
                self.nodes += own.inner;
            }
        }
        let feed = power::feed(&circuit, &self.nets, &self.pads, self.board);
        if std::mem::replace(&mut self.feed, feed) != feed {
            self.fed = match feed { Feed::V3 => 3.3, Feed::Vin => 9., _ => 5. };
        }
        self.used.retain(|id, _| circuit.part(*id).is_some());
        self.coils.retain(|id, _| circuit.part(*id).is_some());
        circuit.parts.iter().filter(|p| p.kind == Kind::Coil).for_each(|p| { self.coils.entry(p.id).or_insert(0.); });
        self.lap = Lap::default();
        self.guess = Vec::new();
        self.states.retain(|id, _| circuit.part(*id).is_some());
        self.shown.retain(|id, _| circuit.part(*id).is_some());
        self.circuit = circuit;
        self.notice();
        let of = |kind| self.circuit.parts.iter().filter(move |p| p.kind == kind);
        self.motors = self.circuit.parts.iter().filter(|p| motor::is_dc(p.kind)).map(|p| (p.id, Brushed::of(p))).collect();
        self.has_motor = of(Kind::DcMotor).chain(of(Kind::EncoderMotor)).next().is_some();
        self.resistors = of(Kind::Resistor).map(|p| (self.n(p, "1"), self.n(p, "2"))).collect();
        self.escs = of(Kind::Esc).map(|p| (p.id, [self.n(p, "U"), self.n(p, "V"), self.n(p, "W")])).collect();
        self.wire_steppers();
        let strips: Vec<_> = of_strips(&self.circuit).map(|p| (p.id, p.value.round().clamp(1., 1000.) as usize)).collect();
        self.strips.retain(|id, _| strips.iter().any(|s| s.0 == *id));
        strips.into_iter().for_each(|(id, n)| self.strips.entry(id).or_default().resize(n, 0));
        let chips = self.circuit.parts.iter().filter_map(|p| match p.device() {
            Device::Logic(chip) => Some((p.id, chip, (0..p.terminal_count(self.board)).map(|t| self.node[self.nets.of(p.id, t)]).collect())),
            _ => None,
        }).collect();
        self.logic.wire(chips, self.pads.gpio.iter().map(|(g, n)| (*g, self.node[*n])).collect(), self.nodes);
        (self.earlier, self.traced) = (None, None);
        let chips = self.circuit.parts.iter().filter_map(|p| match p.device() {
            Device::Analog(chip) => Some((p.id, chip, (0..p.terminal_count(self.board)).map(|t| self.node[self.nets.of(p.id, t)]).collect())),
            _ => None,
        }).collect();
        self.analog.wire(chips);
        (self.traced_analog, self.recorded, self.stride) = (None, None, Stride::default());
        self.wire_texts();
        self.wire_blocks();
    }

    fn wire_texts(&mut self) {
        let mut old = std::mem::take(&mut self.texts);
        let all = self.circuit.parts.iter().filter(|p| p.kind == Kind::Lcd).map(|p| {
            let kept = old.iter().position(|t| t.part == p.id).map(|i| old.swap_remove(i));
            let mut t = kept.unwrap_or_else(|| lcd::Wired::new(p.id));
            t.pins = lcd::SIGNALS.map(|leg| self.driver_of(self.n(p, leg)));
            t
        });
        self.texts = all.collect();
    }

    fn wire_steppers(&mut self) {
        let mut all: Vec<Stepping> = Vec::new();
        for p in &self.circuit.parts {
            let pin = |name: &str| self.source(self.leg(p, name), 3);
            let (kind, driven, sign) = match p.kind {
                Kind::GearedStepper => (&Motor::GEARED, Driven::Coils(["IN1", "IN2", "IN3", "IN4"].map(pin)), 1.),
                Kind::Stepper => {
                    let ends = ["A+", "A-", "B+", "B-"].map(|n| self.leg(p, n));
                    let found = self.circuit.parts.iter().filter(|d| d.kind == Kind::StepperDriver)
                        .find_map(|d| Some((d, coil_order(["1A", "1B", "2A", "2B"].map(|n| self.leg(d, n)), ends)?)));
                    let Some((d, sign)) = found else { continue };
                    let pin = |name: &str| self.source(self.leg(d, name), 3);
                    (&Motor::NEMA17, Driven::Steps { driver: d.id, step: pin("STEP"), dir: pin("DIR") }, sign)
                }
                _ => continue,
            };
            let (rotor, against) = self.steppers.iter().find(|s| s.motor == p.id).map(|s| (s.rotor, s.against)).unwrap_or_default();
            all.push(Stepping { motor: p.id, kind, driven, sign, rotor, against });
        }
        self.steppers = all;
        self.heard.retain(|g, _| self.steppers.iter().any(|s| s.pins().any(|p| p == *g)));
        self.drivers.retain(|id, _| self.circuit.part(*id).is_some());
    }

    /// Finds the blocks, and the pins from which something can reach them.
    fn wire_blocks(&mut self) {
        let blocks = self.circuit.parts.iter().filter_map(|p| {
            let Kind::Own(own) = p.kind else { return None };
            Placed::new(p, own, (0..own.legs()).map(|t| self.node[self.nets.of(p.id, t)]).collect())
        }).collect();
        self.blocks.wire(blocks);
        self.reaching = 0;
        if self.blocks.is_empty() {
            self.told.clear();
            return;
        }
        // Whatever is joined by a part may carry a signal, but not a supply of the board.
        let rails: Vec<usize> = [self.pads.v3, self.pads.v5, self.pads.vin].into_iter().flatten().map(|n| self.node[n]).collect();
        let groups = self.circuit.parts.iter().filter(|p| p.kind != Kind::Board && p.kind.columns().is_none() && !matches!(p.kind, Kind::Own(o) if o.verilog.is_some()));
        let groups: Vec<Vec<usize>> = groups.map(|p| {
            (0..p.terminal_count(self.board)).map(|t| self.node[self.nets.of(p.id, t)]).filter(|n| *n != NONE && !rails.contains(n)).collect()
        }).collect();
        let mut reached: std::collections::HashSet<usize> = self.blocks.nodes().collect();
        loop {
            let before = reached.len();
            for g in &groups {
                if g.iter().any(|n| reached.contains(n)) {
                    reached.extend(g);
                }
            }
            if reached.len() == before {
                break;
            }
        }
        self.reaching = self.pads.gpio.iter().filter(|(g, n)| **g < crate::board::PINS && reached.contains(&self.node[**n])).fold(0, |m, (g, _)| m | 1 << g);
    }

    /// What the breadboard does to each net of the blocks: the volts without them, and the ohms
    /// behind that, as far as small changes go.
    fn around_blocks(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> Vec<Around> {
        let coils = self.blocks.has_coils();
        self.blocks.ask(coils.then_some(Ask::Nothing));
        let guess = self.guess.clone();
        let (els, s) = self.solve(pins, dt, None, 0.5, &guess);
        let ways: Vec<(usize, f64, Option<f64>)> = self.blocks.drives().collect();
        let nodes: Vec<usize> = ways.iter().map(|w| w.0).collect();
        let slopes = slopes(&els, self.nodes, &s.v, &nodes).unwrap_or_else(|| vec![blocks::OPEN; nodes.len()]);
        let mut around: Vec<Around> = ways.into_iter().zip(slopes).zip(self.blocks.coiled()).map(|(((node, volts, own), slope), coil)| {
            let v = volt(&s.v, node);
            let amps = own.map_or(0., |r| (volts - v) / r);
            // Without what the blocks themselves have there.
            let around = 1. / slope - own.map_or(0., |r| 1. / r);
            let ohms = if around > 1. / blocks::OPEN { (1. / around).max(if coil { 0.02 } else { 1. }) } else { blocks::OPEN };
            // Ohmic has to stop where this changes, so small differences do not count.
            let ohms = 10f64.powf((ohms.log10() * 50.).round() / 50.);
            Around { source: Source { volts: (v - ohms * amps).clamp(-1000., 1000.), siemens: 1. / ohms }, ..Around::default() }
        }).collect();
        if coils {
            let [into, out] = [Ask::In, Ask::Out].map(|ask| {
                self.blocks.ask(Some(ask));
                let v = self.solve(pins, dt, None, 0.5, &s.v[..guess.len().min(s.v.len())]).1.v;
                nodes.iter().map(|n| volt(&v, *n)).collect::<Vec<f64>>()
            });
            self.blocks.limits(&mut around, &into, &out);
            self.blocks.ask(None);
        }
        around
    }

    /// Lets the blocks go on while the sketch does this.
    fn run_blocks(&mut self, changes: &[(f64, u8, Pin)], dt: f64) {
        // A solution that is there tells which of them have power.
        if self.blocks.is_empty() || self.guess.is_empty() {
            changes.iter().for_each(|c| { self.told.insert(c.1, c.2); });
            return;
        }
        let (logic, analog, aim) = (self.logic.clone(), self.analog.clone(), self.blocks.aimed());
        let from = self.offset;
        if self.blocks.waits() {
            let circuit = &self.circuit;
            self.blocks.notice(|id, dial| circuit.part(id).and_then(|p| p.dials().get(dial).copied()).map_or(0., |d| d.1));
            let now = self.around_blocks(&self.told.clone(), dt);
            self.blocks.start(now);
        }
        let steady = self.waves(0.).is_empty();
        let mut times = if steady { Vec::new() } else { pieces(&self.waves(0.), dt, 200) };
        times.extend(changes.iter().map(|c| c.0));
        times.push(0.);
        times.sort_by(f64::total_cmp);
        times.dedup_by(|a, b| *a - *b < 1e-9);
        let mut known: Vec<(BTreeMap<u8, Pin>, Vec<(crate::logic::Register, u32)>, Vec<Around>)> = Vec::new();
        let (mut out, mut next) = (Vec::new(), 0);
        for at in times {
            while let Some((_, gpio, pin)) = changes.get(next).filter(|c| c.0 <= at + 1e-9) {
                self.told.insert(*gpio, *pin);
                self.logic.hear(*gpio, level(*pin));
                next += 1;
            }
            self.offset = at;
            let (pins, state) = (self.told.clone(), self.logic.state());
            // Few combinations of levels come back again and again.
            let found = known.iter().find(|k| steady && k.0 == pins && k.1 == state).map(|k| k.2.clone());
            let now = found.unwrap_or_else(|| {
                let now = self.around_blocks(&pins, dt);
                known.truncate(63);
                known.push((pins, state, now.clone()));
                now
            });
            out.push((at, now));
        }
        self.offset = from;
        (self.logic, self.analog) = (logic, analog);
        self.blocks.aim_back(aim);
        let states = &self.states;
        self.blocks.turn(|id| states.get(&id).map_or(0., |s| s.rpm as f64) * std::f64::consts::TAU / 60.);
        let circuit = &self.circuit;
        self.blocks.notice(|id, dial| circuit.part(id).and_then(|p| p.dials().get(dial).copied()).map_or(0., |d| d.1));
        self.blocks.advance(out, dt);
    }

    /// See [`Engine::follow`].
    fn follow(&mut self, changes: &[(f64, u8, Pin)], dt: f64) {
        if !self.blocks.is_empty() {
            let late = self.blocks.pace.heard(dt);
            let ours: Vec<_> = changes.iter().filter(|c| c.1 < crate::board::PINS && self.reaching >> c.1 & 1 == 1).map(|c| ((c.0 - late).max(0.), c.1, c.2)).collect();
            if dt - late > 1e-7 || !ours.is_empty() {
                self.run_blocks(&ours, (dt - late).max(1e-6));
            }
        }
        // A program that was held for long has nothing to catch up with.
        let dt = dt.min(0.5);
        let mut now = 0.;
        self.earlier = (!self.logic.is_empty() && !self.probes.is_empty()).then(|| self.logic.clone());
        for (at, gpio, pin) in changes.iter().map(|c| (c.0.min(dt), c.1, c.2)).chain([(dt, u8::MAX, Pin::Input)]) {
            for s in &mut self.steppers {
                let volts = match &s.driven {
                    Driven::Steps { driver, .. } => {
                        let d = self.drivers.get(driver).copied().unwrap_or_default();
                        s.rotor.strength = if d.awake { 1. } else { 0. };
                        d.volts
                    }
                    Driven::Coils(pins) => {
                        let volts = self.states.get(&s.motor).map_or(0., |s| s.volts as f64);
                        let on = pins.map(|g| g.is_some_and(|g| self.heard.get(&g) == Some(&true)));
                        let opposed = on[0] && on[2] || on[1] && on[3];
                        let passed = (at - now).max(0.);
                        // Once clear, it is remembered through the steps in between.
                        s.against = if opposed { (s.against + passed).min(0.5) } else if s.against > OPPOSED { s.against - passed / 2. } else { 0. };
                        let (to, strength) = coils(on).filter(|_| volts > 4.).unwrap_or((s.rotor.field, 0.));
                        s.rotor.point(to);
                        s.rotor.strength = strength;
                        // Its coils are made for 5 V.
                        volts * 12. / 5.
                    }
                };
                if self.stuck.contains(&s.motor) {
                    s.rotor.speed = 0.;
                } else {
                    s.rotor.turn(s.kind, volts, (at - now).max(0.));
                }
            }
            now = at.max(now);
            if gpio == u8::MAX {
                break;
            }
            self.logic.hear(gpio, level(pin));
            self.texts.iter_mut().for_each(|t| t.hear(gpio, level(pin)));
            // Only the pins of steppers count from here on.
            if !self.steppers.iter().any(|s| s.pins().any(|p| p == gpio)) {
                continue;
            }
            let high = match pin {
                Pin::Drive { duty, .. } => duty >= 0.5,
                Pin::Volts(v) => v > 1.65,
                Pin::PullUp => true,
                Pin::Input | Pin::PullDown => false,
            };
            if self.heard.insert(gpio, high) != Some(false) || !high {
                continue;
            }
            for s in &mut self.steppers {
                let Driven::Steps { driver, step: Some(step), dir } = &s.driven else { continue };
                let Some(d) = self.drivers.get(driver).filter(|d| d.awake && *step == gpio) else { continue };
                let forward = match dir {
                    Some(g) => self.heard.get(g) == Some(&true),
                    None => self.states.get(driver).is_some_and(|s| s.angle > 0.),
                };
                s.rotor.field += if forward == (s.sign > 0.) { d.size } else { -d.size };
            }
        }
        for s in &self.steppers {
            let state = self.states.entry(s.motor).or_default();
            state.angle = (s.rotor.at / s.kind.steps_per_turn * 360.) as f32;
            // Smoothed, as it goes from step to step.
            let rpm = (s.rotor.speed / s.kind.steps_per_turn * 60.) as f32;
            state.rpm += (rpm - state.rpm) * (dt as f32 / 0.05).min(1.);
            if s.rotor.speed == 0. && state.rpm.abs() < 0.5 {
                state.rpm = 0.;
            }
        }
    }

    /// The node of a leg by the name it has in the list of parts, whatever the model calls it.
    fn leg(&self, p: &Part, name: &str) -> usize {
        p.kind.spec().terminals.iter().position(|t| t.0 == name).map_or(NONE, |t| self.node[self.nets.of(p.id, t)])
    }

    fn n(&self, p: &Part, name: &str) -> usize {
        p.terminal(name, self.board).map_or(NONE, |t| self.node[self.nets.of(p.id, t)])
    }

    /// The nodes of a part from a file: its legs, and then those inside it.
    fn nodes_of(&self, p: &Part, own: Own) -> Vec<usize> {
        let first = self.inner.get(&p.id).copied().unwrap_or(0);
        (0..own.legs()).map(|t| self.node[self.nets.of(p.id, t)]).chain(first..first + own.inner).collect()
    }

    /// What is inside a part from a file. Its formulas see the volts of the last step.
    fn own_elements(&self, p: &Part, own: Own, dt: f64, els: &mut Vec<El>) {
        let (nodes, dials) = (self.nodes_of(p, own), own::settings(p));
        let mut shown = self.shown.get(&p.id).map(|s| Shown::clone(s)).unwrap_or_default();
        if let Some(r) = self.registers.get(&p.id) {
            shown.registers.clone_from(r);
        }
        let v = shown.values(&dials);
        let ohms = |f: &Formula| f.value(&v).clamp(0.01, 1e12);
        if let (Some(bus), Some(w)) = (&own.i2c, &own.power) {
            for line in [bus.sda, bus.scl] {
                // Only with power, or the lines would feed the part.
                if let Some(r) = bus.pullup.filter(|_| own.powered(&shown)) {
                    els.push(El::Resistor(nodes[line], nodes[w.plus], r));
                }
            }
        }
        for (i, e) in own.elements.iter().enumerate() {
            let [a, b, c] = e.nodes.map(|n| nodes[n]);
            match &e.what {
                What::Resistor { ohms: r } => els.push(El::Resistor(a, b, ohms(r))),
                What::Capacitor { farads } => {
                    let charge = self.capacitors.get(&(p.id, i)).copied().unwrap_or(0.);
                    els.push(El::Supply(a, b, charge, (dt / farads).max(0.05)));
                }
                What::Voltage { volts, ohms: r } => els.push(El::Supply(a, b, volts.value(&v).clamp(-1000., 1000.), ohms(r))),
                // It takes a current and never makes one, so it is a resistor that adapts.
                What::Current { amps } => {
                    let at = |n: usize| shown.volts.get(n).copied().unwrap_or(0.);
                    els.push(El::Resistor(a, b, ((at(e.nodes[0]) - at(e.nodes[1])).max(0.2) / amps.value(&v).max(1e-12)).clamp(0.01, 1e12)));
                }
                What::Switch { on, ohms: r } => els.push(El::Resistor(a, b, if on.holds(&v) { ohms(r) } else { 1e9 })),
                What::Diode { volts } => els.push(El::Junction(a, b, 0.01 / (volts / (1.5 * VT)).exp(), 1.5)),
                What::Bipolar { gain, sign } => els.push(El::Bjt(a, b, c, *gain, *sign)),
                What::Mosfet { threshold, k, sign } => {
                    els.push(El::Fet(a, b, c, *threshold, *k, *sign));
                    let (from, to) = if *sign > 0. { (c, a) } else { (a, c) };
                    els.push(El::Junction(from, to, 1e-12, 1.));
                }
            }
        }
    }

    fn gpio_at(&self, node: usize) -> Option<u8> {
        if node == NONE {
            return None;
        }
        self.pads.gpio.iter().find(|(_, net)| self.node[**net] == node).map(|(g, _)| *g)
    }

    fn cell(&self, p: &Part) -> (f64, f64) {
        crate::mishap::cell(p.value, (self.left(p) / Self::holds(p)).clamp(0., 1.))
    }
    /// Ampere-seconds in a full battery.
    fn holds(p: &Part) -> f64 {
        p.dials().first().map_or(2000., |d| d.1).max(1.) * 3.6
    }
    /// And those that are left.
    fn left(&self, p: &Part) -> f64 {
        Self::holds(p) * self.weak.get(&p.id).copied().unwrap_or(1.) - self.used.get(&p.id).map_or(0., |u| u.0)
    }
    /// Volts of the board's 5V pin.
    fn five(&self) -> f64 {
        match self.feed {
            Feed::V5 => self.fed,
            Feed::Vin => (self.fed - power::VIN_DROP).clamp(0., 5.),
            _ => 5.,
        }
    }
    /// Volts of a high level.
    fn high(&self) -> f64 {
        match self.board.chip.volts() {
            v if v < 4. => v,
            _ if self.feed == Feed::V3 => self.fed.clamp(0., 5.),
            v => self.five().clamp(0., v),
        }
    }
    /// Volts that the board's 3V3 pin has, and what the board takes from the pin that feeds it.
    fn board_supply(&self) -> (f64, f64) {
        let volts = match self.feed {
            Feed::V5 | Feed::Vin => (self.five() - power::DROP).clamp(0., 3.3),
            _ => 3.3,
        };
        (volts, power::chip(self.board.chip, self.sleep) + power::rest(self.board) + self.given.max(0.))
    }

    /// A motor as (volts, ohms) over a stretch of `h` seconds: back-EMF and
    /// winding resistance, plus the inductance. The current through them is the
    /// exact average over the stretch, not the one at its end: a battery behind a
    /// slow PWM would seem to give almost twice what it does. The scope's `tracing`
    /// wants the end, by a backward Euler step, and its steps are short enough for that.
    fn motor(&self, id: u32, h: Option<f64>) -> (f64, f64) {
        let m = self.motors.get(&id).copied().unwrap_or_default();
        let back = m.volts_per_rpm * self.states.get(&id).map_or(0., |s| s.rpm as f64);
        let Some(h) = h else { return (back, m.ohms) };
        let i = self.windings.get(&id).copied().unwrap_or(0.);
        if self.tracing {
            return (back - m.henry / h * i, m.ohms + m.henry / h);
        }
        let (kept, _) = lag(&m, h);
        let ohms = m.ohms / (1. - kept);
        (back - ohms * kept * i, ohms)
    }

    /// The current at the end of a stretch that began with `from` and had this `mean`.
    fn wound(&self, p: &Part, from: f64, mean: f64, h: f64) -> f64 {
        let m = self.motors.get(&p.id).copied().unwrap_or_default();
        let (kept, left) = lag(&m, h);
        let goal = (mean - kept * from) / (1. - kept);
        let end = goal + (from - goal) * left;
        // Elsewhere a diode or switch stops the current at zero.
        if end * mean < 0. && !self.bridged(p) { 0. } else { end }
    }

    /// Whether a driver pushes and pulls at both ends of this motor.
    fn bridged(&self, p: &Part) -> bool {
        let legs = if p.kind == Kind::DcMotor { ["+", "-"] } else { ["M+", "M-"] };
        legs.into_iter().all(|leg| {
            let node = self.n(p, leg);
            self.circuit.parts.iter().any(|d| d.kind == Kind::MotorDriver && ["AO1", "AO2", "BO1", "BO2"].iter().any(|o| self.n(d, o) == node))
        })
    }

    /// Everything except the GPIO drivers. Returns the elements and the node count,
    /// which grows by one for each Darlington.
    fn elements(&self, dt: f64, h: Option<f64>) -> (Vec<El>, usize) {
        let mut nodes = self.nodes;
        let mut els: Vec<El> = self.blocks.drives().map(|(node, volts, ohms)| match ohms {
            Some(ohms) => El::Supply(node, NONE, volts, ohms),
            None => El::Resistor(node, NONE, blocks::OPEN),
        }).collect();
        els.extend(self.blocks.loads().map(|(plus, minus, ohms)| El::Resistor(plus, minus, ohms)));
        let rail = |net: Option<usize>| net.map_or(NONE, |n| self.node[n]);
        let (inner, takes) = self.board_supply();
        for (net, volts, own) in [(self.pads.v3, inner, Feed::V3), (self.pads.v5, self.five(), Feed::V5), (self.pads.vin, 0., Feed::Vin)] {
            if rail(net) == NONE {
                continue;
            }
            if self.feed == own {
                // As a resistor, so that nothing flows without a voltage.
                els.push(El::Resistor(rail(net), NONE, self.fed.max(1.) / takes));
            } else if own == Feed::V3 || own == Feed::V5 && matches!(self.feed, Feed::Usb | Feed::Vin) {
                els.push(El::Supply(rail(net), NONE, volts, 0.15));
            }
        }
        els.extend(self.logic.resistors().into_iter().map(|(a, b, ohms)| El::Resistor(a, b, ohms)));
        els.extend(self.analog.pieces().into_iter().map(|p| match p {
            Piece::Resistor(a, b, ohms) => El::Resistor(a, b, ohms),
            Piece::Supply(plus, minus, volts, ohms) => El::Supply(plus, minus, volts, ohms),
            Piece::Amp(out, plus, minus, ground, from, gain, ohms) => El::Amp(out, plus, minus, ground, from, gain, ohms),
        }));
        for p in &self.circuit.parts {
            let n = |name: &str| self.n(p, name);
            let state = self.states.get(&p.id).copied().unwrap_or_default();
            match (p.kind, p.device()) {
                (Kind::Own(own), _) => self.own_elements(p, own, dt, &mut els),
                (Kind::Battery, _) => {
                    let (volts, ohms) = self.cell(p);
                    els.push(El::Supply(n("+"), n("-"), volts, ohms));
                }
                (Kind::Generator, _) => els.push(El::Supply(n("OUT"), n("GND"), self.wave(p), crate::generator::OHMS)),
                (Kind::Resistor, _) => els.push(El::Resistor(n("1"), n("2"), p.value.max(0.1))),
                (Kind::Buzzer, _) => els.push(El::Resistor(n("+"), n("-"), 150.)),
                (Kind::Button, _) => {
                    let ohms = if self.pressed.contains(&p.id) { 0.1 } else { 1e9 };
                    els.push(El::Resistor(n("1"), n("2"), ohms));
                }
                (Kind::Potentiometer, _) => {
                    let x = (p.value / 100.).clamp(0., 1.);
                    els.push(El::Resistor(n("1"), n("W"), 10_000. * x + 1.));
                    els.push(El::Resistor(n("W"), n("2"), 10_000. * (1. - x) + 1.));
                }
                // From 1 MΩ in the dark to 500 Ω in bright light.
                (Kind::LightSensor, _) => {
                    els.push(El::Resistor(n("1"), n("2"), 1e6 * (5e-4f64).powf((p.value / 100.).clamp(0., 1.))));
                }
                (Kind::Coil, _) => {
                    let (volts, ohms) = self.coil(p, h.unwrap_or(dt));
                    els.push(El::Supply(n("1"), n("2"), volts, ohms));
                }
                (Kind::Capacitor, _) if self.stride.fine => {
                    let (volts, ohms) = self.companion(p, dt);
                    els.push(El::Supply(n("+"), n("-"), volts, ohms));
                }
                (Kind::Capacitor, _) => {
                    // Backward Euler: a resistor in series with the remembered charge.
                    let ohms = (dt / (p.value * 1e-6)).max(0.05);
                    els.push(El::Supply(n("+"), n("-"), self.capacitors.get(&(p.id, 0)).copied().unwrap_or(0.), ohms));
                }
                (Kind::Led, Device::Led { vf, .. }) if !state.burnt => {
                    els.push(El::Junction(n("A"), n("K"), 0.01 / (vf / (2. * VT)).exp(), 2.));
                }
                (Kind::Diode, Device::Diode { vf }) => {
                    els.push(El::Junction(n("A"), n("K"), 0.1 / (vf / (1.5 * VT)).exp(), 1.5));
                }
                (Kind::Npn | Kind::Pnp, Device::Bjt { beta, darlington }) => {
                    let s = if p.kind == Kind::Npn { 1. } else { -1. };
                    if darlington {
                        let middle = nodes;
                        nodes += 1;
                        els.push(El::Bjt(n("C"), n("B"), middle, beta, s));
                        els.push(El::Bjt(n("C"), middle, n("E"), beta, s));
                        els.push(El::Resistor(middle, n("E"), 1000.));
                    } else {
                        els.push(El::Bjt(n("C"), n("B"), n("E"), beta, s));
                    }
                }
                (Kind::NMosfet | Kind::PMosfet, Device::Mosfet { vth, k }) => {
                    let (d, g, s) = (n("D"), n("G"), n("S"));
                    let sign = if p.kind == Kind::NMosfet { 1. } else { -1. };
                    els.push(El::Fet(d, g, s, vth, k, sign));
                    let (a, c) = if sign > 0. { (s, d) } else { (d, s) };
                    els.push(El::Junction(a, c, 1e-12, 1.));
                }
                (Kind::NJfet | Kind::PJfet, Device::Jfet { idss, vp }) => {
                    let (d, g, s) = (n("D"), n("G"), n("S"));
                    let sign = if p.kind == Kind::NJfet { 1. } else { -1. };
                    els.push(El::Fet(d, g, s, -vp, 2. * idss / (vp * vp), sign));
                    for end in [d, s] {
                        els.push(if sign > 0. { El::Junction(g, end, 1e-14, 1.) } else { El::Junction(end, g, 1e-14, 1.) });
                    }
                }
                (Kind::DcMotor, _) => {
                    let (volts, ohms) = self.motor(p.id, h);
                    els.push(El::Supply(n("+"), n("-"), volts, ohms));
                }
                (Kind::EncoderMotor, _) => {
                    let (volts, ohms) = self.motor(p.id, h);
                    els.push(El::Supply(n("M+"), n("M-"), volts, ohms));
                    els.push(El::Resistor(n("VCC"), n("GND"), 330.));
                }
                (Kind::MotorDriver, _) => {
                    let bridge = |out, pwm, a, b| {
                        El::Bridge(n(out), n("VM"), n("GND"), [n(pwm), n(a), n(b), n("STBY")], n("VCC"))
                    };
                    els.push(bridge("AO1", "PWMA", "AIN1", "AIN2"));
                    els.push(bridge("AO2", "PWMA", "AIN2", "AIN1"));
                    els.push(bridge("BO1", "PWMB", "BIN1", "BIN2"));
                    els.push(bridge("BO2", "PWMB", "BIN2", "BIN1"));
                    for t in ["PWMA", "AIN1", "AIN2", "PWMB", "BIN1", "BIN2", "STBY"] {
                        els.push(El::Resistor(n(t), n("GND"), 200_000.));
                    }
                }
                (Kind::Stepper, _) => {
                    els.push(El::Resistor(n("A+"), n("A-"), 3.));
                    els.push(El::Resistor(n("B+"), n("B-"), 3.));
                }
                (Kind::StepperDriver, _) => {
                    let l = |name: &str| self.leg(p, name);
                    let gnd = l("GND");
                    els.push(El::Resistor(gnd, self.node[self.nets.of(p.id, 15)], 0.01));
                    // It chops the current, so its supply gives the power the coils need.
                    let turns = self.steppers.iter().any(|s| matches!(s.driven, Driven::Steps { driver, .. } if driver == p.id));
                    let watts = if state.level > 0. && turns { 5. } else { 0.05 };
                    els.push(El::Resistor(l("VMOT"), gnd, (state.volts as f64).max(5.).powi(2) / watts));
                    ["EN", "MS1", "MS2", "MS3"].iter().for_each(|t| els.push(El::Resistor(l(t), gnd, 100_000.)));
                    if p.model == 0 {
                        els.push(El::Resistor(l("VDD"), gnd, 660.));
                        els.push(El::Resistor(l("VDD"), l("SLP"), 100_000.));
                        ["RST", "STEP", "DIR"].iter().for_each(|t| els.push(El::Resistor(l(t), gnd, 1e7)));
                    } else {
                        els.push(El::Resistor(l("VDD"), l("SLP"), 10_000.));
                        els.push(El::Resistor(l("SLP"), gnd, 1e6));
                        ["RST", "STEP", "DIR"].iter().for_each(|t| els.push(El::Resistor(l(t), gnd, 100_000.)));
                    }
                }
                (Kind::GearedStepper, _) => {
                    let mut on = 0.;
                    for t in ["IN1", "IN2", "IN3", "IN4"] {
                        els.push(El::Resistor(n(t), n("GND"), 5000.));
                        let high = self.source(n(t), 3).is_some_and(|g| self.heard.get(&g) == Some(&true));
                        on += f64::from(u8::from(high));
                    }
                    // About 90 mA for each coil.
                    els.push(El::Resistor(n("VCC"), n("GND"), if on > 0. { 55. / on } else { 10_000. }));
                }
                (Kind::LedStrip, _) => {
                    let amps = self.strips.get(&p.id).map_or(0., |c| crate::strip::amps(c));
                    els.push(El::Resistor(n("5V"), n("GND"), 5. / amps.max(1e-3)));
                    els.push(El::Resistor(n("DIN"), n("GND"), 1e6));
                    els.push(El::Resistor(n("DOUT"), n("GND"), 1e6));
                }
                (Kind::LcdI2c, _) => {
                    let volts = state.volts as f64;
                    els.push(El::Resistor(n("VCC"), n("GND"), volts.max(1.) / (lcd::light_amps(volts) + 0.003)));
                    if volts > 1. {
                        els.push(El::Supply(n("SDA"), n("GND"), volts.min(5.5), 4700.));
                        els.push(El::Supply(n("SCL"), n("GND"), volts.min(5.5), 4700.));
                    }
                }
                (Kind::Lcd, _) => {
                    els.push(El::Resistor(n("VDD"), n("VSS"), 3000.));
                    // The resistors that make the voltages for the glass.
                    els.push(El::Resistor(n("VDD"), n("V0"), 11_000.));
                    let middle = nodes;
                    nodes += 1;
                    let (ohms, amps, slope) = lcd::light_parts();
                    els.push(El::Resistor(n("A"), middle, ohms));
                    els.push(El::Junction(middle, n("K"), amps, slope / VT));
                    // It pulls its inputs up very weakly, which an ESP32 does not mind.
                    let high = (state.volts as f64).min(3.3);
                    for leg in lcd::SIGNALS {
                        els.push(if leg == "E" || high < 1. { El::Resistor(n(leg), n("VSS"), 1e6) } else { El::Supply(n(leg), n("VSS"), high, 40_000.) });
                    }
                }
                (Kind::Relay, Device::Relay { low }) => {
                    let on = state.level > 0.;
                    // The coil, and the lamp that shows the board has power.
                    els.push(El::Resistor(n("VCC"), n("GND"), if on { 70. } else { 2200. }));
                    let [closed, open] = if on { ["NO", "NC"] } else { ["NC", "NO"] };
                    els.push(El::Resistor(n("COM"), n(closed), CONTACT_OHMS));
                    els.push(El::Resistor(n("COM"), n(open), 1e9));
                    // A lamp and the light of an optocoupler, behind 1 kΩ.
                    let (from, to) = if low { (n("VCC"), n("IN")) } else { (n("IN"), n("GND")) };
                    let middle = nodes;
                    nodes += 1;
                    els.push(El::Resistor(from, middle, 1000.));
                    let (vf, ne) = if low { (2.9, 4.) } else { (1.2, 2.) };
                    els.push(El::Junction(middle, to, 0.005 / (vf / (ne * VT)).exp(), ne));
                }
                (Kind::Regulator, Device::Regulator { volts, drop, amps, .. }) => {
                    els.push(El::Regulator(n("IN"), n("GND"), n("OUT"), volts, drop, amps));
                    // What it takes for itself. The second keeps a loose output near ground.
                    els.push(El::Resistor(n("IN"), n("GND"), 2400.));
                    els.push(El::Resistor(n("OUT"), n("GND"), 10_000.));
                }
                (Kind::LineSensor, _) => {
                    let [white, threshold] = [0, 1].map(|i| p.dials().get(i).map_or(0., |d| d.1 / 100.));
                    els.push(El::Resistor(n("VCC"), n("GND"), 220.));
                    divider(&mut els, n("VCC"), n("AO"), n("GND"), 10_000., 0.97 - 0.94 * white);
                    // The comparator only pulls down.
                    els.push(El::Resistor(n("VCC"), n("DO"), 10_000.));
                    if white > threshold && state.volts > 2.5 {
                        els.push(El::Resistor(n("DO"), n("GND"), 50.));
                    }
                }
                (Kind::LineArray, _) => {
                    let lit = state.level > 0.;
                    els.push(El::Resistor(n("VCC"), n("GND"), if lit { 50. } else { 5000. }));
                    els.push(El::Resistor(n("VCC"), n("LEDON"), 47_000.));
                    for (name, dark) in ["1", "2", "3", "4", "5", "6", "7", "8"].into_iter().zip(self.darkness(p)) {
                        let share = if lit { 0.05 + 0.9 * dark } else { 0.98 };
                        divider(&mut els, n("VCC"), n(name), n("GND"), 47_000., share);
                    }
                }
                // Moving a servo takes several times its holding current.
                (Kind::Servo, _) => els.push(El::Resistor(n("V+"), n("GND"), if state.level > 0.5 { 12. } else { 500. })),
                (Kind::Esc, _) => {
                    let load = 1. / (0.002 + state.level as f64 * 0.4);
                    els.push(El::Resistor(n("BAT+"), n("BAT-"), load));
                    els.push(El::Resistor(n("BAT-"), n("GND"), 0.05));
                }
                (Kind::Ultrasonic, _) => {
                    els.push(El::Resistor(n("VCC"), n("GND"), 330.));
                    els.push(El::Resistor(n("ECHO"), n("GND"), 1000.));
                }
                // Most of it for the light behind the glass.
                (Kind::Tft, _) => els.push(El::Resistor(n("VCC"), n("GND"), 82.)),
                (Kind::Oled | Kind::MotionSensor, _) => {
                    els.push(El::Resistor(n("VCC"), n("GND"), if p.kind == Kind::Oled { 220. } else { 820. }));
                    // Breakout boards pull the bus up to their own 3.3 V regulator.
                    let high = (state.volts as f64).min(3.3);
                    if high > 1. {
                        els.push(El::Supply(n("SDA"), n("GND"), high, 4700.));
                        els.push(El::Supply(n("SCL"), n("GND"), high, 4700.));
                    }
                    if p.kind == Kind::MotionSensor {
                        els.push(El::Resistor(n("AD0"), n("GND"), 4700.));
                    }
                }
                (Kind::LaserSensor, _) => {
                    els.push(El::Resistor(n("VIN"), n("GND"), 180.));
                    // The bus lines go up to the supply itself, and the others to the chip's 2.8 V.
                    let high = (state.volts as f64).min(5.5);
                    if high > 1. {
                        els.push(El::Resistor(n("GPIO1"), n("GND"), if self.low.contains(&p.id) { 50. } else { 1e8 }));
                        for (leg, volts) in [("SDA", high), ("SCL", high), ("GPIO1", high.min(2.8)), ("XSHUT", high.min(2.8))] {
                            els.push(El::Supply(n(leg), n("GND"), volts, 10_000.));
                        }
                    }
                }
                _ => {}
            }
        }
        (els, nodes)
    }

    /// The GPIO pins at this point of the PWM period.
    fn drivers(&self, els: &mut Vec<El>, pins: &BTreeMap<u8, Pin>, phase: f64) {
        let (high, chip) = (self.high(), self.board.chip);
        for (g, net) in &self.pads.gpio {
            let node = self.node[*net];
            match pins.get(g).copied().unwrap_or(Pin::Input) {
                _ if node == NONE => {}
                Pin::Input => els.push(El::Resistor(node, NONE, 1e8)),
                Pin::PullUp => els.push(El::Supply(node, NONE, high, chip.pull_ohms())),
                Pin::PullDown => els.push(El::Resistor(node, NONE, chip.pull_ohms())),
                Pin::Drive { duty, .. } => els.push(El::Supply(node, NONE, if phase < duty { high } else { 0. }, 30.)),
                Pin::Volts(v) => els.push(El::Supply(node, NONE, v, 250.)),
            }
        }
    }

    /// Solves the circuit at this point of the PWM period. The outputs of logic chips stand still
    /// while Newton's method runs, and it runs again when their inputs then say otherwise.
    fn solve(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64, h: Option<f64>, phase: f64, guess: &[f64]) -> (Vec<El>, Solution) {
        let ((row, most), (one, more)) = (self.logic.patience(), self.analog.patience());
        let (row, most) = (row + more, most + more);
        self.analog.begin();
        let (mut round, mut settled, mut guess) = (0, true, guess.to_vec());
        loop {
            let (mut els, nodes) = self.elements(dt, h);
            self.drivers(&mut els, pins, phase);
            let s = newton(&els, nodes, &guess);
            settled &= s.settled;
            let changed = if self.logic.is_empty() { None } else { self.logic.read(&s.v, round >= row) };
            let turned = if self.analog.is_empty() { None } else { self.analog.read(&s.v, round >= one) };
            round += 1;
            if changed.is_none() && turned.is_none() || round >= most {
                (self.logic.restless, self.analog.restless) = (changed, turned);
                return (els, Solution { settled, ..s });
            }
            guess = s.v;
        }
    }

    /// Solves the circuit after `dt` seconds, with windings stepped by `h`.
    fn moment(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64, h: f64, guess: &[f64]) -> Vec<f64> {
        self.solve(pins, dt, Some(h), 0.5, guess).1.v
    }

    /// Volts at each probe, given those at each node.
    fn read(&self, v: &[f64]) -> Vec<Option<f64>> {
        self.probes.iter().map(|e| {
            let net = self.nets.of(e.part, e.terminal);
            let node = *self.node.get(net)?;
            (node != NONE || self.pads.gnd == Some(net)).then(|| volt(v, node))
        }).collect()
    }

    /// See [`Engine::trace`]. Capacitors and motors are followed in steps of at most
    /// a sixth of a millisecond, and shorter ones after an edge. When there are too
    /// many edges for that (PWM above 20 kHz, or 3 kHz in a circuit with
    /// semiconductors), capacitor voltages and motor currents hold still at what
    /// `step` found, so their ripple is not shown.
    pub fn trace(&mut self, pins: &BTreeMap<u8, Pin>, changes: &[(f64, u8, Pin)], dt: f64) -> Vec<Reading> {
        let mut out = Vec::new();
        if self.probes.is_empty() || dt <= 0. {
            return out;
        }
        // What was seen on the way through the step is more exact than doing it again.
        if let Some(seen) = self.recorded.take().filter(|_| changes.is_empty()) {
            (self.fine, self.traced_analog) = (None, None);
            return seen;
        }
        let moving = |p: &Part| matches!(p.kind, Kind::Capacitor | Kind::Coil | Kind::DcMotor | Kind::EncoderMotor) || matches!(p.kind, Kind::Own(own) if own.has_capacitor());
        // The sketch lives one step behind the circuit, and so does what it reports.
        if !(dt * 0.5..=dt * 8.).contains(&(self.behind - dt)) {
            self.behind = 2. * dt;
        }
        let from = -self.behind;
        self.behind -= dt;
        let mut pieces = self.pieces(from, dt);
        join(&mut pieces, self.blocks.told(), dt);
        let aimed = self.blocks.aimed();
        let moving = !pieces.is_empty() || self.circuit.parts.iter().any(moving);
        let edges = changes.chunk_by(|a, b| a.0 == b.0).count();
        // The solutions for all edges must fit in a part of the time that passes.
        let most = if linear(&self.elements(dt, Some(dt)).0) { 400. } else { 60. } * (dt / 0.01).max(0.3);
        let (fine, sharp) = (moving && edges as f64 <= most, edges as f64 <= most / 3.);
        if fine {
            let (c, w, l) = self.fine.take().unwrap_or_else(|| (self.capacitors.clone(), self.windings.clone(), self.coils.clone()));
            self.fine = Some((std::mem::replace(&mut self.capacitors, c), std::mem::replace(&mut self.windings, w), std::mem::replace(&mut self.coils, l)));
        } else {
            self.fine = None;
        }

        self.tracing = true;
        // Shift registers begin as they were before these edges, and gates as they stood here last.
        let mut chips = self.earlier.take().unwrap_or_else(|| self.logic.clone());
        if let Some(last) = &self.traced {
            chips.recall(&last.state());
        }
        let now = std::mem::replace(&mut self.logic, chips);
        let outs = self.analog.clone();
        if let Some(last) = self.traced_analog.take() {
            self.analog = last;
        }

        let mut pins = pins.clone();
        let mut guess = self.guess.clone();
        // Few combinations of levels come back again and again.
        type State = Vec<(crate::logic::Register, u32)>;
        let mut known: Vec<(BTreeMap<u8, Pin>, State, Vec<Option<f64>>, State)> = Vec::new();
        let mut piece = 0;
        // Within so short a time a coil's current does not change.
        let still = (dt / (edges + 1) as f64).min(5e-6);
        let (mut at, mut next) = (0., 0);
        loop {
            let first = next;
            while let Some((_, gpio, pin)) = changes.get(next).filter(|c| c.0 <= at || at >= dt) {
                pins.insert(*gpio, *pin);
                self.logic.hear(*gpio, level(*pin));
                next += 1;
            }
            let end = changes.get(next).map_or(dt, |c| c.0.min(dt).max(at));
            let (jump, last) = (next > first, next == changes.len());
            if fine {
                let most = (dt / 1000.).max(1. / 6400.);
                // A coil's current may stop within microseconds of an edge.
                let mut h = if jump && sharp { 5e-6 } else { most };
                if jump {
                    self.offset = from + at;
                    self.blocks.aim_told(at);
                    guess = self.moment(&pins, 0., h.min(still), &guess);
                    out.push(Reading { at, jump, volts: self.read(&guess) });
                }
                while end - at > 1e-9 {
                    // Without a sliver at the end.
                    while pieces.get(piece).is_some_and(|p| *p <= at + 1e-9) {
                        piece += 1;
                    }
                    let end = pieces.get(piece).map_or(end, |p| p.min(end));
                    let step = if end - at < 1.5 * h { end - at } else { h };
                    self.offset = from + at + step - 1e-9;
                    self.blocks.aim_told(at + step - 1e-9);
                    guess = self.moment(&pins, step, step, &guess);
                    self.settle(&guess, step);
                    at += step;
                    out.push(Reading { at, jump: false, volts: self.read(&guess) });
                    h = (2. * h).min(most);
                }
            } else if jump || last {
                self.offset = from + at;
                self.blocks.aim_told(at);
                if !pieces.is_empty() || !self.analog.is_empty() {
                    known.clear();
                }
                let before = self.logic.state();
                let ix = known.iter().position(|(p, s, ..)| *p == pins && *s == before).unwrap_or_else(|| {
                    guess = self.moment(&pins, 0., still, &guess);
                    known.truncate(63);
                    known.push((pins.clone(), before, self.read(&guess), self.logic.state()));
                    known.len() - 1
                });
                self.logic.recall(&known[ix].3);
                let volts = known[ix].2.clone();
                if jump {
                    out.push(Reading { at, jump, volts: volts.clone() });
                }
                if last {
                    out.push(Reading { at: dt, jump: false, volts });
                }
            }
            if last {
                break;
            }
            at = end;
        }
        self.offset = 0.;
        self.blocks.aim_back(aimed);
        self.tracing = false;
        self.traced = Some(std::mem::replace(&mut self.logic, now));
        self.traced_analog = Some(std::mem::replace(&mut self.analog, outs));
        if let Some((c, w, l)) = &mut self.fine {
            std::mem::swap(&mut self.coils, l);
            std::mem::swap(&mut self.capacitors, c);
            std::mem::swap(&mut self.windings, w);
        }
        out
    }

    /// Takes over the charge of the capacitors inside parts from files.
    fn charge(&mut self, v: &[f64]) {
        for p in &self.circuit.parts {
            let Kind::Own(own) = p.kind else { continue };
            if !own.has_capacitor() {
                continue;
            }
            let nodes = self.nodes_of(p, own);
            for (i, e) in own.elements.iter().enumerate().filter(|(_, e)| matches!(e.what, What::Capacitor { .. })) {
                self.capacitors.insert((p.id, i), volt(v, nodes[e.nodes[0]]) - volt(v, nodes[e.nodes[1]]));
            }
        }
    }

    /// Takes over the charge and the winding currents after a step of `h`.
    fn settle(&mut self, v: &[f64], h: f64) {
        self.charge(v);
        for p in &self.circuit.parts {
            let across = |a: &str, b: &str| volt(v, self.n(p, a)) - volt(v, self.n(p, b));
            let volts = match p.kind {
                Kind::Capacitor => {
                    let charge = across("+", "-");
                    self.capacitors.insert((p.id, 0), charge);
                    continue;
                }
                Kind::Coil => {
                    let (volts, ohms) = self.coil(p, h);
                    let across = across("1", "2");
                    let amps = self.ends_with(p, (across - volts) / ohms);
                    self.coils.insert(p.id, amps);
                    let peak = self.peaks.entry(p.id).or_default();
                    *peak = (peak.0.max(amps.abs()), peak.1.max(across.abs()));
                    continue;
                }
                Kind::DcMotor => across("+", "-"),
                Kind::EncoderMotor => across("M+", "M-"),
                _ => continue,
            };
            let (back, ohms) = self.motor(p.id, Some(h));
            self.windings.insert(p.id, (volts - back) / ohms);
        }
    }

    /// Volts that a signal generator makes at the moment that is being solved.
    fn wave(&self, p: &Part) -> f64 {
        let turns = self.phases.get(&p.id).copied().unwrap_or(0.);
        Generator::of(p).map_or(0., |g| g.volts(turns + g.hz * self.offset))
    }

    /// The signal generators, with the place in its period that each has so many seconds from now.
    fn waves(&self, from: f64) -> Vec<(Generator, f64)> {
        self.circuit.parts.iter().filter_map(|p| Some((p.id, Generator::of(p)?)))
            .map(|(id, g)| (g, self.phases.get(&id).copied().unwrap_or(0.) + g.hz * from)).collect()
    }

    /// The ends of the pieces for `dt` seconds that start this many seconds from now.
    /// Empty without a signal generator.
    fn pieces(&self, from: f64, dt: f64) -> Vec<f64> {
        let all = self.waves(from);
        if all.is_empty() {
            return Vec::new();
        }
        pieces(&all, dt, if linear(&self.elements(dt, Some(dt)).0) { 400 } else { 240 })
    }

    /// Advances by `dt` seconds with the sketch's pins held as given.
    pub fn step(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed) {
        if !self.blocks.is_empty() {
            for (g, pin) in pins.iter().filter(|p| self.reaching >> (*p.0).min(crate::board::PINS) & 1 == 0) {
                self.told.insert(*g, *pin);
            }
            if let Some(pass) = self.blocks.pace.quiet(dt) {
                self.run_blocks(&[], pass);
            }
        }
        let mut ends = self.pieces(0., dt);
        join(&mut ends, self.blocks.play(dt), dt);
        self.blocks.aim(0., dt);
        self.recorded = None;
        self.peaks.clear();
        // PWM into a coil is followed by its periods.
        let switched = !self.coils.is_empty() && pins.values().any(|p| matches!(p, Pin::Drive { duty, .. } if (0.002..0.998).contains(duty)));
        let fine = !switched && (!self.coils.is_empty() || !self.analog.is_empty() && (!ends.is_empty() || self.circuit.parts.iter().any(|p| p.kind == Kind::Capacitor)));
        if fine {
            if ends.is_empty() {
                ends.push(dt);
            }
            (self.stride.fine, self.stride.left) = (true, SOLUTIONS);
        } else {
            self.stride.next = 0.;
            (self.stride.due, self.stride.since) = (None, 0.);
            self.stride.amps.clear();
            self.stride.volts.clear();
        }
        let mut seen: Vec<Reading> = Vec::new();
        if ends.is_empty() {
            self.ended.clear();
            let mut done = self.advance_all(pins, dt);
            self.after_blocks(&mut done.0);
            return done;
        }
        let mut lines: BTreeMap<u8, Vec<(f64, f64)>> = self.ended.iter().map(|(g, e)| (*g, vec![(0., e.0)])).collect();
        let mut means: HashMap<u32, [f64; 3]> = HashMap::new();
        let mut gpio: BTreeMap<u8, f64> = BTreeMap::new();
        let mut alerts: Vec<(u32, String)> = Vec::new();
        let mut turned: BTreeMap<(u8, u8), i32> = BTreeMap::new();
        let (mut start, mut last) = (0., None);
        let mut ends = ends.into_iter();
        let mut goal = ends.next();
        while let Some(to) = goal {
            self.blocks.aim(start, to);
            let end = if fine { self.reach(pins, start, to, dt) } else { to };
            if to - end < 1e-10 {
                goal = ends.next();
            }
            // Just before a jump at the end of this piece.
            self.offset = end - 1e-9;
            let before = if fine { self.charges(end - start) } else { Vec::new() };
            let (frame, sensed) = self.advance_all(pins, end - start);
            if fine {
                let straight = self.linear;
                for p in self.circuit.parts.iter().filter(|p| p.kind == Kind::Coil) {
                    let (volts, ohms) = self.coil(p, end - start);
                    let across = volt(&self.guess, self.n(p, "1")) - volt(&self.guess, self.n(p, "2"));
                    let amps = (across - volts) / ohms;
                    let peak = self.peaks.entry(p.id).or_default();
                    *peak = (peak.0.max(amps.abs()), peak.1.max(across.abs()));
                    self.coils.insert(p.id, amps);
                    if straight {
                        self.stride.volts.insert(p.id, across - Self::winding(p) * amps);
                    } else {
                        self.stride.volts.clear();
                    }
                }
                self.stride.amps = before.into_iter().map(|(id, volts, ohms)| (id, (self.capacitors.get(&(id, 0)).copied().unwrap_or(0.) - volts) / ohms)).collect();
                self.stride.since += end - start;
                if !self.probes.is_empty() {
                    seen.push(Reading { at: end, jump: false, volts: self.read(&self.guess) });
                }
            }
            let share = (end - start) / dt;
            for (id, s) in &frame.parts {
                let sum = means.entry(*id).or_default();
                [s.level, s.amps, s.volts].iter().zip(sum).for_each(|(x, sum)| *sum += *x as f64 * share);
            }
            for (g, v) in &frame.gpio {
                *gpio.entry(*g).or_default() += v * share;
                let line = lines.entry(*g).or_default();
                if line.is_empty() {
                    line.push((0., *v));
                }
                line.push((end / dt, *v));
            }
            // The same warning comes with other numbers in each piece.
            let words = |s: &str| s.replace(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-'), "");
            for a in frame.alerts.iter() {
                if !alerts.iter().any(|b| a.0 == b.0 && words(&a.1) == words(&b.1)) {
                    alerts.push(a.clone());
                }
            }
            for (a, b, n) in &sensed.encoders {
                *turned.entry((*a, *b)).or_default() += n;
            }
            start = end;
            last = Some((frame, sensed));
        }
        self.offset = 0.;
        if fine {
            self.stride.fine = false;
            self.recorded = Some(seen).filter(|s| !s.is_empty());
            if self.stride.left == 0 {
                let part = self.circuit.parts.iter().find(|p| p.kind == Kind::Coil || matches!(p.device(), Device::Analog(_))).map_or(0, |p| p.id);
                alerts.push((part, "This circuit switches faster than the simulation can follow, so its times are not right.".into()));
            }
        }
        for p in &self.circuit.parts {
            if let Some(g) = Generator::of(p) {
                let turns = self.phases.entry(p.id).or_default();
                *turns = (*turns + g.hz * dt).fract();
            }
        }
        self.behind += dt;
        let (mut frame, mut sensed) = last.unwrap_or_default();
        for p in &self.circuit.parts {
            let (Some(s), Some([level, amps, volts])) = (frame.parts.get_mut(&p.id), means.get(&p.id)) else { continue };
            (s.amps, s.volts) = (*amps as f32, *volts as f32);
            if matches!(p.kind, Kind::Led | Kind::Buzzer) {
                s.level = *level as f32;
            }
        }
        sensed.encoders = turned.into_iter().map(|((a, b), n)| (a, b, n)).collect();
        for (g, line) in lines.iter().filter(|(g, _)| frame.gpio.contains_key(g)) {
            let before = self.ended.get(g).map_or(line[0].1 > 1.5, |e| e.1);
            let end = line[line.len() - 1].1;
            let exact = self.pads.gpio.get(g).and_then(|n| self.blocks.wave(self.node[*n]));
            let wave = Wave::new(*g, exact.as_ref().unwrap_or(line), before);
            let level = wave.as_ref().map_or(if end > 2. { true } else if end < 1. { false } else { before }, Wave::last);
            self.ended.insert(*g, (end, level));
            // An output does not listen.
            if !matches!(pins.get(g), Some(Pin::Drive { .. } | Pin::Volts(_))) {
                sensed.waves.extend(wave);
            }
        }
        (frame.gpio, frame.alerts) = (gpio, alerts);
        self.after_blocks(&mut frame);
        (frame, sensed)
    }

    fn after_blocks(&mut self, frame: &mut Frame) {
        if !self.blocks.is_empty() {
            let v = &self.guess;
            self.blocks.feel(|n| if n == NONE { 0. } else { v.get(n).copied().unwrap_or(0.) });
            frame.alerts.extend(self.blocks.alerts());
        }
    }

    fn winding(p: &Part) -> f64 {
        p.dials().first().map_or(0.2, |d| d.1)
    }

    /// A coil for a step of `h`, as volts behind ohms.
    fn coil(&self, p: &Part, h: f64) -> (f64, f64) {
        let (stiff, amps, ohms) = (p.value * 1e-6 / h.max(1e-10), self.coils.get(&p.id).copied().unwrap_or(0.), Self::winding(p));
        match self.stride.volts.get(&p.id).filter(|_| self.stride.fine) {
            Some(volts) => (-(amps * stiff / END + (1. - END) / END * volts), stiff / END + ohms),
            None if self.stride.middle => (-amps * 2. * stiff, 2. * stiff + ohms),
            None => (-amps * stiff, stiff + ohms),
        }
    }

    /// The amps that a coil ends with, from those that the solution has for it.
    fn ends_with(&self, p: &Part, solved: f64) -> f64 {
        let from = self.coils.get(&p.id).copied().unwrap_or(0.);
        let end = 2. * solved - from;
        if !self.stride.middle {
            solved
        } else if end * from < 0. && (solved * from > 0. || solved.abs() < 0.02 * from.abs()) {
            // A diode stops it at zero.
            0.
        } else {
            end
        }
    }

    fn stored(&self, s: Store) -> f64 {
        match s {
            Store::Coil(id) => self.coils.get(&id),
            Store::Capacitor(id) => self.capacitors.get(&(id, 0)),
            Store::Winding(id) => self.windings.get(&id),
        }.copied().unwrap_or(0.)
    }

    fn store(&mut self, all: &[Store], x: &[f64]) {
        for (s, x) in all.iter().zip(x) {
            match *s {
                Store::Coil(id) => self.coils.insert(id, *x),
                Store::Capacitor(id) => self.capacitors.insert((id, 0), *x),
                Store::Winding(id) => self.windings.insert(id, *x),
            };
        }
    }

    /// One period of `t` seconds from `x`. Returns what is stored at its end.
    fn period(&mut self, pins: &BTreeMap<u8, Pin>, cuts: &[f64], t: f64, all: &[Store], x: &[f64]) -> Vec<f64> {
        self.store(all, x);
        for w in cuts.windows(2) {
            let h = (w[1] - w[0]) * t;
            let guess = std::mem::take(&mut self.guess);
            let s = self.solve(pins, h, Some(h), (w[0] + w[1]) / 2., &guess).1;
            self.settle(&s.v, h);
            self.guess = s.v;
        }
        all.iter().map(|s| self.stored(*s)).collect()
    }

    /// Finds what coils and capacitors hold `dt` seconds from now, when a period of PWM is much
    /// shorter than that. What one period adds is what each of them adds, so this is the
    /// solution of `x = now + dt / t * (end of a period from x - x)`.
    fn envelope(&mut self, pins: &BTreeMap<u8, Pin>, cuts: &[f64], t: f64, dt: f64) -> (Vec<Store>, Vec<f64>) {
        let all: Vec<Store> = self.circuit.parts.iter().filter_map(|p| match p.kind {
            Kind::Coil => Some(Store::Coil(p.id)),
            Kind::Capacitor => Some(Store::Capacitor(p.id)),
            _ if motor::is_dc(p.kind) => Some(Store::Winding(p.id)),
            _ => None,
        }).collect();
        let (n, periods) = (all.len(), (dt / t).max(1.));
        let old: Vec<f64> = all.iter().map(|s| self.stored(*s)).collect();
        let (logic, analog) = (self.logic.clone(), self.analog.clone());
        let mut x = old.clone();
        let mut lap = std::mem::take(&mut self.lap);
        let mut fresh = lap.stores != all;
        let mut last = f64::MAX;
        for _ in 0..12 {
            let end = self.period(pins, cuts, t, &all, &x);
            let miss: Vec<f64> = (0..n).map(|i| x[i] - old[i] - periods * (end[i] - x[i])).collect();
            if fresh {
                lap = Lap { stores: all.clone(), slopes: vec![0.; n * n] };
                for k in 0..n {
                    let mut y = x.clone();
                    let step = (x[k].abs() * 1e-3).max(1e-3);
                    y[k] += step;
                    let other = self.period(pins, cuts, t, &all, &y);
                    (0..n).for_each(|i| lap.slopes[i * n + k] = (other[i] - end[i]) / step);
                }
            }
            let mut s = System::new(n);
            for i in 0..n {
                for k in 0..n {
                    s.g[i * n + k] = f64::from(u8::from(i == k)) * (1. + periods) - periods * lap.slopes[i * n + k];
                }
                s.i[i] = -miss[i];
            }
            if !s.solve() {
                break;
            }
            // No more than a few volts or amps at once, because a diode bends everything.
            let far = s.i.iter().map(|d| d.abs()).fold(0., f64::max);
            let share = if far > 5. { 5. / far } else { 1. };
            x.iter_mut().zip(&s.i).for_each(|(x, d)| *x += d * share);
            if far < 2e-4 {
                break;
            }
            // The slopes are from another place if they do not lead there quickly.
            fresh = far > last * 0.2 || last == f64::MAX && far > 0.05;
            last = far;
        }
        self.lap = lap;
        (self.logic, self.analog) = (logic, analog);
        self.store(&all, &x);
        (all, x)
    }

    /// A capacitor in small steps, as volts behind ohms.
    fn companion(&self, p: &Part, h: f64) -> (f64, f64) {
        let (farad, volts) = (p.value * 1e-6, self.capacitors.get(&(p.id, 0)).copied().unwrap_or(0.));
        match self.stride.amps.get(&p.id) {
            Some(amps) => (volts + amps * (1. - END) * h / farad, (END * h / farad).max(1e-6)),
            None => (volts, (h / farad).max(1e-6)),
        }
    }

    fn charges(&self, h: f64) -> Vec<(u32, f64, f64)> {
        self.circuit.parts.iter().filter(|p| p.kind == Kind::Capacitor).map(|p| { let (volts, ohms) = self.companion(p, h); (p.id, volts, ohms) }).collect()
    }

    /// How far the next small step goes from `start`: as far as nothing changes much, and up to
    /// the moment where an output jumps. The step after that is a very short one with the jump.
    fn reach(&mut self, pins: &BTreeMap<u8, Pin>, start: f64, to: f64, dt: f64) -> f64 {
        let room = to - start;
        if let Some(due) = self.stride.due.take() {
            // The current after the jump has nothing to do with the one before.
            self.stride.since = 0.;
            self.stride.amps.clear();
            self.stride.volts.clear();
            return if due >= room - 1e-10 { to } else { start + due };
        }
        // Rather wrong than slow.
        if self.stride.left == 0 {
            return if room <= dt / 50. { to } else { start + dt / 50. };
        }
        let (analog, logic, guess) = (self.analog.clone(), self.logic.clone(), self.guess.clone());
        let (next, since) = (self.stride.next, self.stride.since);
        let mut look = |h: f64| {
            self.stride.left = self.stride.left.saturating_sub(1);
            self.offset = start + h - 1e-9;
            let v = self.solve(pins, h, None, 0.5, &guess).1.v;
            let jumps = self.analog.jumped(&analog) || (!self.logic.is_empty() && self.logic.state() != logic.state());
            (self.analog, self.logic) = (analog.clone(), logic.clone());
            let scale = v.iter().fold(1f64, |m, v| m.max(v.abs()));
            let moved = self.circuit.parts.iter().filter(|p| p.kind == Kind::Capacitor).map(|p| {
                let old = self.capacitors.get(&(p.id, 0)).copied().unwrap_or(0.);
                (volt(&v, self.n(p, "+")) - volt(&v, self.n(p, "-")) - old).abs()
            }).fold(0., f64::max);
            // The amps that a coil takes make sense against those it had or gets, down to a milliamp.
            let turned = self.circuit.parts.iter().filter(|p| p.kind == Kind::Coil).map(|p| {
                let (volts, ohms) = self.coil(p, h);
                let (old, new) = (self.coils.get(&p.id).copied().unwrap_or(0.), (volt(&v, self.n(p, "1")) - volt(&v, self.n(p, "2")) - volts) / ohms);
                (new - old).abs() / old.abs().max(new.abs()).max(1e-3)
            }).fold(0., f64::max);
            (jumps, (moved / scale / 0.08).max(turned / 0.15))
        };
        let mut h = if next > 0. { next.max(SMALLEST).min(room) } else { room };
        loop {
            // Without a sliver at the end.
            if room - h < SMALLEST {
                h = room;
            }
            let (jumps, moved) = look(h);
            if moved > 1.3 && h > 10. * SMALLEST {
                h = (h / moved.clamp(1.5, 20.)).max(SMALLEST);
                continue;
            }
            if jumps {
                let exact = (since * 1e-3).clamp(SMALLEST, 1e-5);
                let (mut from, mut until) = (0., h);
                while until - from > exact {
                    let middle = (from + until) / 2.;
                    if look(middle).0 { until = middle } else { from = middle }
                }
                self.stride.next = h;
                if from == 0. {
                    self.stride.since = 0.;
                    self.stride.amps.clear();
                    self.stride.volts.clear();
                    return if until >= room - 1e-10 { to } else { start + until };
                }
                self.stride.due = Some(until - from);
                return start + from;
            }
            // A step that only ends at the end of the piece says little.
            self.stride.next = (h * (0.8 / moved.max(0.1)).min(3.)).min(dt).max(if h == room { next } else { 0. });
            return if h == room { to } else { start + h };
        }
    }

    /// Advances everything at once, with signal generators as they are at `offset`.
    fn advance_all(&mut self, pins: &BTreeMap<u8, Pin>, dt: f64) -> (Frame, Sensed) {
        // A level shifter only passes the steps on while it has power and is enabled.
        if !self.steppers.is_empty() && !self.logic.is_empty() {
            self.wire_steppers();
        }
        // Within a PWM period the circuit only changes when some pin switches,
        // so one solve per stretch gives exact averages.
        let mut cuts: Vec<f64> = pins
            .values()
            .filter_map(|p| if let Pin::Drive { duty, .. } = p { Some(*duty) } else { None })
            .filter(|d| (0.002..0.998).contains(d))
            .collect();
        cuts.extend([0., 1.]);
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 0.002);

        // While something switches, motors need their inductance, in short steps.
        let hz = pins.values().filter_map(|p| match p {
            Pin::Drive { duty, hz } if (0.002..0.998).contains(duty) => Some(*hz),
            _ => None,
        });
        let period = hz.reduce(f64::max).filter(|_| self.has_motor || !self.coils.is_empty()).map(|hz| 1. / hz.max(1.));
        let swings = period.filter(|_| !self.coils.is_empty());
        if let Some(t) = period {
            // Behind a single switch the current may stop at any moment, which needs a closer look.
            let widest = self.circuit.parts.iter().filter(|p| motor::is_dc(p.kind) && !self.bridged(p)).map(|p| {
                let m = self.motors.get(&p.id).copied().unwrap_or_default();
                (0.2 * m.henry / m.ohms / t).clamp(0.08, 0.34)
            }).fold(if swings.is_some() { 0.08 } else { 0.34 }, f64::min);
            let long: Vec<(f64, f64)> = cuts.windows(2).map(|w| (w[0], w[1])).collect();
            for (a, b) in long {
                let parts = ((b - a) / widest).ceil() as i32;
                cuts.extend((1..parts).map(|k| a + (b - a) * k as f64 / parts as f64));
            }
            cuts.sort_by(f64::total_cmp);
        }

        let held = swings.map(|t| {
            (self.stride.fine, self.stride.middle) = (true, true);
            let held = self.envelope(pins, &cuts, t, dt);
            self.peaks.clear();
            held
        });

        let mut average = Vec::new();
        let mut amps: HashMap<u32, f64> = HashMap::new();
        let mut pin_amps: BTreeMap<u8, f64> = BTreeMap::new();
        let mut rail_amps = 0.;
        let (mut given, inner) = (0., self.board_supply().0);
        let (five, high) = (self.five(), self.high());
        let (mut settled, mut restless) = (true, None);
        // A tick spans many periods, so only the steady one matters. Repeating finds it.
        for _ in 0..if period.is_some() && swings.is_none() { 3 } else { 1 } {
            let first = self.windings.clone();
            (average, amps, pin_amps, rail_amps, given) = (Vec::new(), HashMap::new(), BTreeMap::new(), 0., 0.);
            self.logic.unload();
            self.analog.unload();
            for w in cuts.windows(2) {
                let (span, middle) = (w[1] - w[0], (w[0] + w[1]) / 2.);
                let h = period.map(|t| t * span);
                let guess = std::mem::take(&mut self.guess);
                let (els, s) = self.solve(pins, h.filter(|_| swings.is_some()).unwrap_or(dt), h, middle, &guess);
                self.linear = linear(&els);
                average.resize(s.v.len(), 0.);
                settled &= s.settled;
                self.logic.weigh(&s.v, span);
                self.analog.weigh(&s.v, span);
                restless = restless.or(self.logic.restless).or(self.analog.restless);
                for (a, v) in average.iter_mut().zip(&s.v) {
                    *a += v * span;
                }
                for (g, net) in &self.pads.gpio {
                    let node = self.node[*net];
                    if let Some(Pin::Drive { duty, .. }) = pins.get(g)
                        && node != NONE
                    {
                        let i = (if middle < *duty { high } else { 0. } - volt(&s.v, node)) / 30.;
                        let worst = pin_amps.entry(*g).or_default();
                        *worst = worst.max(i.abs());
                        given += i.max(0.) * span;
                    }
                }
                if let Some(n) = self.pads.v3.map(|n| self.node[n]).filter(|n| *n != NONE && self.feed != Feed::V3) {
                    given += (inner - volt(&s.v, n)) / 0.15 * span;
                }
                if let Some(n) = self.pads.v5.map(|n| self.node[n]).filter(|_| self.feed == Feed::Usb) {
                    rail_amps += (5. - volt(&s.v, n)) / 0.15 * span;
                }
                if let Some(n) = self.pads.v5.map(|n| self.node[n]).filter(|_| self.feed == Feed::Vin) {
                    given += (five - volt(&s.v, n)).max(0.) / 0.15 * span;
                }
                for p in &self.circuit.parts {
                    let across = |a: &str, b: &str| volt(&s.v, self.n(p, a)) - volt(&s.v, self.n(p, b));
                    let (back, ohms) = self.motor(p.id, h);
                    let i = match (p.kind, p.device()) {
                        (Kind::Led, Device::Led { vf, .. }) => {
                            junction(across("A", "K"), 0.01 / (vf / (2. * VT)).exp(), 2. * VT).0
                        }
                        (Kind::Coil, _) => {
                            let (volts, ohms) = self.coil(p, h.unwrap_or(dt));
                            (across("1", "2") - volts) / ohms
                        }
                        (Kind::DcMotor, _) => (across("+", "-") - back) / ohms,
                        (Kind::EncoderMotor, _) => (across("M+", "M-") - back) / ohms,
                        (Kind::Resistor, _) => across("1", "2") / p.value.max(0.1),
                        (Kind::Battery, _) => {
                            let (volts, ohms) = self.cell(p);
                            (volts - across("+", "-")) / ohms
                        }
                        (Kind::Generator, _) => (self.wave(p) - across("OUT", "GND")) / crate::generator::OHMS,
                        (Kind::Buzzer, _) => across("+", "-") / 150.,
                        (Kind::Lcd, _) => lcd::light_amps(across("A", "K")),
                        (Kind::StepperDriver, _) => {
                            let volts = volt(&s.v, self.leg(p, "VMOT")) - volt(&s.v, self.leg(p, "GND"));
                            let on = self.states.get(&p.id).is_some_and(|s| s.level > 0.);
                            if on { 5. / volts.max(5.) } else { 0. }
                        }
                        (Kind::Diode, Device::Diode { vf }) => {
                            junction(across("A", "K"), 0.1 / (vf / (1.5 * VT)).exp(), 1.5 * VT).0
                        }
                        (Kind::Regulator, Device::Regulator { volts, drop, amps, .. }) => {
                            let (short, _) = shortfall(&s.v, ["IN", "GND", "OUT"].map(|t| self.n(p, t)), volts, drop);
                            (short / REGULATOR_OHMS).clamp(0., amps)
                        }
                        (Kind::NMosfet | Kind::PMosfet, Device::Mosfet { vth, k }) => {
                            let sign = if p.kind == Kind::NMosfet { 1. } else { -1. };
                            fet_amps(across("G", "S"), across("D", "S"), vth, k, sign)
                        }
                        (Kind::NJfet | Kind::PJfet, Device::Jfet { idss, vp }) => {
                            let sign = if p.kind == Kind::NJfet { 1. } else { -1. };
                            fet_amps(across("G", "S"), across("D", "S"), -vp, 2. * idss / (vp * vp), sign)
                        }
                        // Whatever the emitter resistor and base leave: read at the collector.
                        (Kind::Npn | Kind::Pnp, _) => collector_amps(&els, &s.v, self.n(p, "C")),
                        _ => 0.,
                    };
                    if matches!(p.kind, Kind::DcMotor | Kind::EncoderMotor) && swings.is_none() {
                        let from = self.windings.get(&p.id).copied().unwrap_or(0.);
                        let end = h.map_or(i, |h| self.wound(p, from, i, h));
                        self.windings.insert(p.id, end);
                    }
                    *amps.entry(p.id).or_default() += i * span;
                }
                if let Some(t) = swings {
                    self.settle(&s.v, t * span);
                }
                self.guess = s.v;
            }
            // Between periods the current closes in on its steady value by a known
            // factor, so jump there. A current that stopped within the period is steady.
            if let Some(t) = period.filter(|_| swings.is_none()) {
                for (id, end) in &mut self.windings {
                    let m = self.motors.get(id).copied().unwrap_or_default();
                    let step = 1. - lag(&m, t).1;
                    let start = first.get(id).copied().unwrap_or(0.);
                    let steady = start + (*end - start) / step;
                    if end.abs() > 1e-3 && steady * *end > 0. {
                        *end = steady;
                    }
                }
            }
        }

        let mut frame = Frame::default();
        if !settled {
            frame.alerts.push((0, "The solver could not settle this circuit, so readings may be wrong. Look for shorted parts.".into()));
        }
        let board_id = self.circuit.board_part().map_or(0, |b| b.id);
        for (g, i) in &pin_amps {
            let most = self.board.chip.pin_milliamps();
            if *i > most / 1000. {
                frame.alerts.push((board_id, format!("{} is overloaded at {:.0} mA. The limit is {most} mA.", self.board.pin(*g), i * 1000.)));
            }
        }
        if rail_amps > 0.9 {
            frame.alerts.push((board_id, format!("The 5V pin supplies {rail_amps:.1} A. USB gives about 0.5 A, so a real board would reset.")));
        }
        self.given = given;
        if let Some(n) = match self.feed { Feed::Usb => None, Feed::V5 => self.pads.v5, Feed::V3 => self.pads.v3, Feed::Vin => self.pads.vin } {
            self.fed = volt(&average, self.node[n]);
            let volts = if self.feed == Feed::V3 { self.fed } else if self.board.chip.volts() > 4. { self.high() } else { self.board_supply().0 };
            if volts < power::LEAST && self.time > 0.1 {
                let pin = match self.feed { Feed::V5 => "5V", Feed::Vin => "VIN", _ => "3V3" };
                frame.alerts.push((board_id, format!("The board gets only {:.1} V at its {pin} pin, so the {} would reset.", self.fed.max(0.), self.board.brain())));
            }
        }
        for (g, net) in &self.pads.gpio {
            let v = volt(&average, self.node[*net]);
            let (logic, name) = (self.board.chip.volts(), self.board.pin(*g));
            if v > logic + 0.4 {
                frame.alerts.push((board_id, format!("{name} is at {v:.1} V. {} pins tolerate {logic} V.", self.board.brain())));
            }
            if v < -0.5 {
                frame.alerts.push((board_id, format!("{name} is at {v:.1} V, below ground, which destroys the chip.")));
            }
            frame.gpio.insert(*g, v);
        }

        self.ringing = if restless.is_some() { self.ringing + dt } else { 0. };
        if let Some(part) = restless.filter(|_| self.ringing > 0.3) {
            let gates = self.circuit.part(part).is_some_and(|p| p.kind == Kind::Gates);
            frame.alerts.push((part, if gates { "The outputs of these gates come back to their own inputs so that they never rest. On a real board they change millions of times a second, or stay half way.".into() } else { "The outputs of this chip come back to its own inputs so that they never rest. A resistor from the output to the + input makes it switch cleanly.".into() }));
        }
        self.logic.rest(|g| matches!(pins.get(&g), Some(Pin::Drive { .. } | Pin::Volts(_))));

        self.time += dt;
        self.charge(&average);
        let mut sensed = Sensed { gpio: frame.gpio.clone(), ..Default::default() };
        let parts = std::mem::take(&mut self.circuit.parts);
        for p in &parts {
            self.advance(p, pins, &average, amps.get(&p.id).copied().unwrap_or(0.), dt, &mut frame, &mut sensed);
        }
        self.circuit.parts = parts;
        if let Some((all, x)) = held {
            (self.stride.fine, self.stride.middle) = (false, false);
            self.store(&all, &x);
        }
        let takes = self.board_supply().1 + rail_amps.max(0.);
        let level = match self.sleep { Sleep::Awake => 1., Sleep::Light => 0.5, Sleep::Deep => 0. };
        if board_id > 0 {
            self.states.insert(board_id, PartState { level, amps: takes as f32, volts: self.fed as f32, ..PartState::default() });
        }
        frame.parts = self.states.clone();
        frame.onboard = match self.board.led {
            Led::Plain { gpio, active_low } => match pins.get(&gpio) {
                Some(Pin::Drive { duty, .. }) => if active_low { 1. - *duty as f32 } else { *duty as f32 },
                _ => 0.,
            },
            _ => 0.,
        };
        (frame, sensed)
    }

    #[allow(clippy::too_many_arguments)]
    fn advance(&mut self, p: &Part, pins: &BTreeMap<u8, Pin>, v: &[f64], amps: f64, dt: f64, frame: &mut Frame, sensed: &mut Sensed) {
        let across = |w: &Self, a: &str, b: &str| volt(v, w.n(p, a)) - volt(v, w.n(p, b));
        let mut s = self.states.get(&p.id).copied().unwrap_or_default();
        s.amps = amps as f32;
        // The pulse length on a signal wire, as servos and ESCs read it.
        let pulse = |w: &Self| {
            let g = w.driver_of(w.n(p, "SIG"))?;
            match pins.get(&g) {
                Some(Pin::Drive { duty, hz }) if (30. ..=500.).contains(hz) => {
                    Some(duty / hz * 1e6).filter(|us| (400. ..=2600.).contains(us))
                }
                _ => None,
            }
        };
        match p.kind {
            Kind::Own(own) => {
                let nodes = self.nodes_of(p, own);
                let ground = own.power.as_ref().map_or(0., |w| volt(v, nodes[w.minus]));
                let shown = Shown { volts: nodes.iter().map(|n| volt(v, *n) - ground).collect(), registers: self.registers.get(&p.id).cloned().unwrap_or_default(), time: self.time };
                if let Some(w) = &own.power {
                    s.volts = shown.volts[w.plus] as f32;
                    if shown.volts[w.plus] > w.most * 1.02 {
                        frame.alerts.push((p.id, format!("{:.1} V is too much for this part. It takes {} V at most.", s.volts, w.most)));
                    } else if s.volts < -0.5 {
                        frame.alerts.push((p.id, "The power of this part is the wrong way round, which destroys it.".into()));
                    }
                }
                s.level = own.powered(&shown) as u8 as f32;
                let dials = own::settings(p);
                let values = shown.values(&dials);
                // In the first moment nothing has its voltage yet.
                let said = own.warnings.iter().filter(|w| self.time > 0.05 && w.0.holds(&values)).map(|w| (p.id, w.1.show(&values)));
                frame.alerts.extend(said);
                if let (Some(torque), Some(rotor)) = (self.blocks.torque(p.id), own.verilog.as_ref().and_then(|v| v.rotor(p))) {
                    s.torque = torque as f32;
                    let turn = std::f64::consts::TAU / 60.;
                    let speed = s.rpm as f64 * turn;
                    let friction = if speed.abs() > 0.05 { rotor.drag * speed.signum() } else { torque.clamp(-rotor.drag, rotor.drag) };
                    let next = speed + (torque - friction) * dt / rotor.inertia;
                    s.rpm = match self.shafts.get(&p.id) {
                        _ if self.stuck.contains(&p.id) => 0.,
                        // The wheel on it has its own weight and friction.
                        Some(given) => *given,
                        None if speed != 0. && next.signum() != speed.signum() && torque.abs() < rotor.drag => 0.,
                        None => next / turn,
                    } as f32;
                    s.angle = (s.angle + s.rpm * 6. * dt as f32).rem_euclid(360.);
                }
                let shown = Arc::new(shown);
                self.shown.insert(p.id, shown.clone());
                frame.own.insert(p.id, shown);
            }
            Kind::Led => {
                s.volts = across(self, "A", "K") as f32;
                s.level = if s.burnt { 0. } else { ((amps / 0.02).clamp(0., 1.) as f32).powf(0.6) };
                let hot = self.fraction.entry(p.id).or_default();
                *hot = if amps > 0.05 { *hot + dt } else { 0. };
                if *hot > 0.3 {
                    s.burnt = true;
                }
                if s.burnt {
                    frame.alerts.push((p.id, "This LED burned out from too much current. Add a resistor and restart the simulation.".into()));
                }
            }
            Kind::Buzzer => {
                s.volts = across(self, "+", "-") as f32;
                s.level = (s.volts.abs() / 3.3).clamp(0., 1.);
            }
            Kind::Resistor => {
                s.volts = across(self, "1", "2") as f32;
                let watts = (s.volts * s.volts) as f64 / p.value.max(0.1);
                if watts > 0.5 {
                    frame.alerts.push((p.id, format!("This resistor dissipates {watts:.1} W. A common one takes 0.25 W.")));
                }
            }
            Kind::Capacitor => {
                let across = across(self, "+", "-");
                s.volts = across as f32;
                self.capacitors.insert((p.id, 0), across);
            }
            Kind::Generator => s.volts = across(self, "OUT", "GND") as f32,
            Kind::Coil => {
                s.volts = across(self, "1", "2") as f32;
                let (most, volts) = self.peaks.get(&p.id).copied().unwrap_or_default();
                let limit = p.dials().get(1).map_or(1., |d| d.1);
                if volts > 60. {
                    frame.alerts.push((p.id, format!("This coil makes {} V when its current is cut off, which destroys the part that switches it. Put a diode across the coil, or to where the current can go on.", if volts > 1000. { "over 1000".into() } else { format!("{volts:.0}") })));
                } else if most > limit {
                    frame.alerts.push((p.id, format!("This coil gets up to {most:.2} A and is made for {limit} A. A real one saturates there, and the current runs away.")));
                }
            }
            Kind::Battery => {
                s.volts = across(self, "+", "-") as f32;
                let used = self.used.entry(p.id).or_default();
                // One that is charged gets no fuller than full.
                *used = ((used.0 + amps * dt).max(0.), used.1 + dt);
                let (mean, time, left) = (used.0 / used.1.max(1e-9), used.1, self.left(p));
                s.level = (left / Self::holds(p)).clamp(0., 1.) as f32;
                s.angle = if time > 1. && mean > 1e-7 { (left.max(0.) / mean / 3600.) as f32 } else { 0. };
                if left <= 0. && self.weak.get(&p.id).is_none_or(|w| *w > 0.) {
                    frame.alerts.push((p.id, "This battery is empty.".into()));
                }
            }
            Kind::DcMotor | Kind::EncoderMotor => {
                s.volts = if p.kind == Kind::DcMotor { across(self, "+", "-") } else { across(self, "M+", "M-") } as f32;
                // Torque in rpm it could sustain, less friction.
                let m = self.motors.get(&p.id).copied().unwrap_or_default();
                let (drive, drag) = (m.holds(amps), m.holds(m.idle));
                let rpm = s.rpm as f64;
                let friction = if rpm.abs() > 0.5 { drag * rpm.signum() } else { drive.clamp(-drag, drag) };
                let next = rpm + (drive - friction) * dt / m.spin_up;
                s.rpm = match self.shafts.get(&p.id) {
                    _ if self.stuck.contains(&p.id) => 0.,
                    // The wheel on it has its own weight and friction.
                    Some(given) => *given,
                    None if rpm != 0. && next.signum() != rpm.signum() && drive.abs() < drag => 0.,
                    None => next,
                } as f32;
                s.angle = (s.angle + s.rpm * 6. * dt as f32).rem_euclid(360.);
                if s.volts.abs() > 12. {
                    frame.alerts.push((p.id, format!("{:.0} V is too much for this 6 V motor.", s.volts.abs())));
                }
                if p.kind == Kind::EncoderMotor && across(self, "VCC", "GND") > 2.5 {
                    let total = self.fraction.get(&p.id).copied().unwrap_or(0.) + s.rpm as f64 / 60. * m.counts * dt;
                    self.fraction.insert(p.id, total.fract());
                    if let (Some(a), Some(b)) = (self.gpio_at(self.n(p, "A")), self.gpio_at(self.n(p, "B")))
                        && total.trunc() != 0.
                    {
                        sensed.encoders.push((a, b, total.trunc() as i32));
                    }
                }
            }
            Kind::Servo => {
                s.volts = across(self, "V+", "GND") as f32;
                s.level = 0.;
                if s.volts > 4. && s.volts < 7.5
                    && let Some(us) = pulse(self)
                {
                    let target = ((us - 500.) / 2000. * 180.).clamp(0., 180.) as f32;
                    let most = 500. * dt as f32; // 60 degrees in 0.12 s
                    let most = if self.stuck.contains(&p.id) { 0. } else { most };
                    let change = (target - s.angle).clamp(-most, most);
                    s.level = if change.abs() > 0.5 { 1. } else { 0. };
                    s.angle += change;
                } else if s.volts >= 7.5 {
                    frame.alerts.push((p.id, format!("{:.1} V is too much for this servo. It takes 4.8 to 6 V.", s.volts)));
                }
            }
            Kind::Esc => {
                s.volts = across(self, "BAT+", "BAT-") as f32;
                let us = pulse(self).filter(|_| s.volts > 6.);
                // Real ESCs refuse to start until they have seen zero throttle.
                let armed = self.fraction.entry(p.id).or_default();
                *armed = match us {
                    None => 0.,
                    Some(us) if us < 1080. => *armed + dt,
                    Some(_) if *armed < 1. => 0.,
                    Some(_) => *armed,
                };
                let throttle = us.map_or(0., |us| ((us - 1050.) / 950.).clamp(0., 1.));
                if throttle > 0. && *armed < 1. {
                    frame.alerts.push((p.id, "The ESC is not armed. Send 1000 µs for a second before any throttle.".into()));
                }
                s.level = if *armed >= 1. { throttle as f32 } else { 0. };
            }
            Kind::Brushless => {
                let phases = [self.n(p, "U"), self.n(p, "V"), self.n(p, "W")];
                let esc = self.circuit_esc(&phases);
                let target = esc.map_or(0., |(level, volts, direction)| level * volts * p.value as f32 * 0.8 * direction);
                s.rpm += (target - s.rpm) * (dt as f32 / 0.15).min(1.);
                if self.stuck.contains(&p.id) {
                    s.rpm = 0.;
                }
                s.angle = (s.angle + s.rpm * 6. * dt as f32).rem_euclid(360.);
            }
            Kind::Ultrasonic => {
                s.volts = across(self, "VCC", "GND") as f32;
                if s.volts > 4. && let Some(trigger) = self.gpio_at(self.n(p, "TRIG")) {
                    let echo = self.n(p, "ECHO");
                    // Directly, or through the resistor of a divider.
                    let pin = self.gpio_at(echo).or_else(|| self.through_resistor(echo));
                    if let Some(g) = pin {
                        sensed.echoes.push((g, trigger, (p.value * 58.) as u32));
                    }
                }
            }
            Kind::Stepper => {
                self.tell_lost_steps(p.id, frame);
            }
            Kind::GearedStepper => {
                s.volts = across(self, "VCC", "GND") as f32;
                if s.volts > 13. {
                    frame.alerts.push((p.id, format!("{:.0} V is too much for this 5 V motor.", s.volts)));
                }
                self.tell_lost_steps(p.id, frame);
            }
            Kind::StepperDriver => {
                let Device::Steps { least, most } = p.device() else { return };
                let level = |name: &str| volt(v, self.leg(p, name)) - volt(v, self.leg(p, "GND"));
                let high = |name: &str| level(name) > 2.;
                let volts = level("VMOT");
                let powered = volts > least && (p.model > 0 || level("VDD") > 2.9);
                let awake = powered && level("EN") < 0.8 && high("RST") && high("SLP");
                let size = match (p.model, high("MS1"), high("MS2"), high("MS3")) {
                    (_, false, false, false) => 1.,
                    (_, true, false, false) => 1. / 2.,
                    (_, false, true, false) => 1. / 4.,
                    (_, true, true, false) => 1. / 8.,
                    (0, true, true, true) => 1. / 16.,
                    (0, ..) => 1.,
                    (_, false, false, true) => 1. / 16.,
                    _ => 1. / 32.,
                };
                s.volts = volts as f32;
                s.level = if awake { 1. } else { 0. };
                // The direction, for one whose DIR is wired to a supply.
                s.angle = if high("DIR") { 1. } else { 0. };
                self.drivers.insert(p.id, Driver { awake, size, volts });
                if volts > most {
                    frame.alerts.push((p.id, format!("{volts:.0} V destroys this driver. It takes {most} V at most.")));
                } else if volts < -0.5 {
                    frame.alerts.push((p.id, "VMOT is below GND, which destroys this driver. Its supply is reversed.".into()));
                }
            }
            Kind::Relay => {
                s.volts = across(self, "VCC", "GND") as f32;
                let Device::Relay { low } = p.device() else { return };
                let light = if low { across(self, "VCC", "IN") - 2.9 } else { across(self, "IN", "GND") - 1.2 };
                // It pulls in at three quarters of its 5 V and holds on with much less.
                let enough = if s.level > 0. { 1.5 } else { 3.75 };
                s.level = if light > 0.5 && s.volts > enough { 1. } else { 0. };
                if light > 0.5 && (1.5..3.75).contains(&s.volts) && s.level == 0. {
                    frame.alerts.push((p.id, format!("{:.1} V is too little for this relay's coil. Wire VCC to 5V.", s.volts)));
                }
                if s.volts > 6.5 {
                    frame.alerts.push((p.id, format!("{:.1} V is too much for this 5 V relay module.", s.volts)));
                }
                if let Some(Pin::Drive { duty, .. }) = self.gpio_at(self.n(p, "IN")).and_then(|g| pins.get(&g))
                    && (0.002..0.998).contains(duty)
                {
                    frame.alerts.push((p.id, "A relay is a mechanical switch and cannot follow PWM. Use a MOSFET or a motor driver.".into()));
                }
            }
            Kind::Regulator => {
                let Device::Regulator { volts, drop, most, amps: limit } = p.device() else { return };
                let (input, output) = (across(self, "IN", "GND"), across(self, "OUT", "GND"));
                s.volts = output as f32;
                // It warms up within seconds, and a motor's start is over before that.
                let watts = (s.level as f64 * 2.) + ((input - output) * amps - s.level as f64 * 2.) * (dt / 3.).min(1.);
                s.level = (watts / 2.).max(0.) as f32;
                let long = self.fraction.entry(p.id).or_default();
                *long = if amps > limit * 0.98 { *long + dt } else { 0. };
                if input > most {
                    frame.alerts.push((p.id, format!("{input:.0} V destroys this regulator. It takes {most:.0} V at most.")));
                } else if input < -0.5 {
                    frame.alerts.push((p.id, "IN is below GND, which destroys this regulator. Its supply is reversed.".into()));
                } else if *long > 0.5 {
                    frame.alerts.push((p.id, format!("This regulator gives all it can, {limit} A, and its output drops to {output:.1} V.")));
                } else if input > 1. && input < volts + drop && output < volts - 0.25 {
                    frame.alerts.push((p.id, format!("This regulator needs at least {:.1} V at IN for {volts} V, and gets {input:.1} V.", volts + drop)));
                }
                if watts > 2. {
                    frame.alerts.push((p.id, format!(
                        "This regulator turns {watts:.1} W into heat and would switch itself off. Give it a heat sink, or use a step-down converter.")));
                }
            }
            Kind::LedStrip => {
                s.volts = across(self, "5V", "GND") as f32;
                s.amps = 0.;
                s.level = 0.;
                if s.volts > 5.6 {
                    frame.alerts.push((p.id, format!("{:.1} V destroys these LEDs. They take 5 V.", s.volts)));
                } else if s.volts < -1. {
                    frame.alerts.push((p.id, "5V and GND are swapped, which destroys these LEDs.".into()));
                }
                if let Some(colours) = self.strips.get_mut(&p.id) {
                    if s.volts < crate::strip::LEAST_VOLTS {
                        // They start dark when the power comes back.
                        colours.fill(0);
                    } else {
                        s.amps = (crate::strip::amps(colours) * s.volts as f64 / 5.) as f32;
                        s.level = crate::strip::level(colours);
                    }
                    frame.strips.insert(p.id, std::sync::Arc::new(colours.clone()));
                }
            }
            Kind::Oled | Kind::MotionSensor | Kind::Tft | Kind::LineSensor | Kind::LineArray | Kind::LcdI2c => {
                s.volts = across(self, "VCC", "GND") as f32;
                if s.volts > 5.5 {
                    frame.alerts.push((p.id, format!("{:.1} V destroys this part. It takes 3.3 to 5 V.", s.volts)));
                } else if s.volts < -1. {
                    frame.alerts.push((p.id, "VCC and GND are swapped, which destroys this part.".into()));
                }
                // The I2C and SPI buses set it for their own parts.
                if p.kind == Kind::LineSensor {
                    s.level = if s.volts > 2.5 && across(self, "DO", "GND") < s.volts as f64 / 2. { 1. } else { 0. };
                } else if p.kind == Kind::LineArray {
                    s.level = if s.volts > 2.5 && across(self, "LEDON", "GND") > 1.5 { 1. } else { 0. };
                }
            }
            Kind::Lcd => {
                s.volts = across(self, "VDD", "VSS") as f32;
                if s.volts > 6. {
                    frame.alerts.push((p.id, format!("{:.1} V destroys this display. It takes 5 V.", s.volts)));
                } else if s.volts < -1. {
                    frame.alerts.push((p.id, "VDD and VSS are swapped, which destroys this display.".into()));
                }
                if amps > 0.045 {
                    frame.alerts.push((p.id, format!("The light of this display is overloaded at {:.0} mA. It takes 5 V at most.", amps * 1000.)));
                }
                let Device::Text { columns, rows, .. } = p.device() else { return };
                let powered = s.volts >= lcd::LEAST_VOLTS;
                let pins = lcd::SIGNALS.map(|leg| self.driver_of(self.n(p, leg)));
                let high = lcd::SIGNALS.map(|leg| across(self, leg, "VSS") > 1.5);
                let contrast = across(self, "VDD", "V0");
                let Some(t) = self.texts.iter_mut().find(|t| t.part == p.id) else { return };
                // A level shifter may have been switched on.
                t.pins = pins;
                t.rest(high, powered, dt);
                let text = t.text((columns, rows), contrast, amps);
                (s.level, s.angle) = (text.light, if t.ready() { text.ink } else { -1. });
                if powered {
                    frame.texts.insert(p.id, std::sync::Arc::new(text));
                }
            }
            Kind::Gates | Kind::ShiftRegister => {
                let Device::Logic(chip) = p.device() else { return };
                let (ground, supply) = chip.supply();
                let leg = |leg: usize| volt(v, self.node[self.nets.of(p.id, leg - 1)]);
                s.volts = (leg(supply) - leg(ground)) as f32;
                let ((all, one), (most, whole)) = (self.logic.load(p.id), chip.limits());
                (s.amps, s.angle) = (all as f32, f32::from(self.logic.byte(p.id)));
                if s.volts > 7. {
                    frame.alerts.push((p.id, format!("{:.1} V destroys this chip. It takes {} V at most.", s.volts, chip.most())));
                } else if s.volts < -0.5 {
                    frame.alerts.push((p.id, "VCC is below GND, which destroys this chip. Its supply is reversed.".into()));
                } else if one * 1000. > most {
                    frame.alerts.push((p.id, format!("An output of this chip is overloaded at {:.0} mA. The limit is {most} mA.", one * 1000.)));
                } else if all * 1000. > whole {
                    frame.alerts.push((p.id, format!("The outputs of this chip give {:.0} mA together. It takes {whole} mA at most.", all * 1000.)));
                }
                let reads = |n: usize| self.gpio_at(n).or_else(|| self.through_resistor(n));
                sensed.answers.extend(self.logic.answer(p.id, reads, |n| self.driver_of(n)));
            }
            Kind::OpAmp | Kind::Comparator | Kind::Timer => {
                let Device::Analog(chip) = p.device() else { return };
                let (ground, supply) = chip.supply();
                let leg = |leg: usize| volt(v, self.node[self.nets.of(p.id, leg - 1)]);
                s.volts = (leg(supply) - leg(ground)) as f32;
                let (gives, high) = self.analog.load(p.id);
                s.amps = gives.iter().map(|a| a.abs()).sum::<f64>() as f32;
                s.level = if high { 1. } else { 0. };
                let name = p.model().map_or("chip", |m| m.name.split([' ', ',']).next().unwrap_or("chip"));
                let mut say = |text: String| frame.alerts.push((p.id, text));
                if f64::from(s.volts) > chip.most * 1.1 {
                    say(format!("{:.1} V destroys the {name}. It takes {} V at most.", s.volts, chip.most));
                } else if s.volts < -0.5 {
                    say(format!("VCC is below GND, which destroys the {name}. Its supply is reversed."));
                } else if s.volts > 1. && f64::from(s.volts) < chip.least * 0.95 && self.time > 0.1 {
                    say(format!("The {name} needs {} V and gets {:.1} V, so a real one may not work.", chip.least, s.volts));
                }
                for (i, amps) in gives.iter().enumerate().take(chip.units().len()) {
                    let most = if *amps > 0. { chip.amps.0 } else { chip.amps.1 };
                    if amps.abs() > most {
                        say(format!("Output {} of the {name} is overloaded at {:.0} mA. It {} {:.0} mA at most.", p.terminal_name(chip.units()[i][2] - 1, self.board), amps.abs() * 1000., if *amps > 0. { "gives" } else { "takes" }, most * 1000.));
                    }
                }
                let joined = |t: usize| self.shared.contains(&self.nets.of(p.id, t));
                for u in chip.units().iter().filter(|u| chip.room > 0. && s.volts > 2. && joined(u[2] - 1)) {
                    let (a, b, top) = (leg(u[0]), leg(u[1]), leg(supply) - chip.room);
                    if a.min(b) > top + 0.1 {
                        say(format!("Both inputs of the {name} are above {:.1} V. With {:.1} V of supply one of them has to be lower, or its output means nothing.", top, s.volts));
                    }
                }
                if self.time > 0.5 {
                    for l in self.analog.slack(p.id, v, joined) {
                        say(format!("Nothing pulls output {} of the {name} up, so it is never high. Put 10 kΩ from it to 3V3, or use INPUT_PULLUP.", p.terminal_name(l - 1, self.board)));
                    }
                }
            }
            Kind::LaserSensor => {
                // Its pull-ups follow the supply a step later.
                let fresh = s.volts < 1.;
                s.volts = across(self, "VIN", "GND") as f32;
                if s.volts > 5.5 {
                    frame.alerts.push((p.id, format!("{:.1} V destroys this part. It takes 2.6 to 5.5 V.", s.volts)));
                } else if s.volts < -1. {
                    frame.alerts.push((p.id, "VIN and GND are swapped, which destroys this part.".into()));
                }
                // The I2C bus goes on from here.
                s.level = if s.volts > 2.5 && (fresh || across(self, "XSHUT", "GND") > 1.12) { 1. } else { 0. };
            }
            _ => {}
        }
        self.states.insert(p.id, s);
    }

    /// Hands LED data to the strips on a pin. Each takes what it needs and passes on the rest.
    pub fn light(&mut self, gpio: u8, data: &[u8]) -> bool {
        let Some(net) = self.pads.gpio.get(&gpio) else { return false };
        let mut found = matches!(self.board.led, Led::Rgb(g) if g == gpio);
        let mut wires = vec![(self.node[*net], data)];
        let mut seen = Vec::new();
        while let Some((from, data)) = wires.pop() {
            for p in of_strips(&self.circuit) {
                let to = self.n(p, "DIN");
                if from == NONE || seen.contains(&p.id) || !self.reaches(from, to, 3) {
                    continue;
                }
                found = true;
                seen.push(p.id);
                let powered = self.states.get(&p.id).is_some_and(|s| s.volts >= crate::strip::LEAST_VOLTS);
                if let Some(colours) = self.strips.get_mut(&p.id).filter(|_| powered) {
                    wires.push((self.node[self.nets.of(p.id, 3)], crate::strip::take(colours, data)));
                }
            }
        }
        found
    }

    /// Whether a fast signal gets from one node to another, through resistors and level
    /// shifters. Many people have both before their LED strip.
    fn reaches(&self, from: usize, to: usize, most: usize) -> bool {
        if from == to || most == 0 || to == NONE {
            return from == to;
        }
        self.beside(to).any(|n| self.reaches(from, n, most - 1))
    }

    fn tell_lost_steps(&self, motor: u32, frame: &mut Frame) {
        let Some(s) = self.steppers.iter().find(|s| s.motor == motor) else { return };
        // While a sketch sets one pin after the other this happens for microseconds.
        if s.against > OPPOSED {
            frame.alerts.push((motor, "Opposite coils are on together and pull against each other, so this motor does not turn. The Stepper and AccelStepper libraries want its pins in the order IN1, IN3, IN2, IN4.".into()));
        } else if s.rotor.lost > 0. {
            frame.alerts.push((motor, "This motor cannot keep up and loses steps, so it is not where your code thinks. Step slower, or speed up gradually, as the AccelStepper library does. A very busy computer can cause this in the simulation too.".into()));
        }
    }

    /// The GPIO whose level this node has, directly or through a level shifter.
    fn driver_of(&self, node: usize) -> Option<u8> {
        self.gpio_at(node).or_else(|| self.gpio_at(self.logic.before(node)?))
    }

    /// The pin whose edges arrive here, through resistors and level shifters.
    fn source(&self, node: usize, most: usize) -> Option<u8> {
        if node == NONE {
            return None;
        }
        self.gpio_at(node).or_else(|| self.beside(node).filter(|_| most > 0).find_map(|n| self.source(n, most - 1)))
    }

    /// The nodes from which a fast signal gets here.
    fn beside(&self, to: usize) -> impl Iterator<Item = usize> + '_ {
        let across = self.resistors.iter().filter_map(move |(a, b)| if *a == to { Some(*b) } else if *b == to { Some(*a) } else { None });
        across.chain(self.logic.before(to))
    }

    fn through_resistor(&self, node: usize) -> Option<u8> {
        self.resistors.iter().find_map(|(a, b)| match (*a == node, *b == node) {
            (true, _) => self.gpio_at(*b),
            (_, true) => self.gpio_at(*a),
            _ => None,
        })
    }

    /// Throttle, battery voltage and direction of the ESC wired to all three phases.
    fn circuit_esc(&self, phases: &[usize; 3]) -> Option<(f32, f32, f32)> {
        self.escs.iter().find_map(|(id, out)| {
            let at = |n: usize| out.iter().position(|o| *o == n);
            let order = [at(phases[0])?, at(phases[1])?, at(phases[2])?];
            let state = self.states.get(id)?;
            // Swapping any two phase wires reverses a brushless motor.
            let direction = match order {
                [0, 1, 2] | [1, 2, 0] | [2, 0, 1] => 1.,
                [0, 2, 1] | [2, 1, 0] | [1, 0, 2] => -1.,
                _ => return None,
            };
            Some((state.level, state.volts, direction))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::circuit::End;

    struct Bench {
        c: Circuit,
        b: &'static Board,
        esp: u32,
        pins: BTreeMap<u8, Pin>,
    }
    impl Bench {
        fn new() -> Self {
            let b = by_id("esp32-devkit-v1").unwrap();
            let c = Circuit::new(b);
            let esp = c.board_part().unwrap().id;
            Self { c, b, esp, pins: BTreeMap::new() }
        }
        fn add(&mut self, kind: Kind, model: usize, value: f64) -> u32 {
            let id = self.c.add(kind, 40, 40 + 20 * self.c.parts.len() as i32);
            let p = self.c.part_mut(id).unwrap();
            p.model = model;
            if value > 0. {
                p.value = value;
            }
            id
        }
        fn wire(&mut self, a: (u32, &str), b: (u32, &str)) {
            let e = |(part, n): (u32, &str)| End { part, terminal: self.c.part(part).unwrap().terminal(n, self.b).unwrap() };
            let (a, b) = (e(a), e(b));
            assert!(self.c.connect(a, b, 0));
        }
        fn duty(&mut self, pin: u8, duty: f64) {
            self.pins.insert(pin, Pin::Drive { duty, hz: 1000. });
        }
        fn run(&self, seconds: f64) -> Frame {
            let mut w = World::new(self.c.clone(), self.b);
            let mut f = Frame::default();
            for _ in 0..(seconds / 0.01) as usize {
                f = w.step(&self.pins, 0.01).0;
                assert!(!f.alerts.iter().any(|a| a.1.contains("settle")), "did not converge");
            }
            f
        }
    }

    /// A generator with its ground on the board's.
    fn generator(t: &mut Bench, model: usize, hz: f64, low: f64, high: f64) -> u32 {
        let g = t.add(Kind::Generator, model, hz);
        t.c.part_mut(g).unwrap().set_dial(1, low);
        t.c.part_mut(g).unwrap().set_dial(2, high);
        t.wire((g, "GND"), (t.esp, "GND"));
        g
    }

    #[test]
    fn a_generator_s_wave_passes_a_filter_as_on_paper() {
        // 1 kΩ and 1 µF let 159 Hz through at 71 %, and 10 Hz almost whole.
        for (hz, want) in [(159.15, 0.707), (10., 0.998), (1000., 0.157)] {
            let mut t = Bench::new();
            let (g, r, c) = (generator(&mut t, 0, hz, 0.5, 2.5), t.add(Kind::Resistor, 0, 950.), t.add(Kind::Capacitor, 0, 1.));
            t.wire((g, "OUT"), (r, "1"));
            t.wire((r, "2"), (c, "+"));
            t.wire((c, "-"), (t.esp, "GND"));
            t.wire((c, "+"), (t.esp, "GPIO34"));
            let mut w = World::new(t.c.clone(), t.b);
            let (mut least, mut most, mut sum, steps) = (f64::MAX, f64::MIN, 0., 60);
            for k in 0..steps {
                let (f, s) = w.step(&t.pins, 0.01);
                if k >= 20 {
                    sum += f.gpio[&34];
                    let volts = s.waves.iter().find(|w| w.gpio == 34).unwrap().points.iter().map(|p| p.1);
                    (least, most) = volts.fold((least, most), |(a, b), v| (a.min(v), b.max(v)));
                }
            }
            let share = (most - least) / 2.;
            assert!((share - want).abs() < 0.05 * want + 0.003, "{hz} Hz: {share} instead of {want}");
            assert!((sum / (steps - 20) as f64 - 1.5).abs() < 0.03, "{hz} Hz: on average {sum}");
        }
    }

    #[test]
    fn edges_of_a_generator_come_at_their_times_and_the_scope_sees_the_same() {
        let mut t = Bench::new();
        let g = generator(&mut t, 1, 330., 0., 3.3);
        t.c.part_mut(g).unwrap().set_dial(3, 20.);
        t.wire((g, "OUT"), (t.esp, "GPIO4"));
        let end = End { part: g, terminal: 0 };
        let mut w = World::new(t.c.clone(), t.b);
        Engine::set_probes(&mut w, &[end]);
        let (mut told, mut seen) = (Vec::new(), Vec::new());
        for k in 0..50 {
            let start = k as f64 * 0.01;
            let (_, s) = w.step(&t.pins, 0.01);
            told.extend(s.waves.iter().flat_map(|w| w.edges.iter().skip(1).map(|e| (start + e.0 * 0.01, e.1))));
            // One step later, as the sketch reports it.
            let trace = w.trace(&t.pins, &[], 0.01);
            seen.extend(trace.windows(2).filter(|w| (w[0].volts[0].unwrap() > 1.5) != (w[1].volts[0].unwrap() > 1.5)).map(|w| (start - 0.01 + w[1].at, w[1].volts[0].unwrap() > 1.5)));
        }
        let ups: Vec<f64> = told.iter().filter(|e| e.1).map(|e| e.0).collect();
        assert!((164..=166).contains(&ups.len()), "{}", ups.len());
        assert!(ups.windows(2).all(|w| (w[1] - w[0] - 1. / 330.).abs() < 3e-6), "{ups:?}");
        assert!(told.windows(2).filter(|w| w[0].1).all(|w| (w[1].0 - w[0].0 - 0.2 / 330.).abs() < 3e-6));
        for (at, up) in seen.iter().filter(|e| e.0 > 0.) {
            assert!(told.iter().any(|t| t.1 == *up && (t.0 - at).abs() < 1e-5), "the scope shows an edge at {at} that the sketch did not get");
        }
        assert!(seen.len() > 300, "{}", seen.len());
    }

    #[test]
    fn a_generator_lights_leds_and_warns_of_too_many_volts() {
        let mut t = Bench::new();
        let (g, r, l) = (generator(&mut t, 1, 500., 0., 5.), t.add(Kind::Resistor, 0, 220.), t.add(Kind::Led, 0, 0.));
        t.wire((g, "OUT"), (r, "1"));
        t.wire((r, "2"), (l, "A"));
        t.wire((l, "K"), (t.esp, "GND"));
        let mean = t.run(0.3).parts[&l].amps;
        t.c.part_mut(g).unwrap().set_dial(3, 25.);
        let quarter = t.run(0.3).parts[&l].amps;
        assert!((mean / quarter - 2.).abs() < 0.1, "{mean} {quarter}");
        assert!((0.004..0.007).contains(&mean), "{mean}");
        t.wire((g, "OUT"), (t.esp, "GPIO4"));
        let f = t.run(0.1);
        assert_eq!(f.alerts.iter().filter(|a| a.1.contains("tolerate 3.3 V")).count(), 1, "{:?}", f.alerts);
        t.c.part_mut(g).unwrap().set_dial(1, -5.);
        assert!(t.run(0.1).alerts.iter().any(|a| a.1.contains("below ground")));
    }

    #[test]
    fn led_current_follows_ohms_law_and_pwm() {
        let mut t = Bench::new();
        let (r, l) = (t.add(Kind::Resistor, 0, 220.), t.add(Kind::Led, 0, 0.));
        t.wire((t.esp, "GPIO4"), (r, "1"));
        t.wire((r, "2"), (l, "A"));
        t.wire((l, "K"), (t.esp, "GND"));
        t.duty(4, 1.);
        let full = t.run(0.1).parts[&l].amps;
        // (3.3 - about 1.9) / (220 + 30)
        assert!((0.0048..0.0065).contains(&full), "{full}");
        t.duty(4, 0.5);
        assert!((t.run(0.1).parts[&l].amps / full - 0.5).abs() < 0.01);
    }

    /// A logic chip with its supply from this pin of the board.
    fn chip(t: &mut Bench, kind: Kind, model: usize, supply: &str) -> u32 {
        let p = t.add(kind, model, 0.);
        t.wire((p, "VCC"), (t.esp, supply));
        t.wire((p, "GND"), (t.esp, "GND"));
        p
    }
    const HIGH: Pin = Pin::Drive { duty: 1., hz: 1000. };
    const LOW: Pin = Pin::Drive { duty: 0., hz: 1000. };

    #[test]
    fn gates_drive_leds_and_each_other() {
        // An AND made of two NANDs, and a lamp at the end.
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::Gates, 0, "3V3");
        let (r, l) = (t.add(Kind::Resistor, 0, 220.), t.add(Kind::Led, 0, 0.));
        for (a, z) in [((p, "1A"), (t.esp, "GPIO4")), ((p, "1B"), (t.esp, "GPIO5")), ((p, "1Y"), (p, "2A")), ((p, "1Y"), (p, "2B")),
            ((p, "2Y"), (r, "1")), ((r, "2"), (l, "A")), ((l, "K"), (t.esp, "GND")), ((p, "1Y"), (t.esp, "GPIO16"))] {
            t.wire(a, z);
        }
        for i in 0..4 {
            t.pins.insert(4, if i & 1 == 1 { HIGH } else { LOW });
            t.pins.insert(5, if i & 2 == 2 { HIGH } else { LOW });
            // Both gates within one step.
            let f = t.run(0.01);
            assert_eq!(f.parts[&l].amps > 0.003, i == 3, "{i}");
            assert_eq!(f.gpio[&16] < 0.1, i == 3, "{i}");
        }
        // PWM goes through them.
        t.duty(4, 0.25);
        let f = t.run(0.05);
        assert!((f.gpio[&16] - 3.3 * 0.75).abs() < 0.05, "{}", f.gpio[&16]);
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
    }

    #[test]
    fn a_level_shifter_reaches_five_volts() {
        let mut t = Bench::new();
        let (p, s) = (chip(&mut t, Kind::Gates, 7, "5V"), t.add(Kind::Servo, 0, 0.));
        for (a, z) in [((p, "1A"), (t.esp, "GPIO4")), ((p, "1OE"), (t.esp, "GND")), ((p, "1Y"), (s, "SIG")), ((s, "V+"), (t.esp, "5V")), ((s, "GND"), (t.esp, "GND"))] {
            t.wire(a, z);
        }
        t.pins.insert(4, HIGH);
        let mut w = World::new(t.c.clone(), t.b);
        w.step(&t.pins, 0.01);
        let y = w.n(w.circuit.part(p).unwrap(), "1Y");
        assert!(w.guess[y] > 4.8, "{}", w.guess[y]);
        // A servo behind it still knows its pulses.
        t.pins.insert(4, Pin::Drive { duty: 1500. / 20000., hz: 50. });
        assert!((t.run(1.).parts[&s].angle - 90.).abs() < 1.);
    }

    fn volts_at(f: &Frame, pin: u8) -> f64 {
        f.gpio[&pin]
    }

    #[test]
    fn op_amps_amplify_and_stop_at_their_supplies() {
        // A quarter of 3.3 V, times 1, 2 and 10.
        for (model, supply, rf, want) in [(1, "3V3", 0., 0.825), (1, "3V3", 1e4, 1.65), (1, "3V3", 9e4, 3.27), (0, "3V3", 1e4, 1.65), (0, "3V3", 9e4, 1.95), (0, "5V", 9e4, 3.66)] {
            let mut t = Bench::new();
            let p = chip(&mut t, Kind::OpAmp, model, supply);
            let (a, b) = (t.add(Kind::Resistor, 0, 3e4), t.add(Kind::Resistor, 0, 1e4));
            t.wire((a, "1"), (t.esp, "3V3"));
            t.wire((a, "2"), (p, "1IN+"));
            t.wire((b, "1"), (p, "1IN+"));
            t.wire((b, "2"), (t.esp, "GND"));
            if rf > 0. {
                let (f, g) = (t.add(Kind::Resistor, 0, rf), t.add(Kind::Resistor, 0, 1e4));
                t.wire((f, "1"), (p, "1OUT"));
                t.wire((f, "2"), (p, "1IN-"));
                t.wire((g, "1"), (p, "1IN-"));
                t.wire((g, "2"), (t.esp, "GND"));
            } else {
                t.wire((p, "1OUT"), (p, "1IN-"));
            }
            t.wire((p, "1OUT"), (t.esp, "GPIO34"));
            let v = volts_at(&t.run(0.1), 34);
            assert!((v - want).abs() < 0.06, "model {model} on {supply}, {rf} ohms: {v} and not {want}");
        }
    }

    /// An op-amp with a diode in its feedback, a load, and a turning amplifier around half the supply.
    #[test]
    fn op_amps_work_with_diodes_and_transistors() {
        let mut t = Bench::new();
        let (p, d, q, r, e) = (chip(&mut t, Kind::OpAmp, 1, "5V"), t.add(Kind::Diode, 0, 0.), t.add(Kind::Npn, 0, 0.), t.add(Kind::Resistor, 0, 1e4), t.add(Kind::Resistor, 0, 100.));
        // A diode without its voltage.
        for (a, b) in [((p, "1IN+"), (t.esp, "3V3")), ((p, "1OUT"), (d, "A")), ((d, "K"), (p, "1IN-")), ((d, "K"), (r, "1")), ((r, "2"), (t.esp, "GND")), ((d, "K"), (t.esp, "GPIO34")),
            // A current of 10 mA per volt.
            ((p, "2IN+"), (t.esp, "GPIO25")), ((p, "2OUT"), (q, "B")), ((q, "E"), (p, "2IN-")), ((q, "E"), (e, "1")), ((e, "2"), (t.esp, "GND")), ((q, "C"), (t.esp, "5V"))] {
            t.wire(a, b);
        }
        t.pins.insert(25, Pin::Volts(1.));
        let f = t.run(0.1);
        assert!((volts_at(&f, 34) - 3.3).abs() < 0.01, "{:?}", f.gpio);
        assert!((f.parts[&q].amps - 0.01).abs() < 0.0003, "{:?} {:?}", f.parts[&q], f.alerts);
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
    }

    #[test]
    fn a_comparator_needs_a_resistor_and_with_another_it_has_two_thresholds() {
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::Comparator, 0, "5V");
        let [a, b, f] = [1e4, 1e4, 1e4].map(|r| t.add(Kind::Resistor, 0, r));
        for (x, y) in [((p, "1IN-"), (t.esp, "GPIO25")), ((a, "1"), (t.esp, "3V3")), ((a, "2"), (p, "1IN+")), ((b, "1"), (p, "1IN+")), ((b, "2"), (t.esp, "GND")), ((p, "1OUT"), (t.esp, "GPIO34"))] {
            t.wire(x, y);
        }
        t.pins.insert(25, Pin::Volts(0.5));
        let loose = t.run(1.);
        assert!(loose.alerts.iter().any(|a| a.1.contains("pulls output 1OUT")), "{:?}", loose.alerts);
        let up = t.add(Kind::Resistor, 0, 1e3);
        for (x, y) in [((up, "1"), (t.esp, "3V3")), ((up, "2"), (p, "1OUT")), ((f, "1"), (p, "1OUT")), ((f, "2"), (p, "1IN+"))] {
            t.wire(x, y);
        }
        // Thresholds at about a third and two thirds of 3.3 V.
        let mut w = World::new(t.c.clone(), t.b);
        let mut out = Vec::new();
        for v in [0.5, 1.5, 2.0, 2.4, 2.0, 1.5, 0.9] {
            t.pins.insert(25, Pin::Volts(v));
            let (f, _) = (0..3).map(|_| w.step(&t.pins, 0.01)).last().unwrap();
            assert!(f.alerts.is_empty(), "{:?}", f.alerts);
            out.push(f.gpio[&34] > 1.5);
        }
        assert_eq!(out, [true, true, true, false, false, false, true]);
    }

    /// The usual ways to change a voltage with a coil, switched at 50 kHz.
    #[test]
    fn converters_with_coils_give_the_volts_of_their_formulas() {
        // Up from 5 V, and down from 12 V with a load that hangs from the supply, so that the
        // switch is at ground in both.
        for (up, supply, duty, ohms, henry, want) in [(true, 5., 0.5, 100., 220., 9.6), (true, 5., 0.65, 200., 220., 13.8), (false, 12., 0.4, 20., 220., 4.6), (false, 12., 0.7, 20., 220., 8.3)] {
            let mut t = Bench::new();
            let (v, l, q, d, c, r) = (t.add(Kind::Battery, 0, supply), t.add(Kind::Coil, 0, henry), t.add(Kind::NMosfet, 0, 0.), t.add(Kind::Diode, 1, 0.), t.add(Kind::Capacitor, 0, 100.), t.add(Kind::Resistor, 0, ohms));
            t.wire((v, "-"), (t.esp, "GND"));
            t.wire((q, "G"), (t.esp, "GPIO25"));
            t.wire((q, "S"), (t.esp, "GND"));
            if up {
                for (a, b) in [((v, "+"), (l, "1")), ((l, "2"), (q, "D")), ((d, "A"), (q, "D")), ((d, "K"), (c, "+")), ((c, "-"), (t.esp, "GND")), ((r, "1"), (c, "+")), ((r, "2"), (t.esp, "GND"))] {
                    t.wire(a, b);
                }
            } else {
                for (a, b) in [((v, "+"), (c, "+")), ((c, "-"), (l, "1")), ((l, "2"), (q, "D")), ((d, "A"), (q, "D")), ((d, "K"), (v, "+")), ((r, "1"), (c, "+")), ((r, "2"), (c, "-"))] {
                    t.wire(a, b);
                }
            }
            t.c.part_mut(l).unwrap().set_dial(1, 5.);
            t.pins.insert(25, Pin::Drive { duty, hz: 50_000. });
            let began = std::time::Instant::now();
            let f = t.run(0.5);
            let volts = f64::from(f.parts[&c].volts);
            assert!((volts / want - 1.).abs() < 0.04, "{up} {duty}: {volts} V and not {want}, {:?}, {:?}", f.parts[&l], f.alerts);
            // What goes in comes out, but for the losses.
            let share = f64::from(f.parts[&c].volts).powi(2) / ohms / (supply * f64::from(f.parts[&v].amps));
            assert!((0.88..0.99).contains(&share), "{up} {duty}: {share}");
            assert!(f.alerts.iter().all(|a| a.0 == r), "{:?}", f.alerts);
            println!("{up} {duty}: {volts:.2} V, {share:.3}, {:?} for 50 steps", began.elapsed());
        }
    }

    #[test]
    fn a_coil_without_a_diode_is_dangerous() {
        for diode in [false, true] {
            let mut t = Bench::new();
            let (l, q, d) = (t.add(Kind::Coil, 0, 1e4), t.add(Kind::NMosfet, 0, 0.), t.add(Kind::Diode, 0, 0.));
            let r = t.add(Kind::Resistor, 0, 50.);
            for (a, b) in [((r, "1"), (t.esp, "5V")), ((r, "2"), (l, "1")), ((l, "2"), (q, "D")), ((q, "S"), (t.esp, "GND")), ((q, "G"), (t.esp, "GPIO25"))] {
                t.wire(a, b);
            }
            if diode {
                t.wire((d, "A"), (q, "D"));
                t.wire((d, "K"), (t.esp, "5V"));
            }
            let mut w = World::new(t.c.clone(), t.b);
            t.pins.insert(25, HIGH);
            let on = (0..5).map(|_| w.step(&t.pins, 0.01).0).last().unwrap();
            assert!((on.parts[&l].amps - 0.0995).abs() < 0.003, "{:?}", on.parts[&l]);
            assert!(on.alerts.is_empty(), "{:?}", on.alerts);
            t.pins.insert(25, LOW);
            let off: Vec<Frame> = (0..5).map(|_| w.step(&t.pins, 0.01).0).collect();
            assert_eq!(off.iter().any(|f| f.alerts.iter().any(|a| a.1.contains("current is cut off"))), !diode, "{:?}", off[0].alerts);
            assert!(off[4].parts[&l].amps.abs() < 1e-3);
        }
    }

    /// A coil and a capacitor swing at their own frequency, as the scope shows.
    #[test]
    fn a_coil_and_a_capacitor_swing() {
        let mut t = Bench::new();
        let (l, c, r) = (t.add(Kind::Coil, 0, 1e4), t.add(Kind::Capacitor, 0, 1.), t.add(Kind::Resistor, 0, 10.));
        for (a, b) in [((r, "1"), (t.esp, "GPIO25")), ((r, "2"), (l, "1")), ((l, "2"), (c, "+")), ((c, "-"), (t.esp, "GND"))] {
            t.wire(a, b);
        }
        let mut w = World::new(t.c.clone(), t.b);
        w.set_probes(&[End { part: c, terminal: t.c.part(c).unwrap().terminal("+", t.b).unwrap() }]);
        t.pins.insert(25, LOW);
        w.step(&t.pins, 0.01);
        t.pins.insert(25, HIGH);
        w.step(&t.pins, 0.01);
        let seen: Vec<(f64, f64)> = w.trace(&t.pins, &[], 0.01).iter().map(|r| (r.at, r.volts[0].unwrap())).collect();
        // 40.2 ohms with the pin and the coil: a period of 630 us, and 4.6 V at the first top.
        let top = seen.iter().copied().fold((0., 0.), |a, b| if b.1 > a.1 { b } else { a });
        let damp: f64 = 40.2 / 2. / 0.01;
        let own = (1e8 - damp * damp).sqrt();
        let want = 3.3 * (1. + (-damp * std::f64::consts::PI / own).exp());
        assert!((top.1 - want).abs() < 0.12 && (top.0 * own / std::f64::consts::PI - 1.).abs() < 0.05, "{top:?} and not {want} at {}", std::f64::consts::PI / own);
    }

    /// Hertz and the share of the time that a pin is high, by the edges the sketch gets.
    fn rhythm(t: &Bench, pin: u8, seconds: f64) -> (f64, f64, Frame) {
        let mut w = World::new(t.c.clone(), t.b);
        let (mut edges, mut frame) = (Vec::new(), Frame::default());
        for k in 0..(seconds / 0.01) as usize {
            let (f, s) = w.step(&t.pins, 0.01);
            for wave in s.waves.iter().filter(|w| w.gpio == pin) {
                edges.extend(wave.edges.iter().map(|(x, up)| ((k as f64 + x) * 0.01, *up)));
            }
            frame = f;
        }
        edges.dedup_by_key(|e| e.1);
        let ups: Vec<f64> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
        let n = ups.len();
        assert!(n > 3, "{n} edges {:?}", frame.alerts);
        let high: f64 = edges.windows(2).filter(|w| w[0].1 && w[0].0 >= ups[1] && w[0].0 < ups[n - 1]).map(|w| w[1].0 - w[0].0).sum();
        ((n - 2) as f64 / (ups[n - 1] - ups[1]), high / (ups[n - 1] - ups[1]), frame)
    }

    #[test]
    fn a_555_blinks_as_in_its_datasheet() {
        for (model, supply, ra, rb, uf) in [(1, "3V3", 1e4, 47e3, 10.), (1, "3V3", 1e3, 1e4, 0.1), (1, "3V3", 1e3, 1e3, 0.1), (0, "5V", 1e4, 47e3, 1.)] {
            let mut t = Bench::new();
            let (p, a, b, c) = (chip(&mut t, Kind::Timer, model, supply), t.add(Kind::Resistor, 0, ra), t.add(Kind::Resistor, 0, rb), t.add(Kind::Capacitor, 0, uf));
            let (x, y) = (t.add(Kind::Resistor, 0, 1e4), t.add(Kind::Resistor, 0, 2e4));
            for (m, n) in [((p, "RST"), (t.esp, supply)), ((a, "1"), (t.esp, supply)), ((a, "2"), (p, "DIS")), ((b, "1"), (p, "DIS")), ((b, "2"), (p, "THR")), ((p, "THR"), (p, "TRIG")),
                ((c, "+"), (p, "THR")), ((c, "-"), (t.esp, "GND")), ((p, "OUT"), (x, "1")), ((x, "2"), (t.esp, "GPIO34")), ((y, "1"), (t.esp, "GPIO34")), ((y, "2"), (t.esp, "GND"))] {
                t.wire(m, n);
            }
            if supply == "3V3" {
                t.c.part_mut(y).unwrap().value = 1e6;
            }
            let want = 1. / (2f64.ln() * (ra + 2. * rb) * uf * 1e-6);
            let (hz, high, f) = rhythm(&t, 34, (8. / want).max(0.1));
            let share = (ra + rb) / (ra + 2. * rb);
            assert!((hz / want - 1.).abs() < 0.015 && (high - share).abs() < 0.01, "{ra} {rb} {uf}: {hz} Hz and not {want}, {high} and not {share}");
            assert!(f.alerts.is_empty(), "{:?}", f.alerts);
        }
    }

    #[test]
    fn a_555_makes_one_pulse_and_obeys_reset() {
        let mut t = Bench::new();
        let (p, r, c) = (chip(&mut t, Kind::Timer, 1, "3V3"), t.add(Kind::Resistor, 0, 1e5), t.add(Kind::Capacitor, 0, 1.));
        for (m, n) in [((p, "RST"), (t.esp, "GPIO26")), ((p, "TRIG"), (t.esp, "GPIO25")), ((r, "1"), (t.esp, "3V3")), ((r, "2"), (p, "THR")), ((p, "THR"), (p, "DIS")), ((c, "+"), (p, "THR")), ((c, "-"), (t.esp, "GND")), ((p, "OUT"), (t.esp, "GPIO34"))] {
            t.wire(m, n);
        }
        let level = |on: bool| Pin::Drive { duty: f64::from(u8::from(on)), hz: 1000. };
        let mut w = World::new(t.c.clone(), t.b);
        let mut time = |w: &mut World, trig: bool, rst: bool, steps: usize| {
            t.pins.insert(25, level(trig));
            t.pins.insert(26, level(rst));
            (0..steps).map(|_| w.step(&t.pins, 0.01).0.gpio[&34]).sum::<f64>() / 3.3 * 10.
        };
        time(&mut w, true, true, 20);
        assert!(time(&mut w, true, true, 10) < 1.);
        // 1.1 RC is 110 ms.
        let high = time(&mut w, false, true, 1) + time(&mut w, true, true, 30);
        assert!((high - 110.).abs() < 2.5, "{high} ms");
        let high = time(&mut w, false, true, 1) + time(&mut w, true, true, 3);
        assert!(high > 38., "{high}");
        assert!(time(&mut w, true, false, 5) < 1.);
    }

    /// An op-amp that charges a capacitor through its own feedback swings between its thresholds.
    #[test]
    fn an_op_amp_oscillates_and_the_scope_sees_it() {
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::OpAmp, 1, "3V3");
        let [a, b, f, r] = [1e4, 1e4, 1e4, 1e4].map(|r| t.add(Kind::Resistor, 0, r));
        let c = t.add(Kind::Capacitor, 0, 0.1);
        for (x, y) in [((a, "1"), (t.esp, "3V3")), ((a, "2"), (p, "1IN+")), ((b, "1"), (p, "1IN+")), ((b, "2"), (t.esp, "GND")), ((f, "1"), (p, "1OUT")), ((f, "2"), (p, "1IN+")),
            ((r, "1"), (p, "1OUT")), ((r, "2"), (p, "1IN-")), ((c, "+"), (p, "1IN-")), ((c, "-"), (t.esp, "GND")), ((p, "1OUT"), (t.esp, "GPIO34"))] {
            t.wire(x, y);
        }
        let (hz, high, f) = rhythm(&t, 34, 0.2);
        let want = 1. / (2. * 2f64.ln() * 1e-3);
        assert!((hz / want - 1.).abs() < 0.03 && (high - 0.5).abs() < 0.02, "{hz} Hz and not {want}, {high}");
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
        let mut w = World::new(t.c.clone(), t.b);
        let terminal = t.c.part(c).unwrap().terminal("+", t.b).unwrap();
        w.set_probes(&[End { part: c, terminal }]);
        for _ in 0..5 {
            w.step(&t.pins, 0.01);
            w.trace(&t.pins, &[], 0.01);
        }
        w.step(&t.pins, 0.01);
        let seen: Vec<f64> = w.trace(&t.pins, &[], 0.01).iter().map(|r| r.volts[0].unwrap()).collect();
        let (low, top) = (seen.iter().copied().fold(9., f64::min), seen.iter().copied().fold(0., f64::max));
        assert!((low - 1.1).abs() < 0.05 && (top - 2.2).abs() < 0.05 && seen.len() > 50, "{low} to {top} in {}", seen.len());
    }

    #[test]
    fn mistakes_with_analog_chips_are_told() {
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::OpAmp, 0, "3V3");
        for (x, y) in [((p, "1IN+"), (t.esp, "3V3")), ((p, "1IN-"), (t.esp, "3V3")), ((p, "1OUT"), (t.esp, "GPIO34"))] {
            t.wire(x, y);
        }
        assert!(t.run(0.1).alerts.iter().any(|a| a.1.contains("Both inputs of the LM358 are above 1.8 V")));
        let mut t = Bench::new();
        chip(&mut t, Kind::Timer, 0, "3V3");
        assert!(t.run(0.3).alerts.iter().any(|a| a.1.contains("needs 4.5 V")));
        let mut t = Bench::new();
        let (p, l) = (chip(&mut t, Kind::OpAmp, 0, "5V"), t.add(Kind::Resistor, 0, 47.));
        for (x, y) in [((p, "1IN+"), (t.esp, "3V3")), ((p, "1IN-"), (p, "1OUT")), ((p, "1OUT"), (l, "1")), ((l, "2"), (t.esp, "GND"))] {
            t.wire(x, y);
        }
        let f = t.run(0.1);
        assert!(f.alerts.iter().any(|a| a.1.contains("1OUT of the LM358 is overloaded")), "{:?}", f.alerts);
    }

    #[test]
    fn a_text_display_has_contrast_and_light_from_the_circuit() {
        let mut t = Bench::new();
        let (d, pot) = (t.add(Kind::Lcd, 0, 0.), t.add(Kind::Potentiometer, 0, 0.));
        for (a, z) in [((d, "VSS"), (t.esp, "GND")), ((d, "VDD"), (t.esp, "5V")), ((d, "RW"), (t.esp, "GND")), ((d, "V0"), (pot, "W")), ((pot, "1"), (t.esp, "GND")),
            ((pot, "2"), (t.esp, "5V")), ((d, "A"), (t.esp, "GPIO4")), ((d, "K"), (t.esp, "GND")), ((d, "RS"), (t.esp, "GPIO16"))] {
            t.wire(a, z);
        }
        let at = |t: &mut Bench, x: f64| {
            t.c.part_mut(pot).unwrap().value = x;
            t.run(0.1).texts[&d].ink
        };
        assert_eq!((at(&mut t, 0.), at(&mut t, 100.)), (1., 0.));
        let middle = at(&mut t, 30.);
        assert!(middle > 0.2 && middle < 0.9, "{middle}");
        t.duty(4, 1.);
        let f = t.run(0.1);
        let (full, light) = (f.parts[&d].amps, f.texts[&d].light);
        assert!(full > 0.001 && full < 0.005 && light > 0.1, "a pin gives it little: {full} {light}");
        t.duty(4, 0.5);
        assert!((t.run(0.1).parts[&d].amps / full - 0.5).abs() < 0.05, "PWM dims it");
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
        // An input that nobody drives yet is not lifted to 5 V.
        assert!(f.gpio[&16] < 3.4 && f.gpio[&16] > 3., "{}", f.gpio[&16]);
    }

    #[test]
    fn a_latch_of_two_gates_remembers() {
        // Two NORs. GPIO4 sets it and GPIO5 resets it.
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::Gates, 1, "3V3");
        for (a, z) in [((p, "1A"), (t.esp, "GPIO5")), ((p, "2A"), (t.esp, "GPIO4")), ((p, "1Y"), (p, "2B")), ((p, "2Y"), (p, "1B")), ((p, "1Y"), (t.esp, "GPIO16"))] {
            t.wire(a, z);
        }
        let mut w = World::new(t.c.clone(), t.b);
        for (set, reset, want) in [(true, false, Some(true)), (false, false, Some(true)), (false, true, Some(false)), (false, false, Some(false)),
            (true, true, Some(false)), (false, false, None), (true, false, Some(true)), (false, false, Some(true))] {
            let pins = [(4, if set { HIGH } else { LOW }), (5, if reset { HIGH } else { LOW })].into();
            let mut seen = Vec::new();
            for _ in 0..40 {
                let (f, _) = w.step(&pins, 0.01);
                assert!(f.alerts.is_empty(), "{:?}", f.alerts);
                seen.push(f.gpio[&16] > 2.);
            }
            // From the forbidden state it falls to one side and stays there.
            assert!(seen.iter().all(|s| *s == want.unwrap_or(seen[0])), "{set} {reset}: {seen:?}");
        }
    }

    #[test]
    fn a_ring_of_gates_is_explained_and_does_not_hang() {
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::Gates, 2, "3V3");
        for (a, z) in [("1Y", "2A"), ("2Y", "3A"), ("3Y", "1A")] {
            t.wire((p, a), (p, z));
        }
        let f = t.run(1.);
        assert!(f.alerts.iter().any(|a| a.0 == p && a.1.contains("never rest")), "{:?}", f.alerts);
        // An inverter that is joined to itself.
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::Gates, 2, "3V3");
        t.wire((p, "1A"), (p, "1Y"));
        assert!(t.run(1.).alerts.iter().any(|a| a.0 == p));
    }

    #[test]
    fn a_slow_oscillator_swings_between_the_thresholds() {
        let mut t = Bench::new();
        let (p, r, c) = (chip(&mut t, Kind::Gates, 4, "3V3"), t.add(Kind::Resistor, 0, 10_000.), t.add(Kind::Capacitor, 0, 100.));
        for (a, z) in [((p, "1Y"), (r, "1")), ((r, "2"), (p, "1A")), ((c, "+"), (p, "1A")), ((c, "-"), (t.esp, "GND")), ((p, "1Y"), (t.esp, "GPIO16"))] {
            t.wire(a, z);
        }
        let mut w = World::new(t.c.clone(), t.b);
        let mut rises = Vec::new();
        let mut last = true;
        for i in 0..1000 {
            let (f, _) = w.step(&t.pins, 0.01);
            assert!(f.alerts.is_empty(), "{:?}", f.alerts);
            let high = f.gpio[&16] > 1.65;
            if high && !last {
                rises.push(i as f64 * 0.01);
            }
            last = high;
        }
        // RC is one second, and the thresholds are at 0.55 and 0.36 of the supply.
        let want = (0.55f64 / 0.36).ln() + ((1. - 0.36) / (1. - 0.55f64)).ln();
        let period = (rises.last().unwrap() - rises[0]) / (rises.len() - 1) as f64;
        assert!((period - want).abs() < 0.03, "{period} instead of {want}");
    }

    /// The edges of `shiftOut` and a latch, from `start` seconds on.
    fn shifted(bytes: &[u8], start: f64) -> Vec<(f64, u8, Pin)> {
        let mut out = vec![(5, LOW)];
        for bit in bytes.iter().flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 == 1)) {
            out.extend([(23, if bit { HIGH } else { LOW }), (18, HIGH), (18, LOW)]);
        }
        out.push((5, HIGH));
        out.into_iter().enumerate().map(|(i, (g, p))| (start + i as f64 * 1e-6, g, p)).collect()
    }

    fn register(model: usize, supply: &str) -> (Bench, u32) {
        let mut t = Bench::new();
        let p = chip(&mut t, Kind::ShiftRegister, model, supply);
        for (a, z) in [("SRCLR", supply), ("SER", "GPIO23"), ("SRCLK", "GPIO18"), ("RCLK", "GPIO5")] {
            t.wire((p, a), (t.esp, z));
        }
        t.pins = [(23, LOW), (18, LOW), (5, HIGH)].into();
        (t, p)
    }

    #[test]
    fn two_shift_registers_light_sixteen_leds() {
        let (mut t, first) = register(0, "3V3");
        let second = chip(&mut t, Kind::ShiftRegister, 0, "3V3");
        for (a, z) in [("SRCLR", "3V3"), ("SRCLK", "GPIO18"), ("RCLK", "GPIO5"), ("OE", "GPIO4")] {
            t.wire((second, a), (t.esp, z));
        }
        t.wire((first, "OE"), (t.esp, "GND"));
        t.wire((first, "QH'"), (second, "SER"));
        let mut leds = Vec::new();
        for p in [first, second] {
            for q in ["QA", "QB", "QC", "QD", "QE", "QF", "QG", "QH"] {
                let (r, l) = (t.add(Kind::Resistor, 0, 220.), t.add(Kind::Led, 0, 0.));
                t.wire((p, q), (r, "1"));
                t.wire((r, "2"), (l, "A"));
                t.wire((l, "K"), (t.esp, "GND"));
                leds.push(l);
            }
        }
        t.duty(4, 0.25);
        let mut w = World::new(t.c.clone(), t.b);
        assert_eq!(w.listens(), 1 << 23 | 1 << 18 | 1 << 5 | 1 << 4);
        w.step(&t.pins, 0.01);
        w.follow(&shifted(&[0b1100_0101, 0b0011_0110], 0.), 0.01);
        let f = w.step(&t.pins, 0.01).0;
        let lit: String = leds.iter().map(|l| if f.parts[l].amps > 1e-3 { '1' } else { '0' }).collect();
        // The first byte is in the second chip, and QA has the lowest bit.
        assert_eq!(lit, "0110110010100011");
        assert_eq!(f.parts[&first].reading(Kind::ShiftRegister).unwrap(), "A to H: 01101100");
        // OE of the second one has PWM: high for a quarter of the time, so a quarter is missing.
        let share = f.parts[&leds[8]].amps / f.parts[&leds[1]].amps;
        assert!((share - 0.75).abs() < 0.03, "{share}");
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
        // Without the latch nothing changes.
        let mut edges = shifted(&[0xff, 0xff], 0.);
        edges.pop();
        w.follow(&edges, 0.01);
        assert_eq!(w.logic.byte(first), 0b0011_0110);
    }

    #[test]
    fn an_output_without_a_resistor_is_overloaded() {
        let (mut t, p) = register(1, "5V");
        t.wire((p, "OE"), (t.esp, "GND"));
        for q in ["QA", "QB"] {
            let l = t.add(Kind::Led, 0, 0.);
            t.wire((p, q), (l, "A"));
            t.wire((l, "K"), (t.esp, "GND"));
        }
        let mut w = World::new(t.c.clone(), t.b);
        w.step(&t.pins, 0.01);
        w.follow(&shifted(&[1], 0.), 0.01);
        let f = w.step(&t.pins, 0.01).0;
        assert!(f.alerts.iter().any(|a| a.0 == p && a.1.contains("overloaded")), "{:?}", f.alerts);
    }

    /// The scope sees the outputs change at the edge that changes them, and follows a latch.
    #[test]
    fn the_scope_sees_every_output_of_a_register() {
        let (mut t, p) = register(0, "3V3");
        t.wire((p, "OE"), (t.esp, "GND"));
        let mut w = World::new(t.c.clone(), t.b);
        let q = End { part: p, terminal: t.c.part(p).unwrap().terminal("QA", t.b).unwrap() };
        w.set_probes(&[q]);
        w.step(&t.pins, 0.01);
        let mut high = Vec::new();
        for round in 0..3 {
            let edges: Vec<_> = [shifted(&[1], 0.001), shifted(&[2], 0.004)].concat();
            let start = t.pins.clone();
            w.follow(&edges, 0.01);
            for r in w.trace(&start, &edges, 0.01) {
                let v = r.volts[0].unwrap();
                if r.jump && high.last().map_or(v > 1.65, |h: &(f64, bool)| h.1 != (v > 1.65)) {
                    high.push((round as f64 * 0.01 + r.at, v > 1.65));
                }
            }
            w.step(&t.pins, 0.01);
        }
        // 26 edges after the beginning comes the latch.
        let want: Vec<_> = (0..3).flat_map(|i| [(i as f64 * 0.01 + 0.001025, true), (i as f64 * 0.01 + 0.004025, false)]).collect();
        assert_eq!(high.len(), 6, "{high:?}");
        assert!(high.iter().zip(&want).all(|(a, b)| (a.0 - b.0).abs() < 1e-7 && a.1 == b.1), "{high:?}");
    }

    fn stepper(model: usize, more: &[(&str, &str)]) -> (Bench, u32, u32) {
        let mut t = Bench::new();
        let (d, m, b) = (t.add(Kind::StepperDriver, model, 0.), t.add(Kind::Stepper, 0, 0.), t.add(Kind::Battery, 0, 12.));
        t.wire((b, "+"), (d, "VMOT"));
        t.wire((b, "-"), (t.esp, "GND"));
        for (a, z) in [("GND", "GND"), ("RST", "3V3"), ("SLP", "3V3"), ("STEP", "GPIO4"), ("DIR", "GPIO5")].iter().chain(more) {
            t.wire((d, a), (t.esp, z));
        }
        let outputs = if model == 0 { t.wire((d, "VDD"), (t.esp, "3V3")); ["1A", "1B", "2A", "2B"] } else { ["A1", "A2", "B1", "B2"] };
        for (o, e) in outputs.into_iter().zip(["A+", "A-", "B+", "B-"]) {
            t.wire((d, o), (m, e));
        }
        (t, d, m)
    }

    /// Gives this many pulses at a rate, and returns the motor's degrees and what was complained about.
    fn pulse(w: &mut World, pins: &BTreeMap<u8, Pin>, motor: u32, count: usize, hz: f64) -> (f32, String) {
        let level = |high: bool| Pin::Drive { duty: if high { 1. } else { 0. }, hz: 1000. };
        let (mut made, mut said, mut f) = (0, String::new(), Frame::default());
        for _ in 0..(count as f64 / hz * 100.) as usize + 30 {
            f = w.step(pins, 0.01).0;
            f.alerts.iter().for_each(|a| said += &a.1);
            let due = (made..count).take((hz / 100.) as usize);
            let edges: Vec<_> = due.enumerate().flat_map(|(i, _)| [(i as f64 / hz, 4, level(true)), ((i as f64 + 0.5) / hz, 4, level(false))]).collect();
            made += edges.len() / 2;
            w.follow(&edges, 0.01);
        }
        (f.parts[&motor].angle, said)
    }

    #[test]
    fn a_stepper_turns_by_its_steps() {
        let low = Pin::Drive { duty: 0., hz: 1000. };
        let high = Pin::Drive { duty: 1., hz: 1000. };
        for (model, legs, size) in [(0, &[][..], 1.), (0, &["MS1"], 2.), (0, &["MS1", "MS2", "MS3"], 16.), (1, &["M0", "M2"], 32.), (1, &["M1"], 4.)] {
            let wires: Vec<_> = legs.iter().map(|l| (*l, "3V3")).collect();
            let (t, d, m) = stepper(model, &wires);
            let mut w = World::new(t.c.clone(), t.b);
            assert_eq!(w.listens(), 1 << 4 | 1 << 5);
            for (forward, want) in [(true, 90.), (false, 0.)] {
                w.follow(&[(0., 4, low), (0., 5, if forward { high } else { low })], 0.);
                let (angle, said) = pulse(&mut w, &BTreeMap::from([(4, low), (5, low)]), m, 50 * size as usize, 400.);
                assert!((angle - want).abs() < 0.2 && said.is_empty(), "{model} {legs:?} {forward}: {angle} {said}");
            }
            let f = w.step(&BTreeMap::new(), 0.01).0;
            assert!((0.4..0.43).contains(&f.parts[&d].amps), "{}", f.parts[&d].amps);
        }
    }

    #[test]
    fn a_stepper_hears_its_steps_through_a_level_shifter() {
        let low = Pin::Drive { duty: 0., hz: 1000. };
        for (enable, want) in [("GND", 90.), ("5V", 0.)] {
            let (mut t, d, m) = stepper(0, &[]);
            let step = t.c.part(d).unwrap().terminal("STEP", t.b).unwrap();
            t.c.wires.retain(|w| ![w.a, w.b].contains(&End { part: d, terminal: step }));
            let (g, r) = (t.add(Kind::Gates, 0, 0.), t.add(Kind::Resistor, 0, 330.));
            t.c.part_mut(g).unwrap().model = Kind::Gates.spec().models.iter().position(|m| m.name.starts_with("74AHCT125")).unwrap();
            let names: Vec<_> = t.c.part(g).unwrap().model().unwrap().legs.to_vec();
            for (x, y) in [((g, "VCC"), (t.esp, "5V")), ((g, "GND"), (t.esp, "GND")), ((g, names[0]), (t.esp, enable)),
                ((g, names[1]), (t.esp, "GPIO4")), ((g, names[2]), (r, "1")), ((r, "2"), (d, "STEP"))] {
                t.wire(x, y);
            }
            let mut w = World::new(t.c.clone(), t.b);
            let pins = BTreeMap::from([(4, low), (5, Pin::Drive { duty: 1., hz: 1000. })]);
            (0..5).for_each(|_| drop(w.step(&pins, 0.01)));
            w.follow(&[(0., 4, low), (0., 5, pins[&5])], 0.);
            let (angle, said) = pulse(&mut w, &pins, m, 50, 400.);
            assert!((angle - want).abs() < 0.2 && said.is_empty(), "enable at {enable}: {angle} {said}");
        }
    }

    #[test]
    fn a_stepper_that_is_rushed_loses_steps_and_one_asleep_stays() {
        let low = Pin::Drive { duty: 0., hz: 1000. };
        let (t, _, m) = stepper(0, &[("EN", "GPIO18")]);
        let mut w = World::new(t.c.clone(), t.b);
        let pins = |disabled| BTreeMap::from([(18, Pin::Drive { duty: disabled, hz: 1000. })]);
        w.follow(&[(0., 4, low), (0., 5, low)], 0.);
        let (angle, said) = pulse(&mut w, &pins(0.), m, 400, 4000.);
        assert!(angle.abs() < 700. && said.contains("loses steps"), "{angle} {said}");
        let mut w = World::new(t.c.clone(), t.b);
        w.follow(&[(0., 4, low), (0., 5, low)], 0.);
        assert_eq!(pulse(&mut w, &pins(1.), m, 100, 400.), (0., String::new()), "EN is high");
    }

    #[test]
    fn a_geared_stepper_tells_when_its_pins_are_in_the_wrong_order() {
        let mut t = Bench::new();
        let m = t.add(Kind::GearedStepper, 0, 0.);
        for (a, b) in [("IN1", "GPIO16"), ("IN2", "GPIO17"), ("IN3", "GPIO18"), ("IN4", "GPIO19"), ("VCC", "5V"), ("GND", "GND")] {
            t.wire((m, a), (t.esp, b));
        }
        // What both libraries do with their four pins, in the order they are given.
        let run = |order: [u8; 4]| {
            let (mut w, mut said, mut f) = (World::new(t.c.clone(), t.b), String::new(), Frame::default());
            for i in 0..200 {
                f = w.step(&BTreeMap::new(), 0.01).0;
                f.alerts.iter().for_each(|a| said += &a.1);
                let on = [[0, 2], [1, 2], [1, 3], [0, 3]][i % 4];
                let pins: Vec<_> = (0..4).map(|k| (0., order[k], Pin::Drive { duty: if on.contains(&k) { 1. } else { 0. }, hz: 1000. })).collect();
                w.follow(&pins, 0.01);
            }
            (f.parts[&m].angle, said)
        };
        let (angle, said) = run([16, 18, 17, 19]);
        assert!((angle.abs() - 199. / 2048. * 360.).abs() < 0.5 && said.is_empty(), "{angle} {said}");
        let (angle, said) = run([16, 17, 18, 19]);
        assert!(angle.abs() < 5. && said.contains("IN1, IN3, IN2, IN4") && !said.contains("loses steps"), "{angle} {said}");
    }

    #[test]
    fn led_strips_take_their_colours_and_pass_on_the_rest() {
        let mut t = Bench::new();
        let (a, b) = (t.add(Kind::LedStrip, 0, 2.), t.add(Kind::LedStrip, 0, 60.));
        let r = t.add(Kind::Resistor, 0, 330.);
        for (x, y) in [((r, "1"), (t.esp, "GPIO5")), ((r, "2"), (a, "DIN")), ((a, "DOUT"), (b, "DIN")), ((a, "5V"), (t.esp, "5V")),
            ((a, "GND"), (t.esp, "GND")), ((b, "GND"), (t.esp, "GND"))] {
            t.wire(x, y);
        }
        let mut w = World::new(t.c.clone(), t.b);
        let run = |w: &mut World| (0..3).map(|_| w.step(&BTreeMap::new(), 0.01).0).last().unwrap();
        run(&mut w);
        assert!(!w.light(4, &[255; 9]), "nothing is on that pin");
        assert!(w.light(5, &[0, 255, 0, 255, 0, 0, 0, 0, 255]));
        let f = run(&mut w);
        assert_eq!(*f.strips[&a], [0xff0000, 0x00ff00]);
        assert!((f.parts[&a].amps - 0.042).abs() < 0.002, "{}", f.parts[&a].amps);
        assert_eq!(f.strips[&b][0], 0, "the second has no power");
        // With power, and all white: more than USB gives.
        let find = |c: &Circuit, p, n| End { part: p, terminal: c.part(p).unwrap().terminal(n, t.b).unwrap() };
        let (x, y) = (find(&t.c, b, "5V"), find(&t.c, t.esp, "5V"));
        t.c.connect(x, y, 0);
        w.set_circuit(t.c.clone());
        let f = run(&mut w);
        assert_eq!(*f.strips[&a], [0xff0000, 0x00ff00], "an edit keeps the colours");
        w.light(5, &[0, 0, 0, 0, 0, 0, 0, 0, 255]);
        assert_eq!(run(&mut w).strips[&b][..2], [0x0000ff, 0]);
        w.light(5, &[255; 62 * 3]);
        let f = run(&mut w);
        assert!(f.parts[&b].amps > 3. && f.alerts.iter().any(|a| a.1.contains("USB")), "{:?}", f.alerts);
    }

    #[test]
    fn led_data_goes_through_a_level_shifter_and_a_resistor() {
        let mut t = Bench::new();
        let (s, g, r) = (t.add(Kind::LedStrip, 0, 2.), t.add(Kind::Gates, 0, 0.), t.add(Kind::Resistor, 0, 330.));
        t.c.part_mut(g).unwrap().model = Kind::Gates.spec().models.iter().position(|m| m.name.starts_with("74AHCT125")).unwrap();
        let names: Vec<_> = t.c.part(g).unwrap().model().unwrap().legs.to_vec();
        for (x, y) in [((g, "VCC"), (t.esp, "5V")), ((g, "GND"), (t.esp, "GND")), ((g, names[1]), (t.esp, "GPIO5")), ((g, names[2]), (r, "1")),
            ((r, "2"), (s, "DIN")), ((s, "5V"), (t.esp, "5V")), ((s, "GND"), (t.esp, "GND"))] {
            t.wire(x, y);
        }
        for (enable, lit) in [("GND", true), ("5V", false)] {
            let mut c = t.c.clone();
            let end = |part, name| End { part, terminal: c.part(part).unwrap().terminal(name, t.b).unwrap() };
            let (a, b) = (end(g, names[0]), end(t.esp, enable));
            c.connect(a, b, 0);
            let mut w = World::new(c, t.b);
            (0..5).for_each(|_| drop(w.step(&BTreeMap::new(), 0.01)));
            assert_eq!(w.light(5, &[0, 255, 0]), lit, "enable at {enable}");
            assert_eq!(w.step(&BTreeMap::new(), 0.01).0.strips[&s][0] != 0, lit);
        }
    }

    #[test]
    fn swapping_the_ends_of_a_coil_turns_a_stepper_around() {
        assert_eq!(coil_order([1, 2, 3, 4], [1, 2, 3, 4]), Some(1.));
        assert_eq!(coil_order([1, 2, 3, 4], [2, 1, 3, 4]), Some(-1.));
        assert_eq!(coil_order([1, 2, 3, 4], [2, 1, 4, 3]), Some(1.));
        assert_eq!(coil_order([1, 2, 3, 4], [3, 4, 1, 2]), Some(-1.));
        assert_eq!(coil_order([1, 2, 3, 4], [1, 3, 2, 4]), None);
        assert_eq!(coil_order([1, 2, 3, 4], [1, 2, 3, 9]), None);
    }

    /// A relay, the lamp on its NO contact, and a battery for the lamp.
    fn relay(model: usize) -> (Bench, u32, u32) {
        let mut t = Bench::new();
        let (k, b, r, l) = (t.add(Kind::Relay, model, 0.), t.add(Kind::Battery, 0, 9.), t.add(Kind::Resistor, 0, 470.), t.add(Kind::Led, 0, 0.));
        t.wire((k, "VCC"), (t.esp, "5V"));
        t.wire((k, "GND"), (t.esp, "GND"));
        t.wire((k, "IN"), (t.esp, "GPIO4"));
        t.wire((b, "+"), (k, "COM"));
        t.wire((k, "NO"), (r, "1"));
        t.wire((r, "2"), (l, "A"));
        t.wire((l, "K"), (b, "-"));
        // The lamp's circuit is apart from the board's, as it may be with a relay.
        (t, k, l)
    }

    #[test]
    fn relays_switch_a_circuit_of_their_own() {
        for (model, on, off) in [(0, 0., 1.), (1, 1., 0.)] {
            let (mut t, k, l) = relay(model);
            t.duty(4, on);
            let f = t.run(0.1);
            assert_eq!(f.parts[&k].level, 1., "model {model}");
            assert!((0.013..0.017).contains(&f.parts[&l].amps), "{}", f.parts[&l].amps);
            assert!(f.alerts.is_empty(), "{:?}", f.alerts);
            t.duty(4, off);
            let f = t.run(0.1);
            assert!(f.parts[&k].level == 0. && f.parts[&l].amps < 1e-6, "model {model}");
            // Without a signal it is off, and its input does not put 5 V on the pin.
            t.pins.insert(4, Pin::Input);
            let f = t.run(0.1);
            assert_eq!(f.parts[&k].level, 0., "model {model}");
            assert!(f.gpio[&4] < 3.6, "{}", f.gpio[&4]);
            t.duty(4, 0.5);
            assert!(t.run(0.1).alerts.iter().any(|a| a.1.contains("PWM")));
        }
    }

    #[test]
    fn a_relay_needs_its_five_volts() {
        let (mut t, k, _) = relay(1);
        let five = t.c.wires[0].id;
        t.c.remove(five);
        t.wire((k, "VCC"), (t.esp, "3V3"));
        t.duty(4, 1.);
        let f = t.run(0.1);
        assert_eq!(f.parts[&k].level, 0.);
        assert!(f.alerts.iter().any(|a| a.1.contains("too little for this relay")), "{:?}", f.alerts);
    }

    fn regulator(model: usize, volts: f64, ohms: f64, seconds: f64) -> (PartState, Vec<String>) {
        let mut t = Bench::new();
        let (u, b, r) = (t.add(Kind::Regulator, model, 0.), t.add(Kind::Battery, 0, volts), t.add(Kind::Resistor, 0, ohms));
        t.wire((b, "+"), (u, "IN"));
        t.wire((b, "-"), (t.esp, "GND"));
        t.wire((u, "GND"), (t.esp, "GND"));
        t.wire((u, "OUT"), (r, "1"));
        t.wire((r, "2"), (t.esp, "GND"));
        let f = t.run(seconds);
        (f.parts[&u], f.alerts.iter().filter(|a| a.0 == u).map(|a| a.1.clone()).collect())
    }

    #[test]
    fn regulators_hold_their_voltage_within_their_limits() {
        for (model, volts, out) in [(0, 7.4, 5.), (0, 24., 5.), (1, 9., 6.), (2, 5., 3.3), (3, 7.4, 5.)] {
            for ohms in [100., 1000., 1e6] {
                let (s, alerts) = regulator(model, volts, ohms, 0.05);
                assert!((s.volts as f64 - out).abs() < 0.06, "{model} {volts} {ohms}: {}", s.volts);
                assert!((s.amps as f64 - out / ohms).abs() < 0.002, "{model} {volts} {ohms}: {}", s.amps);
                assert!(alerts.is_empty(), "{model} {volts} {ohms}: {alerts:?}");
            }
        }
        // Too little at the input: the output follows below it.
        let (s, alerts) = regulator(0, 5., 100., 0.05);
        assert!((2.9..3.05).contains(&s.volts), "{}", s.volts);
        assert!(alerts[0].contains("at least 7.0 V"), "{alerts:?}");
        // More than it can give, down to a dead short.
        for ohms in [2., 0.1] {
            let (s, alerts) = regulator(0, 9., ohms, 3.);
            assert!((s.amps - 1.5).abs() < 0.01 && (s.volts as f64 - 1.5 * ohms).abs() < 0.02, "{} {}", s.amps, s.volts);
            assert!(alerts.iter().any(|a| a.contains("all it can")) && alerts.iter().any(|a| a.contains("heat")), "{alerts:?}");
        }
        // As long as a motor's start takes, that is fine.
        assert!(regulator(0, 9., 2., 0.2).1.is_empty());
        assert!(regulator(2, 24., 1000., 0.05).1[0].contains("destroys"));
    }

    #[test]
    fn a_motor_runs_on_a_regulator_as_on_a_battery_of_its_voltage() {
        let run = |regulated: bool, duty: f64| {
            let mut t = Bench::new();
            let (b, m) = (t.add(Kind::Battery, 0, if regulated { 9. } else { 6. }), t.add(Kind::DcMotor, 0, 0.));
            let (q, d) = (t.add(Kind::NMosfet, 0, 0.), t.add(Kind::Diode, 0, 0.));
            for (x, y) in [((b, "-"), (t.esp, "GND")), ((m, "-"), (q, "D")), ((q, "S"), (t.esp, "GND")), ((q, "G"), (t.esp, "GPIO4")),
                ((d, "K"), (m, "+")), ((d, "A"), (m, "-"))] {
                t.wire(x, y);
            }
            if regulated {
                let u = t.add(Kind::Regulator, 1, 0.);
                t.wire((b, "+"), (u, "IN"));
                t.wire((u, "GND"), (t.esp, "GND"));
                t.wire((u, "OUT"), (m, "+"));
            } else {
                t.wire((b, "+"), (m, "+"));
            }
            t.duty(4, duty);
            t.run(1.).parts[&m].rpm
        };
        for duty in [0.3, 0.5, 1.] {
            let (direct, regulated) = (run(false, duty), run(true, duty));
            assert!(direct > 30. && (regulated / direct - 1.).abs() < 0.03, "{duty}: {direct} and {regulated}");
        }
    }

    #[test]
    fn line_sensors_see_dark_and_light() {
        let mut t = Bench::new();
        let l = t.add(Kind::LineSensor, 0, 0.);
        for (a, b) in [("VCC", "3V3"), ("GND", "GND"), ("DO", "GPIO4"), ("AO", "GPIO34")] {
            t.wire((l, a), (t.esp, b));
        }
        let mut see = |reflection: f64, threshold: f64| {
            let p = t.c.part_mut(l).unwrap();
            p.set_dial(0, reflection);
            p.set_dial(1, threshold);
            let f = t.run(0.05);
            (f.gpio[&4], f.gpio[&34], f.parts[&l].level)
        };
        let (white, black) = (see(100., 50.), see(0., 50.));
        assert!(white.0 < 0.2 && white.1 < 0.2 && white.2 == 1., "{white:?}");
        assert!(black.0 > 3. && black.1 > 3. && black.2 == 0., "{black:?}");
        assert!(see(40., 50.).0 > 3. && see(40., 30.).0 < 0.2, "the screw moves the switching point");
    }

    #[test]
    fn a_line_sensor_array_follows_the_line_and_its_lights() {
        let mut t = Bench::new();
        let l = t.add(Kind::LineArray, 0, 0.);
        for (a, b) in [("VCC", "3V3"), ("GND", "GND"), ("LEDON", "GPIO4"), ("1", "GPIO32"), ("4", "GPIO33"), ("5", "GPIO34"), ("8", "GPIO35")] {
            t.wire((l, a), (t.esp, b));
        }
        let see = |t: &mut Bench, at: f64, width: f64| {
            let p = t.c.part_mut(l).unwrap();
            p.set_dial(0, at);
            p.set_dial(1, width);
            let f = t.run(0.05);
            assert!(f.alerts.is_empty(), "{:?}", f.alerts);
            [32, 33, 34, 35].map(|g| if f.gpio[&g] > 2.8 { 'b' } else if f.gpio[&g] < 0.4 { 'w' } else { '?' }).iter().collect::<String>()
        };
        assert_eq!(see(&mut t, 0., 19.), "wbbw");
        assert_eq!(see(&mut t, -33.3, 19.), "bwww");
        assert_eq!(see(&mut t, 33.3, 19.), "wwwb");
        assert_eq!(see(&mut t, 0., 0.), "wwww", "no line");
        assert_eq!(see(&mut t, 0., 90.), "bbbb", "a crossing");
        // Without its lights everything looks dark.
        t.duty(4, 0.);
        assert_eq!(see(&mut t, 0., 0.), "bbbb");
    }

    #[test]
    fn led_without_resistor_overloads_the_pin() {
        let mut t = Bench::new();
        let l = t.add(Kind::Led, 0, 0.);
        t.wire((t.esp, "GPIO4"), (l, "A"));
        t.wire((l, "K"), (t.esp, "GND"));
        t.duty(4, 1.);
        assert!(t.run(0.1).alerts.iter().any(|a| a.1.contains("overloaded")));
    }

    /// A motor on 7.4 V switched low-side by `kind`, driven through `ohms`.
    fn switched(kind: Kind, model: usize, ohms: f64, terms: [&str; 3], duty: f64) -> f32 {
        let mut t = Bench::new();
        let (q, m, bat, r) = (t.add(kind, model, 0.), t.add(Kind::DcMotor, 0, 0.), t.add(Kind::Battery, 0, 7.4), t.add(Kind::Resistor, 0, ohms));
        t.wire((bat, "+"), (m, "+"));
        t.wire((m, "-"), (q, terms[1]));
        t.wire((q, terms[2]), (bat, "-"));
        let d = t.add(Kind::Diode, 0, 0.);
        t.wire((d, "K"), (m, "+"));
        t.wire((d, "A"), (m, "-"));
        t.wire((bat, "-"), (t.esp, "GND"));
        t.wire((t.esp, "GPIO25"), (r, "1"));
        t.wire((r, "2"), (q, terms[0]));
        t.pins.insert(25, Pin::Drive { duty, hz: 20_000. });
        t.run(2.).parts[&m].rpm
    }

    #[test]
    fn transistors_behave_like_their_datasheets() {
        const FET: [&str; 3] = ["G", "D", "S"];
        const BJT: [&str; 3] = ["B", "C", "E"];
        let logic = switched(Kind::NMosfet, 0, 100., FET, 1.);
        assert!((230. ..250.).contains(&logic), "IRLZ44N fully on: {logic}");
        assert!(switched(Kind::NMosfet, 0, 100., FET, 0.) < 1.);
        assert!(switched(Kind::NMosfet, 2, 100., FET, 1.) < 1., "IRF540N stays off at 3.3 V");
        let half = switched(Kind::NMosfet, 0, 100., FET, 0.5);
        assert!(half > 80. && half < 140., "PWM slows it: {half}");
        let darlington = switched(Kind::Npn, 2, 1000., BJT, 1.);
        assert!(darlington > 180. && darlington < logic - 10., "Darlington drops most of a volt: {darlington}");
        assert!(switched(Kind::Npn, 0, 1000., BJT, 1.) > 150.);
    }

    #[test]
    fn jfet_passes_idss_and_pinches_off() {
        let mut t = Bench::new();
        let (j, r) = (t.add(Kind::NJfet, 0, 0.), t.add(Kind::Resistor, 0, 100.));
        t.wire((t.esp, "5V"), (r, "1"));
        t.wire((r, "2"), (j, "D"));
        t.wire((j, "S"), (t.esp, "GND"));
        t.wire((j, "G"), (t.esp, "GPIO4"));
        t.duty(4, 0.);
        let on = t.run(0.05).parts[&r].amps;
        assert!((0.0028..0.0032).contains(&on), "Idss: {on}");
        // Source lifted 3.3 V above the gate: Vgs = -3.3 V, past pinch-off.
        let mut t = Bench::new();
        let (j, r) = (t.add(Kind::NJfet, 0, 0.), t.add(Kind::Resistor, 0, 100.));
        t.wire((t.esp, "5V"), (r, "1"));
        t.wire((r, "2"), (j, "D"));
        t.wire((j, "S"), (t.esp, "3V3"));
        t.wire((j, "G"), (t.esp, "GND"));
        assert!(t.run(0.05).parts[&r].amps < 1e-5);
    }

    #[test]
    fn p_channel_high_side_switch() {
        let mut t = Bench::new();
        let (q, r) = (t.add(Kind::PMosfet, 0, 0.), t.add(Kind::Resistor, 0, 100.));
        t.wire((q, "S"), (t.esp, "3V3"));
        t.wire((q, "D"), (r, "1"));
        t.wire((r, "2"), (t.esp, "GND"));
        t.wire((q, "G"), (t.esp, "GPIO4"));
        t.duty(4, 0.);
        assert!(t.run(0.05).parts[&r].volts > 3.1);
        t.duty(4, 1.);
        assert!(t.run(0.05).parts[&r].volts < 0.05);
    }

    #[test]
    fn divider_reads_and_button_pulls() {
        let mut t = Bench::new();
        let p = t.add(Kind::Potentiometer, 0, 25.);
        t.wire((p, "1"), (t.esp, "GND"));
        t.wire((p, "2"), (t.esp, "3V3"));
        t.wire((p, "W"), (t.esp, "GPIO34"));
        let k = t.add(Kind::Button, 0, 0.);
        t.wire((k, "1"), (t.esp, "GPIO4"));
        t.wire((k, "2"), (t.esp, "GND"));
        t.pins.insert(4, Pin::PullUp);
        let mut w = World::new(t.c.clone(), t.b);
        let f = w.step(&t.pins, 0.01).0;
        assert!((f.gpio[&34] - 0.825).abs() < 0.01 && f.gpio[&4] > 3.2);
        w.pressed.insert(k);
        assert!(w.step(&t.pins, 0.01).0.gpio[&4] < 0.01);
    }

    #[test]
    fn servo_follows_pulses_only_when_powered() {
        let mut t = Bench::new();
        let s = t.add(Kind::Servo, 0, 0.);
        t.wire((s, "SIG"), (t.esp, "GPIO13"));
        t.wire((s, "GND"), (t.esp, "GND"));
        t.pins.insert(13, Pin::Drive { duty: 0.075, hz: 50. });
        assert_eq!(t.run(1.).parts[&s].angle, 0.);
        t.wire((s, "V+"), (t.esp, "5V"));
        assert!((t.run(1.).parts[&s].angle - 90.).abs() < 1.);
    }

    #[test]
    fn brushless_needs_arming_and_reverses_with_swapped_phases() {
        for (order, sign) in [(["U", "V", "W"], 1.), (["V", "U", "W"], -1.)] {
            let mut t = Bench::new();
            let (e, m, bat) = (t.add(Kind::Esc, 0, 0.), t.add(Kind::Brushless, 0, 1000.), t.add(Kind::Battery, 0, 11.1));
            t.wire((bat, "+"), (e, "BAT+"));
            t.wire((bat, "-"), (e, "BAT-"));
            t.wire((e, "GND"), (t.esp, "GND"));
            t.wire((e, "SIG"), (t.esp, "GPIO13"));
            for (a, b) in ["U", "V", "W"].into_iter().zip(order) {
                t.wire((e, a), (m, b));
            }
            let us = |us: f64| Pin::Drive { duty: us / 20_000., hz: 50. };
            t.pins.insert(13, us(1500.));
            assert_eq!(t.run(2.).parts[&m].rpm, 0., "throttle before arming");
            let mut w = World::new(t.c.clone(), t.b);
            t.pins.insert(13, us(1000.));
            (0..120).for_each(|_| drop(w.step(&t.pins, 0.01)));
            t.pins.insert(13, us(1500.));
            let f = (0..200).map(|_| w.step(&t.pins, 0.01).0).last().unwrap();
            let rpm = f.parts[&m].rpm * sign;
            assert!((3500. ..5000.).contains(&rpm), "{rpm}");
        }
    }

    /// A motor behind a MOSFET: what the scope shows must agree with the averages
    /// on the canvas, with every edge followed (1 kHz) and with too many (20 kHz).
    #[test]
    fn traced_voltages_average_to_what_the_parts_show() {
        for (hz, periods) in [(1000., 10), (20_000., 200)] {
            let mut t = Bench::new();
            let (q, m, bat, d) = (t.add(Kind::NMosfet, 0, 0.), t.add(Kind::DcMotor, 0, 0.), t.add(Kind::Battery, 0, 7.4), t.add(Kind::Diode, 0, 0.));
            for (a, b) in [((bat, "+"), (m, "+")), ((m, "-"), (q, "D")), ((q, "S"), (bat, "-")), ((d, "K"), (m, "+")), ((d, "A"), (m, "-")),
                ((bat, "-"), (t.esp, "GND")), ((t.esp, "GPIO25"), (q, "G"))] {
                t.wire(a, b);
            }
            let end = |part, name| End { part, terminal: t.c.part(part).unwrap().terminal(name, t.b).unwrap() };
            let ends = [end(m, "+"), end(m, "-")];
            t.pins.insert(25, Pin::Drive { duty: 0.6, hz });
            let mut w = World::new(t.c.clone(), t.b);
            Engine::set_probes(&mut w, &ends);
            let level = |high: bool| Pin::Drive { duty: high as u8 as f64, hz };
            let edges: Vec<_> = (0..periods).flat_map(|k| [(k as f64 / hz, 25, level(true)), ((k as f64 + 0.6) / hz, 25, level(false))]).collect();
            let start = [(25, level(false))].into();
            let (mut frame, mut trace) = (Frame::default(), Vec::new());
            for _ in 0..100 {
                frame = w.step(&t.pins, 0.01).0;
                trace = w.trace(&start, &edges, 0.01);
            }
            let across = |r: &Reading| r.volts[0].unwrap() - r.volts[1].unwrap();
            // The area below the line, without the jumps.
            let area: f64 = trace.windows(2).filter(|w| !w[1].jump).map(|w| (w[1].at - w[0].at) * across(&w[1])).sum::<f64>()
                + trace.windows(2).filter(|w| w[1].jump).map(|w| (w[1].at - w[0].at) * across(&w[0])).sum::<f64>();
            let shown = frame.parts[&m].volts as f64;
            assert!((area / 0.01 - shown).abs() < 0.4, "{hz} Hz: {} and {shown}", area / 0.01);
            let (low, high) = trace.iter().map(across).fold((9f64, -9f64), |m, v| (m.0.min(v), m.1.max(v)));
            assert!((6.5..7.5).contains(&high) && (-1.5..0.1).contains(&low), "{hz} Hz: {low} to {high}");
        }
    }
}
