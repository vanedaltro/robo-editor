//! What the robot's pins do right now, for the board drawing, and the small
//! helper that lets the robot's own sketch tell.

use crate::workspace::{Workspace, difference};
use gpui::{App, Context, ParentElement as _, Styled as _, Window};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, WindowExt as _, v_flex};
use solder_core::clock::Instant;
use solder_core::disk;
use solder_core::live::{HELPER, HELPER_TEXT, Pins, add_helper, includes_helper, remove_helper};
use solder_core::project::{Kind, Project};
use solder_core::source::mask;
use std::collections::HashMap;
use std::ops::Range;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    Simulation,
    /// The helper in the robot's own sketch.
    Robot,
    /// The second ESP32.
    Instrument,
}

pub const ORIGINS: [Origin; 3] = [Origin::Simulation, Origin::Robot, Origin::Instrument];

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::Simulation => "simulation",
            Origin::Robot => "robot board",
            Origin::Instrument => "measuring board",
        }
    }
}

/// Reports come ten times a second or more, so a gap this long means something.
const FRESH: Duration = Duration::from_millis(700);
const GONE: Duration = Duration::from_millis(3000);
const BLINK: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Age {
    Fresh,
    /// How much of the colour is left.
    Fading(f32),
    Stale,
}

struct Report {
    pins: Pins,
    at: Instant,
}

#[derive(Default)]
pub struct LivePins {
    reports: HashMap<Origin, Report>,
    moved: HashMap<(Origin, u8), Instant>,
    /// `None` picks the best source there is.
    pub choice: Option<Origin>,
    /// Since when the simulation stands still. Its pins do not age until it goes on.
    held: Option<Instant>,
    /// The next tick draws once more, so the last state stays right.
    settled: bool,
    /// Copies of the helper's own file that go once the sketch is saved without it.
    unneeded: Vec<PathBuf>,
}

impl LivePins {
    pub fn take(&mut self, origin: Origin, pins: Pins, now: Instant) {
        let old = self.reports.get(&origin);
        for (gpio, p) in &pins {
            let turned = old.and_then(|r| r.pins.get(gpio)).is_some_and(|o| o.high != p.high);
            if p.moved || turned {
                self.moved.insert((origin, *gpio), now);
            }
        }
        self.reports.insert(origin, Report { pins, at: now });
        self.settled = false;
    }

    /// The simulation stops, or goes on as if no time had passed.
    pub fn hold(&mut self, still: bool, now: Instant) {
        match self.held {
            None if still => self.held = Some(now),
            Some(since) if !still => {
                let gap = now.saturating_duration_since(since);
                let moved = self.moved.iter_mut().filter(|(k, _)| k.0 == Origin::Simulation).map(|(_, t)| t);
                self.reports.get_mut(&Origin::Simulation).map(|r| &mut r.at).into_iter().chain(moved).for_each(|t| *t += gap);
                self.held = None;
            }
            _ => {}
        }
        self.settled = false;
    }

    /// The time by which the source ages.
    fn time(&self, origin: Origin, now: Instant) -> Instant {
        self.held.filter(|_| origin == Origin::Simulation).unwrap_or(now)
    }

    /// Whether these are pins of a program that stands still.
    pub fn stands(&self, origin: Origin) -> bool {
        origin == Origin::Simulation && self.held.is_some()
    }

    /// The source is gone, or its numbers mean something else now.
    pub fn forget(&mut self, origin: Origin) {
        self.reports.remove(&origin);
        self.moved.retain(|(o, _), _| *o != origin);
        self.settled = false;
    }

    pub fn clear(&mut self) {
        ORIGINS.into_iter().for_each(|o| self.forget(o));
        self.held = None;
        self.unneeded.clear();
    }

    fn age(&self, origin: Origin, now: Instant) -> Option<Age> {
        let old = self.time(origin, now).saturating_duration_since(self.reports.get(&origin)?.at);
        Some(match () {
            _ if old <= FRESH => Age::Fresh,
            _ if old < GONE => Age::Fading(1. - (old - FRESH).as_secs_f32() / (GONE - FRESH).as_secs_f32()),
            _ => Age::Stale,
        })
    }

    /// The source on the board drawing, with its pins and how old they are.
    pub fn shown(&self, now: Instant) -> Option<(Origin, &Pins, Age)> {
        let origin = self.choice.or_else(|| {
            let present = || ORIGINS.into_iter().filter(|o| self.reports.contains_key(o));
            present().find(|o| self.age(*o, now) != Some(Age::Stale)).or_else(|| present().max_by_key(|o| self.reports[o].at))
        })?;
        Some((origin, &self.reports.get(&origin)?.pins, self.age(origin, now)?))
    }

    pub fn blinks(&self, origin: Origin, gpio: u8, now: Instant) -> bool {
        self.moved.get(&(origin, gpio)).is_some_and(|t| self.time(origin, now).saturating_duration_since(*t) < BLINK)
    }

    /// Whether time alone changes the drawing.
    fn ages(&mut self, now: Instant) -> bool {
        let moving = ORIGINS.iter().any(|o| !self.stands(*o) && self.age(*o, now).is_some_and(|a| a != Age::Stale));
        let last = !moving && !self.settled;
        self.settled = !moving;
        moving || last
    }
}

/// What turns `old` into `new`, from the last place to the first. Small edits
/// keep breakpoints and the cursor where they are.
fn edits(old: &str, new: &str) -> Edits {
    let (a, b): (Vec<_>, Vec<_>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let (mut x, mut y, mut at, mut out) = (0, 0, 0, Vec::new());
    while x < a.len() || y < b.len() {
        if a.get(x) == b.get(y) {
            at += a[x].len();
            (x, y) = (x + 1, y + 1);
            continue;
        }
        // The nearest place where both go on with the same line, or else the end.
        let left = (a.len() - x, b.len() - y);
        let (gone, come) = (1..left.0 + left.1).flat_map(|n| (0..=n).map(move |i| (i, n - i)))
            .find(|(i, j)| a.get(x + i).is_some_and(|l| b.get(y + j) == Some(l))).unwrap_or(left);
        let (was, is) = (a[x..x + gone].concat(), b[y..y + come].concat());
        let (range, text) = difference(&was, &is);
        out.push((at + range.start..at + range.end, text.to_string()));
        at += was.len();
        (x, y) = (x + gone, y + come);
    }
    out.reverse();
    out
}

/// The files that change when the helper goes, with their new text. Fails with a
/// file that would still need `SolderPins.h` and not compile without it.
fn without_helper(files: &[(PathBuf, String)]) -> Result<Vec<(PathBuf, String)>, &Path> {
    files.iter().map(|(path, text)| {
        let new = remove_helper(text);
        let needs = mask(&new).contains("SolderPins.") || includes_helper(&new);
        if needs { Err(&**path) } else { Ok((new != *text).then(|| (path.clone(), new))) }
    }).filter_map(Result::transpose).collect()
}

type Edits = Vec<(Range<usize>, String)>;

/// Whether this is the helper's own file as Solder wrote it.
fn untouched(path: &Path) -> bool {
    disk::read_to_string(path).is_ok_and(|t| t == HELPER_TEXT)
}

fn is_header(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == HELPER)
}

/// The sketch, if the helper can work in this kind of project.
fn sketch(project: &Project) -> Result<PathBuf, &'static str> {
    if !matches!(project.kind, Kind::PlatformIo | Kind::Arduino) {
        return Err("The live pins helper is written for Arduino sketches. For this project, use the simulation or a second ESP32.");
    }
    // It reads the registers of an ESP32, whose pins have the numbers of the chip.
    if !project.board.chip.is_esp() || project.board.is_arduino() {
        return Err("The live pins helper is written for ESP32 boards whose pins go by GPIO numbers. For this board, use the simulation or a second ESP32.");
    }
    let main = project.main_file().filter(|p| p.extension().is_some_and(|e| e == "cpp" || e == "ino"));
    main.ok_or("There is no main.cpp or .ino file to add the helper to.")
}

impl Workspace {
    /// Draws blinks and fading, which no new report would.
    pub fn watch_live_pins(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.live.ages(Instant::now()) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether the sketch has the helper, and whether the helper's own file is missing.
    pub fn has_helper(&self, cx: &App) -> (bool, bool) {
        let Some(project) = self.project.as_ref().filter(|p| sketch(p).is_ok()) else { return (false, false) };
        let files = self.cpp_files(project, cx);
        let has = files.iter().any(|(p, t)| !is_header(p) && remove_helper(t) != *t);
        let needs = files.iter().any(|(p, t)| !is_header(p) && includes_helper(t));
        (has, needs && !files.iter().any(|(p, _)| is_header(p)))
    }

    /// Unsaved text wins over the file.
    fn text_of(&self, path: &Path, cx: &App) -> Option<String> {
        match self.tabs.iter().find(|t| t.path == path) {
            Some(t) => Some(t.text(cx)),
            None => disk::read_to_string(path).ok(),
        }
    }

    fn cpp_files(&self, project: &Project, cx: &App) -> Vec<(PathBuf, String)> {
        let files = project.sources().into_iter().filter(|(p, _)| p.extension().is_some_and(|e| e != "rs"));
        files.map(|(p, t)| (self.text_of(&p, cx).unwrap_or(t), p)).map(|(t, p)| (p, t)).collect()
    }

    /// Shows what adding or removing the helper changes, then does it.
    pub fn offer_helper(&mut self, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        let path = match sketch(project) {
            Ok(p) => p,
            Err(why) => return self.notify_error(why, window, cx),
        };
        // Each file that changes: its path, its text now and then.
        let mut files: Vec<(PathBuf, String, String)> = Vec::new();
        let mut headers = Vec::new();
        if add {
            let Some(old) = self.text_of(&path, cx) else { return self.notify_error("Cannot read the sketch.", window, cx) };
            let header = path.with_file_name(HELPER);
            let on_disk = disk::read_to_string(&header).ok();
            match add_helper(&old) {
                Err(why) => return self.notify_error(why, window, cx),
                Ok(_) if on_disk.as_ref().is_some_and(|t| !t.contains("Written by Solder")) => {
                    return self.notify_error(format!("There is already another file named {HELPER}. Rename it first."), window, cx);
                }
                Ok(None) if on_disk.is_some() => {
                    return window.push_notification(Notification::info("The helper is already in the sketch. Upload it and connect to see the pins."), cx);
                }
                Ok(new) => files.extend(new.map(|n| (path.clone(), old, n))),
            }
            headers.push(header);
        } else {
            let (own, all): (Vec<_>, Vec<_>) = self.cpp_files(project, cx).into_iter().partition(|(p, _)| is_header(p));
            match without_helper(&all) {
                Err(p) => {
                    let name = p.strip_prefix(&project.root).unwrap_or(p).display();
                    let why = format!("{name} uses the live pins helper in its own way, so nothing was changed. Remove the lines with SolderPins there by hand, then try again.");
                    return self.notify_error(why, window, cx);
                }
                Ok(new) => files.extend(new.into_iter().filter_map(|(p, n)| {
                    let old = all.iter().find(|f| f.0 == p)?.1.clone();
                    Some((p, old, n))
                })),
            }
            // Only an untouched copy goes, which can be written again at any time.
            headers.extend(own.into_iter().filter(|(p, _)| untouched(p)).map(|(p, _)| p));
        }
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut lines = Vec::new();
        let mut changes = Vec::new();
        for (path, old, new) in files {
            let edits = edits(&old, &new);
            for (range, text) in edits.iter().rev() {
                let line = old[..range.start].matches('\n').count() + 1;
                let both = [('-', &old[range.clone()]), ('+', text)];
                lines.extend(both.into_iter().filter(|(_, t)| !t.is_empty()).map(|(sign, t)| format!("{sign} {}:{line} {}", name(&path), t.trim())));
            }
            changes.push((path, old, edits));
        }
        for h in &headers {
            let beside = h.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy();
            lines.push(if add { format!("+ new file {beside}/{HELPER}") } else { format!("- file {beside}/{HELPER}, when you save") });
        }
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (weak, headers, changes) = (weak.clone(), headers.clone(), changes.clone());
            let muted = cx.theme().muted_foreground;
            let about = if add {
                "Your board will then report its pins over Serial, about 10 times a second. The helper only reads pins. Solder keeps the reports out of the monitor and the plot; other serial programs would show them as odd characters."
            } else {
                "Your board stops reporting its pins after the next upload."
            };
            dialog
                .confirm()
                .title(if add { "Add live pins to the sketch?" } else { "Remove live pins from the sketch?" })
                .description(v_flex().gap_3()
                    .child(about)
                    .child(v_flex().p_2().gap_1().rounded(cx.theme().radius).bg(cx.theme().muted).font_family(crate::theme::MONO).text_xs()
                        .children(lines.iter().map(|l| gpui::div().child(l.clone()))))
                    .child(gpui::div().text_xs().text_color(muted).child(if add { "The change to the sketch can be undone in the editor. Upload it afterwards, then connect." } else { "The change to the sketch can be undone in the editor." })))
                .ok_text(if add { "Add" } else { "Remove" })
                .cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.change_helper(add, &headers, &changes, window, cx));
                    true
                })
        });
    }

    fn change_helper(&mut self, add: bool, headers: &[PathBuf], changes: &[(PathBuf, String, Edits)], window: &mut Window, cx: &mut Context<Self>) {
        if changes.iter().any(|(path, old, _)| self.text_of(path, cx).as_ref() != Some(old)) {
            return self.notify_error("The sketch changed in the meantime. Try again.", window, cx);
        }
        // The file on disk needs it until the change is saved.
        self.live.unneeded = if add { Vec::new() } else { headers.to_vec() };
        if add && let Some(e) = headers.iter().find_map(|h| disk::write(h, HELPER_TEXT).err()) {
            return self.notify_error(format!("Cannot write {HELPER}: {e}"), window, cx);
        }
        for (path, _, edits) in changes {
            self.edit_sketch(path, edits, window, cx);
        }
        self.refresh_tree(cx);
    }

    /// After a save: the helper's own file goes once nothing includes it, neither
    /// on disk nor in an editor, where an undo may have brought it back.
    pub fn drop_helper_file(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.as_ref().filter(|_| !self.live.unneeded.is_empty()) else { return };
        let (saved, shown) = (project.sources(), self.cpp_files(project, cx));
        if saved.iter().chain(&shown).any(|(p, t)| !is_header(p) && includes_helper(t)) {
            return;
        }
        for h in std::mem::take(&mut self.live.unneeded).into_iter().filter(|h| untouched(h)) {
            let _ = disk::remove_file(h);
        }
        self.refresh_tree(cx);
    }

    /// Writes the helper's own file again, beside a file that includes it.
    pub fn restore_helper_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        let files = self.cpp_files(project, cx);
        let Some((path, _)) = files.iter().find(|(p, t)| !is_header(p) && includes_helper(t)) else { return };
        let written = disk::File::create_new(path.with_file_name(HELPER)).and_then(|mut f| f.write_all(HELPER_TEXT.as_bytes()));
        if let Err(e) = written {
            return self.notify_error(format!("Cannot write {HELPER}: {e}"), window, cx);
        }
        self.live.unneeded.clear();
        self.refresh_tree(cx);
    }

    /// Makes ordinary, undoable edits.
    fn edit_sketch(&mut self, path: &Path, changes: &Edits, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(path, None, window, cx);
        let Some(editor) = self.tabs.iter().find(|t| t.path == path).map(|t| t.editor.clone()) else { return };
        editor.update(cx, |e, cx| {
            for (range, text) in changes {
                e.set_selected_range(range.clone(), cx);
                e.replace(text.clone(), window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::live::Pin;

    fn pins(high: bool, moved: bool) -> Pins {
        Pins::from([(4, Pin { high, moved, ..Pin::default() })])
    }

    #[test]
    fn values_fade_and_then_count_as_stale_when_reports_stop() {
        let (mut l, t) = (LivePins::default(), Instant::now());
        assert!(l.shown(t).is_none());
        l.take(Origin::Robot, pins(true, false), t);
        let age = |l: &LivePins, ms| l.shown(t + Duration::from_millis(ms)).unwrap().2;
        assert_eq!(age(&l, 500), Age::Fresh);
        assert!(matches!(age(&l, 1850), Age::Fading(x) if (x - 0.5).abs() < 0.01));
        assert_eq!(age(&l, 3000), Age::Stale);
        assert!(l.ages(t + Duration::from_millis(2900)));
        assert!(l.ages(t + GONE), "the change to stale is drawn");
        assert!(!l.ages(t + GONE * 2), "and then nothing moves");
    }

    #[test]
    fn pins_of_a_paused_simulation_do_not_age() {
        let (mut l, t) = (LivePins::default(), Instant::now());
        l.take(Origin::Simulation, pins(true, true), t);
        l.take(Origin::Robot, pins(true, false), t);
        l.hold(true, t);
        assert!(l.stands(Origin::Simulation) && l.blinks(Origin::Simulation, 4, t + GONE * 2));
        l.choice = Some(Origin::Robot);
        assert_eq!(l.shown(t + GONE * 2).unwrap().2, Age::Stale, "only the simulation stands still");
        l.choice = Some(Origin::Simulation);
        assert_eq!(l.shown(t + GONE * 2).unwrap().2, Age::Fresh);
        l.hold(false, t + GONE * 2);
        assert_eq!(l.shown(t + GONE * 2 + FRESH).unwrap().2, Age::Fresh);
        assert!(!l.blinks(Origin::Simulation, 4, t + GONE * 2 + FRESH));
    }

    #[test]
    fn a_fresh_source_wins_and_a_chosen_one_always_does() {
        let (mut l, t) = (LivePins::default(), Instant::now());
        l.take(Origin::Simulation, pins(true, false), t);
        l.take(Origin::Robot, pins(false, false), t + GONE);
        let shown = |l: &LivePins, at| l.shown(at).map(|s| s.0);
        assert_eq!(shown(&l, t + GONE), Some(Origin::Robot));
        l.choice = Some(Origin::Simulation);
        assert_eq!(shown(&l, t + GONE), Some(Origin::Simulation));
        l.choice = Some(Origin::Instrument);
        assert_eq!(shown(&l, t + GONE), None, "never another source under its name");
    }

    #[test]
    fn a_pin_blinks_shortly_when_it_moved_even_if_it_is_back() {
        let (mut l, t) = (LivePins::default(), Instant::now());
        l.take(Origin::Robot, pins(false, false), t);
        assert!(!l.blinks(Origin::Robot, 4, t));
        l.take(Origin::Robot, pins(false, true), t);
        assert!(l.blinks(Origin::Robot, 4, t) && !l.blinks(Origin::Robot, 4, t + BLINK));
        l.take(Origin::Simulation, pins(false, false), t);
        l.take(Origin::Simulation, pins(true, false), t);
        assert!(l.blinks(Origin::Simulation, 4, t), "a source that cannot tell is compared with its last report");
    }

    #[test]
    fn the_helper_is_added_and_removed_as_small_edits() {
        for nl in ["\n", "\r\n"] {
            let old = "#include <Arduino.h>\n\nvoid setup() {\n  Serial.begin(115200);\n  pinMode(4, OUTPUT);\n}".replace('\n', nl);
            let new = add_helper(&old).unwrap().unwrap();
            for (from, to) in [(&old, &new), (&new, &old)] {
                let (changes, mut text) = (edits(from, to), from.clone());
                assert_eq!(changes.len(), 2);
                changes.iter().for_each(|(r, t)| text.replace_range(r.clone(), t));
                assert_eq!(&text, to);
            }
        }
    }

    #[test]
    fn edits_give_the_new_text_also_when_only_a_part_of_a_line_changes() {
        let one = "#include <Arduino.h>\n\nvoid setup() {\n  Serial.begin(115200); delay(200);\n  pinMode(4, OUTPUT);\n}\n\nvoid loop() {\n}\n";
        let flat = "void setup() { Serial.begin(9600); pinMode(4, OUTPUT); }\nvoid loop() {}";
        let mut pairs: Vec<(String, String)> = [one, flat].map(|t| (t.to_string(), add_helper(t).unwrap().unwrap())).into();
        // The call on a line of its own, joined with the next, as an earlier version left it.
        pairs.push(("a();\n\n  b(); c();\n\nü();".into(), "a(); c();\n\nü();\n\nx".into()));
        pairs.push((String::new(), "a\n".into()));
        for (old, new) in &pairs {
            for (from, to) in [(old, new), (new, old)] {
                let (changes, mut text) = (edits(from, to), from.clone());
                changes.iter().for_each(|(r, t)| text.replace_range(r.clone(), t));
                assert_eq!(&text, to);
            }
        }
        let (sketch, with) = &pairs[0];
        assert_eq!(edits(with, sketch).iter().map(|(r, t)| (with[r.clone()].trim(), &t[..])).collect::<Vec<_>>(),
            [("SolderPins.begin();", ""), ("#include \"SolderPins.h\"", "")], "nothing else is touched");
    }

    #[test]
    fn a_file_that_still_needs_the_helper_keeps_all_of_it() {
        let file = |name: &str, text: &str| (PathBuf::from(name), text.to_string());
        let plain = "#include <Arduino.h>\nvoid setup() {\n  Serial.begin(9600);\n}\n";
        let ours = file("main.cpp", &add_helper(plain).unwrap().unwrap());
        assert_eq!(without_helper(&[ours.clone(), file("a.cpp", "int a;")]), Ok(vec![file("main.cpp", plain)]));
        for own in ["#include \"SolderPins.h\"\nvoid f() { if (debug) SolderPins.begin(); }", "void f() { SolderPins.report(); }", "#include <SolderPins.h>"] {
            assert_eq!(without_helper(&[ours.clone(), file("a.cpp", own)]), Err(Path::new("a.cpp")), "{own}");
        }
    }
}
