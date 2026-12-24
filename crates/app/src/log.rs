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
}

const CAPACITY: usize = 5000;

impl Log {
    pub fn new() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(200.));
        list.set_follow_mode(FollowMode::Tail);
        Self { lines: Vec::new(), list }
    }

    pub fn push(&mut self, text: impl Into<SharedString>, tone: Tone) {
        if self.lines.len() >= CAPACITY {
            let drop = CAPACITY / 5;
            self.lines.drain(..drop);
            self.list.splice(0..drop, 0);
        }
        let n = self.lines.len();
        self.lines.push((text.into(), tone));
        self.list.splice(n..n, 1);
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|(l, _)| l.as_ref()).collect::<Vec<_>>().join("\n")
    }
}
