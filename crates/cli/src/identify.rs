//! What a connected board is, and what is on its I2C pins.

use crate::open;
use crate::batch;
use anyhow::{Result, anyhow, bail};
use solder_core::board::Chip;
use solder_core::identify::{self, ChipInfo, NEVER_FOUND, RESTARTS, Scan, WIRING};
use solder_core::pins::{self, Report};
use solder_core::project::Project;
use solder_core::serial::{self, Port};
use std::io::{IsTerminal as _, Write as _};
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct Options {
    /// The board's serial port. Without the options below, it is not touched
    #[arg(long)]
    port: Option<String>,
    /// Ask the chip for its type, features and flash size. Restarts the board, erases nothing
    #[arg(long, requires = "port")]
    chip: bool,
    /// Look for I2C parts too. Restarts the board, erases nothing
    #[arg(long, requires = "port")]
    i2c: bool,
    /// The I2C pins, if they are not the board's usual ones
    #[arg(long, requires_all = ["i2c", "scl"], value_name = "GPIO")]
    sda: Option<u8>,
    #[arg(long, requires_all = ["i2c", "sda"], value_name = "GPIO")]
    scl: Option<u8>,
    /// Show the MAC address as well, which identifies this one board
    #[arg(long, requires = "port")]
    mac: bool,
    /// The project to compare the board with [default: the current folder, if it is one]
    #[arg(long, value_name = "FOLDER")]
    project: Option<PathBuf>,
    /// Do not ask. With --i2c, name the pins too, because the scan pulls them low
    #[arg(short, long)]
    yes: bool,
}

pub fn run(o: Options) -> Result<bool> {
    let ports = serial::ports();
    let Some(name) = &o.port else {
        for p in &ports {
            show_usb(p);
        }
        if ports.is_empty() {
            println!("No USB serial ports found. Some USB cables only carry power.");
        } else {
            println!("The boards were not touched. To ask one what it is: solder-cli identify --port {} --chip", ports[0].name);
        }
        return Ok(true);
    };
    let port = ports.iter().find(|p| p.name == *name);
    match port {
        Some(p) => show_usb(p),
        None => println!("{name}\n  The system does not list it as a USB port"),
    }
    if !(o.chip || o.i2c || o.mac) {
        return Ok(port.is_some());
    }
    ask_board(o, &ports, &mut agreed, &Tools { in_use: identify::in_use, read_chip: identify::read_chip, find_i2c: identify::find_i2c })
}

/// What touches the board, apart so that tests need none.
struct Tools {
    in_use: fn(&str) -> Option<String>,
    read_chip: fn(&str) -> Result<ChipInfo, String>,
    find_i2c: fn(&str, Chip, u8, u8) -> Result<Scan, String>,
}

fn ask_board(o: Options, ports: &[Port], agreed: &mut dyn FnMut(&str) -> Result<bool>, tools: &Tools) -> Result<bool> {
    let name = o.port.as_ref().expect("the options need it");
    let port = ports.iter().find(|p| p.name == *name);
    let given = o.sda.zip(o.scl);
    if o.i2c && o.yes && given.is_none() {
        bail!("--yes agrees before you can see which pins the scan pulls low. Name them, for example: --i2c --sda 21 --scl 22 --yes");
    }
    let project = match o.project {
        Some(folder) => Some(open(folder)?),
        None => open(".".into()).ok(),
    };
    let report = project.as_ref().map(|p| pins::analyze(&p.sources(), p.board));
    if o.i2c && let Some((sda, scl)) = given {
        in_the_way(project.as_ref(), report.as_ref(), sda, scl)?;
    }
    if let Some(who) = (tools.in_use)(name) {
        bail!("{name} is in use by {who}. Disconnect it there first, then try again");
    }
    if !o.yes {
        let scan = match given {
            Some((sda, scl)) if o.i2c => format!("\n{}", about_scan(report.as_ref(), sda, scl)),
            None if o.i2c => "\nOnce the chip is known, Solder names the two pins it would scan and asks again.".into(),
            _ => String::new(),
        };
        if !agreed(&format!("{RESTARTS}{scan}"))? {
            println!("Nothing was done.");
            return Ok(false);
        }
    }

    println!("Asking the chip...");
    let info = batch::finish(|| (tools.read_chip)(name))?;
    show_chip(&info, port);
    if o.mac {
        println!("  MAC address: {}", info.mac.as_ref().map_or("not reported", |m| m.reveal()));
    }
    if let Some(p) = &project {
        for w in identify::disagreements(&info, p) {
            println!("  Warning: {w}");
        }
    }
    if !o.i2c {
        return Ok(true);
    }

    let Some(chip) = info.chip else { bail!("Solder can look for I2C parts on the ESP32, ESP32-S3 and ESP32-C3, not on the {}", info.name) };
    let (sda, scl) = match given {
        Some(pins) => pins,
        None => {
            // The project's board counts only if it is this chip.
            let guess = project.as_ref().map(|p| p.board).filter(|b| b.chip == chip).or_else(|| identify::suggest(&info, port).first().copied());
            let pins = identify::default_pins(chip, guess).map_err(|e| anyhow!("{e} For example: --i2c --sda 5 --scl 6"))?;
            in_the_way(project.as_ref(), report.as_ref(), pins.0, pins.1)?;
            if !agreed(&about_scan(report.as_ref(), pins.0, pins.1))? {
                println!("The pins were not scanned. For others, add for example: --sda 32 --scl 33");
                return Ok(false);
            }
            pins
        }
    };
    println!("\nLooking for I2C parts with SDA on GPIO {sda} and SCL on GPIO {scl}...");
    let scan = batch::finish(|| (tools.find_i2c)(name, chip, sda, scl))?;
    for part in &scan.parts {
        println!("  {}", part.text());
        if let Some(kind) = part.kind {
            println!("        Solder's circuit has this part: {}", kind.spec().name);
        }
    }
    if scan.parts.is_empty() {
        println!("  Nothing answered. Check power, GND, and whether SDA and SCL are swapped or on other pins.");
    }
    println!("\n{NEVER_FOUND}");
    Ok(true)
}

fn show_usb(p: &Port) {
    println!("{}", p.name);
    for l in identify::from_usb(p) {
        println!("  {l}");
    }
}

fn show_chip(info: &ChipInfo, port: Option<&Port>) {
    for l in info.lines() {
        println!("  {l}");
    }
    let boards: Vec<_> = identify::suggest(info, port).iter().map(|b| b.name).collect();
    if !boards.is_empty() {
        println!("  The board could be: {}. The chip does not know its board", boards.join(", "));
    }
}

fn in_the_way(project: Option<&Project>, report: Option<&Report>, sda: u8, scl: u8) -> Result<()> {
    let Some((project, report)) = project.zip(report) else { return Ok(()) };
    match identify::in_the_way(report, sda, scl) {
        Some(why) => bail!("{why} This is about the project in {}", project.root.display()),
        None => Ok(()),
    }
}

/// The pins that will be pulled low, and how sure it is what they are for.
fn about_scan(report: Option<&Report>, sda: u8, scl: u8) -> String {
    let doubt = identify::doubt(report, sda, scl).map(|d| format!("\n{d} Check your wiring first.")).unwrap_or_default();
    format!("The scan will pull GPIO {sda} (SDA) and GPIO {scl} (SCL) low, and restart the board. {WIRING}{doubt}")
}

fn agreed(about: &str) -> Result<bool> {
    println!("\n{about}");
    if !std::io::stdin().is_terminal() {
        bail!("nobody is there to agree. Add --yes if this is fine, and with --i2c also --sda and --scl");
    }
    print!("Go ahead? [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Args, Command};
    use clap::Parser as _;
    use std::cell::RefCell;

    thread_local!(static SCANNED: RefCell<Vec<(u8, u8)>> = const { RefCell::new(Vec::new()) });

    /// Asks a board that is not there. Returns the questions and the pins scanned.
    fn ask(line: &str, code: &str, answers: &[bool]) -> (Result<bool>, Vec<String>, Vec<(u8, u8)>) {
        let dir = tempfile::tempdir().unwrap();
        let board = solder_core::board::by_id("esp32-devkit-v1").unwrap();
        let p = solder_core::project::create(dir.path(), "robot", solder_core::project::Template::Blink, board).unwrap();
        std::fs::write(p.main_file().unwrap(), code).unwrap();
        let args = Args::try_parse_from(format!("solder-cli identify --port P {line}").split_whitespace()).unwrap();
        let Some(Command::Identify(mut o)) = args.command else { panic!() };
        o.project = Some(p.root.clone());
        let tools = Tools {
            in_use: |_| None,
            read_chip: |_| Ok(ChipInfo {
                name: "ESP32-D0WD-V3".into(), chip: Some(Chip::Esp32), revision: None, features: Vec::new(),
                crystal_mhz: None, flash_kb: None, psram_mb: None, mac: None,
            }),
            find_i2c: |_, _, sda, scl| {
                SCANNED.with_borrow_mut(|s| s.push((sda, scl)));
                Ok(Scan { sda, scl, parts: Vec::new() })
            },
        };
        let (mut asked, mut answers) = (Vec::new(), answers.iter());
        let result = ask_board(o, &[], &mut |about| {
            asked.push(about.to_string());
            Ok(*answers.next().expect("one question too many"))
        }, &tools);
        (result, asked, SCANNED.take())
    }

    #[test]
    fn the_pins_of_a_scan_are_named_before_the_user_agrees() {
        let hidden = "#include <Stepper.h>\nStepper motor(200, 21, 22, 23, 19);\nvoid setup() {}\nvoid loop() {}\n";
        let (done, asked, scanned) = ask("--i2c", hidden, &[true, false]);
        assert!(!done.unwrap() && scanned.is_empty(), "the second answer was no");
        assert!(asked[0].contains("restarts the board") && asked[0].contains("asks again"), "{asked:?}");
        for part in ["GPIO 21 (SDA)", "GPIO 22 (SCL)", "low", "could not confirm"] {
            assert!(asked[1].contains(part), "no {part} in {asked:?}");
        }
        let (done, asked, scanned) = ask("--i2c", "#include <Wire.h>\nvoid setup() { Wire.begin(); }\n", &[true, true]);
        assert!(done.unwrap() && scanned == [(21, 22)] && !asked[1].contains("could not confirm"), "{asked:?}");
        // Pins from the command line are in the first question, so one is enough.
        let (done, asked, scanned) = ask("--i2c --sda 32 --scl 33", hidden, &[true]);
        assert!(done.unwrap() && scanned == [(32, 33)] && asked[0].contains("GPIO 32 (SDA)"), "{asked:?}");
        let (done, _, scanned) = ask("--i2c --sda 32 --scl 33", hidden, &[false]);
        assert!(!done.unwrap() && scanned.is_empty());
    }

    #[test]
    fn nobody_agrees_in_advance_to_pins_that_are_not_named() {
        let (done, asked, scanned) = ask("--i2c --yes", "", &[]);
        assert!(done.unwrap_err().to_string().contains("--sda 21 --scl 22") && asked.is_empty() && scanned.is_empty());
        assert_eq!(ask("--i2c --sda 21 --scl 22 --yes", "", &[]).2, [(21, 22)]);
        assert!(ask("--chip --yes", "", &[]).0.unwrap());
    }

    fn accepts(line: &str) -> bool {
        Args::try_parse_from(format!("solder-cli identify {line}").split_whitespace()).is_ok()
    }

    #[test]
    fn a_board_is_only_touched_when_its_port_is_named() {
        assert!(accepts("") && accepts("--port P") && accepts("--port P --chip") && accepts("--port P --i2c --sda 4 --scl 5 --yes"));
        for line in ["--chip", "--i2c", "--mac", "--port P --i2c --sda 4", "--port P --sda 4 --scl 5"] {
            assert!(!accepts(line), "{line}");
        }
    }
}
