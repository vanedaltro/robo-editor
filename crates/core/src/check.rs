//! Finds wiring that would fail or damage something, and wiring that does not
//! match the code.

use crate::board::{Board, Led, Pad};
use crate::circuit::{Circuit, Device, Kind, Nets, Part, board_pad};
use crate::logic::Function;
use crate::{i2c, spi};
use crate::pins::{self, Severity};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub part: u32,
    pub severity: Severity,
    pub message: String,
}

/// The nets of the board's pads.
pub struct Pads {
    pub gpio: BTreeMap<u8, usize>,
    pub gnd: Option<usize>,
    pub v3: Option<usize>,
    pub v5: Option<usize>,
    pub vin: Option<usize>,
}

pub fn pads(c: &Circuit, nets: &Nets, board: &Board) -> Pads {
    let mut p = Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None, vin: None };
    if let Some(b) = c.board_part() {
        for t in 0..b.terminal_count(board) {
            let net = nets.of(b.id, t);
            match board_pad(board, t) {
                Some(Pad::Io(n)) => drop(p.gpio.insert(n, net)),
                Some(Pad::Gnd) => p.gnd = Some(net),
                Some(Pad::V3) => p.v3 = Some(net),
                Some(Pad::V5) => p.v5 = Some(net),
                Some(Pad::Vin) => p.vin = Some(net),
                _ => {}
            }
        }
    }
    p
}

/// A pin that prints as people call it.
#[derive(Clone, Copy)]
struct Name<'a>(u8, &'a Board);

impl std::fmt::Display for Name<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.1.pin(self.0))
    }
}

pub fn check(c: &Circuit, board: &Board, code: &pins::Report) -> Vec<Fault> {
    let nets = c.nets(board);
    let pads = pads(c, &nets, board);
    let mut out: Vec<Fault> = Vec::new();
    let mut say = |part: u32, severity, message: String| out.push(Fault { part, severity, message });
    let net = |p: &Part, name: &str| p.terminal(name, board).map(|t| nets.of(p.id, t)).unwrap_or(usize::MAX);
    let gpio_on = |n: usize| pads.gpio.iter().find(|(_, x)| **x == n).map(|(g, _)| Name(*g, board));
    let (who, logic, most) = (board.brain(), board.chip.volts(), board.chip.pin_milliamps());
    // Boards of 5 V bear what destroys the others.
    let (limit, tender) = (format!("{who} pins tolerate {logic} V"), logic < 4.);
    // How many legs share a net, not counting breadboard holes.
    let mut legs: BTreeMap<usize, usize> = BTreeMap::new();
    for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
        for t in 0..p.terminal_count(board) {
            *legs.entry(nets.of(p.id, t)).or_default() += 1;
        }
    }
    let wired = |n: usize| legs.get(&n).copied().unwrap_or(0) > 1;
    let has = |n: usize, kind: Kind| {
        c.parts.iter().any(|p| p.kind == kind && (0..p.terminal_count(board)).any(|t| nets.of(p.id, t) == n))
    };
    // The output of a voltage regulator, in volts.
    let regulated = |n: usize| {
        c.parts.iter().find_map(|p| match p.device() {
            Device::Regulator { volts, .. } if net(p, "OUT") == n => Some(volts),
            _ => None,
        })
    };
    let fed = |n: usize| has(n, Kind::Battery) || regulated(n).is_some();
    let supply = |n: usize| Some(n) == pads.v3 || Some(n) == pads.v5 || fed(n);
    let board_id = c.board_part().map_or(0, |b| b.id);
    use Severity::*;

    if let Some(g) = pads.gnd
        && (pads.v3 == Some(g) || pads.v5 == Some(g))
    {
        say(board_id, Error, "A supply pin is shorted to ground.".into());
    }
    if pads.v3.is_some() && pads.v3 == pads.v5 {
        say(board_id, Error, format!("3V3 and 5V are joined, which destroys the {who}."));
    }
    for (g, n) in &pads.gpio {
        let g = Name(*g, board);
        if Some(*n) == pads.v5 && tender {
            say(board_id, Error, format!("{g} is wired to 5 V. {limit}."));
        }
    }

    for p in &c.parts {
        let name = p.kind.spec().name;
        match p.kind {
            Kind::Own(own) => {
                if let Some(why) = &own.problem {
                    say(p.id, Error, why.clone());
                }
                let Some(w) = &own.power else { continue };
                let (plus, minus) = (nets.of(p.id, w.plus), nets.of(p.id, w.minus));
                let (up, down) = (own.spec.terminals[w.plus].0, own.spec.terminals[w.minus].0);
                if !(0..own.legs()).any(|t| wired(nets.of(p.id, t))) {
                    continue;
                }
                let source = c.parts.iter().find(|q| q.kind == Kind::Battery && net(q, "+") == plus).map(|q| q.value)
                    .or((Some(plus) == pads.v5).then_some(5.)).or((Some(plus) == pads.v3).then_some(3.3)).or(regulated(plus));
                let range = if w.least > 0. { format!("{} to {} V", w.least, w.most) } else { format!("up to {} V", w.most) };
                if Some(plus) == pads.gnd && supply(minus) {
                    say(p.id, Error, format!("{up} and {down} are swapped, which destroys this part."));
                } else if !wired(plus) || !wired(minus) {
                    say(p.id, Error, format!("This part has no power. Wire {up} to a supply of {range} and {down} to GND."));
                } else if pads.gnd.is_some_and(|g| g != minus) {
                    say(p.id, Error, format!("This part's {down} is not joined to the board's GND, so its signals have no reference."));
                } else if let Some(v) = source.filter(|v| !(w.least..=w.most).contains(v)) {
                    say(p.id, if v > w.most { Error } else { Warning }, format!("{up} gets {v} V, and this part takes {range}."));
                } else if let Some(pin) = gpio_on(plus) {
                    say(p.id, Warning, format!("{pin} powers this part, so it only works while that pin is high. Use a supply pin."));
                }
                let Some(bus) = &own.i2c else { continue };
                let (sda, scl) = (nets.of(p.id, bus.sda), nets.of(p.id, bus.scl));
                let (data, clock) = (own.spec.terminals[bus.sda].0, own.spec.terminals[bus.scl].0);
                let loose: Vec<&str> = [(data, sda), (clock, scl)].into_iter().filter(|l| !wired(l.1)).map(|l| l.0).collect();
                if !loose.is_empty() {
                    say(p.id, Error, format!("{} is not connected, so this part cannot talk to the board.", loose.join(" and ")));
                    continue;
                }
                if let Some(line) = [(data, sda), (clock, scl)].into_iter().find(|l| Some(l.1) == pads.gnd || supply(l.1)) {
                    say(p.id, Error, format!("{} is wired to a supply or ground, which blocks the whole I2C bus.", line.0));
                } else if sda == scl {
                    say(p.id, Error, format!("{data} and {clock} are joined, which blocks the whole I2C bus. Give each its own pin."));
                } else if let (Some(d), Some(c)) = (gpio_on(sda), gpio_on(scl)) {
                    if code.i2c.contains(&(c.0, d.0)) {
                        say(p.id, Error, format!("{data} and {clock} are swapped: your code has SDA on {c} and SCL on {d}. Swap the two wires."));
                    } else if let Some((a, b)) = code.i2c.first().filter(|_| !code.i2c.contains(&(d.0, c.0))).map(|(a, b)| (Name(*a, board), Name(*b, board))) {
                        say(p.id, Error, format!("{data} is on {d} and {clock} on {c}, but your code starts I2C on {a} and {b}."));
                    }
                    if tender && bus.pullup.is_some() && source.is_some_and(|v| v > 3.6) {
                        say(p.id, Warning, format!("This part pulls {data} and {clock} up to {up}, so with more than 3.3 V there the pins of the {who} get more than they tolerate."));
                    }
                }
                let at = i2c::address(p, &nets, &pads, board);
                let lines = |q: &Part| match q.kind {
                    Kind::Own(o) => o.i2c.as_ref().map(|b| (nets.of(q.id, b.sda), nets.of(q.id, b.scl))),
                    _ => Some((net(q, "SDA"), net(q, "SCL"))),
                };
                if let (Some(q), Some(at)) = (c.parts.iter().find(|q| q.id != p.id && !(matches!(q.kind, Kind::Own(_)) && q.id > p.id)
                    && at.is_some() && lines(q) == Some((sda, scl)) && i2c::address(q, &nets, &pads, board) == at), at)
                {
                    say(p.id, Error, format!("This part and another {} both have the address 0x{at:02X}, so they answer at once. Give one of them another address.", q.kind.spec().name));
                }
            }
            Kind::Battery => {
                let (plus, minus) = (net(p, "+"), net(p, "-"));
                if plus == minus {
                    say(p.id, Error, "The battery is short-circuited.".into());
                }
                if let Some(g) = gpio_on(plus).filter(|_| p.value > logic + 0.3) {
                    say(p.id, Error, format!("{g} is wired to the battery. {limit}."));
                }
                if Some(plus) == pads.v3 && p.value > 3.6 {
                    say(p.id, Error, format!("{} V on the 3V3 pin destroys the {who}. Use the 5V pin with 5 V.", p.value));
                }
                if Some(plus) == pads.v5 && p.value > 5.5 {
                    say(p.id, Warning, format!("{} V is more than the 5V pin expects. Use a 5 V regulator.", p.value));
                }
                let (least, top) = board.vin();
                if Some(plus) == pads.vin && p.value > top {
                    say(p.id, Error, format!("{} V destroys the regulator behind VIN, which takes {top} V at most.", p.value));
                } else if Some(plus) == pads.vin && p.value < least {
                    say(p.id, Warning, format!("VIN goes through a regulator that needs {least} V or more, and gets {} V. With 5 V, use the 5V pin.", p.value));
                }
                if (wired(plus) || wired(minus)) && pads.gnd.is_some_and(|g| g != minus) {
                    say(p.id, Error, "The battery and the board share no ground. Join the battery's - to GND, or signals have no reference.".into());
                }
            }
            Kind::Led => {
                let (a, k) = (net(p, "A"), net(p, "K"));
                let gate = |n: usize| c.parts.iter().any(|q| matches!(q.device(), Device::Logic(chip) if chip.outputs().iter().any(|l| nets.of(q.id, l - 1) == n)));
                let source = |n: usize| gpio_on(n).is_some() || Some(n) == pads.v3 || Some(n) == pads.v5 || Some(n) == pads.gnd
                    || fed(n) || gate(n);
                if source(a) && source(k) && a != k {
                    say(p.id, Error, "This LED has no resistor, so it and the pin are overloaded. Put 220 Ω in series.".into());
                }
                if Some(a) == pads.gnd && wired(k) {
                    say(p.id, Warning, "This LED is backwards: its anode (A, the long leg) is on ground.".into());
                }
            }
            Kind::DcMotor | Kind::EncoderMotor => {
                let (a, b) = if p.kind == Kind::DcMotor { (net(p, "+"), net(p, "-")) } else { (net(p, "M+"), net(p, "M-")) };
                for n in [a, b] {
                    if let Some(g) = gpio_on(n) {
                        say(p.id, Error, format!("{g} drives this motor directly. A pin gives {most} mA at most and a motor takes far more. Use a transistor or motor driver."));
                    }
                }
                let switched = c.parts.iter().any(|q| {
                    matches!(q.kind, Kind::Npn | Kind::Pnp | Kind::NMosfet | Kind::PMosfet)
                        && (0..3).any(|t| [a, b].contains(&nets.of(q.id, t)) && matches!(q.terminal_name(t, board).as_str(), "C" | "D"))
                });
                let diode = c.parts.iter().any(|q| {
                    let (x, y) = (net(q, "A"), net(q, "K"));
                    q.kind == Kind::Diode && ((x, y) == (a, b) || (x, y) == (b, a))
                });
                if switched && !diode {
                    say(p.id, Warning, "This motor has no flyback diode. Switching it off makes a voltage spike that kills the transistor. Put a diode across it, cathode (K) to the positive side.".into());
                }
                if p.kind == Kind::EncoderMotor && wired(net(p, "A")) && !(wired(net(p, "VCC")) && wired(net(p, "GND"))) {
                    say(p.id, Warning, "The encoder has no power. Wire VCC to 3V3 and GND to ground.".into());
                }
            }
            Kind::Servo => {
                let (v, g, s) = (net(p, "V+"), net(p, "GND"), net(p, "SIG"));
                if let Some(pin) = gpio_on(v) {
                    say(p.id, Error, format!("{pin} powers this servo. A pin gives {most} mA at most; use 5 V."));
                } else if Some(v) == pads.v3 {
                    say(p.id, Warning, "3V3 is too weak for a servo. Use 5V or a separate 5 V supply.".into());
                }
                if wired(s) && !(wired(v) && wired(g)) {
                    say(p.id, Warning, "This servo needs V+ and GND as well as the signal.".into());
                }
            }
            Kind::NMosfet | Kind::PMosfet => {
                let gate = net(p, "G");
                if let Some(g) = gpio_on(gate) {
                    if let Device::Mosfet { vth, .. } = p.device()
                        && vth > 3.0
                    {
                        say(p.id, Warning, format!("The {} needs about 10 V on its gate, so {logic} V from {g} barely turns it on. Use a logic-level type.",
                            p.model().map_or(name, |m| m.name)));
                    }
                    if !has(gate, Kind::Resistor) {
                        say(p.id, Warning, "The gate floats while the board starts, so the load may twitch. Add 10 kΩ from gate to source.".into());
                    }
                } else if !wired(gate) && (wired(net(p, "D")) || wired(net(p, "S"))) {
                    say(p.id, Warning, "The gate is not connected.".into());
                }
            }
            Kind::Npn | Kind::Pnp => {
                if let Some(g) = gpio_on(net(p, "B")) {
                    say(p.id, Error, format!("{g} drives the base without a resistor, which overloads the pin. Put 1 kΩ in series."));
                }
            }
            Kind::Ultrasonic => {
                let v5 = pads.v5 == Some(net(p, "VCC")) || fed(net(p, "VCC")) && regulated(net(p, "VCC")).is_none_or(|v| v > 3.6);
                if let Some(g) = gpio_on(net(p, "ECHO")).filter(|_| tender && v5 && !has(net(p, "ECHO"), Kind::Resistor)) {
                    say(p.id, Error, format!("ECHO puts 5 V on {g}, which tolerates {logic} V. Use a 1 kΩ and 2 kΩ divider."));
                }
            }
            Kind::Esc => {
                if wired(net(p, "SIG")) && !wired(net(p, "GND")) {
                    say(p.id, Warning, "Connect the ESC's signal ground to the board's GND.".into());
                }
                if let Some(g) = [net(p, "U"), net(p, "V"), net(p, "W")].into_iter().find_map(gpio_on) {
                    say(p.id, Error, format!("{g} is wired to a motor phase and will be destroyed."));
                }
            }
            Kind::Brushless => {
                let phases = [net(p, "U"), net(p, "V"), net(p, "W")];
                if phases.iter().any(|n| wired(*n)) && !phases.iter().all(|n| has(*n, Kind::Esc)) {
                    say(p.id, Error, "A brushless motor needs all three wires on an ESC. It cannot run from a pin or battery.".into());
                }
            }
            Kind::Oled | Kind::MotionSensor | Kind::LaserSensor | Kind::LcdI2c => {
                let laser = p.kind == Kind::LaserSensor;
                let feed = if laser { "VIN" } else { "VCC" };
                let (v, g, sda, scl) = (net(p, feed), net(p, "GND"), net(p, "SDA"), net(p, "SCL"));
                if Some(v) == pads.gnd && (pads.v3 == Some(g) || pads.v5 == Some(g)) {
                    say(p.id, Error, format!("{feed} and GND are swapped, which destroys this part."));
                } else if [v, g, sda, scl].iter().any(|n| wired(*n)) {
                    if !wired(v) || !wired(g) {
                        say(p.id, Error, format!("This part has no power, so it will not answer. Wire {feed} to 3V3 and GND to GND."));
                    } else if pads.gnd != Some(g) {
                        say(p.id, Error, "This part's GND is not joined to the board's GND, so the two cannot talk.".into());
                    } else if !supply(v) && gpio_on(v).is_none() {
                        say(p.id, Warning, format!("{feed} is not on a supply. Wire it to 3V3."));
                    }
                    if let Some(pin) = gpio_on(v) {
                        say(p.id, Warning, format!("{pin} powers this part, so it only works while that pin is high. Use 3V3."));
                    }
                    let loose: Vec<&str> = [("SDA", sda), ("SCL", scl)].into_iter().filter(|l| !wired(l.1)).map(|l| l.0).collect();
                    if !loose.is_empty() {
                        say(p.id, Error, format!("{} is not connected, so this part cannot talk to the board.", loose.join(" and ")));
                    }
                }
                for (line, n) in [("SDA", sda), ("SCL", scl)] {
                    if Some(n) == pads.gnd || supply(n) {
                        say(p.id, Error, format!("{line} is wired to a supply or ground, which blocks the whole I2C bus."));
                    }
                }
                if sda == scl {
                    say(p.id, Error, "SDA and SCL are joined, which blocks the whole I2C bus. Give each its own pin.".into());
                } else if let (Some(d), Some(c)) = (gpio_on(sda), gpio_on(scl)) {
                    if code.i2c.contains(&(c.0, d.0)) {
                        say(p.id, Error, format!("SDA and SCL are swapped: your code has SDA on {c} and SCL on {d}. Swap the two wires."));
                    } else if let Some((a, b)) = code.i2c.first().filter(|_| !code.i2c.contains(&(d.0, c.0))).map(|(a, b)| (Name(*a, board), Name(*b, board))) {
                        say(p.id, Error, format!("SDA is on {d} and SCL on {c}, but your code starts I2C on {a} and {b}."));
                    }
                }
                let at = i2c::address(p, &nets, &pads, board);
                let clash = c.parts.iter().take_while(|q| q.id != p.id).find(|q| {
                    at.is_some() && i2c::address(q, &nets, &pads, board) == at && wired(sda)
                        && (net(q, "SDA"), net(q, "SCL")) == (sda, scl)
                        // A sketch can hold the others off and give this one a new address.
                        && !(laser && [p, q].into_iter().any(|x| gpio_on(net(x, "XSHUT")).is_some()))
                });
                if let (Some(q), Some(at)) = (clash, at) {
                    let fix = if laser { "Wire XSHUT of each to its own GPIO, and give them addresses one after the other with setAddress" } else if p.kind == Kind::Oled { "Move the address jumper of one display" }
                        else if p.kind == Kind::LcdI2c { "Give one display its other address, with the solder pads on its back" } else { "Wire AD0 of one sensor to 3V3" };
                    say(p.id, Error, format!("This part and another {} both have the address {at:#04X}, so they answer at once. {fix}.",
                        q.kind.spec().name).replace("0X", "0x"));
                }
                if laser {
                    let high = |n: usize| pads.v5 == Some(n) || regulated(n).map_or(has(n, Kind::Battery), |v| v > 3.6);
                    if tender && high(v) && gpio_on(sda).or(gpio_on(scl)).is_some() {
                        say(p.id, Warning, format!("This part pulls SDA and SCL up to VIN, so with 5 V there the pins of the {who} get more than the 3.3 V they tolerate. Wire VIN to 3V3."));
                    }
                    if let Some(leg) = ["XSHUT", "GPIO1"].into_iter().find(|l| high(net(p, l))) {
                        say(p.id, Error, format!("{leg} is wired to 5 V, which destroys this part. It takes 3.3 V there."));
                    }
                    if Some(net(p, "XSHUT")) == pads.gnd {
                        say(p.id, Error, "XSHUT is on ground, which keeps this part off. Leave it open, or wire it to a GPIO.".into());
                    }
                }
                if tender && p.kind == Kind::LcdI2c && gpio_on(sda).or(gpio_on(scl)).is_some()
                    && (pads.v5 == Some(v) || regulated(v).map_or(has(v, Kind::Battery), |v| v > 3.6))
                {
                    say(p.id, Warning, format!("This display pulls SDA and SCL up to VCC, so with 5 V there the pins of the {who} get more than the 3.3 V they tolerate. Put a level shifter for I2C in between, or wire VCC to 3V3 if yours can be read with that."));
                }
                if p.kind == Kind::MotionSensor && wired(net(p, "INT")) {
                    say(p.id, Warning, "The simulator does not drive INT. Code that waits for it only works on a real board.".into());
                }
            }
            Kind::Lcd => {
                let (v, g, v0, rw) = (net(p, "VDD"), net(p, "VSS"), net(p, "V0"), net(p, "RW"));
                if !(0..p.terminal_count(board)).any(|t| wired(nets.of(p.id, t))) {
                    continue;
                }
                if Some(v) == pads.gnd && supply(g) {
                    say(p.id, Error, "VDD and VSS are swapped, which destroys this display.".into());
                    continue;
                }
                if !wired(v) || !wired(g) {
                    say(p.id, Error, "This display has no power. Wire VDD to 5V and VSS to GND.".into());
                } else if pads.gnd != Some(g) {
                    say(p.id, Error, "This display's VSS is not joined to the board's GND, so its signals have no reference.".into());
                }
                if let Some(pin) = gpio_on(v) {
                    say(p.id, Warning, format!("{pin} powers this display, so it only works while that pin is high. Use 5V."));
                } else if Some(v) == pads.v3 || regulated(v).is_some_and(|v| v < 4.) {
                    say(p.id, Warning, "Most of these displays are made for 5 V. At 3.3 V the text is pale or cannot be seen. Wire VDD to 5V: 3.3 V are enough for its signals.".into());
                }
                if let Some(pin) = gpio_on(rw).filter(|_| tender) {
                    say(p.id, Warning, format!("When {pin} takes RW high, the display puts its own supply on D4 to D7, and {limit}. Wire RW to GND."));
                } else if rw == usize::MAX || pads.gnd != Some(rw) && gpio_on(rw).is_none() && (!wired(rw) || supply(rw)) {
                    say(p.id, Error, "RW is not on ground, so this display does not listen and puts its own levels on the data lines. Wire RW to GND.".into());
                }
                let loose = |legs: &[&'static str]| legs.iter().copied().filter(|l| !wired(net(p, l))).collect::<Vec<_>>();
                let (needed, extra) = (loose(&["RS", "E", "D4", "D5", "D6", "D7"]), loose(&["D0", "D1", "D2", "D3"]));
                if !needed.is_empty() {
                    say(p.id, Error, format!("Not connected: {}. This display needs RS, E and D4 to D7.", needed.join(", ")));
                } else if (1..4).contains(&extra.len()) {
                    say(p.id, Error, format!("Not connected: {}. Wire all of D0 to D7, or only D4 to D7.", extra.join(", ")));
                }
                if wired(v) && (!wired(v0) || v0 == v) {
                    say(p.id, Warning, "V0 sets the contrast, and without it nothing can be seen. Wire it to GND, or to the middle leg of a potentiometer between 5V and GND.".into());
                }
                if pads.gnd == Some(net(p, "A")) && supply(net(p, "K")) {
                    say(p.id, Warning, "The light is backwards: A goes to 5V and K to GND.".into());
                }
            }
            Kind::Regulator => {
                let Device::Regulator { volts, drop, most, .. } = p.device() else { continue };
                let (i, g, o) = (net(p, "IN"), net(p, "GND"), net(p, "OUT"));
                if wired(o) && !(wired(i) && wired(g)) {
                    say(p.id, Error, "This regulator needs its input (IN) and GND wired as well as its output.".into());
                } else if wired(o) && pads.gnd.is_some_and(|n| n != g) && pads.gnd.is_some_and(wired) {
                    say(p.id, Error, "This regulator's GND is not joined to the board's GND, so its output has no reference.".into());
                }
                let source = c.parts.iter().find(|q| q.kind == Kind::Battery && net(q, "+") == i).map(|q| q.value)
                    .or((Some(i) == pads.v5).then_some(5.)).or((Some(i) == pads.v3).then_some(3.3)).or(regulated(i));
                if let Some(v) = source {
                    if v > most {
                        say(p.id, Error, format!("{v} V destroys this regulator. It takes {most} V at most."));
                    } else if v < volts + drop {
                        say(p.id, Warning, format!("This regulator needs at least {:.1} V at IN to give {volts} V, and gets {v} V.", volts + drop));
                    }
                }
                if let Some(pin) = gpio_on(o).filter(|_| volts > logic + 0.3) {
                    say(p.id, Error, format!("{pin} is wired to {volts} V. {limit}."));
                }
                if Some(o) == pads.v3 && volts > 3.6 {
                    say(p.id, Error, format!("{volts} V on the 3V3 pin destroys the {who}. Use the 5V pin with 5 V."));
                }
                if Some(o) == pads.v5 && volts > 5.5 {
                    say(p.id, Warning, format!("{volts} V is more than the 5V pin expects. Use a 5 V regulator."));
                }
            }
            Kind::Relay => {
                let (v, g, i) = (net(p, "VCC"), net(p, "GND"), net(p, "IN"));
                if Some(v) == pads.gnd && supply(g) {
                    say(p.id, Error, "VCC and GND are swapped, which destroys this part.".into());
                } else if [v, g, i].iter().any(|n| wired(*n)) {
                    if !wired(v) || !wired(g) {
                        say(p.id, Error, "This relay module has no power. Wire VCC to 5V and GND to GND.".into());
                    } else if pads.gnd != Some(g) {
                        say(p.id, Error, "This part's GND is not joined to the board's GND, so the signal at IN has no reference.".into());
                    }
                    if !wired(i) {
                        say(p.id, Warning, "IN is not connected, so nothing switches this relay.".into());
                    }
                }
                if let Some(pin) = gpio_on(v) {
                    say(p.id, Error, format!("{pin} powers this relay. A pin gives {most} mA at most and the coil takes about 70 mA. Use 5V."));
                } else if Some(v) == pads.v3 || regulated(v).is_some_and(|v| v < 4.) {
                    say(p.id, Warning, "3.3 V is too little for this relay's 5 V coil. Wire VCC to 5V.".into());
                } else if let Some(pin) = gpio_on(i).filter(|_| tender && supply(v) && p.device() == Device::Relay { low: true }) {
                    say(p.id, Warning, format!("On some of these boards, the 3.3 V of {pin} is too little to switch the relay off, since they compare it with their 5 V. If yours stays on, use one that is on when IN is high."));
                }
            }
            Kind::StepperDriver => {
                let Device::Steps { least, most } = p.device() else { continue };
                // By their place, since the two boards name them differently.
                let leg = |i: usize| nets.of(p.id, i);
                let (rst, slp, vmot, vdd) = (leg(4), leg(5), leg(8), leg(14));
                if !(0..16).any(|i| wired(leg(i))) {
                    continue;
                }
                let model = p.model().map_or(name, |m| m.name);
                let volts = c.parts.iter().find(|q| q.kind == Kind::Battery && net(q, "+") == vmot).map(|q| q.value)
                    .or((Some(vmot) == pads.v5).then_some(5.)).or((Some(vmot) == pads.v3).then_some(3.3)).or(regulated(vmot));
                match volts {
                    _ if !wired(vmot) => say(p.id, Error, format!("VMOT has no supply. The {model} needs {least} to {most} V there for the motor.")),
                    Some(v) if v < least => say(p.id, Error, format!("{v} V at VMOT is too little. The {model} needs at least {least} V.")),
                    Some(v) if v > most => say(p.id, Error, format!("{v} V at VMOT destroys the {model}. It takes {most} V at most.")),
                    _ => {}
                }
                if pads.gnd != Some(leg(9)) && pads.gnd != Some(leg(15)) {
                    say(p.id, Error, "This driver's GND is not joined to the board's GND, so its signals have no reference.".into());
                }
                if p.model == 0 && !wired(vdd) {
                    say(p.id, Error, "VDD has no supply. Wire it to 3V3.".into());
                }
                if !wired(rst) || p.model > 0 && !wired(slp) {
                    say(p.id, Error, if p.model == 0 { "RST is not connected, so the driver may never start. Join it to SLP beside it." }
                        else { "The DRV8825 sleeps until RST and SLP are high. Wire both to 3V3." }.into());
                }
                if wired(vmot) && !(has(vmot, Kind::Capacitor)) {
                    say(p.id, Warning, "Put a capacitor of 100 µF across VMOT and GND, close to the driver. Without it, plugging in the supply can destroy the driver.".into());
                }
            }
            Kind::Stepper => {
                let ends = ["A+", "A-", "B+", "B-"].map(|n| net(p, n));
                if let Some(g) = ends.iter().find_map(|n| gpio_on(*n)) {
                    say(p.id, Error, format!("{g} is wired to this motor and will be destroyed. Use a stepper driver."));
                } else if ends.iter().any(|n| wired(*n)) {
                    let fits = c.parts.iter().filter(|q| q.kind == Kind::StepperDriver)
                        .any(|q| crate::solve::coil_order([12, 13, 11, 10].map(|i| nets.of(q.id, i)), ends).is_some());
                    if !fits {
                        say(p.id, Error, "This motor cannot turn like this. Wire one coil (A+ and A-) to outputs 1A and 1B of a stepper driver, and the other (B+ and B-) to 2A and 2B. On the DRV8825 they are A1, A2, B1 and B2.".into());
                    }
                }
            }
            Kind::Gates | Kind::ShiftRegister => {
                let Device::Logic(chip) = p.device() else { continue };
                let leg = |l: usize| nets.of(p.id, l - 1);
                if !(1..=p.terminal_count(board)).any(|l| wired(leg(l))) {
                    continue;
                }
                let called = |l: usize| p.terminal_name(l - 1, board);
                let model = p.model().map_or(name, |m| m.name).split(' ').next().unwrap_or(name);
                let (ground, vcc) = (leg(chip.supply().0), leg(chip.supply().1));
                let volts = c.parts.iter().find(|q| q.kind == Kind::Battery && net(q, "+") == vcc).map(|q| q.value)
                    .or((Some(vcc) == pads.v5).then_some(5.)).or((Some(vcc) == pads.v3).then_some(3.3)).or(regulated(vcc));
                if let Some(g) = gpio_on(vcc) {
                    say(p.id, Error, format!("{g} powers this chip. Wire VCC to 3V3 or 5V."));
                } else if !wired(vcc) || !wired(ground) {
                    say(p.id, Error, format!("This {model} has no power. Wire VCC (leg {}) to {} and GND (leg {}) to GND.",
                        chip.supply().1, if chip.ttl { "5V" } else { "3V3" }, chip.supply().0));
                } else if pads.gnd != Some(ground) {
                    say(p.id, Error, "This chip's GND is not joined to the board's GND, so its signals have no reference.".into());
                }
                match volts {
                    Some(v) if v > 7. => say(p.id, Error, format!("{v} V destroys the {model}. It takes {} V at most.", chip.most())),
                    Some(v) if v > chip.most() => say(p.id, Warning, format!("{v} V is more than the {model} is made for. It takes {} V at most.", chip.most())),
                    Some(v) if chip.ttl && v < 4.5 => say(p.id, Warning, format!("The {model} needs 5 V at VCC. At {v} V nothing is promised.")),
                    Some(v) if !chip.ttl && v * 0.7 > logic + 1e-6 => {
                        let weak: Vec<String> = chip.inputs().into_iter().filter(|l| gpio_on(leg(*l)).is_some()).map(called).collect();
                        if !weak.is_empty() {
                            say(p.id, Warning, format!(
                                "At {v} V this {model} wants {:.1} V for a high level, and the {who} gives {logic} V to {}. It may work on some days only. Power it from 3V3, or use a 74HCT or 74AHCT chip.",
                                v * 0.7, weak.join(", ")));
                        }
                    }
                    _ => {}
                }
                // An input is at rest when anything but a button or another input holds it.
                let held = |n: usize| Some(n) == pads.gnd || c.parts.iter().filter(|q| q.kind != Kind::Button && q.kind.columns().is_none()).any(|q| {
                    let inputs = if let Device::Logic(chip) = q.device() { chip.inputs() } else { Vec::new() };
                    (0..q.terminal_count(board)).any(|t| nets.of(q.id, t) == n && !inputs.contains(&(t + 1)))
                });
                // Gates that nobody uses are left alone, and so is the end of a chain of inputs.
                let used: Vec<usize> = if chip.function == Function::ShiftIn { chip.inputs().into_iter().filter(|l| *l != 10).collect() }
                    else if chip.clocked() { chip.inputs() }
                    else {
                        let gates = chip.gates().iter().filter(|g| g.iter().any(|l| wired(leg(*l))));
                        chip.inputs().into_iter().filter(|l| gates.clone().any(|g| g[..2].contains(l))).collect()
                    };
                let loose: Vec<String> = used.into_iter().filter(|l| !held(leg(*l))).map(called).collect();
                if !loose.is_empty() {
                    let hint = match chip.function {
                        Function::ShiftOut => " OE belongs on GND and SRCLR on VCC if you do not use them.",
                        Function::ShiftIn => " INH belongs on GND if you do not use it, and each button needs a resistor of 10 kΩ to VCC or GND.",
                        Function::Buffer => " OE belongs on GND to switch a channel on.",
                        _ => " A button needs a resistor of 10 kΩ to VCC or GND.",
                    };
                    say(p.id, Warning, format!("Nothing holds these inputs at a level, so they read by chance: {}.{hint}", loose.join(", ")));
                }
                for l in chip.outputs() {
                    let n = leg(l);
                    if Some(n) == pads.gnd || supply(n) {
                        say(p.id, Error, format!("Output {} is wired straight to a supply or to ground, which destroys it.", called(l)));
                    } else if let (Some(g), Some(v)) = (gpio_on(n), volts.filter(|v| *v > logic + 0.3)) {
                        say(p.id, Error, format!("Output {} puts {v} V on {g}. {limit}. Power the chip from 3V3, or put a voltage divider in between.", called(l)));
                    }
                }
            }
            Kind::OpAmp | Kind::Comparator | Kind::Timer => {
                let Device::Analog(chip) = p.device() else { continue };
                let leg = |l: usize| nets.of(p.id, l - 1);
                if !(1..=p.terminal_count(board)).any(|l| wired(leg(l))) {
                    continue;
                }
                let called = |l: usize| p.terminal_name(l - 1, board);
                let model = p.model().map_or(name, |m| m.name).split([' ', ',']).next().unwrap_or(name);
                let (ground, vcc) = (leg(chip.supply().0), leg(chip.supply().1));
                let volts = c.parts.iter().find(|q| q.kind == Kind::Battery && net(q, "+") == vcc).map(|q| q.value)
                    .or((Some(vcc) == pads.v5).then_some(5.)).or((Some(vcc) == pads.v3).then_some(3.3)).or(regulated(vcc));
                if let Some(g) = gpio_on(vcc) {
                    say(p.id, Error, format!("{g} powers this chip. Wire VCC to 3V3 or 5V."));
                } else if !wired(vcc) || !wired(ground) {
                    say(p.id, Error, format!("This {model} has no power. Wire VCC (leg {}) to {} and GND (leg {}) to GND.",
                        chip.supply().1, if chip.least > 3.3 { "5V" } else { "3V3 or 5V" }, chip.supply().0));
                }
                match volts {
                    Some(v) if v > chip.most => say(p.id, Error, format!("{v} V destroys the {model}. It takes {} V at most.", chip.most)),
                    Some(v) if v < chip.least => say(p.id, Warning, format!("The {model} needs at least {} V at VCC and gets {v} V.{}", chip.least,
                        if p.kind == Kind::Timer { " A TLC555 works from 2 V." } else { "" })),
                    _ => {}
                }
                for (i, u) in chip.units().iter().enumerate().filter(|(_, u)| wired(leg(u[2]))) {
                    let loose: Vec<String> = chip.inputs(i).into_iter().filter(|l| !wired(leg(*l))).map(called).collect();
                    if !loose.is_empty() {
                        say(p.id, Warning, format!("Nothing is wired to {}, so {} does what it likes.", loose.join(" and "), called(u[2])));
                    }
                    let out = leg(u[2]);
                    if supply(out) || Some(out) == pads.gnd {
                        say(p.id, Error, format!("Output {} is wired straight to a supply or to ground, which destroys it.", called(u[2])));
                    } else if p.kind != Kind::Comparator && let (Some(g), Some(v)) = (gpio_on(out), volts.map(|v| v - chip.top).filter(|v| *v > logic + 0.35)) {
                        say(p.id, Error, format!("Output {} can put {v:.1} V on {g}. {limit}. Power the chip from 3V3, or put a voltage divider in between.", called(u[2])));
                    }
                }
            }
            Kind::GearedStepper => {
                let (v, g) = (net(p, "VCC"), net(p, "GND"));
                let inputs = ["IN1", "IN2", "IN3", "IN4"].map(|n| net(p, n));
                if let Some(pin) = gpio_on(v) {
                    say(p.id, Error, format!("{pin} powers this motor. A pin gives {most} mA at most and the motor takes up to 200 mA. Use 5V."));
                } else if Some(v) == pads.v3 {
                    say(p.id, Warning, "3V3 is too weak for this motor. Use 5V or a separate 5 V supply.".into());
                }
                if inputs.iter().any(|n| wired(*n)) || wired(v) {
                    if !wired(v) || !wired(g) {
                        say(p.id, Error, "This motor has no power. Wire VCC to 5V and GND to GND.".into());
                    } else if pads.gnd != Some(g) {
                        say(p.id, Error, "This part's GND is not joined to the board's GND, so its signals have no reference.".into());
                    }
                    let loose: Vec<&str> = ["IN1", "IN2", "IN3", "IN4"].into_iter().zip(inputs).filter(|i| !wired(i.1)).map(|i| i.0).collect();
                    if !loose.is_empty() {
                        say(p.id, Error, format!("Not connected: {}. This motor needs all four to turn.", loose.join(", ")));
                    }
                }
            }
            Kind::LedStrip => {
                let (v, g, i, o) = (net(p, "5V"), net(p, "GND"), net(p, "DIN"), net(p, "DOUT"));
                if ![v, g, i, o].iter().any(|n| wired(*n)) {
                    continue;
                }
                if Some(v) == pads.gnd && supply(g) {
                    say(p.id, Error, "5V and GND are swapped, which destroys these LEDs.".into());
                    continue;
                }
                if !wired(v) || !wired(g) {
                    say(p.id, Error, "This LED strip has no power. Wire 5V to 5V and GND to GND.".into());
                } else if pads.gnd != Some(g) {
                    say(p.id, Error, "This strip's GND is not joined to the board's GND, so the signal at DIN has no reference.".into());
                }
                if let Some(pin) = gpio_on(o) {
                    say(p.id, Error, format!("{pin} is wired to DOUT, where the colours leave the strip. Wire it to DIN."));
                } else if !wired(i) {
                    say(p.id, Error, "DIN is not connected, so this strip gets no colours.".into());
                }
                let most = p.value * 0.06;
                let volts = c.parts.iter().find(|q| q.kind == Kind::Battery && net(q, "+") == v).map(|q| q.value).or(regulated(v));
                if let Some(pin) = gpio_on(v) {
                    say(p.id, Error, format!("{pin} powers these LEDs. A pin gives {most} mA at most, as much as one of them can take. Use 5V."));
                } else if Some(v) == pads.v3 || volts.is_some_and(|v| v < 3.5) {
                    say(p.id, Error, "3.3 V is too little for these LEDs. Wire 5V to the 5V pin or a 5 V supply.".into());
                } else if let Some(v) = volts.filter(|v| *v > 5.5) {
                    say(p.id, Error, format!("{v} V destroys these LEDs. They take 5 V."));
                } else if Some(v) == pads.v5 && most > 0.5 && !has(v, Kind::Regulator) && !has(v, Kind::Battery) {
                    say(p.id, Warning, format!("All white, these LEDs take up to {most:.1} A, and USB gives about 0.5 A. Keep them dim, or give them a 5 V supply of their own."));
                }
            }
            Kind::LineSensor | Kind::LineArray => {
                let (v, g) = (net(p, "VCC"), net(p, "GND"));
                let outputs: &[&str] = if p.kind == Kind::LineSensor { &["DO", "AO"] } else { &["1", "2", "3", "4", "5", "6", "7", "8"] };
                if Some(v) == pads.gnd && supply(g) {
                    say(p.id, Error, "VCC and GND are swapped, which destroys this part.".into());
                } else if outputs.iter().any(|o| wired(net(p, o))) || wired(v) || wired(g) {
                    if !wired(v) || !wired(g) {
                        say(p.id, Error, "This part has no power, so it senses nothing. Wire VCC to 3V3 and GND to GND.".into());
                    } else if pads.gnd != Some(g) {
                        say(p.id, Error, "This part's GND is not joined to the board's GND, so its readings have no reference.".into());
                    }
                }
                if let Some(pin) = gpio_on(v) {
                    let amps = if p.kind == Kind::LineSensor { "about 20 mA" } else { "100 mA" };
                    say(p.id, if p.kind == Kind::LineSensor { Warning } else { Error },
                        format!("{pin} powers this part, which takes {amps}. A pin gives {most} mA at most; use 3V3."));
                }
                // Its outputs reach as high as its supply.
                let high = pads.v5 == Some(v) || regulated(v).map_or(has(v, Kind::Battery), |v| v > 3.6);
                let direct = outputs.iter().find_map(|o| gpio_on(net(p, o)).filter(|_| !has(net(p, o), Kind::Resistor)).map(|g| (o, g)));
                if let Some((o, pin)) = direct.filter(|_| high && tender) {
                    say(p.id, Error, format!("Output {o} puts up to 5 V on {pin}, which tolerates {logic} V. Power this part from 3V3."));
                }
            }
            _ => {}
        }
        if let Some(legs) = spi::legs(p.kind) {
            let (v, g) = (net(p, "VCC"), net(p, "GND"));
            if !tender && gpio_on(net(p, legs.sck)).or(gpio_on(net(p, legs.mosi))).is_some() {
                say(p.id, Warning, format!("This part is made for signals of 3.3 V, and the {who} gives {logic} V. Put a level shifter in between, or a resistor of 10 kΩ in each line."));
            }
            let mut lines = vec![(legs.sck, net(p, legs.sck)), (legs.mosi, net(p, legs.mosi))];
            for (line, n) in &lines {
                if Some(*n) == pads.gnd || supply(*n) {
                    say(p.id, Error, format!("{line} is wired to a supply or ground, so no data gets through."));
                }
            }
            lines.push((legs.select, net(p, legs.select)));
            // An input that floats works by luck.
            lines.extend(legs.signals.iter().filter(|s| !s.1).map(|s| (s.0, net(p, s.0))));
            if Some(v) == pads.gnd && (pads.v3 == Some(g) || pads.v5 == Some(g)) {
                say(p.id, Error, "VCC and GND are swapped, which destroys this part.".into());
            } else if wired(v) || wired(g) || lines.iter().any(|l| wired(l.1)) {
                if !wired(v) || !wired(g) {
                    say(p.id, Error, "This part has no power, so it does nothing. Wire VCC to 3V3 and GND to GND.".into());
                } else if pads.gnd != Some(g) {
                    say(p.id, Error, "This part's GND is not joined to the board's GND, so the two cannot talk.".into());
                } else if let Some(pin) = gpio_on(v) {
                    say(p.id, Error, format!("{pin} powers this part. A pin gives {most} mA at most; use 3V3."));
                } else if !supply(v) {
                    say(p.id, Warning, "VCC is not on a supply. Wire it to 3V3.".into());
                }
                let loose: Vec<&str> = lines.iter().filter(|l| !wired(l.1)).map(|l| l.0).collect();
                if !loose.is_empty() {
                    say(p.id, Error, format!("Not connected: {}. This part needs {} to talk to the board.", loose.join(", "),
                        if loose.len() == 1 { "it" } else { "them" }));
                }
            }
        }
    }

    // The code and the circuit should agree, once there is a circuit.
    if !c.wires.is_empty() {
        let onboard = match board.led {
            Led::Plain { gpio, .. } | Led::Rgb(gpio) => Some(gpio),
            Led::None => None,
        };
        let mut used: Vec<u8> = code.uses.iter().map(|u| u.gpio).collect();
        used.sort();
        used.dedup();
        for g in &used {
            let name = Name(*g, board);
            if Some(*g) != onboard && pads.gpio.get(g).is_some_and(|n| !wired(*n)) {
                let label = code.label(*g).unwrap_or_default();
                say(board_id, Warning, format!("Your code uses {name} ({label}), but nothing is wired to it."));
            }
        }
        // A library may start the usual bus by itself, for the parts on it.
        let (sda, scl) = board.default_i2c();
        let bus: Vec<usize> = c.parts.iter().filter(|p| i2c::address(p, &nets, &pads, board).is_some()).flat_map(|p| match p.kind {
            Kind::Own(own) => own.i2c.iter().flat_map(|b| [nets.of(p.id, b.sda), nets.of(p.id, b.scl)]).collect(),
            _ => vec![net(p, "SDA"), net(p, "SCL")],
        }).collect();
        for (g, n) in &pads.gpio {
            if code.i2c.is_empty() && [sda, scl].contains(g) && bus.contains(n) {
                continue;
            }
            if !used.is_empty() && wired(*n) && !used.contains(g) && !code.listed.contains(g) {
                say(board_id, Warning, format!("{} is wired, but your code never uses it.", Name(*g, board)));
            }
        }
    }
    out.sort_by_key(|f| f.severity);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BOARDS, by_id};
    use crate::circuit::End;
    use crate::project::Template;

    fn wire(c: &mut Circuit, b: &Board, x: (u32, &str), y: (u32, &str)) {
        let e = |c: &Circuit, (part, n): (u32, &str)| End { part, terminal: c.part(part).unwrap().terminal(n, b).unwrap() };
        let (x, y) = (e(c, x), e(c, y));
        assert!(c.connect(x, y, 0));
    }
    fn setup() -> (Circuit, &'static Board, u32) {
        let b = by_id("esp32-devkit-v1").unwrap();
        let c = Circuit::new(b);
        let id = c.board_part().unwrap().id;
        (c, b, id)
    }
    fn text(c: &Circuit, b: &Board) -> String {
        check(c, b, &Default::default()).iter().map(|f| f.message.clone()).collect::<Vec<_>>().join("\n")
    }

    /// Starter circuits must match both the rules and the code they ship with.
    #[test]
    fn starters_are_clean() {
        for b in BOARDS {
            for t in Template::ALL.into_iter().filter(|t| t.fits(b)) {
                let ext = if t == Template::RustBlink { "main.rs" } else { "main.cpp" };
                let code = pins::analyze(&[(ext.into(), t.main_source(b))], b);
                let f = check(&Circuit::starter(t, b), b, &code);
                assert!(f.is_empty(), "{t:?} on {}: {f:?}", b.id);
            }
        }
    }

    #[test]
    fn analog_chips() {
        let (c, b, id) = setup();
        let with = |kind, model: usize, wires: &[(&str, &str)]| {
            let mut c = c.clone();
            let p = c.add(kind, 40, 40);
            c.part_mut(p).unwrap().model = model;
            wires.iter().for_each(|(x, y)| wire(&mut c, b, (p, x), (id, y)));
            text(&c, b)
        };
        let on = |supply: &'static str| [("VCC", supply), ("GND", "GND"), ("1IN+", "GPIO25"), ("1IN-", "GPIO26"), ("1OUT", "GPIO34")];
        assert_eq!(with(Kind::OpAmp, 0, &on("3V3")), "");
        assert_eq!(with(Kind::OpAmp, 1, &[]), "");
        // An LM358 only reaches 3.7 V, and a comparator nothing by itself.
        assert_eq!(with(Kind::Comparator, 0, &on("5V")), "");
        for (kind, model, wires, want) in [
            (Kind::OpAmp, 1, &on("5V")[..], "can put 5.0 V on GPIO34"),
            (Kind::OpAmp, 0, &on("3V3")[1..], "has no power. Wire VCC (leg 8) to 3V3 or 5V"),
            (Kind::OpAmp, 0, &[&on("3V3")[..3], &on("3V3")[4..]].concat(), "Nothing is wired to 1IN-, so 1OUT"),
            (Kind::Comparator, 0, &[&on("3V3")[..4], &[("1OUT", "3V3")]].concat(), "straight to a supply"),
            (Kind::Timer, 0, &[("VCC", "3V3"), ("GND", "GND")], "needs at least 4.5 V at VCC and gets 3.3 V. A TLC555"),
            (Kind::Timer, 1, &[("VCC", "3V3"), ("GND", "GND"), ("OUT", "GPIO34"), ("TRIG", "GPIO25"), ("THR", "GPIO26")], "Nothing is wired to RST"),
        ] {
            let got = with(kind, model, wires);
            assert!(got.contains(want), "{kind:?} {wires:?}: {got}");
        }
    }

    #[test]
    fn logic_chips() {
        let (c, b, id) = setup();
        let with = |kind, model: usize, wires: &[(&str, &str)]| {
            let mut c = c.clone();
            let p = c.add(kind, 40, 40);
            c.part_mut(p).unwrap().model = model;
            wires.iter().for_each(|(x, y)| wire(&mut c, b, (p, x), (id, y)));
            text(&c, b)
        };
        let out = [("VCC", "3V3"), ("GND", "GND"), ("OE", "GND"), ("SRCLR", "3V3"), ("SER", "GPIO23"), ("SRCLK", "GPIO18"), ("RCLK", "GPIO5")];
        let and = |i: usize, to: &'static str| {
            let mut w = out;
            w[i].1 = to;
            w
        };
        let five = [("VCC", "5V"), ("GND", "GND"), ("1OE", "GND"), ("1A", "GPIO4")];
        let gate = [("VCC", "3V3"), ("GND", "GND"), ("1A", "GPIO4"), ("1B", "GPIO5"), ("1Y", "GPIO16")];
        // Right ones.
        assert_eq!(with(Kind::ShiftRegister, 0, &out), "");
        assert_eq!(with(Kind::ShiftRegister, 1, &and(0, "5V")), "");
        assert_eq!(with(Kind::Gates, 7, &five), "");
        assert_eq!(with(Kind::Gates, 0, &gate), "");
        assert_eq!(with(Kind::Gates, 0, &[]), "");
        // Wrong ones.
        let mut hot = gate;
        hot[0].1 = "5V";
        for (kind, model, wires, want) in [
            (Kind::ShiftRegister, 0, &and(0, "5V")[..], "wants 3.5 V for a high level, and the ESP32 gives 3.3 V to SRCLK, RCLK, SER"),
            (Kind::ShiftRegister, 1, &out, "needs 5 V at VCC"),
            (Kind::ShiftRegister, 0, &out[1..], "has no power. Wire VCC (leg 16) to 3V3"),
            (Kind::ShiftRegister, 0, &[&out[..1], &out[2..]].concat(), "has no power"),
            (Kind::ShiftRegister, 0, &[&out[..2], &out[3..]].concat(), "by chance: OE."),
            (Kind::ShiftRegister, 0, &and(0, "GPIO4"), "GPIO4 powers this chip"),
            (Kind::Gates, 0, &hot, "Output 1Y puts 5 V on GPIO16"),
            (Kind::Gates, 0, &gate[..3], "by chance: 1B."),
            (Kind::Gates, 0, &[&gate[..4], &[("1Y", "GND")]].concat(), "Output 1Y is wired straight"),
            (Kind::Gates, 7, &[&five[..2], &five[3..]].concat(), "by chance: 1OE"),
        ] {
            let got = with(kind, model, wires);
            assert!(got.contains(want), "{kind:?} {wires:?}: {got}");
        }
        // A button alone does not hold an input, but with a resistor it does.
        let mut c = c.clone();
        let (p, s, r) = (c.add(Kind::Gates, 40, 40), c.add(Kind::Button, 40, 60), c.add(Kind::Resistor, 40, 80));
        c.part_mut(p).unwrap().model = 4;
        for (x, y) in [((p, "VCC"), (id, "3V3")), ((p, "GND"), (id, "GND")), ((p, "1A"), (s, "1")), ((s, "2"), (id, "GND")), ((p, "1Y"), (id, "GPIO4"))] {
            wire(&mut c, b, x, y);
        }
        assert!(text(&c, b).contains("by chance: 1A."), "{}", text(&c, b));
        wire(&mut c, b, (r, "1"), (p, "1A"));
        wire(&mut c, b, (r, "2"), (id, "3V3"));
        assert_eq!(text(&c, b), "");
    }

    #[test]
    fn regulators_relays_and_line_sensors() {
        let (c, b, id) = setup();
        let with = |kind, model: usize, wires: &[(&str, &str)]| {
            let mut c = c.clone();
            let p = c.add(kind, 40, 40);
            c.part_mut(p).unwrap().model = model;
            wires.iter().for_each(|(x, y)| wire(&mut c, b, (p, x), (id, y)));
            text(&c, b)
        };
        // Right ones.
        assert_eq!(with(Kind::Relay, 1, &[("VCC", "5V"), ("GND", "GND"), ("IN", "GPIO4")]), "");
        assert_eq!(with(Kind::Regulator, 2, &[("IN", "5V"), ("GND", "GND")]), "");
        assert_eq!(with(Kind::LineSensor, 0, &[("VCC", "3V3"), ("GND", "GND"), ("DO", "GPIO4"), ("AO", "GPIO34")]), "");
        assert_eq!(with(Kind::LineArray, 0, &[("VCC", "3V3"), ("GND", "GND"), ("1", "GPIO34")]), "");
        // Wrong ones.
        for (kind, model, wires, want) in [
            (Kind::Relay, 0, &[("VCC", "5V"), ("GND", "GND"), ("IN", "GPIO4")][..], "too little to switch the relay off"),
            (Kind::Relay, 1, &[("VCC", "3V3"), ("GND", "GND"), ("IN", "GPIO4")], "too little for this relay's 5 V coil"),
            (Kind::Relay, 1, &[("VCC", "GPIO5"), ("GND", "GND"), ("IN", "GPIO4")], "GPIO5 powers this relay"),
            (Kind::Relay, 1, &[("IN", "GPIO4")], "has no power"),
            (Kind::Relay, 1, &[("VCC", "5V"), ("GND", "GND")], "nothing switches"),
            (Kind::Relay, 1, &[("VCC", "GND"), ("GND", "5V")], "swapped"),
            (Kind::Regulator, 0, &[("IN", "5V"), ("GND", "GND")], "at least 7.0 V"),
            (Kind::Regulator, 0, &[("OUT", "3V3")], "needs its input"),
            (Kind::Regulator, 0, &[("IN", "5V"), ("GND", "GND"), ("OUT", "GPIO4")], "GPIO4 is wired to 5 V"),
            (Kind::Regulator, 0, &[("IN", "5V"), ("GND", "GND"), ("OUT", "3V3")], "on the 3V3 pin destroys"),
            (Kind::LineSensor, 0, &[("VCC", "5V"), ("GND", "GND"), ("AO", "GPIO34")], "Output AO puts up to 5 V on GPIO34"),
            (Kind::LineSensor, 0, &[("AO", "GPIO34")], "has no power"),
            (Kind::LineArray, 0, &[("VCC", "GPIO4"), ("GND", "GND"), ("8", "GPIO34")], "takes 100 mA"),
        ] {
            let got = with(kind, model, wires);
            assert!(got.contains(want), "{kind:?} {wires:?}: {got}");
        }
    }

    #[test]
    fn led_strips() {
        let with = |leds: f64, wires: &[(&str, &str)]| {
            let (mut c, b, id) = setup();
            let s = c.add(Kind::LedStrip, 40, 40);
            c.part_mut(s).unwrap().value = leds;
            for (x, y) in wires {
                wire(&mut c, b, (s, x), (id, y));
            }
            text(&c, b)
        };
        let good = [("5V", "5V"), ("GND", "GND"), ("DIN", "GPIO5")];
        assert_eq!(with(8., &good), "");
        assert!(with(60., &good).contains("up to 3.6 A"));
        for (wires, what) in [
            (&[("DIN", "GPIO5")][..], "no power"),
            (&[("5V", "5V"), ("GND", "GND")], "DIN is not connected"),
            (&[("5V", "5V"), ("GND", "GND"), ("DOUT", "GPIO5")], "Wire it to DIN"),
            (&[("5V", "3V3"), ("GND", "GND"), ("DIN", "GPIO5")], "too little"),
            (&[("5V", "GPIO4"), ("GND", "GND"), ("DIN", "GPIO5")], "GPIO4 powers"),
            (&[("5V", "GND"), ("GND", "5V"), ("DIN", "GPIO5")], "swapped"),
        ] {
            assert!(with(8., wires).contains(what), "{what}: {}", with(8., wires));
        }
    }

    /// A NEMA 17 on a driver, wired as it should be.
    fn stepper(model: usize) -> (Circuit, &'static Board, u32, u32, u32) {
        let (mut c, b, id) = setup();
        let (d, m) = (c.add(Kind::StepperDriver, 40, 40), c.add(Kind::Stepper, 40, 60));
        let (bat, cap) = (c.add(Kind::Battery, 60, 40), c.add(Kind::Capacitor, 60, 60));
        c.part_mut(d).unwrap().model = model;
        c.part_mut(bat).unwrap().value = 12.;
        for (x, y) in [((bat, "+"), (d, "VMOT")), ((bat, "-"), (d, "GND")), ((cap, "+"), (d, "VMOT")), ((cap, "-"), (d, "GND")),
            ((d, "GND"), (id, "GND")), ((d, "RST"), (d, "SLP")), ((d, "SLP"), (id, "3V3")), ((d, "STEP"), (id, "GPIO26")), ((d, "DIR"), (id, "GPIO27"))] {
            wire(&mut c, b, x, y);
        }
        let outputs = if model == 0 { wire(&mut c, b, (d, "VDD"), (id, "3V3")); ["1A", "1B", "2A", "2B"] } else { ["A1", "A2", "B1", "B2"] };
        for (o, e) in outputs.into_iter().zip(["A+", "A-", "B+", "B-"]) {
            wire(&mut c, b, (d, o), (m, e));
        }
        (c, b, id, d, m)
    }

    #[test]
    fn stepper_drivers() {
        for model in [0, 1] {
            let (c, b, id, d, m) = stepper(model);
            assert_eq!(text(&c, b), "", "model {model}");
            let without = |leg: &str| {
                let mut c = c.clone();
                let end = End { part: d, terminal: c.part(d).unwrap().terminal(leg, b).unwrap() };
                c.wires.retain(|w| w.a != end && w.b != end);
                text(&c, b)
            };
            assert!(without("RST").contains(if model == 0 { "Join it to SLP" } else { "sleeps until" }), "{}", without("RST"));
            assert!(without("VMOT").contains("VMOT has no supply"));
            // A coil split between the two outputs.
            let mut c = c.clone();
            let end = |c: &Circuit, n| End { part: m, terminal: c.part(m).unwrap().terminal(n, b).unwrap() };
            let (x, y) = (end(&c, "A-"), end(&c, "B+"));
            for w in &mut c.wires {
                if w.b == x { w.b = y } else if w.b == y { w.b = x }
            }
            assert!(text(&c, b).contains("cannot turn like this"));
            let bat = c.parts.iter().find(|p| p.kind == Kind::Battery).unwrap().id;
            c.part_mut(bat).unwrap().value = 5.;
            assert!(text(&c, b).contains("too little"));
            wire(&mut c, b, (m, "A+"), (id, "GPIO4"));
            assert!(text(&c, b).contains("GPIO4 is wired to this motor"));
        }
    }

    #[test]
    fn a_regulator_counts_as_a_supply() {
        let (mut c, b, id) = setup();
        let (u, bat, o) = (c.add(Kind::Regulator, 40, 40), c.add(Kind::Battery, 40, 60), c.add(Kind::Oled, 40, 80));
        c.part_mut(u).unwrap().model = 2;
        for (x, y) in [((bat, "+"), (u, "IN")), ((bat, "-"), (id, "GND")), ((u, "GND"), (id, "GND")), ((u, "OUT"), (o, "VCC")),
            ((o, "GND"), (id, "GND")), ((o, "SDA"), (id, "GPIO21")), ((o, "SCL"), (id, "GPIO22"))] {
            wire(&mut c, b, x, y);
        }
        assert_eq!(text(&c, b), "");
        c.part_mut(bat).unwrap().value = 24.;
        assert!(text(&c, b).contains("24 V destroys this regulator"));
    }

    #[test]
    fn led_without_resistor() {
        let (mut c, b, id) = setup();
        let l = c.add(Kind::Led, 40, 40);
        wire(&mut c, b, (id, "GPIO4"), (l, "A"));
        wire(&mut c, b, (l, "K"), (id, "GND"));
        assert!(text(&c, b).contains("no resistor"));
    }

    #[test]
    fn motor_on_a_pin_and_missing_flyback() {
        let (mut c, b, id) = setup();
        let m = c.add(Kind::DcMotor, 40, 40);
        wire(&mut c, b, (id, "GPIO4"), (m, "+"));
        assert!(text(&c, b).contains("drives this motor directly"));

        let (mut c, b, id) = setup();
        let m = c.add(Kind::DcMotor, 40, 40);
        let q = c.add(Kind::NMosfet, 60, 40);
        wire(&mut c, b, (q, "D"), (m, "-"));
        wire(&mut c, b, (q, "G"), (id, "GPIO4"));
        assert!(text(&c, b).contains("flyback") && text(&c, b).contains("gate floats"));
        let d = c.add(Kind::Diode, 60, 60);
        wire(&mut c, b, (d, "A"), (m, "-"));
        wire(&mut c, b, (d, "K"), (m, "+"));
        assert!(!text(&c, b).contains("flyback"));
        c.part_mut(q).unwrap().model = 2;
        assert!(text(&c, b).contains("IRF540N needs"));
    }

    /// The tilt level's faults after moving some of its wires.
    fn level(change: impl FnOnce(&mut Circuit, &Board, u32, u32)) -> String {
        let b = by_id("esp32-devkit-v1").unwrap();
        let mut c = Circuit::starter(Template::Level, b);
        let id = |kind| c.parts.iter().find(|p| p.kind == kind).unwrap().id;
        let (oled, motion) = (id(Kind::Oled), id(Kind::MotionSensor));
        change(&mut c, b, oled, motion);
        let code = pins::analyze(&[("main.cpp".into(), Template::Level.main_source(b))], b);
        check(&c, b, &code).iter().map(|f| f.message.clone()).collect::<Vec<_>>().join("\n")
    }
    fn unplug(c: &mut Circuit, b: &Board, part: u32, name: &str) {
        let e = End { part, terminal: c.part(part).unwrap().terminal(name, b).unwrap() };
        c.wires.retain(|w| w.a != e && w.b != e);
    }

    #[test]
    fn i2c_miswiring_is_named() {
        assert_eq!(level(|_, _, _, _| {}), "");
        let swapped = level(|c, b, _, m| {
            let esp = c.board_part().unwrap().id;
            for (name, gpio) in [("SDA", "GPIO22"), ("SCL", "GPIO21")] {
                unplug(c, b, m, name);
                wire(c, b, (m, name), (esp, gpio));
            }
        });
        assert!(swapped.contains("swapped: your code has SDA on GPIO21"), "{swapped}");
        assert!(level(|c, b, o, _| unplug(c, b, o, "VCC")).contains("no power"));
        assert!(level(|c, b, o, _| unplug(c, b, o, "SCL")).contains("SCL is not connected"));
        assert!(level(|c, b, _, m| {
            let esp = c.board_part().unwrap().id;
            unplug(c, b, m, "SDA");
            wire(c, b, (m, "SDA"), (esp, "GPIO25"));
        }).contains("but your code starts I2C on GPIO21 and GPIO22"));
        assert!(level(|c, b, o, _| wire(c, b, (o, "SDA"), (o, "GND"))).contains("blocks the whole"));
    }

    #[test]
    fn equal_addresses_clash_until_one_changes() {
        let twins = |fix: bool| level(move |c, b, _, m| {
            let two = c.add(Kind::MotionSensor, 60, 40);
            for name in ["VCC", "GND", "SDA", "SCL"] {
                wire(c, b, (two, name), (m, name));
            }
            if fix {
                wire(c, b, (two, "AD0"), (two, "VCC"));
            }
        });
        assert!(twins(false).contains("both have the address 0x68"), "{}", twins(false));
        assert_eq!(twins(true), "");
    }

    #[test]
    fn laser_sensors_share_a_bus_only_with_xshut() {
        let (mut c, b, esp) = setup();
        let first = c.add(Kind::LaserSensor, 40, 40);
        assert_eq!(text(&c, b), "", "nothing is wired yet");
        wire(&mut c, b, (esp, "GPIO21"), (first, "SDA"));
        assert!(text(&c, b).contains("Wire VIN to 3V3") && text(&c, b).contains("SCL is not connected"), "{}", text(&c, b));
        for (pad, leg) in [("GPIO22", "SCL"), ("3V3", "VIN"), ("GND", "GND")] {
            wire(&mut c, b, (esp, pad), (first, leg));
        }
        assert_eq!(text(&c, b), "");
        let second = c.add(Kind::LaserSensor, 60, 40);
        for leg in ["VIN", "GND", "SDA", "SCL"] {
            wire(&mut c, b, (first, leg), (second, leg));
        }
        assert!(text(&c, b).contains("both have the address 0x29") && text(&c, b).contains("setAddress"), "{}", text(&c, b));
        let mut low = c.clone();
        wire(&mut low, b, (esp, "GND"), (second, "XSHUT"));
        assert!(text(&low, b).contains("keeps this part off"));
        wire(&mut c, b, (esp, "GPIO16"), (second, "XSHUT"));
        assert_eq!(text(&c, b), "", "one that can be switched off is enough");
        wire(&mut c, b, (esp, "GPIO17"), (second, "GPIO1"));
        assert_eq!(text(&c, b), "", "its interrupt pin works");
    }

    #[test]
    fn five_volts_are_too_much_around_a_laser_sensor() {
        let (mut c, b, esp) = setup();
        let s = c.add(Kind::LaserSensor, 40, 40);
        for (pad, leg) in [("GPIO21", "SDA"), ("GPIO22", "SCL"), ("5V", "VIN"), ("GND", "GND"), ("5V", "XSHUT")] {
            wire(&mut c, b, (esp, pad), (s, leg));
        }
        let said = text(&c, b);
        assert!(said.contains("pulls SDA and SCL up to VIN") && said.contains("XSHUT is wired to 5 V"), "{said}");
    }

    #[test]
    fn text_displays_with_i2c() {
        let (mut c, b, esp) = setup();
        let s = c.add(Kind::LcdI2c, 40, 40);
        assert_eq!(text(&c, b), "", "nothing is wired yet");
        wire(&mut c, b, (esp, "GPIO21"), (s, "SDA"));
        assert!(text(&c, b).contains("no power") && text(&c, b).contains("SCL is not connected"), "{}", text(&c, b));
        wire(&mut c, b, (esp, "GPIO22"), (s, "SCL"));
        wire(&mut c, b, (esp, "GND"), (s, "GND"));
        let mut five = c.clone();
        wire(&mut five, b, (esp, "5V"), (s, "VCC"));
        assert!(text(&five, b).contains("level shifter for I2C"), "{}", text(&five, b));
        wire(&mut c, b, (esp, "3V3"), (s, "VCC"));
        assert_eq!(text(&c, b), "");
        // The library starts I2C, though the sketch never says so.
        let swapped = |sketch: &str| check(&c, b, &pins::analyze(&[("main.cpp".into(), sketch.into())], b)).iter().any(|f| f.message.contains("swapped"));
        assert!(!swapped("#include <LiquidCrystal_I2C.h>\nLiquidCrystal_I2C lcd(0x27, 16, 2);"));
        assert!(swapped("#include <LiquidCrystal_I2C.h>\nvoid setup() { Wire.begin(22, 21); }"));
        let second = c.add(Kind::LcdI2c, 80, 40);
        for leg in ["VCC", "GND", "SDA", "SCL"] {
            wire(&mut c, b, (s, leg), (second, leg));
        }
        assert!(text(&c, b).contains("both have the address 0x27") && text(&c, b).contains("other address"), "{}", text(&c, b));
        c.part_mut(second).unwrap().model = 3;
        assert_eq!(text(&c, b), "");
    }

    #[test]
    fn text_displays_on_pins() {
        let good = [("VSS", "GND"), ("VDD", "5V"), ("V0", "GND"), ("RS", "GPIO16"), ("RW", "GND"), ("E", "GPIO17"),
            ("D4", "GPIO18"), ("D5", "GPIO19"), ("D6", "GPIO21"), ("D7", "GPIO22"), ("A", "5V"), ("K", "GND")];
        // With one leg somewhere else, or nowhere.
        let with = |leg: &str, to: Option<&str>| {
            let (mut c, b, id) = setup();
            let s = c.add(Kind::Lcd, 40, 40);
            for (x, y) in good.iter().filter(|w| w.0 != leg).copied().chain(to.map(|to| (leg, to))) {
                wire(&mut c, b, (s, x), (id, y));
            }
            text(&c, b)
        };
        assert_eq!(with("", None), "");
        for (leg, to, what) in [
            ("VDD", None, "no power"), ("VSS", None, "no power"), ("VDD", Some("3V3"), "made for 5 V"), ("VDD", Some("GPIO4"), "GPIO4 powers"),
            ("RW", None, "RW is not on ground"), ("RW", Some("3V3"), "RW is not on ground"), ("RW", Some("GPIO4"), "When GPIO4 takes RW high"),
            ("D6", None, "Not connected: D6."), ("E", None, "Not connected: E."), ("V0", None, "V0 sets the contrast"), ("D0", Some("GPIO4"), "Not connected: D1, D2, D3."),
        ] {
            assert!(with(leg, to).contains(what), "{leg} {to:?}: {}", with(leg, to));
        }
    }

    #[test]
    fn battery_needs_common_ground() {
        let (mut c, b, id) = setup();
        let bat = c.add(Kind::Battery, 50, 40);
        let m = c.add(Kind::DcMotor, 60, 40);
        wire(&mut c, b, (bat, "+"), (m, "+"));
        assert!(text(&c, b).contains("share no ground"));
        wire(&mut c, b, (bat, "-"), (id, "GND"));
        assert!(!text(&c, b).contains("share no ground"));
        wire(&mut c, b, (bat, "+"), (id, "3V3"));
        assert!(text(&c, b).contains("destroys"));
    }

    #[test]
    fn a_colour_display_needs_all_its_lines() {
        let (mut c, b, id) = setup();
        let d = c.add(Kind::Tft, 40, 40);
        assert_eq!(text(&c, b), "", "nothing is wired yet");
        for (pad, leg) in [("GPIO18", "SCK"), ("GPIO23", "MOSI"), ("GPIO5", "CS")] {
            wire(&mut c, b, (id, pad), (d, leg));
        }
        let said = text(&c, b);
        assert!(said.contains("has no power") && said.contains("Not connected: DC."), "{said}");
        for (pad, leg) in [("GPIO2", "DC"), ("3V3", "VCC"), ("GND", "GND")] {
            wire(&mut c, b, (id, pad), (d, leg));
        }
        assert_eq!(text(&c, b), "");
        wire(&mut c, b, (id, "GND"), (d, "MOSI"));
        assert!(text(&c, b).contains("MOSI is wired to a supply or ground"));
    }
}
