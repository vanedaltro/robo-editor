//! A recording from the real robot beside the simulation: as a command, and in the panel.

use crate::app::{App, Panel, Tone};
use crate::trial::{Said, Trials};
use crate::world;
use crate::{app::Incoming, batch};
use anyhow::{Result, bail};
use solder_core::agent::Cancel;
use solder_core::circuit::Circuit;
use solder_core::project::Project;
use solder_core::reality::{self, Found, Match, Recording, compare, told};
use solder_core::telemetry;
use solder_core::toolchain::{self, Interrupts};
use solder_core::trial::{Bench, threads};
use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Instant;
use termite::Session;

fn bench(project: &Project) -> Result<Bench, String> {
    let circuit = Circuit::load(&project.root, project.board).map_err(|e| format!("{e:#}"))?;
    let scene = world::of(project, &circuit).map_err(|e| format!("{e:#}"))?;
    Bench::quickly(project, circuit, scene).map_err(|why| format!("Comparing needs the quick simulator, which cannot run this program: {why}"))
}

/// Says how far the simulation is from a recording, and with `matches` looks for motors that
/// bring them together. Succeeds if they are no further apart than `within` percent.
pub fn run(project: &Project, with: Option<PathBuf>, matches: bool, write: bool, within: Option<f64>) -> Result<bool> {
    let real = match &with {
        Some(f) => Recording::from_csv(&std::fs::read_to_string(f).map_err(|e| anyhow::anyhow!("{}: {e}", f.display()))?).map_err(anyhow::Error::msg)?,
        None => match Recording::load(&project.root) {
            Some(r) => r.map_err(anyhow::Error::msg)?,
            None => bail!("this project has no {}. `solder-cli monitor --record {}` makes one from what the board prints", Recording::FILE, Recording::FILE),
        },
    };
    let bench = bench(project).map_err(anyhow::Error::msg)?;
    let _held = Interrupts::catch();
    let stopped = || toolchain::interrupted().is_some();
    let gap = if matches {
        let mut m = Match::new(bench, real).map_err(anyhow::Error::msg)?;
        let (total, watched) = (m.total(), std::io::stderr().is_terminal());
        reality::drive(&mut m, threads(), &stopped, &|n| if watched { let _ = write!(std::io::stderr(), "\rRun {n} of {total} "); }).map_err(anyhow::Error::msg)?;
        if watched {
            let _ = write!(std::io::stderr(), "\r{:60}\r", "");
        }
        if stopped() {
            return Err(batch::Interrupted("Stopped.".into()).into());
        }
        let Some(f) = m.found() else { bail!("nothing was found") };
        f.told().iter().for_each(|l| println!("{l}"));
        if !f.changes.is_empty() {
            if write {
                let mut c = m.bench.circuit.clone();
                reality::apply(&mut c, &f.motors, &f.values);
                c.save(&project.root)?;
                println!("Wrote these motors to circuit.json.");
            } else {
                println!("Nothing was written. With --write these motors go into circuit.json.");
            }
        }
        f.after
    } else {
        let ran = reality::simulate(&bench, &bench.circuit, real.seconds(), &stopped).map_err(anyhow::Error::msg)?;
        let Some(ran) = ran else { return Err(batch::Interrupted("Stopped.".into()).into()) };
        let Some(gap) = compare(&real, &ran) else { bail!("the recording and the simulated program have no changing curve in common. Both have to print the same names, such as rpm:120") };
        told(&gap).iter().for_each(|l| println!("{l}"));
        gap
    };
    Ok(within.is_none_or(|w| gap.total() * 100. <= w))
}

/// Writes down the values that a board prints, line by line, so that nothing is lost at Ctrl+C.
pub struct Recorder {
    file: std::fs::File,
    begun: Option<Instant>,
}

impl Recorder {
    pub fn new(path: &Path) -> Result<Self> {
        // A recording can be hard to repeat.
        let mut file = std::fs::File::create_new(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => anyhow::anyhow!("{} is there already. Choose another name, or move it away", path.display()),
            _ => anyhow::anyhow!("{}: {e}", path.display()),
        })?;
        file.write_all(b"time_s,channel,value\n")?;
        Ok(Self { file, begun: None })
    }

    pub fn line(&mut self, line: &str) -> Result<()> {
        let values = telemetry::parse(line);
        if values.is_empty() {
            return Ok(());
        }
        let t = self.begun.get_or_insert_with(Instant::now).elapsed().as_secs_f64();
        let text: String = values.iter().map(|(name, v)| format!("{t:.4},{name},{v}\n")).collect();
        Ok(self.file.write_all(text.as_bytes())?)
    }
}

impl App {
    pub fn load_measured(&mut self) {
        self.measured = match Recording::load(&self.project.root) {
            Some(Err(e)) => {
                self.say(e, Tone::Warning);
                None
            }
            other => other.and_then(Result::ok),
        };
    }

    /// Keeps the curves of the plot as what really happened.
    pub fn keep_measured(&mut self) {
        let r = Recording::of(&self.telemetry);
        if r.curves.is_empty() {
            return self.say("There are no curves yet. Connect the board and let it print lines such as rpm:120.", Tone::Hint);
        }
        match r.save(&self.project.root) {
            Ok(old) => {
                let more = if old { " The one from before is in measured.old.csv." } else { "" };
                self.say(format!("Kept the plot as measured.csv.{more} Simulate to see both."), Tone::Success);
                self.measured = Some(r);
                self.read_tree();
            }
            Err(e) => self.say(format!("Cannot write measured.csv: {e}"), Tone::Error),
        }
    }

    /// Looks for motors that behave as the recording says. The same command stops it.
    pub fn match_motors(&mut self, session: &mut Session) -> Result<()> {
        if self.trials.is_some() {
            return self.try_robot(solder_core::trial::Aim::Test, session);
        }
        let Some(real) = self.measured.clone() else {
            self.say("There is no measured.csv. Connect the board, then choose \"Keep the plot as measured\".", Tone::Hint);
            return Ok(());
        };
        self.finish_move();
        if !self.save_all(session)? {
            return Ok(());
        }
        self.panel = Panel::Output;
        self.output.push("Matching the motors to the recording", Tone::Command);
        let (project, cancel) = (self.project.clone(), Cancel::default());
        let send = self.sender(5, Incoming::Trials);
        self.trials = Some(Trials::new(cancel.clone(), "Matching"));
        std::thread::spawn(move || {
            let result = (|| {
                let mut m = Match::new(bench(&project)?, real)?;
                let total = m.total();
                reality::drive(&mut m, threads(), &|| cancel.is_set(), &|n| send(Said::Runs(n, total)))?;
                m.found().ok_or_else(|| "Nothing was found.".to_string())
            })();
            send(Said::Matched(result));
        });
        Ok(())
    }

    pub fn matched(&mut self, result: Result<Found, String>) {
        let f = match result {
            Ok(f) => f,
            Err(e) => {
                self.output.push(e.clone(), Tone::Error);
                return self.say(e, Tone::Error);
            }
        };
        let lines = f.told();
        lines.iter().for_each(|l| self.output.push(l.clone(), Tone::Plain));
        if f.changes.is_empty() {
            return self.say(lines[0].clone(), Tone::Success);
        }
        self.edit_circuit(|c| reality::apply(c, &f.motors, &f.values));
        self.output.push("The motors in the circuit have these values now. u in the circuit takes them back, Ctrl+S there saves them.", Tone::Hint);
        self.say(format!("{} The circuit has them now, not saved yet.", lines[0]), Tone::Success);
    }
}
