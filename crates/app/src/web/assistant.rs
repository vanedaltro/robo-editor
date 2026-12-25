//! The assistant needs programs and secrets that a web page has no place for, so
//! in the browser demo nothing of it is left but these answers.

use crate::workspace::{Problem, Workspace};
use gpui::{AnyElement, Context, IntoElement as _, Window, div};
use solder_core::agent::Rest;

#[derive(Default)]
pub struct Start {
    pub rest: Rest,
}

impl Start {
    pub fn begin() -> Self {
        Self::default()
    }
}

pub struct Assistant {
    pub open: bool,
    pub questions: Vec<()>,
}

impl Assistant {
    pub fn new(_: &mut Start, _: &mut Window, _: &mut Context<Workspace>) -> Self {
        Self { open: false, questions: Vec::new() }
    }
    pub fn leave(&mut self) {}
    pub fn wait(&self) {}
}

impl Workspace {
    pub fn listen_to_assistants(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    pub fn window_came_or_went(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    pub fn toggle_assistant(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    pub fn ask_about(&mut self, _: &Problem, _: &mut Window, _: &mut Context<Self>) {}
    pub fn render_assistant(&mut self, _: &mut Context<Self>) -> AnyElement {
        div().into_any_element()
    }
}
