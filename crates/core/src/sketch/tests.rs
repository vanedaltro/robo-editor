use super::*;
use crate::board::by_id;
use crate::circuit::{Circuit, Kind};
use crate::engine::{self, Engine, Frame};
use crate::project::Template;
use crate::sim::tests::{field, launch};
use crate::telemetry;

mod arduino;

const DT: f64 = 0.01;

/// A sketch with the circuit around it.
struct Rig {
    vm: Vm,
    circuit: Circuit,
    world: Box<dyn Engine>,
    bus: Bus,
    sensed: Sensed,
    frame: Frame,
    now: f64,
    lines: Vec<(f64, String)>,
    /// Every change of a pin, in seconds since the start.
    edges: Vec<(f64, u8, Pin)>,
    ended: Option<String>,
}

fn rig(template: Template, board: &str, source: Option<&str>) -> Rig {
    let board = by_id(board).unwrap();
    let source = source.map_or_else(|| template.main_source(board), str::to_string);
    let vm = Vm::new(&[("main.cpp".into(), source)], board).unwrap_or_else(|p| panic!("{p:#?}"));
    let circuit = Circuit::starter(template, board);
    Rig {
        vm,
        world: engine::builtin(circuit.clone(), board),
        bus: Bus::new(&circuit, board),
        circuit,
        sensed: Sensed::default(),
        frame: Frame::default(),
        now: 0.,
        lines: Vec::new(),
        edges: Vec::new(),
        ended: None,
    }
}

impl Rig {
    fn run(&mut self, seconds: f64) -> &mut Self {
        for _ in 0..(seconds / DT).round() as usize {
            let s = self.vm.advance(DT, &self.sensed, &mut self.bus);
            let mut last = 0.;
            for (at, gpio, pin) in &s.changes {
                assert!((last..=DT).contains(at), "a change at {at} after {last}");
                last = *at;
                self.edges.push((self.now + at, *gpio, *pin));
            }
            self.lines.extend(s.lines.iter().map(|l| (self.now, l.clone())));
            let (mut frame, sensed) = self.world.step(&s.held(DT), DT);
            self.bus.follow(&mut frame, DT);
            self.world.hold_low(self.bus.low());
            self.world.set_registers(self.bus.registers());
            self.world.follow(&s.changes, DT);
            (self.frame, self.sensed) = (frame, sensed);
            self.now += DT;
            self.ended = s.ended;
        }
        self
    }
    fn values(&self, name: &str) -> Vec<f64> {
        self.lines.iter().map(|(_, l)| field(l, name)).filter(|v| v.is_finite()).collect()
    }
    fn part(&self, kind: Kind) -> u32 {
        self.circuit.parts.iter().find(|p| p.kind == kind).unwrap().id
    }
}

fn sketch(source: &str) -> Rig {
    rig(Template::Blink, "esp32-devkit-v1", Some(source))
}
/// What a sketch prints whose setup() is `body`.
fn says(body: &str) -> Vec<String> {
    says_with("", body)
}
fn says_with(before: &str, body: &str) -> Vec<String> {
    let mut r = sketch(&format!("#include <Arduino.h>\n{before}\nvoid setup() {{\n{body}\n}}\nvoid loop() {{}}\n"));
    r.run(0.3);
    let mut said: Vec<String> = r.lines.into_iter().map(|l| l.1).collect();
    said.extend(r.ended);
    said
}
/// The problems of a sketch as "line:column message", counted from 1.
fn problems(source: &str) -> Vec<String> {
    match Vm::new(&[("main.cpp".into(), format!("#include <Arduino.h>\n{source}"))], by_id("esp32-devkit-v1").unwrap()) {
        Ok(_) => vec![],
        Err(p) => p.iter().map(|p| format!("{}:{} {}", p.line, p.column + 1, p.message)).collect(),
    }
}

// ---- The language ----

/// Where the ESP32 differs from the computer that runs the tests.
#[test]
fn numbers_have_the_sizes_of_the_board() {
    let said = says(
        "long a = 2147483647; a++; Serial.println(a);
         unsigned long b = 0; b--; Serial.println(b);
         Serial.println(sizeof(long)); Serial.println(sizeof(void *)); Serial.println(sizeof(size_t)); Serial.println(sizeof(long long));
         char c = 200; Serial.println((int)c);
         int d = 2147483647; d += 1; Serial.println(d);
         Serial.println(1L << 31); Serial.println(1LL << 32); Serial.println(100000 * 100000);
         unsigned long start = 4294967290UL; Serial.println(5 - start); Serial.printf(\"%ld %lu\\n\", -1L, 4294967295UL);",
    );
    assert_eq!(said, ["-2147483648", "4294967295", "4", "4", "4", "8", "200", "-2147483648", "-2147483648", "4294967296", "1410065408", "11", "-1 4294967295"]);
}

/// Runs a sketch here and as the desktop app does, and compares every line up to "done".
fn like_the_compiler(source: &str) {
    // The sketches look into corners that a careful programmer would avoid.
    let source = format!("#pragma GCC diagnostic ignored \"-Weverything\"\n{source}");
    let real = {
        let r = launch(Template::Blink, "esp32-devkit-v1", Some(&source));
        let mut lines = Vec::new();
        while lines.last().is_none_or(|l| l != "done") {
            lines.push(r.line("prints", |_| true));
        }
        lines
    };
    let mut mine = sketch(&source);
    mine.run(3.);
    assert_eq!(mine.ended, None);
    for (i, line) in real.iter().enumerate() {
        assert_eq!(mine.lines.get(i).map(|l| &l.1), Some(line), "line {i}, after {:?}", mine.lines.get(i.wrapping_sub(1)));
    }
}
#[test]
fn the_language_is_what_a_compiler_makes_of_it() {
    like_the_compiler(include_str!("tests/language.cpp"));
}
#[test]
fn the_library_is_what_a_compiler_makes_of_it() {
    like_the_compiler(include_str!("tests/library.cpp"));
}
#[test]
fn hobby_sketches_are_what_a_compiler_makes_of_them() {
    like_the_compiler(include_str!("tests/sketches.cpp"));
}

#[test]
fn objects_are_what_a_compiler_makes_of_them() {
    like_the_compiler(include_str!("tests/objects.cpp"));
}

/// Random numbers that are the same in every run.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len())]
    }
}
/// More rounds than usual, for a longer search.
fn rounds(usual: usize) -> usize {
    std::env::var("SOLDER_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(usual)
}

/// An expression, and whether it is a fraction. Nothing in it is undefined, such as a sum
/// beyond `int`, because compilers make different things of that.
fn expression(d: &mut Dice, depth: usize) -> (String, bool) {
    if depth == 0 || d.roll(8) == 0 {
        return match d.roll(4) {
            0 => (d.pick(&["0", "1", "-1", "7", "255", "65535u", "0x80000000", "3LL", "'a'", "true", "1000000007"]).into(), false),
            1 if d.roll(3) == 0 => (d.pick(&["f1", "f2", "d1", "0.5f", "2.25"]).into(), true),
            _ => (d.pick(&["i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64", "b"]).into(), false),
        };
    }
    let (a, x) = expression(d, depth - 1);
    let (b, y) = expression(d, depth - 1);
    match d.roll(12) {
        0..=2 if x || y => (format!("({a} {} {b})", d.pick(&["+", "-", "*"])), true),
        0 => (format!("((uint32_t)({a}) {} {b})", d.pick(&["+", "-", "*"])), false),
        1 => (format!("((int16_t)({a}) {} (uint8_t)({b}))", d.pick(&["+", "-", "*"])), false),
        2 => (format!("((int8_t)({a}) {} (uint64_t)({b}))", d.pick(&["+", "-", "*"])), false),
        3 if !x && !y => (format!("({a} {} (({b}) & 1023 | 1))", d.pick(&["/", "%"])), false),
        4 if !x && !y => (format!("({a} {} {b})", d.pick(&["&", "|", "^"])), false),
        5 if !x && !y => (format!("((int16_t)({a}) {} (({b}) & 7))", d.pick(&["<<", ">>"])), false),
        6 => (format!("({a} {} {b})", d.pick(&["<", ">", "<=", ">=", "==", "!=", "&&", "||"])), false),
        7 => (format!("({a} ? {b} : {a})"), x || y),
        8 if !x => (format!("({}(int16_t)({a}))", d.pick(&["~", "- ", "+ ", "!"])), false),
        9 if !x => (format!("({})({a})", d.pick(&["int8_t", "uint8_t", "int16_t", "uint16_t", "int", "unsigned", "int64_t", "uint64_t", "bool"])), false),
        10 => (format!("({})({a})", d.pick(&["float", "double"])), true),
        11 if !y => (format!("(i32 = 5, i32 {} (int16_t)({b}), i32++ + --u8)", d.pick(&["+=", "-=", "=", "*=", "^="])), false),
        _ => (a, x),
    }
}
/// Hundreds of random sums, with all the promotions and conversions between types.
/// Some of these read and change a variable in one expression. C++ leaves that order open
/// and GCC, the compiler of Linux and MinGW, takes another one than clang.
#[cfg(target_os = "macos")]
#[test]
fn random_expressions_are_what_a_compiler_makes_of_them() {
    let mut d = Dice((rounds(1) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut source = String::from("#include <Arduino.h>\nvolatile int8_t i8; volatile uint8_t u8; volatile int16_t i16; volatile uint16_t u16; volatile int i32; volatile uint32_t u32; volatile int64_t i64; volatile uint64_t u64; volatile bool b; volatile float f1, f2; volatile double d1;\nvoid reset() { i8 = -100; u8 = 200; i16 = -30000; u16 = 60000; i32 = -123456; u32 = 4000000000u; i64 = -5000000000LL; u64 = 1ULL << 63; b = true; f1 = 1.7f; f2 = -1e6f; d1 = 0.1; }\n");
    for part in 0..10 {
        source += &format!("void part{part}() {{\n");
        for n in 0..40 {
            let (e, fraction) = expression(&mut d, 3);
            let print = if fraction { format!("Serial.printf(\"%.6g\\n\", (double)({e}))") } else { format!("Serial.println({e})") };
            source += &format!("reset(); Serial.print(\"{part}.{n} \"); {print};\n");
        }
        source += "}\n";
    }
    source += "void setup() { Serial.begin(115200);\n";
    for part in 0..10 {
        source += &format!("part{part}();\n");
    }
    source += "Serial.println(\"done\"); }\nvoid loop() { delay(1000); }\n";
    if std::env::var("SOLDER_SHOW").is_ok() {
        println!("{source}");
    }
    like_the_compiler(&source);
}

#[test]
fn several_files_make_one_sketch() {
    let files = [
        ("motor.h", "#pragma once\n#include <Arduino.h>\nclass Motor { public: int speed(int v); static int count; };\nextern int shared;\n"),
        ("motor.cpp", "#include \"motor.h\"\nint Motor::count = 3;\nint shared = 4;\nstatic int own = 1;\nint Motor::speed(int v) { return v * 2 + own; }\n"),
        ("main.ino", "#include \"motor.h\"\nMotor m;\nvoid setup() { Serial.println(m.speed(5) + Motor::count * 100 + shared * 1000); }\nvoid loop() {}\n"),
    ];
    let files: Vec<_> = files.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
    let board = by_id("esp32-devkit-v1").unwrap();
    let mut vm = Vm::new(&files, board).unwrap_or_else(|p| panic!("{p:?}"));
    let mut bus = Bus::new(&Circuit::default(), board);
    let lines: Vec<String> = (0..5).flat_map(|_| vm.advance(DT, &Sensed::default(), &mut bus).lines).collect();
    assert_eq!(lines, ["4311"]);
    let mut wrong = files.clone();
    wrong[1].1 += "int x = nothing;\n";
    let p = Vm::new(&wrong, board).err().unwrap();
    assert_eq!((&*p[0].file, p[0].line, p[0].column), ("motor.cpp", 5, 8));
}

// ---- Mistakes ----

#[test]
fn mistakes_are_found_before_the_sketch_runs() {
    for (source, wanted) in [
        ("void setup() { int x = 5 }\nvoid loop() {}", "1:25 expected ';' before '}'"),
        ("void setup() { digitalWrit(2, HIGH); }\nvoid loop() {}", "1:16 'digitalWrit' was not declared in this scope. Did you mean 'digitalWrite'?"),
        ("void setup() { pinMode(2); }\nvoid loop() {}", "1:16 too few arguments to function"),
        ("int f(int a) { return a; }\nvoid setup() { f(1, 2); }\nvoid loop() {}", "2:16 too many arguments to function"),
        ("void setup() { int x = \"abc\"; }\nvoid loop() {}", "1:24 cannot convert 'const char*' to 'int'"),
        ("void setup() { String s; int n = s; }\nvoid loop() {}", "1:34 cannot convert 'String' to 'int'"),
        ("void setup() { Serial.printn(3); }\nvoid loop() {}", "1:23 'class HardwareSerial' has no member named 'printn'"),
        ("void setup() { const int a = 1; a = 2; }\nvoid loop() {}", "1:35 assignment of read-only variable 'a'"),
        ("void setup() { return 5; }\nvoid loop() {}", "1:23 return-statement with a value"),
        ("void setup() {\nvoid loop() {}", "2:6 a function-definition is not allowed here."),
        ("void setup() {} }\nvoid loop() {}", "1:17 expected declaration before '}' token"),
        ("void setup() { later(); }\nvoid loop() {}\nvoid later() {}", "1:16 'later' was not declared in this scope. It is defined further down, on line 4."),
        ("struct A { int b; }\nvoid setup() {}\nvoid loop() {}", "1:20 expected ';' after the '}'"),
        ("void setup() {}", "This sketch has no loop() function."),
        ("Foo bar;\nvoid setup() {}\nvoid loop() {}", "1:1 'Foo' does not name a type"),
        ("class A { int x; };\nvoid setup() { A a; a.x = 1; }\nvoid loop() {}", "2:23 'A::x' is private"),
    ] {
        let found = problems(source);
        assert!(found.first().is_some_and(|p| p.contains(wanted)), "{source}\nwanted {wanted}\ngot {found:?}");
    }
}

#[test]
fn what_is_not_here_is_said_at_its_place() {
    for (source, wanted) in [
        ("template <class T> T twice(T x) { return x; }\nvoid setup() {}\nvoid loop() {}", "1:1 Templates are not available in the browser demo. The desktop app compiles your real code."),
        ("#include <vector>\nvoid setup() {}\nvoid loop() {}", "1:10 The C++ library <vector> is not available"),
        ("void setup() { int n = 5; auto f = [n]() { return n; }; }\nvoid loop() {}", "1:36 Lambdas that capture variables are not available"),
        ("void setup() { try { } catch (...) { } }\nvoid loop() {}", "1:16 Exceptions are not available"),
        ("#include \"nothere.h\"\nvoid setup() {}\nvoid loop() {}", "1:10 There is no file \"nothere.h\""),
    ] {
        let found = problems(source);
        assert!(found.len() == 1 && found[0].contains(wanted), "{source}\nwanted {wanted}\ngot {found:?}");
    }
    let board = by_id("esp32-devkit-v1").unwrap();
    let web = Vm::new(&[("main.cpp".into(), Template::Web.main_source(board))], board).err().unwrap();
    assert_eq!(web.len(), 1, "{web:?}");
    assert!(web[0].message.starts_with("WiFi and web servers are not available in the browser demo"), "{web:?}");
}

/// A sketch that a board would crash on stops with the line, and nothing else happens.
#[test]
fn crashes_name_the_line() {
    for (body, wanted) in [
        ("int v[3]; int i = 3;\nv[i] = 1;", "line 5: it used element 3 of an array that has only 3"),
        ("int *p = nullptr;\n*p = 1;", "line 5: it used a null pointer"),
        ("int z = 0;\nSerial.println(5 / z);", "line 5: it divided a whole number by zero"),
        ("int v[2]; int *q = v;\nq[500000] = 1;", "line 5: it "),
        ("while (true) new int[1000];", "line 4: it ran out of memory"),
        ("String s; while (true) s += \"xxxxxxxxxxxxxxxxxxxxxxxx\";", "it ran out of memory"),
        ("int *p = new int; delete p; *p = 1;", "it wrote memory that was deleted before"),
        ("char b[4]; strcpy(b, \"too long\");", "it wrote outside of an array"),
        ("void (*f)() = nullptr; f();", "it called a function through a null pointer"),
        ("deep(1);", "line 2: its functions call each other too deeply"),
    ] {
        let said = says_with("int deep(int n) { return deep(n + 1) + 1; }", body);
        assert!(said.last().is_some_and(|l| l.contains(wanted)), "{body}\nwanted {wanted}\ngot {said:?}");
    }
}

#[test]
fn an_endless_loop_only_uses_up_time() {
    let mut r = sketch("#include <Arduino.h>\nvolatile int n;\nvoid tick() { n++; }\nvoid setup() { pinMode(4, OUTPUT); while (true) {} }\nvoid loop() {}\n");
    r.run(1.);
    assert_eq!(r.ended, None);
    // Printing without end is slowed by nothing, but must not grow without limit.
    let mut r = sketch("#include <Arduino.h>\nvoid setup() { while (true) Serial.println(\"again and again\"); }\nvoid loop() {}\n");
    let s = r.vm.advance(DT, &r.sensed, &mut r.bus);
    let s = [s, r.vm.advance(DT, &Sensed { gpio: [(4, 0.)].into(), ..Default::default() }, &mut r.bus)];
    assert!(s.iter().map(|s| s.lines.len()).sum::<usize>() < 100_000);
}

// ---- Time and pins ----

#[test]
fn pins_change_at_their_exact_times() {
    let mut r = sketch("#include <Arduino.h>\nvoid setup() { pinMode(4, OUTPUT); }\nvoid loop() { digitalWrite(4, HIGH); delayMicroseconds(300); digitalWrite(4, LOW); delayMicroseconds(700); }\n");
    r.run(1.);
    let on: Vec<f64> = r.edges.iter().filter(|e| e.1 == 4 && matches!(e.2, Pin::Drive { duty: 1., .. })).map(|e| e.0).collect();
    // About a thousand turns, each a little longer than its delays.
    assert!((930..1000).contains(&on.len()), "{}", on.len());
    for w in on.windows(2) {
        assert!((0.001..0.00106).contains(&(w[1] - w[0])), "{w:?}");
    }
    // The LED sees the average, and the engine a pin that is on for that part of the time.
    let s = r.vm.advance(DT, &r.sensed, &mut r.bus);
    let Some(Pin::Drive { duty, .. }) = s.held(DT).get(&4).copied() else { panic!() };
    assert!((duty - 0.29).abs() < 0.03, "{duty}");
}

#[test]
fn shift_registers_answer_between_two_edges() {
    let mut r = sketch("#include <Arduino.h>\nvolatile int edges = 0;\n\
        void load() { digitalWrite(4, LOW); digitalWrite(4, HIGH); }\n\
        void setup() { pinMode(4, OUTPUT); pinMode(18, OUTPUT); pinMode(19, INPUT); digitalWrite(4, HIGH); delay(50); }\n\
        void loop() { load(); int v = 0; for (int i = 0; i < 10; i++) { v = v << 1 | digitalRead(19); digitalWrite(18, HIGH); digitalWrite(18, LOW); }\n\
          load(); int late = shiftIn(19, 18, MSBFIRST); digitalWrite(18, HIGH); load(); int right = shiftIn(19, 18, MSBFIRST);\n\
          attachInterrupt(19, [] { edges++; }, RISING); edges = 0; load(); shiftIn(19, 18, MSBFIRST); detachInterrupt(19);\n\
          Serial.printf(\"%03x %02x %02x %d\\n\", v, late, right, edges); delay(50); }\n");
    let answer = |bits: &str| crate::logic::Answer { data: 19, clock: Some(18), load: 4, inhibit: None, bits: bits.into() };
    let mut said = Vec::new();
    // GPIO19 has whatever the solver last saw, which must not disturb.
    for (bits, volts) in [("110100101", 0.), ("001011000", 3.3)] {
        let sensed = Sensed { gpio: [(19, volts)].into(), answers: vec![answer(bits)], ..Default::default() };
        for _ in 0..20 {
            said.extend(r.vm.advance(DT, &sensed, &mut r.bus).lines);
        }
    }
    assert_eq!((said.first().unwrap().as_str(), said.last().unwrap().as_str()), ("34b a5 d2 4", "0b0 58 2c 2"));
}

#[test]
fn blink_has_its_period() {
    for board in ["esp32-devkit-v1", "esp32-c3-supermini"] {
        let mut r = rig(Template::Blink, board, None);
        r.run(5.);
        let highs: Vec<f64> = r.edges.iter().filter(|e| matches!(e.2, Pin::Drive { duty: 1., .. })).map(|e| e.0).collect();
        assert!(highs.len() >= 4, "{board} {highs:?}");
        assert!(highs.windows(2).all(|w| (w[1] - w[0] - 1.).abs() < 0.001), "{board} {highs:?}");
        assert_eq!(r.lines.iter().filter(|l| l.1 == "on").count(), 5, "{board}");
    }
}

#[test]
fn the_motor_holds_its_speed_and_can_be_tuned() {
    let mut r = rig(Template::MotorPid, "esp32-devkit-v1", None);
    r.run(6.);
    let rpm = r.values("rpm");
    let steady = &rpm[rpm.len() - 60..];
    let off = steady.iter().filter(|v| (*v - 120.).abs() > 12.).count();
    assert!(off == 0, "unsteady: {steady:?}");
    r.vm.send("target=-60");
    r.run(6.);
    assert_eq!(r.values("target").last(), Some(&-60.));
    let rpm = r.values("rpm");
    let now = rpm[rpm.len() - 20..].iter().sum::<f64>() / 20.;
    assert!((now + 60.).abs() < 4., "{now}");
    // Without any gain the motor gets no power.
    for l in ["target=100", "kp=0", "ki=0", "kd=0", "kf=0"] {
        r.vm.send(l);
    }
    r.run(4.);
    assert!(r.frame.parts[&r.part(Kind::EncoderMotor)].rpm.abs() < 60., "{:?}", r.lines.last());
}

#[test]
fn the_rover_looks_around_and_measures() {
    let mut r = rig(Template::Rover, "esp32-devkit-v1", None);
    let servo = r.part(Kind::Servo);
    let mut angles = (f32::MAX, f32::MIN);
    for _ in 0..400 {
        r.run(DT);
        let a = r.frame.parts[&servo].angle;
        angles = (angles.0.min(a), angles.1.max(a));
    }
    assert!(angles.0 < 50. && angles.1 > 130., "{angles:?}");
    let far = r.values("distance");
    assert!(far[5..].iter().all(|d| (d - 60.).abs() < 1.), "{far:?}");
    assert!(r.lines.iter().any(|l| l.1.starts_with("Clearest heading is ")));
}

#[test]
fn the_sensor_sketch_reads_the_knob() {
    let mut r = rig(Template::Sensor, "esp32-c3-supermini", None);
    r.run(2.);
    assert!((r.values("raw").last().unwrap() - 1650.).abs() < 40.);
    assert!((r.values("filtered").last().unwrap() - 1650.).abs() < 60.);
    let mut c = r.circuit.clone();
    c.parts.iter_mut().find(|p| p.kind == Kind::Potentiometer).unwrap().value = 90.;
    r.world.set_circuit(c);
    r.run(2.);
    assert!(*r.values("raw").last().unwrap() > 2800., "{:?}", r.lines.last());
}

#[test]
fn the_level_shows_something() {
    let mut r = rig(Template::Level, "esp32-devkit-v1", None);
    r.run(3.);
    assert!(!r.values("pitch").is_empty(), "{:?}", r.lines);
    assert!(r.lines.iter().all(|l| !l.1.contains("No answer")), "{:?}", r.lines);
    let shown = r.frame.parts[&r.part(Kind::Oled)].level;
    assert!(shown > 0.01, "{shown}");
}

/// The counts of a step come evenly spread, also where a step has a half of one.
#[test]
fn encoder_edges_keep_their_pace() {
    let mut r = sketch(
        "#include <Arduino.h>\nvolatile unsigned long last = 0, least = 1000000, most = 0; volatile int n = 0;\n\
         void IRAM_ATTR edge() { unsigned long t = micros(); if (++n > 20) { unsigned long d = t - last; if (d < least) least = d; if (d > most) most = d; } last = t; }\n\
         void setup() { pinMode(4, INPUT); pinMode(5, INPUT); attachInterrupt(digitalPinToInterrupt(4), edge, RISING); }\n\
         void loop() { delay(500); Serial.printf(\"n:%d,least:%lu,most:%lu\\n\", n, least, most); }\n",
    );
    // 660 a second, handed out as whole counts for each step.
    let mut given = 0;
    for step in 1..=200 {
        let count = (f64::from(step) * 6.6) as i32 - given;
        given += count;
        let sensed = Sensed { gpio: [(4, 0.), (5, 0.)].into(), encoders: vec![(4, 5, count)], ..Default::default() };
        let s = r.vm.advance(DT, &sensed, &mut r.bus);
        r.lines.extend(s.lines.into_iter().map(|l| (0., l)));
    }
    let l = &r.lines.last().unwrap().1;
    assert!((field(l, "n") - 660. * 1.5).abs() < 15., "{l}");
    assert!(field(l, "least") > 1300. && field(l, "most") < 1800., "{l}");
}

#[test]
fn lines_from_the_monitor_arrive() {
    let mut r = sketch("#include <Arduino.h>\nvoid setup() { Serial.begin(9600); }\nvoid loop() { if (Serial.available()) { String s = Serial.readStringUntil('\\n'); s.trim(); Serial.println(\"got \" + s); } }\n");
    r.run(0.1);
    r.vm.send("one");
    r.vm.send("two words");
    r.run(0.1);
    let said: Vec<&str> = r.lines.iter().map(|l| &*l.1).collect();
    assert_eq!(said, ["got one", "got two words"]);
    assert!(telemetry::parse("got one").is_empty());
    // Nobody reads this. It must not pile up.
    let mut r = sketch("void setup() {}\nvoid loop() {}\n");
    for _ in 0..1000 {
        r.vm.send(&"x".repeat(1000));
    }
    r.run(0.05);
}

// ---- Anything at all ----

const WORDS: &[&str] = &[
    "int", "{", "}", "(", ")", ";", ",", "*", "&", "[", "]", "0", "-1", "99999999999", "0x", "1e999", "\"", "'", "\\", "struct", "class", "operator", "new", "delete", "return", "while(1)", "for(;;)", "if", "else",
    "switch", "case 1:", "default:", "enum", "union", "const", "static", "auto", "[]", "::", "->", ".", "...", "?", ":", "<<", ">>=", "%", "/0", "String", "Serial", "void", "this", "sizeof", "typedef", "using", "~", "!",
    "virtual", "= 0", "#define A A\n", "#define B(x) B(x x)\n", "#if\n", "#endif\n", "#include \"main.cpp\"\n", "##", "/*", "//", "é", "\u{0}", "nullptr", "float", "uint8_t", "char", "[1000]", "&&", "=", "{{{{", "((((", "setup()", "loop",
];
fn spoil(d: &mut Dice, text: &str) -> String {
    let mut t: Vec<char> = text.chars().collect();
    // Half of them only get other numbers and still run.
    let kinds = if d.roll(2) == 0 { 5..6 } else { 0..6 };
    for _ in 0..1 + d.roll(4) {
        let at = d.roll(t.len().max(1)).min(t.len());
        let end = (at + 1 + d.roll(12)).min(t.len());
        match kinds.start + d.roll(kinds.len()) {
            0 => drop(t.drain(at..end)),
            1 | 2 => drop(t.splice(at..at, d.pick(WORDS).chars())),
            3 => drop(t.splice(at..end, d.pick(WORDS).chars())),
            4 => {
                let piece: Vec<char> = t[at..(at + d.roll(200)).min(t.len())].to_vec();
                let to = d.roll(t.len().max(1)).min(t.len());
                t.splice(to..to, piece);
            }
            _ => {
                // Another number, which moves indexes and ends of loops.
                if let Some(i) = (at..t.len()).find(|i| t[*i].is_ascii_digit()) {
                    t[i] = char::from(b'0' + d.roll(10) as u8);
                }
            }
        }
    }
    t.into_iter().collect()
}
/// Whatever visitors type, there is an answer: problems, or a sketch that runs or stops.
#[test]
fn no_text_breaks_it() {
    let board = by_id("esp32-devkit-v1").unwrap();
    let mut sources: Vec<String> = Template::ALL.iter().filter(|t| t.main_source(board).contains("#include")).map(|t| t.main_source(board)).collect();
    sources.extend([include_str!("tests/language.cpp"), include_str!("tests/library.cpp"), include_str!("tests/sketches.cpp"), include_str!("tests/objects.cpp")].map(String::from));
    let each = rounds(400) / 4;
    std::thread::scope(|s| {
        for worker in 0..4u64 {
            let sources = &sources;
            s.spawn(move || {
                let mut d = Dice(0x5EED + worker * 7919 + each as u64);
                let mut ran = 0;
                for n in 0..each {
                    let text = if n % 10 == 0 {
                        (0..d.roll(60)).map(|_| d.pick(WORDS)).collect::<Vec<_>>().join(" ")
                    } else {
                        let from = &sources[d.roll(sources.len())];
                        spoil(&mut d, from)
                    };
                    let started = std::time::Instant::now();
                    let result = std::panic::catch_unwind(|| {
                        let Ok(mut vm) = Vm::new(&[("main.cpp".into(), text.clone())], board) else { return 0 };
                        let mut bus = Bus::new(&Circuit::starter(Template::Level, board), board);
                        for i in 0..12 {
                            let sensed = Sensed { gpio: (0..40).map(|p| (p, f64::from(i % 3))).collect(), encoders: vec![(25, 26, 7)], echoes: vec![(18, 5, 3000)], ..Default::default() };
                            let s = vm.advance(DT, &sensed, &mut bus);
                            assert!(s.changes.len() <= 10_000 && s.lines.len() < 100_000);
                        }
                        1
                    });
                    let took = started.elapsed().as_secs_f64();
                    match result {
                        Ok(r) if took < 20. => ran += r,
                        _ => panic!("took {took} s:\n{text}"),
                    }
                }
                assert!(ran > each / 10, "only {ran} of {each} ran");
            });
        }
    });
}
/// Each level that looks twice at the one below would double the work.
#[test]
fn nested_expressions_do_not_take_forever() {
    let nested = |open: &str, inside: &str, close: &str| format!("int a[5];\nvoid setup() {{ auto x = {}{inside}{}; }}\nvoid loop() {{}}", open.repeat(20), close.repeat(20));
    for source in [nested("(a[0] ? 1.0 : ", "1", ")"), nested("(a[0] ? String(1) : ", "\"\"", ")"), nested("[]() { return ", "1", "; }()"), nested("a[", "1", "]"), nested("abs(", "1", ")")] {
        assert_eq!(problems(&source), [""; 0], "{source}");
    }
}
/// Without optimisation the frames are several times as large as in the browser demo,
/// more than the threads of tests have room for.
fn with_a_large_stack(source: String) -> Vec<String> {
    std::thread::Builder::new().stack_size(8 << 20).spawn(move || problems(&source)).unwrap().join().unwrap()
}
#[test]
fn definitions_that_need_themselves_have_an_end() {
    for (source, wanted) in [
        ("class A { public: A(const A) {} A() {} };", "1:19 invalid constructor; you probably meant 'A (const A&)'"),
        ("int f(int n = f()) { return n; }\nint x = f();", "nested too deeply, or needs itself"),
        ("struct A { A(int n = A().n) : n(n) {} int n; };\nA a;", "nested too deeply, or needs itself"),
        ("struct A { A a; };", "1:14 "),
    ] {
        let found = with_a_large_stack(format!("{source}\nvoid setup() {{}}\nvoid loop() {{}}"));
        assert!(found.first().is_some_and(|p| p.contains(wanted)), "{source}\nwanted {wanted}\ngot {found:?}");
    }
    // These only have no end while they run.
    for source in ["struct A { int n = A().n; };\nA a;", "struct A { A *p = new A(); };\nA a;", "struct A { A() { A b; } ~A() { A c; } };\nA a;", "auto f = []() { return 1; };\nint g() { return g(); }\nint x = g();"] {
        let mut r = sketch(&format!("{source}\nvoid setup() {{}}\nvoid loop() {{}}"));
        r.run(0.2);
        assert!(r.ended.as_ref().is_some_and(|e| e.contains("too deeply") || e.contains("memory")), "{source} {:?}", r.ended);
    }
}
/// Deep nesting must not use up the stack, which is small in a browser.
#[test]
fn deep_nesting_is_refused() {
    let many = 20_000;
    let inside = |s: String| format!("void setup() {{ {s} }}\nvoid loop() {{}}");
    for source in [
        inside(format!("int x = {}1{};", "(".repeat(many), ")".repeat(many))),
        inside(format!("int x = {}1;", "-".repeat(many).replace("--", "- -"))),
        inside(format!("int x = 1{};", "+1".repeat(many))),
        inside(format!("{}{}", "{".repeat(many), "}".repeat(many))),
        inside(format!("{};", "if (1) ".repeat(many))),
        inside(format!("int x{};", "[1]".repeat(many))),
        inside(format!("int {}x;", "*".repeat(many))),
        inside(format!("bool x = {}1;", "1 ? 1 : ".repeat(many))),
        inside(format!("int x[1] = {}1{};", "{".repeat(many), "}".repeat(many))),
        format!("{}int x;{}", "struct A { ".repeat(many), "};".repeat(many)),
        "(".repeat(many),
        "{".repeat(many),
        format!("#define A(x) x\nint x = {}1{};", "A(".repeat(many), ")".repeat(many)),
        (0..60).fold("#define A0 1\n".to_string(), |s, i| format!("{s}#define A{} (A{i} + A{i})\n", i + 1)) + "int x = A60;\n",
        "#if 1\n".repeat(many),
        format!("#if {}1{}\n#endif\n", "(".repeat(many), ")".repeat(many)),
    ] {
        let start = source.chars().take(60).collect::<String>();
        let found = with_a_large_stack(source);
        assert!(found.iter().all(|p| !p.is_empty()), "{start}");
    }
}

/// The demo must keep up in a browser, which is slower than this. Only with optimisation.
#[test]
fn it_is_much_faster_than_real_time() {
    let mut r = rig(Template::MotorPid, "esp32-devkit-v1", None);
    let mut spent = std::time::Duration::ZERO;
    for _ in 0..1000 {
        let t = std::time::Instant::now();
        let s = r.vm.advance(DT, &r.sensed, &mut r.bus);
        spent += t.elapsed();
        r.sensed = r.world.step(&s.held(DT), DT).1;
    }
    let times = 10. / spent.as_secs_f64();
    println!("{times:.0} times faster than real time");
    assert!(times > if cfg!(debug_assertions) { 2. } else { 20. }, "{times}");
}

#[test]
fn text_displays_work_in_the_browser_too() {
    use crate::circuit::End;
    use crate::sim::tests::{TEXTS, TEXT_WIRES, check_texts};
    let mut r = sketch(TEXTS);
    let board = by_id("esp32-devkit-v1").unwrap();
    let ids = [r.circuit.board_part().unwrap().id, r.circuit.add(Kind::LcdI2c, 60, 0), r.circuit.add(Kind::Lcd, 60, 20)];
    for (p, x, q, y) in TEXT_WIRES {
        let end = |part, name| End { part, terminal: r.circuit.part(part).unwrap().terminal(name, board).unwrap() };
        let (x, y) = (end(ids[*p], x), end(ids[*q], y));
        assert!(r.circuit.connect(x, y, 0));
    }
    r.bus.set_circuit(&r.circuit);
    r.world.set_circuit(r.circuit.clone());
    // The parts have power before the sketch starts.
    let mut frame = r.world.step(&Default::default(), DT).0;
    r.bus.follow(&mut frame, DT);
    let mut frames = 0;
    while !r.lines.iter().any(|l| l.1 == "shown") {
        r.run(DT);
        frames += 1;
        assert!(frames < 300, "{:?}", r.ended);
    }
    r.run(0.1);
    check_texts(&r.frame, &ids);
}

/// Two laser sensors without noise.
fn lasers(source: &str, far: [f64; 2], more: &[(usize, &str, usize, &str)]) -> Rig {
    use crate::circuit::End;
    let mut r = sketch(source);
    let board = by_id("esp32-devkit-v1").unwrap();
    let ids = [r.circuit.board_part().unwrap().id, r.circuit.add(Kind::LaserSensor, 60, 0), r.circuit.add(Kind::LaserSensor, 60, 20)];
    for (id, mm) in ids[1..].iter().zip(far) {
        let p = r.circuit.part_mut(*id).unwrap();
        p.value = mm;
        p.set_dial(2, 0.);
    }
    for (p, x, q, y) in crate::sim::tests::LASER_WIRES.iter().chain(more) {
        let end = |part, name| End { part, terminal: r.circuit.part(part).unwrap().terminal(name, board).unwrap() };
        let (x, y) = (end(ids[*p], x), end(ids[*q], y));
        assert!(r.circuit.connect(x, y, 0));
    }
    r.bus.set_circuit(&r.circuit);
    r.world.set_circuit(r.circuit.clone());
    r.run(1.5);
    r
}

#[test]
fn laser_sensors_measure_in_the_browser_too() {
    let r = lasers(crate::sim::tests::LASERS, [456., 1500.], &[]);
    let last = &r.lines.last().unwrap().1;
    assert!(last.starts_with("a 456 b 8190 model ee"), "{last}");
    assert!(r.lines.len() > 3 && r.frame.alerts.is_empty(), "{:?} {:?}", r.lines, r.frame.alerts);
}

#[test]
fn laser_libraries_work_in_the_browser_too() {
    let r = lasers(crate::sim::tests::LASER_LIBRARIES, [321., 1900.], &[(1, "GPIO1", 0, "GPIO23")]);
    let lines: Vec<&str> = r.lines.iter().map(|l| l.1.as_str()).collect();
    assert_eq!(lines[..2], ["begin 1 1 1", "wrong 0 0"]);
    assert!(lines.len() > 6 && lines[2..].iter().all(|l| *l == "near 321 late 0 far 1900 status 0"), "{lines:?}");
}

#[test]
fn variables_may_have_the_name_of_a_type() {
    let said = says_with("int twice(int word) { return word * 2; }\nstruct Text { String word; int size() { return word.length(); } };", "\
        String word = \"abc\"; word += 'd'; Text t; t.word = word;
        { int byte = 7; byte = byte + 1; Serial.println(byte); }
        byte b = 200; b += 100;
        Serial.println(word.length() + twice(4) + t.size() + b);");
    assert_eq!(said[..2], ["8", "60"], "{said:?}");
}

#[test]
fn loops_go_over_a_list_in_braces() {
    let r = {
        let mut r = sketch(r#"#include <Arduino.h>
struct Leg { int pin; float at; };
struct Loud { int n; Loud(int n) : n(n) {} Loud(const Loud &o) : n(o.n) {} ~Loud() { Serial.printf("~%d ", n); } };
void setup() {
  Serial.begin(115200);
  int sum = 0;
  for (int pin : {4, 5, 18}) { if (pin == 5) continue; sum += pin; }
  for (auto x : {1.5f, 2.5f}) sum += x * 2;
  for (const auto &word : {"one", "three"}) sum += strlen(word);
  for (String word : {"ab", "c"}) sum += word.length();
  for (const Leg &leg : {Leg{1, 2}, Leg{3, 4}}) sum += leg.pin * leg.at;
  for (int row : {10, 20}) for (int column : {row + 1, row + 2}) sum += column;
  Serial.println(sum);
  for (const Loud &l : {Loud(1), Loud(2)}) if (l.n == 2) break;
  Serial.println("end");
  { Loud many[5] = {1, 2, 3, 4, 5}; }
  Serial.println();
}
void loop() {}
"#);
        r.run(0.1);
        r
    };
    let lines: Vec<&str> = r.lines.iter().map(|l| l.1.as_str()).collect();
    // 22, 8, 8, 3, 14 and 66.
    assert_eq!(lines[0], "121");
    assert_eq!(lines[1..], ["~2 ~1 end", "~5 ~4 ~3 ~2 ~1 "]);
}

/// The template's robot finds its way around its track, and waits for what stands on it.
#[test]
fn the_line_follower_drives_around_its_track() {
    use crate::world::{Scene, Shape};
    let mut r = rig(Template::LineFollower, "esp32-devkit-v1", None);
    let mut scene = Scene::starter(Template::LineFollower, &r.circuit).unwrap();
    assert_eq!(crate::world::check::check(&scene, &r.circuit), Vec::<String>::new());
    let track = crate::world::shapes::Room::new(&scene).tapes.remove(0);
    r.world.set_scene(Some(scene.clone()));
    let (mut turned, mut last, mut worst, mut fastest) = (0., None, 0f64, 0f64);
    for _ in 0..300 {
        r.run(0.1);
        assert!(r.frame.alerts.is_empty(), "{:?}", r.frame.alerts);
        let m = &r.frame.place.as_ref().unwrap().motion;
        // The sensors are on the line, 140 mm in front of the axle.
        let nose = m.robot.point(crate::world::math::v3(0.14, 0., 0.));
        worst = worst.max(track.away(nose.x, nose.y));
        fastest = fastest.max(m.speed.0);
        assert!(!m.touches);
        let a = (nose.y - 0.75).atan2(nose.x - 1.);
        if let Some(l) = last.replace(a) {
            let d: f64 = a - l;
            turned += d - (d / std::f64::consts::TAU).round() * std::f64::consts::TAU;
        }
    }
    eprintln!("{:.2} laps, at most {worst:.3} m away, {fastest:.2} m/s", turned / std::f64::consts::TAU);
    assert!(turned > std::f64::consts::TAU && worst < 0.03 && fastest < 0.6);
    // Something on the track right ahead of it.
    scene.robot.at = [1000., 235.];
    scene.add(Shape::Box { length: 40., width: 200., height: 100., reflection: 80. }, [1450., 330.], 25.);
    r.world.set_scene(Some(scene.clone()));
    r.run(8.);
    let m = &r.frame.place.as_ref().unwrap().motion;
    let gap = r.values("distance").pop().unwrap();
    assert!(m.speed.0.abs() < 0.01 && !m.touches && (3. ..13.).contains(&gap), "{gap} {m:?}");
    // It goes on when the way is free.
    scene.things.pop();
    r.world.set_scene(Some(scene));
    r.run(1.);
    assert!(r.frame.place.as_ref().unwrap().motion.speed.0 > 0.1);
}

/// 200 Hz, high for 30 % of the time, on GPIO4, and a slow sine from 0.5 to 2.5 V on GPIO34.
pub(crate) const LISTENS: &str = r#"#include <Arduino.h>
volatile unsigned long ups = 0;
void IRAM_ATTR up() { ups++; }
void setup() { Serial.begin(115200); pinMode(4, INPUT); attachInterrupt(digitalPinToInterrupt(4), up, RISING); }
void loop() {
  unsigned long from = ups, start = millis();
  int least = 9999, most = 0;
  while (millis() - start < 500) { int mv = analogReadMilliVolts(34); least = min(least, mv); most = max(most, mv); delayMicroseconds(200); }
  unsigned long n = ups - from;
  Serial.printf("ups:%lu,least:%d,most:%d,high:%lu,low:%lu\n", n, least, most, pulseIn(4, HIGH), pulseIn(4, LOW));
}
"#;

pub(crate) fn two_generators(board: &'static crate::board::Board) -> Circuit {
    let mut c = Circuit::new(board);
    let esp = c.board_part().unwrap().id;
    for (model, hz, dials, pad) in [(1, 200., [0., 3.3, 30.], "GPIO4"), (0, 20., [0.5, 2.5, 50.], "GPIO34")] {
        let g = c.add(Kind::Generator, 60, 10 * model as i32);
        let p = c.part_mut(g).unwrap();
        (p.model, p.value) = (model, hz);
        dials.iter().enumerate().for_each(|(i, x)| p.set_dial(i + 1, *x));
        for (name, pad) in [("OUT", pad), ("GND", "GND")] {
            let end = |part: u32, name: &str| crate::circuit::End { part, terminal: c.part(part).unwrap().terminal(name, board).unwrap() };
            let (a, b) = (end(g, name), end(esp, pad));
            assert!(c.connect(a, b, 0));
        }
    }
    c
}

#[test]
fn a_sketch_counts_measures_and_times_generators() {
    let mut r = sketch(LISTENS);
    r.world.set_circuit(two_generators(crate::board::by_id("esp32-devkit-v1").unwrap()));
    r.run(3.);
    let last = |name| *r.values(name).last().unwrap_or(&f64::NAN);
    let near = |name, want: f64, off: f64| assert!((last(name) - want).abs() <= off, "{name}: {:?}", r.lines);
    near("ups", 100., 1.);
    near("least", 500., 15.);
    near("most", 2500., 15.);
    near("high", 1500., 20.);
    near("low", 3500., 20.);
}
