//! Which pins of the board the robot takes.

use super::Plan;
use crate::board::{Board, Led, PINS};
use std::collections::{BTreeMap, BTreeSet};

/// What a pin has to be able to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    /// In the order in which they are chosen: the rarest first.
    Bus,
    Interrupt,
    Servo,
    Pwm,
    Pull,
    Out,
    In,
}

/// A pin of the program: what it is called there, and the leg of the part that it goes to.
#[derive(Clone, Copy, Debug)]
pub struct Signal {
    pub name: &'static str,
    pub role: &'static str,
    pub leg: &'static str,
    pub need: Need,
}

/// `lean` steers the motors with four pins instead of six, all of them with PWM.
pub fn signals(plan: &Plan, board: &Board, lean: bool) -> Vec<Signal> {
    let s = |name, role, leg, need| Signal { name, role, leg, need };
    let mut out = if lean {
        vec![s("LEFT_IN1", "driver", "AIN1", Need::Pwm), s("LEFT_IN2", "driver", "AIN2", Need::Pwm), s("RIGHT_IN1", "driver", "BIN1", Need::Pwm), s("RIGHT_IN2", "driver", "BIN2", Need::Pwm)]
    } else {
        vec![
            s("LEFT_PWM", "driver", "PWMA", Need::Pwm), s("LEFT_IN1", "driver", "AIN1", Need::Out), s("LEFT_IN2", "driver", "AIN2", Need::Out),
            s("RIGHT_PWM", "driver", "PWMB", Need::Pwm), s("RIGHT_IN1", "driver", "BIN1", Need::Out), s("RIGHT_IN2", "driver", "BIN2", Need::Out),
        ]
    };
    if plan.encoders {
        out.extend([
            s("LEFT_ENCODER_A", "left motor", "A", Need::Interrupt), s("LEFT_ENCODER_B", "left motor", "B", Need::Pull),
            s("RIGHT_ENCODER_A", "right motor", "A", Need::Interrupt), s("RIGHT_ENCODER_B", "right motor", "B", Need::Pull),
        ]);
    }
    if plan.distance {
        out.push(s("TRIG_PIN", "distance", "TRIG", Need::Out));
        out.push(if board.rail() == "5V" { s("ECHO_PIN", "distance", "ECHO", Need::In) } else { s("ECHO_PIN", "echo upper", "2", Need::In) });
    }
    if plan.looks {
        out.push(s("SERVO_PIN", "servo", "SIG", Need::Servo));
    }
    if plan.line {
        out.extend([s("LINE_LEFT", "line left", "DO", Need::In), s("LINE_MIDDLE", "line middle", "DO", Need::In), s("LINE_RIGHT", "line right", "DO", Need::In)]);
    }
    if plan.bumpers {
        out.extend([s("BUMPER_LEFT", "bumper left", "1", Need::Pull), s("BUMPER_RIGHT", "bumper right", "1", Need::Pull)]);
    }
    if plan.motion {
        out.extend([s("SDA_PIN", "motion", "SDA", Need::Bus), s("SCL_PIN", "motion", "SCL", Need::Bus)]);
    }
    out
}

fn can(board: &Board, pin: u8, need: Need, servo: bool) -> bool {
    let usable = board.has_pad(pin) && board.has_pin(pin) && !board.flash(pin) && board.strapping(pin).is_none()
        && board.uart(pin) == (false, false) && board.usb(pin) == (false, false);
    // Arduino's servo library takes the timer of these two.
    let timer = servo && board.chip == crate::board::Chip::Atmega328p && matches!(pin, 9 | 10);
    usable && match need {
        Need::Pwm => board.pwm(pin) && !board.input_only(pin) && !timer,
        Need::Interrupt => board.interrupt(pin) && !board.input_only(pin),
        // On AVR chips, such pins only go to the converter.
        Need::In => !board.is_avr() || !board.input_only(pin),
        Need::Out | Need::Servo | Need::Pull | Need::Bus => !board.input_only(pin),
    }
}

/// How much would be lost with this pin. The one with the least is taken.
fn cost(board: &Board, pin: u8, need: Need) -> u32 {
    let led = matches!(board.led, Led::Plain { gpio, .. } | Led::Rgb(gpio) if gpio == pin);
    let (sda, scl) = if board.free_buses() { (board.suggested.sda, board.suggested.scl) } else { board.default_i2c() };
    let few = |yes: bool| if yes { 1 } else { 0 };
    let scarce = if board.is_avr() { 4 } else { 0 };
    few(led) * 12 + few(pin == sda || pin == scl) * 8
        + few(need != Need::Interrupt && board.interrupt(pin)) * scarce
        + few(need != Need::Pwm && need != Need::Servo && board.pwm(pin)) * scarce
        + few(board.adc(pin).is_some() && !board.input_only(pin)) * 2
        + few(board.default_spi().contains(&pin)) + few(board.dac(pin))
        + few(need == Need::In && !board.input_only(pin)) * 3
}

/// A pin for each signal. Those that it has already stay where they can, and none is taken that
/// something else uses. Says how many are missing if there are not enough.
pub fn choose(plan: &Plan, board: &Board, wanted: &[Signal], now: &BTreeMap<&'static str, u8>, taken: &BTreeSet<u8>) -> Result<BTreeMap<&'static str, u8>, usize> {
    let mut out: BTreeMap<&'static str, u8> = BTreeMap::new();
    let mut used = taken.clone();
    for s in wanted.iter().filter(|s| s.need == Need::Bus) {
        // Others can be on the same bus.
        let (sda, scl) = if board.free_buses() { (board.suggested.sda, board.suggested.scl) } else { board.default_i2c() };
        let pin = now.get(s.name).copied().filter(|_| board.free_buses()).unwrap_or(if s.leg == "SDA" { sda } else { scl });
        out.insert(s.name, pin);
        used.insert(pin);
    }
    let mut rest: Vec<&Signal> = wanted.iter().filter(|s| s.need != Need::Bus).collect();
    for s in &rest {
        if let Some(pin) = now.get(s.name).filter(|p| can(board, **p, s.need, plan.looks) && !used.contains(p)) {
            out.insert(s.name, *pin);
            used.insert(*pin);
        }
    }
    rest.retain(|s| !out.contains_key(s.name));
    rest.sort_by_key(|s| s.need);
    let mut missing = 0;
    for s in rest {
        let free = (0..PINS).filter(|p| !used.contains(p) && can(board, *p, s.need, plan.looks));
        match free.min_by_key(|p| (cost(board, *p, s.need), *p)) {
            Some(pin) => {
                out.insert(s.name, pin);
                used.insert(pin);
            }
            None => missing += 1,
        }
    }
    if missing == 0 { Ok(out) } else { Err(missing) }
}
