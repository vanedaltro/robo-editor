//! The robot builder: as a command, and as a list in the world.

use crate::app::{App, Prompt, Tone};
use crate::picker::{Item, Pick};
use crate::projects::unsaved;
use anyhow::{Result, anyhow, bail};
use solder_core::project::Project;
use solder_core::robot::build::{self, Built};
use solder_core::robot::{CHOICES, FIELDS, Plan, value};
use std::path::PathBuf;
use termite::Session;

fn exists(project: &Project) -> bool {
    project.root.join(Plan::FILE).is_file()
}

fn needs_code(project: &Project) -> Option<&'static str> {
    (!build::is_used(project)).then_some("Write #include \"robot.h\" in your program, and call beginRobot() in setup().")
}

/// `solder-cli robot`: what the robot is made of, or building it with other settings.
pub fn run(folder: PathBuf, mut settings: Vec<String>, build_it: bool, open: impl Fn(PathBuf) -> Result<Project>) -> Result<bool> {
    // The folder may be left out.
    let mut folder = folder;
    if folder.to_string_lossy().contains('=') && !folder.is_dir() {
        settings.insert(0, folder.to_string_lossy().into_owned());
        folder = ".".into();
    }
    let project = open(folder)?;
    let mut plan = build::current(&project).map_err(|e| anyhow!(e))?;
    for s in &settings {
        let (key, v) = s.split_once('=').ok_or_else(|| anyhow!("{s} is no setting. Write name=value, such as wheels=4 or line=yes."))?;
        let v = value(v).ok_or_else(|| anyhow!("{v} is neither a number nor yes or no."))?;
        plan.set(key, v).map_err(|e| anyhow!("{key}: {e}"))?;
    }
    let tell = |b: &Built| {
        plan.listed().iter().for_each(|l| println!("{l}"));
        println!("{}. {}", plan.sums_up(), plan.power(project.board));
        println!("Pins: {}", b.pins.iter().map(|(n, p)| format!("{n}={}", project.board.pin(*p))).collect::<Vec<_>>().join(" "));
        let advice = plan.advice();
        advice.iter().for_each(|a| println!("{a} [warning]"));
    };
    if settings.is_empty() && !build_it {
        let built = build::preview(&project, &plan).map_err(|e| anyhow!(e))?;
        if !exists(&project) {
            println!("This project has no robot by the robot builder. solder-cli robot --build makes this one:");
        }
        tell(&built);
        return Ok(true);
    }
    let (built, files) = build::apply(&project, &plan).map_err(|e| anyhow!(e))?;
    tell(&built);
    match &files[..] {
        [] => println!("The robot is like that already."),
        all => println!("Wrote {}.", all.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ")),
    }
    needs_code(&project).into_iter().for_each(|t| println!("{t}"));
    Ok(true)
}

impl App {
    /// The builder as a list, with the cursor on the row of `at`.
    pub fn show_robot(&mut self, at: &str, session: &mut Session) -> Result<()> {
        if self.robot.is_none() {
            match build::current(&self.project) {
                Ok(p) => self.robot = Some(p),
                Err(e) => {
                    self.say(e, Tone::Error);
                    return Ok(());
                }
            }
        }
        let Some(plan) = &self.robot else { return Ok(()) };
        let built = build::preview(&self.project, plan).and_then(|b| build::files(&self.project, &b));
        let (go, why) = match &built {
            Ok(f) if f.is_empty() => ("The robot is built like this", plan.sums_up()),
            Ok(_) if exists(&self.project) => ("Build it again", plan.sums_up()),
            Ok(_) => ("Put it on the breadboard", plan.sums_up()),
            Err(e) => ("This cannot be built", e.clone()),
        };
        let yes = |on: bool| if on { "yes" } else { "no" };
        let mut rows = vec![("build", Item::new(go, why, Pick::BuildRobot))];
        rows.push(("wheels", Item::new("Wheels", plan.wheels.to_string(), Pick::Robot("wheels"))));
        rows.push(("round", Item::new("Round", yes(plan.round), Pick::Robot("round"))));
        rows.extend(CHOICES.iter().map(|c| (c.key, Item::new(c.label, yes(plan.has(c.key)), Pick::Robot(c.key)))));
        let shown = FIELDS.iter().filter(|f| f.key != "width" || !plan.round);
        rows.extend(shown.map(|f| (f.key, Item::new(f.label, format!("{} {}", plan.get(f.key).unwrap_or(0.), f.unit), Pick::Robot(f.key)))));
        rows.extend(plan.advice().into_iter().map(|a| ("", Item::new(format!("! {a}"), "", Pick::Nothing))));
        let ix = rows.iter().position(|r| r.0 == at).unwrap_or(0);
        self.pick("Robot", rows.into_iter().map(|r| r.1).collect(), session)?;
        self.popup.go(ix);
        Ok(())
    }

    /// Enter on a row: turns it round, or asks for the number.
    pub fn choose_robot(&mut self, key: &'static str, session: &mut Session) -> Result<()> {
        if FIELDS.iter().any(|f| f.key == key) {
            return self.ask(Prompt::Robot(key), session);
        }
        if let Some(p) = &mut self.robot {
            let next = match key { "wheels" => f64::from(6 - p.wheels), k => f64::from(u8::from(!p.has(k))) };
            if let Err(e) = p.set(key, next) {
                self.say(e, Tone::Error);
            }
        }
        self.show_robot(key, session)
    }

    /// Returns false when the number cannot be used, so it is asked again.
    pub fn set_robot(&mut self, key: &'static str, text: &str) -> bool {
        let Some(p) = &mut self.robot else { return true };
        let done = value(text).ok_or_else(|| format!("{} is no number.", text.trim())).and_then(|v| p.set(key, v));
        done.map_err(|e| self.say(e, Tone::Error)).is_ok()
    }

    pub fn robot_question(&self, key: &str) -> Option<(String, String)> {
        let f = FIELDS.iter().find(|f| f.key == key)?;
        Some((format!(" {}: ", f.label), format!("{} {}, from {} to {}", self.robot.as_ref()?.get(key)?, f.unit, f.min, f.max)))
    }

    pub fn build_robot(&mut self, session: &mut Session) -> Result<()> {
        let Some(plan) = self.robot.take() else { return Ok(()) };
        if let Err(e) = self.put_robot(&plan, session) {
            // What was chosen is still there for another try.
            self.robot = Some(plan);
            self.say(format!("{e:#}"), Tone::Error);
        }
        Ok(())
    }

    fn put_robot(&mut self, plan: &Plan, session: &mut Session) -> Result<()> {
        if self.busy_debugging() || self.job.is_some() {
            bail!("Stop what is running before building the robot.");
        }
        if let Some(name) = unsaved(self) {
            bail!("Save {name} before building the robot.");
        }
        let (built, files) = build::apply(&self.project, plan).map_err(|e| anyhow!(e))?;
        if files.is_empty() {
            self.say("The robot is like that already.", Tone::Plain);
            return Ok(());
        }
        if matches!(self.link, Some(crate::app::Connection::Simulation(_))) {
            self.disconnect();
        }
        self.load_circuit();
        self.load_world();
        self.reload_unchanged(session)?;
        self.analyze(Some(session));
        let next = needs_code(&self.project).unwrap_or("Its functions are in robot.h.");
        self.say(format!("The robot is in the circuit, with {} parts and {} pins. {next}", built.plan.parts.len(), built.pins.len()), Tone::Success);
        Ok(())
    }

    /// After a change of the board: the same robot, wired to the new one. Says why not.
    pub fn rewire_robot(&mut self, session: &mut Session) -> Option<String> {
        if !exists(&self.project) {
            return None;
        }
        let plan = build::current(&self.project).map_err(|e| anyhow!(e));
        plan.and_then(|p| self.put_robot(&p, session)).err().map(|e| format!("The robot was not wired to the new board. {e:#}"))
    }
}
