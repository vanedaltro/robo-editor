//! What every simulator does with a job: which analyses run with which stepped values, and
//! how their results are named.

use super::analysis::Sweep;
use super::deck::{self, Deck};
use super::{Analysis, Data, Failure, Job, Plot, Problem, Progress, Results, Vector, value};
use super::Stop;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

/// One analysis with one set of stepped values.
pub(super) struct Run {
    pub analysis: Analysis,
    pub line: Option<usize>,
    pub step: Vec<(String, f64)>,
    pub deck: Arc<Deck>,
}

impl Run {
    pub fn title(&self) -> String {
        let steps: String = self.step.iter().map(|(n, v)| format!(", {n} = {}", value::format(*v))).collect();
        format!("{}{steps}", self.analysis)
    }
}

/// What one [`Run`] gives: the log, the plots and what went wrong.
pub(super) type Outcome = (Vec<String>, Vec<Plot>, Vec<Problem>);
type Steps = Vec<(super::Step, Option<usize>)>;

/// A job that was read. Nothing can run when the results have failed already.
pub(super) struct Prepared {
    pub deck: Deck,
    pub results: Results,
    analyses: Vec<(Analysis, Option<usize>)>,
    steps: Steps,
}

pub(super) fn prepare(job: &Job) -> Prepared {
    let mut deck = deck::prepare_with(&job.text, &job.folder, job.trust, &job.inside);
    let mut results = Results { problems: std::mem::take(&mut deck.problems), ..Results::default() };
    let analyses: Vec<(Analysis, Option<usize>)> =
        if job.analyses.is_empty() { deck.analyses.clone() } else { job.analyses.iter().map(|a| (a.clone(), deck.analyses.iter().find(|(b, _)| a == b).and_then(|b| b.1))).collect() };
    if analyses.is_empty() {
        results.problems.push(Problem::error("There is nothing to compute. Add an analysis, such as .tran 1u 10m or .op"));
    }
    // A simulator would only say that the matrix is singular, or crash.
    if deck.elements().next().is_none() {
        results.problems.push(Problem::error("The circuit is empty. Add parts to it"));
    }
    let steps = if job.steps.is_empty() { deck.steps.clone() } else { job.steps.iter().map(|s| (s.clone(), None)).collect() };
    Prepared { deck, results, analyses, steps }
}

impl Prepared {
    /// Does all runs with `one`, several at the same time where there are threads. It gets the
    /// number of the run and a place to say how much of it is done.
    pub fn run(self, progress: &(dyn Fn(Progress) + Sync), stop: &Stop, one: impl Fn(usize, &Run, Arc<dyn Fn(f64) + Send + Sync>) -> Outcome + Sync) -> Result<Results, Failure> {
        let Prepared { deck, mut results, analyses, steps } = self;
        let runs = match plan(deck, &analyses, &steps) {
            Ok(r) => r,
            Err(p) => {
                results.problems.push(p);
                return Ok(results);
            }
        };
        let done: Vec<Mutex<Option<Outcome>>> = runs.iter().map(|_| Mutex::new(None)).collect();
        if cfg!(target_family = "wasm") {
            for (i, run) in runs.iter().enumerate() {
                *done[i].lock().unwrap() = Some(one(i, run, Arc::new(|_| {})));
                progress(Progress { done: (i + 1) as f64 / runs.len() as f64, what: run.title() });
            }
        } else {
            in_threads(&runs, &done, progress, stop, &one);
        }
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

fn in_threads(runs: &[Run], done: &[Mutex<Option<Outcome>>], progress: &(dyn Fn(Progress) + Sync), stop: &Stop, one: &(impl Fn(usize, &Run, Arc<dyn Fn(f64) + Send + Sync>) -> Outcome + Sync)) {
    let (tx, rx) = mpsc::channel::<(usize, f64)>();
    let next = AtomicUsize::new(0);
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4).min(runs.len());
    std::thread::scope(|s| {
        for _ in 0..jobs {
            let (tx, next) = (tx.clone(), &next);
            s.spawn(move || {
                while !stop.asked() {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(run) = runs.get(i) else { break };
                    let part = tx.clone();
                    *done[i].lock().unwrap() = Some(one(i, run, Arc::new(move |at: f64| {
                        let _ = part.send((i, at.clamp(0., 0.99)));
                    })));
                    let _ = tx.send((i, 1.));
                }
            });
        }
        drop(tx);
        let mut parts = vec![0f64; runs.len()];
        for (i, at) in rx {
            parts[i] = at.max(parts[i]);
            progress(Progress { done: parts.iter().sum::<f64>() / parts.len() as f64, what: runs[i].title() });
        }
    });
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

/// A sweep inside a sweep comes as one long plot. One for each value of the outer source is
/// what people want to see.
pub(super) fn split(mut whole: Plot, sweeps: &[Sweep]) -> Vec<Plot> {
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

