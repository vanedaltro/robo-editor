//! Completion and hover for Arduino calls and pins.

use anyhow::Result;
use gpui::{App, Task, Window};
use gpui_component::input::{CompletionProvider, HoverProvider, Rope, RopeExt as _};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Documentation, Hover, HoverContents, MarkupContent, MarkupKind, Range, TextEdit,
};
use solder_core::board::Board;
use solder_core::{api, pins};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// What the assistant knows about the project. The workspace keeps it current.
pub struct Facts {
    pub board: &'static Board,
    pub report: pins::Report,
}

#[derive(Clone)]
pub struct Assist(pub Rc<RefCell<Facts>>);

/// Letters, digits, `_`, and `.` so that `Serial.begin` is one word.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.'
}

/// The byte range of the word around `offset`.
fn word_at(text: &str, offset: usize) -> std::ops::Range<usize> {
    let offset = (0..=offset.min(text.len())).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    let start = text[..offset].char_indices().rev().take_while(|(_, c)| is_word(*c)).last().map_or(offset, |(i, _)| i);
    let end = text[offset..].find(|c| !is_word(c)).map_or(text.len(), |i| offset + i);
    start..end
}

impl CompletionProvider for Assist {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let source = text.to_string();
        let start = word_at(&source, offset).start;
        let prefix = &source[start..offset.min(source.len()).max(start)];
        let mut items = Vec::new();
        if prefix.len() >= 2 && !prefix.starts_with(|c: char| c.is_ascii_digit()) {
            let range = Range {
                start: text.offset_to_position(start),
                end: text.offset_to_position(offset),
            };
            let lower = prefix.to_lowercase();
            let item = |label: &str, insert: String, kind, detail: Option<String>, doc: Option<&str>| CompletionItem {
                label: label.to_string(),
                kind: Some(kind),
                detail,
                documentation: doc.map(|d| {
                    Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value: d.into() })
                }),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text: insert })),
                ..Default::default()
            };
            let board = self.0.borrow().board;
            for a in api::items(board).filter(|a| a.name.to_lowercase().starts_with(&lower)) {
                items.push(item(a.name, a.insert(), CompletionItemKind::FUNCTION, Some(a.declared(board).into()), Some(&a.about(board))));
            }
            let words: BTreeSet<&str> = source
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|w| w.len() > 2 && *w != prefix && w.to_lowercase().starts_with(&lower))
                .filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()) && api::lookup(w, board).is_none())
                .collect();
            for w in words.into_iter().take(20) {
                items.push(item(w, w.to_string(), CompletionItemKind::VARIABLE, None, None));
            }
        }
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().count() == 1 && new_text.chars().all(is_word)
    }
}

/// A Markdown summary of one pin.
pub fn describe_pin(facts: &Facts, gpio: u8) -> String {
    let board = facts.board;
    let mut out = format!("**{}** on {}\n\n{}", board.pin(gpio), board.name, board.capabilities(gpio).join(", "));
    if let Some(why) = board.strapping(gpio) {
        out.push_str(&format!("\n\nStrapping pin: {why}."));
    }
    for i in facts.report.issues.iter().filter(|i| i.gpio == gpio) {
        out.push_str(&format!("\n\n{}", i.message));
    }
    out
}

impl HoverProvider for Assist {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, _: &mut App) -> Task<Result<Option<Hover>>> {
        let source = text.to_string();
        let range = word_at(&source, offset);
        let word = source[range.clone()].trim_end_matches('.');
        let facts = self.0.borrow();
        let short = word.rsplit('.').next().unwrap_or(word);
        let doc = api::lookup(word, facts.board)
            .map(|a| format!("```cpp\n{}\n```\n\n{}", a.declared(facts.board), a.about(facts.board)))
            .or_else(|| {
                let used = facts.report.uses.iter().find(|u| u.name.as_deref() == Some(word));
                let direct = || short.strip_prefix("GPIO_NUM_").or(short.strip_prefix("GPIO"))?.parse().ok();
                let gpio = used.map(|u| u.gpio).or_else(direct)?;
                facts.board.has_pin(gpio).then(|| describe_pin(&facts, gpio))
            });
        Task::ready(Ok(doc.map(|value| Hover {
            contents: HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value }),
            range: Some(Range {
                start: text.offset_to_position(range.start),
                end: text.offset_to_position(range.end),
            }),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn words_include_dots_and_survive_odd_offsets() {
        let s = "é Serial.begin(1)";
        assert_eq!(&s[word_at(s, 6)], "Serial.begin");
        assert_eq!(word_at(s, 1), 0..2);
        assert_eq!(word_at(s, 999), s.len()..s.len());
    }
}
