//! Tests of the robot and the search for its best settings, for a model.

use super::run::{Prepared, prepare};
use super::stage::Stage;
use super::{Context, Session};
use crate::trial::report::{found, tell};
use crate::trial::{self, Bench, Code, Suite, Tuning, Work};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

pub fn format(s: &mut Session, _: &Value) -> Result<String> {
    let circuit = s.circuit()?;
    let scene = super::world::current(s)?.map(|w| w.0);
    let params = trial::params(&s.sources(), &[]).unwrap_or_default();
    let first = Suite::first(&circuit, scene.is_some_and(|s| !s.robot.wheels.is_empty()), &params);
    Ok(format!("{FORMAT}\nA first tests.json for this project could be:\n{}", first.to_text()))
}

const FORMAT: &str = r#"tests.json lies beside circuit.json. Make it with create_file, then run test_robot.
Each test has a name, seconds, and expect: a list of rules. A rule is WHEN CONDITION [after 2 s] [before 5 s] [for 1 s].
- WHEN is always, never, once (at some moment) or finally (at the end). `for` goes with once and finally.
- CONDITION compares numbers: rpm > 100, abs(target - rpm) < 5, rpm in 115..125. A number alone means more than zero. Or: says "ready", for a printed line, with once or never.
- Numbers: anything the program prints as name:value; time in seconds; gpio5 in volts; motor3.rpm, .amps, .volts, .level, .angle, .turns for a part; battery2.hours it lasts at the average current since the start, and .charge left in percent.
- With a world: robot.x and robot.y in mm, robot.heading and robot.turned in degrees, robot.speed in m/s, robot.driven in m, robot.line (mm from its line sensors to the middle of the nearest line), robot.touches, robot.slips.
Optional in a test: starts (repeats it that often with the robot a little off its place), overloads_allowed, and do, a list of things that happen, each with `at` in seconds and one of: "press": "button5" (with "for"), "send": "target=60", "turn": "potentiometer4" with "value", "move": [x, y, heading], "break": "loose motor3.M+" (with "for" if it gets well again; also cut, for a wire12 or a leg; weak battery2 20%; noisy ultrasonic6 5%; stuck motor3).
A crash or an overloaded part fails a test by itself.
tune holds a goal for tune_robot: least or most, then average, largest, smallest, final or time until, then a number or condition. Such as "most final robot.driven" or "least time until abs(target - rpm) < 5". Optional: tries, and values, the names to change. It changes what the code marks with // @tune 0..10, and every test has to pass."#;

pub fn test_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "only": {"type": "string", "description": "The name of one test. All of them by default"},
    }})
}

pub fn tune_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "goal": {"type": "string", "description": "Instead of the one in tests.json, such as: least average robot.line"},
        "tries": {"type": "integer", "minimum": 2, "maximum": 500, "description": "How many settings to try"},
        "values": {"type": "array", "maxItems": 20, "items": {"type": "string"}, "description": "Only these @tune values. All by default"},
    }})
}

fn suite(s: &Session) -> Result<Suite> {
    let text = super::files::current(s, std::path::Path::new(Suite::FILE))?;
    let text = text.ok_or_else(|| anyhow!("This project has no tests.json. test_format says how to write one."))?;
    Suite::from_text(&text).map_err(|e| anyhow!(e))
}

/// The project's copy without passwords, and a bench for it. `Err` holds what the compiler said.
fn bench(s: &mut Session, context: &Context, quick: bool) -> Result<std::result::Result<(Bench, crate::project::Project, String), String>> {
    let circuit = s.circuit()?;
    let scene = super::world::current(s)?.map(|w| w.0);
    let stage = match s.stage.take() {
        Some(stage) => stage,
        None => Stage::new()?,
    };
    let made = (|| {
        let (copy, _) = stage.fill(&s.folder, &s.project)?;
        let why = match Bench::quickly(&copy, circuit.clone(), scene.clone()) {
            Ok(b) => return Ok(Ok((b, copy, String::new()))),
            Err(why) => why,
        };
        if quick {
            bail!("A search needs the quick simulator, which cannot run this program: {why}");
        }
        let built: Prepared = prepare(s, &stage, context)?;
        Ok(built.map(|(program, _, _)| (Bench::new(&copy, circuit, scene, Code::Real(program)), copy, format!("Ran in real time, because the quick simulator cannot run this program: {why}\n"))))
    })();
    s.stage = Some(stage);
    made
}

/// A page has no threads for it, and no assistant either.
#[cfg(target_family = "wasm")]
fn go(_: &mut Work, _: &Context) -> Result<()> {
    bail!("Tests cannot run here.")
}

#[cfg(not(target_family = "wasm"))]
fn go(work: &mut Work, context: &Context) -> Result<()> {
    use crate::trial::{drive, threads};
    use std::sync::Mutex;
    let total = work.total();
    // Only this thread may tell of progress, so the others leave a note.
    let done = Mutex::new(0);
    let over = std::sync::atomic::AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        let cancel = context.cancel.clone();
        let hand = scope.spawn(|| {
            let r = drive(work, threads(), &move || cancel.is_set(), &|n| if let Ok(mut d) = done.lock() { *d = n });
            over.store(true, std::sync::atomic::Ordering::SeqCst);
            r
        });
        let mut told = 0;
        while !over.load(std::sync::atomic::Ordering::SeqCst) && !hand.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let n = done.lock().map_or(0, |d| *d);
            if n / 10 > told / 10 {
                told = n;
                (context.progress)(&format!("Run {n} of {total}"));
            }
        }
        hand.join().unwrap_or_else(|_| Err("The runs failed.".into()))
    });
    result.map_err(|e| anyhow!(e))?;
    context.cancel.check()
}

fn text(lines: Vec<(trial::report::Mark, String)>) -> String {
    lines.into_iter().map(|l| l.1).collect::<Vec<_>>().join("\n")
}

pub fn test(s: &mut Session, a: &Value, context: &Context) -> Result<String> {
    let mut suite = suite(s)?;
    if let Some(name) = a["only"].as_str() {
        let all: Vec<String> = suite.tests.iter().map(|t| t.name.clone()).collect();
        suite.tests.retain(|t| t.name == name);
        if suite.tests.is_empty() {
            bail!("There is no test called \"{name}\". There are: {}", all.join(", "));
        }
    }
    if suite.tests.is_empty() {
        bail!("tests.json has no tests. test_format says how to write one.");
    }
    let (bench, _, note) = match bench(s, context, false)? {
        Ok(b) => b,
        Err(report) => return Ok(format!("The program does not compile for the simulator, so nothing was tested.\n{report}")),
    };
    let mut work = Work::tests(bench, suite);
    go(&mut work, context)?;
    Ok(note + &text(tell(&work, &work.tried[0])))
}

pub fn weak(s: &mut Session, _: &Value, context: &Context) -> Result<String> {
    let suite = suite(s)?;
    let (bench, _, note) = match bench(s, context, false)? {
        Ok(b) => b,
        Err(report) => return Ok(format!("The program does not compile for the simulator, so nothing was tried.\n{report}")),
    };
    let mut work = Work::weak(bench, suite).map_err(|e| anyhow!(e))?;
    go(&mut work, context)?;
    Ok(note + &text(trial::weak::tell(&work)))
}

pub fn tune(s: &mut Session, a: &Value, context: &Context) -> Result<String> {
    let mut suite = suite(s)?;
    let mut t = suite.tune.take().unwrap_or_else(|| Tuning { goal: String::new(), tries: 100, values: Vec::new(), extra: Default::default() });
    if let Some(goal) = a["goal"].as_str() {
        t.goal = goal.into();
    }
    if let Some(n) = a["tries"].as_u64() {
        t.tries = n as usize;
    }
    if let Some(v) = a["values"].as_array() {
        t.values = v.iter().filter_map(|v| v.as_str().map(Into::into)).collect();
    }
    if t.goal.is_empty() {
        bail!("A search needs a goal, here or under tune in tests.json. test_format explains goals.");
    }
    suite.tune = Some(t);
    let suite = Suite::from_text(&suite.to_text()).map_err(|e| anyhow!(e))?;
    let (bench, copy, _) = match bench(s, context, true)? {
        Ok(b) => b,
        Err(report) => return Ok(report),
    };
    let only = suite.tune.as_ref().map(|t| t.values.clone()).unwrap_or_default();
    let params = trial::params(&copy.sources(), &only).map_err(|e| anyhow!(e))?;
    let mut work = Work::search(bench, suite, params).map_err(|e| anyhow!(e))?;
    go(&mut work, context)?;
    let better = work.improved() && work.best().is_some_and(|b| work.tried[b].passed());
    Ok(text(found(&work)) + if better { "\nThe code still has the old values. Use edit_file to write the new ones, if the user wants them." } else { "" })
}
