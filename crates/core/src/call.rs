//! Help with the parameters of a function while its call is typed.

use crate::board::Board;
use crate::syntax::Language;
use crate::{api, source};
use std::ops::Range;

/// Words before a parenthesis that call nothing.
const NOT_CALLS: &[&str] = &[
    "if", "for", "while", "switch", "return", "catch", "match", "in", "else", "case", "do", "and", "or", "not", "let", "mut", "fn",
    "always", "initial", "analog", "begin", "repeat", "wait", "assign", "posedge", "negedge", "module", "sizeof", "decltype", "alignof",
];
/// Words before a name that only use it. Any other word there is a type, so the name is declared.
const NOT_TYPES: &[&str] = &["return", "else", "do", "new", "delete", "case", "goto", "throw", "in", "and", "or", "not", "begin", "assign", "co_return", "co_await"];

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// The start of the word that ends at `end`.
fn word_before(b: &[u8], end: usize) -> usize {
    end - b[..end].iter().rev().take_while(|c| is_word(**c)).count()
}

fn trimmed(b: &[u8], end: usize) -> usize {
    end - b[..end].iter().rev().take_while(|c| c.is_ascii_whitespace()).count()
}

/// The call around a place in the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// Such as `Serial.begin`.
    pub name: String,
    /// Where its opening parenthesis is, in bytes.
    pub open: usize,
    /// Which argument the place is in, counted from 0.
    pub argument: usize,
}

/// The innermost call whose parentheses are open at `at`.
pub fn around(text: &str, at: usize) -> Option<Call> {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let masked = source::mask(&text[..at]);
    let b = masked.as_bytes();
    let (mut depth, mut argument) = (0, 0);
    for i in (0..b.len()).rev() {
        match b[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
            b'(' => {
                let end = trimmed(b, i);
                let mut start = word_before(b, end);
                // A method can be called like a keyword: `Serial.begin`.
                let method = [".", "->", "::"].iter().any(|j| masked[..start].ends_with(j));
                if start < end && (method || !NOT_CALLS.contains(&&masked[start..end])) {
                    // `motor.set`, `motor->set` and `Motor::set` are one name.
                    loop {
                        let joint = [".", "->", "::"].iter().find(|j| masked[..start].ends_with(**j)).map_or(0, |j| j.len());
                        let before = word_before(b, start - joint);
                        if joint == 0 || before == start - joint {
                            break;
                        }
                        start = before;
                    }
                    if !b[start].is_ascii_digit() {
                        return Some(Call { name: masked[start..end].into(), open: i, argument });
                    }
                }
                // Parentheses that only group, so the call is further out.
                argument = 0;
            }
            b'[' => argument = 0,
            // A list of values can be an argument. Any other brace holds statements.
            b'{' if matches!(b[..trimmed(b, i)].last(), Some(b'(' | b',')) => argument = 0,
            b'{' => return None,
            b';' if depth == 0 => return None,
            b',' if depth == 0 => argument += 1,
            _ => {}
        }
    }
    None
}

/// One way to call a function.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signature {
    /// Its declaration on one line.
    pub label: String,
    /// Where the parameters are in the label, in bytes.
    pub parameters: Vec<Range<usize>>,
    /// Markdown about the function, and about each parameter.
    pub doc: String,
    pub about: Vec<String>,
}

impl Signature {
    /// Reads a declaration, whose parameters follow `name`.
    pub fn read(label: &str, name: &str, doc: &str) -> Option<Self> {
        let masked = source::mask(label);
        let open = masked.find(&format!("{name}("))? + name.len() + 1;
        let mut parameters = source::arguments(&masked, open);
        if let [only] = &parameters[..] && &label[only.clone()] == "void" {
            parameters.clear();
        }
        Some(Self { label: label.into(), about: vec![String::new(); parameters.len()], parameters, doc: doc.into() })
    }

    /// The parameter that takes an argument. The last one can take all that follow.
    pub fn parameter(&self, argument: usize) -> Option<usize> {
        let last = self.parameters.len().checked_sub(1)?;
        let open = self.label[self.parameters[last].clone()].contains("...");
        (argument <= last || open).then_some(argument.min(last))
    }

    /// The label before, in and after the parameter for an argument.
    pub fn parts(&self, argument: usize) -> [&str; 3] {
        let at = self.parameter(argument).map_or(self.label.len()..self.label.len(), |p| self.parameters[p].clone());
        [&self.label[..at.start], &self.label[at.clone()], &self.label[at.end..]]
    }
}

/// The ways to call one function, and the one that the language server prefers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Help {
    pub signatures: Vec<Signature>,
    pub best: usize,
}

impl Help {
    /// The one to show: the best that has a parameter for this argument.
    pub fn shown(&self, argument: usize) -> usize {
        let fits = |i: &usize| self.signatures.get(*i).is_some_and(|s| s.parameter(argument).is_some());
        std::iter::once(self.best).chain(0..self.signatures.len()).find(fits).unwrap_or(self.best.min(self.signatures.len().saturating_sub(1)))
    }

    fn of(signatures: Vec<Signature>) -> Option<Self> {
        (!signatures.is_empty()).then_some(Self { signatures, best: 0 })
    }
}

/// What Solder's own notes say about an Arduino function on this board.
pub fn arduino(name: &str, board: &Board) -> Option<Help> {
    let item = api::lookup(name, board)?;
    Help::of(Signature::read(item.declared(board), item.name, &item.about(board)).into_iter().collect())
}

/// The functions with this name that a text declares, for when no language server answers.
pub fn declared(language: Language, text: &str, name: &str) -> Option<Help> {
    if !(matches!(language, Language::Cpp | Language::Rust) || language.is_verilog()) {
        return None;
    }
    let short = name.rsplit(['.', ':', '>']).next().filter(|n| !n.is_empty())?;
    let masked = source::mask(text);
    let b = masked.as_bytes();
    let mut found: Vec<Signature> = Vec::new();
    for (i, _) in masked.match_indices(short) {
        let end = i + short.len();
        let open = end + b[end..].iter().take_while(|c| c.is_ascii_whitespace()).count();
        if word_before(b, i) != i || b.get(open) != Some(&b'(') {
            continue;
        }
        // `Motor::set` in the file where the class's functions are written.
        let mut start = i;
        while masked[..start].ends_with("::") {
            start = word_before(b, start - 2);
        }
        let before = trimmed(b, start);
        let word = &masked[word_before(b, before)..before];
        let typed = !word.is_empty() && !NOT_TYPES.contains(&word) || before < start && b[..before].ends_with(b"*") || b[..before].ends_with(b"&") || b[..before].ends_with(b">");
        let parameters = source::arguments(&masked, open + 1);
        // `Servo motor(9)` makes a variable: its arguments are values, without a type.
        let types = parameters.iter().all(|p| {
            let p = &masked[p.clone()];
            p == "void" || p == "self" || p == "&self" || p == "&mut self" || p == "..." || !p.starts_with(|c: char| c.is_ascii_digit()) && p.contains([' ', '*', '&', ':'])
        });
        if !typed || !types || language == Language::Rust && word != "fn" {
            continue;
        }
        let mut depth = 0;
        let Some(close) = b[open..].iter().position(|c| {
            depth += (*c == b'(') as i32 - (*c == b')') as i32;
            depth == 0
        }).map(|n| open + n + 1) else { continue };
        let after = masked[close..].trim_start();
        let result = after.strip_prefix("->").filter(|_| language == Language::Rust).map(|r| r.split(['{', ';']).next().unwrap_or("").trim());
        if result.is_none() && !(after.starts_with(['{', ';', ':']) || ["const", "override", "noexcept", "where"].iter().any(|w| after.starts_with(w))) {
            continue;
        }
        let line = text[..start].rfind(['\n', ';', '{', '}']).map_or(0, |n| n + 1);
        let mut label = text[line..close].split_whitespace().collect::<Vec<_>>().join(" ").replace("( ", "(").replace(" )", ")");
        if let Some(r) = result {
            label += &format!(" -> {r}");
        }
        let label = label.replacen(&format!("{short} ("), &format!("{short}("), 1);
        let Some(mut s) = Signature::read(&label, short, &comment_above(&text[..line])) else { continue };
        // A method's caller does not pass `self`.
        if s.parameters.first().is_some_and(|p| s.label[p.clone()].trim_start_matches(['&', ' ']).trim_start_matches("mut ") == "self") {
            s.parameters.remove(0);
            s.about.remove(0);
        }
        // A header and its source say the same, and one of them may explain it.
        let same = |o: &&mut Signature| o.parameters.len() == s.parameters.len() && o.parameters.iter().zip(&s.parameters).all(|(a, b)| o.label[a.clone()] == s.label[b.clone()]);
        match found.iter_mut().find(same) {
            Some(o) if o.doc.is_empty() => o.doc = s.doc,
            Some(_) => {}
            None => found.push(s),
        }
    }
    Help::of(found)
}

/// The `//` comment that ends just above.
fn comment_above(before: &str) -> String {
    let before = before.strip_suffix('\n').unwrap_or(before);
    let mut lines: Vec<&str> = before.lines().rev().map_while(|l| l.trim().strip_prefix("//")).map(|l| l.trim_start_matches(['/', '!']).trim()).collect();
    lines.reverse();
    lines.join(" ").trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BOARDS;

    /// The call at `|`.
    fn at(text: &str) -> Option<(String, usize)> {
        let i = text.find('|').unwrap();
        around(&text.replacen('|', "", 1), i).map(|c| (c.name, c.argument))
    }

    fn is(text: &str, name: &str, argument: usize) {
        assert_eq!(at(text), Some((name.into(), argument)), "{text}");
    }

    #[test]
    fn the_call_and_the_argument_are_found_while_typing() {
        is("void setup() {\n  pinMode(|", "pinMode", 0);
        is("void setup() {\n  pinMode(2, |)", "pinMode", 1);
        is("  Serial.begin(|115200);", "Serial.begin", 0);
        is("queue.wait(|", "queue.wait", 0);
        is("robot->left.set (a, b,\n  |", "robot->left.set", 2);
        is("let m = Motor::new(1, |", "Motor::new", 1);
        // Commas in strings, comments, lists and other calls are not this call's.
        is("Serial.printf(\"é, %d (\", /* a, b */ map(x, 1, 2), v[1], |", "Serial.printf", 3);
        is("f(1, g(2, 3, |", "g", 2);
        is("f(1, g(2, 3), (a + |", "f", 2);
        is("play({1, 2, |", "play", 0);
        is("printf(\"a, b|", "printf", 0);
        is("x = $random(|", "$random", 0);
        for none in ["pinMode|(2)", "pinMode(2)|;", "if (a == |", "void setup() {|", "f(1);\n|", "f(1, 2;\n  x|", "|", "for (int i = 0; i < |", "// f(|", "x = (1 + |"] {
            assert_eq!(at(none), None, "{none}");
        }
    }

    #[test]
    fn a_declaration_shows_the_parameter_for_each_argument() {
        let s = Signature::read("size_t Serial.printf(const char *format, ...)", "Serial.printf", "").unwrap();
        assert_eq!(s.parts(0), ["size_t Serial.printf(", "const char *format", ", ...)"]);
        assert_eq!((s.parts(1)[1], s.parts(5)[1]), ("...", "..."));
        let s = Signature::read("void go(int (*done)(int, int), long ms)", "go", "").unwrap();
        assert_eq!((s.parts(0)[1], s.parts(1)[1], s.parts(2)[1]), ("int (*done)(int, int)", "long ms", ""));
        assert!(Signature::read("int rest(void)", "rest", "").unwrap().parameters.is_empty());
        let help = arduino("pinMode", &BOARDS[0]).unwrap();
        assert_eq!(help.signatures[0].parts(1)[1], "uint8_t mode");
        assert!(help.signatures[0].doc.contains("INPUT_PULLUP"));
        assert_eq!(arduino("nothing", &BOARDS[0]), None);
        // Every note can be read this way.
        for i in api::ITEMS {
            assert!(Signature::read(i.signature, i.name, "").is_some(), "{}", i.name);
        }
    }

    #[test]
    fn the_shown_form_has_room_for_the_argument() {
        let of = |l: &str| Signature::read(l, "f", "").unwrap();
        let help = Help { signatures: vec![of("f(int a)"), of("f(int a, int b)")], best: 0 };
        assert_eq!((help.shown(0), help.shown(1), help.shown(2)), (0, 1, 0));
        assert_eq!(Help::default().shown(0), 0);
    }

    #[test]
    fn functions_of_the_project_are_known_without_a_server() {
        let text = "#include \"x.h\"\nint old;\n// Turns the wheel,\n// -255 to 255.\nvoid setSpeed(int speed,\n              bool brake = false) {\n  if (speed) setSpeed(0, true);\n}\nServo arm(9);\nclass Motor {\n  float turn(float by) const { return by; }\n  float turn(int a, int b);\n};\nvoid loop() { return setSpeed(1); }\n";
        let one = |name: &str| declared(Language::Cpp, text, name);
        let help = one("setSpeed").unwrap();
        assert_eq!(help.signatures.len(), 1, "{help:?}");
        assert_eq!(help.signatures[0].label, "void setSpeed(int speed, bool brake = false)");
        assert_eq!(help.signatures[0].parts(1)[1], "bool brake = false");
        assert_eq!(help.signatures[0].doc, "Turns the wheel, -255 to 255.");
        assert_eq!(one("left.turn").unwrap().signatures.len(), 2);
        assert_eq!((one("arm"), one("speed"), one("missing")), (None, None, None));

        let rust = "impl Motor {\n    /// How fast.\n    pub fn set(&mut self, speed: i32) -> bool {\n        self.set(1)\n    }\n}\n";
        let help = declared(Language::Rust, rust, "motor.set").unwrap();
        assert_eq!(help.signatures[0].label, "pub fn set(&mut self, speed: i32) -> bool");
        assert_eq!((help.signatures.len(), help.signatures[0].parts(0)[1]), (1, "speed: i32"));

        let verilog = "function automatic int add(input int a, input int b);\n  add = a + b;\nendfunction\nassign y = add(1, 2);\n";
        assert_eq!(declared(Language::SystemVerilog, verilog, "add").unwrap().signatures[0].parts(1)[1], "input int b");
        assert_eq!(declared(Language::Spice, text, "setSpeed"), None);
    }
}
