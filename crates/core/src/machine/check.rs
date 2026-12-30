//! What is wrong with a machine, before a compiler has to say it.

use super::write::{constant, file_name};
use super::{ANY, Language, MOST_EVENTS, Machine, verilog};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// No code can be written.
    Error,
    Warning,
    Hint,
}

/// What a finding is about, so that it can be shown there.
#[derive(Clone, Debug, PartialEq)]
pub enum About {
    Machine,
    State(String),
    Transition(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub severity: Severity,
    pub about: About,
    pub message: String,
}

const KEYWORDS: &[&str] = &[
    "alignas", "alignof", "and", "asm", "auto", "bool", "break", "case", "catch", "char", "class", "const", "constexpr", "continue", "default", "delete",
    "do", "double", "else", "enum", "explicit", "export", "extern", "false", "float", "for", "friend", "goto", "if", "inline", "int", "long", "mutable",
    "namespace", "new", "noexcept", "not", "nullptr", "operator", "or", "private", "protected", "public", "register", "return", "short", "signed", "sizeof",
    "static", "struct", "switch", "template", "this", "throw", "true", "try", "typedef", "typeid", "typename", "union", "unsigned", "using", "virtual",
    "void", "volatile", "while", "xor",
];
/// Names that Arduino replaces with something else everywhere, also inside an enum.
const MACROS: &[&str] = &[
    "HIGH", "LOW", "INPUT", "OUTPUT", "INPUT_PULLUP", "INPUT_PULLDOWN", "PULLUP", "PULLDOWN", "OPEN_DRAIN", "ANALOG", "RISING", "FALLING", "CHANGE", "ONLOW", "ONHIGH",
    "DISABLED", "DEFAULT", "EXTERNAL", "PI", "HALF_PI", "TWO_PI", "SERIAL", "DISPLAY", "LSBFIRST", "MSBFIRST", "DEC", "HEX", "OCT", "BIN", "NULL", "F", "B0", "B1",
    "ESP32", "ARDUINO", "LED_BUILTIN", "EOF",
];
/// What the Arduino core or a class of its own is called.
const TAKEN: &[&str] = &["Serial", "Serial1", "Serial2", "String", "Wire", "SPI", "WiFi", "ESP", "Print", "Stream", "Servo", "Preferences", "State", "Event", "Arduino", "Main"];

/// Why this cannot be a name in the code, if so.
pub fn bad_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("It needs a name.".into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.starts_with(|c: char| c.is_ascii_digit()) {
        return Some(format!("{name} cannot be a name in C++. Use letters without accents, digits and _, such as {}.", super::tidy_name(name)));
    }
    if KEYWORDS.contains(&name) {
        return Some(format!("{name} is a word of the language itself. Choose another name."));
    }
    if MACROS.contains(&name) {
        return Some(format!("{name} already means something in Arduino. Choose another name, such as {}.", name[..1].to_string() + &name[1..].to_lowercase() + "State"));
    }
    (name.starts_with("__") || name.trim_matches('_').is_empty()).then(|| "Names like this belong to the compiler. Choose another one.".into())
}

/// The same for the language of this machine.
pub fn name_error(m: &Machine, name: &str) -> Option<String> {
    if m.language == Language::SystemVerilog { verilog::bad_name(name) } else { bad_name(name) }
}

/// A bracket or quote that is not closed would swallow the code that follows.
pub fn unbalanced(code: &str) -> Option<String> {
    let mut open: Vec<char> = Vec::new();
    let mut rest = code.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '/' if rest.peek() == Some(&'/') => while rest.next_if(|c| *c != '\n').is_some() {},
            '/' if rest.peek() == Some(&'*') => {
                rest.next();
                let mut before = ' ';
                loop {
                    match rest.next() {
                        Some('/') if before == '*' => break,
                        Some(c) => before = c,
                        None => return Some("A comment that starts with /* does not end.".into()),
                    }
                }
            }
            '"' | '\'' => loop {
                match rest.next() {
                    Some('\\') => drop(rest.next()),
                    Some(x) if x == c => break,
                    Some('\n') | None => return Some(format!("A text that starts with {c} does not end on its line.")),
                    _ => {}
                }
            },
            '(' | '[' | '{' => open.push(c),
            ')' | ']' | '}' => {
                let wants = match c { ')' => '(', ']' => '[', _ => '{' };
                if open.pop() != Some(wants) {
                    return Some(format!("There is a {c} without its {wants}."));
                }
            }
            _ => {}
        }
    }
    open.last().map(|c| format!("The {c} is not closed."))
}

/// Everything that is wrong, the worst first.
pub fn check(m: &Machine) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut add = |severity, about: About, message: String| out.push(Finding { severity, about, message });
    let (error, warning, hint) = (Severity::Error, Severity::Warning, Severity::Hint);
    let circuit = m.language == Language::SystemVerilog;
    // There a single ' is part of a number, such as 8'd5.
    let unbalanced = |code: &str| if circuit { unbalanced(&code.replace('\'', " ")) } else { unbalanced(code) };
    if circuit {
        if let Some(why) = bad_name(&m.name).filter(|_| file_name(m) == "machine" && m.name != "Machine").or_else(|| verilog::bad_name(&file_name(m))) {
            add(error, About::Machine, format!("The machine: {why}"));
        }
        if !(1..=1_000_000_000).contains(&m.clock) {
            add(error, About::Machine, "The clock has 1 to 1000000000 beats in a second.".into());
        }
    } else if let Some(why) = bad_name(&m.name).or_else(|| TAKEN.contains(&m.name.as_str()).then(|| format!("{} is already the name of something else in Arduino programs. Choose another one.", m.name))) {
        add(error, About::Machine, format!("The machine: {why}"));
    } else if matches!(file_name(m).as_str(), "arduino" | "main" | "sketch") {
        add(error, About::Machine, format!("The file {}.h would clash with one of the project. Choose another name for the machine.", file_name(m)));
    }
    if m.states.is_empty() {
        add(error, About::Machine, "There is no state yet.".into());
        return out;
    }
    if m.state(&m.start).is_none() {
        add(error, About::Machine, if m.start.is_empty() { "No state is marked as the first one.".into() } else { format!("The first state, {}, does not exist.", m.start) });
    }
    if m.events.len() > MOST_EVENTS {
        add(error, About::Machine, format!("There can be up to {MOST_EVENTS} events."));
    }
    // Two names can become one constant in C.
    let mut constants: HashMap<String, String> = HashMap::new();
    let c = m.language == Language::C;
    let mut twice = |name: &str, constant: String| constants.insert(constant, name.into());
    for s in &m.states {
        let about = About::State(s.name.clone());
        if let Some(why) = name_error(m, &s.name) {
            add(error, about.clone(), format!("State {}: {why}", s.name));
        }
        if let Some(other) = twice(&s.name, if c { constant(&s.name) } else { s.name.clone() }) {
            add(error, about.clone(), if other == s.name { format!("Two states are called {}.", s.name) } else { format!("{} and {other} are the same name in C.", s.name) });
        }
        for (what, code) in [("When it begins", &s.enter), ("While it lasts", &s.during), ("When it ends", &s.exit)] {
            if let Some(why) = unbalanced(code) {
                add(error, about.clone(), format!("{}, \"{what}\": {why}", s.name));
            }
        }
    }
    for e in &m.events {
        if let Some(why) = if circuit { None } else { bad_name(e) } {
            add(error, About::Machine, format!("Event {e}: {why}"));
        }
        let name = if c { format!("EVENT_{}", constant(e)) } else { format!("event {e}") };
        if let Some(other) = twice(e, name) {
            add(error, About::Machine, if other == *e { format!("Two events are called {e}.") } else { format!("The names {e} and {other} are the same in C.") });
        }
        if !m.transitions.iter().any(|t| t.event == *e) {
            add(hint, About::Machine, format!("Nothing happens on the event {e}."));
        }
    }
    if let Some(why) = unbalanced(&m.begin) {
        add(error, About::Machine, format!("The code of begin: {why}"));
    }
    if let Some(why) = unbalanced(&m.variables) {
        add(error, About::Machine, format!("The variables: {why}"));
    }
    for i in m.includes.iter().filter(|_| !circuit).filter(|i| i.trim().is_empty() || i.contains(['\n', '\r', ';'])) {
        add(error, About::Machine, format!("{i} is not the name of a header file."));
    }
    let mut always: HashSet<&str> = HashSet::new();
    let mut seen: HashSet<(&str, String)> = HashSet::new();
    for (ix, t) in m.transitions.iter().enumerate() {
        let about = About::Transition(ix);
        let name = format!("{} to {}", if t.from == ANY { "Any state" } else { &t.from }, t.to);
        for end in [&t.from, &t.to] {
            if (end != ANY || std::ptr::eq(end, &t.to)) && m.state(end).is_none() {
                add(error, about.clone(), format!("{name}: there is no state {end}."));
            }
        }
        if !t.event.is_empty() && !m.events.contains(&t.event) {
            add(error, about.clone(), format!("{name}: there is no event {}.", t.event));
        }
        for (what, code) in [("the condition", &t.when), ("the time", &t.after), ("the code", &t.action)] {
            if let Some(why) = unbalanced(code) {
                add(error, about.clone(), format!("{name}, {what}: {why}"));
            }
        }
        for (what, code) in [("condition", &t.when), ("time", &t.after)] {
            if code.contains(';') || code.contains("//") || code.contains("/*") {
                add(error, about.clone(), format!("{name}: the {what} is one expression, without ; and comments."));
            }
        }
        if t.after.trim().starts_with('-') {
            add(error, about.clone(), format!("{name}: the time cannot be negative."));
        }
        if lone_equals(&t.when) {
            add(warning, about.clone(), format!("{name}: a single = in the condition changes the variable. To compare, write ==."));
        }
        let free = t.event.is_empty() && t.when.trim().is_empty() && t.after.trim().is_empty();
        if always.contains(t.from.as_str()) {
            add(warning, about.clone(), format!("{name} never happens, because one before it always does."));
        } else if !seen.insert((&t.from, t.label())) && !free {
            add(warning, about.clone(), format!("{name} never happens: one before it waits for the same."));
        }
        if free {
            always.insert(&t.from);
            let text = if t.from == ANY { format!("{name}: without an event, condition or time, the machine goes there at once and stays.") } else { format!("{name} happens at once, because it waits for nothing.") };
            add(if t.from == ANY { warning } else { hint }, about, text);
        }
    }
    // What can be reached from the first state.
    let mut reached: HashSet<&str> = HashSet::from([m.start.as_str()]);
    loop {
        let before = reached.len();
        for t in &m.transitions {
            if t.from == ANY || reached.contains(t.from.as_str()) {
                reached.insert(&t.to);
            }
        }
        if reached.len() == before {
            break;
        }
    }
    let anywhere = m.transitions.iter().any(|t| t.from == ANY);
    for s in &m.states {
        if !reached.contains(s.name.as_str()) && m.state(&m.start).is_some() {
            add(warning, About::State(s.name.clone()), format!("Nothing leads to {}.", s.name));
        } else if m.states.len() > 1 && !anywhere && !m.transitions.iter().any(|t| t.from == s.name && t.to != s.name) {
            add(hint, About::State(s.name.clone()), format!("Nothing leads out of {}. That is fine for a last state.", s.name));
        }
    }
    if circuit {
        out.extend(verilog::check(m).into_iter().map(|(severity, about, message)| Finding { severity, about, message }));
        // The simulator has the last word on the rest.
        if is_sound(&out) && let Some(why) = verilog::trouble(m) {
            out.push(Finding { severity: warning, about: About::Machine, message: why });
        }
    }
    out.sort_by_key(|f| f.severity);
    out
}

/// Whether the code can be written: nothing is wrong that would break it.
pub fn is_sound(findings: &[Finding]) -> bool {
    findings.iter().all(|f| f.severity != Severity::Error)
}

fn lone_equals(text: &str) -> bool {
    let b = text.as_bytes();
    (0..b.len()).any(|i| b[i] == b'=' && b.get(i + 1) != Some(&b'=') && !(i > 0 && b"=!<>+-*/%&|^".contains(&b[i - 1])))
}
