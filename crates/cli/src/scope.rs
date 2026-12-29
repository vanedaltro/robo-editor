//! `solder-cli scope`: one capture from the simulation or from a second ESP32, as text or a file.

use crate::batch;
use crate::traces::{Picture, REDRAWN, SOLVED, parse_point, parse_rate, parse_time, point_name, shifted, time_text};
use anyhow::{Context as _, Result, bail};
use clap::ValueEnum;
use solder_core::capture::{self, Channels, Digital, I2c, Mark, Mode, Note, Ns, Slope, Source, Spi, Status, Trigger, Uart, When};
use solder_core::circuit::Circuit;
use solder_core::edit::{format_value, parse_value};
use solder_core::pins;
use solder_core::probe::{self, Divider, Event, Probe, Range, Request, Samples};
use solder_core::project::Project;
use solder_core::scope::{Point, from_probe};
use solder_core::sim::{self, Simulation};
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(clap::Args, Clone)]
pub struct Options {
    /// Project to simulate. Not needed with --port
    #[arg(default_value = ".")]
    pub folder: PathBuf,
    /// Port of a second ESP32 set up with `solder-cli instrument`, instead of the simulation
    #[arg(long)]
    pub port: Option<String>,
    /// What to look at, such as 4,18. In the simulation also legs, such as "LED A" [default there: the pins in the code]
    #[arg(long, value_delimiter = ',')]
    pub pins: Vec<String>,
    /// Show voltages instead of high and low
    #[arg(long)]
    pub analog: bool,
    /// How much time to show, such as 500us [default: 10ms, or 1s in the simulation]
    #[arg(long, value_parser = parse_time)]
    pub time: Option<Ns>,
    /// Voltage samples a second for each pin, such as 100k. Only with --port and --analog
    #[arg(long, value_parser = parse_rate)]
    pub rate: Option<u32>,
    /// Wait for a change: PIN, PIN:falling, PIN:either or, for voltages, PIN:rising:1.5
    #[arg(long)]
    pub trigger: Option<String>,
    /// Percent of the time to show before the trigger
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u8).range(0..=99))]
    pub before: u8,
    /// How long to wait for the trigger. Without one, the exit code is 3
    #[arg(long, default_value = "10s", value_parser = parse_time)]
    pub wait: Ns,
    /// Resistors in front of the probe pins, such as 30k/10k: from the signal to the pin, then from the pin to GND
    #[arg(long, value_parser = parse_divider)]
    pub divider: Option<Divider>,
    /// Read messages. Order of --pins: any for uart; SDA,SCL for i2c; clock,data[,select] for spi
    #[arg(long, value_enum)]
    pub decode: Option<Protocol>,
    /// Speed for --decode uart [default: worked out from the pulses]
    #[arg(long)]
    pub baud: Option<u32>,
    /// 0 to 3, as in SPI_MODE0
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u8).range(0..=3))]
    pub spi_mode: u8,
    /// Write voltages to this file, or - for the output. Needs voltages, so usually --analog
    #[arg(long)]
    pub csv: Option<PathBuf>,
    /// Write high and low to this file, or - for the output, for viewers such as PulseView
    #[arg(long)]
    pub vcd: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Protocol {
    Uart,
    I2c,
    Spi,
}

/// Ends the program with its own exit code, so scripts can tell it from a mistake.
#[derive(Debug)]
pub struct NoTrigger(pub String);

impl fmt::Display for NoTrigger {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NoTrigger {}

pub fn parse_divider(text: &str) -> Result<Divider, String> {
    let ohms = |t: &str| parse_value(t).filter(|v| *v > 0.);
    let both = text.split_once('/').and_then(|(a, b)| Some(Divider { top: ohms(a)?, bottom: ohms(b)? }));
    both.ok_or_else(|| "write both resistors, such as 30k/10k".into())
}

/// `4`, `4:falling` or `LED A:rising:1.5`
pub fn parse_trigger(text: &str) -> Result<(String, Slope, Option<f64>)> {
    let mut words = text.split(':').map(str::trim);
    let name = words.next().unwrap_or_default().to_string();
    let slope = match words.next().map(str::to_lowercase).as_deref() {
        None | Some("rising") => Slope::Rising,
        Some("falling") => Slope::Falling,
        Some("either") => Slope::Either,
        Some(other) => bail!("A trigger is rising, falling or either, not \"{other}\"."),
    };
    let level = words.next().map(|v| v.trim_end_matches(['v', 'V']).trim().parse::<f64>().ok().filter(|v| v.is_finite()));
    if name.is_empty() || level == Some(None) || words.next().is_some() {
        bail!("Write the trigger as 4, 4:falling or, for voltages, 4:rising:1.5.");
    }
    Ok((name, slope, level.flatten()))
}

impl Options {
    fn span(&self) -> Ns {
        self.time.unwrap_or(if self.port.is_some() { 10_000_000 } else { 1_000_000_000 })
    }

    /// Mistakes that can be told before anything is built or connected.
    pub fn check(&self) -> Result<()> {
        let count = self.pins.len();
        match self.decode {
            Some(_) if self.analog => bail!("--decode reads high and low. Leave out --analog."),
            Some(Protocol::I2c) if count != 2 => bail!("Name two pins for I2C, SDA first: --pins 21,22"),
            Some(Protocol::Spi) if !(2..=3).contains(&count) => bail!("Name the pins for SPI in this order: --pins clock,data or clock,data,select"),
            _ => {}
        }
        if self.port.is_none() && self.divider.is_some() {
            bail!("--divider is for real wiring. Add --port, or leave it out: the simulation needs no divider.");
        }
        if self.rate.is_some() && !(self.port.is_some() && self.analog) {
            bail!("--rate is for voltages from a second ESP32, with --port and --analog. High and low are always watched as fast as possible.");
        }
        if self.divider.is_some() && !self.analog {
            bail!("--divider changes voltages, so it needs --analog.");
        }
        if self.port.is_some() && (self.csv.is_some() && !self.analog || self.vcd.is_some() && self.analog) {
            bail!("--csv holds voltages and needs --analog. --vcd holds high and low and does not work with it.");
        }
        if let Some(t) = &self.trigger {
            parse_trigger(t)?;
        }
        Ok(())
    }
}

pub fn run(o: &Options) -> Result<bool> {
    run_to(o, &mut std::io::stdout(), &mut std::io::stderr())
}

pub fn run_to(o: &Options, out: &mut dyn Write, aside: &mut dyn Write) -> Result<bool> {
    o.check()?;
    let picture = match &o.port {
        None => simulated(o)?,
        Some(port) => {
            let (tx, rx) = mpsc::channel();
            let probe = Probe::open(port, move |e| drop(tx.send(e)));
            measured(&probe, &rx, o)?
        }
    };
    let decoded = o.decode.map(|p| decode(p, o, &picture.channels)).transpose()?;
    let (mut to_file, mut to_out) = (false, false);
    for (path, text, empty) in [
        (&o.csv, capture::csv as fn(&Channels) -> String, picture.channels.analog.is_empty()),
        (&o.vcd, capture::vcd, picture.channels.digital.is_empty()),
    ] {
        let Some(path) = path else { continue };
        if empty {
            bail!("There is nothing for {}. --csv holds voltages and --vcd holds high and low.", path.display());
        }
        to_file = true;
        let text = text(&picture.channels);
        if path.as_os_str() == "-" {
            to_out = true;
            write!(out, "{text}")?;
        } else {
            std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))?;
            writeln!(aside, "Wrote {}", path.display())?;
        }
    }
    if !to_file {
        write!(out, "{}", picture.text(batch::terminal().0))?;
    }
    // Beside the data, never in it.
    for l in decoded.iter().flatten() {
        let to: &mut dyn Write = if to_out { &mut *aside } else { &mut *out };
        writeln!(to, "{l}")?;
    }
    for n in &picture.notes {
        writeln!(aside, "Note: {n}")?;
    }
    Ok(true)
}

// ---- Simulation

fn simulated(o: &Options) -> Result<Picture> {
    let project = batch::open(&o.folder)?;
    let circuit = Circuit::load(&project.root, project.board)?;
    let scene = crate::world::of(&project, &circuit)?;
    let points = points(o, &project, &circuit)?;
    let trigger = o.trigger.as_ref().map(|t| simulated_trigger(t, o, &points, &project, &circuit)).transpose()?;
    let Some(program) = batch::prepare(&project)? else { bail!("The simulation could not be built. The messages above say why.") };
    let (tx, rx) = mpsc::channel();
    let simulation = Simulation::start(program, (circuit.clone(), crate::batch::schematic_beside(&project)), project.board, move |e| drop(tx.send(e)));
    crate::world::enter(&simulation, &scene);
    simulation.set_probes(points.clone());
    let alive = || match rx.try_iter().find_map(|e| if let sim::Event::Ended(why) = e { Some(why) } else { None }) {
        Some(why) => bail!(why),
        None => Ok(()),
    };
    let mut p = record(|| simulation.recording(), trigger, o.span(), Duration::from_nanos(o.wait as u64), alive)?;
    let names = |level: bool| points.iter().filter(move |p| matches!(p, Point::Level(_)) == level).map(|p| point_name(*p, Some(&circuit), project.board));
    p.channels.digital.iter_mut().zip(names(true)).for_each(|(c, n)| c.name = n);
    p.channels.analog.iter_mut().zip(names(false)).for_each(|(c, n)| c.name = n);
    p.notes.push(if p.channels.analog.is_empty() { REDRAWN } else { SOLVED }.into());
    Ok(p)
}

/// The pins the code uses, in a sensible number.
pub fn usual_points(report: &pins::Report, most: usize) -> Vec<Point> {
    let used: std::collections::BTreeSet<u8> = report.uses.iter().map(|u| u.gpio).collect();
    used.into_iter().take(most).map(Point::Level).collect()
}

fn points(o: &Options, project: &Project, circuit: &Circuit) -> Result<Vec<Point>> {
    let mut names = o.pins.clone();
    if names.is_empty() {
        let usual = usual_points(&pins::analyze(&project.sources(), project.board), 8);
        names = usual.iter().map(|p| point_name(*p, None, project.board)).collect();
    }
    if names.is_empty() {
        bail!("Name the pins to look at, such as --pins 4,18. The code uses none.");
    }
    let mut out: Vec<Point> = Vec::new();
    for n in &names {
        let p = parse_point(n, o.analog, circuit, project.board).map_err(anyhow::Error::msg)?;
        if out.contains(&p) {
            bail!("{} is named twice in --pins.", n.trim());
        }
        out.push(p);
    }
    if o.decode.is_some() && out.iter().any(|p| matches!(p, Point::Volts(_))) {
        bail!("--decode reads GPIO pins. Name them by number, such as --pins 21,22.");
    }
    Ok(out)
}

/// The channel a point is recorded in: each kind is counted on its own.
pub fn channel(points: &[Point], ix: usize) -> Source {
    let level = |p: &&Point| matches!(p, Point::Level(_));
    let levels = points[..ix].iter().filter(level).count();
    if level(&&points[ix]) { Source::Digital(levels) } else { Source::Analog(ix - levels) }
}

fn simulated_trigger(text: &str, o: &Options, points: &[Point], project: &Project, circuit: &Circuit) -> Result<Trigger> {
    let (name, slope, level) = parse_trigger(text)?;
    let point = parse_point(&name, o.analog, circuit, project.board).map_err(anyhow::Error::msg)?;
    let Some(ix) = points.iter().position(|p| *p == point) else {
        bail!("The trigger is on {name}, which is not shown. Add it to --pins.");
    };
    let source = channel(points, ix);
    if level.is_some() && matches!(source, Source::Digital(_)) {
        bail!("A trigger voltage needs --analog. Without it, {name} is only high or low.");
    }
    Ok(Trigger {
        source,
        when: When::Edge(slope),
        mode: Mode::Single,
        level: level.unwrap_or(1.65),
        pre: o.before as f64 / 100.,
        ..Trigger::default()
    })
}

/// A trigger that never comes, so the picture follows the newest data.
pub fn untriggered() -> Trigger {
    Trigger { source: Source::Digital(usize::MAX), mode: Mode::Auto, ..Trigger::default() }
}

/// Waits for one picture. `recording` is asked each time, because choosing
/// probes may replace it.
pub fn record(
    recording: impl Fn() -> Arc<Mutex<capture::Capture>>,
    trigger: Option<Trigger>,
    span: Ns,
    wait: Duration,
    alive: impl Fn() -> Result<()>,
) -> Result<Picture> {
    let wanted = trigger.clone().unwrap_or_else(untriggered);
    let patience = Duration::from_nanos(span as u64) + wait;
    // The wait is for the signal. On a busy computer the sketch takes a while to start.
    let (start, mut began) = (Instant::now(), None::<Instant>);
    let mut first: Option<Ns> = None;
    loop {
        alive()?;
        let shared = recording();
        let mut c = shared.lock().unwrap();
        if c.span() != span {
            c.set_span(span);
        }
        if *c.trigger() != wanted {
            c.set_trigger(wanted.clone());
        }
        let found = match (&trigger, c.sweep(), c.view()) {
            (Some(_), Some(s), _) => Some((shifted(&s.channels, s.trigger), s.from - s.trigger, s.to - s.trigger)),
            // Rolling shows what is there; wait until the sketch filled a whole picture.
            (None, _, Some(v)) => {
                let starts = v.channels.digital.iter().map(|c| c.extent()).chain(v.channels.analog.iter().map(|c| c.extent()));
                first = first.or(starts.flatten().map(|e| e.0).min());
                first.filter(|f| v.to - f >= span).map(|_| (shifted(&v.channels.slice(v.from, v.to), v.from), 0, span))
            }
            _ => None,
        };
        if let Some((channels, from, to)) = found {
            let mut notes = Vec::new();
            let extents = channels.digital.iter().map(|c| c.extent()).chain(channels.analog.iter().map(|c| c.extent()));
            let late = extents.flatten().map(|e| e.0 - from).filter(|gap| *gap > span / 20).max();
            if let Some(gap) = late {
                notes.push(format!("Up to {} at the start are empty, because nothing is known about that time: the sketch had not begun, or memory was full.", time_text(gap)));
            }
            return Ok(Picture { channels, from, to, triggered: trigger.is_some(), blind: Vec::new(), notes });
        }
        if began.is_none() {
            let all = c.channels();
            if all.digital.iter().any(|d| d.extent().is_some()) || all.analog.iter().any(|a| !a.is_empty()) {
                began = Some(Instant::now());
            } else if start.elapsed() > patience.max(Duration::from_secs(5)) {
                bail!("The simulation recorded nothing on these pins. Check that the code sets them up, or choose others with --pins.");
            }
        }
        if began.is_some_and(|t| t.elapsed() > patience) && c.status() != Status::Filling {
            return Err(NoTrigger(format!("No trigger within {}. Check the pin and the direction, or allow more time with --wait.", time_text(wait.as_nanos() as Ns))).into());
        }
        drop(c);
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- Second ESP32

/// The request for these options, once the instrument has said what it can do.
fn request(o: &Options, i: &probe::Instrument) -> Result<Request> {
    let list = |pins: &[u8]| pins.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
    let able = if o.analog { &i.analog } else { &i.digital };
    let number = |text: &str| {
        let t = text.trim().to_lowercase();
        t.strip_prefix("gpio").unwrap_or(&t).parse::<u8>().map_err(|_| anyhow::anyhow!(
            "\"{}\" is not a pin of the second ESP32. Choose from {}.", text.trim(), list(able)))
    };
    if o.pins.is_empty() {
        bail!("Name the probe pins you wired, such as --pins {}. This one has {}.", able.first().unwrap_or(&0), list(able));
    }
    let pins = o.pins.iter().map(|p| number(p)).collect::<Result<Vec<u8>>>()?;
    let span = o.span();
    let trigger = o.trigger.as_ref().map(|t| {
        let (name, slope, level) = parse_trigger(t)?;
        if level.is_some() && !o.analog {
            bail!("A trigger voltage needs --analog. Without it, pins are only high or low.");
        }
        let when = match slope {
            Slope::Rising => probe::When::Rising,
            Slope::Falling => probe::When::Falling,
            Slope::Either => probe::When::Either,
        };
        // The user thinks in volts of the signal, the instrument in volts at its pin.
        let at_pin = level.map_or(1.65, |v| o.divider.map_or(v, |d| d.at_pin(v)));
        Ok(probe::Trigger { pin: number(&name)?, when, level: at_pin, hysteresis: 0.1 })
    }).transpose()?;
    let mode = if o.analog {
        let n = pins.len();
        let seconds = span as f64 / 1e9;
        // As many samples as fit, with a little room for rounding.
        let fits = (i.buffer_bytes as f64 / 2. / n as f64 * 0.98).min(10_000.) / seconds;
        let rate_hz = o.rate.unwrap_or_else(|| (i.highest_rate(n) as f64).min(fits).max(1.) as u32);
        probe::Mode::Analog { rate_hz, range: Range::Full }
    } else {
        probe::Mode::Digital
    };
    let before = if trigger.is_some() { span / 100 * o.before as Ns } else { 0 };
    let request = Request {
        mode,
        pins,
        before: Duration::from_nanos(before as u64),
        after: Duration::from_nanos((span - before) as u64),
        timeout: trigger.is_some().then(|| Duration::from_nanos(o.wait as u64)),
        trigger,
    };
    request.check(i).map_err(anyhow::Error::msg)?;
    Ok(request)
}

pub fn measured(probe: &Probe, events: &Receiver<Event>, o: &Options) -> Result<Picture> {
    let mut pins = Vec::new();
    let captured = loop {
        match events.recv().context("The connection to the probe ended.")? {
            Event::Connected(i) => {
                let r = request(o, &i)?;
                pins.clone_from(&r.pins);
                eprintln!("Connected to the probe, {}.", i.name());
                probe.arm(r);
            }
            Event::Armed(_) if o.trigger.is_some() => eprintln!("Waiting for the trigger, up to {}.", time_text(o.wait)),
            Event::Captured(_, c) => break c,
            Event::NoTrigger { lost, .. } => {
                let missed = if lost > 0 { format!(" Samples were lost {lost} times, so it may have been missed. Use a lower --rate.") } else { String::new() };
                return Err(NoTrigger(format!(
                    "No trigger within {}. Check the wire, the GND between both boards and the direction, or allow more time with --wait.{missed}",
                    time_text(o.wait))).into());
            }
            Event::Outdated { .. } => bail!("The probe has another version of the firmware. Install it again with: solder-cli instrument"),
            Event::Failed { message, .. } | Event::Lost(message) => bail!(message),
            Event::Stopped(_) => bail!("The capture was stopped before it was complete. Try again."),
            _ => {}
        }
    };
    let q = &captured.quality;
    let mut notes = vec![match &captured.samples {
        Samples::Digital(_) => format!("Measured. The probe looked at its pins {} times a second.", rate_text(q.rate_hz)),
        Samples::Analog(_) => format!("Measured, {} samples a second for each pin. {}", rate_text(q.rate_hz), probe::NOT_ACCURATE),
    }];
    if let Some(d) = o.divider {
        notes.push(format!("Voltages are those of the signal, worked out for resistors of {} and {} ohms.", format_value(d.top), format_value(d.bottom)));
    }
    notes.extend(captured.notes());
    let mut channels = from_probe(&captured, o.divider.map_or(1., Divider::ratio));
    // The instrument answers in its own order; show the one asked for.
    let place = |name: &str| pins.iter().position(|p| format!("GPIO{p}") == name);
    channels.digital.sort_by_key(|c| place(&c.name));
    channels.analog.sort_by_key(|c| place(&c.name));
    let (from, to, blind) = match &captured.samples {
        Samples::Digital(d) => (d.start_ns, d.end_ns, d.blind.clone()),
        Samples::Analog(_) => {
            let ends: Vec<(Ns, Ns)> = channels.analog.iter().filter_map(|c| c.extent()).collect();
            let from = ends.iter().map(|e| e.0).min().context("The probe sent no samples. Try again.")?;
            (from, ends.iter().map(|e| e.1).max().unwrap_or(from), Vec::new())
        }
    };
    Ok(Picture { channels, from, to, triggered: o.trigger.is_some(), blind, notes })
}

fn rate_text(hz: f64) -> String {
    format_value(hz.round())
}

// ---- Decoding

/// One line for each message, with the time it began. Guesses say so.
pub fn decode(protocol: Protocol, o: &Options, channels: &Channels) -> Result<Vec<String>> {
    let d = &channels.digital;
    let mut out = Vec::new();
    let mut add = |title: String, notes: Vec<Note>| {
        out.push(title);
        if notes.is_empty() {
            out.push("  nothing found".into());
        }
        out.extend(notes.iter().map(|n| {
            format!("  {:>10}  {}{}", time_text(n.from), n.mark.label(), if n.sure { "" } else { "  (uncertain, the capture began in the middle)" })
        }));
    };
    let get = |ix: usize| d.get(ix).context("There are fewer signals than --decode needs. Name them with --pins.");
    match protocol {
        Protocol::Uart => for c in d {
            let (baud, how) = match (o.baud, capture::estimate_baud(c)) {
                (Some(b), _) => (b, "as given"),
                (_, Some(b)) => (b, "worked out from the pulses"),
                _ => (115_200, "assumed, too few pulses to tell; --baud sets it"),
            };
            let notes = Uart { baud, ..Uart::default() }.decode(c);
            let text = uart_text(&notes);
            add(format!("uart on {}, {baud} baud ({how}){text}", c.name), notes);
        },
        Protocol::I2c => {
            let (sda, scl): (&Digital, &Digital) = (get(0)?, get(1)?);
            add(format!("i2c with SDA on {} and SCL on {}", sda.name, scl.name), I2c.decode(scl, sda));
        }
        Protocol::Spi => {
            let (clock, data) = (get(0)?, get(1)?);
            let notes = Spi { mode: o.spi_mode, ..Spi::default() }.decode(clock, data, d.get(2));
            add(format!("spi with clock on {} and data on {}, mode {}", clock.name, data.name, o.spi_mode), notes);
        }
    }
    Ok(out)
}

/// The bytes as text, if they are text.
fn uart_text(notes: &[Note]) -> String {
    let bytes: Vec<u8> = notes.iter().filter_map(|n| if let Mark::Data(v) = n.mark { u8::try_from(v).ok() } else { None }).collect();
    match std::str::from_utf8(&bytes) {
        Ok(t) if t.chars().any(|c| !c.is_control()) => format!(": {t:?}"),
        _ => String::new(),
    }
}
