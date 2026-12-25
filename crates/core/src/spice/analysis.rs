//! The analyses a circuit asks for, as types and as SPICE's lines.

use super::value;
use std::fmt;

/// Numbers stay text, because SPICE also takes expressions such as `{tstop}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Analysis {
    /// The state at rest.
    Op,
    /// Sweeps one source, or a second one around it.
    Dc(Vec<Sweep>),
    Ac { scale: Scale, points: String, from: String, to: String },
    Tran { step: String, stop: String, start: Option<String>, max: Option<String>, uic: bool },
    /// The noise at `output`, such as `v(out)`, also seen from the source `input`.
    Noise { output: String, input: String, scale: Scale, points: String, from: String, to: String },
    /// Gain and resistances for small signals: `.tf v(out) V1`.
    Tf { output: String, input: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sweep {
    /// A source or resistor, or `temp`.
    pub what: String,
    pub from: String,
    pub to: String,
    pub step: String,
}

/// How the points of a sweep over frequency are spread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// So many points for each factor of ten.
    Decade,
    Octave,
    /// So many points in all, evenly.
    Linear,
}

impl Scale {
    fn word(self) -> &'static str {
        match self {
            Scale::Decade => "dec",
            Scale::Octave => "oct",
            Scale::Linear => "lin",
        }
    }
    fn parse(word: &str) -> Option<Self> {
        [Scale::Decade, Scale::Octave, Scale::Linear].into_iter().find(|s| s.word().eq_ignore_ascii_case(word))
    }
}

impl Analysis {
    pub fn tran(step: &str, stop: &str) -> Self {
        Analysis::Tran { step: step.into(), stop: stop.into(), start: None, max: None, uic: false }
    }
    pub fn ac(points: u32, from: &str, to: &str) -> Self {
        Analysis::Ac { scale: Scale::Decade, points: points.to_string(), from: from.into(), to: to.into() }
    }
    pub fn dc(what: &str, from: &str, to: &str, step: &str) -> Self {
        Analysis::Dc(vec![Sweep { what: what.into(), from: from.into(), to: to.into(), step: step.into() }])
    }

    /// Whether a line starts with the name of an analysis.
    pub fn is(line: &str) -> bool {
        let word = line.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        matches!(word.as_str(), ".op" | ".dc" | ".ac" | ".tran" | ".noise" | ".tf")
    }

    /// Reads a line such as `.tran 1u 10m`. The error says what the line should look like.
    pub fn parse(line: &str) -> Result<Self, String> {
        let t = words(line);
        let t: Vec<&str> = t.iter().map(String::as_str).collect();
        let kind = t.first().map(|k| k.to_ascii_lowercase()).unwrap_or_default();
        let own = |s: &str| s.to_string();
        let frequencies = |t: &[&str]| match t {
            [scale, points, from, to] => Scale::parse(scale).map(|s| (s, own(points), own(from), own(to))),
            _ => None,
        };
        match (kind.trim_start_matches('.'), &t[1.min(t.len())..]) {
            ("op", _) => Some(Analysis::Op),
            ("dc", rest) if matches!(rest.len(), 4 | 8) => {
                Some(Analysis::Dc(rest.chunks(4).map(|s| Sweep { what: own(s[0]), from: own(s[1]), to: own(s[2]), step: own(s[3]) }).collect()))
            }
            ("ac", rest) => frequencies(rest).map(|(scale, points, from, to)| Analysis::Ac { scale, points, from, to }),
            ("tran", rest) => {
                let uic = rest.last().is_some_and(|w| w.eq_ignore_ascii_case("uic"));
                match &rest[..rest.len() - usize::from(uic)] {
                    [step, stop, more @ ..] if more.len() < 3 => Some(Analysis::Tran {
                        step: own(step),
                        stop: own(stop),
                        start: more.first().map(|s| own(s)),
                        max: more.get(1).map(|s| own(s)),
                        uic,
                    }),
                    _ => None,
                }
            }
            // A seventh number asks for the parts' shares, which are not shown.
            ("noise", [output, input, rest @ ..]) if rest.len() >= 4 => {
                frequencies(&rest[..4]).map(|(scale, points, from, to)| Analysis::Noise { output: own(output), input: own(input), scale, points, from, to })
            }
            ("tf", [output, input]) => Some(Analysis::Tf { output: own(output), input: own(input) }),
            _ => None,
        }
        .ok_or_else(|| {
            let example = match kind.trim_start_matches('.') {
                "dc" => ".dc V1 0 5 0.1 (source, from, to, step)",
                "ac" => ".ac dec 20 1 1meg (points per decade, from, to)",
                "tran" => ".tran 1u 10m (step, end)",
                "noise" => ".noise v(out) V1 dec 10 1 1meg",
                "tf" => ".tf v(out) V1",
                _ => return format!("`{line}` is not an analysis. Solder knows .op, .dc, .ac, .tran, .noise and .tf"),
            };
            format!("Solder does not understand `{}`. Write it like this: {example}", line.trim())
        })
    }

    /// For a menu or a tab.
    pub fn name(&self) -> &'static str {
        match self {
            Analysis::Op => "Operating point",
            Analysis::Dc(_) => "DC sweep",
            Analysis::Ac { .. } => "Frequency response",
            Analysis::Tran { .. } => "Over time",
            Analysis::Noise { .. } => "Noise",
            Analysis::Tf { .. } => "Transfer function",
        }
    }
}

impl fmt::Display for Analysis {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Analysis::Op => f.write_str(".op"),
            Analysis::Dc(sweeps) => {
                f.write_str(".dc")?;
                sweeps.iter().try_for_each(|s| write!(f, " {} {} {} {}", s.what, s.from, s.to, s.step))
            }
            Analysis::Ac { scale, points, from, to } => write!(f, ".ac {} {points} {from} {to}", scale.word()),
            Analysis::Tran { step, stop, start, max, uic } => {
                write!(f, ".tran {step} {stop}")?;
                if start.is_some() || max.is_some() {
                    write!(f, " {}", start.as_deref().unwrap_or("0"))?;
                }
                if let Some(m) = max {
                    write!(f, " {m}")?;
                }
                f.write_str(if *uic { " uic" } else { "" })
            }
            Analysis::Noise { output, input, scale, points, from, to } => write!(f, ".noise {output} {input} {} {points} {from} {to}", scale.word()),
            Analysis::Tf { output, input } => write!(f, ".tf {output} {input}"),
        }
    }
}

/// Splits at spaces and commas, but not inside brackets or braces: `v(a, b)` is one word.
pub(crate) fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut depth) = (Vec::new(), String::new(), 0usize);
    for c in line.chars() {
        match c {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && (c.is_whitespace() || c == ',') {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else if !c.is_whitespace() || word.starts_with(['{', '\'']) {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// Repeats every analysis for several values of a parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// A name from `.param`, a part such as `R1`, or `temp`.
    pub what: String,
    pub values: Vec<f64>,
}

/// More would take hours and nobody could read the plot.
const MOST: usize = 1000;

impl Step {
    pub fn is(line: &str) -> bool {
        line.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(".step"))
    }

    /// Reads LTspice's `.step`: `.step param r 1k 10k 1k`, `.step dec param r 1k 1meg 3`,
    /// `.step param r list 1k 5k`, `.step temp 0 100 25`, `.step V1 0 5 1`.
    pub fn parse(line: &str) -> Result<Self, String> {
        let help = |why: &str| format!("Solder does not understand `{}`{why}. Write it like this: .step param r 1k 10k 1k, or: .step param r list 1k 5k", line.trim());
        let mut t: Vec<String> = words(line).into_iter().skip(1).collect();
        let scale = t.first().and_then(|w| Scale::parse(w));
        if scale.is_some() {
            t.remove(0);
        }
        if t.first().is_some_and(|w| w.eq_ignore_ascii_case("param")) {
            t.remove(0);
        }
        let [what, rest @ ..] = &t[..] else { return Err(help("")) };
        let list = rest.first().is_some_and(|w| w.eq_ignore_ascii_case("list"));
        let numbers = rest.iter().skip(usize::from(list)).map(|w| value::parse(w).ok_or_else(|| help(&format!(", because `{w}` is not a number")))).collect::<Result<Vec<_>, _>>()?;
        let values = match (&numbers[..], scale) {
            (n, _) if list && !n.is_empty() => n.to_vec(),
            ([from, to, step], None | Some(Scale::Linear)) if *step != 0. && (to - from) / step >= 0. => {
                let n = ((to - from) / step + 1e-9).floor();
                (0..=n.min(MOST as f64) as usize).map(|i| from + step * i as f64).collect()
            }
            ([from, to, points], Some(s)) if *from > 0. && to > from && *points >= 1. => {
                let each = if s == Scale::Octave { 2f64 } else { 10. }.powf(1. / points);
                let n = ((to / from).ln() / each.ln() + 1e-9).floor();
                (0..=n.min(MOST as f64) as usize).map(|i| from * each.powi(i as i32)).collect()
            }
            _ => return Err(help("")),
        };
        if values.len() > MOST {
            return Err(format!("`{}` has more than {MOST} values. Make the step larger", line.trim()));
        }
        Ok(Self { what: what.clone(), values })
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, ".step param {} list", self.what)?;
        self.values.iter().try_for_each(|v| write!(f, " {}", value::format(*v)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyses_survive_a_round_trip() {
        for line in [
            ".op", ".dc V1 0 5 0.1", ".dc V1 0 5 0.1 V2 0 1 0.5", ".ac dec 20 1 1meg", ".tran 1u 10m", ".tran 1u 10m 1m", ".tran 1u {5*tau} 0 1n uic",
            ".noise v(out) V1 dec 10 1 1meg", ".tf v(out,in) V1", ".ac lin 100 1 1k",
        ] {
            let a = Analysis::parse(line).unwrap();
            assert_eq!(a.to_string(), line);
            assert!(Analysis::is(line));
        }
        assert_eq!(Analysis::parse(".NOISE V(out, in) V1 DEC 10 1 1meg 1").unwrap().to_string(), ".noise V(out,in) V1 dec 10 1 1meg");
        for (line, part) in [(".tran 1u", "step, end"), (".ac 10 1 1k", ".ac dec"), (".dc V1 0", ".dc V1 0 5"), (".foo", "not an analysis")] {
            assert!(Analysis::parse(line).unwrap_err().contains(part), "{line}");
        }
    }

    #[test]
    fn steps() {
        let values = |l: &str| Step::parse(l).unwrap().values;
        assert_eq!(values(".step param r 1k 3k 1k"), [1e3, 2e3, 3e3]);
        assert_eq!(values(".step param r list 1k 5k"), [1e3, 5e3]);
        assert_eq!(values(".step dec param r 1 100 1").len(), 3);
        assert_eq!(values(".step temp 100 0 -50"), [100., 50., 0.]);
        assert_eq!(Step::parse(".step V1 0 1 0.1").unwrap().what, "V1");
        assert_eq!(values(".step V1 0 1 0.1").len(), 11);
        for bad in [".step", ".step param r 1 2", ".step param r 1 0 1", ".step param r 0 1 0", ".step param r a b c", ".step param r 0 1 1u"] {
            assert!(Step::parse(bad).is_err(), "{bad}");
        }
        let s = Step::parse(".step param r list 1k 5k").unwrap();
        assert_eq!(Step::parse(&s.to_string()).unwrap(), s);
    }
}
