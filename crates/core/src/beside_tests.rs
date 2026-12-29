use super::*;
use crate::board::by_id;
use crate::project::{Template, create};
use crate::sim::{Event, Simulation, inside};
use std::sync::Mutex;
use std::time::Duration;

fn board() -> &'static Board {
    by_id("esp32-devkit-v1").unwrap()
}

/// A project with this program and this circuit, which wants to run with it.
fn project(sketch: &str, circuit: &str) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, board()).unwrap();
    std::fs::write(p.main_file().unwrap(), format!("#include <Arduino.h>\n{sketch}")).unwrap();
    let mut s = schematic::import::import(circuit).schematic;
    s.beside = true;
    s.save(&p.root.join("filter.schem")).unwrap();
    (dir, Project::open(&p.root).unwrap())
}

type Seen = Arc<Mutex<(Vec<String>, Frame)>>;

fn launch(p: &Project) -> (Simulation, Seen) {
    let program = inside::compile(p).unwrap_or_else(|f| panic!("{f:?}"));
    let plan = of(p).unwrap().expect("it wants to run");
    let seen = Seen::default();
    let sim = Simulation::inside(program, (Circuit::new(p.board), Some(plan)), p.board, {
        let seen = seen.clone();
        move |_, e| match e {
            Event::Line(l) => seen.lock().unwrap().0.push(l),
            Event::Frame(f) => seen.lock().unwrap().1 = f,
            Event::Ended(why) => panic!("{why}"),
            _ => {}
        }
    });
    (sim, seen)
}

fn run(sim: &Simulation, seconds: f64) {
    (0..(seconds * 100.) as u32).for_each(|_| sim.advance(Duration::from_millis(10)));
}

#[test]
fn a_program_charges_a_capacitor_and_measures_it() {
    let sketch = "void setup() { Serial.begin(115200); pinMode(25, OUTPUT); digitalWrite(25, LOW); delay(100); Serial.println(analogReadMilliVolts(34)); digitalWrite(25, HIGH); delay(100); Serial.println(analogReadMilliVolts(34)); delay(900); Serial.println(analogReadMilliVolts(34)); analogWrite(25, 64); }\nvoid loop() { delay(1500); Serial.println(analogReadMilliVolts(34)); }\n";
    let (_dir, p) = project(sketch, "Filter\nR1 GPIO25 GPIO34 10k\nC1 GPIO34 0 10u\n.tran 1m 1\n");
    let (sim, seen) = launch(&p);
    run(&sim, 2.8);
    let seen = seen.lock().unwrap();
    let mv: Vec<f64> = seen.0.iter().filter_map(|l| l.trim().parse().ok()).collect();
    // A time constant is 100 ms.
    for (got, want) in mv.iter().zip([0., 2086., 3300., 828.]) {
        assert!((got - want).abs() < 200., "{mv:?}");
    }
    assert_eq!(mv.len(), 4, "{:?}", seen.0);
    let b = seen.1.beside.clone().unwrap();
    assert!(!b.over && b.results.problems.is_empty() && b.file == "filter.schem", "{b:?}");
    assert!(b.at > 2.5 && b.results.plot(crate::spice::PlotKind::Tran).is_some_and(|p| p.vector("gpio34").is_some()), "{b:?}");
    assert!(seen.1.alerts.is_empty());
}

#[test]
fn an_input_sees_every_edge_that_the_circuit_makes() {
    let sketch = "volatile int n = 0;\nvoid IRAM_ATTR up() { n++; }\nvoid setup() { Serial.begin(115200); pinMode(4, INPUT); attachInterrupt(digitalPinToInterrupt(4), up, RISING); }\nvoid loop() { delay(1000); Serial.println(n); }\n";
    let (_dir, p) = project(sketch, "Clock\nV1 a 0 pulse(0 3.3 0 1u 1u 0.5m 1m)\nR1 a GPIO4 1k\nR2 GPIO4 0 100k\n");
    let (sim, seen) = launch(&p);
    run(&sim, 2.2);
    let n: Vec<f64> = seen.lock().unwrap().0.iter().filter_map(|l| l.trim().parse().ok()).collect();
    assert!((n[1] - n[0] - 1000.).abs() < 25., "{n:?}");
}

#[test]
fn nets_belong_to_pins_by_name() {
    let read = |text: &str| plan(&schematic::import::import(text).schematic, "a.schem", Path::new("."), board());
    let p = read("Names\nR1 IO25 a 1k\nR2 a GPIO34 1k\nR3 3V3 a 1k\nC1 a 0 1u\nV1 5V 0 5\nR4 5V a 10k\n").unwrap();
    assert_eq!(p.pins, [(25, "IO25".to_string()), (34, "GPIO34".to_string())]);
    assert_eq!(p.supplies, [("3V3".to_string(), 3.3)], "the drawing has its own 5 V");
    let e = read("None\nR1 a 0 1k\nV1 a 0 5\n").unwrap_err();
    assert!(e.contains("no net is called after a pin of the ESP32") && e.contains("GPIO"), "{e}");
    let e = read("Two\nR1 IO25 0 1k\nR2 GPIO25 0 1k\n").unwrap_err();
    assert!(e.contains("two nets"), "{e}");
}

#[test]
fn trouble_in_the_circuit_leaves_the_program_running() {
    let sketch = "void setup() { Serial.begin(115200); }\nvoid loop() { delay(100); Serial.println(\"here\"); }\n";
    // Two sources that fight have no solution.
    let (_dir, p) = project(sketch, "Fight\nV1 GPIO4 0 3\nV2 GPIO4 0 5\n");
    let (sim, seen) = launch(&p);
    run(&sim, 1.);
    let s = seen.lock().unwrap();
    assert!(s.0.iter().filter(|l| l.contains("here")).count() > 5);
    assert!(s.1.beside.as_ref().unwrap().over && s.1.alerts.iter().any(|a| a.1.starts_with("filter.schem has stopped")), "{:?}", s.1.alerts);
    drop(s);
    // Two that want to run, and none.
    let text = std::fs::read_to_string(p.root.join("filter.schem")).unwrap();
    std::fs::write(p.root.join("other.schem"), &text).unwrap();
    assert!(of(&p).unwrap_err().contains("only one can"));
    for f in ["filter.schem", "other.schem"] {
        let off = Schematic { beside: false, ..Schematic::from_text(&text).unwrap() };
        assert!(!off.to_text().contains("with_program"));
        off.save(&p.root.join(f)).unwrap();
    }
    assert!(of(&p).unwrap().is_none());
}

#[test]
fn the_scope_shows_the_pin_as_the_schematic_has_it() {
    let sketch = "void setup() { ledcAttach(25, 1000, 8); ledcWrite(25, 128); }\nvoid loop() { delay(10); }\n";
    let (_dir, p) = project(sketch, "Filter\nR1 GPIO25 GPIO34 1k\nC1 GPIO34 0 1u\n");
    let (sim, _seen) = launch(&p);
    let part = crate::circuit::Part::new(Kind::Board);
    let c = Circuit::new(p.board);
    let id = c.parts.iter().find(|p| p.kind == Kind::Board).unwrap().id;
    let end = End { part: id, terminal: part.terminal("GPIO34", p.board).unwrap() };
    run(&sim, 0.1);
    sim.set_probes(vec![crate::scope::Point::Volts(end)]);
    run(&sim, 0.5);
    let r = sim.recording();
    let r = r.lock().unwrap();
    let volts: Vec<f64> = r.channels().analog[0].within(400_000_000, 500_000_000).map(|s| s.volts as f64).collect();
    let (least, most) = volts.iter().fold((9f64, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
    // It fills and empties a little with every period, between 1.25 and 2.05 V.
    assert!((1.15..1.35).contains(&least) && (1.95..2.15).contains(&most), "{least} {most}");
}

#[test]
fn the_template_holds_its_voltage_on_every_kind_of_board() {
    for id in ["esp32-devkit-v1", "esp32-c3-supermini", "arduino-uno", "arduino-due"] {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "steady", Template::Circuit, by_id(id).unwrap()).unwrap();
        let (sim, seen) = launch(&p);
        run(&sim, 2.5);
        let seen = seen.lock().unwrap();
        let line = seen.0.last().unwrap();
        let volts: f64 = line.split("volts:").nth(1).and_then(|v| v.trim().parse().ok()).unwrap_or_else(|| panic!("{id}: {line}"));
        let b = seen.1.beside.clone().unwrap();
        let real = b.pins.iter().find(|p| p.0 == p_analog(id)).unwrap().1;
        assert!((volts - 1.5).abs() < 0.06 && (real - 1.5).abs() < 0.1, "{id}: {line}, {:?}", b.pins);
    }
}

fn p_analog(id: &str) -> u8 {
    by_id(id).unwrap().suggested.analog
}

#[test]
fn a_pin_of_the_program_holds_its_net() {
    let mut s = schematic::examples::between_pins("GPIO25", "GPIO34");
    assert!(schematic::check(&s).is_empty(), "{:?}", schematic::check(&s));
    s.beside = false;
    assert!(schematic::check(&s).iter().any(|f| f.message.contains("Nothing fixes the voltage")));
    // Another name is no pin.
    let mut s = schematic::examples::between_pins("GPIOx", "sensor");
    s.beside = true;
    assert!(!schematic::check(&s).is_empty());
}

/// Microseconds until a program sees what it did itself, through a resistor of the circuit.
const ECHO: &str = "void setup() { Serial.begin(115200); pinMode(25, OUTPUT); pinMode(4, INPUT); }\nvoid loop() { static bool up = false; up = !up; unsigned long t = micros(); digitalWrite(25, up); while (digitalRead(4) != up && micros() - t < 100000) delayMicroseconds(50); Serial.println(micros() - t); delay(23); }\n";
const WIRE: &str = "Wire\nR1 GPIO25 GPIO4 1k\nC1 GPIO4 0 1n\n";

fn delays(lines: &[String]) -> Vec<f64> {
    lines.iter().filter_map(|l| l.trim().parse().ok()).skip(3).collect()
}

#[test]
fn the_circuit_answers_within_a_few_milliseconds() {
    let (_dir, p) = project(ECHO, WIRE);
    let (sim, seen) = launch(&p);
    run(&sim, 1.5);
    let us = delays(&seen.lock().unwrap().0);
    let mean = us.iter().sum::<f64>() / us.len() as f64;
    println!("inside: mean {mean} of {us:?}");
    assert!(us.len() > 20 && mean < 5000. && us.iter().all(|t| *t < 7000.), "{us:?}");
}

/// The same as a program of its own, which runs in real time.
fn compiled(dir: tempfile::TempDir, p: &Project) -> crate::sim::tests::Rig {
    let plan = of(p).unwrap();
    crate::sim::tests::start(crate::sim::tests::TURN.lock().unwrap_or_else(|e| e.into_inner()), dir, p, |circuit, board| engine((circuit, plan).into(), board))
}

#[test]
fn a_fast_signal_keeps_its_pace_in_a_compiled_program() {
    crate::sim::tests::undisturbed(|| {
        // How many of 400 periods of 1 ms are not that long.
        let sketch = "volatile unsigned long before = 0; volatile int n = 0, odd = 0;\nvoid IRAM_ATTR up() { unsigned long now = micros(); if (n++ && (now - before < 700 || now - before > 1300)) odd++; before = now; }\nvoid setup() { Serial.begin(115200); pinMode(4, INPUT); delay(300); attachInterrupt(digitalPinToInterrupt(4), up, RISING); }\nvoid loop() { if (n >= 400) { Serial.println(odd); delay(100); } }\n";
        let (dir, p) = project(sketch, "Clock\nV1 a 0 pulse(0 3.3 0 1u 1u 0.5m 1m)\nR1 a GPIO4 1k\nR2 GPIO4 0 100k\n");
        let rig = compiled(dir, &p);
        let odd: u32 = rig.line("a count", |l| l.trim().parse::<u32>().is_ok()).trim().parse().unwrap();
        println!("odd periods: {odd}");
        assert!(odd < 40, "{odd}");
    });
}

#[test]
fn the_circuit_answers_a_compiled_program_as_quickly() {
    let (dir, p) = project(ECHO, WIRE);
    let rig = compiled(dir, &p);
    let mut lines = Vec::new();
    while lines.len() < 40 {
        lines.push(rig.line("a delay", |l| l.trim().parse::<f64>().is_ok()));
    }
    let mut us = delays(&lines);
    us.sort_by(f64::total_cmp);
    println!("native: {us:?}");
    // Usually 6 to 8 ms, depending on the computer. With steps of 10 ms none was below 17.
    assert!(us.len() > 20 && us[us.len() / 2] < 12000., "{us:?}");
}
