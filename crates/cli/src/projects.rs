//! Another board, a new project and the ones opened before, without leaving the editor.

use crate::assistant::Assistant;
use crate::app::{App, Connection, Prompt, Tone};
use crate::batch;
use crate::picker::{Item, Pick};
use crate::view;
use anyhow::Result;
use solder_core::board::{BOARDS, Board};
use solder_core::project::{self, Project, Template};
use solder_core::recent;
use std::path::{Path, PathBuf};
use termite::Session;

/// What a new project will be, while its folder is being asked for.
pub type Wanted = (Template, &'static Board);

fn boards(now: Option<&Board>, pick: impl Fn(&'static Board) -> Pick) -> Vec<Item> {
    let detail = |b: &Board| if now.is_some_and(|n| n.id == b.id) { "now" } else { b.id };
    BOARDS.iter().map(|b| Item::new(b.name, detail(b), pick(b))).collect()
}

pub fn choose_board(app: &mut App, session: &mut Session) -> Result<()> {
    let items = boards(Some(app.project.board), Pick::Board);
    app.pick("Board of this project", items, session)
}

/// Makes the project one for another board.
pub fn set_board(app: &mut App, board: &'static Board, session: &mut Session) -> Result<()> {
    if app.busy_debugging() || app.job.is_some() {
        app.say("Stop what is running before changing the board.", Tone::Hint);
        return Ok(());
    }
    // The switch rewrites platformio.ini and circuit.json, so unsaved copies must win or lose first.
    if let Some(name) = unsaved(app) {
        app.say(format!("Save {name} before changing the board."), Tone::Error);
        return Ok(());
    }
    let old = app.project.board;
    if let Err(e) = app.project.set_board(board) {
        app.say(format!("{e:#}"), Tone::Error);
        return Ok(());
    }
    if matches!(app.link, Some(Connection::Simulation(_))) {
        app.disconnect();
    }
    app.retarget_circuit(old, board);
    app.reload_unchanged(session)?;
    let robot = app.rewire_robot(session);
    if app.language.running() {
        app.start_language();
    }
    app.analyze(Some(session));
    if let Some(why) = robot {
        app.say(why, Tone::Error);
        return Ok(());
    }
    let lost = app.problems.iter().filter(|p| p.at.is_some()).count();
    let note = if lost > 0 { format!(" {lost} problems in the code, see Problems.") } else { String::new() };
    app.say(format!("The project is now for the {}.{note}", board.name), if lost > 0 { Tone::Warning } else { Tone::Success });
    Ok(())
}

/// The names of what is not saved, if anything.
pub fn unsaved(app: &App) -> Option<String> {
    let mut names: Vec<String> = app.buffers.iter().filter(|b| b.dirty).map(|b| app.relative(&b.path)).collect();
    if app.circuit_dirty() {
        names.push("the circuit".into());
    }
    if app.world_dirty() {
        names.push("the world".into());
    }
    (!names.is_empty()).then(|| names.join(", "))
}

pub fn choose_template(app: &mut App, session: &mut Session) -> Result<()> {
    let items = Template::ALL.into_iter().map(|t| Item::new(format!("{}: {}", t.name(), t.description()), "", Pick::Template(t)));
    app.pick("New project from", items.collect(), session)
}

pub fn choose_board_for(app: &mut App, t: Template, session: &mut Session) -> Result<()> {
    app.pick("For which board", boards(None, |b| Pick::ProjectBoard(t, b)), session)
}

pub fn ask_place(app: &mut App, t: Template, board: &'static Board, session: &mut Session) -> Result<()> {
    app.wanted = Some((t, board));
    app.ask(Prompt::NewProject, session)
}

/// A typed folder. A plain name goes next to the open project, not into it.
pub fn folder(app: &App, text: &str) -> PathBuf {
    let text = text.trim();
    let home = text.strip_prefix("~/").and_then(|rest| Some(std::env::home_dir()?.join(rest)));
    let beside = app.project.root.parent().unwrap_or(&app.project.root);
    home.unwrap_or_else(|| beside.join(text))
}

/// Creates the project and opens it. Returns why not, if so.
pub fn create(app: &mut App, text: &str, session: &mut Session) -> Result<bool> {
    let Some((template, board)) = app.wanted else { return Ok(true) };
    let path = folder(app, text);
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        app.say("Type a name for the new folder, such as my-robot", Tone::Error);
        return Ok(false);
    };
    if path.starts_with(&app.project.root) {
        app.say("That is inside the open project. Type a plain name to put it next to it.", Tone::Error);
        return Ok(false);
    }
    // Before anything is written, so a refusal leaves nothing behind.
    if !can_leave(app) {
        return Ok(true);
    }
    match project::create(parent, name, template, board) {
        Ok(made) => {
            app.wanted = None;
            switch(app, &made.root, session)?;
            Ok(true)
        }
        Err(e) => {
            app.say(format!("{e:#}"), Tone::Error);
            Ok(false)
        }
    }
}

pub fn choose_recent(app: &mut App, session: &mut Session) -> Result<()> {
    let others: Vec<PathBuf> = recent::load().into_iter().filter(|p| *p != app.project.root).collect();
    if others.is_empty() {
        app.say("No other project was opened before. The command \"Open another project folder\" opens one.", Tone::Hint);
        return Ok(());
    }
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let place = |p: &Path| p.parent().map(|p| p.display().to_string()).unwrap_or_default();
    let items = others.into_iter().map(|p| Item::new(name(&p), place(&p), Pick::Project(p))).collect();
    app.pick("Project", items, session)
}

fn can_leave(app: &mut App) -> bool {
    let why = if app.job.is_some() || app.busy_debugging() {
        "Stop what is running before opening another project.".into()
    } else if let Some(names) = unsaved(app) {
        format!("Not saved: {names}. Save or undo that before opening another project.")
    } else {
        return true;
    };
    app.say(why, Tone::Warning);
    false
}

/// Opens another project in place of this one.
pub fn switch(app: &mut App, folder: &Path, session: &mut Session) -> Result<()> {
    if !can_leave(app) {
        return Ok(());
    }
    let opened: Result<Project> = batch::open(folder);
    let mut new = match opened.and_then(|p| App::new(p, app.port.clone())) {
        Ok(new) => new,
        Err(e) => {
            app.say(format!("{e:#}"), Tone::Error);
            return Ok(());
        }
    };
    // The session still knows the old editors by their keys, so the new ones need others.
    let used = app.next_key - view::EDITORS;
    new.buffers.iter_mut().for_each(|b| b.key += used);
    new.next_key += used;
    new.input = app.input + 1;
    new.fit(termite::Size::new(app.width, app.height));
    new.remembers = app.remembers;
    app.wipe_marks(session)?;
    let language = app.language.running();
    app.assistant.leave();
    let mut assistant = Assistant::new(app.assistant.start.clone(), app.assistant.file.clone());
    // Its fields too.
    (assistant.store, assistant.field) = (app.assistant.store.clone(), app.assistant.field + 1);
    new.assistant = assistant;
    *app = new;
    if language {
        app.start_language();
    }
    app.remember();
    app.say(format!("Opened {}", app.project.root.display()), Tone::Success);
    app.show(session)?;
    app.focus_editor(session)
}

impl App {
    /// Puts the project first in the list both apps share.
    pub fn remember(&self) {
        if self.remembers {
            recent::add(&self.project.root);
        }
    }
}
