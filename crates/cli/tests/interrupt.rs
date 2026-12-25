//! What happens to the tools when the user stops Solder. Scripts stand in for
//! PlatformIO and esptool, and no test opens a port.
#![cfg(unix)]

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const SOLDER: &str = env!("CARGO_BIN_EXE_solder-cli");

/// Starts what writes to the board in a process group of its own, as arduino-cli does.
const WRITER: &str = "set -m\nsh -c 'echo $$ > \"$AT/writer\"; exec sleep 60' &\nwhile [ ! -s \"$AT/writer\" ]; do sleep 0.05; done\n";

struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    /// A project, and a `pio` that runs this script.
    fn new(pio: &str) -> Self {
        let p = Self { dir: tempfile::tempdir().unwrap() };
        script(&p.at("bin/pio"), pio);
        let made = Command::new(SOLDER).arg("new").arg(p.at("robot")).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        p
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn solder(&self, args: &[&str]) -> Command {
        let mut c = Command::new(SOLDER);
        c.args(args)
            .current_dir(self.at("robot"))
            .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin", self.at("bin").display()))
            .env("PLATFORMIO_CORE_DIR", self.at("core"))
            .env("AT", self.dir.path())
            .stdin(Stdio::null());
        // A shell starts background jobs with Ctrl+C ignored, and Solder keeps to that.
        unsafe { c.pre_exec(|| { libc::signal(libc::SIGINT, libc::SIG_DFL); Ok(()) }) };
        c
    }

    /// The process that this file names, once it is there.
    fn process(&self, file: &str) -> String {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            match std::fs::read_to_string(self.at(file)) {
                Ok(t) if t.ends_with('\n') => return t.trim().into(),
                _ => assert!(Instant::now() < end, "{file} never started"),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn kill(signal: &str, id: &str) -> bool {
    Command::new("/bin/kill").args([signal, id]).stderr(Stdio::null()).status().unwrap().success()
}

/// Reads until a line holds `text`, then sends the signal and waits for the end.
fn stop(mut child: Child, signal: &str, text: &str) -> (Output, String) {
    let mut said = String::new();
    let mut from = child.stderr.take().unwrap();
    while !said.contains(text) {
        let mut b = [0];
        assert_eq!(from.read(&mut b).unwrap(), 1, "it ended early: {said}");
        said.push(b[0] as char);
    }
    assert!(kill(signal, &child.id().to_string()));
    let _ = from.read_to_string(&mut said);
    (child.wait_with_output().unwrap(), said)
}

#[test]
fn ctrl_c_ends_the_writing_tool_and_says_what_the_board_holds() {
    for (signal, code) in [("-INT", 130), ("-TERM", 143), ("-HUP", 129)] {
        let p = Place::new(&format!("{WRITER}echo 'Connecting....'\necho 'Writing at 0x00010000... (10 %)'\nwait"));
        let child = p.solder(&["upload", "--port", "/nowhere/port"]).stderr(Stdio::piped()).spawn().unwrap();
        let (out, said) = stop(child, signal, "10 %");
        assert!(!kill("-0", &p.process("writer")), "{signal}: it goes on writing");
        assert_eq!(out.status.code(), Some(code), "{said}");
        assert!(said.contains("Stopped. The program was being written, so the board may hold only a part of it."), "{said}");
    }
}

#[test]
fn a_build_that_is_stopped_says_nothing_about_the_board() {
    let p = Place::new(&format!("{WRITER}echo Compiling\nwait"));
    let (out, said) = stop(p.solder(&["build"]).stderr(Stdio::piped()).spawn().unwrap(), "-INT", "Compiling");
    assert!(!kill("-0", &p.process("writer")));
    assert_eq!((out.status.code(), said.lines().last()), (Some(130), Some("Stopped.")), "{said}");
}

#[test]
fn stopping_while_the_chip_is_asked_ends_esptool() {
    let p = Place::new("exit 1");
    script(&p.at("core/packages/tool-esptool/esptool"), &format!("{WRITER}wait"));
    let child = p.solder(&["identify", "--port", "/nowhere/port", "--chip", "--yes"]).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let writer = p.process("writer");
    let (out, said) = stop(child, "-INT", "");
    assert!(!kill("-0", &writer));
    assert_eq!(out.status.code(), Some(130), "{said}");
    assert!(said.contains("Stopped. Nothing was erased."), "{said}");
}

#[test]
fn output_that_nobody_reads_is_no_crash() {
    let closed = || std::io::pipe().unwrap().1;
    let p = Place::new(&format!("{WRITER}while :; do echo Compiling; sleep 0.1; done"));
    let out = p.solder(&["list"]).stdout(closed()).stderr(Stdio::piped()).output().unwrap();
    assert_eq!((out.status.code(), String::from_utf8_lossy(&out.stderr).as_ref()), (Some(141), ""));
    // A build is of no use to anybody then, and must not stay behind.
    let status = p.solder(&["build"]).stderr(closed()).status().unwrap();
    assert_eq!(status.code(), Some(141));
    if p.at("writer").exists() {
        assert!(!kill("-0", &p.process("writer")));
    }
    // An upload goes on, because half a program is worse than no words about it.
    script(&p.at("bin/pio"), "echo 'Writing at 0x00010000... (10 %)'\nsleep 1\necho 'Leaving...'\necho done > \"$AT/done\"");
    let status = p.solder(&["upload", "--port", "/nowhere/port"]).stderr(closed()).status().unwrap();
    assert!(status.success() && p.at("done").exists());
}
