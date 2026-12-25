//! Ties a running simulation to the debugger that may stop its program.
//!
//! The physics do not guess whether the program stands still. The sketch asks for each step
//! of the circuit (see `beep` in `runtime.cpp`), so a stopped sketch stops the circuit too,
//! in the same step. What the debugger reports only decides when to draw that.

use std::io::Read as _;
use std::process::Child;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// What the debugger needs to know about the simulated program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Program {
    /// It waits to be attached to, before its first step. The simulated board may restart,
    /// and then there is another one.
    Started(u32),
    /// It has ended or is about to, so the debugger must let go.
    Leaving,
    /// There will be no other one.
    Over,
}

#[derive(Default)]
struct State {
    /// The debugger has hold of the program, or soon will.
    held: bool,
    /// The program may begin.
    go: bool,
    /// How often the debugger stopped it.
    stops: u32,
    /// The debugging session is over, and the simulation ends with it.
    ended: bool,
    /// Why the program crashed, if the debugger saw it.
    crash: Option<String>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// The debugger's end.
#[derive(Clone, Default)]
pub(crate) struct Handle(Arc<Shared>);

impl Handle {
    fn change(&self, to: impl FnOnce(&mut State)) {
        to(&mut self.0.state.lock().unwrap());
        self.0.changed.notify_all();
    }
    pub fn go(&self) {
        self.change(|s| s.go = true);
    }
    pub fn stopped(&self) {
        self.change(|s| s.stops += 1);
    }
    pub fn crashed(&self, why: String) {
        self.change(|s| s.crash = Some(why));
    }
    pub fn released(&self) {
        self.change(|s| s.held = false);
    }
    pub fn end(&self) {
        self.change(|s| (s.held, s.ended) = (false, true));
    }
}

/// The simulation's end. Dropping it tells the debugger that the simulation is over.
pub struct Tether {
    shared: Arc<Shared>,
    tell: Box<dyn Fn(Program) + Send + Sync>,
}

impl Tether {
    pub(crate) fn new(tell: impl Fn(Program) + Send + Sync + 'static) -> (Self, Handle) {
        let handle = Handle::default();
        (Self { shared: handle.0.clone(), tell: Box::new(tell) }, handle)
    }

    /// For a program that was just started, with its stderr in a pipe.
    pub(super) fn hold(&self, child: &mut Child) -> Leash<'_> {
        let mut state = self.shared.state.lock().unwrap();
        *state = State { ended: state.ended, ..State::default() };
        drop(state);
        let beeps: Arc<(Mutex<u32>, Condvar)> = Arc::default();
        if let Some(mut err) = child.stderr.take() {
            let beeps = beeps.clone();
            std::thread::spawn(move || {
                let mut bytes = [0; 256];
                while let Ok(n @ 1..) = err.read(&mut bytes) {
                    // A sketch may write to stderr too, which nobody reads.
                    *beeps.0.lock().unwrap() += bytes[..n].iter().filter(|b| **b == 1).count() as u32;
                    beeps.1.notify_all();
                }
            });
        }
        Leash { tether: self, pid: child.id(), beeps, told: false.into(), sent: 0, stops: 0 }
    }
}

impl Drop for Tether {
    fn drop(&mut self) {
        (self.tell)(Program::Over);
    }
}

const LOOK: Duration = Duration::from_millis(20);
/// Longer than the debugger takes to end one that does not answer.
const PATIENCE: Duration = Duration::from_secs(10);

/// One run of the program. Dropping it makes the debugger let go first, because a program
/// that is held by one cannot be ended.
pub(super) struct Leash<'a> {
    tether: &'a Tether,
    pid: u32,
    /// How often the sketch asked to go on. The first time it only says that it is there.
    beeps: Arc<(Mutex<u32>, Condvar)>,
    told: std::cell::Cell<bool>,
    /// Steps of the circuit so far.
    sent: u32,
    stops: u32,
}

impl Leash<'_> {
    /// Waits a moment for `count` beeps.
    fn heard(&self, count: u32) -> bool {
        let beeps = self.beeps.0.lock().unwrap();
        *self.beeps.1.wait_timeout_while(beeps, LOOK, |n| *n < count).unwrap().0 >= count
    }

    /// Whether the debugger is connected, so that the sketch may begin. Waits a moment for it.
    pub fn ready(&self) -> bool {
        if !self.told.get() {
            if self.heard(1) {
                self.told.set(true);
                self.tether.shared.state.lock().unwrap().held = true;
                (self.tether.tell)(Program::Started(self.pid));
            }
            return self.cut();
        }
        let state = self.tether.shared.state.lock().unwrap();
        let state = self.tether.shared.changed.wait_timeout_while(state, LOOK, |s| !s.go && !s.ended).unwrap().0;
        state.go || state.ended
    }

    /// Notes one more step of the circuit.
    pub fn sent(&mut self) {
        self.sent += 1;
    }

    /// Whether the sketch needs the next step. Waits a moment for it.
    pub fn caught_up(&self) -> bool {
        self.heard(self.sent + 1)
    }

    /// Whether the debugger has stopped the program once more.
    pub fn stopped(&mut self) -> bool {
        let stops = self.tether.shared.state.lock().unwrap().stops;
        std::mem::replace(&mut self.stops, stops) != stops
    }

    /// Whether the debugging session is over.
    pub fn cut(&self) -> bool {
        self.tether.shared.state.lock().unwrap().ended
    }

    pub fn crash(&self) -> Option<String> {
        self.tether.shared.state.lock().unwrap().crash.clone()
    }
}

impl Drop for Leash<'_> {
    fn drop(&mut self) {
        (self.tether.tell)(Program::Leaving);
        let end = Instant::now() + PATIENCE;
        let mut state = self.tether.shared.state.lock().unwrap();
        while state.held && Instant::now() < end {
            state = self.tether.shared.changed.wait_timeout(state, LOOK).unwrap().0;
        }
    }
}
