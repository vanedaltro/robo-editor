//! Turns serial lines into plottable series.

use std::collections::VecDeque;

/// Extracts `(channel, value)` pairs from one line. Understands:
///
/// - `rpm:120,target:150` and `rpm=120 target=150` (Arduino Serial Plotter)
/// - `>rpm:120` (Teleplot)
/// - `12.5, 3, 4` (unnamed columns)
///
/// Ordinary log text yields nothing.
pub fn parse(line: &str) -> Vec<(String, f64)> {
    let line = line.trim();
    let line = line.strip_prefix('>').unwrap_or(line);
    if line.is_empty() || line.len() > 1024 {
        return Vec::new();
    }
    let parts: Vec<&str> = line.split([',', ';', '\t']).map(str::trim).filter(|s| !s.is_empty()).collect();
    let tokens: Vec<&str> = if parts.len() == 1 && line.matches([':', '=']).count() > 1 {
        line.split_whitespace().collect()
    } else {
        parts
    };
    let mut out = Vec::with_capacity(tokens.len());
    for (i, t) in tokens.iter().enumerate() {
        let (name, value) = match t.split_once([':', '=']) {
            Some((n, v)) => (n.trim().to_string(), v),
            None => (format!("ch{}", i + 1), *t),
        };
        let plain_name = name.len() <= 32
            && name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || "_-./ []".contains(c));
        // One bad token means this is prose, not data.
        match number(value) {
            Some(v) if plain_name => out.push((name, v)),
            _ => return Vec::new(),
        }
    }
    out
}

/// A finite number with an optional short unit, such as `3.3V` or `21.5 C`.
fn number(s: &str) -> Option<f64> {
    let s = s.trim();
    let end = s.find(|c: char| !(c.is_ascii_digit() || "+-.eE".contains(c))).unwrap_or(s.len());
    let (num, unit) = s.split_at(end);
    let unit = unit.trim();
    if unit.chars().count() > 4 || unit.chars().any(|c| c.is_ascii_digit() || ":()".contains(c)) {
        return None;
    }
    num.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub name: String,
    /// (seconds, value)
    pub points: VecDeque<(f64, f64)>,
    pub visible: bool,
}

pub struct Telemetry {
    pub channels: Vec<Channel>,
    /// When the first value came, which may be gone from the channels by now.
    pub first: Option<f64>,
    capacity: usize,
}

const MAX_CHANNELS: usize = 12;

impl Telemetry {
    pub fn new(capacity: usize) -> Self {
        Self { channels: Vec::new(), first: None, capacity }
    }

    /// Returns whether the line held any data.
    pub fn push_line(&mut self, time: f64, line: &str) -> bool {
        let values = parse(line);
        if !values.is_empty() {
            self.first.get_or_insert(time);
        }
        for (name, v) in &values {
            let ix = match self.channels.iter().position(|c| c.name == *name) {
                Some(ix) => ix,
                None if self.channels.len() < MAX_CHANNELS => {
                    self.channels.push(Channel {
                        name: name.clone(),
                        points: VecDeque::new(),
                        visible: true,
                    });
                    self.channels.len() - 1
                }
                None => continue,
            };
            let points = &mut self.channels[ix].points;
            if points.len() == self.capacity {
                points.pop_front();
            }
            points.push_back((time, *v));
        }
        !values.is_empty()
    }

    pub fn clear(&mut self) {
        self.channels.clear();
        self.first = None;
    }

    pub fn latest_time(&self) -> f64 {
        self.channels.iter().filter_map(|c| c.points.back()).map(|p| p.0).fold(0.0, f64::max)
    }

    /// Value range of visible data since `from`, padded so lines clear the edges.
    pub fn range(&self, from: f64) -> Option<(f64, f64)> {
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for c in self.channels.iter().filter(|c| c.visible) {
            for (_, v) in c.points.iter().rev().take_while(|p| p.0 >= from) {
                lo = lo.min(*v);
                hi = hi.max(*v);
            }
        }
        if lo > hi {
            return None;
        }
        let pad = if hi - lo < 1e-9 { hi.abs().max(1.0) * 0.1 } else { (hi - lo) * 0.08 };
        Some((lo - pad, hi + pad))
    }

    pub fn to_csv(&self) -> String {
        let mut out = String::from("time_s,channel,value\n");
        for c in &self.channels {
            for (t, v) in &c.points {
                out.push_str(&format!("{t:.4},{},{v}\n", c.name));
            }
        }
        out
    }
}

/// Round axis values covering `lo..hi`.
pub fn ticks(lo: f64, hi: f64, count: usize) -> Vec<f64> {
    let raw = (hi - lo) / count.max(1) as f64;
    if raw <= 0.0 || !raw.is_finite() {
        return Vec::new();
    }
    let mag = 10f64.powf(raw.log10().floor());
    let step = mag * match raw / mag { l if l <= 1.0 => 1.0, l if l <= 2.0 => 2.0, l if l <= 5.0 => 5.0, _ => 10.0 };
    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    (first..=last).map(|i| i as f64 * step).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Vec<(String, f64)> {
        parse(s)
    }

    #[test]
    fn accepts_common_formats() {
        let want = vec![("rpm".to_string(), 120.0), ("target".to_string(), -1.5)];
        assert_eq!(p("rpm:120,target:-1.5"), want);
        assert_eq!(p(">rpm:120, target: -1.5\r"), want);
        assert_eq!(p("rpm=120 target=-1.5"), want);
        assert_eq!(p("1,2.5")[1], ("ch2".to_string(), 2.5));
        assert_eq!(p("batt: 3.7V"), vec![("batt".to_string(), 3.7)]);
    }

    #[test]
    fn rejects_log_text() {
        for s in ["Connected to WiFi", "IP: 192.168.1.4", "rst:0x1 (POWERON_RESET),boot:0x13",
                  "ets Jul 29 2019 12:21:46", "load:0x3fff0030,len:1184", "x: nan", "", "Error: timeout"] {
            assert!(p(s).is_empty(), "{s:?} -> {:?}", p(s));
        }
    }

    #[test]
    fn buffer_is_bounded_and_ranged() {
        let mut t = Telemetry::new(3);
        for i in 0..10 {
            assert!(t.push_line(i as f64, &format!("a:{i}")));
        }
        assert_eq!(t.channels[0].points.len(), 3);
        let (lo, hi) = t.range(8.0).unwrap();
        assert!(lo < 8.0 && lo > 7.0 && hi > 9.0 && hi < 10.0);
        t.channels[0].visible = false;
        assert!(t.range(0.0).is_none());
    }

    #[test]
    fn ticks_are_round() {
        assert_eq!(ticks(-3.0, 103.0, 5), [0.0, 50.0, 100.0]);
        assert!(ticks(1.0, 1.0, 5).is_empty());
    }
}
