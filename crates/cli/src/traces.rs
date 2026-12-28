//! Signals as text: lanes, measurements and units, for the `scope` command and the Scope panel.

use solder_core::board::Pad;
use solder_core::circuit::board_pad;
use solder_core::capture::{Analog, Cell, Channels, Digital, Ns};
use solder_core::circuit::{Circuit, End, Kind};
use solder_core::board::Board;
use solder_core::edit::parse_value;
use solder_core::scope::Point;
use crate::canvas::end_name;

/// What simulated signals leave out, to be shown wherever they are.
pub const REDRAWN: &str = "Simulated. PWM edges are redrawn from duty cycle and frequency, not recorded one by one.";
pub const SOLVED: &str = "Simulated. Voltages are worked out at every change of a pin. PWM edges are redrawn from duty cycle and frequency, \
    and with fast PWM the ripple of capacitors and motors is not shown.";

/// Three digits, without zeros at the end.
fn short(v: f64) -> String {
    let digits = if v.abs() >= 100. { 0 } else if v.abs() >= 10. { 1 } else { 2 };
    let text = format!("{v:.digits$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').into() } else { text }
}

pub fn time_text(t: Ns) -> String {
    let v = t as f64;
    match v.abs() {
        a if a < 1e3 => format!("{} ns", short(v)),
        a if a < 1e6 => format!("{} µs", short(v / 1e3)),
        a if a < 1e9 => format!("{} ms", short(v / 1e6)),
        _ => format!("{} s", short(v / 1e9)),
    }
}

pub fn hz_text(hz: f64) -> String {
    match hz {
        v if v >= 1e6 => format!("{} MHz", short(v / 1e6)),
        v if v >= 1e3 => format!("{} kHz", short(v / 1e3)),
        v => format!("{} Hz", short(v)),
    }
}

/// Reads times such as `10ms`, `500us` or `2s`.
pub fn parse_time(text: &str) -> Result<Ns, String> {
    let t = text.trim();
    let at = t.find(|c: char| c.is_alphabetic()).unwrap_or(t.len());
    let scale = match &t[at..] {
        "us" | "µs" => 1e3,
        "ms" => 1e6,
        "s" => 1e9,
        _ => return Err("write a number and us, ms or s, such as 10ms".into()),
    };
    let ns = t[..at].trim().parse::<f64>().map_err(|_| "write a number and us, ms or s, such as 10ms")? * scale;
    if (1e3..=3.6e12).contains(&ns) { Ok(ns.round() as Ns) } else { Err("choose a time from 1us to 3600s".into()) }
}

/// Reads rates such as `100k` or `2000`.
pub fn parse_rate(text: &str) -> Result<u32, String> {
    let t = text.trim();
    let rate = parse_value(t.strip_suffix("Hz").or(t.strip_suffix("hz")).unwrap_or(t));
    rate.filter(|r| (1. ..=1e9).contains(r)).map(|r| r.round() as u32).ok_or_else(|| "write samples a second, such as 100k".into())
}

/// A pin such as `4`, its voltage as `4 volts`, or a leg such as `LED A` or `LED #5 A`.
pub fn parse_point(text: &str, volts: bool, circuit: &Circuit, board: &Board) -> Result<Point, String> {
    let name = text.trim().to_lowercase();
    let (name, volts) = name.strip_suffix(" volts").map_or((name.as_str(), volts), |n| (n.trim(), true));
    if let Some(gpio) = board.pin_named(&name.to_uppercase()) {
        if !board.has_pin(gpio) {
            return Err(format!("{} has no {}.", if board.is_arduino() { board.name } else { board.chip.name() }, board.pin(gpio)));
        }
        if !volts {
            return Ok(Point::Level(gpio));
        }
        let end = circuit.board_part().and_then(|p| Some(End { part: p.id, terminal: p.terminal(&board.pin(gpio), board)? }));
        return end.map(Point::Volts).ok_or_else(|| format!("{} has no pin on this board, so its voltage is unknown.", board.pin(gpio)));
    }
    let ends = circuit.parts.iter().flat_map(|p| (0..p.terminal_count(board)).map(move |terminal| End { part: p.id, terminal }));
    let found: Vec<End> = ends.filter(|e| {
        [end_name(circuit, *e, board), exact_name(circuit, *e, board)].iter().any(|n| n.to_lowercase() == name)
    }).collect();
    match found[..] {
        [] => Err(format!("Nothing is called \"{}\". Try a pin such as 4, or a leg such as LED A.", text.trim())),
        // The board has several GND pins, all joined.
        [first, ..] if found.iter().all(|e| e.part == first.part) => Ok(Point::Volts(first)),
        _ => {
            let names: Vec<String> = found.iter().map(|e| exact_name(circuit, *e, board)).collect();
            Err(format!("Several parts have that name. Choose one of: {}.", names.join(", ")))
        }
    }
}

/// `LED #5 A`, which no other leg is called.
fn exact_name(c: &Circuit, e: End, board: &Board) -> String {
    match c.part(e.part) {
        Some(p) if p.kind != Kind::Board && p.kind.columns().is_none() => {
            format!("{} #{} {}", p.kind.spec().name, p.id, p.terminal_name(e.terminal, board))
        }
        _ => end_name(c, e, board),
    }
}

pub fn point_name(point: Point, circuit: Option<&Circuit>, board: &Board) -> String {
    let (e, c) = match (point, circuit) {
        (Point::Level(gpio), _) => return board.pin(gpio),
        (_, None) => return "?".into(),
        (Point::Volts(e), Some(c)) => (e, c),
    };
    let name = end_name(c, e, board);
    let twins = c.parts.iter().filter(|p| c.part(e.part).is_some_and(|q| q.kind == p.kind)).count();
    let pin = c.part(e.part).is_some_and(|p| p.kind == Kind::Board) && matches!(board_pad(board, e.terminal), Some(Pad::Io(_)));
    if pin { format!("{name} volts") } else if twins > 1 { exact_name(c, e, board) } else { name }
}

/// One text row, or two if `tall`. `▒` stands for pulses too narrow to draw,
/// and a gap for time in which the level is not known.
pub fn digital_rows(c: &Digital, from: Ns, to: Ns, width: usize, tall: bool) -> Vec<String> {
    let cells = c.columns(from, to, width);
    let row = |glyph: fn(&Cell) -> char| cells.iter().map(glyph).collect::<String>();
    if !tall {
        return vec![row(|c| match (c.level, c.edges) {
            (None, _) => ' ',
            (_, 2..) => '▒',
            (_, 1) => '│',
            (Some(high), _) => if high { '▔' } else { '▁' },
        })];
    }
    let top = row(|c| match (c.level, c.edges) {
        (None, _) => ' ',
        (_, 2..) => '▒',
        (Some(rising), 1) => if rising { '┌' } else { '┐' },
        (Some(high), _) => if high { '─' } else { ' ' },
    });
    let bottom = row(|c| match (c.level, c.edges) {
        (None, _) => ' ',
        (_, 2..) => '▒',
        (Some(rising), 1) => if rising { '┘' } else { '└' },
        (Some(high), _) => if high { ' ' } else { '─' },
    });
    vec![top, bottom]
}

/// The lowest and highest voltage to draw, never closer than 0.1 V, so noise stays small.
pub fn volt_range(c: &Analog, from: Ns, to: Ns) -> Option<(f64, f64)> {
    let (lo, hi) = c.line(from, to).fold((f64::MAX, f64::MIN), |r, s| (r.0.min(s.volts), r.1.max(s.volts)));
    let pad = ((0.1 - (hi - lo)) / 2.).max(0.);
    (lo <= hi).then_some((lo - pad, hi + pad))
}

/// A line drawn with braille dots, two across and four down in each cell.
pub fn analog_rows(c: &Analog, from: Ns, to: Ns, width: usize, height: usize) -> Vec<String> {
    let mut cells = vec![vec![0u8; width]; height];
    if let Some((lo, hi)) = volt_range(c, from, to) {
        let dots = height * 4;
        let y = |v: f64| ((hi - v) / (hi - lo) * (dots - 1) as f64).round().clamp(0., (dots - 1) as f64) as usize;
        let mut last: Option<f64> = None;
        for (x, col) in c.columns(from, to, width * 2).into_iter().enumerate() {
            let at = from + ((to - from) as f64 * (x as f64 + 0.5) / (width * 2) as f64) as Ns;
            let Some((a, b, end)) = col.map(|c| (c.min, c.max, c.last)).or_else(|| c.volts_at(at).map(|v| (v, v, v))) else {
                last = None;
                continue;
            };
            let (a, b) = last.map_or((a, b), |l| (a.min(l), b.max(l)));
            last = Some(end);
            for y in y(b)..=y(a) {
                cells[y / 4][x / 2] |= [[1, 2, 4, 64], [8, 16, 32, 128]][x % 2][y % 4];
            }
        }
    }
    let glyph = |b: u8| if b == 0 { ' ' } else { char::from_u32(0x2800 + b as u32).unwrap_or(' ') };
    cells.into_iter().map(|r| r.into_iter().map(glyph).collect()).collect()
}

/// `1 kHz, 25% high`
pub fn digital_text(c: &Digital, from: Ns, to: Ns) -> String {
    let t = c.timing(from, to);
    let count = c.edges(from, to).count();
    match (c.level(to).or(c.last_level()), t.frequency, t.duty) {
        (None, ..) => "no level known".into(),
        (_, Some(hz), Some(duty)) => format!("{}, {:.0}% high, {count} changes", hz_text(hz), duty * 100.),
        (Some(high), ..) if count == 0 => format!("stays {}", if high { "high" } else { "low" }),
        _ => format!("{count} change{}", if count == 1 { "" } else { "s" }),
    }
}

pub fn analog_text(c: &Analog, from: Ns, to: Ns) -> String {
    let m = c.measure(from, to);
    let (Some(min), Some(max)) = (m.min, m.max) else { return "no voltage known".into() };
    let mut out = format!("{min:.2} to {max:.2} V");
    if let (Some(mean), Some(rms)) = (m.mean, m.rms) {
        out += &format!(", mean {mean:.2} V, rms {rms:.2} V");
    }
    if let (Some(hz), Some(duty)) = (m.timing.frequency, m.timing.duty) {
        out += &format!(", {}, {:.0}% high", hz_text(hz), duty * 100.);
    }
    if let Some(s) = m.rise {
        out += &format!(", rises in {}", time_text((s * 1e9).round() as Ns));
    }
    if let Some(s) = m.fall {
        out += &format!(", falls in {}", time_text((s * 1e9).round() as Ns));
    }
    out
}

/// One finished capture. Time 0 is the trigger, or the start without one.
pub struct Picture {
    pub channels: Channels,
    pub from: Ns,
    pub to: Ns,
    pub triggered: bool,
    /// Stretches in which nobody looked at the pins.
    pub blind: Vec<(Ns, Ns)>,
    /// How far to trust it, one sentence each.
    pub notes: Vec<String>,
}

const NAME: usize = 12;

/// The column in which a moment falls.
pub fn column(at: Ns, from: Ns, to: Ns, width: usize) -> usize {
    let share = (at - from) as f64 / (to - from).max(1) as f64;
    ((share * width as f64) as usize).min(width.saturating_sub(1))
}

impl Picture {
    /// All lanes with their measurements, `width` columns wide.
    pub fn text(&self, width: usize) -> String {
        let (from, to) = (self.from, self.to);
        let wide = width.saturating_sub(NAME + 1).max(20);
        let mut out = String::new();
        let mut line = |name: &str, text: &str| {
            let name: String = name.chars().take(NAME).collect();
            out.push_str(format!("{name:<NAME$} {text}").trim_end());
            out.push('\n');
        };
        if self.triggered {
            line("trigger", &format!("{}▼", " ".repeat(column(0, from, to, wide))));
        }
        for c in &self.channels.digital {
            let rows = digital_rows(c, from, to, wide, true);
            line(&c.name, &rows[0]);
            line("", &rows[1]);
            line("", &digital_text(c, from, to));
        }
        for c in &self.channels.analog {
            let rows = analog_rows(c, from, to, wide, 6);
            let (lo, hi) = volt_range(c, from, to).unwrap_or_default();
            for (i, r) in rows.iter().enumerate() {
                let label = match i {
                    0 => c.name.clone(),
                    1 => format!("{hi:.2} V"),
                    5 => format!("{lo:.2} V"),
                    _ => String::new(),
                };
                line(&label, r);
            }
            line("", &analog_text(c, from, to));
        }
        if !self.blind.is_empty() {
            let mut marks = vec![' '; wide];
            for (a, b) in self.blind.iter().filter(|b| b.1 >= from && b.0 <= to) {
                marks[column((*a).max(from), from, to, wide)..=column((*b).min(to), from, to, wide)].fill('?');
            }
            line("not watched", &marks.into_iter().collect::<String>());
        }
        let (a, b) = (time_text(from), time_text(to));
        let gap = wide.saturating_sub(a.chars().count() + b.chars().count()).max(1);
        line("time", &format!("{a}{}{b}", " ".repeat(gap)));
        out
    }
}

/// The same signals with `zero` as time 0.
pub fn shifted(channels: &Channels, zero: Ns) -> Channels {
    let analog = channels.analog.iter().map(|c| {
        let mut out = Analog::new(c.name.clone(), c.len());
        for s in c.within(Ns::MIN, Ns::MAX) {
            out.push(s.at - zero, s.volts);
        }
        out
    });
    let digital = channels.digital.iter().map(|c| {
        let mut out = Digital::new(c.name.clone(), c.len());
        if let Some((since, until)) = c.extent() {
            // Edges alternate, so the first one tells the level before it.
            let first = c.edges(Ns::MIN, Ns::MAX).next().map(|e| !e.rising).or(c.last_level());
            out.push(since - zero, first == Some(true));
            for e in c.edges(Ns::MIN, Ns::MAX) {
                out.push(e.at - zero, e.rising);
            }
            out.advance(until - zero);
        }
        out
    });
    Channels { analog: analog.collect(), digital: digital.collect() }
}
