//! `solder-cli debug`: a debugger that is typed to, one line per command.

use crate::batch;
use anyhow::{Context as _, Result, bail};
use solder_core::circuit::Circuit;
use solder_core::debug::{self, Breakpoint, Command, Event, Frame, PROBES, Rule, Session, Snapshot, Unavailable, simulated};
use solder_core::pins;
use solder_core::project::Project;
use solder_core::sim::{self, Simulation};
use std::io::{BufRead as _, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

const HELP: &str = "\
  b src/main.cpp:12  set a breakpoint        d 1      delete breakpoint 1
  b 12 if speed > 100         stop only then     b 12 from 5   from the fifth time on
  b 12 say speed is {speed}   write and go on    u 20          run until line 20
  c  continue        pause  halt now         n  next line    s  step into    f  step out
  p speed * 2        read a value            w speed  show it at every stop
  set speed = 5      change a value          o robot  open a structure or an array
  l  values here     bt  call stack          up / down  another function on the stack
  threads  tasks     t 2  switch task        q  end";
/// Only a simulation shares this terminal with the sketch.
const MORE_HELP: &str = "  > kp=2  send a line to the sketch          pins 4 18  stop when the sketch changes one of them";

#[derive(Debug, PartialEq)]
enum Typed {
    Do(Command),
    Break(String, Rule),
    Until(String),
    Open(String),
    Pins(String),
    Delete(u64),
    Watch(String),
    /// A line for the sketch.
    Send(String),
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
    if let Some(text) = line.trim().strip_prefix('>') {
        return Typed::Send(text.trim().into());
    }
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
        ("b" | "break", place) if !place.is_empty() => {
            let (place, rule) = place.split_once(char::is_whitespace).unwrap_or((place, ""));
            Rule::read(rule).map_or(Typed::Help, |r| Typed::Break(place.into(), r))
        }
        ("u" | "until", place) if !place.is_empty() => Typed::Until(place.into()),
        ("o" | "open", path) if !path.is_empty() => Typed::Open(path.into()),
        ("pins", list) => Typed::Pins(list.into()),
        ("set", e) => match e.split_once('=') {
            Some((n, v)) if !n.trim().is_empty() && !v.trim().is_empty() => Typed::Do(Command::Set { name: n.trim().into(), value: v.trim().into() }),
            _ => Typed::Help,
        },
        ("p" | "print", e) if !e.is_empty() => Typed::Do(Command::Evaluate(e.into())),
        ("w" | "watch", e) if !e.is_empty() => Typed::Watch(e.into()),
        ("d" | "delete", n) => n.parse().map_or(Typed::Help, Typed::Delete),
        ("t" | "thread" | "task", n) => n.parse().map_or(Typed::Help, Typed::Task),
        _ => Typed::Help,
    }
}

/// The next function up or down the call stack. Levels can have gaps, where functions of the
/// simulator are left out.
fn neighbour(s: &Snapshot, by: i64) -> Option<&Frame> {
    let now = s.frames.iter().position(|f| f.level == s.frame)?;
    s.frames.get(usize::try_from(now as i64 + by).ok()?)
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

fn values(s: &Snapshot) {
    for v in s.values() {
        println!("  {}{} = {}", "  ".repeat(v.depth), v.name, v.value);
    }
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
    Simulation(sim::Event),
    Typed(String),
    /// Nothing more will be typed.
    End,
}

/// What to build and how to start afterwards.
enum Plan {
    Board(debug::Plan),
    Simulated(simulated::Plan, Circuit),
}

fn plan(project: &Project, probe: Option<&str>, simulate: bool) -> Result<Plan> {
    let found = if simulate {
        let circuit = Circuit::load(&project.root, project.board)?;
        simulated::plan(project).map(|p| Plan::Simulated(p, circuit))
    } else {
        debug::plan(project, &pins::analyze(&project.sources(), project.board), probe).map(Plan::Board)
    };
    match found {
        Ok(plan) => Ok(plan),
        Err(Unavailable::Missing(m)) => bail!("{} is not installed. {}", m.tool, m.install),
        Err(Unavailable::Other(why)) => bail!(why),
        Err(Unavailable::ChooseProbe(why)) => {
            let known: Vec<String> = PROBES.iter().map(|p| format!("  --probe {:<11} {}", p.id, p.name)).collect();
            bail!("{why}\n\nName your probe to go on, or debug without a board with --simulate:\n{}", known.join("\n"));
        }
    }
}

pub fn run(project: &Project, breaks: &[String], probe: Option<&str>, simulate: bool) -> Result<bool> {
    let mut wanted = Vec::new();
    for (ix, b) in breaks.iter().enumerate() {
        let (at, rule) = b.trim().split_once(char::is_whitespace).unwrap_or((b.trim(), ""));
        let (path, line) = place(at, project)?;
        let rule = Rule::read(rule).map_err(anyhow::Error::msg)?;
        wanted.push(Breakpoint { id: ix as u64 + 1, path, line, rule });
    }
    if let Some(p) = probe.filter(|p| !PROBES.iter().any(|x| x.id == *p)) {
        let known: Vec<&str> = PROBES.iter().map(|p| p.id).collect();
        bail!("no probe called {p}. Choose one of: {}. For another, set debug_tool in platformio.ini", known.join(", "));
    }
    let plan = plan(project, probe, simulate)?;
    let (notes, build, root) = match &plan {
        Plan::Board(p) => (&p.notes, &p.build, &p.root),
        Plan::Simulated(p, _) => (&p.notes, &p.build, &p.root),
    };
    for n in notes {
        eprintln!("{n}");
    }
    if !batch::run_steps(build.clone(), root)? {
        return Ok(false);
    }

    // From here on, Ctrl+C must not leave the debugger behind.
    let interrupted = debug::catch_interrupts();
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    let on_event = move |e| drop(events.send(Input::Debugger(e)));
    let (session, simulation) = match plan {
        Plan::Board(p) => (Session::start(&p.debugger, &p.root, wanted.clone(), Vec::new(), on_event)?, None),
        Plan::Simulated(p, circuit) => {
            let (session, tether) = Session::simulated(&p, wanted.clone(), Vec::new(), on_event);
            let tx = tx.clone();
            let simulation = Simulation::debugged(p.program, (circuit.clone(), crate::batch::schematic_beside(project)), project.board, Some(tether), move |e| {
                // Only what is shown, because there are a hundred frames a second.
                if !matches!(&e, sim::Event::Frame(f) if f.alerts.is_empty()) {
                    drop(tx.send(Input::Simulation(e)));
                }
            });
            crate::world::enter(&simulation, &crate::world::of(project, &circuit)?);
            (session, Some((simulation, circuit)))
        }
    };
    let (mut warned, mut failed, mut told) = (Vec::new(), None, false);
    let mut next_id = wanted.len() as u64 + 1;
    let mut watches = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let mut opening = false;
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
        // Looked at first: a sketch that prints without end leaves no quiet moment.
        if !told && interrupted() {
            told = true;
            session.stop();
        }
        let input = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(input) => input,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(true),
        };
        match input {
            Input::Typed(line) if line.trim().is_empty() => {}
            Input::Debugger(Event::Output(l)) => {
                // Once it runs, GDB only repeats what is shown below.
                if !ready {
                    eprintln!("{l}");
                } else if wanted.iter().any(|b| !b.rule.say.is_empty()) && !debug::is_noise(&l) {
                    println!("{l}");
                }
                if let Some(hint) = debug::explain(&l) {
                    eprintln!("  -> {hint}");
                }
            }
            Input::Debugger(Event::Ready) => {
                ready = true;
                let what = if simulation.is_some() { "The debugger holds the simulation." } else { "Connected to the board." };
                eprintln!("{what} Type h for help, q to end.");
            }
            Input::Debugger(Event::Running) => {
                eprintln!("Running.");
            }
            Input::Debugger(Event::Stopped(s)) => {
                stops_due = stops_due.saturating_sub(1);
                last = *s;
                if std::mem::take(&mut opening) {
                    values(&last);
                } else {
                    show(&last, &project.root);
                }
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
                opening = false;
                println!("{why}");
            }
            Input::Simulation(sim::Event::Line(l)) => println!("{l}"),
            Input::Simulation(sim::Event::Frame(f)) => {
                for (part, message) in f.alerts {
                    if !warned.contains(&part) {
                        let kind = simulation.as_ref().and_then(|(_, c)| c.part(part));
                        eprintln!("{}: {message}", kind.map_or("Circuit", |p| p.kind.spec().name));
                        warned.push(part);
                    }
                }
            }
            Input::Simulation(sim::Event::Ended(why)) => failed = Some(why),
            Input::Simulation(_) => {}
            // The simulation says why before the debugger ends.
            Input::Debugger(Event::Ended(None)) => return failed.map_or(Ok(true), |why| bail!(why)),
            Input::Debugger(Event::Ended(Some(why))) => bail!(why),
            Input::Typed(line) => waiting.push_back(parse(&line)),
            Input::End => typed_all = true,
        }
        while let Some(typed) = waiting.pop_front() {
            let any_time = match typed {
                Typed::Quit => by_hand,
                Typed::Break(..) | Typed::Pins(_) | Typed::Delete(_) | Typed::Watch(_) | Typed::Send(_) | Typed::Help | Typed::Do(Command::Pause) => true,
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
                Typed::Break(text, rule) => match place(&text, project) {
                    Ok((path, line)) => {
                        wanted.push(Breakpoint { id: next_id, path, line, rule });
                        next_id += 1;
                        session.send(Command::Breakpoints(wanted.clone()));
                    }
                    Err(e) => println!("{e:#}"),
                },
                Typed::Until(text) => match place(&text, project) {
                    Ok((path, line)) => {
                        stops_due += 1;
                        session.send(Command::RunTo { path, line });
                    }
                    Err(e) => println!("{e:#}"),
                },
                Typed::Open(path) => {
                    let before = open.len();
                    open.retain(|p| *p != path);
                    if open.len() == before {
                        open.push(path);
                    }
                    opening = true;
                    stops_due += 1;
                    session.send(Command::Open(open.clone()));
                }
                Typed::Pins(list) => match debug::pins(&list, project.board) {
                    Ok(_) if simulation.is_none() => println!("Only a simulated sketch can stop when a pin changes."),
                    Ok(pins) => session.send(Command::Pins(pins)),
                    Err(why) => println!("{why}"),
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
                Typed::Send(text) => match &simulation {
                    Some((s, _)) => s.send(&text),
                    None => println!("Only a simulated sketch can be sent a line here. For a board, use solder-cli monitor."),
                },
                Typed::Move(by) => {
                    match neighbour(&last, by) {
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
                Typed::Locals => values(&last),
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
                Typed::Help => println!("{HELP}{}", simulation.as_ref().map_or(String::new(), |_| format!("\n{MORE_HELP}"))),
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
        assert_eq!(parse("b src/main.cpp:3"), Typed::Break("src/main.cpp:3".into(), Rule::default()));
        assert_eq!(parse("b 3 if a > 2 say {a}"), Typed::Break("3".into(), Rule { when: "a > 2".into(), from: 0, say: "{a}".into() }));
        assert_eq!(parse("set p.x = 3"), Typed::Do(Command::Set { name: "p.x".into(), value: "3".into() }));
        assert_eq!([parse("u 9"), parse("o p"), parse("pins 4")], [Typed::Until("9".into()), Typed::Open("p".into()), Typed::Pins("4".into())]);
        assert_eq!(parse("d 2"), Typed::Delete(2));
        assert_eq!([parse("> kp=2"), parse(">go on")], [Typed::Send("kp=2".into()), Typed::Send("go on".into())]);
        for wrong in ["", "b", "b 3 when", "set x", "u", "d x", "c 3", "what"] {
            assert_eq!(parse(wrong), Typed::Help, "{wrong:?}");
        }
    }

    #[test]
    fn up_and_down_skip_what_the_stack_leaves_out() {
        let frame = |level| Frame { level, function: String::new(), path: None, line: None };
        let s = Snapshot { frame: 4, frames: vec![frame(3), frame(4), frame(7)], ..Snapshot::default() };
        assert_eq!([1, -1, 2, -2].map(|by| neighbour(&s, by).map(|f| f.level)), [Some(7), Some(3), None, None]);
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
