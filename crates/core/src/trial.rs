//! Tests of the whole robot, and the search for its best settings.
//!
//! `tests.json` lies beside `circuit.json`. Each test runs the program on the simulated
//! board and in its world, does something to it, and then checks rules such as
//! `always robot.line < 40`. A search tries values for what the code marks with `@tune`
//! and keeps those that reach a goal best while every test still passes.
//!
//! The runs use the interpreter where it knows the sketch. They then go as fast as the
//! computer can and are the same each time. Other programs run in real time.

mod judge;
pub mod report;
mod rule;
mod run;
mod search;
pub mod weak;
#[cfg(test)]
mod tests;

pub use judge::{Outcome, Verdict};
pub use rule::{Goal, Rule, number};
#[cfg(not(target_family = "wasm"))]
pub use run::drive;
pub use run::{Alone, Bench, Code, Order, Run, threads};
pub use search::{Try, Work};

use crate::board::Board;
use crate::circuit::Circuit;
use crate::disk;
use crate::tune::{self, Param};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What the runs are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    Test,
    Tune,
    /// What the robot cannot do without.
    Weak,
}

impl Aim {
    /// What to call it while it runs.
    pub fn label(self) -> &'static str {
        match self {
            Aim::Test => "Testing",
            Aim::Tune => "Tuning",
            Aim::Weak => "Breaking",
        }
    }
}

type Extra = serde_json::Map<String, serde_json::Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suite {
    #[serde(default = "version")]
    pub solder_tests: u32,
    #[serde(default)]
    pub tests: Vec<Test>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tune: Option<Tuning>,
    #[serde(flatten)]
    pub extra: Extra,
}

fn version() -> u32 {
    Suite::VERSION
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Test {
    pub name: String,
    /// How long it runs, in simulated time.
    pub seconds: f64,
    /// More than one repeats it with the robot a little off its place each time.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub starts: u32,
    /// What happens while it runs.
    #[serde(default, rename = "do", skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    pub expect: Vec<String>,
    /// Goes on when a part is overloaded, which fails a test otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overloads_allowed: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

fn one() -> u32 {
    1
}
fn is_one(n: &u32) -> bool {
    *n == 1
}

/// Something that happens to the robot: exactly one of `press`, `send`, `turn`, `move` and `break`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Seconds after the program starts.
    pub at: f64,
    /// A button, such as `button5`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press: Option<String>,
    /// How long it is held, or broken.
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub hold: Option<f64>,
    /// A line over serial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send: Option<String>,
    /// A part whose value changes, such as `potentiometer4`, with the new `value`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Puts the robot somewhere: x and y in millimetres, and its heading in degrees.
    #[serde(default, rename = "move", skip_serializing_if = "Option::is_none")]
    pub place: Option<[f64; 3]>,
    /// What breaks, such as `loose motor3.M+` or `weak battery2`. It stays so, or gets well after `for`.
    #[serde(default, rename = "break", skip_serializing_if = "Option::is_none")]
    pub breaks: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    pub goal: String,
    /// How many settings to try.
    #[serde(default = "tries")]
    pub tries: usize,
    /// Only these values, or all that the code marks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

fn tries() -> usize {
    100
}

/// The longest test, and the most settings in one search.
pub const LONGEST: f64 = 600.;
pub const MOST_TRIES: usize = 2000;
pub const MOST_STARTS: u32 = 25;

impl Suite {
    pub const FILE: &'static str = "tests.json";
    pub const VERSION: u32 = 1;

    pub fn from_text(text: &str) -> Result<Self, String> {
        let s: Suite = serde_json::from_str(text).map_err(|e| format!("tests.json is not right: {e}"))?;
        if s.solder_tests > Self::VERSION {
            return Err("This tests.json was made by a newer version of Solder. Please update.".into());
        }
        if s.tests.len() > 200 {
            return Err("tests.json has more than 200 tests.".into());
        }
        for (i, t) in s.tests.iter().enumerate() {
            let fault = |why: String| Err(format!("In the test \"{}\": {why}", t.name));
            if t.name.trim().is_empty() || t.name.contains('\n') {
                return Err(format!("Test {} in tests.json needs a name of one line.", i + 1));
            }
            if s.tests[..i].iter().any(|o| o.name == t.name) {
                return Err(format!("Two tests are called \"{}\".", t.name));
            }
            // Also false for what is no number.
            if !(0.1..=LONGEST).contains(&t.seconds) {
                return fault(format!("seconds goes from 0.1 to {LONGEST}."));
            }
            if !(1..=MOST_STARTS).contains(&t.starts) {
                return fault(format!("starts goes from 1 to {MOST_STARTS}."));
            }
            if t.expect.is_empty() {
                return fault("it expects nothing. Add a rule, such as \"never robot.touches\".".into());
            }
            for r in &t.expect {
                if let Err(e) = Rule::parse(r) {
                    return fault(format!("\"{r}\": {e}"));
                }
            }
            for d in &t.steps {
                let deeds = [d.press.is_some(), d.send.is_some(), d.turn.is_some(), d.place.is_some(), d.breaks.is_some()];
                if deeds.iter().filter(|x| **x).count() != 1 {
                    return fault("each thing to do needs exactly one of press, send, turn, move and break.".into());
                }
                if !(0. ..=t.seconds).contains(&d.at) {
                    return fault(format!("something happens at {} s, but it runs from 0 to {} s.", d.at, t.seconds));
                }
                if d.turn.is_some() != d.value.is_some() {
                    return fault("turn and value belong together.".into());
                }
                if d.hold.is_some_and(|h| !(0.02..=LONGEST).contains(&h)) || d.hold.is_some() && d.press.is_none() && d.breaks.is_none() {
                    return fault("for is how long a button is pressed or something is broken, at least 0.02 s.".into());
                }
                if d.place.is_some_and(|p| p.iter().any(|n| n.abs() > 1e5)) {
                    return fault("that place is too far away.".into());
                }
            }
        }
        if let Some(t) = &s.tune {
            Goal::parse(&t.goal).map_err(|e| format!("The goal \"{}\": {e}", t.goal))?;
            if !(2..=MOST_TRIES).contains(&t.tries) {
                return Err(format!("tries goes from 2 to {MOST_TRIES}."));
            }
        }
        Ok(s)
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    /// The tests of a project, if it has any.
    pub fn load(root: &Path) -> Option<Result<Self, String>> {
        let file = root.join(Self::FILE);
        disk::is_file(&file).then(|| disk::read_to_string(&file).map_err(|e| format!("Cannot read tests.json: {e}")).and_then(|t| Self::from_text(&t)))
    }

    /// A first test for a project without any, which people then change.
    pub fn first(circuit: &Circuit, drives: bool, params: &[Param]) -> Self {
        use crate::circuit::Kind;
        let test = |name: &str, seconds, expect: &[&str]| Test {
            name: name.into(), seconds, starts: 1, steps: Vec::new(), overloads_allowed: false, extra: Extra::new(),
            expect: expect.iter().map(|e| e.to_string()).collect(),
        };
        let follows = circuit.parts.iter().any(|p| matches!(p.kind, Kind::LineSensor | Kind::LineArray | Kind::Camera));
        let controls = |a: &str| params.iter().any(|p| p.name == a);
        let (tests, goal) = if drives && follows {
            let mut on = test("Stays on the line", 20., &["always robot.line < 40", "finally robot.driven > 1", "never robot.touches"]);
            on.starts = 3;
            (vec![on], Some("most final robot.driven"))
        } else if drives {
            (vec![test("Drives without bumping into things", 15., &["never robot.touches", "finally robot.driven > 0.5"])], Some("most final robot.driven"))
        } else if controls("target") && controls("kp") {
            let expect = ["always abs(target - rpm) < 12 after 3 s", "always rpm < 1.3 * target"];
            (vec![test("Reaches its speed", 6., &expect)], Some("least average abs(target - rpm)"))
        } else {
            (vec![test("Runs without a fault", 5., &["finally time > 4.9"])], None)
        };
        let tune = goal.filter(|_| !params.is_empty()).map(|g| Tuning { goal: g.into(), tries: tries(), values: Vec::new(), extra: Extra::new() });
        Suite { solder_tests: Self::VERSION, tests, tune, extra: Extra::new() }
    }
}

/// What is wrong with the tests of a project, before any is run.
pub fn check(root: &Path, board: &'static Board, circuit: &Circuit, scene: Option<&crate::world::Scene>) -> Result<(), String> {
    let Some(suite) = Suite::load(root) else { return Ok(()) };
    run::check(&suite?, board, circuit, scene)
}

/// The values that a search may change, from the files of a project.
pub fn params(sources: &[(PathBuf, String)], only: &[String]) -> Result<Vec<Param>, String> {
    let all: Vec<Param> = sources.iter().flat_map(|(p, t)| tune::find(p, t)).collect();
    if let Some(gone) = only.iter().find(|n| !all.iter().any(|p| p.name == **n)) {
        return Err(format!("No value called {gone} is marked with @tune in the code."));
    }
    Ok(all.into_iter().filter(|p| only.is_empty() || only.contains(&p.name)).collect())
}
