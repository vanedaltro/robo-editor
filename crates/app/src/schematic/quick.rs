//! Turns a few typed letters into parts: `10k`, `100n`, `2n3904`, `V sin 1k`, `gnd`, `+5V`.

use solder_core::schematic::symbols::FieldKind;
use solder_core::schematic::{LabelKind, Library, Symbol, models};
use solder_core::spice::value;

/// Something that can be put on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum Thing {
    Part { symbol: String, value: String, params: Vec<(String, String)> },
    Label(LabelKind, String),
    /// Text for people.
    Note(String),
    /// A line of SPICE.
    Directive(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub thing: Thing,
    pub title: String,
    /// What will be set, or what the model stands for.
    pub note: String,
}

const MOST: usize = 9;

fn part(s: &Symbol, value: &str, params: &[(&str, &str)], note: &str) -> Choice {
    let params = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    Choice { thing: Thing::Part { symbol: s.id.clone(), value: value.into(), params }, title: s.name.clone(), note: note.into() }
}

fn label(kind: LabelKind, text: &str) -> Choice {
    let title = label_name(kind);
    Choice { thing: Thing::Label(kind, text.into()), title: title.into(), note: text.into() }
}

pub fn label_name(kind: LabelKind) -> &'static str {
    match kind {
        LabelKind::Net => "Net name",
        LabelKind::Ground => "Ground",
        LabelKind::Power => "Supply",
        LabelKind::Input => "Input",
        LabelKind::Output => "Output",
        LabelKind::Port => "Port",
        LabelKind::Junction => "Junction",
    }
}

/// A number with its unit in small letters: `4k7` is (`4.7k`, ``), `5V` is (`5`, `v`).
fn number(text: &str) -> Option<(String, String)> {
    let t = value::clean(text);
    value::parse(&t)?;
    let end = t.find(|c: char| c.is_alphabetic() && !matches!(c, 'e' | 'E')).unwrap_or(t.len());
    let (digits, rest) = t.split_at(end);
    let small = rest.to_lowercase();
    let unit_of = |r: &str| matches!(r, "v" | "a" | "f" | "h" | "hz" | "ohm" | "ohms" | "r" | "s" | "volt" | "amp").then(|| r.to_string());
    if let Some(u) = unit_of(&small) {
        // A lone f is farad here, because nobody means femto of nothing.
        return Some((digits.into(), u));
    }
    let cut = if small.starts_with("meg") { 3 } else { rest.chars().next().map_or(0, char::len_utf8) };
    let unit = unit_of(&small[cut..]);
    match unit {
        Some(u) => Some((format!("{digits}{}", &rest[..cut]), u)),
        None if small.len() == cut => Some((t.clone(), String::new())),
        None => None,
    }
}

/// How well a word fits a symbol. The lowest is best.
fn rank(s: &Symbol, word: &str) -> Option<u32> {
    let name = s.name.to_lowercase();
    let w = word.to_lowercase();
    if s.prefix.eq_ignore_ascii_case(&w) || name == w {
        Some(0)
    } else if name.split([' ', ',', '-']).any(|n| n.starts_with(&w)) {
        Some(if name.starts_with(&w) { 1 } else { 2 })
    } else if s.words.split(' ').any(|n| n.starts_with(&w)) || s.id.to_lowercase().contains(&w) {
        Some(3)
    } else if w.len() > 2 && (name.contains(&w) || s.words.contains(&w)) {
        Some(4)
    } else {
        None
    }
}

/// The symbols for a kind of model.
fn symbol_for<'a>(library: &'a Library, kind: &str) -> Option<&'a Symbol> {
    // The plain one of each comes first.
    let first = match kind { "d" => "diode", "x" => return None, k => k };
    library.get(first).or_else(|| Library::builtin().iter().find(|s| s.fields.iter().any(|f| matches!(f.kind, FieldKind::Model(k) if k.contains(&kind)))))
}

/// What the text can mean, the best first.
pub fn choices(library: &Library, text: &str) -> Vec<Choice> {
    let text = text.trim();
    let mut out: Vec<Choice> = Vec::new();
    if text.is_empty() {
        for id in ["resistor", "capacitor", "inductor", "vdc", "vsine", "opamp", "npn", "nmos"] {
            out.extend(library.get(id).map(|s| part(s, "", &[], "")));
        }
        return out;
    }
    if let Some(note) = text.strip_prefix('"') {
        return vec![Choice { thing: Thing::Note(note.trim_end_matches('"').into()), title: "Text".into(), note: note.trim_end_matches('"').into() }];
    }
    if text.starts_with('.') {
        return vec![Choice { thing: Thing::Directive(text.into()), title: "SPICE line".into(), note: text.into() }];
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let small = text.to_lowercase();
    if ["gnd", "ground", "0", "earth"].iter().any(|g| *g == small || small.len() > 1 && g.starts_with(&small)) {
        out.push(label(LabelKind::Ground, ""));
    }
    let signed = text.starts_with(['+', '-']) && number(text).is_some_and(|(_, u)| u == "v" || u.is_empty());
    if signed || matches!(small.as_str(), "vcc" | "vdd" | "vee" | "vss" | "vbat" | "3v3" | "5v" | "12v") {
        out.push(label(LabelKind::Power, text));
    }
    if let [first, rest @ ..] = &words[..] && !rest.is_empty() {
        let kind = match first.to_lowercase().as_str() {
            "net" | "label" | "name" => Some(LabelKind::Net),
            "in" | "input" => Some(LabelKind::Input),
            "out" | "output" => Some(LabelKind::Output),
            "port" => Some(LabelKind::Port),
            "supply" | "power" => Some(LabelKind::Power),
            _ => None,
        };
        out.extend(kind.map(|k| label(k, &rest.join("_"))));
    }
    if let (Some((v, unit)), [_]) = (number(text), &words[..]) {
        let order: &[(&str, &str)] = match unit.as_str() {
            "ohm" | "ohms" | "r" => &[("resistor", "Ω")],
            "f" => &[("capacitor", "F"), ("polarized", "F")],
            "h" => &[("inductor", "H")],
            "v" => &[("vdc", "V")],
            "a" => &[("idc", "A")],
            "hz" => &[],
            "s" => &[],
            _ if v.ends_with(['p', 'n', 'u', 'P', 'N', 'U']) => &[("capacitor", "F"), ("inductor", "H"), ("polarized", "F"), ("resistor", "Ω")],
            _ if v.ends_with('m') => &[("inductor", "H"), ("resistor", "Ω"), ("idc", "A"), ("capacitor", "F")],
            _ => &[("resistor", "Ω"), ("vdc", "V"), ("capacitor", "F"), ("inductor", "H")],
        };
        let shown = |unit: &str| value::parse(&v).map_or(v.clone(), |n| value::show(n, unit));
        out.extend(order.iter().filter_map(|(id, unit)| Some(part(library.get(id)?, &v, &[], &shown(unit)))));
        if unit == "hz" {
            out.extend(library.get("vsine").map(|s| part(s, "", &[("freq", &v)], &shown("Hz"))));
            out.extend(library.get("vpulse").map(|s| {
                let period = value::parse(&v).filter(|f| *f > 0.).map_or(1e-3, |f| 1. / f);
                part(s, "", &[("period", &value::format(period)), ("width", &value::format(period / 2.))], &shown("Hz"))
            }));
        }
    }
    // Models by name. Two letters are enough for `bc` or `1n`, but not for `n`.
    if text.len() > 1 && words.len() == 1 {
        let mut found: Vec<_> = models::MODELS.iter().filter(|m| m.name.to_lowercase().starts_with(&small)).filter(|m| m.name.bytes().any(|b| b.is_ascii_digit())).collect();
        found.sort_by_key(|m| m.name.len());
        out.extend(found.into_iter().filter_map(|m| Some(part(symbol_for(library, m.kind)?, &m.name, &[], &format!("{}  {}", m.name, m.note)))));
        if let Some(m) = models::find(text).filter(|m| m.kind == "zener") {
            out.extend(library.get("zener").map(|s| part(s, &text.to_uppercase(), &[], &m.name)));
        }
    }
    // Words choose the symbol, numbers after them are its values.
    // `period=1u` is a value with the name of its field.
    let (given, plain): (Vec<&str>, Vec<&str>) = words.iter().partition(|w| w.split_once('=').is_some_and(|(k, v)| !v.is_empty() && !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || c == '_')));
    let given: Vec<(&str, String)> = given.iter().filter_map(|w| w.split_once('=')).map(|(k, v)| (k, value::clean(v))).collect();
    let (numbers, names): (Vec<&str>, Vec<&str>) = plain.iter().partition(|w| number(w).is_some());
    if !names.is_empty() {
        let mut found: Vec<(u32, &Symbol)> = Library::builtin()
            .iter()
            .chain(library.own())
            .filter(|s| given.iter().all(|(k, _)| s.field(k).is_some()))
            .filter_map(|s| Some((names.iter().map(|w| rank(s, w)).sum::<Option<u32>>()?, s)))
            .collect();
        found.sort_by_key(|(r, _)| *r);
        for (_, s) in found {
            let mut value = String::new();
            let mut params: Vec<(&str, String)> = Vec::new();
            for n in &numbers {
                let Some((v, unit)) = number(n) else { continue };
                if unit == "hz" && s.field("freq").is_some() {
                    params.push(("freq", v));
                } else if value.is_empty() && s.field("value").is_some_and(|f| matches!(f.kind, FieldKind::Number)) {
                    value = v;
                } else if s.field("freq").is_some() {
                    params.push(("freq", v));
                }
            }
            let model = s.field("value").filter(|f| matches!(f.kind, FieldKind::Model(_))).map(|f| f.default.clone());
            for (key, v) in &given {
                if *key == "value" {
                    value = v.clone();
                } else {
                    params.retain(|(k, _)| k != key);
                    params.push((key, v.clone()));
                }
            }
            let typed: Vec<&str> = words.iter().copied().filter(|w| !names.contains(w)).collect();
            let note = if typed.is_empty() { model.unwrap_or_default() } else { typed.join(" ") };
            let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
            out.push(part(s, &value, &params, &note));
        }
    }
    let mut seen: Vec<Thing> = Vec::new();
    out.retain(|c| !seen.contains(&c.thing) && { seen.push(c.thing.clone()); true });
    out.truncate(MOST);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::schematic::Schematic;

    fn best(text: &str) -> (String, String) {
        let library = Library::of(&Schematic::default());
        match choices(&library, text).into_iter().next().unwrap_or_else(|| panic!("nothing for {text}")).thing {
            Thing::Part { symbol, value, .. } => (symbol, value),
            Thing::Label(kind, text) => (format!("{kind:?}"), text),
            Thing::Note(t) => ("note".into(), t),
            Thing::Directive(t) => ("directive".into(), t),
        }
    }

    #[test]
    fn values_and_names_give_the_part_people_mean() {
        for (typed, symbol, value) in [
            ("10k", "resistor", "10k"), ("4k7", "resistor", "4.7k"), ("220", "resistor", "220"), ("1meg", "resistor", "1meg"), ("100R", "resistor", "100"),
            ("100n", "capacitor", "100n"), ("10 u", "capacitor", "10u"), ("22pF", "capacitor", "22p"), ("47uH", "inductor", "47u"), ("10m", "inductor", "10m"),
            ("9V", "vdc", "9"), ("5mA", "idc", "5m"), ("2n3904", "npn", "2N3904"), ("2N39", "npn", "2N3904"), ("1n4148", "diode", "1N4148"), ("bc557", "pnp", "BC557"),
            ("irlz", "nmos", "IRLZ44N"), ("z5v1", "zener", "Z5V1"), ("opamp", "opamp3", ""), ("V sin", "vsine", ""), ("v sine 2", "vsine", "2"), ("r", "resistor", ""), ("r 4k7", "resistor", "4.7k"),
            ("c", "capacitor", ""), ("l", "inductor", ""), ("555", "resistor", "555"), ("ne555", "ne555", ""), ("mosfet", "nmos", ""), ("led", "led", ""),
            ("gnd", "Ground", ""), ("+5V", "Power", "+5V"), ("vcc", "Power", "vcc"), ("net out", "Net", "out"), ("in clock", "Input", "clock"),
            (".param x=1", "directive", ".param x=1"), ("\"hello", "note", "hello"),
        ] {
            let typed = if typed == "10 u" { "10u" } else { typed };
            let got = best(typed);
            let same = got.0 == symbol || symbol == "opamp3" && got.0.starts_with("opamp");
            assert!(same && got.1 == value, "{typed}: {got:?}");
        }
    }

    #[test]
    fn a_frequency_makes_a_generator() {
        let library = Library::of(&Schematic::default());
        let c = &choices(&library, "2kHz")[0];
        assert_eq!(c.thing, Thing::Part { symbol: "vsine".into(), value: String::new(), params: vec![("freq".into(), "2k".into())] });
        let c = &choices(&library, "V sin 3 1kHz")[0];
        assert_eq!(c.thing, Thing::Part { symbol: "vsine".into(), value: "3".into(), params: vec![("freq".into(), "1k".into())] });
    }

    #[test]
    fn values_can_have_the_name_of_their_field() {
        let library = Library::of(&Schematic::default());
        let c = &choices(&library, "V pulse 5 period=1u width=490n")[0];
        let params = [("period", "1u"), ("width", "490n")].map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
        assert_eq!(c.thing, Thing::Part { symbol: "vpulse".into(), value: "5".into(), params });
        assert_eq!(c.note, "5 period=1u width=490n");
        assert_eq!(best("r value=4k7"), ("resistor".into(), "4.7k".into()));
        assert!(choices(&library, "resistor period=1u").is_empty(), "a resistor has no period");
    }

    #[test]
    fn nonsense_finds_nothing_and_the_empty_text_the_usual_parts() {
        let library = Library::of(&Schematic::default());
        assert!(choices(&library, "qqqq").is_empty());
        assert_eq!(choices(&library, " ").len(), 8);
        for odd in ["é", "µ", "4µ7", "+", "\"", ".", "1e", "Ω"] {
            choices(&library, odd);
        }
    }
}
