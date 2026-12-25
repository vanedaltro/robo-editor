//! Finds which word ends what another one starts: `module` and `endmodule`,
//! `begin` and `end`, `.subckt` and `.ends`.
//!
//! What does not match is only reported when there is no other explanation, such
//! as `` `ifdef `` around half a block or a macro that hides an `end`.

use super::Language;
use super::lex::{Kind, Token};
use std::collections::HashMap;

/// A word without its partner, as an index into the tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lone {
    pub token: usize,
    /// It starts something, and this one ends what is around it: the end of the file if `None`.
    pub open: bool,
    pub before: Option<usize>,
}

#[derive(Debug, Default)]
pub struct Blocks {
    /// The token that ends the block that a token starts.
    pub ends: HashMap<usize, usize>,
    /// Only the first, because the others may follow from it.
    pub lone: Option<Lone>,
    /// The blocks cannot be told for certain, so `lone` may be wrong.
    pub unsure: bool,
    /// Names made with `` `define `` whose text starts or ends a block.
    pub hiding: Vec<String>,
}

/// What ends a block.
fn closers(word: &str) -> &'static [&'static str] {
    match word {
        "module" | "macromodule" | "connectmodule" => &["endmodule"],
        "interface" => &["endinterface"],
        "program" => &["endprogram"],
        "package" => &["endpackage"],
        "class" => &["endclass"],
        "function" => &["endfunction"],
        "task" => &["endtask"],
        "begin" => &["end"],
        "case" | "casex" | "casez" | "randcase" => &["endcase"],
        "fork" => &["join", "join_any", "join_none"],
        "generate" => &["endgenerate"],
        "covergroup" => &["endgroup"],
        "property" => &["endproperty"],
        "sequence" | "randsequence" => &["endsequence"],
        "clocking" => &["endclocking"],
        "checker" => &["endchecker"],
        "config" => &["endconfig"],
        "primitive" => &["endprimitive"],
        "table" => &["endtable"],
        "specify" => &["endspecify"],
        "discipline" => &["enddiscipline"],
        "nature" => &["endnature"],
        "connectrules" => &["endconnectrules"],
        "paramset" => &["endparamset"],
        _ => &[],
    }
}

/// The words that end a block started by `word`, for messages.
pub fn closer(word: &str) -> &'static str {
    match word.to_ascii_lowercase().as_str() {
        ".subckt" => ".ends",
        ".macro" => ".eom",
        ".control" => ".endc",
        ".if" => ".endif",
        w => closers(w).first().copied().unwrap_or("end"),
    }
}

fn is_closer(word: &str) -> bool {
    word == "end" || word.starts_with("join") || word.starts_with("end") && word.len() > 3
}

pub fn find(language: Language, text: &str, tokens: &[Token]) -> Blocks {
    match language {
        Language::Spice => spice(text, tokens),
        l if l.is_verilog() => verilog(text, tokens),
        _ => Blocks::default(),
    }
}

/// The first token after the `` `define `` at `i`, with its text and the lines that a backslash adds.
pub fn after_define(text: &str, tokens: &[Token], i: usize) -> usize {
    let b = text.as_bytes();
    let mut end = tokens[i].start as usize;
    loop {
        end += b[end..].iter().position(|c| *c == b'\n').unwrap_or(b.len() - end);
        let line = text[..end].trim_end_matches('\r');
        if end >= b.len() || !line.ends_with('\\') {
            break;
        }
        end += 1;
    }
    i + tokens[i..].partition_point(|t| (t.start as usize) < end)
}

#[derive(Default)]
struct Walk {
    /// What is open: the token and its word.
    stack: Vec<(usize, &'static [&'static str])>,
    out: Blocks,
}

impl Walk {
    fn close(&mut self, i: usize, word: &str) {
        match self.stack.iter().rposition(|(_, c)| c.contains(&word)) {
            Some(at) => {
                if let Some((inner, _)) = self.stack.get(at + 1..).and_then(|s| s.last()) {
                    self.out.lone.get_or_insert(Lone { token: *inner, open: true, before: Some(i) });
                }
                self.out.ends.insert(self.stack[at].0, i);
                self.stack.truncate(at);
            }
            None => {
                self.out.lone.get_or_insert(Lone { token: i, open: false, before: None });
            }
        }
    }

    fn finish(mut self) -> Blocks {
        if let Some((token, _)) = self.stack.last() {
            self.out.lone.get_or_insert(Lone { token: *token, open: true, before: None });
        }
        self.out
    }
}

fn verilog(text: &str, tokens: &[Token]) -> Blocks {
    let mut w = Walk::default();
    // The statement so far has a word that makes a function or class in it end at its semicolon.
    let mut only_named = false;
    let mut depth = 0i32;
    let mut before = "";
    // What was open at each `ifdef.
    let mut branches: Vec<(Vec<(usize, &'static [&'static str])>, i32)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        let word = &text[t.range()];
        i += 1;
        match t.kind {
            Kind::Comment => continue,
            Kind::Directive => {
                match word {
                    "`define" => {
                        let end = after_define(text, tokens, i - 1);
                        let hides = |t: &Token| t.kind == Kind::Keyword && (is_closer(&text[t.range()]) || !closers(&text[t.range()]).is_empty());
                        if tokens[i..end].iter().any(hides) {
                            w.out.hiding.push(text[tokens[i].range()].to_string());
                        }
                        i = end;
                    }
                    "`ifdef" | "`ifndef" => branches.push((w.stack.clone(), depth)),
                    "`elsif" | "`else" => {
                        if let Some((stack, d)) = branches.last() {
                            w.out.unsure |= w.stack != *stack || depth != *d;
                            w.stack.clone_from(stack);
                            depth = *d;
                        }
                    }
                    "`endif" => {
                        if let Some((stack, d)) = branches.pop() {
                            w.out.unsure |= w.stack != stack || depth != d;
                        }
                    }
                    // The rest may be encrypted.
                    "`protected" | "`protect" | "`begin_protected" => {
                        w.out.unsure = true;
                        return w.out;
                    }
                    "`pragma" if tokens.get(i).is_some_and(|t| &text[t.range()] == "protect") => {
                        w.out.unsure = true;
                        return w.out;
                    }
                    // Chooses whose words are reserved, which the lists here do not follow.
                    "`begin_keywords" => w.out.unsure = true,
                    _ => {}
                }
                continue;
            }
            Kind::Mark => {
                match word {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    ";" => only_named = false,
                    _ => {}
                }
            }
            Kind::Keyword | Kind::Type => {
                // Never inside parentheses, so one of those is missing its partner.
                if depth != 0 && matches!(word, "endmodule" | "module" | "endfunction" | "endtask" | "endclass" | "always" | "always_ff" | "always_comb" | "assign" | "initial") {
                    depth = 0;
                    w.out.unsure = true;
                }
                let next = || tokens[i..].iter().find(|t| t.kind != Kind::Comment).map_or("", |t| &text[t.range()]);
                match word {
                    _ if depth != 0 => {}
                    "extern" | "pure" | "import" | "export" | "typedef" | "modport" => only_named = true,
                    // Such as `assert property (...)`, `wait fork;`, and `virtual interface bus b;`.
                    "property" if matches!(before, "assert" | "assume" | "cover" | "restrict") => {}
                    "sequence" if before == "cover" => {}
                    "fork" if matches!(before, "wait" | "disable") => {}
                    "function" if before == "with" => {}
                    "interface" if before == "virtual" || next() == "class" => {}
                    "clocking" if before == "default" && {
                        let mut rest = tokens[i..].iter().filter(|t| t.kind != Kind::Comment);
                        rest.next().is_some_and(|t| t.kind == Kind::Name) && rest.next().is_some_and(|t| &text[t.range()] == ";")
                    } => {}
                    "function" | "task" | "class" | "interface" | "module" | "program" | "macromodule" if only_named => {}
                    _ if is_closer(word) => {
                        w.close(i - 1, word);
                        only_named = false;
                    }
                    _ => {
                        let c = closers(word);
                        if !c.is_empty() {
                            w.stack.push((i - 1, c));
                            only_named = false;
                        }
                    }
                }
            }
            _ => {}
        }
        before = word;
    }
    w.out.unsure |= !branches.is_empty();
    w.finish()
}

fn spice(text: &str, tokens: &[Token]) -> Blocks {
    let mut w = Walk::default();
    for (i, t) in tokens.iter().enumerate().filter(|(_, t)| t.kind == Kind::Keyword) {
        let word = &text[t.range()];
        if !word.starts_with('.') {
            continue;
        }
        match word.to_ascii_lowercase().as_str() {
            ".subckt" | ".macro" => w.stack.push((i, &[".ends", ".eom"])),
            ".control" => w.stack.push((i, &[".endc"])),
            // Either branch may hold half of something.
            ".if" => w.out.unsure = true,
            c @ (".ends" | ".eom" | ".endc") => w.close(i, c),
            _ => {}
        }
    }
    // ngspice takes a script without its end, and an end without a script.
    w.stack.retain(|(i, _)| !text[tokens[*i].range()].eq_ignore_ascii_case(".control"));
    w.out.lone = w.out.lone.filter(|l| !text[tokens[l.token].range()].to_ascii_lowercase().ends_with(['l', 'c']));
    w.finish()
}

/// First and last line of whatever can be folded, both counted from zero.
pub fn folds(language: Language, text: &str, tokens: &[Token]) -> Vec<(usize, usize)> {
    let mut starts = vec![0];
    starts.extend(text.bytes().enumerate().filter(|(_, c)| *c == b'\n').map(|(i, _)| i + 1));
    let line = |at: u32| starts.partition_point(|s| *s <= at as usize) - 1;
    let blocks = find(language, text, tokens);
    let pairs = blocks.ends.iter().map(|(a, b)| (line(tokens[*a].start), line(tokens[*b].start)));
    let comments = tokens.iter().filter(|t| t.kind == Kind::Comment && t.end - t.start > 4).map(|t| (line(t.start), line(t.end)));
    let mut all: Vec<_> = pairs.chain(comments).filter(|(a, b)| b > a).collect();
    // The larger one first, and one for each line.
    all.sort_by_key(|(a, b)| (*a, usize::MAX - b));
    all.dedup_by_key(|f| f.0);
    all
}
