//! The screen: a file tree, the editor, a panel below and a line of key hints.

use crate::actions::{self, LOWER, NEXT_VALUE, QUIT, RAISE, SHOW_CIRCUIT};
use crate::app::{App, Connection, Log, Panel, Prompt, Tone, View};
use crate::circuit;
use crate::colours;
use solder_core::circuit::{Circuit, Kind, Part};
use solder_core::diagnostics::Severity;
use solder_core::project::Node as FileNode;
use solder_core::serial::{SIMULATED_BOARD, SIMULATOR};
use solder_core::syntax::Language;
use std::path::Path;
use termite::{
    BindingScope, ChartAxis, ChartDataset, ChartDatasetKind, ChartLegend, ChartLegendLimit, ChartLegendPosition, ChartNumberFormat,
    ChartPresentation, ChartTickFormat, ChartTicks, Choice, ChoiceItem, ChoiceKind, Color, EditMode, Editor, EditorWidget, Error,
    KeyBinding, KeySymbol, LogView, Modifiers, Node, Rect, RichText, Session, Shortcut, SyntaxProfile, SyntaxTheme,
    SystemCommands, TextSpan, TextStyle, Tree, TreeChildren, TreeEntry, Widget,
};

/// Node keys. Rows of trees and lists live in their own ranges.
pub const TABS: u64 = 100;
pub const FILES: u64 = 200;
pub const PROBLEMS: u64 = 201;
pub const BENCH: u64 = 202;
pub const PROMPT: u64 = 203;
const OUTPUT: u64 = 204;
const MONITOR: u64 = 205;
pub const CIRCUIT: u64 = 206;
pub const SLIDERS: u64 = 207;
pub const SCOPE: u64 = 208;
pub const PICKER: u64 = 209;
pub const DEBUGGER: u64 = 210;
/// The assistant asks before it does something.
pub const QUESTION: u64 = 211;
const TALK: u64 = 212;
pub const SCREENS: u64 = 213;
pub const WORLD: u64 = 250;
pub const SCHEMATIC: u64 = 214;
pub const SPICE: u64 = 215;
pub const GRAPH: u64 = 216;
pub const STACK: u64 = 217;
/// The time bar of a simulation, and the variables of an earlier moment.
pub const TIME: u64 = 218;
const VALUES: u64 = 219;
pub const OFFERS: u64 = 240;
pub const SYMBOLS: u64 = 241;
pub const ITEMS: u64 = 1_000;
pub const PATHS: u64 = 100_000;
pub const INPUTS: u64 = 1_000_000;
/// Fields to ask the assistant in.
pub const QUESTIONS: u64 = 1_500_000;
pub const EDITORS: u64 = 2_000_000;

pub const COPPER: Color = Color::Rgb(0xe3, 0xb0, 0x62);
pub const SILK: Color = Color::Rgb(0xe8, 0xef, 0xe6);
pub const DIM: Color = Color::Rgb(0x8a, 0xa3, 0x96);
pub const RED: Color = Color::Rgb(0xf0, 0x7a, 0x6a);
pub const YELLOW: Color = Color::Rgb(0xe8, 0xc5, 0x4a);
pub const GREEN: Color = Color::Rgb(0x6f, 0xcf, 0x97);
pub const BLUE: Color = Color::Rgb(0x7f, 0xb8, 0xe8);
pub const CURVES: [Color; 6] = [COPPER, BLUE, GREEN, RED, Color::Rgb(0xc3, 0x9b, 0xf0), SILK];

const CSS: &str = "
    #app { background: #0b110e; color: #e8efe6; }
    #title { height: 1; background: #14402f; }
    #work { height: 1fr; }
    #files { width: 24; height: 1fr; border: round #2a6a50; border-title-color: #8aa396; }
    #code { width: 1fr; height: 1fr; border: round #2a6a50; border-title-color: #e8efe6; }
    #spice { width: 42; height: 1fr; border: round #2a6a50; border-title-color: #e8efe6; }
    #spice-wide { width: 66; height: 1fr; border: round #2a6a50; border-title-color: #e8efe6; }
    #spice-alone { width: 1fr; height: 1fr; border: round #2a6a50; border-title-color: #e8efe6; }
    #stack { width: 1fr; height: 1fr; }
    #curves { width: 1fr; height: 16; border: round #2a6a50; border-title-color: #e8efe6; }
    #curves-tall { width: 1fr; height: 22; border: round #2a6a50; border-title-color: #e8efe6; }
    #curves-alone { width: 1fr; height: 1fr; border: round #2a6a50; border-title-color: #e8efe6; }
    #curves:focus, #curves-tall:focus, #curves-alone:focus, #files:focus, #code:focus, #spice:focus, #spice-wide:focus, #spice-alone:focus { border: round #e3b062; }
    .m4 { padding: 0 0 0 4; }
    .m5 { padding: 0 0 0 5; }
    .m6 { padding: 0 0 0 6; }
    .m7 { padding: 0 0 0 7; }
    .m8 { padding: 0 0 0 8; }
    .m9 { padding: 0 0 0 9; }
    .m10 { padding: 0 0 0 10; }
    #tabs { height: 1; background: #10201a; }
    .tab { width: auto; height: 1; padding: 0 1; background: #10201a; color: #8aa396; }
    .tab:focus { color: #e8efe6; }
    .open { background: #2a6a50; color: #e8efe6; bold: true; }
    #panel { height: 35%; }
    #low { height: 20%; }
    .tool { width: auto; height: 1; padding: 0 1; background: #10201a; color: #e3b062; }
    .fill { width: 1fr; height: 1fr; }
    .field { width: 1fr; height: 1; background: #10201a; color: #e8efe6; placeholder-color: #8aa396; }
    .ask { width: auto; height: 1; color: #e3b062; }
    #time { height: 1; background: #10201a; }
    #status { height: 1; }
    #keys { height: 1; background: #10201a; }
";

/// As the stylesheet has it.
const FILES_WIDTH: u16 = 24;

fn ink(color: Color) -> TextStyle {
    TextStyle::new().with_foreground(color)
}

fn span(text: impl Into<String>, color: Color) -> TextSpan {
    TextSpan::plain(text).styled(ink(color))
}

fn tone_color(tone: Tone) -> Color {
    match tone {
        Tone::Plain => SILK,
        Tone::Command => BLUE,
        Tone::Error => RED,
        Tone::Warning => YELLOW,
        Tone::Success => GREEN,
        Tone::Hint => DIM,
    }
}

pub fn severity_color(s: Severity) -> Color {
    match s {
        Severity::Error => RED,
        Severity::Warning => YELLOW,

    }
}

pub fn port_name(port: &str) -> String {
    match port {
        SIMULATOR => "simulated motor".into(),
        SIMULATED_BOARD => "simulated board".into(),
        _ => port.trim_start_matches("/dev/").into(),
    }
}

/// Stylesheet, keys and languages.
pub fn prepare(session: &mut Session) -> Result<(), Error> {
    session.set_stylesheet(CSS)?;
    session.set_title("Solder")?;
    session.set_system_commands(SystemCommands { quit_action: Some(QUIT), ..SystemCommands::new() })?;
    actions::bind(session)?;
    session.define_syntax_theme("solder", syntax_theme())?;
    session.register_syntax_grammar("cpp", tree_sitter_cpp::LANGUAGE)?;
    // The C++ query only adds to the one for C.
    let query = format!("{}\n{}", tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY);
    session.define_syntax_profile("cpp", SyntaxProfile::new("cpp", "solder").query(query))?;
    colours::prepare(session)?;
    for name in ["rust", "toml", "json", "yaml", "markdown", "python"] {
        session.define_syntax_profile(name, SyntaxProfile::new(name, "solder"))?;
    }
    Ok(())
}

const SYNTAX: [(&[&str], Color); 6] = [
    (&["comment"], DIM),
    (&["string", "string.special"], GREEN),
    (&["number", "constant", "constant.builtin", "boolean"], Color::Rgb(0xf0, 0xa0, 0x75)),
    (&["keyword"], COPPER),
    (&["function", "function.special", "function.macro", "function.method"], BLUE),
    (&["type", "type.builtin", "property"], Color::Rgb(0x8f, 0xd6, 0xc8)),
];

/// The colour of a kind of word, outside the editor.
pub fn syntax_color(name: &str) -> Option<Color> {
    SYNTAX.iter().find(|(names, _)| names.contains(&name)).map(|s| s.1)
}

fn syntax_theme() -> SyntaxTheme {
    let style = |c: Color| termite::SyntaxStyle::new().foreground(c);
    let mut theme = SyntaxTheme::termite();
    for (captures, color) in SYNTAX {
        for c in captures {
            theme = theme.style(*c, style(color));
        }
    }
    theme
}

/// Editor options for a file.
pub fn dress(editor: &mut Editor, path: &Path) {
    // The numbers are drawn with the marks. The editor's own cost seconds per key in
    // long files, because it counts all lines again for each number.
    editor.line_numbers = false;
    editor.word_movement = true;
    let language = Language::of(path, editor.value());
    editor.indent = " ".repeat(language.indent());
    editor.syntax_profile = colours::profile(language).map(Into::into);
    // Only fails for templates and masked fields.
    let _ = editor.set_cursor_decorations(
        Some(TextStyle::new().with_background(Color::Rgb(0x16, 0x26, 0x1f))),
        Some(ink(COPPER).with_bold(true)),
    );
}

/// What F6 focuses when it reaches a panel.
pub fn panel_focus(app: &App) -> Option<u64> {
    match app.panel {
        Panel::Problems if !app.problems.is_empty() => Some(PROBLEMS),
        Panel::Bench if app.circuit.as_ref().is_some_and(|c| bench_parts(c).next().is_some()) => Some(BENCH),
        Panel::Monitor => Some(app.input),
        Panel::Scope => Some(SCOPE),
        Panel::Tune if app.rewind.back.is_some() => (!app.rewind.values().is_empty()).then_some(VALUES),
        Panel::Tune if !app.knobs.is_empty() => Some(SLIDERS),
        Panel::Debug => Some(DEBUGGER),
        Panel::Ask => Some(app.assistant.field),
        _ => None,
    }
}

pub fn selected_part(session: &Session) -> Option<u32> {
    match session.widget(BENCH)? {
        Widget::Choice(c) => c.cursor().map(|k| (k - ITEMS) as u32),
        _ => None,
    }
}

pub fn submit(app: &mut App, session: &mut Session) -> Result<(), Error> {
    let caret = app.buffers.get(app.active).map(|b| {
        let e = session.widget_value(b.key).unwrap_or(&b.editor);
        let before = &e.value()[..e.cursor()];
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        (before.matches('\n').count() as u32, before[start..].chars().count() as u32)
    });
    let views = match app.view {
        View::Code => vec![files(app), code(app)],
        View::Circuit => vec![drawing(app)],
        View::Schematic => app.schematic_panes(),
        View::World => {
            app.show_world();
            let name = format!(" World{} ", if app.world_dirty() { " *" } else { "" });
            vec![app.arena.view.node(WORLD).with_id("code").with_border_title(RichText::plain(name))]
        }
        View::Screens => {
            app.show_screens();
            vec![app.screens.view.node(SCREENS).with_id("code").with_border_title(RichText::plain(" Displays and pins "))]
        }
    };
    let work = Node::row(2, views).with_id("work");
    let mut parts = vec![title(app), work];
    // A schematic has the whole height, because its panes stand beside it.
    if app.view != View::Schematic {
        parts.extend(time_bar(app));
        parts.extend([tabs(app), panel(app)]);
    }
    parts.extend([status(app, caret), keys(app, session.focused_key())]);
    let screen = Node::column(1, parts).with_id("app");
    // Always in layers, so that opening the list does not mount the editor anew.
    let root = Node::layers(14, screen, app.layer().into_iter().collect());
    let had_bench = session.widget(BENCH).is_some();
    let editor = app.buffers.get(app.active).map(|b| b.key).filter(|k| app.view == View::Code && session.widget(*k).is_none());
    session.submit(root)?;
    if app.view == View::Schematic {
        crate::schematic::bind(session, app)?;
    }
    if let Some(key) = editor {
        actions::bind_editor(session, key)?;
    }
    // These keys last as long as the list they belong to.
    if !had_bench && session.widget(BENCH).is_some() {
        for (c, action, label) in [('+', RAISE, "Turn up"), ('=', RAISE, "Turn up"), ('-', LOWER, "Turn down"), ('v', NEXT_VALUE, "Next value")] {
            let shortcut = Shortcut { key: KeySymbol::Character(c), modifiers: Modifiers::NONE };
            session.bind_key(BindingScope::Component(BENCH), KeyBinding::new(shortcut, action, label).with_repeat(true))?;
        }
    }
    follow(app, session)
}

/// Brings the mounted log up to date with new lines only.
fn follow(app: &mut App, session: &mut Session) -> Result<(), Error> {
    let (key, log): (u64, &Log) = match app.panel {
        _ if app.view == View::Schematic => {
            app.shown = None;
            return Ok(());
        }
        Panel::Output => (OUTPUT, &app.output),
        Panel::Monitor => (MONITOR, &app.monitor),
        Panel::Ask => (TALK, &app.talked),
        _ => {
            app.shown = None;
            return Ok(());
        }
    };
    let new = match app.shown {
        Some((panel, cleared, total)) if panel == app.panel && cleared == log.cleared => log.total - total,
        Some((panel, ..)) if panel == app.panel => {
            session.clear_log(key)?;
            log.lines.len()
        }
        _ => log.lines.len(),
    };
    let from = log.lines.len().saturating_sub(new);
    if new > 0 {
        let lines = log.lines.range(from..).map(|(text, tone)| vec![span(text.as_str(), tone_color(*tone))]);
        session.append_log_entries(key, lines, None)?;
    }
    app.shown = Some((app.panel, log.cleared, log.total));
    Ok(())
}

fn title(app: &App) -> Node {
    let state = match (&app.job, &app.link) {
        _ if app.desk.run.is_some() => span(app.simulation_progress().unwrap_or_default(), YELLOW),
        _ if app.trials.is_some() => span(app.trials.as_ref().map(|t| t.label.clone()).unwrap_or_default(), YELLOW),
        (Some(j), _) => span(
            format!("{}{}...", j.label, j.progress.map(|p| format!(" {p}%")).unwrap_or_default()),
            YELLOW,
        ),
        (_, Some(Connection::Simulation(_))) => span("Simulated board running", GREEN),
        (_, Some(Connection::Serial(_))) => {
            span(format!("Connected to {}", app.port.as_deref().map(port_name).unwrap_or_default()), GREEN)
        }
        _ => span(app.port.as_deref().map_or("No port chosen".into(), port_name), DIM),
    };
    let text = RichText::new(vec![
        TextSpan::plain(" Solder  ").styled(ink(COPPER).with_bold(true)),
        span(format!("{}  ", app.project.name()), SILK),
        span(format!("{}, {}   ", app.project.board.name, app.project.kind.label()), DIM),
        state,
    ]);
    Node::rich_text(3, text).with_id("title")
}

fn files(app: &App) -> Node {
    fn entries(app: &App, nodes: &[FileNode], folders: &mut Vec<u64>) -> Vec<TreeEntry> {
        nodes
            .iter()
            .filter_map(|n| {
                let key = PATHS + app.paths.iter().position(|p| *p == n.path)? as u64;
                let children = if n.is_dir {
                    folders.push(key);
                    TreeChildren::Branch(entries(app, &n.children, folders))
                } else {
                    TreeChildren::Leaf
                };
                let dirty = app.buffers.iter().any(|b| b.dirty && b.path == n.path);
                Some(TreeEntry { key, label: format!("{}{}", n.name, if dirty { " *" } else { "" }), children })
            })
            .collect()
    }
    let mut folders = Vec::new();
    let tree = Tree::new(entries(app, &app.files, &mut folders), work_rows(app)).with_expanded(folders);
    Node::widget(FILES, Widget::tree(tree)).with_id("files").with_border_title(RichText::plain(" Files "))
}

/// Lines up to which a file is shown with colours.
const COLOURED: usize = 2500;

fn code(app: &App) -> Node {
    let Some(b) = app.buffers.get(app.active) else {
        return Node::label(4, "Choose a file on the left and press Enter.").with_id("code");
    };
    let name = format!(" {}{} ", app.relative(&b.path), if b.dirty { " *" } else { "" });
    let mut editor = EditorWidget::new(b.editor.clone(), work_rows(app));
    // Used when the file is first shown: the caret starts mid-screen.
    let line = b.editor.value()[..b.editor.cursor()].matches('\n').count();
    editor.scroll_y = b.scroll.unwrap_or((line as u16).saturating_sub(editor.rows / 2));
    // The time for colours grows with the square of the text and is spent on every key.
    let lines = editor.editor.value().bytes().filter(|b| *b == b'\n').count();
    if lines > COLOURED {
        editor.editor.syntax_profile = None;
    }
    // Room for the numbers and marks, see `marks.rs`.
    let margin = format!("m{}", crate::marks::margin(editor.editor.value()));
    Node::widget(b.key, Widget::Editor(Box::new(editor))).with_id("code").with_class(margin).with_border_title(RichText::plain(name))
}

fn drawing(app: &App) -> Node {
    app.show_circuit();
    let name = format!(" Circuit{} ", if app.circuit_dirty() { " *" } else { "" });
    app.sheet.canvas.node(CIRCUIT).with_id("code").with_border_title(RichText::plain(name))
}

fn time_bar(app: &App) -> Option<Node> {
    let span = app.rewind.span().filter(|_| app.has_time_bar())?;
    app.rewind.bar.update(|b| (b.span, b.back) = (span, app.rewind.back));
    Some(app.rewind.bar.node(TIME).with_id("time"))
}

fn tabs(app: &App) -> Node {
    let row = Panel::ALL.iter().enumerate().map(|(i, p)| {
        let label = match p {
            Panel::Problems if app.problems.is_empty() => "Problems".into(),
            Panel::Problems => format!("Problems {}", app.problems.len()),
            Panel::Tune if app.rewind.back.is_some() => "Values".into(),
            Panel::Ask if app.assistant.waits() => "Ask !".into(),
            p => format!("{p:?}"),
        };
        let key = TABS + i as u64;
        let tab = Node::button(key, label, key).with_class("tab");
        if *p == app.panel { tab.with_class("open") } else { tab }
    });
    let other = match (app.view, app.width < 100) {
        (View::Code, false) => "Show circuit",
        (View::Code, true) => "Circuit",
        (_, false) => "Show code",
        (_, true) => "Code",
    };
    let switch = Node::button(SHOW_CIRCUIT, other, SHOW_CIRCUIT).with_class("tool");
    Node::row(5, row.chain([switch]).collect()).with_id("tabs")
}

/// Rows of the panel, as the stylesheet sizes it.
fn rows(app: &App) -> u16 {
    (app.height as u32 * if low(app) { 20 } else { 35 } / 100).max(2) as u16
}

/// In a small terminal the drawing takes most of the height.
fn low(app: &App) -> bool {
    app.view != View::Code && app.height < 36
}

/// Rows inside the frames above it. Title, tabs, status, keys and the frame take six, and the time bar one.
fn work_rows(app: &App) -> u16 {
    app.height.saturating_sub(rows(app) + 6 + u16::from(app.has_time_bar())).max(1)
}

/// The cells of the text editor and its margin: right of the file tree, inside its frame.
pub fn text_area(app: &App) -> Rect {
    Rect::new(FILES_WIDTH as i32 + 1, 2, app.width.saturating_sub(FILES_WIDTH + 2), work_rows(app))
}

fn list(rows: u16, key: u64, items: Vec<(u64, RichText)>) -> Node {
    let choices = items.iter().map(|(k, _)| ChoiceItem::new(*k, "")).collect();
    let choice = items
        .into_iter()
        .fold(Choice::new(ChoiceKind::List, choices, rows), |c, (k, text)| c.with_styled_label(k, text.into()));
    Node::widget(key, Widget::Choice(choice)).with_class("fill")
}

fn note(text: &str) -> Node {
    Node::rich_text(6, RichText::new(vec![span(text, DIM)])).with_class("fill")
}

fn panel(app: &App) -> Node {
    let log = |key| Node::widget(key, Widget::log(LogView::new(5000, true), rows(app))).with_class("fill");
    let offers = app.language.offers.iter().enumerate().map(|(i, c)| {
        let kind = if c.detail.is_empty() { String::new() } else { format!("  {}", c.detail) };
        (ITEMS + i as u64, RichText::new(vec![span(c.label.as_str(), SILK), span(kind, DIM)]))
    });
    let symbols = app.language.symbols.iter().enumerate().map(|(i, (depth, s))| {
        // An unnamed block has its code for a name.
        let kind = if s.detail == s.name { String::new() } else { format!("  {}", s.what.label()) };
        (ITEMS + i as u64, RichText::new(vec![span(format!("{}{}", "  ".repeat(*depth), s.name), SILK), span(kind, DIM)]))
    });
    let content = match app.panel {
        _ if !app.language.symbols.is_empty() => list(rows(app), SYMBOLS, symbols.collect()),
        _ if !app.language.offers.is_empty() => list(rows(app), OFFERS, offers.collect()),
        Panel::Problems if app.problems.is_empty() => note("No problems found in the code or the circuit."),
        Panel::Problems => {
            let items = app.problems.iter().enumerate().map(|(i, p)| {
                let text = p.text(&app.project.root);
                (ITEMS + i as u64, RichText::new(vec![span("● ", severity_color(p.severity)), span(text, SILK)]))
            });
            list(rows(app), PROBLEMS, items.collect())
        }
        Panel::Output => log(OUTPUT),
        Panel::Monitor => {
            let mut field = Editor::new(EditMode::Field, "");
            field.placeholder = "Type a line to send, such as kp=1.5".into();
            let input = Node::widget(app.input, Widget::editor(field, 1)).with_class("field");
            Node::column(7, vec![log(MONITOR), input]).with_class("fill")
        }
        Panel::Ask => {
            let mut field = Editor::new(EditMode::Field, app.assistant.draft.as_str());
            field.placeholder = app.assistant.placeholder();
            let input = Node::widget(app.assistant.field, Widget::editor(field, 1)).with_class("field");
            Node::column(7, vec![log(TALK), input]).with_class("fill")
        }
        Panel::Plot => plot(app),
        Panel::Scope => {
            app.show_scope();
            app.scope.traces.node(SCOPE).with_class("fill")
        }
        Panel::Bench => bench(app),
        Panel::Debug => {
            app.show_debugger();
            app.debug.panel.0.node(DEBUGGER).with_class("fill")
        }
        Panel::Tune if app.rewind.back.is_some() => values(app),
        Panel::Tune if app.knobs.is_empty() => {
            note("Values marked in the code get a slider here, for example: float kp = 1.2; // @tune 0..10")
        }
        Panel::Tune => {
            app.sliders.update(|s| (s.knobs, s.at) = (app.knobs.clone(), app.knob));
            app.sliders.node(SLIDERS).with_class("fill")
        }
    };
    Node::column(8, vec![content]).with_id(if low(app) { "low" } else { "panel" })
}

/// The sketch's variables at an earlier moment, as many beside each other as there is room for.
fn values(app: &App) -> Node {
    const CELL: usize = 30;
    let values = app.rewind.values();
    if values.is_empty() && app.present().is_some_and(|f| !f.values.is_empty()) {
        return note("The program had not started yet.");
    }
    if values.is_empty() {
        return note("The variables of this program cannot be shown: it is in Rust, has no global ones, or uses a library that Solder does not know.");
    }
    let across = (app.width as usize / CELL).max(1);
    let rows_of = values.chunks(across).enumerate().map(|(i, row)| {
        let spans = row.iter().flat_map(|(name, v, new)| {
            let value = solder_core::rewind::number(*v);
            let room = CELL.saturating_sub(value.chars().count() + 3);
            let name: String = if name.chars().count() > room { name.chars().take(room.saturating_sub(1)).chain(['…']).collect() } else { name.clone() };
            let gap = " ".repeat(CELL.saturating_sub(name.chars().count() + value.chars().count() + 1));
            // What changed in this moment stands out.
            [span(format!("{name} "), DIM), span(value, if *new { COPPER } else { SILK }), span(gap, DIM)]
        });
        (ITEMS + i as u64, RichText::new(spans.collect()))
    });
    list(rows(app), VALUES, rows_of.collect())
}

fn plot(app: &App) -> Node {
    const SECONDS: f64 = 20.;
    let until = app.rewind.back.unwrap_or(f64::INFINITY);
    let end = app.telemetry.latest_time().min(until).max(1.);
    let from = (end - SECONDS).max(0.);
    let Some((lo, hi)) = app.telemetry.range(from) else {
        return note("Numbers your sketch prints appear here, for example Serial.printf(\"rpm:%d\\n\", rpm).");
    };
    let pad = ((hi - lo) * 0.05).max(1e-6 + hi.abs() * 1e-3);
    let axis = |lo, hi, suffix: &str| {
        let format = ChartTickFormat::new(ChartNumberFormat::Si).with_suffix(suffix);
        ChartAxis::new(lo, hi).with_value_ticks(ChartTicks::new(format))
    };
    let chart = ChartPresentation::new(rows(app), axis(from, end, " s"), axis(lo - pad, hi + pad, ""))
        .with_legend(
            ChartLegend::new(ChartLegendPosition::TopLeft)
                .with_width(ChartLegendLimit::Uncapped)
                .with_height(ChartLegendLimit::Uncapped),
        );
    let curves = app.telemetry.channels.iter().filter(|c| c.visible).enumerate();
    let chart = curves.fold(chart, |chart, (i, c)| {
        let points = c.points.iter().filter(|p| p.0 >= from && p.0 <= until).copied();
        let color = CURVES[i % CURVES.len()];
        chart.with_dataset(
            ChartDataset::new(ChartDatasetKind::Line, points).with_name(RichText::plain(&c.name)).with_style(ink(color)),
        )
    });
    // What the real robot did, from the moment this run began to print.
    let begun = app.telemetry.first.unwrap_or(0.);
    let real = app.measured.iter().flat_map(|r| &r.curves).filter_map(|m| {
        let i = app.telemetry.channels.iter().filter(|c| c.visible).position(|c| c.name == m.name)?;
        Some((i, m))
    });
    let chart = real.fold(chart, |chart, (i, m)| {
        let points = m.points.iter().map(|p| (p.0 + begun, p.1)).filter(|p| p.0 >= from && p.0 <= end);
        let color = crate::canvas::mix(CURVES[i % CURVES.len()], DIM, 0.55);
        chart.with_dataset(ChartDataset::new(ChartDatasetKind::Line, points).with_name(RichText::plain(format!("{} measured", m.name))).with_style(ink(color)))
    });
    Node::chart_presentation(9, chart).with_class("fill")
}

/// The parts with something to read or turn.
fn bench_parts(circuit: &Circuit) -> impl Iterator<Item = &Part> {
    circuit.parts.iter().filter(|p| p.kind != Kind::Board && p.kind.columns().is_none())
}

fn bench(app: &App) -> Node {
    let Some(circuit) = &app.circuit else { return note(&app.sheet.unreadable) };
    let items: Vec<_> = bench_parts(circuit)
        .map(|p| {
            let spec = p.kind.spec();
            let state = app.frame.as_ref().and_then(|f| f.parts.get(&p.id));
            let model = p.model().map(|m| format!(" {}", m.name)).unwrap_or_default();
            let several = circuit::settings(p).len() > 1;
            let value = app.setting(p.id).map(|(_, v, now)| {
                let name = if several { format!("{} ", v.label) } else { String::new() };
                format!("  {name}{} {}", (now * 100.).round() / 100., v.unit)
            });
            let value = value.unwrap_or_default();
            let reading = match p.kind {
                Kind::Button if app.pressed.contains(&p.id) => Some("held down".into()),
                Kind::Button => Some("Enter holds it down".into()),
                _ if several => Some("+ - turn it, v: next".into()),
                _ if spec.value.as_ref().is_some_and(|v| v.live) => Some("+ and - turn it".into()),
                _ => app.frame.as_ref().and_then(|f| f.reading(p)),
            };
            let level = state.map_or(0., |s| s.level.clamp(0., 1.));
            let bar = "█".repeat((level * 10.).round() as usize);
            let burnt = state.is_some_and(|s| s.burnt);
            let text = RichText::new(vec![
                span(format!("{:<34}", format!("{}{model}{value}", spec.name)), SILK),
                span(format!("{:<22}", reading.unwrap_or_default()), if burnt { RED } else { COPPER }),
                span(bar, YELLOW),
            ]);
            (ITEMS + p.id as u64, text)
        })
        .collect();
    if items.is_empty() {
        return note("The breadboard is empty. F2 shows the circuit, where a adds parts.");
    }
    list(rows(app), BENCH, items)
}

fn status(app: &mut App, caret: Option<(u32, u32)>) -> Node {
    if let Some(prompt) = app.prompt {
        let debugging = app.debug_question(prompt);
        let first = debugging.as_ref().map(|q| q.2.clone()).unwrap_or_default();
        let (label, hint) = match prompt {
            _ if debugging.is_some() => debugging.map(|q| (q.0, q.1)).unwrap_or_default(),
            Prompt::Find => (" Find: ".into(), "Enter finds, F3 finds the next, Esc cancels".into()),
            Prompt::NewFile => (" New file: ".into(), "such as src/motor.h".into()),
            Prompt::Probe => (" Look at: ".into(), "a pin such as 4, its voltage as 4 volts, or a leg such as LED A".into()),
            Prompt::Line => (" Go to line: ".into(), "120, or 120:8 with a column".into()),
            Prompt::Search => (" Search in all files: ".into(), "Enter lists the places".into()),
            Prompt::Replace => (" Replace in all files: ".into(), "the text to replace, exactly as it is written".into()),
            Prompt::ReplaceWith => {
                let (what, count, files) = app.replacing.clone().unwrap_or_default();
                let shown: String = what.chars().take(20).collect();
                (format!(" Replace {count} of \"{shown}\" with: "), format!("in {files} files, saved only when you save; Esc cancels"))
            }
            Prompt::Watch => (" Watch: ".into(), "a value, such as speed or buffer[0]".into()),
            Prompt::NewProject => (" Folder of the new project: ".into(), "a name such as my-robot, or a path; Esc cancels".into()),
            Prompt::Folder => (" Open folder: ".into(), "a path such as ~/robots/arm".into()),
            Prompt::Robot(key) => app.robot_question(key).unwrap_or_default(),
            Prompt::World => app.world_question().unwrap_or_default(),
            _ => circuit::question(app, prompt).or_else(|| crate::schematic::keys::question(app, prompt)).unwrap_or_default(),
        };
        let mut field = Editor::new(EditMode::Field, first);
        // The reason an answer was refused matters more than the hint.
        field.placeholder = app.status.as_ref().map_or(hint, |s| s.0.clone());
        let field = Node::widget(PROMPT, Widget::editor(field, 1)).with_class("field");
        return Node::row(10, vec![Node::label(11, label).with_class("ask"), field]).with_id("status");
    }
    let (line, column) = caret.unwrap_or_default();
    let mut spans = Vec::new();
    if caret.is_some() && app.view == View::Code {
        spans.push(span(format!(" {}:{}  ", line + 1, column + 1), DIM));
    }
    let path = app.buffers.get(app.active).map(|b| &b.path);
    let here = app.problems.iter().find(|p| p.at.as_ref().is_some_and(|(f, l, _)| Some(f) == path && *l == line));
    match (&app.status, here) {
        (Some((text, tone)), _) => spans.push(span(text.as_str(), tone_color(*tone))),
        (_, Some(p)) if app.view == View::Code => spans.push(span(p.message.as_str(), severity_color(p.severity))),
        _ if app.view == View::Schematic => {
            spans.push(span(" ", DIM));
            spans.extend(app.schematic_info().into_iter().map(|(text, color)| span(text, color)));
        }
        _ if app.view == View::Code => match app.language.parameters(line, column) {
            Some([before, at, after]) => spans.extend([span(before.as_str(), DIM), span(at.as_str(), COPPER), span(after.as_str(), DIM)]),
            None => spans.extend(app.language.hint(line, column).map(|h| span(h, DIM))),
        },
        _ => {}
    }
    Node::rich_text(12, RichText::new(spans)).with_id("status")
}

fn keys(app: &App, focus: Option<u64>) -> Node {
    let hints = match focus {
        Some(PROMPT) => vec![("Enter", "Accept"), ("Esc", "Cancel")],
        Some(OFFERS) => vec![("↑↓", "Choose"), ("Enter", "Insert"), ("Esc", "Cancel")],
        Some(PICKER) => vec![("type", "Search"), ("↑↓", "Choose"), ("Enter", "Take"), ("Esc", "Cancel")],
        Some(DEBUGGER) => app.debug_hints(),
        Some(QUESTION) => vec![("y", "Yes"), ("n", "No"), ("↑↓", "Scroll")],
        Some(k) if k == app.assistant.field => {
            let mut keys = vec![("Enter", "Ask")];
            keys.extend(app.assistant.is_working().then_some(("Alt+S", "Stop")));
            keys.extend([("^P", "Commands"), ("Esc", "Editor"), ("F6", "Panel")]);
            keys
        }
        Some(SYMBOLS) => vec![("↑↓", "Choose"), ("Enter", "Go there"), ("Esc", "Cancel")],
        Some(CIRCUIT) => app.circuit_hints(),
        Some(WORLD) => app.world_hints(),
        Some(SCREENS) => app.screens_hints(),
        Some(TIME) => app.time_hints(),
        Some(SCHEMATIC | SPICE | GRAPH) => app.schematic_hints(),
        Some(SCOPE) => app.scope_hints(),
        Some(SLIDERS) => vec![
            ("↑↓", "Choose"),
            ("←→", "Move"),
            ("Shift+←→", "Move faster"),
            ("Enter", "Write to code"),
            ("a", "Send all"),
            ("r", "Back to the code's value"),
            ("Esc", "Editor"),
            ("F6", "Panel"),
        ],
        Some(BENCH) => {
            let several = app.circuit.iter().flat_map(bench_parts).any(|p| circuit::settings(p).len() > 1);
            let mut keys = vec![("↑↓", "Choose"), ("Enter", "Hold button"), ("+ -", "Turn knob")];
            keys.extend(several.then_some(("v", "Next value")));
            keys.push(("F2", "Circuit"));
            keys.extend(simulate(app).map(|what| ("F5", what)));
            keys.extend([("Esc", "Editor"), ("F6", "Panel")]);
            keys
        }
        _ => editor_keys(app),
    };
    // Whole hints only; the first ones matter most.
    let mut room = app.width as usize;
    let fits = hints.iter().take_while(|(k, what)| {
        let used = k.chars().count() + what.chars().count() + 2;
        let fits = used <= room;
        room = room.saturating_sub(used);
        fits
    });
    let spans = fits.flat_map(|(k, what)| [span(format!(" {k} "), COPPER), span(*what, DIM)]);
    Node::rich_text(13, RichText::new(spans.collect())).with_id("keys")
}

/// What F5 does now, if it does anything.
pub fn simulate(app: &App) -> Option<&'static str> {
    if app.busy_debugging() {
        return app.stopped().then_some("Go on");
    }
    match (&app.link, &app.job) {
        (Some(Connection::Simulation(_)), _) => Some("Stop"),
        (_, Some(job)) => job.simulates().then_some("Cancel"),
        _ => Some("Simulate"),
    }
}

fn editor_keys(app: &App) -> Vec<(&'static str, &'static str)> {
    let mut keys = vec![("^P", "Commands"), ("^S", "Save"), ("F5", simulate(app).unwrap_or_default())];
    if app.stopped() {
        keys.extend([("F10", "Next line"), ("F11", "Into"), ("^K", "Breakpoint"), ("F6", "Panel")]);
    }
    keys.extend([
        ("F7", if app.job.is_some() { "Cancel" } else { "Build" }),
        ("F8", if app.job.is_some() || app.busy_debugging() { "" } else { "Upload" }),
        ("F9", if app.link.is_some() { "Disconnect" } else { "Monitor" }),
        ("^D", if app.busy_debugging() { "" } else { "Debug" }),
        ("F6", if app.stopped() { "" } else { "Panel" }),
        ("F2", if app.view != View::Code { "Code" } else { "Circuit" }),
        ("F1", "Complete"),
        ("F12", "Definition"),
        ("Alt+O", if app.shows_circuit_code() { "Outline" } else { "" }),
        ("^E", "Files"),
        ("^F", "Find"),
        ("^Q", "Quit"),
    ]);
    keys.retain(|k| !k.1.is_empty() && !(app.view != View::Code && matches!(k.0, "F1" | "F12")));
    keys
}
