//! Completion, definitions, outlines and live mistakes from the project's language
//! servers and, for Verilog and SPICE, from Solder itself.

use crate::actions;
use crate::app::{App, Tone, View};
use crate::batch::Problem;
use crate::picker::{Item, Pick};
use crate::view;
use anyhow::Result;
use solder_core::call::{self, Call, Help};
use solder_core::diagnostics::Diagnostic;
use solder_core::index::{Index, Symbol};
use solder_core::lsp::{Clients, Completion, Event, Hover, Pending, Position, Server, Target, join};
use solder_core::{disk, find, syntax};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use termite::Session;

/// How long the cursor rests on a name before it is explained in the status line.
const REST: Duration = Duration::from_millis(500);
/// Columns of an explanation in its popup.
const LINE: usize = 72;

/// How long to keep asking while the server is still reading the file.
const PATIENCE: Duration = Duration::from_secs(5);

enum Answer {
    Event(Server, Event),
    Completed(Position, Result<Vec<Completion>>),
    Defined(Result<Vec<Target>>),
    /// Whether the user asked, or the cursor only rested there.
    Hovered(Position, bool, Result<Option<Hover>>),
    /// The parameters of the call around the cursor.
    Called(Position, Call, Option<Help>),
}

#[derive(Default)]
pub struct Language {
    clients: Option<Clients>,
    /// What Solder itself knows about Verilog and SPICE files.
    index: Index,
    /// Its own answer to the question, for when the server has none.
    own: (Vec<Completion>, Vec<Target>),
    channel: Option<(Sender<Answer>, Receiver<Answer>)>,
    /// Why there is no server, and what to do about it.
    off: Option<String>,
    found: HashMap<PathBuf, Vec<Diagnostic>>,
    mistakes: Vec<Diagnostic>,
    /// The symbols of the open file to choose from, instead.
    pub symbols: Vec<(usize, Symbol)>,
    /// The completions to choose from, shown in the panel.
    pub offers: Vec<Completion>,
    asked: Position,
    /// Dropping the question cancels it.
    question: Option<(Pending, Instant)>,
    again: Option<Instant>,
    /// Where the cursor is and since when, and the question about that name.
    rests: (PathBuf, Position, Option<Instant>),
    resting: Option<Pending>,
    hint: Option<String>,
    /// The declaration of the function that is called here: before, in and after the parameter.
    parameters: Option<[String; 3]>,
}

/// The declaration in an explanation, on one line.
fn brief(markdown: &str) -> Option<String> {
    let blocks = || markdown.split("```").skip(1).step_by(2).map(|b| b.split_once('\n').map_or("", |b| b.1));
    // Rust's server names the module in a first block.
    let code = blocks().take(2).last().map(str::to_string);
    let text = code.or_else(|| markdown.lines().find(|l| !l.trim().is_empty()).map(|l| l.replace('`', "")))?;
    // Comments above the declaration would hide it.
    let lines = text.lines().map(str::trim).filter(|l| !l.starts_with("//"));
    let line = lines.collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// An explanation as plain lines that fit the popup.
fn plain(markdown: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in markdown.lines().map(str::trim_end) {
        let l = l.trim_start_matches('#');
        if l.starts_with("```") || l == "---" || l.trim().is_empty() {
            // One empty line at most between two parts.
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        let mut row = String::new();
        for word in l.replace('`', "").split_inclusive(' ') {
            if row.chars().count() + word.trim_end().chars().count() > LINE && !row.trim().is_empty() {
                out.push(std::mem::take(&mut row));
            }
            row.push_str(word);
        }
        out.push(row);
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

impl Language {
    pub fn sync(&self, path: &Path, text: &str) {
        self.clients.iter().for_each(|c| c.sync(path, text));
    }

    pub fn running(&self) -> bool {
        self.clients.is_some()
    }

    pub fn close(&self, path: &Path) {
        self.clients.iter().for_each(|c| c.close(path));
    }

    /// What is known about the name at this place, if the cursor rested there.
    pub fn hint(&self, line: u32, column: u32) -> Option<&str> {
        self.hint.as_deref().filter(|_| self.rests.1 == Position { line, column })
    }

    /// The parameters of the call at this place, with the one that comes next in the middle.
    pub fn parameters(&self, line: u32, column: u32) -> Option<&[String; 3]> {
        self.parameters.as_ref().filter(|_| self.rests.1 == Position { line, column })
    }

    pub fn saved(&self, path: &Path) {
        self.clients.iter().for_each(|c| c.saved(path));
    }

    pub fn build_starts(&self) {
        self.clients.iter().for_each(Clients::build_starts);
    }

    pub fn build_finished(&self, built: bool) {
        self.clients.iter().for_each(|c| c.build_finished(built));
    }

    /// Closes the list in the panel, if there is one.
    pub fn close_list(&mut self) -> bool {
        let open = !self.offers.is_empty() || !self.symbols.is_empty();
        self.offers.clear();
        self.symbols.clear();
        open
    }

    fn forget(&mut self, server: Server) {
        self.found.retain(|path, _| !server.reads(path));
    }

    /// Adds what the servers and Solder itself found, except on lines the last build already reported.
    pub fn add_problems(&self, compiler: &[Diagnostic], to: &mut Vec<Problem>) {
        let own = self.mistakes.iter().filter(|d| !self.found.get(&d.path).is_some_and(|f| f.iter().any(|f| f.line == d.line)));
        let new = self.found.values().flatten().chain(own).filter(|d| !compiler.iter().any(|c| c.path == d.path && c.line == d.line));
        to.extend(new.map(|d| Problem { severity: d.severity, message: d.message.clone(), at: Some((d.path.clone(), d.line, d.column)), part: None }));
        to.sort_by(|a, b| (a.severity, &a.at).cmp(&(b.severity, &b.at)));
    }
}

impl App {
    pub fn start_language(&mut self) {
        self.language = Language::default();
        let (tx, rx) = channel();
        let events = tx.clone();
        self.language.clients = Some(Clients::start(self.assistant.start.rest.kept.clone(), self.project.clone(), move |s, e| drop(events.send(Answer::Event(s, e)))));
        self.language.channel = Some((tx, rx));
        for ix in 0..self.buffers.len() {
            self.language.sync(&self.buffers[ix].path, &self.text(ix, None));
        }
    }

    /// Takes in what the server said. Returns whether the screen changed.
    pub fn poll_language(&mut self, session: &mut Session) -> Result<bool> {
        let mut changed = false;
        while let Some(answer) = self.language.channel.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) {
            changed = true;
            match answer {
                Answer::Event(server, e) => self.on_language(server, e),
                // The user went on to something else meanwhile, such as the circuit or a question.
                Answer::Completed(..) | Answer::Defined(_) | Answer::Hovered(_, true, _) if !self.editing(session) => self.language.question = None,
                Answer::Called(at, call, help) => {
                    self.language.resting = None;
                    if at == self.language.rests.1 {
                        let help = help.or_else(|| self.declared(&call.name, session));
                        self.language.parameters = help.map(|h| h.signatures[h.shown(call.argument)].parts(call.argument).map(Into::into));
                    }
                }
                Answer::Hovered(at, false, found) => {
                    self.language.resting = None;
                    if at == self.language.rests.1 {
                        self.language.hint = found.ok().flatten().and_then(|h| brief(&h.text));
                    }
                }
                Answer::Hovered(_, true, found) => {
                    self.language.question = None;
                    match found {
                        Ok(Some(h)) => {
                            let lines = plain(&h.text).into_iter().map(|l| Item::new(l, "", Pick::Nothing)).collect();
                            self.pick("Explained; Esc closes", lines, session)?;
                        }
                        Ok(None) => self.say("Nothing is known about this place. Put the cursor on a name.", Tone::Hint),
                        Err(e) => self.say(format!("No explanation yet: {e:#}. Try again in a moment."), Tone::Hint),
                    }
                }
                Answer::Completed(at, Ok(offers)) => {
                    self.language.question = None;
                    let offers = join(offers, std::mem::take(&mut self.language.own.0));
                    if at != self.caret(session) {
                        continue;
                    }
                    if offers.is_empty() {
                        self.say("Nothing to complete here.", Tone::Hint);
                        continue;
                    }
                    self.status = None;
                    self.language.offers = offers;
                    self.show(session)?;
                    session.focus(view::OFFERS)?;
                }
                Answer::Completed(_, Err(e)) => {
                    if !self.language.own.0.is_empty() {
                        let (tx, _) = self.language.channel.get_or_insert_with(channel);
                        let _ = tx.send(Answer::Completed(self.language.asked, Ok(Vec::new())));
                        continue;
                    }
                    let started = self.language.question.as_ref().map(|q| q.1);
                    if started.is_some_and(|t| t.elapsed() < PATIENCE) {
                        self.language.again = Some(Instant::now() + Duration::from_millis(100));
                    } else {
                        self.language.question = None;
                        self.say(format!("No completion yet: {e:#}. Try again in a moment."), Tone::Hint);
                    }
                }
                Answer::Defined(found) => {
                    self.language.question = None;
                    let own = std::mem::take(&mut self.language.own.1).into_iter().next();
                    let found = match found.map(|f| f.into_iter().next()) {
                        Ok(None) | Err(_) if own.is_some() => Ok(own),
                        found => found,
                    };
                    match found {
                        Ok(Some(t)) => self.open(&t.path, Some((t.span.start.line, t.span.start.column)), session)?,
                        Ok(None) => self.say("No definition found here. Put the cursor on a name and press F12.", Tone::Hint),
                        Err(e) => self.say(format!("No definition yet: {e:#}. Try again in a moment."), Tone::Hint),
                    }
                }
            }
        }
        if self.language.again.is_some_and(|t| t <= Instant::now()) {
            self.language.again = None;
            if self.editing(session) && self.language.asked == self.caret(session) {
                let since = self.language.question.as_ref().map(|q| q.1);
                self.ask_language(actions::COMPLETE, session);
                if let (Some(q), Some(since)) = (&mut self.language.question, since) {
                    q.1 = since;
                }
            }
        }
        self.rest(session);
        Ok(changed)
    }

    /// Asks about the name where the cursor has come to rest.
    fn rest(&mut self, session: &Session) {
        let Some(b) = self.buffers.get(self.active).filter(|_| self.editing(session)) else { return };
        let (path, at) = (b.path.clone(), self.caret(session));
        let l = &mut self.language;
        if l.rests.0 != path || l.rests.1 != at {
            (l.rests, l.resting, l.hint, l.parameters) = ((path, at, Some(Instant::now())), None, None, None);
            return;
        }
        // Not while typing: the answer would be about older text.
        if self.changed_at.is_some() || l.off.is_some() || l.rests.2.is_none_or(|t| t.elapsed() < REST) {
            return;
        }
        l.rests.2 = None;
        if self.ask_parameters(&path, at, session) {
            return;
        }
        let l = &mut self.language;
        if let Some(h) = l.index.hover(&path, at) {
            l.hint = brief(&h.text);
            return;
        }
        let (Some(client), Some((tx, _))) = (&l.clients, &l.channel) else { return };
        if client.server(&path).is_some() {
            let tx = tx.clone();
            l.resting = Some(client.hover(&path, at, move |r| drop(tx.send(Answer::Hovered(at, false, r)))));
        }
    }

    /// Looks up the call around the cursor. Within a word the word itself is explained.
    fn ask_parameters(&mut self, path: &Path, at: Position, session: &Session) -> bool {
        let Some(e) = self.buffers.get(self.active).and_then(|b| session.widget_value(b.key).ok()) else { return false };
        let (text, cursor) = (e.value(), e.cursor());
        if text[cursor..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            return false;
        }
        let Some(call) = call::around(text, cursor) else { return false };
        let l = &mut self.language;
        let (tx, _) = l.channel.get_or_insert_with(channel);
        let tx = tx.clone();
        let own = call::arduino(&call.name, self.project.board).filter(|_| syntax::Language::by_name(path) == syntax::Language::Cpp);
        match l.clients.as_ref().filter(|c| own.is_none() && c.is_ready(path)) {
            Some(c) => l.resting = Some(c.signature(path, at, move |r| drop(tx.send(Answer::Called(at, call, r.ok().flatten()))))),
            None => drop(tx.send(Answer::Called(at, call, own))),
        }
        true
    }

    /// A function of the project, as its files declare it.
    fn declared(&self, name: &str, session: &Session) -> Option<Help> {
        let own = &self.buffers.get(self.active)?.path;
        let language = syntax::Language::by_name(own);
        call::declared(language, &self.text(self.active, Some(session)), name).or_else(|| {
            let others = find::files(&self.project).into_iter().filter(|p| p != own && syntax::Language::by_name(p) == language);
            others.filter_map(|p| disk::read_to_string(&p).ok()).find_map(|t| call::declared(language, &t, name))
        })
    }

    /// What a server says about the name under the caret.
    #[cfg(test)]
    pub fn answer_hover(&mut self, text: &str, asked: bool, session: &Session) {
        let at = self.caret(session);
        let (tx, _) = self.language.channel.get_or_insert_with(channel);
        tx.send(Answer::Hovered(at, asked, Ok(Some(Hover { text: text.into(), span: None })))).unwrap();
    }

    /// What a slow server answers to a question asked at the caret.
    #[cfg(test)]
    pub fn answer_completion(&mut self, offers: Vec<Completion>, session: &Session) {
        let at = self.caret(session);
        self.language.asked = at;
        let (tx, _) = self.language.channel.get_or_insert_with(channel);
        tx.send(Answer::Completed(at, Ok(offers))).unwrap();
    }

    fn on_language(&mut self, server: Server, event: Event) {
        match event {
            Event::Ready { .. } => {
                self.language.forget(server);
                if server != Server::Verilog {
                    self.language.off = None;
                }
            }
            // Solder's own help goes on, so a line in the output is enough.
            Event::Off { why, fix } if server == Server::Verilog => {
                self.language.forget(server);
                self.output.push(format!("{why} {fix}"), Tone::Hint);
            }
            Event::Off { why, fix } => {
                self.language.forget(server);
                self.output.push(why.as_str(), Tone::Warning);
                self.output.push(fix.as_str(), Tone::Hint);
                self.language.off = Some(format!("{why} {fix}"));
            }
            Event::Note(text) => self.output.push(text, Tone::Hint),
            Event::Diagnostics(path, found) => drop(self.language.found.insert(path, found)),
        }
        self.list_problems();
    }

    /// Whether the code has the user's attention.
    fn editing(&self, session: &Session) -> bool {
        let key = self.buffers.get(self.active).map(|b| b.key);
        self.view == View::Code && self.prompt.is_none() && key.is_some() && session.focused_key() == key
    }

    pub fn caret(&self, session: &Session) -> Position {
        let Some(e) = self.buffers.get(self.active).and_then(|b| session.widget_value(b.key).ok()) else { return Position::default() };
        let before = &e.value()[..e.cursor()];
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        Position { line: before.matches('\n').count() as u32, column: before[start..].chars().count() as u32 }
    }

    /// Asks where the name under the caret is defined, or what could be typed there.
    pub fn ask_language(&mut self, action: u64, session: &Session) {
        let Some(b) = self.buffers.get(self.active) else { return };
        if self.shows_circuit_code() {
            return self.ask_circuits(action, session);
        }
        // Left over if nobody waited for the answer.
        self.language.own = Default::default();
        if let Some(off) = self.language.off.clone() {
            return self.say(off, Tone::Hint);
        }
        let (path, at) = (b.path.clone(), self.caret(session));
        self.language.sync(&path, &self.text(self.active, Some(session)));
        let (Some(client), Some((tx, _))) = (&self.language.clients, &self.language.channel) else { return };
        if client.server(&path).is_none() {
            return self.say("Completion and definitions work in the project's code files.", Tone::Hint);
        }
        let tx = tx.clone();
        let question = if action == actions::DEFINITION {
            client.definition(&path, at, move |r| drop(tx.send(Answer::Defined(r))))
        } else if action == actions::HOVER {
            client.hover(&path, at, move |r| drop(tx.send(Answer::Hovered(at, true, r))))
        } else {
            client.completion(&path, at, move |r| drop(tx.send(Answer::Completed(at, r))))
        };
        self.language.asked = at;
        self.language.question = Some((question, Instant::now()));
    }

    /// Whether the file on screen is Verilog or SPICE.
    pub fn shows_circuit_code(&self) -> bool {
        self.buffers.get(self.active).is_some_and(|b| syntax::Language::by_name(&b.path).is_hardware())
    }

    /// Reads the circuit files again, with unsaved text.
    pub fn read_circuits(&mut self, session: Option<&Session>) {
        let circuits = |p: &Path| syntax::Language::by_name(p).is_hardware();
        let open = (0..self.buffers.len()).filter(|ix| circuits(&self.buffers[*ix].path));
        let open = open.map(|ix| (self.buffers[ix].path.clone(), self.text(ix, session))).collect();
        self.language.index.refresh(&self.project, open);
        self.language.mistakes = self.language.index.problems();
    }

    /// Solder answers by itself, unless a server knows more.
    fn ask_circuits(&mut self, action: u64, session: &Session) {
        let (path, at, text) = (self.buffers[self.active].path.clone(), self.caret(session), self.text(self.active, Some(session)));
        self.language.sync(&path, &text);
        let l = &mut self.language;
        l.index.update(&path, &text);
        l.asked = at;
        let (tx, _) = l.channel.get_or_insert_with(channel);
        let tx = tx.clone();
        let server = l.clients.as_ref().filter(|c| c.is_ready(&path));
        let question = if action == actions::HOVER {
            // Solder's own answer is at hand, and a server that knows more would answer later.
            if let Some(h) = l.index.hover(&path, at) {
                return drop(tx.send(Answer::Hovered(at, true, Ok(Some(h)))));
            }
            match server {
                Some(c) => c.hover(&path, at, move |r| drop(tx.send(Answer::Hovered(at, true, r)))),
                None => return drop(tx.send(Answer::Hovered(at, true, Ok(None)))),
            }
        } else if action == actions::DEFINITION {
            l.own = (Vec::new(), l.index.definition(&path, at));
            match server {
                Some(c) => c.definition(&path, at, move |r| drop(tx.send(Answer::Defined(r)))),
                None => return drop(tx.send(Answer::Defined(Ok(Vec::new())))),
            }
        } else {
            l.own = (l.index.completion(&path, at), Vec::new());
            match server {
                Some(c) => c.completion(&path, at, move |r| drop(tx.send(Answer::Completed(at, r)))),
                None => return drop(tx.send(Answer::Completed(at, Ok(Vec::new())))),
            }
        };
        l.question = Some((question, Instant::now()));
    }

    /// Lists the modules, functions and models of the open file.
    pub fn show_outline(&mut self, session: &mut Session) -> Result<()> {
        if !self.shows_circuit_code() {
            self.say("The outline is for Verilog and SPICE files.", Tone::Hint);
            return Ok(());
        }
        let (path, text) = (self.buffers[self.active].path.clone(), self.text(self.active, Some(session)));
        self.language.index.update(&path, &text);
        let symbols = self.language.index.outline(&path);
        if symbols.is_empty() {
            self.say("This file has no modules, subcircuits or models yet.", Tone::Hint);
            return Ok(());
        }
        self.status = None;
        self.language.symbols = symbols;
        self.show(session)?;
        session.focus(view::SYMBOLS)?;
        Ok(())
    }

    pub fn go_to_symbol(&mut self, ix: usize, session: &mut Session) -> Result<()> {
        let symbols = std::mem::take(&mut self.language.symbols);
        let path = self.buffers.get(self.active).map(|b| b.path.clone());
        let (Some((_, s)), Some(path)) = (symbols.get(ix), path) else { return self.focus_editor(session) };
        self.open(&path, Some((s.span.start.line, s.span.start.column)), session)
    }

    pub fn accept_offer(&mut self, ix: usize, session: &mut Session) -> Result<()> {
        let offers = std::mem::take(&mut self.language.offers);
        let Some(chosen) = offers.get(ix).filter(|_| self.language.asked == self.caret(session)) else {
            return self.focus_editor(session);
        };
        self.replace(&chosen.span, &chosen.insert, session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explanation_becomes_one_line_or_plain_lines() {
        let cpp = "### function `pinMode`\n\n---\n\u{2192} `void`\n\n---\n```cpp\n// In main.cpp\nvoid pinMode(uint8_t pin,\n             uint8_t mode)\n```";
        assert_eq!(brief(cpp).unwrap(), "void pinMode(uint8_t pin, uint8_t mode)");
        assert_eq!(brief("```rust\ncore::time\n```\n```rust\npub struct Duration\n```\nText").unwrap(), "pub struct Duration");
        assert_eq!(brief("only `words`").unwrap(), "only words");
        assert_eq!(brief(""), None);
        let long = format!("# Title\n\n\n{}", "word ".repeat(40));
        let lines = plain(&long);
        assert!(lines[1].is_empty() && !lines[2].is_empty() && lines.iter().all(|l| l.trim_end().chars().count() <= LINE), "{lines:?}");
    }
}
