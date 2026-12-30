use crate::board::{Board, by_id};
use crate::circuit::{Circuit, End, Kind};
use crate::engine::{Engine, Frame, Pin, Sensed};
use crate::own::{self, Own};
use crate::solve::World;
use std::collections::BTreeMap;

const COUNTER: &str = "module counter #(parameter STEP = 1) (input clk, output reg [3:0] q);\n initial q = 0;\n always @(posedge clk) q <= q + STEP;\nendmodule\n";
const DT: f64 = 0.002;

struct Bench {
    c: Circuit,
    b: &'static Board,
    esp: u32,
}

impl Bench {
    fn new() -> Self {
        let b = by_id("esp32-devkit-v1").unwrap();
        let c = Circuit::new(b);
        let esp = c.board_part().unwrap().id;
        Self { c, b, esp }
    }
    fn add(&mut self, kind: Kind, value: f64) -> u32 {
        let id = self.c.add(kind, 40, 40 + 20 * self.c.parts.len() as i32);
        if value > 0. {
            self.c.part_mut(id).unwrap().value = value;
        }
        id
    }
    /// A block, with its supply on 3.3 V if it has one.
    fn block(&mut self, file: &str, text: &str) -> u32 {
        let own = block(file, text);
        let id = self.add(Kind::Own(own), 0.);
        if own.power.is_some() {
            self.wire((id, "VCC"), (self.esp, "3V3"));
            self.wire((id, "GND"), (self.esp, "GND"));
        }
        id
    }
    fn wire(&mut self, a: (u32, &str), b: (u32, &str)) {
        let e = |(part, n): (u32, &str)| End { part, terminal: self.c.part(part).unwrap().terminal(n, self.b).unwrap_or_else(|| panic!("{n}")) };
        let (a, b) = (e(a), e(b));
        assert!(self.c.connect(a, b, 0));
    }
    fn resistor(&mut self, ohms: f64, a: (u32, &str), b: (u32, &str)) -> u32 {
        let r = self.add(Kind::Resistor, ohms);
        self.wire((r, "1"), a);
        self.wire((r, "2"), b);
        r
    }
    fn start(&self) -> Running {
        Running { w: World::new(self.c.clone(), self.b), pins: BTreeMap::new(), at: 0. }
    }
}

fn block(file: &str, text: &str) -> Own {
    let own = own::read(file, text, &[]);
    assert_eq!(own.problem, None);
    own
}

struct Running {
    w: World,
    pins: BTreeMap<u8, Pin>,
    at: f64,
}

const fn level(high: bool) -> Pin {
    Pin::Drive { duty: if high { 1. } else { 0. }, hz: 1000. }
}

impl Running {
    /// The sketch changes pins at these seconds within the step.
    fn step(&mut self, changes: &[(f64, u8, Pin)]) -> (Frame, Sensed) {
        let ours: Vec<_> = changes.iter().filter(|c| self.w.listens() >> c.1 & 1 == 1).copied().collect();
        Engine::follow(&mut self.w, &ours, DT);
        self.pins.extend(changes.iter().map(|c| (c.1, c.2)));
        self.at += DT;
        self.w.step(&self.pins, DT)
    }
    fn run(&mut self, seconds: f64) -> Frame {
        (0..(seconds / DT).round() as usize).map(|_| self.step(&[]).0).last().unwrap()
    }
    /// PWM as the simulator tells it: every edge first, and then its duty for the whole step.
    fn pwm(&mut self, pin: u8, hz: f64, duty: f64, seconds: f64) -> Frame {
        let begin = self.at;
        (0..(seconds / DT).round() as usize).map(|_| {
            let from = self.at - begin;
            let first = (from * hz - 1.).floor() as i64;
            let edges = (first..).map(|k| k as f64 / hz).take_while(|t| *t < from + DT).flat_map(|t| [(t, true), (t + duty / hz, false)]);
            let mut edges: Vec<_> = if duty < 1. { edges.filter(|e| e.0 >= from - 1e-12 && e.0 < from + DT - 1e-12).map(|(t, on)| ((t - from).max(0.), pin, level(on))).collect() } else { vec![(0., pin, level(true))] };
            edges.sort_by(|a, b| a.0.total_cmp(&b.0));
            Engine::follow(&mut self.w, &edges, DT);
            self.pins.insert(pin, Pin::Drive { duty, hz });
            self.at += DT;
            self.w.step(&self.pins, DT).0
        }).last().unwrap()
    }
    /// A clock on a pin for some milliseconds, from the first of these seconds on.
    fn clock(&mut self, pin: u8, hz: f64, seconds: f64) -> Vec<(Frame, Sensed)> {
        let half = 0.5 / hz;
        let (mut k, begin) = (0u64, self.at);
        (0..(seconds / DT).round() as usize).map(|n| {
            let mut changes = Vec::new();
            let from = n as f64 * DT;
            while (k as f64) * half < from + DT - 1e-9 && self.at >= begin {
                changes.push((k as f64 * half - from, pin, level(k % 2 == 0)));
                k += 1;
            }
            self.step(&changes)
        }).collect()
    }
}

fn volts(f: &Frame, part: u32, own: Own, leg: &str) -> f64 {
    f.own[&part].volts[own.spec.terminals.iter().position(|t| t.0 == leg).unwrap()]
}
fn of(t: &Bench, part: u32) -> Own {
    let Kind::Own(own) = t.c.part(part).unwrap().kind else { panic!() };
    own
}

#[test]
fn a_counter_counts_every_edge_of_a_pin() {
    for (file, text) in [("counter.v", COUNTER.to_string()), ("counter.sv", COUNTER.replace("output reg", "output logic").replace("always @", "always_ff @").replace(" initial q = 0;\n", "").replace("[3:0] q", "[3:0] q = 0"))] {
        let mut t = Bench::new();
        let n = t.block(file, &text);
        t.wire((n, "clk"), (t.esp, "GPIO25"));
        t.wire((n, "q[0]"), (t.esp, "GPIO34"));
        let own = of(&t, n);
        let mut r = t.start();
        r.step(&[(0., 25, level(false))]);
        r.run(0.02);
        // 13 rising edges at 5 kHz, and then rest.
        r.clock(25, 5000., 0.0026 / 1.3);
        r.clock(25, 5000., 0.0006 / 0.3);
        let f = r.run(0.02);
        let high: Vec<bool> = ["q[3]", "q[2]", "q[1]", "q[0]"].iter().map(|l| volts(&f, n, own, l) > 1.6).collect();
        // 20 edges make 4.
        assert_eq!(high, [false, true, false, false], "{file}: {:?}", f.own[&n].volts);
        assert!((volts(&f, n, own, "q[2]") - 3.3).abs() < 0.05, "{:?}", f.own[&n].volts);
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
        assert_eq!(f.reading(t.c.part(n).unwrap()).as_deref(), Some("q 4"));
    }
}

#[test]
fn a_program_sees_each_edge_of_an_output() {
    let mut t = Bench::new();
    let n = t.block("counter.v", COUNTER);
    t.wire((n, "clk"), (t.esp, "GPIO25"));
    t.wire((n, "q[0]"), (t.esp, "GPIO34"));
    let r1 = t.add(Kind::Led, 0.);
    t.resistor(220., (n, "q[0]"), (r1, "A"));
    t.wire((r1, "K"), (t.esp, "GND"));
    let mut r = t.start();
    r.step(&[(0., 25, level(false))]);
    r.run(0.02);
    let all = r.clock(25, 2000., 0.1);
    // The lowest bit halves the clock: 100 rising edges in this time, but for those on the way.
    let rising: usize = all.iter().flat_map(|(_, s)| s.waves.iter().filter(|w| w.gpio == 34)).map(|w| w.edges[1..].iter().filter(|e| e.1).count()).sum();
    assert!((96..=100).contains(&rising), "{rising}");
    // An LED that is on for half of the time has half of the current.
    let mean = |id: u32| all[25..].iter().map(|(f, _)| f.parts[&id].amps as f64).sum::<f64>() / (all.len() - 25) as f64;
    let half = mean(r1);
    let f = r.run(0.04);
    assert!(f.alerts.is_empty(), "{:?}", f.alerts);
    r.clock(25, 500., 0.002);
    let f = r.run(0.04);
    let (own, on) = (of(&t, n), f.parts[&r1].amps as f64);
    assert!(volts(&f, n, own, "q[0]") > 2.8 && on > 0.004, "{on} {:?}", f.own[&n].volts);
    assert!((half / on - 0.5).abs() < 0.03, "{half} {on}");
}

#[test]
fn an_analog_block_amplifies_and_loads() {
    let mut t = Bench::new();
    let n = t.block("amp.va", "`include \"disciplines.vams\"\nmodule amp(in, out);\n input in; output out; electrical in, out;\n parameter real gain = 2.0 from [0:100];\n analog V(out) <+ gain * V(in);\nendmodule\n");
    let own = of(&t, n);
    assert!(own.power.is_none() && own.dials[0].max == 100.);
    // A quarter of 3.3 V.
    t.resistor(30_000., (t.esp, "3V3"), (n, "in"));
    t.resistor(10_000., (n, "in"), (t.esp, "GND"));
    t.resistor(1000., (n, "out"), (t.esp, "GND"));
    let mut r = t.start();
    let f = r.run(0.05);
    assert!((volts(&f, n, own, "in") - 0.825).abs() < 0.002 && (volts(&f, n, own, "out") - 1.65).abs() < 0.005, "{:?} {:?}", f.own[&n].volts, f.alerts);
    // Its dial is the parameter.
    let mut c = t.c.clone();
    c.part_mut(n).unwrap().set_dial(0, 3.);
    r.w.set_circuit(c);
    let f = r.run(0.05);
    assert!((volts(&f, n, own, "out") - 2.475).abs() < 0.005, "{:?}", f.own[&n].volts);
}

#[test]
fn a_block_can_be_a_resistor_or_a_source_of_current() {
    let mut t = Bench::new();
    let n = t.block("load.va", "`include \"disciplines.vams\"\nmodule load(a, b);\n inout a, b; electrical a, b;\n analog I(a, b) <+ V(a, b) / 1000.0;\nendmodule\n");
    let own = of(&t, n);
    t.resistor(1000., (t.esp, "3V3"), (n, "a"));
    t.resistor(1000., (n, "b"), (t.esp, "GND"));
    let source = t.block("source.va", "`include \"disciplines.vams\"\nmodule source(out);\n output out; electrical out;\n analog I(out) <+ -0.001;\nendmodule\n");
    t.resistor(470., (source, "out"), (t.esp, "GND"));
    let f = t.start().run(0.1);
    assert!((volts(&f, n, own, "a") - 2.2).abs() < 0.01 && (volts(&f, n, own, "b") - 1.1).abs() < 0.01, "{:?} {:?}", f.own[&n].volts, f.alerts);
    assert!((volts(&f, source, of(&t, source), "out") - 0.47).abs() < 0.005, "{:?}", f.own[&source].volts);
}

#[test]
fn a_mixed_block_compares_a_voltage() {
    let mut t = Bench::new();
    let n = t.block("compare.vams", "`include \"disciplines.vams\"\nmodule compare(in, high);\n input in; electrical in; output high; reg high;\n parameter real level = 1.5;\n initial high = 0;\n always @(above(V(in) - level)) high = 1;\n always @(above(level - V(in))) high = 0;\nendmodule\n");
    let own = of(&t, n);
    let ports = &own.verilog.as_ref().unwrap().ports;
    assert!(ports[0].analog && !ports[1].analog && own.power.is_some());
    // The converter of the board gives the voltage.
    t.wire((n, "in"), (t.esp, "GPIO25"));
    let mut r = t.start();
    for (v, high) in [(1., false), (2., true), (1.2, false)] {
        r.step(&[(0., 25, Pin::Volts(v))]);
        let f = r.run(0.03);
        assert_eq!(volts(&f, n, own, "high") > 1.6, high, "{v}: {:?} {:?}", f.own[&n].volts, f.alerts);
        assert!((volts(&f, n, own, "in") - v).abs() < 0.01);
    }
}

#[test]
fn an_output_lets_go_and_a_resistor_pulls_it_up() {
    let mut t = Bench::new();
    let n = t.block("drain.v", "module drain(input on, output pad);\n assign pad = on ? 1'b0 : 1'bz;\nendmodule\n");
    let own = of(&t, n);
    t.wire((n, "on"), (t.esp, "GPIO25"));
    t.resistor(10_000., (n, "pad"), (t.esp, "3V3"));
    let mut r = t.start();
    for on in [false, true, false] {
        r.step(&[(0., 25, level(on))]);
        let v = volts(&r.run(0.03), n, own, "pad");
        assert!(if on { v < 0.1 } else { v > 3.2 }, "{on}: {v}");
    }
}

#[test]
fn a_block_without_power_forgets_and_does_nothing() {
    let mut t = Bench::new();
    let own = block("counter.v", COUNTER);
    let n = t.add(Kind::Own(own), 0.);
    let b = t.add(Kind::Battery, 5.);
    t.wire((n, "GND"), (t.esp, "GND"));
    t.wire((b, "-"), (t.esp, "GND"));
    t.wire((n, "clk"), (t.esp, "GPIO25"));
    t.resistor(1000., (n, "q[0]"), (t.esp, "GND"));
    let mut r = t.start();
    r.clock(25, 1000., 0.01);
    let f = r.run(0.02);
    assert_eq!(f.reading(t.c.part(n).unwrap()).as_deref(), Some("no power"));
    assert!(volts(&f, n, own, "q[0]").abs() < 0.01);
    // With 5 V its ones have 5 V, and what a pin gives is still enough.
    let without = t.c.clone();
    t.wire((n, "VCC"), (b, "+"));
    r.w.set_circuit(t.c.clone());
    r.run(0.02);
    r.clock(25, 1000., 0.003 / 1.5);
    r.clock(25, 1000., 0.002);
    r.clock(25, 1000., 0.002);
    let f = r.run(0.02);
    assert_eq!(f.reading(t.c.part(n).unwrap()).as_deref(), Some("q 6"));
    r.clock(25, 500., 0.002);
    let f = r.run(0.02);
    assert!(volts(&f, n, own, "q[0]") > 4.7, "{:?}", f.own[&n].volts);
    r.w.set_circuit(without);
    r.run(0.02);
    r.w.set_circuit(t.c.clone());
    assert_eq!(r.run(0.03).reading(t.c.part(n).unwrap()).as_deref(), Some("q 0"));
}

#[test]
fn blocks_hear_each_other_at_once() {
    let mut t = Bench::new();
    let a = t.block("counter.v", COUNTER);
    let b = t.block("second.v", &COUNTER.replace("module counter", "module second"));
    t.wire((a, "clk"), (t.esp, "GPIO25"));
    // The last carry of one is the clock of the other.
    let inv = t.block("inv.v", "module inv(input a, output y); assign y = ~a; endmodule\n");
    t.wire((a, "q[3]"), (inv, "a"));
    t.wire((inv, "y"), (b, "clk"));
    let mut r = t.start();
    r.step(&[(0., 25, level(false))]);
    r.run(0.02);
    r.clock(25, 20_000., 0.01);
    let f = r.run(0.03);
    // 200 edges are 12 times 16 and 8, and the inverter begins with one that rises.
    let says = |id: u32| f.reading(t.c.part(id).unwrap()).unwrap();
    assert_eq!(says(a), "q 8", "{:?}", f.alerts);
    assert!(["q 12", "q 13"].contains(&says(b).as_str()), "{}", says(b));
    // Another wire elsewhere does not disturb them.
    let mut c = t.c.clone();
    let led = c.add(Kind::Led, 90, 90);
    c.connect(End { part: led, terminal: 0 }, End { part: t.esp, terminal: 3 }, 0);
    r.w.set_circuit(c.clone());
    assert_eq!(r.run(0.02).reading(c.part(a).unwrap()).as_deref(), Some("q 8"));
}

#[test]
fn the_scope_sees_an_output_change_right_after_its_clock() {
    let mut t = Bench::new();
    let n = t.block("counter.v", COUNTER);
    t.wire((n, "clk"), (t.esp, "GPIO25"));
    t.resistor(1000., (n, "q[0]"), (t.esp, "GND"));
    let end = |leg: &str| End { part: n, terminal: t.c.part(n).unwrap().terminal(leg, t.b).unwrap() };
    let mut r = t.start();
    r.w.set_probes(&[end("clk"), end("q[0]")]);
    r.step(&[(0., 25, level(false))]);
    r.run(0.02);
    let before = r.pins.clone();
    let changes = [(0.0005, 25, level(true)), (0.001, 25, level(false)), (0.0015, 25, level(true))];
    r.step(&changes);
    let seen = r.w.trace(&before, &changes, DT);
    let at = |i: usize, t: f64| seen.iter().rev().find(|x| x.at <= t).and_then(|x| x.volts[i]).unwrap();
    for (time, clk, q) in [(0.0004, false, false), (0.0006, true, true), (0.0011, false, true), (0.0014, false, true), (0.0016, true, false)] {
        assert_eq!((at(0, time) > 1.6, at(1, time) > 1.6), (clk, q), "{time}: {seen:?}");
    }
}

#[test]
fn files_become_parts_or_say_why_not() {
    let own = block("counter.v", COUNTER);
    assert_eq!(own.names(), ["clk", "GND", "q[3]", "q[2]", "q[1]", "q[0]", "VCC"]);
    assert_eq!((own.dials[0].label, own.dials[0].default), ("STEP", 1.));
    assert_eq!(own::path("counter.v"), "parts/counter.v");
    for (path, id) in [("parts/counter.v", Some("counter.v")), ("parts/A-1.vams", Some("A-1.vams")), ("parts/soil.toml", Some("soil")), ("parts/counter.v.toml", None), ("parts/a b.v", None), ("other/x.v", None), ("parts/notes.txt", None)] {
        assert_eq!(own::id_of(std::path::Path::new(path)).as_deref(), id, "{path}");
    }
    let why = |id: &str, text: &str| own::mistake(id, text).unwrap();
    assert_eq!(why("x.v", "module x;\nendmodule\n").0, 0);
    let (line, said) = why("counter.v", &COUNTER.replace("q <= q", "q <= r"));
    assert!(line == 2 && !said.contains("solder-blocks"), "{line} {said}");
    let (line, said) = why("counter.v", &COUNTER.replace("posedge clk)", "posedge clk"));
    assert!(line == 2, "{line} {said}");
    // The module that is not inside another one.
    let two = "module half(input a, b, output s, c); assign s = a ^ b; assign c = a & b; endmodule\nmodule full(input a, b, ci, output s, co);\n wire x, y, z; half h1(a, b, x, y); half h2(x, ci, s, z); assign co = y | z;\nendmodule\n";
    assert_eq!(block("adder.v", two).spec.name, "full");
    for id in ["my-block.v", "thing.sv", "sensor.va", "both.vams", "module.v"] {
        assert_eq!(own::mistake(id, &own::first_text(id)), None, "{id}: {}", own::first_text(id));
    }
}

#[test]
fn a_block_that_fails_is_told_and_the_rest_goes_on() {
    let mut t = Bench::new();
    let n = t.block("stuck.v", "module stuck(input clk, output reg q);\n initial q = 0;\n always @(posedge clk) while (1) q = ~q;\nendmodule\n");
    t.wire((n, "clk"), (t.esp, "GPIO25"));
    let r1 = t.resistor(1000., (t.esp, "3V3"), (t.esp, "GND"));
    let mut r = t.start();
    r.step(&[(0., 25, level(false))]);
    r.run(0.02);
    r.clock(25, 1000., 0.002);
    let f = r.run(0.02);
    assert!(f.alerts.iter().any(|a| a.0 == n && a.1.starts_with("This block has stopped")), "{:?}", f.alerts);
    assert!((f.parts[&r1].amps - 0.0033).abs() < 1e-4);
}

mod programs {
    use super::*;
    use crate::project::{Project, Template, create};
    use crate::sim::{Event, Simulation, inside};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// What a program says beside its circuit within so many seconds, and the last picture.
    fn say(p: &Project, seconds: f64) -> (Vec<String>, Frame, Circuit) {
        let circuit = Circuit::load(&p.root, p.board).unwrap();
        let seen: Arc<Mutex<(Vec<String>, Frame)>> = Arc::default();
        let sim = Simulation::inside(inside::compile(p).unwrap(), circuit.clone(), p.board, {
            let seen = seen.clone();
            move |_, e| match e {
                Event::Line(l) => seen.lock().unwrap().0.push(l),
                Event::Frame(f) => seen.lock().unwrap().1 = f,
                Event::Ended(why) => panic!("{why}"),
                _ => {}
            }
        });
        (0..(seconds * 100.) as u32).for_each(|_| sim.advance(Duration::from_millis(10)));
        let seen = seen.lock().unwrap();
        (seen.0.clone(), seen.1.clone(), circuit)
    }

    #[test]
    fn a_program_is_the_clock_of_a_block_and_hears_it() {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "count", Template::Verilog, by_id("esp32-devkit-v1").unwrap()).unwrap();
        let s = p.board.suggested;
        let sketch = format!("#include <Arduino.h>\nvolatile int n = 0;\nvoid IRAM_ATTR up() {{ n++; }}\nvoid setup() {{ Serial.begin(115200); pinMode({0}, OUTPUT); pinMode({1}, INPUT); attachInterrupt({1}, up, RISING); delay(300); for (int i = 0; i < 320; i++) {{ digitalWrite({0}, HIGH); delayMicroseconds(200); digitalWrite({0}, LOW); delayMicroseconds(200); }} delay(50); Serial.println(n); }}\nvoid loop() {{ delay(10); }}\n", s.pwm, s.echo);
        std::fs::write(p.main_file().unwrap(), sketch).unwrap();
        let (lines, f, c) = say(&p, 0.8);
        // Its highest bit rises once in 16 edges.
        assert_eq!(lines.last().map(|l| l.trim()), Some("20"), "{lines:?} {:?}", f.alerts);
        let n = c.parts.iter().find(|p| matches!(p.kind, Kind::Own(_))).unwrap();
        assert_eq!(f.reading(n).as_deref(), Some("q 0"));
    }

    #[test]
    fn the_template_counts_on_every_kind_of_board() {
        for id in ["esp32-devkit-v1", "esp32-c3-supermini", "arduino-uno", "arduino-due"] {
            let dir = tempfile::tempdir().unwrap();
            let p = create(dir.path(), "count", Template::Verilog, by_id(id).unwrap()).unwrap();
            let faults = crate::check::check(&Circuit::load(&p.root, p.board).unwrap(), p.board, &crate::pins::analyze(&p.sources(), p.board));
            assert!(faults.is_empty(), "{id}: {faults:?}");
            let begun = Instant::now();
            let (lines, f, c) = say(&p, 3.);
            println!("{id}: {:.2} s for 3 s", begun.elapsed().as_secs_f64());
            assert!(f.alerts.is_empty(), "{id}: {:?}", f.alerts);
            let clocks: u32 = lines.last().and_then(|l| l.split(['\t', ' ', ':']).nth(1)?.parse().ok()).unwrap_or_else(|| panic!("{id}: {lines:?}"));
            let n = c.parts.iter().find(|p| matches!(p.kind, Kind::Own(_))).unwrap();
            let q: u32 = f.reading(n).and_then(|r| r.strip_prefix("q ")?.parse().ok()).unwrap();
            assert!((10..14).contains(&clocks) && (q == clocks || q == clocks + 1), "{id}: {q} {lines:?}");
            let lit = c.parts.iter().filter(|p| p.kind == Kind::Led && f.parts[&p.id].amps > 0.004).count() as u32;
            assert_eq!(lit, q.count_ones(), "{id}: {q}");
        }
    }
}

#[test]
fn fast_clocks_are_no_burden() {
    let mut t = Bench::new();
    let n = t.block("counter.v", COUNTER);
    t.wire((n, "clk"), (t.esp, "GPIO25"));
    for leg in ["q[0]", "q[1]", "q[2]", "q[3]"] {
        let led = t.add(Kind::Led, 0.);
        t.resistor(220., (n, leg), (led, "A"));
        t.wire((led, "K"), (t.esp, "GND"));
    }
    let mut r = t.start();
    r.run(0.02);
    for hz in [100., 1000., 20_000.] {
        let begun = std::time::Instant::now();
        let all = r.clock(25, hz, 0.5);
        let took = begun.elapsed().as_secs_f64();
        println!("{hz} Hz: {took:.3} s for 0.5 s");
        assert!(all.last().unwrap().0.alerts.is_empty(), "{:?}", all.last().unwrap().0.alerts);
    }
}

/// State machines that are chips.
mod machines {
    use super::*;
    use crate::machine::{Machine, check, examples::EXAMPLES, write};

    fn module(m: &Machine) -> String {
        let found = check::check(m);
        assert!(found.iter().all(|f| f.severity == check::Severity::Hint), "{found:?}");
        write::write(m, "x.fsm", Default::default(), false).source.1
    }

    fn example(slug: &str) -> Machine {
        EXAMPLES.iter().find(|e| e.slug == slug).unwrap().build()
    }

    #[test]
    fn a_traffic_light_takes_its_time_and_hears_the_button() {
        let mut m = example("traffic-chip");
        // A tenth of the time, to be quick.
        m.transitions.iter_mut().filter(|t| !t.after.is_empty()).for_each(|t| { t.after.pop(); });
        let mut t = Bench::new();
        let n = t.block("traffic_chip.sv", &module(&m));
        t.wire((n, "clk"), (t.esp, "GPIO25"));
        t.wire((n, "request"), (t.esp, "GPIO26"));
        t.wire((n, "rst"), (t.esp, "GPIO27"));
        let own = of(&t, n);
        let mut r = t.start();
        r.step(&[(0., 25, level(false)), (0., 26, level(false)), (0., 27, level(false))]);
        r.run(0.02);
        let lights = |f: &Frame| ["red", "yellow", "green"].map(|l| volts(f, n, own, l) > 1.6);
        // How long each picture lasts, in ms, with a clock of 1 kHz.
        let mut seen: Vec<([bool; 3], f64)> = Vec::new();
        for (f, _) in r.clock(25, 1000., 1.9) {
            assert!(f.alerts.is_empty(), "{:?}", f.alerts);
            match seen.last_mut() {
                Some((l, ms)) if *l == lights(&f) => *ms += DT * 1e3,
                _ => seen.push((lights(&f), DT * 1e3)),
            }
        }
        let (red, both, green, yellow) = ([true, false, false], [true, true, false], [false, false, true], [false, true, false]);
        assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), [red, both, green, yellow, red], "{seen:?}");
        for ((_, ms), want) in seen.iter().zip([800., 100., 600., 200.]) {
            assert!((ms - want).abs() <= 6., "{seen:?}");
        }
        // The button is heard at the next clock, and only when it is pressed anew.
        r.step(&[(0., 26, level(true))]);
        let f = r.clock(25, 1000., 0.03).pop().unwrap().0;
        assert_eq!(lights(&f), both);
        // And a reset leads back.
        r.step(&[(0., 27, level(true))]);
        let f = r.clock(25, 1000., 0.03).pop().unwrap().0;
        assert_eq!(lights(&f), red);
        r.step(&[(0., 27, level(false))]);
        assert_eq!(lights(&r.clock(25, 1000., 0.1).pop().unwrap().0), red, "the button is still down");
    }

    #[test]
    fn a_mealy_output_follows_before_the_clock() {
        let mut t = Bench::new();
        let n = t.block("encoder_chip.sv", &module(&example("encoder-chip")));
        for (leg, pin) in [("clk", "GPIO25"), ("a", "GPIO26"), ("b", "GPIO27")] {
            t.wire((n, leg), (t.esp, pin));
        }
        let own = of(&t, n);
        let mut r = t.start();
        r.step(&[(0., 25, level(false)), (0., 26, level(false)), (0., 27, level(false))]);
        r.run(0.02);
        let now = |f: &Frame| ["step", "forward"].map(|l| volts(f, n, own, l) > 1.6);
        for (a, b, forward) in [(true, false, true), (true, true, true), (true, false, false), (false, false, false)] {
            r.step(&[(0., 26, level(a)), (0., 27, level(b))]);
            assert_eq!(now(&r.run(0.01)), [true, forward], "at once, for {a} {b}");
            r.step(&[(0., 25, level(true))]);
            assert_eq!(now(&r.run(0.01)), [false, false], "until the clock");
            r.step(&[(0., 25, level(false))]);
            r.run(0.01);
        }
    }

    #[test]
    fn variables_change_with_the_clock_also_before_the_first_state() {
        let m = Machine::from_text(r#"
solder_machine = 1
name = "Gate"
language = "SystemVerilog"
start = "Shut"
events = ["Button"]
inputs = ["stop"]
outputs = ["count[2:0] = visits[2:0]", "open"]
variables = "logic [7:0] visits = 0;"
begin = "visits <= 2;"
[[state]]
name = "Shut"
[[state]]
name = "Open"
enter = "visits <= visits + 1;"
during = "open = 1;"
[[state]]
name = "Broken"
exit = "visits <= 0;"
[[transition]]
from = "Shut"
to = "Open"
event = "Button"
when = "visits < 5"
[[transition]]
from = "Open"
to = "Open"
event = "Button"
[[transition]]
from = "*"
to = "Broken"
when = "stop"
[[transition]]
from = "Broken"
to = "Shut"
"#).unwrap();
        let mut t = Bench::new();
        let n = t.block("gate.sv", &module(&m));
        for (leg, pin) in [("clk", "GPIO25"), ("button", "GPIO26"), ("stop", "GPIO27")] {
            t.wire((n, leg), (t.esp, pin));
        }
        let own = of(&t, n);
        let mut r = t.start();
        r.step(&[(0., 25, level(false)), (0., 26, level(false)), (0., 27, level(false))]);
        let now = |f: &Frame| (["count[2]", "count[1]", "count[0]"].iter().fold(0, |n, l| 2 * n + u8::from(volts(f, n_(own, f), own, l) > 1.6)), volts(f, n_(own, f), own, "open") > 1.6);
        fn n_(_: Own, f: &Frame) -> u32 { *f.own.keys().next().unwrap() }
        assert_eq!(now(&r.clock(25, 1000., 0.02).pop().unwrap().0), (2, false), "begin ran without a reset");
        for (pin, want) in [(26, (3, true)), (26, (4, true)), (27, (0, false))] {
            r.step(&[(0., pin, level(true))]);
            r.clock(25, 1000., 0.01);
            r.step(&[(0., pin, level(false))]);
            assert_eq!(now(&r.clock(25, 1000., 0.01).pop().unwrap().0), want);
        }
        assert_eq!(own.dials.len(), 0, "no times, so no CLOCK_HZ");
    }
}

/// Motors in Verilog-A, beside the built-in one with the same numbers.
mod motors {
    use super::*;
    use crate::mishap::Mishap;
    use crate::own::verilog::MOTOR;

    /// Both motors on the same battery, by a driver with PWM or without.
    fn pair(driver: bool) -> (Bench, [u32; 2]) {
        let mut t = Bench::new();
        let bat = t.add(Kind::Battery, 6.);
        t.wire((bat, "-"), (t.esp, "GND"));
        let (own, usual) = (t.block("gear_motor.va", MOTOR.text), t.add(Kind::DcMotor, 0.));
        if !driver {
            for (m, plus, minus) in [(own, "p", "n"), (usual, "+", "-")] {
                t.wire((m, plus), (bat, "+"));
                t.wire((m, minus), (bat, "-"));
            }
            return (t, [own, usual]);
        }
        let d = t.add(Kind::MotorDriver, 0.);
        for (leg, to) in [("VM", (bat, "+")), ("GND", (bat, "-")), ("VCC", (t.esp, "3V3")), ("STBY", (t.esp, "3V3")),
            ("PWMA", (t.esp, "GPIO25")), ("PWMB", (t.esp, "GPIO25")), ("AIN1", (t.esp, "GPIO26")), ("BIN1", (t.esp, "GPIO26")), ("AIN2", (t.esp, "GPIO27")), ("BIN2", (t.esp, "GPIO27"))] {
            t.wire((d, leg), to);
        }
        for (leg, to) in [("AO1", (own, "p")), ("AO2", (own, "n")), ("BO1", (usual, "+")), ("BO2", (usual, "-"))] {
            t.wire((d, leg), to);
        }
        (t, [own, usual])
    }

    #[test]
    fn one_on_a_battery_turns_like_the_built_in_one() {
        let (t, [own, usual]) = pair(false);
        let mut r = t.start();
        let mut worst = 0f32;
        let mut f = Frame::default();
        for _ in 0..400 {
            f = r.run(DT);
            worst = worst.max((f.parts[&own].rpm - f.parts[&usual].rpm).abs());
        }
        assert_eq!(f.reading(t.c.part(own).unwrap()).as_deref(), Some("199 rpm, 0.020 N m"));
        assert!(f.parts[&usual].rpm > 150. && worst < 6., "{worst}");
        assert!((f.parts[&own].rpm / f.parts[&usual].rpm - 1.).abs() < 0.01 && f.alerts.is_empty());
        // Somebody holds it.
        r.w.set_mishaps(&[Mishap::Stuck(own)]);
        let f = r.run(0.1);
        assert_eq!(f.parts[&own].rpm, 0.);
        assert!((f.parts[&own].torque as f64 - 0.273 * 6. / 4.).abs() < 0.06, "{:?}", f.parts[&own]);
    }

    #[test]
    fn pwm_and_a_driver_turn_it_both_ways() {
        for hz in [500., 20000.] {
            let (t, [own, usual]) = pair(true);
            let mut r = t.start();
            for (ahead, duty) in [(true, 1.), (true, 0.5), (false, 0.7)] {
                r.step(&[(0., 26, level(ahead)), (0., 27, level(!ahead))]);
                let f = r.pwm(25, hz, duty, 0.6);
                let [a, b] = [own, usual].map(|m| f.parts[&m].rpm);
                assert!(f.alerts.is_empty() && b.abs() > 80. && (b > 0.) == ahead && (a / b - 1.).abs() < 0.02, "{hz} Hz, {duty}: {a} {b} {:?}", f.alerts);
            }
        }
    }

    /// A transistor lets go of one end of the motor. Its current goes on through a diode.
    #[test]
    fn a_transistor_with_and_without_a_diode() {
        for diode in [true, false] {
            let turned = [true, false].map(|ours| {
                let mut t = Bench::new();
                let (bat, q) = (t.add(Kind::Battery, 6.), t.add(Kind::NMosfet, 0.));
                let (m, plus, minus) = if ours { (t.block("gear_motor.va", MOTOR.text), "p", "n") } else { (t.add(Kind::DcMotor, 0.), "+", "-") };
                for (a, b) in [((bat, "-"), (t.esp, "GND")), ((q, "S"), (t.esp, "GND")), ((q, "G"), (t.esp, "GPIO25")), ((q, "D"), (m, minus)), ((m, plus), (bat, "+"))] {
                    t.wire(a, b);
                }
                if diode {
                    let d = t.add(Kind::Diode, 0.);
                    t.wire((d, "A"), (q, "D"));
                    t.wire((d, "K"), (bat, "+"));
                }
                let mut r = t.start();
                r.step(&[]);
                let f = r.pwm(25, 1000., 0.5, 1.);
                assert!(f.alerts.is_empty(), "{:?}", f.alerts);
                f.parts[&m].rpm
            });
            // Without one it loses its current at each period, and turns more slowly.
            assert!((turned[1] > 140.) == diode && (turned[0] / turned[1] - 1.).abs() < 0.02, "{diode}: {turned:?}");
        }
    }

    #[test]
    fn two_of_them_drive_a_robot_like_the_built_in_ones() {
        use crate::world::scene::Scene;
        let ran = [true, false].map(|ours| {
            let mut t = Bench::new();
            let bat = t.add(Kind::Battery, 6.);
            t.wire((bat, "-"), (t.esp, "GND"));
            let motors = [0, 1].map(|_| {
                let (m, plus, minus) = if ours { (t.block("gear_motor.va", MOTOR.text), "p", "n") } else { (t.add(Kind::DcMotor, 0.), "+", "-") };
                t.wire((m, plus), (bat, "+"));
                t.wire((m, minus), (bat, "-"));
                m
            });
            let mut s = Scene::of(&t.c);
            assert_eq!(s.robot.wheels.iter().map(|w| w.part).collect::<Vec<_>>(), motors);
            s.floor.width = 90_000.;
            let mut e = crate::engine::builtin(t.c.clone(), t.b);
            e.set_scene(Some(s));
            [0.2, 1.8].map(|seconds| (0..(seconds / DT) as usize).map(|_| { e.follow(&[], DT); e.step(&BTreeMap::new(), DT).0 }).last().unwrap())
                .map(|f| (f.place.unwrap().motion.speed.0, f.parts[&motors[0]].rpm))
        });
        for (a, b) in ran[0].iter().zip(&ran[1]) {
            assert!(b.0 > 0.2 && (a.0 / b.0 - 1.).abs() < 0.03 && (a.1 / b.1 - 1.).abs() < 0.03, "{ran:?}");
        }
    }
}

/// Blocks that notice something, or keep it.
mod around {
    use super::*;
    use crate::own::verilog::{BATTERY, EXAMPLES, SENSOR};

    #[test]
    fn a_distance_sensor_follows_its_dial_and_the_world() {
        use crate::world::{scene::{Scene, Shape}, sense::Sense};
        let mut t = Bench::new();
        let n = t.block("ir_distance.va", SENSOR.text);
        for (leg, to) in [("vcc", "5V"), ("gnd", "GND"), ("out", "GPIO34")] {
            t.wire((n, leg), (t.esp, to));
        }
        let own = of(&t, n);
        assert_eq!((own.names(), own.dials.len()), (["vcc", "gnd", "out"].map(String::from).to_vec(), 3));
        t.c.part_mut(n).unwrap().set_dial(2, 10.);
        let mut r = t.start();
        let near = volts(&r.run(0.4), n, own, "out");
        assert!((near - 2.44).abs() < 0.05, "{near}");
        // It notices a change without starting anew, and takes its time.
        r.w.set_senses(&[(n, Sense::Dials(vec![(2, 80.)]))].into_iter().collect());
        let soon = volts(&r.run(0.02), n, own, "out");
        let late = volts(&r.run(0.4), n, own, "out");
        assert!((late - 0.40).abs() < 0.03 && soon > late + 0.8, "{near} {soon} {late}");

        // On the robot it looks ahead.
        let mut s = Scene::of(&t.c);
        assert_eq!(s.robot.mounts.iter().map(|m| m.part).collect::<Vec<_>>(), [n]);
        s.add(Shape::Box { length: 50., width: 600., height: 300., reflection: 80. }, [s.robot.at[0] + 500., s.robot.at[1]], 0.);
        // The wall around the floor is lower than the box, and it sees that too.
        let mut bare = s.clone();
        bare.things.clear();
        let seen = crate::world::place::Placed::start(&bare, &t.c).says(n, Kind::Own(own)).unwrap();
        assert!(seen != "400 cm" && seen.ends_with(" cm"), "{seen}");
        let mut e = crate::engine::builtin(t.c.clone(), t.b);
        e.set_scene(Some(s));
        let f = (0..200).map(|_| { e.follow(&[], DT); e.step(&BTreeMap::new(), DT).0 }).last().unwrap();
        let place = f.place.as_ref().unwrap();
        let Some(Sense::Dials(seen)) = place.senses.get(&n) else { panic!() };
        assert_eq!(place.says(n, Kind::Own(own)).as_deref(), Some("34 cm"));
        let want = (27.9 / seen[0].1).powf(0.87);
        assert!(seen[0].1 > 10. && seen[0].1 < 50. && (volts(&f, n, own, "out") - want).abs() < 0.05);
    }

    #[test]
    fn a_battery_gets_empty() {
        let mut t = Bench::new();
        let n = t.block("pack.va", BATTERY.text);
        t.wire((n, "n"), (t.esp, "GND"));
        t.resistor(1000., (n, "p"), (t.esp, "GND"));
        // 7.4 mA empty 0.005 mAh in 2.5 s.
        let own = of(&t, n);
        let mah = own.dials.iter().position(|d| d.label == "mah").unwrap();
        t.c.part_mut(n).unwrap().set_dial(mah, 0.005);
        let mut r = t.start();
        let [full, later, empty] = [0.1, 1.2, 1.7].map(|s| { let f = r.run(s); assert!(f.alerts.is_empty(), "{:?}", f.alerts); volts(&f, n, own, "p") });
        assert!((full - 7.36).abs() < 0.05 && (later - 6.45).abs() < 0.1 && empty.abs() < 0.05, "{full} {later} {empty}");
    }

    #[test]
    fn the_examples_get_a_free_name_and_work() {
        let dir = tempfile::tempdir().unwrap();
        for e in &EXAMPLES {
            for _ in 0..2 {
                let id = e.create(dir.path()).unwrap();
                assert!(own::is_id(&id), "{id}");
            }
        }
        let shelf = own::Shelf::of(dir.path());
        assert!(shelf.mistakes().is_empty(), "{:?}", shelf.mistakes());
        let names: Vec<_> = shelf.parts().iter().map(|o| o.verilog.as_ref().unwrap().module.clone()).collect();
        assert_eq!(names, ["gear_motor", "gear_motor2", "ir_distance", "ir_distance2", "pack", "pack2"]);
        let has = |text: &str| block("x.va", &format!("`include \"disciplines.vams\"\nmodule x(p, n, distance);\n inout p, n;\n input distance;\n electrical p, n, distance;\n real f;\n analog begin\n {text}\n end\nendmodule\n")).verilog.as_ref().unwrap().has_coil();
        assert!(has("V(p,n) <+ 1m*ddt(I(p,n)) + V(distance);") && has("f = 1m*I(p,n); V(p,n) <+ ddt(f);") && has("I(p,n) <+ idt(V(p,n))/1m;"));
        assert!(!has("I(p,n) <+ 1u*ddt(V(p,n)); // ddt(I(p))") && !has("V(p,n) <+ 5 + idt(I(p,n));") && !has("I(p,n) <+ V(p,n)/100;"));
        // A name that a module gives something else stays a leg.
        let own = block("y.v", "module y(input distance, input speed, output torque);\n assign torque = distance & speed;\nendmodule\n");
        assert!(own.names().iter().any(|n| n == "distance") && !own.is_motor());
    }
}
