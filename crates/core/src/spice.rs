//! SPICE: reading circuits as text, simulating them, and measuring the result.
//!
//! [`Simulator`] is the boundary to the program or library that computes. It knows
//! nothing of [`Ohmic`], which is part of Solder, nor of [`Ngspice`], a program that the user
//! can choose instead, nor of schematics. The front ends only use the types here.

pub mod analysis;
pub mod deck;
pub mod explain;
pub mod expression;
pub mod live;
pub mod measure;
pub mod ngspice;
pub mod ohmic;
pub mod parse;
pub mod raw;
pub mod pace;
mod runs;
pub mod text;
pub mod value;
pub mod veriloga;

pub use analysis::{Analysis, Scale, Step, Sweep};
pub use deck::Trust;
pub use ngspice::Ngspice;
pub use ohmic::Ohmic;

use crate::pins::Severity;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

/// Computes how a circuit behaves.
///
/// `run` blocks until it is done, and [`start`] puts it on a thread of its own. For a
/// simulator that is a library in this program, this means:
///
/// - Take the circuit from [`deck::prepare`], not from `job.text`. It has read the included
///   files, left out what the user has not allowed, and joined the lines that belong together.
///   Each card still knows its line in `job.text`, for [`Problem::line`].
/// - Look at `stop` in the loop over time or frequency, at least every few milliseconds,
///   and return [`Failure::Stopped`]. Nobody can stop it from outside.
/// - Call `progress` as often as is convenient. It is cheap.
/// - Name vectors as SPICE does: `v(net)`, `i(v1)`, `@r1[i]`, with subcircuits as `v(x1.net)`.
///   Upper and lower case do not matter to those who look for one.
/// - Return the analyses that worked, with a [`Problem`] for each one that did not.
/// - In a browser there are no threads or processes. A simulator that needs them says so
///   in `check`; a library can work there, called with short jobs.
pub trait Simulator: Send + Sync {
    /// For people, such as `ngspice`.
    fn name(&self) -> &'static str;
    /// Whether it can run here, with its version, or what is missing. This can start a
    /// program, so do not call it for each picture.
    fn check(&self) -> Result<String, Unavailable>;
    /// Whether it knows this kind of analysis.
    /// What it is good for, in a few words for a list.
    fn about(&self) -> &'static str {
        ""
    }
    fn supports(&self, _analysis: &Analysis) -> bool {
        true
    }
    fn run(&self, job: &Job, progress: &(dyn Fn(Progress) + Sync), stop: &Stop) -> Result<Results, Failure>;
}

/// The simulator used unless a caller chooses another: the one that the variable
/// `SOLDER_SIMULATOR` names, or that the user chose last, or Ohmic.
pub fn usual() -> Arc<dyn Simulator> {
    let variable = std::env::var("SOLDER_SIMULATOR").ok().and_then(|n| named(&n));
    let stored = || named(&std::fs::read_to_string(choice()?).ok()?);
    variable.or_else(stored).unwrap_or_else(|| Arc::new(Ohmic))
}

/// Where the choice of the user is, beside the other settings.
fn choice() -> Option<PathBuf> {
    #[cfg(feature = "assistant")]
    return Some(crate::assistant::settings_file()?.with_file_name("simulator"));
    #[cfg(not(feature = "assistant"))]
    None
}

/// Makes a simulator the usual one, also after a restart.
pub fn choose(name: &str) -> std::io::Result<()> {
    let Some(file) = choice() else { return Ok(()) };
    std::fs::create_dir_all(file.parent().unwrap_or(".".as_ref()))?;
    std::fs::write(file, name)
}

/// Every simulator there is here, the usual one first.
pub fn all() -> Vec<Arc<dyn Simulator>> {
    let mut all: Vec<Arc<dyn Simulator>> = vec![Arc::new(Ohmic)];
    if !cfg!(target_family = "wasm") {
        all.push(Arc::new(Ngspice::default()));
    }
    all
}

pub fn named(name: &str) -> Option<Arc<dyn Simulator>> {
    all().into_iter().find(|s| s.name().eq_ignore_ascii_case(name.trim()))
}

/// What to simulate.
#[derive(Clone, Debug, Default)]
pub struct Job {
    /// The circuit in SPICE's language, as from `schematic::netlist` or a file. The
    /// first line is the title.
    pub text: String,
    /// Where relative names of included files start.
    pub folder: PathBuf,
    /// Replaces the analyses in the text, unless empty.
    pub analyses: Vec<Analysis>,
    /// Replaces the `.step` lines in the text, unless empty. Every combination runs.
    pub steps: Vec<Step>,
    /// Also keep the current through every part, not only through voltage sources. Needs
    /// more memory.
    pub currents: bool,
    pub trust: Trust,
    /// Files that are not on the disk, by their place under `folder`.
    pub inside: Vec<(PathBuf, String)>,
}

impl Job {
    pub fn new(text: impl Into<String>, folder: impl Into<PathBuf>) -> Self {
        Self { text: text.into(), folder: folder.into(), currents: true, ..Self::default() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// 0 to 1 over the whole job.
    pub done: f64,
    /// What it works on, such as `.tran 1u 10m, rload = 1k`.
    pub what: String,
}

/// Asks a run to end. Clones ask for the same run.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn asked(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The simulator cannot run here, and what to do about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Unavailable {
    pub what: String,
    pub install: String,
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}. {}", self.what, self.install)
    }
}
impl std::error::Error for Unavailable {}

/// Why there is no result at all. Mistakes in the circuit are in [`Results::problems`].
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Stopped,
    Unavailable(Unavailable),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Stopped => f.write_str("Stopped."),
            Failure::Unavailable(u) => u.fmt(f),
        }
    }
}
impl std::error::Error for Failure {}

/// Something only the user can allow. See [`Trust`].
#[derive(Clone, Debug, PartialEq)]
pub enum Permission {
    /// The circuit wants to start programs or load compiled code.
    Programs,
    /// The circuit reads this file, which is outside its folder.
    File(PathBuf),
}

/// What is wrong with a circuit or a run.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub severity: Severity,
    /// In plain words, with what to do next.
    pub message: String,
    /// What the simulator said, if that differs.
    pub detail: Option<String>,
    /// The line in [`Job::text`], from zero. `Netlist::at_line` leads from it to the part.
    pub line: Option<usize>,
    /// The element or net it is about, in SPICE's spelling.
    pub name: Option<String>,
    /// Allowing this would help.
    pub needs: Option<Permission>,
}

impl Problem {
    pub fn error(message: impl Into<String>) -> Self {
        Self { severity: Severity::Error, message: message.into(), detail: None, line: None, name: None, needs: None }
    }
    pub fn warning(message: impl Into<String>) -> Self {
        Self { severity: Severity::Warning, ..Self::error(message) }
    }
    pub fn at(mut self, line: impl Into<Option<usize>>) -> Self {
        self.line = line.into();
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub plots: Vec<Plot>,
    pub problems: Vec<Problem>,
    /// Everything the simulator printed, for those who want to read it.
    pub log: String,
}

impl Results {
    pub fn failed(&self) -> bool {
        self.problems.iter().any(|p| p.severity == Severity::Error)
    }
    pub fn plot(&self, kind: PlotKind) -> Option<&Plot> {
        self.plots.iter().find(|p| p.kind == kind)
    }
    /// The voltages and currents at rest, from `.op`, or the start of a `.tran` without it.
    pub fn operating(&self) -> Option<Operating> {
        self.plot(PlotKind::Op).or_else(|| self.plot(PlotKind::Tran)).map(Plot::operating)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlotKind {
    Op,
    Dc,
    Ac,
    Tran,
    /// Noise density over frequency, in V/√Hz.
    Noise,
    /// The noise added up over all frequencies.
    NoiseTotal,
    Tf,
}

/// What one analysis computed.
#[derive(Clone, Debug, PartialEq)]
pub struct Plot {
    pub kind: PlotKind,
    /// The analysis as SPICE writes it.
    pub title: String,
    /// The values of the stepped parameters, if there are any.
    pub step: Vec<(String, f64)>,
    /// Time, frequency or the swept source. None for a single point.
    pub axis: Option<Vector>,
    pub vectors: Vec<Vector>,
}

impl Plot {
    /// Finds `v(out)` or `out`, in any case.
    pub fn vector(&self, name: &str) -> Option<&Vector> {
        let wanted: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        let find = |n: &str| self.axis.iter().chain(&self.vectors).find(|v| v.name.eq_ignore_ascii_case(n));
        find(&wanted).or_else(|| find(&format!("v({wanted})")))
    }

    /// The first point as voltages and currents of each part.
    pub fn operating(&self) -> Operating {
        let mut op = Operating::default();
        for v in &self.vectors {
            let Some(value) = v.data.real(0) else { continue };
            let inside = |start: &str, end: char| v.name.get(..start.len()).filter(|s| s.eq_ignore_ascii_case(start)).and(v.name[start.len()..].strip_suffix(end));
            if let Some(net) = inside("v(", ')') {
                op.nets.insert(net.into(), value);
            } else if let Some(part) = inside("i(", ')') {
                op.device(part).insert("i".into(), value);
            } else if let Some((part, what)) = inside("@", ']').and_then(|t| t.split_once('[')) {
                op.device(part).insert(what.to_lowercase(), value);
            }
        }
        op
    }
}

/// The state at one point.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Operating {
    pub nets: BTreeMap<String, f64>,
    /// By the name in SPICE, in small letters, then by quantity: `i`, `p` (watts), `vbe`, `gm`.
    pub devices: BTreeMap<String, BTreeMap<String, f64>>,
}

impl Operating {
    fn device(&mut self, name: &str) -> &mut BTreeMap<String, f64> {
        self.devices.entry(name.to_lowercase()).or_default()
    }
    pub fn net(&self, name: &str) -> Option<f64> {
        if name == "0" {
            return Some(0.);
        }
        self.nets.get(name).copied().or_else(|| self.nets.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| *v))
    }
    /// The main current of a part: through it, or into its collector or drain.
    pub fn current(&self, name: &str) -> Option<f64> {
        let d = self.devices.get(&name.to_lowercase())?;
        ["i", "id", "ic"].iter().find_map(|n| d.get(*n)).copied()
    }
    pub fn power(&self, name: &str) -> Option<f64> {
        self.devices.get(&name.to_lowercase())?.get("p").copied()
    }
}

/// One quantity at every point of a plot.
#[derive(Clone, Debug, PartialEq)]
pub struct Vector {
    pub name: String,
    /// `V`, `A`, `s`, `Hz`, `Ω`, `W`, `V/√Hz`, or empty.
    pub unit: String,
    pub data: Data,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Real(Vec<f64>),
    /// Real and imaginary part.
    Complex(Vec<[f64; 2]>),
}

impl Data {
    pub fn len(&self) -> usize {
        match self {
            Data::Real(v) => v.len(),
            Data::Complex(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The value, or its real part.
    pub fn real(&self, i: usize) -> Option<f64> {
        match self {
            Data::Real(v) => v.get(i).copied(),
            Data::Complex(v) => v.get(i).map(|c| c[0]),
        }
    }
    pub fn complex(&self, i: usize) -> Option<[f64; 2]> {
        match self {
            Data::Real(v) => v.get(i).map(|r| [*r, 0.]),
            Data::Complex(v) => v.get(i).copied(),
        }
    }
    /// The values, or the magnitudes of complex ones.
    pub fn magnitudes(&self) -> Vec<f64> {
        match self {
            Data::Real(v) => v.clone(),
            Data::Complex(v) => v.iter().map(|c| c[0].hypot(c[1])).collect(),
        }
    }
}

/// What a run in the background reports.
#[derive(Clone, Debug)]
pub enum Event {
    Progress(Progress),
    Finished(Result<Results, Failure>),
}

/// Stops the run when asked, or when dropped.
pub struct Running {
    stop: Stop,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    pub fn cancel(&self) {
        self.stop.ask();
    }
}

impl Drop for Running {
    /// Waits, so that no program is left behind when Solder ends right after this.
    fn drop(&mut self) {
        self.cancel();
        if let Some(t) = self.thread.take().filter(|t| t.thread().id() != std::thread::current().id()) {
            let _ = t.join();
        }
    }
}

/// Runs a job on a thread of its own. In a browser, which has none, it is done when this returns.
pub fn start(simulator: Arc<dyn Simulator>, job: Job, on_event: impl Fn(Event) + Send + Sync + 'static) -> Running {
    let stop = Stop::default();
    let asked = stop.clone();
    let work = move || {
        let result = simulator.run(&job, &|p| on_event(Event::Progress(p)), &asked);
        on_event(Event::Finished(result));
    };
    #[cfg(target_family = "wasm")]
    let thread = {
        work();
        None
    };
    #[cfg(not(target_family = "wasm"))]
    let thread = Some(std::thread::spawn(work));
    Running { stop, thread }
}
