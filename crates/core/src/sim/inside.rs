//! Runs a sketch inside this program, step by step, where there are no other
//! programs or threads: in a browser. The sketch is interpreted and the clock is
//! the simulated one, so a slow computer slows it down and changes nothing else.

use super::record::State;
use super::*;
use crate::clock::Instant;
use crate::diagnostics::Diagnostic;
use crate::i2c::Bus;
use crate::pins::Severity;
use crate::sketch::Vm;
use crate::tune::Param;

/// The code of a project that `compile` has found good, by file name.
#[derive(Clone, Debug, PartialEq)]
pub struct Program(Vec<(String, String)>);

impl Program {
    /// The same with other values for what the code marks with `@tune`.
    pub fn with(&self, params: &[Param], values: &[f64]) -> Self {
        let mut new = self.clone();
        for (p, v) in params.iter().zip(values) {
            // The files go by their names inside the project, and the values by whole paths.
            for (_, text) in new.0.iter_mut().filter(|f| p.path.ends_with(&f.0)) {
                if let Some((range, to)) = crate::tune::write_back(text, &p.name, p.line, *v) {
                    text.replace_range(range, &to);
                    break;
                }
            }
        }
        new
    }
}

/// Checks the code of a project, and returns the mistakes in it.
pub fn compile(project: &Project) -> Result<Program, Vec<Diagnostic>> {
    let fault = |path: PathBuf, line, column, message| Diagnostic { path, line, column, severity: Severity::Error, message };
    if matches!(project.kind, Kind::Rust | Kind::EspIdf | Kind::Hardware) {
        let text = "Here only Arduino C++ sketches can be simulated. The desktop app also runs Rust programs that use esp-hal.";
        return Err(vec![fault(project.main_file().unwrap_or(project.root.clone()), 0, 0, text.into())]);
    }
    let watched = crate::machine::files::watched(project);
    let code: Vec<_> = code(project).into_iter().map(|(p, text)| {
        // Drawn state machines also say what they do. The lines are the same.
        let text = watched.iter().find(|w| w.0 == project.root.join(&p)).map_or(text, |w| w.1.clone());
        (p.to_string_lossy().into_owned(), text)
    }).collect();
    match Vm::new(&code, project.board) {
        Ok(_) => Ok(Program(code)),
        Err(found) => Err(found.into_iter().map(|p| fault(project.root.join(&p.file), p.line, p.column, p.message)).collect()),
    }
}

/// How long one call may keep the page from drawing.
const PATIENCE: Duration = Duration::from_millis(9);

pub(super) struct Runner {
    program: Program,
    board: &'static Board,
    vm: Option<Vm>,
    world: Box<dyn Engine>,
    bus: Bus,
    recorder: Recorder,
    pins: Pins,
    /// What the sketch reads from each pin.
    levels: BTreeMap<u8, bool>,
    /// Inputs that changed since the last step.
    turned: Vec<u8>,
    sensed: engine::Sensed,
    /// Real time that has passed and is not simulated yet.
    owed: Duration,
    ticks: u32,
    /// The length of a step.
    tick: Duration,
    /// Tens of milliseconds from one frame to the next.
    pub each: u32,
    /// When this run of the sketch began, in steps.
    begun: u32,
    fresh: bool,
    on_event: Box<dyn Fn(Duration, Event) + Send>,
}

impl Runner {
    pub fn new(program: Program, setting: Setting, board: &'static Board, shown: Arc<Shown>, on_event: impl Fn(Duration, Event) + Send + 'static) -> Self {
        let bus = Bus::new(&setting.circuit, board);
        let world = beside::engine(setting, board);
        Self {
            program,
            board,
            vm: None,
            tick: world.pace(),
            world,
            bus,
            recorder: Recorder::new(shown),
            pins: Pins::default(),
            levels: BTreeMap::new(),
            turned: Vec::new(),
            sensed: engine::Sensed::default(),
            owed: Duration::ZERO,
            ticks: 0,
            each: 3,
            begun: 0,
            fresh: true,
            on_event: Box::new(on_event),
        }
    }

    fn say(&self, e: Event) {
        (self.on_event)(self.tick * self.ticks, e);
    }

    /// Catches up with `real` more time, as far as the computer manages. The rest is dropped.
    pub fn advance(&mut self, real: Duration, shared: &Mutex<Shared>) {
        self.owed += real;
        let start = Instant::now();
        while self.owed >= TICK {
            self.owed -= TICK;
            self.tick(&mut shared.lock().unwrap());
            if start.elapsed() > PATIENCE {
                self.owed = self.owed.min(TICK);
            }
        }
    }

    fn begin(&mut self) {
        self.bus.restart();
        // The parts have power before the sketch starts, or its first words on the bus go unheard.
        let (mut frame, sensed) = self.world.step(&BTreeMap::new(), TICK.as_secs_f64());
        self.bus.follow(&mut frame, TICK.as_secs_f64());
        (self.sensed, self.pins, self.begun, self.fresh) = (sensed, Pins::default(), self.ticks, true);
        self.recorder.choose(&mut *self.world);
        self.recorder.restart();
        match Vm::new(&self.program.0, self.board) {
            Ok(vm) => {
                self.vm = Some(vm);
                self.say(Event::Started);
            }
            Err(found) => self.say(Event::Ended(found.into_iter().next().map_or("The sketch cannot run.".into(), |p| p.message))),
        }
    }

    /// How many steps make up a [`TICK`].
    fn steps(&self) -> u32 {
        (TICK.as_micros() / self.tick.as_micros()) as u32
    }

    /// Simulates a [`TICK`].
    pub fn tick(&mut self, shared: &mut Shared) {
        (0..self.steps()).for_each(|_| self.step(shared));
    }

    fn step(&mut self, shared: &mut Shared) {
        let restart = std::mem::take(&mut shared.restart);
        if restart {
            self.say(Event::Line("Simulated board restarted.".into()));
        }
        if restart || self.ticks == 0 {
            self.begin();
        }
        self.ticks += 1;
        if let Some(c) = shared.rewired(&mut *self.world, self.tick) {
            self.bus.set_circuit(&c);
            self.world.set_circuit(c);
        }
        if let Some(p) = shared.pressed.take() {
            self.world.set_pressed(p);
        }
        shared.arrange(&mut *self.world);
        let Some(vm) = &mut self.vm else { return };
        shared.input.drain(..).for_each(|l| vm.send(&l));
        self.fresh |= self.recorder.choose(&mut *self.world);

        let dt = self.tick.as_secs_f64();
        let mut step = vm.advance(dt, &self.sensed, &mut self.bus);
        self.record(&step);
        self.pins.held = step.held(dt);
        self.pins.moved.extend(step.changes.iter().map(|c| c.1));
        // `held` averages a pin that the sketch switches quickly. The drawing shows its level now.
        let mut now = std::mem::take(&mut step.pins);
        now.extend(step.changes.iter().map(|c| (c.1, c.2)));
        let level = |(g, p): (u8, Pin)| match p { Pin::Drive { duty, .. } if duty == 0. || duty == 1. => Some((g, duty == 1.)), _ => None };
        self.pins.levels = now.into_iter().filter_map(level).collect();
        step.lines.into_iter().for_each(|l| self.say(Event::Line(l)));

        for (name, state) in std::mem::take(&mut step.machines) {
            self.say(Event::Machine(name, state));
        }
        for (gpio, data) in std::mem::take(&mut step.pixels) {
            if let [g, r, b, ..] = data[..] {
                self.say(Event::Pixel(gpio, [r, g, b]));
            }
            crate::strip::keep(&mut self.pins.lights, gpio, data);
        }
        if let Some(why) = self.pins.shine(&mut *self.world, self.board) {
            self.say(Event::Line(why));
        }
        self.world.set_sleep(step.sleep);
        // A long sleep would be dull to watch. Tests see all of it, or they would miss their moments.
        if self.each > 1
            && let Some(vm) = &mut self.vm
            && let Some(left) = vm.sleeps()
        {
            let ticks = (left * SKIP / dt) as u32;
            if ticks > 1 && self.world.rest((self.tick * ticks).as_secs_f64()) {
                vm.doze((self.tick * ticks).as_secs_f64());
                self.ticks += ticks;
            }
        }
        self.recorder.hear(&mut *self.world);
        let (mut frame, sensed) = self.world.step(&self.pins.held, dt);
        self.bus.follow(&mut frame, dt);
        self.world.hold_low(self.bus.low());
        self.world.set_registers(self.bus.registers());
        self.recorder.feed(&mut *self.world);
        self.turned.clear();
        for w in &sensed.waves {
            self.levels.insert(w.gpio, w.last());
            if w.edges.len() > 1 {
                self.pins.moved.insert(w.gpio);
            }
        }
        for (g, v) in sensed.gpio.iter().filter(|(g, _)| !sensed.waves.iter().any(|w| w.gpio == **g)) {
            let level = reads_high(*v, self.board.reads(), self.levels.get(g).copied());
            let turned = self.levels.insert(*g, level).is_some_and(|old| old != level);
            // The level of an output is the sketch's doing, and that of an encoder is worked out in `record`.
            let ours = matches!(self.pins.held.get(g), Some(Pin::Drive { .. })) || sensed.encoders.iter().any(|e| [e.0, e.1].contains(g));
            if turned && !ours {
                self.turned.push(*g);
            }
        }
        self.pins.moved.extend(&self.turned);
        self.pins.moved.extend(sensed.encoders.iter().filter(|e| e.2 != 0).flat_map(|e| [e.0, e.1]));
        self.sensed = sensed;
        if self.ticks.is_multiple_of(self.each * self.steps()) {
            frame.pins = frame.gpio.keys().map(|g| (*g, self.pins.activity(*g, self.levels.get(g) == Some(&true)))).collect();
            frame.values = Arc::new(self.vm.as_ref().map(Vm::numbers).unwrap_or_default());
            self.pins.moved.clear();
            self.say(Event::Frame(frame));
        }
        if let Some(why) = step.ended {
            self.vm = None;
            self.say(Event::Ended(why));
        }
    }

    /// Tells the scope what the pins did in this step.
    fn record(&mut self, step: &crate::sketch::Step) {
        let length = self.tick.as_nanos() as i64;
        let start = (self.ticks - 1 - self.begun) as i64 * length;
        let state = |g: &u8, p: Pin| State::of(p, self.levels.get(g) == Some(&true));
        let held = |g: &u8| step.pins.get(g).copied().unwrap_or(Pin::Input);
        let fresh = std::mem::take(&mut self.fresh);
        let mut changes: Vec<_> = if fresh {
            let all: BTreeSet<&u8> = self.levels.keys().chain(step.pins.keys()).collect();
            all.into_iter().map(|g| (start, *g, state(g, held(g)))).collect()
        } else {
            self.turned.iter().map(|g| (start, *g, state(g, held(g)))).collect()
        };
        // The engine only counts the turns of an encoder. B changes a quarter turn before A or after it.
        for (a, b, n) in &self.sensed.encoders {
            let one = length / n.unsigned_abs().max(1) as i64;
            for k in 0..n.unsigned_abs() as i64 {
                let edge = |quarter: i64, g: &u8, high| (start + k * one + quarter * one / 4, *g, State::Input(Pin::Input, high));
                changes.extend(if *n > 0 { [edge(0, b, true), edge(1, a, true), edge(2, b, false), edge(3, a, false)] }
                    else { [edge(0, a, true), edge(1, b, true), edge(2, a, false), edge(3, b, false)] });
            }
        }
        for w in &self.sensed.waves {
            changes.extend(w.edges.iter().map(|(at, high)| (start + (at * length as f64) as i64, w.gpio, State::of(held(&w.gpio), *high))));
        }
        changes.extend(step.changes.iter().map(|(at, g, p)| (start + (at * 1e9) as i64, *g, state(g, *p))));
        changes.sort_by_key(|c| c.0);
        self.recorder.take(start + length, fresh, changes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::{Template, create};

    type Seen = Arc<Mutex<Vec<(Duration, Event)>>>;

    fn launch(template: Template) -> (Simulation, Seen, Circuit) {
        let (dir, board) = (tempfile::tempdir().unwrap(), by_id("esp32-devkit-v1").unwrap());
        let p = create(dir.path(), "sketch", template, board).unwrap();
        let program = compile(&p).unwrap_or_else(|f| panic!("{f:?}"));
        let circuit = Circuit::load(&p.root, board).unwrap();
        let seen = Seen::default();
        let sim = Simulation::inside(program, circuit.clone(), board, { let seen = seen.clone(); move |t, e| seen.lock().unwrap().push((t, e)) });
        (sim, seen, circuit)
    }

    /// However slow this computer is, `seconds` pass for the sketch.
    fn run(sim: &Simulation, seconds: f64) {
        (0..(seconds * 100.) as u32).for_each(|_| sim.advance(TICK));
    }

    fn last(seen: &Seen, name: &str) -> f64 {
        let seen = seen.lock().unwrap();
        seen.iter().rev().find_map(|(_, e)| if let Event::Line(l) = e { Some(tests::field(l, name)).filter(|v| v.is_finite()) } else { None }).unwrap()
    }
    use super::super::tests;

    #[test]
    fn the_motor_holds_its_speed_without_threads_or_programs() {
        let (sim, seen, _) = launch(Template::MotorPid);
        run(&sim, 6.);
        assert!((last(&seen, "rpm") - 120.).abs() < 10., "{}", last(&seen, "rpm"));
        sim.send("target=-60");
        run(&sim, 6.);
        assert!((last(&seen, "rpm") + 60.).abs() < 10., "{}", last(&seen, "rpm"));
        sim.reset();
        run(&sim, 0.5);
        assert_eq!(last(&seen, "target"), 120.);
        let seen = seen.lock().unwrap();
        assert!(seen.is_sorted_by_key(|e| e.0) && seen.last().unwrap().0 > Duration::from_secs(12), "the time goes on after a restart");
        assert!(seen.iter().any(|e| matches!(&e.1, Event::Frame(f) if f.pins.values().any(|p| p.pwm.is_some()))));
    }

    #[test]
    fn the_scope_sees_pwm_and_encoder() {
        let (sim, _, circuit) = launch(Template::MotorPid);
        run(&sim, 1.);
        let s = by_id("esp32-devkit-v1").unwrap().suggested;
        let end = circuit.parts.iter().find(|p| p.kind == crate::circuit::Kind::EncoderMotor).map(|p| crate::circuit::End { part: p.id, terminal: 0 });
        sim.set_probes(vec![Point::Level(s.pwm), Point::Level(s.enc_a), Point::Level(s.enc_b), Point::Volts(end.unwrap())]);
        run(&sim, 1.);
        let r = sim.recording();
        let c = r.lock().unwrap();
        let all = c.channels();
        let pwm = all.digital[0].timing(1_100_000_000, 1_900_000_000);
        assert!(pwm.frequency.is_some_and(|f| (f - 1000.).abs() < 30.), "{pwm:?}");
        let (a, b) = (&all.digital[1], &all.digital[2]);
        let rises: Vec<_> = a.edges(1_500_000_000, 1_900_000_000).filter(|e| e.rising).collect();
        assert!(rises.len() > 50 && rises.iter().all(|e| b.level(e.at) == Some(true)), "forwards, B is high when A rises: {}", rises.len());
        assert!(all.analog[0].len() > 100);
    }

    #[test]
    fn every_arduino_template_runs_or_says_why_not() {
        for t in [Template::Blink, Template::MotorPid, Template::Rover, Template::Sensor, Template::Level] {
            let (sim, seen, _) = launch(t);
            run(&sim, 3.);
            if t == Template::Sensor {
                // This one drives no pin. Its knob starts in the middle.
                assert!((last(&seen, "raw") - 1650.).abs() < 150., "{}", last(&seen, "raw"));
                continue;
            }
            let seen = seen.lock().unwrap();
            assert!(!seen.iter().any(|e| matches!(e.1, Event::Ended(_))), "{t:?} ended");
            assert!(seen.iter().any(|e| matches!(&e.1, Event::Frame(f) if f.pins.values().any(|p| p.driven || p.high))), "{t:?} did nothing");
        }
    }

    #[test]
    fn the_neopixel_library_lights_a_strip() {
        let (dir, board) = (tempfile::tempdir().unwrap(), by_id("esp32-devkit-v1").unwrap());
        let p = create(dir.path(), "sketch", Template::Blink, board).unwrap();
        std::fs::write(p.main_file().unwrap(), "#include <Adafruit_NeoPixel.h>\nAdafruit_NeoPixel strip(12, 5, NEO_GRB + NEO_KHZ800);\n\
            void setup() { strip.begin(); strip.setBrightness(100); strip.rainbow(0); strip.show(); }\n\
            void loop() { delay(1000); strip.clear(); strip.fill(strip.Color(255, 0, 0), 2, 3); strip.show(); }\n").unwrap();
        let mut c = Circuit::load(&p.root, board).unwrap();
        let (esp, s) = (c.board_part().unwrap().id, c.add(crate::circuit::Kind::LedStrip, 30, 30));
        c.part_mut(s).unwrap().value = 12.;
        for (a, b) in [("DIN", "GPIO5"), ("5V", "5V"), ("GND", "GND")] {
            let end = |part, name| crate::circuit::End { part, terminal: c.part(part).unwrap().terminal(name, board).unwrap() };
            let (a, b) = (end(s, a), end(esp, b));
            c.connect(a, b, 0);
        }
        let seen = Seen::default();
        let sim = Simulation::inside(compile(&p).unwrap_or_else(|f| panic!("{f:?}")), c, board, { let seen = seen.clone(); move |t, e| seen.lock().unwrap().push((t, e)) });
        let colours = || seen.lock().unwrap().iter().rev().find_map(|(_, e)| if let Event::Frame(f) = e { Some(crate::strip::words(&f.strips[&s])) } else { None }).unwrap();
        run(&sim, 0.5);
        // What the real library sends for the same sketch.
        assert_eq!(colours(), "1 #640000, 1 #641000, 1 #646400, 1 #106400, 1 #006400, 1 #006410, 1 #006464, 1 #001064, 1 #000064, 1 #100064, 1 #640064, 1 #640010");
        run(&sim, 1.);
        assert_eq!(colours(), "2 off, 3 #640000, 7 off");
    }

    #[test]
    fn a_drawn_machine_runs_and_says_which_state_it_is_in() {
        use crate::machine::{Language, examples::EXAMPLES, files};
        for language in [Language::Cpp, Language::C] {
            // Those in SystemVerilog are circuits and no programs.
            for e in EXAMPLES.iter().filter(|e| e.build().language == Language::Cpp) {
                let (dir, board) = (tempfile::tempdir().unwrap(), by_id("esp32-devkit-v1").unwrap());
                let p = create(dir.path(), "sketch", Template::Blink, board).unwrap();
                let mut m = e.build();
                // The examples print, which C cannot do in this way.
                if language == Language::C && m.to_text().contains("Serial.") {
                    continue;
                }
                (m.name, m.language) = ("Lamp".into(), language);
                files::create(&p.root.join("src"), m, files::clock(Some(&p))).unwrap();
                let main = if language == Language::Cpp { "Lamp lamp;\nvoid setup() { lamp.begin(); }\nvoid loop() { lamp.update(); delay(1); }\n" }
                    else { "void setup() { lamp_begin(); }\nvoid loop() { lamp_update(); delay(1); }\n" };
                std::fs::write(p.root.join("src/main.cpp"), format!("#include <Arduino.h>\n#include \"lamp.h\"\n{main}")).unwrap();
                let seen = Seen::default();
                let program = compile(&p).unwrap_or_else(|f| panic!("{} {f:?}", e.slug));
                let sim = Simulation::inside(program, Circuit::load(&p.root, board).unwrap(), board, { let seen = seen.clone(); move |t, e| seen.lock().unwrap().push((t, e)) });
                run(&sim, 12.);
                let states: Vec<usize> = seen.lock().unwrap().iter().filter_map(|(_, e)| if let Event::Machine(n, s) = e { assert_eq!(n, "Lamp"); Some(*s) } else { None }).collect();
                assert!(states.len() >= if e.slug == "traffic-light" { 3 } else { 1 }, "{} {states:?}", e.slug);
            }
        }
    }

    #[test]
    fn a_slow_computer_slows_the_sketch_down() {
        let (sim, seen, _) = launch(Template::Blink);
        let start = Instant::now();
        sim.advance(Duration::from_secs(3600));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(seen.lock().unwrap().last().unwrap().0 < Duration::from_secs(3000));
    }

    #[test]
    fn mistakes_are_reported_like_those_of_a_compiler() {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "sketch", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
        crate::disk::write(p.root.join("src/main.cpp"), "void setup() {\n").unwrap();
        let found = compile(&p).unwrap_err();
        assert!(found[0].path == p.root.join("src/main.cpp") && found[0].severity == Severity::Error, "{found:?}");
        let p = create(dir.path(), "rust", Template::RustBlink, by_id("esp32-c3-supermini").unwrap()).unwrap();
        assert!(compile(&p).unwrap_err()[0].message.contains("desktop app"));
    }
}
