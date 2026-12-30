//! State machines as commands: `solder-cli machine`.

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use solder_core::machine::check::{self, Severity};
use solder_core::machine::examples::{self, EXAMPLES};
use solder_core::machine::{self, Language, Machine, draw, files, tidy_name};
use solder_core::project::Project;
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum Command {
    /// Write a state machine to start from, with its code
    New {
        /// Its name, such as Door
        name: String,
        /// Start from an example: traffic-light, button, robot, traffic-chip or encoder-chip
        #[arg(long)]
        example: Option<String>,
        /// Write C and not C++
        #[arg(long)]
        c: bool,
        /// Write a module in SystemVerilog, which is a chip for the circuit
        #[arg(long, conflicts_with = "c")]
        systemverilog: bool,
        /// Where to put it [default: beside the program of the project here]
        #[arg(long)]
        folder: Option<PathBuf>,
    },
    /// Report mistakes in a state machine; fails if there is an error
    Check { file: PathBuf },
    /// Write the code of a state machine beside its file
    Generate { file: PathBuf },
    /// Draw a state machine as an SVG picture
    Draw {
        file: PathBuf,
        /// The picture to write [default: the same name with .svg]
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Explain the file format
    Format,
}

fn read(file: &Path) -> Result<Machine> {
    let text = std::fs::read_to_string(file).map_err(|e| anyhow!("cannot read {}: {e}", file.display()))?;
    Machine::from_text(&text).map_err(|e| anyhow!("{}: {e}", file.display()))
}

/// The project that a folder belongs to decides what the code reads the time with.
fn project(folder: &Path) -> Option<Project> {
    Project::around(if folder.as_os_str().is_empty() { Path::new(".") } else { folder })
}

fn report(m: &Machine) -> bool {
    let found = check::check(m);
    for f in &found {
        let word = match f.severity { Severity::Error => "error", Severity::Warning => "warning", Severity::Hint => "hint" };
        let _ = writeln!(std::io::stderr(), "{word}: {}", f.message);
    }
    check::is_sound(&found)
}

pub fn run(command: Command) -> Result<bool> {
    match command {
        Command::New { name, example, c, systemverilog, folder } => {
            let mut m = match &example {
                None => examples::start(),
                Some(slug) => match EXAMPLES.iter().find(|e| e.slug == slug) {
                    Some(e) => e.build(),
                    None => bail!("no example called {slug}. There are {}", EXAMPLES.iter().map(|e| e.slug).collect::<Vec<_>>().join(", ")),
                },
            };
            m.name = tidy_name(&name);
            if let Some(why) = check::bad_name(&m.name) {
                bail!("{why}");
            }
            if c {
                m.language = Language::C;
            }
            if systemverilog {
                m.language = Language::SystemVerilog;
            }
            let here = project(folder.as_deref().unwrap_or(Path::new(".")));
            let folder = folder.unwrap_or_else(|| here.as_ref().map_or(".".into(), files::folder));
            let path = files::create(&folder, m, files::clock(here.as_ref())).map_err(|e| anyhow!(e))?;
            println!("Created {}", path.display());
            Ok(true)
        }
        Command::Check { file } => {
            let sound = report(&read(&file)?);
            if sound {
                println!("The machine is sound.");
            }
            Ok(sound)
        }
        Command::Generate { file } => {
            let m = read(&file)?;
            if !report(&m) {
                return Ok(false);
            }
            let here = project(file.parent().unwrap_or(Path::new("")));
            for f in files::update(&file, &m, files::clock(here.as_ref())).map_err(|e| anyhow!(e))? {
                println!("Wrote {}", f.display());
            }
            Ok(true)
        }
        Command::Draw { file, output } => {
            let to = output.unwrap_or_else(|| file.with_extension("svg"));
            std::fs::write(&to, draw::svg(&read(&file)?))?;
            println!("Wrote {}", to.display());
            Ok(true)
        }
        Command::Format => {
            print!("{}", machine::FORMAT);
            Ok(true)
        }
    }
}
