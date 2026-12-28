//! Everything digital between the sketch and the parts of the circuit.

use crate::board::Board;
use crate::circuit::Circuit;
use crate::engine::{Frame, Pin};
use crate::{i2c, spi};

pub struct Buses {
    i2c: i2c::Bus,
    spi: spi::Bus,
    pub board: &'static Board,
}

impl Buses {
    pub fn new(circuit: &Circuit, board: &'static Board) -> Self {
        Self { i2c: i2c::Bus::new(circuit, board), spi: spi::Bus::new(circuit, board), board }
    }

    pub fn set_circuit(&mut self, circuit: &Circuit) {
        self.i2c.set_circuit(circuit);
        self.spi.set_circuit(circuit);
    }

    pub fn restart(&mut self) {
        self.i2c.restart();
        self.spi.restart();
    }

    /// See [`crate::engine::Engine::hold_low`].
    pub fn low(&self) -> Vec<u32> {
        self.i2c.low()
    }

    /// See [`crate::engine::Engine::set_registers`].
    pub fn registers(&self) -> Vec<(u32, Vec<f64>)> {
        self.i2c.registers()
    }

    /// Follows the engine by one step, through the voltages in its frame.
    pub fn follow(&mut self, frame: &mut Frame, dt: f64) {
        self.i2c.follow(frame, dt);
        self.spi.follow(frame);
    }

    /// Takes what the sketch does with a pin, which some parts must know before the next step.
    pub fn pin(&mut self, gpio: u8, pin: Pin) {
        self.i2c.pin(gpio, pin);
    }

    /// Pins that a sketch may use for SPI without the hardware.
    pub fn wires(&self) -> String {
        self.spi.wires()
    }

    /// Whether the request is for a bus, and what goes back to the sketch.
    pub fn answer(&mut self, request: &str) -> Option<Option<String>> {
        match request.split_at_checked(2)? {
            ("I ", rest) => Some(self.i2c.answer(rest)),
            ("D ", rest) => Some(self.spi.answer(rest)),
            _ => None,
        }
    }
}
