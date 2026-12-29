//! Voltages and currents on the drawing: how the nets and parts of an open sheet are called in
//! the whole circuit, and where there is room for a number.

use super::stage::text_box;
use solder_core::schematic::draw::{Drawn, Ink, Side, What};
use solder_core::schematic::edit::LETTER;
use solder_core::schematic::nets::{self, Net};
use solder_core::schematic::symbols::Shape;
use solder_core::schematic::{Library, Netlist, Schematic, Sheet};
use solder_core::spice::{Data, Operating, Plot, Vector, measure, value};

type P = (f32, f32);
type Area = (f32, f32, f32, f32);

/// A way through the sheets: each sheet with the part that was entered there.
pub type Path = Vec<(usize, u32)>;

/// One way from the circuit to a sheet that was opened without entering a part.
pub fn way_to(s: &Schematic, sheet: usize) -> Option<Path> {
    fn go(s: &Schematic, from: usize, to: usize, way: &mut Path) -> bool {
        if from == to {
            return true;
        }
        for p in &s.sheets[from].parts {
            let Some(next) = p.symbol.strip_prefix("sheet:").and_then(|n| s.sheet_named(n)) else { continue };
            // A sheet inside itself is a mistake that others report.
            if way.iter().any(|(w, _)| *w == next) {
                continue;
            }
            way.push((from, p.id));
            if go(s, next, to, way) {
                return true;
            }
            way.pop();
        }
        false
    }
    let mut way = Path::new();
    go(s, 0, sheet, &mut way).then_some(way)
}

/// The names of the open sheet's things in the whole circuit.
pub struct Names<'a> {
    pub schematic: &'a Schematic,
    pub library: &'a Library,
    pub netlist: &'a Netlist,
    pub path: &'a [(usize, u32)],
    pub sheet: usize,
}

impl Names<'_> {
    fn inside(&self, path: &[(usize, u32)]) -> String {
        path.iter().filter_map(|(_, part)| self.netlist.spice_name(*part)).map(|n| format!("{n}.")).collect()
    }
    /// The net as the simulator calls it. A net at a port is the one outside.
    pub fn net(&self, net: usize) -> Option<String> {
        self.net_in(self.path, self.sheet, net)
    }
    fn net_in(&self, path: &[(usize, u32)], sheet: usize, net: usize) -> Option<String> {
        let n = self.netlist.connections.get(sheet)?.nets.get(net)?;
        let Some(((outer, part), before)) = path.split_last().filter(|_| !n.global && n.name != "0") else { return Some(n.name.clone()) };
        let s = &self.schematic.sheets[sheet];
        let port = |n: &Net| n.labels.iter().filter_map(|l| s.label(*l)).find(|l| l.kind.is_port());
        // A bit of a bus that leads outside.
        let within = || self.netlist.connections[sheet].nets.iter().find_map(|b| Some((port(b)?, b.bits.iter().position(|b| *b == net)?, b.bits.len())));
        if let Some((port, bit)) = port(n).map(|p| (p, None)).or_else(|| within().map(|(p, at, of)| (p, Some((at, of))))) {
            let around = self.schematic.part(*part)?.1;
            let pin = self.library.get(&around.symbol)?.pins.iter().position(|p| p.name.eq_ignore_ascii_case(&port.text))?;
            let around = self.netlist.connections.get(*outer)?;
            let net = match bit {
                Some((at, of)) => (*around.nodes(*part, pin, of).get(at)?)?,
                None => *around.of_pin.get(&(*part, pin))?,
            };
            return self.net_in(before, *outer, net);
        }
        Some(format!("{}{}", self.inside(path), n.name))
    }
    /// The bits of a bus for the simulator, and the voltage of a one. None for a single wire.
    pub fn bits(&self, net: usize) -> Option<(Vec<String>, f64)> {
        let n = self.netlist.connections.get(self.sheet)?.nets.get(net).filter(|n| !n.bits.is_empty())?;
        let bits = n.bits.iter().map(|b| self.net(*b)).collect::<Option<_>>()?;
        Some((bits, nets::high(&self.schematic.sheets[self.sheet], n)))
    }
    /// What plots a net.
    pub fn curve(&self, net: usize) -> Option<String> {
        let name = self.net(net)?;
        let Some((bits, high)) = self.bits(net) else { return Some(format!("v({name})")) };
        Some(nets::curve("", &name, &bits, high))
    }
    /// The part as the simulator calls it: `R1`, or `r.X1.R1` inside of X1.
    pub fn part(&self, id: u32) -> Option<String> {
        let own = self.netlist.spice_name(id)?;
        if self.path.is_empty() {
            return Some(own.into());
        }
        Some(format!("{}.{}{own}", own.chars().next()?.to_ascii_lowercase(), self.inside(self.path)))
    }
}

/// The state at one place of the axis, such as a moment.
pub fn at(plot: &Plot, x: f64) -> Operating {
    let axis = match plot.axis.as_ref().map(|a| &a.data) {
        Some(Data::Real(x)) => x,
        _ => return plot.operating(),
    };
    let vectors = plot.vectors.iter().filter_map(|v| {
        let Data::Real(y) = &v.data else { return None };
        Some(Vector { name: v.name.clone(), unit: v.unit.clone(), data: Data::Real(vec![measure::value_at(axis, y, x)?]) })
    });
    Plot { vectors: vectors.collect(), axis: None, kind: plot.kind, title: String::new(), step: Vec::new() }.operating()
}

/// A number on the drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub at: P,
    pub side: Side,
    pub text: String,
    /// A current, and not a voltage.
    pub amps: bool,
}

/// The size of the letters against those of a part's value.
pub const SIZE: f32 = 0.86;

/// The voltages of all nets and the currents of all parts, where there is room.
pub fn place(sheet: &Sheet, drawn: &[Drawn], names: &Names, op: &Operating) -> Vec<Reading> {
    let mut taken = Taken::new(drawn);
    let mut out = Vec::new();
    let mut put = |spots: Vec<(P, Side)>, text: String, amps: bool| {
        if let Some((at, side)) = taken.find(&spots, &text) {
            out.push(Reading { at, side, text, amps });
        }
    };
    let all = names.netlist.connections.get(names.sheet).map(|c| c.nets.as_slice()).unwrap_or_default();
    for (i, net) in all.iter().enumerate().filter(|(_, n)| n.name != "0") {
        let text = match names.bits(i) {
            Some((bits, high)) => bits.iter().map(|b| op.net(b)).collect::<Option<Vec<f64>>>().map(|v| nets::number(&v, high)),
            // The bus says it for the bits that have no wire of their own.
            None if net.wires.is_empty() && net.labels.is_empty() && all.iter().any(|b| b.bits.contains(&i)) => None,
            None => names.net(i).and_then(|n| op.net(&n)).map(|v| show(v, "V")),
        };
        let Some(text) = text else { continue };
        let mut wires: Vec<_> = net.wires.iter().filter_map(|w| sheet.wire(*w)).collect();
        wires.sort_by_key(|w| -(w.from.x - w.to.x).abs().max((w.from.y - w.to.y).abs()) * 2 - i32::from(w.level()));
        let mut spots = Vec::new();
        for w in wires.iter().take(6) {
            let (a, b) = ((w.from.x as f32, w.from.y as f32), (w.to.x as f32, w.to.y as f32));
            for part in [0.5, 0.25, 0.75] {
                let (x, y) = (a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part);
                if w.level() {
                    spots.extend([((x, y - 0.72), Side::Centre), ((x, y + 0.76), Side::Centre)]);
                } else {
                    spots.extend([((x + 0.35, y), Side::Left), ((x - 0.35, y), Side::Right)]);
                }
            }
        }
        // Without wires, beside a name or a pin.
        let ends = net.labels.iter().filter_map(|l| sheet.label(*l)).map(|l| l.at);
        let pins = net.pins.iter().filter_map(|(part, pin)| {
            let p = sheet.part(*part)?;
            p.pins(names.library.get(&p.symbol)?).nth(*pin)
        });
        for p in ends.chain(pins).take(6) {
            let (x, y) = (p.x as f32, p.y as f32);
            spots.extend([((x + 0.4, y - 0.3), Side::Left), ((x - 0.4, y - 0.3), Side::Right), ((x + 0.4, y + 0.6), Side::Left), ((x - 0.4, y + 0.6), Side::Right)]);
        }
        put(spots, text, false);
    }
    for p in &sheet.parts {
        let Some(i) = names.part(p.id).and_then(|n| op.current(&n)) else { continue };
        // Nothing flows through a capacitor at rest, and saying so at each one is noise.
        if i.abs() < 1e-12 {
            continue;
        }
        let texts: Vec<Area> = drawn.iter().filter(|d| d.id == p.id && matches!(d.ink, Ink::Name | Ink::Value)).filter_map(text_box).collect();
        let mut spots = Vec::new();
        if let Some(b) = texts.iter().copied().reduce(join) {
            spots.extend([((b.0, b.3 + 0.55), Side::Left), ((b.0, b.1 - 0.55), Side::Left), ((b.2 + 0.4, b.3 - 0.5), Side::Left)]);
        }
        if let Some(b) = drawn.iter().filter(|d| d.id == p.id).filter_map(shape_box).reduce(join) {
            let y = (b.1 + b.3) / 2.;
            for y in [y, y - 1.1, y + 1.1] {
                spots.extend([((b.0 - 0.4, y), Side::Right), ((b.2 + 0.4, y), Side::Left)]);
            }
            spots.push((((b.0 + b.2) / 2., b.3 + 0.8), Side::Centre));
        }
        put(spots, show(i, "A"), true);
    }
    out
}

/// Three digits are enough on a drawing. What is only an error of the calculation is zero.
pub fn show(v: f64, unit: &str) -> String {
    let least = if unit == "A" { 1e-13 } else { 1e-9 };
    if v.abs() < least || !v.is_finite() {
        return value::show(0., unit);
    }
    let digits = 10f64.powi(2 - v.abs().log10().floor() as i32);
    value::show((v * digits).round() / digits, unit)
}

fn join(a: Area, b: Area) -> Area {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}
fn shape_box(d: &Drawn) -> Option<Area> {
    match &d.what {
        What::Shape(Shape::Line(p) | Shape::Fill(p)) => p.iter().map(|p| (p.0, p.1, p.0, p.1)).reduce(join),
        What::Shape(Shape::Circle { x, y, r } | Shape::Arc { x, y, r, .. }) => Some((x - r, y - r, x + r, y + r)),
        _ => None,
    }
}

/// What is on the drawing already, with how bad it is to cover it.
struct Taken(Vec<(Area, u32)>);

impl Taken {
    fn new(drawn: &[Drawn]) -> Self {
        let mut all = Vec::new();
        for d in drawn {
            match (&d.what, d.ink) {
                (What::Text { .. }, _) => all.extend(text_box(d).map(|b| (b, 10))),
                // Piece by piece, because the box of a wire with a corner is mostly empty.
                (What::Shape(Shape::Line(p)), ink) => {
                    let cost = if matches!(ink, Ink::Wire | Ink::Bus) { 3 } else { 6 };
                    all.extend(p.windows(2).map(|w| ((w[0].0.min(w[1].0), w[0].1.min(w[1].1), w[0].0.max(w[1].0), w[0].1.max(w[1].1)), cost)));
                }
                _ => all.extend(shape_box(d).map(|b| (b, 6))),
            }
        }
        Self(all)
    }

    /// The first of the best places, which is taken from then on. None if a text would be covered.
    fn find(&mut self, spots: &[(P, Side)], text: &str) -> Option<(P, Side)> {
        // Room for the longest one, so that it stays while the number changes.
        let wide = text.chars().count().max(7) as f32 * LETTER * SIZE;
        let area = |((x, y), side): (P, Side)| {
            let l = match side { Side::Left => x, Side::Centre => x - wide / 2., Side::Right => x - wide };
            (l, y - 0.5, l + wide, y + 0.5)
        };
        let cost = |a: Area| -> u32 { self.0.iter().filter(|(b, _)| a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1).map(|b| b.1).sum() };
        let (best, spot) = spots.iter().map(|s| (cost(area(*s)), *s)).min_by_key(|s| s.0)?;
        if best >= 10 {
            return None;
        }
        self.0.push((area(spot), 10));
        Some(spot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::schematic::{Editor, LabelKind, Part, draw, examples, pt};
    use solder_core::spice::PlotKind;

    #[test]
    fn numbers_cover_no_text() {
        for e in examples::EXAMPLES {
            let mut ed = Editor::new((e.build)());
            let n = ed.netlist();
            let mut op = Operating::default();
            op.nets.extend(n.connections[0].nets.iter().map(|n| (n.name.clone(), -11.96)));
            for p in &ed.sheet().parts {
                op.devices.insert(n.spice_name(p.id).unwrap().to_lowercase(), [("i".to_string(), -1.234e-3)].into());
            }
            let drawn = draw::sheet(ed.sheet(), ed.library());
            let names = Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &[], sheet: 0 };
            let all = place(ed.sheet(), &drawn, &names, &op);
            let volts = all.iter().filter(|r| !r.amps).count();
            assert_eq!(volts, n.connections[0].nets.iter().filter(|n| n.name != "0").count(), "{}", e.slug);
            assert!(all.len() - volts >= ed.sheet().parts.len() - 1, "{}: {} of {}", e.slug, all.len() - volts, ed.sheet().parts.len());
        }
    }

    #[test]
    fn names_go_through_the_sheets() {
        let mut ed = Editor::new(Schematic::default());
        let mut inner = Sheet::named("half");
        inner.parts.push(Part { id: 100, symbol: "resistor".into(), name: "R1".into(), at: pt(0, 0), ..Part::default() });
        ed.edit(|s| s.sheets.push(inner));
        ed.open_sheet(1);
        ed.place_label(LabelKind::Input, "a", pt(0, -2), 0);
        let mut x = ed.new_part("sheet:half").unwrap();
        x.at = pt(10, 10);
        ed.open_sheet(0);
        let x = ed.place(x);
        let at = ed.sheet().part(x).unwrap().pins(ed.library().get("sheet:half").unwrap()).next().unwrap();
        ed.place_label(LabelKind::Net, "feed", at, 0);
        let n = ed.netlist();
        let path = way_to(ed.schematic(), 1).unwrap();
        assert_eq!(path, [(0, x)]);
        let names = Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &path, sheet: 1 };
        let x = n.spice_name(x).unwrap();
        assert_eq!(names.net(n.connections[1].of_pin[&(100, 0)]).unwrap(), "feed");
        let open = n.connections[1].of_pin[&(100, 1)];
        assert_eq!(names.net(open).unwrap(), format!("{x}.{}", n.net_name(1, open)));
        assert_eq!(names.part(100).unwrap(), format!("r.{x}.R1"));
    }

    /// A module without its file: only its pins count here.
    fn with_bus() -> Editor {
        let pins = ["q[1]", "q[0]", "clk"].map(String::from).to_vec();
        let symbols = vec![solder_core::schematic::Imported { name: "m".into(), pins, params: Vec::new(), file: "m.v".into(), module: true, places: Vec::new(), body: None }];
        Editor::new(Schematic { symbols, ..Schematic::default() })
    }

    #[test]
    fn a_bus_shows_its_number() {
        let mut ed = with_bus();
        let mut part = ed.new_part("bus:m").unwrap();
        part.params.insert("vhigh".into(), "3.3".into());
        let id = ed.place(part);
        let at = ed.sheet().part(id).unwrap().pins(ed.library().get("bus:m").unwrap()).next().unwrap();
        ed.wire(&[at, pt(at.x - 10, at.y)]);
        let n = ed.netlist();
        let mut op = Operating::default();
        op.nets.extend([("n1_q_1_".to_string(), 3.3), ("n1_q_0_".to_string(), 0.), ("n1_clk".to_string(), 3.3)]);
        let drawn = draw::sheet(ed.sheet(), ed.library());
        let names = Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &[], sheet: 0 };
        let texts: Vec<String> = place(ed.sheet(), &drawn, &names, &op).into_iter().map(|r| r.text).collect();
        assert_eq!(texts, ["0x2", "3.3 V"]);
        let c = &n.connections[0];
        assert_eq!(names.curve(c.of_pin[&(id, 0)]).unwrap(), "bus(N1_q[1:0], 3.3)");
        assert_eq!(names.curve(c.of_pin[&(id, 1)]).unwrap(), "v(N1_clk)");
        assert_eq!(super::super::waves::about("bus(N1_q[1:0], 3.3)*2"), [(true, "n1_q[1:0]".to_string())]);
    }

    #[test]
    fn a_bus_goes_through_the_sheets() {
        let mut ed = with_bus();
        ed.edit(|s| s.sheets.push(Sheet::named("half")));
        ed.open_sheet(1);
        let id = ed.place(ed.new_part("bus:m").unwrap());
        let at = ed.sheet().part(id).unwrap().pins(ed.library().get("bus:m").unwrap()).next().unwrap();
        ed.place_label(LabelKind::Output, "q[1:0]", at, 0);
        ed.open_sheet(0);
        let mut x = ed.new_part("sheet:half").unwrap();
        x.at = pt(30, 0);
        let x = ed.place(x);
        let at = ed.sheet().part(x).unwrap().pins(ed.library().get("sheet:half").unwrap()).next().unwrap();
        ed.place_label(LabelKind::Net, "data[7:6]", at, 0);
        let n = ed.netlist();
        let names = Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &[(0, x)], sheet: 1 };
        let bus = n.connections[1].of_pin[&(id, 0)];
        assert_eq!(names.bits(bus).unwrap().0, ["data_7_", "data_6_"]);
        assert_eq!(names.curve(bus).unwrap(), "bus(data[7:6])");
    }

    #[test]
    fn three_digits() {
        assert_eq!([show(1.09432e-3, "A"), show(-11.96, "V"), show(1e-16, "A"), show(9999., "V")], ["1.09 mA", "-12 V", "0 A", "10 kV"]);
    }

    #[test]
    fn a_moment_of_a_run() {
        let v = |name: &str, d: Vec<f64>| Vector { name: name.into(), unit: "V".into(), data: Data::Real(d) };
        let p = Plot { kind: PlotKind::Tran, title: String::new(), step: Vec::new(), axis: Some(v("time", vec![0., 1.])), vectors: vec![v("v(out)", vec![0., 4.]), v("@r1[i]", vec![0., 2.])] };
        let op = at(&p, 0.25);
        assert_eq!((op.net("out"), op.current("R1")), (Some(1.), Some(0.5)));
    }
}
