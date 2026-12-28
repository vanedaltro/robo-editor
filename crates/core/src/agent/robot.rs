//! The robot builder for a model: what the robot is made of, and building it anew.

use super::{Change, Other, Session, files, listed};
use crate::robot::build::{self, Built};
use crate::robot::{CHOICES, FIELDS, Plan};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::Path;

fn told(s: &Session, plan: &Plan, built: &Built) -> String {
    let board = s.project.board;
    let pins: Vec<String> = built.pins.iter().map(|(n, p)| format!("{n}={}", board.pin(*p))).collect();
    let warned: Vec<String> = plan.advice().into_iter().map(|a| format!("[warning] {a}")).collect();
    format!("{}\n{}. {}\nPins: {}\n{}\nrobot.h:\n{}", plan.listed().join("\n"), plan.sums_up(), plan.power(board), pins.join(", "),
        listed(&warned, "Nothing speaks against it."), built.header)
}

fn there(s: &Session) -> bool {
    crate::disk::is_file(&s.project.root.join(Plan::FILE))
}

pub fn read(s: &mut Session, _: &Value) -> Result<String> {
    let plan = build::current(&s.project).map_err(|e| anyhow!(e))?;
    let built = build::preview(&s.project, &plan).map_err(|e| anyhow!(e))?;
    let first = if there(s) { "The robot of this project:" } else { "The robot builder has not been used here. build_robot without settings would make this one:" };
    Ok(format!("{first}\n{}", told(s, &plan, &built)))
}

pub fn schema() -> Value {
    let mut all = serde_json::Map::new();
    all.insert("wheels".into(), json!({"type": "number", "description": "2 or 4"}));
    all.insert("round".into(), json!({"type": "boolean", "description": "A disc, as wide as it is long"}));
    all.extend(FIELDS.iter().map(|f| (f.key.into(), json!({"type": "number", "description": format!("{} in {}, {} to {}", f.label, f.unit, f.min, f.max)}))));
    all.extend(CHOICES.iter().map(|c| (c.key.into(), json!({"type": "boolean", "description": format!("{}: {}", c.label, c.about)}))));
    json!({"type": "object", "additionalProperties": false, "properties": all})
}

pub fn change(s: &Session, a: &Value) -> Result<Change> {
    let project = &s.project;
    let mut plan = build::current(project).map_err(|e| anyhow!(e))?;
    for (key, v) in a.as_object().into_iter().flatten() {
        let v = v.as_f64().or(v.as_bool().map(|b| f64::from(u8::from(b)))).unwrap_or(f64::NAN);
        plan.set(key, v).map_err(|e| anyhow!("{key}: {e} Nothing was changed."))?;
    }
    let built = build::preview(project, &plan).map_err(|e| anyhow!(e))?;
    let mut all = build::files(project, &built).map_err(|e| anyhow!(e))?;
    // Settings of the build decide what runs on this computer, so they are the user's.
    let settings = all.iter().position(|(p, _)| p == Path::new("platformio.ini")).map(|i| all.remove(i));
    let library = settings.map(|_| format!("\nFor the real board, platformio.ini still needs {} in lib_deps. Ask the user to press Build again in the robot builder, or to add it.", build::library(project.board)));
    if all.is_empty() {
        bail!("The robot is like that already.{}", library.unwrap_or_default());
    }
    let mut preview = plan.listed().join("\n") + "\n";
    let mut parts = Vec::new();
    for (path, after) in all {
        let before = files::current(s, &files::writable(s, &path.to_string_lossy())?)?;
        let name = files::shown(&project.root, &path);
        let code = path.extension().is_none_or(|e| e != "json");
        preview += &if code { format!("\n{name}:\n{}\n", files::diff(before.as_deref(), Some(&after))) } else { format!("\n{name} is {}.\n", if before.is_some() { "changed" } else { "new" }) };
        parts.push(Other { path: name, before, after: Some(after) });
    }
    let names: Vec<String> = parts.iter().map(|p| p.path.clone()).collect();
    let unused = if names.iter().any(|n| n.ends_with("main.cpp")) || build::is_used(project) { "" } else { "\nThe program does not use it yet: include robot.h and call beginRobot() in setup()." };
    let first = parts.remove(0);
    Ok(Change {
        title: if there(s) { "Build the robot again" } else { "Build a robot" }.into(),
        path: first.path,
        before: first.before,
        after: first.after,
        also: parts,
        preview,
        reply: format!("Wrote {}. undo_change takes all of it back.{unused}{}\n{}", names.join(", "), library.unwrap_or_default(), told(s, &built.plan, &built)),
        undoes: None,
    })
}
