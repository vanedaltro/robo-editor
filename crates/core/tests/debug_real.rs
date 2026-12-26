//! Debugs a real program with the real GDB and PlatformIO, on any debug server
//! that speaks GDB's protocol, such as Espressif's QEMU:
//!
//! ```sh
//! SOLDER_DEBUG_PROJECT=/tmp/debug-me \
//! SOLDER_DEBUG_SERVER="/path/to/script" \
//! cargo test -p solder-core --test debug_real -- --ignored --nocapture
//! ```
//!
//! The project folder is filled by the test and kept, because the first build
//! takes minutes. The script gets the build folder as its argument, joins
//! bootloader.bin, partitions.bin and firmware.bin into a flash image and runs
//! `qemu-system-riscv32 -M esp32c3 -S -gdb tcp:127.0.0.1:3999` with it.
//! For the classic ESP32, set SOLDER_DEBUG_BOARD=esp32dev.

use solder_core::debug::{Breakpoint, Command, Event, Session, Snapshot, plan};
use solder_core::pins::Report;
use solder_core::project::Project;
use solder_core::toolchain;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const SKETCH: &str = "#include <Arduino.h>
int counter = 0;
const char *name = \"caf\u{e9} \\\"x\\\"\";
int twice(int n) {
  volatile int result = n * 2; // volatile: the compiler may not merge these lines
  return result;
}
void setup() {
  Serial.begin(115200);
  Serial.println(name);
}
void loop() {
  counter++;
  int doubled = twice(counter);
  Serial.println(doubled);
  delay(50);
}
";

struct Rig {
    session: Session,
    events: Receiver<Event>,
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
                panic!("ended while waiting for {what}: {why:?}");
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
    fn value(&self, expression: &str) -> Result<String, String> {
        self.session.send(Command::Evaluate(expression.into()));
        self.next("value", |e| if let Event::Value(v) = e { Some(v.1.clone()) } else { None })
    }
}

fn at(s: &Snapshot) -> (String, u32) {
    let f = s.selected().expect("a frame");
    (f.function.trim_end_matches("()").into(), f.line.map_or(0, |l| l + 1))
}

#[test]
#[ignore = "needs PlatformIO's ESP32 packages and a debug server"]
fn debugs_a_real_program() {
    let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("set {n}, see the top of this file"));
    let root = PathBuf::from(var("SOLDER_DEBUG_PROJECT"));
    let board = std::env::var("SOLDER_DEBUG_BOARD").unwrap_or("esp32-c3-devkitm-1".into());
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.cpp"), SKETCH).unwrap();
    let ini = format!(
        "[env:board]\nplatform = espressif32\nboard = {board}\nframework = arduino\n\
         debug_tool = custom\ndebug_port = 127.0.0.1:3999\ndebug_server = {}\n  $PROG_DIR\n\
         debug_load_cmds =\ndebug_init_break = thb app_main\n\
         debug_init_cmds =\n  define pio_reset_halt_target\n  end\n  define pio_reset_run_target\n  end\n  target extended-remote $DEBUG_PORT\n  $INIT_BREAK\n",
        var("SOLDER_DEBUG_SERVER"));
    std::fs::write(root.join("platformio.ini"), &ini).unwrap();

    let project = Project::open(&root).unwrap();
    let plan = plan(&project, &Report::default(), None).unwrap();
    println!("{:#?}", plan);
    let (tx, rx) = channel();
    let t = Instant::now();
    let _running = toolchain::run(plan.build.clone(), plan.root.clone(), move |e| drop(tx.send(e)));
    for e in rx {
        match e {
            toolchain::Event::Finished(r) => assert_eq!(r, Some(true)),
            toolchain::Event::Line(l) => println!("{}", l.chars().take(160).collect::<String>()),
        }
    }
    println!("built in {:?}", t.elapsed());

    let main = project.root.join("src/main.cpp");
    let b = |id, line: u32| Breakpoint { id, path: main.clone(), line: line - 1, rule: Default::default() };
    let (tx, events) = channel();
    let t = Instant::now();
    let session = Session::start(&plan.debugger, &plan.root, vec![b(1, 5), b(2, 900)], vec!["counter".into(), "nothing".into()],
        move |e| drop(tx.send(e))).unwrap();
    let rig = Rig { session, events };

    // Breakpoint, stack, values.
    assert_eq!(rig.next("breakpoint", |e| if let Event::Breakpoint { id: 1, line } = e { Some(line.clone()) } else { None }), Ok(4));
    rig.next("refusal", |e| matches!(e, Event::Breakpoint { id: 2, line: Err(why) } if why.contains("No code runs at src/main.cpp:900")).then_some(()));
    let s = rig.stop();
    println!("first stop after {:?}", t.elapsed());
    assert_eq!(s.reason, "Stopped at a breakpoint.");
    assert_eq!(at(&s), ("twice".into(), 5));
    assert!(s.locals.contains(&("n".into(), "1".into())), "{:?}", s.locals);
    assert!(s.frames.iter().any(|f| f.function.starts_with("loop")), "{:?}", s.frames);
    assert_eq!(s.watches[0].1.as_deref(), Ok("1"));
    assert!(s.watches[1].1.is_err());
    assert!(!s.threads.is_empty());

    // Steps, and what they compute.
    let s = rig.go(Command::StepOver);
    assert_eq!(at(&s), ("twice".into(), 6));
    assert!(s.locals.contains(&("result".into(), "2".into())), "{:?}", s.locals);
    let s = rig.go(Command::StepOut);
    assert_eq!((at(&s).0.as_str(), s.reason.as_str()), ("loop", "Stepped out. The function returned 2."));
    let up = rig.go(Command::StepOver);
    // Whether the call's own line is over yet depends on the chip.
    assert!(at(&up).0 == "loop" && (15..=16).contains(&at(&up).1), "{:?}", at(&up));
    assert_eq!(rig.value("counter + 2").as_deref(), Ok("3"));
    assert!(rig.value("name").unwrap().contains("café"));

    // The next turn of the loop, then the caller's values.
    let s = rig.go(Command::Continue);
    assert_eq!(s.watches[0].1.as_deref(), Ok("2"));
    let s = rig.go(Command::Select { thread: s.thread, frame: 1 });
    assert_eq!(at(&s).0, "loop");

    // Moving the breakpoint while the program runs, without a visible stop.
    rig.session.send(Command::Breakpoints(vec![]));
    rig.session.send(Command::Continue);
    rig.next("running", |e| (*e == Event::Running).then_some(()));
    std::thread::sleep(Duration::from_millis(500));
    rig.session.send(Command::Breakpoints(vec![b(3, 13)]));
    let s = rig.stop();
    assert_eq!((at(&s), s.reason.as_str()), (("loop".into(), 13), "Stopped at a breakpoint."));
    let s = rig.go(Command::StepOver);
    assert_eq!(at(&s), ("loop".into(), 14));
    let s = rig.go(Command::StepInto);
    assert_eq!(at(&s).0, "twice");

    // Pause wherever it is.
    rig.session.send(Command::Breakpoints(vec![]));
    rig.session.send(Command::Continue);
    rig.next("running", |e| (*e == Event::Running).then_some(()));
    std::thread::sleep(Duration::from_millis(300));
    let s = rig.go(Command::Pause);
    assert_eq!(s.reason, "Paused.");
    rig.session.send(Command::Continue);
    rig.next("running", |e| (*e == Event::Running).then_some(()));

    // The end, while it runs.
    let t = Instant::now();
    rig.session.stop();
    let ended = loop {
        if let Event::Ended(why) = rig.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            break why;
        }
    };
    println!("ended in {:?}", t.elapsed());
    assert_eq!(ended, None);
    assert!(std::net::TcpStream::connect("127.0.0.1:3999").is_err(), "the debug server is still there");
    assert_eq!(std::fs::read_to_string(root.join("platformio.ini")).unwrap(), ini);
}
