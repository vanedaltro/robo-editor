//! Debugs a simulated sketch with the real debugger of this computer. Where there is none, or
//! where macOS would open a window to ask for the password, the tests say so and pass.
//! `src/debug/dap/tests.rs` covers the rest with a stand-in.
#![cfg(unix)]

use solder_core::board::by_id;
use solder_core::circuit::Circuit;
use solder_core::debug::simulated::{self, Plan};
use solder_core::debug::{Breakpoint, Command, Event, Rule, Session, Snapshot, Unavailable};
use solder_core::project::{Project, Template, create};
use solder_core::sim::{self, Simulation};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const SKETCH: &str = "#include <Arduino.h>
struct Point { int x; float y; };
int counter = 0;
unsigned long before = 0, now = 0;
int twice(int n) {
  int result = n * 2;
  return result;
}
void blink(void *) {
  for (int on = 0;; on = !on) digitalWrite(2, on), vTaskDelay(5);
}
void setup() {
  Serial.begin(115200), pinMode(2, OUTPUT);
  xTaskCreate(blink, \"blinker\", 4096, nullptr, 1, nullptr);
}
void loop() {
  counter++;
  String word = String(\"n\") + String(counter);
  Point p = {counter, 0.5};
  before = micros();
  int doubled = twice(counter);
  now = micros();
  Serial.printf(\"took:%lu,p:%d\\n\", now - before, p.x);
  delay(20);
}
";

/// The debugger, or `None` with a line that says why there is no test.
fn debugger(project: &Project) -> Option<Plan> {
    match simulated::plan(project) {
        Ok(plan) => Some(plan),
        Err(Unavailable::Missing(m)) => {
            println!("SKIPPED: {} is not installed. {}", m.tool, m.install);
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}

fn build(plan: &Plan) {
    for s in &plan.build {
        let out = std::process::Command::new(&s.program).args(&s.args).current_dir(&plan.root).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}

fn project(dir: &Path) -> Project {
    let p = create(dir, "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), SKETCH).unwrap();
    p
}

/// Asks LLDB where the lines are, which needs no permission because nothing runs.
#[test]
#[cfg(target_os = "macos")]
fn lines_of_the_users_files_are_found_and_the_simulators_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let p = project(dir.path());
    let arduino = dir.path().join("wave");
    std::fs::create_dir(&arduino).unwrap();
    std::fs::write(arduino.join("wave.ino"), "void setup() { go(1); }\nvoid go(int x) {\n  digitalWrite(2, x);\n}\nvoid loop() {}\n").unwrap();
    let arduino = Project::open(&arduino).unwrap();
    for (p, file, line, function) in [(&p, "src/main.cpp", 6, "twice(int)"), (&arduino, "wave.ino", 3, "go(int)")] {
        let Some(plan) = debugger(p) else { return };
        build(&plan);
        let path = p.root.canonicalize().unwrap().join(file);
        let out = std::process::Command::new("/usr/bin/lldb").args(["--no-lldbinit", "--batch"])
            .args(["-o", &format!("breakpoint set --file '{}' --line {line}", path.display())])
            .args(["-o", "image lookup --verbose --name delay", "-o", "image lookup --name solderHalted"]).arg(&plan.program).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(text.contains(function) && text.contains(&format!("at {name}:{line}")), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
        assert!(text.contains("`delay") && !text.contains("runtime.cpp:"), "{text}");
    }
}

struct Rig {
    session: Session,
    _sim: Simulation,
    events: Receiver<Event>,
    world: Receiver<sim::Event>,
}

impl Rig {
    fn next<T>(&self, what: &str, pick: impl Fn(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(60);
        while let Ok(e) = self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
            println!("{e:?}");
            if let Some(t) = pick(&e) {
                return t;
            }
            if let Event::Ended(why) = e {
                let said: Vec<_> = self.world.try_iter().filter(|e| matches!(e, sim::Event::Line(_) | sim::Event::Ended(_))).collect();
                panic!("ended while waiting for {what}: {why:?}, {said:?}");
            }
        }
        panic!("no {what} in a minute");
    }
    fn stop(&self) -> Snapshot {
        self.next("stop", |e| if let Event::Stopped(s) = e { Some((**s).clone()) } else { None })
    }
    fn go(&self, c: Command) -> Snapshot {
        self.session.send(c);
        self.stop()
    }
    /// The next value that the sketch prints under this name.
    fn printed(&self, name: &str) -> f64 {
        loop {
            if let sim::Event::Line(l) = self.world.recv_timeout(Duration::from_secs(30)).expect("the sketch prints")
                && let Some(f) = solder_core::telemetry::parse(&l).into_iter().find(|f| f.0 == name)
            {
                return f.1;
            }
        }
    }
}

fn at(s: &Snapshot) -> (String, u32) {
    let f = s.selected().expect("a frame");
    (f.function.split('(').next().unwrap().into(), f.line.map_or(0, |l| l + 1))
}

#[test]
fn debugs_a_simulated_sketch() {
    let dir = tempfile::tempdir().unwrap();
    let p = project(dir.path());
    if !simulated::allowed() {
        return println!("SKIPPED: macOS would ask for the password on the screen before one program may debug another. Allow it with: sudo DevToolsSecurity -enable");
    }
    let Some(plan) = debugger(&p) else { return };
    println!("{:?}", plan.adapter);
    build(&plan);
    let main = p.root.join("src/main.cpp");
    let b = |id, line: u32| Breakpoint { id, path: main.clone(), line: line - 1, rule: Default::default() };
    let ((tx, events), (tx_world, world)) = (channel(), channel());
    let (session, tether) = Session::simulated(&plan, vec![b(1, 6), b(2, 900)], vec!["counter".into(), "nothing".into()], move |e| drop(tx.send(e)));
    let sim = Simulation::debugged(plan.program.clone(), Circuit::load(&p.root, p.board).unwrap(), p.board, Some(tether), move |e| drop(tx_world.send(e)));
    let rig = Rig { session, _sim: sim, events, world };

    // Breakpoint, stack, tasks, values.
    let s = rig.stop();
    assert_eq!((s.reason.as_str(), at(&s)), ("Stopped at a breakpoint.", ("twice".into(), 6)));
    assert!(s.locals.contains(&("n".into(), "1".into())), "{:?}", s.locals);
    assert_eq!(s.frames.iter().map(|f| f.function.split('(').next().unwrap()).collect::<Vec<_>>(), ["twice", "loop"]);
    assert_eq!(s.watches[0].1.as_deref(), Ok("1"));
    assert!(s.watches[1].1.is_err());
    let tasks: Vec<&str> = s.threads.iter().map(|t| t.name.as_str()).collect();
    assert!(tasks.iter().any(|t| t.contains("loopTask")) && tasks.iter().any(|t| t.contains("blinker")) && tasks.len() == 2, "{tasks:?}");

    // Two seconds that the sketch does not notice.
    std::thread::sleep(Duration::from_secs(2));
    let s = rig.go(Command::StepOver);
    assert_eq!(at(&s), ("twice".into(), 7));
    assert!(s.locals.contains(&("result".into(), "2".into())), "{:?}", s.locals);
    let s = rig.go(Command::StepOut);
    assert_eq!((at(&s).0.as_str(), s.reason.as_str()), ("loop", "Stepped out."));
    assert!(s.locals.iter().any(|(n, v)| n == "word" && v.contains("n1")), "{:?}", s.locals);
    assert!(s.locals.iter().any(|(n, v)| n == "p" && v.contains("0.5")), "{:?}", s.locals);
    rig.session.send(Command::Breakpoints(vec![]));
    rig.session.send(Command::Continue);
    let took = rig.printed("took");
    assert!(took < 200_000., "the sketch saw {took} µs pass");

    // A breakpoint set while the program runs, and steps that stay in the sketch.
    std::thread::sleep(Duration::from_millis(300));
    rig.session.send(Command::Breakpoints(vec![b(3, 22)]));
    let s = rig.stop();
    assert_eq!(at(&s), ("loop".into(), 22));
    for line in [23, 24, 25, 16, 17, 18] {
        let s = rig.go(Command::StepOver);
        if at(&s).1 == line {
            continue;
        }
        // Whether the end of a function, or its start, is a line of its own depends on the compiler.
        assert!(at(&s).0 == "loop" && (16..=25).contains(&at(&s).1), "{:?} instead of {line}", at(&s));
    }
    rig.session.send(Command::Breakpoints(vec![]));
    rig.session.send(Command::Continue);
    std::thread::sleep(Duration::from_millis(300));
    let s = rig.go(Command::Pause);
    assert_eq!(s.reason, "Paused.");
    rig.session.send(Command::Continue);
    let count = rig.printed("p");
    assert!(rig.printed("p") > count);

    // A condition that is only true later, with a text and a stop.
    let ruled = |id, line, rule: &str| Breakpoint { rule: Rule::read(rule).unwrap(), ..b(id, line) };
    let now = |s: &Snapshot| s.locals.iter().find(|(n, _)| n == "n").and_then(|(_, v)| v.parse::<i64>().ok());
    let s = rig.go(Command::Breakpoints(vec![b(4, 6)]));
    let n = now(&s).expect("n is a number");
    rig.session.send(Command::Breakpoints(vec![ruled(5, 6, &format!("if n == {} say n is {{n}} now", n + 2)), ruled(6, 7, &format!("if n > {}", n + 3))]));
    rig.session.send(Command::Continue);
    rig.next("text", |e| matches!(e, Event::Output(o) if *o == format!("n is {} now", n + 2)).then_some(()));
    let s = rig.stop();
    assert_eq!(now(&s), Some(n + 4), "{:?}", s.locals);
    // Another value, a run to the cursor, and the parts of a structure.
    let s = rig.go(Command::Set { name: "n".into(), value: "70".into() });
    assert_eq!(now(&s), Some(70));
    rig.session.send(Command::Breakpoints(vec![]));
    let s = rig.go(Command::RunTo { path: main.clone(), line: 21 });
    assert_eq!((at(&s), s.reason.as_str()), (("loop".into(), 22), "Stopped at the cursor."));
    let s = rig.go(Command::Open(vec!["p".into()]));
    let inside: Vec<_> = s.values().into_iter().filter(|v| v.depth == 1).map(|v| (v.name.to_string(), v.value.to_string())).collect();
    assert!(s.deep.contains(&"p".to_string()) && inside.iter().any(|(_, v)| v.contains("0.5")), "{inside:?}, {:?}", s.deep);
    // The pin that the other task switches.
    rig.session.send(Command::Pins(1 << 2));
    let s = rig.go(Command::Continue);
    assert!(s.reason.starts_with("GPIO2 changed to "), "{}", s.reason);
    assert_eq!(at(&s).0, "blink");
    rig.session.send(Command::Pins(0));
    rig.session.send(Command::Continue);

    let t = Instant::now();
    rig.session.stop();
    let ended = loop {
        if let Event::Ended(why) = rig.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            break why;
        }
    };
    assert_eq!(ended, None);
    println!("ended in {:?}", t.elapsed());
}
