use crate::app::{App, Panel, press, press_with};
use crate::view;
use solder_core::board;
use solder_core::project::{self, Template};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use termite::{InputModes, InteractionInput, KeySymbol, Modifiers, PointerButton, PointerKind, Session, Size, Theme};

struct Bench {
    _dir: tempfile::TempDir,
    app: App,
    session: Session,
}

impl Bench {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = project::create(&root, "robot", Template::Blink, board::by_id("esp32-devkit-v1").unwrap()).unwrap();
        let mut session = Session::headless(Size::new(120, 40), Theme::default()).unwrap();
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
            self.app.fit(self.session.draw().unwrap().size().rows);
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

    fn control(&mut self, c: char) {
        self.input(press_with(KeySymbol::Character(c), Modifiers::CONTROL));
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

    fn main(&self) -> PathBuf {
        self.app.project.root.join("src/main.cpp")
    }

    fn disk(&self) -> String {
        std::fs::read_to_string(self.main()).unwrap()
    }

    fn screen(&mut self) -> String {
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
    assert!(b.screen().contains("Not saved: src/main.cpp"));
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
