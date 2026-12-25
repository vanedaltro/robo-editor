//! The API key: in the system's keychain or in a variable, nowhere else.

use anyhow::{Result, bail};

const SERVICE: &str = "solder-assistant";
/// The variables that can hold a key, the more particular first.
const OWN: &str = "SOLDER_ASSISTANT_KEY";
const OPENAI: &str = "OPENAI_API_KEY";
/// The only place where `OPENAI_API_KEY` may go. Other programs use it too, so
/// having it set does not mean that another server should get it.
const OPENAI_HOST: &str = "api.openai.com";

/// A key that cannot be printed by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    text: String,
    /// The variable it came from.
    variable: Option<&'static str>,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Key(hidden)")
    }
}

impl Key {
    /// Checks only the form. The errors never repeat what was typed.
    pub fn new(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            bail!("The key is empty.");
        }
        if text.len() < 8 || text.len() > 4096 || !text.bytes().all(|b| b.is_ascii_graphic()) {
            bail!("This does not look like an API key. Copy it again, without spaces or quotes.");
        }
        Ok(Self { text: text.into(), variable: None })
    }

    pub(super) fn expose(&self) -> &str {
        &self.text
    }

    /// Takes the keys, and everything else that build tools do not need, out of
    /// the environment for good. Call it first in `main`, while there is one
    /// thread: see [`crate::agent::start_clean`].
    pub fn take_from_environment() -> Result<Vec<Self>> {
        Ok(Self::named(crate::agent::start_clean(&[OWN, OPENAI])?))
    }

    /// The same for the desktop app, with the other variables that were taken
    /// out: see [`crate::agent::start_clean_app`].
    pub fn take_for_app() -> Result<(Vec<Self>, crate::agent::Rest)> {
        let (values, rest) = crate::agent::start_clean_app(&[OWN, OPENAI])?;
        Ok((Self::named(values), rest))
    }

    fn named(values: Vec<Option<String>>) -> Vec<Self> {
        values.into_iter().zip([OWN, OPENAI]).filter_map(|(v, name)| Some(Self::new(&v?).ok()?.from(name))).collect()
    }

    fn from(self, variable: &'static str) -> Self {
        Self { variable: Some(variable), ..self }
    }

    /// The name of the variable it came from.
    pub fn variable(&self) -> Option<&'static str> {
        self.variable
    }

    /// Whether it may be sent to this host.
    pub fn is_for(&self, host: &str) -> bool {
        self.variable != Some(OPENAI) || host == OPENAI_HOST
    }

    #[cfg(test)]
    pub(super) fn as_from_openai_variable(self) -> Self {
        self.from(OPENAI)
    }
}

/// Where keys are kept, one for each address: a key for OpenAI must not go to
/// another server because the address in the settings changed.
pub trait Store: Send + Sync {
    fn get(&self, host: &str) -> Result<Option<Key>>;
    fn set(&self, host: &str, key: &Key) -> Result<()>;
    /// Whether there was one.
    fn remove(&self, host: &str) -> Result<bool>;
}

/// The keychain of macOS, the credential manager of Windows, or the secret
/// service of a Linux desktop.
pub struct System;

#[cfg(any(target_os = "macos", windows))]
impl Store for System {
    fn get(&self, host: &str) -> Result<Option<Key>> {
        match keyring::Entry::new(SERVICE, host).and_then(|e| e.get_password()) {
            Ok(k) => Ok(Some(Key::new(&k)?)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(refused(e)),
        }
    }
    fn set(&self, host: &str, key: &Key) -> Result<()> {
        keyring::Entry::new(SERVICE, host).and_then(|e| e.set_password(key.expose())).map_err(refused)
    }
    fn remove(&self, host: &str) -> Result<bool> {
        match keyring::Entry::new(SERVICE, host).and_then(|e| e.delete_credential()) {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(e) => Err(refused(e)),
        }
    }
}

/// `keyring::Error` can hold the secret itself, so only its kind is passed on.
#[cfg(any(target_os = "macos", windows))]
fn refused(e: keyring::Error) -> anyhow::Error {
    let why = match e {
        keyring::Error::PlatformFailure(e) | keyring::Error::NoStorageAccess(e) => format!(": {e}"),
        _ => String::new(),
    };
    anyhow::anyhow!("The system's keychain refused{why}. Unlock it and allow Solder, or use the SOLDER_ASSISTANT_KEY variable.")
}

/// `secret-tool` speaks to GNOME Keyring and KWallet. The key goes through a
/// pipe, since arguments are visible to every program.
#[cfg(not(any(target_os = "macos", windows)))]
impl Store for System {
    fn get(&self, host: &str) -> Result<Option<Key>> {
        let (ok, text) = secret_tool(&["lookup", "service", SERVICE, "address", host], None)?;
        if ok && !text.trim().is_empty() { Key::new(&text).map(Some) } else { Ok(None) }
    }
    fn set(&self, host: &str, key: &Key) -> Result<()> {
        let args = ["store", "--label=Solder assistant", "service", SERVICE, "address", host];
        if !secret_tool(&args, Some(key.expose()))?.0 {
            bail!("The system's keyring refused. Unlock it, or use the SOLDER_ASSISTANT_KEY variable.");
        }
        Ok(())
    }
    fn remove(&self, host: &str) -> Result<bool> {
        let there = self.get(host)?.is_some();
        if there && !secret_tool(&["clear", "service", SERVICE, "address", host], None)?.0 {
            bail!("The system's keyring refused. Unlock it and try again.");
        }
        Ok(there)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn secret_tool(args: &[&str], input: Option<&str>) -> Result<(bool, String)> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let child = Command::new("secret-tool").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else {
        bail!("secret-tool is not installed, so the key cannot be kept. Install libsecret-tools (libsecret on Fedora and Arch), or use the SOLDER_ASSISTANT_KEY variable.");
    };
    if let (Some(mut pipe), Some(text)) = (child.stdin.take(), input) {
        pipe.write_all(text.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned()))
}
