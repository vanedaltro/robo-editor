//! Finds a way for a wire with square corners, around parts and pins that it should not touch.

use super::{Library, Point, Sheet, pt};
use std::collections::HashSet;

/// The corner between two places, going level first or upright first.
pub fn corner(from: Point, to: Point, level_first: bool) -> Point {
    if level_first { pt(to.x, from.y) } else { pt(from.x, to.y) }
}

/// What is in the way on a sheet. Make one when a wire starts and use it while the cursor moves.
#[derive(Default)]
pub struct Router {
    /// Places where something would connect.
    touching: HashSet<Point>,
    wires: Vec<(Point, Point)>,
    /// Left, top, right, bottom.
    bodies: Vec<(f32, f32, f32, f32)>,
}

/// How bad a way is. The first counts most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cost {
    /// Pins and ends of other nets that it would join.
    pub touches: u32,
    /// Bodies that it runs through.
    pub bodies: u32,
    pub length_and_corners: u32,
}

impl Router {
    pub fn new(sheet: &Sheet, library: &Library) -> Self {
        let mut r = Self::default();
        for p in &sheet.parts {
            if let Some(s) = library.get(&p.symbol) {
                r.touching.extend(p.pins(s));
                if !s.pins.is_empty() {
                    r.bodies.push(s.turned_body(p));
                }
            }
        }
        for w in &sheet.wires {
            r.add(w.from, w.to);
        }
        r.touching.extend(sheet.labels.iter().map(|l| l.at));
        r
    }

    pub(crate) fn add(&mut self, from: Point, to: Point) {
        self.touching.extend([from, to]);
        self.wires.push((from, to));
    }

    /// The places of a wire from `from` to `to`, with both. `level_first` fixes the first direction,
    /// for a key that switches between the ways.
    pub fn route(&self, from: Point, to: Point, level_first: Option<bool>) -> Vec<Point> {
        self.best(from, to, level_first).1
    }

    pub(crate) fn best(&self, from: Point, to: Point, level_first: Option<bool>) -> (Cost, Vec<Point>) {
        let mut ways: Vec<Vec<Point>> = Vec::new();
        if from == to {
            return (Cost::default(), vec![from]);
        }
        let firsts: &[bool] = match level_first { Some(true) => &[true], Some(false) => &[false], None => &[true, false] };
        for level in firsts {
            if from.x == to.x || from.y == to.y {
                ways.push(vec![from, to]);
            } else {
                ways.push(vec![from, corner(from, to, *level), to]);
            }
            // Three pieces, also with detours to both sides.
            let (a, b) = if *level { (from.x, to.x) } else { (from.y, to.y) };
            let (low, high) = (a.min(b), a.max(b));
            let step = ((high - low) / 24).max(1);
            let between = (low + 1..high).step_by(step as usize);
            for v in between.chain((1..=8).flat_map(|d| [low - d, high + d])) {
                ways.push(if *level { vec![from, pt(v, from.y), pt(v, to.y), to] } else { vec![from, pt(from.x, v), pt(to.x, v), to] });
            }
        }
        // The middle one of ways that are equally good looks best.
        let middle = pt((from.x + to.x) / 2, (from.y + to.y) / 2);
        let away = |w: &[Point]| if w.len() == 4 { (w[1].x - middle.x).abs().min((w[1].y - middle.y).abs()) } else { 0 };
        ways.into_iter().map(|w| (self.cost(&w), w)).min_by_key(|(c, w)| (*c, away(w))).expect("there is always a way")
    }

    /// What it would touch between its two ends.
    pub(crate) fn cost(&self, way: &[Point]) -> Cost {
        let (first, last) = (way[0], way[way.len() - 1]);
        let mut c = Cost::default();
        for s in way.windows(2) {
            let (a, b) = (s[0], s[1]);
            let (l, r, t, m) = (a.x.min(b.x), a.x.max(b.x), a.y.min(b.y), a.y.max(b.y));
            let on = |p: Point| l <= p.x && p.x <= r && t <= p.y && p.y <= m;
            let steps = (r - l + m - t) as u32;
            c.length_and_corners += steps;
            // Looking at each place of a short wire is faster than at all pins of a large sheet.
            if (steps as usize) < self.touching.len() {
                let d = pt((b.x - a.x).signum(), (b.y - a.y).signum());
                c.touches += (0..=steps as i32).map(|i| pt(a.x + d.x * i, a.y + d.y * i)).filter(|p| *p != first && *p != last && self.touching.contains(p)).count() as u32;
            } else {
                c.touches += self.touching.iter().filter(|p| **p != first && **p != last && on(**p)).count() as u32;
            }
            // Its own corners would also connect to a wire below them.
            for p in [a, b].into_iter().filter(|p| *p != first && *p != last) {
                c.touches += self.wires.iter().filter(|(x, y)| x.x.min(y.x) <= p.x && p.x <= x.x.max(y.x) && x.y.min(y.y) <= p.y && p.y <= x.y.max(y.y)).count() as u32;
            }
            // Along an edge counts as well, because nobody could see the wire there.
            let meets = |low: i32, high: i32, from: f32, to: f32| if low == high { low as f32 >= from && low as f32 <= to } else { (low as f32) < to && high as f32 > from };
            c.bodies += self.bodies.iter().filter(|(bl, bt, br, bb)| meets(l, r, *bl, *br) && meets(t, m, *bt, *bb)).count() as u32;
        }
        // Back over its own way.
        for s in way.windows(3) {
            let (d, e) = (s[1] - s[0], s[2] - s[1]);
            c.touches += u32::from(d.x * e.x + d.y * e.y < 0);
        }
        c.length_and_corners += 3 * (way.len() as u32 - 2);
        c
    }
}
