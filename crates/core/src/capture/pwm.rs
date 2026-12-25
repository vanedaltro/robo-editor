//! Redraws PWM edges from the duty cycle and frequency the solver works with.

use super::{Edge, Ns};

/// The most edges made in one call. With 10 ms steps every edge is there up to
/// 200 kHz. Above that only about the last 4096 edges of each step are made, and
/// the caller learns where they start.
pub const MAX_EDGES: usize = 4096;

/// A PWM output that keeps its phase from step to step.
///
/// As on the chip, a new duty cycle waits for the next period, so no odd pulse
/// appears. Duty 0 and 1 stand for plain levels and take effect at once.
#[derive(Clone, Debug)]
pub struct Pwm {
    at: Ns,
    level: bool,
    /// Position in the period, 0 to 1. `None` while the level is steady.
    phase: Option<f64>,
    duty: f64,
}

impl Pwm {
    pub fn new(at: Ns, level: bool) -> Self {
        Self { at, level, phase: None, duty: 0. }
    }
    /// How far the signal is drawn.
    pub fn at(&self) -> Ns {
        self.at
    }
    pub fn level(&self) -> bool {
        self.level
    }

    /// Continues until `until` and puts the new edges in `out`, replacing what
    /// was there. Returns where they start if earlier ones had to be left out.
    pub fn advance(&mut self, duty: f64, hz: f64, until: Ns, out: &mut Vec<Edge>) -> Option<Ns> {
        out.clear();
        if until <= self.at {
            return None;
        }
        let begin = std::mem::replace(&mut self.at, until);
        if !(duty > 0. && duty < 1. && hz > 0. && hz.is_finite()) {
            let level = duty >= 0.5;
            if level != self.level {
                out.push(Edge { at: begin, rising: level });
            }
            (self.level, self.phase) = (level, None);
            return None;
        }
        let period = 1e9 / hz;
        let mut start = begin;
        let mut phase = self.phase.unwrap_or_else(|| {
            self.duty = duty;
            if !self.level {
                out.push(Edge { at: begin, rising: true });
            }
            self.level = true;
            0.
        });
        let mut skipped = None;
        if (until as f64 - begin as f64) / period * 2. > (MAX_EDGES - 1) as f64 {
            // Edges closer than the clock's resolution cannot be shown at all.
            let keep = if period < 4. { 0. } else { (MAX_EDGES / 2 - 1) as f64 * period };
            start = until - keep as Ns;
            phase = (phase + (start - begin) as f64 / period).fract();
            (self.duty, self.level) = (duty, phase < duty);
            out.clear();
            skipped = Some(start);
        }
        let span = (until - start) as f64;
        let mut now = 0.;
        loop {
            let goal = if self.level { self.duty } else { 1. };
            let next = now + (goal - phase).max(0.) * period;
            if next >= span {
                phase += (span - now) / period;
                break;
            }
            now = next;
            self.level = !self.level;
            phase = if self.level { 0. } else { goal };
            if self.level {
                self.duty = duty;
            }
            let after = out.last().map_or(start, |e| e.at + 1);
            out.push(Edge { at: (start + now.round() as Ns).max(after), rising: self.level });
        }
        self.phase = Some(phase);
        skipped
    }
}
