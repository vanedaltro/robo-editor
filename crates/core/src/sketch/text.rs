//! Numbers as text and back, the way the C library of the chip does it.

use super::memory::Crash;

/// Room for one printed number or text. More is a mistake in the format.
const WIDEST: usize = 4096;
const LONGEST: usize = 64 * 1024;

/// A number in any base, as the ESP32 core writes it: with a sign in base 10 only.
pub fn number(v: i64, base: i64, how: i64) -> String {
    let (capitals, long, unsigned) = (how & 1 != 0, how & 6 != 0, how & 4 != 0);
    let minus = v < 0 && !unsigned;
    let mut u = match (minus, base == 10 || !(2..=36).contains(&base), long) {
        (true, true, _) => v.unsigned_abs(),
        (true, false, false) => u64::from(v as u32),
        _ => v as u64,
    };
    let base = if (2..=36).contains(&base) { base as u64 } else { 10 };
    let mut out = Vec::new();
    loop {
        let c = char::from_digit((u % base) as u32, 36).unwrap_or('0');
        out.push(if capitals { c.to_ascii_uppercase() } else { c });
        u /= base;
        if u == 0 {
            break;
        }
    }
    if minus && base == 10 {
        out.push('-');
    }
    out.iter().rev().collect()
}

fn special(v: f64) -> Option<&'static str> {
    if v.is_nan() { Some("nan") } else if v.is_infinite() { Some("inf") } else { None }
}
/// `%.*f` without a sign.
fn fixed(v: f64, digits: usize) -> String {
    special(v).map_or_else(|| format!("{:.digits$}", v.abs()), Into::into)
}
pub fn real(v: f64, digits: i64) -> String {
    // A negative precision counts as none, which means six.
    let digits = if digits < 0 { 6 } else { digits.min(300) as usize };
    let sign = if v.is_sign_negative() && !v.is_nan() { "-" } else { "" };
    format!("{sign}{}", fixed(v, digits))
}
/// `%.*e` without a sign.
fn exponent(v: f64, digits: usize) -> String {
    let s = format!("{:.digits$e}", v.abs());
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
}
/// `%.*g` without a sign.
fn shortest(v: f64, digits: usize, all: bool) -> String {
    let digits = digits.max(1);
    let e = exponent(v, digits - 1);
    let x: i32 = e.split_once('e').and_then(|(_, x)| x.parse().ok()).unwrap_or(0);
    let trim = |s: &str| if all || !s.contains('.') { s.to_string() } else { s.trim_end_matches('0').trim_end_matches('.').to_string() };
    if x < -4 || x >= digits as i32 {
        let (m, x) = e.split_once('e').unwrap_or((&e, "+00"));
        return format!("{}e{x}", trim(m));
    }
    trim(&fixed(v, (digits as i32 - 1 - x).max(0) as usize))
}
fn hexadecimal(v: f64) -> String {
    let bits = v.abs().to_bits();
    let (e, m) = ((bits >> 52) as i32, bits & ((1 << 52) - 1));
    if v == 0. {
        return "0x0p+0".into();
    }
    let digits = format!("{m:013x}");
    let digits = digits.trim_end_matches('0');
    let point = if digits.is_empty() { "" } else { "." };
    let (lead, e) = if e == 0 { (0, -1022) } else { (1, e - 1023) };
    format!("0x{lead}{point}{digits}p{e:+}")
}

/// `printf`. `args` are registers, each with whether it is a floating-point number, and
/// `text` reads one from memory.
pub fn format(format: &[u8], args: &[(u64, bool)], text: impl Fn(u32, Option<usize>) -> Result<Vec<u8>, Crash>) -> Result<Vec<u8>, Crash> {
    let mut out: Vec<u8> = Vec::new();
    let mut args = args.iter().copied();
    let mut i = 0;
    while i < format.len() && out.len() < LONGEST {
        if format[i] != b'%' {
            out.push(format[i]);
            i += 1;
            continue;
        }
        i += 1;
        let (mut left, mut plus, mut space, mut other, mut zero) = (false, false, false, false, false);
        while let Some(c) = format.get(i) {
            match c {
                b'-' => left = true,
                b'+' => plus = true,
                b' ' => space = true,
                b'#' => other = true,
                b'0' => zero = true,
                _ => break,
            }
            i += 1;
        }
        let mut size = |i: &mut usize| -> Option<i64> {
            if format.get(*i) == Some(&b'*') {
                *i += 1;
                return Some(i64::from(args.next().map_or(0, |a| a.0) as i32));
            }
            let mut n = None;
            while let Some(c) = format.get(*i).filter(|c| c.is_ascii_digit()) {
                n = Some((n.unwrap_or(0) * 10 + i64::from(c - b'0')).min(1 << 30));
                *i += 1;
            }
            n
        };
        let mut width = size(&mut i).unwrap_or(0);
        if width < 0 {
            (left, width) = (true, -width);
        }
        let width = (width as usize).min(WIDEST);
        let mut precision = None;
        if format.get(i) == Some(&b'.') {
            i += 1;
            precision = Some(size(&mut i).unwrap_or(0)).filter(|p| *p >= 0).map(|p| (p as usize).min(WIDEST));
        }
        let (mut half, mut long) = (0, 0);
        while let Some(c) = format.get(i) {
            match c {
                b'h' => half += 1,
                b'l' => long += 1,
                b'j' | b'q' => long = 2,
                b'z' | b't' | b'L' => {}
                _ => break,
            }
            i += 1;
        }
        let Some(&kind) = format.get(i) else { break };
        i += 1;
        // A number in front of which zeros go behind the sign.
        let (sign, body, number): (String, Vec<u8>, bool) = match kind {
            b'%' => {
                out.push(b'%');
                continue;
            }
            b'c' => (String::new(), vec![args.next().map_or(0, |a| a.0) as u8], false),
            b's' => {
                let at = args.next().map_or(0, |a| a.0) as u32;
                (String::new(), if at == 0 { b"(null)".to_vec() } else { text(at, precision)? }, false)
            }
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'b' | b'p' => {
                let v = args.next().map_or(0, |a| a.0);
                let signed = matches!(kind, b'd' | b'i');
                let v = match (long >= 2, half, signed) {
                    (true, ..) => v as i64,
                    (_, 0, true) => i64::from(v as i32),
                    (_, 0, false) => i64::from(v as u32),
                    (_, 1, true) => i64::from(v as i16),
                    (_, 1, false) => i64::from(v as u16),
                    (_, _, true) => i64::from(v as i8),
                    _ => i64::from(v as u8),
                };
                let sign = if signed && v < 0 { "-" } else if signed && plus { "+" } else if signed && space { " " } else { "" };
                let u = if signed { v.unsigned_abs() } else { v as u64 };
                let mut digits = match kind {
                    b'x' | b'p' => format!("{u:x}"),
                    b'X' => format!("{u:X}"),
                    b'o' => format!("{u:o}"),
                    b'b' => format!("{u:b}"),
                    _ => u.to_string(),
                };
                if precision == Some(0) && u == 0 {
                    digits.clear();
                }
                while digits.len() < precision.unwrap_or(0) {
                    digits.insert(0, '0');
                }
                if kind == b'o' && other && !digits.starts_with('0') {
                    digits.insert(0, '0');
                }
                let front = match kind {
                    b'p' => "0x",
                    b'x' if other && u != 0 => "0x",
                    b'X' if other && u != 0 => "0X",
                    _ => "",
                };
                (format!("{sign}{front}"), digits.into_bytes(), precision.is_none())
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                let v = f64::from_bits(args.next().map_or(0, |a| a.0));
                let sign = if v.is_sign_negative() && !v.is_nan() { "-" } else if plus { "+" } else if space { " " } else { "" };
                let p = precision.unwrap_or(6);
                let mut body = match special(v) {
                    Some(s) => s.to_string(),
                    None => match kind.to_ascii_lowercase() {
                        b'f' => fixed(v, p),
                        b'e' => exponent(v, p),
                        b'g' => shortest(v, p, other),
                        _ => hexadecimal(v),
                    },
                };
                if other && p == 0 && kind.eq_ignore_ascii_case(&b'f') && v.is_finite() {
                    body.push('.');
                }
                if kind.is_ascii_uppercase() {
                    body = body.to_ascii_uppercase();
                }
                (sign.into(), body.into_bytes(), v.is_finite())
            }
            other => {
                // The chip prints what it does not understand.
                out.extend([b'%', other]);
                continue;
            }
        };
        let fill = width.saturating_sub(sign.len() + body.len());
        if left {
            out.extend(sign.bytes().chain(body));
            out.resize(out.len() + fill, b' ');
        } else if zero && number {
            out.extend(sign.bytes());
            out.resize(out.len() + fill, b'0');
            out.extend(body);
        } else {
            out.resize(out.len() + fill, b' ');
            out.extend(sign.bytes().chain(body));
        }
    }
    Ok(out)
}

/// The whole number at the start of a text, how many bytes it has, and whether it has a minus.
pub fn whole(s: &[u8], mut base: u32) -> (u64, usize, bool) {
    let mut i = s.iter().take_while(|c| c.is_ascii_whitespace() || **c == 11).count();
    let minus = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let digit = |i: usize, base: u32| s.get(i).and_then(|c| char::from(*c).to_digit(36)).filter(|d| *d < base);
    let hex = s.get(i) == Some(&b'0') && matches!(s.get(i + 1), Some(b'x' | b'X')) && digit(i + 2, 16).is_some();
    if (base == 0 || base == 16) && hex {
        (base, i) = (16, i + 2);
    } else if base == 0 {
        base = if s.get(i) == Some(&b'0') { 8 } else { 10 };
    }
    let (start, mut v) = (i, 0u64);
    while let Some(d) = digit(i, base.clamp(2, 36)) {
        v = v.saturating_mul(u64::from(base)).saturating_add(u64::from(d));
        i += 1;
    }
    if i == start { (0, 0, false) } else { (v, i, minus) }
}
/// Kept within 32 bits, as `strtol` does.
pub fn long(v: u64, minus: bool) -> i64 {
    if minus { -(v.min(1 << 31) as i64) } else { v.min(i32::MAX as u64) as i64 }
}

/// The same for a number with a point or exponent.
pub fn float(s: &[u8]) -> (f64, usize) {
    let mut i = s.iter().take_while(|c| c.is_ascii_whitespace() || **c == 11).count();
    let start = i;
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let digits = |i: usize| s[i.min(s.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
    let sign = if s.get(start) == Some(&b'-') { -1. } else { 1. };
    for (name, v) in [("infinity", f64::INFINITY), ("inf", f64::INFINITY), ("nan", f64::NAN)] {
        if s[i..].len() >= name.len() && s[i..i + name.len()].eq_ignore_ascii_case(name.as_bytes()) {
            return (sign * v, i + name.len());
        }
    }
    let whole = digits(i);
    i += whole;
    let mut part = 0;
    if s.get(i) == Some(&b'.') {
        part = digits(i + 1);
        if whole + part > 0 {
            i += 1 + part;
        }
    }
    if whole + part == 0 {
        return (0., 0);
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let sign = matches!(s.get(i + 1), Some(b'-' | b'+')) as usize;
        let n = digits(i + 1 + sign);
        if n > 0 {
            i += 1 + sign + n;
        }
    }
    (std::str::from_utf8(&s[start..i]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.), i)
}

/// What `sscanf` stores for one argument.
pub enum Found {
    Whole(u64, u32),
    Real(f64, bool),
    Text(Vec<u8>, bool),
}

/// `sscanf`: what to store, and the result.
pub fn scan(s: &[u8], format: &[u8]) -> (Vec<Found>, i64) {
    let (mut found, mut count) = (Vec::new(), 0);
    let (mut at, mut i) = (0, 0);
    let space = |c: u8| c.is_ascii_whitespace() || c == 11;
    while i < format.len() {
        let c = format[i];
        i += 1;
        if space(c) {
            at += s[at..].iter().take_while(|c| space(**c)).count();
            continue;
        }
        if c != b'%' {
            if s.get(at) != Some(&c) {
                return (found, if at >= s.len() && count == 0 { -1 } else { count });
            }
            at += 1;
            continue;
        }
        let skip = format.get(i) == Some(&b'*');
        i += skip as usize;
        let mut width = 0usize;
        while let Some(d) = format.get(i).filter(|c| c.is_ascii_digit()) {
            width = (width * 10 + usize::from(d - b'0')).min(1 << 20);
            i += 1;
        }
        let width = if width == 0 { usize::MAX } else { width };
        let mut size = 4;
        let mut double = false;
        while let Some(c) = format.get(i) {
            match c {
                b'h' => size /= 2,
                b'l' if double => size = 8,
                b'l' => double = true,
                b'z' | b'j' => {}
                _ => break,
            }
            i += 1;
        }
        let Some(&kind) = format.get(i) else { break };
        i += 1;
        if !matches!(kind, b'c' | b'[' | b'n') {
            at += s[at..].iter().take_while(|c| space(**c)).count();
        }
        let rest = &s[at..];
        let rest = &rest[..rest.len().min(width)];
        let (n, value) = match kind {
            b'%' if rest.first() == Some(&b'%') => {
                at += 1;
                continue;
            }
            b'n' => {
                found.push(Found::Whole(at as u64, 4));
                continue;
            }
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' => {
                let base = match kind {
                    b'i' => 0,
                    b'x' | b'X' => 16,
                    b'o' => 8,
                    _ => 10,
                };
                let (v, n, minus) = whole(rest, base);
                (n, Found::Whole(if minus { v.wrapping_neg() } else { v }, size.max(1)))
            }
            b'f' | b'e' | b'g' | b'E' | b'G' | b'F' => {
                let (v, n) = float(rest);
                (n, Found::Real(v, double))
            }
            b'c' => {
                let n = if width == usize::MAX { 1 } else { width };
                (if rest.len() >= n { n } else { 0 }, Found::Text(rest[..rest.len().min(n)].to_vec(), false))
            }
            b's' => {
                let n = rest.iter().take_while(|c| !space(**c)).count();
                (n, Found::Text(rest[..n].to_vec(), true))
            }
            b'[' => {
                let not = format.get(i) == Some(&b'^');
                i += not as usize;
                let start = i;
                // A bracket that comes first is one of the characters.
                i += 1;
                while i < format.len() && format[i] != b']' {
                    i += 1;
                }
                let set = &format[start.min(format.len())..i.min(format.len())];
                i += 1;
                let has = |c: u8| {
                    let mut k = 0;
                    while k < set.len() {
                        if k + 2 < set.len() && set[k + 1] == b'-' {
                            if (set[k]..=set[k + 2]).contains(&c) {
                                return true;
                            }
                            k += 3;
                        } else {
                            if set[k] == c {
                                return true;
                            }
                            k += 1;
                        }
                    }
                    false
                };
                let n = rest.iter().take_while(|c| has(**c) != not).count();
                (n, Found::Text(rest[..n].to_vec(), true))
            }
            _ => return (found, count),
        };
        if n == 0 {
            return (found, if rest.is_empty() && count == 0 { -1 } else { count });
        }
        at += n;
        if !skip {
            found.push(value);
            count += 1;
        }
    }
    (found, count)
}
