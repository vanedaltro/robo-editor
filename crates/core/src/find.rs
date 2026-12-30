//! Finding text in all files of a project, for the desktop and the terminal.

use crate::project::{Node, Project};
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
    let needle = needle.to_ascii_lowercase();
    text.lines().enumerate().filter_map(move |(line, l)| {
        // ASCII only, so that byte positions stay those of the line.
        let at = l.to_ascii_lowercase().find(&needle)?;
        Some((line as u32, l[..at].chars().count() as u32, l))
    })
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
