//! What people type to get a part: `10k`, `100n`, `npn`, `V sin 5 1k`, `gnd` or `.model ..`.
//! For a field in which a front end offers what fits while the user types.

use super::symbols::{Field, FieldKind, Library, Symbol};
use super::{LabelKind, Part, models};
use crate::spice::value;
use std::collections::BTreeMap;

/// Something that can be placed.
#[derive(Clone, Debug, PartialEq)]
pub enum Thing {
    Part { symbol: String, value: String, params: BTreeMap<String, String> },
    Label(LabelKind, String),
    Directive(String),
    Note(String),
}

/// One offer, with what to call it in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Typed {
    pub thing: Thing,
    pub name: String,
    /// The group of the symbol, or what else it is.
    pub about: String,
}

impl Thing {
    /// Puts value and parameters on a new part, as from `Editor::new_part`.
    pub fn dress(&self, part: &mut Part) {
        if let Thing::Part { value, params, .. } = self {
            part.value = value.clone();
            part.params.extend(params.clone());
        }
    }
}

/// What the text can mean, best first. Nothing typed gives the whole library.
pub fn typed(text: &str, library: &Library) -> Vec<Typed> {
    let text = text.trim();
    if text.is_empty() {
        let labels = [offer_label(LabelKind::Ground, ""), offer_label(LabelKind::Power, "VCC")];
        return labels.into_iter().chain(library.own().into_iter().chain(Library::builtin()).map(|s| offer(s, &[]))).collect();
    }
    if text.starts_with('.') {
        return vec![Typed { thing: Thing::Directive(text.into()), name: text.into(), about: "Line of SPICE".into() }];
    }
    if let Some(note) = text.strip_prefix('"') {
        let note = note.trim_end_matches('"');
        return vec![Typed { thing: Thing::Note(note.into()), name: note.into(), about: "Text for people".into() }];
    }
    let mut out = labels(text);
    let words: Vec<&str> = text.split_whitespace().collect();
    // A number with its unit: `10 k` is one too.
    let joined = value::clean(text);
    if let Some(size) = value::parse(&joined).filter(|_| words.len() < 3) {
        out.extend(by_size(size, &joined).into_iter().filter_map(|id| Some(offer(library.get(id)?, &[&joined]))));
        // `555` is a chip as well.
        out.extend(library.search(text).into_iter().map(|s| offer(s, &[])));
        return out;
    }
    for n in (1..=words.len()).rev() {
        let (name, rest) = words.split_at(n);
        let found = named(name, library);
        if !found.is_empty() {
            out.extend(found.into_iter().map(|(s, model)| {
                let given: Vec<&str> = model.iter().map(String::as_str).chain(rest.iter().copied()).collect();
                offer(s, &given)
            }));
            break;
        }
    }
    out
}

fn labels(text: &str) -> Vec<Typed> {
    let small = text.to_lowercase();
    let after = |word: &str| small.strip_prefix(word).and_then(|r| r.starts_with(' ').then(|| text[text.len() - r.len()..].trim().to_string())).filter(|t| !t.is_empty());
    let kinds = [("net", LabelKind::Net), ("input", LabelKind::Input), ("output", LabelKind::Output), ("port", LabelKind::Port), ("supply", LabelKind::Power)];
    if let Some((name, kind)) = kinds.iter().find_map(|(w, k)| Some((after(w)?, *k))) {
        return vec![offer_label(kind, &name)];
    }
    let supply = small.starts_with('+') && small[1..].starts_with(|c: char| c.is_ascii_digit());
    match small.as_str() {
        "gnd" | "ground" | "0" => vec![offer_label(LabelKind::Ground, "")],
        "vcc" | "vdd" | "vee" | "vss" | "vbat" | "vin" => vec![offer_label(LabelKind::Power, text)],
        _ if supply => vec![offer_label(LabelKind::Power, text)],
        _ => Vec::new(),
    }
}

fn offer_label(kind: LabelKind, text: &str) -> Typed {
    let about = match kind {
        LabelKind::Ground => return Typed { thing: Thing::Label(kind, String::new()), name: "Ground".into(), about: "Net 0".into() },
        LabelKind::Net => "Name of a net",
        LabelKind::Junction => "Connects wires",
        LabelKind::Power => "Supply, the same net everywhere",
        LabelKind::Input => "Input of this sheet",
        LabelKind::Output => "Output of this sheet",
        LabelKind::Port => "Connection of this sheet",
    };
    Typed { thing: Thing::Label(kind, text.into()), name: text.into(), about: about.into() }
}

/// The symbols for a number, by its unit or else by what is usual for its size.
fn by_size(size: f64, text: &str) -> Vec<&'static str> {
    let unit = text.trim_start_matches(|c: char| !c.is_alphabetic());
    let ends = |u: &str| unit.ends_with(u);
    if ends("Hz") || ends("hz") {
        return vec!["vsine", "isine"];
    }
    if ends("ohm") || ends("Ohm") || ends("R") {
        return vec!["resistor", "potentiometer"];
    }
    // `F` alone is a unit too, although SPICE reads femto.
    match unit.chars().last() {
        Some('F') => vec!["capacitor", "polarized"],
        Some('H') => vec!["inductor"],
        Some('V') => vec!["vdc", "vsine", "vpulse"],
        Some('A') => vec!["idc", "isine", "ipulse"],
        _ if size.abs() >= 1. || size == 0. => vec!["resistor", "potentiometer", "vdc", "capacitor", "inductor"],
        _ if size.abs() >= 1e-3 => vec!["inductor", "resistor", "idc", "vdc", "capacitor"],
        _ if size.abs() >= 1e-6 => vec!["capacitor", "polarized", "inductor", "idc"],
        _ => vec!["capacitor", "inductor"],
    }
}

/// Symbols for a name, each with the model that the name stands for.
fn named<'a>(words: &[&str], library: &'a Library) -> Vec<(&'a Symbol, Option<String>)> {
    let text = words.join(" ");
    if let Some((m, exact)) = models::find(&text).map(|m| (m, text.to_lowercase())).filter(|(m, _)| m.name.eq_ignore_ascii_case(&text)) {
        let takes = |s: &&Symbol| matches!(s.field("value").map(|f| &f.kind), Some(FieldKind::Model(kinds)) if kinds.contains(&m.kind));
        let mut all: Vec<&Symbol> = Library::builtin().iter().filter(takes).collect();
        all.sort_by_key(|s| !s.words.contains(&exact));
        // `switch` is a part of its own, and only by chance the name of a model for another one.
        let other = library.get(&exact).is_some_and(|s| all.iter().all(|a| a.id != s.id));
        if !all.is_empty() && !other {
            // `npn` asks for any transistor of that kind, and `Z5V1` for that very diode.
            let usual = |s: &Symbol| s.id == exact && s.field("value").is_some_and(|f| f.default == m.name);
            return all.into_iter().map(|s| (s, (!usual(s)).then(|| m.name.to_string()))).collect();
        }
    }
    let found = library.search(&text);
    if !found.is_empty() || words.len() < 2 {
        return found.into_iter().map(|s| (s, None)).collect();
    }
    // `V sin`: the letter of the part and a word about it, or any words that all fit.
    let first = words[0];
    let fits = |s: &&Symbol, w: &str| [&s.name, &s.id].iter().any(|t| t.to_lowercase().contains(&w.to_lowercase())) || s.words.contains(&w.to_lowercase());
    // `npn bc547` names a model, which is a value and no word about the symbol.
    let more = |w: &str| value::parse(w).is_none() && models::find(w).is_none();
    let all = Library::builtin().iter().chain(library.own());
    all.filter(|s| (s.prefix.eq_ignore_ascii_case(first) || fits(s, first)) && words[1..].iter().all(|w| more(w) && fits(s, w))).map(|s| (s, None)).collect()
}

/// A symbol with its values in the order of its fields, or as `key=value`.
fn offer(s: &Symbol, given: &[&str]) -> Typed {
    let mut value = String::new();
    let mut params = BTreeMap::new();
    let mut free = s.fields.iter();
    for (i, word) in given.iter().enumerate() {
        if let Some((key, v)) = word.split_once('=').filter(|(k, _)| s.field(k).is_some()) {
            params.insert(key.to_string(), value::clean(v));
            continue;
        }
        let Some(field) = free.next() else { break };
        let text = match field.kind {
            // The rest is one text, such as the points of a curve.
            FieldKind::Text => given[i..].join(" "),
            _ => read(field, word),
        };
        if field.key == "value" { value = text } else { drop(params.insert(field.key.clone(), text)) }
        if field.kind == FieldKind::Text {
            break;
        }
    }
    if let Some(v) = params.remove("value") {
        value = v;
    }
    let mut shown = s.name.clone();
    if !given.is_empty() {
        shown += &format!(" {}", std::iter::once(&value).chain(params.values()).filter(|v| !v.is_empty()).cloned().collect::<Vec<_>>().join(" "));
    }
    let about = if !s.group.is_empty() { s.group } else if s.id.starts_with("sheet:") { "Sheet of this schematic" } else { "Imported" };
    Typed { thing: Thing::Part { symbol: s.id.clone(), value, params }, name: shown, about: about.into() }
}

/// One word for a field: `red` is enough for the model LED_RED.
fn read(field: &Field, word: &str) -> String {
    let same = |a: &str| a.eq_ignore_ascii_case(word);
    let part = |a: &str| a.to_lowercase().contains(&word.to_lowercase());
    match &field.kind {
        FieldKind::Model(kinds) => {
            let names = models::names(kinds);
            names.iter().find(|n| same(n.0)).or_else(|| names.iter().find(|n| part(n.0))).map_or(word, |n| n.0).into()
        }
        FieldKind::Choice(all) => all.iter().find(|c| same(c.0)).map_or(word, |c| c.0).into(),
        _ => value::clean(word),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_letters_are_a_part_with_its_values() {
        let library = Library::default();
        for (text, wanted) in [
            ("10k", "resistor 10k"), ("4k7", "resistor 4.7k"), ("100n", "capacitor 100n"), ("10 µF", "capacitor 10uF"), ("10uH", "inductor 10uH"),
            ("100 Ω", "resistor 100"), ("5V", "vdc 5V"), ("1mA", "idc 1mA"), ("npn", "npn "), ("2n3904", "npn 2N3904"), ("npn bc547", "npn BC547"), ("1N5819", "schottky 1N5819"),
            ("Z5V1", "zener Z5V1"), ("V sin", "vsine "), ("V sin 5 1k", "vsine 5 freq=1k"), ("R 220", "resistor 220"), ("led blue", "led LED_BLUE"), ("switch closed", "switch closed"),
            ("lm358", "opamp "), ("555", "resistor 555"), ("V pulse 3.3 width=1m", "vpulse 3.3 width=1m"), ("V pulse 5 period=1u width=490n", "vpulse 5 period=1u width=490n"), ("bv v(in) * 2", "bv v(in) * 2"),
        ] {
            let found = typed(text, &library);
            let Some(Typed { thing: Thing::Part { symbol, value, params }, .. }) = found.first() else { panic!("{text}: {found:?}") };
            let got = std::iter::once(format!("{symbol} {value}")).chain(params.iter().map(|(k, v)| format!("{k}={v}"))).collect::<Vec<_>>().join(" ");
            assert_eq!(got, wanted, "{text}");
        }
        assert!(typed("555", &library).iter().any(|t| t.name == "Timer 555"));
        assert!(typed("xyzzy", &library).is_empty());
        assert!(typed("", &library).len() > 40);
    }

    #[test]
    fn names_of_nets_and_lines_of_spice_are_understood() {
        let library = Library::default();
        let first = |t: &str| typed(t, &library).remove(0).thing;
        assert_eq!(first("gnd"), Thing::Label(LabelKind::Ground, String::new()));
        assert_eq!(first("+5V"), Thing::Label(LabelKind::Power, "+5V".into()));
        assert_eq!(first("net Out 1"), Thing::Label(LabelKind::Net, "Out 1".into()));
        assert_eq!(first(".param r=1k"), Thing::Directive(".param r=1k".into()));
        assert_eq!(first("\"mind the gap"), Thing::Note("mind the gap".into()));
    }
}
