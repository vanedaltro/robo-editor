//! Simulates with [Ohmic](https://github.com/CyberdyneCorp/ohmic), a library in Rust that is
//! part of Solder: nothing to install, also in a browser.
//!
//! Each analysis gets the circuit from [`deck::prepare`](super::deck::prepare), as with
//! ngspice, so the same lines are left out. Models in Verilog-A, Verilog-AMS and Verilog are
//! read by Ohmic, but only through [`Files`], which knows what the user has allowed.

use super::deck::{Deck, Line, Trust, starts_part};
use super::runs::{self, Outcome, Run};
use super::{Analysis, Data, Failure, Job, Permission, Plot, PlotKind, Problem, Progress, Results, Simulator, Stop, Unavailable, Vector, explain, parse};
use crate::clock::Instant;
use crate::disk;
use ohmic_base::{CancelToken, SimError, SimResult, SimWarning};
use ohmic_results::{Observer, Quantity, ResultSink, TableInfo};
use ohmic_session::{LoadContext, NetlistFiles, Session};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The version of the crates in Cargo.toml.
const VERSION: &str = "0.2.0";
/// Numbers in the results of one analysis: 400 MB, or 64 MB in a browser.
const MOST: usize = if cfg!(target_family = "wasm") { 8 << 20 } else { 50 << 20 };
/// A page stands still while it computes.
const LONGEST: Option<Duration> = if cfg!(target_family = "wasm") { Some(Duration::from_secs(10)) } else { None };
const TOO_MUCH: &str = "The result would not fit in the memory. Make the time step larger or the end time shorter";
const TOO_LONG: &str = "This takes too long for a browser. Make the end time shorter or the step larger, or use the Solder app";

#[derive(Clone, Copy, Debug, Default)]
pub struct Ohmic;

impl Simulator for Ohmic {
    fn name(&self) -> &'static str {
        "ohmic"
    }

    fn about(&self) -> &'static str {
        "built in, also for Verilog and Verilog-A"
    }
    fn check(&self) -> Result<String, Unavailable> {
        Ok(format!("ohmic {VERSION}"))
    }

    fn run(&self, job: &Job, progress: &(dyn Fn(Progress) + Sync), stop: &Stop) -> Result<Results, Failure> {
        let mut ready = runs::prepare(job);
        for p in &mut ready.results.problems {
            // Allowing it would not help here.
            if p.needs == Some(Permission::Programs) {
                p.needs = None;
                p.message = if p.message.contains(".control") {
                    "Left out the .control block. Only ngspice runs its commands: choose it as the simulator".into()
                } else {
                    format!("{}. Only ngspice can use it: choose it as the simulator", p.message.split(['.', ',']).next().unwrap_or_default())
                };
            }
        }
        if !ready.deck.control.is_empty() {
            ready.results.problems.push(Problem::warning("Left out the .control block. Only ngspice runs its commands: choose it as the simulator"));
        }
        if let Some(p) = ready.deck.compiled.first() {
            ready.results.problems.push(Problem::error(format!("{} is a compiled model, which only ngspice can load. Use its Verilog-A source, or choose ngspice as the simulator", p.display())));
        }
        if ready.results.failed() {
            return Ok(ready.results);
        }
        let root = disk::canonicalize(&job.folder).unwrap_or_else(|_| job.folder.clone());
        let files = Arc::new(Files::new(root.clone(), job));
        let context = LoadContext { files: files.clone(), ..LoadContext::default() };
        let mut results = ready.run(progress, stop, |_, run, part| {
            let one = || one(run, &root, &context, job.currents, stop, part);
            // A mistake in the simulator must not take the user's work with it.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(one)).unwrap_or_else(|e| {
                let said = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
                let problem = Problem { detail: said, ..Problem::error("The simulator ohmic failed, which is a mistake in it. ngspice may simulate this circuit: choose it as the simulator").at(run.line) };
                (Vec::new(), Vec::new(), vec![problem])
            })
        })?;
        results.problems.splice(0..0, files.refused());
        Ok(results)
    }
}

/// Reads what models need: files in the folder of the circuit, or from anywhere if the user
/// allows it.
#[derive(Debug)]
pub(super) struct Files {
    root: PathBuf,
    trust: Trust,
    inside: Vec<(PathBuf, String)>,
    /// What was asked for and is not allowed. Ohmic only says that it is not there.
    refused: Mutex<Vec<PathBuf>>,
}

impl Files {
    pub fn new(root: PathBuf, job: &Job) -> Self {
        let inside = job.inside.iter().map(|(p, text)| (root.join(p), text.clone())).collect();
        Self { root, trust: job.trust, inside, refused: Mutex::default() }
    }

    /// What the user would have to allow, once.
    pub fn refused(&self) -> Vec<Problem> {
        let mut refused = std::mem::take(&mut *self.refused.lock().unwrap_or_else(|e| e.into_inner()));
        refused.sort();
        refused.dedup();
        let one = |f: PathBuf| {
            let message = format!("A model reads {}, which is outside the folder of this circuit. Copy it there, or allow Solder to read it", f.display());
            Problem { needs: Some(Permission::File(f)), ..Problem::error(message) }
        };
        refused.into_iter().map(one).collect()
    }
}

impl NetlistFiles for Files {
    fn locate(&self, path: &Path) -> std::io::Result<PathBuf> {
        if self.inside.iter().any(|f| f.0 == path) {
            return Ok(path.into());
        }
        let full = disk::canonicalize(path)?;
        if !full.starts_with(&self.root) && !self.trust.files {
            self.refused.lock().unwrap_or_else(|e| e.into_inner()).push(full);
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "it is outside the folder of this circuit"));
        }
        // Reading a device or a pipe could last for ever.
        if !disk::is_file(&full) {
            return Err(std::io::Error::other("it is not a file"));
        }
        Ok(full)
    }
    fn read(&self, identity: &Path) -> std::io::Result<Vec<u8>> {
        match self.inside.iter().find(|f| f.0 == identity) {
            Some(f) => Ok(f.1.clone().into_bytes()),
            None => disk::read(identity),
        }
    }
}

/// The file for Ohmic, and for each of its lines the one of the deck.
pub(super) fn text(run: &Run, currents: bool) -> (String, Vec<Option<usize>>) {
    let (mut t, mut from) = (String::from("* Solder\n"), vec![None]);
    let mut add = |line: &str, of: Option<usize>| {
        t.push_str(line);
        t.push('\n');
        from.push(of);
    };
    for (source, _, macros) in &run.deck.veriloga {
        add(format!(".hdl \"{}\" {macros}", source.display()).trim_end(), None);
    }
    for (i, l) in run.deck.lines.iter().enumerate() {
        add(&l.text, Some(i));
    }
    // In a frequency response, the currents at rest would only mislead.
    if currents && matches!(run.analysis, Analysis::Op | Analysis::Dc(_) | Analysis::Tran { .. }) {
        add(".save all", None);
        for name in parts(&run.deck) {
            for what in quantities(&name, &run.analysis) {
                add(&format!(".save @{name}[{what}]"), None);
            }
        }
    }
    add(&run.analysis.to_string(), None);
    add(".end", None);
    (t, from)
}

/// What to ask of a part, by the first letter of its name.
fn quantities(name: &str, analysis: &Analysis) -> Vec<&'static str> {
    let (currents, more): (&[&str], &[&str]) = match name.chars().next().map(|c| c.to_ascii_lowercase()) {
        Some('r') => (&["i"], &["p"]),
        Some('l' | 'i' | 'b' | 'e' | 'f' | 'g' | 'h' | 's' | 'w') => (&["i"], &[]),
        // Its current is how fast this changes.
        Some('c') => (&["q"], &[]),
        Some('q') => (&["ic", "ib", "ie"], &["p", "vbe", "gm"]),
        Some('d') => (&["id"], &["p", "vd"]),
        Some('m') => (&["id", "ig", "is"], &["p", "vgs", "vds", "gm"]),
        Some('j') => (&["id", "ig", "is"], &["p", "vgs", "gm"]),
        _ => return Vec::new(),
    };
    let more = if *analysis == Analysis::Op { more } else { &[] };
    currents.iter().chain(more).copied().collect()
}

/// Every element, also those inside subcircuits, which are named like `r.x1.r1`.
fn parts(deck: &Deck) -> Vec<String> {
    /// More would only fill the memory.
    const MOST_PARTS: usize = 2000;
    let mut inside: HashMap<String, Vec<&str>> = HashMap::new();
    let mut open: Vec<String> = Vec::new();
    for l in &deck.lines {
        if starts_part(&l.text) {
            open.push(l.text.split_whitespace().nth(1).unwrap_or_default().to_lowercase());
        } else if [".ends", ".eom"].iter().any(|w| parse::starts(&l.text, w)) {
            open.pop();
        } else if !l.text.starts_with('.') {
            inside.entry(open.last().cloned().unwrap_or_default()).or_default().push(&l.text);
        }
    }
    let mut out = Vec::new();
    let mut todo = vec![(String::new(), String::new(), 0)];
    while let Some((path, part, depth)) = todo.pop() {
        for text in inside.get(&part).into_iter().flatten() {
            let Some(name) = text.split_whitespace().next().map(str::to_lowercase) else { continue };
            if out.len() >= MOST_PARTS {
                return out;
            }
            if name.starts_with('x') {
                let tokens = parse::tokens(text);
                let own = tokens.iter().take_while(|t| !t.names && !t.text.eq_ignore_ascii_case("params:")).last();
                if let Some(t) = own.filter(|_| depth < 20) {
                    todo.push((format!("{path}{name}."), t.text.to_lowercase(), depth + 1));
                }
            } else if path.is_empty() {
                out.push(name);
            } else {
                out.push(format!("{}.{path}{name}", &name[..name.chars().next().map_or(0, char::len_utf8)]));
            }
        }
    }
    out
}

/// Why a run ended before its end, if not by the simulator itself.
#[derive(Clone, Copy, PartialEq)]
enum Limit {
    Memory,
    Time,
}

/// Keeps the tables, and ends the run when it is asked to or grows too large.
struct Keeper<'a> {
    tables: Vec<(TableInfo, Vec<Vec<f64>>)>,
    size: usize,
    stop: &'a Stop,
    begun: Instant,
    limit: Option<Limit>,
}

impl ResultSink for Keeper<'_> {
    fn begin(&mut self, info: &TableInfo) -> SimResult<()> {
        self.tables.push((info.clone(), vec![Vec::new(); info.row_len()]));
        Ok(())
    }
    fn row(&mut self, row: &[f64]) -> SimResult<()> {
        self.size += row.len();
        if self.size > MOST {
            self.limit = Some(Limit::Memory);
        } else if LONGEST.is_some_and(|l| self.begun.elapsed() > l) {
            self.limit = Some(Limit::Time);
        }
        if self.limit.is_some() || self.stop.asked() {
            return Err(SimError::Cancelled);
        }
        if let Some((_, columns)) = self.tables.last_mut() {
            columns.iter_mut().zip(row).for_each(|(c, v)| c.push(*v));
        }
        Ok(())
    }
    fn end(&mut self) -> SimResult<()> {
        Ok(())
    }
}

struct Watcher<'a> {
    part: Arc<dyn Fn(f64) + Send + Sync>,
    stop: &'a Stop,
    cancel: CancelToken,
    warnings: Vec<SimWarning>,
    log: Vec<String>,
}

impl Observer for Watcher<'_> {
    fn progress(&mut self, progress: &ohmic_results::Progress) {
        if self.stop.asked() {
            self.cancel.cancel();
        }
        match progress {
            ohmic_results::Progress::Fraction(f) => (self.part)(*f),
            ohmic_results::Progress::Fallback(what) => self.log.push(format!("Trying again with {what}")),
            // From `$display` in Verilog.
            ohmic_results::Progress::Text(t) => self.log.extend(t.lines().map(String::from)),
            _ => {}
        }
    }
    fn warning(&mut self, warning: &SimWarning) {
        if !self.warnings.contains(warning) {
            self.warnings.push(warning.clone());
        }
    }
}

/// What Ohmic says about a circuit that it has read, for the log and for people. `from` is what
/// [`text`] gives.
pub(super) fn found(loaded: &ohmic_session::Loaded, from: &[Option<usize>], run: &Run) -> (Vec<String>, Vec<Problem>) {
    let mut log: Vec<String> = Vec::new();
    let mut problems: Vec<Problem> = Vec::new();
    for d in &loaded.diagnostics {
        // Not every model has every quantity, and options for other simulators do no harm.
        if matches!(d.code, "W0704" | "W0703") {
            continue;
        }
        let source = loaded.sources.get(d.span.source.0 as usize);
        let at = source.map(|s| d.span.line_column(&s.text).0);
        let own = d.span.source.0 == 0;
        let line = at.filter(|_| own).and_then(|n| run.deck.lines.get((*from.get(n - 1)?)?));
        let file = source.filter(|_| !own).map(|s| (s.path.as_path(), at.unwrap_or(1)));
        log.push(match file {
            Some((f, n)) => format!("{}:{n}: {d}", f.display()),
            None => d.to_string(),
        });
        problems.push(explain::ohmic(d, line, file, run));
    }
    (log, problems)
}

fn one(run: &Run, root: &Path, context: &LoadContext, currents: bool, stop: &Stop, part: Arc<dyn Fn(f64) + Send + Sync>) -> Outcome {
    let cancel = CancelToken::default();
    // Between two rows can be much work, and nobody else looks whether to stop.
    #[cfg(not(target_family = "wasm"))]
    let _guard = Guard::new(stop.clone(), cancel.clone());
    let (text, from) = text(run, currents);
    let context = LoadContext { cancel: cancel.clone(), ..context.clone() };
    let (session, loaded) = Session::parse_in(root.join("circuit.cir"), text, &[], context);
    let (mut log, mut problems) = found(&loaded, &from, run);
    let Some(mut session) = session else {
        return (log, Vec::new(), problems);
    };
    let mut keeper = Keeper { tables: Vec::new(), size: 0, stop, begun: Instant::now(), limit: None };
    let mut watcher = Watcher { part, stop, cancel: cancel.clone(), warnings: Vec::new(), log: Vec::new() };
    let mut failed = None;
    for analysis in session.analyses().to_vec() {
        let mut run = ohmic_results::Run { sink: &mut keeper, observer: &mut watcher, cancel: &cancel };
        failed = failed.or(session.run(&analysis, &mut run).err());
    }
    log.extend(watcher.log);
    for w in &watcher.warnings {
        log.push(format!("warning: {w}"));
        problems.push(explain::ohmic_warning(w, &run.deck.lines, run.line));
    }
    let limit = keeper.limit;
    let plots = keeper.tables.into_iter().filter(|(_, c)| c.first().is_some_and(|c| !c.is_empty())).flat_map(|(info, columns)| convert(&info, columns, run)).collect();
    if let Some(e) = failed.filter(|_| !stop.asked()) {
        log.push(format!("error: {e}"));
        problems.push(match limit {
            Some(Limit::Memory) => Problem::error(TOO_MUCH).at(run.line),
            Some(Limit::Time) => Problem::error(TOO_LONG).at(run.line),
            None => explain::ohmic_error(&e, &run.deck.lines, run.line),
        });
    }
    (log, plots, problems)
}

/// Passes a wish to stop on to Ohmic for as long as it lives.
#[cfg(not(target_family = "wasm"))]
struct Guard {
    over: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_family = "wasm"))]
impl Guard {
    fn new(stop: Stop, cancel: CancelToken) -> Self {
        let over = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let seen = over.clone();
        let thread = std::thread::spawn(move || {
            let mut done = seen.0.lock().unwrap_or_else(|e| e.into_inner());
            while !*done {
                if stop.asked() {
                    return cancel.cancel();
                }
                done = seen.1.wait_timeout(done, Duration::from_millis(20)).unwrap_or_else(|e| e.into_inner()).0;
            }
        });
        Self { over, thread: Some(thread) }
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for Guard {
    fn drop(&mut self) {
        *self.over.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.over.1.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub(super) fn convert(info: &TableInfo, columns: Vec<Vec<f64>>, run: &Run) -> Vec<Plot> {
    let kind = match (&run.analysis, info.has_scale()) {
        (Analysis::Op, _) => PlotKind::Op,
        (Analysis::Dc(_), _) => PlotKind::Dc,
        (Analysis::Ac { .. }, _) => PlotKind::Ac,
        (Analysis::Tran { .. }, _) => PlotKind::Tran,
        (Analysis::Noise { .. }, true) => PlotKind::Noise,
        (Analysis::Noise { .. }, false) => PlotKind::NoiseTotal,
        (Analysis::Tf { .. }, _) => PlotKind::Tf,
    };
    // The noise of a circuit that a current drives is a current at the input.
    let input = matches!(&run.analysis, Analysis::Noise { input, .. } if input.starts_with(['i', 'I']));
    let mut columns = columns.into_iter();
    let mut vectors: Vec<Vector> = Vec::with_capacity(info.variables.len());
    let mut seen = HashSet::new();
    let levels = if info.variables.iter().any(|v| v.quantity == Quantity::Logic) { levels(&run.deck.lines) } else { HashMap::new() };
    for (i, v) in info.variables.iter().enumerate() {
        let mut first = columns.next().unwrap_or_default();
        // A net that only digital modules touch has a level from 0 to 1. The same net with a
        // resistor on it has volts, and nobody should have to know which one it is.
        let level = Some(&v.name).filter(|_| v.quantity == Quantity::Logic).and_then(|n| levels.get(n.strip_prefix("v(")?.strip_suffix(')')?.rsplit('.').next()?));
        if let Some((low, high)) = level {
            first.iter_mut().for_each(|v| *v = low + *v * (high - low));
        }
        let data = if !info.complex {
            Data::Real(first)
        } else {
            let imaginary = columns.next().unwrap_or_default();
            // Frequencies have no imaginary part.
            if i == 0 { Data::Real(first) } else { Data::Complex(first.into_iter().zip(imaginary).map(|(a, b)| [a, b]).collect()) }
        };
        let name = if kind == PlotKind::Tf {
            let n = v.name.as_str();
            if n.contains("input_imp") { "input_resistance".into() } else if n.contains("output_imp") { "output_resistance".into() } else { "gain".into() }
        } else {
            tidy(&v.name)
        };
        let unit = match v.quantity {
            Quantity::NoiseDensity => if input && name.starts_with("inoise") { "A/√Hz" } else { "V/√Hz" },
            _ if name.ends_with("resistance") => "Ω",
            Quantity::Other => unit(&name),
            _ if level.is_some() => "V",
            q => q.unit(),
        };
        // Ohmic keeps the value of an outer sweep in a column of its own.
        // Neither do its bridges between digital and analog mean anything to others.
        let inside = ["$atod", "$dtoa", "$v_"].iter().any(|w| name.contains(w));
        if !name.starts_with("sweep(") && !inside && seen.insert(name.clone()) {
            vectors.push(Vector { name, unit: unit.into(), data });
        }
    }
    let axis = info.has_scale().then(|| vectors.remove(0));
    flows(&mut vectors, axis.as_ref().filter(|_| kind == PlotKind::Tran));
    let whole = Plot { kind, title: run.analysis.to_string(), step: run.step.clone(), axis, vectors };
    match &run.analysis {
        Analysis::Dc(sweeps) => runs::split(whole, sweeps),
        _ => vec![whole],
    }
}

/// The voltages of a zero and a one on the nets of digital modules, by the names of the nets.
fn levels(lines: &[Line]) -> HashMap<String, (f64, f64)> {
    let models: HashMap<String, (f64, f64)> = lines
        .iter()
        .filter_map(|l| {
            let m = super::parse::model(&l.text)?;
            let volts = |name: &str, usual: f64| m.params.iter().find(|p| p.0.eq_ignore_ascii_case(name)).and_then(|p| super::value::parse(&p.1)).unwrap_or(usual);
            Some((m.name.to_lowercase(), (volts("vlow", 0.), volts("vhigh", 5.))))
        })
        .collect();
    let mut out = HashMap::new();
    for l in lines.iter().filter(|l| l.text.starts_with(['n', 'N'])) {
        let words: Vec<String> = l.text.split_whitespace().skip(1).map(str::to_lowercase).collect();
        // The last word that is a model. Without one, the name of the module stands there.
        let end = words.iter().rposition(|w| models.contains_key(w));
        let volts = end.map_or((0., 5.), |e| models[&words[e]]);
        for net in &words[..end.unwrap_or(words.len())] {
            out.entry(net.clone()).or_insert(volts);
        }
    }
    out
}

/// `i(x1.v1)` as `i(v.x1.v1)`, the way SPICE names parts inside subcircuits.
fn tidy(name: &str) -> String {
    let inside = name.strip_prefix("i(").and_then(|n| n.strip_suffix(')'));
    match inside.and_then(|n| Some((n, n.rsplit_once('.')?.1.chars().next()?))) {
        Some((n, letter)) => format!("i({letter}.{n})"),
        None => name.into(),
    }
}

/// The unit of a quantity such as `@q1[ic]`.
fn unit(name: &str) -> &'static str {
    let what = name.strip_suffix(']').and_then(|n| n.rsplit_once('[')).map_or("", |(_, w)| w);
    match what.as_bytes().first() {
        Some(b'i') => "A",
        Some(b'v') => "V",
        Some(b'p') => "W",
        Some(b'g') => "S",
        _ => "",
    }
}

/// Puts the current of a capacitor where its charge is. Over a step in time it is what the
/// charge changed by. At rest there is none.
fn flows(vectors: &mut [Vector], time: Option<&Vector>) {
    for v in vectors.iter_mut().filter(|v| v.name.starts_with("@c") && v.name.ends_with("[q]")) {
        let Data::Real(charge) = &v.data else { continue };
        let time = time.and_then(|t| if let Data::Real(t) = &t.data { Some(t) } else { None });
        let mut now = 0.;
        let current = (0..charge.len())
            .map(|i| {
                if let Some(t) = time.filter(|_| i > 0) {
                    let step = t[i] - t[i - 1];
                    // At a jump there are two rows for one moment.
                    if step > 0. {
                        now = (charge[i] - charge[i - 1]) / step;
                    }
                }
                now
            })
            .collect::<Vec<_>>();
        (v.name, v.unit, v.data) = (v.name.replace("[q]", "[i]"), "A".into(), Data::Real(current));
    }
}

/// For the explanations: the line of a part or net that Ohmic names in small letters.
pub(super) fn line_of<'a>(lines: &'a [Line], name: &str) -> Option<&'a Line> {
    let own = name.split('#').next().unwrap_or(name).split('.').next().unwrap_or(name);
    lines.iter().find(|l| l.text.split_whitespace().next().is_some_and(|n| n.eq_ignore_ascii_case(own)))
}

#[cfg(test)]
#[path = "ohmic_tests.rs"]
mod tests;
