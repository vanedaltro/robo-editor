//! Goes back in a simulation: the circuit, the pins, the world and the plot as they were then.
//! The simulation itself runs on meanwhile, and what it does goes on the tape.

use crate::live::Origin;
use crate::workspace::Workspace;
use gpui::{Bounds, Context, Pixels};
use solder_core::clock::Instant;
use solder_core::engine::Frame;
use solder_core::live;
use solder_core::rewind::Tape;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Default)]
pub struct Rewind {
    pub tape: Tape,
    /// The moment on screen, in seconds, while it is not the present.
    pub back: Option<f64>,
    /// Where the time bar was drawn.
    pub bar: Rc<Cell<Bounds<Pixels>>>,
}

impl Rewind {
    /// For a new simulation, or another project.
    pub fn clear(&mut self) {
        self.tape.clear();
        self.back = None;
    }

    /// The moment on screen, if it is a past one.
    pub fn frame(&self) -> Option<&Frame> {
        self.back.and_then(|t| self.tape.at(t)).map(|m| &m.frame)
    }
}

impl Workspace {
    /// Shows a moment, or the present again.
    pub fn look_back(&mut self, time: Option<f64>, cx: &mut Context<Self>) {
        let Some((first, last)) = self.rewind.tape.span() else { return };
        let time = time.map(|t| t.clamp(first, last));
        if time == self.rewind.back {
            return;
        }
        self.rewind.back = time;
        let runs = self.session.simulation().is_some();
        if time.is_none() && !runs {
            // The present is that nothing runs.
            self.bench.idle();
            self.arena.update(cx, |a, cx| a.idle(cx));
            self.live.hold(false, Instant::now());
            self.live.forget(Origin::Simulation);
            return cx.notify();
        }
        let at = time.unwrap_or(last);
        let Some(m) = self.rewind.tape.at(at) else { return };
        let (place, trail, now) = (m.frame.place.clone(), self.rewind.tape.trail(at), Instant::now());
        self.live.hold(false, now);
        self.live.take(Origin::Simulation, live::from_simulation(&m.frame, self.board()), now);
        // Pins of the past do not fade.
        if time.is_some() || self.debug.holds_simulation() {
            self.live.hold(true, now);
        }
        self.bench.frame = Some(m.frame.clone());
        self.arena.update(cx, |a, cx| a.recall(place, trail, cx));
        cx.notify();
    }

    /// One moment back or on. After the last one comes the present.
    pub fn step_back(&mut self, steps: isize, cx: &mut Context<Self>) {
        let Some((_, last)) = self.rewind.tape.span() else { return };
        let from = self.rewind.back.unwrap_or(last);
        let to = self.rewind.tape.beside(from, steps);
        self.look_back(to.filter(|t| steps < 0 || *t < last), cx);
    }

    /// The moment at a place on the time bar. Its right end is the present.
    pub fn look_at_bar(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let (Some((first, last)), bar) = (self.rewind.tape.span(), self.rewind.bar.get()) else { return };
        let share = f64::from((x - bar.left()) / bar.size.width.max(gpui::px(1.))).clamp(0., 1.);
        self.look_back((share < 0.995).then_some(first + share * (last - first)), cx);
    }
}
