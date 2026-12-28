use super::*;
use crate::schematic::kicad::{self, tests::{joined, samples}};
use crate::schematic::netlist;
use std::collections::BTreeSet;

type Joined = BTreeSet<BTreeSet<String>>;

/// Which pins are joined through all sheets, as `R1.2`, by the rules in this file and before
/// anything is drawn. KiCad itself compares it in `.github/workflows/kicad.yml`.
fn by_the_rules(text: &str, open: &mut dyn FnMut(&str) -> Option<String>) -> Joined {
    let pages = Reader::all(text, open).unwrap().0;
    let one = one_name(&pages);
    let mut nets: HashMap<String, BTreeSet<String>> = HashMap::new();
    fn walk(one: &BTreeMap<String, String>, pages: &[Page], i: usize, path: &str, outer: &HashMap<String, String>, nets: &mut HashMap<String, BTreeSet<String>>) {
        let p = &pages[i];
        let mut names: HashMap<usize, String> = HashMap::new();
        let mut all: Vec<_> = p.nets.named.iter().collect();
        all.sort();
        for ((scope, text), n) in all {
            let is_port = p.tags.iter().chain(&p.bus_nets).any(|t| t.scope == Scope::Local && t.kind.is_port() && t.text == *text);
            let name = if *scope == Scope::Global { Some(format!("global {}", one[text])) } else { outer.get(text).filter(|_| is_port).cloned() };
            if let Some(name) = name {
                names.entry(p.nets.root(*n)).or_insert(name);
            }
        }
        let name = |at: Spot| { let n = p.nets.at(at); names.get(&n).cloned().unwrap_or_else(|| format!("{path} {n}")) };
        for s in &p.symbols {
            let own = s.names.iter().find(|n| n.0 == path).map_or(&s.name, |n| &n.1);
            for (pin, at) in &s.pins {
                nets.entry(name(*at)).or_default().extend(std::iter::once(&pin.number).chain(&pin.also).map(|n| format!("{own}.{n}")));
            }
        }
        for s in &p.sheets {
            let ports = s.pins.iter().chain(&s.nets).map(|(n, at)| (n.clone(), name(*at))).collect();
            walk(one, pages, s.file, &format!("{path}/{}", s.id), &ports, nets);
        }
    }
    walk(&one, &pages, 0, &format!("/{}", pages[0].id), &HashMap::new(), &mut nets);
    nets.into_values().filter(|n| n.len() > 1).collect()
}

fn from(files: &[(String, String)]) -> Import {
    import_kicad(&files[0].1, &mut |n| files.iter().find(|f| f.0 == n).map(|f| f.1.clone())).unwrap()
}

/// What Solder wrote for KiCad comes back as the same circuit.
#[test]
fn an_export_comes_back_the_same() {
    for (name, s) in samples() {
        let files = kicad::files(&s, &name);
        let back = from(&files);
        assert!(back.problems.iter().all(|p| p.message.contains(" is a box")), "{name}: {:?}", back.problems);
        assert_eq!(back.schematic.sheets.len(), files.len(), "{name}");
        if !s.symbols.is_empty() {
            continue; // Their pins have other names in KiCad.
        }
        let boxes = back.problems.len();
        if boxes == 0 {
            assert_eq!(joined(&back.schematic), joined(&s), "{name}");
        }
        let parts = |s: &Schematic| {
            let mut all: Vec<_> = s.sheets.iter().flat_map(|s| &s.parts).filter(|p| !p.symbol.contains(':')).map(|p| (p.symbol.clone(), p.value.clone(), p.params.clone())).collect();
            all.sort();
            all
        };
        assert_eq!(parts(&back.schematic), parts(&s), "{name}");
        assert_eq!(Schematic::from_text(&back.schematic.to_text()).unwrap(), back.schematic);
    }
}

/// The places of the pins are those of KiCad's own symbols, in millimetres.
type Pins = &'static [(u32, &'static str, &'static str, f64, f64, u32, f64)];
const SYMBOLS: &[(&str, &str, Pins)] = &[
    ("Device:R", "", &[(1, "1", "~", 0., 3.81, 270, 1.27), (1, "2", "~", 0., -3.81, 90, 1.27)]),
    ("Device:R_Small", "", &[(1, "1", "~", 0., 2.54, 270, 0.762), (1, "2", "~", 0., -2.54, 90, 0.762)]),
    ("mine:RES_0402_10K_1%", "", &[(1, "1", "~", 0., 3.81, 270, 1.27), (1, "2", "~", 0., -3.81, 90, 1.27)]),
    ("Device:C", "", &[(1, "1", "~", 0., 3.81, 270, 2.794), (1, "2", "~", 0., -3.81, 90, 2.794)]),
    ("Device:LED", "", &[(1, "1", "K", -3.81, 0., 0, 2.54), (1, "2", "A", 3.81, 0., 180, 2.54)]),
    ("Diode:1N4148", "", &[(1, "1", "K", -3.81, 0., 0, 2.54), (1, "2", "A", 3.81, 0., 180, 2.54)]),
    ("Transistor_BJT:BC547", "npn transistor", &[(1, "1", "C", 2.54, 5.08, 270, 2.54), (1, "2", "B", -5.08, 0., 0, 5.715), (1, "3", "E", 2.54, -5.08, 90, 2.54)]),
    ("Transistor_FET:2N7002", "n-channel mosfet", &[(1, "1", "G", -5.08, 0., 0, 2.54), (1, "2", "S", 2.54, -5.08, 90, 2.54), (1, "3", "D", 2.54, 5.08, 270, 2.54)]),
    ("Amplifier_Operational:LM358", "", &[
        (1, "1", "~", 7.62, 0., 180, 2.54), (1, "2", "-", -7.62, -2.54, 0, 2.54), (1, "3", "+", -7.62, 2.54, 0, 2.54),
        (2, "5", "+", -7.62, 2.54, 0, 2.54), (2, "6", "-", -7.62, -2.54, 0, 2.54), (2, "7", "~", 7.62, 0., 180, 2.54),
        (3, "4", "V-", -2.54, -7.62, 90, 3.81), (3, "8", "V+", -2.54, 7.62, 270, 3.81)]),
    ("Connector_Generic:Conn_01x04", "", &[(1, "1", "Pin_1", -5.08, 2.54, 0, 3.81), (1, "2", "Pin_2", -5.08, 0., 0, 3.81), (1, "3", "Pin_3", -5.08, -2.54, 0, 3.81), (1, "4", "Pin_4", -5.08, -5.08, 0, 3.81)]),
    ("Switch:SW_Push", "", &[(1, "1", "1", -5.08, 0., 0, 2.54), (1, "2", "2", 5.08, 0., 180, 2.54)]),
    ("power:GND", "", &[(1, "1", "", 0., 0., 270, 0.)]),
    ("power:+5V", "", &[(1, "1", "", 0., 0., 90, 0.)]),
];

/// Writes files as KiCad does, on its grid of 1.27 mm.
#[derive(Default)]
struct Pen {
    out: String,
    n: u32,
}

impl Pen {
    fn id(&mut self) -> String {
        self.n += 1;
        format!("00000000-0000-4000-8000-{:012}", self.n)
    }
    fn mm(v: i32) -> String {
        let t = format!("{:.2}", v as f64 * 1.27);
        t.trim_end_matches('0').trim_end_matches('.').into()
    }
    #[allow(clippy::too_many_arguments)]
    fn part(&mut self, lib: &str, name: &str, value: &str, unit: u32, x: i32, y: i32, turn: i32, mirror: &str) {
        let (id, m) = (self.id(), if mirror.is_empty() { String::new() } else { format!("(mirror {mirror})") });
        self.out += &format!("(symbol (lib_id \"{lib}\") (at {} {} {turn}) {m} (unit {unit}) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (uuid \"{id}\")\n", Self::mm(x), Self::mm(y));
        for (what, text) in [("Reference", name), ("Value", value)] {
            self.out += &format!("(property \"{what}\" \"{text}\" (at {} {} 0) (effects (font (size 1.27 1.27))))\n", Self::mm(x + 2), Self::mm(y));
        }
        self.out += &format!("(instances (project \"p\" (path \"/ROOT\" (reference \"{name}\") (unit {unit})))))\n");
    }
    fn wire(&mut self, points: &[(i32, i32)]) {
        for w in points.windows(2) {
            let id = self.id();
            self.out += &format!("(wire (pts (xy {} {}) (xy {} {})) (stroke (width 0) (type default)) (uuid \"{id}\"))\n", Self::mm(w[0].0), Self::mm(w[0].1), Self::mm(w[1].0), Self::mm(w[1].1));
        }
    }
    fn label(&mut self, kind: &str, text: &str, x: i32, y: i32) {
        let (id, shape) = (self.id(), if kind == "label" { "" } else { "(shape input)" });
        self.out += &format!("({kind} \"{text}\" {shape} (at {} {} 0) (effects (font (size 1.27 1.27))) (uuid \"{id}\"))\n", Self::mm(x), Self::mm(y));
    }
    fn dot(&mut self, x: i32, y: i32) {
        let id = self.id();
        self.out += &format!("(junction (at {} {}) (diameter 0) (color 0 0 0 0) (uuid \"{id}\"))\n", Self::mm(x), Self::mm(y));
    }
    fn bus(&mut self, points: &[(i32, i32)]) {
        let before = self.out.len();
        self.wire(points);
        let new = self.out.split_off(before).replace("(wire ", "(bus ");
        self.out += &new;
    }
    fn entry(&mut self, x: i32, y: i32) {
        let id = self.id();
        self.out += &format!("(bus_entry (at {} {}) (size 1.27 1.27) (stroke (width 0) (type default)) (uuid \"{id}\"))\n", Self::mm(x), Self::mm(y));
    }
    fn sheet(&mut self, name: &str, file: &str, x: i32, y: i32, pins: &[(&str, i32)]) -> String {
        let id = self.id();
        self.out += &format!("(sheet (at {} {}) (size 12.7 25.4) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid \"{id}\")\n(property \"Sheetname\" \"{name}\" (at 0 0 0) (effects (font (size 1.27 1.27))))\n(property \"Sheetfile\" \"{file}\" (at 0 0 0) (effects (font (size 1.27 1.27))))\n", Self::mm(x), Self::mm(y));
        for (pin, down) in pins {
            let pin_id = self.id();
            self.out += &format!("(pin \"{pin}\" bidirectional (at {} {} 180) (effects (font (size 1.27 1.27)) (justify left)) (uuid \"{pin_id}\"))\n", Self::mm(x), Self::mm(y + down));
        }
        self.out += &format!("(instances (project \"p\" (path \"/ROOT\" (page \"2\")))))\n");
        id
    }
    fn file(self) -> String {
        let root = "00000000-0000-4000-9000-000000000000";
        let mut lib = String::new();
        for (id, words, pins) in SYMBOLS {
            let (name, power) = (id.split(':').nth(1).unwrap(), if id.starts_with("power") { "(power)" } else { "" });
            lib += &format!("(symbol \"{id}\" {power} (pin_names (offset 1.016) hide) (exclude_from_sim no) (in_bom yes) (on_board yes)\n(property \"Reference\" \"{}\" (at 0 0 0) (effects (font (size 1.27 1.27))))\n(property \"Value\" \"{name}\" (at 0 0 0) (effects (font (size 1.27 1.27))))\n(property \"ki_keywords\" \"{words}\" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))\n", if power.is_empty() { "U" } else { "#PWR" });
            for unit in 1..=pins.iter().map(|p| p.0).max().unwrap() {
                lib += &format!("(symbol \"{name}_{unit}_1\"\n");
                for (_, number, pin, x, y, turn, long) in pins.iter().filter(|p| p.0 == unit) {
                    let kind = if power.is_empty() { "passive" } else { "power_in" };
                    lib += &format!("(pin {kind} line (at {x} {y} {turn}) (length {long}) (name \"{pin}\" (effects (font (size 1.27 1.27)))) (number \"{number}\" (effects (font (size 1.27 1.27)))))\n");
                }
                lib += ")\n";
            }
            lib += ")\n";
        }
        format!("(kicad_sch (version 20231120) (generator \"eeschema\") (generator_version \"8.0\")\n(uuid \"{root}\")\n(paper \"A2\")\n(lib_symbols\n{lib})\n{}(sheet_instances (path \"/\" (page \"1\"))))\n", self.out.replace("ROOT", root))
    }
}

/// Buses by number, by name and with a short name, into two sheets that call them otherwise, and
/// a supply with two names.
fn buses() -> [(String, String); 3] {
    let mut top = Pen::default();
    let row = |pen: &mut Pen, first: usize, x: i32, y: i32, nets: &[&str]| {
        for (i, net) in nets.iter().enumerate() {
            let y = y + 8 * i as i32;
            pen.part("Device:R", &format!("R{}", first + i), "1k", 1, x, y, 90, "");
            pen.wire(&[(x + 3, y), (x + 7, y)]);
            pen.label("label", net, x + 4, y);
            pen.entry(x + 7, y);
            pen.part("power:GND", &format!("#PWR0{}", first + i), "GND", 1, x - 3, y, 0, "");
        }
    };
    row(&mut top, 1, 20, 20, &["D0", "D1", "D2", "D3"]);
    top.bus(&[(28, 21), (28, 45), (60, 45)]);
    top.label("label", "D[0..3]", 40, 45);
    row(&mut top, 5, 20, 80, &["SPI.SCK", "SPI.MOSI", "SPI.CS1", "SPI.CS2"]);
    top.bus(&[(28, 81), (28, 105), (60, 105)]);
    top.label("label", "SPI{SCK MOSI CS[1..2]}", 40, 105);
    // From one sheet to the other, without a name.
    top.bus(&[(60, 48), (50, 48), (50, 108), (60, 108)]);
    // Both names of the supply.
    top.part("power:+5V", "#PWR020", "+5V", 1, 100, 20, 0, "");
    top.part("power:+5V", "#PWR021", "VCC", 1, 110, 20, 0, "");
    top.wire(&[(100, 20), (110, 20)]);
    top.part("Device:R", "R9", "1k", 1, 100, 23, 0, "");
    let one = top.sheet("One", "one.kicad_sch", 60, 40, &[("Q[0..3]", 5), ("X[1..2]", 8)]);
    let two = top.sheet("Two", "two.kicad_sch", 60, 100, &[("LINK{SPIX}", 5), ("Y[7..8]", 8)]);
    let inner = |first: usize, id: &str, sheet: &str, nets: &[&str], supply: &str, labels: &[(&str, i32)]| {
        let mut pen = Pen { n: first as u32 * 1000, ..Pen::default() };
        row(&mut pen, first, 20, 20, nets);
        for (text, y) in labels {
            pen.bus(&[(28, *y), (40, *y)]);
            pen.label("hierarchical_label", text, 40, *y);
        }
        pen.part("Device:R", &format!("R{}", first + 9), "1k", 1, 100, 23, 0, "");
        pen.part("power:+5V", &format!("#PWR0{}", first + 9), supply, 1, 100, 20, 0, "");
        let text = pen.file().replacen("4000-9000-000000000000\")\n(paper", &format!("4000-9000-{first:012}\")\n(bus_alias \"SPIX\" (members \"SCK\" \"MOSI\" \"CS[1..2]\"))\n(paper"), 1);
        (sheet.to_string(), text.replace("(path \"/00000000-0000-4000-9000-000000000000\"", &format!("(path \"/00000000-0000-4000-9000-000000000000/{id}\"")))
    };
    [
        ("main".into(), top.file()),
        inner(30, &one, "one.kicad_sch", &["Q0", "Q1", "Q2", "Q3", "X1", "X2"], "+5V", &[("Q[0..3]", 21), ("X[1..2]", 53)]),
        inner(50, &two, "two.kicad_sch", &["LINK.SCK", "LINK.MOSI", "LINK.CS1", "LINK.CS2", "Y7", "Y8"], "VCC", &[("LINK{SPIX}", 21), ("Y[7..8]", 53)]),
    ]
}

/// Every symbol in all twelve ways that KiCad can write, with a name at each pin.
fn all_ways() -> String {
    let mut pen = Pen::default();
    let mut n = 0;
    for (row, (id, _, pins)) in SYMBOLS.iter().enumerate().filter(|(_, s)| !s.0.starts_with("power")) {
        for way in 0..12 {
            let (quarter, mirror) = (way % 4, ["", "x", "y"][way as usize / 4]);
            for unit in 1..=pins.iter().map(|p| p.0).max().unwrap() {
                let (x, y) = (20 + way * 60 + unit as i32 * 18 - 18, 20 + row as i32 * 24);
                if unit == 1 {
                    n += 1;
                }
                pen.part(id, &format!("U{n}"), "", unit, x, y, quarter * 90, mirror);
                for (_, number, _, px, py, _, _) in pins.iter().filter(|p| p.0 == unit) {
                    // Against the clock, and then mirrored.
                    let (mut a, mut b) = ((px / 1.27).round() as i32, -(py / 1.27).round() as i32);
                    for _ in 0..quarter {
                        (a, b) = (b, -a);
                    }
                    match mirror { "x" => b = -b, "y" => a = -a, _ => {} }
                    pen.label("label", &format!("n{row}_{number}_{}", way / 2), x + a, y + b);
                }
            }
        }
    }
    pen.file()
}

/// An LED driver and an amplifier, with wires, supplies and a plug.
fn circuit() -> String {
    let mut pen = Pen::default();
    pen.part("power:+5V", "#PWR01", "+5V", 1, 40, 10, 0, "");
    pen.part("Device:R", "R1", "4k7", 1, 40, 17, 0, "");
    pen.part("Device:LED", "D1", "RED", 1, 40, 27, 90, "");
    pen.part("Transistor_BJT:BC547", "Q1", "BC547", 1, 38, 40, 0, "");
    pen.part("power:GND", "#PWR02", "GND", 1, 40, 50, 0, "");
    pen.wire(&[(40, 10), (40, 14)]);
    pen.wire(&[(40, 20), (40, 24)]);
    pen.wire(&[(40, 30), (40, 36)]);
    pen.wire(&[(40, 44), (40, 50)]);
    pen.part("Device:R_Small", "R2", "1M", 1, 28, 40, 90, "");
    pen.wire(&[(30, 40), (34, 40)]);
    pen.wire(&[(26, 40), (20, 40)]);
    pen.part("Connector_Generic:Conn_01x04", "J1", "Plug", 1, 8, 40, 0, "y");
    pen.wire(&[(12, 38), (20, 38), (20, 40)]);
    pen.wire(&[(12, 40), (16, 40), (16, 50), (40, 50)]);
    pen.part("mine:RES_0402_10K_1%", "R3", "10K", 1, 52, 17, 0, "");
    pen.dot(40, 50);
    pen.label("global_label", "OUT", 12, 42);
    pen.label("label", "OUT", 12, 44);
    pen.part("Amplifier_Operational:LM358", "U1", "LM358", 1, 80, 30, 0, "");
    pen.part("Amplifier_Operational:LM358", "U1", "LM358", 2, 80, 60, 0, "x");
    pen.part("Amplifier_Operational:LM358", "U1", "LM358", 3, 110, 30, 0, "");
    pen.part("power:+5V", "#PWR03", "+5V", 1, 108, 24, 0, "");
    pen.part("power:GND", "#PWR04", "GND", 1, 108, 36, 0, "");
    pen.wire(&[(86, 30), (90, 30), (90, 38), (74, 38), (74, 32)]);
    pen.dot(90, 30);
    pen.wire(&[(90, 30), (94, 30)]);
    pen.label("global_label", "OUT", 94, 30);
    pen.label("label", "OUT", 74, 28);
    pen.part("Device:C", "C1", "0,1µF/50V", 1, 74, 70, 0, "");
    pen.wire(&[(74, 62), (74, 67)]);
    pen.wire(&[(74, 73), (74, 78), (40, 78), (40, 50)]);
    pen.label("label", "+5V", 86, 60);
    // Two that cross without a dot stay apart.
    pen.wire(&[(60, 40), (60, 90)]);
    pen.label("label", "alone", 60, 90);
    pen.file()
}

#[test]
fn symbols_of_kicad_keep_their_pins_however_they_lie() {
    let text = all_ways();
    let i = from(&[("a.kicad_sch".into(), text)]);
    assert!(i.problems.iter().all(|p| !p.message.contains("instead of wires")), "{:?}", i.problems);
    let (sheet, library) = (&i.schematic.sheets[0], Library::of(&i.schematic));
    let c = nets::connections(sheet, &library);
    let mut seen = HashSet::new();
    for p in &sheet.parts {
        let symbol = library.get(&p.symbol).unwrap();
        for (i, pin) in symbol.pins.iter().enumerate() {
            let name = &c.pin(p.id, i).unwrap().name;
            let (row, number) = name.strip_prefix('n').and_then(|n| n.split_once('_')).unwrap_or_else(|| panic!("{} {} is on {name}", p.name, pin.name));
            let (id, _, pins) = SYMBOLS[row.parse::<usize>().unwrap()];
            let number = number.split('_').next().unwrap();
            let there = pins.iter().find(|q| q.1 == number).unwrap().2;
            let fine = match (p.symbol.as_str(), pin.name.as_str()) {
                ("resistor" | "capacitor" | "switch", n) => n == number,
                ("opamp", "OUT") => there == "~",
                ("sub:Conn_01x04" | "sub:RES_0402_10K_1%", n) => n == number,
                (_, n) => n == there,
            };
            assert!(fine, "{id}: {} of {} is on pin {number}, {there}", pin.name, p.symbol);
            seen.insert(p.symbol.clone());
        }
    }
    let mut seen: Vec<_> = seen.into_iter().collect();
    seen.sort();
    assert_eq!(seen, ["capacitor", "diode", "led", "nmos", "npn", "opamp", "resistor", "sub:Conn_01x04", "sub:RES_0402_10K_1%", "switch"]);
}

#[test]
fn a_circuit_of_kicad_is_the_same_here() {
    let i = from(&[("a.kicad_sch".into(), circuit())]);
    let s = &i.schematic.sheets[0];
    let part = |name: &str| s.parts.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no {name}"));
    assert_eq!((part("R3").symbol.as_str(), part("R3").value.as_str()), ("resistor", "10k"));
    assert_eq!((part("R1").value.as_str(), part("R2").value.as_str(), part("C1").value.as_str()), ("4.7k", "1meg", "0.1u"));
    let text = netlist(&i.schematic).text;
    let line = |name: &str| text.lines().find(|l| l.to_lowercase().starts_with(&format!("{} ", name.to_lowercase()))).unwrap_or_else(|| panic!("no {name} in\n{text}")).split(' ').map(String::from).collect::<Vec<_>>();
    assert_eq!(line("R1")[1], "+5V");
    assert_eq!((line("Q1")[1].clone(), line("Q1")[3].clone()), (line("D1")[2].clone(), "0".into()));
    assert_eq!(line("R1")[2], line("D1")[1]);
    // A plain name joins the one for all sheets that says the same.
    let (a, b) = (line("XU1A"), line("XU1B"));
    assert_eq!((a[2].as_str(), a[5].as_str(), a[1].as_str()), ("OUT", "OUT", "OUT"));
    assert_eq!((&a[3..5], &b[3..5]), (&["+5V".to_string(), "0".into()][..], &["+5V".to_string(), "0".into()][..]));
    assert_eq!(line("C1")[2], "0");
    assert!(i.problems.iter().any(|p| p.message.starts_with("J1 is a box")), "{:?}", i.problems);
    assert!(!i.problems.iter().any(|p| p.message.contains("instead of wires")), "{:?}", i.problems);
    assert_eq!(Schematic::from_text(&i.schematic.to_text()).unwrap(), i.schematic);
}

#[test]
fn buses_join_their_nets_one_by_one() {
    let names = |text: &str| bus(text, &HashMap::from([("USB".to_string(), vec!["D+".to_string(), "D-".to_string()])])).map(|b| b.nets.into_iter().map(|n| n.0).collect::<Vec<_>>().join(" "));
    assert_eq!(names("A[7..5]n").as_deref(), Some("A5n A6n A7n"));
    assert_eq!(names("P{USB, ~{RST} A[0..1]}").as_deref(), Some("P.D+ P.D- P.nRST P.A0 P.A1"));
    assert_eq!(names("{USB}").as_deref(), Some("D+ D-"));
    for plain in ["~{RESET}", "SWD.~{RESET}", "A{slash}B", "A[3]", "A[0..99999999]", "A[0..", "A{", "é[", "{}"] {
        assert_eq!(names(plain), None, "{plain}");
    }

    let files = buses();
    let rules = by_the_rules(&files[0].1, &mut |n| files.iter().find(|f| f.0 == n).map(|f| f.1.clone()));
    let net = |pin: &str| rules.iter().find(|n| n.contains(pin)).map(|n| n.iter().cloned().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    for (pin, all) in [("R1.2", "R1.2 R30.2"), ("R4.2", "R33.2 R4.2"), ("R5.2", "R5.2 R50.2"), ("R8.2", "R53.2 R8.2"), ("R34.2", "R34.2 R54.2"), ("R35.2", "R35.2 R55.2"), ("R9.1", "R39.1 R59.1 R9.1")] {
        assert_eq!(net(pin), all);
    }
    // The same in what was drawn.
    let made = from(&files);
    assert!(!made.problems.iter().any(|p| p.message.contains("instead of wires")), "{:?}", made.problems);
    assert_eq!(joined(&made.schematic), rules);
}

/// KiCad's simulator has its values in fields of their own.
#[test]
fn sources_and_values_of_the_simulator_are_read() {
    let mut text = circuit();
    let field = |text: &mut String, name: &str, value: &str, params: &str| {
        let (old, new) = (format!("(property \"Reference\" \"{name}\""), format!("(property \"Sim.Params\" \"{params}\" (at 0 0 0))\n(property \"Reference\" \"{name}\""));
        let at = text.find(&old).unwrap();
        text.replace_range(at..at + old.len(), &new);
        let at = at + text[at..].find("(property \"Value\" ").unwrap();
        let end = at + text[at..].find(" (at").unwrap();
        text.replace_range(at..end, &format!("(property \"Value\" \"{value}\""));
    };
    field(&mut text, "R1", "${SIM.PARAMS}", "r=\\\"2k2\\\"");
    field(&mut text, "C1", "${SIM.PARAMS}", "y1=0 y2=3.3 td=0 tr=1n tf=1n tw=5u per=10u");
    let text = text.replace("Device:C\"", "Simulation_SPICE:VPULSE\"").replace("\"C1\"", "\"V1\"");
    let s = from(&[("a.kicad_sch".into(), text)]).schematic;
    let part = |name: &str| s.sheets[0].parts.iter().find(|p| p.name == name).unwrap();
    assert_eq!(part("R1").value, "2.2k");
    let v = part("V1");
    assert_eq!((v.symbol.as_str(), v.value.as_str(), v.params["width"].as_str(), v.params["period"].as_str()), ("vpulse", "3.3", "5u", "10u"));
}

#[test]
fn values_mean_what_people_wrote() {
    for (text, is) in [("10k", Some("10k")), ("4k7", Some("4.7k")), ("4R7", Some("4.7")), ("R10", Some("0.10")), ("1M", Some("1meg")), ("1m", Some("1m")), ("2M2", Some("2.2meg")), ("100nF", Some("100n")), ("10 uF", Some("10u")),
        ("0,1µF/50V", Some("0.1u")), ("10uF 16V", Some("10u")), ("1F", Some("1")), ("330", Some("330")), ("330Ω", Some("330")), ("1.5K", Some("1.5k")), ("22pF", Some("22p")), ("100R", Some("100")), ("1Meg", Some("1meg")), ("-5", Some("-5")), ("{R}", Some("{R}")),
        ("DNP", None), ("", None), ("NTC", None), ("k", None)] {
        assert_eq!(number(text).as_deref(), is, "{text}");
    }
}

#[test]
fn damaged_files_are_refused_and_never_crash() {
    let text = circuit();
    let open = &mut |_: &str| None;
    for end in (0..text.len()).step_by(997).filter(|i| text.is_char_boundary(*i)) {
        assert!(import_kicad(&text[..end], open).is_err());
    }
    for bad in ["", "(kicad_sch", ")", "(kicad_pcb)", "EESchema Schematic File Version 4", &"(".repeat(100_000)] {
        assert!(import_kicad(bad, open).is_err());
    }
    let empty = import_kicad("(kicad_sch (version 1))", open).unwrap();
    assert!(empty.schematic.sheets[0].is_empty());
    // A sheet inside itself.
    let me = "(kicad_sch (sheet (at 0 0) (size 10 10) (property \"Sheetname\" \"a\") (property \"Sheetfile\" \"a.kicad_sch\")))";
    assert!(import_kicad(me, &mut |_| Some(me.into())).is_err());
}

/// For KiCad itself: circuits in `SOLDER_KICAD`, and what it has in `SOLDER_KICAD_DEMOS`.
#[test]
fn what_kicad_compares() {
    if let Some(to) = std::env::var_os("SOLDER_KICAD") {
        for (name, text) in [("read-ways", all_ways()), ("read-circuit", circuit())] {
            let to = std::path::Path::new(&to).join(name);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::write(to.join(format!("{name}.kicad_sch")), &text).unwrap();
            std::fs::write(to.join("nets.json"), serde_json::to_string(&by_the_rules(&text, &mut |_| None)).unwrap()).unwrap();
            let made = from(&[("a.kicad_sch".into(), text)]).schematic;
            std::fs::write(to.join("solder.svg"), crate::schematic::draw::svg(&made, 0, false)).unwrap();
        }
        let (to, files) = (std::path::Path::new(&to).join("read-buses"), buses());
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("read-buses.kicad_sch"), &files[0].1).unwrap();
        files[1..].iter().for_each(|(name, text)| std::fs::write(to.join(name), text).unwrap());
        std::fs::write(to.join("nets.json"), serde_json::to_string(&by_the_rules(&files[0].1, &mut |n| files.iter().find(|f| f.0 == n).map(|f| f.1.clone()))).unwrap()).unwrap();
        std::fs::write(to.join("solder.svg"), crate::schematic::draw::svg(&from(&files).schematic, 0, false)).unwrap();
    }
    let Some(demos) = std::env::var_os("SOLDER_KICAD_DEMOS") else { return };
    let mut folders = vec![std::path::PathBuf::from(demos)];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        for f in std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().path()) {
            if f.is_dir() {
                folders.push(f);
            } else if f.extension().is_some_and(|e| e == EXTENSION) && f.with_extension("kicad_pro").exists() {
                let made = load(&f).unwrap_or_else(|e| panic!("{}: {e:#}", f.display()));
                let nets = by_the_rules(&std::fs::read_to_string(&f).unwrap(), &mut |n| std::fs::read_to_string(folder.join(n)).ok());
                std::fs::write(f.with_extension("nets.json"), serde_json::to_string(&nets).unwrap()).unwrap();
                std::fs::write(f.with_extension("schem"), made.schematic.to_text()).unwrap();
                std::fs::write(f.with_extension("svg"), crate::schematic::draw::svg(&made.schematic, 0, false)).unwrap();
                let parts = |boxes: bool| made.schematic.sheets.iter().flat_map(|s| &s.parts).filter(|p| p.symbol.starts_with("sub:") == boxes).count();
                println!("{}: {} parts, {} boxes, {} sheets with names instead of wires", f.display(), parts(false), parts(true), made.problems.iter().filter(|p| p.message.contains("instead of wires")).count());
                seen += 1;
            }
        }
    }
    assert!(seen > 0, "no schematics there");
}
