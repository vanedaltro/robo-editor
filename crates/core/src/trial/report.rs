//! What tests and a search found, in lines for people and models.

use super::judge::{Outcome, Verdict};
use super::rule::number;
use super::search::{Try, Work};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Good,
    Bad,
    Plain,
}

/// One rule of a test over all its starts.
pub struct Line {
    pub passed: bool,
    pub rule: String,
    pub detail: String,
}

/// One test over all its starts.
pub struct Result {
    pub name: String,
    pub passed: bool,
    /// How many starts passed, and how many there were.
    pub starts: (usize, usize),
    pub lines: Vec<Line>,
}

/// The tests of one setting. Tests that were not run are left out.
pub fn results(work: &Work, t: &Try) -> Vec<Result> {
    work.suite.tests.iter().enumerate().filter_map(|(i, test)| {
        let runs: Vec<&Outcome> = t.outcomes.iter().filter(|o| o.0.test == i).map(|o| &o.1).collect();
        let first = *runs.first()?;
        let passed = runs.iter().filter(|r| r.passed()).count();
        let mut lines: Vec<Line> = Vec::new();
        for f in runs.iter().flat_map(|r| &r.faults) {
            if !lines.iter().any(|l| crate::engine::gist(&l.rule) == crate::engine::gist(f)) {
                lines.push(Line { passed: false, rule: f.clone(), detail: String::new() });
            }
        }
        for (n, v) in first.verdicts.iter().enumerate() {
            let bad: Vec<&Verdict> = runs.iter().filter_map(|r| r.verdicts.get(n)).filter(|v| !v.passed).collect();
            let mut detail = bad.first().unwrap_or(&v).detail.clone();
            if !bad.is_empty() && runs.len() > 1 {
                detail += &format!(", in {} of {} starts", bad.len(), runs.len());
            }
            lines.push(Line { passed: bad.is_empty(), rule: v.rule.clone(), detail });
        }
        Some(Result { name: test.name.clone(), passed: passed == runs.len(), starts: (passed, runs.len()), lines })
    }).collect()
}

/// The same as text.
pub fn tell(work: &Work, t: &Try) -> Vec<(Mark, String)> {
    let mut out = Vec::new();
    let all = results(work, t);
    for r in &all {
        let starts = if r.starts.1 > 1 { format!("  ({} of {} starts)", r.starts.0, r.starts.1) } else { String::new() };
        out.push((if r.passed { Mark::Good } else { Mark::Bad }, format!("{}  {}{starts}", if r.passed { "PASSED" } else { "FAILED" }, r.name)));
        let wide = r.lines.iter().filter(|l| !l.detail.is_empty()).map(|l| l.rule.chars().count()).max().unwrap_or(0).min(48);
        for l in &r.lines {
            let line = format!("  {}  {:<wide$}  {}", if l.passed { "ok " } else { "NOT" }, l.rule, l.detail);
            out.push((if l.passed { Mark::Plain } else { Mark::Bad }, line.trim_end().to_string()));
        }
        // What a program says before it fails often tells why.
        let runs = t.outcomes.iter().find(|o| !o.1.passed() && work.suite.tests[o.0.test].name == r.name);
        if let Some((_, o)) = runs.filter(|r| r.1.faults.iter().any(|f| f.starts_with("The program ended"))) {
            out.extend(o.printed.iter().map(|l| (Mark::Plain, format!("       printed: {l}"))));
        }
    }
    let good = all.iter().filter(|r| r.passed).count();
    out.push((if good == all.len() { Mark::Good } else { Mark::Bad }, match all.len() {
        1 if good == 1 => "The test passed.".into(),
        1 => "The test failed.".into(),
        n if good == n => format!("All {n} tests passed."),
        n => format!("{} of {n} tests failed.", n - good),
    }));
    out
}

pub fn goal(t: &Try) -> String {
    t.goal.map_or("not measured".into(), number)
}

/// What a search found.
pub fn found(work: &Work) -> Vec<(Mark, String)> {
    let Some((now, best)) = work.tried.first().zip(work.best().map(|b| &work.tried[b])).filter(|t| t.0.tried()) else {
        return vec![(Mark::Plain, "Stopped before anything was tried.".into())];
    };
    let mut out = vec![(Mark::Plain, format!("Tried {} settings. Goal: {}.", work.tried.len(), work.goal().unwrap_or("")))];
    if !best.passed() {
        out.push((Mark::Bad, "No setting passes all tests. Closest was:".into()));
    } else if !work.improved() {
        out.push((Mark::Good, format!("Nothing was better than the values in the code, with {}.", goal(now))));
        return out;
    } else {
        let before = if now.passed() { goal(now) } else { format!("{}, with a test failing", goal(now)) };
        out.push((Mark::Good, format!("The best passes all tests: {} instead of {before}.", goal(best))));
    }
    for (i, p) in work.params.iter().enumerate() {
        let (a, b) = (p.format(now.values[i]), p.format(best.values[i]));
        out.push((Mark::Plain, if a == b { format!("  {} stays {a}", p.name) } else { format!("  {} {a} -> {b}", p.name) }));
    }
    if !best.passed() {
        out.extend(tell(work, best).into_iter().filter(|l| l.0 == Mark::Bad && l.1.starts_with("  ")));
    }
    out
}
