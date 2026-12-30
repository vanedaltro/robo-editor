//! The formulas in a part's file, such as `10k * (1 - Moisture / 100)`.
//!
//! They come from strangers, so nothing here can fail, take long or reach anything but the
//! numbers of the part itself.

use std::fmt::Write as _;

const LONGEST: usize = 1000;
const DEEPEST: usize = 50;
/// Numbers and signs, with those of the named values in it.
const LARGEST: usize = 1000;
const MOST_TOGETHER: usize = 20_000;
const TOO_LARGE: &str = "it is too large with all the values that it uses";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Do {
    Add, Sub, Mul, Div, Rem, Pow,
    Less, LessEq, More, MoreEq, Same, Other,
    And, Or,
    BitAnd, BitOr, Left, Right,
    Min, Max, Atan2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum One {
    Neg, Not, Abs, Sqrt, Exp, Ln, Log10, Sin, Cos, Tan, Round, Floor, Ceil,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Formula {
    Number(f64),
    Dial(usize),
    /// Volts at a leg or inner node, against the part's ground.
    Volts(usize),
    /// A register of the part's chip.
    Register(usize),
    /// Seconds since the simulation began.
    Time,
    One(One, Box<Formula>),
    Two(Do, Box<Formula>, Box<Formula>),
    If(Box<[Formula; 3]>),
}

/// What a formula can see.
#[derive(Clone, Copy, Debug, Default)]
pub struct Values<'a> {
    pub dials: &'a [f64],
    pub volts: &'a [f64],
    pub registers: &'a [f64],
    pub time: f64,
}

/// The names that a formula may use.
#[derive(Clone, Copy, Debug, Default)]
pub struct Names<'a> {
    pub dials: &'a [String],
    pub nodes: &'a [String],
    pub registers: &'a [String],
    /// In-between results, which stand for their own formula.
    pub named: &'a [(String, Formula)],
    /// How large all formulas of a file are together.
    pub total: Option<&'a std::cell::Cell<usize>>,
}

/// Whether a name can stand in a formula.
pub fn is_word(name: &str) -> bool {
    name.chars().enumerate().all(|(i, c)| c == '_' || if i == 0 { c.is_ascii_alphabetic() } else { c.is_ascii_alphanumeric() }) && !name.is_empty()
}

/// How a dial is written in a formula: `Air flow` as `Air_flow`.
pub fn word(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// Whether formulas give this word a meaning of their own.
pub fn taken(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "v" | "time" | "pi" | "if" | "min" | "max" | "clamp" | "pow" | "atan2" | "and" | "or" | "not" | "true" | "false") || one(&name.to_ascii_lowercase()).is_some()
}

fn one(name: &str) -> Option<One> {
    Some(match name {
        "abs" => One::Abs, "sqrt" => One::Sqrt, "exp" => One::Exp, "ln" => One::Ln, "log10" => One::Log10, "sin" => One::Sin, "cos" => One::Cos, "tan" => One::Tan,
        "round" => One::Round, "floor" => One::Floor, "ceil" => One::Ceil,
        _ => return None,
    })
}

const SIGNS: &[(&str, Do, u8)] = &[
    // Longer signs first.
    ("<<", Do::Left, 5), (">>", Do::Right, 5), ("<=", Do::LessEq, 3), (">=", Do::MoreEq, 3), ("==", Do::Same, 3), ("!=", Do::Other, 3),
    ("or", Do::Or, 1), ("and", Do::And, 2), ("<", Do::Less, 3), (">", Do::More, 3),
    ("|", Do::BitOr, 4), ("&", Do::BitAnd, 5),
    ("+", Do::Add, 6), ("-", Do::Sub, 6), ("*", Do::Mul, 7), ("/", Do::Div, 7), ("%", Do::Rem, 7), ("^", Do::Pow, 9),
];

struct Parser<'a> {
    left: &'a str,
    names: Names<'a>,
    depth: usize,
    /// The size of the named values in it.
    copied: usize,
}

type R<T> = Result<T, String>;

impl<'a> Parser<'a> {
    fn space(&mut self) {
        self.left = self.left.trim_start();
    }
    fn take(&mut self, sign: &str) -> bool {
        self.space();
        let Some(rest) = self.left.strip_prefix(sign) else { return false };
        self.left = rest;
        true
    }
    fn want(&mut self, sign: &str) -> R<()> {
        if self.take(sign) { Ok(()) } else { Err(format!("{sign} is missing {}", self.place())) }
    }
    fn place(&self) -> String {
        let here: String = self.left.chars().take(12).collect();
        if here.is_empty() { "at the end".into() } else { format!("before \"{here}\"") }
    }
    /// The next letters, digits and underscores.
    fn word(&mut self) -> &'a str {
        self.space();
        self.letters()
    }
    fn letters(&mut self) -> &'a str {
        let end = self.left.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(self.left.len());
        let (word, rest) = self.left.split_at(end);
        self.left = rest;
        word
    }

    fn sign(&self) -> Option<(&'static str, Do, u8)> {
        let left = self.left.trim_start();
        SIGNS.iter().copied().find(|(s, ..)| {
            let Some(rest) = left.strip_prefix(s) else { return false };
            // `orange` does not begin with `or`.
            !s.starts_with(|c: char| c.is_ascii_alphabetic()) || !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        })
    }

    fn formula(&mut self, least: u8) -> R<Formula> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err("it has too many brackets inside each other".into());
        }
        let mut a = self.unit()?;
        while let Some((text, op, rank)) = self.sign().filter(|s| s.2 >= least) {
            self.take(text);
            // Only the power goes from right to left.
            let b = self.formula(if op == Do::Pow { rank } else { rank + 1 })?;
            a = Formula::Two(op, a.into(), b.into());
        }
        self.depth -= 1;
        Ok(a)
    }

    fn unit(&mut self) -> R<Formula> {
        self.space();
        if self.take("(") {
            let f = self.formula(0)?;
            self.want(")")?;
            return Ok(f);
        }
        // -2^2 is -4, as on paper.
        for (sign, op, rank) in [("-", One::Neg, 8), ("!", One::Not, 8)] {
            if self.take(sign) {
                return Ok(Formula::One(op, self.formula(rank)?.into()));
            }
        }
        if self.left.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return self.number();
        }
        let before = self.left;
        let name = self.word();
        if name.is_empty() {
            return Err(format!("a number or a name is missing {}", self.place()));
        }
        if self.left.trim_start().starts_with('(') && name != "not" {
            return self.call(name);
        }
        let find = |all: &[String]| all.iter().position(|n| n.eq_ignore_ascii_case(name));
        Ok(match name {
            "not" => Formula::One(One::Not, self.formula(3)?.into()),
            "time" => Formula::Time,
            "pi" => Formula::Number(std::f64::consts::PI),
            "true" => Formula::Number(1.),
            "false" => Formula::Number(0.),
            _ => {
                if let Some(i) = find(self.names.dials) {
                    Formula::Dial(i)
                } else if let Some(i) = find(self.names.registers) {
                    Formula::Register(i)
                } else if let Some((_, f)) = self.names.named.iter().find(|n| n.0.eq_ignore_ascii_case(name)) {
                    // Each use is a copy, and those could grow without end.
                    self.copied += f.size();
                    if self.copied > LARGEST {
                        return Err(TOO_LARGE.into());
                    }
                    f.clone()
                } else {
                    self.left = before;
                    return Err(self.unknown(name));
                }
            }
        })
    }

    fn unknown(&self, name: &str) -> String {
        if self.names.nodes.iter().any(|n| n == name) {
            return format!("{name} is a leg. V({name}) is its voltage");
        }
        let known: Vec<&str> = self.names.dials.iter().chain(self.names.registers).chain(self.names.named.iter().map(|n| &n.0)).map(String::as_str).filter(|n| !n.is_empty()).collect();
        if known.is_empty() { format!("nothing is called {name}, and there are no dials") } else { format!("nothing is called {name}. There is: {}", known.join(", ")) }
    }

    fn number(&mut self) -> R<Formula> {
        if let Some(hex) = self.left.strip_prefix("0x").or(self.left.strip_prefix("0X")) {
            self.left = hex;
            let digits = self.letters().replace('_', "");
            return u32::from_str_radix(&digits, 16).map(|n| Formula::Number(n.into())).map_err(|_| format!("0x{digits} is not a number of up to 32 bits"));
        }
        let b = self.left.as_bytes();
        let digits = |mut i: usize| {
            while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'_') { i += 1 }
            i
        };
        let mut end = digits(0);
        if b.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(b.get(end), Some(b'e' | b'E')) {
            let from = end + 1 + matches!(b.get(end + 1), Some(b'+' | b'-')) as usize;
            if digits(from) > from {
                end = digits(from);
            }
        }
        let text = self.left[..end].replace('_', "");
        self.left = &self.left[end..];
        let number: f64 = text.parse().map_err(|_| format!("{text} is not a number"))?;
        // `4.7k`, but not `4kg`.
        let unit = self.letters();
        let by = match unit { "" => 1., "k" | "K" => 1e3, "M" => 1e6, "m" => 1e-3, "u" => 1e-6, "n" => 1e-9, _ => return Err(format!("{text}{unit} is not a number. k, M, m, u and n can follow one")) };
        let n = number * by;
        if n.is_finite() { Ok(Formula::Number(n)) } else { Err(format!("{text} is too large")) }
    }

    fn call(&mut self, name: &str) -> R<Formula> {
        self.want("(")?;
        if name == "V" || name == "v" {
            let end = self.left.find(')').ok_or(") is missing after V(")?;
            let inner = &self.left[..end];
            self.left = &self.left[end + 1..];
            let nodes: Vec<usize> = inner.split(',').map(|n| {
                let n = n.trim().trim_matches(['"', '\'']);
                self.names.nodes.iter().position(|x| x == n).ok_or_else(|| format!("there is no leg {n}. There is: {}", self.names.nodes.join(", ")))
            }).collect::<R<_>>()?;
            return match nodes[..] {
                [a] => Ok(Formula::Volts(a)),
                [a, b] => Ok(Formula::Two(Do::Sub, Formula::Volts(a).into(), Formula::Volts(b).into())),
                _ => Err("V takes one leg, or two to compare them".into()),
            };
        }
        let mut args = Vec::new();
        if !self.take(")") {
            loop {
                args.push(self.formula(0)?);
                if self.take(")") {
                    break;
                }
                self.want(",")?;
            }
        }
        let count = args.len();
        let mut args = args.into_iter();
        let mut next = || args.next().unwrap_or(Formula::Number(0.));
        let two = |op, a: Formula, b: Formula| Formula::Two(op, a.into(), b.into());
        let (wanted, out) = match name {
            "min" => (2, two(Do::Min, next(), next())),
            "max" => (2, two(Do::Max, next(), next())),
            "pow" => (2, two(Do::Pow, next(), next())),
            "atan2" => (2, two(Do::Atan2, next(), next())),
            "clamp" => (3, two(Do::Min, two(Do::Max, next(), next()), next())),
            "if" => (3, Formula::If(Box::new([next(), next(), next()]))),
            _ => match one(name) {
                Some(op) => (1, Formula::One(op, next().into())),
                None => return Err(format!("there is no function {name}. There are V, if, min, max, clamp, abs, sqrt, exp, ln, log10, pow, sin, cos, tan, atan2, round, floor and ceil")),
            },
        };
        if count == wanted { Ok(out) } else { Err(format!("{name} takes {wanted} values, not {count}")) }
    }
}

/// Whole numbers for bit operations. Registers have up to 32 bits.
fn bits(x: f64) -> i64 {
    x as i64
}

impl Formula {
    pub fn read(text: &str, names: Names) -> R<Self> {
        if text.len() > LONGEST {
            return Err(format!("it is longer than {LONGEST} characters"));
        }
        let mut p = Parser { left: text, names, depth: 0, copied: 0 };
        let f = p.formula(0)?;
        p.space();
        let size = f.size();
        if size > LARGEST {
            return Err(TOO_LARGE.into());
        }
        if let Some(total) = names.total {
            total.set(total.get() + size);
            if total.get() > MOST_TOGETHER {
                return Err("the formulas of this file are too large together. Let fewer of them use long values".into());
            }
        }
        if p.left.is_empty() { Ok(f) } else { Err(format!("this does not belong there: \"{}\"", p.left.chars().take(20).collect::<String>())) }
    }

    fn size(&self) -> usize {
        1 + match self {
            Self::One(_, a) => a.size(),
            Self::Two(_, a, b) => a.size() + b.size(),
            Self::If(f) => f.iter().map(Self::size).sum(),
            _ => 0,
        }
    }

    /// Always a number that can be worked with.
    pub fn value(&self, v: &Values) -> f64 {
        let x = self.raw(v);
        x.clamp(-1e15, 1e15)
    }

    pub fn holds(&self, v: &Values) -> bool {
        self.value(v) != 0.
    }

    /// A division by zero gives zero, wherever it is in the formula, and so does what has no result.
    fn raw(&self, v: &Values) -> f64 {
        let x = self.work(v);
        if x.is_nan() { 0. } else { x.clamp(-1e300, 1e300) }
    }

    fn work(&self, v: &Values) -> f64 {
        let at = |all: &[f64], i: usize| all.get(i).copied().unwrap_or(0.);
        match self {
            Self::Number(n) => *n,
            Self::Dial(i) => at(v.dials, *i),
            Self::Volts(i) => at(v.volts, *i),
            Self::Register(i) => at(v.registers, *i),
            Self::Time => v.time,
            Self::If(f) => if f[0].holds(v) { f[1].raw(v) } else { f[2].raw(v) },
            Self::One(op, a) => {
                let a = a.raw(v);
                match op {
                    One::Neg => -a,
                    One::Not => (a == 0.) as u8 as f64,
                    One::Abs => a.abs(),
                    One::Sqrt => a.max(0.).sqrt(),
                    One::Exp => a.exp(),
                    One::Ln | One::Log10 if a <= 0. => 0.,
                    One::Ln => a.ln(),
                    One::Log10 => a.log10(),
                    One::Sin => a.sin(),
                    One::Cos => a.cos(),
                    One::Tan => a.tan(),
                    One::Round => a.round(),
                    One::Floor => a.floor(),
                    One::Ceil => a.ceil(),
                }
            }
            Self::Two(op, a, b) => {
                let (a, b) = (a.raw(v), b.raw(v));
                let yes = |b: bool| b as u8 as f64;
                match op {
                    Do::Add => a + b,
                    Do::Sub => a - b,
                    Do::Mul => a * b,
                    Do::Div | Do::Rem if b == 0. => 0.,
                    Do::Div => a / b,
                    Do::Rem => a % b,
                    Do::Pow if a == 0. && b < 0. => 0.,
                    Do::Pow => a.powf(b),
                    Do::Less => yes(a < b),
                    Do::LessEq => yes(a <= b),
                    Do::More => yes(a > b),
                    Do::MoreEq => yes(a >= b),
                    Do::Same => yes(a == b),
                    Do::Other => yes(a != b),
                    Do::And => yes(a != 0. && b != 0.),
                    Do::Or => yes(a != 0. || b != 0.),
                    Do::BitAnd => (bits(a) & bits(b)) as f64,
                    Do::BitOr => (bits(a) | bits(b)) as f64,
                    Do::Left => bits(a).wrapping_shl(bits(b).clamp(0, 31) as u32) as f64,
                    Do::Right => (bits(a) >> bits(b).clamp(0, 63)) as f64,
                    Do::Min => a.min(b),
                    Do::Max => a.max(b),
                    Do::Atan2 => a.atan2(b),
                }
            }
        }
    }
}

/// Words with formulas in braces: `{Moisture:0} % wet`. The digit says how many decimals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text(Vec<Piece>);

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Plain(String),
    Value(Formula, usize),
}

impl Text {
    /// Only words.
    pub fn plain(words: &str) -> Self {
        Self(vec![Piece::Plain(words.into())])
    }
    pub fn read(text: &str, names: Names) -> R<Self> {
        let mut out = Vec::new();
        let mut left = text;
        while let Some(open) = left.find('{') {
            let close = left[open..].find('}').map(|c| c + open).ok_or("} is missing")?;
            if open > 0 {
                out.push(Piece::Plain(left[..open].into()));
            }
            let inner = &left[open + 1..close];
            let (formula, digits) = match inner.rsplit_once(':') {
                Some((f, d)) => (f, d.trim().parse::<usize>().ok().filter(|d| *d < 7).ok_or_else(|| format!("after the colon comes a number of decimals from 0 to 6, not \"{d}\""))?),
                None => (inner, 0),
            };
            out.push(Piece::Value(Formula::read(formula, names)?, digits));
            left = &left[close + 1..];
        }
        if !left.is_empty() {
            out.push(Piece::Plain(left.into()));
        }
        Ok(Self(out))
    }

    pub fn show(&self, v: &Values) -> String {
        let mut out = String::new();
        for p in &self.0 {
            match p {
                Piece::Plain(t) => out += t,
                Piece::Value(f, digits) => {
                    // Without a minus before zero.
                    let by = 10f64.powi(*digits as i32);
                    let _ = write!(out, "{:.*}", digits, (f.value(v) * by).round() / by + 0.);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> Result<f64, String> {
        let dials = ["Moisture".to_string(), "Air_flow".into()];
        let nodes = ["VCC".to_string(), "A+".into(), "OUT".into()];
        let names = Names { dials: &dials, nodes: &nodes, ..Default::default() };
        Ok(Formula::read(text, names)?.value(&Values { dials: &[40., 2.], volts: &[5., 1.5, 3.], registers: &[], time: 7. }))
    }

    #[test]
    fn formulas_count_as_on_paper() {
        for (text, want) in [
            ("1 + 2 * 3", 7.), ("(1 + 2) * 3", 9.), ("2 ^ 3 ^ 2", 512.), ("-2 ^ 2", -4.), ("2 ^ -1", 0.5), ("10 - 3 - 2", 5.), ("8 / 4 / 2", 1.),
            ("10k * (1 - Moisture / 100)", 6000.), ("4.7k", 4700.), ("1e3 + 2_000", 3000.), ("0xF0 >> 4 | 1 << 4", 31.), ("7 & 2 + 1", 3.),
            ("V(VCC)", 5.), ("V(VCC, OUT)", 2.), ("V(\"A+\") > 1 and moisture == 40", 1.), ("V(A+) > 2 or not Air_flow > 3", 1.), ("not 0", 1.), ("!1", 0.),
            ("if(Air_flow > 1, 10, 20)", 10.), ("clamp(50, 0, 10) + min(1, 2) + max(1, 2)", 13.), ("round(2.5) + floor(-0.5)", 2.), ("time", 7.), ("atan2(1, 1) * 4 - pi", 0.),
            ("5 % 3", 2.), ("1 < 2 and 2 <= 2 and 3 > 2 and 3 >= 3 and 1 != 2", 1.),
            // Nothing goes wrong, whatever a file says.
            ("1 / 0", 0.), ("0 / 0", 0.), ("ln(0)", 0.), ("sqrt(-1)", 0.), ("10 ^ 300 * 10 ^ 300", 1e15), ("1 << 9999", (1u64 << 31) as f64), ("1 >> -5", 1.), ("1e14 * 1e14", 1e15),
        ] {
            assert_eq!(value(text), Ok(want), "{text}");
        }
    }

    #[test]
    fn mistakes_are_explained() {
        for (text, part) in [
            ("", "is missing at the end"), ("1 +", "is missing at the end"), ("(1", ") is missing"), ("1 2", "does not belong"), ("Humidity", "There is: Moisture, Air_flow"),
            ("OUT > 1", "V(OUT) is its voltage"), ("V(IN)", "there is no leg IN"), ("V(VCC", ") is missing"), ("foo(1)", "no function foo"), ("min(1)", "min takes 2 values, not 1"),
            ("4kg", "is not a number"), ("0xZZ", "is not a number"), ("0x123456789", "32 bits"), ("1e999", "too large"),
        ] {
            let e = value(text).expect_err(text);
            assert!(e.contains(part), "{text}: {e}");
        }
        for text in ["(".repeat(900), "-".repeat(900), "2^".repeat(400) + "1", "not ".repeat(200) + "1", "1+".repeat(5000) + "1"] {
            assert!(value(&text).is_err());
        }
        assert!(value(&("1+".repeat(400) + "1")).is_ok());
        assert!(value("ä + 1").is_err() && value("1 ä").is_err() && value("V(ä").is_err());
    }

    #[test]
    fn texts_show_values() {
        let dials = ["Moisture".to_string()];
        let names = Names { dials: &dials, ..Default::default() };
        let v = Values { dials: &[-0.04], ..Default::default() };
        let show = |t: &str| Text::read(t, names).map(|t| t.show(&v));
        assert_eq!(show("{Moisture:2} % wet, {Moisture:1}").unwrap(), "-0.04 % wet, 0.0");
        assert_eq!(show("plain").unwrap(), "plain");
        assert!(show("{Moisture").is_err() && show("{Moisture:x}").is_err() && show("{}").is_err());
    }
}
