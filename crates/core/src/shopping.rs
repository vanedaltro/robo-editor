//! What to buy for a circuit: the parts of a breadboard or of a schematic, counted.

use crate::agent::label;
use crate::board::Board;
use crate::circuit::{Circuit, Device, Kind};
use crate::edit::format_value;
use crate::schematic::{Schematic, symbols::{FieldKind, Library}};
use crate::spice::value;

/// Parts that are all alike.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The names in the circuit, such as `led3` or `R1`.
    pub names: Vec<String>,
    pub what: String,
    /// The model or value, and what else tells it from others.
    pub kind: String,
}

fn put(items: &mut Vec<Item>, name: String, what: String, kind: String) {
    match items.iter_mut().find(|i| i.what == what && i.kind == kind) {
        Some(i) => i.names.push(name),
        None => items.push(Item { names: vec![name], what, kind }),
    }
}

/// The parts of the breadboard, in the order of the palette. What Solder only simulates, such
/// as the light on a sensor, is no reason to buy two kinds.
pub fn circuit(c: &Circuit, board: &Board) -> Vec<Item> {
    let mut items = Vec::new();
    let mut parts: Vec<_> = c.parts.iter().collect();
    parts.sort_by_key(|p| crate::circuit::SPECS.iter().position(|s| s.kind == p.kind).unwrap_or(usize::MAX));
    for p in parts {
        let spec = p.kind.spec();
        if p.kind == Kind::Board {
            put(&mut items, "board".into(), board.name.into(), String::new());
            continue;
        }
        let mut kind = Vec::new();
        // The wave of a signal generator is a setting, and so is the address of a display.
        if !matches!(p.device(), Device::Wave(_)) {
            kind.extend(p.model().map(|m| m.name.to_string()));
        }
        kind.extend(spec.value.filter(|v| !v.live).map(|v| if v.unit.is_empty() { format!("{} {}", format_value(p.value), v.label) } else { format!("{} {}", format_value(p.value), v.unit) }));
        if p.kind == Kind::Battery {
            kind.extend(p.dials().iter().map(|(v, x)| format!("{x:.0} {}", v.unit)));
        } else if crate::motor::is_dc(p.kind) {
            kind.extend(p.dials().iter().filter(|(v, _)| v.label.contains("6 V") || v.label.contains("Steps")).map(|(v, x)| format!("{} {} {}", v.label, format_value(*x), v.unit).trim_end().to_string()));
        }
        put(&mut items, label(p), spec.name.into(), kind.join(", "));
    }
    if !c.wires.is_empty() {
        items.push(Item { names: vec![String::new(); c.wires.len()], what: "Jumper wire".into(), kind: String::new() });
    }
    items
}

/// The parts of a schematic with those in its sheets, each as often as the sheet is used.
/// Sources and meters are left out, because they stand for a supply or an instrument.
pub fn schematic(s: &Schematic) -> Vec<Item> {
    let mut items = Vec::new();
    sheet(s, &Library::of(s), 0, "", 0, &mut items);
    items
}

fn sheet(s: &Schematic, library: &Library, ix: usize, within: &str, depth: usize, items: &mut Vec<Item>) {
    // A sheet that contains itself is a mistake that the check reports.
    if depth > 20 {
        return;
    }
    for p in &s.sheets[ix].parts {
        let name = format!("{within}{}", p.name);
        if let Some(inner) = p.symbol.strip_prefix("sheet:").and_then(|n| s.sheet_named(n)) {
            sheet(s, library, inner, &format!("{name}."), depth + 1, items);
            continue;
        }
        let Some(symbol) = library.get(&p.symbol) else {
            put(items, name, p.symbol.clone(), p.value.clone());
            continue;
        };
        if symbol.group == "Sources" || p.symbol == "coupling" {
            continue;
        }
        // The value of a switch is only where it stands.
        let text = if p.symbol == "switch" { "" } else { symbol.get(p, "value").trim() };
        // 1k and 1000 are the same resistor.
        let number = symbol.field("value").filter(|f| f.kind == FieldKind::Number).and_then(|f| Some(value::show(value::parse(text)?, f.unit)));
        put(items, name, symbol.name.clone(), number.unwrap_or_else(|| text.into()));
    }
}

/// For a spreadsheet.
pub fn csv(items: &[Item]) -> String {
    let field = |t: &str| {
        // A spreadsheet would take these for a formula, and a part's file can name it anything.
        let t = if t.starts_with(['=', '+', '-', '@', '\t']) { format!("'{t}") } else { t.to_string() };
        if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
    };
    let mut out = String::from("Quantity,Part,Kind,In the circuit\r\n");
    for i in items {
        out += &format!("{},{},{},{}\r\n", i.names.len(), field(&i.what), field(&i.kind), field(&named(i, " ")));
    }
    out
}

/// The same as a file. Excel reads Ω and µ wrong without the mark in front.
pub fn spreadsheet(items: &[Item]) -> String {
    format!("\u{feff}{}", csv(items))
}

fn named(i: &Item, between: &str) -> String {
    i.names.iter().filter(|n| !n.is_empty()).cloned().collect::<Vec<_>>().join(between)
}

/// For people, in columns.
pub fn text(items: &[Item]) -> String {
    let what = |i: &Item| if i.kind.is_empty() { i.what.clone() } else { format!("{}, {}", i.what, i.kind) };
    let wide = items.iter().map(|i| what(i).chars().count()).max().unwrap_or(0);
    items.iter().map(|i| format!("{:>3} x {:<wide$}  {}", i.names.len(), what(i), named(i, ", ")).trim_end().to_string() + "\n").collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;

    fn board() -> &'static Board {
        by_id("esp32-devkit-v1").unwrap()
    }

    #[test]
    fn counts_what_is_alike_on_the_breadboard() {
        let mut c = Circuit::new(board());
        let mut add = |k, value| {
            let id = c.add(k, 40, 40);
            c.part_mut(id).unwrap().value = value;
            id
        };
        let (a, b, _) = (add(Kind::Resistor, 220.), add(Kind::Resistor, 220.), add(Kind::Resistor, 4700.));
        let red = add(Kind::Led, 0.);
        let blue = add(Kind::Led, 0.);
        let (dark, bright) = (add(Kind::LightSensor, 10.), add(Kind::LightSensor, 90.));
        let battery = add(Kind::Battery, 7.4);
        c.part_mut(blue).unwrap().model = 3;
        let list = circuit(&c, board());
        let of = |id: u32| list.iter().find(|i| i.names.contains(&label(c.part(id).unwrap()))).unwrap();
        assert_eq!((of(a).names.len(), of(a).kind.as_str()), (2, "220 Ω"));
        assert_eq!(of(a), of(b));
        assert_ne!(of(red), of(blue));
        // How much light falls on them is no difference between two sensors.
        assert_eq!(of(dark), of(bright));
        assert_eq!(of(battery).kind, "7.4 V, 2000 mAh");
        assert!(list.iter().any(|i| i.what == board().name && i.names.len() == 1));
        assert!(text(&list).contains("  2 x Resistor, 220 Ω"), "{}", text(&list));
    }

    #[test]
    fn every_template_has_a_list() {
        for t in crate::project::Template::ALL {
            let c = Circuit::starter(t, board());
            let all: usize = circuit(&c, board()).iter().map(|i| i.names.len()).sum();
            assert_eq!(all, c.parts.len() + c.wires.len());
        }
    }

    #[test]
    fn counts_the_parts_of_a_schematic_with_its_sheets() {
        use crate::schematic::{Part, Sheet, pt};
        let part = |id, symbol: &str, name: &str, value: &str| Part { id, symbol: symbol.into(), name: name.into(), value: value.into(), params: Default::default(), at: pt(0, 0), turn: 0, mirror: false };
        let mut s = Schematic::default();
        s.sheets[0].parts = vec![part(1, "resistor", "R1", "10k"), part(2, "sheet:filter", "X1", ""), part(3, "sheet:filter", "X2", ""), part(4, "vdc", "V1", "5"), part(5, "npn", "Q1", "2N3904")];
        s.sheets.push(Sheet { parts: vec![part(6, "resistor", "R1", "10000"), part(7, "capacitor", "C1", "")], ..Sheet::named("filter") });
        let list = schematic(&s);
        assert_eq!(list.iter().map(|i| (i.names.join(" "), i.kind.as_str())).collect::<Vec<_>>(),
            [("R1 X1.R1 X2.R1".to_string(), "10 kΩ"), ("X1.C1 X2.C1".into(), "100 nF"), ("Q1".into(), "2N3904")]);
        // A sheet inside itself ends all the same.
        s.sheets[1].parts.push(part(8, "sheet:filter", "X3", ""));
        s.sheets[0].parts.truncate(2);
        assert!(schematic(&s).len() < 5);
    }

    #[test]
    fn a_spreadsheet_gets_text_and_no_formulas() {
        let item = |what: &str, kind: &str| Item { names: vec!["a1".into(), "a2".into()], what: what.into(), kind: kind.into() };
        assert_eq!(csv(&[item("=1+1", "5 V, \"new\"")]), "Quantity,Part,Kind,In the circuit\r\n2,'=1+1,\"5 V, \"\"new\"\"\",a1 a2\r\n");
    }
}
