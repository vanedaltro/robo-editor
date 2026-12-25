//! Where the scope and the logic analyser get their signals.

use crate::capture::{Analog, Channels, Digital};
use crate::circuit::End;
use crate::probe::{Capture, Samples};

/// A place in the simulated circuit to put a probe on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Point {
    /// The level of a GPIO, with the time of each change.
    Level(u8),
    /// The voltage at a terminal of a part.
    Volts(End),
}

/// A capture from a second ESP32, with the trigger at time 0. `scale` turns
/// volts at the pin into volts at the signal, for a resistor divider.
pub fn from_probe(capture: &Capture, scale: f64) -> Channels {
    let mut out = Channels::default();
    match &capture.samples {
        Samples::Digital(d) => for c in &d.channels {
            let mut line = Digital::new(format!("GPIO{}", c.pin), c.edges.len().max(1));
            for (at, level) in &c.edges {
                line.push(*at, *level);
            }
            line.advance(d.end_ns);
            out.digital.push(line);
        },
        Samples::Analog(a) => for c in &a.channels {
            let mut line = Analog::new(format!("GPIO{}", c.pin), c.volts.len().max(1));
            for (i, v) in c.volts.iter().enumerate() {
                line.push(c.start_ns + (i as f64 * a.period_ns).round() as i64, v * scale);
            }
            out.analog.push(line);
        },
    }
    out
}
