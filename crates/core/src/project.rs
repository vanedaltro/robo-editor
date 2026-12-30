//! Recognising, creating and scanning projects.

use crate::board::{self, Board, Led};
use crate::circuit::Circuit;
use crate::robot::Plan;
use crate::trial::Suite;
use crate::world::Scene;
use crate::disk as fs;
use crate::syntax::Language;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PlatformIo,
    Arduino,
    EspIdf,
    Rust,
    /// Verilog or SPICE files with no program for a board.
    Hardware,
}

impl Kind {
    /// Why there is nothing to build, upload or run on a board.
    pub fn no_program(self) -> Option<&'static str> {
        (self == Kind::Hardware).then_some("These are circuit files without a program for a board, so there is nothing to build. Open or create an ESP32 project for that.")
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::PlatformIo => "PlatformIO",
            Kind::Arduino => "Arduino",
            Kind::EspIdf => "ESP-IDF",
            Kind::Rust => "Rust",
            Kind::Hardware => "Circuit files",
        }
    }
}

/// Settings kept in `solder.json`, next to the project's own build file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Settings {
    board: Option<String>,
    /// Settings from newer versions survive a round trip.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub kind: Kind,
    pub board: &'static Board,
    /// The file that was opened instead of a folder. Its neighbours stay out of the way.
    pub only: Option<PathBuf>,
}

const SETTINGS: &str = "solder.json";
const SKIP: &[&str] = &["target", "build", "node_modules", "managed_components", "__pycache__"];
/// Inside `src` these are ordinary names for a part of the program.
const SKIP_OUTSIDE_SRC: &[&str] = &["target", "build", "managed_components"];
const MAX_FILES: usize = 5000;
const MAX_SOURCE: u64 = 1 << 20;
/// Extracted netlists are long.
const MAX_CIRCUIT: u64 = 32 << 20;

impl Project {
    /// Opens a folder, or one file with Verilog or SPICE.
    /// What kind of program for a board a folder holds, by the file that each kind has at the top.
    fn program(root: &Path) -> Option<Kind> {
        let has = |f: &str| fs::is_file(root.join(f));
        let ino = || fs::read_dir(root).is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "ino")));
        if has("platformio.ini") {
            Some(Kind::PlatformIo)
        } else if has("Cargo.toml") {
            Some(Kind::Rust)
        } else if ino() {
            Some(Kind::Arduino)
        } else if has("CMakeLists.txt") {
            Some(Kind::EspIdf)
        } else {
            None
        }
    }

    /// The project with a program that a folder belongs to. A circuit file that lies in some
    /// folder above makes no project of it.
    pub fn around(folder: &Path) -> Option<Self> {
        let full = fs::canonicalize(folder).ok()?;
        full.ancestors().find(|f| Self::program(f).is_some()).and_then(|f| Self::open(f).ok())
    }

    pub fn open(root: &Path) -> Result<Self> {
        let root = fs::canonicalize(root).with_context(|| format!("Cannot open {}", root.display()))?;
        if fs::is_file(&root) {
            if !holds_hardware(&root) {
                bail!("Solder opens single files only if they hold Verilog or SPICE. Open the project's folder instead of {}.", root.display());
            }
            let folder = root.parent().context("This file is in no folder")?.to_path_buf();
            return Ok(Self { root: folder, kind: Kind::Hardware, board: &board::BOARDS[0], only: Some(root) });
        }
        let kind = if let Some(kind) = Self::program(&root) {
            kind
        } else if any_file(&read_dir(&root, false, &mut MAX_FILES.clone()), &holds_hardware) {
            Kind::Hardware
        } else {
            bail!(
                "{} is not a project that Solder knows. It looks for platformio.ini, Cargo.toml, an .ino sketch or CMakeLists.txt, and for Verilog or SPICE files.",
                root.display()
            );
        };
        let settings: Settings = fs::read_to_string(root.join(SETTINGS))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let board = settings
            .board
            .and_then(|id| board::by_id(&id))
            .or_else(|| detect_board(&root, kind))
            .unwrap_or(&board::BOARDS[0]);
        Ok(Self { root, kind, board, only: None })
    }

    pub fn name(&self) -> String {
        self.only.as_ref().unwrap_or(&self.root).file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// Remembers the board and, for PlatformIO, updates `platformio.ini` so the
    /// next build targets it.
    pub fn set_board(&mut self, board: &'static Board) -> Result<()> {
        if self.kind == Kind::Rust && board.chip != self.board.chip {
            bail!("A Rust project is tied to its chip through Cargo features. Create a new project for the {}.", board.chip.name());
        }
        let path = self.root.join(SETTINGS);
        let mut settings: Settings = match fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).context("solder.json is not valid JSON")?,
            Err(_) => Settings::default(),
        };
        if self.kind == Kind::PlatformIo {
            let ini = self.root.join("platformio.ini");
            let old = fs::read_to_string(&ini)?;
            let new = retarget_ini(&old, board)?;
            if new != old {
                fs::write(&ini, new)?;
            }
        }
        settings.board = Some(board.id.into());
        fs::write(path, serde_json::to_string_pretty(&settings)? + "\n")?;
        self.board = board;
        Ok(())
    }

    /// Package name from `Cargo.toml`, which is also the ELF file name.
    pub fn crate_name(&self) -> String {
        let manifest = fs::read_to_string(self.root.join("Cargo.toml")).unwrap_or_default();
        manifest
            .lines()
            .skip_while(|l| l.trim() != "[package]")
            .skip(1)
            .take_while(|l| !l.trim_start().starts_with('['))
            .find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == "name").then(|| v.trim().trim_matches('"').to_string())
            })
            .unwrap_or_else(|| self.name())
    }

    /// Project files and folders, folders first, without build output.
    pub fn tree(&self) -> Vec<Node> {
        if let Some(file) = &self.only {
            return vec![Node { path: file.clone(), name: self.name(), is_dir: false, children: Vec::new() }];
        }
        let mut budget = MAX_FILES;
        read_dir(&self.root, false, &mut budget)
    }

    /// Source files worth scanning for pins and tunable values.
    pub fn sources(&self) -> Vec<(PathBuf, String)> {
        self.sources_of(is_source)
    }

    /// The files whose name is `wanted`, with what they say.
    pub fn sources_of(&self, wanted: fn(&Path) -> bool) -> Vec<(PathBuf, String)> {
        fn walk(nodes: Vec<Node>, wanted: fn(&Path) -> bool, out: &mut Vec<(PathBuf, String)>) {
            for n in nodes {
                if n.is_dir {
                    walk(n.children, wanted, out);
                } else if wanted(&n.path)
                    && fs::metadata(&n.path).is_ok_and(|m| m.len() < MAX_SOURCE)
                    && let Ok(text) = fs::read_to_string(&n.path)
                {
                    out.push((n.path, text));
                }
            }
        }
        let mut out = Vec::new();
        walk(self.tree(), wanted, &mut out);
        out
    }

    /// The file to show first.
    pub fn main_file(&self) -> Option<PathBuf> {
        if self.kind == Kind::Hardware {
            return self.main_circuit();
        }
        let sources: Vec<PathBuf> = self.sources().into_iter().map(|(p, _)| p).collect();
        let is_main = |p: &&PathBuf| p.file_stem().is_some_and(|s| s == "main");
        let is_ino = |p: &&PathBuf| p.extension().is_some_and(|e| e == "ino");
        sources.iter().find(is_main).or_else(|| sources.iter().find(is_ino)).or(sources.first()).cloned()
    }

    /// The top of the design, by name, or else a netlist to simulate rather than a part of one.
    fn main_circuit(&self) -> Option<PathBuf> {
        if self.only.is_some() {
            return self.only.clone();
        }
        let files: Vec<PathBuf> = self.sources_of(|p| Language::by_name(p).is_hardware()).into_iter()
            .filter(|(p, text)| Language::of(p, text).is_hardware()).map(|(p, _)| p).collect();
        let is_main = |p: &&PathBuf| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "main" | "top"));
        let is_whole = |p: &&PathBuf| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "cir" | "ckt" | "sp" | "spice" | "sv" | "v" | "va" | "vams"));
        files.iter().find(is_main).or_else(|| files.iter().find(is_whole)).or(files.first()).cloned()
    }
}

/// Whether the file is written in Verilog or SPICE, by its content if its name is not enough.
fn holds_hardware(path: &Path) -> bool {
    Language::by_name(path).is_hardware()
        && fs::metadata(path).is_ok_and(|m| m.len() < MAX_CIRCUIT)
        && fs::read_to_string(path).is_ok_and(|t| Language::of(path, &t).is_hardware())
}

fn any_file(nodes: &[Node], wanted: &dyn Fn(&Path) -> bool) -> bool {
    nodes.iter().any(|n| if n.is_dir { any_file(&n.children, wanted) } else { wanted(&n.path) })
}

pub fn is_source(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(e, "c" | "cc" | "cpp" | "h" | "hpp" | "ino" | "rs")
    })
}

#[derive(Clone, Debug)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub children: Vec<Node>,
}

fn read_dir(dir: &Path, in_src: bool, budget: &mut usize) -> Vec<Node> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut nodes = Vec::new();
    for e in entries.flatten() {
        if *budget == 0 {
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        // `file_type` does not follow links, so a link loop cannot recurse.
        let Ok(kind) = e.file_type() else { continue };
        let hidden = name.starts_with('.') && name != ".cargo";
        let generated = SKIP.contains(&name.as_str()) && !(in_src && SKIP_OUTSIDE_SRC.contains(&name.as_str()));
        if hidden || (kind.is_dir() && generated) {
            continue;
        }
        *budget -= 1;
        let path = e.path();
        nodes.push(Node { name, is_dir: kind.is_dir(), path, children: Vec::new() });
    }
    nodes.sort_by_key(|n| (!n.is_dir, n.name.to_lowercase()));
    for n in nodes.iter_mut().filter(|n| n.is_dir) {
        n.children = read_dir(&n.path, in_src || n.name == "src", budget);
    }
    nodes
}

fn detect_board(root: &Path, kind: Kind) -> Option<&'static Board> {
    let by_chip = |text: &str| {
        // Longest names first: "esp32" is a prefix of the others.
        [("esp32s3", "esp32-s3-devkitc-1"), ("esp32c3", "esp32-c3-devkitm-1"), ("esp32", "esp32-devkit-v1")]
            .iter()
            .find(|(slug, _)| text.contains(slug))
            .and_then(|(_, id)| board::by_id(id))
    };
    match kind {
        Kind::PlatformIo => {
            let ini = fs::read_to_string(root.join("platformio.ini")).ok()?;
            let name = ini.lines().find_map(ini_board)?;
            board::by_pio(name).or_else(|| by_chip(&name.replace(['-', '_'], "")))
        }
        Kind::Rust => by_chip(&fs::read_to_string(root.join("Cargo.toml")).ok()?),
        Kind::EspIdf => by_chip(
            fs::read_to_string(root.join("sdkconfig")).ok()?.lines().find(|l| l.starts_with("CONFIG_IDF_TARGET="))?,
        ),
        // arduino-cli keeps its choice here.
        Kind::Arduino => {
            let text = fs::read_to_string(root.join("sketch.yaml")).ok()?;
            let name = text.lines().find_map(|l| l.trim().strip_prefix("default_fqbn:"))?;
            Board::by_fqbn(name.trim().trim_matches(['"', '\'']))
        }
        Kind::Hardware => None,
    }
}

fn ini_board(line: &str) -> Option<&str> {
    let (k, v) = line.split_once('=')?;
    (k.trim() == "board").then(|| v.split(';').next().unwrap_or("").trim())
}

const CDC_FLAGS: &str = "build_flags =\n    -DARDUINO_USB_MODE=1\n    -DARDUINO_USB_CDC_ON_BOOT=1\n";

fn retarget_ini(ini: &str, board: &Board) -> Result<String> {
    let count = ini.lines().filter(|l| ini_board(l).is_some()).count();
    if count != 1 {
        bail!("platformio.ini has {count} board settings, so Solder left it alone. Edit it by hand.");
    }
    let mut out = String::with_capacity(ini.len());
    // A board of another family needs that family's tools.
    let moves = |line: &str| {
        let (k, v) = line.split_once('=')?;
        let v = v.split(';').next().unwrap_or("").trim();
        let family = v.split([' ', '@']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
        let known = board::BOARDS.iter().any(|b| b.pio_platform() == family);
        (k.trim() == "platform" && known && family != board.pio_platform()).then(|| line.replacen(v, board.pio_platform(), 1))
    };
    for line in ini.split_inclusive('\n') {
        if let Some(new) = moves(line) {
            out.push_str(&new);
            continue;
        }
        match ini_board(line) {
            Some(old) if old != board.pio => out.push_str(&line.replacen(old, board.pio, 1)),
            _ => out.push_str(line),
        }
    }
    if !board.needs_cdc_flags {
        // Only removes the exact block Solder writes, never the user's flags.
        out = out.replace(CDC_FLAGS, "");
    } else if !out.contains("ARDUINO_USB_CDC_ON_BOOT") {
        if out.contains("build_flags") {
            bail!("Add -DARDUINO_USB_MODE=1 -DARDUINO_USB_CDC_ON_BOOT=1 to build_flags in platformio.ini, or this board's Serial output will not reach USB.");
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(CDC_FLAGS);
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Blink,
    MotorPid,
    LineFollower,
    CameraRobot,
    Rover,
    Sensor,
    Web,
    Level,
    RustBlink,
    Robot,
    Circuit,
    Verilog,
}

impl Template {
    pub const ALL: [Template; 12] = [
        Template::Robot,
        Template::Blink,
        Template::MotorPid,
        Template::LineFollower,
        Template::CameraRobot,
        Template::Rover,
        Template::Sensor,
        Template::Web,
        Template::Level,
        Template::Circuit,
        Template::Verilog,
        Template::RustBlink,
    ];

    /// Whether the board has what this needs. The ESP32-CAM has a camera, and few free pins.
    pub fn fits(self, board: &Board) -> bool {
        match self {
            _ if board.has_camera() => matches!(self, Template::Blink | Template::Web | Template::CameraRobot),
            Template::CameraRobot => false,
            Template::Web => board.chip.is_esp(),
            // esp-hal knows pins by the chip's numbers only.
            Template::RustBlink => board.chip.is_esp() && !board.is_arduino(),
            // The picture for the display takes half of the memory of these.
            Template::Level => board.chip != board::Chip::Atmega328p,
            _ => true,
        }
    }

    /// The board to begin with when that one does not fit.
    pub fn board(self, wish: &'static Board) -> &'static Board {
        if self.fits(wish) { wish } else { board::BOARDS.iter().find(|b| self.fits(b)).unwrap_or(wish) }
    }

    pub fn name(self) -> &'static str {
        match self {
            Template::Blink => "Blink",
            Template::MotorPid => "Motor speed control",
            Template::LineFollower => "Line follower",
            Template::CameraRobot => "Camera robot",
            Template::Rover => "Rover head",
            Template::Sensor => "Analog sensor",
            Template::Web => "WiFi switch",
            Template::Level => "Tilt level",
            Template::RustBlink => "Blink in Rust",
            Template::Robot => "Robot builder",
            Template::Circuit => "Program and circuit",
            Template::Verilog => "Verilog block",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Template::Blink => "Checks that your board, cable and tools work.",
            Template::MotorPid => "DC motor with encoder and a PID loop you tune live.",
            Template::LineFollower => "A robot that drives around a track in its own 3D world.",
            Template::CameraRobot => "An ESP32-CAM that follows the line with its camera alone.",
            Template::Rover => "Ultrasonic sensor on a servo that finds a clear path.",
            Template::Sensor => "Reads, smooths and plots a voltage.",
            Template::Web => "Switches an LED from your phone.",
            Template::Level => "Motion sensor and OLED display on one I2C bus.",
            Template::RustBlink => "Bare-metal Rust with esp-hal.",
            Template::Robot => "Choose wheels, motors and sensors. Solder wires them and writes the first code.",
            Template::Circuit => "Holds a voltage steady in a schematic that runs with the program.",
            Template::Verilog => "A counter in Verilog as a chip on the breadboard, with four LEDs.",
        }
    }

    pub fn kind(self) -> Kind {
        if self == Template::RustBlink { Kind::Rust } else { Kind::PlatformIo }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Template::Blink => "blink",
            Template::MotorPid => "motor-speed",
            Template::LineFollower => "line-follower",
            Template::CameraRobot => "camera-robot",
            Template::Rover => "rover-head",
            Template::Sensor => "analog-sensor",
            Template::Web => "wifi-switch",
            Template::Level => "tilt-level",
            Template::RustBlink => "rust-blink",
            Template::Robot => "robot",
            Template::Circuit => "program-and-circuit",
            Template::Verilog => "verilog-block",
        }
    }

    pub fn main_source(self, b: &Board) -> String {
        let text = match self {
            Template::Blink => return blink(b),
            Template::MotorPid => include_str!("../templates/motor_pid.cpp"),
            Template::LineFollower => include_str!("../templates/line_follower.cpp"),
            Template::CameraRobot => include_str!("../templates/camera_robot.cpp"),
            Template::Rover => include_str!("../templates/rover.cpp"),
            Template::Sensor => include_str!("../templates/sensor.cpp"),
            Template::Web => include_str!("../templates/web.cpp"),
            Template::Level => include_str!("../templates/level.cpp"),
            Template::RustBlink => include_str!("../templates/blink.rs"),
            Template::Circuit => include_str!("../templates/program_and_circuit.cpp"),
            Template::Verilog => include_str!("../templates/verilog_block.cpp"),
            Template::Robot => return crate::robot::build::starter(&Plan::default(), b),
        };
        let s = b.suggested;
        [("pwm", s.pwm), ("dir_a", s.dir_a), ("dir_b", s.dir_b), ("enc_a", s.enc_a), ("enc_b", s.enc_b),
         ("servo", s.servo), ("analog", s.analog), ("trig", s.trig), ("echo", s.echo), ("led", s.led),
         ("sda", s.sda), ("scl", s.scl)]
            .iter()
            .fold(plain(text, b), |t, (k, v)| t.replace(&format!("GPIO{{{{{k}}}}}"), &b.pin(*v)).replace(&format!("{{{{{k}}}}}"), &b.in_code(*v)))
    }
}

/// A template without what only the ESP32's core has.
fn plain(text: &str, b: &Board) -> String {
    // Built from a checkout on Windows, the lines may end in another way.
    let text = text.replace("\r\n", "\n");
    if b.chip.is_esp() {
        return text;
    }
    let volts = b.chip.volts();
    let mut text = text.replace("IRAM_ATTR ", "").replace("<ESP32Servo.h>", "<Servo.h>").replace("  head.setPeriodHertz(50);\n", "")
        .replace("Wire.begin(SDA_PIN, SCL_PIN)", "Wire.begin()").replace("const int SDA_PIN = {{sda}};\nconst int SCL_PIN = {{scl}};\n", "")
        .replace("analogReadMilliVolts(SENSOR)", &format!("analogRead(SENSOR) * {:.1} / 1023", volts * 1000.))
        .replace("Keep it below 3.3 V", &format!("Keep it below {volts} V"));
    if volts > 4. {
        text = text.replace(" through a divider (1k over 2k)", "").replace("VCC -> 3V3 ", "VCC -> 5V ").replace(
            "// The HC-SR04 answers at 5 V. Put a divider (1k over 2k) on ECHO, or use the\n// 3.3 V HC-SR04P. Power the servo", "// Power the servo");
    }
    without_printf(&text)
}

/// Writes each `Serial.printf` as calls of `Serial.print`, which every core has.
pub(crate) fn without_printf(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let indent = &line[..line.len() - line.trim_start().len()];
        let Some(rest) = line.trim_start().strip_prefix("Serial.printf(\"") else {
            out.push_str(line);
            continue;
        };
        // None of the formats has a quote inside.
        let (format, rest) = rest.split_once('"').unwrap_or((rest, ")"));
        let args = crate::source::arguments(rest, 0);
        let mut args = args.iter().map(|r| &rest[r.clone()]);
        let mut say = |what: String| out.push_str(&format!("{indent}Serial.{what};\n"));
        let mut words = format;
        while let Some((before, after)) = words.split_once('%') {
            if !before.is_empty() {
                say(format!("print(\"{before}\")"));
            }
            let end = after.find(|c: char| c.is_ascii_alphabetic() && c != 'l').unwrap_or(0);
            let value = args.next().unwrap_or("0");
            match after[..end].trim_end_matches('l').strip_prefix('.') {
                Some(digits) => say(format!("print({value}, {digits})")),
                None => say(format!("print({value})")),
            }
            words = &after[end + 1..];
        }
        match words.strip_suffix("\\n") {
            Some("") => say("println()".into()),
            Some(w) => say(format!("println(\"{w}\")")),
            None => say(format!("print(\"{words}\")")),
        }
    }
    out
}

fn blink(b: &Board) -> String {
    let (note, pin, setup, on, off) = match b.led {
        Led::Plain { gpio, active_low } => {
            let (on, off) = if active_low { ("LOW", "HIGH") } else { ("HIGH", "LOW") };
            (
                format!("// The LED on the board is on {}{}.", b.pin(gpio), if active_low { " and lights when the pin is low" } else { "" }),
                gpio,
                "  pinMode(LED, OUTPUT);\n",
                format!("digitalWrite(LED, {on});"),
                format!("digitalWrite(LED, {off});"),
            )
        }
        Led::Rgb(gpio) => (
            format!("// The LED on the board is an RGB LED on GPIO{gpio}, so it takes a colour.\n// Some board revisions use a different pin; check the label if it stays dark."),
            gpio,
            "",
            "neopixelWrite(LED, 0, 24, 8);".into(),
            "neopixelWrite(LED, 0, 0, 0);".into(),
        ),
        Led::None => (
            format!("// Wiring: {} -> 220 ohm resistor -> LED -> GND", b.pin(b.suggested.led)),
            b.suggested.led,
            "  pinMode(LED, OUTPUT);\n",
            "digitalWrite(LED, HIGH);".into(),
            "digitalWrite(LED, LOW);".into(),
        ),
    };
    format!(
        "{note}\n#include <Arduino.h>\n\nconst int LED = {pin};\n\nvoid setup() {{\n  Serial.begin(115200);\n{setup}}}\n\nvoid loop() {{\n  {on}\n  Serial.println(\"on\");\n  delay(500);\n  {off}\n  Serial.println(\"off\");\n  delay(500);\n}}\n"
    )
}

/// Letters, digits, `-` and `_`, starting with a letter: valid as a folder and
/// as a Cargo package name.
pub fn valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Creates `parent/name` and returns it opened. Never writes into an existing folder.
pub fn create(parent: &Path, name: &str, template: Template, board: &'static Board) -> Result<Project> {
    if !valid_name(name) {
        bail!("Use letters, digits, - and _ in the name, starting with a letter.");
    }
    if !template.fits(board) {
        bail!("{} does not work on the {}. Try the {}.", template.name(), board.name, template.board(board).name);
    }
    let root = parent.join(name);
    fs::create_dir_all(parent).with_context(|| format!("Cannot create {}", parent.display()))?;
    fs::create_dir(&root).with_context(|| format!("Cannot create {}", root.display()))?;
    let source = template.main_source(board);
    let mut files: Vec<(&str, String)> = Vec::new();
    match template.kind() {
        Kind::Rust => {
            let chip = board.chip.slug();
            files.push(("src/main.rs", source));
            files.push(("Cargo.toml", format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\
                 esp-hal = {{ version = \"1.3\", features = [\"{chip}\", \"unstable\"] }}\n\
                 esp-println = {{ version = \"0.19\", features = [\"{chip}\"] }}\n\
                 esp-backtrace = {{ version = \"0.21\", features = [\"{chip}\", \"panic-handler\", \"println\"] }}\n\
                 esp-bootloader-esp-idf = {{ version = \"0.7\", features = [\"{chip}\"] }}\n\n\
                 [profile.release]\nopt-level = \"s\"\nlto = \"fat\"\ncodegen-units = 1\ndebug = 2\n")));
            let build_std = if board.chip.is_xtensa() { "\n[unstable]\nbuild-std = [\"core\"]\n" } else { "" };
            let extra = if board.chip.is_xtensa() { ", \"-C\", \"link-arg=-nostartfiles\"" } else { ", \"-C\", \"force-frame-pointers\"" };
            files.push((".cargo/config.toml", format!(
                "[build]\ntarget = \"{t}\"\n\n[target.{t}]\nrunner = \"espflash flash --monitor --chip {chip}\"\nrustflags = [\"-C\", \"link-arg=-Tlinkall.x\"{extra}]\n{build_std}",
                t = board.chip.rust_target())));
            files.push(("rust-toolchain.toml", if board.chip.is_xtensa() {
                "[toolchain]\nchannel = \"esp\"\n".into()
            } else {
                format!("[toolchain]\nchannel = \"stable\"\ntargets = [\"{}\"]\n", board.chip.rust_target())
            }));
            files.push((".gitignore", "target/\n".into()));
        }
        _ => {
            let libs = match template {
                Template::Rover if !board.chip.is_esp() => "lib_deps = arduino-libraries/Servo\n",
                Template::Rover => "lib_deps = madhephaestus/ESP32Servo\n",
                Template::Level => "lib_deps =\n    adafruit/Adafruit SSD1306\n    adafruit/Adafruit GFX Library\n    adafruit/Adafruit MPU6050\n    adafruit/Adafruit Unified Sensor\n",
                _ => "",
            };
            let ini = format!(
                "[env:{}]\nplatform = {}\nboard = {}\nframework = arduino\nmonitor_speed = 115200\n{libs}",
                board.id, board.pio_platform(), board.pio);
            files.push(("platformio.ini", retarget_ini(&ini, board)?));
            files.push(("src/main.cpp", source));
            files.push((".gitignore", ".pio/\n".into()));
        }
    }
    let settings = Settings { board: Some(board.id.into()), ..Default::default() };
    let circuit = Circuit::starter(template, board);
    if let Some(scene) = Scene::starter(template, &circuit) {
        files.push((Scene::FILE, scene.to_text()));
    }
    if matches!(template, Template::LineFollower | Template::CameraRobot | Template::MotorPid) {
        let params = crate::tune::find(Path::new(""), &template.main_source(board));
        let mut suite = Suite::first(&circuit, template != Template::MotorPid, &params);
        if let Some(t) = suite.tune.as_mut().filter(|_| template == Template::MotorPid) {
            // The speed that is asked for is no setting to improve.
            t.values = ["kp", "ki", "kd"].map(String::from).to_vec();
        }
        files.push((Suite::FILE, suite.to_text()));
    }
    if template == Template::Verilog {
        files.push(("parts/counter.v", crate::own::first_text("counter.v")));
    }
    if template == Template::Circuit {
        let s = board.suggested;
        files.push(("filter.schem", crate::schematic::examples::between_pins(&board.pin(s.pwm), &board.pin(s.analog)).to_text()));
    }
    if template == Template::Robot {
        let params = crate::tune::find(Path::new(""), &template.main_source(board));
        let mut suite = Suite::first(&Circuit::new(board), true, &params);
        for t in &mut suite.tests {
            // Its one sensor does not see what comes from the side, so it may touch something.
            (t.name, t.expect) = ("Drives and does not get stuck".into(), vec!["finally robot.driven > 2".into()]);
        }
        files.push((Suite::FILE, suite.to_text()));
    }
    files.push((Circuit::FILE, serde_json::to_string_pretty(&circuit)? + "\n"));
    files.push((SETTINGS, serde_json::to_string_pretty(&settings)? + "\n"));
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, text).with_context(|| format!("Cannot write {}", path.display()))?;
    }
    let made = Project::open(&root)?;
    if template == Template::Robot {
        crate::robot::build::apply(&made, &Plan::default()).map_err(anyhow::Error::msg)?;
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{board::BOARDS, pins, tune};

    /// The pin checker must have nothing to say about our own examples.
    #[test]
    fn every_template_is_clean_on_every_board() {
        let dir = tempfile::tempdir().unwrap();
        for b in BOARDS {
            for t in Template::ALL.into_iter().filter(|t| t.fits(b)) {
                let p = create(dir.path(), &format!("{}-{}", b.id, t.slug()), t, b).unwrap();
                assert_eq!((p.kind, p.board.id), (t.kind(), b.id));
                let sources = p.sources();
                assert!(!sources[0].1.contains("{{"), "unfilled placeholder in {t:?}");
                let r = pins::analyze(&sources, b);
                assert!(!r.uses.is_empty(), "{t:?} uses no pins on {}", b.id);
                assert!(r.issues.is_empty(), "{t:?} on {}: {:?}", b.id, r.issues);
            }
        }
    }

    #[test]
    fn templates_fit_arduino_boards_with_any_line_ends() {
        let uno = board::by_id("arduino-uno").unwrap();
        for text in [include_str!("../templates/rover.cpp"), include_str!("../templates/level.cpp"), include_str!("../templates/motor_pid.cpp")] {
            let unix = text.replace("\r\n", "\n");
            let made = plain(&unix.replace('\n', "\r\n"), uno);
            assert_eq!(made, plain(&unix, uno));
            assert!(!["setPeriodHertz", "SDA_PIN", "printf", "1k over 2k"].iter().any(|w| made.contains(w)), "{made}");
        }
    }

    #[test]
    fn templates_handle_every_value_they_mark_tunable() {
        for t in Template::ALL {
            let src = t.main_source(&BOARDS[0]);
            for p in tune::find(Path::new("m"), &src) {
                assert!(src.contains(&format!("\"{}\"", p.name)) || src.contains(&format!("\"{}=\"", p.name)),
                    "{t:?} ignores {}", p.name);
            }
        }
    }

    #[test]
    fn create_refuses_existing_folders_and_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("mine")).unwrap();
        assert!(create(dir.path(), "mine", Template::Blink, &BOARDS[0]).is_err());
        for bad in ["", "../up", "a/b", "1abc", "a b"] {
            assert!(create(dir.path(), bad, Template::Blink, &BOARDS[0]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn switching_boards_round_trips_platformio_ini() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = create(dir.path(), "x", Template::Blink, &BOARDS[0]).unwrap();
        let ini = || fs::read_to_string(dir.path().join("x/platformio.ini")).unwrap();
        let before = ini();
        p.set_board(board::by_id("esp32-c3-supermini").unwrap()).unwrap();
        assert!(ini().contains("board = esp32-c3-devkitm-1") && ini().contains("CDC_ON_BOOT=1"));
        assert_eq!(Project::open(&p.root).unwrap().board.id, "esp32-c3-supermini");
        p.set_board(&BOARDS[0]).unwrap();
        assert_eq!(ini(), before);
    }

    #[test]
    fn several_environments_are_left_alone() {
        let ini = "[env:a]\nboard = esp32dev\n[env:b]\nboard = esp32dev\n";
        assert!(retarget_ini(ini, &BOARDS[0]).is_err());
    }

    #[test]
    fn a_folder_in_src_may_be_called_target_or_build() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["target/a.rs", "build/b.rs", "parts/target/c.rs", "src/target/d.rs", "src/build/deep/e.rs", "src/node_modules/f.rs", "Cargo.toml"] {
            let path = dir.path().join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let p = Project::open(dir.path()).unwrap();
        let mut names: Vec<_> = p.sources().iter().map(|(p, _)| p.file_name().unwrap().to_owned()).collect();
        names.sort();
        assert_eq!(names, ["d.rs", "e.rs"]);
    }

    #[test]
    fn circuit_files_are_a_project_as_a_folder_or_alone() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        // These share their endings with SPICE and Verilog.
        write("proof.v", "Require Import Arith.\nTheorem t : forall n, n = n.\n");
        write("deep/cells.lib", "library (cells) {\n}\n");
        assert!(Project::open(dir.path()).is_err());
        let amp = write("deep/amp.cir", "Amplifier\nR1 a 0 1k\n.end\n");
        write("deep/parts.lib", "* parts\n.model d d\n");
        let p = Project::open(dir.path()).unwrap();
        assert_eq!((p.kind, p.kind.label()), (Kind::Hardware, "Circuit files"));
        assert!(p.main_file().unwrap().ends_with("deep/amp.cir") && p.sources().is_empty());
        write("rtl/a.sv", "module a; endmodule\n");
        write("rtl/top.sv", "module top; endmodule\n");
        assert!(p.main_file().unwrap().ends_with("rtl/top.sv"));

        let one = Project::open(&amp).unwrap();
        let names: Vec<_> = one.tree().into_iter().map(|n| n.name).collect();
        assert_eq!((one.kind, one.name().as_str(), names), (Kind::Hardware, "amp.cir", vec!["amp.cir".to_string()]));
        assert!(one.main_file().unwrap().ends_with("deep/amp.cir") && one.root.ends_with("deep"));
        assert!(Project::open(&dir.path().join("proof.v")).unwrap_err().to_string().contains("project's folder"));
        // A program for a board stays what it is.
        write("platformio.ini", "[env:x]\nboard = esp32dev\n");
        assert_eq!(Project::open(dir.path()).unwrap().kind, Kind::PlatformIo);
    }

    #[test]
    fn detects_foreign_projects() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Project::open(dir.path()).is_err());
        fs::write(dir.path().join("platformio.ini"), "[env:x]\nboard = esp32-s3-devkitm-1 ; mine\n").unwrap();
        let p = Project::open(dir.path()).unwrap();
        assert_eq!((p.kind, p.board.chip), (Kind::PlatformIo, crate::board::Chip::Esp32S3));
    }
}
