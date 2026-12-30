//! All language servers of one project: the one for its programs, and one for
//! Verilog, which starts with the first such file.

use super::{Client, Completion, Event, Hover, Pending, Position, Server, Target};
use crate::call::Help;
use crate::project::{Kind, Project};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

type Report = Arc<dyn Fn(Server, Event) + Send + Sync>;

pub struct Clients {
    project: Project,
    /// Circuit files alone need no server for programs.
    code: Option<Client>,
    pub(super) verilog: Mutex<Option<Arc<Client>>>,
    /// The server for Verilog to use, instead of looking for one.
    pub(super) program: Option<PathBuf>,
    report: Report,
}

impl Clients {
    /// `on_event` also learns which server speaks. For `variables` see
    /// [`Client::start_for_builds_with`].
    pub fn start(variables: Vec<(String, String)>, project: Project, on_event: impl Fn(Server, Event) + Send + Sync + 'static) -> Self {
        let report: Report = Arc::new(on_event);
        let code = (project.kind != Kind::Hardware).then(|| {
            let (server, report) = (Server::of(&project), report.clone());
            Client::start_for_builds_with(variables, project.clone(), move |e| report(server, e))
        });
        Self { project, code, verilog: Mutex::default(), program: Server::Verilog.chosen(), report }
    }

    /// Which server is for this file, whether it runs or not.
    pub fn server(&self, path: &Path) -> Option<Server> {
        let code = Server::of(&self.project);
        [code, Server::Verilog].into_iter().find(|s| s.reads(path) && (*s != code || self.code.is_some()))
    }

    fn with<T>(&self, path: &Path, act: impl FnOnce(&Client) -> T) -> Option<T> {
        match self.server(path)? {
            Server::Verilog => {
                // Not under the lock, as an answer may come at once and ask again.
                let client = self.verilog.lock().unwrap_or_else(|e| e.into_inner()).clone();
                client.map(|c| act(&c))
            }
            _ => self.code.as_ref().map(act),
        }
    }

    pub fn is_ready(&self, path: &Path) -> bool {
        self.with(path, Client::is_ready).unwrap_or(false)
    }

    /// Tells the right server what a file says now, and starts the one for Verilog if need be.
    pub fn sync(&self, path: &Path, text: &str) {
        if self.server(path) == Some(Server::Verilog) {
            self.verilog.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| {
                let report = self.report.clone();
                Arc::new(Client::start_server(Server::Verilog, self.project.clone(), self.program.clone(), move |e| report(Server::Verilog, e)))
            });
        }
        self.with(path, |c| c.sync(path, text));
    }

    pub fn saved(&self, path: &Path) {
        self.with(path, |c| c.saved(path));
    }

    pub fn close(&self, path: &Path) {
        self.with(path, |c| c.close(path));
    }

    /// See [`Client::build_starts`].
    pub fn build_starts(&self) {
        self.code.iter().for_each(Client::build_starts);
    }

    pub fn build_finished(&self, built: bool) {
        self.code.iter().for_each(|c| c.build_finished(built));
    }

    pub fn completion(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Vec<Completion>>) + Send + 'static) -> Pending {
        self.with(path, |c| c.completion(path, at, reply)).unwrap_or(NOTHING)
    }

    pub fn hover(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Option<Hover>>) + Send + 'static) -> Pending {
        self.with(path, |c| c.hover(path, at, reply)).unwrap_or(NOTHING)
    }

    pub fn signature(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Option<Help>>) + Send + 'static) -> Pending {
        self.with(path, |c| c.signature(path, at, reply)).unwrap_or(NOTHING)
    }

    pub fn definition(&self, path: &Path, at: Position, reply: impl FnOnce(Result<Vec<Target>>) + Send + 'static) -> Pending {
        self.with(path, |c| c.definition(path, at, reply)).unwrap_or(NOTHING)
    }
}

/// No server reads the file: the reply is dropped without a word.
const NOTHING: Pending = Pending(Weak::new(), 0);
