//! Where everything in the drawing is. The apps only fill in the colours.

use super::{ANY, Machine, State};

pub type Point = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn center(&self) -> Point {
        [self.x + self.w / 2., self.y + self.h / 2.]
    }
    pub fn contains(&self, p: Point, more: f32) -> bool {
        (self.x - more..=self.x + self.w + more).contains(&p[0]) && (self.y - more..=self.y + self.h + more).contains(&p[1])
    }
}

pub const HEAD: f32 = 34.;
pub const LINE: f32 = 17.;
/// Letters of code that fit in a box.
const LETTERS: usize = 30;

/// The lines of code that a box shows, with the word before each.
pub fn lines(s: &State) -> Vec<(&'static str, String)> {
    [("enter", &s.enter), ("during", &s.during), ("exit", &s.exit)].into_iter().filter_map(|(word, code)| {
        let mut full = code.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//"));
        let first = full.next()?;
        let more = full.next().is_some();
        let mut text: String = first.chars().take(LETTERS).collect();
        if more || first.chars().count() > LETTERS {
            text = text.trim_end_matches(';').to_string() + " …";
        }
        Some((word, text))
    }).collect()
}

pub fn area(s: &State) -> Area {
    let [x, y] = s.at.unwrap_or_default().map(|n| n as f32);
    let lines = lines(s);
    let widest = lines.iter().map(|l| l.1.chars().count() as f32 * 7.2 + 62.).fold(s.name.chars().count() as f32 * 9. + 44., f32::max);
    let body = if lines.is_empty() { 12. } else { lines.len() as f32 * LINE + 12. };
    Area { x, y, w: ((widest / 10.).ceil() * 10.).clamp(130., 320.), h: HEAD + body }
}

/// The sign that stands for every state.
pub fn any_area(m: &Machine) -> Option<Area> {
    let [x, y] = m.any_at.filter(|_| m.has_any())?.map(|n| n as f32);
    Some(Area { x, y, w: 110., h: 34. })
}

pub fn end_area(m: &Machine, name: &str) -> Option<Area> {
    if name == ANY { any_area(m) } else { m.state(name).map(area) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arrow {
    pub points: Vec<Point>,
    /// Where its label is centred, and where a drag bends it.
    pub label: Point,
    /// The direction in which it arrives, of length one.
    pub heading: Point,
}

fn bow(a: Point, c: Point, b: Point, t: f32) -> Point {
    let u = 1. - t;
    [0, 1].map(|i| u * u * a[i] + 2. * u * t * c[i] + t * t * b[i])
}

fn unit(v: Point) -> Point {
    let l = v[0].hypot(v[1]);
    if l < 1e-3 { [1., 0.] } else { [v[0] / l, v[1] / l] }
}

/// How far a line gives way to those there and back, and to more of the same.
fn room(m: &Machine, ix: usize) -> f32 {
    let t = &m.transitions[ix];
    let back = m.transitions.iter().any(|o| o.from == t.to && o.to == t.from);
    let alike = m.transitions.iter().take(ix).filter(|o| o.from == t.from && o.to == t.to).count() as f32;
    let aside = if back { 34. } else { 0. };
    aside + alike * 46.
}

/// The lines of all transitions. `None` for those that miss an end.
pub fn arrows(m: &Machine) -> Vec<Option<Arrow>> {
    m.transitions.iter().enumerate().map(|(ix, t)| {
        let (from, to) = (end_area(m, &t.from)?, end_area(m, &t.to)?);
        let alike = m.transitions.iter().take(ix).filter(|o| o.from == t.from && o.to == t.to).count() as f32;
        if t.from == t.to {
            return Some(around(from, alike, t.bend as f32));
        }
        let (a, b) = (from.center(), to.center());
        let along = unit([b[0] - a[0], b[1] - a[1]]);
        let aside = [along[1], -along[0]];
        let pull = t.bend as f32 + room(m, ix);
        let middle = [0, 1].map(|i| (a[i] + b[i]) / 2. + aside[i] * pull * 2.);
        let whole: Vec<Point> = (0..=48).map(|n| bow(a, middle, b, n as f32 / 48.)).collect();
        let first = whole.iter().rposition(|p| from.contains(*p, 0.)).map_or(0, |i| (i + 1).min(47));
        let last = whole.iter().enumerate().skip(first).find(|(_, p)| to.contains(**p, 2.)).map_or(48, |(i, _)| i);
        let mut points = vec![edge(from, whole[first.saturating_sub(1)], whole[first])];
        points.extend(&whole[first..last.max(first)]);
        points.push(edge(to, whole[last], whole[last.saturating_sub(1)]));
        let n = points.len();
        let before = points[n.saturating_sub(3)];
        Some(Arrow { label: points[n / 2], heading: unit([points[n - 1][0] - before[0], points[n - 1][1] - before[1]]), points })
    }).collect()
}

/// Where the way from a point inside to one outside crosses the edge.
fn edge(area: Area, mut inside: Point, mut outside: Point) -> Point {
    for _ in 0..12 {
        let half = [0, 1].map(|i| (inside[i] + outside[i]) / 2.);
        if area.contains(half, 0.) { inside = half } else { outside = half }
    }
    outside
}

/// A transition back to the same state goes around its right upper corner.
fn around(a: Area, alike: f32, bend: f32) -> Arrow {
    let far = 46. + alike * 34. + bend.abs();
    let (x, y) = (a.x + a.w, a.y);
    let (from, to) = ([x - 34., y], [x, y + 24.]);
    let (c1, c2) = ([x - 20., y - far * 1.9], [x + far * 1.9, y + 10.]);
    let points: Vec<Point> = (0..=24).map(|n| {
        let (t, u) = (n as f32 / 24., 1. - n as f32 / 24.);
        [0, 1].map(|i| u * u * u * from[i] + 3. * u * u * t * c1[i] + 3. * u * t * t * c2[i] + t * t * t * to[i])
    }).collect();
    let n = points.len();
    Arrow { label: points[n / 2], heading: unit([points[n - 1][0] - points[n - 3][0], points[n - 1][1] - points[n - 3][1]]), points }
}

fn distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0., 1.);
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Item {
    State(String),
    Any,
    Transition(usize),
}

/// What is at a point. `near` is how far off a line still counts.
pub fn hit(m: &Machine, p: Point, near: f32) -> Option<Item> {
    if let Some(s) = m.states.iter().rev().find(|s| area(s).contains(p, 0.)) {
        return Some(Item::State(s.name.clone()));
    }
    if any_area(m).is_some_and(|a| a.contains(p, 0.)) {
        return Some(Item::Any);
    }
    let mut best: Option<(f32, usize)> = None;
    for (ix, a) in arrows(m).iter().enumerate() {
        let Some(a) = a else { continue };
        let wide = m.line(&m.transitions[ix]).chars().count() as f32 * 3.6 + 6.;
        let on_label = (p[0] - a.label[0]).abs() < wide && (p[1] - a.label[1]).abs() < 11.;
        let d = if on_label { 0. } else { a.points.windows(2).map(|w| distance(p, w[0], w[1])).fold(f32::MAX, f32::min) };
        if d <= near && best.is_none_or(|b| d < b.0) {
            best = Some((d, ix));
        }
    }
    best.map(|b| Item::Transition(b.1))
}

/// The bend that brings the middle of a transition to a point.
pub fn bend_to(m: &Machine, ix: usize, p: Point) -> Option<i32> {
    let t = m.transitions.get(ix)?;
    let (from, to) = (end_area(m, &t.from)?, end_area(m, &t.to)?);
    if t.from == t.to {
        let corner = [from.x + from.w, from.y];
        return Some(((p[0] - corner[0]).hypot(p[1] - corner[1]) - 46.).clamp(0., 600.) as i32);
    }
    let (a, b) = (from.center(), to.center());
    let along = unit([b[0] - a[0], b[1] - a[1]]);
    let off = (p[0] - (a[0] + b[0]) / 2.) * along[1] - (p[1] - (a[1] + b[1]) / 2.) * along[0];
    // Close to straight is meant to be straight.
    let bend = off - room(m, ix);
    Some(if bend.abs() < 6. { 0 } else { bend.clamp(-1_000., 1_000.) as i32 })
}

/// Everything that is drawn.
pub fn bounds(m: &Machine) -> Option<Area> {
    let mut all: Vec<Area> = m.states.iter().map(area).chain(any_area(m)).collect();
    all.extend(arrows(m).into_iter().flatten().flat_map(|a| a.points).map(|p| Area { x: p[0], y: p[1], w: 0., h: 0. }));
    let first = *all.first()?;
    let (mut a, mut b) = ([first.x, first.y], [first.x, first.y]);
    for r in all {
        a = [a[0].min(r.x), a[1].min(r.y)];
        b = [b[0].max(r.x + r.w), b[1].max(r.y + r.h)];
    }
    Some(Area { x: a[0], y: a[1], w: b[0] - a[0], h: b[1] - a[1] })
}

fn plain(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The drawing as a picture for a page or a document.
pub fn svg(m: &Machine) -> String {
    let b = bounds(m).unwrap_or(Area { x: 0., y: 0., w: 100., h: 60. });
    let (x, y, w, h) = (b.x - 60., b.y - 40., b.w + 120., b.h + 80.);
    let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x:.0} {y:.0} {w:.0} {h:.0}\" width=\"{w:.0}\" height=\"{h:.0}\" font-family=\"sans-serif\">\n");
    out += &format!("<rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{w:.0}\" height=\"{h:.0}\" fill=\"#fff\"/>\n");
    let arrows = arrows(m);
    for a in arrows.iter().flatten() {
        let way: Vec<String> = a.points.iter().map(|p| format!("{:.1},{:.1}", p[0], p[1])).collect();
        out += &format!("<polyline points=\"{}\" fill=\"none\" stroke=\"#456\" stroke-width=\"1.6\"/>\n", way.join(" "));
        let tip: Vec<String> = tip(a, 10.).iter().map(|p| format!("{:.1},{:.1}", p[0], p[1])).collect();
        out += &format!("<polygon points=\"{}\" fill=\"#456\"/>\n", tip.join(" "));
    }
    for s in &m.states {
        let a = area(s);
        let first = s.name == m.start;
        out += &format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"10\" fill=\"#f6faf8\" stroke=\"{}\" stroke-width=\"{}\"/>\n", a.x, a.y, a.w, a.h, if first { "#1f7a55" } else { "#567" }, if first { 2.5 } else { 1.5 });
        out += &format!("<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" font-size=\"15\" font-weight=\"600\">{}</text>\n", a.center()[0], a.y + 22., plain(&s.name));
        for (n, (word, code)) in lines(s).iter().enumerate() {
            let y = a.y + HEAD + 12. + n as f32 * LINE;
            out += &format!("<text x=\"{}\" y=\"{y}\" font-size=\"11\" fill=\"#678\">{word}</text><text x=\"{}\" y=\"{y}\" font-size=\"11\" font-family=\"monospace\">{}</text>\n", a.x + 10., a.x + 52., plain(code));
        }
    }
    if let Some(a) = any_area(m) {
        out += &format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"17\" fill=\"#345\"/><text x=\"{}\" y=\"{}\" text-anchor=\"middle\" font-size=\"13\" fill=\"#fff\">Any state</text>\n", a.x, a.y, a.w, a.h, a.center()[0], a.y + 22.);
    }
    for (a, t) in arrows.iter().zip(&m.transitions) {
        let (Some(a), label) = (a, m.line(t)) else { continue };
        if !label.is_empty() {
            let w = label.chars().count() as f32 * 6.6 + 10.;
            out += &format!("<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{w:.1}\" height=\"18\" rx=\"4\" fill=\"#fff\"/><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"12\" fill=\"#234\">{}</text>\n", a.label[0] - w / 2., a.label[1] - 9., a.label[0], a.label[1] + 4., plain(&label));
        }
    }
    out + "</svg>\n"
}

/// The three corners of an arrow's head.
pub fn tip(a: &Arrow, size: f32) -> [Point; 3] {
    let end = a.points.last().copied().unwrap_or_default();
    let ([dx, dy], half) = (a.heading, size * 0.45);
    let back = [end[0] - dx * size, end[1] - dy * size];
    [end, [back[0] - dy * half, back[1] + dx * half], [back[0] + dy * half, back[1] - dx * half]]
}
