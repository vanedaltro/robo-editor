//! The hardware around the processor: pins, what the circuit does to them, and tones. It
//! behaves like the desktop simulator, whose `runtime.cpp` is the reference.
//!
//! All times are in nanoseconds since the start.

use crate::board::{BOARDS, Board, PINS, PinSet};
use crate::engine::{Pin, Sensed};
use crate::logic::Answer;
use std::collections::{BTreeMap, VecDeque};

/// More changes in one step than any scope can show.
const MOST_CHANGES: usize = 8192;
/// A handler could never keep up with more edges in one step.
const MOST_COUNTS: i32 = 1000;
const TONES: usize = 128;

pub const RISING: i32 = 1;
pub const FALLING: i32 = 2;
pub const CHANGE: i32 = 3;

#[derive(Clone)]
pub struct PinState {
    mode: i32,
    /// What the sketch writes, and what the circuit does to the pin.
    latch: bool,
    level: bool,
    pub mv: i32,
    pub duty: u32,
    pub bits: i32,
    pub hz: f64,
    pub pwm: bool,
    pub sensed: bool,
    dac: Option<f64>,
    /// The PWM channel the pin follows, when the sketch works with channels.
    pub channel: Option<usize>,
    /// Nobody has read it since it became an input.
    unread: bool,
    /// The next reading counts even if it is the same as before.
    fresh: bool,
    /// When the sketch made it high, and when the circuit last changed it.
    rose: i64,
    pub moved: i64,
    /// The function to call, with its argument, and for which edges.
    pub handler: Option<(u32, Option<u32>)>,
    pub edge: i32,
    shown: Option<Pin>,
}

impl PinState {
    fn output(&self) -> bool {
        self.mode & 3 == 3
    }
    fn driven(&self) -> bool {
        // An open-drain output lets go of the pin to make it high.
        self.output() && !(self.mode & 0x10 != 0 && self.latch) && !self.pwm && self.dac.is_none()
    }
    pub fn read(&self) -> bool {
        if self.driven() { self.latch } else { self.level }
    }
    pub fn is_output(&self) -> bool {
        self.output()
    }
    pub fn latch(&self) -> bool {
        self.latch
    }
    pub fn show(&self) -> Pin {
        if self.pwm {
            return Pin::Drive { duty: (f64::from(self.duty) / (1u64 << self.bits.clamp(0, 31)) as f64).min(1.), hz: self.hz };
        }
        if let Some(volts) = self.dac {
            return Pin::Volts(volts);
        }
        if self.driven() {
            return Pin::Drive { duty: self.latch as u8 as f64, hz: 1000. };
        }
        if self.mode & 4 != 0 { Pin::PullUp } else if self.mode & 8 != 0 { Pin::PullDown } else { Pin::Input }
    }
}

#[derive(Clone, Default)]
pub struct Channel {
    pub hz: f64,
    pub bits: i32,
    pub duty: u32,
    pub used: bool,
}

/// An encoder on a motor. The engine tells whole counts for each step, but a shaft turns
/// evenly, so this follows the counts with a steady speed and is never more than one off.
struct Encoder {
    a: u8,
    b: u8,
    /// Counts so far, and those that this step brings.
    count: i64,
    new: i32,
    /// The place of the shaft in counts at the start and end of this step.
    from: f64,
    to: f64,
    speed: f64,
    /// Which quarter of a count it is in.
    quarter: i64,
}

impl Encoder {
    fn follow(&mut self) {
        self.count += i64::from(std::mem::take(&mut self.new));
        self.from = self.to;
        let guess = self.from + self.speed;
        self.to = guess.clamp(self.count as f64, self.count as f64 + 15. / 16.);
        let wrong = self.to - guess;
        // A jump means that the speed has changed, and a little that it was not quite right.
        if wrong.abs() > 1. { self.speed = self.to - self.from } else { self.speed += 0.35 * wrong }
    }
    /// The share of the step until the next edge.
    fn next(&self) -> Option<f64> {
        let q = self.quarter as f64 / 4.;
        if self.to >= q + 0.25 {
            Some((q + 0.25 - self.from) / (self.to - self.from))
        } else if self.to < q {
            Some((q - self.from) / (self.to - self.from))
        } else {
            None
        }
        .map(|t| if t.is_finite() { t.clamp(0., 1.) } else { 0. })
    }
}

/// A distance sensor: its answer in nanoseconds, and the pulse that runs now.
struct Echo {
    pin: u8,
    trigger: u8,
    length: i64,
    /// Start and end of the pulse, and whether it is high now.
    pulse: Option<(i64, i64, bool)>,
}

/// A shift register with inputs: what it is told by the engine, what it has taken from its
/// inputs, and how many bits of that are out.
struct Shifter {
    answer: Answer,
    taken: String,
    out: usize,
}

/// A voltage from the circuit that changes within the step.
struct Played {
    pin: u8,
    /// When, and millivolts. Between two of them it moves evenly.
    points: Vec<(i64, i32)>,
    edges: VecDeque<(i64, bool)>,
}

struct Tone {
    pin: u8,
    hz: u32,
    length: i64,
    at: i64,
}

pub struct Hardware {
    pub pins: Vec<PinState>,
    pub channels: Vec<Channel>,
    pub analog_bits: i32,
    /// Millivolts that `analogRead` answers its highest number for.
    pub reference: i64,
    pub pwm_bits: i32,
    pub pwm_hz: i32,
    encoders: Vec<Encoder>,
    echoes: Vec<Echo>,
    waves: Vec<Played>,
    shifters: Vec<Shifter>,
    tones: VecDeque<Tone>,
    /// The pin that plays until then, if the tone has an end.
    playing: Option<u8>,
    tone_end: i64,
    /// The pin of the last tone.
    sounding: Option<u8>,
    /// Pins whose handler has to run.
    pub raised: PinSet,
    pub board: &'static Board,
    /// When something happens next by itself.
    pub next: i64,
    from: i64,
    to: i64,
    pub changes: Vec<(f64, u8, Pin)>,
    pub pixels: Vec<(u8, Vec<u8>)>,
    /// The states that drawn state machines went to.
    pub machines: Vec<(String, usize)>,
}

pub fn valid(pin: i64) -> Option<usize> {
    usize::try_from(pin).ok().filter(|p| *p < PINS as usize)
}

impl Hardware {
    pub fn new() -> Self {
        let pin = PinState {
            mode: 0, latch: false, level: false, mv: 0, duty: 0, bits: 8, hz: 1000., pwm: false, sensed: false, dac: None, channel: None, unread: false, fresh: true, rose: 0,
            moved: 0, handler: None, edge: 0, shown: None,
        };
        Self {
            board: &BOARDS[0], pins: vec![pin; PINS as usize], channels: vec![Channel { hz: 5000., bits: 8, ..Channel::default() }; 16], analog_bits: 12, reference: 3300, pwm_bits: 8, pwm_hz: 1000, encoders: Vec::new(),
            echoes: Vec::new(), waves: Vec::new(), shifters: Vec::new(), tones: VecDeque::new(), playing: None, tone_end: 0, sounding: None, raised: 0, next: i64::MAX, from: 0, to: 0, changes: Vec::new(), pixels: Vec::new(), machines: Vec::new(),
        }
    }

    pub fn set_board(&mut self, board: &'static Board) {
        (self.board, self.analog_bits, self.reference) = (board, board.chip.analog_bits() as i32, (board.chip.volts() * 1000.) as i64);
    }

    /// The pins as the sketch has set them up.
    pub fn shown(&self) -> BTreeMap<u8, Pin> {
        self.pins.iter().enumerate().filter_map(|(i, p)| Some((i as u8, p.shown?))).collect()
    }
    /// The board restarts: all pins let go, and the circuit stays.
    pub fn reset(&mut self, now: i64) {
        let old = std::mem::replace(self, Self::new());
        self.set_board(old.board);
        (self.from, self.to, self.changes, self.pixels, self.encoders) = (old.from, old.to, old.changes, old.pixels, old.encoders);
        (self.echoes, self.shifters) = (old.echoes, old.shifters);
        for (i, (p, o)) in self.pins.iter_mut().zip(old.pins).enumerate() {
            (p.level, p.mv, p.sensed, p.moved) = (o.level, o.mv, o.sensed, o.moved);
            if o.shown.is_some_and(|s| s != Pin::Input) {
                p.shown = Some(Pin::Input);
                self.changes.push(((now - self.from) as f64 / 1e9, i as u8, Pin::Input));
            } else {
                p.shown = o.shown;
            }
        }
        self.plan();
    }

    /// What the pins do while the chip sleeps.
    pub fn sleep(&mut self, nap: &crate::power::Nap, now: i64) {
        if nap.deep {
            self.reset(now);
        }
        let to = nap.pins(&self.shown(), |g| self.pins[g as usize].pwm);
        for (g, pin) in to {
            self.set(g as usize, pin, now);
        }
    }
    /// And when it goes on.
    pub fn wake(&mut self, now: i64) {
        for i in (0..self.pins.len()).filter(|i| self.pins[*i].shown.is_some()).collect::<Vec<_>>() {
            self.note(i, now);
        }
    }
    fn set(&mut self, pin: usize, to: Pin, at: i64) {
        if self.pins[pin].shown.replace(to) != Some(to) {
            self.changes.push(((at - self.from).max(0) as f64 / 1e9, pin as u8, to));
        }
    }

    /// Takes over what the circuit does during the step between these times.
    pub fn take(&mut self, sensed: &Sensed, from: i64, to: i64) {
        (self.from, self.to) = (from, to);
        for (pin, volts) in &sensed.gpio {
            let Some(p) = self.pins.get_mut(*pin as usize) else { continue };
            let mv = (volts * 1000.).round().clamp(-9999., 99999.) as i32;
            let same = (p.mv - mv).abs() < 2 && p.sensed && !p.fresh;
            if same {
                continue;
            }
            (p.mv, p.sensed, p.fresh) = (mv, true, false);
            let held = p.driven() || p.pwm || self.echoes.iter().any(|e| e.pin == *pin) || self.encoders.iter().any(|e| e.a == *pin || e.b == *pin)
                || sensed.answers.iter().any(|a| a.data == *pin) || sensed.waves.iter().any(|w| w.gpio == *pin);
            // Schmitt trigger: between the thresholds the old level stands.
            let (low, high) = self.board.reads();
            if !held && !(low..=high).contains(&(f64::from(mv) / 1000.)) {
                self.edge(*pin, f64::from(mv) > high * 1000., from);
            }
        }
        for (a, b, n) in &sensed.encoders {
            if *a >= PINS || *b >= PINS {
                continue;
            }
            let i = self.encoders.iter().position(|e| (e.a, e.b) == (*a, *b)).unwrap_or_else(|| {
                self.encoders.retain(|e| e.a != *a);
                self.encoders.push(Encoder { a: *a, b: *b, count: 0, new: 0, from: 0., to: 0., speed: 0., quarter: 0 });
                self.encoders.len() - 1
            });
            self.encoders[i].new = (*n).clamp(-MOST_COUNTS, MOST_COUNTS);
        }
        self.encoders.iter_mut().for_each(Encoder::follow);
        for (pin, trigger, us) in &sensed.echoes {
            if *pin >= PINS {
                continue;
            }
            let length = i64::from(*us) * 1000;
            match self.echoes.iter_mut().find(|e| e.pin == *pin) {
                Some(e) => (e.trigger, e.length) = (*trigger, length),
                None => self.echoes.push(Echo { pin: *pin, trigger: *trigger, length, pulse: None }),
            }
        }
        self.echoes.retain(|e| e.pulse.is_some() || sensed.echoes.iter().any(|s| s.0 == e.pin));
        for e in &mut self.echoes {
            if !sensed.echoes.iter().any(|s| s.0 == e.pin) {
                e.length = 0;
            }
        }
        let at = |share: f64| from + (share * (to - from) as f64) as i64;
        self.waves = sensed.waves.iter().filter(|w| w.gpio < PINS).map(|w| Played {
            pin: w.gpio,
            points: w.points.iter().map(|(t, v)| (at(*t), (v * 1000.).round() as i32)).collect(),
            edges: w.edges.iter().map(|(t, high)| (at(*t), *high)).collect(),
        }).collect();
        let mut old = std::mem::take(&mut self.shifters);
        for a in &sensed.answers {
            let kept = old.iter().position(|s| s.answer.data == a.data).map(|i| old.swap_remove(i));
            let (mut taken, mut out) = kept.map_or((a.bits.clone(), 0), |s| (s.taken, s.out));
            if !self.high(Some(a.load)) {
                (taken, out) = (a.bits.clone(), 0);
            }
            self.shifters.push(Shifter { answer: a.clone(), taken, out });
        }
        self.show_shifters(from);
        self.plan();
    }

    fn at(&self, share: f64) -> i64 {
        self.from + (share * (self.to - self.from) as f64) as i64
    }
    fn plan(&mut self) {
        let encoders = self.encoders.iter().filter_map(|e| Some(self.at(e.next()?)));
        let echoes = self.echoes.iter().filter_map(|e| e.pulse.map(|(up, down, high)| if high { down } else { up }));
        let tone = if self.playing.is_some() { Some(self.tone_end) } else { self.tones.front().map(|t| t.at) };
        let waves = self.waves.iter().filter_map(|w| Some(w.edges.front()?.0));
        self.next = encoders.chain(echoes).chain(tone).chain(waves).min().unwrap_or(i64::MAX);
    }

    /// Does everything that is due, in its order.
    pub fn serve(&mut self, now: i64) {
        while self.next <= now {
            let at = self.next;
            if let Some(i) = self.echoes.iter().position(|e| e.pulse.is_some_and(|(up, down, high)| if high { down <= at } else { up <= at })) {
                let e = &mut self.echoes[i];
                let pin = e.pin;
                let high = e.pulse.is_some_and(|p| p.2);
                e.pulse = if high { None } else { e.pulse.map(|(up, down, _)| (up, down, true)) };
                self.edge(pin, !high, at);
            } else if let Some(i) = self.encoders.iter().position(|e| e.next().is_some_and(|s| self.at(s) <= at)) {
                let e = &mut self.encoders[i];
                let forwards = e.to >= e.quarter as f64 / 4. + 0.25;
                e.quarter += if forwards { 1 } else { -1 };
                // Quadrature: A rises at each whole count, and B is high then when turning
                // forwards.
                let (a, b) = [(true, true), (true, false), (false, false), (false, true)][(e.quarter & 3) as usize];
                let (pa, pb) = (e.a, e.b);
                self.edge(pa, a, at);
                self.edge(pb, b, at);
            } else if let Some(w) = self.waves.iter_mut().find(|w| w.edges.front().is_some_and(|e| e.0 <= at)) {
                let (pin, high) = (w.pin, w.edges.pop_front().is_some_and(|e| e.1));
                if !self.pins[pin as usize].driven() {
                    self.edge(pin, high, at);
                }
            } else {
                self.music(at);
            }
            self.plan();
        }
    }

    /// What the converter of a pin measures at this moment, within its range.
    pub fn millivolts(&self, pin: usize, now: i64) -> i64 {
        let mv = match self.waves.iter().find(|w| w.pin as usize == pin) {
            Some(w) => {
                let i = w.points.partition_point(|p| p.0 <= now).clamp(1, w.points.len() - 1);
                let ((t0, a), (t1, b)) = (w.points[i - 1], w.points[i]);
                i64::from(a) + i64::from(b - a) * (now - t0).clamp(0, t1 - t0) / (t1 - t0).max(1)
            }
            None => i64::from(self.pins[pin].mv),
        };
        mv.clamp(0, (self.board.chip.volts() * 1000.) as i64)
    }

    fn high(&self, pin: Option<u8>) -> bool {
        pin.and_then(|p| self.pins.get(p as usize)).is_some_and(PinState::read)
    }
    /// The sketch moves a pin.
    fn move_shifters(&mut self, pin: u8, rose: bool, at: i64) {
        let mut all = std::mem::take(&mut self.shifters);
        for Shifter { answer: a, taken, out } in &mut all {
            if a.load == pin && !rose {
                (*taken, *out) = (a.bits.clone(), 0);
            } else if rose && self.high(Some(a.load)) && [(a.clock, a.inhibit), (a.inhibit, a.clock)].iter().any(|(moved, other)| *moved == Some(pin) && !self.high(*other)) {
                *out += 1;
            }
        }
        self.shifters = all;
        self.show_shifters(at);
    }
    fn show_shifters(&mut self, at: i64) {
        let levels: Vec<(u8, bool)> = self.shifters.iter().map(|s| (s.answer.data, s.taken.as_bytes().get(s.out.min(s.taken.len() - 1)) == Some(&b'1'))).collect();
        for (pin, level) in levels.into_iter().filter(|l| l.0 < PINS) {
            self.edge(pin, level, at);
        }
    }

    /// The circuit changes a pin.
    fn edge(&mut self, pin: u8, level: bool, at: i64) {
        let p = &mut self.pins[pin as usize];
        if p.level == level {
            return;
        }
        (p.level, p.moved) = (level, at);
        if p.handler.is_some() && !p.output() && (p.edge == CHANGE || (p.edge == RISING) == level && matches!(p.edge, RISING | FALLING)) {
            self.raised |= 1 << pin;
        }
    }

    /// To be called after everything that the sketch does to a pin.
    fn note(&mut self, pin: usize, at: i64) {
        let now = self.pins[pin].show();
        if self.pins[pin].shown.replace(now) != Some(now) && self.changes.len() < MOST_CHANGES {
            // Tones may have ended before this step.
            self.changes.push(((at - self.from).max(0) as f64 / 1e9, pin as u8, now));
        }
    }

    pub fn mode(&mut self, pin: usize, mode: i32, now: i64) {
        let avr = self.board.is_avr();
        let p = &mut self.pins[pin];
        if p.mode == mode && !p.pwm && p.dac.is_none() {
            return;
        }
        let before = p.driven();
        p.unread = p.mode == 0 && mode & 3 != 3;
        if avr && mode & 3 != 3 {
            p.latch = mode & 4 != 0;
        }
        (p.mode, p.pwm, p.dac) = (mode, false, None);
        if !p.driven() {
            p.fresh = true;
            // Until the circuit answers, a pin keeps its charge or follows its resistor.
            if before {
                p.level = p.latch;
            }
            if mode & 4 != 0 {
                p.level = true;
            }
            if mode & 8 != 0 {
                p.level = false;
            }
        }
        self.note(pin, now);
    }
    /// Whether this is the first look at an input, for which the circuit has to answer
    /// first, or a button held at the start would not count.
    pub fn first_look(&mut self, pin: usize) -> bool {
        std::mem::take(&mut self.pins[pin].unread)
    }

    pub fn write(&mut self, pin: usize, high: bool, now: i64) {
        let p = &mut self.pins[pin];
        // As on the chip, an input keeps what is written for when it becomes an output.
        if !p.output() {
            p.latch = high;
            // On some chips this switches the pull-up.
            if self.board.write_pulls() {
                self.mode(pin, if high { 0x05 } else { 1 }, now);
            }
            return;
        }
        if p.latch == high && !p.pwm && p.dac.is_none() {
            return;
        }
        (p.latch, p.pwm, p.dac) = (high, false, None);
        let open = p.mode & 0x10 != 0;
        p.fresh |= open;
        if high {
            p.rose = now;
        }
        // A short pulse makes the distance sensors on this pin measure.
        let pulse = now - p.rose;
        if !high && pulse >= 2000 && pulse < 5_000_000 {
            for e in self.echoes.iter_mut().filter(|e| e.trigger as usize == pin && e.pulse.is_none() && e.length > 0) {
                e.pulse = Some((now + 400_000, now + 400_000 + e.length, false));
                self.next = self.next.min(now + 400_000);
            }
        }
        self.note(pin, now);
        if !self.shifters.is_empty() {
            self.move_shifters(pin as u8, high, now);
        }
    }

    pub fn drive(&mut self, pin: usize, duty: u32, hz: f64, bits: i32, now: i64) {
        let p = &mut self.pins[pin];
        if p.pwm && p.duty == duty && p.hz == hz && p.bits == bits {
            return;
        }
        (p.pwm, p.mode, p.duty, p.hz, p.bits, p.dac) = (true, 3, duty, hz, bits, None);
        self.note(pin, now);
    }
    pub fn dac(&mut self, pin: usize, volts: f64, now: i64) {
        (self.pins[pin].pwm, self.pins[pin].dac) = (false, Some(volts));
        self.note(pin, now);
    }
    /// All pins of a channel do the same.
    pub fn follow(&mut self, channel: usize, now: i64) {
        self.channels[channel].used = true;
        let c = self.channels[channel].clone();
        for pin in 0..self.pins.len() {
            if self.pins[pin].channel == Some(channel) {
                self.drive(pin, c.duty, c.hz, c.bits, now);
            }
        }
    }

    /// As in the ESP32 core, tones wait in a queue and end by themselves. Zero hertz stops
    /// one. Returns whether there was room.
    pub fn tone(&mut self, pin: usize, hz: u32, length: i64, now: i64) -> bool {
        if self.tones.len() >= TONES {
            return false;
        }
        self.tones.push_back(Tone { pin: pin as u8, hz, length, at: now });
        self.plan();
        self.serve(now);
        true
    }
    /// As on other chips than the ESP32: a new tone takes the place of the one before, and
    /// while a pin plays, the others cannot.
    pub fn tone_now(&mut self, pin: usize, hz: u32, length: i64, now: i64) {
        self.serve(now);
        let sounds = |p: &PinState| p.pwm && p.duty > 0;
        if self.sounding.is_some_and(|s| s as usize != pin && sounds(&self.pins[s as usize])) || (hz == 0 && self.sounding != Some(pin as u8)) {
            return;
        }
        self.tones.clear();
        (self.playing, self.tone_end, self.sounding) = (None, now, Some(pin as u8));
        self.tones.push_back(Tone { pin: pin as u8, hz, length, at: now });
        self.plan();
        self.serve(now);
    }
    fn silence(&mut self, pin: u8, at: i64) {
        let p = &self.pins[pin as usize];
        if p.pwm {
            self.drive(pin as usize, 0, p.hz, p.bits, at);
        }
    }
    fn music(&mut self, now: i64) {
        loop {
            if let Some(pin) = self.playing {
                if self.tone_end > now {
                    return;
                }
                self.silence(pin, self.tone_end);
                self.playing = None;
            }
            let Some(t) = self.tones.pop_front() else { return };
            let at = self.tone_end.max(t.at);
            if t.hz > 0 { self.drive(t.pin as usize, 512, f64::from(t.hz), 10, at) } else { self.silence(t.pin, at) }
            if t.length > 0 {
                (self.playing, self.tone_end) = (Some(t.pin), at + t.length);
            }
        }
    }
}
