//! Runs Arduino sketches where no C++ compiler exists, such as in a web page.
//!
//! This is an interpreter for the C++ that hobby sketches use. The desktop app does not
//! need it: there, `sim` compiles the real code. What this one does not know, it says
//! before the sketch starts, so nothing runs that would do something else on a board.
//!
//! `lex` and `parse` read the sketch, `gen` and `expr` check it and make a list of simple
//! operations, and `vm` runs those with the pins in `hw`. The Arduino library itself is in
//! `lib`, in the same C++, on top of the functions in `native`.
//!
//! Nothing here uses threads, files or the clock of the computer. A sketch gets a certain
//! time with each step, and everything it does takes a part of that.

mod ast;
mod code;
mod expr;
mod r#gen;
mod hw;
mod lex;
mod memory;
mod native;
mod parse;
pub mod part;
#[cfg(test)]
pub(crate) mod tests;
mod text;
mod types;
mod vm;

use crate::board::{Board, Chip, Led};
use crate::engine::{Pin, Sensed};
use crate::i2c::Bus;
use lex::Pos;
use std::collections::BTreeMap;

/// Something wrong in a sketch. Line and column count from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub message: String,
}

/// What a sketch did in one step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// The pins at the start of the step.
    pub pins: BTreeMap<u8, Pin>,
    /// Every change since, with its seconds from the start.
    pub changes: Vec<(f64, u8, Pin)>,
    /// What the serial monitor shows.
    pub lines: Vec<String>,
    /// Why the sketch stopped, if it did.
    pub ended: Option<String>,
    /// Colours given to addressable LEDs, as red, green and blue.
    pub pixels: Vec<(u8, Vec<u8>)>,
    /// The states that drawn state machines went to, by the machine's name.
    pub machines: Vec<(String, usize)>,
    /// Whether the chip sleeps at the end of the step.
    pub sleep: crate::power::Sleep,
}

impl Step {
    /// The pins as [`crate::engine::Engine::step`] takes them: how they are at the end, or
    /// on average for one that the sketch switches quickly by itself.
    pub fn held(&self, dt: f64) -> BTreeMap<u8, Pin> {
        let level = |p: Option<&Pin>| match p {
            Some(Pin::Drive { duty, .. }) if *duty == 0. || *duty == 1. => Some(*duty),
            _ => None,
        };
        let mut held = self.pins.clone();
        // For each pin the time of the last change, the time spent high, and the changes.
        let mut fast: BTreeMap<u8, (f64, f64, u32)> = BTreeMap::new();
        for (at, gpio, pin) in &self.changes {
            let old = held.insert(*gpio, *pin);
            let f = fast.entry(*gpio).or_default();
            match (level(old.as_ref()), level(Some(pin))) {
                (Some(high), Some(_)) => *f = (*at, f.1 + high * (at - f.0), f.2 + 1),
                _ => *f = (*at, 0., 0),
            }
        }
        for (gpio, (at, high, count)) in fast {
            if let Some(last) = level(held.get(&gpio))
                && count > 1 && dt > 0.
            {
                let duty = ((high + last * (dt - at)) / dt).clamp(0., 1.);
                held.insert(gpio, Pin::Drive { duty, hz: f64::from(count) * 0.5 / dt });
            }
        }
        held
    }
}

/// A running sketch.
pub struct Vm {
    machine: vm::Machine,
}

struct Fail {
    at: Pos,
    message: String,
}
type R<T> = Result<T, Fail>;

fn fail<T>(at: Pos, message: impl Into<String>) -> R<T> {
    Err(Fail { at, message: message.into() })
}
/// For what follows from a mistake that was reported before.
fn quiet<T>(at: Pos) -> R<T> {
    fail(at, "")
}

const NOT_HERE: &str = "The desktop app compiles your real code.";
/// More would hide the first, which is the one to look at.
const MOST_PROBLEMS: usize = 20;

const LIBRARY: &[(&str, &str)] = &[
    ("core.h", include_str!("sketch/lib/core.h")),
    ("Arduino.h", include_str!("sketch/lib/Arduino.h")),
    ("binary.h", include_str!("../sim/binary.h")),
    ("esp_sleep.h", include_str!("../sim/esp_sleep.h")),
    ("ESP32Servo.h", include_str!("sketch/lib/ESP32Servo.h")),
    ("SPI.h", include_str!("sketch/lib/SPI.h")),
    ("Wire.h", include_str!("sketch/lib/Wire.h")),
    ("Adafruit_Sensor.h", include_str!("sketch/lib/Adafruit_Sensor.h")),
    ("Adafruit_MPU6050.h", include_str!("sketch/lib/Adafruit_MPU6050.h")),
    ("Adafruit_GFX.h", include_str!("sketch/lib/Adafruit_GFX.h")),
    ("Adafruit_SSD1306.h", include_str!("sketch/lib/Adafruit_SSD1306.h")),
    ("Adafruit_NeoPixel.h", include_str!("../sim/libraries/Adafruit_NeoPixel.h")),
    ("solder_laser.h", include_str!("../sim/libraries/solder_laser.h")),
    ("VL53L0X.h", include_str!("../sim/libraries/VL53L0X.h")),
    ("Adafruit_VL53L0X.h", include_str!("../sim/libraries/Adafruit_VL53L0X.h")),
    ("esp_err.h", include_str!("../sim/esp_err.h")),
    ("esp_camera.h", include_str!("../sim/libraries/esp_camera.h")),
    ("SolderLcd.h", include_str!("../sim/libraries/SolderLcd.h")),
    ("LiquidCrystal.h", include_str!("../sim/libraries/LiquidCrystal.h")),
    ("LiquidCrystal_I2C.h", include_str!("../sim/libraries/LiquidCrystal_I2C.h")),
];

fn defines(board: &Board) -> String {
    let (sda, scl) = board.default_i2c();
    let (chip, ports) = match board.chip {
        Chip::Esp32 => ("ESP32", 2),
        Chip::Esp32S3 => ("ESP32S3", 2),
        Chip::Esp32C3 => ("ESP32C3", 1),
    };
    let led = if let Led::Plain { gpio, .. } = board.led { gpio } else { 2 };
    format!(
        "SOLDER_QUICK 1\nESP32 1\nARDUINO 10819\nARDUINO_ARCH_ESP32 1\nCONFIG_IDF_TARGET_{chip} 1\nLED_BUILTIN {led}\n\
         SOLDER_SDA {sda}\nSOLDER_SCL {scl}\nSOLDER_I2C_PORTS {ports}\n"
    )
}

fn compile(sources: &[(String, String)], board: &Board) -> Result<code::Program, Vec<Problem>> {
    let library: Vec<(String, String)> = LIBRARY.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
    compile_with(sources, &defines(board), &library)
}

/// The first file of the library is always read.
fn compile_with(sources: &[(String, String)], defines: &str, library: &[(String, String)]) -> Result<code::Program, Vec<Problem>> {
    // Headers come in when a file asks for them.
    let source = |n: &str| [".ino", ".cpp", ".cc", ".c"].iter().any(|e| n.to_ascii_lowercase().ends_with(e));
    let ino = |n: &str| n.to_ascii_lowercase().ends_with(".ino");
    let own = sources.len();
    if own > 1000 || sources.iter().map(|s| s.1.len()).sum::<usize>() > 4 << 20 {
        return Err(vec![Problem { file: String::new(), line: 0, column: 0, message: format!("This sketch is too large for the browser demo. {NOT_HERE}") }]);
    }
    let files: Vec<(String, String)> = sources.iter().cloned().chain(library.iter().cloned()).collect();
    let explain = |mut fails: Vec<Fail>| -> Vec<Problem> {
        fails.truncate(1000);
        let ends: Vec<u32> = files.iter().map(|f| f.1.lines().count() as u32).collect();
        for f in &mut fails {
            // Behind the last line there is nothing to mark.
            if let Some(lines) = ends.get(f.at.file as usize) {
                f.at.line = f.at.line.min(lines.saturating_sub(1));
            }
        }
        fails.sort_by_key(|f| (f.at.file, f.at.line, f.at.column));
        let mut out: Vec<Problem> = Vec::new();
        for f in fails {
            let p = lex::problem(&files, own, f);
            if !out.contains(&p) && out.len() < MOST_PROBLEMS {
                out.push(p);
            }
        }
        out
    };
    let list: Vec<usize> = (0..own).filter(|i| source(&files[*i].0)).collect();
    if list.is_empty() {
        let message = match sources.iter().find(|s| s.0.ends_with(".rs")) {
            Some(_) => format!("Rust sketches do not run in the browser demo. {NOT_HERE}"),
            None => "This sketch has no .ino or .cpp file.".into(),
        };
        return Err(vec![Problem { file: String::new(), line: 0, column: 0, message }]);
    }
    let mut pre = lex::Preprocessor::new(&files, own, defines);
    let read = |pre: &mut lex::Preprocessor| -> R<bool> {
        pre.file(own, 1)?;
        // The Arduino builder adds this to .ino files.
        if list.iter().any(|i| ino(&files[*i].0)) {
            pre.file(own + 1, 1)?;
        }
        for i in &list {
            pre.file(*i, 0)?;
        }
        Ok(pre.defined("OUTPUT"))
    };
    let arduino = read(&mut pre).map_err(|f| explain(vec![f]))?;
    let mut parser = parse::Parser::new(pre.finish(), own as u16);
    let items = parser.items();
    if !parser.fails.is_empty() {
        return Err(explain(std::mem::take(&mut parser.fails)));
    }
    let names = files.iter().map(|f| f.0.clone()).collect();
    r#gen::Gen::new(names, own as u16, arduino).program(&items).map_err(explain)
}

impl Vm {
    /// Checks and compiles a sketch, given as file names with their contents.
    pub fn new(sources: &[(String, String)], board: &'static Board) -> Result<Vm, Vec<Problem>> {
        Ok(Vm { machine: vm::Machine::new(compile(sources, board)?) })
    }

    /// Runs the sketch for `dt` simulated seconds, usually 0.01. `sensed` is what the
    /// circuit made of the step before.
    pub fn advance(&mut self, dt: f64, sensed: &Sensed, bus: &mut Bus) -> Step {
        self.machine.advance(dt, sensed, bus)
    }

    /// The names of these variables, with the place of their file among the sources.
    pub fn names(&self) -> Vec<(usize, std::sync::Arc<str>)> {
        self.machine.program.numbers.iter().map(|n| (n.file as usize, n.name.clone())).collect()
    }

    /// What the sketch's global variables hold now, by name.
    pub fn numbers(&self) -> Vec<(std::sync::Arc<str>, f64)> {
        use types::Num;
        let m = &self.machine;
        m.program.numbers.iter().map(|n| {
            let v = m.mem.get(n.cell, n.at);
            (n.name.clone(), match n.num {
                Num::F32 => f64::from(f32::from_bits(v as u32)),
                Num::F64 => f64::from_bits(v),
                Num::S32 | Num::S64 => v as i64 as f64,
                Num::U32 | Num::U64 => v as f64,
            })
        }).collect()
    }

    /// Seconds that the chip still sleeps, once it has slept for a while.
    pub fn sleeps(&self) -> Option<f64> {
        self.machine.nap.as_ref().filter(|n| n.slept > 1.).and_then(|n| n.left())
    }
    /// Lets it sleep on for some seconds in which nothing happens.
    pub fn doze(&mut self, seconds: f64) {
        self.machine.doze(seconds);
    }

    /// A line typed in the monitor or sent by a tuning slider.
    pub fn send(&mut self, line: &str) {
        self.machine.send(line);
    }
}
