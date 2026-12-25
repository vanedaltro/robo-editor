//! Modules, signals and the like of Verilog, SystemVerilog, Verilog-A and Verilog-AMS.

use super::{Contents, File, Found, Include, Index, Symbol, What, lone, span, squeeze};
use crate::lsp::Item;
use crate::source::LineIndex;
use crate::syntax::lex::{Kind, Token};
use crate::syntax::{Language, blocks, words};
use std::collections::HashMap;
use std::path::Path;

struct Reader<'a> {
    text: &'a str,
    /// Without comments, so an index here is not one into the file's tokens.
    tokens: Vec<Token>,
    /// What ends the block that starts at a token, among `tokens`.
    ends: HashMap<usize, usize>,
    lines: LineIndex<'a>,
    /// Comments that have a line for themselves by their last line, and those beside code by their first.
    above: HashMap<u32, (u32, &'a str)>,
    beside: HashMap<u32, &'a str>,
    out: Contents,
    /// What is open, with the token that ends it.
    scopes: Vec<(usize, usize)>,
    /// The ports in the header of the module being read.
    ports: HashMap<&'a str, usize>,
}

pub fn read(language: Language, text: &str, tokens: &[Token]) -> Contents {
    let found = blocks::find(language, text, tokens);
    let lines = LineIndex::new(text);
    let (mut above, mut beside) = (HashMap::new(), HashMap::new());
    let mut last = u32::MAX;
    let mut kept = Vec::with_capacity(tokens.len());
    let mut places = vec![0; tokens.len() + 1];
    for (i, t) in tokens.iter().enumerate() {
        places[i] = kept.len();
        // Positions are only needed near comments, and each one counts characters.
        if t.kind == Kind::Comment {
            let start = lines.position(t.start as usize).0;
            let end = lines.position(t.end as usize).0;
            if last == start { beside.insert(start, &text[t.range()]) } else { above.insert(end, (start, &text[t.range()])).map(|a| a.1) };
        } else {
            kept.push(*t);
            if tokens.get(i + 1).is_some_and(|n| n.kind == Kind::Comment) {
                last = lines.position(t.end as usize).0;
            }
        }
    }
    let ends = found.ends.iter().map(|(a, b)| (places[*a], places[*b])).collect();
    let mut out = Contents { lone: lone(text, tokens, &lines, &found), unsure: found.unsure, ..Default::default() };
    out.hiding = found.hiding;
    let mut r = Reader { text, tokens: kept, ends, lines, above, beside, out, scopes: Vec::new(), ports: HashMap::new() };
    r.run();
    r.out
}

/// Words that may come before a declaration without being its type.
const BEFORE: &[&str] = &["static", "automatic", "const", "local", "protected", "virtual", "rand", "randc", "extern", "pure", "default", "global", "static"];

/// Words that begin a declaration of names, other than those with the colour of types.
const DECLARES: &[&str] = &["input", "output", "inout", "ref", "parameter", "localparam", "specparam", "aliasparam", "ground", "branch", "struct", "union", "enum"];

impl<'a> Reader<'a> {
    fn word(&self, i: usize) -> &'a str {
        self.tokens.get(i).map_or("", |t| &self.text[t.range()])
    }

    fn kind(&self, i: usize) -> Option<Kind> {
        self.tokens.get(i).map(|t| t.kind)
    }

    /// The code from one token up to another, on one line.
    fn code(&self, from: usize, to: usize) -> String {
        let (Some(a), Some(b)) = (self.tokens.get(from), to.checked_sub(1).and_then(|t| self.tokens.get(t))) else { return String::new() };
        if a.start >= b.end {
            return String::new();
        }
        let text = &self.text[a.start as usize..b.end as usize];
        if text.contains("//") || text.contains("/*") {
            return squeeze(&(from..to).map(|i| self.word(i)).collect::<Vec<_>>().join(" "));
        }
        squeeze(text)
    }

    /// The end of a group that opens at `i`, just behind its last bracket.
    fn past(&self, i: usize) -> usize {
        let mut depth = 0;
        for j in i..self.tokens.len() {
            match self.word(j) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                // A bracket is missing, so this is as good as any place.
                "endmodule" | "endclass" | "endpackage" | "endinterface" => return j,
                _ => {}
            }
            if depth <= 0 {
                return j + 1;
            }
        }
        self.tokens.len()
    }

    /// The semicolon that ends the statement at `i`.
    fn semicolon(&self, mut i: usize) -> usize {
        while i < self.tokens.len() {
            match self.word(i) {
                ";" | "endmodule" | "endclass" | "endpackage" | "endinterface" => return i,
                "(" | "[" | "{" => i = self.past(i),
                _ => i += 1,
            }
        }
        i
    }

    fn doc(&self, line: u32) -> String {
        let clean = |c: &str| {
            let lines = c.trim_start_matches("/*").trim_end_matches("*/").lines();
            lines.map(|l| l.trim().trim_start_matches(['/', '*', '!', '<']).trim()).filter(|l| !l.is_empty() && !l.chars().all(|c| !c.is_alphanumeric())).collect::<Vec<_>>().join(" ")
        };
        if let Some(c) = self.beside.get(&line) {
            return super::squeeze(&clean(c));
        }
        let (mut line, mut found) = (line, Vec::new());
        while let Some((start, c)) = line.checked_sub(1).and_then(|l| self.above.get(&l)) {
            found.push(clean(c));
            line = *start;
            if found.len() == 8 {
                break;
            }
        }
        found.reverse();
        super::squeeze(&found.join(" "))
    }

    fn add(&mut self, what: What, name: usize, detail: String, end: Option<usize>) -> usize {
        let t = self.tokens[name];
        self.named(what, self.word(name).to_string(), t, detail, end)
    }

    fn named(&mut self, what: What, name: String, at: Token, detail: String, end: Option<usize>) -> usize {
        let span = span(&self.lines, at.start as usize, at.end as usize);
        let end = end.and_then(|e| self.tokens.get(e)).map_or(span.end.line, |t| self.lines.position(t.start as usize).0);
        let doc = self.doc(span.start.line);
        self.out.symbols.push(Symbol { name, what, detail, doc, span, end, parent: self.scopes.last().map(|s| s.0) });
        self.out.symbols.len() - 1
    }

    fn run(&mut self) {
        // Whether a statement may begin here.
        let mut fresh = true;
        let mut i = 0;
        while i < self.tokens.len() {
            while self.scopes.last().is_some_and(|s| s.1 <= i) {
                self.scopes.pop();
            }
            let word = self.word(i);
            let kind = self.tokens[i].kind;
            let start = i;
            i += 1;
            match kind {
                Kind::Directive => {
                    i = self.directive(start, word);
                    fresh = true;
                }
                _ if self.word(start.wrapping_sub(1)) == "." => fresh = false,
                Kind::Keyword | Kind::Type => match word {
                    "module" | "macromodule" | "connectmodule" | "program" | "checker" | "interface" | "package" | "class" | "primitive" | "discipline" | "nature" | "paramset" | "connectrules" | "config" => {
                        i = self.unit(start, word);
                        fresh = true;
                    }
                    "function" | "task" if fresh || self.ends.contains_key(&start) => {
                        i = self.routine(start, word);
                        fresh = true;
                    }
                    "typedef" => {
                        i = self.typedef(start);
                        fresh = true;
                    }
                    "always" | "always_ff" | "always_comb" | "always_latch" | "initial" | "final" | "analog" if fresh => {
                        if self.word(i) == "function" {
                            continue;
                        }
                        // `always @(posedge clk)`, without what it does.
                        let mut head = i;
                        if self.word(head) == "initial" {
                            head += 1;
                        }
                        if self.word(head) == "@" {
                            head += 1;
                            head = if self.word(head) == "(" { self.past(head) } else { head + 1 };
                        }
                        let detail = self.code(start, head);
                        let body = (head..self.tokens.len()).take_while(|j| !matches!(self.word(*j), ";")).find(|j| self.word(*j) == "begin");
                        let end = body.and_then(|b| self.ends.get(&b)).copied().or_else(|| Some(self.semicolon(head)));
                        self.named(What::Process, detail.clone(), self.tokens[start], detail, end);
                        i = head;
                        fresh = true;
                    }
                    "begin" | "fork" => {
                        if self.word(i) == ":" && self.kind(i + 1) == Some(Kind::Name) {
                            let end = self.ends.get(&start).copied();
                            let detail = format!("{word} : {}", self.word(i + 1));
                            let s = self.add(What::Block, i + 1, detail, end);
                            if let Some(e) = end {
                                self.scopes.push((s, e));
                            }
                            i += 2;
                        }
                        fresh = true;
                    }
                    "import" | "export" | "modport" | "assign" | "constraint" => {
                        i = self.semicolon(start);
                        fresh = false;
                    }
                    w if BEFORE.contains(&w) => {}
                    w if (fresh || self.word(start.wrapping_sub(1)) == "(" && self.word(start.wrapping_sub(2)) == "for")
                        && (kind == Kind::Type || DECLARES.contains(&w)) && !matches!(w, "void" | "signed" | "unsigned") =>
                    {
                        let end = self.semicolon(start);
                        self.declare(start, end, false);
                        i = end;
                        fresh = false;
                    }
                    w => fresh = matches!(w, "generate" | "else" | "specify" | "endgenerate") || w.starts_with("end") || w.starts_with("join"),
                },
                Kind::Name if fresh => {
                    fresh = false;
                    // A label, as in `check: assert`.
                    if self.word(i) == ":" && self.word(i + 1) != ":" {
                        i += 1;
                        fresh = true;
                    } else if let Some(end) = self.instance_or_variable(start) {
                        i = end;
                    }
                }
                _ => fresh = matches!(word, ";" | ")" ) || fresh && matches!(word, "(" | "*"),
            }
        }
    }

    fn directive(&mut self, start: usize, word: &str) -> usize {
        let next = start + 1;
        match word {
            "`define" => {
                let end = blocks::after_define(self.text, &self.tokens, start);
                if next < end {
                    let detail = self.code(start, end);
                    self.add(What::Macro, next, detail, Some(end - 1));
                }
                return end.max(next);
            }
            "`include" => {
                if let Some(t) = self.tokens.get(next).filter(|t| t.kind == Kind::String) {
                    let file = self.word(next).trim_matches('"').to_string();
                    let span = span(&self.lines, t.start as usize, t.end as usize);
                    self.out.includes.push(Include { file, span });
                    return next + 1;
                }
                // `include <name>, or by a macro.
                self.out.unsure = true;
            }
            "`ifdef" | "`ifndef" | "`elsif" | "`undef" => return next + 1,
            "`timescale" | "`default_nettype" | "`pragma" | "`line" | "`begin_keywords" | "`default_discipline" | "`default_transition" | "`unconnected_drive" => {
                let end = self.text[self.tokens[start].range().start..].find('\n').map_or(self.text.len(), |n| self.tokens[start].start as usize + n);
                return next + self.tokens[next..].partition_point(|t| (t.start as usize) < end);
            }
            "`else" | "`endif" | "`resetall" | "`celldefine" | "`endcelldefine" | "`nounconnected_drive" | "`end_keywords" | "`undefineall" | "`__FILE__" | "`__LINE__" => {}
            _ => {
                self.out.macros.insert(word[1..].to_string());
                if self.word(next) == "(" {
                    return self.past(next);
                }
            }
        }
        next
    }

    /// A module or whatever else has a name, ports and an end.
    fn unit(&mut self, start: usize, word: &str) -> usize {
        let mut name = start + 1;
        while matches!(self.word(name), "automatic" | "static") {
            name += 1;
        }
        let Some(end) = self.ends.get(&start).copied().or_else(|| {
            // Without its end it still has contents, but only while it really starts something.
            (self.kind(name) == Some(Kind::Definition) && self.out.lone.is_some()).then_some(self.tokens.len())
        }) else {
            return start + 1;
        };
        if !matches!(self.kind(name), Some(Kind::Definition | Kind::Name)) {
            return start + 1;
        }
        let what = match word {
            "package" => What::Package,
            "interface" => What::Interface,
            "class" => What::Class,
            "discipline" | "nature" => What::Type,
            _ => What::Module,
        };
        let detail = self.code(start, name + 1);
        let s = self.add(what, name, detail, Some(end.min(self.tokens.len().saturating_sub(1))));
        self.scopes.push((s, end));
        self.ports.clear();
        let mut i = name + 1;
        while i < end {
            match self.word(i) {
                ";" => return i,
                "#" if self.word(i + 1) == "(" => {
                    let close = self.past(i + 1);
                    self.declare(i + 2, close.saturating_sub(1), true);
                    i = close;
                }
                "(" => {
                    let close = self.past(i);
                    if what != What::Class {
                        self.declare(i + 1, close.saturating_sub(1), true);
                    }
                    i = close;
                }
                _ => i += 1,
            }
        }
        i
    }

    fn routine(&mut self, start: usize, word: &str) -> usize {
        let mut open = start + 1;
        while open < self.tokens.len() && !matches!(self.word(open), "(" | ";" | "endmodule") {
            open = if self.word(open) == "[" || self.word(open) == "#" && self.word(open + 1) == "(" { self.past(open + usize::from(self.word(open) == "#")) } else { open + 1 };
        }
        let name = open - 1;
        if !matches!(self.kind(name), Some(Kind::Name | Kind::Definition)) && self.word(name) != "new" || name == start {
            return start + 1;
        }
        let close = if self.word(open) == "(" { self.past(open) } else { open };
        let end = self.ends.get(&start).copied();
        let detail = self.code(start, name + 1);
        let s = self.add(if word == "task" { What::Task } else { What::Function }, name, detail, end);
        if close > open {
            // Those of a mere declaration belong to it as well.
            self.scopes.push((s, end.unwrap_or(close)));
            self.declare(open + 1, close - 1, true);
        } else if let Some(e) = end {
            self.scopes.push((s, e));
        }
        close
    }

    fn typedef(&mut self, start: usize) -> usize {
        let end = self.semicolon(start);
        // `typedef struct packed {...} name;` and `typedef logic [7:0] name;`
        let mut name = end;
        while name > start && matches!(self.word(name), ";" | "]" | "[" | ":") || self.kind(name) == Some(Kind::Number) && name > start {
            name -= 1;
        }
        if self.kind(name) == Some(Kind::Name) {
            let detail = self.code(start, name + 1);
            self.add(What::Type, name, detail, Some(end));
        }
        self.enumerate(start, name);
        end
    }

    /// The names inside `enum {A, B = 2}`.
    fn enumerate(&mut self, from: usize, to: usize) {
        let Some(e) = (from..to).find(|i| self.word(*i) == "enum") else { return };
        let Some(open) = (e..to).find(|i| self.word(*i) == "{") else { return };
        let close = self.past(open).min(to + 1);
        let mut i = open + 1;
        while i < close {
            if self.kind(i) == Some(Kind::Name) {
                let mut end = i;
                while end < close && !matches!(self.word(end), "," | "}") {
                    end = if matches!(self.word(end), "(" | "{" | "[") { self.past(end) } else { end + 1 };
                }
                let detail = format!("enum {}", self.code(i, end));
                self.add(What::Constant, i, detail, None);
                i = end;
            }
            i += 1;
        }
    }

    /// The names that a declaration or a list of ports makes.
    fn declare(&mut self, from: usize, to: usize, list: bool) {
        let to = to.min(self.tokens.len());
        self.enumerate(from, to);
        let (mut what, mut kind) = (What::Signal, String::new());
        let module = self.scopes.last().map(|s| s.0);
        let mut i = from;
        while i < to {
            // One name with its type before it and its value after it.
            let (piece, mut name, mut value) = (i, None, false);
            while i < to && self.word(i) != "," {
                match self.word(i) {
                    "(" | "[" | "{" => {
                        let end = self.past(i);
                        if !value && self.word(i) == "{" {
                            name = None;
                        }
                        i = end.max(i + 1);
                        continue;
                    }
                    "=" | "from" | "exclude" => value = true,
                    // Another list of the same kind, as in `input a; output b;`, is not expected here.
                    ";" => break,
                    _ if !value && self.kind(i) == Some(Kind::Name) => name = Some(i),
                    _ => {}
                }
                i += 1;
            }
            let stop = i;
            i += 1;
            let Some(name) = name else { continue };
            if name > piece {
                let first = self.word(piece);
                what = match first {
                    "input" | "output" | "inout" | "ref" => What::Port,
                    "parameter" | "localparam" | "specparam" | "aliasparam" => What::Parameter,
                    _ if list && self.word(from.wrapping_sub(2)) == "#" => What::Parameter,
                    _ if list => What::Port,
                    _ => What::Signal,
                };
                kind = self.code(piece, name);
            } else if list && kind.is_empty() {
                what = if self.word(from.wrapping_sub(2)) == "#" { What::Parameter } else { What::Port };
            }
            let value = if what == What::Parameter { self.code(name, stop) } else { self.word(name).to_string() };
            let detail = if kind.is_empty() { value } else { format!("{kind} {value}") };
            // `module m(a); input a;` says the same name twice, and the second place says more.
            let port = self.ports.get(self.word(name)).copied().filter(|p| !list && self.out.symbols[*p].parent == module);
            match port {
                Some(port) if what == What::Port => {
                    let t = self.tokens[name];
                    let span = span(&self.lines, t.start as usize, t.end as usize);
                    let doc = self.doc(span.start.line);
                    let s = &mut self.out.symbols[port];
                    (s.end, s.span, s.doc, s.detail) = (span.end.line, span, doc, detail);
                }
                // `output q; reg q;` is one signal.
                Some(_) => {}
                None => {
                    let s = self.add(what, name, detail, None);
                    if list && what == What::Port {
                        self.ports.insert(self.word(name), s);
                    }
                }
            }
        }
    }

    /// `counter #(.W(8)) u1 (...)`, or `state_t state;`. Returns where it ends.
    fn instance_or_variable(&mut self, start: usize) -> Option<usize> {
        let mut i = start + 1;
        while self.word(i) == ":" && self.word(i + 1) == ":" {
            i += 3;
        }
        let kind_end = i;
        if self.word(i) == "#" {
            i = if self.word(i + 1) == "(" { self.past(i + 1) } else { i + 2 };
        }
        while self.word(i) == "[" {
            i = self.past(i);
        }
        if self.kind(i) != Some(Kind::Name) {
            return None;
        }
        let name = i;
        let mut after = name + 1;
        while self.word(after) == "[" {
            after = self.past(after);
        }
        let kind = self.code(start, kind_end);
        match self.word(after) {
            "(" => {
                let end = self.semicolon(after);
                let mut at = name;
                // Several of one kind: `buf4 a(...), b(...);`
                while at < end && self.kind(at) == Some(Kind::Name) {
                    let detail = format!("{kind} {}", self.word(at));
                    self.add(What::Instance, at, detail, Some(end));
                    while at < end && self.word(at) != "," {
                        at = if matches!(self.word(at), "(" | "[") { self.past(at) } else { at + 1 };
                    }
                    at += 1;
                }
                Some(end)
            }
            ";" | "," | "=" => {
                let end = self.semicolon(after);
                self.declare(start, end, false);
                Some(end)
            }
            _ => None,
        }
    }
}

/// Files that every tool for Verilog-A has, so nobody keeps them in a project.
pub fn comes_with_the_simulator(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| matches!(n, "disciplines.vams" | "constants.vams" | "discipline.h" | "disciplines.h" | "constants.h" | "driver_access.vams"))
}

/// The macros of `constants.vams`, such as `` `M_PI `` and `` `P_Q ``.
pub fn is_standard(name: &str) -> bool {
    name.starts_with("M_") || name.starts_with("P_")
}

// ---- Questions ----

/// The instance whose brackets a token is in, as `(name of its module, is it #(...))`,
/// when the token follows a dot there.
fn connected<'a>(f: &'a File, token: usize) -> Option<(&'a str, bool)> {
    let before = |mut i: usize| loop {
        i = i.checked_sub(1)?;
        if f.tokens[i].kind != Kind::Comment {
            return Some(i);
        }
    };
    let dot = before(token)?;
    if f.word(dot) != "." || !before(dot).is_some_and(|b| matches!(f.word(b), "(" | ",")) {
        return None;
    }
    // Back over a group in brackets, to the bracket that opens it.
    let open = |mut i: usize| {
        let mut depth = 0;
        loop {
            match f.word(i) {
                ")" | "]" | "}" => depth += 1,
                "(" | "[" | "{" if depth == 0 => return Some(i),
                "(" | "[" | "{" => depth -= 1,
                ";" => return None,
                _ => {}
            }
            i = before(i)?;
        }
    };
    let start = open(before(dot)?)?;
    let mut i = before(start)?;
    if f.word(i) == "#" {
        return Some((f.word(before(i)?), true));
    }
    while f.word(i) == "]" {
        i = before(open(before(i)?)?)?;
    }
    i = before(i)?;
    if f.word(i) == ")" {
        i = before(open(before(i)?)?)?;
        i = if f.word(i) == "#" { before(i)? } else { return None };
    }
    (f.tokens[i].kind == Kind::Name).then(|| (f.word(i), false))
}

/// Whether `name::` stands before a token, and which name that is.
fn package(f: &File, token: usize) -> Option<&str> {
    (token >= 3 && f.word(token - 1) == ":" && f.word(token - 2) == ":").then(|| f.word(token - 3))
}

fn child(f: &File, parent: usize, name: &str) -> Option<usize> {
    f.contents.symbols.iter().position(|s| s.parent == Some(parent) && s.name == name)
}

pub fn meant<'a>(index: &'a Index, path: &'a Path, f: &'a File, token: usize) -> Option<(&'a Path, &'a File, usize)> {
    let t = f.tokens[token];
    let word = f.word(token);
    let all = &f.contents.symbols;
    // The one in this file, if there are several.
    let near = |name: &'a str| index.shared(f.language, name).min_by_key(|(p, _, _)| *p != path);
    match t.kind {
        Kind::Directive => {
            let name = word.strip_prefix('`')?;
            return index.shared(f.language, name).filter(|(_, g, i)| g.contents.symbols[*i].what == What::Macro).min_by_key(|(p, _, _)| *p != path);
        }
        Kind::Name | Kind::Definition => {}
        _ => return None,
    }
    if let Some((module, parameter)) = connected(f, token) {
        let (p, g, m) = near(module)?;
        let wanted = if parameter { What::Parameter } else { What::Port };
        let s = g.contents.symbols.iter().position(|s| s.parent == Some(m) && s.name == word && s.what == wanted)?;
        return Some((p, g, s));
    }
    if let Some(name) = package(f, token) {
        let (p, g, parent) = near(name)?;
        return Some((p, g, child(g, parent, word)?));
    }
    if token > 0 && f.word(token - 1) == "." {
        // A field or something inside an instance, whose type is not followed.
        return None;
    }
    let line = crate::source::LineIndex::new(&f.text).position(t.start as usize).0;
    let around = f.around(line);
    let local = around.iter().find_map(|s| child(f, *s, word)).or_else(|| all.iter().position(|s| s.parent.is_none() && s.name == word));
    // The names of an enum inside a block of its own belong to whoever can see the type.
    if let Some(s) = local.or_else(|| around.iter().copied().find(|s| all[*s].name == word)) {
        return Some((path, f, s));
    }
    if let Some(found) = index.shared(f.language, word).next() {
        return Some(found);
    }
    // What a package offers, if this file asks for it.
    let (files, _) = index.closure(path);
    for (p, g) in files {
        if let Some(s) = g.contents.symbols.iter().position(|s| s.parent.is_none() && s.name == word) {
            return Some((p, g, s));
        }
    }
    imported(f).into_iter().find_map(|name| {
        let (p, g, parent) = near(name)?;
        Some((p, g, child(g, parent, word)?))
    })
}

/// The packages of `import name::*;`.
fn imported(f: &File) -> Vec<&str> {
    let words = f.tokens.iter().enumerate().filter(|(_, t)| t.kind == Kind::Keyword && &f.text[t.range()] == "import");
    let mut found: Vec<&str> = words.map(|(i, _)| f.word(i + 1)).collect();
    found.dedup();
    found
}

pub fn explain(f: &File, token: usize) -> Option<String> {
    let word = f.word(token);
    let lists: Vec<words::List> = match f.tokens[token].kind {
        Kind::Directive => vec![&words::DIRECTIVES],
        Kind::Keyword | Kind::Type => words::keywords(f.language),
        Kind::Function if word.starts_with('$') => tasks(f.language),
        Kind::Function => vec![&words::ANALOG_FUNCTIONS],
        _ => return None,
    };
    let about = lists.iter().rev().find_map(|l| l.iter().find(|(w, _)| *w == word))?.1;
    Some(format!("`{word}`\n\n{about}"))
}

fn tasks(language: Language) -> Vec<words::List> {
    match language {
        Language::VerilogA => vec![&words::ANALOG_TASKS],
        Language::VerilogAms => vec![&words::TASKS, &words::ANALOG_TASKS],
        _ => vec![&words::TASKS],
    }
}

pub fn complete(index: &Index, path: &Path, f: &File, from: usize, found: &mut Found) {
    if found.typed.starts_with('`') {
        for (word, about) in words::DIRECTIVES.iter() {
            found.add(1, word, word, Item::Keyword, about, "");
        }
        for (_, g) in index.files.iter() {
            for s in g.contents.symbols.iter().filter(|s| s.what == What::Macro) {
                let name = format!("`{}", s.name);
                found.add(0, &name, &name, Item::Constant, &s.detail, &s.doc);
            }
        }
        return;
    }
    if found.typed.starts_with('$') {
        for l in tasks(f.language) {
            found.list(0, l, Item::Function);
        }
        return;
    }
    if found.typed.starts_with(|c: char| c.is_ascii_digit()) {
        return;
    }
    // The first token that is not before the typed word.
    let token = f.tokens.partition_point(|t| (t.start as usize) < from);
    if token > 0 && f.word(token - 1) == "." {
        // Only the ports of an instance are known here. `connected` looks at the dot alone.
        if let Some((module, parameter)) = connected(f, token)
            && let Some((_, g, m)) = index.shared(f.language, module).next()
        {
            let wanted = if parameter { What::Parameter } else { What::Port };
            for (i, s) in g.contents.symbols.iter().filter(|s| s.parent == Some(m) && s.what == wanted).enumerate() {
                if !s.detail.starts_with("localparam") {
                    found.symbol(i.min(250) as u8, s);
                }
            }
        }
        return;
    }
    if let Some(name) = package(f, token) {
        if let Some((_, g, p)) = index.shared(f.language, name).next() {
            g.contents.symbols.iter().filter(|s| s.parent == Some(p)).for_each(|s| found.symbol(0, s));
        }
        return;
    }
    let all = &f.contents.symbols;
    let line = found.span.start.line;
    let around = f.around(line);
    let named = |s: &&Symbol| !matches!(s.what, What::Process | What::Macro);
    for s in all.iter().filter(named) {
        if s.parent.is_some_and(|p| around.contains(&p)) {
            found.symbol(0, s);
        } else if s.parent.is_none() {
            found.symbol(1, s);
        }
    }
    for name in imported(f) {
        if let Some((_, g, p)) = index.shared(f.language, name).next() {
            g.contents.symbols.iter().filter(|s| s.parent == Some(p)).for_each(|s| found.symbol(1, s));
        }
    }
    if f.language != Language::SystemVerilog && f.language != Language::Verilog {
        found.list(2, &words::ANALOG_FUNCTIONS, Item::Function);
        for word in ["electrical", "thermal", "voltage", "current"] {
            found.add(3, word, word, Item::Type, "A discipline of disciplines.vams", "");
        }
    }
    for (_, g) in index.files.iter().filter(|(p, _)| *p != path) {
        for s in g.contents.symbols.iter().filter(|s| s.what.shared() && !matches!(s.what, What::Macro | What::Subcircuit | What::Model)) {
            found.symbol(2, s);
        }
    }
    for l in words::keywords(f.language) {
        found.list(3, l, Item::Keyword);
    }
}
