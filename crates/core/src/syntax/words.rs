//! The words that the circuit languages reserve, each with a few words on what it does.
//!
//! The lists in `words/` have one word per line and its description after it.

use super::Language;
use super::lex::Kind;
use std::collections::HashMap;
use std::sync::LazyLock;

pub type List = &'static LazyLock<Vec<(&'static str, &'static str)>>;

fn read(text: &'static str) -> Vec<(&'static str, &'static str)> {
    let lines = text.lines().filter(|l| !l.is_empty());
    lines.map(|l| l.split_once(' ').unwrap_or((l, ""))).collect()
}

macro_rules! list {
    ($(#[$doc:meta])* $name:ident, $file:literal) => {
        $(#[$doc])*
        pub static $name: LazyLock<Vec<(&'static str, &'static str)>> = LazyLock::new(|| read(include_str!(concat!("words/", $file))));
    };
}

list!(VERILOG, "verilog.txt");
list!(/** What SystemVerilog adds to Verilog. */ SYSTEM, "system.txt");
list!(/** What Verilog-A and Verilog-AMS add. */ ANALOG, "analog.txt");
list!(/** Functions of the analog languages. */ ANALOG_FUNCTIONS, "analog-functions.txt");
list!(/** `$display` and others that every simulator has. */ TASKS, "tasks.txt");
list!(/** The same for the analog languages. */ ANALOG_TASKS, "analog-tasks.txt");
list!(DIRECTIVES, "directives.txt");
list!(/** The first letter of an element, with the order of its nodes. */ ELEMENTS, "elements.txt");
list!(/** Lines that start with a dot. */ COMMANDS, "commands.txt");
list!(/** Commands between `.control` and `.endc`. */ CONTROL, "control.txt");
list!(/** Functions in expressions, and the shapes of a source. */ FUNCTIONS, "functions.txt");
list!(/** Kinds of `.model`. */ MODELS, "models.txt");

/// What a list says about a word. SPICE does not tell large letters from small ones.
pub fn describe(list: &[(&'static str, &'static str)], word: &str) -> Option<&'static str> {
    list.iter().find(|(w, _)| w.eq_ignore_ascii_case(word)).map(|(_, d)| *d)
}

/// Keywords that name a kind of value, so they get the colour of types.
const TYPES: &[&str] = &[
    "wire", "reg", "integer", "real", "realtime", "time", "tri", "tri0", "tri1", "triand", "trior", "trireg", "wand", "wor", "supply0", "supply1",
    "uwire", "event", "genvar", "logic", "bit", "byte", "shortint", "int", "longint", "shortreal", "string", "chandle", "void", "var", "signed", "unsigned",
    "wreal", "electrical", "voltage", "current", "thermal", "magnetic", "kinematic", "kinematic_v", "rotational", "rotational_omega", "logic",
];

fn table(lists: &[List]) -> HashMap<&'static str, Kind> {
    let words = lists.iter().flat_map(|l| l.iter()).map(|(w, _)| *w);
    words.map(|w| (w, if TYPES.contains(&w) { Kind::Type } else { Kind::Keyword })).collect()
}

/// The lists of keywords of a language.
pub fn keywords(language: Language) -> Vec<List> {
    match language {
        Language::SystemVerilog => vec![&VERILOG, &SYSTEM],
        Language::Verilog => vec![&VERILOG],
        Language::VerilogA | Language::VerilogAms => vec![&VERILOG, &ANALOG],
        _ => Vec::new(),
    }
}

/// What a word of a Verilog file is. An ordinary name is a [`Kind::Name`].
pub fn verilog(language: Language, word: &str) -> Kind {
    static PLAIN: LazyLock<HashMap<&str, Kind>> = LazyLock::new(|| table(&keywords(Language::Verilog)));
    static SYSTEM: LazyLock<HashMap<&str, Kind>> = LazyLock::new(|| table(&keywords(Language::SystemVerilog)));
    static AMS: LazyLock<HashMap<&str, Kind>> = LazyLock::new(|| {
        let mut all = table(&keywords(Language::VerilogAms));
        all.extend(ANALOG_FUNCTIONS.iter().map(|(w, _)| (*w, Kind::Function)));
        // The disciplines of disciplines.vams, which every model includes.
        all.extend(TYPES.iter().filter(|t| matches!(**t, "electrical" | "voltage" | "current" | "thermal" | "magnetic" | "kinematic" | "kinematic_v" | "rotational" | "rotational_omega" | "logic")).map(|t| (*t, Kind::Type)));
        all
    });
    let table = match language {
        Language::SystemVerilog => &SYSTEM,
        Language::Verilog => &PLAIN,
        _ => &AMS,
    };
    table.get(word).copied().unwrap_or(Kind::Name)
}
