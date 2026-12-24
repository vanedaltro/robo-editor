//! Commands that print and exit, for scripts and quick checks.

use anyhow::{Result, bail};
use solder_core::check;
use solder_core::circuit::Circuit;
use solder_core::diagnostics::{self, Diagnostic, Severity};
use solder_core::engine::Frame;
use solder_core::pins::{self, Report};
use solder_core::project::Project;
use solder_core::serial::{self, Link};
use solder_core::sim::{self, Simulation, Unavailable};
use solder_core::toolchain::{self, Action, Step};
use std::io::{BufRead as _, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// One mistake in the code or the circuit.
pub struct Problem {
    pub severity: Severity,
    pub message: String,
    /// Where it is in the code; circuit faults have none.
    pub at: Option<(PathBuf, u32, u32)>,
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
        .map(|d| Problem { severity: d.severity, message: d.message.clone(), at: Some((d.path.clone(), d.line, d.column)) })
        .chain(report.issues.iter().map(|i| Problem {
            severity: i.severity,
            message: i.message.clone(),
            at: Some((i.span.path.clone(), i.span.line, i.span.start)),
        }))
        .collect();
    if let Some(c) = circuit {
        out.extend(check::check(c, project.board, report).into_iter().map(|f| {
            let name = c.part(f.part).map_or("Circuit", |p| p.kind.spec().name);
            Problem { severity: f.severity, message: format!("{name}: {}", f.message), at: None }
        }));
    }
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
    let found = problems(&report, &[], Some(&circuit), project);
    for p in &found {
        println!("{} [{}]", p.text(&project.root), word(p.severity));
    }
    if found.is_empty() {
        println!("No wiring or pin problems found for {}.", project.board.name);
    }
    Ok(!found.iter().any(|p| p.severity == Severity::Error))
}

fn run_steps(steps: Vec<Step>, project: &Project) -> bool {
    let (tx, rx) = mpsc::channel();
    let _running = toolchain::run(steps, project.root.clone(), move |e| drop(tx.send(e)));
    for e in rx {
        match e {
            toolchain::Event::Line(l) => {
                eprintln!("{l}");
                if let Some(hint) = diagnostics::explain(&l) {
                    eprintln!("  -> {hint}");
                }
            }
            toolchain::Event::Finished(r) => return r == Some(true),
        }
    }
    false
}

pub fn build(project: &Project, action: Action, port: Option<String>) -> Result<bool> {
    match toolchain::steps(project, project.board, action, port.as_deref()) {
        Ok(steps) => Ok(run_steps(steps, project)),
        Err(m) => bail!("{} is not installed. {}", m.tool, m.install),
    }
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

pub fn monitor(port: &str, baud: u32) -> Result<bool> {
    let (tx, rx) = mpsc::channel();
    forward_typing(tx.clone());
    let link = Link::open(port, baud, move |e| drop(tx.send(Event::Serial(e))));
    for e in rx {
        match e {
            Event::Serial(serial::Event::Connected) => eprintln!("Connected to {port} at {baud} baud. Ctrl+C ends."),
            Event::Serial(serial::Event::Line(l)) => {
                println!("{l}");
                if let Some(hint) = diagnostics::explain(&l) {
                    eprintln!("  -> {hint}");
                }
            }
            Event::Serial(serial::Event::Lost(why)) => bail!(why),
            Event::Typed(l) => link.send(&l),
            Event::Simulation(_) => {}
        }
    }
    Ok(true)
}

pub fn simulate(project: &Project, seconds: Option<f64>) -> Result<bool> {
    let plan = match sim::plan(project) {
        Ok(plan) => plan,
        Err(why) => bail!(unavailable(why)),
    };
    let circuit = Circuit::load(&project.root, project.board)?;
    if !run_steps(plan.steps, project) {
        return Ok(false);
    }
    let (tx, rx) = mpsc::channel();
    forward_typing(tx.clone());
    let end = seconds.map(|s| Instant::now() + Duration::from_secs_f64(s.clamp(0., 1e6)));
    if end.is_none() && std::io::stdin().is_terminal() {
        eprintln!("Running on a simulated {}. Ctrl+C ends.", project.board.name);
    }
    let simulation = Simulation::start(plan.program, circuit.clone(), project.board, move |e| {
        drop(tx.send(Event::Simulation(e)));
    });
    let mut last = Frame::default();
    let mut warned = Vec::new();
    loop {
        let wait = end.map_or(Duration::from_secs(3600), |e| e.saturating_duration_since(Instant::now()));
        if wait.is_zero() {
            break;
        }
        match rx.recv_timeout(wait) {
            Ok(Event::Simulation(sim::Event::Line(l))) => println!("{l}"),
            Ok(Event::Simulation(sim::Event::Frame(f))) => {
                for a in &f.alerts {
                    if !warned.contains(a) {
                        let name = circuit.part(a.0).map_or("Circuit", |p| p.kind.spec().name);
                        eprintln!("{name}: {}", a.1);
                        warned.push(a.clone());
                    }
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
    for p in &circuit.parts {
        if let Some(r) = last.parts.get(&p.id).and_then(|s| s.reading(p.kind)) {
            println!("{}: {r}", p.kind.spec().name);
        }
    }
    Ok(warned.is_empty())
}
