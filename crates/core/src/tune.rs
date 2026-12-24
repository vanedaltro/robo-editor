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
}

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
            let integer = !literal.as_str().contains('.');
            let (min, max): (f64, f64) = (c[3].parse().ok()?, c[4].parse().ok()?);
            if min >= max {
                return None;
            }
            let step = c.get(5).and_then(|s| s.as_str().parse().ok()).filter(|s| *s > 0.0);
            Some(Param {
                name: c[1].to_string(),
                value: literal.as_str().parse().ok()?,
                min,
                max,
                step: step.unwrap_or(if integer { 1.0 } else { nice_step((max - min) / 200.0) }),
                integer,
                path: path.to_path_buf(),
                line: src[..literal.start()].matches('\n').count() as u32,
                literal: literal.range(),
            })
        })
        .collect()
}

/// Rounds down to 1, 2 or 5 times a power of ten.
fn nice_step(raw: f64) -> f64 {
    let mag = 10f64.powf(raw.log10().floor());
    let lead = raw / mag;
    mag * if lead >= 5.0 { 5.0 } else if lead >= 2.0 { 2.0 } else { 1.0 }
}

impl Param {
    pub fn format(&self, value: f64) -> String {
        if self.integer {
            return format!("{}", value.round() as i64);
        }
        let decimals = (-self.step.log10()).ceil().clamp(1.0, 6.0) as usize;
        let s = format!("{value:.decimals$}");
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
/// it was scanned.
pub fn write_back(src: &str, name: &str, value: f64) -> Option<(Range<usize>, String)> {
    let p = find(Path::new(""), src).into_iter().find(|p| p.name == name)?;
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
    fn write_back_changes_only_the_literal() {
        let (range, text) = write_back(SRC, "kp", 3.25).unwrap();
        let mut out = SRC.to_string();
        out.replace_range(range, &text);
        assert_eq!(out, SRC.replace("1.80f", "3.25f"));
        assert!(write_back(SRC, "missing", 1.0).is_none());
    }

    #[test]
    fn rust_syntax_works() {
        let p = find(Path::new("m.rs"), "let mut gain: f32 = 0.5; // @tune -1..1");
        assert_eq!((p[0].name.as_str(), p[0].min), ("gain", -1.0));
    }
}
