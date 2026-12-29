//! Commands that print and exit, for scripts and quick checks.

use anyhow::{Context as _, Result, bail};
use solder_core::beside;
use solder_core::mishap::Mishap;
use solder_core::check;
use solder_core::circuit::Circuit;
use solder_core::debug;
use solder_core::diagnostics::{self, Diagnostic, Severity};
use solder_core::engine::{Frame, gist};
use std::collections::HashSet;
use solder_core::own::{self, Shelf};
use solder_core::pins::{self, Report};
use solder_core::index::Index;
use solder_core::project::{Kind, Project};
use solder_core::serial::{self, Link};
use solder_core::setup;
use solder_core::sim::{self, Simulation, Unavailable};
use crate::world;
use solder_core::world::story;
use solder_core::toolchain::{self, Action, Flashing, Interrupts, Step};
use std::fmt;
use std::io::{BufRead, IsTerminal as _, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// One mistake in the code or the circuit.
pub struct Problem {
    pub severity: Severity,
    pub message: String,
    /// Where it is in the code; circuit faults have none.
    pub at: Option<(PathBuf, u32, u32)>,
    /// The part of the circuit it is about.
    pub part: Option<u32>,
}

impl Problem {
    pub fn text(&self, root: &Path) -> String {
        let place = match &self.at {
            Some((path, line, _)) => format!("{}:{}", path.strip_prefix(root).unwrap_or(path).display(), line + 1),
            None => "circuit".into(),
        };
        format!("{place}: {}", self.message)
    }
}

/// Errors first, then in reading order.
pub fn problems(report: &Report, compiler: &[Diagnostic], circuit: Option<&Circuit>, project: &Project) -> Vec<Problem> {
    let mut out: Vec<Problem> = compiler
        .iter()
        .map(|d| Problem { severity: d.severity, message: d.message.clone(), at: Some((d.path.clone(), d.line, d.column)), part: None })
        .chain(report.issues.iter().map(|i| Problem {
            severity: i.severity,
            message: i.message.clone(),
            at: Some((i.span.path.clone(), i.span.line, i.span.start)),
            part: None,
        }))
        .collect();
    if let Some(c) = circuit {
        out.extend(check::check(c, project.board, report).into_iter().map(|f| {
            let name = c.part(f.part).map_or("Circuit", |p| p.kind.spec().name);
            Problem { severity: f.severity, message: format!("{name}: {}", f.message), at: None, part: Some(f.part) }
        }));
        let here = Some((project.root.join(solder_core::world::Scene::FILE), 0, 0));
        match world::of(project, c) {
            Ok(Some(s)) => out.extend(solder_core::world::check::check(&s, c).into_iter().map(|w| Problem { severity: Severity::Warning, message: w, at: here.clone(), part: None })),
            Ok(None) => {}
            Err(e) => out.push(Problem { severity: Severity::Error, message: format!("{e:#}"), at: here, part: None }),
        }
        if let Err(e) = solder_core::trial::check(&project.root, project.board, c, world::of(project, c).ok().flatten().as_ref()) {
            out.push(Problem { severity: Severity::Error, message: e, at: Some((project.root.join(solder_core::trial::Suite::FILE), 0, 0)), part: None });
        }
    }
    out.extend(Shelf::of(&project.root).mistakes().into_iter().map(|(id, line, message)| {
        Problem { severity: Severity::Error, message, at: Some((project.root.join(own::path(&id)), line as u32, 0)), part: None }
    }));
    out.sort_by(|a, b| (a.severity, &a.at).cmp(&(b.severity, &b.at)));
    out
}

pub fn word(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    }
}

pub fn check(project: &Project) -> Result<bool> {
    let report = pins::analyze(&project.sources(), project.board);
    let circuit = Circuit::load(&project.root, project.board)?;
    let mut index = Index::default();
    index.refresh(project, Vec::new());
    let found = problems(&report, &index.problems(), Some(&circuit), project);
    for p in &found {
        println!("{} [{}]", p.text(&project.root), word(p.severity));
    }
    if found.is_empty() && project.kind == Kind::Hardware {
        println!("No mistakes found in the circuit files.");
    } else if found.is_empty() {
        println!("No wiring or pin problems found for {}.", project.board.name);
    }
    Ok(!found.iter().any(|p| p.severity == Severity::Error))
}

pub fn parts(path: std::path::PathBuf, csv: bool) -> Result<bool> {
    use solder_core::{schematic::Schematic, shopping};
    let items = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("schem")) {
        shopping::schematic(&Schematic::load(&path)?)
    } else {
        let project = open(&path)?;
        shopping::circuit(&Circuit::load(&project.root, project.board)?, project.board)
    };
    print!("{}", if csv { shopping::csv(&items) } else { shopping::text(&items) });
    Ok(true)
}

/// The steps to build the circuit, with those that are done ticked off.
pub fn wiring(project: &Project, done: usize, restart: bool) -> Result<bool> {
    use solder_core::wiring::{Progress, steps};
    let steps = steps(&solder_core::wiring::real(&Circuit::load(&project.root, project.board)?, project.board), project.board);
    let mut progress = if restart { Progress::default() } else { Progress::load(&project.root) };
    for _ in 0..done {
        let Some(i) = progress.next(&steps) else { break };
        progress.set(&steps[i], true);
    }
    if done > 0 || restart {
        progress.save(&project.root)?;
    }
    let next = progress.next(&steps);
    let mut stage = None;
    for (i, s) in steps.iter().enumerate() {
        if stage.replace(s.stage) != Some(s.stage) {
            println!("{}{}", if i > 0 { "\n" } else { "" }, s.stage.title());
        }
        let mark = if progress.has(s) { "x" } else if next == Some(i) { ">" } else { " " };
        println!(" {mark} {:>3}  {}", i + 1, s.say);
        if let Some(mind) = s.mind.filter(|_| !progress.has(s)) {
            println!("        {mind}");
        }
    }
    match next {
        Some(i) => println!("\nNext: step {} of {}. When it is done: solder-cli wiring --done", i + 1, steps.len()),
        None => println!("\nAll {} steps are done.", steps.len()),
    }
    Ok(true)
}

/// The user asked for the end, and everything Solder started has ended. Says
/// what that left behind.
#[derive(Debug)]
pub struct Interrupted(pub String);

impl fmt::Display for Interrupted {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Interrupted {}

/// Runs tools that change nothing on a board. Returns whether they succeeded.
pub fn run_steps(steps: Vec<Step>, dir: &Path) -> Result<bool> {
    run_tools(steps, dir, false)
}

/// Runs tools that write a program to a board.
pub fn flash(steps: Vec<Step>, dir: &Path) -> Result<bool> {
    run_tools(steps, dir, true)
}

fn run_tools(steps: Vec<Step>, dir: &Path, flashes: bool) -> Result<bool> {
    let _held = Interrupts::catch();
    let (tx, rx) = mpsc::channel();
    let running = toolchain::run(steps, dir.to_path_buf(), move |e| drop(tx.send(e)));
    let mut written = Flashing::default();
    // An upload goes on when nobody reads its output any more, as after `| head`:
    // half a program on the board is worse. For anything else that is the end.
    let say = |text: String| if writeln!(std::io::stderr(), "{text}").is_err() && !flashes { eprintln!() };
    let result = loop {
        if toolchain::interrupted().is_some() {
            running.cancel();
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(toolchain::Event::Line(l)) if debug::is_noise(&l) => {}
            Ok(toolchain::Event::Line(l)) => {
                written.watch(&l);
                let hint = diagnostics::explain(&l);
                say(l);
                if let Some(hint) = hint {
                    say(format!("  -> {hint}"));
                }
            }
            Ok(toolchain::Event::Finished(r)) => break r,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break Some(false),
        }
    };
    let left = written.left_behind(result.is_none()).filter(|_| flashes);
    // The request can also come just after the last tool.
    if result.is_none() || toolchain::interrupted().is_some() {
        let left = left.map(|l| format!(" {l}")).unwrap_or_default();
        return Err(Interrupted(format!("Stopped.{left}")).into());
    }
    if let Some(left) = left.filter(|_| result == Some(false)) {
        say(left.into());
    }
    Ok(result == Some(true))
}

/// Runs work on a board that must not be left halfway. After Ctrl+C the work ends
/// early by itself, and its error says how it left the board.
pub fn finish<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T> {
    let _held = Interrupts::catch();
    let result = work();
    if toolchain::interrupted().is_some() {
        return Err(Interrupted(result.err().unwrap_or_else(|| "Stopped.".into())).into());
    }
    result.map_err(anyhow::Error::msg)
}

pub fn build(project: &Project, action: Action, port: Option<String>) -> Result<bool> {
    if let Some(why) = project.kind.no_program() {
        bail!("{why}");
    }
    match toolchain::steps(project, project.board, action, port.as_deref()) {
        Ok(steps) if action == Action::Upload => flash(steps, &project.root),
        Ok(steps) => run_steps(steps, &project.root),
        Err(m) => bail!("{} is not installed. {}", m.tool, m.install),
    }
}

pub fn install_platformio() -> Result<bool> {
    if let Ok(pio) = toolchain::platformio() {
        println!("PlatformIO is already installed: {}", pio.display());
        return Ok(true);
    }
    match setup::platformio() {
        Ok(steps) => {
            let done = run_steps(steps, &std::env::temp_dir())?;
            if done {
                println!("PlatformIO is installed. The first build downloads the ESP32 compiler, which is a few GB.");
            }
            Ok(done)
        }
        Err(m) => bail!("{} is not installed. {}", m.tool, m.install),
    }
}

/// Opens with a full path, so names and compiler messages resolve.
pub fn open(folder: &Path) -> Result<Project> {
    let root = solder_core::disk::canonicalize(folder).with_context(|| format!("cannot open {}", folder.display()))?;
    Project::open(&root)
}

/// Columns and rows of the terminal, or the usual size when there is none.
pub fn terminal() -> (usize, usize) {
    let asked = std::process::Command::new("stty").arg("size").stderr(std::process::Stdio::null()).stdin(std::process::Stdio::inherit()).output();
    let text = asked.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut numbers = text.split_whitespace().filter_map(|n| n.parse::<usize>().ok()).filter(|n| *n > 0);
    let (rows, columns) = (numbers.next(), numbers.next());
    let columns = columns.or_else(|| std::env::var("COLUMNS").ok()?.parse().ok());
    (columns.unwrap_or(80), rows.unwrap_or(24))
}

/// Asks for a typed `yes`, unless it was given on the command line.
pub fn agreed(yes: bool, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    write!(out, "Type yes to go on: ")?;
    out.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    let agreed = line.trim().eq_ignore_ascii_case("yes");
    if !agreed {
        writeln!(out, "Nothing was changed.")?;
    }
    Ok(agreed)
}

pub fn unavailable(why: Unavailable) -> String {
    match why {
        Unavailable::Missing(m) => format!("{} is not installed. {}", m.tool, m.install),
        Unavailable::Other(text) => text,
    }
}

enum Event {
    Serial(serial::Event),
    Simulation(sim::Event),
    Typed(String),
}

/// Forwards typed lines. The thread ends with the process.
fn forward_typing(tx: mpsc::Sender<Event>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(Event::Typed(line)).is_err() {
                return;
            }
        }
    });
}

pub fn monitor(port: &str, baud: u32, record: Option<&Path>) -> Result<bool> {
    let mut recorder = record.map(crate::reality::Recorder::new).transpose()?;
    let (tx, rx) = mpsc::channel();
    forward_typing(tx.clone());
    let link = Link::open(port, baud, false, move |e| drop(tx.send(Event::Serial(e))));
    for e in rx {
        match e {
            Event::Serial(serial::Event::Connected) => eprintln!("Connected to {port} at {baud} baud. Ctrl+C ends."),
            Event::Serial(serial::Event::Line(l)) => {
                println!("{l}");
                if let Some(r) = &mut recorder {
                    r.line(&l)?;
                }
                if let Some(hint) = diagnostics::explain(&l) {
                    eprintln!("  -> {hint}");
                }
            }
            Event::Serial(serial::Event::Pins(_)) => {}
            Event::Serial(serial::Event::Lost(why)) => bail!(why),
            Event::Typed(l) => link.send(&l),
            Event::Simulation(_) => {}
            // Reports about pins are for `solder-cli pins`.
            #[allow(unreachable_patterns)]
            Event::Serial(_) => {}
        }
    }
    Ok(true)
}

/// Builds the sketch for this computer. `None` if it does not compile.
pub fn prepare(project: &Project) -> Result<Option<PathBuf>> {
    let plan = match sim::plan(project) {
        Ok(plan) => plan,
        Err(why) => bail!(unavailable(why)),
    };
    for note in &plan.notes {
        eprintln!("{note}");
    }
    Ok(run_steps(plan.steps, &plan.dir)?.then_some(plan.program))
}

/// The schematic that runs with the program. Says so, or why it cannot.
pub fn schematic_beside(project: &Project) -> Option<beside::Plan> {
    match beside::of(project) {
        Ok(plan) => {
            if let Some(p) = &plan {
                eprintln!("{} runs with the program.", p.file);
            }
            plan
        }
        Err(why) => {
            eprintln!("{why}");
            None
        }
    }
}

pub fn simulate(project: &Project, seconds: Option<f64>, breaks: &[String]) -> Result<bool> {
    let circuit = Circuit::load(&project.root, project.board)?;
    let broken = breaks.iter().map(|b| Mishap::parse(b, &circuit, project.board)).collect::<Result<Vec<_>, _>>().map_err(|e| anyhow::anyhow!(e))?;
    let scene = world::of(project, &circuit)?;
    let tapes = scene.as_ref().map(story::lines).unwrap_or_default();
    let mut way = story::Story::default();
    let Some(program) = prepare(project)? else { return Ok(false) };
    let (tx, rx) = mpsc::channel();
    forward_typing(tx.clone());
    let end = seconds.map(|s| Instant::now() + Duration::from_secs_f64(s.clamp(0., 1e6)));
    if end.is_none() && std::io::stdin().is_terminal() {
        eprintln!("Running on a simulated {}. Ctrl+C ends.", project.board.name);
    }
    let simulation = Simulation::start(program, (circuit.clone(), schematic_beside(project)), project.board, move |e| {
        drop(tx.send(Event::Simulation(e)));
    });
    world::enter(&simulation, &scene);
    if !broken.is_empty() {
        simulation.set_mishaps(broken);
    }
    let begun = Instant::now();
    let mut last = Frame::default();
    let mut warned = HashSet::new();
    loop {
        let wait = end.map_or(Duration::from_secs(3600), |e| e.saturating_duration_since(Instant::now()));
        if wait.is_zero() {
            break;
        }
        match rx.recv_timeout(wait) {
            Ok(Event::Simulation(sim::Event::Line(l))) => println!("{l}"),
            Ok(Event::Simulation(sim::Event::Frame(f))) => {
                for a in &f.alerts {
                    if warned.insert((a.0, gist(&a.1))) {
                        let name = circuit.part(a.0).map_or("Circuit", |p| p.kind.spec().name);
                        eprintln!("{name}: {}", a.1);
                    }
                }
                if let (Some(s), Some(p)) = (&scene, &f.place) {
                    way.take(begun.elapsed().as_secs_f64(), s, &circuit, p, &tapes);
                }
                last = f;
            }
            Ok(Event::Simulation(sim::Event::Ended(why))) => bail!(why),
            Ok(Event::Typed(l)) => simulation.send(&l),
            Ok(_) => {}
            Err(_) => {}
        }
    }
    drop(simulation);
    way.tell().iter().for_each(|l| println!("{l}"));
    if let Some(b) = &last.beside {
        let pins: Vec<String> = b.pins.iter().map(|(g, v)| format!("{} {v:.2} V", project.board.pin(*g))).collect();
        println!("{}: {}", b.file, pins.join(", "));
    }
    for p in &circuit.parts {
        if let Some(r) = last.reading(p) {
            println!("{}: {r}", p.kind.spec().name);
        }
        for line in last.screens.get(&p.id).filter(|s| s.share_lit() > 0.).map(|s| s.braille()).unwrap_or_default() {
            println!("  {line}");
        }
        for line in last.texts.get(&p.id).map(|t| [t.framed(), t.drawings()].concat()).unwrap_or_default() {
            println!("  {line}");
        }
        if let Some(colours) = last.strips.get(&p.id) {
            println!("  Its colours: {}", solder_core::strip::words(colours));
        }
        if let Some(picture) = last.pictures.get(&p.id) {
            println!("  Its colours: {}", picture.palette());
            for line in picture.braille() {
                println!("  {line}");
            }
        }
    }
    Ok(warned.is_empty())
}
