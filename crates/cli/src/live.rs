//! `solder-cli pins`: the state of every pin, updated in place, and the helper
//! that lets a board report its own pins.

use crate::batch;
use crate::traces::hz_text;
use anyhow::{Context as _, Result, bail};
use solder_core::board::Board;
use solder_core::circuit::Circuit;
use solder_core::live::{self, HELPER, HELPER_TEXT, Pin, Pins, Splitter};
use solder_core::pins::{self, Report};
use solder_core::probe::{self, Event, Probe, Request, Samples};
use solder_core::project::{Kind, Project};
use solder_core::sim::{self, Simulation};
use solder_core::source;
use std::io::{BufRead, ErrorKind, IsTerminal as _, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(clap::Args)]
pub struct Options {
    #[arg(default_value = ".")]
    folder: PathBuf,
    /// Port of a board whose sketch has the helper, instead of the simulation
    #[arg(long, conflicts_with = "probe")]
    port: Option<String>,
    /// Port of a second ESP32 set up with `solder-cli instrument`. Shows what its own pins see
    #[arg(long)]
    probe: Option<String>,
    /// Speed of the sketch's Serial, as in Serial.begin
    #[arg(long, default_value_t = 115200)]
    baud: u32,
    /// Stop after this many seconds. Fails if no pin was seen
    #[arg(long)]
    seconds: Option<f64>,
    /// Add the helper to the sketch, after showing the change
    #[arg(long, conflicts_with_all = ["port", "probe", "seconds", "remove_helper"])]
    add_helper: bool,
    /// Take the helper out of the sketch, after showing the change
    #[arg(long, conflicts_with_all = ["port", "probe", "seconds"])]
    remove_helper: bool,
    /// Change the sketch without asking
    #[arg(long)]
    yes: bool,
}

/// What a source of pins tells.
#[derive(Debug, PartialEq)]
pub enum Update {
    Pins(Pins),
    /// A line the sketch printed.
    Line(String),
    /// It ended by itself, with the reason.
    Ended(String),
}

const NO_HELPER: &str = "No pin reports yet. The sketch on the board needs the helper: run solder-cli pins --add-helper, then upload. Also check --baud.";

pub fn run(o: &Options) -> Result<bool> {
    if o.add_helper || o.remove_helper {
        let project = batch::open(&o.folder)?;
        return change_helper(&project, o.add_helper, o.yes, &mut std::io::stdin().lock(), &mut std::io::stdout());
    }
    let (tx, rx) = mpsc::channel();
    // What a second ESP32 sees has nothing to do with the project's pin names.
    if let Some(port) = &o.probe {
        let (events, seen) = mpsc::channel();
        let probe = Probe::open(port, move |e| drop(events.send(e)));
        std::thread::spawn(move || watch_probe(&probe, &seen, &tx));
        return show(&rx, &Names::default(), "Pins of the second ESP32, by its own numbers", None, o.seconds);
    }
    let project = batch::open(&o.folder)?;
    let names = Names { board: Some(project.board), report: pins::analyze(&project.sources(), project.board) };
    if let Some(port) = &o.port {
        let stream = open_port(port, o.baud)?;
        std::thread::spawn(move || watch_board(stream, &tx));
        return show(&rx, &names, &format!("Pins of the board at {port}"), Some(NO_HELPER), o.seconds);
    }
    let circuit = Circuit::load(&project.root, project.board)?;
    let scene = crate::world::of(&project, &circuit)?;
    let Some(program) = batch::prepare(&project)? else { return Ok(false) };
    let simulation = Simulation::start(program, (circuit, crate::batch::schematic_beside(&project)), project.board, move |e| {
        drop(match e {
            sim::Event::Frame(f) => tx.send(Update::Pins(live::from_simulation(&f, project.board))),
            sim::Event::Line(l) => tx.send(Update::Line(l)),
            sim::Event::Ended(why) => tx.send(Update::Ended(why)),
            _ => Ok(()),
        });
    });
    crate::world::enter(&simulation, &scene);
    show(&rx, &names, "Simulated pins. PWM shows as its average voltage", None, o.seconds)
}

// ---- Sources

fn open_port(name: &str, baud: u32) -> Result<Box<dyn serialport::SerialPort>> {
    let mut port = serialport::new(name, baud).timeout(Duration::from_millis(20)).open()
        .with_context(|| format!("cannot open {name}. Check the cable, and that no other program uses the port"))?;
    // On auto-reset circuits, DTR and RTS at the same level leave the board running.
    let _ = port.write_data_terminal_ready(false);
    let _ = port.write_request_to_send(false);
    Ok(port)
}

/// Reads what the board prints until it goes away or nobody listens.
pub fn watch_board(mut stream: impl Read, tx: &Sender<Update>) {
    let (mut splitter, mut found, mut line, mut buf) = (Splitter::default(), Vec::new(), Vec::new(), [0u8; 4096]);
    loop {
        let n = match stream.read(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted) => 0,
            Err(_) => {
                // Its last words may lack a line break.
                if !line.is_empty() {
                    let _ = tx.send(Update::Line(solder_core::diagnostics::strip_ansi(String::from_utf8_lossy(&line).trim_end())));
                }
                return drop(tx.send(Update::Ended("The board was disconnected.".into())));
            }
        };
        if n == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        line.extend(splitter.feed(&buf[..n], &mut found));
        for p in found.drain(..) {
            if tx.send(Update::Pins(p)).is_err() {
                return;
            }
        }
        while let Some(end) = line.iter().position(|b| *b == b'\n') {
            let text: Vec<u8> = line.drain(..=end).collect();
            let text = String::from_utf8_lossy(&text);
            if tx.send(Update::Line(solder_core::diagnostics::strip_ansi(text.trim_end()))).is_err() {
                return;
            }
        }
        // Not text, or the wrong speed.
        if line.len() > 4096 {
            line.clear();
        }
    }
}

/// Takes one short capture after the other.
pub fn watch_probe(probe: &Probe, events: &Receiver<Event>, tx: &Sender<Update>) {
    let mut all = Vec::new();
    let look = |pins: &[u8]| Request {
        mode: probe::Mode::Digital,
        pins: pins.to_vec(),
        trigger: None,
        before: Duration::ZERO,
        after: Duration::from_millis(50),
        timeout: None,
    };
    while let Ok(e) = events.recv() {
        let update = match e {
            Event::Connected(i) => {
                all = i.digital;
                probe.arm(look(&all));
                continue;
            }
            Event::Captured(_, c) => {
                debug_assert!(matches!(c.samples, Samples::Digital(_)));
                probe.arm(look(&all));
                Update::Pins(live::from_probe(&c))
            }
            Event::Outdated { .. } => Update::Ended("The probe has another version of the firmware. Install it again with: solder-cli instrument".into()),
            Event::Failed { message, .. } | Event::Lost(message) => Update::Ended(message),
            _ => continue,
        };
        let ended = matches!(update, Update::Ended(_));
        if tx.send(update).is_err() || ended {
            return;
        }
    }
}

// ---- Screen

/// How the project calls its pins.
#[derive(Default)]
pub struct Names {
    pub board: Option<&'static Board>,
    pub report: Report,
}

impl Names {
    fn pin(&self, gpio: u8) -> String {
        self.board.map_or_else(|| format!("GPIO{gpio}"), |b| b.pin(gpio))
    }

    /// A chip has pins that no header has. They only fill the screen.
    fn shows(&self, gpio: u8) -> bool {
        let on = |b: &Board| b.has_pad(gpio) && !b.flash(gpio);
        self.board.is_none_or(on) || self.report.uses.iter().any(|u| u.gpio == gpio)
    }
}

/// `high`, `low`, or `between` where an input may read either.
pub fn level(p: &Pin) -> &'static str {
    match p.volts {
        Some(_) if p.between => "between",
        _ if p.high => "high",
        _ => "low",
    }
}

/// What is known about a pin, such as `high, 3.30 V, output`.
pub fn state(p: &Pin) -> String {
    let mut out = match p.pwm {
        Some((duty, hz)) => format!("PWM {:.0}% {}", duty * 100., hz_text(hz)),
        None => level(p).into(),
    };
    if let Some(v) = p.volts {
        out += &format!(", {v:.2} V");
    }
    match p.driven {
        // PWM says so already.
        Some(true) if p.pwm.is_none() => out += ", output",
        Some(false) => out += ", input",
        _ => {}
    }
    if p.moved && p.pwm.is_none() {
        out += ", changing";
    }
    out
}

/// The table in as many columns as fit. Pins the code uses come first, and
/// what does not fit is counted.
pub fn table(pins: &Pins, names: &Names, width: usize, height: usize) -> Vec<String> {
    /// The least that shows a pin with its usual state, twice on 80 columns.
    const CELL: usize = 39;
    let mut shown: Vec<(u8, &Pin)> = pins.iter().filter(|p| names.shows(*p.0)).map(|(g, p)| (*g, p)).collect();
    shown.sort_by_key(|(g, _)| (names.report.label(*g).is_none(), *g));
    // No more columns than the height asks for: a wider one shows more of each pin.
    let most = (width / CELL).max(1);
    let columns = (1..=most).find(|c| shown.len().div_ceil(*c) <= height).unwrap_or(most);
    let wide = (width / columns).max(2);
    let rows = shown.len().div_ceil(columns);
    let (rows, more) = if rows > height { (height.saturating_sub(1).max(1), true) } else { (rows, false) };
    let cell = |(g, p): &(u8, &Pin)| {
        let name: String = names.report.label(*g).unwrap_or_default().chars().take(9).collect();
        let mark = if p.pwm.is_some() { '◐' } else if p.high { '●' } else { '○' };
        whole(&format!("{mark} {:<6} {name:<9} ", names.pin(*g)), &state(p), wide - 1)
    };
    let mut out: Vec<String> = (0..rows).map(|r| {
        let line: String = (0..columns).filter_map(|c| shown.get(c * rows + r)).map(|p| format!("{:<wide$}", cell(p))).collect();
        line.trim_end().to_string()
    }).collect();
    if more {
        out.push(format!("and {} more. Make the window larger to see them.", shown.len().saturating_sub(rows * columns)));
    }
    out
}

/// A pin and as many of its comma-separated facts as fit. Half a number would be
/// a wrong one, so `…` stands for what is left out.
fn whole(pin: &str, facts: &str, room: usize) -> String {
    let text = format!("{pin}{facts}");
    if text.chars().count() <= room {
        return text;
    }
    // Where the text may end: between two words of the pin, or two facts.
    let words = pin.match_indices(' ').map(|(at, _)| at);
    let ends = words.chain(facts.match_indices(", ").map(|(at, _)| pin.len() + at));
    let fits = ends.take_while(|at| text[..*at].chars().count() + 2 <= room).last();
    fits.map(|at| format!("{} …", text[..at].trim_end())).unwrap_or_default()
}

/// What changed since the last report, one line each, for output that is not a terminal.
pub fn changes(old: &Pins, new: &Pins, names: &Names) -> Vec<String> {
    let about = |p: &Pin| (level(p), p.pwm.map(|(d, hz)| ((d * 100.).round() as i32, hz as i64)), p.driven);
    new.iter().filter(|(g, _)| names.shows(**g)).filter(|(g, p)| {
        old.get(g).is_none_or(|o| about(o) != about(p) || p.moved && p.pwm.is_none())
    }).map(|(g, p)| {
        let name = names.report.label(*g).map(|n| format!(" {n}")).unwrap_or_default();
        format!("{}{name}: {}", names.pin(*g), state(p))
    }).collect()
}

/// Shows updates until the source ends, the time is up or the user presses Ctrl+C.
fn show(rx: &Receiver<Update>, names: &Names, title: &str, silent: Option<&str>, seconds: Option<f64>) -> Result<bool> {
    let screen = std::io::stdout().is_terminal();
    let mut out = std::io::stdout();
    let start = Instant::now();
    let end = seconds.map(|s| start + Duration::from_secs_f64(s.clamp(0., 1e6)));
    let (mut now, mut said, mut drawn, mut told) = (Pins::new(), String::new(), 0, false);
    let (mut size, mut asked) = (batch::terminal(), start);
    eprintln!("{title}.{}", if end.is_none() { " Ctrl+C ends." } else { "" });
    while end.is_none_or(|e| Instant::now() < e) {
        let mut changed = false;
        // Everything that waits, so a slow terminal does not fall behind.
        let mut next = rx.recv_timeout(Duration::from_millis(100));
        loop {
            match next {
                Ok(Update::Pins(p)) => {
                    if !screen {
                        for line in changes(&now, &p, names) {
                            writeln!(out, "{:8.2} s  {line}", start.elapsed().as_secs_f64())?;
                        }
                    }
                    now = p;
                    changed = true;
                }
                Ok(Update::Line(l)) => (said, changed) = (l, true),
                Ok(Update::Ended(why)) => bail!(why),
                Err(RecvTimeoutError::Disconnected) => bail!("The connection ended."),
                Err(RecvTimeoutError::Timeout) => break,
            }
            next = rx.try_recv().map_err(|_| RecvTimeoutError::Timeout);
        }
        if let Some(why) = silent.filter(|_| now.is_empty() && !told && start.elapsed() > Duration::from_secs(3)) {
            eprintln!("{why}");
            told = true;
        }
        if screen && changed && !now.is_empty() {
            if asked.elapsed() > Duration::from_secs(1) {
                (size, asked) = (batch::terminal(), Instant::now());
            }
            let mut lines = table(&now, names, size.0, size.1.saturating_sub(3));
            if !said.is_empty() {
                let line = format!("Last printed: {said}");
                let room = size.0.saturating_sub(1);
                let cut = line.chars().count() > room;
                lines.push(if cut { line.chars().take(room.saturating_sub(1)).chain(['…']).collect() } else { line });
            }
            write!(out, "{}", redraw(&lines, drawn))?;
            out.flush()?;
            drawn = lines.len();
            // Calm enough to read.
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if now.is_empty() {
        eprintln!("No pin was seen. {}", silent.unwrap_or("Try again with more --seconds."));
    }
    Ok(!now.is_empty())
}

/// Text that puts `lines` in place of the last `drawn` ones.
pub fn redraw(lines: &[String], drawn: usize) -> String {
    let up = if drawn > 0 { format!("\x1b[{drawn}A") } else { String::new() };
    format!("{up}\r{}\x1b[J", lines.iter().map(|l| format!("{l}\x1b[K\n")).collect::<String>())
}

// ---- Helper

/// The lines that go and come, for changes of one line at a time.
fn difference(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        let (x, y) = (a.get(i), b.get(j));
        if x == y {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        // Either one line is new, or one is gone, or this one is written differently.
        let (added, gone) = (y.is_some() && b.get(j + 1) == x, x.is_some() && a.get(i + 1) == y);
        if let Some(x) = x.filter(|_| !added) {
            i += 1;
            out.push(format!("- {i:>4}  {x}"));
        }
        if let Some(y) = y.filter(|_| added || !gone) {
            j += 1;
            out.push(format!("+ {j:>4}  {y}"));
        }
    }
    out
}

/// The first line of every version of the helper.
fn is_ours(text: &str) -> bool {
    text.lines().next() == HELPER_TEXT.lines().next()
}

pub fn change_helper(project: &Project, add: bool, yes: bool, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<bool> {
    if !matches!(project.kind, Kind::PlatformIo | Kind::Arduino) {
        bail!("The helper is for Arduino C++ sketches. For other projects, use solder-cli pins with the simulation or with --probe.");
    }
    let main = project.main_file();
    let mut sources = project.sources();
    sources.retain(|(p, _)| p.file_name().is_some_and(|n| n != HELPER) && p.extension().is_some_and(|e| e != "rs"));
    sources.sort_by_key(|(p, _)| Some(p) != main.as_ref());
    let mut writes: Vec<(PathBuf, String, String)> = Vec::new();
    let mut removes: Vec<PathBuf> = Vec::new();
    if add {
        let mut why = "This project has no sketch to add the helper to.";
        let mut place = None;
        for (path, text) in &sources {
            match live::add_helper(text) {
                Ok(new) => {
                    place = Some((path, text, new));
                    break;
                }
                // The main file comes first, and its reason is the one that helps.
                Err(e) if place.is_none() && Some(path) == main.as_ref() => why = e,
                Err(_) => {}
            }
        }
        let Some((path, text, new)) = place else { bail!(why) };
        let header = path.with_file_name(HELPER);
        match std::fs::read_to_string(&header) {
            Ok(t) if t == HELPER_TEXT => {}
            Ok(t) if !is_ours(&t) => bail!("{} is not Solder's file, so it was left alone. Rename it first.", header.display()),
            Err(e) if e.kind() != ErrorKind::NotFound => bail!("cannot read {}: {e}", header.display()),
            old => writes.push((header, old.unwrap_or_default(), HELPER_TEXT.into())),
        }
        writes.extend(new.map(|n| (path.clone(), text.clone(), n)));
    } else {
        for (path, text) in &sources {
            let new = live::remove_helper(text);
            // Without its file, a sketch that still includes the helper would not compile.
            if source::mask(&new).contains("SolderPins.") || live::includes_helper(&new) {
                bail!("{} uses the helper in its own way. Remove the lines with SolderPins there by hand, then run this again.", path.display());
            }
            if new != *text {
                writes.push((path.clone(), text.clone(), new));
            }
        }
        let headers = project.sources().into_iter().filter(|(p, t)| p.file_name().is_some_and(|n| n == HELPER) && is_ours(t));
        removes.extend(headers.map(|(p, _)| p));
    }
    if writes.is_empty() && removes.is_empty() {
        writeln!(out, "Nothing to change: the helper is {}.", if add { "there already" } else { "not in this project" })?;
        return Ok(true);
    }
    let name = |p: &PathBuf| p.strip_prefix(&project.root).unwrap_or(p).display().to_string();
    for (path, old, new) in &writes {
        if path.file_name().is_some_and(|n| n == HELPER) {
            writeln!(out, "{}: {} file from Solder, {} lines. It only reads pins and reports them over Serial.",
                name(path), if old.is_empty() { "new" } else { "newer version of the" }, new.lines().count())?;
            continue;
        }
        writeln!(out, "{}:", name(path))?;
        for l in difference(old, new) {
            writeln!(out, "{l}")?;
        }
    }
    for path in &removes {
        writeln!(out, "{}: deleted", name(path))?;
    }
    if !batch::agreed(yes, input, out)? {
        return Ok(false);
    }
    for (path, old, new) in &writes {
        // The question may have waited for a long time.
        if !old.is_empty() && std::fs::read_to_string(path).ok().as_ref() != Some(old) {
            bail!("{} was changed by another program in the meantime. Run this again.", name(path));
        }
        std::fs::write(path, new).with_context(|| format!("cannot write {}", name(path)))?;
    }
    for path in &removes {
        std::fs::remove_file(path).with_context(|| format!("cannot delete {}", name(path)))?;
    }
    writeln!(out, "Done. Upload the sketch to use it: solder-cli upload{}", if add { ", then solder-cli pins --port and its port" } else { "" })?;
    Ok(true)
}
