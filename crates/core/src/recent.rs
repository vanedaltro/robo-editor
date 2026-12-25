//! Recently opened projects and the measuring board, kept in the user's config folder.

use crate::disk;
use std::path::{Path, PathBuf};

const MAX: usize = 6;
const PROJECTS: &str = "recent.json";
const INSTRUMENTS: &str = "instruments.json";

fn file(name: &str) -> Option<PathBuf> {
    let dir = if cfg!(target_family = "wasm") {
        PathBuf::from("/config")
    } else if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        std::env::home_dir()?.join("Library/Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(std::env::home_dir()?.join(".config")))?
    };
    Some(dir.join("solder").join(name))
}

fn read<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    let text = file(name).and_then(|f| disk::read_to_string(f).ok());
    text.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Losing one of these files is harmless, so failures are ignored.
fn write(name: &str, value: &impl serde::Serialize) {
    if let (Some(file), Ok(json)) = (file(name), serde_json::to_string_pretty(value)) {
        let _ = disk::create_dir_all(file.parent().unwrap());
        let _ = disk::write(file, json);
    }
}

pub fn load() -> Vec<PathBuf> {
    let paths: Vec<PathBuf> = read(PROJECTS);
    paths.into_iter().filter(|p| disk::is_dir(p) || disk::is_file(p)).collect()
}

pub fn add(path: &Path) {
    let mut paths = load();
    paths.retain(|p| p != path);
    paths.insert(0, path.to_path_buf());
    paths.truncate(MAX);
    write(PROJECTS, &paths);
}

/// A port that had the measuring board, with its USB ids.
pub type Instrument = (String, u16, u16);

pub fn instruments() -> Vec<Instrument> {
    read(INSTRUMENTS)
}

pub fn keep_instruments(all: &[Instrument]) {
    write(INSTRUMENTS, &all);
}
