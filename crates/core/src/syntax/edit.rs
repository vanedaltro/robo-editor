//! Changes to code that depend on its language.

use super::Language;
use std::ops::Range;

/// Makes comments of the lines that `chosen` touches, or code again if all of them
/// are comments. Returns the bytes to replace and the new text. `None` where the
/// language has no such comments, or there is nothing to change.
pub fn toggle_comment(language: Language, text: &str, chosen: Range<usize>) -> Option<(Range<usize>, String)> {
    let mark = language.comment()?;
    let start = text[..chosen.start].rfind('\n').map_or(0, |i| i + 1);
    // A selection that ends before the first letter of a line does not mean that line.
    let last = if chosen.end > chosen.start && text[..chosen.end].ends_with('\n') { chosen.end - 1 } else { chosen.end };
    let end = text[last..].find('\n').map_or(text.len(), |i| last + i);
    let lines: Vec<&str> = text[start..end].split('\n').collect();
    let inward = |l: &str| l.len() - l.trim_start().len();
    let full = || lines.iter().filter(|l| !l.trim().is_empty());
    let least = full().map(|l| inward(l)).min()?;
    let off = full().all(|l| l.trim_start().starts_with(mark));
    // In SPICE only a star in the first column is sure to be understood.
    let at = if language == Language::Spice { 0 } else { least };
    let new: Vec<String> = lines.iter().map(|l| match l {
        _ if l.trim().is_empty() => l.to_string(),
        _ if off => {
            let rest = &l.trim_start()[mark.len()..];
            format!("{}{}", &l[..inward(l)], rest.strip_prefix(' ').unwrap_or(rest))
        }
        _ => format!("{}{mark} {}", &l[..at], &l[at..]),
    }).collect();
    Some((start..end, new.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toggled(language: Language, text: &str, chosen: Range<usize>) -> String {
        let (range, new) = toggle_comment(language, text, chosen).unwrap();
        format!("{}{new}{}", &text[..range.start], &text[range.end..])
    }

    #[test]
    fn comments_come_and_go_by_whole_lines() {
        let text = "a;\n  é;\n\n    c;\nd;\n";
        let with = toggled(Language::Verilog, text, 4..15);
        assert_eq!(with, "a;\n  // é;\n\n  //   c;\nd;\n");
        assert_eq!(toggled(Language::Verilog, &with, 4..22), text);
        // The caret alone means its line, and the start of the next line is not chosen.
        assert_eq!(toggled(Language::Cpp, "a\nb\n", 0..0), "// a\nb\n");
        assert_eq!(toggled(Language::Cpp, "a\nb\n", 0..2), "// a\nb\n");
        assert_eq!(toggled(Language::Cpp, "// a\nb\n", 0..7), "// // a\n// b\n");
        assert_eq!(toggled(Language::Spice, "  R1 a b 1", 4..4), "*   R1 a b 1");
        assert_eq!(toggled(Language::Spice, "*R1 a b 1", 4..4), "R1 a b 1");
        assert_eq!(toggle_comment(Language::Json, "{}", 0..0), None);
        assert_eq!(toggle_comment(Language::Cpp, "\n\n", 1..1), None);
    }
}
