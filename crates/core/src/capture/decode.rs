//! Reads UART, I2C and SPI traffic from digital channels.
//!
//! Every decoder reads the whole recording and accepts one that begins in the
//! middle of a frame. What it cannot place for certain is marked not `sure`.
//! A frame whose end has not arrived yet gives no note.

use super::{Digital, Ns};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// I2C start, or an SPI chip select.
    Start,
    /// I2C start without a stop before it.
    Restart,
    /// Seven-bit I2C address.
    Address { address: u8, read: bool },
    Data(u32),
    Ack,
    Nack,
    /// I2C stop, or the end of an SPI chip select.
    Stop,
    Error(&'static str),
}

impl Mark {
    /// Short text to draw on the signal.
    pub fn label(&self) -> String {
        match self {
            Self::Start => "S".into(),
            Self::Restart => "Sr".into(),
            Self::Address { address, read } => format!("0x{address:02X} {}", if *read { "R" } else { "W" }),
            Self::Data(v) => match char::from_u32(*v).filter(char::is_ascii_graphic) {
                Some(c) => format!("0x{v:02X} '{c}'"),
                None => format!("0x{v:02X}"),
            },
            Self::Ack => "ACK".into(),
            Self::Nack => "NACK".into(),
            Self::Stop => "P".into(),
            Self::Error(why) => (*why).into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub from: Ns,
    pub to: Ns,
    pub mark: Mark,
    /// False when the recording began mid-frame and the decoder had to guess
    /// where bytes start.
    pub sure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parity {
    None,
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    MsbFirst,
    LsbFirst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uart {
    pub baud: u32,
    /// Data bits, 5 to 9.
    pub bits: u8,
    pub parity: Parity,
    /// Stop bits, 1 or 2.
    pub stops: u8,
    /// For lines that idle low.
    pub inverted: bool,
}

impl Default for Uart {
    fn default() -> Self {
        Self { baud: 115_200, bits: 8, parity: Parity::None, stops: 1, inverted: false }
    }
}

const NO_STOP: &str = "No stop bit. The baud rate may be wrong.";
const BREAK: &str = "The line was held at its start level for a whole frame.";
const SHORT_START: &str = "This pulse is too short for a start bit.";
const PARITY: &str = "The parity bit does not match.";

/// One attempt to read a frame.
enum Frame {
    /// Its end has not arrived.
    Open,
    Good(u32),
    /// Value and why it is not to be trusted.
    Bad(Option<u32>, &'static str),
}

/// Good frames a guessed start must lead to before it counts as certain.
const PROOF: usize = 4;

impl Uart {
    fn bit(&self) -> f64 {
        1e9 / self.baud.max(1) as f64
    }
    /// Bits in a frame, with start and stop.
    fn length(&self) -> u32 {
        1 + self.bits.clamp(5, 9) as u32 + (self.parity != Parity::None) as u32 + self.stops.clamp(1, 2) as u32
    }
    /// The middle of bit `n`, where it is read.
    fn middle(&self, start: Ns, n: u32) -> Ns {
        start.saturating_add(((n as f64 + 0.5) * self.bit()) as Ns)
    }
    fn end(&self, start: Ns) -> Ns {
        start.saturating_add((self.length() as f64 * self.bit()) as Ns)
    }

    fn frame(&self, line: &Digital, start: Ns) -> Frame {
        let read = |n: u32| line.level(self.middle(start, n)).map(|l| l != self.inverted);
        let (bits, length) = (self.bits.clamp(5, 9) as u32, self.length());
        if read(0) == Some(true) {
            return Frame::Bad(None, SHORT_START);
        }
        if read(length - 1).is_none() {
            return Frame::Open;
        }
        let one = |n| read(n) == Some(true);
        let value = (0..bits).fold(0, |v, i| v | (one(i + 1) as u32) << i);
        let parity = self.parity != Parity::None && one(bits + 1);
        if (length - self.stops.clamp(1, 2) as u32..length).any(|n| !one(n)) {
            return Frame::Bad(None, if value == 0 && !parity { BREAK } else { NO_STOP });
        }
        let odd = (value.count_ones() + parity as u32) % 2 == 1;
        match self.parity {
            Parity::Even if odd => Frame::Bad(Some(value), PARITY),
            Parity::Odd if !odd => Frame::Bad(Some(value), PARITY),
            _ => Frame::Good(value),
        }
    }

    fn next_start(&self, line: &Digital, from: Ns) -> Option<Ns> {
        line.next_edge(from, self.inverted)
    }

    /// Where to look for the next start bit after a frame.
    fn resume(&self, start: Ns, frame: &Frame) -> Ns {
        match frame {
            Frame::Bad(_, SHORT_START) => start + 1,
            _ => self.middle(start, self.length() - 1),
        }
    }

    /// Whether the line was idle for a full frame before `start`, which no byte can look like.
    fn follows_idle(&self, line: &Digital, start: Ns) -> bool {
        let quiet = start.saturating_sub((self.length() as f64 * self.bit()) as Ns);
        line.level(quiet) == Some(!self.inverted) && line.edges(quiet.saturating_add(1), start - 1).next().is_none()
    }

    /// The first start bit after `from`, and the one from which on it is certain.
    /// Without an idle line, any falling edge might be data. The true start is
    /// within one frame, and only it keeps leading to stop bits.
    fn sync(&self, line: &Digital, from: Ns) -> Option<(Ns, Option<Ns>)> {
        let first = self.next_start(line, from)?;
        if self.follows_idle(line, first) {
            return Some((first, Some(first)));
        }
        let limit = self.end(first);
        let (mut clean, mut longest): (Vec<Vec<Ns>>, _) = (Vec::new(), (first, 0));
        let mut next = Some(first);
        while let Some(start) = next.filter(|t| *t < limit) {
            let (mut at, mut good, mut bad) = (Some(start), Vec::new(), false);
            while let Some(t) = at.filter(|_| good.len() < PROOF * 4) {
                let frame = self.frame(line, t);
                match frame {
                    Frame::Good(_) => good.push(t),
                    Frame::Open => break,
                    Frame::Bad(..) => {
                        bad = true;
                        break;
                    }
                }
                at = self.next_start(line, self.resume(t, &frame));
            }
            if good.len() > longest.1 {
                longest = (start, good.len());
            }
            if !bad && !good.is_empty() {
                clean.push(good);
            }
            next = self.next_start(line, start + 1);
        }
        let Some(best) = clean.first() else { return Some((longest.0, None)) };
        // A wrong guess may fall into step with the true one. What all agree on is certain.
        let agreed = best.iter().find(|t| clean.iter().all(|c| c.contains(t)));
        Some((best[0], agreed.copied().filter(|_| best.len() >= PROOF)))
    }

    pub fn decode(&self, line: &Digital) -> Vec<Note> {
        let mut notes = Vec::new();
        let Some((since, _)) = line.extent() else { return notes };
        let mut next = self.sync(line, since);
        while let Some((start, certain)) = next {
            let sure = certain.is_some_and(|t| start >= t);
            let frame = self.frame(line, start);
            let mut note = |to, mark| notes.push(Note { from: start, to, mark, sure });
            match frame {
                Frame::Open => break,
                Frame::Good(v) => note(self.end(start), Mark::Data(v)),
                Frame::Bad(v, why) => {
                    if let Some(v) = v {
                        note(self.end(start), Mark::Data(v));
                    }
                    let to = if why == SHORT_START { line.next_edge(start + 1, !self.inverted).unwrap_or(start) } else { self.end(start) };
                    note(to, Mark::Error(why));
                }
            }
            let from = self.resume(start, &frame);
            next = match frame {
                Frame::Bad(_, NO_STOP | BREAK) => self.sync(line, from),
                _ => self.next_start(line, from).map(|t| (t, certain.or_else(|| self.follows_idle(line, t).then_some(t)))),
            };
        }
        notes
    }
}

/// The speed of a UART line, from the lengths of its pulses. Rounded to a
/// usual rate when within 3 %. `None` with fewer than four pulses or if they
/// are not multiples of one length. Traffic without any single bit, such as
/// only `0x33`, reads as a slower rate.
pub fn estimate_baud(line: &Digital) -> Option<u32> {
    let edges: Vec<Ns> = line.edges(Ns::MIN, Ns::MAX).map(|e| e.at).collect();
    let mut widths: Vec<f64> = edges.windows(2).map(|w| (w[1] - w[0]) as f64).collect();
    widths.sort_by(f64::total_cmp);
    let mut guesses: Vec<f64> = Vec::new();
    for w in &widths {
        if guesses.last().is_none_or(|g| *w > g * 1.1) {
            guesses.push(*w);
        }
    }
    guesses.truncate(24);
    // Shortest first, so a glitch fails before the true bit is tried. The
    // shortest pulse may also be two or three bits.
    let parts = guesses.first().map(|g| [g / 2., g / 3.]).into_iter().flatten();
    let bit = guesses.iter().copied().chain(parts).find_map(|mut bit| {
        let near = |bit: f64| widths.partition_point(|w| *w <= bit * 10.5);
        for _ in 0..4 {
            let (mut a, mut b) = (0., 0.);
            for w in &widths[..near(bit)] {
                let n = (w / bit).round().max(1.);
                (a, b) = (a + n * w, b + n * n);
            }
            if b == 0. {
                return None;
            }
            bit = a / b;
        }
        let used = &widths[..near(bit)];
        let fit = used.iter().filter(|w| (*w / bit - (*w / bit).round().max(1.)).abs() < 0.2).count();
        (used.len() >= 4 && used.len() * 2 >= widths.len() && fit * 10 >= used.len() * 9).then_some(bit)
    })?;
    let baud = 1e9 / bit;
    let usual = [300, 1200, 2400, 4800, 9600, 14_400, 19_200, 31_250, 38_400, 57_600, 74_880, 115_200, 230_400,
        250_000, 460_800, 500_000, 921_600, 1_000_000, 1_500_000, 2_000_000, 3_000_000];
    let nearest = usual.into_iter().min_by(|a, b| (*a as f64 - baud).abs().total_cmp(&(*b as f64 - baud).abs()))?;
    Some(if (nearest as f64 / baud - 1.).abs() < 0.03 { nearest } else { baud.round() as u32 })
}

/// Reads an I2C bus. Ten-bit addresses appear as the two bytes they are sent as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct I2c;

impl I2c {
    pub fn decode(&self, scl: &Digital, sda: &Digital) -> Vec<Note> {
        const CUT: &str = "The transfer ended in the middle of a byte.";
        let mut notes: Vec<Note> = Vec::new();
        let (Some(a), Some(b)) = (scl.extent(), sda.extent()) else { return notes };
        let (since, until) = (a.0.max(b.0), a.1.min(b.1));
        // Changes at the same moment: the clock falls first and rises last, so
        // data that moves with the clock is not taken for a start or stop.
        let mut events: Vec<(Ns, u8, bool)> = scl.edges(since + 1, until).map(|e| (e.at, if e.rising { 2 } else { 0 }, e.rising)).collect();
        events.extend(sda.edges(since + 1, until).map(|e| (e.at, 1, e.rising)));
        events.sort_unstable();
        let (mut clock, mut data) = (scl.level(since) == Some(true), sda.level(since) == Some(true));
        // Between a start and a stop; before the first of either nothing is certain.
        let mut active = false;
        let (mut bits, mut value, mut first, mut from, mut fell) = (0, 0u8, false, 0, 0);
        let mut acked: Option<usize> = None;
        for (at, kind, level) in events {
            if kind == 1 {
                data = level;
                if !clock {
                    continue;
                }
                if let Some(i) = acked.take() {
                    notes[i].to = at;
                }
                let mut note = |from, to, mark| notes.push(Note { from, to, mark, sure: true });
                // The clock rose once to make room for this, which is not a data bit.
                if active && bits > 1 {
                    note(from, at, Mark::Error(CUT));
                }
                note(at, at, if level { Mark::Stop } else if active { Mark::Restart } else { Mark::Start });
                (active, first, bits) = (!level, true, 0);
                continue;
            }
            clock = level;
            if !clock {
                fell = at;
                if let Some(i) = acked.take() {
                    notes[i].to = at;
                }
                continue;
            }
            if !active {
                continue;
            }
            if bits == 0 {
                from = at;
            }
            if bits < 8 {
                value = value << 1 | data as u8;
                bits += 1;
                continue;
            }
            let mut note = |from, to, mark| notes.push(Note { from, to, mark, sure: true });
            note(from, fell, if first { Mark::Address { address: value >> 1, read: value & 1 == 1 } } else { Mark::Data(value as u32) });
            note(at, until, if data { Mark::Nack } else { Mark::Ack });
            acked = Some(notes.len() - 1);
            (first, bits) = (false, 0);
        }
        notes
    }
}

/// Reads one data line of an SPI bus. Decode MOSI and MISO separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spi {
    /// 0 to 3, as in `SPI_MODE0`.
    pub mode: u8,
    pub order: Order,
    /// Bits in a word, 1 to 32.
    pub bits: u8,
}

impl Default for Spi {
    fn default() -> Self {
        Self { mode: 0, order: Order::MsbFirst, bits: 8 }
    }
}

impl Spi {
    /// `select` is active low. Without it, a pause of 16 clocks starts a new
    /// word. A data change at the same moment as the clock counts as before it.
    pub fn decode(&self, clock: &Digital, data: &Digital, select: Option<&Digital>) -> Vec<Note> {
        const CUT: &str = "Chip select ended in the middle of a word.";
        const PAUSED: &str = "The clock paused in the middle of a word.";
        const IDLE: &str = "The clock idles at the wrong level for this SPI mode.";
        let mut notes = Vec::new();
        let Some((since, _)) = clock.extent() else { return notes };
        // Modes 0 and 3 read on the rising edge, 1 and 2 on the falling one.
        let rising = matches!(self.mode, 0 | 3);
        let mut events: Vec<(Ns, u8)> = clock.edges(Ns::MIN, Ns::MAX).filter(|e| e.rising == rising).map(|e| (e.at, 1)).collect();
        let mut gaps: Vec<Ns> = events.windows(2).map(|w| w[1].0 - w[0].0).collect();
        let pause = match gaps.len() {
            0 => Ns::MAX,
            n => gaps.select_nth_unstable(n / 2).1.saturating_mul(16),
        };
        if let Some(s) = select {
            events.extend(s.edges(Ns::MIN, Ns::MAX).map(|e| (e.at, if e.rising { 2 } else { 0 })));
            events.sort_unstable();
        }
        let mut on = select.is_none_or(|s| s.extent().and_then(|e| s.level(e.0)) == Some(false));
        let (mut sure, mut last) = (false, since);
        let (mut count, mut value, mut from) = (0u32, 0u32, 0);
        let width = self.bits.clamp(1, 32) as u32;
        for (at, kind) in events {
            let mut note = |from, to, mark, sure| notes.push(Note { from, to, mark, sure });
            if kind != 1 {
                if count > 0 && sure {
                    note(from, at, Mark::Error(CUT), true);
                }
                on = kind == 0;
                note(at, at, if on { Mark::Start } else { Mark::Stop }, true);
                if on && clock.level(at).is_some_and(|l| l != (self.mode >= 2)) {
                    note(at, at, Mark::Error(IDLE), true);
                }
                (sure, count, value) = (true, 0, 0);
                continue;
            }
            if !on {
                continue;
            }
            if select.is_none() && at - last > pause {
                if count > 0 && sure {
                    note(from, last, Mark::Error(PAUSED), true);
                }
                (sure, count, value) = (true, 0, 0);
            }
            last = at;
            let Some(bit) = data.level(at) else {
                // Bits before the data line was recorded leave the place in the word unknown.
                (sure, count, value) = (false, 0, 0);
                continue;
            };
            if count == 0 {
                from = at;
            }
            value = match self.order {
                Order::MsbFirst => value << 1 | bit as u32,
                Order::LsbFirst => value | (bit as u32) << count,
            };
            count += 1;
            if count == width {
                note(from, at, Mark::Data(value), sure);
                (count, value) = (0, 0);
            }
        }
        notes
    }
}
