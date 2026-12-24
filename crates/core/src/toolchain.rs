//! Runs the build tools a project already uses, streaming their output.

use crate::board::Board;
use crate::diagnostics::strip_ansi;
use crate::project::{Kind, Project};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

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
        format!("{name} {}", self.args.join(" "))
    }
}

/// A build tool that is not installed, and how to get it.
#[derive(Clone, Debug, PartialEq)]
pub struct Missing {
    pub tool: &'static str,
    pub install: &'static str,
}

pub(crate) fn find(names: &[&str], extra: &[&str]) -> Option<PathBuf> {
    let home = std::env::home_dir();
    let dirs = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>());
    let extra = extra.iter().filter_map(|e| Some(home.as_ref()?.join(e)));
    dirs.into_iter().flatten().chain(extra).find_map(|dir| {
        names.iter().find_map(|n| {
            [n.to_string(), format!("{n}.exe")].iter().map(|n| dir.join(n)).find(|p| p.is_file())
        })
    })
}

fn require(tool: &'static str, names: &[&str], extra: &[&str], install: &'static str) -> Result<PathBuf, Missing> {
    find(names, extra).ok_or(Missing { tool, install })
}

pub fn steps(project: &Project, board: &Board, action: Action, port: Option<&str>) -> Result<Vec<Step>, Missing> {
    let step = |program: &Path, args: &[&str]| Step {
        program: program.to_path_buf(),
        args: args.iter().map(|s| s.to_string()).collect(),
    };
    Ok(match project.kind {
        Kind::PlatformIo => {
            let pio = require("PlatformIO", &["pio", "platformio"],
                &[".platformio/penv/bin", ".platformio/penv/Scripts", ".local/bin"],
                "Install it with: pipx install platformio")?;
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
            let cli = require("arduino-cli", &["arduino-cli"], &[".local/bin", "bin"],
                "Get it from arduino.github.io/arduino-cli, then run: arduino-cli core install esp32:esp32")?;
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
    pid: Arc<Mutex<Option<u32>>>,
}

impl Running {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // Held while signalling, so the pid cannot be reaped and reused.
        if let Some(pid) = *self.pid.lock().unwrap() {
            kill_tree(pid);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(unix)]
fn kill_tree(pid: u32) {
    // Each step leads its own process group, so compilers it started go too.
    unsafe { libc::killpg(pid as i32, libc::SIGTERM) };
}

#[cfg(not(unix))]
fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output();
}

/// Runs `steps` in order in `dir`, stopping at the first failure.
pub fn run(steps: Vec<Step>, dir: PathBuf, on_event: impl Fn(Event) + Send + Sync + 'static) -> Running {
    let running = Running { cancelled: Arc::default(), pid: Arc::default() };
    let (cancelled, pid) = (running.cancelled.clone(), running.pid.clone());
    std::thread::spawn(move || {
        let on_event = Arc::new(on_event);
        for step in steps {
            on_event(Event::Line(format!("$ {}", step.display())));
            match run_step(&step, &dir, &cancelled, &pid, &on_event) {
                Ok(true) if !cancelled.load(Ordering::SeqCst) => {}
                Ok(_) if cancelled.load(Ordering::SeqCst) => return on_event(Event::Finished(None)),
                Ok(_) => return on_event(Event::Finished(Some(false))),
                Err(e) => {
                    on_event(Event::Line(format!("Could not run {}: {e}", step.program.display())));
                    return on_event(Event::Finished(Some(false)));
                }
            }
        }
        on_event(Event::Finished(Some(true)));
    });
    running
}

fn run_step(
    step: &Step,
    dir: &Path,
    cancelled: &AtomicBool,
    pid: &Mutex<Option<u32>>,
    on_event: &Arc<impl Fn(Event) + Send + Sync + 'static>,
) -> std::io::Result<bool> {
    let mut cmd = Command::new(&step.program);
    cmd.args(&step.args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PYTHONUNBUFFERED", "1")
        .env("CARGO_TERM_PROGRESS_WHEN", "never");
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let mut child = {
        let mut slot = pid.lock().unwrap();
        if cancelled.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let child = cmd.spawn()?;
        *slot = Some(child.id());
        child
    };
    let stderr = child.stderr.take().map(|s| {
        let on_event = on_event.clone();
        std::thread::spawn(move || read_lines(s, |l| on_event(Event::Line(l))))
    });
    if let Some(s) = child.stdout.take() {
        read_lines(s, |l| on_event(Event::Line(l)));
    }
    if let Some(t) = stderr {
        let _ = t.join();
    }
    // Poll so that a cancel can still take the lock while the child lingers.
    let status = loop {
        let mut slot = pid.lock().unwrap();
        if let Some(status) = child.try_wait()? {
            *slot = None;
            break status;
        }
        drop(slot);
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    Ok(status.success())
}

/// Splits on `\n` and on the `\r` that progress bars use.
fn read_lines(mut source: impl Read, mut emit: impl FnMut(String)) {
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
    use std::time::{Duration, Instant};

    fn sh(script: &str) -> Step {
        Step { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()] }
    }
    fn collect(steps: Vec<Step>) -> Vec<Event> {
        let (tx, rx) = mpsc::channel();
        let _running = run(steps, std::env::temp_dir(), move |e| drop(tx.send(e)));
        rx.iter().collect()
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
}
