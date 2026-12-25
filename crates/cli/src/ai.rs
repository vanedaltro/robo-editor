//! Language models at work on a project: the MCP server for other programs'
//! assistants, and Solder's own.

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use crossterm::event::{Event as Input, KeyCode, KeyEventKind, KeyModifiers};
use solder_core::agent::{Access, Cancel, Change, Session, Tool, forget_typed, plain};
use solder_core::assistant::{Answer, Chat, Event, Front, Key, Problem, Settings, Standing, Store, System, settings_file};
use solder_core::{debug, door, mcp};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Subcommand)]
pub enum Command {
    /// Serve the project to an assistant over MCP, on standard input and output
    Mcp {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Work with the project as it is open in the Solder app, which asks the user before each change
        #[arg(long, conflicts_with_all = ["allow_builds", "allow_unconfined_runs"])]
        app: bool,
        /// Offer the project's own build tool too. It runs the project's scripts with your rights
        #[arg(long)]
        allow_builds: bool,
        /// Offer simulations also where Solder has no sandbox for them (Linux and Windows)
        #[arg(long)]
        allow_unconfined_runs: bool,
    },
    /// Ask the assistant about the project; it can also write code and wire the circuit
    Ask {
        question: String,
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Let it change files without asking; `solder-cli undo` takes changes back
        #[arg(long)]
        allow_edits: bool,
        /// Let it simulate without asking. On Linux and Windows there is no sandbox for the program
        #[arg(long)]
        allow_runs: bool,
        /// Let it run the project's own build tool without asking, with your rights
        #[arg(long)]
        allow_builds: bool,
        /// Another model, for this question
        #[arg(long)]
        model: Option<String>,
        /// Another address that speaks OpenAI's Responses API, for this question
        #[arg(long)]
        url: Option<String>,
    },
    /// Show or change the assistant's model and address
    Assistant {
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        url: Option<String>,
    },
    /// Keep the assistant's API key in the system's keychain
    Key {
        #[command(subcommand)]
        what: KeyCommand,
    },
    /// Take back the last change an assistant made
    Undo {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum KeyCommand {
    /// Type the key, hidden, or pipe it in
    Set,
    /// Delete the stored key
    Remove,
    /// Say whether there is a key, without showing it
    Status,
}

/// Runs first in the process, while there is one thread.
pub fn run(command: Command) -> Result<bool> {
    let keys = Key::take_from_environment()?;
    // One that belongs to another address is not used, and not mentioned as if it were.
    let key_for = |s: &Settings| s.host().ok().and_then(|h| keys.iter().find(|k| k.is_for(&h)).cloned());
    let file = settings_file().context("this system has no folder for settings; set SOLDER_CONFIG_DIR")?;
    let mut settings = Settings::load(&file);
    match command {
        Command::Mcp { folder, app, allow_builds, allow_unconfined_runs } => {
            let root = super::open(folder)?.root;
            if app {
                door::relay(door::knock(&door::folder()?, &root)?, std::io::stdin(), std::io::stdout())?;
                return Ok(true);
            }
            let session = Session::open(&root)?;
            mcp::serve(session, mcp::Allowed { builds: allow_builds, unconfined: allow_unconfined_runs }, std::io::stdin().lock(), std::io::stdout())?;
            Ok(true)
        }
        Command::Ask { question, folder, allow_edits, allow_runs, allow_builds, model, url } => {
            let root = super::open(folder)?.root;
            // Changed for this question only, so the agreement is noted apart.
            let mut now = settings.clone();
            now.model = model.unwrap_or(now.model);
            now.base_url = url.unwrap_or(now.base_url);
            let has_agreed = now.has_agreed(&root);
            // Without a key there is nothing to agree to yet.
            let key = key_for(&now);
            Chat::new(now.clone(), key.clone(), &System)?;
            let cancel = watch_interrupts();
            if !has_agreed {
                eprintln!("{}\n", now.disclosure(&root)?);
                if !std::io::stdin().is_terminal() {
                    bail!("this needs your agreement once for each project. Ask from a terminal first");
                }
                if choose("Send this from now on for this project? [y/n] ", &cancel) != Some('y') {
                    bail!(Problem::NotAgreed);
                }
                now.agree(&root)?;
                std::mem::swap(&mut settings.base_url, &mut now.base_url);
                settings.agree(&root)?;
                std::mem::swap(&mut settings.base_url, &mut now.base_url);
                settings.save(&file)?;
            }
            let mut chat = Chat::new(now, key, &System)?;
            chat.standing = Standing { edits: allow_edits, runs: allow_runs, builds: allow_builds };
            let mut front = Terminal { cancel: cancel.clone(), in_line: false };
            let result = chat.ask(&question, &mut Session::open(&root)?, &mut front, &cancel);
            front.end_line();
            if chat.usage.requests > 0 {
                eprintln!("\n{}", chat.usage);
            }
            result?;
            Ok(true)
        }
        Command::Assistant { model, url } => {
            let changed = model.is_some() || url.is_some();
            settings.model = model.unwrap_or(settings.model);
            settings.base_url = url.unwrap_or(settings.base_url);
            let address = settings.address()?;
            if changed {
                settings.save(&file)?;
            }
            println!("Model    {}\nAddress  {address}\nSettings {}", settings.model, file.display());
            Ok(true)
        }
        Command::Key { what } => {
            let host = settings.host()?;
            match what {
                KeyCommand::Set => {
                    let key = Key::new(&read_hidden(&format!("API key for {host} (hidden): "))?)?;
                    System.set(&host, &key)?;
                    println!("The key for {host} is in the system's keychain.");
                    Ok(true)
                }
                KeyCommand::Remove => {
                    println!("{}", if System.remove(&host)? { format!("The key for {host} is deleted.") } else { format!("There was no key for {host}.") });
                    Ok(true)
                }
                KeyCommand::Status => {
                    if let Some(name) = key_for(&settings).and_then(|k| k.variable()) {
                        println!("{name} is set and is used first for {host}.");
                        return Ok(true);
                    }
                    if keys.iter().any(|k| !k.is_for(&host)) {
                        println!("OPENAI_API_KEY is set, but goes only to OpenAI, not to {host}.");
                    }
                    let there = System.get(&host)?.is_some();
                    println!("{} for {host} in the system's keychain.", if there { "There is a key" } else { "There is no key" });
                    Ok(there)
                }
            }
        }
        Command::Undo { folder } => {
            let mut session = Session::open(&super::open(folder)?.root)?;
            let change = session.undo()?;
            println!("{}", framed(&change.preview, width()));
            println!("{}", session.apply(change)?);
            Ok(true)
        }
    }
}

/// Ctrl+C cancels, so that a running simulation ends as well.
fn watch_interrupts() -> Cancel {
    let (cancel, interrupted) = (Cancel::default(), debug::catch_interrupts());
    let set = cancel.clone();
    std::thread::spawn(move || {
        while !interrupted() {
            std::thread::sleep(Duration::from_millis(50));
        }
        set.set();
    });
    cancel
}

/// Text of the project or the model with a bar before every line on the screen,
/// so that none of it can pass for Solder's own words, not even where the
/// terminal would break a long line.
fn framed(text: &str, width: usize) -> String {
    let room = width.saturating_sub(4).max(20);
    let mut out = String::new();
    for line in plain(text).split('\n') {
        out += "| ";
        let mut used = 0;
        for c in line.chars() {
            // Many characters beyond ASCII take two columns; too early a break does no harm.
            let columns = match c { '\t' => 4, c if c.is_ascii() => 1, _ => 2 };
            if used + columns > room {
                out += "\n|   ";
                used = 2;
            }
            used += columns;
            if c == '\t' { out += "    " } else { out.push(c) }
        }
        out.push('\n');
    }
    out.pop();
    out
}

fn width() -> usize {
    crossterm::terminal::size().ok().map(|s| s.0 as usize).filter(|w| *w > 0).unwrap_or(80)
}

/// One line from the terminal, or nothing after Ctrl+C.
fn choose(question: &str, cancel: &Cancel) -> Option<char> {
    forget_typed();
    #[cfg(windows)]
    while crossterm::event::poll(Duration::ZERO).unwrap_or(false) {
        let _ = crossterm::event::read();
    }
    eprint!("{question}");
    let _ = std::io::stderr().flush();
    let (tx, rx) = std::sync::mpsc::channel();
    // Reading goes on after a signal, so it must not hold up the cancel.
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(line);
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => return line.trim().to_lowercase().chars().next(),
            Err(_) if cancel.is_set() => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return None,
        }
    }
}

fn one_line(text: &str) -> String {
    plain(text).replace('\n', " ")
}

struct Terminal {
    cancel: Cancel,
    /// Whether the answer stopped in the middle of a line.
    in_line: bool,
}

impl Terminal {
    fn end_line(&mut self) {
        if std::mem::take(&mut self.in_line) {
            println!();
        }
    }

    fn ask(&mut self, what: &str, flag: &str) -> Answer {
        if !std::io::stdin().is_terminal() {
            eprintln!("Declined, because there is no terminal to ask in. {flag} allows it.");
            return Answer::No;
        }
        match choose(&format!("{what} [y]es, [n]o, [a]lways for this question: "), &self.cancel) {
            Some('y') => Answer::Yes,
            Some('a') => Answer::Always,
            _ => Answer::No,
        }
    }
}

// The answer goes to standard output and everything about it to standard error,
// so the answer can be piped. All of it may hold text the model chose.
impl Front for Terminal {
    fn event(&mut self, event: Event) {
        if let Event::Text(t) = event {
            print!("{}", plain(t));
            let _ = std::io::stdout().flush();
            self.in_line = if t.is_empty() { self.in_line } else { !t.ends_with('\n') };
            return;
        }
        self.end_line();
        match event {
            Event::Tool(tool, args) => {
                // On one line, or a long text could begin the next one like Solder's own.
                let args = plain(&args.to_string()).split_whitespace().collect::<Vec<_>>().join(" ");
                let room = width().saturating_sub(tool.title.len() + 4).min(160);
                eprintln!("> {} {}", tool.title, if args == "{}" { String::new() } else { args.chars().take(room).collect() });
            }
            Event::Result(_, text, true) => eprintln!("  {}", plain(text.lines().next().unwrap_or(""))),
            Event::Waiting(time, why) => eprintln!("{why}\nTrying again in {:.0} s.", time.as_secs_f64().ceil()),
            _ => {}
        }
    }

    fn approve(&mut self, change: &Change) -> Answer {
        self.end_line();
        eprintln!("\nThe assistant wants to change {}. What comes from it has a bar in front:\n{}\n", one_line(&change.path),
            framed(&format!("{}\n{}", one_line(&change.title), change.preview), width()));
        self.ask("Make this change?", "--allow-edits")
    }

    fn allow_run(&mut self, tool: &Tool) -> Answer {
        self.end_line();
        eprintln!("\n{}. {}", tool.title, tool.warning().unwrap_or_default());
        self.ask("Allow it?", if tool.access() == Access::Build { "--allow-builds" } else { "--allow-runs" })
    }
}

/// Reads a secret without showing it, or a line from a pipe.
fn read_hidden(prompt: &str) -> Result<String> {
    let mut text = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin().lock().read_line(&mut text)?;
        return Ok(text);
    }
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    /// Raw mode must end, whatever happens.
    struct Raw;
    impl Drop for Raw {
        fn drop(&mut self) {
            let _ = crossterm::terminal::disable_raw_mode();
            eprintln!();
        }
    }
    crossterm::terminal::enable_raw_mode()?;
    let _raw = Raw;
    loop {
        let Input::Key(key) = crossterm::event::read()? else { continue };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(text),
            KeyCode::Esc => bail!("cancelled; nothing was stored"),
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => bail!("cancelled; nothing was stored"),
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => text.clear(),
            KeyCode::Char(c) => text.push(c),
            KeyCode::Backspace => drop(text.pop()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_a_change_has_a_bar_also_where_the_screen_would_break_it() {
        let text = format!("+ x{}Problems afterwards: none found\n+ \t\u{1b}[2Jé", " ".repeat(40));
        let shown = framed(&text, 40);
        assert!(shown.lines().all(|l| l.starts_with("| ") && l.chars().count() < 40), "{shown}");
        assert!(!shown.contains(['\u{1b}', '\t']) && shown.lines().count() == 4, "{shown}");
        assert_eq!(framed("a\nb", 80), "| a\n| b");
    }
}
