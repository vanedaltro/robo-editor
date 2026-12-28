//! What the board itself takes from its supply, how it sleeps, and how long a battery lasts.
//!
//! The numbers of the chips are from the tables in Espressif's datasheets, with the radio off:
//! ESP32 v5.3 table 4-2, ESP32-S3 v2.2 tables 5-9 and 5-10, ESP32-C3 v2.5 tables 5-8 and 5-9.

use crate::board::{Board, Chip};
use crate::check::Pads;
use crate::circuit::{Circuit, Kind, Nets, Value};
use crate::engine::Pin;
use std::collections::BTreeMap;

/// The settings of a battery beside its voltage.
pub const DIALS: &[Value] = &[Value { label: "Capacity", unit: "mAh", min: 10., max: 100_000., default: 2000., live: true }];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sleep {
    #[default]
    Awake,
    /// The program stands still and goes on afterwards.
    Light,
    /// Only a clock and a little memory have power. The program starts anew afterwards.
    Deep,
}

/// Amps that the chip takes.
pub fn chip(chip: Chip, sleep: Sleep) -> f64 {
    match (chip, sleep) {
        // 30 to 68 mA at 240 MHz, by what the program does.
        (Chip::Esp32, Sleep::Awake) => 0.05,
        (Chip::Esp32, Sleep::Light) => 8e-4,
        (Chip::Esp32, Sleep::Deep) => 1e-5,
        // One core busy, and the other idle.
        (Chip::Esp32S3, Sleep::Awake) => 0.051,
        (Chip::Esp32S3, Sleep::Light) => 2.4e-4,
        (Chip::Esp32S3, Sleep::Deep) => 7e-6,
        (Chip::Esp32C3, Sleep::Awake) => 0.023,
        (Chip::Esp32C3, Sleep::Light) => 1.3e-4,
        (Chip::Esp32C3, Sleep::Deep) => 5e-6,
        // Arduino boards. These are rough, and Solder does not know their ways to sleep.
        (Chip::Atmega328p, Sleep::Awake) => 0.01,
        (Chip::Atmega2560, Sleep::Awake) => 0.02,
        (Chip::Ra4m1 | Chip::Samd21, Sleep::Awake) => 0.008,
        (Chip::Sam3x8e, Sleep::Awake) => 0.07,
        _ => 1e-5,
    }
}

/// Amps for the rest of the board, which never sleeps: its regulator, its power light and its USB
/// chip. People measured 4 to 12 mA on boards like these, so this is a rough number.
pub fn rest(board: &Board) -> f64 {
    match board.id {
        // Made for batteries: 14 µA with the chip in deep sleep, says its maker.
        "xiao-esp32s3" => 7e-6,
        // These have a second chip for USB or WiFi.
        "arduino-uno" => 0.035,
        "arduino-mega" => 0.05,
        "arduino-due" => 0.06,
        "arduino-uno-r4-wifi" => 0.09,
        "arduino-uno-r4-minima" | "arduino-zero" => 0.025,
        "arduino-nano" => 0.01,
        _ => 0.006,
    }
}

/// Volts that the board's own regulator needs above what it gives.
pub const DROP: f64 = 0.5;
/// Volts between VIN and the 5V pin.
pub const VIN_DROP: f64 = 1.5;
/// Below this the chip resets itself.
pub const LEAST: f64 = 2.8;

/// Where the board gets its power.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Feed {
    #[default]
    Usb,
    /// A battery at its 5V pin, or one behind a regulator, a switch or a diode.
    V5,
    V3,
    /// A battery at VIN, which has a regulator to 5 V.
    Vin,
}

pub fn feed(c: &Circuit, nets: &Nets, pads: &Pads, board: &Board) -> Feed {
    let at = |id: u32, name: &str| c.part(id).and_then(|p| p.terminal(name, board)).map(|t| nets.of(id, t));
    let reaches = |from: Option<usize>, other: Option<usize>| {
        let Some(from) = from.filter(|n| Some(*n) != pads.gnd) else { return false };
        let closed = |n: usize| Some(n) == pads.gnd || Some(n) == other || pads.gpio.values().any(|g| *g == n);
        let mut seen = vec![from];
        let mut next = 0;
        while let Some(&n) = seen.get(next) {
            next += 1;
            for p in &c.parts {
                let legs: &[&str] = match p.kind {
                    Kind::Battery if at(p.id, "+") == Some(n) && at(p.id, "-") == pads.gnd && pads.gnd.is_some() => return true,
                    Kind::Diode => &["A", "K"],
                    Kind::Button => &["1", "2"],
                    Kind::Resistor if p.value <= 10. => &["1", "2"],
                    Kind::Relay => &["COM", "NO", "NC"],
                    Kind::Regulator => &["IN", "OUT"],
                    Kind::NMosfet | Kind::PMosfet => &["D", "S"],
                    Kind::Npn | Kind::Pnp => &["C", "E"],
                    _ => continue,
                };
                let ends: Vec<usize> = legs.iter().filter_map(|l| at(p.id, l)).collect();
                if ends.contains(&n) {
                    for e in ends {
                        if !closed(e) && !seen.contains(&e) {
                            seen.push(e);
                        }
                    }
                }
            }
        }
        false
    };
    if reaches(pads.vin, pads.v5) { Feed::Vin } else if reaches(pads.v5, pads.v3) { Feed::V5 } else if reaches(pads.v3, pads.v5) { Feed::V3 } else { Feed::Usb }
}

/// A time that a battery lasts, for people. Longer than two years it loses its charge by itself.
pub fn lasts(hours: f64) -> String {
    let n = |x: f64, one: &str| if x.round() == 1. { format!("1 {one}") } else { format!("{x:.0} {one}s") };
    match hours {
        h if h < 1. / 60. => "less than a minute".into(),
        h if h < 1. => format!("{:.0} min", h * 60.),
        h if h < 10. => format!("{h:.1} h"),
        h if h < 72. => format!("{h:.0} h"),
        h if h < 24. * 90. => n(h / 24., "day"),
        h if h < 24. * 730. => n(h / 730., "month"),
        _ => "over 2 years".into(),
    }
}

/// Why the chip woke up, with the numbers that ESP-IDF gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Ext0 = 2,
    Ext1 = 3,
    Timer = 4,
    Gpio = 7,
}

impl Cause {
    pub fn name(self) -> &'static str {
        match self {
            Cause::Timer => "its timer",
            _ => "a pin",
        }
    }
}

/// A sleep that the program asked for, and what ends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Nap {
    pub deep: bool,
    /// Seconds until the timer, if it is set.
    timer: Option<f64>,
    ext0: Option<(u8, bool)>,
    ext1: (u64, u64),
    low: u64,
    high: u64,
    /// Pins with a pull resistor that works in deep sleep.
    ups: u64,
    downs: u64,
    /// Seconds slept so far.
    pub slept: f64,
}

impl Nap {
    /// How many numbers `esp_sleep.h` gives.
    pub const WORDS: usize = 9;

    /// From those numbers, in the order of `solderPlan` in that file.
    pub fn new(w: [u64; Self::WORDS]) -> Self {
        Self {
            deep: w[0] != 0,
            timer: (w[1] != u64::MAX).then_some(w[1] as f64 / 1e6),
            ext0: (w[2] > 0).then(|| (((w[2] - 1) >> 1) as u8, (w[2] - 1) & 1 == 1)),
            ext1: (w[3], w[4]),
            low: w[5],
            high: w[6],
            ups: w[7],
            downs: w[8],
            slept: 0.,
        }
    }

    pub fn sleep(&self) -> Sleep {
        if self.deep { Sleep::Deep } else { Sleep::Light }
    }

    /// Seconds that are left, if the timer is set.
    pub fn left(&self) -> Option<f64> {
        self.timer.map(|t| (t - self.slept).max(0.))
    }

    /// Lets time pass. Returns why it ends, and which pins did it.
    pub fn step(&mut self, dt: f64, high: impl Fn(u8) -> bool) -> Option<(Cause, u64)> {
        self.slept += dt;
        // The circuit needs a step to see that the pins were let go.
        if self.slept > dt * 1.5 {
            let now = |mask: u64, want: bool| (0..64u8).filter(|g| mask >> g & 1 == 1 && high(*g) == want).fold(0u64, |m, g| m | 1 << g);
            if let Some((g, want)) = self.ext0
                && high(g) == want
            {
                return Some((Cause::Ext0, 1 << g));
            }
            let (mask, mode) = self.ext1;
            let hit = now(mask, mode == 1);
            if hit != 0 && (mode != 0 || hit == mask) {
                return Some((Cause::Ext1, hit));
            }
            let hit = now(self.low, false) | now(self.high, true);
            if hit != 0 {
                return Some((Cause::Gpio, hit));
            }
        }
        self.left().filter(|t| *t < 1e-6).map(|_| (Cause::Timer, 0))
    }

    /// What the pins do meanwhile. In deep sleep the chip lets go of them. In light sleep they
    /// keep their levels, but nothing makes PWM.
    pub fn pins(&self, held: &BTreeMap<u8, Pin>, is_pwm: impl Fn(u8) -> bool) -> BTreeMap<u8, Pin> {
        held.keys().copied().chain((0..64).filter(|g| (self.ups | self.downs) >> g & 1 == 1)).map(|g| {
            let pin = if self.deep {
                if self.ups >> g & 1 == 1 { Pin::PullUp } else if self.downs >> g & 1 == 1 { Pin::PullDown } else { Pin::Input }
            } else {
                match held.get(&g) {
                    Some(Pin::Drive { .. }) if is_pwm(g) => Pin::Drive { duty: 0., hz: 1000. },
                    p => p.copied().unwrap_or(Pin::Input),
                }
            };
            (g, pin)
        }).collect()
    }

    /// For the monitor.
    pub fn story(&self) -> String {
        let pins = self.ext0.is_some() || self.ext1.0 | self.low | self.high != 0;
        match self.timer {
            Some(t) => format!("Simulated board goes into deep sleep for {t} s{}.", if pins { " or until a pin wakes it" } else { "" }),
            None if pins => "Simulated board goes into deep sleep until a pin wakes it.".into(),
            None => "Simulated board goes into deep sleep. Nothing is set up to wake it, so only a reset does.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::engine::{self, Engine, Frame};

    struct Rig {
        c: Circuit,
        board: &'static Board,
        esp: u32,
    }

    impl Rig {
        fn new() -> Self {
            let board = by_id("esp32-devkit-v1").unwrap();
            let c = Circuit::new(board);
            Self { esp: c.board_part().unwrap().id, c, board }
        }
        fn add(&mut self, kind: Kind, model: usize, value: f64) -> u32 {
            let id = self.c.add(kind, 60, 20 * self.c.parts.len() as i32);
            let p = self.c.part_mut(id).unwrap();
            (p.model, p.value) = (model, value);
            id
        }
        fn wire(&mut self, a: (u32, &str), b: (u32, &str)) {
            let end = |c: &Circuit, (id, leg): (u32, &str)| crate::circuit::End { part: id, terminal: c.part(id).unwrap().terminal(leg, self.board).unwrap() };
            let (a, b) = (end(&self.c, a), end(&self.c, b));
            assert!(self.c.connect(a, b, 0));
        }
        /// A battery at a pin of the board.
        fn battery(&mut self, volts: f64, pin: &str) -> u32 {
            let (b, esp) = (self.add(Kind::Battery, 0, volts), self.esp);
            self.wire((b, "+"), (esp, pin));
            self.wire((b, "-"), (esp, "GND"));
            b
        }
        fn feed(&self) -> Feed {
            let nets = self.c.nets(self.board);
            feed(&self.c, &nets, &crate::check::pads(&self.c, &nets, self.board), self.board)
        }
    }

    fn run(e: &mut dyn Engine, seconds: f64) -> Frame {
        (0..(seconds * 100.) as u32).map(|_| e.step(&BTreeMap::new(), 0.01).0).last().unwrap()
    }

    #[test]
    fn a_battery_feeds_the_board_and_lasts_far_longer_when_it_sleeps() {
        let mut r = Rig::new();
        let b = r.battery(5., "5V");
        assert_eq!(r.feed(), Feed::V5);
        let mut e = engine::builtin(r.c.clone(), r.board);
        let f = run(&mut *e, 2.);
        assert!((f.parts[&b].amps - 0.056).abs() < 1e-3 && f.alerts.is_empty(), "{:?} {:?}", f.parts[&b], f.alerts);
        // 2000 mAh at 56 mA.
        assert!((f.parts[&b].angle - 35.7).abs() < 0.5, "{}", f.parts[&b].angle);
        assert_eq!(f.parts[&b].reading(Kind::Battery).unwrap(), "56.0 mA, lasts 36 h");
        assert_eq!(f.parts[&r.esp].reading(Kind::Board).unwrap(), "awake, 56.0 mA");

        // Awake for two seconds of each hour, and asleep for the rest of it.
        e.set_sleep(Sleep::Deep);
        run(&mut *e, 1.);
        assert!(e.rest(3597.));
        let f = run(&mut *e, 0.1);
        let mean = (0.056 * 2. + 0.00601 * 3598.) / 3600.;
        assert!((f.parts[&b].angle as f64 - 2. / mean).abs() < 5., "{} {}", f.parts[&b].angle, 2. / mean);
        assert_eq!(f.parts[&r.esp].reading(Kind::Board).unwrap(), "deep sleep, 6.0 mA");
        // The charge that is gone lowers its voltage.
        assert!(f.parts[&b].level < 1. && e.rest(3600. * 400.));
        let f = run(&mut *e, 0.1);
        assert_eq!((f.parts[&b].level, f.parts[&b].reading(Kind::Battery).unwrap()), (0., "empty".into()));
        assert!(f.alerts.iter().any(|a| a.0 == b && a.1.contains("empty")));
    }

    #[test]
    fn the_board_is_fed_through_regulators_and_switches_but_not_through_loads() {
        let mut r = Rig::new();
        let (b, u, s, esp) = (r.add(Kind::Battery, 0, 9.), r.add(Kind::Regulator, 0, 0.), r.add(Kind::Button, 0, 0.), r.esp);
        r.wire((b, "-"), (esp, "GND"));
        r.wire((u, "GND"), (esp, "GND"));
        r.wire((b, "+"), (s, "1"));
        r.wire((s, "2"), (u, "IN"));
        assert_eq!(r.feed(), Feed::Usb);
        r.wire((u, "OUT"), (esp, "5V"));
        assert_eq!(r.feed(), Feed::V5);
        let mut e = engine::builtin(r.c.clone(), r.board);
        let f = run(&mut *e, 0.5);
        assert!(f.alerts.iter().any(|a| a.0 == esp && a.1.contains("would reset")), "{:?}", f.alerts);
        e.set_pressed([s].into());
        let f = run(&mut *e, 0.5);
        assert!(f.alerts.is_empty() && (0.056..0.065).contains(&f.parts[&b].amps), "{:?} {:?}", f.alerts, f.parts[&b]);

        // A motor supply beside USB power is none of the board's.
        let mut r = Rig::new();
        let (b, m, esp) = (r.add(Kind::Battery, 0, 6.), r.add(Kind::DcMotor, 0, 0.), r.esp);
        r.wire((b, "-"), (esp, "GND"));
        r.wire((b, "+"), (m, "+"));
        r.wire((m, "-"), (esp, "5V"));
        assert_eq!(r.feed(), Feed::Usb);
    }

    #[test]
    fn what_the_pins_give_comes_from_the_battery_too() {
        let mut r = Rig::new();
        let (b, l, o, esp) = (r.battery(3.6, "3V3"), r.add(Kind::Led, 0, 0.), r.add(Kind::Resistor, 0, 100.), r.esp);
        r.wire((esp, "GPIO4"), (o, "1"));
        r.wire((o, "2"), (l, "A"));
        r.wire((l, "K"), (esp, "GND"));
        assert_eq!(r.feed(), Feed::V3);
        let mut e = engine::builtin(r.c.clone(), r.board);
        let pins = BTreeMap::from([(4, Pin::Drive { duty: 1., hz: 1000. })]);
        let f = (0..50).map(|_| e.step(&pins, 0.01).0).last().unwrap();
        assert!(f.parts[&l].amps > 0.005, "{:?}", f.parts[&l]);
        let takes = 0.056 + f.parts[&l].amps;
        assert!((f.parts[&b].amps - takes).abs() < 2e-3 && f.alerts.is_empty(), "{} {takes} {:?}", f.parts[&b].amps, f.alerts);
    }

    #[test]
    fn times_read_well() {
        let list = [(0.001, "less than a minute"), (0.5, "30 min"), (1.24, "1.2 h"), (35.7, "36 h"), (100., "4 days"), (24. * 91., "3 months"), (24. * 800., "over 2 years")];
        for (h, text) in list {
            assert_eq!(lasts(h), text);
        }
    }

    #[test]
    fn naps_end_with_their_timer_or_a_pin() {
        let none = [1, u64::MAX, 0, 0, 0, 0, 0, 0, 0];
        let mut n = Nap::new({ let mut w = none; w[1] = 30_000; w });
        assert_eq!((n.step(0.01, |_| true), n.step(0.01, |_| true), n.step(0.01, |_| true)), (None, None, Some((Cause::Timer, 0))));
        let ends = |i: usize, v: u64, mode: u64, high: &dyn Fn(u8) -> bool| {
            let mut w = none;
            (w[4], w[i]) = (mode, v);
            let mut n = Nap::new(w);
            (0..3).find_map(|_| n.step(0.01, high))
        };
        // GPIO33 when it is low, and when it is high.
        assert_eq!(ends(2, 1 + 33 * 2, 0, &|g| g != 33), Some((Cause::Ext0, 1 << 33)));
        assert_eq!(ends(2, 1 + 33 * 2 + 1, 0, &|g| g != 33), None);
        let mask = 1 << 25 | 1 << 26;
        assert_eq!(ends(3, mask, 0, &|g| g != 25), None, "all have to be low");
        assert_eq!(ends(3, mask, 0, &|_| false), Some((Cause::Ext1, mask)));
        assert_eq!(ends(3, mask, 2, &|g| g != 25), Some((Cause::Ext1, 1 << 25)));
        assert_eq!(ends(3, mask, 1, &|g| g == 26), Some((Cause::Ext1, 1 << 26)));
        assert_eq!(ends(5, 1 << 4, 0, &|_| false), Some((Cause::Gpio, 1 << 4)));
        let held = BTreeMap::from([(4, Pin::Drive { duty: 0.5, hz: 1000. }), (5, Pin::Drive { duty: 1., hz: 1000. })]);
        let on = |duty: f64| Pin::Drive { duty, hz: 1000. };
        let mut n = Nap::new({ let mut w = none; w[7] = 1 << 33; w });
        assert_eq!(n.pins(&held, |g| g == 4), BTreeMap::from([(4, Pin::Input), (5, Pin::Input), (33, Pin::PullUp)]));
        n.deep = false;
        assert_eq!(n.pins(&held, |g| g == 4), BTreeMap::from([(4, on(0.)), (5, on(1.)), (33, Pin::Input)]));
    }

    /// Compared with the same motor worked out in 2000 steps a period, apart from the solver.
    #[test]
    fn a_battery_gives_a_motor_on_pwm_what_it_really_takes() {
        use crate::project::{Template, create};
        let (dir, board) = (tempfile::tempdir().unwrap(), by_id("esp32-devkit-v1").unwrap());
        let p = create(dir.path(), "s", Template::MotorPid, board).unwrap();
        let c = Circuit::load(&p.root, board).unwrap();
        let id = |k: Kind| c.parts.iter().find(|p| p.kind == k).unwrap().id;
        let (battery, motor) = (id(Kind::Battery), id(Kind::EncoderMotor));
        let m = crate::motor::Motor::of(c.part(motor).unwrap());
        for hz in [200., 1000., 5000., 20000.] {
            for duty in [0.25, 0.5, 0.75] {
                let mut e = engine::builtin(c.clone(), board);
                let on = |duty: f64, hz: f64| Pin::Drive { duty, hz };
                let pins = BTreeMap::from([(25, on(duty, hz)), (26, on(1., hz)), (27, on(0., hz))]);
                let f = (0..400).map(|_| e.step(&pins, 0.01).0).last().unwrap();
                let (b, w) = (f.parts[&battery], f.parts[&motor]);
                let back = m.volts_per_rpm * w.rpm as f64;
                // What is lost between the battery and the motor besides.
                let more = ((b.volts as f64 * duty - back) / w.amps as f64 - m.ohms).max(0.);
                let (mut i, mut given, h) = (0., 0., 1. / hz / 2000.);
                for _ in 0..60 {
                    given = 0.;
                    for k in 0..2000 {
                        let v = if (k as f64) < duty * 2000. { b.volts as f64 } else { 0. };
                        i += h * (v - back - i * (m.ohms + more)) / m.henry;
                        given += if v > 0. { i / 2000. } else { 0. };
                    }
                }
                assert!((b.amps as f64 - given).abs() < 0.05 * given + 0.002, "{hz} Hz, {duty}: {} and {given}", b.amps);
            }
        }
    }
}
