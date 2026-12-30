//! Makes a circuit safe and complete before a simulator sees it.
//!
//! ngspice does more than simulate: `.control` blocks, comments that start with `*#` and
//! files that start with `*ng_script` hold commands, `shell` among them, and some models
//! start programs or load compiled code. So opening a circuit from somebody else and
//! pressing Run must not be enough for any of that. What a simulator gets is therefore built
//! anew, from lines of kinds that are known to be harmless:
//!
//! - Only elements and the dot lines in `parse::CIRCUIT` pass. No comments, no `.control`.
//! - Lines are joined first, so a word cannot hide across two of them.
//! - Included files are read here and pass through the same filter. The simulator never
//!   opens one itself. Files outside the circuit's folder need [`Trust::files`].
//! - Models that start programs, load libraries or read files are refused by their type.
//! - The title is Solder's own.
//!
//! With [`Trust::programs`], `.control` blocks and those models pass as they are.

use super::analysis::{Analysis, Step};
use super::parse::{self, Card, CardKind, starts};
use super::{Permission, Problem, value};
use crate::disk;
use std::path::{Path, PathBuf};

/// What the user has allowed for this circuit. Nothing by default. Ask the user before
/// setting one of these, and never read them from the circuit or its project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    /// Run `.control` blocks and load compiled models. Both can do anything the user can.
    pub programs: bool,
    /// Read included files from anywhere, not only from the folder of the circuit.
    pub files: bool,
}

/// One line for the simulator.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    /// Where it came from in the circuit. For included files, the line that includes them.
    pub line: Option<usize>,
    /// The included file and the line in it.
    pub file: Option<(PathBuf, usize)>,
}

#[derive(Clone, Debug, Default)]
pub struct Deck {
    pub title: String,
    /// Elements and definitions, without title, analyses and `.end`.
    pub lines: Vec<Line>,
    pub analyses: Vec<(Analysis, Option<usize>)>,
    pub steps: Vec<(Step, Option<usize>)>,
    /// Verilog-A and Verilog sources from `.hdl "file.va"`, and the macros set after the name,
    /// such as `define=FAST`.
    pub veriloga: Vec<(PathBuf, Option<usize>, String)>,
    /// Compiled models from `.hdl "file.osdi"`. Only with [`Trust::programs`].
    pub compiled: Vec<PathBuf>,
    /// `.control` blocks. Only with [`Trust::programs`].
    pub control: Vec<String>,
    pub problems: Vec<Problem>,
}

/// Enough for a whole process kit, and too little to fill the memory.
const MOST_BYTES: u64 = 64 << 20;
const DEEPEST: usize = 24;

/// Models of ngspice that start a program or load a library, and those that open files.
const PROGRAMS: &[&str] = &["d_process", "d_cosim"];
const FILES: &[&str] = &["filesource", "d_source", "d_state", "table2d", "table3d", "file_source"];

pub fn prepare(text: &str, folder: &Path, trust: Trust) -> Deck {
    prepare_with(text, folder, trust, &[])
}

/// With files that are not on the disk, by their place under the folder.
pub(super) fn prepare_with(text: &str, folder: &Path, trust: Trust, inside: &[(PathBuf, String)]) -> Deck {
    let mut reader = Reader { root: disk::canonicalize(folder).unwrap_or_else(|_| folder.into()), trust, inside, left: MOST_BYTES, deck: Deck::default() };
    let cards = parse::cards(text, true);
    reader.deck.title = cards.first().filter(|c| c.kind == CardKind::Title).map(|c| c.text.trim_start_matches(['*', ' ']).to_string()).unwrap_or_default();
    let base = reader.root.clone();
    reader.read(&cards, &base, None, 0);
    reader.deck
}

struct Reader<'a> {
    root: PathBuf,
    trust: Trust,
    inside: &'a [(PathBuf, String)],
    left: u64,
    deck: Deck,
}

impl Reader<'_> {
    /// `from` is the including line and the file, for the cards of an included file.
    fn read(&mut self, cards: &[Card], base: &Path, from: Option<(Option<usize>, &Path)>, depth: usize) {
        let mut told = false;
        for c in cards {
            let line = from.map_or(Some(c.line), |(l, _)| l);
            let word = c.word();
            match c.kind {
                CardKind::Title | CardKind::Comment => {}
                CardKind::Control if self.trust.programs => self.deck.control.push(c.text.clone()),
                CardKind::Control => {
                    if !told {
                        self.problem(Problem {
                            needs: Some(Permission::Programs),
                            ..Problem::warning("Left out the .control block. Its commands can start programs, so Solder runs them only if you allow it").at(line)
                        });
                    }
                    told = true;
                }
                CardKind::Element => self.push(c, line, from),
                CardKind::Dot if word == ".end" => break,
                CardKind::Dot if Analysis::is(&word) => match Analysis::parse(&c.text) {
                    Ok(a) => self.deck.analyses.push((a, line)),
                    Err(e) => self.problem(Problem::error(e).at(line)),
                },
                CardKind::Dot => match word.as_str() {
                    ".step" => match Step::parse(&c.text) {
                        Ok(s) => self.deck.steps.push((s, line)),
                        Err(e) => self.problem(Problem::error(e).at(line)),
                    },
                    ".include" | ".inc" | ".incl" | ".lib" => self.include(c, base, line, depth),
                    ".hdl" => self.compiled(c, base, line),
                    ".model" => self.model(c, line, from),
                    // Solder saves what is needed, and measures by itself.
                    ".meas" | ".measure" | ".four" => {
                        self.problem(Problem::warning(format!("Left out {word}. Measure in the plot instead, or with solder-cli spice run --measure")).at(line));
                    }
                    w if parse::CIRCUIT.contains(&w) => self.push(c, line, from),
                    w if parse::COMMANDS.contains(&w) => {}
                    w => self.problem(Problem::warning(format!("Left out `{w}`, which Solder does not know")).at(line)),
                },
            }
        }
    }

    fn push(&mut self, c: &Card, line: Option<usize>, from: Option<(Option<usize>, &Path)>) {
        // A bare carriage return or the like must not start a line of its own.
        let text: String = c.text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        self.deck.lines.push(Line { text, line, file: from.map(|(_, f)| (f.to_path_buf(), c.line)) });
    }

    fn problem(&mut self, p: Problem) {
        // An included file can have the same mistake a thousand times.
        if !self.deck.problems.contains(&p) {
            self.deck.problems.push(p);
        }
    }

    fn model(&mut self, c: &Card, line: Option<usize>, from: Option<(Option<usize>, &Path)>) {
        let kind = parse::model(&c.text).map(|m| m.kind).unwrap_or_default();
        let has = |list: &[&str]| list.contains(&kind.as_str());
        if has(PROGRAMS) && !self.trust.programs || has(FILES) && !(self.trust.files || self.trust.programs) {
            let (does, needs) = if has(PROGRAMS) { ("starts another program", Permission::Programs) } else { ("reads a file", Permission::File(self.root.clone())) };
            return self.problem(Problem { needs: Some(needs), ..Problem::error(format!("A model of type {kind} {does}. Solder uses it only if you allow it")).at(line) });
        }
        // Expressions in the place of the type would only be known later.
        if !kind.starts_with(|c: char| c.is_alphanumeric() || c == '_') || kind.contains(['{', '\'', '"', '$']) {
            return self.problem(Problem::error("A .model needs a name and a type: .model FAST D(IS=1n)").at(line));
        }
        self.push(c, line, from);
    }

    /// The full path of a file that may be read, or a problem.
    fn allowed(&mut self, name: &str, base: &Path, line: Option<usize>) -> Option<PathBuf> {
        let name = name.trim_matches(['"', '\'']);
        let path = match name.strip_prefix("~/").and_then(|rest| Some(std::env::home_dir()?.join(rest))) {
            Some(home) => home,
            None => base.join(name),
        };
        if self.inside.iter().any(|f| self.root.join(&f.0) == path) {
            return Some(path);
        }
        let Ok(full) = disk::canonicalize(&path) else {
            self.problem(Problem { name: Some(name.into()), ..Problem::error(format!("There is no file {name}. Its place counts from {}", base.display())).at(line) });
            return None;
        };
        if !full.starts_with(&self.root) && !self.trust.files {
            self.problem(Problem {
                needs: Some(Permission::File(full.clone())),
                ..Problem::error(format!("{} is outside the folder of this circuit. Copy it there, or allow Solder to read it", full.display())).at(line)
            });
            return None;
        }
        // Reading a device or a pipe could last for ever.
        if !disk::is_file(&full) {
            self.problem(Problem::error(format!("{} is not a file", full.display())).at(line));
            return None;
        }
        Some(full)
    }

    fn include(&mut self, c: &Card, base: &Path, line: Option<usize>, depth: usize) {
        let words = quoted(c.rest());
        let Some(name) = words.first() else {
            return self.problem(Problem::error(format!("{} needs the name of a file: .include \"models.lib\"", c.word())).at(line));
        };
        let section = words.get(1).filter(|_| c.word() == ".lib");
        if depth >= DEEPEST {
            return self.problem(Problem::error(format!("Files include each other more than {DEEPEST} times, perhaps in a circle, at {name}")).at(line));
        }
        let Some(full) = self.allowed(name, base, line) else { return };
        let bytes = match disk::read(&full) {
            Ok(b) => b,
            Err(e) => return self.problem(Problem::error(format!("Cannot read {}: {e}", full.display())).at(line)),
        };
        if bytes.len() as u64 > self.left {
            return self.problem(Problem::error(format!("The included files are larger than {} MB together", MOST_BYTES >> 20)).at(line));
        }
        self.left -= bytes.len() as u64;
        // Old model files are not always UTF-8.
        let text = String::from_utf8_lossy(&bytes);
        let mut cards = parse::cards(&text, false);
        if let Some(section) = section {
            let of = |c: &Card| (c.kind == CardKind::Dot && c.word() == ".lib").then(|| quoted(c.rest())).filter(|w| w.len() == 1).map(|w| w[0].clone());
            let Some(first) = cards.iter().position(|c| of(c).is_some_and(|s| s.eq_ignore_ascii_case(section))) else {
                return self.problem(Problem::error(format!("{name} has no part called {section}")).at(line));
            };
            let last = cards[first..].iter().position(|c| c.kind == CardKind::Dot && c.word() == ".endl").map_or(cards.len(), |n| first + n);
            cards = cards[first + 1..last].to_vec();
        }
        let folder = full.parent().unwrap_or(base).to_path_buf();
        self.read(&cards, &folder, Some((line, &full)), depth + 1);
    }

    fn compiled(&mut self, c: &Card, base: &Path, line: Option<usize>) {
        let words = quoted(c.rest());
        let Some(name) = words.first() else {
            return self.problem(Problem::error(".hdl needs the name of a file: .hdl \"diode.va\"").at(line));
        };
        let Some(full) = self.allowed(name, base, line) else { return };
        if full.extension().is_some_and(|e| e.eq_ignore_ascii_case("osdi")) {
            if self.trust.programs {
                self.deck.compiled.push(full);
            } else {
                self.problem(Problem {
                    needs: Some(Permission::Programs),
                    ..Problem::error(format!("{name} is compiled code. Use its Verilog-A source, or allow Solder to run code from this circuit")).at(line)
                });
            }
        } else if !self.deck.veriloga.iter().any(|v| v.0 == full) {
            let macros: Vec<_> = words[1..].iter().filter(|w| w.to_lowercase().starts_with("define=")).cloned().collect();
            self.deck.veriloga.push((full, line, macros.join(" ")));
        }
    }
}

/// Words at spaces, with names in quotes whole.
fn quoted(text: &str) -> Vec<String> {
    let (mut out, mut rest) = (Vec::new(), text.trim());
    while let Some(c) = rest.chars().next() {
        let (word, after) = if c == '"' || c == '\'' {
            rest[1..].split_once(c).unwrap_or((&rest[1..], ""))
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        out.push(word.to_string());
        rest = after.trim_start();
    }
    out
}

/// Whether a subcircuit begins here.
pub(super) fn starts_part(line: &str) -> bool {
    starts(line, ".subckt") || starts(line, ".macro")
}

impl Deck {
    /// The lines with one stepped value in place. The error is for the user.
    pub fn set(&mut self, what: &str, to: f64) -> Result<(), String> {
        let text = value::format_with(to, 12);
        if what.eq_ignore_ascii_case("temp") {
            self.lines.retain(|l| !starts(&l.text, ".temp"));
            self.lines.push(Line { text: format!(".temp {to}"), line: None, file: None });
            return Ok(());
        }
        let mut depth = 0;
        let mut done = false;
        for l in &mut self.lines {
            if starts_part(&l.text) {
                depth += 1;
            } else if starts(&l.text, ".ends") || starts(&l.text, ".eom") {
                depth -= 1;
            }
            if depth > 0 {
                continue;
            }
            let found = if starts(&l.text, ".param") { assignment(&l.text, what) } else { own_value(&l.text, what) };
            if let Some((from, end)) = found {
                l.text.replace_range(from..end, &text);
                done = true;
            }
        }
        if done { Ok(()) } else { Err(format!(".step cannot find {what}. Add .param {what}=1, or name a resistor, capacitor, inductor or source")) }
    }

    /// Names of elements outside subcircuits.
    pub fn elements(&self) -> impl Iterator<Item = &Line> {
        let mut depth = 0;
        self.lines.iter().filter(move |l| {
            if starts_part(&l.text) {
                depth += 1;
            } else if starts(&l.text, ".ends") || starts(&l.text, ".eom") {
                depth -= 1;
            }
            depth == 0 && !l.text.starts_with('.')
        })
    }
}

/// Where the value of a parameter is in a `.param` line.
fn assignment(text: &str, name: &str) -> Option<(usize, usize)> {
    let t = parse::tokens(text);
    let i = t.iter().position(|t| t.names && t.text.eq_ignore_ascii_case(name))?;
    // An expression without braces can have spaces, so it ends where the next name starts.
    let start = t.get(i + 1)?.at;
    let end = t[i + 2..].iter().find(|t| t.names).map_or(text.len(), |t| t.at);
    Some((start, start + text[start..end].trim_end().len()))
}

/// Where the value of an element with this name is.
fn own_value(text: &str, name: &str) -> Option<(usize, usize)> {
    let t = parse::tokens(text);
    let first = t.first().filter(|t| t.text.eq_ignore_ascii_case(name))?;
    let letter = first.text.chars().next()?.to_ascii_uppercase();
    let v = match letter {
        'R' | 'C' | 'L' => t.get(3)?,
        'V' | 'I' => match t.iter().position(|t| t.text.eq_ignore_ascii_case("dc")) {
            Some(i) => t.get(i + 1)?,
            None => t.get(3)?,
        },
        _ => return None,
    };
    (!v.names).then_some((v.at, v.at + v.text.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(d: &Deck) -> Vec<&str> {
        d.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn nothing_that_starts_programs_gets_through() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("inner.lib"), "*ng_script\n.CONTROL\nshell touch x\n.endc\n*#shell touch x\nR9 a 0 1\n").unwrap();
        let text = "*ng_script\n*#shell touch x\n* #shell x\n  .Control\nshell touch x\nsystem ls\n.endc\n.con\n+trol\n.exec ls\nR1 a 0 1k\n\
            .include inner.lib\n.model p d_process (process_file=\"x\")\n.model q D_\n+COSIM(simulation=\"x.so\")\n.model r d_cosim(simulation=\"x.so\")\n\
            .model s filesource (file=\"/etc/passwd\")\n.hdl \"inner.lib\"\n.model t {d_process}\nR2 a 0 1\r*#shell x\n";
        let d = prepare(text, dir.path(), Trust::default());
        let all = lines(&d).join("\n").to_lowercase();
        for bad in ["shell", "control", "d_process", "d_cosim", "script", "\n*", "filesource", ".exec"] {
            assert!(!all.contains(bad) || bad == "shell" && all.contains("1 *#shell"), "{bad} in {all}");
        }
        assert!(d.lines.iter().all(|l| !l.text.contains(['\n', '\r']) && !l.text.starts_with(['*', '+'])));
        assert!(all.contains("r1 a 0 1k") && all.contains("r9 a 0 1"));
        assert!(d.control.is_empty());
        assert!(d.problems.iter().any(|p| p.needs == Some(Permission::Programs) && p.line == Some(3)));
        let d = prepare(text, dir.path(), Trust { programs: true, files: true });
        assert!(d.control.iter().any(|l| l == "shell touch x"));
    }

    #[test]
    fn files_outside_the_folder_need_permission() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("own");
        std::fs::create_dir_all(own.join("models")).unwrap();
        std::fs::write(dir.path().join("secret"), "Rsecret a 0 1\n").unwrap();
        std::fs::write(own.join("models/a.lib"), "D1 a 0 M\n.inc 'b c.lib'\n").unwrap();
        std::fs::write(own.join("models/b c.lib"), ".model M D\n.include ../../secret\n").unwrap();
        let text = "t\nR1 a 0 1\n.include \"models/a.lib\"\n.include nowhere.lib\n";
        let d = prepare(text, &own, Trust::default());
        assert_eq!(lines(&d), ["R1 a 0 1", "D1 a 0 M", ".model M D"]);
        assert_eq!(d.lines[2].line, Some(2));
        assert_eq!(d.lines[2].file.as_ref().unwrap().1, 0);
        assert!(matches!(d.problems[0].needs, Some(Permission::File(_))), "{:?}", d.problems);
        assert!(d.problems[1].message.contains("nowhere.lib") && d.problems[1].line == Some(3));
        let d = prepare(text, &own, Trust { files: true, ..Trust::default() });
        assert_eq!(d.lines.len(), 4);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("secret"), own.join("link.lib")).unwrap();
            assert!(prepare("t\n.inc link.lib\n", &own, Trust::default()).lines.is_empty(), "a link is no way out");
            assert!(prepare("t\n.inc /dev/zero\n", &own, Trust { files: true, ..Trust::default() }).lines.is_empty());
        }
    }

    #[test]
    fn sections_and_circles() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("p.lib"), ".lib tt\n.param x=1\n.endl\n.lib ff\n.param x=2\n.endl\n").unwrap();
        std::fs::write(dir.path().join("loop.lib"), "R1 a 0 1\n.include loop.lib\n").unwrap();
        let d = prepare("t\n.lib 'p.lib' FF\n", dir.path(), Trust::default());
        assert_eq!(lines(&d), [".param x=2"]);
        assert!(prepare("t\n.lib p.lib ss\n", dir.path(), Trust::default()).problems[0].message.contains("ss"));
        let d = prepare("t\n.include loop.lib\n", dir.path(), Trust::default());
        assert!(d.problems[0].message.contains("circle"));
    }

    #[test]
    fn takes_out_analyses_and_sets_values() {
        let mut d = prepare("My title\nR1 a 0 1k\nV1 a 0 DC 5 AC 1\n.param x = 2 * 3 y=4\n.tran 1u 1m\n.step param y 1 2 1\n.subckt S a\nR1 a 0 7\n.ends\n.end\nR3 a 0 1\n", Path::new("."), Trust::default());
        assert_eq!(d.title, "My title");
        assert_eq!((d.analyses.len(), d.steps.len(), d.lines.len()), (1, 1, 6));
        d.set("x", 9.).unwrap();
        d.set("Y", 1e4).unwrap();
        d.set("r1", 2200.).unwrap();
        d.set("V1", 3.).unwrap();
        d.set("temp", 50.).unwrap();
        assert_eq!(lines(&d), ["R1 a 0 2.2k", "V1 a 0 DC 3 AC 1", ".param x = 9 y=10k", ".subckt S a", "R1 a 0 7", ".ends", ".temp 50"]);
        assert!(d.set("nope", 1.).unwrap_err().contains(".param nope"));
        assert_eq!(d.elements().count(), 2);
    }
}
