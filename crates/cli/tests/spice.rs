//! `solder-cli spice` as a user types it. What needs ngspice is skipped without it:
//! put it on the PATH, or name it in SOLDER_NGSPICE.

use std::path::Path;
use std::process::{Command, Output};

fn solder(dir: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_solder-cli"));
    c.arg("spice").args(args).current_dir(dir);
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into()
}

/// None without ngspice.
fn simulated(dir: &Path, args: &[&str]) -> Option<Output> {
    let o = solder(dir, args);
    if err(&o).contains("ngspice is not installed") {
        println!("SKIPPED: ngspice is not installed");
        return None;
    }
    Some(o)
}

#[test]
fn from_example_to_netlist_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    assert!(out(&solder(d, &["example"])).contains("buck-converter"));
    assert!(solder(d, &["example", "rc-low-pass"]).status.success());
    let again = solder(d, &["example", "rc-low-pass"]);
    assert!(!again.status.success() && err(&again).contains("--output"), "never writes over a drawing");
    let check = solder(d, &["check", "rc-low-pass.schem"]);
    assert!(check.status.success() && out(&check).contains("No mistakes"));
    let n = solder(d, &["netlist", "rc-low-pass.schem"]);
    assert!(out(&n).contains("\nR1 in out 1k\n"), "{}", out(&n));
    std::fs::write(d.join("a.cir"), &n.stdout).unwrap();
    assert!(solder(d, &["import", "a.cir"]).status.success());
    assert!(out(&solder(d, &["netlist", "a.schem"])).contains("R1 in out 1k"));
}

#[test]
fn mistakes_have_a_place() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(d.join("bad.cir"), "Title\nV1 a 0 1\nR1 a\n.end\n").unwrap();
    let o = solder(d, &["check", "bad.cir"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("error: bad.cir:3: "), "{}", err(&o));
    let o = solder(d, &["check", "gone.cir"]);
    assert!(err(&o).contains("cannot read gone.cir"));
    let o = solder(d, &["run", "bad.cir", "--measure", "size"]);
    assert!(err(&o).contains("high-corner"), "{}", err(&o));
}

#[test]
fn runs_and_measures() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    assert!(solder(d, &["example", "rc-low-pass"]).status.success());
    let Some(o) = simulated(d, &["run", "rc-low-pass.schem", "--ac", "dec 20 10 1meg", "--plot", "v(out)", "-m", "high-corner"]) else { return };
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("high-corner  1.59 kHz") || out(&o).contains("high-corner  1.591 kHz") || out(&o).contains("high-corner  1.592 kHz"), "{}", out(&o));
    let o = solder(d, &["run", "rc-low-pass.schem", "--tran", "10u 1m", "--csv", "--plot", "v(out)"]);
    let t = out(&o);
    assert!(t.lines().count() > 50 && t.starts_with("time,v(out)\n"), "{t}");
    // Every step has its own plot.
    let o = solder(d, &["run", "rc-low-pass.schem", "--op", "--step", "R1 1k 3k 1k"]);
    assert_eq!(out(&o).matches(", R1 = ").count(), 3, "{}", out(&o));
    let o = solder(d, &["run", "rc-low-pass.schem", "--tran", "oops"]);
    assert!(!o.status.success() && err(&o).contains("--tran"), "{}", err(&o));
}

#[test]
fn a_strange_file_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(d.join("x.cir"), "Title\nV1 a 0 1\nR1 a 0 1k\n.op\n.control\nshell touch started\n.endc\n.end\n").unwrap();
    let Some(o) = simulated(d, &["run", "x.cir"]) else { return };
    assert!(!d.join("started").exists());
    assert!(err(&o).contains("--allow-programs"), "{}", err(&o));
    assert!(out(&o).contains("v(a)"), "the rest runs: {}", out(&o));
}
