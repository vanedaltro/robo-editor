//! Mounting a circuit on the breadboard by name: `led5.A`, `board.GPIO4`, `a12`.

use super::{Change, Session, listed, number};
use crate::board::Board;
use crate::own::{self, Own};
use crate::circuit::{Circuit, End, HOLE_ROWS, Kind, Nets, Part, Value as Range, WIRE_COLORS};
use crate::edit::{format_value, parse_value, wire_color};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const COLORS: [&str; WIRE_COLORS.len()] = ["red", "black", "yellow", "blue", "green", "orange", "violet"];
/// Where a hole's row sits in `HOLE_ROWS`.
const ROWS: [&str; 14] = ["top+", "top-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "bottom+", "bottom-"];

fn slug(kind: Kind) -> String {
    if let Kind::Own(own) = kind {
        return own.id.clone();
    }
    serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(Into::into)).unwrap_or_default()
}

/// The name of a part in every tool. The number keeps it the same for good.
pub fn label(p: &Part) -> String {
    match p.kind {
        Kind::Board => "board".into(),
        Kind::Breadboard | Kind::LongBreadboard => format!("breadboard{}", p.id),
        k => format!("{}{}", slug(k), p.id),
    }
}

fn hole_name(t: usize) -> String {
    format!("{}{}", ROWS[t % ROWS.len()], t / ROWS.len() + 1)
}

pub fn end_name(c: &Circuit, e: End, board: &Board) -> String {
    let Some(p) = c.part(e.part) else { return "?".into() };
    if p.kind.columns().is_none() {
        return format!("{}.{}", label(p), p.terminal_name(e.terminal, board));
    }
    let only = c.parts.iter().filter(|p| p.kind.columns().is_some()).count() == 1;
    if only { hole_name(e.terminal) } else { format!("{}.{}", label(p), hole_name(e.terminal)) }
}

/// A circuit being worked on, with the names given to new parts.
struct Work<'a> {
    c: Circuit,
    board: &'a Board,
    /// The parts from the project's own files.
    own: Vec<Own>,
    names: HashMap<String, u32>,
}

impl Work<'_> {
    fn part(&self, name: &str) -> Result<&Part> {
        let by_name = self.names.get(name).and_then(|id| self.c.part(*id));
        by_name.or_else(|| self.c.parts.iter().find(|p| label(p).eq_ignore_ascii_case(name))).with_context(|| {
            let known: Vec<String> = self.c.parts.iter().map(label).collect();
            format!("There is no part called {name}. The circuit has: {}.", known.join(", "))
        })
    }

    fn breadboards(&self) -> Vec<&Part> {
        self.c.parts.iter().filter(|p| p.kind.columns().is_some()).collect()
    }

    /// Reads `led5.A`, `board.GPIO4`, `a12` or `breadboard1.a12`.
    fn end(&self, name: &str) -> Result<End> {
        let (part, terminal) = match name.split_once('.') {
            Some((p, t)) => (self.part(p)?, t),
            None => match self.breadboards()[..] {
                [one] => (one, name),
                [] => bail!("{name} names a hole, but there is no breadboard."),
                _ => bail!("There are several breadboards. Write breadboard1.{name}, with the right number."),
            },
        };
        let terminal = terminal.trim();
        if let Some(columns) = part.kind.columns() {
            let hole = terminal.to_lowercase();
            let found = ROWS.iter().position(|r| hole.strip_prefix(r).is_some_and(|n| n.parse::<usize>().is_ok()));
            let column = found.and_then(|r| hole[ROWS[r].len()..].parse::<usize>().ok());
            let (Some(row), Some(column)) = (found, column.filter(|n| (1..=columns as usize).contains(n))) else {
                let hint = if name.contains('.') { "" } else { " For a leg of a part, write part.terminal." };
                bail!("{name} is not a hole. Holes are a1 to j{columns}, and top+1, top-1, bottom+1 or bottom-1 on the rails.{hint}");
            };
            return Ok(End { part: part.id, terminal: (column - 1) * HOLE_ROWS.len() + row });
        }
        let gpio = terminal.trim_start_matches("GPIO").trim_start_matches("IO");
        let numbered = (part.kind == Kind::Board && gpio.parse::<u8>().is_ok()).then(|| self.board.pin(gpio.parse().unwrap_or(0)));
        let all: Vec<String> = (0..part.terminal_count(self.board)).map(|t| part.terminal_name(t, self.board)).collect();
        let found = part.terminal(numbered.as_deref().unwrap_or(terminal), self.board)
            .or_else(|| all.iter().position(|n| n.eq_ignore_ascii_case(terminal)));
        let Some(terminal) = found else {
            let mut known = all.clone();
            known.sort();
            known.dedup();
            bail!("{} has no terminal {terminal}. It has: {}.", label(part), known.join(", "));
        };
        Ok(End { part: part.id, terminal })
    }

    fn show(&self, e: End) -> String {
        end_name(&self.c, e, self.board)
    }

    /// What sits in a hole: a leg or the end of a wire.
    fn holder(&self, hole: End, except: Option<u32>) -> Option<String> {
        let at = self.c.end_position(hole, self.board)?;
        let leg = self.c.parts.iter().filter(|p| p.kind.columns().is_none() && Some(p.id) != except).find_map(|p| {
            (0..p.terminal_count(self.board)).find(|t| p.position(*t, self.board) == at).map(|terminal| End { part: p.id, terminal })
        });
        let wire = || self.c.wires.iter().find(|w| w.a == hole || w.b == hole).map(|w| format!("wire{}", w.id));
        leg.map(|e| self.show(e)).or_else(wire)
    }

    fn hole_at(&self, at: (i32, i32)) -> Option<End> {
        self.breadboards().into_iter().rev().find_map(|p| {
            (0..p.terminal_count(self.board)).find(|t| p.position(*t, self.board) == at).map(|terminal| End { part: p.id, terminal })
        })
    }

    /// Holes under the board cannot be reached.
    fn covered(&self, (x, y): (i32, i32)) -> bool {
        self.c.board_part().is_some_and(|b| {
            let (l, t, r, bottom) = b.bounds(self.board);
            (l..=r).contains(&(x as f32)) && (t..=bottom).contains(&(y as f32))
        })
    }

    /// A free hole joined to this one by the breadboard itself, the nearest first.
    fn free_beside(&self, hole: End) -> Option<End> {
        let row = hole.terminal % HOLE_ROWS.len();
        let (column, n) = (hole.terminal / HOLE_ROWS.len(), HOLE_ROWS.len());
        let same: Vec<usize> = match row {
            0 | 1 | 12 | 13 => (0..self.c.part(hole.part)?.terminal_count(self.board) / n).map(|c| c * n + row).collect(),
            2..=6 => (2..=6).map(|r| column * n + r).collect(),
            _ => (7..=11).map(|r| column * n + r).collect(),
        };
        let mut free: Vec<End> = same.into_iter().map(|terminal| End { part: hole.part, terminal })
            .filter(|e| self.holder(*e, None).is_none() && self.c.end_position(*e, self.board).is_some_and(|p| !self.covered(p)))
            .collect();
        free.sort_by_key(|e| e.terminal.abs_diff(hole.terminal));
        free.first().copied()
    }

    /// Where the end of a wire goes: as on a real breadboard, one hole holds one thing.
    fn plug(&self, e: End) -> Result<End> {
        let part = self.c.part(e.part).context("no such part")?;
        if part.kind.columns().is_some() {
            let at = part.position(e.terminal, self.board);
            let taken = self.holder(e, None).or_else(|| self.covered(at).then(|| "the board above it".into()));
            if let Some(by) = taken {
                let instead = self.free_beside(e).map_or("That strip is full.".into(), |f| format!("{} is free and joined to it.", self.show(f)));
                bail!("{} is taken by {by}. {instead}", self.show(e));
            }
            return Ok(e);
        }
        let hole = self.hole_at(part.position(e.terminal, self.board));
        Ok(hole.and_then(|h| self.free_beside(h)).unwrap_or(e))
    }

    /// Where the legs of a part ended up, or why it cannot be there. `came` are
    /// the parts that a breadboard brought along.
    fn fit(&self, id: u32, came: &[u32]) -> Result<String> {
        let p = self.c.part(id).context("no such part")?;
        if p.kind.columns().is_some() {
            let over = self.overlaps(id).into_iter().find(|q| q.kind.columns().is_some() || q.kind == Kind::Board && !came.contains(&q.id));
            if let Some(q) = over {
                bail!("The breadboard would lie over {}. Choose another place.", label(q));
            }
            let caught: Vec<String> = self.c.carried(id, self.board).into_iter().filter(|o| *o != id && !came.contains(o)).filter_map(|o| self.c.part(o).map(label)).collect();
            let caught = if caught.is_empty() { String::new() } else { format!(". Its holes now hold legs of {}", caught.join(", ")) };
            return Ok(format!("at x={}, y={}{caught}", p.x, p.y));
        }
        let legs: Vec<(String, (i32, i32), Option<End>)> = (0..p.terminal_count(self.board)).map(|t| {
            let at = p.position(t, self.board);
            (p.terminal_name(t, self.board), at, self.hole_at(at))
        }).collect();
        for (name, at, hole) in &legs {
            let other = self.c.parts.iter().filter(|q| q.id != id && q.kind.columns().is_none()).find_map(|q| {
                (0..q.terminal_count(self.board)).find(|t| q.position(*t, self.board) == *at).map(|terminal| End { part: q.id, terminal })
            });
            let taken = other.map(|e| self.show(e)).or_else(|| self.holder((*hole)?, Some(id)));
            if let Some(by) = taken {
                bail!("Leg {name} would go where {by} is. Choose another place.");
            }
            if p.kind != Kind::Board && hole.is_some() && self.covered(*at) {
                bail!("Leg {name} would go under the board. Choose another place.");
            }
        }
        let plugged = legs.iter().filter(|l| l.2.is_some()).count();
        if plugged == 0 {
            return Ok(format!("beside the breadboard at x={}, y={}", p.x, p.y));
        }
        if let Some((name, ..)) = legs.iter().find(|l| l.2.is_none()) {
            bail!("Leg {name} would miss the holes while others are in them. Move or turn the part.");
        }
        // Only the breadboard's own strips count here; wires are the user's doing.
        let bare = Circuit { wires: Vec::new(), parts: self.c.parts.iter().filter(|p| p.kind.columns().is_some()).cloned().collect(), ..Circuit::default() };
        let nets = bare.nets(self.board);
        let mut strips: HashMap<usize, &str> = HashMap::new();
        for (name, _, hole) in &legs {
            let Some(h) = hole else { continue };
            if let Some(other) = strips.insert(nets.of(h.part, h.terminal), name).filter(|o| o != name) {
                bail!("Legs {other} and {name} would share one strip, which joins them. Turn or move the part.");
            }
        }
        let mut text = legs.iter().filter_map(|l| Some(format!("{} in {}", l.0, self.show(l.2?)))).collect::<Vec<_>>().join(", ");
        let over = self.overlaps(id);
        if !over.is_empty() {
            text += &format!(" (drawn over {}, which hides it on the canvas)", over.into_iter().map(label).collect::<Vec<_>>().join(" and "));
        }
        Ok(text)
    }

    /// Parts whose outline crosses this one's. Breadboards are meant to be under parts.
    fn overlaps(&self, id: u32) -> Vec<&Part> {
        let Some(p) = self.c.part(id) else { return Vec::new() };
        let a = p.bounds(self.board);
        self.c.parts.iter().filter(|q| q.id != id && (q.kind.columns().is_none() || p.kind.columns().is_some())).filter(|q| {
            let b = q.bounds(self.board);
            a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
        }).collect()
    }

    /// Moves a part to the first free place right of or below everything else.
    fn set_aside(&mut self, id: u32) {
        // Legs stick out of the body of some parts.
        let outline = |p: &Part| {
            (0..p.terminal_count(self.board)).map(|t| p.position(t, self.board)).fold(p.bounds(self.board), |o, (x, y)| {
                let (x, y) = (x as f32, y as f32);
                (o.0.min(x), o.1.min(y), o.2.max(x), o.3.max(y))
            })
        };
        let Some(mut p) = self.c.part(id).cloned() else { return };
        let others: Vec<_> = self.c.parts.iter().filter(|q| q.id != id).map(outline).collect();
        for (y, x) in (0..24).flat_map(|r| (0..14).map(move |c| (8 + r * 5, 36 + c * 8))) {
            (p.x, p.y) = (x, y);
            let a = outline(&p);
            if others.iter().all(|b| a.0 >= b.2 + 1. || b.0 >= a.2 + 1. || a.1 >= b.3 + 1. || b.1 >= a.3 + 1.) {
                break;
            }
        }
        if let Some(place) = self.c.part_mut(id) {
            *place = p;
        }
    }

    fn place(&mut self, id: u32, s: &Value) -> Result<()> {
        let at = match (s["at"].as_str(), s["x"].as_i64(), s["y"].as_i64()) {
            (Some(hole), ..) => {
                let e = self.end(hole)?;
                if self.c.part(e.part).is_none_or(|p| p.kind.columns().is_none()) {
                    bail!("at takes a breadboard hole, such as a12.");
                }
                self.c.end_position(e, self.board)
            }
            (_, Some(x), Some(y)) => Some((x as i32, y as i32)),
            (_, None, None) => None,
            _ => bail!("x and y go together."),
        };
        if let (Some((x, y)), Some(p)) = (at, self.c.part_mut(id)) {
            (p.x, p.y) = (x, y);
        }
        if let (Some(turns), Some(p)) = (s["turns"].as_u64(), self.c.part_mut(id)) {
            p.turns = turns as u8;
        }
        Ok(())
    }

    fn set(&mut self, id: u32, s: &Value) -> Result<Vec<String>> {
        let mut done = Vec::new();
        let p = self.c.part_mut(id).context("no such part")?;
        let spec = p.kind.spec();
        if let Some(name) = s["model"].as_str() {
            let hit = spec.models.iter().position(|m| m.name.eq_ignore_ascii_case(name))
                .or_else(|| spec.models.iter().position(|m| m.name.to_lowercase().contains(&name.to_lowercase())));
            let Some(i) = hit else {
                let known: Vec<&str> = spec.models.iter().map(|m| m.name).collect();
                bail!("There is no {name} model of {}. {}", spec.name, if known.is_empty() { "It has only one.".into() } else { format!("Choose from: {}.", known.join(", ")) });
            };
            p.model = i;
            done.push(spec.models[i].name.to_string());
        }
        let value = match &s["value"] {
            Value::Null => return Ok(done),
            Value::String(t) => parse_value(t).with_context(|| format!("{t} is not a value. Write it like 220 or 4.7k, without a unit."))?,
            v => v.as_f64().unwrap_or(0.),
        };
        let dials: Vec<Range> = p.dials().iter().map(|d| d.0).collect();
        let (range, dial) = match s["setting"].as_str() {
            Some(name) => match dials.iter().position(|d| d.label.eq_ignore_ascii_case(name)) {
                Some(i) => (dials[i], Some(i)),
                None if spec.value.is_some_and(|v| v.label.eq_ignore_ascii_case(name)) => (spec.value.unwrap(), None),
                None => bail!("{} has no setting {name}. It has: {}.", label(p), settings(p.kind).join(", ")),
            },
            None => (spec.value.with_context(|| format!("{} has no value to set.", spec.name))?, None),
        };
        if !(range.min..=range.max).contains(&value) {
            bail!("{} goes from {} to {} {}.", range.label, format_value(range.min), format_value(range.max), range.unit);
        }
        match dial {
            Some(i) => p.set_dial(i, value),
            None => p.value = value,
        }
        done.push(format!("{} {} {}", range.label, format_value(value), range.unit));
        Ok(done)
    }

    /// Does one step and says what it did, also what it joined by the way.
    fn step(&mut self, s: &Value) -> Result<String> {
        let before = matches!(s["do"].as_str(), Some("add" | "move")).then(|| self.c.clone());
        let done = self.carry_out(s)?;
        let Some(before) = before else { return Ok(done) };
        let (old, new) = (joints(&before, self.board), joints(&self.c, self.board));
        // The legs of a new part are described where it is added.
        let legs = legs(&before, self.board);
        let joined = grouped(new.into_iter().filter(|p| !old.contains(p) && legs.contains(&p.0) && legs.contains(&p.1)).collect());
        Ok(if joined.is_empty() { done } else { format!("{done}. This joins {}", joined.join("; ")) })
    }

    fn carry_out(&mut self, s: &Value) -> Result<String> {
        let text = |k: &str| s[k].as_str().with_context(|| format!("{k} is missing"));
        match text("do")? {
            "add" => {
                let kind = kind(text("kind")?, &self.own)?;
                if kind == Kind::Board {
                    bail!("The circuit has its board already.");
                }
                let id = self.c.add(kind, 0, 0);
                if let Some(name) = s["as"].as_str() {
                    // A person reads it in a question, where it must not pass for Solder's words.
                    if name.is_empty() || name.len() > 32 || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
                        bail!("A name takes up to 32 letters, digits, - and _.");
                    }
                    if self.names.contains_key(name) || self.c.parts.iter().any(|p| p.id != id && label(p) == name) {
                        bail!("{name} is taken. Choose another name.");
                    }
                    self.names.insert(name.into(), id);
                }
                self.place(id, s)?;
                if s["at"].is_null() && s["x"].is_null() {
                    self.set_aside(id);
                }
                let set = self.set(id, s)?;
                let fit = self.fit(id, &[])?;
                let p = self.c.part(id).context("no such part")?;
                let name = s["as"].as_str().map(|n| format!(" (\"{n}\")")).unwrap_or_default();
                Ok(format!("Add {}{name}: {}{}, {fit}", label(p), kind.spec().name, if set.is_empty() { String::new() } else { format!(", {}", set.join(", ")) }))
            }
            "move" => {
                let id = self.part(text("part")?)?.id;
                let before = self.c.part(id).map(|p| (p.x, p.y)).unwrap_or_default();
                let carried = self.c.carried(id, self.board);
                self.place(id, s)?;
                if carried.len() > 1 {
                    if s["turns"].as_u64().is_some_and(|t| t > 0) {
                        bail!("A breadboard with parts in it cannot be turned.");
                    }
                    let (x, y) = self.c.part(id).map(|p| (p.x - before.0, p.y - before.1)).unwrap_or_default();
                    for other in carried.iter().filter(|o| **o != id) {
                        if let Some(p) = self.c.part_mut(*other) {
                            (p.x, p.y) = (p.x + x, p.y + y);
                        }
                    }
                }
                let with: Vec<String> = carried.iter().filter(|o| **o != id).filter_map(|o| self.c.part(*o).map(label)).collect();
                let with = if with.is_empty() { String::new() } else { format!(" with {}", with.join(", ")) };
                Ok(format!("Move {}{with}: {}", label(self.part(text("part")?)?), self.fit(id, &carried)?))
            }
            "set" => {
                let id = self.part(text("part")?)?.id;
                let done = self.set(id, s)?;
                if done.is_empty() {
                    bail!("Give a value or a model to set.");
                }
                Ok(format!("Set {}: {}", label(self.part(text("part")?)?), done.join(", ")))
            }
            "remove" => {
                let p = self.part(text("part")?)?;
                let (id, name) = (p.id, label(p));
                if p.kind == Kind::Board {
                    bail!("The board cannot be removed.");
                }
                if self.c.carried(id, self.board).len() > 1 {
                    bail!("{name} has parts plugged in. Move or remove them first.");
                }
                let wires = self.c.wires.iter().filter(|w| w.a.part == id || w.b.part == id).count();
                self.c.remove(id);
                Ok(format!("Remove {name}{}", if wires > 0 { format!(" and its {wires} wires") } else { String::new() }))
            }
            "wire" => {
                let (from, to) = (self.end(text("from")?)?, self.end(text("to")?)?);
                let nets = self.c.nets(self.board);
                if nets.of(from.part, from.terminal) == nets.of(to.part, to.terminal) {
                    return Ok(format!("{} and {} are joined already, so no wire was added", self.show(from), self.show(to)));
                }
                let color = match s["color"].as_str() {
                    Some(name) => COLORS.iter().position(|c| *c == name).unwrap_or(0),
                    None => wire_color(&self.c, from, to, self.board),
                };
                let a = self.plug(from)?;
                let b = self.plug(to)?;
                self.c.connect(a, b, color);
                let id = self.c.wires.last().map_or(0, |w| w.id);
                let place = |e: End, plugged: End| if e == plugged { self.show(e) } else { format!("{} (in {})", self.show(e), self.show(plugged)) };
                Ok(format!("Add wire{id}: {} to {}, {}", place(from, a), place(to, b), COLORS[color]))
            }
            "unwire" => {
                let ids: Vec<u32> = if let Some(w) = s["wire"].as_str() {
                    let id = w.trim_start_matches("wire").parse::<u32>().ok();
                    self.c.wires.iter().filter(|x| Some(x.id) == id).map(|x| x.id).collect()
                } else {
                    // A wire sits beside a leg, in its strip, so compare strips.
                    let bare = Circuit { wires: Vec::new(), ..self.c.clone() }.nets(self.board);
                    let net = |e: End| bare.of(e.part, e.terminal);
                    let (a, b) = (net(self.end(text("from")?)?), net(self.end(text("to")?)?));
                    self.c.wires.iter().filter(|w| (net(w.a), net(w.b)) == (a, b) || (net(w.a), net(w.b)) == (b, a)).map(|w| w.id).collect()
                };
                if ids.is_empty() {
                    bail!("There is no such wire. read_circuit lists the wires.");
                }
                ids.iter().for_each(|id| self.c.remove(*id));
                Ok(format!("Remove {}", ids.iter().map(|id| format!("wire{id}")).collect::<Vec<_>>().join(", ")))
            }
            other => bail!("There is no step called {other}."),
        }
    }
}

/// The names of all legs.
fn legs(c: &Circuit, board: &Board) -> BTreeSet<String> {
    c.parts.iter().filter(|p| p.kind.columns().is_none())
        .flat_map(|p| (0..p.terminal_count(board)).map(|terminal| end_name(c, End { part: p.id, terminal }, board)).collect::<Vec<_>>()).collect()
}

/// Every two legs that are joined, by name.
fn joints(c: &Circuit, board: &Board) -> BTreeSet<(String, String)> {
    let nets = c.nets(board);
    let mut groups: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
        for terminal in 0..p.terminal_count(board) {
            groups.entry(nets.of(p.id, terminal)).or_default().insert(end_name(c, End { part: p.id, terminal }, board));
        }
    }
    groups.values().flat_map(|g| g.iter().enumerate().flat_map(|(i, a)| g.iter().skip(i + 1).map(|b| (a.clone(), b.clone())))).collect()
}

/// Pairs in few words, each of them once: `led4.A and resistor3.2, board.GPIO2`.
fn grouped(mut pairs: BTreeSet<(String, String)>) -> Vec<String> {
    let mut out = Vec::new();
    while !pairs.is_empty() {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        pairs.iter().flat_map(|p| [&p.0, &p.1]).for_each(|n| *count.entry(n).or_default() += 1);
        let most = count.into_iter().max_by_key(|c| c.1).map(|c| c.0.to_string()).unwrap_or_default();
        let others: Vec<String> = pairs.iter().filter_map(|(a, b)| if *a == most { Some(b.clone()) } else { (*b == most).then(|| a.clone()) }).collect();
        out.push(format!("{most} and {}", others.join(", ")));
        pairs.retain(|(a, b)| *a != most && *b != most);
    }
    out
}

/// Ends of wires in a strip that holds nothing else.
fn loose_ends(work: &Work) -> BTreeSet<String> {
    let c = &work.c;
    let bare = Circuit { wires: Vec::new(), ..c.clone() }.nets(work.board);
    let mut held: HashMap<usize, usize> = HashMap::new();
    for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
        (0..p.terminal_count(work.board)).for_each(|t| *held.entry(bare.of(p.id, t)).or_default() += 1);
    }
    c.wires.iter().flat_map(|w| [w.a, w.b]).for_each(|e| *held.entry(bare.of(e.part, e.terminal)).or_default() += 1);
    c.wires.iter().flat_map(|w| [(w.id, w.a), (w.id, w.b)]).filter(|(_, e)| held[&bare.of(e.part, e.terminal)] < 2)
        .map(|(id, e)| format!("wire{id} in {}", work.show(e))).collect()
}

/// Settings of a part, with their ranges.
fn settings(kind: Kind) -> Vec<String> {
    kind.spec().value.iter().chain(kind.more()).map(|v| {
        format!("{} {}..{} {} (default {}{})", v.label, format_value(v.min), format_value(v.max), v.unit, format_value(v.default),
            if v.live { ", can change while it runs" } else { "" })
    }).collect()
}

fn kind(name: &str, own: &[Own]) -> Result<Kind> {
    // `parts/led` is the project's own one, when Solder has an `led` as well.
    if let Some(o) = own.iter().find(|o| own::path(&o.id).trim_end_matches(".toml") == name.trim().trim_end_matches(".toml")) {
        return Ok(o.spec.kind);
    }
    let name = name.trim().to_lowercase().replace([' ', '-'], "_");
    own::specs(own).find(|s| slug(s.kind).replace('-', "_") == name || s.name.to_lowercase().replace([' ', '-'], "_") == name).map(|s| s.kind).with_context(|| {
        format!("There is no kind of part called {name}. list_parts shows them.")
    })
}

/// What an end is called in other tools. Used by probes and presses.
pub fn find_end(c: &Circuit, board: &Board, name: &str) -> Result<End> {
    Work { c: c.clone(), board, own: Vec::new(), names: HashMap::new() }.end(name)
}

pub fn find_part<'a>(c: &'a Circuit, name: &str) -> Result<&'a Part> {
    c.parts.iter().find(|p| label(p).eq_ignore_ascii_case(name)).with_context(|| format!("There is no part called {name}. read_circuit lists them."))
}

pub fn board_pins_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "free_only": {"type": "boolean", "description": "Only pins that neither the code nor the circuit uses and that have no catch"},
    }})
}

pub fn board_pins(s: &mut Session, a: &Value) -> Result<String> {
    let (board, code, c) = (s.project.board, s.code(), s.circuit()?);
    let work = Work { c, board, own: Vec::new(), names: HashMap::new() };
    let nets = work.c.nets(board);
    let free_only = a["free_only"].as_bool().unwrap_or(false);
    let mut out = vec![format!("{} ({}). Pins give {v} V and {} mA at most, and tolerate {v} V.", board.name, board.chip.name(), board.chip.pin_milliamps(), v = board.chip.volts())];
    let Some(b) = work.c.board_part() else { bail!("circuit.json has no board. Ask the user to open the project in Solder.") };
    for t in 0..b.terminal_count(board) {
        let name = b.terminal_name(t, board);
        let wired = joined(&work.c, &nets, nets.of(b.id, t), board).into_iter().filter(|n| !n.starts_with("board.")).collect::<Vec<_>>();
        let mut line = vec![name.clone()];
        if let Some(crate::board::Pad::Io(gpio)) = crate::circuit::board_pad(board, t) {
            let (caps, strap, label) = (board.capabilities(gpio), board.strapping(gpio), code.label(gpio));
            let serial = board.uart(gpio).0 || board.uart(gpio).1;
            if free_only && (label.is_some() || !wired.is_empty() || strap.is_some() || board.flash(gpio) || serial) {
                continue;
            }
            line.push(caps.join(", "));
            line.extend(strap.map(|w| format!("CAUTION: {w}")));
            if board.flash(gpio) {
                line.push("CAUTION: wired to the flash memory, do not use".into());
            }
            line.extend(label.map(|l| format!("code uses it as {l}")));
        } else if free_only {
            continue;
        }
        if !wired.is_empty() {
            line.push(format!("wired to {}", wired.join(", ")));
        }
        let hole = work.hole_at(b.position(t, board)).and_then(|h| work.free_beside(h));
        line.extend(hole.map(|h| format!("free hole {}", work.show(h))));
        out.push(line.join(" | "));
    }
    if code.wireless {
        out.push("The code uses WiFi, so ADC2 pins cannot read analog values.".into());
    }
    Ok(out.join("\n"))
}

/// Legs on a net, without breadboard holes.
fn joined(c: &Circuit, nets: &Nets, net: usize, board: &Board) -> Vec<String> {
    let mut out: Vec<String> = c.parts.iter().filter(|p| p.kind.columns().is_none()).flat_map(|p| {
        (0..p.terminal_count(board)).filter(|t| nets.of(p.id, *t) == net).map(|terminal| end_name(c, End { part: p.id, terminal }, board)).collect::<Vec<_>>()
    }).collect();
    let mut seen = std::collections::HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

/// How a file of one's own describes a part.
pub fn part_format(_: &mut Session, _: &Value) -> Result<String> {
    Ok(format!("{}\n\nAn example, as a whole file:\n\n{}", own::FORMAT, own::EXAMPLE))
}

/// How a file describes a state machine.
pub fn machine_format(_: &mut Session, _: &Value) -> Result<String> {
    Ok(crate::machine::FORMAT.into())
}

pub fn list_parts_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "kind": {"type": "string", "description": "Only this kind, with the place of each leg"},
    }})
}

pub fn list_parts(session: &mut Session, a: &Value) -> Result<String> {
    let shelf = session.shelf();
    let own = shelf.parts();
    let only = a["kind"].as_str().map(|k| kind(k, &own)).transpose()?;
    let mut out = Vec::new();
    for s in own::specs(&own).filter(|s| s.kind != Kind::Board && only.is_none_or(|k| k == s.kind)) {
        let mut line = vec![format!("{} - {}", slug(s.kind), s.name)];
        if let Kind::Own(o) = s.kind {
            line.push(format!("from the project's file {}{}", own::path(&o.id), if o.about.is_empty() { String::new() } else { format!(": {}", o.about) }));
        }
        if !s.terminals.is_empty() && s.models.iter().all(|m| m.legs.is_empty()) {
            line.push(format!("terminals {}", s.terminals.iter().map(|t| t.0).collect::<Vec<_>>().join(" ")));
        }
        if !s.models.is_empty() {
            line.push(format!("models: {}", s.models.iter().map(|m| {
                if m.legs.is_empty() { m.name.to_string() } else { format!("{} (terminals {})", m.name, m.legs.join(" ")) }
            }).collect::<Vec<_>>().join(", ")));
        }
        let set = settings(s.kind);
        if !set.is_empty() {
            line.push(format!("settings: {}", set.join(", ")));
        }
        out.push(line.join(" | "));
        if only.is_some() && !s.terminals.is_empty() {
            out.push("Legs, in columns to the right and rows down from the first leg, which goes in the hole given by `at` (turns turns them clockwise about it):".into());
            out.extend(s.terminals.iter().enumerate().map(|(i, t)| {
                format!("  {}: column +{}, row +{}", s.models.first().and_then(|m| m.legs.get(i)).unwrap_or(&t.0), t.1, t.2)
            }));
            out.push("Between e and f there are 3 rows, and 2 between a rail and the rows beside it.".into());
        }
    }
    out.extend(shelf.mistakes().into_iter().map(|(id, line, why)| format!("{} cannot be used. Line {}: {why}", own::path(&id), line + 1)));
    if only.is_none() {
        out.push("For a part that is not here, describe one in a file: part_format explains how.".into());
    }
    Ok(out.join("\n"))
}

pub fn read(s: &mut Session, _: &Value) -> Result<String> {
    let (c, board) = (s.circuit()?, s.project.board);
    let mut out = describe(&c, board);
    out.push("Problems:".into());
    out.push(listed(&s.problems(&c), "none found"));
    Ok(out.join("\n"))
}

fn describe(c: &Circuit, board: &Board) -> Vec<String> {
    let work = Work { c: c.clone(), board, own: Vec::new(), names: HashMap::new() };
    let nets = c.nets(board);
    let mut out = vec!["Parts:".to_string()];
    for p in &c.parts {
        let mut line = vec![format!("  {} - {}", label(p), if p.kind == Kind::Board { board.name } else { p.kind.spec().name })];
        line.extend(p.model().map(|m| m.name.to_string()));
        if let Some(v) = p.kind.spec().value.filter(|v| !v.live) {
            line.push(format!("{} {}", format_value(p.value), v.unit));
        }
        line.extend(p.dials().iter().map(|(v, x)| format!("{} {} {}", v.label, format_value(*x), v.unit)));
        if p.kind.columns().is_some() {
            line.push(format!("at x={}, y={}", p.x, p.y));
        } else if p.kind == Kind::Board {
            line.push("board_pins shows its pins".into());
        } else {
            let holes: Vec<String> = (0..p.terminal_count(board)).filter_map(|t| {
                Some(format!("{} in {}", p.terminal_name(t, board), work.show(work.hole_at(p.position(t, board))?)))
            }).collect();
            line.push(if holes.is_empty() { format!("beside the breadboard at x={}, y={}", p.x, p.y) } else { holes.join(", ") });
        }
        out.push(line.join(", "));
    }
    let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
        for t in 0..p.terminal_count(board) {
            let net = nets.of(p.id, t);
            groups.entry(net).or_insert_with(|| joined(c, &nets, net, board));
        }
    }
    let mut joins: Vec<String> = groups.values().filter(|g| g.len() > 1).map(|g| format!("  {}", g.join(" = "))).collect();
    joins.sort();
    out.push("Joined, by wires and breadboard strips:".into());
    out.push(listed(&joins, "  nothing"));
    let mut loose: Vec<String> = groups.values().filter(|g| g.len() == 1 && !g[0].starts_with("board.")).map(|g| g[0].clone()).collect();
    loose.sort();
    if !loose.is_empty() {
        out.push(format!("Not connected: {}", loose.join(", ")));
    }
    if !c.wires.is_empty() {
        out.push(format!("Wires: {}", c.wires.iter().map(|w| {
            format!("wire{} {} to {} ({})", w.id, work.show(w.a), work.show(w.b), COLORS.get(w.color).unwrap_or(&"other colour"))
        }).collect::<Vec<_>>().join("; ")));
    }
    for b in work.breadboards() {
        let n = HOLE_ROWS.len();
        let free = |rows: std::ops::Range<usize>| {
            let columns: Vec<usize> = (0..b.terminal_count(board) / n).filter(|c| {
                rows.clone().all(|r| {
                    let e = End { part: b.id, terminal: c * n + r };
                    work.holder(e, None).is_none() && !work.covered(b.position(e.terminal, board))
                })
            }).map(|c| c + 1).collect();
            ranges(&columns)
        };
        out.push(format!("Empty columns of {}: rows a-e {}; rows f-j {}", label(b), free(2..7), free(7..12)));
    }
    out
}

/// `1-3, 7` for 1, 2, 3 and 7.
fn ranges(numbers: &[usize]) -> String {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for n in numbers {
        match out.last_mut() {
            Some(r) if r.1 + 1 == *n => r.1 = *n,
            _ => out.push((*n, *n)),
        }
    }
    if out.is_empty() {
        return "none".into();
    }
    out.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ")
}

pub fn change_schema() -> Value {
    let text = |d: &str| json!({"type": "string", "description": d});
    json!({"type": "object", "additionalProperties": false, "required": ["steps"], "properties": {
        "steps": {"type": "array", "maxItems": 100, "items": {"type": "object", "additionalProperties": false, "required": ["do"], "properties": {
            "do": {"type": "string", "enum": ["add", "move", "set", "remove", "wire", "unwire"],
                "description": "add: kind, as, at, model, value. move: part, at. set: part, value or model. remove: part. wire: from, to. unwire: wire, or from and to"},
            "kind": text("add: a kind from list_parts, such as resistor"),
            "as": text("add: a name for the new part in later steps of this call"),
            "part": text("The part, such as led5"),
            "at": text("add, move: the breadboard hole for the first leg, such as a12. Left out, a new part goes beside the breadboard, where wires reach it as well"),
            "x": {"type": "integer", "minimum": -200, "maximum": 400, "description": "add, move: a place beside the breadboard, in holes, instead of at"},
            "y": {"type": "integer", "minimum": -200, "maximum": 400, "description": "With x"},
            "turns": {"type": "integer", "minimum": 0, "maximum": 3, "description": "add, move: quarter turns clockwise"},
            "model": text("add, set: a model from list_parts, such as Green or BC547"),
            "value": {"type": ["string", "number"], "description": "add, set: such as 220 or 4.7k, without a unit"},
            "setting": text("set: which setting the value is for, when a part has several, such as Roll"),
            "from": text("wire, unwire: a terminal or hole, such as board.GPIO4, led5.A or a12"),
            "to": text("wire, unwire: the other end"),
            "color": {"type": "string", "enum": COLORS, "description": "wire: chosen by itself if left out"},
            "wire": text("unwire: such as wire12"),
        }}},
    }})
}

pub fn change(s: &Session, a: &Value) -> Result<Change> {
    let before = super::files::current(s, std::path::Path::new(Circuit::FILE))?;
    let mut work = Work { c: s.circuit()?, board: s.project.board, own: s.shelf().parts(), names: HashMap::new() };
    let lost = before.as_deref().map_or(0, Circuit::count_wires).saturating_sub(work.c.wires.len());
    let steps = a["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    if steps.is_empty() {
        bail!("There are no steps.");
    }
    let (joined_before, loose_before) = (joints(&work.c, work.board), loose_ends(&work));
    let mut done = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        done.push(work.step(step).with_context(|| format!("Step {} ({}) failed, so nothing was changed", i + 1, step["do"].as_str().unwrap_or("?")))?);
    }
    if lost > 0 {
        done.push("Wires to legs that the board or a part no longer has are dropped from the file".into());
    }
    // A leg takes its strip's connections with it only in the user's mind.
    let (joined_after, legs_after) = (joints(&work.c, work.board), legs(&work.c, work.board));
    let lost = grouped(joined_before.into_iter().filter(|p| !joined_after.contains(p) && legs_after.contains(&p.0) && legs_after.contains(&p.1)).collect());
    let loose: Vec<String> = loose_ends(&work).into_iter().filter(|w| !loose_before.contains(w)).collect();
    let mut effects = String::new();
    for (what, all) in [("No longer joined", &lost), ("Wires that end at nothing", &loose)] {
        if !all.is_empty() {
            let more = if all.len() > 20 { format!("\n  and {} more", all.len() - 20) } else { String::new() };
            effects += &format!("{what}:\n{}{more}\n", all.iter().take(20).map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n"));
        }
    }
    let problems = listed(&s.problems(&work.c), "none found");
    let nets = work.c.nets(work.board);
    let touched: Vec<String> = work.names.iter().map(|(n, id)| {
        let p = work.c.part(*id);
        let legs: Vec<String> = p.into_iter().flat_map(|p| (0..p.terminal_count(work.board)).map(|t| {
            let me = work.show(End { part: p.id, terminal: t });
            let others: Vec<String> = joined(&work.c, &nets, nets.of(p.id, t), work.board).into_iter().filter(|o| *o != me).collect();
            format!("{} -> {}", p.terminal_name(t, work.board), if others.is_empty() { "nothing".into() } else { others.join(", ") })
        }).collect::<Vec<_>>()).collect();
        format!("  {n} is {}: {}", p.map_or("gone".into(), label), legs.join("; "))
    }).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let list = done.iter().map(|d| format!("  {d}")).collect::<Vec<_>>().join("\n");
    let after = serde_json::to_string_pretty(&work.c)? + "\n";
    Ok(Change {
        title: format!("Change the circuit ({} steps)", steps.len()),
        path: Circuit::FILE.into(),
        preview: format!("{list}\n{effects}Problems afterwards:\n{problems}"),
        reply: format!("Done:\n{list}\n{effects}{}Problems now:\n{problems}",
            if touched.is_empty() { String::new() } else { format!("New parts:\n{}\n", touched.join("\n")) }),
        before,
        after: Some(after),
        undoes: None,
    })
}

/// A part's reading for a result, such as `led5 LED: 7.2 mA`.
pub fn reading(p: &Part, text: &str) -> String {
    format!("{} ({}): {text}", label(p), p.kind.spec().name)
}

/// The dial a name means, for turning it while a simulation runs.
pub fn dial(p: &Part, setting: Option<&str>, value: f64) -> Result<usize> {
    let dials = p.dials();
    let i = match setting {
        Some(name) => dials.iter().position(|d| d.0.label.eq_ignore_ascii_case(name)),
        None => (!dials.is_empty()).then_some(0),
    };
    let i = i.with_context(|| {
        let known: Vec<&str> = dials.iter().map(|d| d.0.label).collect();
        format!("{} has {} that can change while it runs.", label(p), if known.is_empty() { "nothing".into() } else { format!("only {}", known.join(", ")) })
    })?;
    let r = dials[i].0;
    if !(r.min..=r.max).contains(&value) {
        bail!("{} goes from {} to {} {}.", r.label, number(r.min), number(r.max), r.unit);
    }
    Ok(i)
}
