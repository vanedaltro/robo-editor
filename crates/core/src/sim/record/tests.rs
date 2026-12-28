use super::*;
use crate::board::by_id;
use crate::capture::{Analog, Channels, Digital, Mark, Uart};
use crate::circuit::{Circuit, End, Kind};
use crate::engine;
use crate::live;
use crate::project::{Template, create};
use crate::sim::Event;
use crate::sim::tests::{Rig, TURN, launch, start};
use std::time::{Duration, Instant};

const MS: Ns = 1_000_000;

/// A circuit with the board and a resistor and capacitor in series: GPIO25, R, C, GND.
fn filter(ohms: f64, farads: f64) -> (Circuit, End, End) {
    let board = by_id("esp32-devkit-v1").unwrap();
    let mut c = Circuit::new(board);
    let esp = c.board_part().unwrap().id;
    let (r, k) = (c.add(Kind::Resistor, 40, 40), c.add(Kind::Capacitor, 40, 60));
    c.part_mut(r).unwrap().value = ohms;
    c.part_mut(k).unwrap().value = farads * 1e6;
    let end = |c: &Circuit, part: u32, name: &str| End { part, terminal: c.part(part).unwrap().terminal(name, board).unwrap() };
    for (a, b) in [((esp, "GPIO25"), (r, "1")), ((r, "2"), (k, "+")), ((k, "-"), (esp, "GND"))] {
        let (a, b) = (end(&c, a.0, a.1), end(&c, b.0, b.1));
        assert!(c.connect(a, b, 0));
    }
    let (from, to) = (end(&c, r, "1"), end(&c, k, "+"));
    (c, from, to)
}

fn sketch(body: &str) -> Rig {
    launch(Template::Blink, "esp32-devkit-v1", Some(&format!("#include <Arduino.h>\n{body}")))
}

/// Waits until the recording satisfies `ok`, and returns a copy of it.
fn wait(r: &Rig, what: &str, ok: impl Fn(&Channels) -> bool) -> Channels {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        let channels = r.sim.recording().lock().unwrap().channels().clone();
        if ok(&channels) {
            return channels;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{what}: {:?}", r.sim.recording().lock().unwrap().channels().digital);
}

fn edges(d: &Digital) -> Vec<Edge> {
    d.edges(Ns::MIN, Ns::MAX).collect()
}

/// How long the level was high or low, each time.
fn lengths(d: &Digital, high: bool) -> Vec<Ns> {
    edges(d).windows(2).filter(|w| w[0].rising == high).map(|w| w[1].at - w[0].at).collect()
}

fn middle(mut v: Vec<Ns>) -> Ns {
    v.sort();
    v[v.len() / 2]
}

fn length(a: &Analog) -> Ns {
    a.extent().map_or(0, |(from, to)| to - from)
}

#[test]
fn a_square_wave_made_by_hand_keeps_its_times_and_is_not_called_pwm() {
    let r = sketch("void setup() { pinMode(4, OUTPUT); pinMode(5, OUTPUT); digitalWrite(5, HIGH); }\n\
        void loop() { for (int i = 0; i < 100; i++) { digitalWrite(4, 1); delayMicroseconds(200); digitalWrite(4, 0); delayMicroseconds(600); } }\n");
    r.sim.set_probes(vec![Point::Level(4), Point::Level(5)]);
    let c = wait(&r, "edges", |c| c.digital[0].len() > 1000);
    assert_eq!((c.digital[0].name.as_str(), c.digital[0].late), ("GPIO4", 0));
    let (high, low) = (middle(lengths(&c.digital[0], true)), middle(lengths(&c.digital[0], false)));
    assert!((200_000..215_000).contains(&high) && (600_000..620_000).contains(&low), "{high} {low}");
    assert!(c.digital[1].len() < 2 && c.digital[1].last_level() == Some(true));
    // A line that never changes is still known to the end.
    assert_eq!(c.digital[0].extent().unwrap().1, c.digital[1].extent().unwrap().1);
    r.until("live pins", |e| match e {
        Event::Frame(f) => {
            let p = live::from_simulation(f, &crate::board::BOARDS[0]);
            (p[&4].moved && p[&4].driven == Some(true) && p[&4].pwm.is_none() && p[&5].high && !p[&5].moved).then_some(())
        }
        _ => None,
    });
}

#[test]
fn hardware_pwm_shows_its_frequency_and_duty() {
    let r = sketch("void setup() { pinMode(16, INPUT_PULLUP); pinMode(17, INPUT_PULLDOWN); ledcAttach(4, 5000, 10); ledcWrite(4, 256); ledcAttach(5, 40000, 8); ledcWrite(5, 128); delay(1000); ledcWrite(4, 768); }\nvoid loop() { delay(1); }\n");
    r.sim.set_probes(vec![Point::Level(4), Point::Level(5)]);
    let c = wait(&r, "both duties", |c| lengths(&c.digital[0], true).last().is_some_and(|l| *l > 140_000));
    let high = lengths(&c.digital[0], true);
    assert!(high.iter().all(|h| (h - 50_000).abs() < 3 || (h - 150_000).abs() < 3), "{high:?}");
    let rises: Vec<_> = edges(&c.digital[0]).into_iter().filter(|e| e.rising).map(|e| e.at).collect();
    assert!(rises.windows(2).all(|w| (w[1] - w[0] - 200_000).abs() < 3), "one phase throughout");
    assert_eq!(middle(lengths(&c.digital[1], true)), 12_500);
    r.until("live pins", |e| match e {
        Event::Frame(f) => {
            let p = live::from_simulation(f, &crate::board::BOARDS[0]);
            (p[&4].pwm == Some((0.75, 5000.)) && p[&4].high && p[&4].driven == Some(true)
                && p[&16].high && p[&16].driven == Some(false) && !p[&16].moved && p[&16].pwm.is_none()
                && !p[&17].high && p[&17].volts.is_some_and(|v| v < 0.1)).then_some(())
        }
        _ => None,
    });
}

#[test]
fn text_sent_bit_by_bit_is_read_by_the_decoder() {
    let r = sketch("void put(uint8_t b) { digitalWrite(4, 0); delayMicroseconds(208);\n\
        for (int i = 0; i < 8; i++) { digitalWrite(4, b >> i & 1); delayMicroseconds(208); } digitalWrite(4, 1); delayMicroseconds(208); }\n\
        void setup() { pinMode(4, OUTPUT); digitalWrite(4, 1); }\n\
        void loop() { delay(20); put('H'); put('i'); }\n");
    r.sim.set_probes(vec![Point::Level(4)]);
    let c = wait(&r, "20 bytes", |c| c.digital[0].len() > 200);
    let notes = Uart { baud: 4800, ..Uart::default() }.decode(&c.digital[0]);
    let text: String = notes.iter().filter_map(|n| match n.mark { Mark::Data(v) => char::from_u32(v), _ => None }).collect();
    // On a busy computer some bits get too long.
    assert!(text.matches("Hi").count() >= 3, "{notes:?}");
}

#[test]
fn a_capacitor_charges_along_its_curve_and_edits_and_restarts_keep_the_probes() {
    let (circuit, input, output) = filter(10_000., 1e-6);
    let mut r = sketch("void setup() { pinMode(25, OUTPUT); digitalWrite(25, HIGH); }\n\
        void loop() { delay(60); digitalWrite(25, !digitalRead(25)); }\n");
    r.sim.set_circuit(circuit.clone());
    std::thread::sleep(Duration::from_millis(100));
    r.sim.set_probes(vec![Point::Volts(input), Point::Level(25), Point::Volts(output)]);
    // The time constant is 10 ms.
    let curve = |c: &Channels, tau: Ns| {
        let last = c.analog[1].extent()?.1;
        let rise = edges(&c.digital[0]).into_iter().rfind(|e| e.rising && e.at + 5 * tau < last)?.at;
        let v = |channel: usize, at| c.analog[channel].volts_at(at);
        Some([v(0, rise - 1000)?, v(0, rise + 1000)?, v(1, rise)?, v(1, rise + tau)?, v(1, rise + 2 * tau)?])
    };
    let c = wait(&r, "a charge", |c| length(&c.analog[1]) > 400 * MS && curve(c, 10 * MS).is_some());
    let v = curve(&c, 10 * MS).unwrap();
    let grown = |n: f64| v[2] + (3.3 - v[2]) * (1. - (-n).exp());
    assert!(v[0] < 0.02 && v[1] > 3.27 && v[2] < 0.05, "a clean step at the input: {v:?}");
    assert!((v[3] - grown(1.)).abs() < 0.04 && (v[4] - grown(2.)).abs() < 0.04, "{v:?}");
    let named: Vec<_> = c.analog.iter().map(|a| a.name.clone()).collect();
    assert_eq!(named, ["Voltage", "Voltage"], "this rig does not tell the names");

    // Ten times faster, without a new recording.
    let mut quick = circuit.clone();
    quick.parts.iter_mut().find(|p| p.kind == Kind::Resistor).unwrap().value = 1000.;
    r.sim.set_circuit(quick);
    let c = wait(&r, "the new curve", |c| curve(c, MS).is_some_and(|v| v[3] > 1.9));
    assert!(length(&c.analog[1]) > 400 * MS, "the old signal is still there");

    // A part that is gone gives no voltage, instead of a made-up one.
    let mut cut = circuit.clone();
    cut.remove(output.part);
    r.sim.set_circuit(cut);
    wait(&r, "the input goes on alone", |c| c.analog[0].extent().unwrap().1 > c.analog[1].extent().unwrap().1 + 300 * MS);

    r.sim.set_circuit(circuit);
    let before = r.sim.recording().lock().unwrap().channels().digital[0].extent().unwrap().1;
    r.sim.reset();
    let c = wait(&r, "a new clock", |c| c.digital[0].extent().is_some_and(|(_, to)| to < before && to > 200 * MS));
    let first = edges(&c.digital[0])[0];
    assert!(first.rising && first.at < 50 * MS, "setup() is on the picture: {first:?}");
    assert!(c.analog[1].extent().is_some());
    r.circuit = Circuit::default();
}

#[test]
fn channels_are_named_after_what_they_measure() {
    let (circuit, input, output) = filter(1000., 1e-6);
    let sim = crate::sim::Simulation::start("/nowhere".into(), circuit, by_id("esp32-devkit-v1").unwrap(), |_| {});
    sim.recording().lock().unwrap().set_span(5 * MS);
    sim.set_probes(vec![Point::Volts(output), Point::Level(4), Point::Volts(input)]);
    let recording = sim.recording();
    let c = recording.lock().unwrap();
    assert_eq!(c.channels().analog.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Capacitor +", "Resistor 1"]);
    assert_eq!((c.channels().digital[0].name.as_str(), c.span()), ("GPIO4", 5 * MS));
}

#[test]
fn rust_programs_reach_the_scope_too() {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", Template::RustBlink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.rs"), r#"
#![no_std]
#![no_main]
use esp_backtrace as _;
use esp_println as _;
use esp_hal::{delay::Delay, gpio::{DriveMode, Level, Output, OutputConfig}, ledc::{LSGlobalClkSource, Ledc, LowSpeed, channel, timer}, main, time::Rate};
use esp_hal::ledc::{channel::ChannelIFace, timer::TimerIFace};
esp_bootloader_esp_idf::esp_app_desc!();
#[main]
fn main() -> ! {
    let p = esp_hal::init(esp_hal::Config::default());
    let mut pin = Output::new(p.GPIO25, Level::Low, OutputConfig::default());
    let mut ledc = Ledc::new(p.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut t = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    t.configure(timer::config::Config { duty: timer::config::Duty::Duty10Bit, clock_source: timer::LSClockSource::APBClk, frequency: Rate::from_khz(2) }).unwrap();
    let mut c = ledc.channel(channel::Number::Channel0, p.GPIO4);
    c.configure(channel::config::Config { timer: &t, duty_pct: 25, drive_mode: DriveMode::PushPull }).unwrap();
    let delay = Delay::new();
    loop {
        pin.set_high();
        delay.delay_micros(300);
        pin.set_low();
        delay.delay_micros(700);
    }
}
"#).unwrap();
    let (circuit, _, output) = filter(1000., 1e-6);
    circuit.save(&p.root).unwrap();
    let r = start(TURN.lock().unwrap_or_else(|e| e.into_inner()), dir, &p, engine::builtin);
    r.sim.set_probes(vec![Point::Level(25), Point::Level(4), Point::Volts(output)]);
    let c = wait(&r, "edges", |c| c.digital[0].len() > 400 && c.analog[0].len() > 400);
    let (high, low) = (middle(lengths(&c.digital[0], true)), middle(lengths(&c.digital[0], false)));
    assert!((300_000..320_000).contains(&high) && (700_000..730_000).contains(&low), "{high} {low}");
    assert_eq!(middle(lengths(&c.digital[1], true)), 125_000);
    // The middle one of all, because a busy computer stretches some of the pulses.
    let turn = |rising: bool| {
        let mut v: Vec<f64> = edges(&c.digital[0]).iter().filter(|e| e.rising == rising).filter_map(|e| c.analog[0].volts_at(e.at)).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let (lo, hi) = (turn(true), turn(false));
    // 0.3 ms up and 0.7 ms down with 1 ms: 0.68 V and 1.35 V in theory.
    assert!((lo - 0.68).abs() < 0.2 && (hi - 1.35).abs() < 0.2, "ripple from {lo} to {hi}");
}

/// Reports without a sketch, on a circuit that divides GPIO25 by two.
struct Desk {
    recorder: Recorder,
    world: Box<dyn Engine>,
}

impl Desk {
    fn new(points: Vec<Point>) -> Self {
        let shown = Shown { capture: Arc::new(Mutex::new(Capture::new(3000))), points: Mutex::new((1, points)) };
        for p in &shown.points.lock().unwrap().1 {
            match p {
                Point::Level(_) => shown.capture.lock().unwrap().add_digital(""),
                Point::Volts(_) => shown.capture.lock().unwrap().add_analog(""),
            };
        }
        let mut d = Self { recorder: Recorder::new(Arc::new(shown)), world: engine::builtin(filter(100., 1e-6).0, by_id("esp32-devkit-v1").unwrap()) };
        assert!(d.recorder.choose(&mut *d.world) && !d.recorder.choose(&mut *d.world));
        d
    }
    fn feed(&mut self, lines: &[&str]) -> Channels {
        self.recorder.reports.lock().unwrap().extend(lines.iter().map(|l| Report::parse(l).unwrap()));
        self.recorder.feed(&mut *self.world);
        self.recorder.shown.capture.lock().unwrap().channels().clone()
    }
}

#[test]
fn reports_of_another_choice_or_without_a_beginning_are_ignored_and_gaps_stay_empty() {
    let mut d = Desk::new(vec![Point::Level(4)]);
    assert_eq!(d.feed(&["9 5000 1 0 4 1", "1 5000 0 1000 4 1"]).digital[0].extent(), None);
    let c = d.feed(&["1 5000 1 1000 4 u1 500 4 0", "1 9000 0 6000 4 1"]);
    assert_eq!(edges(&c.digital[0]), [Edge { at: 1500, rising: false }, Edge { at: 6000, rising: true }]);
    assert_eq!(c.digital[0].extent(), Some((1000, 9000)));
    let c = d.feed(&["1 20000 1 15000 4 0 1000 4 1"]);
    assert_eq!(c.digital[0].extent(), Some((15_000, 20_000)), "nobody knows what happened before");
    assert_eq!(edges(&c.digital[0]), [Edge { at: 16_000, rising: true }]);
    // PWM too fast to keep every edge of a long report.
    let c = d.feed(&["1 100020000 0 20000 4 p0.5@1000000"]);
    assert!(c.digital[0].extent().unwrap().0 > 90 * MS && c.digital[0].len() == 3000);
    assert!(Report::parse("1 2 0 5 4").is_none() && Report::parse("1 2 0 5 4 x").is_none());
}

#[test]
fn an_unplugged_probe_reads_nothing_and_pull_resistors_show_their_real_voltage() {
    let (_, input, _) = filter(100., 1e-6);
    let mut d = Desk::new(vec![Point::Volts(input), Point::Volts(End { part: 999, terminal: 0 })]);
    let c = d.feed(&["1 50000000 1 0 25 1", "1 100000000 0 50000000 25 0 20000000 25 i0", "1 140000000 0"]);
    assert!(c.analog[1].is_empty());
    let v = |at: Ns| c.analog[0].volts_at(at).unwrap();
    assert!((v(49 * MS) - 3.3).abs() < 0.01 && v(69 * MS) < 0.01, "{} {}", v(49 * MS), v(69 * MS));
    assert!(v(139 * MS) < 0.05, "a floating pin keeps the capacitor's charge");
}
