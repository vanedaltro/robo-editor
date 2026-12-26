//! The session against a script that answers like GDB behind PlatformIO.
//! `tests/debug_real.rs` does the same with the real programs.

use super::*;
use std::sync::mpsc::Receiver;

const FAKE: &str = r#"
sleep 300 &
echo $! > server.pid
echo '~"Compiling .pio/build/main.o\n"'
echo 'Open On-Chip Debugger' >&2
echo '*stopped,frame={func="??"},thread-id="1",stopped-threads="all"'
echo '~"PlatformIO: Initialization completed\n"'
stop() {
  echo "*stopped,$1,frame={func=\"twice\",line=\"5\"},thread-id=\"2\",stopped-threads=\"all\""
}
while read -r line; do
  echo "$line" >> commands
  t=${line%%-*}
  case "$line" in
    *-break-list) echo "$t^done,BreakpointTable={nr_rows=\"1\",body=[bkpt={number=\"1\",type=\"hw breakpoint\",disp=\"del\",func=\"app_main\"}]}" ;;
    *-break-insert*lost.cpp*) echo "$t^error,msg=\"No source file named lost.cpp.\"" ;;
    *-break-insert*--line*) echo "$t^done,bkpt={number=\"2\",disp=\"keep\",func=\"loop\",line=\"13\"}" ;;
    *-exec-continue*)
      echo "$t^running"; echo '*running,thread-id="all"'
      # The second time it keeps running.
      [ -e ran ] || stop 'reason="breakpoint-hit",disp="keep",bkptno="2"'
      touch ran ;;
    *-exec-interrupt*) echo "$t^done"; stop 'reason="signal-received",signal-name="SIGINT"' ;;
    *-exec-next*) echo "$t^error,msg=\"Cannot insert hardware breakpoint 3. Could not insert hardware breakpoints:\"" ;;
    *-exec-finish*) echo "$t^running"; echo '*running,thread-id="all"'; stop 'reason="function-finished",return-value="4"' ;;
    *-thread-info) echo "$t^done,threads=[{id=\"1\",target-id=\"Thread 1\",details=\"Name: IDLE, State: Ready\"},{id=\"2\",target-id=\"Thread 2\",details=\"Name: loopTask, State: Running @CPU0\",frame={func=\"twice\"}}],current-thread-id=\"2\"" ;;
    *-stack-list-frames*) echo "$t^done,stack=[frame={level=\"0\",func=\"delay\",fullname=\"/sdk/hal.c\",line=\"9\"},frame={level=\"1\",func=\"twice\",fullname=\"$PWD/src/main.cpp\",line=\"5\"},frame={level=\"2\",func=\"loop\",fullname=\"$PWD/src/main.cpp\",line=\"13\"}]" ;;
    *-stack-list-variables*) echo "$t^done,variables=[{name=\"result\",value=\"4\"},{name=\"n\",arg=\"1\",value=\"2\"}]" ;;
    *-data-evaluate*bad*) echo "$t^error,msg=\"No symbol \\\"bad\\\" in current context.\"" ;;
    *-data-evaluate*) echo "$t^done,value=\"7\"" ;;
    *-gdb-exit*) echo "$t^exit"; exit 0 ;;
    *) echo "$t^done" ;;
  esac
done
"#;

struct Rig {
    dir: tempfile::TempDir,
    session: Option<Session>,
    events: Receiver<Event>,
}

impl Rig {
    fn start(script: &str, breakpoints: &[(u64, &str, u32)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let breakpoints = breakpoints.iter().map(|(id, file, line)| Breakpoint { id: *id, path: root.join(file), line: *line, rule: Default::default() }).collect();
        let (tx, events) = channel();
        let step = Step { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()] };
        let session = Session::start(&step, &root, breakpoints, vec!["counter".into(), "bad".into()], move |e| drop(tx.send(e))).unwrap();
        Self { dir, session: Some(session), events }
    }
    fn send(&self, c: Command) {
        self.session.as_ref().unwrap().send(c);
    }
    /// The next event that `pick` accepts.
    fn next<T>(&self, pick: impl Fn(&Event) -> Option<T>) -> T {
        let mut seen = Vec::new();
        loop {
            match self.events.recv_timeout(Duration::from_secs(10)) {
                Ok(e) => match pick(&e) {
                    Some(t) => return t,
                    None => seen.push(e),
                },
                Err(_) => panic!("not among {seen:#?}"),
            }
        }
    }
    fn stop(&self) -> Snapshot {
        self.next(|e| if let Event::Stopped(s) = e { Some((**s).clone()) } else { None })
    }
    fn error(&self) -> String {
        self.next(|e| if let Event::Error(s) = e { Some(s.clone()) } else { None })
    }
    fn ended(&self) -> Option<String> {
        self.next(|e| if let Event::Ended(s) = e { Some(s.clone()) } else { None })
    }
    fn commands(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("commands")).unwrap_or_default()
    }
    /// The debug server that the script left in the background.
    fn server_runs(&self) -> bool {
        let pid = std::fs::read_to_string(self.dir.path().join("server.pid")).unwrap();
        // Signal 0 only checks. An orphan stays a zombie until init reaps it.
        (0..100).all(|_| {
            std::thread::sleep(Duration::from_millis(10));
            unsafe { libc::kill(pid.trim().parse().unwrap(), 0) == 0 }
        })
    }
}

#[test]
fn a_stop_shows_the_users_own_code_with_values() {
    let rig = Rig::start(FAKE, &[(7, "src/main.cpp", 11)]);
    assert_eq!(rig.next(|e| if let Event::Breakpoint { id, line } = e { Some((*id, line.clone())) } else { None }), (7, Ok(12)));
    let s = rig.stop();
    assert_eq!(s.reason, "Stopped at a breakpoint.");
    // Frame 0 is in the framework.
    assert_eq!((s.frame, s.selected().unwrap().line), (1, Some(4)));
    assert_eq!(s.locals, [("n".into(), "2".into()), ("result".into(), "4".into())]);
    assert_eq!(s.watches[0], ("counter".into(), Ok("7".into())));
    assert!(s.watches[1].1.as_ref().unwrap_err().contains("No symbol"));
    assert_eq!((s.thread, s.threads[1].name.as_str()), (2, "loopTask"));
    // The stop in app_main gave way to the user's breakpoint.
    assert!(rig.commands().contains("-break-delete 1"), "{}", rig.commands());

    rig.send(Command::Select { thread: 2, frame: 2 });
    assert_eq!(rig.stop().selected().unwrap().function, "loop");
    rig.send(Command::StepOut);
    assert_eq!(rig.error(), "This is the outermost function, so there is nothing to step out to.");
    rig.send(Command::Select { thread: 2, frame: 1 });
    rig.stop();
    rig.send(Command::StepOut);
    assert_eq!(rig.stop().reason, "Stepped out. The function returned 4.");
    rig.send(Command::StepOver);
    assert!(rig.error().contains("Remove a breakpoint"));
}

#[test]
fn changing_breakpoints_while_running_is_a_silent_pause() {
    let rig = Rig::start(FAKE, &[(1, "src/main.cpp", 11)]);
    rig.stop();
    rig.send(Command::Continue);
    rig.next(|e| (*e == Event::Running).then_some(()));
    let b = |id, file: &str| Breakpoint { id, path: file.into(), line: 3, rule: Rule::default() };
    // Edits moved number 1, which stays; number 2 is new.
    rig.send(Command::Breakpoints(vec![b(1, "src/main.cpp"), b(2, "lost.cpp")]));
    rig.send(Command::Evaluate("x".into()));
    let mut seen = Vec::new();
    rig.next(|e| matches!(e, Event::Breakpoint { id: 2, line: Err(why) } if why.contains("lost.cpp:4")).then_some(()));
    rig.next(|e| if let Event::Value(v) = e { Some(v.1.clone()) } else { None }).unwrap_err();
    seen.extend(rig.events.try_iter());
    assert!(!seen.iter().any(|e| matches!(e, Event::Stopped(_) | Event::Running)), "{seen:?}");
    assert_eq!(rig.commands().matches("-exec-continue").count(), 3);
    rig.send(Command::Pause);
    assert_eq!(rig.stop().reason, "Paused.");
}

#[test]
fn too_many_breakpoints_leave_a_halted_program_to_fix() {
    let refuse = FAKE.replace("*-exec-continue*)", "*-exec-continue*) [ -e tried ] || { touch tried; echo \"$t^error,msg=\\\"Cannot insert hardware breakpoint 4.\\\"\"; continue; }");
    let rig = Rig::start(&refuse, &[(1, "src/main.cpp", 11)]);
    assert!(rig.error().contains("Remove a breakpoint"));
    assert_eq!(rig.stop().reason, "Paused.");
    rig.send(Command::Continue);
    assert_eq!(rig.stop().reason, "Stopped at a breakpoint.");
}

#[test]
fn stopping_ends_gdb_and_the_debug_server() {
    let mut rig = Rig::start(FAKE, &[]);
    rig.stop();
    // Nothing was set, so it stops where the user's code starts.
    assert!(rig.commands().contains("--qualified setup"));
    rig.session.as_ref().unwrap().stop();
    assert_eq!(rig.ended(), None);
    assert!(rig.commands().trim_end().ends_with("-gdb-exit"));
    assert!(!rig.server_runs());
    drop(rig.session.take());
}

#[test]
fn dropping_a_session_does_not_wait_for_a_stuck_debugger() {
    // It ignores everything, politeness included.
    let script = "trap '' TERM INT; sleep 300 & echo $! > server.pid; echo up; while :; do sleep 0.05; done";
    let mut rig = Rig::start(script, &[]);
    rig.next(|e| (*e == Event::Output("up".into())).then_some(()));
    let t = Instant::now();
    drop(rig.session.take());
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert!(!rig.server_runs());
}

/// Runs in a process of its own, for the next test to kill.
#[test]
#[ignore = "started by the_debugger_ends_when_solder_is_killed"]
fn solder_that_gets_killed() {
    let Some(root) = std::env::var_os("SOLDER_TEST_KILLED").map(PathBuf::from) else { return };
    // It ignores the end of its input, as PlatformIO does.
    let script = "sleep 300 & echo $! > server.pid; echo $$ > debugger.pid; while :; do sleep 0.05; done";
    let step = Step { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()] };
    let _session = Session::start(&step, &root, Vec::new(), Vec::new(), |_| {}).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn the_debugger_ends_when_solder_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let mut solder = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "debug::tests::solder_that_gets_killed"])
        .env("SOLDER_TEST_KILLED", dir.path()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let pid = |name: &str| std::fs::read_to_string(dir.path().join(name)).ok()?.trim().parse::<i32>().ok();
    let end = Instant::now() + Duration::from_secs(30);
    let (debugger, server) = loop {
        if let (Some(d), Some(s)) = (pid("debugger.pid"), pid("server.pid")) {
            break (d, s);
        }
        assert!(Instant::now() < end, "the debugger did not start");
        std::thread::sleep(Duration::from_millis(10));
    };
    solder.kill().unwrap();
    solder.wait().unwrap();
    let runs = |pid: i32| unsafe { libc::kill(pid, 0) == 0 };
    let end = Instant::now() + Duration::from_secs(20);
    while runs(debugger) || runs(server) {
        assert!(Instant::now() < end, "still running: debugger {}, server {}", runs(debugger), runs(server));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_new_process_with_the_id_of_an_ended_one_is_left_alone() {
    let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let me = descendants(std::process::id()).into_iter().find(|p| p.0 == child.id()).unwrap();
    signal(&[(me.0, "another start".into())], true);
    std::thread::sleep(Duration::from_millis(100));
    assert!(child.try_wait().unwrap().is_none());
    signal(&[me], true);
    assert!(!child.wait().unwrap().success());
}

#[test]
fn a_failed_start_says_what_to_check() {
    // The cause and what follows from it come through two pipes, so either can be read first.
    let (cause, effect) = ("echo '&\"Error: esp_usb_jtag: could not find or open device!\\n\"'", "echo 'Remote connection closed' >&2");
    for (first, second) in [(cause, effect), (effect, cause)] {
        let rig = Rig::start(&format!("{first}; sleep 0.2; {second}; sleep 0.2; exit 1"), &[]);
        let why = rig.ended().unwrap();
        assert!(why.starts_with("The debugger could not start. No chip answered over USB."), "{why}");
    }
}

#[test]
fn breakpoints_follow_edits() {
    // Enter at the start of line 5, at its end, and above it.
    assert_eq!([moved(5, 5, 0, 5, 6), moved(5, 5, 9, 5, 6), moved(5, 2, 3, 2, 4)], [6, 5, 7]);
    // Typing in the line and below it.
    assert_eq!([moved(5, 5, 2, 5, 5), moved(5, 8, 0, 9, 8)], [5, 5]);
    // Deleting the line above, lines 3 to 6 around it, and replacing the whole file.
    assert_eq!([moved(5, 4, 0, 5, 4), moved(5, 3, 0, 7, 3), moved(5, 0, 0, 20, 30), moved(5, 0, 0, 20, 2)], [4, 3, 5, 2]);
}
