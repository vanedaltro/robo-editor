//! Joins the project's language servers with what Solder itself knows about pins,
//! Arduino functions and circuit files, and keeps them up to date with unsaved text.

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
use solder_core::call::{self, Call, Help as Parameters};
use solder_core::debug;
use solder_core::diagnostics::Diagnostic;
use solder_core::index::Index;
use solder_core::lsp::{self, Clients, Item, Pending, Position, Server, Span, Target};
use solder_core::project::{Kind, Project};
use solder_core::syntax::{self, edit};
use solder_core::{api, disk, find, source};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

actions!(solder, [Definition, Comment, SelectNext, SelectEvery]);

/// After this the editor shows what Solder knows without the server.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq)]
pub enum Status {
    Starting,
    On { server: &'static str, real: bool },
    Off { why: String, fix: String },
}

pub struct Language {
    clients: Rc<RefCell<Option<Clients>>>,
    pub status: Status,
    /// The same for Verilog, whose server starts with the first such file.
    pub verilog: Status,
    /// What Solder itself knows about Verilog and SPICE files, and what is wrong in them.
    pub index: Arc<Mutex<Index>>,
    pub own: Vec<Diagnostic>,
    /// What the servers report, by file.
    found: HashMap<PathBuf, Vec<Diagnostic>>,
    /// Reasons already shown, so that each appears once.
    told: HashSet<String>,
    events: Task<()>,
}

impl Language {
    pub fn new() -> Self {
        Self {
            clients: Rc::default(),
            status: Status::Starting,
            verilog: Status::Starting,
            index: Arc::default(),
            own: Vec::new(),
            found: HashMap::new(),
            told: HashSet::new(),
            events: Task::ready(()),
        }
    }

    pub fn stop(&mut self) {
        self.clients.borrow_mut().take();
        self.found.clear();
        self.own.clear();
        self.index = Arc::default();
        self.verilog = Status::Starting;
        self.events = Task::ready(());
        self.status = Status::Starting;
    }

    pub fn with(&self, act: impl FnOnce(&Clients)) {
        if let Some(c) = &*self.clients.borrow() {
            act(c);
        }
    }

    /// Forgets what one server said, as another, or other flags, may see the code differently.
    fn forget(&mut self, server: Server) {
        self.found.retain(|path, _| !server.reads(path));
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
#[derive(Clone)]
pub struct Smart {
    assist: Assist,
    clients: Rc<RefCell<Option<Clients>>>,
    /// Only for Verilog and SPICE, which have nothing to do with Arduino.
    index: Option<Arc<Mutex<Index>>>,
    path: PathBuf,
    /// Knows the values while a program is being debugged.
    workspace: Option<WeakEntity<Workspace>>,
}

impl Smart {
    /// Asks the server about the text on screen, again while it is still reading
    /// the file. `None` stands for no answer in time.
    fn ask<T: Send + 'static>(
        &self,
        text: &str,
        cx: &App,
        question: impl Fn(&Clients, Box<dyn FnOnce(Result<T>) + Send>) -> Pending + 'static,
    ) -> LocalBoxFuture<'static, Option<T>> {
        if let Some(c) = &*self.clients.borrow() {
            c.sync(&self.path, text);
        }
        let (clients, clock, path) = (self.clients.clone(), cx.background_executor().clone(), self.path.clone());
        let timer = clock.timer(PATIENCE);
        let answer = async move {
            loop {
                let (tx, rx) = oneshot::channel();
                // Dropped with this future, which cancels the question.
                let _pending = question(clients.borrow().as_ref().filter(|c| c.is_ready(&path))?, Box::new(move |r| drop(tx.send(r))));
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

    /// Asks Solder's own index, away from the window, because files can be long.
    fn look<T: Send + 'static>(&self, index: &Arc<Mutex<Index>>, text: String, cx: &App, question: impl FnOnce(&Index, &Path) -> T + Send + 'static) -> Task<T> {
        let (index, path) = (index.clone(), self.path.clone());
        cx.background_executor().spawn(async move {
            let mut index = index.lock().unwrap_or_else(|e| e.into_inner());
            index.update(&path, &text);
            question(&index, &path)
        })
    }

    /// Where the name at `at` comes from. The server knows more, if there is one.
    fn find(&self, text: &str, at: Position, cx: &App) -> Task<Vec<Target>> {
        let path = self.path.clone();
        let answer = self.ask(text, cx, move |c, reply| c.definition(&path, at, reply));
        let own = self.index.as_ref().map(|i| self.look(i, text.into(), cx, move |i, path| i.definition(path, at)));
        cx.spawn(async move |_| {
            let found = answer.await.unwrap_or_default();
            match own {
                Some(own) if found.is_empty() => own.await,
                _ => found,
            }
        })
    }
}

impl Smart {
    /// The parameters of a call: from Solder's notes on Arduino, from the server, or
    /// from the functions that this file and then the project declare.
    pub fn parameters(&self, text: &str, at: usize, call: &Call, project: Option<&Project>, cx: &App) -> Task<Option<Parameters>> {
        let language = syntax::Language::by_name(&self.path);
        if language == syntax::Language::Cpp
            && let Some(help) = call::arduino(&call.name, self.assist.0.borrow().board)
        {
            return Task::ready(Some(help));
        }
        let (path, name, text, project) = (self.path.clone(), call.name.clone(), text.to_string(), project.cloned());
        let (line, column) = source::LineIndex::new(&text).position(at);
        let answer = self.ask(&text, cx, move |c, reply| c.signature(&path, Position { line, column }, reply));
        let path = self.path.clone();
        cx.spawn(async move |cx| {
            if let Some(help) = answer.await.flatten() {
                return Some(help);
            }
            cx.background_executor().spawn(async move {
                call::declared(language, &text, &name).or_else(|| {
                    let others = find::files(&project?).into_iter().filter(|p| *p != path && syntax::Language::by_name(p) == language);
                    others.filter_map(|p| disk::read_to_string(&p).ok()).find_map(|t| call::declared(language, &t, &name))
                })
            }).await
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

fn shown(c: lsp::Completion) -> CompletionItem {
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
        documentation: (!c.doc.is_empty()).then(|| Documentation::MarkupContent(markdown(c.doc))),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit { range: range(&c.span), new_text: c.insert })),
        ..Default::default()
    }
}

/// Whether the word before the caret is one of the offers already. Enter should
/// then start a new line, as after `begin`, and not choose from a list.
fn is_whole(before: &str, offers: &[lsp::Completion]) -> bool {
    offers.iter().any(|c| {
        let length = c.span.end.column.saturating_sub(c.span.start.column) as usize;
        length == c.insert.chars().count() && before.ends_with(&c.insert)
    })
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
        shown(lsp::Completion { doc: doc.join("\n\n"), ..c })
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
        if let Some(index) = &self.index {
            let (path, at) = (self.path.clone(), place(text.offset_to_position(offset)));
            // The index knows where words can stand, so it also decides when the list opens.
            let own = self.look(index, source.clone(), cx, move |i, path| i.completion(path, at));
            let answer = self.ask(&source, cx, move |c, reply| c.completion(&path, at, reply));
            let typing = trigger.trigger_kind != CompletionTriggerKind::INVOKED;
            return cx.spawn(async move |_| {
                let mut own = own.await;
                if typing && is_whole(&source[..offset], &own) {
                    own.clear();
                }
                let server = if own.is_empty() { Vec::new() } else { answer.await.unwrap_or_default() };
                Ok(CompletionResponse::Array(lsp::join(server, own).into_iter().map(shown).collect()))
            });
        }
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
                match api::lookup(name, facts.board) {
                    Some(a) if !rust => Some(a.about(facts.board)),
                    _ => used().map(|u| describe_pin(&facts, u.gpio)),
                }
            };
            Ok(CompletionResponse::Array(merge(server, basic, &receiver, note)))
        })
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
        if self.index.is_some() {
            return new_text.chars().count() == 1 && new_text.chars().all(|c| c.is_alphanumeric() || "_$`.:".contains(c));
        }
        self.assist.is_completion_trigger(offset, new_text, cx) || matches!(new_text, ":" | ">" | "<" | "\"" | "/")
    }
}

impl HoverProvider for Smart {
    /// The value of a variable while the program stands still, and what it is.
    fn hover(&self, text: &Rope, offset: usize, window: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let usual = self.meaning(text, offset, window, cx);
        let source = solder_core::project::is_source(&self.path);
        let (Some(workspace), Some(what)) = (self.workspace.clone().filter(|_| source), debug::expression_at(&text.to_string(), offset)) else { return usual };
        cx.spawn(async move |cx| {
            // Later, because the editor may be asked while the workspace is busy with it.
            let asked = workspace.update(cx, |w, _| w.ask_value(&what)).ok().flatten();
            let Some(asked) = asked else { return usual.await };
            let value = asked.await.ok().and_then(Result::ok);
            let usual = usual.await?;
            let Some(value) = value else { return Ok(usual) };
            let mut said = format!("```\n{what} = {value}\n```");
            let range = usual.as_ref().and_then(|u| u.range);
            if let Some(Hover { contents: HoverContents::Markup(m), .. }) = usual {
                said += &format!("\n\n---\n\n{}", m.value);
            }
            Ok(Some(Hover { contents: HoverContents::Markup(markdown(said)), range }))
        })
    }
}

impl Smart {
    fn meaning(&self, text: &Rope, offset: usize, window: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let at = place(text.offset_to_position(offset));
        let path = self.path.clone();
        let answer = self.ask(&text.to_string(), cx, move |c, reply| c.hover(&path, at, reply));
        if let Some(index) = &self.index {
            let own = self.look(index, text.to_string(), cx, move |i, path| i.hover(path, at));
            return cx.spawn(async move |_| {
                let found = match answer.await.flatten() {
                    Some(h) => Some(h),
                    None => own.await,
                };
                Ok(found.map(|h| Hover { contents: HoverContents::Markup(markdown(h.text)), range: h.span.as_ref().map(range) }))
            });
        }
        let basic = self.assist.hover(text, offset, window, cx);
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
        let answer = self.find(&text.to_string(), place(text.offset_to_position(offset)), cx);
        cx.spawn(async move |_| {
            let found = answer.await.into_iter().filter_map(|t| {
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
        let client = Clients::start(self.rest.kept.clone(), project, move |s, e| drop(tx.unbounded_send((s, e))));
        *self.language.clients.borrow_mut() = Some(client);
        for ix in 0..self.tabs.len() {
            self.sync_language(ix, cx);
        }
        self.language.events = cx.spawn_in(window, async move |this, cx| {
            while let Some((server, event)) = rx.next().await {
                if this.update_in(cx, |this, window, cx| this.on_language(server, event, window, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn on_language(&mut self, from: Server, event: lsp::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            lsp::Event::Ready { server, real } => {
                self.language.forget(from);
                let status = Status::On { server, real };
                if from == Server::Verilog { self.language.verilog = status } else { self.language.status = status }
            }
            // Solder's own help goes on, so this only shows where the user asks for it.
            lsp::Event::Off { why, fix } if from == Server::Verilog => {
                self.language.forget(from);
                self.language.verilog = Status::Off { why, fix };
            }
            lsp::Event::Off { why, fix } => {
                self.language.forget(from);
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
        let Some(tab) = self.tabs.get(ix).filter(|t| !t.is_drawn()) else { return };
        self.language.with(|c| c.sync(&tab.path, &tab.editor.read(cx).value()));
    }

    /// The findings of the servers and of Solder itself, except on lines where the
    /// last build, or a server, already reported something.
    pub fn live_problems(&self) -> impl Iterator<Item = &Diagnostic> {
        let found = &self.language.found;
        let own = self.language.own.iter().filter(|d| !found.get(&d.path).is_some_and(|f| f.iter().any(|f| f.line == d.line)));
        found.values().flatten().chain(own)
            .filter(|d| !self.compiler.iter().any(|c| c.path == d.path && c.line == d.line))
    }

    pub fn smart(&self, path: &Path) -> Smart {
        let circuit = syntax::Language::by_name(path).is_hardware();
        Smart {
            assist: Assist(self.facts.clone()),
            clients: self.language.clients.clone(),
            index: circuit.then(|| self.language.index.clone()),
            path: path.into(),
            workspace: None,
        }
    }

    /// Gives an editor completion, hover and Ctrl-click.
    pub fn connect_language(this: WeakEntity<Self>, mut smart: Smart, editor: &mut EditorState) {
        let own = smart.path.clone();
        smart.workspace = Some(this.clone());
        let smart = Rc::new(smart);
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(smart.clone());
        lsp.hover_provider = Some(smart.clone());
        lsp.definition_provider = Some(smart);
        lsp.completion_menu.max_width = gpui::px(460.);
        // The query starts at the `.` of `Serial.beg`; the labels do not.
        lsp.set_completion_highlighter(Rc::new(|query, item| {
            highlight_characters(query.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or(""), item)
        }));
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
        let Some(tab) = self.active_tab().filter(|t| !self.show_circuit && !t.is_drawn()) else { return };
        const NOTHING: &str = "No definition found here. Put the cursor on a name and press F12.";
        if tab.language.is_hardware() {
            let editor = tab.editor.read(cx);
            let answer = self.smart(&tab.path).find(&editor.value(), place(editor.cursor_position()), cx);
            return cx.spawn_in(window, async move |this, cx| {
                let found = answer.await;
                let _ = this.update_in(cx, |this, window, cx| match found.first() {
                    Some(t) => this.open_file(&t.path, Some((t.span.start.line, t.span.start.column)), window, cx),
                    None => window.push_notification(Notification::info(NOTHING), cx),
                });
            })
            .detach();
        }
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
                    None => window.push_notification(Notification::info(NOTHING), cx),
                },
                _ => this.notify_error("The language server did not answer. Try again in a moment.", window, cx),
            });
        })
        .detach();
    }

    pub fn toggle_comment(&mut self, _: &Comment, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().filter(|t| !self.show_circuit && !t.read_only) else { return };
        let language = tab.language;
        tab.editor.update(cx, |e, cx| {
            let chosen = e.selections();
            let ranges: Vec<_> = chosen.iter().map(|c| c.0.clone()).collect();
            let Some((range, new, after)) = edit::toggle_comment(language, &e.value(), &ranges) else { return };
            e.set_selected_range(range, cx);
            e.replace(new, window, cx);
            // The lines stay chosen, so that the same keys undo it.
            e.set_selections(after.into_iter().zip(chosen).map(|(range, (_, reversed))| (range, reversed)).collect(), cx);
        });
    }

    /// Selects the word at the caret, and then also the next place with the same text.
    pub fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.change_selections(cx, |e, chosen, cx| {
            let Some(mut more) = edit::select_next(&e.value(), &chosen) else { return };
            if more.len() == chosen.len() {
                return e.set_selections(more.into_iter().map(|r| (r, false)).collect(), cx);
            }
            // This way the editor scrolls there.
            if let Some(next) = more.pop() {
                e.add_selection(next, cx);
            }
        });
    }

    pub fn select_every(&mut self, _: &SelectEvery, _: &mut Window, cx: &mut Context<Self>) {
        self.change_selections(cx, |e, chosen, cx| {
            if let Some(all) = edit::select_all(&e.value(), &chosen) {
                e.set_selections(all.into_iter().map(|r| (r, false)).collect(), cx);
                cx.notify();
            }
        });
    }

    fn change_selections(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut EditorState, Vec<std::ops::Range<usize>>, &mut Context<EditorState>)) {
        let Some(tab) = self.active_tab().filter(|t| !self.show_circuit && !t.is_drawn()) else { return };
        tab.editor.update(cx, |e, cx| {
            let chosen = e.selections().into_iter().map(|s| s.0).collect();
            change(e, chosen, cx);
        });
    }

    /// The language of the file on screen, if Solder helps with it by itself.
    fn circuit_language(&self) -> Option<syntax::Language> {
        self.active_tab().filter(|_| !self.show_circuit).map(|t| t.language).filter(|l| l.is_hardware())
    }

    /// A few words for the status bar.
    pub fn language_label(&self) -> &'static str {
        if self.circuit_language().is_some() || self.is_circuit_project() {
            return match self.language.verilog {
                Status::On { server, .. } if self.circuit_language().is_none_or(|l| l != syntax::Language::Spice) => server,
                _ => "Solder's own checks",
            };
        }
        match self.language.status {
            Status::Starting => "Completion starting",
            Status::On { server: "clangd", real: false } => "clangd with simulator headers",
            Status::On { server, .. } => server,
            Status::Off { .. } => "Basic completion",
        }
    }

    fn is_circuit_project(&self) -> bool {
        self.project.as_ref().is_some_and(|p| p.kind == Kind::Hardware)
    }

    fn explain_circuits(&self) -> String {
        let own = "Solder itself completes names and marks mistakes that are certain, such as a missing end or an unknown model.";
        let digital = matches!(self.circuit_language(), Some(syntax::Language::Verilog | syntax::Language::SystemVerilog));
        match &self.language.verilog {
            Status::On { server, .. } if digital => format!("{server} checks your design. {own}"),
            Status::Off { fix, .. } if digital => format!("{own} {fix}"),
            _ => own.into(),
        }
    }

    pub fn explain_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.project.as_ref().map(|p| p.kind);
        let text = match &self.language.status {
            _ if self.circuit_language().is_some() || self.is_circuit_project() => self.explain_circuits(),
            Status::Starting => "The language server is starting. Until then, completion knows Arduino functions and words in the open file.".into(),
            Status::On { server, real: false } if kind == Some(Kind::PlatformIo) => format!(
                "{server} checks your code against Solder's simulator headers. Build the project once and it uses your real libraries."),
            Status::On { server, real: false } => format!(
                "{server} checks your code against Solder's simulator headers, so it does not know other libraries. A build does."),
            Status::On { server, .. } => format!("{server} checks your code with the same settings as a build."),
            Status::Off { why, fix } => format!("{why} {fix}"),
        };
        window.push_notification(Notification::info(text), cx);
        let circuits = self.circuit_language().is_some();
        if self.bottom != BottomTab::Problems && (circuits || matches!(self.language.status, Status::On { .. })) {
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
    fn a_word_that_is_complete_needs_no_list() {
        let offer = |insert: &str, from, to| lsp::Completion {
            label: insert.into(), detail: String::new(), doc: String::new(), kind: Item::Keyword, insert: insert.into(),
            span: Position { line: 0, column: from }..Position { line: 0, column: to },
        };
        assert!(is_whole("é begin", &[offer("begin", 2, 7)]));
        assert!(!is_whole("é begi", &[offer("begin", 2, 6)]));
        assert!(!is_whole("u(.", &[offer("clk", 3, 3)]) && !is_whole("", &[offer("clk", 0, 0)]));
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
        let note = |name: &str| api::lookup(name, &solder_core::board::BOARDS[0]).map(|a| a.doc.to_string());
        let items = merge(vec![item("begin(")], Vec::new(), "Serial.", note);
        assert!(doc(&items[0]).starts_with("Opens the serial port.") && doc(&items[0]).ends_with("From the header."));

        let joined = lsp::join(vec![item("clk"), item("count(")], vec![item("count"), item("clear")]);
        assert_eq!(joined.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["clk", "count(", "clear"]);
        assert_eq!(doc(&shown(joined[0].clone())), "From the header.");

        let basic = |label: &str, kind| CompletionItem { label: label.into(), kind: Some(kind), ..Default::default() };
        let basics = || vec![
            basic("begin", CompletionItemKind::FUNCTION), basic("Serial.begin", CompletionItemKind::FUNCTION), basic("word", CompletionItemKind::VARIABLE),
        ];
        let labels = |items: Vec<CompletionItem>| items.into_iter().map(|i| i.label).collect::<Vec<_>>();
        assert_eq!(labels(merge(vec![item("begin(")], basics(), "", note)), ["begin(", "Serial.begin"]);
        assert_eq!(labels(merge(Vec::new(), basics(), "", note)), ["begin", "Serial.begin", "word"]);
    }
}
