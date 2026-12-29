//! A schematic of the circuit on the breadboard, with the same connections. Common parts get
//! their own symbols. Modules and the board become boxes with their pins, which the simulator
//! takes as open ends, apart from the voltages that the board and regulators give.

use super::import::{self, Item};
use super::{Imported, Note, Part, Schematic, Setup, models, nets::word, pt};
use crate::board::Board;
use crate::circuit::{self, Circuit, Device, Kind};
use crate::generator::{Generator, Shape};
use crate::spice::{Analysis, value};
use std::collections::{BTreeMap, HashMap};

/// Part `led3` is `D3` in the schematic. Breadboards and loose wires do not show.
pub fn from_circuit(c: &Circuit, board: &Board) -> Schematic {
    let nets = c.nets(board);
    let parts: Vec<&circuit::Part> = c.parts.iter().filter(|p| p.kind.columns().is_none()).collect();
    // Legs on each net. Those of the same name on one part count once.
    let mut ends: HashMap<usize, Vec<(u32, String)>> = HashMap::new();
    for p in &parts {
        for t in 0..p.terminal_count(board) {
            let (all, one) = (ends.entry(nets.of(p.id, t)).or_default(), (p.id, p.terminal_name(t, board)));
            if !all.contains(&one) {
                all.push(one);
            }
        }
    }
    let used = |net: usize| ends[&net].len() > 1;
    let names = name_nets(&parts, board, &nets, &ends);
    let net_name = |net: usize| names.get(&net).map_or_else(|| import::loose(net), |(n, _)| n.clone());

    let mut s = Schematic { title: "Drawn from the breadboard".into(), ..Schematic::default() };
    let (mut items, mut lines, mut boxes): (Vec<Item>, Vec<String>, HashMap<String, String>) = Default::default();
    for p in &parts {
        let all: Vec<(String, usize)> = (0..p.terminal_count(board)).map(|t| (p.terminal_name(t, board), nets.of(p.id, t))).collect();
        let on = |name: &str| all.iter().find(|(n, _)| n == name).map(|(_, net)| net_name(*net)).unwrap_or_default();
        let mut put = |symbol: &str, prefix: &str, value: String, params: &[(&str, String)], legs: &[&str]| {
            let params: BTreeMap<_, _> = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
            let part = Part { symbol: symbol.into(), name: format!("{prefix}{}", p.id), value, params, ..Part::default() };
            items.push(Item { part, nets: legs.iter().map(|l| on(l)).collect() });
        };
        // The first word: the rest says what kind it is.
        let model = p.model().map_or("", |m| m.name.split(' ').next().unwrap_or(""));
        let mut own_model = |name: &str, text: String| {
            let line = format!(".model {name} {text}");
            if models::find(name).is_none() && !lines.contains(&line) {
                lines.push(line);
            }
            name.to_string()
        };
        let show = value::format;
        match (p.kind, p.device()) {
            (Kind::Resistor, _) => put("resistor", "R", show(p.value), &[], &["1", "2"]),
            (Kind::Capacitor, _) => put(if p.value < 1. { "capacitor" } else { "polarized" }, "C", show(p.value * 1e-6), &[], &["+", "-"]),
            (Kind::Coil, _) => put("inductor", "L", show(p.value * 1e-6), &[], &["1", "2"]),
            (Kind::Battery, _) => put("vdc", "V", show(p.value), &[], &["+", "-"]),
            (Kind::Button, _) => put("switch", "SW", "open".into(), &[], &["1", "2"]),
            (Kind::Potentiometer, _) => put("potentiometer", "RV", "10k".into(), &[("pos", show(1. - (p.value / 100.).clamp(0., 1.)))], &["1", "W", "2"]),
            (Kind::Led, _) => put("led", "D", format!("LED_{}", model.to_uppercase()), &[], &["A", "K"]),
            (Kind::Diode, _) => put(if model == "1N5819" { "schottky" } else { "diode" }, "D", model.into(), &[], &["A", "K"]),
            (Kind::Npn | Kind::Pnp, Device::Bjt { beta, darlington }) => {
                let npn = p.kind == Kind::Npn;
                // Two transistors in one: their gains multiply, and their junctions add up.
                let (gain, more) = if darlington { (beta * beta, " NF=2 IS=1p") } else { (beta, " IS=10f") };
                let m = own_model(model, format!("{}(BF={gain}{more} VAF=100 RB=5 RC=0.3)", if npn { "NPN" } else { "PNP" }));
                put(if npn { "npn" } else { "pnp" }, "Q", m, &[], &["C", "B", "E"]);
            }
            (Kind::NMosfet | Kind::PMosfet, Device::Mosfet { vth, k }) => {
                let n = p.kind == Kind::NMosfet;
                let m = own_model(model, format!("VDMOS({} KP={k} RD=1m RS=1m)", if n { format!("VTO={vth}") } else { format!("PCHAN VTO=-{vth}") }));
                put(if n { "nmos" } else { "pmos" }, "Q", m, &[], &["D", "G", "S"]);
            }
            (Kind::NJfet | Kind::PJfet, Device::Jfet { idss, vp }) => {
                let n = p.kind == Kind::NJfet;
                let m = own_model(model, format!("{}(VTO=-{vp} BETA={})", if n { "NJF" } else { "PJF" }, show(idss / vp / vp)));
                put(if n { "njf" } else { "pjf" }, "Q", m, &[], &["D", "G", "S"]);
            }
            (Kind::OpAmp | Kind::Comparator, Device::Analog(chip)) => {
                let net_of = |l: usize| nets.of(p.id, l - 1);
                let mut shown: Vec<usize> = (0..2).filter(|i| chip.units()[*i].iter().any(|l| used(net_of(*l)))).collect();
                if shown.is_empty() {
                    shown.push(0);
                }
                for i in &shown {
                    let (symbol, params) = if p.kind == Kind::OpAmp { ("opamp", vec![("rout", chip.ohms.0), ("top", chip.top), ("low", chip.low)]) } else { ("comparator", vec![("rout", chip.ohms.1), ("open", 1.)]) };
                    let part = Part {
                        symbol: symbol.into(),
                        // As in every drawing with two of them in one chip.
                        name: format!("U{}{}", p.id, if shown.len() < 2 { "" } else { ["A", "B"][*i] }),
                        value: model.trim_end_matches(',').into(),
                        params: params.into_iter().map(|(k, v)| (k.to_string(), show(v))).collect(),
                        ..Part::default()
                    };
                    let [minus, plus, out] = chip.units()[*i];
                    items.push(Item { part, nets: [plus, minus, chip.supply().1, chip.supply().0, out].map(|l| net_name(net_of(l))).into() });
                }
            }
            (Kind::Timer, _) => put("ne555", "U", model.trim_end_matches(',').into(), &[], &["GND", "TRIG", "OUT", "RST", "CTRL", "THR", "DIS", "VCC"]),
            (Kind::Generator, Device::Wave(shape)) => {
                let Some(g) = Generator::of(p) else { continue };
                let period = 1. / g.hz;
                if shape == Shape::Sine {
                    put("vsine", "V", show((g.high - g.low) / 2.), &[("offset", show((g.high + g.low) / 2.)), ("freq", show(g.hz))], &["OUT", "GND"]);
                    continue;
                }
                let least = period * 1e-4;
                let (rise, fall, width) = match shape {
                    Shape::Triangle => (period / 2., period / 2. - least, least),
                    Shape::Sawtooth => (period - 2. * least, least, least),
                    _ => (least, least, period * g.duty - least),
                };
                put("vpulse", "V", show(g.high), &[("low", show(g.low)), ("rise", show(rise)), ("fall", show(fall)), ("width", show(width)), ("period", show(period))], &["OUT", "GND"]);
            }
            _ => {
                let is_board = p.kind == Kind::Board;
                let mut pins: Vec<(String, usize)> = Vec::new();
                for (name, net) in all {
                    // The board shows what is in use. Its many other pins would only hide that.
                    if is_board && !used(net) || pins.contains(&(name.clone(), net)) {
                        continue;
                    }
                    // Another pin of the same name with nothing on it says nothing.
                    if pins.iter().any(|(n, _)| *n == name) && !used(net) {
                        continue;
                    }
                    pins.push((name, net));
                }
                if is_board {
                    pins.sort_by_key(|(n, _)| board.pads().find_map(|p| match p { crate::board::Pad::Io(g) if board.pin(g) == *n => Some(g), _ => None }));
                }
                if pins.is_empty() {
                    continue;
                }
                let mut shown: Vec<String> = Vec::new();
                for (n, _) in &pins {
                    let mut name = n.clone();
                    let mut i = 2;
                    while shown.contains(&name) {
                        name = format!("{n}_{i}");
                        i += 1;
                    }
                    shown.push(name);
                }
                // What is a setting on a real module does not belong into its name.
                let what = match (p.kind, p.device()) {
                    (Kind::Board, _) => board.name.to_string(),
                    (_, Device::Logic(_) | Device::Steps { .. } | Device::Regulator { .. }) => model.to_string(),
                    _ => p.kind.spec().name.to_string(),
                };
                let what = word(&what.replace(" (", " ").replace([')', ','], ""));
                let give = |plus: &str, volts: f64| match shown.iter().position(|n| n == plus) {
                    // A battery at the same pin would fight with it.
                    Some(i) if !parts.iter().any(|b| b.kind == Kind::Battery && nets.of(b.id, 0) == pins[i].1) => {
                        let ground = shown.iter().position(|n| n == "GND").map_or("0".into(), |g| format!("p{}", g + 1));
                        format!("\nV{} p{} {ground} {volts}", i + 1, i + 1)
                    }
                    _ => String::new(),
                };
                // The simulator wants something in it.
                let mut inside = String::from("\nR0 p1 0 1g");
                match p.device() {
                    // These are resistors in the breadboard's own simulation as well.
                    _ if matches!(p.kind, Kind::LightSensor | Kind::Buzzer | Kind::DcMotor) => {
                        let ohms = match p.kind {
                            Kind::LightSensor => 1e6 * 5e-4f64.powf((p.value / 100.).clamp(0., 1.)),
                            Kind::Buzzer => 150.,
                            // Standing still.
                            _ => 6. / p.dials().get(1).map_or(1.5, |d| d.1),
                        };
                        inside += &format!("\nR1 p1 p2 {}", show(ohms));
                    }
                    _ if is_board => inside += &(give("3V3", 3.3) + &give("5V", 5.)),
                    Device::Regulator { volts, drop, .. } => {
                        let at = |n: &str| shown.iter().position(|s| s == n).map_or(0, |i| i + 1);
                        let (i, g, o) = (at("IN"), at("GND"), at("OUT"));
                        inside += &format!("\nB1 x p{g} V=max(0,min({volts},v(p{i},p{g})-{drop}))\nR1 x p{o} 50m");
                    }
                    _ => {}
                }
                // The same module twice is one symbol, unless other pins are shown.
                let key = format!("{what} {}{inside}", shown.join(" "));
                let name = boxes.get(&key).cloned().unwrap_or_else(|| {
                    let again = boxes.values().filter(|n| **n == what || n.starts_with(&format!("{what}_v"))).count();
                    if again == 0 { what.clone() } else { format!("{what}_v{}", again + 1) }
                });
                if boxes.insert(key, name.clone()).is_none() {
                    let ports: String = (1..=pins.len()).map(|i| format!(" p{i}")).collect();
                    lines.push(format!(".subckt {name}{ports}{inside}\n.ends {name}"));
                    s.symbols.push(Imported { name: name.clone(), pins: shown, params: Vec::new(), file: String::new(), module: false, places: Vec::new(), body: None });
                }
                let part = Part { symbol: format!("sub:{name}"), name: format!("U{}", p.id), ..Part::default() };
                items.push(Item { part, nets: pins.iter().map(|(_, net)| net_name(*net)).collect() });
            }
        }
    }
    if items.is_empty() {
        return s;
    }
    // So that an open end has a voltage.
    lines.insert(0, ".options rshunt=100meg".into());
    let supplies = names.values().filter(|(_, supply)| *supply).map(|(n, _)| n.to_lowercase()).collect();
    import::draw(&mut s, &mut items, lines, supplies);
    s.analyses = Analysis::parse(".op").into_iter().map(|analysis| Setup { analysis, on: true }).collect();
    let id = s.next_id();
    let top = s.sheets[0].parts.iter().map(|p| p.at.y).min().unwrap_or(0) - 12;
    let text = "Drawn from the breadboard. Changes here do not change it.\nThe pins of the board are open ends unless this runs with the program. Those of most modules always are.";
    s.sheets[0].notes.push(Note { id, text: text.into(), at: pt(0, top) });
    s
}

/// What to call each net that joins something, and whether it is a supply. Ground is `0`.
fn name_nets(parts: &[&circuit::Part], board: &Board, nets: &circuit::Nets, ends: &HashMap<usize, Vec<(u32, String)>>) -> HashMap<usize, (String, bool)> {
    let mut out: HashMap<usize, (String, bool)> = HashMap::new();
    let mut taken: Vec<String> = Vec::new();
    let mut give = |net: usize, name: &str, supply: bool| {
        if ends[&net].len() < 2 || out.contains_key(&net) {
            return;
        }
        let mut full = name.to_string();
        let mut i = 2;
        while taken.contains(&full.to_lowercase()) {
            full = format!("{name}_{i}");
            i += 1;
        }
        taken.push(full.to_lowercase());
        out.insert(net, (full, supply));
    };
    let legs = |kind: Kind, name: &'static str| {
        let of = parts.iter().filter(move |p| p.kind == kind);
        of.flat_map(move |p| (0..p.terminal_count(board)).filter(move |t| p.terminal_name(*t, board) == name).map(move |t| (nets.of(p.id, t), *p)))
    };
    let joined = |net: &usize| ends[net].len() > 1;
    let ground = [(Kind::Board, "GND"), (Kind::Battery, "-"), (Kind::Generator, "GND")].into_iter().flat_map(|(k, n)| legs(k, n)).map(|(net, _)| net).find(joined);
    // Without a supply, the net with the most legs, for the simulator needs one.
    if let Some(net) = ground.or_else(|| ends.iter().filter(|(_, l)| l.len() > 1).max_by_key(|(n, l)| (l.len(), usize::MAX - **n)).map(|(n, _)| *n)) {
        give(net, "0", false);
    }
    legs(Kind::Board, "3V3").for_each(|(net, _)| give(net, "+3V3", true));
    legs(Kind::Board, "5V").for_each(|(net, _)| give(net, "+5V", true));
    legs(Kind::Battery, "+").for_each(|(net, _)| give(net, "VBAT", true));
    for (net, p) in legs(Kind::Regulator, "OUT") {
        if let Device::Regulator { volts, .. } = p.device() {
            give(net, &format!("+{}", if volts.fract() == 0. { format!("{volts}V") } else { volts.to_string().replace('.', "V") }), true);
        }
    }
    for p in parts.iter().filter(|p| p.kind == Kind::Board) {
        (0..p.terminal_count(board)).for_each(|t| give(nets.of(p.id, t), &p.terminal_name(t, board), false));
    }
    let mut n = 0;
    for p in parts {
        for t in 0..p.terminal_count(board) {
            let net = nets.of(p.id, t);
            if joined(&net) {
                n += 1;
                give(net, &format!("n{n}"), false);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BOARDS, by_id};
    use crate::circuit::{End, SPECS};
    use crate::pins::Severity;
    use crate::project::Template;
    use crate::schematic::{Library, check, connections, netlist};
    use std::collections::{BTreeMap, BTreeSet};

    /// Says so unless both join the same legs, and gives the schematic.
    fn drawn(c: &Circuit, board: &Board) -> Schematic {
        let s = from_circuit(c, board);
        if let Some(to) = std::env::var_os("SOLDER_DRAWINGS") {
            let name = format!("{}-{}.svg", board.id, c.parts.iter().map(|p| format!("{:?}", p.kind)).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join("-").chars().take(60).collect::<String>());
            std::fs::write(std::path::Path::new(&to).join(name), crate::schematic::draw::svg(&s, 0, false)).unwrap();
        }
        let library = Library::of(&s);
        let (nets, wired) = (c.nets(board), connections(&s.sheets[0], &library));
        let mut there: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        let mut here: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
            for t in 0..p.terminal_count(board) {
                there.entry(nets.of(p.id, t)).or_default().insert(format!("{}.{}", p.id, p.terminal_name(t, board)));
            }
        }
        for p in &s.sheets[0].parts {
            let id: u32 = p.name.trim_matches(|c: char| c.is_alphabetic()).parse().unwrap();
            let real = c.part(id).unwrap();
            let unit = if p.name.ends_with('B') { 2 } else { 1 };
            for (pin, seen) in library.get(&p.symbol).unwrap().pins.iter().enumerate() {
                let all: Vec<String> = (0..real.terminal_count(board)).map(|t| real.terminal_name(t, board)).collect();
                let name = match (real.kind, seen.name.as_str()) {
                    (Kind::Capacitor, "1") | (Kind::Generator, "+") => all[0].clone(),
                    (Kind::Capacitor, "2") | (Kind::Generator, "-") => all[1].clone(),
                    (Kind::OpAmp | Kind::Comparator, "V+") => "VCC".into(),
                    (Kind::OpAmp | Kind::Comparator, "V-") => "GND".into(),
                    (Kind::OpAmp | Kind::Comparator, "OUT") => format!("{unit}OUT"),
                    (Kind::OpAmp | Kind::Comparator, n) => format!("{unit}IN{n}"),
                    (_, n) if all.iter().any(|a| a == n) => n.into(),
                    (_, n) => n.rsplit_once('_').unwrap().0.into(),
                };
                here.entry(wired.of_pin[&(p.id, pin)]).or_default().insert(format!("{id}.{name}"));
            }
        }
        let several = |m: BTreeMap<usize, BTreeSet<String>>| m.into_values().filter(|s| s.len() > 1).collect::<BTreeSet<_>>();
        assert_eq!(several(here), several(there));
        s
    }

    fn fine(s: &Schematic) {
        let found: Vec<_> = check(s).into_iter().filter(|f| f.severity == Severity::Error).collect();
        assert!(found.is_empty(), "{found:?}\n{}", netlist(s).text);
    }

    #[test]
    fn every_template_is_drawn_with_its_connections() {
        for board in BOARDS {
            for t in Template::ALL.into_iter().filter(|t| t.fits(board)) {
                let c = Circuit::starter(t, board);
                let s = drawn(&c, board);
                fine(&s);
                assert_eq!(Schematic::from_text(&s.to_text()).unwrap(), s);
            }
        }
    }

    #[test]
    fn every_kind_and_model_can_be_drawn() {
        let board = by_id("esp32-devkit-v1").unwrap();
        for spec in SPECS.iter().filter(|s| s.kind != Kind::Board && s.kind.columns().is_none() && !s.terminals.is_empty()) {
            for model in 0..spec.models.len().max(1) {
                let mut c = Circuit::new(board);
                let b = c.board_part().unwrap().id;
                let id = c.add(spec.kind, 200, 200);
                c.part_mut(id).unwrap().model = model;
                let pads = c.part(b).unwrap().terminal_count(board);
                for t in 0..c.part(id).unwrap().terminal_count(board) {
                    c.connect(End { part: id, terminal: t }, End { part: b, terminal: t * 7 % pads }, 0);
                }
                let s = drawn(&c, board);
                let twin = matches!(spec.kind, Kind::OpAmp | Kind::Comparator);
                assert_eq!(s.sheets[0].parts.len(), if twin { 3 } else { 2 }, "{}", spec.name);
                let text = netlist(&s).text;
                let bad: Vec<_> = crate::spice::parse::check(&text).into_iter().filter(|p| p.severity == Severity::Error).collect();
                assert!(bad.is_empty(), "{bad:?}\n{text}");
            }
        }
    }

    #[test]
    fn what_is_not_connected_and_what_has_no_board_is_drawn_too() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let mut c = Circuit::default();
        assert!(from_circuit(&c, board).sheets[0].is_empty());
        let (v, r, _) = (c.add(Kind::Battery, 0, 0), c.add(Kind::Resistor, 40, 0), c.add(Kind::Led, 80, 0));
        for t in 0..2 {
            c.connect(End { part: v, terminal: t }, End { part: r, terminal: t }, 0);
        }
        let s = drawn(&c, board);
        assert_eq!(s.sheets[0].parts.iter().map(|p| p.name.as_str()).collect::<BTreeSet<_>>(), BTreeSet::from(["D3", "R2", "V1"]));
        assert!(netlist(&s).text.contains("R2 VBAT 0 220"), "{}", netlist(&s).text);
    }

    /// A battery with a regulator, an LED, each kind of transistor as a switch, and a divider.
    #[test]
    fn the_simulator_finds_the_expected_voltages() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let mut c = Circuit::default();
        let mut add = |kind: Kind, model: usize, value: f64| {
            let id = c.add(kind, 40 * c.parts.len() as i32, 0);
            let p = c.part_mut(id).unwrap();
            (p.model, p.value) = (model, value);
            id
        };
        let (v, reg, knob) = (add(Kind::Battery, 0, 9.), add(Kind::Regulator, 0, 0.), add(Kind::Potentiometer, 0, 25.));
        let (r, led) = (add(Kind::Resistor, 0, 220.), add(Kind::Led, 0, 0.));
        let switches: Vec<_> = [(Kind::Npn, 0), (Kind::Npn, 2), (Kind::NMosfet, 1), (Kind::NMosfet, 0)].map(|(k, m)| (k, add(k, m, 0.), add(Kind::Resistor, 0, 1000.), add(Kind::Resistor, 0, 10_000.))).into();
        let mut wire = |a: u32, x: &str, b: u32, y: &str| {
            let end = |c: &Circuit, id: u32, n: &str| End { part: id, terminal: c.part(id).unwrap().terminal(n, board).unwrap() };
            let (a, b) = (end(&c, a, x), end(&c, b, y));
            c.connect(a, b, 0);
        };
        for (a, x, b, y) in [(v, "+", reg, "IN"), (v, "-", reg, "GND"), (reg, "OUT", knob, "1"), (v, "-", knob, "2"), (reg, "OUT", r, "1"), (r, "2", led, "A"), (led, "K", v, "-")] {
            wire(a, x, b, y);
        }
        for (k, q, load, gate) in &switches {
            let [out, input, low] = if *k == Kind::Npn { ["C", "B", "E"] } else { ["D", "G", "S"] };
            for (a, x, b, y) in [(reg, "OUT", *load, "1"), (*load, "2", *q, out), (*q, low, v, "-"), (reg, "OUT", *gate, "1"), (*gate, "2", *q, input)] {
                wire(a, x, b, y);
            }
        }
        let s = drawn(&c, board);
        fine(&s);
        let made = netlist(&s);
        for ng in crate::spice::ngspice::tests::both() {
            let results = ng.run(&crate::spice::Job::new(made.text.clone(), "."), &|_| {}, &crate::spice::Stop::default()).unwrap();
            assert_eq!(results.problems, [], "{}", results.log);
            let op = results.operating().unwrap();
            let wired = connections(&s.sheets[0], &Library::of(&s));
            let volts = |part: u32, pin: &str| {
                let p = s.sheets[0].parts.iter().find(|p| p.name.trim_start_matches(|c: char| c.is_alphabetic()) == part.to_string()).unwrap();
                let at = Library::of(&s).get(&p.symbol).unwrap().pins.iter().position(|x| x.name == pin).unwrap();
                op.nets.get(&made.net_name(0, wired.of_pin[&(p.id, at)]).to_lowercase()).copied().unwrap_or(0.)
            };
            assert!((volts(reg, "OUT") - 5.).abs() < 0.01, "{:?}\n{}", op.nets, made.text);
            assert!((volts(led, "A") - 1.85).abs() < 0.15, "{}", volts(led, "A"));
            // Three quarters of the way down.
            assert!((volts(knob, "W") - 3.75).abs() < 0.05, "{}", volts(knob, "W"));
            let low: Vec<f64> = switches.iter().map(|(k, q, ..)| volts(*q, if *k == Kind::Npn { "C" } else { "D" })).collect();
            // A Darlington stays about a diode above ground.
            assert!(low[0] < 0.3 && (0.5..1.2).contains(&low[1]) && low[2] < 0.1 && low[3] < 0.01, "{low:?}\n{}", made.text);
        }
    }
}
