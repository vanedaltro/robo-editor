//! A circuit that goes on for as long as somebody asks: it runs in Ohmic beside a program,
//! which drives some of its nets and reads the voltages of others.
//!
//! They take turns on one thread, so that it works in a browser too: the program says what its
//! pins did in the next few milliseconds, and the circuit goes on for exactly that long.

use super::ohmic::{self, Files};
use super::runs::{self, Run};
use super::{Analysis, Data, Job, Plot, PlotKind, Problem, Results, Vector, explain};
use crate::disk;
use crate::clock::Instant;
use ohmic_base::{CancelToken, SimError, SimResult, SimWarning};
use ohmic_device::AnalysisSpec;
use ohmic_results::{Observer, ResultSink, TableInfo};
use ohmic_session::{AfterStep, LoadContext, PausedTransient, Pauses, Session};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

/// A pin does not change at once, but within these seconds.
pub const EDGE: f64 = 10e-9;
/// Longer than anybody works at one go, and short enough for steps of a nanosecond.
const LONGEST: f64 = 36_000.;
/// The longest step in seconds, unless `.tran` asks for shorter ones.
const STEP: f64 = 1e-3;
/// Steps in each period of a sine.
const POINTS: f64 = 32.;
/// Rows that are kept to look at.
const KEPT: usize = 20_000;
/// Numbers that are kept: 64 MB.
const MOST: usize = 8 << 20;
/// For the first solution, with modules to compile, and for each step after it.
const BEGIN: Duration = Duration::from_secs(20);
/// A page stands still while it computes.
/// Seconds before anything outside may change.
const FIRST: f64 = 1e-6;
const PATIENCE: Duration = Duration::from_secs(if cfg!(target_family = "wasm") { 1 } else { 3 });
const TOO_MUCH: &str = "The circuit is too much work to run beside a program. Make its clocks slower, or simulate it alone";

/// What a pin does to its net: volts behind a conductance in siemens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub volts: f64,
    pub siemens: f64,
}

/// A net with something outside of the circuit on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Outside {
    pub net: String,
    pub source: Source,
}

/// The voltages over the time of one step, from its start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stretch {
    /// Seconds since the circuit began.
    pub times: Vec<f64>,
    /// For each [`Outside`], in their order.
    pub volts: Vec<Vec<f64>>,
}

/// Takes what Ohmic computes and says.
#[derive(Default)]
struct Sink {
    info: Option<TableInfo>,
    rows: Vec<Vec<f64>>,
}

impl ResultSink for Sink {
    fn begin(&mut self, info: &TableInfo) -> SimResult<()> {
        self.info = Some(info.clone());
        Ok(())
    }
    fn row(&mut self, row: &[f64]) -> SimResult<()> {
        self.rows.push(row.to_vec());
        Ok(())
    }
    fn end(&mut self) -> SimResult<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Heard {
    warnings: Vec<SimWarning>,
    said: Vec<String>,
}

impl Observer for Heard {
    fn progress(&mut self, progress: &ohmic_results::Progress) {
        // A module that never stops talking must not fill the memory.
        if let ohmic_results::Progress::Text(t) = progress && self.said.len() < 1000 {
            self.said.extend(t.lines().map(String::from));
        }
    }
    fn warning(&mut self, warning: &SimWarning) {
        if !self.warnings.contains(warning) {
            self.warnings.push(warning.clone());
        }
    }
}

/// Cancels work that takes too long even between two steps, where nothing else looks at the
/// clock. A browser has no second thread for it.
#[derive(Default)]
struct Guard {
    cancel: CancelToken,
    #[cfg(not(target_family = "wasm"))]
    end: Arc<std::sync::Mutex<Option<Instant>>>,
}

#[cfg(not(target_family = "wasm"))]
impl Guard {
    fn new() -> Self {
        let guard = Self::default();
        let (cancel, end) = (guard.cancel.clone(), Arc::downgrade(&guard.end));
        std::thread::spawn(move || {
            // It ends with the circuit.
            while let Some(end) = end.upgrade() {
                if end.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|e| Instant::now() > e) {
                    return cancel.cancel();
                }
                drop(end);
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        guard
    }
    fn set(&self, patience: Option<Duration>) {
        *self.end.lock().unwrap_or_else(|e| e.into_inner()) = patience.map(|p| Instant::now() + p);
    }
}

#[cfg(target_family = "wasm")]
impl Guard {
    fn new() -> Self {
        Self::default()
    }
    fn set(&self, _: Option<Duration>) {}
}

/// A circuit that stands still between two calls of [`Live::advance`].
pub struct Live {
    session: Session,
    spec: AnalysisSpec,
    waiting: Option<PausedTransient>,
    guard: Guard,
    heard: Heard,
    run: Run,
    /// Where each source is, and when it has come there.
    now: Vec<(f64, Source)>,
    /// The column of each source's net.
    columns: Vec<usize>,
    info: TableInfo,
    /// The last rows, to look at.
    kept: VecDeque<Vec<f64>>,
    time: f64,
    /// Those that do not stop it.
    problems: Vec<Problem>,
    over: bool,
}

fn nothing() -> TableInfo {
    TableInfo { analysis: "tran", title: String::new(), complex: false, variables: Vec::new() }
}

/// In the names of the sources, which nobody should see.
const OURS: &str = "solder_outside_";

fn place(number: usize) -> String {
    format!("v{OURS}{}", number + 1)
}

impl Live {
    /// Reads the circuit and finds its voltages at rest. `job.analyses` has at most one
    /// `.tran`, for its longest step and whether it starts without rest.
    pub fn start(job: &Job, outside: &[Outside]) -> Result<Self, Vec<Problem>> {
        let given = job.analyses.iter().find_map(|a| if let Analysis::Tran { .. } = a { Some(a.clone()) } else { None });
        let job = Job { analyses: vec![Analysis::Op], currents: false, ..job.clone() };
        let ready = runs::prepare(&job);
        if ready.results.failed() {
            return Err(ready.results.problems);
        }
        let mut problems = ready.results.problems;
        let deck = Arc::new(ready.deck);
        let stop = super::value::format(LONGEST);
        let own = super::value::format(STEP);
        let analysis = match given {
            Some(Analysis::Tran { max, uic, .. }) => {
                let longest = max.as_deref().and_then(super::value::parse).filter(|n| *n > 0. && *n < STEP).map_or(own, super::value::format);
                Analysis::Tran { step: longest.clone(), stop, start: None, max: Some(longest), uic }
            }
            _ => Analysis::Tran { step: own.clone(), stop, start: None, max: Some(own), uic: false },
        };
        let run = Run { analysis, line: None, step: Vec::new(), deck };
        let guard = Guard::new();
        guard.set(Some(BEGIN));

        let root = disk::canonicalize(&job.folder).unwrap_or_else(|_| job.folder.clone());
        let files = Arc::new(Files::new(root.clone(), &job));
        let context = LoadContext { files: files.clone(), cancel: guard.cancel.clone(), ..LoadContext::default() };
        let (mut text, from) = ohmic::text(&run, false);
        let end = text.rfind(".end").unwrap_or(text.len());
        text.truncate(end);
        for (i, o) in outside.iter().enumerate() {
            text.push_str(&format!("{} {} 0 {:e} external rser={:e}\n", place(i), o.net, o.source.volts, 1. / o.source.siemens));
        }
        text.push_str(".end\n");
        let (session, loaded) = Session::parse_in(root.join("circuit.cir"), text, &[], context);
        problems.extend(ohmic::found(&loaded, &from, &run).1);
        problems.splice(0..0, files.refused());
        if guard.cancel.check().is_err() {
            return Err(vec![Problem::error(TOO_MUCH)]);
        }
        let Some(session) = session else { return Err(problems) };
        let Some(mut spec) = session.analyses().iter().find(|a| matches!(a, AnalysisSpec::Tran { .. })).cloned() else {
            problems.push(Problem::error("The circuit cannot run in time"));
            return Err(problems);
        };
        // Without a capacitor behind it, nothing else would tell the simulator to look at a sine
        // more than once a period. Corners, as of a pulse, it finds by itself.
        let sines = session.deck().waveforms.iter().filter(|((_, shape), _)| matches!(shape.as_str(), "sin" | "sine" | "am" | "sffm"));
        let fastest = sines.flat_map(|((_, shape), n)| if shape.starts_with("si") { n.get(2..3) } else { n.get(2..) }.unwrap_or_default().iter().copied()).fold(0., f64::max);
        if let AnalysisSpec::Tran { step, max_step: Some(longest), .. } = &mut spec {
            *longest = longest.min(1. / (POINTS * fastest));
            *step = *longest;
        }

        // Ohmic does not get away from a jump in the very first moment.
        let now = outside.iter().map(|o| (FIRST, o.source)).collect();
        let mut live = Self { session, spec, waiting: None, guard, heard: Heard::default(), run, now, columns: Vec::new(), info: nothing(), kept: VecDeque::new(), time: 0., problems, over: false };
        // The first row is the circuit at rest.
        let mut sink = Sink::default();
        live.go(0., &mut sink, BEGIN).map_err(|mut why| {
            why.append(&mut live.problems);
            why
        })?;
        let info = sink.info.unwrap_or_else(nothing);
        let column = |net: &str| info.variables.iter().position(|v| v.name.eq_ignore_ascii_case(&format!("v({net})")));
        live.columns = outside.iter().map(|o| column(&o.net).unwrap_or(0)).collect();
        live.info = info;
        live.keep(&sink.rows);
        Ok(live)
    }

    /// Reads a circuit without running it, and says what is wrong. These nets stay open.
    pub fn check(job: &Job, nets: &[String]) -> Vec<Problem> {
        let job = Job { analyses: vec![Analysis::Op], currents: false, ..job.clone() };
        let ready = runs::prepare(&job);
        if ready.results.failed() {
            return ready.results.problems;
        }
        let mut problems = ready.results.problems;
        let run = Run { analysis: Analysis::Op, line: None, step: Vec::new(), deck: Arc::new(ready.deck) };
        let files = Arc::new(Files::new(job.folder.clone(), &job));
        let (mut text, from) = ohmic::text(&run, false);
        text.truncate(text.rfind(".end").unwrap_or(text.len()));
        for (i, net) in nets.iter().enumerate() {
            text.push_str(&format!("{} {net} 0 0 external rser=1e8\n", place(i)));
        }
        text.push_str(".end\n");
        let context = LoadContext { files: files.clone(), ..LoadContext::default() };
        let loaded = catch_unwind(AssertUnwindSafe(|| Session::parse_in(job.folder.join("circuit.cir"), text, &[], context).1));
        match loaded {
            Ok(loaded) => problems.extend(ohmic::found(&loaded, &from, &run).1),
            Err(_) => problems.push(Problem::error("The simulator ohmic failed, which is a mistake in it")),
        }
        problems
    }

    /// Goes on until `until`. An error is the end.
    fn go(&mut self, until: f64, sink: &mut Sink, patience: Duration) -> Result<(), Vec<Problem>> {
        if self.waiting.as_ref().is_some_and(|w| w.time() >= until) {
            return Ok(());
        }
        self.guard.set(Some(patience));
        let (begun, mut late) = (Instant::now(), false);
        let mut after_step = || {
            late = begun.elapsed() > patience;
            if late { AfterStep::Pause } else { AfterStep::GoOn }
        };
        let mut pauses = Pauses { until: Some(until), after_step: Some(&mut after_step), ..Pauses::default() };
        let mut one = ohmic_results::Run { sink, observer: &mut self.heard, cancel: &self.guard.cancel };
        let (session, spec, waiting) = (&mut self.session, &self.spec, self.waiting.take());
        // A mistake in the simulator must not take the program with it.
        let done = catch_unwind(AssertUnwindSafe(|| match waiting {
            None => session.begin_transient(spec, &mut pauses, &mut one),
            Some(w) => session.resume_transient(spec, (w, false), &mut pauses, &mut one),
        }));
        self.guard.set(None);
        let why = match done {
            _ if late => Problem::error(TOO_MUCH),
            Ok(Ok(Some(w))) => {
                self.waiting = Some(w);
                return Ok(());
            }
            Ok(Ok(None)) => Problem::error("The circuit has run for ten hours, which is the most it can. Start the program again"),
            Ok(Err(SimError::Cancelled)) => Problem::error(TOO_MUCH),
            Ok(Err(e)) => explain::ohmic_error(&e, &self.run.deck.lines, None),
            Err(_) => Problem::error("The simulator ohmic failed, which is a mistake in it"),
        };
        self.over = true;
        Err(vec![why])
    }

    /// Lets `dt` seconds pass. The sources change at these seconds after now, in order.
    /// An error is the end: nothing can go on after it.
    pub fn advance(&mut self, changes: &[(f64, usize, Source)], dt: f64) -> Result<Stretch, Vec<Problem>> {
        if self.over {
            return Err(Vec::new());
        }
        let (start, until) = (self.time, self.time + dt.max(1e-6));
        let before = self.volts();
        let mut sink = Sink::default();
        let done = self.pass(changes, (start, until), &mut sink);
        self.time = until;
        self.keep(&sink.rows);
        let rows = sink.rows;
        done.map(|()| Stretch {
            times: std::iter::once(start).chain(rows.iter().map(|r| r[0])).collect(),
            volts: self.columns.iter().zip(before).map(|(c, v)| std::iter::once(v).chain(rows.iter().map(|r| r[*c])).collect()).collect(),
        })
    }

    fn pass(&mut self, changes: &[(f64, usize, Source)], (start, until): (f64, f64), sink: &mut Sink) -> Result<(), Vec<Problem>> {
        let mut changes = changes.to_vec();
        changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut points: Vec<Vec<(f64, f64)>> = vec![Vec::new(); self.now.len()];
        for (after, number, to) in changes {
            let Some((since, from)) = self.now.get(number).copied().filter(|n| n.1 != to) else { continue };
            let when = (start + after.max(0.)).min(until).max(since + EDGE / 10.);
            // The volts can change while the circuit runs, but the resistance only between two runs.
            if from.siemens != to.siemens {
                self.tell(&mut points)?;
                self.go(when.min(until), sink, PATIENCE)?;
                self.session.set_resistance(&place(number), 1. / to.siemens).map_err(|e| self.refused(&e))?;
            }
            points[number].extend([(when, from.volts), (when + EDGE, to.volts)]);
            self.now[number] = (when + EDGE, to);
        }
        self.tell(&mut points)?;
        self.go(until, sink, PATIENCE)
    }

    /// Tells Ohmic where the sources go, and forgets it.
    fn tell(&mut self, points: &mut [Vec<(f64, f64)>]) -> Result<(), Vec<Problem>> {
        for (number, list) in points.iter_mut().enumerate().filter(|(_, l)| !l.is_empty()) {
            self.session.drive(&place(number), list).map_err(|e| self.refused(&e))?;
            list.clear();
        }
        Ok(())
    }

    fn refused(&mut self, e: &SimError) -> Vec<Problem> {
        self.over = true;
        vec![explain::ohmic_error(e, &self.run.deck.lines, None)]
    }

    fn keep(&mut self, rows: &[Vec<f64>]) {
        self.kept.extend(rows.iter().cloned());
        let most = KEPT.min(MOST / self.info.row_len().max(1));
        self.kept.drain(..self.kept.len().saturating_sub(most));
    }

    /// Seconds since it began.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The voltages of each source's net now.
    pub fn volts(&self) -> Vec<f64> {
        self.columns.iter().map(|c| self.kept.back().map_or(0., |r| r[*c])).collect()
    }

    /// What was left out or looks wrong, although the circuit runs.
    pub fn problems(&self) -> Vec<Problem> {
        self.problems.iter().cloned().chain(self.heard.warnings.iter().map(|w| explain::ohmic_warning(w, &self.run.deck.lines, None))).collect()
    }

    /// What modules have printed since the last call.
    pub fn said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.heard.said)
    }

    /// What a run of its own would give: all voltages now, and over the last `seconds`, which
    /// are counted backwards from now. Less if there is more in them than is kept.
    pub fn results(&self, seconds: f64) -> Results {
        let now = self.plot(0.).map(|p| Plot { kind: PlotKind::Op, axis: None, vectors: p.vectors.into_iter().map(|v| Vector { data: Data::Real(v.data.real(v.data.len().saturating_sub(1)).into_iter().collect()), ..v }).collect(), ..p });
        let (since, span) = (self.time - seconds, self.plot(seconds));
        let span = span.map(|mut p| {
            if let Some(Vector { data: Data::Real(t), .. }) = &mut p.axis {
                t.iter_mut().for_each(|t| *t -= self.time);
                // It begins at the same place each time, so that a picture of it stands still.
                if let [a, b, ..] = t[..] && a < -seconds && b > -seconds {
                    let part = (-seconds - a) / (b - a);
                    t[0] = since - self.time;
                    for v in &mut p.vectors {
                        if let Data::Real(d) = &mut v.data {
                            d[0] += (d[1] - d[0]) * part;
                        }
                    }
                }
            }
            p
        });
        Results { plots: now.into_iter().chain(span).collect(), problems: self.problems(), log: String::new() }
    }

    fn plot(&self, seconds: f64) -> Option<Plot> {
        let first = self.kept.partition_point(|r| r[0] <= self.time - seconds + 1e-12).saturating_sub(1);
        let mut columns: Vec<Vec<f64>> = vec![Vec::with_capacity(self.kept.len() - first.min(self.kept.len())); self.info.row_len()];
        for row in self.kept.iter().skip(first) {
            columns.iter_mut().zip(row).for_each(|(c, v)| c.push(*v));
        }
        let mut plot = ohmic::convert(&self.info, columns, &self.run).into_iter().next()?;
        plot.title = "Beside the program".into();
        plot.vectors.retain(|v| !v.name.contains(OURS));
        matches!(&plot.axis.as_ref()?.data, Data::Real(t) if !t.is_empty()).then_some(plot)
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
