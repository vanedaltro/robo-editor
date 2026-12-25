//! Search and replace in all files of the project.

use crate::app::{App, MAX_FILE, Prompt, Tone, select};
use crate::picker::{Item, Pick};
use anyhow::Result;
use solder_core::project::{Node, Project};
use std::path::PathBuf;
use termite::Session;

/// More places than anybody looks through; the search asks for more letters instead.
const MOST: usize = 1000;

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
fn places<'a>(text: &'a str, needle: &str) -> impl Iterator<Item = (u32, u32, &'a str)> {
    let needle = needle.to_ascii_lowercase();
    text.lines().enumerate().filter_map(move |(line, l)| {
        // ASCII only, so that byte positions stay those of the line.
        let at = l.to_ascii_lowercase().find(&needle)?;
        Some((line as u32, l[..at].chars().count() as u32, l))
    })
}

impl App {
    /// The files that are text, as they are now, saved or not.
    fn texts(&self, session: &Session) -> Vec<(PathBuf, String)> {
        let open = |p: &PathBuf| self.buffers.iter().position(|b| b.path == *p).map(|ix| self.text(ix, Some(session)));
        let small = |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_FILE as u64);
        let read = |p: &PathBuf| open(p).or_else(|| small(p).then(|| std::fs::read_to_string(p).ok())?);
        files(&self.project).into_iter().filter_map(|p| Some((p.clone(), read(&p)?))).collect()
    }

    /// Lists every place that has the text.
    pub fn search(&mut self, needle: &str, session: &mut Session) -> Result<()> {
        if needle.is_empty() {
            return self.focus_editor(session);
        }
        let mut items = Vec::new();
        for (path, text) in self.texts(session) {
            let name = self.relative(&path).replace('\\', "/");
            for (line, column, l) in places(&text, needle).take(MOST - items.len()) {
                items.push(Item::new(l.trim(), format!("{name}:{}", line + 1), Pick::Place(path.clone(), line, column)));
            }
        }
        if items.is_empty() {
            self.say(format!("\"{needle}\" is in no file of the project."), Tone::Hint);
            return self.focus_editor(session);
        }
        // F3 goes on with the same words in the file that is opened.
        self.find = needle.into();
        let more = if items.len() == MOST { ", first 1000" } else { "" };
        self.pick(format!("\"{needle}\"{more}, only lines with"), items, session)
    }

    /// Asks what to put in place of `needle`, and says how often it is there.
    pub fn ask_replacement(&mut self, needle: &str, session: &mut Session) -> Result<()> {
        if needle.is_empty() {
            return self.focus_editor(session);
        }
        let counts: Vec<usize> = self.texts(session).iter().map(|(_, t)| t.matches(needle).count()).filter(|n| *n > 0).collect();
        if counts.is_empty() {
            self.say(format!("\"{needle}\" is in no file of the project, written exactly like that."), Tone::Hint);
            return self.focus_editor(session);
        }
        self.replacing = Some((needle.into(), counts.iter().sum(), counts.len()));
        self.ask(Prompt::ReplaceWith, session)
    }

    /// Changes all files in the editor and saves none, so each can be looked at and undone.
    pub fn replace_everywhere(&mut self, with: &str, session: &mut Session) -> Result<()> {
        let Some((needle, ..)) = self.replacing.take() else { return Ok(()) };
        let here = self.active;
        self.stash(session);
        let (mut count, mut changed, mut left) = (0, 0, Vec::new());
        for (path, text) in self.texts(session) {
            let found = text.matches(&needle).count();
            if found == 0 {
                continue;
            }
            let ix = match self.load(&path) {
                Ok(ix) if !self.buffers[ix].editor.read_only => ix,
                _ => {
                    left.push(self.relative(&path));
                    continue;
                }
            };
            // One edit from the first place to the last, so one Ctrl+Z takes it all back.
            let from = text.find(&needle).expect("counted above");
            let to = text.rfind(&needle).expect("counted above") + needle.len();
            self.next_key += 1;
            let b = &mut self.buffers[ix];
            b.key = self.next_key;
            select(&mut b.editor, from..to);
            b.editor.insert(&text[from..to].replace(&needle, with));
            let dirty = b.editor.value() != b.saved;
            self.edited(ix, dirty);
            (count, changed) = (count + found, changed + 1);
        }
        self.active = here;
        let skipped = if left.is_empty() { String::new() } else { format!(" Not changed: {}.", left.join(", ")) };
        self.say(
            format!("Replaced {count} in {changed} files, not saved yet. F4 shows them, \"Save all\" in Ctrl+P saves them.{skipped}"),
            if left.is_empty() { Tone::Success } else { Tone::Warning },
        );
        self.show(session)?;
        self.focus_editor(session)
    }
}

#[cfg(test)]
mod tests {
    use super::places;

    #[test]
    fn a_line_is_found_in_any_case_with_its_column_in_characters() {
        let found: Vec<_> = places("int a;\n// é LED on\nled led\n", "led").collect();
        assert_eq!(found, [(1, 5, "// é LED on"), (2, 0, "led led")]);
    }
}
