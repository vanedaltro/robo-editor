//! `solder-cli instrument`: puts the measuring firmware on a second ESP32.
//!
//! It replaces the program on that board, so the port always comes from the
//! user, and nothing is written before they agreed.

use crate::batch;
use anyhow::{Context as _, Result, bail};
use solder_core::board::{self, Board};
use solder_core::probe::{Event, Install, Instrument, Probe, SAFETY};
use solder_core::serial;
use solder_core::toolchain::Step;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

#[derive(clap::Args)]
pub struct Options {
    /// Keep the firmware in this project's .solder/probe. Outside a project it is built in a temporary folder
    #[arg(default_value = ".")]
    folder: PathBuf,
    /// Model of the second ESP32, see `solder-cli list`
    #[arg(long)]
    board: String,
    /// Port of the second ESP32. Solder never chooses it for you
    #[arg(long)]
    port: String,
    /// Port of your robot board, if it is connected too. Solder then refuses to write to it
    #[arg(long)]
    robot_port: Option<String>,
    /// Do not ask. The program on that board is replaced
    #[arg(long)]
    yes: bool,
}

/// Where a link such as /dev/serial/by-id/... leads, so both names of one port are equal.
fn real(port: &str) -> String {
    std::fs::canonicalize(port).map_or_else(|_| port.into(), |p| p.to_string_lossy().into_owned())
}

/// Readable by this user only, because PlatformIO runs what it finds in a project.
fn private_folder() -> Result<PathBuf> {
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("solder-probe-{}-{now}", std::process::id()));
    let mut make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

pub fn run(o: &Options) -> Result<bool> {
    let Some(board) = board::by_id(&o.board) else {
        bail!("no board called {}. `solder-cli list` shows them", o.board);
    };
    let project = batch::open(&o.folder).ok();
    let (dir, temporary) = match &project {
        Some(p) => (p.root.join(".solder/probe"), false),
        None => (private_folder()?, true),
    };
    let ports: Vec<String> = serial::ports().into_iter().map(|p| p.name).collect();
    let mut out = std::io::stdout();
    writeln!(out, "Serial ports now: {}\n", if ports.is_empty() { "none".into() } else { ports.join(", ") })?;
    let mut flashed = Ok(false);
    let done = install(&dir, board, &o.port, o.robot_port.as_deref(), o.yes, &mut std::io::stdin().lock(), &mut out, |steps, dir| {
        flashed = batch::flash(steps, dir);
        matches!(flashed, Ok(true))
    });
    if temporary {
        let _ = std::fs::remove_dir_all(&dir);
    }
    let done = done?;
    flashed?;
    if !done {
        return Ok(false);
    }
    // Boards with built-in USB leave for a moment after an upload.
    let mut last = Ok(());
    for _ in 0..3 {
        std::thread::sleep(Duration::from_secs(1));
        let (tx, rx) = mpsc::channel();
        let _probe = Probe::open(&o.port, move |e| drop(tx.send(e)));
        match introduced(&rx) {
            Ok(i) => {
                println!("{}", ready(&i, &o.port));
                return Ok(true);
            }
            Err(e) => last = Err(e),
        }
    }
    last.context("The firmware was written, but the board does not answer yet. Press its reset button, then try solder-cli scope")?;
    Ok(false)
}

/// Shows the rules and the question, and runs the steps only after a yes.
#[allow(clippy::too_many_arguments)]
pub fn install(
    dir: &Path,
    board: &'static Board,
    port: &str,
    robot_port: Option<&str>,
    yes: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    run: impl FnOnce(Vec<Step>, &Path) -> bool,
) -> Result<bool> {
    if robot_port.is_some_and(|r| real(r) == real(port)) {
        bail!("{port} is your robot board. Choose the port of the second ESP32, or its program would replace your robot's.");
    }
    let install = Install::new(dir, board, port, robot_port)?;
    for rule in SAFETY {
        writeln!(out, "- {rule}")?;
    }
    writeln!(out, "\n{}\n", install.confirmation())?;
    if !batch::agreed(yes, input, out)? {
        return Ok(false);
    }
    let root = install.project.root.clone();
    match install.confirmed() {
        Ok(steps) => Ok(run(steps, &root)),
        Err(m) => bail!("{} is not installed. {}", m.tool, m.install),
    }
}

/// Waits until the board says that it is an instrument.
pub fn introduced(events: &Receiver<Event>) -> Result<Instrument> {
    loop {
        match events.recv().context("The connection to the probe ended.")? {
            Event::Connected(i) => return Ok(i),
            Event::Outdated { .. } => bail!("The board still has another version of the firmware. Install it again."),
            Event::Lost(why) => bail!(why),
            _ => {}
        }
    }
}

pub fn ready(i: &Instrument, port: &str) -> String {
    let list = |pins: &[u8]| pins.iter().map(|p| format!("GPIO{p}")).collect::<Vec<_>>().join(", ");
    format!(
        "The instrument is ready: {}.\nFor high and low: {}\nFor voltages: {}\nJoin both GND pins, then try: solder-cli scope --port {port} --pins {}",
        i.name(), list(&i.digital), list(&i.analog), i.digital.first().unwrap_or(&0))
}
