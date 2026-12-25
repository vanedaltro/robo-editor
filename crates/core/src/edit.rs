//! What the desktop canvas and the terminal app share when they edit a circuit.

use crate::board::Board;
use crate::circuit::{Circuit, End};

/// Reads values such as `4.7k`, `1M` or `220`.
pub fn parse_value(text: &str) -> Option<f64> {
    let t = text.trim().replace(',', ".");
    let (number, scale) = match t.chars().last()? {
        'k' | 'K' => (&t[..t.len() - 1], 1e3),
        'M' => (&t[..t.len() - 1], 1e6),
        _ => (&t[..], 1.),
    };
    Some(number.trim().parse::<f64>().ok().filter(|v| v.is_finite())? * scale)
}

pub fn format_value(v: f64) -> String {
    let (n, suffix) = if v >= 1e6 { (v / 1e6, "M") } else if v >= 1e3 { (v / 1e3, "k") } else { (v, "") };
    format!("{}{suffix}", (n * 100.).round() / 100.)
}

/// Earlier and undone versions of a circuit.
#[derive(Default)]
pub struct History {
    undo: Vec<Circuit>,
    redo: Vec<Circuit>,
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub fn remember(&mut self, before: Circuit) {
        self.undo.push(before);
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Swaps `now` with the version before or after it. Returns whether there was one.
    pub fn step(&mut self, back: bool, now: &mut Circuit) -> bool {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(c) = from.pop() else { return false };
        to.push(std::mem::replace(now, c));
        true
    }
}

/// The usual colour for a new wire: black for ground, red for supply.
pub fn wire_color(circuit: &Circuit, from: End, to: End, board: &Board) -> usize {
    let name = |e: End| circuit.part(e.part).map(|p| p.terminal_name(e.terminal, board)).unwrap_or_default();
    let names = [name(from), name(to)];
    let is = |set: &[&str]| names.iter().any(|n| set.contains(&n.as_str()) || (n.len() > 1 && n.starts_with(set[0])));
    if is(&["-", "GND", "BAT-"]) {
        1
    } else if is(&["+", "3V3", "5V", "VCC", "VM", "V+", "BAT+"]) {
        0
    } else {
        2 + circuit.wires.len() % 5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circuit::Kind;

    #[test]
    fn values_read_the_way_people_write_them() {
        for (text, v) in [("220", 220.), ("4.7k", 4700.), ("4,7 k", 4700.), ("1M", 1e6)] {
            assert_eq!(parse_value(text), Some(v), "{text}");
        }
        for bad in ["", "k", "abc", "1e999"] {
            assert_eq!(parse_value(bad), None, "{bad}");
        }
        assert_eq!((format_value(4700.), format_value(220.), format_value(7.4)), ("4.7k".into(), "220".into(), "7.4".into()));
    }

    #[test]
    fn a_new_edit_forgets_what_was_undone() {
        let (mut h, mut c) = (History::default(), Circuit::default());
        let edit = |h: &mut History, c: &mut Circuit| {
            h.remember(c.clone());
            c.add(Kind::Led, 0, 0);
        };
        edit(&mut h, &mut c);
        edit(&mut h, &mut c);
        assert!(h.step(true, &mut c) && c.parts.len() == 1);
        assert!(h.step(false, &mut c) && c.parts.len() == 2);
        assert!(h.step(true, &mut c));
        edit(&mut h, &mut c);
        assert!(!h.can_redo() && !h.step(false, &mut c));
    }
}
