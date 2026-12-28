//! Turns a plan into a circuit, a world and code, and writes them into a project.

use super::{Plan, code, pins, wire};
use crate::board::Board;
use crate::circuit::{Circuit, Extra, Kind};
use crate::disk;
use crate::project::{Kind as ProjectKind, Project};
use crate::world::scene::{Body, Mount, Robot, Scene, Wheel};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Everything a robot consists of, before any of it is written.
#[derive(Clone, Debug)]
pub struct Built {
    pub plan: Plan,
    pub circuit: Circuit,
    pub scene: Scene,
    /// The names of the pins in the code, in the order in which it lists them.
    pub pins: Vec<(&'static str, u8)>,
    pub header: String,
    pub source: String,
}

/// Where the parts of a robot are that nobody moved.
fn layout(plan: &Plan) -> Robot {
    let id = |role: &str| plan.parts.get(role).copied();
    let four = plan.wheels == 4;
    // The parts count from the point between the (rear) wheels. A disc turns around its middle.
    let ahead = if four { plan.base() / 2. } else if plan.round { 0. } else { plan.length / 4. };
    let body = Body { length: plan.length, width: plan.width, height: 50., clearance: 15., ahead, round: plan.round, extra: Extra::new() };
    let front = ahead + plan.length / 2.;
    let top = body.clearance + body.height;
    let tyre = 26.;
    let side = if plan.round { plan.length } else { plan.width } / 2. + tyre / 2. + 2.;
    let wheel = |role: &str, x: f64, y: f64| id(role).map(|part| Wheel { part, at: [x, y], diameter: plan.wheel, width: tyre, reversed: false, extra: Extra::new() });
    let mut wheels = vec![wheel("left motor", 0., side), wheel("right motor", 0., -side)];
    if four {
        wheels.extend([wheel("front left motor", plan.base(), side), wheel("front right motor", plan.base(), -side)]);
    }
    let mount = |role: &str, at: [f64; 3], on: Option<u32>| id(role).map(|part| Mount { part, at, heading: 0., tilt: 0., on, extra: Extra::new() });
    let apart = (plan.width / 3.).min(50.);
    let mounts = [
        mount("servo", [front - 15., 0., top], None),
        match id("servo") {
            Some(servo) => mount("distance", [15., 0., 20.], Some(servo)),
            None => mount("distance", [front, 0., top - 20.], None),
        },
        mount("line middle", [front + 5., 0., 4.], None),
        mount("line left", [front + 5., 20., 4.], None),
        mount("line right", [front + 5., -20., 4.], None),
        mount("bumper left", [front, apart, body.clearance + 15.], None),
        mount("bumper right", [front, -apart, body.clearance + 15.], None),
        mount("motion", [ahead, 0., top], None),
    ];
    Robot {
        at: [1000., 240.], heading: 0., body, mass: plan.mass, grip: 0.8,
        wheels: wheels.into_iter().flatten().collect(), mounts: mounts.into_iter().flatten().collect(), extra: Extra::new(),
    }
}

/// Puts the robot into the world. What its owner moved there stays where it is.
fn place(scene: &mut Scene, old: &Plan, new: &Plan, circuit: &Circuit) {
    scene.drop_missing(circuit);
    let (was, will) = (layout(old), layout(new));
    let r = &mut scene.robot;
    r.mass = will.mass;
    let ahead = if r.body.ahead == was.body.ahead || r.body.length != will.body.length { will.body.ahead } else { r.body.ahead };
    r.body = Body { height: r.body.height, clearance: r.body.clearance, extra: r.body.extra.clone(), ahead, ..will.body };
    for w in will.wheels {
        match r.wheels.iter_mut().find(|o| o.part == w.part) {
            Some(o) => {
                if was.wheels.iter().any(|b| b.part == w.part && b.at == o.at) {
                    o.at = w.at;
                }
                o.diameter = w.diameter;
            }
            None => r.wheels.push(w),
        }
    }
    for m in will.mounts {
        match r.mounts.iter_mut().find(|o| o.part == m.part) {
            Some(o) => if was.mounts.iter().any(|b| (b.part, b.at, b.on) == (m.part, o.at, o.on)) || o.on.is_some_and(|s| circuit.part(s).is_none()) {
                (o.at, o.on) = (m.at, m.on);
            },
            None => r.mounts.push(m),
        }
    }
    scene.adopt(circuit);
}

/// Works out the whole robot. `now` is the circuit and the world as they are, and `code` what
/// the pin checker found in the files of the project that are not the builder's.
pub fn build(plan: &Plan, board: &'static Board, now: &Circuit, world: Option<&Scene>, code: &crate::pins::Report) -> Result<Built, String> {
    if !wire::has_pads(board, plan) || board.has_camera() {
        return Err(format!("The {} has too few pins for a robot with a motor driver. Take another board.", board.name));
    }
    if wire::other_motors(plan, now) {
        return Err("The circuit has motors with wheels already, which the builder did not put there. Take them out of the circuit first, or start a new project with the robot builder.".into());
    }
    let old = plan.clone();
    let (mut plan, mut circuit) = (plan.clone(), now.clone());
    // While the plan still knows the parts that go away, their pins count as its own.
    let taken = wire::taken(&plan, &circuit, board, code);
    let before: Vec<_> = [false, true].iter().map(|lean| wire::pins_now(&plan, &circuit, board, &pins::signals(&plan, board, *lean))).collect();
    let steady = before[0].contains_key("LEFT_PWM") || before[1].is_empty();
    // Six pins for the motors, or four where there are not enough. It stays as it is wired.
    let ways = if steady { [false, true] } else { [true, false] };
    let mut missing = usize::MAX;
    let mut chosen = None;
    for lean in ways {
        let signals = pins::signals(&plan, board, lean);
        match pins::choose(&plan, board, &signals, &before[usize::from(lean)], &taken) {
            Ok(p) => {
                chosen = Some((signals, p));
                break;
            }
            Err(n) => missing = missing.min(n),
        }
    }
    let Some((signals, chosen)) = chosen else {
        return Err(format!("The {} has {missing} suitable pin{} too few for this. Take something off the robot, or use a board with more pins.", board.name, if missing == 1 { "" } else { "s" }));
    };
    wire::parts(&mut plan, &mut circuit, board);
    wire::connect(&plan, &mut circuit, board, &signals, &chosen)?;
    let mut scene = world.cloned().unwrap_or_else(|| {
        let mut s = Scene::of(&Circuit::default());
        s.robot = Robot { wheels: Vec::new(), mounts: Vec::new(), ..layout(&plan) };
        s.furnish();
        s
    });
    let mut kept = old;
    kept.parts = plan.parts.clone();
    place(&mut scene, &kept, &plan, &circuit);
    if plan.line && !scene.has_line() {
        scene.add_track();
    }
    let counts = circuit.part(plan.parts["left motor"]).map_or(330., |p| crate::motor::Motor::of(p).counts);
    let written = code::write(&plan, board, &signals, &chosen, counts);
    let pins = signals.iter().map(|s| (s.name, chosen[s.name])).collect();
    Ok(Built { plan, circuit, scene, pins, header: written.header, source: written.source })
}

/// The first program for a robot.
pub fn starter(plan: &Plan, board: &Board) -> String {
    code::starter(plan, board)
}

/// The library that turns the servo.
pub fn library(board: &Board) -> &'static str {
    if board.chip.is_esp() { "madhephaestus/ESP32Servo" } else { "arduino-libraries/Servo" }
}

fn is_ours(p: &std::path::Path) -> bool {
    p.file_name().is_some_and(|n| n == "robot.h" || n == "robot.cpp")
}

/// The plan of a project as it is now, with what was changed by hand since, or a first one.
pub fn current(project: &Project) -> Result<Plan, String> {
    let mut plan = Plan::load(&project.root).transpose()?.unwrap_or_default();
    let circuit = Circuit::load(&project.root, project.board).map_err(|e| format!("{e:#}"))?;
    plan.follow(&circuit, Scene::load(&project.root).transpose()?.as_ref());
    Ok(plan)
}

/// What a project would get, without writing it.
pub fn preview(project: &Project, plan: &Plan) -> Result<Built, String> {
    match project.kind {
        ProjectKind::PlatformIo | ProjectKind::Arduino => {}
        k => return Err(format!("The robot builder writes C++ for Arduino, and this is {}.", match k { ProjectKind::Rust => "a Rust project", ProjectKind::EspIdf => "an ESP-IDF project", _ => "not a sketch" })),
    }
    let circuit = Circuit::load(&project.root, project.board).map_err(|e| format!("{e:#}"))?;
    let scene = Scene::load(&project.root).transpose()?;
    let sources: Vec<(PathBuf, String)> = project.sources().into_iter().filter(|(p, _)| !is_ours(p)).collect();
    build(plan, project.board, &circuit, scene.as_ref(), &crate::pins::analyze(&sources, project.board))
}

/// Files to write, from the project's folder, with their text.
pub type Files = Vec<(PathBuf, String)>;

/// The files of a robot that differ from what is there. The main file is among them only while
/// it is still a first program that nobody changed, perhaps one for another board.
pub fn files(project: &Project, built: &Built) -> Result<Files, String> {
    let root = &project.root;
    let folder = if project.kind == ProjectKind::PlatformIo { PathBuf::from("src") } else { PathBuf::new() };
    let read = |p: &std::path::Path| disk::read_to_string(root.join(p)).ok();
    let mut out: Files = Vec::new();
    for (name, text) in [("robot.h", &built.header), ("robot.cpp", &built.source)] {
        let path = folder.join(name);
        if read(&path).is_some_and(|t| !t.starts_with(code::MARK)) {
            return Err(format!("{} is already there and is not the robot builder's. Give your file another name.", path.display()));
        }
        // A link could lead anywhere, also when nothing is there yet.
        if std::fs::symlink_metadata(root.join(&path)).is_ok_and(|m| m.is_symlink()) {
            return Err(format!("{} is a link, so it was left alone.", path.display()));
        }
        out.push((path, text.clone()));
    }
    let main = project.main_file().filter(|p| !is_ours(p)).and_then(|p| p.strip_prefix(root).map(|p| p.to_path_buf()).ok()).unwrap_or_else(|| folder.join("main.cpp"));
    let same = |a: &str, b: &str| a.replace("\r\n", "\n").trim() == b.trim();
    let old = Plan::load(root).and_then(Result::ok);
    let untouched = read(&main).is_none_or(|t| t.trim().is_empty() || old.is_some_and(|o| crate::board::BOARDS.iter().any(|b| same(&t, &code::starter(&o, b)))));
    if untouched {
        out.push((main, code::starter(&built.plan, project.board)));
    }
    if built.plan.looks && project.kind == ProjectKind::PlatformIo && let Some(ini) = read("platformio.ini".as_ref()) {
        out.push(("platformio.ini".into(), with_library(&ini, library(project.board))));
    }
    out.push((Scene::FILE.into(), built.scene.to_text()));
    out.push((Circuit::FILE.into(), serde_json::to_string_pretty(&built.circuit).map_err(|e| e.to_string())? + "\n"));
    // Last, so that a robot is only remembered once all of it is there.
    out.push((Plan::FILE.into(), built.plan.to_text()));
    out.retain(|(p, text)| read(p).is_none_or(|t| t != *text));
    Ok(out)
}

/// Whether the main file calls the robot's functions. If not, its owner should know how.
pub fn is_used(project: &Project) -> bool {
    project.sources().iter().any(|(p, t)| !is_ours(p) && t.contains("robot.h"))
}

/// Builds the robot into a project. Returns what was written.
pub fn apply(project: &Project, plan: &Plan) -> Result<(Built, Vec<PathBuf>), String> {
    let built = preview(project, plan)?;
    let files = files(project, &built)?;
    let mut done: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    for (path, text) in &files {
        let full = project.root.join(path);
        done.insert(path.clone(), disk::read_to_string(&full).ok());
        if let Err(e) = disk::write(&full, text) {
            // Half a robot is worse than none.
            for (p, old) in done {
                let full = project.root.join(p);
                let _ = match old { Some(t) => disk::write(&full, t), None => disk::remove_file(&full) };
            }
            return Err(format!("Cannot write {}: {e}. Nothing was changed.", path.display()));
        }
    }
    Ok((built, files.into_iter().map(|f| f.0).collect()))
}

/// Adds a library to platformio.ini, unless it is there.
fn with_library(ini: &str, library: &str) -> String {
    let short = library.rsplit('/').next().unwrap_or(library);
    if ini.lines().any(|l| l.contains(short) && !l.trim_start().starts_with([';', '#'])) {
        return ini.into();
    }
    let mut out = String::new();
    let mut done = false;
    for line in ini.split_inclusive('\n') {
        let first = line.split_once('=').filter(|(k, _)| !done && k.trim() == "lib_deps");
        match first {
            Some((_, v)) => {
                done = true;
                out += "lib_deps =\n";
                if !v.trim().is_empty() {
                    out += &format!("    {}\n", v.trim());
                }
                out += &format!("    {library}\n");
            }
            None => out += line,
        }
    }
    if !done {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out += &format!("lib_deps = {library}\n");
    }
    out
}

/// What the parts of the robot are called in the circuit, for a list of what was added.
pub fn names(built: &Built) -> Vec<(String, Kind)> {
    built.plan.parts.iter().filter_map(|(role, id)| Some((role.clone(), built.circuit.part(*id)?.kind))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_joins_those_that_are_there() {
        let lib = "a/ESP32Servo";
        assert_eq!(with_library("[env:x]\nboard = y\n", lib), "[env:x]\nboard = y\nlib_deps = a/ESP32Servo\n");
        let one = with_library("lib_deps = b/Other\nboard = y", lib);
        assert_eq!(one, "lib_deps =\n    b/Other\n    a/ESP32Servo\nboard = y");
        assert_eq!(with_library(&one, lib), one);
        assert_eq!(with_library("lib_deps =\n    b/Other\n", lib), "lib_deps =\n    a/ESP32Servo\n    b/Other\n");
    }
}
