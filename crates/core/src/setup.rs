//! Installs PlatformIO for people who do not use a terminal.

use crate::toolchain::{Missing, Step, find};
use std::path::{Path, PathBuf};
use std::process::Stdio;
#[cfg(test)]
use std::process::Command;

/// The steps that install PlatformIO into its own folder, `~/.platformio/penv`,
/// where Solder and PlatformIO's other tools look for it. Run them only after
/// the user has agreed. Checking for Python takes a moment.
pub fn platformio() -> Result<Vec<Step>, Missing> {
    let home = std::env::home_dir().ok_or(Missing { tool: "A home folder", install: "Set the HOME variable, then start Solder again." })?;
    let python = find(&["python3", "python"], SYSTEM).filter(|p| can_make_venv(p));
    let uv = find(&["uv"], &[".local/bin", ".cargo/bin", "/opt/homebrew/bin", "/usr/local/bin"]);
    steps(&home.join(".platformio/penv"), python, uv)
}

/// Apps started from the desktop get a short PATH, without Homebrew.
const SYSTEM: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];

/// Debian ships Python without the part that makes environments, and macOS has
/// a placeholder that opens an installer instead of running.
fn can_make_venv(python: &Path) -> bool {
    let run = |program: &Path, args: &[&str]| {
        crate::toolchain::command(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if cfg!(target_os = "macos") && python == Path::new("/usr/bin/python3") && !run("/usr/bin/xcode-select".as_ref(), &["-p"]) {
        return false;
    }
    run(python, &["-I", "-c", "import sys, venv, ensurepip; sys.exit(sys.version_info < (3, 8))"])
}

/// Installs into `penv`. The folder holds no working PlatformIO, or Solder
/// would have found it, so what an interrupted install left there is replaced.
fn steps(penv: &Path, python: Option<PathBuf>, uv: Option<PathBuf>) -> Result<Vec<Step>, Missing> {
    let folder = penv.to_string_lossy().into_owned();
    let inside = penv.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    let step = |program: PathBuf, args: &[&str]| Step { program, args: args.iter().map(|a| a.to_string()).collect() };
    if let Some(python) = python {
        return Ok(vec![
            // Without -I, a venv.py or pip.py in the current folder would run instead.
            step(python, &["-I", "-m", "venv", "--clear", &folder]),
            step(inside, &["-I", "-m", "pip", "install", "--disable-pip-version-check", "platformio"]),
        ]);
    }
    if let Some(uv) = uv {
        // `--seed` adds pip, which PlatformIO's ESP32 packages call.
        return Ok(vec![
            step(uv.clone(), &["venv", "--seed", "--allow-existing", &folder]),
            step(uv, &["pip", "install", "--python", &inside.to_string_lossy(), "platformio"]),
        ]);
    }
    Err(Missing {
        tool: "Python 3",
        install: if cfg!(target_os = "macos") {
            "PlatformIO runs on it. Install it with: xcode-select --install"
        } else if cfg!(windows) {
            "PlatformIO runs on it. Get it from python.org and tick \"Add python.exe to PATH\"."
        } else {
            "PlatformIO runs on it. Install it with your package manager, for example: sudo apt install python3-venv"
        },
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::toolchain::{Event, run};
    use std::sync::mpsc;

    fn finish(steps: Vec<Step>, dir: &Path) -> (Option<bool>, Vec<String>) {
        let (tx, rx) = mpsc::channel();
        let _running = run(steps, dir.into(), move |e| drop(tx.send(e)));
        let mut lines = Vec::new();
        for e in rx {
            match e {
                Event::Line(l) => lines.push(l),
                Event::Finished(r) => return (r, lines),
            }
        }
        panic!("no result")
    }

    fn python() -> Option<PathBuf> {
        find(&["python3"], SYSTEM).filter(|p| can_make_venv(p))
    }

    #[test]
    fn python_makes_the_environment_and_replaces_a_broken_one() {
        let Some(python) = python() else { return eprintln!("skipped: no usable python3") };
        let dir = tempfile::tempdir().unwrap();
        let penv = dir.path().join("pen v");
        std::fs::create_dir_all(penv.join("bin")).unwrap();
        std::os::unix::fs::symlink("/nowhere", penv.join("bin/python")).unwrap();
        for planted in ["venv.py", "pip.py", "subprocess.py"] {
            std::fs::write(dir.path().join(planted), "print('planted')\n").unwrap();
        }
        let mut steps = steps(&penv, Some(python), None).unwrap();
        // Everything but the download.
        *steps[1].args.last_mut().unwrap() = "--version".into();
        steps[1].args.retain(|a| a != "install");
        let (ok, lines) = finish(steps, dir.path());
        assert_eq!(ok, Some(true), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("planted")), "{lines:?}");
        assert!(lines.last().unwrap().contains("pen v"), "pip runs from the new environment: {lines:?}");
    }

    #[test]
    fn uv_is_the_second_choice_and_having_neither_is_explained() {
        let s = steps(Path::new("/p"), None, Some("/bin/uv".into())).unwrap();
        assert!(s.iter().all(|s| s.program == Path::new("/bin/uv")));
        assert_eq!(steps(Path::new("/p"), None, None).unwrap_err().tool, "Python 3");
        assert!(!can_make_venv(Path::new("/nowhere/python3")));
    }

    /// Downloads about 30 MB. Run it with `cargo test -- --ignored installs_platformio`.
    #[test]
    #[ignore = "downloads PlatformIO"]
    fn installs_platformio_into_a_temporary_folder() {
        let dir = tempfile::tempdir().unwrap();
        let uv = find(&["uv"], &["/opt/homebrew/bin"]);
        for (python, uv) in [(python(), None), (None, uv)] {
            if python.is_none() && uv.is_none() {
                continue;
            }
            let penv = dir.path().join(if uv.is_some() { "uv" } else { "venv" });
            let (ok, lines) = finish(steps(&penv, python, uv).unwrap(), dir.path());
            assert_eq!(ok, Some(true), "{lines:?}");
            let out = Command::new(penv.join("bin/pio")).arg("--version").env("PLATFORMIO_CORE_DIR", dir.path().join("core")).output().unwrap();
            assert!(String::from_utf8_lossy(&out.stdout).contains("PlatformIO Core"));
        }
    }
}
