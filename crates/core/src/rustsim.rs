//! Builds esp-hal projects for this computer, for the simulator.
//!
//! The project is copied to `.solder/sim/rust/app`, where esp-hal and its
//! companions are replaced by the stand-ins in `sim/rust`. Cargo runs there, so
//! the user's own Cargo.toml, Cargo.lock and target folder never change, and it
//! runs from outside the project, so the settings that select the chip's
//! compiler do not apply. Paths in messages stay as in the project.

use crate::project::{Node, Project, is_source};
use crate::sim::{Plan, Unavailable};
use crate::toolchain::{Missing, Step, find};
use anyhow::{Context, Result};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
use std::sync::LazyLock;
use regex::Regex;
use toml::{Table, Value};

/// Edition 2024 came with this one.
const OLDEST: (u32, u32) = (1, 85);

struct StandIn {
    name: &'static str,
    /// Used when the project does not say which version it wants.
    version: &'static str,
    /// What follows the version in Cargo.toml.
    manifest: &'static str,
    files: &'static [(&'static str, &'static str)],
}

const CHIPS: &str = "esp32 = []\nesp32c2 = []\nesp32c3 = []\nesp32c5 = []\nesp32c6 = []\nesp32c61 = []\nesp32h2 = []\nesp32h4 = []\nesp32p4 = []\nesp32s2 = []\nesp32s3 = []\nesp32s31 = []\n";

const STAND_INS: &[StandIn] = &[
    StandIn {
        name: "solder-runtime",
        version: "0.0.0",
        manifest: "",
        files: &[("lib.rs", include_str!("../sim/rust/runtime.rs"))],
    },
    StandIn {
        name: "esp-hal-procmacros",
        version: "0.0.0",
        manifest: "[lib]\nproc-macro = true\n",
        files: &[("lib.rs", include_str!("../sim/rust/macros.rs"))],
    },
    StandIn {
        name: "esp-hal",
        version: "1.3.0",
        manifest: "[dependencies]\nsolder-runtime = { path = \"../solder-runtime\" }\nesp-hal-procmacros = { path = \"../esp-hal-procmacros\" }\n\
            embedded-hal = \"1\"\nnb = \"1\"\ncritical-section = { version = \"1\", features = [\"std\"] }\n\
            [features]\ndefault = [\"rt\"]\nrt = []\nexception-handler = []\nfloat-save-restore = []\nlog-04 = []\ndefmt = []\nunstable = []\nrequires-unstable = []\n",
        files: &[
            ("lib.rs", include_str!("../sim/rust/hal/lib.rs")),
            ("analog.rs", include_str!("../sim/rust/hal/analog.rs")),
            ("clock.rs", include_str!("../sim/rust/hal/clock.rs")),
            ("delay.rs", include_str!("../sim/rust/hal/delay.rs")),
            ("gpio.rs", include_str!("../sim/rust/hal/gpio.rs")),
            ("interrupt.rs", include_str!("../sim/rust/hal/interrupt.rs")),
            ("ledc.rs", include_str!("../sim/rust/hal/ledc.rs")),
            ("peripherals.rs", include_str!("../sim/rust/hal/peripherals.rs")),
            ("rng.rs", include_str!("../sim/rust/hal/rng.rs")),
            ("system.rs", include_str!("../sim/rust/hal/system.rs")),
            ("time.rs", include_str!("../sim/rust/hal/time.rs")),
            ("uart.rs", include_str!("../sim/rust/hal/uart.rs")),
            ("usb.rs", include_str!("../sim/rust/hal/usb.rs")),
        ],
    },
    StandIn {
        name: "esp-println",
        version: "0.19.0",
        manifest: "[dependencies]\nsolder-runtime = { path = \"../solder-runtime\" }\nlog = { version = \"0.4\", optional = true }\n\
            [features]\ndefault = []\nauto = []\ncolors = []\ncritical-section = []\ntimestamp = []\njtag-serial = []\nuart = []\nno-op = []\n\
            log-04 = [\"dep:log\"]\ndefmt-espflash = []\n",
        files: &[("lib.rs", include_str!("../sim/rust/println.rs"))],
    },
    StandIn {
        name: "esp-backtrace",
        version: "0.21.0",
        manifest: "[features]\ndefault = []\nlog-04 = []\nprintln = []\ndefmt = []\nprint-float-registers = []\ncolors = []\ncustom-halt = []\n\
            custom-pre-backtrace = []\nhalt-cores = []\nsemihosting = []\npanic-handler = []\n",
        files: &[("lib.rs", include_str!("../sim/rust/backtrace.rs"))],
    },
    StandIn {
        name: "esp-bootloader-esp-idf",
        version: "0.7.0",
        manifest: "[features]\ndefault = []\nvalidation = []\nlog-04 = []\n",
        files: &[("lib.rs", include_str!("../sim/rust/bootloader.rs"))],
    },
];

/// Parts of esp-hal that programs often use and the stand-in lacks.
const NOT_SIMULATED: &[&str] = &[
    "aes", "asynch", "dma", "ecc", "efuse", "etm", "hmac", "i2c", "i2s", "lcd_cam", "mcpwm", "parl_io", "pcnt", "psram", "rmt",
    "rsa", "rtc_cntl", "sdm", "sha", "spi", "timer", "touch", "tsens", "twai",
];

pub fn plan(project: &Project) -> Result<Plan, Unavailable> {
    let other = |e: anyhow::Error| Unavailable::Other(format!("Cannot prepare the simulation: {e:#}"));
    let text = std::fs::read_to_string(project.root.join("Cargo.toml"))
        .context("cannot read Cargo.toml")
        .map_err(other)?;
    let manifest: Table = text.parse().map_err(|e| Unavailable::Other(format!("Cargo.toml has a mistake: {e}")))?;
    let lock = std::fs::read_to_string(project.root.join("Cargo.lock")).ok();
    let shadow = Shadow::new(manifest, lock.as_deref(), &project.root).map_err(Unavailable::Other)?;
    let files = files(&project.root, project.tree());
    let program = shadow.program(&files).map_err(Unavailable::Other)?;
    if !cfg!(windows) && find(&["cc", "gcc", "clang"], &[]).is_none() {
        return Err(Unavailable::Missing(Missing {
            tool: "A linker for this computer",
            install: if cfg!(target_os = "macos") {
                "Install it with: xcode-select --install"
            } else {
                "Install it with your package manager, for example: sudo apt install gcc"
            },
        }));
    }
    let oldest = shadow.rust_version().max(OLDEST);
    let compiler = Compiler::find(project, oldest)?;
    prepare(project, &shadow, &files, &program, compiler, lock.as_deref()).map_err(other)
}

// ---- The changed manifest ----

struct Shadow {
    manifest: Table,
    name: String,
    /// The build script holds more than linker settings.
    script: bool,
}

impl Shadow {
    /// `Err` says why this project cannot be simulated.
    fn new(mut m: Table, lock: Option<&str>, root: &Path) -> Result<Self, String> {
        let Some(package) = m.get_mut("package").and_then(Value::as_table_mut) else {
            return Err("This Cargo.toml only groups other projects. Open the folder of the program itself to simulate it.".into());
        };
        let name = package.get("name").and_then(Value::as_str).ok_or("Cargo.toml gives the package no name.")?.to_string();
        let inherits = package.values().any(from_workspace);
        let script = match package.remove("build") {
            Some(Value::Boolean(false)) => None,
            Some(Value::String(path)) => Some(path),
            _ => Some("build.rs".into()),
        };
        let script = script.and_then(|path| std::fs::read_to_string(root.join(path)).ok());
        package.insert("build".into(), false.into());
        for key in ["autotests", "autoexamples", "autobenches"] {
            package.insert(key.into(), false.into());
        }
        for key in ["test", "example", "bench", "dev-dependencies", "build-dependencies"] {
            m.remove(key);
        }
        if !m.contains_key("workspace") {
            if inherits || dependencies(&mut m).iter().any(|d| from_workspace(d.1)) {
                return Err("This project takes settings from a larger Cargo workspace. The simulator needs them in the project's own Cargo.toml.".into());
            }
            // Or Cargo would look for one in the folders above.
            m.insert("workspace".into(), Table::new().into());
        }

        let shared = m.get("workspace").and_then(|w| w.get("dependencies")).cloned();
        let mut wanted: Vec<(&StandIn, String)> = Vec::new();
        let mut unknown = BTreeSet::new();
        for (key, dependency) in dependencies(&mut m) {
            let optional = dependency.get("optional").and_then(Value::as_bool) == Some(true);
            let crate_name = dependency.get("package").and_then(Value::as_str).unwrap_or(&key).to_string();
            let source = if from_workspace(dependency) { shared.as_ref().and_then(|s| s.get(&key)) } else { None };
            let source = source.unwrap_or(dependency);
            let requirement = source.as_str().or_else(|| source.get("version").and_then(Value::as_str)).unwrap_or("*").to_string();
            if let Some(s) = STAND_INS.iter().find(|s| s.name == crate_name) {
                if s.name == "esp-hal" && requirement.trim_start_matches(['^', '=', '~', '>', ' ']).starts_with("0.") {
                    return Err(format!("The simulator knows esp-hal 1.x, and this project uses {requirement}. Update it, or run the project on a real board."));
                }
                if !wanted.iter().any(|w| w.0.name == s.name) {
                    wanted.push((s, version(&requirement, locked(lock, s.name).as_deref(), s.version)));
                }
                if let Some(t) = dependency.as_table_mut() {
                    // A copy from GitHub or a folder gives way to the stand-in too.
                    if ["git", "path"].iter().any(|k| t.remove(*k).is_some()) {
                        ["branch", "tag", "rev"].iter().for_each(|k| drop(t.remove(*k)));
                        t.insert("version".into(), "*".into());
                    }
                }
            } else if !optional && let Some(what) = missing(&crate_name) {
                unknown.insert(format!("{crate_name} ({what})"));
            } else {
                absolute(dependency, root);
            }
        }
        if !unknown.is_empty() {
            let list = unknown.into_iter().collect::<Vec<_>>().join(", ");
            return Err(format!("The simulator has no replacement for {list}. Run this project on a real board."));
        }
        if !wanted.iter().any(|w| w.0.name == "esp-hal") {
            return Err("The simulator runs Rust projects that use esp-hal, and this one does not.".into());
        }

        let profile = m.remove("profile").unwrap_or(Value::Table(Table::new()));
        let mut dev: Table = "opt-level = 1\ndebug = \"line-tables-only\"\n".parse().expect("valid");
        // Like the release build that goes to the board.
        for key in ["overflow-checks", "debug-assertions"] {
            let value = profile.get("release").and_then(|r| r.get(key)).cloned().unwrap_or(false.into());
            dev.insert(key.into(), value);
        }
        m.insert("profile".into(), Table::from_iter([("dev".to_string(), Value::Table(dev))]).into());

        let mut patches = m.remove("patch").and_then(|p| p.get("crates-io").and_then(Value::as_table).cloned()).unwrap_or_default();
        patches.iter_mut().for_each(|(_, p)| absolute(p, root));
        for (s, version) in wanted {
            // The version travels with the path until the stand-in is written.
            let entry = [("path".to_string(), format!("../{}", s.name).into()), ("version".to_string(), version.into())];
            patches.insert(s.name.into(), Table::from_iter(entry).into());
        }
        m.insert("patch".into(), Table::from_iter([("crates-io".to_string(), Value::Table(patches))]).into());
        let script = script.is_some_and(|s| ["OUT_DIR", "rustc-env", "rustc-cfg"].iter().any(|w| crate::source::mask(&s).contains(w) || s.contains(&format!("cargo:{w}")) || s.contains(&format!("cargo::{w}"))));
        Ok(Self { manifest: m, name, script })
    }

    fn rust_version(&self) -> (u32, u32) {
        let package = &self.manifest["package"];
        package.get("rust-version").and_then(Value::as_str).and_then(release).unwrap_or(OLDEST)
    }

    /// The program to build, as Cargo would find them.
    fn program(&self, files: &[PathBuf]) -> Result<String, String> {
        let mut names: Vec<String> = Vec::new();
        let listed = self.manifest.get("bin").and_then(Value::as_array).into_iter().flatten();
        names.extend(listed.filter_map(|b| Some(b.get("name")?.as_str()?.to_string())));
        let paths: Vec<&str> = self.manifest.get("bin").and_then(Value::as_array).into_iter().flatten().filter_map(|b| b.get("path")?.as_str()).collect();
        let auto = self.manifest["package"].get("autobins").and_then(Value::as_bool) != Some(false);
        for f in files.iter().filter(|_| auto) {
            let f = f.to_string_lossy().replace('\\', "/");
            if paths.iter().any(|p| p.trim_start_matches("./") == f) {
                continue;
            }
            let name = match f.strip_prefix("src/bin/") {
                _ if f == "src/main.rs" => self.name.clone(),
                Some(rest) => match rest.split_once('/') {
                    Some((folder, "main.rs")) => folder.into(),
                    Some(_) => continue,
                    None => rest.trim_end_matches(".rs").into(),
                },
                None => continue,
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let default = self.manifest["package"].get("default-run").and_then(Value::as_str).unwrap_or(&self.name);
        match &names[..] {
            [] => Err("This Rust project is a library. The simulator needs a program: a src/main.rs with #[main].".into()),
            [one] => Ok(one.clone()),
            many if many.iter().any(|n| n == default) => Ok(default.into()),
            many => Err(format!("This project has several programs: {}. Choose one with default-run in Cargo.toml.", many.join(", "))),
        }
    }
}

fn from_workspace(value: &Value) -> bool {
    value.get("workspace").and_then(Value::as_bool) == Some(true)
}

/// Every dependency that is built into the program.
fn dependencies(m: &mut Table) -> Vec<(String, &mut Value)> {
    let mut out = Vec::new();
    for (key, value) in m.iter_mut() {
        match key.as_str() {
            "dependencies" => out.extend(value.as_table_mut().into_iter().flatten().map(|(k, v)| (k.clone(), v))),
            "target" => {
                for target in value.as_table_mut().into_iter().flatten().filter_map(|(_, t)| t.as_table_mut()) {
                    ["build-dependencies", "dev-dependencies"].iter().for_each(|k| drop(target.remove(*k)));
                    let listed = target.get_mut("dependencies").and_then(Value::as_table_mut);
                    out.extend(listed.into_iter().flatten().map(|(k, v)| (k.clone(), v)));
                }
            }
            "workspace" => {
                let listed = value.get_mut("dependencies").and_then(Value::as_table_mut);
                out.extend(listed.into_iter().flatten().map(|(k, v)| (k.clone(), v)));
            }
            _ => {}
        }
    }
    out
}

/// What a crate would need from the chip, if the simulator cannot give it.
fn missing(name: &str) -> Option<&'static str> {
    let name = name.replace('_', "-");
    Some(match name.as_str() {
        "esp-idf-hal" | "esp-idf-svc" | "esp-idf-sys" => "ESP-IDF",
        "esp-radio" | "esp-wifi" | "esp-now" | "esp-wifi-sys" => "WiFi and Bluetooth",
        "esp-alloc" => "the heap of the chip",
        "embassy-executor" | "embassy-time" | "esp-rtos" | "esp-hal-embassy" => "async programs",
        "defmt" | "defmt-rtt" => "defmt messages",
        _ if name.starts_with("esp-") || name.starts_with("esp32") => "parts of the chip",
        _ => return None,
    })
}

/// Folders outside the project are not copied, so their paths must stay valid.
fn absolute(dependency: &mut Value, root: &Path) {
    if let Some(Value::String(path)) = dependency.get_mut("path")
        && Path::new(path.as_str()).components().next() == Some(std::path::Component::ParentDir)
    {
        *path = root.join(path.as_str()).to_string_lossy().into_owned();
    }
}

fn numbers(version: &str) -> [u64; 3] {
    let mut parts = version.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0));
    std::array::from_fn(|_| parts.next().unwrap_or(0))
}

/// A version for the stand-in that satisfies what the project asks for, and
/// other crates too if they agreed on one in Cargo.lock.
fn version(requirement: &str, locked: Option<&str>, fallback: &str) -> String {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(\.\d+){0,2}(-[0-9A-Za-z.-]+)?").unwrap());
    let Some(found) = NUMBER.find(requirement).map(|m| m.as_str()) else {
        return locked.unwrap_or(fallback).into();
    };
    let (core, pre) = found.split_once('-').map_or((found, String::new()), |(c, p)| (c, format!("-{p}")));
    let [a, b, c] = numbers(core);
    let least = format!("{a}.{b}.{c}{pre}");
    let compatible = |l: &&str| {
        let l = numbers(l);
        l[0] == a && (a > 0 || l[1] == b) && l >= [a, b, c]
    };
    match locked.filter(compatible) {
        Some(l) if !requirement.trim_start().starts_with(['=', '~']) => l.into(),
        _ => least,
    }
}

fn locked(lock: Option<&str>, name: &str) -> Option<String> {
    let lock: Table = lock?.parse().ok()?;
    let packages = lock.get("package")?.as_array()?;
    let package = packages.iter().find(|p| p.get("name").and_then(Value::as_str) == Some(name))?;
    Some(package.get("version")?.as_str()?.to_string())
}

// ---- The compiler ----

/// The `1.88` in `rustc 1.88.0`.
fn release(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split(['.', '-']);
    Some((parts.next()?.trim().parse().ok()?, parts.next()?.trim().parse().ok()?))
}

struct Compiler {
    program: PathBuf,
    /// What precedes Cargo's own arguments.
    before: Vec<String>,
    host: String,
}

impl Compiler {
    /// An installed toolchain for this computer. The project may name one that is
    /// not installed, such as `esp`, and nothing is ever installed here.
    fn find(project: &Project, oldest: (u32, u32)) -> Result<Self, Unavailable> {
        let cargo = find(&["cargo"], &[".cargo/bin"])
            .ok_or(Unavailable::Missing(Missing { tool: "Rust", install: "Install it from rustup.rs" }))?;
        let ask = |program: &Path, args: &[&str]| -> Option<String> {
            // Not in the project: rustup would act on its rust-toolchain.toml.
            let out = crate::toolchain::command(program).args(args).env("RUSTUP_AUTO_INSTALL", "0").current_dir(outside()).output().ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let about = |text: &str| -> Option<((u32, u32), String)> {
            let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).map(str::trim);
            Some((release(field("release:")?)?, field("host:")?.to_string()))
        };
        let mut seen = Vec::new();
        if let Some(on_path) = find(&["rustup"], &[".cargo/bin"]) {
            let rustup = unwrapped(on_path.clone());
            let list = ask(&rustup, &["toolchain", "list"]).unwrap_or_default();
            for name in preferred(&list, wanted_channel(&project.root).as_deref()) {
                let Some((found, host)) = ask(&rustup, &["run", &name, "rustc", "-vV"]).as_deref().and_then(about) else { continue };
                if found >= oldest {
                    let mut before = vec!["run".into(), name.clone(), "cargo".into()];
                    // There Cargo would find a script for the compiler too.
                    if rustup != on_path && let Some(rustc) = ask(&rustup, &["which", "--toolchain", &name, "rustc"]) {
                        before.extend(["--config".into(), format!("build.rustc='{}'", rustc.trim())]);
                    }
                    return Ok(Self { program: rustup, before, host });
                }
                seen.push(format!("{name} is {}.{}", found.0, found.1));
            }
        } else if let Some((found, host)) = find(&["rustc"], &[".cargo/bin"]).and_then(|r| about(&ask(&r, &["-vV"])?)) {
            if found >= oldest {
                return Ok(Self { program: cargo, before: Vec::new(), host });
            }
            seen.push(format!("the installed one is {}.{}", found.0, found.1));
        }
        let seen = if seen.is_empty() { "None was found".into() } else { format!("Here, {}", seen.join(", ")) };
        Err(Unavailable::Other(format!(
            "To simulate, this project needs a normal Rust toolchain for this computer, version {}.{} or newer. {seen}. \
             Install one with: rustup toolchain install stable",
            oldest.0, oldest.1
        )))
    }
}

/// Homebrew's `rustup` is a script around the real one. An assistant's sandbox starts no
/// shell, so it could not run that.
fn unwrapped(rustup: PathBuf) -> PathBuf {
    let real = rustup.canonicalize().ok().and_then(|p| Some(p.parent()?.parent()?.join("libexec/bin/rustup")));
    real.filter(|p| p.is_file()).unwrap_or(rustup)
}

/// A folder without Cargo or rustup settings of its own.
fn outside() -> PathBuf {
    std::env::home_dir().filter(|h| h.is_dir()).unwrap_or_else(std::env::temp_dir)
}

/// The channel the project asks for in its toolchain file.
fn wanted_channel(root: &Path) -> Option<String> {
    let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();
    let text = read("rust-toolchain.toml").or_else(|| read("rust-toolchain"))?;
    match text.parse::<Table>() {
        Ok(t) => Some(t.get("toolchain")?.get("channel")?.as_str()?.to_string()),
        Err(_) => Some(text.trim().to_string()),
    }
}

/// Installed toolchains in the order to try them: the project's own, the
/// default, stable, the rest, and Espressif's last.
fn preferred(list: &str, wanted: Option<&str>) -> Vec<String> {
    let mut all: Vec<(u8, String)> = list
        .lines()
        .filter_map(|l| {
            let name = l.split_whitespace().next()?;
            let is = |channel: &str| name == channel || name.strip_prefix(channel).is_some_and(|rest| rest.starts_with('-') && !rest.starts_with("-20"));
            let rank = match () {
                _ if is("esp") => 4,
                _ if wanted.is_some_and(is) => 0,
                _ if l.contains("default") => 1,
                _ if is("stable") => 2,
                _ => 3,
            };
            Some((rank, name.to_string()))
        })
        .collect();
    all.sort_by_key(|(rank, _)| *rank);
    all.into_iter().map(|(_, name)| name).collect()
}

// ---- The copy ----

/// The project's files, relative to its root.
fn files(root: &Path, nodes: Vec<Node>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for n in nodes {
        let relative = n.path.strip_prefix(root).unwrap_or(&n.path);
        if n.is_dir {
            if relative != Path::new(".cargo") {
                out.extend(files(root, n.children));
            }
        } else if !["Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml"].iter().any(|f| relative == Path::new(f)) {
            out.push(relative.to_path_buf());
        }
    }
    out
}

fn prepare(project: &Project, shadow: &Shadow, files: &[PathBuf], program: &str, compiler: Compiler, lock: Option<&str>) -> Result<Plan> {
    let base = project.root.join(".solder/sim/rust");
    let (app, target) = (base.join("app"), base.join("target"));
    std::fs::create_dir_all(&app)?;
    std::fs::write(project.root.join(".solder/.gitignore"), "*\n")?;

    let mut manifest = shadow.manifest.clone();
    let patches = manifest["patch"]["crates-io"].as_table_mut().context("no patches")?;
    for s in STAND_INS {
        let asked = patches.get_mut(s.name).and_then(Value::as_table_mut).and_then(|t| t.remove("version"));
        let version = asked.as_ref().and_then(Value::as_str).unwrap_or(s.version);
        let text = format!(
            "[package]\nname = \"{}\"\nversion = \"{version}\"\nedition = \"2024\"\npublish = false\n\n{}{}",
            s.name,
            s.manifest,
            if s.manifest.contains("[features]") { CHIPS } else { "" }
        );
        write(&base.join(s.name).join("Cargo.toml"), text.as_bytes())?;
        for (name, text) in s.files {
            write(&base.join(s.name).join("src").join(name), text.as_bytes())?;
        }
    }

    let mut notes = vec![
        "Simulating with Solder's own version of esp-hal. It has GPIO and its interrupts, delays, time, PWM (LEDC), ADC, UART and USB serial. \
         Code that uses other parts of esp-hal does not compile here."
            .to_string(),
    ];
    if !target.is_dir() {
        notes.push("The first simulation downloads and compiles a few crates, so it needs the internet and takes longer. You can cancel it.".into());
    }
    if shadow.script {
        notes.push("build.rs is not run in the simulator, so what it generates is missing.".into());
    }
    let mut kept: HashSet<PathBuf> = ["Cargo.toml", "Cargo.lock"].iter().map(|f| app.join(f)).collect();
    for f in files {
        let from = project.root.join(f);
        let Ok(mut bytes) = std::fs::read(&from) else { continue };
        if f.extension().is_some_and(|e| e == "rs")
            && is_source(f)
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            notes.extend(unsupported(text).into_iter().map(|(line, module)| {
                format!("{}:{line} uses esp_hal::{module}, which the simulator does not have.", f.display())
            }));
            if let Some(changed) = without_panic_handler(text) {
                notes.push(format!("The panic handler in {} is replaced by one that shows the message and stops.", f.display()));
                bytes = changed.into_bytes();
            }
        }
        write(&app.join(f), &bytes)?;
        kept.insert(app.join(f));
    }
    prune(&app, &kept)?;
    write(&app.join("Cargo.toml"), toml::to_string(&manifest)?.as_bytes())?;

    // Start from the user's versions, again whenever those change.
    let seed = base.join("Cargo.lock.from-project");
    if let Some(lock) = lock
        && std::fs::read_to_string(&seed).ok().as_deref() != Some(lock)
    {
        std::fs::write(app.join("Cargo.lock"), lock)?;
        std::fs::write(&seed, lock)?;
    }
    let config = base.join("config.toml");
    write(&config, settings(&project.root).as_bytes())?;

    let text = |p: &Path| p.to_string_lossy().into_owned();
    let mut args = compiler.before;
    for a in ["--config", &text(&config), "build", "--manifest-path", &text(&app.join("Cargo.toml")), "--target-dir", &text(&target),
        "--target", &compiler.host, "--bin", program, "--message-format", "short"] {
        args.push(a.into());
    }
    let file = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    Ok(Plan {
        steps: vec![Step { program: compiler.program, args }],
        program: target.join(&compiler.host).join("debug").join(file),
        dir: outside(),
        notes,
    })
}

/// The part of `.cargo/config.toml` that is not about the chip.
fn settings(root: &Path) -> String {
    let read = |name: &str| std::fs::read_to_string(root.join(".cargo").join(name)).ok();
    let mut t: Table = read("config.toml").or_else(|| read("config")).and_then(|s| s.parse().ok()).unwrap_or_default();
    t.retain(|k, _| matches!(k, "env" | "http" | "net" | "registries" | "registry" | "source"));
    for (_, v) in t.get_mut("env").and_then(Value::as_table_mut).into_iter().flatten() {
        if let Some(v) = v.as_table_mut()
            && v.remove("relative") == Some(true.into())
            && let Some(Value::String(path)) = v.get_mut("value")
        {
            *path = root.join(path.as_str()).to_string_lossy().into_owned();
        }
    }
    toml::to_string(&t).unwrap_or_default()
}

/// Keeps the time of unchanged files, so Cargo builds only what changed.
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    std::fs::write(path, bytes).with_context(|| path.display().to_string())
}

/// Removes copies of files that the project no longer has.
fn prune(dir: &Path, kept: &HashSet<PathBuf>) -> Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        let path = e.path();
        if e.file_type()?.is_dir() {
            prune(&path, kept)?;
        } else if !kept.contains(&path) {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// The program's own handler would clash with the one that reports to Solder.
/// Line numbers stay.
fn without_panic_handler(text: &str) -> Option<String> {
    static HANDLER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#\s*\[\s*panic_handler\s*\]").unwrap());
    let masked = crate::source::mask(text);
    let found = HANDLER.find(&masked)?;
    let lines = "\n".repeat(found.as_str().matches('\n').count());
    Some(format!("{}#[allow(dead_code)]{lines}{}", &text[..found.start()], &text[found.end()..]))
}

/// Uses of esp-hal modules that do not exist here, with their line.
fn unsupported(text: &str) -> Vec<(usize, &'static str)> {
    static PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\besp_hal\s*::\s*(\{|\w+)").unwrap());
    let masked = crate::source::mask(text);
    let mut out: Vec<(usize, &str)> = Vec::new();
    let mut add = |name: &str, at: usize| {
        if let Some(module) = NOT_SIMULATED.iter().find(|m| **m == name)
            && !out.iter().any(|o| o.1 == *module)
        {
            out.push((masked[..at].matches('\n').count() + 1, module));
        }
    };
    for c in PATH.captures_iter(&masked) {
        let Some(first) = c.get(1) else { continue };
        if first.as_str() != "{" {
            add(first.as_str(), first.start());
            continue;
        }
        // Names directly inside the braces, not deeper ones.
        let (mut depth, mut start) = (0, None);
        for (i, ch) in masked[first.end()..].char_indices().map(|(i, ch)| (first.end() + i, ch)) {
            if ch.is_alphanumeric() || ch == '_' {
                start = start.or(Some(i));
                continue;
            }
            if let Some(s) = start.take()
                && depth == 0
                && masked[first.end()..s].trim_end().ends_with([',', '{']) | masked[first.end()..s].trim().is_empty()
            {
                add(&masked[s..i], s);
            }
            match ch {
                '{' => depth += 1,
                '}' if depth == 0 => break,
                '}' => depth -= 1,
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::circuit::{Circuit, End, Kind as Part};
    use crate::diagnostics;
    use crate::engine;
    use crate::project::{Template, create};
    use crate::sim::tests::{Rig, TURN, field, start};
    use crate::sim::{self, Event};

    fn blink(board: &str) -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "robot", Template::RustBlink, by_id(board).unwrap()).unwrap();
        (dir, p)
    }

    fn refusal(p: &Project) -> String {
        match sim::plan(p) {
            Err(Unavailable::Other(why)) => why,
            Err(Unavailable::Missing(m)) => m.tool.into(),
            Ok(_) => "accepted".into(),
        }
    }

    /// Every file of the user, with its bytes.
    fn contents(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_name() != ".solder") {
            match e.path() {
                p if p.is_dir() => contents(&p, out),
                p => out.push((p.clone(), std::fs::read(p).unwrap())),
            }
        }
    }

    /// Builds a program that must fail, and returns what the compiler said.
    fn errors(p: &Project) -> String {
        let plan = sim::plan(p).unwrap_or_else(|_| panic!("{}", refusal(p)));
        let out = Command::new(&plan.steps[0].program).args(&plan.steps[0].args).current_dir(&plan.dir).output().unwrap();
        assert!(!out.status.success(), "it compiled");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn run(dir: tempfile::TempDir, p: &Project) -> Rig {
        start(TURN.lock().unwrap_or_else(|e| e.into_inner()), dir, p, engine::builtin)
    }

    fn brightness(r: &Rig, what: &str, ok: impl Fn(f32) -> bool) {
        let led = r.circuit.parts.iter().find(|p| p.kind == Part::Led).unwrap().id;
        r.until(what, |e| match e {
            Event::Frame(f) if f.parts.get(&led).is_some_and(|s| ok(s.level)) => Some(()),
            _ => None,
        });
    }

    #[cfg(unix)]
    #[test]
    fn homebrews_script_around_rustup_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for d in ["Cellar/rustup/1/bin", "Cellar/rustup/1/libexec/bin", "bin"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("Cellar/rustup/1/bin/rustup"), "#!/bin/bash\n").unwrap();
        std::os::unix::fs::symlink("../Cellar/rustup/1/bin/rustup", root.join("bin/rustup")).unwrap();
        assert_eq!(unwrapped(root.join("bin/rustup")), root.join("bin/rustup"));
        std::fs::write(root.join("Cellar/rustup/1/libexec/bin/rustup"), "").unwrap();
        assert_eq!(unwrapped(root.join("bin/rustup")), root.join("Cellar/rustup/1/libexec/bin/rustup"));
    }

    #[test]
    fn rust_template_blinks_on_every_chip_and_leaves_the_project_alone() {
        for board in ["esp32-devkit-v1", "esp32-c3-supermini", "esp32-s3-devkitc-1"] {
            let (dir, p) = blink(board);
            let root = p.root.clone();
            let (mut before, mut after) = (Vec::new(), Vec::new());
            // A lock file that Cargo would want to change.
            std::fs::write(root.join("Cargo.lock"), "version = 4\n\n[[package]]\nname = \"robot\"\nversion = \"0.1.0\"\n").unwrap();
            contents(&root, &mut before);
            let r = run(dir, &p);
            r.line("first blink", |l| l == "blinks:1");
            brightness(&r, "lights", |l| l > 0.3);
            brightness(&r, "goes dark", |l| l < 0.05);
            r.line("keeps blinking", |l| field(l, "blinks") >= 4.);
            contents(&root, &mut after);
            assert_eq!(before, after, "{board}");
        }
    }

    #[test]
    fn rust_program_reads_a_button_a_knob_and_typed_lines() {
        let (dir, p) = blink("esp32-c3-supermini");
        std::fs::write(p.root.join("src/main.rs"), include_str!("../sim/rust/controls.rs")).unwrap();
        let manifest = p.root.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replace("[dependencies]\n", "[dependencies]\ncritical-section = \"1\"\nnb = \"1\"\n")).unwrap();

        let mut c = Circuit::starter(Template::RustBlink, p.board);
        let board = c.board_part().unwrap().id;
        let (button, knob) = (c.add(Part::Button, 34, 20), c.add(Part::Potentiometer, 44, 20));
        for (part, terminal, pad) in [(button, "1", "GPIO7"), (button, "2", "GND"), (knob, "1", "GND"), (knob, "W", "GPIO0"), (knob, "2", "3V3")] {
            let end = |part: u32, name: &str| End { part, terminal: c.part(part).unwrap().terminal(name, p.board).unwrap() };
            let (a, b) = (end(part, terminal), end(board, pad));
            assert!(c.connect(a, b, 0));
        }
        c.save(&p.root).unwrap();

        let r = run(dir, &p);
        r.line("reads half", |l| (field(l, "raw") - 2047.).abs() < 60. && field(l, "presses") == 0. && field(l, "idle") == 0.);
        brightness(&r, "half bright", |l| l > 0.2 && l < 0.45);
        r.sim.send("scale=10");
        r.line("takes a typed line", |l| field(l, "duty") < 6.);
        for n in 1..=2 {
            r.sim.set_pressed([button].into());
            r.line("counts the press", |l| field(l, "presses") == n as f64);
            r.sim.set_pressed(Default::default());
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let mut c = r.circuit.clone();
        c.part_mut(knob).unwrap().value = 100.;
        r.sim.set_circuit(c);
        r.line("turned up", |l| field(l, "raw") > 4000.);
        r.sim.send("scale=much");
        let why = r.until("panics", |e| match e { Event::Ended(why) => Some(why.clone()), _ => None });
        let line = include_str!("../sim/rust/controls.rs").lines().position(|l| l.contains("a number after")).unwrap() + 1;
        let why = why.replace('\\', "/");
        assert!(why.contains(&format!("src/main.rs:{line}")) && why.contains("a number after scale="), "{why}");
    }

    /// The generators take the places of the button and the knob.
    #[test]
    fn rust_program_counts_and_measures_generators() {
        let (dir, p) = blink("esp32-c3-supermini");
        std::fs::write(p.root.join("src/main.rs"), include_str!("../sim/rust/controls.rs")).unwrap();
        let manifest = p.root.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replace("[dependencies]\n", "[dependencies]\ncritical-section = \"1\"\nnb = \"1\"\n")).unwrap();
        let mut c = Circuit::starter(Template::RustBlink, p.board);
        let board = c.board_part().unwrap().id;
        for (model, hz, low, high, pad) in [(1, 200., 0., 3.3, "GPIO7"), (0, 3., 0.5, 2.5, "GPIO0")] {
            let g = c.add(Part::Generator, 60, 10 * model as i32);
            let part = c.part_mut(g).unwrap();
            (part.model, part.value) = (model, hz);
            part.set_dial(1, low);
            part.set_dial(2, high);
            for (name, pad) in [("OUT", pad), ("GND", "GND")] {
                let end = |part: u32, name: &str| End { part, terminal: c.part(part).unwrap().terminal(name, p.board).unwrap() };
                let (a, b) = (end(g, name), end(board, pad));
                assert!(c.connect(a, b, 0));
            }
        }
        c.save(&p.root).unwrap();
        let r = run(dir, &p);
        r.line("the bottom of the wave", |l| (field(l, "raw") - 620.).abs() < 80.);
        r.line("the top of the wave", |l| (field(l, "raw") - 3102.).abs() < 80.);
        let from = std::time::Instant::now();
        let first = field(&r.line("counts", |l| field(l, "presses") > 0.), "presses");
        r.line("counts many edges in a second", |l| field(l, "presses") > first + 200.);
        assert!((0.7..4.).contains(&from.elapsed().as_secs_f64()), "{:?}", from.elapsed());
    }

    #[test]
    fn rust_program_fades_logs_and_restarts() {
        let (dir, p) = blink("esp32-devkit-v1");
        std::fs::write(p.root.join("src/main.rs"), include_str!("../sim/rust/serial.rs")).unwrap();
        let manifest = p.root.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text
            .replace("[dependencies]\n", "[dependencies]\nembedded-hal = \"1\"\nlog = \"0.4\"\n")
            .replace("esp-println = { version = \"0.19\", features = [", "esp-println = { version = \"0.19\", features = [\"log-04\", ")).unwrap();
        let r = run(dir, &p);
        assert_eq!(r.line("logs", |_| true), "INFO - started");
        r.line("refuses the frequency", |l| l == "INFO - too fast: Err(Divisor)");
        let ms = field(&r.line("fades", |l| l.contains("faded:")).replace("INFO - ", ""), "faded");
        assert!((290. ..500.).contains(&ms), "{ms}");
        r.line("runs a generic driver", |l| l == "INFO - pulse: true");
        r.line("writes to the UART", |l| l == "ready");
        r.sim.send("abc");
        r.line("answers", |l| l == "ABC!");
        brightness(&r, "is bright", |l| l > 0.3);
        r.sim.send("r");
        r.line("restarts", |l| l == "Simulated board restarted.");
        r.line("starts again", |l| l == "INFO - started");
    }

    #[test]
    fn mistakes_in_rust_point_at_the_users_file() {
        // Compiling would slow down the tests that run in real time.
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (_dir, p) = blink("esp32-devkit-v1");
        let main = p.root.join("src/main.rs");
        let good = std::fs::read_to_string(&main).unwrap();
        let check = |code: String, expected: &str| {
            let line = code.lines().position(|l| l.contains("HERE")).unwrap() as u32;
            std::fs::write(&main, code).unwrap();
            let log = errors(&p);
            let found: Vec<_> = log.lines().filter_map(|l| diagnostics::in_project(l, &p.root)).collect();
            assert!(found.iter().any(|d| d.path == main && d.line == line && d.message.contains(expected)), "{expected}: {log}");
        };
        check(good.replace("Output::new(peripherals.GPIO4", "/* HERE */ Output::new(peripherals.GPIO34"), "cannot be used as an output");
        check(good.replace("    let delay", "    let twice = peripherals.GPIO4; // HERE\n    let delay"), "moved value");
        check(good.replace("use esp_println", "use esp_hal::spi::master::Spi; // HERE\nuse esp_println"), "spi");
        let plan = sim::plan(&p).unwrap_or_else(|_| panic!());
        assert!(plan.notes.iter().any(|n| n.replace('\\', "/").contains("src/main.rs:13 uses esp_hal::spi")), "{:?}", plan.notes);
        check(good.replace("fn main() -> !", "async fn main() -> ! /* HERE */"), "async");
    }

    /// The layout that esp-generate makes, with a toolchain that is not installed.
    #[test]
    fn programs_in_src_bin_with_a_library_and_their_own_panic_handler_run() {
        let (dir, p) = blink("esp32-s3-devkitc-1");
        let at = |f: &str| p.root.join(f);
        let main = std::fs::read_to_string(at("src/main.rs")).unwrap();
        std::fs::remove_file(at("src/main.rs")).unwrap();
        std::fs::create_dir(at("src/bin")).unwrap();
        std::fs::write(at("src/bin/main.rs"), main
            .replace("use esp_backtrace as _;", "#[panic_handler]\nfn panic(_: &core::panic::PanicInfo) -> ! {\n    loop {}\n}")
            .replace("count += 1;", "count += robot::STEP;\n        assert!(count < 6, \"too many\");")).unwrap();
        std::fs::write(at("src/lib.rs"), "#![no_std]\npub const STEP: u32 = 2;\n").unwrap();
        std::fs::write(at("build.rs"), "fn main() {\n    println!(\"cargo:rustc-link-arg=-Tlinkall.x\");\n}\n").unwrap();
        std::fs::write(at(".cargo/config.toml"), "[build]\ntarget = \"xtensa-esp32s3-none-elf\"\nrustflags = [\"--nonsense\"]\n[unstable]\nbuild-std = [\"core\"]\n").unwrap();
        let r = run(dir, &p);
        r.line("counts in twos", |l| l == "blinks:4");
        let why = r.until("panics", |e| match e { Event::Ended(why) => Some(why.clone()), _ => None });
        let why = why.replace('\\', "/");
        assert!(why.contains("src/bin/main.rs:") && why.contains("too many"), "{why}");
    }

    #[test]
    fn a_module_called_target_is_copied_too() {
        let (_dir, p) = blink("esp32-c3-supermini");
        std::fs::create_dir(p.root.join("src/target")).unwrap();
        std::fs::write(p.root.join("src/target/mod.rs"), "").unwrap();
        assert_eq!(refusal(&p), "accepted");
        assert!(p.root.join(".solder/sim/rust/app/src/target/mod.rs").is_file());
    }

    #[test]
    fn what_the_simulator_lacks_is_refused_by_name() {
        let (_dir, p) = blink("esp32-c3-supermini");
        let manifest = p.root.join("Cargo.toml");
        let good = std::fs::read_to_string(&manifest).unwrap();
        let with = |from: &str, to: &str| {
            std::fs::write(&manifest, good.replace(from, to)).unwrap();
            refusal(&p)
        };
        assert_eq!(with("", ""), "accepted");
        let why = with("[dependencies]\n", "[dependencies]\nesp-radio = \"0.17\"\nembassy-executor = \"0.9\"\n");
        assert!(why.contains("embassy-executor (async programs), esp-radio (WiFi and Bluetooth)"), "{why}");
        assert!(with("esp-hal = { version = \"1.3\"", "esp-hal = { version = \"0.23\"").contains("esp-hal 1.x"));
        assert!(with("[package]\n", "[package]\nrust-version = \"1.999\"\n").contains("version 1.999 or newer"));
        assert!(with("[package]", "[package").contains("mistake"));
        assert!(with("version = \"0.1.0\"", "version.workspace = true").contains("workspace"));
    }

    #[test]
    fn stand_in_versions_satisfy_the_project() {
        assert_eq!(version("1.3", None, "1.3.0"), "1.3.0");
        assert_eq!(version("~1.0", Some("1.0.4"), "1.3.0"), "1.0.0");
        assert_eq!(version("1.2", Some("1.4.2"), "1.3.0"), "1.4.2");
        assert_eq!(version("1", Some("0.23.1"), "1.3.0"), "1.0.0");
        assert_eq!(version("=1.0.0-rc.1", None, "1.3.0"), "1.0.0-rc.1");
        assert_eq!(version("*", None, "1.3.0"), "1.3.0");
    }

    #[test]
    fn toolchains_are_tried_in_a_sensible_order() {
        let list = "esp (active)\nnightly-2025-01-01-aarch64-apple-darwin\nstable-aarch64-apple-darwin\nnightly-aarch64-apple-darwin (default)\n";
        assert_eq!(preferred(list, Some("esp")), ["nightly-aarch64-apple-darwin", "stable-aarch64-apple-darwin", "nightly-2025-01-01-aarch64-apple-darwin", "esp"]);
        assert_eq!(preferred(list, Some("stable"))[0], "stable-aarch64-apple-darwin");
        assert_eq!(release("1.99.1"), Some((1, 99)));
    }

    #[test]
    fn missing_modules_and_panic_handlers_are_found_in_real_code_only() {
        let code = "// esp_hal::spi\nuse esp_hal::{gpio::{i2c, Level}, i2c::master::I2c,\n  rmt};\nlet t = esp_hal::timer::X;\n";
        assert_eq!(unsupported(code), [(2, "i2c"), (3, "rmt"), (4, "timer")]);
        assert_eq!(without_panic_handler("// #[panic_handler]\n"), None);
        assert_eq!(without_panic_handler("a\n#[panic_handler]\nfn p()").unwrap(), "a\n#[allow(dead_code)]\nfn p()");
    }

    #[test]
    fn only_settings_that_are_not_about_the_chip_are_kept() {
        let (_dir, p) = blink("esp32-devkit-v1");
        std::fs::write(p.root.join(".cargo/config.toml"),
            "[build]\ntarget = \"x\"\n[env]\nESP_LOG = \"info\"\nDATA = { value = \"d\", relative = true }\n[unstable]\nbuild-std = []\n").unwrap();
        let kept: Table = settings(&p.root).parse().unwrap();
        assert_eq!(kept.keys().collect::<Vec<_>>(), ["env"]);
        assert_eq!(kept["env"]["DATA"]["value"].as_str(), p.root.join("d").to_str());
    }
}
