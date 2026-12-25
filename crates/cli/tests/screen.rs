//! The editor in a terminal of its own: what it sends, and how it leaves it.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

const SOLDER: &str = env!("CARGO_BIN_EXE_solder-cli");

struct Terminal {
    dir: tempfile::TempDir,
    child: Child,
    ours: std::fs::File,
    sent: Receiver<Vec<u8>>,
    /// Lets go of our end of the terminal when it is dropped.
    reader: Option<std::sync::mpsc::Sender<()>>,
    /// Everything the editor wrote so far.
    seen: Vec<u8>,
}

impl Terminal {
    fn open(size: (u16, u16), env: &[(&str, &str)], prepare: impl FnOnce(&std::path::Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let robot = dir.path().join("robot");
        assert!(Command::new(SOLDER).arg("new").arg(&robot).output().unwrap().status.success());
        prepare(&robot);
        // An editor that starts between the next two steps would keep our end of this terminal.
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut ours, mut theirs) = (0, 0);
        let mut window = libc::winsize { ws_col: size.0, ws_row: size.1, ws_xpixel: 0, ws_ypixel: 0 };
        let made = unsafe { libc::openpty(&mut ours, &mut theirs, std::ptr::null_mut(), std::ptr::null_mut(), &mut window) };
        assert_eq!(made, 0);
        let (ours, theirs) = unsafe { (std::fs::File::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs)) };
        // The child must not keep our end, or closing it would not hang up.
        unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        let copy = || Stdio::from(theirs.try_clone().unwrap());
        let mut c = Command::new(SOLDER);
        c.arg(&robot).stdin(copy()).stdout(copy()).stderr(copy());
        // Its list of recent projects and its keys stay out of the user's own.
        c.env("HOME", dir.path()).env("XDG_CONFIG_HOME", dir.path()).env("TERM", "xterm-256color");
        c.env_remove("COLORTERM").env_remove("NO_COLOR").env("PATH", "/usr/bin:/bin");
        c.envs(env.iter().copied());
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            })
        };
        let child = c.spawn().unwrap();
        drop(one);
        drop(theirs);
        let (tx, sent) = channel();
        let mut from = ours.try_clone().unwrap();
        let (reader, wanted) = channel::<()>();
        std::thread::spawn(move || {
            let mut part = [0; 65536];
            loop {
                let mut ready = libc::pollfd { fd: from.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                unsafe { libc::poll(&mut ready, 1, 50) };
                if wanted.try_recv() == Err(TryRecvError::Disconnected) {
                    return;
                }
                if ready.revents == 0 {
                    continue;
                }
                let Ok(n @ 1..) = from.read(&mut part) else { return };
                if tx.send(part[..n].to_vec()).is_err() {
                    return;
                }
            }
        });
        let mut t = Self { dir, child, ours, sent, reader: Some(reader), seen: Vec::new() };
        t.until("Commands");
        t.quiet();
        t
    }

    fn robot(&self) -> PathBuf {
        self.dir.path().join("robot")
    }

    fn take(&mut self, wait: Duration) -> bool {
        match self.sent.recv_timeout(wait) {
            Ok(part) => {
                self.seen.extend(part);
                true
            }
            Err(_) => false,
        }
    }

    fn until(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !String::from_utf8_lossy(&self.seen).contains(text) {
            assert!(Instant::now() < end, "no {text} in {:?}", String::from_utf8_lossy(&self.seen));
            self.take(Duration::from_millis(100));
        }
    }

    /// Waits until nothing more comes. Returns the bytes since the last time.
    fn quiet(&mut self) -> usize {
        let end = Instant::now() + Duration::from_secs(20);
        while self.take(Duration::from_millis(700)) {
            assert!(Instant::now() < end, "it never stops sending: {:?}", String::from_utf8_lossy(&self.seen));
        }
        std::mem::take(&mut self.seen).len()
    }

    fn send(&mut self, keys: &str) {
        self.ours.write_all(keys.as_bytes()).unwrap();
    }

    fn end(&mut self) -> (std::process::ExitStatus, String) {
        let end = Instant::now() + Duration::from_secs(20);
        let status = loop {
            self.take(Duration::from_millis(50));
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < end, "it still runs");
        };
        while self.take(Duration::from_millis(200)) {}
        (status, String::from_utf8_lossy(&self.seen).into_owned())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The test that measures a speed holds it alone, and all others share it.
static QUIET: RwLock<()> = RwLock::new(());

const BACK: &str = "\x1b[?1049l";

#[test]
fn a_key_sends_little_and_waiting_sends_nothing() {
    let _shared = QUIET.read().unwrap_or_else(|e| e.into_inner());
    let mut t = Terminal::open((120, 40), &[], |_| {});
    std::thread::sleep(Duration::from_secs(2));
    t.quiet();
    std::thread::sleep(Duration::from_secs(2));
    let idle = t.quiet();
    assert_eq!(idle, 0, "nothing changes, so nothing is sent");
    // In the comment of the first line, so the language server has no news.
    t.send("\x1b[F");
    t.quiet();
    // One letter costs its cell, the caret and the status line, not the screen.
    for (keys, most) in [("x", 700), ("y", 300), ("\x1b[B", 700)] {
        t.send(keys);
        let bytes = t.quiet();
        println!("{keys:?}: {bytes} bytes");
        assert!((1..most).contains(&bytes), "{keys:?} sent {bytes} bytes");
    }
    t.send("\x11");
    t.until("Not saved");
    t.send("\x11");
    let (status, seen) = t.end();
    assert!(status.success() && seen.contains(BACK) && seen.contains("\x1b[?25h"));
    assert!(!t.robot().join(".solder/rescued").exists(), "the user chose to lose it");
}

#[test]
fn a_crash_gives_the_terminal_back_and_keeps_the_text() {
    let _shared = QUIET.read().unwrap_or_else(|e| e.into_inner());
    if !cfg!(debug_assertions) {
        return;
    }
    let mut t = Terminal::open((80, 24), &[("SOLDER_TEST_PANIC", "1")], |_| {});
    t.send("precious");
    let (status, seen) = t.end();
    assert!(!status.success());
    // The reason comes after the editor's screen is gone, so it can be read.
    let after = &seen[seen.rfind(BACK).expect("the screen is given back")..];
    assert!(after.contains("asked for by a test") && after.contains(".solder/rescued"), "{after}");
    let text = std::fs::read_to_string(t.robot().join(".solder/rescued/src/main.cpp")).unwrap();
    assert!(text.starts_with('p'), "{text}");
    assert!(!std::fs::read_to_string(t.robot().join("src/main.cpp")).unwrap().starts_with('p'));
}

#[test]
fn a_lost_connection_keeps_the_unsaved_text() {
    let _shared = QUIET.read().unwrap_or_else(|e| e.into_inner());
    let mut t = Terminal::open((80, 24), &[], |_| {});
    t.send("precious ");
    t.quiet();
    let id = t.child.id() as i32;
    unsafe { libc::kill(id, libc::SIGHUP) };
    t.end();
    let text = std::fs::read_to_string(t.robot().join(".solder/rescued/src/main.cpp")).unwrap();
    assert!(text.starts_with("precious "), "{text}");
}

/// The window is closed or the connection breaks. Several times, because what the editor
/// does at that moment differs.
#[test]
fn it_ends_when_its_terminal_is_gone() {
    let _shared = QUIET.read().unwrap_or_else(|e| e.into_inner());
    std::thread::scope(|s| {
        for wait in [0, 0, 7, 20, 150, 400] {
            s.spawn(move || {
                let mut t = Terminal::open((80, 24), &[], |_| {});
                t.send("precious ");
                t.quiet();
                std::thread::sleep(Duration::from_millis(wait));
                t.reader = None;
                while t.sent.recv().is_ok() {}
                t.ours = std::fs::File::open("/dev/null").unwrap();
                let end = Instant::now() + Duration::from_secs(10);
                while t.child.try_wait().unwrap().is_none() {
                    assert!(Instant::now() < end, "it still runs");
                    std::thread::sleep(Duration::from_millis(50));
                }
                let text = std::fs::read_to_string(t.robot().join(".solder/rescued/src/main.cpp")).unwrap();
                assert!(text.starts_with("precious "), "{text}");
            });
        }
    });
}

#[test]
fn colours_follow_the_terminal_and_the_user() {
    let _shared = QUIET.read().unwrap_or_else(|e| e.into_inner());
    let first = |env: &[(&str, &str)]| {
        let mut t = Terminal::open((80, 24), env, |_| {});
        // A list over the text, so most kinds of cells are drawn.
        t.send("\x10");
        t.until("Save all");
        String::from_utf8_lossy(&t.seen).into_owned()
    };
    let few = first(&[]);
    assert!(few.contains("8;5;") && !few.contains("8;2;"), "{few:?}");
    assert!(first(&[("COLORTERM", "truecolor")]).contains("8;2;"));
    let none = first(&[("NO_COLOR", "1")]);
    assert!(!none.contains("8;5;") && !none.contains("8;2;"), "{none:?}");
}

#[test]
fn ten_thousand_lines_stay_quick() {
    let _alone = QUIET.write().unwrap_or_else(|e| e.into_inner());
    let mut t = Terminal::open((120, 40), &[], |robot| {
        let text: String = (0..10_000).map(|n| format!("int value_{n} = {n}; // line {n}\n")).collect();
        std::fs::write(robot.join("src/main.cpp"), text).unwrap();
    });
    // Just after the start, a busy computer let the editor wait ten times as long as it
    // worked. What is slow in Solder is so every time, so the best of three counts.
    const KEYS: [&str; 5] = ["\x1b[1;5F", "x", "\x1b[5~", "\x1b[1;5H", "y"];
    let mut best = [Duration::MAX; KEYS.len()];
    for _ in 0..3 {
        for (keys, best) in KEYS.iter().zip(&mut best) {
            let from = Instant::now();
            t.send(keys);
            assert!(t.take(Duration::from_secs(20)), "{keys:?} does nothing");
            let took = from.elapsed();
            println!("{keys:?}: {took:?}");
            *best = took.min(*best);
            t.quiet();
        }
    }
    // Far from good, but a build without optimisation.
    assert!(best.iter().all(|b| *b < Duration::from_secs(1)), "{best:?}");
}

#[test]
fn a_new_size_of_the_window_is_followed() {
    let _shared = QUIET.read().unwrap_or_else(|e| e.into_inner());
    let mut t = Terminal::open((80, 24), &[], |_| {});
    for (columns, rows) in [(140u16, 50u16), (30, 8), (100, 30)] {
        let window = libc::winsize { ws_col: columns, ws_row: rows, ws_xpixel: 0, ws_ypixel: 0 };
        unsafe { libc::ioctl(t.ours.as_raw_fd(), libc::TIOCSWINSZ, &window) };
        // The last line, which holds the keys, is drawn at its new place.
        t.until(&format!("\x1b[{rows};"));
        t.quiet();
    }
    t.send("\x11");
    assert!(t.end().0.success());
}
