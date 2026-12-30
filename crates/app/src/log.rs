//! A capped, append-only log that follows its tail.

use gpui::{FollowMode, ListAlignment, ListState, SharedString, px};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Command,
    Sent,
    Success,
    Warning,
    Error,
    /// Plain-language help for the line above.
    Hint,
}

pub struct Log {
    pub lines: Vec<(SharedString, Tone)>,
    pub list: ListState,
    /// Where the last run began, also after its first lines were dropped.
    pub begun: usize,
}

const CAPACITY: usize = 5000;

impl Log {
    pub fn new() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(200.));
        list.set_follow_mode(FollowMode::Tail);
        Self { lines: Vec::new(), list, begun: 0 }
    }

    /// Whole texts, read from their first line.
    pub fn from_top() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(200.));
        Self { lines: Vec::new(), list, begun: 0 }
    }

    pub fn push(&mut self, text: impl Into<SharedString>, tone: Tone) {
        if self.lines.len() >= CAPACITY {
            let drop = CAPACITY / 5;
            self.lines.drain(..drop);
            self.list.splice(0..drop, 0);
            self.begun = self.begun.saturating_sub(drop);
        }
        let n = self.lines.len();
        self.lines.push((text.into(), tone));
        self.list.splice(n..n, 1);
    }

    /// Marks that the lines after this one belong to a new run.
    pub fn begin(&mut self, text: impl Into<SharedString>) {
        self.push(text, Tone::Success);
        self.begun = self.lines.len();
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.begun = 0;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|(l, _)| l.as_ref()).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_a_run_are_known_after_the_oldest_are_gone() {
        let mut log = Log::new();
        log.push("from a real board", Tone::Plain);
        log.begin("Simulation started.");
        log.push("0", Tone::Plain);
        assert_eq!(log.lines[log.begun].0.as_ref(), "0");
        (1..=CAPACITY).for_each(|i| log.push(i.to_string(), Tone::Plain));
        assert!(log.begun == 0 && log.lines[0].0.as_ref() != "0");
        log.begin("Simulation started.");
        assert_eq!(log.begun, log.lines.len());
        log.clear();
        assert_eq!(log.begun, 0);
    }
}
