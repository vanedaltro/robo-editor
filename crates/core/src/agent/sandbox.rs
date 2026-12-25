//! Keeps what a model may have written away from the user's files.
//!
//! The simulator runs the project's code on this computer, with the user's
//! rights. Compiling it is no different: Rust's macros are programs, and a
//! compiler can be made to read any file. macOS can confine both with
//! `sandbox-exec`: everything is denied, except what is listed here. Elsewhere
//! nothing is confined, and [`WARNING`] says so.

use super::stage::{Stage, packages, put};
use crate::project::Kind;
use crate::sim::Plan;
use crate::toolchain::Step;
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const CONFINES: bool = cfg!(target_os = "macos");

/// For people, before the first run.
pub const WARNING: &str = if CONFINES {
    "The program is compiled and runs on this computer in a sandbox: it cannot read your home folder, change your files or connect to the network. For a Rust project, Cargo first downloads the packages it names."
} else {
    "The program is compiled and runs on this computer with your rights. On this system Solder does not confine it, so only go on if you trust the code, including what the assistant wrote."
};

/// For people, before each real build.
pub const BUILD_WARNING: &str = "This runs the project's own build tool on this computer with your rights, outside any sandbox. \
    The project's settings, scripts and libraries can start any program, read your files and use the network, and the assistant sees the messages. \
    Only go on if you trust everything in the project, including what the assistant wrote.";

/// What a compiler needs of the system. No settings of the user are in there. The file
/// about Xcode says that its licence was accepted, without which it does not compile.
const SYSTEM: &str = "(literal \"/\") (subpath \"/usr\") (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/System\") (subpath \"/Library/Developer\") (subpath \"/Library/Apple\") \
    (subpath \"/Applications\") (subpath \"/opt\") (subpath \"/nix\") (subpath \"/private/var/select\") (literal \"/private/var/db/xcode_select_link\") (literal \"/Library/Preferences/com.apple.dt.Xcode.plist\") (subpath \"/private/etc/ssl\") \
    (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/random\") (literal \"/dev/urandom\") (subpath \"/dev/fd\")";

/// Every profile begins like this. Of the system's figures only those about the
/// computer are open: others tell the environment of processes, with their keys.
const NOTHING: &str = "(version 1)(deny default)(deny process-info*)(allow process-info* (target self))(allow file-read-metadata)\
    (allow sysctl-read (sysctl-name-prefix \"hw.\") (sysctl-name-prefix \"machdep.\") (sysctl-name-prefix \"vm.\") (sysctl-name-prefix \"kern.os\") (sysctl-name-prefix \"kern.max\") \
    (sysctl-name \"kern.version\") (sysctl-name \"kern.argmax\") (sysctl-name \"kern.ngroups\") (sysctl-name \"kern.iossupportversion\") (sysctl-name \"kern.secure_kernel\"))";

/// Text in a sandbox profile.
fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\""))
}

fn subpaths(paths: &[PathBuf]) -> String {
    paths.iter().filter(|p| p.is_absolute()).map(|p| format!("(subpath {})", quoted(p))).collect()
}

/// Folders of the user that hold tools and packages.
struct Places {
    home: PathBuf,
    cargo: PathBuf,
    rustup: PathBuf,
}

impl Places {
    fn find() -> Self {
        let real = |p: PathBuf| p.canonicalize().unwrap_or(p);
        let home = real(std::env::home_dir().unwrap_or_else(|| "/Users".into()));
        let own = |name: &str, usual: &str| real(std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(usual)));
        Self { cargo: own("CARGO_HOME", ".cargo"), rustup: own("RUSTUP_HOME", ".rustup"), home }
    }

    /// The Rust tools, without settings and credentials.
    fn rust(&self) -> Vec<PathBuf> {
        vec![self.cargo.join("bin"), self.rustup.join("toolchains"), self.rustup.join("settings.toml")]
    }

    /// The compiler reads the copy of the project and its own tools, and writes only what it makes.
    fn compiling(&self, stage: &Stage, tool: &Path, rust: Option<&[PathBuf]>, results: &str) -> String {
        let mut read = vec![stage.dir().to_path_buf()];
        // A compiler installed in the home folder needs its own files.
        let own = tool.canonicalize().ok().and_then(|t| Some(t.parent()?.parent()?.to_path_buf()));
        read.extend(own.filter(|d| rust.is_none() && !self.home.starts_with(d)));
        if let Some(packages) = rust {
            read.extend(self.rust());
            read.extend_from_slice(packages);
        }
        format!("{NOTHING}(allow process-fork)(allow process-exec*)(allow signal (target same-sandbox))\
            (allow file-read* {SYSTEM} {})(deny file-read-data (regex #\"^/(usr/local|opt/[^/]+)/(etc|var)/\"))\
            (allow file-write* (subpath {}) {results})(allow file-write-data (literal \"/dev/null\"))", subpaths(&read), quoted(&stage.free()))
    }

    /// Cargo may use the network to download packages, but starts nothing of the project.
    fn downloading(&self, stage: &Stage) -> String {
        let mut write = vec![stage.dir().to_path_buf(), self.cargo.join("registry"), self.cargo.join("git")];
        write.extend([".package-cache", ".package-cache-mutate", ".global-cache", ".global-cache-journal"].iter().map(|f| self.cargo.join(f)));
        let mut read = write.clone();
        read.extend(self.rust());
        read.extend(["config", "config.toml"].iter().map(|f| self.cargo.join(f)));
        read.extend(["SSL_CERT_FILE", "SSL_CERT_DIR"].iter().filter_map(std::env::var_os).filter_map(|p| PathBuf::from(p).canonicalize().ok()));
        // A package can also be named by a place on this computer (file://),
        // so nothing is open but the system and Cargo's own folders.
        format!("(version 1)(allow default)(deny file-write*)(allow file-write* {} (literal \"/dev/null\"))\
            (deny file-read-data)(allow file-read-data {SYSTEM} (subpath \"/private/etc\") (subpath \"/Library\") {})\
            (deny process-exec*)(allow process-exec* {} (subpath \"/opt\") (subpath \"/usr/local\") (literal \"/usr/bin/env\"))",
            subpaths(&write), subpaths(&read), subpaths(&self.rust()))
    }
}

/// The program itself needs next to nothing. It may listen where `WebServer` does.
fn running(program: &Path) -> String {
    format!("{NOTHING}(allow process-exec* (literal {p}))(allow file-read* (literal {p}) (literal \"/\") (subpath \"/usr/lib\") (subpath \"/usr/share\") (subpath \"/System\") \
        (literal \"/dev/null\") (literal \"/dev/random\") (literal \"/dev/urandom\"))(allow file-write-data (literal \"/dev/null\"))\
        (allow system-socket)(allow network-bind network-inbound (local tcp \"localhost:8080\"))", p = quoted(program))
}

/// The step with no more of the environment than it needs, and confined where possible.
fn within(profile: String, step: Step, set: &[(&str, &Path)], pass: &[&str]) -> Step {
    if cfg!(windows) {
        return step;
    }
    let mut args = vec!["-i".to_string()];
    let passed = ["PATH", "LANG", "LC_ALL", "SDKROOT", "DEVELOPER_DIR", "RUSTUP_AUTO_INSTALL", "CARGO_TERM_PROGRESS_WHEN"];
    args.extend(passed.iter().chain(pass).filter_map(|n| Some(format!("{n}={}", std::env::var(n).ok()?))));
    args.extend(set.iter().map(|(n, v)| format!("{n}={}", v.display())));
    if CONFINES {
        args.extend(["/usr/bin/sandbox-exec".into(), "-p".into(), profile]);
    }
    args.push(step.program.to_string_lossy().into_owned());
    args.extend(step.args);
    Step { program: "/usr/bin/env".into(), args }
}

fn after<'a>(args: &'a [String], name: &str) -> Option<&'a String> {
    args.get(args.iter().position(|a| a == name)? + 1)
}

/// One of Cargo's own commands about the packages of the plan, which starts
/// nothing of the project.
fn cargo(plan: &Plan, stage: &Stage, command: &[&str], target: &str) -> Result<Step> {
    let step = plan.steps.first().context("Solder's plan has no steps")?;
    let build = step.args.iter().position(|a| a == "build").context("Solder's plan has no build")?;
    let places = Places::find();
    let mut args = step.args[..build].to_vec();
    args.extend(command.iter().map(|a| a.to_string()));
    for (name, as_) in [("--manifest-path", "--manifest-path"), ("--target", target)] {
        args.extend(after(&step.args, name).into_iter().flat_map(|v| [as_.to_string(), v.clone()]));
    }
    // An empty home: Git's library gives up if it may not read the user's
    // settings. Compiled code cannot write there. That library is also the only
    // way to Git here, since the git program may not start.
    Ok(within(places.downloading(stage), Step { program: step.program.clone(), args },
        &[("HOME", &stage.home()), ("CARGO_HOME", &places.cargo), ("RUSTUP_HOME", &places.rustup), ("TMPDIR", &stage.free()), ("CARGO_NET_GIT_FETCH_WITH_CLI", Path::new("false"))],
        &["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "all_proxy", "no_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR"]))
}

/// What has to happen with network before a Rust project is compiled without:
/// Cargo downloads packages. The second way is for a computer that is offline
/// and has them already.
pub fn downloads(plan: &Plan, stage: &Stage, kind: Kind) -> Result<Vec<Step>> {
    if kind != Kind::Rust {
        return Ok(Vec::new());
    }
    Ok(vec![cargo(plan, stage, &["fetch"], "--target")?, cargo(plan, stage, &["fetch", "--offline"], "--target")?])
}

/// Where the packages lie that this project uses. Cargo keeps those of the
/// user's other projects beside them, and they may be private.
pub fn packages_used(plan: &Plan, stage: &Stage, kind: Kind) -> Result<Vec<PathBuf>> {
    if kind != Kind::Rust || !CONFINES {
        return Ok(Vec::new());
    }
    let step = cargo(plan, stage, &["metadata", "--format-version", "1", "--offline", "--locked"], "--filter-platform")?;
    let out = std::process::Command::new(&step.program).args(&step.args).current_dir(stage.dir()).stdin(std::process::Stdio::null()).output()?;
    if !out.status.success() {
        bail!("Cargo could not list the project's packages. {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let found: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let home = Places::find().cargo;
    let mut used = BTreeSet::new();
    for path in found["packages"].as_array().into_iter().flatten().filter_map(|p| p["manifest_path"].as_str()) {
        let Ok(path) = Path::new(path).strip_prefix(&home) else { continue };
        let names: Vec<_> = path.iter().filter_map(|n| n.to_str()).collect();
        match names[..] {
            ["git", "checkouts", repository, commit, ..] => {
                used.insert(home.join("git/checkouts").join(repository).join(commit));
                used.insert(home.join("git/db").join(repository));
            }
            ["registry", "src", registry, package, ..] => {
                used.insert(home.join("registry/src").join(registry).join(package));
                used.insert(home.join("registry/cache").join(registry).join(format!("{package}.crate")));
                used.insert(home.join("registry/index").join(registry));
            }
            _ => {}
        }
    }
    Ok(used.into_iter().collect())
}

/// The steps that compile, without network and the user's files. `used` are the
/// packages they may read.
pub fn compile(plan: &Plan, stage: &Stage, kind: Kind, used: &[PathBuf]) -> Result<Vec<Step>> {
    let places = Places::find();
    let rust = kind == Kind::Rust;
    if let Some(target) = plan.steps.first().and_then(|s| after(&s.args, "--target-dir")) {
        // Cargo would first make it under another name, where it may not write.
        std::fs::create_dir_all(target)?;
    }
    if rust && !cfg!(windows) {
        // Mirrors decide where packages lie, so those settings are needed.
        let text = ["config.toml", "config"].iter().find_map(|f| std::fs::read_to_string(places.cargo.join(f)).ok()).unwrap_or_default();
        put(&stage.cargo().join("config.toml"), packages(&text, &[]).as_bytes())?;
        #[cfg(unix)]
        for d in ["registry", "git"] {
            let _ = std::os::unix::fs::symlink(places.cargo.join(d), stage.cargo().join(d));
        }
    }
    Ok(plan.steps.iter().cloned().map(|mut s| {
        let mut results = format!("(literal {p}) (subpath {d})", p = quoted(&plan.program), d = quoted(&plan.program.with_extension("dSYM")));
        let mut set = vec![("HOME", stage.free()), ("TMPDIR", stage.free())];
        if CONFINES {
            // The sandbox hides the computer's name, and with it `uname` fails.
            // Apple's compiler then builds for Mac OS X 10.4, without thread_local.
            set.push(("MACOSX_DEPLOYMENT_TARGET", "11.0".into()));
        }
        if !rust {
            // Compiled libraries, which only the compiler writes and Solder at most deletes.
            results += &format!(" (subpath {})", quoted(&plan.dir.join(crate::libraries::OBJECTS)));
        }
        if rust {
            results = after(&s.args, "--target-dir").map(|t| format!("(subpath {})", quoted(Path::new(t)))).unwrap_or_default();
            if let Some(at) = s.args.iter().position(|a| a == "build") {
                s.args.splice(at + 1..at + 1, ["--offline".to_string(), "--locked".to_string()]);
            }
            set.extend([("RUSTUP_HOME", places.rustup.clone())]);
            if !cfg!(windows) {
                set.push(("CARGO_HOME", stage.cargo()));
            }
        }
        let set: Vec<(&str, &Path)> = set.iter().map(|(n, p)| (*n, p.as_path())).collect();
        within(places.compiling(stage, &s.program, rust.then_some(used), &results), s, &set, &[])
    }).collect())
}

/// A script that takes the program's place and becomes it, so that stopping
/// one stops the other. It gets none of the user's environment, where keys live.
pub fn program(program: PathBuf, stage: &Stage) -> Result<PathBuf> {
    if cfg!(windows) {
        return Ok(program);
    }
    let program = program.canonicalize()?;
    let word = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let confined = if CONFINES { format!("/usr/bin/sandbox-exec -p {} ", word(&running(&program))) } else { String::new() };
    let script = stage.dir().join("run");
    // SOLDER_WATCH is Solder's own word to the program: the pins to record.
    put(&script, format!("#!/bin/sh\nexec /usr/bin/env -i PATH=/usr/bin:/bin \"SOLDER_WATCH=$SOLDER_WATCH\" {confined}{}\n", word(&program.to_string_lossy())).as_bytes())?;
    #[cfg(unix)]
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(script)
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests {
    use super::*;
    use std::process::Command;

    fn places(dir: &Path) -> Places {
        let home = dir.join("home");
        Places { cargo: home.join(".cargo"), rustup: home.join(".rustup"), home }
    }

    fn reads(profile: &str, file: &Path) -> bool {
        Command::new("/usr/bin/sandbox-exec").args(["-p", profile, "/bin/cat"]).arg(file).output().unwrap().status.success()
    }

    #[test]
    fn a_compiler_reads_only_the_packages_of_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let places = places(&dir.path().canonicalize().unwrap());
        let stage = Stage::new().unwrap();
        let of = |name: &str| places.cargo.join("git/checkouts").join(name);
        for name in ["mine-1/abc", "private-2/abc"] {
            std::fs::create_dir_all(of(name)).unwrap();
            std::fs::write(of(name).join("lib.rs"), "x").unwrap();
        }
        let profile = places.compiling(&stage, Path::new("/usr/bin/cc"), Some(&[of("mine-1/abc")]), "");
        assert!(reads(&profile, &of("mine-1/abc/lib.rs")));
        assert!(!reads(&profile, &of("private-2/abc/lib.rs")));
    }

    /// `git = "file:///..."` in a manifest would bring any repository into the program.
    #[test]
    fn a_download_reads_nothing_else_on_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let places = places(&root);
        let stage = Stage::new().unwrap();
        std::fs::create_dir_all(places.cargo.join("registry")).unwrap();
        for file in [root.join("private"), places.cargo.join("registry/x"), places.cargo.join("credentials.toml"), stage.code().join("Cargo.toml")] {
            std::fs::write(file, "x").unwrap();
        }
        // The profile lets only Cargo's own tools start, so that rule goes for `cat`.
        let profile = places.downloading(&stage) + "(allow process-exec*)";
        assert!(reads(&profile, &places.cargo.join("registry/x")) && reads(&profile, &stage.code().join("Cargo.toml")));
        assert!(!reads(&profile, &root.join("private")) && !reads(&profile, &places.cargo.join("credentials.toml")));
    }

    /// With a home whose settings may not be read, no package from Git arrives.
    #[test]
    fn a_download_sees_an_empty_home() {
        let stage = Stage::new().unwrap();
        let args = ["run", "stable", "cargo", "--config", "c", "build", "--manifest-path", "m", "--target", "t"].map(String::from).to_vec();
        let plan = Plan { steps: vec![Step { program: "/usr/bin/true".into(), args }], program: "p".into(), dir: "d".into(), notes: Vec::new() };
        for step in downloads(&plan, &stage, Kind::Rust).unwrap() {
            assert!(step.args.contains(&format!("HOME={}", stage.home().display())), "{:?}", step.args);
        }
        assert_eq!(std::fs::read_dir(stage.home()).unwrap().count(), 0);
        let profile = Places::find().compiling(&stage, Path::new("/usr/bin/cc"), Some(&[]), "");
        assert!(!Command::new("/usr/bin/sandbox-exec").args(["-p", &profile, "/usr/bin/touch"]).arg(stage.home().join(".gitconfig")).status().unwrap().success());
    }
}
