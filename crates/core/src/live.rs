//! The state of a board's pins right now, whatever measures it: the simulator,
//! a second ESP32, or a helper inside the sketch of the board itself.

use crate::board::Board;
use crate::engine::Frame;
use crate::probe::{Capture, Samples};
use crate::source;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pin {
    pub high: bool,
    /// Its voltage is one that an input may read either way.
    pub between: bool,
    /// Known only where the voltage was measured or simulated.
    pub volts: Option<f64>,
    /// Duty 0 to 1, and hertz.
    pub pwm: Option<(f64, f64)>,
    /// Whether the board drives the pin. `None` if the source cannot tell.
    pub driven: Option<bool>,
    /// Changed since the last report, even if it is back where it was.
    pub moved: bool,
}

/// GPIO number to state. Pins that nobody measures are left out.
pub type Pins = BTreeMap<u8, Pin>;

/// Below and above these volts an ESP32 input surely reads low and high.
const SURE: (f64, f64) = (0.825, 2.475);

pub fn from_simulation(frame: &Frame, board: &Board) -> Pins {
    let (low, high) = board.sure();
    let between = |v: f64| v > low && v < high;
    frame.gpio.iter().map(|(gpio, v)| (*gpio, match frame.pins.get(gpio) {
        // Volts are averaged over the PWM period, so they do not tell the level.
        Some(a) => Pin { high: a.high, between: !a.high && a.pwm.is_none() && between(*v), volts: Some(*v), pwm: a.pwm, driven: Some(a.driven), moved: a.moved },
        None => Pin { high: *v >= high, between: between(*v), volts: Some(*v), ..Pin::default() },
    })).collect()
}

/// The last moment of a capture. Voltages are those at the pin.
pub fn from_probe(capture: &Capture) -> Pins {
    match &capture.samples {
        Samples::Digital(d) => d.channels.iter().filter_map(|c| {
            let high = c.edges.last()?.1;
            Some((c.pin, Pin { high, moved: c.edges.len() > 1, ..Pin::default() }))
        }).collect(),
        Samples::Analog(a) => a.channels.iter().filter_map(|c| {
            let v = *c.volts.last()?;
            Some((c.pin, Pin { high: v >= SURE.1, between: v > SURE.0 && v < SURE.1, volts: Some(v), ..Pin::default() }))
        }).collect(),
    }
}

const START: u8 = 0x1e;
const END: u8 = 0x1f;
/// Longer than any report: what follows a stray start byte is text after all.
const LONGEST: usize = 512;

/// Takes the helper's reports out of what the board prints, even when they
/// arrive in pieces or in the middle of a line.
#[derive(Default)]
pub struct Splitter {
    held: Option<Vec<u8>>,
    /// Something in `held` cannot be from a report.
    foreign: bool,
}

impl Splitter {
    /// Returns the sketch's own output. Reports go to `found`.
    pub fn feed(&mut self, bytes: &[u8], found: &mut Vec<Pins>) -> Vec<u8> {
        let mut text = Vec::with_capacity(bytes.len());
        for &b in bytes {
            let Some(held) = &mut self.held else {
                if b == START {
                    (self.held, self.foreign) = (Some(Vec::new()), false);
                } else {
                    text.push(b);
                }
                continue;
            };
            if b == END {
                // A damaged report is dropped: the next one is close.
                found.extend(std::str::from_utf8(held).ok().and_then(parse));
                self.held = None;
                continue;
            }
            if b != START {
                held.push(b);
                let head = held.len().min(3);
                self.foreign |= !(b.is_ascii_hexdigit() || b" p:/@".contains(&b));
                if held[..head] == b"p1 "[..head] && held.len() <= LONGEST && !(self.foreign && b.is_ascii_control()) {
                    continue;
                }
            }
            // The end got lost, for example because the board restarted. What it
            // printed then, such as the reason, tells the user more than any pin.
            if b != START || self.foreign {
                text.push(START);
                text.append(held);
            }
            (self.held, self.foreign) = ((b == START).then(Vec::new), false);
        }
        text
    }
}

/// `p1 levels driven moved [pin:duty/full@hz]...`, the first three in hex.
fn parse(report: &str) -> Option<Pins> {
    let mut words = report.strip_prefix("p1 ")?.split(' ');
    let mut mask = || u64::from_str_radix(words.next()?, 16).ok();
    let (level, driven, moved) = (mask()?, mask()?, mask()?);
    let bit = |m: u64, i: u8| m >> i & 1 == 1;
    let mut pins: Pins = (0..64)
        .map(|i| (i, Pin { high: bit(level, i), driven: Some(bit(driven, i)), moved: bit(moved, i), ..Pin::default() }))
        .collect();
    for w in words {
        let (pin, rest) = w.split_once(':')?;
        let (duty, rest) = rest.split_once('/')?;
        let (full, hz) = rest.split_once('@')?;
        let (duty, full, hz): (f64, f64, f64) = (duty.parse().ok()?, full.parse().ok()?, hz.parse().ok()?);
        let pin = pins.get_mut(&pin.parse().ok()?)?;
        pin.pwm = (full > 0.).then(|| ((duty / full).min(1.), hz));
    }
    Some(pins)
}

pub const HELPER: &str = "SolderPins.h";
pub const HELPER_TEXT: &str = include_str!("../live/SolderPins.h");

static BEGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bSerial\.begin\s*\([^;]*;").unwrap());
static INCLUDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*#[ \t]*include\b").unwrap());
static CONDITION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*#[ \t]*(if|endif)").unwrap());
static RAW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\b(?:u8|[uUL])?R"([^()\\\s]{0,16})\("#).unwrap());
static OURS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"#include "SolderPins\.h"|\bSolderPins\.begin\(\);"#).unwrap());
static ANY_INCLUDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"#[ \t]*include[ \t]*["<](?:[^">\n]*/)?SolderPins\.h[">]"#).unwrap());

const NO_SERIAL: &str = "Live pins are sent over Serial. Add Serial.begin(115200); to setup() first.";
const HALF: &str = "The sketch has #include \"SolderPins.h\" but not SolderPins.begin();. Delete that line, or add the call after Serial.begin.";
const NO_PLACE: &str = "Solder found no place for the helper that it could also clean up again. Write Serial.begin(115200); on a line of its own in setup(), outside any #define.";

/// The sketch with comments, strings and raw strings blanked. Everything keeps
/// its place. Web pages in raw strings hold quotes that would confuse [`source::mask`].
fn code(sketch: &str) -> String {
    let (mut text, mut from) = (sketch.to_string(), 0);
    while let Some(c) = RAW.captures_at(&text, from) {
        let open = c.get(0).unwrap();
        from = open.end();
        // Not in a comment, and not in another string.
        if source::mask(&text[..from]).as_bytes()[open.start()] == b' ' {
            continue;
        }
        let close = format!("){}\"", &c[1]);
        let end = text[from..].find(&close).map_or(text.len(), |i| from + i + close.len());
        let blank: String = text[open.start()..end].bytes().map(|b| if b == b'\n' { '\n' } else { ' ' }).collect();
        text.replace_range(open.start()..end, &blank);
        from = end;
    }
    source::mask(&text)
}

/// Whether the sketch still needs the helper's file.
pub fn includes_helper(sketch: &str) -> bool {
    let code = code(sketch);
    ANY_INCLUDE.find_iter(sketch).any(|m| code.as_bytes()[m.start()] == b'#')
}

/// The sketch with the helper's two lines added, to show the user before
/// anything is written. `None` if it is there already. Only gives out what
/// [`remove_helper`] turns back into the same sketch, byte for byte.
pub fn add_helper(sketch: &str) -> Result<Option<String>, &'static str> {
    let code = code(sketch);
    if code.contains("SolderPins.begin") {
        return Ok(None);
    }
    if includes_helper(sketch) {
        return Err(HALF);
    }
    // How many #if blocks a place is in.
    let depth = |at: usize| CONDITION.captures_iter(&code[..at]).map(|c| if &c[1] == "if" { 1 } else { -1 }).sum::<i32>();
    let mut calls: Vec<_> = BEGIN.find_iter(&code).collect();
    if calls.is_empty() {
        return Err(NO_SERIAL);
    }
    // One that always runs is better.
    calls.sort_by_key(|m| depth(m.start()) != 0);
    calls.iter().find_map(|call| {
        let with = insert(sketch, &code, call.range(), depth)?;
        let there = self::code(&with);
        (there.contains("SolderPins.begin();") && includes_helper(&with) && remove_helper(&with) == sketch).then_some(Some(with))
    }).ok_or(NO_PLACE)
}

/// The end of the line around `at`, before and after its line break. `None`
/// if there is no line break, or if it is part of a comment.
fn line_end(sketch: &str, at: usize) -> Option<(usize, usize)> {
    let next = at + sketch[at..].find('\n')?;
    let end = next - sketch[..next].ends_with('\r') as usize;
    let open = code(&format!("{}\nx", &sketch[..end]));
    open.ends_with('x').then_some((end, next + 1))
}

fn insert(sketch: &str, code: &str, call: std::ops::Range<usize>, depth: impl Fn(usize) -> i32) -> Option<String> {
    let line = sketch[..call.start].rfind('\n').map_or(0, |i| i + 1);
    let next_word = code[call.end..].trim_start();
    let taken = next_word.strip_prefix("else").is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
    // In a macro, or between an if and its else, another line changes the meaning.
    if code[line..].trim_start().starts_with('#') || sketch[..line].trim_end_matches(['\r', '\n']).ends_with('\\') || taken {
        return None;
    }
    let mut out = sketch.to_string();
    let own_line = line_end(sketch, call.end).filter(|(end, _)| code[call.end..*end].trim().is_empty());
    match own_line {
        Some((end, next)) => {
            let indent: String = sketch[line..].chars().take_while(|c| [' ', '\t'].contains(c)).collect();
            out.insert_str(next, &format!("{indent}SolderPins.begin();{}", &sketch[end..next]));
        }
        None => out.insert_str(call.end, " SolderPins.begin();"),
    }
    // After the last include that is always read, on a line of its own.
    let after = INCLUDE.find_iter(&code[..line]).filter(|m| depth(m.start()) == 0).last().map(|m| line_end(sketch, m.end()));
    let include = format!("#include \"{HELPER}\"");
    match after {
        Some(place) => {
            let (end, next) = place?;
            out.insert_str(next, &format!("{include}{}", &sketch[end..next]));
        }
        None => {
            let start = if sketch.starts_with(BOM) { BOM.len_utf8() } else { 0 };
            out.insert_str(start, &format!("{include}{}", if sketch.contains("\r\n") { "\r\n" } else { "\n" }));
        }
    }
    Some(out)
}

const BOM: char = '\u{feff}';

/// Takes the helper's two lines out. Calls that the sketch depends on, such as
/// the only statement of an `if`, stay, so look for `SolderPins` afterwards.
pub fn remove_helper(sketch: &str) -> String {
    let mut out = sketch.to_string();
    let mut from = out.len();
    // Backwards, so that the places before stay as they are.
    while let Some(m) = OURS.find_iter(&out[..from]).last().map(|m| m.range()) {
        from = m.start;
        let code = code(&out);
        if code.as_bytes()[m.start] == b' ' {
            continue;
        }
        let line = out[..m.start].rfind('\n').map_or(if out.starts_with(BOM) { BOM.len_utf8() } else { 0 }, |i| i + 1);
        let next = out[m.end..].find('\n').map_or(out.len(), |i| m.end + i + 1);
        let alone = out[line..m.start].trim().is_empty();
        if !out[m.start..].starts_with('#') {
            let before = code[..m.start].trim_end();
            let directive = before[before.rfind('\n').map_or(0, |i| i + 1)..].trim_start().starts_with('#');
            if !(before.is_empty() || before.ends_with([';', '{', '}', ':']) || alone && directive) {
                continue;
            }
        }
        let gone = if alone && out[m.end..next].trim().is_empty() {
            line..next
        } else if alone {
            // An earlier version put its line in the middle of another one,
            // whose rest goes back. Not into a comment, where it would be lost.
            let end = out[..line].trim_end_matches(['\r', '\n']).len();
            let end = if out[end..line].matches('\n').count() == 1 { end } else { line };
            let commented = out[..end].trim_end().len() != code[..end].trim_end().len();
            if end < line && !commented { end..m.end } else { m.clone() }
        } else {
            m.start - out[..m.start].ends_with(' ') as usize..m.end
        };
        from = gone.start;
        out.replace_range(gone, "");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &[u8] = b"\x1ep1 0000000010 0000000034 0000000020 4:512/1024@1000\x1f";

    #[test]
    fn reports_leave_the_sketchs_lines_whole_wherever_they_land() {
        let all = [b"speed:1", REPORT, b"20\nnext\n"].concat();
        for cut in 0..all.len() {
            let (mut s, mut found) = (Splitter::default(), Vec::new());
            let mut text = s.feed(&all[..cut], &mut found);
            text.extend(s.feed(&all[cut..], &mut found));
            assert_eq!(text, b"speed:120\nnext\n", "cut at {cut}");
            assert_eq!(found.len(), 1);
            let p = &found[0];
            assert_eq!(p[&4], Pin { high: true, driven: Some(true), pwm: Some((0.5, 1000.)), ..Pin::default() });
            assert!(p[&5].moved && !p[&5].high && p[&2].driven == Some(true) && p[&3].driven == Some(false));
        }
    }

    #[test]
    fn a_damaged_or_foreign_report_harms_nothing() {
        let (mut s, mut found) = (Splitter::default(), Vec::new());
        assert_eq!(s.feed(b"a\x1ep1 zz\x1fb", &mut found), b"ab");
        assert_eq!(s.feed(b"\x1ehello\n", &mut found), b"\x1ehello\n");
        assert_eq!(s.feed(b"\x1ep1 00", &mut found), b"");
        assert_eq!(s.feed(REPORT, &mut found), b"");
        assert_eq!(found.len(), 1);
        let endless = [b"\x1ep1 ".as_slice(), &[b'0'; 2000]].concat();
        assert_eq!(s.feed(&endless, &mut found), endless);
    }

    #[test]
    fn what_a_board_prints_after_a_reset_in_a_report_is_not_lost() {
        let last = b"\x1ep1 0000000";
        let reason = b"Brownout detector was triggered\r\nets Jun  8 2016 00:22:57\r\nrst:0xc (SW_CPU_RESET)\r\nhello\n";
        let all = [last, reason.as_slice(), REPORT].concat();
        for cut in 0..all.len() {
            let (mut s, mut found) = (Splitter::default(), Vec::new());
            let mut text = s.feed(&all[..cut], &mut found);
            text.extend(s.feed(&all[cut..], &mut found));
            assert_eq!((text, found.len()), ([last, reason.as_slice()].concat(), 1), "cut at {cut}");
        }
        // Without a line break, the next report brings it out.
        let (mut s, mut found) = (Splitter::default(), Vec::new());
        assert_eq!(s.feed(&[last, b"ready> ".as_slice(), REPORT, b"x"].concat(), &mut found), b"\x1ep1 0000000ready> x");
        assert_eq!(found.len(), 1);
    }

    /// Adds the helper, and checks that it is read and leaves no trace.
    fn round_trip(sketch: &str) -> String {
        let with = add_helper(sketch).unwrap_or_else(|e| panic!("{e}\n{sketch}")).unwrap();
        assert_eq!(remove_helper(&with), sketch, "from\n{with}");
        assert_eq!(add_helper(&with), Ok(None));
        with
    }

    #[test]
    fn lines_around_the_helper_keep_their_text_and_comments() {
        for nl in ["\n", "\r\n"] {
            let n = |s: &str| s.replace('\n', nl);
            let with = round_trip(&n("#include <Arduino.h>\n#include \"motor.h\" // mine\n\nvoid setup() {\n\tSerial.begin(115200); // console\n}\n"));
            assert!(with.contains(&n("#include \"motor.h\" // mine\n#include \"SolderPins.h\"\n")), "{with}");
            assert!(with.contains(&n("\tSerial.begin(115200); // console\n\tSolderPins.begin();\n")), "{with}");
        }
    }

    #[test]
    fn the_include_stays_out_of_conditions() {
        let with = round_trip("#include <Arduino.h>\n#ifdef USE_WIFI\n#include <WiFi.h>\n#endif\nvoid setup() {\n  Serial.begin(1);\n}\n");
        assert!(with.starts_with("#include <Arduino.h>\n#include \"SolderPins.h\"\n#ifdef"), "{with}");
        let with = round_trip("#if A\n# include <x.h>\n#else\n#include <y.h>\n#endif\nvoid setup() {\n#if A\n  Serial.begin(1);\n#endif\n  Serial.begin(2);\n}\n");
        assert!(with.starts_with("#include \"SolderPins.h\"\n#if A") && with.contains("begin(2);\n  SolderPins"), "{with}");
        round_trip("#ifdef DEBUG\nvoid setup() {\n  Serial.begin(1);\n}\n#endif\n");
    }

    #[test]
    fn unusual_sketches_come_back_byte_for_byte_or_are_refused() {
        let with = round_trip("void setup() { Serial.begin(115200); }\nvoid loop() {}");
        assert!(with.contains("{ Serial.begin(115200); SolderPins.begin(); }"), "{with}");
        for sketch in [
            "\u{feff}void setup() {\n  Serial.begin(1);\n}\n",
            "#include <a.h>\r\n#include <b.h>\nvoid setup() {\r\n  Serial.begin(1);\n}\r\n",
            "#include <a.h> /* two\nlines */\nvoid setup() { Serial.begin(1); }\n",
            "void setup() {\n  Serial.begin(1); /* two\n  lines */\n}\n",
            "void setup() {\n  Serial.begin(1);   \n\n\n}\n",
            "void setup() {\n  if (debug)\n    Serial.begin(1);\n  foo();\n}\n",
            "void setup() {\n  Serial.begin(\n    115200\n  ); // é\n}\n",
            "const char page[] = R\"web(<a href=\"x\">it's\n#include <no.h>\n  Serial.begin(9);\n\")web\";\nvoid setup() {\n  Serial.begin(1);\n}\n",
            "// SolderPins.begin();\n/*\n#include \"SolderPins.h\"\n*/\nvoid setup() { foo(); Serial.begin(1); bar(); }\n",
        ] {
            // Whatever happens, nothing half done comes out.
            match add_helper(sketch) {
                Ok(Some(with)) => assert_eq!(remove_helper(&with), sketch),
                other => assert!(other.is_err() && sketch.contains("two\nlines"), "{other:?}\n{sketch}"),
            }
        }
        for (sketch, why) in [
            ("#define START Serial.begin(1);\nvoid setup() { START }\n", NO_PLACE),
            ("#define START \\\n  Serial.begin(1);\nvoid setup() { START }\n", NO_PLACE),
            ("void setup() {\n  if (a) Serial.begin(1);\n  else foo();\n}\n", NO_PLACE),
            ("#include \"SolderPins.h\"\nvoid setup() {\n  Serial.begin(1);\n}\n", HALF),
            ("void setup() {\n  Serial1.begin(1); // Serial.begin(1);\n}\n", NO_SERIAL),
        ] {
            assert_eq!(add_helper(sketch), Err(why), "{sketch}");
        }
    }

    #[test]
    fn a_sketch_that_an_earlier_version_changed_is_repaired() {
        for (changed, sketch) in [
            ("#include <a.h>\n#include\n#include \"SolderPins.h\" \"motor.h\"\n", "#include <a.h>\n#include \"motor.h\"\n"),
            ("#include <a.h>\r\n#include \"SolderPins.h\" // core\r\n", "#include <a.h> // core\r\n"),
            ("  Serial.begin(1);\n  SolderPins.begin(); // console\n", "  Serial.begin(1); // console\n"),
        ] {
            assert_eq!(remove_helper(changed), sketch);
        }
    }

    #[test]
    fn removing_never_changes_what_the_rest_of_the_sketch_does() {
        for own in ["if (debug)\n  SolderPins.begin();\nfoo();\n", "if (debug) SolderPins.begin();\nfoo();\n", "if (a) b();\nelse\n  SolderPins.begin();\n",
            "SolderPins.begin(20);\n", "// SolderPins.begin();\n"] {
            assert_eq!(remove_helper(own), own);
        }
        // The rest of a line must not end up in the comment before it.
        assert_eq!(remove_helper("  a(); // x\n  SolderPins.begin(); b();\n"), "  a(); // x\n   b();\n");
        assert_eq!(remove_helper("#ifdef A\n  SolderPins.begin();\n#endif\n"), "#ifdef A\n#endif\n");
        assert!(includes_helper("#include <SolderPins.h>\n") && includes_helper("# include \"../SolderPins.h\"\n"));
        assert!(!includes_helper("// #include \"SolderPins.h\"\n"));
    }

    #[test]
    fn the_helper_goes_in_and_comes_out_without_a_trace() {
        for nl in ["\n", "\r\n"] {
            let sketch = "// Serial.begin(1);\n#include <Arduino.h>\n\nvoid setup() {\n  Serial.begin(115200);\n  pinMode(4, OUTPUT);\n}\n".replace('\n', nl);
            let with = add_helper(&sketch).unwrap().unwrap();
            assert!(with.contains(&format!("#include <Arduino.h>{nl}#include \"SolderPins.h\"{nl}")), "{with}");
            assert!(with.contains(&format!("  Serial.begin(115200);{nl}  SolderPins.begin();{nl}")), "{with}");
            assert_eq!(add_helper(&with), Ok(None));
            assert_eq!(remove_helper(&with), sketch);
        }
        assert!(add_helper("void setup() {}").is_err());
    }
}
