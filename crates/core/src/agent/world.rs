//! The robot's world for a model: reading it, and changing it in steps.

use super::circuit::{find_part, label};
use super::{Change, Session, files, listed};
use crate::circuit::Circuit;
use crate::world::check::check;
use crate::world::edit::{Item, set};
use crate::world::scene::{Scene, Shape, drives, senses};
use crate::world::story;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::Path;

const ABOUT: &str = "Millimetres and degrees. The floor goes from (0, 0) to its width along x and its depth along y; angles go to the left from x. Parts of the robot count from the point between its wheels: x ahead, y to the left, z above the floor.";

/// The world as it is on disk, and its text.
pub fn current(s: &Session) -> Result<Option<(Scene, String)>> {
    let Some(text) = files::current(s, Path::new(Scene::FILE))? else { return Ok(None) };
    let scene = Scene::from_text(&text).map_err(|e| anyhow!(e))?;
    Ok(Some((scene, text)))
}

fn told(scene: &Scene, circuit: &Circuit) -> String {
    let part = |id: u32| circuit.part(id).map_or_else(|| format!("part {id}, which is gone"), label);
    let wrong: Vec<String> = check(scene, circuit).into_iter().map(|w| format!("[warning] {w}")).collect();
    format!("{ABOUT}\n{}\n{}", story::describe(scene, circuit, &part).join("\n"), listed(&wrong, "Nothing looks wrong."))
}

pub fn read(s: &mut Session, _: &Value) -> Result<String> {
    let circuit = s.circuit()?;
    Ok(match current(s)? {
        Some((mut scene, _)) => {
            scene.drop_missing(&circuit);
            scene.adopt(&circuit);
            told(&scene, &circuit)
        }
        None => "This project has no world. change_world makes one, with a wheel for each motor and a place for each sensor of the circuit.".into(),
    })
}

pub fn change_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "required": ["steps"], "properties": {
        "steps": {"type": "array", "minItems": 1, "maxItems": 100, "items": {"type": "object", "additionalProperties": false, "required": ["do"], "properties": {
            "do": {"type": "string", "enum": ["add", "set", "remove", "clear"], "description": "clear removes all things, but not the robot"},
            "shape": {"type": "string", "enum": ["wall", "box", "post", "line", "ramp", "lamp"], "description": "For add. A ramp goes up along its own x. A line is tape on the floor. A lamp shines for light sensors"},
            "item": {"type": "string", "description": "For set and remove: floor, robot, thing3, or a motor or sensor of the circuit such as servo4"},
            "points": {"type": "array", "minItems": 2, "maxItems": 300, "items": {"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}}, "description": "For a line: places [x, y] on the floor. For a wall: its two ends"},
            "on": {"type": "string", "description": "For set of a sensor: the servo that it sits on and turns with, or robot"},
            "values": {"type": "object", "additionalProperties": {"type": "number"}, "description": "Numbers by their names in read_world, such as {\"x\": 500, \"y\": 300, \"turn\": 45, \"length\": 200, \"closed\": 1}"},
        }}},
    }})
}

fn item(circuit: &Circuit, scene: &Scene, name: &str) -> Result<Option<Item>> {
    if name == "floor" {
        return Ok(None);
    }
    if name == "robot" {
        return Ok(Some(Item::Robot));
    }
    if let Some(id) = name.strip_prefix("thing").and_then(|n| n.parse().ok()) {
        return if scene.thing(id).is_some() { Ok(Some(Item::Thing(id))) } else { bail!("There is no {name} in the world.") };
    }
    let p = find_part(circuit, name)?;
    match p.kind {
        k if drives(k) => Ok(Some(Item::Wheel(p.id))),
        k if senses(k) => Ok(Some(Item::Mount(p.id))),
        _ => bail!("{name} is neither a motor nor a sensor, so it has no place in the world."),
    }
}

fn step(scene: &mut Scene, circuit: &Circuit, a: &Value) -> Result<()> {
    let values = |scene: &mut Scene, item: Option<Item>| -> Result<()> {
        for (key, v) in a["values"].as_object().into_iter().flatten() {
            set(scene, item, key, v.as_f64().unwrap_or(f64::NAN)).map_err(|e| anyhow!(e))?;
        }
        Ok(())
    };
    let named = || a["item"].as_str().ok_or_else(|| anyhow!("This step needs an item."));
    match a["do"].as_str().unwrap_or("") {
        "add" => {
            let shape = a["shape"].as_str().ok_or_else(|| anyhow!("add needs a shape."))?;
            let (_, new) = Shape::NEW.iter().find(|n| n.0.eq_ignore_ascii_case(shape)).ok_or_else(|| anyhow!("There is no shape {shape}."))?;
            let points: Vec<[f64; 2]> = a["points"].as_array().into_iter().flatten().map(|p| [0, 1].map(|i| p[i].as_f64().unwrap_or(0.))).collect();
            let (mut shape, mut at, mut turn) = (new(), [scene.floor.width / 2., scene.floor.depth / 2.], 0.);
            match (&mut shape, &points[..]) {
                (_, []) => {}
                (Shape::Line { points: own, .. }, all) => {
                    (*own, at) = (all.to_vec(), [0., 0.]);
                }
                (Shape::Box { length, .. }, [p, q]) if a["shape"] == "wall" => {
                    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                    (*length, at, turn) = (dx.hypot(dy).max(1.), [(p[0] + q[0]) / 2., (p[1] + q[1]) / 2.], dy.atan2(dx).to_degrees());
                }
                _ => bail!("Only a line has points, and a wall has two. The others stand at x and y in values."),
            }
            if scene.things.len() >= 1000 {
                bail!("There is no room for more than 1000 things.");
            }
            let id = scene.add(shape, at, turn);
            values(scene, Some(Item::Thing(id)))
        }
        "set" => {
            let item = item(circuit, scene, named()?)?;
            if let Some(on) = a["on"].as_str() {
                let Some(Item::Mount(part)) = item else { bail!("Only a sensor can sit on something.") };
                let servo = if on == "robot" { None } else { Some(find_part(circuit, on)?.id) };
                if servo.is_some_and(|s| s == part || !scene.servos(circuit).contains(&s)) || scene.servos(circuit).contains(&part) {
                    bail!("A sensor sits on the robot or on a servo, and a servo on the robot.");
                }
                scene.seat(part, servo);
            } else if a["values"].as_object().is_none_or(|v| v.is_empty()) {
                bail!("set needs values.");
            }
            values(scene, item)
        }
        "remove" => match item(circuit, scene, named()?)? {
            Some(Item::Thing(id)) => {
                scene.things.retain(|t| t.id != id);
                Ok(())
            }
            _ => bail!("Only things can be removed here. Motors and sensors leave the robot when change_circuit removes them."),
        },
        _ => {
            scene.things.clear();
            Ok(())
        }
    }
}

pub fn change(s: &Session, a: &Value) -> Result<Change> {
    let circuit = s.circuit()?;
    let now = current(s)?;
    let (mut scene, before) = now.map_or_else(|| (Scene::of(&circuit), None), |(s, t)| (s, Some(t)));
    scene.drop_missing(&circuit);
    scene.adopt(&circuit);
    let steps = a["steps"].as_array().map_or(&[][..], Vec::as_slice);
    for (i, a) in steps.iter().enumerate() {
        step(&mut scene, &circuit, a).map_err(|e| anyhow!("Step {}: {e} Nothing was changed.", i + 1))?;
    }
    // The limits of the file hold for models too.
    let after = scene.to_text();
    Scene::from_text(&after).map_err(|e| anyhow!("{e} Nothing was changed."))?;
    if before.as_deref() == Some(&after) {
        bail!("The world is like that already.");
    }
    Ok(Change {
        title: match steps { [_] => "Change the world, 1 step".into(), all => format!("Change the world, {} steps", all.len()) },
        path: Scene::FILE.into(),
        preview: files::diff(before.as_deref(), Some(&after)),
        reply: format!("Done. The world now:\n{}", told(&scene, &circuit)),
        before,
        after: Some(after),
        also: Vec::new(),
        undoes: None,
    })
}
