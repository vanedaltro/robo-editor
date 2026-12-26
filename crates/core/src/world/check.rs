//! Mistakes in a scene that keep a robot from doing what its owner expects.

use super::mechanics::{Mechanics, Rover};
use super::scene::{Scene, Shape, drives, senses};
use super::shapes::Room;
use crate::circuit::{Circuit, Kind};

pub fn check(scene: &Scene, circuit: &Circuit) -> Vec<String> {
    let mut out = Vec::new();
    let r = &scene.robot;
    let name = |id: u32| circuit.part(id).map_or("part", |p| p.kind.spec().name);
    let gone: Vec<u32> = r.wheels.iter().map(|w| w.part).filter(|p| !circuit.part(*p).is_some_and(|p| drives(p.kind)))
        .chain(r.mounts.iter().map(|m| m.part).filter(|p| !circuit.part(*p).is_some_and(|p| senses(p.kind)))).collect();
    if !gone.is_empty() {
        out.push(format!("{} on the robot {} no longer in the circuit.", if gone.len() == 1 { "One part".into() } else { format!("{} parts", gone.len()) }, if gone.len() == 1 { "is" } else { "are" }));
    }
    if r.wheels.is_empty() {
        out.push(if circuit.parts.iter().any(|p| drives(p.kind)) {
            "The robot has no wheels. Add one for each motor of the circuit.".into()
        } else {
            "The robot cannot move, because the circuit has no motor.".into()
        });
    }
    if let [w] = &r.wheels[..] {
        out.push(format!("With one wheel, on the {}, the robot only goes in a circle.", name(w.part)));
    }
    for m in &r.mounts {
        let above = m.at[2];
        if matches!(circuit.part(m.part).map(|p| p.kind), Some(Kind::LineSensor | Kind::LineArray)) && !(0.5..=15.).contains(&above) {
            out.push(format!("The {} is {above:.0} mm above the floor. It sees lines from about 3 to 10 mm.", name(m.part)));
        }
    }
    let room = Room::new(scene);
    let (x, y) = (r.at[0] * 1e-3, r.at[1] * 1e-3);
    if !(0. ..=room.size.0).contains(&x) || !(0. ..=room.size.1).contains(&y) {
        out.push("The robot starts outside the floor.".into());
    } else if let Some(s) = room.solids.iter().find(|s| s.id != 0 && s.top(x, y).is_some() && !matches!(scene.thing(s.id).map(|t| &t.shape), Some(Shape::Ramp { .. }))) {
        out.push(format!("The robot starts inside a {}.", scene.thing(s.id).map_or("thing", |t| t.shape.name()).to_lowercase()));
    }
    // Its body or a wheel may still be in something.
    if out.is_empty() && Rover::new(scene).step(&[], 1e-3).touches {
        out.push("The robot touches something at its start.".into());
    }
    out
}
