//! What a breakpoint may ask for besides its line, and how breakpoints are kept.

use super::Breakpoint;
use crate::disk;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// In the project, but not for sharing: `.solder` is left out of version control.
const FILE: &str = ".solder/breakpoints.json";
/// More of them are a mistake in the file.
const MOST: usize = 500;

/// When a breakpoint counts. The usual one always does, and stops.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// Only while this is true, such as `speed > 100`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub when: String,
    /// Only from this time on that the program gets there. 0 and 1 are the first.
    #[serde(skip_serializing_if = "is_zero")]
    pub from: u32,
    /// Writes this and goes on. Expressions are in braces, such as `speed is {speed}`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub say: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Rule {
    /// Reads `if speed > 100 from 5 say speed is {speed}`. Each part may be missing.
    pub fn read(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let mut rule = Self::default();
        let (rest, say) = match find(text, "say") {
            Some(at) => (&text[..at], text[at + 3..].trim()),
            None => (text, ""),
        };
        if rest.len() < text.len() && say.is_empty() {
            return Err("After say comes the text, such as: say speed is {speed}".into());
        }
        rule.say = say.into();
        // The last one, because the word can be in a condition too.
        let words = rest.trim_end();
        let (rest, from) = match words.rsplit_once(char::is_whitespace) {
            Some((before, n)) if n.bytes().all(|b| b.is_ascii_digit()) && (before.trim_end() == "from" || before.trim_end().ends_with(" from")) => {
                (before.trim_end().trim_end_matches("from"), n.parse().map_err(|_| "That number is too large.")?)
            }
            _ => (words, 0),
        };
        rule.from = from;
        let rest = rest.trim();
        if rest.is_empty() {
            return Ok(rule);
        }
        match rest.strip_prefix("if").filter(|r| r.starts_with(|c: char| c.is_whitespace() || c == '(')) {
            Some(when) if !when.trim().is_empty() => rule.when = when.trim().into(),
            _ => return Err("Write it such as: if speed > 100, from 5, or say speed is {speed}".into()),
        }
        Ok(rule)
    }

    /// The expressions in the text to write, and the text around them.
    pub(super) fn pieces(&self) -> Vec<Piece<'_>> {
        let (mut out, mut rest) = (Vec::new(), self.say.as_str());
        while let Some((before, more)) = rest.split_once('{') {
            let Some((inside, after)) = more.split_once('}') else { break };
            out.extend([Piece::Text(before), Piece::Value(inside.trim())]);
            rest = after;
        }
        out.push(Piece::Text(rest));
        out
    }
}

/// Where a word stands by itself, outside of quotes.
fn find(text: &str, word: &str) -> Option<usize> {
    let mut quoted = None;
    let mut before = ' ';
    for (i, c) in text.char_indices() {
        match quoted {
            Some(q) if c == q && before != '\\' => quoted = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quoted = Some(c),
            None if before.is_whitespace() && text[i..].starts_with(word) && text[i + word.len()..].chars().next().is_none_or(char::is_whitespace) => return Some(i),
            None => {}
        }
        before = c;
    }
    None
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        if !self.when.is_empty() {
            parts.push(format!("if {}", self.when));
        }
        if self.from > 1 {
            parts.push(format!("from {}", self.from));
        }
        if !self.say.is_empty() {
            parts.push(format!("say {}", self.say));
        }
        f.write_str(&parts.join(" "))
    }
}

pub(super) enum Piece<'a> {
    Text(&'a str),
    Value(&'a str),
}

#[derive(Serialize, Deserialize)]
struct Kept {
    file: String,
    /// From 1, as people count.
    line: u32,
    #[serde(flatten)]
    rule: Rule,
}

/// Remembers breakpoints for the next time that the project is opened. They do not change
/// anything else, so a failure is not worth a message.
pub fn keep(root: &Path, breakpoints: &[Breakpoint]) {
    let path = root.join(FILE);
    let kept: Vec<Kept> = breakpoints.iter().filter_map(|b| {
        let inside = b.path.strip_prefix(root).ok()?;
        let file = inside.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        Some(Kept { file, line: b.line + 1, rule: b.rule.clone() })
    }).collect();
    if kept.is_empty() {
        if disk::is_file(&path) {
            let _ = disk::remove_file(&path);
        }
        return;
    }
    let folder = root.join(".solder");
    if disk::create_dir_all(&folder).is_err() {
        return;
    }
    let ignore = folder.join(".gitignore");
    if !disk::is_file(&ignore) {
        let _ = disk::write(&ignore, "*\n");
    }
    if let Ok(text) = serde_json::to_string_pretty(&kept) {
        let _ = disk::write(&path, text + "\n");
    }
}

/// The breakpoints of the last time, without those whose line is gone. They get the ids from `first` on.
pub fn kept(root: &Path, first: u64) -> Vec<Breakpoint> {
    let Ok(text) = disk::read_to_string(&root.join(FILE)) else { return Vec::new() };
    let kept: Vec<Kept> = serde_json::from_str(&text).unwrap_or_default();
    let mut lines: std::collections::HashMap<PathBuf, u32> = Default::default();
    let mut out: Vec<Breakpoint> = Vec::new();
    for k in kept.into_iter().take(MOST) {
        let inside = PathBuf::from(&k.file);
        if !inside.components().all(|c| matches!(c, Component::Normal(_))) || !crate::project::is_source(&inside) {
            continue;
        }
        let path = root.join(inside);
        let there = *lines.entry(path.clone()).or_insert_with(|| disk::read_to_string(&path).map_or(0, |t| t.lines().count() as u32));
        if (1..=there).contains(&k.line) && !out.iter().any(|b| b.path == path && b.line == k.line - 1) {
            out.push(Breakpoint { id: first + out.len() as u64, path, line: k.line - 1, rule: k.rule });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_read_and_written() {
        let rule = |when: &str, from, say: &str| Rule { when: when.into(), from, say: say.into() };
        for (text, is) in [
            ("", rule("", 0, "")),
            ("if speed > 100", rule("speed > 100", 0, "")),
            ("if (a && b)", rule("(a && b)", 0, "")),
            ("from 5", rule("", 5, "")),
            ("if from > 3 from 12 say at {from} now", rule("from > 3", 12, "at {from} now")),
            ("say if from 3", rule("", 0, "if from 3")),
            ("if name == \"say it\"", rule("name == \"say it\"", 0, "")),
        ] {
            assert_eq!(Rule::read(text).unwrap(), is, "{text}");
            assert_eq!(Rule::read(&is.to_string()).unwrap(), is);
        }
        for wrong in ["speed > 100", "if", "say", "from many", "from 99999999999"] {
            assert!(Rule::read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn breakpoints_are_there_again_the_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.cpp"), "a\nb\nc\n").unwrap();
        let at = |id, line, rule: &str| Breakpoint { id, path: root.join("src/main.cpp"), line, rule: Rule::read(rule).unwrap() };
        keep(root, &[at(4, 1, "if x > 2 say {x}"), at(9, 2, ""), Breakpoint { path: "/elsewhere/a.cpp".into(), ..at(1, 0, "") }]);
        assert_eq!(kept(root, 20), [at(20, 1, "if x > 2 say {x}"), at(21, 2, "")]);
        assert_eq!(std::fs::read_to_string(root.join(".solder/.gitignore")).unwrap(), "*\n");
        // The file got shorter meanwhile.
        std::fs::write(root.join("src/main.cpp"), "a\nb").unwrap();
        assert_eq!(kept(root, 1).len(), 1);
        std::fs::write(root.join(FILE), r#"[{"file": "../x.cpp", "line": 1}, {"file": "/etc/passwd", "line": 1}, {"file": "src/main.cpp", "line": 0}]"#).unwrap();
        assert!(kept(root, 1).is_empty());
        keep(root, &[]);
        assert!(!root.join(FILE).exists());
    }
}
