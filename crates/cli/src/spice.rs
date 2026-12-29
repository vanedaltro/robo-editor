//! Circuits as commands: `solder-cli spice`. Works with drawings (`.schem`) and with SPICE files.

use crate::batch::Interrupted;
use anyhow::{Context as _, Result, bail};
use clap::{Args, Subcommand};
use solder_core::circuit::{Circuit, Kind};
use solder_core::pins::Severity;
use solder_core::schematic::{self, LabelKind, Netlist, Schematic, examples, from_kicad};
use solder_core::spice::measure::Measure;
use solder_core::spice::{self, Analysis, Event, Failure, Job, Permission, Plot, PlotKind, Problem, Simulator, Step, Trust, Vector, expression, parse, text, value};
use solder_core::toolchain::{self, Interrupts};
use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[derive(Subcommand)]
pub enum Command {
    /// Print the SPICE code of a schematic
    Netlist { file: PathBuf },
    /// Report mistakes in a schematic or a SPICE file; fails if there is an error
    Check { file: PathBuf },
    /// Simulate a schematic or a SPICE file and plot the result as text
    Run(Run),
    /// Make a schematic from a SPICE file, or from one of KiCad 6 or later
    Import {
        file: PathBuf,
        /// The schematic to write [default: the same name with .schem]
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Write a schematic for KiCad 8 or later, into a new folder
    Kicad {
        file: PathBuf,
        /// The folder to write [default: the name of the schematic with -kicad]
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Draw the circuit on the breadboard of a project as a schematic
    Breadboard {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// The schematic to write [default: circuit.schem in the project]
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Put a schematic on the breadboard of a project
    Build {
        /// A drawing, or a schematic of KiCad
        file: PathBuf,
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Also when there are parts on the breadboard, which are lost
        #[arg(long)]
        replace: bool,
    },
    /// Write a circuit to start from, or list them
    Example {
        /// Such as rc-low-pass
        name: Option<String>,
        /// The schematic to write [default: its name with .schem]
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

/// Without an analysis here, those in the file run.
#[derive(Args)]
pub struct Run {
    file: PathBuf,
    /// The state at rest
    #[arg(long)]
    op: bool,
    /// Over time: step and end, such as "1u 10m"
    #[arg(long, value_name = "STEP END")]
    tran: Option<String>,
    /// Over frequency, such as "dec 20 10 1meg"
    #[arg(long, value_name = "SPREAD POINTS FROM TO")]
    ac: Option<String>,
    /// Over a source or a part, such as "V1 0 5 0.1"
    #[arg(long, value_name = "SOURCE FROM TO STEP")]
    dc: Option<String>,
    /// Noise, such as "v(out) V1 dec 20 10 1meg"
    #[arg(long, value_name = "OUTPUT SOURCE SPREAD POINTS FROM TO")]
    noise: Option<String>,
    /// Gain and resistances for direct current, such as "v(out) V1"
    #[arg(long, value_name = "OUTPUT SOURCE")]
    tf: Option<String>,
    /// Repeat with other values, such as "R1 1k 10k 1k". Repeat it for more
    #[arg(long, value_name = "WHAT FROM TO STEP")]
    step: Vec<String>,
    /// What to show, such as "v(out)-v(in)" or "db(v(out))". Repeat it for more
    #[arg(short, long, value_name = "EXPRESSION")]
    plot: Vec<String>,
    /// Measure each curve, such as rms or high-corner. "all" for everything. Repeat it for more
    #[arg(short, long, value_name = "NAME")]
    measure: Vec<String>,
    /// Print all points as comma-separated values instead of a plot
    #[arg(long)]
    csv: bool,
    /// Print what the simulator said too, such as the text of $display in Verilog
    #[arg(long)]
    log: bool,
    /// The simulator: ohmic, which is built in, or ngspice [default: ohmic, or your choice in Solder]
    #[arg(long, value_name = "NAME")]
    simulator: Option<String>,
    /// Let the circuit start programs and load compiled models, with ngspice. Only for files you trust
    #[arg(long)]
    allow_programs: bool,
    /// Let the circuit read files outside its folder
    #[arg(long)]
    allow_files: bool,
}

pub fn run(command: Command) -> Result<bool> {
    match command {
        Command::Netlist { file } => {
            let Input::Drawing(s) = read(&file)? else { bail!("{} is SPICE code already", file.display()) };
            write!(std::io::stdout(), "{}", schematic::netlist(&s).text)?;
            Ok(true)
        }
        Command::Check { file } => check(&file),
        Command::Run(options) => simulate(&options),
        Command::Import { file, output } => {
            let i = if from_kicad::is_file(&file) { from_kicad::load(&file)? } else { schematic::import(&code(&file)?) };
            report(&file, &i.problems, None);
            if i.schematic.sheets[0].is_empty() {
                bail!("{} has no parts. A SPICE file has one part on each line, such as R1 in out 1k", file.display());
            }
            save(&i.schematic, &output.unwrap_or_else(|| file.with_extension("schem")))
        }
        Command::Kicad { file, output } => {
            let Input::Drawing(s) = read(&file)? else { bail!("{} is SPICE code. `solder-cli spice import` makes a schematic from it", file.display()) };
            let name = file.file_stem().unwrap_or_default().to_string_lossy();
            let made = match output {
                Some(to) => schematic::kicad::export_to(&s, &name, &to)?,
                None => schematic::kicad::export(&s, &name, file.parent().unwrap_or(Path::new("")))?,
            };
            println!("Created {}", made.display());
            Ok(true)
        }
        Command::Breadboard { folder, output } => {
            let project = crate::batch::open(&folder)?;
            let s = schematic::from_circuit(&Circuit::load(&project.root, project.board)?, project.board);
            if s.sheets[0].is_empty() {
                bail!("nothing is on the breadboard yet");
            }
            save(&s, &output.unwrap_or_else(|| project.root.join("circuit.schem")))
        }
        Command::Build { file, folder, replace } => {
            let drawn = match read(&file)? {
                Input::Drawing(s) => *s,
                Input::Text(code) => schematic::import(&code).schematic,
            };
            let project = crate::batch::open(&folder)?;
            let there = Circuit::load(&project.root, project.board)?;
            if !replace && there.parts.iter().any(|p| p.kind != Kind::Board && p.kind.columns().is_none()) {
                bail!("there are parts on the breadboard of {}. Add --replace to put this in their place", project.name());
            }
            let built = schematic::to_circuit(&drawn, project.board)?;
            for n in &built.notes {
                eprintln!("{n}");
            }
            built.circuit.save(&project.root)?;
            println!("{} parts and {} wires are on the breadboard, in {}", built.parts.len(), built.circuit.wires.len(), project.root.join(Circuit::FILE).display());
            Ok(true)
        }
        Command::Example { name: None, .. } => {
            for e in examples::EXAMPLES {
                println!("  {:<16} {}", e.slug, e.description);
            }
            Ok(true)
        }
        Command::Example { name: Some(name), output } => {
            let e = examples::by_slug(&name).with_context(|| format!("no example called {name}. `solder-cli spice example` lists them"))?;
            save(&(e.build)(), &output.unwrap_or_else(|| format!("{name}.schem").into()))
        }
    }
}

enum Input {
    Drawing(Box<Schematic>),
    Text(String),
}

fn read(file: &Path) -> Result<Input> {
    if from_kicad::is_file(file) {
        let i = from_kicad::load(file)?;
        report(file, &i.problems, None);
        return Ok(Input::Drawing(Box::new(i.schematic)));
    }
    Ok(if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("schem")) { Input::Drawing(Box::new(Schematic::load(file)?)) } else { Input::Text(code(file)?) })
}

/// Old SPICE files are often not in UTF-8. Only comments have such letters.
fn code(file: &Path) -> Result<String> {
    let bytes = std::fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Never writes over a drawing that somebody made.
fn save(s: &Schematic, to: &Path) -> Result<bool> {
    if to.exists() {
        bail!("{} is there already. Name another file with --output", to.display());
    }
    s.save(to)?;
    println!("Created {}", to.display());
    Ok(true)
}

fn say(severity: Severity, place: &str, message: &str) {
    let word = if severity == Severity::Error { "error" } else { "warning" };
    let _ = writeln!(std::io::stderr(), "{word}: {place}{}{message}", if place.is_empty() { "" } else { ": " });
}

/// Prints problems with their line, or with the part if there is a drawing. True without errors.
fn report(file: &Path, problems: &[Problem], drawing: Option<(&Schematic, &Netlist)>) -> bool {
    for p in problems {
        let part = drawing.and_then(|(s, n)| match n.trace(p)? {
            schematic::Target::Part(id) | schematic::Target::Field { part: id, .. } => Some(s.part(id)?.1.name.clone()),
            _ => None,
        });
        let place = match (part, p.line) {
            (Some(part), _) => part,
            (None, Some(l)) if drawing.is_none() => format!("{}:{}", file.display(), l + 1),
            _ => String::new(),
        };
        say(p.severity, &place, &p.message);
        if let Some(d) = &p.detail {
            let _ = writeln!(std::io::stderr(), "    in the simulator's words: {d}");
        }
        match &p.needs {
            Some(Permission::Programs) => eprintln!("    If you trust this file, add --allow-programs"),
            Some(Permission::File(f)) => eprintln!("    To let it read {}, add --allow-files", f.display()),
            None => {}
        }
    }
    problems.iter().all(|p| p.severity != Severity::Error)
}

fn check(file: &Path) -> Result<bool> {
    let good = match read(file)? {
        Input::Text(t) => {
            let problems = parse::check(&t);
            if problems.is_empty() {
                println!("No mistakes found.");
            }
            report(file, &problems, None)
        }
        Input::Drawing(s) => {
            let found = schematic::check(&s);
            for f in &found {
                let mut place = f.at.map(|p| format!("({}, {})", p.x, p.y)).unwrap_or_default();
                if s.sheets.len() > 1 {
                    place = format!("{} {place}", s.sheets[f.sheet].name).trim().into();
                }
                say(f.severity, &place, &f.message);
            }
            if found.is_empty() {
                println!("No mistakes found.");
            }
            found.iter().all(|f| f.severity != Severity::Error)
        }
    };
    Ok(good)
}

fn analyses(o: &Run) -> Result<Vec<Analysis>> {
    let mut out = Vec::new();
    if o.op {
        out.push(Analysis::Op);
    }
    for (name, line) in [("tran", &o.tran), ("ac", &o.ac), ("dc", &o.dc), ("noise", &o.noise), ("tf", &o.tf)] {
        if let Some(line) = line {
            out.push(Analysis::parse(&format!(".{name} {line}")).map_err(anyhow::Error::msg).with_context(|| format!("--{name}"))?);
        }
    }
    Ok(out)
}

fn simulate(o: &Run) -> Result<bool> {
    let measures: Vec<Measure> = if o.measure.iter().any(|m| m == "all") {
        Measure::ALL.to_vec()
    } else {
        let find = |name: &String| {
            let all = || Measure::ALL.iter().map(|m| m.name()).collect::<Vec<_>>().join(", ");
            Measure::ALL.iter().copied().find(|m| m.name().eq_ignore_ascii_case(name)).with_context(|| format!("cannot measure {name}. There are: {}", all()))
        };
        o.measure.iter().map(find).collect::<Result<_>>()?
    };
    let drawing = match read(&o.file)? {
        Input::Drawing(s) => {
            let n = schematic::netlist(&s);
            Ok((s, n))
        }
        Input::Text(t) => Err(t),
    };
    let folder = o.file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(".".as_ref());
    let mut job = Job::new(match &drawing { Ok((_, n)) => n.text.clone(), Err(t) => t.clone() }, folder);
    job.analyses = analyses(o)?;
    job.steps = o.step.iter().map(|s| Step::parse(&format!(".step {s}")).map_err(anyhow::Error::msg).context("--step")).collect::<Result<_>>()?;
    job.trust = Trust { programs: o.allow_programs, files: o.allow_files };

    let simulator = match &o.simulator {
        None => spice::usual(),
        Some(n) => spice::named(n).with_context(|| format!("there is no simulator {n}. There are: {}", spice::all().iter().map(|s| s.name()).collect::<Vec<_>>().join(", ")))?,
    };
    let results = match wait(simulator, job)? {
        Ok(r) => r,
        Err(Failure::Stopped) => return Err(Interrupted("Stopped.".into()).into()),
        Err(Failure::Unavailable(u)) => bail!("{u}"),
    };
    if o.log {
        let _ = write!(std::io::stderr(), "{}", results.log);
    }
    let known = drawing.as_ref().ok().map(|(s, n)| (&**s, n));
    let mut good = report(&o.file, &results.problems, known);
    let mut out = std::io::stdout().lock();
    for (i, p) in results.plots.iter().enumerate() {
        let (curves, more) = match curves(p, &o.plot, known.map(|k| k.0)) {
            Ok(c) => c,
            Err(e) => {
                say(Severity::Error, &p.title, &e);
                good = false;
                continue;
            }
        };
        if o.csv {
            if results.plots.len() > 1 {
                write!(out, "{}# {}\n", if i > 0 { "\n" } else { "" }, title(p))?;
            }
            write!(out, "{}", text::csv(p, &curves))?;
            continue;
        }
        writeln!(out, "{}{}", if i > 0 { "\n" } else { "" }, title(p))?;
        write!(out, "{}", text::plot(p, &curves, width(), 16))?;
        if more > 0 {
            writeln!(out, "{more} more. Choose with --plot, or get all with --csv")?;
        }
        for v in &curves {
            for m in &measures {
                match m.of(p, v) {
                    Some((x, unit)) => writeln!(out, "  {:<14} {:<12} {}", v.name, m.name(), value::show(x, &unit))?,
                    // Another plot can have it.
                    None if o.measure.iter().any(|x| x == "all") || m.of_frequency() != (p.kind == PlotKind::Ac) && results.plots.len() > 1 => {}
                    None => writeln!(out, "  {:<14} {:<12} not on this curve", v.name, m.name())?,
                }
            }
        }
    }
    Ok(good && !results.plots.is_empty())
}

fn title(p: &Plot) -> String {
    let steps: Vec<String> = p.step.iter().map(|(n, v)| format!("{n} = {}", value::format(*v))).collect();
    if steps.is_empty() { p.title.clone() } else { format!("{}, {}", p.title, steps.join(", ")) }
}

fn width() -> usize {
    let terminal = std::io::stdout().is_terminal().then(|| crossterm::terminal::size().ok()).flatten();
    // The numbers beside the plot need some room.
    terminal.map_or(72, |(w, _)| (w as usize).saturating_sub(16).clamp(20, 160))
}

/// The names of the curves that are shown when nobody chose any, and how many were left out.
pub fn usual(p: &Plot, drawing: Option<&Schematic>) -> (Vec<String>, usize) {
    // Nets that somebody named, if there are any, and otherwise all voltages.
    let named = |name: &str| drawing.is_some_and(|s| s.sheets[0].labels.iter().any(|l| l.kind != LabelKind::Power && l.kind != LabelKind::Ground && name.eq_ignore_ascii_case(&format!("v({})", l.text.trim()))));
    let voltage = |v: &&Vector| v.name.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("v("));
    let mut all: Vec<&Vector> = p.vectors.iter().filter(|v| voltage(v) && named(&v.name)).collect();
    if all.is_empty() || p.axis.is_none() {
        // What is inside a part, and its many quantities, would only be in the way.
        all = p.vectors.iter().filter(|v| !v.name.starts_with('@') && !v.name.contains(['#', '.'])).collect();
        if p.axis.is_some() && all.iter().any(voltage) {
            all.retain(voltage);
        }
    }
    let most = if p.axis.is_some() { 4 } else { usize::MAX };
    let more = all.len().saturating_sub(most);
    (all.into_iter().take(most).map(|v| v.name.clone()).collect(), more)
}

/// The curves to show, and how many were left out.
fn curves(p: &Plot, chosen: &[String], drawing: Option<&Schematic>) -> Result<(Vec<Vector>, usize), String> {
    let response = p.kind == PlotKind::Ac;
    if !chosen.is_empty() {
        return Ok((chosen.iter().map(|e| expression::evaluate(p, e)).collect::<Result<_, _>>()?, 0));
    }
    let (names, more) = usual(p, drawing);
    let show = |v: &Vector| if response { expression::evaluate(p, &format!("db({})", v.name)).unwrap_or_else(|_| v.clone()) } else { v.clone() };
    Ok((names.iter().filter_map(|n| p.vectors.iter().find(|v| v.name == *n)).map(show).collect(), more))
}

/// Runs the job, shows how far it is, and ends it on Ctrl+C.
fn wait(simulator: Arc<dyn Simulator>, job: Job) -> Result<Result<spice::Results, Failure>> {
    let _held = Interrupts::catch();
    let (tx, rx) = mpsc::channel();
    let running = spice::start(simulator, job, move |e| drop(tx.send(e)));
    let shows = std::io::stderr().is_terminal();
    let result = loop {
        if toolchain::interrupted().is_some() {
            running.cancel();
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Progress(p)) if shows => eprint!("\r\x1b[K{:3.0} %  {}", p.done * 100., p.what),
            Ok(Event::Finished(r)) => break r,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("The simulation ended without a result. Try again"),
        }
    };
    if shows {
        eprint!("\r\x1b[K");
    }
    Ok(result)
}
