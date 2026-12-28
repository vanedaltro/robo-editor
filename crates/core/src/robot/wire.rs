//! The parts of the robot in the circuit, and the wires between them.

use super::Plan;
use super::pins::Signal;
use crate::board::{Board, Pad};
use crate::circuit::{Circuit, End, Kind};
use crate::pins::Report;
use std::collections::{BTreeMap, BTreeSet};

const RED: usize = 0;
const BLACK: usize = 1;
const YELLOW: usize = 2;
const BLUE: usize = 3;
const GREEN: usize = 4;
const ORANGE: usize = 5;
const VIOLET: usize = 6;

/// Below this, the servo runs from the battery itself.
const SERVO_VOLTS: f64 = 6.5;

/// What each part does, what it is, and where it goes if there is room.
pub fn roles(plan: &Plan, board: &Board) -> Vec<(&'static str, Kind, (i32, i32))> {
    let motor = if plan.encoders { Kind::EncoderMotor } else { Kind::DcMotor };
    let mut out = vec![
        ("driver", Kind::MotorDriver, (36, 4)),
        ("left motor", motor, (50, 8)),
        ("right motor", motor, (61, 8)),
        ("battery", Kind::Battery, (42, 15)),
    ];
    if plan.wheels == 4 {
        out.extend([("front driver", Kind::MotorDriver, (74, 4)), ("front left motor", motor, (87, 8)), ("front right motor", motor, (98, 8))]);
    }
    if plan.distance {
        out.push(("distance", Kind::Ultrasonic, (54, 21)));
        if board.rail() != "5V" {
            out.extend([("echo upper", Kind::Resistor, (50, 25)), ("echo lower", Kind::Resistor, (57, 25))]);
        }
    }
    if plan.looks {
        out.push(("servo", Kind::Servo, (68, 22)));
        if plan.battery > SERVO_VOLTS {
            out.push(("servo supply", Kind::Regulator, (44, 24)));
        }
    }
    if plan.line {
        out.extend([("line middle", Kind::LineSensor, (9, 31)), ("line left", Kind::LineSensor, (2, 31)), ("line right", Kind::LineSensor, (16, 31))]);
    }
    if plan.bumpers {
        out.extend([("bumper left", Kind::Button, (24, 24)), ("bumper right", Kind::Button, (30, 24))]);
    }
    if plan.motion {
        out.push(("motion", Kind::MotionSensor, (38, 32)));
    }
    out
}

/// Where a wire goes: a leg of another part of the robot, or a pad of the board.
#[derive(Clone, Debug)]
enum To {
    Leg(&'static str, &'static str),
    Pad(String),
}

fn wires(plan: &Plan, board: &Board, signals: &[Signal], pins: &BTreeMap<&'static str, u8>) -> Vec<(&'static str, &'static str, To, usize)> {
    use To::Leg;
    let rail = || To::Pad(board.rail().to_string());
    let gnd = || To::Pad("GND".into());
    let mut out = Vec::new();
    for s in signals {
        let color = match s.leg {
            "PWMA" | "PWMB" | "SIG" | "SCL" => YELLOW,
            "AIN1" | "BIN1" | "TRIG" | "SDA" => BLUE,
            "AIN2" | "BIN2" | "ECHO" | "2" => GREEN,
            "A" => ORANGE,
            _ => VIOLET,
        };
        out.push((s.role, s.leg, To::Pad(board.pin(pins[s.name])), color));
    }
    out.extend([("driver", "STBY", rail(), RED), ("driver", "VCC", rail(), RED), ("driver", "GND", gnd(), BLACK), ("battery", "+", Leg("driver", "VM"), RED), ("battery", "-", Leg("driver", GROUND), BLACK)]);
    if !signals.iter().any(|s| s.leg == "PWMA") {
        out.extend([("driver", "PWMA", rail(), RED), ("driver", "PWMB", rail(), RED)]);
    }
    let mut motor = |role: &'static str, driver: &'static str, a: &'static str, b: &'static str| {
        let (plus, minus) = if plan.encoders { ("M+", "M-") } else { ("+", "-") };
        out.extend([(role, plus, Leg(driver, a), ORANGE), (role, minus, Leg(driver, b), BLUE)]);
        if plan.encoders {
            out.extend([(role, "VCC", rail(), RED), (role, "GND", gnd(), BLACK)]);
        }
    };
    motor("left motor", "driver", "AO1", "AO2");
    motor("right motor", "driver", "BO1", "BO2");
    if plan.wheels == 4 {
        motor("front left motor", "front driver", "AO1", "AO2");
        motor("front right motor", "front driver", "BO1", "BO2");
        // The second driver hears the same signals, so it needs no pins.
        for (leg, color) in [("PWMA", YELLOW), ("AIN1", BLUE), ("AIN2", GREEN), ("STBY", RED), ("PWMB", YELLOW), ("BIN1", BLUE), ("BIN2", GREEN), ("VCC", RED), ("GND", BLACK), ("VM", RED)] {
            out.push(("front driver", leg, Leg("driver", leg), color));
        }
    }
    if plan.distance {
        out.extend([("distance", "VCC", To::Pad("5V".into()), RED), ("distance", "GND", gnd(), BLACK)]);
        if board.rail() != "5V" {
            // Brings the 5 V of the echo down to what the board bears.
            out.extend([("distance", "ECHO", Leg("echo upper", "1"), GREEN), ("echo upper", "2", Leg("echo lower", "1"), GREEN), ("echo lower", "2", gnd(), BLACK)]);
        }
    }
    if plan.looks {
        out.push(("servo", "GND", Leg("battery", "-"), BLACK));
        if plan.battery > SERVO_VOLTS {
            out.extend([("servo supply", "IN", Leg("battery", "+"), RED), ("servo supply", "GND", Leg("battery", "-"), BLACK), ("servo", "V+", Leg("servo supply", "OUT"), RED)]);
        } else {
            out.push(("servo", "V+", Leg("battery", "+"), RED));
        }
    }
    for role in ["line left", "line middle", "line right"].into_iter().filter(|_| plan.line) {
        out.extend([(role, "VCC", rail(), RED), (role, "GND", gnd(), BLACK)]);
    }
    for role in ["bumper left", "bumper right"].into_iter().filter(|_| plan.bumpers) {
        out.push((role, "2", gnd(), BLACK));
    }
    if plan.motion {
        out.extend([("motion", "VCC", rail(), RED), ("motion", "GND", gnd(), BLACK)]);
    }
    if plan.runs_from_battery(board) {
        out.push(("battery", "+", To::Pad("VIN".into()), RED));
    }
    out
}

/// The driver has three legs of this name. The battery goes to the one beside its own supply.
const GROUND: &str = "GND below";

fn end(plan: &Plan, c: &Circuit, board: &Board, role: &str, leg: &str) -> Option<End> {
    let p = c.part(*plan.parts.get(role)?)?;
    let terminal = if leg == GROUND { 10 } else { p.terminal(leg, board)? };
    Some(End { part: p.id, terminal })
}

/// The pin that each signal has now, by its wires.
pub fn pins_now(plan: &Plan, c: &Circuit, board: &Board, signals: &[Signal]) -> BTreeMap<&'static str, u8> {
    let nets = c.nets(board);
    let pads = crate::check::pads(c, &nets, board);
    signals.iter().filter_map(|s| {
        let e = end(plan, c, board, s.role, s.leg)?;
        let net = nets.of(e.part, e.terminal);
        Some((s.name, pads.gpio.iter().find(|(_, n)| **n == net).map(|(g, _)| *g)?))
    }).collect()
}

/// Pins that other parts are wired to, or that other code uses.
pub fn taken(plan: &Plan, c: &Circuit, board: &Board, code: &Report) -> BTreeSet<u8> {
    let nets = c.nets(board);
    let pads = crate::check::pads(c, &nets, board);
    let own: BTreeSet<u32> = plan.parts.values().copied().collect();
    let others: BTreeSet<usize> = c.parts.iter().filter(|p| !own.contains(&p.id) && p.kind != Kind::Board && p.kind.columns().is_none())
        .flat_map(|p| (0..p.terminal_count(board)).map(|t| nets.of(p.id, t)).collect::<Vec<_>>()).collect();
    pads.gpio.iter().filter(|(_, n)| others.contains(n)).map(|(g, _)| *g)
        .chain(code.uses.iter().map(|u| u.gpio)).chain(code.listed.iter().copied()).collect()
}

/// Adds the parts that are missing and takes away those that the plan no longer has.
pub fn parts(plan: &mut Plan, c: &mut Circuit, board: &Board) {
    let wanted = roles(plan, board);
    let mut old = std::mem::take(&mut plan.parts);
    for (role, kind, home) in &wanted {
        let now = old.remove(*role).and_then(|id| c.part(id).map(|p| (id, p.kind, (p.x, p.y))));
        let id = match now {
            Some((id, k, _)) if k == *kind => id,
            other => {
                if let Some((id, ..)) = other {
                    c.remove(id);
                }
                let (x, y) = other.map_or(*home, |o| o.2);
                let id = c.add(*kind, x, y);
                if c.part(id).is_some_and(|p| !c.is_free(p, board)) {
                    c.set_aside(id, board);
                }
                id
            }
        };
        plan.parts.insert(role.to_string(), id);
    }
    for id in old.into_values() {
        c.remove(id);
    }
    for (role, _, _) in wanted {
        let Some(p) = c.part_mut(plan.parts[role]) else { continue };
        match role {
            "battery" => p.value = plan.battery,
            "echo upper" => p.value = 1000.,
            "echo lower" => p.value = 2000.,
            _ if role.ends_with("motor") => {
                p.set_dial(0, plan.rpm);
                p.set_dial(1, plan.stall);
            }
            _ => {}
        }
    }
}

/// Lays the wires that are missing. Those that lead there already stay, also by another way.
pub fn connect(plan: &Plan, c: &mut Circuit, board: &Board, signals: &[Signal], pins: &BTreeMap<&'static str, u8>) -> Result<(), String> {
    let board_id = c.board_part().map(|b| b.id).ok_or("The circuit has no board.")?;
    let all = wires(plan, board, signals, pins);
    // First away with what leads elsewhere, or it would join two pins.
    for (role, leg, to, _) in &all {
        let (Some(e), To::Pad(name)) = (end(plan, c, board, role, leg), to) else { continue };
        let nets = c.nets(board);
        let net = nets.of(e.part, e.terminal);
        let Some(b) = c.board_part() else { continue };
        let pads: Vec<String> = (0..b.terminal_count(board)).filter(|t| nets.of(b.id, *t) == net).map(|t| b.terminal_name(t, board)).collect();
        if pads.is_empty() || pads.contains(name) {
            continue;
        }
        let to_board: BTreeSet<u32> = c.parts.iter().filter(|p| p.id == board_id || p.kind.columns().is_some()).map(|p| p.id).collect();
        c.wires.retain(|w| !(w.a == e && to_board.contains(&w.b.part) || w.b == e && to_board.contains(&w.a.part)));
    }
    for (role, leg, to, color) in all {
        let from = end(plan, c, board, role, leg).ok_or_else(|| format!("The {role} has no leg {leg}."))?;
        let nets = c.nets(board);
        let net = nets.of(from.part, from.terminal);
        let goal = match &to {
            To::Leg(role, leg) => end(plan, c, board, role, leg).filter(|e| nets.of(e.part, e.terminal) != net || *leg == GROUND),
            To::Pad(name) => {
                let b = c.board_part().ok_or("The circuit has no board.")?;
                let same: Vec<usize> = (0..b.terminal_count(board)).filter(|t| b.terminal_name(*t, board) == *name).collect();
                if same.iter().any(|t| nets.of(b.id, *t) == net) {
                    None
                } else {
                    let t = *same.first().ok_or_else(|| format!("The {} has no {name}.", board.name))?;
                    Some(c.at_pad(b, t, board).ok_or_else(|| format!("There is no free hole beside {name}."))?)
                }
            }
        };
        if let Some(goal) = goal {
            c.connect(from, goal, color);
        }
    }
    Ok(())
}

/// Whether other motors with wheels are in the circuit already.
pub fn other_motors(plan: &Plan, c: &Circuit) -> bool {
    c.parts.iter().any(|p| crate::world::scene::drives(p.kind) && !plan.parts.values().any(|id| *id == p.id))
}

/// The board has all the pads that the robot needs, apart from pins for signals.
pub fn has_pads(board: &Board, plan: &Plan) -> bool {
    let has = |p: Pad| board.pads().any(|q| q == p);
    has(Pad::Gnd) && has(if board.rail() == "5V" { Pad::V5 } else { Pad::V3 }) && (!plan.distance || has(Pad::V5))
}
