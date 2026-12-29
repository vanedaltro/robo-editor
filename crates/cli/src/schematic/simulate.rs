//! Simulates the open schematic, and asks before a circuit may do more than be simulated.

use super::card::Card;
use super::{Doc, Pane};
use crate::app::{App, Incoming, Tone, View};
use crate::assistant::About;
use crate::picker::{Item, Pick};
use anyhow::Result;
use solder_core::pins::Severity;
use solder_core::schematic::nets;
use solder_core::schematic::netlist::{Netlist, Target};
use solder_core::schematic::{LabelKind, Point, pt};
use solder_core::spice::{self, Event, Failure, Job, Permission, PlotKind, Problem, Progress, Results, Running, Trust, deck, value};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use termite::Session;

/// A simulation on its way.
pub struct Run {
    running: Running,
    path: PathBuf,
    netlist: Arc<Netlist>,
    started: Instant,
    progress: Option<Progress>,
}

/// What the last simulation said, with the circuit it was about.
pub struct Done {
    pub results: Arc<Results>,
    pub netlist: Arc<Netlist>,
}

/// What the user allowed for a circuit, which ends with this session. It is good for exactly
/// what was on the screen: anything else in the circuit that could do harm asks again.
#[derive(Clone, Copy, Debug, Default)]
pub struct Allowed {
    trust: Trust,
    stakes: u64,
}

/// The parts of a circuit that permissions are about, as one number.
fn stakes(text: &str, folder: &Path) -> u64 {
    let deck = deck::prepare(text, folder, Trust { programs: true, files: true });
    let mut h = DefaultHasher::new();
    // Elements that are drawn can do nothing without one of these lines.
    let own = deck.lines.iter().filter(|l| l.file.is_some() || l.text.trim_start().starts_with('.'));
    own.for_each(|l| (&l.text, &l.file).hash(&mut h));
    deck.control.hash(&mut h);
    for path in deck.veriloga.iter().map(|v| &v.0).chain(&deck.compiled) {
        // Anything but a file, such as a pipe, could make this wait for ever.
        (path, path.is_file().then(|| std::fs::read(path).ok())).hash(&mut h);
    }
    h.finish()
}

/// What the question shows: what the simulator missed, and all that would run.
fn at_stake(problems: &[Problem], text: &str, folder: &Path, trust: Trust, programs: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    for p in problems {
        let line = p.line.and_then(|l| text.lines().nth(l)).unwrap_or("");
        match &p.needs {
            Some(Permission::File(f)) if !programs => out.extend([f.display().to_string(), line.into()]),
            Some(Permission::Programs) if programs && !line.is_empty() => out.push(line.into()),
            _ => {}
        }
    }
    if programs {
        let deck = deck::prepare(text, folder, Trust { programs: true, ..trust });
        out.extend(deck.control.iter().cloned());
        out.extend(deck.veriloga.iter().map(|v| v.0.display().to_string()));
        out.extend(deck.compiled.iter().map(|c| c.display().to_string()));
    }
    let mut seen = Vec::new();
    out.retain(|l| !l.trim().is_empty() && !seen.contains(l) && { seen.push(l.clone()); true });
    out.join("\n")
}

/// A number short enough for a drawing.
pub fn short(v: f64, unit: &str) -> String {
    // What is left of zero after rounding is of no interest.
    let v = if v.abs() < 1e-12 { 0. } else { v };
    let text = value::show(value::parse(&value::format_with(v, 3)).unwrap_or(v), unit);
    text.replace(' ', "")
}

impl Doc {
    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// The last results, if they are about the circuit as it is now.
    pub fn current(&mut self) -> Option<&Done> {
        let now = self.ed.netlist();
        self.done.as_ref().filter(|d| d.netlist.text == now.text)
    }

    /// Where something from the code is in the drawing.
    pub fn place_of(&self, target: Target) -> Option<(usize, Point)> {
        let id = match target {
            Target::Part(id) | Target::Field { part: id, .. } | Target::Directive(id) => id,
            _ => return None,
        };
        let find = |s: &solder_core::schematic::Sheet| s.part(id).map(|p| p.at).or(s.directives.iter().find(|d| d.id == id).map(|d| d.at));
        self.ed.schematic().sheets.iter().enumerate().find_map(|(i, s)| Some((i, find(s)?)))
    }

    /// What the simulator found wrong with the circuit as it is now, with the place in the drawing.
    pub fn problems(&mut self) -> Vec<(Problem, Option<Target>)> {
        self.current().map(|d| d.results.problems.iter().map(|p| (p.clone(), d.netlist.trace(p))).collect()).unwrap_or_default()
    }

    /// The state at rest, written into the drawing. Only the main sheet has one: another one
    /// has a state for each part that stands for it.
    pub fn readings(&mut self, currents: bool) -> Vec<(f32, f32, String)> {
        if self.ed.sheet_index() != 0 {
            return Vec::new();
        }
        let Some(op) = self.current().and_then(|d| d.results.operating()) else { return Vec::new() };
        let n = self.ed.netlist();
        let sheet = self.ed.sheet();
        let mut out = Vec::new();
        let in_bus: std::collections::HashSet<&str> = n.connections[0].nets.iter().flat_map(|b| &b.bits).map(|b| n.net_name(0, *b)).collect();
        for net in n.connections[0].nets.iter().filter(|n| n.name != "0") {
            let bits: Option<Vec<f64>> = net.bits.iter().map(|b| op.net(n.net_name(0, *b))).collect();
            let text = match bits {
                Some(v) if !v.is_empty() => nets::number(&v, nets::high(sheet, net)),
                // Those of a bus have its number.
                _ if net.wires.is_empty() && net.labels.is_empty() && in_bus.contains(net.name.as_str()) => continue,
                _ => match op.net(&net.name) {
                    Some(v) => short(v, "V"),
                    None => continue,
                },
            };
            // In the middle of the longest wire is the most room.
            let long = |w: &solder_core::schematic::Wire| (w.to.x - w.from.x).abs() * 2 + (w.to.y - w.from.y).abs();
            let wire = net.wires.iter().filter_map(|w| sheet.wire(*w)).max_by_key(|w| (long(w), std::cmp::Reverse(w.id)));
            let label = net.labels.iter().filter_map(|l| sheet.label(*l)).find(|l| l.kind == LabelKind::Power).map(|l| (l.at.x as f32, l.at.y as f32));
            let pin = || net.pins.iter().find_map(|(id, pin)| sheet.part(*id)?.pins(self.ed.library().get(&sheet.part(*id)?.symbol)?).nth(*pin)).map(|p| (p.x as f32, p.y as f32));
            let at = wire.map(|w| ((w.from.x + w.to.x) as f32 / 2., (w.from.y + w.to.y) as f32 / 2.));
            if let Some((x, y)) = at.or(label).or_else(pin) {
                out.push((x, y, text));
            }
        }
        for p in sheet.parts.iter().filter(|_| currents) {
            // Most parts without a current are capacitors, where nobody expects one.
            if let Some(i) = n.current(&op, p.id).filter(|i| i.abs() >= 1e-12) {
                out.push((p.at.x as f32 + 1.5, p.at.y as f32 + 1., short(i, "A")));
            }
        }
        out
    }

    /// The current and power of a part at rest, in words.
    pub fn at_rest(&mut self, id: u32) -> Option<String> {
        let d = self.current()?;
        let op = d.results.operating()?;
        let current = d.netlist.current(&op, id)?;
        let power = d.netlist.spice_name(id).and_then(|n| op.power(n)).map(|p| format!(", {}", value::show(p, "W"))).unwrap_or_default();
        Some(format!("{}{power}", value::show(current, "A")))
    }
}

impl App {
    pub fn choose_simulator(&mut self, session: &mut Session) -> Result<()> {
        let now = self.desk.simulator.name();
        let items = spice::all().iter().map(|s| Item::new(s.name(), if s.name() == now { format!("{} (in use)", s.about()) } else { s.about().into() }, Pick::Simulator(s.name()))).collect();
        self.pick("Simulate schematics with", items, session)
    }
    pub fn use_simulator(&mut self, name: &str) {
        let Some(s) = spice::named(name) else { return };
        self.desk.simulator = s;
        match spice::choose(name) {
            Ok(()) => self.say(format!("Schematics are simulated with {name} now. F5 starts it."), Tone::Plain),
            Err(e) => self.say(format!("Schematics are simulated with {name} until you quit. The choice could not be stored: {e}"), Tone::Error),
        }
    }

    /// Whether the open schematic runs with the program, and which pins they share.
    pub fn switch_beside(&mut self) {
        self.settle_move();
        let board = self.project.board;
        let Some(doc) = self.desk.doc() else { return };
        doc.ed.edit(|s| s.beside = !s.beside);
        let s = doc.ed.schematic().clone();
        if !s.beside {
            return self.say("The program runs without this circuit from the next simulation on. Ctrl+S saves it.", Tone::Plain);
        }
        match solder_core::beside::plan(&s, "", doc.folder(), board) {
            Ok(plan) => {
                let pins: Vec<String> = plan.pins.iter().map(|(g, _)| board.pin(*g)).collect();
                self.say(format!("From the next simulation on, the program has {} of this circuit. Ctrl+S saves it, F5 in the code starts it.", pins.join(", ")), Tone::Success);
            }
            Err(e) => self.say(format!("This cannot run with the program yet: {e}."), Tone::Warning),
        }
    }

    /// What a circuit does at this moment beside the program.
    pub fn show_beside(&mut self, seen: &solder_core::beside::Seen) {
        let path = self.project.root.join(&seen.file);
        let Some(at) = self.desk.docs.iter().position(|d| d.path == path) else { return };
        let doc = &mut self.desk.docs[at];
        // There are more frames than pictures.
        if doc.done.as_ref().is_some_and(|d| Arc::ptr_eq(&d.results, &seen.results)) {
            return;
        }
        let netlist = doc.live.get_or_insert_with(|| doc.ed.netlist()).clone();
        let drawing = doc.ed.schematic().clone();
        doc.waves.renew(&seen.results, |p| crate::spice::usual(p, Some(&drawing)).0);
        // The first curves show themselves, as after a simulation.
        let first = doc.done.is_none() && !seen.results.plots.is_empty();
        doc.done = Some(Done { results: seen.results.clone(), netlist });
        if first && at == self.desk.at && !self.desk.curves {
            self.desk.curves = true;
            self.fit_drawing();
        }
    }
    pub fn beside_over(&mut self) {
        self.desk.docs.iter_mut().for_each(|d| d.live = None);
    }

    /// F5: simulates, or stops the simulation.
    pub fn simulate_schematic(&mut self) {
        if let Some(run) = &self.desk.run {
            run.running.cancel();
            return self.say("Stopping the simulation.", Tone::Plain);
        }
        self.settle_move();
        if !self.take_code() {
            return self.say("The marked line of the code does not fit the drawing. Correct it first, or Esc in the code brings the old text back.", Tone::Error);
        }
        let simulator = self.desk.simulator.clone();
        let Some(doc) = self.desk.doc() else { return };
        if !doc.ed.schematic().analyses.iter().any(|a| a.on) {
            doc.card = Some(Card::analyses(&doc.ed.schematic().analyses));
            self.desk.pane = Pane::Drawing;
            return self.say("Choose what to simulate: a adds an analysis, Space switches one on. Then F5.", Tone::Hint);
        }
        let netlist = doc.ed.netlist();
        let mut job = Job::new(netlist.text.clone(), doc.folder());
        if doc.allowed.trust != Trust::default() && doc.allowed.stakes == stakes(&netlist.text, doc.folder()) {
            job.trust = doc.allowed.trust;
        }
        let path = doc.path.clone();
        let name = simulator.name();
        let send = self.sender(4, Incoming::Spice);
        let running = spice::start(simulator, job, send);
        self.desk.run = Some(Run { running, path, netlist, started: Instant::now(), progress: None });
        self.say(format!("Simulating with {name}. F5 stops it."), Tone::Plain);
    }

    /// How far the simulation is, for the title.
    pub fn simulation_progress(&self) -> Option<String> {
        let run = self.desk.run.as_ref()?;
        Some(match &run.progress {
            Some(p) => format!("Simulating {:.0}% {}", p.done * 100., p.what),
            None => "Simulating...".into(),
        })
    }

    pub fn on_simulated(&mut self, event: Event, session: &mut Session) -> Result<()> {
        let result = match event {
            Event::Progress(p) => {
                if let Some(r) = &mut self.desk.run {
                    r.progress = Some(p);
                }
                return Ok(());
            }
            Event::Finished(r) => r,
        };
        let Some(run) = self.desk.run.take() else { return Ok(()) };
        let results = match result {
            Ok(r) => r,
            Err(Failure::Stopped) => {
                self.say("The simulation was stopped.", Tone::Plain);
                return Ok(());
            }
            Err(Failure::Unavailable(u)) => {
                if let Some(doc) = self.desk.docs.iter_mut().find(|d| d.path == run.path) {
                    let more = "Drawing, checking, the SPICE code and saving work without it.";
                    doc.card = Some(Card::Read { title: "Cannot simulate. Esc closes".into(), text: format!("{}.\n{}\n{more}", u.what.trim_end_matches('.'), u.install) });
                    self.desk.pane = Pane::Drawing;
                }
                self.say(u.to_string(), Tone::Error);
                return if self.view == View::Schematic { self.focus_editor(session) } else { Ok(()) };
            }
        };
        let seconds = run.started.elapsed().as_secs_f32();
        let Some(at) = self.desk.docs.iter().position(|d| d.path == run.path) else { return Ok(()) };
        let mut summary = summary(&results, seconds);
        // Solder's own check says it better than the simulator, if it found something too.
        let own = self.desk.docs[at].ed.findings().iter().find(|f| f.severity == Severity::Error).map(|f| f.message.clone());
        if let Some(own) = own.filter(|_| results.failed()) {
            summary = (format!("Cannot simulate this yet: {own}"), Tone::Error);
        }
        let needs = results.problems.iter().find_map(|p| p.needs.clone());
        let problems = results.problems.clone();
        let doc = &mut self.desk.docs[at];
        let drawing = doc.ed.schematic().clone();
        doc.waves.renew(&results, |p| crate::spice::usual(p, Some(&drawing)).0);
        // The first curves show themselves, if there is room. After that the user decides.
        let first = doc.done.is_none() && results.plots.iter().any(|p| p.axis.is_some());
        doc.done = Some(Done { results: Arc::new(results), netlist: run.netlist.clone() });
        if first && at == self.desk.at && !self.desk.curves {
            self.desk.curves = true;
            self.fit_drawing();
        }
        self.say(summary.0, summary.1);
        // Only about what is on the screen. Elsewhere the message has to do.
        if let Some(needs) = needs
            && self.view == View::Schematic
            && at == self.desk.at
            && self.prompt.is_none()
            && !self.popup.open
        {
            return self.ask_permission(at, &needs, &problems, &run.netlist, session);
        }
        Ok(())
    }

    fn ask_permission(&mut self, at: usize, needs: &Permission, problems: &[Problem], n: &Netlist, session: &mut Session) -> Result<()> {
        let doc = &self.desk.docs[at];
        let programs = *needs == Permission::Programs;
        let mut trust = doc.allowed.trust;
        let stakes = stakes(&n.text, doc.folder());
        if doc.allowed.stakes != stakes {
            trust = Trust::default();
        }
        // Allowed before, so asking again would lead nowhere.
        if if programs { trust.programs } else { trust.files } {
            return Ok(());
        }
        if programs { trust.programs = true } else { trust.files = true }
        let shown = at_stake(problems, &n.text, doc.folder(), doc.allowed.trust, programs);
        let about = About::Simulate { file: self.relative(&doc.path), programs, shown, path: doc.path.clone(), allowed: Allowed { trust, stakes } };
        self.put(about, None, session)
    }

    /// The user said yes to exactly what was shown.
    pub fn allow_simulation(&mut self, path: &Path, allowed: Allowed) {
        if let Some(doc) = self.desk.docs.iter_mut().find(|d| d.path == path) {
            doc.allowed = allowed;
            self.simulate_schematic();
        }
    }

    /// Goes to what a problem of the simulation is about.
    pub fn show_problem(&mut self, ix: usize) {
        let Some((p, target)) = self.desk.doc().and_then(|d| d.problems().into_iter().nth(ix)) else { return };
        match target {
            Some(t) => self.reveal(Some(t)),
            None => self.desk.drawing.read(|d| d.follow()),
        }
        let detail = p.detail.map(|d| format!(" ({d})")).unwrap_or_default();
        self.say(format!("{}{detail}", p.message), if p.severity == Severity::Error { Tone::Error } else { Tone::Warning });
    }

    /// V: voltages, then currents too, then neither.
    pub fn next_readings(&mut self) {
        let has = self.desk.doc().is_some_and(|d| d.current().is_some_and(|d| d.results.operating().is_some()));
        if !has {
            return self.say("There are no values for the circuit as it is now. F5 simulates it; .op computes the state at rest.", Tone::Hint);
        }
        self.desk.rest = (self.desk.rest + 1) % 3;
        self.say(["Values at rest are hidden.", "Voltages at rest. V adds the currents.", "Voltages and currents at rest. V hides them."][self.desk.rest as usize], Tone::Hint);
    }
}

/// One line about a simulation. A mistake says more than the time it took.
fn summary(r: &Results, seconds: f32) -> (String, Tone) {
    let errors = r.problems.iter().filter(|p| p.severity == Severity::Error).count();
    let first = r.problems.iter().find(|p| errors == 0 || p.severity == Severity::Error);
    let mut kinds: Vec<&str> = r.plots.iter().map(|p| word(p.kind)).collect();
    kinds.dedup();
    let more = |n: usize| if n > 1 { format!(" f goes through all {n}.") } else { String::new() };
    match first {
        Some(p) => (format!("{}.{}", p.message.trim_end_matches(['.', ':']), more(r.problems.len())), if errors > 0 { Tone::Error } else { Tone::Warning }),
        None if kinds.is_empty() => ("The simulation gave no result. A chooses what to simulate.".into(), Tone::Warning),
        None => (format!("Simulated in {seconds:.1} s: {}.", kinds.join(", ")), Tone::Success),
    }
}

pub fn word(kind: PlotKind) -> &'static str {
    match kind {
        PlotKind::Op => "at rest",
        PlotKind::Dc => "over a source",
        PlotKind::Ac => "over frequency",
        PlotKind::Tran => "over time",
        PlotKind::Noise => "noise",
        PlotKind::NoiseTotal => "noise in total",
        PlotKind::Tf => "gain at rest",
    }
}

/// Marks for the drawing: what the check and the simulator found on this sheet.
pub fn faults(doc: &mut Doc) -> Vec<(Point, Severity)> {
    let sheet = doc.ed.sheet_index();
    let mut out: Vec<(Point, Severity)> = doc.ed.findings().iter().filter(|f| f.sheet == sheet).filter_map(|f| Some((f.at?, f.severity))).collect();
    for (p, target) in doc.problems() {
        if let Some((s, at)) = target.and_then(|t| doc.place_of(t)) {
            // Beside the part, so that its symbol can still be read. One mark is enough.
            if s != sheet || out.iter().any(|(p, _)| *p == at) {
                continue;
            }
            out.push((pt(at.x - 1, at.y - 1), p.severity));
        }
    }
    out
}
