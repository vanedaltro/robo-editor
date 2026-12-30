//! Changing a machine, step by step, with undo. Shared by the apps.

use super::check::name_error;
use super::draw::Item;
use super::{ANY, Machine, State, Transition};
use std::collections::BTreeSet;

const STEPS: usize = 200;

#[derive(Clone, Default)]
pub struct Editor {
    machine: Machine,
    pub selected: BTreeSet<Item>,
    undo: Vec<(Machine, BTreeSet<Item>)>,
    redo: Vec<(Machine, BTreeSet<Item>)>,
    /// What the last change was about. The next one of the same kind belongs to it.
    going: String,
}

impl Editor {
    pub fn new(machine: Machine) -> Self {
        Self { machine, ..Self::default() }
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Changes something as one step. Steps with the same `about` that follow each other are
    /// one for undo, such as the letters of a word. An empty one always stands alone.
    pub fn change(&mut self, about: &str, work: impl FnOnce(&mut Machine)) -> bool {
        let before = self.machine.clone();
        work(&mut self.machine);
        if self.machine == before {
            return false;
        }
        if about.is_empty() || self.going != about {
            self.undo.push((before, self.selected.clone()));
            if self.undo.len() > STEPS {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.going = about.into();
        true
    }

    /// The next change is a step of its own.
    pub fn rest(&mut self) {
        self.going.clear();
    }

    fn swap(&mut self, back: bool) -> bool {
        self.rest();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((machine, selected)) = from.pop() else { return false };
        to.push((std::mem::replace(&mut self.machine, machine), std::mem::replace(&mut self.selected, selected)));
        self.keep_selection();
        true
    }

    pub fn undo(&mut self) -> bool {
        self.swap(true)
    }

    pub fn redo(&mut self) -> bool {
        self.swap(false)
    }

    pub fn can(&self) -> (bool, bool) {
        (!self.undo.is_empty(), !self.redo.is_empty())
    }

    /// Takes a machine from outside, such as the file on disk, as one step.
    pub fn replace(&mut self, machine: Machine) {
        self.change("", |m| *m = machine);
        self.keep_selection();
    }

    fn keep_selection(&mut self) {
        let m = &self.machine;
        self.selected.retain(|i| match i {
            Item::State(n) => m.state(n).is_some(),
            Item::Any => m.has_any(),
            Item::Transition(ix) => *ix < m.transitions.len(),
        });
    }

    pub fn select(&mut self, item: Option<Item>, more: bool) {
        self.rest();
        if !more {
            self.selected.clear();
        }
        if let Some(i) = item
            && !self.selected.remove(&i)
        {
            self.selected.insert(i);
        }
    }

    /// The only thing that is selected.
    pub fn single(&self) -> Option<&Item> {
        self.selected.first().filter(|_| self.selected.len() == 1)
    }

    // ---- States ----

    pub fn add_state(&mut self, at: [i32; 2], wish: &str) -> String {
        let name = self.machine.free_name(wish);
        self.change("", |m| {
            if m.states.is_empty() {
                m.start = name.clone();
            }
            m.states.push(State { name: name.clone(), at: Some(at), ..State::default() });
        });
        self.selected = BTreeSet::from([Item::State(name.clone())]);
        name
    }

    pub fn rename_state(&mut self, old: &str, new: &str) -> Result<(), String> {
        if old == new {
            return Ok(());
        }
        if let Some(why) = name_error(self.machine(), new) {
            return Err(why);
        }
        if self.machine.state(new).is_some() {
            return Err(format!("There is already a state {new}."));
        }
        // A name that is typed comes letter by letter and is one step.
        let which = self.machine.states.iter().position(|s| s.name == old);
        self.change(&format!("rename {which:?}"), |m| {
            m.states.iter_mut().filter(|s| s.name == old).for_each(|s| s.name = new.into());
            m.transitions.iter_mut().flat_map(|t| [&mut t.from, &mut t.to]).filter(|n| *n == old).for_each(|n| *n = new.into());
            if m.start == old {
                m.start = new.into();
            }
            // The code of the machine may name it.
            let (a, b) = names(m, old, new, false);
            replace_in_code(m, &a, &b);
        });
        if self.selected.remove(&Item::State(old.into())) {
            self.selected.insert(Item::State(new.into()));
        }
        Ok(())
    }

    /// Moves what is selected. One step until [`Self::rest`].
    pub fn move_selected(&mut self, by: [i32; 2]) {
        let selected = self.selected.clone();
        self.change("move", |m| {
            for s in m.states.iter_mut().filter(|s| selected.contains(&Item::State(s.name.clone()))) {
                s.at = s.at.map(|a| [a[0] + by[0], a[1] + by[1]]);
            }
            if selected.contains(&Item::Any) {
                m.any_at = m.any_at.map(|a| [a[0] + by[0], a[1] + by[1]]);
            }
        });
    }

    // ---- Transitions ----

    /// A new transition, selected. `None` if there is nothing at an end.
    pub fn connect(&mut self, from: &str, to: &str) -> Option<usize> {
        if self.machine.state(to).is_none() || from != ANY && self.machine.state(from).is_none() {
            return None;
        }
        self.change("", |m| {
            m.transitions.push(Transition { from: from.into(), to: to.into(), ..Transition::default() });
            m.arrange(false);
        });
        let ix = self.machine.transitions.len() - 1;
        self.selected = BTreeSet::from([Item::Transition(ix)]);
        Some(ix)
    }

    /// Lets a transition be tried earlier or later than the others of its state.
    pub fn reorder(&mut self, ix: usize, earlier: bool) -> bool {
        let t = &self.machine.transitions;
        let Some(from) = t.get(ix).map(|t| t.from.clone()) else { return false };
        let same = |i: &usize| t[*i].from == from;
        let other = if earlier { (0..ix).rev().find(same) } else { (ix + 1..t.len()).find(same) };
        let Some(other) = other else { return false };
        self.change("", |m| m.transitions.swap(ix, other));
        self.selected = BTreeSet::from([Item::Transition(other)]);
        true
    }

    /// The place of a transition among those of its state, from 1, and how many there are.
    pub fn rank(&self, ix: usize) -> Option<(usize, usize)> {
        let t = &self.machine.transitions;
        let from = &t.get(ix)?.from;
        Some((t[..=ix].iter().filter(|t| t.from == *from).count(), t.iter().filter(|t| t.from == *from).count()))
    }

    pub fn remove_selected(&mut self) -> bool {
        let selected = std::mem::take(&mut self.selected);
        let state = |n: &str| selected.contains(&Item::State(n.into()));
        self.change("", |m| {
            let any = selected.contains(&Item::Any);
            let mut ix = 0;
            m.transitions.retain(|t| {
                ix += 1;
                !(selected.contains(&Item::Transition(ix - 1)) || state(&t.from) || state(&t.to) || any && t.from == ANY)
            });
            m.states.retain(|s| !state(&s.name));
            if any {
                m.any_at = None;
            }
            if m.state(&m.start).is_none() {
                m.start = m.states.first().map(|s| s.name.clone()).unwrap_or_default();
            }
        })
    }

    // ---- Events ----

    pub fn add_event(&mut self, name: &str) -> Result<(), String> {
        if let Some(why) = name_error(self.machine(), name) {
            return Err(why);
        }
        if self.machine.events.iter().any(|e| e == name) {
            return Err(format!("There is already an event {name}."));
        }
        if self.machine.events.len() == super::MOST_EVENTS {
            return Err(format!("There can be up to {} events.", super::MOST_EVENTS));
        }
        self.change("", |m| m.events.push(name.into()));
        Ok(())
    }

    pub fn rename_event(&mut self, old: &str, new: &str) -> Result<(), String> {
        if old == new {
            return Ok(());
        }
        if let Some(why) = name_error(self.machine(), new) {
            return Err(why);
        }
        if self.machine.events.iter().any(|e| e == new) {
            return Err(format!("There is already an event {new}."));
        }
        self.change("", |m| {
            m.events.iter_mut().filter(|e| *e == old).for_each(|e| *e = new.into());
            m.transitions.iter_mut().filter(|t| t.event == old).for_each(|t| t.event = new.into());
            let (a, b) = names(m, old, new, true);
            replace_in_code(m, &a, &b);
        });
        Ok(())
    }

    /// Transitions that waited for it wait for nothing then, so they go too.
    pub fn remove_event(&mut self, name: &str) {
        self.change("", |m| {
            m.events.retain(|e| e != name);
            m.transitions.retain(|t| t.event != name);
        });
        self.selected.retain(|i| !matches!(i, Item::Transition(_)));
    }
}

/// How the code of the machine calls a state or an event, before and after.
fn names(m: &Machine, old: &str, new: &str, event: bool) -> (String, String) {
    match (m.language, event) {
        (super::Language::Cpp, false) => (format!("State::{old}"), format!("State::{new}")),
        (super::Language::Cpp, true) => (format!("Event::{old}"), format!("Event::{new}")),
        (super::Language::SystemVerilog, false) => (old.into(), new.into()),
        (super::Language::SystemVerilog, true) => (format!("{}_rises", super::snake(old)), format!("{}_rises", super::snake(new))),
        (super::Language::C, _) => {
            let high = super::write::file_name(m).to_uppercase();
            let of = |n: &str| format!("{high}_{}{}", if event { "EVENT_" } else { "" }, super::write::constant(n));
            (of(old), of(new))
        }
    }
}

fn replace_in_code(m: &mut Machine, old: &str, new: &str) {
    let put = |text: &mut String| {
        let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(old) {
            let after = &rest[at + old.len()..];
            out += &rest[..at];
            let whole = !word(out.chars().next_back()) && !word(after.chars().next());
            out += if whole { new } else { old };
            rest = after;
        }
        *text = out + rest;
    };
    m.states.iter_mut().flat_map(|s| [&mut s.enter, &mut s.during, &mut s.exit]).for_each(put);
    m.transitions.iter_mut().flat_map(|t| [&mut t.when, &mut t.after, &mut t.action]).for_each(put);
}
