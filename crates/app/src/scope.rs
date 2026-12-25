//! The scope and the logic analyser: settings, the mouse, and the work done away
//! from the interface thread. Drawing is in `view/scope.rs`.

use crate::instrument::Instrument;
use crate::workspace::{BottomTab, Workspace};
use gpui::{Bounds, Context, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point as Place, ScrollEvent, Window, px};
use gpui_component::WindowExt as _;
use gpui_component::notification::Notification;
use solder_core::capture::{
    self, Analog, Capture, Channels, Cell as Level, Column, Cursors, Digital, I2c, Mark, Measures, Mode, Note, Ns, Slope, Source,
    Spi, Status, Timing, Trigger, Uart, estimate_baud,
};
use solder_core::circuit::{Kind, board_pad};
use solder_core::board::Pad;
use solder_core::probe::When;
use solder_core::scope::Point;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Divisions of the screen, in time and in volts.
pub const COLUMNS: i64 = 10;
pub const ROWS: f64 = 8.;
/// One colour each, so signals can be told apart.
pub const MOST: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    Simulation,
    Instrument,
}

/// What a channel is connected to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tip {
    Point(Point),
    /// A pin of the second ESP32.
    Pin(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: u32,
    pub tip: Tip,
    pub name: String,
    pub color: usize,
    pub analog: bool,
    pub per_div: f64,
    /// Volts in the middle of the screen.
    pub centre: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fire {
    /// Channel id. Without one the picture just rolls.
    pub on: Option<u32>,
    pub when: When,
    pub level: f64,
    /// Show the signal anyway when no trigger comes.
    pub auto: bool,
}

/// Lines are channel ids, or places among the digital channels once resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Protocol {
    /// Without a rate it is estimated.
    Uart { line: u32, baud: Option<u32> },
    I2c { scl: u32, sda: u32 },
    Spi { clock: u32, data: u32, select: Option<u32>, mode: u8 },
}

impl Protocol {
    pub fn name(&self) -> &'static str {
        match self {
            Protocol::Uart { .. } => "UART",
            Protocol::I2c { .. } => "I2C",
            Protocol::Spi { .. } => "SPI",
        }
    }

    /// The same decoder with every line looked up. `None` if one is missing.
    fn map(self, find: impl Fn(u32) -> Option<u32>) -> Option<Self> {
        Some(match self {
            Protocol::Uart { line, baud } => Protocol::Uart { line: find(line)?, baud },
            Protocol::I2c { scl, sda } => Protocol::I2c { scl: find(scl)?, sda: find(sda)? },
            Protocol::Spi { clock, data, select, mode } => Protocol::Spi {
                clock: find(clock)?,
                data: find(data)?,
                select: match select { Some(s) => Some(find(s)?), None => None },
                mode,
            },
        })
    }
}

/// A finished recording, to scroll in and to export.
#[derive(Clone)]
pub struct Held {
    pub channels: Arc<Channels>,
    /// The picture as it was taken.
    pub home: (Ns, Ns),
    pub trigger: Option<Ns>,
    /// Where the time axis has its 0.
    pub zero: Ns,
    /// Stretches in which nobody looked, so changes may be missing.
    pub blind: Arc<Vec<(Ns, Ns)>>,
}

impl Held {
    fn of(c: &Capture) -> Self {
        let oldest = |c: &Channels| {
            let analog = c.analog.iter().filter_map(|a| a.extent());
            analog.chain(c.digital.iter().filter_map(|d| d.extent())).map(|e| e.0).min()
        };
        let (home, trigger) = c.view().map_or(((0, c.span()), None), |v| ((v.from, v.to), v.trigger));
        // The last picture outlives the memory when triggers are rare.
        let kept = c.sweep().filter(|s| trigger.is_some() && oldest(&s.channels) < oldest(c.channels()));
        let channels = kept.map_or_else(|| c.channels().clone(), |s| s.channels.clone());
        Self { channels: channels.into(), home, trigger, zero: trigger.unwrap_or(home.1), blind: Arc::default() }
    }
}

/// How to draw one channel.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Trace {
    #[default]
    Nothing,
    /// Fewer samples than pixels.
    Line(Vec<(Ns, f64)>),
    Columns(Vec<Option<Column>>),
    Levels(Vec<Level>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Numbers {
    pub volts: Measures,
    pub timing: Timing,
    /// At the two cursors.
    pub at: (Option<f64>, Option<f64>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Good,
    Error,
    /// The decoder had to guess where bytes start.
    Unsure,
    /// Several, too narrow to draw one by one.
    Packed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub from: Ns,
    pub to: Ns,
    pub text: String,
    pub look: Look,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub label: String,
    pub tags: Vec<Tag>,
}

/// Everything one paint needs, made on another thread.
#[derive(Clone, Default)]
pub struct Picture {
    pub from: Ns,
    pub to: Ns,
    pub zero: Ns,
    pub trigger: Option<Ns>,
    pub status: Option<Status>,
    pub traces: Vec<Trace>,
    pub numbers: Vec<Numbers>,
    pub rows: Vec<Row>,
    pub blind: Arc<Vec<(Ns, Ns)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Run,
    Stop,
}

/// The signals on the scope, for an assistant.
#[derive(Clone)]
pub struct Signals {
    held: Option<Arc<Channels>>,
    live: Option<Arc<Mutex<Capture>>>,
    /// What each is called on screen.
    names: Vec<(Source, String)>,
    /// The stretch in view, unless it moves on by itself.
    view: Option<(Ns, Ns)>,
    origin: String,
}

const SIMULATED: &str = "Recorded by the scope in Solder from the user's own simulation, not on a real board. The program ran at this computer's speed, \
    so the time between two changes made by code is not that of a chip. PWM is redrawn from its duty and frequency, not observed edge by edge. \
    Voltages are worked out by a circuit solver; with fast PWM the ripple of capacitors and motors is not shown. Traffic to simulated I2C parts may not show as levels on their pins.";
const MEASURED: &str = "Measured by the user on real pins with a second ESP32 as the instrument. The names give its own pin, and the pin of the robot board that the user says it is wired to; \
    nobody checked the wiring. This is one picture, not a complete record.";

impl Signals {
    /// Whether it is the same finished recording.
    pub fn same(&self, other: &Self) -> bool {
        self.held.as_ref().zip(other.held.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b)) && self.names == other.names
    }

    /// A copy with the names of the screen, and where it comes from. Nothing if
    /// nothing was recorded.
    pub fn read(&self) -> Option<(Channels, String)> {
        let mut c = match (&self.held, &self.live) {
            (Some(h), _) => Channels::clone(h),
            (None, Some(live)) => live.lock().unwrap_or_else(PoisonError::into_inner).channels().clone(),
            (None, None) => return None,
        };
        for (place, name) in &self.names {
            match *place {
                Source::Digital(i) => if let Some(d) = c.digital.get_mut(i) { d.name = name.clone() },
                Source::Analog(i) => if let Some(a) = c.analog.get_mut(i) { a.name = name.clone() },
            }
        }
        let extents = c.digital.iter().filter_map(Digital::extent).chain(c.analog.iter().filter_map(Analog::extent));
        let zero = extents.filter(|e| e.1 > e.0).map(|e| e.0).min()?;
        let view = self.view.map(|(a, b)| format!(" The user is looking at {:.3} to {:.3} ms of it.", (a - zero).max(0) as f64 / 1e6, (b - zero).max(0) as f64 / 1e6));
        Some((c, self.origin.clone() + &view.unwrap_or_default()))
    }
}

type Decoded = Vec<(String, Vec<Note>)>;
/// Notes of a whole recording, which stay the same while the user scrolls in it.
type Notes = (Arc<Channels>, Vec<Protocol>, Arc<Decoded>);

/// What one round of background work starts from.
pub struct Ask {
    live: Option<Arc<Mutex<Capture>>>,
    held: Option<Held>,
    order: Option<Order>,
    trigger: Trigger,
    span: Ns,
    window: Option<(Ns, Ns)>,
    /// Where each channel of the bank is in the capture.
    places: Vec<Source>,
    protocols: Vec<Protocol>,
    cursors: Option<Cursors>,
    width: usize,
    /// Also measure and decode, which reads every sample on screen.
    detail: bool,
    notes: Option<Notes>,
}

pub struct Done {
    picture: Picture,
    held: Option<Held>,
    detail: bool,
    notes: Option<Notes>,
}

/// Runs on a background thread. The lock is held while columns are summed up or
/// a stretch is copied, never while measuring or decoding.
pub fn work(ask: Ask) -> Done {
    let mut held = ask.held.clone();
    let mut rolled = None;
    let mut status = None;
    if let Some(live) = &ask.live {
        let mut c = live.lock().unwrap_or_else(PoisonError::into_inner);
        if c.is_running() || ask.order == Some(Order::Run) {
            if *c.trigger() != ask.trigger {
                c.set_trigger(ask.trigger.clone());
            }
            if c.span() != ask.span {
                c.set_span(ask.span);
            }
        }
        match ask.order {
            Some(Order::Run) => c.run(),
            Some(Order::Stop) => c.stop(),
            None => {}
        }
        status = Some(c.status());
        if c.is_running() {
            held = None;
            rolled = Some(match (c.view(), c.sweep()) {
                (Some(v), Some(s)) if v.trigger.is_some() => Err(s),
                (Some(v), _) => Ok((
                    (v.from, v.to),
                    traces(v.channels, &ask.places, v.from, v.to, ask.width),
                    ask.detail.then(|| v.channels.slice(v.from, v.to)),
                )),
                (None, _) => {
                    let before = (ask.span as f64 * ask.trigger.pre) as Ns;
                    Ok(((-before, ask.span - before), Vec::new(), None))
                }
            });
        } else if held.is_none() {
            held = Some(Held::of(&c));
        }
    }
    let mut picture = Picture { status, ..Picture::default() };
    let mut notes = None;
    let mut detail = ask.detail;
    let fill = |p: &mut Picture, channels: &Channels, decoded: &Decoded| {
        p.numbers = numbers(channels, &ask.places, p.from, p.to, ask.cursors.map(|c| (c.a + p.zero, c.b + p.zero)));
        p.rows = decoded.iter().map(|(label, n)| Row { label: label.clone(), tags: tags(n, p.from, p.to, ask.width) }).collect();
    };
    match (rolled, &held) {
        (Some(Ok(((from, to), traces, copy))), _) => {
            (picture.from, picture.to, picture.traces) = (from, to, traces);
            // Before the first trigger the axis is about a moment still to come.
            picture.zero = if picture.traces.is_empty() { 0 } else { to };
            match copy {
                Some(c) => fill(&mut picture, &c, &decode(&c, &ask.protocols)),
                None => detail = false,
            }
        }
        (Some(Err(sweep)), _) => {
            (picture.from, picture.to) = (sweep.from, sweep.to);
            (picture.trigger, picture.zero) = (Some(sweep.trigger), sweep.trigger);
            picture.traces = traces(&sweep.channels, &ask.places, sweep.from, sweep.to, ask.width);
            if detail {
                fill(&mut picture, &sweep.channels, &decode(&sweep.channels, &ask.protocols));
            }
        }
        (None, Some(h)) => {
            (picture.from, picture.to) = ask.window.unwrap_or(h.home);
            picture.status = Some(Status::Stopped);
            (picture.trigger, picture.zero, picture.blind) = (h.trigger, h.zero, h.blind.clone());
            picture.traces = traces(&h.channels, &ask.places, picture.from, picture.to, ask.width);
            let old = ask.notes.filter(|n| Arc::ptr_eq(&n.0, &h.channels) && n.1 == ask.protocols);
            let n = old.unwrap_or_else(|| (h.channels.clone(), ask.protocols.clone(), decode(&h.channels, &ask.protocols).into()));
            fill(&mut picture, &h.channels, &n.2);
            notes = Some(n);
            detail = true;
        }
        (None, None) => {}
    }
    Done { picture, held, detail, notes }
}

fn traces(c: &Channels, places: &[Source], from: Ns, to: Ns, width: usize) -> Vec<Trace> {
    let analog = |a: &Analog| {
        let few: Vec<_> = a.line(from, to).take(width + 1).map(|s| (s.at, s.volts)).collect();
        if few.len() <= width { Trace::Line(few) } else { Trace::Columns(a.columns(from, to, width)) }
    };
    places.iter().map(|p| match *p {
        Source::Analog(i) => c.analog.get(i).map(analog),
        Source::Digital(i) => c.digital.get(i).map(|d| Trace::Levels(d.columns(from, to, width))),
    }.unwrap_or_default()).collect()
}

fn numbers(c: &Channels, places: &[Source], from: Ns, to: Ns, cursors: Option<(Ns, Ns)>) -> Vec<Numbers> {
    let at = |f: &dyn Fn(Ns) -> Option<f64>| cursors.map_or((None, None), |(a, b)| (f(a), f(b)));
    places.iter().map(|p| match *p {
        Source::Analog(i) => c.analog.get(i).map(|a| {
            let volts = a.measure(from, to);
            Numbers { volts, timing: volts.timing, at: at(&|t| a.volts_at(t)) }
        }),
        Source::Digital(i) => c.digital.get(i).map(|d| Numbers {
            timing: d.timing(from, to),
            at: at(&|t| d.level(t).map(|l| l as u8 as f64)),
            ..Numbers::default()
        }),
    }.unwrap_or_default()).collect()
}

fn decode(c: &Channels, protocols: &[Protocol]) -> Decoded {
    let line = |i: u32| c.digital.get(i as usize);
    protocols.iter().map(|p| {
        let label = p.name().to_string();
        match *p {
            Protocol::Uart { line: l, baud } => {
                let Some(l) = line(l) else { return (label, Vec::new()) };
                match baud.map(|b| (b, "")).or_else(|| Some((estimate_baud(l)?, "~"))) {
                    Some((baud, about)) => (format!("UART {about}{baud}"), Uart { baud, ..Uart::default() }.decode(l)),
                    None => ("UART rate?".into(), Vec::new()),
                }
            }
            Protocol::I2c { scl, sda } => (label, line(scl).zip(line(sda)).map(|(c, d)| I2c.decode(c, d)).unwrap_or_default()),
            Protocol::Spi { clock, data, select, mode } => {
                let spi = Spi { mode, ..Spi::default() };
                let notes = line(clock).zip(line(data)).map(|(c, d)| spi.decode(c, d, select.and_then(line)));
                (format!("SPI mode {mode}"), notes.unwrap_or_default())
            }
        }
    }).collect()
}

/// The notes in view. Those too narrow to read are drawn as one block.
fn tags(notes: &[Note], from: Ns, to: Ns, width: usize) -> Vec<Tag> {
    let pixel = ((to - from) / width.max(1) as Ns).max(1);
    let mut out: Vec<Tag> = Vec::new();
    // Stops sit inside the time of the last byte, so ends are not in order.
    for n in notes.iter().filter(|n| n.to >= from && n.from <= to) {
        let narrow = n.to - n.from < 5 * pixel;
        if narrow && let Some(last) = out.last_mut() && last.look == Look::Packed && n.from - last.to < 3 * pixel {
            last.to = last.to.max(n.to);
            if matches!(n.mark, Mark::Error(_)) {
                last.look = Look::Error;
            }
            continue;
        }
        let look = match n.mark {
            Mark::Error(_) => Look::Error,
            _ if narrow => Look::Packed,
            _ if !n.sure => Look::Unsure,
            _ => Look::Good,
        };
        out.push(Tag { from: n.from, to: n.to, text: n.mark.label() + if n.sure { "" } else { "?" }, look });
    }
    out
}

/// Settings and data of one source. Each keeps its own, so switching loses nothing.
pub struct Bank {
    pub channels: Vec<Channel>,
    next_id: u32,
    pub fire: Fire,
    pub span: Ns,
    /// Share of the picture before the trigger.
    pub pre: f64,
    pub single: bool,
    pub window: Option<(Ns, Ns)>,
    /// Counted from the picture's 0, so they stay put while pictures change.
    pub cursors: Option<Cursors>,
    pub protocols: Vec<Protocol>,
    pub picture: Picture,
    /// The analog channel the volt axis belongs to.
    pub selected: Option<u32>,
    pub held: Option<Held>,
    live: Option<Arc<Mutex<Capture>>>,
    order: Option<Order>,
    notes: Option<Notes>,
    detailed: Option<Instant>,
    busy: bool,
    again: bool,
    /// Pictures of an older set of channels are dropped.
    epoch: usize,
}

impl Bank {
    fn new(span: Ns) -> Self {
        Self {
            channels: Vec::new(),
            next_id: 0,
            fire: Fire { on: None, when: When::Rising, level: 1.65, auto: true },
            span,
            pre: 0.2,
            single: false,
            window: None,
            cursors: None,
            protocols: Vec::new(),
            picture: Picture::default(),
            selected: None,
            held: None,
            live: None,
            order: None,
            notes: None,
            detailed: None,
            busy: false,
            again: false,
            epoch: 0,
        }
    }

    pub fn channel(&self, id: u32) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// Where a channel is in the capture, which numbers both kinds separately.
    pub fn place(&self, id: u32) -> Option<Source> {
        let ix = self.channels.iter().position(|c| c.id == id)?;
        let analog = self.channels[ix].analog;
        let n = self.channels[..ix].iter().filter(|c| c.analog == analog).count();
        Some(if analog { Source::Analog(n) } else { Source::Digital(n) })
    }

    pub fn digital(&self) -> impl Iterator<Item = &Channel> {
        self.channels.iter().filter(|c| !c.analog)
    }

    /// Replaces the channels. Those with the same tip keep their settings.
    pub fn set_tips(&mut self, tips: Vec<(Tip, String, bool)>) {
        let old = std::mem::take(&mut self.channels);
        for (tip, name, analog) in tips.into_iter().take(MOST) {
            let c = match old.iter().find(|c| c.tip == tip && c.analog == analog) {
                Some(c) => Channel { name, ..c.clone() },
                None => {
                    self.next_id += 1;
                    let taken = |i: &usize| !self.channels.iter().chain(&old).any(|c| c.color == *i);
                    let color = (0..MOST).find(taken).unwrap_or(self.channels.len());
                    Channel { id: self.next_id, tip, name, color, analog, per_div: 0.5, centre: 1.65 }
                }
            };
            self.channels.push(c);
        }
        let gone = |id: u32| self.channels.iter().all(|c| c.id != id);
        if self.fire.on.is_none_or(gone) {
            self.fire.on = self.channels.first().map(|c| c.id);
        }
        self.selected = self.selected.filter(|id| !gone(*id)).or(self.channels.iter().find(|c| c.analog).map(|c| c.id));
        self.protocols.retain(|p| p.map(|id| (!gone(id)).then_some(id)).is_some());
        self.reset();
    }

    /// Forgets the data, not the settings.
    pub fn reset(&mut self) {
        self.epoch += 1;
        (self.held, self.window, self.order, self.live, self.notes) = (None, None, None, None, None);
        self.picture = Picture::default();
        self.detailed = None;
    }

    /// Shows a finished recording of another source.
    pub fn show(&mut self, held: Held) {
        self.epoch += 1;
        self.window = None;
        self.notes = None;
        self.held = Some(held);
    }

    fn trigger(&self) -> Trigger {
        let source = self.fire.on.and_then(|id| self.place(id));
        let slope = match self.fire.when {
            When::Rising | When::High => Slope::Rising,
            When::Falling | When::Low => Slope::Falling,
            When::Either => Slope::Either,
        };
        Trigger {
            // A channel that does not exist never triggers.
            source: source.unwrap_or(Source::Digital(usize::MAX)),
            when: capture::When::Edge(slope),
            mode: match () {
                _ if source.is_none() => Mode::Auto,
                _ if self.single => Mode::Single,
                _ if self.fire.auto => Mode::Auto,
                _ => Mode::Normal,
            },
            level: self.fire.level,
            pre: self.pre,
            ..Trigger::default()
        }
    }

    fn ask(&mut self, width: usize) -> Option<Ask> {
        if self.live.is_none() && self.held.is_none() {
            return None;
        }
        let order = self.order.take();
        if order == Some(Order::Run) {
            self.held = None;
        }
        let find = |id| match self.place(id)? { Source::Digital(i) => Some(i as u32), Source::Analog(_) => None };
        let detail = self.detailed.is_none_or(|t| t.elapsed() > Duration::from_millis(250));
        Some(Ask {
            live: self.live.clone().filter(|_| self.held.is_none()),
            held: self.held.clone(),
            order,
            trigger: self.trigger(),
            span: self.span,
            window: self.window,
            places: self.channels.iter().filter_map(|c| self.place(c.id)).collect(),
            protocols: self.protocols.iter().filter_map(|p| p.map(find)).collect(),
            cursors: self.cursors,
            width: width.max(1),
            detail,
            notes: self.notes.clone(),
        })
    }

    /// Whether more work should follow soon.
    fn take(&mut self, done: Done, epoch: usize) -> bool {
        self.busy = false;
        let again = std::mem::take(&mut self.again);
        if epoch != self.epoch {
            return true;
        }
        let (rows, numbers) = (std::mem::take(&mut self.picture.rows), std::mem::take(&mut self.picture.numbers));
        self.picture = done.picture;
        if done.detail {
            self.detailed = Some(Instant::now());
        } else {
            (self.picture.rows, self.picture.numbers) = (rows, numbers);
        }
        self.held = done.held;
        self.notes = done.notes;
        again || self.live.is_some() && self.held.is_none()
    }

    /// Whether the picture follows the signal, so the mouse changes the settings
    /// of the capture instead of looking around in it.
    pub fn follows(&self) -> bool {
        self.live.is_some() && self.held.is_none()
    }

    pub fn shown(&self) -> (Ns, Ns) {
        match self.window {
            Some(w) => w,
            None if self.picture.to > self.picture.from => (self.picture.from, self.picture.to),
            None => {
                let before = (self.span as f64 * self.pre) as Ns;
                (-before, self.span - before)
            }
        }
    }

    pub fn zoom(&mut self, at: f64, factor: f64) {
        let (from, to) = zoomed(self.shown(), at, factor);
        if self.follows() {
            self.span = to - from;
        } else {
            self.window = Some((from, to));
        }
    }

    /// The next rounder time for each division.
    pub fn set_span(&mut self, span: Ns) {
        if self.follows() || self.held.is_none() {
            self.span = span;
        } else {
            let (from, to) = self.shown();
            let middle = from + (to - from) / 2;
            self.window = Some((middle - span / 2, middle - span / 2 + span));
            // The next capture gets the same scale.
            self.span = span;
        }
    }

    pub fn pan(&mut self, start: (Ns, Ns), pre: f64, share: f64) {
        if self.follows() {
            self.pre = (pre + share).clamp(0., 1.);
        } else {
            let shift = ((start.1 - start.0) as f64 * share) as Ns;
            self.window = Some((start.0 - shift, start.1 - shift));
        }
    }

    /// Fits a voltage channel into its screen.
    pub fn fit(&mut self, id: u32) {
        let Some(ix) = self.channels.iter().position(|c| c.id == id) else { return };
        let Some((lo, hi)) = self.picture.numbers.get(ix).and_then(|n| n.volts.min.zip(n.volts.max)) else { return };
        let c = &mut self.channels[ix];
        c.per_div = rounder((hi - lo).max(0.01) / (ROWS - 2.));
        c.centre = (hi + lo) / 2.;
    }

    pub fn toggle_cursors(&mut self) {
        let ((from, to), zero) = (self.shown(), self.picture.zero);
        let at = |share: f64| from + ((to - from) as f64 * share) as Ns - zero;
        self.cursors = if self.cursors.is_some() { None } else { Some(Cursors { a: at(0.35), b: at(0.65) }) };
    }
}

/// `at` is a share of the picture that stays where it is.
fn zoomed((from, to): (Ns, Ns), at: f64, factor: f64) -> (Ns, Ns) {
    let old = (to - from) as f64;
    let new = (old * factor).clamp(100., 3600e9);
    let start = from + ((old - new) * at) as Ns;
    (start, start + new as Ns)
}

/// The next value up in the 1, 2, 5 row of scope knobs, or the same.
pub fn rounder(v: f64) -> f64 {
    let mag = 10f64.powf(v.log10().floor());
    [1., 2., 5., 10.].into_iter().map(|m| m * mag).find(|x| *x >= v * 0.999).unwrap_or(v)
}

pub fn step(v: f64, up: bool) -> f64 {
    if up { rounder(v * 1.5) } else { rounder(v / 2.6) }
}

/// Times with the unit people would use.
pub fn duration(ns: f64) -> String {
    let (v, unit) = match ns.abs() {
        a if a >= 0.9995e9 => (ns / 1e9, "s"),
        a if a >= 0.9995e6 => (ns / 1e6, "ms"),
        a if a >= 999.5 => (ns / 1e3, "µs"),
        _ => (ns, "ns"),
    };
    format!("{} {unit}", short(v))
}

/// A time on the axis. Labels get enough places to differ from each other, also
/// when a short stretch far from zero is shown.
pub fn axis_time(ns: f64, highest: f64, apart: f64) -> String {
    let (unit, name) = match highest {
        a if a >= 0.9995e9 => (1e9, "s"),
        a if a >= 0.9995e6 => (1e6, "ms"),
        a if a >= 999.5 => (1e3, "µs"),
        _ => (1., "ns"),
    };
    // Less than a hundredth of the distance is rounding, not time.
    if ns.abs() < apart / 100. {
        return "0".into();
    }
    let places = (1. - (apart / unit).log10().floor()).clamp(0., 9.) as usize;
    let text = format!("{:.places$}", ns / unit);
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{text} {name}")
}

pub fn hertz(hz: f64) -> String {
    let (v, unit) = match hz {
        a if a >= 0.9995e6 => (hz / 1e6, "MHz"),
        a if a >= 999.5 => (hz / 1e3, "kHz"),
        _ => (hz, "Hz"),
    };
    format!("{} {unit}", short(v))
}

/// Three figures, without zeros at the end.
fn short(v: f64) -> String {
    let places = match v.abs() { a if a >= 99.95 => 0, a if a >= 9.995 => 1, _ => 2 };
    let text = format!("{v:.places$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.into() }
}

/// What the trigger waits for, in words.
pub fn waits_for(bank: &Bank) -> String {
    let Some(c) = bank.fire.on.and_then(|id| bank.channel(id)) else { return "nothing".into() };
    let level = if c.analog { format!(" through {:.2} V", bank.fire.level) } else { String::new() };
    match bank.fire.when {
        When::Rising => format!("{} to rise{level}", c.name),
        When::Falling => format!("{} to fall{level}", c.name),
        When::Either => format!("{} to change{level}", c.name),
        When::High => format!("{} to be high", c.name),
        When::Low => format!("{} to be low", c.name),
    }
}

// ---- The screen

/// Where things are inside the canvas, in pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub left: f32,
    pub width: f32,
    /// Top and bottom of the voltage grid.
    pub volts: Option<(f32, f32)>,
    /// Top and height of each digital lane, then of each decoder row.
    pub lanes: Vec<(f32, f32)>,
    pub rows: Vec<(f32, f32)>,
    pub bottom: f32,
}

pub const TOP: f32 = 14.;

pub fn layout(width: f32, height: f32, analog: bool, lanes: usize, rows: usize) -> Layout {
    let (left, bottom) = (94., (height - 18.).max(TOP));
    let room = bottom - TOP;
    let needed = lanes as f32 * 26. + rows as f32 * 20.;
    // Voltages need the space more, but never push a lane out of sight.
    let share = if analog { room * 0.55 } else { room };
    let scale = if needed > 0. { (share / needed).min(if analog { 1. } else { 1.5 }) } else { 1. };
    let mut y = if analog { bottom - needed * scale } else { TOP };
    let volts = analog.then(|| (TOP, y - if needed > 0. { 6. } else { 0. }));
    let mut stack = |n: usize, h: f32| (0..n).map(|_| { y += h; (y - h, h) }).collect::<Vec<_>>();
    let (lanes, rows) = (stack(lanes, 26. * scale), stack(rows, 20. * scale));
    Layout { left, width: (width - left - 14.).max(1.), volts, lanes, rows, bottom }
}

impl Layout {
    pub fn share(&self, x: f32) -> f64 {
        ((x - self.left) / self.width) as f64
    }
    pub fn y_of(&self, c: &Channel, volts: f64) -> f32 {
        let (top, bottom) = self.volts.unwrap_or_default();
        (top + bottom) / 2. - ((volts - c.centre) / c.per_div / ROWS) as f32 * (bottom - top)
    }
    pub fn volts_at(&self, c: &Channel, y: f32) -> f64 {
        let (top, bottom) = self.volts.unwrap_or_default();
        c.centre + (((top + bottom) / 2. - y) / (bottom - top).max(1.)) as f64 * ROWS * c.per_div
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    CursorA,
    CursorB,
    Level,
    /// The mark that says where in the picture the trigger is.
    Position,
    Time,
}

/// What the mouse takes hold of at a place.
pub fn grab(l: &Layout, bank: &Bank, x: f32, y: f32) -> Grab {
    let (from, to) = bank.shown();
    let x_of = |t: Ns| l.left + ((t - from) as f64 / (to - from).max(1) as f64) as f32 * l.width;
    if let Some(c) = bank.cursors {
        let near = |t: Ns| (x_of(t + bank.picture.zero) - x).abs();
        let (a, b) = (near(c.a), near(c.b));
        if a.min(b) < 6. {
            return if a <= b { Grab::CursorA } else { Grab::CursorB };
        }
    }
    let trigger = if bank.follows() { l.left + bank.pre as f32 * l.width } else { -100. };
    if y < TOP + 2. && (x - trigger).abs() < 9. {
        return Grab::Position;
    }
    if let Some(c) = bank.fire.on.and_then(|id| bank.channel(id)).filter(|c| c.analog)
        && l.volts.is_some()
        && (l.y_of(c, bank.fire.level) - y).abs() < 5.
    {
        return Grab::Level;
    }
    Grab::Time
}

#[derive(Clone, Copy)]
struct Drag {
    grab: Grab,
    x: f32,
    window: (Ns, Ns),
    pre: f64,
}

pub struct Scope {
    pub feed: Feed,
    pub simulation: Bank,
    pub instrument: Bank,
    pub second: Instrument,
    /// Clicks on the board and in the circuit put probes there.
    pub probing: bool,
    /// The scope takes the whole middle of the window.
    pub large: bool,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub hover: Option<(f32, f32)>,
    drag: Option<Drag>,
}

impl Scope {
    pub fn new(second: Instrument) -> Self {
        Self {
            feed: Feed::Simulation,
            simulation: Bank::new(100_000_000),
            instrument: Bank::new(10_000_000),
            second,
            probing: false,
            large: false,
            bounds: Rc::default(),
            hover: None,
            drag: None,
        }
    }

    pub fn bank_of(&mut self, feed: Feed) -> &mut Bank {
        match feed {
            Feed::Simulation => &mut self.simulation,
            Feed::Instrument => &mut self.instrument,
        }
    }
    pub fn bank_mut(&mut self) -> &mut Bank {
        self.bank_of(self.feed)
    }
    pub fn bank(&self) -> &Bank {
        match self.feed {
            Feed::Simulation => &self.simulation,
            Feed::Instrument => &self.instrument,
        }
    }

    pub fn layout(&self) -> Layout {
        let (size, b) = (self.bounds.get().size, self.bank());
        layout(f32::from(size.width), f32::from(size.height), b.channels.iter().any(|c| c.analog), b.digital().count(), b.protocols.len())
    }

    fn points(&self) -> Vec<Point> {
        self.simulation.channels.iter().filter_map(|c| match c.tip { Tip::Point(p) => Some(p), Tip::Pin(_) => None }).collect()
    }

    /// The colour of the probe at a place, if there is one.
    pub fn probe_at(&self, at: impl Fn(&Point) -> bool) -> Option<usize> {
        self.simulation.channels.iter().find(|c| matches!(&c.tip, Tip::Point(p) if at(p))).map(|c| c.color)
    }
}

impl Workspace {
    // ---- Probes in the simulation

    fn point_name(&self, p: Point) -> Option<String> {
        let board = self.board();
        Some(match p {
            Point::Level(g) => match self.facts.borrow().report.label(g) {
                Some(name) => format!("{name} ({g})"),
                None => format!("GPIO{g}"),
            },
            Point::Volts(end) => {
                let part = self.bench.circuit.part(end.part)?;
                match (part.kind, board_pad(board, end.terminal)) {
                    (Kind::Board, Some(Pad::Io(g))) => format!("GPIO{g} volts"),
                    _ => format!("{} {}", part.kind.spec().name, part.terminal_name(end.terminal, board)),
                }
            }
        })
    }

    /// Puts a probe somewhere, or takes it away again.
    pub fn toggle_probe(&mut self, point: Point, window: &mut Window, cx: &mut Context<Self>) {
        let mut points = self.scope.points();
        if let Some(ix) = points.iter().position(|p| *p == point) {
            points.remove(ix);
        } else if points.len() == MOST {
            let text = format!("The scope shows up to {MOST} signals. Remove a probe first.");
            return self.notify_error(text, window, cx);
        } else {
            points.push(point);
        }
        self.scope.feed = Feed::Simulation;
        self.set_points(points, cx);
        self.show_scope(cx);
    }

    fn set_points(&mut self, points: Vec<Point>, cx: &mut Context<Self>) {
        // The parts of a removed probe may be gone too.
        let tips = points.into_iter().filter_map(|p| Some((Tip::Point(p), self.point_name(p)?, matches!(p, Point::Volts(_)))));
        let tips = tips.collect();
        self.scope.simulation.set_tips(tips);
        self.connect_probes(cx);
    }

    /// Drops probes from parts that are no longer in the circuit.
    pub fn check_probes(&mut self, cx: &mut Context<Self>) {
        let points = self.scope.points();
        if points.iter().any(|p| self.point_name(*p).is_none()) {
            self.set_points(points, cx);
        }
    }

    /// For another project or board: places on the old one mean nothing now.
    pub fn forget_probes(&mut self) {
        self.scope.simulation.set_tips(Vec::new());
        self.scope.probing = false;
    }

    /// Tells a running simulation what to record. That starts a new recording.
    pub fn connect_probes(&mut self, cx: &mut Context<Self>) {
        let points = self.scope.points();
        let bank = &mut self.scope.simulation;
        if let Some(s) = self.session.simulation() {
            s.set_probes(points);
            bank.reset();
            bank.live = Some(s.recording());
        }
        self.refresh_scope(cx);
    }

    /// The simulation is over: keep what was recorded.
    pub fn freeze_probes(&mut self) {
        self.scope.simulation.order = Some(Order::Stop);
    }

    // ---- Buttons

    pub fn show_scope(&mut self, cx: &mut Context<Self>) {
        self.bottom = BottomTab::Scope;
        self.refresh_scope(cx);
        cx.notify();
    }

    pub fn set_feed(&mut self, feed: Feed, cx: &mut Context<Self>) {
        self.scope.feed = feed;
        self.scope.probing &= feed == Feed::Simulation;
        self.refresh_scope(cx);
        cx.notify();
    }

    /// Changes a setting and draws the result.
    pub fn tune_scope(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Bank)) {
        change(self.scope.bank_mut());
        // New cursors and decoders should not wait for the next measurement.
        self.scope.bank_mut().detailed = None;
        // One request at the end of a drag is enough.
        if self.scope.drag.is_none() {
            self.renew_capture(cx);
        }
        self.refresh_scope(cx);
        cx.notify();
    }

    pub fn run_scope(&mut self, single: bool, cx: &mut Context<Self>) {
        let feed = self.scope.feed;
        let bank = self.scope.bank_mut();
        bank.single = single;
        if feed == Feed::Instrument {
            return self.start_capture(cx);
        }
        bank.order = Some(Order::Run);
        bank.window = None;
        self.refresh_scope(cx);
    }

    pub fn stop_scope(&mut self, cx: &mut Context<Self>) {
        if self.scope.feed == Feed::Instrument {
            return self.stop_capture(cx);
        }
        self.scope.simulation.order = Some(Order::Stop);
        self.refresh_scope(cx);
    }

    /// Starts one round of background work, or asks for another after the current one.
    pub fn refresh_scope(&mut self, cx: &mut Context<Self>) {
        if self.bottom != BottomTab::Scope {
            return;
        }
        let (feed, width) = (self.scope.feed, self.scope.layout().width as usize);
        let bank = self.scope.bank_mut();
        if bank.busy {
            bank.again = true;
            return;
        }
        let Some(ask) = bank.ask(width) else { return };
        bank.busy = true;
        let epoch = bank.epoch;
        let work = cx.background_executor().spawn(async move { work(ask) });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let more = this.update(cx, |this, cx| {
                cx.notify();
                this.scope.bank_of(feed).take(done, epoch)
            });
            if matches!(more, Ok(true)) {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                let _ = this.update(cx, |this, cx| this.refresh_scope(cx));
            }
        })
        .detach();
    }

    // ---- Mouse

    fn scope_place(&self, at: Place<Pixels>) -> (f32, f32) {
        let o = self.scope.bounds.get().origin;
        (f32::from(at.x - o.x), f32::from(at.y - o.y))
    }

    pub fn scope_mouse_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ((x, y), l) = (self.scope_place(e.position), self.scope.layout());
        let bank = self.scope.bank();
        if x < l.left {
            return;
        }
        if e.click_count == 2 && !bank.follows() {
            return self.tune_scope(cx, |b| b.window = None);
        }
        let grab = grab(&l, bank, x, y);
        self.scope.drag = Some(Drag { grab, x, window: bank.shown(), pre: bank.pre });
    }

    pub fn scope_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ((x, y), l) = (self.scope_place(e.position), self.scope.layout());
        self.scope.hover = Some((x, y));
        let Some(d) = self.scope.drag else { return cx.notify() };
        if !e.dragging() {
            // The button went up outside.
            self.scope.drag = None;
            return self.renew_capture(cx);
        }
        let time = d.window.0 + ((d.window.1 - d.window.0) as f64 * l.share(x).clamp(0., 1.)) as Ns;
        self.tune_scope(cx, |b| {
            let zero = b.picture.zero;
            match (d.grab, &mut b.cursors) {
                (Grab::CursorA, Some(c)) => c.a = time - zero,
                (Grab::CursorB, Some(c)) => c.b = time - zero,
                (Grab::Position, _) => b.pre = l.share(x).clamp(0., 1.),
                (Grab::Level, _) => {
                    let level = b.fire.on.and_then(|id| b.channel(id)).map(|c| l.volts_at(c, y));
                    // Two decimals are finer than the hand and the converter.
                    b.fire.level = level.map_or(b.fire.level, |v| (v * 100.).round() / 100.);
                }
                _ => b.pan(d.window, d.pre, ((x - d.x) / l.width) as f64),
            }
        });
    }

    pub fn scope_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.scope.drag = None;
        self.renew_capture(cx);
        cx.notify();
    }

    /// Scrolling zooms in time, with Shift or Alt in volts. Sideways it moves.
    pub fn scope_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (x, l) = (self.scope_place(e.position).0, self.scope.layout());
        let d = e.delta.pixel_delta(px(40.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        self.tune_scope(cx, |b| {
            if e.modifiers.shift || e.modifiers.alt {
                let turn = if dy.abs() > dx.abs() { dy } else { dx };
                if let Some(c) = b.selected.and_then(|id| b.channels.iter_mut().find(|c| c.id == id)) {
                    c.per_div = (c.per_div * 1.003f64.powf(-turn as f64)).clamp(0.005, 100.);
                }
            } else if dx.abs() > dy.abs() {
                b.pan(b.shown(), b.pre, (dx / l.width) as f64);
            } else {
                b.zoom(l.share(x).clamp(0., 1.), 1.003f64.powf(-dy as f64));
            }
        });
    }

    // ---- For an assistant

    /// What the scope shows now, if it has recorded anything.
    pub fn signals(&self) -> Option<Signals> {
        let bank = self.scope.bank();
        if bank.channels.is_empty() || bank.held.is_none() && bank.live.is_none() {
            return None;
        }
        let mut origin = match self.scope.feed {
            Feed::Simulation => SIMULATED.to_string(),
            Feed::Instrument => MEASURED.to_string(),
        };
        if self.scope.feed == Feed::Instrument {
            origin.extend(self.scope.second.notes.iter().map(|n| format!(" {n}")));
        }
        if let Some(h) = bank.held.as_ref().filter(|h| !h.blind.is_empty()) {
            let time: Ns = h.blind.iter().map(|b| b.1 - b.0).sum();
            origin += &format!(" In {} stretches, {} together, nothing was watched, so changes there are missing.", h.blind.len(), duration(time as f64));
        }
        Some(Signals {
            held: bank.held.as_ref().map(|h| h.channels.clone()),
            live: bank.live.clone(),
            names: bank.channels.iter().filter_map(|c| Some((bank.place(c.id)?, c.name.clone()))).collect(),
            view: (!bank.follows()).then(|| bank.shown()),
            origin,
        })
    }

    // ---- Files

    pub fn export_scope(&mut self, volts: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let bank = self.scope.bank();
        let (held, live) = (bank.held.clone(), bank.live.clone());
        // Taken now, not after the dialog, or the picture would have moved on.
        let copy = cx.background_executor().spawn(async move {
            match (held, live) {
                (Some(h), _) => Some(h.channels),
                (None, Some(c)) => Some(Arc::new(c.lock().unwrap_or_else(PoisonError::into_inner).channels().clone())),
                _ => None,
            }
        });
        let path = cx.prompt_for_new_path(&p.root, Some(if volts { "capture.csv" } else { "capture.vcd" }));
        cx.spawn_in(window, async move |this, cx| {
            let Some(channels) = copy.await else { return };
            let picked = path.await;
            let Ok(Ok(Some(path))) = picked else {
                if let Ok(Err(e)) = picked {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.notify_error(format!("Could not open the save dialog: {e}"), window, cx)
                    });
                }
                return;
            };
            let to = path.clone();
            let write = cx.background_executor().spawn(async move {
                std::fs::write(&to, if volts { capture::csv(&channels) } else { capture::vcd(&channels) })
            });
            let result = write.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => window.push_notification(Notification::success(format!("Exported to {}.", path.display())), cx),
                Err(e) => this.notify_error(format!("Cannot export: {e}"), window, cx),
            });
        })
        .detach();
    }
}

/// Duty and frequency of a pin that keeps an even beat. Other traffic has none.
pub fn beat(d: &Digital) -> Option<(f64, f64)> {
    let rises: Vec<Ns> = d.edges(Ns::MIN, Ns::MAX).filter(|e| e.rising).map(|e| e.at).collect();
    let periods = rises.windows(2).map(|w| w[1] - w[0]);
    let (short, long) = (periods.clone().min()?, periods.max()?);
    let t = d.timing(Ns::MIN, Ns::MAX);
    (rises.len() > 3 && (long - short) as f64 <= long as f64 * 0.05).then_some((t.duty?, t.frequency?))
}

#[cfg(test)]
mod tests;
