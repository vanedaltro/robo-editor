//! Reads SPICE circuits as text: joins lines, drops comments and takes elements apart.
//! It is tolerant, because it also reads what somebody is still typing.

use super::value;
use std::collections::{HashMap, HashSet};
use super::{Analysis, Problem, Step};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    /// The first line, which SPICE never reads as a part.
    Title,
    Comment,
    Element,
    /// A line with a dot, such as `.model`.
    Dot,
    /// Between `.control` and `.endc`: commands for a program, not a circuit.
    Control,
}

/// A line with those that continue it.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub kind: CardKind,
    /// First and last line, from zero.
    pub line: usize,
    pub last: usize,
    /// Joined, without comments.
    pub text: String,
    /// Where each line starts in `text`: offset, line, column.
    pieces: Vec<(usize, usize, usize)>,
}

impl Card {
    /// The first word in small letters, such as `.model` or `r1`.
    pub fn word(&self) -> String {
        self.text.split_whitespace().next().unwrap_or("").to_lowercase()
    }
    /// The line and byte column of a place in `text`.
    pub fn place(&self, offset: usize) -> (usize, usize) {
        let (at, line, column) = self.pieces.iter().rev().find(|(at, _, _)| *at <= offset).copied().unwrap_or((0, self.line, 0));
        (line, column + offset - at)
    }
    /// The words after the first.
    pub fn rest(&self) -> &str {
        self.text.split_once(char::is_whitespace).map_or("", |(_, r)| r.trim())
    }
}

/// Cuts what follows `;`, ` $ ` or ` //`, but not inside quotes or braces.
fn without_comment(line: &str) -> &str {
    let b = line.as_bytes();
    let (mut quote, mut depth) = (None, 0i32);
    for (i, c) in b.iter().enumerate() {
        let spaced = i == 0 || b[i - 1].is_ascii_whitespace();
        match (quote, c) {
            (Some(q), c) => if q == c { quote = None },
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'{') => depth += 1,
            (None, b'}') => depth -= 1,
            (None, b';') => return &line[..i],
            (None, b'$') if depth <= 0 && spaced && b.get(i + 1).is_none_or(u8::is_ascii_whitespace) => return &line[..i],
            (None, b'/') if depth <= 0 && spaced && b.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Splits a file into cards. `titled` says that the first line is a title, as in a
/// file; an included file or a piece of one has none.
pub fn cards(text: &str, titled: bool) -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    let mut control = false;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim_end();
        let start = line.len() - line.trim_start().len();
        let body = &line[start..];
        let kind = if titled && n == 0 {
            CardKind::Title
        } else if body.is_empty() {
            continue;
        } else if control || starts(body, ".control") {
            control = !starts(body, ".endc");
            CardKind::Control
        } else if body.starts_with(['*', '$', '#']) || body.starts_with("//") {
            CardKind::Comment
        } else if body.starts_with('+') {
            // Comments between are allowed.
            if let Some(card) = out.iter_mut().rev().find(|c| c.kind != CardKind::Comment).filter(|c| matches!(c.kind, CardKind::Element | CardKind::Dot)) {
                let more = without_comment(&body[1..]);
                let inner = more.len() - more.trim_start().len();
                card.text.push(' ');
                card.pieces.push((card.text.len(), n, start + 1 + inner));
                card.text.push_str(more.trim());
                card.last = n;
                continue;
            }
            CardKind::Element
        } else if body.starts_with('.') {
            CardKind::Dot
        } else {
            CardKind::Element
        };
        let text = if matches!(kind, CardKind::Element | CardKind::Dot) { without_comment(body).trim_end() } else { body };
        out.push(Card { kind, line: n, last: n, text: text.into(), pieces: vec![(0, n, start)] });
    }
    out
}

/// Whether a line starts with this word, in any case.
pub(crate) fn starts(line: &str, word: &str) -> bool {
    line.get(..word.len()).is_some_and(|l| l.eq_ignore_ascii_case(word))
}

/// A word of a card. Brackets, `=` and commas only separate, but are counted as `group`.
#[derive(Clone, Debug, PartialEq)]
pub struct Token<'a> {
    pub text: &'a str,
    /// Where it starts in the card's text.
    pub at: usize,
    /// `=` follows, so this names a parameter.
    pub names: bool,
    /// A bracket opens right after it, as in `SIN(0 1 1k)`.
    pub calls: bool,
    pub depth: u32,
}

/// Takes a card apart. Text in braces or quotes is one word.
pub fn tokens(text: &str) -> Vec<Token<'_>> {
    let b = text.as_bytes();
    let (mut out, mut i, mut depth): (Vec<Token>, _, u32) = (Vec::new(), 0, 0);
    while i < b.len() {
        match b[i] {
            b'(' => {
                if let Some(t) = out.last_mut().filter(|t| !t.names) {
                    // `x (a b)` is a list of nets, while `sin (0 1)` is a call: only the reader knows.
                    t.calls = true;
                }
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'=' => {
                if let Some(t) = out.last_mut() {
                    t.names = true;
                }
                i += 1;
            }
            c if c.is_ascii_whitespace() || c == b',' => i += 1,
            c => {
                let start = i;
                let close = match c {
                    b'{' => Some(b'}'),
                    b'\'' | b'"' => Some(c),
                    _ => None,
                };
                if let Some(close) = close {
                    let mut nested = 0;
                    while i < b.len() {
                        if b[i] == close && (i > start || close == b'}') {
                            nested -= 1;
                        } else if b[i] == c {
                            nested += 1;
                        }
                        i += 1;
                        if nested <= 0 {
                            break;
                        }
                    }
                } else {
                    while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'(' | b')' | b'=' | b',') {
                        i += 1;
                    }
                }
                out.push(Token { text: &text[start..i], at: start, names: false, calls: false, depth });
            }
        }
    }
    out
}

/// One part of a circuit as SPICE describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    pub name: String,
    pub nodes: Vec<String>,
    /// The value, model, subcircuit or expression.
    pub value: String,
    /// What follows as `name=value`, in order.
    pub params: Vec<(String, String)>,
    /// For V and I sources.
    pub source: Option<Source>,
    /// For F, H, W: the source whose current counts. For K: the inductors.
    pub others: Vec<String>,
}

/// What a V or I source does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub dc: Option<String>,
    /// Size and phase for `.ac`.
    pub ac: Option<(String, Option<String>)>,
    /// Such as `SIN` with its numbers.
    pub wave: Option<(String, Vec<String>)>,
}

impl Element {
    pub fn letter(&self) -> char {
        self.name.chars().next().unwrap_or(' ').to_ascii_uppercase()
    }
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// What a line for this letter looks like.
fn example(letter: char) -> Option<&'static str> {
    Some(match letter {
        'R' => "R1 in out 1k",
        'C' => "C1 out 0 100n",
        'L' => "L1 in out 10u",
        'K' => "K1 L1 L2 0.99",
        'D' => "D1 anode cathode MODEL",
        'Q' => "Q1 collector base emitter MODEL",
        'M' => "M1 drain gate source bulk MODEL",
        'J' | 'Z' => "J1 drain gate source MODEL",
        'S' => "S1 a b control+ control- MODEL",
        'W' => "W1 a b V1 MODEL",
        'V' => "V1 plus minus 5",
        'I' => "I1 from to 1m",
        'E' => "E1 out+ out- in+ in- 10",
        'G' => "G1 out+ out- in+ in- 1m",
        'F' => "F1 out+ out- V1 10",
        'H' => "H1 out+ out- V1 1k",
        'B' => "B1 out 0 V=v(in)*2",
        'T' => "T1 in 0 out 0 Z0=50 TD=1n",
        'X' => "X1 net net SUBCIRCUIT",
        'N' => "N1 a c MODEL",
        'A' | 'O' | 'P' | 'U' | 'Y' => "",
        _ => return None,
    })
}

/// Takes an element card apart. The error says what the line should look like.
pub fn element(text: &str) -> Result<Element, String> {
    let all = tokens(text);
    let Some(name) = all.first().map(|t| t.text.to_string()) else { return Err("The line is empty".into()) };
    let letter = name.chars().next().unwrap_or(' ').to_ascii_uppercase();
    let Some(example) = example(letter) else {
        return Err(format!("SPICE has no part that starts with `{letter}`. The first letter of a name says what it is: R, C, L, D, Q, M, V, I, X"));
    };
    let help = |what: &str| format!("{name} {what}. Write it like this: {example}");
    let mut e = Element { name: name.clone(), ..Element::default() };
    // What stands alone, and what belongs to a `=`.
    let (mut plain, mut i): (Vec<&Token>, _) = (Vec::new(), 1);
    // The whole rest is the expression, with all its brackets and commas.
    let expression = |at: usize| text[at..].trim_start_matches(|c: char| c == '=' || c.is_whitespace()).trim().to_string();
    if letter == 'B' {
        let [_, a, b, kind, ..] = &all[..] else { return Err(help("is not complete")) };
        if !kind.names || !matches!(kind.text.to_ascii_uppercase().as_str(), "V" | "I") {
            return Err(help("needs V= or I= after its two nets"));
        }
        e.nodes = vec![a.text.into(), b.text.into()];
        e.params = vec![(kind.text.to_ascii_uppercase(), expression(kind.at + kind.text.len()))];
        return if e.params[0].1.is_empty() { Err(help("has no expression")) } else { Ok(e) };
    }
    while i < all.len() {
        let t = &all[i];
        if !t.names {
            plain.push(t);
            i += 1;
        } else if let Some(v) = all.get(i + 1) {
            if v.names {
                return Err(format!("{name}: `{}` has no value", t.text));
            }
            // Such as ic=1,2 or an expression without braces: what belongs together has no space.
            let mut end = v.at + v.text.len();
            let mut next = i + 2;
            while let Some(more) = all.get(next).filter(|m| !m.names && !text[end..m.at].contains(char::is_whitespace) && text[end..m.at].contains(['(', ',', ')'])) {
                end = more.at + more.text.len();
                next += 1;
            }
            let end = end + text[end..].bytes().take_while(|b| *b == b')').count().min(text[v.at..end].matches('(').count());
            e.params.push((t.text.into(), text[v.at..end].into()));
            i = next;
        } else {
            return Err(format!("{name}: `{}` has no value", t.text));
        }
    }
    let words: Vec<String> = plain.iter().map(|t| t.text.to_string()).collect();
    let mut take = |n: usize| -> Result<&[String], String> {
        if words.len() < n {
            return Err(help(if words.is_empty() { "is not connected to anything" } else { "has too few nets" }));
        }
        e.nodes = words[..n].to_vec();
        Ok(&words[n..])
    };
    let first = |rest: &[String], what: &str| rest.first().cloned().ok_or_else(|| help(&format!("has no {what}")));
    match letter {
        'R' | 'C' | 'L' => {
            let rest = take(2)?;
            let given = |p: &[&str]| e.params.iter().find(|(n, _)| p.iter().any(|p| n.eq_ignore_ascii_case(p))).map(|(_, v)| v.clone());
            e.value = match rest.first() {
                Some(v) => v.clone(),
                None => given(match letter { 'R' => &["r"], 'C' => &["c", "q"], _ => &["l"] }).ok_or_else(|| help("has no value"))?,
            };
            if e.value.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')) && value::parse(&e.value).is_none() {
                return Err(format!("{name}: `{}` is not a number that SPICE can read. Write 4.7k, 10u or 1meg, or an expression in braces", e.value));
            }
            // A model can follow the value.
            if let Some(m) = rest.get(1) {
                e.others.push(m.clone());
            }
        }
        'K' => {
            let [.., value] = &words[..] else { return Err(help("is not complete")) };
            if words.len() < 3 {
                return Err(help("needs two inductors and a number"));
            }
            (e.others, e.value) = (words[..words.len() - 1].to_vec(), value.clone());
        }
        'D' => e.value = first(take(2)?, "model")?,
        'J' | 'Z' => e.value = first(take(3)?, "model")?,
        'Q' => {
            // A net for the substrate can come before the model, and a size after it.
            let words: Vec<&String> = words.iter().filter(|w| !w.eq_ignore_ascii_case("off")).collect();
            let sized = words.len() > 4 && value::parse(words[words.len() - 1]).is_some();
            let n = (words.len() - usize::from(sized)).saturating_sub(1).clamp(3, 5);
            e.value = first(take(n)?, "model")?;
            if sized {
                e.params.push(("area".into(), words[words.len() - 1].clone()));
            }
        }
        'M' | 'N' => {
            let n = words.iter().filter(|w| !w.eq_ignore_ascii_case("off")).count().saturating_sub(1);
            let least = if letter == 'M' { 3 } else { 1 };
            e.value = first(take(n.max(least))?, "model")?;
        }
        'S' => e.value = first(take(4)?, "model")?,
        'W' => {
            let rest = take(2)?;
            let (control, model) = (first(rest, "source that controls it")?, first(rest.get(1..).unwrap_or(&[]), "model")?);
            (e.others, e.value) = (vec![control], model);
        }
        'F' | 'H' => {
            let rest = take(2)?;
            let (control, gain) = (first(rest, "source that controls it")?, first(rest.get(1..).unwrap_or(&[]), "gain")?);
            (e.others, e.value) = (vec![control], gain);
        }
        'E' | 'G' => {
            let formula = e.params.iter().any(|(n, _)| ["value", "vol", "cur"].iter().any(|v| n.eq_ignore_ascii_case(v)));
            if formula {
                take(2)?;
            } else if words.get(2).is_some_and(|w| ["poly", "table", "laplace", "value"].iter().any(|k| w.eq_ignore_ascii_case(k))) {
                let at = plain[2].at;
                take(2)?;
                e.value = text[at..].into();
            } else {
                e.value = first(take(4)?, "gain")?;
            }
        }
        'T' => {
            take(4)?;
        }
        'V' | 'I' => {
            take(2)?;
            e.source = Some(source(&name, &plain[2..])?);
        }
        'X' => {
            let words: Vec<&String> = words.iter().filter(|w| !w.eq_ignore_ascii_case("params:")).collect();
            let n = words.len().checked_sub(1).filter(|_| !words.is_empty()).ok_or_else(|| help("has no subcircuit"))?;
            e.value = words[n].clone();
            e.nodes = words[..n].iter().map(|w| w.to_string()).collect();
        }
        // Digital and other special parts, which only the simulator understands.
        _ => e.nodes = words,
    }
    Ok(e)
}

const WAVES: &[(&str, usize)] = &[("sin", 3), ("pulse", 2), ("pwl", 2), ("exp", 2), ("sffm", 2), ("am", 2), ("trnoise", 1), ("trrandom", 1), ("external", 0)];

fn source(name: &str, words: &[&Token]) -> Result<Source, String> {
    let mut s = Source::default();
    let mut i = 0;
    let wave = |w: &str| WAVES.iter().find(|(n, _)| w.eq_ignore_ascii_case(n) || (*n == "sin" && w.eq_ignore_ascii_case("sine")));
    let number = |t: &&&Token| t.depth == 0 && wave(t.text).is_none() && !["ac", "dc", "distof1", "distof2"].iter().any(|k| t.text.eq_ignore_ascii_case(k));
    while let Some(t) = words.get(i) {
        i += 1;
        if let Some((known, least)) = wave(t.text) {
            let args: Vec<String> = if t.calls {
                words[i..].iter().take_while(|w| w.depth > t.depth).map(|w| w.text.into()).collect()
            } else {
                words[i..].iter().take_while(|w| value::parse(w.text).is_some() || w.text.starts_with(['{', '\''])).map(|w| w.text.into()).collect()
            };
            i += args.len();
            if args.len() < *least {
                return Err(format!("{name}: {} needs at least {least} numbers. {}", known.to_uppercase(), match *known {
                    "sin" => "Write SIN(offset amplitude frequency)",
                    "pulse" => "Write PULSE(low high delay rise fall width period)",
                    "pwl" => "Write PWL(time value time value)",
                    _ => "SPICE's manual lists them",
                }));
            }
            if let Some(bad) = args.iter().find(|a| a.starts_with(|c: char| c.is_ascii_digit()) && value::parse(a).is_none()) {
                return Err(format!("{name}: `{bad}` is not a number that SPICE can read"));
            }
            s.wave = Some((known.to_uppercase(), args));
        } else if t.text.eq_ignore_ascii_case("ac") {
            let size = words.get(i).filter(number).map(|w| w.text.to_string());
            i += usize::from(size.is_some());
            let phase = words.get(i).filter(number).filter(|_| size.is_some()).map(|w| w.text.to_string());
            i += usize::from(phase.is_some());
            s.ac = Some((size.unwrap_or_else(|| "1".into()), phase));
        } else if t.text.eq_ignore_ascii_case("dc") {
            let v = words.get(i).filter(number).ok_or_else(|| format!("{name}: a number must follow DC"))?;
            s.dc = Some(v.text.into());
            i += 1;
        } else if s.dc.is_none() && i == 1 && (value::parse(t.text).is_some() || t.text.starts_with(['{', '\''])) {
            s.dc = Some(t.text.into());
        } else {
            return Err(format!("{name}: SPICE does not know `{}` here. A source is written like {name} plus minus 5, or with SIN(...), PULSE(...) or AC 1", t.text));
        }
    }
    Ok(s)
}

/// A `.model` line.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    /// In small letters: `npn`, `d`, `nmos`, `vdmos`.
    pub kind: String,
    pub params: Vec<(String, String)>,
}

pub fn model(text: &str) -> Option<Model> {
    let t = tokens(text);
    let (name, kind) = (t.get(1)?, t.get(2)?);
    let params = t[3..].windows(2).filter(|w| w[0].names).map(|w| (w[0].text.to_string(), w[1].text.to_string())).collect();
    Some(Model { name: name.text.into(), kind: kind.text.to_lowercase(), params })
}

/// The first line of a `.subckt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Subcircuit {
    pub name: String,
    pub ports: Vec<String>,
    /// With their usual values.
    pub params: Vec<(String, String)>,
}

pub fn subcircuit(text: &str) -> Option<Subcircuit> {
    let t = tokens(text);
    let name = t.get(1)?.text.to_string();
    let end = t.iter().position(|t| t.names || t.text.eq_ignore_ascii_case("params:")).unwrap_or(t.len());
    let ports = t.get(2..end)?.iter().map(|t| t.text.to_string()).collect();
    let params = t[end..].windows(2).filter(|w| w[0].names).map(|w| (w[0].text.to_string(), w[1].text.to_string())).collect();
    Some(Subcircuit { name, ports, params })
}

/// Lines with a dot that describe a circuit. Everything else is refused or left out.
pub(crate) const CIRCUIT: &[&str] = &[
    ".model", ".param", ".params", ".subckt", ".ends", ".macro", ".eom", ".global", ".options", ".option", ".opt", ".ic", ".nodeset", ".func", ".temp", ".if", ".elseif", ".else",
    ".endif", ".end",
];
/// Lines that say what to do with the circuit.
pub(crate) const COMMANDS: &[&str] = &[
    ".save", ".print", ".plot", ".probe", ".four", ".width", ".meas", ".measure", ".step", ".include", ".inc", ".incl", ".lib", ".endl", ".title", ".hdl", ".csparam",
];

/// The mistakes in a SPICE file that can be seen without simulating it.
pub fn check(text: &str) -> Vec<Problem> {
    let cards = cards(text, true);
    let mut out = Vec::new();
    // What is defined, and whether something else may define more.
    let mut models: HashSet<String> = HashSet::new();
    let mut circuits: HashMap<String, usize> = HashMap::new();
    let mut open_ended = false;
    for c in cards.iter().filter(|c| c.kind == CardKind::Dot) {
        match c.word().as_str() {
            ".model" => {
                if let Some(m) = model(&c.text) {
                    models.insert(m.name.to_lowercase());
                }
            }
            ".subckt" | ".macro" => {
                if let Some(s) = subcircuit(&c.text) {
                    circuits.insert(s.name.to_lowercase(), s.ports.len());
                }
            }
            ".include" | ".inc" | ".incl" | ".lib" | ".hdl" => open_ended = true,
            _ => {}
        }
    }
    // Names count per subcircuit, and so do nets.
    let mut inside: Vec<(String, usize, HashMap<String, usize>)> = vec![(String::new(), 0, HashMap::new())];
    let mut grounded = false;
    let mut parts = 0;
    let mut ended = None;
    for c in &cards {
        if ended.is_some() && matches!(c.kind, CardKind::Element | CardKind::Dot) {
            out.push(Problem::warning("SPICE does not read anything after .end. Move this line above it").at(c.line));
            break;
        }
        match c.kind {
            CardKind::Title if !c.text.starts_with(['*', '.']) && c.text.split_whitespace().count() > 3 => {
                // A sentence can look like a part too, so the last word must be a number.
                if let Ok(e) = element(&c.text) && "RCLVI".contains(e.letter()) && c.text[1..].starts_with(|c: char| c.is_ascii_digit()) {
                    out.push(Problem::warning(format!("SPICE takes the first line as the title, so {} is not part of the circuit. Put a title above it", e.name)).at(0));
                }
            }
            CardKind::Element => match element(&c.text) {
                Err(why) => out.push(Problem::error(why).at(c.line)),
                Ok(e) => {
                    parts += 1;
                    let names = &mut inside.last_mut().expect("never empty").2;
                    if let Some(first) = names.insert(e.name.to_lowercase(), c.line) {
                        out.push(Problem { name: Some(e.name.clone()), ..Problem::error(format!("{} is already on line {}. Give one of them another name", e.name, first + 1)).at(c.line) });
                    }
                    grounded |= e.nodes.iter().any(|n| is_ground(n));
                    if e.letter() == 'R' && let Some(typed) = milli(&e.value) {
                        out.push(Problem::warning(format!("{}: SPICE reads {typed} as milliohms. Write {}meg for megaohms", e.name, typed.trim_end_matches(['M', 'm']))).at(c.line));
                    }
                    if !open_ended {
                        let known = models.contains(&e.value.to_lowercase());
                        match e.letter() {
                            'X' => match circuits.get(&e.value.to_lowercase()) {
                                None => out.push(Problem::error(format!("{}: there is no .subckt called {}. Add it, or include the file that has it", e.name, e.value)).at(c.line)),
                                Some(n) if *n != e.nodes.len() => {
                                    out.push(Problem::error(format!("{} has {} nets, but the subcircuit {} has {n}", e.name, e.nodes.len(), e.value)).at(c.line));
                                }
                                _ => {}
                            },
                            'D' | 'Q' | 'M' | 'J' | 'Z' | 'S' | 'W' | 'N' if !known => {
                                out.push(Problem::error(format!("{}: there is no .model called {}. Add it, or include the file that has it", e.name, e.value)).at(c.line));
                            }
                            _ => {}
                        }
                    }
                }
            },
            CardKind::Dot => {
                let word = c.word();
                match word.as_str() {
                    ".subckt" | ".macro" => match subcircuit(&c.text) {
                        Some(s) => inside.push((s.name, c.line, HashMap::new())),
                        None => out.push(Problem::error("A .subckt needs a name and its nets: .subckt FILTER in out").at(c.line)),
                    },
                    ".ends" | ".eom" => {
                        if inside.len() > 1 {
                            inside.pop();
                        } else {
                            out.push(Problem::error("This .ends has no .subckt above it").at(c.line));
                        }
                    }
                    ".model" if model(&c.text).is_none() => out.push(Problem::error("A .model needs a name and a type: .model FAST D(IS=1n)").at(c.line)),
                    ".step" => out.extend(Step::parse(&c.text).err().map(|e| Problem::error(e).at(c.line))),
                    ".end" => ended = Some(c.line),
                    _ if Analysis::is(&word) => out.extend(Analysis::parse(&c.text).err().map(|e| Problem::error(e).at(c.line))),
                    w if CIRCUIT.contains(&w) || COMMANDS.contains(&w) => {}
                    w => out.push(Problem::warning(format!("Solder does not know `{w}` and leaves this line out")).at(c.line)),
                }
            }
            CardKind::Control if starts(&c.text, ".control") => {
                out.push(Problem::warning("This block has commands for ngspice. Solder leaves them out unless you allow it, because they can start programs").at(c.line));
            }
            _ => {}
        }
    }
    for (name, line, _) in &inside[1..] {
        out.push(Problem::error(format!("The subcircuit {name} has no end. Add .ends after its last part")).at(*line));
    }
    if parts > 0 && !grounded && !open_ended {
        out.push(Problem::error("Nothing is connected to ground. Call one net 0"));
    }
    out.sort_by_key(|p| p.line);
    out
}

pub fn is_ground(net: &str) -> bool {
    net == "0" || net.eq_ignore_ascii_case("gnd")
}

/// `1M` and the like, which SPICE reads as a thousandth.
pub(crate) fn milli(v: &str) -> Option<&str> {
    let number = v.strip_suffix('M')?;
    value::parse(number).filter(|n| *n > 0.)?;
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_lines_and_knows_where_words_came_from() {
        let text = "* title\n  R1 a b ; first\n* between\n+ 1k $ why\n.model D1N D(IS=1n)\n.control\nshell ls\n.endc\nC1 a 0 1u // x";
        let c = cards(text, true);
        let kinds: Vec<_> = c.iter().map(|c| c.kind).collect();
        use CardKind::*;
        assert_eq!(kinds, [Title, Element, Comment, Dot, Control, Control, Control, Element]);
        assert_eq!(c[1].text, "R1 a b 1k");
        assert_eq!((c[1].line, c[1].last), (1, 3));
        assert_eq!(c[1].place(c[1].text.find("1k").unwrap()), (3, 2));
        assert_eq!(c[1].place(3), (1, 5));
        assert_eq!(c[7].text, "C1 a 0 1u");
    }

    #[test]
    fn elements() {
        let e = element("R1 in out 4.7k tc=1m,2u").unwrap();
        assert_eq!((e.nodes.len(), e.value.as_str(), e.param("TC")), (2, "4.7k", Some("1m,2u")));
        assert_eq!(element("Q1 c b e 0 BC547 2").unwrap().nodes.len(), 4);
        assert_eq!(element("Q1 c b e BC547").unwrap().value, "BC547");
        let q = element("Q1 c b e 2N2222 2").unwrap();
        assert_eq!((q.nodes.len(), q.value.as_str(), q.param("area")), (3, "2N2222", Some("2")));
        assert_eq!(element("M1 d g s MOD W=1u L=2u").unwrap().nodes.len(), 3);
        assert_eq!(element("M1 d g s b MOD W = 1u L= 2u").unwrap().params.len(), 2);
        let x = element("X1 a b (c) AMP PARAMS: gain={2 * k}").unwrap();
        assert_eq!((x.nodes.len(), x.value.as_str(), x.param("gain")), (3, "AMP", Some("{2 * k}")));
        let b = element("B1 out 0 V = v(a, b) * (1 + 2)").unwrap();
        assert_eq!(b.params, [("V".to_string(), "v(a, b) * (1 + 2)".to_string())]);
        assert_eq!(element("K1 L1 L2 0.9").unwrap().others, ["L1", "L2"]);
        assert_eq!(element("F1 a b V1 10").unwrap().others, ["V1"]);
        assert_eq!(element("E1 a b c d 10").unwrap().nodes.len(), 4);
        assert_eq!(element("E1 a b value={v(c)*2}").unwrap().nodes.len(), 2);
        for (bad, says) in [("R1 a", "too few"), ("R1 a b", "no value"), ("R1 a b 1..k", "not a number"), ("D1 a b", "no model"), ("?1 a b", "no part"), ("B1 a b 5", "V= or I="), ("X1", "no subcircuit"), ("R1 a b tc=", "no value")] {
            let why = element(bad).unwrap_err();
            assert!(why.contains(says), "{bad}: {why}");
        }
    }

    #[test]
    fn sources() {
        let s = |t: &str| element(t).unwrap().source.unwrap();
        assert_eq!(s("V1 a 0 5").dc.unwrap(), "5");
        assert_eq!(s("V1 a 0 DC 5 AC 1").ac.unwrap(), ("1".into(), None));
        let v = s("V1 a 0 DC 0 AC 1 90 SIN(0 1 1k 0 0)");
        assert_eq!(v.ac.unwrap(), ("1".into(), Some("90".into())));
        assert_eq!(v.wave.unwrap(), ("SIN".into(), ["0", "1", "1k", "0", "0"].map(String::from).to_vec()));
        assert_eq!(s("V1 a 0 pulse ( 0 5 1n 1n 1n 5u 10u )").wave.unwrap().1.len(), 7);
        assert_eq!(s("V1 a 0 PWL 0 0 1m 5").wave.unwrap().1.len(), 4);
        assert_eq!(s("V1 a 0 AC SIN(0 1 1k)").ac.unwrap().0, "1");
        assert_eq!(s("V1 a 0 {vdd}").dc.unwrap(), "{vdd}");
        for bad in ["V1 a 0 foo", "V1 a 0 SIN(0)", "V1 a 0 DC", "V1 a 0 SIN(0 1x9 3)"] {
            assert!(element(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_a_file_with_lines() {
        let found = |t: &str| check(t).into_iter().map(|p| (p.line, p.message)).collect::<Vec<_>>();
        assert_eq!(found("* ok\nV1 in 0 5\nR1 in 0 1k\n.op\n.end\n"), []);
        let f = found("* bad\nR1 a\nR2 a 0 1M\nR2 a 0 1k\nD1 a 0 NOPE\nX1 a NOPE\n.foo\n.tran 1\n.subckt S a\n");
        let lines: Vec<_> = f.iter().map(|(l, _)| l.unwrap()).collect();
        assert_eq!(lines, [1, 2, 3, 4, 5, 6, 7, 8], "{f:?}");
        assert!(f[2].1.contains("line 3"), "{f:?}");
        assert!(found("R1 a 0 1k\nR2 a 0 1k\n")[0].1.contains("title"));
        assert!(found("* t\nR1 a b 1k\nV1 a b 1\n")[0].1.contains("ground"));
        assert!(found("* t\nR1 a 0 1k\n.end\nR2 a 0 1k\n")[0].1.contains("after .end"));
        assert!(found("* t\nR1 a 0 1k\n.control\nshell ls\n.endc\n")[0].1.contains("programs"));
        assert_eq!(found("* t\n.include m.lib\nD1 a 0 NOPE\n"), []);
    }

    #[test]
    fn survives_anything() {
        for t in ["", "\n\n", "+", "+ a", "(", ")", "=", "= =", "{", "'", "\"", "R1 {", "V1 a b SIN(", "V1 a b (", "B1 a b V=", "é1 a b", "X1 =", ".model", ".subckt", ".tran", "E1 a b value=", "Q1 é é é é"] {
            for text in [t.to_string(), format!("t\n{t}"), format!("t\nR1 a b 1\n+{t}")] {
                check(&text);
                cards(&text, false).iter().for_each(|c| drop(element(&c.text)));
            }
        }
    }
}
