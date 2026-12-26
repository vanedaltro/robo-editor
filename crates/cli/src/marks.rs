//! The margin of the text with its line numbers, and what lies over the text:
//! breakpoints, the line where the program stands, and mistakes at the end of
//! their lines. The text editor has no such margin, so overlays fill the room
//! that the stylesheet leaves beside it.

use crate::app::{App, View};
use crate::view::{self, BLUE, COPPER, DIM, RED};
use solder_core::debug::{self, Breakpoint, Rule, moved};
use std::path::{Path, PathBuf};
use termite::text::{WidthProfile, str_width};
use termite::{Color, Overlay, OverlayKind, Rect, Session, Style, Widget};

const BACK: Color = Color::Rgb(0x0b, 0x11, 0x0e);
const HERE: Color = Color::Rgb(0x5a, 0x45, 0x10);
/// Overlays with these numbers belong to this file.
const FIRST: u64 = 5_000_000;
/// A shorter message would say nothing.
const LEAST: usize = 12;

#[derive(Clone)]
pub struct Mark {
    pub at: Breakpoint,
    /// Why the debugger could not set it.
    pub refused: Option<String>,
}

/// What the margin of all files shows.
#[derive(Default)]
pub struct Marks {
    pub breakpoints: Vec<Mark>,
    /// Where the program stands.
    pub current: Option<(PathBuf, u32)>,
    next_id: u64,
    painted: Vec<Overlay>,
}

/// The rows an edit replaced: first row, column where it starts, last row before and after.
fn change(old: &str, new: &str) -> (u32, u32, u32, u32) {
    let same = |a: &[u8], b: &[u8]| a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let start = same(a, b);
    let most = a.len().min(b.len()) - start;
    let end = a.iter().rev().zip(b.iter().rev()).take(most).take_while(|(x, y)| x == y).count();
    let rows = |t: &[u8]| t.iter().filter(|c| **c == b'\n').count() as u32;
    let row = rows(&a[..start]);
    let column = start - a[..start].iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
    (row, column as u32, row + rows(&a[start..a.len() - end]), row + rows(&b[start..b.len() - end]))
}

impl Marks {
    /// Whether anything in this file has to follow its edits.
    pub fn concern(&self, path: &Path) -> bool {
        self.breakpoints.iter().any(|m| m.at.path == path) || self.current.as_ref().is_some_and(|c| c.0 == path)
    }

    /// Keeps the marks of a file on their lines when its text changes.
    pub fn follow(&mut self, path: &Path, old: &str, new: &str) {
        let (row, column, before, after) = change(old, new);
        let shift = |line: &mut u32| *line = moved(*line, row, column, before, after);
        self.breakpoints.iter_mut().filter(|m| m.at.path == path).for_each(|m| shift(&mut m.at.line));
        self.current.iter_mut().filter(|c| c.0 == path).for_each(|c| shift(&mut c.1));
        // Two on one line would need two presses to remove.
        let mut seen = Vec::new();
        self.breakpoints.retain(|m| {
            let place = (m.at.path.clone(), m.at.line);
            !seen.contains(&place) && { seen.push(place); true }
        });
    }

    /// Sets a breakpoint, or removes the one that is there.
    pub fn flip(&mut self, path: &Path, line: u32) {
        let before = self.breakpoints.len();
        self.breakpoints.retain(|m| m.at.path != path || m.at.line != line);
        if self.breakpoints.len() == before {
            self.next_id += 1;
            self.breakpoints.push(Mark { at: Breakpoint { id: self.next_id, path: path.into(), line, rule: Rule::default() }, refused: None });
        }
    }

    pub fn rule(&self, path: &Path, line: u32) -> Option<&Rule> {
        self.breakpoints.iter().find(|m| m.at.path == path && m.at.line == line).map(|m| &m.at.rule)
    }

    /// Gives the breakpoint of a line another rule, and sets it if there is none.
    pub fn set_rule(&mut self, path: &Path, line: u32, rule: Rule) {
        if self.rule(path, line).is_none() {
            self.flip(path, line);
        }
        // A new number, so that the debugger takes it as another one.
        self.next_id += 1;
        if let Some(m) = self.breakpoints.iter_mut().find(|m| m.at.path == path && m.at.line == line) {
            (m.at.rule, m.at.id, m.refused) = (rule, self.next_id, None);
        }
    }

    /// The breakpoints of the last time that this project was open.
    pub fn restore(&mut self, root: &Path) {
        let kept = debug::marks::kept(root, self.next_id + 1);
        self.next_id += kept.len() as u64;
        self.breakpoints = kept.into_iter().map(|at| Mark { at, refused: None }).collect();
    }

    pub fn list(&self) -> Vec<Breakpoint> {
        self.breakpoints.iter().map(|m| m.at.clone()).collect()
    }
}

fn paint(foreground: Color, background: Color, bold: bool) -> Style {
    let mut style = Style::new();
    (style.foreground, style.background, style.bold) = (foreground, background, bold);
    style
}

pub fn width(text: &str) -> usize {
    str_width(text, WidthProfile::default())
}

/// Columns of the line numbers, the marks and the space around them.
pub fn margin(text: &str) -> usize {
    (text.bytes().filter(|b| *b == b'\n').count() + 1).to_string().len() + 3
}

impl App {
    /// The line a click in the margin is about, if it is one.
    pub fn margin_line(&self, column: u16, row: u16, session: &Session) -> Option<u32> {
        let b = self.buffers.get(self.active).filter(|_| self.view == View::Code && !self.popup.open)?;
        let Some(Widget::Editor(e)) = session.widget(b.key) else { return None };
        let area = view::text_area(self);
        let (x, y) = (column as i32 - area.x, row as i32 - area.y);
        let line = y + e.scroll_y as i32;
        let lines = e.editor.value().matches('\n').count() as i32 + 1;
        let inside = y >= 0 && y < area.height as i32 && line < lines;
        (inside && (0..margin(e.editor.value()) as i32).contains(&x)).then_some(line as u32)
    }

    fn wanted_marks(&self, session: &Session) -> Vec<Overlay> {
        let Some(b) = self.buffers.get(self.active).filter(|_| self.view == View::Code) else { return Vec::new() };
        let Some(Widget::Editor(e)) = session.widget(b.key) else { return Vec::new() };
        let about = |p: &&crate::batch::Problem| p.at.as_ref().is_some_and(|a| a.0 == b.path);
        let problems: Vec<_> = self.problems.iter().filter(about).collect();
        let (text, area) = (e.editor.value(), view::text_area(self));
        let (margin, left, top) = (margin(text), e.scroll_x as i32, e.scroll_y as usize);
        let popup = self.layer().map(|l| Rect::new(l.x as i32, l.y as i32, l.size.columns, l.size.rows));
        let here = self.marks.current.as_ref().filter(|c| c.0 == b.path);
        let beside = here.map(|c| debug::beside(text, c.1, &self.debug.snapshot.locals)).unwrap_or_default();
        let mut out = Vec::new();
        let mut put = |x: i32, y: i32, text: String, style: Style| {
            let bounds = Rect::new(area.x + x, area.y + y, width(&text) as u16, 1);
            // Overlays lie on top of everything, also of an open list.
            if popup.is_none_or(|p| p.intersection(bounds).empty()) {
                out.push(Overlay { id: FIRST + out.len() as u64, kind: OverlayKind::Tooltip, bounds, text, style, owner: None });
            }
        };
        for (row, line) in text.split('\n').enumerate().skip(top).take(area.height as usize) {
            let y = (row - top) as i32;
            let here = self.marks.current.as_ref().is_some_and(|(p, l)| *p == b.path && *l == row as u32);
            let mark = self.marks.breakpoints.iter().find(|m| m.at.path == b.path && m.at.line == row as u32);
            let problem = problems.iter().find(|p| p.at.as_ref().is_some_and(|a| a.1 == row as u32));
            // Signs and not only colours, for terminals without them.
            let (sign, ink) = match (mark, problem) {
                (Some(m), _) if m.refused.is_some() => ("○", RED),
                (Some(m), _) if !m.at.rule.say.is_empty() => ("◆", BLUE),
                (Some(m), _) if m.at.rule != Rule::default() => ("◉", RED),
                (Some(_), _) => ("●", RED),
                (None, Some(p)) => ("!", view::severity_color(p.severity)),
                (None, None) if here => (" ", COPPER),
                _ => ("│", DIM),
            };
            let ink = if here { COPPER } else { ink };
            let number = format!("{:>1$} {sign}{2}", row + 1, margin - 3, if here { "▶" } else { " " });
            put(0, y, number, paint(ink, if here { HERE } else { BACK }, here || mark.is_some()));
            // Behind the end of the line, where nobody types over it.
            let after = margin as i32 + width(line) as i32 + 2 - left;
            let room = area.width as i32 - after;
            let said = beside.iter().find(|v| v.0 == row as u32);
            let (mut message, ink) = match (said, problem) {
                (Some((_, v)), _) => (v.clone(), DIM),
                (None, Some(p)) => (format!("◂ {}", p.message.lines().next().unwrap_or("")), view::severity_color(p.severity)),
                (None, None) => continue,
            };
            if after >= margin as i32 && room >= LEAST as i32 && !line.contains('\t') {
                while width(&message) > room as usize {
                    message.pop();
                }
                put(after, y, message, paint(ink, BACK, false));
            }
        }
        out
    }

    /// Brings the marks in line with the text. Runs before every frame.
    pub fn paint_marks(&mut self, session: &mut Session) -> Result<(), termite::Error> {
        // Lays the text out, so that its scroll position is the one about to be
        // drawn. The answer is about scroll areas, which an editor is not.
        let _ = session.scroll_state(1);
        let wanted = self.wanted_marks(session);
        if wanted == self.marks.painted {
            return Ok(());
        }
        for old in self.marks.painted.iter().skip(wanted.len()) {
            session.dismiss_overlay(old.id)?;
        }
        for (ix, o) in wanted.iter().enumerate() {
            if self.marks.painted.get(ix) != Some(o) {
                session.show_overlay(o.clone())?;
            }
        }
        self.marks.painted = wanted;
        Ok(())
    }

    /// Takes the marks off a session that another project takes over.
    pub fn wipe_marks(&mut self, session: &mut Session) -> Result<(), termite::Error> {
        for old in std::mem::take(&mut self.marks.painted) {
            session.dismiss_overlay(old.id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_stay_on_their_lines_while_typing() {
        let path = PathBuf::from("main.cpp");
        let after = |old: &str, new: &str, line: u32| {
            let mut m = Marks::default();
            m.flip(&path, line);
            m.follow(&path, old, new);
            m.breakpoints[0].at.line
        };
        let old = "a\nb\nc\nd";
        assert_eq!(after(old, "new\na\nb\nc\nd", 2), 3, "a line above");
        assert_eq!(after(old, "a\nb\nc\nd\nnew", 2), 2, "a line below");
        assert_eq!(after(old, "a\nb\nxc\nd", 2), 2, "typing in the line");
        assert_eq!(after(old, "a\nd", 3), 1, "lines above removed");
        assert_eq!(after("a\nb", "a\nb\n", 1), 1, "Enter at the end of the line");
    }

    #[test]
    fn two_breakpoints_that_end_up_on_one_line_are_one() {
        let path = PathBuf::from("main.cpp");
        let mut m = Marks::default();
        m.flip(&path, 1);
        m.flip(&path, 2);
        m.follow(&path, "a\nb\nc\nd", "a\nd");
        assert_eq!(m.breakpoints.len(), 1);
        m.flip(&path, m.breakpoints[0].at.line);
        assert!(m.breakpoints.is_empty());
    }
}
