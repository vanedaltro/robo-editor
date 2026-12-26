//! The session and the simulation against a stand-in for the debugger, which stops the
//! program with signals. That works without the permission a debugger needs, and stops all
//! threads just the same. `tests/debug_simulated.rs` does it with the debugger of this computer.

use super::super::Session;
use super::*;
use crate::board::by_id;
use crate::circuit::Circuit;
use crate::project::{Template, create};
use crate::sim::tests::TURN;
use crate::sim::{self, Simulation};
use crate::toolchain::Step;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc::channel;

/// The stand-in, in a process of its own. It takes its stops from `stops.json`, one for each
/// time the program goes on, and notes what it is asked in `asked`.
#[test]
#[ignore = "started by the other tests"]
fn stand_in() {
    if std::env::var_os("SOLDER_TEST_ADAPTER").is_none() {
        return;
    }
    let say = |m: Json| super::send(&mut std::io::stdout().lock(), &m).unwrap();
    let mut input = BufReader::new(std::io::stdin());
    let mut stops: VecDeque<Json> = std::fs::read_to_string("stops.json").ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let (mut pid, mut now) = (0, Json::Null);
    let mut asked = std::fs::OpenOptions::new().append(true).create(true).open("asked").unwrap();
    let signal = |pid: i32, s| unsafe { libc::kill(pid, s) };
    while let Some(m) = receive(&mut input) {
        let (command, args) = (text(&m, "command").to_string(), &m["arguments"]);
        writeln!(asked, "{command} {args}").unwrap();
        let mut events = Vec::new();
        let mut answer = Ok(json!({}));
        match &*command {
            "attach" if std::path::Path::new("refuse").exists() => answer = Err("Not allowed to attach to process."),
            // As while macOS asks for the password.
            "attach" if std::path::Path::new("wait").exists() => continue,
            "attach" => {
                pid = args["pid"].as_i64().unwrap() as i32;
                signal(pid, libc::SIGSTOP);
                events.push(json!({"event": "initialized"}));
            }
            "configurationDone" => events.push(json!({"event": "stopped", "body": {"threadId": 1, "allThreadsStopped": true}})),
            "setBreakpoints" => {
                let found = list(args, "breakpoints").iter().map(|b| json!({"id": b["line"], "line": b["line"], "verified": b["line"] != 900}));
                answer = Ok(json!({"breakpoints": found.collect::<Vec<_>>()}));
            }
            "continue" | "next" | "stepIn" | "stepOut" => {
                signal(pid, libc::SIGCONT);
                if let Some(stop) = stops.pop_front() {
                    std::thread::sleep(Duration::from_millis(stop["after"].as_u64().unwrap_or(1)));
                    if stop["ends"] == true {
                        signal(pid, libc::SIGKILL);
                        events.push(json!({"event": "exited", "body": {"exitCode": 9}}));
                        events.push(json!({"event": "terminated"}));
                    } else {
                        signal(pid, libc::SIGSTOP);
                        let all = list(&stop, "before").iter().chain([&stop]).chain(list(&stop, "after it"));
                        events.extend(all.map(|s| json!({"event": "stopped", "body": s})));
                    }
                    now = stop;
                }
            }
            "pause" => {
                signal(pid, libc::SIGSTOP);
                events.push(json!({"event": "stopped", "body": {"reason": "exception", "description": "signal SIGSTOP", "threadId": 1}}));
            }
            "threads" => answer = Ok(json!({"threads": [{"id": 1, "name": "loopTask"}, {"id": 2, "name": "blinker"}, {"id": 3, "name": "solder-runtime"}]})),
            "stackTrace" => {
                let frames = if args["threadId"] == 1 { list(&now, "stack").iter().enumerate().map(|(ix, f)| {
                    let here = std::env::current_dir().unwrap();
                    let path = f[1].as_str().map(|p| if p.starts_with('/') { p.into() } else { here.join(p) });
                    json!({"id": 100 + ix, "name": f[0], "line": f[2], "source": path.map(|p| json!({"path": p}))})
                }).collect() } else { Vec::new() };
                answer = Ok(json!({"stackFrames": frames}));
            }
            "scopes" => answer = Ok(json!({"scopes": [{"name": "Locals", "variablesReference": 7}, {"name": "Registers", "variablesReference": 8}]})),
            "variables" if args["variablesReference"] == 7 => answer = Ok(json!({"variables": [
                {"name": "n", "value": "2", "variablesReference": 0}, {"name": "at", "value": "Point @ 0x16f", "variablesReference": 9}]})),
            "variables" => answer = Ok(json!({"variables": [{"name": "x", "value": "1"}, {"name": "y", "value": "2"}]})),
            "evaluate" if text(args, "expression") == HALTED => if std::path::Path::new("mark").exists() {
                // Not emptied first, because the sketch has it in its memory.
                let mut halted = std::fs::OpenOptions::new().write(true).open("halted").unwrap();
                std::io::Write::write_all(&mut halted, &1i32.to_ne_bytes()).unwrap();
            },
            "evaluate" if text(args, "expression") == "bad" => answer = Err("Ran expression as 'C++14'.\nerror: <user expression 1>:1:1: use of undeclared identifier 'bad'\n    1 | bad\n"),
            "evaluate" if text(args, "expression") == "at" => answer = Ok(json!({"result": "Point @ 0x16f", "variablesReference": 9})),
            "evaluate" => answer = Ok(json!({"result": "7"})),
            "disconnect" => drop(signal(pid, libc::SIGKILL)),
            _ => {}
        }
        // Junk between messages, as a library may print it, is no reason to give up.
        println!("something else");
        say(match answer {
            Ok(body) => json!({"type": "response", "request_seq": m["seq"], "command": command, "success": true, "body": body}),
            Err(why) => json!({"type": "response", "request_seq": m["seq"], "command": command, "success": false, "message": why}),
        });
        for mut e in events {
            e["type"] = "event".into();
            say(e);
        }
        if command == "disconnect" {
            return;
        }
    }
}

struct Rig {
    dir: tempfile::TempDir,
    root: PathBuf,
    session: Option<Session>,
    sim: Option<Simulation>,
    events: Receiver<Event>,
    world: Receiver<sim::Event>,
    _turn: Option<std::sync::MutexGuard<'static, ()>>,
}

/// A program that only asks for one step of the circuit.
const IDLE: &str = "#!/bin/sh\nprintf '\\001' >&2\ncat > /dev/null\n";

impl Rig {
    /// With a script in place of the sketch, and these stops.
    fn script(stops: Json, breakpoints: &[(u64, &str, u32)]) -> Self {
        Self::script_with(stops, breakpoints, |_| {})
    }
    /// With breakpoints in the main file that have rules.
    fn ruled(stops: Json, breakpoints: &[(u64, u32, Rule)]) -> Self {
        let rig = Self::script(stops, &[]);
        rig.send(Command::Breakpoints(breakpoints.iter().map(|(id, line, rule)| Breakpoint { id: *id, path: rig.root.join(MAIN), line: *line, rule: rule.clone() }).collect()));
        rig
    }
    fn script_with(stops: Json, breakpoints: &[(u64, &str, u32)], change: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("program");
        std::fs::write(&program, IDLE).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("stops.json"), stops.to_string()).unwrap();
        change(dir.path());
        let board = by_id("esp32-devkit-v1").unwrap();
        let root = dir.path().to_path_buf();
        Self::start(dir, root, program, Circuit::new(board), breakpoints, None)
    }

    /// With a real sketch, on the circuit of a template.
    fn sketch(template: Template, source: &str, mark: bool) -> Self {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "sketch", template, by_id("esp32-devkit-v1").unwrap()).unwrap();
        // The template knows the pins of its circuit.
        let main = p.root.join("src/main.cpp");
        let template = std::fs::read_to_string(&main).unwrap();
        let pins: String = template.lines().filter(|l| l.starts_with("const int ")).map(|l| format!("{l}\n")).collect();
        std::fs::write(main, format!("#include <Arduino.h>\n{pins}{source}")).unwrap();
        let plan = sim::plan(&p).unwrap_or_else(|_| panic!("no compiler"));
        // A debugger writes to the memory of the stopped program. The stand-in cannot, so the
        // sketch has this number in a file that both share. A signal would come too late: it
        // is handled after the program goes on, when another thread may have seen the clock.
        let halted = p.root.join("halted");
        std::fs::write(&halted, 0i32.to_ne_bytes()).unwrap();
        let runtime = p.root.join(".solder/sim/runtime.cpp");
        let (code, own) = (std::fs::read_to_string(&runtime).unwrap(), "std::atomic<int> solderHalted{0};\n");
        assert!(code.contains(own));
        let shared = format!("}}\n#include <fcntl.h>\n#include <sys/mman.h>\nstatic std::atomic<int> &solderHalted =\n  *(std::atomic<int> *)mmap(nullptr, 4, PROT_READ | PROT_WRITE, MAP_SHARED, open({halted:?}, O_RDWR), 0);\nextern \"C\" {{\n");
        std::fs::write(&runtime, code.replace(own, &shared)).unwrap();
        for s in &plan.steps {
            let out = std::process::Command::new(&s.program).args(&s.args).current_dir(&plan.dir).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        if mark {
            std::fs::write(p.root.join("mark"), "").unwrap();
        }
        let circuit = Circuit::load(&p.root, p.board).unwrap();
        Self::start(dir, p.root, plan.program, circuit, &[(1, "src/main.cpp", 0)], Some(turn))
    }

    fn start(dir: tempfile::TempDir, root: PathBuf, program: PathBuf, circuit: Circuit, breakpoints: &[(u64, &str, u32)], turn: Option<std::sync::MutexGuard<'static, ()>>) -> Self {
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let args = ["SOLDER_TEST_ADAPTER=1", &exe, "--ignored", "--exact", "debug::dap::tests::stand_in", "--nocapture"].map(String::from).into();
        let plan = Plan {
            build: Vec::new(), program: program.clone(), adapter: Step { program: "/usr/bin/env".into(), args },
            dialect: Dialect::Lldb, root: root.clone(), notes: Vec::new(),
        };
        let breakpoints = breakpoints.iter().map(|(id, file, line)| Breakpoint { id: *id, path: root.join(file), line: *line, rule: Default::default() }).collect();
        let ((tx, events), (tx_world, world)) = (channel(), channel());
        let (session, tether) = Session::simulated(&plan, breakpoints, vec!["counter".into(), "bad".into()], move |e| drop(tx.send(e)));
        let sim = Simulation::debugged(program, circuit, by_id("esp32-devkit-v1").unwrap(), Some(tether), move |e| drop(tx_world.send(e)));
        Self { dir, root, session: Some(session), sim: Some(sim), events, world, _turn: turn }
    }

    fn send(&self, c: Command) {
        self.session.as_ref().unwrap().send(c);
    }
    fn next<T>(&self, pick: impl Fn(&Event) -> Option<T>) -> T {
        let mut seen = Vec::new();
        loop {
            match self.events.recv_timeout(Duration::from_secs(20)) {
                Ok(e) => match pick(&e) {
                    Some(t) => return t,
                    None => seen.push(e),
                },
                Err(_) => panic!("not among {seen:#?}\nasked: {}", self.asked()),
            }
        }
    }
    fn stop(&self) -> Snapshot {
        self.next(|e| if let Event::Stopped(s) = e { Some((**s).clone()) } else { None })
    }
    fn go(&self, c: Command) -> Snapshot {
        self.send(c);
        self.stop()
    }
    fn ended(&self) -> Option<String> {
        self.next(|e| if let Event::Ended(s) = e { Some(s.clone()) } else { None })
    }
    fn asked(&self) -> String {
        std::fs::read_to_string(self.root.join("asked")).unwrap_or_default()
    }
    /// How often each of these was asked for.
    fn moves(&self) -> Vec<String> {
        let moves = ["continue", "next", "stepIn", "stepOut"];
        self.asked().lines().filter_map(|l| l.split(' ').next()).filter(|c| moves.contains(c)).map(Into::into).collect()
    }
    /// The next line of the sketch that has these fields.
    fn line(&self) -> Vec<(String, f64)> {
        loop {
            if let sim::Event::Line(l) = self.world.recv_timeout(Duration::from_secs(20)).expect("the sketch prints") && l.starts_with("t:") && l.ends_with(";0") {
                return crate::telemetry::parse(l.trim_end_matches(";0"));
            }
        }
    }
}

const MAIN: &str = "src/main.cpp";

fn at(s: &Snapshot) -> (String, Option<u32>) {
    let f = s.selected().expect("a frame");
    (f.function.clone(), f.line.map(|l| l + 1))
}

#[test]
fn a_stop_shows_the_users_functions_tasks_and_values() {
    let stack = json!([["std::sleep", null, 0], ["delay(unsigned long)", ".solder/sim/runtime.cpp", 800], ["twice(int)", MAIN, 5], ["loop()", MAIN, 13], ["main", null, 0]]);
    let rig = Rig::script(json!([{"reason": "breakpoint", "threadId": 1, "stack": stack, "hitBreakpointIds": [13]}]), &[(7, MAIN, 12), (8, MAIN, 899)]);
    assert_eq!(rig.next(|e| if let Event::Breakpoint { id, line } = e { Some((*id, line.clone())) } else { None }), (7, Ok(12)));
    let why = rig.next(|e| if let Event::Breakpoint { id: 8, line } = e { Some(line.clone()) } else { None });
    assert!(why.unwrap_err().starts_with("No code runs at src/main.cpp:900."));
    let s = rig.stop();
    assert_eq!((s.reason.as_str(), at(&s)), ("Stopped at a breakpoint.", ("twice(int)".into(), Some(5))));
    // The simulator's own functions are gone, except the one that the sketch called.
    assert_eq!(s.frames.iter().map(|f| f.function.as_str()).collect::<Vec<_>>(), ["delay(unsigned long)", "twice(int)", "loop()"]);
    assert_eq!(s.threads.iter().map(|t| (t.name.as_str(), t.function.as_str())).collect::<Vec<_>>(), [("loopTask", "twice(int)"), ("blinker", "")]);
    assert_eq!(s.locals, [("n".into(), "2".into()), ("at".into(), "{x: 1, y: 2}".into())]);
    assert_eq!(s.watches, [("counter".into(), Ok("7".into())), ("bad".into(), Err("use of undeclared identifier 'bad'".into()))]);
    assert_eq!(at(&rig.go(Command::Select { thread: 1, frame: 3 })).0, "loop()");
    rig.send(Command::StepOut);
    assert!(rig.next(|e| if let Event::Error(e) = e { Some(e.clone()) } else { None }).starts_with("This is the outermost function"));
}

#[test]
fn steps_stay_in_the_users_code() {
    let step = |stack: Json| json!({"reason": "step", "threadId": 1, "stack": stack});
    let inside = json!([["String::String", ".solder/sim/Arduino.h", 120], ["loop()", MAIN, 13], ["main", null, 0]]);
    let line = |n| json!([["loop()", MAIN, n], ["main", null, 0]]);
    let rig = Rig::script(json!([
        {"reason": "breakpoint", "threadId": 1, "stack": line(13), "hitBreakpointIds": [13]},
        // Into a constructor of the simulator's, out again, and into the user's function.
        step(inside), step(line(13)), step(json!([["twice(int)", MAIN, 5], ["loop()", MAIN, 13]])),
        // Out of it.
        step(line(13)),
        // Over the last line, which ends in the simulator, so on to the next loop().
        step(json!([["main", null, 0]])), {"reason": "breakpoint", "threadId": 1, "stack": [["Motor::loop()", MAIN, 30], ["loop()", MAIN, 14]]},
        {"reason": "breakpoint", "threadId": 1, "stack": line(12)},
        // Paused in delay(), then over the line.
        {"reason": "breakpoint", "threadId": 1, "stack": [["nanosleep", null, 0], ["delay", null, 0], ["loop()", MAIN, 13]]},
        step(json!([["delay", null, 0], ["loop()", MAIN, 13]])), step(line(13)), step(line(14)),
    ]), &[(1, MAIN, 12)]);
    rig.stop();
    let s = rig.go(Command::StepInto);
    assert_eq!((at(&s), s.reason.as_str()), (("twice(int)".into(), Some(5)), "Stepped."));
    assert_eq!(rig.moves(), ["continue", "stepIn", "stepOut", "stepIn"]);
    let s = rig.go(Command::StepOut);
    assert_eq!((at(&s), s.reason.as_str()), (("loop()".into(), Some(13)), "Stepped out."));
    let s = rig.go(Command::StepOver);
    assert_eq!((at(&s), s.reason.as_str()), (("loop()".into(), Some(12)), "Stepped."));
    assert!(rig.asked().contains(r#"setFunctionBreakpoints {"breakpoints":[{"name":"loop"}]}"#));
    assert!(rig.asked().trim_end().contains(r#"setFunctionBreakpoints {"breakpoints":[]}"#));
    rig.go(Command::Continue);
    let before = rig.moves().len();
    assert_eq!(at(&rig.go(Command::StepOver)), ("loop()".into(), Some(14)));
    assert_eq!(rig.moves()[before..], ["stepOut", "stepOut", "next"]);
}

#[test]
fn a_start_without_breakpoints_stops_in_setup_and_breakpoints_can_change_while_running() {
    let rig = Rig::script(json!([{"reason": "function breakpoint", "threadId": 1, "stack": [["setup()", MAIN, 3], ["main", null, 0]]}]), &[]);
    let s = rig.stop();
    assert_eq!((at(&s), s.reason.as_str()), (("setup()".into(), Some(3)), "Stopped at the start."));
    rig.send(Command::Continue);
    rig.next(|e| (*e == Event::Running).then_some(()));
    let b = |id, line| Breakpoint { id, path: rig.root.join(MAIN), line, rule: Rule::default() };
    rig.send(Command::Breakpoints(vec![b(1, 4), b(2, 899)]));
    assert_eq!(rig.next(|e| if let Event::Breakpoint { id: 1, line } = e { Some(line.clone()) } else { None }), Ok(4));
    rig.next(|e| matches!(e, Event::Breakpoint { id: 2, line: Err(_) }).then_some(()));
    // Edits have moved the first one, but not in the program.
    rig.send(Command::Breakpoints(vec![b(1, 8)]));
    let s = rig.go(Command::Pause);
    assert_eq!(s.reason, "Paused.");
    let last = rig.asked().lines().rfind(|l| l.starts_with("setBreakpoints")).unwrap().to_string();
    assert!(last.contains(r#"[{"line":5}]"#), "{last}");
    rig.send(Command::Breakpoints(vec![]));
    rig.go(Command::Watch(vec![]));
    assert!(rig.asked().lines().rfind(|l| l.starts_with("setBreakpoints")).unwrap().contains(r#""breakpoints":[]"#));
}

#[test]
fn a_crash_shows_the_line_and_going_on_ends_the_simulation() {
    let crash = json!({"reason": "exception", "description": "EXC_BAD_ACCESS (code=1, address=0x0)", "threadId": 1, "stack": [["loop()", MAIN, 9]]});
    let rig = Rig::script(json!([crash]), &[(1, MAIN, 12)]);
    let s = rig.stop();
    assert!(s.reason.starts_with("The program crashed: it used a bad pointer") && at(&s).1 == Some(9), "{}", s.reason);
    rig.send(Command::Continue);
    assert_eq!(rig.ended(), None);
    let why = loop {
        if let sim::Event::Ended(why) = rig.world.recv_timeout(Duration::from_secs(10)).unwrap() {
            break why;
        }
    };
    assert!(why.starts_with("The sketch crashed: it used a bad pointer"), "{why}");
}

/// As LLDB 18 does on Linux.
#[test]
fn other_threads_at_the_same_stop_do_not_hide_it_unless_they_crashed() {
    let trap = json!({"reason": "exception", "description": "signal SIGTRAP", "threadId": 2, "preserveFocusHint": true});
    let fault = json!({"reason": "exception", "description": "signal SIGSEGV: address not mapped", "threadId": 2, "preserveFocusHint": true});
    let line = |n| json!([["loop()", MAIN, n], ["main", null, 0]]);
    let rig = Rig::script(json!([
        {"reason": "breakpoint", "threadId": 1, "stack": line(13), "hitBreakpointIds": [13], "after it": [trap]},
        {"reason": "step", "threadId": 1, "stack": line(14), "before": [trap], "after it": [trap]},
        // Through the simulator's code, so that Solder goes on by itself after the first.
        {"reason": "step", "threadId": 1, "stack": [["delay", null, 0], ["loop()", MAIN, 14]], "after it": [trap]},
        {"reason": "step", "threadId": 1, "stack": line(15), "after it": [trap]},
        {"reason": "step", "threadId": 1, "stack": line(16), "before": [fault]},
    ]), &[(1, MAIN, 12)]);
    let s = rig.stop();
    assert_eq!((s.reason.as_str(), at(&s).1), ("Stopped at a breakpoint.", Some(13)));
    for n in [14, 15] {
        let s = rig.go(Command::StepOver);
        assert_eq!((s.reason.as_str(), at(&s).1), ("Stepped.", Some(n)));
    }
    let s = rig.go(Command::StepOver);
    assert!(s.reason.starts_with("The program crashed: it used a bad pointer"), "{s:?}");
}

/// Both ways round, with a program that stands still. That one cannot be killed as long as
/// a real debugger holds it, so the debugger always goes first.
#[test]
fn the_simulation_and_the_session_end_together() {
    let stop = || json!([{"reason": "breakpoint", "threadId": 1, "stack": [["loop()", MAIN, 9]]}]);
    let mut rig = Rig::script(stop(), &[(1, MAIN, 8)]);
    rig.stop();
    drop(rig.sim.take());
    assert_eq!(rig.ended(), None);
    assert!(rig.asked().contains(r#"disconnect {"terminateDebuggee":true}"#));

    let rig = Rig::script(stop(), &[(1, MAIN, 8)]);
    rig.stop();
    rig.session.as_ref().unwrap().stop();
    assert_eq!(rig.ended(), None);
    let end = Instant::now() + Duration::from_secs(10);
    while !matches!(rig.world.recv_timeout(Duration::from_millis(100)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) {
        assert!(Instant::now() < end, "the simulation goes on");
    }
}

#[test]
fn a_refusal_says_what_to_do() {
    let rig = Rig::script_with(json!([]), &[], |dir| std::fs::write(dir.join("refuse"), "").unwrap());
    let why = rig.ended().unwrap();
    assert!(why.starts_with("Not allowed to attach to process. ") && why.contains("DevToolsSecurity"), "{why}");
    let _ = &rig.dir;
}

#[test]
fn stopping_works_while_the_system_asks_for_a_password() {
    let rig = Rig::script_with(json!([]), &[], |dir| std::fs::write(dir.join("wait"), "").unwrap());
    let end = Instant::now() + Duration::from_secs(20);
    while !rig.asked().contains("attach ") {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
    let t = Instant::now();
    rig.session.as_ref().unwrap().stop();
    assert_eq!(rig.ended(), None);
    // Well before an answer would be given up on.
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
}

#[test]
fn a_simulated_board_that_restarts_is_debugged_again() {
    let rig = Rig::sketch(Template::Blink, "void setup() { Serial.begin(115200); Serial.println(\"begins\"); delay(200); ESP.restart(); }\nvoid loop() {}\n", true);
    for _ in 0..3 {
        while !matches!(rig.world.recv_timeout(Duration::from_secs(20)).unwrap(), sim::Event::Line(l) if l == "begins") {}
    }
    assert!(rig.asked().matches("attach ").count() >= 3);
    rig.session.as_ref().unwrap().stop();
    assert_eq!(rig.ended(), None);
}

/// A motor at a steady power, and the pulses of its encoder.
const STEADY: &str = r#"
volatile long turns = 0;
void IRAM_ATTR count() { turns = turns + 1; }
void setup() {
  Serial.begin(115200);
  pinMode(MOTOR_IN1, OUTPUT); pinMode(MOTOR_IN2, OUTPUT);
  pinMode(ENCODER_A, INPUT_PULLUP); pinMode(ENCODER_B, INPUT_PULLUP);
  digitalWrite(MOTOR_IN1, HIGH); digitalWrite(MOTOR_IN2, LOW);
  analogWrite(MOTOR_PWM, 180);
  attachInterrupt(digitalPinToInterrupt(ENCODER_A), count, RISING);
}
void loop() {
  Serial.printf("t:%lu,n:%ld;0\n", micros(), turns);
  delay(2);
}
"#;

/// The promise of it all: after a stop everything goes on as if no time had passed.
#[test]
fn nothing_moves_while_the_program_stands_still() {
    // Without the mark, the sketch does not know how long it stood still. Then only what the
    // circuit has granted protects it, which is less exact.
    for (mark, most) in [(true, 3.6), (false, 22.6)] {
        let rig = Rig::sketch(Template::MotorPid, STEADY, mark);
        let get = |l: &[(String, f64)], name: &str| l.iter().find(|f| f.0 == name).unwrap().1;
        let motor = rpm_of(&rig);
        while get(&rig.line(), "t") < 1.5e6 {}
        let (mut jumps, mut speeds, mut usual) = (Vec::new(), Vec::new(), Vec::new());
        for stop in [2000, 300, 300, 300, 300] {
            // The speed of the last moments, from the pulses.
            let first = rig.line();
            let mut last = first.clone();
            while get(&last, "t") < get(&first, "t") + 3e5 {
                let line = rig.line();
                usual.push((get(&line, "t") - get(&last, "t")) / 1000.);
                last = line;
            }
            rig.go(Command::Pause);
            // What was still on its way, which takes longer on a busy computer.
            let mut frames = Vec::new();
            while let Ok(e) = rig.world.recv_timeout(Duration::from_millis(400)) {
                match e {
                    sim::Event::Line(l) if l.ends_with(";0") => last = crate::telemetry::parse(l.trim_end_matches(";0")),
                    sim::Event::Frame(f) => frames.push(f.parts[&motor].rpm),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(stop));
            assert_eq!(rig.world.try_iter().count(), 0, "something went on");
            rig.send(Command::Continue);
            let next = rig.line();
            jumps.push((get(&next, "t") - get(&last, "t")) / 1000.);
            let speed = |a: &[(String, f64)], b: &[(String, f64)]| (get(b, "n") - get(a, "n")) / (get(b, "t") - get(a, "t")) * 1e6;
            let mut later = next.clone();
            while get(&later, "t") < get(&next, "t") + 3e5 {
                later = rig.line();
            }
            speeds.push((speed(&first, &last), speed(&last, &later)));
            let after = loop {
                if let sim::Event::Frame(f) = rig.world.recv_timeout(Duration::from_secs(5)).unwrap() {
                    break f.parts[&motor].rpm;
                }
            };
            let before = frames.last().copied().unwrap_or(after);
            assert!(before > 50. && (after - before).abs() < before * 0.02, "from {before} to {after} rpm");
        }
        // From one line to the next without a stop, which is not the same on every computer.
        usual.sort_by(f64::total_cmp);
        let usual = usual[usual.len() / 2];
        println!("marked {mark}: {usual:.1} ms from line to line, jumps of {jumps:.1?} ms, pulses a second before and after {speeds:.0?}");
        assert!(jumps.iter().all(|j| *j < 100.), "{jumps:?} ms");
        jumps.sort_by(f64::total_cmp);
        assert!(jumps[2] < usual + most, "{jumps:?} ms, and usually {usual}");
        for (before, after) in speeds {
            assert!(before > 100. && (after - before).abs() < before * 0.1, "{before} pulses a second, then {after}");
        }
    }
}

fn rpm_of(rig: &Rig) -> u32 {
    let circuit = Circuit::load(&rig.root, by_id("esp32-devkit-v1").unwrap()).unwrap();
    circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::EncoderMotor).unwrap().id
}

fn output(rig: &Rig) -> String {
    rig.next(|e| if let Event::Output(o) = e { Some(o.clone()) } else { None })
}

#[test]
fn a_breakpoint_can_write_and_go_on() {
    let line = |n| json!([["loop()", MAIN, n], ["main", null, 0]]);
    let hit = |n: u32, ids: Json| json!({"reason": "breakpoint", "threadId": 1, "stack": line(n), "hitBreakpointIds": ids});
    let rule = Rule { when: "n > 1".into(), from: 3, say: "n is {n}, {bad}".into() };
    let rig = Rig::ruled(json!([hit(13, json!([13])), hit(14, json!([14]))]), &[(7, 12, rule), (8, 13, Rule::default())]);
    assert_eq!(output(&rig), "n is 7, {bad: use of undeclared identifier 'bad'}");
    let s = rig.stop();
    assert_eq!((s.reason.as_str(), at(&s).1), ("Stopped at a breakpoint.", Some(14)));
    let asked = rig.asked();
    assert!(asked.contains("n > 1") && asked.contains("hitCondition"), "{asked}");
}

#[test]
fn values_open_and_change_and_the_cursor_is_a_place_to_stop() {
    let line = |n| json!([["loop()", MAIN, n], ["main", null, 0]]);
    let rig = Rig::script(json!([
        {"reason": "breakpoint", "threadId": 1, "stack": line(13), "hitBreakpointIds": [13]},
        {"reason": "breakpoint", "threadId": 1, "stack": line(20), "hitBreakpointIds": [20]},
    ]), &[(7, MAIN, 12)]);
    let s = rig.stop();
    assert_eq!(s.deep, ["at"]);
    let s = rig.go(Command::Open(vec!["at".into()]));
    let shown: Vec<_> = s.values().iter().map(|v| (v.depth, v.name.to_string(), v.path.to_string(), v.open)).collect();
    assert_eq!(shown, [(0, "n".into(), "n".into(), false), (0, "at".into(), "at".into(), true), (1, "x".into(), "(at).x".into(), false), (1, "y".into(), "(at).y".into(), false)]);
    rig.go(Command::Set { name: "n".into(), value: "5".into() });
    assert!(rig.asked().contains("n = 5"));
    let s = rig.go(Command::RunTo { path: rig.root.join(MAIN), line: 19 });
    assert_eq!((s.reason.as_str(), at(&s).1), ("Stopped at the cursor.", Some(20)));
    // It is gone again, and the user's own is still there.
    let last = rig.asked().lines().filter(|l| l.starts_with("setBreakpoints")).last().unwrap().to_string();
    assert!(last.contains("13") && !last.contains("20"), "{last}");
    rig.send(Command::RunTo { path: rig.root.join(MAIN), line: 899 });
    assert!(rig.next(|e| if let Event::Error(e) = e { Some(e.clone()) } else { None }).starts_with("No code runs at src/main.cpp:900."));
}

#[test]
fn a_pin_can_stop_the_program() {
    let stack = json!([[CHANGED, null, 0], ["digitalWrite(int, int)", null, 0], ["loop()", MAIN, 13], ["main", null, 0]]);
    let start = json!([["loop()", MAIN, 12], ["main", null, 0]]);
    let rig = Rig::script(json!([
        {"reason": "breakpoint", "threadId": 1, "stack": start, "hitBreakpointIds": [12]},
        {"reason": "function breakpoint", "threadId": 1, "stack": stack, "hitBreakpointIds": [77]},
    ]), &[(7, MAIN, 11)]);
    rig.stop();
    rig.send(Command::Pins(1 << 4));
    let s = rig.go(Command::Continue);
    assert_eq!((s.reason.as_str(), at(&s)), ("GPIO7 changed to 7.", ("loop()".into(), Some(13))));
    let asked = rig.asked();
    assert!(asked.contains(CHANGED) && asked.contains("solderWatched = 16ull"), "{asked}");
}
