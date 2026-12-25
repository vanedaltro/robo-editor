//! The second ESP32, which measures the first. Two boards are connected then, so
//! the rules here keep them apart: the instrument's port is only ever chosen by
//! the user, and the robot's program never goes there.

use crate::bench::parse_value;
use crate::live::Origin;
use crate::log::Tone;
use crate::scope::{Feed, Fire, Held, Tip, beat};
use crate::session::{Next, Task, drain};
use crate::workspace::{BottomTab, Workspace};
use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui::{AppContext as _, Context, Entity, SharedString, Subscription, Window};
use gpui_component::WindowExt as _;
use gpui_component::input::{InputEvent, InputState};
use solder_core::board::{self, BOARDS, Board, Chip};
use solder_core::capture::{Channels, Ns};
use solder_core::live::{self, Pins};
use solder_core::probe::{self, Capture, Divider, Event, Install, Mode, Probe, Range, Request, Samples, Trigger, same_port};
use solder_core::scope::from_probe;
use solder_core::serial::{self, Port};
use std::collections::BTreeMap;
use std::time::Duration;

pub enum Phase {
    Off,
    Connecting,
    Ready(Box<probe::Instrument>),
}

/// The capture on its way.
struct Armed {
    request: u16,
    /// Without it the picture has no trigger to show.
    triggered: bool,
    window: (Ns, Ns),
    /// The settings it was sent with.
    asked: (Fire, Ns, f64),
}

pub struct Instrument {
    /// Chosen by the user, and never filled in by Solder.
    pub port: Option<String>,
    pub board: &'static Board,
    pub phase: Phase,
    probe: Option<Probe>,
    /// Events of older connections carry an older number and are ignored.
    epoch: usize,
    /// Ports where the measuring firmware is, until they are unplugged.
    known: Vec<String>,

    pub analog: bool,
    pub digital_pins: Vec<u8>,
    pub analog_pins: Vec<u8>,
    /// Which pin of the robot board each probe pin is wired to.
    pub joined: BTreeMap<u8, u8>,
    pub top: Entity<InputState>,
    pub bottom: Entity<InputState>,
    pub divider: Result<Option<Divider>, &'static str>,

    armed: Option<Armed>,
    repeat: bool,
    pub progress: Option<(usize, usize)>,
    pub message: Option<(SharedString, Tone)>,
    /// What to know about the last capture.
    pub notes: Vec<String>,
    /// Shows safety, wiring and set-up instead of the signals.
    pub guide: bool,
    _changes: Vec<Subscription>,
}

/// Longest time that automatic mode waits for a trigger.
const PATIENCE: Duration = Duration::from_millis(700);

impl Instrument {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let mut input = |hint| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let (top, bottom) = (input("none"), input("none"));
        let changes = [&top, &bottom].map(|i| {
            cx.subscribe_in(i, window, |this, _, event, _, cx| {
                if let InputEvent::Change = event {
                    let s = &mut this.scope.second;
                    s.divider = divider(&s.top.read(cx).value(), &s.bottom.read(cx).value());
                    this.new_probe_settings(cx);
                }
            })
        });
        Self {
            port: None,
            board: &BOARDS[0],
            phase: Phase::Off,
            probe: None,
            epoch: 0,
            known: Vec::new(),
            analog: false,
            digital_pins: Vec::new(),
            analog_pins: Vec::new(),
            joined: BTreeMap::new(),
            top,
            bottom,
            divider: Ok(None),
            armed: None,
            repeat: false,
            progress: None,
            message: None,
            notes: Vec::new(),
            guide: true,
            _changes: changes.into(),
        }
    }

    pub fn ready(&self) -> Option<&probe::Instrument> {
        match &self.phase {
            Phase::Ready(i) => Some(i),
            _ => None,
        }
    }
    pub fn pins(&self) -> &[u8] {
        if self.analog { &self.analog_pins } else { &self.digital_pins }
    }
    pub fn capturing(&self) -> bool {
        self.armed.is_some()
    }
    pub fn ratio(&self) -> f64 {
        match self.divider {
            Ok(Some(d)) if self.analog => d.ratio(),
            _ => 1.,
        }
    }

    /// Whether a port belongs to the instrument, as far as Solder knows.
    pub fn owns(&self, port: &str) -> bool {
        owns(self.port.as_deref(), &self.known, port)
    }

    /// Whether the measuring firmware is there, and not only expected.
    pub fn found_at(&self, port: &str) -> bool {
        owns(None, &self.known, port)
    }

    fn remember(&mut self, port: &str) {
        if !self.known.iter().any(|k| same_port(k, port)) {
            self.known.push(port.into());
        }
    }

    /// A name can come back for another board, so what was known about it ends
    /// when it is unplugged.
    pub fn ports_changed(&mut self, ports: &[Port]) {
        let here = |p: &String| ports.iter().any(|x| same_port(&x.name, p));
        self.known.retain(here);
        if self.probe.is_none() && self.port.as_ref().is_some_and(|p| !here(p)) {
            self.port = None;
        }
    }

    /// Closes the port. The choices stay.
    pub fn close(&mut self) {
        self.epoch += 1;
        self.probe = None;
        self.phase = Phase::Off;
        self.armed = None;
        self.repeat = false;
        self.progress = None;
    }
}

fn owns(chosen: Option<&str>, known: &[String], port: &str) -> bool {
    chosen.into_iter().chain(known.iter().map(String::as_str)).any(|p| same_port(p, port))
}

/// Why `port` cannot be the instrument.
fn refuse_instrument(port: &str, robot: Option<&str>) -> Option<String> {
    let robot = robot.filter(|r| serial::is_real(r))?;
    same_port(robot, port).then(|| format!(
        "{port} is set as your robot board. If it really is the second ESP32, choose the robot's own port in the menu at the top first, or Simulated ESP32 if the robot is not connected."))
}

/// Why `port` cannot be the robot.
pub fn refuse_robot(port: &str) -> String {
    format!("{port} is your measuring board, and uploading would replace its program. To use it as a robot board again, unplug it, plug it in and choose it here first.")
}

/// Empty fields mean that the signal goes straight to the pin.
fn divider(top: &str, bottom: &str) -> Result<Option<Divider>, &'static str> {
    if top.trim().is_empty() && bottom.trim().is_empty() {
        return Ok(None);
    }
    match (parse_value(top), parse_value(bottom)) {
        (Some(top), Some(bottom)) if top >= 0. && bottom > 0. => Ok(Some(Divider { top, bottom })),
        _ => Err("Enter both resistors, such as 30k and 10k, or leave both empty."),
    }
}

/// The highest rate at which a picture of this length fits into the probe.
fn best_rate(i: &probe::Instrument, pins: usize, span: Ns) -> u32 {
    let memory = i.buffer_bytes as u64 / 2 / pins.max(1) as u64;
    // Both parts of the picture are rounded up to whole samples.
    let fits = memory.saturating_sub(4) as f64 / (span as f64 / 1e9);
    (fits as u32).clamp(1, i.highest_rate(pins).max(1))
}

/// The pin that a trigger looks at, and the settings around it.
struct Wanted<'a> {
    analog: bool,
    pins: &'a [u8],
    ratio: f64,
    span: Ns,
    pre: f64,
    trigger: Option<(u8, probe::When, f64)>,
    auto: bool,
}

fn request(w: &Wanted, i: &probe::Instrument) -> Result<Request, String> {
    let before = (w.span as f64 * w.pre) as Ns;
    let time = |ns: Ns| Duration::from_micros((ns.max(0) as u64).div_ceil(1000));
    let r = Request {
        mode: match w.analog {
            true => Mode::Analog { rate_hz: best_rate(i, w.pins.len(), w.span), range: Range::Full },
            false => Mode::Digital,
        },
        pins: w.pins.to_vec(),
        trigger: w.trigger.map(|(pin, when, level)| Trigger { pin, when, level: level / w.ratio, hysteresis: 0.05 }),
        before: if w.trigger.is_some() { time(before) } else { Duration::ZERO },
        after: time(if w.trigger.is_some() { w.span - before } else { w.span }).max(Duration::from_micros(1)),
        timeout: w.trigger.filter(|_| w.auto).map(|_| PATIENCE.max(time(w.span))),
    };
    r.check(i).map(|_| r)
}

/// A finished capture as the scope and the board drawing need it.
fn digest(c: &Capture, pins: &[u8], ratio: f64, joined: &BTreeMap<u8, u8>, triggered: bool, window: (Ns, Ns)) -> (Held, Pins) {
    let mut channels = from_probe(c, ratio);
    let order = |name: &str| pins.iter().position(|p| name == format!("GPIO{p}"));
    // The probe reports its pins in the order of its own table.
    channels.analog.sort_by_key(|c| order(&c.name));
    channels.digital.sort_by_key(|c| order(&c.name));
    let live = on_robot(live::from_probe(c), &channels, ratio, joined);
    let blind = match &c.samples { Samples::Digital(d) => d.blind.clone(), Samples::Analog(_) => Vec::new() };
    let trigger = (triggered && !c.quality.forced).then_some(0);
    (Held { channels: channels.into(), home: window, trigger, zero: 0, blind: blind.into() }, live)
}

/// Moves readings from the probe's pins to the robot's pins they are wired to.
/// The numbers printed on the two boards have nothing to do with each other.
fn on_robot(pins: Pins, channels: &Channels, ratio: f64, joined: &BTreeMap<u8, u8>) -> Pins {
    pins.into_iter().filter_map(|(gpio, mut p)| {
        let robot = *joined.get(&gpio)?;
        if let Some(v) = p.volts.as_mut() {
            *v *= ratio;
            p.high = *v >= 2.475;
        }
        p.pwm = channels.digital.iter().find(|c| c.name == format!("GPIO{gpio}")).and_then(beat);
        Some((robot, p))
    }).collect()
}

impl Workspace {
    // ---- Choosing and connecting

    pub fn choose_instrument(&mut self, port: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(why) = refuse_instrument(&port, self.session.port.as_deref()) {
            return self.notify_error(why, window, cx);
        }
        let s = &mut self.scope.second;
        if s.port.as_ref() != Some(&port) {
            s.close();
            s.message = None;
        }
        s.port = Some(port);
        cx.notify();
    }

    fn say(&mut self, text: impl Into<SharedString>, tone: Tone) {
        self.scope.second.message = Some((text.into(), tone));
    }

    pub fn connect_instrument(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.scope.second.port.clone() else {
            return self.notify_error("Choose the port of the second ESP32 first.", window, cx);
        };
        if let Some(why) = refuse_instrument(&port, self.session.port.as_deref()) {
            return self.notify_error(why, window, cx);
        }
        if self.installing_probe() {
            return self.notify_error("The installation is using the port. Try again when it finishes.", window, cx);
        }
        let s = &mut self.scope.second;
        s.close();
        s.phase = Phase::Connecting;
        s.message = None;
        let epoch = s.epoch;
        let (tx, mut rx) = unbounded();
        s.probe = Some(Probe::open(&port, move |e| drop(tx.unbounded_send(e))));
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                let batch = drain(first, &mut rx);
                let ok = this.update(cx, |this, cx| {
                    for e in batch {
                        // An event can close the connection it came from.
                        if this.scope.second.epoch != epoch {
                            return false;
                        }
                        this.on_probe(e, cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn disconnect_instrument(&mut self, cx: &mut Context<Self>) {
        self.scope.second.close();
        cx.notify();
    }

    fn on_probe(&mut self, event: Event, cx: &mut Context<Self>) {
        let s = &mut self.scope.second;
        let current = |n: u16| s.armed.as_ref().is_some_and(|a| a.request == n);
        match event {
            Event::Connected(i) => {
                if let Some(p) = s.port.clone() {
                    s.remember(&p);
                }
                s.board = board::by_id(&i.board).unwrap_or(s.board);
                s.digital_pins.retain(|p| i.digital.contains(p));
                s.analog_pins.retain(|p| i.analog.contains(p));
                if s.digital_pins.is_empty() {
                    s.digital_pins.extend(i.digital.first());
                }
                if s.analog_pins.is_empty() {
                    s.analog_pins.extend(i.analog.first());
                }
                s.phase = Phase::Ready(Box::new(i));
                s.guide = false;
                self.scope.feed = Feed::Instrument;
                self.new_probe_settings(cx);
            }
            Event::Outdated { .. } => {
                if let Some(p) = s.port.clone() {
                    s.remember(&p);
                }
                s.close();
                s.guide = true;
                self.say("The measuring board has the firmware of another Solder version. Press Install firmware, then connect again.", Tone::Error);
            }
            Event::Progress { request, received, total } if current(request) => s.progress = Some((received, total)),
            Event::Captured(n, c) if current(n) => self.on_capture(c, cx),
            Event::NoTrigger { request, .. } if current(request) => self.arm(false, cx),
            Event::Stopped(n) if current(n) => (s.armed, s.progress) = (None, None),
            Event::Failed { request, message } if current(request) => {
                (s.armed, s.progress, s.repeat) = (None, None, false);
                self.say(message, Tone::Error);
            }
            Event::Lost(why) => {
                s.close();
                s.guide = true;
                self.say(why, Tone::Error);
            }
            _ => {}
        }
    }

    // ---- Installing

    pub fn installing_probe(&self) -> bool {
        self.session.job.as_ref().is_some_and(|j| j.task == Task::Probe)
    }

    /// Prepares the firmware and asks before it replaces what is on the board.
    pub fn install_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if self.busy() {
            return self.notify_error("Wait until the current job has finished.", window, cx);
        }
        let robot = self.session.port.clone().filter(|p| serial::is_real(p));
        let s = &self.scope.second;
        let port = s.port.clone().unwrap_or_default();
        let install = match Install::new(&root.join(".solder/probe"), s.board, &port, robot.as_deref()) {
            Ok(i) => i,
            Err(e) => return self.notify_error(format!("{e:#}"), window, cx),
        };
        let (weak, text) = (cx.weak_entity(), install.confirmation());
        let install = std::rc::Rc::new(std::cell::RefCell::new(Some(install)));
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (weak, install) = (weak.clone(), install.clone());
            alert.confirm().title("Is this the second ESP32?").description(text.clone()).ok_text("Install").cancel_text("Cancel")
                .on_ok(move |_, window, cx| {
                    if let Some(i) = install.take() {
                        // Later, because this dialog still has to close and another may open.
                        let weak = weak.clone();
                        window.defer(cx, move |window, cx| drop(weak.update(cx, |this, cx| this.run_install(i, window, cx))));
                    }
                    true
                })
        });
    }

    fn run_install(&mut self, install: Install, window: &mut Window, cx: &mut Context<Self>) {
        // Either port may have been changed while the question was open.
        let same = self.scope.second.port.as_ref() == Some(&install.port);
        if !same || refuse_instrument(&install.port, self.session.port.as_deref()).is_some() || self.busy() {
            return self.notify_error("The ports changed in the meantime. Nothing was installed. Check them and try again.", window, cx);
        }
        self.scope.second.close();
        self.scope.second.message = None;
        self.bottom = BottomTab::Output;
        self.session.output.clear();
        let root = install.project.root.clone();
        match install.confirmed() {
            Ok(steps) => {
                let port = self.scope.second.port.clone().unwrap_or_default();
                self.scope.second.remember(&port);
                self.run_job(Task::Probe, steps, root, window, cx);
            }
            Err(m) => self.missing_tool(m, Next::Probe, window, cx),
        }
    }

    /// The user chose this port and asked for the firmware, so the next step is to use it.
    pub fn probe_installed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scope.feed = Feed::Instrument;
        self.show_scope(cx);
        self.connect_instrument(window, cx);
    }

    /// Why debugging could reach the wrong board. The debugger finds its board
    /// by itself, and two of the same kind look alike.
    pub fn debugger_may_confuse(&self, needs_port: bool) -> Option<String> {
        let robot = self.board().chip;
        let port = self.session.ports.iter().find(|p| {
            // Newer chips have a debug interface in the same USB connector.
            (self.scope.second.owns(&p.name) || self.plugged.measures(&p.name)) && (needs_port || robot != Chip::Esp32 && p.description.contains("built-in"))
        })?;
        Some(format!("Unplug your measuring board ({}) before you debug. The debugger looks for a board by itself and could write the robot's program to the wrong one.", port.name))
    }

    // ---- Capturing

    pub fn toggle_probe_pin(&mut self, pin: u8, cx: &mut Context<Self>) {
        let s = &mut self.scope.second;
        let pins = if s.analog { &mut s.analog_pins } else { &mut s.digital_pins };
        match pins.iter().position(|p| *p == pin) {
            Some(ix) => drop(pins.remove(ix)),
            None => pins.push(pin),
        }
        pins.sort();
        self.new_probe_settings(cx);
    }

    pub fn set_probe_kind(&mut self, analog: bool, cx: &mut Context<Self>) {
        self.scope.second.analog = analog;
        self.new_probe_settings(cx);
    }

    pub fn join_probe_pin(&mut self, pin: u8, robot: Option<u8>, cx: &mut Context<Self>) {
        let joined = &mut self.scope.second.joined;
        match robot {
            Some(r) => drop(joined.insert(pin, r)),
            None => drop(joined.remove(&pin)),
        }
        self.new_probe_settings(cx);
    }

    /// Other pins or resistors make the last capture wrong, so it goes.
    pub fn new_probe_settings(&mut self, cx: &mut Context<Self>) {
        self.stop_capture(cx);
        self.live.forget(Origin::Instrument);
        let s = &mut self.scope.second;
        s.notes.clear();
        let facts = self.facts.borrow();
        let tips = s.pins().iter().map(|p| {
            let name = match s.joined.get(p) {
                Some(r) => format!("GPIO{p} on {}", facts.report.label(*r).unwrap_or_else(|| format!("robot {r}"))),
                None => format!("GPIO{p}"),
            };
            (Tip::Pin(*p), name, s.analog)
        }).collect();
        drop(facts);
        self.scope.instrument.set_tips(tips);
        cx.notify();
    }

    pub fn start_capture(&mut self, cx: &mut Context<Self>) {
        self.scope.second.repeat = !self.scope.instrument.single;
        self.arm(true, cx);
    }

    /// Sends one request. Without `triggered` it captures at once.
    fn arm(&mut self, triggered: bool, cx: &mut Context<Self>) {
        cx.notify();
        let (s, bank) = (&mut self.scope.second, &self.scope.instrument);
        (s.armed, s.progress) = (None, None);
        let (Phase::Ready(i), Some(probe)) = (&s.phase, &s.probe) else {
            return self.say("Connect the measuring board first.", Tone::Error);
        };
        // The probe does one at a time, and the older one may wait forever.
        probe.cancel();
        if let Err(why) = s.divider && s.analog {
            return self.say(why, Tone::Error);
        }
        let fire = bank.fire;
        let trigger = fire.on.filter(|_| triggered).and_then(|id| match bank.channel(id)?.tip {
            Tip::Pin(p) => Some((p, fire.when, fire.level)),
            Tip::Point(_) => None,
        });
        // One picture on request waits as long as it takes.
        let auto = fire.auto && !bank.single;
        let wanted = Wanted { analog: s.analog, pins: s.pins(), ratio: s.ratio(), span: bank.span, pre: bank.pre, trigger, auto };
        let before = if trigger.is_some() { (bank.span as f64 * bank.pre) as Ns } else { 0 };
        match request(&wanted, i) {
            Ok(r) => {
                let request = probe.arm(r);
                s.armed = Some(Armed { request, triggered: trigger.is_some(), window: (-before, bank.span - before), asked: (fire, bank.span, bank.pre) });
                s.message = None;
            }
            Err(why) => {
                s.repeat = false;
                self.say(why, Tone::Error);
            }
        }
    }

    pub fn stop_capture(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.scope.second;
        s.repeat = false;
        s.progress = None;
        s.armed = None;
        if let Some(p) = &s.probe {
            p.cancel();
        }
        cx.notify();
    }

    /// A probe that waits for the old trigger would make the screen lie about it.
    pub fn renew_capture(&mut self, cx: &mut Context<Self>) {
        let b = &self.scope.instrument;
        let now = (b.fire, b.span, b.pre);
        if self.scope.second.armed.as_ref().is_some_and(|a| a.asked != now) {
            self.arm(true, cx);
        }
    }

    /// Captures now instead of waiting for the trigger.
    pub fn force_capture(&mut self) {
        if let Some(p) = &self.scope.second.probe {
            p.force();
        }
    }

    fn on_capture(&mut self, capture: Capture, cx: &mut Context<Self>) {
        let s = &mut self.scope.second;
        let Some(a) = s.armed.take() else { return };
        s.progress = None;
        s.notes = capture.notes();
        let (pins, ratio, joined, epoch) = (s.pins().to_vec(), s.ratio(), s.joined.clone(), s.epoch);
        let work = cx.background_executor().spawn(async move { digest(&capture, &pins, ratio, &joined, a.triggered, a.window) });
        let settings = self.scope.instrument.channels.clone();
        cx.spawn(async move |this, cx| {
            let (held, pins) = work.await;
            let _ = this.update(cx, |this, cx| {
                let bank = &mut this.scope.instrument;
                // Other pins were chosen while this was on its way.
                let same = bank.channels.iter().map(|c| c.id).eq(settings.iter().map(|c| c.id));
                if !same || this.scope.second.epoch != epoch {
                    return;
                }
                bank.show(held);
                if !pins.is_empty() {
                    this.live.take(Origin::Instrument, pins, solder_core::clock::Instant::now());
                }
                this.refresh_scope(cx);
                if this.scope.second.repeat {
                    this.arm(true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::probe::{Analog, AnalogChannel, Calibration, Digital, DigitalChannel, Quality, When};

    fn instrument() -> probe::Instrument {
        probe::Instrument {
            board: "esp32-devkit-v1".into(), chip: Chip::Esp32, firmware: 1, cores: 2, mac: String::new(), clock_hz: 240_000_000,
            buffer_bytes: 60_000, adc_min_hz: 20_000, adc_max_hz: 200_000, link_bytes: 90_000,
            digital: vec![18, 19, 21], analog: vec![34, 35, 32], test_pin: 4,
        }
    }

    fn capture(samples: Samples) -> Capture {
        Capture { samples, quality: Quality {
            rate_hz: 1e6, measured_over: Duration::from_millis(1), shortest_pulse_ns: Some(500), lost: 0, truncated: false,
            forced: false, calibration: Calibration::Factory, range: (0., 3.1),
        } }
    }

    #[test]
    fn the_robots_port_can_never_become_the_instruments() {
        assert!(refuse_instrument("/dev/cu.usb1", Some("/dev/cu.usb1")).is_some());
        assert!(refuse_instrument("/dev/tty.usb1", Some("/dev/cu.usb1")).is_some(), "the same port under its other name");
        assert!(refuse_instrument("/dev/cu.usb2", Some("/dev/cu.usb1")).is_none());
        assert!(refuse_instrument("/dev/cu.usb1", Some(serial::SIMULATOR)).is_none());
        assert!(refuse_instrument("/dev/cu.usb1", None).is_none());
    }

    #[test]
    fn a_port_belongs_to_the_instrument_when_chosen_or_once_seen() {
        let known = vec!["/dev/cu.old".to_string()];
        assert!(owns(Some("/dev/cu.new"), &known, "/dev/tty.new"));
        assert!(owns(Some("/dev/cu.new"), &known, "/dev/cu.old"), "it still has the measuring firmware");
        assert!(!owns(None, &[], "/dev/cu.new"));
    }

    #[test]
    fn every_time_scale_gives_a_request_the_probe_accepts() {
        let i = instrument();
        for pins in [&[34][..], &[32, 34, 35]] {
            for exp in 3..=10 {
                for m in [1, 2, 5] {
                    let span = m * 10i64.pow(exp);
                    for trigger in [None, Some((34, When::Rising, 6.6))] {
                        let w = Wanted { analog: true, pins, ratio: 4., span, pre: 0.3, trigger, auto: true };
                        let r = request(&w, &i).unwrap_or_else(|e| panic!("{span} ns, {pins:?}: {e}"));
                        assert_eq!(r.trigger.map(|t| t.level), trigger.map(|_| 1.65), "the probe compares volts at its pin");
                        assert_eq!(r.timeout.is_some(), trigger.is_some());
                    }
                }
            }
        }
    }

    #[test]
    fn a_trigger_level_the_pin_cannot_reach_is_refused() {
        let w = Wanted { analog: true, pins: &[34], ratio: 1., span: 1_000_000, pre: 0.5, trigger: Some((34, When::Rising, 5.)), auto: false };
        assert!(request(&w, &instrument()).unwrap_err().contains("3.3 V"));
    }

    #[test]
    fn dividers_are_complete_or_absent() {
        assert_eq!(divider("", " "), Ok(None));
        assert_eq!(divider("30k", "10k").unwrap().unwrap().ratio(), 4.);
        for (t, b) in [("30k", ""), ("", "10k"), ("x", "10k"), ("10k", "0")] {
            assert!(divider(t, b).is_err(), "{t} {b}");
        }
    }

    #[test]
    fn readings_land_on_the_robot_pin_they_are_wired_to() {
        let c = capture(Samples::Analog(Analog { period_ns: 1000., channels: vec![
            AnalogChannel { pin: 34, start_ns: 0, volts: vec![0., 1.], clipped: 0 },
            AnalogChannel { pin: 32, start_ns: 0, volts: vec![3., 3.], clipped: 0 },
        ] }));
        let (held, live) = digest(&c, &[32, 34], 4., &BTreeMap::from([(34, 5)]), true, (-10, 10));
        assert_eq!(held.channels.analog.iter().map(|c| &c.name[..]).collect::<Vec<_>>(), ["GPIO32", "GPIO34"]);
        assert_eq!(live.keys().collect::<Vec<_>>(), [&5], "a pin that is wired to nothing known is not shown");
        assert_eq!((live[&5].volts, live[&5].high), (Some(4.), true), "volts of the signal, not of the probe pin");
    }

    #[test]
    fn an_even_beat_counts_as_pwm_and_other_traffic_does_not() {
        let line = |times: &[i64]| {
            let edges = [(0, false)].into_iter().chain(times.iter().enumerate().map(|(i, t)| (*t, i % 2 == 0))).collect();
            let d = Digital { channels: vec![DigitalChannel { pin: 18, edges }], start_ns: 0, end_ns: 99_000, blind: vec![(5, 9)] };
            let (held, live) = digest(&capture(Samples::Digital(d)), &[18], 1., &BTreeMap::from([(18, 4)]), false, (0, 99_000));
            assert_eq!((held.trigger, held.blind.len()), (None, 1));
            live[&4].pwm
        };
        let even: Vec<i64> = (0..10).flat_map(|i| [i * 1000 + 100, i * 1000 + 350]).collect();
        let (duty, hz) = line(&even).unwrap();
        assert!((duty - 0.25).abs() < 1e-9 && (hz - 1e6).abs() < 1.);
        assert_eq!(line(&[100, 200, 400, 1000, 1100, 1900, 2000, 5000, 5100, 5200]), None);
    }
}
