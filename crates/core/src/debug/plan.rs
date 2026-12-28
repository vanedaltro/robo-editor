//! What it takes to debug a project: the probe, the build and the warnings.

use crate::board::{self, Chip};
use crate::pins::Report;
use crate::project::{Kind, Project};
use crate::toolchain::{self, Missing, Step};
use anyhow::{Context, Result, bail};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// A debug adapter that PlatformIO knows for the ESP32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    /// PlatformIO's `debug_tool` name.
    pub id: &'static str,
    pub name: &'static str,
}

/// The JTAG interface inside newer chips, which needs only the USB cable.
pub const BUILTIN: &str = "esp-builtin";

pub const PROBES: &[Probe] = &[
    Probe { id: "esp-prog", name: "ESP-Prog" },
    Probe { id: "esp-bridge", name: "ESP USB Bridge" },
    Probe { id: "jlink", name: "J-Link" },
    Probe { id: "cmsis-dap", name: "CMSIS-DAP probe" },
];

/// How to start debugging a project.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The debug build. Run these first and stop if one fails.
    pub build: Vec<Step>,
    /// Starts GDB and the debug server, and writes the program to the board.
    pub debugger: Step,
    pub root: PathBuf,
    /// What the user should know before the board is touched.
    pub notes: Vec<String>,
    /// The program is written over the serial port, so it must be free.
    pub needs_port: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Unavailable {
    Missing(Missing),
    /// The chip needs an external probe and the project does not name one.
    /// Ask with this text, then plan again with one of [`PROBES`].
    ChooseProbe(String),
    Other(String),
}

const CONFIG: &str = ".solder/debug.ini";
const BUILD_DIR: &str = ".pio/solder-debug";
const SETTINGS: &str = "solder.json";
const PROBE_KEY: &str = "debug_probe";

/// Works out how to debug `project`. It asks PlatformIO for the project's
/// settings, which takes about a second, so call it away from the UI thread.
pub fn plan(project: &Project, report: &Report, probe: Option<&str>) -> Result<Plan, Unavailable> {
    plan_with(&[], project, report, probe)
}

/// Like [`plan`], with more variables, which platformio.ini may refer to.
pub fn plan_with(more: &[(String, String)], project: &Project, report: &Report, probe: Option<&str>) -> Result<Plan, Unavailable> {
    let other = |text: &str| Err(Unavailable::Other(text.into()));
    match project.kind {
        Kind::PlatformIo => {}
        Kind::Arduino => return other(
            "Step debugging needs a PlatformIO project. Create one in Solder and copy the sketch into src/main.cpp, with #include <Arduino.h> as its first line."),
        Kind::EspIdf => return other(
            "Step debugging works with PlatformIO projects. For this ESP-IDF project, run idf.py openocd in one terminal and idf.py gdb in another."),
        Kind::Rust => return other(
            "Step debugging works with PlatformIO projects. For Rust, use probe-rs: its VS Code extension or its command line can debug the ESP32-C3 and S3 over USB."),
        Kind::Hardware => return other("Step debugging needs a program, and these are circuit files without one."),
    }
    let pio = toolchain::platformio().map_err(Unavailable::Missing)?;
    let config = read_config(&pio, &project.root, more).map_err(|e| Unavailable::Other(format!("{e:#}")))?;
    let saved = saved_probe(&project.root);
    prepare(project, report, &pio, &config, probe.or(saved.as_deref()))
}

/// Remembers the probe in `solder.json`, so the question comes only once.
pub fn remember_probe(root: &Path, id: &str) -> Result<()> {
    let path = root.join(SETTINGS);
    let mut settings: Json = match std::fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str(&s).context("solder.json is not valid JSON")?,
        Err(_) => Json::Object(Default::default()),
    };
    let Some(map) = settings.as_object_mut() else { bail!("solder.json does not hold settings") };
    map.insert(PROBE_KEY.into(), id.into());
    std::fs::write(&path, serde_json::to_string_pretty(&settings)? + "\n")?;
    Ok(())
}

fn saved_probe(root: &Path) -> Option<String> {
    let settings: Json = serde_json::from_str(&std::fs::read_to_string(root.join(SETTINGS)).ok()?).ok()?;
    settings.get(PROBE_KEY)?.as_str().map(Into::into)
}

/// The project's settings with `extends`, extra files and variables resolved.
struct Config(Vec<(String, Vec<(String, Json)>)>);

impl Config {
    fn parse(json: &str) -> Result<Self> {
        Ok(Self(serde_json::from_str(json).context("PlatformIO described the project in a way Solder cannot read")?))
    }

    fn get(&self, section: &str, option: &str) -> Option<String> {
        let (_, options) = self.0.iter().find(|(s, _)| s == section)?;
        match &options.iter().find(|(o, _)| o == option)?.1 {
            Json::Null => None,
            Json::String(s) => Some(s.clone()),
            Json::Array(a) => Some(a.iter().filter_map(Json::as_str).collect::<Vec<_>>().join("\n")),
            v => Some(v.to_string()),
        }
    }

    /// The environment that `pio debug` would choose.
    fn env(&self) -> Option<String> {
        let all: Vec<&str> = self.0.iter().filter_map(|(s, _)| s.strip_prefix("env:")).collect();
        let default = self.get("platformio", "default_envs").unwrap_or_default();
        let default: Vec<&str> = default.lines().collect();
        let debug = |e: &&&str| self.get(&format!("env:{e}"), "build_type").as_deref() == Some("debug");
        default.iter().find(debug).or_else(|| all.iter().find(debug)).or(default.first()).or(all.first())
            .map(|e| e.to_string())
    }
}

fn read_config(pio: &Path, root: &Path, more: &[(String, String)]) -> Result<Config> {
    let out = crate::toolchain::command(pio)
        .args(["project", "config", "--json-output"])
        .envs(more.iter().map(|(k, v)| (k, v)))
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("Cannot run {}", pio.display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        bail!("PlatformIO cannot read platformio.ini. {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    // Warnings may come first; the settings are one line.
    let json = text.lines().find(|l| l.starts_with("[[")).unwrap_or("[]");
    Config::parse(json)
}

fn chip_of(config: &Config, section: &str, project: &Project) -> Result<Chip, String> {
    let name = config.get(section, "board").unwrap_or_default();
    if let Some(b) = board::by_pio(&name) {
        return Ok(b.chip);
    }
    let known = config.get(section, "board_build.mcu").unwrap_or(name).to_lowercase().replace(['-', '_'], "");
    // Longest names first: "esp32" is a prefix of the others.
    for (slug, chip) in [("esp32s3", Some(Chip::Esp32S3)), ("esp32c3", Some(Chip::Esp32C3)), ("esp32s2", None),
        ("esp32c5", None), ("esp32c6", None), ("esp32h2", None), ("esp32p4", None)]
    {
        if known.contains(slug) {
            return chip.ok_or_else(|| slug.to_uppercase());
        }
    }
    Ok(project.board.chip)
}

fn prepare(
    project: &Project,
    report: &Report,
    pio: &Path,
    config: &Config,
    probe: Option<&str>,
) -> Result<Plan, Unavailable> {
    let fail = |text: String| Err(Unavailable::Other(text));
    let Some(env) = config.env() else {
        return fail("platformio.ini has no [env:...] section, so there is nothing to debug.".into());
    };
    let section = format!("env:{env}");
    let platform = config.get(&section, "platform").unwrap_or_default();
    if !platform.contains("espressif32") {
        return fail(format!("[{section}] is for the platform \"{platform}\". Solder debugs only the ESP32 family (espressif32)."));
    }
    let named = config.get(&section, "debug_tool");
    let chip = chip_of(config, &section, project);
    let tool = match (&named, &chip) {
        (Some(t), _) => t.clone(),
        (None, Ok(Chip::Esp32)) => match probe.filter(|p| PROBES.iter().any(|x| x.id == *p)) {
            Some(p) => p.into(),
            None => return Err(Unavailable::ChooseProbe(needs_probe(report))),
        },
        (None, Ok(_)) => BUILTIN.into(),
        (None, Err(chip)) => return fail(format!(
            "Solder does not know how to debug the {chip}. Add a line such as debug_tool = esp-prog to [{section}] in platformio.ini to choose a probe.")),
    };

    // The debugger speaks of the chip's pins, and the program of the board's.
    let mut report = report.clone();
    if project.board.is_arduino() {
        report.uses.iter_mut().for_each(|u| u.gpio = project.board.on_chip(u.gpio).unwrap_or(u.gpio));
    }
    let report = &report;
    let mut notes = notes(chip.ok(), &tool, report);
    if config.get(&section, "build_flags").is_some_and(|f| f.contains("ARDUINO_USB_MODE=0")) && tool == BUILTIN {
        notes.push("Warning: ARDUINO_USB_MODE=0 in build_flags hands the USB connector to the program, which cuts off the chip's own debugger. Remove it while you debug.".into());
    }
    if !project.root.join(BUILD_DIR).join(&env).is_dir() {
        notes.push("The first debug build compiles everything again, so it takes a few minutes.".into());
    }
    write_config(&project.root, &env, named.is_none().then_some(tool.as_str()))
        .map_err(|e| Unavailable::Other(format!("Cannot prepare debugging: {e:#}")))?;

    let step = |args: &[&str]| Step { program: pio.into(), args: args.iter().map(|a| a.to_string()).collect() };
    Ok(Plan {
        build: vec![
            step(&["run", "-c", CONFIG, "-e", &env, "-t", "__debug"]),
            // Without this, `pio debug` describes the build using platformio.ini
            // alone, takes the settings for changed and compiles everything again.
            step(&["run", "-c", CONFIG, "-e", &env, "-t", "__debug", "-t", "__idedata"]),
        ],
        debugger: step(&["debug", "-c", CONFIG, "-e", &env, "--interface=gdb", "-x", ".pioinit",
            "--interpreter=mi2", "--init-eval-command=set mi-async on"]),
        root: project.root.clone(),
        notes,
        needs_port: config.get(&section, "debug_load_cmds").is_some_and(|c| c.contains("preload"))
            || config.get(&section, "board").as_deref() == Some("arduino_nano_esp32"),
    })
}

/// Adds Solder's choices on top of platformio.ini, which stays as it is.
/// PlatformIO resolves paths from the project folder, not from this file.
fn write_config(root: &Path, env: &str, tool: Option<&str>) -> Result<()> {
    let mut text = format!(
        "; Written by Solder for debugging. Your settings are in platformio.ini, which wins.\n\
         [platformio]\nextra_configs = platformio.ini\n\
         ; Apart from the normal build, so that neither makes the other start over.\n\
         build_dir = {BUILD_DIR}\n");
    if let Some(tool) = tool {
        text += &format!("\n[env:{env}]\ndebug_tool = {tool}\n");
    }
    let path = root.join(CONFIG);
    std::fs::create_dir_all(root.join(".solder"))?;
    std::fs::write(root.join(".solder/.gitignore"), "*\n")?;
    // PlatformIO rebuilds from the content, but leave the file alone if nothing changed.
    if std::fs::read_to_string(&path).ok().as_deref() != Some(&text) {
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// The pins that JTAG takes, with the name of each signal.
fn jtag_pins(chip: Chip, tool: &str) -> Vec<(u8, &'static str)> {
    match (chip, tool) {
        (Chip::Esp32, _) => vec![(12, "TDI"), (13, "TCK"), (14, "TMS"), (15, "TDO")],
        (_, BUILTIN) => chip.usb().map(|(dm, dp)| vec![(dm, "USB D-"), (dp, "USB D+")]).unwrap_or_default(),
        (Chip::Esp32S3, _) => vec![(39, "TCK"), (40, "TDO"), (41, "TDI"), (42, "TMS")],
        (Chip::Esp32C3, _) => vec![(4, "TMS"), (5, "TDI"), (6, "TCK"), (7, "TDO")],
        _ => Vec::new(),
    }
}

/// How many breakpoints the chip itself can watch for.
pub fn hardware_breakpoints(chip: Chip) -> usize {
    match chip {
        Chip::Esp32 | Chip::Esp32S3 => 2,
        Chip::Esp32C3 => 8,
        _ => 0,
    }
}

fn taken(chip: Chip, tool: &str, report: &Report) -> Vec<String> {
    jtag_pins(chip, tool)
        .into_iter()
        .filter_map(|(gpio, signal)| {
            let label = report.label(gpio)?;
            Some(format!("Warning: your code uses GPIO{gpio} ({label}), which the debugger needs as {signal}. Move it to another pin while you debug."))
        })
        .collect()
}

fn needs_probe(report: &Report) -> String {
    let mut text = String::from(
        "The classic ESP32 has no debugger inside. It needs a JTAG probe, such as the ESP-Prog, wired to GPIO12 (TDI), GPIO13 (TCK), GPIO14 (TMS), GPIO15 (TDO) and GND. The USB cable alone is not enough.");
    for w in taken(Chip::Esp32, "", report) {
        text += "\n\n";
        text += &w;
    }
    text
}

fn notes(chip: Option<Chip>, tool: &str, report: &Report) -> Vec<String> {
    let Some(chip) = chip else { return Vec::new() };
    let mut out = vec![if tool == BUILTIN {
        format!("Debugging through the {}'s own USB. Use the connector wired to the chip (often labelled USB), not the one labelled UART or COM.", chip.name())
    } else if tool == "custom" {
        "Debugging with the server that platformio.ini sets up.".into()
    } else {
        let pins: Vec<String> = jtag_pins(chip, tool).iter().map(|(g, s)| format!("GPIO{g} ({s})")).collect();
        format!("Debugging through {}, wired to {} and GND.",
            PROBES.iter().find(|p| p.id == tool).map_or(tool, |p| p.name), pins.join(", "))
    }];
    if tool != "custom" {
        out.extend(taken(chip, tool, report));
    }
    out.push(format!("The {} has {} hardware breakpoints, and stepping borrows one.", chip.name(), hardware_breakpoints(chip)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::pins;
    use crate::project::{Template, create};

    fn project(dir: &Path, board: &str, template: Template) -> Project {
        create(dir, "p", template, by_id(board).unwrap()).unwrap()
    }
    fn config(options: &str) -> Config {
        Config::parse(&format!(r#"[["platformio",[["default_envs",["b"]]]],["env:a",[]],["env:b",[["platform","espressif32"],{options}]]]"#)).unwrap()
    }
    fn go(p: &Project, options: &str, probe: Option<&str>) -> Result<Plan, Unavailable> {
        let report = pins::analyze(&p.sources(), p.board);
        prepare(p, &report, Path::new("/pio"), &config(options), probe)
    }

    #[test]
    #[cfg(unix)]
    fn settings_are_read_with_the_variables_of_the_users_builds() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let pio = dir.path().join("pio");
        std::fs::write(&pio, "#!/bin/sh\necho \"[[\\\"env:a\\\",[[\\\"board\\\",\\\"$MY_BOARD\\\"]]]]\"\n").unwrap();
        std::fs::set_permissions(&pio, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = read_config(&pio, dir.path(), &[("MY_BOARD".into(), "attic".into())]).unwrap();
        assert_eq!(config.get("env:a", "board").as_deref(), Some("attic"));
    }

    #[test]
    fn newer_chips_use_their_own_usb_and_leave_platformio_ini_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path(), "esp32-c3-devkitm-1", Template::Blink);
        let before = std::fs::read_to_string(p.root.join("platformio.ini")).unwrap();
        let plan = go(&p, r#"["board","esp32-c3-devkitm-1"]"#, None).unwrap();
        assert_eq!(plan.debugger.args[..5], ["debug", "-c", CONFIG, "-e", "b"]);
        let ini = std::fs::read_to_string(p.root.join(CONFIG)).unwrap();
        assert!(ini.contains("[env:b]\ndebug_tool = esp-builtin") && ini.contains("extra_configs = platformio.ini"), "{ini}");
        assert!(plan.notes[0].contains("not the one labelled UART"), "{:?}", plan.notes);
        assert_eq!(std::fs::read_to_string(p.root.join("platformio.ini")).unwrap(), before);
    }

    #[test]
    fn the_classic_esp32_asks_for_a_probe_and_names_the_pins_it_takes() {
        let dir = tempfile::tempdir().unwrap();
        // The rover's servo is on GPIO13.
        let p = project(dir.path(), "esp32-devkitc-v4", Template::Rover);
        let board = r#"["board","esp32dev"]"#;
        let Err(Unavailable::ChooseProbe(why)) = go(&p, board, None) else { panic!() };
        assert!(why.contains("GPIO12 (TDI)") && why.contains("your code uses GPIO13"), "{why}");
        assert!(matches!(go(&p, board, Some("nonsense")), Err(Unavailable::ChooseProbe(_))));
        let plan = go(&p, board, Some("esp-prog")).unwrap();
        assert!(plan.notes[0].starts_with("Debugging through ESP-Prog"));
        assert!(plan.notes.iter().any(|n| n.contains("GPIO13")));
    }

    #[test]
    fn a_probe_named_in_the_project_wins() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path(), "esp32-devkitc-v4", Template::Blink);
        go(&p, r#"["board","esp32dev"],["debug_tool","jlink"]"#, Some("esp-prog")).unwrap();
        assert!(!std::fs::read_to_string(p.root.join(CONFIG)).unwrap().contains("debug_tool"));
    }

    #[test]
    fn projects_that_cannot_be_debugged_say_why() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path(), "esp32-c3-devkitm-1", Template::RustBlink);
        let Err(Unavailable::Other(why)) = plan(&p, &Report::default(), None) else { panic!() };
        assert!(why.contains("probe-rs"));
        for (options, word) in [
            (r#"["platform","native"]"#, "native"),
            (r#"["board","esp32-c6-devkitc-1"]"#, "ESP32C6"),
        ] {
            let text = format!(r#"[["env:x",[{options},["platform","espressif32"]]]]"#);
            let r = prepare(&p, &Report::default(), Path::new("/pio"), &Config::parse(&text).unwrap(), None);
            let Err(Unavailable::Other(why)) = r else { panic!("{r:?}") };
            assert!(why.contains(word), "{why}");
        }
    }

    #[test]
    fn the_chosen_probe_is_kept_beside_the_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project(dir.path(), "esp32-devkitc-v4", Template::Blink);
        remember_probe(&p.root, "jlink").unwrap();
        p.set_board(by_id("esp32-devkit-v1").unwrap()).unwrap();
        assert_eq!(saved_probe(&p.root).as_deref(), Some("jlink"));
        assert_eq!(Project::open(&p.root).unwrap().board.id, "esp32-devkit-v1");
    }

    #[test]
    fn picks_the_environment_platformio_would() {
        let env = |json: &str| Config::parse(json).unwrap().env();
        assert_eq!(env(r#"[["env:a",[]],["env:b",[["build_type","debug"]]]]"#).as_deref(), Some("b"));
        assert_eq!(env(r#"[["platformio",[["default_envs",["b"]]]],["env:a",[]],["env:b",[]]]"#).as_deref(), Some("b"));
        assert_eq!(env(r#"[["env",[]]]"#), None);
    }
}
