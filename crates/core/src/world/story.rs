//! A world and a run in it, in words: for the command line and for language models.

use super::edit::{Item, choices, corners, fields};
use super::mechanics::tilt;
use super::place::Placed;
use super::scene::{Scene, Shape, short};
use super::shapes::{Room, Tape};
use crate::circuit::{Circuit, Kind};

/// What the robot did, taken from the frames of a run.
#[derive(Clone, Debug, Default)]
pub struct Story {
    way: Vec<Step>,
}

#[derive(Clone, Debug)]
struct Step {
    at: f64,
    x: f64,
    y: f64,
    heading: f64,
    speed: f64,
    touches: bool,
    slips: bool,
    /// How far the line sensors are from the nearest line, in metres.
    off: Option<f64>,
}

impl Story {
    /// `at` is in seconds since the start.
    pub fn take(&mut self, at: f64, scene: &Scene, circuit: &Circuit, placed: &Placed, lines: &[Tape]) {
        let m = &placed.motion;
        let p = m.robot.at;
        let off = off_line(scene, circuit, placed, lines);
        self.way.push(Step { at, x: p.x, y: p.y, heading: tilt(m.robot.turn).2.to_degrees(), speed: m.speed.0, touches: m.touches, slips: m.slips.contains(&true), off });
    }

    /// The stretches of time in which something is so, such as "1.2 to 3.4 s".
    fn when(&self, is: impl Fn(&Step) -> bool) -> Vec<String> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for s in self.way.iter().filter(|s| is(s)) {
            match out.last_mut() {
                // Short gaps are no end, such as a wheel that jumps.
                Some(l) if s.at - l.1 < 0.25 => l.1 = s.at,
                _ => out.push((s.at, s.at)),
            }
        }
        out.iter().map(|(a, b)| if b - a < 0.1 { format!("{a:.1} s") } else { format!("{a:.1} to {b:.1} s") }).collect()
    }

    pub fn tell(&self) -> Vec<String> {
        let (Some(first), Some(last)) = (self.way.first(), self.way.last()) else { return Vec::new() };
        let place = |s: &Step| format!("({:.0}, {:.0}) heading {:.0}°", s.x * 1000., s.y * 1000., s.heading + 0.);
        let long: f64 = self.way.windows(2).map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y)).sum();
        let turned: f64 = self.way.windows(2).map(|w| (w[1].heading - w[0].heading + 180.).rem_euclid(360.) - 180.).sum();
        let top = self.way.iter().map(|s| s.speed).fold(0., |a: f64, s| if s.abs() > a.abs() { s } else { a });
        let mut out = vec![if long < 0.005 && turned.abs() < 1. {
            format!("The robot stood still at {}.", place(first))
        } else {
            format!("The robot drove {long:.2} m from {} to {}, turning {:.0}° in all (left is positive). Its top speed was {top:.2} m/s.", place(first), place(last), turned + 0.)
        }];
        let mut say = |what: &str, when: Vec<String>| if !when.is_empty() {
            let more = when.len().saturating_sub(6);
            out.push(format!("{what} {}{}.", when[..when.len().min(6)].join(", "), if more > 0 { format!(" and {more} more times") } else { String::new() }));
        };
        say("Its body touched something at", self.when(|s| s.touches));
        say("Its wheels slipped at", self.when(|s| s.slips));
        let off: Vec<f64> = self.way.iter().filter_map(|s| s.off).collect();
        if !off.is_empty() {
            let most = off.iter().copied().fold(0., f64::max);
            out.push(format!("Its line sensors were {:.0} mm from the middle of the nearest line on average, and at most {:.0} mm.", off.iter().sum::<f64>() / off.len() as f64 * 1000., most * 1000.));
        }
        if long >= 0.005 && last.at > first.at {
            // The way itself, at a dozen moments.
            let step = ((last.at - first.at) / 12.).max(0.5);
            let mut next = first.at;
            let mut way = Vec::new();
            for s in &self.way {
                if s.at >= next {
                    way.push(format!("{:.1} s {}", s.at, place(s)));
                    next += step;
                }
            }
            out.push(format!("Its way in mm: {}.", way.join("; ")));
        }
        out
    }
}

fn plain(v: f64) -> String {
    ((v * 100.).round() / 100. + 0.).to_string()
}

/// The numbers of something, such as "x=100, y=20".
fn numbers(s: &Scene, item: Option<Item>) -> String {
    let all = fields(s, item).into_iter().map(|f| format!("{}={}", f.key, plain(f.value)));
    all.chain(choices(s, item).into_iter().map(|c| format!("{}={}", c.key, u8::from(c.on)))).collect::<Vec<_>>().join(", ")
}

/// The name of something for people and models: robot, thing3, or its part of the circuit.
pub fn name(item: Item, part: &dyn Fn(u32) -> String) -> String {
    match item {
        Item::Robot => "robot".into(),
        Item::Thing(id) | Item::Point(id, _) => format!("thing{id}"),
        Item::Wheel(p) | Item::Mount(p) => part(p),
    }
}

/// The whole scene, one line for each thing.
pub fn describe(s: &Scene, circuit: &Circuit, part: &dyn Fn(u32) -> String) -> Vec<String> {
    let mut out = vec![format!("floor: {}", numbers(s, None)), format!("robot: {}", numbers(s, Some(Item::Robot)))];
    for w in &s.robot.wheels {
        out.push(format!("  wheel on {}: {}", part(w.part), numbers(s, Some(Item::Wheel(w.part)))));
    }
    let start = Placed::start(s, circuit);
    for m in &s.robot.mounts {
        let kind = circuit.part(m.part).map(|p| p.kind);
        let on = m.on.map_or(String::new(), |o| format!(", turns with {}", part(o)));
        let says = kind.and_then(|k| start.says(m.part, k)).map_or(String::new(), |t| format!("; at the start it notices: {t}"));
        out.push(format!("  {} ({}): {}{on}{says}", part(m.part), kind.map_or("gone", short), numbers(s, Some(Item::Mount(m.part)))));
    }
    for t in &s.things {
        let mut line = format!("thing{} ({}): {}", t.id, t.shape.name().to_lowercase(), numbers(s, Some(Item::Thing(t.id))));
        if let Shape::Line { points, .. } = &t.shape {
            let shown = corners(s, t.id).iter().take(24).map(|p| format!("({:.0}, {:.0})", p[0], p[1])).collect::<Vec<_>>().join(" ");
            line += &format!(", through {shown}{}", if points.len() > 24 { format!(" and {} more points", points.len() - 24) } else { String::new() });
        }
        out.push(line);
    }
    out
}

fn eyes<'a>(scene: &'a Scene, circuit: &'a Circuit) -> impl Iterator<Item = u32> + 'a {
    let is = move |m: &u32, camera: bool| circuit.part(*m).is_some_and(|p| if camera { p.kind == Kind::Camera } else { matches!(p.kind, Kind::LineSensor | Kind::LineArray) });
    let parts = move || scene.robot.mounts.iter().map(|m| m.part);
    // A robot without them may follow the line with its camera.
    let camera = !parts().any(|m| is(&m, false));
    parts().filter(move |m| is(m, camera))
}

/// Whether the robot has sensors for a line.
pub fn follows(scene: &Scene, circuit: &Circuit) -> bool {
    eyes(scene, circuit).next().is_some()
}

/// How far the middle of the robot's line sensors, or else its camera, is from the nearest line, in metres.
pub fn off_line(scene: &Scene, circuit: &Circuit, placed: &Placed, lines: &[Tape]) -> Option<f64> {
    let eyes: Vec<_> = eyes(scene, circuit).map(|e| placed.motion.robot.then(&super::place::mount(scene, e, &placed.servos)).at).collect();
    let n = eyes.len() as f64;
    let eye = eyes.iter().fold((0., 0.), |a, e| (a.0 + e.x / n, a.1 + e.y / n));
    (!eyes.is_empty() && !lines.is_empty()).then(|| lines.iter().map(|l| l.away(eye.0, eye.1)).fold(f64::MAX, f64::min))
}

/// The lines on a floor, for [`Story::take`].
pub fn lines(s: &Scene) -> Vec<Tape> {
    // What is brighter than the floor is no line for a sensor that looks for dark.
    let room = Room::new(s);
    room.tapes.into_iter().filter(|t| t.reflection < room.reflection - 0.2).collect()
}
