//! The SPICE text beside the drawing. It follows each change there, and changes in it go back
//! into the drawing as soon as the user pauses.

use super::Schem;
use gpui::{AppContext as _, Context, Entity, Hsla, MouseMoveEvent, Subscription, Task, Window};
use gpui_component::highlighter::{Diagnostic, DiagnosticSeverity};
use gpui_component::input::{EditorState, InputEvent, InputHitArea, Position, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, TabSize};
use gpui_component::ActiveTheme as _;
use solder_core::pins::Severity;
use solder_core::schematic::edit::Hit;
use solder_core::schematic::netlist::{Netlist, Span, Target};
use solder_core::syntax::Language;
use std::ops::Range;
use std::time::Duration;

/// How long the user pauses before typed text counts.
const PAUSE: Duration = Duration::from_millis(500);

pub struct Code {
    pub editor: Entity<EditorState>,
    /// What is selected in the drawing, and what the pointer is on there.
    chosen: RangeDecorationCollection,
    hovered: RangeDecorationCollection,
    /// The user typed something that the drawing does not have yet.
    pub typed: bool,
    /// Why the drawing cannot take it.
    pub refused: Vec<(usize, String)>,
    /// The revision of the drawing that the text shows.
    shown: Option<u64>,
    /// Where the cursor was when the selection last followed it.
    cursor: usize,
    marked: Option<Target>,
    waiting: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl Code {
    pub fn new(window: &mut Window, cx: &mut Context<Schem>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx).language(Language::Spice.name()).line_number(true).tab_size(TabSize { tab_size: 2, hard_tabs: false }).soft_wrap(false));
        let (chosen, hovered) = editor.update(cx, |e, cx| {
            e.set_highlighter_factory(crate::colours::factory(), cx);
            (e.create_range_decorations_collection(Vec::new(), cx), e.create_range_decorations_collection(Vec::new(), cx))
        });
        let typed = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            if let InputEvent::Change = event {
                this.code_typed(window, cx);
            }
        });
        let moved = cx.observe_in(&editor, window, |this, _, window, cx| this.follow_cursor(window, cx));
        Self { editor, chosen, hovered, typed: false, refused: Vec::new(), shown: None, cursor: 0, marked: None, waiting: Task::ready(()), _subscriptions: [typed, moved] }
    }
}

/// Where a part of a line is in the whole text.
fn bytes(text: &str, line: usize, span: Span) -> Range<usize> {
    let start = line_start(text, line);
    start + span.start..start + span.end
}
fn line_start(text: &str, line: usize) -> usize {
    text.split_inclusive('\n').take(line).map(str::len).sum()
}
/// The line and the byte in it.
fn place(text: &str, at: usize) -> (usize, usize) {
    let before = &text.as_bytes()[..at.min(text.len())];
    let start = before.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
    (before.iter().filter(|b| **b == b'\n').count(), before.len() - start)
}

/// What a place in the text is about, for the drawing. Between two words it is the whole line.
fn about(n: &Netlist, text: &str, at: usize) -> Option<Target> {
    let (line, column) = place(text, at);
    n.at(line, column).or_else(|| n.at_line(line)).filter(|t| !matches!(t, Target::Title))
}

impl Schem {
    /// Brings the text up to date after a change in the drawing.
    pub fn refresh_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.stage.ed.netlist();
        let revision = self.stage.ed.revision();
        if self.code.shown != Some(revision) {
            self.code.shown = Some(revision);
            // What was typed and refused is older than this change.
            self.code.typed = false;
            self.code.refused.clear();
            let (editor, text) = (self.code.editor.clone(), n.text.clone());
            if editor.read(cx).value().as_ref() != text {
                crate::workspace::put_text(&editor, &text, window, cx);
            }
            // The cursor moves with the text, which is no wish of the user.
            self.code.cursor = editor.read(cx).cursor();
            self.show_refusals(cx);
        }
        self.mark_code(cx);
    }

    /// Lights the text of what is selected in the drawing or under the pointer there.
    pub fn mark_code(&mut self, cx: &mut Context<Self>) {
        if self.code.typed {
            return;
        }
        let n = self.stage.ed.netlist();
        let fill = |spans: Vec<(usize, Span)>, c: Hsla| spans.into_iter().map(|(line, s)| RangeDecoration::new(bytes(&n.text, line, s)).with_style(RangeDecorationStyle::Fill).with_color(c)).collect::<Vec<_>>();
        let accent = cx.theme().primary;
        let chosen = fill(self.stage.ed.selected_text(), accent.opacity(0.2));
        self.code.chosen.set(chosen, cx);
        self.code.marked = None;
        self.mark_hover(cx);
    }

    /// The same for the pointer alone, which moves often.
    pub fn mark_hover(&mut self, cx: &mut Context<Self>) {
        let on = match self.stage.hover {
            _ if self.stage.moving() || self.code.typed => None,
            Some(Hit::Part(id)) => Some(Target::Part(id)),
            Some(Hit::Directive(id)) => Some(Target::Directive(id)),
            Some(hit) => self.stage.net_of(hit).map(|net| Target::Net { sheet: self.stage.ed.sheet_index(), net }),
            None => None,
        };
        if self.code.marked == on {
            return;
        }
        self.code.marked = on;
        let n = self.stage.ed.netlist();
        let c = cx.theme().chart_2.opacity(0.2);
        let spans = on.map(|t| n.find(t)).unwrap_or_default();
        let marks = spans.into_iter().map(|(line, s)| RangeDecoration::new(bytes(&n.text, line, s)).with_style(RangeDecorationStyle::Fill).with_color(c)).collect();
        self.code.hovered.set(marks, cx);
    }

    /// Has the text of the selection in sight, after it was chosen in the drawing.
    pub fn scroll_code(&mut self, cx: &mut Context<Self>) {
        let lines: Vec<usize> = self.stage.ed.selected_text().into_iter().map(|s| s.0).collect();
        let Some(first) = lines.iter().min() else { return };
        self.code.editor.update(cx, |e, cx| {
            let high = e.line_height().map_or(20., f32::from);
            let (top, seen) = (-f32::from(e.scroll_offset().y), f32::from(e.input_bounds().size.height));
            let y = *first as f32 * high;
            if y < top || y > top + seen - 2. * high {
                e.set_scroll_offset(gpui::point(e.scroll_offset().x, gpui::px(-(y - seen / 3.).max(0.))), cx);
            }
        });
    }

    fn code_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.code.editor.read(cx).value().as_ref() == self.stage.ed.netlist().text;
        if same {
            self.code.waiting = Task::ready(());
            if std::mem::take(&mut self.code.typed) {
                self.code.refused.clear();
                self.show_refusals(cx);
                self.mark_code(cx);
            }
            return cx.notify();
        }
        self.code.typed = true;
        self.code.chosen.set(Vec::new(), cx);
        self.code.hovered.set(Vec::new(), cx);
        self.code.waiting = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update_in(cx, |this, window, cx| this.apply_code(window, cx));
        });
        cx.notify();
    }

    /// Takes the typed text over into the drawing.
    pub fn apply_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.code.editor.read(cx).value();
        self.stage.idle();
        match self.stage.ed.apply_text(&text) {
            Ok(done) => {
                self.code.typed = false;
                self.code.shown = None;
                self.refresh(window, cx);
                self.said = (!done.is_empty()).then(|| done.join(". ").into());
            }
            Err(why) => {
                self.code.refused = why.into_iter().map(|r| (r.line, r.message)).collect();
                self.show_refusals(cx);
            }
        }
        cx.notify();
    }
    /// Gives up what was typed.
    pub fn restore_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.code.waiting = Task::ready(());
        self.code.shown = None;
        self.refresh_code(window, cx);
        cx.notify();
    }

    /// Underlines what the drawing refused, or else what the check and the simulator found.
    pub fn show_refusals(&mut self, cx: &mut Context<Self>) {
        let mut found: Vec<(usize, String, DiagnosticSeverity)> = self.code.refused.iter().map(|(l, m)| (*l, m.clone(), DiagnosticSeverity::Error)).collect();
        if !self.code.typed {
            let n = self.stage.ed.netlist();
            for f in self.stage.ed.findings().iter() {
                let severity = if f.severity == Severity::Error { DiagnosticSeverity::Error } else { DiagnosticSeverity::Warning };
                let line = f.ids.iter().find_map(|id| n.find(Target::Part(*id)).first().map(|s| s.0));
                found.extend(line.map(|l| (l, f.message.clone(), severity)));
            }
        }
        self.code.editor.update(cx, |e, cx| {
            let text = e.text().clone();
            let source = text.to_string();
            let found = found.into_iter().map(|(line, message, severity)| {
                let body = source.lines().nth(line).unwrap_or("");
                let long = body.chars().count().max(1) as u32;
                Diagnostic::new(Position::new(line as u32, 0)..Position::new(line as u32, long), message).with_severity(severity)
            });
            let found: Vec<_> = found.collect();
            if let Some(set) = e.diagnostics_mut() {
                set.reset(&text);
                set.extend(found);
            }
            cx.notify();
        });
    }

    /// The cursor in the text selects in the drawing.
    fn follow_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable as _;
        let e = self.code.editor.read(cx);
        let at = e.cursor();
        if at == self.code.cursor || self.code.typed || !self.code.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        self.code.cursor = at;
        let n = self.stage.ed.netlist();
        // The text is ahead of the drawing while a change is on its way.
        if self.code.editor.read(cx).value().as_ref() != n.text {
            return;
        }
        if let Some(target) = about(&n, &n.text, at) {
            self.act(window, cx, |s| {
                s.idle();
                let before = s.ed.sheet_index();
                s.ed.reveal(target);
                if s.ed.sheet_index() != before {
                    s.path.clear();
                    s.fit();
                }
                s.reveal();
            });
        }
    }

    /// The pointer on the text lights the part or net in the drawing.
    pub fn hover_code(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let hit = self.code.editor.read(cx).hit_test(e.position);
        let on = match hit.map(|h| h.area) {
            Some(InputHitArea::Text { offset, .. }) if !self.code.typed => {
                let n = self.stage.ed.netlist();
                about(&n, &n.text, offset)
            }
            _ => None,
        };
        if self.lit != on {
            self.lit = on;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::schematic::{examples, netlist};

    #[test]
    fn places_in_the_text_and_lines_agree() {
        let text = "ab\ncé d\n\nx";
        assert_eq!([0, 2, 3, 6, 9, 10].map(|at| place(text, at)), [(0, 0), (0, 2), (1, 0), (1, 3), (2, 0), (3, 0)]);
        assert_eq!(place(text, 999), (3, 1));
        assert_eq!((line_start(text, 1), line_start(text, 3)), (3, 10));
    }

    #[test]
    fn a_place_in_the_text_is_a_part_or_a_net() {
        let n = netlist(&(examples::by_slug("rc-low-pass").unwrap().build)());
        let r1 = n.part_named("R1").unwrap();
        let line = n.text.find("\nR1").unwrap() + 1;
        assert_eq!(about(&n, &n.text, line), Some(Target::Part(r1)));
        assert!(matches!(about(&n, &n.text, line + 3), Some(Target::Net { sheet: 0, .. })));
        let value = line + n.text[line..].find("1k").unwrap();
        assert!(matches!(about(&n, &n.text, value), Some(Target::Field { part, .. }) if part == r1));
        assert_eq!(about(&n, &n.text, 1), None);
        for (l, s) in n.find(Target::Part(r1)) {
            assert!(n.text[bytes(&n.text, l, s)].starts_with("R1"));
        }
    }
}
