//! Commands by name, marks in the text, debugging, search, other boards and projects.

use super::*;
use crate::actions;
use crate::stepping::State;
use solder_core::debug::{Unavailable, simulated};
use solder_core::engine::Frame;
use solder_core::live::Pin;
use solder_core::spi::Picture;

const LOOP: &str = "#include <Arduino.h>\nint speed = 1;\nint twice(int v) {\n  int doubled = v * 2;\n  return doubled;\n}\nvoid setup() { Serial.begin(115200); }\nvoid loop() {\n  speed = twice(speed) % 1000 + 1;\n  Serial.println(speed);\n  delay(5);\n}\n";

impl Bench {
    /// Runs a command from the list by typing some of its name.
    fn command(&mut self, name: &str) {
        self.control('p');
        self.keys(name);
        self.key(KeySymbol::Enter);
    }

    fn answer(&mut self, text: &str) {
        self.keys(text);
        self.key(KeySymbol::Enter);
    }

    /// The row on screen that shows a line of the open file.
    fn row_of(&mut self, text: &str) -> String {
        let screen = self.screen();
        screen.lines().find(|l| l.contains(text)).unwrap_or_else(|| panic!("no {text}:\n{screen}")).into()
    }

    fn caret(&self) -> (u32, u32) {
        let at = self.app.caret(&self.session);
        (at.line, at.column)
    }

    fn active_text(&self) -> String {
        self.app.text(self.app.active, Some(&self.session))
    }
}

#[test]
fn every_command_is_in_the_list_with_its_key_and_runs_from_there() {
    let mut b = Bench::sized(Template::Blink, 80, 24);
    b.control('p');
    let screen = b.screen();
    assert!(screen.contains("Command:") && screen.contains("Build, or cancel") && screen.contains("F7"), "{screen}");
    // Down to the last one.
    b.key(KeySymbol::End);
    assert!(b.row_of("Quit").contains("Ctrl+Q"));
    b.key(KeySymbol::Escape);
    assert!(!b.app.popup.open);
    b.type_text("x");
    assert!(b.app.buffers[0].dirty, "the text has the keys again");
    b.command("circuit");
    assert_eq!(b.app.view, View::Circuit);
    b.command("back to the code");
    assert_eq!(b.app.view, View::Code);
}

#[test]
fn the_list_closes_with_a_click_beside_it_and_takes_one_on_a_row() {
    let mut b = Bench::new();
    b.control('p');
    b.click("No port chosen");
    assert!(!b.app.popup.open);
    b.control('p');
    b.keys("circuit");
    b.click("Circuit, or back");
    assert!(!b.app.popup.open && b.app.view == View::Circuit);
}

#[test]
fn commands_that_need_nothing_do_no_harm_when_nothing_is_there() {
    for circuit in [false, true] {
        let mut b = Bench::sized(Template::Blink, 80, 24);
        if circuit {
            b.key(KeySymbol::Function(2));
        }
        let slow = [actions::BUILD, actions::UPLOAD, actions::SIMULATE, actions::CONNECT, actions::CLEAN, actions::DEBUG, actions::QUIT];
        for a in actions::all().into_iter().filter(|a| !slow.contains(&a.id)) {
            b.app.act(a.id, &mut b.session).unwrap();
            b.settle();
            b.screen();
            b.key(KeySymbol::Escape);
        }
        assert!(!b.app.quit);
    }
}

#[test]
fn page_keys_and_line_numbers_move_through_a_file() {
    let mut b = Bench::new();
    let text: String = (1..=300).map(|n| format!("int n{n};\n")).collect();
    std::fs::write(b.app.project.root.join("src/long.h"), &text).unwrap();
    b.open_file("src/long.h");
    b.key(KeySymbol::PageDown);
    b.key(KeySymbol::PageDown);
    let (line, _) = b.caret();
    assert!((30..70).contains(&line), "{line}");
    b.key(KeySymbol::PageUp);
    b.key(KeySymbol::PageUp);
    assert_eq!(b.caret().0, 0);
    b.input(press_with(KeySymbol::End, Modifiers::CONTROL));
    assert_eq!(b.caret().0, 300);
    b.input(press_with(KeySymbol::Home, Modifiers::CONTROL));
    assert_eq!(b.caret(), (0, 0));
    b.control('g');
    b.answer("120:5");
    assert_eq!(b.caret(), (119, 4));
    assert!(b.screen().contains("int n120;"));
    b.control('g');
    b.answer("x");
    assert!(b.screen().contains("Type a line number"));
    // Moving around is no change, and typing after it can be undone.
    assert!(!b.app.buffers[b.app.active].dirty);
    b.type_text("x");
    b.key(KeySymbol::PageDown);
    b.control('z');
    assert!(!b.app.buffers[b.app.active].dirty);
}

#[test]
fn a_file_closes_and_unsaved_changes_need_a_second_press() {
    let mut b = Bench::new();
    b.open_file("src/a.h");
    b.type_text("int a;");
    b.control('w');
    assert_eq!(b.app.buffers.len(), 2);
    assert!(b.screen().contains("Ctrl+W again"));
    b.control('w');
    assert_eq!(b.app.buffers.len(), 1);
    assert_eq!(std::fs::read_to_string(b.app.project.root.join("src/a.h")).unwrap(), "");
    b.control('w');
    assert!(b.app.buffers.is_empty() && b.screen().contains("Choose a file"));
    // Nothing is open, and nothing breaks.
    for c in ['k', 'w', 's', 'g', 'f'] {
        b.control(c);
        b.key(KeySymbol::Escape);
    }
    b.control('o');
    b.answer("main.cpp");
    assert_eq!(b.app.buffers.len(), 1);
}

#[test]
fn a_mistake_is_shown_behind_its_line() {
    let mut b = Bench::with_sketch("#include <Arduino.h>\nvoid setup() {\n  pinMode(6, OUTPUT);\n}\nvoid loop() {}\n");
    b.wait(5, |a| !a.problems.is_empty());
    let row = b.row_of("pinMode(6, OUTPUT);");
    assert!(row.contains("3 !") && row.contains("◂"), "{row}");
    // Behind the list of commands, not on top of it.
    b.control('p');
    assert!(!b.screen().contains("◂"));
}

#[test]
fn breakpoints_follow_the_text_and_come_from_key_and_mouse() {
    let mut b = Bench::with_sketch(LOOP);
    b.control('g');
    b.answer("9");
    b.control('k');
    assert!(b.row_of("speed = twice(speed)").contains("9 ●"));
    b.input(press_with(KeySymbol::Home, Modifiers::CONTROL));
    b.type_text("// new\n");
    assert!(b.row_of("speed = twice(speed)").contains("10 ●"));
    b.control('z');
    assert!(b.row_of("speed = twice(speed)").contains("9 ●"));
    // The margin starts right of the tree and its frame.
    b.click(" 4 │   int doubled");
    assert!(b.row_of("int doubled").contains("4 ●"), "{}", b.screen());
    b.click(" 9 ●");
    assert_eq!(b.app.marks.breakpoints.len(), 1);
    // Text that is not code has none.
    b.open_file("notes.md");
    b.control('k');
    assert!(b.screen().contains("Only code files"));
}

#[test]
fn breakpoints_have_rules_and_are_there_the_next_time() {
    let mut b = Bench::with_sketch(LOOP);
    b.control('g');
    b.answer("9");
    b.app.act(actions::RULE, &mut b.session).unwrap();
    b.answer("speed > 3");
    assert!(b.screen().contains("Write it such as"), "{}", b.screen());
    b.answer("if speed > 3");
    assert!(b.row_of("speed = twice(speed)").contains("9 ◉"), "{}", b.screen());
    b.app.act(actions::RULE, &mut b.session).unwrap();
    assert!(b.screen().contains("if speed > 3"), "the question starts with what is there: {}", b.screen());
    b.key(KeySymbol::Escape);
    let kept = solder_core::debug::marks::kept(&b.app.project.root, 1);
    assert_eq!((kept.len(), kept[0].line, kept[0].rule.when.as_str()), (1, 8, "speed > 3"));
    // Pins of the board only.
    b.app.act(actions::PINS, &mut b.session).unwrap();
    b.answer("99");
    assert!(b.screen().contains("not a GPIO"));
    b.answer("4, 18");
    assert_eq!(b.app.debug.pins, 1 << 4 | 1 << 18);
}

/// Needs a debugger for this computer, as the `debug` command does.
#[test]
fn a_simulated_sketch_is_debugged_step_by_step() {
    if !simulated::allowed() {
        eprintln!("skipped: this computer does not let debuggers attach");
        return;
    }
    let mut b = Bench::with_sketch(LOOP);
    if let Err(Unavailable::Missing(m)) = simulated::plan(&b.app.project) {
        eprintln!("skipped: {} is not installed", m.tool);
        return;
    }
    b.app.port = Some(solder_core::serial::SIMULATED_BOARD.into());
    b.control('g');
    b.answer("9");
    b.control('k');
    b.control('d');
    b.wait(90, |a| a.stopped() || !a.busy_debugging());
    let said: Vec<_> = b.app.output.lines.iter().map(|l| l.0.clone()).collect();
    assert!(b.app.stopped(), "{said:#?}");
    assert_eq!(b.app.panel, Panel::Debug);
    let row = b.row_of("speed = twice(speed)");
    assert!(row.contains("9 ●▶"), "{row}");
    let screen = b.screen();
    assert!(screen.contains("CALL STACK") && screen.contains("main.cpp:9"), "{screen}");
    // Into the function, where its argument is.
    b.key(KeySymbol::Function(11));
    b.wait(20, |a| a.stopped() && a.debug.snapshot.selected().is_some_and(|f| f.function.contains("twice")));
    assert_ne!(b.session.focused_key(), Some(view::DEBUGGER));
    b.key(KeySymbol::Function(6));
    assert_eq!((b.app.panel, b.session.focused_key()), (Panel::Debug, Some(view::DEBUGGER)));
    b.keys("w");
    b.answer("v + 100");
    b.wait(20, |a| a.debug.snapshot.watches.iter().any(|w| w.1.is_ok()));
    let row = b.row_of("v + 100");
    assert!(row.contains("101"), "{row}");
    // A function further out, chosen in the panel, moves the mark in the text.
    b.key(KeySymbol::Down);
    b.key(KeySymbol::Enter);
    b.wait(20, |a| a.marks.current.as_ref().is_some_and(|c| c.1 == 8));
    assert_eq!(b.session.focused_key(), Some(view::DEBUGGER), "the keys stay in the panel");
    // Stepping out finishes the chosen function, and nothing called this one.
    b.keys("f");
    b.wait(20, |a| a.status.as_ref().is_some_and(|s| s.0.contains("outermost")));
    b.key(KeySymbol::Up);
    b.key(KeySymbol::Enter);
    b.wait(20, |a| a.marks.current.as_ref().is_some_and(|c| c.1 == 3));
    b.keys("f");
    b.wait(20, |a| a.stopped() && a.debug.snapshot.frame == 0 && a.debug.snapshot.selected().is_some_and(|f| f.function.contains("loop")));
    // Without breakpoints it runs until it is paused.
    b.app.marks.breakpoints.clear();
    b.app.toggle_breakpoint(Some(0), &b.session);
    b.app.toggle_breakpoint(Some(0), &b.session);
    b.keys("c");
    b.wait(20, |a| a.debug.state == State::Running);
    let lines = b.app.monitor.total;
    b.wait(20, |a| a.monitor.total > lines + 5);
    b.key(KeySymbol::Function(8));
    assert!(b.screen().contains("End debugging first"), "{}", b.screen());
    b.keys("p");
    b.wait(20, |a| a.stopped());
    b.keys("q");
    b.wait(20, |a| !a.busy_debugging());
    assert!(b.app.link.is_none() && b.app.marks.current.is_none(), "the simulation ends too");
    assert!(b.app.job.is_none());
}

#[test]
fn debugging_can_be_cancelled_while_it_builds() {
    let mut b = Bench::with_sketch(LOOP);
    b.app.port = Some(solder_core::serial::SIMULATED_BOARD.into());
    b.control('d');
    b.app.act(actions::STOP_DEBUG, &mut b.session).unwrap();
    b.wait(20, |a| !a.busy_debugging() && a.job.is_none());
    b.control('d');
    b.wait(30, |a| a.job.is_some() || !a.busy_debugging());
    b.app.act(actions::STOP_DEBUG, &mut b.session).unwrap();
    b.wait(20, |a| !a.busy_debugging() && a.job.is_none());
    assert!(b.app.link.is_none());
}

#[test]
fn search_lists_the_places_and_opens_one() {
    let mut b = Bench::new();
    std::fs::create_dir_all(b.app.project.root.join("src/sub")).unwrap();
    std::fs::write(b.app.project.root.join("src/sub/motor.h"), "int a;\nint MotorPin = 3;\n").unwrap();
    // What is typed and not saved counts too.
    b.type_text("// motorpin here\n");
    b.control('l');
    b.answer("motorpin");
    let screen = b.screen().replace('\\', "/");
    assert!(screen.contains("src/main.cpp:1") && screen.contains("src/sub/motor.h:2"), "{screen}");
    b.keys("int");
    b.key(KeySymbol::Enter);
    assert_eq!((b.app.buffers[b.app.active].path.file_name().unwrap().to_str(), b.caret()), (Some("motor.h"), (1, 4)));
    b.control('l');
    b.answer("nowhere to be found");
    assert!(b.screen().contains("is in no file"));
}

#[test]
fn replacing_everywhere_saves_nothing_and_is_undone_file_by_file() {
    let mut b = Bench::with_sketch("int pin = 2;\nint other = pin;\n");
    let header = b.app.project.root.join("src/a.h");
    std::fs::write(&header, "extern int pin;\n").unwrap();
    b.command("replace in all");
    b.answer("pin");
    let screen = b.screen();
    assert!(screen.contains("Replace 3 of \"pin\" with:"), "{screen}");
    b.answer("led");
    assert_eq!(b.active_text(), "int led = 2;\nint other = led;\n");
    assert_eq!(std::fs::read_to_string(&header).unwrap(), "extern int pin;\n");
    assert_eq!(b.app.buffers.iter().filter(|b| b.dirty).count(), 2);
    b.control('z');
    assert_eq!(b.active_text(), "int pin = 2;\nint other = pin;\n");
    b.command("save all");
    assert_eq!(std::fs::read_to_string(&header).unwrap(), "extern int led;\n");
    // Escape at the second question changes nothing.
    b.command("replace in all");
    b.answer("led");
    b.key(KeySymbol::Escape);
    assert_eq!(b.app.buffers.iter().filter(|b| b.dirty).count(), 0);
}

#[test]
fn the_board_is_changed_from_inside() {
    let mut b = Bench::new();
    b.type_text("x");
    b.command("project's board");
    b.answer("esp32-s3");
    assert!(b.screen().contains("before changing the board"));
    b.control('z');
    b.command("project's board");
    b.answer("esp32-s3");
    assert_ne!(b.app.project.board.id, "esp32-devkit-v1");
    let chosen = b.app.project.board.id;
    let ini = std::fs::read_to_string(b.app.project.root.join("platformio.ini")).unwrap();
    assert!(ini.contains("s3"), "{ini}");
    assert_eq!(solder_core::project::Project::open(&b.app.project.root).unwrap().board.id, chosen);
    b.key(KeySymbol::Function(2));
    b.screen();
    assert!(!b.app.circuit_dirty());
}

#[test]
fn a_new_project_is_made_beside_the_old_one_and_opened() {
    let mut b = Bench::new();
    let old = b.app.project.root.clone();
    b.control('k');
    b.command("new project");
    b.answer("servo");
    b.answer("esp32-c3");
    b.answer("arm");
    assert_eq!(b.app.project.root, old.parent().unwrap().join("arm"));
    assert!(b.app.project.root.join("src/main.cpp").is_file());
    assert_ne!(b.active_text(), "", "the new text, and not that of the old editor");
    assert!(b.active_text().contains("ervo"));
    assert!(!b.screen().contains('●') && b.app.marks.breakpoints.is_empty());
    // The same name again is refused, and the question stays.
    b.command("new project");
    b.answer("blink");
    b.answer("esp32-c3");
    b.answer("robot");
    assert!(b.app.prompt.is_some());
    b.key(KeySymbol::Escape);
    b.command("open another");
    b.answer("robot");
    assert_eq!(b.app.project.root, old);
    // Changes are not lost by going elsewhere.
    b.type_text("x");
    b.command("open another");
    b.answer("arm");
    assert_eq!(b.app.project.root, old);
    assert!(b.screen().contains("Not saved"));
}

#[test]
fn port_and_speed_are_chosen_from_lists() {
    let mut b = Bench::new();
    b.command("choose the port");
    b.answer("simulated board");
    assert_eq!(b.app.port.as_deref(), Some(solder_core::serial::SIMULATED_BOARD));
    b.key(KeySymbol::Function(8));
    assert!(b.screen().contains("needs a real board"));
    b.command("baud");
    b.answer("9600");
    assert_eq!(b.app.baud, 9600);
}

#[test]
fn a_name_is_explained_in_the_status_line_and_in_full() {
    let mut b = Bench::new();
    let said = "### function `pinMode`\n\n---\n```cpp\nvoid pinMode(uint8_t pin, uint8_t mode)\n```";
    b.settle();
    b.app.answer_hover(said, false, &b.session);
    b.settle();
    assert!(b.screen().contains("void pinMode(uint8_t pin, uint8_t mode)"));
    b.key(KeySymbol::Down);
    assert!(!b.screen().contains("void pinMode(uint8_t pin, uint8_t mode)"), "it was about another place");
    b.app.answer_hover(said, true, &b.session);
    b.settle();
    assert!(b.app.popup.open && b.screen().contains("function pinMode"), "{}", b.screen());
}

#[test]
fn the_parameters_of_a_call_are_in_the_status_line_while_it_is_typed() {
    let mut b = Bench::new();
    let typed = |b: &mut Bench, text: &str| {
        b.type_text(text);
        // The cursor rests for a moment.
        let end = Instant::now() + Duration::from_secs(30);
        b.settle();
        while b.app.language.parameters(b.app.caret(&b.session).line, b.app.caret(&b.session).column).is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
            b.settle();
        }
        let at = b.app.caret(&b.session);
        b.app.language.parameters(at.line, at.column).cloned().unwrap_or_default()
    };
    assert_eq!(typed(&mut b, "pinMode("), ["void pinMode(", "uint8_t pin", ", uint8_t mode)"]);
    assert!(b.screen().contains("void pinMode(uint8_t pin, uint8_t mode)"), "{}", b.screen());
    assert_eq!(typed(&mut b, "2, ")[1], "uint8_t mode");
    // One that only the file itself declares, without a server.
    assert_eq!(typed(&mut b, "3);\nvoid turn(int wheel, float by) {}\nvoid x() { turn(1, ")[1], "float by");
    b.key(KeySymbol::Left);
    b.settle();
    assert!(!b.screen().contains("float by)  "));
}

#[test]
fn a_colour_display_is_drawn_with_half_blocks_or_dots() {
    let mut b = Bench::sized(Template::Blink, 80, 24);
    let tft = b.app.circuit.as_mut().unwrap().add(Kind::Tft, 4, -3);
    b.alt('d');
    assert!(b.app.view == View::Screens && b.screen().contains("F5 starts the simulation"));
    // The upper half is white.
    let picture = Picture { width: 128, pixels: (0..128 * 160).map(|i| if i < 128 * 80 { 0xffff } else { 0 }).collect(), brightness: 1. };
    let mut frame = Frame::default();
    frame.pictures.insert(tft, Arc::new(picture));
    b.app.frame = Some(frame);
    b.app.pins = [(2, Pin { high: true, volts: Some(3.3), ..Pin::default() })].into();
    b.app.show(&mut b.session).unwrap();
    let screen = b.screen();
    assert!(screen.contains("▀▀▀▀") && screen.contains("Colour display") && screen.contains("GPIO2"), "{screen}");
    b.keys("b");
    let screen = b.screen();
    assert!(!screen.contains("▀") && screen.contains("⣿⣿⣿"), "{screen}");
    b.key(KeySymbol::Function(2));
    assert_eq!(b.app.view, View::Code);
}

#[test]
fn pasted_text_and_wide_characters_arrive_whole() {
    let mut b = Bench::sized(Template::Blink, 80, 24);
    b.input(InteractionInput::Paste { text: "// 電圧 é 🤖\r\nint a;\n".into() });
    assert!(b.active_text().starts_with("// 電圧 é 🤖\nint a;\n// The LED"), "{}", b.active_text());
    assert_eq!(b.caret(), (2, 0));
    // The breakpoint column and the frame stay where they are beside wide characters.
    let screen = b.screen();
    assert!(screen.contains("1 │ // 電圧 é 🤖"), "{screen}");
    b.control('s');
    assert!(!b.app.buffers[0].dirty);
}

#[test]
fn every_view_and_panel_survives_any_size() {
    for (columns, rows) in [(40, 10), (12, 5), (1, 1), (200, 60), (80, 24)] {
        let mut b = Bench::sized(Template::Blink, columns, rows);
        for key in [2, 6, 6, 6, 6, 6, 6, 6, 6, 6, 2] {
            b.key(KeySymbol::Function(key));
        }
        b.alt('d');
        b.alt('d');
        b.control('p');
        b.key(KeySymbol::Escape);
        b.app.act(actions::UNDO_ASK, &mut b.session).unwrap();
        b.settle();
        assert!(columns < 80 || b.screen().contains("The LED on the board"), "{}", b.screen());
    }
}
