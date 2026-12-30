//! Changes to code that depend on its language.

use super::Language;
use std::ops::Range;

/// Makes comments of the lines that the selections touch, or code again if all of them
/// are comments. Returns the bytes to replace, the new text, and where the selections
/// are then. `None` where the language has no such comments, or there is nothing to change.
pub fn toggle_comment(language: Language, text: &str, chosen: &[Range<usize>]) -> Option<(Range<usize>, String, Vec<Range<usize>>)> {
    let mark = language.comment()?;
    let mut lines: Vec<Range<usize>> = Vec::new();
    for c in chosen {
        // A selection that ends before the first letter of a line does not mean that line.
        let last = if c.end > c.start && text[..c.end].ends_with('\n') { c.end - 1 } else { c.end };
        let mut start = text[..c.start].rfind('\n').map_or(0, |i| i + 1);
        while start <= last {
            let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
            if !text[start..end].trim().is_empty() {
                lines.push(start..end);
            }
            start = end + 1;
        }
    }
    lines.sort_by_key(|l| l.start);
    lines.dedup();
    let inward = |l: &Range<usize>| text[l.clone()].len() - text[l.clone()].trim_start().len();
    let least = lines.iter().map(inward).min()?;
    let off = lines.iter().all(|l| text[l.clone()].trim_start().starts_with(mark));
    // In SPICE only a star in the first column is sure to be understood.
    let at = if language == Language::Spice { 0 } else { least };
    // What goes away in each line. The mark comes where nothing does.
    let gone: Vec<Range<usize>> = lines.iter().map(|l| {
        let from = l.start + if off { inward(l) } else { at };
        let after = from + mark.len();
        if off { from..after + text[after..l.end].starts_with(' ') as usize } else { from..from }
    }).collect();
    let put = if off { String::new() } else { format!("{mark} ") };
    let whole = lines[0].start..lines[lines.len() - 1].end;
    let (mut new, mut done) = (String::new(), whole.start);
    for g in &gone {
        new += &text[done..g.start];
        new += &put;
        done = g.end;
    }
    new += &text[done..whole.end];
    let moved = |p: usize| {
        let before = gone.iter().filter(|g| g.start <= p);
        p + before.clone().count() * put.len() - before.map(|g| g.end.min(p) - g.start).sum::<usize>()
    };
    // A selection that starts with a line keeps its start, mark included.
    let start = |c: &Range<usize>| if c.start < c.end && gone.iter().any(|g| g.start == c.start) { moved(c.start) - put.len() } else { moved(c.start) };
    Some((whole, new, chosen.iter().map(|c| start(c)..moved(c.end)).collect()))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word that `at` is in or beside.
fn word(text: &str, at: usize) -> Option<Range<usize>> {
    let start = at - text[..at].chars().rev().take_while(|c| is_word(*c)).map(char::len_utf8).sum::<usize>();
    let end = at + text[at..].chars().take_while(|c| is_word(*c)).map(char::len_utf8).sum::<usize>();
    (start < end).then_some(start..end)
}

/// Where the text of the first selection is found. Only whole words count if it is one.
fn occurrences<'a>(text: &'a str, first: &Range<usize>) -> impl Iterator<Item = Range<usize>> + 'a {
    let needle = &text[first.clone()];
    let alone = move |r: &Range<usize>| !text[..r.start].ends_with(is_word) && !text[r.end..].starts_with(is_word);
    let whole = needle.chars().all(is_word) && alone(first);
    text.match_indices(needle).map(|(i, n)| i..i + n.len()).filter(move |r| !whole || alone(r))
}

/// Selects the word at each caret, and once something is selected, also the next place
/// with the same text. The first selection stays first. `None` if there is no more.
pub fn select_next(text: &str, chosen: &[Range<usize>]) -> Option<Vec<Range<usize>>> {
    if chosen.iter().any(|c| c.is_empty()) {
        let words: Vec<_> = chosen.iter().map(|c| if c.is_empty() { word(text, c.start).unwrap_or(c.clone()) } else { c.clone() }).collect();
        return (words != chosen).then_some(words);
    }
    let first = chosen.first()?;
    let free = |r: &Range<usize>| chosen.iter().all(|c| r.end <= c.start || c.end <= r.start);
    let (before, after): (Vec<_>, Vec<_>) = occurrences(text, first).filter(free).partition(|r| r.start < first.start);
    let next = after.into_iter().chain(before).next()?;
    Some(chosen.iter().cloned().chain([next]).collect())
}

/// Selects every place with the text of the first selection, or with the word at the caret.
pub fn select_all(text: &str, chosen: &[Range<usize>]) -> Option<Vec<Range<usize>>> {
    let first = chosen.first()?;
    let first = if first.is_empty() { word(text, first.start)? } else { first.clone() };
    let others = occurrences(text, &first).filter(|r| r.end <= first.start || first.end <= r.start);
    Some(std::iter::once(first.clone()).chain(others).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toggled(language: Language, text: &str, chosen: Range<usize>) -> String {
        let (range, new, _) = toggle_comment(language, text, &[chosen]).unwrap();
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
        assert_eq!(toggle_comment(Language::Json, "{}", &[0..0]), None);
        assert_eq!(toggle_comment(Language::Cpp, "\n\n", &[1..1]), None);
    }

    #[test]
    fn every_cursor_comments_its_line_and_keeps_its_place() {
        let text = "a;\n  bé;\nc;\nd;\n";
        let (range, new, after) = toggle_comment(Language::Cpp, text, &[15..15, 1..1, 2..2]).unwrap();
        assert_eq!((range, new.as_str()), (0..15, "// a;\n  bé;\nc;\n// d;"));
        assert_eq!(after, [21..21, 4..4, 5..5]);
        let with = format!("{new}\n");
        let (range, new, after) = toggle_comment(Language::Cpp, &with, &after).unwrap();
        assert_eq!((range, new.as_str(), after), (0..21, "a;\n  bé;\nc;\nd;", vec![15..15, 1..1, 2..2]));
        // The same keys undo it, as the selection still covers its lines.
        let (_, new, after) = toggle_comment(Language::Cpp, text, &[0..8]).unwrap();
        assert_eq!((new.as_str(), &after[..]), ("// a;\n//   bé;", &[0..14][..]));
    }

    #[test]
    fn the_next_place_with_the_same_word_joins_the_selection() {
        let text = "led = 1; LED = led; oled = 2; é led();";
        let once = select_next(text, &[17..17]).unwrap();
        assert_eq!(once, [15..18]);
        let twice = select_next(text, &once).unwrap();
        assert_eq!(&text[twice[1].clone()], "led");
        assert!(twice[1].start > 30, "not the end of oled");
        // It goes on from the start of the file, and ends with the last place.
        let all = select_next(text, &twice).unwrap();
        assert_eq!(all[2], 0..3);
        assert_eq!(select_next(text, &all), None);
        // Letters within a word are found within words.
        assert_eq!(select_next(text, &[21..23]).map(|s| s[1].clone()), Some(33..35));
        assert_eq!(select_all(text, &[16..16]).unwrap(), [15..18, 0..3, 33..36]);
        assert_eq!((select_next(text, &[4..4]), select_all(text, &[5..5])), (None, None));
        assert_eq!(select_next("aaaa", &[0..2]).unwrap(), [0..2, 2..4]);
    }
}
