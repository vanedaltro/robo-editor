//! The real robot in the world: where it is, from what its program prints.
//!
//! It says so itself with `x`, `y` and `heading`, or its wheels do, as `left_steps` and
//! `right_steps` or as `left_rpm` and `right_rpm`. Wheels only know how far they rolled, so a
//! robot that slips ends up somewhere else than its picture.

use super::math::{Pose, V3};
use super::mechanics::{Mechanics, Rover};
use super::place::Placed;
use super::scene::Scene;
use crate::circuit::Circuit;
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Place,
    Steps,
    Speed,
}

impl Source {
    pub fn title(self) -> &'static str {
        match self {
            Source::Place => "place from the robot's program",
            Source::Steps => "place from the encoders",
            Source::Speed => "place from the wheels' speed",
        }
    }
}

/// What to print, for someone whose robot does not tell yet.
pub const HELP: &str = "Let the robot print left_steps:120,right_steps:118 (encoders), left_rpm:60,right_rpm:58, or x:300,y:200,heading:90 in millimetres and degrees.";

/// A pause in what the robot says that is longer than this is not driven through.
const GAP: f64 = 0.5;

#[derive(Clone, Debug)]
pub struct Twin {
    pub source: Option<Source>,
    /// In metres and radians.
    at: (f64, f64),
    heading: f64,
    /// When the wheels were last heard, and their steps.
    last: Option<(f64, f64, f64)>,
}

/// Metres that each wheel rolls in a turn, how far apart they are, and the steps of a turn.
fn wheels(scene: &Scene, circuit: &Circuit) -> Option<([f64; 2], f64, [f64; 2])> {
    let side = |left: bool| {
        let all: Vec<_> = scene.robot.wheels.iter().filter(|w| (w.at[1] > 0.) == left).collect();
        let first = all.first()?;
        let mean = all.iter().map(|w| w.at[1]).sum::<f64>() / all.len() as f64;
        let steps = circuit.part(first.part).and_then(|p| p.dials().into_iter().find(|d| d.0.label == "Steps per turn")).map_or(330., |d| d.1);
        Some((first.diameter / 1000. * TAU / 2., mean / 1000., steps))
    };
    let (l, r) = (side(true)?, side(false)?);
    Some(([l.0, r.0], l.1 - r.1, [l.2, r.2]))
}

impl Twin {
    pub fn new(scene: &Scene) -> Self {
        let r = &scene.robot;
        Self { source: None, at: (r.at[0] / 1000., r.at[1] / 1000.), heading: r.heading.to_radians(), last: None }
    }

    /// The real robot was put somewhere, or stands there. Metres and radians.
    pub fn put(&mut self, x: f64, y: f64, heading: f64) {
        (self.at, self.heading) = ((x, y), heading);
    }

    /// Stands where `start` does, and goes on counting from the steps it has heard.
    pub fn start_again(&mut self, start: &Twin) {
        self.put(start.at.0, start.at.1, start.heading);
    }

    /// Takes the values of one line that came after `seconds`. Returns whether they told where
    /// the robot is.
    pub fn hear(&mut self, seconds: f64, values: &[(String, f64)], scene: &Scene, circuit: &Circuit) -> bool {
        let get = |names: [&str; 2]| values.iter().find(|v| names.iter().any(|n| v.0.eq_ignore_ascii_case(n))).map(|v| v.1).filter(|v| v.is_finite());
        if let (Some(x), Some(y)) = (get(["x", "pos_x"]), get(["y", "pos_y"])) {
            self.at = (x / 1000., y / 1000.);
            self.heading = get(["heading", "theta"]).map_or(self.heading, f64::to_radians);
            (self.source, self.last) = (Some(Source::Place), None);
            return true;
        }
        // Wheels that also speak would move it away from where it says it is.
        if self.source == Some(Source::Place) {
            return false;
        }
        let Some((roll, apart, steps)) = wheels(scene, circuit) else { return false };
        let pair = |l, r| get(l).zip(get(r));
        if let Some((l, r)) = pair(["left_steps", "steps_left"], ["right_steps", "steps_right"]) {
            // A board that starts again counts from zero.
            let turns = |now: f64, before: f64, side: usize| (now - before) / steps[side];
            let rolled = self.last.filter(|_| self.source == Some(Source::Steps)).map(|(_, a, b)| [turns(l, a, 0), turns(r, b, 1)]);
            let again = l == 0. && r == 0.;
            if let Some(t) = rolled.filter(|t| !again && t.iter().all(|t| t.abs() < 20.)) {
                self.roll(t[0] * roll[0], t[1] * roll[1], apart);
            }
            (self.source, self.last) = (Some(Source::Steps), Some((seconds, l, r)));
            return true;
        }
        if self.source == Some(Source::Steps) {
            return false;
        }
        if let Some((l, r)) = pair(["left_rpm", "rpm_left"], ["right_rpm", "rpm_right"]) {
            if let Some((t, a, b)) = self.last.filter(|l| (0. ..GAP).contains(&(seconds - l.0))) {
                let minutes = (seconds - t) / 60.;
                self.roll((l + a) / 2. * minutes * roll[0], (r + b) / 2. * minutes * roll[1], apart);
            }
            (self.source, self.last) = (Some(Source::Speed), Some((seconds, l, r)));
            return true;
        }
        false
    }

    /// Along the arc that both wheels draw together.
    fn roll(&mut self, left: f64, right: f64, apart: f64) {
        let (way, turn) = ((left + right) / 2., (right - left) / apart);
        // The straight line between the ends of the arc.
        let half = turn / 2.;
        let chord = if half.abs() < 1e-9 { way } else { way * half.sin() / half };
        let (s, c) = (self.heading + half).sin_cos();
        self.at = (self.at.0 + chord * c, self.at.1 + chord * s);
        self.heading += turn;
    }

    /// The robot as it stands there, with what its sensors would notice in this world.
    pub fn placed(&self, scene: &Scene, circuit: &Circuit) -> Placed {
        let mut rover = Rover::new(scene);
        rover.put(self.at.0, self.at.1, self.heading);
        Placed::seen(scene, circuit, rover.motion())
    }
}

/// How far two robots are apart on the floor, in metres.
pub fn apart(a: &Pose, b: &Pose) -> f64 {
    let d: V3 = a.at - b.at;
    d.x.hypot(d.y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::Template;
    use crate::telemetry::parse;
    use crate::world::mechanics::Drive;

    fn robot() -> (Scene, Circuit) {
        let c = Circuit::starter(Template::LineFollower, by_id("esp32-devkit-v1").unwrap());
        let mut s = Scene::of(&c);
        (s.robot.at, s.robot.heading) = ([500., 400.], 0.);
        (s, c)
    }

    #[test]
    fn wheels_that_turn_move_it_like_the_simulated_robot() {
        let (s, c) = robot();
        let (roll, apart, steps) = wheels(&s, &c).unwrap();
        let mut t = Twin::new(&s);
        // One turn of both wheels goes straight on.
        assert!(t.hear(0., &parse("left_steps:100,right_steps:50"), &s, &c));
        assert_eq!(t.at, (0.5, 0.4), "the first line only says where counting begins");
        t.hear(0.1, &parse(&format!("left_steps:{},right_steps:{}", 100. + steps[0], 50. + steps[1])), &s, &c);
        assert!((t.at.0 - 0.5 - roll[0]).abs() < 1e-3 && (t.at.1 - 0.4).abs() < 1e-9, "{t:?}");
        // Only the right one: it turns left about the other.
        let before = t.at;
        t.hear(0.2, &parse(&format!("left_steps:{},right_steps:{}", 100. + steps[0], 50. + 2. * steps[1])), &s, &c);
        assert!((t.heading - roll[1] / apart).abs() < 0.01, "{t:?}");
        let left = |at: (f64, f64), h: f64| (at.0 - h.sin() * apart / 2., at.1 + h.cos() * apart / 2.);
        let (a, b) = (left(before, 0.), left(t.at, t.heading));
        assert!((a.0 - b.0).hypot(a.1 - b.1) < 1e-9, "the left wheel stays: {a:?} {b:?}");
        // After a restart of the board it stays where it is.
        let at = t.at;
        t.hear(0.3, &parse("left_steps:0,right_steps:0"), &s, &c);
        assert_eq!(t.at, at);
    }

    #[test]
    fn it_takes_the_best_source_and_nothing_else() {
        let (s, c) = robot();
        let mut t = Twin::new(&s);
        assert!(!t.hear(0., &parse("line:12,distance:300"), &s, &c));
        for i in 0..=10 {
            assert!(t.hear(i as f64 * 0.1, &parse("left_rpm:60,right_rpm:60"), &s, &c));
        }
        let roll = wheels(&s, &c).unwrap().0[0];
        assert!((t.at.0 - 0.5 - roll).abs() < 1e-6, "one second at 60 rpm is one turn: {t:?}");
        t.hear(9., &parse("left_rpm:60,right_rpm:60"), &s, &c);
        assert!((t.at.0 - 0.5 - roll).abs() < 1e-6, "not driven through a pause");
        assert!(t.hear(9.1, &parse("x:300,y:200,heading:90"), &s, &c));
        assert!(!t.hear(9.2, &parse("left_rpm:60,right_rpm:60"), &s, &c));
        let p = t.placed(&s, &c).motion.robot;
        assert!((p.at.x - 0.3).abs() < 1e-9 && (p.at.y - 0.2).abs() < 1e-9);
        let front = p.point(super::super::math::v3(1., 0., 0.));
        assert!((front.y - 1.2).abs() < 1e-6, "{front:?}");
    }

    #[test]
    fn it_ends_where_the_simulated_robot_drove() {
        let (s, c) = robot();
        let (mut rover, mut t) = (Rover::new(&s), Twin::new(&s));
        let steps = wheels(&s, &c).unwrap().2;
        let side = |left: bool| s.robot.wheels.iter().position(|w| (w.at[1] > 0.) == left).unwrap();
        let mut trail = Vec::new();
        for i in 0..4000 {
            // A slow slalom, and at every tenth step a line from whole encoder steps.
            let bend = (i as f64 / 600.).sin() * 0.8;
            let drives: Vec<_> = s.robot.wheels.iter().map(|w| {
                let forward = 4. + if w.at[1] > 0. { -bend } else { bend };
                (w.part, Drive::Speed(if w.reversed { -forward } else { forward }))
            }).collect();
            let m = rover.step(&drives, 1e-3);
            let count = |left: bool| {
                let (w, n) = (side(left), if left { steps[0] } else { steps[1] });
                (m.shafts[w].angle * if s.robot.wheels[w].reversed { -1. } else { 1. } / TAU * n).floor()
            };
            if i % 10 == 0 {
                t.hear(i as f64 * 1e-3, &parse(&format!("left_steps:{},right_steps:{}", count(true), count(false))), &s, &c);
                trail.push(t.at);
            }
        }
        let (real, made) = (rover.motion().robot, t.placed(&s, &c).motion.robot);
        let way = trail.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum::<f64>();
        assert!(way > 0.3, "it drove {way} m");
        assert!(apart(&real, &made) < 0.02 * way, "{} of {way} m: {real:?} {made:?}", apart(&real, &made));
        if let Ok(dir) = std::env::var("SOLDER_PICTURES") {
            use crate::world::draw::{Camera, DARK, Mesh};
            let mut m = Mesh::of(&s, &c, Some(&Placed::start(&s, &c)), None, &[], &DARK);
            m.twin(&s, &c, &t.placed(&s, &c), &trail, &DARK);
            std::fs::write(format!("{dir}/twin.rgba"), m.picture(&Camera::over(&s), &DARK, (900, 600), 2)).unwrap();
        }
    }
}
