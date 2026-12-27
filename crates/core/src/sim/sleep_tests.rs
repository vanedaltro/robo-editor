//! The same sketches asleep, compiled and interpreted.

use super::inside;
use super::tests::{Rig, field, launch};
use super::*;
use crate::board::by_id;
use crate::project::{Template, create};

const COUNTS: &str = r#"#include <Arduino.h>
RTC_DATA_ATTR int boots = 0;
RTC_DATA_ATTR float kept[3] = {1.5, 2, 3};
int plain = 7;
void setup() {
  Serial.begin(115200);
  pinMode(4, OUTPUT);
  digitalWrite(4, HIGH);
  boots++;
  plain++;
  kept[1] += 0.5;
  Serial.printf("boots:%d plain:%d kept:%.1f first:%.1f cause:%d since:%lu\n", boots, plain, kept[1], kept[0], (int)esp_sleep_get_wakeup_cause(), millis());
  delay(100);
  esp_sleep_enable_timer_wakeup(300000);
  esp_deep_sleep_start();
  Serial.println("never");
}
void loop() {}
"#;

const DOZES: &str = r#"
#include "esp_sleep.h"
void setup() {
  Serial.begin(115200);
  pinMode(4, OUTPUT);
  pinMode(5, OUTPUT);
  digitalWrite(4, HIGH);
  esp_sleep_enable_timer_wakeup(250 * 1000);
}
void loop() {
  static int n = 0;
  unsigned long from = millis();
  esp_light_sleep_start();
  Serial.printf("dozed:%lu cause:%d n:%d\n", millis() - from, (int)esp_sleep_get_wakeup_cause(), ++n);
  delay(20);
}
"#;

const BUTTON: &str = r#"
#include "driver/rtc_io.h"
void setup() {
  Serial.begin(115200);
  if (esp_sleep_get_wakeup_cause() == ESP_SLEEP_WAKEUP_EXT0) Serial.println("pressed");
  else if (esp_sleep_get_wakeup_cause() == ESP_SLEEP_WAKEUP_EXT1) Serial.printf("pins:%d\n", (int)(esp_sleep_get_ext1_wakeup_status() >> 32));
  Serial.printf("refused:%d\n", esp_sleep_enable_ext0_wakeup(GPIO_NUM_5, 0) != ESP_OK);
  rtc_gpio_pullup_en(GPIO_NUM_33);
  rtc_gpio_pulldown_dis(GPIO_NUM_33);
  SET_UP
  esp_deep_sleep_start();
}
void loop() {}
"#;

fn button(which: &str) -> String {
    let wake = if which == "ext0" { "esp_sleep_enable_ext0_wakeup(GPIO_NUM_33, 0);" } else { "esp_sleep_enable_ext1_wakeup(1ULL << 33, ESP_EXT1_WAKEUP_ALL_LOW);" };
    format!("#include <Arduino.h>\n{}", BUTTON.replace("SET_UP", wake))
}

type Seen = Arc<Mutex<Vec<(f64, Event)>>>;

/// Interpreted, with a frame for every step unless it is only `shown`.
fn inside(source: &str, shown: bool, change: impl Fn(&mut Circuit, &'static Board)) -> (Simulation, Seen, Circuit) {
    let (dir, board) = (tempfile::tempdir().unwrap(), by_id("esp32-devkit-v1").unwrap());
    let p = create(dir.path(), "sketch", Template::Blink, board).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), source).unwrap();
    let program = inside::compile(&p).unwrap_or_else(|f| panic!("{f:?}"));
    let mut circuit = Circuit::load(&p.root, board).unwrap();
    change(&mut circuit, board);
    let seen = Seen::default();
    let push = { let seen = seen.clone(); move |t: Duration, e| seen.lock().unwrap().push((t.as_secs_f64(), e)) };
    let sim = if shown { Simulation::inside(program, circuit.clone(), board, push) } else { Simulation::watched(program, circuit.clone(), board, push) };
    (sim, seen, circuit)
}

fn wire(c: &mut Circuit, board: &'static Board, a: (u32, &str), b: (u32, &str)) {
    let end = |c: &Circuit, (id, leg): (u32, &str)| crate::circuit::End { part: id, terminal: c.part(id).unwrap().terminal(leg, board).unwrap() };
    let (a, b) = (end(c, a), end(c, b));
    assert!(c.connect(a, b, 0));
}

fn with_button(c: &mut Circuit, board: &'static Board) -> u32 {
    let (b, esp) = (c.add(crate::circuit::Kind::Button, 40, 40), c.board_part().unwrap().id);
    wire(c, board, (b, "1"), (esp, "GPIO33"));
    wire(c, board, (b, "2"), (esp, "GND"));
    b
}

fn lines(seen: &Seen) -> Vec<(f64, String)> {
    seen.lock().unwrap().iter().filter_map(|(t, e)| match e { Event::Line(l) | Event::Ended(l) => Some((*t, l.clone())), _ => None }).collect()
}

/// What `COUNTS` prints each time it starts.
fn counted(lines: &[String]) {
    let boots: Vec<&String> = lines.iter().filter(|l| l.starts_with("boots")).collect();
    assert!(boots.len() >= 3, "{lines:?}");
    for (i, l) in boots.iter().enumerate() {
        let want = [i as f64 + 1., 8., 2.5 + i as f64 * 0.5, 1.5, if i == 0 { 0. } else { 4. }];
        assert_eq!(["boots", "plain", "kept", "first", "cause"].map(|n| field(l, n)), want, "{l}");
        assert!(field(l, "since") < 50., "{l}");
    }
    assert!(lines.iter().any(|l| l == "Simulated board goes into deep sleep for 0.3 s.") && lines.iter().any(|l| l == "Simulated board woke up by its timer."), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("never")));
}

#[test]
fn deep_sleep_starts_the_program_anew_and_keeps_what_it_should() {
    let (sim, seen, c) = inside(COUNTS, false, |_, _| {});
    (0..150).for_each(|_| sim.tick());
    let all = lines(&seen);
    counted(&all.iter().map(|l| l.1.clone()).collect::<Vec<_>>());
    let starts: Vec<f64> = all.iter().filter(|l| l.1.starts_with("boots")).map(|l| l.0).collect();
    assert!(starts.windows(2).all(|w| (w[1] - w[0] - 0.4).abs() < 0.021), "{starts:?}");
    // The pins let go meanwhile, and the board takes little.
    let seen = seen.lock().unwrap();
    let at = |t: f64| seen.iter().find_map(|(s, e)| match e { Event::Frame(f) if *s >= t => Some(f.clone()), _ => None }).unwrap();
    let (awake, asleep) = (at(starts[1] + 0.05), at(starts[1] + 0.25));
    let esp = c.board_part().unwrap().id;
    assert!(awake.pins[&4].driven && awake.pins[&4].high && !asleep.pins[&4].driven, "{:?} {:?}", awake.pins[&4], asleep.pins[&4]);
    assert!(awake.parts[&esp].level == 1. && asleep.parts[&esp].level == 0. && asleep.parts[&esp].amps < 0.0061 && awake.parts[&esp].amps > 0.05,
        "{:?} {:?}", awake.parts, asleep.parts);
    drop(seen);
    // A reset forgets everything.
    sim.reset();
    (0..5).for_each(|_| sim.tick());
}

#[test]
fn light_sleep_goes_on_where_it_was_and_takes_its_time() {
    let (sim, seen, _) = inside(&DOZES.replace("#include \"esp_sleep.h\"", "#include <Arduino.h>\n#include <esp_sleep.h>"), false, |_, _| {});
    (0..300).for_each(|_| sim.tick());
    let all: Vec<String> = lines(&seen).into_iter().map(|l| l.1).filter(|l| l.starts_with("dozed")).collect();
    assert!((10..=11).contains(&all.len()) && field(&all[8], "n") == 9., "{all:?}");
    assert!(all.iter().all(|l| (250. ..=251.).contains(&field(l, "dozed")) && field(l, "cause") == 4.), "{all:?}");
    let seen = seen.lock().unwrap();
    let light = |f: &Frame| f.parts.values().any(|p| p.level == 0.5 && p.amps > 0.006 && p.amps < 0.0069);
    assert!(seen.iter().any(|(_, e)| matches!(e, Event::Frame(f) if light(f) && f.pins[&4].high && f.pins[&4].driven)));
}

#[test]
fn a_button_wakes_the_board() {
    for which in ["ext0", "ext1"] {
        let (sim, seen, c) = inside(&button(which), false, |c, b| { with_button(c, b); });
        let id = c.parts.iter().find(|p| p.kind == crate::circuit::Kind::Button).unwrap().id;
        (0..200).for_each(|_| sim.tick());
        assert!(lines(&seen).iter().any(|l| l.1 == "refused:1") && !lines(&seen).iter().any(|l| l.1.contains("woke")), "{:?}", lines(&seen));
        sim.set_pressed([id].into());
        (0..5).for_each(|_| sim.tick());
        sim.set_pressed(Default::default());
        (0..50).for_each(|_| sim.tick());
        let all: Vec<String> = lines(&seen).into_iter().map(|l| l.1).collect();
        let want = if which == "ext0" { "pressed" } else { "pins:2" };
        assert!(all.iter().any(|l| l == want) && all.iter().any(|l| l == "Simulated board woke up by a pin."), "{all:?}");
    }
}

#[test]
fn a_long_sleep_passes_quickly_on_the_screen_and_still_costs_the_battery() {
    let source = "#include <Arduino.h>\nvoid setup() { Serial.begin(115200); Serial.println(\"up\"); delay(1000); esp_deep_sleep(3600ULL * 1000000); }\nvoid loop() {}\n";
    let (sim, seen, c) = inside(source, true, |c, board| {
        let (b, esp) = (c.add(crate::circuit::Kind::Battery, 40, 40), c.board_part().unwrap().id);
        c.part_mut(b).unwrap().value = 5.;
        wire(c, board, (b, "+"), (esp, "5V"));
        wire(c, board, (b, "-"), (esp, "GND"));
    });
    let battery = c.parts.iter().find(|p| p.kind == crate::circuit::Kind::Battery).unwrap().id;
    let mut steps = 0;
    while lines(&seen).iter().filter(|l| l.1 == "up").count() < 2 {
        sim.advance(TICK);
        steps += 1;
        assert!(steps < 2000);
    }
    let up: Vec<f64> = lines(&seen).iter().filter(|l| l.1 == "up").map(|l| l.0).collect();
    assert!((up[1] - up[0] - 3601.).abs() < 0.05, "{up:?}");
    let last = seen.lock().unwrap().iter().rev().find_map(|(_, e)| match e { Event::Frame(f) => Some(f.parts[&battery]), _ => None }).unwrap();
    // 2000 mAh at 6.02 mA on average.
    assert!((last.angle - 332.).abs() < 3., "{last:?}");
}

fn all(r: &Rig, until: &str, count: usize) -> Vec<String> {
    let mut out = Vec::new();
    r.until(until, |e| {
        if let Event::Line(l) = e {
            out.push(l.clone());
        }
        (out.iter().filter(|l| l.starts_with(until)).count() >= count).then_some(())
    });
    out
}

#[test]
fn compiled_programs_sleep_deeply_in_the_same_way() {
    let r = launch(Template::Blink, "esp32-devkit-v1", Some(COUNTS));
    counted(&all(&r, "boots", 4));
}

#[test]
fn a_compiled_program_need_not_be_waited_for() {
    let source = "#include <Arduino.h>\nRTC_DATA_ATTR int n;\nvoid setup() { Serial.begin(115200); Serial.printf(\"up:%d\\n\", ++n); esp_deep_sleep(600 * 1000000ULL); }\nvoid loop() {}\n";
    let r = launch(Template::Blink, "esp32-devkit-v1", Some(source));
    let from = Instant::now();
    r.line("up again", |l| l == "up:2");
    assert!(from.elapsed() < Duration::from_secs(29));
}

#[test]
fn compiled_programs_sleep_lightly_in_the_same_way() {
    super::tests::undisturbed(|| {
        let r = launch(Template::Blink, "esp32-devkit-v1", Some(&format!("#include <Arduino.h>\n{DOZES}")));
        let said = all(&r, "dozed", 5);
        for (i, l) in said.iter().filter(|l| l.starts_with("dozed")).enumerate() {
            assert!((250. ..=255.).contains(&field(l, "dozed")) && field(l, "cause") == 4. && field(l, "n") == i as f64 + 1., "{said:?}");
        }
    });
}

#[test]
fn a_button_wakes_a_compiled_program() {
    let mut r = launch(Template::Blink, "esp32-devkit-v1", Some(&button("ext1")));
    let id = with_button(&mut r.circuit, by_id("esp32-devkit-v1").unwrap());
    r.sim.set_circuit(r.circuit.clone());
    r.line("sleep", |l| l.contains("until a pin wakes it"));
    r.until("asleep", |e| matches!(e, Event::Frame(f) if f.parts.values().any(|p| p.level == 0.)).then_some(()));
    r.sim.set_pressed([id].into());
    r.line("wake", |l| l == "Simulated board woke up by a pin.");
    r.line("cause", |l| l == "pins:2");
}
