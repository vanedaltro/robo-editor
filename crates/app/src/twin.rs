//! The real robot beside the simulated one, over a connection of its own. Where it is follows
//! from what its program prints, see `solder_core::world::twin`.

use crate::arena::Arena;
use crate::log::Tone;
use crate::session::{Connection, drain};
use crate::workspace::Workspace;
use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui::{Context, Window};
use solder_core::clock::Instant;
use solder_core::serial::{Event, Link};
use solder_core::telemetry;
use solder_core::world::Placed;
use solder_core::world::twin::Twin;
use std::time::Duration;

/// The real robot as the world shows it.
pub struct Real {
    pub twin: Twin,
    pub placed: Placed,
    pub trail: Vec<(f64, f64)>,
}

impl Arena {
    /// One line that the real robot printed, `seconds` after some fixed moment.
    pub fn hear(&mut self, seconds: f64, line: &str, cx: &mut Context<Self>) {
        let values = telemetry::parse(line);
        let Some(scene) = self.ed.as_ref().filter(|_| !values.is_empty()).map(|e| e.scene()) else { return };
        let mut twin = self.real.as_ref().map_or_else(|| Twin::new(scene), |r| r.twin.clone());
        if !twin.hear(seconds, &values, scene, &self.circuit) {
            return;
        }
        let placed = twin.placed(scene, &self.circuit);
        let at = placed.motion.robot.at;
        let mut trail = self.real.take().map(|r| r.trail).unwrap_or_default();
        if trail.last().is_none_or(|l| (l.0 - at.x).hypot(l.1 - at.y) > 0.004) {
            if trail.len() >= crate::arena::TRAIL {
                trail.drain(..crate::arena::TRAIL / 4);
            }
            trail.push((at.x, at.y));
        }
        self.real = Some(Real { twin, placed, trail });
        self.stale = true;
        cx.notify();
    }

    /// The real robot stands at the start again.
    pub fn restart_real(&mut self, cx: &mut Context<Self>) {
        let Some((r, scene)) = self.real.as_mut().zip(self.ed.as_ref().map(|e| e.scene())) else { return };
        let start = Twin::new(scene);
        r.twin.start_again(&start);
        r.placed = r.twin.placed(scene, &self.circuit);
        r.trail.clear();
        self.stale = true;
        cx.notify();
    }
}

impl Workspace {
    /// Shows the real robot while something else, such as the simulation, has the monitor.
    pub fn toggle_real(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.real.is_some() {
            return self.end_real(cx);
        }
        if matches!(self.session.link, Some(Connection::Serial(_))) {
            return self.notify_error("The robot is already connected. It moves here as soon as it says where it is.", window, cx);
        }
        let Some(port) = self.session.port.clone() else {
            return self.notify_error("Connect the robot by USB and choose its port at the top.", window, cx);
        };
        if self.session.job.is_some() && self.session.uploading() {
            return self.notify_error("Wait until the upload is done.", window, cx);
        }
        self.session.real_epoch += 1;
        let epoch = self.session.real_epoch;
        let (tx, mut rx) = unbounded();
        self.session.real = Some(Link::open(&port, self.session.baud, self.board().is_arduino(), move |e| drop(tx.unbounded_send((Instant::now(), e)))));
        self.arena.update(cx, |a, cx| {
            a.real = None;
            a.listens = true;
            cx.notify();
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let began = Instant::now();
            while let Some(first) = rx.next().await {
                let batch = drain(first, &mut rx);
                let ok = this.update(cx, |this, cx| {
                    if this.session.real_epoch != epoch || this.session.real.is_none() {
                        return false;
                    }
                    for (at, e) in batch {
                        match e {
                            Event::Line(line) => {
                                let seconds = at.saturating_duration_since(began).as_secs_f64();
                                this.arena.update(cx, |a, cx| a.hear(seconds, &line, cx));
                            }
                            Event::Lost(why) => {
                                this.session.monitor.push(format!("The real robot: {why}"), Tone::Error);
                                this.end_real(cx);
                                return false;
                            }
                            Event::Connected | Event::Pins(_) => {}
                        }
                    }
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(16)).await;
            }
        })
        .detach();
    }

    pub fn end_real(&mut self, cx: &mut Context<Self>) {
        self.session.close_real();
        self.arena.update(cx, |a, cx| {
            (a.real, a.listens, a.stale) = (None, false, true);
            cx.notify();
        });
        cx.notify();
    }
}
