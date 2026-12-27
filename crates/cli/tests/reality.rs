//! `solder-cli compare` from start to end.

use std::path::Path;
use std::process::{Command, Output};

fn cli(dir: &Path, args: &[&str]) -> (bool, String) {
    let Output { status, stdout, stderr } = Command::new(env!("CARGO_BIN_EXE_solder-cli")).args(args).current_dir(dir).output().unwrap();
    (status.success(), String::from_utf8_lossy(&stdout).into_owned() + &String::from_utf8_lossy(&stderr))
}

#[test]
fn a_recording_is_compared() {
    let dir = tempfile::tempdir().unwrap();
    let list = cli(dir.path(), &["list"]).1;
    let template = list.split_whitespace().find(|w| w.contains("motor")).unwrap().to_string();
    let (ok, said) = cli(dir.path(), &["new", "robot", "--template", &template]);
    assert!(ok, "{said}");
    let root = dir.path().join("robot");
    let (ok, said) = cli(&root, &["compare"]);
    assert!(!ok && said.contains("monitor --record"), "{said}");
    std::fs::write(root.join("other.csv"), "time_s,height\n0,1\n1,2\n").unwrap();
    let (ok, said) = cli(&root, &["compare", "--with", "other.csv"]);
    assert!(!ok && said.contains("in common"), "{said}");
    // It reaches its speed far too late for this motor.
    let slow: String = (0..60).map(|i| format!("{},{}\n", i * 50, i * 2)).collect();
    std::fs::write(root.join("measured.csv"), format!("time_ms,rpm\n{slow}")).unwrap();
    let (ok, said) = cli(&root, &["compare"]);
    assert!(ok && said.contains("rpm: ") && said.contains("% apart"), "{said}");
    assert!(!cli(&root, &["compare", "--within", "5"]).0);
    assert!(cli(&root, &["compare", "--within", "500"]).0);
    let (ok, said) = cli(&root, &["compare", "--write"]);
    assert!(!ok && said.contains("--match"), "{said}");
}
