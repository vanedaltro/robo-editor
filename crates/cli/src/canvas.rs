//! Draws the circuit in terminal cells: two columns and one row for each 0.1 inch hole.

use crate::view::{BLUE, COPPER, DIM, GREEN, RED, SILK, YELLOW, severity_color};
use solder_core::own::{self, Own};
use solder_core::board::{Board, Pad};
use solder_core::circuit::{Circuit, Device, End, HOLE_ROWS, Kind, Part, Spec, WIRE_COLORS, Wire, board_pad};
use solder_core::diagnostics::Severity;
use solder_core::edit::format_value;
use solder_core::engine::Frame;
use solder_core::live::Pins;
use std::cell::Cell;
use termite::immediate::{Buffer, CellStyle};
use termite::widget_api::{Accessibility, CustomWidget, EventContext, EventResult, Measure, RenderContext, WidgetInput};
use termite::{Color, KeySymbol, PointerKind, Rect, Size};

const CLOTH: Color = Color::Rgb(0x0b, 0x11, 0x0e);
const PLASTIC: Color = Color::Rgb(0x26, 0x2b, 0x28);
const HOLE: Color = Color::Rgb(0x6c, 0x78, 0x71);
const PCB: Color = Color::Rgb(0x14, 0x40, 0x2f);
const BODY: Color = Color::Rgb(0x33, 0x45, 0x58);
const CHOSEN: Color = Color::Rgb(0x6a, 0x4a, 0x12);
const LEG: Color = Color::Rgb(0xd8, 0xdd, 0xd6);
/// Below this width the list and the drawing take turns.
const WIDE: i32 = 84;
const SIDE: i32 = 38;

pub type Spot = (i32, i32);

/// What the arrow keys and Enter do at the moment.
#[derive(Clone, Default, PartialEq, Debug)]
pub enum Tool {
    #[default]
    None,
    Wire(End),
    /// Choosing a part to add, by typing some of its name.
    Choose { filter: String, at: usize },
    Place { kind: Kind, turns: u8 },
    /// Parts that follow the cursor, and what to return to.
    Move { parts: Vec<u32>, before: Circuit, from: Spot, chosen: u32 },
    /// The list of keys, from this row on.
    Help(usize),
}

pub const HELP: &[(&str, &str)] = &[
    ("Arrows", "Move; with Shift, five holes"),
    ("Enter", "Start a wire here, or end it"),
    ("a", "Add a part"),
    ("m", "Move the part"),
    ("r", "Rotate the part"),
    ("d", "Delete the part or wire"),
    ("e", "Set the value"),
    ("c", "Next colour or type"),
    ("+ -", "Turn a knob"),
    ("v", "Choose the value, if it has several"),
    ("h", "Hold a button down"),
    ("x  X", "Break it, mend everything"),
    ("u  U", "Undo, redo"),
    ("[ ]", "Previous or next part or wire"),
    ("Space", "Choose what lies underneath"),
    ("g", "Go to a pin, hole or part"),
    ("l", "List or drawing, if narrow"),
    ("L", "Load the file from disk again"),
    ("Ctrl+S", "Save circuit.json"),
    ("Esc", "Cancel"),
    ("F2", "Back to the code"),
];

/// The part kinds a user can add whose name or group contains `filter`.
pub fn menu(filter: &str, own: &[Own]) -> Vec<&'static Spec> {
    let filter = filter.trim().to_lowercase();
    let fits = |s: &&Spec| !s.group.is_empty() && (s.name.to_lowercase().contains(&filter) || s.group.to_lowercase().contains(&filter));
    own::specs(own).filter(fits).collect()
}

/// The mounted view. The app fills it before each frame and reads `inputs` after.
pub struct Canvas {
    pub circuit: Option<Circuit>,
    /// The parts from the project's own files.
    pub own: Vec<Own>,
    pub board: &'static Board,
    pub cursor: Spot,
    pub selected: Option<u32>,
    pub tool: Tool,
    pub frame: Option<Frame>,
    pub pins: Pins,
    pub faults: Vec<(u32, Severity)>,
    /// Parts and wires that are broken on purpose, and how.
    pub broken: Vec<(u32, String)>,
    /// Two lines below the drawing, or why there is no drawing.
    pub info: [(String, Color); 2],
    /// In a narrow terminal, show the list instead of the drawing.
    pub listing: bool,
    pub inputs: Vec<WidgetInput>,
    /// The grid point in the top left cell.
    origin: Cell<Option<Spot>>,
    size: Cell<Spot>,
    list_top: Cell<usize>,
}

/// What lies under the mouse.
pub enum Hit {
    Grid(Spot),
    Item(u32),
    Menu(usize),
    Nothing,
}

/// Keys the app gives its own meaning stay with the app.
pub fn queue(inputs: &mut Vec<WidgetInput>, event: &WidgetInput, escape: bool, context: &mut EventContext) -> EventResult {
    let wanted = match event {
        WidgetInput::Key { key: KeySymbol::Character(c), modifiers, .. } if modifiers.control => matches!(c.to_ascii_lowercase(), 'z' | 'y'),
        WidgetInput::Key { key: KeySymbol::Escape, .. } => escape,
        WidgetInput::Key { key: KeySymbol::Function(_), .. } => false,
        WidgetInput::Key { .. } | WidgetInput::Paste { .. } | WidgetInput::Text { .. } => true,
        WidgetInput::Pointer { kind, .. } => *kind != PointerKind::Move,
        _ => false,
    };
    if !wanted {
        return EventResult::Ignored;
    }
    inputs.push(event.clone());
    context.emit("input");
    EventResult::Consumed
}

/// Rows of text below the drawing. In a very low view the drawing comes first.
fn notes(height: i32) -> i32 {
    (height - 3).clamp(0, 2)
}

/// Moves a window of `size` as little as possible so that `at` is inside it.
fn reveal(from: i32, at: i32, size: i32, margin: i32) -> i32 {
    let margin = margin.min((size - 1) / 2).max(0);
    from.min(at - margin).max(at + margin + 1 - size)
}

pub fn part_title(p: &Part) -> String {
    let spec = p.kind.spec();
    let model = p.model().map(|m| format!(" {}", m.name)).unwrap_or_default();
    let value = spec.value.as_ref().map(|v| format!(" {} {}", format_value(p.value), v.unit)).unwrap_or_default();
    format!("{}{model}{value}", spec.name)
}

/// `GPIO4`, `a12` or `LED A`.
pub fn end_name(c: &Circuit, e: End, board: &Board) -> String {
    let Some(p) = c.part(e.part) else { return String::new() };
    let name = p.terminal_name(e.terminal, board);
    if p.kind == Kind::Board || p.kind.columns().is_some() { name } else { format!("{} {name}", p.kind.spec().name) }
}

/// The cells of a wire: along one row, then along one column. Neighbours take
/// the two sides in turn, so fewer of them hide each other.
fn route(c: &Circuit, w: &Wire, board: &Board) -> Option<Vec<(Spot, char)>> {
    let (a, b) = (c.end_position(w.a, board)?, c.end_position(w.b, board)?);
    let (a, b) = if w.id.is_multiple_of(2) { (a, b) } else { (b, a) };
    let (ax, bx) = (a.0 * 2, b.0 * 2);
    let mut out = Vec::new();
    let line = |from: i32, to: i32| from.min(to)..=from.max(to);
    out.extend(line(ax, bx).filter(|x| *x != bx).map(|x| ((x, a.1), '─')));
    out.extend(line(a.1, b.1).filter(|y| *y != a.1 || ax == bx).map(|y| ((bx, y), '│')));
    if ax != bx {
        let corner = match (ax < bx, a.1.cmp(&b.1)) {
            (_, std::cmp::Ordering::Equal) => '─',
            (true, std::cmp::Ordering::Less) => '┐',
            (true, _) => '┘',
            (false, std::cmp::Ordering::Less) => '┌',
            (false, _) => '└',
        };
        out.push(((bx, a.1), corner));
    }
    Some(out)
}

/// The parts and wires at a grid point, the most likely one first.
pub fn things_at(c: &Circuit, (x, y): Spot, board: &Board) -> Vec<u32> {
    let end = c.end_at(x, y, board);
    let inside = |p: &&Part| {
        let (l, t, r, b) = p.bounds(board);
        let (fx, fy) = (x as f32, y as f32);
        (fx >= l && fx <= r && fy >= t && fy <= b) || end.is_some_and(|e| e.part == p.id)
    };
    let (flat, raised): (Vec<&Part>, Vec<&Part>) = c.parts.iter().filter(inside).partition(|p| p.kind.columns().is_some());
    let (boards, parts): (Vec<&Part>, Vec<&Part>) = raised.into_iter().partition(|p| p.kind == Kind::Board);
    let ends = |w: &&Wire| [w.a, w.b].iter().any(|e| c.end_position(*e, board) == Some((x, y)));
    let passes = |w: &&Wire| route(c, w, board).is_some_and(|r| r.iter().any(|(at, _)| at.1 == y && at.0.div_euclid(2) == x));
    let mut wires: Vec<u32> = c.wires.iter().rev().filter(ends).map(|w| w.id).collect();
    // A wire is drawn below the parts it passes.
    if parts.is_empty() && boards.is_empty() {
        let crossing: Vec<u32> = c.wires.iter().rev().filter(passes).map(|w| w.id).filter(|id| !wires.contains(id)).collect();
        wires.extend(crossing);
    }
    let ids = |parts: Vec<&Part>| parts.into_iter().rev().map(|p| p.id).collect::<Vec<_>>();
    [ids(parts), wires, ids(boards), ids(flat)].concat()
}

/// A part that exists only to be drawn.
pub fn ghost(kind: Kind, (x, y): Spot, turns: u8) -> Part {
    let mut c = Circuit::default();
    c.add(kind, x, y);
    let mut part = c.parts.remove(0);
    part.turns = turns;
    part
}

pub fn rgb(c: u32) -> Color {
    Color::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Black wires would vanish on a dark terminal.
pub fn wire_ink(color: usize) -> Color {
    if color == 1 { Color::Rgb(0x9a, 0xa3, 0x9e) } else { rgb(WIRE_COLORS[color % WIRE_COLORS.len()]) }
}

pub const WIRE_NAMES: [&str; WIRE_COLORS.len()] = ["red", "black", "yellow", "blue", "green", "orange", "violet"];

pub fn mix(a: Color, b: Color, share: f32) -> Color {
    let (Color::Rgb(r, g, b1), Color::Rgb(x, y, z)) = (a, b) else { return a };
    let m = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * share.clamp(0., 1.)) as u8;
    Color::Rgb(m(r, x), m(g, y), m(b1, z))
}

struct Row {
    id: Option<u32>,
    text: String,
    ink: Color,
    mark: Color,
}

impl Canvas {
    pub fn new(board: &'static Board) -> Self {
        Self {
            circuit: None,
            own: Vec::new(),
            board,
            cursor: (0, 0),
            selected: None,
            tool: Tool::None,
            frame: None,
            pins: Pins::new(),
            faults: Vec::new(),
            broken: Vec::new(),
            info: Default::default(),
            listing: false,
            inputs: Vec::new(),
            origin: Cell::new(None),
            size: Cell::new((0, 0)),
            list_top: Cell::new(0),
        }
    }

    /// Columns of the drawing and of the list beside it.
    fn split(&self, width: i32) -> (i32, i32) {
        let over = matches!(self.tool, Tool::Choose { .. } | Tool::Help(_)) || self.listing;
        if width >= WIDE { (width - SIDE, SIDE) } else if over { (0, width) } else { (width, 0) }
    }

    /// Rows and columns of the grid that fit in the drawing.
    pub fn visible(&self) -> Spot {
        let (width, height) = self.size.get();
        ((self.split(width).0 / 2).max(1), (height - notes(height)).max(1))
    }

    /// Scrolls, and returns the cursor moved so that it stays in sight.
    pub fn scroll(&self, dx: i32, dy: i32) -> Spot {
        let (w, h) = self.visible();
        let (x, y) = self.origin.get().unwrap_or_default();
        let (x, y) = (x + dx, y + dy);
        self.origin.set(Some((x, y)));
        let clamp = |at: i32, from: i32, size: i32, margin: i32| {
            let margin = margin.min((size - 1) / 2).max(0);
            at.clamp(from + margin, from + size - 1 - margin)
        };
        (clamp(self.cursor.0, x, w, 2), clamp(self.cursor.1, y, h, 1))
    }

    pub fn hit(&self, column: u16, row: u16) -> Hit {
        let (width, height) = self.size.get();
        let (column, row) = (column as i32, row as i32);
        let (drawing, _) = self.split(width);
        if row >= height - notes(height) {
            return Hit::Nothing;
        }
        if column < drawing {
            let o = self.origin.get().unwrap_or_default();
            return Hit::Grid((o.0 + column / 2, o.1 + row));
        }
        let ix = self.list_top.get() + row as usize;
        match &self.tool {
            // The first row holds what was typed.
            Tool::Choose { filter, .. } => match ix.checked_sub(1).filter(|i| row > 0 && *i < menu(filter, &self.own).len()) {
                Some(i) => Hit::Menu(i),
                None => Hit::Nothing,
            },
            Tool::Help(_) => Hit::Nothing,
            _ => self.rows().get(ix).and_then(|r| r.id).map_or(Hit::Nothing, Hit::Item),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let Some(c) = &self.circuit else { return Vec::new() };
        let head = |text: String| Row { id: None, text, ink: DIM, mark: DIM };
        let broken = |id: u32| self.broken.iter().filter(|b| b.0 == id).map(|b| format!("  ✗ {}", b.1)).collect::<String>();
        let mut rows = vec![head(format!("PARTS {}", c.parts.len()))];
        for p in &c.parts {
            let fault = self.faults.iter().filter(|f| f.0 == p.id).map(|f| f.1).min();
            let reading = self.frame.as_ref().and_then(|f| f.reading(p));
            rows.push(Row {
                id: Some(p.id),
                text: format!("{} #{}{}", part_title(p), p.id, reading.map(|r| format!("  {r}")).unwrap_or_default()) + &broken(p.id),
                ink: SILK,
                mark: fault.map_or(GREEN, severity_color),
            });
        }
        rows.push(head(format!("WIRES {}", c.wires.len())));
        for w in &c.wires {
            let text = format!("{} to {}", end_name(c, w.a, self.board), end_name(c, w.b, self.board)) + &broken(w.id);
            rows.push(Row { id: Some(w.id), text, ink: SILK, mark: wire_ink(w.color) });
        }
        rows
    }

    fn draw_side(&self, area: Rect, buf: &mut Buffer) {
        let (x, width, height) = (area.x + 1, (area.width as usize).saturating_sub(1), area.height as i32);
        if height < 1 || width < 4 {
            return;
        }
        let ink = |c| CellStyle::new().fg(c);
        let reveal_row = |at: usize, height: i32| {
            let top = reveal(self.list_top.get() as i32, at as i32, height, 1).max(0);
            self.list_top.set(top as usize);
            top as usize
        };
        match &self.tool {
            Tool::Help(top) => {
                for (i, (key, what)) in HELP.iter().skip(*top).take(height as usize).enumerate() {
                    buf.set_stringn(x, area.y + i as i32, key, width, ink(COPPER));
                    buf.set_stringn(x + 8, area.y + i as i32, what, width.saturating_sub(8), ink(SILK));
                }
            }
            Tool::Choose { filter, at } => {
                let asked = if filter.is_empty() { "Add: type a name".into() } else { format!("Add: {filter}▏") };
                buf.set_stringn(x, area.y, &asked, width, ink(COPPER).bold());
                let found = menu(filter, &self.own);
                if found.is_empty() {
                    buf.set_stringn(x, area.y + 1, "No part has this name.", width, ink(DIM));
                }
                let top = reveal_row(*at, height - 1);
                for (i, s) in found.iter().enumerate().skip(top).take(height as usize - 1) {
                    let y = area.y + 1 + (i - top) as i32;
                    if i == *at {
                        buf.set_style(Rect::new(x, y, width as u16, 1), CellStyle::new().bg(CHOSEN));
                    }
                    buf.set_stringn(x, y, s.name, width, ink(SILK));
                    buf.set_stringn(x + 25, y, s.group, width.saturating_sub(25), ink(DIM));
                }
            }
            _ => {
                let rows = self.rows();
                let at = rows.iter().position(|r| r.id.is_some() && r.id == self.selected);
                let top = reveal_row(at.unwrap_or(0), height).min(rows.len().saturating_sub(1));
                for (i, r) in rows.iter().skip(top).take(height as usize).enumerate() {
                    let y = area.y + i as i32;
                    if r.id.is_none() {
                        buf.set_stringn(x, y, &r.text, width, ink(r.ink).bold());
                        continue;
                    }
                    if r.id == self.selected {
                        buf.set_style(Rect::new(x, y, width as u16, 1), CellStyle::new().bg(CHOSEN));
                    }
                    buf.set_stringn(x, y, "●", width, ink(r.mark));
                    buf.set_stringn(x + 2, y, &r.text, width.saturating_sub(2), ink(r.ink));
                }
            }
        }
    }

    fn draw_grid(&self, area: Rect, buf: &mut Buffer, focused: bool) {
        let Some(c) = &self.circuit else { return };
        let board = self.board;
        let (w, h) = (area.width as i32 / 2, area.height as i32);
        let first = || {
            let edges = c.parts.iter().map(|p| p.bounds(board));
            let corner = edges.fold((f32::MAX, f32::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
            if c.parts.is_empty() { (0, 0) } else { (corner.0.floor() as i32 - 1, corner.1.floor() as i32) }
        };
        let o = self.origin.get().unwrap_or_else(first);
        let o = (reveal(o.0, self.cursor.0, w, 2), reveal(o.1, self.cursor.1, h, 1));
        self.origin.set(Some(o));
        let cell = |x: i32, y: i32| (area.x + (x - o.0) * 2, area.y + y - o.1);

        for p in c.parts.iter().filter(|p| p.kind.columns().is_some()) {
            self.draw_breadboard(p, buf, &cell);
        }
        let (chosen, others): (Vec<&Wire>, Vec<&Wire>) = c.wires.iter().partition(|w| Some(w.id) == self.selected);
        for (list, bold) in [(others, false), (chosen, true)] {
            for w in list {
                let ink = CellStyle::new().fg(wire_ink(w.color));
                for ((x, y), glyph) in route(c, w, board).unwrap_or_default() {
                    let glyph = if bold { heavy(glyph) } else { glyph };
                    buf.set_string(area.x + x - o.0 * 2, area.y + y - o.1, &glyph.to_string(), ink);
                }
            }
        }
        for p in c.parts.iter().filter(|p| p.kind.columns().is_none()) {
            self.draw_part(p, buf, &cell, Some(p.id) == self.selected);
        }
        if let Tool::Place { kind, turns } = self.tool {
            let p = ghost(kind, self.cursor, turns);
            if kind.columns().is_some() { self.draw_breadboard(&p, buf, &cell) } else { self.draw_part(&p, buf, &cell, true) }
        }
        for w in &c.wires {
            for e in [w.a, w.b] {
                if let Some((x, y)) = c.end_position(e, board) {
                    let (x, y) = cell(x, y);
                    buf.set_string(x, y, if Some(w.id) == self.selected { "◆" } else { "●" }, CellStyle::new().fg(wire_ink(w.color)));
                }
            }
        }
        if let Tool::Wire(from) = self.tool
            && let Some((x, y)) = c.end_position(from, board)
        {
            let (x, y) = cell(x, y);
            buf.set_style(Rect::new(x, y, 2, 1), CellStyle::new().bg(BLUE).fg(CLOTH));
        }
        let (x, y) = cell(self.cursor.0, self.cursor.1);
        let color = if focused { COPPER } else { DIM };
        buf.set_style(Rect::new(x, y, 2, 1), CellStyle::new().bg(color).fg(CLOTH));
    }

    fn draw_breadboard(&self, p: &Part, buf: &mut Buffer, cell: &dyn Fn(i32, i32) -> (i32, i32)) {
        let (l, t, r, b) = p.bounds(self.board);
        let (x, y) = cell(l.ceil() as i32, t.ceil() as i32);
        let size = ((r.floor() - l.ceil()) as i32 + 1, (b.floor() - t.ceil()) as i32 + 1);
        let bg = if Some(p.id) == self.selected { Color::Rgb(0x3a, 0x34, 0x24) } else { PLASTIC };
        buf.fill(clip(x, y, size.0 * 2, size.1), " ", CellStyle::new().bg(bg));
        let rows = HOLE_ROWS.len();
        for t in 0..p.terminal_count(self.board) {
            let (x, y) = p.position(t, self.board);
            let (x, y) = cell(x, y);
            let ink = match t % rows {
                0 | 12 => RED,
                1 | 13 => BLUE,
                _ => HOLE,
            };
            buf.set_string(x, y, "·", CellStyle::new().fg(ink));
        }
        if !p.turns.is_multiple_of(4) {
            return;
        }
        let ink = CellStyle::new().fg(DIM);
        for col in (0..p.kind.columns().unwrap_or(0)).filter(|c| *c == 0 || (c + 1) % 5 == 0) {
            let (x, y) = cell(p.x + col, p.y - 1);
            buf.set_string(x, y, &format!("{}", col + 1), ink);
        }
        for (row, dy) in HOLE_ROWS.iter().enumerate() {
            let (x, y) = cell(p.x - 1, p.y + dy);
            buf.set_string(x, y, &p.terminal_name(row, self.board)[..1], ink);
        }
    }

    fn draw_part(&self, p: &Part, buf: &mut Buffer, cell: &dyn Fn(i32, i32) -> (i32, i32), chosen: bool) {
        let board = self.board;
        let state = self.frame.as_ref().and_then(|f| f.parts.get(&p.id));
        let (l, t, r, b) = p.bounds(board);
        let (left, top) = (l.ceil() as i32, t.ceil() as i32);
        let (w, h) = ((r.floor() as i32 - left + 1) * 2, b.floor() as i32 - top + 1);
        let (x, y) = cell(left, top);
        let mut bg = if p.kind == Kind::Board { PCB } else { BODY };
        if let Device::Led { rgb: color, .. } = p.device() {
            // Dark when off, so a lit one stands out.
            let lit = state.map_or(0., |s| if s.burnt { 0. } else { s.level.clamp(0., 1.).sqrt() });
            bg = mix(mix(CLOTH, rgb(color), 0.25), rgb(color), lit);
        } else if chosen {
            bg = CHOSEN;
        }
        let burnt = state.is_some_and(|s| s.burnt);
        buf.fill(clip(x, y, w, h), " ", CellStyle::new().bg(bg));

        let spec = p.kind.spec();
        let value = spec.value.as_ref().map(|v| format!("{}{}", format_value(p.value), v.unit));
        let name = p.model().map_or(if p.kind == Kind::Board { board.name } else { spec.name }, |m| m.name);
        let mut lines: Vec<String> = Vec::new();
        if burnt {
            lines.push("burnt".into());
        }
        lines.extend(value);
        if h > lines.len() as i32 {
            lines.insert(0, name.into());
        }
        lines.truncate(h.max(0) as usize);
        let bright = matches!(bg, Color::Rgb(r, g, b) if r as u32 + g as u32 + b as u32 > 380);
        let ink = CellStyle::new().fg(if burnt { RED } else if bright { CLOTH } else { SILK });
        let ink = if chosen { ink.bold() } else { ink };
        for (i, line) in lines.iter().enumerate() {
            let used = (line.chars().count() as i32).min(w);
            buf.set_stringn(x + (w - used) / 2, y + (h - lines.len() as i32) / 2 + i as i32, line, w.max(0) as usize, ink);
        }

        let inward = [(0, 1), (-1, 0), (0, -1), (1, 0)][p.turns as usize % 4];
        for t in 0..p.terminal_count(board) {
            let (tx, ty) = p.position(t, board);
            let (x, y) = cell(tx, ty);
            buf.set_string(x, y, "●", CellStyle::new().fg(if chosen { YELLOW } else { LEG }));
            if p.kind != Kind::Board {
                let first: String = p.terminal_name(t, board).chars().take(1).collect();
                buf.set_string(x + 1, y, &first, CellStyle::new().fg(COPPER));
                continue;
            }
            // Pin names stand inside the board, beside their pads.
            let rows = board.right.len() + board.left.len();
            let (x, y) = if t < rows {
                let side = if t < board.right.len() { 1 } else { -1 };
                cell(tx + inward.0 * side, ty + inward.1 * side)
            } else {
                // The double row at the end of a Mega: names stand on its two outer sides.
                let side = if (t - rows).is_multiple_of(2) { -1 } else { 1 };
                match (inward.1 * side, inward.0 * side) {
                    (-1, _) => (x - 2, y),
                    (1, _) => (x + 1, y),
                    (_, down) => (x, y - down),
                }
            };
            let label = match board_pad(board, t) {
                Some(Pad::Gnd) => "G ".into(),
                // Room for two letters: 5, A3, 12 for A12.
                Some(pad) => {
                    let mark = board.pad_mark(pad);
                    let mark = mark.strip_prefix('A').filter(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit())).unwrap_or(&mark);
                    format!("{:<2}", mark.chars().take(2).collect::<String>())
                }
                None => String::new(),
            };
            let ink = CellStyle::new().fg(if t % 2 == 0 { SILK } else { COPPER });
            // High pins stand out as a block. The line below the drawing says it in words.
            let now = if let Some(Pad::Io(n)) = board_pad(board, t) { self.pins.get(&n) } else { None };
            let ink = match now.map(crate::live::level) {
                Some("high") => CellStyle::new().bg(GREEN).fg(CLOTH),
                Some("between") => CellStyle::new().bg(YELLOW).fg(CLOTH),
                Some(_) if now.is_some_and(|p| p.pwm.is_some()) => CellStyle::new().bg(YELLOW).fg(CLOTH),
                _ => ink,
            };
            buf.set_string(x, y, &label, ink);
        }
    }
}

fn clip(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w.max(0) as u16, h.max(0) as u16)
}

fn heavy(c: char) -> char {
    match c {
        '─' => '━',
        '│' => '┃',
        '┌' => '┏',
        '┐' => '┓',
        '└' => '┗',
        _ => '┛',
    }
}

impl CustomWidget for Canvas {
    fn type_name(&self) -> &str {
        "circuit"
    }

    fn render(&self, area: Rect, buf: &mut Buffer, context: &RenderContext<'_>) {
        let (width, height) = (area.width as i32, area.height as i32);
        self.size.set((width, height));
        let plain = |c| CellStyle::new().fg(c);
        if self.circuit.is_none() {
            for (i, (text, ink)) in self.info.iter().enumerate() {
                buf.set_stringn(area.x + 1, area.y + i as i32, text, width.max(1) as usize - 1, plain(*ink));
            }
            return;
        }
        let (drawing, side) = self.split(width);
        let body = clip(0, 0, 0, height - notes(height)).height;
        if drawing > 0 && body > 0 {
            // Its own buffer, so nothing spills over the list.
            let part = Rect::new(area.x, area.y, drawing as u16, body);
            let mut grid = Buffer::empty(part);
            self.draw_grid(part, &mut grid, context.focused());
            buf.merge(&grid);
        }
        if side > 0 && body > 0 {
            self.draw_side(Rect::new(area.x + drawing, area.y, side as u16, body), buf);
        }
        for (i, (text, ink)) in self.info.iter().enumerate().take(notes(height) as usize) {
            buf.set_stringn(area.x, area.y + body as i32 + i as i32, text, width as usize, plain(*ink));
        }
    }

    fn measure(&self, _: Size) -> Measure {
        Measure::new(Size::new(20, 5), Size::new(80, 20))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn handle_event(&mut self, event: &WidgetInput, context: &mut EventContext) -> EventResult {
        queue(&mut self.inputs, event, true, context)
    }

    fn accessibility(&self) -> Accessibility {
        let value = self.info.iter().map(|i| i.0.as_str()).collect::<Vec<_>>().join(". ");
        Accessibility::default().label("Circuit").value(value)
    }
}
