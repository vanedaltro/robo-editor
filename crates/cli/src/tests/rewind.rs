//! Going back in a simulation. All need a C++ compiler, as the simulator does.

use super::*;

const COUNTER: &str = "#include <Arduino.h>\nint count; float half = 0.5;\nvoid setup() { Serial.begin(115200); pinMode(4, OUTPUT); }\n\
    void loop() { count++; half = count / 2.0; digitalWrite(4, count % 2); Serial.printf(\"count:%d\\n\", count); delay(50); }\n";

fn count(b: &Bench) -> Option<f64> {
    b.app.rewind.values().iter().find(|v| v.0 == "count").map(|v| v.1)
}

/// The variable in a frame, past or present.
fn counted(a: &App) -> f64 {
    a.frame.as_ref().and_then(|f| f.values.iter().find(|v| &*v.0 == "count")).map_or(0., |v| v.1)
}

fn running() -> Bench {
    let mut b = Bench::with_sketch(COUNTER);
    b.key(KeySymbol::Function(5));
    b.wait(90, |a| counted(a) > 40.);
    b
}

fn row<'a>(screen: &'a str, text: &str) -> &'a str {
    screen.lines().find(|l| l.contains(text)).unwrap_or_else(|| panic!("no {text} on screen:\n{screen}"))
}

#[test]
fn without_a_simulation_there_is_nothing_to_go_back_to() {
    let mut b = Bench::new();
    b.alt('z');
    assert!(b.app.status.as_ref().unwrap().0.starts_with("F5 starts a simulation"));
    assert!(!b.screen().contains("Rewind"));
}

#[test]
fn the_arrows_go_back_and_the_simulation_runs_on() {
    let mut b = running();
    assert!(b.screen().contains("Alt+Z Rewind"), "{}", b.screen());
    b.alt('z');
    assert_eq!(b.session.focused_key(), Some(view::TIME));
    assert!(b.app.rewind.back.is_none(), "going to the bar changes nothing yet");
    b.input(press_with(KeySymbol::Left, Modifiers::SHIFT));
    let (then, shown) = (b.app.rewind.back.unwrap(), counted(&b.app));
    assert!(row(&b.screen(), "Looking back").contains(&format!("{then:.2} of")), "{}", b.screen());
    // The moment stays on screen while the tape goes on.
    b.wait(20, |a| a.rewind.tape.span().unwrap().1 > then + 2.);
    assert_eq!((b.app.rewind.back, counted(&b.app), count(&b)), (Some(then), shown, Some(shown)));
    assert!(b.app.present().unwrap().values[0].1 > shown + 5.);

    // The variables take the place of the sliders, and the plot ends at that moment.
    b.app.panel = Panel::Tune;
    b.app.show(&mut b.session).unwrap();
    let screen = b.screen();
    assert!(screen.contains(&format!("half {} ", shown / 2.)) && screen.contains(&format!("count {shown} ")) && screen.contains("Values"), "{screen}");
    b.app.panel = Panel::Plot;
    b.app.show(&mut b.session).unwrap();
    b.screen();

    // One moment at a time, to where the variable was another.
    for _ in 0..20 {
        b.key(KeySymbol::Left);
    }
    assert!(counted(&b.app) < shown && b.app.rewind.back.unwrap() < then);
    b.key(KeySymbol::Home);
    assert!(counted(&b.app) <= 2., "{:?}", count(&b));
    if count(&b).is_none() {
        b.app.panel = Panel::Tune;
        b.app.show(&mut b.session).unwrap();
        assert!(b.screen().contains("had not started yet"), "{}", b.screen());
    }
    b.keys("n");
    assert!(b.app.rewind.back.is_none() && counted(&b.app) > shown);
    let now = counted(&b.app);
    b.wait(20, |a| counted(a) > now);
    // On from the last moment is the present too.
    b.key(KeySymbol::Left);
    assert!(b.app.rewind.back.is_some());
    b.key(KeySymbol::End);
    assert!(b.app.rewind.back.is_none());
    // Escape leaves the bar, but not the moment.
    b.key(KeySymbol::Home);
    b.key(KeySymbol::Escape);
    assert!(b.app.rewind.back.is_some() && b.session.focused_key() != Some(view::TIME));
}

#[test]
fn a_simulation_that_ended_can_still_be_looked_at() {
    let mut b = running();
    b.alt('z');
    b.key(KeySymbol::Home);
    b.key(KeySymbol::Function(5));
    assert!(b.app.link.is_none() && b.app.frame.is_none() && b.app.rewind.back.is_none());
    b.key(KeySymbol::End);
    let last = b.app.rewind.tape.span().unwrap().1;
    assert_eq!(b.app.rewind.back, Some(last), "nothing runs, so the last moment is a past one");
    assert!(counted(&b.app) > 40. && !b.app.pins.is_empty());
    b.key(KeySymbol::Right);
    assert_eq!(b.app.rewind.back, Some(last));
    b.keys("n");
    assert!(b.app.rewind.back.is_none() && b.app.frame.is_none() && b.app.pins.is_empty());
    // The mouse, on the line and at its end.
    b.click("━━━━━━━━━━");
    let early = b.app.rewind.back.unwrap();
    assert!(early < last / 4., "{early} of {last}");
    // Another run begins without a past, and the keys are back in the code.
    b.key(KeySymbol::Function(5));
    b.wait(90, |a| a.link.is_some());
    assert!(b.app.rewind.back.is_none() && b.session.focused_key() != Some(view::TIME));
    b.wait(30, |a| counted(a) > 5.);
    assert!(b.app.rewind.tape.span().unwrap().0 < 1.5);
}

#[test]
fn the_robot_goes_back_to_where_it_was() {
    let mut b = Bench::sized(Template::LineFollower, 80, 24);
    b.alt('w');
    b.key(KeySymbol::Function(5));
    let at = |a: &App| a.frame.as_ref().and_then(|f| f.place.as_ref()).map(|p| (p.motion.robot.at.x, p.motion.robot.at.y));
    b.wait(90, |a| at(a).is_some());
    let start = at(&b.app).unwrap();
    let away = move |a: &App| at(a).map_or(0., |p| (p.0 - start.0).hypot(p.1 - start.1));
    b.wait(60, |a| away(a) > 0.2);
    let way = b.app.arena.trail.len();
    b.alt('z');
    b.key(KeySymbol::Home);
    assert!(away(&b.app) < 0.02 && b.app.arena.trail.len() < way / 2);
    let screen = b.screen();
    // A narrow terminal has the line and the time, and all tabs.
    assert!(screen.contains("of ") && screen.contains("Values") && screen.contains("Ask") && screen.contains("m/s"), "{screen}");
    b.keys("n");
    assert!(away(&b.app) > 0.15 && b.app.arena.trail.len() >= way);
}
