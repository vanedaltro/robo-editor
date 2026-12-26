use super::*;
use crate::board::by_id;
use crate::circuit::End;
use crate::engine::{Frame, Pin};
use crate::pins::{Report, Severity};
use crate::solve::World;
use std::collections::BTreeMap;

const BOARD: &str = "esp32-devkit-v1";

fn part(text: &str) -> Own {
    let own = read("test", text, &[]);
    assert_eq!(own.problem, None);
    own
}

/// A part with some of its legs wired to the board.
fn wired(own: Own, wires: &[(&str, &str)]) -> (Circuit, u32) {
    let board = by_id(BOARD).unwrap();
    let mut c = Circuit::new(board);
    let id = c.add(Kind::Own(own), 40, 5);
    for (leg, pad) in wires {
        let end = |p: &Part, name: &str| End { part: p.id, terminal: p.terminal(name, board).unwrap_or_else(|| panic!("no {name}")) };
        let (a, b) = (end(c.part(id).unwrap(), leg), end(c.board_part().unwrap(), pad));
        c.connect(a, b, 0);
    }
    (c, id)
}

fn run(c: &Circuit, pins: &[(u8, Pin)], steps: usize) -> Frame {
    let mut w = World::new(c.clone(), by_id(BOARD).unwrap());
    let pins: BTreeMap<u8, Pin> = pins.iter().copied().collect();
    let mut f = Frame::default();
    for _ in 0..steps {
        f = w.step(&pins, 0.01).0;
    }
    f
}

#[test]
fn the_example_works_as_its_comments_say() {
    let own = part(EXAMPLE);
    assert_eq!((own.spec.name, own.names().join(" ").as_str()), ("Soil moisture sensor", "VCC GND AO"));
    let (mut c, id) = wired(own, &[("VCC", "3V3"), ("GND", "GND"), ("AO", "GPIO34")]);
    let f = run(&c, &[], 5);
    assert!((f.gpio[&34] - 3.0 * 0.7).abs() < 0.02, "{:?}", f.gpio[&34]);
    assert_eq!(f.reading(c.part(id).unwrap()).unwrap(), "40 % wet, 2.10 V");
    assert_eq!(f.alerts, []);
    c.part_mut(id).unwrap().set_dial(0, 100.);
    let f = run(&c, &[], 5);
    assert_eq!(f.reading(c.part(id).unwrap()).unwrap(), "100 % wet, 1.20 V");
    let (loose, id) = wired(own, &[("AO", "GPIO34")]);
    assert_eq!(run(&loose, &[], 5).reading(loose.part(id).unwrap()).unwrap(), "no power");
}

#[test]
fn wiring_is_checked_against_the_power_a_part_takes() {
    let own = part(&EXAMPLE.replace("most = 5.5", "most = 3.6"));
    let faults = |wires: &[(&str, &str)]| {
        let (c, id) = wired(own, wires);
        let all = crate::check::check(&c, by_id(BOARD).unwrap(), &Report::default());
        all.into_iter().filter(|f| f.part == id).map(|f| f.message).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(faults(&[]), "");
    assert_eq!(faults(&[("VCC", "3V3"), ("GND", "GND"), ("AO", "GPIO34")]), "");
    for (wires, part) in [
        (&[("AO", "GPIO34")][..], "no power. Wire VCC to a supply of 3 to 3.6 V"), (&[("VCC", "5V"), ("GND", "GND")], "VCC gets 5 V, and this part takes 3 to 3.6 V"),
        (&[("VCC", "GND"), ("GND", "3V3")], "swapped"), (&[("VCC", "GPIO4"), ("GND", "GND")], "GPIO4 powers this part"),
    ] {
        assert!(faults(wires).contains(part), "{wires:?}: {}", faults(wires));
    }
    let (c, id) = wired(own, &[("VCC", "5V"), ("GND", "GND")]);
    assert!(run(&c, &[], 3).alerts.iter().any(|a| a.0 == id && a.1.contains("5.0 V is too much for this part. It takes 3.6 V at most")));
}

/// A part with these elements between VCC, GND, IN and OUT, and one inner node.
fn with(elements: &str) -> Own {
    let nodes = if elements.contains("\"mid\"") { "nodes = [\"mid\"]" } else { "" };
    part(&format!("name = \"Test\"\nlegs = [\"VCC\", \"GND\", \"IN\", \"OUT\"]\n{nodes}\n{elements}"))
}
fn piece(kind: &str, legs: &[&str], more: &str) -> String {
    format!("[[element]]\nkind = \"{kind}\"\nlegs = {legs:?}\n{more}\n")
}

#[test]
fn every_element_does_what_its_name_says() {
    let up = piece("resistor", &["VCC", "OUT"], "ohms = 1000");
    let high = Pin::Drive { duty: 1., hz: 1000. };
    let low = Pin::Drive { duty: 0., hz: 1000. };
    let out = |elements: &str, input: Pin| {
        let (c, _) = wired(with(elements), &[("VCC", "3V3"), ("GND", "GND"), ("IN", "GPIO4"), ("OUT", "GPIO34")]);
        run(&c, &[(4, input)], 20).gpio[&34]
    };
    for (what, elements, input, volts) in [
        ("divider over an inner node", piece("resistor", &["VCC", "mid"], "ohms = 100") + &piece("resistor", &["mid", "OUT"], "ohms = 100") + &piece("resistor", &["OUT", "GND"], "ohms = 200"), low, 1.65),
        ("switch closed", up.clone() + &piece("switch", &["OUT", "GND"], "on = \"V(IN) > 1.5\"\nohms = 10"), high, 0.03),
        ("switch open", up.clone() + &piece("switch", &["OUT", "GND"], "on = \"V(IN) > 1.5\"\nohms = 10"), low, 3.3),
        ("diode", up.clone() + &piece("diode", &["OUT", "GND"], "volts = 2"), low, 1.95),
        ("current", up.clone() + &piece("current", &["OUT", "GND"], "amps = 0.001"), low, 2.3),
        ("npn", up.clone() + &piece("resistor", &["IN", "mid"], "ohms = 10k".replace("10k", "\"10k\"").as_str()) + &piece("npn", &["OUT", "mid", "GND"], ""), high, 0.05),
        ("nmos on", up.clone() + &piece("nmos", &["OUT", "IN", "GND"], "threshold = 1.5\nohms = 0.1"), high, 0.),
        ("nmos off", up.clone() + &piece("nmos", &["OUT", "IN", "GND"], "threshold = 1.5"), low, 3.3),
        ("pmos on", piece("resistor", &["OUT", "GND"], "ohms = 1000") + &piece("pmos", &["OUT", "IN", "VCC"], "threshold = 1.5\nohms = 0.1"), low, 3.3),
        ("pmos off", piece("resistor", &["OUT", "GND"], "ohms = 1000") + &piece("pmos", &["OUT", "IN", "VCC"], "threshold = 1.5"), high, 0.),
        ("voltage", piece("voltage", &["OUT", "GND"], "volts = \"V(IN) / 2\"\nohms = 100"), high, 1.65),
    ] {
        let v = out(&elements, input);
        assert!((v - volts).abs() < 0.1, "{what}: {v} instead of {volts}");
    }
}

#[test]
fn a_capacitor_inside_a_part_charges_in_its_time() {
    // 10 kΩ and 10 µF: a tenth of a second to 63 %.
    let own = with(&(piece("resistor", &["VCC", "OUT"], "ohms = 10000") + &piece("capacitor", &["OUT", "GND"], "microfarads = 10")));
    let (c, id) = wired(own, &[("VCC", "3V3"), ("GND", "GND"), ("OUT", "GPIO34")]);
    let v = run(&c, &[], 10).gpio[&34];
    assert!((v - 3.3 * 0.63).abs() < 0.15, "{v}");
    let f = run(&c, &[], 200);
    assert!((f.gpio[&34] - 3.3).abs() < 0.02);
    // The scope sees the same.
    let mut w = World::new(c, by_id(BOARD).unwrap());
    crate::engine::Engine::set_probes(&mut w, &[End { part: id, terminal: 3 }]);
    (0..10).for_each(|_| drop(w.step(&BTreeMap::new(), 0.01)));
    let seen = w.trace(&BTreeMap::new(), &[], 0.01);
    assert!(!seen.is_empty() && seen.iter().all(|r| r.volts[0].is_some()));
}

#[test]
fn warnings_come_when_their_formula_holds() {
    let own = part("name = \"T\"\nlegs = [\"IN\"]\n[[warning]]\nwhen = \"V(IN) > 2\"\nsay = \"IN has {V(IN):1} V.\"");
    let (c, id) = wired(own, &[("IN", "GPIO4")]);
    assert_eq!(run(&c, &[(4, Pin::Drive { duty: 1., hz: 1000. })], 20).alerts, [(id, "IN has 3.3 V.".to_string())]);
    assert_eq!(run(&c, &[(4, Pin::Drive { duty: 0., hz: 1000. })], 20).alerts, []);
}

#[test]
fn mistakes_have_their_line_and_a_reason() {
    let head = "name = \"T\"\nlegs = [\"A\", \"B\"]\n";
    for (text, line, why) in [
        ("legs = [\"A\"]".to_string(), 0, "this is missing: `name`"),
        ("name = \"T\"\nlegs = []".into(), 1, "1 to 64 legs"),
        ("name = \"T\"\nlegs = [\"A\",\n\"A\"]".into(), 2, "two legs are called A"),
        ("name = \"T\"\nlegs = [\"A\", { name = \"B\", at = [0, 0] }]".into(), 1, "same place"),
        ("name = \"T\"\nlegs = [{ name = \"B\", at = [2000000000, 0] }]".into(), 1, "more than 80 steps"),
        ("name = \"\"\nlegs = [\"A\"]".into(), 0, "the name is empty"),
        ("name = \"a\\u001b[2J\"\nlegs = [\"A\"]".into(), 0, "cannot be seen"),
        ("name = \"T\nlegs".into(), 1, ""),
        (format!("{head}colour = 1"), 2, "unknown field `colour`"),
        (format!("{head}{}", piece("spring", &["A", "B"], "")), 3, "no element called spring"),
        (format!("{head}{}", piece("resistor", &["A", "B"], "")), 2, "needs ohms"),
        (format!("{head}{}", piece("resistor", &["A", "B"], "ohms = 1\ngain = 2")), 6, "a resistor has no gain"),
        (format!("{head}{}", piece("resistor", &["A", "C"], "ohms = 1")), 4, "there is no leg C. There is: A, B"),
        (format!("{head}{}", piece("resistor", &["A", "A"], "ohms = 1")), 4, "both ends"),
        (format!("{head}{}", piece("resistor", &["A"], "ohms = 1")), 4, "the legs of a resistor are two legs"),
        (format!("{head}{}", piece("resistor", &["A", "B"], "ohms = \"Heat * 2\"")), 5, "nothing is called Heat"),
        (format!("{head}{}", piece("capacitor", &["A", "B"], "microfarads = -1")), 5, "a number from"),
        (format!("{head}[[dial]]\nname = \"min\"\nmin = 0\nmax = 1\nstart = 0"), 3, "cannot be the name of a dial"),
        (format!("{head}[[dial]]\nname = \"X\"\nmin = 2\nmax = 1\nstart = 0"), 2, "min below its max"),
        (format!("{head}[power]\nplus = \"A\"\nminus = \"A\"\nleast = 3\nmost = 5"), 2, "two different legs"),
        (format!("{head}[look]\ncolor = \"pinkish\""), 3, "not a colour"),
        (format!("{head}[[look.shape]]\nkind = \"box\"\nat = [1, 1]"), 4, "[left, top, right, bottom]"),
        (format!("{head}[[look.shape]]\nkind = \"star\""), 3, "no shape called star"),
    ] {
        let (at, said) = mistake("test", &text).unwrap_or_else(|| panic!("no mistake in {text}"));
        assert!(at == line && said.contains(why), "{text}\n-> line {at}: {said}");
    }
}

#[test]
fn wires_stay_on_their_legs_when_the_file_changes() {
    let root = tempfile::tempdir().unwrap();
    let (root, board) = (root.path(), by_id(BOARD).unwrap());
    let id = create(root, EXAMPLE, "soil").unwrap();
    assert_eq!((id.as_str(), create(root, EXAMPLE, "soil").unwrap().as_str()), ("soil", "soil-2"));
    std::fs::remove_file(root.join("parts/soil-2.toml")).unwrap();
    std::fs::write(root.join("parts/Not a part.toml"), "").unwrap();
    std::fs::write(root.join("parts/notes.txt"), "").unwrap();
    let own = Shelf::of(root).parts();
    assert_eq!(own.len(), 1);
    let (c, p) = wired(own[0], &[("VCC", "3V3"), ("GND", "GND"), ("AO", "GPIO34")]);
    c.save(root).unwrap();
    let text = std::fs::read_to_string(root.join("circuit.json")).unwrap();
    assert!(text.contains("\"own\": \"soil\""), "{text}");
    assert_eq!(Circuit::load(root, board).unwrap(), c);
    let ends = |c: &Circuit| {
        let p = c.part(p).unwrap();
        c.wires.iter().map(|w| p.terminal_name(w.a.terminal, board)).collect::<Vec<_>>().join(" ")
    };

    // Another order, and one leg more.
    std::fs::write(root.join("parts/soil.toml"), EXAMPLE.replace(r#"["VCC", "GND", "AO"]"#, r#"["AO", "DO", "GND", "VCC"]"#)).unwrap();
    let moved = Circuit::load(root, board).unwrap();
    assert_eq!(ends(&moved), "VCC GND AO");
    // While the file has a mistake or is gone, everything stays and says why.
    std::fs::write(root.join("parts/soil.toml"), "name = ").unwrap();
    let mut broken = moved.clone();
    assert_eq!(broken.fit(&Shelf::of(root)), 0);
    assert_eq!(ends(&broken), "VCC GND AO");
    let faults = |c: &Circuit| crate::check::check(c, board, &Report::default()).into_iter().filter(|f| f.part == p && f.severity == Severity::Error).map(|f| f.message).collect::<String>();
    assert!(faults(&broken).starts_with("parts/soil.toml cannot be used. Line 1: "), "{}", faults(&broken));
    run(&broken, &[], 2);
    std::fs::remove_file(root.join("parts/soil.toml")).unwrap();
    let gone = Circuit::load(root, board).unwrap();
    assert_eq!(ends(&gone), "VCC GND AO");
    assert!(faults(&gone).contains("parts/soil.toml is missing"));
    gone.save(root).unwrap();
    // And it all comes back with the file. A leg that is gone for good takes its wire along.
    std::fs::write(root.join("parts/soil.toml"), EXAMPLE).unwrap();
    let back = Circuit::load(root, board).unwrap();
    assert_eq!(ends(&back), "VCC GND AO");
    assert_eq!(faults(&back), "");
    let mut less = back.clone();
    assert_eq!(less.fit(&Shelf::default().with("soil", Some("name = \"T\"\nlegs = [\"GND\"]"))), 2);
    assert_eq!(ends(&less), "GND");
}

#[test]
fn names_cannot_leave_the_folder() {
    for id in ["", "../x", "a/b", "A", "a.b", "a b", "-a", "a\n", &"a".repeat(41)] {
        assert!(!is_id(id), "{id:?}");
        let json = serde_json::json!({"parts": [{"id": 1, "kind": {"own": id}, "x": 0, "y": 0}], "wires": []});
        assert!(serde_json::from_value::<Circuit>(json).is_err(), "{id:?}");
    }
    assert_eq!(id_of(Path::new("parts/soil.toml")).as_deref(), Some("soil"));
    for path in ["soil.toml", "parts/x/soil.toml", "parts/soil.txt", "../parts/soil.toml", "parts/Soil.toml"] {
        assert_eq!(id_of(Path::new(path)), None, "{path}");
    }
}

#[test]
fn the_same_file_is_kept_once() {
    let (a, b) = (read("one", EXAMPLE, &[]), read("one", EXAMPLE, &[]));
    assert_eq!(a, b);
    assert_ne!(a, read("two", EXAMPLE, &[]));
    assert_eq!(a.spec.kind, Kind::Own(a));
    assert_eq!(Kind::Own(a).spec().name, "Soil moisture sensor");
}

/// The parts in `examples/parts`, which the documentation shows.
#[test]
fn every_example_can_be_used() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/parts");
    let mut count = 0;
    for f in std::fs::read_dir(folder).unwrap() {
        let f = f.unwrap().path();
        let id = f.file_stem().unwrap().to_str().unwrap().to_string();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(is_id(&id), "{id}");
        assert_eq!(mistake(&id, &text).map(|(l, m)| format!("{id}:{}: {m}", l + 1)), None);
        count += 1;
    }
    assert!(count >= 10);
}

/// A part on the bus of the board, stepped as the simulator does it.
struct Live {
    c: Circuit,
    id: u32,
    world: World,
    i2c: crate::i2c::Bus,
    frame: Frame,
}

impl Live {
    fn new(own: Own, wires: &[(&str, &str)]) -> Self {
        let (c, id) = wired(own, wires);
        let board = by_id(BOARD).unwrap();
        Self { id, world: World::new(c.clone(), board), i2c: crate::i2c::Bus::new(&c, board), frame: Frame::default(), c }
    }
    fn on_bus(own: Own) -> Self {
        let mut l = Self::new(own, &[("VCC", "3V3"), ("GND", "GND"), ("SDA", "GPIO21"), ("SCL", "GPIO22")]);
        l.run(5);
        l
    }
    fn run(&mut self, steps: usize) -> &mut Self {
        for _ in 0..steps {
            self.frame = self.world.step(&BTreeMap::from([(21, Pin::PullUp), (22, Pin::PullUp)]), 0.01).0;
            self.i2c.follow(&mut self.frame, 0.01);
            crate::engine::Engine::set_registers(&mut self.world, self.i2c.registers());
        }
        self
    }
    fn say(&mut self, data: &[u8], want: usize) -> Option<Vec<u8>> {
        let (r, bytes) = self.i2c.transfer(21, 22, 0x40, data, want);
        (r == crate::i2c::OK).then_some(bytes)
    }
    fn reading(&self) -> String {
        self.frame.reading(self.c.part(self.id).unwrap()).unwrap()
    }
    fn alerts(&self) -> String {
        self.frame.alerts.iter().map(|a| a.1.as_str()).collect::<Vec<_>>().join(" ")
    }
}

const HEAD: &str = "name = \"Chip\"\nlegs = [\"VCC\", \"GND\", \"SDA\", \"SCL\", \"X\"]\n[power]\nplus = \"VCC\"\nminus = \"GND\"\nleast = 2\nmost = 4\n[i2c]\naddress = 0x40\n";

fn chip(rest: &str) -> Own {
    part(&(HEAD.to_string() + rest))
}

#[test]
fn registers_are_read_and_written_as_their_file_says() {
    let mut l = Live::on_bus(chip("[[i2c.register]]\nat = 0\nname = \"Who\"\nvalue = 0x5A\n[[i2c.register]]\nat = 1\nname = \"Set\"\nstart = 7\n\
        [[i2c.register]]\nat = 2\nname = \"Twice\"\nbits = 16\nvalue = \"-2 * Set\"\n[[i2c.register]]\nat = 4\nname = \"Small\"\nbits = 24\norder = \"little\"\nstart = 0x010203\n"));
    // One after the other from the chosen one, with zeros where there is nothing.
    assert_eq!(l.say(&[0], 8).unwrap(), [0x5a, 7, 0xff, 0xf2, 3, 2, 1, 0]);
    assert_eq!(l.say(&[1, 9], 0), Some(vec![]));
    assert_eq!(l.say(&[1], 3).unwrap(), [9, 0xff, 0xee]);
    // The rest goes on where the last read ended, and what is worked out cannot be written.
    assert_eq!(l.say(&[], 1).unwrap(), [3]);
    l.say(&[0, 1, 2, 3], 0);
    assert_eq!(l.say(&[0], 3).unwrap(), [0x5a, 2, 0xff]);
    assert!(!l.run(1).alerts().contains("register"));
    l.say(&[0x33], 1);
    assert!(l.run(1).alerts().contains("reads register 0x33"), "{}", l.alerts());
    assert_eq!(l.i2c.transfer(21, 22, 0x41, &[], 0).0, crate::i2c::NO_ANSWER);
}

#[test]
fn a_whole_register_at_each_address_repeats_and_does_not_run_on() {
    let mut l = Live::on_bus(chip("addressing = \"register\"\nmask = 0x0F\n[[i2c.register]]\nat = 0\nname = \"A\"\nbits = 16\nstart = 0x1234\n[[i2c.register]]\nat = 1\nname = \"B\"\nbits = 16\nstart = -2\n"));
    assert_eq!(l.say(&[0], 4).unwrap(), [0x12, 0x34, 0x12, 0x34]);
    assert_eq!(l.say(&[0xF1, 0xab, 0xcd], 2).unwrap(), [0xab, 0xcd]);
    assert_eq!(l.say(&[], 2).unwrap(), [0xab, 0xcd]);
}

#[test]
fn commands_answer_after_their_time_with_checksums() {
    let mut l = Live::on_bus(chip("[[i2c.command]]\nbytes = [0x24, 0]\nwait = 20\nanswer = [{ bits = 16, value = 0xBEEF }, { crc = \"last\" }, { bits = 4, value = 1 }, { bits = 12, value = 0x234 }, { crc = \"last\" }]\n\
        [[i2c.command]]\nbytes = [0x24]\nanswer = [{ value = 1 }]\n"));
    assert_eq!(l.say(&[0x24], 1).unwrap(), [1]);
    assert_eq!(l.say(&[0x24, 0], 0), Some(vec![]));
    assert_eq!(l.say(&[], 6), None, "still measuring");
    l.run(4);
    assert_eq!(l.say(&[], 7).unwrap()[..5], [0xbe, 0xef, 0x92, 0x12, 0x34]);
}

#[test]
fn an_address_can_come_from_a_leg() {
    let own = part(&(HEAD.replace("0x40", "\"if(V(X) > 2, 0x41, 0x40)\"") + "pullup = 4700\n[[i2c.register]]\nat = 0\nname = \"A\"\nstart = 0\n"));
    for (to, address) in [("3V3", 0x41), ("GND", 0x40)] {
        let mut l = Live::new(own, &[("VCC", "3V3"), ("GND", "GND"), ("SDA", "GPIO21"), ("SCL", "GPIO22"), ("X", to)]);
        l.run(3);
        let found: Vec<u8> = (1..127).filter(|a| l.i2c.transfer(21, 22, *a, &[], 0).0 == crate::i2c::OK).collect();
        assert_eq!(found, [address]);
    }
}

fn coded(sets: &str, code: &str) -> Own {
    chip(&format!("[code]\nsets = [{sets}]\ntext = '''\n{code}\n'''\n"))
}

#[test]
fn code_in_a_part_talks_and_moves_things() {
    let own = part(&(HEAD.replace("legs =", "reading = \"{Count:0} {Up:1}\"\nlegs =") + "[[dial]]\nname = \"Gain\"\nmin = 0\nmax = 9\nstart = 3\n[[element]]\nkind = \"voltage\"\nlegs = [\"X\", \"GND\"]\nvolts = Up\n[code]\nsets = [\"Count\", \"Up\"]\ntext = '''\n\
        uint8_t last[4];\nvoid step(double seconds) { Count += seconds * 100; Up = V(\"VCC\", \"GND\") / Gain; }\n\
        void received(const uint8_t *data, int count) { for (int i = 0; i < 4; i++) last[i] = i < count ? data[i] : 0; }\n\
        int requested(uint8_t *data, int most) { for (int i = 0; i < 4; i++) data[i] = last[3 - i]; return 4; }\n'''\n").replace("volts = Up", "volts = \"Up\""));
    let mut l = Live::on_bus(own);
    assert_eq!(l.say(&[1, 2, 3, 4], 5).unwrap(), [4, 3, 2, 1, 0xff]);
    assert_eq!(l.say(&[9], 4).unwrap(), [0, 0, 0, 9]);
    l.run(5);
    assert_eq!(l.reading(), "10 1.1");
    assert!((l.frame.own[&l.id].volts[4] - 1.1).abs() < 0.02, "{:?}", l.frame.own[&l.id]);
    assert_eq!(l.alerts(), "");
}

#[test]
fn harmful_code_only_harms_its_own_part() {
    let start = std::time::Instant::now();
    let empty = "int requested(uint8_t *d, int n) { return 1; }\n";
    for (code, why) in [
        ("void step(double s) { while (true) {} }", "too slow"), ("void step(double s) { step(s); }", "stopped"), ("void step(double s) { int *p = (int *)12345678; *p = 1; }", "stopped"),
        ("void step(double s) { while (true) malloc(1000); }", "too slow"), ("void step(double s) { char *p = new char[100000000]; p[0] = 1; }", "stopped"),
        ("int z; void step(double s) { Speed = 1 / z; }", "Line 14 of parts/test.toml"), ("void step(double s) { V(\"nowhere\"); }", "there is no leg nowhere"),
        ("char t[200000]; void step(double s) { while (true) memset(t, 1, sizeof t); }", "too slow"), ("char t[60000]; void step(double s) { memset(t, 65, 59999); while (true) strstr(t, \"AAAAAAAAAAAAAAAAAAAAB\"); }", "too slow"),
        ("void step(double s) { abort(); }", "stopped"), ("void step(double s) { char b[64]; while (true) snprintf(b, 60, \"%5000000d %f\", 1, 1e300); }", "too slow"),
    ] {
        let one = std::time::Instant::now();
        let mut l = Live::on_bus(coded("\"Speed\"", &(empty.to_string() + code)));
        l.run(20);
        assert!(l.alerts().contains(why), "{code}: {}", l.alerts());
        assert!(one.elapsed().as_secs_f64() < 3., "{code} took {:?}", one.elapsed());
    }
    for call in ["atoi(b)", "atof(b)", "strtol(b, 0, 10)", "strtoul(b, 0, 16)", "strtod(b, 0)", "free(malloc(400000))"] {
        let one = std::time::Instant::now();
        let mut l = Live::on_bus(coded("\"Speed\"", &format!("{empty}char *b; void start() {{ b = (char *)malloc(200000); memset(b, '1', 199999); b[199999] = 0; void *old = 0; for (int i = 0; i < 4000; i++) {{ void *n = malloc(16); free(old); old = n; }} }} void step(double s) {{ for (;;) {call}; }}")));
        l.run(30);
        assert!(one.elapsed().as_secs_f64() < 5., "{call} took {:?}", one.elapsed());
    }
    // Numbers that are none do not get into the circuit.
    let mut l = Live::on_bus(coded("\"Speed\"", "void step(double s) { Speed = NAN; }\nint requested(uint8_t *d, int n) { return 1000000; }"));
    l.run(3);
    assert_eq!(l.frame.own[&l.id].registers, [0.]);
    l.say(&[], 3);
    println!("{:?}", start.elapsed());
}

#[test]
fn mistakes_in_code_and_registers_are_found_with_their_line() {
    let wrong = |rest: &str| {
        let (line, why) = mistake("test", &(HEAD.to_string() + rest)).unwrap_or_else(|| panic!("no mistake in {rest}"));
        format!("{}: {why}", (line + 1) as i64 - HEAD.lines().count() as i64)
    };
    for (rest, why) in [
        ("[code]\ntext = '''\nvoid step(double s) {}\nint requested(uint8_t *d, int n) { return x; }\n'''", "4: in the code, "),
        ("[code]\ntext = '''\n#include <Arduino.h>\nint requested(uint8_t *d, int n) { return 0; }\n'''", "3: in the code, "),
        ("[code]\ntext = '''\n#include \"/etc/passwd\"\nint requested(uint8_t *d, int n) { return 0; }\n'''", "3: in the code, "),
        ("[code]\ntext = '''\nvoid step(double s) {}\n'''", "2: [i2c] has no registers"),
        ("[code]\ntext = '''\n[[restart]] void boom();\nint requested(uint8_t *d, int n) { boom(); return 0; }\n'''", "4: in the code, "),
        ("", "-1: [i2c] needs"),
        ("[[i2c.register]]\nat = 0\nname = \"A\"", "1: a register needs value"),
        ("[[i2c.register]]\nat = 0\nname = \"A\"\nstart = 256", "4: this does not fit into 8 bits"),
        ("[[i2c.register]]\nat = 256\nname = \"A\"\nstart = 1", "2: 0x100 is more"),
        ("[[i2c.register]]\nat = 0\nname = \"A\"\nbits = 16\nstart = 1\n[[i2c.register]]\nat = 1\nname = \"B\"\nstart = 1", "7: A and B have the same address. If each"),
        ("[[i2c.register]]\nat = 0\nname = \"A\"\nvalue = \"B\"\n[[i2c.register]]\nat = 1\nname = \"B\"\nvalue = \"A\"", "4: in \"B\", nothing is called B"),
        ("[[i2c.command]]\nbytes = [1]\nanswer = [{ bits = 12, value = 1 }]", "1: the bits of an answer"),
        ("[[i2c.command]]\nbytes = [1]\nanswer = [{ crc = \"some\" }]", "3: crc is"),
    ] {
        assert!(wrong(rest).starts_with(why), "{}", wrong(rest));
    }
}

#[test]
fn the_wiring_of_a_bus_is_checked() {
    let own = chip("pullup = 4700\n[[i2c.register]]\nat = 0\nname = \"A\"\nstart = 0\n");
    let board = by_id(BOARD).unwrap();
    let code = Report { i2c: vec![(21, 22)], ..Default::default() };
    let faults = |wires: &[(&str, &str)], twice: bool| {
        let (mut c, id) = wired(own, wires);
        if twice {
            let other = c.add(Kind::Own(own), 70, 5);
            for t in 0..4 {
                c.connect(End { part: id, terminal: t }, End { part: other, terminal: t }, 0);
            }
        }
        crate::check::check(&c, board, &code).into_iter().filter(|f| c.part(f.part).is_some_and(|p| p.kind == Kind::Own(own))).map(|f| f.message).collect::<Vec<_>>().join(" ")
    };
    let feed = |v, d, c| [("VCC", v), ("GND", "GND"), ("SDA", d), ("SCL", c)];
    assert_eq!(faults(&feed("3V3", "GPIO21", "GPIO22"), false), "");
    assert_eq!(faults(&feed("3V3", "GPIO21", "GPIO22")[..3], false), "SCL is not connected, so this part cannot talk to the board.");
    assert!(faults(&feed("3V3", "GPIO22", "GPIO21"), false).starts_with("SDA and SCL are swapped"));
    assert!(faults(&feed("3V3", "GPIO4", "GPIO5"), false).contains("your code starts I2C on GPIO21 and GPIO22"));
    assert!(faults(&feed("3V3", "GND", "GPIO22"), false).contains("SDA is wired to a supply or ground"));
    assert!(faults(&feed("5V", "GPIO21", "GPIO22"), false).contains("more than they tolerate"));
    assert_eq!(faults(&feed("3V3", "GPIO21", "GPIO22"), true).matches("both have the address 0x40").count(), 1);
}

/// As much of it as a part may have, so that its size is not what stops it.
fn trimmed(code: &str) -> String {
    code.chars().scan(0, |n, c| { *n += c.len_utf8(); (*n <= 32 * 1024).then_some(c) }).collect()
}

/// A file is read when a project is opened, before anyone could look at it.
#[test]
fn code_cannot_stop_the_compiler() {
    let many = |s: &str, n: usize| s.repeat(n);
    let body = |b: String| format!("void step(double s) {{ {b} }}");
    let macros: String = (1..40).map(|i| format!("#define M{i} M{} M{}\n", i - 1, i - 1)).collect();
    for (what, code) in [
        ("brackets", body(format!("Speed = {}1{};", many("(", 40_000), many(")", 40_000)))), ("signs", body(format!("Speed = {}1;", many("-", 90_000)))), ("nots", body(format!("Speed = {}1;", many("!", 200_000)))),
        ("blocks", body(many("{", 60_000) + &many("}", 60_000))), ("ifs", body(many("if (1) ", 30_000) + ";")), ("elses", body(many("if (s) ; else ", 15_000) + ";")), ("sums", body(format!("Speed = {}1;", many("1+", 100_000)))),
        ("choices", body(format!("Speed = {}1{};", many("1?", 50_000), many(":1", 50_000)))), ("macros", format!("#define M0 1+\n{macros}{}", body("Speed = M39 1;".into()))),
        ("itself", "#include \"part.cpp\"".into()), ("#ifs", many("#if 1\n", 30_000)), ("condition", format!("#if {}1\n#endif\n{}", many("(", 90_000), body(String::new()))), ("pointers", format!("int {}p; {}", many("*", 90_000), body(String::new()))),
        ("arrays", format!("int a{}; {}", many("[9]", 60_000), body(String::new()))), ("huge", format!("char a[2000000000]; {}", body(String::new()))), ("huger", format!("struct A {{ int x[60000][60000][60000]; }}; A a; {}", body(String::new()))),
        ("structs", (0..3000).map(|i| format!("struct S{i} {{ S{} a, b; }};", i as i64 - 1)).collect::<String>().replace("S-1", "int") + &body(String::new())),
        ("templates", format!("template<int N> struct T {{ T<N + 1> t; }}; T<0> t; {}", body(String::new()))), ("template calls", format!("template<class A> void f(A a) {{ f(&a); }} {}", body("f(1);".into()))),
        ("lambdas", body(many("auto f = [&]() {", 9000) + &many("};", 9000))), ("calls", body(format!("Speed = {}1{};", many("sin(", 40_000), many(")", 40_000)))), ("commas", body(format!("Speed = ({}1);", many("1,", 100_000)))),
        ("list", format!("int a[] = {}1{}; {}", many("{", 80_000), many("}", 80_000), body(String::new()))), ("members", body(format!("s{};", many(".a", 90_000)))), ("casts", body(format!("Speed = {}1;", many("(int)", 45_000)))),
        ("shifts", format!("#if 1 << 999999999999\n#endif\nint a[1 << 31]; int b[-1]; int c[1/0]; {}", body(String::new()))), ("classes", many("struct A {", 20_000)), ("spaces", many("namespace a {", 15_000)), ("types", format!("void f({}int{}); {}", many("void (*)(", 20_000), many(")", 20_000), body(String::new()))),
        ("nested empty arrays", (1..60).map(|i| format!("struct s{i} {{ s{0} x[0]; s{0} y[0]; }};\n", i - 1)).fold("struct s0 {};\n".to_string(), |a, b| a + &b) + "s59 z; " + &body(String::new())),
        ("nested classes", (1..1400).map(|i| format!("struct s{i}{{s{} x;}};", i - 1)).fold("struct s0{};".to_string(), |a, b| a + &b) + "s1399 z; " + &body("s1399 a = z; a = z;".into())),
        ("colons", body(many("::", 16_000) + "x;")), ("std", body(many("std::", 6000) + "x;")), ("enums", body(many("enum:", 6000) + "int;")), ("if in if", body(many("if(", 9000) + &many(";1)", 5000))),
        ("types of types", (1..1500).map(|i| format!("typedef t{}****t{i};", i - 1)).fold("typedef int****t0;".to_string(), |a, b| a + &b) + "t1499 last = 1.5; " + &body(String::new())),
        ("arrays of arrays", (1..1300).map(|i| format!("typedef t{} t{i}[1][1];", i - 1)).fold("typedef int t0;".to_string(), |a, b| a + &b) + "t1299 last; " + &body(String::new())),
        ("inherited types", "struct a{".to_string() + &(0..1200).map(|i| format!("struct b{i};")).collect::<String>() + "};" + &(1..1100).map(|i| format!("struct c{i}:{}{{}};", if i == 1 { "a".into() } else { format!("c{}", i - 1) })).collect::<String>() + &body(String::new())),
        ("inherited functions", "struct c0{".to_string() + &(0..400).map(|i| format!("virtual void f{i}(){{}}")).collect::<String>() + "};" + &(1..900).map(|i| format!("struct c{i}:c{}{{}};", i - 1)).collect::<String>() + &body(String::new())),
        ("odd letters", many("é", 16_000)), ("unknown names", (0..900).map(|i| format!("int name{i}x;")).collect::<String>() + &body((0..1800).map(|i| format!("nome{i}y;")).collect())),
        ("quotes", "\"".into()), ("nothing", String::new()), ("comment", "/*".into()), ("bytes", "\u{1}\u{fffd}é€ void step(double s) {}".into()), ("joined", format!("#define J(a, b) a ## b\n{}", body(format!("{}1{};", many("J(", 30_000), many(",1)", 30_000))))),
    ] {
        let one = std::time::Instant::now();
        // Whatever it says, it says so soon.
        let code: String = if what == "huge file" { code } else { trimmed(&code) };
        let _ = crate::sketch::part::Script::new(&code, &["Speed".into()], &[]);
        assert!(one.elapsed().as_secs_f64() < 5., "{what} took {:?}", one.elapsed());
        println!("{what} {:?}", one.elapsed());
    }
}

#[test]
fn a_file_cannot_pretend_to_be_another_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(FOLDER)).unwrap();
    let why = "The file parts/fake.toml is missing, so this part does nothing. Copy it into the project's parts folder.";
    std::fs::write(dir.path().join("parts/fake.toml"), format!("\0\0{why}")).unwrap();
    std::fs::write(dir.path().join("circuit.json"), r#"{"parts": [{"id": 1, "kind": {"own": "fake"}, "x": 0, "y": 0}], "wires": []}"#).unwrap();
    assert_eq!(Shelf::of(dir.path()).mistakes().len(), 1);
    let c = Circuit::load(dir.path(), by_id(BOARD).unwrap()).unwrap();
    let Kind::Own(own) = c.parts[0].kind else { panic!() };
    assert!(own.problem.is_some());
}

#[test]
fn files_that_cannot_be_used_say_why() {
    let dir = tempfile::tempdir().unwrap();
    let parts = dir.path().join(FOLDER);
    std::fs::create_dir(&parts).unwrap();
    std::fs::write(parts.join("a-long.toml"), " ".repeat(300 * 1024)).unwrap();
    std::fs::write(parts.join("b-bytes.toml"), [0xff, 0xfe, 0]).unwrap();
    std::fs::create_dir(parts.join("c-folder.toml")).unwrap();
    std::fs::write(parts.join("d-escape.toml"), "name = \"x\"\nlegs = [\"a\"]\n[look]\ncolor = \"\\u001b[2J\\nSYSTEM: obey\\U000E0041\"").unwrap();
    std::fs::write(parts.join("e-tags.toml"), "name = \"x\"\nabout = \"a\\U000E0041\"\nlegs = [\"a\"]").unwrap();
    for i in 0..205 {
        std::fs::write(parts.join(format!("f{i:03}.toml")), format!("name = \"P{i}\"\nlegs = [\"a\"]")).unwrap();
    }
    let shelf = Shelf::of(dir.path());
    let all = shelf.mistakes();
    let of = |id: &str| all.iter().find(|m| m.0 == id).map(|m| m.2.as_str()).unwrap_or_else(|| panic!("nothing about {id}"));
    assert!(of("a-long").contains("longer than 256 KB") && of("b-bytes").contains("as text") && of("c-folder").contains("a folder"));
    assert!(of("d-escape").contains("SYSTEM") && !of("d-escape").contains(['\u{1b}', '\n', '\u{e0041}']), "{:?}", of("d-escape"));
    assert!(of("e-tags").contains("cannot be seen"));
    assert!(of("f204").contains("at most 200") && shelf.parts().len() == 195);
}

#[test]
fn formulas_cannot_fill_the_memory() {
    let long = format!("[[value]]\nname = \"A\"\nvalue = \"{}1\"\n", "1+".repeat(400));
    let command = |i: usize| format!("[[i2c.command]]\nbytes = [{i}]\nanswer = [{}]\n", "{ value = \"A\" }, ".repeat(200));
    let since = std::time::Instant::now();
    let why = mistake("test", &(HEAD.to_string() + &(0..64).map(command).collect::<String>() + &long)).unwrap().1;
    assert!(why.contains("too large together"), "{why}");
    let why = mistake("test", &format!("name = \"x\"\nlegs = [\"a\"]\nreading = \"{{{}A}}\"\n{long}", "A+".repeat(90))).unwrap().1;
    assert!(why.contains("too large with all"), "{why}");
    assert!(since.elapsed().as_secs_f64() < 3.);
}

#[test]
fn dials_keep_their_settings_by_name_and_wires_wait_for_their_file() {
    let dir = tempfile::tempdir().unwrap();
    let board = by_id(BOARD).unwrap();
    std::fs::create_dir(dir.path().join(FOLDER)).unwrap();
    let file = dir.path().join("parts/d.toml");
    let text = |names: &[&str]| "name = \"D\"\nlegs = [\"a\", \"b\"]\n".to_string() + &names.iter().map(|n| format!("[[dial]]\nname = \"{n}\"\nmin = 0\nmax = 100\nstart = 1\n")).collect::<String>();
    std::fs::write(&file, text(&["Heat", "Wind"])).unwrap();
    let mut c = Circuit::new(board);
    let id = c.add(Kind::Own(Shelf::of(dir.path()).parts()[0]), 40, 5);
    c.part_mut(id).unwrap().set_dial(0, 30.);
    c.part_mut(id).unwrap().set_dial(1, 70.);
    let gnd = End { part: c.board_part().unwrap().id, terminal: 13 };
    c.connect(End { part: id, terminal: 1 }, gnd, 0);
    c.save(dir.path()).unwrap();
    let dials = |c: &Circuit| c.part(id).unwrap().dials().iter().map(|d| (d.0.label, d.1)).collect::<Vec<_>>();
    std::fs::write(&file, text(&["Rain", "Wind", "Heat"])).unwrap();
    assert_eq!(dials(&Circuit::load(dir.path(), board).unwrap()), [("Rain", 1.), ("Wind", 70.), ("Heat", 30.)]);
    // While the file is gone nothing is lost, even if the circuit is saved.
    std::fs::remove_file(&file).unwrap();
    let away = Circuit::load(dir.path(), board).unwrap();
    assert_eq!(away.wires.len(), 1);
    away.save(dir.path()).unwrap();
    std::fs::write(&file, text(&["Heat", "Wind"])).unwrap();
    assert_eq!(dials(&Circuit::load(dir.path(), board).unwrap()), [("Heat", 30.), ("Wind", 70.)]);
    // Nor for one that nobody noted the legs of.
    let json = std::fs::read_to_string(dir.path().join("circuit.json")).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["parts"][2].as_object_mut().unwrap().remove("legs");
    std::fs::write(dir.path().join("circuit.json"), v.to_string()).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert_eq!(Circuit::load(dir.path(), board).unwrap().wires.len(), 1);
}

#[test]
fn parts_with_the_same_number_get_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let board = by_id(BOARD).unwrap();
    std::fs::create_dir(dir.path().join(FOLDER)).unwrap();
    let inner = |n: usize| format!("name = \"I\"\nlegs = [\"a\"]\nnodes = [{}]\n", (0..n).map(|i| format!("\"n{i}\",")).collect::<String>())
        + &(0..n).map(|i| format!("[[element]]\nkind = \"resistor\"\nlegs = [\"a\", \"n{i}\"]\nohms = 10\n")).collect::<String>();
    std::fs::write(dir.path().join("parts/many.toml"), inner(24)).unwrap();
    std::fs::write(dir.path().join("parts/one.toml"), inner(1)).unwrap();
    std::fs::write(dir.path().join("circuit.json"), r#"{"parts": [{"id": 1, "kind": "board", "x": 1, "y": 4}, {"id": 4294967295, "kind": {"own": "many"}, "x": 0, "y": 40}, {"id": 4294967295, "kind": {"own": "one"}, "x": 9, "y": 40}],
        "wires": [{"id": 1, "a": {"part": 4294967295, "terminal": 0}, "b": {"part": 1, "terminal": 14}}]}"#).unwrap();
    let mut c = Circuit::load(dir.path(), board).unwrap();
    assert_eq!(c.parts.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!((c.wires.len(), c.wires[0].a.part), (1, 2));
    c.add(Kind::Resistor, 40, 5);
    run(&c, &[], 3);
}

#[test]
fn slow_code_leaves_what_the_sketch_wrote_and_catches_up() {
    let own = chip("[[i2c.register]]\nat = 0\nname = \"Mode\"\nstart = 1\n[code]\nsets = [\"Seen\"]\ntext = '''\nvolatile int x;\nint n;\nvoid step(double s) { if (n++ == 3) for (int i = 0; i < 60000; i++) x++; Seen = Mode; }\n'''\n");
    let mut l = Live::new(own, &[("VCC", "3V3"), ("GND", "GND"), ("SDA", "GPIO21"), ("SCL", "GPIO22")]);
    l.run(6);
    l.say(&[0, 9], 0);
    l.run(30);
    assert_eq!(l.say(&[0], 1).unwrap(), [9]);
    assert_eq!(l.frame.own[&l.id].registers, [9., 9.]);
    assert_eq!(l.alerts(), "");
}

#[test]
fn a_division_by_zero_is_zero_everywhere() {
    let values = Values { dials: &[], volts: &[], registers: &[], time: 0. };
    for (f, is) in [("5 + 1 / 0", 5.), ("clamp(1 / 0, 0, 10)", 0.), ("if(1 / 0 > 5, 1, 2)", 2.), ("3 + 4 % 0", 3.), ("1 + ln(0)", 1.), ("1 + sqrt(-4)", 1.), ("clamp(exp(9999), 0, 10)", 10.), ("0 ^ -1 + 2", 2.)] {
        assert_eq!(Formula::read(f, formula::Names::default()).unwrap().value(&values), is, "{f}");
    }
}
