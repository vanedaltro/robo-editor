//! Finds wiring that would fail or damage something, and wiring that does not
//! match the code.

use crate::board::{Board, Led, Pad};
use crate::circuit::{Circuit, Device, Kind, Nets, Part, board_pad};
use crate::pins::{self, Severity};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub part: u32,
    pub severity: Severity,
    pub message: String,
}

/// The nets of the ESP32 board's pads.
pub struct Pads {
    pub gpio: BTreeMap<u8, usize>,
    pub gnd: Option<usize>,
    pub v3: Option<usize>,
    pub v5: Option<usize>,
}

pub fn pads(c: &Circuit, nets: &Nets, board: &Board) -> Pads {
    let mut p = Pads { gpio: BTreeMap::new(), gnd: None, v3: None, v5: None };
    if let Some(b) = c.board_part() {
        for t in 0..b.terminal_count(board) {
            let net = nets.of(b.id, t);
            match board_pad(board, t) {
                Some(Pad::Io(n)) => drop(p.gpio.insert(n, net)),
                Some(Pad::Gnd) => p.gnd = Some(net),
                Some(Pad::V3) => p.v3 = Some(net),
                Some(Pad::V5) => p.v5 = Some(net),
                _ => {}
            }
        }
    }
    p
}

pub fn check(c: &Circuit, board: &Board, code: &pins::Report) -> Vec<Fault> {
    let nets = c.nets(board);
    let pads = pads(c, &nets, board);
    let mut out: Vec<Fault> = Vec::new();
    let mut say = |part: u32, severity, message: String| out.push(Fault { part, severity, message });
    let net = |p: &Part, name: &str| p.terminal(name, board).map(|t| nets.of(p.id, t)).unwrap_or(usize::MAX);
    let gpio_on = |n: usize| pads.gpio.iter().find(|(_, x)| **x == n).map(|(g, _)| *g);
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
    let board_id = c.board_part().map_or(0, |b| b.id);
    use Severity::*;

    if let Some(g) = pads.gnd
        && (pads.v3 == Some(g) || pads.v5 == Some(g))
    {
        say(board_id, Error, "A supply pin is shorted to ground.".into());
    }
    if pads.v3.is_some() && pads.v3 == pads.v5 {
        say(board_id, Error, "3V3 and 5V are joined, which destroys the ESP32.".into());
    }
    for (g, n) in &pads.gpio {
        if Some(*n) == pads.v5 {
            say(board_id, Error, format!("GPIO{g} is wired to 5 V. ESP32 pins tolerate 3.3 V."));
        }
    }

    for p in &c.parts {
        let name = p.kind.spec().name;
        match p.kind {
            Kind::Battery => {
                let (plus, minus) = (net(p, "+"), net(p, "-"));
                if plus == minus {
                    say(p.id, Error, "The battery is short-circuited.".into());
                }
                if let Some(g) = gpio_on(plus).filter(|_| p.value > 3.6) {
                    say(p.id, Error, format!("GPIO{g} is wired to the battery. ESP32 pins tolerate 3.3 V."));
                }
                if Some(plus) == pads.v3 && p.value > 3.6 {
                    say(p.id, Error, format!("{} V on the 3V3 pin destroys the ESP32. Use the 5V pin with 5 V.", p.value));
                }
                if Some(plus) == pads.v5 && p.value > 5.5 {
                    say(p.id, Warning, format!("{} V is more than the 5V pin expects. Use a 5 V regulator.", p.value));
                }
                if (wired(plus) || wired(minus)) && pads.gnd.is_some_and(|g| g != minus) {
                    say(p.id, Error, "The battery and the board share no ground. Join the battery's - to GND, or signals have no reference.".into());
                }
            }
            Kind::Led => {
                let (a, k) = (net(p, "A"), net(p, "K"));
                let source = |n: usize| gpio_on(n).is_some() || Some(n) == pads.v3 || Some(n) == pads.v5 || Some(n) == pads.gnd
                    || has(n, Kind::Battery);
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
                        say(p.id, Error, format!("GPIO{g} drives this motor directly. A pin gives 40 mA at most and a motor takes far more. Use a transistor or motor driver."));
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
                    say(p.id, Error, format!("GPIO{pin} powers this servo. A pin gives 40 mA at most; use 5 V."));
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
                        say(p.id, Warning, format!("The {} needs about 10 V on its gate, so 3.3 V from GPIO{g} barely turns it on. Use a logic-level type.",
                            p.model().map_or(name, |m| m.name)));
                    }
                    if !has(gate, Kind::Resistor) {
                        say(p.id, Warning, "The gate floats while the ESP32 boots, so the load may twitch. Add 10 kΩ from gate to source.".into());
                    }
                } else if !wired(gate) && (wired(net(p, "D")) || wired(net(p, "S"))) {
                    say(p.id, Warning, "The gate is not connected.".into());
                }
            }
            Kind::Npn | Kind::Pnp => {
                if let Some(g) = gpio_on(net(p, "B")) {
                    say(p.id, Error, format!("GPIO{g} drives the base without a resistor, which overloads the pin. Put 1 kΩ in series."));
                }
            }
            Kind::Ultrasonic => {
                let v5 = pads.v5 == Some(net(p, "VCC")) || has(net(p, "VCC"), Kind::Battery);
                if let Some(g) = gpio_on(net(p, "ECHO")).filter(|_| v5 && !has(net(p, "ECHO"), Kind::Resistor)) {
                    say(p.id, Error, format!("ECHO puts 5 V on GPIO{g}, which tolerates 3.3 V. Use a 1 kΩ and 2 kΩ divider."));
                }
            }
            Kind::Esc => {
                if wired(net(p, "SIG")) && !wired(net(p, "GND")) {
                    say(p.id, Warning, "Connect the ESC's signal ground to the board's GND.".into());
                }
                if let Some(g) = [net(p, "U"), net(p, "V"), net(p, "W")].into_iter().find_map(gpio_on) {
                    say(p.id, Error, format!("GPIO{g} is wired to a motor phase and will be destroyed."));
                }
            }
            Kind::Brushless => {
                let phases = [net(p, "U"), net(p, "V"), net(p, "W")];
                if phases.iter().any(|n| wired(*n)) && !phases.iter().all(|n| has(*n, Kind::Esc)) {
                    say(p.id, Error, "A brushless motor needs all three wires on an ESC. It cannot run from a pin or battery.".into());
                }
            }
            _ => {}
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
            if Some(*g) != onboard && pads.gpio.get(g).is_some_and(|n| !wired(*n)) {
                let label = code.label(*g).unwrap_or_default();
                say(board_id, Warning, format!("Your code uses GPIO{g} ({label}), but nothing is wired to it."));
            }
        }
        for (g, n) in &pads.gpio {
            if !used.is_empty() && wired(*n) && !used.contains(g) {
                say(board_id, Warning, format!("GPIO{g} is wired, but your code never uses it."));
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
            for t in Template::ALL {
                let ext = if t == Template::RustBlink { "main.rs" } else { "main.cpp" };
                let code = pins::analyze(&[(ext.into(), t.main_source(b))], b);
                let f = check(&Circuit::starter(t, b), b, &code);
                assert!(f.is_empty(), "{t:?} on {}: {f:?}", b.id);
            }
        }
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
}
