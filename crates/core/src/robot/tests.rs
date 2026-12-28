use super::build::*;
use super::*;
use crate::board::{BOARDS, by_id};
use crate::pins::Severity;
use crate::project::{Project, Template, create};

fn project(dir: &tempfile::TempDir, name: &str, board: &str) -> Project {
    let p = create(dir.path(), name, Template::Blink, by_id(board).unwrap()).unwrap();
    // A project without a program, a circuit or a world of its own.
    std::fs::remove_file(p.root.join("src/main.cpp")).unwrap();
    std::fs::remove_file(p.root.join(Circuit::FILE)).unwrap();
    p
}

fn plan(wheels: u8, with: &[&str]) -> Plan {
    let mut p = Plan { wheels, distance: false, ..Plan::default() };
    with.iter().for_each(|k| p.set(k, 1.).unwrap());
    p
}

const ALL: &[&str] = &["encoders", "distance", "looks", "line", "bumpers", "motion"];

fn plans() -> Vec<Plan> {
    vec![plan(2, &[]), plan(4, &[]), plan(2, &["distance"]), plan(2, &["line", "distance"]), plan(2, &["looks", "bumpers"]), plan(4, &["encoders", "distance"]), plan(2, &["motion", "line"]), plan(2, ALL), plan(4, ALL)]
}

#[test]
fn robots_are_sound_on_every_board() {
    let dir = tempfile::tempdir().unwrap();
    let mut built = 0;
    for b in BOARDS {
        let p = project(&dir, b.id, b.id);
        for (i, plan) in plans().iter().enumerate() {
            let what = format!("{} with plan {i}", b.id);
            let made = match preview(&p, plan) {
                Ok(m) => m,
                Err(e) => {
                    assert!(b.has_camera() || e.contains("too few"), "{what}: {e}");
                    assert!(b.has_camera() || i > 1, "{what}: {e}");
                    continue;
                }
            };
            built += 1;
            let sources = [("robot.h".into(), made.header.clone()), ("robot.cpp".into(), made.source.clone()), ("main.cpp".into(), starter(&made.plan, b))];
            let code = crate::pins::analyze(&sources, b);
            assert!(code.issues.is_empty(), "{what}: {:?}\n{}", code.issues, made.header);
            let faults = crate::check::check(&made.circuit, b, &code);
            assert!(faults.is_empty(), "{what}: {faults:?}");
            let wrong = crate::world::check::check(&made.scene, &made.circuit);
            assert!(wrong.is_empty(), "{what}: {wrong:?}");
            for part in &made.circuit.parts {
                assert!(part.kind.columns().is_some() || part.kind == Kind::Board || made.circuit.is_free(part, b), "{what}: {} is on top of another part", part.kind.spec().name);
            }
            // Built again, nothing changes.
            let again = build(&made.plan, b, &made.circuit, Some(&made.scene), &crate::pins::Report::default()).unwrap();
            assert_eq!((&again.circuit, &again.scene, &again.header), (&made.circuit, &made.scene, &made.header), "{what}");
        }
    }
    assert!(built > 100, "{built}");
}

#[test]
fn it_follows_what_was_changed_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let p = project(&dir, "robot", "arduino-uno");
    let (made, files) = apply(&p, &plan(2, &["distance"])).unwrap();
    assert!(files.contains(&"src/main.cpp".into()) && files.contains(&"world.json".into()));
    let b = p.board;
    // The owner moves the wire of the trigger, adds an LED, moves the sensor and weighs the robot.
    let (mut c, mut s) = (made.circuit, made.scene);
    let sonar = made.plan.parts["distance"];
    let trig = made.pins.iter().find(|p| p.0 == "TRIG_PIN").unwrap().1;
    let board = c.board_part().unwrap().id;
    let at = |c: &Circuit, name: &str| crate::circuit::End { part: board, terminal: c.part(board).unwrap().terminal(name, b).unwrap() };
    let (from, to) = (at(&c, &b.pin(trig)), at(&c, "A3"));
    let wire = c.wires.iter_mut().find(|w| w.b == from).unwrap();
    wire.b = to;
    let led = c.add(Kind::Led, 100, 40);
    let free = (2..14).find(|n| made.pins.iter().all(|p| p.1 != *n)).unwrap();
    let d = at(&c, &b.pin(free));
    c.connect(crate::circuit::End { part: led, terminal: 0 }, d, 0);
    s.robot.mounts[0].at = [100., 30., 40.];
    s.robot.mass = 750.;
    c.save(&p.root).unwrap();
    s.save(&p.root).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), "#include \"robot.h\"\nvoid setup() { beginRobot(); }\nvoid loop() {}\n").unwrap();

    let mut now = current(&p).unwrap();
    assert_eq!((now.mass, now.distance), (750., true));
    ["line", "bumpers", "looks"].iter().for_each(|k| now.set(k, 1.).unwrap());
    let (made, files) = apply(&p, &now).unwrap();
    assert!(!files.contains(&"src/main.cpp".into()), "its owner wrote it");
    assert!(made.header.contains("const int TRIG_PIN = A3;"), "{}", made.header);
    assert!(made.pins.iter().all(|p| p.1 != free), "the LED keeps its pin");
    assert_eq!(made.plan.parts["distance"], sonar);
    assert!(made.circuit.part(led).is_some() && made.scene.has_line());
    assert_eq!(made.scene.robot.mounts.iter().find(|m| m.part == sonar).unwrap().at, [100., 30., 40.]);
    assert!(std::fs::read_to_string(p.root.join("platformio.ini")).unwrap().contains("arduino-libraries/Servo"));

    // And without them again, the LED is all that is left beside the first robot.
    let mut now = current(&p).unwrap();
    ["line", "bumpers", "looks"].iter().for_each(|k| now.set(k, 0.).unwrap());
    let (made, _) = apply(&p, &now).unwrap();
    assert_eq!(made.circuit.parts.iter().filter(|p| matches!(p.kind, Kind::Servo | Kind::Button | Kind::LineSensor | Kind::Regulator)).count(), 0);
    let faults = crate::check::check(&made.circuit, b, &crate::pins::Report::default());
    assert!(faults.iter().all(|f| f.severity != Severity::Error || f.part == led), "{faults:?}");
}

#[test]
fn it_leaves_alone_what_is_not_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "line", Template::LineFollower, &BOARDS[0]).unwrap();
    assert!(apply(&p, &Plan::default()).unwrap_err().contains("motors with wheels already"));
    let p = project(&dir, "own", "arduino-uno");
    std::fs::write(p.root.join("src/robot.h"), "int mine;").unwrap();
    assert!(apply(&p, &Plan::default()).unwrap_err().contains("not the robot builder's"));
    assert!(!p.root.join(Plan::FILE).exists() && !p.root.join("src/robot.cpp").exists());
    let p = create(dir.path(), "rust", Template::RustBlink, &BOARDS[0]).unwrap();
    assert!(apply(&p, &Plan::default()).unwrap_err().contains("Rust"));
}

#[test]
fn plans_have_limits_and_advice() {
    let mut p = Plan::default();
    assert!(p.set("battery", 20.).unwrap_err().contains("13.5") && p.set("wheels", 3.).is_err() && p.set("arms", 1.).is_err());
    p.set("looks", 1.).unwrap();
    p.set("distance", 0.).unwrap();
    assert!(!p.looks);
    let text = p.to_text();
    assert_eq!(Plan::from_text(&text).unwrap(), p);
    assert!(Plan::from_text(&text.replace("\"wheels\": 2", "\"wheels\": 5")).is_err());
    assert!(Plan::from_text(&text.replace("\"solder_robot\": 1", "\"solder_robot\": 9")).unwrap_err().contains("newer"));
    let uno = by_id("arduino-uno").unwrap();
    assert!(p.advice().is_empty(), "{:?}", p.advice());
    p.set("mass", 10000.).unwrap();
    p.set("stall", 0.1).unwrap();
    assert!(p.advice()[0].contains("too weak"));
    p.set("stall", 10.).unwrap();
    assert!(p.advice().iter().any(|a| a.contains("TB6612")));
    assert!(p.power(&BOARDS[0]).contains("USB") && p.power(uno).contains("VIN"));
}

/// The compiler of this computer has nothing to say about the code, on any kind of board.
#[test]
fn a_compiler_likes_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let boards = ["esp32-devkit-v1", "esp32-c3-devkitm-1", "arduino-uno", "arduino-mega", "arduino-uno-r4-minima", "arduino-due", "arduino-zero", "arduino-nano-esp32"];
    let jobs: Vec<(&str, usize)> = boards.iter().enumerate().flat_map(|(n, b)| (0..plans().len()).filter(move |i| (n + i) % 3 == 0 || *i == 7).map(move |i| (*b, i))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some((b, i)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let p = project(&dir, &format!("{b}-{i}"), b);
                    let Ok(_) = apply(&p, &plans()[*i]) else { continue };
                    let plan = crate::sim::plan(&p).unwrap_or_else(|_| panic!("no compiler"));
                    let step = plan.steps.last().unwrap();
                    let mut args: Vec<&String> = step.args.iter().filter(|a| !a.ends_with("runtime.cpp") && !a.ends_with("net.cpp") && *a != "-pthread").collect();
                    if let Some(i) = args.iter().position(|a| *a == "-o") {
                        args.drain(i..i + 2);
                    }
                    let out = std::process::Command::new(&step.program).arg("-fsyntax-only").args(args).current_dir(&p.root).output().unwrap();
                    let log = String::from_utf8_lossy(&out.stderr);
                    assert!(out.status.success() && !log.contains("warning"), "{b} with plan {i}: {log}");
                    done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
    });
    assert!(done.into_inner() > 20);
}

#[test]
fn another_board_gets_its_own_first_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = project(&dir, "r", "esp32-devkit-v1");
    let old = p.board;
    build::apply(&p, &plan(4, &["looks"])).unwrap();
    let main = p.root.join("src/main.cpp");
    let read = || std::fs::read_to_string(&main).unwrap();
    assert!(read().contains("printf"));
    let uno = crate::board::by_id("arduino-uno").unwrap();
    let switch = |p: &mut Project, from: &'static Board, to: &'static Board| {
        let mut c = Circuit::load(&p.root, from).unwrap();
        p.set_board(to).unwrap();
        c.change_board(from, to);
        c.save(&p.root).unwrap();
        build::apply(p, &build::current(p).unwrap()).unwrap();
    };
    switch(&mut p, old, uno);
    // Only the ESP32's Serial has printf.
    assert!(!read().contains("printf") && read().contains("beginRobot"));
    std::fs::write(&main, read() + "// mine\n").unwrap();
    let mine = read();
    switch(&mut p, uno, old);
    assert_eq!(read(), mine);
}
