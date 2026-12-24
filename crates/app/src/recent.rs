//! Recently opened projects, kept in the user's config folder.

use std::path::{Path, PathBuf};

const MAX: usize = 6;

fn file() -> Option<PathBuf> {
    let dir = if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        std::env::home_dir()?.join("Library/Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(std::env::home_dir()?.join(".config")))?
    };
    Some(dir.join("solder/recent.json"))
}

pub fn load() -> Vec<PathBuf> {
    let paths: Vec<PathBuf> = file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    paths.into_iter().filter(|p| p.is_dir()).collect()
}

/// Losing this list is harmless, so failures are ignored.
pub fn add(path: &Path) {
    let mut paths = load();
    paths.retain(|p| p != path);
    paths.insert(0, path.to_path_buf());
    paths.truncate(MAX);
    if let (Some(file), Ok(json)) = (file(), serde_json::to_string_pretty(&paths)) {
        let _ = std::fs::create_dir_all(file.parent().unwrap());
        let _ = std::fs::write(file, json);
    }
}
