//! Finding text in all files of a project, for the desktop and the terminal.

use crate::project::{Node, Project};
use std::borrow::Cow;
use std::ops::Range;
use std::path::PathBuf;

/// A longer file is a recording or a listing, and no one's source.
pub const MAX_FILE: u64 = 1 << 20;

/// All files of the project, without build output.
pub fn files(project: &Project) -> Vec<PathBuf> {
    fn walk(nodes: Vec<Node>, out: &mut Vec<PathBuf>) {
        for n in nodes {
            if n.is_dir { walk(n.children, out) } else { out.push(n.path) }
        }
    }
    let mut out = Vec::new();
    walk(project.tree(), &mut out);
    out
}

/// Line, column in characters and text of every line that has `needle`, in any case.
pub fn places<'a>(text: &'a str, needle: &str) -> impl Iterator<Item = (u32, u32, &'a str)> {
    Wanted { text: needle.into(), ..Wanted::default() }.places(text)
}

/// What to look for, and how closely it has to fit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    pub text: String,
    /// Capital and small letters differ.
    pub exact: bool,
    /// `led` is not in `oled` nor in `led_pin`.
    pub words: bool,
}

impl Wanted {
    /// The places in `text`, in bytes. None overlaps another.
    pub fn spans(&self, text: &str) -> Vec<Range<usize>> {
        // ASCII only, so that byte positions stay those of the text.
        let same = |t: &'_ str| -> String { t.to_ascii_lowercase() };
        let (hay, needle): (Cow<str>, Cow<str>) = if self.exact { (text.into(), self.text.as_str().into()) } else { (same(text).into(), same(&self.text).into()) };
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let (Some(first), Some(last)) = (needle.chars().next(), needle.chars().next_back()) else { return Vec::new() };
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(at) = hay[from..].find(&*needle).map(|i| from + i) {
            let end = at + needle.len();
            let longer = word(first) && text[..at].chars().next_back().is_some_and(word) || word(last) && text[end..].chars().next().is_some_and(word);
            if self.words && longer {
                from = at + first.len_utf8();
            } else {
                out.push(at..end);
                from = end;
            }
        }
        out
    }

    /// Line, column in characters and text of every line that has it.
    pub fn places<'a>(self, text: &'a str) -> impl Iterator<Item = (u32, u32, &'a str)> + use<'a> {
        text.lines().enumerate().filter_map(move |(line, l)| {
            let at = self.spans(l).first()?.start;
            Some((line as u32, l[..at].chars().count() as u32, l))
        })
    }

    /// The text with `with` at every place, and how many there were.
    pub fn replace(&self, text: &str, with: &str) -> (String, usize) {
        let spans = self.spans(text);
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        for s in &spans {
            out.push_str(&text[from..s.start]);
            out.push_str(with);
            from = s.end;
        }
        out.push_str(&text[from..]);
        (out, spans.len())
    }
}

/// What is before, at and after `column` in a line, short enough for a row in a list.
pub fn excerpt(line: &str, column: u32, length: usize) -> [String; 3] {
    const BEFORE: usize = 60;
    const AFTER: usize = 120;
    let chars: Vec<char> = line.chars().collect();
    let column = (column as usize).min(chars.len());
    let end = (column + length).min(chars.len());
    let first = chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0).min(column);
    let from = first.max(column.saturating_sub(BEFORE));
    let to = chars.len().min(end + AFTER);
    let text = |a: usize, b: usize| chars[a..b].iter().map(|c| if *c == '\t' { ' ' } else { *c }).collect::<String>();
    let cut = |yes: bool| if yes { "…" } else { "" };
    [format!("{}{}", cut(from > first), text(from, column)), text(column, end), format!("{}{}", text(end, to).trim_end(), cut(to < chars.len()))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_found_in_any_case_with_its_column_in_characters() {
        let found: Vec<_> = places("int a;\n// é LED on\nled led\n", "led").collect();
        assert_eq!(found, [(1, 5, "// é LED on"), (2, 0, "led led")]);
    }

    #[test]
    fn letters_and_whole_words_can_have_to_fit() {
        let text = "led LED oled led_pin é.led, éled ledled";
        let found = |exact, words| Wanted { text: "led".into(), exact, words }.replace(text, "x");
        assert_eq!(found(false, false), ("x x ox x_pin é.x, éx xx".into(), 8));
        assert_eq!(found(true, false), ("x LED ox x_pin é.x, éx xx".into(), 7));
        assert_eq!(found(false, true), ("x x oled led_pin é.x, éled ledled".into(), 3));
        assert_eq!(found(true, true).1, 2);
        // The edge of a sign is no edge of a word.
        let sign = Wanted { text: "->".into(), words: true, exact: true };
        assert_eq!(sign.replace("a->b", ".").0, "a.b");
        assert_eq!(Wanted::default().replace("abc", "x"), ("abc".into(), 0));
    }

    #[test]
    fn a_replacement_may_contain_what_it_replaces() {
        let w = Wanted { text: "aa".into(), exact: true, words: false };
        assert_eq!(w.replace("aaaaa\r\n", "aaa"), ("aaaaaaa\r\n".into(), 2));
        assert_eq!(w.replace("aa é aa", ""), (" é ".into(), 2));
    }

    #[test]
    fn a_row_shows_the_place_without_the_margin_and_with_its_surroundings() {
        assert_eq!(excerpt("\t\tint led = 2;  ", 6, 3), ["int ", "led", " = 2;"]);
        assert_eq!(excerpt("  é led", 0, 1), ["", " ", " é led"]);
        let long = format!("{}led{}", "x".repeat(200), "é".repeat(500));
        let [before, at, after] = excerpt(&long, 200, 3);
        assert_eq!((before.chars().count(), at.as_str(), after.chars().count()), (61, "led", 121));
        assert!(before.starts_with('…') && after.ends_with('…'));
        assert_eq!(excerpt("ab", 9, 4), ["ab", "", ""]);
    }
}
