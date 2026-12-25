//! What is where in the Verilog and SPICE files of a project: modules, signals,
//! models and subcircuits. It serves the outline, completion, definitions, notes
//! under the pointer and the mistakes that are certain, without any other program.
//!
//! This reads lines and words, not the language: anything it does not understand
//! is passed over. What it says is wrong has to be wrong, so when in doubt it says nothing.

mod netlist;
mod verilog;

use crate::diagnostics::Diagnostic;
use crate::lsp::{Completion, Hover, Item, Position, Span, Target};
use crate::pins::Severity;
use crate::project::Project;
use crate::source::LineIndex;
use crate::syntax::lex::{Kind, Token, lex};
use crate::syntax::{Language, blocks, words};
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// Also programs and checkers.
    Module,
    Interface,
    Package,
    Class,
    Function,
    Task,
    /// `always`, `initial`, `analog` and `.control`.
    Process,
    /// A named `begin`.
    Block,
    Instance,
    Type,
    Macro,
    Port,
    Parameter,
    Signal,
    Constant,
    Subcircuit,
    Model,
    Element,
    /// `.tran` and its like.
    Analysis,
}

impl What {
    /// One word for lists.
    pub fn label(self) -> &'static str {
        match self {
            What::Module => "module",
            What::Interface => "interface",
            What::Package => "package",
            What::Class => "class",
            What::Function => "function",
            What::Task => "task",
            What::Process => "process",
            What::Block => "block",
            What::Instance => "instance",
            What::Type => "type",
            What::Macro => "macro",
            What::Port => "port",
            What::Parameter => "parameter",
            What::Signal => "signal",
            What::Constant => "constant",
            What::Subcircuit => "subcircuit",
            What::Model => "model",
            What::Element => "element",
            What::Analysis => "analysis",
        }
    }

    fn item(self) -> Item {
        match self {
            What::Function | What::Task | What::Subcircuit => Item::Function,
            What::Module | What::Interface | What::Class | What::Type | What::Package => Item::Type,
            What::Parameter | What::Constant | What::Macro | What::Model => Item::Constant,
            What::Port | What::Signal | What::Instance | What::Element => Item::Variable,
            What::Process | What::Block | What::Analysis => Item::Other,
        }
    }

    /// Whether it belongs in the outline, which would drown in signals.
    fn outlined(self) -> bool {
        !matches!(self, What::Port | What::Parameter | What::Signal | What::Constant | What::Element)
    }

    /// Whether other files can use it.
    fn shared(self) -> bool {
        matches!(self, What::Module | What::Interface | What::Package | What::Class | What::Macro | What::Subcircuit | What::Model)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub what: What,
    /// The code that makes it, on one line.
    pub detail: String,
    /// The comment above it or beside it.
    pub doc: String,
    /// Where the name is.
    pub span: Span,
    /// Its last line.
    pub end: u32,
    /// The symbol around it, as an index into the same list.
    pub parent: Option<usize>,
}

/// Another file that this one reads.
#[derive(Clone, Debug, PartialEq)]
struct Include {
    file: String,
    span: Span,
}

/// Something of another file or line that this one needs.
#[derive(Clone, Debug, PartialEq)]
enum Need {
    /// An element of this kind, and what may be the name of its model.
    Model { element: String, names: Vec<String> },
    Subcircuit { element: String, name: String, nodes: usize },
}

/// Where an element of a netlist connects to something.
#[derive(Debug)]
struct Node {
    name: String,
    /// The subcircuit around it, and the element.
    parent: Option<usize>,
    element: usize,
    token: usize,
}

/// All that is known about one text.
#[derive(Debug, Default)]
struct Contents {
    symbols: Vec<Symbol>,
    includes: Vec<Include>,
    problems: Vec<(Span, String)>,
    /// A block without its end or start. It counts only if no included file explains it.
    lone: Option<(Span, String)>,
    unsure: bool,
    /// Macros used here, and those made here that hide the start or end of a block.
    macros: HashSet<String>,
    hiding: Vec<String>,
    needs: Vec<(Span, Need)>,
    nodes: Vec<Node>,
    /// A netlist to run, not a part of one.
    whole: bool,
}

struct File {
    text: Arc<str>,
    language: Language,
    tokens: Vec<Token>,
    contents: Contents,
    /// The files it includes, in the same order as in `contents`.
    links: Vec<PathBuf>,
}

impl File {
    /// `from` is the language of the file that includes this one, whose name may say nothing.
    fn new(path: &Path, text: &str, from: Option<Language>) -> Self {
        let known = Language::by_name(path).is_hardware();
        let language = from.filter(|_| !known).unwrap_or_else(|| Language::of(path, text));
        let tokens = lex(language, text);
        let contents = match language {
            Language::Spice => netlist::read(text, &tokens),
            l if l.is_verilog() => verilog::read(l, text, &tokens),
            _ => Contents::default(),
        };
        Self { text: text.into(), language, tokens, contents, links: Vec::new() }
    }

    /// The symbols around a line, the innermost first.
    fn around(&self, line: u32) -> Vec<usize> {
        let all = &self.contents.symbols;
        let scopes: std::collections::BTreeSet<usize> = all.iter().filter_map(|s| s.parent).collect();
        let Some(inner) = scopes.into_iter().rev().find(|s| all[*s].span.start.line <= line && line <= all[*s].end) else { return Vec::new() };
        std::iter::successors(Some(inner), |s| all[*s].parent).collect()
    }

    /// The token at a place, or the one that ends there.
    fn token(&self, at: usize) -> Option<usize> {
        let i = self.tokens.partition_point(|t| (t.end as usize) < at);
        let here = |i: &usize| self.tokens.get(*i).is_some_and(|t| t.start as usize <= at);
        let named = |i: &usize| here(i) && self.tokens[*i].kind != Kind::Mark;
        // Between `a` and `)`, the name is meant.
        Some(i).filter(named).or(Some(i + 1).filter(named)).or(Some(i).filter(here))
    }

    fn word(&self, i: usize) -> &str {
        self.tokens.get(i).map_or("", |t| &self.text[t.range()])
    }
}

/// A line and column as an offset in bytes.
fn offset(text: &str, at: Position) -> usize {
    let start = match at.line {
        0 => 0,
        n => text.match_indices('\n').nth(n as usize - 1).map_or(text.len(), |(i, _)| i + 1),
    };
    let line = text[start..].split('\n').next().unwrap_or("");
    start + line.char_indices().nth(at.column as usize).map_or(line.len(), |(i, _)| i)
}

fn span(lines: &LineIndex, from: usize, to: usize) -> Span {
    let at = |o| {
        let (line, column) = lines.position(o);
        Position { line, column }
    };
    at(from)..at(to)
}

/// One line of code from several, without the space between.
fn squeeze(text: &str) -> String {
    const LONG: usize = 160;
    let mut out = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((cut, _)) = out.char_indices().nth(LONG) {
        out.truncate(cut);
        out.push_str("...");
    }
    out
}

fn same(language: Language, a: &str, b: &str) -> bool {
    if language == Language::Spice { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// The circuit files of a project, with unsaved text where there is any.
#[derive(Default)]
pub struct Index {
    root: PathBuf,
    files: BTreeMap<PathBuf, File>,
    /// Files outside the project that one inside includes. `None` could not be read.
    outside: BTreeMap<PathBuf, Option<File>>,
}

/// Larger ones, such as the models of a whole process, are not looked into.
const MAX_OUTSIDE: u64 = 8 << 20;
const MAX_INCLUDED: usize = 300;

impl Index {
    /// Reads what is new in a project. `open` has the files in the editors.
    pub fn refresh(&mut self, project: &Project, open: Vec<(PathBuf, String)>) {
        if self.root != project.root {
            *self = Self { root: project.root.clone(), ..Default::default() };
        }
        let mut now: BTreeMap<PathBuf, String> = project.sources_of(|p| Language::by_name(p).is_hardware()).into_iter().collect();
        now.extend(open.into_iter().filter(|(p, _)| Language::by_name(p).is_hardware()));
        self.files.retain(|p, _| now.contains_key(p));
        for (path, text) in now {
            self.update(&path, &text);
        }
        self.read_outside();
    }

    /// Takes in what a file says now. Returns whether it is one for this index.
    pub fn update(&mut self, path: &Path, text: &str) -> bool {
        if !Language::by_name(path).is_hardware() {
            return false;
        }
        match self.files.get(path) {
            Some(f) if *f.text == *text => {}
            _ => {
                let mut file = File::new(path, text, None);
                file.links = self.links(path, &file);
                self.files.insert(path.into(), file);
            }
        }
        true
    }

    /// Finds what the files include, also outside the project.
    fn read_outside(&mut self) {
        let mut before = std::mem::take(&mut self.outside);
        let links: Vec<Vec<PathBuf>> = self.files.iter().map(|(p, f)| self.links(p, f)).collect();
        let mut open = Vec::new();
        for (file, links) in self.files.values_mut().zip(links) {
            open.extend(links.iter().map(|l| (l.clone(), file.language)));
            file.links = links;
        }
        while let Some((path, from)) = open.pop() {
            if self.outside.contains_key(&path) || self.files.contains_key(&path) || self.outside.len() >= MAX_INCLUDED {
                continue;
            }
            let small = crate::disk::is_file(&path) && crate::disk::metadata(&path).is_ok_and(|m| m.len() <= MAX_OUTSIDE);
            let text = small.then(|| crate::disk::read_to_string(&path).ok()).flatten();
            let file = text.map(|t| {
                let mut file = match before.remove(&path).flatten() {
                    Some(f) if *f.text == *t => f,
                    _ => File::new(&path, &t, Some(from)),
                };
                file.links = self.links(&path, &file);
                file
            });
            if let Some(f) = &file {
                open.extend(f.links.iter().map(|l| (l.clone(), f.language)));
            }
            self.outside.insert(path, file);
        }
    }

    fn file(&self, path: &Path) -> Option<&File> {
        self.files.get(path).or_else(|| self.outside.get(path)?.as_ref())
    }

    fn links(&self, path: &Path, file: &File) -> Vec<PathBuf> {
        file.contents.includes.iter().map(|i| self.resolve(path, &i.file)).collect()
    }

    /// Where an included file is: beside the one that names it, in the project, or
    /// anywhere in it, because the folders to search are a matter of the simulator.
    fn resolve(&self, from: &Path, name: &str) -> PathBuf {
        let home = name.strip_prefix("~/").and_then(|n| Some(std::env::home_dir()?.join(n)));
        let wanted = home.unwrap_or_else(|| PathBuf::from(name.replace('\\', "/")));
        let beside = tidy(&from.parent().unwrap_or(&self.root).join(&wanted));
        let exists = |p: &PathBuf| self.files.contains_key(p) || crate::disk::is_file(p);
        if exists(&beside) {
            return beside;
        }
        let at_root = tidy(&self.root.join(&wanted));
        if exists(&at_root) {
            return at_root;
        }
        let plain: PathBuf = wanted.components().filter(|c| matches!(c, Component::Normal(_))).collect();
        self.files.keys().find(|p| p.ends_with(&plain)).cloned().unwrap_or(beside)
    }

    /// A file and all that it includes. The flag tells whether all of them could be read.
    fn closure(&self, path: &Path) -> (Vec<(&Path, &File)>, bool) {
        let Some((path, _)) = self.files.get_key_value(path) else { return (Vec::new(), false) };
        let (mut found, mut all, mut open) = (Vec::new(), true, vec![path]);
        let mut seen = HashSet::new();
        while let Some(path) = open.pop() {
            if !seen.insert(path) {
                continue;
            }
            let entry = self.files.get_key_value(path).or_else(|| {
                let (p, f) = self.outside.get_key_value(path)?;
                Some((p, f.as_ref()?))
            });
            let Some((path, file)) = entry else {
                all &= verilog::comes_with_the_simulator(path);
                continue;
            };
            open.extend(&file.links);
            found.push((path.as_path(), file));
        }
        (found, all)
    }

    // ---- Questions ----

    /// The parts of a file worth going to, in order, with how deep each one is.
    pub fn outline(&self, path: &Path) -> Vec<(usize, Symbol)> {
        let Some(f) = self.file(path) else { return Vec::new() };
        let all = &f.contents.symbols;
        let depth = |s: &Symbol| std::iter::successors(s.parent, |p| all[*p].parent).count();
        all.iter().filter(|s| s.what.outlined()).map(|s| (depth(s), s.clone())).collect()
    }

    pub fn language(&self, path: &Path) -> Option<Language> {
        self.file(path).map(|f| f.language)
    }

    /// What is certainly wrong, in all files of the project.
    pub fn problems(&self) -> Vec<Diagnostic> {
        let included: HashSet<&PathBuf> = self.files.values().flat_map(|f| &f.links).collect();
        let mut out = Vec::new();
        for (path, f) in &self.files {
            let mut add = |span: &Span, message: String| {
                out.push(Diagnostic { path: path.clone(), line: span.start.line, column: span.start.column, severity: Severity::Error, message });
            };
            for (span, message) in &f.contents.problems {
                add(span, message.clone());
            }
            if let Some((span, message)) = f.contents.lone.as_ref().filter(|_| !f.contents.unsure && (f.language == Language::Spice || !included.contains(path))) {
                let (all, complete) = self.closure(path);
                let settled = all.iter().all(|(p, f)| *p == path || !f.contents.unsure && f.contents.lone.is_none());
                if settled && (f.language == Language::Spice || complete && self.macros_known(f, &all)) {
                    add(span, message.clone());
                }
            }
            if f.contents.whole && !included.contains(path) && !f.contents.needs.is_empty() {
                netlist::unmet(self, path, f, &mut add);
            }
        }
        out
    }

    /// Whether every macro of a file is known and none hides the start or end of a block.
    fn macros_known(&self, f: &File, all: &[(&Path, &File)]) -> bool {
        let made: HashSet<&str> = all.iter().flat_map(|(_, f)| &f.contents.symbols).filter(|s| s.what == What::Macro).map(|s| s.name.as_str()).collect();
        let hiding: HashSet<&str> = all.iter().flat_map(|(_, f)| &f.contents.hiding).map(String::as_str).collect();
        f.contents.macros.iter().all(|m| (made.contains(m.as_str()) || verilog::is_standard(m)) && !hiding.contains(m.as_str()))
    }

    /// Everything called `name` that a file can use from elsewhere.
    fn shared<'a>(&'a self, language: Language, name: &'a str) -> impl Iterator<Item = (&'a Path, &'a File, usize)> {
        let outside = self.outside.iter().filter_map(|(p, f)| Some((p, f.as_ref()?)));
        self.files.iter().chain(outside).filter(move |(_, f)| (f.language == Language::Spice) == (language == Language::Spice)).flat_map(move |(p, f)| {
            let all = f.contents.symbols.iter().enumerate();
            all.filter(move |(_, s)| s.what.shared() && same(language, &s.name, name)).map(move |(i, _)| (p.as_path(), f, i))
        })
    }

    /// What the name at a token stands for.
    fn meant<'a>(&'a self, path: &'a Path, f: &'a File, token: usize) -> Option<(&'a Path, &'a File, usize)> {
        if f.language == Language::Spice { netlist::meant(self, path, f, token) } else { verilog::meant(self, path, f, token) }
    }

    pub fn definition(&self, path: &Path, at: Position) -> Vec<Target> {
        let Some((path, f)) = self.files.get_key_value(path).map(|(p, f)| (p.as_path(), f)) else { return Vec::new() };
        if let Some(i) = f.contents.includes.iter().find(|i| i.span.start <= at && at <= i.span.end) {
            let found = self.resolve(path, &i.file);
            let start = Position::default();
            return if crate::disk::is_file(&found) || self.files.contains_key(&found) { vec![Target { path: found, span: start..start }] } else { Vec::new() };
        }
        let Some(token) = f.token(offset(&f.text, at)) else { return Vec::new() };
        self.meant(path, f, token).map(|(p, f, s)| Target { path: p.into(), span: f.contents.symbols[s].span.clone() }).into_iter().collect()
    }

    pub fn hover(&self, path: &Path, at: Position) -> Option<Hover> {
        let (path, f) = self.files.get_key_value(path)?;
        let token = f.token(offset(&f.text, at))?;
        let t = &f.tokens[token];
        if matches!(t.kind, Kind::Comment | Kind::String | Kind::Title | Kind::Mark) {
            return None;
        }
        let text = match self.meant(path, f, token) {
            Some((from, g, s)) => describe(path, from, g, s),
            None if f.language == Language::Spice => netlist::explain(f, token)?,
            None => verilog::explain(f, token)?,
        };
        let range = t.range();
        Some(Hover { text, span: Some(span(&LineIndex::new(&f.text), range.start, range.end)) })
    }

    /// What could be typed at a place, best first.
    pub fn completion(&self, path: &Path, at: Position) -> Vec<Completion> {
        let Some(f) = self.files.get(path) else { return Vec::new() };
        let end = offset(&f.text, at);
        // Nothing to add inside a comment or a text.
        let within = f.tokens.partition_point(|t| (t.end as usize) < end);
        if let Some(t) = f.tokens.get(within)
            && (t.start as usize) < end
            && (matches!(t.kind, Kind::Comment | Kind::Title) || t.kind == Kind::String && end < t.end as usize)
        {
            return Vec::new();
        }
        let line = f.text[..end].rsplit('\n').next().unwrap_or("");
        let spice = f.language == Language::Spice;
        let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$') || spice && matches!(c, '.' | '#' | '-' | '+' | '!' | ':');
        let typed: String = line.chars().rev().take_while(|c| part(*c)).collect::<Vec<_>>().into_iter().rev().collect();
        let mut from = end - typed.len();
        if !spice && f.text[..from].ends_with('`') {
            from -= 1;
        }
        let typed = &f.text[from..end];
        let mut found = Found { typed, span: Position { line: at.line, column: at.column - typed.chars().count() as u32 }..at, seen: HashSet::new(), items: Vec::new() };
        if spice { netlist::complete(self, path, f, from, &mut found) } else { verilog::complete(self, path, f, from, &mut found) }
        found.items.sort_by(|a, b| (a.0, a.1.to_lowercase(), &a.1).cmp(&(b.0, b.1.to_lowercase(), &b.1)));
        found.items.truncate(100);
        found.items.into_iter().map(|i| i.2).collect()
    }
}

/// Without `.` and `..`, also for files that are not there.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            c => out.push(c),
        }
    }
    out
}

/// A symbol as Markdown: its code, its comment, and the file if it is another one.
fn describe(here: &Path, path: &Path, f: &File, symbol: usize) -> String {
    let all = &f.contents.symbols;
    let s = &all[symbol];
    let fence = if f.language == Language::Spice { "spice" } else { "verilog" };
    let mut code = s.detail.clone();
    if matches!(s.what, What::Module | What::Interface | What::Function | What::Task) {
        const MANY: usize = 24;
        let parts: Vec<&Symbol> = all.iter().filter(|c| c.parent == Some(symbol) && (c.what == What::Port || c.what == What::Parameter && c.detail.starts_with("parameter"))).collect();
        for p in parts.iter().take(MANY) {
            code.push_str(&format!("\n  {}", p.detail));
        }
        if parts.len() > MANY {
            code.push_str(&format!("\n  ... and {} more", parts.len() - MANY));
        }
    }
    let mut out = format!("```{fence}\n{code}\n```");
    if !s.doc.is_empty() {
        out.push_str(&format!("\n\n{}", s.doc));
    }
    if path != here {
        out.push_str(&format!("\n\nIn {}, line {}.", path.file_name().unwrap_or_default().to_string_lossy(), s.span.start.line + 1));
    }
    out
}

/// Collects completions that begin with what was typed.
struct Found<'a> {
    typed: &'a str,
    span: Span,
    seen: HashSet<String>,
    items: Vec<(u8, String, Completion)>,
}

impl Found<'_> {
    /// A lower `rank` comes first.
    fn add(&mut self, rank: u8, name: &str, insert: &str, kind: Item, detail: &str, doc: &str) {
        let fits = name.len() >= self.typed.len() && name.as_bytes()[..self.typed.len()].eq_ignore_ascii_case(self.typed.as_bytes());
        if name.is_empty() || !fits || !self.seen.insert(name.to_string()) {
            return;
        }
        self.items.push((rank, name.into(), Completion {
            label: name.into(),
            detail: detail.into(),
            doc: doc.into(),
            kind,
            insert: insert.into(),
            span: self.span.clone(),
        }));
    }

    fn symbol(&mut self, rank: u8, s: &Symbol) {
        self.add(rank, &s.name, &s.name, s.what.item(), &s.detail, &s.doc);
    }

    fn list(&mut self, rank: u8, list: words::List, kind: Item) {
        for (word, about) in list.iter() {
            self.add(rank, word, word, kind, about, "");
        }
    }
}

/// What a file's blocks lack, as a message at its place.
fn lone(text: &str, tokens: &[Token], lines: &LineIndex, found: &blocks::Blocks) -> Option<(Span, String)> {
    let lone = found.lone?;
    let range = tokens[lone.token].range();
    let word = &text[range.clone()];
    let message = match lone.before {
        _ if !lone.open => format!("This {word} ends nothing: what it belongs to is missing or has ended already."),
        Some(b) => {
            let (line, _) = lines.position(tokens[b].start as usize);
            format!("This {word} has no {} before the {} in line {}.", blocks::closer(word), &text[tokens[b].range()], line + 1)
        }
        None => format!("This {word} has no {}.", blocks::closer(word)),
    };
    Some((span(lines, range.start, range.end), message))
}

#[cfg(test)]
mod tests;
