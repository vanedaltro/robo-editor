use super::check::{About, Severity, check, is_sound};
use super::draw::{Item, area, arrows, bend_to, hit};
use super::edit::Editor;
use super::examples::{EXAMPLES, start};
use super::write::{Clock, file_name, write};
use super::*;

/// The machine of the page about the format.
fn door() -> Machine {
    let page = FORMAT.replace("\r\n", "\n");
    let text = page.split("```toml\n").nth(1).unwrap().split("```").next().unwrap();
    Machine::from_text(text).unwrap()
}

#[test]
fn the_file_keeps_everything_and_the_page_is_right() {
    let m = door();
    assert_eq!((m.states.len(), m.transitions.len(), m.transitions[2].from.as_str()), (3, 3, ANY));
    assert!(m.states.iter().all(|s| s.at.is_some()) && m.any_at.is_some(), "each has a place");
    assert_eq!(Machine::from_text(&m.to_text()).unwrap(), m);
    for e in EXAMPLES {
        let m = Machine::from_text(e.text).unwrap();
        assert_eq!(Machine::from_text(&m.to_text()).unwrap(), m, "{}", e.slug);
        assert!(check(&m).iter().all(|f| f.severity == Severity::Hint), "{}: {:?}", e.slug, check(&m));
    }
    assert!(Machine::from_text("solder_machine = 2\nname = \"A\"").unwrap_err().contains("newer"));
    let e = Machine::from_text("solder_machine = 1\nname = \"A\"\n[[state]]\nnam = \"B\"").unwrap_err();
    assert!(e.contains("Line") && e.contains("nam"), "{e}");
}

#[test]
fn places_are_found_and_do_not_overlap() {
    let mut m = Machine::new("Long");
    m.start = "S0".into();
    m.states = (0..12).map(|i| State { name: format!("S{i}"), ..State::default() }).collect();
    m.transitions = (1..11).map(|i| Transition { from: format!("S{}", (i - 1) / 2), to: format!("S{i}"), ..Transition::default() }).collect();
    m.arrange(true);
    for (i, a) in m.states.iter().enumerate() {
        for b in &m.states[i + 1..] {
            let (a, b) = (area(a), area(b));
            assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y, "{a:?} {b:?}");
        }
    }
}

#[test]
fn names_for_files_and_constants() {
    for (from, to) in [("Door", "door"), ("TrafficLight", "traffic_light"), ("HTTPServer2", "http_server2"), ("a b-c", "a_b_c"), ("Open_Door", "open_door"), ("", "")] {
        assert_eq!(snake(from), to);
    }
    assert_eq!([tidy_name("get ready"), tidy_name("2nd try"), tidy_name("été")], ["GetReady", "S2ndTry", "T"]);
}

#[test]
fn mistakes_are_found() {
    let says = |change: fn(&mut Machine), severity: Severity, text: &str| {
        let mut m = door();
        change(&mut m);
        let found = check(&m);
        assert!(found.iter().any(|f| f.severity == severity && f.message.contains(text)), "{text}: {found:#?}");
        assert_eq!(is_sound(&found), severity != Severity::Error);
    };
    use Severity::*;
    assert!(is_sound(&check(&door())));
    says(|m| m.states[1].name = "HIGH".into(), Error, "Arduino");
    says(|m| m.states[1].name = "new".into(), Error, "word of the language");
    says(|m| m.states[2].name = "Closed".into(), Error, "Two states");
    says(|m| m.name = "Tür".into(), Error, "cannot be a name");
    says(|m| m.name = "Serial".into(), Error, "already the name");
    says(|m| m.start = "Nowhere".into(), Error, "does not exist");
    says(|m| m.transitions[0].event = "Knock".into(), Error, "no event Knock");
    says(|m| m.transitions[0].to = "Gone".into(), Error, "no state Gone");
    says(|m| m.transitions[0].when = "a == b)".into(), Error, "without its (");
    says(|m| m.states[0].enter = "if (a) {".into(), Error, "not closed");
    says(|m| m.states[0].enter = "print(\"a);".into(), Error, "does not end");
    says(|m| m.transitions[0].when = "a; b".into(), Error, "one expression");
    says(|m| m.transitions[0].when = "locked = false".into(), Warning, "single =");
    says(|m| m.transitions.insert(0, Transition { from: "Closed".into(), to: "Open".into(), ..Default::default() }), Warning, "never happens");
    says(|m| m.states.push(State { name: "Alone".into(), ..Default::default() }), Warning, "Nothing leads to Alone");
    says(|m| m.events.push("Knock".into()), Hint, "Nothing happens on the event Knock");
    says(|m| {
        m.language = Language::C;
        m.states.push(State { name: "open".into(), ..Default::default() });
    }, Error, "same name in C");
    // Quotes, comments and brackets in texts are no reason to complain.
    for fine in ["print(\"(\");", "// it's {", "a = '\\'';", "/* ( */ b();", "x[f(1)] = {1, 2};"] {
        assert_eq!(super::check::unbalanced(fine), None, "{fine}");
    }
    let mut m = Machine::new("A");
    assert!(!is_sound(&check(&m)), "no state");
    m.states.push(State { name: "B".into(), ..Default::default() });
    assert_eq!(check(&m)[0].about, About::Machine);
}

#[test]
fn the_code_reads_like_written_by_hand() {
    let w = write(&door(), "door.fsm", Clock::Arduino, false);
    assert_eq!((w.header.0.as_str(), w.source.0.as_str()), ("door.h", "door.cpp"));
    let update = w.source.1.split("void Door::update() {\n").nth(1).unwrap().split("\n}\n").next().unwrap();
    assert_eq!(update, "  const uint32_t events = events_;
  events_ = 0;
  if (state_ != State::Closed && emergency()) {
    leave();
    Serial.println(\"!\");
    enter(State::Closed);
    return;
  }
  switch (state_) {
    case State::Closed: {
      if (has(events, Event::Button) && !locked()) {
        enter(State::Opening);
        return;
      }
      break;
    }
    case State::Opening: {
      if (elapsed() >= 3000) {
        leave();
        enter(State::Open);
        return;
      }
      blink();
      break;
    }
    default:
      break;
  }");
    // For the simulator the lines are the same ones.
    let watched = write(&door(), "door.fsm", Clock::Arduino, true).source.1;
    assert_eq!(watched.lines().count(), w.source.1.lines().count());
    assert!(watched.contains("solderMachine(\"Door\", (int)next);") && !w.source.1.contains("solder"));
    let mut m = door();
    m.language = Language::C;
    let c = write(&m, "door.fsm", Clock::EspIdf, false);
    assert!(c.header.1.contains("  DOOR_OPENING,\n") && c.header.1.contains("  DOOR_EVENT_BUTTON,\n"), "{}", c.header.1);
    assert!(c.source.1.contains("static int openings = 0;") && c.source.1.contains("esp_timer_get_time()") && !c.source.1.contains("Arduino.h"), "{}", c.source.1);
    let mut one = m.clone();
    (one.transitions[0].when, one.transitions[0].event) = ("a || b".into(), String::new());
    assert!(write(&one, "", Clock::Arduino, false).source.1.contains("if (a || b) {"));
    one.transitions[0].after = "10".into();
    assert!(write(&one, "", Clock::Arduino, false).source.1.contains("if (door_elapsed() >= 10 && (a || b)) {"));
}

#[test]
fn editing_goes_step_by_step_and_back() {
    let mut e = Editor::new(start());
    let a = e.add_state([300, 0], "State");
    let b = e.add_state([600, 0], "State");
    assert_eq!((a.as_str(), b.as_str()), ("State", "State2"));
    e.add_event("Go").unwrap();
    assert!(e.add_event("Go").is_err() && e.add_event("no good").is_err());
    let t = e.connect(&a, &b).unwrap();
    e.change("", |m| m.transitions[t].event = "Go".into());
    e.change("", |m| m.states[0].enter = "send(Event::Go); if (is(State::State)) x(State::State2);".into());
    e.rename_state("State", "Run").unwrap();
    e.rename_event("Go", "Now").unwrap();
    assert_eq!(e.machine().states[0].enter, "send(Event::Now); if (is(State::Run)) x(State::State2);");
    assert_eq!((e.machine().transitions[0].from.as_str(), e.machine().transitions[0].event.as_str()), ("Run", "Now"));
    assert!(e.rename_state("Run", "State2").is_err());
    // The letters of a word are one step, and so is a move.
    e.select(Some(Item::State("Run".into())), false);
    let before = e.machine().clone();
    for (n, text) in ["a", "a(", "a()"].iter().enumerate() {
        e.change("note", |m| m.states[1].note = text.to_string());
        e.move_selected([10, 0]);
        e.move_selected([10, n as i32]);
    }
    (0..6).for_each(|_| assert!(e.undo()));
    assert_eq!(*e.machine(), before);
    e.redo();
    e.undo();
    // The letters of a name are one step.
    let mut name = "Run";
    for next in ["J", "Ju", "Jump"] {
        e.rename_state(name, next).unwrap();
        name = next;
    }
    e.undo();
    assert_eq!((e.machine(), e.single()), (&before, Some(&Item::State("Run".into()))));
    // A state takes its transitions along.
    e.remove_selected();
    assert_eq!((e.machine().states.len(), e.machine().transitions.len()), (2, 0));
    e.undo();
    e.connect(ANY, "Run").unwrap();
    assert!(e.machine().any_at.is_some());
    e.connect("Run", "Waiting").unwrap();
    assert_eq!(e.rank(2), Some((2, 2)));
    assert!(e.reorder(2, true) && !e.reorder(0, true));
    assert_eq!((e.machine().transitions[0].to.as_str(), e.single()), ("Waiting", Some(&Item::Transition(0))));
    e.select(Some(Item::State("Waiting".into())), false);
    e.remove_selected();
    assert_eq!(e.machine().start, "Run", "there is always a first state");
    while e.undo() {}
    assert_eq!(*e.machine(), start());
}

#[test]
fn everything_can_be_pointed_at() {
    let mut m = door();
    assert_eq!(hit(&m, area(&m.states[1]).center(), 6.), Some(Item::State("Opening".into())));
    assert_eq!(hit(&m, draw::any_area(&m).unwrap().center(), 6.), Some(Item::Any));
    for ix in 0..3 {
        let a = arrows(&m)[ix].clone().unwrap();
        assert_eq!(hit(&m, a.label, 6.), Some(Item::Transition(ix)));
        let (first, last) = (a.points[0], *a.points.last().unwrap());
        assert!(draw::end_area(&m, &m.transitions[ix].from).unwrap().contains(first, 2.) && draw::end_area(&m, &m.transitions[ix].to).unwrap().contains(last, 3.));
        // Dragging the middle brings it there.
        let to = [a.label[0] + 5., a.label[1] + 70.];
        let old = m.transitions[ix].bend;
        m.transitions[ix].bend = bend_to(&m, ix, to).unwrap();
        let now = arrows(&m)[ix].clone().unwrap();
        let near = now.points.iter().map(|p| (p[0] - to[0]).hypot(p[1] - to[1])).fold(f32::MAX, f32::min);
        assert!(near < 40., "{near} {now:?}");
        m.transitions[ix].bend = old;
    }
    // There and back do not lie on each other, and a way to itself is visible.
    m.transitions = ["Closed Open", "Open Closed", "Open Open"].map(|t| t.split_once(' ').unwrap()).map(|(a, b)| Transition { from: a.into(), to: b.into(), ..Default::default() }).to_vec();
    let a: Vec<_> = arrows(&m).into_iter().flatten().collect();
    assert!((a[0].label[0] - a[1].label[0]).hypot(a[0].label[1] - a[1].label[1]) > 50.);
    assert!(!area(&m.states[2]).contains(a[2].label, 10.));
    let picture = draw::svg(&door());
    assert!(picture.contains(">Opening<") && picture.contains("Button [!locked()]") && picture.contains("after 3 s"));
}

#[test]
fn line_ends_of_windows_change_nothing() {
    use crate::project::{Template, create};
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, crate::board::by_id("esp32-devkit-v1").unwrap()).unwrap();
    let path = files::create(&p.root.join("src"), door(), Clock::Arduino).unwrap();
    for name in ["door.fsm", "door.h", "door.cpp"] {
        let file = path.with_file_name(name);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace('\n', "\r\n")).unwrap();
    }
    let read = Machine::from_text(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(read.to_text(), door().to_text());
    assert_eq!(files::watched(&p).len(), 1, "the simulator still follows it");
    files::update(&path, &read, Clock::Arduino).unwrap();
    assert!(std::fs::read_to_string(path.with_file_name("door.cpp")).unwrap().contains("\r\n"), "not written again");
}

#[test]
fn files_of_others_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = files::create(dir.path(), door(), Clock::Arduino).unwrap();
    assert!(path.ends_with("door.fsm") && dir.path().join("door.cpp").is_file());
    let mut m = Machine::from_text(&std::fs::read_to_string(&path).unwrap()).unwrap();
    // The other name and language take the place of the old ones.
    (m.name, m.language) = ("Gate".into(), Language::C);
    files::update(&path, &m, Clock::Arduino).unwrap();
    let mut there: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    there.sort();
    assert_eq!(there, ["door.fsm", "gate.c", "gate.h"]);
    std::fs::write(dir.path().join("lock.h"), "// mine\n").unwrap();
    m.name = "Lock".into();
    assert!(files::update(&path, &m, Clock::Arduino).unwrap_err().contains("not Solder's"));
    assert!(dir.path().join("gate.c").is_file() && !dir.path().join("lock.c").exists(), "all or nothing");
    // Another machine of the same name.
    m.name = "Gate".into();
    assert!(files::update(&dir.path().join("other.fsm"), &m, Clock::Arduino).unwrap_err().contains("another machine"));
    m.start = String::new();
    assert!(files::update(&path, &m, Clock::Arduino).is_err());
    assert!(files::create(dir.path(), door(), Clock::Arduino).unwrap().ends_with("door2.fsm"));
}

/// Compiles the code of all examples, in both languages, and runs one with a clock of its own.
#[test]
#[cfg(unix)]
fn the_code_compiles_and_does_what_the_page_says() {
    let Some(cpp) = crate::toolchain::find(&["c++", "g++", "clang++"], &[]) else { return };
    let cc = crate::toolchain::find(&["cc", "gcc", "clang"], &[]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("Arduino.h"), "#pragma once\n#include <stdio.h>\n#include <stdint.h>\n#include <stdbool.h>\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n\
        uint32_t millis(void);\nvoid digitalWrite(int, int);\nint digitalRead(int);\nvoid pinMode(int, int);\n#ifdef __cplusplus\n}\nstruct S { void println(const char *t) { puts(t); } }; extern S Serial;\n#endif\n#define LOW 0\n#define OUTPUT 1\n#define INPUT_PULLUP 2\n").unwrap();
    std::fs::write(at("motor.h"), "#pragma once\n#define motorUp() puts(\"up\")\n#define motorStop() puts(\"stop\")\n#define blink() puts(\"blink\")\n\
        #ifdef __cplusplus\nextern \"C\"\n#endif\nint flag(int);\n#define locked() flag(0)\n#define emergency() flag(1)\n").unwrap();
    let run = |program: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new(program).args(args).current_dir(dir.path()).output().unwrap();
        assert!(out.status.success(), "{args:?}\n{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let strict = ["-Wall", "-Wextra", "-Werror", "-Wno-unused-parameter", "-Wno-unused-function", "-I."];
    let mut said = Vec::new();
    for language in [Language::Cpp, Language::C] {
        let mut m = door();
        (m.language, m.transitions[2].action) = (language, "puts(\"!\");".into());
        let w = write(&m, "door.fsm", Clock::Arduino, false);
        w.files().iter().for_each(|(name, text)| std::fs::write(at(name), text).unwrap());
        let c = language == Language::C;
        let main = if c {
            "#include \"door.h\"\n#define B door_begin()\n#define U door_update()\n#define SEND door_send(DOOR_EVENT_BUTTON)\n#define NAME door_state_name(door_state())\n"
        } else {
            "#include \"door.h\"\nDoor door;\n#define B door.begin()\n#define U door.update()\n#define SEND door.send(Door::Event::Button)\n#define NAME Door::name(door.state())\n"
        };
        std::fs::write(at(if c { "main.c" } else { "main.cpp" }), format!("#include <Arduino.h>\n{main}\
            static uint32_t now = 4294966000u;\nstatic int flags[2];\n{}uint32_t millis(void) {{ return now; }}\n{}int flag(int i) {{ return flags[i]; }}\n{}void pinMode(int pin, int mode) {{ puts(\"begin\"); }}\n\
            int main(void) {{\n  B; U; puts(NAME);\n  flags[0] = 1; SEND; U; puts(NAME);\n  flags[0] = 0; U; puts(NAME);\n  SEND; U; puts(NAME);\n\
            now += 2999; U; puts(NAME);\n  now += 1; U; puts(NAME);\n  SEND; U; puts(NAME);\n  flags[1] = 1; U; puts(NAME); U; puts(NAME);\n  return 0;\n}}\n",
            if c { "" } else { "extern \"C\" " }, if c { "" } else { "extern \"C\" " }, if c { "" } else { "extern \"C\" " })).unwrap();
        let (compiler, files, std) = if c { (&cc, ["door.c", "main.c"], "-std=c11") } else { (&cpp, ["door.cpp", "main.cpp"], "-std=c++11") };
        run(compiler, &[&strict[..], &[std, files[0], files[1], "-o", "door"]].concat());
        said.push(run(&at("door"), &[]));
    }
    // It begins closed. A locked door ignores the button and forgets it; after three seconds
    // it is open, across the overflow of the clock; the emergency closes it once.
    assert_eq!(said[0], "begin\nstop\nClosed\nClosed\nClosed\nup\nOpening\nblink\nOpening\nstop\nOpen\nOpen\n!\nstop\nClosed\nClosed\n");
    assert_eq!(said[0], said[1], "C does the same as C++");
    for e in EXAMPLES {
        let mut m = Machine::from_text(e.text).unwrap();
        if m.language == Language::SystemVerilog {
            continue;
        }
        for language in [Language::Cpp, Language::C] {
            m.language = language;
            let c = language == Language::C;
            if c {
                m.states.iter_mut().for_each(|s| s.enter = s.enter.replace("Serial.println", "puts"));
                m.transitions.iter_mut().for_each(|t| t.action = t.action.replace("Serial.println", "puts"));
            }
            let w = write(&m, "x.fsm", Clock::Arduino, false);
            w.files().iter().for_each(|(name, text)| std::fs::write(at(name), text).unwrap());
            run(if c { &cc } else { &cpp }, &[&strict[..], &[if c { "-std=c11" } else { "-std=c++11" }, "-c", &w.source.0, "-o", "x.o"]].concat());
        }
    }
}

mod chips {
    use super::*;
    use crate::machine::verilog;

    fn example(slug: &str) -> Machine {
        EXAMPLES.iter().find(|e| e.slug == slug).unwrap().build()
    }

    #[test]
    fn examples_read_like_a_textbook() {
        let m = example("encoder-chip");
        assert_eq!(m.line(&m.transitions[1]), "[!a && b] / step = 1");
        for slug in ["traffic-chip", "encoder-chip"] {
            let m = example(slug);
            let w = write(&m, "x.fsm", Clock::Arduino, false);
            assert_eq!(w.files().len(), 1, "{slug}");
            assert_eq!(verilog::trouble(&m), None);
            // The same module in a schematic.
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("parts")).unwrap();
            std::fs::write(dir.path().join("parts").join(&w.source.0), &w.source.1).unwrap();
            let mut e = crate::schematic::editor::Editor::new(Default::default());
            assert_eq!(e.add_file(dir.path(), &format!("parts/{}", w.source.0)).unwrap(), [format!("va:{}", file_name(&m))]);
        }
    }

    #[test]
    fn mistakes_of_circuits_are_found() {
        let said = |change: &dyn Fn(&mut Machine)| {
            let mut m = example("traffic-chip");
            change(&mut m);
            let all: Vec<String> = check(&m).into_iter().filter(|f| f.severity != Severity::Hint).map(|f| f.message).collect();
            println!("{all:?}");
            all.first().cloned().unwrap_or_default()
        };
        assert_eq!(said(&|_| {}), "");
        assert!(said(&|m| m.states[0].during = "red <= 1;".into()).contains("write red = and not <="));
        assert!(said(&|m| m.states[0].enter = "red <= 1;".into()).contains("red is an output"));
        assert!(said(&|m| m.states[0].during = "if (request) begin blue = 1; end".into()).contains("blue is no output"));
        assert!(said(&|m| (m.variables, m.states[0].enter) = ("logic n = 0;".into(), "n = !n;".into())).contains("write n <="));
        assert!(said(&|m| m.transitions[0].action = "red = 0;".into()).contains("choose Mealy"));
        assert!(said(&|m| m.inputs.push("always".into())).contains("word of SystemVerilog"));
        assert!(said(&|m| m.inputs.push("Red".into())).contains("same name"));
        assert!(said(&|m| m.inputs.push("level[7:1]".into())).contains("level[7:0]"));
        assert!(said(&|m| m.events.push("Clk".into())).contains("already means something"));
        assert!(said(&|m| m.states.push(State { name: "red".into(), ..Default::default() })).contains("large letter"));
        assert!(said(&|m| m.clock = 0).contains("clock"));
        assert!(said(&|m| m.outputs.clear()).contains("no output"));
        // What only the simulator knows, with the line where it is.
        assert!(said(&|m| m.transitions[0].when = "speed > 3".into()).contains("speed"));
        // Quotes of numbers and comparisons are fine.
        assert_eq!(said(&|m| (m.states[0].during, m.inputs) = ("red = level == 8'd5 || level <= 8'd2; // all = 1".into(), vec!["level[7:0]".into()])), "");
    }

    #[test]
    fn a_module_goes_to_the_parts_and_leads_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = crate::project::create(dir.path(), "chip", crate::project::Template::Blink, crate::board::by_id("esp32-devkit-v1").unwrap()).unwrap();
        let path = files::create(&files::folder(&p), example("traffic-chip"), Clock::Arduino).unwrap();
        let made = p.root.join("parts/traffic_chip.sv");
        let text = std::fs::read_to_string(&made).unwrap();
        assert!(text.starts_with("// Made by Solder from ../src/traffic_chip.fsm. "), "{text}");
        assert_eq!(files::source_of(&made, &text).map(|f| std::fs::canonicalize(f).unwrap()), Some(std::fs::canonicalize(&path).unwrap()));
        assert_eq!(files::update(&path, &Machine::from_text(&std::fs::read_to_string(&path).unwrap()).unwrap(), Clock::Arduino).unwrap().len(), 1);
        assert!(crate::own::Shelf::of(&p.root).parts().iter().any(|o| o.id == "traffic_chip.sv" && o.problem.is_none()));
        // Another one of this name gets a number, and another language takes the module away.
        assert!(files::create(&files::folder(&p), example("traffic-chip"), Clock::Arduino).unwrap().ends_with("traffic_chip2.fsm"));
        let mut m = Machine::from_text(&std::fs::read_to_string(&path).unwrap()).unwrap();
        m.language = Language::Cpp;
        files::update(&path, &m, Clock::Arduino).unwrap();
        assert!(!made.exists() && path.with_file_name("traffic_chip.cpp").is_file());
        m.language = Language::SystemVerilog;
        files::update(&path, &m, Clock::Arduino).unwrap();
        assert!(made.is_file() && !path.with_file_name("traffic_chip.h").exists());
        assert_eq!(files::made_from(&path).len(), 1);
        // A hand-made part of this name stays.
        std::fs::write(&made, "// mine\n").unwrap();
        assert!(files::update(&path, &m, Clock::Arduino).unwrap_err().contains("not Solder's"));
    }
}
