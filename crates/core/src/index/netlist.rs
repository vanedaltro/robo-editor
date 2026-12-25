//! Subcircuits, models, elements and nodes of a SPICE netlist, by the line.
//!
//! This is an index, not a parser: values and formulas are left alone.

use super::{Contents, File, Found, Include, Index, Need, Node, Symbol, What, lone, span, squeeze};
use crate::lsp::{Item, Span};
use crate::source::LineIndex;
use crate::syntax::lex::{Kind, Token};
use crate::syntax::{Language, blocks, words};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A line with those that continue it.
struct Card {
    /// The tokens of the file, without comments and the plus signs.
    tokens: Vec<usize>,
}

/// What stands after the first word, up to the first `name=value`.
struct Arguments {
    /// The tokens of plain words.
    plain: Vec<usize>,
    /// There is a name with a value.
    named: bool,
    /// There are brackets, formulas or variables, so words cannot be counted.
    unsure: bool,
}

fn cards(text: &str, tokens: &[Token], lines: &LineIndex) -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    let mut last = u32::MAX;
    for (i, t) in tokens.iter().enumerate() {
        if matches!(t.kind, Kind::Comment | Kind::Title) {
            continue;
        }
        let line = lines.position(t.start as usize).0;
        if line != last {
            last = line;
            if t.kind == Kind::Mark && &text[t.range()] == "+" {
                continue;
            }
            out.push(Card { tokens: Vec::new() });
        }
        // A plus sign on the very first line continues nothing.
        if let Some(c) = out.last_mut() {
            c.tokens.push(i);
        }
    }
    out
}

fn arguments(text: &str, tokens: &[Token], card: &Card) -> Arguments {
    let mut out = Arguments { plain: Vec::new(), named: false, unsure: false };
    let word = |i: usize| card.tokens.get(i).map_or("", |t| &text[tokens[*t].range()]);
    for i in 1..card.tokens.len() {
        let w = word(i);
        if word(i + 1) == "=" || w.to_ascii_lowercase().ends_with("params:") || w.eq_ignore_ascii_case("optional:") {
            out.named = true;
            break;
        }
        match tokens[card.tokens[i]].kind {
            Kind::Mark if w == "," => {}
            Kind::Mark | Kind::String | Kind::Function => out.unsure = true,
            // HSPICE takes `$text` for a comment, ngspice for a name.
            _ if w.starts_with('$') => out.unsure = true,
            // After a bracket nothing is a node.
            _ if out.unsure => {}
            _ => out.plain.push(card.tokens[i]),
        }
    }
    out
}

/// How many nodes the element starts with, and how many words it has at least with its model.
fn needs(letter: char) -> (usize, usize) {
    match letter {
        'r' | 'c' | 'l' | 'v' | 'i' | 'b' | 'e' | 'g' | 'f' | 'h' => (2, 2),
        'd' => (2, 3),
        'w' => (2, 4),
        'j' | 'z' | 'q' => (3, 4),
        // A power MOSFET has no bulk.
        'm' => (3, 4),
        's' | 'o' => (4, 5),
        't' => (4, 4),
        _ => (0, 0),
    }
}

/// Where an element may name its model, among the words after its name.
fn model_at(letter: char, count: usize) -> std::ops::Range<usize> {
    let from = match letter {
        // A third node may stand for its temperature.
        'd' => 2,
        'j' | 'z' | 'w' => return 3..4.min(count),
        // With a substrate, a temperature node or none.
        'q' => 3,
        'm' => 3,
        's' | 'o' => return 4..5.min(count),
        _ => return 0..0,
    };
    from..count.min(if letter == 'd' { 4 } else { 8 })
}

const ANALYSES: &[&str] = &[".tran", ".ac", ".dc", ".op", ".noise", ".tf", ".disto", ".pz", ".sens", ".four", ".pss", ".sp", ".meas", ".measure"];

pub fn read(text: &str, tokens: &[Token]) -> Contents {
    let lines = LineIndex::new(text);
    let found = blocks::find(Language::Spice, text, tokens);
    let mut out = Contents { lone: lone(text, tokens, &lines, &found), unsure: found.unsure, ..Default::default() };
    let word = |t: usize| &text[tokens[t].range()];
    let place = |t: usize| span(&lines, tokens[t].start as usize, tokens[t].end as usize);
    let line_of = |t: usize| lines.position(tokens[t].start as usize).0;
    // Comments by the line they end in.
    let comments: HashMap<u32, &str> = tokens.iter().filter(|t| t.kind == Kind::Comment).map(|t| (lines.position(t.start as usize).0, &text[t.range()])).collect();
    let doc = |line: u32| {
        let clean = |c: &str| c.trim_start_matches(['*', ';', '$', '/', ' ']).trim_end_matches(['*', ' ']).to_string();
        if let Some(c) = comments.get(&line) {
            return squeeze(&clean(c));
        }
        let mut above: Vec<String> = (0..line).rev().take(6).map_while(|l| comments.get(&l)).map(|c| clean(c)).filter(|c| c.chars().any(char::is_alphanumeric)).collect();
        above.reverse();
        squeeze(&above.join(" "))
    };
    let mut scopes: Vec<(usize, usize)> = Vec::new();
    let mut control: Option<usize> = None;
    let mut ended = false;
    for card in cards(text, tokens, &lines) {
        let Some(&first) = card.tokens.first() else { continue };
        let last = *card.tokens.last().unwrap_or(&first);
        let head = word(first).to_ascii_lowercase();
        while scopes.last().is_some_and(|s| s.1 <= first) {
            scopes.pop();
        }
        let parent = scopes.last().map(|s| s.0);
        let mut add = |name: String, what: What, at: Span, end: u32| {
            let detail = squeeze(&card.tokens.iter().map(|t| {
                let glued = tokens[*t].start > 0 && !text.as_bytes()[tokens[*t].start as usize - 1].is_ascii_whitespace();
                if glued { word(*t).to_string() } else { format!(" {}", word(*t)) }
            }).collect::<String>());
            out.symbols.push(Symbol { name, what, detail, doc: doc(at.start.line), span: at, end, parent });
            out.symbols.len() - 1
        };
        if let Some(end) = control {
            if first >= end {
                control = None;
            }
            continue;
        }
        if head == ".control" {
            let end = found.ends.get(&first).copied();
            add(".control".into(), What::Process, place(first), line_of(end.unwrap_or(tokens.len() - 1)));
            control = Some(end.unwrap_or(usize::MAX));
            out.whole = true;
            continue;
        }
        if ended {
            continue;
        }
        let args = arguments(text, tokens, &card);
        let named = card.tokens.get(1).copied();
        match head.as_str() {
            ".end" => {
                ended = true;
                out.whole = true;
            }
            ".subckt" | ".macro" => {
                let Some(name) = named else { continue };
                let end = found.ends.get(&first).copied();
                let s = add(word(name).into(), What::Subcircuit, place(name), line_of(end.unwrap_or(tokens.len() - 1)));
                scopes.push((s, end.unwrap_or(usize::MAX)));
                for n in args.plain.iter().skip(1) {
                    out.symbols.push(Symbol { name: word(*n).into(), what: What::Port, detail: format!("node {} of {}", word(*n), word(name)), doc: String::new(), span: place(*n), end: line_of(*n), parent: Some(s) });
                }
                if args.unsure {
                    // The nodes cannot be counted, which `ports` tells by this.
                    out.symbols[s].detail.push(' ');
                }
            }
            ".model" => {
                if let Some(name) = named {
                    add(word(name).into(), What::Model, place(name), line_of(last));
                }
            }
            ".param" | ".params" | ".csparam" => {
                for t in card.tokens.iter().filter(|t| tokens[**t].kind == Kind::Parameter) {
                    add(word(*t).into(), What::Parameter, place(*t), line_of(last));
                }
            }
            ".func" => {
                if let Some(name) = named {
                    add(word(name).into(), What::Function, place(name), line_of(last));
                }
            }
            ".include" | ".inc" | ".lib" => {
                let quoted = named.map(|n| (word(n), n));
                let Some((file, at)) = quoted else { continue };
                if head == ".lib" && card.tokens.len() == 2 && tokens[at].kind != Kind::String {
                    // `.lib tt` starts the section tt, unless it is a file that ngspice reads whole.
                    if file.contains(['.', '/', '\\']) {
                        out.includes.push(Include { file: file.into(), span: place(at) });
                    }
                    continue;
                }
                let whole = if matches!(file, "'" | "{") || file.contains('$') {
                    // Named by a variable, so it cannot be read here.
                    let end = card.tokens.iter().skip(2).find(|t| word(**t) == "'").copied();
                    match end.filter(|_| file == "'") {
                        Some(e) => text[tokens[at].end as usize..tokens[e].start as usize].to_string(),
                        None => "\u{0}".into(),
                    }
                } else {
                    file.trim_matches('"').to_string()
                };
                out.includes.push(Include { file: whole, span: place(at) });
            }
            _ if ANALYSES.contains(&head.as_str()) => {
                out.whole |= !head.starts_with(".meas");
                let detail = squeeze(&text[tokens[first].start as usize..tokens[last].end as usize]);
                add(detail, What::Analysis, place(first), line_of(last));
            }
            _ if head.starts_with('.') => {}
            _ => element(&mut out, text, tokens, first, &args, parent, &place, &mut |o, detail| {
                o.symbols.push(Symbol { name: word(first).into(), what: What::Element, detail, doc: doc(line_of(first)), span: place(first), end: line_of(last), parent });
            }, &card),
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn element(
    out: &mut Contents,
    text: &str,
    tokens: &[Token],
    first: usize,
    args: &Arguments,
    parent: Option<usize>,
    place: &dyn Fn(usize) -> Span,
    add: &mut dyn FnMut(&mut Contents, String),
    card: &Card,
) {
    let word = |t: usize| &text[tokens[t].range()];
    let name = word(first);
    let start = name.chars().next().unwrap_or(' ');
    if !start.is_ascii_alphabetic() {
        // Other signs mean something to one simulator or another.
        if start.is_ascii_digit() || start == '_' || start.is_alphabetic() {
            out.problems.push((place(first), format!("No element starts with {start}. The first letter tells what it is, such as R for a resistor. A comment starts with *.")));
        }
        return;
    }
    let last = *card.tokens.last().unwrap_or(&first);
    add(out, squeeze(&text[tokens[first].start as usize..tokens[last].end as usize]));
    let symbol = out.symbols.len() - 1;
    let letter = start.to_ascii_lowercase();
    let plain: Vec<&str> = args.plain.iter().map(|t| word(*t)).collect();
    let about = words::describe(&words::ELEMENTS, &letter.to_string()).unwrap_or("");
    let (nodes, least) = needs(letter);
    let certain = !args.unsure;
    let few = match letter {
        // Two nodes to control it and a gain, unless there is a formula.
        'e' | 'g' if certain && !args.named => plain.len() < 5 && !plain.iter().any(|w| ["poly", "value", "table", "laplace", "vol", "cur"].contains(&w.to_ascii_lowercase().as_str())),
        'f' | 'h' if certain && !args.named => plain.len() < 4,
        // The model or the control may come with a name.
        's' | 'w' | 'o' | 'q' | 'j' | 'z' | 'm' | 'd' if args.named => plain.len() < nodes,
        _ => plain.len() < least,
    };
    if few && certain {
        out.problems.push((place(first), format!("{name} has too few nodes or values. {}", about.replace('`', "\""))));
        return;
    }
    let count = match letter {
        'x' | 'n' => plain.len().saturating_sub(1),
        'e' | 'g' if plain.len() >= 5 => 4,
        'm' if plain.len() >= 5 => 4,
        'y' => 4,
        'u' => 3,
        _ => nodes,
    };
    for token in args.plain.iter().take(count) {
        out.nodes.push(Node { name: word(*token).into(), parent, element: symbol, token: *token });
    }
    if letter == 'x' {
        if let Some(name_at) = args.plain.last().filter(|_| certain) {
            let need = Need::Subcircuit { element: name.into(), name: word(*name_at).into(), nodes: plain.len() - 1 };
            out.needs.push((place(*name_at), need));
        }
        return;
    }
    let range = model_at(letter, plain.len());
    let names: Vec<String> = plain.get(range.clone()).unwrap_or(&[]).iter().map(|s| s.to_string()).collect();
    if certain && !names.is_empty() {
        // The one to mark: the fifth word of a MOSFET, else the first that can be a name.
        let at = match letter {
            'm' if names.len() > 1 => range.start + 1,
            _ => range.start,
        };
        out.needs.push((place(args.plain[at]), Need::Model { element: name.into(), names }));
    }
}

/// The nodes of a subcircuit, if they could be counted.
fn ports(f: &File, s: usize) -> Option<Vec<&Symbol>> {
    let all = &f.contents.symbols;
    (!all[s].detail.ends_with(' ')).then(|| all.iter().filter(|p| p.parent == Some(s) && p.what == What::Port).collect())
}

/// Models and subcircuits that a netlist uses and nobody makes. Only if every file
/// it includes could be read.
pub fn unmet(index: &Index, path: &Path, f: &File, add: &mut dyn FnMut(&Span, String)) {
    let (files, complete) = index.closure(path);
    let mut made: HashMap<String, Vec<(&File, usize)>> = HashMap::new();
    for (_, g) in &files {
        for (i, s) in g.contents.symbols.iter().enumerate().filter(|(_, s)| matches!(s.what, What::Model | What::Subcircuit)) {
            made.entry(s.name.to_ascii_lowercase()).or_default().push((g, i));
        }
    }
    // `nch.1` is one size of the model nch.
    let sizes: HashSet<String> = made.keys().filter_map(|n| Some(n.rsplit_once('.')?.0.to_string())).collect();
    // Large netlists use a few models a hundred thousand times.
    let mut asked: HashMap<&str, bool> = HashMap::new();
    let mut known = |n| *asked.entry(n).or_insert_with_key(|n| made.contains_key(&n.to_ascii_lowercase()) || sizes.contains(&n.to_ascii_lowercase()));
    let mut told: HashMap<(String, bool), String> = HashMap::new();
    let mut elsewhere = |name: &str, what: What| {
        told.entry((name.to_ascii_lowercase(), what == What::Model)).or_insert_with(|| {
            let file = index.shared(Language::Spice, name).find(|(_, g, i)| g.contents.symbols[*i].what == what);
            file.map_or(String::new(), |(p, _, _)| format!(" It is in {}, which this netlist does not include.", p.file_name().unwrap_or_default().to_string_lossy()))
        }).clone()
    };
    for (span, need) in &f.contents.needs {
        match need {
            Need::Model { element, names } if complete && !names.iter().any(|n| known(n)) => {
                let name = match element.as_bytes()[0].to_ascii_lowercase() {
                    b'm' if names.len() > 1 => &names[1],
                    _ => &names[0],
                };
                add(span, format!("{element} uses the model {name}, but no .model line makes it.{}", elsewhere(name, What::Model)));
            }
            Need::Subcircuit { element, name, nodes } => match made.get(&name.to_ascii_lowercase()).map(Vec::as_slice) {
                None if complete && !known(name) => {
                    add(span, format!("{element} uses the subcircuit {name}, but no .subckt line makes it.{}", elsewhere(name, What::Subcircuit)));
                }
                Some([(g, s)]) if g.contents.symbols[*s].what == What::Subcircuit => {
                    if let Some(p) = ports(g, *s).filter(|p| p.len() != *nodes) {
                        let list = p.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" ");
                        add(span, format!("{name} has {} nodes ({list}), but {element} connects {nodes}.", p.len()));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

pub fn meant<'a>(index: &'a Index, path: &'a Path, f: &'a File, token: usize) -> Option<(&'a Path, &'a File, usize)> {
    let t = f.tokens[token];
    if !matches!(t.kind, Kind::Name | Kind::Definition | Kind::Parameter | Kind::Number | Kind::Function | Kind::Type) {
        return None;
    }
    let word = f.word(token);
    let all = &f.contents.symbols;
    let line = LineIndex::new(&f.text).position(t.start as usize).0;
    let around = f.around(line);
    let local = |s: &Symbol| s.name.eq_ignore_ascii_case(word) && !matches!(s.what, What::Process | What::Analysis);
    // On its own line, a word is the name that is made there.
    if let Some(s) = all.iter().position(|s| local(s) && s.span.start.line == line && s.span == span(&LineIndex::new(&f.text), t.start as usize, t.end as usize)) {
        return Some((path, f, s));
    }
    // A model or subcircuit where the line needs one, before a node of the same name.
    let at = span(&LineIndex::new(&f.text), t.start as usize, t.end as usize);
    let need = f.contents.needs.iter().any(|(s, n)| *s == at || matches!(n, Need::Model { names, .. } if s.start.line == line && names.iter().any(|n| n.eq_ignore_ascii_case(word))));
    if need {
        let (files, _) = index.closure(path);
        let near = files.iter().find_map(|(p, g)| {
            let s = g.contents.symbols.iter().position(|s| s.name.eq_ignore_ascii_case(word) && matches!(s.what, What::Model | What::Subcircuit))?;
            Some((*p, *g, s))
        });
        return near.or_else(|| index.shared(Language::Spice, word).next());
    }
    if t.kind == Kind::Number {
        return None;
    }
    let inside = |p: Option<usize>| all.iter().position(|s| s.parent == p && local(s));
    let found = around.iter().find_map(|s| inside(Some(*s))).or_else(|| inside(None));
    // A node that is not a port is made by the first element that uses it, and its note lists them all.
    if let Some(s) = found.filter(|s| !(all[*s].what == What::Element && is_node(f, &around, word))) {
        return Some((path, f, s));
    }
    index.closure(path).0.into_iter().filter(|(p, _)| *p != path).find_map(|(p, g)| {
        let s = g.contents.symbols.iter().position(|s| s.parent.is_none() && matches!(s.what, What::Parameter | What::Function) && s.name.eq_ignore_ascii_case(word))?;
        Some((p, g, s))
    })
}

fn is_node(f: &File, around: &[usize], word: &str) -> bool {
    f.contents.nodes.iter().any(|n| n.parent == around.first().copied() && n.name.eq_ignore_ascii_case(word))
}

pub fn explain(f: &File, token: usize) -> Option<String> {
    let word = f.word(token);
    let line = LineIndex::new(&f.text).position(f.tokens[token].start as usize).0;
    let known = |list: words::List| words::describe(list, word).map(|about| format!("`{word}`\n\n{about}"));
    let around = f.around(line);
    match f.tokens[token].kind {
        Kind::Keyword => known(&words::COMMANDS).or_else(|| known(&words::CONTROL)),
        Kind::Type => known(&words::MODELS),
        Kind::Function => known(&words::FUNCTIONS),
        Kind::Name | Kind::Number if is_node(f, &around, word) => {
            // Only where a node stands, as `5` may also be a value.
            if f.tokens[token].kind == Kind::Number && !f.contents.nodes.iter().any(|n| n.token == token) {
                return None;
            }
            let here = around.first().copied();
            let mut users: Vec<&str> = f.contents.nodes.iter().filter(|n| n.parent == here && n.name.eq_ignore_ascii_case(word)).map(|n| f.contents.symbols[n.element].name.as_str()).collect();
            users.dedup();
            let more = users.len().saturating_sub(20);
            users.truncate(20);
            let ground = if word == "0" || word.eq_ignore_ascii_case("gnd") { "Ground. " } else { "" };
            Some(format!("Node `{word}`\n\n{ground}Connects {}{}.", users.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }))
        }
        _ => None,
    }
}

pub fn complete(index: &Index, path: &Path, f: &File, from: usize, found: &mut Found) {
    let line = f.text[..from].rsplit('\n').next().unwrap_or("");
    let row = found.span.start.line;
    let all = &f.contents.symbols;
    let control = all.iter().any(|s| s.name == ".control" && s.span.start.line < row && (row < s.end || row == s.end && !f.text.lines().nth(s.end as usize).is_some_and(|l| l.trim().to_ascii_lowercase().starts_with(".endc"))));
    if line.trim().is_empty() {
        if control {
            found.list(0, &words::CONTROL, Item::Keyword);
            found.add(1, ".endc", ".endc", Item::Keyword, "Ends .control", "");
            return;
        }
        found.list(1, &words::COMMANDS, Item::Keyword);
        // A letter alone says which element comes; its nodes are in the description.
        if found.typed.len() <= 1 {
            for (letter, about) in words::ELEMENTS.iter() {
                let name = free_name(f, letter);
                found.add(0, &name, &format!("{name} "), Item::Other, about.split(':').next().unwrap_or(about), about);
            }
        }
        return;
    }
    let first = line.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if first == ".model" {
        if line.split_whitespace().count() >= 2 {
            found.list(0, &words::MODELS, Item::Type);
        }
        return;
    }
    if matches!(first.as_str(), ".include" | ".inc" | ".lib" | ".title") || found.typed.starts_with(|c: char| c.is_ascii_digit()) {
        return;
    }
    let (files, _) = index.closure(path);
    let given = line.split_whitespace().count() - 1;
    let letter = first.chars().next().unwrap_or(' ');
    let shared = |rank: u8, what: What, found: &mut Found| {
        for (_, g) in &files {
            for s in g.contents.symbols.iter().filter(|s| s.what == what) {
                found.symbol(rank, s);
            }
        }
    };
    let around = f.around(row);
    let here = around.first().copied();
    let formula = line.contains(['{', '\'', '(']) || control || first.starts_with('.');
    if letter == 'x' {
        shared(1, What::Subcircuit, found);
    } else if !model_at(letter, usize::MAX).is_empty() && given >= model_at(letter, usize::MAX).start {
        shared(0, What::Model, found);
    }
    // Not the word being typed, which the index has taken for a node already.
    let own = |s: usize| all[s].span.start.line <= row && row <= all[s].end;
    let typed = found.typed;
    for n in f.contents.nodes.iter().filter(|n| n.parent == here && !(own(n.element) && n.name == typed)) {
        found.add(1, &n.name, &n.name, Item::Variable, "node", "");
    }
    for s in all.iter().filter(|s| s.parent.is_some() && s.parent == here && s.what == What::Port) {
        found.symbol(0, s);
    }
    if formula || line.contains('=') {
        for s in all.iter().filter(|s| matches!(s.what, What::Parameter | What::Function)) {
            found.symbol(0, s);
        }
        for (name, about) in words::FUNCTIONS.iter() {
            found.add(2, name, &format!("{name}("), Item::Function, about, "");
        }
    } else if matches!(letter, 'v' | 'i') && given >= 2 {
        for name in ["pulse", "sin", "exp", "pwl", "sffm", "am"] {
            found.add(0, name, &format!("{name}("), Item::Function, words::describe(&words::FUNCTIONS, name).unwrap_or(""), "");
        }
        found.add(0, "dc", "dc ", Item::Keyword, "The value when nothing changes", "");
        found.add(0, "ac", "ac ", Item::Keyword, "Size and phase for .ac", "");
    }
    // Elements by name: in `i(V1)`, for sources that sense a current, and coupled inductors.
    let current = line.to_ascii_lowercase().ends_with("i(");
    if current || matches!(letter, 'f' | 'h' | 'w' | 'k') {
        let wanted = if letter == 'k' { ['l', 'L'] } else { ['v', 'V'] };
        for s in all.iter().filter(|s| s.parent == here && s.what == What::Element && s.span.start.line != row && s.name.starts_with(wanted)) {
            found.symbol(0, s);
        }
    }
}

/// The next free name for a kind of element: R3 after R1 and R2.
fn free_name(f: &File, letter: &str) -> String {
    let used: HashSet<String> = f.contents.symbols.iter().filter(|s| s.what == What::Element).map(|s| s.name.to_ascii_uppercase()).collect();
    (1..).map(|n| format!("{letter}{n}")).find(|n| !used.contains(n)).unwrap_or_default()
}
