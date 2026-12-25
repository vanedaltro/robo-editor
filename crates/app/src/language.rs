//! Joins the project's language server with what Solder itself knows about pins
//! and Arduino functions, and keeps the server up to date with unsaved text.

use crate::assist::{Assist, describe_pin};
use crate::log::Tone;
use crate::workspace::{BottomTab, Workspace};
use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::{mpsc::unbounded, oneshot};
use futures::future::{Either, LocalBoxFuture, select};
use gpui::{App, Context, Task, WeakEntity, Window, actions};
use gpui_component::WindowExt as _;
use gpui_component::input::{
    CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Rope, RopeExt as _, highlight_characters,
};
use gpui_component::notification::Notification;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, CompletionTriggerKind,
    Documentation, Hover, HoverContents, LocationLink, MarkupContent, MarkupKind, Range, TextEdit,
};
use solder_core::diagnostics::Diagnostic;
use solder_core::lsp::{self, Client, Item, Pending, Position, Span};
use solder_core::project::Kind;
use solder_core::{api, source};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

actions!(solder, [Definition]);

/// After this the editor shows what Solder knows without the server.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq)]
pub enum Status {
    Starting,
    On { server: &'static str, real: bool },
    Off { why: String, fix: String },
}

pub struct Language {
    client: Rc<RefCell<Option<Client>>>,
    pub status: Status,
    /// What the server reports, by file.
    found: HashMap<PathBuf, Vec<Diagnostic>>,
    /// Reasons already shown, so that each appears once.
    told: HashSet<String>,
    events: Task<()>,
}

impl Language {
    pub fn new() -> Self {
        Self { client: Rc::default(), status: Status::Starting, found: HashMap::new(), told: HashSet::new(), events: Task::ready(()) }
    }

    pub fn stop(&mut self) {
        self.client.borrow_mut().take();
        self.found.clear();
        self.events = Task::ready(());
        self.status = Status::Starting;
    }

    pub fn with(&self, act: impl FnOnce(&Client)) {
        if let Some(c) = &*self.client.borrow() {
            act(c);
        }
    }
}

fn place(p: lsp_types::Position) -> Position {
    Position { line: p.line, column: p.character }
}

/// The editor counts characters too, although its type comes from the protocol.
fn range(s: &Span) -> Range {
    let at = |p: Position| lsp_types::Position::new(p.line, p.column);
    Range { start: at(s.start), end: at(s.end) }
}

fn markdown(value: String) -> MarkupContent {
    MarkupContent { kind: MarkupKind::Markdown, value }
}

/// Completion, hover and definitions for one file.
struct Smart {
    assist: Assist,
    client: Rc<RefCell<Option<Client>>>,
    path: PathBuf,
}

impl Smart {
    /// Asks the server about the text on screen, again while it is still reading
    /// the file. `None` stands for no answer in time.
    fn ask<T: Send + 'static>(
        &self,
        text: &str,
        cx: &App,
        question: impl Fn(&Client, Box<dyn FnOnce(Result<T>) + Send>) -> Pending + 'static,
    ) -> LocalBoxFuture<'static, Option<T>> {
        if let Some(c) = &*self.client.borrow() {
            c.sync(&self.path, text);
        }
        let (client, clock) = (self.client.clone(), cx.background_executor().clone());
        let timer = clock.timer(PATIENCE);
        let answer = async move {
            loop {
                let (tx, rx) = oneshot::channel();
                // Dropped with this future, which cancels the question.
                let _pending = question(client.borrow().as_ref().filter(|c| c.is_ready())?, Box::new(move |r| drop(tx.send(r))));
                if let Ok(answer) = rx.await.ok()? {
                    return Some(answer);
                }
                clock.timer(Duration::from_millis(100)).await;
            }
        };
        Box::pin(async move {
            match select(Box::pin(answer), timer).await {
                Either::Left((answer, _)) => answer,
                _ => None,
            }
        })
    }
}

/// Whether the text before `offset` is code where a completion makes sense.
fn worth_completing(text: &str, offset: usize) -> bool {
    let before = &text[..offset];
    let line = before.rsplit('\n').next().unwrap_or("");
    if line.trim_start().starts_with("#include") {
        return true;
    }
    let Some(last) = before.chars().next_back() else { return true };
    let start = offset - last.len_utf8();
    // Comments and strings are blank in the mask.
    if !last.is_whitespace() && source::mask(text).as_bytes()[start] == b' ' {
        return false;
    }
    let word = line.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
    match last {
        '>' => line.ends_with("->"),
        ':' => line.ends_with("::"),
        '<' | '"' | '/' => false,
        _ => !word.starts_with(|c: char| c.is_ascii_digit()),
    }
}

/// The server's items with Solder's notes, then the Arduino functions it does not list.
fn merge(server: Vec<lsp::Completion>, basic: Vec<CompletionItem>, receiver: &str, note: impl Fn(&str) -> Option<String>) -> Vec<CompletionItem> {
    if server.is_empty() {
        return basic;
    }
    let mut names = HashSet::new();
    let mut items: Vec<CompletionItem> = server.into_iter().map(|c| {
        let name = c.insert.trim_end_matches(['(', ')']);
        let doc = [note(&format!("{receiver}{name}")).unwrap_or_default(), c.doc].into_iter().filter(|d| !d.is_empty()).collect::<Vec<_>>();
        names.insert(name.to_string());
        CompletionItem {
            label: c.label,
            kind: Some(match c.kind {
                Item::Function => CompletionItemKind::FUNCTION,
                Item::Variable => CompletionItemKind::VARIABLE,
                Item::Type => CompletionItemKind::CLASS,
                Item::Constant => CompletionItemKind::CONSTANT,
                Item::Keyword => CompletionItemKind::KEYWORD,
                Item::File => CompletionItemKind::FILE,
                Item::Other => CompletionItemKind::TEXT,
            }),
            detail: (!c.detail.is_empty()).then_some(c.detail),
            documentation: (!doc.is_empty()).then(|| Documentation::MarkupContent(markdown(doc.join("\n\n")))),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit { range: range(&c.span), new_text: c.insert })),
            ..Default::default()
        }
    }).collect();
    if receiver.is_empty() {
        items.extend(basic.into_iter().filter(|b| b.kind == Some(CompletionItemKind::FUNCTION) && !names.contains(&b.label)));
    }
    items
}

impl CompletionProvider for Smart {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let source = text.to_string();
        if trigger.trigger_kind != CompletionTriggerKind::INVOKED && !worth_completing(&source, offset) {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        }
        let basic = self.assist.completions(text, offset, trigger, window, cx);
        let at = place(text.offset_to_position(offset));
        let path = self.path.clone();
        let answer = self.ask(&source, cx, move |c, reply| c.completion(&path, at, reply));
        // `Serial.` in `Serial.beg`, to find the notes on Serial.begin.
        let word = source[..offset].rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).next().unwrap_or("");
        let receiver = word.rfind('.').map_or("", |i| &word[..=i]).to_string();
        let (facts, rust) = (self.assist.0.clone(), self.path.extension().is_some_and(|e| e == "rs"));
        cx.spawn(async move |_| {
            let server = answer.await.unwrap_or_default();
            let basic = match basic.await? {
                // Arduino functions do not exist in Rust.
                _ if rust && !server.is_empty() => Vec::new(),
                CompletionResponse::Array(items) => items,
                CompletionResponse::List(list) => list.items,
            };
            let facts = facts.borrow();
            let note = |name: &str| {
                let used = || facts.report.uses.iter().find(|u| u.name.as_deref() == Some(name));
                match api::lookup(name) {
                    Some(a) if !rust => Some(a.doc.to_string()),
                    _ => used().map(|u| describe_pin(&facts, u.gpio)),
                }
            };
            Ok(CompletionResponse::Array(merge(server, basic, &receiver, note)))
        })
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
        self.assist.is_completion_trigger(offset, new_text, cx) || matches!(new_text, ":" | ">" | "<" | "\"" | "/")
    }
}

impl HoverProvider for Smart {
    fn hover(&self, text: &Rope, offset: usize, window: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let basic = self.assist.hover(text, offset, window, cx);
        let at = place(text.offset_to_position(offset));
        let path = self.path.clone();
        let answer = self.ask(&text.to_string(), cx, move |c, reply| c.hover(&path, at, reply));
        cx.spawn(async move |_| {
            let (basic, server) = (basic.await?, answer.await.flatten());
            let Some(server) = server else { return Ok(basic) };
            let own = match &basic {
                Some(Hover { contents: HoverContents::Markup(m), .. }) => m.value.as_str(),
                _ => "",
            };
            // Solder's note on an Arduino function already has the signature.
            if own.starts_with("```") {
                return Ok(basic);
            }
            let value = if own.is_empty() { server.text } else { format!("{own}\n\n---\n\n{}", server.text) };
            let range = server.span.as_ref().map(range).or(basic.as_ref().and_then(|b| b.range));
            Ok(Some(Hover { contents: HoverContents::Markup(markdown(value)), range }))
        })
    }
}

impl DefinitionProvider for Smart {
    fn definitions(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Vec<LocationLink>>> {
        let at = place(text.offset_to_position(offset));
        let path = self.path.clone();
        let answer = self.ask(&text.to_string(), cx, move |c, reply| c.definition(&path, at, reply));
        cx.spawn(async move |_| {
            let found = answer.await.unwrap_or_default().into_iter().filter_map(|t| {
                let range = range(&t.span);
                Some(LocationLink {
                    origin_selection_range: None,
                    target_uri: lsp::uri(&t.path).parse().ok()?,
                    target_range: range,
                    target_selection_range: range,
                })
            });
            Ok(found.collect())
        })
    }
}

impl Workspace {
    /// Starts the server for the open project, in place of any earlier one.
    pub fn start_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.language.stop();
        if crate::DEMO {
            let why = "Completion knows Arduino functions, your pins and words in the open file.".into();
            self.language.status = Status::Off { why, fix: "The desktop app also checks the code with clangd as you type.".into() };
            return;
        }
        let Some(project) = self.project.clone() else { return };
        let (tx, mut rx) = unbounded();
        let client = Client::start_for_builds_with(self.rest.kept.clone(), project, move |e| drop(tx.unbounded_send(e)));
        *self.language.client.borrow_mut() = Some(client);
        for ix in 0..self.tabs.len() {
            self.sync_language(ix, cx);
        }
        self.language.events = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this.update_in(cx, |this, window, cx| this.on_language(event, window, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn on_language(&mut self, event: lsp::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            lsp::Event::Ready { server, real } => {
                // Another server, or other flags, may see the code differently.
                self.language.found.clear();
                self.language.status = Status::On { server, real };
            }
            lsp::Event::Off { why, fix } => {
                self.language.found.clear();
                if self.language.told.insert(why.clone()) {
                    window.push_notification(Notification::warning(format!("{why} {fix}")), cx);
                }
                self.language.status = Status::Off { why, fix };
            }
            lsp::Event::Note(text) => self.session.output.push(text, Tone::Hint),
            lsp::Event::Diagnostics(path, found) => {
                if found.is_empty() {
                    self.language.found.remove(&path);
                } else {
                    self.language.found.insert(path, found);
                }
            }
        }
        self.show_diagnostics(cx);
        cx.notify();
    }

    /// Sends the server what a tab says now.
    pub fn sync_language(&self, ix: usize, cx: &App) {
        let Some(tab) = self.tabs.get(ix).filter(|t| t.schematic.is_none()) else { return };
        self.language.with(|c| c.sync(&tab.path, &tab.editor.read(cx).value()));
    }

    /// The server's findings, except on lines where the last build already reported something.
    pub fn live_problems(&self) -> impl Iterator<Item = &Diagnostic> {
        self.language.found.values().flatten()
            .filter(|d| !self.compiler.iter().any(|c| c.path == d.path && c.line == d.line))
    }

    /// Gives an editor completion, hover and Ctrl-click.
    pub fn connect_language(this: WeakEntity<Self>, assist: Assist, language: &Language, path: &Path, editor: &mut EditorState) {
        let smart = Rc::new(Smart { assist, client: language.client.clone(), path: path.into() });
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(smart.clone());
        lsp.hover_provider = Some(smart.clone());
        lsp.definition_provider = Some(smart);
        lsp.completion_menu.max_width = gpui::px(460.);
        // The query starts at the `.` of `Serial.beg`; the labels do not.
        lsp.set_completion_highlighter(Rc::new(|query, item| {
            highlight_characters(query.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or(""), item)
        }));
        let own = path.to_path_buf();
        lsp.show_document = Some(Rc::new(move |params, window, cx| {
            let Some(path) = lsp::path_of(params.uri.as_str()).filter(|p| *p != own) else { return false };
            let at = params.selection.map(|s| (s.start.line, s.start.character));
            let this = this.clone();
            // The editor is busy with this click, and opening a file touches editors.
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.open_file(&path, at, window, cx));
            });
            true
        }));
    }

    pub fn go_to_definition(&mut self, _: &Definition, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().filter(|t| !self.show_circuit && t.schematic.is_none()) else { return };
        match &self.language.status {
            Status::Off { why, fix } => {
                let text = format!("{why} {fix}");
                return self.notify_error(text, window, cx);
            }
            Status::Starting => return self.notify_error("The language server is still starting. Try again in a moment.", window, cx),
            Status::On { .. } => {}
        }
        let (path, at) = (tab.path.clone(), place(tab.editor.read(cx).cursor_position()));
        let (tx, rx) = oneshot::channel();
        let mut pending = None;
        self.language.with(|c| {
            c.sync(&path, &tab.editor.read(cx).value());
            pending = Some(c.definition(&path, at, move |r| drop(tx.send(r))));
        });
        cx.spawn_in(window, async move |this, cx| {
            let _pending = pending;
            let answer = rx.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(Ok(found)) => match found.first() {
                    Some(t) => this.open_file(&t.path, Some((t.span.start.line, t.span.start.column)), window, cx),
                    None => window.push_notification(Notification::info("No definition found here. Put the cursor on a name and press F12."), cx),
                },
                _ => this.notify_error("The language server did not answer. Try again in a moment.", window, cx),
            });
        })
        .detach();
    }

    /// A few words for the status bar.
    pub fn language_label(&self) -> &'static str {
        match self.language.status {
            Status::Starting => "Completion starting",
            Status::On { server: "clangd", real: false } => "clangd with simulator headers",
            Status::On { server, .. } => server,
            Status::Off { .. } => "Basic completion",
        }
    }

    pub fn explain_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.project.as_ref().map(|p| p.kind);
        let text = match &self.language.status {
            Status::Starting => "The language server is starting. Until then, completion knows Arduino functions and words in the open file.".into(),
            Status::On { server, real: false } if kind == Some(Kind::PlatformIo) => format!(
                "{server} checks your code against Solder's simulator headers. Build the project once and it uses your real libraries."),
            Status::On { server, real: false } => format!(
                "{server} checks your code against Solder's simulator headers, so it does not know other libraries. A build does."),
            Status::On { server, .. } => format!("{server} checks your code with the same settings as a build."),
            Status::Off { why, fix } => format!("{why} {fix}"),
        };
        window.push_notification(Notification::info(text), cx);
        if self.bottom != BottomTab::Problems && matches!(self.language.status, Status::On { .. }) {
            self.bottom = BottomTab::Problems;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_opens_in_code_and_includes_only() {
        for yes in ["Serial.", "p->", "std::", "#include <Ar", "#include \"mo", "di", "  "] {
            assert!(worth_completing(yes, yes.len()), "{yes}");
        }
        for no in ["// speed", "print(\"spe", "a >", "x ? y :", "speed = 12", "a <", "a /"] {
            assert!(!worth_completing(no, no.len()), "{no}");
        }
    }

    #[test]
    fn server_items_carry_solders_notes_and_arduino_functions_stay() {
        let span = Position { line: 0, column: 7 }..Position { line: 0, column: 9 };
        let item = |insert: &str| lsp::Completion {
            label: insert.into(), detail: "void".into(), doc: "From the header.".into(), kind: Item::Function, insert: insert.into(), span: span.clone(),
        };
        let doc = |i: &CompletionItem| match &i.documentation {
            Some(Documentation::MarkupContent(m)) => m.value.clone(),
            _ => String::new(),
        };
        let note = |name: &str| api::lookup(name).map(|a| a.doc.to_string());
        let items = merge(vec![item("begin(")], Vec::new(), "Serial.", note);
        assert!(doc(&items[0]).starts_with("Opens the serial port.") && doc(&items[0]).ends_with("From the header."));

        let basic = |label: &str, kind| CompletionItem { label: label.into(), kind: Some(kind), ..Default::default() };
        let basics = || vec![
            basic("begin", CompletionItemKind::FUNCTION), basic("Serial.begin", CompletionItemKind::FUNCTION), basic("word", CompletionItemKind::VARIABLE),
        ];
        let labels = |items: Vec<CompletionItem>| items.into_iter().map(|i| i.label).collect::<Vec<_>>();
        assert_eq!(labels(merge(vec![item("begin(")], basics(), "", note)), ["begin(", "Serial.begin"]);
        assert_eq!(labels(merge(Vec::new(), basics(), "", note)), ["begin", "Serial.begin", "word"]);
    }
}
