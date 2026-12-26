//! With small libraries made up here, so that nothing has to be downloaded.

use super::*;
use crate::board::by_id;
use crate::project::{Template, create};
use crate::sim::{self, Plan, Unavailable};
use std::cell::RefCell;
use std::process::Command;

thread_local! {
    /// In place of the libraries of whoever runs the tests.
    pub static USER: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn put(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn project(source: &str) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    fs::write(p.root.join("src/main.cpp"), source).unwrap();
    (dir, p)
}

/// The downloaded libraries of the project.
fn deps(p: &Project) -> PathBuf {
    let ini = fs::read_to_string(p.root.join("platformio.ini")).unwrap();
    libdeps(p, &environment(&ini).0).unwrap()
}

fn plan(p: &Project) -> Plan {
    sim::plan(p).unwrap_or_else(|e| panic!("{}", why(e)))
}

fn why(e: Unavailable) -> String {
    match e {
        Unavailable::Other(why) => why,
        Unavailable::Missing(m) => m.tool.into(),
    }
}

fn build(plan: &Plan) {
    for step in &plan.steps {
        let out = Command::new(&step.program).args(&step.args).current_dir(&plan.dir).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}

const SKETCH: &str = "#include <Arduino.h>\n#include <Gauge.h>\nGauge g;\nvoid setup() { Serial.println(g.read()); }\nvoid loop() {}\n";

/// `Gauge` uses `Lines`, and both hold files that must not be compiled.
fn gauge(dir: &Path) {
    put(dir, &[
        ("Gauge/library.properties", "name=Gauge\narchitectures=*\n"),
        ("Gauge/src/Gauge.h", "#pragma once\n#include <Lines.h>\nstruct Gauge { int read(); };\n"),
        ("Gauge/src/Gauge.cpp", "#include \"Gauge.h\"\n#include \"inner/scale.h\"\n#ifdef __AVR__\n#include <avr/io.h>\n#endif\nint Gauge::read() { return scale(lines()); }\n"),
        ("Gauge/src/inner/scale.h", "#pragma once\n#ifdef __cplusplus\nextern \"C\"\n#endif\nint scale(int);\n"),
        ("Gauge/src/inner/scale.c", "#include <Arduino.h>\n#include \"scale.h\"\nint scale(int class) { return class * 2; }\n"),
        ("Gauge/examples/Show/Show.cpp", "#error an example\n"),
        ("Gauge/test/test.cpp", "#error a test\n"),
        ("Lines/library.properties", "name=Lines\narchitectures=avr,esp32\n"),
        ("Lines/Lines.h", "#pragma once\n#include <Arduino.h>\n#include <SPI.h>\nint lines();\n"),
        ("Lines/Lines.cpp", "#include \"Lines.h\"\nint more();\nint lines() { return more(); }\n"),
        ("Lines/utility/more.cpp", "int more() { return 21; }\n"),
        ("Lines/extras/tool.cpp", "#error not for the chip\n"),
        ("Unused/Unused.h", "#include <Nowhere.h>\n"),
        ("Unused/Unused.cpp", "#error nobody includes this\n"),
    ]);
}

fn parts(plan: &Plan) -> Vec<String> {
    let mut names: Vec<String> = plan.steps.iter().filter(|s| s.args.iter().any(|a| a == "-c"))
        .map(|s| Path::new(&s.args[s.args.iter().position(|a| a == "-c").unwrap() + 1]).file_name().unwrap().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn compiles_what_the_sketch_includes_once() {
    let (_dir, p) = project(SKETCH);
    gauge(&deps(&p));
    let first = plan(&p);
    assert_eq!(parts(&first), ["Gauge.cpp", "Lines.cpp", "more.cpp", "scale.c"]);
    assert_eq!(first.notes, ["Compiles the project's real libraries: Gauge, Lines."]);
    build(&first);
    let second = plan(&p);
    assert_eq!(second.steps.len(), 1, "only the sketch is left");
    build(&second);
    // A header counts for all that see it, a source only for itself.
    put(&deps(&p), &[("Lines/utility/more.cpp", "int more() { return 22; }\n")]);
    assert_eq!(parts(&plan(&p)), ["more.cpp"]);
    put(&deps(&p), &[("Lines/Lines.h", "#pragma once\n#include <Arduino.h>\nint lines();\n// new\n")]);
    assert_eq!(parts(&plan(&p)), ["Gauge.cpp", "Lines.cpp", "more.cpp", "scale.c"]);
    let objects = fs::read_dir(p.root.join(OBJECTS)).unwrap().count();
    assert_eq!(objects, 0, "what no longer fits is gone");
}

#[test]
fn a_debug_build_uses_the_same_libraries() {
    let (_dir, p) = project(SKETCH);
    gauge(&deps(&p));
    let usual = plan(&p);
    let (steps, program) = crate::debug::simulated::for_debugging(usual.steps.clone(), &usual.program);
    let mut debug = plan(&p);
    (debug.steps, debug.program) = (steps, program);
    build(&debug);
    assert!(debug.program.is_file() && !usual.program.exists());
    // What it compiled of the libraries is as good for the usual build.
    let again = plan(&p);
    assert_eq!(again.steps.len(), 1);
    assert!(usual.steps[..usual.steps.len() - 1].iter().all(|s| debug.steps.contains(s)));
    build(&again);
}

#[test]
fn the_lib_folder_and_library_json_count_too() {
    let (_dir, p) = project("#include <Arduino.h>\n#include <Own.h>\nvoid setup() { own(); }\nvoid loop() {}\n");
    put(&p.root, &[
        ("include/settings.h", "#define SIZE 4\n"),
        ("lib/Own/library.json", r#"{"name": "Own", "build": {"srcDir": "code", "srcFilter": ["+<*>", "-<pc/>"], "flags": ["-DLEVEL=3", "-include /etc/passwd", "-D", "NAMED"]}}"#),
        ("lib/Own/code/Own.h", "int own();\n"),
        ("lib/Own/code/own.cpp", "#include \"settings.h\"\n#ifndef NAMED\n#error\n#endif\nint own() { return LEVEL + SIZE; }\n"),
        ("lib/Own/code/pc/own.cpp", "#error for a PC\n"),
        ("lib/Idle/idle.cpp", "#error nobody includes this\n"),
    ]);
    let made = plan(&p);
    assert_eq!(parts(&made), ["own.cpp"]);
    assert!(made.steps.iter().all(|s| !s.args.iter().any(|a| a.contains("passwd"))), "only -D is taken over");
    build(&made);
    put(&p.root, &[("include/settings.h", "#define SIZE 5\n")]);
    assert_eq!(parts(&plan(&p)), ["own.cpp"], "a setting of the project changed");
}

#[test]
fn an_arduino_sketch_uses_the_users_folder_but_assistants_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("sketch");
    put(&root, &[("sketch.ino", "#include <Gauge.h>\nGauge g;\nvoid setup() { g.read(); }\nvoid loop() {}\n")]);
    let user = dir.path().join("Arduino");
    gauge(&user.join("libraries"));
    USER.with(|u| *u.borrow_mut() = Some(user.clone()));
    let p = Project::open(&root).unwrap();
    let made = plan(&p);
    assert_eq!(parts(&made).len(), 4);
    build(&made);
    let inside = sim::plan_inside(&p).unwrap_or_else(|e| panic!("{}", why(e)));
    assert!(parts(&inside).is_empty() && inside.notes[0].contains("Assistants cannot use"), "{:?}", inside.notes);
    assert!(!inside.steps.iter().flat_map(|s| &s.args).any(|a| a.contains("Arduino/libraries")));
    USER.with(|u| *u.borrow_mut() = None);
}

#[test]
fn a_library_that_is_not_downloaded_is_named() {
    let (_dir, p) = project("#include <Arduino.h>\n#include <PID_v1.h>\nvoid setup() {}\nvoid loop() {}\n");
    let ini = fs::read_to_string(p.root.join("platformio.ini")).unwrap();
    fs::write(p.root.join("platformio.ini"), ini + "lib_deps =\n    br3ttb/PID@^1.2.1\n    https://example.com/x/Other.git#v1\n").unwrap();
    let Err(e) = sim::plan(&p) else { panic!("it has the library") };
    let text = why(e);
    assert!(text.contains("PID_v1.h") && text.contains("PID, Other") && text.contains("pio pkg install"), "{text}");
    put(&deps(&p), &[("PID/PID_v1.h", ""), ("PID/PID_v1.cpp", "")]);
    assert_eq!(parts(&plan(&p)), ["PID_v1.cpp"]);
    // Not named in lib_deps, and one that the chip's own software has.
    fs::write(p.root.join("src/main.cpp"), "#include <Arduino.h>\n#include <Nowhere.h>\n#include <SD.h>\n").unwrap();
    put(&deps(&p), &[("Other/x.h", "")]);
    let notes = plan(&p).notes.join("\n");
    assert!(notes.contains("No library has Nowhere.h") && notes.contains("SD.h belongs to the ESP32"), "{notes}");
}

/// Solder's own version stays if there is no other, or the other cannot work.
#[test]
fn the_real_library_replaces_solders_version_if_it_is_whole() {
    let (_dir, p) = project("#include <Arduino.h>\n#include <Adafruit_SSD1306.h>\nvoid setup() {}\nvoid loop() {}\n");
    let own = plan(&p);
    assert!(own.steps.len() == 1 && own.notes.is_empty());
    let real = ("Adafruit SSD1306/Adafruit_SSD1306.h", "#include <Adafruit_Part.h>\n");
    put(&deps(&p), &[real, ("Adafruit SSD1306/Adafruit_SSD1306.cpp", "#include \"Adafruit_SSD1306.h\"\n")]);
    let made = plan(&p);
    assert!(made.steps.len() == 1 && made.notes[0].contains("Solder uses its own version"), "{:?}", made.notes);
    assert!(!made.steps[0].args.iter().any(|a| a.contains("Adafruit SSD1306")));
    put(&deps(&p), &[("Adafruit Part/Adafruit_Part.h", "")]);
    assert_eq!(parts(&plan(&p)), ["Adafruit_SSD1306.cpp"]);
}

#[test]
fn nothing_leads_out_of_the_project() {
    let (_dir, p) = project("#include <Arduino.h>\n#include \"../../outside.h\"\nvoid setup() {}\nvoid loop() {}\n");
    put(p.root.parent().unwrap(), &[("outside.h", "#include <secret_name.h>\n"), ("away/X/X.h", "")]);
    assert!(!plan(&p).notes.join("\n").contains("secret_name"));
    for ini in ["[env:../../../away]\n", "[platformio]\ndefault_envs = ../../../away\n[env:x]\n", "[env:..]\n"] {
        assert_eq!(environment(ini).0, "", "{ini}");
    }
    assert!(!within(Path::new("/a/b/../../c"), Path::new("/a/b")) && within(Path::new("/a/b/x/../c"), Path::new("/a/b")));
}

#[test]
fn settings_and_patterns() {
    let ini = "[platformio]\ndefault_envs = two, one\n[env]\nlib_deps = a/Common @ ^1.0\n[env:one]\nlib_deps = x/One\n[env:two]\nlib_deps =\n    Two Words ; why\n    ${env.lib_deps}\n    ; x/Off\n";
    let (env, names) = environment(ini);
    assert_eq!((env.as_str(), names.iter().map(|n| plain(n)).collect::<Vec<_>>()), ("two", vec!["Common".to_string(), "Two Words".into()]));
    for (filter, path, yes) in [("+<*>", "a/b.c", true), ("+<*> -<a/>", "a/b.c", false), ("+<*.c>", "x.c", true), ("+<*.c>", "a/x.c", false),
        ("+<**/x.c>", "a/b/x.c", true), ("-<*> +<sub/*.c>", "sub/x.c", true), ("+<a?.c>", "ab.c", true), ("", "a.c", false)] {
        assert_eq!(wanted(filter, path), yes, "{filter} {path}");
    }
}
