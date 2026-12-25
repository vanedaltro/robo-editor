//! Cuts Verilog and SPICE into words, for colours and for [`crate::index`].
//!
//! There is a grammar for SystemVerilog, but it adds 23 MB to a program, and none
//! for Verilog-A or SPICE. Neither colours nor the index need more than words.

use super::Language;
use super::words;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Comment,
    String,
    Number,
    Keyword,
    /// A keyword for a kind of value, such as `wire`, or a kind of model, such as `npn`.
    Type,
    /// `$display`, or a function in an expression.
    Function,
    /// `` `define ``.
    Directive,
    /// What a module or function is called where it is made, and an element at the start of its line.
    Definition,
    /// The name before `=` in SPICE.
    Parameter,
    /// The first line of a netlist, which SPICE ignores.
    Title,
    Name,
    Mark,
}

impl Kind {
    pub const PAINTED: [Kind; 10] = [
        Kind::Comment, Kind::String, Kind::Number, Kind::Keyword, Kind::Type, Kind::Function, Kind::Directive,
        Kind::Definition, Kind::Parameter, Kind::Title,
    ];

    /// What the themes of both apps call it. Names and marks have no colour.
    pub fn paint(self) -> Option<&'static str> {
        Some(match self {
            Kind::Comment | Kind::Title => "comment",
            Kind::String => "string",
            Kind::Number => "number",
            Kind::Keyword | Kind::Directive => "keyword",
            Kind::Type => "type",
            Kind::Function | Kind::Definition => "function",
            Kind::Parameter => "property",
            Kind::Name | Kind::Mark => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// In bytes. Files of 4 GB are not for editors.
    pub start: u32,
    pub end: u32,
    pub kind: Kind,
}

impl Token {
    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// All words of a text, in order and without the space between them. Every token
/// starts and ends between two characters, whatever the text is.
pub fn lex(language: Language, text: &str) -> Vec<Token> {
    let mut out = Lexer { text, b: text.as_bytes(), at: 0, tokens: Vec::with_capacity(text.len() / 6) };
    match language {
        Language::Spice => out.spice(),
        l if l.is_verilog() => out.verilog(l),
        _ => {}
    }
    out.tokens
}

struct Lexer<'a> {
    text: &'a str,
    b: &'a [u8],
    at: usize,
    tokens: Vec<Token>,
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// Whether a byte ends a word of SPICE, where names may have almost anything in them.
fn ends_word(c: u8) -> bool {
    c.is_ascii_whitespace() || matches!(c, b',' | b'=' | b'(' | b')' | b'{' | b'}' | b'\'' | b'"' | b';')
}

impl Lexer<'_> {
    fn peek(&self, ahead: usize) -> u8 {
        self.b.get(self.at + ahead).copied().unwrap_or(0)
    }

    fn skip(&mut self, wanted: impl Fn(u8) -> bool) {
        while self.b.get(self.at).is_some_and(|c| wanted(*c)) {
            self.at += 1;
        }
    }

    fn push(&mut self, start: usize, kind: Kind) {
        self.tokens.push(Token { start: start as u32, end: self.at as u32, kind });
    }

    fn line_end(&self, from: usize) -> usize {
        self.b[from..].iter().position(|c| *c == b'\n').map_or(self.b.len(), |i| from + i)
    }

    // ---- Verilog ----

    fn verilog(&mut self, language: Language) {
        // Whether the next name is that of a new module or function.
        let mut names = false;
        while self.at < self.b.len() {
            let start = self.at;
            match self.b[start] {
                c if c.is_ascii_whitespace() => self.at += 1,
                b'/' if self.peek(1) == b'/' => {
                    self.at = self.line_end(start);
                    self.push(start, Kind::Comment);
                }
                b'/' if self.peek(1) == b'*' => {
                    self.at = self.text[start + 2..].find("*/").map_or(self.b.len(), |i| start + 2 + i + 2);
                    self.push(start, Kind::Comment);
                }
                b'"' => {
                    self.quoted();
                    self.push(start, Kind::String);
                }
                b'0'..=b'9' => {
                    self.number();
                    self.push(start, Kind::Number);
                }
                b'\'' => {
                    self.at += 1;
                    let known = self.based() || matches!(self.peek(0), b'0' | b'1' | b'x' | b'X' | b'z' | b'Z') && !is_word(self.peek(1)) && {
                        self.at += 1;
                        true
                    };
                    self.push(start, if known { Kind::Number } else { Kind::Mark });
                }
                b'\\' => {
                    self.skip(|c| !c.is_ascii_whitespace());
                    self.push(start, Kind::Name);
                }
                b'`' => {
                    self.at += 1;
                    self.skip(is_word);
                    self.push(start, Kind::Directive);
                }
                b'$' => {
                    self.at += 1;
                    self.skip(is_word);
                    self.push(start, if self.at > start + 1 { Kind::Function } else { Kind::Mark });
                }
                c if c.is_ascii_alphabetic() || c == b'_' => {
                    self.skip(is_word);
                    let word = &self.text[start..self.at];
                    let kind = words::verilog(language, word);
                    match kind {
                        Kind::Keyword => names = matches!(word, "module" | "macromodule" | "connectmodule" | "interface" | "package" | "program" | "class"
                            | "primitive" | "discipline" | "nature" | "checker" | "covergroup") || names && matches!(word, "automatic" | "static"),
                        Kind::Name if names => {
                            names = false;
                            self.push(start, Kind::Definition);
                            continue;
                        }
                        // `I` alone may be anything, but `I(` is a current.
                        Kind::Function if !self.text[self.at..].trim_start().starts_with('(') => {
                            self.push(start, Kind::Name);
                            continue;
                        }
                        _ => {}
                    }
                    self.push(start, kind);
                }
                c if c < 128 => {
                    self.at += 1;
                    names = false;
                    self.push(start, Kind::Mark);
                }
                _ => {
                    self.skip(|c| c >= 128);
                    self.push(start, Kind::Mark);
                }
            }
        }
    }

    /// A string on one line, unless a backslash carries it on.
    fn quoted(&mut self) {
        self.at += 1;
        while let Some(c) = self.b.get(self.at) {
            match c {
                b'"' => {
                    self.at += 1;
                    return;
                }
                b'\n' => return,
                // Only bytes of ASCII are ever jumped to, so no character is cut.
                b'\\' if self.peek(1) == b'\r' => self.at += 2,
                b'\\' if self.peek(1) < 128 => self.at += 1,
                _ => {}
            }
            self.at = (self.at + 1).min(self.b.len());
        }
    }

    fn number(&mut self) {
        let digit = |c: u8| c.is_ascii_digit() || c == b'_';
        self.skip(digit);
        if self.peek(0) == b'.' && self.peek(1).is_ascii_digit() {
            self.at += 1;
            self.skip(digit);
        }
        if matches!(self.peek(0), b'e' | b'E') && (self.peek(1).is_ascii_digit() || matches!(self.peek(1), b'+' | b'-') && self.peek(2).is_ascii_digit()) {
            self.at += 2;
            self.skip(digit);
        }
        // `10ns`, and `4.7k` in Verilog-A.
        self.skip(|c| c.is_ascii_alphabetic());
        if self.peek(0) == b'\'' {
            self.at += 1;
            if !self.based() {
                self.at -= 1;
            }
        }
    }

    /// The part of `8'hff` behind the apostrophe.
    fn based(&mut self) -> bool {
        let start = self.at;
        if matches!(self.peek(0), b's' | b'S') {
            self.at += 1;
        }
        if !matches!(self.peek(0).to_ascii_lowercase(), b'b' | b'o' | b'd' | b'h') {
            self.at = start;
            return false;
        }
        self.at += 1;
        let base = self.at;
        self.skip(|c| c == b' ');
        let digit = |c: u8| c.is_ascii_hexdigit() || matches!(c, b'x' | b'X' | b'z' | b'Z' | b'?' | b'_');
        if digit(self.peek(0)) { self.skip(digit) } else { self.at = base }
        true
    }

    // ---- SPICE ----

    fn spice(&mut self) {
        let mut control = false;
        let mut title = has_title(self.text);
        while self.at < self.b.len() {
            let start = self.at;
            let end = self.line_end(start);
            self.skip(|c| c.is_ascii_whitespace() && c != b'\n');
            let first = self.at;
            let line = self.text[first..end].trim_end();
            let is_title = std::mem::take(&mut title);
            if line.is_empty() {
            } else if is_title {
                self.at = first + line.len();
                self.push(first, Kind::Title);
            } else if line.starts_with('*') {
                self.at = first + line.len();
                self.push(first, Kind::Comment);
            } else if control {
                control = !line.get(..5).is_some_and(|w| w.eq_ignore_ascii_case(".endc"));
                self.card(first + line.len(), true);
            } else {
                control = line.get(..8).is_some_and(|w| w.eq_ignore_ascii_case(".control"));
                self.card(first + line.len(), false);
            }
            self.at = (end + 1).min(self.b.len());
        }
    }

    /// One line, or one command between `.control` and `.endc`.
    fn card(&mut self, end: usize, control: bool) {
        let mut first = true;
        // Inside `{}` or `''` there are operators between names.
        let mut quoted = false;
        let mut braces = 0u32;
        let model = self.text.get(self.at..self.at + 6).is_some_and(|w| w.eq_ignore_ascii_case(".model"));
        while self.at < end {
            let start = self.at;
            let c = self.b[start];
            let spaced = start == 0 || self.b[start - 1].is_ascii_whitespace();
            if c.is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            let next = if start + 1 < end { self.b[start + 1] } else { b'\n' };
            if c == b';' && !control || spaced && !first && (c == b'$' && next.is_ascii_whitespace() || c == b'/' && next == b'/') {
                self.at = end;
                self.push(start, Kind::Comment);
                return;
            }
            let inside = quoted || braces > 0 || control;
            match c {
                b'+' if first => {
                    self.at += 1;
                    self.push(start, Kind::Mark);
                    first = false;
                    continue;
                }
                b'"' => {
                    let close = self.b[start + 1..end].iter().position(|c| *c == b'"');
                    self.at = close.map_or(end, |i| start + 1 + i + 1);
                    self.push(start, Kind::String);
                }
                _ if ends_word(c) => {
                    match c {
                        b'\'' => quoted = !quoted,
                        b'{' => braces += 1,
                        b'}' => braces = braces.saturating_sub(1),
                        _ => {}
                    }
                    self.at += 1;
                    self.push(start, Kind::Mark);
                }
                _ if inside && c.is_ascii_punctuation() && !matches!(c, b'_' | b'.' | b'$' | b'@' | b'#') => {
                    self.at += 1;
                    self.push(start, Kind::Mark);
                }
                _ => {
                    if inside && c.is_ascii_digit() || c == b'.' && next.is_ascii_digit() {
                        self.skip(|c| c.is_ascii_alphanumeric() || c == b'.');
                        // `1e-9`.
                        if matches!(self.b[self.at - 1], b'e' | b'E') && matches!(self.peek(0), b'+' | b'-') && self.peek(1).is_ascii_digit() {
                            self.at += 1;
                            self.skip(|c| c.is_ascii_alphanumeric());
                        }
                    } else if inside {
                        self.at += 1;
                        self.skip(|c| !ends_word(c) && (!c.is_ascii_punctuation() || matches!(c, b'_' | b'.' | b'$' | b'@' | b'#' | b':')));
                    } else {
                        self.skip(|c| !ends_word(c));
                    }
                    self.at = self.at.min(end);
                    let word = &self.text[start..self.at];
                    let rest = self.text[self.at..end].trim_start();
                    let kind = match () {
                        _ if first && control => if words::describe(&words::CONTROL, word).is_some() || word.starts_with('.') { Kind::Keyword } else { Kind::Name },
                        _ if first && word.starts_with('.') => Kind::Keyword,
                        _ if first => Kind::Definition,
                        _ if is_value(word) => Kind::Number,
                        _ if rest.starts_with('=') && !rest.starts_with("==") => Kind::Parameter,
                        _ if rest.starts_with('(') && words::describe(&words::FUNCTIONS, word).is_some() => Kind::Function,
                        _ if model && !inside && words::describe(&words::MODELS, word).is_some() => Kind::Type,
                        _ => Kind::Name,
                    };
                    self.push(start, kind);
                }
            }
            first = false;
        }
    }
}

/// Whether SPICE takes the first line for a title. It does so in a netlist, but not in
/// a file that another one includes, and only the content tells which one this is.
fn has_title(text: &str) -> bool {
    let first = text.lines().next().unwrap_or("").trim();
    if first.is_empty() || first.starts_with(['*', '.', '+']) {
        return false;
    }
    let mut words = first.split_whitespace();
    let name = words.next().unwrap_or("");
    let element = name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.contains(|c: char| c.is_ascii_digit()) && words.count() >= 3;
    !element || text.lines().any(|l| l.trim().eq_ignore_ascii_case(".end"))
}

/// Whether a word of SPICE is a number, such as `4.7k`, `-1e-3` or `10uF`.
pub fn is_value(word: &str) -> bool {
    let b = word.strip_prefix(['+', '-']).unwrap_or(word).as_bytes();
    let digits = |from: usize| b[from.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    let whole = digits(0);
    let mut at = whole;
    if b.get(at) == Some(&b'.') {
        let part = digits(at + 1);
        if whole + part == 0 {
            return false;
        }
        at += 1 + part;
    } else if whole == 0 {
        return false;
    }
    if matches!(b.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(at + 1), Some(b'+' | b'-')));
        let power = digits(at + 1 + sign);
        if power > 0 {
            at += 1 + sign + power;
        }
    }
    // The unit: letters, a percent sign, or a letter such as µ and Ω.
    b[at..].iter().all(|c| c.is_ascii_alphabetic() || *c == b'%' || *c >= 128)
}
