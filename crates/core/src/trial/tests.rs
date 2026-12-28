use super::*;
use crate::board::by_id;
use crate::project::{Project, Template, create};
use crate::sim::{Event, inside};
use crate::engine::Frame;
use super::judge::Judge;
use crate::mishap::Mishap;

fn project(t: Template) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let p = create(dir.path(), "robot", t, t.board(by_id("esp32-devkit-v1").unwrap())).unwrap();
    (dir, p)
}

fn bench(p: &Project) -> Bench {
    let circuit = Circuit::load(&p.root, p.board).unwrap();
    let scene = crate::world::Scene::load(&p.root).map(|s| s.unwrap());
    Bench::new(p, circuit, scene, Code::Quick(inside::compile(p).unwrap_or_else(|f| panic!("{f:?}"))))
}

fn suite(text: &str) -> Suite {
    Suite::from_text(text).unwrap()
}

fn all(mut w: Work) -> Work {
    drive(&mut w, 4, &|| false, &|_| {}).unwrap();
    w
}

/// A run in which `v` is printed each 0.1 s and a frame follows.
fn judged(values: &[f64], rules: &[&str], goal: Option<&str>) -> Outcome {
    let c = Circuit::new(by_id("esp32-devkit-v1").unwrap());
    let rules: Vec<String> = rules.iter().map(|r| r.to_string()).collect();
    let mut j = Judge::new(&rules, goal, &c, None, false).unwrap();
    for (i, v) in values.iter().enumerate() {
        j.take(i as f64 / 10., Event::Line(format!("v:{v}")));
        j.take(i as f64 / 10., Event::Frame(Frame::default()));
    }
    j.finish()
}

#[test]
fn rules_judge_what_they_say() {
    let ramp: Vec<f64> = (0..=20).map(|i| i as f64).collect();
    for (rule, passed) in [
        ("always v < 21", true), ("always v < 20", false), ("always v <= 20", true), ("always v >= 5 after 0.5 s", true), ("always v >= 5 after 400 ms", false),
        ("never v > 19", false), ("never v > 20", true), ("never v > 5 before 0.5 s", true), ("never v", false), ("never v - 20", true),
        ("once v in 9.5..10.5", true), ("once v in 9.5..10.5 for 0.2 s", false), ("once v > 9.5 for 1 s", true), ("once v > 9.5 for 1.2 s", false), ("once v > 9 before 0.8 s", false),
        ("finally v in 19..21", true), ("finally v > 17.5 for 0.2 s", true), ("finally v > 17.5 for 0.5 s", false), ("finally v > 1 for 9 s", false),
        ("finally abs(2 * (3 - v)) / 2 < 17.01", true), ("finally -v < -19", true), ("finally time > 1.9", true),
        ("once says \"v:7\"", true), ("never says \"v:7\"", false), ("once says \"v:7\" before 0.5 s", false), ("never says \"panic\"", true),
        // A name that nobody prints is a mistake in the rule, not a pass.
        ("never speed > 3", false), ("always speed < 3", false), ("always 1 / (v - v) < 3", false),
    ] {
        let o = judged(&ramp, &[rule], None);
        assert_eq!(o.verdicts[0].passed, passed, "{rule}: {}", o.verdicts[0].detail);
        assert_eq!(o.passed(), passed);
        assert_eq!(o.shortfall() > 0., !passed);
    }
    let detail = |rule: &str| judged(&ramp, &[rule], None).verdicts[0].detail.clone();
    assert_eq!(detail("always v < 12"), "broken at 1.2 s, at worst 20 at 2.0 s");
    assert_eq!(detail("once v > 40"), "closest 20 at 2.0 s");
    assert_eq!(detail("never speed > 3"), "the program never printed a number called speed");
}

#[test]
fn goals_sum_up_a_run() {
    let v = [0., 4., 10., 8., 9., 9.];
    for (goal, is) in [("most average v", 40. / 6.), ("least largest v", 10.), ("least smallest v after 0.1 s", 4.), ("most final v / 3", 3.),
        ("least time until v in 8.5..9.5", 0.4), ("least time until v >= 0", 0.), ("least average abs(v - 9) after 0.3 s", 1. / 3.)] {
        let got = judged(&v, &[], Some(goal)).goal.unwrap();
        assert!((got - is).abs() < 1e-9, "{goal}: {got}");
    }
    assert_eq!(judged(&v, &[], Some("least time until v > 9.5")).goal, None, "it did not stay so");
    assert_eq!(judged(&v, &[], Some("least average w")).goal, None);
}

#[test]
fn mistakes_in_rules_are_named() {
    for (rule, part) in [("rpm < 3", "begins with always"), ("always rpm <", "missing before the end"), ("always rpm = 3", "115..125"), ("always says \"x\"", "once or never"),
        ("always rpm < 3 for 2 s", "after once or finally"), ("always rpm < 3 after 5 s before 4 s", "no time is left"), ("always (rpm < 3", ") is missing"), ("always rpm < 3 volts", "volts does not belong"),
        ("once says \"x", "second"), ("once says x", "needs a text"), ("always rpm in 3", "115..125"), ("always rpm # 3", "# means nothing"), ("always rpm < 3 after", "a time is missing"), ("", "begins with")] {
        let e = Rule::parse(rule).unwrap_err();
        assert!(e.contains(part), "{rule}: {e}");
    }
    assert!(Rule::parse(&format!("always {}1", "(".repeat(300))).unwrap_err().contains("brackets"));
    assert!(Rule::parse(&format!("always {}1", "-".repeat(399 - 7))).unwrap_err().contains("brackets"));
    for (goal, part) in [("average v", "least or most"), ("least v", "after least or most"), ("least time v", "time until"), ("most final v for 2 s", "for does not belong")] {
        assert!(Goal::parse(goal).unwrap_err().contains(part), "{goal}");
    }
    let test = |more: &str| Suite::from_text(&format!("{{\"tests\": [{{\"name\": \"a\", \"seconds\": 3, \"expect\": [\"never v\"]{more}}}]}}"));
    assert!(test("").is_ok());
    for (more, part) in [(", \"starts\": 0", "starts goes"), (", \"do\": [{\"at\": 1}]", "exactly one"), (", \"do\": [{\"at\": 9, \"send\": \"x\"}]", "happens at 9"),
        (", \"do\": [{\"at\": 1, \"jump\": 3}]", "unknown field"), (", \"do\": [{\"at\": 1, \"turn\": \"a\"}]", "belong together")] {
        let e = test(more).unwrap_err();
        assert!(e.contains(part), "{more}: {e}");
    }
    assert!(Suite::from_text("{\"solder_tests\": 9}").unwrap_err().contains("newer"));
}

#[test]
fn unknown_fields_and_the_text_survive() {
    let text = "{\"solder_tests\": 1, \"tests\": [{\"name\": \"a\", \"seconds\": 3, \"expect\": [\"never v\"], \"note\": \"mine\"}], \"later\": [1]}";
    let again = suite(&suite(text).to_text());
    assert_eq!(again, suite(text));
    assert!(again.to_text().contains("mine") && again.to_text().contains("later"));
}

#[test]
fn templates_come_with_tests_that_pass() {
    for t in [Template::LineFollower, Template::CameraRobot, Template::MotorPid] {
        let (_dir, p) = project(t);
        let s = Suite::load(&p.root).expect("it has tests").unwrap();
        assert!(s.tune.is_some());
        let w = all(Work::tests(bench(&p), s));
        for (o, out) in &w.tried[0].outcomes {
            assert!(out.passed(), "{t:?} start {}: {out:#?}", o.start);
        }
        assert_eq!(w.done(), w.total());
    }
}

#[test]
fn a_robot_that_loses_the_line_fails_and_says_when() {
    let (_dir, p) = project(Template::LineFollower);
    let code = std::fs::read_to_string(p.main_file().unwrap()).unwrap();
    std::fs::write(p.main_file().unwrap(), code.replace("float kp = 45;", "float kp = 0;").replace("float kd = 3;", "float kd = 0;")).unwrap();
    let s = suite("{\"tests\": [{\"name\": \"line\", \"seconds\": 8, \"expect\": [\"always robot.line < 40\", \"finally robot.driven > 0.3\"]}]}");
    let w = all(Work::tests(bench(&p), s));
    let o = &w.tried[0].outcomes[0].1;
    assert!(!o.verdicts[0].passed && o.verdicts[0].detail.starts_with("broken at"), "{o:?}");
    assert!(o.verdicts[1].passed, "{o:?}");
}

#[test]
fn what_is_done_to_the_robot_happens() {
    let (_dir, p) = project(Template::MotorPid);
    let s = suite("{\"tests\": [{\"name\": \"turns back\", \"seconds\": 6, \"do\": [{\"at\": 3, \"send\": \"target=-60\"}], \"expect\": [\"finally rpm in -75..-45\", \"once rpm > 100 before 3 s\"]}]}");
    let w = all(Work::tests(bench(&p), s));
    assert!(w.tried[0].passed(), "{:?}", w.tried[0]);
    let s = suite("{\"tests\": [{\"name\": \"x\", \"seconds\": 1, \"do\": [{\"at\": 0, \"press\": \"button99\"}], \"expect\": [\"never says \\\"x\\\"\"]}]}");
    assert!(drive(&mut Work::tests(bench(&p), s), 1, &|| false, &|_| {}).unwrap_err().contains("button99"));
    let s = suite("{\"tests\": [{\"name\": \"x\", \"seconds\": 1, \"expect\": [\"never robot.touches\"]}]}");
    assert!(drive(&mut Work::tests(bench(&p), s), 1, &|| false, &|_| {}).unwrap_err().contains("needs a world"));
}

#[test]
fn a_crash_fails_every_test() {
    let (_dir, p) = project(Template::MotorPid);
    std::fs::write(p.main_file().unwrap(), "void setup() { Serial.begin(115200); }\nvoid loop() { delay(500); abort(); }\n").unwrap();
    let Ok(program) = inside::compile(&p) else { return };
    let b = Bench { code: Code::Quick(program), ..bench_of(&p) };
    let w = all(Work::tests(b, suite("{\"tests\": [{\"name\": \"x\", \"seconds\": 3, \"expect\": [\"never says \\\"no\\\"\"]}]}")));
    let o = &w.tried[0].outcomes[0].1;
    assert!(!o.passed() && o.faults[0].contains("ended after"), "{o:?}");
}

fn bench_of(p: &Project) -> Bench {
    Bench::new(p, Circuit::load(&p.root, p.board).unwrap(), None, Code::Real(Default::default()))
}

#[test]
fn a_search_finds_better_values_and_the_same_ones_again() {
    let (_dir, p) = project(Template::MotorPid);
    let code = std::fs::read_to_string(p.main_file().unwrap()).unwrap();
    std::fs::write(p.main_file().unwrap(), code.replace("float kp = 1.2;", "float kp = 0.1;").replace("float ki = 4.0;", "float ki = 0.5;")).unwrap();
    let s = suite("{\"tests\": [{\"name\": \"speed\", \"seconds\": 2.5, \"expect\": [\"always rpm < 170\", \"finally rpm in 110..130\"]}], \
        \"tune\": {\"goal\": \"least average abs(target - rpm)\", \"tries\": 40, \"values\": [\"kp\", \"ki\", \"kd\"]}}");
    let params = params(&p.sources(), &s.tune.as_ref().unwrap().values).unwrap();
    assert_eq!(params.len(), 3);
    let search = |threads| {
        let mut w = Work::search(bench(&p), s.clone(), params.clone()).unwrap();
        drive(&mut w, threads, &|| false, &|_| {}).unwrap();
        w
    };
    let w = search(4);
    let best = &w.tried[w.best().unwrap()];
    assert!((40..60).contains(&w.tried.len()), "{}", w.tried.len());
    assert!(!w.tried[0].passed() && best.passed() && w.improved(), "{:?} {:?}", w.tried[0].shortfall, best);
    assert!(best.goal.unwrap() < w.tried[0].goal.unwrap() * 0.7, "{:?} to {:?} with {:?}", w.tried[0].goal, best.goal, best.values);
    for (v, p) in best.values.iter().zip(&params) {
        assert!((p.min..=p.max).contains(v) && p.format(*v).parse::<f64>().unwrap() == *v, "{v}");
    }
    // One thread gives the same as four, and so do small steps.
    let mut again = Alone::new(Work::search(bench(&p), s.clone(), params.clone()).unwrap());
    while !again.go(std::time::Duration::from_millis(5)).unwrap() {}
    assert_eq!(again.done(), w.done());
    let again = again.work;
    assert!(again.tried.iter().map(|t| (&t.values, t.goal)).eq(w.tried.iter().map(|t| (&t.values, t.goal))));
}

#[test]
fn a_value_that_does_not_matter_stays() {
    let (_dir, p) = project(Template::MotorPid);
    let code = std::fs::read_to_string(p.main_file().unwrap()).unwrap().replace("float kp = 1.2;", "float idle = 3.0; // @tune 0..10\nfloat kp = 0.3;");
    std::fs::write(p.main_file().unwrap(), code).unwrap();
    let s = suite("{\"tests\": [{\"name\": \"a\", \"seconds\": 1.5, \"expect\": [\"always time < 9\"]}], \
        \"tune\": {\"goal\": \"least average abs(target - rpm)\", \"tries\": 24, \"values\": [\"idle\", \"kp\"]}}");
    let w = all(Work::search(bench(&p), s.clone(), params(&p.sources(), &s.tune.as_ref().unwrap().values).unwrap()).unwrap());
    let changes = w.changes(w.best().unwrap());
    assert_eq!(changes.iter().map(|c| c.0.name.as_str()).collect::<Vec<_>>(), ["kp"]);
    assert_eq!(w.done(), w.total());
}

#[test]
fn a_search_goes_up_as_well_as_down() {
    let (_dir, p) = project(Template::MotorPid);
    // The best is 6.3, which few of the first settings come near.
    std::fs::write(p.main_file().unwrap(), "#include <Arduino.h>\nfloat a = 1.0; // @tune 0..10 step 0.1\nfloat b = 1.0; // @tune 0..10 step 0.1\n\
        void setup() { Serial.begin(115200); Serial.printf(\"hill:%.3f\\n\", 50 - (a - 6.3) * (a - 6.3) - (b - 2.7) * (b - 2.7)); }\nvoid loop() { delay(10); }\n").unwrap();
    for goal in ["most final hill", "least final 0 - hill"] {
        let s = suite(&format!("{{\"tests\": [{{\"name\": \"a\", \"seconds\": 0.1, \"expect\": [\"always time < 9\"]}}], \"tune\": {{\"goal\": \"{goal}\", \"tries\": 120}}}}"));
        let w = all(Work::search(bench(&p), s, params(&p.sources(), &[]).unwrap()).unwrap());
        let best = &w.tried[w.best().unwrap()];
        assert!(best.goal.unwrap().abs() > 49.7, "{goal}: {best:?}");
    }
}

#[test]
fn a_search_ends_when_there_is_nothing_new_and_says_what_it_needs() {
    let (_dir, p) = project(Template::MotorPid);
    let s = suite("{\"tests\": [{\"name\": \"a\", \"seconds\": 0.2, \"expect\": [\"always time < 9\"]}], \"tune\": {\"goal\": \"least final time\", \"tries\": 50}}");
    let few = crate::tune::find(&p.main_file().unwrap(), "int target = 1; // @tune 0..4");
    let w = all(Work::search(bench(&p), s.clone(), few).unwrap());
    assert_eq!(w.tried.len(), 5);
    assert!(!w.improved(), "equal ones change nothing");
    assert!(Work::search(bench(&p), s.clone(), Vec::new()).err().unwrap().contains("@tune"));
    assert!(Work::search(bench_of(&p), s.clone(), params(&p.sources(), &[]).unwrap()).err().unwrap().contains("real time"));
    assert!(params(&p.sources(), &["kq".into()]).unwrap_err().contains("kq"));
    // Cancelled at once: nothing is kept.
    let mut w = Work::search(bench(&p), s, params(&p.sources(), &[]).unwrap()).unwrap();
    drive(&mut w, 2, &|| true, &|_| {}).unwrap();
    assert!(w.best().is_none());
}

#[test]
fn a_program_that_only_compiles_runs_in_real_time() {
    let _turn = crate::sim::tests::TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, p) = project(Template::MotorPid);
    let plan = crate::sim::plan(&p).unwrap_or_else(|_| panic!("no compiler"));
    for s in &plan.steps {
        assert!(std::process::Command::new(&s.program).args(&s.args).current_dir(&plan.dir).status().unwrap().success());
    }
    let b = Bench { code: Code::Real(plan.program), ..bench_of(&p) };
    let w = all(Work::tests(b, suite("{\"tests\": [{\"name\": \"speed\", \"seconds\": 3, \"expect\": [\"finally rpm in 100..140\", \"once time > 2\"]}]}")));
    assert!(w.tried[0].passed(), "{:?}", w.tried[0]);
}

#[test]
fn what_the_guide_shows_is_right() {
    let guide = include_str!("../../../../docs/tests.md").replace("\r\n", "\n");
    let blocks: Vec<&str> = guide.split("```json\n").skip(1).map(|b| b.split("```").next().unwrap()).collect();
    Suite::from_text(blocks[0]).unwrap();
    let steps = blocks[1].replace("\"do\":", "{\"tests\": [{\"name\": \"a\", \"seconds\": 5, \"expect\": [\"never gpio2\"], \"do\":") + "}]}";
    assert_eq!(Suite::from_text(&steps).unwrap().tests[0].steps.len(), 5);
    let quoted = |l: &str| l.split('`').nth(1).map(str::to_string);
    let rules: Vec<String> = guide.lines().filter(|l| ["| `always", "| `never", "| `once", "| `finally"].iter().any(|w| l.starts_with(w))).filter_map(quoted).collect();
    assert_eq!(rules.len(), 7);
    rules.iter().for_each(|r| { Rule::parse(r).unwrap(); });
    let goals: Vec<String> = guide.lines().filter(|l| l.starts_with("- `most") || l.starts_with("- `least")).filter_map(quoted).collect();
    assert_eq!(goals.len(), 3);
    goals.iter().for_each(|g| { Goal::parse(g).unwrap(); });
}

#[test]
fn a_test_breaks_things_and_sees_what_comes_of_it() {
    let (_dir, p) = project(Template::LineFollower);
    let b = bench(&p);
    let motor = b.circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::DcMotor).map(|p| crate::agent::label(p)).unwrap();
    let test = |what: &str, more: &str| format!("{{\"name\": \"{what}\", \"seconds\": 3, \"overloads_allowed\": true, \"expect\": [\"finally robot.driven > 0.3\"], \"do\": [{{\"at\": 0, \"break\": \"{what}\"{more}}}]}}");
    let run = |t: String| all(Work::tests(b.clone(), suite(&format!("{{\"tests\": [{t}]}}")))).tried[0].passed();
    assert!(run(test("noisy ultrasonic1 1%", "").replace("ultrasonic1", &b.circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::Ultrasonic).map(|p| crate::agent::label(p)).unwrap())));
    assert!(!run(test(&format!("stuck {motor}"), "")), "it turns on the spot");
    assert!(run(test(&format!("stuck {motor}"), ", \"for\": 0.2")), "and drives on when it is well again");
    let wrong = suite(&format!("{{\"tests\": [{}]}}", test("stuck board", "")));
    assert!(super::run::check(&wrong, p.board, &b.circuit, b.scene.as_ref()).unwrap_err().contains("not a motor"));
}

#[test]
fn weak_spots_are_found_and_named() {
    let (_dir, p) = project(Template::MotorPid);
    let b = bench(&p);
    let kinds = super::weak::all(&b.circuit, p.board);
    assert!(b.circuit.wires.iter().all(|w| kinds.iter().any(|m| m.at() == w.id)), "each wire has its turn");
    // Every failure can be written down and read again, for that is how it gets into a test.
    for m in &kinds {
        assert_eq!(Mishap::parse(&m.text(&b.circuit, p.board), &b.circuit, p.board).as_ref(), Ok(m));
    }
    let good = suite(r#"{"tests": [{"name": "Turns", "seconds": 3, "starts": 3, "overloads_allowed": true, "expect": ["finally rpm > 60"]}]}"#);
    let w = all(Work::weak(b.clone(), good).unwrap());
    let f = super::weak::found(&w);
    assert_eq!(f.weak.len() + f.unnoticed.len(), kinds.len());
    assert_eq!(w.done(), w.total(), "each failure once, whatever the test says of starts");
    assert!(f.weak.iter().any(|x| matches!(x.mishap, Mishap::Stuck(_)) && x.broke[0].1 == "finally rpm > 60"), "{f:?}");
    let words: Vec<String> = super::weak::tell(&w).into_iter().map(|l| l.1).collect();
    assert!(words.iter().any(|l| l.starts_with("If ") && l.ends_with(" is stuck:")), "{words:#?}");
    assert!(words.last().unwrap().ends_with("single failures make a test fail."), "{words:#?}");
    let wires: Vec<_> = f.weak.iter().map(|x| &x.what).chain(f.unnoticed.iter().map(|u| &u.1)).filter(|t| t.starts_with("wire")).collect();
    assert!(wires.iter().any(|t| t.contains("motor_driver") && t.contains(" to board.GPIO")), "{wires:#?}");
    // On one thread, as in a browser, it finds the same.
    let mut alone = Alone::new(Work::weak(b.clone(), w.suite.clone()).unwrap());
    while !alone.go(std::time::Duration::from_millis(50)).unwrap() {}
    assert_eq!(super::weak::found(&alone.work), f);
    // A robot that fails when it is whole has nothing to tell.
    let bad = suite(r#"{"tests": [{"name": "Flies", "seconds": 1, "expect": ["finally rpm > 9000"]}]}"#);
    let w = all(Work::weak(b.clone(), bad).unwrap());
    assert_eq!(w.done(), 1);
    assert!(super::weak::tell(&w).last().unwrap().1.contains("before anything breaks"));
    assert!(Work::weak(b, suite(r#"{"tests": []}"#)).is_err());
}

/// Both simulators give a sketch the same pictures, in every format.
#[test]
fn a_camera_gives_its_pictures_to_quick_and_compiled_sketches() {
    let _turn = crate::sim::tests::TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, p) = project(Template::CameraRobot);
    std::fs::write(p.root.join("src/main.cpp"), r#"
#include <Arduino.h>
#include "esp_camera.h"
void show(pixformat_t format) {
  camera_config_t config = {};
  config.pixel_format = format;
  config.frame_size = FRAMESIZE_QQVGA;
  config.jpeg_quality = 12;
  config.fb_count = 1;
  if (esp_camera_init(&config) != ESP_OK) return;
  camera_fb_t *fb = esp_camera_fb_get();
  if (!fb) return;
  unsigned long sum = 0;
  for (size_t i = 0; i < fb->len; i++) sum = (sum * 31 + fb->buf[i]) & 0xffffff;
  Serial.printf("sum%d:%lu,len%d:%u,first%d:%d\n", (int)format, sum, (int)format, (unsigned)fb->len, (int)format, fb->buf[0]);
  esp_camera_fb_return(fb);
  esp_camera_deinit();
}
void setup() {
  Serial.begin(115200);
  show(PIXFORMAT_GRAYSCALE);
  show(PIXFORMAT_RGB565);
  show(PIXFORMAT_RGB888);
  show(PIXFORMAT_JPEG);
}
void loop() { delay(100); }
"#).unwrap();
    let plan = crate::sim::plan(&p).unwrap_or_else(|_| panic!("no compiler"));
    for s in &plan.steps {
        assert!(std::process::Command::new(&s.program).args(&s.args).current_dir(&plan.dir).status().unwrap().success());
    }
    let tests = r#"{"tests": [{"name": "pictures", "seconds": 1, "expect": ["once len3 in 19200..19200", "once len0 in 38400..38400", "once len5 in 57600..57600", "once len4 in 1000..13824", "once first4 in 255..255"]}]}"#;
    let mut printed = Vec::new();
    for code in [None, Some(Code::Real(plan.program))] {
        let mut b = bench(&p);
        if let Some(c) = code {
            b.code = c;
        }
        let w = all(Work::tests(b, suite(tests)));
        assert!(w.tried[0].passed(), "{:?}", w.tried[0]);
        printed.push(w.tried[0].outcomes[0].1.printed.iter().filter(|l| l.starts_with("sum")).cloned().collect::<Vec<_>>());
    }
    assert_eq!(printed[0].len(), 4);
    assert_eq!(printed[0], printed[1]);
}

/// Robots from the builder drive in their world as their first program means them to.
#[test]
fn built_robots_drive() {
    use crate::robot::build;
    let robot = |board: &str, wheels: u8, with: &[&str], rules: &[&str]| {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "robot", Template::Robot, by_id(board).unwrap()).unwrap();
        let mut plan = build::current(&p).unwrap();
        ["distance"].iter().filter(|k| !with.contains(k)).for_each(|k| plan.set(k, 0.).unwrap());
        plan.set("wheels", wheels.into()).unwrap();
        with.iter().for_each(|k| plan.set(k, 1.).unwrap());
        build::apply(&p, &plan).unwrap();
        let rules: Vec<String> = rules.iter().map(|r| format!("{r:?}")).collect();
        let w = all(Work::tests(bench(&p), suite(&format!("{{\"tests\": [{{\"name\": \"drives\", \"seconds\": 30, \"expect\": [{}]}}]}}", rules.join(", ")))));
        assert!(w.tried[0].passed(), "{board}, {wheels} wheels, {with:?}: {:#?}", w.tried[0]);
    };
    // With one narrow sensor it grazes things now and then, but it never stays there.
    let free: &[&str] = &["never robot.touches before 5 s", "finally robot.driven > 5"];
    let line: &[&str] = &["always robot.line < 40", "finally robot.driven > 1"];
    std::thread::scope(|s| {
        s.spawn(|| {
            robot("arduino-uno", 2, &["distance"], free);
            robot("esp32-c3-devkitm-1", 2, &["distance"], free);
            robot("esp32-devkit-v1", 4, &["distance", "looks"], free);
        });
        s.spawn(|| {
            robot("arduino-uno", 2, &["line", "distance"], line);
            robot("esp32-devkit-v1", 4, &["line"], line);
            robot("arduino-mega", 2, &["line", "motion", "encoders"], &["always robot.line < 40", "finally left_steps > 300", "finally right_steps > 300"]);
        });
        s.spawn(|| {
            robot("arduino-uno", 2, &["bumpers"], &["finally robot.driven > 1", "once robot.touches"]);
            robot("arduino-due", 4, &["encoders"], &["finally robot.driven > 0.5", "once left_steps > 100"]);
        });
    });
}
