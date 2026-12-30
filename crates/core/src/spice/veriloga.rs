//! Models in Verilog-A and Verilog: what a module looks like from outside, and compiling
//! Verilog-A for ngspice.

use super::{Problem, Unavailable};
use crate::toolchain;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The outside of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub name: String,
    /// One for each bit of a vector, the highest first, as `q[1]`.
    pub ports: Vec<String>,
    /// Those of them that are outputs.
    pub outputs: Vec<String>,
    /// Those that are inputs. The others go both ways.
    pub inputs: Vec<String>,
    /// Parameters with their usual values, without those that change the number of ports.
    pub params: Vec<(String, String)>,
}

/// Which way a port goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Way {
    Input,
    Output,
    #[default]
    Both,
}

impl Module {
    pub fn way(&self, port: &str) -> Way {
        let has = |list: &[String]| list.iter().any(|p| p == port);
        if has(&self.outputs) { Way::Output } else if has(&self.inputs) { Way::Input } else { Way::Both }
    }
}

static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)//[^\n]*|/\*.*?\*/|\(\*.*?\*\)").unwrap());
static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\b(?:module|macromodule)\s+([A-Za-z_][\w$]*)\s*(?:#\s*\((?P<sharp>(?:[^()]|\([^()]*\))*)\)\s*)?(?:\((?P<ports>[^;]*)\))?\s*;(?P<body>.*?)\bendmodule\b").unwrap());
static PARAMETER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\bparameter\s+(?:real\s+|integer\s+|string\s+)?([A-Za-z_]\w*)\s*=\s*([^;]*?)\s*(?:\b(?:from|exclude)\b[^;]*)?;").unwrap());

static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\A\s*(?:parameter\b)?.*?([A-Za-z_]\w*)\s*=\s*(.*?)\s*\z").unwrap());
static DIRECTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(input|output|inout)\b([^;]*);").unwrap());
static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\[\]:]*):([^\[\]:]*)\]").unwrap());

/// Whether a file is for a digital simulator, by its name. A `.vams` file can have both sides.
pub fn digital(file: &Path) -> bool {
    file.extension().and_then(|e| e.to_str()).is_some_and(|e| ["v", "sv", "vams"].iter().any(|d| e.eq_ignore_ascii_case(d)))
}

/// What is known about a port before its bits are counted.
#[derive(Clone, Default)]
struct Port {
    way: Way,
    range: Option<(String, String)>,
}

/// Reads `input clk, output reg [3:0] q, r`. Direction and size hold until others come.
fn ports(list: &str, mut each: impl FnMut(&str, &Port)) {
    let mut now = Port::default();
    for item in list.split(',') {
        let range = RANGE.captures(item).map(|c| (c[1].trim().to_string(), c[2].trim().to_string()));
        let words = RANGE.replace_all(item, " ").replace('=', " = ");
        let words: Vec<&str> = words.split_whitespace().take_while(|w| *w != "=").collect();
        let Some(name) = words.last() else { continue };
        if let Some(way) = words.iter().find(|w| ["input", "output", "inout"].contains(w)) {
            now = Port { way: match *way { "output" => Way::Output, "input" => Way::Input, _ => Way::Both }, range: None };
        }
        if range.is_some() {
            now.range = range;
        }
        each(name, &now);
    }
}

/// The value of a whole number such as `width-1`.
fn number(text: &str, params: &[(String, String)], depth: u8) -> Option<i64> {
    /// Sums of products of numbers, names and what is in parentheses.
    fn sum(t: &mut std::iter::Peekable<std::vec::IntoIter<String>>, params: &[(String, String)], depth: u8) -> Option<i64> {
        let mut total = product(t, params, depth)?;
        while let Some(sign) = t.next_if(|w| w == "+" || w == "-") {
            let next = product(t, params, depth)?;
            total = if sign == "+" { total.checked_add(next)? } else { total.checked_sub(next)? };
        }
        Some(total)
    }
    fn product(t: &mut std::iter::Peekable<std::vec::IntoIter<String>>, params: &[(String, String)], depth: u8) -> Option<i64> {
        let mut total = one(t, params, depth)?;
        while let Some(sign) = t.next_if(|w| w == "*" || w == "/") {
            let next = one(t, params, depth)?;
            total = if sign == "*" { total.checked_mul(next)? } else { total.checked_div(next)? };
        }
        Some(total)
    }
    fn one(t: &mut std::iter::Peekable<std::vec::IntoIter<String>>, params: &[(String, String)], depth: u8) -> Option<i64> {
        let word = t.next()?;
        if word == "(" {
            let v = sum(t, params, depth)?;
            return t.next_if(|w| w == ")").map(|_| v);
        }
        if let Ok(n) = word.parse() {
            return Some(n);
        }
        number(&params.iter().find(|p| p.0 == word)?.1, params, depth.checked_sub(1)?)
    }
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+|[^\s\w]").unwrap());
    let words: Vec<String> = WORD.find_iter(text).map(|m| m.as_str().to_string()).collect();
    // Nobody writes more, and each parenthesis is a step deeper.
    if words.len() > 100 {
        return None;
    }
    let mut words = words.into_iter().peekable();
    sum(&mut words, params, depth).filter(|_| words.peek().is_none())
}

/// More pins than this are no part to draw.
const MOST_BITS: i64 = 256;

/// A source without its comments.
pub fn plain(source: &str) -> String {
    COMMENT.replace_all(source, " ").into_owned()
}

/// Everything of one module, from a source without comments.
pub fn text_of<'a>(plain: &'a str, module: &str) -> Option<&'a str> {
    HEADER.captures_iter(plain).find(|c| &c[1] == module).and_then(|c| c.get(0)).map(|m| m.as_str())
}

/// The modules in a source. Reads only their headers, so it also works while one is written.
/// One with vectors of a size that only a simulator can tell is left out.
pub fn modules(source: &str) -> Vec<Module> {
    let plain = plain(source);
    HEADER.captures_iter(&plain).filter_map(|c| {
        let tidy = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let sharp = c.name("sharp").map_or("", |s| s.as_str());
        let mut params: Vec<(String, String)> = sharp.split(',').filter_map(|p| ITEM.captures(p)).map(|p| (p[1].to_string(), tidy(&p[2]))).collect();
        params.extend(PARAMETER.captures_iter(&c["body"]).map(|p| (p[1].to_string(), tidy(&p[2]))));
        let mut known: HashMap<String, Port> = HashMap::new();
        for d in DIRECTION.captures_iter(&c["body"]) {
            ports(&d[0][..d[0].len() - 1], |name, port| drop(known.insert(name.into(), port.clone())));
        }
        let mut m = Module { name: c[1].into(), ports: Vec::new(), outputs: Vec::new(), inputs: Vec::new(), params: Vec::new() };
        let (mut fine, mut sizes) = (true, String::new());
        ports(c.name("ports").map_or("", |p| p.as_str()), |name, port| {
            let port = known.get(name).unwrap_or(port);
            let before = m.ports.len();
            match &port.range {
                None => m.ports.push(name.into()),
                Some((a, b)) => {
                    sizes += &format!(" {a} {b}");
                    match (number(a, &params, 8), number(b, &params, 8)) {
                        (Some(a), Some(b)) if a.abs_diff(b) < MOST_BITS as u64 => {
                            let step = if a > b { -1 } else { 1 };
                            m.ports.extend((0..=(b - a).abs()).map(|i| format!("{name}[{}]", a + i * step)));
                        }
                        _ => fine = false,
                    }
                }
            }
            let new = m.ports[before..].to_vec();
            match port.way {
                Way::Output => m.outputs.extend(new),
                Way::Input => m.inputs.extend(new),
                Way::Both => {}
            }
        });
        // Those that others are computed from count too.
        let mut used = vec![sizes];
        while let Some(text) = used.pop() {
            let (inside, rest) = params.into_iter().partition(|p: &(String, String)| text.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == p.0));
            params = rest;
            used.extend::<Vec<String>>(Vec::<(String, String)>::into_iter(inside).map(|p| p.1).collect());
        }
        m.params = params;
        (fine && m.ports.len() as i64 <= MOST_BITS).then_some(m)
    }).collect()
}

pub fn find() -> Result<PathBuf, Unavailable> {
    toolchain::find(&["openvaf-r", "openvaf"], &[".cargo/bin", ".local/bin", "/opt/homebrew/bin", "/usr/local/bin"]).ok_or_else(|| Unavailable {
        what: "Verilog-A models need OpenVAF, which is not installed".into(),
        install: "Get openvaf-r from github.com/OpenVAF/OpenVAF-Reloaded, put it into a folder of the PATH, such as ~/.local/bin, and try again".into(),
    })
}

/// What the compiler said is wrong, with the place in the file.
pub(crate) fn mistakes(file: &std::path::Path, log: &[String], line: Option<usize>) -> Vec<Problem> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut out = Vec::new();
    for (i, l) in log.iter().enumerate() {
        let Some(said) = l.trim().strip_prefix("error") else { continue };
        let said = said.trim_start_matches(|c| c != ':').trim_start_matches(':').trim();
        // The line after it is `  ┌─ file.va:12:5` or `--> file.va:12:5`.
        let place = log.get(i + 1).and_then(|l| l.split_once(&*name)).and_then(|(_, r)| r.trim_start_matches(':').split(':').next()?.trim().parse::<usize>().ok());
        out.push(Problem { detail: Some(l.trim().into()), ..Problem::error(match place {
            Some(n) => format!("{name}, line {n}: {said}"),
            None => format!("{name}: {said}"),
        }).at(line) });
    }
    if out.is_empty() {
        out.push(Problem { detail: log.last().cloned(), ..Problem::error(format!("OpenVAF could not compile {name}. The log says more")).at(line) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_headers() {
        let source = "`include \"disciplines.vams\"\n// module no(a);\n(* desc=\"x\" *) module my_diode(a, c);\n inout a, c; electrical a, c;\n\
            (*info=\"y\"*) parameter real is = 1e-14 from (0:inf);\n parameter integer n=1;\n analog I(a,c) <+ is*(limexp(V(a,c)/$vt)-1);\nendmodule\n\
            module amp(input electrical in, output electrical out);\nendmodule\nmodule unfinished(a";
        let m = modules(source);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0], Module { name: "my_diode".into(), ports: vec!["a".into(), "c".into()], outputs: vec![], inputs: vec![], params: vec![("is".into(), "1e-14".into()), ("n".into(), "1".into())] });
        assert_eq!((m[1].ports.join(" "), m[1].outputs.join(" ")), ("in out".into(), "out".into()));
    }

    #[test]
    fn vectors_have_a_pin_for_each_bit() {
        let source = "module counter #(parameter width = 4, parameter integer top = (width*2)-1, delay = 2) (\n input clk, reset,\n output reg [width-1:0] q, output full);\nendmodule\n\
            module old(a, b, y); input [0:1] a; input b; output y; reg y;\n parameter n = 3;\nendmodule\n\
            module strange #(parameter w = $clog2(8)) (input [w:0] a);\nendmodule\nmodule wide(input [999999999:0] a);\nendmodule\nmodule bench;\nendmodule";
        let m = modules(source);
        assert_eq!(m.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["counter", "old", "bench"]);
        assert_eq!(m[0].ports, ["clk", "reset", "q[3]", "q[2]", "q[1]", "q[0]", "full"]);
        assert_eq!(m[0].outputs, ["q[3]", "q[2]", "q[1]", "q[0]", "full"]);
        assert_eq!(m[0].params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["top", "delay"]);
        assert_eq!((m[1].ports.join(" "), m[1].outputs.join(" "), m[1].params.len()), ("a[0] a[1] b y".into(), "y".into(), 1));
        assert!(m[2].ports.is_empty() && digital(Path::new("x/A.SV")) && !digital(Path::new("a.va")));
    }

    #[test]
    fn mistakes_have_a_line() {
        let log: Vec<String> = ["error: unexpected token ';'", "   --> /x/bad.va:7:3", "error[L001]: something else"].map(String::from).to_vec();
        let p = mistakes(std::path::Path::new("/x/bad.va"), &log, Some(4));
        assert!(p[0].message.starts_with("bad.va, line 7: unexpected") && p[0].line == Some(4), "{p:?}");
        assert_eq!(p[1].message, "bad.va: something else");
    }
}
