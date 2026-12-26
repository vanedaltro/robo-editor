//! Which files a C or C++ file includes, as far as that shows without a compiler.

/// Names that the simulator's compile command defines, or the real chip's would not.
/// Everything else may be either.
fn known(name: &str) -> Option<i64> {
    const OTHERS: &[&str] = &["ESP8266", "TEENSYDUINO", "CORE_TEENSY", "KINETISK", "KINETISL", "PARTICLE", "SPARK", "STM32", "RASPI", "RASPBERRY_PI", "ENERGIA",
        "PICO_SDK_VERSION_MAJOR", "PICO_BOARD", "USE_TINYUSB", "MBED_CONF_RTOS_PRESENT", "ARDUINO_ARDUINO_NANO33BLE", "NRF5", "NRF51", "NRF52", "NRF52_SERIES", "LGT8FX8P",
        "CONFIG_IDF_TARGET_ESP32S2", "CONFIG_IDF_TARGET_ESP32C6", "CONFIG_IDF_TARGET_ESP32H2", "CONFIG_IDF_TARGET_ESP32P4", "_MSC_VER", "__MBED__", "__ZEPHYR__"];
    match name {
        "ESP32" | "ARDUINO_ARCH_ESP32" | "ESP_PLATFORM" => Some(1),
        "ARDUINO" => Some(10819),
        "ESP_IDF_VERSION" => Some(5 << 16 | 1 << 8 | 4),
        "ESP_IDF_VERSION_MAJOR" => Some(5),
        "ESP_ARDUINO_VERSION" => Some(3 << 16 | 7),
        "ESP_ARDUINO_VERSION_MAJOR" => Some(3),
        "__cplusplus" => Some(201703),
        _ if OTHERS.contains(&name) => Some(0),
        _ if name.starts_with("ARDUINO_ARCH_") || name.starts_with("__AVR") || name.starts_with("__SAM") || name.starts_with("__IMXRT")
            || name.starts_with("__MK") || name.starts_with("__STM32") || name.starts_with("STM32") || name.starts_with("ARDUINO_SAM") => Some(0),
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
pub struct Include {
    pub name: String,
    pub quoted: bool,
    /// Not only under a condition that nobody here can judge.
    pub sure: bool,
}

/// The lines that begin with `#`, without comments and with what continues them.
fn directives(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let (mut comment, mut goes_on) = (false, false);
    for line in text.lines() {
        let mut clean = String::new();
        let mut rest = line;
        if !comment && !goes_on && !rest.contains("/*") && !rest.trim_start().starts_with('#') {
            continue;
        }
        loop {
            if comment {
                let Some(end) = rest.find("*/") else { break };
                (rest, comment) = (&rest[end + 2..], false);
            }
            let (block, slashes) = (rest.find("/*"), rest.find("//"));
            match (block, slashes) {
                (Some(b), s) if s.is_none_or(|s| b < s) => {
                    clean += &rest[..b];
                    clean.push(' ');
                    (rest, comment) = (&rest[b + 2..], true);
                }
                (_, Some(s)) => {
                    clean += &rest[..s];
                    break;
                }
                _ => {
                    clean += rest;
                    break;
                }
            }
        }
        let more = clean.trim_end().ends_with('\\');
        let part = clean.trim().trim_end_matches('\\').trim();
        if goes_on && let Some(last) = out.last_mut() {
            last.push(' ');
            last.push_str(part);
        } else if part.starts_with('#') {
            out.push(part.to_string());
        } else {
            goes_on = false;
            continue;
        }
        goes_on = more;
    }
    out
}

pub fn scan(text: &str) -> Vec<Include> {
    // For each open #if: whether its present branch counts, and whether an earlier one did.
    // None is for "maybe".
    let mut open: Vec<(Option<bool>, Option<bool>)> = Vec::new();
    let mut own: std::collections::HashMap<String, Option<i64>> = Default::default();
    // Names that were defined or not under a condition that nobody here can judge.
    let mut maybe: std::collections::HashSet<String> = Default::default();
    let mut out = Vec::new();
    for d in directives(text) {
        let d = d[1..].trim_start();
        let (word, rest) = d.split_at(d.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(d.len()));
        let rest = rest.trim();
        let live = open.iter().try_fold(true, |sure, o| match o.0 { Some(false) => None, Some(true) => Some(sure), None => Some(false) });
        let defined = |name: &str| if maybe.contains(name) { None } else if own.contains_key(name) { Some(true) } else { known(name).map(|v| v != 0) };
        let judge = |text: &str| Judge { rest: text, defined: &defined, own: &own }.whole().map(|v| v != 0);
        match word {
            "if" => open.push((judge(rest), Some(false))),
            "ifdef" => open.push((defined(rest), Some(false))),
            // What nobody knows is most often not defined, such as the guard of a header.
            "ifndef" => {
                let yes = defined(rest).map(|d| !d);
                open.push((yes.or(Some(true)), Some(false)));
                if yes.is_none() && let Some(o) = open.last_mut() {
                    o.1 = None;
                }
            }
            "elif" | "else" => if let Some((now, before)) = open.last_mut() {
                let maybe = before.is_none();
                *before = match (*now, *before) { (Some(true), _) if !maybe => Some(true), (_, Some(true)) => Some(true), (None, _) | (_, None) => None, _ => Some(false) };
                let this = if word == "else" { Some(true) } else { judge(rest) };
                *now = match (*before, this) { (Some(true), _) | (_, Some(false)) => Some(false), (None, _) | (_, None) => None, _ => Some(true) };
            },
            "endif" => drop(open.pop()),
            "define" if live.is_some() => {
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                let value = rest[name.len()..].trim().parse().ok();
                if live == Some(true) {
                    maybe.remove(&name);
                    own.insert(name, value);
                } else if !own.contains_key(&name) || value.is_none_or(|v| own[&name] != Some(v)) {
                    maybe.insert(name.clone());
                    own.insert(name, None);
                }
            }
            "undef" if live == Some(true) => {
                maybe.remove(rest);
                own.remove(rest);
            }
            "undef" if live.is_some() && own.contains_key(rest) => {
                maybe.insert(rest.to_string());
                own.insert(rest.to_string(), None);
            }
            "include" | "include_next" => {
                let Some(sure) = live else { continue };
                let close = match rest.as_bytes().first() { Some(b'"') => '"', Some(b'<') => '>', _ => continue };
                if let Some(end) = rest[1..].find(close) {
                    out.push(Include { name: rest[1..=end].trim().to_string(), quoted: close == '"', sure });
                }
            }
            _ => {}
        }
    }
    out
}

/// Works out the condition of an `#if`. None stands for a value that nobody knows.
struct Judge<'a> {
    rest: &'a str,
    defined: &'a dyn Fn(&str) -> Option<bool>,
    own: &'a std::collections::HashMap<String, Option<i64>>,
}

impl Judge<'_> {
    fn whole(mut self) -> Option<i64> {
        let v = self.level(0, 0);
        self.rest.trim().is_empty().then_some(v)?
    }

    fn eat(&mut self, what: &str) -> bool {
        self.rest = self.rest.trim_start();
        let Some(rest) = self.rest.strip_prefix(what) else { return false };
        self.rest = rest;
        true
    }

    fn level(&mut self, at: usize, depth: usize) -> Option<i64> {
        // Weakest first. Longer signs come before those that begin like them.
        const SIGNS: &[&[&str]] = &[&["||"], &["&&"], &["=="], &["!="], &["<=", ">=", "<", ">"], &["+", "-"], &["*", "/", "%"]];
        let Some(signs) = SIGNS.get(at).filter(|_| depth < 40) else { return self.unit(depth) };
        let mut left = self.level(at + 1, depth);
        while let Some(sign) = signs.iter().find(|s| self.eat(s)) {
            let right = self.level(at + 1, depth);
            left = match (*sign, left, right) {
                ("||", Some(a), _) | ("||", _, Some(a)) if a != 0 => Some(1),
                ("&&", Some(0), _) | ("&&", _, Some(0)) => Some(0),
                (_, Some(a), Some(b)) => match *sign {
                    "||" => Some(0),
                    "&&" => Some(1),
                    "==" => Some((a == b) as i64),
                    "!=" => Some((a != b) as i64),
                    "<=" => Some((a <= b) as i64),
                    ">=" => Some((a >= b) as i64),
                    "<" => Some((a < b) as i64),
                    ">" => Some((a > b) as i64),
                    "+" => a.checked_add(b),
                    "-" => a.checked_sub(b),
                    "*" => a.checked_mul(b),
                    "/" => a.checked_div(b),
                    _ => a.checked_rem(b),
                },
                _ => None,
            };
        }
        left
    }

    fn unit(&mut self, depth: usize) -> Option<i64> {
        if depth > 40 {
            return None;
        }
        if self.eat("!") {
            return self.unit(depth + 1).map(|v| (v == 0) as i64);
        }
        if self.eat("-") {
            return self.unit(depth + 1).and_then(i64::checked_neg);
        }
        if self.eat("(") {
            let v = self.level(0, depth + 1);
            self.eat(")");
            return v;
        }
        let end = self.rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            let digits = word.trim_end_matches(['u', 'U', 'l', 'L']);
            return match digits.strip_prefix("0x").or(digits.strip_prefix("0X")) { Some(h) => i64::from_str_radix(h, 16).ok(), None => digits.parse().ok() };
        }
        if word == "defined" {
            let bracket = self.eat("(");
            self.rest = self.rest.trim_start();
            let end = self.rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(self.rest.len());
            let (name, rest) = self.rest.split_at(end);
            self.rest = rest;
            if bracket {
                self.eat(")");
            }
            return (self.defined)(name).map(|d| d as i64);
        }
        if self.rest.trim_start().starts_with('(') {
            // Like ESP_IDF_VERSION_VAL(5, 1, 0) or __has_include(<x.h>).
            self.rest = self.rest.trim_start();
            let mut open = 0;
            let end = self.rest.find(|c| { open += (c == '(') as i32 - (c == ')') as i32; open == 0 })?;
            let inside = &self.rest[1..end];
            self.rest = &self.rest[end + 1..];
            let parts: Option<Vec<i64>> = inside.split(',').map(|p| p.trim().parse().ok()).collect();
            return match (word, parts.as_deref()) {
                ("ESP_IDF_VERSION_VAL" | "ESP_ARDUINO_VERSION_VAL", Some([a, b, c])) => Some(a << 16 | b << 8 | c),
                _ => None,
            };
        }
        if let Some(v) = self.own.get(word) {
            return *v;
        }
        if word.is_empty() { None } else { known(word) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<(String, bool)> {
        scan(text).into_iter().map(|i| (i.name, i.sure)).collect()
    }

    #[test]
    fn conditions_choose_the_includes() {
        let text = "#ifndef A_H\n#define A_H\n#include <always.h>\n// #include <no.h>\n/* #include <no.h>\n#include <no.h> */\n\
            #if defined(ESP32) && ARDUINO >= 100\n#include \"esp.h\"\n#elif defined(__AVR__)\n#include <avr.h>\n#else\n#include <no.h>\n#endif\n\
            #if defined(__AVR__) || \\\n    defined(ESP8266)\n#include <no.h>\n#endif\n\
            #ifdef USE_IT\n#include <maybe.h>\n#else\n#include <maybe2.h>\n#endif\n\
            #if ESP_IDF_VERSION >= ESP_IDF_VERSION_VAL(5, 0, 0)\n#  include <new.h> // yes\n#else\n#include <no.h>\n#endif\n\
            #define MINE 2\n#if MINE == 2\n#include <mine.h>\n#endif\n#if __has_include(<x.h>)\n#include <x.h>\n#endif\n#endif\n#include <last.h>\n";
        let want = [("always.h", true), ("esp.h", true), ("maybe.h", false), ("maybe2.h", false), ("new.h", true), ("mine.h", true), ("x.h", false), ("last.h", true)];
        assert_eq!(names(text), want.map(|(n, s)| (n.to_string(), s)));
    }

    #[test]
    fn a_name_defined_under_a_doubtful_condition_is_doubtful() {
        assert_eq!(names("#if defined(K210)\n#define KENDRYTE 1\n#endif\n#ifdef KENDRYTE\n#include \"sysctl.h\"\n#endif"), [("sysctl.h".into(), false)]);
        assert_eq!(names("#ifdef ESP32\n#define OURS\n#endif\n#ifdef OURS\n#include <a.h>\n#endif"), [("a.h".into(), true)]);
    }

    #[test]
    fn odd_text_does_no_harm() {
        for t in ["#", "#if", "#if ((((", "#endif\n#else\n#include", "#include \"x", "#if 1/0\n#include <a.h>\n#endif", "/*", "#define", "#if !!!!-\\", &"#if (".repeat(500), &("#if ".to_string() + &"(".repeat(5000))] {
            scan(t);
        }
        assert_eq!(names("#if 1 / 0\n#include <a.h>\n#endif"), [("a.h".into(), false)]);
    }
}
