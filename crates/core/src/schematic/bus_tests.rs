use super::nets::{self, number, vector};
use super::symbols::{BUSES, VECTORS};
use super::*;
use crate::pins::Severity;
use crate::spice::{Analysis, Job, PlotKind, Simulator as _, Stop};

const COUNTER: &str = "module counter (input clk, output reg [3:0] q);\n initial q = 0;\n always @(posedge clk) q <= q + 1;\nendmodule\n\
    module half (input [3:0] d, output [3:0] y);\n assign y = d >> 1;\nendmodule\n";

/// A counter whose bus leads to a second module, with a resistor at two of the bits.
fn counter(dir: &std::path::Path) -> Editor {
    std::fs::write(dir.join("counter.v"), COUNTER).unwrap();
    let mut e = Editor::new(Schematic::default());
    assert_eq!(e.add_file(dir, "counter.v").unwrap(), ["va:counter", "va:half"]);
    for (symbol, x) in [("bus:counter", 0), ("bus:half", 20)] {
        let part = e.new_part(symbol).unwrap();
        e.place(Part { at: pt(x, 0), ..part });
    }
    let (q, d) = (at(&e, "N1", "q[3:0]"), at(&e, "N2", "d[3:0]"));
    assert_eq!(q.y, d.y);
    e.wire(&[q, d]);
    for (i, bit) in ["q[2]", "q[0]"].iter().enumerate() {
        let part = e.new_part("resistor").unwrap();
        let x = 10 * i as i32;
        e.place(Part { at: pt(x, 20), value: "10k".into(), ..part });
        e.place_label(LabelKind::Net, bit, pt(x, 18), 0);
        e.place_label(LabelKind::Ground, "", pt(x, 22), 0);
    }
    e.place_label(LabelKind::Net, "clk", at(&e, "N1", "clk"), 0);
    e.place_directive("V1 clk 0 PULSE(0 5 1u 1n 1n 499n 1u)", pt(0, 30));
    e
}
fn at(e: &Editor, part: &str, pin: &str) -> Point {
    let p = e.sheet().part_named(part).unwrap();
    let s = e.library().get(&p.symbol).unwrap();
    p.place(s.pins.iter().find(|p| p.name == pin).unwrap_or_else(|| panic!("{:?}", s.pins)).at)
}
fn line(e: &mut Editor, start: &str) -> String {
    e.netlist().text.lines().find(|l| l.starts_with(start)).unwrap().into()
}

#[test]
fn names_of_vectors() {
    assert_eq!(vector(" q[1:3] ").unwrap(), ["q[1]", "q[2]", "q[3]"]);
    assert_eq!(vector("a.b[1:0]").unwrap(), ["a.b[1]", "a.b[0]"]);
    for no in ["q", "q[1]", "q[2:2]", "[3:0]", "q[-1:0]", "q[999:0]", "q[a:0]", "q[3:0]x"] {
        assert_eq!(vector(no), None, "{no}");
    }
    assert_eq!(number(&[5., 0., 0., 0., 5., 0.1, 4.9, 0.], 5.), "0x8A");
    assert_eq!((number(&[3.3, 0., 3.3, 0., 1.6], 3.3), number(&[5.], 5.)), ("0x1x".to_string(), "0x1".to_string()));
}

#[test]
fn one_wire_carries_a_vector() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    assert_eq!(line(&mut e, "N1 "), "N1 clk N1_q_3_ N1_q_2_ N1_q_1_ N1_q_0_ N1_model");
    assert_eq!(line(&mut e, "N2 ").split(' ').collect::<Vec<_>>()[1..5], ["N1_q_3_", "N1_q_2_", "N1_q_1_", "N1_q_0_"], "a bus without a name joins nothing by name");
}

#[test]
fn bits_leave_a_bus_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    let on = at(&e, "N1", "q[3:0]");
    e.place_label(LabelKind::Net, "q[3:0]", pt(on.x + 2, on.y), 0);
    let bits = "q_3_ q_2_ q_1_ q_0_";
    assert_eq!(line(&mut e, "N1 "), format!("N1 clk {bits} N1_model"));
    assert!(line(&mut e, "N2 ").starts_with(&format!("N2 {bits} ")));
    assert_eq!((line(&mut e, "R1 "), line(&mut e, "R2 ")), ("R1 q_2_ 0 10k".to_string(), "R2 q_0_ 0 10k".to_string()));
    let found: Vec<_> = e.findings().iter().filter(|f| f.severity == Severity::Error).cloned().collect();
    assert_eq!(found, []);

    let mut job = Job::new(e.netlist().text.clone(), dir.path());
    job.analyses = vec![Analysis::parse(".tran 10n 7u").unwrap()];
    let r = crate::spice::Ohmic.run(&job, &|_| {}, &Stop::default()).unwrap();
    assert_eq!(r.problems, []);
    let p = r.plot(PlotKind::Tran).unwrap();
    let time = p.axis.as_ref().unwrap().data.magnitudes();
    let after = |t: f64| ["q_3_", "q_2_", "q_1_", "q_0_"].map(|n| p.vector(&format!("v({n})")).unwrap().data.real(time.partition_point(|x| *x < t)).unwrap());
    assert_eq!([0.5e-6, 3.8e-6, 6.8e-6].map(|t| number(&after(t), 5.)), ["0x0", "0x3", "0x6"]);

    // The drawing shows it thick, and an older Solder must not open the file.
    let drawn = draw::sheet(e.sheet(), e.library());
    let thick = |f: &dyn Fn(u32) -> bool| drawn.iter().filter(|d| d.ink == draw::Ink::Bus && f(d.id)).count();
    assert_eq!((thick(&|id| e.sheet().wire(id).is_some()), thick(&|id| e.sheet().part(id).is_some())), (e.sheet().wires.len(), 3), "with a lead for each bus pin");
    let text = e.schematic().to_text();
    assert!(text.contains("\"solder_schematic\": 4"));
    assert_eq!(netlist(&Schematic::from_text(&text).unwrap()).text, e.netlist().text);

    // From a bit to its bus and back.
    let c = e.connections();
    let bus = c.nets.iter().position(|n| !n.bits.is_empty()).unwrap();
    let bit = c.nets.iter().position(|n| n.name == "q_2_").unwrap();
    assert!(c.with(bus).contains(&bit) && c.with(bit).contains(&bus));
    e.select_net(on);
    let marked = e.selected_text();
    assert_eq!(marked.len(), 4 + 4 + 2, "{marked:?}");
}

#[test]
fn a_plain_name_and_a_part_of_a_bus() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    let on = at(&e, "N1", "q[3:0]");
    let name = e.place_label(LabelKind::Net, "data", on, 0);
    assert_eq!(line(&mut e, "N1 "), "N1 clk data_3_ data_2_ data_1_ data_0_ N1_model");
    let c = e.connections();
    assert_eq!(c.at(e.sheet(), e.library(), on).map(|n| c.nets[n].name.as_str()), Some("data[3:0]"));
    // Two bits of it on a bus of their own, and a bit of that on a wire.
    e.set_text(name, "q[3:0]");
    e.wire(&[pt(0, 40), pt(10, 40)]);
    e.place_label(LabelKind::Net, "q[2:1]", pt(0, 40), 0);
    e.place_label(LabelKind::Net, "low[1:0]", pt(10, 40), 0);
    let part = e.new_part("resistor").unwrap();
    e.place(Part { at: pt(30, 42), ..part });
    e.place_label(LabelKind::Net, "low[0]", pt(30, 40), 0);
    assert_eq!(line(&mut e, "R3 ").split(' ').nth(1), line(&mut e, "N1 ").split(' ').nth(4), "{}", e.netlist().text);
}

#[test]
fn the_width_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    let on = at(&e, "N1", "q[3:0]");
    let before = e.schematic().clone();
    let said = |e: &mut Editor| e.findings().iter().filter(|f| f.rule == check::Rule::BusWidth).map(|f| f.message.clone()).collect::<Vec<_>>();
    for (name, says) in [("q[7:0]", "but q[7:0] has 8"), ("q[2]", "is for one bit"), ("0", "Ground is one wire")] {
        e.edit(|s| *s = (*before).clone());
        assert_eq!(said(&mut e), [] as [String; 0]);
        e.place_label(LabelKind::Net, name, on, 0);
        let all = said(&mut e);
        assert!(all.iter().any(|m| m.contains(says)), "{all:?}");
        assert!(!e.netlist().text.is_empty());
    }
    e.edit(|s| *s = (*before).clone());
    let part = e.new_part("resistor").unwrap();
    e.place(Part { at: pt(on.x + 3, on.y + 2), ..part });
    assert_eq!(said(&mut e), ["Pin 1 of R3 takes one wire, but N1_q[3:0] has 4. Give the pin a wire of its own, and name that after the bit it needs, such as N1_q[3]"]);
}

#[test]
fn sheets_have_buses_as_ports() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    e.edit(|s| s.sheets.push(Sheet::named("load")));
    e.open_sheet(1);
    for i in 0..2 {
        let part = e.new_part("resistor").unwrap();
        e.place(Part { at: pt(10 * i, 0), ..part });
        e.place_label(LabelKind::Net, &format!("in[{i}]"), pt(10 * i, -2), 0);
        e.place_label(LabelKind::Ground, "", pt(10 * i, 2), 0);
    }
    e.wire(&[pt(0, 10), pt(8, 10)]);
    e.place_label(LabelKind::Input, "in[1:0]", pt(0, 10), 2);
    e.open_sheet(0);
    let part = e.new_part("sheet:load").unwrap();
    e.place(Part { at: pt(40, 20), ..part });
    let pin = at(&e, "X1", "in[1:0]");
    e.place_label(LabelKind::Net, "q[1:0]", pin, 0);
    e.place_label(LabelKind::Net, "q[3:0]", at(&e, "N1", "q[3:0]"), 0);
    let text = e.netlist().text.clone();
    assert!(text.contains(".subckt load in_1_ in_0_\n") && text.contains("\nX1 q_1_ q_0_ load\n"), "{text}");
    assert!(text.contains(" in_0_ 0 1k") && text.contains(" in_1_ 0 1k"), "{text}");
    let wrong: Vec<_> = e.findings().iter().filter(|f| f.severity == Severity::Error).cloned().collect();
    assert_eq!(wrong, []);
}

/// Elements with their nets, in any order.
fn elements(s: &Schematic) -> std::collections::BTreeSet<String> {
    netlist(s).text.lines().filter(|l| !l.starts_with(['*', '.'])).map(String::from).collect()
}

#[test]
fn kicad_gets_a_pin_for_each_bit() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    let q = at(&e, "N1", "q[3:0]");
    e.place_label(LabelKind::Net, "q[3:0]", q, 0);
    // A wire at a single pin of it, and one that the taller part would touch.
    let clk = at(&e, "N1", "clk");
    e.wire(&[clk, pt(clk.x - 6, clk.y)]);
    e.edit(|s| s.sheets.push(Sheet::named("load")));
    e.open_sheet(1);
    let part = e.new_part("resistor").unwrap();
    e.place(part);
    e.place_label(LabelKind::Net, "in[0]", pt(0, -2), 0);
    e.wire(&[pt(0, 10), pt(8, 10)]);
    e.place_label(LabelKind::Input, "in[1:0]", pt(0, 10), 2);
    e.open_sheet(0);
    let part = e.new_part("sheet:load").unwrap();
    e.place(Part { at: pt(40, 20), ..part });
    e.place_label(LabelKind::Net, "q[1:0]", at(&e, "X1", "in[1:0]"), 0);
    for crowded in [false, true] {
        if crowded {
            let part = e.new_part("capacitor").unwrap();
            e.place(Part { at: pt(q.x, q.y + 4), ..part });
        }
        let flat = flatten::without_buses(e.schematic()).into_owned();
        assert_eq!(elements(&flat), elements(e.schematic()));
        let library = Library::of(&flat);
        assert!(flat.sheets.iter().all(|s| nets::connections(s, &library).nets.iter().all(|n| n.bits.is_empty())));
        let files = kicad::files(e.schematic(), "x");
        assert!(files.len() == 2 && files[0].1.contains("(name \"q[3]\"") && !files[0].1.contains("q[3:0]"));
    }
    let plain = (examples::by_slug("amplifier").unwrap().build)();
    assert!(matches!(flatten::without_buses(&plain), std::borrow::Cow::Borrowed(_)));
}

#[test]
fn a_module_changes_between_bits_and_buses() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = counter(dir.path());
    let id = e.sheet().part_named("N1").unwrap().id;
    let pins = |e: &Editor| { let p = e.sheet().part(id).unwrap(); (p.symbol.clone(), e.library().get(&p.symbol).unwrap().pins.len(), p.params.len()) };
    assert_eq!(pins(&e), ("bus:counter".into(), 2, 0));
    let field = e.library().get("bus:counter").unwrap().field(VECTORS).unwrap().clone();
    let symbols::FieldKind::Choice(ways) = field.kind else { panic!() };
    e.set(id, VECTORS, ways[0].1);
    assert_eq!(pins(&e), ("va:counter".into(), 5, 0));
    e.set(id, VECTORS, "");
    e.set(id, VECTORS, ways[1].1);
    assert_eq!(pins(&e).0, format!("{BUSES}counter"));
    assert_eq!(e.library().own().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["va:counter", "bus:counter", "va:half", "bus:half"]);
    let caption = |id: &str| e.library().get(id).unwrap().caption(&Part::default());
    assert_eq!((caption("bus:counter"), caption("va:counter")), ("counter".into(), "counter".into()));
    // Without vectors there is nothing to choose.
    let s = Schematic { symbols: vec![Imported { name: "x".into(), pins: vec!["a[1]".into(), "b[0]".into()], params: Vec::new(), file: String::new(), module: true, places: Vec::new(), body: None }], ..Schematic::default() };
    let l = Library::of(&s);
    assert!(l.get("bus:x").is_none() && l.get("va:x").unwrap().fields.is_empty());
    assert!(nets::bus_wires(&s.sheets[0], &l).is_empty());
}
