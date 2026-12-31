//! Solder: an ESP32 IDE for robotics, hobby electronics and prototypes.

// The browser demo has everything in it, but no way to some of it.
#![cfg_attr(target_family = "wasm", allow(dead_code))]
// Without this, Windows opens a console behind the window. Debug builds keep it for messages.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod arena;
mod assist;
#[cfg_attr(target_family = "wasm", path = "web/assistant.rs")]
mod assistant;
mod bench;
mod builder;
mod colours;
mod debugger;
mod finder;
mod instrument;
mod language;
mod live;
mod log;
mod outline;
mod parameters;
mod plugged;
mod reality;
mod recent;
mod machine;
mod schematic;
mod scope;
mod rewind;
mod session;
mod theme;
mod trial;
mod twin;
mod versions;
mod view;
#[cfg(target_family = "wasm")]
mod web;
mod workspace;

use gpui::{AppContext as _, KeyBinding, Size, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, TitleBar};
use workspace::*;

/// Whether this is the demo on the web page. A browser has no tools, no boards and
/// no folders, so what needs them does not show there.
const DEMO: bool = cfg!(target_family = "wasm");

/// Where to get the program that the demo shows.
const DESKTOP: &str = "https://github.com/vanedaltro/robo-editor";

/// The platform's main shortcut modifier.
#[cfg(target_os = "macos")]
macro_rules! shortcut {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! shortcut {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

fn main() {
    #[cfg(target_family = "wasm")]
    gpui_platform::web_init();
    // First of all, while there is one thread and nothing has been opened.
    let start = assistant::Start::begin();
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(debugger::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            if let Err(e) = theme::apply(cx) {
                eprintln!("solder: could not load the theme: {e}");
            }
            colours::prepare(cx);
            // These need the desktop, or are the browser's own.
            #[cfg(not(target_family = "wasm"))]
            cx.bind_keys([
                KeyBinding::new(shortcut!("o"), OpenFolder, None),
                KeyBinding::new(shortcut!("n"), NewFile, None),
                KeyBinding::new(shortcut!("w"), CloseTab, None),
                KeyBinding::new(shortcut!("b"), Build, None),
                KeyBinding::new(shortcut!("u"), Upload, None),
                KeyBinding::new(shortcut!("m"), ToggleConnection, None),
                KeyBinding::new(shortcut!("r"), Simulate, None),
                KeyBinding::new(shortcut!("q"), Quit, None),
                KeyBinding::new(shortcut!("p"), finder::GoToFile, None),
                KeyBinding::new("f12", language::Definition, None),
                KeyBinding::new(shortcut!("shift-o"), outline::Outline, None),
                KeyBinding::new("f5", debugger::Debug, None),
                KeyBinding::new("shift-f5", debugger::StopDebugging, None),
                KeyBinding::new("f6", debugger::Pause, None),
                KeyBinding::new("f9", debugger::ToggleBreakpoint, None),
                KeyBinding::new("shift-f9", debugger::EditBreakpoint, None),
                KeyBinding::new("f10", debugger::StepOver, None),
                KeyBinding::new("shift-f10", debugger::RunToCursor, None),
                KeyBinding::new("f11", debugger::StepInto, None),
                KeyBinding::new("shift-f11", debugger::StepOut, None),
            ]);
            cx.bind_keys([
                KeyBinding::new(shortcut!("s"), Save, None),
                KeyBinding::new(shortcut!("/"), language::Comment, None),
                KeyBinding::new(shortcut!("d"), language::SelectNext, Some("Input")),
                KeyBinding::new(shortcut!("shift-l"), language::SelectEvery, Some("Input")),
                KeyBinding::new(shortcut!("shift-space"), parameters::Parameters, Some("Input")),
                KeyBinding::new(shortcut!("shift-f"), finder::Search, None),
                KeyBinding::new(shortcut!("shift-h"), finder::Replace, None),
                KeyBinding::new(shortcut!("shift-p"), finder::Commands, None),
                KeyBinding::new("f1", finder::Commands, None),
                KeyBinding::new("ctrl-space", gpui_component::input::ShowCompletions, Some("Input")),
                // macOS may keep Ctrl+Space for keyboard layouts.
                KeyBinding::new("alt-escape", gpui_component::input::ShowCompletions, Some("Input")),
                KeyBinding::new("delete", bench::Remove, Some("Solder")),
                KeyBinding::new("backspace", bench::Remove, Some("Solder")),
                KeyBinding::new("r", bench::Rotate, Some("Bench")),
                KeyBinding::new("escape", bench::Cancel, Some("Bench")),
                KeyBinding::new(shortcut!("z"), bench::Undo, Some("Solder")),
                KeyBinding::new(shortcut!("shift-z"), bench::Redo, Some("Solder")),
            ]);
            machine::bind_keys(if cfg!(target_os = "macos") { "cmd" } else { "ctrl" }, cx);
            schematic::bind_keys(if cfg!(target_os = "macos") { "cmd" } else { "ctrl" }, cx);
            #[cfg(target_family = "wasm")]
            web::prepare(cx);
            let bounds = WindowBounds::centered(None, size(px(1440.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(bounds),
                window_min_size: Some(Size::new(px(960.), px(600.))),
                ..TitleBar::window_options()
            };
            let opened = cx.open_window(options, |window, cx| {
                window.set_window_title("Solder");
                let workspace = cx.new(|cx| Workspace::new(path, start, window, cx));
                cx.new(|cx| Root::new(workspace, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opened.await;
                #[cfg(target_family = "wasm")]
                if let Err(e) = &opened {
                    web::opened(Some(&e.to_string()));
                }
                if let Err(e) = opened {
                    eprintln!("solder: could not open a window: {e}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
