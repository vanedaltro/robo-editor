//! `solder-cli machine` as a user types it.

use std::path::Path;
use std::process::{Command, Output};

fn solder(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_solder-cli")).arg("machine").args(args).current_dir(dir).output().unwrap()
}

/// A circuit file somewhere above is no reason to write there.
#[test]
fn the_files_come_where_the_user_is() {
    let dir = tempfile::tempdir().unwrap();
    let here = dir.path().join("here");
    std::fs::create_dir(&here).unwrap();
    std::fs::write(dir.path().join("stray.cir"), "t\nV1 a 0 1\nR1 a 0 1\n.op\n").unwrap();
    assert!(solder(&here, &["new", "Lamp"]).status.success());
    assert!(here.join("lamp.fsm").exists() && !dir.path().join("lamp.fsm").exists());
    // A project above is one.
    std::fs::write(dir.path().join("platformio.ini"), "").unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/main.cpp"), "void setup() {}\n").unwrap();
    assert!(solder(&here, &["new", "Door"]).status.success());
    assert!(dir.path().join("src/door.fsm").exists());
}

#[test]
fn from_an_example_to_code_and_a_picture() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = |name: &str| std::fs::read_to_string(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(solder(d, &["new", "Lamp", "--example", "traffic-light"]).status.success());
    assert!(text("lamp.cpp").contains("void Lamp::update()"));
    assert!(!solder(d, &["new", "Serial"]).status.success());
    // The language changes, and the old code goes.
    std::fs::write(d.join("lamp.fsm"), text("lamp.fsm").replace("\"Lamp\"", "\"Light\"")).unwrap();
    assert!(solder(d, &["generate", "lamp.fsm"]).status.success());
    assert!(text("light.h").contains("class Light") && !d.join("lamp.cpp").exists());
    assert!(solder(d, &["draw", "lamp.fsm"]).status.success());
    assert!(text("lamp.svg").starts_with("<svg"));
    let start = text("lamp.fsm").lines().find(|l| l.starts_with("start")).unwrap().to_string();
    std::fs::write(d.join("lamp.fsm"), text("lamp.fsm").replace(&start, "start = \"Gone\"")).unwrap();
    let o = solder(d, &["check", "lamp.fsm"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("does not exist"));
    let before = text("light.cpp");
    assert!(!solder(d, &["generate", "lamp.fsm"]).status.success());
    assert_eq!(before, text("light.cpp"), "a machine with mistakes writes nothing");
}
