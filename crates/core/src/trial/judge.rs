//! Watches a run and then says which rules it kept.

use super::rule::{Cond, Goal, Rule, Sum, When, Window, number};
use crate::agent::find_part;
use crate::circuit::Circuit;
use crate::engine::{Frame, gist};
use crate::sim::Event;
use crate::telemetry;
use crate::world::Scene;
use crate::world::shapes::Tape;
use crate::world::story;
use std::collections::HashMap;

/// Where the number behind a name comes from.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Time,
    Robot(Way),
    /// Volts at a pin.
    Pin(u8),
    Part(u32, Field),
    /// The program prints it.
    Printed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way { X, Y, Heading, Speed, Driven, Turned, Line, Touches, Slips }

const WAYS: [(&str, Way); 9] = [("x", Way::X), ("y", Way::Y), ("heading", Way::Heading), ("speed", Way::Speed), ("driven", Way::Driven),
    ("turned", Way::Turned), ("line", Way::Line), ("touches", Way::Touches), ("slips", Way::Slips)];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Field { Rpm, Amps, Volts, Level, Angle, Turns, Hours, Charge }

const FIELDS: [(&str, Field); 8] = [("rpm", Field::Rpm), ("amps", Field::Amps), ("volts", Field::Volts), ("level", Field::Level), ("angle", Field::Angle), ("turns", Field::Turns),
    ("hours", Field::Hours), ("charge", Field::Charge)];

fn source(name: &str, circuit: &Circuit, scene: Option<&Scene>) -> Result<Source, String> {
    if name == "time" {
        return Ok(Source::Time);
    }
    if let Some(way) = name.strip_prefix("robot.") {
        let Some(scene) = scene else { return Err(format!("{name} needs a world, and this project has none. Open the World and add one.")) };
        let found = WAYS.iter().find(|w| w.0 == way).ok_or_else(|| format!("robot has no {way}, only {}.", WAYS.map(|w| w.0).join(", ")))?.1;
        if found == Way::Line && (story::lines(scene).is_empty() || !story::follows(scene, circuit)) {
            return Err("robot.line needs a dark line on the floor and a line sensor on the robot.".into());
        }
        return Ok(Source::Robot(found));
    }
    if let Some(gpio) = name.strip_prefix("gpio").and_then(|n| n.parse().ok()) {
        return Ok(Source::Pin(gpio));
    }
    if let Some((part, field)) = name.split_once('.')
        && let Ok(p) = find_part(circuit, part)
    {
        let f = FIELDS.iter().find(|f| f.0 == field).ok_or_else(|| format!("{part} has no {field}, only {}.", FIELDS.map(|f| f.0).join(", ")))?;
        if matches!(f.1, Field::Hours | Field::Charge) && p.kind != crate::circuit::Kind::Battery {
            return Err(format!("{part} is no battery, so it has no {field}."));
        }
        return Ok(Source::Part(p.id, f.1));
    }
    Ok(Source::Printed(name.into()))
}

/// A rule after a run.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub rule: String,
    pub passed: bool,
    /// The number that decided, and when: "57.2 at 12.3 s".
    pub detail: String,
    /// For how much of the time it was broken, from 0 to 1. It leads a search out of settings where nothing works.
    pub broken: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub verdicts: Vec<Verdict>,
    /// What went wrong whatever the rules say: a crash, or an overloaded part.
    pub faults: Vec<String>,
    /// How long it ran, in simulated seconds.
    pub ran: f64,
    /// What the goal measures, or nothing if that could not be measured.
    pub goal: Option<f64>,
    /// The last lines the program printed.
    pub printed: Vec<String>,
}

impl Outcome {
    pub fn passed(&self) -> bool {
        self.faults.is_empty() && self.verdicts.iter().all(|v| v.passed)
    }

    /// How far it is from passing. Zero if it passes.
    pub fn shortfall(&self) -> f64 {
        self.faults.len() as f64 * 10. + self.verdicts.iter().filter(|v| !v.passed).map(|v| 1. + v.broken).sum::<f64>()
    }
}

/// Collects what a run shows.
pub struct Judge {
    rules: Vec<(String, Rule)>,
    goal: Option<Goal>,
    /// All names of the rules and the goal, once each.
    names: Vec<(String, Source)>,
    circuit: Circuit,
    scene: Option<Scene>,
    tapes: Vec<Tape>,
    overloads_allowed: bool,
    now: Vec<Option<f64>>,
    samples: Vec<(f64, Vec<Option<f64>>)>,
    lines: Vec<(f64, String)>,
    printed: HashMap<String, f64>,
    /// The place and heading in the last frame, and the metres and degrees until then.
    last: Option<(f64, f64, f64)>,
    driven: f64,
    turned: f64,
    faults: Vec<(u32, String)>,
    ended: Option<String>,
    ran: f64,
}

/// Lines and moments that are kept, against a program that prints without end.
const MOST_LINES: usize = 100_000;

impl Judge {
    pub fn new(expect: &[String], goal: Option<&str>, circuit: &Circuit, scene: Option<&Scene>, overloads_allowed: bool) -> Result<Self, String> {
        let rules = expect.iter().map(|t| Rule::parse(t).map(|r| (t.clone(), r)).map_err(|e| format!("\"{t}\": {e}"))).collect::<Result<Vec<_>, _>>()?;
        let goal = goal.map(|g| Goal::parse(g).map_err(|e| format!("\"{g}\": {e}"))).transpose()?;
        let mut names: Vec<(String, Source)> = Vec::new();
        for n in rules.iter().flat_map(|r| &r.1.names).chain(goal.iter().flat_map(|g| &g.names)) {
            if !names.iter().any(|(o, _)| o == n) {
                names.push((n.clone(), source(n, circuit, scene)?));
            }
        }
        Ok(Self {
            now: vec![None; names.len()], rules, goal, names, overloads_allowed,
            circuit: circuit.clone(), tapes: scene.map(story::lines).unwrap_or_default(), scene: scene.cloned(),
            samples: Vec::new(), lines: Vec::new(), printed: HashMap::new(), last: None, driven: 0., turned: 0., faults: Vec::new(), ended: None, ran: 0.,
        })
    }

    /// `at` is in seconds since the program began.
    pub fn take(&mut self, at: f64, event: Event) {
        match event {
            Event::Line(l) => {
                for (name, v) in telemetry::parse(&l) {
                    self.printed.insert(name, v);
                }
                if self.lines.len() < MOST_LINES {
                    self.lines.push((at, l));
                }
            }
            Event::Frame(f) => self.frame(at, &f),
            Event::Ended(why) => {
                self.ended.get_or_insert(format!("The program ended after {at:.1} s: {why}"));
            }
            _ => {}
        }
    }

    pub fn ended(&self) -> bool {
        self.ended.is_some()
    }

    fn frame(&mut self, at: f64, f: &Frame) {
        self.ran = at;
        for (part, why) in &f.alerts {
            if !self.overloads_allowed && !self.faults.iter().any(|o| o.0 == *part && gist(&o.1) == gist(why)) && self.faults.len() < 20 {
                self.faults.push((*part, why.clone()));
            }
        }
        let robot = f.place.as_ref().map(|p| {
            let at = p.motion.robot.at;
            (at.x, at.y, crate::world::mechanics::tilt(p.motion.robot.turn).2.to_degrees())
        });
        if let (Some(old), Some(new)) = (self.last, robot) {
            self.driven += (new.0 - old.0).hypot(new.1 - old.1);
            self.turned += (new.2 - old.2 + 180.).rem_euclid(360.) - 180.;
        }
        self.last = robot.or(self.last);
        for i in 0..self.names.len() {
            let v = match &self.names[i].1 {
                Source::Time => Some(at),
                Source::Pin(g) => f.gpio.get(g).copied(),
                Source::Printed(n) => self.printed.get(n).copied(),
                // Not known in the first second.
                Source::Part(id, Field::Hours) if f.parts.get(id).is_none_or(|p| p.angle <= 0. && p.level > 0.) => None,
                Source::Part(id, field) => f.parts.get(id).map(|p| match field {
                    Field::Rpm => p.rpm,
                    Field::Amps => p.amps,
                    Field::Volts => p.volts,
                    Field::Level => p.level,
                    Field::Angle | Field::Hours => p.angle,
                    Field::Charge => p.level * 100.,
                    Field::Turns => p.angle / 360.,
                } as f64),
                Source::Robot(way) => f.place.as_ref().zip(robot).and_then(|(p, (x, y, heading))| Some(match way {
                    Way::X => x * 1000.,
                    Way::Y => y * 1000.,
                    Way::Heading => heading,
                    Way::Speed => p.motion.speed.0,
                    Way::Driven => self.driven,
                    Way::Turned => self.turned,
                    Way::Line => story::off_line(self.scene.as_ref()?, &self.circuit, p, &self.tapes)? * 1000.,
                    Way::Touches => p.motion.touches as u8 as f64,
                    Way::Slips => p.motion.slips.contains(&true) as u8 as f64,
                })),
            };
            self.now[i] = v;
        }
        self.samples.push((at, self.now.clone()));
    }

    /// The moments that count, with only the names of one rule.
    fn moments<'a>(&'a self, names: &'a [String], window: Window) -> impl Iterator<Item = (f64, Vec<Option<f64>>)> + 'a {
        let places: Vec<usize> = names.iter().filter_map(|n| self.names.iter().position(|o| o.0 == *n)).collect();
        self.samples.iter().filter(move |s| window.has(s.0)).map(move |(at, all)| (*at, places.iter().map(|i| all[*i]).collect()))
    }

    fn missing(&self, names: &[String]) -> String {
        let gone: Vec<&str> = names.iter().filter(|n| self.names.iter().position(|o| o.0 == **n).is_some_and(|i| self.now[i].is_none())).map(|n| n.as_str()).collect();
        match gone.first().and_then(|g| self.names.iter().find(|n| n.0 == *g)) {
            Some((n, Source::Printed(_))) => format!("the program never printed a number called {n}"),
            Some((n, _)) => format!("{n} had no value"),
            None => "nothing was measured in that time".into(),
        }
    }

    fn judge(&self, text: &str, r: &Rule) -> Verdict {
        let verdict = |passed, detail: String, broken| Verdict { rule: text.into(), passed, detail, broken };
        if let Cond::Says(what) = &r.cond {
            let found = self.lines.iter().find(|(at, l)| r.window.has(*at) && l.contains(what.as_str()));
            let detail = found.map_or("it was not printed".into(), |(at, _)| format!("printed at {at:.1} s"));
            let passed = found.is_some() == (r.when == When::Once);
            return verdict(passed, detail, 1.);
        }
        // (seconds, holds, how far from breaking, the number to show)
        let all: Vec<(f64, bool, f64, f64)> = self.moments(&r.names, r.window).filter_map(|(at, v)| r.cond.margin(&v).map(|(h, m, n)| (at, h, m, n))).collect();
        let (Some(first), Some(last)) = (all.first(), all.last()) else { return verdict(false, self.missing(&r.names), 1.) };
        let show = |s: &(f64, bool, f64, f64)| if matches!(&r.cond, Cond::Is(_)) { format!("at {:.1} s", s.0) } else { format!("{} at {:.1} s", number(s.3), s.0) };
        let share = |holds: bool| all.iter().filter(|s| s.1 == holds).count() as f64 / all.len() as f64;
        let least = |a: &(f64, bool, f64, f64), b: &(f64, bool, f64, f64)| a.2.total_cmp(&b.2);
        match r.when {
            When::Always => {
                let worst = all.iter().min_by(|a, b| least(a, b)).unwrap_or(first);
                match all.iter().find(|s| !s.1) {
                    Some(f) => verdict(false, format!("broken at {:.1} s, at worst {}", f.0, show(worst)), share(false)),
                    None => verdict(true, format!("closest {}", show(worst)), 0.),
                }
            }
            When::Never => {
                let worst = all.iter().max_by(|a, b| least(a, b)).unwrap_or(first);
                match all.iter().find(|s| s.1) {
                    Some(f) if matches!(r.cond, Cond::Is(_)) => verdict(false, format!("so at {:.1} s", f.0), share(true)),
                    Some(f) => verdict(false, format!("so at {:.1} s, at most {}", f.0, show(worst)), share(true)),
                    None if matches!(r.cond, Cond::Is(_)) => verdict(true, String::new(), 0.),
                    None => verdict(true, format!("closest {}", show(worst)), 0.),
                }
            }
            When::Once => {
                let mut since: Option<f64> = None;
                let mut longest: f64 = 0.;
                for s in &all {
                    if !s.1 {
                        since = None;
                        continue;
                    }
                    let from = *since.get_or_insert(s.0);
                    longest = longest.max(s.0 - from);
                    if s.0 - from >= r.lasting - 1e-9 {
                        return verdict(true, format!("from {from:.1} s on"), 0.);
                    }
                }
                let best = all.iter().max_by(|a, b| least(a, b)).unwrap_or(first);
                let detail = if best.1 { format!("so for {longest:.1} s at most") } else if matches!(r.cond, Cond::Is(_)) { "it never was".into() } else { format!("closest {}", show(best)) };
                verdict(false, detail, 1. - longest / r.lasting.max(1.))
            }
            When::Finally => {
                let end: Vec<_> = all.iter().filter(|s| s.0 >= last.0 - r.lasting - 1e-9).collect();
                let bad = end.iter().rev().find(|s| !s.1);
                let short = last.0 - first.0 < r.lasting - 0.05;
                let shown = bad.copied().unwrap_or(last);
                let detail = if short { "the time that counts is shorter than that".into() } else if matches!(r.cond, Cond::Is(_)) { String::new() } else { show(shown) };
                verdict(bad.is_none() && !short, detail, end.iter().filter(|s| !s.1).count() as f64 / end.len() as f64)
            }
        }
    }

    fn measure(&self, g: &Goal) -> Option<f64> {
        let all = |e: &super::rule::Expr| -> Vec<(f64, f64)> { self.moments(&g.names, g.window).filter_map(|(at, v)| Some((at, e.value(&v)?))).collect() };
        match &g.sum {
            Sum::Average(e) => {
                let v = all(e);
                (!v.is_empty()).then(|| v.iter().map(|v| v.1).sum::<f64>() / v.len() as f64)
            }
            Sum::Largest(e) => all(e).into_iter().map(|v| v.1).reduce(f64::max),
            Sum::Smallest(e) => all(e).into_iter().map(|v| v.1).reduce(f64::min),
            Sum::Final(e) => all(e).last().map(|v| v.1),
            Sum::Until(c) => {
                let v: Vec<(f64, bool)> = self.moments(&g.names, g.window).filter_map(|(at, v)| Some((at, c.margin(&v)?.0))).collect();
                match v.iter().rposition(|s| !s.1) {
                    None => v.first().map(|s| s.0),
                    // Not even at the end.
                    Some(i) => v.get(i + 1).map(|s| s.0),
                }
            }
        }
    }

    pub fn finish(&self) -> Outcome {
        let name = |id: u32| self.circuit.part(id).map_or("Circuit".to_string(), crate::agent::label);
        Outcome {
            verdicts: self.rules.iter().map(|(t, r)| self.judge(t, r)).collect(),
            faults: self.ended.iter().cloned().chain(self.faults.iter().map(|(p, why)| format!("{}: {why}", name(*p)))).collect(),
            ran: self.ran,
            goal: self.goal.as_ref().and_then(|g| self.measure(g)),
            printed: self.lines.iter().rev().take(8).rev().map(|l| l.1.clone()).collect(),
        }
    }
}
