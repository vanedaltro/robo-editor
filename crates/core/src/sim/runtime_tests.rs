//! What a sketch sees of the clock, its pins, interrupts and tasks. A small engine
//! takes the place of the circuit, so each test decides what the pins sense.

use super::tests::{Rig, TURN, field, launch_on, start, start_changed, undisturbed};
use crate::board::by_id;
use crate::engine::{Engine, Frame, Pin, Sensed};
use crate::project::{Template, create};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::time::Duration;

type Held = BTreeMap<u8, Pin>;

/// Calls a function with the pins and the number of the step.
struct Bench<F>(F, u32);

impl<F: FnMut(&Held, u32) -> Sensed + Send> Engine for Bench<F> {
    fn set_circuit(&mut self, _: crate::circuit::Circuit) {}
    fn set_pressed(&mut self, _: std::collections::HashSet<u32>) {}
    fn step(&mut self, pins: &Held, _: f64) -> (Frame, Sensed) {
        self.1 += 1;
        (Frame::default(), (self.0)(pins, self.1))
    }
}

fn run(body: &str, circuit: impl FnMut(&Held, u32) -> Sensed + Send + 'static) -> Rig {
    let source = format!("#include <Arduino.h>\n{body}");
    launch_on(Template::Blink, "esp32-devkit-v1", Some(&source), |_, _| Box::new(Bench(circuit, 0)))
}

fn volts(gpio: &[(u8, f64)]) -> Sensed {
    Sensed { gpio: gpio.iter().copied().collect(), ..Sensed::default() }
}

/// Runs a sketch with one of the simulator's own files changed.
fn run_changed(body: &str, circuit: impl FnMut(&Held, u32) -> Sensed + Send + 'static, change: impl FnOnce(String) -> String) -> Rig {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), format!("#include <Arduino.h>\n{body}")).unwrap();
    start_changed(turn, dir, &p, |_, _| Box::new(Bench(circuit, 0)), |files| {
        let path = files.join("runtime.cpp");
        let text = change(std::fs::read_to_string(&path).unwrap());
        std::fs::write(path, text).unwrap();
    })
}

/// GPIO25 has a pull-up outside the board, and GPIO34 shows what Solder holds for it.
fn mirror(pins: &Held, _: u32) -> Sensed {
    let (outside, held) = match pins.get(&25) {
        Some(Pin::Drive { duty, .. }) => (3.3 * duty, 3.3 * duty),
        _ => (3.3, 1.),
    };
    volts(&[(25, outside), (34, held)])
}

#[test]
fn an_output_has_the_level_that_was_written_whatever_the_pin_was_before() {
    let r = run(r#"
void show(const char *name) { delay(60); Serial.printf("%s:%d,read:%d\n", name, (int)analogReadMilliVolts(34), digitalRead(25)); }
void loop() {}
void setup() {
  pinMode(25, INPUT_PULLUP); delay(30); pinMode(25, OUTPUT); digitalWrite(25, HIGH); show("pullup");
  pinMode(25, OUTPUT); digitalWrite(25, HIGH); show("again");
  digitalWrite(25, LOW); show("low");
  pinMode(25, INPUT); delay(50); pinMode(25, OUTPUT); show("kept");
  pinMode(25, INPUT); digitalWrite(25, HIGH); pinMode(25, OUTPUT); show("before");
  pinMode(25, OUTPUT_OPEN_DRAIN); show("released");
  digitalWrite(25, LOW); show("pulled");
}
"#, mirror);
    for (name, mv, level) in [("pullup", 3300., 1.), ("again", 3300., 1.), ("low", 0., 0.), ("kept", 0., 0.), ("before", 3300., 1.),
        ("released", 1000., 1.), ("pulled", 0., 0.)] {
        let l = r.line(name, |l| l.starts_with(name));
        assert!((field(&l, name) - mv).abs() < 5. && field(&l, "read") == level, "{l}");
    }
}

#[test]
fn a_pin_that_was_pulsed_and_released_is_an_input() {
    let r = run(r#"
void setup() {
  pinMode(25, OUTPUT);
  for (int i = 0; i < 3; i++) { digitalWrite(25, i % 2); delayMicroseconds(20); }
  pinMode(25, INPUT);
}
void loop() { delay(50); Serial.printf("held:%d,read:%d\n", (int)analogReadMilliVolts(34), digitalRead(25)); }
"#, mirror);
    for _ in 0..3 {
        r.line("an input that follows the circuit", |l| l == "held:1000,read:1");
    }
    // And it stays one.
    let l = r.line("goes on", |l| l.starts_with("held"));
    assert_eq!(l, "held:1000,read:1");
}

#[test]
fn words_and_pins_from_just_before_an_empty_loop_arrive() {
    for stop in ["for (;;);", "while (true) {}"] {
        let motor = Arc::new(AtomicU32::new(0));
        let seen = motor.clone();
        let r = run(&format!(r#"
void setup() {{
  pinMode(25, OUTPUT); digitalWrite(25, HIGH);
  Serial.println("starting");
  delay(100);
  digitalWrite(25, LOW);
  Serial.println("No display found");
  printf("by printf\n");
  Serial.print("stopped");
  {stop}
}}
void loop() {{}}
"#), move |pins, _| {
            if let Some(Pin::Drive { duty, .. }) = pins.get(&25) {
                seen.store(1 + *duty as u32, SeqCst);
            }
            Sensed::default()
        });
        // On Windows printf() does not wait for what Serial has collected.
        let (first, second) = if cfg!(windows) { ("by printf", "No display found") } else { ("No display found", "by printf") };
        r.line("the first message", |l| l == first);
        r.line("the second", |l| l == second);
        r.line("even without the end of the line", |l| l == "stopped");
        assert_eq!(motor.load(SeqCst), 1, "the pin is low");
    }
}

#[test]
fn what_is_printed_in_parts_stays_one_line() {
    let r = run(r#"
void setup() { pinMode(25, OUTPUT); }
void loop() { Serial.print("a"); digitalWrite(25, !digitalRead(25)); delay(5); Serial.print("b"); digitalWrite(25, !digitalRead(25)); delay(5); Serial.println("c"); }
"#, |_, _| Sensed::default());
    for _ in 0..20 {
        assert_eq!(r.line("a line", |_| true), "abc");
    }
}

#[test]
fn the_last_words_before_a_crash_arrive() {
    let r = run("void setup() { delay(20); Serial.println(\"about to fail\"); volatile int *p = nullptr; *p = 1; }\nvoid loop() {}\n", |_, _| Sensed::default());
    r.line("the words", |l| l == "about to fail");
    r.until("the crash", |e| matches!(e, super::Event::Ended(why) if why.contains("bad pointer")).then_some(()));
}

/// Steps of the physics that each take 0 to 3 ms too long, as on a busy computer. The
/// clock of the sketch then waits at the end of every step.
fn late(ticks: &Arc<AtomicU32>) -> impl FnMut(&Held, u32) -> Sensed + Send + 'static {
    let ticks = ticks.clone();
    move |_, n| {
        ticks.store(n, SeqCst);
        std::thread::sleep(Duration::from_micros(10_000 + u64::from(n * 7919 % 3000)));
        Sensed::default()
    }
}

/// The clock of the sketch may wait for the physics, but not leave them.
fn check_clock(r: &Rig, ticks: &AtomicU32) {
    r.line("polls", |l| l.starts_with("back:"));
    let (from, first) = (ticks.load(SeqCst), field(&r.line("polls", |l| l.starts_with("back:")), "ms"));
    for _ in 0..12 {
        let l = r.line("polls", |l| l.starts_with("back:"));
        assert_eq!(field(&l, "back"), 0., "{l}");
    }
    let l = r.line("polls", |l| l.starts_with("back:"));
    let (steps, passed) = (f64::from(ticks.load(SeqCst) - from) * 10., field(&l, "ms") - first);
    assert!((steps - passed).abs() < 0.1 * steps + 60., "the physics took {steps} ms and the sketch {passed} ms");
}

#[test]
fn the_time_of_a_sketch_never_goes_back_nor_leaves_the_physics() {
    let ticks = Arc::new(AtomicU32::new(0));
    let r = run(r#"
void setup() {}
void loop() {
  static unsigned long last = 0, back = 0, shown = 0;
  for (int i = 0; i < 10000; i++) {
    unsigned long now = i % 3 ? micros() : esp_timer_get_time();
    if (now < last) back++;
    last = now;
  }
  if (millis() - shown > 500) { shown = millis(); Serial.printf("back:%lu,ms:%lu\n", back, shown); }
}
"#, late(&ticks));
    check_clock(&r, &ticks);
}

#[test]
fn a_rust_program_sees_its_circuit_at_once_and_time_that_never_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", Template::RustBlink, by_id("esp32-c3-supermini").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.rs"), r#"
#![no_std]
#![no_main]
use esp_backtrace as _;
use esp_hal::{delay::Delay, gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull}, main, time::{Duration, Instant}};
use esp_println::println;
esp_bootloader_esp_idf::esp_app_desc!();
#[main]
fn main() -> ! {
    let p = esp_hal::init(esp_hal::Config::default());
    let echo = Input::new(p.GPIO3, InputConfig::default());
    let measure = |pin: &mut Output| {
        pin.set_high();
        Delay::new().delay_micros(10);
        pin.set_low();
        let asked = Instant::now();
        while echo.is_low() {
            // None came. By now each look may take a while, which is not the width of one.
            if asked.elapsed() > Duration::from_millis(30) { return 0; }
        }
        let rose = Instant::now();
        while echo.is_high() {}
        rose.elapsed().as_micros()
    };
    let button = Input::new(p.GPIO7, InputConfig::default().with_pull(Pull::Up));
    println!("held:{}", button.is_low() as u8);
    let mut trigger = Output::new(p.GPIO10, Level::Low, OutputConfig::default());
    let mut other = Output::new(p.GPIO4, Level::Low, OutputConfig::default());
    for _ in 0..21 {
        println!("echo:{},other:{}", measure(&mut trigger), measure(&mut other));
    }
    let (mut last, mut shown, mut back) = (Instant::now(), Instant::now(), 0);
    loop {
        let now = Instant::now();
        back += (now < last) as u32;
        last = now;
        if now - shown > Duration::from_millis(500) {
            shown = now;
            println!("back:{back},ms:{}", now.duration_since_epoch().as_millis());
        }
    }
}
"#).unwrap();
    let ticks = Arc::new(AtomicU32::new(0));
    // A button on GPIO7 is held down.
    let mut wait = late(&ticks);
    let r = start(TURN.lock().unwrap_or_else(|e| e.into_inner()), dir, &p, |_, _| {
        Box::new(Bench(move |pins: &Held, n| {
            wait(pins, n);
            Sensed { echoes: vec![(3, 10, 5800)], ..volts(&[(7, 0.)]) }
        }, 0))
    });
    assert_eq!(r.line("the button", |l| l.starts_with("held")), "held:1");
    // Not each one, because a busy computer lets the program look too late at times.
    let widths: Vec<f64> = (0..21).map(|_| {
        let l = r.line("a distance", |l| l.starts_with("echo"));
        assert!(field(&l, "other") == 0., "another pin made the sensor measure: {l}");
        field(&l, "echo")
    }).collect();
    assert!(widths.iter().filter(|w| (**w - 5800.).abs() < 300.).count() >= 5, "{widths:?}");
    check_clock(&r, &ticks);
}

#[test]
fn a_rust_program_reads_a_shift_register() {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", Template::RustBlink, by_id("esp32-c3-supermini").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.rs"), r#"
#![no_std]
#![no_main]
use esp_backtrace as _;
use esp_hal::{delay::Delay, gpio::{Input, InputConfig, Level, Output, OutputConfig}, main};
use esp_println::println;
esp_bootloader_esp_idf::esp_app_desc!();
#[main]
fn main() -> ! {
    let p = esp_hal::init(esp_hal::Config::default());
    let data = Input::new(p.GPIO3, InputConfig::default());
    let mut load = Output::new(p.GPIO4, Level::High, OutputConfig::default());
    let mut clock = Output::new(p.GPIO10, Level::Low, OutputConfig::default());
    loop {
        Delay::new().delay_millis(50);
        load.set_low();
        load.set_high();
        let mut v = 0;
        for _ in 0..10 {
            v = v << 1 | data.is_high() as u32;
            clock.set_high();
            clock.set_low();
        }
        println!("{v:03x}");
    }
}
"#).unwrap();
    let r = start(TURN.lock().unwrap_or_else(|e| e.into_inner()), dir, &p, |_, _| {
        Box::new(Bench(|_: &Held, n| {
            let bits = if n < 100 { "110100101" } else { "001011000" };
            Sensed { answers: vec![crate::logic::Answer { data: 3, clock: Some(10), load: 4, inhibit: None, bits: bits.into() }], ..volts(&[(3, 1.5)]) }
        }, 0))
    });
    r.line("the first inputs", |l| l == "34b");
    r.line("the next ones", |l| l == "0b0");
}

#[test]
fn differences_of_micros_stay_right_after_seventy_minutes() {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), r#"
#include <Arduino.h>
void setup() {}
void loop() {
  static unsigned long first = micros(), last = first, worst = 0;
  unsigned long now = micros();
  worst = max(worst, now - last), last = now;
  if (now - first > 800000) { Serial.printf("first:%lu,worst:%lu\n", first, worst); delay(100); }
}
"#).unwrap();
    let r = start_changed(turn, dir, &p, |_, _| Box::new(Bench(|_: &Held, _| Sensed::default(), 0)), |files| {
        // The clock begins half a second before 32 bits are full.
        let path = files.join("runtime.cpp");
        let text = std::fs::read_to_string(&path).unwrap();
        let (zero, ahead) = ("granted{0}, lost{0}", "granted{4294500000000}, lost{-4294500000000}");
        assert!(text.contains(zero));
        std::fs::write(path, text.replace(zero, ahead)).unwrap();
    });
    let l = r.line("goes on past 32 bits", |l| l.starts_with("first"));
    assert!(field(&l, "first") > 4.29e9 && field(&l, "worst") < 1e7, "{l}");
}

#[test]
fn a_sketch_starts_in_a_circuit_that_is_already_powered() {
    // 2 V on GPIO35, GPIO4 pulled up outside, and a held button from GPIO27 to ground.
    let r = run(r#"
volatile int falls = 0;
void setup() {
  Serial.printf("knob:%d,high:%d", (int)analogReadMilliVolts(35), digitalRead(4));
  pinMode(27, INPUT_PULLUP); pinMode(26, INPUT_PULLUP);
  attachInterrupt(27, [] { falls = falls + 1; }, FALLING);
  Serial.printf(",held:%d,free:%d", digitalRead(27), digitalRead(26));
  delay(60);
  Serial.printf(",falls:%d\n", falls);
}
void loop() {}
"#, |pins, _| volts(&[(35, 2.), (4, 3.3), (27, 0.), (26, if pins.get(&26) == Some(&Pin::PullUp) { 3.3 } else { 0. })]));
    assert_eq!(r.line("the first readings", |l| l.starts_with("knob")), "knob:2000,high:1,held:0,free:1,falls:0");
}

#[test]
fn a_pull_up_that_is_set_again_leaves_a_held_button_low() {
    let r = run("void setup() {}\nvoid loop() { pinMode(27, INPUT_PULLUP); delay(40); Serial.printf(\"now:%d\\n\", digitalRead(27)); }\n", |_, _| volts(&[(27, 0.)]));
    for _ in 0..4 {
        assert_eq!(r.line("a reading", |l| l.starts_with("now")), "now:0");
    }
}

#[test]
fn deleting_another_task_ends_that_one_only() {
    let r = run(r#"
volatile int beats = 0;
TaskHandle_t h = nullptr;
void worker(void *) { for (;;) { beats = beats + 1; vTaskDelay(5); } }
void once(void *) { Serial.println("one shot"); vTaskDelete(nullptr); Serial.println("not over"); }
void setup() {
  xTaskCreate(worker, "w", 4096, nullptr, 1, &h);
  xTaskCreate(once, "o", 4096, nullptr, 1, nullptr);
  while (beats <= 5) delay(1);
  Serial.printf("handle:%d,beats:%d\n", h != nullptr, beats > 5);
  vTaskDelete(h);
  beats = 0;
}
void loop() { delay(50); Serial.printf("loop beats:%d\n", beats); }
"#, |_, _| Sensed::default());
    assert_eq!(r.line("the first task", |_| true), "one shot");
    assert_eq!(r.line("a handle", |_| true), "handle:1,beats:1");
    for _ in 0..4 {
        assert_eq!(r.line("loop goes on, the worker does not", |_| true), "loop beats:0");
    }
}

#[test]
#[cfg(unix)]
fn other_tasks_run_while_a_sketch_polls_or_spins() {
    for (wait, name) in [("while (millis() - from < 500) {}", "polls"), ("while (!done) {}", "spins"), ("while (!done) { for (volatile int i = 0; i < 1000; i++) {} Serial.available(); }", "both")] {
        let r = run(&format!(r#"
volatile int beats = 0;
volatile bool done = false;
void worker(void *) {{ for (;;) {{ beats = beats + 1; done = beats >= 40; delay(10); }} }}
// One that never waits must not stop the others.
void greedy(void *) {{ for (volatile long i = 0;; i = i + 1); }}
void setup() {{
  xTaskCreate(worker, "w", 4096, nullptr, 1, nullptr);
  xTaskCreate(greedy, "g", 4096, nullptr, 1, nullptr);
  unsigned long from = millis();
  {wait}
  Serial.printf("beats:%d\n", beats);
}}
void loop() {{}}
"#), |_, _| Sensed::default());
        let l = r.line(name, |l| l.starts_with("beats"));
        assert!(field(&l, "beats") >= 15., "{name}: {l}");
    }
}

/// Tasks are stopped anywhere in their code, also where they hold the lock of malloc().
#[test]
#[cfg(unix)]
fn tasks_that_work_with_memory_do_not_block_each_other() {
    let r = run(r#"
volatile unsigned rounds[3];
void worker(void *arg) {
  long me = (long)arg;
  for (;;) {
    for (int k = 0; k < 2000; k++) { String s = "round "; for (int i = 0; i < 40; i++) s += String(i * me); if (s.length() < 40) Serial.println("wrong"); }
    rounds[me] = rounds[me] + 1;
    Serial.printf("task %ld\n", me);
  }
}
void setup() { for (long i = 0; i < 3; i++) xTaskCreate(worker, "w", 4096, (void *)i, 1, nullptr); }
void loop() { delay(500); Serial.printf("least:%u\n", min(rounds[0], min(rounds[1], rounds[2]))); }
"#, |_, _| Sensed::default());
    let mut last = 0.;
    for _ in 0..10 {
        let least = field(&r.line("goes on", |l| { assert_ne!(l, "wrong"); l.starts_with("least") }), "least");
        assert!(least >= last);
        last = least;
    }
    assert!(last > 3., "{last}");
}

/// GPIO4 goes up and down every 40 ms.
fn square(_: &Held, n: u32) -> Sensed {
    volts(&[(4, if n % 8 < 4 { 0. } else { 3.3 })])
}

#[test]
#[cfg(unix)]
fn an_interrupt_ends_an_empty_wait() {
    let r = run(r#"
volatile int hits = 0;
int copy = 0;
void setup() {
  attachInterrupt(4, [] { hits = hits + 1; if (hits == 3) Serial.println("from the handler"); }, RISING);
  Serial.println("waiting");
  while (hits < 5) {}
  Serial.println("interrupt seen");
  noInterrupts();
  int before = hits;
  unsigned long from = millis();
  while (millis() - from < 300) {}
  copy = hits - before;
  interrupts();
  millis();
  Serial.printf("during:%d,after:%d\n", copy, hits - before);
}
void loop() {}
"#, square);
    for expected in ["waiting", "from the handler", "interrupt seen"] {
        assert_eq!(r.line(expected, |_| true), expected);
    }
    // Of the four edges in that time one is left, as on the chip. A new one may just follow.
    let l = r.line("the critical section", |_| true);
    assert!(field(&l, "during") == 0. && (1. ..=2.).contains(&field(&l, "after")), "{l}");
}

/// Windows cannot stop a thread for a moment like this, so there a sketch has to help.
#[test]
fn without_signals_an_empty_wait_is_explained_and_its_words_still_arrive() {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), r#"
#include <Arduino.h>
#include <chrono>
volatile int hits = 0;
void setup() {
  attachInterrupt(4, [] { hits = hits + 1; }, RISING);
  Serial.println("waiting");
  auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(2500);
  while (!hits && std::chrono::steady_clock::now() < until) {}
  Serial.println(hits ? "seen early" : "not seen");
  while (!hits) yield();
  Serial.println("seen");
}
void loop() {}
"#).unwrap();
    let r = start_changed(turn, dir, &p, |_, _| Box::new(Bench(square, 0)), |files| {
        let path = files.join("runtime.cpp");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, text.replace("#ifdef _WIN32", "#if 1").replace("#ifndef _WIN32", "#if 0")).unwrap();
    });
    assert_eq!(r.line("the words", |_| true), "waiting");
    let notice = r.line("why it waits", |_| true);
    assert!(notice.contains("put yield() in the loop that waits"), "{notice}");
    for expected in ["not seen", "seen"] {
        assert_eq!(r.line(expected, |_| true), expected);
    }
}

fn echo(us: u32) -> Sensed {
    Sensed { echoes: vec![(18, 5, us)], ..Sensed::default() }
}

#[test]
fn an_echo_can_be_timed_in_every_usual_way_until_the_sensor_is_gone() {
    undisturbed(measure_echoes);
}

fn measure_echoes() {
    let unplug = Arc::new(AtomicBool::new(false));
    let gone = unplug.clone();
    let r = run(r#"
volatile unsigned long rose = 0, width = 0;
void ping(int pin = 5) { digitalWrite(pin, HIGH); delayMicroseconds(10); digitalWrite(pin, LOW); }
void setup() {
  pinMode(5, OUTPUT); pinMode(6, OUTPUT); pinMode(18, INPUT);
  attachInterrupt(18, [] { if (digitalRead(18)) rose = micros(); else width = micros() - rose; }, CHANGE);
}
void loop() {
  ping();
  unsigned long pulse = pulseIn(18, HIGH, 30000);
  ping();
  unsigned long from = micros(), up = 0, down = 0;
  while (!digitalRead(18) && micros() - from < 30000) {}
  up = micros();
  while (digitalRead(18) && micros() - up < 30000) {}
  down = micros();
  unsigned long polled = up - from < 30000 ? down - up : 0;
  width = 0;
  ping(); delay(5);
  unsigned long caught = width;
  width = 0;
  ping(6); delay(5);
  Serial.printf("pulse:%lu,polled:%lu,caught:%lu,other:%lu,late:%lu\n", pulse, polled, caught, width, pulseIn(18, HIGH, 3000));
  delay(20);
}
"#, move |_, _| if gone.load(SeqCst) { Sensed::default() } else { echo(1160) });
    let l = r.line("all three", |l| (field(l, "polled") - 1160.).abs() < 100.);
    assert_eq!((field(&l, "pulse"), field(&l, "other"), field(&l, "late")), (1160., 0., 0.), "{l}");
    assert!((field(&l, "caught") - 1160.).abs() < 30., "{l}");
    unplug.store(true, SeqCst);
    r.line("nothing answers", |l| l == "pulse:0,polled:0,caught:0,other:0,late:0");
}

#[test]
fn tones_play_in_the_background_one_after_the_other() {
    let heard: Arc<std::sync::Mutex<Vec<(i64, f64)>>> = Arc::default();
    let seen = heard.clone();
    let r = run(r#"
void setup() {
  unsigned long from = millis();
  tone(25, 400, 200); tone(25, 800, 200);
  Serial.printf("took:%lu\n", millis() - from);
}
void loop() {}
"#, move |pins, _| {
        let now = match pins.get(&25) {
            Some(Pin::Drive { duty, hz }) if *duty > 0. => *hz as i64,
            _ => 0,
        };
        let mut heard = seen.lock().unwrap();
        match heard.last_mut() {
            Some((hz, ms)) if *hz == now => *ms += 10.,
            _ => heard.push((now, 10.)),
        }
        Sensed::default()
    });
    assert!(field(&r.line("returns", |l| l.starts_with("took")), "took") < 200.);
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while heard.lock().unwrap().len() < 4 && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let heard = heard.lock().unwrap();
    assert_eq!(heard.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 400, 800, 0], "{heard:?}");
    assert!(heard[1..3].iter().all(|h| (h.1 - 200.).abs() <= 100.), "{heard:?}");
}

/// On a busy computer the sketch often loses the processor in the middle of a pulse and
/// leaves that out of its time. The physics must then wait, or motors seem to run fast.
#[test]
fn a_motor_keeps_its_speed_for_a_sketch_that_times_pulses_on_a_busy_computer() {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let load: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get()) * 2).map(|_| {
        let stop = stop.clone();
        std::thread::spawn(move || while !stop.load(SeqCst) { std::hint::spin_loop() })
    }).collect();
    let r = run(r#"
volatile long count = 0;
void setup() { pinMode(25, OUTPUT); attachInterrupt(18, [] { count = count + 1; }, RISING); delay(200); }
void loop() {
  static unsigned long last = micros();
  static long before = count;
  for (int i = 0; i < 50; i++) { digitalWrite(25, i & 1); delayMicroseconds(100); }
  unsigned long now = micros();
  if (now - last < 300000) return;
  long c = count;
  Serial.printf("speed:%.3f\n", (c - before) * 1000.0 / (now - last));
  last = now, before = c;
}
"#, |_, _| Sensed { encoders: vec![(18, 19, 10)], ..Sensed::default() });
    let speeds: Vec<f64> = (0..5).map(|_| field(&r.line("a speed", |l| l.starts_with("speed")), "speed")).collect();
    stop.store(true, SeqCst);
    load.into_iter().for_each(|t| t.join().unwrap());
    assert!(speeds.iter().all(|v| (v - 1.).abs() < 0.05), "{speeds:?}");
}

#[test]
fn global_variables_may_use_the_clock_and_the_pins() {
    let r = run(r#"
unsigned long last = millis() + micros();
struct Part {
  Part() {
    pinMode(25, OUTPUT); digitalWrite(25, HIGH);
    pinMode(27, INPUT_PULLUP);
    attachInterrupt(27, [] { falls = falls + 1; }, FALLING);
    delay(5); delayMicroseconds(5);
    Serial.println("made");
  }
  volatile static int falls;
} part;
volatile int Part::falls = 0;
int task = xTaskCreate([](void *) { for (;;) delay(1); }, "t", 4096, nullptr, 1, nullptr);
void setup() { Serial.printf("held:%d,out:%d", digitalRead(27), digitalRead(25)); delay(60); Serial.printf(",falls:%d\n", part.falls); }
void loop() { delay(50); Serial.printf("mv:%d,late:%d\n", (int)analogReadMilliVolts(34), millis() - last > 100000); }
"#, |pins, n| {
        let mut sensed = mirror(pins, n);
        sensed.gpio.insert(27, 0.);
        sensed
    });
    assert_eq!(r.line("the constructor", |_| true), "made");
    assert_eq!(r.line("setup", |_| true), "held:0,out:1,falls:0");
    r.line("the output reached the circuit", |l| l == "mv:3300,late:0");
}

/// A stopped task that wakes by itself, here at once, must still be stoppable after that.
#[test]
#[cfg(unix)]
fn a_task_that_woke_by_itself_does_not_keep_the_turn() {
    let r = run_changed(r#"
volatile int beats = 0;
void setup() {
  for (int i = 0; i < 2; i++) xTaskCreate([](void *) { for (volatile long i = 0;; i = i + 1); }, "g", 4096, nullptr, 1, nullptr);
  xTaskCreate([](void *) { for (;;) { beats = beats + 1; delay(2); } }, "w", 4096, nullptr, 1, nullptr);
}
void loop() { delay(100); Serial.printf("beats:%d\n", beats); }
"#, |_, _| Sensed::default(), |text| {
        assert!(text.contains("> 300000000"));
        text.replace("> 300000000", "> 100000")
    });
    let mut last = 0.;
    for _ in 0..15 {
        let beats = field(&r.line("goes on", |l| l.starts_with("beats")), "beats");
        assert!(beats > last, "{beats} after {last}");
        last = beats;
    }
}

/// A task stopped in snprintf() or malloc() would keep a lock that others need.
#[test]
#[cfg(unix)]
fn tasks_that_write_numbers_into_text_do_not_hold_up_the_others() {
    let r = run(r#"
volatile int beats = 0;
void text(void *) { for (;;) { String s; for (int i = 0; i < 50; i++) s += String(i * 1.37, 4); } }
void setup() {
  xTaskCreate(text, "a", 4096, nullptr, 1, nullptr);
  xTaskCreate(text, "b", 4096, nullptr, 1, nullptr);
  xTaskCreate([](void *) { for (;;) { beats = beats + 1; delay(10); } }, "w", 4096, nullptr, 1, nullptr);
}
void loop() {
  static int rounds = 0;
  tone(25, 440, 50);
  String s = "x" + String(rounds * 0.3);
  delay(20);
  if (++rounds % 20 == 0) Serial.printf("beats:%d\n", beats);
}
"#, |_, _| Sensed::default());
    let mut last = 0.;
    for _ in 0..12 {
        let beats = field(&r.line("goes on", |l| l.starts_with("beats")), "beats");
        assert!(beats > last, "{beats} after {last}");
        last = beats;
    }
}

#[test]
fn a_part_of_a_line_from_printf_does_not_hide_what_the_pins_do() {
    let r = run(r#"
void setup() {
  printf("Reading button... "); delay(50);
  pinMode(25, INPUT_PULLUP);
  printf("got %d\n", digitalRead(25));
  pinMode(25, OUTPUT); putchar('.'); delay(20); digitalWrite(25, HIGH); delay(50);
  printf(" at %d mV\n", (int)analogReadMilliVolts(34));
  Serial.print("first "); printf("second "); Serial.println("third");
}
void loop() {}
"#, mirror);
    if cfg!(windows) {
        return drop(r.line("the level", |l| l.ends_with("at 3300 mV")));
    }
    for expected in ["Reading button... got 1", ". at 3300 mV", "first second third"] {
        assert_eq!(r.line(expected, |_| true), expected);
    }
}

/// What the computer does in the middle of a short critical section does not make it long.
/// A virtual machine may count the time it was stopped as work, and work does make it long.
/// So the sketch measures that, and only a loss without it is one.
#[test]
#[cfg(unix)]
fn a_pause_of_the_computer_in_a_critical_section_loses_no_counts() {
    let mut charged = Vec::new();
    for _ in 0..4 {
        let (count, work) = counts_with_pauses();
        if count == 2000. {
            return;
        }
        assert!(work > 1000., "{count} of 2000 counts, and no section worked longer than {work} us");
        charged.push((count, work));
    }
    panic!("This computer is too busy to tell: {charged:?}");
}

/// The counts of 2000 that arrive, and the most microseconds that one section worked.
#[cfg(unix)]
fn counts_with_pauses() -> (f64, f64) {
    let r = run(r#"
#include <unistd.h>
#include <time.h>
long work() { timespec t; clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t); return t.tv_sec * 1000000 + t.tv_nsec / 1000; }
volatile long count = 0;
void setup() { attachInterrupt(18, [] { count = count + 1; }, RISING); pinMode(25, OUTPUT); digitalWrite(25, HIGH); }
void loop() {
  static long most = 0;
  long from = work();
  noInterrupts();
  long c = count;
  // Stands for a computer that runs something else.
  usleep(4000);
  interrupts();
  most = max(most, work() - from);
  static unsigned long shown = 0;
  if (millis() - shown > 300) { shown = millis(); Serial.printf("count:%ld,work:%ld\n", c, most); }
}
"#, {
        let mut left = 200;
        move |pins, _| {
            if left == 0 || !matches!(pins.get(&25), Some(Pin::Drive { duty, .. }) if *duty == 1.) {
                return Sensed::default();
            }
            left -= 1;
            Sensed { encoders: vec![(18, 19, 10)], ..Sensed::default() }
        }
    });
    let mut last = -1.;
    loop {
        let l = r.line("counts", |l| l.starts_with("count"));
        let now = field(&l, "count");
        if now > 0. && now == last {
            break (now, field(&l, "work"));
        }
        last = now;
    }
}

#[test]
#[cfg(unix)]
fn a_deleted_task_ends_whatever_it_does() {
    let r = run(r#"
volatile unsigned long spins = 0, tries = 0;
TaskHandle_t spinner, stubborn;
void setup() {
  xTaskCreate([](void *) { for (;;) spins = spins + 1; }, "s", 4096, nullptr, 1, &spinner);
  xTaskCreate([](void *) { for (;;) try { tries = tries + 1; delay(5); } catch (...) {} }, "c", 4096, nullptr, 1, &stubborn);
  delay(200);
  vTaskDelete(spinner); vTaskDelete(stubborn);
  delay(100);
  unsigned long a = spins, b = tries;
  delay(300);
  Serial.printf("ran:%d,spins:%lu,tries:%lu\n", a && b, spins - a, tries - b);
  vTaskDelete(spinner);
  xTaskCreate([](void *loop) { delay(50); vTaskDelete(loop); delay(50); Serial.println("alone"); vTaskDelete(nullptr); }, "l", 4096, xTaskGetCurrentTaskHandle(), 1, nullptr);
  attachInterrupt(4, [] { static int n = 0; if (++n == 5) Serial.println("interrupts go on"); }, RISING);
  for (;;) {}
}
void loop() {}
"#, square);
    for expected in ["ran:1,spins:0,tries:0", "alone", "interrupts go on"] {
        assert_eq!(r.line(expected, |_| true), expected);
    }
}

#[test]
fn all_pins_of_a_pwm_channel_follow_it() {
    let r = run(r#"
int mv(int pin) { return analogReadMilliVolts(pin); }
void setup() {
  ledcSetup(0, 5000, 8);
  ledcWrite(0, 128);
  ledcAttachPin(25, 0); ledcAttachPin(26, 0);
  delay(60); Serial.printf("early:%d,%d,%d\n", mv(34), mv(35), mv(36));
  ledcWrite(0, 256);
  delay(60); Serial.printf("both:%d,%d,%d\n", mv(34), mv(35), mv(36));
  ledcDetachPin(26); ledcWrite(0, 64);
  delay(60); Serial.printf("one:%d,%d,%d\n", mv(34), mv(35), mv(36));
  ledcAttach(4, 1000, 8); ledcWrite(4, 128);
  delay(60); Serial.printf("by pin:%d\n", mv(39));
}
void loop() {}
"#, |pins, _| {
        let of = |pin: u8| if let Some(Pin::Drive { duty, .. }) = pins.get(&pin) { duty * 3.3 } else { 0. };
        volts(&[(34, of(25)), (35, of(26)), (36, of(0)), (39, of(4))])
    });
    for expected in ["early:1650,1650,0", "both:3300,3300,0", "one:825,0,0", "by pin:1650"] {
        assert_eq!(r.line(expected, |_| true), expected);
    }
}

#[test]
fn a_servo_reads_back_the_angle_that_was_written() {
    let r = run(r#"
#include <ESP32Servo.h>
void setup() {
  int wrong = 0;
  for (int range = 1000; range <= 2000; range += 100) {
    Servo s;
    s.attach(13, 500, 500 + range);
    for (int i = 0; i <= 180; i++) { s.write(i); wrong += s.read() != i; }
  }
  Serial.printf("wrong:%d\n", wrong);
}
void loop() {}
"#, |_, _| Sensed::default());
    assert_eq!(r.line("the angles", |_| true), "wrong:0");
}

/// Numbers of every type, as text, as the ESP32 core writes them.
#[test]
fn text_and_numbers_come_out_as_on_a_board() {
    let r = run(r#"
enum Mode { IDLE, RUN = 7 };
void setup() {
  Serial.println(255, HEX); Serial.println(-1, HEX); Serial.println(5, BIN); Serial.println(-5L);
  Serial.println((uint8_t)200); Serial.println(RUN); Serial.println((uint64_t)1 << 40); Serial.println(INT64_MIN);
  Serial.println(esp_timer_get_time() > 0); Serial.println('x'); Serial.println(1.5f);
  Serial.println(String(255, HEX) + String(-1, HEX) + String('c') + String((byte)7) + String(RUN));
  String s = "x";
  s += map(1, 0, 2, 0, 100); s += (uint32_t)3; s = s + 5u + 'c' + (byte)65 + 2.5;
  s.concat("zz"); s.concat(4); s[0] = 'A'; s.replace('z', 'y');
  Serial.println(s);
  char b[5]; s.toCharArray(b, sizeof b);
  Serial.write(b); Serial.write("-"); Serial.write(b, 2); Serial.write(10);
  Serial.printf("%d %d %d\n", s.compareTo("A") > 0, isDigit('4'), s.lastIndexOf('y'));
}
void loop() {}
"#, |_, _| Sensed::default());
    for expected in ["FF", "FFFFFFFF", "101", "-5", "200", "7", "1099511627776", "-9223372036854775808", "1", "x", "1.50",
        "ffffffffffc77", "A5035c652.50yy4", "A503-A5", "1 1 13"] {
        assert_eq!(r.line(expected, |_| true), expected);
    }
}

#[test]
fn tasks_and_interrupts_share_queues_semaphores_and_notifications() {
    let r = run(r#"
QueueHandle_t queue = xQueueCreate(3, sizeof(int));
SemaphoreHandle_t edge = xSemaphoreCreateBinary(), lock = xSemaphoreCreateMutex(), again = xSemaphoreCreateRecursiveMutex();
int shared = 0;
void sender(void *) { for (int i = 0; i < 5; i++) xQueueSend(queue, &i, portMAX_DELAY); vTaskDelete(nullptr); }
void adder(void *to) {
  for (int i = 0; i < 50; i++) { xSemaphoreTake(lock, portMAX_DELAY); int old = shared; delay(1); shared = old + 1; xSemaphoreGive(lock); }
  xTaskNotifyGive(to); vTaskDelete(nullptr);
}
void setup() {
  attachInterrupt(4, [] { BaseType_t woken = pdFALSE; xSemaphoreGiveFromISR(edge, &woken); portYIELD_FROM_ISR(woken); }, RISING);
  xTaskCreate(sender, "s", 4096, nullptr, 1, nullptr);
  delay(50);
  int waiting = uxQueueMessagesWaiting(queue), sum = 0;
  for (int i = 0, got; i < 5 && xQueueReceive(queue, &got, 1000); i++) sum = sum * 10 + got;
  int none, empty = xQueueReceive(queue, &none, 20);
  Serial.printf("waiting:%d,sum:%d,empty:%d\n", waiting, sum, empty);
  Serial.printf("edge:%d\n", xSemaphoreTake(edge, portMAX_DELAY));
  for (int i = 0; i < 2; i++) xTaskCreate(adder, "a", 4096, xTaskGetCurrentTaskHandle(), 1, nullptr);
  for (int ended = 0; ended < 2;) ended += ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
  Serial.printf("shared:%d\n", shared);
  bool twice = xSemaphoreTakeRecursive(again, 0) && xSemaphoreTakeRecursive(again, 0);
  Serial.printf("twice:%d,given:%d,%d,%d\n", twice, xSemaphoreGiveRecursive(again), xSemaphoreGiveRecursive(again), xSemaphoreGiveRecursive(again));
}
void loop() {}
"#, square);
    assert_eq!(r.line("the queue", |_| true), "waiting:3,sum:1234,empty:0");
    assert_eq!(r.line("the interrupt", |_| true), "edge:1");
    assert_eq!(r.line("the mutex", |_| true), "shared:100");
    // The compiler chooses the order of the arguments.
    assert!(r.line("the recursive mutex", |_| true).starts_with("twice:1,given:"));
}

#[test]
fn an_empty_line_from_the_monitor_reaches_the_sketch() {
    let r = run(r#"
void setup() {
  Serial.println("Press Enter");
  while (!Serial.available()) delay(5);
  Serial.printf("got:%d\n", Serial.read());
  char b[8] = {};
  size_t n = Serial.readBytesUntil('\n', b, sizeof b);
  Serial.printf("%s %d\n", b, (int)n);
  Serial.setTimeout(20000);
  long a = Serial.parseInt();
  Serial.printf("%ld %ld\n", a, Serial.parseInt());
}
void loop() {}
"#, |_, _| Sensed::default());
    r.line("asks", |l| l == "Press Enter");
    r.sim.send("");
    assert_eq!(r.line("the end of the line", |_| true), "got:10");
    r.sim.send("abc");
    assert_eq!(r.line("a word", |_| true), "abc 3");
    std::thread::sleep(Duration::from_millis(100));
    r.sim.send("12,-3");
    assert_eq!(r.line("waits for numbers", |_| true), "12 -3");
}

/// In the middle of tasks, signals, text and interrupts.
#[test]
#[cfg(unix)]
fn stopping_and_restarting_a_busy_sketch_leaves_no_process() {
    let r = run(r#"
#include <unistd.h>
void setup() {
  attachInterrupt(18, [] { static volatile int n; n = n + 1; }, CHANGE);
  Serial.printf("pid:%d\n", (int)getpid());
  delay(20);
  for (int i = 0; i < 3; i++) xTaskCreate([](void *) { for (;;) { String s; for (int k = 0; k < 99; k++) s += String(k * 0.1); printf("%s", s.c_str()); } }, "t", 4096, nullptr, 1, nullptr);
  for (;;) {}
}
void loop() {}
"#, |_, _| Sensed { encoders: vec![(18, 19, 20)], ..Sensed::default() });
    let mut pids = Vec::new();
    for i in 0..8 {
        pids.push(field(&r.line("starts", |l| l.starts_with("pid:")), "pid") as i32);
        std::thread::sleep(Duration::from_millis(20 + i * 23));
        if i < 7 {
            r.sim.reset();
        }
    }
    drop(r);
    for pid in pids {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "{pid} is still there");
    }
}

/// Also where the machine is in C, and its header is looked for from another folder.
#[test]
fn a_drawn_machine_says_which_state_it_is_in() {
    use crate::machine::{Language, Machine, files};
    for (language, main) in [
        (Language::Cpp, "#include \"parts/lamp.h\"\nLamp lamp;\nvoid setup() { lamp.begin(); }\nvoid loop() { lamp.update(); delay(1); }\n"),
        (Language::C, "#include \"parts/lamp.h\"\nvoid setup() { lamp_begin(); }\nvoid loop() { lamp_update(); delay(1); }\n"),
    ] {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
        let mut m = Machine::from_text("solder_machine = 1\nname = \"Lamp\"\nstart = \"Off\"\nincludes = [\"level.h\"]\n\
            [[state]]\nname = \"On\"\nenter = \"digitalWrite(2, LEVEL);\"\n[[state]]\nname = \"Off\"\nenter = \"digitalWrite(2, LOW);\"\n\
            [[transition]]\nfrom = \"Off\"\nto = \"On\"\nafter = \"100\"\n[[transition]]\nfrom = \"On\"\nto = \"Off\"\nafter = \"100\"\n").unwrap();
        m.language = language;
        std::fs::create_dir(p.root.join("src/parts")).unwrap();
        std::fs::write(p.root.join("src/parts/level.h"), "#define LEVEL HIGH\n").unwrap();
        files::create(&p.root.join("src/parts"), m, files::clock(Some(&p))).unwrap();
        std::fs::write(p.root.join("src/main.cpp"), format!("#include <Arduino.h>\n{main}")).unwrap();
        let r = super::tests::start(turn, dir, &p, |_, _| Box::new(Bench(|_: &Held, _: u32| Sensed::default(), 0)));
        for want in [1, 0, 1] {
            r.until("a state", |e| matches!(e, crate::sim::Event::Machine(name, state) if name == "Lamp" && *state == want).then_some(()));
        }
    }
}

#[test]
fn a_compiled_sketch_tells_its_variables() {
    let r = run(r#"
enum class Mode : uint8_t { Rest, Go };
Mode mode = Mode::Rest;
static float half = 0.5;
volatile long count;
int far[3] = {7, 8, 9};
const int FIXED = 3;
void setup() {}
void loop() { count = count + 1; half = count / 2.0f; far[1] = -count; if (count > 5) mode = Mode::Go; Serial.printf("n:%ld\n", count); delay(100); }
"#, |_, _| Sensed::default());
    let values = r.until("the variables", |e| match e {
        super::Event::Frame(f) if f.values.iter().any(|v| &*v.0 == "count" && v.1 >= 8.) => Some(f.values.clone()),
        _ => None,
    });
    let value = |name: &str| values.iter().find(|v| &*v.0 == name).map(|v| v.1);
    let n = value("count").unwrap();
    assert_eq!((value("half"), value("far[1]"), value("far[2]")), (Some(n / 2.), Some(-n), Some(9.)));
    assert_eq!((value("mode"), value("FIXED")), (Some(1.), None));
    assert_eq!(values[0].0.as_ref(), "mode");
}
