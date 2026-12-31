//! Solder in the terminal: an editor for ESP32 projects, and the same checks,
//! builds and simulation as plain commands for scripts.

mod actions;
mod ai;
mod app;
mod assistant;
mod batch;
mod canvas;
mod circuit;
mod colours;
mod debug;
mod identify;
mod knobs;
mod instrument;
mod language;
mod live;
mod machine;
mod marks;
mod panel;
mod picker;
mod projects;
mod schematic;
mod reality;
mod robot;
mod scope;
mod spice;
mod screens;
mod search;
mod stepping;
mod terminal;
mod rewind;
mod traces;
mod trial;
mod view;
mod world;
#[cfg(test)]
mod tests;

use anyhow::{Context as _, Result, bail};
use clap::{Parser, Subcommand};
use solder_core::board::{self, BOARDS, Board};
use solder_core::project::{self, Project, Template};
use solder_core::serial;
use solder_core::toolchain::{self, Action};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::ExitCode;

/// Edit, check, build, upload and simulate ESP32 and Arduino projects in the terminal.
#[derive(Parser)]
#[command(name = "solder-cli", version, args_conflicts_with_subcommands = true)]
struct Args {
    /// Project folder to open in the editor
    folder: Option<PathBuf>,
    /// Serial port, such as /dev/ttyUSB0 or COM3 [default: the first board found]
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
    /// Show what can be found out about a connected board
    Identify(identify::Options),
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
        /// Also write the values it prints, such as rpm:120, to this new file, for `compare`
        #[arg(long, value_name = "FILE")]
        record: Option<PathBuf>,
    },
    /// Say how far the simulation is from what the real board printed, in measured.csv
    Compare {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Another recording
        #[arg(long, value_name = "FILE")]
        with: Option<PathBuf>,
        /// Find DC motors that bring the two together
        #[arg(long = "match")]
        matches: bool,
        /// Write these motors into circuit.json
        #[arg(long, requires = "matches")]
        write: bool,
        /// Fail if they are further apart than this many percent
        #[arg(long, value_name = "PERCENT")]
        within: Option<f64>,
    },
    /// List the parts to buy, for the circuit of a project or for a schematic
    Parts {
        /// A project, or a .schem file
        #[arg(default_value = ".")]
        path: PathBuf,
        /// As a table for a spreadsheet
        #[arg(long)]
        csv: bool,
    },
    /// List the steps to build the circuit for real, one part or wire at a time
    Wiring {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Tick off this many more steps
        #[arg(long, value_name = "COUNT", num_args = 0..=1, default_missing_value = "1", conflicts_with = "restart")]
        done: Option<usize>,
        /// Start again with the first step
        #[arg(long)]
        restart: bool,
    },
    /// Run the sketch on a simulated board wired as in circuit.json
    Simulate {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Stop after this many seconds and show how each part ended up
        #[arg(long)]
        seconds: Option<f64>,
        /// Break something: "loose motor3.M+", "cut wire12", "weak battery2 20%", "noisy ultrasonic6", "stuck motor3". Repeat it for more
        #[arg(long = "break", value_name = "WHAT")]
        breaks: Vec<String>,
    },
    /// Show the world the simulated robot drives in, in words; fails if something in it looks wrong
    World {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Make one for the robot of the circuit
        #[arg(long)]
        new: bool,
    },
    /// Show the robot of the robot builder, or build it: wheels=4 line=yes
    Robot {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// What to change, such as wheels=4 rpm=300 looks=yes. Without any, the settings are listed
        settings: Vec<String>,
        /// Build it with the settings as they are
        #[arg(long)]
        build: bool,
    },
    /// Run the tests in tests.json on the simulated robot; fails if one does
    Test {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Only the test with this name. Repeat it for more
        #[arg(long)]
        only: Vec<String>,
        /// Make a first tests.json
        #[arg(long, conflicts_with = "only")]
        new: bool,
    },
    /// Let each wire, sensor and motor fail once, and see which failures the tests in tests.json notice
    WeakSpots {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
    /// Try many settings of the values marked with @tune, and find the best that passes all tests
    Tune {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// What to reach, such as "least average robot.line" [default: the one in tests.json]
        #[arg(long)]
        goal: Option<String>,
        /// How many settings to try
        #[arg(long)]
        tries: Option<usize>,
        /// Only this value. Repeat it for more
        #[arg(long = "value", value_name = "NAME")]
        values: Vec<String>,
        /// Write the best values into the code
        #[arg(long)]
        write: bool,
    },
    /// Run on the board or in the simulation, stop at breakpoints, step and read values
    Debug {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Where to stop, such as src/main.cpp:12. Repeat it for more
        #[arg(short, long = "break", value_name = "FILE:LINE")]
        breaks: Vec<String>,
        /// The debug probe, for chips without a built-in one, such as esp-prog
        #[arg(long)]
        probe: Option<String>,
        /// Debug on a simulated board wired as in circuit.json, without a board. The circuit stops with the code
        #[arg(long, conflicts_with = "probe")]
        simulate: bool,
    },
    /// Show signals and read messages on them, from the simulation or a second ESP32
    Scope(scope::Options),
    /// Turn a second ESP32 into the measuring instrument for `scope`
    Instrument(instrument::Options),
    /// Show the state of the pins, live
    Pins(live::Options),
    /// Check, simulate and convert analog circuits: schematics (.schem) and SPICE files
    #[command(subcommand)]
    Spice(spice::Command),
    /// State machines (.fsm): make one, check it, write its code in C++, C or SystemVerilog, draw it
    #[command(subcommand)]
    Machine(machine::Command),
    /// Install PlatformIO into its own folder, ~/.platformio/penv
    InstallPlatformio,
    #[command(flatten)]
    Ai(ai::Command),
}

/// Nobody reads the output any more, as after `solder-cli list | head -1`.
fn unread(text: &str) -> bool {
    // Windows has its own number for it, because its words are translated.
    text.starts_with("failed printing to std") && (text.contains("Broken pipe") || text.contains("(os error 232)"))
}

/// What a shell reports for a program that a closed pipe ended.
const UNREAD: u8 = 141;

fn main() -> ExitCode {
    let args = Args::parse();
    let ai = matches!(args.command, Some(Command::Ai(_)));
    // Unlike the system's own way to end a program for this, a panic lets
    // everything clean up first, such as a compiler that still runs.
    let words = |p: &dyn std::any::Any| p.downcast_ref::<String>().is_some_and(|t| unread(t));
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| if !words(p.payload()) { usual(p) }));
    let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(args))) {
        Ok(result) => result,
        Err(p) if words(&*p) => return ExitCode::from(UNREAD),
        Err(p) => std::panic::resume_unwind(p),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        // Only Solder's own output: a tool or a server that hung up is worth a message.
        Err(e) if !ai && e.chain().len() == 1 && e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::BrokenPipe) => {
            ExitCode::from(UNREAD)
        }
        Err(e) => {
            use std::io::Write as _;
            let stopped = e.is::<batch::Interrupted>();
            // Without a reader there is still the exit code.
            let _ = writeln!(std::io::stderr(), "{}{e:#}", if stopped { "" } else { "error: " });
            if stopped {
                // As shells count: 130 for Ctrl+C.
                return ExitCode::from(128 + toolchain::interrupted().unwrap_or(2) as u8);
            }
            // Scripts can tell a signal that never came from a mistake.
            if e.is::<scope::NoTrigger>() { ExitCode::from(3) } else { ExitCode::FAILURE }
        }
    }
}

fn run(args: Args) -> Result<bool> {
    let Some(command) = args.command else {
        // First, while there is one thread and nothing has been opened.
        let start = assistant::Start::begin();
        let project = open(args.folder.unwrap_or_else(|| ".".into()))?;
        app::run(project, args.port, start)?;
        return Ok(true);
    };
    match command {
        Command::New { path, template, board } => create(path, &template, &board),
        Command::List => {
            list();
            Ok(true)
        }
        Command::Identify(options) => identify::run(options),
        Command::Check { folder } => batch::check(&open(folder)?),
        Command::Build { folder } => batch::build(&open(folder)?, Action::Build, None),
        Command::Upload { folder, port } => batch::build(&open(folder)?, Action::Upload, Some(find_port(port)?)),
        Command::Monitor { port, baud, record } => batch::monitor(&find_port(port)?, baud, record.as_deref()),
        Command::Compare { folder, with, matches, write, within } => reality::run(&open(folder)?, with, matches, write, within),
        Command::Simulate { folder, seconds, breaks } => batch::simulate(&open(folder)?, seconds, &breaks),
        Command::Debug { folder, breaks, probe, simulate } => debug::run(&open(folder)?, &breaks, probe.as_deref(), simulate),
        Command::Parts { path, csv } => batch::parts(path, csv),
        Command::Wiring { folder, done, restart } => batch::wiring(&open(folder)?, done.unwrap_or(0), restart),
        Command::World { folder, new } => world::run(&open(folder)?, new),
        Command::Robot { folder, settings, build } => robot::run(folder, settings, build, open),
        Command::Test { folder, only, new } => trial::test(&open(folder)?, new, &only),
        Command::WeakSpots { folder } => trial::weak_spots(&open(folder)?),
        Command::Tune { folder, goal, tries, values, write } => trial::tune(&open(folder)?, goal, tries, values, write),
        Command::Machine(c) => machine::run(c),
        Command::Scope(o) => scope::run(&o),
        Command::Instrument(o) => instrument::run(&o),
        Command::Pins(o) => live::run(&o),
        Command::Spice(command) => spice::run(command),
        Command::InstallPlatformio => batch::install_platformio(),
        Command::Ai(command) => ai::run(command),
    }
}

fn open(folder: PathBuf) -> Result<Project> {
    batch::open(&folder)
}

fn find_port(chosen: Option<String>) -> Result<String> {
    chosen
        .or_else(|| serial::ports().into_iter().find(|p| p.is_board()).map(|p| p.name))
        .context("no board found. Plug one in with a data-capable USB cable, or name its port with --port")
}

fn create(path: PathBuf, template: &str, board: &str) -> Result<bool> {
    let name = path.file_name().and_then(|n| n.to_str()).context("give the new folder a name")?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(".".as_ref());
    let Some(template) = Template::ALL.into_iter().find(|t| t.slug() == template) else {
        bail!("no template called {template}. `solder-cli list` shows them");
    };
    let board: &'static Board = board::by_id(board)
        .with_context(|| format!("no board called {board}. `solder-cli list` shows them"))?;
    let board = if board.id == "esp32-devkit-v1" { template.board(board) } else { board };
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
        println!("  {:<22} {}", p.name, p.looks());
    }
    if ports.is_empty() {
        println!("  none found");
    }
}
