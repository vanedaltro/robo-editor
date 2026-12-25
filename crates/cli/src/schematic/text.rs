//! The SPICE code beside the drawing. It always says what the drawing says: an edit of the
//! drawing changes it at once, and what is typed here goes into the drawing after a pause.

use super::Pane;
use super::card::Line;
use crate::app::{App, Tone, View};
use crate::canvas::queue;
use crate::view::{self, COPPER, DIM, RED, SILK};
use anyhow::Result;
use solder_core::schematic::Editor;
use solder_core::schematic::netlist::{Netlist, Target};
use solder_core::syntax::{Language, lex};
use std::cell::Cell;
use std::ops::Range;
use std::time::{Duration, Instant};
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetInput};
use termite::{Color, KeySymbol, Modifiers, PointerButton, PointerKind, Rect, Session, Size};

/// So long nothing is typed before the drawing takes it over.
const PAUSE: Duration = Duration::from_millis(900);
const MARK: Color = Color::Rgb(0x1d, 0x3a, 0x2e);
const WORD: Color = Color::Rgb(0x5a, 0x4a, 0x12);

/// Where the caret is, and what was typed and not taken over yet.
#[derive(Default)]
pub struct Side {
    pub line: usize,
    /// In characters.
    pub column: usize,
    draft: Option<Draft>,
}

struct Draft {
    lines: Vec<String>,
    /// The revision of the drawing it started from.
    from: u64,
    typed: Option<Instant>,
    refused: Vec<(usize, String)>,
}

impl Side {
    fn lines(&self, n: &Netlist) -> Vec<String> {
        self.draft.as_ref().map_or_else(|| n.text.lines().map(String::from).collect(), |d| d.lines.clone())
    }

    /// Why the line with the caret was not taken over, or else the first one that was not.
    fn refusal(&self) -> Option<&str> {
        let all = &self.draft.as_ref()?.refused;
        all.iter().find(|r| r.0 == self.line).or(all.first()).map(|r| r.1.as_str())
    }

    /// Whether anything typed waits for the drawing.
    pub fn waits(&self) -> bool {
        self.draft.is_some()
    }
}

/// The colour of each piece of the lines, as in the editor.
fn colours(lines: &[String]) -> Vec<Vec<(Range<usize>, Color)>> {
    let text = lines.join("\n");
    let mut out = vec![Vec::new(); lines.len()];
    let (mut line, mut start) = (0, 0);
    for t in lex::lex(Language::Spice, &text) {
        let Some(color) = t.kind.paint().and_then(view::syntax_color) else { continue };
        let mut r = t.range();
        while r.start < r.end {
            while line + 1 < lines.len() && r.start > start + lines[line].len() {
                start += lines[line].len() + 1;
                line += 1;
            }
            // A token over several lines gets a piece in each.
            let end = r.end.min(start + lines[line].len());
            if end > r.start {
                out[line].push((r.start - start..end - start, color));
            }
            r.start = end.max(r.start) + 1;
        }
    }
    out
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
#[derive(Default)]
pub struct Code {
    lines: Vec<String>,
    colours: Vec<Vec<(Range<usize>, Color)>>,
    /// Lines that belong to what is chosen in the drawing, and words that do.
    marks: Vec<(usize, Option<Range<usize>>)>,
    refused: Vec<usize>,
    caret: (usize, usize),
    /// Without colours, marks are underlined.
    mono: bool,
    pub inputs: Vec<WidgetInput>,
    top: Cell<usize>,
    left: Cell<usize>,
    rows: Cell<usize>,
    /// Keeps this line in sight in the next frame.
    follow: Cell<Option<usize>>,
}

impl CustomWidget for Code {
    fn type_name(&self) -> &str {
        "spice"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        let (wide, high) = (area.width as usize, area.height as usize);
        self.rows.set(high);
        if wide < 3 || high == 0 {
            return;
        }
        let mut top = self.top.get().min(self.lines.len().saturating_sub(high));
        if let Some(l) = self.follow.take() {
            let margin = 2.min((high - 1) / 2);
            top = top.min(l.saturating_sub(margin)).max((l + margin + 1).saturating_sub(high));
        }
        self.top.set(top);
        let room = wide - 1;
        let left = if context.focused() { self.left.get().min(self.caret.1).max((self.caret.1 + 1).saturating_sub(room)) } else { 0 };
        self.left.set(left);
        for (i, line) in self.lines.iter().enumerate().skip(top).take(high) {
            let y = area.y + (i - top) as i32;
            let whole = self.marks.iter().any(|m| m.0 == i && m.1.is_none());
            let wrong = self.refused.contains(&i);
            let base = if whole && !self.mono { CellStyle::new().bg(MARK) } else { CellStyle::new() };
            buf.set_style(Rect::new(area.x, y, area.width, 1), base);
            if wrong {
                buf.set_string(area.x, y, "!", CellStyle::new().fg(RED).bold());
            } else if whole {
                buf.set_string(area.x, y, "▌", CellStyle::new().fg(COPPER));
            }
            let mut style = vec![base.fg(if wrong { RED } else { SILK }); line.len()];
            for (range, color) in self.colours.get(i).into_iter().flatten().filter(|_| !wrong) {
                style[range.clone()].fill(base.fg(*color));
            }
            for (_, range) in self.marks.iter().filter(|m| m.0 == i) {
                let Some(range) = range.clone().filter(|r| r.end <= line.len()) else { continue };
                for s in &mut style[range] {
                    *s = if self.mono { s.underlined() } else { s.bg(WORD) };
                }
            }
            for (column, (byte, c)) in line.char_indices().enumerate().skip(left).take(room) {
                buf.set_string(area.x + 1 + (column - left) as i32, y, c.encode_utf8(&mut [0; 4]), style[byte]);
            }
        }
        let (line, column) = self.caret;
        if context.focused() && (top..top + high).contains(&line) {
            let at = Rect::new(area.x + 1 + (column - left) as i32, area.y + (line - top) as i32, 1, 1);
            buf.set_style(at, CellStyle::new().reversed());
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 5), Size::new(200, 60))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        queue(&mut self.inputs, event, true, context)
    }

    fn accessibility(&self) -> Accessibility {
        Accessibility::default().label("SPICE code").value(self.lines.get(self.caret.0).cloned().unwrap_or_default())
    }
}

fn bytes(line: &str, column: usize) -> usize {
    line.char_indices().nth(column).map_or(line.len(), |c| c.0)
}

impl App {
    /// Fills the widget from the drawing, or from what is being typed.
    pub fn show_code(&mut self) {
        let mono = self.screens.dots;
        let typing = self.desk.pane == Pane::Code;
        let Some(doc) = self.desk.doc() else { return self.desk.code.update(|c| c.lines.clear()) };
        // The drawing changed under what was typed here.
        let stale = doc.code.draft.as_ref().is_some_and(|d| d.from != doc.ed.revision());
        if stale {
            doc.code.draft = None;
        }
        let n = doc.ed.netlist();
        let marks: Vec<_> = if doc.code.waits() {
            Vec::new()
        } else {
            let whole = |t: Target| matches!(t, Target::Part(_) | Target::Directive(_));
            doc.ed.selected_text().into_iter().map(|(l, s)| (l, (!whole(s.target)).then_some(s.start..s.end))).collect()
        };
        let lines = doc.code.lines(&n);
        let side = &mut doc.code;
        side.line = side.line.min(lines.len().saturating_sub(1));
        side.column = side.column.min(lines.get(side.line).map_or(0, |l| l.chars().count()));
        let refused = side.draft.iter().flat_map(|d| &d.refused).map(|r| r.0).collect();
        let caret = (side.line, side.column);
        self.desk.code.update(|c| {
            // While the keys go to the drawing, the text only moves when something else gets chosen.
            if typing && caret != c.caret {
                c.follow.set(Some(caret.0));
            } else if !typing && marks != c.marks {
                c.follow.set(marks.first().map(|m| m.0));
            }
            if c.lines != lines {
                c.colours = colours(&lines);
                c.lines = lines;
            }
            (c.marks, c.refused, c.caret, c.mono) = (marks, refused, caret, mono);
        });
        if stale {
            self.say("The drawing changed, so what was typed in the code and not taken over is gone.", Tone::Warning);
        }
    }

    /// What the line at the bottom says while the caret is in the code.
    pub fn code_info(&mut self) -> Vec<(String, Color)> {
        let Some(doc) = self.desk.doc() else { return Vec::new() };
        if let Some(why) = doc.code.refusal() {
            return vec![(why.to_string(), RED)];
        }
        if doc.code.waits() {
            return vec![("Changed. The drawing follows in a moment.".into(), DIM)];
        }
        let n = doc.ed.netlist();
        let text = match doc.target(&n) {
            Some(Target::Part(id)) => part_words(&doc.ed, id, None),
            Some(Target::Field { part, field }) => part_words(&doc.ed, part, Some(field)),
            Some(Target::Net { sheet, net }) => format!("Net {}. Connections change in the drawing, not here.", n.net_name(sheet, net)),
            Some(Target::Analysis(_)) => "What to simulate. F5 runs it.".into(),
            Some(Target::Directive(_)) => "A line of SPICE from the drawing".into(),
            Some(Target::Model) => "A model that comes with Solder. The line of the part names another one.".into(),
            Some(Target::Sheet(_)) => "A sheet becomes a subcircuit".into(),
            Some(Target::Imported(_)) => "Models from a file of the project".into(),
            Some(Target::Title) => "The title".into(),
            None => "Values, models and lines with a dot can be changed here, wires in the drawing.".into(),
        };
        vec![(text, DIM)]
    }

    /// Everything the code received since the last call.
    pub fn code_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.desk.code.update(|d| std::mem::take(&mut d.inputs)) {
            if self.desk.pane != Pane::Code {
                self.settle_move();
                self.desk.pane = Pane::Code;
            }
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.code_key(key, modifiers, session)?,
                WidgetInput::Paste { text } | WidgetInput::Text { text } => self.type_code(|side, lines| {
                    let mut parts = text.split('\n').map(|t| t.trim_end_matches('\r'));
                    insert(side, lines, parts.next().unwrap_or(""));
                    for p in parts {
                        split(side, lines);
                        insert(side, lines, p);
                    }
                }),
                WidgetInput::Pointer { kind: PointerKind::Wheel { y, .. }, .. } => self.desk.code.read(|c| {
                    let last = c.lines.len().saturating_sub(c.rows.get());
                    c.top.set(c.top.get().saturating_add_signed(y as isize * 3).min(last));
                }),
                WidgetInput::Pointer { column, row, kind: PointerKind::Down(PointerButton::Left), .. } => {
                    let (line, column) = self.desk.code.read(|c| (c.top.get() + row as usize, (c.left.get() + column as usize).saturating_sub(1)));
                    self.go_in_code(line, column);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn code_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        self.status = None;
        self.clear_confirm();
        let page = self.desk.code.read(|c| c.rows.get()).max(2) - 1;
        let Some(doc) = self.desk.doc() else { return Ok(()) };
        let (line, column) = (doc.code.line, doc.code.column);
        match key {
            KeySymbol::Escape => {
                if doc.code.draft.take().is_none() {
                    return self.go_to_pane(Pane::Drawing, session);
                }
            }
            KeySymbol::Up => self.go_in_code(line.saturating_sub(1), column),
            KeySymbol::Down => self.go_in_code(line + 1, column),
            KeySymbol::PageUp => self.go_in_code(line.saturating_sub(page), column),
            KeySymbol::PageDown => self.go_in_code(line + page, column),
            KeySymbol::Character('z' | 'Z') if modifiers.control => {
                if modifiers.shift {
                    self.schematic_history(false);
                } else if doc.code.draft.take().is_none() {
                    self.schematic_history(true);
                }
            }
            KeySymbol::Character('y') if modifiers.control => self.schematic_history(false),
            KeySymbol::Enter => self.type_code(split),
            KeySymbol::Backspace if column == 0 => self.type_code(|side, lines| {
                if side.line > 0 {
                    let end = lines.remove(side.line);
                    side.line -= 1;
                    side.column = lines[side.line].chars().count();
                    lines[side.line].push_str(&end);
                }
            }),
            KeySymbol::Left | KeySymbol::Right | KeySymbol::Home | KeySymbol::End => {
                let n = doc.ed.netlist();
                let mut l = Line { text: doc.code.lines(&n).get(line).cloned().unwrap_or_default(), at: column };
                l.key(&key, modifiers);
                self.go_in_code(line, l.at);
            }
            _ => self.type_code(|side, lines| {
                // Delete at the end of a line brings the next one up.
                if key == KeySymbol::Delete && side.column == lines[side.line].chars().count() && side.line + 1 < lines.len() {
                    let next = lines.remove(side.line + 1);
                    return lines[side.line].push_str(&next);
                }
                let mut l = Line { text: std::mem::take(&mut lines[side.line]), at: side.column };
                l.key(&key, modifiers);
                (lines[side.line], side.column) = (l.text, l.at);
            }),
        }
        Ok(())
    }

    /// Changes the text. The drawing follows when nothing more is typed.
    fn type_code(&mut self, change: impl FnOnce(&mut Side, &mut Vec<String>)) {
        let Some(doc) = self.desk.doc() else { return };
        let n = doc.ed.netlist();
        let before = doc.code.lines(&n);
        let mut lines = before.clone();
        if lines.is_empty() {
            lines.push(String::new());
        }
        change(&mut doc.code, &mut lines);
        if lines != before {
            doc.code.draft = Some(Draft { lines, from: doc.ed.revision(), typed: Some(Instant::now()), refused: Vec::new() });
        }
    }

    /// Moves the caret, and marks what is there in the drawing.
    pub fn go_in_code(&mut self, line: usize, column: usize) {
        if self.desk.doc().is_some_and(|d| d.code.line != line) {
            self.take_code();
        }
        let Some(doc) = self.desk.doc() else { return };
        let n = doc.ed.netlist();
        let lines = doc.code.lines(&n);
        doc.code.line = line.min(lines.len().saturating_sub(1));
        doc.code.column = column.min(lines.get(doc.code.line).map_or(0, |l| l.chars().count()));
        self.mark_from_code();
    }

    fn mark_from_code(&mut self) {
        let Some(doc) = self.desk.doc().filter(|d| !d.code.waits()) else { return };
        let n = doc.ed.netlist();
        let target = doc.target(&n);
        self.reveal(target);
    }

    /// Marks a part or net in the drawing and brings it into sight.
    pub fn reveal(&mut self, target: Option<Target>) {
        let Some(doc) = self.desk.doc() else { return };
        let sheet = doc.ed.sheet_index();
        doc.ed.selection.clear();
        doc.held = false;
        let Some(target) = target else { return };
        doc.ed.reveal(target);
        let s = doc.ed.sheet();
        let place = doc.ed.selection.iter().find_map(|id| {
            let label = s.label(*id).map(|l| l.at);
            s.part(*id).map(|p| p.at).or(label).or(s.wire(*id).map(|w| w.from)).or(s.directives.iter().find(|d| d.id == *id).map(|d| d.at))
        });
        if let Some(at) = place {
            doc.cursor = at;
        }
        if doc.ed.sheet_index() != sheet {
            doc.above = if doc.ed.sheet_index() == 0 { Vec::new() } else { vec![(0, 0)] };
            self.fit_drawing();
        }
        self.desk.drawing.read(|d| d.follow());
    }

    /// Tab: to the next value that can be changed.
    pub fn next_value(&mut self, forward: bool) {
        // Or the places below would be those of the old text.
        if !self.take_code() {
            return;
        }
        let Some(doc) = self.desk.doc() else { return };
        let n = doc.ed.netlist();
        let mut stops = Vec::new();
        for ((i, l), text) in n.lines.iter().enumerate().zip(n.text.lines()) {
            let fields = l.spans.iter().filter(|s| matches!(s.target, Target::Field { .. }));
            stops.extend(fields.map(|s| (i, text[..s.start].chars().count())));
        }
        let now = (doc.code.line, doc.code.column);
        let next = if forward { stops.iter().find(|s| **s > now).or(stops.first()) } else { stops.iter().rev().find(|s| **s < now).or(stops.last()) };
        if let Some((line, column)) = next.copied() {
            self.go_in_code(line, column);
        }
    }

    /// Takes over what was typed after a pause. Returns whether anything happened.
    pub fn follow_code(&mut self) -> bool {
        let due = self.desk.doc().and_then(|d| d.code.draft.as_ref()?.typed).is_some_and(|t| t.elapsed() >= PAUSE);
        if due && self.view == View::Schematic {
            self.take_code();
        }
        due
    }

    /// Puts what was typed into the drawing. Returns false if it was refused.
    pub fn take_code(&mut self) -> bool {
        let Some(doc) = self.desk.doc() else { return true };
        let now = doc.ed.revision();
        let Some(draft) = doc.code.draft.as_mut().filter(|d| d.from == now) else { return true };
        draft.typed = None;
        let text = draft.lines.join("\n") + "\n";
        match doc.ed.apply_text(&text) {
            Ok(done) => {
                doc.code.draft = None;
                let ids: Vec<u32> = doc.ed.sheet().ids().collect();
                doc.ed.selection.retain(|id| ids.contains(id));
                if !done.is_empty() {
                    self.say(done.join(" "), Tone::Success);
                }
                true
            }
            Err(refused) => {
                draft.refused = refused.into_iter().map(|r| (r.line, r.message)).collect();
                false
            }
        }
    }
}

fn split(side: &mut Side, lines: &mut Vec<String>) {
    let at = bytes(&lines[side.line], side.column);
    let end = lines[side.line].split_off(at);
    side.line += 1;
    side.column = 0;
    lines.insert(side.line, end);
}

fn insert(side: &mut Side, lines: &mut [String], text: &str) {
    let mut l = Line { text: std::mem::take(&mut lines[side.line]), at: side.column };
    l.insert(text);
    (lines[side.line], side.column) = (l.text, l.at);
}

fn part_words(ed: &Editor, id: u32, field: Option<usize>) -> String {
    let part = ed.schematic().sheets.iter().find_map(|s| s.part(id));
    let Some((p, s)) = part.and_then(|p| Some((p, ed.library().get(&p.symbol)?))) else { return String::new() };
    match field.and_then(|f| s.fields.get(f)) {
        Some(f) if !f.unit.is_empty() => format!("{} of {} ({}), in {}", f.label, p.name, s.name, f.unit),
        Some(f) => format!("{} of {} ({})", f.label, p.name, s.name),
        None => format!("{} ({})", p.name, s.name),
    }
}

impl super::Doc {
    /// What the caret in the code stands on.
    fn target(&self, n: &Netlist) -> Option<Target> {
        let line = n.text.lines().nth(self.code.line)?;
        n.at(self.code.line, bytes(line, self.code.column))
    }
}
