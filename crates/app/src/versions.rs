//! The History tab: what changed since the last version, keeping one, and going back.
//! Git runs on another thread, and only once the tab was opened.

use crate::log::{Log, Tone};
use crate::workspace::*;
use gpui::{AppContext as _, Context, Entity, PromptLevel, Task, Window};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use gpui_component::notification::Notification;
use solder_core::versions::{Change, Version, Versions, What};
use std::collections::HashSet;
use std::path::PathBuf;

/// What the lines at the right are of.
#[derive(Clone, PartialEq)]
pub enum Shown {
    Change(Change),
    Version(Version),
}

#[derive(Default)]
pub struct History {
    /// None before the first look, or if no versions are kept.
    pub repo: Option<Versions>,
    pub looked: bool,
    pub busy: bool,
    pub changes: Vec<Change>,
    /// Changes that are not to be in the next version.
    pub left_out: HashSet<PathBuf>,
    pub versions: Vec<Version>,
    pub shown: Option<Shown>,
    pub lines: Option<Log>,
    pub trouble: Option<String>,
    pub about: Option<Entity<InputState>>,
    work: Option<Task<()>>,
    reading: Option<Task<()>>,
}

impl History {
    pub fn chosen(&self) -> Vec<Change> {
        self.changes.iter().filter(|c| !self.left_out.contains(&c.path)).cloned().collect()
    }
}

/// How long ago, in one unit.
pub fn ago(seconds: i64) -> String {
    let (n, unit) = match seconds {
        ..60 => return "just now".into(),
        ..3600 => (seconds / 60, "minute"),
        ..86_400 => (seconds / 3600, "hour"),
        ..2_592_000 => (seconds / 86_400, "day"),
        ..31_536_000 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn tone(line: &str) -> Tone {
    match line.as_bytes().first() {
        Some(b'+') => Tone::Success,
        Some(b'-') => Tone::Error,
        Some(b'@') => Tone::Command,
        _ => Tone::Plain,
    }
}

/// As many as a log holds without dropping its first ones.
const LINES: usize = 4000;

type Found = (Option<Versions>, Vec<Change>, Vec<Version>);

fn look(root: PathBuf) -> Result<Found, String> {
    let Some(repo) = Versions::open(&root)? else { return Ok((None, Vec::new(), Vec::new())) };
    let (changes, versions) = (repo.changes()?, repo.list()?);
    Ok((Some(repo), changes, versions))
}

impl Workspace {
    pub fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = BottomTab::History;
        if self.history.about.is_none() {
            self.history.about = Some(cx.new(|cx| InputState::new(window, cx).placeholder("What did you change?")));
        }
        self.look_at_history(window, cx);
        cx.notify();
    }

    /// After saving, and when the window comes back, if the tab is in view.
    pub fn refresh_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom == BottomTab::History {
            self.look_at_history(window, cx);
        }
    }

    fn look_at_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git(window, cx, |_| Ok(()), |_, _, _| {});
    }

    /// Does something with git, then reads the state of the project again.
    fn git(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(PathBuf) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if self.history.busy {
            return;
        }
        self.history.busy = true;
        let here = root.clone();
        let job = cx.background_spawn(async move {
            let done = work(root.clone());
            (done, look(root))
        });
        self.history.work = Some(cx.spawn_in(window, async move |this, cx| {
            let (done, found) = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.history.busy = false;
                if this.project.as_ref().is_none_or(|p| p.root != here) {
                    return;
                }
                let h = &mut this.history;
                h.looked = true;
                h.trouble = None;
                match found {
                    Ok((repo, changes, versions)) => {
                        h.left_out.retain(|p| changes.iter().any(|c| c.path == *p));
                        (h.repo, h.changes, h.versions) = (repo, changes, versions);
                    }
                    Err(e) => h.trouble = Some(e),
                }
                match done {
                    Ok(()) => then(this, window, cx),
                    Err(e) => this.notify_error(e, window, cx),
                }
                // The lines are of a file that may have changed again, or is in a version now.
                let again = match this.history.shown.clone() {
                    Some(Shown::Change(c)) => this.history.changes.iter().find(|x| x.path == c.path).cloned().map(Shown::Change),
                    other => other,
                };
                this.show_lines(again, cx);
            });
        }));
        cx.notify();
    }

    pub fn show_lines(&mut self, what: Option<Shown>, cx: &mut Context<Self>) {
        self.history.shown = what.clone();
        let (Some(what), Some(repo)) = (what, self.history.repo.clone()) else {
            self.history.lines = None;
            self.history.reading = None;
            return cx.notify();
        };
        let job = cx.background_spawn(async move {
            match &what {
                Shown::Change(c) => repo.difference(c),
                Shown::Version(v) => repo.about(v),
            }
        });
        self.history.reading = Some(cx.spawn(async move |this, cx| {
            let said = job.await;
            let _ = this.update(cx, |this, cx| {
                let mut log = Log::from_top();
                match said {
                    Ok(text) => text.lines().take(LINES).for_each(|l| log.push(l.to_string(), tone(l))),
                    Err(e) => log.push(e, Tone::Error),
                }
                this.history.lines = Some(log);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn begin_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git(window, cx, |root| Versions::begin(&root).map(drop), |this, _, cx| this.refresh_tree(cx));
    }

    /// Keeps the chosen changes as a version, with what is not saved yet.
    pub fn keep_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(repo), Some(input)) = (self.history.repo.clone(), self.history.about.clone()) else { return };
        if self.history.busy || !self.save_all(window, cx) {
            return;
        }
        let about = input.read(cx).value().to_string();
        let left_out = self.history.left_out.clone();
        self.git(
            window,
            cx,
            move |_| {
                // Saving may have changed more files than the list shows.
                let chosen: Vec<_> = repo.changes()?.into_iter().filter(|c| !left_out.contains(&c.path)).collect();
                repo.keep(&about, &chosen)
            },
            move |_, window, cx| {
                input.update(cx, |i, cx| i.set_value("", window, cx));
                window.push_notification(Notification::success("This version is kept."), cx);
            },
        );
    }

    /// Asks, then brings the files of a version back.
    pub fn go_back_to(&mut self, version: Version, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|t| t.dirty) || !self.history.changes.is_empty() {
            return self.notify_error("Some changes are in no version yet, and would be lost. Keep them as a version first.", window, cx);
        }
        let message = format!("Go back to \"{}\"?", version.about);
        let detail = "The project's files become as they were then. Later versions stay in the list, so you can return to them.";
        let answer = window.prompt(PromptLevel::Info, &message, Some(detail), &["Go back", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(repo) = this.history.repo.clone() else { return };
                this.git(window, cx, move |_| repo.go_back(&version), |this, window, cx| {
                    this.close_missing(window, cx);
                    this.take_in_changes(true, window, cx);
                    window.push_notification(Notification::success("The files are as they were then. Keep that as a new version, or go on from here."), cx);
                });
            });
        })
        .detach();
    }

    pub fn leave_out(&mut self, change: &Change, cx: &mut Context<Self>) {
        if !self.history.left_out.remove(&change.path) {
            self.history.left_out.insert(change.path.clone());
        }
        cx.notify();
    }

    pub fn open_change(&mut self, change: &Change, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.project.as_ref().filter(|_| change.what != What::Deleted) {
            let path = p.root.join(&change.path);
            self.open_file(&path, None, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_told_in_one_unit() {
        let said: Vec<_> = [-5, 59, 60, 7200, 86_400, 40 * 86_400, 800 * 86_400].map(ago).into();
        assert_eq!(said, ["just now", "just now", "1 minute ago", "2 hours ago", "1 day ago", "1 month ago", "2 years ago"]);
    }

    #[test]
    fn what_is_left_out_is_not_chosen() {
        let c = |p: &str| Change { path: p.into(), what: What::New };
        let h = History { changes: vec![c("a"), c("b")], left_out: HashSet::from(["a".into()]), ..Default::default() };
        assert_eq!(h.chosen(), [c("b")]);
    }
}
