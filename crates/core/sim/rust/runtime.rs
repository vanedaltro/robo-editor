//! The chip behind Solder's stand-ins for esp-hal and esp-println.
//!
//! Speaks the line protocol that `runtime.cpp` documents, plus
//! `X text`: the reason the program is about to end.
//!
//! The program runs on the main thread. A second thread plays the hardware: it
//! takes readings from Solder, raises interrupts and reports pins, so it works
//! even while the program waits in a tight loop.
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pull {
    #[default]
    None,
    Up,
    Down,
}

/// What raises an interrupt, numbered as in the GPIO registers.
pub const RISING: u8 = 1;
pub const FALLING: u8 = 2;
pub const ANY_EDGE: u8 = 3;
pub const LOW_LEVEL: u8 = 4;
pub const HIGH_LEVEL: u8 = 5;

#[derive(Clone, Copy, Default)]
struct Pin {
    input: bool,
    output: bool,
    open_drain: bool,
    pull: Pull,
    /// The level the program asks for, which a disabled output keeps to itself.
    latch: bool,
    /// Index of the PWM channel that drives the pin instead of the latch.
    pwm: Option<usize>,
    /// What the circuit does to the pin.
    level: bool,
    mv: i32,
    /// The number of the `M` line that made this an input. Readings from before it are
    /// still on their way. `unread` until the program has looked at it.
    asked: u32,
    unread: bool,
    dirty: bool,
    /// Share of time spent high since the last report, for pins toggled quickly.
    since: i64,
    high: i64,
    reported: i64,
    toggles: u32,
    rose: i64,
    /// Length of the pulse a distance sensor answers with, the pin that asks for it,
    /// and when it runs.
    echo: i64,
    trigger: i64,
    echo_at: i64,
    event: u8,
    listening: bool,
    raised: bool,
}

/// What the scope sees of a pin, written as `runtime.cpp` describes it.
#[derive(Clone, Copy, PartialEq)]
enum Signal {
    Drive(bool),
    Pwm(f64, f64),
    Sense(Pull, bool),
}

/// The pins the scope needs and what happened on them since the last report.
/// Times are nanoseconds.
struct Watch {
    pins: u64,
    number: u32,
    /// States ahead of the first change, and after the last.
    before: [Signal; 64],
    latest: [Signal; 64],
    changes: VecDeque<(i64, u8, Signal)>,
    from: i64,
    noted: i64,
    fresh: bool,
    /// Reports to earlier orders that are still to be sent.
    told: String,
}

#[derive(Clone, Copy, Default)]
struct Channel {
    timer: usize,
    duty: u32,
    /// Start value, start time and length of a fade towards `duty`.
    fade: Option<(u32, i64, i64)>,
}

impl Channel {
    fn duty(&self, now: i64) -> f64 {
        match self.fade {
            Some((from, start, length)) if now < start + length => {
                let part = (now - start) as f64 / length as f64;
                from as f64 + (self.duty as f64 - from as f64) * part
            }
            _ => self.duty as f64,
        }
    }
    fn fading(&self, now: i64) -> bool {
        self.fade.is_some_and(|(_, start, length)| now < start + length)
    }
}

/// Edges arrive from Solder in batches and are played back evenly spaced.
#[derive(Default)]
struct Encoder {
    b: u8,
    pending: i32,
    /// The next of the four edges in one turn of A and B.
    quarter: u8,
    forwards: bool,
    /// Nanoseconds.
    gap: i64,
    next: i64,
}

/// A shift register with inputs. See `Shifter` in `runtime.cpp`.
struct Shifter {
    data: u8,
    clock: i64,
    load: i64,
    inhibit: i64,
    inputs: String,
    taken: String,
    out: usize,
}

impl Shifter {
    fn level(&self) -> bool {
        self.taken.as_bytes().get(self.out.min(self.taken.len().saturating_sub(1))) == Some(&b'1')
    }
}

/// A voltage that changes within a step. See `Played` in `runtime.cpp`.
#[derive(Default)]
struct Played {
    points: VecDeque<(i64, i64)>,
    edges: VecDeque<(i64, i64)>,
    /// Those of the next step, in millionths of it until its length is known.
    new_points: Vec<(i64, i64)>,
    new_edges: Vec<(i64, i64)>,
}

struct Chip {
    shifters: Vec<Shifter>,
    pins: [Pin; 64],
    channels: [Channel; 16],
    /// Frequency and bits of resolution.
    timers: [(f64, u32); 8],
    encoders: HashMap<u8, Encoder>,
    waves: HashMap<u8, Played>,
    /// Where the last step of the physics ended.
    step_end: i64,
    inbox: VecDeque<String>,
    /// With the nanosecond each was due.
    edges: VecDeque<(u8, bool, i64)>,
    /// Characters typed in the monitor that the program has not read.
    serial: VecDeque<u8>,
    /// The `M` lines sent, and those that the readings since the last `K` and `T` know.
    modes: u32,
    known: u32,
    settled: u32,
    text: Vec<u8>,
    written: i64,
    last_report: i64,
    watch: Watch,
    said: HashSet<String>,
}

static CHIP: LazyLock<Mutex<Chip>> = LazyLock::new(|| {
    Mutex::new(Chip {
        shifters: Vec::new(),
        pins: [Pin::default(); 64],
        channels: [Channel::default(); 16],
        timers: [(1000., 8); 8],
        encoders: HashMap::new(),
        waves: HashMap::new(),
        step_end: 0,
        inbox: VecDeque::new(),
        edges: VecDeque::new(),
        serial: VecDeque::new(),
        modes: 0,
        known: 0,
        settled: 0,
        text: Vec::new(),
        written: 0,
        last_report: 0,
        watch: Watch {
            pins: 0,
            number: 0,
            before: [Signal::Drive(false); 64],
            latest: [Signal::Drive(false); 64],
            changes: VecDeque::new(),
            from: 0,
            noted: 0,
            fresh: false,
            told: String::new(),
        },
        said: HashSet::new(),
    })
});
static WAKE: Condvar = Condvar::new();
static TYPED: Condvar = Condvar::new();
static STARTED: OnceLock<Instant> = OnceLock::new();
static HANDLER: Mutex<Option<fn()>> = Mutex::new(None);

thread_local! {
    /// On the main thread: when the program last waited, and last paused in `breathe`.
    static BUSY: Cell<Option<(i64, i64)>> = const { Cell::new(None) };
}

fn chip() -> MutexGuard<'static, Chip> {
    CHIP.lock().unwrap_or_else(|e| e.into_inner())
}

/// The program's clock stops at `GRANTED`, where the physics end so far. On a busy
/// computer both then slow down together. With a clock that ran on, the program
/// would see motors stall whenever Solder had to wait for the processor. It starts with
/// the first step of the physics.
static GRANTED: AtomicI64 = AtomicI64::new(0);
static LOST: AtomicI64 = AtomicI64::new(0);
static BEGUN: AtomicBool = AtomicBool::new(false);
/// The latest time that anyone was told. While one thread raises `LOST`, another that
/// read the wall clock before would otherwise go back.
static REACHED: AtomicI64 = AtomicI64::new(0);

fn wall() -> i64 {
    STARTED.get_or_init(Instant::now).elapsed().as_nanos() as i64
}

/// How far the thread that plays the hardware has come.
static PLAYED: AtomicI64 = AtomicI64::new(i64::MAX);

fn nanos() -> i64 {
    let (now, limit) = (wall(), GRANTED.load(SeqCst));
    let t = (now - LOST.fetch_max(now - limit, SeqCst)).min(limit);
    REACHED.fetch_max(t, SeqCst).max(t)
}

fn now() -> i64 {
    nanos() / 1000
}

/// The end after one more step. The program gets as much time for it as it took in the
/// physics, and skips ahead when steps come late and then all at once: readings from too
/// far in its future are worse than a gap. Before it starts, steps are dropped instead.
fn extended(us: i64) -> i64 {
    let (step, limit, latest) = (us * 1000, GRANTED.load(SeqCst), nanos() + us * 2500);
    if !BEGUN.load(SeqCst) {
        return limit.max(latest.min(limit + step));
    }
    LOST.fetch_sub((limit + step - latest).max(0), SeqCst);
    limit + step
}

/// Lets the computer rest while the program polls. Short waits, such as timing
/// an echo, stay exact: this only starts after 25 ms without a delay.
fn breathe() {
    if let Some((waited, paused)) = BUSY.get() {
        let t = now();
        if t - waited > 25_000 && t - paused > 100 {
            std::thread::sleep(Duration::from_micros(100));
            BUSY.set(Some((waited, now())));
        }
    }
}

/// Microseconds since the program started.
pub fn micros() -> u64 {
    breathe();
    let (t, asked) = (nanos(), wall());
    // Programs divide counts by time, so the interrupts up to now must have run.
    // Not for long, because one of them may wait for the program.
    while BUSY.get().is_some() && PLAYED.load(SeqCst) < t - 2_000_000 && wall() - asked < 20_000_000 {
        std::thread::sleep(Duration::from_micros(50));
    }
    (t / 1000) as u64
}

pub fn delay_micros(us: u64) {
    let mut last = nanos();
    let end = last.saturating_add(us.min(i64::MAX as u64 / 1000) as i64 * 1000);
    while last < end {
        // Sleeping overshoots, so the last stretch is waited out.
        if end - last > 1_500_000 {
            std::thread::sleep(Duration::from_nanos((end - last) as u64 - 1_000_000));
            last = nanos();
            continue;
        }
        last = nanos();
        if last >= GRANTED.load(SeqCst) {
            // The clock waits for the physics.
            std::thread::sleep(Duration::from_micros(50));
        }
    }
    if us >= 1000 && BUSY.get().is_some() {
        BUSY.set(Some((now(), now())));
    }
}

impl Pin {
    fn settle(&mut self, now: i64) {
        if self.latch {
            self.high += now - self.since;
        }
        self.since = now;
    }
    fn mode(&self) -> u8 {
        match self.pull {
            Pull::None => 0x01,
            Pull::Up => 0x05,
            Pull::Down => 0x09,
        }
    }
    /// Whether a circuit that knows `known` lines has yet to see how the pin is set up.
    fn stale(&self, known: u32) -> bool {
        !self.output && (self.dirty || (known.wrapping_sub(self.asked) as i32) < 0)
    }
    fn echoing(&self, now: i64) -> bool {
        self.echo_at > 0 && (self.echo_at..self.echo_at + self.echo).contains(&now)
    }
    fn matches(&self) -> bool {
        self.event == LOW_LEVEL && !self.level || self.event == HIGH_LEVEL && self.level
    }
}

impl Watch {
    fn note(&mut self, pin: u8, signal: Signal, at: i64) {
        if self.latest[pin as usize] == signal {
            return;
        }
        self.latest[pin as usize] = signal;
        self.noted = self.noted.max(at);
        self.changes.push_back((self.noted, pin, signal));
        // Enough for half a million edges a second. Beyond that only the newest are kept.
        if self.changes.len() > 2048 {
            if let Some((at, pin, signal)) = self.changes.pop_front() {
                self.before[pin as usize] = signal;
                (self.from, self.fresh) = (at, true);
            }
        }
    }

    fn report(&mut self, now: i64, out: &mut String) {
        use std::fmt::Write as _;
        self.noted = self.noted.max(now);
        out.push_str(&std::mem::take(&mut self.told));
        let _ = write!(out, "\x01G {} {} {}", self.number, self.noted, u8::from(self.fresh));
        let all = (0..64u8).filter(|i| self.fresh && self.pins >> i & 1 == 1).map(|i| (self.from, i, self.before[i as usize]));
        let mut last = 0;
        for (at, pin, signal) in all.chain(self.changes.iter().copied()) {
            let _ = write!(out, " {} {pin} ", at - last);
            let _ = match signal {
                Signal::Drive(high) => write!(out, "{}", u8::from(high)),
                Signal::Pwm(duty, hz) => write!(out, "p{duty:.6}@{hz:.3}"),
                Signal::Sense(pull, high) => {
                    let kind = match pull { Pull::None => 'i', Pull::Up => 'u', Pull::Down => 'd' };
                    write!(out, "{kind}{}", u8::from(high))
                }
            };
            last = at;
        }
        out.push('\n');
        self.changes.clear();
        (self.before, self.from, self.fresh) = (self.latest, self.noted, false);
    }
}

impl Chip {
    fn signal(&self, pin: u8, now: i64) -> Signal {
        let p = &self.pins[pin as usize];
        match p.pwm {
            Some(c) if p.output => {
                let (hz, bits) = self.timers[self.channels[c].timer];
                Signal::Pwm((self.channels[c].duty(now) / f64::from(bits).exp2()).min(1.), hz)
            }
            _ if p.output && !(p.open_drain && p.latch) => Signal::Drive(p.latch),
            _ => Signal::Sense(p.pull, p.level),
        }
    }

    /// To be called after everything that changes a pin, with the time in nanoseconds.
    fn note(&mut self, pin: u8, at: i64) {
        if self.watch.pins >> pin & 1 == 1 {
            let signal = self.signal(pin, at / 1000);
            self.watch.note(pin, signal, at);
        }
    }

    /// Without a scope this must cost nothing, so the clock is only read for one.
    fn note_now(&mut self, pin: u8) {
        if self.watch.pins >> pin & 1 == 1 {
            self.note(pin, nanos());
        }
    }

    /// Takes `number mask`: the pins the scope needs from now on. Boards by Arduino have more
    /// pins than fit into 64 bits, but no Rust programs.
    fn watch(&mut self, order: &str) {
        let mut words = order.split(' ');
        let (Some(Ok(number)), Some(Ok(pins))) =
            (words.next().map(str::parse), words.next().map(|w| u128::from_str_radix(w, 16).map(|m| m as u64))) else { return };
        let t = nanos().max(self.watch.noted);
        let states = std::array::from_fn(|i| self.signal(i as u8, t / 1000));
        // Motors count on the edges until now.
        let mut told = std::mem::take(&mut self.watch.told);
        if self.watch.pins != 0 {
            self.watch.report(t, &mut told);
        }
        self.watch = Watch { told, pins, number, before: states, latest: states, changes: VecDeque::new(), from: t, noted: t, fresh: true };
    }

    fn level(&self, pin: u8, now: i64) -> bool {
        let p = &self.pins[pin as usize];
        if !p.input {
            // As on the chip, a pin whose input is off reads low.
            false
        } else if p.output && !(p.open_drain && p.latch) {
            p.latch
        } else if p.echo_at > 0 {
            p.echoing(now)
        } else {
            p.level
        }
    }

    fn receive(&mut self, line: &str) {
        let Some(control) = line.strip_prefix('\x01') else {
            self.serial.extend(line.bytes().chain([b'\n']));
            return TYPED.notify_all();
        };
        if let Some(order) = control.strip_prefix("S ") {
            return self.watch(order);
        }
        if let Some(answer) = control.strip_prefix("Q ") {
            return self.set_shifter(answer);
        }
        let mut words = control.split(' ');
        let kind = words.next().unwrap_or("");
        let n: Vec<i64> = words.filter_map(|w| w.parse().ok()).collect();
        let now = now();
        match (kind, &n[..]) {
            ("A", &[pin @ 0..64, mv]) => {
                let p = &mut self.pins[pin as usize];
                // Solder sends another reading after each change of a pin.
                if !p.stale(self.known) {
                    p.mv = mv as i32;
                    self.waves.remove(&(pin as u8));
                    self.sense(pin as u8, now);
                }
            }
            ("K", &[count]) => self.known = count as u32,
            ("E", &[a @ 0..64, b @ 0..64, edges]) => {
                let e = self.encoders.entry(a as u8).or_default();
                e.b = b as u8;
                if e.pending == 0 && e.quarter == 0 {
                    e.next = e.next.max(self.step_end);
                }
                e.pending += edges as i32;
            }
            // Edges are spread over the time that this step allows.
            ("T", &[end]) => {
                for e in self.encoders.values_mut() {
                    let left = e.pending.unsigned_abs() as i64 * 4 + (4 - e.quarter as i64) % 4;
                    if left > 0 {
                        e.gap = (end * 1000 - e.next).max(0) / left;
                    }
                }
                let (from, length) = (self.step_end, end * 1000 - self.step_end);
                let place = |p: (i64, i64)| (from + p.0 * length / 1_000_000, p.1);
                for w in self.waves.values_mut() {
                    while w.points.get(1).is_some_and(|p| p.0 < now * 1000) {
                        w.points.pop_front();
                    }
                    w.points.extend(w.new_points.drain(..).map(place));
                    w.edges.extend(w.new_edges.drain(..).map(place));
                }
                self.step_end = end * 1000;
                self.settled = self.known;
            }
            ("V", &[pin @ 0..64, count, ref rest @ ..]) => {
                let all: Vec<(i64, i64)> = rest.chunks_exact(2).map(|p| (p[0], p[1])).collect();
                let (points, edges) = all.split_at((count.max(0) as usize).min(all.len()));
                let w = self.waves.entry(pin as u8).or_default();
                (w.new_points, w.new_edges) = (points.into(), edges.into());
            }
            ("P", &[pin @ 0..64, us, trigger]) => {
                let p = &mut self.pins[pin as usize];
                (p.echo, p.trigger) = (us, trigger);
            }
            _ => {}
        }
    }

    fn high(&self, pin: i64) -> bool {
        // Also for an output whose input is off.
        usize::try_from(pin).ok().and_then(|p| self.pins.get(p)).is_some_and(|p| if p.output { p.latch } else { p.level })
    }

    /// Takes `pin clock load inhibit bits`.
    fn set_shifter(&mut self, text: &str) {
        let words: Vec<&str> = text.split(' ').collect();
        let [data, clock, load, inhibit, bits] = words[..] else { return };
        let number = |w: &str| w.parse::<i64>().unwrap_or(-1);
        let Ok(data @ 0..64) = data.parse::<u8>() else { return };
        let old = self.shifters.iter().position(|s| s.data == data).map(|i| self.shifters.remove(i));
        if bits == "-" {
            return;
        }
        let (taken, out) = old.map_or((bits.to_string(), 0), |s| (s.taken, s.out));
        let mut s = Shifter { data, clock: number(clock), load: number(load), inhibit: number(inhibit), inputs: bits.into(), taken, out };
        if !self.high(s.load) {
            (s.taken, s.out) = (s.inputs.clone(), 0);
        }
        self.shifters.push(s);
        self.show_shifters();
    }

    /// The program moves a pin.
    fn move_shifters(&mut self, pin: u8, rose: bool) {
        let mut all = std::mem::take(&mut self.shifters);
        let pin = i64::from(pin);
        for s in &mut all {
            if pin == s.load && !rose {
                (s.taken, s.out) = (s.inputs.clone(), 0);
            } else if rose && (pin == s.clock || pin == s.inhibit) && self.high(s.load)
                && !self.high(if pin == s.clock { s.inhibit } else { s.clock })
            {
                s.out += 1;
            }
        }
        self.shifters = all;
        self.show_shifters();
    }

    fn show_shifters(&mut self) {
        let levels: Vec<(u8, bool)> = self.shifters.iter().map(|s| (s.data, s.level())).collect();
        for (pin, level) in levels {
            if self.pins[pin as usize].level != level {
                // The program may read it right now, and a handler runs soon after.
                self.edge(pin, level, nanos());
            }
        }
    }

    /// Schmitt trigger: between the thresholds the old level stands.
    fn sense(&mut self, pin: u8, now: i64) {
        if self.shifters.iter().any(|s| s.data == pin) {
            return;
        }
        let p = &self.pins[pin as usize];
        let level = if p.mv > 2000 { true } else if p.mv < 1000 { false } else { p.level };
        if level != p.level {
            self.edges.push_back((pin, level, now * 1000));
        }
    }

    fn play_waves(&mut self, until: i64) -> i64 {
        let mut due = i64::MAX;
        for (pin, w) in &mut self.waves {
            while w.edges.front().is_some_and(|e| e.0 <= until) {
                let (at, level) = w.edges.pop_front().unwrap();
                self.edges.push_back((*pin, level != 0, at));
            }
            due = due.min(w.edges.front().map_or(i64::MAX, |e| e.0 / 1000 + 1));
        }
        due
    }

    fn millivolts(&self, pin: u8, now: i64) -> i64 {
        let Some(w) = self.waves.get(&pin).filter(|w| w.points.len() > 1) else { return i64::from(self.pins[pin as usize].mv) };
        let i = w.points.partition_point(|p| p.0 <= now).clamp(1, w.points.len() - 1);
        let ((t0, a), (t1, b)) = (w.points[i - 1], w.points[i]);
        a + (b - a) * (now - t0).clamp(0, t1 - t0) / (t1 - t0).max(1)
    }

    /// Queues the edges due by now, and says when the next one is.
    fn play(&mut self, now: i64) -> i64 {
        let mut due = self.play_waves(now * 1000);
        for (a, e) in &mut self.encoders {
            while (e.pending != 0 || e.quarter != 0) && e.next <= now * 1000 {
                if e.quarter == 0 {
                    e.forwards = e.pending > 0;
                    e.pending -= e.pending.signum();
                }
                // Quadrature: B is high at A's rising edge when turning forwards.
                self.edges.push_back(match e.quarter {
                    0 => (e.b, e.forwards, e.next),
                    1 => (*a, true, e.next),
                    2 => (e.b, !e.forwards, e.next),
                    _ => (*a, false, e.next),
                });
                e.quarter = (e.quarter + 1) % 4;
                e.next += e.gap;
            }
            if e.pending != 0 || e.quarter != 0 {
                due = due.min(e.next / 1000 + 1);
            }
        }
        for i in 0..64u8 {
            let p = &mut self.pins[i as usize];
            if p.echo_at > 0 {
                let high = p.echoing(now);
                if high != p.level {
                    let at = if high { p.echo_at } else { p.echo_at + p.echo };
                    self.edges.push_back((i, high, at * 1000));
                }
                let end = p.echo_at + p.echo;
                if now >= end {
                    p.echo_at = 0;
                } else {
                    due = due.min(if now < p.echo_at { p.echo_at } else { end });
                }
            }
        }
        self.edges.make_contiguous().sort_by_key(|e| e.2);
        due
    }

    /// Applies one edge and returns whether a handler must run.
    fn edge(&mut self, pin: u8, level: bool, at: i64) -> bool {
        let p = &mut self.pins[pin as usize];
        let changed = p.level != level;
        p.level = level;
        self.note(pin, at);
        let p = &mut self.pins[pin as usize];
        if !changed || p.output || !p.input {
            return false;
        }
        p.raised |= p.event == ANY_EDGE || p.event == if level { RISING } else { FALLING };
        p.raised && p.listening
    }

    /// Level interrupts repeat for as long as the level lasts.
    fn levels(&mut self) -> bool {
        let mut any = false;
        for p in self.pins.iter_mut().filter(|p| p.listening && p.input && !p.output && p.matches()) {
            p.raised = true;
            any = true;
        }
        any
    }

    fn say(&mut self, text: &str) {
        self.text.extend(text.bytes().filter(|b| *b != 1 && *b != b'\r'));
        self.written = now();
    }

    fn once(&mut self, text: String) {
        if self.said.insert(text.clone()) {
            if self.text.last().is_some_and(|b| *b != b'\n') {
                self.say("\n");
            }
            self.say(&format!("Simulator: {text}\n"));
        }
    }

    fn report(&mut self, now: i64, force: bool) {
        use std::fmt::Write as _;
        if !force && now - self.last_report < 2000 {
            return;
        }
        self.last_report = now;
        let mut out = String::new();
        let (channels, timers, mut modes) = (self.channels, self.timers, self.modes);
        for (i, p) in self.pins.iter_mut().enumerate().filter(|(_, p)| p.dirty) {
            p.dirty = false;
            let _ = match p.pwm {
                _ if !p.output || p.pwm.is_none() && p.open_drain && p.latch => {
                    modes = modes.wrapping_add(1);
                    p.asked = modes;
                    writeln!(out, "\x01M {i} {}", p.mode())
                }
                Some(c) => {
                    let (hz, bits) = timers[channels[c].timer];
                    p.dirty = channels[c].fading(now);
                    let duty = channels[c].duty(now) / f64::from(bits).exp2();
                    writeln!(out, "\x01W {i} {:.6} {hz:.1}", duty.min(1.))
                }
                None => {
                    p.settle(now);
                    let span = (now - p.reported) as f64;
                    let fast = p.toggles > 1 && span > 0.;
                    // Once the toggling stops, the plain level must follow.
                    p.dirty = fast;
                    let duty = if fast { p.high as f64 / span } else { f64::from(u8::from(p.latch)) };
                    let hz = if fast { f64::from(p.toggles) * 5e5 / span } else { 0. };
                    writeln!(out, "\x01W {i} {duty:.4} {hz:.1} {}", u8::from(p.latch))
                }
            };
            (p.high, p.toggles, p.reported) = (0, 0, now);
        }
        self.modes = modes;
        if self.watch.pins == 0 {
            out.push_str(&std::mem::take(&mut self.watch.told));
        } else {
            for pin in 0..64 {
                // The duty of a fade changes by itself.
                if self.pins[pin as usize].pwm.is_some() {
                    self.note_now(pin);
                }
            }
            self.watch.report(nanos(), &mut out);
        }
        // Whole lines only, unless the rest does not come.
        let whole = match self.text.iter().rposition(|b| *b == b'\n') {
            _ if force || now - self.written > 300_000 => self.text.len(),
            Some(i) => i + 1,
            None => 0,
        };
        let mut bytes = out.into_bytes();
        bytes.extend(self.text.drain(..whole));
        if bytes.last().is_some_and(|b| *b != b'\n') {
            bytes.push(b'\n');
        }
        if !bytes.is_empty() {
            let mut stdout = std::io::stdout().lock();
            if stdout.write_all(&bytes).and_then(|_| stdout.flush()).is_err() {
                std::process::exit(0); // Solder is gone.
            }
        }
    }
}

/// Runs the program's GPIO handler, or does what esp-hal does without one.
fn interrupt() {
    let handler = *HANDLER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(handler) = handler {
        handler();
    }
    let mut c = chip();
    for i in 0..64 {
        let p = &mut c.pins[i];
        if !(p.raised && p.listening) {
            continue;
        }
        if handler.is_none() {
            p.listening = false;
        } else if !p.matches() {
            p.raised = false;
            c.once(format!("the interrupt handler ended without clear_interrupt() on GPIO{i}. A real board would run it again forever."));
        }
    }
}

fn hardware() {
    loop {
        let mut c = chip();
        while let Some(line) = c.inbox.pop_front() {
            c.receive(&line);
        }
        let t = nanos();
        let due = c.play(t / 1000);
        while let Some((pin, level, at)) = c.edges.pop_front() {
            if c.edge(pin, level, at) {
                drop(c);
                interrupt();
                c = chip();
            }
        }
        PLAYED.store(t, SeqCst);
        if c.levels() {
            drop(c);
            interrupt();
            c = chip();
        }
        c.report(now(), false);
        if c.inbox.is_empty() {
            let wait = (due.saturating_sub(now())).clamp(30, 1000) as u64;
            drop(WAKE.wait_timeout(c, Duration::from_micros(wait)));
        }
    }
}

/// Runs the program. Called by the `main` that `#[esp_hal::main]` makes.
pub fn start(program: fn() -> !) -> ! {
    now();
    if let Ok(order) = std::env::var("SOLDER_WATCH") {
        chip().watch(&order);
    }
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map_or("an unknown place".into(), |l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        let payload = info.payload();
        let why = payload.downcast_ref::<&str>().copied().or(payload.downcast_ref::<String>().map(String::as_str)).unwrap_or("no message");
        chip().say(&format!("\n====================== PANIC ======================\npanicked at {place}:\n{why}\n"));
        end(&format!("The program panicked at {place}: {why}. A real board stops here until it is reset."), 101);
    }));
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().split(b'\n').map_while(Result::ok) {
            let mut line = String::from_utf8_lossy(&line).into_owned();
            let end = line.strip_prefix("\x01T ").and_then(|w| w.split(' ').next()?.parse().ok()).map(extended);
            if let Some(end) = end {
                line = format!("\x01T {}", end / 1000);
            }
            chip().inbox.push_back(line);
            // Only now, so that the clock never passes edges that are still unknown.
            if let Some(end) = end {
                GRANTED.store(end, SeqCst);
            }
            WAKE.notify_all();
        }
        // Solder closed the link, so this process must not linger.
        std::process::exit(0);
    });
    std::thread::spawn(hardware);
    println!("\x01H");
    // A chip starts in a circuit that is already powered.
    while GRANTED.load(SeqCst) == 0 || !chip().inbox.is_empty() {
        std::thread::sleep(Duration::from_millis(1));
    }
    chip().encoders.clear();
    chip().waves.clear();
    BEGUN.store(true, SeqCst);
    BUSY.set(Some((now(), now())));
    println!("\x01B");
    program()
}

fn end(why: &str, code: i32) -> ! {
    chip().report(now(), true);
    if !why.is_empty() {
        println!("\x01X {}", why.replace(['\n', '\r'], " "));
    }
    std::process::exit(code)
}

/// Solder restarts the program when it ends with this code.
pub fn restart() -> ! {
    end("", 42)
}

/// Prints a remark about the simulation, but only the first time.
pub fn notice(text: String) {
    chip().once(text);
}

// ---- Serial text ----

pub fn print(text: &str) {
    let mut c = chip();
    c.say(text);
    if c.text.len() > 16384 {
        c.report(now(), true);
    }
}

pub fn print_bytes(bytes: &[u8]) {
    let mut c = chip();
    c.text.extend(bytes.iter().filter(|b| **b != 1 && **b != b'\r'));
    c.written = now();
}

pub fn flush() {
    chip().report(now(), true);
}

pub fn typed() -> usize {
    breathe();
    chip().serial.len()
}

/// Reads what was typed, waiting for at least one character for up to `wait`.
pub fn read(buffer: &mut [u8], wait: Option<Duration>) -> usize {
    if buffer.is_empty() {
        return 0;
    }
    let mut c = chip();
    match wait {
        None => c = TYPED.wait_while(c, |c| c.serial.is_empty()).unwrap_or_else(|e| e.into_inner()),
        Some(Duration::ZERO) => {}
        Some(t) => c = TYPED.wait_timeout_while(c, t, |c| c.serial.is_empty()).unwrap_or_else(|e| e.into_inner()).0,
    }
    let n = buffer.len().min(c.serial.len());
    for (to, from) in buffer.iter_mut().zip(c.serial.drain(..n)) {
        *to = from;
    }
    drop(c);
    breathe();
    n
}

// ---- Pins ----

fn pin<T>(gpio: u8, change: impl FnOnce(&mut Pin) -> T) -> T {
    let mut c = chip();
    let result = change(&mut c.pins[gpio as usize]);
    c.note_now(gpio);
    result
}

/// What the chip does to a pin when a driver takes it.
pub fn init_pin(gpio: u8) {
    pin(gpio, |p| {
        (p.input, p.output, p.pwm, p.open_drain) = (false, false, None, false);
        (p.dirty, p.unread) = (true, true);
    });
}

pub fn set_pull(gpio: u8, pull: Pull) {
    pin(gpio, |p| {
        if p.pull != pull {
            p.pull = pull;
            p.dirty = true;
            if pull != Pull::None {
                p.level = pull == Pull::Up;
            }
        }
    });
}

pub fn set_input_enable(gpio: u8, on: bool) {
    pin(gpio, |p| p.input = on);
}

pub fn set_output_enable(gpio: u8, on: bool) {
    pin(gpio, |p| {
        if p.output != on {
            let t = now();
            p.output = on;
            p.dirty = true;
            (p.since, p.high, p.toggles, p.reported) = (t, 0, 0, t);
        }
    });
}

pub fn set_open_drain(gpio: u8, on: bool) {
    pin(gpio, |p| {
        p.dirty |= p.open_drain != on;
        p.open_drain = on;
    });
}

pub fn set_latch(gpio: u8, high: bool) {
    let mut c = chip();
    let t = now();
    let p = &mut c.pins[gpio as usize];
    if p.latch == high {
        return;
    }
    p.settle(t);
    p.latch = high;
    p.toggles += 1;
    p.dirty |= p.output;
    c.note_now(gpio);
    let p = &mut c.pins[gpio as usize];
    if high {
        p.rose = t;
    } else if p.output && p.pwm.is_none() && (2..5000).contains(&(t - p.rose)) {
        // A short pulse is what triggers a distance sensor.
        for p in c.pins.iter_mut().filter(|p| p.echo > 0 && !p.output && p.trigger == gpio.into() && p.echo_at == 0) {
            p.echo_at = t + 400;
        }
    }
    if !c.shifters.is_empty() && c.pins[gpio as usize].output {
        c.move_shifters(gpio, high);
    }
}

pub fn latch(gpio: u8) -> bool {
    pin(gpio, |p| p.latch)
}

/// The first look at an input waits until the circuit has seen its pull resistor, or a
/// button held at the start would not count.
fn look(gpio: u8) {
    for _ in 0..5000 {
        let mut c = chip();
        let settled = c.settled;
        let p = &mut c.pins[gpio as usize];
        if !p.unread || !p.input || p.output {
            return;
        }
        if !p.stale(settled) {
            p.unread = false;
            // Not an edge, so no interrupt.
            p.level = if p.mv > 2000 { true } else if p.mv < 1000 { false } else { p.level };
            c.edges.retain(|e| e.0 != gpio);
            return;
        }
        drop(c);
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn level(gpio: u8) -> bool {
    breathe();
    look(gpio);
    let c = chip();
    c.level(gpio, now())
}

/// Millivolts on a pin, within what the chip can measure.
pub fn millivolts(gpio: u8) -> u32 {
    breathe();
    chip().millivolts(gpio, nanos()).clamp(0, 3300) as u32
}

pub fn listen(gpio: u8, event: Option<u8>) {
    if event.is_some() {
        look(gpio);
    }
    pin(gpio, |p| {
        p.listening = event.is_some();
        if let Some(e) = event {
            (p.event, p.raised) = (e, false);
        }
    });
}

pub fn is_listening(gpio: u8) -> bool {
    pin(gpio, |p| p.listening)
}

pub fn clear_interrupt(gpio: u8) {
    pin(gpio, |p| p.raised = false);
}

pub fn is_interrupt_set(gpio: u8) -> bool {
    breathe();
    pin(gpio, |p| p.raised)
}

pub fn set_gpio_handler(handler: fn()) {
    *HANDLER.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
}

// ---- PWM ----

pub fn pwm_timer(timer: usize, hz: f64, bits: u32) {
    let mut c = chip();
    c.timers[timer] = (hz, bits);
    let on_timer = c.channels.map(|channel| channel.timer == timer);
    c.refresh(|channel| on_timer[channel]);
}

pub fn pwm_attach(channel: usize, timer: usize, gpio: u8) {
    let mut c = chip();
    c.channels[channel].timer = timer;
    c.pins[gpio as usize].pwm = Some(channel);
    c.pins[gpio as usize].dirty = true;
    c.note_now(gpio);
}

/// Sets the duty, reaching it gradually when `fade` gives a start value and a length.
pub fn pwm_duty(channel: usize, duty: u32, fade: Option<(u32, Duration)>) {
    let mut c = chip();
    c.channels[channel].duty = duty;
    c.channels[channel].fade = fade.map(|(from, length)| (from, now(), length.as_micros() as i64));
    c.refresh(|p| p == channel);
}

pub fn pwm_fading(channel: usize) -> bool {
    breathe();
    chip().channels[channel].fading(now())
}

impl Chip {
    /// Notes a change of PWM on the pins of these channels.
    fn refresh(&mut self, which: impl Fn(usize) -> bool) {
        for pin in 0..64 {
            if self.pins[pin as usize].pwm.is_some_and(&which) {
                self.pins[pin as usize].dirty = true;
                self.note_now(pin);
            }
        }
    }
}
