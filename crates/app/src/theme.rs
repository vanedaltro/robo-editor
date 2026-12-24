use gpui::{App, Hsla, rgb};
use gpui_component::{ActiveTheme as _, Theme, ThemeMode, ThemeSet};
use std::borrow::Cow;
use std::rc::Rc;

/// Pinout and plot labels always use the bundled mono font.
pub const MONO: &str = "JetBrains Mono";

pub fn apply(cx: &mut App) -> anyhow::Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/JetBrainsMono-Bold.ttf")),
    ])?;
    let set: ThemeSet = serde_json::from_str(include_str!("../assets/theme.json"))?;
    Theme::change(ThemeMode::Dark, None, cx);
    for theme in set.themes {
        Theme::global_mut(cx).apply_config(&Rc::new(theme));
    }
    Ok(())
}

/// Colours of the drawn circuit board.
pub mod pcb {
    use super::*;
    pub fn mask() -> Hsla {
        rgb(0x14402f).into()
    }
    pub fn mask_edge() -> Hsla {
        rgb(0x2a6a50).into()
    }
    pub fn gold() -> Hsla {
        rgb(0xe3b062).into()
    }
    pub fn shield() -> Hsla {
        rgb(0xb9c2bd).into()
    }
    pub fn silk() -> Hsla {
        rgb(0xe8efe6).into()
    }
    pub fn hole() -> Hsla {
        rgb(0x0b110e).into()
    }
}

/// Plot colours, stable per channel index.
pub fn series(ix: usize, cx: &App) -> Hsla {
    let t = cx.theme();
    [t.chart_1, t.chart_2, t.chart_3, t.chart_4, t.chart_5][ix % 5]
}
