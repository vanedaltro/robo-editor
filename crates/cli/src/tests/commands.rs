//! The commands `scope`, `instrument` and `pins`. The second ESP32 is played by
//! the other end of a cable in memory; no test opens a port.

use crate::instrument::{install, introduced, ready};
use crate::live::{Names, Update, change_helper, changes, redraw, table, watch_board, watch_probe};
use crate::scope::{self, NoTrigger, Options, Protocol, decode, measured, parse_divider, parse_trigger, record, untriggered};
use crate::traces::{digital_rows, hz_text, parse_point, parse_rate, parse_time, point_name, time_text};
use clap::Parser;
use solder_core::board;
use solder_core::capture::{self, Channels, Digital, Mode, Slope, Source, Trigger};
use solder_core::circuit::{Circuit, Kind};
use solder_core::live::{HELPER, Pin, Pins};
use solder_core::pins;
use solder_core::probe::{Event, Probe};
use solder_core::project::{self, Project, Template};
use solder_core::scope::Point;
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---- A stand-in for the second ESP32

/// One end of a cable without a computer or a board.
struct Wire {
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    rest: Vec<u8>,
}

fn cable() -> (Wire, Wire) {
    let ((a, b), (c, d)) = (channel(), channel());
    (Wire { tx: a, rx: d, rest: Vec::new() }, Wire { tx: c, rx: b, rest: Vec::new() })
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.rest.is_empty() {
            self.rest = self.rx.recv_timeout(Duration::from_millis(5)).map_err(|e| match e {
                RecvTimeoutError::Timeout => ErrorKind::TimedOut,
                RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe,
            })?;
        }
        let n = buf.len().min(self.rest.len());
        buf[..n].copy_from_slice(&self.rest[..n]);
        self.rest.drain(..n);
        Ok(n)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tx.send(buf.to_vec()).map_err(|_| ErrorKind::BrokenPipe)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())))
}

/// A frame as `crates/core/probe/src/frame.h` describes it.
fn frame(kind: u8, request: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0xF5, 0xC1, 1, kind];
    f.extend(request.to_le_bytes());
    f.extend((payload.len() as u16).to_le_bytes());
    f.push(crc32(&f[2..8]) as u8);
    f.extend(payload);
    f.extend(crc32(&f[2..]).to_le_bytes());
    f
}

const ARM: u8 = 0x02;
const HELLO: u8 = 0x81;
const ARMED: u8 = 0x82;
const CAPTURE: u8 = 0x84;
const DATA: u8 = 0x85;
const END: u8 = 0x86;

fn hello() -> Vec<u8> {
    let mut p = b"SOLDER-PROBE".to_vec();
    p.extend([1, 0, 0, 0, 0, 2, 0xAA, 1, 2, 3, 4, 5]);
    [240_000_000u32, 65536, 20_000, 2_000_000, 92_160].iter().for_each(|v| p.extend(v.to_le_bytes()));
    p.extend([4, 15]);
    p.extend(b"esp32-devkit-v1");
    p.extend([2, 18, 19, 2, 34, 35]);
    frame(HELLO, 0, &p)
}

/// Says hello, answers each ARM with `answer`, and returns the ARM payloads.
fn device(mut wire: Wire, answer: impl Fn(u16) -> Vec<Vec<u8>> + Send + 'static) -> std::thread::JoinHandle<Vec<Vec<u8>>> {
    std::thread::spawn(move || {
        let (mut greeted, mut got, mut asked) = (None::<Instant>, Vec::new(), Vec::new());
        loop {
            if greeted.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
                greeted = Some(Instant::now());
                if wire.write_all(&hello()).is_err() {
                    return asked;
                }
            }
            let mut buf = [0; 256];
            match wire.read(&mut buf) {
                Ok(n) => got.extend(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::TimedOut => {}
                Err(_) => return asked,
            }
            while got.len() >= 13 {
                let length = u16::from_le_bytes([got[6], got[7]]) as usize;
                if got.len() < length + 13 {
                    break;
                }
                let f: Vec<u8> = got.drain(..length + 13).collect();
                if f[3] == ARM {
                    asked.push(f[9..9 + length].to_vec());
                    for part in answer(u16::from_le_bytes([f[4], f[5]])) {
                        let _ = wire.write_all(&part);
                    }
                }
            }
        }
    })
}

fn header(digital: bool, items: u32, start: i64, rate_mhz: u64, pins: &[(u8, u8)]) -> Vec<u8> {
    let mut h = vec![!digital as u8, 0];
    h.extend(items.to_le_bytes());
    h.extend(240_000_000u32.to_le_bytes());
    h.extend(start.to_le_bytes());
    h.extend(rate_mhz.to_le_bytes());
    // Measured over 80 ms; 240 cycles between two looks are 1000 ns.
    [80_000u32, 240, 0].iter().for_each(|v| h.extend(v.to_le_bytes()));
    [1u16, 142, 3100].iter().for_each(|v| h.extend(v.to_le_bytes()));
    h.push(pins.len() as u8);
    pins.iter().for_each(|p| h.extend([p.0, p.1]));
    h
}

fn answer(id: u16, head: &[u8], data: &[u8]) -> Vec<Vec<u8>> {
    let data = [&0u32.to_le_bytes(), data].concat();
    vec![frame(ARMED, id, &[]), frame(CAPTURE, id, head), frame(DATA, id, &data), frame(END, id, &[0; 5])]
}

/// GPIO18 rises at the trigger, GPIO19 at 2 ms. The probe looked away for 1 ms after that.
fn two_edges(id: u16) -> Vec<Vec<u8>> {
    let word = |ms: u32, blind: bool, levels: u32| (ms * 240_000) << 12 | (blind as u32) << 11 | levels;
    // One word holds up to 4.3 ms.
    let words = [word(0, false, 0), word(2, false, 1), word(2, false, 3), word(1, true, 3), word(3, false, 3)];
    let data: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    answer(id, &header(true, words.len() as u32, -480_000, 1_000_000_000, &[(18, 0), (19, 1)]), &data)
}

fn plug(answer: impl Fn(u16) -> Vec<Vec<u8>> + Send + 'static) -> (Probe, Receiver<Event>, std::thread::JoinHandle<Vec<Vec<u8>>>) {
    let (a, b) = cable();
    let dev = device(b, answer);
    let (tx, rx) = channel();
    (Probe::over("COM7", a, move |e| drop(tx.send(e))), rx, dev)
}

fn options(line: &str) -> Options {
    #[derive(Parser)]
    struct Line {
        #[command(flatten)]
        options: Options,
    }
    Line::try_parse_from(std::iter::once("scope").chain(line.split_whitespace())).map(|l| l.options).unwrap_or_else(|e| panic!("{e}"))
}

// ---- scope

#[test]
fn a_digital_capture_shows_lanes_measurements_and_doubts() {
    let (probe, events, dev) = plug(two_edges);
    let o = options("--port COM7 --pins 19,18 --trigger 18:rising --time 8ms --wait 2s");
    o.check().unwrap();
    let p = measured(&probe, &events, &o).unwrap();
    assert_eq!(p.channels.digital.iter().map(|c| &c.name[..]).collect::<Vec<_>>(), ["GPIO19", "GPIO18"], "in the order asked for");
    assert_eq!((p.from, p.to, p.triggered), (-2_000_000, 6_000_000, true));
    let text = p.text(80);
    assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    for part in ["GPIO18", "┌", "┘", "1 change", "▼", "not watched", "?", "-2 ms", "6 ms"] {
        assert!(text.contains(part), "no {part} in\n{text}");
    }
    let notes = p.notes.join("\n");
    assert!(notes.contains("Pulses shorter than 1000 ns") && notes.contains("did not look at the pins 1 times"), "{notes}");
    drop(probe);
    let asked = &dev.join().unwrap()[0];
    // Mode digital, both channels, rising, source GPIO18.
    assert_eq!((asked[0], asked[1], asked[3], asked[4]), (0, 3, 1, 0));
    let field = |at: usize| u32::from_le_bytes(asked[at..at + 4].try_into().unwrap());
    assert_eq!((field(13), field(17), field(21)), (1600, 6400, 2000), "20% before, the rest after, in µs, then ms to wait");
}

#[test]
fn a_divider_turns_pin_volts_into_signal_volts_and_back_for_the_trigger() {
    let (probe, events, dev) = plug(|id| {
        let data: Vec<u8> = (0..400u16).flat_map(|i| (if i / 50 % 2 == 0 { 500u16 } else { 2500 }).to_le_bytes()).collect();
        answer(id, &header(false, 400, -100, 50_000_000, &[(34, 0)]), &data)
    });
    let o = options("--port COM7 --analog --pins 34 --trigger 34:rising:6 --divider 30k/10k --rate 50k --time 8ms");
    o.check().unwrap();
    let p = measured(&probe, &events, &o).unwrap();
    let text = p.text(100);
    assert!(text.contains("2.00 to 10.00 V") && text.contains("500 Hz, "), "{text}");
    let notes = p.notes.join("\n");
    assert!(notes.contains("30k and 10k ohms") && notes.contains("not a multimeter"), "{notes}");
    assert!(capture::csv(&p.channels).contains("GPIO34,10"));
    drop(probe);
    let asked = &dev.join().unwrap()[0];
    assert_eq!(u16::from_le_bytes([asked[5], asked[6]]), 1500, "6 V at the signal are 1.5 V at the pin");
}

#[test]
fn a_trigger_that_never_comes_is_told_from_a_mistake() {
    let (probe, events, _dev) = plug(|id| vec![frame(ARMED, id, &[]), frame(END, id, &[1, 0, 0, 0, 0])]);
    let e = measured(&probe, &events, &options("--port COM7 --pins 18 --trigger 18 --wait 1s")).err().unwrap();
    assert!(e.is::<NoTrigger>() && e.to_string().contains("No trigger within 1 s"), "{e}");
    let (probe, events, dev) = plug(two_edges);
    for (line, why) in [("--pins 4", "Choose from GPIO18, GPIO19"), ("", "Name the probe pins"), ("--pins LED", "not a pin of the second")] {
        let (probe, events, dev) = plug(two_edges);
        let e = measured(&probe, &events, &options(&format!("--port COM7 {line}"))).err().unwrap();
        assert!(!e.is::<NoTrigger>() && e.to_string().contains(why), "{e}");
        drop(probe);
        assert!(dev.join().unwrap().is_empty(), "nothing was started");
    }
    drop((probe, events));
    dev.join().unwrap();
}

#[test]
fn a_board_that_is_no_instrument_gets_nothing_written() {
    let (a, mut b) = cable();
    let _ = b.write_all(b"rpm:120\nrpm:121\n");
    let (tx, rx) = channel();
    let probe = Probe::over("COM7", a, move |e| drop(tx.send(e)));
    let e = measured(&probe, &rx, &options("--port COM7 --pins 18")).err().unwrap();
    assert!(e.to_string().contains("not a Solder probe"), "{e}");
    drop(probe);
    assert_eq!(b.read(&mut [0; 16]).unwrap_err().kind(), ErrorKind::BrokenPipe, "not a single byte arrived");
}

#[test]
fn options_that_do_not_fit_together_say_so_before_anything_runs() {
    for (line, why) in [
        ("--divider 30k/10k --analog", "no divider"),
        ("--rate 1k", "--rate is for voltages"),
        ("--port COM7 --divider 30k/10k", "needs --analog"),
        ("--decode uart --analog", "Leave out --analog"),
        ("--decode i2c --pins 21", "SDA first"),
        ("--decode spi --pins 1,2,3,4", "clock,data"),
        ("--port COM7 --csv a.csv", "needs --analog"),
        ("--trigger 4:sideways", "rising, falling or either"),
        ("--trigger 4:rising:high", "4:rising:1.5"),
    ] {
        let e = options(line).check().unwrap_err().to_string();
        assert!(e.contains(why), "{line}: {e}");
    }
    options("--port COM7 --analog --csv - --rate 100k --divider 30k/10k").check().unwrap();
    assert_eq!(parse_trigger("LED A:falling:1.5V").unwrap(), ("LED A".into(), Slope::Falling, Some(1.5)));
    assert_eq!(parse_divider("30k/10k").unwrap().ratio(), 4.);
    assert!(parse_divider("30k/0").is_err() && parse_divider("30k").is_err());
}

#[test]
fn times_and_rates_read_as_written() {
    assert_eq!((parse_time("10ms"), parse_time("500 us"), parse_time("1.5s")), (Ok(10_000_000), Ok(500_000), Ok(1_500_000_000)));
    assert!(["10", "ms", "-1ms", "0s", "5h", "infs", ""].iter().all(|t| parse_time(t).is_err()));
    assert_eq!((parse_rate("100k"), parse_rate("2000Hz")), (Ok(100_000), Ok(2000)));
    assert!(parse_rate("0").is_err() && parse_rate("fast").is_err());
    assert_eq!([0, 950, 1500, -2_000_000, 1_250_000_000].map(time_text), ["0 ns", "950 ns", "1.5 µs", "-2 ms", "1.25 s"]);
    assert_eq!([50., 1000., 2.5e6].map(hz_text), ["50 Hz", "1 kHz", "2.5 MHz"]);
}

/// A square wave of 1 kHz on one pin, 25% high, and what `record` asks for.
fn running(feed: bool) -> Arc<Mutex<capture::Capture>> {
    let mut c = capture::Capture::new(10_000);
    c.add_digital("one");
    let shared = Arc::new(Mutex::new(c));
    let other = shared.clone();
    std::thread::spawn(move || {
        for i in (0..400i64).take_while(|_| feed) {
            let mut c = other.lock().unwrap();
            for ms in i * 5..i * 5 + 5 {
                c.push_level(0, ms * 1_000_000, true);
                c.push_level(0, ms * 1_000_000 + 250_000, false);
            }
            c.commit((i * 5 + 5) * 1_000_000 - 1);
            drop(c);
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    shared
}

#[test]
fn a_recording_gives_one_picture_with_and_without_a_trigger() {
    let on = |slope| Trigger { source: Source::Digital(0), when: capture::When::Edge(slope), mode: Mode::Single, pre: 0.2, ..untriggered() };
    let span = 10_000_000;
    let take = |feed, trigger, wait| {
        let shared = running(feed);
        record(|| shared.clone(), trigger, span, Duration::from_millis(wait), || Ok(()))
    };
    let p = take(true, Some(on(Slope::Falling)), 2000).unwrap();
    assert_eq!((p.from, p.to, p.triggered), (-2_000_000, 8_000_000, true));
    let c = &p.channels.digital[0];
    assert!(c.edges(0, 0).next().is_some_and(|e| !e.rising), "the trigger is at 0");
    let p = take(true, None, 2000).unwrap();
    assert_eq!((p.from, p.to, p.triggered), (0, span, false));
    assert!(p.text(80).contains("1 kHz, 25% high"), "{}", p.text(80));
    // Time in which the sketch had not begun is not a picture.
    let mut c = capture::Capture::new(100);
    c.add_digital("one");
    c.commit(50_000_000);
    c.push_level(0, 50_000_001, true);
    let shared = Arc::new(Mutex::new(c));
    let ticks = std::cell::Cell::new(50_000_001);
    let p = record(|| {
        ticks.set(ticks.get() + 1_000_000);
        shared.lock().unwrap().commit(ticks.get());
        shared.clone()
    }, None, span, Duration::from_secs(2), || Ok(())).unwrap();
    assert!(p.channels.digital[0].level(100_000) == Some(true) && p.notes.is_empty(), "{:?}", p.notes);
    let e = take(false, Some(on(Slope::Rising)), 50).err().unwrap();
    assert!(e.to_string().contains("recorded nothing"), "{e}");
    let level = Trigger { source: Source::Digital(3), ..on(Slope::Rising) };
    let e = take(true, Some(level), 300).err().unwrap();
    assert!(e.is::<NoTrigger>(), "{e}");
}

#[test]
fn pulses_too_narrow_to_draw_and_unknown_time_look_different() {
    let mut c = Digital::new("x", 100);
    c.push(20, false);
    c.push(40, true);
    [50, 51, 52, 53].iter().zip([false, true, false, true]).for_each(|(t, l)| _ = c.push(*t, l));
    c.push(80, false);
    c.advance(100);
    assert_eq!(digital_rows(&c, 0, 100, 10, false), ["  ▁▁│▒▔▔│▁"]);
    assert_eq!(digital_rows(&c, 0, 100, 10, true), ["    ┌▒──┐ ", "  ──┘▒  └─"]);
}

#[test]
fn messages_are_read_and_guesses_are_marked() {
    let bit = 104_167i64; // 9600 baud
    let mut c = Digital::new("GPIO17", 1000);
    c.push(0, true);
    let mut at = 20 * bit;
    for b in b"Hi there" {
        for i in 0..10 {
            c.push(at, match i { 0 => false, 9 => true, i => b >> (i - 1) & 1 == 1 });
            at += bit;
        }
    }
    c.advance(at + 20 * bit);
    let channels = Channels { digital: vec![c], ..Channels::default() };
    let lines = decode(Protocol::Uart, &options("--pins 17"), &channels).unwrap();
    assert_eq!(lines[0], "uart on GPIO17, 9600 baud (worked out from the pulses): \"Hi there\"");
    assert!(lines.len() == 9 && lines[1].ends_with("0x48 'H'"), "{lines:?}");
    let mut quiet = Digital::new("GPIO4", 10);
    quiet.push(0, true);
    let channels = Channels { digital: vec![quiet], ..Channels::default() };
    let lines = decode(Protocol::Uart, &options("--pins 4"), &channels).unwrap();
    assert!(lines[0].contains("115200 baud (assumed") && lines[1].contains("nothing found"), "{lines:?}");
    assert!(decode(Protocol::I2c, &options("--pins 4,5"), &channels).is_err());
}

#[test]
fn probes_go_on_pins_and_legs_by_name() {
    let board = board::by_id("esp32-devkit-v1").unwrap();
    let mut c = Circuit::new(board);
    let led = c.add(Kind::Led, 10, 5);
    let find = |c: &Circuit, t: &str| parse_point(t, false, c, board);
    assert_eq!(find(&c, "gpio4"), Ok(Point::Level(4)));
    let Ok(Point::Volts(end)) = find(&c, "4 volts") else { panic!() };
    assert_eq!(point_name(Point::Volts(end), Some(&c), board), "GPIO4 volts");
    assert!(matches!(find(&c, "led a"), Ok(Point::Volts(e)) if e.part == led));
    assert!(matches!(find(&c, "GND"), Ok(Point::Volts(_))), "several pins, but all joined");
    c.add(Kind::Led, 20, 5);
    let why = find(&c, "LED A").unwrap_err();
    let one = why.split(": ").nth(1).unwrap().split(", ").next().unwrap();
    let point = find(&c, one).unwrap();
    assert_eq!(point_name(point, Some(&c), board), one);
    assert!(find(&c, "99").is_err() && find(&c, "wheel").unwrap_err().contains("LED A"));
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn a_simulated_sketch_is_measured_from_the_command_line() {
    let dir = tempfile::tempdir().unwrap();
    let p = project::create(dir.path(), "robot", Template::Blink, board::by_id("esp32-devkit-v1").unwrap()).unwrap();
    let sketch = "#include <Arduino.h>\nvoid setup() { pinMode(4, OUTPUT); pinMode(5, OUTPUT); }\n\
                  void loop() { digitalWrite(4, HIGH); delay(20); digitalWrite(4, LOW); delay(60); }\n";
    std::fs::write(p.main_file().unwrap(), sketch).unwrap();
    let vcd = dir.path().join("out.vcd");
    let mut o = options("--pins 4,5 --trigger 4:rising --time 900ms");
    (o.folder, o.vcd) = (p.root.clone(), Some(vcd.clone()));
    assert!(scope::run(&o).unwrap());
    let text = std::fs::read_to_string(&vcd).unwrap();
    assert!(text.contains("GPIO4") && text.lines().filter(|l| *l == "1!").count() >= 4, "{text}");
    // Decoded messages are not part of the file, and still wanted.
    let decoded = |path: &str| {
        let (mut out, mut aside) = (Vec::new(), Vec::new());
        let o = Options { decode: Some(Protocol::Uart), vcd: Some(path.into()), ..o.clone() };
        assert!(scope::run_to(&o, &mut out, &mut aside).unwrap());
        (String::from_utf8(out).unwrap(), String::from_utf8(aside).unwrap())
    };
    let (out, aside) = decoded(vcd.to_str().unwrap());
    assert!(out.starts_with("uart on GPIO4") && aside.contains("Wrote"), "{out}\n{aside}");
    let (out, aside) = decoded("-");
    assert!(out.starts_with('$') && !out.contains("uart on") && aside.contains("uart on GPIO4"), "{out}\n{aside}");
    o.trigger = Some("5:rising".into());
    o.wait = 500_000_000;
    assert!(scope::run(&o).unwrap_err().is::<NoTrigger>());
}

/// Needs a C++ compiler, as the simulator does.
#[test]
fn simulated_voltages_show_each_pwm_edge_and_the_note_says_so() {
    let (_dir, p) = sketch("#include <Arduino.h>\nvoid setup() { ledcAttach(4, 19500, 8); ledcWrite(4, 64); }\nvoid loop() { delay(10); }\n");
    let mut o = options("--pins 4 --analog --time 100ms");
    o.folder = p.root.clone();
    let (mut out, mut aside) = (Vec::new(), Vec::new());
    assert!(scope::run_to(&o, &mut out, &mut aside).unwrap());
    let (out, aside) = (String::from_utf8(out).unwrap(), String::from_utf8(aside).unwrap());
    assert!(out.contains("19.5 kHz, 25% high"), "{out}");
    assert!(aside.contains("at every change of a pin") && !aside.contains("average"), "{aside}");
}

// ---- instrument

#[test]
fn installing_needs_a_yes_and_never_takes_the_robots_port() {
    let dir = tempfile::tempdir().unwrap();
    let board = board::by_id("esp32-devkit-v1").unwrap();
    let go = |port: &str, robot: Option<&str>, yes: bool, typed: &str| {
        let (mut out, mut ran) = (Vec::new(), None);
        let done = install(&dir.path().join("probe"), board, port, robot, yes, &mut typed.as_bytes(), &mut out, |steps, _| {
            ran = Some(steps);
            true
        });
        (done, String::from_utf8(out).unwrap(), ran)
    };
    for typed in ["", "\n", "y\n", "no\n", "yes please\n"] {
        let (done, said, ran) = go("COM7", Some("COM3"), false, typed);
        assert!(!done.unwrap() && ran.is_none(), "{typed:?} is not a yes");
        for part in ["GND", "3.3 V", "mains", "COM7", "replaces the program", "Type yes", "Nothing was changed"] {
            assert!(said.contains(part), "no {part} in\n{said}");
        }
    }
    for (port, robot) in [("COM3", Some("COM3")), ("/dev/tty.usb-1", Some("/dev/cu.usb-1")), ("", None), ("simulator", None)] {
        let (done, said, ran) = go(port, robot, true, "yes\n");
        assert!(done.is_err() && ran.is_none() && said.is_empty(), "{port}");
    }
    for (yes, typed) in [(true, ""), (false, "Yes\n")] {
        let (done, said, ran) = go("COM7", None, yes, typed);
        match done {
            Ok(done) => assert!(done && ran.unwrap().iter().any(|s| s.args.contains(&"COM7".to_string()))),
            // Without PlatformIO it says how to get it.
            Err(e) => assert!(ran.is_none() && e.to_string().contains("not installed"), "{e}"),
        }
        assert!(said.contains("mains"), "the rules show even with --yes");
    }
}

/// The names two links give to one port must not hide that it is one.
#[test]
#[cfg(unix)]
fn a_link_to_the_robots_port_is_refused_too() {
    let dir = tempfile::tempdir().unwrap();
    let (port, link) = (dir.path().join("ttyUSB0"), dir.path().join("by-id"));
    std::fs::write(&port, "").unwrap();
    std::os::unix::fs::symlink(&port, &link).unwrap();
    let board = board::by_id("esp32-devkit-v1").unwrap();
    let (mut out, name) = (Vec::new(), |p: &std::path::Path| p.to_str().unwrap().to_string());
    let done = install(&dir.path().join("probe"), board, &name(&link), Some(&name(&port)), true, &mut &b""[..], &mut out, |_, _| panic!("it ran"));
    assert!(done.unwrap_err().to_string().contains("robot board"));
}

#[test]
fn a_new_instrument_introduces_itself() {
    let (_probe, events, _dev) = plug(two_edges);
    let text = ready(&introduced(&events).unwrap(), "COM7");
    assert!(text.contains("ESP32 DevKit V1") && text.contains("GPIO34, GPIO35") && text.contains("scope --port COM7 --pins 18"), "{text}");
}

// ---- pins

const REPORT: &[u8] = b"\x1ep1 0000000010 0000000034 0000000020 4:512/1024@1000\x1f";

#[test]
fn reports_and_printed_lines_arrive_apart() {
    /// Gives a few bytes at a time, then the cable is pulled.
    struct Board(Vec<Vec<u8>>);
    impl Read for Board {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(part) = self.0.pop() else { return Err(ErrorKind::BrokenPipe.into()) };
            if part.is_empty() {
                return Err(ErrorKind::TimedOut.into());
            }
            buf[..part.len()].copy_from_slice(&part);
            Ok(part.len())
        }
    }
    let all = [b"speed:1", REPORT, b"20\r\n", REPORT].concat();
    let mut parts: Vec<Vec<u8>> = all.chunks(7).flat_map(|c| [c.to_vec(), Vec::new()]).collect();
    parts.reverse();
    let (tx, rx) = channel();
    watch_board(Board(parts), &tx);
    drop(tx);
    let got: Vec<Update> = rx.iter().collect();
    let [Update::Pins(p), Update::Line(l), Update::Pins(_), Update::Ended(why)] = &got[..] else { panic!("{got:?}") };
    assert_eq!((l.as_str(), p[&4].pwm), ("speed:120", Some((0.5, 1000.))));
    assert!(why.contains("disconnected"));
}

#[test]
fn a_second_esp32_shows_its_pins_again_and_again() {
    let (probe, events, _dev) = plug(two_edges);
    let (tx, rx) = channel();
    let watching = std::thread::spawn(move || watch_probe(&probe, &events, &tx));
    for _ in 0..2 {
        let Update::Pins(p) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!() };
        assert!(p.keys().eq(&[18, 19]) && p[&18].high && p[&18].moved);
        assert_eq!(p[&18].driven, None, "it cannot tell who drives the pin");
    }
    drop(rx);
    watching.join().unwrap();
}

#[test]
fn the_pin_table_fits_any_screen_and_starts_with_the_pins_in_the_code() {
    let board = board::by_id("esp32-devkit-v1").unwrap();
    let report = pins::analyze(&[("main.cpp".into(), "const int motorPin = 25;\nvoid setup() { pinMode(motorPin, OUTPUT); }".into())], board);
    let names = Names { board: Some(board), report };
    let mut now: Pins = (0..40).map(|g| (g, Pin { driven: Some(false), ..Pin::default() })).collect();
    now.insert(25, Pin { high: true, driven: Some(true), pwm: Some((0.5, 1000.)), moved: true, ..Pin::default() });
    now.insert(4, Pin { between: true, volts: Some(1.6), ..Pin::default() });
    let all = table(&now, &names, 80, 40);
    assert!(all[0].contains("GPIO25 motorPin  PWM 50% 1 kHz"), "{all:?}");
    assert!(all.iter().any(|l| l.contains("GPIO4 ") && l.contains("between, 1.60 V")), "neither high nor low: {all:?}");
    assert!(!all.iter().any(|l| l.contains("GPIO6 ")), "flash pins are not shown");
    for (width, height) in [(200, 50), (80, 24), (40, 5), (10, 2), (1, 1), (0, 0)] {
        let lines = table(&now, &names, width, height);
        assert!(lines.len() <= height.max(2), "{width}x{height}: {}", lines.len());
        if width >= 40 {
            assert!(lines.iter().all(|l| l.chars().count() < width.max(52)), "{width}x{height}: {lines:?}");
        }
    }
    let mut later = now.clone();
    assert!(changes(&now, &later, &names).is_empty(), "PWM moves all the time");
    later.insert(5, Pin { moved: true, driven: Some(false), ..Pin::default() });
    assert_eq!(changes(&now, &later, &names), ["GPIO5: low, input, changing"], "a pulse between two reports");
    assert_eq!(redraw(&["a".into(), "b".into()], 0), "\ra\x1b[K\nb\x1b[K\n\x1b[J");
    assert!(redraw(&["a".into()], 2).starts_with("\x1b[2A\r"));
}

#[test]
fn the_pin_table_never_cuts_a_number() {
    let names = Names::default();
    let states = [
        Pin { high: true, between: false, volts: Some(1.65), pwm: Some((0.5, 19_500.)), driven: Some(true), moved: true },
        Pin { high: true, volts: Some(3.3), driven: Some(true), moved: true, ..Pin::default() },
        Pin { between: true, volts: Some(1.65), driven: Some(false), moved: true, ..Pin::default() },
    ];
    let now: Pins = states.iter().enumerate().map(|(g, p)| (g as u8 + 21, *p)).collect();
    for (width, height) in (0..240).flat_map(|w| [(w, 50), (w, 2), (w, 1)]) {
        for line in table(&now, &names, width, height).into_iter().filter(|l| !l.starts_with("and ")) {
            assert!(line.chars().count() < width.max(2), "{width}: {line}");
            for word in line.split_whitespace().map(|w| w.trim_end_matches(',')).filter(|w| w.contains(|c: char| c.is_ascii_digit())) {
                assert!(["GPIO21", "GPIO22", "GPIO23", "50%", "19.5", "1.65", "3.30"].contains(&word), "{width}: {line}");
            }
            // A number without its unit is as bad.
            assert_eq!(line.matches("19.5").count(), line.matches("19.5 kHz").count(), "{width}: {line}");
            assert_eq!(line.matches("1.65").count(), line.matches("1.65 V").count(), "{width}: {line}");
        }
    }
    for (width, height) in [(200, 50), (80, 3), (120, 2)] {
        let all = table(&now, &names, width, height).join("\n");
        assert!(all.contains("PWM 50% 19.5 kHz, 1.65 V"), "{width}x{height}: {all}");
    }
    assert!(table(&now, &names, 80, 2).join("\n").contains("PWM 50% 19.5 kHz …"), "what is missing is marked");
}

fn sketch(code: &str) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let p = project::create(dir.path(), "robot", Template::Blink, board::by_id("esp32-devkit-v1").unwrap()).unwrap();
    std::fs::write(p.main_file().unwrap(), code).unwrap();
    (dir, p)
}

#[test]
fn the_helper_is_shown_first_then_added_and_removed_without_a_trace() {
    let code = "#include <Arduino.h>\n\nvoid setup() {\n  Serial.begin(115200);\n}\nvoid loop() {}\n";
    let (_dir, p) = sketch(code);
    let (main, header) = (p.root.join("src/main.cpp"), p.root.join("src").join(HELPER));
    let read = || std::fs::read_to_string(&main).unwrap();
    let go = |add: bool, typed: &str| {
        let mut out = Vec::new();
        let done = change_helper(&p, add, false, &mut typed.as_bytes(), &mut out);
        (done, String::from_utf8(out).unwrap().replace('\\', "/"))
    };
    let (done, said) = go(true, "no\n");
    assert!(!done.unwrap() && read() == code && !header.exists());
    for part in ["src/main.cpp:", "+    2  #include \"SolderPins.h\"", "+    6    SolderPins.begin();", "SolderPins.h: new file"] {
        assert!(said.contains(part), "no {part} in\n{said}");
    }
    assert!(go(true, "yes\n").0.unwrap() && header.exists() && read().contains("SolderPins.begin();"));
    assert!(go(true, "").1.contains("there already"));
    let (done, said) = go(false, "yes\n");
    assert!(done.unwrap() && said.contains("-    2  #include") && said.contains("SolderPins.h: deleted"), "{said}");
    assert!(read() == code && !header.exists());
    assert!(go(false, "").1.contains("not in this project"));
}

#[test]
fn the_helper_leaves_files_alone_that_it_does_not_know() {
    let (_dir, p) = sketch("void setup() {}\nvoid loop() {}\n");
    let go = |add| change_helper(&p, add, true, &mut &b""[..], &mut Vec::new()).map_err(|e| e.to_string());
    assert!(go(true).unwrap_err().contains("Add Serial.begin"));
    let main = p.root.join("src/main.cpp");
    std::fs::write(&main, "void setup() { \n  Serial.begin(115200);\n}\nvoid loop() {}\n").unwrap();
    let header = p.root.join("src").join(HELPER);
    std::fs::write(&header, "// mine\n").unwrap();
    assert!(go(true).unwrap_err().contains("not Solder's file"));
    std::fs::remove_file(&header).unwrap();
    go(true).unwrap();
    let own = std::fs::read_to_string(&main).unwrap().replace("SolderPins.begin()", "SolderPins.begin(20)");
    std::fs::write(&main, &own).unwrap();
    assert!(go(false).unwrap_err().contains("its own way"));
    assert!(header.exists() && std::fs::read_to_string(&main).unwrap() == own);
}

#[test]
fn the_helper_goes_around_quoted_includes_comments_and_conditions() {
    let code = "#include <Arduino.h>\n#include \"motor.h\" // mine\n#ifdef OLED\n#include <Wire.h>\n#endif\nvoid setup() { Serial.begin(115200); }\nvoid loop() {}\n";
    let (_dir, p) = sketch(code);
    let main = p.main_file().unwrap();
    let go = |add| {
        let mut out = Vec::new();
        assert!(change_helper(&p, add, true, &mut &b""[..], &mut out).unwrap());
        String::from_utf8(out).unwrap()
    };
    let said = go(true);
    for part in ["+    3  #include \"SolderPins.h\"", "-    6  void setup()", "+    7  void setup() { Serial.begin(115200); SolderPins.begin(); }"] {
        assert!(said.contains(part), "no {part} in\n{said}");
    }
    assert_eq!(said.matches("\n+").count() + said.matches("\n-").count(), 3, "only what changes is shown:\n{said}");
    go(false);
    assert_eq!(std::fs::read_to_string(&main).unwrap(), code);
}

#[test]
fn the_helpers_file_stays_while_something_includes_it() {
    let (_dir, p) = sketch("#include <Arduino.h>\nvoid setup() {\n  Serial.begin(115200);\n}\nvoid loop() {}\n");
    let go = |add| change_helper(&p, add, true, &mut &b""[..], &mut Vec::new()).map_err(|e| e.to_string());
    go(true).unwrap();
    for own in ["#include <SolderPins.h>\n", "#  include \"SolderPins.h\"\n", "#include \"../src/SolderPins.h\"\n"] {
        std::fs::write(p.root.join("src/other.cpp"), own).unwrap();
        assert!(go(false).unwrap_err().contains("other.cpp"), "{own}");
        assert!(p.root.join("src").join(HELPER).exists());
    }
}
