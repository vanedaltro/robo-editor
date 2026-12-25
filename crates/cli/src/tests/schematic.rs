use super::*;
use solder_core::schematic::{Schematic, pt};

impl Bench {
    /// A project with one of the examples open.
    fn schematic(slug: &'static str, columns: u16, rows: u16) -> Self {
        let mut b = Self::sized(Template::Blink, columns, rows);
        let name = format!("{slug}.schem");
        assert!(b.app.create_schematic(&name, solder_core::schematic::examples::by_slug(slug).map(|e| e.slug), &mut b.session).unwrap());
        b.settle();
        assert!(b.app.view == View::Schematic, "{:?}", b.app.status);
        b
    }

    fn doc(&mut self) -> &mut crate::schematic::Doc {
        self.app.desk.doc().unwrap()
    }

    fn on_disk(&self, name: &str) -> Schematic {
        Schematic::load(&self.app.project.root.join(name)).unwrap()
    }

    /// Writes the screen as text and as a picture's source, to be looked at.
    fn shoot(&mut self, name: &str) {
        let Ok(dir) = std::env::var("SOLDER_SHOTS") else { return };
        self.app.paint_marks(&mut self.session).unwrap();
        let frame = self.session.draw().unwrap();
        std::fs::write(format!("{dir}/{name}.txt"), frame.snapshot_text()).unwrap();
        std::fs::write(format!("{dir}/{name}.svg"), frame.snapshot_svg()).unwrap();
    }
}

#[test]
fn every_example_is_drawn_with_its_names() {
    for e in solder_core::schematic::examples::EXAMPLES {
        for (columns, rows) in [(80, 24), (120, 40), (200, 50)] {
            let mut b = Bench::schematic(e.slug, columns, rows);
            b.shoot(&format!("{}-{columns}", e.slug));
            let screen = b.screen();
            // The tallest ones need more than 24 rows.
            for p in b.doc().ed.sheet().parts.clone().iter().filter(|_| rows > 24) {
                assert!(screen.contains(&p.name), "{} is not on the screen of {columns}x{rows}:\n{screen}", p.name);
            }
        }
    }
}

#[test]
fn a_filter_is_drawn_with_the_keyboard_and_saved() {
    let mut b = Bench::new();
    assert!(b.app.create_schematic("filter", None, &mut b.session).unwrap());
    b.settle();
    assert!(b.screen().contains("This sheet is empty"));
    for (text, right) in [("V sin 5 1k", 6), ("10k", 6), ("100n", 0)] {
        b.keys("a");
        b.type_text(text);
        b.key(KeySymbol::Enter);
        b.key(KeySymbol::Enter);
        b.key(KeySymbol::Escape);
        for _ in 0..right {
            b.keys("l");
        }
    }
    let names: Vec<(String, String)> = b.doc().ed.sheet().parts.iter().map(|p| (p.name.clone(), p.value.clone())).collect();
    assert_eq!(names, [("V1".into(), "5".into()), ("R1".into(), "10k".into()), ("C1".into(), "100n".into())]);
    assert_eq!(b.doc().ed.sheet().parts.iter().map(|p| p.at.x).collect::<Vec<_>>(), [0, 6, 12]);

    // A wire from pin to pin: Tab jumps while the wire follows.
    b.keys("k0");
    b.doc().go(pt(0, -2));
    let start = b.doc().cursor;
    b.keys("w");
    b.key(KeySymbol::Tab);
    assert_ne!(b.doc().cursor, start, "Tab goes to the next pin and stays in the drawing");
    b.doc().go(pt(6, -2));
    b.shoot("wiring");
    b.key(KeySymbol::Enter);
    assert!(!b.doc().ed.sheet().wires.is_empty(), "{:?}", b.app.status);
    b.keys("u");
    assert!(b.doc().ed.sheet().wires.is_empty());
    b.keys("U");
    assert!(!b.doc().ed.sheet().wires.is_empty());

    // Moving takes the wires along.
    let before = b.doc().ed.netlist().text.clone();
    b.doc().go(pt(6, 0));
    b.keys("mjj");
    b.key(KeySymbol::Enter);
    assert_eq!(b.doc().ed.sheet().parts[1].at, pt(6, 2));
    assert_eq!(b.doc().ed.netlist().text, before, "moving changes no connection");
    b.keys("mjj");
    b.key(KeySymbol::Escape);
    assert_eq!(b.doc().ed.sheet().parts[1].at, pt(6, 2), "Esc puts it back");

    b.control('s');
    assert_eq!(b.on_disk("filter.schem"), **b.doc().ed.schematic());
    assert!(!b.doc().dirty());
}

#[test]
fn values_are_changed_in_the_form_as_one_step() {
    let mut b = Bench::schematic("amplifier", 120, 40);
    b.go("R1");
    b.key(KeySymbol::Enter);
    let screen = b.screen();
    assert!(screen.contains("R1 Resistor"), "{screen}");
    for _ in 0..3 {
        b.key(KeySymbol::Backspace);
    }
    b.keys("82k");
    b.shoot("form");
    b.key(KeySymbol::Up);
    b.key(KeySymbol::Backspace);
    b.keys("9");
    b.key(KeySymbol::Enter);
    let part = |b: &mut Bench, n: &str| b.doc().ed.sheet().parts.iter().find(|p| p.name == n).map(|p| p.value.clone());
    assert_eq!(part(&mut b, "R9").as_deref(), Some("82k"));
    b.keys("u");
    assert_eq!(part(&mut b, "R1").as_deref(), Some("68k"));

    // A name can be there only once.
    b.key(KeySymbol::Enter);
    b.key(KeySymbol::Up);
    b.key(KeySymbol::Backspace);
    b.keys("2");
    b.key(KeySymbol::Enter);
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("R2 already")));
    b.key(KeySymbol::Escape);
    assert_eq!(part(&mut b, "R1").as_deref(), Some("68k"));
}

#[test]
fn copies_turns_and_mistakes() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    let count = b.doc().ed.sheet().parts.len();
    b.go("C1");
    b.keys("r");
    let turn = b.doc().ed.sheet().parts.iter().find(|p| p.name == "C1").unwrap().turn;
    b.keys("u");
    assert_ne!(b.doc().ed.sheet().parts.iter().find(|p| p.name == "C1").unwrap().turn, turn);
    b.keys("yLLp");
    b.key(KeySymbol::Enter);
    assert_eq!(b.doc().ed.sheet().parts.len(), count + 1);
    assert!(b.doc().ed.sheet().parts.iter().any(|p| p.name == "C2"));
    // The copy hangs in the air, which is a mistake with a place.
    b.go("R1");
    b.keys("f");
    let said = b.app.status.clone().unwrap().0;
    assert!(b.doc().ed.findings().iter().any(|f| f.message == said), "{said}");
    assert!(b.screen().contains('!'), "marked in the drawing");
    b.keys("F");
    assert!(b.screen().contains("Mistakes"));
    b.key(KeySymbol::Escape);
    b.go("C2");
    b.keys("d");
    assert_eq!(b.doc().ed.sheet().parts.len(), count);
    // The clipboard takes lines of SPICE too.
    b.type_text("R7 out 0 47k\n");
    b.key(KeySymbol::Enter);
    assert!(b.doc().ed.sheet().parts.iter().any(|p| p.value == "47k"));
}

#[test]
fn the_mouse_chooses_moves_and_wires() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    // The code would have the same names.
    b.keys("t");
    let at = |b: &mut Bench, name: &str| {
        let screen = b.screen();
        screen.lines().enumerate().find_map(|(row, l)| Some((l[..l.find(name)?].chars().count() as u16 - 1, row as u16 - 2))).unwrap()
    };
    let r = b.doc().ed.sheet().parts.iter().find(|p| p.name == "R1").unwrap().clone();
    let name = at(&mut b, "R1");
    b.click("R1");
    assert_eq!(b.doc().ed.selection.iter().copied().collect::<Vec<_>>(), [r.id]);
    // Or this would be the second click of two.
    b.app.desk.clicked = None;
    b.drag(name, (name.0, name.1 - 4));
    let moved = b.doc().ed.sheet().part(r.id).unwrap().at;
    assert_eq!((moved.x, moved.y < r.at.y), (r.at.x, true), "{moved:?}");
    b.keys("u");
    assert_eq!(b.doc().ed.sheet().part(r.id).unwrap().at, r.at);
}

#[test]
fn a_sheet_goes_into_a_sheet_and_back() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    assert!(b.app.add_sheet("filter"));
    b.doc().go(pt(0, 14));
    b.settle();
    b.key(KeySymbol::Enter);
    b.key(KeySymbol::Escape);
    b.keys("i");
    assert_eq!(b.doc().ed.sheet_index(), 1, "{:?}", b.app.status);
    assert!(b.screen().contains("▸ filter"));
    b.keys("o");
    assert_eq!((b.doc().ed.sheet_index(), b.doc().cursor), (0, pt(0, 14)));
}

#[test]
fn unsaved_schematics_are_not_lost() {
    let mut b = Bench::schematic("rc-low-pass", 80, 24);
    b.go("R1");
    b.keys("d");
    b.control('w');
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("not saved")));
    assert_eq!(b.app.desk.docs.len(), 1);
    // Another program writes the file: the next save asks first.
    let path = b.doc().path.clone();
    std::fs::write(&path, solder_core::schematic::Schematic::default().to_text()).unwrap();
    b.control('s');
    assert!(b.doc().dirty(), "{:?}", b.app.status);
    b.control('s');
    assert!(!b.doc().dirty());
    // Without changes of our own, the other version is taken over.
    std::fs::write(&path, solder_core::schematic::Schematic::default().to_text()).unwrap();
    assert!(b.app.sync_schematics());
    assert!(b.doc().ed.sheet().is_empty());
    b.control('w');
    assert!(b.app.view == View::Code && b.app.desk.docs.is_empty());
}

#[test]
fn plain_characters_are_enough() {
    let mut b = Bench::schematic("amplifier", 80, 24);
    b.keys("b");
    b.shoot("plain");
    let screen = b.screen();
    let drawing: String = screen.lines().skip(4).take(18).map(|l| l.trim_matches(['|', '│'])).collect();
    assert!(drawing.is_ascii(), "{drawing}");
    assert!(b.screen().contains("2N3904"));
}

#[test]
fn the_code_and_the_drawing_follow_each_other() {
    let mut b = Bench::schematic("amplifier", 120, 40);
    b.go("R1");
    b.shoot("beside");
    let line = |b: &mut Bench, start: &str| b.doc().ed.netlist().text.lines().position(|l| l.starts_with(start)).unwrap();
    // Moving in the code marks the part in the drawing.
    b.key(KeySymbol::Function(6));
    let at = line(&mut b, "R3 ");
    b.app.go_in_code(at, 0);
    let r3 = b.doc().ed.sheet().parts.iter().find(|p| p.name == "R3").unwrap().id;
    assert_eq!(b.doc().ed.selection.iter().copied().collect::<Vec<_>>(), [r3]);
    // Tab goes to the value, and typing changes the part after a pause.
    b.key(KeySymbol::Tab);
    b.key(KeySymbol::End);
    for _ in 0..4 {
        b.key(KeySymbol::Backspace);
    }
    b.keys("5.6k");
    assert_eq!(b.doc().ed.sheet().part(r3).unwrap().value, "4.7k");
    b.wait(5, |app| !app.desk.docs[0].code.waits());
    assert_eq!(b.doc().ed.sheet().part(r3).unwrap().value, "5.6k");
    b.control('z');
    assert_eq!(b.doc().ed.sheet().part(r3).unwrap().value, "4.7k");

    // Another net is a matter for the drawing: the line is marked and says so.
    b.key(KeySymbol::Home);
    b.key(KeySymbol::Right);
    b.key(KeySymbol::Right);
    b.key(KeySymbol::Right);
    b.keys("X");
    b.key(KeySymbol::Down);
    b.shoot("refused");
    assert!(b.doc().code.waits());
    assert!(b.screen().contains("not to XVCC"), "{}", b.screen());
    b.control('s');
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.starts_with("Not saved")));
    b.key(KeySymbol::Escape);
    assert!(!b.doc().code.waits());
    b.key(KeySymbol::Escape);

    // An edit of the drawing shows at once.
    b.go("R1");
    b.key(KeySymbol::Enter);
    b.keys("1");
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("68.1k"), "{}", b.screen());
}

#[test]
fn a_small_terminal_shows_one_pane_at_a_time() {
    let mut b = Bench::schematic("amplifier", 80, 24);
    assert!(!b.screen().contains(" SPICE ╌") && !b.screen().contains(".model"));
    b.keys("t");
    let screen = b.screen();
    assert!(screen.contains("R1 ") && screen.contains("SPICE"), "{screen}");
    b.key(KeySymbol::Escape);
    assert!(b.screen().contains("amplifier.schem"));
    // Nothing breaks where there is no room at all.
    for (columns, rows) in [(20, 6), (1, 1), (101, 5), (99, 24), (100, 24)] {
        let mut b = Bench::schematic("amplifier", columns, rows);
        for key in ["t", "+", "-", "a", "?"] {
            b.keys(key);
            b.screen();
            b.key(KeySymbol::Escape);
        }
    }
}
