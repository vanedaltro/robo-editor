//! Live-tunable constants.
//!
//! A line such as `float kp = 1.8; // @tune 0..10` becomes a slider. Moving it
//! sends `kp=1.8` over serial; saving it rewrites the literal in the source.

use regex::Regex;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub integer: bool,
    pub path: PathBuf,
    pub line: u32,
    literal: Range<usize>,
    /// The value as the code writes it.
    text: String,
    /// Digits after the point that every mark of the slider needs.
    digits: usize,
}

static REAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:float|double|f32|f64)\b").unwrap());
static WHOLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:u?int(?:_fast|_least)?(?:\d+|ptr)?(?:_t)?|unsigned|long|short|char|byte|word|s?size_t|[iu](?:8|16|32|64|128|size))\b").unwrap());

static PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^[^/\n]*?\b(\w+)\s*(?::\s*\w+\s*)?=\s*(-?\d+(?:\.\d*)?)[fF]?\s*;[ \t]*//[ \t]*@tune[ \t]+(-?\d+(?:\.\d+)?)[ \t]*\.\.[ \t]*(-?\d+(?:\.\d+)?)(?:[ \t]+step[ \t]+(\d+(?:\.\d+)?))?",
    )
    .unwrap()
});

pub fn find(path: &Path, src: &str) -> Vec<Param> {
    PARAM
        .captures_iter(src)
        .filter_map(|c| {
            let literal = c.get(2)?;
            let text = literal.as_str();
            let (mut min, mut max): (f64, f64) = (c[3].parse().ok()?, c[4].parse().ok()?);
            let step = c.get(5).and_then(|s| s.as_str().parse().ok()).filter(|s| *s > 0.0);
            // This statement only: others may stand before it on the line.
            let before = &src[c.get(0)?.start()..literal.start()];
            let declared = &before[before.rfind([';', '{', '}']).map_or(0, |i| i + 1)..];
            // The type decides. Without one, a value is whole if nothing about it is not.
            let integer = !REAL.is_match(declared)
                && (WHOLE.is_match(declared) || !text.contains('.') && [min, max, step.unwrap_or(1.0)].iter().all(|v| v.fract() == 0.0));
            if integer {
                (min, max) = (min.ceil(), max.floor());
            }
            if min >= max {
                return None;
            }
            let step = match step {
                Some(s) if integer => s.round().max(1.0),
                Some(s) => s,
                None if integer => 1.0,
                None => nice_step((max - min) / 200.0),
            };
            Some(Param {
                name: c[1].to_string(),
                value: text.parse().ok()?,
                min,
                max,
                step,
                integer,
                path: path.to_path_buf(),
                line: src[..literal.start()].matches('\n').count() as u32,
                literal: literal.range(),
                text: text.to_string(),
                digits: [min, max, step].into_iter().map(digits).max().unwrap_or(0),
            })
        })
        .collect()
}

/// Digits after the point that write a number exactly, but for rounding noise.
fn digits(v: f64) -> usize {
    (0..12).find(|d| {
        let shifted = v.abs() * 10f64.powi(*d);
        (shifted - shifted.round()).abs() <= 1e-9 * shifted.max(1e-3)
    }).unwrap_or(12) as usize
}

/// Rounds down to 1, 2 or 5 times a power of ten.
fn nice_step(raw: f64) -> f64 {
    let mag = 10f64.powf(raw.log10().floor());
    let lead = raw / mag;
    mag * if lead >= 5.0 { 5.0 } else if lead >= 2.0 { 2.0 } else { 1.0 }
}

impl Param {
    /// A value as the code and the board get it. The one in the code stays as it
    /// is written there, however fine it is.
    pub fn format(&self, value: f64) -> String {
        // The desktop's sliders think in f32.
        if value == self.value || value == self.value as f32 as f64 {
            return self.text.clone();
        }
        if self.integer {
            return format!("{}", value.round() as i64);
        }
        let s = format!("{value:.*}", self.digits.max(1));
        let s = s.trim_end_matches('0');
        if s.ends_with('.') { format!("{s}0") } else { s.to_string() }
    }

    /// The line sent to the board.
    pub fn command(&self, value: f64) -> String {
        format!("{}={}", self.name, self.format(value))
    }
}

/// The edit that stores `value` in the source: a byte range and its new text.
/// The parameter is located again, so this is safe on text that changed since
/// it was scanned. Functions may use the same name twice; the one nearest to
/// `line` is meant.
pub fn write_back(src: &str, name: &str, line: u32, value: f64) -> Option<(Range<usize>, String)> {
    let p = find(Path::new(""), src).into_iter().filter(|p| p.name == name).min_by_key(|p| p.line.abs_diff(line))?;
    let text = p.format(value);
    Some((p.literal, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "float kp = 1.80f; // @tune 0..10\nint speed=120; // @tune 0..255 step 5\nfloat other = 2.0; // plain\n// float off = 1.0; // @tune 0..1\nstatic volatile float kd = 0.05; // @tune 0..0.5\n";

    #[test]
    fn finds_annotated_values_only() {
        let p = find(Path::new("m.cpp"), SRC);
        let names: Vec<_> = p.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["kp", "speed", "kd"]);
        assert_eq!((p[0].step, p[1].step, p[1].line), (0.05, 5.0, 1));
        assert_eq!(p[1].command(130.4), "speed=130");
        assert_eq!(p[0].command(2.0), "kp=2.0");
    }

    #[test]
    fn every_mark_of_a_slider_survives_as_text() {
        for (line, integer) in [
            ("float kp = 0.0; // @tune 0..2 step 0.25", false),
            ("float kp = 2; // @tune 0..5 step 0.5", false),
            ("float kp = 1; // @tune 0..5 step 0.1", false),
            ("float kp = 1.0; // @tune 0.125..3 step 0.5", false),
            ("float kp = 0.0004; // @tune 0..0.001", false),
            ("float kp = 0.1; // @tune 0..1 step 0.0125", false),
            ("auto kp = 1; // @tune 0..5 step 0.5", false),
            ("double kp = 3; // @tune 0..10", false),
            ("int a = 0; float kp = 3; // @tune 0..10", false),
            ("uint8_t kp = 3; // @tune 0..10 step 0.5", true),
            ("const int kp = 3; // @tune 0.5..9.5", true),
            ("let kp: i32 = 3; // @tune 0..10 step 2", true),
            ("speed = 3; // @tune 0..10", true),
        ] {
            let p = &find(Path::new("m.cpp"), line)[0];
            assert_eq!(p.integer, integer, "{line}");
            for k in 0..=((p.max - p.min) / p.step + 1e-9) as i32 {
                let mark = p.min + k as f64 * p.step;
                let back: f64 = p.format(mark).parse().unwrap();
                assert!((back - mark).abs() < p.step * 1e-6, "{line}: {mark} became {back}");
                assert!(!integer || back.fract() == 0. && (p.min..=p.max).contains(&back), "{line}: {back}");
            }
        }
    }

    #[test]
    fn a_value_nobody_moved_is_sent_as_the_code_has_it() {
        for text in ["1.234", "0.0004", "1.80", "7", "-3.14159265"] {
            let src = format!("float kp = {text}; // @tune -10..10");
            let p = &find(Path::new("m.cpp"), &src)[0];
            assert_eq!(p.command(p.value), format!("kp={text}"));
            assert_eq!(p.format(p.value as f32 as f64), text);
            assert_eq!(write_back(&src, "kp", 0, p.value).unwrap().1, text);
        }
    }

    #[test]
    fn write_back_changes_only_the_literal() {
        let (range, text) = write_back(SRC, "kp", 0, 3.25).unwrap();
        let mut out = SRC.to_string();
        out.replace_range(range, &text);
        assert_eq!(out, SRC.replace("1.80f", "3.25f"));
        assert!(write_back(SRC, "missing", 0, 1.0).is_none());
    }

    #[test]
    fn write_back_tells_equal_names_apart_by_line() {
        let src = "void a() {\n  static int gain = 1; // @tune 0..9\n}\nvoid b() {\n  static int gain = 2; // @tune 0..9\n}\n";
        for (line, literal) in [(1, "1"), (4, "2"), (5, "2")] {
            let (range, text) = write_back(src, "gain", line, 9.).unwrap();
            assert_eq!((&src[range], text.as_str()), (literal, "9"), "{line}");
        }
    }

    #[test]
    fn rust_syntax_works() {
        let p = find(Path::new("m.rs"), "let mut gain: f32 = 0.5; // @tune -1..1");
        assert_eq!((p[0].name.as_str(), p[0].min), ("gain", -1.0));
    }
}
