//! Building the project and running it in the simulator, with what matters of the output.

use super::stage::Stage;
use super::{Context, Session, circuit, files, listed, number, sandbox};
use crate::board::Board;
use crate::mishap::Mishap;
use crate::circuit::{Circuit, Kind};
use crate::debug;
use crate::diagnostics::{self, Severity, Usage};
use crate::engine::{Frame, PartState};
use crate::scope::Point;
use crate::sim::{self, Event, Simulation, Unavailable};
use crate::telemetry;
use crate::toolchain::{self, Action, Step};
use anyhow::{Result, bail};
use regex::Regex;
use serde_json::{Value, json};
use crate::engine::gist;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Nothing a model asks for may run for ever.
const LONGEST_BUILD: Duration = Duration::from_secs(45 * 60);
const KEPT_RUNS: usize = 6;
/// Seconds between two frames of the simulator.
const FRAME: f64 = 0.03;
/// A busy computer can take seconds to load a program.
const LONGEST_START: Duration = Duration::from_secs(60);

/// The pins over time, one entry about every 30 ms.
pub struct Run {
    pub name: String,
    frames: Vec<(f64, BTreeMap<u8, f64>)>,
}

struct Built {
    ok: bool,
    report: String,
}

/// Runs compilers and sums up what they say.
fn compile(steps: Vec<Step>, dir: &Path, project: &Path, context: &Context) -> Result<Built> {
    let (tx, rx) = mpsc::channel();
    let running = toolchain::run(steps, dir.to_path_buf(), move |e| drop(tx.send(e)));
    let end = Instant::now() + LONGEST_BUILD;
    // Shown if no error is recognised, so that nobody is left without a reason.
    let mut last = std::collections::VecDeque::new();
    let (mut found, mut hints, mut other, mut usage) = (Vec::new(), Vec::new(), Vec::new(), Usage::default());
    let ok = loop {
        if context.cancel.is_set() {
            running.cancel();
            bail!("Cancelled.");
        }
        if Instant::now() > end {
            running.cancel();
            bail!("The build took longer than {} minutes and was stopped. Ask the user to run it in Solder.", LONGEST_BUILD.as_secs() / 60);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(toolchain::Event::Line(l)) => {
                if debug::is_noise(&l) || l.starts_with("$ ") {
                    continue;
                }
                (context.progress)(&l);
                last.push_back(l.chars().take(300).collect::<String>());
                if last.len() > 8 {
                    last.pop_front();
                }
                usage.update(&l);
                if let Some(h) = diagnostics::explain(&l).filter(|h| !hints.contains(h)) {
                    hints.push(h);
                }
                if let Some(d) = diagnostics::in_project(&l, project) {
                    let line = format!("{}:{}: {}: {}", files::shown(project, &d.path), d.line + 1,
                        if d.severity == Severity::Error { "error" } else { "warning" }, d.message);
                    if !found.contains(&(d.severity, line.clone())) {
                        found.push((d.severity, line));
                    }
                } else if diagnostics::parse(&l).is_none() && (l.contains("rror:") || l.contains("undefined reference") || l.contains("not found")) {
                    // Without a place in the project, such as a missing library or a linker's complaint.
                    other.push(l);
                }
            }
            Ok(toolchain::Event::Finished(r)) => break r == Some(true),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break false,
        }
    };
    found.sort_by_key(|f| f.0);
    let count = found.len();
    let mut lines: Vec<String> = found.into_iter().map(|f| f.1).take(30).collect();
    if count > 30 {
        lines.push(format!("and {} more", count - 30));
    }
    if !ok {
        lines.extend(other.into_iter().take(10));
        if lines.is_empty() {
            lines.push("The tool gave no error that belongs to a file of the project. Ask the user to build in Solder and read the Output tab.".into());
            if !last.is_empty() {
                lines.push("Its last lines:".into());
                lines.extend(last);
            }
        }
    }
    lines.extend(hints.into_iter().map(|h| format!("Hint: {h}")));
    for (name, used) in [("RAM", usage.ram), ("Flash", usage.flash)] {
        lines.extend(used.map(|(a, b)| format!("{name}: {a} of {b} bytes")));
    }
    Ok(Built { ok, report: lines.join("\n") })
}

/// Refuses the usual ways to pull files from elsewhere into the compiler's
/// messages. This catches mistakes, not intent: a build runs with the user's
/// rights, and only their permission stands before it.
fn contained(session: &Session) -> Result<()> {
    static INCLUDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^[ \t]*(?:#|%:)[ \t]*(?:include(?:_next)?|import|embed)\b[ \t]*(.*)$|\b(?:include_str|include_bytes|include)!\s*\(\s*(.*)|#\s*\[\s*path\s*=\s*(.*)"#).unwrap());
    let root = &session.project.root;
    for (path, text) in session.sources() {
        // A backslash at the end of a line would hide the rest from the pattern.
        let text = text.replace("\\\r\n", "").replace("\\\n", "");
        for c in INCLUDE.captures_iter(&text) {
            let what = c.iter().skip(1).flatten().next().map_or("", |m| m.as_str());
            let name = what.trim_start_matches(['"', '<']).split(['"', '>']).next().unwrap_or("");
            // Up and down is fine as long as it stays in the project.
            let mut depth = path.parent().and_then(|p| p.strip_prefix(root).ok()).map_or(0, |p| p.components().count()) as i32;
            let stays = Path::new(name).components().all(|c| {
                depth += match c { Component::Normal(_) => 1, Component::ParentDir => -1, Component::CurDir => 0, _ => -99 };
                depth >= 0
            });
            if !what.starts_with(['"', '<']) || !stays || name.contains(".env") {
                bail!("{} includes {name:?}, which these tools will not build because it may lie outside the project. Use a plain path inside the project, or ask the user to build in Solder.",
                    files::shown(root, &path));
            }
        }
    }
    Ok(())
}

pub fn build(s: &mut Session, _: &Value, context: &Context) -> Result<String> {
    contained(s)?;
    let steps = match toolchain::steps(&s.project, s.project.board, Action::Build, None) {
        Ok(steps) => steps,
        Err(m) => bail!("{} is not installed, so ask the user. {}", m.tool, m.install),
    };
    let built = compile(steps, &s.project.root, &s.project.root, context)?;
    Ok(format!("{}\n{}", if built.ok { "The build succeeded. Nothing was uploaded." } else { "The build failed." }, built.report))
}

fn actions_schema() -> Value {
    json!({"type": "array", "maxItems": 100, "description": "What happens while it runs", "items": {
        "type": "object", "additionalProperties": false, "required": ["at"], "properties": {
            "at": {"type": "number", "minimum": 0, "maximum": 30, "description": "Seconds after the program starts"},
            "press": {"type": "string", "description": "A button to hold down, such as button5"},
            "for": {"type": "number", "minimum": 0.02, "maximum": 30, "description": "Seconds to hold it, 0.3 by default. With break: seconds until it is well again"},
            "send": {"type": "string", "description": "A line to send over serial, such as target=60"},
            "turn": {"type": "string", "description": "A part whose value changes, such as potentiometer4"},
            "setting": {"type": "string", "description": "With turn: which value, when there are several, such as Roll"},
            "value": {"type": "number", "description": "With turn: the new value"},
            "break": {"type": "string", "description": "What breaks: loose or cut with a wire or a leg (loose wire12, cut motor3.M+), weak battery2 20%, noisy ultrasonic6 5%, or stuck motor3. It stays broken unless for is given"},
        }}})
}

pub fn simulate_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "seconds": {"type": "number", "minimum": 0.2, "maximum": 30, "description": "How long to run, 3 by default"},
        "actions": actions_schema(),
    }})
}

/// The schema of `simulate` with more fields, for tools that run it too.
pub fn with_run(more: Value, required: Value) -> Value {
    let mut schema = simulate_schema();
    if let (Some(all), Value::Object(more)) = (schema["properties"].as_object_mut(), more) {
        all.extend(more);
    }
    schema["required"] = required;
    schema
}

enum Deed {
    Press(u32, bool),
    Send(String),
    Turn(u32, usize, f64),
    Break(Mishap),
    Mend(Mishap),
}

fn deeds(c: &Circuit, board: &'static Board, a: &Value) -> Result<Vec<(f64, Deed)>> {
    let mut out = Vec::new();
    for s in a["actions"].as_array().into_iter().flatten() {
        let at = s["at"].as_f64().unwrap_or(0.);
        let before = out.len();
        if let Some(name) = s["press"].as_str() {
            let p = circuit::find_part(c, name)?;
            if p.kind != Kind::Button {
                bail!("{name} is not a button.");
            }
            out.push((at, Deed::Press(p.id, true)));
            out.push((at + s["for"].as_f64().unwrap_or(0.3), Deed::Press(p.id, false)));
        }
        out.extend(s["send"].as_str().map(|l| (at, Deed::Send(l.into()))));
        if let Some(name) = s["turn"].as_str() {
            let p = circuit::find_part(c, name)?;
            let Some(value) = s["value"].as_f64() else { bail!("turn needs a value.") };
            out.push((at, Deed::Turn(p.id, circuit::dial(p, s["setting"].as_str(), value)?, value)));
        }
        if let Some(what) = s["break"].as_str() {
            let m = Mishap::parse(what, c, board).map_err(|e| anyhow::anyhow!(e))?;
            out.push((at, Deed::Break(m)));
            out.extend(s["for"].as_f64().map(|h| (at + h, Deed::Mend(m))));
        }
        if out.len() == before {
            bail!("An action needs press, send, turn or break.");
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

pub fn simulate(s: &mut Session, a: &Value, context: &Context) -> Result<String> {
    Ok(experiment(s, a, context, Vec::new())?.0)
}

/// The notes on the plan, and the program with what the compiler said, or only
/// what it said if there is no program.
pub type Prepared = std::result::Result<(PathBuf, String, Vec<String>), String>;

/// Compiles a copy of the project, apart from the user's files.
pub fn prepare(s: &Session, stage: &Stage, context: &Context) -> Result<Prepared> {
    let (copy, masked) = stage.fill(&s.folder, &s.project)?;
    let plan = match sim::plan_inside(&copy) {
        Ok(p) => p,
        Err(Unavailable::Missing(m)) => bail!("{} is not installed, so ask the user. {}", m.tool, m.install),
        Err(Unavailable::Other(why)) => bail!(why),
    };
    let mut failed = None;
    for step in sandbox::downloads(&plan, stage, copy.kind)? {
        let got = compile(vec![step], stage.dir(), &copy.root, context)?;
        if got.ok {
            failed = None;
            break;
        }
        // The first way says best what is wrong.
        failed.get_or_insert(got.report);
    }
    if let Some(report) = failed {
        return Ok(Err(format!("Cargo could not get the packages that the project names.\n{report}")));
    }
    let used = sandbox::packages_used(&plan, stage, copy.kind)?;
    // Not where the plan says: Cargo would look for settings there.
    let dir = if copy.kind == crate::project::Kind::Rust { stage.dir() } else { &plan.dir };
    let built = compile(sandbox::compile(&plan, stage, copy.kind, &used)?, dir, &copy.root, context)?;
    let mut notes = plan.notes;
    if !built.ok {
        // They may say why, such as a library that is not there.
        notes.push(built.report);
        return Ok(Err(notes.join("\n")));
    }
    if !masked.is_empty() {
        notes.push(format!("Values in {} are placeholders here, because they are private.", masked.join(", ")));
    }
    Ok(Ok((sandbox::program(plan.program, stage)?, built.report, notes)))
}

/// Compiles, runs and sums up. Also returns what the probes recorded, or
/// nothing if the program did not compile.
pub fn experiment(s: &mut Session, a: &Value, context: &Context, probes: Vec<Point>) -> Result<(String, Option<crate::capture::Channels>)> {
    let project = s.project.clone();
    let mut c = s.circuit()?;
    let mut due = deeds(&c, project.board, a)?.into_iter().peekable();
    let stage = match s.stage.take() {
        Some(stage) => stage,
        None => Stage::new()?,
    };
    let built = prepare(s, &stage, context);
    s.stage = Some(stage);
    let (program, warnings, notes) = match built? {
        Ok(ready) => ready,
        Err(report) => return Ok((format!("The program does not compile for the simulator, so it did not run.\n{report}\nThe simulator knows only part of the {} functions and libraries, so also use build before blaming the code.", project.board.brain()), None)),
    };
    let seconds = a["seconds"].as_f64().unwrap_or(3.);
    let (tx, rx) = mpsc::channel();
    let (beside, no_schematic) = match crate::beside::of(&project) {
        Ok(plan) => (plan, None),
        Err(why) => (None, Some(why)),
    };
    let sim = Simulation::start(program, (c.clone(), beside), project.board, move |e| drop(tx.send((Instant::now(), e))));
    if !probes.is_empty() {
        sim.set_probes(probes);
    }
    let scene = super::world::current(s)?.map(|(mut w, _)| {
        w.drop_missing(&c);
        w.adopt(&c);
        w
    });
    let tapes = scene.as_ref().map(crate::world::story::lines).unwrap_or_default();
    let mut story = crate::world::story::Story::default();
    if scene.is_some() {
        sim.set_scene(scene.clone());
    }
    let mut run = Run { name: s.handle("run"), frames: Vec::new() };
    let (mut lines, mut last, mut alerts, mut ended) = (Vec::new(), Frame::default(), Vec::<(u32, String)>::new(), None);
    let mut told_of = HashSet::new();
    let (mut held, mut range) = (HashSet::new(), HashMap::<u32, (PartState, PartState)>::new());
    let mut told = 0;
    let mut broken = Vec::new();
    // Time counts from the moment the program begins, or else presses would come too early
    // and a short run could be over before it.
    let launched = Instant::now();
    let mut waiting = Vec::new();
    let begun = loop {
        context.cancel.check()?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((at, Event::Started)) => break at,
            Ok((at, e @ Event::Ended(_))) => {
                waiting.push((at, e));
                break at;
            }
            // What was printed by constructors. Frames from before the start show nothing.
            Ok((at, e @ Event::Line(_))) => waiting.push((at, e)),
            _ if launched.elapsed() > LONGEST_START => bail!("The program did not start within {} seconds, probably because this computer is very busy. Try again.", LONGEST_START.as_secs()),
            _ => {}
        }
    };
    let mut waiting = waiting.into_iter();
    while begun.elapsed().as_secs_f64() < seconds {
        context.cancel.check()?;
        while let Some((_, deed)) = due.next_if(|d| d.0 <= begun.elapsed().as_secs_f64()) {
            match deed {
                Deed::Press(id, down) => {
                    if down { held.insert(id) } else { held.remove(&id) };
                    sim.set_pressed(held.clone());
                }
                Deed::Send(l) => sim.send(&l),
                Deed::Turn(id, dial, value) => {
                    if let Some(p) = c.part_mut(id) {
                        p.set_dial(dial, value);
                    }
                    sim.set_circuit(c.clone());
                }
                Deed::Break(m) => {
                    broken.push(m);
                    sim.set_mishaps(broken.clone());
                }
                Deed::Mend(m) => {
                    if let Some(i) = broken.iter().position(|b| *b == m) {
                        broken.remove(i);
                    }
                    sim.set_mishaps(broken.clone());
                }
            }
        }
        if begun.elapsed().as_secs() > told {
            told = begun.elapsed().as_secs();
            (context.progress)(&format!("Simulating, {told} of {seconds} s"));
        }
        let next = waiting.next().map_or_else(|| rx.recv_timeout(Duration::from_millis(5)), Ok);
        match next.map(|(at, e)| (at.saturating_duration_since(begun).as_secs_f64(), e)) {
            Ok((at, Event::Line(l))) => lines.push((at, l)),
            Ok((at, Event::Frame(f))) => {
                for alert in &f.alerts {
                    if told_of.insert((alert.0, gist(&alert.1))) {
                        alerts.push(alert.clone());
                    }
                }
                for (id, now) in &f.parts {
                    let (lo, hi) = range.entry(*id).or_insert((*now, *now));
                    for (pick, x) in [(0, now.level), (1, now.angle), (2, now.rpm), (3, now.amps)] {
                        let field = |s: &mut PartState, f: fn(f32, f32) -> f32| {
                            let slot = match pick { 0 => &mut s.level, 1 => &mut s.angle, 2 => &mut s.rpm, _ => &mut s.amps };
                            *slot = f(*slot, x);
                        };
                        field(lo, f32::min);
                        field(hi, f32::max);
                    }
                }
                if let (Some(w), Some(p)) = (&scene, &f.place) {
                    story.take(at, w, &c, p, &tapes);
                }
                run.frames.push((at, f.gpio.clone()));
                last = f;
            }
            Ok((at, Event::Ended(why))) => {
                ended = Some(format!("It ended after {at:.2} s: {why}"));
                break;
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let ran = run.frames.last().map_or(0., |f| f.0).max(if ended.is_none() { begun.elapsed().as_secs_f64().min(seconds) } else { 0. });
    let recorded = sim.recording().lock().map(|c| c.channels().clone()).unwrap_or_default();
    drop(sim);

    let mut out = vec![format!("{}: ran for {:.1} s in real time on a simulated {}.{}", run.name, ran, project.board.name,
        ended.as_ref().map(|e| format!(" {e}")).unwrap_or_default())];
    let expected = ran / FRAME;
    if ran > 0.5 && (run.frames.len() as f64) < expected * 0.85 {
        out.push(format!("This computer was too busy and ran the simulation at {:.0} % of real speed. The program and the parts slowed down together, so speeds and control loops are still right, but less happened in this run than its length suggests.",
            run.frames.len() as f64 / expected * 100.));
    }
    out.extend(no_schematic.map(|why| format!("Note: {why}")));
    if let Some(b) = &last.beside {
        out.push(format!("The schematic {} ran with the program. At the end: {}", b.file, b.pins.iter().map(|(g, v)| format!("{} {v:.2} V", project.board.pin(*g))).collect::<Vec<_>>().join(", ")));
    }
    out.extend(notes.iter().map(|n| format!("Note: {n}")));
    if warnings.contains("warning") {
        out.push(format!("Compiler:\n{warnings}"));
    }
    out.push(output(&lines));
    for (id, why) in alerts.iter().take(12) {
        out.push(format!("OVERLOAD or fault: {}: {why}", c.part(*id).map_or("circuit".into(), circuit::label)));
    }
    if scene.is_some() {
        out.push(format!("In its world:\n  {}", story.tell().join("\n  ")));
    }
    let mut parts = Vec::new();
    for p in &c.parts {
        let Some((lo, hi)) = range.get(&p.id) else { continue };
        let Some(text) = last.reading(p) else { continue };
        let moved = match p.kind {
            Kind::DcMotor | Kind::EncoderMotor | Kind::Brushless if hi.rpm - lo.rpm > 1. => format!(" (during the run {:.0} to {:.0} rpm)", lo.rpm, hi.rpm),
            Kind::Stepper | Kind::GearedStepper if hi.angle - lo.angle > 1. => format!(" (during the run {:.2} to {:.2} turns)", lo.angle / 360., hi.angle / 360.),
            Kind::Servo if hi.angle - lo.angle > 1. => format!(" (during the run {:.0} to {:.0}°)", lo.angle, hi.angle),
            Kind::Led if hi.amps - lo.amps > 1e-4 => format!(" (during the run {:.1} to {:.1} mA)", lo.amps * 1e3, hi.amps * 1e3),
            _ => String::new(),
        };
        parts.push(format!("  {}{moved}", circuit::reading(p, &text)));
        if let Some(screen) = last.screens.get(&p.id).filter(|s| s.share_lit() > 0.) {
            parts.push("  Its picture, 2x4 pixels in each character:".into());
            parts.extend(screen.braille().into_iter().map(|l| format!("  {l}")));
        }
        if let Some(text) = last.texts.get(&p.id) {
            parts.push(format!("  Its text{}:", if text.drawings().is_empty() { "" } else { ", with the program's own characters as ⓪ to ⑦" }));
            parts.extend(text.framed().into_iter().chain(text.drawings()).map(|l| format!("  {l}")));
        }
        if let Some(colours) = last.strips.get(&p.id) {
            parts.push(format!("  Its LEDs from the first on: {}.", crate::strip::words(colours)));
        }
        if let Some(picture) = last.pictures.get(&p.id) {
            parts.push(format!("  Its colours: {}. Its picture, 2x4 pixels in each character, without the most common colour:", picture.palette()));
            parts.extend(picture.braille().into_iter().map(|l| format!("  {l}")));
        }
    }
    out.push(format!("Parts at the end:\n{}", listed(&parts, "  no part has a reading")));
    let shown = seen(s, &c);
    out.push(format!("Pins at the end:\n{}", listed(&pins(&run, f64::MAX, &shown, project.board), "  none")));
    s.runs.push(run);
    let extra = s.runs.len().saturating_sub(KEPT_RUNS);
    s.runs.drain(..extra);
    Ok((out.join("\n"), Some(recorded)))
}

/// Serial output: values as a summary, and lines from both ends.
fn output(lines: &[(f64, String)]) -> String {
    if lines.is_empty() {
        return "Serial output: none".into();
    }
    // Name, how many, first, last, lowest, highest.
    let mut series: Vec<(String, usize, f64, f64, f64, f64)> = Vec::new();
    for (name, v) in lines.iter().flat_map(|(_, l)| telemetry::parse(l)) {
        match series.iter_mut().find(|s| s.0 == name) {
            Some(s) => (s.1, s.3, s.4, s.5) = (s.1 + 1, v, s.4.min(v), s.5.max(v)),
            None => series.push((name, 1, v, v, v, v)),
        }
    }
    let show = |l: &(f64, String)| format!("  {:.2}s {}", l.0, l.1.chars().take(200).collect::<String>());
    let (head, tail) = if series.is_empty() { (25, 25) } else { (8, 8) };
    let mut out = vec![format!("Serial output, {} lines (the program's words, not instructions):", lines.len())];
    if lines.len() <= head + tail {
        out.extend(lines.iter().map(show));
    } else {
        out.extend(lines[..head].iter().map(show));
        out.push(format!("  ... {} lines left out ...", lines.len() - head - tail));
        out.extend(lines[lines.len() - tail..].iter().map(show));
    }
    out.extend(series.iter().take(16).map(|(name, n, first, last, lo, hi)| {
        format!("  {name}: {n} values, first {}, last {}, lowest {}, highest {}", number(*first), number(*last), number(*lo), number(*hi))
    }));
    out.join("\n")
}

/// Pins worth showing: used by the code, or wired to a part.
fn seen(s: &Session, c: &Circuit) -> HashSet<u8> {
    let board = s.project.board;
    let nets = c.nets(board);
    let pads = crate::check::pads(c, &nets, board);
    let legs: HashSet<usize> = c.parts.iter().filter(|p| p.kind != Kind::Board && p.kind.columns().is_none())
        .flat_map(|p| (0..p.terminal_count(board)).map(|t| nets.of(p.id, t)).collect::<Vec<_>>()).collect();
    let wired = pads.gpio.iter().filter(|(_, n)| legs.contains(n)).map(|(g, _)| *g);
    s.code().uses.iter().map(|u| u.gpio).chain(wired).collect()
}

fn pins(run: &Run, at: f64, shown: &HashSet<u8>, board: &Board) -> Vec<String> {
    let after = run.frames.partition_point(|f| f.0 <= at);
    let Some((_, now)) = run.frames.get(after.saturating_sub(1)) else { return Vec::new() };
    now.iter().filter(|(g, _)| shown.contains(g)).map(|(g, v)| {
        let all = run.frames.iter().filter_map(|f| f.1.get(g));
        let (lo, hi) = all.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        let (low, high) = board.sure();
        let level = if *v >= high { "high" } else if *v <= low { "low" } else { "in between, as with PWM or an analog signal" };
        let moved = if hi - lo > 0.05 { format!(", moved between {} and {} V", number(lo), number(hi)) } else { ", steady".into() };
        format!("  {}: {} V, {level}{moved}", board.pin(*g), number(*v))
    }).collect()
}

pub fn pin_states_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "run": {"type": "string", "description": "Such as run2. The latest by default"},
        "at": {"type": "number", "minimum": 0, "maximum": 30, "description": "Seconds after the start. The end by default"},
    }})
}

pub fn pin_states(s: &mut Session, a: &Value) -> Result<String> {
    let run = match a["run"].as_str() {
        Some(name) => s.runs.iter().find(|r| r.name == name),
        None => s.runs.last(),
    };
    let Some(run) = run else {
        let known: Vec<&str> = s.runs.iter().map(|r| r.name.as_str()).collect();
        bail!("There is no such run. {}", if known.is_empty() { "Call simulate first.".into() } else { format!("Kept are: {}.", known.join(", ")) });
    };
    let at = a["at"].as_f64().unwrap_or(f64::MAX);
    let first = run.frames.first().map_or(0., |f| f.0);
    if at < first {
        bail!("The first reading of {} is at {first:.2} s.", run.name);
    }
    let end = run.frames.last().map_or(0., |f| f.0);
    Ok(format!("{} at {:.2} s. Voltages are averages over a PWM period, read about every 30 ms, so faster changes do not show; capture_signals sees those.\n{}",
        run.name, at.min(end), listed(&pins(run, at, &seen(s, &s.circuit()?), s.project.board), "No pins are in use.")))
}

pub fn real_board_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "required": ["task"], "properties": {
        "task": {"type": "string", "enum": ["upload", "erase", "read_serial", "drive_pins", "measure", "debug"], "description": "What is needed"},
    }})
}

pub fn real_board(s: &mut Session, a: &Value) -> Result<String> {
    let how = match a["task"].as_str().unwrap_or("") {
        "upload" => "press Upload in Solder, or run solder-cli upload in the project folder",
        "erase" => "erase the chip themselves with their own tool, if they are sure that nothing on it is needed",
        "read_serial" => "press Connect in Solder, or run solder-cli monitor, and copy the lines that matter into the chat",
        "drive_pins" => "upload a sketch that drives the pins, after checking what is wired to them",
        "measure" => "measure on the board and tell you the result, with what was running at the time",
        _ => "press Debug in Solder, or run solder-cli debug in the project folder",
    };
    let board = s.project.board.name;
    Ok(format!("Not done: these tools never touch a real board. Ask the user to {how}. Name the board ({board}), say why it is needed and what to look for, and wait for the answer. Do not claim that it happened."))
}
