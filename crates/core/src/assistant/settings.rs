//! Which model, at which address, and who agreed to send what there.

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const OPENAI: &str = "https://api.openai.com/v1";
/// OpenAI's "go-to model for everyday work, from coding to powering agents".
pub const MODEL: &str = "gpt-6.2-sol";

/// Kept in the user's config folder, never in a project. It holds no key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub model: String,
    pub base_url: String,
    /// Address and project folder of each agreement.
    agreed: Vec<(String, PathBuf)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { model: MODEL.into(), base_url: OPENAI.into(), agreed: Vec::new() }
    }
}

/// `SOLDER_CONFIG_DIR` moves the folder.
pub fn file() -> Option<PathBuf> {
    let base = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = match base("SOLDER_CONFIG_DIR") {
        Some(dir) => dir,
        None if cfg!(windows) => base("APPDATA")?.join("solder"),
        None if cfg!(target_os = "macos") => std::env::home_dir()?.join("Library/Application Support/solder"),
        None => base("XDG_CONFIG_HOME").or_else(|| Some(std::env::home_dir()?.join(".config")))?.join("solder"),
    };
    Some(dir.join("assistant.json"))
}

impl Settings {
    /// The defaults if there is no file. An agreement that cannot be read is asked for again.
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_string_pretty(self)? + "\n").with_context(|| format!("cannot write {}", file.display()))
    }

    /// The address without a slash at the end, if a key may be sent there.
    pub fn address(&self) -> Result<String> {
        let url = self.base_url.trim().trim_end_matches('/');
        let uri: ureq::http::Uri = url.parse().ok().with_context(|| format!("{url} is not an address. OpenAI's is {OPENAI}."))?;
        let (scheme, host) = (uri.scheme_str().unwrap_or(""), uri.host().unwrap_or(""));
        if host.is_empty() || uri.authority().is_some_and(|a| a.as_str().contains('@')) || uri.query().is_some() {
            bail!("{url} is not an address for the assistant. OpenAI's is {OPENAI}.");
        }
        if scheme != "https" && !(scheme == "http" && local(host)) {
            bail!("The address must begin with https://, because the key and your code travel to it. Only this computer itself may use http://.");
        }
        Ok(url.into())
    }

    /// The part of the address that keys are kept under.
    pub fn host(&self) -> Result<String> {
        let uri: ureq::http::Uri = self.address()?.parse()?;
        Ok(uri.authority().map(|a| a.as_str().to_lowercase()).unwrap_or_default())
    }

    /// Whether the model runs on this computer, where no key may be needed.
    pub fn is_local(&self) -> bool {
        self.address().ok().and_then(|a| a.parse::<ureq::http::Uri>().ok()).is_some_and(|u| u.host().is_some_and(local))
    }

    pub fn has_agreed(&self, project: &Path) -> bool {
        self.address().is_ok_and(|a| self.agreed.iter().any(|(address, root)| *address == a && root == project))
    }

    /// Notes that the user agreed to [`Settings::disclosure`] for this project.
    pub fn agree(&mut self, project: &Path) -> Result<()> {
        if !self.has_agreed(project) {
            self.agreed.push((self.address()?, project.into()));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn agreed_none(&mut self) {
        self.agreed.clear();
    }

    /// What to show, in full, before the first request for a project.
    pub fn disclosure(&self, project: &Path) -> Result<String> {
        let to = if self.is_local() { "a server on this computer".to_string() } else if self.address()? == OPENAI { "OpenAI".into() } else { "another server, not OpenAI".into() };
        Ok(format!(
            "To answer, the assistant sends parts of this project to {to} ({}):\n\
             - your questions\n- source files, the circuit, compiler messages and program output\n- measurements and decoded text of signals\n- your API key, to sign in\n\
             It chooses what it needs from {}. Files that look like secrets, such as .env and keys, are left out, but a password written in ordinary code is not recognised.\n\
             The provider's terms and prices apply, and each question costs tokens.",
            self.address()?, project.display()))
    }
}

fn local(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}
