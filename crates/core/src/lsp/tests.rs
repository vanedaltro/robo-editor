use super::*;
use crate::board::by_id;
use crate::project::{Template, create};
use std::sync::mpsc::{Receiver, RecvTimeoutError};

/// Answers take a second, but rust-analyzer waits for cargo's lock while other builds run.
const PATIENCE: Duration = Duration::from_secs(180);

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    client: Client,
    rx: Receiver<Event>,
}

impl Rig {
    /// `None`, with the reason printed, where the server does not run.
    fn new(files: &[(&str, &str)]) -> Option<Self> {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::disk::canonicalize(dir.path()).unwrap().join("robot é");
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self::open(dir, root)
    }

    fn open(dir: tempfile::TempDir, root: PathBuf) -> Option<Self> {
        let (tx, rx) = channel();
        let client = Client::start(Project::open(&root).unwrap(), move |e| drop(tx.send(e)));
        let rig = Self { _dir: dir, root, client, rx };
        match rig.wait(|e| matches!(e, Event::Ready { .. } | Event::Off { .. })) {
            Event::Off { why, fix } => {
                eprintln!("skipped: {why} {fix}");
                None
            }
            _ => Some(rig),
        }
    }

    fn wait(&self, mut wanted: impl FnMut(&Event) -> bool) -> Event {
        let end = Instant::now() + PATIENCE;
        loop {
            match self.rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(e) if wanted(&e) => return e,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => panic!("the language server took too long"),
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn diagnostics(&self, name: &str, wanted: impl Fn(&[Diagnostic]) -> bool) -> Vec<Diagnostic> {
        let path = self.root.join(name);
        match self.wait(|e| matches!(e, Event::Diagnostics(p, d) if *p == path && wanted(d))) {
            Event::Diagnostics(_, d) => d,
            _ => unreachable!(),
        }
    }

    fn open_file(&self, name: &str) -> String {
        let text = std::fs::read_to_string(self.root.join(name)).unwrap();
        self.client.sync(&self.root.join(name), &text);
        text
    }

    /// clangd offers only words until it has read the headers, which is an error here.
    fn complete(&self, name: &str, at: Position) -> Vec<Completion> {
        let end = Instant::now() + PATIENCE;
        loop {
            match answer(|tx| self.client.completion(&self.root.join(name), at, move |r| drop(tx.send(r)))) {
                Ok(items) => return items,
                Err(e) => assert!(Instant::now() < end, "{e}"),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn hover(&self, name: &str, at: Position) -> Option<Hover> {
        answer(|tx| self.client.hover(&self.root.join(name), at, move |r| drop(tx.send(r)))).unwrap()
    }

    /// Without an answer while the server still reads the file.
    fn signature(&self, name: &str, at: Position) -> Help {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Ok(Some(help)) = answer(|tx| self.client.signature(&self.root.join(name), at, move |r| drop(tx.send(r)))) {
                return help;
            }
            assert!(Instant::now() < end, "no parameters");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn define(&self, name: &str, at: Position) -> Vec<Target> {
        answer(|tx| self.client.definition(&self.root.join(name), at, move |r| drop(tx.send(r)))).unwrap()
    }

    /// The index of other files fills in the background, so this asks again.
    fn define_in(&self, name: &str, at: Position, file: &str) -> Target {
        let end = Instant::now() + PATIENCE;
        loop {
            let found = self.define(name, at);
            if let Some(t) = found.iter().find(|t| t.path == self.root.join(file)) {
                return t.clone();
            }
            assert!(Instant::now() < end, "not found in {file}: {found:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn answer<T>(ask: impl FnOnce(Sender<Result<T>>) -> Pending) -> Result<T> {
    let (tx, rx) = channel();
    let _pending = ask(tx);
    rx.recv_timeout(PATIENCE).expect("no answer")
}

/// The place just after `needle`.
fn after(text: &str, needle: &str) -> Position {
    let i = text.find(needle).unwrap_or_else(|| panic!("no {needle}")) + needle.len();
    let (line, column) = crate::source::LineIndex::new(text).position(i);
    Position { line, column }
}

fn root_files(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

const INI: &str = "[env:x]\nplatform = espressif32\nboard = esp32dev\nframework = arduino\n";
const MAIN: &str = "#include <Arduino.h>\n#include \"motor.h\"\n\nvoid setup() {\n  Serial.begin(115200);\n  /* 🤖é */ setSpeed(10);\n}\n\nvoid loop() {\n  delay(5);\n}\n";
const MOTOR_H: &str = "#pragma once\n// Turns the wheel, -255 to 255.\nvoid setSpeed(int speed);\n";
const MOTOR: &str = "#include <Arduino.h>\n#include \"motor.h\"\n\nvoid setSpeed(int speed) {\n  analogWrite(25, speed);\n}\n";

fn arduino() -> Option<Rig> {
    Rig::new(&[("platformio.ini", INI), ("src/main.cpp", MAIN), ("src/motor.cpp", MOTOR), ("src/motor.h", MOTOR_H)])
}

#[test]
fn a_fresh_arduino_project_gets_completion_definitions_hover_and_diagnostics() {
    let Some(rig) = arduino() else { return };
    let text = rig.open_file("src/main.cpp");
    assert_eq!(rig.diagnostics("src/main.cpp", |_| true), []);

    // Unsaved text, as while typing.
    let typed = text.replace("delay(5);", "delay(5);\n  Serial.");
    let path = rig.root.join("src/main.cpp");
    rig.client.sync(&path, &typed);
    let items = rig.complete("src/main.cpp", after(&typed, "delay(5);\n  Serial."));
    for name in ["println(", "printf(", "begin("] {
        assert!(items.iter().any(|i| i.insert == name && i.kind == Item::Function), "{name}: {items:#?}");
    }
    let typed = text.replace("delay(5);", "delay(5);\n  Serial.printl");
    rig.client.sync(&path, &typed);
    let at = after(&typed, "Serial.printl");
    let items = rig.complete("src/main.cpp", at);
    assert_eq!(items[0].insert, "println(");
    assert_eq!(items[0].span, Position { line: at.line, column: at.column - 6 }..at);

    // An emoji is one character and two UTF-16 units.
    rig.client.sync(&path, &text);
    let at = after(&text, "/* 🤖é */ set");
    let end = Instant::now() + PATIENCE;
    let hover = loop {
        let hover = rig.hover("src/main.cpp", at).unwrap();
        // The comment in the header comes from the index.
        if hover.text.contains("Turns the wheel") {
            break hover;
        }
        assert!(Instant::now() < end, "{}", hover.text);
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(hover.text.contains("setSpeed"), "{}", hover.text);
    assert_eq!(hover.span, Some(Position { line: 5, column: 11 }..Position { line: 5, column: 19 }));
    let target = rig.define_in("src/main.cpp", at, "src/motor.cpp");
    assert_eq!(target.span.start, Position { line: 3, column: 5 });

    rig.client.sync(&path, &text.replace("/* 🤖é */ setSpeed(10);", "/* 🤖é */ int x = \"a\";"));
    // Not one about the half-typed line above, which can still be waiting here.
    let found = rig.diagnostics("src/main.cpp", |d| d.first().is_some_and(|d| d.line == 5));
    assert_eq!((found[0].line, found[0].column, found[0].severity), (5, 15, Severity::Error), "{found:?}");
    assert!(found[0].message.contains("annot initialize"), "{found:?}");
    rig.client.sync(&path, &text);
    rig.diagnostics("src/main.cpp", |d| d.is_empty());

    assert_eq!(root_files(&rig.root), [".solder", "platformio.ini", "src"], "only .solder is added");
}

#[test]
fn a_call_shows_its_parameters_while_it_is_typed() {
    let Some(rig) = arduino() else { return };
    let text = rig.open_file("src/main.cpp").replace("setSpeed(10);", "setSpeed(");
    rig.client.sync(&rig.root.join("src/main.cpp"), &text);
    let help = rig.signature("src/main.cpp", after(&text, "/* 🤖é */ setSpeed("));
    let shown = &help.signatures[help.shown(0)];
    assert!(shown.label.contains("setSpeed"), "{help:?}");
    assert_eq!(shown.parts(0)[1], "int speed", "{help:?}");
}

#[test]
fn signatures_are_read_in_both_ways_of_writing() {
    let help = signatures(&json!({ "activeSignature": 1, "activeParameter": 0, "signatures": [
        { "label": "f(int a, int a2)", "documentation": { "kind": "markdown", "value": "Does it." }, "parameters": [{ "label": "int a" }, { "label": "int a2", "documentation": "Second." }] },
        { "label": "f(🤖é x, y)", "parameters": [{ "label": [2, 7] }, { "label": [9, 10] }] },
    ] })).unwrap();
    assert_eq!((help.best, help.signatures[0].doc.as_str(), help.signatures[0].about[1].as_str()), (1, "Does it.", "Second."));
    assert_eq!((help.signatures[0].parts(0)[1], help.signatures[0].parts(1)[1]), ("int a", "int a2"));
    assert_eq!((help.signatures[1].parts(0)[1], help.signatures[1].parts(1)[1]), ("🤖é x", "y"));
    assert_eq!((signatures(&Value::Null), signatures(&json!({ "signatures": [] }))), (None, None));
}

#[test]
fn library_headers_are_a_definition_too() {
    let Some(rig) = arduino() else { return };
    let text = rig.open_file("src/main.cpp");
    let target = rig.define("src/main.cpp", after(&text, "Serial.be")).remove(0);
    assert_eq!(target.path, rig.root.join(".solder/lsp/Arduino.h"));
    let header = std::fs::read_to_string(&target.path).unwrap();
    assert!(header.lines().nth(target.span.start.line as usize).unwrap().contains("void begin("));
}

#[test]
fn sketches_need_no_include_and_keep_their_line_numbers() {
    let sketch = "void setup() {\n  blink(3);\n  helper();\n}\n\nvoid loop() {}\n\nvoid blink(int n) {\n  digitalWrite(2, n);\n}\n";
    let tab = "void helper() {\n  blink(1);\n}\n";
    let Some(rig) = Rig::new(&[("robot é.ino", sketch), ("extra.ino", tab)]) else { return };
    let text = rig.open_file("robot é.ino");
    assert_eq!(rig.diagnostics("robot é.ino", |_| true), []);
    rig.open_file("extra.ino");
    assert_eq!(rig.diagnostics("extra.ino", |_| true), []);
    assert_eq!(rig.define_in("robot é.ino", after(&text, "  bl"), "robot é.ino").span.start, Position { line: 7, column: 5 });

    // A new function is declared as soon as it is typed.
    let path = rig.root.join("robot é.ino");
    let more = text.replace("blink(3);", "blink(3); later();") + "void later() {\n}\n";
    rig.client.sync(&path, &more);
    rig.diagnostics("robot é.ino", |d| d.is_empty());
    rig.client.sync(&path, &more.replace("(2, n)", "(2, n"));
    let found = rig.diagnostics("robot é.ino", |d| !d.is_empty());
    assert_eq!((found[0].line, found[0].severity), (8, Severity::Error), "{found:?}");
}

#[test]
fn c_files_and_headers_get_the_same_help() {
    // Valid C, but not C++.
    let ramp = "#include \"ramp.h\"\n#include <stdlib.h>\nint ramp_next(struct ramp *r) {\n  int *class = malloc(4);\n  free(class);\n  return ++r->level;\n}\n";
    let ramp_h = "#pragma once\nstruct ramp { int level; };\nint ramp_next(struct ramp *r);\n";
    let wheel = "#pragma once\nclass Wheel {\npublic:\n  int turn() { return speed; }\nprivate:\n  int speed = 0;\n};\n";
    let files = [("platformio.ini", INI), ("src/main.cpp", MAIN), ("src/motor.cpp", MOTOR), ("src/motor.h", MOTOR_H), ("src/ramp.c", ramp), ("src/ramp.h", ramp_h), ("src/wheel.hpp", wheel)];
    let Some(rig) = Rig::new(&files) else { return };
    for name in ["src/ramp.c", "src/ramp.h", "src/wheel.hpp"] {
        rig.open_file(name);
        assert_eq!(rig.diagnostics(name, |_| true), [], "{name}");
    }
    assert_eq!(rig.define_in("src/ramp.c", after(ramp, "r->le"), "src/ramp.h").span.start.line, 1);
    assert_eq!(rig.define("src/wheel.hpp", after(wheel, "return sp"))[0].span.start.line, 5);
}

#[test]
fn a_missing_library_is_one_warning_that_says_what_to_do() {
    let source = "#include <Arduino.h>\n#include <Robot_Arm.h>\nRobotArm arm;\nvoid setup() { arm.begin(); }\nvoid loop() {}\n";
    let Some(rig) = Rig::new(&[("platformio.ini", INI), ("src/main.cpp", source)]) else { return };
    rig.open_file("src/main.cpp");
    let found = rig.diagnostics("src/main.cpp", |d| !d.is_empty());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].line, found[0].severity), (1, Severity::Warning));
    assert!(found[0].message.contains("Robot_Arm.h") && found[0].message.contains("build the project once"));
}

#[test]
fn every_cpp_template_is_clean() {
    for t in Template::ALL.into_iter().filter(|t| t.kind() == Kind::PlatformIo) {
        if cfg!(windows) && t == Template::Web {
            continue; // Its header says that it cannot be simulated there.
        }
        let dir = tempfile::tempdir().unwrap();
        let root = create(dir.path(), "robot", t, t.board(by_id("esp32-devkit-v1").unwrap())).unwrap().root;
        let Some(rig) = Rig::open(dir, root) else { return };
        rig.open_file("src/main.cpp");
        assert_eq!(rig.diagnostics("src/main.cpp", |_| true), [], "{t:?}");
    }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[cfg(unix)]
#[test]
fn a_crashed_server_starts_again_with_the_same_text_and_leaves_with_the_client() {
    let Some(rig) = arduino() else { return };
    let text = MAIN.replace("delay(5);", "Serial.");
    rig.client.sync(&rig.root.join("src/main.cpp"), &text);
    let first = rig.client.0.lock().pid.unwrap();
    unsafe { libc::kill(first as i32, libc::SIGKILL) };
    rig.wait(|e| matches!(e, Event::Note(n) if n.contains("stopped unexpectedly")));
    rig.wait(|e| matches!(e, Event::Ready { .. }));
    let second = rig.client.0.lock().pid.unwrap();
    assert_ne!(first, second);
    assert!(rig.complete("src/main.cpp", after(&text, "\n  Serial.")).iter().any(|_| true));
    drop(rig);
    let end = Instant::now() + Duration::from_secs(10);
    while alive(second) {
        assert!(Instant::now() < end, "clangd is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn a_server_that_keeps_crashing_is_given_up() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    let program = dir.path().join("clangd");
    std::fs::write(&program, "#!/bin/sh\n[ \"$1\" = --version ] && echo clangd version 21.0 && exit 0\nexit 1\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (tx, rx) = channel();
    let client = Client::start_with(p, Some(program), None, Vec::new(), move |e| drop(tx.send(e)));
    let mut notes = 0;
    loop {
        match rx.recv_timeout(PATIENCE).unwrap() {
            Event::Note(_) => notes += 1,
            Event::Off { why, fix } => {
                assert!(why.contains("4 times") && fix.contains("Reopen"), "{why} {fix}");
                break;
            }
            e => panic!("{e:?}"),
        }
    }
    assert_eq!(notes, 3);
    let refused = answer(|tx| client.completion(Path::new("a.cpp"), Position::default(), move |r| drop(tx.send(r))));
    assert!(refused.is_err());
}

#[test]
fn a_tool_that_does_not_run_says_how_to_get_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", Template::RustBlink, by_id("esp32-c3-supermini").unwrap()).unwrap();
    match detect(Server::Rust, &p, None) {
        Ok(t) => eprintln!("skipped: {} runs here", t.program.display()),
        Err(Event::Off { why, fix }) => assert!(why.contains("rust-analyzer") && fix.contains("rustup component add"), "{why} {fix}"),
        Err(e) => panic!("{e:?}"),
    }
    let Err(Event::Off { fix, .. }) = detect(Server::Rust, &p, Some(Path::new("/nowhere"))) else { panic!() };
    assert!(fix.contains("SOLDER_RUST_ANALYZER"));
}

/// Set SOLDER_RUST_ANALYZER to test with a copy that is not on the PATH.
#[test]
fn rust_projects_get_completion_definitions_and_diagnostics() {
    let main = "mod motor;\n\nfn main() {\n    let wheel = motor::Wheel::new(3);\n    /* 🤖 */ wheel.turn(10);\n}\n";
    let motor = "/// One driven wheel.\npub struct Wheel(pub u8);\n\nimpl Wheel {\n    pub fn new(pin: u8) -> Self {\n        Self(pin)\n    }\n    pub fn turn(&self, speed: i32) {\n        let _ = (self.0, speed);\n    }\n}\n";
    let manifest = "[package]\nname = \"robot\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let Some(rig) = Rig::new(&[("Cargo.toml", manifest), ("src/main.rs", main), ("src/motor.rs", motor)]) else { return };
    let text = rig.open_file("src/main.rs");
    let target = {
        let end = Instant::now() + PATIENCE;
        // It answers with nothing, or an error, until it has read the project.
        loop {
            let at = after(&text, "/* 🤖 */ wheel.tu");
            let found = answer(|tx| rig.client.definition(&rig.root.join("src/main.rs"), at, move |r| drop(tx.send(r))));
            if let Some(t) = found.ok().and_then(|f| f.into_iter().next()) {
                break t;
            }
            assert!(Instant::now() < end, "rust-analyzer never answered");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    assert_eq!((target.path, target.span.start), (rig.root.join("src/motor.rs"), Position { line: 7, column: 11 }));
    let typed = text.replace("wheel.turn(10);", "wheel.");
    rig.client.sync(&rig.root.join("src/main.rs"), &typed);
    let end = Instant::now() + PATIENCE;
    while !rig.complete("src/main.rs", after(&typed, "*/ wheel.")).iter().any(|i| i.insert == "turn(") {
        assert!(Instant::now() < end, "turn is not offered");
        std::thread::sleep(Duration::from_millis(200));
    }
    let found = rig.diagnostics("src/main.rs", |d| d.iter().any(|d| d.severity == Severity::Error));
    assert!(found.iter().any(|d| d.line >= 4), "{found:?}");
}

/// A program that runs `script`, and the project it belongs to.
#[cfg(unix)]
fn stand_in(template: Template, script: &str) -> (tempfile::TempDir, Project, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", template, by_id("esp32-c3-supermini").unwrap()).unwrap();
    let program = dir.path().join("tool");
    std::fs::write(&program, format!("#!/bin/sh\n{script}")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, p, program)
}

/// rustup would fetch hundreds of megabytes because a project was opened.
#[cfg(unix)]
#[test]
fn a_missing_toolchain_is_named_and_not_downloaded() {
    let script = "[ \"$RUSTUP_AUTO_INSTALL\" = 0 ] || touch downloaded\necho \"error: toolchain 'nightly-2025-03-01' is not installed\" >&2\nexit 1\n";
    let (_dir, p, program) = stand_in(Template::RustBlink, script);
    let Err(Event::Off { why, fix }) = detect(Server::Rust, &p, Some(&program)) else { panic!() };
    assert!(why.contains("nightly-2025-03-01") && fix.contains("rustup toolchain install nightly-2025-03-01"), "{why} {fix}");
    assert!(!p.root.join("downloaded").exists());
    assert_eq!(missing_toolchain("error: custom toolchain 'esp' specified in override file 'x' is not installed").as_deref(), Some("esp"));
    assert_eq!(missing_toolchain("error: Unknown binary 'rust-analyzer' in official toolchain 'stable'."), None);
}

/// Like PlatformIO, this empties the build folder when a setting has changed.
#[cfg(unix)]
#[test]
fn a_build_breaks_off_the_list_of_flags_and_its_end_starts_it_again() {
    let script = "echo run >> runs\n[ -e go ] || sleep 60\nrm -rf \"${PLATFORMIO_BUILD_DIR:-.pio/build}\"\n\
        echo '[{\"directory\":\".\",\"file\":\"src/main.cpp\",\"arguments\":[\"/bin/sh\",\"-DREAL\"]}]' > .solder/lsp/platformio.new.json\n";
    let (_dir, p, pio) = stand_in(Template::Blink, script);
    let elf = p.root.join(".pio/build/x/firmware.elf");
    std::fs::create_dir_all(elf.parent().unwrap()).unwrap();
    std::fs::write(&elf, "").unwrap();
    let (tx, rx) = channel();
    let client = Client::start_with(p.clone(), Some("/nowhere".into()), Some(pio), Vec::new(), move |e| drop(tx.send(e)));
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    client.build_finished(true);
    until("it never started", &|| p.root.join("runs").exists());
    client.build_starts();
    until("it was not broken off", &|| !client.0.lock().listing);
    std::fs::write(p.root.join("go"), "").unwrap();
    // The build that got in the way failed.
    client.build_finished(false);
    let list = p.root.join(".solder/lsp/platformio.json");
    until("it was not made again", &|| list.exists());
    until("it did not end", &|| !client.0.lock().listing);
    assert!(elf.is_file(), "the user's build is still there");
    // Nothing is missing now, so another failed build changes nothing.
    client.build_starts();
    client.build_finished(false);
    assert!(!client.0.lock().listing);
    assert_eq!(std::fs::read_to_string(p.root.join("runs")).unwrap(), "run\nrun\n");
    assert!(!rx.try_iter().any(|e| matches!(e, Event::Note(_))), "breaking it off is no failure");
}

#[cfg(unix)]
#[test]
fn the_list_of_flags_is_made_with_the_variables_of_the_build() {
    let script = "echo \"$WIFI_NAME\" > seen\n\
        echo '[{\"directory\":\".\",\"file\":\"src/main.cpp\",\"arguments\":[\"/bin/sh\",\"-DREAL\"]}]' > .solder/lsp/platformio.new.json\n";
    let (_dir, p, pio) = stand_in(Template::Blink, script);
    assert!(flags::from_platformio(&p, Some(&pio), &[("WIFI_NAME".into(), "attic".into())], |_| {}).unwrap());
    assert_eq!(std::fs::read_to_string(p.root.join("seen")).unwrap(), "attic\n");
}

/// Set SOLDER_TEST_PIO to a PlatformIO project that has been built, and have `pio` on the PATH.
#[test]
fn a_built_platformio_project_uses_its_real_flags() {
    let Some(source) = std::env::var_os("SOLDER_TEST_PIO").map(PathBuf::from) else {
        return eprintln!("skipped: SOLDER_TEST_PIO does not name a built PlatformIO project");
    };
    // As after a first build, without the list from an earlier test.
    let _ = std::fs::remove_dir_all(source.join(flags::DIR));
    let built = |root: &Path| {
        let sum = std::fs::read_to_string(root.join(".pio/build/project.checksum")).unwrap();
        let programs = std::fs::read_dir(root.join(".pio/build")).unwrap().flatten().filter(|e| e.path().join("firmware.elf").is_file());
        (sum, programs.count())
    };
    let program = built(&source);
    assert!(program.1 > 0, "build the project first");
    let Some(rig) = Rig::open(tempfile::tempdir().unwrap(), source.canonicalize().unwrap()) else { return };
    let before = root_files(&rig.root);
    rig.client.build_finished(true);
    rig.wait(|e| match e {
        Event::Note(n) => panic!("{n}"),
        e => matches!(e, Event::Ready { real: true, .. }),
    });
    assert_eq!(built(&rig.root), program, "the user's build is still there");
    let text = rig.open_file("src/main.cpp");
    assert_eq!(rig.diagnostics("src/main.cpp", |_| true), []);
    let target = rig.define("src/main.cpp", after(&text, "Serial.be")).remove(0);
    assert!(!target.path.starts_with(&rig.root), "{target:?}");
    let typed = text.replace("void loop() {", "void loop() {\n  Serial.");
    rig.client.sync(&rig.root.join("src/main.cpp"), &typed);
    let items = rig.complete("src/main.cpp", after(&typed, "loop() {\n  Serial."));
    // Only in the real library, not in the simulator's.
    assert!(items.iter().any(|i| i.insert.starts_with("setDebugOutput")), "{items:#?}");
    // The headers that come with the compiler, which only the compiler can point at.
    let typed = format!("#include <vector>\n{}", text.replace("void loop() {", "void loop() {\n  std::vector<int> all;\n  all."));
    rig.client.sync(&rig.root.join("src/main.cpp"), &typed);
    let items = rig.complete("src/main.cpp", after(&typed, "\n  all."));
    assert!(items.iter().any(|i| i.insert.starts_with("push_back")), "{items:#?}");
    let target = rig.define("src/main.cpp", after(&typed, "#include <vec")).remove(0);
    assert!(target.path.to_string_lossy().contains("toolchain-"), "{target:?}");
    // A mistake is still found, and it is the only one.
    rig.client.sync(&rig.root.join("src/main.cpp"), &text.replace("void loop() {", "void loop() {\n  int x = \"a\";\n  (void)x;"));
    let found = rig.diagnostics("src/main.cpp", |d| d.iter().any(|d| d.message.contains("int")));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(root_files(&rig.root), before);
    assert!(!rig.root.join("compile_commands.json").exists());
}

/// Speaks the protocol well enough for one file, and writes down what it is told.
const VERILOG_SERVER: &str = r#"#!/usr/bin/env python3
import json, sys
log = open("seen.txt", "a")
def send(m):
    b = json.dumps(dict(m, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b); sys.stdout.buffer.flush()
while True:
    n = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line: sys.exit()
        if line.strip() == b"": break
        if line.lower().startswith(b"content-length:"): n = int(line.split(b":")[1])
    m = json.loads(sys.stdin.buffer.read(n))
    if m.get("method") == "exit": sys.exit()
    if m.get("method") == "textDocument/didOpen":
        d = m["params"]["textDocument"]
        log.write(d["languageId"] + " " + d["uri"].rsplit("/", 1)[1] + "\n"); log.flush()
        at = {"line": 0, "character": 0}
        send({"method": "textDocument/publishDiagnostics", "params": {"uri": d["uri"], "version": d["version"], "diagnostics": [
            {"range": {"start": at, "end": at}, "severity": 1, "message": "unknown module 'x'"}]}})
    elif m.get("method") == "textDocument/completion":
        send({"id": m["id"], "result": [{"label": "clk", "kind": 6}, {"label": "count", "kind": 6}]})
    elif "id" in m:
        send({"id": m["id"], "result": {"capabilities": {}}})
"#;

#[cfg(unix)]
#[test]
fn verilog_gets_a_server_of_its_own_beside_the_one_for_programs() {
    use std::os::unix::fs::PermissionsExt;
    if crate::toolchain::find(&["python3"], &[]).is_none() {
        return eprintln!("skipped: no python3 to play the server");
    }
    let dir = tempfile::tempdir().unwrap();
    let mut p = create(dir.path(), "robot", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
    p.root = crate::disk::canonicalize(&p.root).unwrap();
    let program = dir.path().join("slang-server");
    std::fs::write(&program, VERILOG_SERVER).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    let mut clients = Clients::start(Vec::new(), p.clone(), move |s, e| drop(tx.lock().unwrap().send((s, e))));
    clients.program = Some(program);
    let (code, top) = (p.root.join("src/main.cpp"), p.root.join("rtl/top.sv"));
    assert_eq!([&code, &top].map(|f| clients.server(f)), [Some(Server::Cpp), Some(Server::Verilog)]);
    assert_eq!(["a.va", "a.cir", "a.rs", "a.txt"].map(|f| clients.server(Path::new(f))), [None; 4]);
    // Nobody pays for a server before there is something to read.
    clients.sync(&code, "void setup() {}\nvoid loop() {}\n");
    assert!(clients.verilog.lock().unwrap().is_none() && !clients.is_ready(&top));
    clients.sync(&top, "module top; x y(); endmodule\n");
    let wait = |wanted: &dyn Fn(&Event) -> bool| loop {
        let (server, event) = rx.recv_timeout(PATIENCE).unwrap();
        if server == Server::Verilog && wanted(&event) {
            return event;
        }
    };
    assert_eq!(wait(&|e| matches!(e, Event::Ready { .. })), Event::Ready { server: "slang-server", real: true });
    let Event::Diagnostics(path, found) = wait(&|e| matches!(e, Event::Diagnostics(..))) else { unreachable!() };
    assert_eq!((path, found[0].message.as_str()), (top.clone(), "unknown module 'x'"));
    let offers = answer(|tx| clients.completion(&top, Position { line: 0, column: 0 }, move |r| drop(tx.send(r)))).unwrap();
    assert_eq!(offers.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["clk", "count"]);
    clients.sync(&p.root.join("rtl/old.v"), "module old; endmodule\n");
    wait(&|e| matches!(e, Event::Diagnostics(..)));
    assert_eq!(std::fs::read_to_string(p.root.join("seen.txt")).unwrap(), "systemverilog top.sv\nverilog old.v\n");
    clients.build_starts();
    clients.build_finished(false);
}

#[test]
fn circuit_files_start_no_server_for_programs_and_a_missing_one_is_a_hint() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("top.v"), "module top; endmodule\n").unwrap();
    let p = Project::open(dir.path()).unwrap();
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    let mut clients = Clients::start(Vec::new(), p.clone(), move |s, e| drop(tx.lock().unwrap().send((s, e))));
    clients.program = Some("/nowhere/slang".into());
    assert_eq!(clients.server(Path::new("a.cpp")), None);
    clients.sync(&p.root.join("top.v"), "module top; endmodule\n");
    match rx.recv_timeout(PATIENCE).unwrap() {
        (Server::Verilog, Event::Off { why, fix }) => assert!(why.contains("Solder's own completion") && fix.contains("SOLDER_VERILOG_SERVER"), "{why} {fix}"),
        e => panic!("{e:?}"),
    }
    assert!(!dir.path().join(".solder").exists());
}

#[test]
fn positions_convert_between_characters_and_utf16() {
    let text = "ab\n🤖é x\n";
    assert_eq!(to_wire(text, Position { line: 1, column: 3 }), json!({ "line": 1, "character": 4 }));
    let span = from_wire(text, &json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 99 } })).unwrap();
    assert_eq!(span, Position { line: 1, column: 1 }..Position { line: 1, column: 4 });
    // Never half a character.
    assert_eq!(from_wire(text, &json!({ "start": { "line": 1, "character": 1 }, "end": { "line": 9, "character": 1 } })).unwrap(),
        Position { line: 1, column: 0 }..Position { line: 9, column: 0 });
}

#[test]
fn file_addresses_round_trip() {
    let path = Path::new("/a b/é%/main.cpp");
    assert_eq!(uri(path), "file:///a%20b/%C3%A9%25/main.cpp");
    assert_eq!(path_of(&uri(path)).unwrap(), path);
    assert_eq!(path_of("file:///C%3A/x.h").unwrap(), Path::new("C:/x.h"));
    assert_eq!(uri(Path::new(r"C:\x y.h")), "file:///C%3A/x%20y.h");
    assert!(path_of("https://example.com").is_none());
}

#[test]
fn libraries_and_generated_files_are_foreign() {
    for (path, foreign) in [("/p/src/a.h", false), ("/p/.pio/libdeps/x/a.h", true), ("/p/.solder/lsp/Arduino.h", true), ("/usr/include/a.h", true)] {
        assert_eq!(is_foreign(Path::new(path), Path::new("/p")), foreign, "{path}");
    }
}

#[test]
fn messages_are_framed_by_length() {
    let mut s = "Content-Type: x\r\ncontent-length: 8\r\n\r\n{\"a\":1}\nContent-Length: 2\r\n\r\n{}".as_bytes();
    assert_eq!(read_message(&mut s).unwrap(), Some(json!({ "a": 1 })));
    assert_eq!(read_message(&mut s).unwrap(), Some(json!({})));
    assert_eq!(read_message(&mut s).unwrap(), None);
    assert!(read_message(&mut "Content-Length: 99999999999\r\n\r\n".as_bytes()).is_err());
}
