//! Verilog-A models: what a module looks like from outside, and compiling it for ngspice.

use super::{Problem, Unavailable};
use crate::toolchain;
use regex::Regex;
use std::path::PathBuf;
use std::sync::LazyLock;

/// The outside of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub name: String,
    pub ports: Vec<String>,
    /// Parameters with their usual values.
    pub params: Vec<(String, String)>,
}

static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)//[^\n]*|/\*.*?\*/|\(\*.*?\*\)").unwrap());
static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\b(?:module|macromodule)\s+([A-Za-z_][\w$]*)\s*(?:#\s*\((?P<sharp>.*?)\)\s*)?(?:\((?P<ports>[^;]*)\))?\s*;(?P<body>.*?)\bendmodule\b").unwrap());
static PARAMETER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\bparameter\s+(?:real\s+|integer\s+|string\s+)?([A-Za-z_]\w*)\s*=\s*([^;]*?)\s*(?:\b(?:from|exclude)\b[^;]*)?;").unwrap());

/// The modules in a source. Reads only their headers, so it also works while one is written.
pub fn modules(source: &str) -> Vec<Module> {
    let plain = COMMENT.replace_all(source, " ");
    HEADER
        .captures_iter(&plain)
        .map(|c| Module {
            name: c[1].into(),
            // `inout electrical a` has the name last, and a bus its size before it.
            ports: c.name("ports").map_or("", |p| p.as_str()).split(',').filter_map(|p| p.split_whitespace().last()).map(String::from).collect(),
            params: PARAMETER.captures_iter(&c["body"]).map(|p| (p[1].to_string(), p[2].split_whitespace().collect::<Vec<_>>().join(" "))).collect(),
        })
        .collect()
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
        assert_eq!(m[0], Module { name: "my_diode".into(), ports: vec!["a".into(), "c".into()], params: vec![("is".into(), "1e-14".into()), ("n".into(), "1".into())] });
        assert_eq!(m[1].ports, ["in", "out"]);
    }

    #[test]
    fn mistakes_have_a_line() {
        let log: Vec<String> = ["error: unexpected token ';'", "   --> /x/bad.va:7:3", "error[L001]: something else"].map(String::from).to_vec();
        let p = mistakes(std::path::Path::new("/x/bad.va"), &log, Some(4));
        assert!(p[0].message.starts_with("bad.va, line 7: unexpected") && p[0].line == Some(4), "{p:?}");
        assert_eq!(p[1].message, "bad.va: something else");
    }
}
