//! Colours for Verilog and SPICE. The editor takes them only from tree-sitter
//! grammars, and none for these languages is small, so this one has no rules: its
//! scanner reads the whole file at once with `solder_core::syntax` and hands the
//! words over one by one.

use solder_core::syntax::{Language, lex};
use std::ffi::{c_char, c_void};
use std::ops::Range;
use termite::{Error, Session, SyntaxLanguageFn, SyntaxProfile};

/// The tokens of grammar/grammar.js.
const NAMES: [&str; 9] = ["start", "comment", "string", "number", "keyword", "type", "function", "property", "plain"];
const START: u16 = 0;
const PLAIN: u16 = 8;
/// The editor compares every coloured word with every other one, so with more of
/// them each key would be felt.
const MOST: usize = 4000;
/// What long files give up, the least useful first. Comments and keywords stay.
const DISPENSABLE: [&str; 5] = ["number", "property", "string", "type", "function"];

/// The profile for a file, if the editor has colours for it.
pub fn profile(language: Language) -> Option<&'static str> {
    match language {
        // The editor brings no grammars for these.
        Language::Text | Language::Cmake => None,
        l => Some(l.name()),
    }
}

pub fn prepare(session: &mut Session) -> Result<(), Error> {
    let query: String = NAMES[1..8].iter().map(|n| format!("({n}) @{n}\n")).collect();
    for (language, grammar) in grammars() {
        session.register_syntax_grammar(language.name(), grammar)?;
        session.define_syntax_profile(language.name(), SyntaxProfile::new(language.name(), "solder").query(query.clone()))?;
    }
    Ok(())
}

/// `TSLexer` of grammar/tree_sitter/parser.h.
#[repr(C)]
struct Lexer {
    lookahead: i32,
    result: u16,
    advance: unsafe extern "C" fn(*mut Lexer, bool),
    mark_end: unsafe extern "C" fn(*mut Lexer),
    column: unsafe extern "C" fn(*mut Lexer) -> u32,
    is_at_range_start: unsafe extern "C" fn(*const Lexer) -> bool,
    eof: unsafe extern "C" fn(*const Lexer) -> bool,
}

struct Scanner {
    language: Language,
    /// The length of each word in characters, and its token.
    words: Vec<(u32, u16)>,
    /// How many of them are done. `None` before the start.
    done: Option<u32>,
}

/// The words of a file with everything between them.
fn words(language: Language, text: &str) -> Vec<(u32, u16)> {
    let token = |name: &str| NAMES.iter().position(|n| *n == name);
    let mut painted: Vec<(Range<usize>, usize)> = Vec::new();
    for t in lex::lex(language, text) {
        let Some(token) = t.kind.paint().and_then(token) else { continue };
        match painted.last_mut() {
            // Nobody sees the colour of a space.
            Some((range, before)) if *before == token && text[range.end..t.range().start].trim().is_empty() => range.end = t.range().end,
            _ => painted.push((t.range(), token)),
        }
    }
    for less in DISPENSABLE {
        if painted.len() > MOST {
            painted.retain(|(_, t)| Some(*t) != token(less));
        }
    }
    painted.truncate(MOST);
    let mut out = Vec::new();
    let mut at = 0;
    for (range, token) in painted.into_iter().chain([(text.len()..text.len(), PLAIN as usize)]) {
        for (part, token) in [(at..range.start, PLAIN), (range.clone(), token as u16)] {
            if !part.is_empty() {
                out.push((text[part].chars().count() as u32, token));
            }
        }
        at = range.end;
    }
    out
}

impl Scanner {
    /// # Safety
    /// `lexer` comes from tree-sitter, and is valid during the call.
    unsafe fn scan(&mut self, lexer: *mut Lexer) -> bool {
        unsafe {
            let (advance, eof) = ((*lexer).advance, (*lexer).eof);
            let Some(done) = self.done else {
                // The first token is empty. What is read after its end is only a look ahead.
                ((*lexer).mark_end)(lexer);
                let mut text = String::new();
                while !eof(lexer) {
                    text.push(char::from_u32((*lexer).lookahead as u32).unwrap_or(char::REPLACEMENT_CHARACTER));
                    advance(lexer, false);
                }
                self.words = words(self.language, &text);
                self.done = Some(0);
                (*lexer).result = START;
                return true;
            };
            let Some((length, token)) = self.words.get(done as usize).copied() else { return false };
            for _ in 0..length {
                if eof(lexer) {
                    return false;
                }
                advance(lexer, false);
            }
            ((*lexer).mark_end)(lexer);
            (*lexer).result = token;
            self.done = Some(done + 1);
            true
        }
    }
}

/// The scanner's functions, under the names from build.rs.
#[unsafe(no_mangle)]
unsafe extern "C" fn solder_scanner_destroy(scanner: *mut c_void) {
    drop(unsafe { Box::from_raw(scanner.cast::<Scanner>()) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn solder_scanner_scan(scanner: *mut c_void, lexer: *mut Lexer, _: *const bool) -> bool {
    unsafe { (*scanner.cast::<Scanner>()).scan(lexer) }
}

/// Only the place in the list, as the list stays the same for one text.
#[unsafe(no_mangle)]
unsafe extern "C" fn solder_scanner_serialize(scanner: *mut c_void, buffer: *mut c_char) -> u32 {
    let Some(done) = (unsafe { (*scanner.cast::<Scanner>()).done }) else { return 0 };
    unsafe { buffer.cast::<[u8; 4]>().write_unaligned(done.to_ne_bytes()) };
    4
}

#[unsafe(no_mangle)]
unsafe extern "C" fn solder_scanner_deserialize(scanner: *mut c_void, buffer: *const c_char, length: u32) {
    let done = (length == 4).then(|| u32::from_ne_bytes(unsafe { buffer.cast::<[u8; 4]>().read_unaligned() }));
    unsafe { (*scanner.cast::<Scanner>()).done = done };
}

/// Each copy of the grammar makes its scanner with its own function, which is how
/// the scanner learns the language.
macro_rules! copies {
    ($($language:ident, $grammar:ident, $create:ident;)*) => {
        unsafe extern "C" {
            $(fn $grammar() -> *const ();)*
        }

        $(#[unsafe(no_mangle)]
        extern "C" fn $create() -> *mut c_void {
            Box::into_raw(Box::new(Scanner { language: Language::$language, words: Vec::new(), done: None })).cast()
        })*

        fn grammars() -> Vec<(Language, SyntaxLanguageFn)> {
            vec![$((Language::$language, unsafe { SyntaxLanguageFn::from_raw($grammar) }),)*]
        }
    };
}

copies! {
    SystemVerilog, solder_systemverilog, solder_systemverilog_create;
    Verilog, solder_verilog, solder_verilog_create;
    VerilogA, solder_verilog_a, solder_verilog_a_create;
    VerilogAms, solder_verilog_ams, solder_verilog_ams_create;
    Spice, solder_spice, solder_spice_create;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_cover_the_whole_file() {
        for text in ["", "é", "module é; // ü\n", "a = 8'hF;"] {
            let words = words(Language::Verilog, text);
            assert_eq!(words.iter().map(|w| w.0 as usize).sum::<usize>(), text.chars().count(), "{text}");
        }
        assert_eq!(words(Language::Verilog, "wire a; // é"), [(4, 5), (4, PLAIN), (4, 1)]);
    }

    #[test]
    fn every_colour_has_a_token() {
        for kind in lex::Kind::PAINTED {
            assert!(NAMES[1..8].contains(&kind.paint().unwrap()));
        }
    }

    #[test]
    fn long_files_keep_the_colours_that_help_most() {
        let kinds = |text: &str| words(Language::Verilog, text).iter().map(|w| w.1).collect::<std::collections::BTreeSet<u16>>();
        let line = "assign a = 1 + $clog2(2); // x\n";
        assert_eq!(kinds(line), [1, 3, 4, 6, PLAIN].into());
        assert_eq!(kinds(&line.repeat(1200)), [1, 4, 6, PLAIN].into());
        let long = words(Language::Verilog, &line.repeat(10_000));
        assert_eq!(long.iter().filter(|w| w.1 != PLAIN).count(), MOST);
        assert_eq!(long.iter().map(|w| w.0 as usize).sum::<usize>(), line.len() * 10_000);
    }
}
