//! Numbers as SPICE writes them: `10k`, `4.7u`, `1meg`.

/// Reads a number with SPICE's endings. Letters after the ending are a unit and are
/// ignored, as in `10uF`. `m` and `M` are both milli and mega is `meg`, which surprises many.
pub fn parse(text: &str) -> Option<f64> {
    let t = text.trim();
    let end = number_end(t.as_bytes());
    let number: f64 = t.get(..end).filter(|n| !n.is_empty())?.parse().ok()?;
    let rest = t[end..].to_ascii_lowercase().replace(['µ', 'μ'], "u");
    if !rest.chars().all(|c| c.is_alphabetic() || matches!(c, 'Ω' | '°')) {
        return None;
    }
    Some(number * scale(&rest)).filter(|v| v.is_finite())
}

fn scale(rest: &str) -> f64 {
    if rest.starts_with("meg") {
        return 1e6;
    }
    if rest.starts_with("mil") {
        return 25.4e-6;
    }
    match rest.chars().next() {
        Some('t') => 1e12,
        Some('g') => 1e9,
        Some('k') => 1e3,
        Some('m') => 1e-3,
        Some('u') => 1e-6,
        Some('n') => 1e-9,
        Some('p') => 1e-12,
        Some('f') => 1e-15,
        Some('a') => 1e-18,
        _ => 1.,
    }
}

/// Where the plain number at the start ends.
pub(crate) fn number_end(b: &[u8]) -> usize {
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    let mut any = end > start;
    if b.get(end) == Some(&b'.') {
        let after = digits(end + 1);
        any |= after > end + 1;
        end = after;
    }
    if !any {
        return 0;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = end + 1 + usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        if digits(sign) > sign {
            end = digits(sign);
        }
    }
    end
}

/// The shortest usual way to write a number, with up to `digits` digits that count.
pub fn format_with(v: f64, digits: usize) -> String {
    if v == 0. || !v.is_finite() {
        return if v == 0. { "0".into() } else { v.to_string() };
    }
    const STEPS: &[(f64, &str)] =
        &[(1e12, "t"), (1e9, "g"), (1e6, "meg"), (1e3, "k"), (1., ""), (1e-3, "m"), (1e-6, "u"), (1e-9, "n"), (1e-12, "p"), (1e-15, "f")];
    // Rounded first, so that 999.9999 becomes 1k and not 1000.
    let v: f64 = format!("{:.*e}", digits.max(1) - 1, v).parse().unwrap_or(v);
    let Some((scale, ending)) = STEPS.iter().find(|(s, _)| v.abs() >= *s * (1. - 1e-12)) else { return format!("{v:e}") };
    let n = v / scale;
    if n.abs() >= 1e4 {
        return format!("{v:e}");
    }
    let whole = n.abs().log10().floor() as i32 + 1;
    let text = format!("{:.*}", (digits as i32 - whole).max(0) as usize, n);
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{text}{ending}")
}

pub fn format(v: f64) -> String {
    format_with(v, 6)
}

/// For people: `4.70 kHz`, `12 mV`. Uses M for mega, unlike SPICE.
pub fn show(v: f64, unit: &str) -> String {
    let text = format_with(v, 4);
    let cut = number_end(text.as_bytes());
    let ending = match &text[cut..] {
        "meg" => "M",
        "u" => "µ",
        "g" => "G",
        "t" => "T",
        e => e,
    };
    match (unit, ending) {
        ("", e) => format!("{}{e}", &text[..cut]),
        ("°" | "%", _) => format!("{:.1}{unit}", v),
        // Adding zero takes the sign from what rounds to nothing.
        ("dB", _) => format!("{:.2} dB", (v * 100.).round() / 100. + 0.),
        _ => format!("{} {ending}{unit}", &text[..cut]),
    }
}

/// What people type as a value, in the way SPICE reads it: `4k7` is `4.7k`, `10 µF` is
/// `10uF`, `100 Ω` is `100`. Anything else, such as an expression or a model, stays.
pub fn clean(text: &str) -> String {
    let t = text.trim();
    if !t.contains(['µ', 'μ', 'Ω', 'Ω', ' ']) && !t.as_bytes().windows(3).any(|w| w[0].is_ascii_digit() && w[1].is_ascii_alphabetic() && w[2].is_ascii_digit()) {
        return t.into();
    }
    let plain = t.replace(['µ', 'μ'], "u").replace(['Ω', 'Ω'], "");
    let end = number_end(plain.as_bytes());
    if end == 0 {
        return plain;
    }
    let (number, rest) = plain.split_at(end);
    let rest = rest.trim();
    if !number.contains(['.', 'e', 'E']) && let Some(c) = rest.chars().next() && "kKmMunprR".contains(c) {
        let after = &rest[1..];
        // Longer ones are names of parts, such as 1N4148.
        if (1..3).contains(&after.len()) && after.bytes().all(|b| b.is_ascii_digit()) {
            return format!("{number}.{after}{}", if c.eq_ignore_ascii_case(&'r') { String::new() } else { c.to_string() });
        }
    }
    if rest.is_empty() || rest.chars().all(char::is_alphabetic) { format!("{number}{rest}") } else { plain }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_has_no_sign() {
        assert_eq!((show(-0.001, "dB"), show(-3.0103, "dB")), ("0.00 dB".into(), "-3.01 dB".into()));
    }

    #[test]
    fn reads_every_ending() {
        for (text, want) in [
            ("1k", 1e3), ("10u", 1e-5), ("1meg", 1e6), ("1MEG", 1e6), ("1M", 1e-3), ("2.5e-3", 2.5e-3), ("10uF", 1e-5),
            ("1kOhm", 1e3), ("-.5", -0.5), ("3.", 3.), ("100nH", 1e-7), ("5V", 5.), ("1mil", 25.4e-6), ("2p", 2e-12), ("1e3k", 1e6), ("10µ", 1e-5),
        ] {
            let got = parse(text).unwrap_or_else(|| panic!("{text}"));
            assert!((got - want).abs() <= want.abs() * 1e-12, "{text}: {got}");
        }
        for text in ["", "k", "{r}", "1k+2", "NPN", "1 k", "-", "e3"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn writes_what_it_reads() {
        for (v, want) in [(1e3, "1k"), (4700., "4.7k"), (1e6, "1meg"), (1e-5, "10u"), (0., "0"), (220., "220"), (999.99999, "1k"), (-0.0025, "-2.5m"), (1e-18, "1e-18"), (1e16, "1e16")] {
            assert_eq!(format(v), want);
            assert!((parse(want).unwrap() - v).abs() <= v.abs() * 1e-4);
        }
        assert_eq!(show(15915.49, "Hz"), "15.92 kHz");
        assert_eq!(show(2e6, "Hz"), "2 MHz");
    }

    #[test]
    fn cleans_what_people_type() {
        for (typed, want) in [("4k7", "4.7k"), ("10 µF", "10uF"), ("100 Ω", "100"), ("2R2", "2.2"), ("1k", "1k"), ("2N3904", "2N3904"), ("{a + b}", "{a + b}"), ("1N4148", "1N4148"), ("1e3", "1e3"), ("10 k", "10k")] {
            assert_eq!(clean(typed), want, "{typed}");
        }
    }
}
