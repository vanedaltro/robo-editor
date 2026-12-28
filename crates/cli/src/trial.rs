//! Tests of the robot and the search for its best settings: as commands, and in the panel.

use crate::app::{App, Incoming, Panel, Tone};
use crate::{batch, world};
use anyhow::{Result, bail};
use solder_core::agent::Cancel;
use solder_core::circuit::Circuit;
use solder_core::project::Project;
use solder_core::toolchain::{self, Interrupts};
use solder_core::trial::report::{Mark, found, tell};
use solder_core::trial::{self, Aim, Bench, Code, Suite, Tuning, Work, drive, threads};
use solder_core::tune::{self, Param};
use termite::Session;
use std::io::{IsTerminal as _, Write as _};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NONE: &str = "This project has no tests.json. `solder-cli test --new` makes a first one for it";

pub fn test(project: &Project, new: bool, only: &[String]) -> Result<bool> {
    if new {
        return make(project);
    }
    let mut suite = suite(project)?;
    if let Some(gone) = only.iter().find(|n| !suite.tests.iter().any(|t| t.name == **n)) {
        bail!("there is no test called \"{gone}\". There are: {}", suite.tests.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", "));
    }
    suite.tests.retain(|t| only.is_empty() || only.contains(&t.name));
    if suite.tests.is_empty() {
        bail!("tests.json has no tests");
    }
    let Some(bench) = bench(project)? else { return Ok(false) };
    let mut work = Work::tests(bench, suite);
    run(&mut work, "Test run")?;
    let all = &work.tried[0];
    for (_, line) in tell(&work, all) {
        println!("{line}");
    }
    Ok(all.passed())
}

/// Nothing if the program does not compile, which was told then.
fn bench(project: &Project) -> Result<Option<Bench>> {
    let circuit = Circuit::load(&project.root, project.board)?;
    let scene = world::of(project, &circuit)?;
    Ok(Some(match Bench::quickly(project, circuit.clone(), scene.clone()) {
        Ok(b) => b,
        Err(why) => {
            eprintln!("The quick simulator cannot run this program ({why}), so the tests run in real time.");
            let Some(program) = batch::prepare(project)? else { return Ok(None) };
            Bench::new(project, circuit, scene, Code::Real(program))
        }
    }))
}

/// Weak spots are what it looks for, so finding some is no failure.
pub fn weak_spots(project: &Project) -> Result<bool> {
    let suite = suite(project)?;
    let Some(bench) = bench(project)? else { return Ok(false) };
    let mut work = Work::weak(bench, suite).map_err(anyhow::Error::msg)?;
    run(&mut work, "Failure")?;
    trial::weak::tell(&work).iter().for_each(|(_, l)| println!("{l}"));
    Ok(work.tried[0].passed())
}

fn suite(project: &Project) -> Result<Suite> {
    match Suite::load(&project.root) {
        Some(s) => s.map_err(anyhow::Error::msg),
        None => bail!(NONE),
    }
}

fn first(project: &Project) -> Result<Suite> {
    let circuit = Circuit::load(&project.root, project.board)?;
    let scene = world::of(project, &circuit)?;
    let params = trial::params(&project.sources(), &[]).unwrap_or_default();
    Ok(Suite::first(&circuit, scene.is_some_and(|s| !s.robot.wheels.is_empty()), &params))
}

fn make(project: &Project) -> Result<bool> {
    let file = project.root.join(Suite::FILE);
    if file.exists() {
        bail!("this project has tests already, in {}", Suite::FILE);
    }
    let suite = first(project)?;
    std::fs::write(&file, suite.to_text())?;
    println!("Made {} with the test \"{}\". Change its rules to what your robot has to do.", Suite::FILE, suite.tests[0].name);
    Ok(true)
}

/// Shows how far it is where somebody watches.
fn run(work: &mut Work, what: &str) -> Result<()> {
    let _held = Interrupts::catch();
    let watched = std::io::stderr().is_terminal();
    let total = work.total();
    let last = Mutex::new(Instant::now());
    let told = |n: usize| {
        let Ok(mut last) = last.lock() else { return };
        if watched && last.elapsed() > Duration::from_millis(100) {
            *last = Instant::now();
            let _ = write!(std::io::stderr(), "\r{what} {n} of {total} ");
        }
    };
    let result = drive(work, threads(), &|| toolchain::interrupted().is_some(), &told);
    if watched {
        let _ = write!(std::io::stderr(), "\r{:60}\r", "");
    }
    result.map_err(anyhow::Error::msg)?;
    // A search keeps what it has. Half a test says nothing.
    if toolchain::interrupted().is_some() && work.goal().is_none() {
        return Err(batch::Interrupted("Stopped.".into()).into());
    }
    Ok(())
}

pub fn tune(project: &Project, goal: Option<String>, tries: Option<usize>, values: Vec<String>, write: bool) -> Result<bool> {
    let mut suite = suite(project)?;
    if let Some(goal) = goal {
        let old = suite.tune.take();
        suite.tune = Some(Tuning { goal, ..old.unwrap_or_else(|| Tuning { goal: String::new(), tries: 100, values: Vec::new(), extra: Default::default() }) });
    }
    if let Some(t) = &mut suite.tune {
        t.tries = tries.unwrap_or(t.tries);
        if !values.is_empty() {
            t.values = values;
        }
    }
    // The same rules as for the file.
    let suite = Suite::from_text(&suite.to_text()).map_err(anyhow::Error::msg)?;
    let mut work = search(project, suite).map_err(anyhow::Error::msg)?;
    run(&mut work, "Run")?;
    found(&work).iter().for_each(|(_, l)| println!("{l}"));
    let Some(best) = work.best() else { return Ok(false) };
    if !work.tried[best].passed() {
        return Ok(false);
    }
    let changes = work.changes(best);
    if changes.is_empty() {
        return Ok(true);
    }
    if !write {
        println!("Nothing was written. With --write these values go into the code.");
        return Ok(true);
    }
    for (p, v) in changes {
        let text = std::fs::read_to_string(&p.path)?;
        let Some((range, new)) = tune::write_back(&text, &p.name, p.line, v) else { bail!("{} is no longer in the code", p.name) };
        let mut after = text.clone();
        after.replace_range(range, &new);
        std::fs::write(&p.path, after)?;
        println!("Wrote {} = {new} to {}.", p.name, p.path.strip_prefix(&project.root).unwrap_or(&p.path).display());
    }
    Ok(true)
}

fn search(project: &Project, suite: Suite) -> Result<Work, String> {
    let only = suite.tune.as_ref().map(|t| t.values.clone()).unwrap_or_default();
    let params = trial::params(&project.sources(), &only)?;
    let circuit = Circuit::load(&project.root, project.board).map_err(|e| format!("{e:#}"))?;
    let scene = world::of(project, &circuit).map_err(|e| format!("{e:#}"))?;
    let bench = Bench::quickly(project, circuit, scene).map_err(|why| format!("A search needs the quick simulator, which cannot run this program: {why}"))?;
    Work::search(bench, suite, params)
}

/// From the thread that runs them.
pub enum Said {
    Runs(usize, usize),
    /// Lines for the panel, and the values that a search found.
    Matched(Result<solder_core::reality::Found, String>),
    Done(Result<(Vec<(Mark, String)>, Vec<(Param, f64)>), String>),
}

/// Tests or a search that go on beside the editor. Dropping it stops them.
pub struct Trials {
    cancel: Cancel,
    pub label: String,
}

impl Trials {
    pub fn new(cancel: Cancel, label: &str) -> Self {
        Self { cancel, label: label.into() }
    }
}

impl Drop for Trials {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

impl App {
    /// Starts the tests, or a search. The same key stops them.
    pub fn try_robot(&mut self, aim: Aim, session: &mut Session) -> Result<()> {
        if self.trials.take().is_some() {
            self.stop_listening(5);
            self.output.push("Stopped.", Tone::Hint);
            self.say("Stopped the runs.", Tone::Hint);
            return Ok(());
        }
        // The runs use the files, so what is on screen goes there first.
        self.finish_move();
        if !self.save_all(session)? {
            return Ok(());
        }
        let project = self.project.clone();
        let mut made = false;
        let suite = match Suite::load(&project.root) {
            Some(s) => s,
            None => first(&project).map_err(|e| format!("{e:#}")).and_then(|s| {
                made = true;
                std::fs::write(project.root.join(Suite::FILE), s.to_text()).map(|()| s).map_err(|e| format!("Cannot write tests.json: {e}"))
            }),
        };
        let suite = match suite {
            Ok(s) => s,
            Err(e) => {
                self.output.push(e.clone(), Tone::Error);
                self.say(e, Tone::Error);
                return Ok(());
            }
        };
        if made {
            self.read_tree();
        }
        self.panel = Panel::Output;
        self.output.push(match aim {
            Aim::Test => "Testing the robot",
            Aim::Tune => "Searching for the best values",
            Aim::Weak => "Breaking one thing after the other",
        }, Tone::Command);
        if made {
            self.output.push("Made tests.json with a first test. Open it and change its rules to what your robot has to do.", Tone::Hint);
        }
        let cancel = Cancel::default();
        let send = self.sender(5, Incoming::Trials);
        self.trials = Some(Trials { cancel: cancel.clone(), label: aim.label().into() });
        std::thread::spawn(move || {
            let result = (|| {
                let mut work = if aim == Aim::Tune {
                    search(&project, suite)?
                } else {
                    let circuit = Circuit::load(&project.root, project.board).map_err(|e| format!("{e:#}"))?;
                    let scene = world::of(&project, &circuit).map_err(|e| format!("{e:#}"))?;
                    let bench = Bench::quickly(&project, circuit, scene).map_err(|why| {
                        format!("The quick simulator cannot run this program: {why}. `solder-cli test` runs it in real time instead.")
                    })?;
                    if aim == Aim::Weak { Work::weak(bench, suite)? } else { Work::tests(bench, suite) }
                };
                let total = work.total();
                drive(&mut work, threads(), &|| cancel.is_set(), &|n| send(Said::Runs(n, total)))?;
                let lines = match aim {
                    Aim::Test => tell(&work, &work.tried[0]),
                    Aim::Tune => found(&work),
                    Aim::Weak => trial::weak::tell(&work),
                };
                let values = work.best().filter(|_| aim == Aim::Tune).map(|b| work.changes(b).into_iter().map(|(p, v)| (p.clone(), v)).collect()).unwrap_or_default();
                Ok((lines, values))
            })();
            send(Said::Done(result));
        });
        Ok(())
    }

    pub fn on_trials(&mut self, said: Said) {
        match said {
            Said::Runs(n, total) => {
                if let Some(t) = &mut self.trials {
                    let what = t.label.split(' ').next().unwrap_or("").to_string();
                    t.label = format!("{what} {n} of {total}");
                }
            }
            Said::Matched(result) => {
                self.trials = None;
                self.matched(result);
            }
            Said::Done(result) => {
                self.trials = None;
                match result {
                    Err(e) => {
                        self.output.push(e.clone(), Tone::Error);
                        self.say(e, Tone::Error);
                    }
                    Ok((lines, values)) => {
                        let last = lines.last().cloned();
                        for (mark, line) in lines {
                            self.output.push(line, match mark { Mark::Good => Tone::Success, Mark::Bad => Tone::Error, Mark::Plain => Tone::Plain });
                        }
                        if values.is_empty() {
                            if let Some((mark, line)) = last {
                                self.say(line, if mark == Mark::Bad { Tone::Error } else { Tone::Success });
                            }
                            return;
                        }
                        for (p, v) in &values {
                            if let Some(ix) = self.knobs.iter().position(|k| k.param.name == p.name && k.param.path == p.path && k.param.line == p.line) {
                                self.set_knob(ix, *v);
                            }
                        }
                        self.output.push("The sliders in Tune stand on these values now. w there writes one into the code.", Tone::Hint);
                        self.say("Found better values. The sliders in Tune stand on them; w writes one into the code.", Tone::Success);
                    }
                }
            }
        }
    }
}
