//! Understands compiler output, upload failures and ESP32 crash messages.

use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub use crate::pins::Severity;

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub path: PathBuf,
    /// Zero-based.
    pub line: u32,
    pub column: u32,
    pub severity: Severity,
    pub message: String,
}

static LOCATED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<path>(?:[A-Za-z]:)?[^:]+):(?P<line>\d+):(?:(?P<col>\d+):)?\s*(?P<sev>fatal error|error|warning)(?P<code>\[\w+\])?:\s*(?P<msg>.+)$").unwrap()
});
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").unwrap());
static PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:\(|\s)(\d{1,3})(?:\.\d+)?\s?%\)?").unwrap());
static USAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(RAM|Flash):.*\(used (\d+) bytes from (\d+) bytes\)").unwrap()
});

/// Characters that a person cannot see, or that change what is around them.
pub fn deceives(c: char) -> bool {
    c.is_control() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// Somebody else's words on one line that is not too long.
pub fn tame(text: &str, most: usize) -> String {
    let mut out: String = text.chars().take(most).map(|c| if c.is_whitespace() { ' ' } else if deceives(c) { '\u{fffd}' } else { c }).collect();
    if text.chars().nth(most).is_some() {
        out.push('…');
    }
    out
}

pub fn strip_ansi(line: &str) -> String {
    ANSI.replace_all(line, "").into_owned()
}

/// Parses gcc-style locations, which `cargo --message-format short` also uses.
pub fn parse(line: &str) -> Option<Diagnostic> {
    let c = LOCATED.captures(line)?;
    let number = |n: &str| c.name(n).and_then(|m| m.as_str().parse::<u32>().ok());
    Some(Diagnostic {
        path: PathBuf::from(c["path"].trim()),
        line: number("line")?.saturating_sub(1),
        column: number("col").unwrap_or(1).saturating_sub(1),
        severity: if &c["sev"] == "warning" { Severity::Warning } else { Severity::Error },
        message: c["msg"].to_string(),
    })
}

/// Like [`parse`], but only for files the user can fix, with a full path.
/// Libraries, the framework and generated files are left out.
pub fn in_project(line: &str, root: &Path) -> Option<Diagnostic> {
    let mut d = parse(line)?;
    d.path = root.join(&d.path);
    let generated = [".pio", ".solder"].iter().any(|dir| d.path.starts_with(root.join(dir)));
    (d.path.starts_with(root) && !generated && crate::disk::is_file(&d.path)).then_some(d)
}

/// Upload progress, 0 to 100.
pub fn progress(line: &str) -> Option<u8> {
    if !line.trim_start().starts_with("Writing at") {
        return None;
    }
    PERCENT.captures(line)?[1].parse().ok().filter(|p| *p <= 100)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub ram: Option<(u64, u64)>,
    pub flash: Option<(u64, u64)>,
}

impl Usage {
    pub fn update(&mut self, line: &str) {
        if let Some(c) = USAGE.captures(line)
            && let (Ok(used), Ok(total)) = (c[2].parse(), c[3].parse())
        {
            match &c[1] {
                "RAM" => self.ram = Some((used, total)),
                _ => self.flash = Some((used, total)),
            }
        }
    }
}

/// Plain-language help for messages that usually send people to a forum.
pub fn explain(line: &str) -> Option<&'static str> {
    const HINTS: &[(&str, &str)] = &[
        ("Wrong boot mode detected", "The board did not enter the bootloader. Hold BOOT, tap RESET, then upload again."),
        ("Failed to connect to ESP32", "The board did not answer. Hold BOOT while the upload starts, and check that the cable carries data, not just power."),
        ("No serial data received", "The board did not answer. Hold BOOT while the upload starts, and check that the cable carries data, not just power."),
        ("Permission denied: '/dev/tty", "Your user cannot open the serial port. On Linux run: sudo usermod -aG dialout $USER, then log out and in."),
        ("Brownout detector was triggered", "The supply voltage dipped. Motors and servos need their own supply, sharing only ground with the board. A 470 µF capacitor across 5V helps with WiFi peaks."),
        ("Task watchdog got triggered", "A loop ran for seconds without yielding. Add delay(1) or yield() inside long loops."),
        ("Interrupt wdt timeout", "An interrupt handler ran too long. Set a flag in the handler and do the work in loop()."),
        ("LoadProhibited", "The code read through a bad pointer, often an object used before begin() or an array index out of range."),
        ("StoreProhibited", "The code wrote through a bad pointer, often an object used before begin() or an array index out of range."),
        ("Stack canary watchpoint", "A task ran out of stack. Give it a larger stack in xTaskCreate, or move big local arrays to global scope."),
        ("stack overflow in task", "A task ran out of stack. Give it a larger stack in xTaskCreate, or move big local arrays to global scope."),
        ("Cache disabled but cached memory region accessed", "An interrupt handler used code in flash. Mark the handler IRAM_ATTR."),
        ("invalid header: 0xffffffff", "The flash is empty or unreadable. Upload a sketch; if this persists, check that nothing pulls GPIO12 high."),
        ("DOWNLOAD_BOOT", "The board is waiting in the bootloader because the BOOT pin is low. Release BOOT and press RESET."),
        ("waiting for download", "The board is waiting in the bootloader because the BOOT pin is low. Release BOOT and press RESET."),
        ("region `dram0_0_seg' overflowed", "Static RAM is full. Mark large tables const, or allocate big buffers with malloc."),
        ("region `iram0_0_seg' overflowed", "Instruction RAM is full. Remove IRAM_ATTR from functions that are not interrupt handlers."),
        ("toolchain 'esp' is not installed", "This chip needs the Espressif Rust toolchain. Run: cargo install espup && espup install"),
    ];
    HINTS.iter().find(|(needle, _)| line.contains(needle)).map(|(_, hint)| *hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gcc_rustc_and_windows_paths() {
        let d = parse("src/main.cpp:12:5: error: 'foo' was not declared in this scope").unwrap();
        assert_eq!((d.path.to_str().unwrap(), d.line, d.column), ("src/main.cpp", 11, 4));
        let d = parse("src/main.rs:3:9: error[E0425]: cannot find value `x`").unwrap();
        assert_eq!(d.message, "cannot find value `x`");
        let d = parse(r"C:\proj\main.cpp:7: warning: unused").unwrap();
        assert_eq!((d.path.to_str().unwrap(), d.line, d.severity), (r"C:\proj\main.cpp", 6, Severity::Warning));
        assert!(parse("Compiling .pio/build/main.cpp.o").is_none());
        assert!(parse("src/main.cpp:12:5: note: declared here").is_none());
    }

    #[test]
    fn progress_and_usage() {
        assert_eq!(progress("Writing at 0x00010000... (42 %)"), Some(42));
        assert_eq!(progress("RAM:   [=  ]  6.5% (used 21416 bytes from 327680 bytes)"), None);
        let mut u = Usage::default();
        u.update("RAM:   [=         ]   6.5% (used 21416 bytes from 327680 bytes)");
        u.update("Flash: [==        ]  20.1% (used 263000 bytes from 1310720 bytes)");
        assert_eq!(u.ram, Some((21416, 327680)));
        assert_eq!(u.flash, Some((263000, 1310720)));
    }

    #[test]
    fn ansi_and_hints() {
        assert_eq!(strip_ansi("\x1b[1;31merror\x1b[0m: x"), "error: x");
        assert!(explain("Guru Meditation Error: Core 1 panic'ed (LoadProhibited).").unwrap().contains("pointer"));
        assert!(explain("all good").is_none());
    }
}
