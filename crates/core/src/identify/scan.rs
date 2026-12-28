//! Looks for parts on the I2C pins, with a program that runs from the chip's
//! memory. `identify/bus.h` describes the messages.

use super::parts::{Found, recognise};
use super::{STOPPED, check_free, open, restart, run_esptool};
use crate::board::{BOARDS, Board, Chip};
use crate::pins::{Report, Role};
use crate::toolchain;
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub sda: u8,
    pub scl: u8,
    pub parts: Vec<Found>,
}

/// Whether these pins may be scanned, or why not.
pub fn allowed(chip: Chip, sda: u8, scl: u8) -> Result<(), String> {
    if sda == scl {
        return Err("SDA and SCL are two different pins.".into());
    }
    if !chip.is_esp() {
        return Err(format!("Solder can look for I2C parts on the ESP32, ESP32-S3 and ESP32-C3, not on the {}.", chip.name()));
    }
    let (tx, rx) = chip.uart0();
    for gpio in [sda, scl] {
        let why = if !chip.has_gpio(gpio) {
            format!("does not exist on the {}", chip.name())
        } else if chip.flash(gpio) {
            "is wired to the flash memory".into()
        } else if chip.input_only(gpio) {
            "can only read, and I2C pins must also pull low".into()
        } else if chip.strapping(gpio).is_some() {
            "decides how the chip starts".into()
        } else if [tx, rx].contains(&gpio) {
            "carries the serial connection".into()
        } else if chip.usb().is_some_and(|(m, p)| [m, p].contains(&gpio)) {
            "carries the USB connection".into()
        } else {
            continue;
        };
        return Err(format!("GPIO {gpio} {why}, so Solder does not scan it."));
    }
    Ok(())
}

/// The I2C pins of `board` if it has this chip, or else the chip's usual ones.
pub fn default_pins(chip: Chip, board: Option<&Board>) -> Result<(u8, u8), String> {
    let board = board.filter(|b| b.chip == chip && !b.is_arduino()).or_else(|| BOARDS.iter().find(|b| b.chip == chip));
    let (sda, scl) = board.expect("every chip has a board").default_i2c();
    allowed(chip, sda, scl).map(|()| (sda, scl)).map_err(|e| {
        format!("The usual I2C pins of the {} are {sda} and {scl}. {e} Name the pins your parts are on.", chip.name())
    })
}

/// Why a project's own code speaks against scanning these pins.
pub fn in_the_way(report: &Report, sda: u8, scl: u8) -> Option<String> {
    let other = report.uses.iter().find(|u| [sda, scl].contains(&u.gpio) && !matches!(u.role, Role::I2c | Role::Other))?;
    let name = other.name.as_ref().map(|n| format!(" ({n})")).unwrap_or_default();
    Some(format!("Your code uses GPIO {}{name} as {}, not for I2C, so Solder does not scan it.", other.gpio, other.role.label()))
}

/// What the user should know about these pins before agreeing to a scan. The
/// code can hide what they are for, such as behind a library's constructor, so
/// only pins that it clearly uses for I2C come without a warning.
pub fn doubt(report: Option<&Report>, sda: u8, scl: u8) -> Option<String> {
    let Some(report) = report else { return Some("There is no project here that says what these pins are for.".into()) };
    let i2c = |gpio: u8| {
        let mut uses = report.uses.iter().filter(|u| u.gpio == gpio).peekable();
        uses.peek().is_some() && uses.all(|u| u.role == Role::I2c)
    };
    (!(i2c(sda) && i2c(scl))).then(|| "Solder could not confirm in your code that these pins are for I2C.".into())
}

fn image(chip: Chip) -> &'static [u8] {
    match chip {
        Chip::Esp32 => include_bytes!("../../identify/esp32.bin"),
        Chip::Esp32S3 => include_bytes!("../../identify/esp32s3.bin"),
        Chip::Esp32C3 => include_bytes!("../../identify/esp32c3.bin"),
        // `find_i2c` turns them away.
        _ => &[],
    }
}

/// Finds the parts on these pins, then starts the board's own sketch again.
/// Takes a few seconds. Only after the user agreed: see [`super::RESTARTS`] and
/// [`super::WIRING`].
pub fn find_i2c(port: &str, chip: Chip, sda: u8, scl: u8) -> Result<Scan, String> {
    allowed(chip, sda, scl)?;
    check_free(port)?;
    let file = std::env::temp_dir().join(format!("solder-i2c-{}-{}.bin", chip.slug(), std::process::id()));
    let _ = std::fs::remove_file(&file);
    let written = std::fs::OpenOptions::new().write(true).create_new(true).open(&file)
        .and_then(|mut f| f.write_all(image(chip)));
    let loaded = written.map_err(|e| format!("Cannot write {}: {e}", file.display())).and_then(|()| {
        // The stub that esptool normally uses would sit in the same memory.
        run_esptool(port, &["--chip", chip.slug(), "--no-stub", "load-ram", &file.to_string_lossy()])
    });
    let _ = std::fs::remove_file(&file);
    let mut port = match open(port) {
        Ok(p) => p,
        Err(e) => return Err(format!("{} The board may still be waiting: press its reset button.", loaded.err().unwrap_or(e))),
    };
    let result = loaded.and_then(|_| converse(&mut port, sda, scl, Duration::from_secs(2)));
    restart(&mut *port);
    result
}

fn frame(text: &str) -> String {
    format!("${text}*{:02X}\n", text.bytes().fold(0, |a, b| a ^ b))
}

/// The text of a whole and undamaged message.
fn unframe(line: &str) -> Option<&str> {
    let start = line.rfind('$')?;
    let line = line[start..].trim_end();
    let (text, _) = line[1..].rsplit_once('*')?;
    (frame(text).trim_end() == line).then_some(text)
}

/// Sends a request until one of the wanted answers comes. Asking twice does no
/// harm, and late answers to the first are recognised by their numbers.
fn ask(link: &mut (impl Read + Write), request: &str, wanted: &[&str], patience: Duration) -> Result<Vec<String>, String> {
    let lost = |e: std::io::Error| format!("The connection to the board was lost: {e}");
    let (mut buf, mut line) = ([0; 256], Vec::new());
    for _ in 0..3 {
        link.write_all(frame(request).as_bytes()).and_then(|()| link.flush()).map_err(lost)?;
        let end = Instant::now() + patience;
        while Instant::now() < end {
            if toolchain::interrupted().is_some() {
                return Err(STOPPED.into());
            }
            let n = match link.read(&mut buf) {
                Ok(n) => n,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock) => 0,
                Err(e) => return Err(lost(e)),
            };
            for &b in &buf[..n] {
                if b != b'\n' {
                    line.push(b);
                    continue;
                }
                let text = String::from_utf8_lossy(&std::mem::take(&mut line)).into_owned();
                if let Some(t) = unframe(&text) && wanted.iter().any(|w| t.strip_prefix(w).is_some_and(|r| r.is_empty() || r.starts_with(' '))) {
                    return Ok(t.split(' ').map(String::from).collect());
                }
            }
        }
    }
    Err("The scanner did not answer. The board may have restarted when Solder opened its port. Nothing was erased.".into())
}

fn converse(link: &mut (impl Read + Write), sda: u8, scl: u8, patience: Duration) -> Result<Scan, String> {
    let found = format!("found {sda} {scl}");
    let answer = ask(link, &format!("scan {sda} {scl}"), &[&found, "stuck", "refused"], patience)?;
    if answer[0] == "refused" {
        return Err(format!("The scanner does not use GPIO {sda} and {scl} on this chip."));
    }
    if answer[0] == "stuck" {
        let (line, gpio) = if answer.get(1).is_some_and(|l| l == "scl") { ("SCL", scl) } else { ("SDA", sda) };
        return Err(format!("{line} (GPIO {gpio}) stays low, so nothing can be read. Look for a short to GND, a part without power, or swapped wires."));
    }
    let addresses: Vec<u8> = answer[3..].iter().filter_map(|a| a.parse().ok()).collect();
    if addresses.len() > 40 {
        return Err(format!("{} addresses answered, which no real bus does. SDA and SCL may touch each other, or go to something that is not I2C.", addresses.len()));
    }
    let parts = recognise(&addresses, |address, register| {
        let numbers = format!("{address} {register}");
        let answer = ask(link, &format!("read {numbers}"), &[&format!("value {numbers}"), &format!("silent {numbers}")], patience)?;
        Ok::<_, String>(answer.get(3).and_then(|v| v.parse().ok()))
    })?;
    Ok(Scan { sda, scl, parts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board;
    use crate::pins;
    use std::path::Path;

    const ALL: [Chip; 3] = [Chip::Esp32, Chip::Esp32S3, Chip::Esp32C3];

    #[test]
    fn only_harmless_pins_are_scanned() {
        let free = |c| (0..=60).filter(|g| allowed(c, *g, if *g == 1 { 7 } else if c == Chip::Esp32 { 21 } else { 1 }).is_ok()).collect::<Vec<u8>>();
        // The other pin of each pair is 21, or 1 and 7, which are fine themselves.
        assert_eq!(free(Chip::Esp32), [4, 13, 14, 16, 17, 18, 19, 22, 23, 25, 26, 27, 32, 33]);
        assert_eq!(free(Chip::Esp32C3), [0, 1, 3, 4, 5, 6, 7, 10]);
        assert!(allowed(Chip::Esp32, 21, 21).is_err());
        assert!(allowed(Chip::Esp32, 21, 12).unwrap_err().contains("how the chip starts"));
        assert!(allowed(Chip::Esp32S3, 8, 19).unwrap_err().contains("USB"));
    }

    #[test]
    fn the_pins_come_from_the_board_unless_they_are_risky() {
        assert_eq!(default_pins(Chip::Esp32, None), Ok((21, 22)));
        assert_eq!(default_pins(Chip::Esp32S3, board::by_id("xiao-esp32s3")), Ok((5, 6)));
        assert_eq!(default_pins(Chip::Esp32S3, board::by_id("esp32-devkit-v1")), Ok((8, 9)), "another chip than the project's");
        assert!(default_pins(Chip::Esp32C3, None).unwrap_err().contains("Name the pins"), "8 and 9 decide how a C3 starts");
    }

    #[test]
    fn a_pin_that_the_project_uses_for_a_motor_is_refused() {
        let report = |code: &str| pins::analyze(&[("a.cpp".into(), code.into())], &BOARDS[0]);
        let motor = report("const int MOTOR = 21;\nvoid setup() { pinMode(MOTOR, OUTPUT); }");
        assert!(in_the_way(&motor, 21, 22).unwrap().contains("GPIO 21 (MOTOR) as output"));
        assert_eq!(in_the_way(&motor, 32, 33), None);
        assert_eq!(in_the_way(&report("void setup() { Wire.begin(21, 22); }"), 21, 22), None);
    }

    #[test]
    fn pins_that_the_code_does_not_clearly_use_for_i2c_are_doubtful() {
        let report = |code: &str| pins::analyze(&[("a.cpp".into(), code.into())], &BOARDS[0]);
        for code in [
            "Stepper motor(200, 21, 22, 23, 19);",
            "#define MOTOR_PIN 21\nMyMotor motor(MOTOR_PIN);",
            "int motors[] = {21, 22};\nvoid setup() { for (int p : motors) pinMode(p, OUTPUT); }",
            "void setup() { pinMode(21, mode); Wire.begin(21, 22); }",
            "void setup() { Wire.begin(21, 23); }",
        ] {
            assert!(doubt(Some(&report(code)), 21, 22).unwrap().contains("could not confirm"), "{code}");
        }
        assert!(doubt(None, 21, 22).is_some());
        for code in ["void setup() { Wire.begin(21, 22); }", "void setup() { Wire.begin(); }"] {
            assert_eq!(doubt(Some(&report(code)), 21, 22), None, "{code}");
        }
    }

    #[test]
    fn damaged_messages_are_not_believed() {
        assert_eq!(frame("scan 21 22"), "$scan 21 22*1C\n");
        assert_eq!(unframe("noise$scan 21 22*1C\r"), Some("scan 21 22"));
        for bad in ["$scan 21 23*1C", "$scan 21 22*1", "$scan 21 22", "scan 21 22*1C", "", "$", "$*"] {
            assert_eq!(unframe(bad), None, "{bad}");
        }
    }

    /// `cksum`, which `build.sh` uses.
    fn cksum(data: &[u8]) -> u32 {
        let length = std::iter::successors(Some(data.len()), |n| Some(n >> 8)).take_while(|n| *n > 0).map(|n| n as u8);
        !data.iter().copied().chain(length).fold(0u32, |crc, b| {
            (0..8).fold(crc ^ (b as u32) << 24, |c, _| if c >> 31 == 1 { c << 1 ^ 0x04C1_1DB7 } else { c << 1 })
        })
    }

    #[test]
    fn the_images_were_built_from_the_current_sources() {
        let sources = [include_str!("../../identify/bus.h"), include_str!("../../identify/scanner.cpp")].concat().replace("\r\n", "\n");
        let mark = format!("solder i2c {}\0", cksum(sources.as_bytes()));
        for chip in ALL {
            let image = image(chip);
            assert!(image.windows(mark.len()).any(|w| w == mark.as_bytes()), "run identify/build.sh for the {}", chip.name());
            assert_eq!(image[0], 0xE9);
            // Chip id in the header, then only segments in RAM: flash is mapped elsewhere.
            assert_eq!(image[12], match chip { Chip::Esp32 => 0, Chip::Esp32S3 => 9, _ => 5 });
            let mut at = 24;
            for _ in 0..image[1] {
                let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
                let ram = [0x3FFB_0000, 0x4009_0000, 0x3FCB_0000, 0x4037_8000, 0x3FCA_0000, 0x4038_0000];
                assert!(ram.contains(&word(at)), "{:x}", word(at));
                at += 8 + word(at + 4) as usize;
            }
        }
    }

    /// Loads the image into Espressif's QEMU, started in download mode, such as
    /// `qemu-system-riscv32 -M esp32c3 -global driver=esp32c3.gpio,property=strap_mode,value=0x02
    /// -serial tcp:127.0.0.1:5555,server,nowait` with a flash image. The strap mode is 0x0f for the
    /// ESP32 and 0x07 for the S3. Its pins read low, so there are no parts to find.
    #[test]
    #[ignore = "needs an emulated chip: SOLDER_EMULATOR=esp32c3@127.0.0.1:5555"]
    fn the_image_runs_from_memory_and_refuses_the_same_pins() {
        let emulator = std::env::var("SOLDER_EMULATOR").unwrap();
        let (chip, at) = emulator.split_once('@').unwrap();
        let chip = ALL.into_iter().find(|c| c.slug() == chip).unwrap();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(image(chip)).unwrap();
        let args = ["--chip", chip.slug(), "--before", "no-reset", "--no-stub", "load-ram", file.path().to_str().unwrap()];
        run_esptool(&format!("socket://{at}"), &args).unwrap();
        let mut link = std::net::TcpStream::connect(at).unwrap();
        link.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let other = default_pins(Chip::Esp32, None).unwrap().0;
        let other = if allowed(chip, other, 4).is_ok() { other } else { 1 };
        for gpio in (0..=60).filter(|g| *g != other) {
            let answer = converse(&mut link, gpio, other, Duration::from_secs(2)).unwrap_err();
            let wants = if allowed(chip, gpio, other).is_ok() { "stays low" } else { "does not use" };
            assert!(answer.contains(wants), "GPIO {gpio}: {answer}");
        }
    }

    /// The scanner's own bus and conversation code, compiled for this computer
    /// with simulated wires and parts. See `identify/test/device.cpp`.
    #[cfg(unix)]
    mod firmware {
        use super::*;
        use std::os::fd::AsRawFd;
        use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
        use std::sync::OnceLock;

        struct Device {
            child: Child,
            input: ChildStdin,
            output: ChildStdout,
            seen: Vec<u8>,
        }

        impl Read for Device {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let mut poll = libc::pollfd { fd: self.output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                if unsafe { libc::poll(&mut poll, 1, 20) } == 0 {
                    return Err(ErrorKind::TimedOut.into());
                }
                let n = self.output.read(buf)?;
                self.seen.extend(&buf[..n]);
                Ok(n)
            }
        }
        impl Write for Device {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.input.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.input.flush()
            }
        }
        impl Drop for Device {
            fn drop(&mut self) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }

        /// Scans simulated wires. See `device.cpp` for the options.
        fn scan(options: &str) -> Result<Scan, String> {
            static BUILT: OnceLock<(tempfile::TempDir, std::path::PathBuf)> = OnceLock::new();
            let (_, exe) = BUILT.get_or_init(|| {
                let dir = tempfile::tempdir().unwrap();
                let exe = dir.path().join("device");
                let cc = toolchain::find(&["c++", "g++", "clang++"], &[]).expect("a C++ compiler, which the simulator needs too");
                let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("identify/test/device.cpp");
                let out = Command::new(cc)
                    .args(["-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror", "-fsanitize=undefined,address", "-fno-sanitize-recover=all", "-o"])
                    .arg(&exe).arg(source).output().unwrap();
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
                (dir, exe)
            });
            let mut child = Command::new(exe).args(options.split_whitespace()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let (input, output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
            let mut device = Device { child, input, output, seen: Vec::new() };
            let result = converse(&mut device, 21, 22, Duration::from_secs(20));
            let seen = String::from_utf8_lossy(&device.seen);
            assert!(!seen.contains("WRONG"), "{options}: {seen}");
            result
        }

        fn names(options: &str) -> Vec<(u8, bool, &'static str)> {
            scan(options).unwrap().parts.iter().map(|p| (p.address, p.sure, p.name.unwrap())).collect()
        }

        #[test]
        fn parts_are_found_on_the_wires_and_named() {
            let found = names("104:117=104 118:208=96 60:0=0 41:192=238");
            assert_eq!(found, [
                (0x29, true, "VL53L0X distance sensor"),
                (0x3C, false, "SSD1306 display"),
                (0x68, true, "MPU-6050 motion sensor"),
                (0x76, true, "BME280 temperature, humidity and pressure sensor"),
            ]);
            assert!(names("").is_empty());
        }

        #[test]
        fn the_first_and_last_address_and_every_bit_of_a_register_arrive() {
            assert_eq!(scan("8:0=0 119:208=85").unwrap().parts.iter().map(|p| (p.address, p.sure)).collect::<Vec<_>>(), [(8, false), (0x77, true)]);
        }

        #[test]
        fn a_line_held_low_is_named_instead_of_waiting_for_ever() {
            assert!(scan("short=sda 104:117=104").unwrap_err().starts_with("SDA (GPIO 21) stays low"));
            assert!(scan("short=scl 104:117=104").unwrap_err().starts_with("SCL (GPIO 22) stays low"));
            assert!(scan("slow=100000 104:117=104").unwrap_err().starts_with("SCL"), "a part that never lets the clock go");
        }

        #[test]
        fn a_part_that_was_interrupted_or_takes_its_time_still_answers() {
            for options in ["busy=5", "busy=8", "slow=3", "slow=200"] {
                assert_eq!(names(&format!("{options} 104:117=104")), [(0x68, true, "MPU-6050 motion sensor")], "{options}");
            }
        }

        #[test]
        fn a_part_that_falls_silent_after_the_scan_is_only_a_guess() {
            // 112 addresses are asked first.
            assert_eq!(names("gone=112 104:117=104"), [(0x68, false, "MPU-6050 motion sensor")]);
        }
    }
}
