//! Keeps the user's passwords and keys away from everything a tool starts.
//!
//! Taking a variable out of the environment is not enough: the system keeps the
//! text a process was started with, and other programs of the same user can
//! read it (`ps -E` on macOS, `/proc/PID/environ` on Linux). So Solder starts
//! itself again with a clean environment, in the same process.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// What compilers, build tools, the terminal, the network and the keychain
/// need. A list of what may stay cannot miss a secret with an unusual name.
const KEPT: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "PWD", "TMPDIR", "TEMP", "TMP", "TZ", "LANG", "LANGUAGE", "TERM", "COLORTERM", "NO_COLOR",
    "COLUMNS", "LINES", "TERM_PROGRAM", "DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
    "CC", "CXX", "AR", "LD", "CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "CPATH", "LIBRARY_PATH", "LD_LIBRARY_PATH", "PKG_CONFIG_PATH", "LIBCLANG_PATH",
    "SDKROOT", "DEVELOPER_DIR", "MACOSX_DEPLOYMENT_TARGET", "VIRTUAL_ENV", "CONDA_PREFIX", "OPENOCD_SCRIPTS",
    "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "SSL_CERT_FILE", "SSL_CERT_DIR",
    "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PATHEXT", "OS", "USERNAME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH", "PUBLIC",
    "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432", "COMMONPROGRAMFILES", "NUMBER_OF_PROCESSORS", "MSYSTEM",
];
const FAMILIES: &[&str] = &["LC_", "XDG_", "SOLDER_", "PLATFORMIO_", "ARDUINO_", "IDF_", "ESP_", "CARGO", "RUST", "PYTHON", "NIX_", "PROCESSOR_"];
/// Not even from the families above, such as CARGO_REGISTRY_TOKEN.
const SECRET: &[&str] = &["KEY", "TOKEN", "SECRET", "PASS", "CREDENTIAL", "AUTH"];

/// No more than fits in a pipe, since nobody reads it before the restart.
const LONGEST: usize = 4096;
const ROOM: usize = 12_000;

/// What a window needs besides. `XAUTHORITY` is the path of a file.
const WINDOW: &[&str] = &["XAUTHORITY", "XMODIFIERS", "GTK_IM_MODULE", "QT_IM_MODULE", "XCURSOR_THEME", "XCURSOR_SIZE", "DRI_PRIME"];
const GRAPHICS: &[&str] = &["VK_", "MESA_", "LIBGL_", "__NV_", "__GLX_", "__EGL_"];

fn stays_for_window(name: &str) -> bool {
    WINDOW.contains(&name) || stays(name) || GRAPHICS.iter().any(|f| name.starts_with(f)) && !SECRET.iter().any(|w| name.contains(w))
}

fn stays(name: &str) -> bool {
    let n = name.to_uppercase();
    (KEPT.contains(&n.as_str()) || FAMILIES.iter().any(|f| n.starts_with(f))) && !SECRET.iter().any(|w| n.contains(w))
}

/// Leaves every variable behind that build tools do not need, for good, and
/// returns the values of those in `carry`. Call it first in `main`, while there
/// is one thread. On Unix the program begins a second time, and only then does
/// this return.
pub fn start_clean(carry: &[&str]) -> Result<Vec<Option<String>>> {
    let text = system::restart(&|| {
        let text = serde_json::to_string(&values(carry))?;
        if text.len() > LONGEST {
            bail!("{} is too long for a key.", carry.join(" or "));
        }
        Ok(text)
    }, stays)?;
    Ok(serde_json::from_str(&text)?)
}

fn values(names: &[&str]) -> Vec<Option<String>> {
    names.iter().map(|n| std::env::var(n).ok()).collect()
}

/// The variables that [`start_clean_app`] took out of the environment. They
/// can hold passwords, so this cannot be printed.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rest {
    /// Not those in `carry`.
    pub kept: Vec<(String, String)>,
    /// Names of those that found no room.
    pub lost: Vec<String>,
}

/// [`start_clean`] for the desktop app. It keeps what a window needs as well,
/// and hands back the rest, because the user's own builds may use a variable
/// of theirs, as in `${sysenv.WIFI_PASS}`. Only pass it to what the user started.
pub fn start_clean_app(carry: &[&str]) -> Result<(Vec<Option<String>>, Rest)> {
    let text = system::restart(&|| {
        let mut all: Vec<(String, String)> = std::env::vars_os().filter_map(|(n, v)| Some((n.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(n, _)| !stays_for_window(n) && !carry.contains(&n.as_str())).collect();
        let (values, mut rest) = (values(carry), Rest::default());
        // A pipe holds little, so the longest wait outside.
        all.sort_by_key(|(n, v)| n.len() + v.len());
        for (name, value) in all {
            rest.kept.push((name, value));
            if serde_json::to_string(&(&values, &rest))?.len() > ROOM {
                rest.lost.extend(rest.kept.pop().map(|v| v.0).filter(|n| n.len() < 100));
            }
        }
        rest.lost.truncate(20);
        Ok(serde_json::to_string(&(&values, &rest))?)
    }, stays_for_window)?;
    Ok(serde_json::from_str(&text)?)
}

#[cfg(unix)]
mod system {
    use anyhow::{Context, Result};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;

    /// Tells the second start where the pipe with the values is.
    const PIPE: &str = "SOLDER_CLEAN_START";

    /// Begins again with the variables that `stay`. What `carried` gave the
    /// first time is returned the second time.
    pub fn restart(carried: &dyn Fn() -> Result<String>, stay: fn(&str) -> bool) -> Result<String> {
        if let Some(text) = std::env::var_os(PIPE) {
            // SAFETY: the caller promises that there is one thread.
            unsafe { std::env::remove_var(PIPE) };
            let fd = text.to_str().and_then(|t| t.parse::<i32>().ok()).filter(|fd| *fd > 2).context("SOLDER_CLEAN_START is for Solder's own use")?;
            // SAFETY: the first start opened this handle for us, and nothing else owns it.
            let pipe = unsafe { std::fs::File::from_raw_fd(fd) };
            let mut text = String::new();
            pipe.take(1 << 16).read_to_string(&mut text).context("SOLDER_CLEAN_START is for Solder's own use")?;
            return Ok(text);
        }
        let text = carried()?;
        let (reader, mut writer) = std::io::pipe()?;
        // A full pipe would be waited for in vain, so that has to be an error.
        // SAFETY: the handle is open.
        unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        writer.write_all(text.as_bytes())?;
        drop(writer);
        // SAFETY: the handle is open. Its copy survives the restart, unlike the original.
        let fd = unsafe { libc::dup(reader.as_raw_fd()) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut args = std::env::args_os();
        let mut again = std::process::Command::new(std::env::current_exe()?);
        if let Some(name) = args.next() {
            again.arg0(name);
        }
        let kept = std::env::vars_os().filter(|(n, _)| n.to_str().is_some_and(stay));
        let e = again.args(args).env_clear().envs(kept).env(PIPE, fd.to_string()).exec();
        // Going on would leave the keys readable, so this has to end here.
        Err(e).context("Solder could not start again without your keys in its environment")
    }
}

/// Windows shows other programs the environment as it is now.
#[cfg(not(unix))]
mod system {
    pub fn restart(carried: &dyn Fn() -> anyhow::Result<String>, stay: fn(&str) -> bool) -> anyhow::Result<String> {
        let text = carried()?;
        for (name, _) in std::env::vars_os() {
            if !name.to_str().is_some_and(stay) {
                // SAFETY: the caller promises that there is one thread.
                unsafe { std::env::remove_var(&name) };
            }
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_tools_need_stays_in_the_environment() {
        for name in ["PATH", "HOME", "LC_ALL", "IDF_PATH", "CARGO_HOME", "https_proxy", "PLATFORMIO_CORE_DIR", "Path"] {
            assert!(stays(name), "{name}");
        }
        for name in ["OPENAI_API_KEY", "CARGO_REGISTRY_TOKEN", "PLATFORMIO_AUTH_TOKEN", "DATABASE_URL", "PGPASS", "SSH_AUTH_SOCK", "SOLDER_ASSISTANT_KEY", "WIFI"] {
            assert!(!stays(name), "{name}");
        }
    }

    #[test]
    fn a_window_finds_its_screen_but_gets_no_secrets() {
        for name in ["XAUTHORITY", "VK_ICD_FILENAMES", "PATH", "XDG_RUNTIME_DIR"] {
            assert!(stays_for_window(name), "{name}");
        }
        for name in ["OPENAI_API_KEY", "XDG_ACTIVATION_TOKEN", "VK_TOKEN", "WIFI_PASS", "xauthority"] {
            assert!(!stays_for_window(name), "{name}");
        }
        assert!(!stays("XAUTHORITY"), "the terminal does without");
    }

    #[test]
    #[cfg(unix)]
    fn the_app_gets_the_users_other_variables_back_but_no_program_sees_them() {
        const ME: &str = "agent::environment::tests::the_app_gets_the_users_other_variables_back_but_no_program_sees_them";
        if std::env::var_os("SOLDER_TEST_CLEAN").is_some() {
            let (values, rest) = start_clean_app(&["OPENAI_API_KEY"]).unwrap();
            assert_eq!(values, [Some("leak-me-123".to_string())]);
            assert!(rest.kept.contains(&("WIFI_PASS".into(), "leak-me-456".into())));
            assert!(rest.lost == ["HUGE"] && !rest.kept.iter().any(|v| v.0 == "OPENAI_API_KEY"));
            assert!(["WIFI_PASS", "HUGE", "OPENAI_API_KEY"].iter().all(|n| std::env::var_os(n).is_none()) && std::env::var_os("PATH").is_some());
            println!("CLEAN");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", ME, "--nocapture"])
            .env("SOLDER_TEST_CLEAN", "1").env("OPENAI_API_KEY", "leak-me-123").env("WIFI_PASS", "leak-me-456").env("HUGE", "x".repeat(100_000)).output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("CLEAN"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    /// Runs this test again as a program of its own, since it replaces itself.
    #[test]
    #[cfg(unix)]
    fn a_key_is_gone_from_the_process_and_still_reaches_solder() {
        const ME: &str = "agent::environment::tests::a_key_is_gone_from_the_process_and_still_reaches_solder";
        if std::env::var_os("SOLDER_TEST_CLEAN").is_some() {
            let values = start_clean(&["OPENAI_API_KEY", "NOT_SET"]).unwrap();
            assert_eq!(values, [Some("leak-me-123".to_string()), None]);
            assert!(std::env::var_os("ODD_NAME").is_none());
            let me = std::process::id().to_string();
            // What another program of this user sees.
            let seen = if cfg!(target_os = "macos") {
                let out = std::process::Command::new("/bin/ps").args(["-Eww", "-o", "command=", "-p", &me]).output().unwrap();
                String::from_utf8_lossy(&out.stdout).into_owned()
            } else {
                std::fs::read_to_string(format!("/proc/{me}/environ")).unwrap()
            };
            assert!(seen.contains("SOLDER_TEST_CLEAN") && !seen.contains("leak-me"), "{seen}");
            println!("CLEAN");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", ME, "--nocapture"])
            .env("SOLDER_TEST_CLEAN", "1").env("OPENAI_API_KEY", "leak-me-123").env("ODD_NAME", "leak-me-456").output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("CLEAN"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}
