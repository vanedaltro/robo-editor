//! Simulates with the `ngspice` program, as a process of its own for each analysis.
//!
//! ngspice runs in batch mode in an empty temporary folder, with a circuit that
//! [`deck::prepare`] made harmless, and writes a raw file. Runs do not share
//! anything, so several go at the same time, and a crash of ngspice is only an error.

use super::analysis::Sweep;
use super::deck::{self, Deck};
use super::{Analysis, Data, Failure, Job, Plot, PlotKind, Problem, Progress, Results, Simulator, Stop, Unavailable, Vector, explain, raw, value, veriloga};
use crate::toolchain::{self, Step as Command};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

/// Older ones lack options and models that Solder uses.
const OLDEST: u32 = 36;

#[derive(Clone, Debug, Default)]
pub struct Ngspice {
    /// Instead of looking for it.
    pub program: Option<PathBuf>,
    /// Instead of looking for it.
    pub openvaf: Option<PathBuf>,
}

fn missing() -> Unavailable {
    Unavailable {
        what: "Simulating a schematic needs ngspice, which is not installed".into(),
        install: if cfg!(target_family = "wasm") {
            "It cannot run in a browser. Use the Solder app on your computer"
        } else if cfg!(target_os = "macos") {
            "Install it with: brew install ngspice"
        } else if cfg!(windows) {
            "Get it from ngspice.sourceforge.io, unpack it so that C:\\Spice64\\bin\\ngspice_con.exe exists, and try again"
        } else {
            "Install it with your package manager, for example: sudo apt install ngspice"
        }
        .into(),
    }
}

impl Ngspice {
    /// The variable `SOLDER_NGSPICE` can name the program too.
    pub fn find(&self) -> Result<PathBuf, Unavailable> {
        if cfg!(target_family = "wasm") {
            return Err(missing());
        }
        if let Some(p) = &self.program {
            return Ok(p.clone());
        }
        if let Some(p) = std::env::var_os("SOLDER_NGSPICE").map(PathBuf::from).filter(|p| p.is_file()) {
            return Ok(p);
        }
        // On Windows, plain ngspice.exe opens a window.
        let names: &[&str] = if cfg!(windows) { &["ngspice_con"] } else { &["ngspice"] };
        toolchain::find(names, &["C:\\Spice64\\bin", "C:\\Program Files\\Spice64\\bin", "/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", ".local/bin"]).ok_or_else(missing)
    }
}

/// The number in `** ngspice-47 : Circuit level simulation program`.
fn version(text: &str) -> Option<u32> {
    let rest = text.split_once("ngspice-")?.1;
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

/// An empty folder that only this user can read, gone at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir();
        loop {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            let path = base.join(format!("solder-spice-{}-{}-{nanos}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
            #[allow(unused_mut)]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                done => return done.map(|()| Self(path)),
            }
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One start of ngspice.
struct Run {
    analysis: Analysis,
    line: Option<usize>,
    step: Vec<(String, f64)>,
    deck: Arc<Deck>,
}

impl Run {
    fn title(&self) -> String {
        let steps: String = self.step.iter().map(|(n, v)| format!(", {n} = {}", value::format(*v))).collect();
        format!("{}{steps}", self.analysis)
    }

    /// The whole file. The circuit starts on the second line, as [`explain::problems`] expects.
    fn text(&self, currents: bool, compiled: usize, control: &[String]) -> String {
        let mut t = String::from("* Solder\n");
        for l in &self.deck.lines {
            t.push_str(&l.text);
            t.push('\n');
        }
        // For alternating current, ngspice gives the currents at rest, which would only mislead.
        if currents && matches!(self.analysis, Analysis::Op | Analysis::Dc(_) | Analysis::Tran { .. }) {
            t.push_str(".options savecurrents\n");
        }
        t.push_str(".save all\n");
        if self.analysis == Analysis::Op {
            for l in self.deck.elements() {
                let name = l.text.split_whitespace().next().unwrap_or("");
                let more: &[&str] = match name.chars().next().map(|c| c.to_ascii_uppercase()) {
                    Some('R') => &["p"],
                    Some('Q') => &["p", "vbe", "gm"],
                    Some('D') => &["p", "vd"],
                    Some('M') => &["p", "vgs", "vds", "gm"],
                    Some('J') => &["p", "vgs", "gm"],
                    _ => continue,
                };
                t.push_str(".save");
                more.iter().for_each(|m| t.push_str(&format!(" @{name}[{m}]")));
                t.push('\n');
            }
        }
        if compiled > 0 {
            t.push_str(".control\n");
            (0..compiled).for_each(|i| t.push_str(&format!("pre_osdi model{i}.osdi\n")));
            t.push_str(".endc\n");
        }
        for l in control {
            t.push_str(l);
            t.push('\n');
        }
        t.push_str(&format!("{}\n.end\n", self.analysis));
        t
    }
}

/// Runs a tool and hands over each line. Returns its lines and whether it succeeded.
fn run_tool(program: &Path, args: Vec<String>, dir: &Path, stop: &Stop, on_line: impl Fn(&str) + Send + Sync + 'static) -> (Vec<String>, bool) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let kept = lines.clone();
    let on_event = Arc::new(move |e| {
        if let toolchain::Event::Line(l) = e {
            on_line(&l);
            if !l.starts_with(" Reference value") {
                kept.lock().unwrap().push(l);
            }
        }
    });
    let step = Command { program: program.to_path_buf(), args };
    let ok = toolchain::run_step(&step, &[], dir, &stop.0, &on_event);
    let mut lines = std::mem::take(&mut *lines.lock().unwrap());
    let ok = ok.unwrap_or_else(|e| {
        lines.push(format!("Error: could not start {}: {e}", program.display()));
        false
    });
    (lines, ok)
}

impl Simulator for Ngspice {
    fn name(&self) -> &'static str {
        "ngspice"
    }

    fn check(&self) -> Result<String, Unavailable> {
        let program = self.find()?;
        let (lines, _) = run_tool(&program, vec!["--version".into()], &std::env::temp_dir(), &Stop::default(), |_| {});
        let text = lines.join("\n");
        match version(&text) {
            Some(n) if n >= OLDEST => Ok(format!("ngspice {n}")),
            Some(n) => Err(Unavailable { what: format!("{} is ngspice {n}, and Solder needs {OLDEST} or newer", program.display()), install: missing().install }),
            None => Err(Unavailable { what: format!("{} does not answer like ngspice", program.display()), install: missing().install }),
        }
    }

    fn run(&self, job: &Job, progress: &(dyn Fn(Progress) + Sync), stop: &Stop) -> Result<Results, Failure> {
        let program = self.find().map_err(Failure::Unavailable)?;
        let mut deck = deck::prepare(&job.text, &job.folder, job.trust);
        let mut results = Results { problems: std::mem::take(&mut deck.problems), ..Results::default() };
        let analyses: Vec<(Analysis, Option<usize>)> =
            if job.analyses.is_empty() { deck.analyses.clone() } else { job.analyses.iter().map(|a| (a.clone(), deck.analyses.iter().find(|(b, _)| a == b).and_then(|b| b.1))).collect() };
        if analyses.is_empty() {
            results.problems.push(Problem::error("There is nothing to compute. Add an analysis, such as .tran 1u 10m or .op"));
        }
        // ngspice would only say that the matrix is singular, or crash.
        if deck.elements().next().is_none() {
            results.problems.push(Problem::error("The circuit is empty. Add parts to it"));
        }
        if results.failed() {
            return Ok(results);
        }
        let folder = match Folder::new() {
            Ok(f) => f,
            Err(e) => {
                results.problems.push(Problem::error(format!("Cannot make a temporary folder: {e}. Is the disk full?")));
                return Ok(results);
            }
        };
        let compiled = self.models(&deck, &folder.0, stop, &mut results);
        if stop.asked() {
            return Err(Failure::Stopped);
        }
        let Some(compiled) = compiled else { return Ok(results) };
        let steps = if job.steps.is_empty() { deck.steps.clone() } else { job.steps.iter().map(|s| (s.clone(), None)).collect() };
        let runs = match plan(deck, &analyses, &steps) {
            Ok(r) => r,
            Err(p) => {
                results.problems.push(p);
                return Ok(results);
            }
        };

        let (tx, rx) = mpsc::channel::<(usize, Option<f64>)>();
        let next = AtomicUsize::new(0);
        let done: Vec<Mutex<Option<(Vec<String>, Vec<Plot>, Vec<Problem>)>>> = runs.iter().map(|_| Mutex::new(None)).collect();
        let jobs = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4).min(runs.len());
        std::thread::scope(|s| {
            for _ in 0..jobs {
                let (tx, runs, next, done, program, folder) = (tx.clone(), &runs, &next, &done, &program, &folder.0);
                s.spawn(move || {
                    while !stop.asked() {
                        let i = next.fetch_add(1, Ordering::SeqCst);
                        let Some(run) = runs.get(i) else { break };
                        *done[i].lock().unwrap() = Some(one(program, folder, i, run, job.currents, compiled, stop, tx.clone()));
                        let _ = tx.send((i, None));
                    }
                });
            }
            drop(tx);
            let mut parts = vec![0f64; runs.len()];
            for (i, at) in rx {
                parts[i] = at.unwrap_or(1.);
                progress(Progress { done: parts.iter().sum::<f64>() / parts.len() as f64, what: runs[i].title() });
            }
        });
        if stop.asked() {
            return Err(Failure::Stopped);
        }
        for (run, done) in runs.iter().zip(done) {
            let Some((log, plots, problems)) = done.into_inner().unwrap() else { continue };
            results.log.push_str(&format!("== {}\n{}\n", run.title(), log.join("\n")));
            results.plots.extend(plots);
            for p in problems {
                // The same mistake shows in every analysis.
                if !results.problems.contains(&p) {
                    results.problems.push(p);
                }
            }
        }
        Ok(results)
    }
}

impl Ngspice {
    /// Compiles the Verilog-A sources to `model0.osdi` and so on. None if one failed.
    fn models(&self, deck: &Deck, folder: &Path, stop: &Stop, results: &mut Results) -> Option<usize> {
        let mut count = 0;
        for (source, line) in &deck.veriloga {
            let openvaf = match self.openvaf.clone().map_or_else(veriloga::find, Ok) {
                Ok(p) => p,
                Err(u) => {
                    results.problems.push(Problem::error(u.to_string()).at(*line));
                    return None;
                }
            };
            let to = folder.join(format!("model{count}.osdi"));
            let args = vec![source.to_string_lossy().into_owned(), "-o".into(), to.to_string_lossy().into_owned()];
            let (log, ok) = run_tool(&openvaf, args, folder, stop, |_| {});
            results.log.push_str(&format!("== {}\n{}\n", source.display(), log.join("\n")));
            if !ok || !to.is_file() {
                results.problems.extend(veriloga::mistakes(source, &log, *line));
                return None;
            }
            count += 1;
        }
        for library in &deck.compiled {
            if let Err(e) = std::fs::copy(library, folder.join(format!("model{count}.osdi"))) {
                results.problems.push(Problem::error(format!("Cannot read {}: {e}", library.display())));
                return None;
            }
            count += 1;
        }
        Some(count)
    }
}

/// Every analysis with every combination of the stepped values.
fn plan(deck: Deck, analyses: &[(Analysis, Option<usize>)], steps: &[(super::Step, Option<usize>)]) -> Result<Vec<Run>, Problem> {
    let mut decks = vec![(Vec::new(), deck)];
    for (step, line) in steps {
        let mut more = Vec::new();
        for (set, deck) in &decks {
            for v in &step.values {
                let (mut set, mut deck): (Vec<(String, f64)>, Deck) = (set.clone(), deck.clone());
                deck.set(&step.what, *v).map_err(|e| Problem::error(e).at(*line))?;
                set.push((step.what.clone(), *v));
                more.push((set, deck));
            }
        }
        if more.len() > 1000 {
            return Err(Problem::error("The steps together give more than 1000 runs. Use fewer values").at(*line));
        }
        decks = more;
    }
    let decks: Vec<_> = decks.into_iter().map(|(s, d)| (s, Arc::new(d))).collect();
    Ok(analyses.iter().flat_map(|(a, line)| decks.iter().map(|(s, d)| Run { analysis: a.clone(), line: *line, step: s.clone(), deck: d.clone() })).collect())
}

#[allow(clippy::too_many_arguments)]
fn one(program: &Path, folder: &Path, i: usize, run: &Run, currents: bool, compiled: usize, stop: &Stop, tx: mpsc::Sender<(usize, Option<f64>)>) -> (Vec<String>, Vec<Plot>, Vec<Problem>) {
    let (circuit, result) = (format!("run{i}.cir"), format!("run{i}.raw"));
    if let Err(e) = std::fs::write(folder.join(&circuit), run.text(currents, compiled, &run.deck.control)) {
        return (Vec::new(), Vec::new(), vec![Problem::error(format!("Cannot write the circuit for ngspice: {e}. Is the disk full?"))]);
    }
    // ngspice says where on the axis it is.
    let span = span(&run.analysis);
    let on_line = move |l: &str| {
        if let (Some((from, to, log)), Some(at)) = (span, l.strip_prefix(" Reference value :").and_then(|v| v.trim().parse::<f64>().ok())) {
            let part = if log { (at / from).ln() / (to / from).ln() } else { (at - from) / (to - from) };
            let _ = tx.send((i, Some(part.clamp(0., 0.99))));
        }
    };
    // Without -n it would read commands from the user's .spiceinit, which can change what a circuit means.
    let args = ["-n", "-b", "-r", &result, &circuit].map(String::from).to_vec();
    let (log, _) = run_tool(program, args, folder, stop, on_line);
    // The exit code is no help: it can be 0 after an error.
    let read = std::fs::read(folder.join(&result)).ok().map_or(Ok(Vec::new()), |b| raw::read(&b));
    let _ = std::fs::remove_file(folder.join(&result));
    let (raw, damaged) = match read {
        Ok(r) => (r, None),
        Err(e) => (Vec::new(), Some(Problem::error(e))),
    };
    let unknown: Vec<String> = log.iter().filter_map(|l| Some(l.split_once("unrecognized variable - ")?.1.trim().to_lowercase())).collect();
    let mut plots: Vec<Plot> = raw.into_iter().filter(|p| p.vectors.first().is_some_and(|v| !v.data.is_empty())).flat_map(|p| convert(p, run)).collect();
    for p in &mut plots {
        p.vectors.retain(|v| !unknown.contains(&v.name.to_lowercase()));
    }
    let aborted = log.iter().any(|l| l.contains("simulation(s) aborted"));
    let mut problems = explain::problems(&log, &run.deck.lines, !plots.is_empty() && !aborted);
    // When ngspice says why it stopped, half a file is no news.
    problems.extend(damaged.filter(|_| !problems.iter().any(|p| p.severity == crate::pins::Severity::Error)));
    for p in &mut problems {
        if p.line.is_none() && p.name.is_none() {
            p.line = run.line;
        }
    }
    (log, plots, problems)
}

/// Where the axis starts and ends, and whether its points are spread by factors.
fn span(a: &Analysis) -> Option<(f64, f64, bool)> {
    let v = value::parse;
    match a {
        Analysis::Tran { stop, start, .. } => Some((start.as_deref().and_then(v).unwrap_or(0.), v(stop)?, false)),
        Analysis::Ac { from, to, .. } | Analysis::Noise { from, to, .. } => Some((v(from)?, v(to)?, true)),
        Analysis::Dc(s) => Some((v(&s[0].from)?, v(&s[0].to)?, false)),
        _ => None,
    }
    .filter(|(a, b, _)| a != b)
}

fn convert(p: raw::RawPlot, run: &Run) -> Vec<Plot> {
    let name = p.name.to_lowercase();
    let kind = match &run.analysis {
        Analysis::Op => PlotKind::Op,
        Analysis::Dc(_) => PlotKind::Dc,
        Analysis::Ac { .. } => PlotKind::Ac,
        Analysis::Tran { .. } => PlotKind::Tran,
        Analysis::Noise { .. } if name.contains("integrated") => PlotKind::NoiseTotal,
        Analysis::Noise { .. } => PlotKind::Noise,
        Analysis::Tf { .. } => PlotKind::Tf,
    };
    let mut vectors = p.vectors;
    let single = matches!(kind, PlotKind::Op | PlotKind::NoiseTotal | PlotKind::Tf);
    let mut axis = (!single).then(|| vectors.remove(0));
    if let Some(a) = &mut axis {
        // Frequencies come as complex numbers.
        if let Data::Complex(c) = &a.data {
            a.data = Data::Real(c.iter().map(|c| c[0]).collect());
        }
    }
    match kind {
        PlotKind::Tf => {
            vectors.retain(|v| !v.name.starts_with('@'));
            for v in &mut vectors {
                let n = v.name.to_lowercase();
                let (name, unit) = if n.contains("input_imp") { ("input_resistance", "Ω") } else if n.contains("output_imp") { ("output_resistance", "Ω") } else { ("gain", "") };
                (v.name, v.unit) = (name.into(), unit.into());
            }
        }
        PlotKind::NoiseTotal => vectors.iter_mut().for_each(|v| v.name = v.name.trim_start_matches("v(").trim_end_matches(')').into()),
        _ => {}
    }
    let whole = Plot { kind, title: run.analysis.to_string(), step: run.step.clone(), axis, vectors };
    match &run.analysis {
        Analysis::Dc(sweeps) => split(whole, sweeps),
        _ => vec![whole],
    }
}

/// A sweep inside a sweep comes as one long plot. One for each value of the outer source is
/// what people want to see.
fn split(mut whole: Plot, sweeps: &[Sweep]) -> Vec<Plot> {
    if let Some(a) = &mut whole.axis {
        a.name = sweeps[0].what.clone();
        a.unit = match sweeps[0].what.chars().next().map(|c| c.to_ascii_uppercase()) {
            Some('I') => "A",
            Some('R') => "Ω",
            Some('T') => "°C",
            _ => "V",
        }
        .into();
    }
    let (Some(outer), Some(Data::Real(at))) = (sweeps.get(1), whole.axis.as_ref().map(|a| a.data.clone())) else { return vec![whole] };
    let start = at.first().copied();
    let starts: Vec<usize> = (0..at.len()).filter(|i| Some(at[*i]) == start).collect();
    let number = |t: &str| value::parse(t).unwrap_or(f64::NAN);
    let cut = |v: &Vector, from: usize, to: usize| Vector {
        name: v.name.clone(),
        unit: v.unit.clone(),
        data: match &v.data {
            Data::Real(d) => Data::Real(d[from..to].to_vec()),
            Data::Complex(d) => Data::Complex(d[from..to].to_vec()),
        },
    };
    starts
        .iter()
        .enumerate()
        .map(|(n, from)| {
            let to = starts.get(n + 1).copied().unwrap_or(at.len());
            let mut step = whole.step.clone();
            step.push((outer.what.clone(), number(&outer.from) + number(&outer.step) * n as f64));
            Plot { step, axis: whole.axis.as_ref().map(|a| cut(a, *from, to)), vectors: whole.vectors.iter().map(|v| cut(v, *from, to)).collect(), ..whole.clone() }
        })
        .collect()
}

#[cfg(test)]
#[path = "ngspice_tests.rs"]
pub(crate) mod tests;
