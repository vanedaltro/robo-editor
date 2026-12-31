mod circuits;
mod commands;
mod assistant;
mod editor;
mod rewind;
mod schematic;

use crate::app::{App, Panel, View, press, press_with};
use crate::view;
use solder_core::board;
use solder_core::capture::Capture;
use solder_core::circuit::{Circuit, Kind};
use solder_core::lsp::{Completion, Item, Position};
use solder_core::project::{self, Template};
use solder_core::scope::Point;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use termite::{InputModes, InteractionInput, KeySymbol, Modifiers, PointerButton, PointerKind, Session, Size, Theme};

struct Bench {
    _dir: tempfile::TempDir,
    app: App,
    session: Session,
}

impl Bench {
    fn new() -> Self {
        Self::sized(Template::Blink, 120, 40)
    }

    fn sized(template: Template, columns: u16, rows: u16) -> Self {
        Self::open(template, columns, rows, None)
    }

    fn with_sketch(code: &str) -> Self {
        Self::open(Template::Blink, 120, 40, Some(code))
    }

    fn open(template: Template, columns: u16, rows: u16, sketch: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = project::create(&root, "robot", template, board::by_id("esp32-devkit-v1").unwrap()).unwrap();
        if let Some(code) = sketch {
            std::fs::write(project.main_file().unwrap(), code).unwrap();
        }
        let mut session = Session::headless(Size::new(columns, rows), Theme::default()).unwrap();
        session.set_headless_input_modes(InputModes::NONE.with_mouse(true).with_paste(true)).unwrap();
        view::prepare(&mut session).unwrap();
        let mut app = App::new(project, None).unwrap();
        app.show(&mut session).unwrap();
        app.focus_editor(&mut session).unwrap();
        let mut b = Self { _dir: dir, app, session };
        b.settle();
        b
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.app.paint_marks(&mut self.session).unwrap();
            self.app.fit(self.session.draw().unwrap().size());
            self.app.turn(&mut self.session, Duration::ZERO).unwrap();
        }
    }

    fn input(&mut self, input: InteractionInput) {
        assert!(self.session.inject_interaction(input).unwrap(), "the input was not accepted");
        self.settle();
    }

    fn key(&mut self, key: KeySymbol) {
        self.input(press(key));
    }

    fn alt(&mut self, c: char) {
        self.input(press_with(KeySymbol::Character(c), Modifiers::ALT));
    }

    /// Types plain characters one by one, as a keyboard sends them.
    fn keys(&mut self, text: &str) {
        for c in text.chars() {
            self.key(KeySymbol::Character(c));
        }
    }

    /// Goes to a named place in the circuit.
    fn go(&mut self, name: &str) {
        self.keys("g");
        self.keys(name);
        self.key(KeySymbol::Enter);
        assert!(self.app.status.is_none(), "{:?}", self.app.status);
    }

    fn wire(&mut self, from: &str, to: &str) {
        self.go(from);
        self.key(KeySymbol::Enter);
        self.go(to);
        self.key(KeySymbol::Enter);
    }

    /// Adds a part with its first leg at a named hole, and returns its id.
    fn add(&mut self, name: &str, at: &str) -> u32 {
        self.keys("a");
        self.keys(name);
        self.key(KeySymbol::Enter);
        self.go(at);
        self.key(KeySymbol::Enter);
        self.app.sheet.selected.unwrap()
    }

    fn circuit(&self) -> &Circuit {
        self.app.circuit.as_ref().unwrap()
    }

    fn circuit_on_disk(&self) -> Circuit {
        Circuit::load(&self.app.project.root, self.app.project.board).unwrap()
    }

    fn drag(&mut self, from: (u16, u16), to: (u16, u16)) {
        let steps = [
            (from, PointerKind::Down(PointerButton::Left)),
            (to, PointerKind::Drag(PointerButton::Left)),
            (to, PointerKind::Up(PointerButton::Left)),
        ];
        for ((column, row), pointer) in steps {
            self.input(InteractionInput::Pointer { column, row, pointer, modifiers: Modifiers::NONE });
        }
    }

    fn control(&mut self, c: char) {
        self.input(press_with(KeySymbol::Character(c), Modifiers::CONTROL));
    }

    /// Opens a file of the project, or creates it.
    fn open_file(&mut self, name: &str) {
        self.control('n');
        self.type_text(name);
        self.key(KeySymbol::Enter);
        assert_eq!(self.app.buffers[self.app.active].path, self.app.project.root.join(name));
    }

    fn type_text(&mut self, text: &str) {
        self.input(InteractionInput::Paste { text: text.into() });
    }

    /// Clicks the first place on screen showing `text`.
    fn click(&mut self, text: &str) {
        let screen = self.screen();
        let (row, column) = screen
            .lines()
            .enumerate()
            .find_map(|(row, l)| Some((row, l[..l.find(text)?].chars().count())))
            .unwrap_or_else(|| panic!("no {text} on screen:\n{screen}"));
        for pointer in [PointerKind::Down(PointerButton::Left), PointerKind::Up(PointerButton::Left)] {
            // The snapshot starts with two header lines, and each row with a bar.
            let (column, row) = (column as u16 - 1, row as u16 - 2);
            self.input(InteractionInput::Pointer { column, row, pointer, modifiers: Modifiers::NONE });
        }
    }

    /// Opens a panel with F6, which also gives it focus.
    fn panel(&mut self, panel: Panel) {
        for _ in 0..Panel::ALL.len() {
            if self.app.panel != panel {
                self.key(KeySymbol::Function(6));
            }
        }
        assert_eq!(self.app.panel, panel);
    }

    fn main(&self) -> PathBuf {
        self.app.project.root.join("src/main.cpp")
    }

    fn disk(&self) -> String {
        std::fs::read_to_string(self.main()).unwrap()
    }

    fn screen(&mut self) -> String {
        self.app.paint_marks(&mut self.session).unwrap();
        self.session.draw().unwrap().snapshot_text()
    }

    fn wait(&mut self, seconds: u64, mut done: impl FnMut(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(seconds);
        while !done(&self.app) {
            assert!(Instant::now() < end, "timed out:\n{}", self.screen());
            std::thread::sleep(Duration::from_millis(10));
            self.settle();
        }
    }
}

#[test]
fn typing_marks_the_file_and_saving_writes_it() {
    let mut b = Bench::new();
    let before = b.disk();
    b.type_text("// hello\n");
    assert!(b.app.buffers[0].dirty);
    assert_eq!(b.disk(), before, "nothing is written before saving");
    b.control('s');
    assert_eq!(b.disk(), format!("// hello\n{before}"));
    assert!(!b.app.buffers[0].dirty);
}

#[test]
fn undo_back_to_the_saved_text_is_not_a_change() {
    let mut b = Bench::new();
    b.type_text("x");
    b.control('z');
    assert!(!b.app.buffers[0].dirty);
}

#[test]
fn quitting_with_changes_needs_a_second_press() {
    let mut b = Bench::new();
    b.type_text("x");
    b.control('q');
    assert!(!b.app.quit);
    assert!(b.screen().replace('\\', "/").contains("Not saved: src/main.cpp"));
    // Typing again takes the first press back.
    b.type_text("y");
    b.control('q');
    assert!(!b.app.quit);
    b.control('q');
    assert!(b.app.quit);
}

#[test]
fn a_file_changed_elsewhere_is_not_overwritten_at_once() {
    let mut b = Bench::new();
    b.type_text("// mine\n");
    std::fs::write(b.main(), "// theirs\n").unwrap();
    b.control('s');
    assert_eq!(b.disk(), "// theirs\n");
    b.control('s');
    assert!(b.disk().starts_with("// mine\n"));
}

#[test]
fn windows_line_ends_survive() {
    let mut b = Bench::new();
    let path = b.app.project.root.join("src/dos.h");
    std::fs::write(&path, "int a;\r\nint b;\r\n").unwrap();
    b.control('n');
    b.type_text("src/dos.h");
    b.key(KeySymbol::Enter);
    assert_eq!(b.app.buffers[b.app.active].path, path);
    b.type_text("int c;\n");
    b.control('s');
    assert_eq!(std::fs::read_to_string(path).unwrap(), "int c;\r\nint a;\r\nint b;\r\n");
}

#[test]
fn one_typed_character_changes_one_line_of_a_file_with_mixed_line_ends() {
    let mut b = Bench::new();
    let path = b.app.project.root.join("src/mixed.h");
    std::fs::write(&path, "int a;\r\nint b;\nint c;\n").unwrap();
    b.open_file("src/mixed.h");
    b.type_text("x");
    b.control('s');
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "xint a;\r\nint b;\nint c;\n");
    b.type_text("y");
    b.control('s');
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "xyint a;\r\nint b;\nint c;\n");
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn a_file_in_the_background_that_changed_elsewhere_is_shown_and_can_be_saved() {
    let mut b = Bench::new();
    let path = b.app.project.root.join("src/m.h");
    b.open_file("src/m.h");
    b.type_text("// mine\n");
    std::fs::write(&path, "// theirs\n").unwrap();
    b.key(KeySymbol::Function(4));
    assert_ne!(b.app.buffers[b.app.active].path, path);
    b.key(KeySymbol::Function(5));
    assert_eq!(b.app.buffers[b.app.active].path, path, "the question is about this file");
    assert!(b.screen().replace('\\', "/").contains("src/m.h was changed by another program") && b.app.job.is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "// theirs\n");
    b.control('s');
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "// mine\n");
    b.key(KeySymbol::Function(5));
    b.wait(60, |a| a.frame.is_some());
}

#[cfg(unix)]
#[test]
fn only_the_key_that_says_cancel_stops_an_upload() {
    let mut b = Bench::new();
    b.app.pretend_upload("echo 'Writing at 0x00010000... (10 %)'; sleep 30");
    b.wait(10, |a| a.job.as_ref().unwrap().progress == Some(10));
    for key in [5, 8] {
        b.key(KeySymbol::Function(key));
        std::thread::sleep(Duration::from_millis(100));
        b.settle();
        assert!(b.app.job.is_some() && b.screen().contains("Upload is still running. F7 cancels it."), "F{key}:\n{}", b.screen());
        assert!(b.app.output.lines.iter().all(|(l, _)| !l.contains("cancelled")));
    }
    let screen = b.screen();
    assert!(screen.contains("F7 Cancel") && !screen.contains("F5 Simulate") && !screen.contains("F8 Upload"), "{screen}");
    b.key(KeySymbol::Function(7));
    b.wait(10, |a| a.job.is_none());
    let said: Vec<&str> = b.app.output.lines.iter().map(|(l, _)| l.as_str()).collect();
    assert!(said.contains(&"Upload cancelled.") && said.last().unwrap().contains("only a part of it"), "{said:?}");
}

#[cfg(unix)]
#[test]
fn quitting_during_an_upload_asks_first_and_ends_the_tool() {
    let mut b = Bench::new();
    b.app.pretend_upload("echo 'Connecting....'; echo $$ > tool; sleep 30");
    let tool = b.app.project.root.join("tool");
    b.wait(10, |_| std::fs::read_to_string(&tool).is_ok_and(|t| t.ends_with('\n')));
    b.control('q');
    assert!(!b.app.quit && b.screen().contains("The upload is still running."), "{}", b.screen());
    b.control('q');
    assert!(b.app.quit);
    assert!(b.app.leave().unwrap().contains("partly written"));
    let id = std::fs::read_to_string(tool).unwrap();
    let alive = std::process::Command::new("/bin/kill").args(["-0", id.trim()]).stderr(std::process::Stdio::null()).status().unwrap();
    assert!(!alive.success());
}

#[test]
fn changes_and_undo_survive_switching_files() {
    let mut b = Bench::new();
    let original = b.disk();
    b.type_text("// one\n");
    b.control('n');
    b.type_text("src/new.h");
    b.key(KeySymbol::Enter);
    assert!(b.app.project.root.join("src/new.h").is_file());
    b.type_text("int x;\n");
    b.key(KeySymbol::Function(4));
    assert_eq!(b.app.active, 0);
    b.control('z');
    b.control('s');
    assert_eq!(b.disk(), original);
    assert!(b.app.buffers[1].dirty, "the other file keeps its change");
}

#[test]
fn new_files_stay_inside_the_project() {
    let mut b = Bench::new();
    b.control('n');
    b.type_text("../escape.h");
    b.key(KeySymbol::Enter);
    assert!(!b.app.project.root.join("../escape.h").exists());
    assert_eq!(b.app.buffers.len(), 1);
}

#[test]
fn find_goes_from_match_to_match_and_around() {
    let mut b = Bench::new();
    let text = b.disk().to_ascii_lowercase();
    let count = text.matches("led").count();
    assert!(count > 1);
    b.control('f');
    b.type_text("LED");
    b.key(KeySymbol::Enter);
    let at = |b: &Bench| b.session.widget_value(b.app.buffers[0].key).unwrap().selection();
    let first = at(&b);
    assert_eq!(first.start, text.find("led").unwrap());
    assert_eq!(first.len(), 3);
    for _ in 1..count {
        b.key(KeySymbol::Function(3));
        assert_ne!(at(&b), first);
    }
    b.key(KeySymbol::Function(3));
    assert_eq!(at(&b), first);
}

#[test]
fn a_bad_pin_shows_while_typing() {
    let mut b = Bench::new();
    b.type_text("void f() { pinMode(34, OUTPUT); }\n");
    b.key(KeySymbol::Up);
    b.wait(5, |a| !a.problems.is_empty());
    assert!(b.screen().contains("GPIO34 is input-only"), "{}", b.screen());
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn simulates_the_sketch_and_stops() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(5));
    b.wait(60, |a| a.frame.is_some());
    assert_eq!(b.app.panel, Panel::Monitor);
    b.app.panel = Panel::Bench;
    b.settle();
    assert!(b.screen().contains("Stop"), "{}", b.screen());
    b.key(KeySymbol::Function(5));
    assert!(b.app.link.is_none());
}

#[test]
fn the_mouse_chooses_panels_and_files() {
    let mut b = Bench::new();
    b.click("Bench");
    assert_eq!(b.app.panel, Panel::Bench);
    b.click("circuit.json");
    assert_eq!(b.app.buffers[b.app.active].path, b.app.project.root.join("circuit.json"));
}

/// Needs clangd, and skips without it.
#[test]
fn f1_completes_f12_opens_the_definition_and_mistakes_show() {
    let mut b = Bench::new();
    b.app.start_language();
    b.type_text("#include <Arduino.h>\nvoid f() {\n  Serial.printl\n}\n");
    b.key(KeySymbol::Up);
    b.key(KeySymbol::Up);
    b.key(KeySymbol::End);
    // It may still be starting, which it says.
    let end = Instant::now() + Duration::from_secs(120);
    while b.app.language.offers.is_empty() {
        b.key(KeySymbol::Function(1));
        std::thread::sleep(Duration::from_millis(100));
        b.settle();
        if b.app.output.lines.iter().any(|(l, _)| l.contains("Completion knows only")) {
            return eprintln!("skipped: {:?}", b.app.output.lines);
        }
        assert!(Instant::now() < end, "no completion:\n{}", b.screen());
    }
    assert!(b.screen().contains("println"), "{}", b.screen());
    b.key(KeySymbol::Enter);
    let text = |b: &Bench| b.session.widget_value(b.app.buffers[b.app.active].key).unwrap().value().to_string();
    assert!(text(&b).starts_with("#include <Arduino.h>\nvoid f() {\n  Serial.println(\n}\n"), "{}", text(&b));
    assert!(b.app.buffers[0].dirty && b.app.language.offers.is_empty());
    b.wait(60, |a| a.problems.iter().any(|p| p.at.as_ref().is_some_and(|(_, line, _)| *line <= 4)));

    // Some versions of clangd find nothing in a line that is not finished.
    b.type_text("1);");
    (0..4).for_each(|_| b.key(KeySymbol::Left));
    let end = Instant::now() + Duration::from_secs(60);
    while b.app.buffers.len() < 2 {
        assert!(Instant::now() < end, "no definition:\n{}", b.screen());
        b.key(KeySymbol::Function(12));
        std::thread::sleep(Duration::from_millis(200));
        b.settle();
    }
    assert!(b.app.buffers[1].path.ends_with(".solder/lsp/Arduino.h"));
    let before = text(&b);
    b.input(InteractionInput::Paste { text: "x".into() });
    assert_eq!(text(&b), before, "libraries are read only");
}

const DIMMER: &str = "#include <Arduino.h>
int level = 0; // @tune 0..255 step 5
void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
  pinMode(4, OUTPUT);
}
void loop() {
  if (Serial.available()) {
    String line = Serial.readStringUntil('\\n');
    if (line.startsWith(\"level=\")) level = line.substring(6).toInt();
  }
  analogWrite(4, level);
  Serial.printf(\"level:%d\\n\", level);
  delay(20);
}
";

/// An LED with its resistor on GPIO4, drawn with keys only. Returns their ids.
fn led_on_gpio4(b: &mut Bench) -> (u32, u32) {
    b.key(KeySymbol::Function(2));
    let resistor = b.add("resis", "c20");
    let led = b.add("led", "d24");
    b.wire("4", "b20");
    b.wire("a25", "gnd");
    (resistor, led)
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn a_circuit_drawn_by_keyboard_runs_and_follows_edits() {
    let mut b = Bench::with_sketch("#include <Arduino.h>\nvoid setup() { pinMode(4, OUTPUT); digitalWrite(4, HIGH); }\nvoid loop() { delay(10); }\n");
    let (resistor, led) = led_on_gpio4(&mut b);
    b.go("resistor");
    b.keys("e1k");
    b.key(KeySymbol::Enter);
    assert_eq!(b.circuit().part(resistor).unwrap().value, 1000.);
    b.go("LED A");
    assert_eq!(b.app.sheet.selected, Some(led));
    b.keys("c");
    assert_eq!(b.circuit().part(led).unwrap().model, 1, "green");
    assert!(b.screen().contains("LED A: joined to Resistor 2"), "{}", b.screen());
    b.control('s');
    assert_eq!(b.circuit_on_disk(), *b.circuit());
    assert!(!b.app.circuit_dirty());

    b.key(KeySymbol::Function(5));
    let amps = move |a: &App| a.frame.as_ref().and_then(|f| f.parts.get(&led)).map_or(0., |s| s.amps);
    b.wait(60, |a| amps(a) > 0.0005);
    let before = amps(&b.app);
    assert!(before < 0.002, "{before}");
    // The running simulation takes the new value without a restart.
    b.go("resistor");
    b.keys("e220");
    b.key(KeySymbol::Enter);
    b.wait(10, |a| amps(a) > before * 2.);
    b.key(KeySymbol::Function(5));
    assert!(b.app.link.is_none());
}

#[test]
fn problems_follow_the_circuit_and_undo_goes_back() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    let empty = b.circuit().clone();
    let led = b.add("led", "a24");
    b.wire("4", "b24");
    b.wire("b25", "gnd");
    assert!(b.app.problems.iter().any(|p| p.part == Some(led) && p.message.contains("no resistor")));
    let drawn = b.circuit().clone();
    for _ in 0..3 {
        b.keys("u");
    }
    assert_eq!(*b.circuit(), empty);
    assert!(b.app.problems.iter().all(|p| p.part != Some(led)));
    assert!(!b.app.circuit_dirty());
    b.keys("U");
    b.control('y');
    let mut both = Modifiers::CONTROL;
    both.shift = true;
    b.input(press_with(KeySymbol::Character('Z'), both));
    assert_eq!(*b.circuit(), drawn);
    // Deleting a part takes its wires along, and one undo brings all of it back.
    b.go("LED A");
    b.keys("d");
    assert!(b.circuit().part(led).is_none());
    b.control('z');
    assert_eq!(*b.circuit(), drawn);
    // A problem leads to its part.
    b.key(KeySymbol::Function(2));
    b.app.panel = Panel::Problems;
    b.settle();
    b.click("no resistor");
    b.key(KeySymbol::Enter);
    assert!((b.app.view == View::Circuit) && b.app.sheet.selected == Some(led));
}

#[test]
fn parts_move_rotate_and_go_back_with_escape() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    let id = b.add("potent", "c22");
    let at = |b: &Bench| b.circuit().part(id).map(|p| (p.x, p.y, p.turns)).unwrap();
    let (x, y, _) = at(&b);
    b.keys("m");
    b.key(KeySymbol::Right);
    b.input(press_with(KeySymbol::Down, Modifiers::SHIFT));
    b.key(KeySymbol::Enter);
    assert_eq!(at(&b), (x + 1, y + 5, 0));
    b.keys("m");
    b.key(KeySymbol::Left);
    b.key(KeySymbol::Escape);
    assert_eq!(at(&b), (x + 1, y + 5, 0));
    b.keys("r");
    assert_eq!(at(&b), (x + 1, y + 5, 1));
    b.keys("+");
    assert_eq!(b.circuit().part(id).unwrap().value, 55.);
    b.keys("e900");
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("Type a number from 0 to 100"), "{}", b.screen());
    b.keys("30");
    b.key(KeySymbol::Enter);
    assert_eq!(b.circuit().part(id).unwrap().value, 30.);
    // The breadboard carries what is plugged into it; the board cannot be deleted.
    b.go("+1");
    b.keys("m");
    b.key(KeySymbol::Down);
    b.key(KeySymbol::Enter);
    let board = b.circuit().board_part().unwrap().clone();
    assert_eq!(board.y, Circuit::new(b.app.project.board).board_part().unwrap().y + 1);
    b.go("gpio4");
    b.keys("d");
    assert!(b.circuit().board_part().is_some());
}

#[test]
fn a_circuit_changed_elsewhere_is_not_overwritten_at_once() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    let root = b.app.project.root.clone();
    let mut theirs = b.circuit().clone();
    theirs.add(Kind::Servo, 40, 5);
    theirs.save(&root).unwrap();
    // Without changes here, the new version simply shows.
    b.wait(5, |a| a.circuit.as_ref().is_some_and(|c| c.parts.iter().any(|p| p.kind == Kind::Servo)));

    b.add("led", "a24");
    theirs.add(Kind::Battery, 45, 12);
    theirs.save(&root).unwrap();
    b.control('s');
    assert_eq!(b.circuit_on_disk(), theirs);
    assert!(b.screen().contains("changed by another program"), "{}", b.screen());
    // Any other key takes the first press back.
    b.key(KeySymbol::Left);
    b.control('s');
    assert_eq!(b.circuit_on_disk(), theirs);
    let mine = b.circuit().clone();
    // L takes theirs, and undo still has mine.
    b.keys("L");
    assert_eq!(*b.circuit(), theirs);
    b.keys("u");
    assert_eq!(*b.circuit(), mine);
    b.control('s');
    assert_eq!(b.circuit_on_disk(), mine);
    // Two presses do replace it.
    theirs.save(&root).unwrap();
    b.keys("r");
    b.control('s');
    b.control('s');
    assert_eq!(b.circuit_on_disk(), *b.circuit());
}

#[test]
fn quitting_with_circuit_changes_needs_a_second_press() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    b.add("led", "a24");
    b.key(KeySymbol::Function(2));
    b.control('q');
    assert!(!b.app.quit);
    assert!(b.screen().contains("Not saved: the circuit"));
    b.control('q');
    assert!(b.app.quit);
}

#[test]
fn an_unreadable_circuit_is_left_alone_until_it_is_fixed() {
    let mut b = Bench::new();
    let path = b.app.project.root.join("circuit.json");
    let newer = r#"{"parts":[{"id":1,"kind":"warp_drive","x":0,"y":0}],"wires":[]}"#;
    std::fs::write(&path, newer).unwrap();
    b.wait(5, |a| a.circuit.is_none());
    b.key(KeySymbol::Function(2));
    assert!(b.screen().contains("warp_drive"), "{}", b.screen());
    b.keys("a");
    b.control('s');
    b.key(KeySymbol::Function(5));
    assert!(b.app.job.is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    std::fs::write(&path, newer.replace("warp_drive", "led").replace("\"y\":0", "\"y\":0,\"glow\":7")).unwrap();
    b.wait(5, |a| a.circuit.is_some());
    // What only a newer version knows survives an edit here.
    b.go("led");
    b.keys("c");
    b.control('s');
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"glow\": 7") && text.contains("\"model\": 1"), "{text}");
}

#[test]
fn an_open_circuit_file_follows_the_drawing() {
    let mut b = Bench::new();
    b.click("circuit.json");
    let ix = b.app.active;
    b.key(KeySymbol::Function(2));
    b.add("buzz", "a24");
    b.control('s');
    b.key(KeySymbol::Function(2));
    assert!(b.app.buffers[ix].path.ends_with("circuit.json") && !b.app.buffers[ix].dirty);
    let shown = b.session.widget_value(b.app.buffers[ix].key).unwrap().value().to_string();
    assert!(shown.contains("buzzer"));
    // And the other way round.
    b.control('f');
    b.type_text("buzzer");
    b.key(KeySymbol::Enter);
    b.type_text("led");
    b.control('s');
    b.wait(5, |a| a.circuit.as_ref().is_some_and(|c| c.parts.iter().any(|p| p.kind == Kind::Led)));
}

#[test]
fn the_mouse_draws_wires_moves_parts_and_chooses_from_lists() {
    let mut b = Bench::new();
    b.click("Show circuit");
    assert!((b.app.view == View::Circuit));
    // Screen cell of a named place.
    let cell = |b: &mut Bench, name: &str, dy: i32| {
        b.go(name);
        let (x, y) = b.app.sheet.cursor;
        let origin = (0..200).flat_map(|c| (0..60).map(move |r| (c, r))).find(|(c, r)| {
            b.app.sheet.canvas.read(|v| matches!(v.hit(*c, *r), crate::canvas::Hit::Grid(at) if at == (x, y + dy)))
        });
        // The frame and the title are outside the view.
        origin.map(|(c, r)| (c + 1, r + 2)).unwrap()
    };
    b.keys("a");
    b.click("Buzzer");
    let place = cell(&mut b, "c20", 0);
    b.drag(place, place);
    let buzzer = b.app.sheet.selected.unwrap();
    assert_eq!(b.circuit().part(buzzer).unwrap().kind, Kind::Buzzer);
    let wires = b.circuit().wires.len();
    let (from, to) = (cell(&mut b, "a26", 0), cell(&mut b, "e28", 0));
    b.drag(from, to);
    assert_eq!(b.circuit().wires.len(), wires + 1);
    let before = b.circuit().part(buzzer).map(|p| (p.x, p.y)).unwrap();
    let body = cell(&mut b, "Buzzer +", 0);
    // The body is two rows above the legs.
    b.drag((body.0, body.1 - 2), (body.0 + 6, body.1 + 1));
    assert_eq!(b.circuit().part(buzzer).map(|p| (p.x, p.y)), Some((before.0 + 3, before.1 + 3)));
    b.click("a26 to e28");
    b.keys("d");
    assert_eq!(b.circuit().wires.len(), wires);
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn a_slider_changes_a_running_simulation_and_the_code() {
    let mut b = Bench::with_sketch(DIMMER);
    let (_, led) = led_on_gpio4(&mut b);
    b.key(KeySymbol::Function(5));
    b.wait(60, |a| a.telemetry.latest_time() > 0. && a.frame.is_some());
    let light = move |a: &App| a.frame.as_ref().and_then(|f| f.parts.get(&led)).map_or(0., |s| s.level);
    assert_eq!(light(&b.app), 0.);
    b.panel(Panel::Tune);
    b.input(press_with(KeySymbol::Right, Modifiers::SHIFT));
    b.key(KeySymbol::Right);
    assert_eq!(b.app.knobs[0].live, 55.);
    b.wait(10, |a| light(a) > 0.);
    let dim = light(&b.app);
    b.key(KeySymbol::End);
    assert_eq!(b.app.knobs[0].live, 255.);
    b.wait(10, |a| light(a) > dim * 1.5);
    // A board that restarts has the old value until everything is sent again.
    b.key(KeySymbol::Function(10));
    b.wait(20, |a| light(a) == 0.);
    b.keys("a");
    b.wait(10, |a| light(a) > dim);

    b.key(KeySymbol::Enter);
    assert!((b.app.view == View::Code));
    let text = |b: &Bench| b.session.widget_value(b.app.buffers[0].key).unwrap().value().to_string();
    assert_eq!(text(&b), DIMMER.replace("level = 0;", "level = 255;"));
    assert_eq!(b.disk(), DIMMER, "writing to the code is an edit, not a save");
    assert!(b.app.buffers[0].dirty);
    b.key(KeySymbol::Escape);
    b.control('z');
    assert_eq!(text(&b), DIMMER);
    assert!(!b.app.buffers[0].dirty);
}

#[test]
fn edits_in_the_code_move_the_sliders() {
    let mut b = Bench::with_sketch("float kp = 1.0; // @tune 0..10\nint speed = 5; // @tune 0..9\nvoid setup() {}\nvoid loop() {}\n");
    b.panel(Panel::Tune);
    b.key(KeySymbol::Right);
    assert_eq!(b.app.knobs[0].live, 1.05);
    assert!(b.screen().contains("in the code: 1.0"), "{}", b.screen());
    b.key(KeySymbol::Down);
    b.key(KeySymbol::PageUp);
    assert_eq!(b.app.knobs[1].live, 9.);
    b.key(KeySymbol::Escape);
    let settled = |a: &App| a.changed_at.is_none();
    // Something else changes: the sliders stay where they were put.
    b.type_text("// note\n");
    b.wait(5, settled);
    assert_eq!((b.app.knobs[0].live, b.app.knobs[1].live), (1.05, 9.));
    // The value itself changes: the code wins.
    b.control('f');
    b.type_text("1.0");
    b.key(KeySymbol::Enter);
    b.type_text("2.5");
    b.wait(5, settled);
    assert_eq!((b.app.knobs[0].live, b.app.knobs[1].live), (2.5, 9.));
    // With the mouse: a drag to the end, then the wheel on the other slider.
    let screen = b.screen();
    let row = |name: &str| screen.lines().position(|l| l.contains(name)).unwrap() as u16 - 2;
    b.drag((20, row("kp    ")), (100, row("kp    ")));
    assert_eq!((b.app.knob, b.app.knobs[0].live), (0, 10.));
    let pointer = PointerKind::Wheel { x: 0, y: 1 };
    b.input(InteractionInput::Pointer { column: 30, row: row("speed    "), pointer, modifiers: Modifiers::NONE });
    assert_eq!((b.app.knob, b.app.knobs[1].live), (1, 8.));
}

#[test]
fn every_view_survives_small_terminals() {
    for (columns, rows) in [(80, 24), (40, 12), (30, 9), (12, 6), (5, 3), (1, 1)] {
        for template in [Template::MotorPid, Template::Rover] {
            let mut b = Bench::sized(template, columns, rows);
            for panel in Panel::ALL {
                b.panel(panel);
            }
            b.key(KeySymbol::Function(2));
            for keys in ["]]]]]]]]", "l", "a", "?"] {
                b.keys(keys);
                b.key(KeySymbol::PageDown);
                b.key(KeySymbol::Escape);
            }
            for (column, row) in [(0, 0), (columns - 1, rows / 2), (columns / 2, rows - 1)] {
                b.input(InteractionInput::Pointer { column, row, pointer: PointerKind::Wheel { x: 1, y: 3 }, modifiers: Modifiers::NONE });
                b.drag((column, row), (columns / 2, rows / 2));
            }
        }
    }
}

#[test]
fn displays_and_motion_sensors_are_added_and_tilted() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    let sensor = b.add("motion", "a22");
    let oled = b.add("oled", "a10");
    assert_eq!(b.circuit().part(oled).unwrap().kind, Kind::Oled);
    let dials = |b: &Bench| b.circuit().part(sensor).unwrap().dials().iter().map(|d| d.1).collect::<Vec<_>>();
    b.app.select(sensor);
    b.settle();
    b.keys("e20");
    b.key(KeySymbol::Enter);
    b.keys("v");
    assert!(b.screen().contains("Now setting Roll"), "{}", b.screen());
    b.keys("e-30");
    b.key(KeySymbol::Enter);
    b.keys("vv+");
    assert_eq!(dials(&b), [20., -30., 0., 5.]);
    b.keys("u");
    assert_eq!(dials(&b)[1], 0., "a typed value can be undone");
    b.keys("U");
    // The same four values on the bench.
    b.key(KeySymbol::Function(2));
    b.panel(Panel::Bench);
    for _ in 0..10 {
        if view::selected_part(&b.session) != Some(sensor) {
            b.key(KeySymbol::Down);
        }
    }
    assert_eq!(view::selected_part(&b.session), Some(sensor));
    assert!(b.screen().contains("Next value"), "{}", b.screen());
    let before = dials(&b);
    b.keys("v+");
    let after = dials(&b);
    assert_eq!(before.iter().zip(&after).filter(|(x, y)| x != y).count(), 1, "{before:?} {after:?}");
    b.control('q');
    assert!(!b.app.quit, "a tilt is a change to save");
}

#[test]
fn every_part_can_be_placed_and_all_its_values_set() {
    for spec in crate::canvas::menu("", &[]) {
        let mut b = Bench::sized(Template::Blink, 120, 40);
        b.key(KeySymbol::Function(2));
        b.keys("a");
        b.keys(spec.name);
        // One name can be part of another.
        for _ in crate::canvas::menu(spec.name, &[]).iter().take_while(|s| s.kind != spec.kind) {
            b.key(KeySymbol::Down);
        }
        b.key(KeySymbol::Enter);
        b.go("c30");
        b.key(KeySymbol::Enter);
        let id = b.app.sheet.selected.unwrap();
        let part = |b: &Bench| b.circuit().part(id).unwrap().clone();
        assert_eq!(part(&b).kind, spec.kind);
        let values = crate::circuit::settings(&part(&b));
        for (v, _) in &values {
            assert!(b.app.set_value(id, &v.max.to_string()), "{} {}", spec.name, v.label);
            b.app.next_setting(id);
        }
        assert!(crate::circuit::settings(&part(&b)).iter().all(|(v, now)| *now == v.max), "{}", spec.name);
    }
}

#[test]
fn parts_from_the_projects_own_files_can_be_placed() {
    let mut b = Bench::sized(Template::Blink, 120, 40);
    let root = b.app.project.root.clone();
    std::fs::create_dir_all(root.join("parts")).unwrap();
    std::fs::write(root.join("parts/soil.toml"), solder_core::own::EXAMPLE).unwrap();
    assert!(b.app.sync_circuit(), "a new file is noticed");
    b.key(KeySymbol::Function(2));
    b.keys("asoil");
    assert!(b.screen().contains("Soil moisture sensor"), "{}", b.screen());
    b.key(KeySymbol::Enter);
    b.go("c30");
    b.key(KeySymbol::Enter);
    let id = b.app.sheet.selected.unwrap();
    assert!(b.app.set_value(id, "70 %"));
    assert!(b.screen().contains("Soil"), "{}", b.screen());
    b.control('s');
    assert!(!b.app.circuit_dirty());

    // Another leg does not count as a change of the circuit, and a mistake is a problem in its file.
    let with = |names: &str| solder_core::own::EXAMPLE.replace(r#"["VCC", "GND", "AO"]"#, names);
    std::fs::write(root.join("parts/soil.toml"), with(r#"["AO", "GND", "VCC", "DO"]"#)).unwrap();
    assert!(b.app.sync_circuit() && !b.app.circuit_dirty());
    assert_eq!(b.circuit().part(id).unwrap().terminal_count(b.app.project.board), 4);
    std::fs::write(root.join("parts/soil.toml"), with("[]")).unwrap();
    assert!(b.app.sync_circuit());
    let problem = b.app.problems.iter().find(|p| p.at.is_some()).expect("a problem in the file");
    assert!(problem.text(&root).starts_with("parts/soil.toml:7: a part has 1 to 64 legs"), "{}", problem.text(&root));
    assert!(!b.app.sync_circuit(), "nothing new");
}

#[test]
fn completion_keys_leave_the_circuit_alone() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    for n in [1, 12] {
        b.key(KeySymbol::Function(n));
        assert!((b.app.view == View::Circuit) && b.screen().contains("work in the code"), "{}", b.screen());
    }
    b.key(KeySymbol::Function(2));
    assert!((b.app.view == View::Code));
}

#[test]
fn an_unreadable_file_does_not_take_unsaved_circuit_changes() {
    let mut b = Bench::new();
    let path = b.app.project.root.join("circuit.json");
    let good = std::fs::read_to_string(&path).unwrap();
    b.key(KeySymbol::Function(2));
    b.add("led", "a24");
    let mine = b.circuit().clone();
    std::fs::write(&path, "{ half written").unwrap();
    b.wait(5, |a| a.sheet.theirs.is_some());
    b.keys("L");
    assert_eq!(*b.circuit(), mine);
    assert!(b.screen().contains("your version stays"), "{}", b.screen());
    b.control('q');
    assert!(!b.app.quit && b.app.circuit_dirty());
    // Replacing the file still takes two presses.
    b.key(KeySymbol::Left);
    b.control('s');
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ half written");
    // Once it is repaired, L takes it and undo has mine.
    std::fs::write(&path, good).unwrap();
    b.keys("L");
    assert_ne!(*b.circuit(), mine);
    b.keys("u");
    assert_eq!(*b.circuit(), mine);
    std::fs::write(&path, "{ again").unwrap();
    b.control('s');
    b.control('s');
    assert_eq!(b.circuit_on_disk(), mine);
}

/// One arrow key moves over a letter with its accent, or a joined emoji.
#[test]
fn characters_made_of_several_parts_do_not_shift_edits() {
    for odd in ["cafe\u{301}", "\u{1f469}\u{200d}\u{1f680}", "caf\u{e9}"] {
        let line = format!("/* {odd} */ int speed = 1;");
        let mut b = Bench::with_sketch(&format!("void setup() {{}}\n{line}\nvoid loop() {{}}\n"));
        let editor = |b: &Bench| b.session.widget_value(b.app.buffers[0].key).unwrap().clone();
        let column = line[..line.find("speed").unwrap()].chars().count() as u32;
        let main = b.main();
        b.app.open(&main, Some((1, column)), &mut b.session).unwrap();
        assert!(editor(&b).value()[editor(&b).cursor()..].starts_with("speed"), "{odd}");
        b.control('f');
        b.type_text("speed");
        b.key(KeySymbol::Enter);
        assert_eq!(&editor(&b).value()[editor(&b).selection()], "speed");
        let span = Position { line: 1, column }..Position { line: 1, column: column + 5 };
        b.app.replace(&span, "velocity", &mut b.session).unwrap();
        assert!(editor(&b).value().contains(&line.replace("speed", "velocity")), "{}", editor(&b).value());
        b.control('z');
        assert!(!b.app.buffers[0].dirty, "one undo takes it back");
    }
}

/// GPIO4 with 50 Hz and a voltage that follows it, 200 ms long.
fn recorded(levels: usize, volts: usize) -> Arc<Mutex<Capture>> {
    let mut c = Capture::new(1000);
    c.set_span(190_000_000);
    c.set_trigger(crate::scope::untriggered());
    (0..levels).for_each(|_| _ = c.add_digital(""));
    (0..volts).for_each(|_| _ = c.add_analog(""));
    for i in 0..20i64 {
        (0..levels).for_each(|n| c.push_level(n, i * 10_000_000, i % 2 == 0));
        (0..volts).for_each(|n| c.push_volts(n, i * 10_000_000, if i % 2 == 0 { 3.3 } else { 0. }));
        c.commit(i * 10_000_000);
    }
    Arc::new(Mutex::new(c))
}

#[test]
fn the_scope_panel_adds_measures_and_removes_signals() {
    let mut b = Bench::sized(Template::Blink, 120, 50);
    b.key(KeySymbol::Function(2));
    b.add("led", "a24");
    b.key(KeySymbol::Function(2));
    b.panel(Panel::Scope);
    assert!(!b.app.scope.points.is_empty(), "it starts with the pins in the code");
    while !b.app.scope.points.is_empty() {
        b.keys("d");
    }
    assert!(b.screen().contains("a adds a signal"), "{}", b.screen());
    b.keys("a4");
    b.key(KeySymbol::Enter);
    b.keys("awheel");
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("Nothing is called"), "it asks again: {}", b.screen());
    b.type_text("LED A");
    b.key(KeySymbol::Enter);
    let [Point::Level(4), Point::Volts(_)] = b.app.scope.points[..] else { panic!("{:?}", b.app.scope.points) };
    assert_eq!(b.session.focused_key(), Some(view::SCOPE));
    assert!(b.screen().contains("F5 starts the simulation"), "{}", b.screen());

    b.app.scope.recording = Some(recorded(1, 1));
    b.app.show(&mut b.session).unwrap();
    let screen = b.screen();
    for part in ["GPIO4", "LED A", "50 Hz", "0.00 to 3.30 V", "PWM edges are redrawn", "┌"] {
        assert!(screen.contains(part), "no {part} in\n{screen}");
    }
    // A trigger on the voltage has a level, and only then are there keys for it.
    assert!(!screen.contains("+ -"));
    b.keys("t+");
    let (point, _, level) = b.app.scope.trigger.unwrap();
    assert_eq!((point, level), (b.app.scope.points[1], 1.75));
    assert!(b.screen().contains("+ - ") && b.screen().contains("LED A rising through 1.75 V"), "{}", b.screen());
    b.keys("tt");
    assert!(b.app.scope.trigger.is_none(), "rising, falling, none");
    assert!(b.screen().contains("100 ms | no trigger"), "{}", b.screen());
    b.key(KeySymbol::Left);
    assert!(b.screen().contains("50 ms | no trigger"), "{}", b.screen());
    b.keys("s");
    assert!(b.app.scope.trigger.is_none());
    // Deleting the part takes its probe along.
    let part = b.circuit().parts.iter().find(|p| p.kind == Kind::Led).unwrap().id;
    b.app.circuit.as_mut().unwrap().remove(part);
    b.settle();
    b.app.show(&mut b.session).unwrap();
    assert_eq!(b.app.scope.points, [Point::Level(4)]);
    b.key(KeySymbol::Escape);
    b.type_text("x");
    assert!(b.app.buffers[0].dirty, "Escape goes back to the editor");
}

#[test]
fn the_scope_panel_survives_small_terminals_with_many_signals() {
    for (columns, rows) in [(200, 60), (90, 30), (80, 24), (40, 12), (20, 8), (5, 3), (1, 1)] {
        let mut b = Bench::sized(Template::MotorPid, columns, rows);
        b.panel(Panel::Scope);
        for n in [2, 4, 5, 18, 19, 21, 22, 23, 25] {
            b.app.add_probe(&n.to_string());
        }
        assert_eq!(b.app.scope.points.len(), 8, "no more than fit");
        b.app.scope.recording = Some(recorded(8, 0));
        b.app.show(&mut b.session).unwrap();
        for _ in 0..9 {
            b.key(KeySymbol::Up);
        }
        b.keys("t");
        for key in [KeySymbol::Down, KeySymbol::Left, KeySymbol::Right, KeySymbol::PageDown] {
            (0..9).for_each(|_| b.key(key.clone()));
        }
        // A panel without a single row takes no keys.
        assert!(rows < 8 || b.app.scope.at == 7, "{columns}x{rows}");
        if columns >= 40 {
            let last = crate::traces::point_name(b.app.scope.points[7], None, b.app.project.board);
            assert!(b.screen().contains(&last), "the chosen lane is in sight:\n{}", b.screen());
        }
    }
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn compiler_errors_go_when_their_file_is_edited() {
    let mut b = Bench::with_sketch("#include <Arduino.h>\nvoid setup() {\n  nope();\n}\nvoid loop() {}\n");
    b.key(KeySymbol::Function(5));
    b.wait(60, |a| a.job.is_none());
    let reported = |a: &App| a.problems.iter().any(|p| p.message.contains("nope"));
    assert!(reported(&b.app), "{}", b.screen());
    b.key(KeySymbol::Escape);
    b.type_text("// one\n// two\n");
    b.wait(5, |a| !reported(a));
}

fn offer(insert: &str, column: u32) -> Completion {
    let at = Position { line: 0, column };
    Completion { label: insert.into(), detail: String::new(), doc: String::new(), kind: Item::Function, insert: insert.into(), span: at..at }
}

#[test]
fn a_shortcut_closes_the_completions_and_goes_back_to_the_code() {
    let mut b = Bench::new();
    b.app.answer_completion(vec![offer("println(", 0)], &b.session);
    b.settle();
    assert_eq!(b.session.focused_key(), Some(view::OFFERS));
    b.control('s');
    assert!(b.app.language.offers.is_empty());
    assert_eq!(b.session.focused_key(), Some(b.app.buffers[0].key));
    b.type_text("x");
    assert!(b.app.buffers[0].dirty);
}

#[test]
fn late_completions_do_not_interrupt_a_question() {
    let mut b = Bench::new();
    b.control('f');
    b.app.answer_completion(vec![offer("println(", 0)], &b.session);
    b.settle();
    assert_eq!(b.session.focused_key(), Some(view::PROMPT));
    assert!(b.app.language.offers.is_empty());
}

#[test]
fn a_knob_turned_during_a_move_stays_turned() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    let id = b.add("potent", "c22");
    let part = |b: &Bench| b.circuit().part(id).unwrap().clone();
    let before = part(&b);
    b.keys("m");
    b.key(KeySymbol::Right);
    assert!(b.app.turn_knob(id, 0.15));
    b.key(KeySymbol::Escape);
    assert_eq!((part(&b).x, part(&b).y, part(&b).value), (before.x, before.y, before.value + 15.));
}

#[test]
fn a_circuit_broken_in_the_editor_is_named_before_the_simulation_builds() {
    let mut b = Bench::new();
    b.click("circuit.json");
    b.type_text("oops ");
    b.key(KeySymbol::Function(5));
    assert!(b.app.job.is_none() && b.app.circuit.is_none());
    assert!(b.screen().contains("circuit.json"), "{}", b.screen());
    assert!(matches!(&b.app.status, Some((_, crate::app::Tone::Error))), "{:?}", b.app.status);
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn a_circuit_broken_during_the_build_is_the_reason_that_nothing_runs() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(5));
    assert!(b.app.job.is_some());
    std::fs::write(b.app.project.root.join("circuit.json"), "oops").unwrap();
    b.app.sync_circuit();
    b.wait(60, |a| a.job.is_none());
    assert!(b.app.link.is_none());
    assert!(b.app.output.lines.iter().any(|(l, _)| l.starts_with("The simulation did not start.")), "{:?}", b.app.output.lines);
}

#[test]
fn leaving_the_circuit_takes_its_question_along() {
    let mut b = Bench::new();
    b.key(KeySymbol::Function(2));
    b.keys("g");
    assert!(b.app.prompt.is_some());
    b.control('e');
    assert!(b.app.prompt.is_none() && (b.app.view == View::Code));
}

#[test]
fn sliders_with_one_name_write_to_their_own_lines() {
    let code = |a: u32, b: u32| format!("void setup() {{\n  static int gain = {a}; // @tune 0..9\n}}\nvoid loop() {{\n  static int gain = {b}; // @tune 0..9\n}}\n");
    let mut b = Bench::with_sketch(&code(1, 2));
    b.panel(Panel::Tune);
    b.key(KeySymbol::Down);
    b.key(KeySymbol::End);
    b.key(KeySymbol::Enter);
    assert_eq!(b.session.widget_value(b.app.buffers[0].key).unwrap().value(), code(1, 9));
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn the_board_in_the_circuit_shows_its_pins_live() {
    let mut b = Bench::with_sketch("#include <Arduino.h>\nvoid setup() { pinMode(4, OUTPUT); digitalWrite(4, HIGH); }\nvoid loop() { delay(10); }\n");
    b.key(KeySymbol::Function(2));
    b.go("4");
    assert!(!b.screen().contains("now high"));
    b.key(KeySymbol::Function(5));
    // Once it stays high, it is no longer "changing".
    b.wait(60, |a| a.pins.get(&4).is_some_and(|p| p.high && !p.moved));
    assert!(b.screen().contains("GPIO4: now high, 3.30 V, output, not connected"), "{}", b.screen());
    b.key(KeySymbol::Function(5));
    assert!(b.app.pins.is_empty() && !b.screen().contains("now high"), "old readings do not stay");
}

#[test]
fn writing_a_slider_to_the_code_takes_a_pending_quit_back() {
    let mut b = Bench::with_sketch("float kp = 1.0; // @tune 0..10\nvoid setup() {}\nvoid loop() {}\n");
    b.type_text("// x\n");
    b.panel(Panel::Tune);
    b.control('q');
    b.key(KeySymbol::Right);
    b.key(KeySymbol::Enter);
    b.control('q');
    assert!(!b.app.quit && b.screen().contains("Not saved"), "{}", b.screen());
    b.control('q');
    assert!(b.app.quit);
}

#[test]
fn sliders_reach_every_step_and_go_back_to_the_code_exactly() {
    let mut b = Bench::with_sketch("float a = 0.0; // @tune 0..2 step 0.25\nfloat b = 2; // @tune 0..5 step 0.5\n\
        float c = 1.234; // @tune 0..10\nfloat d = 0.0004; // @tune 0..1\nfloat e = 12.5; // @tune 0..10\nvoid setup() {}\nvoid loop() {}\n");
    b.panel(Panel::Tune);
    let live = |b: &Bench, ix: usize| b.app.knobs[ix].live;
    let mut seen = Vec::new();
    for _ in 0..5 {
        b.key(KeySymbol::Right);
        seen.push(live(&b, 0));
    }
    assert_eq!(seen, [0.25, 0.5, 0.75, 1., 1.25]);
    b.key(KeySymbol::Down);
    b.key(KeySymbol::Left);
    assert_eq!(live(&b, 1), 1.5);
    for (ix, value) in [(2, 1.234), (3, 0.0004), (4, 12.5)] {
        b.key(KeySymbol::Down);
        b.key(KeySymbol::Home);
        assert_eq!(live(&b, ix), 0.);
        b.keys("r");
        assert_eq!(live(&b, ix), value);
    }
    let all: Vec<String> = b.app.knobs.iter().map(|k| k.param.command(k.live)).collect();
    assert_eq!(all, ["a=1.25", "b=1.5", "c=1.234", "d=0.0004", "e=12.5"]);
}

#[test]
fn the_world_is_built_with_keys_and_the_mouse_and_saved() {
    use solder_core::world::{Scene, edit::Item};
    let mut b = Bench::sized(Template::Blink, 100, 36);
    b.alt('w');
    assert!(b.app.view == View::World && b.screen().contains("no world yet"), "{}", b.screen());
    b.keys("n");
    assert!(b.app.world_dirty() && b.screen().contains("▀▀▀▀"), "{}", b.screen());
    let things = b.app.world_scene().unwrap().things.len();
    b.keys("ab");
    let scene = |b: &Bench| b.app.world_scene().unwrap();
    assert_eq!(scene(&b).things.len(), things + 1);
    let at = scene(&b).things.last().unwrap().at;
    b.key(KeySymbol::Right);
    b.key(KeySymbol::Up);
    assert_eq!(scene(&b).things.last().unwrap().at, [at[0] + 10., at[1] + 10.]);
    b.keys(".");
    assert_eq!(scene(&b).things.last().unwrap().turn, -15.);
    b.keys("eheight 9999");
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("Height goes from 1 to 5000"), "it is asked again: {}", b.screen());
    b.keys("height=70 length 80");
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("height 70mm"), "{}", b.screen());
    b.control('s');
    assert!(!b.app.world_dirty());
    assert_eq!(Scene::load(&b.app.project.root).unwrap().unwrap(), scene(&b));

    b.keys("d");
    assert_eq!(scene(&b).things.len(), things);
    b.keys("u");
    assert_eq!(scene(&b).things.len(), things + 1);
    assert!(!b.app.world_dirty());

    // The other view, all keys, and the robot under the pointer.
    b.keys("v");
    assert!(b.app.arena.plan);
    b.keys("?");
    assert!(b.screen().contains("take it away"));
    b.key(KeySymbol::Escape);
    b.keys("]");
    assert_eq!(b.app.arena.editor.as_ref().unwrap().selected, Some(Item::Robot));
    b.alt('w');
    assert!(b.app.view == View::Code);
}

#[test]
fn the_simulated_robot_drives_through_its_world() {
    let mut b = Bench::sized(Template::LineFollower, 100, 36);
    b.alt('w');
    b.key(KeySymbol::Function(5));
    let start = b.app.world_scene().unwrap().robot.at.map(|v| v / 1000.);
    let away = move |a: &App| a.frame.as_ref().and_then(|f| f.place.as_ref()).map_or(0., |p| (p.motion.robot.at.x - start[0]).hypot(p.motion.robot.at.y - start[1]));
    b.wait(90, |a| away(a) > 0.2);
    b.app.show(&mut b.session).unwrap();
    assert!(b.screen().contains("m/s"), "{}", b.screen());
    b.keys("s");
    b.wait(10, |a| away(a) < 0.15);
}

#[test]
fn the_robot_is_tested_and_tuned_beside_the_code() {
    let mut b = Bench::sized(Template::MotorPid, 110, 36);
    let file = b.app.project.root.join("tests.json");
    let text = std::fs::read_to_string(&file).unwrap().replace("\"seconds\": 6.0", "\"seconds\": 4.0").replace("\"tries\": 100", "\"tries\": 12");
    std::fs::write(&file, &text).unwrap();
    b.alt('t');
    assert!(b.app.trials.is_some());
    b.wait(60, |a| a.trials.is_none());
    b.app.show(&mut b.session).unwrap();
    assert!(b.screen().contains("PASSED  Reaches its speed") && b.screen().contains("The test passed."), "{}", b.screen());
    // The search moves the sliders and leaves the code alone.
    let main = b.app.project.main_file().unwrap();
    let code = std::fs::read_to_string(&main).unwrap().replace("float kp = 1.2;", "float kp = 0.1;");
    std::fs::write(&main, &code).unwrap();
    b.app.set_params(solder_core::tune::find(&main, &code));
    b.app.try_robot(solder_core::trial::Aim::Tune, &mut b.session).unwrap();
    b.wait(90, |a| a.trials.is_none());
    let kp = b.app.knobs.iter().find(|k| k.param.name == "kp").unwrap();
    assert!(kp.live > 0.1, "{}", kp.live);
    assert_eq!(std::fs::read_to_string(&main).unwrap(), code);
    // What breaks it is told in the same place.
    b.app.try_robot(solder_core::trial::Aim::Weak, &mut b.session).unwrap();
    b.wait(90, |a| a.trials.is_none());
    b.app.show(&mut b.session).unwrap();
    assert!(b.screen().contains("single failures make a test fail"), "{}", b.screen());
    // The same key stops them.
    b.app.try_robot(solder_core::trial::Aim::Tune, &mut b.session).unwrap();
    b.alt('t');
    assert!(b.app.trials.is_none());
    // Without tests it makes a first one.
    std::fs::remove_file(&file).unwrap();
    b.alt('t');
    assert!(file.exists());
}

#[test]
fn parts_break_with_a_key_and_are_mended_with_another() {
    let mut b = Bench::sized(Template::MotorPid, 120, 36);
    b.key(KeySymbol::Function(2));
    let motor = b.app.circuit.as_ref().unwrap().parts.iter().find(|p| p.kind == solder_core::circuit::Kind::EncoderMotor).unwrap().id;
    b.key(KeySymbol::Function(5));
    let rpm = move |a: &App| a.frame.as_ref().and_then(|f| f.parts.get(&motor)).map_or(0., |p| p.rpm);
    b.wait(90, |a| rpm(a) > 60.);
    b.app.select(motor);
    b.keys("x");
    assert!(b.screen().contains("Stuck"), "{}", b.screen());
    b.wait(10, |a| rpm(a) == 0.);
    b.keys("X");
    assert!(b.screen().contains("mended"), "{}", b.screen());
    b.wait(10, |a| rpm(a) > 60.);
    assert!(b.app.sheet.mishaps.is_empty() && !b.app.circuit_dirty());
}

#[test]
fn a_kept_plot_brings_the_motors_in_line() {
    let mut b = Bench::sized(Template::MotorPid, 140, 40);
    b.app.keep_measured();
    let said = b.app.status.clone().unwrap().0;
    assert!(b.app.measured.is_none() && said.contains("no curves yet"), "{said}");
    // The same program with a slower motor stands in for the real board.
    let project = b.app.project.clone();
    let motor = |c: &solder_core::circuit::Circuit| c.parts.iter().find(|p| solder_core::motor::is_dc(p.kind)).unwrap().clone();
    let ours = b.app.circuit.clone().unwrap();
    let id = motor(&ours).id;
    let bench = solder_core::trial::Bench::quickly(&project, ours.clone(), None).unwrap();
    let mut slow = ours.clone();
    solder_core::reality::apply(&mut slow, &[id], &[150., 1.5, 500. / 7., 0.1]);
    let real = solder_core::reality::simulate(&bench, &slow, 1., &|| false).unwrap().unwrap();
    for (t, v) in &real.curves.iter().find(|c| c.name == "rpm").unwrap().points {
        b.app.telemetry.push_line(*t, &format!("rpm:{v}"));
    }
    for (t, v) in &real.curves.iter().find(|c| c.name == "power").unwrap().points {
        b.app.telemetry.push_line(*t, &format!("power:{v}"));
    }
    b.app.keep_measured();
    assert!(project.root.join("measured.csv").exists() && b.app.measured.is_some());
    b.app.keep_measured();
    assert!(project.root.join("measured.old.csv").exists(), "the one before is kept");
    b.app.matched(Ok(solder_core::reality::Found {
        before: solder_core::reality::Gap { curves: vec![("rpm".into(), 0.4)], shift: 0. },
        after: solder_core::reality::Gap { curves: vec![("rpm".into(), 0.02)], shift: 0. },
        motors: vec![id], values: [150., 1.5, 500. / 7., 0.1],
        changes: vec![("Speed at 6 V", "rpm", 200., 150.)], silent: Vec::new(),
    }));
    assert_eq!(motor(b.app.circuit.as_ref().unwrap()).dials()[0].1, 150.);
    assert!(b.app.circuit_dirty(), "saving is up to the person");
}

#[test]
fn a_robot_is_chosen_from_a_list_and_built() {
    use solder_core::robot::Plan;
    let mut b = Bench::sized(Template::Robot, 110, 40);
    let plan = |b: &Bench| Plan::load(&b.app.project.root).unwrap().unwrap();
    assert_eq!(plan(&b).wheels, 2);
    b.alt('w');
    b.keys("b");
    assert!(b.screen().contains("Robot:") && b.screen().contains("The robot is built like this"), "{}", b.screen());
    b.key(KeySymbol::Down);
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("Build it again"), "{}", b.screen());
    b.keys("battery");
    b.key(KeySymbol::Enter);
    b.keys("99");
    b.key(KeySymbol::Enter);
    assert!(b.app.prompt.is_some(), "it is asked again: {}", b.screen());
    b.keys("9");
    b.key(KeySymbol::Enter);
    assert_eq!(plan(&b).wheels, 2, "nothing is written yet");
    b.key(KeySymbol::Home);
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("The robot is in the circuit"), "{}", b.screen());
    let made = plan(&b);
    assert_eq!((made.wheels, made.battery), (4, 9.));
    assert_eq!(b.app.world_scene().unwrap().robot.wheels.len(), 4);
    assert!(!b.app.world_dirty() && !b.app.circuit_dirty());
}
