//! `solder-cli test` and `tune` as a user types them, or a script.

use std::path::Path;
use std::process::{Command, Output};

fn solder(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_solder-cli")).args(args).current_dir(dir).output().unwrap()
}
fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

#[test]
fn a_test_fails_a_script_until_the_search_mends_the_code() {
    let dir = tempfile::tempdir().unwrap();
    assert!(solder(dir.path(), &["new", "motor", "--template", "motor-speed"]).status.success());
    let d = dir.path().join("motor");
    let main = d.join("src/main.cpp");
    let code = std::fs::read_to_string(&main).unwrap().replace("float kp = 1.2;", "float kp = 0.1;").replace("float ki = 4.0;", "float ki = 0.2;");
    std::fs::write(&main, &code).unwrap();
    let o = solder(&d, &["test"]);
    assert!(!o.status.success() && said(&o).contains("FAILED  Reaches its speed"), "{}", said(&o));
    let o = solder(&d, &["tune", "--tries", "24", "--value", "kp", "--value", "ki"]);
    assert!(o.status.success() && said(&o).contains("Nothing was written"), "{}", said(&o));
    assert_eq!(std::fs::read_to_string(&main).unwrap(), code);
    let o = solder(&d, &["tune", "--tries", "24", "--value", "kp", "--value", "ki", "--write"]);
    assert!(o.status.success() && said(&o).contains("Wrote k"), "{}", said(&o));
    let o = solder(&d, &["test", "--only", "Reaches its speed"]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(!solder(&d, &["test", "--only", "x"]).status.success());
    assert!(!solder(&d, &["test", "--new"]).status.success(), "it never replaces tests");
    std::fs::write(d.join("tests.json"), "{\"tests\": [{\"name\": \"a\", \"seconds\": 1, \"expect\": [\"always rpm\", \"rpm\"]}]}").unwrap();
    assert!(said(&solder(&d, &["check"])).contains("begins with always"));
}
