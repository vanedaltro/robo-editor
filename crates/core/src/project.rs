//! Recognising, creating and scanning projects.

use crate::board::{self, Board, Led};
use crate::circuit::Circuit;
use crate::disk as fs;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PlatformIo,
    Arduino,
    EspIdf,
    Rust,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::PlatformIo => "PlatformIO",
            Kind::Arduino => "Arduino",
            Kind::EspIdf => "ESP-IDF",
            Kind::Rust => "Rust",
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
}

const SETTINGS: &str = "solder.json";
const SKIP: &[&str] = &["target", "build", "node_modules", "managed_components", "__pycache__"];
/// Inside `src` these are ordinary names for a part of the program.
const SKIP_OUTSIDE_SRC: &[&str] = &["target", "build", "managed_components"];
const MAX_FILES: usize = 5000;
const MAX_SOURCE: u64 = 1 << 20;

impl Project {
    pub fn open(root: &Path) -> Result<Self> {
        let root = fs::canonicalize(root).with_context(|| format!("Cannot open {}", root.display()))?;
        let has = |f: &str| fs::is_file(root.join(f));
        let ino = || {
            fs::read_dir(&root).is_ok_and(|d| {
                d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "ino"))
            })
        };
        let kind = if has("platformio.ini") {
            Kind::PlatformIo
        } else if has("Cargo.toml") {
            Kind::Rust
        } else if ino() {
            Kind::Arduino
        } else if has("CMakeLists.txt") {
            Kind::EspIdf
        } else {
            bail!(
                "{} is not an ESP32 project. Solder looks for platformio.ini, Cargo.toml, an .ino sketch or CMakeLists.txt.",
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
        Ok(Self { root, kind, board })
    }

    pub fn name(&self) -> String {
        self.root.file_name().unwrap_or_default().to_string_lossy().into_owned()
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
        let mut budget = MAX_FILES;
        read_dir(&self.root, false, &mut budget)
    }

    /// Source files worth scanning for pins and tunable values.
    pub fn sources(&self) -> Vec<(PathBuf, String)> {
        fn walk(nodes: Vec<Node>, out: &mut Vec<(PathBuf, String)>) {
            for n in nodes {
                if n.is_dir {
                    walk(n.children, out);
                } else if is_source(&n.path)
                    && fs::metadata(&n.path).is_ok_and(|m| m.len() < MAX_SOURCE)
                    && let Ok(text) = fs::read_to_string(&n.path)
                {
                    out.push((n.path, text));
                }
            }
        }
        let mut out = Vec::new();
        walk(self.tree(), &mut out);
        out
    }

    /// The file to show first.
    pub fn main_file(&self) -> Option<PathBuf> {
        let sources: Vec<PathBuf> = self.sources().into_iter().map(|(p, _)| p).collect();
        let is_main = |p: &&PathBuf| p.file_stem().is_some_and(|s| s == "main");
        let is_ino = |p: &&PathBuf| p.extension().is_some_and(|e| e == "ino");
        sources.iter().find(is_main).or_else(|| sources.iter().find(is_ino)).or(sources.first()).cloned()
    }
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
        Kind::Arduino => None,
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
    for line in ini.split_inclusive('\n') {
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
    Rover,
    Sensor,
    Web,
    Level,
    RustBlink,
}

impl Template {
    pub const ALL: [Template; 7] = [
        Template::Blink,
        Template::MotorPid,
        Template::Rover,
        Template::Sensor,
        Template::Web,
        Template::Level,
        Template::RustBlink,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Template::Blink => "Blink",
            Template::MotorPid => "Motor speed control",
            Template::Rover => "Rover head",
            Template::Sensor => "Analog sensor",
            Template::Web => "WiFi switch",
            Template::Level => "Tilt level",
            Template::RustBlink => "Blink in Rust",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Template::Blink => "Checks that your board, cable and tools work.",
            Template::MotorPid => "DC motor with encoder and a PID loop you tune live.",
            Template::Rover => "Ultrasonic sensor on a servo that finds a clear path.",
            Template::Sensor => "Reads, smooths and plots a voltage.",
            Template::Web => "Switches an LED from your phone.",
            Template::Level => "Motion sensor and OLED display on one I2C bus.",
            Template::RustBlink => "Bare-metal Rust with esp-hal.",
        }
    }

    pub fn kind(self) -> Kind {
        if self == Template::RustBlink { Kind::Rust } else { Kind::PlatformIo }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Template::Blink => "blink",
            Template::MotorPid => "motor-speed",
            Template::Rover => "rover-head",
            Template::Sensor => "analog-sensor",
            Template::Web => "wifi-switch",
            Template::Level => "tilt-level",
            Template::RustBlink => "rust-blink",
        }
    }

    pub fn main_source(self, b: &Board) -> String {
        let text = match self {
            Template::Blink => return blink(b),
            Template::MotorPid => include_str!("../templates/motor_pid.cpp"),
            Template::Rover => include_str!("../templates/rover.cpp"),
            Template::Sensor => include_str!("../templates/sensor.cpp"),
            Template::Web => include_str!("../templates/web.cpp"),
            Template::Level => include_str!("../templates/level.cpp"),
            Template::RustBlink => include_str!("../templates/blink.rs"),
        };
        let s = b.suggested;
        [("pwm", s.pwm), ("dir_a", s.dir_a), ("dir_b", s.dir_b), ("enc_a", s.enc_a), ("enc_b", s.enc_b),
         ("servo", s.servo), ("analog", s.analog), ("trig", s.trig), ("echo", s.echo), ("led", s.led),
         ("sda", s.sda), ("scl", s.scl)]
            .iter()
            .fold(text.to_string(), |t, (k, v)| t.replace(&format!("{{{{{k}}}}}"), &v.to_string()))
    }
}

fn blink(b: &Board) -> String {
    let (note, pin, setup, on, off) = match b.led {
        Led::Plain { gpio, active_low } => {
            let (on, off) = if active_low { ("LOW", "HIGH") } else { ("HIGH", "LOW") };
            (
                format!("// The LED on the board is on GPIO{gpio}{}.", if active_low { " and lights when the pin is low" } else { "" }),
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
            format!("// Wiring: GPIO{} -> 220 ohm resistor -> LED -> GND", b.suggested.led),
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
                Template::Rover => "lib_deps = madhephaestus/ESP32Servo\n",
                Template::Level => "lib_deps =\n    adafruit/Adafruit SSD1306\n    adafruit/Adafruit GFX Library\n    adafruit/Adafruit MPU6050\n    adafruit/Adafruit Unified Sensor\n",
                _ => "",
            };
            let ini = format!(
                "[env:{}]\nplatform = espressif32\nboard = {}\nframework = arduino\nmonitor_speed = 115200\n{libs}",
                board.id, board.pio);
            files.push(("platformio.ini", retarget_ini(&ini, board)?));
            files.push(("src/main.cpp", source));
            files.push((".gitignore", ".pio/\n".into()));
        }
    }
    let settings = Settings { board: Some(board.id.into()), ..Default::default() };
    files.push((Circuit::FILE, serde_json::to_string_pretty(&Circuit::starter(template, board))? + "\n"));
    files.push((SETTINGS, serde_json::to_string_pretty(&settings)? + "\n"));
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, text).with_context(|| format!("Cannot write {}", path.display()))?;
    }
    Project::open(&root)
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
            for t in Template::ALL {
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
    fn detects_foreign_projects() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Project::open(dir.path()).is_err());
        fs::write(dir.path().join("platformio.ini"), "[env:x]\nboard = esp32-s3-devkitm-1 ; mine\n").unwrap();
        let p = Project::open(dir.path()).unwrap();
        assert_eq!((p.kind, p.board.chip), (Kind::PlatformIo, crate::board::Chip::Esp32S3));
    }
}
