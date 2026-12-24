//! Solder in the terminal: an editor for ESP32 projects, and the same checks,
//! builds and simulation as plain commands for scripts.

mod app;
mod batch;
mod view;
#[cfg(test)]
mod tests;

use anyhow::{Context as _, Result, bail};
use clap::{Parser, Subcommand};
use solder_core::board::{self, BOARDS, Board};
use solder_core::project::{self, Project, Template};
use solder_core::serial;
use solder_core::toolchain::Action;
use std::path::PathBuf;
use std::process::ExitCode;

/// Edit, check, build, upload and simulate ESP32 projects in the terminal.
#[derive(Parser)]
#[command(name = "solder-cli", version, args_conflicts_with_subcommands = true)]
struct Args {
    /// Project folder to open in the editor
    folder: Option<PathBuf>,
    /// Serial port, such as /dev/ttyUSB0 or COM3 [default: the first ESP32 found]
    #[arg(long)]
    port: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Create a project from a template
    New {
        /// Folder to create, ending in the project name
        path: PathBuf,
        /// See `solder-cli list`
        #[arg(long, default_value = "blink")]
        template: String,
        /// See `solder-cli list`
        #[arg(long, default_value = "esp32-devkit-v1")]
        board: String,
    },
    /// List templates, boards and connected serial ports
    List,
    /// Report wiring and pin mistakes; fails if there is an error
    Check {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
    /// Compile the project with its own build tool
    Build {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
    /// Compile the project and write it to the board
    Upload {
        #[arg(default_value = ".")]
        folder: PathBuf,
        #[arg(long)]
        port: Option<String>,
    },
    /// Show what the board prints; lines you type are sent to it
    Monitor {
        #[arg(long)]
        port: Option<String>,
        #[arg(long, default_value_t = 115200)]
        baud: u32,
    },
    /// Run the sketch on a simulated ESP32 wired as in circuit.json
    Simulate {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Stop after this many seconds and show how each part ended up
        #[arg(long)]
        seconds: Option<f64>,
    },
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> Result<bool> {
    let Some(command) = args.command else {
        let project = open(args.folder.unwrap_or_else(|| ".".into()))?;
        app::run(project, args.port)?;
        return Ok(true);
    };
    match command {
        Command::New { path, template, board } => create(path, &template, &board),
        Command::List => {
            list();
            Ok(true)
        }
        Command::Check { folder } => batch::check(&open(folder)?),
        Command::Build { folder } => batch::build(&open(folder)?, Action::Build, None),
        Command::Upload { folder, port } => batch::build(&open(folder)?, Action::Upload, Some(find_port(port)?)),
        Command::Monitor { port, baud } => batch::monitor(&find_port(port)?, baud),
        Command::Simulate { folder, seconds } => batch::simulate(&open(folder)?, seconds),
    }
}

/// Opens with a full path, so names and compiler messages resolve.
fn open(folder: PathBuf) -> Result<Project> {
    let root = folder.canonicalize().with_context(|| format!("cannot open {}", folder.display()))?;
    Project::open(&root)
}

fn find_port(chosen: Option<String>) -> Result<String> {
    chosen
        .or_else(|| serial::ports().into_iter().find(|p| p.likely_esp).map(|p| p.name))
        .context("no ESP32 found. Plug one in with a data-capable USB cable, or name its port with --port")
}

fn create(path: PathBuf, template: &str, board: &str) -> Result<bool> {
    let name = path.file_name().and_then(|n| n.to_str()).context("give the new folder a name")?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(".".as_ref());
    let Some(template) = Template::ALL.into_iter().find(|t| t.slug() == template) else {
        bail!("no template called {template}. `solder-cli list` shows them");
    };
    let board: &'static Board = board::by_id(board)
        .with_context(|| format!("no board called {board}. `solder-cli list` shows them"))?;
    let project = project::create(parent, name, template, board)?;
    println!("Created {}. Open it with: solder-cli {}", template.name(), project.root.display());
    Ok(true)
}

fn list() {
    println!("Templates");
    for t in Template::ALL {
        println!("  {:<14} {}", t.slug(), t.description());
    }
    println!("\nBoards");
    for b in BOARDS {
        println!("  {:<22} {}", b.id, b.name);
    }
    println!("\nSerial ports");
    let ports = serial::ports();
    for p in &ports {
        println!("  {:<22} {}{}", p.name, p.description, if p.likely_esp { "  (looks like an ESP32)" } else { "" });
    }
    if ports.is_empty() {
        println!("  none found");
    }
}
