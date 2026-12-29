//! Turns what a simulator says into problems with a place and a way out.

use super::{Problem, deck::Line, runs::Run};
use crate::pins::Severity;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

/// What a message means, by a piece of it. The first that fits counts.
const KNOWN: &[(&str, &str)] = &[
    ("could not find a valid modelname", "{name} has no model that fits. Choose one in its settings, or add a .model of the right type (such as NPN for a transistor)"),
    ("can't find model", "{name} uses a model that is not there. Choose another, or add its .model or the file that has it"),
    ("unknown subckt", "{name} uses a subcircuit that is not there. Add its .subckt, or include the file that has it"),
    ("undefined parameter", "`{word}` is used but never set. Add a line such as .param {word}=1"),
    ("no such function", "The expression uses a function that ngspice does not know. Check its spelling"),
    ("shorted vsrc", "Both ends of {name} are on the same net, so it is short-circuited. Move one end"),
    ("too few parameters", "The subcircuit gets fewer nets than it has. Compare its pins"),
    ("too many parameters", "The subcircuit gets more nets than it has. Compare its pins"),
    ("is not in the circuit", "The analysis names a source that is not in the circuit. Choose another in the analysis"),
    ("tstop is invalid", "The end time must be greater than zero"),
    ("tstep is invalid", "The time step must be greater than zero"),
    ("no such vector", "The analysis names a net that is not in the circuit"),
    ("unrecognized parameter", "The model has a setting that ngspice does not know, and it goes on without it"),
    ("unknown parameter", "{name} has a value that ngspice cannot read. Write a number such as 4.7k, or an expression in braces"),
    ("too small, set to", "{name} has almost no resistance, so ngspice uses a tiny one. A wire does the same"),
    ("couldn't be loaded", "ngspice cannot load the compiled Verilog-A model. Its version and the one of openvaf may not fit together"),
    ("error: memory required", "The result would not fit in the memory of this computer. Make the time step larger or the end time shorter"),
    ("no such device", "The analysis names a part that is not in the circuit"),
];

const CONVERGENCE: &str = "The voltages do not settle to a solution. Usual reasons: two voltage sources in parallel or a loop of sources and coils without \
resistance, a part without a real model, or feedback that switches at once. Put a small resistor in series with sources and coils, give switches a slower edge, or try .options gmin=1e-10 reltol=0.01";
const SMALL_STEP: &str = "The time steps became too small to go on. Something changes in no time at all. Give pulses a rise and fall time, put a small capacitor (10p) on nets that jump, \
and a small resistor in series with coils and capacitors";
const FLOATING: &str = "Nothing holds the voltage of {name}: no path for direct current leads from it to ground. Add a large resistor to ground, such as 10meg, or connect it";

const OWN_PART: &str = "ngspice could not load a library that comes with it, so POLY sources, digital gates and some other parts do not work. Installing ngspice again may help";

/// Whether it is about a library of ngspice's own, which it goes on without.
fn own_part(low: &str) -> bool {
    low.contains(".cm couldn't be loaded")
}

/// Reads the log of a run over `lines`, which stood in the file from its second line on.
/// `worked` says whether the analysis gave a result.
pub fn problems(log: &[String], lines: &[Line], worked: bool) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    // Where the messages after it belong.
    let mut place: Option<&Line> = None;
    let mut settles = true;
    let mut add = |severity, message: String, detail: &str, at: Option<&Line>, name: Option<String>| {
        if !out.iter().any(|p| p.message == message) {
            out.push(Problem { severity, message, detail: Some(detail.trim().into()), line: at.and_then(|l| l.line), name, needs: None });
        }
    };
    for (i, l) in log.iter().enumerate() {
        let low = l.to_lowercase();
        if let Some(n) = number_after(&low, "internal line no. ").or_else(|| number_after(&low, "error on line ")).or_else(|| number_after(&low, "issue on line ")).or_else(|| number_after(&low, " at line ")) {
            place = n.checked_sub(2).and_then(|n| lines.get(n));
        }
        // It repeats the element, which is a better sign than the number.
        let repeated = |text: &str| {
            let name = text.split_whitespace().next()?;
            lines.iter().find(|l| l.text.split_whitespace().next().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        };
        if low.contains("or its substitute") || low.contains("from line") {
            place = log.get(i + 1).and_then(|t| repeated(t)).or(place);
        }
        // Some versions of ngspice count the lines in another way.
        if let Some((_, word)) = low.split_once("undefined parameter [") {
            let word = word.split(']').next().unwrap_or_default();
            let uses = |l: &&Line| l.text.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == word);
            place = place.filter(uses).or_else(|| lines.iter().find(uses)).or(place);
        }
        if let Some((_, text)) = low.split_once("unknown subckt:") {
            place = repeated(text).or(place);
        }
        if let Some((_, node)) = low.split_once("singular matrix:").and_then(|(_, r)| r.split_once("check node ")) {
            let node = node.trim();
            // A coil or source shows up with its own name.
            let (message, name) = match node.strip_suffix("#branch").map(|p| own_name(lines, p)) {
                Some(part) => (format!("The current through {part} is not fixed: it is in a loop of sources and coils without resistance. Put a small resistor, such as 1m, in series"), part),
                None => (FLOATING.replace("{name}", &format!("net {node}")), node),
            };
            let line = lines.iter().find(|l| l.text.split_whitespace().next().is_some_and(|n| n.eq_ignore_ascii_case(name)));
            add(if worked { Severity::Warning } else { Severity::Error }, message, l, line, Some(name.into()));
            continue;
        }
        if low.contains("timestep too small") {
            let time = low.contains("tran") && !low.contains("op:");
            add(Severity::Error, if time { SMALL_STEP } else { CONVERGENCE }.into(), l, None, None);
            settles = false;
            continue;
        }
        if low.contains("dc solution failed") || low.contains("no convergence") || low.contains("iteration limit") {
            if settles && !worked {
                add(Severity::Error, CONVERGENCE.into(), l, None, None);
            }
            settles = false;
            continue;
        }
        if own_part(&low) {
            // Most circuits need none of these.
            if !worked {
                add(Severity::Warning, OWN_PART.into(), l, None, None);
            }
            continue;
        }
        // Solder asks for a few values that some models do not have.
        if low.contains("unrecognized variable") {
            continue;
        }
        if let Some((_, says)) = KNOWN.iter().find(|(piece, _)| low.contains(piece)) {
            // Names stand in quotes or at the start of the line the message is about.
            let at = low.split(['"', ' ', ':']).filter(|w| w.len() > 1).find_map(|w| lines.iter().find(|l| l.text.split_whitespace().next().is_some_and(|n| n.eq_ignore_ascii_case(w)))).or(place);
            let name = at.and_then(|l| l.text.split_whitespace().next()).filter(|n| !n.starts_with('.'));
            // For these it only means a value that is no number, which another message says.
            if low.contains("can't find model") && name.is_some_and(|n| n.starts_with(['R', 'C', 'L', 'r', 'c', 'l'])) {
                continue;
            }
            let word = l.split_once('[').and_then(|(_, r)| r.split_once(']')).map_or("?", |(w, _)| w);
            let message = says.replace("{name}", name.unwrap_or("A part")).replace("{word}", word);
            let harmless = low.contains("ignored") || low.contains("set to");
            add(if harmless { Severity::Warning } else { Severity::Error }, message, l, at, name.map(String::from));
        }
    }
    if !worked && !out.iter().any(|p| p.severity == Severity::Error) {
        let said = log.iter().find(|l| {
            let l = l.to_lowercase();
            !own_part(&l) && (l.contains("error") || l.contains("fatal"))
        });
        let text = said.map(|l| l.trim().trim_end_matches('!').to_string());
        out.push(Problem {
            detail: text.clone(),
            line: place.and_then(|l| l.line),
            ..Problem::error(match text {
                Some(t) => format!("ngspice stopped: {t}"),
                None => "ngspice stopped without a result. Its log may say more".into(),
            })
        });
    }
    // Its two outputs arrive in any order. A loop or a loose net is the reason why nothing settles.
    if out.iter().any(|p| p.severity == Severity::Error && p.detail.as_ref().is_some_and(|d| d.to_lowercase().contains("singular matrix"))) {
        out.retain(|p| p.message != CONVERGENCE);
    }
    // Only perhaps the reason, so after everything that is certain.
    out.sort_by_key(|p| p.message == OWN_PART);
    // ngspice says both about a model that is missing, and the first is the better one.
    let missing: Vec<Option<usize>> = out.iter().filter(|p| p.message.contains("uses a model that is not there")).map(|p| p.line).collect();
    out.retain(|p| !(p.message.contains("has no model that fits") && missing.contains(&p.line)));
    out
}

/// The name as the circuit spells it. ngspice makes all letters small.
fn own_name<'a>(lines: &'a [Line], name: &'a str) -> &'a str {
    lines.iter().filter_map(|l| l.text.split_whitespace().next()).find(|n| n.eq_ignore_ascii_case(name)).unwrap_or(name)
}

fn number_after(text: &str, words: &str) -> Option<usize> {
    let rest = text.split_once(words)?.1;
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

// ---- Ohmic, which knows the places by itself and says in words what is wrong ----

/// `line` is the one of the circuit, and `file` a model's file with the line in it.
pub(super) fn ohmic(d: &ohmic_base::Diagnostic, line: Option<&Line>, file: Option<(&Path, usize)>, run: &Run) -> Problem {
    let severity = if d.severity == ohmic_base::Severity::Error { Severity::Error } else { Severity::Warning };
    let name = line.and_then(|l| l.text.split_whitespace().next()).filter(|n| !n.starts_with('.')).map(String::from);
    let part = name.as_deref().unwrap_or("A part");
    // The first word in quotes is what it does not know.
    let word = d.message.split('`').nth(1).unwrap_or("?");
    let known = match d.code {
        _ if d.message.ends_with("has no value here") && parameter(word) => Some(format!("`{word}` is used but never set. Add a line such as .param {word}=1")),
        "E0202" | "E0605" => Some(format!("{part} has a value that the simulator cannot read: {}. Write a number such as 4.7k, or an expression in braces", d.message)),
        "E0606" if d.message.contains("is not a number") => Some(format!("{part} has a value that the simulator cannot read: {}. Write a number such as 4.7k, or an expression in braces", d.message)),
        "E0606" => Some(format!("{part} uses a model that is not there. Choose another, or add its .model or the file that has it")),
        "E0607" => Some(format!("{part} has no model that fits. Choose one in its settings, or add a .model of the right type (such as NPN for a transistor)")),
        "E0608" => Some(format!("{part} uses a subcircuit that is not there. Add its .subckt, or include the file that has it")),
        "E0609" => Some(format!("{part} does not have the pins of its subcircuit or model. Compare them: {}", d.message)),
        "E0610" | "E0703" if line.is_none() => Some(format!("The analysis names something that is not in the circuit, or is not complete: {}. Choose another in the analysis", d.message)),
        _ => None,
    };
    let own = match &d.help {
        Some(h) => format!("{}. {}", capital(&d.message), capital(h)),
        None => capital(&d.message),
    };
    let message = match (known, file) {
        (_, Some((f, n))) => format!("{}, line {n}: {}", f.file_name().unwrap_or_default().to_string_lossy(), own),
        (Some(k), None) => k,
        (None, None) => own,
    };
    let at = line.and_then(|l| l.line).or_else(|| if file.is_some() { run.deck.veriloga.first().and_then(|v| v.1) } else { run.line.filter(|_| line.is_none()) });
    Problem { severity, detail: Some(d.to_string()).filter(|d| !d.ends_with(&message)), message, line: at, name, needs: None }
}

/// A name, and not a number with a mistake.
fn parameter(word: &str) -> bool {
    word.starts_with(|c: char| c.is_alphabetic() || c == '_') && word.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn capital(text: &str) -> String {
    let mut c = text.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// `/long/way/counter.v:3:9: text` as `counter.v, line 3: text`.
fn short(message: &str) -> String {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:(?:[A-Za-z]:)?[/\\](?:[^:\n]*[/\\])?)?([^/\\:\s]+\.\w+):(\d+):\d+: ").unwrap());
    PLACE.replace_all(message, "$1, line $2: ").into_owned()
}

pub(super) fn ohmic_warning(w: &ohmic_base::SimWarning, lines: &[Line], line: Option<usize>) -> Problem {
    use ohmic_base::SimWarning as W;
    let (message, name) = match w {
        W::Floating { nodes, .. } if nodes.len() == 1 => (FLOATING.replace("{name}", &format!("net {}", nodes[0])), Some(nodes[0].clone())),
        W::Model { instance, .. } => (short(&capital(&w.to_string())), Some(instance.clone())),
        _ => (short(&capital(&w.to_string())), None),
    };
    let at = name.as_deref().and_then(|n| super::ohmic::line_of(lines, n)).and_then(|l| l.line);
    Problem { detail: Some(w.to_string()), name, ..Problem::warning(message).at(at.or(line)) }
}

pub(super) fn ohmic_error(e: &ohmic_base::SimError, lines: &[Line], line: Option<usize>) -> Problem {
    use ohmic_base::SimError as E;
    let (message, name) = match e {
        E::Singular { unknown } | E::NonFinite { unknown } => match super::ohmic::line_of(lines, unknown) {
            Some(l) => {
                let part = own_name(lines, l.text.split_whitespace().next().unwrap_or(unknown));
                let nets: Vec<&str> = l.text.split_whitespace().skip(1).take(2).collect();
                if nets.len() == 2 && nets[0].eq_ignore_ascii_case(nets[1]) {
                    (format!("Both ends of {part} are on the same net, so it is short-circuited. Move one end"), Some(part.to_string()))
                } else {
                    (format!("The current through {part} is not fixed: it is in a loop of sources and coils without resistance. Put a small resistor, such as 1m, in series"), Some(part.to_string()))
                }
            }
            None => (FLOATING.replace("{name}", &format!("net {unknown}")), Some(unknown.clone())),
        },
        E::NoConvergence { .. } => (CONVERGENCE.into(), None),
        E::TimestepTooSmall { .. } => (SMALL_STEP.into(), None),
        E::Device { instance, message } => (format!("{}: {}", own_name(lines, instance), short(message)), Some(own_name(lines, instance).to_string())),
        _ => (capital(&e.to_string()), None),
    };
    let at = name.as_deref().and_then(|n| super::ohmic::line_of(lines, n)).and_then(|l| l.line);
    Problem { detail: Some(e.to_string()), name, ..Problem::error(message).at(at.or(line)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_short() {
        assert_eq!(short("/a b/c/m.v:2:9: no rest"), "m.v, line 2: no rest");
        assert_eq!(short(r"See C:\x\y z\m.sv:12:1: no rest"), "See m.sv, line 12: no rest");
        assert_eq!(short("m.va:3:1: x"), "m.va, line 3: x");
        assert_eq!(short("nothing at 1:2: here"), "nothing at 1:2: here");
    }

    fn told(log: &str, worked: bool) -> Vec<Problem> {
        let lines: Vec<Line> = ["V1 a 0 1", "R1 a 0 {foo}", "D1 a 0 NOPE", ".model M D(FOO=1)"].iter().enumerate().map(|(i, t)| Line { text: t.to_string(), line: Some(i * 10), file: None }).collect();
        problems(&log.lines().map(String::from).collect::<Vec<_>>(), &lines, worked)
    }

    #[test]
    fn finds_the_part_and_says_what_to_do() {
        let p = told("Error on line 4 or its substitute:\n  d1 a 0 nope\ncould not find a valid modelname\nError: circuit not parsed.", false);
        assert_eq!((p.len(), p[0].line, p[0].name.as_deref()), (1, Some(20), Some("D1")));
        assert!(p[0].message.contains("D1 has no model"));
        let p = told("warning, can't find model 'nope' from line\n  d1 a 0 nope\nError on line 4 or its substitute:\n  d1 a 0 nope\ncould not find a valid modelname", false);
        assert!(p.len() == 1 && p[0].message.contains("not there"), "{p:?}");
        let p = told("Error in netlist line no. 4, new internal line no. 3:\nUndefined parameter [foo]\n", false);
        assert!(p[0].message.contains(".param foo=1") && p[0].line == Some(10), "{p:?}");
        let p = told("Error in netlist line no. 5, new internal line no. 4:\nUndefined parameter [foo]\n", false);
        assert_eq!(p[0].line, Some(10), "{p:?}");
        let p = told("Error: memory required (447.03 GB), made of", false);
        assert!(p.len() == 1 && p[0].message.contains("time step larger"), "{p:?}");
        let p = told("Warning: Model issue on line 5 :\n  .model m d(foo=1) ...\nunrecognized parameter (foo) - ignored", true);
        assert_eq!((p[0].severity, p[0].line), (Severity::Warning, Some(30)));
        let p = told("Warning: singular matrix:  check node a\nWarning: singular matrix:  check node a", true);
        assert!(p.len() == 1 && p[0].message.contains("net a"));
        assert!(told("doAnalyses: TRAN:  Timestep too small; time = 1e-6", false)[0].message.contains("rise and fall"));
        assert!(told("doAnalyses: OP:  Timestep too small; cause unrecorded.\nDC solution failed -", false)[0].message.contains("parallel"));
        for log in ["DC solution failed -\nWarning: singular matrix:  check node v1#branch", "Warning: singular matrix:  check node v1#branch\nDC solution failed -"] {
            let p = told(log, false);
            assert!(p.iter().all(|p| p.message.contains("loop of sources") && p.name.as_deref() == Some("V1")), "{p:?}");
        }
        assert!(told("Fatal error: something new", false)[0].message.contains("something new"));
        assert_eq!(told("all is well", true), []);
        let own = "Error: Library /ucrt64/lib/ngspice/spice2poly.cm couldn't be loaded!";
        assert_eq!(told(own, true), []);
        let p = told(&format!("{own}\nFatal error: something new"), false);
        assert!(p[0].message.contains("something new") && p[1].severity == Severity::Warning && p[1].message.contains("POLY"), "{p:?}");
        assert_eq!(told("", false).len(), 1);
    }
}
