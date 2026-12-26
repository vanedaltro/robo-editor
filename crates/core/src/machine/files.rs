//! The machine's file and the code beside it.

use super::write::{Clock, MARK, Written, write};
use super::{Machine, check, is_file};
use crate::disk;
use crate::project::{Kind, Project};
use std::path::{Path, PathBuf};

pub fn clock(project: Option<&Project>) -> Clock {
    if project.is_some_and(|p| p.kind == Kind::EspIdf) { Clock::EspIdf } else { Clock::Arduino }
}

fn origin(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().replace(['\n', '\r'], " ")
}

fn is_made_from(text: &str, origin: &str) -> bool {
    text.strip_prefix(MARK).is_some_and(|rest| rest.starts_with(&format!("{origin}. ")))
}

/// Writes the code beside the machine's file and returns the files. Nothing is written if the
/// machine has mistakes, or where a file is that Solder did not make.
pub fn generate(path: &Path, m: &Machine, clock: Clock) -> Result<Vec<PathBuf>, String> {
    let findings = check::check(m);
    if let Some(f) = findings.iter().find(|f| !check::is_sound(std::slice::from_ref(f))) {
        return Err(format!("No code was written. {}", f.message));
    }
    let (folder, origin) = (path.parent().unwrap_or(Path::new("")), origin(path));
    let made = write(m, &origin, clock, false);
    let mut out = Vec::new();
    let mut waiting = Vec::new();
    for (name, text) in made.files() {
        let file = folder.join(name);
        // A link could lead anywhere, also when nothing is there yet.
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink()) {
            return Err(format!("No code was written, because {name} is a link. Give the machine another name."));
        }
        if disk::is_file(&file) {
            let old = disk::read_to_string(&file).unwrap_or_default();
            if !old.starts_with(MARK) {
                return Err(format!("No code was written, because {name} is already there and is not Solder's. Give the machine another name."));
            }
            if !is_made_from(&old, &origin) {
                return Err(format!("No code was written, because {name} belongs to another machine. Give one of them another name."));
            }
            // Git may have changed the line ends on Windows, which is no reason to write it again.
            if old.replace("\r\n", "\n") == *text {
                out.push(file);
                continue;
            }
        }
        waiting.push((file, text));
    }
    for (file, text) in waiting {
        disk::write(&file, text).map_err(|e| format!("Cannot write {}: {e}", file.display()))?;
        out.push(file);
    }
    Ok(out)
}

/// The machine that a file of code was made from, if that is still there.
pub fn source_of(file: &Path, text: &str) -> Option<PathBuf> {
    let (origin, _) = text.strip_prefix(MARK)?.lines().next()?.split_once(". Change the machine there")?;
    let path = file.with_file_name(origin);
    (is_file(&path) && disk::is_file(&path)).then_some(path)
}

/// Files made from this machine under an older name or in the other language. They would
/// define the same things again.
pub fn left_over(path: &Path, m: &Machine) -> Vec<PathBuf> {
    let now = write(m, &origin(path), Clock::Arduino, false);
    let is_now = |p: &Path| now.files().iter().any(|f| p.file_name().is_some_and(|n| n == f.0.as_str()));
    made_from(path).into_iter().filter(|p| !is_now(p)).collect()
}

/// All code that was made from a machine's file.
pub fn made_from(path: &Path) -> Vec<PathBuf> {
    let (folder, origin) = (path.parent().unwrap_or(Path::new("")), origin(path));
    // A file named without a folder is in this one.
    let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
    let Ok(all) = disk::read_dir(folder) else { return Vec::new() };
    all.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| ["h", "c", "cpp"].iter().any(|x| e == *x)))
        .filter(|p| disk::read_to_string(p).is_ok_and(|t| is_made_from(&t, &origin)))
        .collect()
}

/// Writes the code and takes away what an older name left.
pub fn update(path: &Path, m: &Machine, clock: Clock) -> Result<Vec<PathBuf>, String> {
    let out = generate(path, m, clock)?;
    for old in left_over(path, m) {
        let _ = disk::remove_file(&old);
    }
    Ok(out)
}

/// The machines of a project, with those that cannot be read left out.
pub fn machines(project: &Project) -> Vec<(PathBuf, Machine)> {
    project.sources_of(is_file).into_iter().filter_map(|(p, text)| Some((p, Machine::from_text(&text).ok()?))).collect()
}

/// For the simulator: the source files of machines that also say when their state changes,
/// in place of those that are exactly what Solder wrote.
pub fn watched(project: &Project) -> Vec<(PathBuf, String)> {
    let clock = clock(Some(project));
    machines(project).into_iter().filter(|(_, m)| check::is_sound(&check::check(m))).filter_map(|(path, m)| {
        let origin = origin(&path);
        let Written { source: (name, plain), .. } = write(&m, &origin, clock, false);
        let file = path.with_file_name(name);
        let now = disk::read_to_string(&file).ok()?;
        (now.replace("\r\n", "\n") == plain).then(|| (file, write(&m, &origin, clock, true).source.1))
    }).collect()
}

/// Where a new machine goes: beside the program.
pub fn folder(project: &Project) -> PathBuf {
    project.main_file().and_then(|f| f.parent().map(Path::to_path_buf)).unwrap_or_else(|| project.root.clone())
}

/// Writes a new machine under a name that is free, with its code.
pub fn create(folder: &Path, mut m: Machine, clock: Clock) -> Result<PathBuf, String> {
    let base = super::write::file_name(&m);
    let name = m.name.clone();
    for n in 1..1000 {
        let (file, class) = if n == 1 { (base.clone(), name.clone()) } else { (format!("{base}{n}"), format!("{name}{n}")) };
        let taken = ["fsm", "h", "cpp", "c"].iter().any(|e| disk::is_file(folder.join(format!("{file}.{e}"))));
        if taken {
            continue;
        }
        m.name = class;
        let path = folder.join(format!("{file}.{}", super::EXTENSION));
        disk::write(&path, m.to_text()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        generate(&path, &m, clock)?;
        return Ok(path);
    }
    Err("There is no free name for the machine.".into())
}
