//! What only the browser demo needs: icons, fonts and colours that the desktop
//! has already, its first project, and downloads in place of saved files.

mod ask;
#[cfg(feature = "look")]
pub mod look;

use crate::workspace::{BottomTab, Simulate, Workspace};
use gpui::{App, Context, KeyBinding, NoAction, Task, Window, px};
use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_component::{Theme, input};
use solder_core::project::Template;
use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;
use wasm_bindgen::{JsCast as _, JsValue};

// The other icons of the catalogue would come from another server, one by one.
gpui_kit_assets::icon_assets!(pub Icons, [
    // Solder's own.
    Activity, ArrowDownToDot, ArrowUpFromDot, BookOpen, Bot, Box, Bug, Cable, ChevronDown, ChevronRight, CircleCheck,
    CircleQuestionMark, CircleX, CircuitBoard, Copy, Cpu, Crosshair, Dot, Download, Eraser, File, FileCode, FilePlus,
    Folder, FolderOpen, Hammer, KeyRound, ListEnd, LoaderCircle, Maximize, MessageSquarePlus, Minimize, Minus, Pause, Pencil, Play, Plug,
    Plus, Redo2, RedoDot, RotateCcw, RotateCw, Ruler, Search, ShieldAlert, Square, Trash, TriangleAlert, Undo2, Unplug,
    Upload, Usb, Workflow, Wrench, X,
    // The schematic editor's.
    AudioWaveform, ChartLine, Code, CornerDownRight, FlipHorizontal2, Gauge, PanelRight, Pipette, SlidersHorizontal, Spline, Sigma, Zap,
    // Those of the parts Solder uses from gpui-component.
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp, CaseSensitive, Check, ChevronLeft, ChevronUp, ChevronsUpDown, CircleAlert,
    Close, Dash, Delete, Ellipsis, ExternalLink, Eye, EyeOff, FolderClosed, Info, Loader, Menu, Redo, Replace,
    ResizeCorner, Undo, WholeWord, WindowClose, WindowMaximize, WindowMinimize, WindowRestore,
]);

/// Before the first window: a page has no fonts of its own to offer, and
/// gpui-component leaves out the C++ colours there.
pub fn prepare(cx: &mut App) {
    let fonts = vec![
        Cow::Borrowed(&include_bytes!("../../assets/IBMPlexSans-Regular.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../../assets/IBMPlexSans-SemiBold.ttf")[..]),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("solder: could not load the fonts: {e}");
    }
    Theme::global_mut(cx).font_family = "IBM Plex Sans".into();
    // C++ comes second, so that its rules win.
    let colours = [include_str!("c.scm"), tree_sitter_cpp::HIGHLIGHT_QUERY].join("\n");
    LanguageRegistry::singleton().register("cpp", &LanguageConfig::new("cpp", tree_sitter_cpp::LANGUAGE.into(), Vec::new(), &colours, "", ""));
    bind_keys(cx);
    ask::install(cx);
}

/// The page is one program for all systems, so the keys of a Mac are chosen while
/// it runs. Whatever a browser uses itself, such as Cmd+R, W, T and N, stays with it.
fn bind_keys(cx: &mut App) {
    const INPUT: Option<&str> = Some("Input");
    cx.bind_keys([
        KeyBinding::new("f8", Simulate, None),
        KeyBinding::new("ctrl-d", crate::language::SelectNext, INPUT),
        KeyBinding::new("ctrl-/", crate::language::Comment, INPUT),
        KeyBinding::new("ctrl-shift-l", crate::language::SelectEvery, INPUT),
        KeyBinding::new("ctrl-shift-space", crate::parameters::Parameters, INPUT),
        // Without a binding the browser pastes, and does not ask for permission first.
        KeyBinding::new("ctrl-v", NoAction, INPUT),
        KeyBinding::new("cmd-v", NoAction, INPUT),
    ]);
    if !cx.platform_info().is_mac() {
        return;
    }
    crate::machine::bind_keys("cmd", cx);
    crate::schematic::bind_keys("cmd", cx);
    cx.bind_keys([
        KeyBinding::new("cmd-s", crate::workspace::Save, None),
        KeyBinding::new("cmd-shift-f", crate::finder::Search, None),
        KeyBinding::new("cmd-shift-h", crate::finder::Replace, None),
        KeyBinding::new("cmd-z", crate::bench::Undo, Some("Solder")),
        KeyBinding::new("cmd-shift-z", crate::bench::Redo, Some("Solder")),
        KeyBinding::new("cmd-c", input::Copy, INPUT),
        KeyBinding::new("cmd-x", input::Cut, INPUT),
        KeyBinding::new("cmd-a", input::SelectAll, INPUT),
        KeyBinding::new("cmd-z", input::Undo, INPUT),
        KeyBinding::new("cmd-shift-z", input::Redo, INPUT),
        KeyBinding::new("cmd-f", input::Search, INPUT),
        KeyBinding::new("cmd-d", crate::language::SelectNext, INPUT),
        KeyBinding::new("cmd-/", crate::language::Comment, INPUT),
        KeyBinding::new("cmd-shift-l", crate::language::SelectEvery, INPUT),
        KeyBinding::new("cmd-shift-space", crate::parameters::Parameters, INPUT),
        KeyBinding::new("cmd-left", input::MoveHome, INPUT),
        KeyBinding::new("cmd-right", input::MoveEnd, INPUT),
        KeyBinding::new("cmd-up", input::MoveToStart, INPUT),
        KeyBinding::new("cmd-down", input::MoveToEnd, INPUT),
        KeyBinding::new("shift-cmd-left", input::SelectToStartOfLine, INPUT),
        KeyBinding::new("shift-cmd-right", input::SelectToEndOfLine, INPUT),
        KeyBinding::new("cmd-shift-up", input::SelectToStart, INPUT),
        KeyBinding::new("cmd-shift-down", input::SelectToEnd, INPUT),
        KeyBinding::new("alt-left", input::MoveToPreviousWord, INPUT),
        KeyBinding::new("alt-right", input::MoveToNextWord, INPUT),
        KeyBinding::new("alt-shift-left", input::SelectToPreviousWordStart, INPUT),
        KeyBinding::new("alt-shift-right", input::SelectToNextWordEnd, INPUT),
        KeyBinding::new("alt-backspace", input::DeleteToPreviousWordStart, INPUT),
        KeyBinding::new("alt-delete", input::DeleteToNextWordEnd, INPUT),
        KeyBinding::new("cmd-backspace", input::DeleteToBeginningOfLine, INPUT),
    ]);
}

/// Tells the page around the app how it went, see web/index.html.
pub fn opened(trouble: Option<&str>) {
    let Some(window) = web_sys::window() else { return };
    let told = js_sys::Reflect::get(&window, &"solderOpened".into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    if let Some(f) = told {
        let _ = f.call1(&JsValue::NULL, &trouble.map_or(JsValue::NULL, JsValue::from));
    }
}

/// Has the browser download a file, from an address to give back later.
fn download(name: &str, text: &str) -> Result<String, JsValue> {
    let document = web_sys::window().and_then(|w| w.document()).ok_or("There is no page.")?;
    let blob = web_sys::Blob::new_with_str_sequence(&js_sys::Array::of1(&text.into()))?;
    let url = web_sys::Url::create_object_url_with_blob(&blob)?;
    let link: web_sys::HtmlAnchorElement = document.create_element("a")?.unchecked_into();
    link.set_href(&url);
    link.set_download(name);
    link.click();
    Ok(url)
}

impl Workspace {
    /// The first thing visitors see: a motor that holds its speed, and sliders to tune it.
    pub fn start_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let clock = cx.background_executor().clone();
            let nap = |ms| clock.timer(Duration::from_millis(ms));
            // A new window has no size yet, and panels laid out in one keep odd widths.
            while cx.update(|window, _| window.viewport_size().width < px(1.)).unwrap_or(false) {
                nap(5).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.welcome.template = Template::MotorPid;
                this.welcome.name.update(cx, |i, cx| i.set_value(Template::MotorPid.slug(), window, cx));
                this.create_project(window, cx);
                this.bottom = BottomTab::Plotter;
                this.simulate(&Simulate, window, cx);
            });
            // Until it is drawn, the page shows that it is loading.
            nap(50).await;
            opened(None);
        })
        .detach();
    }

    /// Lets the simulation go on between two drawings. A page has no thread for it.
    pub fn keep_simulating(&mut self, epoch: usize, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut last = solder_core::clock::Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let on = this.update(cx, |this, _| {
                    let Some(s) = this.session.simulation().filter(|_| this.session.is_link(epoch)) else { return false };
                    let now = solder_core::clock::Instant::now();
                    // A hidden page is woken once a second, and has nothing to catch up with.
                    s.advance(now.duration_since(last).min(Duration::from_millis(100)));
                    last = now;
                    true
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn export(&mut self, name: &'static str, text: Task<Option<String>>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let Some(text) = text.await else { return };
            match download(name, &text) {
                Ok(url) => {
                    // Some browsers read it only after this returns.
                    cx.background_executor().timer(Duration::from_secs(30)).await;
                    let _ = web_sys::Url::revoke_object_url(&url);
                }
                Err(e) => {
                    let _ = this.update_in(cx, |this, window, cx| this.notify_error(format!("Cannot export: {e:?}"), window, cx));
                }
            }
        })
        .detach();
    }
}

/// A name in this folder that no project has yet.
pub fn free_name(parent: &Path, name: &str) -> String {
    let taken = |n: &str| solder_core::disk::is_dir(&parent.join(n));
    if !taken(name) {
        return name.into();
    }
    (2..).map(|i| format!("{name}-{i}")).find(|n| !taken(n)).unwrap()
}
