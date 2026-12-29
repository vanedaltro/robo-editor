//! Expressions over the vectors of a plot, such as `v(out)-v(in)` or `db(v(out))`.

use super::{Data, Plot, Vector, value};
use crate::schematic::nets;

type C = [f64; 2];

/// Computes an expression at every point of a plot. Knows `+ - * / ^`, brackets, SPICE
/// numbers, vectors as `v(out)`, `v(a,b)`, `i(v1)`, `@r1[i]` or a bare net name, `time`,
/// `frequency`, `pi`, and the functions in [`FUNCTIONS`].
pub fn evaluate(plot: &Plot, text: &str) -> Result<Vector, String> {
    let len = plot.axis.as_ref().map(|a| &a.data).or(plot.vectors.first().map(|v| &v.data)).map_or(0, Data::len);
    let mut p = Parser { text, at: 0, plot, len, deep: 0 };
    let v = p.sum()?;
    p.space();
    if p.at < text.len() {
        return Err(format!("`{}` is not expected in `{text}`", &text[p.at..]));
    }
    let data = if v.points.iter().all(|c| c[1] == 0.) && !v.complex { Data::Real(v.points.iter().map(|c| c[0]).collect()) } else { Data::Complex(v.points) };
    Ok(Vector { name: text.trim().into(), unit: v.unit, data })
}

/// Name and meaning, for completion.
pub const FUNCTIONS: &[(&str, &str)] = &[
    ("db", "Decibels: 20 log10 of the size"),
    ("mag", "Size of a complex value"),
    ("ph", "Phase in degrees, without jumps"),
    ("re", "Real part"),
    ("im", "Imaginary part"),
    ("abs", "Size without sign"),
    ("sqrt", "Square root"),
    ("exp", "e to the power"),
    ("ln", "Natural logarithm"),
    ("log10", "Logarithm to the base 10"),
    ("sin", "Sine of radians"),
    ("cos", "Cosine of radians"),
    ("tan", "Tangent of radians"),
    ("atan", "Angle in radians"),
    ("min", "The smaller of two"),
    ("max", "The larger of two"),
    ("bus", "The number on a bus such as q[3:0], or on nets from the highest bit down. After them, the voltage of a one if it is not 5"),
    ("deriv", "Slope along the axis"),
    ("integ", "Sum along the axis"),
    ("avg", "Mean over the whole plot"),
    ("rms", "Effective value over the whole plot"),
];

struct Value {
    points: Vec<C>,
    complex: bool,
    unit: String,
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    plot: &'a Plot,
    len: usize,
    deep: u32,
}

fn mul(a: C, b: C) -> C {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}
fn div(a: C, b: C) -> C {
    if b[1] == 0. {
        return [a[0] / b[0], a[1] / b[0]];
    }
    let d = b[0] * b[0] + b[1] * b[1];
    [(a[0] * b[0] + a[1] * b[1]) / d, (a[1] * b[0] - a[0] * b[1]) / d]
}

impl Parser<'_> {
    fn space(&mut self) {
        self.at += self.text[self.at..].len() - self.text[self.at..].trim_start().len();
    }
    fn next(&mut self) -> Option<char> {
        self.space();
        self.text[self.at..].chars().next()
    }
    fn eat(&mut self, c: char) -> bool {
        let is = self.next() == Some(c);
        if is {
            self.at += c.len_utf8();
        }
        is
    }
    fn both(&self, a: Value, b: Value, unit: String, f: impl Fn(C, C) -> C) -> Value {
        Value { complex: a.complex || b.complex, unit, points: a.points.iter().zip(&b.points).map(|(a, b)| f(*a, *b)).collect() }
    }

    fn sum(&mut self) -> Result<Value, String> {
        self.deep += 1;
        if self.deep > 100 {
            return Err("The expression has too many brackets".into());
        }
        let mut a = self.product()?;
        loop {
            let sign = if self.eat('+') { 1. } else if self.eat('-') { -1. } else { break };
            let b = self.product()?;
            let unit = if a.unit.is_empty() { b.unit.clone() } else { a.unit.clone() };
            a = self.both(a, b, unit, |a, b| [a[0] + sign * b[0], a[1] + sign * b[1]]);
        }
        self.deep -= 1;
        Ok(a)
    }

    fn product(&mut self) -> Result<Value, String> {
        let mut a = self.signed()?;
        loop {
            if self.eat('*') {
                let b = self.signed()?;
                let unit = match (&*a.unit, &*b.unit) {
                    ("V", "A") | ("A", "V") => "W",
                    ("A", "Ω") | ("Ω", "A") => "V",
                    ("", u) | (u, "") => u,
                    _ => "",
                }
                .to_string();
                a = self.both(a, b, unit, mul);
            } else if self.eat('/') {
                let b = self.signed()?;
                let unit = match (&*a.unit, &*b.unit) {
                    ("V", "A") => "Ω",
                    ("A", "V") => "S",
                    ("V", "Ω") => "A",
                    ("W", "V") => "A",
                    ("W", "A") => "V",
                    (u, "") => u,
                    _ => "",
                }
                .to_string();
                a = self.both(a, b, unit, div);
            } else {
                return Ok(a);
            }
        }
    }

    fn signed(&mut self) -> Result<Value, String> {
        if self.eat('-') {
            let mut v = self.nested(Self::signed)?;
            v.points.iter_mut().for_each(|c| *c = [-c[0], -c[1]]);
            return Ok(v);
        }
        if self.eat('+') {
            return self.nested(Self::signed);
        }
        let base = self.atom()?;
        if self.eat('^') {
            let power = self.nested(Self::signed)?;
            return Ok(self.both(base, power, String::new(), |a, b| {
                if a[1] == 0. && b[1] == 0. {
                    return [a[0].powf(b[0]), 0.];
                }
                let (size, angle) = (a[0].hypot(a[1]).powf(b[0]), a[1].atan2(a[0]) * b[0]);
                [size * angle.cos(), size * angle.sin()]
            }));
        }
        Ok(base)
    }

    fn nested(&mut self, f: impl Fn(&mut Self) -> Result<Value, String>) -> Result<Value, String> {
        self.deep += 1;
        if self.deep > 100 {
            return Err("The expression has too many signs".into());
        }
        let v = f(self);
        self.deep -= 1;
        v
    }

    fn constant(&self, v: f64) -> Value {
        Value { points: vec![[v, 0.]; self.len], complex: false, unit: String::new() }
    }

    fn atom(&mut self) -> Result<Value, String> {
        let Some(c) = self.next() else { return Err(format!("`{}` ends too early", self.text)) };
        if self.eat('(') {
            let v = self.sum()?;
            return if self.eat(')') { Ok(v) } else { Err(format!("`{}` lacks a closing bracket", self.text)) };
        }
        let rest = &self.text[self.at..];
        if c.is_ascii_digit() || c == '.' {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '.').unwrap_or(rest.len());
            // The sign in 1e-3 belongs to the number.
            let end = if rest[..end].ends_with(['e', 'E']) && rest[end..].starts_with(['-', '+']) {
                end + 1 + rest[end + 1..].find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len() - end - 1)
            } else {
                end
            };
            if let Some(v) = value::parse(&rest[..end]) {
                self.at += end;
                return Ok(self.constant(v));
            }
        }
        let end = rest.find(|c: char| !(c.is_alphanumeric() || "_.#@[]:$".contains(c))).unwrap_or(rest.len());
        let name = rest[..end].to_string();
        if name.is_empty() {
            return Err(format!("`{c}` is not expected in `{}`", self.text));
        }
        self.at += end;
        if !self.eat('(') {
            return match name.to_lowercase().as_str() {
                "pi" => Ok(self.constant(std::f64::consts::PI)),
                "time" | "frequency" | "freq" if self.plot.axis.is_some() => Ok(self.vector(self.plot.axis.as_ref().expect("checked"))),
                _ => self.find(&name),
            };
        }
        let low = name.to_lowercase();
        if low == "v" || low == "i" {
            // A net can have any sign in its name, so everything to the bracket is one.
            let rest = &self.text[self.at..];
            let end = rest.find(')').ok_or_else(|| format!("`{}` lacks a closing bracket", self.text))?;
            let inner = rest[..end].to_string();
            self.at += end + 1;
            let net = |n: &str| if super::parse::is_ground(n) { Ok(Value { unit: "V".into(), ..self.constant(0.) }) } else { self.find(&format!("v({n})")) };
            return match inner.split_once(',') {
                Some((a, b)) if low == "v" => {
                    let (a, b) = (net(a.trim())?, net(b.trim())?);
                    Ok(self.both(a, b, "V".into(), |a, b| [a[0] - b[0], a[1] - b[1]]))
                }
                _ if low == "v" => net(inner.trim()),
                _ => self.current(inner.trim()),
            };
        }
        if low == "bus" {
            return self.bus();
        }
        if !FUNCTIONS.iter().any(|(n, _)| *n == low) {
            return Err(format!("There is no function `{name}`. Known are {}", FUNCTIONS.iter().map(|f| f.0).collect::<Vec<_>>().join(", ")));
        }
        let a = self.sum()?;
        let b = if self.eat(',') { Some(self.sum()?) } else { None };
        if !self.eat(')') {
            return Err(format!("`{}` lacks a closing bracket", self.text));
        }
        self.call(&low, a, b)
    }

    fn bus(&mut self) -> Result<Value, String> {
        let rest = &self.text[self.at..];
        let end = rest.find(')').ok_or_else(|| format!("`{}` lacks a closing bracket", self.text))?;
        let mut names: Vec<&str> = rest[..end].split(',').map(str::trim).collect();
        self.at += end + 1;
        let there = |n: &str| self.plot.vector(&format!("v({n})")).is_some();
        let high = names.last().filter(|n| names.len() > 1 && !there(n)).and_then(|n| value::parse(n));
        names.truncate(names.len() - usize::from(high.is_some()));
        let half = high.unwrap_or(5.) / 2.;
        let mut out = self.constant(0.);
        for name in names {
            // Brackets are none in the names that SPICE gets.
            let bits = nets::vector(name).map_or_else(|| vec![name.to_string()], |v| v.iter().map(|b| nets::word(b)).collect());
            for bit in bits {
                let bit = self.find(&format!("v({bit})"))?;
                out.points.iter_mut().zip(bit.points).for_each(|(n, v)| n[0] = n[0] * 2. + f64::from(v[0] > half));
            }
        }
        Ok(out)
    }

    fn vector(&self, v: &Vector) -> Value {
        Value {
            points: (0..self.len).map(|i| v.data.complex(i).unwrap_or([f64::NAN, 0.])).collect(),
            complex: matches!(v.data, Data::Complex(_)),
            unit: v.unit.clone(),
        }
    }

    fn find(&self, name: &str) -> Result<Value, String> {
        self.plot.vector(name).map(|v| self.vector(v)).ok_or_else(|| {
            let what = name.trim_start_matches("v(").trim_end_matches(')');
            format!("There is no `{what}` in this plot. Check the name of the net")
        })
    }

    fn current(&self, part: &str) -> Result<Value, String> {
        let all = [format!("i({part})"), format!("@{part}[i]"), format!("@{part}[id]"), format!("@{part}[ic]")];
        all.iter().find_map(|n| self.plot.vector(n)).map(|v| self.vector(v)).ok_or_else(|| {
            if self.plot.kind == super::PlotKind::Ac {
                format!("A frequency response has only the currents of voltage sources and coils. Put a source of 0 V in series with {part}")
            } else {
                format!("There is no current of `{part}` in this plot. Check its name, and that currents of all parts are kept")
            }
        })
    }

    fn call(&self, name: &str, a: Value, b: Option<Value>) -> Result<Value, String> {
        let real = |a: Value, unit: &str, f: &dyn Fn(C) -> f64| Value { points: a.points.iter().map(|c| [f(*c), 0.]).collect(), complex: false, unit: unit.into() };
        let size = |c: C| c[0].hypot(c[1]);
        let unit = a.unit.clone();
        if let Some(b) = b {
            return match name {
                "min" => Ok(self.both(a, b, unit, |a, b| [a[0].min(b[0]), 0.])),
                "max" => Ok(self.both(a, b, unit, |a, b| [a[0].max(b[0]), 0.])),
                _ => Err(format!("{name}() takes one value")),
            };
        }
        let along = || -> Vec<f64> { self.plot.axis.as_ref().map(|x| x.data.magnitudes()).unwrap_or_default() };
        let y = |a: &Value| -> Vec<f64> { a.points.iter().map(|c| c[0]).collect() };
        let all = |v: Option<f64>| Value { unit: unit.clone(), ..self.constant(v.unwrap_or(f64::NAN)) };
        Ok(match name {
            "db" => real(a, "dB", &|c| 20. * size(c).log10()),
            "mag" => real(a, &unit, &size),
            "abs" => real(a, &unit, &size),
            "ph" => {
                let angles: Vec<C> = super::measure::phase(&a.points).into_iter().map(|p| [p, 0.]).collect();
                Value { points: angles, complex: false, unit: "°".into() }
            }
            "re" => real(a, &unit, &|c| c[0]),
            "im" => real(a, &unit, &|c| c[1]),
            "sqrt" => real(a, "", &|c| c[0].sqrt()),
            "exp" => real(a, "", &|c| c[0].exp()),
            "ln" => real(a, "", &|c| size(c).ln()),
            "log10" => real(a, "", &|c| size(c).log10()),
            "sin" => real(a, "", &|c| c[0].sin()),
            "cos" => real(a, "", &|c| c[0].cos()),
            "tan" => real(a, "", &|c| c[0].tan()),
            "atan" => real(a, "", &|c| c[0].atan()),
            "deriv" => {
                let (x, y) = (along(), y(&a));
                let points = (0..self.len).map(|i| {
                    let (l, r) = (i.saturating_sub(1), (i + 1).min(self.len - 1));
                    let d = x.get(r).zip(x.get(l)).map_or(0., |(r, l)| r - l);
                    [if d == 0. { 0. } else { (y[r] - y[l]) / d }, 0.]
                });
                Value { points: points.collect(), complex: false, unit: String::new() }
            }
            "integ" => {
                let (x, y) = (along(), y(&a));
                let mut sum = 0.;
                let points = (0..self.len).map(|i| {
                    if i > 0 && x.len() == y.len() {
                        sum += (x[i] - x[i - 1]) * (y[i] + y[i - 1]) / 2.;
                    }
                    [sum, 0.]
                });
                Value { points: points.collect(), complex: false, unit: String::new() }
            }
            "avg" => all(super::measure::mean(&along(), &y(&a))),
            "rms" => all(super::measure::rms(&along(), &y(&a))),
            _ => return Err(format!("{name}() takes two values")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spice::PlotKind;

    fn plot(complex: bool) -> Plot {
        let v = |name: &str, unit: &str, d: &[f64]| Vector { name: name.into(), unit: unit.into(), data: if complex { Data::Complex(d.iter().map(|v| [0., *v]).collect()) } else { Data::Real(d.to_vec()) } };
        Plot {
            kind: if complex { PlotKind::Ac } else { PlotKind::Tran },
            title: String::new(),
            step: Vec::new(),
            axis: Some(Vector { name: "time".into(), unit: "s".into(), data: Data::Real(vec![0., 1., 3.]) }),
            vectors: vec![v("v(out)", "V", &[1., 2., 4.]), v("v(+5v)", "V", &[5., 5., 5.]), v("i(v1)", "A", &[2., 2., 2.]), v("@r1[i]", "A", &[1., 1., 1.]), v("v(x1.n-2)", "V", &[7., 7., 7.])],
        }
    }

    #[test]
    fn arithmetic_units_and_names() {
        let p = plot(false);
        let e = |t: &str| evaluate(&p, t).unwrap_or_else(|e| panic!("{t}: {e}"));
        let at = |t: &str| e(t).data.magnitudes();
        assert_eq!(at("V(OUT) - v(+5V)"), [-4., -3., -1.]);
        assert_eq!(at("v(+5v,out)"), [4., 3., 1.]);
        assert_eq!(at("-out^2+1k/1e3"), [0., -3., -15.]);
        assert_eq!(at("2^-1*2"), [1., 1., 1.]);
        assert_eq!(e("v(out)*i(v1)").unit, "W");
        assert_eq!(e("v(out)/i(R1)").unit, "Ω");
        assert_eq!(at("v(x1.n-2)-v(gnd)"), [7., 7., 7.]);
    }

    #[test]
    fn functions() {
        let p = plot(false);
        let at = |t: &str| evaluate(&p, t).unwrap().data.magnitudes();
        assert_eq!(at("deriv(v(out))"), [1., 1., 1.]);
        assert_eq!(at("integ(v(out))"), [0., 1.5, 7.5]);
        assert_eq!(at("avg(v(out))")[0], 2.5);
        assert_eq!(at("max(v(out), 3)"), [3., 3., 4.]);
        let p = plot(true);
        let v = evaluate(&p, "db(v(out)/10)").unwrap();
        assert!((v.data.real(0).unwrap() + 20.).abs() < 1e-9 && v.unit == "dB");
        assert_eq!(evaluate(&p, "ph(v(out))").unwrap().data.real(0), Some(90.));
        assert_eq!(evaluate(&p, "v(out)*v(out)").unwrap().data.complex(1), Some([-4., 0.]));
    }

    #[test]
    fn a_bus_is_a_number() {
        let v = |name: &str, d: [f64; 3]| Vector { name: name.into(), unit: "V".into(), data: Data::Real(d.to_vec()) };
        let p = Plot { vectors: vec![v("v(q_1_)", [0., 5., 4.9]), v("v(q_0_)", [5., 0.1, 5.]), v("v(x1.a)", [0., 3.3, 3.3])], ..plot(false) };
        let at = |t: &str| evaluate(&p, t).unwrap().data.magnitudes();
        assert_eq!(at("bus(q[1:0])"), [1., 2., 3.]);
        assert_eq!(at("bus(x1.a, q_1_)*10"), [0., 30., 30.]);
        assert_eq!(at("bus(x1.a, x1.a, 3.3)"), [0., 3., 3.]);
        assert!(evaluate(&p, "bus(q[2:0])").err().unwrap().contains("no `q_2_`") && evaluate(&p, "bus(q").is_err());
        assert_eq!(nets::curve("", "q[1:0]", &["q_1_".into(), "Q_0_".into()], 5.), "bus(q[1:0])");
        assert_eq!(nets::curve("X1.", "q[1:0]", &["x1.q_1_".into(), "led".into()], 3.3), "bus(x1.q_1_, led, 3.3)");
    }

    #[test]
    fn mistakes_are_explained() {
        let p = plot(false);
        for (t, says) in [("v(nope)", "no `nope`"), ("foo(1)", "no function"), ("1+", "ends too early"), ("(1", "closing"), ("1 2", "not expected"), ("v(out", "closing"), ("i(r9)", "r9"), ("", "ends"), ("db(1,2)", "one value"), ("max(1)", "two"), ("é", "é")] {
            let e = evaluate(&p, t).err().unwrap_or_else(|| panic!("{t} worked"));
            assert!(e.contains(says), "{t}: {e}");
        }
        assert!(evaluate(&p, &"(".repeat(100_000)).is_err());
        assert!(evaluate(&p, &"-".repeat(100_000)).is_err());
        assert!(evaluate(&plot(true), "i(r9)").err().unwrap().contains("0 V in series"));
    }
}
