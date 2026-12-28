//! The functions of the library that the interpreter does by itself. Their declarations
//! are in `lib`, each with its name here in brackets.

use super::code::FUNCTIONS;
use crate::font::FONT;
use super::hw::valid;
use super::memory::{Crash, Memory};
use super::{part, text};
use super::types::Cell;
use super::vm::{Machine, Pulse, State, Wait};
use crate::i2c::{Bus, NO_ANSWER};

macro_rules! natives {
    ($($name:ident)*) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Native { $($name),* }
        impl Native {
            pub fn by_name(name: &str) -> Option<Native> {
                match name {
                    $(stringify!($name) => Some(Native::$name),)*
                    _ => None,
                }
            }
        }
    };
}
natives! {
    rest create count destroy
    size compare compare_some compare_loose copy_text copy_some find_char find_last_char find_text fill copy compare_bytes to_whole to_real parse_whole
    parse_whole_unsigned parse_real print_to print_to_some scan allocate free resize dice seed stop random
    critical number real format
    string_text string_copy string_drop string_assign string_assign_text string_find_char string_find string_find_last_char string_find_last string_part
    string_starts string_ends string_equals string_compare string_equals_loose string_lower string_upper string_remove string_trim string_replace_char
    string_replace string_add string_add_text string_add_char string_equals_text string_set string_join
    millis micros clock delay delay_us idle handling serial_write serial_available serial_peek serial_read serial_wait
    latch is_output reference pin_mode digital_write digital_read analog_read analog_volts analog_bits analog_write pwm_bits pwm_hz dac_write touch_read pulse_in tone strip machine
    ledc_attach ledc_setup ledc_attach_pin ledc_detach ledc_write ledc_read ledc_tone attach attach_arg detach
    task_start task_delete task_current restart sleep woke bus letter inset paint
    part_next part_done part_span part_volts part_get part_set part_take part_give
}

/// What the sketch does after a function.
pub enum Flow {
    Next,
    /// It waits, or something else has to happen first.
    Stop,
    /// It waits, and then calls the function once more.
    Again,
}
use Flow::{Again, Next, Stop};

const FULL: &str = "it ran out of memory";

// ---- Strings: address, length and room of their text, in 16 bytes ----

fn parts(m: &Memory, at: u32) -> Result<(u32, u32, u32), Crash> {
    Ok((m.load32(at)?, m.load32(at.wrapping_add(4))?, m.load32(at.wrapping_add(8))?))
}
fn string(m: &Memory, at: u32) -> Result<Vec<u8>, Crash> {
    let (p, n, _) = parts(m, at)?;
    if p == 0 { Ok(Vec::new()) } else { Ok(m.read(p, n)?.to_vec()) }
}
fn optional(m: &Memory, at: u32) -> Result<Vec<u8>, Crash> {
    if at == 0 { Ok(Vec::new()) } else { Ok(m.text(at)?.to_vec()) }
}
/// A new String where nothing was before.
fn begin(m: &mut Memory, at: u32, s: &[u8]) -> Result<(), Crash> {
    m.fill(at, 16, 0)?;
    if s.is_empty() { Ok(()) } else { assign(m, at, s) }
}
fn assign(m: &mut Memory, at: u32, s: &[u8]) -> Result<(), Crash> {
    let (p, _, room) = parts(m, at)?;
    let n = s.len() as u32;
    let mut to = p;
    if p == 0 || room < n {
        let room = n.max(room.saturating_mul(2).min(n + 4096)).max(15);
        to = m.allocate(room + 1, 1).ok_or(FULL)?;
        m.free(p)?;
        m.store(Cell::U32, at, u64::from(to))?;
        m.store(Cell::U32, at + 8, u64::from(room))?;
    }
    m.write(to, s)?;
    m.store(Cell::U8, to + n, 0)?;
    m.store(Cell::U32, at + 4, u64::from(n))
}
fn append(m: &mut Memory, at: u32, more: &[u8]) -> Result<(), Crash> {
    let (p, n, room) = parts(m, at)?;
    if p != 0 && n.saturating_add(more.len() as u32) <= room {
        m.write(p + n, more)?;
        m.store(Cell::U8, p + n + more.len() as u32, 0)?;
        return m.store(Cell::U32, at + 4, u64::from(n + more.len() as u32));
    }
    let mut s = string(m, at)?;
    s.extend(more);
    assign(m, at, &s)
}

fn find(s: &[u8], what: &[u8], from: usize) -> Option<usize> {
    if from > s.len() {
        return None;
    }
    if what.is_empty() {
        return Some(from);
    }
    s[from..].windows(what.len()).position(|w| w == what).map(|i| i + from)
}
fn find_last(s: &[u8], what: &[u8], from: usize) -> Option<usize> {
    let last = s.len().checked_sub(what.len())?.min(from);
    (0..=last).rev().find(|i| s[*i..].starts_with(what))
}
fn place(i: Option<usize>) -> u64 {
    i.map_or(u64::MAX, |i| i as u64)
}
/// Below, at or above zero, as C compares texts.
fn compare(a: &[u8], b: &[u8]) -> u64 {
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let at = |s: &[u8]| s.get(i).map_or(0, |c| i64::from(*c));
    (at(a) - at(b)) as u64
}
fn lower(s: &[u8]) -> Vec<u8> {
    s.to_ascii_lowercase()
}

/// `a` holds the arguments and takes the result. `x` tells which arguments behind the named
/// ones are floating-point numbers.
pub fn call(v: &mut Machine, t: &mut State, n: Native, x: u32, a: &mut [u64], bus: &mut Bus) -> Result<Flow, Crash> {
    let now = v.now;
    // The addresses among the arguments.
    let p = |i: usize| a[i] as u32;
    let pin = valid(a[0] as i64);
    let extras = |v: &Machine, from: usize| -> Vec<(u64, bool)> { v.extras(x).iter().enumerate().map(|(i, real)| (a[from + i], *real)).collect() };
    let text_of = |m: &Memory, at: u32, most: Option<usize>| -> Result<Vec<u8>, Crash> {
        match most {
            // It may lack the zero at its end then.
            Some(most) => {
                let mut out = Vec::new();
                while out.len() < most {
                    match m.load(Cell::U8, at.wrapping_add(out.len() as u32))? {
                        0 => break,
                        c => out.push(c as u8),
                    }
                }
                Ok(out)
            }
            None => Ok(m.text(at)?.to_vec()),
        }
    };
    v.debt += 200 + std::mem::take(&mut v.mem.sorted) as i64 * 100;
    // About what the chip needs to look at each byte of a text.
    let work = |v: &mut Machine, bytes: usize| v.debt += bytes as i64 * 10;
    match n {
        Native::rest => v.debt += 20_000,

        // ---- Memory ----
        Native::create => {
            let count = a[0] as i64;
            let size = count.checked_mul(a[1] as i64).filter(|_| count >= 0).ok_or("it asked for an array of a negative size")?;
            let at = u32::try_from(size).ok().and_then(|n| v.mem.allocate(n, count as u32)).ok_or(FULL)?;
            work(v, size as usize / 8);
            a[0] = u64::from(at);
        }
        Native::count => a[0] = u64::from(v.mem.block(p(0))?.1),
        Native::destroy | Native::free => {
            if p(0) != 0 {
                let size = v.mem.block(p(0))?.0;
                v.mem.free(p(0))?;
                work(v, size as usize / 8);
            }
        }
        Native::allocate => {
            let size = p(0);
            let at = v.mem.allocate(size, 1).unwrap_or(0);
            work(v, if at == 0 { 0 } else { size as usize / 8 });
            a[0] = u64::from(at);
        }
        Native::resize => {
            let (old, n) = (p(0), p(1));
            let to = if n == 0 { 0 } else { v.mem.allocate(n, 1).unwrap_or(0) };
            if old != 0 && (to != 0 || n == 0) {
                let size = v.mem.block(old)?.0;
                if to != 0 {
                    v.mem.copy(to, old, size.min(n))?;
                }
                v.mem.free(old)?;
                work(v, size as usize / 2);
            }
            a[0] = u64::from(to);
        }
        Native::fill => {
            v.mem.fill(p(0), p(2), a[1] as u8)?;
            work(v, p(2) as usize / 2);
        }
        Native::copy => {
            v.mem.copy(p(0), p(1), p(2))?;
            work(v, p(2) as usize / 2);
        }
        Native::compare_bytes => {
            let r = compare(v.mem.read(p(0), p(2))?, v.mem.read(p(1), p(2))?);
            work(v, p(2) as usize);
            a[0] = r;
        }

        // ---- Texts ----
        Native::size => {
            a[0] = v.mem.text(p(0))?.len() as u64;
            work(v, a[0] as usize);
        }
        Native::compare | Native::compare_loose => {
            let (x, y) = (v.mem.text(p(0))?, v.mem.text(p(1))?);
            let size = x.len().min(y.len());
            a[0] = if n == Native::compare { compare(x, y) } else { compare(&lower(x), &lower(y)) };
            work(v, size);
        }
        Native::compare_some => {
            let most = p(2) as usize;
            let (x, y) = (text_of(&v.mem, p(0), Some(most))?, text_of(&v.mem, p(1), Some(most))?);
            a[0] = compare(&x, &y);
            work(v, x.len() + y.len());
        }
        Native::copy_text => {
            let mut s = v.mem.text(p(1))?.to_vec();
            s.push(0);
            v.mem.write(p(0), &s)?;
            work(v, s.len());
        }
        Native::copy_some => {
            let most = p(2) as usize;
            // Fills up with zeros, and has none at the end when the text is too long.
            v.mem.fill(p(0), p(2), 0)?;
            let s = text_of(&v.mem, p(1), Some(most))?;
            v.mem.write(p(0), &s)?;
            work(v, most);
        }
        Native::find_char | Native::find_last_char => {
            let mut s = v.mem.text(p(0))?.to_vec();
            s.push(0);
            let c = a[1] as u8;
            let i = if n == Native::find_char { s.iter().position(|b| *b == c) } else { s.iter().rposition(|b| *b == c) };
            a[0] = i.map_or(0, |i| u64::from(p(0)) + i as u64);
            work(v, s.len());
        }
        Native::find_text => {
            let (s, what) = (v.mem.text(p(0))?, v.mem.text(p(1))?);
            let (i, size) = (find(s, what, 0), s.len() * (1 + what.len() / 16));
            a[0] = i.map_or(0, |i| u64::from(p(0)) + i as u64);
            work(v, size);
        }
        Native::to_whole => {
            let s = v.mem.text(p(0))?;
            let ((n, _, minus), size) = (text::whole(s, 10), s.len());
            work(v, size);
            a[0] = text::long(n, minus) as u64;
        }
        Native::to_real => {
            let s = v.mem.text(p(0))?;
            let (value, size) = (text::float(s).0, s.len());
            work(v, size);
            a[0] = value.to_bits();
        }
        Native::parse_whole | Native::parse_whole_unsigned => {
            let s = v.mem.text(p(0))?;
            let ((value, size, minus), all) = (text::whole(s, a[2] as u32), s.len());
            work(v, all);
            if p(1) != 0 {
                v.mem.store(Cell::U32, p(1), u64::from(p(0)) + size as u64)?;
            }
            a[0] = if n == Native::parse_whole {
                text::long(value, minus) as u64
            } else {
                let value = value.min(u64::from(u32::MAX)) as u32;
                u64::from(if minus { value.wrapping_neg() } else { value })
            };
        }
        Native::parse_real => {
            let s = v.mem.text(p(0))?;
            let ((value, size), all) = (text::float(s), s.len());
            work(v, all);
            if p(1) != 0 {
                v.mem.store(Cell::U32, p(1), u64::from(p(0)) + size as u64)?;
            }
            a[0] = value.to_bits();
        }
        Native::print_to | Native::print_to_some | Native::format => {
            let first = if n == Native::print_to_some { 2 } else { 1 };
            let args = extras(v, first + 1);
            let format = v.mem.text(p(first))?;
            let mut s = text::format(format, &args, |at, most| text_of(&v.mem, at, most))?;
            let size = s.len();
            v.debt += 5_000;
            work(v, size);
            match n {
                Native::format => begin(&mut v.mem, p(0), &s)?,
                Native::print_to => {
                    s.push(0);
                    v.mem.write(p(0), &s)?;
                }
                _ => {
                    let room = p(1) as usize;
                    s.truncate(room.saturating_sub(1));
                    s.push(0);
                    if room > 0 {
                        v.mem.write(p(0), &s)?;
                    }
                }
            }
            if n != Native::format {
                a[0] = size as u64;
            }
        }
        Native::scan => {
            let args = extras(v, 2);
            let (found, count) = text::scan(v.mem.text(p(0))?, v.mem.text(p(1))?);
            for (f, (to, _)) in found.into_iter().zip(args) {
                let to = to as u32;
                match f {
                    text::Found::Whole(n, size) => v.mem.store(match size { 1 => Cell::U8, 2 => Cell::U16, 8 => Cell::W64, _ => Cell::U32 }, to, n)?,
                    text::Found::Real(n, true) => v.mem.store(Cell::W64, to, n.to_bits())?,
                    text::Found::Real(n, false) => v.mem.store(Cell::U32, to, u64::from((n as f32).to_bits()))?,
                    text::Found::Text(mut s, end) => {
                        if end {
                            s.push(0);
                        }
                        v.mem.write(to, &s)?;
                    }
                }
            }
            v.debt += 5_000;
            a[0] = count as u64;
        }
        Native::number => {
            let mut s = text::number(a[1] as i64, a[2] as i64, a[3] as i64).into_bytes();
            s.push(0);
            v.mem.write(p(0), &s)?;
            v.debt += 500;
            a[0] = s.len() as u64 - 1;
        }
        Native::real => {
            let mut s = text::real(f64::from_bits(a[2]), a[3] as i64).into_bytes();
            s.truncate((p(1) as usize).saturating_sub(1));
            s.push(0);
            v.mem.write(p(0), &s)?;
            v.debt += 3_000;
            a[0] = s.len() as u64 - 1;
        }

        // ---- String ----
        Native::string_text => {
            let s = optional(&v.mem, p(1))?;
            begin(&mut v.mem, p(0), &s)?;
            work(v, s.len());
        }
        Native::string_copy => {
            let s = string(&v.mem, p(1))?;
            begin(&mut v.mem, p(0), &s)?;
            work(v, s.len());
        }
        Native::string_drop => {
            let (text, ..) = parts(&v.mem, p(0))?;
            v.mem.free(text)?;
            v.mem.fill(p(0), 16, 0)?;
        }
        Native::string_assign | Native::string_assign_text | Native::string_set | Native::string_add | Native::string_add_text => {
            let s = match n {
                Native::string_assign | Native::string_add => string(&v.mem, p(1))?,
                Native::string_set => v.mem.read(p(1), p(2))?.to_vec(),
                _ => optional(&v.mem, p(1))?,
            };
            if matches!(n, Native::string_add | Native::string_add_text) { append(&mut v.mem, p(0), &s)? } else { assign(&mut v.mem, p(0), &s)? }
            work(v, s.len());
        }
        Native::string_add_char => append(&mut v.mem, p(0), &[a[1] as u8])?,
        Native::string_join => {
            let mut s = string(&v.mem, p(1))?;
            s.extend(string(&v.mem, p(2))?);
            begin(&mut v.mem, p(0), &s)?;
            work(v, s.len());
        }
        Native::string_part => {
            let s = string(&v.mem, p(1))?;
            let (from, to) = (p(2) as usize, (p(3) as usize).min(s.len()));
            begin(&mut v.mem, p(0), s.get(from..to).unwrap_or(&[]))?;
            work(v, s.len());
        }
        Native::string_find_char | Native::string_find | Native::string_find_last_char | Native::string_find_last => {
            let s = string(&v.mem, p(0))?;
            let what = if matches!(n, Native::string_find | Native::string_find_last) { string(&v.mem, p(1))? } else { vec![a[1] as u8] };
            let from = p(2) as usize;
            a[0] = place(if matches!(n, Native::string_find | Native::string_find_char) { find(&s, &what, from) } else { find_last(&s, &what, from) });
            work(v, s.len() * (1 + what.len() / 16));
        }
        Native::string_starts | Native::string_ends | Native::string_equals | Native::string_equals_text | Native::string_equals_loose | Native::string_compare => {
            let (s, what) = (string(&v.mem, p(0))?, if n == Native::string_equals_text { optional(&v.mem, p(1))? } else { string(&v.mem, p(1))? });
            work(v, s.len() + what.len());
            a[0] = match n {
                Native::string_starts => s.get(p(2) as usize..).is_some_and(|s| s.starts_with(&what)).into(),
                Native::string_ends => s.ends_with(&what).into(),
                Native::string_equals_loose => s.eq_ignore_ascii_case(&what).into(),
                Native::string_compare => compare(&s, &what),
                _ => (s == what).into(),
            };
        }
        Native::string_lower | Native::string_upper | Native::string_trim | Native::string_remove | Native::string_replace_char | Native::string_replace => {
            let mut s = string(&v.mem, p(0))?;
            work(v, 3 * s.len());
            match n {
                Native::string_lower => s.make_ascii_lowercase(),
                Native::string_upper => s.make_ascii_uppercase(),
                Native::string_trim => {
                    let blank = |c: &u8| matches!(c, b' ' | b'\t' | b'\r' | b'\n');
                    s.truncate(s.iter().rposition(|c| !blank(c)).map_or(0, |i| i + 1));
                    s.drain(..s.iter().take_while(|c| blank(c)).count());
                }
                Native::string_remove => {
                    let from = p(1) as usize;
                    if from < s.len() {
                        s.drain(from..from.saturating_add(p(2) as usize).min(s.len()));
                    }
                }
                Native::string_replace_char => s.iter_mut().filter(|c| **c == a[1] as u8).for_each(|c| *c = a[2] as u8),
                _ => {
                    let (what, by) = (string(&v.mem, p(1))?, string(&v.mem, p(2))?);
                    let mut out = Vec::new();
                    let mut from = 0;
                    while let Some(i) = find(&s, &what, from).filter(|_| !what.is_empty()) {
                        out.extend(&s[from..i]);
                        out.extend(&by);
                        from = i + what.len();
                    }
                    out.extend(&s[from..]);
                    s = out;
                }
            }
            assign(&mut v.mem, p(0), &s)?;
        }

        // ---- Chance ----
        Native::dice => a[0] = u64::from(v.dice()),
        Native::seed => v.seed(a[0]),
        Native::random => {
            let (lo, hi) = (a[0] as i64, a[1] as i64);
            a[0] = if hi <= lo { lo } else { i64::from((lo + i64::from(v.dice()) % (hi - lo)) as i32) } as u64;
        }

        // ---- Time and tasks ----
        Native::stop => return Err("it called abort()".into()),
        Native::restart => {
            v.restart = true;
            return Ok(Stop);
        }
        Native::sleep => {
            // A handler of an interrupt cannot sleep.
            if v.handling {
                return Ok(Next);
            }
            let mut words = [0; crate::power::Nap::WORDS];
            for (i, w) in words.iter_mut().enumerate() {
                *w = v.mem.load(Cell::W64, p(0).wrapping_add(8 * i as u32))?;
            }
            v.nap = Some(crate::power::Nap::new(words));
            return Ok(Stop);
        }
        Native::woke => a[0] = if a[0] == 0 { v.woke.0 } else { v.woke.1 },
        Native::millis => a[0] = u64::from((v.clock() / 1_000_000) as u32),
        Native::micros => a[0] = u64::from((v.clock() / 1000) as u32),
        Native::clock => a[0] = (v.clock() / 1000) as u64,
        Native::delay | Native::idle | Native::serial_wait => {
            // A handler of an interrupt cannot wait.
            if v.handling || n == Native::serial_wait && !v.input.is_empty() {
                return Ok(Next);
            }
            let until = now + (a[0] as i64).max(0) * if n == Native::idle { 1000 } else { 1_000_000 };
            t.wait = if n == Native::serial_wait { Wait::Input(until) } else { Wait::Until(until) };
            return Ok(Stop);
        }
        Native::delay_us => {
            t.wait = Wait::Until(now + (a[0] as i64).max(0) * 1000);
            return Ok(Stop);
        }
        Native::handling => a[0] = v.handling as u64,
        Native::critical => {
            if !v.handling {
                let depth = a[0] as i32;
                t.critical = if depth == 0 { 0 } else { t.critical.saturating_add(depth).max(0) };
                // What had to wait runs at once.
                if t.critical == 0 && v.hw.raised != 0 {
                    return Ok(Stop);
                }
            }
        }
        Native::task_start => a[0] = v.start_task(p(0), a[1], p(2))? as u64,
        Native::task_current => a[0] = u64::from(t.handle),
        Native::task_delete => {
            if v.handling {
                return Ok(Next);
            }
            if p(0) == t.handle {
                t.over = true;
                return Ok(Stop);
            }
            v.end_task(p(0));
        }

        // ---- Serial ----
        Native::serial_write => {
            let bytes = v.mem.read(p(0), p(1))?.to_vec();
            v.debt += 3_000 + 1000 * bytes.len() as i64;
            v.print(&bytes);
        }
        Native::serial_available => a[0] = v.input.len() as u64,
        Native::serial_peek => a[0] = v.input.front().map_or(u64::MAX, |c| u64::from(*c)),
        Native::serial_read => a[0] = v.input.pop_front().map_or(u64::MAX, u64::from),

        // ---- Pins ----
        Native::pin_mode => {
            if let Some(pin) = pin {
                v.hw.mode(pin, a[1] as i32, now);
                bus.pin(pin as u8, v.hw.pins[pin].show());
            }
            v.debt += 500;
        }
        Native::digital_write => {
            if let Some(pin) = pin {
                v.hw.write(pin, a[1] as i32 != 0, now);
                bus.pin(pin as u8, v.hw.pins[pin].show());
            }
            v.debt += 200;
            // A shift register may have answered, and a handler wants to know.
            if v.hw.raised != 0 {
                return Ok(Stop);
            }
        }
        Native::digital_read | Native::analog_read | Native::analog_volts | Native::touch_read | Native::attach | Native::attach_arg | Native::pulse_in => {
            let Some(pin) = pin else {
                a[0] = if n == Native::touch_read { 60 } else { 0 };
                return Ok(Next);
            };
            // These may count otherwise than pins do.
            let number = pin as u8;
            let meant = match n {
                Native::analog_read => v.hw.board.analog_pin(number),
                Native::attach if !v.hw.board.chip.is_esp() => v.hw.board.interrupt_pin(number),
                _ => Some(number),
            };
            let Some(pin) = meant.map(usize::from) else {
                a[0] = 0;
                return Ok(Next);
            };
            if !v.handling && v.hw.first_look(pin) {
                v.held = true;
                t.wait = Wait::Readings;
                return Ok(Again);
            }
            let mv = v.hw.millivolts(pin, now);
            let state = &mut v.hw.pins[pin];
            match n {
                Native::digital_read => a[0] = state.read() as u64,
                Native::analog_volts => a[0] = mv as u64,
                Native::analog_read => a[0] = {
                    let top = (1i64 << v.hw.analog_bits) - 1;
                    if v.hw.board.chip.is_esp() { mv * top / 3300 } else { (mv * (top + 1) / v.hw.reference.max(1)).min(top) }
                } as u64,
                Native::touch_read => a[0] = if mv < 500 && state.sensed { 10 } else { 60 },
                Native::pulse_in => return pulse(v, t, pin, a),
                _ => {
                    let f = p(1);
                    if f < FUNCTIONS {
                        return Err("it gave attachInterrupt() a pointer that is no function".into());
                    }
                    let (arg, edge) = if n == Native::attach { (None, a[2]) } else { (Some(p(2)), a[3]) };
                    (state.handler, state.edge) = (Some((f, arg)), edge as i32);
                    v.hw.raised &= !(1 << pin);
                }
            }
            v.debt += if n == Native::digital_read { 100 } else { 20_000 };
        }
        Native::detach => {
            let meant = pin.and_then(|p| if v.hw.board.chip.is_esp() { Some(p) } else { v.hw.board.interrupt_pin(p as u8).map(usize::from) });
            if let Some(pin) = meant {
                v.hw.pins[pin].handler = None;
                v.hw.raised &= !(1 << pin);
            }
        }
        Native::latch => a[0] = pin.map_or(0, |p| v.hw.pins[p].latch() as u64),
        Native::is_output => a[0] = pin.map_or(0, |p| v.hw.pins[p].is_output() as u64),
        Native::reference => v.hw.reference = i64::from(a[0] as i32),
        Native::analog_bits => v.hw.analog_bits = (a[0] as i32).clamp(9, 16),
        Native::pwm_bits => v.hw.pwm_bits = (a[0] as i32).clamp(1, 20),
        Native::pwm_hz => v.hw.pwm_hz = a[0] as i32,
        Native::analog_write => {
            if let Some(pin) = pin {
                let (bits, hz) = (v.hw.pwm_bits, v.hw.pwm_hz);
                let top = (1i64 << bits) - 1;
                let value = i64::from(a[1] as i32).clamp(0, top);
                let board = v.hw.board;
                if board.dac(pin as u8) && !board.chip.is_esp() {
                    let (low, high) = board.dac_volts();
                    v.hw.dac(pin, low + (high - low) * value as f64 / top as f64, now);
                    v.debt += 1000;
                    return Ok(Next);
                }
                let hz = if board.chip.is_esp() { f64::from(hz) } else { board.pwm_hz(pin as u8).unwrap_or(0.) };
                if hz == 0. {
                    v.hw.mode(pin, 3, now);
                    v.hw.write(pin, value > top / 2, now);
                    v.debt += 1000;
                    return Ok(Next);
                }
                v.hw.pins[pin].channel = None;
                // The highest value means always on.
                v.hw.drive(pin, if value == top { top + 1 } else { value } as u32, hz, bits, now);
            }
            v.debt += 1000;
        }
        Native::dac_write => {
            if let Some(pin) = pin {
                v.hw.dac(pin, (a[1] as i64).clamp(0, 255) as f64 * 3.3 / 255., now);
            }
        }
        Native::machine => {
            // One that never rests would only fill the memory.
            if v.hw.machines.len() < 64 {
                let name = String::from_utf8_lossy(&optional(&v.mem, p(0))?).into_owned();
                v.hw.machines.push((name, p(1) as usize));
            }
        }
        Native::strip => {
            let n = p(2).min(30_000);
            if let Some(pin) = pin
                && n > 0
            {
                let data = v.mem.read(p(1), n)?.to_vec();
                crate::strip::keep(&mut v.hw.pixels, pin as u8, data);
            }
            // 1.25 µs for each bit.
            v.debt += 10_000 * i64::from(n);
        }
        Native::tone if !v.hw.board.chip.is_esp() => {
            if let Some(pin) = pin {
                v.hw.tone_now(pin, p(1), i64::from(p(2)) * 1_000_000, now);
            }
        }
        Native::tone => {
            if let Some(pin) = pin
                && !v.hw.tone(pin, p(1), i64::from(p(2)) * 1_000_000, now)
                && !v.handling
            {
                // The queue is full, so it waits for a tone to end.
                t.wait = Wait::Until(now + 1_000_000);
                return Ok(Again);
            }
        }
        Native::ledc_attach => {
            if let Some(pin) = pin {
                v.hw.pins[pin].channel = None;
                v.hw.drive(pin, 0, f64::from(p(1)), a[2] as i32, now);
            }
            a[0] = pin.is_some() as u64;
        }
        Native::ledc_setup => {
            let hz = f64::from_bits(a[1]);
            let Some(ch) = pin.filter(|c| *c < 16) else {
                a[0] = 0;
                return Ok(Next);
            };
            (v.hw.channels[ch].hz, v.hw.channels[ch].bits) = (hz, a[2] as i32);
            v.hw.follow(ch, now);
            a[0] = a[1];
        }
        Native::ledc_attach_pin => {
            if let (Some(pin), Some(ch)) = (pin, valid(a[1] as i64).filter(|c| *c < 16)) {
                v.hw.pins[pin].channel = Some(ch);
                v.hw.follow(ch, now);
            }
        }
        Native::ledc_detach => {
            if let Some(pin) = pin {
                let state = &mut v.hw.pins[pin];
                state.channel = None;
                let (hz, bits) = (state.hz, state.bits);
                v.hw.drive(pin, 0, hz, bits, now);
            }
        }
        Native::ledc_write | Native::ledc_read | Native::ledc_tone => {
            let tone = n == Native::ledc_tone;
            // Once a sketch has set up a channel, its number means the channel and not a pin.
            if let Some(ch) = pin.filter(|c| *c < 16 && v.hw.channels[*c].used) {
                let c = &mut v.hw.channels[ch];
                match n {
                    Native::ledc_read => {
                        a[0] = u64::from(c.duty);
                        return Ok(Next);
                    }
                    Native::ledc_write => c.duty = p(1),
                    _ => {
                        (c.duty, c.bits) = (if p(1) > 0 { 512 } else { 0 }, 10);
                        if p(1) > 0 {
                            c.hz = f64::from(p(1));
                        }
                    }
                }
                v.hw.follow(ch, now);
            } else if let Some(pin) = pin {
                let s = v.hw.pins[pin].clone();
                match n {
                    Native::ledc_read => {
                        a[0] = if s.pwm { u64::from(s.duty) } else { 0 };
                        return Ok(Next);
                    }
                    Native::ledc_write => v.hw.drive(pin, p(1), s.hz, s.bits, now),
                    _ => v.hw.drive(pin, if p(1) > 0 { 512 } else { 0 }, if p(1) > 0 { f64::from(p(1)) } else { s.hz }, 10, now),
                }
            }
            v.debt += 500;
            a[0] = if tone { a[1] } else { (n == Native::ledc_write) as u64 };
        }

        // ---- I2C and displays ----
        Native::bus => {
            let data = v.mem.read(p(3), p(4))?.to_vec();
            let camera = a[2] == 1000;
            let want = p(6).min(if camera { 640 * 480 * 3 } else { 1024 });
            let line = |i: usize| u8::try_from(a[i] as i64).ok();
            let (result, back) = if camera { bus.see(&data, want as usize) } else { match (line(0), line(1), line(2)) {
                (Some(sda), Some(scl), Some(address)) => bus.transfer(sda, scl, address, &data, want as usize),
                _ => (NO_ANSWER, Vec::new()),
            } };
            if result == 0 && want > 0 {
                v.mem.write(p(5), &back)?;
            }
            // Nine clocks per byte, as on the wire. A silent address ends it after one.
            let bytes = if result != 0 { 1 } else { 1 + data.len() as i64 + if want > 0 { 1 + i64::from(want) } else { 0 } };
            let time = 9 * bytes * 1_000_000_000 / i64::from(p(7).max(1000));
            a[0] = u64::from(result);
            if !v.handling {
                t.wait = Wait::Until(now + time);
                return Ok(Stop);
            }
        }
        Native::letter => {
            let row = FONT.get(a[0] as usize).and_then(|l| l.get(a[1] as usize));
            a[0] = row.map_or(0, |r| u64::from(*r));
        }
        Native::inset => {
            let [j, w, h, r] = [0, 1, 2, 3].map(|i| a[i] as i32 as i64);
            let r = r.min((w.min(h) - 1) / 2);
            let up = r - j.min(h - 1 - j);
            a[0] = if r > 0 && up > 0 { r - (((r as f64 + 0.5).powi(2) - (up * up) as f64).sqrt() - 0.5).round() as i64 } else { 0 } as u64;
        }
        Native::paint => paint(v, a)?,
        Native::part_next | Native::part_done | Native::part_span | Native::part_volts | Native::part_get | Native::part_set | Native::part_take | Native::part_give => return part::call(v, t, n, a),
    }
    Ok(Next)
}

fn pulse(v: &mut Machine, t: &mut State, pin: usize, a: &mut [u64]) -> Result<Flow, Crash> {
    let wanted = a[1] as i32 != 0;
    let mut s = t.pulse.take().unwrap_or(Pulse { until: v.now + i64::from(a[2] as u32) * 1000, phase: 0, rose: 0 });
    let p = &v.hw.pins[pin];
    let on = p.read() == wanted;
    // First the end of a pulse that runs already, then the start and end of the next one.
    if s.phase == 0 && !on {
        s.phase = 1;
    } else if s.phase == 1 && on {
        (s.phase, s.rose) = (2, p.moved);
    } else if s.phase == 2 && !on {
        a[0] = ((p.moved - s.rose) / 1000) as u64;
        return Ok(Next);
    }
    if v.now >= s.until || v.handling {
        a[0] = 0;
        return Ok(Next);
    }
    t.wait = Wait::Edge { pin, seen: p.moved, until: s.until };
    t.pulse = Some(s);
    Ok(Again)
}

/// Fills a rectangle in the buffer of a display, whose bytes are eight pixels high.
fn paint(v: &mut Machine, a: &[u64]) -> Result<(), Crash> {
    let [w, h, turn, x, y, wide, high, color] = [1, 2, 3, 4, 5, 6, 7, 8].map(|i| i64::from(a[i] as i32));
    let (across, down) = if turn & 1 == 1 { (h, w) } else { (w, h) };
    let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + wide).min(across), (y + high).min(down));
    if x0 >= x1 || y0 >= y1 || w <= 0 || h <= 0 {
        return Ok(());
    }
    // The corners as they lie on the display.
    let (left, right, top, bottom) = match turn & 3 {
        0 => (x0, x1, y0, y1),
        1 => (w - y1, w - y0, x0, x1),
        2 => (w - x1, w - x0, h - y1, h - y0),
        _ => (y0, y1, h - x1, h - x0),
    };
    let size = (w * ((h + 7) / 8)) as u32;
    v.debt += 8 * (right - left) * (bottom - top) / 4;
    let pixels = v.mem.part(a[0] as u32, size)?;
    for row in top / 8..=(bottom - 1) / 8 {
        let mask = (0..8).filter(|b| (top..bottom).contains(&(row * 8 + b))).fold(0u8, |m, b| m | 1 << b);
        for byte in &mut pixels[(row * w + left) as usize..(row * w + right) as usize] {
            match color {
                0 => *byte &= !mask,
                2 => *byte ^= mask,
                _ => *byte |= mask,
            }
        }
    }
    Ok(())
}
