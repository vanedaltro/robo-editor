//! Circuits to start from. Each one is tested against the textbook.

use super::{Directive, Label, LabelKind, Note, Part, Point, Schematic, Setup, Wire, edit, pt};
use crate::spice::Analysis;

pub struct Example {
    pub slug: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub build: fn() -> Schematic,
}

pub static EXAMPLES: &[Example] = &[
    Example { slug: "rc-low-pass", name: "RC low-pass", description: "A resistor and a capacitor that let slow signals through", build: rc_low_pass },
    Example { slug: "amplifier", name: "Transistor amplifier", description: "One transistor in common-emitter circuit, gain about 170", build: amplifier },
    Example { slug: "active-filter", name: "Op-amp filter", description: "Sallen-Key low-pass at 1 kHz without a peak", build: active_filter },
    Example { slug: "timer-555", name: "Blinker with a 555", description: "The timer as an oscillator at 690 Hz", build: timer },
    Example { slug: "motor-driver", name: "Motor driver", description: "MOSFET, flyback diode and a motor at half speed", build: motor_driver },
    Example { slug: "buck-converter", name: "Buck converter", description: "Makes 5 V from 12 V with a coil", build: buck },
];

pub fn by_slug(slug: &str) -> Option<&'static Example> {
    EXAMPLES.iter().find(|e| e.slug == slug)
}

/// Draws a schematic from numbers.
struct Draw {
    s: Schematic,
    next: u32,
}

impl Draw {
    fn new(title: &str, analyses: &[&str]) -> Self {
        let analyses = analyses.iter().map(|a| Setup { analysis: Analysis::parse(a).expect("written here"), on: true }).collect();
        Self { s: Schematic { title: title.into(), analyses, ..Schematic::default() }, next: 1 }
    }
    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }
    fn part(&mut self, symbol: &str, name: &str, value: &str, at: (i32, i32), turn: u8, params: &[(&str, &str)]) {
        let id = self.id();
        let params = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        self.s.sheets[0].parts.push(Part { id, symbol: symbol.into(), name: name.into(), value: value.into(), params, at: pt(at.0, at.1), turn, mirror: false });
    }
    fn wires(&mut self, ways: &[&[(i32, i32)]]) {
        for way in ways {
            for p in way.windows(2) {
                let id = self.id();
                self.s.sheets[0].wires.push(Wire { id, from: pt(p[0].0, p[0].1), to: pt(p[1].0, p[1].1) });
            }
        }
    }
    fn label(&mut self, kind: LabelKind, text: &str, (x, y): (i32, i32), turn: u8) {
        let id = self.id();
        self.s.sheets[0].labels.push(Label { id, kind, text: text.into(), at: pt(x, y), turn });
    }
    fn grounds(&mut self, places: &[(i32, i32)]) {
        places.iter().for_each(|p| self.label(LabelKind::Ground, "", *p, 0));
    }
    fn power(&mut self, text: &str, places: &[(i32, i32)]) {
        places.iter().for_each(|p| self.label(LabelKind::Power, text, *p, 0));
    }
    fn names(&mut self, names: &[(&str, (i32, i32))]) {
        names.iter().for_each(|(t, p)| self.label(LabelKind::Net, t, *p, 0));
    }
    fn note(&mut self, text: &str, (x, y): (i32, i32)) {
        let id = self.id();
        self.s.sheets[0].notes.push(Note { id, text: text.into(), at: pt(x, y) });
    }
    #[allow(dead_code)]
    fn directive(&mut self, text: &str, at: Point) {
        let id = self.id();
        self.s.sheets[0].directives.push(Directive { id, text: text.into(), at });
    }
    fn done(mut self) -> Schematic {
        edit::tidy(&mut self.s.sheets[0], &mut self.next);
        self.s
    }
}

/// A filter between two pins of a board, which runs with the program of a new project.
pub fn between_pins(out: &str, sensor: &str) -> Schematic {
    let mut d = Draw::new("Filter for the program", &[".tran 100u 1"]);
    d.s.beside = true;
    d.part("resistor", "R1", "10k", (6, 0), 3, &[]);
    d.part("capacitor", "C1", "10u", (11, 2), 0, &[]);
    d.wires(&[&[(0, 0), (4, 0)], &[(8, 0), (15, 0)]]);
    d.grounds(&[(11, 4)]);
    d.names(&[(out, (0, 0)), (sensor, (15, 0))]);
    d.note(&format!("The program drives {out} and measures {sensor}."), (0, 8));
    d.note("Simulate the program to see both.", (0, 10));
    d.done()
}

fn rc_low_pass() -> Schematic {
    let mut d = Draw::new("RC low-pass", &[".ac dec 20 10 1meg", ".tran 5u 5m"]);
    d.part("vsine", "V1", "1", (0, 2), 0, &[("ac", "1")]);
    d.part("resistor", "R1", "1k", (6, 0), 3, &[]);
    d.part("capacitor", "C1", "100n", (11, 2), 0, &[]);
    d.wires(&[&[(0, 0), (4, 0)], &[(8, 0), (15, 0)]]);
    d.grounds(&[(0, 4), (11, 4)]);
    d.names(&[("in", (1, 0)), ("out", (13, 0))]);
    d.note("Corner at 1 / (2 pi R1 C1) = 1.59 kHz", (0, 8));
    d.done()
}

fn amplifier() -> Schematic {
    let mut d = Draw::new("Transistor amplifier", &[".op", ".ac dec 20 10 10meg", ".tran 5u 5m"]);
    d.part("vdc", "V2", "12", (-7, 12), 0, &[]);
    d.part("vsine", "V1", "5m", (0, 12), 0, &[("ac", "1")]);
    d.part("polarized", "C1", "10u", (4, 10), 1, &[]);
    d.part("resistor", "R1", "68k", (8, 4), 0, &[]);
    d.part("resistor", "R2", "12k", (8, 14), 0, &[]);
    d.part("npn", "Q1", "2N3904", (12, 10), 0, &[]);
    d.part("resistor", "R3", "4.7k", (13, 4), 0, &[]);
    d.part("resistor", "R4", "1k", (13, 14), 0, &[]);
    d.part("polarized", "C2", "100u", (18, 14), 0, &[]);
    d.part("polarized", "C3", "10u", (19, 7), 3, &[]);
    d.part("resistor", "R5", "47k", (23, 9), 0, &[]);
    d.wires(&[
        &[(0, 10), (2, 10)], &[(6, 10), (10, 10)], &[(8, 6), (8, 10), (8, 12)], &[(13, 6), (13, 8)], &[(13, 7), (17, 7)], &[(21, 7), (26, 7)], &[(13, 12), (18, 12)],
    ]);
    d.power("VCC", &[(-7, 10), (8, 2), (13, 2)]);
    d.grounds(&[(-7, 14), (0, 14), (8, 16), (13, 16), (18, 16), (23, 11)]);
    d.names(&[("in", (1, 10)), ("collector", (13, 7)), ("out", (24, 7))]);
    d.done()
}

fn active_filter() -> Schematic {
    let mut d = Draw::new("Op-amp filter", &[".ac dec 40 10 100k", ".tran 5u 5m"]);
    d.part("vdc", "V2", "12", (-8, 0), 0, &[]);
    d.part("vdc", "V3", "12", (-8, 9), 0, &[]);
    d.part("vsine", "V1", "1", (0, 6), 0, &[("ac", "1")]);
    d.part("resistor", "R1", "10k", (4, 4), 3, &[]);
    d.part("resistor", "R2", "10k", (10, 4), 3, &[]);
    d.part("capacitor", "C2", "11n", (13, 7), 0, &[]);
    d.part("capacitor", "C1", "22n", (12, -5), 3, &[]);
    d.part("opamp", "U1", "", (18, 3), 0, &[]);
    d.wires(&[
        &[(0, 4), (2, 4)], &[(6, 4), (8, 4)], &[(12, 4), (15, 4)], &[(13, 4), (13, 5)], &[(7, 4), (7, -5), (10, -5)], &[(14, -5), (23, -5), (23, 3)], &[(15, 2), (15, -2), (23, -2)], &[(21, 3), (26, 3)],
    ]);
    d.power("VCC", &[(-8, -2), (18, 1)]);
    d.label(LabelKind::Power, "VEE", (-8, 11), 2);
    d.label(LabelKind::Power, "VEE", (18, 5), 2);
    d.grounds(&[(-8, 2), (0, 8), (13, 9)]);
    d.label(LabelKind::Ground, "", (-8, 7), 2);
    d.names(&[("in", (0, 4)), ("out", (24, 3))]);
    d.note("Corner at 1 / (2 pi R sqrt(C1 C2)) = 1.02 kHz", (0, 13));
    d.done()
}

fn timer() -> Schematic {
    let mut d = Draw::new("Blinker with a 555", &[".tran 5u 10m 0 5u uic"]);
    d.part("vdc", "V1", "5", (0, 9), 0, &[]);
    d.part("ne555", "U1", "", (12, 10), 0, &[]);
    d.part("resistor", "R1", "1k", (23, 5), 0, &[]);
    d.part("resistor", "R2", "10k", (23, 11), 0, &[]);
    d.part("capacitor", "C1", "100n", (23, 19), 0, &[("ic", "0")]);
    d.part("capacitor", "C2", "10n", (19, 13), 0, &[]);
    d.wires(&[
        &[(8, 7), (6, 7), (6, 5)], &[(8, 9), (6, 9), (6, 7)], &[(8, 11), (6, 11), (6, 17), (23, 17)], &[(8, 13), (6, 13)], &[(16, 7), (20, 7)], &[(16, 9), (23, 9)], &[(23, 7), (23, 9)], &[(23, 13), (23, 17)], &[(16, 11), (19, 11)],
    ]);
    d.power("VCC", &[(0, 7), (6, 5), (23, 3)]);
    d.grounds(&[(0, 11), (16, 13), (19, 15), (23, 21)]);
    d.names(&[("out", (18, 7)), ("cap", (12, 17))]);
    d.note("Period = 0.693 (R1 + 2 R2) C1 = 1.46 ms", (0, 24));
    d.done()
}

fn motor_driver() -> Schematic {
    let mut d = Draw::new("Motor driver", &[".tran 1u 5m"]);
    d.part("vdc", "V2", "12", (-6, 14), 0, &[]);
    d.part("vpulse", "V1", "5", (1, 14), 0, &[("width", "25u"), ("period", "50u"), ("rise", "100n"), ("fall", "100n")]);
    d.part("resistor", "R1", "10", (6, 12), 3, &[]);
    d.part("resistor", "R2", "10k", (9, 14), 0, &[]);
    d.part("nmos", "M1", "NFET", (12, 12), 0, &[]);
    d.part("resistor", "RM", "2", (13, -2), 0, &[]);
    d.part("inductor", "LM", "1m", (13, 2), 0, &[]);
    d.part("vdc", "VM", "3", (13, 6), 0, &[]);
    d.part("schottky", "D1", "1N5819", (20, 2), 2, &[]);
    d.wires(&[&[(1, 12), (4, 12)], &[(8, 12), (10, 12)], &[(13, 8), (13, 10)], &[(20, 4), (20, 9), (13, 9)], &[(20, 0), (20, -4), (13, -4)]]);
    d.power("VCC", &[(-6, 12), (13, -4)]);
    d.grounds(&[(-6, 16), (1, 16), (9, 16), (13, 14)]);
    d.names(&[("pwm", (2, 12)), ("drain", (16, 9))]);
    d.note("RM, LM and VM are the motor: winding and the voltage\nthat it makes while it turns. D1 takes over its current\nwhen M1 switches off.", (-6, 20));
    d.done()
}

fn buck() -> Schematic {
    let mut d = Draw::new("Buck converter", &[".tran 0.1u 4m 0 0.2u"]);
    d.part("vdc", "V1", "12", (0, 8), 0, &[]);
    d.part("vpulse", "V2", "12", (6, 13), 0, &[("width", "5.4u"), ("period", "10u"), ("rise", "50n"), ("fall", "50n")]);
    d.part("pmos", "M1", "PFET", (6, 7), 3, &[]);
    d.part("schottky", "D1", "1N5819", (11, 8), 2, &[]);
    d.part("inductor", "L1", "47u", (17, 6), 3, &[]);
    d.part("polarized", "C1", "47u", (22, 8), 0, &[]);
    d.part("resistor", "R1", "5", (27, 8), 0, &[]);
    d.wires(&[&[(0, 6), (4, 6)], &[(8, 6), (15, 6)], &[(6, 9), (6, 11)], &[(19, 6), (30, 6)]]);
    d.grounds(&[(0, 10), (6, 15), (11, 10), (22, 10), (27, 10)]);
    d.names(&[("in", (1, 6)), ("switch", (12, 6)), ("gate", (6, 10)), ("out", (28, 6))]);
    d.note("M1 is on while its gate is low, 45 % of the time.", (0, 19));
    d.done()
}
