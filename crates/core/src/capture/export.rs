//! Files for spreadsheets and other waveform viewers.

use super::{Channels, Ns};
use std::fmt::Write;

/// Seconds with all nine decimals; a float would lose some in long captures.
fn seconds(t: Ns) -> String {
    let n = t.unsigned_abs();
    format!("{}{}.{:09}", if t < 0 { "-" } else { "" }, n / 1_000_000_000, n % 1_000_000_000)
}

/// Analog channels, one sample per row, because each has its own sample times.
pub fn csv(channels: &Channels) -> String {
    let mut out = String::from("time_s,channel,volts\n");
    for c in &channels.analog {
        let name = match c.name.contains([',', '"', '\n', '\r']) {
            true => format!("\"{}\"", c.name.replace('"', "\"\"")),
            false => c.name.clone(),
        };
        for s in c.within(Ns::MIN, Ns::MAX) {
            let _ = writeln!(out, "{},{name},{}", seconds(s.at), s.volts);
        }
    }
    out
}

/// Digital channels as a Value Change Dump. VCD has no negative times, so
/// the file starts at 0 and a comment tells the moment that stands for.
pub fn vcd(channels: &Channels) -> String {
    let lines = &channels.digital;
    let extents = || lines.iter().filter_map(|c| c.extent());
    let start = extents().map(|e| e.0).min().unwrap_or(0);
    let end = extents().map(|e| e.1).max().unwrap_or(0);

    // (time, channel, value); `x` where a channel is not recorded.
    let mut changes: Vec<(Ns, usize, char)> = Vec::new();
    let mut opening = vec!['x'; lines.len()];
    for (i, c) in lines.iter().enumerate() {
        let Some((from, to)) = c.extent() else { continue };
        let sign = |level| if level { '1' } else { '0' };
        let first = c.level(from).map_or('x', sign);
        if from == start {
            opening[i] = first;
        } else {
            changes.push((from, i, first));
        }
        changes.extend(c.edges(Ns::MIN, Ns::MAX).map(|e| (e.at, i, sign(e.rising))));
        if to < end {
            changes.push((to + 1, i, 'x'));
        }
    }
    changes.sort_by_key(|c| c.0);

    // PulseView expands a file to evenly spaced samples, so a coarse unit
    // saves it much memory. Take the coarsest that keeps every time exact.
    let units = ["1 ns", "10 ns", "100 ns", "1 us", "10 us", "100 us", "1 ms"];
    let exact = |unit: Ns| changes.iter().map(|c| c.0).chain([end]).all(|t| (t - start) % unit == 0);
    let mut power = 0;
    while power + 1 < units.len() && exact(10i64.pow(power as u32 + 1)) {
        power += 1;
    }
    let unit = 10i64.pow(power as u32);

    let mut out = format!("$version Solder $end\n$comment Time 0 is {} s $end\n", seconds(start));
    let _ = writeln!(out, "$timescale {} $end\n$scope module solder $end", units[power]);
    let mut names: Vec<String> = Vec::new();
    for (i, c) in lines.iter().enumerate() {
        // Viewers read brackets as a bus and stop at spaces.
        let mut name: String = c.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        if name.is_empty() {
            name = "signal".into();
        }
        if names.contains(&name) {
            name = (2..).map(|n| format!("{name}_{n}")).find(|n| !names.contains(n)).expect("endless");
        }
        let _ = writeln!(out, "$var wire 1 {} {name} $end", code(i));
        names.push(name);
    }
    out += "$upscope $end\n$enddefinitions $end\n#0\n$dumpvars\n";
    for (i, v) in opening.iter().enumerate() {
        let _ = writeln!(out, "{v}{}", code(i));
    }
    out += "$end\n";
    let mut now = 0;
    for (at, i, v) in changes {
        let t = (at - start) / unit;
        if t != now {
            let _ = writeln!(out, "#{t}");
            now = t;
        }
        let _ = writeln!(out, "{v}{}", code(i));
    }
    let last = (end - start) / unit;
    if last > now {
        let _ = writeln!(out, "#{last}");
    }
    out
}

/// The short code VCD uses for a signal, from the printable characters.
fn code(mut i: usize) -> String {
    let mut out = String::new();
    loop {
        out.push((b'!' + (i % 94) as u8) as char);
        i /= 94;
        if i == 0 {
            return out;
        }
        i -= 1;
    }
}
