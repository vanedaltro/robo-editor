//! Which runs to do, what came of them, and which settings to try next.

use super::judge::Outcome;
use super::run::{Bench, Order};
use super::{Goal, Suite, Test, weak};
use crate::mishap::Mishap;
use crate::tune::Param;
use std::borrow::Cow;

/// One setting of the values, and how it did.
#[derive(Clone, Debug, PartialEq)]
pub struct Try {
    pub values: Vec<f64>,
    /// In the order of tests and starts. Empty until it was tried.
    pub outcomes: Vec<(Order, Outcome)>,
    /// How far it is from passing every test.
    pub shortfall: f64,
    /// The goal, on average over all runs. Nothing if one of them could not measure it.
    pub goal: Option<f64>,
    /// What fails while it runs, when the search is for weak spots.
    pub mishap: Option<Mishap>,
}

impl Try {
    fn new(values: Vec<f64>) -> Self {
        Self { values, outcomes: Vec::new(), shortfall: 0., goal: None, mishap: None }
    }
    pub fn tried(&self) -> bool {
        !self.outcomes.is_empty()
    }
    pub fn passed(&self) -> bool {
        self.tried() && self.shortfall == 0.
    }
}

/// How many settings are tried before the next ones are chosen. Not the number of
/// threads, or the result would depend on the computer.
const ROUND: usize = 8;

/// Tests to run once, or settings to search.
pub struct Work {
    pub bench: Bench,
    pub suite: Suite,
    pub params: Vec<Param>,
    /// The first one is what the code has now.
    pub tried: Vec<Try>,
    /// More of the goal is better.
    most: bool,
    searches: Option<Search>,
    /// The first try is the whole robot, and in each other one something fails.
    weak: bool,
    asked: bool,
}

struct Search {
    tries: usize,
    /// How far from the best the next ones may be, as a share of each range.
    reach: f64,
    random: u64,
}

impl Work {
    pub fn tests(bench: Bench, suite: Suite) -> Self {
        Self { bench, suite, params: Vec::new(), tried: vec![Try::new(Vec::new())], most: false, searches: None, weak: false, asked: false }
    }

    /// Lets one thing after the other fail. Each test starts once, from the robot's own place.
    pub fn weak(bench: Bench, mut suite: Suite) -> Result<Self, String> {
        if suite.tests.is_empty() {
            return Err("Weak spots show in tests, and tests.json has none.".into());
        }
        suite.tests.iter_mut().for_each(|t| t.starts = 1);
        let mut tried = vec![Try::new(Vec::new())];
        tried.extend(weak::all(&bench.circuit, bench.board).into_iter().map(|m| Try { mishap: Some(m), ..Try::new(Vec::new()) }));
        Ok(Self { weak: true, tried, ..Self::tests(bench, suite) })
    }

    /// The test of an order, with what fails in it.
    pub fn test(&self, o: &Order) -> Cow<'_, Test> {
        let test = &self.suite.tests[o.test];
        match &self.tried[o.setting].mishap {
            Some(m) => Cow::Owned(weak::broken(test, m, &self.bench.circuit, self.bench.board)),
            None => Cow::Borrowed(test),
        }
    }

    pub fn search(bench: Bench, suite: Suite, params: Vec<Param>) -> Result<Self, String> {
        let Some(t) = &suite.tune else { return Err("tests.json has no goal. Add one, such as \"tune\": {\"goal\": \"least average robot.line\"}.".into()) };
        if suite.tests.is_empty() {
            return Err("A search needs a test, which says how long to run and what must not happen.".into());
        }
        if params.is_empty() {
            return Err("The code marks no value for tuning. Write a comment behind one, such as: float kp = 2.0; // @tune 0..10".into());
        }
        if !bench.quick() {
            return Err("A search needs hundreds of runs, and this program runs only in real time. Solder can search for Arduino sketches that its interpreter knows.".into());
        }
        let most = Goal::parse(&t.goal)?.most;
        let searches = Some(Search { tries: t.tries, reach: 0.25, random: 0x9e37_79b9_7f4a_7c15 });
        let now = Try::new(params.iter().map(|p| p.value).collect());
        Ok(Self { bench, suite, params, tried: vec![now], most, searches, weak: false, asked: false })
    }

    pub fn goal(&self) -> Option<&str> {
        self.searches.as_ref().and(self.suite.tune.as_ref()).map(|t| t.goal.as_str())
    }

    fn each(&self) -> usize {
        self.suite.tests.iter().map(|t| t.starts as usize).sum()
    }

    /// Runs that are done, and how many there will be at most.
    pub fn done(&self) -> usize {
        self.tried.iter().map(|t| t.outcomes.len()).sum()
    }
    pub fn total(&self) -> usize {
        self.each() * self.searches.as_ref().map_or(1, |s| s.tries).max(self.tried.len())
    }

    /// The runs to do now, in any order and at the same time. None are left at the end.
    pub fn next(&mut self) -> Vec<Order> {
        let from = self.tried.iter().position(|t| !t.tried()).unwrap_or(self.tried.len());
        if self.asked || self.suite.tests.is_empty() {
            return Vec::new();
        }
        let mut to = self.tried.len();
        if self.weak && from == 0 {
            // The whole robot first. If that fails, nothing can be learned from breaking it.
            to = 1;
        } else if self.weak && !self.tried[0].passed() {
            return Vec::new();
        } else if self.searches.is_none() {
            self.asked = true;
        } else {
            self.choose();
            to = self.tried.len();
        }
        let tests: Vec<(usize, u32)> = self.suite.tests.iter().enumerate().flat_map(|(i, t)| (0..t.starts).map(move |s| (i, s))).collect();
        (from..to).flat_map(|setting| tests.iter().map(move |(test, start)| Order { setting, test: *test, start: *start })).collect()
    }

    /// The outcomes of `next`. Settings with a run missing are dropped.
    pub fn take(&mut self, mut found: Vec<(Order, Outcome)>) {
        found.sort_by_key(|f| f.0);
        let each = self.each();
        let goes = self.searches.is_some() || self.weak;
        for (order, outcome) in found {
            self.tried[order.setting].outcomes.push((order, outcome));
        }
        for t in &mut self.tried {
            if t.outcomes.len() < each && goes {
                t.outcomes.clear();
                continue;
            }
            t.shortfall = t.outcomes.iter().map(|o| o.1.shortfall()).sum();
            let goals: Option<Vec<f64>> = t.outcomes.iter().map(|o| o.1.goal).collect();
            t.goal = goals.filter(|g| !g.is_empty()).map(|g| g.iter().sum::<f64>() / g.len() as f64);
        }
        if self.searches.is_some() {
            self.tried.retain(Try::tried);
        }
    }

    /// Smaller is better: first passing, then the goal, then fewer changes to the code.
    fn rank(&self, t: &Try) -> (f64, f64, usize) {
        (t.shortfall, t.goal.map_or(f64::INFINITY, |g| if self.most { -g } else { g }), self.params.iter().zip(&t.values).filter(|(p, v)| p.value != **v).count())
    }

    /// The best setting so far. One that is as good but for a hundredth of what the search
    /// gained is better if it changes fewer values: nothing should change without a reason.
    pub fn best(&self) -> Option<usize> {
        let top = self.top()?;
        let (now, best) = (self.rank(&self.tried[0]), self.rank(&self.tried[top]));
        let gained = if now.1.is_finite() && best.1.is_finite() { (now.1 - best.1).abs() / 100. } else { 0. };
        (0..self.tried.len()).filter(|i| self.tried[*i].tried()).map(|i| (i, self.rank(&self.tried[i])))
            .filter(|(_, r)| r.0 == best.0 && (r.1 <= best.1 + gained || r.1 == best.1))
            .min_by(|(_, a), (_, b)| a.2.cmp(&b.2).then(a.1.total_cmp(&b.1))).map(|b| b.0)
    }

    fn top(&self) -> Option<usize> {
        (0..self.tried.len()).filter(|i| self.tried[*i].tried()).min_by(|a, b| {
            let (a, b) = (self.rank(&self.tried[*a]), self.rank(&self.tried[*b]));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2))
        })
    }

    /// The values of a setting that differ from those in the code.
    pub fn changes(&self, setting: usize) -> Vec<(&Param, f64)> {
        self.params.iter().zip(&self.tried[setting].values).filter(|(p, v)| p.value != **v).map(|(p, v)| (p, *v)).collect()
    }

    /// Whether a search found something better than what the code has.
    pub fn improved(&self) -> bool {
        self.best().is_some_and(|b| b > 0)
    }

    /// The number at a share of a value's range, on one of its marks.
    fn mark(p: &Param, share: f64) -> f64 {
        let v = p.min + (share.clamp(0., 1.) * (p.max - p.min) / p.step).round() * p.step;
        // What the code would then say, without noise from the steps.
        p.format(v.min(p.max)).parse().unwrap_or(v)
    }

    fn offer(&mut self, shares: &[f64]) -> bool {
        let values: Vec<f64> = self.params.iter().zip(shares).map(|(p, s)| Self::mark(p, *s)).collect();
        let new = !self.tried.iter().any(|t| t.values == values);
        if new {
            self.tried.push(Try::new(values));
        }
        new
    }

    fn choose(&mut self) {
        let Some(mut s) = self.searches.take() else { return };
        let old = self.tried.len();
        if old >= s.tries {
            // At the end, values that turn out not to matter go back to what they were.
            if let Some(best) = self.best() {
                let values = self.tried[best].values.clone();
                for i in 0..values.len() {
                    let mut back = values.clone();
                    back[i] = self.params[i].value;
                    if !self.tried.iter().any(|t| t.values == back) {
                        self.tried.push(Try::new(back));
                    }
                }
            }
            self.searches = Some(s);
            return;
        }
        let goal = s.tries.min(if old == 1 && !self.tried[0].tried() { ROUND } else { old + ROUND });
        let shares = |w: &Self, i: usize| -> Vec<f64> { w.params.iter().zip(&w.tried[i].values).map(|(p, v)| (v - p.min) / (p.max - p.min)).collect() };
        let mut random = {
            let state = &mut s.random;
            move || {
                *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = *state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
            }
        };
        // A third of the time everywhere, so that a good place far away is found.
        let wide = old < (s.tries / 3).max(ROUND).min(s.tries);
        let best = self.top().unwrap_or(0);
        if !wide {
            // The last round did not help, so look closer.
            let recent = best + ROUND >= old;
            s.reach = if recent { (s.reach * 1.2).min(0.4) } else { (s.reach * 0.7).max(0.01) };
        }
        let mut attempts = 0;
        while self.tried.len() < goal && attempts < 200 {
            attempts += 1;
            let new: Vec<f64> = if wide {
                (0..self.params.len()).map(|_| random()).collect()
            } else {
                let mut at = shares(self, best);
                // Now all values a little, now only one, which finds the way along a narrow valley.
                let only = (random() * 2. * at.len() as f64) as usize;
                for (i, a) in at.iter_mut().enumerate() {
                    if only >= self.params.len() || only == i {
                        // Two dice: near more often than far. At least one mark away.
                        let far = (random() + random() - 1.) * 2. * s.reach;
                        let mark = self.params[i].step / (self.params[i].max - self.params[i].min);
                        *a += if far.abs() < mark { mark.copysign(far) } else { far };
                    }
                }
                at
            };
            self.offer(&new);
        }
        self.searches = Some(s);
    }
}
