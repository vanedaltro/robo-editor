//! Compiles a sketch for this computer and runs it against the circuit solver.

use crate::board::Board;
use crate::circuit::Circuit;
use crate::diagnostics::strip_ansi;
use crate::project::{Kind, Project, is_source};
use crate::engine::{self, Engine, Frame, Pin};
use crate::toolchain::{Missing, Step, find};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FILES: &[(&str, &str)] = &[
    ("Arduino.h", include_str!("../sim/Arduino.h")),
    ("ESP32Servo.h", include_str!("../sim/ESP32Servo.h")),
    ("WiFi.h", include_str!("../sim/WiFi.h")),
    ("WebServer.h", include_str!("../sim/WebServer.h")),
    ("Wire.h", include_str!("../sim/Wire.h")),
    ("runtime.cpp", include_str!("../sim/runtime.cpp")),
];

/// The compile command, and the program it produces.
pub struct Plan {
    pub steps: Vec<Step>,
    pub program: PathBuf,
}

pub enum Unavailable {
    Missing(Missing),
    Other(String),
}

/// Prepares the simulator's own files and the compile command.
pub fn plan(project: &Project) -> Result<Plan, Unavailable> {
    match project.kind {
        Kind::Rust => return Err(Unavailable::Other(
            "Simulation runs Arduino C++ sketches. Rust projects talk to the chip's registers, so they need a real board.".into())),
        Kind::EspIdf => return Err(Unavailable::Other(
            "Simulation runs Arduino C++ sketches. ESP-IDF projects need a real board.".into())),
        _ => {}
    }
    let compiler = find(&["c++", "g++", "clang++"], &[]).ok_or(Unavailable::Missing(Missing {
        tool: "A C++ compiler for this computer",
        install: if cfg!(target_os = "macos") {
            "Install it with: xcode-select --install"
        } else if cfg!(windows) {
            "Install MSYS2 from msys2.org, then its mingw-w64 g++ package, and add it to the PATH."
        } else {
            "Install it with your package manager, for example: sudo apt install g++"
        },
    }))?;
    prepare(project, &compiler).map_err(|e| Unavailable::Other(format!("Cannot prepare the simulation: {e:#}")))
}

fn prepare(project: &Project, compiler: &Path) -> Result<Plan> {
    let dir = project.root.join(".solder/sim");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(project.root.join(".solder/.gitignore"), "*\n")?;
    for (name, text) in FILES {
        write_if_changed(&dir.join(name), text)?;
    }
    let program = dir.join(if cfg!(windows) { "sketch.exe" } else { "sketch" });
    let mut args: Vec<String> = ["-std=gnu++17", "-O1", "-g", "-Wall", "-Wno-unused", "-pthread", "-fdiagnostics-color=never",
        "-DESP32", "-DARDUINO=10819", "-DARDUINO_ARCH_ESP32"].map(Into::into).to_vec();
    args.push("-I.solder/sim".into());
    for d in ["include", "src"] {
        if project.root.join(d).is_dir() {
            args.push(format!("-I{d}"));
        }
    }
    let mut sources = 0;
    for (path, text) in project.sources() {
        let relative = path.strip_prefix(&project.root).unwrap_or(&path).to_path_buf();
        let top = relative.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        if !is_source(&path) || matches!(top.as_str(), "test" | "tests" | "examples") {
            continue;
        }
        match path.extension().and_then(|e| e.to_str()) {
            Some("cpp" | "cc" | "c") => args.push(relative.to_string_lossy().into_owned()),
            Some("ino") => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let copy = dir.join(format!("{name}.cpp"));
                write_if_changed(&copy, &sketch(&relative, &text))?;
                args.push(format!(".solder/sim/{name}.cpp"));
            }
            _ => continue,
        }
        sources += 1;
    }
    if sources == 0 {
        bail!("the project has no C++ files");
    }
    args.extend([".solder/sim/runtime.cpp".into(), "-o".into(), program.to_string_lossy().into_owned()]);
    if cfg!(windows) {
        args.push("-static".into());
    }
    Ok(Plan { steps: vec![Step { program: compiler.to_path_buf(), args }], program })
}

fn write_if_changed(path: &Path, text: &str) -> Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::write(path, text).with_context(|| path.display().to_string())
}

/// What the Arduino builder does to an `.ino`: include Arduino.h and declare
/// functions ahead of use. `#line` keeps errors pointing at the original.
fn sketch(path: &Path, text: &str) -> String {
    use std::sync::LazyLock;
    static FUNCTION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?m)^((?:void|bool|int|long|float|double|byte|char|String|unsigned(?: \w+)?|u?int\d+_t)\s+\*?\w+\s*\([^)=;{]*\))\s*\{").unwrap()
    });
    let masked = crate::source::mask(text);
    let declarations: String = FUNCTION.captures_iter(&masked).map(|c| format!("{};", c[1].replace('\n', " "))).collect();
    // Types used in the signatures may be defined in the sketch, so declare only simple ones.
    format!("#include <Arduino.h>\n{declarations}\n#line 1 \"{}\"\n{text}", path.to_string_lossy().replace('\\', "/"))
}

#[derive(Clone, Debug)]
pub enum Event {
    Line(String),
    /// Colour of the addressable LED on a pin.
    Pixel(u8, [u8; 3]),
    Frame(Frame),
    /// The sketch ended by itself, with the reason.
    Ended(String),
}

/// Changes made on the canvas while the simulation runs.
#[derive(Default)]
struct Shared {
    circuit: Option<Circuit>,
    pressed: Option<std::collections::HashSet<u32>>,
    input: Vec<String>,
    restart: bool,
}

/// A running simulation. Dropping it stops the sketch.
pub struct Simulation {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const TICK: Duration = Duration::from_millis(10);

impl Simulation {
    pub fn start(program: PathBuf, circuit: Circuit, board: &'static Board, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::start_with(program, engine::builtin(circuit, board), on_event)
    }

    pub fn start_with(program: PathBuf, mut world: Box<dyn Engine>, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let stop: Arc<AtomicBool> = Arc::default();
        let thread = std::thread::spawn({
            let (shared, stop) = (shared.clone(), stop.clone());
            let on_event = Arc::new(on_event);
            move || {
                while !stop.load(Ordering::SeqCst) {
                    match run(&program, &mut *world, &shared, &stop, &on_event) {
                        Ok(Exit::Restart) => on_event(Event::Line("Simulated board restarted.".into())),
                        Ok(Exit::Stopped) => return,
                        Ok(Exit::Ended(why)) => return on_event(Event::Ended(why)),
                        Err(e) => return on_event(Event::Ended(format!("Cannot run the sketch: {e}"))),
                    }
                }
            }
        });
        Self { shared, stop, thread: Some(thread) }
    }

    pub fn set_circuit(&self, c: Circuit) {
        self.shared.lock().unwrap().circuit = Some(c);
    }
    pub fn set_pressed(&self, p: std::collections::HashSet<u32>) {
        self.shared.lock().unwrap().pressed = Some(p);
    }
    pub fn send(&self, line: &str) {
        self.shared.lock().unwrap().input.push(line.replace(['\x01', '\n'], " "));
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

fn run(program: &Path, world: &mut dyn Engine, shared: &Mutex<Shared>, stop: &AtomicBool, on_event: &Arc<impl Fn(Event) + Send + Sync + 'static>) -> std::io::Result<Exit> {
    let mut child = Guard(
        Command::new(program).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let mut input = child.0.stdin.take().expect("piped");
    let output = child.0.stdout.take().expect("piped");
    let pins: Arc<Mutex<BTreeMap<u8, Pin>>> = Arc::default();
    let reader = std::thread::spawn({
        let (pins, on_event) = (pins.clone(), on_event.clone());
        move || read(output, &pins, &*on_event)
    });
    let mut last: BTreeMap<u8, i64> = BTreeMap::new();
    let mut echoes: BTreeMap<u8, u32> = BTreeMap::new();
    let (mut next, mut ticks) = (Instant::now(), 0u32);
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(Exit::Stopped);
        }
        if let Some(status) = child.0.try_wait()? {
            let _ = reader.join();
            return Ok(if status.code() == Some(42) { Exit::Restart } else { Exit::Ended(crash(status)) });
        }
        let mut out = String::new();
        {
            let mut s = shared.lock().unwrap();
            if std::mem::take(&mut s.restart) {
                return Ok(Exit::Restart);
            }
            if let Some(c) = s.circuit.take() {
                world.set_circuit(c);
            }
            if let Some(p) = s.pressed.take() {
                world.set_pressed(p);
            }
            for l in s.input.drain(..) {
                out += &format!("{l}\n");
            }
        }
        let held = pins.lock().unwrap().clone();
        let (frame, sensed) = world.step(&held, TICK.as_secs_f64());
        for (g, v) in sensed.gpio {
            let mv = (v * 1000.).round().clamp(-9999., 99999.) as i64;
            if last.get(&g).is_none_or(|old| (old - mv).abs() >= 2) {
                last.insert(g, mv);
                out += &format!("\x01A {g} {mv}\n");
            }
        }
        for (a, b, n) in sensed.encoders {
            out += &format!("\x01E {a} {b} {n}\n");
        }
        for (g, us) in sensed.echoes {
            if echoes.insert(g, us) != Some(us) {
                out += &format!("\x01P {g} {us}\n");
            }
        }
        if !out.is_empty() && input.write_all(out.as_bytes()).and_then(|_| input.flush()).is_err() {
            // The sketch is ending; the next round reports why.
            std::thread::sleep(TICK);
        }
        if ticks.is_multiple_of(3) {
            on_event(Event::Frame(frame));
        }
        ticks = ticks.wrapping_add(1);
        next += TICK;
        let now = Instant::now();
        match next.checked_duration_since(now) {
            Some(rest) => std::thread::sleep(rest),
            None => next = now, // Fell behind, so slow down instead of rushing.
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
    format!("The sketch ended ({status}).")
}

fn read(output: impl std::io::Read, pins: &Mutex<BTreeMap<u8, Pin>>, on_event: &impl Fn(Event)) {
    let mut reader = BufReader::new(output);
    let mut raw = Vec::new();
    while matches!(reader.read_until(b'\n', &mut raw), Ok(n) if n > 0) {
        let line = String::from_utf8_lossy(&raw).trim_end_matches(['\n', '\r']).to_string();
        raw.clear();
        let Some(control) = line.strip_prefix('\x01') else {
            if !line.is_empty() {
                on_event(Event::Line(strip_ansi(&line)));
            }
            continue;
        };
        let w: Vec<&str> = control.split(' ').collect();
        let number = |i: usize| w.get(i).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.);
        let gpio = number(1) as u8;
        let mut pins = pins.lock().unwrap();
        match w[0] {
            "M" => {
                let pin = match number(2) as u8 {
                    0x05 => Pin::PullUp,
                    0x09 => Pin::PullDown,
                    0x03 | 0x13 => Pin::Drive { duty: 0., hz: 1000. },
                    _ => Pin::Input,
                };
                pins.insert(gpio, pin);
            }
            "W" => drop(pins.insert(gpio, Pin::Drive { duty: number(2).clamp(0., 1.), hz: number(3) })),
            "V" => drop(pins.insert(gpio, Pin::Volts(number(2)))),
            "N" => on_event(Event::Pixel(gpio, [number(2) as u8, number(3) as u8, number(4) as u8])),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::{Template, create};
    use std::sync::mpsc::{Receiver, channel};

    /// Sketches run in real time, so tests must not compete for the processor.
    static TURN: Mutex<()> = Mutex::new(());

    struct Rig {
        _dir: tempfile::TempDir,
        sim: Simulation,
        rx: Receiver<Event>,
        circuit: Circuit,
        _turn: std::sync::MutexGuard<'static, ()>,
    }

    fn launch(template: Template, board: &str, source: Option<&str>) -> Rig {
        launch_on(template, board, source, engine::builtin)
    }

    fn launch_on(template: Template, board: &str, source: Option<&str>, make: fn(Circuit, &'static Board) -> Box<dyn Engine>) -> Rig {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let board = by_id(board).unwrap();
        let p = create(dir.path(), "sketch", template, board).unwrap();
        if let Some(s) = source {
            std::fs::write(p.root.join("src/main.cpp"), s).unwrap();
        }
        let plan = plan(&p).unwrap_or_else(|_| panic!("no compiler"));
        let step = &plan.steps[0];
        let out = Command::new(&step.program).args(&step.args).current_dir(&p.root).output().unwrap();
        let log = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{log}");
        assert!(!log.contains("warning"), "{log}");
        let circuit = Circuit::load(&p.root, board).unwrap();
        let (tx, rx) = channel();
        let sim = Simulation::start_with(plan.program, make(circuit.clone(), board), move |e| drop(tx.send(e)));
        Rig { _dir: dir, sim, rx, circuit, _turn: turn }
    }

    impl Rig {
        /// Waits up to ten seconds for `pick` to accept an event.
        fn until<T>(&self, what: &str, pick: impl Fn(&Event) -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(10);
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
        fn line(&self, what: &str, ok: impl Fn(&str) -> bool) -> String {
            self.until(what, |e| match e { Event::Line(l) if ok(l) => Some(l.clone()), _ => None })
        }
    }

    fn field(l: &str, name: &str) -> f64 {
        crate::telemetry::parse(l).into_iter().find(|f| f.0 == name).map_or(f64::NAN, |f| f.1)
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

    #[test]
    #[cfg(unix)]
    fn web_template_serves_a_page() {
        use std::io::Read;
        let r = launch(Template::Web, "esp32-devkit-v1", None);
        r.line("address", |l| l.contains("http://127.0.0.1:8080"));
        std::thread::sleep(Duration::from_millis(200));
        let ask = |request: &str| {
            let mut s = std::net::TcpStream::connect("127.0.0.1:8080").unwrap();
            s.write_all(request.as_bytes()).unwrap();
            let mut text = String::new();
            s.read_to_string(&mut text).unwrap();
            text
        };
        assert!(ask("GET / HTTP/1.1\r\n\r\n").contains("The LED is off"));
        assert!(ask("POST /toggle HTTP/1.1\r\nContent-Length: 0\r\n\r\n").contains("303"));
        assert!(ask("GET / HTTP/1.1\r\n\r\n").contains("The LED is on"));
        let led = r.circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::Led).unwrap().id;
        r.until("LED lights", |e| match e {
            Event::Frame(f) if f.parts.get(&led).is_some_and(|s| s.level > 0.3) => Some(()),
            _ => None,
        });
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
