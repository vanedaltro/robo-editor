//! Runs the build tools a project already uses, streaming their output.

use crate::board::Board;
#[cfg(unix)]
use crate::debug::{descendants, processes, signal};
use crate::diagnostics::strip_ansi;
use crate::project::{Kind, Project};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, AtomicI32, Ordering}};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Build,
    Upload,
    Clean,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Build => "Build",
            Action::Upload => "Upload",
            Action::Clean => "Clean",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl Step {
    pub fn display(&self) -> String {
        let name = self.program.file_name().unwrap_or_default().to_string_lossy();
        // A library has dozens of these, all with the same long line of options.
        if self.is_part() && let Some(source) = self.args.iter().position(|a| a == "-c").and_then(|i| self.args.get(i + 1)) {
            return format!("{name} -c {source}");
        }
        // Nor does anyone read the names of a hundred compiled files.
        let parts = self.args.iter().filter(|a| a.ends_with(".o")).count();
        let shown: Vec<&str> = self.args.iter().filter(|a| parts < 5 || !a.ends_with(".o")).map(String::as_str).collect();
        format!("{name} {}", shown.join(" "))
    }
}

impl Step {
    /// Compiles one file of several, so it can run beside others like it.
    fn is_part(&self) -> bool {
        matches!(&self.args[..], [.., o, to] if o == "-o" && to.ends_with(".o"))
    }
}

/// A build tool that is not installed, and how to get it.
#[derive(Clone, Debug, PartialEq)]
pub struct Missing {
    pub tool: &'static str,
    pub install: &'static str,
}

impl Missing {
    /// Whether [`crate::setup::platformio`] can install it.
    pub fn is_platformio(&self) -> bool {
        self.tool == "PlatformIO"
    }
}

/// A program that opens no window. On Windows each one would get a black console window
/// of its own, unless this program already has one to share, as in a terminal.
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        unsafe extern "system" {
            safe fn GetConsoleWindow() -> *mut std::ffi::c_void;
        }
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if GetConsoleWindow().is_null() {
            c.creation_flags(CREATE_NO_WINDOW);
        }
    }
    c
}

/// Looks on the PATH, then in `extra`: folders in the home, or full paths.
pub(crate) fn find(names: &[&str], extra: &[&str]) -> Option<PathBuf> {
    let home = std::env::home_dir();
    let dirs = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>());
    let extra = extra.iter().filter_map(|e| Some(home.as_ref()?.join(e)));
    // An app opened from the Finder gets a short PATH, without the folders that a terminal adds.
    let usual: &[&str] = if cfg!(target_os = "macos") { &["/opt/homebrew/bin", "/usr/local/bin", ".cargo/bin"] } else { &[] };
    let usual = usual.iter().filter_map(|e| Some(home.as_ref()?.join(e)));
    dirs.into_iter().flatten().chain(extra).chain(usual).find_map(|dir| {
        names.iter().find_map(|n| {
            [n.to_string(), format!("{n}.exe")].iter().map(|n| dir.join(n)).find(|p| p.is_file())
        })
    })
}

fn require(tool: &'static str, names: &[&str], extra: &[&str], install: &'static str) -> Result<PathBuf, Missing> {
    find(names, extra).ok_or(Missing { tool, install })
}

/// Finds PlatformIO on the PATH, in its own environment or where Homebrew puts it.
pub fn platformio() -> Result<PathBuf, Missing> {
    require("PlatformIO", &["pio", "platformio"],
        &[".platformio/penv/bin", ".platformio/penv/Scripts", ".local/bin", "/opt/homebrew/bin", "/usr/local/bin"],
        "Solder can install it: press Build or Upload in the desktop app and accept, or run: solder-cli install-platformio")
}

pub fn steps(project: &Project, board: &Board, action: Action, port: Option<&str>) -> Result<Vec<Step>, Missing> {
    let step = |program: &Path, args: &[&str]| Step {
        program: program.to_path_buf(),
        args: args.iter().map(|s| s.to_string()).collect(),
    };
    Ok(match project.kind {
        Kind::PlatformIo => {
            let pio = platformio()?;
            let mut args = vec!["run"];
            match action {
                Action::Build => {}
                Action::Clean => args.extend(["-t", "clean"]),
                Action::Upload => {
                    args.extend(["-t", "upload"]);
                    if let Some(p) = port {
                        args.extend(["--upload-port", p]);
                    }
                }
            }
            vec![step(&pio, &args)]
        }
        Kind::Arduino => {
            let cli = require("arduino-cli", &["arduino-cli"], &[".local/bin", "bin"], match board.core() {
                "arduino:avr" => "Get it from arduino.github.io/arduino-cli, then run: arduino-cli core install arduino:avr",
                "arduino:renesas_uno" => "Get it from arduino.github.io/arduino-cli, then run: arduino-cli core install arduino:renesas_uno",
                "arduino:sam" => "Get it from arduino.github.io/arduino-cli, then run: arduino-cli core install arduino:sam",
                "arduino:samd" => "Get it from arduino.github.io/arduino-cli, then run: arduino-cli core install arduino:samd",
                _ => "Get it from arduino.github.io/arduino-cli, then run: arduino-cli core install esp32:esp32",
            })?;
            let mut args = vec!["compile", "--fqbn", board.fqbn];
            match action {
                Action::Build => {}
                Action::Clean => args.push("--clean"),
                Action::Upload => {
                    args.push("--upload");
                    if let Some(p) = port {
                        args.extend(["-p", p]);
                    }
                }
            }
            args.push(".");
            vec![step(&cli, &args)]
        }
        Kind::EspIdf => {
            let idf = require("ESP-IDF", &["idf.py"], &[],
                "Install ESP-IDF, run its export script, and start Solder from that shell.")?;
            match action {
                Action::Build => vec![step(&idf, &["build"])],
                Action::Clean => vec![step(&idf, &["fullclean"])],
                Action::Upload => vec![match port {
                    Some(p) => step(&idf, &["-p", p, "flash"]),
                    None => step(&idf, &["flash"]),
                }],
            }
        }
        Kind::Rust => {
            let cargo = require("Rust", &["cargo"], &[".cargo/bin"], "Install it from rustup.rs")?;
            if action == Action::Clean {
                return Ok(vec![step(&cargo, &["clean"])]);
            }
            let mut steps = vec![step(&cargo, &["build", "--release", "--message-format", "short"])];
            if action == Action::Upload {
                let flash = require("espflash", &["espflash"], &[".cargo/bin"],
                    "Install it with: cargo install espflash --locked")?;
                let elf = format!("target/{}/release/{}", board.chip.rust_target(), project.crate_name());
                let mut args = vec!["flash", "--chip", board.chip.slug()];
                if let Some(p) = port {
                    args.extend(["--port", p]);
                }
                args.push(&elf);
                steps.push(step(&flash, &args));
            }
            steps
        }
        // The apps say `Kind::no_program` before they come here.
        Kind::Hardware => return Err(Missing { tool: "A build tool for circuit files", install: "Open a project with a program to build a program." }),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Line(String),
    /// `None` when the task was cancelled.
    Finished(Option<bool>),
}

/// Cancels the task when asked, or when dropped.
pub struct Running {
    cancelled: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    /// Asks for the end. [`Event::Finished`] tells when nothing runs any more.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

impl Drop for Running {
    /// Waits for the tools to end, a few seconds at most: Solder often ends right
    /// after this, and then nobody is left who could stop one.
    fn drop(&mut self) {
        self.cancel();
        if let Some(t) = self.thread.take().filter(|t| t.thread().id() != std::thread::current().id()) {
            let _ = t.join();
        }
    }
}

#[cfg(unix)]
pub(crate) fn kill_tree(pid: u32) {
    // Each step leads its own process group, so compilers it started go too.
    // A process that is born at this very moment misses the signal, so it is sent again.
    for _ in 0..3 {
        if unsafe { libc::killpg(pid as i32, libc::SIGTERM) } != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(not(unix))]
pub(crate) fn kill_tree(pid: u32) {
    let _ = command("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output();
}

/// What a program prints when it is asked something short. `None` if it fails or does not
/// answer in time: a broken installation can wait forever.
pub(crate) fn answer(mut cmd: Command, patience: Duration) -> Option<String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = out.read_to_end(&mut said);
        let _ = tx.send(said);
    });
    let said = rx.recv_timeout(patience).ok();
    if said.is_none() {
        kill_tree(child.id());
        let _ = child.kill();
    }
    let fine = child.wait().is_ok_and(|s| s.success());
    said.filter(|_| fine).map(|s| String::from_utf8_lossy(&s).into_owned())
}

/// Asks every 20 ms until the answer is yes. Returns whether it came in time.
fn wait_until(time: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + time;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ends a tool and all that it started. Returns whether everything is gone. The
/// process group alone is not enough: arduino-cli gives the tool that writes to
/// the board a group of its own.
#[cfg(unix)]
fn end(child: &mut Child) -> bool {
    let (pid, group) = (child.id(), |signal| unsafe { libc::killpg(child.id() as i32, signal) });
    // Halted, it cannot start one more process while the list is made.
    group(libc::SIGSTOP);
    let started = descendants(pid);
    group(libc::SIGTERM);
    signal(&started, false);
    group(libc::SIGCONT);
    let left = || !started.is_empty() && processes().iter().any(|(_, p)| started.contains(p));
    wait_until(Duration::from_secs(2), || exited(pid) && !left());
    // What ignored the request, or lost its parent before. `exited` leaves the
    // process id taken, so that this cannot reach a stranger.
    group(libc::SIGKILL);
    signal(&started, true);
    wait_until(Duration::from_secs(1), || matches!(child.try_wait(), Ok(Some(_))) && !left())
}

/// Whether a child has ended, without giving its id free.
#[cfg(unix)]
fn exited(pid: u32) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let failed = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) } != 0;
    failed || unsafe { info.si_pid() } != 0
}

#[cfg(not(unix))]
fn end(child: &mut Child) -> bool {
    kill_tree(child.id());
    wait_until(Duration::from_secs(2), || matches!(child.try_wait(), Ok(Some(_))))
}

/// The signal that asked Solder to end, once there was one.
static ASKED: AtomicI32 = AtomicI32::new(0);

/// While this lives, Ctrl+C, a closed terminal and a request to end only set
/// [`interrupted`]. The tools have process groups of their own, so no such signal
/// reaches them, and a Solder that just dies would leave them running. For
/// programs in a terminal. On Windows, Ctrl+C reaches the tools by itself.
pub struct Interrupts {
    #[cfg(unix)]
    before: Vec<(libc::c_int, libc::sighandler_t)>,
}

impl Interrupts {
    #[cfg(unix)]
    pub fn catch() -> Self {
        extern "C" fn note(signal: libc::c_int) {
            ASKED.store(signal, Ordering::SeqCst);
        }
        let before = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP].into_iter().filter_map(|signal| {
            let old = unsafe { libc::signal(signal, note as *const () as libc::sighandler_t) };
            if old == libc::SIG_IGN {
                // Such as under nohup, which is there to survive a closed terminal.
                unsafe { libc::signal(signal, old) };
                return None;
            }
            (old != libc::SIG_ERR).then_some((signal, old))
        });
        Self { before: before.collect() }
    }

    #[cfg(not(unix))]
    pub fn catch() -> Self {
        Self {}
    }
}

#[cfg(unix)]
impl Drop for Interrupts {
    fn drop(&mut self) {
        for (signal, old) in &self.before {
            unsafe { libc::signal(*signal, *old) };
        }
    }
}

/// The number of the signal that arrived while [`Interrupts`] held them back.
pub fn interrupted() -> Option<i32> {
    Some(ASKED.load(Ordering::SeqCst)).filter(|s| *s != 0)
}

/// How far an upload got, judged from what its tools print.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Flashing {
    #[default]
    Building,
    /// The writing tool has started. Some say nothing more until they are done.
    Started,
    Writing,
    Written,
}

impl Flashing {
    pub fn watch(&mut self, line: &str) {
        let l = line.trim_start();
        let starts = |words: &[&str]| words.iter().any(|w| l.starts_with(w));
        let now = if starts(&["Leaving...", "Hard resetting", "Flashing has completed"]) {
            Self::Written
        } else if starts(&["Writing at 0x", "Flash will be erased", "Erasing flash", "Compressed "]) {
            Self::Writing
        } else if starts(&["$ espflash", "Serial port ", "Connecting...", "Uploading ", "Sending invitation"]) {
            Self::Started
        } else {
            return;
        };
        *self = now.max(*self);
    }

    /// What an upload that was stopped or failed may have left on the board.
    pub fn left_behind(self, stopped: bool) -> Option<&'static str> {
        match self {
            Self::Writing => Some("The program was being written, so the board may hold only a part of it. Upload again before you use the board."),
            _ if !stopped => None,
            Self::Building => Some("There was no sign yet that writing had begun, so the board should still have its old program. If it does not start, upload again."),
            Self::Started => Some("The board may hold a partly written program. Upload again before you use it."),
            Self::Written => Some("The program had been written completely by then."),
        }
    }
}

/// Runs `steps` in order in `dir`, stopping at the first failure.
pub fn run(steps: Vec<Step>, dir: PathBuf, on_event: impl Fn(Event) + Send + Sync + 'static) -> Running {
    run_with(Vec::new(), steps, dir, on_event)
}

/// Like [`run`], with more variables in the tools' environment.
pub fn run_with(more: Vec<(String, String)>, steps: Vec<Step>, dir: PathBuf, on_event: impl Fn(Event) + Send + Sync + 'static) -> Running {
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    let thread = std::thread::spawn(move || {
        let on_event = Arc::new(on_event);
        let run = |step: &Step| {
            on_event(Event::Line(format!("$ {}", step.display())));
            run_step(step, &more, &dir, &stop, &on_event).unwrap_or_else(|e| {
                on_event(Event::Line(format!("Could not run {}: {e}", step.program.display())));
                false
            })
        };
        // A few at once, so that the computer stays usable meanwhile.
        let jobs = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 3);
        for group in steps.chunk_by(|a, b| a.is_part() && b.is_part()) {
            let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
            let work = || while !failed.load(Ordering::SeqCst) && let Some(step) = group.get(next.fetch_add(1, Ordering::SeqCst)) {
                if !run(step) {
                    failed.store(true, Ordering::SeqCst);
                }
            };
            std::thread::scope(|s| {
                for _ in 1..jobs.min(group.len()) {
                    s.spawn(work);
                }
                work();
            });
            if stop.load(Ordering::SeqCst) {
                return on_event(Event::Finished(None));
            }
            if failed.load(Ordering::SeqCst) {
                return on_event(Event::Finished(Some(false)));
            }
        }
        on_event(Event::Finished(Some(true)));
    });
    Running { cancelled, thread: Some(thread) }
}

pub(crate) fn run_step(step: &Step, more: &[(String, String)], dir: &Path, cancelled: &AtomicBool, on_event: &Arc<impl Fn(Event) + Send + Sync + 'static>) -> std::io::Result<bool> {
    if cancelled.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let mut cmd = command(&step.program);
    cmd.args(&step.args)
        .envs(more.iter().map(|(k, v)| (k, v)))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PYTHONUNBUFFERED", "1")
        .env("CARGO_TERM_PROGRESS_WHEN", "never");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let mut child = cmd.spawn()?;
    let given_up = Arc::new(AtomicBool::new(false));
    let read = |source: Box<dyn Read + Send>| {
        let (on_event, given_up) = (on_event.clone(), given_up.clone());
        std::thread::spawn(move || read_lines(source, |l| if !given_up.load(Ordering::SeqCst) { on_event(Event::Line(l)) }))
    };
    let readers = [child.stdout.take().map(|s| read(Box::new(s))), child.stderr.take().map(|s| read(Box::new(s)))];
    let read_all = || readers.iter().flatten().all(|r| r.is_finished());
    // Asked again and again, because a tool can ignore the end or say nothing for minutes.
    loop {
        if cancelled.load(Ordering::SeqCst) {
            let gone = end(&mut child);
            wait_until(Duration::from_millis(300), read_all);
            if !gone {
                on_event(Event::Line(format!(
                    "{} did not end. It may still be running, as process {}.", step.display(), child.id())));
            }
            given_up.store(true, Ordering::SeqCst);
            return Ok(false);
        }
        if read_all() && let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Splits on `\n` and on the `\r` that progress bars use.
pub(crate) fn read_lines(mut source: impl Read, mut emit: impl FnMut(String)) {
    let (mut buf, mut line) = ([0u8; 4096], Vec::new());
    let mut flush = |line: &mut Vec<u8>| {
        if !line.is_empty() {
            emit(strip_ansi(&String::from_utf8_lossy(line)));
            line.clear();
        }
    };
    while let Ok(n) = source.read(&mut buf) {
        if n == 0 {
            break;
        }
        for b in &buf[..n] {
            match b {
                b'\n' | b'\r' => flush(&mut line),
                _ => line.push(*b),
            }
        }
    }
    flush(&mut line);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn sh(script: &str) -> Step {
        Step { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()] }
    }
    fn collect(steps: Vec<Step>) -> Vec<Event> {
        let (tx, rx) = mpsc::channel();
        let _running = run(steps, std::env::temp_dir(), move |e| drop(tx.send(e)));
        rx.iter().collect()
    }

    /// One signal alone misses about three of a hundred.
    #[test]
    #[cfg(unix)]
    fn a_process_that_is_just_born_ends_too() {
        use std::io::Read;
        use std::os::unix::process::CommandExt;
        for n in 0..200 {
            let script = "echo here; [ -e /nowhere ] || sleep 20; exit 0";
            let mut child = command("/bin/sh").args(["-c", script]).stdout(Stdio::piped()).process_group(0).spawn().unwrap();
            let mut out = child.stdout.take().unwrap();
            assert_eq!(out.read(&mut [0; 16]).unwrap(), 5);
            std::thread::sleep(Duration::from_micros(n * 20));
            kill_tree(child.id());
            // The pipe ends when nobody is left who could write to it.
            let from = Instant::now();
            out.read_to_end(&mut Vec::new()).unwrap();
            child.wait().unwrap();
            assert!(from.elapsed() < Duration::from_secs(10), "try {n}");
        }
    }

    #[test]
    fn streams_both_outputs_and_stops_on_failure() {
        let ev = collect(vec![sh("printf 'a\\rb\\n'; echo c >&2; exit 3"), sh("echo never")]);
        for l in ["a", "b", "c"] {
            assert!(ev.contains(&Event::Line(l.into())), "{ev:?}");
        }
        assert!(!ev.contains(&Event::Line("never".into())));
        assert_eq!(ev.last(), Some(&Event::Finished(Some(false))));
    }

    /// Files of a library are compiled side by side, and what comes after waits for all.
    #[test]
    fn parts_run_together_and_the_rest_afterwards() {
        let part = |script: &str| { let mut s = sh(script); s.args.extend(["-o".into(), "x.o".into()]); s };
        let lines = |steps| collect(steps).iter().filter_map(|e| match e { Event::Line(l) if !l.starts_with("$ ") => Some(l.clone()), _ => None }).collect::<Vec<_>>();
        let mut said = lines(vec![part("echo a"), part("sleep 0.2; echo b"), part("echo c"), part("echo d"), sh("echo last")]);
        assert_eq!(said.pop().as_deref(), Some("last"));
        said.sort();
        assert_eq!(said, ["a", "b", "c", "d"]);
        assert!(!lines(vec![part("exit 1"), part("true"), sh("echo last")]).contains(&"last".to_string()));
        let mut long = part("");
        long.args = ["-w", "-c", "Servo.cpp", "-o", "x.o"].map(String::from).to_vec();
        assert_eq!(long.display(), "sh -c Servo.cpp");
    }

    #[test]
    fn a_program_that_never_answers_is_given_up() {
        let ask = |script: &str| {
            let mut c = command("/bin/sh");
            c.args(["-c", script]);
            answer(c, Duration::from_millis(500))
        };
        assert_eq!(ask("echo 15.1").as_deref(), Some("15.1\n"));
        assert_eq!(ask("echo 15.1; exit 1"), None);
        // It hangs in another program, as the GDB of some compilers does.
        let t = Instant::now();
        assert_eq!(ask("sleep 30 & wait"), None);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }

    #[test]
    fn cancel_kills_grandchildren() {
        let (tx, rx) = mpsc::channel();
        let running = run(vec![sh("sleep 30 & echo up; wait")], std::env::temp_dir(), move |e| drop(tx.send(e)));
        while rx.recv().unwrap() != Event::Line("up".into()) {}
        let t = Instant::now();
        running.cancel();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Finished(None));
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    /// Starts a script that prints the ids of its processes and then "up".
    fn started(script: &str) -> (Running, mpsc::Receiver<Event>, Vec<i32>) {
        let (tx, rx) = mpsc::channel();
        let running = run(vec![sh(script)], std::env::temp_dir(), move |e| drop(tx.send(e)));
        let mut ids = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(20)).unwrap() {
                Event::Line(l) if l == "up" => return (running, rx, ids),
                Event::Line(l) => ids.extend(l.parse::<i32>()),
                e => panic!("{e:?}"),
            }
        }
    }

    fn alive(pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// `set -m` gives a background job a process group of its own, as
    /// arduino-cli does with the tool that writes to the board.
    #[cfg(target_os = "linux")]
    const OWN_GROUP: &str = "setsid sh -c 'echo $$; exec sleep 30' & sleep 1; echo up; wait";
    #[cfg(not(target_os = "linux"))]
    const OWN_GROUP: &str = "set -m; sh -c 'echo $$; exec sleep 30' & sleep 1; echo up; wait";
    const STUBBORN: &str = "trap '' TERM; echo $$; echo up; while :; do sleep 1; done";

    #[test]
    fn a_cancel_reaches_tools_that_left_the_process_group() {
        let (running, rx, ids) = started(OWN_GROUP);
        assert!(ids.len() == 1 && alive(ids[0]) && unsafe { libc::getpgid(ids[0]) } == ids[0]);
        running.cancel();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Finished(None));
        assert!(!alive(ids[0]), "it goes on writing to the board");
    }

    #[test]
    fn a_tool_that_ignores_the_request_is_ended_all_the_same() {
        let (running, rx, ids) = started(STUBBORN);
        running.cancel();
        let end = Instant::now() + Duration::from_secs(8);
        while rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap() != Event::Finished(None) {}
        assert!(!alive(ids[0]));
    }

    #[test]
    fn nothing_runs_any_more_once_the_task_is_dropped() {
        for script in [OWN_GROUP, STUBBORN] {
            let (running, _rx, ids) = started(script);
            drop(running);
            assert!(ids.iter().all(|p| !alive(*p)), "Solder may end right after this, so nobody could stop it later");
        }
    }

    #[test]
    fn a_stopped_upload_says_what_the_board_may_hold() {
        let after = |lines: &[&str]| {
            let mut f = Flashing::default();
            lines.iter().for_each(|l| f.watch(l));
            f
        };
        // Building an image prints the same tool's name, and "Wrote".
        let building = after(&["Compiling .pio/build/x/main.o", "esptool.py v4.7", "Creating esp32 image...", "Wrote 0x400000 bytes to file x.bin"]);
        assert!(building.left_behind(true).unwrap().contains("old program") && building.left_behind(false).is_none());
        // espflash shows its progress only in a terminal.
        for start in ["$ espflash flash --chip esp32 x", "Serial port /dev/x", "Connecting....", "Uploading .pio/build/x/firmware.bin"] {
            assert!(after(&[start]).left_behind(true).unwrap().contains("partly written"), "{start}");
        }
        let writing = after(&["Connecting....", "Writing at 0x00010000... (10 %)", "Serial port x"]);
        assert!([true, false].iter().all(|s| writing.left_behind(*s).unwrap().contains("only a part")));
        assert!(after(&["Writing at 0x00010000... (100 %)", "Leaving..."]).left_behind(true).unwrap().contains("completely"));
    }
}
