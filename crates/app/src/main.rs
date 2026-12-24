//! Solder: an ESP32 IDE for robotics, hobby electronics and prototypes.

mod assist;
mod bench;
mod log;
mod recent;
mod session;
mod theme;
mod view;
mod workspace;

use gpui::{AppContext as _, KeyBinding, Size, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, TitleBar};
use workspace::*;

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
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            if let Err(e) = theme::apply(cx) {
                eprintln!("solder: could not load the theme: {e}");
            }
            cx.bind_keys([
                KeyBinding::new(shortcut!("s"), Save, None),
                KeyBinding::new(shortcut!("o"), OpenFolder, None),
                KeyBinding::new(shortcut!("n"), NewFile, None),
                KeyBinding::new(shortcut!("w"), CloseTab, None),
                KeyBinding::new(shortcut!("b"), Build, None),
                KeyBinding::new(shortcut!("u"), Upload, None),
                KeyBinding::new(shortcut!("m"), ToggleConnection, None),
                KeyBinding::new(shortcut!("r"), Simulate, None),
                KeyBinding::new(shortcut!("q"), Quit, None),
                KeyBinding::new("delete", bench::Remove, Some("Solder")),
                KeyBinding::new("backspace", bench::Remove, Some("Solder")),
                KeyBinding::new("r", bench::Rotate, Some("Bench")),
                KeyBinding::new("escape", bench::Cancel, Some("Bench")),
                KeyBinding::new(shortcut!("z"), bench::Undo, Some("Solder")),
                KeyBinding::new(shortcut!("shift-z"), bench::Redo, Some("Solder")),
            ]);
            let bounds = WindowBounds::centered(None, size(px(1440.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(bounds),
                window_min_size: Some(Size::new(px(960.), px(600.))),
                ..TitleBar::window_options()
            };
            let opened = cx.open_window(options, |window, cx| {
                window.set_window_title("Solder");
                let workspace = cx.new(|cx| Workspace::new(path, window, cx));
                cx.new(|cx| Root::new(workspace, window, cx))
            });
            cx.spawn(async move |cx| {
                if let Err(e) = opened.await {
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
