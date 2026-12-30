//! State machines: drawn in the editor, kept in a small text file, and written as C++, C or
//! SystemVerilog.

pub mod check;
pub mod draw;
pub mod edit;
pub mod examples;
pub mod files;
pub mod verilog;
pub mod write;

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const EXTENSION: &str = "fsm";
/// How the files look, for people and assistants.
pub const FORMAT: &str = include_str!("../../../docs/machines.md");
/// Where a transition starts that leaves every state.
pub const ANY: &str = "*";
/// A newer Solder may write another number.
const VERSION: u32 = 1;
/// More than this is a mistake, and would make the editor slow.
const MOST: usize = 300;
/// The events are bits of a number.
pub const MOST_EVENTS: usize = 32;

pub fn is_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == EXTENSION)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "C++")]
    Cpp,
    C,
    /// A module, and so a chip on the breadboard and a part of a schematic.
    SystemVerilog,
}

/// What the outputs of a machine in SystemVerilog depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    /// Only the state.
    #[default]
    Moore,
    /// The state and the inputs.
    Mealy,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub name: String,
    /// The left upper corner of its box. Missing in files that were written by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 2]>,
    /// Code for the moment it begins, for every `update` while it lasts, and for its end.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub enter: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub during: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub exit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// The name of a state, or `*` for every one.
    pub from: String,
    pub to: String,
    /// What all have to be true: this event was sent, this condition holds, and the state lasts
    /// this many milliseconds.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub when: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
    /// Code between the end of one state and the beginning of the other.
    #[serde(default, rename = "do", skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// How far its line is pulled to the side.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bend: i32,
}

fn is_zero(n: &i32) -> bool {
    *n == 0
}

fn is_moore(s: &Style) -> bool {
    *s == Style::Moore
}

/// Clocks in a second. That many a program can give on a pin.
const CLOCK: u32 = 1000;

fn usual_clock() -> u32 {
    CLOCK
}

fn is_usual(n: &u32) -> bool {
    *n == CLOCK
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    solder_machine: u32,
    pub name: String,
    #[serde(default)]
    pub language: Language,
    /// For SystemVerilog: what the outputs depend on, the pins such as `level[7:0]` or
    /// `motor[1:0] = 0`, and the clocks in a second that times are counted with.
    #[serde(default, skip_serializing_if = "is_moore")]
    pub style: Style,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    #[serde(default = "usual_clock", skip_serializing_if = "is_usual")]
    pub clock: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The first state.
    #[serde(default)]
    pub start: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    /// Header files that the code needs, such as `motor.h`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<String>,
    /// Declarations that belong to the machine, such as `int tries = 0;`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub variables: String,
    /// What to do once before the first state, such as `pinMode(4, INPUT_PULLUP);`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub begin: String,
    /// Where the sign for transitions from every state stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub any_at: Option<[i32; 2]>,
    #[serde(default, rename = "state", skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<State>,
    #[serde(default, rename = "transition", skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new("")
    }
}

impl Machine {
    pub fn new(name: &str) -> Self {
        Self {
            solder_machine: VERSION, name: name.into(), language: Language::default(), style: Style::default(), inputs: Vec::new(), outputs: Vec::new(), clock: CLOCK,
            note: String::new(), start: String::new(), events: Vec::new(), includes: Vec::new(), variables: String::new(), begin: String::new(), any_at: None,
            states: Vec::new(), transitions: Vec::new(),
        }
    }

    pub fn from_text(text: &str) -> Result<Self, String> {
        let text = &text.replace("\r\n", "\n");
        let mut m: Self = toml::from_str(text).map_err(|e| {
            let line = e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
            line.map_or_else(|| e.message().to_string(), |l| format!("Line {l}: {}", e.message()))
        })?;
        if m.solder_machine != VERSION {
            return Err(format!("This file needs a newer Solder (its number is {}).", m.solder_machine));
        }
        if m.states.len() > MOST || m.transitions.len() > 4 * MOST {
            return Err(format!("A machine can have up to {MOST} states and {} transitions.", 4 * MOST));
        }
        for s in m.states.iter_mut() {
            // Far away it could not be found, and numbers could overflow.
            s.at = s.at.map(|p| p.map(|n| n.clamp(-100_000, 100_000)));
        }
        m.any_at = m.any_at.map(|p| p.map(|n| n.clamp(-100_000, 100_000)));
        m.transitions.iter_mut().for_each(|t| t.bend = t.bend.clamp(-2_000, 2_000));
        m.arrange(false);
        Ok(m)
    }

    pub fn to_text(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    pub fn state(&self, name: &str) -> Option<&State> {
        self.states.iter().find(|s| s.name == name)
    }

    pub fn state_mut(&mut self, name: &str) -> Option<&mut State> {
        self.states.iter_mut().find(|s| s.name == name)
    }

    /// Whether something leaves every state, so that the sign for it is drawn.
    pub fn has_any(&self) -> bool {
        self.any_at.is_some() || self.transitions.iter().any(|t| t.from == ANY)
    }

    /// Gives states a place: those without one, or `all`. A column for each step from the start.
    pub fn arrange(&mut self, all: bool) {
        if !all && self.states.iter().all(|s| s.at.is_some()) && (self.any_at.is_some() || !self.has_any()) {
            return;
        }
        let mut column: Vec<Option<usize>> = self.states.iter().map(|s| (s.name == self.start).then_some(0)).collect();
        if let (Some(first), true) = (column.first_mut(), !self.states.iter().any(|s| s.name == self.start)) {
            *first = Some(0);
        }
        for step in 0..self.states.len() {
            for t in &self.transitions {
                let ix = |name: &str| self.states.iter().position(|s| s.name == name);
                let from = if t.from == ANY { Some(0) } else { ix(&t.from).and_then(|i| column[i]) };
                if let (Some(to), Some(from)) = (ix(&t.to), from)
                    && from == step
                    && column[to].is_none()
                {
                    column[to] = Some(step + 1);
                }
            }
        }
        let last = column.iter().flatten().max().copied().unwrap_or(0) + 1;
        // Long chains turn back like a line of text.
        const WIDE: usize = 4;
        let mut used = std::collections::HashMap::new();
        let taken: Vec<[i32; 2]> = if all { Vec::new() } else { self.states.iter().filter_map(|s| s.at).collect() };
        for (s, c) in self.states.iter_mut().zip(column) {
            if !all && s.at.is_some() {
                continue;
            }
            let c = c.unwrap_or(last);
            let (band, c) = (c / WIDE, if c / WIDE % 2 == 0 { c % WIDE } else { WIDE - 1 - c % WIDE });
            loop {
                let row: &mut usize = used.entry((band, c)).or_default();
                let at = [c as i32 * 300, band as i32 * 460 + *row as i32 * 170];
                *row += 1;
                if !taken.iter().any(|t| (t[0] - at[0]).abs() < 240 && (t[1] - at[1]).abs() < 130) {
                    s.at = Some(at);
                    break;
                }
            }
        }
        if self.has_any() && (all || self.any_at.is_none()) {
            let top = self.states.iter().filter_map(|s| s.at).map(|a| a[1]).min().unwrap_or(0);
            self.any_at = Some([0, top - 130]);
        }
    }

    /// A name like this one that no state has.
    pub fn free_name(&self, wish: &str) -> String {
        let taken = |n: &str| self.state(n).is_some();
        if !taken(wish) {
            return wish.into();
        }
        let base = wish.trim_end_matches(|c: char| c.is_ascii_digit());
        (2..).map(|n| format!("{base}{n}")).find(|n| !taken(n)).unwrap_or_default()
    }
}

impl Machine {
    /// What stands on the line of a transition. A Mealy machine has its outputs there.
    pub fn line(&self, t: &Transition) -> String {
        let does = t.action.split_whitespace().collect::<Vec<_>>().join(" ");
        if self.language != Language::SystemVerilog || self.style != Style::Mealy || does.is_empty() {
            return t.label();
        }
        let does = does.trim_end_matches(';');
        // The code beside the drawing has the rest.
        let short: String = if does.chars().count() > 28 { does.chars().take(27).chain(['…']).collect() } else { does.into() };
        format!("{} / {short}", t.label()).trim_start().into()
    }
}

impl Transition {
    /// What makes it happen, as the drawing says it.
    pub fn label(&self) -> String {
        let mut out = self.event.clone();
        let mut add = |text: String| {
            if !out.is_empty() {
                out.push(' ');
            }
            out += &text;
        };
        if !self.when.trim().is_empty() {
            add(format!("[{}]", self.when.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
        if !self.after.trim().is_empty() {
            let after = self.after.trim();
            add(match after.parse::<u64>() {
                Ok(ms) if ms >= 1000 && ms % 100 == 0 => format!("after {} s", ms as f64 / 1000.),
                Ok(ms) => format!("after {ms} ms"),
                Err(_) => format!("after {after}"),
            });
        }
        out
    }
}

/// `DoorOpen`, `doorOpen` and `door open` as `door_open`.
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            continue;
        }
        let before = i.checked_sub(1).map(|p| chars[p]);
        let next_is_small = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
        if c.is_ascii_uppercase() && before.is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || (b.is_ascii_uppercase() && next_is_small)) && !out.ends_with('_') {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out.trim_end_matches('_').into()
}

/// Text that someone typed as a name for code: `door open` becomes `DoorOpen`.
pub fn tidy_name(text: &str) -> String {
    let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty());
    let mut out: String = words.map(|w| w[..1].to_ascii_uppercase() + &w[1..]).collect();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'S');
    }
    out
}

#[cfg(test)]
mod tests;
