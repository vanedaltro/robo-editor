use super::*;
use solder_core::schematic::{Schematic, pt};
use solder_core::spice;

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

/// Says what a real one would, without one.
struct Fake(std::sync::Mutex<Vec<spice::Job>>);

impl spice::Simulator for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn check(&self) -> Result<String, spice::Unavailable> {
        Ok("1".into())
    }
    fn run(&self, job: &spice::Job, progress: &(dyn Fn(spice::Progress) + Sync), stop: &spice::Stop) -> Result<spice::Results, spice::Failure> {
        self.0.lock().unwrap().push(job.clone());
        progress(spice::Progress { done: 0.4, what: ".tran".into() });
        if job.text.contains("nowhere") {
            return Err(spice::Failure::Unavailable(spice::Unavailable { what: "This needs fake".into(), install: "Install it with: brew install fake".into() }));
        }
        if job.text.contains("wait") {
            while !stop.asked() {
                std::thread::sleep(Duration::from_millis(2));
            }
            return Err(spice::Failure::Stopped);
        }
        let deck = spice::deck::prepare(&job.text, &job.folder, job.trust);
        let real = |name: &str, unit: &str, x: f64| spice::Vector { name: name.into(), unit: unit.into(), data: spice::Data::Real(vec![x]) };
        let vectors = vec![real("v(in)", "V", 0.), real("v(out)", "V", 2.5), real("@r1[i]", "A", 0.001)];
        let op = spice::Plot { kind: spice::PlotKind::Op, title: ".op".into(), step: Vec::new(), axis: None, vectors };
        Ok(spice::Results { plots: vec![op], problems: deck.problems, log: String::new() })
    }
}

fn simulate(b: &mut Bench) {
    if b.app.desk.simulator.name() != "fake" {
        // Whatever the owner of this computer chose.
        b.app.desk.simulator = Arc::new(spice::Ohmic);
    }
    b.key(KeySymbol::Function(5));
    b.wait(60, |app| app.desk.run.is_none());
}

#[test]
fn a_circuit_from_somebody_else_asks_before_it_starts_programs() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    let fake = Arc::new(Fake(Mutex::new(Vec::new())));
    b.app.desk.simulator = fake.clone();
    simulate(&mut b);
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.starts_with("Simulated")), "{:?}", b.app.status);
    assert!(b.screen().contains("2.5V"), "{}", b.screen());

    b.doc().ed.place_directive(".control\nshell touch /tmp/harm\n.endc", pt(0, 12));
    simulate(&mut b);
    b.settle();
    let screen = b.screen();
    assert!(screen.contains("start programs?") && screen.contains("| shell touch /tmp/harm"), "{screen}");
    b.shoot("question");
    // A key that was meant for something else is no answer.
    b.keys("y");
    assert_eq!(fake.0.lock().unwrap().len(), 2);
    b.keys("n");
    assert!(!b.screen().contains("start programs?"));
    assert!(fake.0.lock().unwrap().iter().all(|j| !j.trust.programs));

    simulate(&mut b);
    b.settle();
    std::thread::sleep(crate::assistant::PAUSE);
    b.keys("y");
    b.wait(60, |app| app.desk.run.is_none());
    let trust = |f: &Fake| f.0.lock().unwrap().last().unwrap().trust;
    assert!(trust(&fake).programs && !trust(&fake).files);
    // A value is harmless, another command is not.
    b.go("R1");
    let id = *b.doc().ed.selection.first().unwrap();
    b.doc().ed.set(id, "value", "47k");
    simulate(&mut b);
    assert!(trust(&fake).programs);
    b.doc().ed.place_directive(".control\nshell touch /tmp/other\n.endc", pt(0, 16));
    simulate(&mut b);
    assert!(!trust(&fake).programs, "what was not shown is not allowed");
    b.settle();
    assert!(b.screen().contains("/tmp/other"), "{}", b.screen());
    b.key(KeySymbol::Escape);
    // Nothing of it is in the file.
    b.control('s');
    let saved = std::fs::read_to_string(b.doc().path.clone()).unwrap();
    assert!(!saved.to_lowercase().contains("trust") && !saved.contains("allow"));
}

#[test]
fn a_simulation_can_be_stopped_and_a_missing_simulator_is_explained() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    b.app.desk.simulator = Arc::new(Fake(Mutex::new(Vec::new())));
    b.doc().ed.place_directive(".param wait=1", pt(0, 12));
    b.key(KeySymbol::Function(5));
    std::thread::sleep(Duration::from_millis(50));
    b.settle();
    assert!(b.screen().contains("Simulating 40%"), "{}", b.screen());
    b.key(KeySymbol::Function(5));
    b.wait(5, |app| app.desk.run.is_none());
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("stopped")));

    b.doc().ed.place_directive(".param nowhere=1", pt(0, 16));
    simulate(&mut b);
    b.shoot("missing");
    assert!(b.screen().contains("brew install fake"), "{}", b.screen());
    b.key(KeySymbol::Escape);
    b.keys("r");
    assert!(b.doc().dirty(), "everything else goes on");
}

#[test]
fn the_amplifier_is_simulated() {
    let mut b = Bench::schematic("amplifier", 120, 40);
    simulate(&mut b);
    b.settle();
    b.shoot("rest");
    b.keys("V");
    b.shoot("rest2");
    let screen = b.screen();
    assert!(screen.contains("12V"), "{screen}");
    // Values belong to the circuit that was simulated.
    b.go("R1");
    let r1 = *b.doc().ed.selection.first().unwrap();
    b.key(KeySymbol::Enter);
    b.keys("+{nope}");
    b.key(KeySymbol::Enter);
    b.settle();
    assert!(!b.screen().contains("12V"), "{}", b.screen());
    simulate(&mut b);
    b.settle();
    b.shoot("wrong");
    // The mistake is in the list, and leads to the part.
    b.keys("0");
    b.go("C3");
    b.keys("f");
    assert_eq!(b.doc().ed.selection.iter().copied().collect::<Vec<_>>(), [r1], "{:?}", b.app.status);
}

#[test]
fn curves_have_cursors_zoom_measurements_and_a_file() {
    let mut b = Bench::schematic("amplifier", 120, 40);
    simulate(&mut b);
    b.settle();
    let screen = b.screen();
    assert!(screen.contains("Curves over time") && screen.contains("v(collector)") && screen.contains("R5"), "{screen}");
    b.shoot("curves");
    b.key(KeySymbol::Function(6));
    b.key(KeySymbol::Function(6));
    assert_eq!(b.app.desk.pane, crate::schematic::Pane::Curves);
    // Two cursors and their distance.
    b.keys("l");
    b.keys("b");
    b.keys("LL");
    assert!(b.screen().contains("B-A -"), "{}", b.screen());
    b.keys("++");
    b.shoot("zoomed");
    let near = b.screen();
    b.keys("0");
    assert_ne!(near, b.screen());
    // Frequency: gain and phase in strips of their own.
    b.key(KeySymbol::Tab);
    let screen = b.screen();
    assert!(screen.contains("Curves over frequency") && screen.contains("db(v(out))") && screen.contains("ph(v(out))"), "{screen}");
    b.keys("m");
    let screen = b.screen();
    assert!(screen.contains("low-corner"), "{screen}");
    b.shoot("bode");
    b.keys("m");
    // The mouse sets both cursors, and the wheel zooms.
    let mut shift = Modifiers::NONE;
    shift.shift = true;
    let left = PointerKind::Down(PointerButton::Left);
    for (column, pointer, modifiers) in [(30, left, Modifiers::NONE), (50, left, shift)] {
        b.input(InteractionInput::Pointer { column, row: 32, pointer, modifiers });
    }
    let far = b.screen();
    assert!(far.contains("B-A "), "{far}");
    b.input(InteractionInput::Pointer { column: 40, row: 32, pointer: PointerKind::Wheel { x: 0, y: -1 }, modifiers: Modifiers::NONE });
    assert_ne!(far, b.screen());
    b.keys("0");
    b.keys("a");
    b.type_text("db(v(nothing))");
    b.key(KeySymbol::Enter);
    assert!(b.app.prompt.is_some(), "a wrong expression can be corrected");
    b.key(KeySymbol::Escape);
    b.keys("a");
    b.type_text("db(v(out)/v(in))");
    b.key(KeySymbol::Enter);
    assert!(b.screen().contains("db(v(out)/v(in))"), "{}", b.screen());
    b.keys("e");
    b.key(KeySymbol::Enter);
    let csv = std::fs::read_to_string(b.app.project.root.join("amplifier-ac.csv")).unwrap();
    assert!(csv.starts_with("frequency,") && csv.lines().next().unwrap().ends_with("db(v(out)/v(in))") && csv.lines().count() > 100, "{}", &csv[..200]);
    b.keys("?");
    assert!(b.screen().contains("Measurements, logarithmic axis"), "{}", b.screen());
    b.key(KeySymbol::Escape);
    // Off again, from the drawing.
    b.go("out");
    b.keys("C");
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("off the curves")), "{:?}", b.app.status);
    b.go("R3");
    b.keys("C");
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("r3") && s.0.contains("is on")), "{:?}", b.app.status);
    b.keys("c");
    assert!(!b.screen().contains("Curves over"));
}

#[test]
fn curves_fit_small_and_large_terminals() {
    for (columns, rows) in [(80, 24), (200, 50), (30, 8), (100, 34), (60, 60)] {
        let mut b = Bench::schematic("amplifier", columns, rows);
        simulate(&mut b);
        b.keys("c");
        for (i, key) in ["l", "m", "x", "+", "-", ",", ".", "d", "d", "d", "d", "d"].into_iter().enumerate() {
            b.keys(key);
            b.screen();
            if i == 1 {
                b.shoot(&format!("measured-{columns}"));
                b.key(KeySymbol::Tab);
                b.screen();
                b.key(KeySymbol::Tab);
            }
        }
        if columns == 200 {
            b.keys("c");
            b.keys("c");
        }
    }
    let mut b = Bench::schematic("buck-converter", 80, 24);
    simulate(&mut b);
    b.keys("c");
    b.shoot("buck-80");
    let mut b = Bench::schematic("amplifier", 200, 50);
    simulate(&mut b);
    b.key(KeySymbol::Function(6));
    b.key(KeySymbol::Function(6));
    b.keys("lbL");
    b.key(KeySymbol::Tab);
    b.keys("m");
    b.shoot("all-200");
}

#[test]
fn every_example_can_be_simulated_and_repeated_with_other_values() {
    for e in solder_core::schematic::examples::EXAMPLES {
        let mut b = Bench::schematic(e.slug, 120, 40);
        simulate(&mut b);
        assert!(b.app.status.as_ref().is_some_and(|s| s.0.starts_with("Simulated")), "{}: {:?}", e.slug, b.app.status);
        assert!(b.screen().contains("Curves over"), "{}", e.slug);
        b.shoot(&format!("run-{}", e.slug));
    }
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    b.doc().ed.place_directive(".step R1 1k 3k 1k", pt(0, 12));
    simulate(&mut b);
    b.keys("c");
    b.keys("c");
    b.key(KeySymbol::Tab);
    b.shoot("steps");
    assert!(b.app.desk.doc().unwrap().done.as_ref().unwrap().results.plots.len() >= 6, "{:?}", b.app.status);
}

#[test]
fn a_verilog_file_becomes_a_part() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    let folder = b.doc().folder().to_path_buf();
    std::fs::write(folder.join("half.v"), "module half(input clk, output reg q);\n initial q = 0;\n always @(posedge clk) q <= ~q;\nendmodule\n").unwrap();
    assert_eq!(solder_core::schematic::files_with_parts(&folder), ["half.v"]);
    b.app.add_part_file("half.v");
    b.key(KeySymbol::Enter);
    b.settle();
    assert!(b.doc().ed.sheet().parts.iter().any(|p| p.symbol == "va:half"), "{:?}", b.app.status);
    assert!(b.screen().contains("half"), "{}", b.screen());
    b.shoot("verilog-part");
    b.app.add_part_file("gone.v");
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("Cannot read gone.v")));
}

#[test]
fn a_new_block_is_written_and_placed() {
    use solder_core::syntax::Language;
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    let folder = b.doc().folder().to_path_buf();
    assert!(!b.app.add_block(Language::VerilogA, "amp(in[3:0]) -> out"));
    assert!(b.app.status.as_ref().is_some_and(|s| s.0.contains("Verilog-AMS")), "{:?}", b.app.status);
    assert!(b.app.add_block(Language::Verilog, "half(clk) -> q"));
    b.key(KeySymbol::Enter);
    b.settle();
    assert!(b.doc().ed.sheet().parts.iter().any(|p| p.symbol == "va:half"), "{:?}", b.app.status);
    assert!(std::fs::read_to_string(folder.join("half.v")).unwrap().contains("always @(posedge clk)"));
    b.keys("i");
    b.settle();
    assert!(b.screen().contains("posedge"), "{}", b.screen());
}

#[test]
fn a_new_block_is_a_chip_in_the_circuit() {
    use solder_core::syntax::Language;
    let mut b = Bench::sized(Template::Blink, 120, 40);
    b.key(KeySymbol::Function(2));
    assert!(!b.app.add_block(Language::VerilogA, "amp(in[3:0]) -> out"));
    assert!(b.app.add_block(Language::SystemVerilog, "half(clk) -> q"));
    b.go("c30");
    b.key(KeySymbol::Enter);
    let part = b.circuit().part(b.app.sheet.selected.unwrap()).unwrap();
    assert_eq!((part.kind.spec().name, part.legs.join(" ")), ("half", "clk GND q VCC".into()));
    assert!(b.app.project.root.join("parts/half.sv").is_file());
}

#[test]
fn a_bus_is_thick_and_has_a_number() {
    let mut b = Bench::schematic("rc-low-pass", 120, 40);
    let folder = b.doc().folder().to_path_buf();
    std::fs::write(folder.join("count.v"), "module count(input clk, output reg [3:0] q);\n initial q = 5;\n always @(posedge clk) q <= q + 1;\nendmodule\n").unwrap();
    let ed = &mut b.doc().ed;
    ed.select_all();
    ed.delete();
    ed.set_analyses(vec![solder_core::schematic::Setup { analysis: spice::Analysis::parse(".op").unwrap(), on: true }, solder_core::schematic::Setup { analysis: spice::Analysis::parse(".tran 10n 3.7u").unwrap(), on: true }]);
    ed.add_file(&folder, "count.v").unwrap();
    let id = ed.place(ed.new_part("bus:count").unwrap());
    let symbol = ed.library().get("bus:count").unwrap().clone();
    let pins: Vec<_> = ed.sheet().part(id).unwrap().pins(&symbol).collect();
    ed.wire(&[pins[1], pt(pins[1].x + 12, pins[1].y)]);
    ed.place_label(solder_core::schematic::LabelKind::Net, "q[3:0]", pt(pins[1].x + 9, pins[1].y), 0);
    ed.place_label(solder_core::schematic::LabelKind::Net, "clk", pins[0], 0);
    ed.place_directive("V1 clk 0 PULSE(0 5 1u 1n 1n 499n 1u)", pt(0, 12));
    simulate(&mut b);
    b.keys("V");
    b.settle();
    b.shoot("bus");
    assert!(b.screen().contains("0x5") && b.screen().contains("━━━"), "{}", b.screen());
    b.doc().go(pt(pins[1].x + 4, pins[1].y));
    b.keys("C");
    b.settle();
    b.shoot("bus-curve");
    assert!(b.screen().contains("bus(q[3:0])"), "{}", b.screen());
    let doc = b.app.desk.doc().unwrap();
    let r = &doc.done.as_ref().unwrap().results;
    let v = spice::expression::evaluate(r.plot(spice::PlotKind::Tran).unwrap(), "bus(q[3:0])").unwrap().data.magnitudes();
    assert_eq!((v[0], *v.last().unwrap()), (5., 8.));
    // Its settings change it into a part with a pin for each bit.
    let entry = solder_core::schematic::symbols::VECTORS;
    b.doc().ed.set(id, entry, "one for each bit");
    assert_eq!(b.doc().ed.sheet().part(id).unwrap().symbol, "va:count");
}

#[test]
fn a_schematic_beside_the_program_shows_what_happens_now() {
    use solder_core::engine::Pin;
    let mut b = Bench::sized(Template::Circuit, 120, 40);
    let path = b.app.project.root.join("filter.schem");
    b.app.open_schematic(&path, &mut b.session).unwrap();
    b.settle();
    // Off and on again: it says which pins they share.
    b.app.switch_beside();
    assert!(!b.doc().ed.schematic().beside);
    b.app.switch_beside();
    let said = b.app.status.clone().unwrap().0;
    let board = b.app.project.board;
    let (out, sensor) = (board.suggested.pwm, board.suggested.analog);
    assert!(said.contains(&board.pin(out)) && said.contains(&board.pin(sensor)), "{said}");
    let plan = b.app.schematic_beside().expect("the file wants it");
    let circuit = b.app.circuit.clone().unwrap();
    let mut engine = solder_core::beside::engine((circuit, Some(plan)).into(), board);
    let pins = std::collections::BTreeMap::from([(out, Pin::Drive { duty: 1., hz: 0. })]);
    // Five time constants of 100 ms.
    let mut frame = None;
    for i in 0..50 {
        frame = Some(engine.step(&pins, 0.01).0);
        // The program puts the pin high at the start.
        let edge = [(0., out, Pin::Drive { duty: 1., hz: 0. })];
        engine.follow(if i == 0 { &edge } else { &[] }, 0.01);
        b.app.show_beside(frame.as_ref().unwrap().beside.as_ref().unwrap());
    }
    b.keys("V");
    b.settle();
    b.shoot("beside");
    let screen = b.screen();
    assert!(screen.contains("3.28V") || screen.contains("3.27V"), "{screen}\n{:?}", frame.unwrap().beside.unwrap().pins);
    assert!(screen.contains("Curves over time") && screen.contains(&format!("v({})", board.pin(sensor).to_lowercase())), "{screen}");
}
