//! Completion, definitions and live mistakes from the project's language server.

use crate::app::{App, Tone};
use crate::batch::Problem;
use crate::view;
use anyhow::Result;
use solder_core::diagnostics::Diagnostic;
use solder_core::lsp::{Client, Completion, Event, Pending, Position, Target};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use termite::Session;

/// How long to keep asking while the server is still reading the file.
const PATIENCE: Duration = Duration::from_secs(5);

enum Answer {
    Event(Event),
    Completed(Position, Result<Vec<Completion>>),
    Defined(Result<Vec<Target>>),
}

#[derive(Default)]
pub struct Language {
    client: Option<Client>,
    channel: Option<(Sender<Answer>, Receiver<Answer>)>,
    /// Why there is no server, and what to do about it.
    off: Option<String>,
    found: HashMap<PathBuf, Vec<Diagnostic>>,
    /// The completions to choose from, shown in the panel.
    pub offers: Vec<Completion>,
    asked: Position,
    /// Dropping the question cancels it.
    question: Option<(Pending, Instant)>,
    again: Option<Instant>,
}

impl Language {
    pub fn sync(&self, path: &Path, text: &str) {
        self.client.iter().for_each(|c| c.sync(path, text));
    }

    pub fn saved(&self, path: &Path) {
        self.client.iter().for_each(|c| c.saved(path));
    }

    pub fn build_starts(&self) {
        self.client.iter().for_each(Client::build_starts);
    }

    pub fn build_finished(&self, built: bool) {
        self.client.iter().for_each(|c| c.build_finished(built));
    }

    /// Adds what the server found, except on lines the last build already reported.
    pub fn add_problems(&self, compiler: &[Diagnostic], to: &mut Vec<Problem>) {
        let new = self.found.values().flatten().filter(|d| !compiler.iter().any(|c| c.path == d.path && c.line == d.line));
        to.extend(new.map(|d| Problem { severity: d.severity, message: d.message.clone(), at: Some((d.path.clone(), d.line, d.column)), part: None }));
        to.sort_by(|a, b| (a.severity, &a.at).cmp(&(b.severity, &b.at)));
    }
}

impl App {
    pub fn start_language(&mut self) {
        let (tx, rx) = channel();
        let events = tx.clone();
        self.language.client = Some(Client::start(self.project.clone(), move |e| drop(events.send(Answer::Event(e)))));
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
                Answer::Event(e) => self.on_language(e),
                // The user went on to something else meanwhile, such as the circuit or a question.
                Answer::Completed(..) | Answer::Defined(_) if !self.editing(session) => self.language.question = None,
                Answer::Completed(at, Ok(offers)) => {
                    self.language.question = None;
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
                    match found.map(|f| f.into_iter().next()) {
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
                self.ask_language(view::COMPLETE, session);
                if let (Some(q), Some(since)) = (&mut self.language.question, since) {
                    q.1 = since;
                }
            }
        }
        Ok(changed)
    }

    /// What a slow server answers to a question asked at the caret.
    #[cfg(test)]
    pub fn answer_completion(&mut self, offers: Vec<Completion>, session: &Session) {
        let at = self.caret(session);
        self.language.asked = at;
        let (tx, _) = self.language.channel.get_or_insert_with(channel);
        tx.send(Answer::Completed(at, Ok(offers))).unwrap();
    }

    fn on_language(&mut self, event: Event) {
        match event {
            Event::Ready { .. } => {
                self.language.off = None;
                self.language.found.clear();
            }
            Event::Off { why, fix } => {
                self.language.found.clear();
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
        !self.sheet.open && self.prompt.is_none() && key.is_some() && session.focused_key() == key
    }

    fn caret(&self, session: &Session) -> Position {
        let Some(e) = self.buffers.get(self.active).and_then(|b| session.widget_value(b.key).ok()) else { return Position::default() };
        let before = &e.value()[..e.cursor()];
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        Position { line: before.matches('\n').count() as u32, column: before[start..].chars().count() as u32 }
    }

    /// Asks where the name under the caret is defined, or what could be typed there.
    pub fn ask_language(&mut self, action: u64, session: &Session) {
        let Some(b) = self.buffers.get(self.active) else { return };
        if let Some(off) = self.language.off.clone() {
            return self.say(off, Tone::Hint);
        }
        let (path, at) = (b.path.clone(), self.caret(session));
        self.language.sync(&path, &self.text(self.active, Some(session)));
        let (Some(client), Some((tx, _))) = (&self.language.client, &self.language.channel) else { return };
        if !client.handles(&path) {
            return self.say("Completion and definitions work in the project's code files.", Tone::Hint);
        }
        let tx = tx.clone();
        let question = if action == view::DEFINITION {
            client.definition(&path, at, move |r| drop(tx.send(Answer::Defined(r))))
        } else {
            client.completion(&path, at, move |r| drop(tx.send(Answer::Completed(at, r))))
        };
        self.language.asked = at;
        self.language.question = Some((question, Instant::now()));
    }

    pub fn accept_offer(&mut self, ix: usize, session: &mut Session) -> Result<()> {
        let offers = std::mem::take(&mut self.language.offers);
        let Some(chosen) = offers.get(ix).filter(|_| self.language.asked == self.caret(session)) else {
            return self.focus_editor(session);
        };
        self.replace(&chosen.span, &chosen.insert, session)
    }
}
