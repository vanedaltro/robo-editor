//! What the sensors on the robot notice of the room.

use super::math::{Pose, Quat, V3, v3};
use super::mechanics::tilt;
use super::shapes::Room;
use crate::circuit::Kind;
use crate::own::verilog::Feel;

/// What a sensor takes from its surroundings, in place of what is set by hand.
#[derive(Clone, Debug, PartialEq)]
pub enum Sense {
    /// Values for the part's dials, by their place in `Part::dials`.
    Dials(Vec<(usize, f64)>),
    /// How dark the ground is under each of eight sensors, 0 to 1.
    Dark([f64; 8]),
    /// Something presses the button.
    Held(bool),
}

/// Where a distance sensor looks, and what it found, for the drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub part: u32,
    pub from: V3,
    pub to: V3,
    /// Something is there.
    pub hit: bool,
}

/// The farthest that a HC-SR04 hears, in metres, and half the angle of its beam.
const EAR: f64 = 4.;
const BEAM: f64 = 15.;
/// A surface that is turned further away than this sends the sound elsewhere.
const SLANT: f64 = 40.;

/// What a sensor at this pose notices. `spin` is the robot's, in radians a second to the left,
/// and `carrier` the robot's own pose.
pub fn sense(kind: Kind, room: &Room, part: u32, at: &Pose, carrier: &Pose, spin: f64) -> (Option<Sense>, Option<Ray>) {
    let ahead = at.turn.turn(v3(1., 0., 0.));
    let toward = |left: f64, up: f64| at.turn.then(Quat::about(V3::UP, left.to_radians())).then(Quat::about(v3(0., 1., 0.), -up.to_radians())).turn(v3(1., 0., 0.));
    match kind {
        Kind::Ultrasonic => {
            // The nearest surface in the beam that sends the sound back.
            let mut best: Option<(f64, V3)> = None;
            for i in -3..=3 {
                for up in [-0.6, 0., 0.6] {
                    let way = toward(i as f64 / 3. * BEAM, up * BEAM);
                    let Some(h) = room.look(at.at, way, EAR) else { continue };
                    if -h.normal.dot(way) > SLANT.to_radians().cos() && best.is_none_or(|b| h.away < b.0) {
                        best = Some((h.away, way));
                    }
                }
            }
            let (away, way) = best.unwrap_or((EAR, ahead));
            // Without an echo, the beam still ends where something is.
            let ends = if best.is_some() { away } else { room.look(at.at, way, EAR).map_or(EAR, |h| h.away) };
            let ray = Ray { part, from: at.at, to: at.at + way * ends, hit: best.is_some() };
            (Some(Sense::Dials(vec![(0, away * 100.)])), Some(ray))
        }
        Kind::LaserSensor => {
            // It takes the light of its whole cone together; most comes from the middle.
            const FAR: f64 = 2.5;
            let rays = [(0., 0., 4.), (8., 0., 1.), (-8., 0., 1.), (0., 8., 1.), (0., -8., 1.)];
            let (mut sum, mut light, mut weight) = (0., 0., 0.);
            for (left, up, w) in rays {
                if let Some(h) = room.look(at.at, toward(left, up), FAR) {
                    // What is near sends back more, and what the light only grazes less.
                    let w = w * -h.normal.dot(toward(left, up)) * h.reflection.max(0.02) / (h.away * h.away).max(1e-4);
                    (sum, light, weight) = (sum + w * h.away, light + w * h.reflection, weight + w);
                }
            }
            let (away, shade) = if weight > 0. { (sum / weight, light / weight) } else { (FAR, 0.03) };
            let ray = Ray { part, from: at.at, to: at.at + ahead * away, hit: weight > 0. };
            (Some(Sense::Dials(vec![(0, away * 1000.), (1, shade * 100.)])), Some(ray))
        }
        Kind::LineSensor => (Some(Sense::Dials(vec![(0, below(room, at, 0.) * 100.)])), None),
        Kind::LineArray => {
            // Sensor 1 is on the left, seen from behind.
            let dark = std::array::from_fn(|i| 1. - below(room, at, (3.5 - i as f64) * 9.525e-3));
            // White paper reflects 85 % and black tape 5 %.
            (Some(Sense::Dark(dark.map(|d: f64| ((d - 0.15) / 0.8).clamp(0., 1.)))), None)
        }
        Kind::MotionSensor => {
            // The chip's own pitch is about y, so its nose goes down with it.
            let (pitch, roll, _) = tilt(at.turn);
            let up = carrier.turn.turn(V3::UP).z;
            (Some(Sense::Dials(vec![(0, -pitch.to_degrees()), (1, roll.to_degrees()), (2, (spin * up).to_degrees())])), None)
        }
        Kind::Own(own) => {
            let mut ray = None;
            let dials: Vec<(usize, f64)> = own.feels().into_iter().map(|(feel, dial)| (dial, match feel {
                Feel::Brightness => bright(room, at),
                Feel::Distance => {
                    let hit = room.look(at.at, ahead, EAR);
                    let away = hit.map_or(EAR, |h| h.away);
                    ray = Some(Ray { part, from: at.at, to: at.at + ahead * away, hit: hit.is_some() });
                    away * 100.
                }
            })).collect();
            ((!dials.is_empty()).then_some(Sense::Dials(dials)), ray)
        }
        Kind::LightSensor => (Some(Sense::Dials(vec![(0, bright(room, at))])), None),
        Kind::Button => {
            // The button sticks out 5 mm.
            let hit = room.look(at.at - ahead * 0.01, ahead, 0.015).is_some();
            (Some(Sense::Held(hit)), Some(Ray { part, from: at.at, to: at.at + ahead * 0.005, hit }))
        }
        _ => (None, None),
    }
}

/// The light at a place, in per cent.
fn bright(room: &Room, at: &Pose) -> f64 {
    // Some light is everywhere.
    let mut light = 0.1;
    for l in &room.lamps {
        let to = l.at - at.at;
        let away = to.length();
        if to.z > 0. && away > 1e-6 && room.look(at.at, to.unit(), away).is_none_or(|h| h.away >= away) {
            // As bright as given right below the lamp, and weaker with the square of the way.
            light += l.light * (l.at.z / away).powi(3);
        }
    }
    light.min(1.) * 100.
}

/// How much light comes back from the ground below a line sensor, at this place to its left.
fn below(room: &Room, at: &Pose, left: f64) -> f64 {
    let from = at.point(v3(0., left, 0.));
    let down = at.turn.turn(v3(0., 0., -1.));
    let Some(h) = room.look(from, down, 0.05) else { return 0. };
    let p = from + down * h.away;
    let light = if p.z < 1e-3 { room.shade(p.x, p.y, 6e-3) } else { h.reflection };
    // Too far from the ground, it sees less.
    light * (1. - ((h.away - 0.01) / 0.03).clamp(0., 1.))
}
