use super::edit::{Align, Change, Hit, Ids};
use super::*;
use crate::pins::Severity;
use crate::spice::measure::{self, Measure};
use crate::spice::ngspice::tests::both;
use crate::spice::{Job, PlotKind, Results, Stop, parse};
use std::collections::BTreeSet;

fn example(slug: &str) -> Schematic {
    (examples::by_slug(slug).unwrap().build)()
}

/// The nets as groups of pins, which is all that counts for the circuit.
fn groups(s: &Schematic, sheet: usize) -> BTreeSet<Vec<(u32, usize)>> {
    let c = connections(&s.sheets[sheet], &Library::of(s));
    c.nets.into_iter().map(|n| n.pins).filter(|p| !p.is_empty()).collect()
}

/// The elements of a netlist without order or spelling.
fn elements(text: &str) -> Vec<String> {
    let mut out: Vec<String> = parse::cards(text, true).iter().filter(|c| c.kind == parse::CardKind::Element).map(|c| c.text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    out.sort();
    out
}

fn errors(s: &Schematic) -> Vec<Finding> {
    check(s).into_iter().filter(|f| f.severity == Severity::Error).collect()
}

#[test]
fn files_are_readable_and_stay_the_same() {
    for e in examples::EXAMPLES {
        let s = (e.build)();
        let text = s.to_text();
        let back = Schematic::from_text(&text).unwrap();
        assert_eq!(back.to_text(), text, "{}", e.slug);
        assert_eq!(netlist(&back).text, netlist(&s).text);
    }
    let text = example("rc-low-pass").to_text();
    assert!(text.contains(r#"{"id":2,"symbol":"resistor","name":"R1","value":"1k","at":[6,0],"turn":3}"#), "{text}");
    // Moving one part changes only its line and the wires on it.
    let mut e = Editor::new(example("amplifier"));
    let before = e.schematic().to_text();
    e.selection = [e.sheet().part_named("R5").unwrap().id].into();
    e.move_by(pt(1, 0));
    let after = e.schematic().to_text();
    let changed = before.lines().filter(|l| !after.contains(*l)).count();
    assert!(changed <= 3, "{changed}");
}

#[test]
fn damaged_and_newer_files() {
    let say = |t: &str| format!("{:#}", Schematic::from_text(t).unwrap_err());
    assert!(say("{").contains("damaged"));
    assert!(say(r#"{"solder_schematic":99,"sheets":3}"#).contains("Update Solder"));
    assert!(say(r#"{"solder_schematic":1,"analyses":[".tran"]}"#).contains(".tran 1u 10m"));
    let s = Schematic::from_text(
        r#"{"solder_schematic":1,"analyses":["* .op"],"sheets":[{"name":"a","parts":[{"id":1,"symbol":"resistor","name":"R1","at":[0,0],"turn":7}],
        "wires":[{"id":1,"from":[0,2],"to":[3,5]},{"id":2,"from":[1,1],"to":[1,1]}],"future":1}]}"#,
    )
    .unwrap();
    assert!(!s.analyses[0].on);
    assert_eq!((s.sheets[0].parts[0].turn, s.sheets[0].wires.len()), (3, 2));
    let ids: Vec<u32> = s.sheets[0].ids().collect();
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), 3, "{ids:?}");
    assert_eq!(Schematic::from_text(r#"{"solder_schematic":1}"#).unwrap().sheets.len(), 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ä b.schem");
    s.save(&path).unwrap();
    assert_eq!(Schematic::load(&path).unwrap(), s);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn every_symbol_is_sound() {
    let mut seen = BTreeSet::new();
    let mut group = Vec::new();
    for s in Library::builtin() {
        assert!(seen.insert(&s.id), "{} is there twice", s.id);
        if group.last() != Some(&s.group) {
            assert!(!group.contains(&s.group), "the group {} is in two pieces", s.group);
            group.push(s.group);
        }
        // Every pin is at the end of a line, so that wires meet the drawing.
        for p in &s.pins {
            let end = |q: &(f32, f32)| *q == (p.at.x as f32, p.at.y as f32);
            assert!(s.shapes.iter().any(|x| matches!(x, symbols::Shape::Line(l) if l.iter().any(end))), "{} {}", s.id, p.name);
        }
        for f in &s.fields {
            assert!(s.spice.form.contains(&format!("{{{}}}", f.key)), "{} never writes {}", s.id, f.key);
            if let symbols::FieldKind::Model(kinds) = f.kind {
                assert!(kinds.contains(&models::find(&f.default).unwrap().kind) || f.default == "SCHOTTKY", "{}", s.id);
                assert!(!models::names(kinds).is_empty());
            }
        }
        // A new part makes a line that SPICE can read, and that leads back to the same symbol.
        let mut e = Editor::new(Schematic::default());
        let part = e.new_part(&s.id).unwrap();
        let id = e.place(part);
        let n = e.netlist();
        let (line, _) = n.find(Target::Part(id))[0];
        let line = n.text.lines().nth(line).unwrap();
        let element = parse::element(line).unwrap_or_else(|why| panic!("{}: {why}", s.id));
        let found = import::find(&element, &Default::default(), e.library(), Some(s)).unwrap_or_else(|| panic!("{} is lost: {line}", s.id));
        assert_eq!(found.symbol, s.id, "{line}");
        assert!(errors(e.schematic()).iter().all(|f| matches!(f.rule, check::Rule::NoGround | check::Rule::MissingPart)), "{}: {:?}", s.id, errors(e.schematic()));
    }
    let library = Library::default();
    assert_eq!(library.search("r")[0].id, "resistor");
    assert!(library.search("lm358").iter().any(|s| s.id == "opamp"));
}

#[test]
fn turning_and_mirroring_go_around() {
    let library = Library::default();
    for how in [Change::Turn(pt(3, 4)), Change::Mirror(pt(3, 4))] {
        let mut sheet = example("amplifier").sheets.remove(0);
        let ids: Ids = sheet.ids().collect();
        let (before, mut next) = (sheet.clone(), 1000);
        for i in 0..if matches!(how, Change::Turn(_)) { 4 } else { 2 } {
            edit::change(&mut sheet, &library, &mut next, &ids, how);
            if i == 0 {
                assert_ne!(sheet, before);
            }
            let s = Schematic { sheets: vec![sheet.clone()], ..Schematic::default() };
            assert_eq!(groups(&s, 0), groups(&Schematic { sheets: vec![before.clone()], ..Schematic::default() }, 0), "{how:?} {i}");
        }
        assert_eq!((&sheet.parts, &sheet.labels, sheet.wires.len()), (&before.parts, &before.labels, before.wires.len()));
    }
}

#[test]
fn wires_follow_a_part() {
    // Every part of every example, in many directions: what was connected stays connected.
    for e in examples::EXAMPLES {
        let s = (e.build)();
        for p in &s.sheets[0].parts {
            for by in [pt(1, 0), pt(-1, 0), pt(0, 1), pt(0, -1), pt(2, 3), pt(-40, 25)] {
                let mut ed = Editor::new(s.clone());
                ed.netlist();
                ed.selection = [p.id].into();
                ed.move_by(by);
                let (before, after) = (groups(&s, 0), groups(ed.schematic(), 0));
                // A wire can run into another one, but then the editor says so.
                let holds = before.iter().all(|g| after.iter().any(|a| g.iter().all(|pin| a.contains(pin))));
                assert!(holds, "{} {} by {by:?}\n{before:?}\n{after:?}\n{:?}", e.slug, p.name, ed.sheet().wires);
                assert!(before == after || !ed.joined.is_empty() || before.iter().any(|g| g.len() == 1), "{} {} by {by:?}", e.slug, p.name);
                assert!(ed.sheet().wires.iter().all(|w| w.from != w.to && (w.from.x == w.to.x || w.from.y == w.to.y)));
                let moved = Sheet { ..ed.sheet().clone() };
                ed.undo();
                assert_eq!(**ed.schematic(), s);
                assert_eq!(ed.moved(by), moved, "the preview shows what happens");
            }
        }
    }
}

#[test]
fn a_part_on_a_wire_gets_into_it() {
    let mut e = Editor::new(Schematic::default());
    e.wire(&[pt(0, 0), pt(20, 0)]);
    let mut r = e.new_part("resistor").unwrap();
    (r.at, r.turn) = (pt(10, 0), 1);
    let id = e.place(r);
    let c = e.connections();
    assert_ne!(c.of_pin[&(id, 0)], c.of_pin[&(id, 1)]);
    assert_eq!(e.sheet().wires.len(), 2);
    // The other way round: a wire over a part.
    let mut e = Editor::new(Schematic::default());
    let r = e.new_part("resistor").unwrap();
    let id = e.place(r);
    e.wire(&[pt(0, -10), pt(0, 10)]);
    let c = e.connections();
    assert_ne!(c.of_pin[&(id, 0)], c.of_pin[&(id, 1)]);
    assert!(c.pin(id, 0).unwrap().wires.len() == 1 && c.pin(id, 1).unwrap().wires.len() == 1);
}

#[test]
fn crossings_and_junctions() {
    let mut e = Editor::new(Schematic::default());
    e.wire(&[pt(0, 5), pt(10, 5)]);
    e.wire(&[pt(5, 0), pt(5, 10)]);
    assert_eq!(e.connections().nets.len(), 2, "crossing wires do not touch");
    assert!(draw::junctions(e.sheet(), e.library()).is_empty());
    e.wire(&[pt(5, 5), pt(8, 5), pt(8, 8)]);
    assert_eq!(e.connections().nets.len(), 1, "a wire that ends there joins both");
    assert_eq!(draw::junctions(e.sheet(), e.library()), [pt(5, 5), pt(8, 5)]);
    e.undo();
    e.wire(&[pt(10, 5), pt(15, 5)]);
    e.wire(&[pt(12, 5), pt(20, 5)]);
    assert_eq!(e.sheet().wires.iter().filter(|w| w.level()).count(), 1, "pieces in a row become one");
    assert_eq!(e.connections().nets.len(), 2);
}

#[test]
fn a_junction_goes_on_a_wire_and_joins_a_crossing() {
    use edit::Dot;
    let mut e = Editor::new(Schematic::default());
    assert_eq!(e.junction(pt(5, 5)), Dot::Nothing);
    assert!(!e.can_undo());
    e.wire(&[pt(0, 5), pt(10, 5)]);
    let old = e.schematic().to_text();
    let Dot::Placed(id, false) = e.junction(pt(3, 5)) else { panic!() };
    assert_eq!(e.sheet().wires.len(), 1);
    assert_eq!(e.hits(3.2, 5.1, 0.4)[0], Hit::Label(id));
    // It is in the file, and only then the file is of the newer kind.
    let text = e.schematic().to_text();
    assert!(old.contains("\"solder_schematic\": 1,") && text.contains("\"solder_schematic\": 2,"));
    assert_eq!(Schematic::from_text(&text).unwrap(), **e.schematic());
    assert_eq!(e.junction(pt(3, 5)), Dot::Removed(false));
    assert_eq!(e.schematic().to_text(), old);

    e.wire(&[pt(5, 0), pt(5, 10)]);
    assert_eq!(e.connections().nets.len(), 2);
    let Dot::Placed(id, true) = e.junction(pt(5, 5)) else { panic!() };
    assert_eq!(e.connections().nets.len(), 1);
    // Moving one wire takes the other along, and they stay connected.
    let level = e.sheet().wires.iter().filter(|w| w.level()).map(|w| w.id).collect();
    e.selection = level;
    e.move_by(pt(0, 2));
    assert_eq!(e.connections().nets.len(), 1);
    assert_eq!(e.sheet().label(id).unwrap().at, pt(5, 7));
    e.undo();
    // Both ways of taking it away separate them again.
    e.selection = [id].into();
    e.delete();
    assert_eq!((e.connections().nets.len(), e.sheet().wires.len()), (2, 2));
    e.undo();
    assert_eq!(e.junction(pt(5, 5)), Dot::Removed(true));
    assert_eq!((e.connections().nets.len(), e.sheet().wires.len()), (2, 2));
    // Without its wire it goes too.
    e.junction(pt(8, 5));
    e.selection = e.sheet().wires.iter().map(|w| w.id).collect();
    e.delete();
    assert!(e.sheet().is_empty());
}

#[test]
fn a_junction_slides_along_its_wire_with_the_branch() {
    let mut e = Editor::new(Schematic::default());
    e.wire(&[pt(0, 0), pt(20, 0)]);
    let edit::Dot::Placed(id, _) = e.junction(pt(5, 0)) else { panic!() };
    e.wire(&[pt(5, 0), pt(5, 10)]);
    e.wire(&[pt(5, 6), pt(9, 6)]);
    e.selection = [id].into();
    e.move_by(pt(4, 3));
    assert_eq!(e.sheet().label(id).unwrap().at, pt(9, 0));
    assert_eq!(e.connections().nets.len(), 1);
    assert!(e.sheet().wires.iter().any(|w| w.touches(pt(5, 10))), "what is fastened to the branch stays");
    e.selection = [id].into();
    e.move_by(pt(100, 0));
    assert_eq!(e.sheet().label(id).unwrap().at, pt(20, 0), "no farther than the wire");
    assert_eq!(e.connections().nets.len(), 1);
}

/// A dot must never hide a mistake or change the text for SPICE.
#[test]
fn a_junction_changes_nothing_in_the_circuit() {
    for example in examples::EXAMPLES {
        let mut e = Editor::new((example.build)());
        let (text, findings) = (e.netlist().text.clone(), e.findings().len());
        let places: Vec<Point> = e.sheet().wires.iter().map(|w| pt((w.from.x + w.to.x) / 2, (w.from.y + w.to.y) / 2)).collect();
        for at in places {
            if e.sheet().wires.iter().filter(|w| w.touches(at)).count() == 1 {
                assert!(matches!(e.junction(at), edit::Dot::Placed(_, false)));
            }
        }
        assert_eq!((e.netlist().text.clone(), e.findings().len()), (text, findings), "{}", example.name);
        e.select_all();
        e.move_by(pt(3, 4));
        assert!(e.sheet().labels.iter().any(|l| l.kind == LabelKind::Junction));
    }
}

/// Random wires: putting them in order never changes what is connected.
#[test]
fn tidying_keeps_connections() {
    let mut seed = 7u32;
    let mut random = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) % n
    };
    for _ in 0..400 {
        let mut s = Schematic::default();
        let sheet = &mut s.sheets[0];
        for i in 0..12 {
            let (x, y, long) = (random(7) as i32, random(7) as i32, random(5) as i32 + 1);
            let to = if random(2) == 0 { pt(x + long, y) } else { pt(x, y + long) };
            sheet.wires.push(Wire { id: i + 1, from: pt(x, y), to });
            // Names show which places are connected.
            sheet.labels.push(Label { id: 100 + i, text: format!("n{i}"), at: pt(x, y), ..Label::default() });
        }
        let library = Library::default();
        let net = |s: &Sheet| {
            let c = connections(s, &library);
            (0..12).map(|i| (0..12).map(|j| c.of_label[&(100 + i)] == c.of_label[&(100 + j)]).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let before = net(sheet);
        let old = sheet.clone();
        let mut next = 500;
        edit::tidy(sheet, &mut next);
        assert_eq!(net(sheet), before, "{old:?}");
        let once = sheet.clone();
        edit::tidy(sheet, &mut next);
        assert_eq!(*sheet, once, "tidy already");
    }
}

#[test]
fn copying_gives_new_names() {
    let mut e = Editor::new(example("rc-low-pass"));
    e.select_all();
    let clip = e.copy();
    assert!(e.paste(&clip, pt(0, 20)));
    assert_eq!(e.selection.len(), e.sheet().ids().count() / 2);
    for name in ["R1", "R2", "C2", "V2"] {
        assert!(e.sheet().part_named(name).is_some(), "{name}");
    }
    assert!(errors(e.schematic()).iter().all(|f| f.rule != check::Rule::DuplicateName));
    e.duplicate();
    assert!(e.sheet().part_named("R3").is_some());
    e.delete();
    assert!(e.sheet().part_named("R3").is_none() && e.selection.is_empty());
    while e.undo() {}
    assert_eq!(**e.schematic(), example("rc-low-pass"));
    assert!(e.redo() && e.can_redo());
    // Lines of SPICE from a book or a forum.
    let mut e = Editor::new(Schematic::default());
    assert!(e.paste("R1 a b 4k\nC1 b 0 1u ; comment", pt(0, 0)));
    assert_eq!(e.sheet().parts.len(), 2);
    assert!(!e.paste("Hello there, a sentence", pt(0, 0)) && !e.paste("{}", pt(0, 0)) && !e.paste("", pt(0, 0)));
}

#[test]
fn pointing_and_boxes() {
    let mut e = Editor::new(example("rc-low-pass"));
    let r1 = e.sheet().part_named("R1").unwrap().id;
    assert!(matches!(e.hits(4.1, 0., 0.3)[0], Hit::Pin { part, pin: 0, .. } if part == r1));
    assert_eq!(e.hits(6., 0.2, 0.3)[0], Hit::Part(r1));
    assert!(matches!(e.hits(2., 0.1, 0.3).last().unwrap(), Hit::Wire(_)));
    assert!(e.hits(6., 6., 0.3).is_empty());
    assert_eq!(edit::inside(e.sheet(), e.library(), (3.5, -1.), (8.5, 1.), false), [r1].into());
    assert!(edit::inside(e.sheet(), e.library(), (6., -1.), (9., 1.), true).len() > 1);
    e.select_net(pt(9, 0));
    assert_eq!(e.selection.len(), 2, "the wire and its name");
    let c = e.connections();
    assert_eq!(c.nets[c.at(e.sheet(), e.library(), pt(9, 0)).unwrap()].name, "out");
}

#[test]
fn lining_up() {
    let mut e = Editor::new(Schematic::default());
    let mut ids = Ids::new();
    for (x, y) in [(0, 0), (5, 3), (20, 9)] {
        let mut p = e.new_part("resistor").unwrap();
        p.at = pt(x, y);
        ids.insert(e.place(p));
    }
    e.selection = ids;
    e.align(Align::Top);
    assert!(e.sheet().parts.iter().all(|p| p.at.y == 0));
    e.align(Align::Across);
    assert_eq!(e.sheet().parts.iter().map(|p| p.at.x).collect::<Vec<_>>(), [0, 10, 20]);
}

#[test]
fn a_route_avoids_parts_and_pins() {
    let s = example("amplifier");
    let library = Library::of(&s);
    let r = route::Router::new(&s.sheets[0], &library);
    assert_eq!(r.route(pt(100, 0), pt(100, 9), None), [pt(100, 0), pt(100, 9)]);
    assert_eq!(r.route(pt(100, 0), pt(105, 9), Some(true)), [pt(100, 0), pt(105, 0), pt(105, 9)]);
    assert_eq!(r.route(pt(100, 0), pt(105, 9), Some(false)), [pt(100, 0), pt(100, 9), pt(105, 9)]);
    // R1 stands between these two.
    let way = r.route(pt(6, 4), pt(10, 4), None);
    assert_eq!(way.len(), 4);
    assert_eq!(r.cost(&way).touches + r.cost(&way).bodies, 0, "{way:?}");
}

#[test]
fn nets_keep_their_names() {
    let mut e = Editor::new(example("amplifier"));
    let name = |e: &mut Editor, part: &str, pin: usize| { let id = e.sheet().part_named(part).unwrap().id; e.connections().pin(id, pin).unwrap().name.clone() };
    assert_eq!((name(&mut e, "R4", 1), name(&mut e, "Q1", 0), name(&mut e, "R1", 0)), ("0".into(), "collector".into(), "VCC".into()));
    let base = name(&mut e, "Q1", 1);
    assert_eq!(base, "C1_p");
    // A part that sorts before the others does not rename the net.
    let mut p = e.new_part("resistor").unwrap();
    (p.at, p.name) = (pt(9, 12), "A1".into());
    e.place(p);
    assert_eq!(name(&mut e, "Q1", 1), base);
    // A name that looks like an automatic one, but is on another net.
    e.place_label(LabelKind::Net, "c1_P", pt(13, 12), 0);
    assert_eq!(name(&mut e, "Q1", 1), "C1_p_");
    e.place_label(LabelKind::Net, "OUT", pt(13, 12), 0);
    let c = e.connections();
    let out = c.named("out").unwrap();
    assert!(out.pins.len() > 4 && out.also.len() == 1, "the same name in other letters is the same net: {out:?}");
}

#[test]
fn text_and_drawing_know_each_other() {
    let mut e = Editor::new(example("amplifier"));
    let n = e.netlist();
    assert_eq!(n.lines.len(), n.text.lines().count());
    let r3 = e.sheet().part_named("R3").unwrap().id;
    let (line, text) = n.text.lines().enumerate().find(|(_, l)| l.starts_with("R3")).unwrap();
    assert_eq!(text, "R3 VCC collector 4.7k");
    assert_eq!(n.at(line, 0), Some(Target::Part(r3)));
    let Some(Target::Net { sheet: 0, net }) = n.at(line, 8) else { panic!() };
    assert_eq!(n.net_name(0, net), "collector");
    assert_eq!(n.at(line, 18), Some(Target::Field { part: r3, field: 0 }));
    assert_eq!(n.find(Target::Net { sheet: 0, net }).len(), 3, "R3, Q1 and C3");
    e.reveal(Target::Net { sheet: 0, net });
    assert!(e.selection.len() >= 2);
    assert_eq!(e.selected_text().len(), 3);
    for (i, l) in n.text.lines().enumerate() {
        for s in &n.lines[i].spans {
            assert!(!l[s.start..s.end].is_empty() && !l[s.start..s.end].contains(' '), "{l}: {s:?}");
        }
    }
}

#[test]
fn values_become_what_spice_reads() {
    let mut e = Editor::new(Schematic::default());
    let p = e.new_part("resistor").unwrap();
    let id = e.place(p);
    let mut line = |v: &str| { e.set(id, "value", v); e.netlist().text.lines().find(|l| l.starts_with("R1")).unwrap().to_string() };
    assert_eq!(line("4k7"), "R1 R1_1 R1_2 4.7k");
    assert_eq!(line("10 kΩ"), "R1 R1_1 R1_2 10k");
    assert_eq!(line("2*rload"), "R1 R1_1 R1_2 {2*rload}");
    assert_eq!(line(""), "R1 R1_1 R1_2 1k");
    assert_eq!(line("1\nVx a 0 1"), "R1 R1_1 R1_2 {1 Vx a 0 1}", "a value cannot add lines");
    e.set(id, "tc", "1m");
    assert!(e.netlist().text.contains("R1 R1_1 R1_2 {1 Vx a 0 1} tc=1m"));
    // Typing is one step back.
    let mut e = Editor::new(example("rc-low-pass"));
    let id = e.sheet().part_named("R1").unwrap().id;
    for v in ["2", "22", "22k"] {
        e.set(id, "value", v);
    }
    e.undo();
    assert_eq!(e.sheet().part(id).unwrap().value, "1k");
}

#[test]
fn names_and_models_in_spice() {
    let mut e = Editor::new(Schematic::default());
    for (symbol, name, x) in [("led", "LED1", 0), ("nmos", "M1", 10), ("nmos4", "M2", 20), ("opamp", "U1", 30), ("switch", "SW1", 40)] {
        let mut p = e.new_part(symbol).unwrap();
        (p.name, p.at) = (name.into(), pt(x, 0));
        e.place(p);
    }
    let t = e.netlist().text.clone();
    for l in ["DLED1 LED1_A LED1_K LED_RED", "M1 M1_D M1_G M1_S NFET", "M2 M2_D M2_G M2_S M2_B NMOS W=10u L=1u", "XU1 U1_p U1_n U1_V+ U1_V- U1_OUT OPAMP gain=100k gbw=1meg slew=1meg rout=50", "RSW1 SW1_1 SW1_2 1g"] {
        assert!(t.lines().any(|x| x == l), "{l}\n{t}");
    }
    assert_eq!(t.matches(".model LED_RED").count(), 1);
    // A maker's subcircuit in the place of a model.
    e.place_directive(".subckt BIGFET d g s\nM1 d g s s X\n.model X NMOS\n.ends", pt(0, 9));
    let m1 = e.sheet().part_named("M1").unwrap().id;
    e.set(m1, "value", "BIGFET");
    assert!(e.netlist().text.contains("XM1 M1_D M1_G M1_S BIGFET"), "{}", e.netlist().text);
    assert_eq!(e.netlist().part_named("xm1"), Some(m1));
    // The schematic's own model replaces Solder's.
    e.place_directive(".model LED_RED D(IS=1p N=2)", pt(0, 20));
    assert_eq!(e.netlist().text.matches(".model LED_RED").count(), 1);
}

fn hierarchy() -> Schematic {
    let mut s = example("rc-low-pass");
    let mut inner = Sheet::named("half it");
    inner.parts = vec![
        Part { id: 100, symbol: "resistor".into(), name: "R1".into(), value: "1k".into(), at: pt(0, 2), ..Part::default() },
        Part { id: 101, symbol: "resistor".into(), name: "R2".into(), value: "1k".into(), at: pt(0, 6), ..Part::default() },
    ];
    let label = |id, kind, text: &str, at| Label { id, kind, text: text.into(), at, turn: 0 };
    inner.labels = vec![label(102, LabelKind::Input, "a", pt(0, 0)), label(103, LabelKind::Output, "b", pt(0, 4)), label(104, LabelKind::Ground, "", pt(0, 8))];
    s.sheets.push(inner);
    let library = Library::of(&s);
    let symbol = library.get("sheet:half it").unwrap();
    let mut part = edit::new_part(&s, symbol, pt(0, 0));
    // Its input at the end of the wire called out.
    part.at = pt(15, 0) - symbol.pins[0].at;
    let end = part.place(symbol.pins[1].at);
    let mut next = s.next_id();
    edit::place(&mut s.sheets[0], &library, &mut next, part);
    s.sheets[0].labels.push(label(next, LabelKind::Net, "half", end));
    s
}

#[test]
fn a_sheet_becomes_a_subcircuit() {
    let s = hierarchy();
    assert_eq!(errors(&s), []);
    let n = netlist(&s);
    assert!(n.text.contains(".subckt half_it a b\nR1 a b 1k\nR2 b 0 1k\n.ends half_it\n"), "{}", n.text);
    assert!(n.text.contains("X1 out half half_it\n"), "{}", n.text);
    assert_eq!(n.part_named("r.x1.r2"), Some(101));
    let mut s = s;
    s.sheets[1].parts.push(Part { id: 200, symbol: "sheet:half it".into(), name: "X9".into(), at: pt(20, 0), ..Part::default() });
    assert!(errors(&s).iter().any(|f| f.rule == check::Rule::SheetInItself && f.sheet == 1));
    netlist(&s);
    for ng in both() {
        let n = netlist(&hierarchy());
        let mut job = Job::new(n.text, ".");
        job.analyses = vec![Analysis::dc("V1", "0", "2", "1")];
        let r = ng.run(&job, &|_| {}, &Stop::default()).unwrap();
        assert_eq!(r.problems, []);
        // 1k into 2k, halved again: a third.
        let half = r.plots[0].vector("half").unwrap().data.real(2).unwrap();
        assert!((half - 2. / 3.).abs() < 1e-6, "{half}");
    }
}

#[test]
fn mistakes_are_found_and_placed() {
    use check::Rule;
    let find = |change: &dyn Fn(&mut Editor), rule: Rule, says: &str| {
        let mut e = Editor::new(example("rc-low-pass"));
        change(&mut e);
        let f = e.findings();
        let f = f.iter().find(|f| f.rule == rule).unwrap_or_else(|| panic!("no {rule:?} in {f:?}"));
        assert!(f.message.contains(says), "{f:?}");
        assert!(f.at.is_some() || rule == Rule::NoGround);
    };
    let id = |e: &Editor, n: &str| e.sheet().part_named(n).unwrap().id;
    let add = |e: &mut Editor, symbol: &str, at: Point| { let mut p = e.new_part(symbol).unwrap(); p.at = at; e.place(p) };
    find(&|e| { let i = id(e, "C1"); e.set(i, "name", ""); }, Rule::MissingName, "Give it one");
    find(&|e| { let i = add(e, "resistor", pt(30, 0)); e.set(i, "name", "r1"); }, Rule::DuplicateName, "Rename one");
    find(&|e| none(add(e, "resistor", pt(30, 0))), Rule::FloatingPin, "Pin 1 of R2 is not connected");
    find(&|e| { add(e, "resistor", pt(30, 0)); e.wire(&[pt(30, 2), pt(30, 9)]); }, Rule::OnePin, "pin 2 of R2");
    find(&|e| e.wire(&[pt(30, 2), pt(30, 9)]), Rule::LooseWire, "not connected");
    find(&|e| none(e.place_label(LabelKind::Net, "x", pt(30, 2), 0)), Rule::LooseLabel, "name x");
    find(&|e| { e.selection = e.sheet().labels.iter().filter(|l| l.kind == LabelKind::Ground).map(|l| l.id).collect(); e.delete(); }, Rule::NoGround, "ground symbol");
    find(&|e| { let i = id(e, "R1"); e.set(i, "value", "1..k"); }, Rule::Value, "4.7k");
    find(&|e| { let i = id(e, "R1"); e.set(i, "value", "1M"); }, Rule::Value, "1meg");
    find(&|e| { let i = id(e, "C1"); e.set(i, "value", "10"); }, Rule::Value, "10u");
    find(&|e| { let i = id(e, "R1"); e.set(i, "value", "2*rx"); }, Rule::Value, ".param rx=1");
    find(&|e| { let i = add(e, "npn", pt(30, 0)); e.set(i, "value", "NOPE"); }, Rule::MissingModel, "NOPE");
    find(&|e| { let i = add(e, "npn", pt(30, 0)); e.set(i, "value", "PNP"); }, Rule::MissingModel, "type NPN");
    find(&|e| { let i = add(e, "f", pt(30, 0)); e.set(i, "source", "V7"); }, Rule::MissingPart, "V7");
    find(&|e| { add(e, "capacitor", pt(15, 2)); add(e, "capacitor", pt(15, 6)); }, Rule::NoPathToGround, "10meg");
    find(&|e| { add(e, "vdc", pt(30, 2)); e.wire(&[pt(30, 0), pt(33, 0), pt(33, 4), pt(30, 4)]); }, Rule::ShortedSource, "short-circuited");
    find(&|e| { add(e, "vdc", pt(-4, 2)); e.wire(&[pt(-4, 0), pt(0, 0)]); e.wire(&[pt(-4, 4), pt(0, 4)]); }, Rule::ParallelSources, "V1 and V2");
    find(&|e| none(e.place_label(LabelKind::Net, "x", pt(1, 0), 0)), Rule::TwoNames, "also called x");
    find(&|e| none(e.place_label(LabelKind::Power, "+5V", pt(0, 4), 0)), Rule::TwoNames, "Separate");
    find(&|e| none(e.place_directive("R7 a", pt(0, 40))), Rule::Directive, "too few");
    find(&|e| e.edit(|s| s.sheets[0].parts[0].symbol = "sub:GONE".into()), Rule::UnknownSymbol, "Import");
    for e in examples::EXAMPLES {
        assert_eq!(check(&(e.build)()), [], "{}", e.slug);
    }
    // With .param it is fine, and the first letters of a number are its ending.
    let mut e = Editor::new(example("rc-low-pass"));
    let r1 = id(&e, "R1");
    e.set(r1, "value", "2k*rx+1meg");
    e.place_directive(".param rx=1", pt(0, 40));
    assert_eq!(*e.findings(), []);
}

/// Edits of the text, and what must come of them in the drawing.
#[test]
fn changes_in_the_text_reach_the_drawing() {
    let edit = |slug: &str, from: &str, to: &str| {
        let mut e = Editor::new(example(slug));
        let text = e.netlist().text.clone();
        assert!(text.contains(from), "{from} in {text}");
        let result = e.apply_text(&text.replacen(from, to, 1));
        (e, result)
    };
    for (slug, from, to) in [
        ("rc-low-pass", "R1 in out 1k", "R1 in out 2.2k"),
        ("rc-low-pass", "R1 in out 1k", "R1 in out {2*k} tc=1m"),
        ("rc-low-pass", "R1 in out 1k", "R1 in out 1k\n+ tc=1m"),
        ("rc-low-pass", "R1 in out 1k", "Rx in out 1k"),
        ("rc-low-pass", "SIN(0 1 1k 0 0)", "SIN(0.5 2 10k 0 0)"),
        ("rc-low-pass", "SIN(0 1 1k 0 0)", "PULSE(0 1 0 1n 1n 1m 2m)"),
        ("rc-low-pass", ".tran 5u 5m", ".tran 1u 1m"),
        ("rc-low-pass", ".tran 5u 5m", "* .tran 5u 5m"),
        ("rc-low-pass", ".tran 5u 5m\n", ""),
        ("rc-low-pass", ".tran 5u 5m", ".tran 5u 5m\n.op"),
        ("rc-low-pass", "* RC low-pass", "* Another"),
        ("rc-low-pass", ".end", ".param k=2\n.options reltol=1u\n.end"),
        ("amplifier", "2N3904\n", "BC547\n"),
        ("amplifier", "BF=300", "BF=100"),
        ("active-filter", "gbw=1meg", "gbw=3meg"),
        ("timer-555", "100n IC=0", "220n IC=1"),
    ] {
        let (mut e, result) = edit(slug, from, to);
        let done = result.unwrap_or_else(|r| panic!("{to}: {r:?}"));
        assert!(!done.is_empty(), "{to}");
        let old = netlist(&example(slug)).text.replacen(from, to, 1);
        let new = e.netlist();
        let words = |t: &str| elements(&t.replace("\n+", ""));
        assert_eq!(words(&new.text), words(&old), "{to}");
        let more = |t: &str| parse::cards(t, true).into_iter().filter(|c| c.kind == parse::CardKind::Dot).map(|c| c.text).collect::<BTreeSet<_>>();
        if to.starts_with("2N") || !to.starts_with("BC") {
            assert_eq!(more(&new.text), more(&old), "{to}");
        }
        // Nothing more to do the second time.
        assert_eq!(e.apply_text(&new.text.clone()).unwrap(), Vec::<String>::new(), "{to}");
        e.undo();
        assert_eq!(**e.schematic(), example(slug), "{to}: one step back");
    }
    for (slug, from, to, line, says) in [
        ("rc-low-pass", "R1 in out 1k", "R1 in far 1k", 2, "connected to out, not to far"),
        ("rc-low-pass", "R1 in out 1k\n", "", 2, "Delete the part"),
        ("rc-low-pass", "R1 in out 1k", "R1 in out 1k\nR2 out 0 1k", 3, "Place the part"),
        ("rc-low-pass", "R1 in out 1k", "R1 in out", 2, "no value"),
        ("rc-low-pass", "R1 in out 1k", "C1 in out 1k", 2, ""),
        ("rc-low-pass", ".tran 5u 5m", ".tran 5u", 8, ""),
        ("amplifier", "2N3904\n", "PNP\n", 7, "another symbol"),
        ("active-filter", "Rp inp 0 1g", "Rp inp 0 2g", 16, "comes with Solder"),
        ("rc-low-pass", ".end", ".control\nshell ls\n.endc\n.end", 8, "no place"),
    ] {
        let (e, result) = edit(slug, from, to);
        let r = result.expect_err(to);
        assert!(r[0].message.contains(says), "{to}: {r:?}");
        assert!(r[0].line.abs_diff(line) <= 6, "{to}: {r:?}");
        assert_eq!(**e.schematic(), example(slug), "{to}: nothing changed");
    }
}

#[test]
fn changes_inside_a_directive() {
    let mut e = Editor::new(example("rc-low-pass"));
    let id = e.place_directive(".param a=1\n* why\n.model M D(IS=1n\n+ N=2)", pt(0, 40));
    let text = e.netlist().text.clone();
    e.apply_text(&text.replace("a=1", "a=2\n.param b=3")).unwrap();
    assert_eq!(e.sheet().directives[0].text, ".param a=2\n.param b=3\n* why\n.model M D(IS=1n\n+ N=2)");
    let text = e.netlist().text.clone();
    e.apply_text(&text.replace(".param a=2\n", "")).unwrap();
    assert_eq!(e.sheet().directives[0].text, ".param b=3\n* why\n.model M D(IS=1n\n+ N=2)");
    e.set_text(id, ".param a=1");
    let text = e.netlist().text.clone();
    e.apply_text(&text.replace(".param a=1\n", "")).unwrap();
    assert!(e.sheet().directives.is_empty());
}

/// For closures that change something and have nothing to say.
fn none(_: u32) {}

const NETLIST: &str = "Two stages\nVCC vcc 0 12\nVin in 0 DC 0 AC 1 SIN(0 10m 1k)\nC1 in 1 10u\nR1 vcc 1 68k\nR2 1 0 12k\nQ1 2 1 3 N1\nRC1 vcc 2 4.7k\nRE1 3 0 1k\nCE1 3 0 100u\n\
C2 2 4 10u\nQ2 vcc 4 out N1 2\nR3 vcc 4 100k\nR4 out 0 1k\nXF out filt FILTER r=2k\nM1 filt 4 0 0 MM W=1u\nD1 out 0 DD\nB1 b 0 V=v(out)*2\nR5 b 0 1k\nV9 p 0 EXP(0 1 1m 1m)\nR6 p 0 1k\n\
.subckt FILTER a b r=1k\nR1 a b {r}\nC1 b 0 1n\n.ends\n.model N1 NPN(BF=150)\n.model MM NMOS\n.model DD D\n.op\n.ac dec 10 1 1meg\n.end\n";

#[test]
fn a_netlist_becomes_a_drawing_and_back() {
    let i = import(NETLIST);
    assert_eq!(i.problems.len(), 1, "only EXP stays text: {:?}", i.problems);
    assert_eq!(errors(&i.schematic), []);
    let back = netlist(&i.schematic).text;
    // Values may gain what they leave out, so compare names, nets and values.
    let short = |t: &str| {
        let mut all: Vec<_> = parse::cards(t, true).iter().filter(|c| c.kind == parse::CardKind::Element).map(|c| parse::element(&c.text).unwrap()).map(|e| (e.name.to_lowercase(), e.nodes, e.value)).collect();
        all.sort();
        all
    };
    let count = |t: &str| short(t).len();
    assert_eq!(count(&back), count(NETLIST), "{back}");
    for (a, b) in short(&back).iter().zip(&short(NETLIST)) {
        assert!(a == b || a.0 == b.0 && a.1[..3.min(a.1.len())] == b.1[..3.min(b.1.len())], "{a:?} {b:?}");
    }
    let wires = i.schematic.sheets[0].wires.len();
    assert!(wires > 8, "some of it is drawn with wires: {wires}");
    // Every example survives the same way.
    for e in examples::EXAMPLES {
        let text = netlist(&(e.build)()).text;
        let i = import(&text);
        assert_eq!(i.problems, [], "{}", e.slug);
        assert_eq!(elements(&netlist(&i.schematic).text), elements(&text), "{}", e.slug);
        assert_eq!(errors(&i.schematic), [], "{}", e.slug);
    }
    assert!(import("").schematic.sheets[0].is_empty());
}

#[test]
fn imported_symbols() {
    let mut s = example("rc-low-pass");
    s.symbols = vec![
        Imported { name: "LM358".into(), pins: ["1", "2", "3", "4", "5"].map(String::from).to_vec(), params: vec![], file: "models/lm358.lib".into(), module: false, places: Vec::new(), body: None },
        Imported { name: "mydiode".into(), pins: vec!["a".into(), "c".into()], params: vec![("is".into(), "1e-14".into())], file: "d.va".into(), module: true, places: Vec::new(), body: None },
    ];
    let mut e = Editor::new(s);
    for (symbol, x) in [("sub:LM358", 30), ("va:mydiode", 50)] {
        let mut p = e.new_part(symbol).unwrap();
        p.at = pt(x, 0);
        e.place(p);
    }
    let id = e.sheet().part_named("N1").unwrap().id;
    e.set(id, "is", "2e-14");
    let t = e.netlist().text.clone();
    for l in [".include \"models/lm358.lib\"", ".hdl \"d.va\"", "X1 X1_1 X1_2 X1_3 X1_4 X1_5 LM358", "N1 N1_a N1_c N1_model", ".model N1_model mydiode (is=2e-14)"] {
        assert!(t.lines().any(|x| x == l), "{l}\n{t}");
    }
    assert_eq!(Schematic::from_text(&e.schematic().to_text()).unwrap(), **e.schematic());
    e.apply_text(&t.replace("is=2e-14", "is=3e-14")).unwrap();
    assert_eq!(e.sheet().part(id).unwrap().params["is"], "3e-14");
}

/// The loop in docs/schematic-api.md, so that it stays true.
#[test]
fn the_documented_loop() {
    let mut ed = Editor::new(example("rc-low-pass"));
    assert!(!draw::sheet(ed.sheet(), ed.library()).is_empty());
    let Some(Hit::Pin { at, .. }) = ed.hits(8.1, 0., 0.4).first().copied() else { panic!() };
    let preview = route::Router::new(ed.sheet(), ed.library()).route(at, pt(8, -6), None);
    ed.wire(&preview);
    let mut part = ed.new_part("resistor").unwrap();
    part.at = pt(8, -8);
    let id = ed.place(part);
    ed.set(id, "value", "4k7");
    assert_eq!(ed.connections().pin(id, 1).unwrap().name, "out");
    ed.selection = [id].into();
    let n = ed.netlist();
    let (line, _) = ed.selected_text()[0];
    assert!(n.text.lines().nth(line).unwrap().ends_with(" out 4.7k"));
    ed.selection.clear();
    ed.reveal(n.at(line, 0).unwrap());
    assert_eq!(ed.selection, [id].into());
    let typed = n.text.replace("4.7k", "10k");
    ed.apply_text(&typed).unwrap();
    assert_eq!(ed.sheet().part(id).unwrap().value, "10k");
    ed.selection = [id].into();
    ed.delete();
    let n = ed.netlist();
    let mut job = Job::new(n.text.clone(), ".");
    job.currents = true;
    job.analyses = vec![Analysis::dc("V1", "0", "2", "1"), Analysis::Op];
    let (tx, rx) = std::sync::mpsc::channel();
    let _run = crate::spice::start(crate::spice::usual(), job, move |e| drop(tx.send(e)));
    let r = loop {
        if let crate::spice::Event::Finished(r) = rx.recv().unwrap() { break r.unwrap() }
    };
    let op = r.operating().unwrap();
    assert!(op.net("OUT").is_some() && n.current(&op, ed.sheet().part_named("R1").unwrap().id).is_some());
}

/// A counter from a Verilog file, drawn between a clock and resistors that add its bits.
#[test]
fn a_verilog_file_is_a_part() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("hdl")).unwrap();
    let source = "module counter #(parameter width = 2) (input clk, output reg [width-1:0] q);\n initial q = 0;\n always @(posedge clk) q <= q + 1;\nendmodule\n";
    std::fs::write(dir.path().join("hdl/counter.v"), source).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "").unwrap();
    assert_eq!(import::files_with_parts(dir.path()), ["hdl/counter.v"]);
    let mut e = Editor::new(Schematic::default());
    assert!(e.add_file(dir.path(), "notes.txt").is_err() && e.add_file(dir.path(), "gone.v").is_err());
    assert_eq!(e.add_file(dir.path(), "hdl/counter.v").unwrap(), ["va:counter"]);
    let mut part = e.new_part("va:counter").unwrap();
    part.params.insert("vhigh".into(), "3.3".into());
    let id = e.place(part);
    let symbol = e.library().get("va:counter").unwrap().clone();
    let pins: Vec<Point> = e.sheet().part(id).unwrap().pins(&symbol).collect();
    assert!(pins[0].x < 0 && pins[1].x > 0 && pins[2].x == pins[1].x && pins[1].y < pins[2].y, "{pins:?}");
    for (pin, net) in pins.iter().zip(["clk", "high", "low"]) {
        e.place_label(LabelKind::Net, net, *pin, 0);
    }
    e.place_directive("V1 clk 0 PULSE(0 3.3 1u 1n 1n 499n 1u)\nR1 high 0 10k\nR2 low 0 10k", pt(0, 20));
    let n = e.netlist();
    assert!(n.text.contains("N1 clk high low N1_model") && n.text.contains(".hdl \"hdl/counter.v\""), "{}", n.text);
    let mut job = Job::new(n.text.clone(), dir.path());
    job.analyses = vec![Analysis::parse(".tran 10n 6u").unwrap()];
    let run = |s: &dyn crate::spice::Simulator| s.run(&job, &|_| {}, &Stop::default()).unwrap();
    let r = run(&crate::spice::Ohmic);
    assert_eq!(r.problems, [], "{}", n.text);
    let p = r.plot(PlotKind::Tran).unwrap();
    let time = p.axis.as_ref().unwrap().data.magnitudes();
    let at = |net: &str, t: f64| p.vector(&format!("v({net})")).unwrap().data.real(time.partition_point(|x| *x < t)).unwrap();
    // One edge at 1 µs, the next at 2 µs, and so on.
    for (i, (high, low)) in [(0., 0.), (0., 3.3), (3.3, 0.), (3.3, 3.3), (0., 0.)].into_iter().enumerate() {
        let t = i as f64 * 1e-6 + 0.8e-6;
        assert!((at("high", t) - high).abs() < 0.05 && (at("low", t) - low).abs() < 0.05, "{} {} at {t}", at("high", t), at("low", t));
    }
    for s in both().iter().filter(|s| s.name() == "ngspice") {
        let r = run(&**s);
        assert!(r.failed() && r.problems[0].message.contains("Choose Ohmic"), "{:?}", r.problems);
    }
    // The file has another output now.
    std::fs::write(dir.path().join("hdl/counter.v"), source.replace("width = 2", "width = 3")).unwrap();
    e.add_file(dir.path(), "hdl/counter.v").unwrap();
    assert_eq!((e.schematic().symbols.len(), e.library().get("va:counter").unwrap().pins.len()), (1, 4));
}

#[test]
fn symbols_from_files() {
    let found = import::symbols_in("* maker's file\n.subckt LM358 inp inn\n+ vcc vee out PARAMS: gain=1k\n.subckt inner a b\n.ends\n.ends\n.SUBCKT Two a b\n.ends\n", "models/all.lib");
    assert_eq!(found.iter().map(|s| (s.name.as_str(), s.pins.len(), s.params.len())).collect::<Vec<_>>(), [("LM358", 5, 1), ("Two", 2, 0)]);
    let found = import::symbols_in("module dio(a, c);\ninout a, c;\nelectrical a, c;\nparameter real is = 1e-14;\nendmodule\n", "Dio.VA");
    assert_eq!((found[0].id().as_str(), found[0].pins.len(), found[0].module), ("va:dio", 2, true));
    assert_eq!(found[0].params[0].0, "is");
    assert!(import::symbols_in("nothing here", "x.lib").is_empty());
}

#[test]
fn a_thousand_parts_in_a_moment() {
    let mut s = Schematic { title: "Big".into(), ..Schematic::default() };
    let mut id = 1;
    let mut own = || { id += 1; id - 1 };
    for row in 0..20 {
        for i in 0..50 {
            let (x, y) = (i * 5, row * 6);
            let kind = ["resistor", "capacitor", "npn", "vpulse", "diode"][(i % 5) as usize];
            s.sheets[0].parts.push(Part { id: own(), symbol: kind.into(), name: format!("{}{}", &kind[..1].to_uppercase(), row * 50 + i), at: pt(x, y), ..Part::default() });
            s.sheets[0].wires.push(Wire { id: own(), from: pt(x, y + 2), to: pt(x + 5, y + 2) });
            s.sheets[0].wires.push(Wire { id: own(), from: pt(x, y - 2), to: pt(x, y - 3) });
        }
    }
    let library = Library::of(&s);
    // Other tests and programs run beside this one, so the best of many counts.
    let best = |f: &dyn Fn()| {
        let start = std::time::Instant::now();
        let mut best = std::time::Duration::MAX;
        for i in 0.. {
            let at = std::time::Instant::now();
            f();
            best = best.min(at.elapsed());
            if i > 10 && best.as_millis() < 16 || start.elapsed().as_secs() > 5 {
                break;
            }
        }
        best
    };
    let all = best(&|| assert!(netlist::netlist_with(&s, &library).lines.len() > 1000));
    let nets = best(&|| drop(connections(&s.sheets[0], &library)));
    let next = 100_000;
    let one: Ids = [s.sheets[0].parts[500].id].into();
    let moving = best(&|| edit::change(&mut s.sheets[0].clone(), &library, &mut next.clone(), &one, Change::Shift(pt(1, 1))));
    let checks = best(&|| drop(check(&s)));
    println!("1000 parts and 2000 wires: netlist {all:?}, of it nets {nets:?}; moving a part {moving:?}; netlist and checks {checks:?} ");
    assert!(all.as_millis() < 16, "{all:?}");
}

#[test]
fn drawing_covers_everything() {
    for e in examples::EXAMPLES {
        let s = (e.build)();
        let drawn = draw::sheet(&s.sheets[0], &Library::of(&s));
        for id in s.sheets[0].ids() {
            assert!(drawn.iter().any(|d| d.id == id), "{} {id}", e.slug);
        }
        assert!(!drawn.iter().any(|d| d.ink == draw::Ink::Pin), "{}: nothing is open", e.slug);
        let svg = draw::svg(&s, 0, false);
        assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        if let Some(dir) = std::env::var_os("SOLDER_SVG_DIR") {
            std::fs::write(Path::new(&dir).join(format!("{}.svg", e.slug)), svg).unwrap();
            let i = import(&netlist(&s).text).schematic;
            std::fs::write(Path::new(&dir).join(format!("{}-imported.svg", e.slug)), draw::svg(&i, 0, false)).unwrap();
        }
    }
    if let Some(dir) = std::env::var_os("SOLDER_SVG_DIR") {
        std::fs::write(Path::new(&dir).join("netlist.svg"), draw::svg(&import(NETLIST).schematic, 0, true)).unwrap();
        // All symbols, to look at.
        let mut e = Editor::new(hierarchy());
        for (i, s) in Library::builtin().iter().enumerate() {
            let mut p = e.new_part(&s.id).unwrap();
            p.at = pt((i as i32 % 10) * 11, 20 + (i as i32 / 10) * 11);
            e.place(p.clone());
            (p.turn, p.mirror, p.at.y) = (1, true, p.at.y + 60);
            e.place(p);
        }
        std::fs::write(Path::new(&dir).join("symbols.svg"), draw::svg(e.schematic(), 0, false)).unwrap();
    }
}

// ---- The examples against the textbook ----

fn simulate(slug: &str) -> Vec<(Schematic, Results)> {
    let s = example(slug);
    let run = |ng: std::sync::Arc<dyn crate::spice::Simulator>| {
        let r = ng.run(&Job::new(netlist(&s).text, "."), &|_| {}, &Stop::default()).unwrap();
        assert_eq!(r.problems, [], "{}: {}", ng.name(), r.log);
        (s.clone(), r)
    };
    both().into_iter().map(run).collect()
}

#[track_caller]
fn near(got: f64, want: f64, part: f64) {
    assert!((got - want).abs() <= want.abs() * part, "{got} instead of {want}");
}

fn curve(p: &crate::spice::Plot, e: &str) -> (Vec<f64>, Vec<f64>) {
    let v = crate::spice::expression::evaluate(p, e).unwrap();
    (p.axis.as_ref().unwrap().data.magnitudes(), v.data.magnitudes())
}

/// The part of a curve from `from` on.
fn later((x, y): (Vec<f64>, Vec<f64>), from: f64) -> (Vec<f64>, Vec<f64>) {
    let i = x.partition_point(|x| *x < from);
    (x[i..].to_vec(), y[i..].to_vec())
}

const PI: f64 = std::f64::consts::PI;

#[test]
fn rc_low_pass_as_in_theory() {
    for (_, r) in simulate("rc-low-pass") {
        let ac = r.plot(PlotKind::Ac).unwrap();
        let out = ac.vector("out").unwrap();
        let corner = 1. / (2. * PI * 1e3 * 100e-9);
        near(Measure::HighCorner.of(ac, out).unwrap().0, corner, 2e-3);
        let (f, phase) = curve(ac, "ph(v(out))");
        near(measure::value_at(&f, &phase, corner).unwrap(), -45., 0.02);
        let (t, y) = later(curve(r.plot(PlotKind::Tran).unwrap(), "v(out)"), 1e-3);
        near(measure::extremes(&t, &y).unwrap().1.1, 1. / (1f64 + (1000. / corner).powi(2)).sqrt(), 5e-3);
    }
}

#[test]
fn amplifier_as_in_theory() {
    for (s, r) in simulate("amplifier") {
        let op = r.operating().unwrap();
        let q1 = s.sheets[0].part_named("Q1").unwrap().id;
        let ic = netlist(&s).current(&op, q1).unwrap();
        let vb = op.net("C1_p").unwrap();
        // The base takes a little current out of the divider.
        near(vb, 12. * 12. / 80., 0.05);
        near(ic, (vb - 0.66) / 1e3, 0.05);
        let gm = op.devices["q1"]["gm"];
        near(gm, ic / 0.02585, 0.05);
        let parallel = |r: &[f64]| 1. / r.iter().map(|r| 1. / r).sum::<f64>();
        let gain = gm * parallel(&[4.7e3, 47e3, 75. / ic]);
        let (f, y) = curve(r.plot(PlotKind::Ac).unwrap(), "v(out)");
        near(measure::value_at(&f, &y, 10e3).unwrap(), gain, 0.05);
        assert!((150. ..200.).contains(&gain), "the description says 170: {gain}");
    }
}

#[test]
fn active_filter_as_in_theory() {
    for (_, r) in simulate("active-filter") {
        let ac = r.plot(PlotKind::Ac).unwrap();
        let f0 = 1. / (2. * PI * 10e3 * (22e-9f64 * 11e-9).sqrt());
        near(Measure::HighCorner.of(ac, ac.vector("out").unwrap()).unwrap().0, f0, 0.01);
        let (f, y) = curve(ac, "db(v(out))");
        assert!(measure::extremes(&f, &y).unwrap().1.1 < 0.05, "no peak");
        // Second order: 40 dB for each factor of ten. Far above, a real op-amp lets some through again.
        near(measure::value_at(&f, &y, 5. * f0).unwrap(), -10. * (1f64 + 625.).log10(), 0.01);
    }
}

#[test]
fn timer_as_in_theory() {
    for (_, r) in simulate("timer-555") {
        let p = r.plot(PlotKind::Tran).unwrap();
        let (t, y) = later(curve(p, "v(out)"), 2e-3);
        near(measure::period(&t, &y).unwrap(), 2f64.ln() * 21e3 * 100e-9, 0.02);
        near(measure::duty(&t, &y).unwrap(), 11. / 21., 0.02);
        // Also with the start, where the capacitor is empty.
        let (t, y) = curve(p, "v(cap)");
        near(measure::period(&t, &y).unwrap(), 2f64.ln() * 21e3 * 100e-9, 0.02);
        let (t, y) = later((t, y), 2e-3);
        let ((_, low), (_, high)) = measure::extremes(&t, &y).unwrap();
        near(low, 5. / 3., 0.02);
        near(high, 10. / 3., 0.02);
    }
}

#[test]
fn motor_driver_as_in_theory() {
    for (_, r) in simulate("motor-driver") {
        let p = r.plot(PlotKind::Tran).unwrap();
        let (t, i) = later(curve(p, "i(LM)"), 4e-3);
        let mean = measure::mean(&t, &i).unwrap();
        // Half of the time 12 V, the other half the diode's drop below zero.
        near(mean, (0.5 * 12. - 0.5 * 0.45 - 3.) / 2.03, 0.05);
        let ((_, low), (_, high)) = measure::extremes(&t, &i).unwrap();
        near(high - low, 12. * 0.25 / (1e-3 * 20e3), 0.1);
        let (t, drain) = later(curve(p, "v(drain)"), 1e-3);
        let top = measure::extremes(&t, &drain).unwrap().1.1;
        assert!((12.2..13.5).contains(&top), "the diode holds the drain near the supply: {top}");
    }
}

#[test]
fn buck_converter_as_in_theory() {
    for (_, r) in simulate("buck-converter") {
        let p = r.plot(PlotKind::Tran).unwrap();
        let (t, y) = later(curve(p, "v(out)"), 3e-3);
        let out = measure::mean(&t, &y).unwrap();
        // The gate is low for 4.5 µs of 10 µs, and what the MOSFET and the diode lose is missing.
        let on = 0.45;
        near(out, on * (12. - out / 5. * 0.05) - (1. - on) * 0.44, 0.05);
        near(out, 5., 0.05);
        let (t, i) = later(curve(p, "i(L1)"), 3e-3);
        near(measure::mean(&t, &i).unwrap(), out / 5., 0.02);
    }
}
