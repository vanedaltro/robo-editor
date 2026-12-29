//! A schematic without buses, for programs whose parts cannot have a pin for a whole vector.

use super::nets::{self, vector};
use super::symbols::BUSES;
use super::{Connections, Label, LabelKind, Library, Part, Point, Schematic, Sheet, edit, pt};
use std::borrow::Cow;
use std::collections::HashSet;

/// The same circuit with a pin for each bit. Names at these pins take the place of the thick
/// wires. Everything else stays where it is, except parts that would not fit there any more.
pub fn without_buses(s: &Schematic) -> Cow<'_, Schematic> {
    let old = Library::of(s);
    let wired: Vec<Connections> = s.sheets.iter().map(|s| nets::connections(s, &old)).collect();
    if wired.iter().flat_map(|c| &c.nets).all(|n| n.bits.is_empty()) {
        return Cow::Borrowed(s);
    }
    let mut out = s.clone();
    let mut next = s.next_id();
    for (sheet, c) in out.sheets.iter_mut().zip(&wired) {
        let (left, top, ..) = edit::bounds(sheet, &old, &sheet.ids().collect()).unwrap_or_default();
        let bus = |of: Option<&usize>| of.is_some_and(|n| !c.nets[*n].bits.is_empty());
        let mut ports = Vec::new();
        for l in sheet.labels.iter().filter(|l| l.kind.is_port()) {
            for bit in vector(&l.text).unwrap_or_default() {
                let at = pt(left as i32 - 8, top as i32 + 2 * ports.len() as i32);
                ports.push(Label { id: next, text: bit, at, turn: 2, ..l.clone() });
                next += 1;
            }
        }
        sheet.wires.retain(|w| !bus(c.of_wire.get(&w.id)));
        sheet.labels.retain(|l| !bus(c.of_label.get(&l.id)));
        sheet.labels.extend(ports);
        for p in &mut sheet.parts {
            if let Some(name) = p.symbol.strip_prefix(BUSES) {
                p.symbol = format!("va:{name}");
            }
        }
    }
    let new = Library::of(&out);
    for ((sheet, before), c) in out.sheets.iter_mut().zip(&s.sheets).zip(&wired) {
        for p in &before.parts {
            let (Some(was), Some(is)) = (old.get(&p.symbol), sheet.part(p.id).and_then(|p| new.get(&p.symbol))) else { continue };
            if was.pins == is.pins {
                continue;
            }
            let label = |name: &str, at: Point, id: u32| match name {
                "0" => Label { id, kind: LabelKind::Ground, text: String::new(), at, turn: 0 },
                _ => Label { id, kind: LabelKind::Net, text: name.into(), at, turn: 0 },
            };
            let part = sheet.parts.iter_mut().find(|o| o.id == p.id).expect("just seen");
            // Away first, so that it does not stand in its own way.
            part.at = pt(1 << 20, 1 << 20);
            let part = part.clone();
            // The wires that lead to where its pins were lead to a name now.
            for (i, at) in p.pins(was).enumerate() {
                let net = &c.nets[c.of_pin[&(p.id, i)]];
                if net.bits.is_empty() && touched(sheet, &new, at) {
                    sheet.labels.push(label(&net.name, at, next));
                    next += 1;
                }
            }
            let mut at = p.at;
            if !free(sheet, &new, &Part { at, ..part.clone() }) {
                let others: HashSet<u32> = sheet.ids().filter(|id| *id != p.id).collect();
                let (left, _, _, bottom) = edit::bounds(sheet, &new, &others.into_iter().collect()).unwrap_or_default();
                let (l, t, ..) = is.extent(&Part { at: Point::default(), ..part });
                at = pt((left - l).ceil() as i32 + 6, (bottom - t).ceil() as i32 + 4);
            }
            sheet.parts.iter_mut().find(|o| o.id == p.id).expect("just seen").at = at;
            let placed = sheet.part(p.id).expect("just seen").clone();
            let names: Vec<(String, String)> = was.pins.iter().enumerate().flat_map(|(i, pin)| {
                let bits = vector(&pin.name).unwrap_or_else(|| vec![pin.name.clone()]);
                let nodes = c.nodes(p.id, i, bits.len());
                bits.into_iter().zip(nodes).filter_map(|(bit, n)| Some((bit, c.nets[n?].name.clone()))).collect::<Vec<_>>()
            }).collect();
            for (pin, at) in is.pins.iter().zip(placed.pins(is)) {
                let Some((_, name)) = names.iter().find(|n| n.0.eq_ignore_ascii_case(&pin.name)) else { continue };
                sheet.labels.push(label(name, at, next));
                next += 1;
            }
        }
    }
    Cow::Owned(out)
}

fn touched(sheet: &Sheet, library: &Library, at: Point) -> bool {
    sheet.wires.iter().any(|w| w.touches(at)) || sheet.labels.iter().any(|l| l.at == at) || sheet.parts.iter().any(|p| library.get(&p.symbol).is_some_and(|s| p.pins(s).any(|o| o == at)))
}

/// Whether a part touches nothing else at its place.
fn free(sheet: &Sheet, library: &Library, part: &Part) -> bool {
    let Some(symbol) = library.get(&part.symbol) else { return true };
    let (l, t, r, b) = symbol.extent(part);
    let clear = |(x, y, to_x, to_y): (f32, f32, f32, f32)| to_x < l || x > r || to_y < t || y > b;
    let wire = |a: Point, b: Point| (a.x.min(b.x) as f32, a.y.min(b.y) as f32, a.x.max(b.x) as f32, a.y.max(b.y) as f32);
    sheet.wires.iter().all(|w| clear(wire(w.from, w.to)))
        && sheet.labels.iter().all(|l| clear(wire(l.at, l.at)))
        && sheet.parts.iter().filter(|o| o.id != part.id).all(|o| library.get(&o.symbol).is_none_or(|s| clear(s.extent(o))))
}
