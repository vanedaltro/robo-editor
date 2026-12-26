use super::super::quick::choices;
use super::*;
use solder_core::schematic::{Schematic, examples};

/// A canvas where a grid unit is 10 pixels and starts at the corner.
fn stage(s: Schematic) -> Stage {
    let mut stage = Stage::new(Editor::new(s));
    stage.size = (800., 600.);
    stage.camera.zoom = 10.;
    stage.camera.pan = (0., 0.);
    stage
}
fn px(x: f32, y: f32) -> P {
    (x * 10., y * 10.)
}
fn click(s: &mut Stage, at: P) -> Act {
    s.moved(at);
    let act = s.press(at, false, false);
    if act != Act::None { act } else { s.release(at) }
}
fn drag(s: &mut Stage, from: P, to: P) -> Act {
    s.moved(from);
    s.press(from, false, false);
    s.moved(((from.0 + to.0) / 2., (from.1 + to.1) / 2.));
    s.moved(to);
    s.release(to)
}
fn add(s: &mut Stage, typed: &str, x: f32, y: f32) {
    let c = choices(s.ed.library(), typed).remove(0);
    assert!(s.take(&c.thing));
    click(s, px(x, y));
}

#[test]
fn a_divider_is_drawn_wired_and_simulated_as_text() {
    let mut s = stage(Schematic::default());
    add(&mut s, "9V", 10., 10.);
    add(&mut s, "10k", 20., 5.);
    add(&mut s, "4k7", 20., 15.);
    for (x, y) in [(10., 12.), (20., 17.)] {
        add(&mut s, "gnd", x, y);
    }
    // From pin to pin with a drag, and with two clicks.
    drag(&mut s, px(10., 8.), px(20., 3.));
    assert!(matches!(s.tool, Tool::Select));
    click(&mut s, px(20., 7.));
    assert!(matches!(s.tool, Tool::Wiring(_)));
    s.moved(px(20., 11.));
    click(&mut s, px(20., 13.));
    assert!(matches!(s.tool, Tool::Select));
    let text = s.ed.netlist().text.clone();
    assert!(text.contains("V1 V1_p 0 DC 9") && text.contains("R1 V1_p R1_2 10k") && text.contains("R2 R1_2 0 4.7k"), "{text}");
    assert!(s.ed.findings().iter().all(|f| f.severity != solder_core::pins::Severity::Error), "{:?}", s.ed.findings());
}

#[test]
fn a_wire_can_have_corners_and_be_bent_or_given_up() {
    let mut s = stage(Schematic::default());
    s.wire_key();
    assert!(matches!(s.tool, Tool::Wire));
    click(&mut s, px(5., 5.));
    s.moved(px(15., 12.));
    let bend = |s: &Stage| match &s.tool { Tool::Wiring(w) => w.shown.clone(), _ => panic!("no wire") };
    let before = bend(&s);
    assert!(s.flip_wire());
    let after = bend(&s);
    assert_eq!((before[0], before.last()), (after[0], after.last()));
    assert_ne!(before, after);
    // A click on nothing fixes a corner.
    click(&mut s, px(15., 12.));
    s.moved(px(25., 20.));
    assert!(bend(&s).contains(&pt(15, 12)));
    s.double(px(25., 20.));
    assert!(!s.ed.sheet().wires.is_empty() && matches!(s.tool, Tool::Select));
    let n = s.ed.sheet().wires.len();
    s.wire_key();
    click(&mut s, px(40., 40.));
    s.moved(px(45., 45.));
    s.cancel();
    assert!(matches!(s.tool, Tool::Select));
    assert_eq!(s.ed.sheet().wires.len(), n);
}

#[test]
fn dragging_a_part_takes_its_wires_along_as_one_step() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    let before = s.ed.netlist().text.clone();
    let c1 = s.ed.sheet().part_named("C1").unwrap().at;
    drag(&mut s, px(c1.x as f32, c1.y as f32), px(c1.x as f32 + 3., c1.y as f32 + 4.));
    assert_eq!(s.ed.sheet().part_named("C1").unwrap().at, pt(c1.x + 3, c1.y + 4));
    assert_eq!(s.ed.netlist().text, before, "the circuit is the same");
    assert!(s.undo());
    assert_eq!(s.ed.sheet().part_named("C1").unwrap().at, c1);
    assert!(!s.ed.can_undo());
    // A small shake of the hand is a click.
    s.press(px(c1.x as f32, c1.y as f32), false, false);
    s.moved((c1.x as f32 * 10. + 3., c1.y as f32 * 10.));
    s.release((c1.x as f32 * 10. + 3., c1.y as f32 * 10.));
    assert_eq!(s.ed.selection.len(), 1);
    assert!(!s.ed.can_undo());
}

#[test]
fn the_direction_of_a_box_says_what_it_takes() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    let r1 = s.ed.sheet().part_named("R1").unwrap().id;
    // R1 lies from 4 to 8 on the row 0.
    drag(&mut s, px(3.4, -2.), px(6., 2.));
    assert!(!s.ed.selection.contains(&r1), "only half of it is inside");
    drag(&mut s, px(6., 2.), px(3.4, -2.));
    assert!(s.ed.selection.contains(&r1), "touching is enough to the left");
    s.cancel();
    assert!(s.ed.selection.is_empty());
}

#[test]
fn double_clicks_edit_what_is_there() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    let r1 = s.ed.sheet().part_named("R1").unwrap().id;
    let Act::Edit(spot) = s.double(px(6., 0.)) else { panic!("no value to edit") };
    assert_eq!((spot.id, spot.words, spot.text.as_str()), (r1, Words::Value, "1k"));
    s.typed(&spot, "4k7");
    assert!(s.ed.netlist().text.contains("R1 in out 4.7k"));
    // The name is above it.
    let name = s.spot(r1, Words::Name).unwrap();
    let Act::Edit(spot) = s.double(px(name.at.0 + 0.3, name.at.1)) else { panic!("no name to edit") };
    assert_eq!((spot.words, spot.text.as_str()), (Words::Name, "R1"));
    s.typed(&spot, "Rin");
    assert!(s.ed.sheet().part_named("Rin").is_some());
    s.typed(&spot, "  ");
    assert!(s.ed.sheet().part_named("Rin").is_some(), "a part keeps its name");
    // A net name that is made empty goes away.
    let label = s.ed.sheet().labels.iter().find(|l| l.text == "out").unwrap().id;
    let spot = s.spot(label, Words::Text).unwrap();
    s.typed(&spot, "");
    assert!(s.ed.sheet().label(label).is_none());
}

#[test]
fn ghosts_turn_repeat_and_go_into_a_wire() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    let c = choices(s.ed.library(), "22").remove(0);
    s.take(&c.thing);
    assert!(s.turn(false));
    s.moved(px(2., 5.));
    assert!(s.ghost().is_some());
    // With Shift the next one is there at once, with a name of its own.
    s.press(px(30., 30.), true, false);
    s.press(px(40., 30.), false, false);
    assert!(s.ed.sheet().part_named("R2").is_some() && s.ed.sheet().part_named("R3").is_some());
    assert!(matches!(s.tool, Tool::Select));
    assert_eq!(s.ed.sheet().part_named("R3").unwrap().turn, 1);
    s.idle();
    s.ed.selection.clear();
    assert!(!s.turn(false), "nothing to turn");
}

#[test]
fn alt_drags_a_copy() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    let at = s.ed.sheet().part_named("C1").unwrap().at;
    let from = px(at.x as f32, at.y as f32);
    s.press(from, false, true);
    s.moved((from.0 + 100., from.1 + 100.));
    s.release((from.0 + 100., from.1 + 100.));
    assert_eq!(s.ed.sheet().part_named("C1").unwrap().at, at);
    assert_eq!(s.ed.sheet().part_named("C2").unwrap().at, pt(at.x + 10, at.y + 10));
}

#[test]
fn a_copy_lies_beside_and_touches_nothing() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    let before = s.ed.netlist().text.clone();
    s.ed.select_all();
    s.duplicate();
    assert!(s.ed.joined.is_empty());
    assert_eq!(s.ed.sheet().parts.len(), 6);
    s.undo();
    assert_eq!(s.ed.netlist().text, before);
}

#[test]
fn a_smaller_canvas_still_shows_everything() {
    let mut s = stage((examples::by_slug("amplifier").unwrap().build)());
    s.size = (1000., 800.);
    s.fit();
    s.resized((1000., 300.));
    let near = s.camera;
    assert!(near.zoom < 20. && s.camera.sight(s.size).1 < 2.);
    // Who looks at a detail keeps it.
    s.camera.pan_by(5., 0.);
    let own = s.camera;
    s.resized((1000., 800.));
    assert_eq!(s.camera, own);
}

#[test]
fn sheets_are_entered_and_left() {
    let mut s = Schematic::default();
    let mut inner = Sheet::named("filter");
    inner.labels.push(Label { id: 1, kind: LabelKind::Input, text: "a".into(), at: pt(0, 0), turn: 2 });
    s.sheets.push(inner);
    let mut s = stage(s);
    s.take(&Thing::Part { symbol: "sheet:filter".into(), value: String::new(), params: Vec::new() });
    click(&mut s, px(20., 20.));
    let id = *s.ed.selection.first().unwrap();
    assert_eq!(s.double(px(20., 20.)), Act::Enter(id));
    assert!(s.enter(id));
    assert_eq!((s.ed.sheet_index(), s.path.len()), (1, 1));
    // Escape with nothing else to end leaves the sheet.
    s.cancel();
    assert_eq!((s.ed.sheet_index(), s.path.len()), (0, 0));
    assert!(s.ed.selection.contains(&id));
}

#[test]
fn the_pointer_knows_what_it_is_on() {
    let mut s = stage((examples::by_slug("rc-low-pass").unwrap().build)());
    s.moved(px(2., 0.));
    let net = s.hover_net().unwrap();
    assert_eq!(s.ed.netlist().net_name(0, net), "in");
    let hit = s.hover.unwrap();
    assert_eq!(s.called(hit).unwrap(), "Net in");
    s.moved(px(4., 0.));
    let hit = s.hover.unwrap();
    let called = s.called(hit).unwrap();
    assert!(called.starts_with("R1 pin ") && called.ends_with(", net in"), "{called}");
    s.tool = Tool::Probe;
    assert!(matches!(click(&mut s, px(2., 0.)), Act::Plot { against: false, .. }));
}

#[test]
fn a_wire_catches_what_is_near_it() {
    let mut s = stage(Schematic::default());
    add(&mut s, "10k", 20., 10.);
    add(&mut s, "10k", 40., 10.);
    s.idle();
    s.ed.selection.clear();
    // Pins at 8 and 12. The start and the end may both miss by a little.
    drag(&mut s, px(20.6, 11.3), px(39.4, 8.6));
    let c = s.ed.connections();
    let id = |s: &Stage, n: &str| s.ed.sheet().part_named(n).unwrap().id;
    let (r1, r2) = (id(&s, "R1"), id(&s, "R2"));
    let same = |c: &solder_core::schematic::Connections| (0..2).any(|a| (0..2).any(|b| c.of_pin[&(r1, a)] == c.of_pin[&(r2, b)]));
    assert!(same(&c), "{:?}", s.ed.sheet().wires);
    // On the body it goes to the nearest pin.
    s.undo();
    drag(&mut s, px(20., 12.), px(40., 9.5));
    assert!(same(&s.ed.connections()));
    // A corner can still be right beside a pin.
    s.start_wire(pt(0, 0));
    s.moved(px(19., 8.));
    let Tool::Wiring(way) = &s.tool else { panic!() };
    assert_eq!(way.end(), pt(19, 8));
}

#[test]
fn a_junction_is_placed_and_wired_from() {
    let mut s = stage(Schematic::default());
    s.ed.wire(&[pt(5, 5), pt(25, 5)]);
    s.ed.wire(&[pt(20, 0), pt(20, 10)]);
    s.moved(px(10.1, 5.3));
    s.junction_key();
    assert!(s.ed.sheet().junction(pt(10, 5)).is_some() && matches!(s.tool, Tool::Select));
    drag(&mut s, px(10., 5.), px(10., 15.));
    assert_eq!(s.ed.connections().nets.len(), 2);
    assert!(s.ed.sheet().wires.iter().any(|w| w.touches(pt(10, 14))));
    // The tool stays for several, and says why when there is no wire.
    s.mouse = None;
    s.junction_key();
    assert!(matches!(s.tool, Tool::Junction));
    assert!(matches!(click(&mut s, px(20., 5.)), Act::Say(_)));
    assert_eq!(s.ed.connections().nets.len(), 1);
    assert!(matches!(click(&mut s, px(50., 50.)), Act::Say(_)));
    s.cancel();
    assert!(matches!(s.tool, Tool::Select));
}

#[test]
fn the_wire_tool_goes_on_and_loose_ends_too() {
    let mut s = stage(Schematic::default());
    s.ed.wire(&[pt(5, 5), pt(15, 5)]);
    s.ed.wire(&[pt(5, 20), pt(15, 20)]);
    s.ed.selection.clear();
    s.mouse = None;
    s.wire_key();
    click(&mut s, px(8., 5.));
    s.moved(px(8., 20.));
    assert!(s.target().is_some());
    click(&mut s, px(8., 20.));
    assert!(matches!(s.tool, Tool::Wire), "ready for the next one");
    s.cancel();
    drag(&mut s, px(15., 5.), px(25., 9.));
    assert!(s.ed.sheet().wires.iter().any(|w| w.touches(pt(25, 9))));
    assert_eq!(s.ed.connections().nets.len(), 1);
}
