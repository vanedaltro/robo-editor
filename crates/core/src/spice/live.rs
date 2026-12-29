//! A circuit that goes on for as long as somebody asks: it runs in Ohmic beside a program,
//! which drives some of its nets and reads the voltages of others.
//!
//! Ohmic asks each device for the next moment that it must not step over. Here the pins are such
//! a device, and it answers only when the program has come that far. So the simulator waits for
//! the program without knowing of it, and the other way round.

use super::ohmic::{self, Files};
use super::runs::{self, Run};
use super::{Analysis, Data, Job, Plot, PlotKind, Problem, Results, Vector, explain};
use crate::disk;
use ohmic_base::{CancelToken, MatrixSlot, SimError, SimResult, SimWarning, Unknown};
use ohmic_device::{AnalysisSpec, Batch, DeviceModel, EvalContext, Stamps};
use ohmic_results::{Observer, ResultSink, TableInfo};
use ohmic_session::{LoadContext, Session};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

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
const PATIENCE: Duration = Duration::from_secs(3);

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

#[derive(Default)]
struct State {
    /// How far the circuit may go, and how far it has come.
    until: f64,
    reached: Option<f64>,
    /// For each source where it is at which time, in order. It moves evenly in between.
    knots: Vec<Vec<(f64, Source)>>,
    info: Option<TableInfo>,
    rows: Vec<Vec<f64>>,
    /// It does not go on, because of these.
    over: Option<Vec<Problem>>,
    warnings: Vec<SimWarning>,
    said: Vec<String>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    turned: Condvar,
    cancel: CancelToken,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shared")
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// One source inside of Ohmic's circuit.
#[derive(Clone, Debug)]
struct Socket {
    name: String,
    number: usize,
    node: Unknown,
    own: MatrixSlot,
    shared: Arc<Shared>,
}

fn at(knots: &[(f64, Source)], time: f64) -> Source {
    let next = knots.partition_point(|k| k.0 <= time);
    match (next.checked_sub(1).and_then(|i| knots.get(i)), knots.get(next)) {
        (Some((t0, a)), Some((t1, b))) => {
            let part = (time - t0) / (t1 - t0);
            let mix = |a: f64, b: f64| a + (b - a) * part;
            Source { volts: mix(a.volts, b.volts), siemens: mix(a.siemens, b.siemens) }
        }
        (Some((_, one)), None) | (None, Some((_, one))) => *one,
        (None, None) => Source { volts: 0., siemens: 0. },
    }
}

impl DeviceModel for Socket {
    fn name(&self) -> &str {
        &self.name
    }
    // It is linear at every moment, but Ohmic would then take its conductance for constant, and
    // an input that becomes an output changes it.
    fn is_linear(&self) -> bool {
        false
    }
    fn eval(&self, cx: &EvalContext<'_>, out: &mut Stamps<'_>) {
        let s = at(&self.shared.lock().knots[self.number], if cx.transient { cx.time } else { 0. });
        let amps = s.siemens * (cx.at(self.node) - s.volts * cx.source_scale);
        out.add_f(self.node, amps);
        out.add_f(Unknown::GROUND, -amps);
        out.add_g(self.own, s.siemens);
    }
    /// Waits here until the program has come further than `time`.
    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        let mut state = self.shared.lock();
        loop {
            if let Some(k) = state.knots[self.number].iter().find(|k| k.0 > time && k.0 < state.until) {
                return Some(k.0);
            }
            if state.until > time {
                return Some(state.until);
            }
            // The simulator looks at this right after.
            if self.shared.cancel.check().is_err() {
                return Some(f64::INFINITY);
            }
            if state.reached != Some(state.until) {
                state.reached = Some(state.until);
                self.shared.turned.notify_all();
            }
            state = self.shared.turned.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct Sink(Arc<Shared>);

impl ResultSink for Sink {
    fn begin(&mut self, info: &TableInfo) -> SimResult<()> {
        self.0.lock().info = Some(info.clone());
        Ok(())
    }
    fn row(&mut self, row: &[f64]) -> SimResult<()> {
        self.0.cancel.check()?;
        self.0.lock().rows.push(row.to_vec());
        Ok(())
    }
    fn end(&mut self) -> SimResult<()> {
        Ok(())
    }
}

impl Observer for Sink {
    fn progress(&mut self, progress: &ohmic_results::Progress) {
        if let ohmic_results::Progress::Text(t) = progress {
            let mut state = self.0.lock();
            // A module that never stops talking must not fill the memory.
            if state.said.len() < 1000 {
                state.said.extend(t.lines().map(String::from));
            }
        }
    }
    fn warning(&mut self, warning: &SimWarning) {
        let mut state = self.0.lock();
        if !state.warnings.contains(warning) {
            state.warnings.push(warning.clone());
        }
    }
}

/// A circuit that runs on a thread of its own and stands still between two calls of
/// [`Live::advance`]. Dropping it ends it.
pub struct Live {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    run: Arc<Run>,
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

/// The name of what holds the place of a source in the netlist.
fn place(number: usize) -> String {
    format!("rsolder_outside_{}", number + 1)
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
        let run = Arc::new(Run { analysis, line: None, step: Vec::new(), deck });
        let shared = Arc::new(Shared::default());
        shared.lock().knots = outside.iter().map(|o| vec![(0., o.source)]).collect();

        let root = disk::canonicalize(&job.folder).unwrap_or_else(|_| job.folder.clone());
        let files = Arc::new(Files::new(root.clone(), job.trust));
        let context = LoadContext { files: files.clone(), cancel: shared.cancel.clone(), ..LoadContext::default() };
        let (mut text, from) = ohmic::text(&run, false);
        let end = text.rfind(".end").unwrap_or(text.len());
        text.truncate(end);
        for (i, o) in outside.iter().enumerate() {
            text.push_str(&format!("{} {} 0 1e12\n", place(i), o.net));
        }
        text.push_str(".end\n");
        let (session, loaded) = Session::parse_in(root.join("circuit.cir"), text, &[], context);
        problems.extend(ohmic::found(&loaded, &from, &run).1);
        problems.splice(0..0, files.refused());
        let Some(session) = session else { return Err(problems) };
        let mut circuit = session.deck().circuit.clone();
        let nodes = &circuit.topology;
        let mut sockets = Vec::new();
        for (number, o) in outside.iter().enumerate() {
            let node = nodes.unknowns.iter().position(|u| u.name.eq_ignore_ascii_case(&o.net)).map(|i| Unknown(i as u32));
            let own = node.and_then(|n| nodes.entries.iter().position(|e| *e == (n, n))).map(|i| MatrixSlot(i as u32));
            let (Some(node), Some(own)) = (node, own) else {
                problems.push(Problem::error(format!("The net {} is not in the circuit", o.net)));
                return Err(problems);
            };
            sockets.push(Socket { name: place(number), number, node, own, shared: shared.clone() });
        }
        circuit.batches.push(Box::new(Batch(sockets)));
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

        let thread = std::thread::spawn({
            let (shared, run) = (shared.clone(), run.clone());
            move || {
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let (mut sink, mut observer) = (Sink(shared.clone()), Sink(shared.clone()));
                    let mut one = ohmic_results::Run { sink: &mut sink, observer: &mut observer, cancel: &shared.cancel };
                    ohmic_engine::run(&mut circuit, &spec, &mut one)
                }));
                let why = match done {
                    Ok(Ok(())) => vec![Problem::error("The circuit has run for ten hours, which is the most it can. Start the program again")],
                    Ok(Err(SimError::Cancelled)) => Vec::new(),
                    Ok(Err(e)) => vec![explain::ohmic_error(&e, &run.deck.lines, None)],
                    Err(_) => vec![Problem::error("The simulator ohmic failed, which is a mistake in it")],
                };
                shared.lock().over = Some(why);
                shared.turned.notify_all();
            }
        });
        let mut live = Self { shared, thread: Some(thread), run, columns: Vec::new(), info: nothing(), kept: VecDeque::new(), time: 0., problems, over: false };
        live.wait(BEGIN).map_err(|mut why| {
            why.append(&mut live.problems);
            why
        })?;
        let info = live.shared.lock().info.clone().unwrap_or_else(nothing);
        let column = |net: &str| info.variables.iter().position(|v| v.name.eq_ignore_ascii_case(&format!("v({net})")));
        live.columns = outside.iter().map(|o| column(&o.net).unwrap_or(0)).collect();
        live.info = info;
        live.take();
        Ok(live)
    }

    /// Until the circuit has come as far as it may.
    fn wait(&mut self, patience: Duration) -> Result<(), Vec<Problem>> {
        let begun = Instant::now();
        let mut state = self.shared.lock();
        loop {
            if let Some(why) = state.over.take() {
                self.over = true;
                return Err(why);
            }
            if state.reached == Some(state.until) {
                return Ok(());
            }
            let Some(left) = patience.checked_sub(begun.elapsed()).filter(|l| !l.is_zero()) else {
                self.shared.cancel.cancel();
                self.over = true;
                return Err(vec![Problem::error("The circuit is too much work to run beside a program. Make its clocks slower, or simulate it alone")]);
            };
            state = self.shared.turned.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Lets `dt` seconds pass. The sources change at these seconds after now, in order.
    /// An error is the end: nothing can go on after it.
    pub fn advance(&mut self, changes: &[(f64, usize, Source)], dt: f64) -> Result<Stretch, Vec<Problem>> {
        if self.over {
            return Err(Vec::new());
        }
        let (start, until) = (self.time, self.time + dt.max(1e-6));
        {
            let mut state = self.shared.lock();
            for (number, knots) in state.knots.iter_mut().enumerate() {
                // Those before now are done, except for the one that lasts.
                let done = knots.partition_point(|k| k.0 <= start).saturating_sub(1);
                knots.drain(..done);
                for (after, _, to) in changes.iter().filter(|c| c.1 == number) {
                    let last = knots.last().map_or(0., |k| k.0);
                    let when = (start + after.clamp(0., dt)).max(last + EDGE / 10.);
                    let before = knots.last().map_or(*to, |k| k.1);
                    if before != *to {
                        knots.extend([(when, before), (when + EDGE, *to)]);
                    }
                }
            }
            (state.until, state.reached) = (until, None);
        }
        self.shared.turned.notify_all();
        self.time = until;
        let done = self.wait(PATIENCE);
        let before = self.volts();
        let rows = self.take();
        done.map(|()| Stretch {
            times: std::iter::once(start).chain(rows.iter().map(|r| r[0])).collect(),
            volts: self.columns.iter().zip(before).map(|(c, v)| std::iter::once(v).chain(rows.iter().map(|r| r[*c])).collect()).collect(),
        })
    }

    /// Keeps the new rows, and returns them.
    fn take(&mut self) -> Vec<Vec<f64>> {
        let rows = std::mem::take(&mut self.shared.lock().rows);
        self.kept.extend(rows.iter().cloned());
        let most = KEPT.min(MOST / self.info.row_len().max(1));
        self.kept.drain(..self.kept.len().saturating_sub(most));
        rows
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
        let state = self.shared.lock();
        self.problems.iter().cloned().chain(state.warnings.iter().map(|w| explain::ohmic_warning(w, &self.run.deck.lines, None))).collect()
    }

    /// What modules have printed since the last call.
    pub fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.shared.lock().said)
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
        matches!(&plot.axis.as_ref()?.data, Data::Real(t) if !t.is_empty()).then_some(plot)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        {
            // Under the lock, or it could begin to wait right after this.
            let _state = self.shared.lock();
            self.shared.cancel.cancel();
        }
        self.shared.turned.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
