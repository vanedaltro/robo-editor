//! Tells clangd how each file is compiled. Everything it needs is written to
//! `.solder/lsp`, so the project's own files stay as they are.

use crate::project::{Kind, Project, is_source};
use crate::sim::{self, write_if_changed};
use crate::toolchain::find;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Relative to the project.
pub const DIR: &str = ".solder/lsp";
const DATABASE: &str = "compile_commands.json";
/// The database as PlatformIO wrote it, and what it was made from.
const RAW: &str = "platformio.json";
const KEY: &str = "platformio.key";

pub struct Flags {
    pub dir: PathBuf,
    /// Compilers that clangd may ask for their system headers.
    pub drivers: Vec<PathBuf>,
    /// From the project's build tool, rather than Solder's simulator headers.
    pub real: bool,
    pub note: Option<String>,
}

/// One compiled file, with full paths.
struct Entry {
    file: PathBuf,
    args: Vec<String>,
}

/// Writes the database. `major` is clangd's version, if it is known.
pub fn prepare(project: &Project, open: &BTreeMap<PathBuf, String>, major: Option<u32>) -> Result<Flags> {
    let dir = project.root.join(DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(project.root.join(".solder/.gitignore"), "*\n")?;
    let raw = match project.kind {
        Kind::PlatformIo => dir.join(RAW),
        _ => project.root.join("build").join(DATABASE),
    };
    let mut note = None;
    let mut entries = match project.kind {
        Kind::PlatformIo | Kind::EspIdf => read(&raw, &project.root),
        _ => Vec::new(),
    };
    // Mainline clang learned the Xtensa instruction set in version 21.
    if !entries.is_empty() && project.board.chip.is_xtensa() && major.is_some_and(|m| m < 21) {
        note = Some(format!(
            "clangd {} does not know the {}. Install clangd 21 or newer for completion with your real libraries.",
            major.unwrap_or_default(), project.board.chip.name()));
        entries.clear();
    }
    let real = !entries.is_empty();
    if !real {
        if project.kind == Kind::EspIdf {
            bail!(note.unwrap_or("Build the project once. ESP-IDF then lists the headers that completion needs.".into()));
        }
        sim::write_files(&dir)?;
        sim::write_absent(&dir, project.board)?;
    }
    let sources: Vec<(PathBuf, String)> = project.sources().into_iter()
        .map(|(p, text)| { let text = open.get(&p).cloned().unwrap_or(text); (p, text) })
        .collect();
    let mut listed: Vec<Entry> = Vec::new();
    let drivers: BTreeSet<PathBuf> =
        entries.iter().filter_map(|e| e.args.first()).map(PathBuf::from).filter(|p| is_esp_compiler(p, &project.root)).collect();
    if real {
        // Indexing the whole framework would keep the processor busy for minutes.
        listed.extend(entries.iter().filter(|e| e.file.starts_with(&project.root) && e.file.is_file())
            .map(|e| Entry { file: e.file.clone(), args: e.args.clone() }));
    }
    let like = |c: bool| -> Vec<String> {
        let near = |e: &&Entry| e.file.extension().is_some_and(|x| (x == "c") == c && x != "S");
        let own = entries.iter().filter(near).find(|e| !super::is_foreign(&e.file, &project.root));
        // PlatformIO compiles an .ino as a temporary .ino.cpp, which is gone by now.
        match own.or(entries.iter().find(near)) {
            Some(e) => e.args.clone(),
            None => simulator_args(project, &dir, c),
        }
    };
    for (path, _) in &sources {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "c" | "cc" | "cpp" | "ino") || listed.iter().any(|e| e.file == *path) {
            continue;
        }
        let mut args = like(ext == "c");
        if ext == "ino" {
            args.extend(sketch_args(path, &sources, &dir)?);
        }
        listed.push(Entry { file: path.clone(), args });
    }
    let list: Vec<Value> = listed.into_iter().map(|e| {
        let mut args = e.args;
        // clangd learns the target by asking the compiler, and GCC refuses to be told one.
        if drivers.contains(Path::new(&args[0])) {
            args.retain(|a| !a.starts_with("--target="));
        }
        args.push(text(&e.file));
        json!({ "directory": text(&project.root), "file": text(&e.file), "arguments": args })
    }).collect();
    write_if_changed(&dir.join(DATABASE), &(serde_json::to_string_pretty(&list)? + "\n"))?;
    Ok(Flags { dir, drivers: drivers.into_iter().collect(), real, note })
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn simulator_args(project: &Project, dir: &Path, c: bool) -> Vec<String> {
    let compiler = if c { find(&["cc", "gcc", "clang"], &[]) } else { find(&["c++", "g++", "clang++"], &[]) };
    let mut args = vec![compiler.map_or(if c { "clang" } else { "clang++" }.into(), |p| text(&p))];
    args.extend([if c { "-std=gnu17" } else { "-std=gnu++17" }, "-Wall", "-Wno-unused"].map(Into::into));
    args.extend(sim::board_flags(project.board));
    args.extend([format!("-I{}", text(&dir.join(sim::ABSENT))), format!("-I{}", text(dir))]);
    let mut folders = vec![project.root.join("include"), project.root.join("src")];
    for lib in std::fs::read_dir(project.root.join("lib")).into_iter().flatten().flatten() {
        folders.extend([lib.path(), lib.path().join("src"), lib.path().join("include")]);
    }
    args.extend(folders.iter().filter(|f| f.is_dir()).map(|f| format!("-I{}", text(f))));
    // The real libraries first, and then Solder's own versions of some.
    args.extend(crate::libraries::folders(project).iter().flat_map(|f| ["-isystem".to_string(), text(f)]));
    args.extend(["-idirafter".into(), text(&dir.join("libraries"))]);
    args
}

/// What the Arduino builder does to a sketch, done with flags so that the file
/// itself, and with it every line number, stays the same.
fn sketch_args(path: &Path, sources: &[(PathBuf, String)], dir: &Path) -> Result<Vec<String>> {
    let folder = path.parent().unwrap_or(path);
    let mut tabs: Vec<&(PathBuf, String)> =
        sources.iter().filter(|(p, _)| p.parent() == Some(folder) && p.extension().is_some_and(|e| e == "ino")).collect();
    // The file named after the folder comes first, the rest follow by name.
    tabs.sort_by_key(|(p, _)| (p.file_stem() != folder.file_name(), p.clone()));
    let declared: String = tabs.iter().map(|(_, t)| sim::declarations(t).replace(';', ";\n")).collect();
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let header = dir.join(format!("{name}.ino.h"));
    write_if_changed(&header, &format!("#pragma once\n#include <Arduino.h>\n{declared}"))?;
    let mut args = vec!["-x".into(), "c++".into(), "-include".into(), text(&header)];
    for (p, _) in tabs.iter().take_while(|(p, _)| p != path) {
        args.extend(["-include".into(), text(p)]);
    }
    Ok(args)
}

/// Reads a database written by a build tool. Unusable entries are left out.
fn read(path: &Path, root: &Path) -> Vec<Entry> {
    let list: Vec<Value> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut entries: Vec<Entry> = list.iter().filter_map(|e| {
        let dir = root.join(e["directory"].as_str().unwrap_or(""));
        let file = dir.join(e["file"].as_str()?);
        let args = match e["arguments"].as_array() {
            Some(a) => a.iter().filter_map(|a| Some(a.as_str()?.to_string())).collect(),
            None => split(e["command"].as_str()?),
        };
        Some(Entry { args: clean(args, &dir, &file)?, file })
    }).collect();
    // PlatformIO gives the compiler's folder for the project's files and leaves it out for the framework's.
    let folder = entries.iter().find_map(|e| Some(Path::new(&e.args[0])).filter(|c| c.is_absolute())?.parent()).map(Path::to_path_buf);
    for e in &mut entries {
        if let Some(folder) = folder.as_ref().filter(|_| Path::new(&e.args[0]).is_relative()) {
            e.args[0] = text(&folder.join(&e.args[0]));
        }
    }
    // The packages may have been removed or updated since.
    entries.retain(|e| Path::new(&e.args[0]).is_file());
    entries
}

/// Only Espressif's own compilers, and none that came with the project: clangd
/// runs them, and opening a downloaded project must not run its programs.
fn is_esp_compiler(path: &Path, root: &Path) -> bool {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let known = (name.starts_with("xtensa-esp") || name.starts_with("riscv32-esp")) && (name.ends_with("-gcc") || name.ends_with("-g++"));
    let outside = crate::disk::canonicalize(path).is_ok_and(|p| !p.starts_with(root));
    path.is_absolute() && known && outside
}

/// Splits a command the way a shell does.
fn split(command: &str) -> Vec<String> {
    let (mut out, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (Some(q), c) if q == c => quote = None,
            // Backslashes also separate folders on Windows, so only these escape.
            (None | Some('"'), '\\') if chars.peek().is_some_and(|n| matches!(n, '"' | '\\' | '\'' | ' ' | '$')) => {
                word.get_or_insert_default().extend(chars.next());
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// Removes the output, the input and what only Espressif's GCC understands.
fn clean(args: Vec<String>, dir: &Path, file: &Path) -> Option<Vec<String>> {
    const GCC_ONLY: &[&str] = &["-mlongcalls", "-mno-longcalls", "-mtext-section-literals", "-mfix-esp32-psram", "-mdisable-hardware-atomics",
        "-mno-target-align", "-mauto-litpools", "-mtune=esp", "-mdynconfig", "-fstrict-volatile-bitfields", "-fno-tree-switch-conversion",
        "-fno-shrink-wrap", "-freorder-blocks", "-fipa", "-fno-ipa", "-flto", "-fno-lto", "-fno-fat-lto", "-ffat-lto", "-fuse-linker-plugin",
        "-fno-printf-return-value", "-fanalyzer", "-fno-analyzer", "-fno-use-linker-plugin", "-specs", "--specs", "-Wa,", "-Wl,", "-Wp,", "-Werror"];
    let mut expanded = Vec::new();
    for a in args {
        // ESP-IDF keeps part of its flags in files.
        match a.strip_prefix('@').and_then(|f| std::fs::read_to_string(dir.join(f)).ok()) {
            Some(more) => expanded.extend(split(&more)),
            None => expanded.push(a),
        }
    }
    let mut it = expanded.into_iter();
    let compiler = it.next()?;
    let target = Path::new(&compiler).file_name()?.to_string_lossy().split("-esp").next()?.to_string();
    let mut out = vec![compiler];
    if matches!(target.as_str(), "xtensa" | "riscv32") {
        out.push(format!("--target={target}-esp-elf"));
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "-MF" | "-MT" | "-MQ" => drop(it.next()),
            "-c" | "-MMD" | "-MD" | "-MP" => {}
            f if !f.starts_with('-') && dir.join(f) == file => {}
            f if GCC_ONLY.iter().any(|g| f.starts_with(g)) => {}
            _ => out.push(a),
        }
    }
    // The rest of what clang does not know is not the user's mistake.
    out.extend(["-Wno-unknown-warning-option", "-ferror-limit=0"].map(Into::into));
    Some(out)
}

/// Asks PlatformIO for the flags of a project that has just been built, unless
/// nothing that decides them has changed. Returns whether there are new ones.
///
/// Only after a build that the user started: this runs the project's own scripts,
/// with the same `variables` of the user that the build got.
pub fn from_platformio(project: &Project, pio: Option<&Path>, variables: &[(String, String)], started: impl FnOnce(u32)) -> Result<bool> {
    let dir = project.root.join(DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(project.root.join(".solder/.gitignore"), "*\n")?;
    let env = built_env(&project.root);
    let key = key(project, env.as_deref());
    let (raw, key_file) = (dir.join(RAW), dir.join(KEY));
    if std::fs::read_to_string(&key_file).is_ok_and(|k| k == key) && !read(&raw, &project.root).is_empty() {
        return Ok(false);
    }
    // PlatformIO would put its database in the project's root. A script can say otherwise,
    // and the environment can name one without a change to platformio.ini.
    // It writes a copy first, so that a cancelled run leaves the old one usable.
    let (script, fresh) = (dir.join("database.py"), dir.join("platformio.new.json"));
    write_if_changed(&script, &format!("Import(\"env\")\nenv.Replace(COMPILATIONDB_PATH={})\n", json!(text(&fresh))))?;
    let pio = match pio {
        Some(p) => p.into(),
        None => crate::toolchain::platformio().map_err(|m| anyhow::anyhow!("{} is not installed. {}", m.tool, m.install))?,
    };
    let mut extra = text(&script);
    if let Some(theirs) = std::env::var("PLATFORMIO_EXTRA_SCRIPTS").ok().filter(|s| !s.is_empty()) {
        extra = format!("{theirs}\n{extra}");
    }
    let mut cmd = crate::toolchain::command(pio);
    cmd.arg("run").args(env.iter().flat_map(|e| ["-e", e.as_str()])).args(["-t", "compiledb"])
        .envs(variables.iter().map(|(k, v)| (k, v))).current_dir(&project.root).env("PLATFORMIO_EXTRA_SCRIPTS", extra)
        // The script counts as a changed setting, and PlatformIO then empties the
        // build folder. In a folder of its own that costs the user nothing.
        .env("PLATFORMIO_BUILD_DIR", dir.join("build"))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let _ = std::fs::remove_file(&fresh);
    let child = cmd.spawn()?;
    started(child.id());
    let out = child.wait_with_output()?;
    if !out.status.success() || read(&fresh, &project.root).is_empty() {
        let why = String::from_utf8_lossy(&out.stderr);
        bail!("{}", why.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("PlatformIO listed no files"));
    }
    std::fs::rename(fresh, raw)?;
    std::fs::write(key_file, key)?;
    Ok(true)
}

/// The environment built last, for projects that have several.
fn built_env(root: &Path) -> Option<String> {
    let ini = std::fs::read_to_string(root.join("platformio.ini")).ok()?;
    std::fs::read_dir(root.join(".pio/build")).ok()?.flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let known = ini.lines().any(|l| l.trim().strip_prefix("[env:").and_then(|l| l.split(']').next()) == Some(&name));
            let newest = std::fs::read_dir(e.path()).ok()?.flatten().filter_map(|f| f.metadata().ok()?.modified().ok()).max()?;
            known.then_some((newest, name))
        })
        .max().map(|(_, name)| name)
}

/// Changes with the build settings, the list of files and what they include.
fn key(project: &Project, env: Option<&str>) -> String {
    let mut h = std::hash::DefaultHasher::new();
    env.hash(&mut h);
    std::fs::read(project.root.join("platformio.ini")).unwrap_or_default().hash(&mut h);
    for (path, text) in project.sources().iter().filter(|(p, _)| is_source(p)) {
        path.hash(&mut h);
        text.lines().filter(|l| l.trim_start().starts_with("#include")).for_each(|l| l.hash(&mut h));
    }
    format!("{:016x}", h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_split_like_a_shell() {
        assert_eq!(split(r#"g++ -DA=\"x\" "-I/a b" '-DB="y z"'  -DC="" C:\x\y.cpp"#),
            ["g++", "-DA=\"x\"", "-I/a b", "-DB=\"y z\"", "-DC=", r"C:\x\y.cpp"]);
    }

    #[test]
    fn gcc_only_flags_and_the_output_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("more"), "-mlongcalls -DMORE").unwrap();
        let args = split("/t/xtensa-esp32-elf-g++ -o a.o -c -mlongcalls -fipa-pta -Werror=all -std=gnu++2a @more -Iinclude src/a.cpp");
        let out = clean(args, dir.path(), &dir.path().join("src/a.cpp")).unwrap();
        assert_eq!(out[..5], ["/t/xtensa-esp32-elf-g++", "--target=xtensa-esp-elf", "-std=gnu++2a", "-DMORE", "-Iinclude"]);
        assert!(!out.iter().any(|a| a.contains("a.cpp") || a == "a.o"));
    }

    #[test]
    fn a_compiler_inside_the_project_is_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::disk::canonicalize(dir.path()).unwrap();
        let bin = root.join("riscv32-esp-elf-g++");
        std::fs::write(&bin, "").unwrap();
        assert!(!is_esp_compiler(&bin, &root));
        assert!(is_esp_compiler(&bin, &root.join("project")));
        assert!(!is_esp_compiler(Path::new("/bin/sh"), &root));
    }
}
