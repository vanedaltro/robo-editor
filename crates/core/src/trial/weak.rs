//! What a robot cannot do without: each wire, leg, sensor, battery and motor fails once, and
//! the tests tell what comes of it.

use super::report::{Mark, results};
use super::{Step, Test, Work};
use crate::board::Board;
use crate::circuit::{Circuit, End, Kind};
use crate::mishap::{Mishap, Spot};
use std::collections::HashMap;

/// A failure that lets a test fail.
#[derive(Clone, Debug, PartialEq)]
pub struct Weak {
    pub mishap: Mishap,
    /// What failed, for people: "Wire from battery2.+ to driver3.VM is cut".
    pub what: String,
    /// The test, the rule and the number that decided.
    pub broke: Vec<(String, String, String)>,
}

/// The worst first, and what no test noticed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub weak: Vec<Weak>,
    pub unnoticed: Vec<(Mishap, String)>,
}

/// Everything that can fail by itself, each in one way.
pub fn all(c: &Circuit, board: &Board) -> Vec<Mishap> {
    let mut out: Vec<Mishap> = c.wires.iter().map(|w| Mishap::Cut(Spot::Wire(w.id))).collect();
    let nets = c.nets(board);
    let mut legs: HashMap<usize, usize> = HashMap::new();
    for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
        for t in 0..p.terminal_count(board) {
            *legs.entry(nets.of(p.id, t)).or_default() += 1;
        }
    }
    for p in &c.parts {
        out.extend(Mishap::of(c, p.id, board).into_iter().filter_map(|m| match m {
            Mishap::Loose(Spot::Leg(e)) => {
                // Its wire is on the list already, and a leg that leads nowhere has nothing to lose.
                let wired = c.wires.iter().any(|w| w.a == e || w.b == e);
                (!wired && legs[&nets.of(e.part, e.terminal)] > 1).then_some(Mishap::Cut(Spot::Leg(e)))
            }
            m => Some(m),
        }));
    }
    out
}

/// What a failure is, in words.
pub fn words(m: &Mishap, c: &Circuit, board: &Board) -> String {
    let nets = c.nets(board);
    // A hole says little, so it is called after what it leads to: the board, if that is there.
    let end = |e: End, other: Option<End>| {
        let hole = c.part(e.part).is_some_and(|p| p.kind.columns().is_some());
        let net = nets.of(e.part, e.terminal);
        let leg = c.parts.iter().filter(|p| hole && p.kind.columns().is_none())
            .flat_map(|p| (0..p.terminal_count(board)).map(|terminal| (p.kind != Kind::Board, End { part: p.id, terminal })))
            .filter(|(_, l)| Some(*l) != other && nets.of(l.part, l.terminal) == net).min_by_key(|l| l.0);
        crate::agent::end_name(c, leg.map_or(e, |l| l.1), board)
    };
    let name = |id: u32| c.part(id).map_or_else(|| format!("part{id}"), crate::agent::label);
    match m {
        Mishap::Cut(Spot::Wire(id)) | Mishap::Loose(Spot::Wire(id)) => match c.wires.iter().find(|w| w.id == *id) {
            Some(w) => format!("wire{id} from {} to {} is cut", end(w.a, Some(w.b)), end(w.b, Some(w.a))),
            None => format!("wire{id} is cut"),
        },
        Mishap::Cut(Spot::Leg(e)) | Mishap::Loose(Spot::Leg(e)) => format!("{} has no contact", end(*e, None)),
        Mishap::Weak(id, share) => format!("{} is down to {:.0} %", name(*id), share * 100.),
        Mishap::Noisy(id, share) => format!("{} is off by up to {:.0} %", name(*id), share * 100.),
        Mishap::Stuck(id) => format!("{} is stuck", name(*id)),
    }
}

/// The test with a failure in it. The robot runs well for a tenth of the time first, and
/// the rest shows what comes of it.
pub fn broken(test: &Test, m: &Mishap, c: &Circuit, board: &Board) -> Test {
    let mut t = test.clone();
    t.steps.push(Step { at: at(test), breaks: Some(m.text(c, board)), ..Step::default() });
    t
}

fn at(test: &Test) -> f64 {
    (test.seconds * 10.).round() / 100.
}

pub fn found(work: &Work) -> Found {
    let (c, board) = (&work.bench.circuit, work.bench.board);
    let mut out = Found::default();
    let mut tried: Vec<_> = work.tried.iter().filter(|t| t.tried()).filter_map(|t| Some((t, t.mishap?))).collect();
    tried.sort_by(|a, b| b.0.shortfall.total_cmp(&a.0.shortfall));
    for (t, mishap) in tried {
        let what = words(&mishap, c, board);
        if t.passed() {
            out.unnoticed.push((mishap, what));
            continue;
        }
        let broke = results(work, t).into_iter().flat_map(|r| {
            let name = r.name;
            r.lines.into_iter().filter(|l| !l.passed).map(move |l| (name.clone(), l.rule, l.detail))
        }).collect();
        out.weak.push(Weak { mishap, what, broke });
    }
    out
}

/// One line that sums it up.
pub fn verdict(work: &Work, f: &Found) -> (Mark, String) {
    if !work.tried[0].passed() {
        return (Mark::Bad, "The tests fail before anything breaks. Weak spots can be found once they pass.".into());
    }
    let n = f.weak.len() + f.unnoticed.len();
    match f.weak.len() {
        _ if n == 0 => (Mark::Plain, "This circuit has nothing that could break.".into()),
        0 => (Mark::Good, format!("{n} things failed, one at a time, and every test still passed.")),
        w => (Mark::Bad, format!("{w} of {n} single failures make a test fail.")),
    }
}

/// The same as text.
pub fn tell(work: &Work) -> Vec<(Mark, String)> {
    let f = found(work);
    let mut out = Vec::new();
    if !work.tried[0].passed() {
        out.extend(super::report::tell(work, &work.tried[0]));
    }
    let several = work.suite.tests.len() > 1;
    for w in &f.weak {
        out.push((Mark::Bad, format!("If {}:", w.what)));
        for (test, rule, detail) in &w.broke {
            let test = if several { format!("{test}: ") } else { String::new() };
            out.push((Mark::Plain, format!("  NOT  {test}{rule}  {detail}").trim_end().to_string()));
        }
    }
    if !f.unnoticed.is_empty() {
        out.push((Mark::Plain, "No test noticed when:".into()));
        out.extend(f.unnoticed.iter().map(|u| (Mark::Plain, format!("  {}", u.1))));
    }
    out.push(verdict(work, &f));
    out
}
