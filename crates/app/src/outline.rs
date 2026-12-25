//! A list of the modules, functions and models in the open file, to go to one by name.

use crate::workspace::Workspace;
use gpui::{AppContext as _, Context, ParentElement as _, SharedString, Styled as _, Window, actions, div, px};
use gpui_component::{ActiveTheme as _, WindowExt as _, h_flex};
use gpui_component::command::{Command, CommandItem, CommandState};
use gpui_component::notification::Notification;
use solder_core::index::Symbol;

actions!(solder, [Outline]);

/// The depth, the name, and what it is, unless the name says that.
fn row((depth, symbol): &(usize, Symbol)) -> (usize, SharedString, &'static str) {
    let what = if symbol.detail == symbol.name { "" } else { symbol.what.label() };
    (*depth, symbol.name.clone().into(), what)
}

impl Workspace {
    pub fn show_outline(&mut self, _: &Outline, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().filter(|_| !self.show_circuit) else { return };
        if !tab.language.is_hardware() {
            return window.push_notification(Notification::info("The list of symbols is for Verilog and SPICE files."), cx);
        }
        let path = tab.path.clone();
        let symbols = {
            let mut index = self.language.index.lock().unwrap_or_else(|e| e.into_inner());
            index.update(&path, &tab.editor.read(cx).value());
            index.outline(&path)
        };
        if symbols.is_empty() {
            return window.push_notification(Notification::info("This file has no modules, subcircuits or models yet."), cx);
        }
        let rows: Vec<_> = symbols.iter().map(row).collect();
        let places: Vec<(u32, u32)> = symbols.iter().map(|(_, s)| (s.span.start.line, s.span.start.column)).collect();
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |s, cx| s.focus(window, cx));
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (weak, path, places) = (weak.clone(), path.clone(), places.clone());
            dialog.title("Go to symbol").w(px(560.)).child(
                Command::new(&state)
                    .bordered(false)
                    .placeholder("Name of a module, function, subcircuit or model")
                    .items(rows.iter().cloned().map(|(depth, name, what)| {
                        // The search looks at the label, which is the name alone.
                        CommandItem::new().label(name.clone()).child(move |_, cx| {
                            h_flex()
                                .gap_3()
                                .pl(px(16. * depth as f32))
                                .child(name.clone())
                                .child(div().text_color(cx.theme().muted_foreground).child(what))
                        })
                    }))
                    .on_confirm(move |chosen, window, cx| {
                        window.close_dialog(cx);
                        let Some(at) = places.get(chosen.row).copied() else { return };
                        let _ = weak.update(cx, |this, cx| this.open_file(&path, Some(at), window, cx));
                    }),
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::index::Index;
    use std::path::Path;

    #[test]
    fn rows_show_the_shape_of_the_file() {
        let mut index = Index::default();
        let path = Path::new("/p/a.v");
        index.update(path, "module top;\n  function f; f = 1; endfunction\n  always @(posedge clk) x = 1;\nendmodule\n");
        let rows: Vec<_> = index.outline(path).iter().map(row).collect();
        assert_eq!(rows, [(0, "top".into(), "module"), (1, "f".into(), "function"), (1, "always @(posedge clk)".into(), "")]);
    }
}
