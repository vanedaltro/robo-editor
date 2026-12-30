//! Turns a second ESP32 into a scope and logic analyser that probes the robot
//! board and sends what it saw over USB. Its firmware is in `probe/`.
//!
//! The user has two boards connected, so mixing them up is the main danger:
//! - Solder writes nothing to a board before that board has said that it is the
//!   instrument. A robot sketch could take any byte as a command to move.
//! - Installing needs a port chosen by the caller and a confirmation.

#[cfg(target_family = "wasm")]
use crate::web::serialport;
use crate::board::{self, Board, Chip};
use crate::project::Project;
use crate::serial::is_real;
use crate::toolchain::{self, Action, Missing, Step};
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Speed of boards with a USB bridge chip. Built-in USB ignores it.
pub const BAUD: u32 = 921_600;
/// Version of the frames. The firmware has the same number in `frame.h`.
pub const PROTOCOL: u8 = 1;

pub const GROUND_FIRST: &str = "Join the GND pins of both boards first, before any signal wire. Without a common ground the readings mean nothing.";
pub const INPUT_LIMIT: &str = "Probe pins take 0 to 3.3 V only. More, such as 5 V logic, a motor supply or a battery, or a voltage below GND, can destroy the board.";
pub const USE_A_DIVIDER: &str = "For higher voltages use two resistors: signal, first resistor, probe pin, second resistor, GND. With 30k and 10k the pin gets a quarter of the voltage. Tell Solder both values and it shows the real voltage. Motors make short spikes far above their supply, so leave a wide margin.";
pub const NOT_ACCURATE: &str = "The converter is not a multimeter. Expect errors of a few percent, and more close to 0 V and close to the top of the range, where readings flatten out.";
pub const NO_MAINS: &str = "Never probe mains voltage, or anything connected to it without isolation. It can kill you, and your computer is on the other end of the USB cable.";
/// All of the above, in the order to read them.
pub const SAFETY: [&str; 5] = [GROUND_FIRST, INPUT_LIMIT, USE_A_DIVIDER, NOT_ACCURATE, NO_MAINS];

/// Two resistors that lower a voltage before it reaches a probe pin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    /// From the signal to the pin, in ohms.
    pub top: f64,
    /// From the pin to GND, in ohms.
    pub bottom: f64,
}

impl Divider {
    /// How many times higher the signal is than what the pin sees.
    pub fn ratio(self) -> f64 {
        (self.top + self.bottom) / self.bottom
    }

    pub fn at_pin(self, signal: f64) -> f64 {
        signal / self.ratio()
    }

    /// Turns voltages at the pin into voltages of the signal.
    pub fn scale(self, volts: &mut [f64]) {
        let ratio = self.ratio();
        volts.iter_mut().for_each(|v| *v *= ratio);
    }

    /// Common resistors that bring `highest` volts down to 2.5 V or less, where
    /// the converter still works well. `None` if that needs no divider, or if
    /// the voltage is too high to be safe on a breadboard.
    pub fn for_highest(highest: f64) -> Option<Self> {
        if !(highest > 2.5 && highest <= 50.0) {
            return None;
        }
        [4.7e3, 10e3, 15e3, 22e3, 33e3, 47e3, 68e3, 100e3, 150e3, 220e3]
            .into_iter()
            .map(|top| Self { top, bottom: 10e3 })
            .find(|d| d.at_pin(highest) <= 2.5)
    }
}

/// The pins of a board that measure, and one that gives a test signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wiring {
    pub digital: &'static [u8],
    pub analog: &'static [u8],
    pub test: u8,
}

/// Leaves out flash, strapping, UART0 and USB pins. Small boards use the same
/// pins for both kinds of capture.
pub fn wiring(board: &Board) -> Wiring {
    match (board.chip, board.id) {
        (_, "xiao-esp32s3") => Wiring { digital: &[1, 2, 4, 5, 6, 7, 8], analog: &[1, 2, 4, 5], test: 9 },
        (Chip::Esp32, _) => Wiring { digital: &[18, 19, 21, 22, 23, 25, 26, 27], analog: &[34, 35, 32, 33, 36, 39], test: 4 },
        (Chip::Esp32S3, _) => Wiring { digital: &[4, 5, 6, 7, 15, 16, 17, 18], analog: &[1, 2, 8, 9, 10], test: 14 },
        (Chip::Esp32C3, _) => Wiring { digital: &[0, 1, 3, 4, 5, 6, 7], analog: &[0, 1, 3, 4], test: 10 },
        // `write_firmware` turns them away.
        _ => Wiring { digital: &[], analog: &[], test: 0 },
    }
}

// ---- Installing

const MARK: &str = "; Solder probe firmware";

/// Writes the firmware as an ordinary PlatformIO project into `dir`, such as
/// `.solder/probe`. Only ever replaces a folder that it wrote itself.
pub fn write_firmware(dir: &Path, board: &'static Board) -> Result<Project> {
    if !board.can_measure() {
        bail!("The {} cannot measure for Solder. Use an ESP32, ESP32-S3 or ESP32-C3 board.", board.name);
    }
    let ini = dir.join("platformio.ini");
    let ours = fs::read_to_string(&ini).is_ok_and(|s| s.starts_with(MARK));
    if !ours && fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some()) {
        bail!("{} has other files in it, so Solder left it alone. Choose an empty folder.", dir.display());
    }
    let w = wiring(board);
    let list = |pins: &[u8]| pins.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
    let flags = if board.needs_cdc_flags { "\n    -DARDUINO_USB_MODE=1\n    -DARDUINO_USB_CDC_ON_BOOT=1" } else { "" };
    let fill = |text: &str| {
        [("id", board.id), ("pio", board.pio), ("name", board.name), ("flags", flags),
         ("digital", &list(w.digital)), ("analog", &list(w.analog)), ("test", &w.test.to_string())]
            .iter()
            .fold(text.to_string(), |t, (k, v)| t.replace(&format!("{{{{{k}}}}}"), v))
    };
    fs::create_dir_all(dir.join("src")).with_context(|| format!("Cannot create {}", dir.display()))?;
    let files = [
        // First, so that a half-written folder is still known as ours.
        ("platformio.ini", fill(include_str!("../probe/platformio.ini"))),
        ("src/pins.h", fill(include_str!("../probe/src/pins.h"))),
        ("src/frame.h", include_str!("../probe/src/frame.h").into()),
        ("src/wire.h", include_str!("../probe/src/wire.h").into()),
        ("src/trace.h", include_str!("../probe/src/trace.h").into()),
        ("src/hardware.h", include_str!("../probe/src/hardware.h").into()),
        ("src/main.cpp", include_str!("../probe/src/main.cpp").into()),
        ("solder.json", format!("{{\n  \"board\": \"{}\"\n}}\n", board.id)),
        (".gitignore", "*\n".into()),
    ];
    for (name, text) in files {
        let path = dir.join(name);
        // Same text, same file time: PlatformIO then has nothing to compile.
        if fs::read_to_string(&path).ok().as_deref() != Some(&text) {
            fs::write(&path, text).with_context(|| format!("Cannot write {}", path.display()))?;
        }
    }
    Project::open(dir)
}

/// An installation that waits for the user to agree. Uploading replaces the
/// program on a board, so the steps are only given out by `confirmed`.
#[derive(Debug)]
pub struct Install {
    pub project: Project,
    pub port: String,
}

impl Install {
    /// `port` is the one the user picked. `robot_port` is the one Solder uses for
    /// the robot, which is refused.
    pub fn new(dir: &Path, board: &'static Board, port: &str, robot_port: Option<&str>) -> Result<Self> {
        if port.trim().is_empty() || !is_real(port) {
            bail!("Choose the port of the second ESP32 first.");
        }
        if robot_port.is_some_and(|r| same_port(r, port)) {
            bail!("{port} is your robot board. Choose the port of the second ESP32, or its program would replace your robot's.");
        }
        Ok(Self { project: write_firmware(dir, board)?, port: port.into() })
    }

    /// What to ask before `confirmed`.
    pub fn confirmation(&self) -> String {
        format!(
            "Install the measuring firmware on the board at {}?\n\n\
             It replaces the program that is on that board now. This must be your second ESP32 ({}), not your robot board. \
             If you are not sure which one it is, unplug the robot board and look at the list of ports again.",
            self.port, self.project.board.name)
    }

    /// The steps to run in `project.root`, once the user has agreed.
    pub fn confirmed(self) -> Result<Vec<Step>, Missing> {
        toolchain::steps(&self.project, self.project.board, Action::Upload, Some(&self.port))
    }
}

/// macOS gives each port two names.
pub fn same_port(a: &str, b: &str) -> bool {
    let plain = |p: &str| p.trim().replacen("/dev/tty.", "/dev/cu.", 1).to_ascii_lowercase();
    plain(a) == plain(b)
}

// ---- Frames. `probe/src/frame.h` describes the layout.

const MAGIC: [u8; 2] = [0xF5, 0xC1];
const HEAD: usize = 9;
const TAIL: usize = 4;
const MAX_PAYLOAD: usize = 1024;
const CHUNK: usize = 960;

const ARM: u8 = 0x02;
const FORCE: u8 = 0x03;
const CANCEL: u8 = 0x04;
const TEST_OUT: u8 = 0x05;
const FETCH: u8 = 0x06;
const HELLO: u8 = 0x81;
const ARMED: u8 = 0x82;
const CAPTURE: u8 = 0x84;
const DATA: u8 = 0x85;
const END: u8 = 0x86;
const STREAM: u8 = 0x87;
const TEST_STATE: u8 = 0x88;
const FAILED: u8 = 0xFF;

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, b| {
        (0..8).fold(c ^ *b as u32, |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg()))
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Frame {
    version: u8,
    kind: u8,
    request: u16,
    payload: Vec<u8>,
}

fn encode(kind: u8, request: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![MAGIC[0], MAGIC[1], PROTOCOL, kind];
    f.extend(request.to_le_bytes());
    f.extend((payload.len() as u16).to_le_bytes());
    f.push(crc32(&f[2..8]) as u8);
    f.extend(payload);
    f.extend(crc32(&f[2..]).to_le_bytes());
    f
}

/// Finds frames in a stream that also has noise and the boot log in it.
#[derive(Default)]
struct Decoder(Vec<u8>);

impl Decoder {
    fn next(&mut self) -> Option<Frame> {
        let b = &mut self.0;
        loop {
            let start = (0..b.len()).find(|&i| b[i] == MAGIC[0] && b.get(i + 1).is_none_or(|m| *m == MAGIC[1]));
            b.drain(..start.unwrap_or(b.len()));
            if b.len() < HEAD {
                return None;
            }
            let end = HEAD + u16::from_le_bytes([b[6], b[7]]) as usize;
            if end > HEAD + MAX_PAYLOAD || b[8] != crc32(&b[2..8]) as u8 {
                b.drain(..1);
                continue;
            }
            if b.len() < end + TAIL {
                return None;
            }
            if b[end..end + TAIL] != crc32(&b[2..end]).to_le_bytes() {
                b.drain(..1);
                continue;
            }
            let frame = Frame {
                version: b[2],
                kind: b[3],
                request: u16::from_le_bytes([b[4], b[5]]),
                payload: b[HEAD..end].to_vec(),
            };
            b.drain(..end + TAIL);
            return Some(frame);
        }
    }
}

/// Reads the little-endian fields of a payload.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    fn list(&mut self) -> Option<&'a [u8]> {
        let n = self.u8()?;
        self.bytes(n as usize)
    }
}

// ---- What the instrument is and can do

#[derive(Clone, Debug, PartialEq)]
pub struct Instrument {
    pub board: String,
    pub chip: Chip,
    pub firmware: u16,
    pub cores: u8,
    /// Different on every chip, so the same instrument can be known again.
    pub mac: String,
    pub clock_hz: u32,
    /// Memory for one capture: 2 bytes for an analog sample, 4 for a change of
    /// the digital pins.
    pub buffer_bytes: u32,
    /// Limits of the converter, shared by all channels of a capture.
    pub adc_min_hz: u32,
    pub adc_max_hz: u32,
    /// What the cable carries in a second. Limits continuous captures.
    pub link_bytes: u32,
    pub digital: Vec<u8>,
    pub analog: Vec<u8>,
    pub test_pin: u8,
}

impl Instrument {
    /// Also returns the capture it is busy with, or 0.
    fn parse(payload: &[u8]) -> Option<(Self, u16)> {
        let mut f = Fields(payload);
        if f.bytes(12)? != b"SOLDER-PROBE" {
            return None;
        }
        let (firmware, active) = (f.u16()?, f.u16()?);
        let chip = [Chip::Esp32, Chip::Esp32S3, Chip::Esp32C3].get(f.u8()? as usize).copied()?;
        let cores = f.u8()?;
        let mac = f.bytes(6)?.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
        let (clock_hz, buffer_bytes, adc_min_hz, adc_max_hz, link_bytes) = (f.u32()?, f.u32()?, f.u32()?, f.u32()?, f.u32()?);
        let test_pin = f.u8()?;
        let board = String::from_utf8_lossy(f.list()?).into_owned();
        let (digital, analog) = (f.list()?.to_vec(), f.list()?.to_vec());
        // Used to divide by and to size memory, so nonsense stops here.
        if clock_hz == 0 || adc_min_hz == 0 || buffer_bytes > 16 << 20 || digital.len().max(analog.len()) > 8 {
            return None;
        }
        Some((Self { board, chip, firmware, cores, mac, clock_hz, buffer_bytes, adc_min_hz, adc_max_hz, link_bytes, digital, analog, test_pin }, active))
    }

    /// Such as `ESP32-C3 SuperMini`.
    pub fn name(&self) -> &str {
        board::by_id(&self.board).map_or(self.chip.name(), |b| b.name)
    }

    /// The highest rate of each channel when `channels` share the converter.
    pub fn highest_rate(&self, channels: usize) -> u32 {
        self.adc_max_hz / channels.max(1) as u32
    }

    /// Same for a continuous capture, which the cable limits too.
    pub fn highest_continuous_rate(&self, channels: usize) -> u32 {
        ((self.link_bytes as u64 * 7 / 22).min(self.adc_max_hz as u64) / channels.max(1) as u64) as u32
    }
}

/// The voltage at the top of the range. Lower ranges show small signals better.
/// How far each one goes depends on the chip; a capture says what it was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    /// About 0.95 V.
    Lowest,
    /// About 1.25 V.
    Low,
    /// About 1.75 V.
    Middle,
    /// About 3.1 V, or 2.5 V on the ESP32-C3.
    #[default]
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Changes of the pins with their times.
    Digital,
    /// Voltages. The rate is for each channel.
    Analog { rate_hz: u32, range: Range },
    /// Voltages sent while they are measured, without a trigger.
    Continuous { rate_hz: u32, range: Range },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Rising,
    Falling,
    Either,
    High,
    Low,
}

/// Runs on the instrument, because Solder would see rare events too late.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trigger {
    pub pin: u8,
    pub when: When,
    /// For analog captures, in volts at the pin.
    pub level: f64,
    /// How far an analog signal must go back before it can cross `level` again.
    pub hysteresis: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub mode: Mode,
    /// GPIO numbers out of `Instrument::digital` or `Instrument::analog`.
    pub pins: Vec<u8>,
    /// Starts at once if `None`.
    pub trigger: Option<Trigger>,
    pub before: Duration,
    /// For a continuous capture, zero means until cancelled.
    pub after: Duration,
    /// Gives up if there is no trigger for this long.
    pub timeout: Option<Duration>,
}

impl Request {
    /// Says what is wrong before anything is sent, or gives the payload.
    fn payload(&self, i: &Instrument) -> Result<Vec<u8>, String> {
        let (mode, pins, rate, range) = match self.mode {
            Mode::Digital => (0u8, &i.digital, 0, Range::Full),
            Mode::Analog { rate_hz, range } => (1, &i.analog, rate_hz, range),
            Mode::Continuous { rate_hz, range } => (2, &i.analog, rate_hz, range),
        };
        let list = || pins.iter().map(|p| format!("GPIO{p}")).collect::<Vec<_>>().join(", ");
        let place = |pin: u8| pins.iter().position(|p| *p == pin)
            .ok_or_else(|| format!("GPIO{pin} cannot be used for this. Choose from {}.", list()));
        let mut channels = 0u8;
        for pin in &self.pins {
            channels |= 1 << place(*pin)?;
        }
        if channels == 0 {
            return Err(format!("Choose at least one pin: {}.", list()));
        }
        let n = channels.count_ones() as u64;
        let micros = |d: Duration| u32::try_from(d.as_micros()).map_err(|_| "A capture can be up to one hour long.".to_string());
        let (before, after) = (micros(self.before)?, micros(self.after)?);
        if after == 0 && mode != 2 {
            return Err("Choose how long to capture after the trigger.".into());
        }
        if mode != 0 {
            let highest = if mode == 1 { i.highest_rate(n as usize) } else { i.highest_continuous_rate(n as usize) };
            // Slower than the converter goes, it takes several samples for one.
            let average = (i.adc_min_hz as u64).div_ceil((rate as u64 * n).max(1)).max(1);
            if rate == 0 || rate > highest || rate as u64 * n * average > i.adc_max_hz as u64 {
                let pins = if n == 1 { "1 pin" } else { &format!("{n} pins") };
                return Err(format!("With {pins} the rate can be 1 to {highest} samples a second for each."));
            }
            let most = i.buffer_bytes as u64 / 2 / n;
            let samples = |us: u32| (us as u64 * rate as u64).div_ceil(1_000_000);
            if mode == 1 && samples(before) + samples(after) > most {
                return Err(format!(
                    "The probe has memory for {most} samples of each pin, which is {:.1} ms at this rate. Use a shorter time, a lower rate or fewer pins.",
                    most as f64 * 1e3 / rate as f64));
            }
        }
        let (mut kind, mut source, mut level, mut hysteresis) = (0u8, 0u8, 0u16, 0u16);
        if let Some(t) = &self.trigger {
            if !self.pins.contains(&t.pin) {
                return Err(format!("The trigger is on GPIO{}, which is not captured. Add that pin or use another trigger.", t.pin));
            }
            if mode == 1 && !(0.0..=3.3).contains(&t.level) {
                return Err("The trigger level must be between 0 and 3.3 V, as seen by the pin.".into());
            }
            kind = t.when as u8 + 1;
            source = place(t.pin)? as u8;
            level = (t.level * 1e3).round() as u16;
            hysteresis = (t.hysteresis.clamp(0.0, 3.3) * 1e3).round() as u16;
        }
        let timeout = self.timeout.map_or(0, |t| t.as_millis().clamp(1, u32::MAX as u128) as u32);
        let mut p = vec![mode, channels, range as u8, kind, source];
        p.extend(level.to_le_bytes());
        p.extend(hysteresis.to_le_bytes());
        [rate, before, after, timeout].iter().for_each(|v| p.extend(v.to_le_bytes()));
        Ok(p)
    }

    pub fn check(&self, instrument: &Instrument) -> Result<(), String> {
        self.payload(instrument).map(drop)
    }
}

// ---- What a capture gives. Times are in nanoseconds from the trigger.

#[derive(Clone, Debug, PartialEq)]
pub struct AnalogChannel {
    pub pin: u8,
    /// Channels are measured one after the other, so each has its own start.
    pub start_ns: i64,
    /// At the pin, before any divider.
    pub volts: Vec<f64>,
    /// Samples at an end of the range, where the real voltage is unknown.
    pub clipped: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analog {
    /// From the measured rate. Not a whole number, so that the error does not
    /// add up over a long capture.
    pub period_ns: f64,
    pub channels: Vec<AnalogChannel>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DigitalChannel {
    pub pin: u8,
    /// The level at the start, then every change.
    pub edges: Vec<(i64, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Digital {
    pub channels: Vec<DigitalChannel>,
    pub start_ns: i64,
    pub end_ns: i64,
    /// Stretches in which nobody looked at the pins. Changes may be missing.
    pub blind: Vec<(i64, i64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Samples {
    Analog(Analog),
    Digital(Digital),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calibration {
    /// Values measured on this chip in the factory.
    Factory,
    /// A typical value. Readings can be off by about a tenth.
    Typical,
    None,
}

/// How far the capture can be trusted. Measured, never the rate asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Quality {
    /// Samples a second for each channel, or looks at the pins.
    pub rate_hz: f64,
    pub measured_over: Duration,
    /// Digital only: shorter pulses can be missed. The longest time that passed
    /// between two looks at the pins in this capture.
    pub shortest_pulse_ns: Option<u64>,
    /// Times that samples were lost and the capture had to begin again or end.
    pub lost: u32,
    /// Ended early because memory was full or samples were lost.
    pub truncated: bool,
    pub forced: bool,
    pub calibration: Calibration,
    /// Voltages at both ends of the range, or zero for digital captures.
    pub range: (f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    pub samples: Samples,
    pub quality: Quality,
}

impl Capture {
    /// What the user should know before trusting the picture.
    pub fn notes(&self) -> Vec<String> {
        let (q, mut notes) = (&self.quality, Vec::new());
        if q.truncated {
            notes.push("The capture ended early, because the probe's memory was full or it could not keep up. Use a shorter time or a lower rate.".into());
        }
        if q.lost > 0 {
            notes.push(format!("Samples were lost {} times while waiting, so an earlier trigger may have been missed. Use a lower rate.", q.lost));
        }
        match &self.samples {
            Samples::Digital(d) => {
                if let Some(ns) = q.shortest_pulse_ns {
                    notes.push(format!("Pulses shorter than {ns} ns can be missing."));
                }
                if !d.blind.is_empty() {
                    notes.push(format!("The probe did not look at the pins {} times, in the marked places. Changes there can be missing.", d.blind.len()));
                }
            }
            Samples::Analog(a) => {
                match q.calibration {
                    Calibration::Factory => {}
                    Calibration::Typical => notes.push("This chip has no factory calibration, so voltages can be off by about a tenth.".into()),
                    Calibration::None => notes.push("The converter is not calibrated, so voltages are only a rough guide.".into()),
                }
                for c in a.channels.iter().filter(|c| c.clipped > 0) {
                    notes.push(format!("GPIO{} reached an end of the range ({:.2} to {:.2} V) in {} samples. The real voltage there is unknown.",
                        c.pin, q.range.0, q.range.1, c.clipped));
                }
            }
        }
        notes
    }
}

/// The CAPTURE frame, sent before the data.
#[derive(Clone, Debug)]
struct Header {
    digital: bool,
    flags: u8,
    items: usize,
    clock_hz: u32,
    start: i64,
    rate_mhz: u64,
    measured_us: u32,
    worst_cycles: u32,
    lost: u32,
    average: u16,
    range: (f64, f64),
    /// GPIO number and bit in a word of changes.
    channels: Vec<(u8, u8)>,
}

impl Header {
    fn parse(payload: &[u8]) -> Option<Self> {
        let mut f = Fields(payload);
        let volts = |mv: u16| mv as f64 / 1e3;
        let mut h = Self {
            digital: f.u8()? == 0,
            flags: f.u8()?,
            items: f.u32()? as usize,
            clock_hz: f.u32()?,
            start: f.u64()? as i64,
            rate_mhz: f.u64()?,
            measured_us: f.u32()?,
            worst_cycles: f.u32()?,
            lost: f.u32()?,
            average: f.u16()?,
            range: (volts(f.u16()?), volts(f.u16()?)),
            channels: Vec::new(),
        };
        for _ in 0..f.u8()? {
            h.channels.push((f.u8()?, f.u8()? & 31));
        }
        let usable = !h.channels.is_empty() && if h.digital { h.clock_hz > 0 } else { h.rate_mhz > 0 && h.average > 0 };
        usable.then_some(h)
    }

    fn bytes(&self) -> usize {
        self.items * if self.digital { 4 } else { 2 }
    }

    fn capture(&self, data: &[u8]) -> Option<Capture> {
        let samples = if self.digital {
            Samples::Digital(self.changes(data)?)
        } else {
            let pins: Vec<u8> = self.channels.iter().map(|c| c.0).collect();
            Samples::Analog(analog(&pins, self.rate_mhz, self.average, self.start, data)?)
        };
        let ns = |cycles: u32| (cycles as u64 * 1_000_000_000).div_ceil(self.clock_hz as u64);
        let conversions = if self.digital { 1.0 } else { self.channels.len() as f64 * self.average as f64 };
        Some(Capture {
            samples,
            quality: Quality {
                rate_hz: self.rate_mhz as f64 / 1e3 / conversions,
                measured_over: Duration::from_micros(self.measured_us as u64),
                shortest_pulse_ns: self.digital.then(|| ns(self.worst_cycles)),
                lost: self.lost,
                truncated: self.flags & 1 != 0,
                forced: self.flags & 2 != 0,
                calibration: match self.flags & 24 {
                    0 => Calibration::Factory,
                    8 => Calibration::Typical,
                    _ => Calibration::None,
                },
                range: self.range,
            },
        })
    }

    /// Words of `cycles since the last word << 12 | not watched << 11 | levels`.
    fn changes(&self, data: &[u8]) -> Option<Digital> {
        let words = data.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        let ns = |cycles: i64| (cycles as i128 * 1_000_000_000).div_euclid(self.clock_hz as i128) as i64;
        let mut channels: Vec<_> = self.channels.iter().map(|c| DigitalChannel { pin: c.0, edges: Vec::new() }).collect();
        let (mut at, mut blind) = (self.start, Vec::<(i64, i64)>::new());
        for (i, w) in words.enumerate() {
            // The first word counts from one that is no longer in memory.
            let from = at;
            at += if i == 0 { 0 } else { (w >> 12) as i64 };
            if i > 0 && w & 0x800 != 0 {
                match blind.last_mut() {
                    Some(b) if b.1 == ns(from) => b.1 = ns(at),
                    _ => blind.push((ns(from), ns(at))),
                }
            }
            for (c, (_, bit)) in channels.iter_mut().zip(&self.channels) {
                let level = w >> bit & 1 != 0;
                if c.edges.last().is_none_or(|e| e.1 != level) {
                    c.edges.push((ns(at), level));
                }
            }
        }
        (!data.is_empty()).then(|| Digital { channels, start_ns: ns(self.start), end_ns: ns(at), blind })
    }
}

/// Takes apart samples of all channels in turn: `at an end << 15 | channel << 12
/// | millivolts`. `None` if they are not in turn.
fn analog(pins: &[u8], rate_mhz: u64, average: u16, start: i64, data: &[u8]) -> Option<Analog> {
    if pins.is_empty() || rate_mhz == 0 || average == 0 {
        return None;
    }
    let one = 1e12 / rate_mhz as f64;
    let period_ns = one * pins.len() as f64 * average as f64;
    let channel = |(i, pin): (usize, &u8)| AnalogChannel {
        pin: *pin,
        start_ns: (start as f64 * period_ns + i as f64 * one).round() as i64,
        volts: Vec::with_capacity(data.len() / 2 / pins.len()),
        clipped: 0,
    };
    let mut channels: Vec<_> = pins.iter().enumerate().map(channel).collect();
    for (i, b) in data.chunks_exact(2).enumerate() {
        let v = u16::from_le_bytes([b[0], b[1]]);
        let c = &mut channels[i % pins.len()];
        if (v >> 12 & 7) as usize != i % pins.len() {
            return None;
        }
        c.volts.push((v & 0xFFF) as f64 / 1e3);
        c.clipped += (v >> 15) as usize;
    }
    Some(Analog { period_ns, channels })
}

// ---- The connection

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The board has introduced itself. Requests are accepted from now on.
    Connected(Instrument),
    /// The instrument speaks another version. Install its firmware again. The
    /// link has ended.
    Outdated { theirs: u8 },
    /// Waiting for the trigger, or measuring.
    Armed(u16),
    Progress { request: u16, received: usize, total: usize },
    Captured(u16, Capture),
    /// A piece of a continuous capture. `lost` counts the holes so far.
    Part { request: u16, analog: Analog, rate_hz: f64, lost: u32 },
    /// The timeout passed without a trigger. `lost` as in `Quality`.
    NoTrigger { request: u16, lost: u32 },
    /// Cancelled, or a continuous capture that reached its end.
    Stopped(u16),
    /// The real frequency on the test pin, or 0 when it is off.
    TestOutput(u32),
    Failed { request: u16, message: String },
    /// The link ended by itself, with the reason.
    Lost(String),
}

enum Command {
    Arm(u16, Request),
    Force,
    Cancel,
    Test(u16, u32),
}

/// A byte stream whose reads give up after some milliseconds with `TimedOut` or
/// `WouldBlock`, as serial ports do.
pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// An open instrument. No method waits for it: answers come as events. Dropping
/// it stops the capture and the test signal and closes the port.
pub struct Probe {
    commands: Sender<Command>,
    thread: Option<std::thread::JoinHandle<()>>,
    next: AtomicU16,
}

impl Probe {
    /// Opens a port and listens. Nothing is written to it unless an instrument
    /// answers; `Lost` says so if none does. Opening alone can restart some
    /// boards, so only try ports that the user chose.
    pub fn open(port: &str, on_event: impl Fn(Event) + Send + 'static) -> Self {
        let name = port.to_string();
        Self::start(port, Timing::default(), move || open_port(&name), on_event)
    }

    /// Like `open`, over any stream. `name` appears in messages.
    pub fn over(name: &str, stream: impl Stream + 'static, on_event: impl Fn(Event) + Send + 'static) -> Self {
        Self::start(name, Timing::default(), move || Ok(Box::new(stream) as Box<dyn Stream>), on_event)
    }

    fn start(
        name: &str,
        timing: Timing,
        open: impl FnOnce() -> Result<Box<dyn Stream>, String> + Send + 'static,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (commands, rx) = channel();
        let name = name.to_string();
        let thread = std::thread::spawn(move || {
            let ended = open().and_then(|stream| {
                Session { name, stream, timing, on_event: &on_event, instrument: None, active: None, waiting: None, testing: false }.serve(rx)
            });
            if let Err(e) = ended {
                on_event(Event::Lost(e));
            }
        });
        // The probe keeps its last capture under its number. Starting anywhere
        // keeps a new session from asking for one of an older session.
        let seed = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u16);
        Self { commands, thread: Some(thread), next: AtomicU16::new(seed) }
    }

    fn number(&self) -> u16 {
        // Zero means none.
        std::iter::repeat_with(|| self.next.fetch_add(1, Ordering::Relaxed)).find(|n| *n != 0).unwrap()
    }

    /// Returns the number that events about this capture carry. After `cancel` it
    /// waits until the capture before it has stopped.
    pub fn arm(&self, request: Request) -> u16 {
        let n = self.number();
        let _ = self.commands.send(Command::Arm(n, request));
        n
    }

    /// Captures now instead of waiting for the trigger.
    pub fn force(&self) {
        let _ = self.commands.send(Command::Force);
    }

    pub fn cancel(&self) {
        let _ = self.commands.send(Command::Cancel);
    }

    /// Puts a square wave of 10 Hz to 1 MHz on the test pin, or none if 0. Join
    /// that pin to a probe pin of the same board to check the instrument.
    pub fn test_output(&self, hz: u32) -> u16 {
        let n = self.number();
        let _ = self.commands.send(Command::Test(n, hz));
        n
    }

    /// Closes the port and waits until another program can open it.
    pub fn close(mut self) {
        self.shut();
    }

    fn shut(&mut self) {
        // Replacing the sender disconnects the channel, which ends the thread.
        self.commands = channel().0;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.shut();
    }
}

fn open_port(name: &str) -> Result<Box<dyn Stream>, String> {
    let mut port = serialport::new(name, BAUD).timeout(Duration::from_millis(20)).open().map_err(|e| match e.kind() {
        serialport::ErrorKind::Io(ErrorKind::PermissionDenied) => format!(
            "No permission to open {name}. On Linux, add yourself to the dialout group and log in again."),
        serialport::ErrorKind::NoDevice => format!("{name} is unplugged or in use by another program."),
        _ => format!("Cannot open {name}: {e}"),
    })?;
    // On auto-reset circuits, DTR and RTS at the same level leave the board running.
    let _ = port.write_data_terminal_ready(false);
    let _ = port.write_request_to_send(false);
    Ok(Box::new(port))
}

#[derive(Clone, Copy)]
struct Timing {
    /// For the first HELLO. Boards may restart when their port opens.
    hello: Duration,
    /// For an answer, before asking again.
    answer: Duration,
    /// Without any frame, although HELLO comes every second.
    silence: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self { hello: Duration::from_secs(5), answer: Duration::from_millis(1500), silence: Duration::from_secs(5) }
    }
}

const TRIES: u32 = 3;

struct Active {
    id: u16,
    payload: Vec<u8>,
    phase: Phase,
    tries: u32,
    since: Instant,
    /// How long the instrument itself may take, if that has an end.
    patience: Option<Duration>,
}

enum Phase {
    /// ARM was sent.
    Asked,
    Measuring,
    Receiving { header: Header, data: Vec<u8>, have: Vec<bool> },
    /// CANCEL was sent.
    Stopping,
}

struct Session<'a, F> {
    name: String,
    stream: Box<dyn Stream>,
    timing: Timing,
    on_event: &'a F,
    instrument: Option<Instrument>,
    active: Option<Active>,
    /// Sent as soon as the capture before it has stopped.
    waiting: Option<(u16, Request)>,
    testing: bool,
}

impl<F: Fn(Event)> Session<'_, F> {
    /// Ends with `Ok` when the caller closed it.
    fn serve(mut self, commands: Receiver<Command>) -> Result<(), String> {
        let (mut decoder, mut buf) = (Decoder::default(), [0u8; 4096]);
        let (mut byte_at, mut frame_at) = (Instant::now(), Instant::now());
        loop {
            loop {
                match commands.try_recv() {
                    Ok(c) => self.command(c)?,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if let Some(a) = self.active.take() {
                            self.send(CANCEL, a.id, &[])?;
                        }
                        if self.testing {
                            self.send(TEST_OUT, 0, &[0; 4])?;
                        }
                        let _ = self.stream.flush();
                        return Ok(());
                    }
                }
            }
            match self.stream.read(&mut buf) {
                Ok(0) => std::thread::sleep(Duration::from_millis(5)),
                Ok(n) => {
                    byte_at = Instant::now();
                    decoder.0.extend(&buf[..n]);
                }
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => return Err(self.unplugged()),
            }
            if byte_at.elapsed() > Duration::from_millis(200) {
                // Noise that looked like the start of a frame must not swallow the next one.
                decoder.0.clear();
            }
            while let Some(frame) = decoder.next() {
                frame_at = Instant::now();
                if frame.version != PROTOCOL {
                    (self.on_event)(Event::Outdated { theirs: frame.version });
                    return Ok(());
                }
                self.frame(frame)?;
            }
            if self.instrument.is_none() {
                if frame_at.elapsed() > self.timing.hello {
                    return Err(format!(
                        "The board at {} is not a Solder probe, and nothing was sent to it. If it is your robot board, choose the other port. \
                         If it is your second ESP32, install the probe firmware on it first.", self.name));
                }
            } else if frame_at.elapsed() > self.timing.silence {
                return Err(format!("The probe at {} stopped answering. Check its cable, press its reset button and connect again.", self.name));
            }
            self.overdue()?;
            if self.active.is_none() && let Some((id, request)) = self.waiting.take() {
                self.command(Command::Arm(id, request))?;
            }
        }
    }

    fn unplugged(&self) -> String {
        format!("{} was disconnected.", self.name)
    }

    fn send(&mut self, kind: u8, id: u16, payload: &[u8]) -> Result<(), String> {
        let frame = encode(kind, id, payload);
        let (mut rest, start) = (&frame[..], Instant::now());
        while !rest.is_empty() {
            match self.stream.write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => return Err(self.unplugged()),
            }
            if !rest.is_empty() && start.elapsed() > Duration::from_secs(1) {
                return Err(format!("The probe at {} does not take any data. Unplug it and connect again.", self.name));
            }
        }
        Ok(())
    }

    fn fail(&self, request: u16, message: impl Into<String>) {
        (self.on_event)(Event::Failed { request, message: message.into() });
    }

    fn command(&mut self, command: Command) -> Result<(), String> {
        let Some(instrument) = &self.instrument else {
            if let Command::Arm(id, _) | Command::Test(id, _) = command {
                self.fail(id, "The probe is not connected yet. Try again in a moment.");
            }
            return Ok(());
        };
        match command {
            Command::Arm(id, request) if self.active.as_ref().is_some_and(|a| matches!(a.phase, Phase::Stopping)) => {
                if let Some((older, _)) = self.waiting.replace((id, request)) {
                    (self.on_event)(Event::Stopped(older));
                }
            }
            Command::Arm(id, _) if self.active.is_some() => self.fail(id, "Another capture is running. Cancel it first."),
            Command::Arm(id, request) => match request.payload(instrument) {
                Err(e) => self.fail(id, e),
                Ok(payload) => {
                    self.send(ARM, id, &payload)?;
                    let endless = matches!(request.mode, Mode::Continuous { .. }) && request.after.is_zero();
                    // Without a trigger there is nothing to wait for.
                    let wait = if request.trigger.is_none() { Some(Duration::ZERO) } else { request.timeout };
                    let patience = wait.filter(|_| !endless).map(|w| w + request.before + request.after + self.timing.silence);
                    self.active = Some(Active { id, payload, phase: Phase::Asked, tries: 1, since: Instant::now(), patience });
                }
            },
            Command::Force => {
                if let Some(a) = &self.active {
                    self.send(FORCE, a.id, &[])?;
                }
            }
            Command::Cancel => {
                if let Some((id, _)) = self.waiting.take() {
                    (self.on_event)(Event::Stopped(id));
                }
                if let Some(a) = self.active.as_mut().filter(|a| !matches!(a.phase, Phase::Stopping)) {
                    (a.phase, a.tries, a.since) = (Phase::Stopping, 1, Instant::now());
                    let id = a.id;
                    self.send(CANCEL, id, &[])?;
                }
            }
            Command::Test(id, hz) => {
                self.testing = hz > 0;
                self.send(TEST_OUT, id, &hz.to_le_bytes())?;
            }
        }
        Ok(())
    }

    fn frame(&mut self, f: Frame) -> Result<(), String> {
        let mut p = Fields(&f.payload);
        match f.kind {
            HELLO => return self.hello(&f.payload),
            TEST_STATE => {
                if let Some(hz) = p.u32() {
                    (self.on_event)(Event::TestOutput(hz));
                }
                return Ok(());
            }
            FAILED => {
                p.u8();
                let text = p.list().map(|t| String::from_utf8_lossy(t).into_owned()).unwrap_or_else(|| "The probe reported an error.".into());
                self.active.take_if(|a| a.id == f.request);
                self.fail(f.request, text);
                return Ok(());
            }
            _ => {}
        }
        // Anything else belongs to a capture; late pieces of an older one are dropped.
        let Some(a) = self.active.as_mut().filter(|a| a.id == f.request) else { return Ok(()) };
        match (f.kind, &mut a.phase) {
            (ARMED, phase @ Phase::Asked) => {
                *phase = Phase::Measuring;
                a.since = Instant::now();
                (self.on_event)(Event::Armed(a.id));
            }
            (CAPTURE, phase @ (Phase::Asked | Phase::Measuring)) => {
                let most = self.instrument.as_ref().map_or(0, |i| i.buffer_bytes as usize);
                match Header::parse(&f.payload).filter(|h| h.bytes() <= most) {
                    Some(header) => {
                        let (data, have) = (vec![0; header.bytes()], vec![false; header.bytes().div_ceil(CHUNK)]);
                        *phase = Phase::Receiving { header, data, have };
                        (a.tries, a.since) = (0, Instant::now());
                    }
                    None => {
                        self.active = None;
                        self.fail(f.request, "The probe could not measure this. Try again, and install its firmware again if it keeps happening.");
                    }
                }
            }
            (DATA, Phase::Receiving { data, have, .. }) => {
                let Some(n) = p.u32().map(|n| n as usize) else { return Ok(()) };
                let total = data.len();
                if let Some(part) = data.chunks_mut(CHUNK).nth(n).filter(|part| part.len() == p.0.len()) {
                    part.copy_from_slice(p.0);
                    have[n] = true;
                    (a.tries, a.since) = (0, Instant::now());
                    let received = (have.iter().filter(|h| **h).count() * CHUNK).min(total);
                    (self.on_event)(Event::Progress { request: a.id, received, total });
                }
            }
            (STREAM, Phase::Measuring) => {
                let part = (|| {
                    let (first, rate, lost, average) = (p.u64()?, p.u64()?, p.u32()?, p.u16()?);
                    let n = p.u8()? as usize;
                    // The capture asked for these pins, in the instrument's order.
                    let pins: Vec<u8> = self.instrument.as_ref()?.analog.iter().enumerate()
                        .filter(|(i, _)| a.payload[1] >> i & 1 != 0).map(|(_, p)| *p).collect();
                    let analog = analog(&pins, rate, average, first as i64, p.0).filter(|_| n == pins.len())?;
                    Some(Event::Part { request: a.id, rate_hz: 1e9 / analog.period_ns, analog, lost })
                })();
                if let Some(e) = part {
                    (self.on_event)(e);
                }
            }
            (END, _) => {
                let (status, lost) = (p.u8().unwrap_or(0), p.u32().unwrap_or(0));
                return self.ended(status, lost);
            }
            _ => {}
        }
        Ok(())
    }

    fn hello(&mut self, payload: &[u8]) -> Result<(), String> {
        let Some((instrument, busy_with)) = Instrument::parse(payload) else { return Ok(()) };
        match &self.instrument {
            None => {
                if busy_with != 0 {
                    // Left over from a session that did not end well.
                    self.send(CANCEL, busy_with, &[])?;
                }
                self.instrument = Some(instrument.clone());
                (self.on_event)(Event::Connected(instrument));
            }
            Some(known) if known.mac != instrument.mac => {
                return Err(format!("Another probe is now at {}. Connect again.", self.name));
            }
            Some(_) => {
                let Some(a) = self.active.as_ref().filter(|a| a.id != busy_with) else { return Ok(()) };
                match a.phase {
                    // It forgot the request, or its answer got lost.
                    Phase::Measuring => return self.ask_again(),
                    Phase::Stopping => {
                        let id = a.id;
                        self.active = None;
                        (self.on_event)(Event::Stopped(id));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// The probe answers a number it already has with the same capture.
    fn ask_again(&mut self) -> Result<(), String> {
        let Some(a) = &mut self.active else { return Ok(()) };
        let (id, payload) = (a.id, a.payload.clone());
        if a.payload[0] == 2 && matches!(a.phase, Phase::Measuring) {
            self.active = None;
            self.fail(id, "The probe restarted during the capture. Check its cable, then start again.");
            return Ok(());
        }
        a.tries += 1;
        if a.tries > TRIES {
            self.active = None;
            self.fail(id, "The probe does not answer to this capture. Press its reset button and try again.");
            return Ok(());
        }
        a.since = Instant::now();
        a.phase = Phase::Asked;
        self.send(ARM, id, &payload)
    }

    fn ended(&mut self, status: u8, lost: u32) -> Result<(), String> {
        let Some(a) = &self.active else { return Ok(()) };
        let id = a.id;
        let event = match (status, &a.phase) {
            (0, Phase::Receiving { header, data, have }) => {
                if have.contains(&false) {
                    return self.fetch();
                }
                match header.capture(data) {
                    Some(c) => Event::Captured(id, c),
                    None => Event::Failed { request: id, message: "The probe sent a capture that makes no sense. Try again.".into() },
                }
            }
            // The start of the answer was damaged on the way.
            (0, Phase::Asked | Phase::Measuring) if a.payload[0] != 2 => return self.ask_again(),
            (1, _) => Event::NoTrigger { request: id, lost },
            _ => Event::Stopped(id),
        };
        self.active = None;
        (self.on_event)(event);
        Ok(())
    }

    /// Asks for the first missing pieces.
    fn fetch(&mut self) -> Result<(), String> {
        let Some(Active { id, tries, since, phase: Phase::Receiving { have, .. }, .. }) = &mut self.active else { return Ok(()) };
        let id = *id;
        *tries += 1;
        if *tries > TRIES {
            self.active = None;
            self.fail(id, "The capture keeps getting damaged on the way. Try another USB cable or port.");
            return Ok(());
        }
        *since = Instant::now();
        let from = have.iter().position(|h| !h).unwrap_or(0);
        let count = have[from..].iter().take_while(|h| !**h).count();
        let payload = [(from as u32).to_le_bytes(), (count as u32).to_le_bytes()].concat();
        self.send(FETCH, id, &payload)
    }

    fn overdue(&mut self) -> Result<(), String> {
        let Some(a) = &mut self.active else { return Ok(()) };
        let waited = a.since.elapsed();
        match &a.phase {
            Phase::Asked if waited > self.timing.answer => self.ask_again(),
            Phase::Measuring if a.patience.is_some_and(|p| waited > p) => {
                let id = a.id;
                self.active = None;
                self.fail(id, "The capture takes much longer than it should, so Solder cancelled it. Try again.");
                self.send(CANCEL, id, &[])
            }
            // Nothing is missing when only the last END was lost.
            Phase::Receiving { have, .. } if waited > self.timing.answer => {
                if have.contains(&false) { self.fetch() } else { self.ended(0, 0) }
            }
            Phase::Stopping if waited > self.timing.answer => {
                let id = a.id;
                (a.tries, a.since) = (a.tries + 1, Instant::now());
                if a.tries > TRIES {
                    self.active = None;
                    self.fail(id, "The probe does not stop. Press its reset button.");
                    return Ok(());
                }
                self.send(CANCEL, id, &[])
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BOARDS, by_id};
    use std::sync::mpsc::RecvTimeoutError;

    /// One end of a cable without a computer or a board.
    struct Wire {
        tx: Option<Sender<Vec<u8>>>,
        rx: Receiver<Vec<u8>>,
        rest: Vec<u8>,
    }

    fn cable() -> (Wire, Wire) {
        let ((a, b), (c, d)) = (channel(), channel());
        let end = |tx, rx| Wire { tx: Some(tx), rx, rest: Vec::new() };
        (end(a, d), end(c, b))
    }

    impl Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.rest.is_empty() {
                self.rest = self.rx.recv_timeout(Duration::from_millis(5)).map_err(|e| match e {
                    RecvTimeoutError::Timeout => ErrorKind::TimedOut,
                    RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe,
                })?;
            }
            let n = buf.len().min(self.rest.len());
            buf[..n].copy_from_slice(&self.rest[..n]);
            self.rest.drain(..n);
            Ok(n)
        }
    }

    impl Write for Wire {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let tx = self.tx.as_ref().ok_or(ErrorKind::BrokenPipe)?;
            tx.send(buf.to_vec()).map_err(|_| ErrorKind::BrokenPipe)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    const QUICK: Timing = Timing {
        hello: Duration::from_millis(600),
        answer: Duration::from_millis(150),
        silence: Duration::from_millis(600),
    };

    fn connect(stream: impl Stream + 'static) -> (Probe, Receiver<Event>) {
        connect_with(stream, QUICK)
    }

    fn connect_with(stream: impl Stream + 'static, timing: Timing) -> (Probe, Receiver<Event>) {
        let (tx, rx) = channel();
        (Probe::start("COM7", timing, move || Ok(Box::new(stream)), move |e| drop(tx.send(e))), rx)
    }

    /// The next event that is not progress.
    fn next(events: &Receiver<Event>) -> Event {
        loop {
            match events.recv_timeout(Duration::from_secs(30)).expect("an event") {
                Event::Progress { .. } => {}
                e => return e,
            }
        }
    }

    fn hello(busy_with: u16, mac: u8) -> Vec<u8> {
        let mut p = b"SOLDER-PROBE".to_vec();
        p.extend(1u16.to_le_bytes());
        p.extend(busy_with.to_le_bytes());
        p.extend([0, 2, mac, 1, 2, 3, 4, 5]);
        [240_000_000u32, 65536, 20_000, 250_000, 92_160].iter().for_each(|v| p.extend(v.to_le_bytes()));
        p.push(4);
        p.push(15);
        p.extend(b"esp32-devkit-v1");
        p.extend([2, 18, 19, 2, 34, 35]);
        encode(HELLO, 0, &p)
    }

    /// A capture of GPIO34 with `n` samples that count up.
    fn capture(n: u32) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut h = vec![1u8, 0];
        h.extend(n.to_le_bytes());
        h.extend(0u32.to_le_bytes());
        h.extend((-10i64).to_le_bytes());
        h.extend(50_000_000u64.to_le_bytes());
        [80_000u32, 0, 0].iter().for_each(|v| h.extend(v.to_le_bytes()));
        [1u16, 142, 3100].iter().for_each(|v| h.extend(v.to_le_bytes()));
        h.extend([1, 34, 0]);
        let data: Vec<u8> = (0..n).flat_map(|v| ((v % 3000) as u16).to_le_bytes()).collect();
        let chunks = data.chunks(CHUNK).enumerate().map(|(i, d)| [&(i as u32).to_le_bytes(), d].concat()).collect();
        (h, chunks)
    }

    const DONE: [u8; 5] = [0; 5];

    fn analog_request() -> Request {
        Request {
            mode: Mode::Analog { rate_hz: 50_000, range: Range::Full },
            pins: vec![34],
            trigger: Some(Trigger { pin: 34, when: When::Rising, level: 1.5, hysteresis: 0.05 }),
            before: Duration::from_millis(1),
            after: Duration::from_millis(20),
            timeout: Some(Duration::from_secs(1)),
        }
    }

    /// Runs `answer` for each request that arrives, and says HELLO.
    fn device(mut wire: Wire, mut answer: impl FnMut(&mut Wire, &Frame, &mut u16) -> bool + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let (mut decoder, mut busy, mut greeted, mut seen) = (Decoder::default(), 0, None::<Instant>, Vec::new());
            loop {
                if greeted.is_none_or(|t| t.elapsed() > Duration::from_millis(50)) {
                    greeted = Some(Instant::now());
                    // Once the other side is gone, what it sent before still waits to be read.
                    let _ = wire.write_all(&hello(busy, 0xAA));
                }
                let mut buf = [0; 256];
                match wire.read(&mut buf) {
                    Ok(n) => decoder.0.extend(&buf[..n]),
                    Err(e) if e.kind() == ErrorKind::TimedOut => {}
                    Err(_) => return seen,
                }
                while let Some(f) = decoder.next() {
                    seen.push(f.kind);
                    if !answer(&mut wire, &f, &mut busy) {
                        return seen;
                    }
                }
            }
        })
    }

    fn put(wire: &mut Wire, kind: u8, id: u16, payload: &[u8]) {
        let _ = wire.write_all(&encode(kind, id, payload));
    }

    #[test]
    fn frames_survive_splitting_noise_and_text() {
        let frames = [encode(HELLO, 0, b""), encode(DATA, 7, &[0xF5; 300]), encode(END, 9, &[0xF5, 0xC1, 1, 2])];
        let mut bytes = b"ets Jul 29 2019\r\nrst:0x1 \xF5\xC1\x01\x85".to_vec();
        for f in &frames {
            bytes.extend(f);
            bytes.extend([0xF5, 0x00, 0xF5]);
        }
        for size in [1, 2, 7, 64, bytes.len()] {
            let mut d = Decoder::default();
            let mut out = Vec::new();
            for part in bytes.chunks(size) {
                d.0.extend(part);
                out.extend(std::iter::from_fn(|| d.next()));
            }
            assert_eq!(out.iter().map(|f| f.request).collect::<Vec<_>>(), [0, 7, 9], "pieces of {size}");
            assert_eq!(out[1].payload, [0xF5; 300]);
        }
    }

    #[test]
    fn a_damaged_frame_is_dropped_and_the_next_one_is_read() {
        let good = encode(END, 2, &DONE);
        let first = encode(DATA, 1, &[5; 40]);
        for i in 0..first.len() {
            let mut bad = first.clone();
            bad[i] ^= 0x10;
            let mut d = Decoder([bad, good.clone()].concat());
            assert_eq!(d.next().map(|f| f.request), Some(2), "byte {i}");
        }
    }

    #[test]
    fn a_capture_arrives_in_volts_with_times_from_the_trigger() {
        let (a, b) = cable();
        let dev = device(b, |w, f, _| {
            if f.kind == ARM {
                let (head, chunks) = capture(1050);
                put(w, ARMED, f.request, &[]);
                // Late pieces of an older capture must not end up in this one.
                put(w, DATA, f.request - 1, &chunks[1]);
                put(w, CAPTURE, f.request, &head);
                chunks.iter().for_each(|c| put(w, DATA, f.request, c));
                put(w, END, f.request, &DONE);
            }
            true
        });
        let (probe, events) = connect(a);
        let Event::Connected(i) = next(&events) else { panic!() };
        assert_eq!((i.name(), i.chip, i.test_pin), ("ESP32 DevKit V1 (30-pin)", Chip::Esp32, 4));
        assert_eq!((i.digital, i.analog, &i.mac[..]), (vec![18, 19], vec![34, 35], "AA:01:02:03:04:05"));
        let id = probe.arm(analog_request());
        assert_eq!(next(&events), Event::Armed(id));
        let Event::Captured(got, c) = next(&events) else { panic!() };
        assert_eq!(got, id);
        let Samples::Analog(s) = &c.samples else { panic!() };
        assert_eq!((s.period_ns, s.channels[0].start_ns, s.channels[0].pin), (20_000.0, -200_000, 34));
        assert_eq!((s.channels[0].volts.len(), s.channels[0].volts[1049]), (1050, 1.049));
        assert_eq!((c.quality.rate_hz, c.quality.range), (50_000.0, (0.142, 3.1)));
        assert_eq!(c.notes(), Vec::<String>::new());
        probe.close();
        assert_eq!(dev.join().unwrap(), [ARM]);
    }

    #[test]
    fn missing_pieces_are_asked_for_again() {
        let (a, b) = cable();
        let dev = device(b, |w, f, _| {
            let (head, chunks) = capture(3000);
            match f.kind {
                ARM => {
                    put(w, ARMED, f.request, &[]);
                    put(w, CAPTURE, f.request, &head);
                    for (i, c) in chunks.iter().enumerate() {
                        let mut bytes = encode(DATA, f.request, c);
                        if matches!(i, 1 | 2 | 5) {
                            bytes[50] ^= 1;
                        }
                        let _ = w.write_all(&bytes);
                    }
                }
                FETCH => {
                    let mut p = Fields(&f.payload);
                    let (from, count) = (p.u32().unwrap() as usize, p.u32().unwrap() as usize);
                    chunks[from..from + count].iter().for_each(|c| put(w, DATA, f.request, c));
                    put(w, END, f.request, &DONE);
                }
                _ => {}
            }
            true
        });
        let (probe, events) = connect(a);
        next(&events);
        let id = probe.arm(analog_request());
        assert_eq!(next(&events), Event::Armed(id));
        let Event::Captured(_, Capture { samples: Samples::Analog(s), .. }) = next(&events) else { panic!() };
        assert!(s.channels[0].volts.iter().enumerate().all(|(i, v)| *v == i as f64 / 1e3));
        probe.close();
        assert_eq!(dev.join().unwrap(), [ARM, FETCH, FETCH]);
    }

    #[test]
    fn a_link_that_damages_everything_gives_up_with_advice() {
        let (a, b) = cable();
        device(b, |w, f, _| {
            if f.kind == ARM {
                put(w, CAPTURE, f.request, &capture(1000).0);
            }
            put(w, END, f.request, &DONE);
            true
        });
        let (probe, events) = connect(a);
        next(&events);
        probe.arm(analog_request());
        assert!(matches!(next(&events), Event::Failed { message, .. } if message.contains("cable")));
    }

    #[test]
    fn nothing_is_written_to_a_board_that_is_not_the_instrument() {
        let (a, mut b) = cable();
        let (probe, events) = connect(a);
        let robot = std::thread::spawn(move || {
            for _ in 0..80 {
                if b.write_all(b"target:120.0,rpm:118.2\n\xF5\xC1").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            b.rx.try_iter().flatten().count()
        });
        let id = probe.arm(analog_request());
        probe.cancel();
        probe.force();
        assert!(matches!(next(&events), Event::Failed { request, .. } if request == id));
        assert!(matches!(next(&events), Event::Lost(m) if m.contains("not a Solder probe") && m.contains("COM7")));
        probe.close();
        assert_eq!(robot.join().unwrap(), 0);
    }

    #[test]
    fn another_protocol_version_says_so() {
        let (a, mut b) = cable();
        let mut f = hello(0, 1);
        f[2] = 9;
        f[8] = crc32(&f[2..8]) as u8;
        let end = f.len() - TAIL;
        let crc = crc32(&f[2..end]).to_le_bytes();
        f[end..].copy_from_slice(&crc);
        b.write_all(&f).unwrap();
        let (_probe, events) = connect(a);
        assert_eq!(next(&events), Event::Outdated { theirs: 9 });
    }

    #[test]
    fn unplugging_in_the_middle_of_a_transfer_is_noticed() {
        let (a, b) = cable();
        device(b, |w, f, _| {
            let (head, chunks) = capture(3000);
            put(w, CAPTURE, f.request, &head);
            put(w, DATA, f.request, &chunks[0]);
            false
        });
        let (probe, events) = connect(a);
        next(&events);
        probe.arm(analog_request());
        assert_eq!(next(&events), Event::Lost("COM7 was disconnected.".into()));
    }

    #[test]
    fn a_silent_instrument_is_reported() {
        let (a, mut b) = cable();
        b.write_all(&hello(0, 1)).unwrap();
        let (_probe, events) = connect(a);
        assert!(matches!(next(&events), Event::Connected(_)));
        assert!(matches!(next(&events), Event::Lost(m) if m.contains("stopped answering")));
        drop(b);
    }

    #[test]
    fn a_lost_request_is_sent_again() {
        let (a, b) = cable();
        let mut asked = 0;
        let dev = device(b, move |w, f, busy| {
            asked += 1;
            if asked == 2 {
                *busy = f.request;
                put(w, ARMED, f.request, &[]);
            }
            true
        });
        // A computer that stands still for a moment is no unplugged instrument.
        let (probe, events) = connect_with(a, Timing { hello: Duration::from_secs(20), silence: Duration::from_secs(20), ..QUICK });
        next(&events);
        let id = probe.arm(analog_request());
        assert_eq!(next(&events), Event::Armed(id));
        let second = probe.arm(analog_request());
        assert!(matches!(next(&events), Event::Failed { request, .. } if request == second));
        probe.close();
        assert_eq!(dev.join().unwrap(), [ARM, ARM, CANCEL], "closing also stops the capture");
    }

    #[test]
    fn a_capture_asked_for_right_after_a_cancel_waits_for_its_turn() {
        let (a, b) = cable();
        let dev = device(b, |w, f, busy| {
            match f.kind {
                ARM if *busy != 0 => put(w, FAILED, f.request, b"\x01\x04busy"),
                ARM => {
                    *busy = f.request;
                    put(w, ARMED, f.request, &[]);
                }
                CANCEL => {
                    *busy = 0;
                    put(w, END, f.request, &[2, 0, 0, 0, 0]);
                }
                _ => {}
            }
            true
        });
        let (probe, events) = connect(a);
        let Event::Connected(_) = next(&events) else { panic!() };
        let wait = || Request { timeout: None, ..analog_request() };
        let first = probe.arm(wait());
        assert_eq!(next(&events), Event::Armed(first));
        probe.cancel();
        let second = probe.arm(wait());
        assert_eq!((next(&events), next(&events)), (Event::Stopped(first), Event::Armed(second)));
        // Many changes in a row: only the last one is measured, and each has an end.
        let all: Vec<u16> = (0..3).map(|_| { probe.cancel(); probe.arm(wait()) }).collect();
        let mut ended = Vec::new();
        loop {
            match next(&events) {
                Event::Stopped(n) => ended.push(n),
                Event::Armed(n) if n == all[2] => break,
                Event::Armed(_) => {}
                e => panic!("{e:?}"),
            }
        }
        ended.sort();
        assert_eq!(ended, [second, all[0], all[1]]);
        // Stopped before it had its turn.
        probe.cancel();
        let never = probe.arm(wait());
        probe.cancel();
        let mut ends = [next(&events), next(&events)].map(|e| match e { Event::Stopped(n) => n, e => panic!("{e:?}") });
        ends.sort();
        assert_eq!(ends, [all[2], never]);
        drop(probe);
        dev.join().unwrap();
    }

    #[test]
    fn no_trigger_and_cancel_are_told_apart() {
        let (a, b) = cable();
        device(b, |w, f, busy| {
            match f.kind {
                ARM => {
                    *busy = f.request;
                    put(w, ARMED, f.request, &[]);
                }
                CANCEL => {
                    *busy = 0;
                    put(w, END, f.request, &[2, 0, 0, 0, 0]);
                }
                FORCE => {
                    *busy = 0;
                    put(w, END, f.request, &[1, 3, 0, 0, 0]);
                }
                _ => {}
            }
            true
        });
        let (probe, events) = connect(a);
        next(&events);
        let id = probe.arm(analog_request());
        assert_eq!(next(&events), Event::Armed(id));
        probe.cancel();
        assert_eq!(next(&events), Event::Stopped(id));
        let id = probe.arm(analog_request());
        assert_eq!(next(&events), Event::Armed(id));
        probe.force();
        assert_eq!(next(&events), Event::NoTrigger { request: id, lost: 3 });
    }

    #[test]
    fn impossible_requests_are_refused_with_a_way_out() {
        let i = Instrument::parse(&hello(0, 0)[HEAD..]).unwrap().0;
        let say = |change: &dyn Fn(&mut Request)| {
            let mut r = analog_request();
            change(&mut r);
            r.check(&i).err().unwrap_or_default()
        };
        assert_eq!(say(&|_| {}), "");
        assert!(say(&|r| r.pins = vec![]).contains("GPIO34, GPIO35"));
        assert!(say(&|r| r.pins = vec![18]).contains("GPIO18 cannot"));
        assert!(say(&|r| r.pins = vec![35]).contains("Add that pin"));
        assert!(say(&|r| r.after = Duration::ZERO).contains("how long"));
        assert!(say(&|r| r.after = Duration::from_secs(2)).contains("32768 samples of each pin, which is 655.4 ms"));
        assert!(say(&|r| r.after = Duration::from_secs(5000)).contains("one hour"));
        assert!(say(&|r| r.trigger.as_mut().unwrap().level = 5.0).contains("3.3 V"));
        let rate = |rate_hz| move |r: &mut Request| r.mode = Mode::Analog { rate_hz, range: Range::Full };
        assert!(say(&rate(250_001)).contains("1 to 250000"));
        assert!(say(&rate(0)).contains("rate"));
        assert_eq!(say(&rate(10)), "", "slow rates are averaged");
        assert!(say(&|r| r.mode = Mode::Continuous { rate_hz: 40_000, range: Range::Full }).contains("1 to 29323"));
    }

    #[test]
    fn dividers_show_the_real_voltage() {
        let d = Divider { top: 30e3, bottom: 10e3 };
        let mut v = [0.0, 1.5, 3.0];
        d.scale(&mut v);
        assert_eq!((v, d.at_pin(12.0)), ([0.0, 6.0, 12.0], 3.0));
        for highest in [3.3, 5.0, 12.6, 25.2, 50.0] {
            assert!(Divider::for_highest(highest).unwrap().at_pin(highest) <= 2.5, "{highest} V");
        }
        assert_eq!((Divider::for_highest(2.0), Divider::for_highest(230.0), Divider::for_highest(f64::NAN)), (None, None, None));
    }

    #[test]
    fn probe_pins_are_on_the_header_and_free_of_other_duties() {
        // The camera has the pins that an instrument needs.
        for b in BOARDS.iter().filter(|b| b.can_measure()) {
            let (w, c) = (wiring(b), b.chip);
            assert!(w.digital.len() >= 7 && w.analog.len() >= 4, "{}", b.id);
            for p in w.digital.iter().chain(w.analog).chain([&w.test]) {
                assert!(b.has_pad(*p), "{}: GPIO{p} has no pad", b.id);
                assert!(!c.flash(*p) && c.strapping(*p).is_none(), "{}: GPIO{p}", b.id);
                let (tx, rx) = c.uart0();
                assert!(*p != tx && *p != rx && c.usb().is_none_or(|(m, d)| *p != m && *p != d), "{}: GPIO{p}", b.id);
            }
            assert!(w.analog.iter().all(|p| c.adc(*p).is_some_and(|a| a.0 == 1)), "{}", b.id);
            assert!(!w.digital.contains(&w.test) && !w.analog.contains(&w.test) && !c.input_only(w.test), "{}", b.id);
            if c == Chip::Esp32 {
                // One register read has to see them all, in 11 bits.
                let (low, high) = (w.digital.iter().min().unwrap(), w.digital.iter().max().unwrap());
                assert!(high < &32 && high - low < 11, "{}", b.id);
            }
        }
    }

    #[test]
    fn installing_needs_a_port_that_is_not_the_robot() {
        let dir = tempfile::tempdir().unwrap();
        let (at, b) = (dir.path().join(".solder/probe"), by_id("esp32-c3-supermini").unwrap());
        for (port, robot) in [("", None), (crate::serial::SIMULATOR, None), ("/dev/cu.usb1", Some("/dev/tty.usb1")), ("COM3", Some("com3"))] {
            assert!(Install::new(&at, b, port, robot).is_err(), "{port:?}");
            assert!(!at.exists());
        }
        let i = Install::new(&at, b, "/dev/cu.usb2", Some("/dev/cu.usb1")).unwrap();
        let ask = i.confirmation();
        assert!(ask.contains("/dev/cu.usb2") && ask.contains("SuperMini") && ask.contains("not your robot"));
        assert_eq!((i.project.board.id, i.project.kind), (b.id, crate::project::Kind::PlatformIo));
        // Without PlatformIO on this computer there is nothing to compare.
        if let Ok(steps) = i.confirmed() {
            assert_eq!(steps[0].args, ["run", "-t", "upload", "--upload-port", "/dev/cu.usb2"]);
        }
    }

    #[test]
    fn firmware_folders_are_complete_for_every_board_and_replace_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        for b in BOARDS.iter().filter(|b| b.can_measure()) {
            let at = dir.path().join(b.id);
            let p = write_firmware(&at, b).unwrap();
            assert_eq!(p.board.id, b.id);
            for f in ["platformio.ini", "src/pins.h"] {
                let text = fs::read_to_string(at.join(f)).unwrap();
                assert!(!text.contains("{{") && !text.contains("}}"), "{f}: {text}");
            }
            assert_eq!(fs::read_to_string(at.join("platformio.ini")).unwrap().contains("CDC_ON_BOOT"), b.needs_cdc_flags);
            write_firmware(&at, b).unwrap();
        }
        assert!(write_firmware(&dir.path().join("uno"), by_id("arduino-uno").unwrap()).is_err_and(|e| e.to_string().contains("cannot measure")));
        let mine = dir.path().join("mine");
        fs::create_dir(&mine).unwrap();
        fs::write(mine.join("platformio.ini"), "[env:x]\n").unwrap();
        assert!(write_firmware(&mine, &BOARDS[0]).is_err());
        assert_eq!(fs::read_to_string(mine.join("platformio.ini")).unwrap(), "[env:x]\n");
    }

    #[test]
    fn a_closed_probe_ends_its_thread_and_a_missing_port_says_why() {
        let (tx, rx) = channel();
        let probe = Probe::open("/dev/does-not-exist", move |e| drop(tx.send(e)));
        assert!(matches!(rx.recv().unwrap(), Event::Lost(m) if m.contains("does-not-exist")));
        probe.close();
        assert!(rx.recv().is_err(), "thread ended");
    }

    /// The real framing, triggers and memory of the firmware, compiled for this
    /// computer with made-up signals. See `probe/test/device.cpp`.
    #[cfg(unix)]
    mod firmware {
        use super::*;
        use std::process::{Child, Command, Stdio};
        use std::sync::OnceLock;

        struct Device {
            child: Child,
            rx: Receiver<Vec<u8>>,
            rest: Vec<u8>,
        }

        impl Read for Device {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.rest.is_empty() {
                    self.rest = self.rx.recv_timeout(Duration::from_millis(5)).map_err(|e| match e {
                        RecvTimeoutError::Timeout => ErrorKind::TimedOut,
                        RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe,
                    })?;
                }
                let n = buf.len().min(self.rest.len());
                buf[..n].copy_from_slice(&self.rest[..n]);
                self.rest.drain(..n);
                Ok(n)
            }
        }
        impl Write for Device {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.child.stdin.as_mut().unwrap().write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.child.stdin.as_mut().unwrap().flush()
            }
        }
        impl Drop for Device {
            fn drop(&mut self) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }

        fn start(option: &str) -> (Probe, Receiver<Event>, Instrument) {
            static BUILT: OnceLock<(tempfile::TempDir, std::path::PathBuf)> = OnceLock::new();
            let (_, exe) = BUILT.get_or_init(|| {
                let dir = tempfile::tempdir().unwrap();
                let exe = dir.path().join("device");
                let cc = toolchain::find(&["c++", "g++", "clang++"], &[]).expect("a C++ compiler, which the simulator needs too");
                let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("probe/test/device.cpp");
                let out = Command::new(cc)
                    .args(["-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror", "-fsanitize=undefined,address", "-fno-sanitize-recover=all", "-o"])
                    .arg(&exe).arg(source).output().unwrap();
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
                (dir, exe)
            });
            let mut child = Command::new(exe).arg(option).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let (tx, rx) = channel();
            let mut out = child.stdout.take().unwrap();
            std::thread::spawn(move || {
                let mut buf = [0; 777];
                while let Ok(n) = out.read(&mut buf) {
                    if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            // A loaded computer may be slow, which is not what these tests are about.
            let slow = Timing { hello: Duration::from_secs(30), answer: Duration::from_secs(2), silence: Duration::from_secs(30) };
            let (probe, events) = connect_with(Device { child, rx, rest: Vec::new() }, slow);
            let Event::Connected(i) = next(&events) else { panic!() };
            assert_eq!((i.name(), &i.digital[..], &i.analog[..]), ("ESP32 DevKit V1 (30-pin)", &[18, 19, 21, 22][..], &[34, 35][..]));
            (probe, events, i)
        }

        fn digital(pins: &[u8], pin: u8, when: When, before_us: u64, after_us: u64) -> Request {
            Request {
                mode: Mode::Digital,
                pins: pins.to_vec(),
                trigger: Some(Trigger { pin, when, level: 0.0, hysteresis: 0.0 }),
                before: Duration::from_micros(before_us),
                after: Duration::from_micros(after_us),
                timeout: Some(Duration::from_secs(5)),
            }
        }

        fn captured(probe: &Probe, events: &Receiver<Event>, r: Request) -> Capture {
            let id = probe.arm(r);
            assert_eq!(next(events), Event::Armed(id));
            match next(events) {
                Event::Captured(got, c) if got == id => c,
                e => panic!("{e:?}"),
            }
        }

        fn changes(c: &Capture) -> &Digital {
            match &c.samples {
                Samples::Digital(d) => d,
                _ => panic!(),
            }
        }

        // The made-up signals: GPIO18 is 1 kHz, GPIO19 has a single pulse of
        // 1 us after 0.2 s, GPIO21 is always high, GPIO22 is 1 MHz.

        #[test]
        fn finds_a_rare_pulse_and_shows_what_came_before() {
            let (probe, events, _) = start("");
            let c = captured(&probe, &events, digital(&[18, 19, 21], 19, When::Rising, 5000, 3000));
            let d = changes(&c);
            let pulse = &d.channels[1];
            assert_eq!(pulse.edges.iter().map(|e| e.1).collect::<Vec<_>>(), [false, true, false]);
            assert_eq!(pulse.edges[1].0, 0);
            assert!((pulse.edges[2].0 - 1000).abs() <= 120, "{pulse:?}");
            assert!((-6100..=-5000).contains(&(d.start_ns / 1000)), "{}", d.start_ns);
            assert!((3000..3002).contains(&(d.end_ns / 1000)), "{}", d.end_ns);
            let clock: Vec<i64> = d.channels[0].edges[1..].windows(2).map(|w| w[1].0 - w[0].0).collect();
            assert!(clock.len() >= 14 && clock.iter().all(|t| (t - 500_000).abs() <= 120), "{clock:?}");
            assert_eq!(d.channels[2].edges, [(d.start_ns, true)]);
            assert!((9e6..11e6).contains(&c.quality.rate_hz), "{:?}", c.quality);
            assert!((100..=250).contains(&c.quality.shortest_pulse_ns.unwrap()));
            assert!(!c.quality.truncated && d.blind.is_empty());
        }

        #[test]
        fn marks_the_time_in_which_one_core_had_to_do_something_else() {
            let (probe, events, _) = start("one-core");
            let c = captured(&probe, &events, digital(&[18], 18, When::Rising, 0, 40_000));
            let d = changes(&c);
            assert!((2..=5).contains(&d.blind.len()), "{:?}", d.blind);
            assert!(d.blind.iter().all(|b| (1_990_000..2_100_000).contains(&(b.1 - b.0))), "{:?}", d.blind);
            // Time goes on correctly after the holes.
            let late: Vec<_> = d.channels[0].edges.iter().filter(|e| e.0 > d.blind[0].1 && e.1).collect();
            let seen = late.iter().filter(|e| !d.blind.iter().any(|b| (b.0..=b.1).contains(&e.0)));
            assert!(seen.clone().count() > 10 && seen.clone().all(|e| (e.0 + 500) % 1_000_000 < 1000), "{late:?}");
            assert!(c.notes().iter().any(|n| n.contains("did not look")));
        }

        #[test]
        fn a_full_memory_ends_the_capture_and_says_so() {
            let (probe, events, i) = start("");
            let c = captured(&probe, &events, digital(&[22], 22, When::Either, 100, 1_000_000));
            let d = changes(&c);
            assert!(c.quality.truncated && c.notes()[0].contains("memory"));
            assert!(d.channels[0].edges.len() > i.buffer_bytes as usize / 4 * 2 / 3);
            assert!(d.channels[0].edges[1..].windows(2).all(|w| (w[1].0 - w[0].0 - 500).abs() <= 120));
        }

        #[test]
        fn level_timeout_force_and_cancel_work_on_the_device() {
            let (probe, events, _) = start("");
            let c = captured(&probe, &events, digital(&[18, 21], 21, When::High, 1000, 1000));
            assert_eq!(changes(&c).start_ns, 0, "it was high from the start");

            let mut never = digital(&[21], 21, When::Falling, 0, 1000);
            never.timeout = Some(Duration::from_millis(300));
            let id = probe.arm(never.clone());
            assert_eq!((next(&events), next(&events)), (Event::Armed(id), Event::NoTrigger { request: id, lost: 0 }));

            never.timeout = None;
            let id = probe.arm(never.clone());
            assert_eq!(next(&events), Event::Armed(id));
            probe.cancel();
            assert_eq!(next(&events), Event::Stopped(id));

            let id = probe.arm(never);
            assert_eq!(next(&events), Event::Armed(id));
            probe.force();
            assert!(matches!(next(&events), Event::Captured(_, c) if c.quality.forced));
        }

        // Analog signals: GPIO34 is a triangle of 100 Hz from 0.5 to 2.5 V with
        // noise of 20 mV, GPIO35 is 1 V.

        fn volts(rate_hz: u32, when: When) -> Request {
            Request {
                mode: Mode::Analog { rate_hz, range: Range::Full },
                pins: vec![34, 35],
                trigger: Some(Trigger { pin: 34, when, level: 1.5, hysteresis: 0.05 }),
                before: Duration::from_millis(2),
                after: Duration::from_millis(8),
                timeout: Some(Duration::from_secs(5)),
            }
        }

        #[test]
        fn analog_edges_trigger_once_despite_noise() {
            let (probe, events, _) = start("");
            for (when, slope) in [(When::Rising, 1.0), (When::Falling, -1.0)] {
                let c = captured(&probe, &events, volts(50_000, when));
                let Samples::Analog(a) = &c.samples else { panic!() };
                let (tri, flat) = (&a.channels[0], &a.channels[1]);
                assert_eq!((tri.volts.len(), flat.volts.len(), a.period_ns), (500, 500, 20_000.0));
                // The second channel is measured half a period later.
                assert_eq!((tri.start_ns, flat.start_ns), (-2_000_000, -1_990_000));
                assert!(flat.volts.iter().all(|v| (v - 1.0).abs() < 0.002));
                assert!((tri.volts[100] - 1.5).abs() < 0.03, "{}", tri.volts[100]);
                assert!((tri.volts[50] - (1.5 - slope * 0.4)).abs() < 0.05 && (tri.volts[150] - (1.5 + slope * 0.4)).abs() < 0.05);
            }
        }

        #[test]
        fn slow_analog_rates_are_averages_with_honest_times() {
            let (probe, events, _) = start("");
            let mut r = volts(1000, When::Rising);
            r.after = Duration::from_millis(50);
            let c = captured(&probe, &events, r);
            let Samples::Analog(a) = &c.samples else { panic!() };
            assert_eq!((a.period_ns, c.quality.rate_hz), (1e6, 1000.0));
            assert_eq!(a.channels[0].volts.len(), 52);
            assert!((a.channels[0].volts[2] - a.channels[0].volts[12]).abs() < 0.03, "repeats after 10 ms");
        }

        #[test]
        fn lost_samples_never_shift_the_time() {
            let (probe, events, _) = start("loses");
            let c = captured(&probe, &events, volts(50_000, When::Rising));
            assert!(c.quality.lost > 0 && c.notes().iter().any(|n| n.contains("lost")));
            let Samples::Analog(a) = &c.samples else { panic!() };
            let v = &a.channels[0].volts;
            assert!(v.windows(2).all(|w| (w[0] - w[1]).abs() < 0.05), "no jumps");
        }

        #[test]
        fn a_noisy_cable_still_brings_the_same_capture() {
            let (clean, noisy) = (start(""), start("noisy"));
            let r = digital(&[18, 19, 21, 22], 19, When::Rising, 2000, 2000);
            let [a, b] = [clean, noisy].map(|(p, e, _)| captured(&p, &e, r.clone()));
            assert_eq!(changes(&a).channels, changes(&b).channels);
        }

        #[test]
        fn continuous_captures_run_until_cancelled() {
            let (probe, events, _) = start("");
            let mut r = volts(5000, When::Rising);
            (r.mode, r.trigger) = (Mode::Continuous { rate_hz: 5000, range: Range::Full }, None);
            (r.before, r.after) = (Duration::ZERO, Duration::ZERO);
            let id = probe.arm(r);
            assert_eq!(next(&events), Event::Armed(id));
            let mut end = 0;
            for _ in 0..5 {
                let Event::Part { analog, lost: 0, rate_hz, .. } = next(&events) else { panic!() };
                assert_eq!((rate_hz, analog.channels.len(), analog.channels[0].start_ns), (5000.0, 2, end));
                end += analog.channels[0].volts.len() as i64 * 200_000;
            }
            probe.cancel();
            loop {
                match next(&events) {
                    Event::Part { .. } => {}
                    e => break assert_eq!(e, Event::Stopped(id)),
                }
            }
        }
    }
}
