//! Changes to one sheet, the same for every front end. They only touch the sheet, keep
//! wires tidy, and never fail. [`super::Editor`] adds undo and the selection.

use super::netlist::natural;
use super::route::corner;
use super::{Directive, Label, LabelKind, Library, Note, Part, Point, Schematic, Sheet, Symbol, Wire, pt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Things on a sheet, by id.
pub type Ids = BTreeSet<u32>;

/// Joins wires that go on in the same direction and cuts them where four meet, without a
/// change of what is connected. Other wires keep their ids.
pub fn tidy(sheet: &mut Sheet, next: &mut u32) {
    sheet.wires.retain(|w| w.from != w.to);
    // Pieces on the same line: (upright, line, start, end, id).
    let mut pieces: Vec<(bool, i32, i32, i32, u32)> = sheet
        .wires
        .iter()
        .map(|w| if w.level() { (false, w.from.y, w.from.x.min(w.to.x), w.from.x.max(w.to.x), w.id) } else { (true, w.from.x, w.from.y.min(w.to.y), w.from.y.max(w.to.y), w.id) })
        .collect();
    pieces.sort_unstable();
    // Each longest stretch, with the ids that it is made of.
    let mut runs: Vec<(bool, i32, i32, i32, Vec<(i32, i32, u32)>)> = Vec::new();
    for (up, line, a, b, id) in pieces {
        match runs.last_mut().filter(|r| (r.0, r.1) == (up, line) && a <= r.3) {
            Some(r) => {
                r.3 = r.3.max(b);
                r.4.push((a, b, id));
            }
            None => runs.push((up, line, a, b, vec![(a, b, id)])),
        }
    }
    let through = |up: bool, line: i32, at: i32| {
        let i = runs.partition_point(|r| (r.0, r.1, r.2) < (up, line, at));
        i > 0 && { let r = &runs[i - 1]; (r.0, r.1) == (up, line) && r.2 < at && at < r.3 }
    };
    // A dot on two wires that cross connects them for good, so that they also move as one.
    let dots = sheet.labels.iter().filter(|l| l.kind == LabelKind::Junction).map(|l| l.at);
    let crossings: HashSet<Point> = sheet.wires.iter().flat_map(|w| [w.from, w.to]).chain(dots).filter(|p| through(false, p.y, p.x) && through(true, p.x, p.y)).collect();
    let mut used = HashSet::new();
    let mut out: Vec<Wire> = Vec::with_capacity(runs.len());
    for (up, line, a, b, made_of) in &runs {
        let place = |v: i32| if *up { pt(*line, v) } else { pt(v, *line) };
        let mut cuts: Vec<i32> = vec![*a];
        if made_of.len() > 1 || !crossings.is_empty() {
            let mut ends: Vec<i32> = crossings.iter().filter(|p| if *up { p.x == *line } else { p.y == *line }).map(|p| if *up { p.y } else { p.x }).filter(|v| a < v && v < b).collect();
            ends.sort_unstable();
            cuts.extend(ends);
        }
        cuts.push(*b);
        for c in cuts.windows(2) {
            let id = made_of.iter().filter(|(x, y, _)| *x < c[1] && c[0] < *y).map(|m| m.2).filter(|i| !used.contains(i)).min().unwrap_or_else(|| {
                *next += 1;
                *next - 1
            });
            used.insert(id);
            out.push(Wire { id, from: place(c[0]), to: place(c[1]) });
        }
    }
    // Those that stayed as they were also keep their direction.
    let before: HashMap<u32, Wire> = sheet.wires.iter().map(|w| (w.id, *w)).collect();
    for w in &mut out {
        if let Some(old) = before.get(&w.id).filter(|o| o.from == w.to && o.to == w.from) {
            *w = *old;
        }
    }
    out.sort_by_key(|w| w.id);
    sheet.wires = out;
    // A dot is nothing without a wire.
    let (wires, mut dotted) = (&sheet.wires, HashSet::new());
    sheet.labels.retain(|l| l.kind != LabelKind::Junction || wires.iter().any(|w| w.touches(l.at)) && dotted.insert(l.at));
}

/// Makes one wire of two that go on through this place, so that others only cross them there.
fn weld(sheet: &mut Sheet, at: Point) {
    for level in [true, false] {
        let ends: Vec<usize> = (0..sheet.wires.len()).filter(|i| sheet.wires[*i].level() == level && sheet.wires[*i].ends_at(at)).collect();
        if let [a, b] = ends[..] {
            let far = |w: &Wire| if w.from == at { w.to } else { w.from };
            let (from, to) = (far(&sheet.wires[a]), far(&sheet.wires[b]));
            // Two pieces on the same side do not go on.
            if (Wire { id: 0, from, to }).touches(at) {
                (sheet.wires[a].from, sheet.wires[a].to) = (from, to);
                sheet.wires.remove(b);
            }
        }
    }
}

/// What [`junction`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    /// It is there now, with this id. The flag says that it joined two wires that crossed.
    Placed(u32, bool),
    /// It is gone. The flag says that two wires only cross there now.
    Removed(bool),
    /// There is no wire.
    Nothing,
}

/// Puts a dot on a wire, to connect others there. Where two wires cross, it connects them.
/// Where there is one already, it is taken away.
pub fn junction(sheet: &mut Sheet, library: &Library, next: &mut u32, at: Point) -> Dot {
    let through = |s: &Sheet, level: bool| {
        let on: Vec<&Wire> = s.wires.iter().filter(|w| w.level() == level && w.touches(at)).collect();
        let of = |p: Point| if level { p.x } else { p.y };
        on.iter().any(|w| of(w.from).min(of(w.to)) < of(at)) && on.iter().any(|w| of(w.from).max(of(w.to)) > of(at))
    };
    let crossing = through(sheet, true) && through(sheet, false);
    let held = sheet.parts.iter().any(|p| library.get(&p.symbol).is_some_and(|s| p.pins(s).any(|q| q == at)));
    let joined = crossing && sheet.wires.iter().any(|w| w.ends_at(at));
    if let Some(id) = sheet.junction(at).map(|l| l.id) {
        delete(sheet, next, &[id].into());
        return Dot::Removed(crossing && !held);
    }
    if joined && !held {
        weld(sheet, at);
        tidy(sheet, next);
        return Dot::Removed(true);
    }
    if !sheet.wires.iter().any(|w| w.touches(at)) {
        return Dot::Nothing;
    }
    let id = *next;
    *next += 1;
    sheet.labels.push(Label { id, kind: LabelKind::Junction, at, ..Label::default() });
    tidy(sheet, next);
    Dot::Placed(id, crossing && !joined)
}

/// Moves a dot along its wire. A wire that ends there comes with it.
fn slide(sheet: &mut Sheet, library: &Library, next: &mut u32, id: u32, by: Point) {
    let Some(at) = sheet.label(id).map(|l| l.at) else { return };
    let pins: Vec<Point> = sheet.parts.iter().filter_map(|p| Some(p.pins(library.get(&p.symbol)?))).flatten().collect();
    if pins.contains(&at) {
        return;
    }
    let along = |level: bool| {
        let of = |p: Point| if level { p.x } else { p.y };
        let on = sheet.wires.iter().filter(|w| w.level() == level && w.touches(at)).flat_map(|w| [of(w.from), of(w.to)]);
        let (low, high) = on.fold((of(at), of(at)), |r, v| (r.0.min(v), r.1.max(v)));
        (low < of(at) && of(at) < high).then_some((low, high))
    };
    // Between two wires that cross it has nowhere to go, and on a corner neither.
    let (level, to) = match (along(true), along(false)) {
        (Some((l, h)), None) => (true, pt((at.x + by.x).clamp(l, h), at.y)),
        (None, Some((l, h))) => (false, pt(at.x, (at.y + by.y).clamp(l, h))),
        _ => return,
    };
    if to == at {
        return;
    }
    let shift = to - at;
    let branches: Vec<Wire> = sheet.wires.iter().filter(|w| w.level() != level && w.ends_at(at)).copied().collect();
    for b in branches {
        let far = if b.from == at { b.to } else { b.from };
        let away = |p: &Point| (p.x - at.x).abs() + (p.y - at.y).abs();
        // What is fastened to it on the way stays, and so does the wire from there on.
        let stops = sheet.wires.iter().flat_map(|w| [w.from, w.to]).chain(pins.iter().copied()).chain(sheet.labels.iter().map(|l| l.at));
        let stop = stops.filter(|p| *p != at && b.touches(*p)).min_by_key(away).unwrap_or(far);
        sheet.wires.retain(|w| w.id != b.id);
        for (from, to) in [(far, stop), (stop, stop + shift), (stop + shift, to)] {
            if from != to {
                sheet.wires.push(Wire { id: *next, from, to });
                *next += 1;
            }
        }
    }
    sheet.labels.iter_mut().filter(|l| l.id == id).for_each(|l| l.at = to);
}

/// Adds a wire along `points`. Slanted steps get a corner. Where it covers a part with two pins
/// from end to end, it is cut, so that the part is in the wire and not short-circuited.
pub fn add_wire(sheet: &mut Sheet, library: &Library, next: &mut u32, points: &[Point]) {
    for p in points.windows(2) {
        let middle = corner(p[0], p[1], true);
        for (from, to) in [(p[0], middle), (middle, p[1])] {
            if from != to {
                sheet.wires.push(Wire { id: *next, from, to });
                *next += 1;
            }
        }
    }
    let two: Vec<u32> = sheet.parts.iter().filter(|p| library.get(&p.symbol).is_some_and(|s| s.pins.len() == 2)).map(|p| p.id).collect();
    let in_the_way: Ids = two
        .into_iter()
        .filter(|id| {
            let part = sheet.part(*id).expect("just listed");
            let pins: Vec<Point> = library.get(&part.symbol).map(|s| part.pins(s).collect()).unwrap_or_default();
            points.windows(2).any(|p| {
                let middle = corner(p[0], p[1], true);
                [(p[0], middle), (middle, p[1])].into_iter().any(|(from, to)| { let w = Wire { id: 0, from, to }; from != to && pins.iter().all(|p| w.touches(*p)) })
            })
        })
        .collect();
    cut_under(sheet, library, next, &in_the_way);
    tidy(sheet, next);
}

/// Takes away the wire between the two pins of these parts, so that a part put on a wire
/// becomes part of it.
fn cut_under(sheet: &mut Sheet, library: &Library, next: &mut u32, parts: &Ids) {
    for id in parts {
        let Some(part) = sheet.part(*id) else { continue };
        let pins: Vec<Point> = library.get(&part.symbol).map(|s| part.pins(s).collect()).unwrap_or_default();
        let [a, b] = pins[..] else { continue };
        if a.x != b.x && a.y != b.y {
            continue;
        }
        // A stretch can still be in several pieces here.
        tidy(sheet, next);
        let mut added = Vec::new();
        for w in &mut sheet.wires {
            if !w.touches(a) || !w.touches(b) {
                continue;
            }
            // The pin nearer to the start of the wire.
            let far = |p: Point| (p.x - w.from.x).abs() + (p.y - w.from.y).abs();
            let (first, last) = if far(a) < far(b) { (a, b) } else { (b, a) };
            added.push(Wire { id: *next, from: last, to: w.to });
            *next += 1;
            w.to = first;
        }
        sheet.wires.extend(added);
        sheet.wires.retain(|w| w.from != w.to);
    }
}

/// How to change things that move: a shift, a quarter turn or a mirror image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Shift(Point),
    /// Clockwise around a place.
    Turn(Point),
    /// Left to right around a place.
    Mirror(Point),
}

impl Change {
    fn point(self, p: Point) -> Point {
        match self {
            Change::Shift(d) => p + d,
            Change::Turn(c) => pt(c.x - (p.y - c.y), c.y + (p.x - c.x)),
            Change::Mirror(c) => pt(2 * c.x - p.x, p.y),
        }
    }
    fn part(self, p: &mut Part) {
        p.at = self.point(p.at);
        match self {
            Change::Shift(_) => {}
            Change::Turn(_) => p.turn = (p.turn + 1) % 4,
            Change::Mirror(_) => {
                p.mirror = !p.mirror;
                p.turn = (4 - p.turn) % 4;
            }
        }
    }
    fn label(self, l: &mut Label) {
        l.at = self.point(l.at);
        match self {
            Change::Turn(_) => l.turn = (l.turn + 1) % 4,
            // Up and down stay. Which turns point sideways depends on the kind.
            Change::Mirror(_) => {
                let upright = matches!(l.kind, super::LabelKind::Ground | super::LabelKind::Power);
                if (l.turn % 2 == 1) == upright {
                    l.turn = (l.turn + 2) % 4;
                }
            }
            Change::Shift(_) => {}
        }
    }
}

/// A way with one corner that does not run over a pin, or a detour if there is none. It
/// would connect the pin otherwise.
fn around(from: Point, to: Point, level_first: bool, pins: &HashSet<Point>, ends: &HashSet<Point>) -> Vec<Point> {
    let path = |points: &[Point]| {
        let mut p = points.to_vec();
        p.dedup();
        p
    };
    let over = |path: &[Point], places: &HashSet<Point>| places.iter().filter(|p| **p != from && **p != to && path.windows(2).any(|s| Wire { id: 0, from: s[0], to: s[1] }.touches(**p))).count();
    let ways = [level_first, !level_first].map(|first| path(&[from, corner(from, to, first), to]));
    let cost = |w: &Vec<Point>| (over(w, pins), over(w, ends));
    let best = ways.into_iter().min_by_key(cost).expect("there are two");
    if over(&best, pins) == 0 {
        return best;
    }
    const AWAY: [i32; 6] = [2, -2, 3, -3, 5, -5];
    // One step aside at the end, or one at each end.
    let short = AWAY.into_iter().flat_map(|d| {
        let (x, y) = (to.x + d, to.y + d);
        [path(&[from, pt(x, from.y), pt(x, to.y), to]), path(&[from, pt(from.x, y), pt(to.x, y), to])]
    });
    let long = AWAY.into_iter().flat_map(|a| AWAY.into_iter().map(move |b| (a, b))).flat_map(|(a, b)| {
        let (x, y) = (from.x + a, to.y + b);
        let (v, u) = (from.y + a, to.x + b);
        [path(&[from, pt(x, from.y), pt(x, y), pt(to.x, y), to]), path(&[from, pt(from.x, v), pt(u, v), pt(u, to.y), to])]
    });
    short.chain(long).find(|w| over(w, pins) == 0).unwrap_or(best)
}

/// Moves, turns or mirrors things. Wires that are fastened to them, but not chosen
/// themselves, stretch like rubber bands with square corners.
pub fn change(sheet: &mut Sheet, library: &Library, next: &mut u32, ids: &Ids, how: Change) {
    if ids.is_empty() || how == Change::Shift(pt(0, 0)) {
        return;
    }
    if let Change::Shift(by) = how && ids.iter().all(|id| sheet.label(*id).is_some_and(|l| l.kind == LabelKind::Junction)) {
        ids.iter().for_each(|id| slide(sheet, library, next, *id, by));
        return tidy(sheet, next);
    }
    let chosen = |id: &u32| ids.contains(id);
    let moving_wires: Vec<Wire> = sheet.wires.iter().filter(|w| chosen(&w.id)).copied().collect();
    let on_moving = |p: Point| moving_wires.iter().any(|w| w.touches(p));

    // What stands still, by place.
    let mut still_pins: HashSet<Point> = HashSet::new();
    // Where each fastened place goes.
    let mut moves: BTreeMap<Point, Point> = BTreeMap::new();
    for part in &mut sheet.parts {
        let Some(symbol) = library.get(&part.symbol) else {
            if ids.contains(&part.id) {
                how.part(part);
            }
            continue;
        };
        if ids.contains(&part.id) {
            let before: Vec<Point> = part.pins(symbol).collect();
            how.part(part);
            moves.extend(before.into_iter().zip(part.pins(symbol)));
        } else {
            still_pins.extend(part.pins(symbol));
        }
    }
    for w in &moving_wires {
        moves.extend([(w.from, how.point(w.from)), (w.to, how.point(w.to))]);
    }
    // Ends and pins in the middle of a moving wire go with it too.
    let still_wires: Vec<Wire> = sheet.wires.iter().filter(|w| !chosen(&w.id)).copied().collect();
    let touching = still_wires.iter().flat_map(|w| [w.from, w.to]).chain(still_pins.iter().copied()).filter(|p| on_moving(*p));
    for p in touching.collect::<Vec<_>>() {
        moves.entry(p).or_insert_with(|| how.point(p));
    }

    // A wire that bends must not lose what is fastened along it: up to there it stays.
    let ends: HashSet<Point> = still_wires.iter().flat_map(|w| [w.from, w.to]).chain(still_pins.iter().copied()).collect();
    let mut pieces = Vec::with_capacity(sheet.wires.len());
    for w in &sheet.wires {
        if chosen(&w.id) || !moves.contains_key(&w.from) && !moves.contains_key(&w.to) {
            pieces.push(*w);
            continue;
        }
        let mut stops: Vec<Point> = ends.iter().copied().filter(|p| w.touches(*p) && !w.ends_at(*p)).collect();
        stops.sort_by_key(|p| (p.x - w.from.x).abs() + (p.y - w.from.y).abs());
        stops.push(w.to);
        let (mut from, mut id) = (w.from, w.id);
        for to in stops {
            pieces.push(Wire { id, from, to });
            (from, id) = (to, *next);
            *next += 1;
        }
    }
    sheet.wires = pieces;
    let still_wires: Vec<Wire> = sheet.wires.iter().filter(|w| !chosen(&w.id)).copied().collect();

    // A place that something else holds stays, and a new wire leads from it.
    let held = |p: &Point| still_pins.contains(p) || still_wires.iter().any(|w| w.touches(*p) && !w.ends_at(*p));
    let mut links: Vec<(Point, Point)> = Vec::new();
    let mut fastened: HashMap<Point, Point> = HashMap::new();
    for (from, to) in &moves {
        if held(from) { links.push((*from, *to)) } else { fastened.insert(*from, *to); }
    }

    // Where new wires should not run over something.
    let pins: HashSet<Point> = sheet.parts.iter().filter_map(|p| Some(p.pins(library.get(&p.symbol)?))).flatten().collect();
    let still_ends: HashSet<Point> = still_wires.iter().flat_map(|w| [w.from, w.to]).filter(|p| !moves.contains_key(p)).collect();

    let mut wires: Vec<Wire> = Vec::with_capacity(sheet.wires.len());
    // Where wires were, and the corners of what replaces them, for the names on them.
    let mut bent: Vec<(Wire, Vec<Point>)> = Vec::new();
    for w in &sheet.wires {
        if chosen(&w.id) {
            wires.push(Wire { id: w.id, from: how.point(w.from), to: how.point(w.to) });
            continue;
        }
        let (from, to) = (fastened.get(&w.from).copied(), fastened.get(&w.to).copied());
        if from.is_none() && to.is_none() {
            wires.push(*w);
            continue;
        }
        // The part next to the end that stands still keeps its direction.
        let (a, b) = (from.unwrap_or(w.from), to.unwrap_or(w.to));
        let path = around(a, b, w.level() == to.is_some(), &pins, &still_ends);
        let mut id = Some(w.id);
        for p in path.windows(2) {
            let id = id.take().unwrap_or_else(|| { *next += 1; *next - 1 });
            wires.push(Wire { id, from: p[0], to: p[1] });
        }
        bent.push((*w, path));
    }
    for (from, to) in links {
        for p in around(from, to, true, &pins, &still_ends).windows(2) {
            wires.push(Wire { id: *next, from: p[0], to: p[1] });
            *next += 1;
        }
    }
    let before = std::mem::replace(&mut sheet.wires, wires);
    for l in &mut sheet.labels {
        // A dot goes where its wire goes.
        if ids.contains(&l.id) && l.kind != LabelKind::Junction {
            how.label(l);
        } else if on_moving(l.at) {
            l.at = how.point(l.at);
        } else if let Some(to) = fastened.get(&l.at) {
            l.at = *to;
        } else if let Some((w, path)) = bent.iter().find(|(w, _)| w.touches(l.at)) {
            // A name on a wire that moved away goes to the nearest place on it.
            let holds = |p: Point| before.iter().any(|o| o.id != w.id && !ids.contains(&o.id) && o.touches(p) && sheet.wires.contains(o));
            let on = |p: Point| path.windows(2).any(|s| Wire { id: 0, from: s[0], to: s[1] }.touches(p));
            if !on(l.at) && !holds(l.at) {
                let near = |s: &[Point]| pt(l.at.x.clamp(s[0].x.min(s[1].x), s[0].x.max(s[1].x)), l.at.y.clamp(s[0].y.min(s[1].y), s[0].y.max(s[1].y)));
                l.at = path.windows(2).map(near).min_by_key(|p| (p.x - l.at.x).abs() + (p.y - l.at.y).abs()).unwrap_or(l.at);
            }
        }
    }
    sheet.notes.iter_mut().filter(|n| ids.contains(&n.id)).for_each(|n| n.at = how.point(n.at));
    sheet.directives.iter_mut().filter(|d| ids.contains(&d.id)).for_each(|d| d.at = how.point(d.at));
    let moved: Ids = sheet.parts.iter().filter(|p| ids.contains(&p.id)).map(|p| p.id).collect();
    cut_under(sheet, library, next, &moved);
    tidy(sheet, next);
}

pub fn delete(sheet: &mut Sheet, next: &mut u32, ids: &Ids) {
    let dots: Vec<Point> = sheet.labels.iter().filter(|l| l.kind == LabelKind::Junction && ids.contains(&l.id)).map(|l| l.at).collect();
    sheet.parts.retain(|x| !ids.contains(&x.id));
    sheet.wires.retain(|x| !ids.contains(&x.id));
    sheet.labels.retain(|x| !ids.contains(&x.id));
    sheet.notes.retain(|x| !ids.contains(&x.id));
    sheet.directives.retain(|x| !ids.contains(&x.id));
    dots.into_iter().for_each(|p| weld(sheet, p));
    tidy(sheet, next);
}

/// Adds a part. On a wire, a part with two pins becomes part of it.
pub fn place(sheet: &mut Sheet, library: &Library, next: &mut u32, mut part: Part) -> u32 {
    part.id = *next;
    *next += 1;
    let id = part.id;
    sheet.parts.push(part);
    cut_under(sheet, library, next, &[id].into());
    tidy(sheet, next);
    id
}

/// The first free reference, such as `R3`.
pub fn free_name(schematic: &Schematic, prefix: &str) -> String {
    let taken: HashSet<u64> = schematic.sheets.iter().flat_map(|s| &s.parts).map(|p| natural(&p.name)).filter(|(l, _)| l.eq_ignore_ascii_case(prefix)).map(|n| n.1).collect();
    let n = (1..).find(|n| !taken.contains(n)).expect("numbers do not end");
    format!("{prefix}{n}")
}

/// The middle of things, on the grid. For turning them.
pub fn middle(sheet: &Sheet, library: &Library, ids: &Ids) -> Option<Point> {
    // A single part turns around its own origin and stays where it is.
    if ids.len() == 1 && let Some(p) = ids.first().and_then(|id| sheet.part(*id)) {
        return Some(p.at);
    }
    let (l, t, r, b) = bounds(sheet, library, ids)?;
    Some(pt(((l + r) / 2.).round() as i32, ((t + b) / 2.).round() as i32))
}

/// The box around things: left, top, right, bottom.
pub fn bounds(sheet: &Sheet, library: &Library, ids: &Ids) -> Option<(f32, f32, f32, f32)> {
    ids.iter().filter_map(|id| extent(sheet, library, *id)).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// The box around one thing.
pub fn extent(sheet: &Sheet, library: &Library, id: u32) -> Option<(f32, f32, f32, f32)> {
    let point = |p: Point| (p.x as f32, p.y as f32, p.x as f32, p.y as f32);
    if let Some(p) = sheet.part(id) {
        return Some(library.get(&p.symbol).map_or((p.at.x as f32 - 1., p.at.y as f32 - 1., p.at.x as f32 + 1., p.at.y as f32 + 1.), |s| s.extent(p)));
    }
    if let Some(w) = sheet.wire(id) {
        let (a, b) = (point(w.from), point(w.to));
        return Some((a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
    }
    if let Some(l) = sheet.label(id) {
        return Some(label_box(l));
    }
    let text = |t: &str, at: Point| (at.x as f32, at.y as f32 - 0.5, at.x as f32 + t.lines().map(|l| l.chars().count()).max().unwrap_or(1).max(1) as f32 * LETTER, at.y as f32 - 0.5 + t.lines().count().max(1) as f32);
    sheet.notes.iter().find(|n| n.id == id).map(|n| text(&n.text, n.at)).or_else(|| sheet.directives.iter().find(|d| d.id == id).map(|d| text(&d.text, d.at)))
}

/// About how wide a letter is on the grid. Texts are one grid unit high.
pub const LETTER: f32 = 0.55;

fn label_box(l: &Label) -> (f32, f32, f32, f32) {
    use super::LabelKind::*;
    if l.kind == Junction {
        let (x, y) = (l.at.x as f32, l.at.y as f32);
        return (x - 0.3, y - 0.3, x + 0.3, y + 0.3);
    }
    let long = match l.kind {
        Ground | Junction => 1.2,
        Power => 1.5,
        Net => l.text.chars().count() as f32 * LETTER + 0.5,
        _ => l.text.chars().count() as f32 * LETTER + 1.4,
    };
    // Which way it reaches: ground down, a supply up, and names to the right.
    let start = match l.kind { Ground => 1, Power => 3, _ => 0 };
    let (dx, dy) = [(1., 0.), (0., 1.), (-1., 0.), (0., -1.)][((start + l.turn) % 4) as usize];
    let (x, y) = (l.at.x as f32, l.at.y as f32);
    let wide = 0.6;
    (x + (dx * long).min(0.) - wide * f32::abs(dy), y + (dy * long).min(0.) - wide * f32::abs(dx), x + (dx * long).max(0.) + wide * f32::abs(dy), y + (dy * long).max(0.) + wide * f32::abs(dx))
}

/// What is at a place, the smallest things first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Pin { part: u32, pin: usize, at: Point },
    WireEnd { wire: u32, at: Point },
    Label(u32),
    Part(u32),
    Wire(u32),
    Directive(u32),
    Note(u32),
}

impl Hit {
    pub fn id(self) -> u32 {
        match self {
            Hit::Pin { part: id, .. } | Hit::WireEnd { wire: id, .. } | Hit::Label(id) | Hit::Part(id) | Hit::Wire(id) | Hit::Directive(id) | Hit::Note(id) => id,
        }
    }
}

/// Everything within `reach` grid units of a place. The first is what a click means.
pub fn hits(sheet: &Sheet, library: &Library, x: f32, y: f32, reach: f32) -> Vec<Hit> {
    let near = |p: Point| (p.x as f32 - x).abs() <= reach && (p.y as f32 - y).abs() <= reach;
    let within = |(l, t, r, b): (f32, f32, f32, f32), more: f32| l - more <= x && x <= r + more && t - more <= y && y <= b + more;
    let mut pins = Vec::new();
    let mut bodies = Vec::new();
    for p in &sheet.parts {
        let Some(s) = library.get(&p.symbol) else {
            if near(p.at) {
                bodies.push((0., Hit::Part(p.id)));
            }
            continue;
        };
        pins.extend(p.pins(s).enumerate().filter(|(_, at)| near(*at)).map(|(pin, at)| Hit::Pin { part: p.id, pin, at }));
        let (l, t, r, b) = s.turned_body(p);
        // The leads belong to the part too.
        let lead = s.pins.iter().any(|pin| {
            let (px, py) = p.turned(pin.at.x as f32, pin.at.y as f32);
            let (px, py) = (px + p.at.x as f32, py + p.at.y as f32);
            let (ix, iy) = (px.clamp(l, r), py.clamp(t, b));
            within((px.min(ix), py.min(iy), px.max(ix), py.max(iy)), reach)
        });
        if within((l, t, r, b), reach / 2.) || lead {
            bodies.push(((r - l) * (b - t), Hit::Part(p.id)));
        }
    }
    bodies.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ends = sheet.wires.iter().flat_map(|w| [w.from, w.to].into_iter().filter(|p| near(*p)).map(|at| Hit::WireEnd { wire: w.id, at }).collect::<Vec<_>>());
    let wires = sheet.wires.iter().filter(|w| within((w.from.x.min(w.to.x) as f32, w.from.y.min(w.to.y) as f32, w.from.x.max(w.to.x) as f32, w.from.y.max(w.to.y) as f32), reach)).map(|w| Hit::Wire(w.id));
    let boxed = |id: u32| extent(sheet, library, id).is_some_and(|b| within(b, 0.));
    let labels = sheet.labels.iter().filter(|l| l.kind != LabelKind::Junction && within(label_box(l), 0.)).map(|l| Hit::Label(l.id));
    let directives = sheet.directives.iter().filter(|d| boxed(d.id)).map(|d| Hit::Directive(d.id));
    let notes = sheet.notes.iter().filter(|n| boxed(n.id)).map(|n| Hit::Note(n.id));
    let bodies = bodies.into_iter().map(|b| b.1);
    // The nearest pin first, for those that are close together.
    let far = |h: &Hit| match h { Hit::Pin { at, .. } => (at.x as f32 - x).powi(2) + (at.y as f32 - y).powi(2), _ => 0. };
    pins.sort_by(|a, b| far(a).total_cmp(&far(b)));
    let mut out = pins;
    // A dot is easier to hit than its size.
    out.extend(sheet.labels.iter().filter(|l| l.kind == LabelKind::Junction && near(l.at)).map(|l| Hit::Label(l.id)));
    out.extend(ends);
    out.extend(labels.chain(wires).chain(bodies).chain(directives).chain(notes));
    out
}

/// What a box from one corner to the other takes: everything it touches, or only what is all inside.
pub fn inside(sheet: &Sheet, library: &Library, a: (f32, f32), b: (f32, f32), touching: bool) -> Ids {
    let (l, t, r, b) = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
    sheet
        .ids()
        .filter(|id| {
            let own = sheet.part(*id).and_then(|p| Some(library.get(&p.symbol)?.turned_body(p)));
            let Some(e) = (if touching { own } else { None }).or_else(|| extent(sheet, library, *id)) else { return false };
            if touching { e.0 <= r && e.2 >= l && e.1 <= b && e.3 >= t } else { l <= e.0 && e.2 <= r && t <= e.1 && e.3 <= b }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
    Top,
    Middle,
    Bottom,
    /// The same distance between all, from left to right.
    Across,
    /// The same distance between all, from top to bottom.
    Down,
}

/// Lines up parts, names and texts by their origins. Wires follow.
pub fn align(sheet: &mut Sheet, library: &Library, next: &mut u32, ids: &Ids, how: Align) {
    let at = |s: &Sheet, id: u32| {
        s.part(id).map(|p| p.at).or_else(|| s.label(id).map(|l| l.at)).or_else(|| s.notes.iter().find(|n| n.id == id).map(|n| n.at)).or_else(|| s.directives.iter().find(|d| d.id == id).map(|d| d.at))
    };
    let mut items: Vec<(Point, u32)> = ids.iter().filter_map(|id| Some((at(sheet, *id)?, *id))).collect();
    if items.len() < 2 {
        return;
    }
    let level = matches!(how, Align::Left | Align::Centre | Align::Right | Align::Across);
    let of = |p: Point| if level { p.x } else { p.y };
    items.sort_by_key(|(p, id)| (of(*p), *id));
    let (low, high) = (of(items[0].0), of(items[items.len() - 1].0));
    let last = items.len() as i32 - 1;
    for (i, (p, id)) in items.into_iter().enumerate() {
        let to = match how {
            Align::Left | Align::Top => low,
            Align::Right | Align::Bottom => high,
            Align::Centre | Align::Middle => (low + high).div_euclid(2),
            Align::Across | Align::Down => low + ((high - low) * i as i32 + last / 2) / last,
        };
        let d = to - of(p);
        change(sheet, library, next, &[id].into(), Change::Shift(if level { pt(d, 0) } else { pt(0, d) }));
    }
}

/// Copied things as text, for the clipboard.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Clip {
    solder_schematic_clip: u32,
    parts: Vec<Part>,
    wires: Vec<Wire>,
    labels: Vec<Label>,
    directives: Vec<Directive>,
    notes: Vec<Note>,
}

pub fn copy(sheet: &Sheet, ids: &Ids) -> String {
    let own = |id: &u32| ids.contains(id);
    let clip = Clip {
        solder_schematic_clip: 1,
        parts: sheet.parts.iter().filter(|x| own(&x.id)).cloned().collect(),
        wires: sheet.wires.iter().filter(|x| own(&x.id)).copied().collect(),
        labels: sheet.labels.iter().filter(|x| own(&x.id)).cloned().collect(),
        directives: sheet.directives.iter().filter(|x| own(&x.id)).cloned().collect(),
        notes: sheet.notes.iter().filter(|x| own(&x.id)).cloned().collect(),
    };
    serde_json::to_string(&clip).expect("plain data")
}

/// Adds what [`copy`] made, with its top left corner at `at`, and returns the new ids. Parts
/// get new references where theirs are taken. None if the text is something else.
pub fn paste(schematic: &mut Schematic, sheet: usize, text: &str, at: Point) -> Option<Ids> {
    let clip: Clip = serde_json::from_str(text).ok().filter(|c: &Clip| c.solder_schematic_clip == 1)?;
    let mut next = schematic.next_id();
    let places = clip.parts.iter().map(|x| x.at).chain(clip.wires.iter().flat_map(|w| [w.from, w.to])).chain(clip.labels.iter().map(|x| x.at)).chain(clip.directives.iter().map(|x| x.at)).chain(clip.notes.iter().map(|x| x.at));
    let corner = places.reduce(|a, b| pt(a.x.min(b.x), a.y.min(b.y)))?;
    let shift = at - corner;
    let mut ids = Ids::new();
    let mut own = |ids: &mut Ids| {
        ids.insert(next);
        next += 1;
        next - 1
    };
    let mut renamed: HashMap<String, String> = HashMap::new();
    let first = schematic.sheets[sheet].parts.len();
    for mut p in clip.parts {
        p.id = own(&mut ids);
        p.at = p.at + shift;
        p.turn %= 4;
        if schematic.sheets.iter().flat_map(|s| &s.parts).any(|o| o.name.eq_ignore_ascii_case(&p.name)) {
            let letters = p.name.trim_end_matches(|c: char| c.is_ascii_digit());
            let name = free_name(schematic, if letters.is_empty() { "X" } else { letters });
            renamed.insert(std::mem::replace(&mut p.name, name.clone()).to_lowercase(), name);
        }
        schematic.sheets[sheet].parts.push(p);
    }
    let s = &mut schematic.sheets[sheet];
    // Parts that name others of the copy, such as coupled inductors, mean the new ones.
    for p in &mut s.parts[first..] {
        for key in ["l1", "l2", "source"] {
            if let Some(v) = p.params.get_mut(key) && let Some(name) = renamed.get(&v.to_lowercase()) {
                *v = name.clone();
            }
        }
    }
    s.wires.extend(clip.wires.into_iter().map(|w| Wire { id: own(&mut ids), from: w.from + shift, to: w.to + shift }));
    s.labels.extend(clip.labels.into_iter().map(|l| Label { id: own(&mut ids), at: l.at + shift, ..l }));
    s.directives.extend(clip.directives.into_iter().map(|d| Directive { id: own(&mut ids), at: d.at + shift, ..d }));
    s.notes.extend(clip.notes.into_iter().map(|n| Note { id: own(&mut ids), at: n.at + shift, ..n }));
    Some(ids)
}

/// A new part for a symbol, with the next free reference.
pub fn new_part(schematic: &Schematic, symbol: &Symbol, at: Point) -> Part {
    Part { id: 0, symbol: symbol.id.clone(), name: free_name(schematic, &symbol.prefix), at, ..Part::default() }
}
