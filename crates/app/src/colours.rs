//! Colours, folding and typing rules for Verilog and SPICE. The words come from
//! `solder_core::syntax`, because no grammar for them is small enough to ship.

use gpui::{App, Context, HighlightStyle, SharedString, Task, Window};
use gpui_component::input::language_config::LanguageConfig;
use gpui_component::input::{
    AutoClosingPair, BracketPair, EditorState, FoldRange, HighlightStyleResolver, IndentationRules, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope, set_language_config,
};
use regex::Regex;
use solder_core::syntax::{Language, blocks, lex};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// Up to this size a file is read again with every key, which takes a few
/// milliseconds. Larger ones catch up when the typing pauses.
const AT_ONCE: usize = 256 << 10;
const PAUSE: Duration = Duration::from_millis(150);

/// Words with the names of their colours, in order.
type Paint = Vec<(Range<usize>, &'static str)>;

/// Tells the editor about brackets and new lines in these languages.
pub fn prepare(cx: &mut App) {
    for language in Language::ALL.into_iter().filter(|l| l.is_hardware()) {
        // An apostrophe is part of a number such as 8'hFF, so it never comes in pairs.
        let pairs = language.brackets().iter().copied().chain([("\"", "\"")]);
        let mut config = LanguageConfig::default()
            .brackets(language.brackets().iter().map(|(a, b)| BracketPair::new(*a, *b)))
            .auto_closing_pairs(pairs.map(|(a, b)| AutoClosingPair::new(a, b)));
        if let Some((more, less)) = language.indentation()
            && let (Ok(more), Ok(less)) = (Regex::new(more), Regex::new(less))
        {
            config = config.indentation_rules(IndentationRules::new(more, less));
        }
        set_language_config(language.name(), config, cx);
    }
}

pub fn factory() -> InputHighlighterFactory {
    Rc::new(|name| {
        let language = Language::by(name).filter(|l| l.is_hardware())?;
        Some(Box::new(Colours { language, paint: Rc::default(), folds: Rc::default(), later: None }))
    })
}

struct Colours {
    language: Language,
    paint: Rc<RefCell<Paint>>,
    folds: Rc<RefCell<Vec<FoldRange>>>,
    later: Option<Task<()>>,
}

fn read(language: Language, text: &str, folding: bool) -> (Paint, Vec<FoldRange>) {
    let tokens = lex::lex(language, text);
    let folds = if folding { blocks::folds(language, text, &tokens) } else { Vec::new() };
    let paint = tokens.iter().filter_map(|t| Some((t.range(), t.kind.paint()?))).collect();
    (paint, folds.into_iter().map(|(a, b)| FoldRange::new(a, b)).collect())
}

/// Moves what stands after an edit, and forgets what it touched.
fn shift(paint: &mut Paint, edit: &InputEdit) {
    let by = edit.new_end_byte as isize - edit.old_end_byte as isize;
    paint.retain_mut(|(range, _)| {
        if range.start >= edit.old_end_byte {
            *range = range.start.saturating_add_signed(by)..range.end.saturating_add_signed(by);
            return true;
        }
        range.end <= edit.start_byte
    });
}

/// The styles for a stretch of text, without gaps.
fn styles(paint: &Paint, range: &Range<usize>, resolver: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
    let first = paint.partition_point(|(r, _)| r.end <= range.start);
    let (mut out, mut at) = (Vec::new(), range.start);
    for (r, name) in paint[first..].iter().take_while(|(r, _)| r.start < range.end) {
        let (start, end) = (r.start.max(range.start), r.end.min(range.end));
        if start == end {
            continue;
        }
        if at < start {
            out.push((at..start, HighlightStyle::default()));
        }
        out.push((start..end, resolver.style(name).unwrap_or_default()));
        at = end;
    }
    if at < range.end {
        out.push((at..range.end, HighlightStyle::default()));
    }
    out
}

impl InputHighlighter for Colours {
    fn language(&self) -> SharedString {
        self.language.name().into()
    }

    fn update(&mut self, edit: Option<InputEdit>, text: &Rope, folding: bool, window: &mut Window, cx: &mut Context<EditorState>) {
        // Dropping the earlier task cancels it.
        self.later = None;
        if text.len() <= AT_ONCE {
            let (paint, folds) = read(self.language, &text.to_string(), folding);
            self.paint.replace(paint);
            self.folds.replace(folds);
            return;
        }
        if let Some(edit) = edit {
            shift(&mut self.paint.borrow_mut(), &edit);
        }
        let (language, text) = (self.language, text.clone());
        let (paint, folds) = (self.paint.clone(), self.folds.clone());
        self.later = Some(cx.spawn_in(window, async move |editor, cx| {
            if edit.is_some() {
                cx.background_executor().timer(PAUSE).await;
            }
            let new = cx.background_executor().spawn(async move { read(language, &text.to_string(), folding) }).await;
            paint.replace(new.0);
            folds.replace(new.1.clone());
            let _ = editor.update(cx, |e, cx| e.apply_highlighter_fold_candidates(new.1, cx));
        }));
    }

    fn styles(&self, range: &Range<usize>, resolver: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        styles(&self.paint.borrow(), range, resolver)
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.folds.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names a colour by the length of its name.
    struct Lengths;

    impl HighlightStyleResolver for Lengths {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            Some(HighlightStyle { fade_out: Some(name.len() as f32), ..Default::default() })
        }
    }

    #[test]
    fn runs_cover_any_stretch_without_gaps() {
        let text = "module é; // ü\n  wire a = 8'hFF;\nendmodule\n";
        let (paint, folds) = read(Language::Verilog, text, true);
        assert_eq!(folds, [FoldRange::new(0, 2)]);
        for from in 0..text.len() {
            for to in from..=text.len() {
                let runs = styles(&paint, &(from..to), &Lengths);
                let mut at = from;
                for (r, _) in &runs {
                    assert_eq!(r.start, at);
                    assert!(r.end > at);
                    at = r.end;
                }
                assert_eq!(at, to.max(from));
            }
        }
        let first = &styles(&paint, &(2..8), &Lengths);
        assert_eq!((first[0].0.clone(), first[0].1.fade_out), (2..6, Some("keyword".len() as f32)));
    }

    #[test]
    fn colours_move_with_the_text_until_it_is_read_again() {
        let mut paint = vec![(0..6, "keyword"), (7..10, "type"), (12..14, "number")];
        let at = gpui_component::input::Point::new(0, 0);
        shift(&mut paint, &InputEdit { start_byte: 8, old_end_byte: 9, new_end_byte: 13, start_position: at, old_end_position: at, new_end_position: at });
        assert_eq!(paint, [(0..6, "keyword"), (16..18, "number")]);
    }

    #[test]
    fn only_circuit_languages_get_these_colours() {
        let factory = factory();
        assert!(factory("spice").is_some() && factory("systemverilog").is_some());
        assert!(factory("cpp").is_none() && factory("nothing").is_none());
    }
}
