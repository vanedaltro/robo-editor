//! What it takes to debug a sketch in the simulator: a debugger for this computer, and a
//! build that it can step through.

use super::Unavailable;
use crate::project::{Kind, Project};
use crate::sim;
use crate::toolchain::{Missing, Step, find};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Stdio;

/// The two debuggers that speak the Debug Adapter Protocol, which editors use too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Lldb,
    Gdb,
}

/// How to start debugging a sketch in the simulator.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The debug build. Run these first and stop if one fails.
    pub build: Vec<Step>,
    /// What the build makes. Give it to [`sim::Simulation::debugged`].
    pub program: PathBuf,
    pub adapter: Step,
    pub dialect: Dialect,
    pub root: PathBuf,
    /// What the user should know before the start.
    pub notes: Vec<String>,
}

/// Works out how to debug `project` in the simulator. It asks the debugger what it can do,
/// so call it away from the UI thread.
pub fn plan(project: &Project) -> Result<Plan, Unavailable> {
    if project.kind == Kind::Rust {
        return Err(Unavailable::Other(
            "Step debugging in the simulator works with Arduino C++ sketches, not yet with Rust programs. Simulate without it and print values with println!.".into()));
    }
    let plan = sim::plan(project).map_err(|e| match e {
        sim::Unavailable::Missing(m) => Unavailable::Missing(m),
        sim::Unavailable::Other(text) => Unavailable::Other(text),
    })?;
    let (adapter, dialect) = adapter().ok_or(Unavailable::Missing(MISSING))?;
    let mut notes = plan.notes;
    notes.extend(permission());
    let (build, program) = for_debugging(plan.steps, &plan.program);
    Ok(Plan { build, program, adapter, dialect, root: plan.dir, notes })
}

const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);
const MISSING: Missing = Missing {
    tool: "A debugger for this computer",
    install: if cfg!(target_os = "macos") {
        "It comes with the Xcode command line tools. If xcode-select --install says that they are there, update them in the System Settings."
    } else if cfg!(windows) {
        "Install MSYS2's mingw-w64 gdb package, version 14 or newer, and put it first on the PATH. The GDB that comes with some compilers does not work for this."
    } else {
        "Install GDB 14 or newer, for example: sudo apt install gdb. On an older system, install LLDB instead: sudo apt install lldb"
    },
};

/// Turns the simulator's build into one to step through: the sketch without optimisation, so
/// that each line is there and each value can be read. The simulator's own code stays as it
/// is and gets no line numbers, so that debuggers step over it.
pub(crate) fn for_debugging(mut steps: Vec<Step>, program: &Path) -> (Vec<Step>, PathBuf) {
    const RUNTIME: &str = ".solder/sim/runtime.cpp";
    const OBJECT: &str = ".solder/sim/runtime-debug.o";
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    let debug = program.with_file_name(format!("{name}-debug{}", std::env::consts::EXE_SUFFIX));
    // Libraries stay as they are: their objects are kept for the usual build too.
    let mut runtime = None;
    for s in steps.iter_mut().filter(|s| s.args.iter().any(|a| a == RUNTIME)) {
        // The flags come first. Some name a folder in the next argument.
        let (mut flags, mut rest) = (Vec::new(), s.args.iter());
        while let Some(a) = rest.next().filter(|a| a.starts_with('-') && *a != "-o") {
            flags.extend((a != "-g").then(|| a.clone()));
            if a == "-isystem" || a == "-idirafter" {
                flags.extend(rest.next().cloned());
            }
        }
        flags.extend(["-c", RUNTIME, "-o", OBJECT].map(String::from));
        runtime = Some(Step { program: s.program.clone(), args: flags });
        for a in &mut s.args {
            if a == RUNTIME {
                *a = OBJECT.into();
            } else if a == "-O1" {
                *a = "-O0".into();
            } else if Path::new(a) == program {
                *a = debug.to_string_lossy().into_owned();
            }
        }
    }
    (runtime.into_iter().chain(steps).collect(), debug)
}

#[cfg(target_os = "macos")]
fn adapter() -> Option<(Step, Dialect)> {
    // Not through xcrun, which opens a window when the tools are missing.
    let mut ask = crate::toolchain::command("xcode-select");
    ask.arg("-p");
    let chosen = crate::toolchain::answer(ask, PATIENCE).map(|o| PathBuf::from(o.trim())).unwrap_or_default();
    let at = ["usr/bin/lldb-dap", "Toolchains/XcodeDefault.xctoolchain/usr/bin/lldb-dap"].map(|p| chosen.join(p));
    let found = at.into_iter().chain(["/Library/Developer/CommandLineTools/usr/bin/lldb-dap".into()]).find(|p| p.is_absolute() && p.is_file());
    found.or_else(|| find(&["lldb-dap"], &[])).map(|p| (Step { program: p, args: Vec::new() }, Dialect::Lldb))
}

#[cfg(not(target_os = "macos"))]
fn adapter() -> Option<(Step, Dialect)> {
    // GDB's side of the protocol is written in Python, which not every GDB has.
    let gdb = find(&["gdb"], &[]).filter(|p| {
        let mut ask = crate::toolchain::command(p);
        ask.args(["-nx", "-batch", "-ex", "python print(gdb.VERSION)"]);
        // Some that come with a compiler for Windows never answer.
        crate::toolchain::answer(ask, PATIENCE).is_some_and(|v| speaks(&v))
    });
    if let Some(program) = gdb {
        return Some((Step { program, args: ["-q", "-nx", "-i", "dap"].map(Into::into).into() }, Dialect::Gdb));
    }
    // Debian puts the version in the name, and older ones have another name.
    let names: Vec<String> = ["lldb-dap".into(), "lldb-vscode".into()].into_iter()
        .chain((14..=30).rev().flat_map(|v| [format!("lldb-dap-{v}"), format!("lldb-vscode-{v}")])).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    // LLVM for Windows brings one that cannot start without a certain version of Python.
    let program = find(&names, &[]).filter(|p| {
        let mut ask = crate::toolchain::command(p);
        ask.arg("--help");
        crate::toolchain::answer(ask, PATIENCE).is_some()
    })?;
    Some((Step { program, args: Vec::new() }, Dialect::Lldb))
}

/// Whether GDB of this version has the Debug Adapter Protocol.
#[cfg(any(not(target_os = "macos"), test))]
fn speaks(version: &str) -> bool {
    version.trim().split('.').next().and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v >= 14)
}

/// Whether macOS lets debuggers work without asking for a password each time.
#[cfg(target_os = "macos")]
pub fn allowed() -> bool {
    let asked = crate::toolchain::command("/usr/sbin/DevToolsSecurity").arg("-status").stdin(Stdio::null()).output();
    asked.is_ok_and(|o| [o.stdout, o.stderr].iter().any(|t| String::from_utf8_lossy(t).contains("enabled")))
}
#[cfg(not(target_os = "macos"))]
pub fn allowed() -> bool {
    true
}

fn permission() -> Option<String> {
    (!allowed()).then(|| "macOS may ask for your password now, before one program may debug another. To allow it for good, run this in a terminal: sudo DevToolsSecurity -enable".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::{Template, create};

    #[test]
    fn only_the_sketch_is_built_for_stepping() {
        let step = Step { program: "c++".into(), args: ["-O1", "-g", "-DX", ".solder/sim/runtime.cpp", "src/main.cpp", "-o", "/p/.solder/sim/sketch"].map(Into::into).into() };
        let (steps, program) = for_debugging(vec![step], Path::new("/p/.solder/sim/sketch"));
        assert_eq!(steps[0].args, ["-O1", "-DX", "-c", ".solder/sim/runtime.cpp", "-o", ".solder/sim/runtime-debug.o"]);
        assert_eq!(steps[1].args[..5], ["-O0", "-g", "-DX", ".solder/sim/runtime-debug.o", "src/main.cpp"]);
        assert_eq!((steps[1].args[6].as_ref(), &*program), (program.to_str().unwrap(), &*Path::new("/p/.solder/sim").join(format!("sketch-debug{}", std::env::consts::EXE_SUFFIX))));
    }

    #[test]
    fn rust_programs_say_what_to_do_instead() {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "p", Template::RustBlink, by_id("esp32-c3-devkitm-1").unwrap()).unwrap();
        assert!(matches!(plan(&p), Err(Unavailable::Other(why)) if why.contains("println!")));
    }

    #[test]
    fn older_versions_of_gdb_are_left_out() {
        assert_eq!(["15.0.50.20240403-git", "16.3", "14.1"].map(speaks), [true; 3]);
        assert_eq!(["13.1", "", "Python scripting is not supported"].map(speaks), [false; 3]);
    }
}
