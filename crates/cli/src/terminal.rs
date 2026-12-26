//! The terminal around the editor: how much colour it has, how a crash leaves
//! it, and what happens to unsaved text when Solder cannot ask any more.

use crate::app::{App, Tone};
use solder_core::circuit::Circuit;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use termite::{ColorDepth, ColorPolicy, Error, NoColorPreference, Session, TerminalCaret};

const RESCUED: &str = ".solder/rescued";

/// What the terminal says about its colours. Over SSH only TERM arrives, so a
/// name that is known for full colour counts as much as COLORTERM.
pub fn depth(term: &str, colorterm: &str) -> ColorDepth {
    const FULL: [&str; 7] = ["direct", "kitty", "alacritty", "ghostty", "wezterm", "foot", "truecolor"];
    if term == "dumb" || term.starts_with("vt1") || term.starts_with("vt2") {
        ColorDepth::Monochrome
    } else if cfg!(windows) || matches!(colorterm, "truecolor" | "24bit") || FULL.iter().any(|n| term.contains(n)) {
        ColorDepth::TrueColor
    } else {
        ColorDepth::Indexed
    }
}

/// Fits the session to the terminal it runs in. Returns the colours it has now.
pub fn suit(session: &mut Session) -> Result<ColorDepth, Error> {
    let var = |name| std::env::var(name).unwrap_or_default();
    session.set_color_policy(ColorPolicy::new().with_no_color(NoColorPreference::Environment))?;
    let depth = depth(&var("TERM"), &var("COLORTERM"));
    session.set_color_depth(depth)?;
    // Copied text goes to the user's own clipboard, also through SSH.
    session.set_clipboard_export(true)?;
    // Input methods and screen magnifiers look for the terminal's own cursor.
    session.set_terminal_caret(TerminalCaret::Follow)?;
    Ok(if std::env::var_os("NO_COLOR").is_some() { ColorDepth::Monochrome } else { depth })
}

/// Whether the terminal is gone, as after a lost connection.
static GONE: AtomicBool = AtomicBool::new(false);

pub fn gone() -> bool {
    GONE.load(Ordering::SeqCst)
}

/// Notices when the terminal goes away. The library that reads the keys then reads the end
/// of its input for ever, and neither a signal nor its time limit gets it out of there. So
/// it is given an input that is only empty, and the editor can end and keep unsaved text.
#[cfg(unix)]
pub fn watch() {
    std::thread::spawn(|| unsafe {
        // macOS tells about a hang-up only to those who also ask for input.
        let mut input = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        while input.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0 {
            // Keys that wait to be read answer at once, so the pause is not left to `poll`.
            std::thread::sleep(std::time::Duration::from_millis(250));
            input.revents = 0;
            libc::poll(&mut input, 1, 250);
        }
        GONE.store(true, Ordering::SeqCst);
        let mut empty = [0; 2];
        if libc::pipe(empty.as_mut_ptr()) == 0 {
            libc::fcntl(empty[0], libc::F_SETFL, libc::O_NONBLOCK);
            // The other end stays open, or this would be the end of the input again.
            libc::dup2(empty[0], 0);
        }
    });
}

#[cfg(not(unix))]
pub fn watch() {}

/// What went wrong while the editor had the screen, where nobody could read it.
static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Runs the editor so that a mistake in Solder still gives the terminal back.
/// Messages of a panic wait until then. Returns `None` after a panic.
pub fn guarded<R>(run: impl FnOnce() -> R) -> Option<R> {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(|p| SAID.lock().unwrap_or_else(PoisonError::into_inner).push(p.to_string())));
    let result = catch_unwind(AssertUnwindSafe(run)).ok();
    std::panic::set_hook(usual);
    result
}

/// What the panics said, once.
pub fn said() -> Vec<String> {
    std::mem::take(&mut *SAID.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Writes everything unsaved beside the project's files, not over them.
/// Returns the folder if there was anything.
pub fn rescue(app: &App, session: &Session) -> Option<PathBuf> {
    let folder = app.project.root.join(RESCUED);
    let mut some = false;
    let mut keep = |name: &Path, text: &str| {
        let to = folder.join(name);
        let _ = std::fs::create_dir_all(to.parent()?);
        some |= std::fs::write(to, text).is_ok();
        Some(())
    };
    for (ix, b) in app.buffers.iter().enumerate().filter(|(_, b)| b.dirty) {
        // Whatever broke may be broken for this file only.
        let text = catch_unwind(AssertUnwindSafe(|| app.text(ix, Some(session))));
        if let (Ok(text), Ok(name)) = (text, b.path.strip_prefix(&app.project.root)) {
            keep(name, &text);
        }
    }
    if app.circuit_dirty() && let Some(text) = app.circuit.as_ref().and_then(|c| serde_json::to_string_pretty(c).ok()) {
        keep(Path::new(Circuit::FILE), &text);
    }
    if app.world_dirty() && let Some(scene) = app.world_scene() {
        keep(Path::new(solder_core::world::Scene::FILE), &scene.to_text());
    }
    for d in app.desk.docs.iter().filter(|d| d.dirty()) {
        if let Ok(name) = d.path.strip_prefix(&app.project.root) {
            keep(name, &d.ed.schematic().to_text());
        }
    }
    let ignore = app.project.root.join(".solder/.gitignore");
    if some && !ignore.exists() {
        let _ = std::fs::write(ignore, "*\n");
    }
    some.then_some(folder)
}

impl App {
    /// Tells about text that was rescued the last time.
    pub fn mention_rescued(&mut self) {
        if self.project.root.join(RESCUED).is_dir() {
            self.say(format!("Solder ended with unsaved text the last time. It is in {RESCUED}; delete that folder when you are done."), Tone::Warning);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_fit_the_terminal() {
        assert_eq!(depth("xterm-256color", "truecolor"), ColorDepth::TrueColor);
        assert_eq!(depth("xterm-kitty", ""), ColorDepth::TrueColor);
        assert_eq!(depth("dumb", ""), ColorDepth::Monochrome);
        if !cfg!(windows) {
            assert_eq!(depth("xterm-256color", ""), ColorDepth::Indexed);
            assert_eq!(depth("screen", ""), ColorDepth::Indexed);
        }
    }
}
