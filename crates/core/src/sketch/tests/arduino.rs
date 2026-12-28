//! Boards by Arduino, in the quick simulator and in the one with a compiler.
use super::*;
use crate::board::{BOARDS, Board, Chip};
use std::process::Command;

fn boards() -> impl Iterator<Item = &'static Board> {
    BOARDS.iter().filter(|b| b.is_arduino())
}

/// What a sketch asks the library about its board, on a circuit with a knob at A0.
const QUESTIONS: &str = r#"
#include <Arduino.h>
#include <Servo.h>
#include <Wire.h>
int hits = 0;
void hit() { hits++; }
void say(const char *what, long v) { Serial.print(what); Serial.print('='); Serial.println(v); }
Servo arm;
void setup() {
  Serial.begin(9600);
  say("led", LED_BUILTIN);
  say("a0", A0);
  say("sda", SDA);
  say("sck", SCK);
  say("mhz", F_CPU / 1000000);
  // The knob, by both of its names.
  say("knob", (analogRead(A0) + 8) / 16);
  say("zero", (analogRead(0) + 8) / 16);
  // Pin 4 has PWM on the larger boards only.
  analogWrite(4, 200);
  say("pwm4", digitalRead(4));
  analogWrite(12, 100);
  int low = digitalRead(12);
  analogWrite(12, 200);
  say("half12", low * 10 + digitalRead(12));
  attachInterrupt(digitalPinToInterrupt(2), hit, CHANGE);
  say("int2", digitalPinToInterrupt(2));
  say("int5", digitalPinToInterrupt(5));
  // On some chips, this is the old way to a pull-up.
  pinMode(7, INPUT);
  digitalWrite(7, HIGH);
  delay(30);
  say("pull7", digitalRead(7));
  arm.attach(9);
  arm.write(90);
  say("servo", arm.readMicroseconds());
  say("angle", arm.read());
  tone(8, 440, 20);
  noTone(3);
  delay(40);
  Wire.begin();
  Wire.beginTransmission(0x3C);
  say("bus", Wire.endTransmission());
#ifdef ARDUINO_ARCH_AVR
  DDRB |= _BV(5);
  PORTB |= _BV(5);
  say("portb", PORTB & _BV(5));
  say("pinb", bitRead(PINB, 5));
  PINB = _BV(5);
  say("turned", bitRead(PORTB, 5));
  bitSet(PORTB, 5);
  bitClear(DDRB, 5);
  say("ddrb", bitRead(DDRB, 5));
  PORTB = PORTB | 2 | (1 & ~PORTB);
  say("mix", (1 + PORTB) % 4);
#ifdef ARDUINO_AVR_MEGA2560
  say("pin11", digitalRead(11));
  DDRL = B00000001;
  PORTL = B00000001;
  say("pin49", digitalRead(49));
#else
  say("pin13", digitalRead(13));
#endif
  analogReference(INTERNAL);
  say("beyond", analogRead(A0));
#endif
  Serial.println("done");
}
void loop() {}
"#;

fn answers(lines: &[String]) -> BTreeMap<String, i64> {
    lines.iter().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.trim().parse().unwrap())).collect()
}

fn quick(board: &Board, source: &str) -> Vec<String> {
    let mut r = rig(Template::Sensor, board.id, Some(source));
    r.run(0.5);
    assert_eq!(r.ended, None, "{}", board.id);
    r.lines.into_iter().map(|l| l.1).collect()
}

fn full(board: &Board, source: &str) -> Vec<String> {
    let r = launch(Template::Sensor, board.id, Some(source));
    let mut said = Vec::new();
    r.until(board.id, |e| match e {
        crate::sim::Event::Line(l) if l == "done" => Some(()),
        crate::sim::Event::Line(l) => { said.push(l.clone()); None }
        crate::sim::Event::Ended(why) => panic!("{}: {why}", board.id),
        _ => None,
    });
    said
}

fn expect(board: &Board, said: &[String]) {
    let a = answers(said);
    let is = |name: &str, v: i64| assert_eq!(a.get(name), Some(&v), "{} {name}: {a:?}", board.id);
    let (sda, _) = board.default_i2c();
    is("a0", board.analog().0.into());
    is("sda", sda.into());
    is("sck", board.default_spi()[0].into());
    is("led", if board.chip == Chip::Esp32S3 { 13 } else { board.pin_named("D13").unwrap().into() });
    is("mhz", match board.chip { Chip::Atmega328p | Chip::Atmega2560 => 16, Chip::Sam3x8e => 84, Chip::Esp32S3 => 240, _ => 48 });
    // Half way, of 1024 or of 4096 steps.
    let half = if board.chip.is_esp() { 128 } else { 32 };
    assert!((a["knob"] - half).abs() <= 1, "{}: {a:?}", board.id);
    is("half12", if board.pwm(12) { a["half12"] } else { 1 });
    is("servo", 1472);
    is("angle", 90);
    // Nobody is there.
    is("bus", 2);
    if !board.chip.is_esp() {
        is("zero", a["knob"]);
        is("int2", if board.is_avr() { 0 } else { 2 });
        is("int5", if board.is_avr() { -1 } else { 5 });
    }
    if board.write_pulls() {
        is("pull7", 1);
    }
    if board.is_avr() {
        for (name, v) in [("portb", 32), ("pinb", 1), ("turned", 0), ("ddrb", 0), ("mix", 0), ("beyond", 1023)] {
            is(name, v);
        }
        is(if board.chip == Chip::Atmega2560 { "pin49" } else { "pin13" }, 1);
    }
}

fn same_answers(ids: &[&str]) {
    for id in ids {
        let board = by_id(id).unwrap();
        let (a, b) = (quick(board, QUESTIONS), full(board, QUESTIONS));
        eprintln!("{id}\n  {}\n  {}", a.join(" "), b.join(" "));
        expect(board, &a);
        expect(board, &b);
    }
}
#[test]
fn avr_boards_answer_as_they_should() {
    same_answers(&["arduino-uno", "arduino-nano", "arduino-mega"]);
}
#[test]
fn uno_r4_boards_answer_as_they_should() {
    same_answers(&["arduino-uno-r4-minima", "arduino-uno-r4-wifi"]);
}
#[test]
fn other_arduino_boards_answer_as_they_should() {
    same_answers(&["arduino-due", "arduino-zero", "arduino-nano-esp32"]);
}

/// The templates that a compiler for this computer can check.
fn templates(board: &'static Board) -> impl Iterator<Item = Template> {
    Template::ALL.into_iter().filter(move |t| t.fits(board) && *t != Template::RustBlink)
}

#[test]
fn templates_work_on_every_arduino() {
    for b in boards() {
        // The robot's code is in several files. `built_robots_drive` runs those.
        for t in templates(b).filter(|t| !matches!(t, Template::Web | Template::Robot)) {
            let mut r = rig(t, b.id, None);
            r.run(3.);
            assert_eq!(r.ended, None, "{} {}", b.id, t.name());
            let what = format!("{} {}: {:?} {:?}", b.id, t.name(), r.lines.last(), r.frame.alerts);
            assert!(r.edges.len() > 1 || r.lines.len() > 5, "{what}");
            assert!(r.frame.alerts.is_empty(), "{what}");
            if t == Template::MotorPid {
                let speed = r.values("rpm").into_iter().chain(r.values("speed")).last().unwrap();
                assert!(speed > 20., "{what}");
            }
        }
    }
}

#[test]
fn templates_compile_for_every_arduino() {
    let jobs: Vec<(&Board, Template)> = boards().flat_map(|b| templates(b).map(move |t| (b, t))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some((b, t)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    compiles(b, *t, None).unwrap_or_else(|log| panic!("{} {}: {log}", b.id, t.name()));
                }
            });
        }
    });
}

/// The compiler's messages, if it has any.
fn compiles(board: &'static Board, template: Template, source: Option<&str>) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let p = crate::project::create(dir.path(), "sketch", template, board).unwrap();
    if let Some(s) = source {
        std::fs::write(p.root.join("src/main.cpp"), s).unwrap();
    }
    let plan = crate::sim::plan(&p).unwrap_or_else(|_| panic!("no compiler"));
    let step = plan.steps.last().unwrap();
    // The sketch alone. The runtime is compiled where one runs.
    let args = step.args.iter().filter(|a| !a.ends_with("runtime.cpp") && !a.ends_with("net.cpp") && *a != "-pthread");
    let mut kept: Vec<&String> = args.collect();
    if let Some(i) = kept.iter().position(|a| *a == "-o") {
        kept.drain(i..i + 2);
    }
    let out = Command::new(&step.program).arg("-fsyntax-only").args(kept).current_dir(&p.root).output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).into_owned();
    if out.status.success() && !log.contains("warning") { Ok(()) } else { Err(log) }
}

#[test]
fn what_a_board_does_not_have_is_refused() {
    let sketch = |top: &str, body: &str| format!("#include <Arduino.h>\n{top}\nvoid setup() {{ {body} }}\nvoid loop() {{}}\n");
    for (id, top, body, why) in [
        ("arduino-uno", "#include <WiFi.h>", "", "WiFi.h is not for the Arduino Uno"),
        ("arduino-uno", "#include <WiFiS3.h>", "", "WiFiS3.h is not for the Arduino Uno"),
        ("arduino-due", "#include <EEPROM.h>", "", "EEPROM.h is not for the Arduino Due"),
        ("arduino-zero", "#include <avr/io.h>", "", "avr/io.h is not for the Arduino Zero"),
        ("arduino-uno", "", "Serial.printf(\"%d\", 1);", "printf"),
        ("arduino-uno", "", "ledcAttach(5, 5000, 8);", "ledcAttach"),
        ("arduino-mega", "", "vTaskDelay(1);", "vTaskDelay"),
        ("arduino-uno", "", "TCCR1A = 0;", "does not simulate this register"),
        ("arduino-uno", "ISR(TIMER1_COMPA_vect) {}", "", "does not simulate interrupts by their vector"),
        ("arduino-uno", "#include <Wire.h>", "Wire.begin(21, 22);", "begin"),
        ("arduino-uno", "", "analogReadResolution(12);", "analogReadResolution"),
        ("esp32-devkit-v1", "#include <WiFiS3.h>", "", "WiFiS3.h is not for the ESP32"),
    ] {
        let log = compiles(by_id(id).unwrap(), Template::Blink, Some(&sketch(top, body))).expect_err(&format!("{id}: {top} {body} compiled"));
        assert!(log.contains(why), "{why}: {log}");
    }
    for (id, top, body) in [
        ("arduino-uno", "#include <EEPROM.h>\n#include <avr/pgmspace.h>\n#include <SoftwareSerial.h>\nSoftwareSerial gps(2, 3);", "EEPROM[0] = 5; EEPROM.put(4, 1.5f); int v = EEPROM[0]; gps.println(v); sei();"),
        ("arduino-uno-r4-wifi", "#include <WiFiS3.h>\nWiFiServer server(80);", "WiFi.begin(\"a\", \"b\"); server.begin(); analogReadResolution(14); analogWrite(DAC, 9); WiFiClient c = server.available();"),
        ("arduino-due", "#include <SPI.h>", "analogWriteResolution(12); analogWrite(DAC1, 4095); SPI.begin(); SPI.beginTransaction(SPISettings(1000000, MSBFIRST, SPI_MODE0)); SPI.endTransaction(); SerialUSB.println(1);"),
        ("arduino-nano-esp32", "#include <WiFi.h>", "WiFi.begin(\"a\", \"b\"); Serial.printf(\"%d\", D5); pinMode(A7, INPUT);"),
    ] {
        compiles(by_id(id).unwrap(), Template::Blink, Some(&sketch(top, body))).unwrap_or_else(|log| panic!("{id}: {log}"));
    }
}

#[test]
fn a_pin_that_makes_voltages_goes_as_far_as_the_chip_can() {
    let source = "#include <Arduino.h>\nvoid setup() { analogWrite(PIN, 0); delay(50); analogWrite(PIN, 255); }\nvoid loop() { delay(10); }";
    for (id, pin, volts) in [("arduino-due", "DAC0", [0.55, 2.75]), ("arduino-zero", "DAC0", [0., 3.3]), ("arduino-uno-r4-minima", "DAC", [0., 5.])] {
        let mut r = rig(Template::Blink, id, Some(&source.replace("PIN", pin)));
        r.run(0.2);
        let made: Vec<f64> = r.edges.iter().filter_map(|e| if let Pin::Volts(v) = e.2 { Some(v) } else { None }).collect();
        assert_eq!(made, volts, "{id}: {:?}", r.edges);
    }
}

#[test]
fn eeprom_keeps_its_bytes() {
    let source = "#include <Arduino.h>\n#include <EEPROM.h>\nvoid setup() { Serial.begin(9600); Serial.println(EEPROM.read(7)); EEPROM.write(7, 42); EEPROM[8] = EEPROM[7] + 1; EEPROM.update(9, 3);\n\
        Serial.println(EEPROM[8]); Serial.println(EEPROM.length()); long v; EEPROM.put(100, 123456L); Serial.println(EEPROM.get(100, v)); Serial.println(\"done\"); }\nvoid loop() {}";
    assert_eq!(full(by_id("arduino-uno").unwrap(), source), ["255", "43", "1024", "123456"]);
    assert_eq!(full(by_id("arduino-mega").unwrap(), source)[2], "4096");
}
