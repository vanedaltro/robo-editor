//! Everything on a sheet as strokes and texts in grid units, for front ends to paint. They
//! choose the colours by [`Ink`], and need to know nothing about symbols.

use super::edit::LETTER;
use super::symbols::Shape;
use super::{Label, LabelKind, Library, Part, Point, Schematic, Sheet, Symbol, Wire};
use std::collections::HashMap;

/// What something is, for its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ink {
    Symbol,
    Wire,
    /// Wires for several bits, to be drawn thick.
    Bus,
    Junction,
    /// The open end of a pin.
    Pin,
    /// Net names, ports, ground and supplies.
    Label,
    Name,
    Value,
    PinName,
    Directive,
    Note,
    /// A part whose symbol is not there.
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Centre,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Shape(Shape),
    /// One line. `y` is its middle, and `side` says which side of the text is at `x`. The
    /// letters are `size` grid units high with their line.
    Text { x: f32, y: f32, text: String, side: Side, size: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    /// The part, wire, label, directive or note. 0 for junctions.
    pub id: u32,
    pub ink: Ink,
    pub what: What,
}

/// The size of names and values.
const SMALL: f32 = 0.85;

/// A symbol turned and moved to its place. Also for a palette, with `Part::default()`.
pub fn shapes(symbol: &Symbol, part: &Part) -> Vec<Shape> {
    let (ox, oy) = (part.at.x as f32, part.at.y as f32);
    let place = |x: f32, y: f32| {
        let (x, y) = part.turned(x, y);
        (x + ox, y + oy)
    };
    let all = |p: &[(f32, f32)]| p.iter().map(|(x, y)| place(*x, *y)).collect();
    symbol
        .shapes
        .iter()
        .map(|s| match s {
            Shape::Line(p) => Shape::Line(all(p)),
            Shape::Fill(p) => Shape::Fill(all(p)),
            Shape::Circle { x, y, r } => {
                let (x, y) = place(*x, *y);
                Shape::Circle { x, y, r: *r }
            }
            Shape::Arc { x, y, r, from, to } => {
                let (x, y) = place(*x, *y);
                let (from, to) = if part.mirror { (180. - to, 180. - from) } else { (*from, *to) };
                let turn = 90. * (part.turn % 4) as f32;
                Shape::Arc { x, y, r: *r, from: from + turn, to: to + turn }
            }
            Shape::Text { x, y, text } => {
                let (x, y) = place(*x, *y);
                Shape::Text { x, y, text: text.clone() }
            }
        })
        .collect()
}

/// Where the name and the value of a part go: beside it, or above and below if a pin is in the way.
pub(super) fn captions(part: &Part, symbol: &Symbol) -> [(f32, f32, Side); 2] {
    let (l, t, r, b) = symbol.turned_body(part);
    let (cx, cy) = ((l + r) / 2., (t + b) / 2.);
    if symbol.id.contains(':') || symbol.pins.len() > 5 {
        return [(l, t - 0.5, Side::Left), (l, b + 0.6, Side::Left)];
    }
    let pins: Vec<(f32, f32)> = part.pins(symbol).map(|p| (p.x as f32, p.y as f32)).collect();
    // Pins next to the body on the right, above and below it.
    let beside = pins.iter().find(|p| p.0 > r && p.1 > t && p.1 < b);
    let within = |p: &&(f32, f32)| p.0 >= l && p.0 <= r;
    let above = pins.iter().filter(within).find(|p| p.1 < cy && p.1 <= t);
    let below = pins.iter().filter(within).any(|p| p.1 > cy && p.1 >= b);
    match (beside, above) {
        (None, _) => {
            let x = pins.iter().map(|p| p.0).fold(r, f32::max) + 0.35;
            [(x, cy - 0.45, Side::Left), (x, cy + 0.45, Side::Left)]
        }
        // In the corner between two pins, as on an op-amp.
        (Some(right), Some(up)) => [(up.0 + 0.6, (t + 0.2).min(right.1 - 0.8), Side::Left), (up.0 + 0.6, (b - 0.2).max(right.1 + 0.8), Side::Left)],
        (_, None) if below => [(cx, t - 1.4, Side::Centre), (cx, t - 0.5, Side::Centre)],
        _ => [(cx, t - 0.5, Side::Centre), (cx, b + 0.6, Side::Centre)],
    }
}

/// Places where three or more wires and pins meet, to be drawn as a dot. Crossings without a
/// dot are not connected.
pub fn junctions(sheet: &Sheet, library: &Library) -> Vec<Point> {
    let mut meet: HashMap<Point, u32> = HashMap::new();
    for w in &sheet.wires {
        *meet.entry(w.from).or_default() += 1;
        *meet.entry(w.to).or_default() += 1;
    }
    for p in &sheet.parts {
        for at in library.get(&p.symbol).into_iter().flat_map(|s| p.pins(s)) {
            *meet.entry(at).or_default() += 1;
        }
    }
    // Wires that go on through a place count twice. Sorted, so that a large sheet stays fast.
    let mut places: Vec<Point> = meet.keys().copied().collect();
    places.sort_by_key(|p| (p.y, p.x));
    let mut columns = places.clone();
    columns.sort();
    for w in &sheet.wires {
        let (a, b) = (w.from.min(w.to), w.from.max(w.to));
        let range = if w.level() {
            let start = places.partition_point(|p| (p.y, p.x) <= (a.y, a.x));
            places[start..].iter().take_while(|p| p.y == a.y && p.x < b.x).copied().collect::<Vec<_>>()
        } else {
            let start = columns.partition_point(|p| *p <= a);
            columns[start..].iter().take_while(|p| p.x == a.x && p.y < b.y).copied().collect()
        };
        for p in range {
            *meet.get_mut(&p).expect("just listed") += 2;
        }
    }
    let mut out: Vec<Point> = meet.into_iter().filter(|(_, n)| *n > 2).map(|(p, _)| p).collect();
    out.sort();
    out
}

/// The whole sheet. Later things lie on top.
pub fn sheet(sheet: &Sheet, library: &Library) -> Vec<Drawn> {
    let mut out = Vec::new();
    let buses = super::nets::bus_wires(sheet, library);
    for w in &sheet.wires {
        out.push(Drawn { ink: if buses.contains(&w.id) { Ink::Bus } else { Ink::Wire }, ..wire(w) });
    }
    for p in &sheet.parts {
        out.extend(part(p, library));
    }
    // Pins that nothing touches get a small circle.
    let mut touched: std::collections::HashSet<Point> = sheet.labels.iter().map(|l| l.at).collect();
    let mut once = std::collections::HashSet::new();
    let pins: Vec<(u32, Point)> = sheet.parts.iter().flat_map(|p| library.get(&p.symbol).into_iter().flat_map(|s| p.pins(s)).map(|at| (p.id, at))).collect();
    touched.extend(pins.iter().map(|p| p.1).filter(|at| !once.insert(*at)));
    let mut rows: HashMap<(bool, i32), Vec<&Wire>> = HashMap::new();
    for w in &sheet.wires {
        rows.entry((w.level(), if w.level() { w.from.y } else { w.from.x })).or_default().push(w);
    }
    let on_wire = |p: Point| [(true, p.y), (false, p.x)].iter().filter_map(|k| rows.get(k)).flatten().any(|w| w.touches(p));
    for (id, at) in pins {
        if !touched.contains(&at) && !on_wire(at) {
            out.push(Drawn { id, ink: Ink::Pin, what: What::Shape(Shape::Circle { x: at.x as f32, y: at.y as f32, r: 0.18 }) });
        }
    }
    for p in junctions(sheet, library).into_iter().filter(|p| sheet.junction(*p).is_none()) {
        out.push(dot(0, p));
    }
    for l in &sheet.labels {
        out.extend(label(l));
    }
    let lines = |out: &mut Vec<Drawn>, id: u32, ink: Ink, at: Point, text: &str| {
        out.extend(text.lines().enumerate().map(|(i, t)| Drawn { id, ink, what: What::Text { x: at.x as f32, y: (at.y + i as i32) as f32, text: t.into(), side: Side::Left, size: 1. } }));
    };
    for d in &sheet.directives {
        lines(&mut out, d.id, Ink::Directive, d.at, &d.text);
    }
    for n in &sheet.notes {
        lines(&mut out, n.id, Ink::Note, n.at, &n.text);
    }
    out
}

fn dot(id: u32, p: Point) -> Drawn {
    Drawn { id, ink: Ink::Junction, what: What::Shape(Shape::Circle { x: p.x as f32, y: p.y as f32, r: 0.16 }) }
}

pub fn wire(w: &Wire) -> Drawn {
    Drawn { id: w.id, ink: Ink::Wire, what: What::Shape(Shape::Line(vec![(w.from.x as f32, w.from.y as f32), (w.to.x as f32, w.to.y as f32)])) }
}

/// One part with its texts, also for the one at the cursor.
pub fn part(p: &Part, library: &Library) -> Vec<Drawn> {
    let (x, y) = (p.at.x as f32, p.at.y as f32);
    let text = |ink: Ink, (x, y, side): (f32, f32, Side), text: String| Drawn { id: p.id, ink, what: What::Text { x, y, text, side, size: SMALL } };
    let Some(symbol) = library.get(&p.symbol) else {
        let frame = Shape::Line(vec![(x - 1., y - 1.), (x + 1., y - 1.), (x + 1., y + 1.), (x - 1., y + 1.), (x - 1., y - 1.)]);
        return vec![Drawn { id: p.id, ink: Ink::Missing, what: What::Shape(frame) }, text(Ink::Missing, (x, y, Side::Centre), "?".into()), text(Ink::Name, (x + 1.3, y, Side::Left), p.name.clone())];
    };
    let mut out: Vec<Drawn> = shapes(symbol, p).into_iter().map(|s| Drawn { id: p.id, ink: Ink::Symbol, what: match s {
        Shape::Text { x, y, text } => What::Text { x, y, text, side: Side::Centre, size: SMALL },
        s => What::Shape(s),
    } }).collect();
    let (l, _, r, _) = symbol.turned_body(p);
    for pin in symbol.pins.iter().filter(|pin| pin.shown) {
        let at = p.place(pin.at);
        let (px, py) = (at.x as f32, at.y as f32);
        let place = if px < l { (l + 0.3, py, Side::Left) } else if px > r { (r - 0.3, py, Side::Right) } else { (px, py + if py < y { 1.6 } else { -1.6 }, Side::Centre) };
        out.push(text(Ink::PinName, place, pin.name.clone()));
    }
    // The leads of a bus are as thick as its wires.
    let (l, t, r, b) = symbol.body;
    for pin in symbol.pins.iter().filter(|pin| pin.name.contains(':') && super::nets::vector(&pin.name).is_some()) {
        let (x, y) = (pin.at.x as f32, pin.at.y as f32);
        let place = |x: f32, y: f32| { let (x, y) = p.turned(x, y); (x + p.at.x as f32, y + p.at.y as f32) };
        out.push(Drawn { id: p.id, ink: Ink::Bus, what: What::Shape(Shape::Line(vec![place(x, y), place(x.clamp(l, r), y.clamp(t, b))])) });
    }
    let [name, value] = captions(p, symbol);
    out.push(text(Ink::Name, name, p.name.clone()));
    let caption = symbol.caption(p);
    if !caption.is_empty() {
        out.push(text(Ink::Value, value, caption));
    }
    out
}

pub fn label(l: &Label) -> Vec<Drawn> {
    // Drawn as if it pointed right, then turned.
    let start = match l.kind { LabelKind::Ground => 1, LabelKind::Power => 3, _ => 0 };
    let turned = Part { at: l.at, turn: (start + l.turn) % 4, ..Part::default() };
    let place = |x: f32, y: f32| {
        let (x, y) = turned.turned(x, y);
        (x + l.at.x as f32, y + l.at.y as f32)
    };
    let line = |p: &[(f32, f32)]| Drawn { id: l.id, ink: Ink::Label, what: What::Shape(Shape::Line(p.iter().map(|(x, y)| place(*x, *y)).collect())) };
    let long = l.text.chars().count() as f32 * LETTER * SMALL;
    let text = |away: f32| {
        let (x, y) = place(away, 0.);
        let (x, side) = match turned.turn { 0 => (x, Side::Left), 2 => (x, Side::Right), _ => (x, Side::Centre) };
        Drawn { id: l.id, ink: Ink::Label, what: What::Text { x, y, text: l.text.clone(), side, size: SMALL } }
    };
    match l.kind {
        LabelKind::Junction => vec![dot(l.id, l.at)],
        LabelKind::Ground => vec![line(&[(0., 0.), (0.5, 0.)]), line(&[(0.5, -0.7), (0.5, 0.7)]), line(&[(0.8, -0.42), (0.8, 0.42)]), line(&[(1.1, -0.15), (1.1, 0.15)])],
        LabelKind::Power => vec![line(&[(0., 0.), (0.6, 0.)]), line(&[(0.6, -0.6), (0.6, 0.6)]), text(1.15)],
        LabelKind::Net => {
            // Above the wire that it lies on.
            let (x, y) = place(0.2, 0.);
            let side = if turned.turn == 2 { Side::Right } else { Side::Left };
            let y = if turned.turn % 2 == 0 { y - 0.55 } else { y };
            vec![Drawn { id: l.id, ink: Ink::Label, what: What::Text { x, y, text: l.text.clone(), side, size: SMALL } }]
        }
        _ => {
            let end = if turned.turn % 2 == 0 { long + 1. } else { 1.6 };
            let (a, b) = (0.5, end);
            let points: &[(f32, f32)] = match l.kind {
                LabelKind::Input => &[(0., 0.), (a, -0.5), (b, -0.5), (b, 0.5), (a, 0.5), (0., 0.)],
                LabelKind::Output => &[(0., 0.), (0., -0.5), (b - 0.4, -0.5), (b, 0.), (b - 0.4, 0.5), (0., 0.5), (0., 0.)],
                _ => &[(0., 0.), (a, -0.5), (b - 0.3, -0.5), (b + 0.2, 0.), (b - 0.3, 0.5), (a, 0.5), (0., 0.)],
            };
            vec![line(points), text(0.45)]
        }
    }
}

/// A picture of a sheet in SVG, for documents. White behind, unless `dark`.
pub fn svg(schematic: &Schematic, index: usize, dark: bool) -> String {
    let library = Library::of(schematic);
    let drawn = schematic.sheets.get(index).map(|s| sheet(s, &library)).unwrap_or_default();
    let (mut l, mut t, mut r, mut b) = (0f32, 0f32, 10f32, 5f32);
    let mut first = true;
    let mut reach = |x: f32, y: f32| {
        if std::mem::take(&mut first) {
            (l, t, r, b) = (x, y, x, y);
        }
        (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
    };
    let mut body = String::new();
    let escape = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    for d in &drawn {
        let colour = match (d.ink, dark) {
            (Ink::Symbol | Ink::Name, false) => "#7a1f1f",
            (Ink::Symbol | Ink::Name, true) => "#e8b0a0",
            (Ink::Wire | Ink::Bus | Ink::Junction, false) => "#1b7a3d",
            (Ink::Wire | Ink::Bus | Ink::Junction, true) => "#6fd08c",
            (Ink::Label, false) => "#1f4fa8",
            (Ink::Label, true) => "#8ab4f8",
            (Ink::Value | Ink::PinName, false) => "#333",
            (Ink::Value | Ink::PinName, true) => "#ddd",
            (Ink::Missing | Ink::Pin, _) => "#d33",
            (Ink::Directive | Ink::Note, false) => "#666",
            (Ink::Directive | Ink::Note, true) => "#aaa",
        };
        let points = |p: &[(f32, f32)]| p.iter().map(|(x, y)| format!("{x:.2},{y:.2}")).collect::<Vec<_>>().join(" ");
        match &d.what {
            What::Shape(Shape::Line(p)) => {
                p.iter().for_each(|(x, y)| reach(*x, *y));
                body.push_str(&format!("<polyline points=\"{}\" stroke=\"{colour}\"{}/>\n", points(p), if d.ink == Ink::Bus { " stroke-width=\"0.3\"" } else { "" }));
            }
            What::Shape(Shape::Fill(p)) => body.push_str(&format!("<polygon points=\"{}\" fill=\"{colour}\"/>\n", points(p))),
            What::Shape(Shape::Circle { x, y, r }) => {
                reach(*x, *y);
                let fill = if d.ink == Ink::Junction { colour } else { "none" };
                body.push_str(&format!("<circle cx=\"{x:.2}\" cy=\"{y:.2}\" r=\"{r}\" stroke=\"{colour}\" fill=\"{fill}\"/>\n"));
            }
            What::Shape(Shape::Arc { x, y, r, from, to }) => {
                let at = |a: f32| (x + r * a.to_radians().cos(), y + r * a.to_radians().sin());
                let ((x0, y0), (x1, y1)) = (at(*from), at(*to));
                body.push_str(&format!("<path d=\"M {x0:.2} {y0:.2} A {r} {r} 0 {} 1 {x1:.2} {y1:.2}\" stroke=\"{colour}\"/>\n", u8::from(to - from > 180.)));
            }
            What::Shape(Shape::Text { .. }) => {}
            What::Text { x, y, text, side, size } => {
                let long = text.chars().count() as f32 * LETTER * size;
                let (anchor, from) = match side { Side::Left => ("start", *x), Side::Centre => ("middle", x - long / 2.), Side::Right => ("end", x - long) };
                reach(from, y - 0.6);
                reach(from + long, y + 0.6);
                body.push_str(&format!("<text x=\"{x:.2}\" y=\"{:.2}\" font-size=\"{:.2}\" text-anchor=\"{anchor}\" fill=\"{colour}\">{}</text>\n", y + size * 0.32, size * 0.95, escape(text)));
            }
        }
    }
    let (w, h) = (r - l + 2., b - t + 2.);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{:.2} {:.2} {w:.2} {h:.2}\" width=\"{:.0}\" height=\"{:.0}\" fill=\"none\" stroke-width=\"0.1\" stroke-linecap=\"round\" stroke-linejoin=\"round\" font-family=\"JetBrains Mono, monospace\">\n<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" fill=\"{}\"/>\n{body}</svg>\n",
        l - 1., t - 1., w * 20., h * 20., l - 1., t - 1., if dark { "#15171c" } else { "#fff" }
    )
}
