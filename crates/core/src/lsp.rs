//! Talks to a language server: clangd for C++ and sketches, rust-analyzer for Rust,
//! slang-server or Verible for Verilog.
//!
//! Positions here count characters, as the editors and the pin checker do. The
//! protocol counts UTF-16 units, so they are converted on the way in and out.

mod clients;
mod flags;

pub use clients::Clients;

use crate::call::{Help, Signature};
use crate::diagnostics::Diagnostic;
use crate::pins::Severity;
use crate::project::{Kind, Project};
use crate::syntax::Language;
use crate::toolchain::kill_tree;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// Zero-based; the column is in characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

pub type Span = std::ops::Range<Position>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Function,
    Variable,
    Type,
    Constant,
    Keyword,
    File,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub detail: String,
    /// Markdown.
    pub doc: String,
    pub kind: Item,
    /// Replaces the text in `span`.
    pub insert: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub path: PathBuf,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    /// Markdown.
    pub text: String,
    pub span: Option<Span>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The server answers now. `real` is false while C++ is checked against the
    /// simulator's headers instead of the project's own libraries.
    Ready { server: &'static str, real: bool },
    /// No help from a server, why, and what to do about it.
    Off { why: String, fix: String },
    /// Something worth a line in the output.
    Note(String),
    /// Everything now known about one file; empty when it is clean.
    Diagnostics(PathBuf, Vec<Diagnostic>),
}

/// What a language server is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Server {
    Cpp,
    Rust,
    Verilog,
}

impl Server {
    /// The one for the project's programs.
    fn of(project: &Project) -> Self {
        if project.kind == Kind::Rust { Server::Rust } else { Server::Cpp }
    }

    pub fn reads(self, path: &Path) -> bool {
        match self {
            Server::Rust => extension(path) == "rs",
            Server::Cpp => matches!(extension(path), "c" | "cc" | "cpp" | "h" | "hpp" | "ino"),
            Server::Verilog => matches!(Language::by_name(path), Language::SystemVerilog | Language::Verilog),
        }
    }

    /// The programs to look for, the better one first.
    fn names(self) -> &'static [&'static str] {
        match self {
            Server::Cpp => &["clangd"],
            Server::Rust => &["rust-analyzer"],
            Server::Verilog => &["slang-server", "verible-verilog-ls"],
        }
    }

    fn variable(self) -> &'static str {
        match self {
            Server::Cpp => "SOLDER_CLANGD",
            Server::Rust => "SOLDER_RUST_ANALYZER",
            Server::Verilog => "SOLDER_VERILOG_SERVER",
        }
    }

    /// The program that the user wants instead.
    fn chosen(self) -> Option<PathBuf> {
        std::env::var_os(self.variable()).filter(|v| !v.is_empty()).map(Into::into)
    }

    /// What there is without it.
    fn without(self) -> &'static str {
        match self {
            Server::Verilog => "Solder's own completion and checks for Verilog go on.",
            _ => "Completion knows only Arduino functions and words in the open file.",
        }
    }
}

type Reply = Box<dyn FnOnce(Result<Value>) + Send>;

struct Doc {
    text: Arc<str>,
    version: i64,
}

#[derive(Default)]
struct State {
    /// Messages for the running server.
    out: Option<Sender<Value>>,
    /// The server has answered `initialize`.
    ready: bool,
    real: bool,
    /// The server's major version, if it is known.
    major: Option<u32>,
    next: i64,
    waiting: HashMap<i64, Reply>,
    docs: BTreeMap<PathBuf, Doc>,
    pid: Option<u32>,
    /// PlatformIO is about to list its flags, or does so as this process.
    listing: bool,
    lister: Option<u32>,
    /// The list is still to be made, or was broken off.
    unlisted: bool,
    /// A build runs, so PlatformIO must not list now.
    building: bool,
    stop: bool,
    reload: bool,
}

struct Inner {
    server: Server,
    project: Project,
    /// The server to use, instead of looking for one.
    program: Option<PathBuf>,
    /// The same for PlatformIO.
    pio: Option<PathBuf>,
    /// For PlatformIO alone, which lists the flags of a build that the user started.
    variables: Vec<(String, String)>,
    state: Mutex<State>,
    wake: Condvar,
    emit: Box<dyn Fn(Event) + Send + Sync>,
}

/// A language server for one project. It is started in the background, started
/// again after a crash, and stopped when this is dropped.
pub struct Client(Arc<Inner>);

/// A question in progress. Dropping it cancels the question.
#[must_use]
pub struct Pending(Weak<Inner>, i64);

impl Drop for Pending {
    fn drop(&mut self) {
        let Some(inner) = self.0.upgrade() else { return };
        let mut s = inner.lock();
        if s.waiting.remove(&self.1).is_some() {
            s.notify("$/cancelRequest", json!({ "id": self.1 }));
        }
    }
}

impl State {
    fn send(&self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        if let Some(out) = &self.out {
            let _ = out.send(message);
        }
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }));
    }

    fn open(&self, path: &Path, doc: &Doc) {
        let language = match extension(path) {
            "rs" => "rust",
            "c" => "c",
            _ if Server::Verilog.reads(path) => Language::by_name(path).name(),
            _ => "cpp",
        };
        self.notify("textDocument/didOpen", json!({ "textDocument":
            { "uri": uri(path), "languageId": language, "version": doc.version, "text": &*doc.text } }));
    }

    /// Asks the server to leave. Closing its input makes it go even if it is not listening.
    fn end_server(&mut self) {
        self.ready = false;
        self.next += 1;
        self.send(json!({ "id": self.next, "method": "shutdown" }));
        self.send(json!({ "method": "exit" }));
        self.out = None;
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until the client is dropped or wants a new server. Returns whether to go on.
    fn park(&self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        let mut s = self.lock();
        while !s.stop && !s.reload && Instant::now() < end {
            s = self.wake.wait_timeout(s, end.saturating_duration_since(Instant::now())).unwrap_or_else(|e| e.into_inner()).0;
        }
        !s.stop
    }
}

fn extension(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or("")
}

impl Client {
    pub fn start(project: Project, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::start_for_builds_with(Vec::new(), project, on_event)
    }

    /// Like [`Client::start`], when the user's builds get more variables than
    /// Solder's own environment has. No language server gets them.
    pub fn start_for_builds_with(variables: Vec<(String, String)>, project: Project, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let program = Server::of(&project).chosen();
        Self::start_with(project, program, None, variables, on_event)
    }

    fn start_with(project: Project, program: Option<PathBuf>, pio: Option<PathBuf>, variables: Vec<(String, String)>, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::launch(Server::of(&project), project, program, pio, variables, on_event)
    }

    fn start_server(server: Server, project: Project, program: Option<PathBuf>, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self::launch(server, project, program, None, Vec::new(), on_event)
    }

    fn launch(server: Server, project: Project, program: Option<PathBuf>, pio: Option<PathBuf>, variables: Vec<(String, String)>, on_event: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let inner = Arc::new(Inner { server, project, program, pio, variables, state: Mutex::default(), wake: Condvar::new(), emit: Box::new(on_event) });
        std::thread::spawn({
            let inner = inner.clone();
            move || supervise(&inner)
        });
        Self(inner)
    }

    /// Whether this project's server reads the file.
    pub fn handles(&self, path: &Path) -> bool {
        self.0.server.reads(path)
    }

    pub fn is_ready(&self) -> bool {
        self.0.lock().ready
    }

    /// Tells the server what a file says now, saved or not.
    pub fn sync(&self, path: &Path, text: &str) {
        if !self.handles(path) {
            return;
        }
        let mut s = self.0.lock();
        let old = s.docs.get(path);
        if old.is_some_and(|d| *d.text == *text) {
            return;
        }
        let first = old.is_none();
        // A new file belongs on the list, and a sketch's functions may be used before they are defined.
        let relist = self.0.server == Server::Cpp && old.is_none_or(|d| {
            extension(path) == "ino" && crate::sim::declarations(&d.text) != crate::sim::declarations(text)
        });
        let doc = Doc { text: text.into(), version: old.map_or(1, |d| d.version + 1) };
        let written = if s.ready && relist { write_flags(&self.0.project, &s, Some((path, text))).map(drop) } else { Ok(()) };
        if s.ready && first {
            s.open(path, &doc);
        } else if s.ready {
            s.notify("textDocument/didChange", json!({
                "textDocument": { "uri": uri(path), "version": doc.version }, "contentChanges": [{ "text": text }] }));
        }
        s.docs.insert(path.into(), doc);
        drop(s);
        if let Err(e) = written {
            (self.0.emit)(Event::Note(format!("Could not update the list of files for clangd: {e:#}")));
        }
    }

    /// Lets the server check what depends on this file.
    pub fn saved(&self, path: &Path) {
        let s = self.0.lock();
        if s.ready && s.docs.contains_key(path) {
            s.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri(path) } }));
        }
    }

    pub fn close(&self, path: &Path) {
        let mut s = self.0.lock();
        if s.docs.remove(path).is_some() && s.ready {
            s.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri(path) } }));
        }
    }

    /// A build is about to start. PlatformIO must not run twice in one project.
    pub fn build_starts(&self) {
        let mut s = self.0.lock();
        s.building = true;
        if s.listing {
            s.unlisted = true;
            if let Some(pid) = s.lister {
                kill_tree(pid);
            }
        }
    }

    /// What [`Client::build_starts`] announced is over. If it `built` the program,
    /// the project's real compiler flags can be read. A list that it broke off is
    /// made again in any case.
    pub fn build_finished(&self, built: bool) {
        let inner = &self.0;
        let mut s = inner.lock();
        s.building = false;
        if inner.project.kind == Kind::EspIdf {
            let new = built && !s.real;
            drop(s);
            if new {
                reload(inner);
            }
        } else if inner.project.kind == Kind::PlatformIo {
            s.unlisted |= built;
            if s.unlisted && !s.listing {
                s.listing = true;
                s.unlisted = false;
                let inner = inner.clone();
                std::thread::spawn(move || while list_flags(&inner) {});
            }
        }
    }

    /// Sends a question about a place in a file. `reply` runs on another thread.
    fn ask(&self, method: &str, path: &Path, at: Position, reply: impl FnOnce(Result<(Value, Arc<str>)>) + Send + 'static) -> Pending {
        let mut s = self.0.lock();
        let Some(text) = s.docs.get(path).filter(|_| s.ready).map(|d| d.text.clone()) else {
            drop(s);
            reply(Err(anyhow::anyhow!("the language server is not ready")));
            return Pending(Weak::new(), 0);
        };
        s.next += 1;
        let id = s.next;
        s.send(json!({ "id": id, "method": method, "params":
            { "textDocument": { "uri": uri(path) }, "position": to_wire(&text, at) } }));
        s.waiting.insert(id, Box::new(move |r| reply(r.map(|v| (v, text)))));
        Pending(Arc::downgrade(&self.0), id)
    }

    /// What could be typed at `at`, best first. Fails while the server is still
    /// reading the file, so ask again a little later.
    pub fn completion(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Vec<Completion>>) + Send + 'static) -> Pending {
        self.ask("textDocument/completion", path, at, move |r| reply(r.and_then(|(v, text)| {
            let items = v.as_array().or(v["items"].as_array()).map_or(&[][..], |a| a);
            // While it reads the headers, clangd offers the words of the file as plain text.
            if !items.is_empty() && items.iter().all(|i| i["kind"] == 1) {
                bail!("the language server is still reading this file");
            }
            Ok(completions(items, &text, at))
        })))
    }

    pub fn hover(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Option<Hover>>) + Send + 'static) -> Pending {
        self.ask("textDocument/hover", path, at, move |r| {
            reply(r.map(|(v, text)| {
                let found = markdown(&v["contents"]);
                (!found.is_empty()).then(|| Hover { text: found, span: v.get("range").and_then(|r| from_wire(&text, r)) })
            }))
        })
    }

    /// The ways to call the function whose arguments are typed at `at`.
    pub fn signature(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Option<Help>>) + Send + 'static) -> Pending {
        self.ask("textDocument/signatureHelp", path, at, move |r| reply(r.map(|(v, _)| signatures(&v))))
    }

    pub fn definition(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Vec<Target>>) + Send + 'static) -> Pending {
        let inner = self.0.clone();
        self.ask("textDocument/definition", path, at, move |r| reply(r.map(|(v, _)| targets(&v, &inner))))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.stop = true;
        if let Some(pid) = s.lister {
            kill_tree(pid);
        }
        s.end_server();
        self.0.wake.notify_all();
        reap_later(&self.0);
    }
}

/// Asks PlatformIO for the compiler flags. Returns whether to do it again at once,
/// because a short build broke it off and is over already.
fn list_flags(inner: &Arc<Inner>) -> bool {
    let result = flags::from_platformio(&inner.project, inner.pio.as_deref(), &inner.variables, |pid| {
        let mut s = inner.lock();
        s.lister = Some(pid);
        // A build started before there was a process to stop.
        if s.unlisted || s.stop {
            kill_tree(pid);
        }
    });
    let (stopped, broken_off, again) = {
        let mut s = inner.lock();
        s.lister = None;
        let (broken_off, again) = (s.unlisted, s.unlisted && !s.building && !s.stop);
        s.listing = again;
        s.unlisted &= !again;
        (s.stop, broken_off, again)
    };
    match result {
        _ if stopped => {}
        Ok(true) => reload(inner),
        Err(e) if !broken_off => (inner.emit)(Event::Note(format!(
            "Could not read the compiler flags from PlatformIO, so completion keeps what it knew. The next build tries again. ({e:#})"))),
        _ => {}
    }
    again
}

fn reload(inner: &Arc<Inner>) {
    let mut s = inner.lock();
    s.reload = true;
    s.end_server();
    inner.wake.notify_all();
    reap_later(inner);
}

/// Ends a server and what it started, at once: it has nothing to save.
fn end(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::killpg(pid as i32, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    kill_tree(pid);
}

/// Kills a server that does not leave when asked.
fn reap_later(inner: &Arc<Inner>) {
    let inner = inner.clone();
    std::thread::spawn(move || {
        let Some(pid) = inner.lock().pid else { return };
        std::thread::sleep(Duration::from_secs(3));
        // The lock keeps the number from being reused meanwhile.
        let s = inner.lock();
        if s.pid == Some(pid) {
            end(pid);
        }
    });
}

// ---- The server's life ----

struct Tool {
    name: &'static str,
    program: PathBuf,
    major: Option<u32>,
}

/// The first candidate that really runs. Both tools often exist as a stand-in
/// that only prints how to install the real one.
fn detect(server: Server, project: &Project, chosen: Option<&Path>) -> std::result::Result<Tool, Event> {
    if server == Server::Verilog {
        return detect_verilog(chosen);
    }
    let rust = server == Server::Rust;
    let name = server.names()[0];
    if let Some(program) = chosen {
        return match version(program, &project.root) {
            Ok(major) => Ok(Tool { name, program: program.into(), major }),
            Err(Some(toolchain)) => Err(no_toolchain(&toolchain)),
            Err(None) => Err(Event::Off {
                why: format!("The chosen {name}, {}, does not run.", program.display()),
                fix: format!("Correct {}, or remove it to let Solder look for {name}.", server.variable()),
            }),
        };
    }
    let home = std::env::home_dir().unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if rust {
        dirs.push(home.join(".cargo/bin"));
    } else {
        let esp = std::fs::read_dir(home.join(".espressif/tools/esp-clang")).into_iter().flatten().flatten();
        dirs.extend(esp.map(|e| e.path().join("esp-clang/bin")));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/opt/homebrew/opt/llvm/bin", "/usr/local/opt/llvm/bin"].map(Into::into));
    let (mut tried, mut missing) = (Vec::new(), None);
    for program in dirs.iter().map(|d| d.join(if cfg!(windows) { format!("{name}.exe") } else { name.into() })) {
        if tried.contains(&program) || !program.is_file() || (cfg!(target_os = "macos") && program.starts_with("/usr/bin") && !has_xcode_tools()) {
            continue;
        }
        match version(&program, &project.root) {
            Ok(major) => return Ok(Tool { name, program, major }),
            Err(toolchain) => missing = missing.or(toolchain),
        }
        tried.push(program);
    }
    if let Some(toolchain) = missing {
        return Err(no_toolchain(&toolchain));
    }
    let fix = match name {
        // Espressif's own toolchain has no such component.
        "rust-analyzer" if project.board.chip.is_xtensa() && cfg!(target_os = "macos") => "Install it with: brew install rust-analyzer",
        "rust-analyzer" if project.board.chip.is_xtensa() => "Download it from rust-analyzer.github.io and put it on your PATH",
        "rust-analyzer" => "Run this in the project's folder: rustup component add rust-analyzer",
        _ if cfg!(target_os = "macos") => "Install it with: xcode-select --install",
        _ if cfg!(windows) => "Install LLVM from releases.llvm.org and add it to the PATH.",
        _ => "Install it with your package manager, for example: sudo apt install clangd",
    };
    let why = if tried.is_empty() {
        format!("{name} is not installed.")
    } else {
        format!("{name} is on this computer but does not run.")
    };
    Err(Event::Off {
        why: format!("{why} Completion knows only Arduino functions and words in the open file."),
        fix: format!("{fix}. Then reopen the project."),
    })
}

/// These do not agree on how to ask for a version, so the first one there is taken.
fn detect_verilog(chosen: Option<&Path>) -> std::result::Result<Tool, Event> {
    let server = Server::Verilog;
    if let Some(program) = chosen {
        let file = program.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let name = server.names().iter().find(|n| **n == file).copied().unwrap_or("The Verilog server");
        return if program.is_file() {
            Ok(Tool { name, program: program.into(), major: None })
        } else {
            Err(Event::Off {
                why: format!("The chosen Verilog server, {}, does not exist. {}", program.display(), server.without()),
                fix: format!("Correct {}, or remove it to let Solder look for one.", server.variable()),
            })
        };
    }
    let found = server.names().iter().find_map(|name| {
        let program = crate::toolchain::find(&[name], &[".local/bin", "/opt/homebrew/bin", "/usr/local/bin"])?;
        Some(Tool { name, program, major: None })
    });
    found.ok_or_else(|| Event::Off {
        why: format!("No language server for Verilog is installed. {}", server.without()),
        fix: "For checks of whole designs, install slang-server or verible-verilog-ls and put it on your PATH. Then reopen the project.".into(),
    })
}

/// The project asks for a Rust toolchain that rustup does not have.
fn no_toolchain(name: &str) -> Event {
    Event::Off {
        why: format!("This project uses the Rust toolchain {name}, which is not installed. Completion knows only Arduino functions and words in the open file."),
        fix: match name {
            // Espressif's own comes from its own installer.
            "esp" => "Install it with: espup install. Then reopen the project.".into(),
            _ => format!("Install it with: rustup toolchain install {name} --component rust-analyzer. Then reopen the project."),
        },
    }
}

/// Without them, running a tool in /usr/bin opens an installer window.
fn has_xcode_tools() -> bool {
    Command::new("/usr/bin/xcode-select").arg("-p").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Opening a project must not download anything, so rustup may only use the
/// toolchains it has.
const NO_DOWNLOADS: (&str, &str) = ("RUSTUP_AUTO_INSTALL", "0");

/// The major version, if the program runs at all. In the project's folder,
/// because rustup chooses the toolchain by folder. The error names a toolchain
/// that is missing, if that is the reason.
fn version(program: &Path, root: &Path) -> std::result::Result<Option<u32>, Option<String>> {
    let mut child = crate::toolchain::command(program).arg("--version").current_dir(root).env(NO_DOWNLOADS.0, NO_DOWNLOADS.1)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| None)?;
    let read = |from: Option<&mut dyn Read>| {
        let mut text = Vec::new();
        // Enough for any version, and an endless talker is cut off.
        from.map(|f| f.take(1 << 14).read_to_end(&mut text));
        String::from_utf8_lossy(&text).into_owned()
    };
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(missing_toolchain(&read(child.stderr.as_mut().map(|s| s as _)))),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(None);
            }
        }
    }
    let text = read(child.stdout.as_mut().map(|s| s as _));
    Ok(text.split("version ").nth(1).and_then(|v| v.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()))
}

/// The name in rustup's "toolchain 'nightly-x' is not installed".
fn missing_toolchain(message: &str) -> Option<String> {
    let line = message.lines().find(|l| l.contains("toolchain '") && l.contains("is not installed"))?;
    line.split("toolchain '").nth(1)?.split('\'').next().map(Into::into)
}

fn write_flags(project: &Project, s: &State, new: Option<(&Path, &str)>) -> Result<flags::Flags> {
    let mut open: BTreeMap<PathBuf, String> = s.docs.iter().map(|(p, d)| (p.clone(), d.text.to_string())).collect();
    open.extend(new.map(|(p, t)| (p.to_path_buf(), t.to_string())));
    flags::prepare(project, &open, s.major)
}

fn supervise(inner: &Arc<Inner>) {
    const FOREVER: Duration = Duration::from_secs(u32::MAX as u64);
    const TRIES: usize = 3;
    let mut crashes: Vec<Instant> = Vec::new();
    loop {
        if inner.lock().stop {
            return;
        }
        inner.lock().reload = false;
        let wait = match detect(inner.server, &inner.project, inner.program.as_deref()) {
            Err(off) => {
                (inner.emit)(off);
                FOREVER
            }
            Ok(tool) => {
                let ended = serve(inner, &tool);
                let s = inner.lock();
                let expected = s.stop || s.reload;
                drop(s);
                match ended {
                    _ if expected => Duration::ZERO,
                    Err(e) => {
                        (inner.emit)(Event::Off { why: format!("{} cannot help with this project yet.", tool.name), fix: format!("{e:#}") });
                        FOREVER
                    }
                    Ok(()) => {
                        crashes.retain(|t| t.elapsed() < Duration::from_secs(180));
                        crashes.push(Instant::now());
                        if crashes.len() > TRIES {
                            (inner.emit)(Event::Off {
                                why: format!("{} stopped {} times in a row. {}", tool.name, crashes.len(), inner.server.without()),
                                fix: "Reopen the project to try again.".into(),
                            });
                            FOREVER
                        } else {
                            (inner.emit)(Event::Note(format!("{} stopped unexpectedly. Starting it again.", tool.name)));
                            Duration::from_millis(300 * crashes.len() as u64)
                        }
                    }
                }
            }
        };
        if !wait.is_zero() && !inner.park(wait) {
            return;
        }
    }
}

/// Runs a server until it ends. An error means that it could not be set up.
fn serve(inner: &Arc<Inner>, tool: &Tool) -> Result<()> {
    let project = &inner.project;
    let mut cmd = crate::toolchain::command(&tool.program);
    let mut options = json!({});
    let real = if tool.name == "clangd" {
        let flags = {
            let mut s = inner.lock();
            s.major = tool.major;
            write_flags(project, &s, None)?
        };
        if let Some(note) = flags.note {
            (inner.emit)(Event::Note(note));
        }
        cmd.arg(format!("--compile-commands-dir={}", flags.dir.display()))
            .args(["--background-index", "--header-insertion=never", "--clang-tidy=false", "--completion-style=bundled", "--limit-results=100", "--log=error"]);
        if tool.major.is_some_and(|m| m >= 15) {
            // Projects are small, and at low priority a busy computer never finishes the index.
            cmd.arg("--background-index-priority=normal");
        }
        if !flags.drivers.is_empty() {
            let list: Vec<String> = flags.drivers.iter().map(|d| d.display().to_string()).collect();
            cmd.arg(format!("--query-driver={}", list.join(",")));
        }
        flags.real
    } else if inner.server == Server::Verilog {
        true
    } else {
        // esp-hal has no test harness, and a build folder of its own keeps
        // the server's checks from blocking the user's builds.
        options = json!({ "cargo": { "targetDir": true, "allTargets": false }, "check": { "allTargets": false } });
        true
    };
    cmd.current_dir(&project.root).env(NO_DOWNLOADS.0, NO_DOWNLOADS.1).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let mut child = {
        let mut s = inner.lock();
        if s.stop || s.reload {
            return Ok(());
        }
        let mut child = cmd.spawn().with_context(|| format!("Cannot start {}", tool.program.display()))?;
        let mut stdin = child.stdin.take().context("no input")?;
        let (tx, rx) = channel::<Value>();
        // Its own thread, so that a server that stops reading cannot hold up the editor.
        std::thread::spawn(move || {
            for message in rx {
                let body = message.to_string();
                if write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).and_then(|_| stdin.flush()).is_err() {
                    return;
                }
            }
        });
        s.pid = Some(child.id());
        s.out = Some(tx);
        s.real = real;
        s.next += 1;
        let id = s.next;
        s.send(json!({ "id": id, "method": "initialize", "params": {
            "processId": std::process::id(),
            "rootUri": uri(&project.root),
            "workspaceFolders": [{ "uri": uri(&project.root), "name": project.name() }],
            "initializationOptions": options,
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "versionSupport": true, "relatedInformation": true },
                    "completion": { "completionItem": { "documentationFormat": ["markdown", "plaintext"], "snippetSupport": false } },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "definition": { "linkSupport": true },
                    "signatureHelp": { "signatureInformation": {
                        "documentationFormat": ["markdown", "plaintext"],
                        "parameterInformation": { "labelOffsetSupport": true },
                    } },
                },
            },
        } }));
        let (weak, server) = (Arc::downgrade(inner), tool.name);
        s.waiting.insert(id, Box::new(move |r| {
            let Some(inner) = weak.upgrade().filter(|_| r.is_ok()) else { return };
            {
                let mut s = inner.lock();
                if s.stop || s.reload || s.out.is_none() {
                    return;
                }
                s.notify("initialized", json!({}));
                s.docs.iter().for_each(|(path, doc)| s.open(path, doc));
                s.ready = true;
            }
            (inner.emit)(Event::Ready { server, real });
        }));
        child
    };
    let mut out = BufReader::new(child.stdout.take().context("no output")?);
    while let Ok(Some(message)) = read_message(&mut out) {
        receive(inner, message);
    }
    let waiting = {
        let mut s = inner.lock();
        s.out = None;
        s.ready = false;
        std::mem::take(&mut s.waiting)
    };
    for reply in waiting.into_values() {
        reply(Err(anyhow::anyhow!("the language server stopped")));
    }
    // It no longer talks, so it gets a moment to leave by itself.
    let limit = Instant::now() + Duration::from_secs(2);
    loop {
        let mut s = inner.lock();
        if !matches!(child.try_wait(), Ok(None)) {
            s.pid = None;
            return Ok(());
        }
        if Instant::now() > limit {
            end(child.id());
        }
        drop(s);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// One message, or `None` at the end of the stream.
fn read_message(from: &mut impl BufRead) -> Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("a message without a length")?;
    if length > 256 << 20 {
        bail!("a message of {length} bytes");
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

fn receive(inner: &Arc<Inner>, message: Value) {
    let method = message["method"].as_str();
    match (method, message.get("id")) {
        (None, Some(id)) => {
            let reply = id.as_i64().and_then(|id| inner.lock().waiting.remove(&id));
            let Some(reply) = reply else { return };
            reply(match message.get("error") {
                Some(e) => Err(anyhow::anyhow!("{}", e["message"].as_str().unwrap_or("the language server refused"))),
                None => Ok(message["result"].clone()),
            });
        }
        // Servers wait for an answer even to requests that do not matter here.
        (Some(method), Some(id)) => {
            let answer = match method {
                "client/registerCapability" | "client/unregisterCapability" | "window/workDoneProgress/create" => json!({ "id": id, "result": null }),
                "workspace/configuration" => {
                    let count = message["params"]["items"].as_array().map_or(0, Vec::len);
                    json!({ "id": id, "result": vec![Value::Null; count] })
                }
                _ => json!({ "id": id, "error": { "code": -32601, "message": "not supported" } }),
            };
            inner.lock().send(answer);
        }
        (Some("textDocument/publishDiagnostics"), None) => {
            let params = &message["params"];
            let Some(path) = params["uri"].as_str().and_then(path_of) else { return };
            let (doc, real) = {
                let s = inner.lock();
                (s.docs.get(&path).map(|d| (d.text.clone(), d.version)), s.real)
            };
            // Libraries and generated files are not the user's to fix.
            let root = &inner.project.root;
            if is_foreign(&path, root) {
                return;
            }
            let text = match doc {
                // About older text; the next message is on its way.
                Some((_, version)) if params["version"].as_i64().is_some_and(|v| v != version) => return,
                Some((text, _)) => text,
                None => std::fs::read_to_string(&path).unwrap_or_default().into(),
            };
            let found = diagnostics(&params["diagnostics"], &path, &text, real, inner.project.kind, root);
            (inner.emit)(Event::Diagnostics(path, found));
        }
        _ => {}
    }
}

// ---- Reading answers ----

fn diagnostics(list: &Value, path: &Path, text: &str, real: bool, kind: Kind, root: &Path) -> Vec<Diagnostic> {
    /// Names that the simulator's headers may simply lack.
    const UNKNOWN: &[&str] = &["undeclared", "unknown_type", "no_member", "no_viable", "too_many_args", "too_few_args", "no_template", "expected_namespace_name"];
    let mut missing = Vec::new();
    let mut out = Vec::new();
    for d in list.as_array().into_iter().flatten() {
        let severity = match d["severity"].as_u64() {
            Some(1) => Severity::Error,
            Some(2) => Severity::Warning,
            _ => continue,
        };
        let code = d["code"].as_str().unwrap_or("");
        // Flags that clang does not know and opinions about includes are not mistakes in the code.
        if code.starts_with("drv_") || matches!(code, "unused-includes" | "missing-includes" | "fatal_too_many_errors") {
            continue;
        }
        let mut message = d["message"].as_str().unwrap_or("").trim().to_string();
        let elsewhere = message.strip_prefix("In included file: ").map(str::to_string);
        if real && elsewhere.is_some() {
            // GCC accepts what clang finds in Espressif's headers. The user's own headers still count.
            let own = d["relatedInformation"].as_array().into_iter().flatten()
                .filter_map(|r| path_of(r["location"]["uri"].as_str()?))
                .any(|p| !is_foreign(&p, root));
            if !own {
                continue;
            }
        }
        let Some(span) = from_wire(text, &d["range"]) else { continue };
        let mut found = Diagnostic { path: path.into(), line: span.start.line, column: span.start.column, severity, message: String::new() };
        if !real && code == "pp_file_not_found" {
            let header = message.split('\'').nth(1).unwrap_or("a header");
            found.message = if kind == Kind::PlatformIo {
                format!("Cannot find {header}. If it belongs to a library, build the project once so that completion learns where it is.")
            } else {
                format!("Cannot find {header}. If it belongs to a library, only a build can check it: completion knows Solder's simulator headers.")
            };
            found.severity = Severity::Warning;
            missing.push(found);
            continue;
        }
        // clangd adds its notes and "(fix available)" after an empty line.
        message.truncate(message.find("\n\n").unwrap_or(message.len()));
        found.message = message.replace(" (fix available)", "");
        if !real && severity == Severity::Error && UNKNOWN.iter().any(|u| code.contains(u)) {
            found.severity = Severity::Warning;
            found.message.push_str(" (checked only against the simulator's headers)");
        }
        out.push(found);
    }
    // Everything after a missing header follows from it.
    if missing.is_empty() { out } else { missing }
}

fn completions(items: &[Value], text: &str, at: Position) -> Vec<Completion> {
    let line = text.split('\n').nth(at.line as usize).unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let end = (at.column as usize).min(chars.len());
    let start = end - chars[..end].iter().rev().take_while(|c| c.is_alphanumeric() || **c == '_').count();
    let word = Position { line: at.line, column: start as u32 }..at;
    let typed: String = chars[start..end].iter().collect::<String>().to_lowercase();
    // Another call's parenthesis may already be there.
    let called = chars[end..].iter().find(|c| !(c.is_alphanumeric() || **c == '_')) == Some(&'(');
    let mut found: Vec<(bool, String, Completion)> = Vec::new();
    for i in items {
        let Some(label) = i["label"].as_str().map(|l| l.trim_start_matches(['•', ' ']).trim_end()) else { continue };
        let name = i["filterText"].as_str().unwrap_or(label).to_lowercase();
        // rust-analyzer sends everything and leaves the choice to the editor.
        if !in_order(&typed, &name) {
            continue;
        }
        let edit = &i["textEdit"];
        let span = edit.get("range").or(edit.get("replace")).and_then(|r| from_wire(text, r)).unwrap_or(word.clone());
        let mut insert = edit["newText"].as_str().or(i["insertText"].as_str()).unwrap_or(label).to_string();
        let kind = match i["kind"].as_u64() {
            Some(2..=4) => Item::Function,
            Some(5 | 6 | 10) => Item::Variable,
            Some(7..=9 | 13 | 22 | 25) => Item::Type,
            Some(20 | 21) => Item::Constant,
            Some(14) => Item::Keyword,
            Some(17 | 19) => Item::File,
            _ => Item::Other,
        };
        if kind == Item::Function && !insert.contains('(') && !called {
            insert.push_str(if label.contains("()") { "()" } else { "(" });
        }
        let sort = i["sortText"].as_str().unwrap_or(label).to_string();
        found.push((!name.starts_with(&typed), sort, Completion {
            label: label.into(),
            detail: i["detail"].as_str().unwrap_or("").into(),
            doc: markdown(&i["documentation"]),
            kind,
            insert,
            span,
        }));
    }
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    found.truncate(100);
    found.into_iter().map(|f| f.2).collect()
}

/// The server's offers, then what only Solder's own index knows.
pub fn join(server: Vec<Completion>, own: Vec<Completion>) -> Vec<Completion> {
    let name = |c: &Completion| c.insert.trim_end_matches(['(', ')']).to_string();
    let names: std::collections::HashSet<String> = server.iter().map(name).collect();
    let more = own.into_iter().filter(|c| !names.contains(&name(c)));
    server.into_iter().chain(more).collect()
}

/// Whether the letters of `typed` appear in `name` in that order.
fn in_order(typed: &str, name: &str) -> bool {
    let mut rest = name.chars();
    typed.chars().all(|c| rest.any(|n| n == c))
}

/// Text in any of the forms the protocol allows.
fn markdown(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().into(),
        Value::Array(a) => a.iter().map(markdown).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n"),
        Value::Object(o) => {
            let text = o.get("value").and_then(Value::as_str).unwrap_or("").trim();
            match o.get("language").and_then(Value::as_str) {
                Some(l) if !text.is_empty() => format!("```{l}\n{text}\n```"),
                _ => text.into(),
            }
        }
        _ => String::new(),
    }
}

fn signatures(v: &Value) -> Option<Help> {
    let signatures: Vec<Signature> = v["signatures"].as_array()?.iter().filter_map(|s| {
        let label = s["label"].as_str()?.to_string();
        let byte = |units: &Value| {
            let (units, mut seen) = (units.as_u64()? as usize, 0);
            let before = |c: &char| {
                let before = seen < units;
                seen += c.len_utf16();
                before
            };
            Some(label.chars().take_while(before).map(char::len_utf8).sum::<usize>())
        };
        let mut done = 0;
        let (mut parameters, mut about) = (Vec::new(), Vec::new());
        for p in s["parameters"].as_array().into_iter().flatten() {
            let found = match &p["label"] {
                // Two parameters can read the same, so the search goes on after the last one.
                Value::String(l) => label[done..].find(l.as_str()).map(|i| done + i..done + i + l.len()),
                Value::Array(a) => a.first().and_then(byte).zip(a.get(1).and_then(byte)).map(|(a, b)| a..b.max(a)),
                _ => None,
            };
            let Some(found) = found else { continue };
            done = found.end;
            parameters.push(found);
            about.push(markdown(&p["documentation"]));
        }
        Some(Signature { label, parameters, doc: markdown(&s["documentation"]), about })
    }).collect();
    let best = (v["activeSignature"].as_u64().unwrap_or(0) as usize).min(signatures.len().checked_sub(1)?);
    Some(Help { signatures, best })
}

fn targets(answer: &Value, inner: &Inner) -> Vec<Target> {
    let one = std::slice::from_ref(answer);
    answer.as_array().map_or(one, |a| a).iter().filter_map(|t| {
        let path = path_of(t.get("targetUri").or(t.get("uri"))?.as_str()?)?;
        let open = inner.lock().docs.get(&path).map(|d| d.text.clone());
        let text = open.or_else(|| Some(std::fs::read_to_string(&path).ok()?.into()))?;
        let span = from_wire(&text, t.get("targetSelectionRange").or(t.get("range"))?)?;
        Some(Target { path, span })
    }).collect()
}

fn to_wire(text: &str, at: Position) -> Value {
    let line = text.split('\n').nth(at.line as usize).unwrap_or("");
    let units: usize = line.chars().take(at.column as usize).map(char::len_utf16).sum();
    json!({ "line": at.line, "character": units })
}

fn from_wire(text: &str, range: &Value) -> Option<Span> {
    let place = |v: &Value| {
        let (line, mut units) = (v["line"].as_u64()? as u32, v["character"].as_u64()? as usize);
        let mut column = 0;
        for c in text.split('\n').nth(line as usize).unwrap_or("").chars() {
            if units < c.len_utf16() {
                break;
            }
            units -= c.len_utf16();
            column += 1;
        }
        Some(Position { line, column })
    };
    Some(place(&range["start"])?..place(&range["end"])?)
}

/// A `file:` address.
pub fn uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if text.starts_with('/') { "file://" } else { "file:///" });
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Files that belong to a library or a tool, which the editors open for reading only.
pub fn is_foreign(path: &Path, root: &Path) -> bool {
    !path.starts_with(root) || [".pio", ".solder", "target", "managed_components"].iter().any(|d| path.starts_with(root.join(d)))
}

/// The path a `file:` address names.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let (mut bytes, mut out) = (rest.bytes(), Vec::new());
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let digits = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            b
        });
    }
    let text = String::from_utf8(out).ok()?;
    let drive = text.as_bytes().get(2) == Some(&b':');
    Some(PathBuf::from(if drive { &text[1..] } else { &text }))
}

#[cfg(test)]
mod tests;
