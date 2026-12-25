//! `solder-cli debug`: a debugger that is typed to, one line per command.

use crate::batch;
use anyhow::{Context as _, Result, bail};
use solder_core::debug::{self, Breakpoint, Command, Event, PROBES, Session, Snapshot, Unavailable};
use solder_core::pins;
use solder_core::project::Project;
use std::io::{BufRead as _, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

const HELP: &str = "\
  b src/main.cpp:12  set a breakpoint        d 1      delete breakpoint 1
  c  continue        pause  halt now         n  next line    s  step into    f  step out
  p speed * 2        read a value            w speed  show it at every stop
  l  values here     bt  call stack          up / down  another function on the stack
  threads  tasks     t 2  switch task        q  end";

#[derive(Debug, PartialEq)]
enum Typed {
    Do(Command),
    Break(String),
    Delete(u64),
    Watch(String),
    /// Up (1) or down (-1) the call stack.
    Move(i64),
    Task(u32),
    Locals,
    Stack,
    Tasks,
    Quit,
    Help,
}

fn parse(line: &str) -> Typed {
    let (word, rest) = line.trim().split_once(char::is_whitespace).unwrap_or((line.trim(), ""));
    let rest = rest.trim();
    match (word, rest) {
        ("c" | "continue", "") => Typed::Do(Command::Continue),
        ("pause", "") => Typed::Do(Command::Pause),
        ("n" | "next", "") => Typed::Do(Command::StepOver),
        ("s" | "step", "") => Typed::Do(Command::StepInto),
        ("f" | "finish", "") => Typed::Do(Command::StepOut),
        ("l" | "locals", "") => Typed::Locals,
        ("bt" | "backtrace", "") => Typed::Stack,
        ("threads" | "tasks", "") => Typed::Tasks,
        ("up", "") => Typed::Move(1),
        ("down", "") => Typed::Move(-1),
        ("q" | "quit", "") => Typed::Quit,
        ("b" | "break", place) if !place.is_empty() => Typed::Break(place.into()),
        ("p" | "print", e) if !e.is_empty() => Typed::Do(Command::Evaluate(e.into())),
        ("w" | "watch", e) if !e.is_empty() => Typed::Watch(e.into()),
        ("d" | "delete", n) => n.parse().map_or(Typed::Help, Typed::Delete),
        ("t" | "thread" | "task", n) => n.parse().map_or(Typed::Help, Typed::Task),
        _ => Typed::Help,
    }
}

/// `file:line`, or just a line of the project's main file.
fn place(text: &str, project: &Project) -> Result<(PathBuf, u32)> {
    let (file, line) = text.rsplit_once(':').unwrap_or(("", text));
    let line: u32 = line.trim().parse().ok().filter(|l| *l > 0)
        .with_context(|| format!("\"{text}\" is not a place. Write it like src/main.cpp:12"))?;
    let path = if file.is_empty() { project.main_file().context("the project has no source file")? } else { project.root.join(file) };
    let path = solder_core::disk::canonicalize(&path).with_context(|| format!("there is no {file} in the project"))?;
    Ok((path, line - 1))
}

fn short(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}

fn show(s: &Snapshot, root: &Path) {
    let Some(f) = s.selected() else { return println!("{}", s.reason) };
    let place = match (&f.path, f.line) {
        (Some(p), Some(l)) => format!(" at {}:{}", short(p, root), l + 1),
        _ => String::new(),
    };
    println!("{} {}(){place}", s.reason, f.function.trim_end_matches("()"));
    let text = f.path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    if let (Some(line), Some(text)) = (f.line, text) {
        for (ix, l) in text.lines().enumerate().skip((line as usize).saturating_sub(2)).take(5) {
            println!("{} {:>4}  {l}", if ix == line as usize { ">" } else { " " }, ix + 1);
        }
    }
    for (name, value) in &s.watches {
        println!("  {name} = {}", value.as_ref().unwrap_or_else(|e| e));
    }
}

enum Input {
    Debugger(Event),
    Typed(String),
    /// Nothing more will be typed.
    End,
}

pub fn run(project: &Project, breaks: &[String], probe: Option<&str>) -> Result<bool> {
    let mut wanted = Vec::new();
    for (ix, b) in breaks.iter().enumerate() {
        let (path, line) = place(b, project)?;
        wanted.push(Breakpoint { id: ix as u64 + 1, path, line });
    }
    if let Some(p) = probe.filter(|p| !PROBES.iter().any(|x| x.id == *p)) {
        let known: Vec<&str> = PROBES.iter().map(|p| p.id).collect();
        bail!("no probe called {p}. Choose one of: {}. For another, set debug_tool in platformio.ini", known.join(", "));
    }
    let report = pins::analyze(&project.sources(), project.board);
    let plan = match debug::plan(project, &report, probe) {
        Ok(plan) => plan,
        Err(Unavailable::Missing(m)) => bail!("{} is not installed. {}", m.tool, m.install),
        Err(Unavailable::Other(why)) => bail!(why),
        Err(Unavailable::ChooseProbe(why)) => {
            let known: Vec<String> = PROBES.iter().map(|p| format!("  --probe {:<11} {}", p.id, p.name)).collect();
            bail!("{why}\n\nName your probe to go on:\n{}", known.join("\n"));
        }
    };
    for n in &plan.notes {
        eprintln!("{n}");
    }
    if !batch::run_steps(plan.build.clone(), &plan.root)? {
        return Ok(false);
    }

    // From here on, Ctrl+C must not leave the debugger behind.
    let interrupted = debug::catch_interrupts();
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    let session = Session::start(&plan.debugger, &plan.root, wanted.clone(), Vec::new(), move |e| {
        drop(events.send(Input::Debugger(e)));
    })?;
    let mut next_id = wanted.len() as u64 + 1;
    let mut watches = Vec::new();
    let mut last = Snapshot::default();
    let mut ready = false;
    let by_hand = std::io::stdin().is_terminal();
    // Scripts pipe their commands in, so each one waits for the stops that the
    // ones before it lead to. The start leads to the first.
    let mut waiting = std::collections::VecDeque::new();
    let mut stops_due = 1usize;
    let mut typed_all = false;
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(Input::Typed(line)).is_err() {
                return;
            }
        }
        let _ = tx.send(Input::End);
    });
    loop {
        let input = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(input) => input,
            Err(mpsc::RecvTimeoutError::Timeout) if interrupted() => {
                session.stop();
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(true),
        };
        match input {
            Input::Typed(line) if line.trim().is_empty() => {}
            Input::Debugger(Event::Output(l)) => {
                // Once it runs, GDB only repeats what is shown below.
                if !ready {
                    eprintln!("{l}");
                }
                if let Some(hint) = debug::explain(&l) {
                    eprintln!("  -> {hint}");
                }
            }
            Input::Debugger(Event::Ready) => {
                ready = true;
                eprintln!("Connected to the board. Type h for help, q to end.");
            }
            Input::Debugger(Event::Running) => {
                eprintln!("Running.");
            }
            Input::Debugger(Event::Stopped(s)) => {
                stops_due = stops_due.saturating_sub(1);
                last = *s;
                show(&last, &project.root);
            }
            Input::Debugger(Event::Breakpoint { id, line }) => {
                if let Some(b) = wanted.iter_mut().find(|b| b.id == id) {
                    match line {
                        Ok(line) => {
                            b.line = line;
                            println!("Breakpoint {id} at {}:{}", short(&b.path, &project.root), line + 1);
                        }
                        Err(why) => println!("Breakpoint {id} is not set. {why}"),
                    }
                }
            }
            Input::Debugger(Event::Value((_, value))) => println!("{}", value.unwrap_or_else(|e| e)),
            Input::Debugger(Event::Error(why)) => {
                stops_due = stops_due.saturating_sub(1);
                println!("{why}");
            }
            Input::Debugger(Event::Ended(None)) => return Ok(true),
            Input::Debugger(Event::Ended(Some(why))) => bail!(why),
            Input::Typed(line) => waiting.push_back(parse(&line)),
            Input::End => typed_all = true,
        }
        while let Some(typed) = waiting.pop_front() {
            let any_time = match typed {
                Typed::Quit => by_hand,
                Typed::Break(_) | Typed::Delete(_) | Typed::Watch(_) | Typed::Help | Typed::Do(Command::Pause) => true,
                _ => false,
            };
            if stops_due > 0 && !any_time {
                waiting.push_front(typed);
                break;
            }
            match typed {
                Typed::Do(c) => {
                    // A pause brings the stop that is already due.
                    stops_due += !matches!(c, Command::Evaluate(_) | Command::Pause) as usize;
                    session.send(c);
                }
                Typed::Break(text) => match place(&text, project) {
                    Ok((path, line)) => {
                        wanted.push(Breakpoint { id: next_id, path, line });
                        next_id += 1;
                        session.send(Command::Breakpoints(wanted.clone()));
                    }
                    Err(e) => println!("{e:#}"),
                },
                Typed::Delete(id) => {
                    let before = wanted.len();
                    wanted.retain(|b| b.id != id);
                    if wanted.len() == before {
                        println!("There is no breakpoint {id}.");
                    }
                    session.send(Command::Breakpoints(wanted.clone()));
                }
                Typed::Watch(e) => {
                    watches.push(e);
                    // A halted program is shown again with the new value.
                    stops_due += (stops_due == 0) as usize;
                    session.send(Command::Watch(watches.clone()));
                }
                Typed::Move(by) => {
                    let level = last.frame as i64 + by;
                    match last.frames.iter().find(|f| f.level as i64 == level) {
                        Some(f) => {
                            stops_due += 1;
                            session.send(Command::Select { thread: last.thread, frame: f.level });
                        }
                        None => println!("The call stack ends here."),
                    }
                }
                Typed::Task(thread) => {
                    if last.threads.iter().any(|t| t.id == thread) {
                        stops_due += 1;
                        session.send(Command::Select { thread, frame: 0 });
                    } else {
                        println!("There is no task {thread}. Type threads to see them.");
                    }
                }
                Typed::Locals if last.locals.is_empty() => println!("No values in this function."),
                Typed::Locals => last.locals.iter().for_each(|(n, v)| println!("  {n} = {v}")),
                Typed::Stack => {
                    for f in &last.frames {
                        let place = match (&f.path, f.line) {
                            (Some(p), Some(l)) => format!("  {}:{}", short(p, &project.root), l + 1),
                            _ => String::new(),
                        };
                        println!("{} {:>2} {}{place}", if f.level == last.frame { ">" } else { " " }, f.level, f.function);
                    }
                }
                Typed::Tasks => {
                    for t in &last.threads {
                        println!("{} {:>2} {:<20} {}", if t.id == last.thread { ">" } else { " " }, t.id, t.name, t.function);
                    }
                }
                Typed::Quit => {
                    session.stop();
                    waiting.clear();
                }
                Typed::Help => println!("{HELP}"),
            }
        }
        if typed_all && waiting.is_empty() && stops_due == 0 {
            typed_all = false;
            session.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::board::BOARDS;
    use solder_core::project::{Template, create};

    #[test]
    fn typed_lines_become_commands() {
        assert_eq!(parse(" n "), Typed::Do(Command::StepOver));
        assert_eq!(parse("p a + b"), Typed::Do(Command::Evaluate("a + b".into())));
        assert_eq!(parse("b src/main.cpp:3"), Typed::Break("src/main.cpp:3".into()));
        assert_eq!(parse("d 2"), Typed::Delete(2));
        for wrong in ["", "b", "d x", "c 3", "what"] {
            assert_eq!(parse(wrong), Typed::Help, "{wrong:?}");
        }
    }

    #[test]
    fn breakpoints_name_a_file_or_only_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let p = create(dir.path(), "p", Template::Blink, &BOARDS[0]).unwrap();
        let main = p.root.join("src/main.cpp");
        assert_eq!(place("src/main.cpp:3", &p).unwrap(), (main.clone(), 2));
        assert_eq!(place("7", &p).unwrap(), (main, 6));
        for wrong in ["src/main.cpp", "main.cpp:0", "nothing.cpp:4", ""] {
            assert!(place(wrong, &p).is_err(), "{wrong:?}");
        }
    }
}
