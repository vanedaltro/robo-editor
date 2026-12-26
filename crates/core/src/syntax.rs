//! Which language a file is written in, and what an editor has to know about it.
//!
//! Both apps ask here, so that a file looks and behaves the same in either. The
//! languages for circuits have no small grammar to share, so [`lex`] colours them.

pub mod blocks;
pub mod edit;
pub mod lex;
pub mod words;

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    /// C and Arduino sketches too.
    Cpp,
    Rust,
    SystemVerilog,
    Verilog,
    VerilogA,
    VerilogAms,
    Spice,
    Toml,
    Json,
    Markdown,
    Python,
    Yaml,
    Cmake,
    Text,
}

use Language::*;

/// Enough of a file to tell what it is.
const LOOK: usize = 1 << 14;

impl Language {
    pub const ALL: [Language; 14] =
        [Cpp, Rust, SystemVerilog, Verilog, VerilogA, VerilogAms, Spice, Toml, Json, Markdown, Python, Yaml, Cmake, Text];

    /// By name, and by `text` where several languages share an ending. An empty
    /// file gets the language that Solder knows for the ending.
    pub fn of(path: &Path, text: &str) -> Self {
        let known = Self::by_name(path);
        let mut end = text.len().min(LOOK);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let text = &text[..end];
        let shared = matches!(ending(path).as_str(), "v" | "net" | "lib" | "mod" | "inc" | "ckt");
        if !shared || text.trim().is_empty() { known } else { by_content(known, text) }
    }

    /// Only by the name, for lists of files. [`Language::of`] is more certain.
    pub fn by_name(path: &Path) -> Self {
        match ending(path).as_str() {
            "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "ino" => Cpp,
            "rs" => Rust,
            "sv" | "svh" | "svi" => SystemVerilog,
            "v" | "vh" => Verilog,
            "va" => VerilogA,
            "vams" => VerilogAms,
            "cir" | "sp" | "spi" | "spice" | "net" | "ckt" | "lib" | "mod" | "subckt" | "inc" => Spice,
            "toml" | "ini" | "fsm" => Toml,
            "json" => Json,
            "md" => Markdown,
            "py" => Python,
            "yml" | "yaml" => Yaml,
            "cmake" => Cmake,
            _ if path.ends_with("CMakeLists.txt") => Cmake,
            _ => Text,
        }
    }

    /// For highlighters, which look languages up by such names.
    pub fn name(self) -> &'static str {
        match self {
            Cpp => "cpp",
            Rust => "rust",
            SystemVerilog => "systemverilog",
            Verilog => "verilog",
            VerilogA => "verilog-a",
            VerilogAms => "verilog-ams",
            Spice => "spice",
            Toml => "toml",
            Json => "json",
            Markdown => "markdown",
            Python => "python",
            Yaml => "yaml",
            Cmake => "cmake",
            Text => "text",
        }
    }

    pub fn by(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.name() == name)
    }

    pub fn is_verilog(self) -> bool {
        matches!(self, SystemVerilog | Verilog | VerilogA | VerilogAms)
    }

    /// The languages that [`lex`] and [`crate::index`] understand.
    pub fn is_hardware(self) -> bool {
        self.is_verilog() || self == Spice
    }

    /// What starts a comment that goes on to the end of the line.
    pub fn comment(self) -> Option<&'static str> {
        match self {
            Cpp | Rust | SystemVerilog | Verilog | VerilogA | VerilogAms => Some("//"),
            Spice => Some("*"),
            Toml | Python | Yaml | Cmake => Some("#"),
            Json | Markdown | Text => None,
        }
    }

    pub fn block_comment(self) -> Option<(&'static str, &'static str)> {
        (self == Cpp || self == Rust || self.is_verilog()).then_some(("/*", "*/"))
    }

    /// Spaces for one step inwards.
    pub fn indent(self) -> usize {
        if matches!(self, Rust | Python) { 4 } else { 2 }
    }

    pub fn brackets(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Text | Markdown => &[],
            Json => &[("[", "]"), ("{", "}")],
            _ => &[("(", ")"), ("[", "]"), ("{", "}")],
        }
    }

    /// Regular expressions for the text before the caret after which a new line
    /// goes one step inwards, and for the text after it that goes back out.
    pub fn indentation(self) -> Option<(&'static str, &'static str)> {
        match self {
            // A line that also ends what it starts stays level.
            _ if self.is_verilog() => Some((
                r"(?:[\(\[\{]|\b(?:begin|fork|generate|specify|table|case[xz]?\b[^;]*\)(?:\s*inside)?|begin\s*:\s*\w+))\s*(?://.*)?$|^\s*(?:(?:connect)?module|macromodule|interface|package|program|class|discipline|nature|(?:\w+\s+)*(?:function|task))\b[^;]*;\s*(?://.*)?$",
                r"^\s*(?:[\)\]\}]|end(?:case|module|function|task|class|package|interface|program|generate|specify|table|primitive|group|clocking|property|sequence|checker|discipline|nature)?\b|join(?:_any|_none)?\b)",
            )),
            Spice => Some((r"(?i)^\s*\.(?:subckt|control|if|elseif|else)\b", r"(?i)^\s*\.(?:ends|endc|endif|else|elseif)\b")),
            _ => None,
        }
    }
}

pub(crate) fn ending(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Endings that other programs use too: `.v` for Coq and V, `.net` for KiCad,
/// `.lib` for Liberty and KiCad, `.mod` for Go and Fortran, `.inc` for anyone.
fn by_content(known: Language, text: &str) -> Language {
    let lines = || text.lines().map(str::trim_start).filter(|l| !l.is_empty());
    let first = lines().next().unwrap_or("");
    let word = |l: &str| l.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("").to_ascii_lowercase();
    if text.contains('\0') {
        return Text;
    }
    let verilog = || {
        lines().any(|l| {
            matches!(word(l).as_str(), "endmodule" | "always" | "assign" | "localparam" | "parameter"
                | "`timescale" | "`include" | "`define" | "`ifdef" | "`ifndef" | "`default_nettype")
        })
    };
    if known == Verilog {
        // Its own words come first, because Coq has a `Module` as well.
        let foreign = || {
            lines().any(|l| {
                let w = l.split_whitespace().next().unwrap_or("");
                matches!(w, "Require" | "Theorem" | "Lemma" | "Definition" | "Proof." | "Qed." | "Inductive" | "Fixpoint")
                    || l.starts_with("fn main(") || l.starts_with("pub fn ") || l.starts_with("module main")
            })
        };
        return if foreign() && !text.contains("endmodule") { Text } else { Verilog };
    }
    // KiCad, EDIF, XML and Liberty, before anything that SPICE could take for a title.
    if first.starts_with(['(', '<', '{', '#', '[']) || first.starts_with("EESchema") || first.starts_with("PADS") || first.starts_with("library") && text.contains('{') {
        return if verilog() { Verilog } else { Text };
    }
    let card = |l: &str| {
        let w = word(l);
        w.starts_with('.') && words::describe(&words::COMMANDS, &w).is_some()
    };
    if lines().any(card) {
        return Spice;
    }
    if verilog() {
        return Verilog;
    }
    // Left without a single dot command: elements with a value, or comments with a star.
    let element = |l: &str| l.starts_with(|c: char| c.is_ascii_alphabetic()) && l.split_whitespace().count() >= 4 && !l.contains(';') && !l.ends_with(['{', ':']);
    let count = lines().take(40).count();
    let fits = lines().take(40).filter(|l| l.starts_with(['*', '+']) || element(l)).count();
    if fits * 4 >= count * 3 { Spice } else { Text }
}

#[cfg(test)]
mod tests;
