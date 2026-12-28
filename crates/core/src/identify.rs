//! What can be found out about a connected board, in three steps that differ in
//! what they do to it:
//!
//! 1. [`from_usb`] and [`changes`] use what the system knows. The port stays
//!    closed, because opening it can restart a board, and with it a robot.
//! 2. [`read_chip`] asks the chip itself. That restarts the board.
//! 3. [`find_i2c`] looks for parts on the I2C pins, with a small program that
//!    runs from the chip's memory. That restarts the board too.
//!
//! Neither erases anything. Ask the user first, with [`RESTARTS`] and [`WIRING`].

mod chip;
mod parts;
mod scan;

pub use chip::{ChipInfo, Mac, disagreements, suggest};
pub use parts::Found;
pub use scan::{Scan, allowed, default_pins, doubt, find_i2c, in_the_way};

#[cfg(target_family = "wasm")]
use crate::web::serialport;
use crate::serial::Port;
use crate::toolchain::{self, Event, Missing, Step};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

pub const RESTARTS: &str = "This restarts the board, so whatever it is doing stops, and it starts again from the beginning afterwards. \
    Nothing is erased. If it drives motors, lift the wheels or switch the motor supply off first.";
pub const WIRING: &str = "Only scan pins that go to I2C parts. The scan pulls them low many times, so a motor driver, relay or \
    ESC on them could switch on.";
pub const NEVER_FOUND: &str = "No scan can find LEDs, buttons, motors, motor drivers, servos, buzzers or analog sensors: they have no \
    way to say what they are. Neither can it find SPI and serial parts, or I2C parts on other pins or without power.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub appeared: Vec<Port>,
    pub disappeared: Vec<Port>,
}

/// Compares two results of [`crate::serial::ports`]. Another device under the
/// same port name counts as both.
pub fn changes(before: &[Port], after: &[Port]) -> Changes {
    let missing_in = |here: &[Port], from: &[Port]| from.iter().filter(|p| !here.contains(p)).cloned().collect();
    Changes { appeared: missing_in(before, after), disappeared: missing_in(after, before) }
}

const ESPRESSIF: u16 = 0x303A;
const SEEED: u16 = 0x2886;

/// Whether the cable ends in the ESP32 itself instead of a bridge chip.
fn native(port: &Port) -> bool {
    [ESPRESSIF, SEEED].contains(&port.usb.vid)
}

/// What is known without touching the board, one fact per line.
pub fn from_usb(port: &Port) -> Vec<String> {
    let u = &port.usb;
    let mut out = vec![port.description.clone(), format!("USB id {:04X}:{:04X}", u.vid, u.pid)];
    let name = [&u.maker, &u.product].into_iter().flatten().map(String::as_str).collect::<Vec<_>>().join(", ");
    if !name.is_empty() && name != port.description {
        out.push(format!("Calls itself \"{name}\""));
    }
    out.push(match (u.vid, u.pid) {
        (SEEED, 0x0056 | 0x8056) => "A Seeed XIAO ESP32-S3".into(),
        (SEEED, _) => "A Seeed board. Not all of them have an ESP32".into(),
        (ESPRESSIF, 0x1001) => "The chip has built-in USB: an ESP32-S3, C3 or a newer one, not the original ESP32".into(),
        (ESPRESSIF, _) => "The chip or its program provides the USB: an ESP32-S2, S3 or a newer one".into(),
        _ if let Some(b) = port.arduino() => format!("An {}, or a copy that says so", b.name),
        _ if port.likely_esp => "A separate USB chip is on the board. It does not say which ESP32 is behind it, or whether it is an Arduino Nano or a copy of an Uno".into(),
        _ => "Not a USB chip that Solder knows from ESP32 or Arduino boards".into(),
    });
    out
}

/// PlatformIO downloads it with the first upload or build for an ESP32.
fn esptool() -> Result<PathBuf, Missing> {
    let core = std::env::var_os("PLATFORMIO_CORE_DIR").map(PathBuf::from)
        .or_else(|| Some(std::env::home_dir()?.join(".platformio")));
    let name = if cfg!(windows) { "esptool.exe" } else { "esptool" };
    core.map(|c| c.join("packages/tool-esptool").join(name))
        .filter(|p| p.is_file())
        .or_else(|| toolchain::find(&["esptool"], &[]))
        .ok_or(Missing {
            tool: "esptool",
            install: "PlatformIO brings it along: build any PlatformIO project for an ESP32 once, then try again.",
        })
}

/// Runs esptool to its end and returns what it printed.
fn run_esptool(port: &str, args: &[&str]) -> Result<Vec<String>, String> {
    let program = esptool().map_err(|m| format!("{} is not installed. {}", m.tool, m.install))?;
    let args = [&["--port", port, "--baud", "115200"], args].concat().into_iter().map(String::from).collect();
    let (tx, rx) = channel();
    let _running = toolchain::run(vec![Step { program, args }], std::env::temp_dir(), move |e| drop(tx.send(e)));
    let (end, mut lines) = (Instant::now() + Duration::from_secs(60), Vec::new());
    // Leaving early ends esptool, so the port is free for the restart that follows.
    loop {
        if toolchain::interrupted().is_some() {
            return Err(STOPPED.into());
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Line(l)) => lines.push(l),
            Ok(Event::Finished(Some(true))) => return Ok(lines),
            Ok(Event::Finished(_)) => return Err(explain(port, &lines)),
            Err(_) if Instant::now() < end => {}
            Err(_) => return Err("The board did not finish answering within a minute.".into()),
        }
    }
}

const STOPPED: &str = "Stopped. Nothing was erased. If the board does not run its program again, press its reset button.";

/// esptool's reason in plain words. Nothing else it printed is passed on,
/// because that includes the MAC address.
fn explain(port: &str, lines: &[String]) -> String {
    let all = lines.join("\n");
    let has = |words: &[&str]| words.iter().any(|w| all.contains(w));
    if has(&["Permission denied", "PermissionError"]) {
        format!("No permission to open {port}. On Linux, add yourself to the dialout group and log in again.")
    } else if has(&["port is busy", "Resource busy", "could not open port", "Could not open"]) {
        format!("{port} is unplugged or in use by another program, such as a serial monitor. Close that and try again.")
    } else if has(&["Failed to connect", "No serial data received", "Wrong boot mode", "Invalid head of packet"]) {
        "The chip did not answer. Hold the board's BOOT button, try again, and let go when it starts. If that does not help, \
         try another USB cable: some only carry power.".into()
    } else {
        let reason = lines.iter().rev().find_map(|l| l.split_once("fatal error occurred: ")).map(|(_, r)| r);
        format!("Could not talk to the chip: {}", reason.unwrap_or("esptool ended without a reason"))
    }
}

/// The program that holds the port, found without opening it. Not every program
/// locks its port, so opening it as well would mix up both.
pub fn in_use(port: &str) -> Option<String> {
    if !cfg!(unix) {
        return None; // Windows never lets two programs open a port.
    }
    let lsof = toolchain::find(&["lsof"], &["/usr/sbin", "/usr/bin"])?;
    // macOS gives each port two names.
    let other = port.replacen("/dev/cu.", "/dev/tty.", 1);
    let names: &[&str] = if other == port { &[port] } else { &[port, &other] };
    let out = Command::new(lsof).args(["-F", "pc", "--"]).args(names).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fields = text.lines();
    let pid = fields.find_map(|l| l.strip_prefix('p'))?;
    let name = fields.find_map(|l| l.strip_prefix('c')).unwrap_or("another program");
    Some(if pid == std::process::id().to_string() { "Solder".into() } else { name.into() })
}

fn check_free(port: &str) -> Result<(), String> {
    match in_use(port) {
        Some(who) => Err(format!("{port} is in use by {who}. Disconnect it there first, then try again.")),
        None => Ok(()),
    }
}

/// Asks the chip what it is, then starts the board's own sketch again. Takes a
/// few seconds. Only after the user agreed: see [`RESTARTS`].
pub fn read_chip(port: &str) -> Result<ChipInfo, String> {
    check_free(port)?;
    match run_esptool(port, &["flash-id"]) {
        // esptool restarts the board itself.
        Ok(lines) => chip::parse(&lines).ok_or_else(|| "The chip answered, but Solder does not understand what esptool printed.".into()),
        Err(e) => {
            // It may have stopped halfway, with the sketch not running.
            let _ = open(port).map(|mut p| restart(&mut *p));
            Err(e)
        }
    }
}

/// Opens the port without restarting the board: the system switches DTR and RTS
/// on, and on the usual circuit RTS alone means reset, so it has to go first.
fn open(port: &str) -> Result<Box<dyn serialport::SerialPort>, String> {
    let mut p = serialport::new(port, 115_200).timeout(Duration::from_millis(20)).open().map_err(|e| match e.kind() {
        serialport::ErrorKind::Io(ErrorKind::PermissionDenied) => explain(port, &["Permission denied".into()]),
        _ => explain(port, &["Could not open".into()]),
    })?;
    let _ = p.write_request_to_send(false);
    let _ = p.write_data_terminal_ready(false);
    Ok(p)
}

/// Presses the reset button, so to speak.
fn restart(port: &mut dyn serialport::SerialPort) {
    let _ = port.write_request_to_send(true);
    std::thread::sleep(Duration::from_millis(100));
    let _ = port.write_request_to_send(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::Usb;

    pub fn port(name: &str, vid: u16, pid: u16) -> Port {
        Port { name: name.into(), description: "A port".into(), likely_esp: true, usb: Usb { vid, pid, ..Usb::default() } }
    }

    #[test]
    fn plugging_and_swapping_boards_is_noticed() {
        let (a, b) = (port("a", 0x10C4, 0xEA60), port("b", 0x303A, 0x1001));
        assert_eq!(changes(&[], &[]), Changes::default());
        assert_eq!(changes(&[a.clone(), b.clone()], &[b.clone(), a.clone()]), Changes::default(), "order does not matter");
        assert_eq!(changes(std::slice::from_ref(&a), &[a.clone(), b.clone()]), Changes { appeared: vec![b.clone()], disappeared: vec![] });
        assert_eq!(changes(&[a.clone(), b.clone()], &[b.clone()]), Changes { appeared: vec![], disappeared: vec![a.clone()] });
        let swapped = Port { name: "a".into(), ..b };
        assert_eq!(changes(std::slice::from_ref(&a), std::slice::from_ref(&swapped)), Changes { appeared: vec![swapped], disappeared: vec![a] });
    }

    #[test]
    fn usb_facts_do_not_claim_more_than_usb_knows() {
        let text = |vid, pid| from_usb(&port("a", vid, pid)).join("\n");
        assert!(text(0x10C4, 0xEA60).contains("USB id 10C4:EA60") && text(0x10C4, 0xEA60).contains("does not say which"));
        assert!(text(0x303A, 0x1001).contains("not the original ESP32"));
        assert!(text(0x2886, 0x0056).contains("XIAO ESP32-S3"));
        assert!(text(0x2886, 0x802F).contains("Not all of them"), "a XIAO SAMD21");
    }

    #[test]
    fn failures_are_explained_without_the_mac_address() {
        let say = |l: &str| explain("P", &["MAC:                24:6f:28:aa:bb:cc".into(), l.into()]);
        for (line, wants) in [
            ("A fatal error occurred: Could not open P, the port is busy or doesn't exist.", "in use by another program"),
            ("A fatal error occurred: Failed to connect to ESP32: No serial data received.", "BOOT button"),
            ("[Errno 13] could not open port P: [Errno 13] Permission denied: 'P'", "dialout"),
            ("A fatal error occurred: Something new", "Something new"),
            ("Traceback", "without a reason"),
        ] {
            assert!(say(line).contains(wants), "{}", say(line));
            assert!(!say(line).contains("aa:bb"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_open_port_is_noticed_without_opening_it() {
        if toolchain::find(&["lsof"], &["/usr/sbin", "/usr/bin"]).is_none() {
            return eprintln!("skipped: no lsof");
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_str().unwrap();
        assert_eq!(in_use(path).as_deref(), Some("Solder"));
        assert!(read_chip(path).unwrap_err().contains("in use by Solder"));
        let path = file.into_temp_path();
        assert_eq!(in_use(path.to_str().unwrap()), None);
    }
}
