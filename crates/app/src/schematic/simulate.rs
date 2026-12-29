//! Simulating the open schematic: runs in the background, on request or after each change, and
//! brings the result back to the drawing. Knows only the trait [`Simulator`].

use super::readings::{self, Names, Path, Reading};
use super::setup::{self, Field, Kind, Steps};
use super::Schem;
use futures::StreamExt as _;
use gpui::{AppContext as _, Context, Entity, Focusable as _, SharedString, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use solder_core::pins::Severity;
use solder_core::schematic::check::Finding;
use solder_core::schematic::netlist::{Netlist, Target};
use solder_core::schematic::{Setup, pt};
use solder_core::spice::{self, Event, Failure, Job, Operating, Permission, PlotKind, Problem, Results, Running, Simulator, Step, Trust, Unavailable, value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// How long the user pauses before a change is simulated, or typed text counts.
const PAUSE: Duration = Duration::from_millis(400);

fn simulator() -> Arc<dyn Simulator> {
    #[cfg(all(feature = "look", target_family = "wasm"))]
    return Arc::new(crate::web::look::Look);
    #[cfg(not(all(feature = "look", target_family = "wasm")))]
    spice::usual()
}

pub struct Sim {
    pub simulator: Arc<dyn Simulator>,
    /// Its version, or what is missing. None while Solder looks for it.
    pub ready: Option<Result<String, Unavailable>>,
    /// Where files that the circuit includes are looked for.
    folder: PathBuf,
    /// What the user allowed this file to do. Only for as long as it is open, and never stored.
    trust: Trust,
    /// Simulate after each change.
    pub auto: bool,
    /// Show voltages and currents on the drawing.
    pub numbers: bool,
    pub run: Option<Run>,
    pub done: Option<Done>,
    /// The circuit as it was when it began to run with the program, for as long as it does.
    live: Option<Arc<Netlist>>,
    /// Why the last run gave nothing.
    pub failed: Option<String>,
    pub form: Form,
    /// The text that was simulated last, or is now.
    asked: String,
    /// Nobody asked for this run in particular, so it opens nothing.
    quiet: bool,
    /// The circuit changed during a run that was left to end.
    again: bool,
    placed: Option<(PlacedKey, Arc<Vec<Reading>>)>,
    waiting: Task<()>,
    _check: Task<()>,
}

type PlacedKey = (u64, usize, Path, u64, Option<u64>);

pub struct Run {
    running: Option<Running>,
    pub progress: f64,
    pub what: String,
    netlist: Arc<Netlist>,
    _events: Task<()>,
}

pub struct Done {
    /// Counts the results, for those who keep something about them.
    pub number: u64,
    pub results: Arc<Results>,
    /// The circuit as it was simulated.
    pub netlist: Arc<Netlist>,
}

/// What the fields under the bar are about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Analysis(usize),
    /// A line `.step`, by its id.
    Steps(u32),
}

#[derive(Default)]
pub struct Form {
    pub open: Option<Open>,
    pub inputs: Vec<(&'static str, Entity<InputState>, Subscription)>,
    /// The field that cannot stay as it is, and why.
    pub wrong: Option<(&'static str, String)>,
    typed: Option<Task<()>>,
}

/// One line of the list of problems.
pub struct Trouble {
    pub severity: Severity,
    pub message: String,
    pub detail: Option<String>,
    pub needs: Option<Permission>,
    pub place: Place,
}
#[derive(Clone)]
pub enum Place {
    Nowhere,
    Target(Target),
    Finding(Box<Finding>),
}

impl Sim {
    pub fn new(folder: PathBuf, window: &mut Window, cx: &mut Context<Schem>) -> Self {
        Self {
            simulator: simulator(),
            ready: None,
            folder,
            trust: Trust::default(),
            auto: false,
            numbers: true,
            run: None,
            done: None,
            live: None,
            failed: None,
            form: Form::default(),
            asked: String::new(), quiet: false, again: false,
            placed: None,
            waiting: Task::ready(()),
            _check: look_for(simulator(), window, cx),
        }
    }
    pub fn folder(&self) -> &std::path::Path {
        &self.folder
    }
    pub fn missing(&self) -> Option<&Unavailable> {
        self.ready.as_ref()?.as_ref().err()
    }
}

/// Asks the simulator for its version, which can start a program.
fn look_for(simulator: Arc<dyn Simulator>, window: &mut Window, cx: &mut Context<Schem>) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        let found = cx.background_executor().spawn(async move { simulator.check() }).await;
        let _ = this.update(cx, |this, cx| {
            this.sim.ready = Some(found);
            cx.notify();
        });
    })
}

impl Schem {
    /// Looks for the simulator again, after the user installed it.
    pub fn look_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sim.ready = None;
        self.sim.failed = None;
        self.sim._check = look_for(self.sim.simulator.clone(), window, cx);
        cx.notify();
    }
    /// Another simulator, for this schematic and for all that are opened from now on.
    pub fn use_simulator(&mut self, simulator: Arc<dyn Simulator>, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        // Without the file it lasts as long as this schematic is open.
        let _ = spice::choose(simulator.name());
        self.sim.simulator = simulator;
        self.sim.asked.clear();
        self.look_again(window, cx);
    }

    // ---- Running ----

    pub fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start(false, window, cx);
    }
    fn start(&mut self, quiet: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.sim.missing().is_some() {
            self.panel = Some(super::Tab::Problems);
            return cx.notify();
        }
        self.apply_form(window, cx);
        self.stop(cx);
        let netlist = self.stage.ed.netlist();
        let mut job = Job::new(netlist.text.clone(), self.sim.folder.clone());
        job.analyses = setup::wanted(&netlist.text);
        job.trust = self.sim.trust;
        self.sim.asked = netlist.text.clone();
        self.sim.quiet = quiet;
        self.sim.again = false;
        if !quiet {
            self.plots.closed = false;
        }
        self.sim.failed = None;
        // Events come from another thread, or in a browser before `start` returns.
        let (tell, mut heard) = futures::channel::mpsc::unbounded();
        let running = spice::start(self.sim.simulator.clone(), job, move |e| {
            let _ = tell.unbounded_send(e);
        });
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some(e) = heard.next().await {
                if this.update_in(cx, |this, window, cx| this.heard(e, window, cx)).is_err() {
                    break;
                }
            }
        });
        self.sim.run = Some(Run { running: Some(running), progress: 0., what: String::new(), netlist, _events: events });
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.sim.again = false;
        self.sim.waiting = Task::ready(());
        if let Some(run) = self.sim.run.take().and_then(|mut r| r.running.take()) {
            run.cancel();
            // Letting go waits for the simulator to end, which the window should not.
            cx.background_executor().spawn(async move { drop(run) }).detach();
        }
        cx.notify();
    }

    fn heard(&mut self, e: Event, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            Event::Progress(p) => {
                if let Some(r) = &mut self.sim.run {
                    // Several run at once, so the share can seem to go back.
                    r.progress = r.progress.max(p.done);
                    r.what = p.what;
                }
            }
            Event::Finished(result) => {
                let Some(run) = self.sim.run.take() else { return };
                match result {
                    Ok(results) => self.finished(results, run.netlist.clone(), window, cx),
                    Err(Failure::Stopped) => {}
                    Err(Failure::Unavailable(u)) => {
                        self.sim.ready = Some(Err(u));
                        self.panel = Some(super::Tab::Problems);
                    }
                }
                if std::mem::take(&mut self.sim.again) {
                    // Not from within the task that `start` ends.
                    cx.defer_in(window, |this, window, cx| this.simulate_along(window, cx));
                }
            }
        }
        cx.notify();
    }

    fn finished(&mut self, results: Results, netlist: Arc<Netlist>, _: &mut Window, _: &mut Context<Self>) {
        let failed = results.failed();
        let nothing = results.plots.is_empty();
        let number = self.sim.done.as_ref().map_or(0, |d| d.number) + 1;
        let results = Arc::new(results);
        if nothing {
            self.sim.failed = Some("The simulation gave no result".into());
        }
        // Without a result, the last good one is more use than none. The problems are new in any case.
        self.sim.done = Some(Done { number, results: results.clone(), netlist });
        if !nothing {
            self.show_curves(results);
        }
        let curves = !self.plots.waves.kinds().is_empty();
        if failed && !self.sim.quiet {
            self.panel = Some(super::Tab::Problems);
        } else if !failed && matches!(self.panel, None | Some(super::Tab::Problems)) {
            self.panel = (curves && !self.plots.closed).then_some(super::Tab::Curves);
        }
    }

    // ---- With the program ----

    /// What the circuit does at this moment beside the program.
    pub fn show_live(&mut self, seen: &solder_core::beside::Seen, cx: &mut Context<Self>) {
        // There are more frames than pictures.
        if self.sim.done.as_ref().is_some_and(|d| Arc::ptr_eq(&d.results, &seen.results)) {
            return;
        }
        if self.sim.live.is_none() {
            self.stop(cx);
        }
        let first = self.sim.live.is_none();
        let netlist = self.sim.live.get_or_insert_with(|| self.stage.ed.netlist()).clone();
        let number = self.sim.done.as_ref().map_or(0, |d| d.number) + 1;
        self.sim.failed = None;
        self.sim.done = Some(Done { number, results: seen.results.clone(), netlist });
        if !seen.results.plots.is_empty() {
            self.show_curves(seen.results.clone());
            if first {
                self.plots.waves.open(PlotKind::Tran);
                self.suggest_curves();
            }
        }
        if seen.over && seen.results.failed() && self.panel != Some(super::Tab::Problems) {
            self.panel = Some(super::Tab::Problems);
        } else if self.panel.is_none() && !self.plots.closed && !self.plots.waves.kinds().is_empty() {
            self.panel = Some(super::Tab::Curves);
        }
        cx.notify();
    }
    /// The program has ended. Its last picture stays.
    pub fn live_over(&mut self, cx: &mut Context<Self>) {
        if self.sim.live.take().is_some() {
            cx.notify();
        }
    }
    pub fn is_live(&self) -> bool {
        self.sim.live.is_some()
    }

    /// The circuit is another one than the last that was simulated.
    pub fn stale(&mut self) -> bool {
        let now = self.stage.ed.netlist();
        self.sim.done.as_ref().is_some_and(|d| !setup::circuit(&d.netlist.text).eq(setup::circuit(&now.text)))
    }

    /// Called after each change of the drawing.
    pub(super) fn simulate_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A slider has its own way, which does not wait for a pause.
        if !self.sim.auto || self.is_live() || self.slide.is_some() || self.sim.missing().is_some() {
            return;
        }
        // Moving a part does not change what it does.
        if self.stage.ed.netlist().text == self.sim.asked {
            return;
        }
        self.sim.waiting = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Half of a circuit has only errors, which the drawing shows already.
                if !this.stage.ed.findings().iter().any(|f| f.severity == Severity::Error) {
                    // Not from within the task that `run` ends.
                    cx.defer_in(window, |this, window, cx| this.start(true, window, cx));
                }
            });
        });
    }
    /// Follows a slider: one run after the other, each with the newest value. Stopping them for
    /// every step would never give a curve.
    pub(super) fn simulate_along(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sim.done.is_none() || self.is_live() || self.sim.missing().is_some() {
            return;
        }
        if self.sim.run.is_some() {
            self.sim.again = true;
        } else if self.stage.ed.netlist().text != self.sim.asked {
            self.start(true, window, cx);
        }
    }
    pub fn set_auto(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.sim.auto = on;
        self.simulate_soon(window, cx);
        cx.notify();
    }

    /// The user lets this circuit do something that could be harmful.
    pub fn allow(&mut self, p: &Permission, window: &mut Window, cx: &mut Context<Self>) {
        match p {
            Permission::Programs => self.sim.trust.programs = true,
            Permission::File(_) => self.sim.trust.files = true,
        }
        self.run(window, cx);
    }
    /// The file has another content now, which nobody has allowed anything.
    pub(super) fn trust_no_more(&mut self) {
        self.sim.trust = Trust::default();
    }

    // ---- Numbers on the drawing ----

    /// How the open sheet was reached, also if it was opened from a list.
    fn way(&self) -> Path {
        let open = self.stage.ed.sheet_index();
        if self.stage.path.is_empty() && open != 0 {
            return readings::way_to(self.stage.ed.schematic(), open).unwrap_or_default();
        }
        self.stage.path.clone()
    }

    /// The name of a net or part of the open sheet for the simulator.
    pub fn full_name(&mut self, target: Target) -> Option<String> {
        let (n, path) = (self.stage.ed.netlist(), self.way());
        let ed = &self.stage.ed;
        let names = Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &path, sheet: ed.sheet_index() };
        match target {
            Target::Net { net, .. } => names.net(net),
            Target::Part(id) => names.part(id),
            _ => None,
        }
    }

    /// The expression that plots a net of the open sheet: its voltage, or the number on a bus.
    pub fn net_curve(&mut self, net: usize) -> Option<String> {
        let (n, path) = (self.stage.ed.netlist(), self.way());
        let ed = &self.stage.ed;
        Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &path, sheet: ed.sheet_index() }.curve(net)
    }

    /// The first cursor, if it is on curves over time.
    pub fn moment(&self) -> Option<f64> {
        let w = &self.plots.waves;
        w.cursors[0].filter(|_| self.panel == Some(super::Tab::Curves) && w.kind == Some(PlotKind::Tran) && !w.spectrum)
    }

    /// What the numbers on the drawing are for, unless that is the whole circuit at rest.
    pub fn when(&self) -> Option<String> {
        let results = &self.sim.done.as_ref()?.results;
        let moment = self.moment().map(|x| format!("cursor A, {}", value::show(x, "s")));
        // The first of the steps is the one that is found.
        let step = results.plots.first().filter(|p| !p.step.is_empty()).map(|p| p.step.iter().map(|(n, v)| format!("{n} = {}", value::format_with(*v, 4))).collect::<Vec<_>>().join(", "));
        let all: Vec<String> = moment.into_iter().chain(step).collect();
        if all.is_empty() && self.is_live() {
            return Some("Values now, with the program".into());
        }
        (!all.is_empty()).then(|| format!("Values at {}", all.join(", ")))
    }

    /// The voltages and currents to show: at rest, or at the first cursor of the curves.
    pub fn state(&self) -> Option<Operating> {
        let results = &self.sim.done.as_ref()?.results;
        match self.moment() {
            Some(x) => results.plot(PlotKind::Tran).map(|p| readings::at(p, x)),
            None => results.operating(),
        }
    }

    pub fn readings(&mut self) -> Arc<Vec<Reading>> {
        if !self.sim.numbers || self.stage.moving() {
            return Arc::default();
        }
        let Some(number) = self.sim.done.as_ref().map(|d| d.number) else { return Arc::default() };
        let key = (self.stage.ed.revision(), self.stage.ed.sheet_index(), self.way(), number, self.moment().map(f64::to_bits));
        if let Some((k, r)) = &self.sim.placed && *k == key {
            return r.clone();
        }
        let out = self.state().map(|op| {
            let (n, drawn) = (self.stage.ed.netlist(), self.stage.scene());
            let ed = &self.stage.ed;
            readings::place(ed.sheet(), &drawn, &Names { schematic: ed.schematic(), library: ed.library(), netlist: &n, path: &key.2, sheet: ed.sheet_index() }, &op)
        });
        let out = Arc::new(out.unwrap_or_default());
        self.sim.placed = Some((key, out.clone()));
        out
    }

    /// What the simulation says about a part, for the card beside the drawing.
    pub fn facts(&mut self, id: u32) -> Vec<(&'static str, String)> {
        let (Some(op), Some(name)) = (self.state(), self.full_name(Target::Part(id))) else { return Vec::new() };
        let mut out = Vec::new();
        let sheet = self.stage.ed.sheet_index();
        let pins: Vec<Option<usize>> = (0..3).map(|p| self.stage.ed.netlist().connections[sheet].of_pin.get(&(id, p)).copied()).collect();
        if let [Some(a), Some(b), None] = pins[..] {
            let mut volts = |net| self.full_name(Target::Net { sheet, net }).and_then(|n| op.net(&n));
            if let (Some(a), Some(b)) = (volts(a), volts(b)) {
                out.push(("Voltage across", readings::show(a - b, "V")));
            }
        }
        out.extend(op.current(&name).map(|i| ("Current", readings::show(i, "A"))));
        out.extend(op.power(&name).map(|p| ("Power", readings::show(p, "W"))));
        let more = op.devices.get(&name.to_lowercase());
        for (key, label, unit) in [("vbe", "Base-emitter", "V"), ("vgs", "Gate-source", "V"), ("vds", "Drain-source", "V"), ("ib", "Base current", "A"), ("gm", "Transconductance", "S")] {
            out.extend(more.and_then(|m| m.get(key)).map(|v| (label, readings::show(*v, unit))));
        }
        out
    }

    // ---- Problems ----

    pub fn troubles(&mut self) -> Vec<Trouble> {
        let mut out = Vec::new();
        let now = self.stage.ed.netlist();
        if let Some(d) = &self.sim.done {
            let same = setup::circuit(&d.netlist.text).eq(setup::circuit(&now.text));
            out.extend(d.results.problems.iter().map(|p: &Problem| Trouble {
                severity: p.severity,
                message: p.message.clone(),
                detail: p.detail.clone(),
                needs: p.needs.clone(),
                place: match d.netlist.trace(p) {
                    // Nets are counted anew after each change.
                    Some(Target::Net { .. }) if !same => Place::Nowhere,
                    Some(t) => Place::Target(t),
                    None => Place::Nowhere,
                },
            }));
        }
        let findings = self.stage.ed.findings();
        // The simulator can say the same in other words, but not the same twice.
        let new = findings.iter().filter(|f| !out.iter().any(|t: &Trouble| t.message == f.message)).cloned().collect::<Vec<_>>();
        out.extend(new.into_iter().map(|f| Trouble { severity: f.severity, message: f.message.clone(), detail: None, needs: None, place: Place::Finding(Box::new(f)) }));
        out.sort_by_key(|t| t.severity != Severity::Error);
        out
    }
    /// The parts that the last run had a problem with.
    pub fn traced(&mut self) -> Vec<(u32, Severity)> {
        if self.stale() {
            return Vec::new();
        }
        let Some(d) = &self.sim.done else { return Vec::new() };
        d.results.problems.iter().filter_map(|p| match d.netlist.trace(p) {
            Some(Target::Part(id) | Target::Directive(id) | Target::Field { part: id, .. }) => Some((id, p.severity)),
            _ => None,
        }).collect()
    }
    pub fn go(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) {
        match place {
            Place::Nowhere => {}
            Place::Finding(f) => self.go_to(f, window, cx),
            Place::Target(Target::Analysis(i)) => self.open_form(Some(Open::Analysis(*i)), window, cx),
            Place::Target(t) => self.act(window, cx, |s| {
                s.ed.reveal(*t);
                s.reveal();
            }),
        }
    }

    // ---- Analyses ----

    pub fn add_analysis(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let new = setup::fresh(kind, &mut self.stage.ed);
        let mut all = self.stage.ed.schematic().analyses.clone();
        all.push(Setup { analysis: new, on: true });
        let last = all.len() - 1;
        self.act(window, cx, |s| s.ed.set_analyses(all));
        self.open_form((kind != Kind::Op).then_some(Open::Analysis(last)), window, cx);
    }
    pub fn switch_analysis(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut all = self.stage.ed.schematic().analyses.clone();
        let Some(s) = all.get_mut(i) else { return };
        s.on = !s.on;
        self.act(window, cx, |s| s.ed.set_analyses(all));
    }
    pub fn remove_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sim.form.typed = None;
        match self.sim.form.open.take() {
            Some(Open::Analysis(i)) if i < self.stage.ed.schematic().analyses.len() => {
                let mut all = self.stage.ed.schematic().analyses.clone();
                all.remove(i);
                self.act(window, cx, |s| s.ed.set_analyses(all));
            }
            Some(Open::Steps(id)) => self.act(window, cx, |s| s.ed.edit(|s| s.sheets.iter_mut().for_each(|s| s.directives.retain(|d| d.id != id)))),
            _ => {}
        }
        self.open_form(None, window, cx);
    }

    /// The `.step` lines of the circuit.
    pub fn steps(&self) -> Vec<(u32, Steps)> {
        let all = self.stage.ed.schematic().sheets[0].directives.iter().filter(|d| Step::is(&d.text));
        all.filter_map(|d| Some((d.id, Steps::read(&d.text)?))).collect()
    }
    /// Adds a line `.step` under the drawing.
    pub fn add_steps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(line) = setup::fresh_steps(&self.stage.ed).write() else { return };
        let id = self.act(window, cx, |s| {
            if s.ed.sheet_index() != 0 {
                s.open(0);
            }
            let all = s.ed.sheet().ids().collect();
            let (left, bottom) = solder_core::schematic::edit::bounds(s.ed.sheet(), s.ed.library(), &all).map_or((0., 0.), |b| (b.0, b.3));
            s.ed.place_directive(&line, pt(left.floor() as i32, bottom.ceil() as i32 + 2))
        });
        self.act(window, cx, |s| s.ed.selection.clear());
        self.open_form(Some(Open::Steps(id)), window, cx);
    }

    /// The fields of what is open.
    pub fn form_fields(&self) -> Vec<Field> {
        let of = |key, label, offer, text: String| Field { key, label, unit: "", offer, text, optional: false };
        match self.sim.form.open {
            Some(Open::Analysis(i)) => self.stage.ed.schematic().analyses.get(i).map(|s| setup::fields(&s.analysis)).unwrap_or_default(),
            Some(Open::Steps(id)) => self.steps().into_iter().find(|s| s.0 == id).map(|(_, s)| vec![of("what", "For", setup::Offer::Sources, s.what), of("values", "being", setup::Offer::Nothing, s.values)]).unwrap_or_default(),
            None => Vec::new(),
        }
    }

    pub fn open_form(&mut self, open: Option<Open>, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_form(window, cx);
        self.sim.form = Form { open, ..Form::default() };
        let fields = self.form_fields();
        self.sim.form.inputs = fields.into_iter().filter(|f| !matches!(f.offer, setup::Offer::Of(_))).map(|f| {
            let key = f.key;
            let input = cx.new(|cx| InputState::new(window, cx).default_value(f.text));
            let typed = cx.subscribe_in(&input, window, move |this, input, event, window, cx| match event {
                InputEvent::Change if input.focus_handle(cx).is_focused(window) => {
                    // One step of undo and one run for a number, not for each digit.
                    let later = cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(PAUSE).await;
                        // Later, because `apply_form` ends this task.
                        let _ = this.update_in(cx, |_, window, cx| cx.defer_in(window, |this: &mut Schem, window, cx| this.apply_form(window, cx)));
                    });
                    this.sim.form.typed = Some(later);
                }
                InputEvent::PressEnter { .. } => {
                    this.apply_form(window, cx);
                    if this.sim.form.wrong.is_none() {
                        this.run(window, cx);
                    }
                }
                InputEvent::Blur => this.apply_form(window, cx),
                _ => {}
            });
            (key, input, typed)
        }).collect();
        cx.notify();
    }

    /// Takes over what was typed into the fields.
    pub fn apply_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sim.form.typed = None;
        let typed: Vec<(&'static str, SharedString)> = self.sim.form.inputs.iter().map(|(k, i, _)| (*k, i.read(cx).value())).collect();
        let before = self.form_fields();
        self.sim.form.wrong = None;
        for (key, text) in typed {
            if before.iter().any(|f| f.key == key && f.text != text.trim()) {
                self.set_form(key, &text, window, cx);
            }
        }
        cx.notify();
    }
    pub fn set_form(&mut self, key: &'static str, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.sim.form.open {
            Some(Open::Analysis(i)) => {
                let mut all = self.stage.ed.schematic().analyses.clone();
                let Some(s) = all.get_mut(i) else { return };
                if setup::set(&mut s.analysis, key, text) {
                    self.act(window, cx, |s| s.ed.set_analyses(all));
                } else {
                    self.sim.form.wrong = Some((key, "Write a number, such as 10m or 1meg".into()));
                }
            }
            Some(Open::Steps(id)) => {
                let Some((_, mut steps)) = self.steps().into_iter().find(|s| s.0 == id) else { return };
                if key == "what" { steps.what = text.trim().into() } else { steps.values = text.trim().into() }
                match steps.write() {
                    Ok(line) => self.act(window, cx, |s| s.ed.set_text(id, &line)),
                    Err(why) => self.sim.form.wrong = Some((key, why)),
                }
            }
            None => {}
        }
        cx.notify();
    }

    /// Keeps the fields under the bar as the circuit is, after undo or an edit of the text.
    pub(super) fn fill_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.form_fields();
        let inputs = fields.iter().filter(|f| !matches!(f.offer, setup::Offer::Of(_))).map(|f| f.key);
        // Another analysis has taken its place, or none.
        if self.sim.form.open.is_some() && !inputs.eq(self.sim.form.inputs.iter().map(|i| i.0)) {
            self.sim.form = Form::default();
        }
        for (key, input, _) in &self.sim.form.inputs {
            let Some(f) = fields.iter().find(|f| f.key == *key) else { continue };
            input.update(cx, |i, cx| {
                if i.value().as_ref() != f.text && !i.focus_handle(cx).is_focused(window) {
                    i.set_value(f.text.clone(), window, cx);
                }
            });
        }
    }
}
