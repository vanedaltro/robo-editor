//! Keeps a circuit in Ohmic and a program together. The program tells what it did now and then,
//! and the simulation goes on in even steps.

use super::live::Stretch;
use std::time::Duration;

/// Without news from the program for so long, as while it sleeps, the time goes on without it.
const SILENCE: f64 = 0.05;
/// The length of a step. The sketch tells what it did about every 2 ms.
pub const PACE: Duration = Duration::from_millis(2);

#[derive(Default)]
pub struct Paced {
    /// What the sketch has not seen of it yet. The reports of the sketch do not come at the
    /// pace of the steps, and a signal must not run faster or slower because of that.
    pub due: Stretch,
    silence: f64,
    /// Time that has passed already without the program.
    ahead: f64,
}

/// The value of one line of points at a time.
pub fn between(times: &[f64], volts: &[f64], t: f64) -> Option<f64> {
    let i = times.partition_point(|x| *x <= t);
    Some(match (i.checked_sub(1), times.get(i)) {
        (Some(a), Some(t1)) => volts[a] + (volts[i] - volts[a]) * (t - times[a]) / (t1 - times[a]),
        (Some(a), None) => volts[a],
        (None, _) => *volts.first()?,
    })
}

impl Stretch {
    /// Another one that begins where this one ends.
    pub fn append(&mut self, next: &Stretch) {
        if self.times.is_empty() {
            *self = next.clone();
            return;
        }
        self.times.extend(next.times.iter().skip(1));
        self.volts.iter_mut().zip(&next.volts).for_each(|(a, b)| a.extend(b.iter().skip(1)));
    }
}

impl Paced {
    /// Another step has passed. After a long silence of the program, the seconds that the circuit
    /// has to go on without it.
    pub fn quiet(&mut self, dt: f64) -> Option<f64> {
        self.silence += dt;
        (self.silence > SILENCE).then(|| {
            let pass = std::mem::take(&mut self.silence);
            self.ahead += pass;
            pass
        })
    }

    /// The program tells about `dt` seconds. Returns how many of them have passed already.
    pub fn heard(&mut self, dt: f64) -> f64 {
        if dt > 0. {
            self.silence = 0.;
        }
        // What a program did while it was held for long is not worth waiting for.
        let late = (dt - 0.5).max(0.) + self.ahead.min(dt);
        self.ahead = (self.ahead - dt).max(0.);
        late
    }

    /// The voltages for the next `dt` seconds of the sketch, and where they end. Nothing
    /// while less than that is there.
    pub fn play(&mut self, dt: f64) -> Option<Stretch> {
        let (first, last) = (*self.due.times.first()?, *self.due.times.last()?);
        let there = last - first;
        if there < dt * 0.999 {
            return None;
        }
        // Behind, as after a pause of the computer: a tenth faster until it has caught up, or
        // all but the last step at once if that would take long.
        let end = if there > 6. * dt { last - dt } else { (first + if there > 2. * dt { 1.1 } else { 1. } * dt).min(last) };
        let cut = self.due.times.partition_point(|t| *t < end - 1e-12);
        let ends: Vec<f64> = self.due.volts.iter().map(|v| between(&self.due.times, v, end).unwrap_or(0.)).collect();
        let part = |mut all: Vec<f64>, last: f64| {
            all.push(last);
            all
        };
        let now = Stretch {
            times: part(self.due.times[..cut].to_vec(), end),
            volts: self.due.volts.iter().zip(&ends).map(|(v, e)| part(v[..cut].to_vec(), *e)).collect(),
        };
        let rest = self.due.times.partition_point(|t| *t <= end + 1e-12);
        self.due.times.splice(..rest, [end]);
        self.due.volts.iter_mut().zip(ends).for_each(|(v, e)| drop(v.splice(..rest, [e])));
        Some(now)
    }
}
