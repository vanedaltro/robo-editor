//! A list to choose from by typing some of a name. All commands, files, ports,
//! boards, templates and search results use this one popup.

use crate::app::{App, Prompt, Tone};
use crate::canvas::queue;
use crate::view::{self, COPPER, DIM, SILK};
use crate::{actions, projects};
use anyhow::Result;
use solder_core::board::Board;
use solder_core::project::Template;
use std::cell::Cell;
use std::path::PathBuf;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetHandle, WidgetInput};
use termite::{Color, KeySymbol, Layer, PointerButton, PointerKind, Rect, Session, Size, fuzzy_match};

const BACK: Color = Color::Rgb(0x10, 0x20, 0x1a);
const HERE: Color = Color::Rgb(0x2a, 0x6a, 0x50);
const WIDEST: u16 = 78;
const TALLEST: u16 = 18;

/// What a row stands for.
#[derive(Clone, Debug)]
pub enum Pick {
    Action(u64),
    File(PathBuf),
    /// A line and column in a file.
    Place(PathBuf, u32, u32),
    Port(String),
    Baud(u32),
    Board(&'static Board),
    /// A new project starts with its template, then its board.
    Template(Template),
    ProjectBoard(Template, &'static Board),
    Project(PathBuf),
    Probe(&'static str),
    /// A new schematic, empty or from an example.
    Schematic(Option<&'static str>),
    Analysis(&'static str),
    Simulator(&'static str),
    /// A file with parts, seen from the schematic.
    PartFile(String),
    /// The language of a new block.
    Block(solder_core::syntax::Language),
    /// By its place in the list of ready modules.
    BlockExample(usize),
    /// A mistake in the open schematic.
    Finding(usize),
    /// A voltage or current, to put on the curves or take off.
    Curve(String),
    /// A setting of the robot builder.
    Robot(&'static str),
    BuildRobot,
    /// The rows are only to be read.
    Nothing,
}

#[derive(Clone)]
pub struct Item {
    pub text: String,
    /// Shown dimmed at the right, such as the key.
    pub detail: String,
    pub pick: Pick,
}

impl Item {
    pub fn new(text: impl Into<String>, detail: impl Into<String>, pick: Pick) -> Self {
        Self { text: text.into(), detail: detail.into(), pick }
    }
}

/// The mounted list. The app fills it when it opens and reads `inputs` after each event.
#[derive(Default)]
pub struct Picker {
    title: String,
    items: Vec<Item>,
    filter: String,
    /// Indices of the items that fit the filter, best first.
    found: Vec<usize>,
    at: usize,
    inputs: Vec<WidgetInput>,
    top: Cell<usize>,
    rows: Cell<usize>,
}

/// How well a name fits what was typed: whole words first, then letters in order.
fn score(filter: &str, text: &str) -> Option<f64> {
    let (filter, text) = (filter.to_lowercase(), text.to_lowercase());
    let mut words = filter.split_whitespace().peekable();
    words.peek()?;
    let starts = |w: &str| text.starts_with(w) || text.contains(&format!(" {w}")) || text.contains(&format!("/{w}"));
    if words.clone().all(|w| text.contains(w)) {
        return Some(1e6 * words.filter(|w| starts(w)).count() as f64 + 1e5 - text.len() as f64);
    }
    fuzzy_match(filter.trim(), &text).map(|m| m.0)
}

impl Picker {
    fn new(title: impl Into<String>, items: Vec<Item>) -> Self {
        let mut p = Self { title: title.into(), items, ..Self::default() };
        p.sift();
        p
    }

    fn sift(&mut self) {
        self.at = 0;
        self.top.set(0);
        if self.filter.trim().is_empty() {
            self.found = (0..self.items.len()).collect();
            return;
        }
        let fits = |(i, item): (usize, &Item)| {
            let best = score(&self.filter, &item.text).or_else(|| score(&self.filter, &item.detail).map(|s| s - 1e7))?;
            Some((i, best))
        };
        let mut found: Vec<(usize, f64)> = self.items.iter().enumerate().filter_map(fits).collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.found = found.into_iter().map(|f| f.0).collect();
    }

    fn step(&mut self, by: isize) {
        self.at = self.at.saturating_add_signed(by).min(self.found.len().saturating_sub(1));
    }

    /// Takes one input. Returns what was chosen, if something was.
    fn input(&mut self, input: WidgetInput) -> Option<Pick> {
        let page = self.rows.get().max(2) as isize - 1;
        match input {
            WidgetInput::Key { key, modifiers, .. } => match key {
                KeySymbol::Up => self.step(-1),
                KeySymbol::Down => self.step(1),
                KeySymbol::PageUp => self.step(-page),
                KeySymbol::PageDown => self.step(page),
                KeySymbol::Home => self.at = 0,
                KeySymbol::End => self.at = self.found.len().saturating_sub(1),
                KeySymbol::Enter => return self.chosen(),
                KeySymbol::Backspace => {
                    self.filter.pop();
                    self.sift();
                }
                KeySymbol::Character(c) if !modifiers.control && !modifiers.alt => {
                    self.filter.push(c);
                    self.sift();
                }
                _ => {}
            },
            WidgetInput::Text { text } | WidgetInput::Paste { text } => {
                self.filter.extend(text.chars().filter(|c| !c.is_control()));
                self.sift();
            }
            WidgetInput::Pointer { kind: PointerKind::Wheel { y, .. }, .. } => self.step(y as isize),
            WidgetInput::Pointer { row, kind: PointerKind::Down(PointerButton::Left), .. } => {
                let ix = self.top.get() + (row as usize).checked_sub(1)?;
                if ix < self.found.len() {
                    self.at = ix;
                    return self.chosen();
                }
            }
            _ => {}
        }
        None
    }

    fn chosen(&self) -> Option<Pick> {
        self.found.get(self.at).map(|i| self.items[*i].pick.clone())
    }
}

/// The popup, kept between frames so it does not lose what was typed.
pub struct Popup {
    pub open: bool,
    list: WidgetHandle<Picker>,
}

impl Default for Popup {
    fn default() -> Self {
        Self { open: false, list: WidgetHandle::new(Picker::default()) }
    }
}

impl Popup {
    pub fn covers(&self, column: u16, row: u16, width: u16, height: u16) -> bool {
        self.layer(width, height).is_some_and(|l| {
            let (x, y) = (column as i32 - l.x as i32, row as i32 - l.y as i32);
            (0..l.size.columns as i32).contains(&x) && (0..l.size.rows as i32).contains(&y)
        })
    }

    pub fn go(&self, ix: usize) {
        self.list.update(|p| p.at = ix.min(p.found.len().saturating_sub(1)));
    }

    /// Where the popup lies over the screen, if it is open.
    pub fn layer(&self, width: u16, height: u16) -> Option<Layer> {
        if !self.open {
            return None;
        }
        let rows = self.list.read(|p| p.items.len()) as u16 + 1;
        let size = Size::new(width.min(WIDEST).max(1), rows.min(TALLEST).min(height.saturating_sub(3)).max(1));
        let node = self.list.node(view::PICKER);
        Some(Layer { x: ((width - size.columns) / 2) as i16, y: 1, size, node })
    }
}

impl App {
    /// Shows a list to choose from, in place of the one that may be open.
    pub fn pick(&mut self, title: impl Into<String>, items: Vec<Item>, session: &mut Session) -> Result<()> {
        self.popup.list.update(|p| *p = Picker::new(title, items));
        self.popup.open = true;
        self.prompt = None;
        self.show(session)?;
        Ok(session.focus(view::PICKER)?)
    }

    /// The command list, with the key of each command, so that the keys can be learned here.
    pub fn show_commands(&mut self, session: &mut Session) -> Result<()> {
        let items = actions::all().into_iter().filter(|a| a.id != actions::COMMANDS);
        let items = items.map(|a| Item::new(a.name, a.key, Pick::Action(a.id))).collect();
        self.pick("Command", items, session)
    }

    pub fn close_picker(&mut self, session: &mut Session) -> Result<()> {
        if std::mem::take(&mut self.popup.open) {
            self.show(session)?;
            self.focus_editor(session)?;
        }
        Ok(())
    }

    pub fn picker_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.popup.list.update(|p| std::mem::take(&mut p.inputs)) {
            if matches!(input, WidgetInput::Key { key: KeySymbol::Escape, .. }) {
                return self.close_picker(session);
            }
            if let Some(pick) = self.popup.list.update(|p| p.input(input)) {
                self.close_picker(session)?;
                return self.picked(pick, session);
            }
        }
        Ok(())
    }

    fn picked(&mut self, pick: Pick, session: &mut Session) -> Result<()> {
        match pick {
            Pick::Action(id) => self.act(id, session),
            Pick::File(path) => self.open(&path, None, session),
            Pick::Place(path, line, column) => self.open(&path, Some((line, column)), session),
            Pick::Port(port) => {
                self.say(format!("Port: {}", view::port_name(&port)), Tone::Plain);
                self.port = Some(port);
                Ok(())
            }
            Pick::Baud(baud) => {
                self.set_baud(baud);
                Ok(())
            }
            Pick::Board(board) => projects::set_board(self, board, session),
            Pick::Template(t) => projects::choose_board_for(self, t, session),
            Pick::ProjectBoard(t, board) => projects::ask_place(self, t, board, session),
            Pick::Project(folder) => projects::switch(self, &folder, session),
            Pick::Probe(id) => self.debug_with(id, session),
            Pick::Schematic(example) => self.ask_schematic(example, session),
            Pick::Analysis(line) => {
                self.add_analysis(line);
                Ok(())
            }
            Pick::BlockExample(ix) => {
                self.add_block_example(ix);
                Ok(())
            }
            Pick::Block(language) => self.ask(Prompt::NewBlock(language), session),
            Pick::PartFile(file) => {
                self.add_part_file(&file);
                Ok(())
            }
            Pick::Simulator(name) => {
                self.use_simulator(name);
                Ok(())
            }
            Pick::Finding(ix) => {
                self.show_finding(ix);
                Ok(())
            }
            Pick::Curve(name) => {
                self.toggle_curve(&name);
                Ok(())
            }
            Pick::Robot(key) => self.choose_robot(key, session),
            Pick::BuildRobot => self.build_robot(session),
            Pick::Nothing => Ok(()),
        }
    }

    /// Ctrl+O: the project's files by name.
    pub fn pick_file(&mut self, session: &mut Session) -> Result<()> {
        let files = solder_core::find::files(&self.project);
        let items = files.into_iter().map(|p| Item::new(self.relative(&p).replace('\\', "/"), "", Pick::File(p))).collect();
        self.pick("Open", items, session)
    }
}

impl CustomWidget for Picker {
    fn type_name(&self) -> &str {
        "picker"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, _: &RenderContext<'_>) {
        let (width, height) = (area.width as usize, area.height as usize);
        buf.fill(area, " ", CellStyle::new().fg(SILK).bg(BACK));
        if width < 8 || height == 0 {
            return;
        }
        let ink = |c: Color| CellStyle::new().fg(c);
        let title = format!(" {}: ", self.title);
        let after = buf.set_stringn(area.x, area.y, &title, width, ink(COPPER).bold());
        let count = format!("{} ", self.found.len());
        let room = (area.x + area.width as i32 - after).max(0) as usize;
        // The end of a long filter is what is being typed.
        let shown: String = {
            let most = room.saturating_sub(count.len() + 2);
            let long = self.filter.chars().count();
            self.filter.chars().skip(long.saturating_sub(most)).collect()
        };
        let caret = buf.set_stringn(after, area.y, &shown, room, ink(SILK));
        buf.set_stringn(caret, area.y, "▏", 1, ink(COPPER));
        buf.set_stringn(area.x + area.width as i32 - count.len() as i32, area.y, &count, count.len(), ink(DIM));
        let rows = height - 1;
        self.rows.set(rows);
        let top = self.top.get().min(self.at).max((self.at + 1).saturating_sub(rows));
        self.top.set(top);
        if self.found.is_empty() && rows > 0 {
            buf.set_stringn(area.x + 3, area.y + 1, "Nothing fits. Backspace takes letters back.", width - 3, ink(DIM));
        }
        for (row, (ix, item)) in self.found.iter().enumerate().skip(top).take(rows).enumerate() {
            let (y, item) = (area.y + 1 + row as i32, &self.items[*item]);
            let here = ix == self.at;
            if here {
                buf.set_style(Rect::new(area.x, y, area.width, 1), CellStyle::new().bg(HERE));
                // Also seen without colour.
                buf.set_stringn(area.x + 1, y, "▸", 1, ink(COPPER));
            }
            let detail = item.detail.chars().count().min(width / 2);
            let room = width.saturating_sub(detail + 5);
            buf.set_stringn(area.x + 3, y, &item.text, room, if here { ink(SILK).bold() } else { ink(SILK) });
            buf.set_stringn(area.x + (width - detail - 1) as i32, y, &item.detail, detail, ink(DIM));
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 2), Size::new(WIDEST, TALLEST))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        queue(&mut self.inputs, event, true, context)
    }

    fn accessibility(&self) -> Accessibility {
        let now = self.found.get(self.at).map_or("nothing", |i| self.items[*i].text.as_str());
        Accessibility::default().label(self.title.clone()).value(now.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_words_come_before_scattered_letters() {
        let names = ["Clean build files", "Build, or cancel what is running", "Next panel"];
        let mut p = Picker::new("x", names.iter().map(|n| Item::new(*n, "F7", Pick::Nothing)).collect());
        p.filter = "build".into();
        p.sift();
        assert_eq!(p.found.len(), 2);
        p.filter = "nxpan".into();
        p.sift();
        assert_eq!(p.found, [2]);
        p.filter = "zzz".into();
        p.sift();
        assert!(p.found.is_empty() && p.chosen().is_none());
        // The key finds a command too.
        p.filter = "f7".into();
        p.sift();
        assert_eq!(p.found.len(), 3);
    }
}
