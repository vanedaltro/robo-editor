//! What the real robot did beside the simulation, and the motors that bring them together.

use crate::workspace::{BottomTab, Workspace};
use gpui::{Context, Window};
use solder_core::agent::Cancel;
use solder_core::reality::{self, Found, Match, Recording};
use solder_core::trial::Bench;

pub struct Running {
    pub done: usize,
    pub total: usize,
    cancel: Cancel,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.set();
    }
}

#[derive(Default)]
pub struct Reality {
    pub measured: Option<Recording>,
    /// Not drawn for now.
    pub hidden: bool,
    pub running: Option<Running>,
    /// What to say above the plot, and the motors that were found.
    pub said: Option<(Vec<String>, Option<Found>)>,
    epoch: usize,
}

impl Reality {
    /// For a project that closes.
    pub fn forget(&mut self) {
        *self = Self { epoch: self.epoch + 1, ..Self::default() };
    }
}

impl Workspace {
    pub fn load_measured(&mut self) {
        self.reality.measured = match self.project.as_ref().and_then(|p| Recording::load(&p.root)) {
            Some(Err(e)) => {
                self.reality.said = Some((vec![e], None));
                None
            }
            other => other.and_then(Result::ok),
        };
    }

    /// Keeps the curves of the plot as what really happened.
    pub fn keep_measured(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let r = Recording::of(&self.session.telemetry);
        match r.save(&root) {
            Ok(old) => {
                let mut lines = vec!["Kept these curves as measured.csv. Now simulate: the measured ones are dashed.".to_string()];
                if old {
                    lines.push("The recording from before is in measured.old.csv.".into());
                }
                (self.reality.measured, self.reality.hidden, self.reality.said) = (Some(r), false, Some((lines, None)));
                self.refresh_tree(cx);
            }
            Err(e) => self.notify_error(format!("Cannot write measured.csv: {e}"), window, cx),
        }
        cx.notify();
    }

    pub fn stop_matching(&mut self, cx: &mut Context<Self>) {
        self.reality.running = None;
        self.reality.epoch += 1;
        cx.notify();
    }

    /// Looks for motors that behave as the recording says.
    pub fn match_motors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reality.running.is_some() || self.busy() || !self.save_all(window, cx) {
            return;
        }
        let (Some(p), Some(real)) = (self.project.clone(), self.reality.measured.clone()) else { return };
        self.bottom = BottomTab::Plotter;
        let scene = self.arena.read(cx).scene().cloned();
        let made = Bench::quickly(&p, self.bench.circuit.clone(), scene).map_err(|why| format!("The quick simulator cannot run this program: {why}")).and_then(|b| Match::new(b, real));
        match made {
            Ok(m) => {
                self.reality.epoch += 1;
                let cancel = Cancel::default();
                self.reality.said = None;
                self.reality.running = Some(Running { done: 0, total: m.total(), cancel: cancel.clone() });
                self.carry_out_match(m, cancel, cx);
            }
            Err(e) => self.reality.said = Some((vec![e], None)),
        }
        cx.notify();
    }

    /// On threads of its own.
    #[cfg(not(target_family = "wasm"))]
    fn carry_out_match(&mut self, mut m: Match, cancel: Cancel, cx: &mut Context<Self>) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (epoch, done) = (self.reality.epoch, Arc::new(AtomicUsize::new(0)));
        let count = done.clone();
        let (tx, mut rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let result = reality::drive(&mut m, solder_core::trial::threads(), &|| cancel.is_set(), &|n| {
                count.fetch_max(n, Ordering::SeqCst);
            });
            let _ = tx.send(result.map(|()| m.found()));
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                let result = rx.try_recv().unwrap_or(Some(Err("The runs ended by themselves.".into())));
                let on = this.update(cx, |this, cx| this.matching(epoch, done.load(Ordering::SeqCst), result, cx));
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// One run between two drawings, because a page has no threads for it.
    #[cfg(target_family = "wasm")]
    fn carry_out_match(&mut self, mut m: Match, _: Cancel, cx: &mut Context<Self>) {
        let epoch = self.reality.epoch;
        cx.spawn(async move |this, cx| {
            let (mut orders, mut done) = (m.next(), 0);
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(4)).await;
                let result = match orders.next() {
                    Some(i) => match m.run(i, &|| false) {
                        Ok(gap) => {
                            m.take(i, gap);
                            done += 1;
                            None
                        }
                        Err(e) => Some(Err(e)),
                    },
                    None => {
                        orders = m.next();
                        orders.is_empty().then(|| Ok(m.found()))
                    }
                };
                let on = this.update(cx, |this, cx| this.matching(epoch, done, result, cx));
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Returns whether to go on.
    fn matching(&mut self, epoch: usize, done: usize, result: Option<Result<Option<Found>, String>>, cx: &mut Context<Self>) -> bool {
        if self.reality.epoch != epoch {
            return false;
        }
        if let Some(r) = &mut self.reality.running {
            r.done = done;
        }
        if let Some(result) = result {
            self.reality.running = None;
            self.reality.said = Some(match result {
                Ok(Some(f)) => (f.told(), Some(f).filter(|f| !f.changes.is_empty())),
                Ok(None) => (vec!["Nothing was found.".into()], None),
                Err(e) => (vec![e], None),
            });
        }
        cx.notify();
        self.reality.running.is_some()
    }

    /// Puts the motors that were found into the circuit. Undo takes them back.
    pub fn use_motors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Some(f))) = self.reality.said.take() else { return };
        self.edit_circuit(window, cx, |c| reality::apply(c, &f.motors, &f.values));
        // The sliders beside the circuit show the old values.
        let selected = self.bench.selected;
        self.select(selected, window, cx);
    }
}
