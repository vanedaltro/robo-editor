//! Serial ports, plus a simulated motor so the plotter and tuner can be tried
//! without hardware.

#[cfg(target_family = "wasm")]
use crate::web::serialport;
use crate::live::{Pins, Splitter};
use serialport::SerialPortType;
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

pub const SIMULATOR: &str = "simulator";
/// Stands for the board in the simulator where a port can be chosen. It cannot be opened.
pub const SIMULATED_BOARD: &str = "simulated-esp32";

/// Whether this names a port of the computer.
pub fn is_real(port: &str) -> bool {
    port != SIMULATOR && port != SIMULATED_BOARD
}

pub const BAUD_RATES: &[u32] = &[9600, 57600, 74880, 115200, 230400, 460800, 921600];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    /// The system name, such as `/dev/ttyUSB0` or `COM3`.
    pub name: String,
    pub description: String,
    /// Whether the USB ids belong to a chip found on ESP32 boards.
    pub likely_esp: bool,
    pub usb: Usb,
}

/// What the system says about a USB device. The serial number is left out on
/// purpose: on chips with their own USB it is the MAC address.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usb {
    pub vid: u16,
    pub pid: u16,
    pub maker: Option<String>,
    pub product: Option<String>,
}

/// Connected USB serial ports, likely ESP32 boards first.
pub fn ports() -> Vec<Port> {
    let mut ports: Vec<Port> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        // macOS lists each device twice; `cu` is the one to open.
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .filter_map(|p| match p.port_type {
            SerialPortType::UsbPort(usb) => {
                let known = bridge(usb.vid, usb.pid);
                Some(Port {
                    name: p.port_name,
                    description: known.map(Into::into).or(usb.product.clone()).unwrap_or_else(|| "USB serial".into()),
                    likely_esp: known.is_some(),
                    usb: Usb { vid: usb.vid, pid: usb.pid, maker: usb.manufacturer, product: usb.product },
                })
            }
            _ => None,
        })
        .collect();
    ports.sort_by_key(|p| (!p.likely_esp, p.name.clone()));
    ports
}

fn bridge(vid: u16, pid: u16) -> Option<&'static str> {
    Some(match (vid, pid) {
        (0x303A, 0x1001) => "ESP32 built-in USB",
        (0x303A, _) => "ESP32 native USB",
        (0x10C4, 0xEA60 | 0xEA70) => "CP210x bridge",
        (0x1A86, 0x7523 | 0x5523) => "CH340 bridge",
        (0x1A86, 0x55D3 | 0x55D4) => "CH9102 bridge",
        (0x0403, 0x6001 | 0x6010 | 0x6014 | 0x6015) => "FTDI bridge",
        (0x2886, _) => "Seeed XIAO",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Connected,
    Line(String),
    /// A report of the live-pins helper in the sketch. It is not part of any line.
    Pins(Pins),
    /// The link ended by itself, with the reason.
    Lost(String),
}

enum Command {
    Send(String),
    Reset,
}

/// An open connection. Dropping it closes the port.
pub struct Link {
    commands: Sender<Command>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Link {
    pub fn open(port: &str, baud: u32, on_event: impl Fn(Event) + Send + 'static) -> Self {
        let (commands, rx) = channel();
        let port = port.to_string();
        let thread = std::thread::spawn(move || {
            if port == SIMULATOR {
                simulate(rx, on_event);
            } else if let Err(e) = serve(&port, baud, rx, &on_event) {
                on_event(Event::Lost(e));
            }
        });
        Self { commands, thread: Some(thread) }
    }

    pub fn send(&self, line: &str) {
        let _ = self.commands.send(Command::Send(line.to_string()));
    }

    /// Restarts the board through the bridge's RTS line.
    pub fn reset(&self) {
        let _ = self.commands.send(Command::Reset);
    }

    /// Closes the port and waits until another program can open it.
    pub fn close(mut self) {
        self.shut();
    }

    fn shut(&mut self) {
        // Replacing the sender disconnects the channel, which ends the thread.
        self.commands = channel().0;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shut();
    }
}

fn serve(name: &str, baud: u32, commands: Receiver<Command>, on_event: &impl Fn(Event)) -> Result<(), String> {
    let mut port = serialport::new(name, baud)
        .timeout(Duration::from_millis(20))
        .open()
        .map_err(|e| match e.kind() {
            serialport::ErrorKind::Io(ErrorKind::PermissionDenied) => format!(
                "No permission to open {name}. On Linux, add yourself to the dialout group and log in again."),
            serialport::ErrorKind::NoDevice => format!("{name} is unplugged or in use by another program."),
            _ => format!("Cannot open {name}: {e}"),
        })?;
    // On auto-reset circuits, DTR and RTS at the same level leave the board running.
    let _ = port.write_data_terminal_ready(false);
    let _ = port.write_request_to_send(false);
    on_event(Event::Connected);

    let mut lines = Received::default();
    let mut buf = [0u8; 4096];
    loop {
        loop {
            match commands.try_recv() {
                Ok(Command::Send(s)) => port
                    .write_all(format!("{s}\n").as_bytes())
                    .map_err(|e| format!("Could not send: {e}"))?,
                Ok(Command::Reset) => {
                    let _ = port.write_request_to_send(true);
                    std::thread::sleep(Duration::from_millis(100));
                    let _ = port.write_request_to_send(false);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => return Ok(()),
            }
        }
        match port.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => lines.push(&buf[..n], Instant::now(), on_event),
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(_) => return Err(format!("{name} was disconnected.")),
        }
        lines.text.flush_stale(Instant::now(), &mut |l| on_event(Event::Line(l)));
    }
}

/// What the board sent, with the helper's reports taken out before lines are made.
#[derive(Default)]
struct Received {
    reports: Splitter,
    text: LineBuffer,
}

impl Received {
    fn push(&mut self, data: &[u8], now: Instant, on_event: &impl Fn(Event)) {
        let mut found = Vec::new();
        let text = self.reports.feed(data, &mut found);
        // Reports alone must not keep a prompt without a newline waiting.
        if !text.is_empty() {
            self.text.push(&text, now, &mut |l| on_event(Event::Line(l)));
        }
        found.into_iter().for_each(|p| on_event(Event::Pins(p)));
    }
}

/// Splits bytes into lines. Text without a newline is still shown after a pause,
/// so prompts and progress dots appear.
#[derive(Default)]
struct LineBuffer {
    bytes: Vec<u8>,
    last: Option<Instant>,
}

const MAX_LINE: usize = 4096;
const STALE: Duration = Duration::from_millis(500);

impl LineBuffer {
    fn push(&mut self, data: &[u8], now: Instant, emit: &mut impl FnMut(String)) {
        self.last = Some(now);
        for b in data {
            if *b == b'\n' {
                self.emit(emit);
            } else {
                self.bytes.push(*b);
                if self.bytes.len() >= MAX_LINE {
                    self.emit(emit);
                }
            }
        }
    }

    fn flush_stale(&mut self, now: Instant, emit: &mut impl FnMut(String)) {
        if !self.bytes.is_empty() && self.last.is_some_and(|t| now - t > STALE) {
            self.emit(emit);
        }
    }

    fn emit(&mut self, emit: &mut impl FnMut(String)) {
        let text = String::from_utf8_lossy(&self.bytes);
        emit(crate::diagnostics::strip_ansi(text.trim_end_matches('\r')));
        self.bytes.clear();
    }
}

/// A DC motor under PID control, matching the "Motor speed control" template.
pub struct Motor {
    pub target: f64,
    pub kp: f64,
    pub ki: f64,
    pub kd: f64,
    rpm: f64,
    integral: f64,
    last_error: f64,
    noise: u32,
}

impl Default for Motor {
    fn default() -> Self {
        Self { target: 120.0, kp: 1.2, ki: 4.0, kd: 0.0, rpm: 0.0, integral: 0.0, last_error: 0.0, noise: 0x2545_F491 }
    }
}

impl Motor {
    pub fn command(&mut self, line: &str) {
        let Some((name, value)) = line.split_once('=') else { return };
        let Ok(value) = value.trim().parse::<f64>() else { return };
        match name.trim() {
            "target" => self.target = value,
            "kp" => self.kp = value,
            "ki" => self.ki = value,
            "kd" => self.kd = value,
            _ => {}
        }
    }

    /// Advances the model and returns (measured rpm, power).
    pub fn step(&mut self, dt: f64) -> (f64, f64) {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let measured = self.rpm + (self.noise as f64 / u32::MAX as f64 - 0.5) * 3.0;
        let error = self.target - measured;
        self.integral = (self.integral + error * dt).clamp(-100.0, 100.0);
        let power = (self.kp * error + self.ki * self.integral + self.kd * (error - self.last_error) / dt)
            .clamp(-255.0, 255.0);
        self.last_error = error;
        // First-order motor: 1 rpm per unit of power, 0.25 s time constant.
        self.rpm += (power - self.rpm) * dt / 0.25;
        (measured, power)
    }
}

fn simulate(commands: Receiver<Command>, on_event: impl Fn(Event)) {
    const PERIOD: Duration = Duration::from_millis(20);
    on_event(Event::Connected);
    on_event(Event::Line("Simulated motor. No board is connected.".into()));
    let mut motor = Motor::default();
    let mut next = Instant::now() + PERIOD;
    loop {
        match commands.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Command::Send(s)) => motor.command(&s),
            Ok(Command::Reset) => {
                motor = Motor::default();
                on_event(Event::Line("Simulated motor restarted.".into()));
            }
            Err(RecvTimeoutError::Timeout) => {
                let (rpm, power) = motor.step(PERIOD.as_secs_f64());
                on_event(Event::Line(format!("target:{:.1},rpm:{rpm:.1},power:{power:.1}", motor.target)));
                next += PERIOD;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_buffer_handles_split_and_unterminated_input() {
        let mut out = Vec::new();
        let mut b = LineBuffer::default();
        let t = Instant::now();
        b.push("ab\r\ntemp: 21°".as_bytes(), t, &mut |l| out.push(l));
        b.push(b"C\n...", t, &mut |l| out.push(l));
        b.flush_stale(t, &mut |l| out.push(l));
        assert_eq!(out, ["ab", "temp: 21°C"]);
        b.flush_stale(t + STALE * 2, &mut |l| out.push(l));
        assert_eq!(out[2], "...");
    }

    #[test]
    fn helper_reports_never_reach_the_lines_or_delay_a_prompt() {
        let out = std::cell::RefCell::new(Vec::new());
        let keep = |e| out.borrow_mut().push(e);
        let (mut r, t) = (Received::default(), Instant::now());
        r.push(b"rpm:1\x1ep1 10 10 0\x1f20\nName? ", t, &keep);
        r.push(b"\x1ep1 0 10 10\x1f", t + STALE, &keep);
        r.text.flush_stale(t + STALE * 2, &mut |l| keep(Event::Line(l)));
        let out = out.into_inner();
        let lines: Vec<&str> = out.iter().filter_map(|e| match e { Event::Line(l) => Some(&l[..]), _ => None }).collect();
        assert_eq!(lines, ["rpm:120", "Name? "]);
        let levels: Vec<bool> = out.iter().filter_map(|e| match e { Event::Pins(p) => Some(p[&4].high), _ => None }).collect();
        assert_eq!(levels, [true, false]);
    }

    #[test]
    fn motor_settles_on_its_target_and_obeys_tuning() {
        let mut m = Motor::default();
        let settle = |m: &mut Motor| (0..500).map(|_| m.step(0.02).0).last().unwrap();
        assert!((settle(&mut m) - 120.0).abs() < 8.0);
        m.command("target=-60");
        assert!((settle(&mut m) + 60.0).abs() < 8.0);
        m.command("ki=0");
        m.command("nonsense");
        assert!((settle(&mut m) + 60.0).abs() > 15.0, "without ki the error stays");
    }

    #[test]
    fn simulator_link_streams_and_closes() {
        let (tx, rx) = channel();
        let link = Link::open(SIMULATOR, 115200, move |e| drop(tx.send(e)));
        assert_eq!(rx.recv().unwrap(), Event::Connected);
        link.send("target=50");
        let seen = rx.iter().take(20).any(|e| matches!(e, Event::Line(l) if l.starts_with("target:50.0")));
        assert!(seen);
        link.close();
        while rx.try_recv().is_ok() {}
        assert!(rx.recv().is_err(), "thread ended");
    }

    #[test]
    fn missing_port_reports_why() {
        let (tx, rx) = channel();
        let _link = Link::open("/dev/does-not-exist", 115200, move |e| drop(tx.send(e)));
        assert!(matches!(rx.recv().unwrap(), Event::Lost(m) if m.contains("does-not-exist")));
    }
}
