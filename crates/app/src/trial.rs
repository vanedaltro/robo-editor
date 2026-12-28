//! Tests of the robot and the search for its best settings, in the panel below.

#[cfg(not(target_family = "wasm"))]
use crate::{log::Tone, session::Task};
use crate::workspace::{BottomTab, Workspace};
use gpui::{Context, Window};
use solder_core::agent::Cancel;
use solder_core::disk;
use solder_core::trial::report::{self, Mark};
use solder_core::trial::{self, Aim, Bench, Code, Suite, Work};
use solder_core::tune::Param;
use std::path::PathBuf;

/// What the last runs found.
pub struct Found {
    pub results: Vec<report::Result>,
    pub search: Option<Search>,
    pub weak: Option<Weakness>,
}

/// What the robot cannot do without.
pub struct Weakness {
    pub verdict: (Mark, String),
    pub found: trial::weak::Found,
}

pub struct Search {
    pub most: bool,
    /// Whether each setting passed, and what the goal was.
    pub tries: Vec<(bool, Option<f64>)>,
    pub best: usize,
    /// Its values that differ from the code.
    pub changes: Vec<(Param, f64)>,
    pub words: Vec<(Mark, String)>,
}

pub struct Running {
    pub aim: Aim,
    pub done: usize,
    pub total: usize,
    cancel: Cancel,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

#[derive(Default)]
pub struct Trials {
    pub suite: Option<Result<Suite, String>>,
    pub running: Option<Running>,
    pub found: Option<Found>,
    pub trouble: Option<String>,
    epoch: usize,
}

impl Trials {
    /// For a project that closes.
    pub fn forget(&mut self) {
        *self = Self { epoch: self.epoch + 1, ..Self::default() };
    }
}

fn digest(work: &Work, aim: Aim) -> Option<Found> {
    // Among failures there is no best one: the first try is the whole robot.
    let best = work.best().filter(|_| aim == Aim::Tune).unwrap_or(0);
    let shown = work.tried.get(best).filter(|t| t.tried())?;
    let search = (aim == Aim::Tune).then(|| Search {
        most: work.goal().is_some_and(|g| g.starts_with("most")),
        tries: work.tried.iter().filter(|t| t.tried()).map(|t| (t.passed(), t.goal)).collect(),
        best,
        changes: if shown.passed() { work.changes(best).into_iter().map(|(p, v)| (p.clone(), v)).collect() } else { Vec::new() },
        words: report::found(work),
    });
    let weak = (aim == Aim::Weak).then(|| {
        let found = trial::weak::found(work);
        Weakness { verdict: trial::weak::verdict(work, &found), found }
    });
    Some(Found { results: report::results(work, shown), search, weak })
}

impl Workspace {
    pub fn load_trials(&mut self) {
        self.trials.suite = self.project.as_ref().and_then(|p| Suite::load(&p.root));
    }

    pub fn open_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if self.make_tests(window, cx) {
            self.open_file(&root.join(Suite::FILE), None, window, cx);
        }
    }

    /// Writes a first tests.json where there is none. Returns whether there is one now.
    fn make_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = &self.project else { return false };
        let file = p.root.join(Suite::FILE);
        if !disk::is_file(&file) {
            let params: Vec<Param> = self.knobs.iter().map(|k| k.param.clone()).collect();
            let drives = self.arena.read(cx).scene().is_some_and(|s| !s.robot.wheels.is_empty());
            let suite = Suite::first(&self.bench.circuit, drives, &params);
            if let Err(e) = disk::write(&file, suite.to_text()) {
                self.notify_error(format!("Cannot write tests.json: {e}"), window, cx);
                return false;
            }
            self.refresh_tree(cx);
        }
        self.load_trials();
        true
    }

    pub fn stop_trials(&mut self, cx: &mut Context<Self>) {
        self.trials.running = None;
        self.trials.epoch += 1;
        cx.notify();
    }

    /// Starts the tests, or the search for better values.
    pub fn try_robot(&mut self, aim: Aim, window: &mut Window, cx: &mut Context<Self>) {
        if self.trials.running.is_some() || self.busy() || !self.save_all(window, cx) || !self.make_tests(window, cx) {
            return;
        }
        self.bottom = BottomTab::Tests;
        (self.trials.found, self.trials.trouble) = (None, None);
        let Some(p) = self.project.clone() else { return };
        let scene = self.arena.read(cx).scene().cloned();
        match Bench::quickly(&p, self.bench.circuit.clone(), scene) {
            Ok(bench) => self.start_trials(bench, aim, cx),
            Err(why) if aim != Aim::Test || crate::DEMO => {
                self.trials.trouble = Some(format!("The quick simulator cannot run this program: {why}"));
                cx.notify();
            }
            // Compiled, and then in real time.
            #[cfg(target_family = "wasm")]
            Err(_) => {}
            #[cfg(not(target_family = "wasm"))]
            Err(why) => {
                self.session.output.clear();
                self.session.output.push(format!("The quick simulator cannot run this program ({why}), so the tests run in real time."), Tone::Hint);
                match solder_core::sim::plan(&p) {
                    Ok(plan) => self.run_job(Task::Test(plan.program), plan.steps, plan.dir, window, cx),
                    Err(solder_core::sim::Unavailable::Missing(m)) => self.trials.trouble = Some(format!("{} is not installed. {}", m.tool, m.install)),
                    Err(solder_core::sim::Unavailable::Other(why)) => self.trials.trouble = Some(why),
                }
            }
        }
        cx.notify();
    }

    /// The tests with a program that was compiled for them.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub fn test_compiled(&mut self, program: PathBuf, cx: &mut Context<Self>) {
        let Some(p) = self.project.clone() else { return };
        let bench = Bench::new(&p, self.bench.circuit.clone(), self.arena.read(cx).scene().cloned(), Code::Real(program));
        self.start_trials(bench, Aim::Test, cx);
    }

    fn start_trials(&mut self, bench: Bench, aim: Aim, cx: &mut Context<Self>) {
        let (Some(p), Some(suite)) = (&self.project, self.trials.suite.clone()) else { return };
        let work = suite.and_then(|suite| {
            match aim {
                Aim::Test => return Ok(Work::tests(bench, suite)),
                Aim::Weak => return Work::weak(bench, suite),
                Aim::Tune => {}
            }
            let only = suite.tune.as_ref().map(|t| t.values.clone()).unwrap_or_default();
            Work::search(bench, suite, trial::params(&p.sources(), &only)?)
        });
        let work = match work {
            Ok(w) => w,
            Err(e) => {
                self.trials.trouble = Some(e);
                return cx.notify();
            }
        };
        self.trials.epoch += 1;
        let cancel = Cancel::default();
        self.trials.running = Some(Running { aim, done: 0, total: work.total(), cancel: cancel.clone() });
        self.carry_out(work, aim, cancel, cx);
        cx.notify();
    }

    /// On threads of its own.
    #[cfg(not(target_family = "wasm"))]
    fn carry_out(&mut self, mut work: Work, aim: Aim, cancel: Cancel, cx: &mut Context<Self>) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (epoch, done) = (self.trials.epoch, Arc::new(AtomicUsize::new(0)));
        let count = done.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let result = trial::drive(&mut work, trial::threads(), &|| cancel.is_set(), &|n| {
                count.fetch_max(n, Ordering::SeqCst);
            });
            let _ = tx.send(result.map(|()| digest(&work, aim)));
        });
        cx.spawn(async move |this, cx| {
            let mut rx = rx;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                let result = rx.try_recv();
                let on = this.update(cx, |this, cx| {
                    if this.trials.epoch != epoch {
                        return false;
                    }
                    if let Some(r) = &mut this.trials.running {
                        r.done = done.load(Ordering::SeqCst);
                    }
                    match result {
                        Ok(None) => {}
                        Ok(Some(r)) => this.trials_over(r, cx),
                        Err(_) => this.trials_over(Err("The runs ended by themselves.".into()), cx),
                    }
                    cx.notify();
                    this.trials.running.is_some()
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Between two drawings, because a page has no threads for it.
    #[cfg(target_family = "wasm")]
    fn carry_out(&mut self, work: Work, aim: Aim, _: Cancel, cx: &mut Context<Self>) {
        let epoch = self.trials.epoch;
        cx.spawn(async move |this, cx| {
            let mut alone = trial::Alone::new(work);
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(4)).await;
                let result = alone.go(std::time::Duration::from_millis(12));
                let on = this.update(cx, |this, cx| {
                    if this.trials.epoch != epoch {
                        return false;
                    }
                    if let Some(r) = &mut this.trials.running {
                        r.done = alone.done();
                    }
                    match result {
                        Ok(false) => {}
                        Ok(true) => this.trials_over(Ok(digest(&alone.work, aim)), cx),
                        Err(e) => this.trials_over(Err(e), cx),
                    }
                    cx.notify();
                    this.trials.running.is_some()
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn trials_over(&mut self, result: Result<Option<Found>, String>, cx: &mut Context<Self>) {
        self.trials.running = None;
        match result {
            Ok(found) => self.trials.found = found,
            Err(e) => self.trials.trouble = Some(e),
        }
        cx.notify();
    }

    /// Writes the values that the search found into the code, as edits that undo takes back.
    pub fn write_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.trials.found.as_ref().and_then(|f| f.search.as_ref()) else { return };
        for (p, v) in search.changes.clone() {
            let found = self.knobs.iter_mut().position(|k| k.param.name == p.name && k.param.path == p.path && k.param.line.abs_diff(p.line) < 200);
            let Some(ix) = found else {
                self.notify_error(format!("{} is no longer in the code.", p.name), window, cx);
                continue;
            };
            let k = &mut self.knobs[ix];
            k.live = v;
            k.slider.update(cx, |s, cx| s.set_value(v as f32, window, cx));
            // Also into a simulation or a board that runs.
            let command = p.command(v);
            self.send_tuning(&command);
            self.write_knob(ix, window, cx);
        }
        if let Some(s) = self.trials.found.as_mut().and_then(|f| f.search.as_mut()) {
            s.changes.clear();
        }
        cx.notify();
    }
}
