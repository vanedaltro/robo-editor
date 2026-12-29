//! Compiles a sketch for this computer and runs it against the circuit solver.

pub mod inside;
mod record;
pub(crate) mod tether;
#[cfg(all(feature = "secure", not(target_family = "wasm")))]
mod relay;
#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod sleep_tests;
#[cfg(test)]
mod net_tests;
#[cfg(test)]
mod runtime_tests;

use crate::beside::{self, Setting};
use crate::board::{Board, Chip};
use crate::capture::Capture;
use crate::circuit::Circuit;
use crate::diagnostics::strip_ansi;
use crate::project::{Kind, Project, is_source};
use crate::engine::{self, Activity, Engine, Frame, Pin};
use crate::bus::Buses;
use crate::libraries;
use crate::mishap::{Mishap, Wear};
use crate::power::{Cause, Nap, Sleep};
use crate::scope::Point;
use crate::toolchain::{Missing, Step, find};
use crate::world::Scene;
use anyhow::{Context, Result, bail};
#[cfg(any(target_family = "wasm", test))]
pub use inside::{Program, compile};
use record::{Recorder, Report, Shown};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
#[cfg(test)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
pub use tether::Tether;

pub(crate) const FILES: &[(&str, &str)] = &[
    ("Arduino.h", include_str!("../sim/Arduino.h")),
    ("WiFi.h", include_str!("../sim/WiFi.h")),
    ("WebServer.h", include_str!("../sim/WebServer.h")),
    ("Network.h", include_str!("../sim/Network.h")), ("HTTPClient.h", include_str!("../sim/HTTPClient.h")), ("ESPmDNS.h", include_str!("../sim/ESPmDNS.h")),
    ("net.h", include_str!("../sim/net.h")), ("net.cpp", include_str!("../sim/net.cpp")),
    ("IPAddress.h", WIFI), ("Client.h", WIFI), ("Server.h", WIFI), ("Udp.h", WIFI), ("WiFiClient.h", WIFI), ("WiFiServer.h", WIFI), ("WiFiUdp.h", WIFI), ("WiFiClientSecure.h", WIFI),
    ("WiFiMulti.h", WIFI), ("WiFiType.h", WIFI), ("WiFiGeneric.h", WIFI), ("WiFiSTA.h", WIFI), ("WiFiAP.h", WIFI), ("NetworkClient.h", WIFI), ("NetworkServer.h", WIFI), ("NetworkUdp.h", WIFI),
    ("NetworkClientSecure.h", WIFI), ("esp_wifi.h", WIFI), ("esp_sntp.h", ARDUINO),
    ("Wire.h", include_str!("../sim/Wire.h")),
    ("SPI.h", include_str!("../sim/SPI.h")),
    ("Preferences.h", include_str!("../sim/Preferences.h")),
    ("EEPROM.h", include_str!("../sim/EEPROM.h")),
    ("Ticker.h", include_str!("../sim/Ticker.h")),
    ("binary.h", include_str!("../sim/binary.h")),
    ("pgmspace.h", include_str!("../sim/pgmspace.h")), ("avr/pgmspace.h", "#pragma once\n#include \"../pgmspace.h\"\n"),
    ("ports.h", include_str!("../sim/ports.h")), ("avr/io.h", ARDUINO), ("avr/interrupt.h", ARDUINO),
    ("util/delay.h", "#pragma once\n#include <Arduino.h>\n#define _delay_ms(ms) delayMicroseconds((unsigned)((ms) * 1000.0))\n#define _delay_us(us) delayMicroseconds((unsigned)(us))\n"),
    ("WiFiS3.h", WIFI), ("WiFiSSLClient.h", WIFI),
    ("esp_err.h", include_str!("../sim/esp_err.h")),
    ("esp_idf_version.h", include_str!("../sim/esp_idf_version.h")),
    ("esp_timer.h", include_str!("../sim/esp_timer.h")),
    ("esp32-hal-rmt.h", include_str!("../sim/esp32-hal-rmt.h")),
    ("esp_sleep.h", include_str!("../sim/esp_sleep.h")), ("driver/rtc_io.h", "#pragma once\n#include \"../esp_sleep.h\"\n"),
    ("driver/gpio.h", include_str!("../sim/driver/gpio.h")),
    ("driver/rmt_tx.h", include_str!("../sim/driver/rmt_tx.h")),
    ("driver/rmt_encoder.h", "#pragma once\n#include \"rmt_tx.h\"\n"), ("driver/rmt_common.h", "#pragma once\n#include \"rmt_tx.h\"\n"), ("driver/rmt_types.h", "#pragma once\n#include \"rmt_tx.h\"\n"),
    ("driver/spi_master.h", include_str!("../sim/driver/spi_master.h")),
    ("soc/spi_periph.h", "#pragma once\n#include \"../driver/spi_master.h\"\n"), ("esp_rom_gpio.h", "#pragma once\n#include \"driver/spi_master.h\"\n"),
    ("esp_check.h", include_str!("../sim/esp_check.h")),
    // What Arduino.h has already. Libraries also ask for the parts by name.
    ("Print.h", ARDUINO), ("Printable.h", ARDUINO), ("Stream.h", ARDUINO), ("WString.h", ARDUINO), ("HardwareSerial.h", ARDUINO), ("Esp.h", ARDUINO),
    ("pins_arduino.h", ARDUINO), ("wiring_private.h", ARDUINO), ("esp32-hal.h", ARDUINO), ("esp32-hal-adc.h", ARDUINO), ("esp32-hal-cpu.h", ARDUINO), ("esp32-hal-gpio.h", ARDUINO),
    ("esp32-hal-ledc.h", ARDUINO), ("esp32-hal-log.h", ARDUINO), ("esp32-hal-periman.h", ARDUINO), ("esp32-hal-timer.h", ARDUINO),
    ("esp_attr.h", ARDUINO), ("esp_heap_caps.h", ARDUINO), ("esp_log.h", ARDUINO), ("esp_random.h", ARDUINO), ("esp_system.h", ARDUINO), ("sdkconfig.h", ARDUINO),
    ("freertos/FreeRTOS.h", ARDUINO), ("freertos/event_groups.h", ARDUINO), ("freertos/portmacro.h", ARDUINO), ("freertos/queue.h", ARDUINO),
    ("freertos/semphr.h", ARDUINO), ("freertos/task.h", ARDUINO), ("freertos/timers.h", ARDUINO),
    ("soc/gpio_reg.h", ARDUINO), ("soc/gpio_struct.h", ARDUINO), ("soc/soc.h", ARDUINO), ("rom/ets_sys.h", ARDUINO),
    // Solder's own versions of libraries, which the real ones replace.
    ("libraries/ESP32Servo.h", include_str!("../sim/libraries/ESP32Servo.h")),
    ("libraries/Servo.h", include_str!("../sim/libraries/Servo.h")),
    ("libraries/SoftwareSerial.h", include_str!("../sim/libraries/SoftwareSerial.h")),
    ("libraries/Adafruit_GFX.h", include_str!("../sim/libraries/Adafruit_GFX.h")),
    ("libraries/Adafruit_SSD1306.h", include_str!("../sim/libraries/Adafruit_SSD1306.h")),
    ("libraries/Adafruit_Sensor.h", include_str!("../sim/libraries/Adafruit_Sensor.h")),
    ("libraries/Adafruit_MPU6050.h", include_str!("../sim/libraries/Adafruit_MPU6050.h")),
    ("libraries/Adafruit_NeoPixel.h", include_str!("../sim/libraries/Adafruit_NeoPixel.h")),
    ("libraries/esp_camera.h", include_str!("../sim/libraries/esp_camera.h")),
    ("libraries/solder_laser.h", include_str!("../sim/libraries/solder_laser.h")),
    ("libraries/VL53L0X.h", include_str!("../sim/libraries/VL53L0X.h")),
    ("libraries/Adafruit_VL53L0X.h", include_str!("../sim/libraries/Adafruit_VL53L0X.h")),
    ("libraries/SolderLcd.h", include_str!("../sim/libraries/SolderLcd.h")),
    ("libraries/LiquidCrystal.h", include_str!("../sim/libraries/LiquidCrystal.h")),
    ("libraries/LiquidCrystal_I2C.h", include_str!("../sim/libraries/LiquidCrystal_I2C.h")),
    ("spi.inc", include_str!("../sim/spi.inc")),
    ("timers.inc", include_str!("../sim/timers.inc")),
    ("more.inc", include_str!("../sim/more.inc")),
    ("runtime.cpp", include_str!("../sim/runtime.cpp")),
];
const ARDUINO: &str = "#pragma once\n#include <Arduino.h>\n";
const WIFI: &str = "#pragma once\n#include <WiFi.h>\n";

/// The compile command, and the program it produces.
pub struct Plan {
    pub steps: Vec<Step>,
    pub program: PathBuf,
    /// Where the steps run.
    pub dir: PathBuf,
    /// What the user should know before the build, one line each.
    pub notes: Vec<String>,
}

pub enum Unavailable {
    Missing(Missing),
    Other(String),
}

/// Prepares the simulator's own files and the compile command.
pub fn plan(project: &Project) -> Result<Plan, Unavailable> {
    plan_from(project, true)
}

/// The same with nothing from outside the project, such as the user's Arduino libraries.
pub fn plan_inside(project: &Project) -> Result<Plan, Unavailable> {
    plan_from(project, false)
}

fn plan_from(project: &Project, outside: bool) -> Result<Plan, Unavailable> {
    match project.kind {
        Kind::Rust => return crate::rustsim::plan(project),
        Kind::EspIdf => return Err(Unavailable::Other(
            "Simulation runs Arduino C++ sketches and Rust programs that use esp-hal. ESP-IDF projects need a real board.".into())),
        Kind::Hardware => return Err(Unavailable::Other(
            "Solder simulates programs for a board, and these are circuit files without one.".into())),
        _ => {}
    }
    let compiler = find(&["c++", "g++", "clang++"], &[]).ok_or(Unavailable::Missing(Missing {
        tool: "A C++ compiler for this computer",
        install: if cfg!(target_os = "macos") {
            "Install it with: xcode-select --install"
        } else if cfg!(windows) {
            "Install it with: winget install BrechtSanders.WinLibs.POSIX.UCRT and then start Solder again."
        } else {
            "Install it with your package manager, for example: sudo apt install g++"
        },
    }))?;
    prepare(project, &compiler, outside).map_err(|e| Unavailable::Other(format!("Cannot prepare the simulation: {e:#}")))
}

/// What a build leaves behind to run: the path of a program.
#[cfg(all(not(target_family = "wasm"), not(test)))]
pub type Program = PathBuf;

/// What the simulator's headers need to know about the board.
pub(crate) fn board_flags(board: &Board) -> Vec<String> {
    let mut flags: Vec<String> = board.defines().iter().map(|(name, value)| format!("-D{name}={value}")).collect();
    if board.chip.is_esp() {
        flags.push(format!("-DCONFIG_IDF_TARGET=\"{}\"", board.chip.slug()));
    }
    flags
}

pub(crate) const ABSENT: &str = "absent";

/// Solder's headers that this board has no use for.
fn absent(board: &Board) -> impl Iterator<Item = &'static str> {
    const EVERYWHERE: &[&str] = &["Arduino.h", "Wire.h", "SPI.h", "binary.h", "pgmspace.h", "avr/pgmspace.h", "Print.h", "Printable.h", "Stream.h", "WString.h", "HardwareSerial.h", "pins_arduino.h", "wiring_private.h", "ports.h", "net.h"];
    const NET: &[&str] = &["IPAddress.h", "Client.h", "Server.h", "Udp.h", "WiFi.h", "WiFiClient.h", "WiFiServer.h", "WiFiUdp.h", "WiFiS3.h", "WiFiSSLClient.h", "Network.h"];
    let (esp, avr) = (board.chip.is_esp(), board.is_avr());
    let (wifi, eeprom) = (board.has_wifi(), !matches!(board.chip, Chip::Sam3x8e | Chip::Samd21));
    FILES.iter().map(|f| f.0).filter(move |n| n.ends_with(".h") && !n.starts_with("libraries/")).filter(move |n| match *n {
        "WiFiS3.h" | "WiFiSSLClient.h" => esp || !wifi,
        "avr/io.h" | "avr/interrupt.h" | "util/delay.h" => !avr,
        "EEPROM.h" => !eeprom,
        n if NET.contains(&n) => !wifi,
        n => !esp && !EVERYWHERE.contains(&n),
    })
}

/// Puts an explanation where a sketch looks for a header that its board does not have.
pub(crate) fn write_absent(dir: &Path, board: &Board) -> Result<()> {
    let dir = dir.join(ABSENT);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    for name in absent(board) {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(&dir))?;
        std::fs::write(&path, format!("#error \"{name} is not for the {}. Its libraries do not have it.\"\n", board.name))?;
    }
    Ok(())
}

/// The files that a build looks at, with their paths inside the project.
fn code(project: &Project) -> Vec<(PathBuf, String)> {
    let relative = |(path, text): (PathBuf, String)| (path.strip_prefix(&project.root).unwrap_or(&path).to_path_buf(), text);
    // PlatformIO's lib folder holds libraries, which are compiled only if they are used.
    let not = if project.kind == Kind::PlatformIo { &["test", "tests", "examples", "lib"][..] } else { &["test", "tests", "examples"] };
    let apart = |path: &Path| path.components().next().is_some_and(|c| not.iter().any(|t| c.as_os_str() == *t));
    project.sources().into_iter().map(relative).filter(|(path, _)| is_source(path) && !apart(path)).collect()
}

fn prepare(project: &Project, compiler: &Path, outside: bool) -> Result<Plan> {
    let dir = project.root.join(".solder/sim");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(project.root.join(".solder/.gitignore"), "*\n")?;
    write_files(&dir)?;
    write_absent(&dir, project.board)?;
    let program = dir.join(if cfg!(windows) { "sketch.exe" } else { "sketch" });
    let mut args: Vec<String> = ["-std=gnu++17", "-O1", "-g", "-Wall", "-Wno-unused", "-pthread", "-fdiagnostics-color=never"].map(Into::into).to_vec();
    // Older versions of clang remove `while (true) {}` and run into whatever follows.
    if cfg!(target_os = "macos") || compiler.file_name().is_some_and(|n| n.to_string_lossy().contains("clang")) {
        args.push("-fno-finite-loops".into());
    }
    args.extend(board_flags(project.board));
    // Before Solder's other headers, so that a sketch learns what its board does not have.
    args.push(format!("-I.solder/sim/{ABSENT}"));
    let code = code(project);
    let found = libraries::find(project, &code, compiler, &args, FILES, outside)?;
    args.push("-I.solder/sim".into());
    for d in ["include", "src"] {
        if project.root.join(d).is_dir() {
            args.push(format!("-I{d}"));
        }
    }
    args.extend(found.includes);
    let watched: Vec<(PathBuf, String)> = crate::machine::files::watched(project).into_iter()
        .map(|(p, t)| (p.strip_prefix(&project.root).unwrap_or(&p).to_path_buf(), t)).collect();
    // Their copies are elsewhere and still have to find the headers beside the originals.
    args.extend(watched.iter().map(|w| format!("-I./{}", w.0.parent().unwrap_or(Path::new("")).to_string_lossy())));
    let mut sources = 0;
    let numbers = numbers(&code, project.board);
    for (i, (relative, text)) in code.into_iter().enumerate() {
        let path = &relative;
        match path.extension().and_then(|e| e.to_str()) {
            Some("cpp" | "cc" | "c") => match watched.iter().find(|w| w.0 == *path) {
                // The code of a drawn state machine, which here also says what it does. The debugger
                // and the compiler still name the user's file.
                Some((_, text)) => {
                    // C is compiled as C++ here, which clang remarks on unless the name says so.
                    let copy = dir.join("machines").join(format!("{}.cpp", path.display()));
                    std::fs::create_dir_all(copy.parent().unwrap_or(&dir))?;
                    let shown = path.to_string_lossy().replace('\\', "/");
                    write_if_changed(&copy, &format!("#line 1 \"{shown}\"\n{text}\n{}", numbers[i]))?;
                    args.push(format!(".solder/sim/machines/{shown}.cpp"));
                }
                // A copy that also hands over its variables.
                None if !numbers[i].is_empty() => {
                    let copy = dir.join("watched").join(format!("{}.cpp", path.display()));
                    std::fs::create_dir_all(copy.parent().unwrap_or(&dir))?;
                    let shown = path.to_string_lossy().replace('\\', "/");
                    write_if_changed(&copy, &format!("#line 1 \"{shown}\"\n{text}\n{}", numbers[i]))?;
                    let beside = format!("-I./{}", path.parent().unwrap_or(Path::new("")).to_string_lossy());
                    if !args.contains(&beside) {
                        args.insert(args.len() - sources, beside);
                    }
                    args.push(format!(".solder/sim/watched/{shown}.cpp"));
                }
                None => args.push(relative.to_string_lossy().into_owned()),
            },
            Some("ino") => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let copy = dir.join(format!("{name}.cpp"));
                write_if_changed(&copy, &format!("{}\n{}", sketch(&relative, &text), numbers[i]))?;
                args.push(format!(".solder/sim/{name}.cpp"));
            }
            _ => continue,
        }
        sources += 1;
    }
    if sources == 0 {
        bail!("the project has no C++ files");
    }
    // Global variables are created file by file in this order, on Windows in reverse. Those of
    // the runtime come first, because the constructors of the sketch's may already use pins.
    let first = if cfg!(windows) { args.len() } else { args.len() - sources };
    let mut before = found.objects;
    before.insert(if cfg!(windows) { before.len() } else { 0 }, ".solder/sim/runtime.cpp".into());
    before.push(".solder/sim/net.cpp".into());
    args.splice(first..first, before);
    args.extend(["-o".into(), program.to_string_lossy().into_owned()]);
    if cfg!(windows) {
        args.extend(["-static".into(), "-lws2_32".into()]);
    }
    let mut steps = found.steps;
    steps.push(Step { program: compiler.to_path_buf(), args });
    Ok(Plan { steps, program, dir: project.root.clone(), notes: found.notes })
}

/// Code for the end of each file that hands its global variables to the runtime, or nothing.
/// The quick simulator knows their names. A sketch that it cannot read does without.
fn numbers(code: &[(PathBuf, String)], board: &'static Board) -> Vec<String> {
    let mut out = vec![String::new(); code.len()];
    let files: Vec<(String, String)> = code.iter().map(|(p, t)| (p.to_string_lossy().into_owned(), t.clone())).collect();
    let Ok(vm) = crate::sketch::Vm::new(&files, board) else { return out };
    for (file, name) in vm.names() {
        // A header is read by several files, and a name in it can be one variable or many.
        let source = code.get(file).and_then(|c| c.0.extension()).is_some_and(|e| ["cpp", "cc", "c", "ino"].iter().any(|s| e == *s));
        if source && name.chars().all(|c| c.is_ascii_alphanumeric() || "_:[]".contains(c)) {
            out[file] += &format!(" solderNumber(\"{name}\", [] {{ return static_cast<double>({name}); }});");
        }
    }
    for text in out.iter_mut().filter(|t| !t.is_empty()) {
        *text = format!("void solderNumber(const char *, double (*)());\nnamespace {{ struct SolderNumbers {{ SolderNumbers() {{{text} }} }} solderNumbers; }}\n");
    }
    out
}

/// Solder's Arduino core.
pub(crate) fn write_files(dir: &Path) -> Result<()> {
    for (name, text) in FILES {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
        write_if_changed(&path, text)?;
    }
    Ok(())
}

pub(crate) fn write_if_changed(path: &Path, text: &str) -> Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::write(path, text).with_context(|| path.display().to_string())
}

/// Declarations of a sketch's functions, which the Arduino builder puts ahead of use.
/// Types used in the signatures may be defined in the sketch, so only simple ones count.
pub(crate) fn declarations(text: &str) -> String {
    use std::sync::LazyLock;
    static FUNCTION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?m)^((?:void|bool|int|long|float|double|byte|char|String|unsigned(?: \w+)?|u?int\d+_t)\s+\*?\w+\s*\([^)=;{]*\))\s*\{").unwrap()
    });
    let masked = crate::source::mask(text);
    FUNCTION.captures_iter(&masked).map(|c| format!("{};", c[1].replace('\n', " "))).collect()
}

/// What the Arduino builder does to an `.ino`: include Arduino.h and declare
/// functions ahead of use. `#line` keeps errors pointing at the original.
fn sketch(path: &Path, text: &str) -> String {
    let declarations = declarations(text);
    format!("#include <Arduino.h>\n{declarations}\n#line 1 \"{}\"\n{text}", path.to_string_lossy().replace('\\', "/"))
}

#[derive(Clone, Debug)]
pub enum Event {
    Line(String),
    /// The program itself begins. Loading it can take seconds on a busy computer.
    Started,
    /// Colour of the first addressable LED on a pin, for the one on the board.
    Pixel(u8, [u8; 3]),
    Frame(Frame),
    /// A drawn state machine is in this state now: its name, and the place in its list of states.
    Machine(String, usize),
    /// The sketch ended by itself, with the reason.
    Ended(String),
}

/// Changes made on the canvas while the simulation runs.
#[derive(Default)]
struct Shared {
    circuit: Option<Circuit>,
    pressed: Option<std::collections::HashSet<u32>>,
    /// The robot's world, or that there is none any more.
    scene: Option<Option<Scene>>,
    put: Option<(f64, f64, f64)>,
    input: Vec<String>,
    restart: bool,
    /// What breaks from now on, with the circuit as it is drawn.
    mishaps: Option<(Circuit, Vec<Mishap>)>,
    wear: Wear,
}

impl Shared {
    /// The circuit as it is now, if it was edited or something on it broke or lost contact.
    fn rewired(&mut self, world: &mut dyn Engine, tick: Duration) -> Option<Circuit> {
        let (edited, mishaps) = (self.circuit.take(), self.mishaps.take());
        self.wear.step(edited, mishaps, world, tick.as_secs_f64())
    }

    fn arrange(&mut self, world: &mut dyn Engine) {
        if let Some(s) = self.scene.take() {
            world.set_scene(s);
        }
        if let Some((x, y, heading)) = self.put.take() {
            world.put_robot(x, y, heading);
        }
    }
}

/// A running simulation. Dropping it stops the sketch.
pub struct Simulation {
    shared: Arc<Mutex<Shared>>,
    shown: Arc<Shown>,
    /// To name the terminals that are probed, where it is known.
    circuit: Mutex<Option<(Circuit, &'static Board)>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// In place of the thread, where the sketch runs inside this program.
    runner: Option<Mutex<inside::Runner>>,
}

/// The length of one step, unless the engine wants shorter ones.
pub(crate) const TICK: Duration = Duration::from_millis(10);
/// The share of what is left of a long sleep that each step leaves out, if nothing moves.
const SKIP: f64 = 0.02;
/// Samples or edges kept for each channel: at most 8 MB with the picture held.
const MEMORY: usize = 1 << 18;

impl Simulation {
    pub fn start(program: PathBuf, setting: impl Into<Setting>, board: &'static Board, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::debugged(program, setting, board, None, on_event)
    }

    /// `setting` is the circuit on the breadboard, and with it what runs beside the program.
    /// Like `start`, for a program that a debugger may stop. The circuit stops with it.
    pub fn debugged(program: PathBuf, setting: impl Into<Setting>, board: &'static Board, tether: Option<Tether>, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let setting = setting.into();
        let circuit = setting.circuit.clone();
        let bus = Buses::new(&circuit, board);
        let mut sim = Self::start_tied(program, beside::engine(setting, board), bus, tether, on_event);
        sim.circuit = Mutex::new(Some((circuit, board)));
        sim
    }

    /// The bus follows whichever engine is used, through the voltages in its frames.
    pub fn start_with(program: PathBuf, world: Box<dyn Engine>, bus: Buses, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::start_tied(program, world, bus, None, on_event)
    }

    fn start_tied(program: PathBuf, mut world: Box<dyn Engine>, bus: Buses, tether: Option<Tether>, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let stop: Arc<AtomicBool> = Arc::default();
        let shown = Arc::new(Shown { capture: Arc::new(Mutex::new(Capture::new(MEMORY))), points: Mutex::default() });
        let thread = std::thread::spawn({
            let (shared, stop) = (shared.clone(), stop.clone());
            let on_event = Arc::new(on_event);
            let bus = Arc::new(Mutex::new(bus));
            let mut recorder = Recorder::new(shown.clone());
            move || {
                let mut woke = None;
                while !stop.load(Ordering::SeqCst) {
                    match run(&program, &mut *world, &bus, &mut recorder, &shared, &stop, tether.as_ref(), woke.take(), &on_event) {
                        Ok(Exit::Restart) => on_event(Event::Line("Simulated board restarted.".into())),
                        Ok(Exit::Woke(cause, pins)) => {
                            on_event(Event::Line(format!("Simulated board woke up by {}.", cause.name())));
                            woke = Some((cause, pins));
                        }
                        Ok(Exit::Stopped) => return,
                        Ok(Exit::Ended(why)) => return on_event(Event::Ended(why)),
                        Err(e) => return on_event(Event::Ended(format!("Cannot run the sketch: {e}"))),
                    }
                }
            }
        });
        Self { shared, shown, circuit: Mutex::default(), stop, thread: Some(thread), runner: None }
    }

    /// Interprets the sketch inside this program. It only goes on in `advance`, and
    /// events come with the simulated time since the start.
    pub fn inside(program: inside::Program, setting: impl Into<Setting>, board: &'static Board, on_event: impl Fn(Duration, Event) + Send + 'static) -> Self {
        let shown = Arc::new(Shown { capture: Arc::new(Mutex::new(Capture::new(MEMORY))), points: Mutex::default() });
        let setting = setting.into();
        let circuit = setting.circuit.clone();
        let runner = inside::Runner::new(program, setting, board, shown.clone(), on_event);
        Self { shared: Arc::default(), shown, circuit: Mutex::new(Some((circuit, board))), stop: Arc::default(), thread: None, runner: Some(Mutex::new(runner)) }
    }

    /// Like `inside`, with a frame for every step, so that nothing short is missed.
    pub fn watched(program: inside::Program, setting: impl Into<Setting>, board: &'static Board, on_event: impl Fn(Duration, Event) + Send + 'static) -> Self {
        let mut sim = Self::inside(program, setting, board, on_event);
        if let Some(r) = &mut sim.runner {
            r.get_mut().unwrap().each = 1;
        }
        sim
    }

    /// Lets one step of 10 ms pass for a sketch that runs `inside`, however long that takes.
    pub fn tick(&self) {
        if let Some(r) = &self.runner {
            r.lock().unwrap().tick(&mut self.shared.lock().unwrap());
        }
    }

    /// `start` under a name that is there for every kind of program.
    pub fn program(program: PathBuf, setting: impl Into<Setting>, board: &'static Board, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::debugged(program, setting, board, None, on_event)
    }

    /// Lets this much time pass for a sketch that runs `inside`, or less on a slow computer.
    pub fn advance(&self, real: Duration) {
        if let Some(r) = &self.runner {
            r.lock().unwrap().advance(real, &self.shared);
        }
    }

    /// Puts the circuit on a robot in this world, or takes it off. An edit leaves the robot where
    /// it is, unless its start has moved.
    pub fn set_scene(&self, scene: Option<Scene>) {
        self.shared.lock().unwrap().scene = Some(scene);
    }

    /// Puts the robot somewhere: metres, and radians to the left.
    pub fn put_robot(&self, x: f64, y: f64, heading: f64) {
        self.shared.lock().unwrap().put = Some((x, y, heading));
    }

    pub fn set_circuit(&self, c: Circuit) {
        if let Some((old, _)) = &mut *self.circuit.lock().unwrap() {
            old.clone_from(&c);
        }
        self.shared.lock().unwrap().circuit = Some(c);
    }
    /// Breaks these things and mends all others. Needs a simulation that knows its circuit.
    pub fn set_mishaps(&self, list: Vec<Mishap>) {
        let Some((c, _)) = self.circuit.lock().unwrap().clone() else { return };
        let list = list.into_iter().filter(|m| m.fits(&c)).collect();
        self.shared.lock().unwrap().mishaps = Some((c, list));
    }
    pub fn set_pressed(&self, p: std::collections::HashSet<u32>) {
        self.shared.lock().unwrap().pressed = Some(p);
    }
    pub fn send(&self, line: &str) {
        self.shared.lock().unwrap().input.push(line.replace(['\x01', '\n'], " "));
    }
    /// Chooses what the scope and the logic analyser see, and starts a new
    /// recording with one channel for each point, in this order.
    /// The trigger and the length of the picture stay as they are.
    pub fn set_probes(&self, points: Vec<Point>) {
        let circuit = self.circuit.lock().unwrap();
        let name = |e: &crate::circuit::End| {
            let (c, board) = circuit.as_ref()?;
            let p = c.part(e.part)?;
            Some(format!("{} {}", p.kind.spec().name, p.terminal_name(e.terminal, board)))
        };
        let mut chosen = self.shown.points.lock().unwrap();
        let mut capture = self.shown.capture.lock().unwrap();
        let mut new = Capture::new(MEMORY);
        new.set_trigger(capture.trigger().clone());
        new.set_span(capture.span());
        for p in &points {
            match p {
                Point::Level(gpio) => new.add_digital(circuit.as_ref().map_or_else(|| format!("GPIO{gpio}"), |(_, board)| board.pin(*gpio))),
                Point::Volts(end) => new.add_analog(name(end).unwrap_or_else(|| "Voltage".into())),
            };
        }
        *capture = new;
        *chosen = (chosen.0 + 1, points);
    }
    /// The signals at the probes, in nanoseconds since the sketch started. Edges
    /// carry the time the sketch made them; those of the PWM hardware are computed
    /// from its duty cycle and frequency. Voltages come from the circuit solver.
    /// The simulated I2C and SPI buses pass whole messages, so their pins show no traffic.
    pub fn recording(&self) -> Arc<Mutex<Capture>> {
        self.shown.capture.clone()
    }
    pub fn reset(&self) {
        self.shared.lock().unwrap().restart = true;
    }
}

impl Drop for Simulation {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

enum Exit {
    Stopped,
    Restart,
    /// From deep sleep, by this and these pins.
    Woke(Cause, u64),
    Ended(String),
}

/// Kills the sketch however the run ends.
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The level that a pin reads, by the same thresholds as in the sketch's runtime.
pub(crate) fn reads_high(volts: f64, (low, high): (f64, f64), before: Option<bool>) -> bool {
    if volts > high { true } else if volts < low { false } else { before.unwrap_or(false) }
}

/// What the sketch does with its pins.
#[derive(Default)]
struct Pins {
    /// The program is there and waits for its first step.
    loaded: bool,
    held: BTreeMap<u8, Pin>,
    /// The level now of outputs that the sketch switches itself.
    levels: BTreeMap<u8, bool>,
    /// Pins that changed since the last frame.
    moved: BTreeSet<u8>,
    /// How often the sketch set up a pin, and which ones since the last step.
    modes: u32,
    asked: BTreeSet<u8>,
    /// Time that the sketch has left out and the physics have yet to pause.
    owed: Duration,
    /// The sleep that the sketch is in.
    nap: Option<Nap>,
    /// Colours sent to LEDs that the circuit has not taken yet.
    lights: Vec<(u8, Vec<u8>)>,
    /// Pins of which the user knows that no LED is there.
    unlit: BTreeSet<u8>,
    /// The names of the sketch's global variables, and what they held last.
    names: Vec<Arc<str>>,
    values: Arc<Vec<(Arc<str>, f64)>>,
}

impl Pins {
    /// Gives the circuit what was sent to LEDs. Returns what the user should know.
    fn shine(&mut self, world: &mut dyn Engine, board: &Board) -> Option<String> {
        let mut lost = None;
        for (g, data) in self.lights.drain(..) {
            if !world.light(g, &data) && self.unlit.insert(g) {
                lost = Some(format!("Solder: the sketch sends colours to {}, but no LED strip is there. Add one and wire its DIN to that pin.", board.pin(g)));
            }
        }
        lost
    }

    /// What the pins do now, asleep or awake.
    fn now(&self) -> BTreeMap<u8, Pin> {
        match &self.nap {
            // Without a level, this is the PWM hardware.
            Some(n) => n.pins(&self.held, |g| !self.levels.contains_key(&g)),
            None => self.held.clone(),
        }
    }

    fn activity(&self, gpio: u8, read: bool) -> Activity {
        let (high, pwm, driven) = match self.held.get(&gpio) {
            Some(&Pin::Drive { duty, hz }) => match self.levels.get(&gpio) {
                Some(level) => (*level, None, true),
                None => (duty >= 0.5, Some((duty, hz)), true),
            },
            Some(Pin::Volts(_)) => (read, None, true),
            _ => (read, None, false),
        };
        let moved = self.moved.contains(&gpio) || pwm.is_some_and(|(duty, _)| duty > 0. && duty < 1.);
        Activity { high, pwm, driven, moved }
    }
}

/// The port and password of the helper with secure connections, which starts when a sketch
/// first asks. Nothing in a Solder without it.
#[cfg(all(feature = "secure", not(target_family = "wasm")))]
fn secure(relay: &Mutex<Option<relay::Relay>>) -> String {
    let mut relay = relay.lock().unwrap();
    if relay.is_none() {
        *relay = relay::Relay::start();
    }
    relay.as_ref().map(|r| r.place.clone()).unwrap_or_default()
}
#[cfg(not(all(feature = "secure", not(target_family = "wasm"))))]
fn secure(_: &Mutex<Option<()>>) -> String {
    String::new()
}

/// Whether the program has ended. On macOS one that a debugger holds is the child of that
/// debugger for the time being, so asking for it is an error, but it still runs.
fn ended(child: &mut Child, held: bool) -> std::io::Result<Option<std::process::ExitStatus>> {
    match child.try_wait() {
        #[cfg(target_os = "macos")]
        Err(e) if held && e.raw_os_error() == Some(libc::ECHILD) => Ok(None),
        r => {
            let _ = held;
            r
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(program: &Path, world: &mut dyn Engine, bus: &Arc<Mutex<Buses>>, recorder: &mut Recorder, shared: &Mutex<Shared>, stop: &AtomicBool, tether: Option<&Tether>, woke: Option<(Cause, u64)>, on_event: &Arc<impl Fn(Event) + Send + Sync + 'static>) -> std::io::Result<Exit> {
    let (board, reads) = {
        let mut bus = bus.lock().unwrap();
        bus.restart();
        (bus.board, bus.board.reads())
    };
    world.set_sleep(Sleep::Awake);
    // A debugger stops the sketch between steps, and gets on better with long ones.
    let tick = if tether.is_some() { TICK } else { world.pace() };
    // A picture for about every 30 ms.
    let each = 3 * (TICK.as_micros() / tick.as_micros()) as u32;
    // The parts have power before the sketch starts, or its first words on the bus go unheard.
    bus.lock().unwrap().follow(&mut world.step(&BTreeMap::new(), TICK.as_secs_f64()).0, TICK.as_secs_f64());
    recorder.choose(world);
    recorder.restart();
    let mut command = crate::toolchain::command(program);
    command.env("SOLDER_WATCH", recorder.order()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some((cause, pins)) = woke {
        command.env("SOLDER_WOKE", format!("{} {pins}", cause as u8));
    }
    if tether.is_some() {
        command.env("SOLDER_DEBUG", "1").stderr(Stdio::piped());
    }
    let mut child = Guard(command.spawn()?);
    // Declared after the child, so that the debugger lets go before the child is killed.
    let mut leash = tether.map(|t| t.hold(&mut child.0));
    let input = Arc::new(Mutex::new(child.0.stdin.take().expect("piped")));
    let output = child.0.stdout.take().expect("piped");
    let pins: Arc<Mutex<Pins>> = Arc::default();
    let reader = std::thread::spawn({
        let (pins, on_event, bus, input) = (pins.clone(), on_event.clone(), bus.clone(), input.clone());
        let (reports, turned) = (recorder.reports.clone(), bus.clone());
        // The sketch waits for each answer, so they do not queue behind a tick.
        let relay = Mutex::new(None);
        let answer = move |request: &str| {
            let known = match request.strip_prefix("F ") {
                Some(number) => Some(Some(format!("{} {}", number.trim(), secure(&relay)))),
                None => bus.lock().unwrap().answer(request),
            };
            let Some(answer) = known else { return false };
            if let Some(text) = answer {
                let mut input = input.lock().unwrap();
                let _ = input.write_all(format!("\x01R {text}\n").as_bytes()).and_then(|_| input.flush());
            }
            true
        };
        move || read(output, &pins, &reports, answer, |g, p| turned.lock().unwrap().pin(g, p), &*on_event)
    });
    // Its time begins when it is loaded, which can take Windows a second. One that hangs
    // before that gets its steps all the same, and the warnings that come with them.
    let patience = Instant::now() + Duration::from_secs(5);
    while !pins.lock().unwrap().loaded && !stop.load(Ordering::SeqCst) && ended(&mut child.0, leash.is_some())?.is_none() && Instant::now() < patience {
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut known = 0;
    let mut wires = String::new();
    let mut last: BTreeMap<u8, i64> = BTreeMap::new();
    let mut echoes: BTreeMap<u8, (u8, u32)> = BTreeMap::new();
    let mut shifts: Vec<crate::logic::Answer> = Vec::new();
    // What the sketch reads from each pin.
    let mut levels: BTreeMap<u8, bool> = BTreeMap::new();
    if let Some(l) = &leash {
        while !l.ready() && !stop.load(Ordering::SeqCst) && ended(&mut child.0, leash.is_some())?.is_none() {}
    }
    let (mut late, shared_pins) = (Vec::new(), pins.clone());
    let (mut next, mut ticks, mut paused) = (Instant::now(), 0u32, Duration::ZERO);
    loop {
        if stop.load(Ordering::SeqCst) || leash.as_ref().is_some_and(|l| l.cut()) {
            return Ok(Exit::Stopped);
        }
        if let Some(status) = ended(&mut child.0, leash.is_some())? {
            let reason = leash.as_ref().and_then(|l| l.crash()).or(reader.join().ok().flatten());
            return Ok(if status.code() == Some(42) { Exit::Restart } else { Exit::Ended(reason.unwrap_or_else(|| crash(status))) });
        }
        let mut out = String::new();
        {
            let mut s = shared.lock().unwrap();
            if std::mem::take(&mut s.restart) {
                return Ok(Exit::Restart);
            }
            if let Some(c) = s.rewired(world, tick) {
                bus.lock().unwrap().set_circuit(&c);
                world.set_circuit(c);
            }
            if let Some(p) = s.pressed.take() {
                world.set_pressed(p);
            }
            s.arrange(world);
            for l in s.input.drain(..) {
                out += &format!("{l}\n");
            }
        }
        let now = bus.lock().unwrap().wires();
        if now != wires {
            out += &format!("\x01C {now}\n");
            wires = now;
        }
        if recorder.choose(world) {
            out += &format!("\x01S {}\n", recorder.order());
        }
        let held = {
            let mut pins = pins.lock().unwrap();
            // A program assumes a level when it sets up a pin, so tell it again, and that
            // these readings are not from before.
            last.retain(|g, _| !pins.asked.contains(g));
            pins.asked.clear();
            if std::mem::replace(&mut known, pins.modes) != pins.modes {
                out += &format!("\x01K {known}\n");
            }
            if let Some(why) = pins.shine(world, board) {
                on_event(Event::Line(why));
            }
            world.set_sleep(pins.nap.as_ref().map_or(Sleep::Awake, Nap::sleep));
            pins.now()
        };
        recorder.hear(world);
        let (mut frame, sensed) = world.step(&held, tick.as_secs_f64());
        {
            let mut bus = bus.lock().unwrap();
            bus.follow(&mut frame, tick.as_secs_f64());
            world.hold_low(bus.low()); world.set_registers(bus.registers());
        }
        recorder.feed(world);
        let mut moved: Vec<u8> = Vec::new();
        let waving = |g: u8| sensed.waves.iter().any(|w| w.gpio == g);
        for w in &sensed.waves {
            levels.insert(w.gpio, w.last());
            if w.edges.len() > 1 {
                moved.push(w.gpio);
            }
            // Once it stands still, its last voltage has to follow.
            last.remove(&w.gpio);
            out += &format!("\x01V {}\n", w.line());
        }
        for (g, v) in sensed.gpio.iter().map(|(g, v)| (*g, *v)).filter(|(g, _)| !waving(*g)) {
            let old = levels.get(&g).copied();
            let level = reads_high(v, reads, old);
            levels.insert(g, level);
            if old.is_some_and(|old| old != level) {
                moved.push(g);
            }
            let mv = (v * 1000.).round().clamp(-9999., 99999.) as i64;
            if last.get(&g).is_none_or(|old| (old - mv).abs() >= 2) {
                last.insert(g, mv);
                out += &format!("\x01A {g} {mv}\n");
            }
        }
        for (a, b, n) in late.drain(..).chain(sensed.encoders) {
            moved.extend([a, b]);
            out += &format!("\x01E {a} {b} {n}\n");
        }
        let answers: BTreeMap<u8, (u8, u32)> = sensed.echoes.into_iter().map(|(g, trigger, us)| (g, (trigger, us))).collect();
        for (g, (trigger, us)) in answers.iter().filter(|(g, answer)| echoes.get(g) != Some(answer)) {
            out += &format!("\x01P {g} {us} {trigger}\n");
        }
        for (g, (trigger, _)) in echoes.iter().filter(|(g, _)| !answers.contains_key(g)) {
            out += &format!("\x01P {g} 0 {trigger}\n");
        }
        echoes = answers;
        for a in sensed.answers.iter().filter(|a| !shifts.contains(a)) {
            out += &format!("\x01Q {}\n", a.line());
        }
        for a in shifts.iter().filter(|a| !sensed.answers.iter().any(|b| b.data == a.data)) {
            out += &format!("\x01Q {} -1 -1 -1 -\n", a.data);
        }
        shifts = sensed.answers;
        let mut napping = false;
        if let Some(nap) = &mut pins.lock().unwrap().nap {
            // A long sleep would be dull to watch.
            if let Some(left) = nap.left().filter(|l| nap.slept > 1. && l * SKIP > tick.as_secs_f64())
                && world.rest(left * SKIP)
            {
                nap.slept += left * SKIP;
            }
            let (timer, before) = (nap.left(), nap.slept);
            match nap.step(tick.as_secs_f64(), |g| levels.get(&g) == Some(&true)) {
                Some((cause, wakers)) if nap.deep => return Ok(Exit::Woke(cause, wakers)),
                Some((cause, wakers)) => {
                    // The physics slept in whole steps, and the sketch as long as it asked for.
                    let own = if cause == Cause::Timer { before + timer.unwrap_or(0.) } else { nap.slept };
                    out += &format!("\x01Z {} {wakers} {:.0} {:.0}\n", cause as u8, nap.slept * 1e6, own * 1e6);
                }
                None => napping = true,
            }
        }
        if !napping {
            pins.lock().unwrap().nap = None;
            out += &format!("\x01T {} {}\n", tick.as_micros(), paused.as_micros());
        }
        let send = || {
            let mut input = input.lock().unwrap();
            input.write_all(out.as_bytes()).and_then(|_| input.flush())
        };
        if send().is_err() {
            // The sketch is ending; the next round reports why.
            std::thread::sleep(TICK);
        }
        let mut pins = pins.lock().unwrap();
        // The level of an output is the sketch's doing, and noted there.
        moved.retain(|g| !matches!(pins.held.get(g), Some(Pin::Drive { .. })));
        pins.moved.extend(moved);
        if ticks.is_multiple_of(each) {
            frame.pins = frame.gpio.keys().map(|g| (*g, pins.activity(*g, levels.get(g) == Some(&true)))).collect();
            frame.values = pins.values.clone();
            pins.moved.clear();
        }
        // A busy computer interrupts the sketch, and pulses that it times itself leave this
        // out. Without a pause here its motors would seem to run too fast.
        let pause = pins.owed.min(TICK * 10);
        pins.owed -= pause;
        drop(pins);
        if ticks.is_multiple_of(each) {
            on_event(Event::Frame(frame));
        }
        ticks = ticks.wrapping_add(1);
        next += tick + pause;
        paused += pause;
        let now = Instant::now();
        match next.checked_duration_since(now) {
            Some(rest) => std::thread::sleep(rest),
            None => next = now, // Fell behind, so slow down instead of rushing.
        }
        let Some(l) = leash.as_mut().filter(|_| !napping) else { continue };
        l.sent();
        while !l.caught_up() && !l.cut() && !stop.load(Ordering::SeqCst) && !shared.lock().unwrap().restart && ended(&mut child.0, true)?.is_none() {
            if !l.stopped() {
                continue;
            }
            // Shows what the last lines did to the pins, though no time passes: a microsecond.
            let mut pins = shared_pins.lock().unwrap();
            pins.shine(world, board);
            let (mut frame, sensed) = world.step(&pins.held, 1e-6);
            {
                let mut bus = bus.lock().unwrap();
                bus.follow(&mut frame, 1e-6);
                world.hold_low(bus.low()); world.set_registers(bus.registers());
            }
            late.extend(sensed.encoders);
            frame.pins = frame.gpio.keys().map(|g| (*g, pins.activity(*g, levels.get(g) == Some(&true)))).collect();
            frame.values = pins.values.clone();
            drop(pins);
            on_event(Event::Frame(frame));
        }
    }
}

fn crash(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        let why = match signal {
            libc::SIGSEGV | libc::SIGBUS => "it used a bad pointer or an array index out of range",
            libc::SIGFPE => "it divided an integer by zero",
            libc::SIGABRT => "it aborted, often from an uncaught exception or a double free",
            _ => return format!("The sketch was stopped by signal {signal}."),
        };
        return format!("The sketch crashed: {why}. A real board would restart here.");
    }
    #[cfg(windows)]
    if let Some(why) = match status.code().unwrap_or(0) as u32 {
        0xC000_0005 => Some("it used a bad pointer or an array index out of range"),
        0xC000_0094 => Some("it divided an integer by zero"),
        0xC000_00FD => Some("it ran out of stack, often from a function that calls itself"),
        0xC000_0409 | 3 => Some("it aborted, often from an uncaught exception or a double free"),
        _ => None,
    } {
        return format!("The sketch crashed: {why}. A real board would restart here.");
    }
    format!("The sketch ended ({status}).")
}

/// A sketch that prints without ever ending a line must not fill the memory.
/// Longer than any report, which has at most a few thousand edges.
const LONGEST_LINE: u64 = 1 << 18;

/// Returns the reason the program gave for ending, if any.
fn read(output: impl std::io::Read, pins: &Mutex<Pins>, reports: &Mutex<Vec<Report>>, answer: impl Fn(&str) -> bool, turned: impl Fn(u8, Pin), on_event: &impl Fn(Event)) -> Option<String> {
    let mut reason = None;
    let mut reader = BufReader::new(output);
    let mut raw = Vec::new();
    // The first LED on each pin, to tell only of changes.
    let mut shown = BTreeMap::new();
    while matches!(reader.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut raw), Ok(n) if n > 0) {
        let line = String::from_utf8_lossy(&raw).trim_end_matches(['\n', '\r']).to_string();
        raw.clear();
        let Some(control) = line.strip_prefix('\x01') else {
            if !line.is_empty() {
                on_event(Event::Line(strip_ansi(&line)));
            }
            continue;
        };
        if answer(control) {
            continue;
        }
        if let Some(report) = control.strip_prefix("G ") {
            reports.lock().unwrap().extend(Report::parse(report));
            continue;
        }
        if let Some(why) = control.strip_prefix("X ") {
            reason = Some(why.to_string());
            continue;
        }
        let w: Vec<&str> = control.split(' ').collect();
        if w[0] == "Z" {
            let mut words = [0; Nap::WORDS];
            words.iter_mut().zip(&w[1..]).for_each(|(to, from)| *to = from.parse().unwrap_or(0));
            let nap = Nap::new(words);
            if nap.deep {
                on_event(Event::Line(nap.story()));
            }
            pins.lock().unwrap().nap = Some(nap);
            continue;
        }
        let number = |i: usize| w.get(i).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.);
        let gpio = number(1) as u8;
        let mut pins = pins.lock().unwrap();
        match w[0] {
            "M" => {
                let pin = match number(2) as u8 {
                    0x05 => Pin::PullUp,
                    0x09 => Pin::PullDown,
                    0x03 => Pin::Drive { duty: number(3).clamp(0., 1.), hz: 1000. },
                    _ => Pin::Input,
                };
                pins.modes = pins.modes.wrapping_add(1);
                pins.asked.insert(gpio);
                pins.held.insert(gpio, pin);
                if let Pin::Drive { .. } = pin {
                    pins.levels.insert(gpio, number(3) == 1.);
                }
            }
            "W" => {
                let old = pins.held.insert(gpio, Pin::Drive { duty: number(2).clamp(0., 1.), hz: number(3) });
                // Without a level this is the PWM hardware.
                let was = match w.get(4) {
                    Some(l) => pins.levels.insert(gpio, *l == "1") == Some(*l == "1"),
                    None => pins.levels.remove(&gpio).is_none(),
                };
                if !was || old != pins.held.get(&gpio).copied() {
                    pins.moved.insert(gpio);
                }
            }
            "H" => pins.loaded = true,
            "J" => pins.names.extend(w.get(2).map(|n| Arc::from(*n))),
            "U" => {
                let values = pins.names.iter().cloned().zip(w[1..].iter().filter_map(|v| u64::from_str_radix(v, 16).ok().map(f64::from_bits))).collect();
                pins.values = Arc::new(values);
            }
            "B" => on_event(Event::Started),
            "Q" => if let (Some(name), Some(state)) = (w.get(1), w.get(2).and_then(|s| s.parse().ok())) {
                on_event(Event::Machine(name.to_string(), state));
            },
            "L" => pins.owed += Duration::from_micros(number(1).max(0.) as u64),
            "V" => drop(pins.held.insert(gpio, Pin::Volts(number(2)))),
            "N" => {
                let hex = w.get(2).map_or(&[][..], |x| x.as_bytes());
                let byte = |b: &[u8]| std::str::from_utf8(b).ok().and_then(|b| u8::from_str_radix(b, 16).ok()).unwrap_or(0);
                let data: Vec<u8> = hex.chunks_exact(2).map(byte).collect();
                if let [g, r, b, ..] = data[..]
                    && shown.insert(gpio, [r, g, b]) != Some([r, g, b])
                {
                    on_event(Event::Pixel(gpio, [r, g, b]));
                }
                crate::strip::keep(&mut pins.lights, gpio, data);
            }
            _ => {}
        }
        let held = pins.held.get(&gpio).copied();
        drop(pins);
        match w[0] {
            "Y" if number(2) < 0. => turned(gpio, Pin::Input),
            "Y" => turned(gpio, Pin::Drive { duty: number(2), hz: 0. }),
            // The level now, not the share of the time.
            "W" if w.len() > 4 => turned(gpio, Pin::Drive { duty: number(4), hz: 0. }),
            "M" | "W" | "V" => turned(gpio, held.unwrap_or(Pin::Input)),
            _ => {}
        }
    }
    reason
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::{Template, create};
    use std::sync::mpsc::{Receiver, channel};

    /// Sketches run in real time, so tests must not compete for the processor.
    pub(crate) static TURN: Mutex<()> = Mutex::new(());

    pub(crate) struct Rig {
        _dir: tempfile::TempDir,
        pub(crate) sim: Simulation,
        rx: Receiver<Event>,
        pub(crate) circuit: Circuit,
        _turn: std::sync::MutexGuard<'static, ()>,
    }

    pub(crate) fn launch(template: Template, board: &str, source: Option<&str>) -> Rig {
        launch_on(template, board, source, engine::builtin)
    }

    /// For what is measured to the millisecond. A computer that is busy with something else
    /// disturbs one attempt or two; a mistake in Solder is there every time.
    pub(crate) fn undisturbed(measure: fn()) {
        for attempt in 1..3 {
            if std::panic::catch_unwind(measure).is_ok() {
                return;
            }
            // Past the test's own capture, so that it can be seen how often this happens.
            let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("DISTURBED: attempt {attempt} of 3 failed, once more\n").as_bytes());
        }
        measure();
    }

    /// The compiler's messages for a sketch that must not compile.
    fn refusal(source: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
        std::fs::write(p.root.join("src/main.cpp"), source).unwrap();
        let plan = plan(&p).unwrap_or_else(|_| panic!("no compiler"));
        let step = plan.steps.last().unwrap();
        let out = Command::new(&step.program).args(&step.args).current_dir(&p.root).output().unwrap();
        assert!(!out.status.success(), "it compiled");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    pub(super) fn launch_on(template: Template, board: &str, source: Option<&str>, make: impl FnOnce(Circuit, &'static Board) -> Box<dyn Engine>) -> Rig {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let board = by_id(board).unwrap();
        let p = create(dir.path(), "sketch", template, board).unwrap();
        if let Some(s) = source {
            std::fs::write(p.root.join("src/main.cpp"), s).unwrap();
        }
        start(turn, dir, &p, make)
    }

    pub(crate) fn start(turn: std::sync::MutexGuard<'static, ()>, dir: tempfile::TempDir, p: &Project, make: impl FnOnce(Circuit, &'static Board) -> Box<dyn Engine>) -> Rig {
        start_changed(turn, dir, p, make, |_| {})
    }

    /// `change` may edit the simulator's own files before they are compiled.
    pub(super) fn start_changed(turn: std::sync::MutexGuard<'static, ()>, dir: tempfile::TempDir, p: &Project, make: impl FnOnce(Circuit, &'static Board) -> Box<dyn Engine>, change: impl FnOnce(&Path)) -> Rig {
        let board = p.board;
        let plan = plan(p).unwrap_or_else(|_| panic!("no compiler"));
        change(&p.root.join(".solder/sim"));
        // The sketches that `sketch::tests` compares are careless on purpose.
        let careless = std::fs::read_to_string(p.root.join("src/main.cpp")).is_ok_and(|s| s.contains("-Weverything"));
        for step in &plan.steps {
            let out = Command::new(&step.program).args(&step.args).current_dir(&plan.dir).output().unwrap();
            let log = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(out.status.success(), "{log}");
            assert!(careless || !log.contains("warning"), "{log}");
        }
        let circuit = Circuit::load(&p.root, board).unwrap();
        let (tx, rx) = channel();
        let sim = Simulation::start_with(plan.program, make(circuit.clone(), board), Buses::new(&circuit, board), move |e| drop(tx.send(e)));
        Rig { _dir: dir, sim, rx, circuit, _turn: turn }
    }

    impl Rig {
        /// Waits up to thirty seconds for `pick` to accept an event.
        pub(crate) fn until<T>(&self, what: &str, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(30);
            let mut recent = Vec::new();
            while let Ok(e) = self.rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                if let Some(t) = pick(&e) {
                    return t;
                }
                if let Event::Line(l) | Event::Ended(l) = e {
                    recent.push(l);
                }
            }
            panic!("{what}: {:?}", &recent[recent.len().saturating_sub(5)..]);
        }
        pub(crate) fn line(&self, what: &str, ok: impl Fn(&str) -> bool) -> String {
            self.until(what, |e| match e { Event::Line(l) if ok(l) => Some(l.clone()), _ => None })
        }
    }

    pub(crate) fn field(l: &str, name: &str) -> f64 {
        crate::telemetry::parse(l).into_iter().find(|f| f.0 == name).map_or(f64::NAN, |f| f.1)
    }

    /// A sketch with these parts on the board. Wires are (part, leg, part, leg), part 0 being the board.
    fn wired(source: &str, parts: &[(crate::circuit::Kind, f64)], wires: &[(usize, &str, usize, &str)]) -> (Rig, Vec<u32>) {
        let mut r = launch(Template::Blink, "esp32-devkit-v1", Some(source));
        let b = by_id("esp32-devkit-v1").unwrap();
        let mut ids = vec![r.circuit.board_part().unwrap().id];
        for (kind, value) in parts {
            let id = r.circuit.add(*kind, 40, 20 * ids.len() as i32);
            r.circuit.part_mut(id).unwrap().value = *value;
            ids.push(id);
        }
        for (p, x, q, y) in wires {
            let end = |part, name| crate::circuit::End { part, terminal: r.circuit.part(part).unwrap().terminal(name, b).unwrap() };
            let (x, y) = (end(ids[*p], x), end(ids[*q], y));
            assert!(r.circuit.connect(x, y, 0));
        }
        r.sim.set_circuit(r.circuit.clone());
        (r, ids)
    }

    /// Waits for a line of the sketch, then for the motor to rest, and returns its angle.
    fn rest(r: &Rig, motor: u32, line: &str) -> f32 {
        let (mut said, mut frames, mut angle) = (false, 0, f32::NAN);
        while let Ok(e) = r.rx.recv_timeout(Duration::from_secs(30)) {
            match e {
                Event::Line(l) if l == line => said = true,
                Event::Frame(f) if said => {
                    frames += 1;
                    angle = f.parts[&motor].angle;
                    if frames > 10 {
                        return angle;
                    }
                }
                Event::Ended(why) => panic!("{why}"),
                _ => {}
            }
        }
        panic!("no {line}, {angle}");
    }

    #[test]
    fn a_geared_stepper_goes_there_and_back() {
        undisturbed(|| {
            let (r, ids) = wired("#include <Arduino.h>\nconst int P[] = {16, 17, 18, 19};\n\
                void to(int i) { for (int k = 0; k < 4; k++) digitalWrite(P[k], k == i % 4); delay(6); }\n\
                void setup() { Serial.begin(115200); for (int p : P) pinMode(p, OUTPUT); delay(500);\n\
                  for (int i = 0; i < 256; i++) to(i);\n\
                  Serial.println(\"there\"); delay(1000);\n\
                  for (int i = 255; i >= 128; i--) to(i);\n\
                  Serial.println(\"back\"); }\nvoid loop() { delay(10); }\n",
                &[(crate::circuit::Kind::GearedStepper, 0.)],
                &[(1, "IN1", 0, "GPIO16"), (1, "IN2", 0, "GPIO17"), (1, "IN3", 0, "GPIO18"), (1, "IN4", 0, "GPIO19"), (1, "VCC", 0, "5V"), (1, "GND", 0, "GND")]);
            let there = rest(&r, ids[1], "there");
            let back = rest(&r, ids[1], "back");
            assert!((there - 255. / 2048. * 360.).abs() < 0.1, "{there}");
            assert!((there - back - 127. / 2048. * 360.).abs() < 0.1, "{there} {back}");
        });
    }

    #[test]
    fn a_strip_shows_what_the_library_sends() {
        let (r, ids) = wired("#include <Adafruit_NeoPixel.h>\nAdafruit_NeoPixel strip(8, 5, NEO_GRB + NEO_KHZ800);\n\
            void setup() { strip.begin(); strip.setBrightness(127); strip.setPixelColor(0, 255, 0, 0); strip.setPixelColor(7, strip.Color(0, 0, 200)); strip.show();\n\
              rgbLedWrite(4, 9, 9, 9); }\nvoid loop() { delay(10); }\n",
            &[(crate::circuit::Kind::LedStrip, 8.)], &[(1, "DIN", 0, "GPIO5"), (1, "5V", 0, "5V"), (1, "GND", 0, "GND")]);
        let mut lines = String::new();
        let shown = r.until("lights up", |e| match e {
            Event::Line(l) => { lines += l; None }
            Event::Frame(f) if f.strips[&ids[1]][0] != 0 => Some((f.strips[&ids[1]].clone(), f.parts[&ids[1]].amps)),
            _ => None,
        });
        assert_eq!(*shown.0, [0x7f0000, 0, 0, 0, 0, 0, 0, 0x000064]);
        assert!((shown.1 - 0.0258).abs() < 0.001, "{}", shown.1);
        if !lines.contains("GPIO4") {
            r.line("the lost colours", |l| l.contains("GPIO4, but no LED strip"));
        }
    }

    /// The same on a display with an I2C board as `lcd`, and on one that is wired to pins as `wired`.
    pub(crate) const TEXTS: &str = r#"
#include <LiquidCrystal_I2C.h>
#include <LiquidCrystal.h>
LiquidCrystal_I2C lcd(0x27, 16, 2);
LiquidCrystal wired(16, 17, 18, 19, 23, 25);
byte heart[8] = {B00000, B01010, B11111, B11111, B01110, B00100, B00000, B00000};
void show(SolderLcd &d) {
  d.createChar(1, heart);
  d.clear();
  d.print("lost");
  d.clear();
  d.setCursor(0, 0);
  d.print("Hello, ");
  d.write(1);
  d.setCursor(3, 1);
  d.print(23.456, 1);
  d.write(0xDF);
  d.print('C');
  d.cursor();
  d.scrollDisplayRight();
}
void setup() {
  Serial.begin(115200);
  lcd.init();
  lcd.backlight();
  wired.begin(16, 2);
  show(lcd);
  show(wired);
  Serial.println("shown");
  delay(400);
  lcd.noBacklight();
  wired.noDisplay();
  Serial.println("off");
}
void loop() { delay(10); }
"#;
    pub(crate) const TEXT_WIRES: &[(usize, &str, usize, &str)] = &[
        (1, "VCC", 0, "3V3"), (1, "GND", 0, "GND"), (1, "SDA", 0, "GPIO21"), (1, "SCL", 0, "GPIO22"),
        (2, "VSS", 0, "GND"), (2, "VDD", 0, "5V"), (2, "V0", 0, "GND"), (2, "RW", 0, "GND"), (2, "RS", 0, "GPIO16"), (2, "E", 0, "GPIO17"),
        (2, "D4", 0, "GPIO18"), (2, "D5", 0, "GPIO19"), (2, "D6", 0, "GPIO23"), (2, "D7", 0, "GPIO25"), (2, "A", 0, "5V"), (2, "K", 0, "GND"),
    ];
    /// What both displays show after `shown`.
    pub(crate) fn check_texts(f: &Frame, ids: &[u32]) {
        assert!(f.alerts.is_empty(), "{:?}", f.alerts);
        for id in &ids[1..] {
            let t = &f.texts[id];
            assert_eq!(t.lines(), [" Hello, ①       ", "    23.5°C      "]);
            assert_eq!((t.own[1], t.cursor), ([0, 10, 31, 31, 14, 4, 0, 0], Some(16 + 10)));
        }
        let state = |i: usize| f.parts[&ids[i]].reading(f_kind(i)).unwrap();
        assert_eq!((state(1).as_str(), state(2).as_str()), ("contrast 45%, light on", "contrast 100%, light on"));
    }
    fn f_kind(i: usize) -> crate::circuit::Kind {
        if i == 1 { crate::circuit::Kind::LcdI2c } else { crate::circuit::Kind::Lcd }
    }

    #[test]
    fn text_displays_show_what_the_libraries_send() {
        let (r, ids) = wired(TEXTS, &[(f_kind(1), 90.), (f_kind(2), 0.)], TEXT_WIRES);
        let after = |line: &str| {
            r.line(line, |l| l == line);
            (0..4).for_each(|_| r.until("a frame", |e| matches!(e, Event::Frame(_)).then_some(())));
            r.until("a frame", |e| if let Event::Frame(f) = e { Some(f.clone()) } else { None })
        };
        check_texts(&after("shown"), &ids);
        let f = after("off");
        assert_eq!((f.texts[&ids[1]].light, f.texts[&ids[2]].lines()[0].trim()), (0., ""));
        assert!(f.texts[&ids[1]].lines()[0].contains("Hello") && f.texts[&ids[2]].light > 0.9);
    }

    /// Gives two laser sensors their own addresses as fast as it can, then measures with both.
    pub(crate) const LASERS: &str = r#"
#include <Arduino.h>
#include <Wire.h>
void put(int at, int reg, int value) { Wire.beginTransmission(at); Wire.write(reg); Wire.write(value); Wire.endTransmission(); }
int get(int at, int reg, int count) {
  Wire.beginTransmission(at); Wire.write(reg); Wire.endTransmission();
  Wire.requestFrom(at, count);
  int v = 0;
  while (Wire.available()) v = v << 8 | Wire.read();
  return v;
}
int range(int at) {
  put(at, 0x00, 1);
  while ((get(at, 0x13, 1) & 7) == 0) {}
  int mm = get(at, 0x1E, 2);
  put(at, 0x0B, 1);
  return mm;
}
void setup() {
  Serial.begin(115200);
  Wire.begin(21, 22);
  pinMode(16, OUTPUT); pinMode(17, OUTPUT);
  digitalWrite(16, HIGH); digitalWrite(17, HIGH);
  delay(500);
  digitalWrite(17, LOW);
  put(0x29, 0x8A, 0x30);
  digitalWrite(17, HIGH);
  put(0x29, 0x8A, 0x31);
}
void loop() {
  unsigned long from = millis();
  int a = range(0x30), b = range(0x31);
  int took = millis() - from;
  Serial.printf("a %d b %d model %x %s\n", a, b, get(0x30, 0xC0, 1), took >= 40 && took < 200 ? "in time" : "badly timed");
  delay(20);
}
"#;
    pub(crate) const LASER_WIRES: [(usize, &str, usize, &str); 10] = [
        (1, "VIN", 0, "3V3"), (1, "GND", 0, "GND"), (1, "SDA", 0, "GPIO21"), (1, "SCL", 0, "GPIO22"), (1, "XSHUT", 0, "GPIO16"),
        (2, "VIN", 0, "3V3"), (2, "GND", 0, "GND"), (2, "SDA", 0, "GPIO21"), (2, "SCL", 0, "GPIO22"), (2, "XSHUT", 0, "GPIO17"),
    ];

    /// Pololu's names for the first sensor and Adafruit's for the second, with Solder's own
    /// versions of both. The first one tells by its interrupt pin.
    pub(crate) const LASER_LIBRARIES: &str = r#"
#include <Arduino.h>
#include <Wire.h>
#include <VL53L0X.h>
#include <Adafruit_VL53L0X.h>
VL53L0X near;
Adafruit_VL53L0X far = Adafruit_VL53L0X();
volatile int told = 0;
void IRAM_ATTR tell() { told = told + 1; }
void setup() {
  Serial.begin(115200);
  Wire.begin(21, 22);
  for (int pin : {16, 17}) { pinMode(pin, OUTPUT); digitalWrite(pin, LOW); }
  delay(20);
  digitalWrite(16, HIGH);
  delay(20);
  bool ok = near.init();
  near.setAddress(0x30);
  near.setTimeout(500);
  digitalWrite(17, HIGH);
  delay(20);
  ok = far.begin(0x31) && ok;
  ok = near.setMeasurementTimingBudget(50000) && ok;
  int whole = near.getMeasurementTimingBudget();
  ok = near.setVcselPulsePeriod(VL53L0X::VcselPeriodPreRange, 18) && ok;
  int same = near.getMeasurementTimingBudget();
  Serial.printf("begin %d %d %d\n", ok, abs(whole - 50000) < 200, abs(same - 50000) < 200);
  Serial.printf("wrong %d %d\n", near.setMeasurementTimingBudget(10000), near.setVcselPulsePeriod(VL53L0X::VcselPeriodFinalRange, 18));
  far.configSensor(Adafruit_VL53L0X::VL53L0X_SENSE_LONG_RANGE);
  pinMode(23, INPUT_PULLUP);
  attachInterrupt(digitalPinToInterrupt(23), tell, FALLING);
  near.startContinuous(100);
}
void loop() {
  static int seen = 0;
  if (told == seen) return;
  seen = told;
  int mm = near.readRangeContinuousMillimeters();
  VL53L0X_RangingMeasurementData_t data;
  far.rangingTest(&data, false);
  Serial.printf("near %d late %d far %d status %d\n", mm, near.timeoutOccurred(), data.RangeMilliMeter, data.RangeStatus);
}
"#;

    #[test]
    fn own_laser_libraries_measure_and_tell_by_the_interrupt_pin() {
        use crate::circuit::Kind::LaserSensor;
        let wires = [&LASER_WIRES[..], &[(1, "GPIO1", 0, "GPIO23")]].concat();
        let (mut r, ids) = wired(LASER_LIBRARIES, &[(LaserSensor, 321.), (LaserSensor, 1900.)], &wires);
        r.change(|c| ids[1..].iter().for_each(|id| c.part_mut(*id).unwrap().set_dial(2, 0.)));
        r.line("the beginning", |l| l == "begin 1 1 1");
        r.line("what does not go", |l| l == "wrong 0 0");
        r.line("both", |l| l == "near 321 late 0 far 1900 status 0");
        r.change(|c| c.part_mut(ids[2]).unwrap().value = 2400.);
        r.line("one out of reach", |l| l == "near 321 late 0 far 8190 status 4");
    }

    #[test]
    fn two_laser_sensors_measure_on_one_bus() {
        use crate::circuit::Kind::LaserSensor;
        let (mut r, ids) = wired(LASERS, &[(LaserSensor, 456.), (LaserSensor, 1500.)], &LASER_WIRES);
        r.change(|c| ids[1..].iter().for_each(|id| c.part_mut(*id).unwrap().set_dial(2, 0.)));
        r.line("both", |l| l.starts_with("a 456 b 8190 model ee"));
        r.line("the time they take", |l| l.ends_with("in time"));
        r.change(|c| c.part_mut(ids[2]).unwrap().value = 77.);
        r.line("a target that moves", |l| l.starts_with("a 456 b 77 "));
        let frame = r.until("a frame", |e| match e { Event::Frame(f) => Some(f.clone()), _ => None });
        assert!(frame.alerts.is_empty(), "{:?}", frame.alerts);
    }

    /// Every pulse counts, also while the user looks at one pin after the other with the scope.
    #[test]
    fn a_stepper_makes_every_step_of_a_sketch() {
        undisturbed(|| {
            use crate::circuit::Kind::{Battery, Stepper, StepperDriver};
            let (r, ids) = wired("#include <Arduino.h>\n\
                void setup() { Serial.begin(115200); pinMode(26, OUTPUT); pinMode(27, OUTPUT); digitalWrite(27, HIGH); delay(500);\n\
                  for (int i = 0; i < 700; i++) { digitalWrite(26, HIGH); delayMicroseconds(1500); digitalWrite(26, LOW); delayMicroseconds(1500); }\n\
                  Serial.println(\"there\"); }\nvoid loop() { delay(10); }\n",
                &[(StepperDriver, 0.), (Stepper, 0.), (Battery, 12.)],
                &[(1, "STEP", 0, "GPIO26"), (1, "DIR", 0, "GPIO27"), (1, "RST", 0, "3V3"), (1, "SLP", 0, "3V3"), (1, "VDD", 0, "3V3"), (1, "GND", 0, "GND"),
                    (1, "VMOT", 3, "+"), (3, "-", 0, "GND"), (1, "1A", 2, "A+"), (1, "1B", 2, "A-"), (1, "2A", 2, "B+"), (1, "2B", 2, "B-")]);
            for i in 0..200 {
                r.sim.set_probes(vec![Point::Level(if i % 2 == 0 { 4 } else { 5 })]);
                std::thread::sleep(Duration::from_millis(12));
            }
            let there = rest(&r, ids[2], "there");
            assert!((there - 700. * 1.8).abs() < 0.2, "{} steps", there / 1.8);
        });
    }

    const REGISTER: &[(usize, &str, usize, &str)] = &[(1, "VCC", 0, "3V3"), (1, "GND", 0, "GND"), (1, "OE", 0, "GND"), (1, "SRCLR", 0, "3V3"),
        (1, "SER", 0, "GPIO23"), (1, "SRCLK", 0, "GPIO18"), (1, "RCLK", 0, "GPIO5")];

    /// What a shift register holds, some frames after a line of the sketch.
    fn held(r: &Rig, parts: &[u32], line: &str) -> Vec<u8> {
        r.line(line, |l| l == line);
        let mut frames = 0;
        loop {
            let f = r.until("a frame", |e| if let Event::Frame(f) = e { Some(f.clone()) } else { None });
            frames += 1;
            if frames > 5 {
                assert!(f.alerts.is_empty(), "{:?}", f.alerts);
                return parts.iter().map(|p| f.parts[p].angle as u8).collect();
            }
        }
    }

    #[test]
    fn a_sketch_fills_a_chain_of_shift_registers() {
        use crate::circuit::Kind::ShiftRegister;
        let (r, ids) = wired("#include <Arduino.h>\n#include <SPI.h>\n\
            void show(byte a, byte b) { digitalWrite(5, LOW); shiftOut(23, 18, MSBFIRST, a); shiftOut(23, 18, MSBFIRST, b); digitalWrite(5, HIGH); }\n\
            void setup() { Serial.begin(115200); for (int p : {23, 18, 5}) pinMode(p, OUTPUT); delay(500);\n\
              for (int i = 0; i < 300; i++) show(i, ~i);\n\
              show(0xC5, 0x36); Serial.println(\"by hand\"); delay(1000);\n\
              digitalWrite(5, LOW); shiftOut(23, 18, LSBFIRST, 0x01); digitalWrite(5, HIGH); Serial.println(\"backwards\"); delay(1000);\n\
              SPI.begin(18, 19, 23); SPI.beginTransaction(SPISettings(1000000, MSBFIRST, SPI_MODE0));\n\
              digitalWrite(5, LOW); SPI.transfer(0x9A); SPI.transfer(0x47); digitalWrite(5, HIGH); Serial.println(\"by SPI\"); }\n\
            void loop() { delay(10); }\n",
            &[(ShiftRegister, 0.), (ShiftRegister, 0.)],
            &[REGISTER, &[(2, "VCC", 0, "3V3"), (2, "GND", 0, "GND"), (2, "OE", 0, "GND"), (2, "SRCLR", 0, "3V3"), (2, "SRCLK", 0, "GPIO18"), (2, "RCLK", 0, "GPIO5"), (1, "QH'", 2, "SER")]].concat());
        assert_eq!(held(&r, &ids[1..], "by hand"), [0x36, 0xC5]);
        assert_eq!(held(&r, &ids[1..], "backwards"), [0x80, 0x36]);
        assert_eq!(held(&r, &ids[1..], "by SPI"), [0x47, 0x9A]);
    }

    /// The register gets its own last bit upside down, so it counts clocks up to sixteen.
    #[test]
    fn a_shift_register_hears_every_clock_while_the_scope_changes() {
        undisturbed(|| {
            use crate::circuit::Kind::{Gates, ShiftRegister};
            let (r, ids) = wired("#include <Arduino.h>\n\
                void setup() { Serial.begin(115200); pinMode(18, OUTPUT); pinMode(5, OUTPUT); delay(500);\n\
                  for (int i = 0; i < 1003; i++) { digitalWrite(18, HIGH); delayMicroseconds(1000); digitalWrite(18, LOW); delayMicroseconds(1000); }\n\
                  digitalWrite(5, HIGH); Serial.println(\"done\"); }\nvoid loop() { delay(10); }\n",
                &[(ShiftRegister, 0.), (Gates, 0.)],
                &[&REGISTER[..4], &REGISTER[5..], &[(2, "VCC", 0, "3V3"), (2, "GND", 0, "GND"), (1, "QH'", 2, "1A"), (1, "QH'", 2, "1B"), (2, "1Y", 1, "SER")]].concat());
            for i in 0..200 {
                r.sim.set_probes(vec![Point::Level(if i % 2 == 0 { 4 } else { 18 })]);
                std::thread::sleep(Duration::from_millis(12));
            }
            // 1003 is 11 more than 62 rounds: eight ones came in, and then three zeros.
            assert_eq!(held(&r, &ids[1..2], "done"), [0b1111_1000]);
        });
    }

    #[test]
    fn a_sketch_reads_a_chain_of_shift_registers() {
        use crate::circuit::Kind::ShiftRegister;
        let mut r = launch(Template::Blink, "esp32-devkit-v1", Some("#include <Arduino.h>\n#include <SPI.h>\n\
            volatile int edges = 0;\n\
            void load() { digitalWrite(4, LOW); digitalWrite(4, HIGH); }\n\
            unsigned bits() { unsigned v = 0; load(); for (int i = 0; i < 17; i++) { v = v << 1 | digitalRead(19); digitalWrite(18, HIGH); digitalWrite(18, LOW); } return v; }\n\
            void setup() { Serial.begin(115200); pinMode(4, OUTPUT); pinMode(18, OUTPUT); pinMode(19, INPUT); digitalWrite(4, HIGH); }\n\
            void loop() { delay(20); unsigned plain = bits(); load(); unsigned late = shiftIn(19, 18, MSBFIRST);\n\
              digitalWrite(18, HIGH); load(); unsigned right = shiftIn(19, 18, MSBFIRST);\n\
              attachInterrupt(19, [] { edges = edges + 1; }, CHANGE); edges = 0; bits(); int seen = edges; detachInterrupt(19);\n\
              static bool begun = false; if (!begun) SPI.begin(18, 19, 23), begun = true;\n\
              load(); SPI.beginTransaction(SPISettings(1000000, MSBFIRST, SPI_MODE0)); unsigned fast = SPI.transfer16(0); SPI.endTransaction();\n\
              pinMode(18, OUTPUT); pinMode(19, INPUT);\n\
              Serial.printf(\"%05x %02x %02x %d %04x\\n\", plain, late, right, seen, fast); }\n"));
        let b = by_id("esp32-devkit-v1").unwrap();
        let board = r.circuit.board_part().unwrap().id;
        let ids = [r.circuit.add(ShiftRegister, 40, 20), r.circuit.add(ShiftRegister, 40, 40)];
        let wire = |c: &mut Circuit, a: (u32, &str), z: (u32, &str)| {
            let end = |(part, name): (u32, &str)| crate::circuit::End { part, terminal: c.part(part).unwrap().terminal(name, b).unwrap() };
            let (a, z) = (end(a), end(z));
            assert!(c.connect(a, z, 0));
        };
        for id in ids {
            r.circuit.part_mut(id).unwrap().model = 2;
            for (a, z) in [("VCC", "3V3"), ("GND", "GND"), ("INH", "GND"), ("CLK", "GPIO18"), ("SH/LD", "GPIO4")] {
                wire(&mut r.circuit, (id, a), (board, z));
            }
        }
        wire(&mut r.circuit, (ids[0], "QH"), (board, "GPIO19"));
        wire(&mut r.circuit, (ids[1], "QH"), (ids[0], "SER"));
        wire(&mut r.circuit, (ids[1], "SER"), (board, "GND"));
        // H to A of the first one, then of the second.
        for (i, high) in format!("{:016b}", 0xC35A).chars().enumerate() {
            let leg = ["H", "G", "F", "E", "D", "C", "B", "A"][i % 8];
            wire(&mut r.circuit, (ids[i / 8], leg), (board, if high == '1' { "3V3" } else { "GND" }));
        }
        r.sim.set_circuit(r.circuit.clone());
        // 17 bits with the last from SER, then what `shiftIn` makes of it without and with the
        // clock high before. The level changes nine times on the way, and once more at the end.
        let changes = (0..16).filter(|i| (0xC35Au32 << 1 >> i & 1) != (0xC35Au32 << 1 >> (i + 1) & 1)).count();
        r.line("reads", |l| l == format!("{:05x} {:02x} c3 {changes} c35a", 0xC35A << 1, (0xC35A >> 7) & 0xff));
    }

    #[test]
    fn a_line_without_an_end_is_passed_on_in_pieces() {
        let said = Mutex::new(Vec::new());
        let text = "x".repeat(3 * LONGEST_LINE as usize) + "end\nnext\n";
        read(text.as_bytes(), &Mutex::default(), &Mutex::default(), |_| false, |_, _| (), &|e| if let Event::Line(l) = e { said.lock().unwrap().push(l.len()) });
        let n = LONGEST_LINE as usize;
        assert_eq!(*said.lock().unwrap(), [n, n, n, 3, 4]);
    }

    /// The promise ROADMAP.md relies on: physics can be replaced from outside.
    #[test]
    fn another_engine_can_take_over() {
        /// Puts half of the voltage driven on pin 25 on pin 34.
        struct Halver;
        impl Engine for Halver {
            fn set_circuit(&mut self, _: Circuit) {}
            fn set_pressed(&mut self, _: std::collections::HashSet<u32>) {}
            fn step(&mut self, pins: &BTreeMap<u8, Pin>, _: f64) -> (Frame, engine::Sensed) {
                let volts = match pins.get(&25) {
                    Some(Pin::Drive { duty, .. }) => duty * 3.3 / 2.,
                    _ => 0.,
                };
                (Frame::default(), engine::Sensed { gpio: [(34, volts)].into(), ..Default::default() })
            }
        }
        let source = "#include <Arduino.h>\nvoid setup() { Serial.begin(115200); pinMode(25, OUTPUT); digitalWrite(25, HIGH); }\n\
                      void loop() { Serial.printf(\"mv:%d\\n\", (int)analogReadMilliVolts(34)); delay(20); }\n";
        let r = launch_on(Template::Blink, "esp32-devkit-v1", Some(source), |_, _| Box::new(Halver));
        r.line("reads the stand-in", |l| (field(l, "mv") - 1650.).abs() < 30.);
    }

    #[test]
    fn a_compiled_sketch_counts_measures_and_times_generators() {
        let r = launch(Template::Blink, "esp32-devkit-v1", Some(crate::sketch::tests::LISTENS));
        r.sim.set_circuit(crate::sketch::tests::two_generators(crate::board::by_id("esp32-devkit-v1").unwrap()));
        // A busy computer may interrupt the measuring, but not each time.
        let near = |l: &str, name: &str, want: f64, off: f64| (field(l, name) - want).abs() <= off;
        r.line("counts and sees the whole wave", |l| near(l, "ups", 100., 3.) && near(l, "least", 500., 40.) && near(l, "most", 2500., 40.));
        r.line("times the pulses", |l| near(l, "high", 1500., 20.) && near(l, "low", 3500., 20.));
    }

    /// The whole loop: PID sketch, PWM, driver, motor, encoder, interrupt.
    #[test]
    fn motor_template_holds_speed_and_tunes() {
        let r = launch(Template::MotorPid, "esp32-devkit-v1", None);
        r.line("reaches 120 rpm", |l| (field(l, "rpm") - 120.).abs() < 6. && field(l, "target") == 120.);
        // Encoder edges must flow evenly, or the loop sees speeds that are not there.
        std::thread::sleep(Duration::from_secs(1));
        while r.rx.try_recv().is_ok() {}
        let steady: Vec<f64> = (0..60).map(|_| field(&r.line("prints", |l| field(l, "rpm").is_finite()), "rpm")).collect();
        let off = steady.iter().filter(|v| (*v - 120.).abs() > 20.).count();
        assert!(off < 6, "unsteady: {steady:?}");
        r.sim.send("target=-60");
        r.line("reverses", |l| (field(l, "rpm") + 60.).abs() < 8. && field(l, "target") == -60.);
        r.sim.reset();
        r.line("restarts with defaults", |l| field(l, "target") == 120.);
    }

    #[test]
    fn rover_template_sweeps_and_measures() {
        let r = launch(Template::Rover, "esp32-devkit-v1", None);
        r.line("measures 60 cm", |l| (field(l, "distance") - 60.).abs() < 1.);
        let servo = r.circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::Servo).unwrap().id;
        r.until("servo reaches 130 degrees", |e| match e {
            Event::Frame(f) if f.parts.get(&servo).is_some_and(|s| s.angle > 130.) => Some(()),
            _ => None,
        });
    }

    #[test]
    fn sensor_template_reads_the_knob() {
        let r = launch(Template::Sensor, "esp32-c3-supermini", None);
        r.line("mid scale", |l| (field(l, "raw") - 1650.).abs() < 40.);
        let mut c = r.circuit.clone();
        c.parts.iter_mut().find(|p| p.kind == crate::circuit::Kind::Potentiometer).unwrap().value = 90.;
        r.sim.set_circuit(c);
        r.line("turned up", |l| field(l, "raw") > 2900.);
    }

    impl Rig {
        /// The first picture that `ok` accepts.
        fn screen(&self, what: &str, ok: impl Fn(&crate::i2c::Screen) -> bool) -> crate::i2c::Screen {
            self.until(what, |e| match e {
                Event::Frame(f) => f.screens.values().find(|s| ok(s)).cloned(),
                _ => None,
            })
        }
        fn change(&mut self, edit: impl FnOnce(&mut Circuit)) {
            edit(&mut self.circuit);
            self.sim.set_circuit(self.circuit.clone());
        }
        /// Turns a dial of the motion sensor.
        fn tilt(&mut self, ix: usize, to: f64) {
            let sensor = |p: &&mut crate::circuit::Part| p.kind == crate::circuit::Kind::MotionSensor;
            self.change(|c| c.parts.iter_mut().find(sensor).unwrap().set_dial(ix, to));
        }
    }

    /// Rows of `#` for lit pixels.
    fn picture(s: &crate::i2c::Screen, x: usize, y: usize, w: usize, h: usize) -> Vec<String> {
        (y..y + h).map(|y| (x..x + w).map(|x| if s.lit(x, y) { '#' } else { '.' }).collect()).collect()
    }

    /// The whole way: tilted part, registers, sketch, display commands, pixels.
    #[test]
    fn level_template_measures_and_draws_the_tilt() {
        for board in ["esp32-devkit-v1", "esp32-c3-supermini"] {
            let mut r = launch(Template::Level, board, None);
            r.line("lies flat", |l| field(l, "pitch").abs() < 0.5 && field(l, "roll").abs() < 0.5);
            let s = r.screen("text and a centred bubble", |s| s.lit(95, 31) && s.lit(0, 0));
            let pitch = ["####..", "#...#.", "#...#.", "####..", "#.....", "#.....", "#....."];
            assert_eq!(picture(&s, 0, 0, 6, 7), pitch, "the P of Pitch");
            r.tilt(0, 30.);
            r.tilt(1, -20.);
            r.line("tilts", |l| (field(l, "pitch") - 30.).abs() < 1. && (field(l, "roll") + 20.).abs() < 1.);
            r.screen("the bubble leaves the middle", |s| !s.lit(95, 31) && s.lit(0, 0));
        }
    }

    const SCAN: &str = r#"
#include <Arduino.h>
#include <Wire.h>
void setup() {
  Serial.begin(115200);
  Wire.beginTransmission(0x3C);
  Serial.printf("early %d\n", Wire.endTransmission());
  Wire.begin();
  Wire.setClock(400000);
}
int reg(int address, int r) {
  Wire.beginTransmission(address);
  Wire.write(r);
  Wire.endTransmission(false);
  return Wire.requestFrom(address, 1) == 1 ? Wire.read() : -1;
}
void loop() {
  String found = "found";
  int results[6] = {};
  for (int a = 1; a < 127; a++) {
    Wire.beginTransmission(a);
    int e = Wire.endTransmission();
    results[e]++;
    if (!e) found += " " + String(a, HEX);
  }
  Serial.println(found + " silent " + String(results[2]) + " stuck " + String(results[5]));
  uint8_t big[200] = {};
  Wire.beginTransmission(0x3C);
  int kept = Wire.write(big, sizeof big);
  Wire.beginTransmission(0x3C);
  int who = reg(0x68, 0x75), nobody = reg(0x50, 0);
  int many = Wire.requestFrom(0x68, 14);
  Serial.printf("who %d nobody %d kept %d many %d left %d\n", who, nobody, kept, many, Wire.available());
  delay(20);
}
"#;

    #[test]
    fn a_bus_scan_finds_only_what_is_wired() {
        use crate::circuit::{End, Kind};
        let mut r = launch(Template::Level, "esp32-devkit-v1", Some(SCAN));
        assert_eq!(r.line("no begin yet", |l| l.starts_with("early")), "early 4");
        r.line("both parts", |l| l == "found 3c 68 silent 124 stuck 0");
        r.line("the rest of Wire", |l| l == "who 104 nobody -1 kept 128 many 14 left 14");

        let before = r.circuit.clone();
        let board = by_id("esp32-devkit-v1").unwrap();
        let leg = |c: &Circuit, kind: Kind, name: &str| {
            let p = c.parts.iter().find(|p| p.kind == kind).unwrap();
            End { part: p.id, terminal: p.terminal(name, board).unwrap() }
        };
        let unplug = |c: &mut Circuit, end: End| c.wires.retain(|w| w.a != end && w.b != end);
        r.change(|c| unplug(c, leg(c, Kind::Oled, "VCC")));
        r.line("display without power", |l| l.starts_with("found 68 silent 125"));
        r.change(|c| {
            *c = before.clone();
            let (sda, scl) = (leg(c, Kind::MotionSensor, "SDA"), leg(c, Kind::MotionSensor, "SCL"));
            for w in &mut c.wires {
                for e in [&mut w.a, &mut w.b] {
                    *e = if *e == sda { scl } else if *e == scl { sda } else { *e };
                }
            }
        });
        r.line("sensor with swapped lines", |l| l.starts_with("found 3c silent 125"));
        r.change(|c| {
            *c = before.clone();
            c.connect(leg(c, Kind::Oled, "SCL"), leg(c, Kind::Oled, "GND"), 0);
        });
        r.line("clock on ground", |l| l == "found silent 0 stuck 126");
        r.change(|c| *c = before.clone());
        r.line("repaired", |l| l.starts_with("found 3c 68"));
    }

    #[test]
    fn text_and_shapes_arrive_as_pixels() {
        let r = launch(Template::Level, "esp32-devkit-v1", Some(r#"
#include <SPI.h>
#include <Wire.h>
#include <Adafruit_GFX.h>
#include <Adafruit_SSD1306.h>
Adafruit_SSD1306 display(128, 64, &Wire, -1);
static const uint8_t PROGMEM arrow[] = {0b00100000, 0b01110000, 0b11111000};
void setup() {
  Serial.begin(115200);
  if (!display.begin(SSD1306_SWITCHCAPVCC, 0x3C)) for (;;);
  display.clearDisplay();
  display.setTextColor(WHITE);
  display.print(F("Hi"));
  display.setTextSize(2);
  display.setCursor(20, 0);
  display.print(-1.5, 1);
  int16_t x, y; uint16_t w, h;
  display.getTextBounds("ab", 10, 20, &x, &y, &w, &h);
  Serial.printf("bounds %d %d %d %d\n", x, y, w, h);
  display.drawBitmap(0, 10, arrow, 5, 3, SSD1306_WHITE);
  display.drawRect(0, 20, 5, 4, SSD1306_WHITE);
  display.fillCircle(12, 22, 2, SSD1306_WHITE);
  display.drawLine(0, 30, 4, 34, SSD1306_WHITE);
  display.fillTriangle(10, 30, 14, 30, 12, 32, SSD1306_WHITE);
  display.fillRect(20, 20, 6, 3, SSD1306_WHITE);
  display.drawPixel(21, 21, SSD1306_INVERSE);
  display.setRotation(2);
  display.drawPixel(0, 0, SSD1306_WHITE);
  display.display();
  delay(300);
  display.invertDisplay(true);
}
void loop() { delay(10); }
"#));
        assert_eq!(r.line("text bounds", |l| l.starts_with("bounds")), "bounds 10 20 24 16");
        let s = r.screen("the picture", |s| s.lit(127, 63));
        assert_eq!(picture(&s, 0, 0, 10, 7), [
            "#...#...#.", "#...#.....", "#...#..##.", "#####...#.", "#...#...#.", "#...#...#.", "#...#..###"]);
        assert!(picture(&s, 20, 6, 10, 2).iter().all(|l| l == "..######.."), "a minus sign twice as large");
        assert_eq!(picture(&s, 0, 10, 5, 3), ["..#..", ".###.", "#####"]);
        assert_eq!(picture(&s, 0, 20, 5, 4), ["#####", "#...#", "#...#", "#####"]);
        assert_eq!(picture(&s, 10, 20, 5, 5), [".###.", "#####", "#####", "#####", ".###."]);
        assert_eq!(picture(&s, 0, 30, 5, 5), ["#....", ".#...", "..#..", "...#.", "....#"]);
        assert_eq!(picture(&s, 10, 30, 5, 3), ["#####", ".###.", "..#.."]);
        assert_eq!(picture(&s, 20, 20, 6, 3), ["######", "#.####", "######"]);
        let inverted = r.screen("inverted", |s| s.lit(1, 0));
        assert!((s.share_lit() + inverted.share_lit() - 1.).abs() < 1e-5);
    }

    #[test]
    fn missing_library_functions_say_so_when_compiling() {
        let sketch = |call: &str| refusal(&format!(
            "#include <Adafruit_SSD1306.h>\nAdafruit_SSD1306 d(128, 64);\nvoid setup() {{ {call} }}\nvoid loop() {{}}\n"));
        assert!(sketch("d.startscrollright(0, 7);").contains("does not simulate the display's scrolling"));
        assert!(sketch("d.setFont(0);").contains("only the built-in font"));
        assert!(sketch("*portModeRegister(0) = 1;").contains("Use pinMode()"));
        assert!(sketch("Wire.begin(8);").contains("I2C master only"));
        assert!(refusal("#include <Adafruit_MPU6050.h>\nAdafruit_MPU6050 m;\nvoid setup() { m.setMotionInterrupt(true); }\nvoid loop() {}\n")
            .contains("setMotionInterrupt"));
    }

    /// Runs a web sketch on a port that is free, because another simulation may use 8080.
    pub(super) fn launch_web(source: Option<&str>) -> (Rig, u16) {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "sketch", Template::Web, by_id("esp32-devkit-v1").unwrap()).unwrap();
        if let Some(s) = source {
            std::fs::write(p.root.join("src/main.cpp"), s).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let r = start_changed(turn, dir, &p, engine::builtin, |files| {
            for name in ["Network.h"] {
                let text = std::fs::read_to_string(files.join(name)).unwrap();
                assert!(text.contains("8080"));
                std::fs::write(files.join(name), text.replace("8080", &port.to_string())).unwrap();
            }
        });
        (r, port)
    }

    fn ask(port: u16, request: &str) -> String {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut text = String::new();
        s.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn web_template_serves_a_page() {
        let (r, port) = launch_web(None);
        r.line("address", |l| l.contains(&format!("http://127.0.0.1:{port}")));
        std::thread::sleep(Duration::from_millis(200));
        assert!(ask(port, "GET / HTTP/1.1\r\n\r\n").contains("The LED is off"));
        assert!(ask(port, "POST /toggle HTTP/1.1\r\nContent-Length: 0\r\n\r\n").contains("303"));
        assert!(ask(port, "GET / HTTP/1.1\r\n\r\n").contains("The LED is on"));
        let led = r.circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::Led).unwrap().id;
        r.until("LED lights", |e| match e {
            Event::Frame(f) if f.parts.get(&led).is_some_and(|s| s.level > 0.3) => Some(()),
            _ => None,
        });
    }

    /// Browsers open spare connections, leave early, and take large pages in parts. Interrupts
    /// and other tasks come with signals, which end or restart waiting calls.
    #[test]
    fn a_web_page_is_served_beside_silent_connections_and_tasks() {
        let (r, port) = launch_web(Some(r#"
#include <Arduino.h>
#include <WebServer.h>
WebServer server(80);
void setup() {
  server.on("/", [] { String page; for (int i = 0; i < 300000; i++) page += "0123456789"; server.send(200, "text/plain", page + "end"); });
  server.begin();
  xTaskCreate([](void *) { for (;;) delay(10); }, "t", 4096, nullptr, 1, nullptr);
  Serial.println("ready");
}
void loop() { server.handleClient(); static unsigned long last = millis(); if (millis() - last > 100) { last = millis(); Serial.println("loop"); } }
"#));
        r.line("listens", |l| l == "ready");
        let silent = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        for _ in 0..3 {
            // Gone before the answer.
            std::net::TcpStream::connect(("127.0.0.1", port)).unwrap().write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        }
        let page = ask(port, "GET / HTTP/1.1\r\n\r\n");
        assert!(page.len() > 3_000_000 && page.ends_with("end"), "{} bytes", page.len());
        while r.rx.try_recv().is_ok() {}
        r.line("goes on", |l| l == "loop");
        drop(silent);
    }

    #[test]
    fn tasks_strings_and_crashes() {
        let r = launch(Template::Blink, "esp32-devkit-v1", Some(r#"
#include <Arduino.h>
volatile int beats = 0;
void worker(void *) { for (;;) { beats = beats + 1; vTaskDelay(pdMS_TO_TICKS(10)); } }
void setup() {
  Serial.begin(115200);
  xTaskCreatePinnedToCore(worker, "w", 4096, nullptr, 1, nullptr, 0);
  delay(200);
  String s = "a" + String(12) + "," + String(3.14159, 3);
  s.replace("a", "b");
  Serial.println(beats > 5 && s == "b12,3.142" ? "good" : "bad " + s);
  delay(20);
  volatile int *p = nullptr;
  *p = 1;
}
void loop() {}
"#));
        assert_eq!(r.line("prints", |l| l.starts_with("good") || l.starts_with("bad")), "good");
        let why = r.until("reports the crash", |e| if let Event::Ended(w) = e { Some(w.clone()) } else { None });
        assert!(why.contains("bad pointer"), "{why}");
    }

    #[test]
    fn ino_files_get_prototypes() {
        let s = sketch(Path::new("a.ino"), "void setup() { go(1); }\nvoid go(int x) {\n}\n");
        assert!(s.contains("void go(int x);") && s.contains("#line 1 \"a.ino\""));
    }
}
