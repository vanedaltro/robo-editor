//! The analyses as forms: which fields each one has, what they start with, and what is sent to
//! the simulator. The bar that shows them is in `view/schematic/simulate.rs`.

use solder_core::schematic::{Editor, LabelKind};
use solder_core::spice::{Analysis, Scale, Step, Sweep, value};

/// What can be added, in the order of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Op,
    Tran,
    Ac,
    Dc,
    Noise,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Op, Kind::Tran, Kind::Ac, Kind::Dc, Kind::Noise];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Op => "Operating point",
            Kind::Tran => "Transient",
            Kind::Ac => "Frequency response",
            Kind::Dc => "DC sweep",
            Kind::Noise => "Noise",
        }
    }
    pub fn note(self) -> &'static str {
        match self {
            Kind::Op => "voltages and currents at rest",
            Kind::Tran => "signals over time",
            Kind::Ac => "gain and phase over frequency",
            Kind::Dc => "while a source changes slowly",
            Kind::Noise => "over frequency",
        }
    }
}

/// What a field can offer besides typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Nothing,
    Sources,
    Nets,
    /// One of these, and nothing else: what is shown and what is stored.
    Of(&'static [(&'static str, &'static str)]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub offer: Offer,
    pub text: String,
    pub optional: bool,
}

const SCALES: Offer = Offer::Of(&[("per decade", "dec"), ("per octave", "oct"), ("in all", "lin")]);
const STARTS: Offer = Offer::Of(&[("at rest", ""), ("from set values", "uic")]);

fn scale_word(s: Scale) -> &'static str {
    match s {
        Scale::Decade => "dec",
        Scale::Octave => "oct",
        Scale::Linear => "lin",
    }
}

/// The form of an analysis.
pub fn fields(a: &Analysis) -> Vec<Field> {
    let f = |key, label, unit, offer, text: &str| Field { key, label, unit, offer, text: text.into(), optional: false };
    let number = |key, label, unit, text: &str| f(key, label, unit, Offer::Nothing, text);
    let frequencies = |scale: Scale, points: &str, from: &str, to: &str| {
        vec![number("from", "From", "Hz", from), number("to", "To", "Hz", to), number("points", "Points", "", points), f("scale", "", "", SCALES, scale_word(scale))]
    };
    match a {
        Analysis::Op => Vec::new(),
        Analysis::Tran { step, stop, start, max, uic } => vec![
            number("stop", "Until", "s", stop),
            number("step", "Step", "s", step),
            Field { optional: true, ..number("start", "Record from", "s", start.as_deref().unwrap_or("")) },
            Field { optional: true, ..number("max", "Largest step", "s", max.as_deref().unwrap_or("")) },
            f("uic", "Starts", "", STARTS, if *uic { "uic" } else { "" }),
        ],
        Analysis::Ac { scale, points, from, to } => frequencies(*scale, points, from, to),
        Analysis::Dc(sweeps) => {
            let names = [["what", "from", "to", "step"], ["what2", "from2", "to2", "step2"]];
            let labels = [["Sweep", "From", "To", "Step"], ["For each", "From", "To", "Step"]];
            sweeps.iter().zip(names.iter().zip(labels)).flat_map(|(s, (k, l))| {
                let unit = if s.what.to_lowercase().starts_with('i') { "A" } else if s.what.to_lowercase().starts_with('v') { "V" } else { "" };
                [f(k[0], l[0], "", Offer::Sources, &s.what), number(k[1], l[1], unit, &s.from), number(k[2], l[2], unit, &s.to), number(k[3], l[3], unit, &s.step)]
            }).collect()
        }
        Analysis::Noise { output, input, scale, points, from, to } => {
            let mut out = vec![f("output", "At", "", Offer::Nets, output), f("input", "Seen from", "", Offer::Sources, input)];
            out.extend(frequencies(*scale, points, from, to));
            out
        }
        Analysis::Tf { output, input } => vec![f("output", "At", "", Offer::Nets, output), f("input", "Seen from", "", Offer::Sources, input)],
    }
}

/// Whether a field can hold this. The text of an expression in braces is SPICE's matter.
pub fn fits(f: &Field, text: &str) -> bool {
    let text = text.trim();
    match f.offer {
        _ if text.is_empty() => f.optional || matches!(f.offer, Offer::Of(_)),
        Offer::Nothing => text.starts_with(['{', '\'']) || value::parse(&value::clean(text)).is_some_and(|v| v.is_finite()),
        // More than one word would become another field of the line.
        _ => !text.contains(char::is_whitespace),
    }
}

/// Changes one field. Returns whether it was taken.
pub fn set(a: &mut Analysis, key: &str, text: &str) -> bool {
    let Some(f) = fields(a).into_iter().find(|f| f.key == key) else { return false };
    if !fits(&f, text) {
        return false;
    }
    // A space between a number and its unit is common, but ends a word in SPICE.
    let text = if f.offer == Offer::Nothing { value::clean(text) } else { text.trim().to_string() };
    let scale_of = |t: &str| match t { "oct" => Scale::Octave, "lin" => Scale::Linear, _ => Scale::Decade };
    let some = |t: String| Some(t).filter(|t| !t.is_empty());
    match a {
        Analysis::Op => return false,
        Analysis::Tran { step, stop, start, max, uic } => match key {
            "stop" => *stop = text,
            "step" => *step = text,
            "start" => *start = some(text),
            "max" => *max = some(text),
            _ => *uic = text == "uic",
        },
        Analysis::Dc(sweeps) => {
            let (key, n) = key.strip_suffix('2').map_or((key, 0), |k| (k, 1));
            let Some(s) = sweeps.get_mut(n) else { return false };
            match key {
                "what" => s.what = text,
                "from" => s.from = text,
                "to" => s.to = text,
                _ => s.step = text,
            }
        }
        Analysis::Tf { output, input } => if key == "output" { *output = around(&text) } else { *input = text },
        Analysis::Ac { scale, points, from, to } | Analysis::Noise { scale, points, from, to, .. } if matches!(key, "scale" | "points" | "from" | "to") => match key {
            "scale" => *scale = scale_of(&text),
            "points" => *points = text,
            "from" => *from = text,
            _ => *to = text,
        },
        Analysis::Noise { output, input, .. } => if key == "output" { *output = around(&text) } else { *input = text },
        Analysis::Ac { .. } => return false,
    }
    // The largest step is the second of two numbers, so the first has to be there.
    if let Analysis::Tran { start: start @ None, max: Some(_), .. } = a {
        *start = Some("0".into());
    }
    true
}

/// `out` as `v(out)`.
fn around(net: &str) -> String {
    if net.contains('(') { net.into() } else { format!("v({net})") }
}

/// What a chip says.
pub fn title(a: &Analysis) -> String {
    let show = |t: &str, unit: &str| value::parse(t).map_or_else(|| t.to_string(), |v| value::show(v, unit));
    match a {
        Analysis::Op => "Operating point".into(),
        Analysis::Tran { stop, .. } => format!("Transient {}", show(stop, "s")),
        Analysis::Ac { from, to, .. } => format!("AC {} to {}", show(from, "Hz"), show(to, "Hz")),
        Analysis::Dc(s) => format!("DC {}", s.iter().map(|s| s.what.as_str()).collect::<Vec<_>>().join(", ")),
        Analysis::Noise { output, .. } => format!("Noise {output}"),
        Analysis::Tf { output, .. } => format!("Gain {output}"),
    }
}

/// The sources of the main sheet, voltages first.
pub fn sources(ed: &mut Editor) -> Vec<String> {
    let n = ed.netlist();
    let mut out: Vec<String> = ed.schematic().sheets[0].parts.iter().filter_map(|p| n.spice_name(p.id)).filter(|n| n.starts_with(['V', 'v', 'I', 'i'])).map(String::from).collect();
    out.sort_by_key(|n| (n.starts_with(['I', 'i']), n.to_lowercase()));
    out
}

/// The nets of the main sheet that somebody named, outputs first and supplies last.
pub fn named_nets(ed: &mut Editor) -> Vec<String> {
    named(ed).into_iter().map(|n| n.0).collect()
}
/// Those worth a curve without being asked for: a supply is only a straight line.
pub fn signals(ed: &mut Editor) -> Vec<String> {
    named(ed).into_iter().filter(|n| !n.1).map(|n| n.0).collect()
}
/// Their names, and whether each is a supply.
fn named(ed: &mut Editor) -> Vec<(String, bool)> {
    let n = ed.netlist();
    let main = &ed.schematic().sheets[0];
    let output = |l: &u32| main.label(*l).is_some_and(|l| l.kind == LabelKind::Output || l.text.to_lowercase().starts_with("out"));
    let supply = |l: &u32| main.label(*l).is_some_and(|l| l.kind == LabelKind::Power);
    let mut nets: Vec<_> = n.connections[0].nets.iter().filter(|n| n.named && n.name != "0").collect();
    nets.sort_by_key(|n| (n.labels.iter().any(supply), !n.labels.iter().any(output)));
    nets.into_iter().map(|n| (n.name.clone(), n.labels.iter().any(supply))).collect()
}

/// A new analysis that already makes sense for the circuit.
pub fn fresh(kind: Kind, ed: &mut Editor) -> Analysis {
    let sources = sources(ed);
    let source = sources.first().cloned().unwrap_or("V1".into());
    // Noise wants the input of the signal, which is the source with an AC part or a wave.
    let main = &ed.schematic().sheets[0];
    let signal = main.parts.iter().find(|p| p.params.contains_key("ac") || ["vsine", "vpulse"].contains(&p.symbol.as_str())).map(|p| p.name.clone());
    let output = named_nets(ed).into_iter().next().unwrap_or("out".into());
    match kind {
        Kind::Op => Analysis::Op,
        Kind::Tran => Analysis::tran("10u", "10m"),
        Kind::Ac => Analysis::ac(20, "10", "1meg"),
        Kind::Dc => Analysis::Dc(vec![Sweep { what: source, from: "0".into(), to: "5".into(), step: "50m".into() }]),
        Kind::Noise => Analysis::Noise { output: format!("v({output})"), input: signal.unwrap_or(source), scale: Scale::Decade, points: "10".into(), from: "10".into(), to: "1meg".into() },
    }
}

/// What the simulator gets in place of the analyses in the text. It adds the state at rest, for the
/// numbers on the drawing. Empty means: as in the text, also if that has a mistake to report.
pub fn wanted(text: &str) -> Vec<Analysis> {
    let mut out = Vec::new();
    for l in text.lines().map(str::trim) {
        match Analysis::parse(l) {
            _ if !Analysis::is(l) => {}
            // Text that goes on in the next line is read better by the simulator.
            _ if text.contains("\n+") => return Vec::new(),
            Ok(a) => out.push(a),
            Err(_) => return Vec::new(),
        }
    }
    // A circuit that starts from set values has no state at rest, or not the one it starts with.
    let set = out.iter().any(|a| matches!(a, Analysis::Tran { uic: true, .. }));
    if !out.contains(&Analysis::Op) && !set {
        out.push(Analysis::Op);
    }
    out
}

/// The text without its analyses. Two circuits with the same one have the same voltages at rest.
pub fn circuit(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| !Analysis::is(l.trim_start_matches(['*', ' '])))
}

/// A `.step` line as a form: what changes, and its values as text.
#[derive(Clone, Debug, PartialEq)]
pub struct Steps {
    pub what: String,
    /// `1k 2k 5k`, or `1k to 10k by 1k`, or `10 to 1meg, 3 per decade`.
    pub values: String,
}

impl Steps {
    pub fn read(line: &str) -> Option<Self> {
        let mut t: Vec<&str> = line.split_whitespace().skip(1).collect();
        let scale = t.first().map(|w| w.to_lowercase()).filter(|w| matches!(w.as_str(), "dec" | "oct" | "lin"));
        if scale.is_some() {
            t.remove(0);
        }
        if t.first().is_some_and(|w| w.eq_ignore_ascii_case("param")) {
            t.remove(0);
        }
        let (what, rest) = t.split_first()?;
        let values = match (rest, scale.as_deref()) {
            ([list, v @ ..], _) if list.eq_ignore_ascii_case("list") => v.join(" "),
            ([a, b, n], Some("dec")) => format!("{a} to {b}, {n} per decade"),
            ([a, b, n], Some("oct")) => format!("{a} to {b}, {n} per octave"),
            ([a, b, s], _) => format!("{a} to {b} by {s}"),
            _ => rest.join(" "),
        };
        Some(Self { what: what.to_string(), values })
    }

    /// The line for SPICE, or what is wrong.
    pub fn write(&self) -> Result<String, String> {
        const HELP: &str = "Write values such as 1k 2k 5k, or 1k to 10k by 1k, or 10 to 1meg, 3 per decade";
        let what = self.what.trim();
        if what.is_empty() || what.contains(char::is_whitespace) {
            return Err("Name one part, such as R1, a parameter, or temp".into());
        }
        let text = self.values.replace([',', ';'], " ");
        let t: Vec<&str> = text.split_whitespace().collect();
        let line = match t[..] {
            [a, to, b, by, s] if to.eq_ignore_ascii_case("to") && matches!(by, "by" | "step") => format!(".step param {what} {a} {b} {s}"),
            [a, to, b, n, per, "decade" | "octave"] if to == "to" && per == "per" => format!(".step {} param {what} {a} {b} {n}", if t[5] == "octave" { "oct" } else { "dec" }),
            [] => return Err(HELP.into()),
            _ if t.iter().any(|v| value::parse(v).is_none()) => return Err(HELP.into()),
            _ => format!(".step param {what} list {}", t.join(" ")),
        };
        Step::parse(&line).map(|_| line)
    }

    /// How many runs it makes.
    pub fn count(&self) -> usize {
        self.write().ok().and_then(|l| Step::parse(&l).ok()).map_or(0, |s| s.values.len())
    }
}

/// Steps to start with: the first resistor with half, one and two times its value.
pub fn fresh_steps(ed: &Editor) -> Steps {
    let (sheet, library) = (&ed.schematic().sheets[0], ed.library());
    let first = sheet.parts.iter().filter(|p| ["resistor", "capacitor", "inductor"].contains(&p.symbol.as_str())).min_by_key(|p| (p.symbol != "resistor", p.name.len(), p.name.clone()));
    let Some(p) = first else { return Steps { what: "temp".into(), values: "0 25 50".into() } };
    let v = library.get(&p.symbol).and_then(|s| value::parse(s.get(p, "value"))).unwrap_or(1e3);
    Steps { what: p.name.clone(), values: [0.5, 1., 2.].map(|n| value::format(v * n)).join(" ") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::schematic::examples;

    fn ed(slug: &str) -> Editor {
        Editor::new((examples::by_slug(slug).unwrap().build)())
    }

    #[test]
    fn a_form_changes_the_line() {
        let mut a = Analysis::tran("5u", "5m");
        assert!(set(&mut a, "stop", "20 ms"));
        assert!(set(&mut a, "max", "1u"));
        assert!(set(&mut a, "uic", "uic"));
        assert_eq!(a.to_string(), ".tran 5u 20ms 0 1u uic");
        assert!(!set(&mut a, "stop", "soon"));
        assert!(!set(&mut a, "stop", ""));
        assert!(set(&mut a, "step", "{tstep}"));
        assert!(set(&mut a, "uic", ""));
        assert_eq!(a.to_string(), ".tran {tstep} 20ms 0 1u");
        assert_eq!(title(&a), "Transient 20 ms");
    }

    #[test]
    fn outputs_come_first() {
        let mut ed = ed("amplifier");
        assert_eq!((named_nets(&mut ed).first().unwrap().as_str(), named_nets(&mut ed).last().unwrap().as_str()), ("out", "VCC"));
        assert!(!signals(&mut ed).contains(&"VCC".to_string()));
    }

    #[test]
    fn every_kind_keeps_its_fields() {
        let mut ed = ed("amplifier");
        for k in Kind::ALL {
            let a = fresh(k, &mut ed);
            let mut b = a.clone();
            for f in fields(&a) {
                assert!(set(&mut b, f.key, &f.text), "{k:?} {}", f.key);
            }
            assert_eq!(a, b);
            assert_eq!(Analysis::parse(&a.to_string()).unwrap(), a);
        }
        let mut n = fresh(Kind::Noise, &mut ed);
        assert_eq!(n.to_string(), ".noise v(out) V1 dec 10 10 1meg");
        assert!(set(&mut n, "output", "in"));
        assert!(set(&mut n, "scale", "lin"));
        assert!(!set(&mut n, "input", "V1 V2"));
        assert_eq!(n.to_string(), ".noise v(in) V1 lin 10 10 1meg");
    }

    #[test]
    fn the_state_at_rest_comes_along() {
        assert_eq!(wanted("t\n.ac dec 20 10 1meg\n").len(), 2);
        assert_eq!(wanted("t\n.op\n.tran 1u 1m\n").len(), 2);
        assert_eq!(wanted("t\nR1 a 0 1k\n"), [Analysis::Op]);
        assert_eq!(wanted("t\n* .op\n.tran 1u 1m uic\n").len(), 1);
        // The simulator says what is wrong, with the line.
        assert!(wanted("t\n.tran 1u\n").is_empty());
    }

    #[test]
    fn switching_an_analysis_keeps_the_circuit() {
        assert!(circuit("t\nR1 a 0 1k\n.op\n* .tran 1u 1m\n.end").eq(circuit("t\nR1 a 0 1k\n* .op\n.end")));
        assert!(!circuit("t\nR1 a 0 1k").eq(circuit("t\nR1 a 0 2k")));
    }

    #[test]
    fn steps_are_written_as_people_say_them() {
        let w = |values: &str| Steps { what: "R1".into(), values: values.into() }.write();
        assert_eq!(w("1k, 2k 5k").unwrap(), ".step param R1 list 1k 2k 5k");
        assert_eq!(w("1k to 10k by 1k").unwrap(), ".step param R1 1k 10k 1k");
        assert_eq!(w("10 to 1meg, 3 per decade").unwrap(), ".step dec param R1 10 1meg 3");
        assert!(w("many").is_err());
        assert!(w("").is_err());
        for l in [".step param R1 list 1k 2k", ".step param R1 1k 10k 1k", ".step dec param R1 10 1meg 3"] {
            assert_eq!(Steps::read(l).unwrap().write().unwrap(), l);
        }
        assert_eq!(Steps::read(".step temp 0 100 25").unwrap(), Steps { what: "temp".into(), values: "0 to 100 by 25".into() });
        assert_eq!(fresh_steps(&ed("rc-low-pass")), Steps { what: "R1".into(), values: "500 1k 2k".into() });
        assert_eq!(fresh_steps(&ed("rc-low-pass")).count(), 3);
    }
}
