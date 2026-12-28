//! What is known about the plugged-in board, beside the drawing of the pinout.

use super::*;
use crate::plugged::{Card, Question, in_circuit, scannable, short};
use gpui_component::scroll::ScrollableElement as _;
use solder_core::board::Chip;
use solder_core::identify::{self, ChipInfo, NEVER_FOUND, RESTARTS, WIRING};

fn section(title: &'static str) -> gpui::Div {
    v_flex().gap_1p5().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
}

/// Name and value of each fact, all but the MAC address.
fn facts(i: &ChipInfo) -> Vec<(&'static str, String)> {
    let known = |yes: bool| if i.features.is_empty() { "unknown" } else if yes { "yes" } else { "no" }.to_string();
    let unknown = || "unknown".to_string();
    vec![
        ("Chip", i.name.clone()),
        ("Revision", i.revision.clone().unwrap_or_else(unknown)),
        ("Wi-Fi", known(i.wifi())),
        ("Bluetooth", known(i.bluetooth())),
        ("Cores", i.cores().map_or_else(unknown, |n| n.to_string())),
        ("Flash", i.flash_kb.map_or_else(unknown, |kb| if kb >= 1024 { format!("{} MB", kb / 1024) } else { format!("{kb} KB") })),
        ("PSRAM", i.psram_mb.map_or("none reported. A separate PSRAM chip would not show".into(), |mb| format!("{mb} MB in the chip"))),
    ]
}

/// How sure a find is.
fn certainty(f: &identify::Found) -> &'static str {
    match (f.name, f.sure) {
        (None, _) => "unknown part",
        (_, true) => "ID matches",
        (_, false) => "guess",
    }
}

impl Workspace {
    /// One line above the drawing that leads to the details.
    pub(super) fn render_plugged_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (theme, card) = (cx.theme(), self.robot_card());
        let muted = theme.muted_foreground;
        let (text, color) = match card {
            _ if self.plugged.question().is_some() => ("Asking the board…".to_string(), theme.warning),
            Some(c) if !c.warnings.is_empty() => ("Not the board this project expects".into(), theme.warning),
            Some(c) => (c.chip.as_ref().map_or(c.port.description.clone(), |i| i.name.clone()), theme.foreground),
            None if self.plugged.cards.is_empty() => ("No board plugged in".into(), muted),
            None => ("No board chosen".into(), muted),
        };
        h_flex().flex_none().h(px(28.)).pl_3().pr_1().gap_2().text_xs().border_b_1().border_color(theme.border)
            .child(Icon::new(IconName::Usb).xsmall().text_color(muted))
            .child(div().flex_1().min_w_0().truncate().text_color(color).child(text))
            .child(Button::new("board-details").ghost().xsmall().label("What's on this board?").on_click(cx.listener(|this, _, _, cx| {
                this.plugged.open = true;
                cx.notify();
            })))
    }

    pub(super) fn render_plugged(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let body = match self.robot_card() {
            Some(card) => self.render_card(card, cx),
            None => self.render_no_card(cx),
        };
        v_flex().size_full().bg(cx.theme().sidebar)
            .child(panel_header("This board", cx).child(Button::new("back-to-pins").ghost().xsmall().label("Back to pins").on_click(
                cx.listener(|this, _, _, cx| {
                    this.plugged.open = false;
                    cx.notify();
                }))))
            .child(v_flex().flex_1().min_h_0().overflow_y_scrollbar().child(body.p_3().gap_4().text_xs()))
    }

    fn render_no_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let cards = self.plugged.cards.iter().enumerate().map(|(ix, c)| {
            let (name, measures) = (c.port.name.clone(), self.scope.second.owns(&c.port.name));
            h_flex().gap_2().justify_between()
                .child(div().flex_1().min_w_0().child(format!("{} on {}{}", c.port.description, short(&name),
                    if !measures && self.plugged.measures(&name) { ". It was your measuring board" } else { "" })))
                .child(if measures {
                    div().text_color(cx.theme().muted_foreground).child("measuring board").into_any_element()
                } else {
                    Button::new(("use-port", ix)).outline().xsmall().label("Use this board")
                        .on_click(cx.listener(move |this, _, window, cx| this.use_board(name.clone(), window, cx)))
                        .into_any_element()
                })
        });
        let text = if self.plugged.cards.is_empty() {
            "No board is plugged in. If yours is, try another USB cable: some only carry power."
        } else {
            "None of these is chosen as your board."
        };
        v_flex().child(text).children(cards)
    }

    fn render_card(&self, card: &Card, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().colors;
        let error = card.error.as_ref().map(|e| {
            div().p_2().rounded(cx.theme().radius).border_1().border_color(theme.danger).text_color(theme.danger).child(e.clone())
        });
        let usb = section("From USB, without touching the board")
            .child(mono().text_color(theme.muted_foreground).child(card.port.name.clone()))
            .children(identify::from_usb(&card.port).into_iter().map(|l| div().child(l)));
        if let Some(b) = card.port.arduino() {
            let same = b.id == self.board().id;
            return v_flex().children(error).child(usb).child(section("The board")
                .children(card.warnings.iter().map(|w| div().text_color(theme.warning).child(w.clone())))
                .child(h_flex().gap_2().justify_between().child(b.name).child(if same {
                    div().text_color(theme.success).child("set in the project").into_any_element()
                } else {
                    Button::new("use-arduino").outline().xsmall().label("Use for the project").disabled(self.busy() || self.debug.active())
                        .on_click(cx.listener(move |this, _, window, cx| this.set_board(b, window, cx))).into_any_element()
                }))
                .child(div().text_color(theme.muted_foreground).child("Solder can read the chip and look for I2C parts on ESP32 boards only.")));
        }
        v_flex().children(error).child(usb).child(self.render_chip(card, cx)).child(self.render_parts(card, cx))
    }

    /// The restart, in the words that go with every button that causes one.
    fn restart_note(&self, cx: &Context<Self>) -> gpui::Div {
        let open = self.session.link_state != LinkState::Closed && self.session.simulation().is_none();
        v_flex().gap_1().text_color(cx.theme().muted_foreground)
            .child(RESTARTS)
            .child("It takes a few seconds and cannot be stopped halfway.")
            .when(open, |d| d.child("The monitor closes meanwhile and opens again afterwards."))
    }

    fn render_chip(&self, card: &Card, cx: &mut Context<Self>) -> gpui::Div {
        let (theme, asking) = (cx.theme().colors, self.plugged.question());
        let refused = self.cannot_ask().filter(|_| asking.is_none());
        let read = |label| Button::new("read-chip").outline().small().icon(IconName::Cpu).disabled(asking.is_some() || refused.is_some())
            .label(if asking == Some(Question::Chip) { "Reading the chip…" } else { label })
            .on_click(cx.listener(|this, _, window, cx| this.read_chip(window, cx)));
        let refusal = refused.clone().map(|why| div().text_color(theme.warning).child(why));
        let Some(info) = &card.chip else {
            return section("The chip").child(self.restart_note(cx)).child(h_flex().child(read("Restart and read the chip"))).children(refusal);
        };
        let row = |name: &'static str, value: AnyElement| h_flex().items_start().gap_2()
            .child(div().w(px(72.)).flex_none().text_color(theme.muted_foreground).child(name))
            .child(div().flex_1().min_w_0().child(value));
        let mac = match &info.mac {
            None => "unknown".into_any_element(),
            Some(mac) if card.mac_shown => mono().child(mac.reveal().to_string()).into_any_element(),
            Some(_) => h_flex().gap_2().child("hidden, it identifies this one board").child(
                Button::new("show-mac").outline().xsmall().label("Show")
                    .on_click(cx.listener(|this, _, _, cx| this.edit_card(cx, |c| c.mac_shown = true)))).into_any_element(),
        };
        let current = self.board();
        let locked = self.busy() || self.debug.active();
        let boards = card.boards.iter().enumerate().map(|(ix, b)| {
            let b = *b;
            h_flex().gap_2().justify_between().child(b.name).child(if b.id == current.id {
                div().text_color(theme.success).child("set in the project").into_any_element()
            } else {
                Button::new(("use-model", ix)).outline().xsmall().label("Use for the project").disabled(locked)
                    .on_click(cx.listener(move |this, _, window, cx| this.set_board(b, window, cx))).into_any_element()
            })
        }).collect::<Vec<_>>();
        section("The chip")
            .children(facts(info).into_iter().map(|(name, value)| row(name, value.into_any_element())))
            .child(row("MAC address", mac))
            .children(card.warnings.iter().map(|w| div().text_color(theme.warning).child(w.clone())))
            .child(div().pt_2().text_color(theme.muted_foreground).child(if boards.is_empty() {
                "Solder has no pinout of a board with this chip and flash size."
            } else {
                "The board could be one of these. The chip does not know."
            }))
            .children(boards)
            .child(h_flex().pt_1().child(read("Restart and read again")))
            .children(refusal)
    }

    fn render_parts(&self, card: &Card, cx: &mut Context<Self>) -> gpui::Div {
        let muted = cx.theme().muted_foreground;
        let part = section("I2C parts");
        let part = match card.chip.as_ref().map(|i| (i.chip, &i.name)) {
            None => part.child(div().text_color(muted).child("Read the chip first. It decides which pins can be scanned.")),
            Some((None, name)) => part.child(format!("Solder can look for I2C parts on the ESP32, ESP32-S3 and ESP32-C3, not on the {name}.")),
            Some((Some(chip), _)) if card.asking => part.child(self.render_scan_question(card, chip, cx)),
            Some(_) => part.children(self.render_found(card, cx)).child(h_flex().child(
                Button::new("find-parts").outline().small().icon(IconName::Search).disabled(self.cannot_ask().is_some())
                    .label(if card.scan.is_some() { "Look again…" } else { "Look for I2C parts…" })
                    .on_click(cx.listener(|this, _, _, cx| this.edit_card(cx, |c| c.asking = true))))),
        };
        part.child(div().pt_1().text_color(muted).child(NEVER_FOUND))
    }

    /// Everything the user has to know before the pins are touched.
    fn render_scan_question(&self, card: &Card, chip: Chip, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().colors;
        let (sda, scl, against) = card.wiring(self.project.as_ref().map(|p| p.board), &self.facts.borrow().report);
        let scanning = matches!(self.plugged.question(), Some(Question::Parts { .. }));
        let pick = |id: &'static str, name: &'static str, now: Option<u8>, set: fn(&mut Card, u8)| {
            let weak = cx.weak_entity();
            h_flex().gap_2().child(div().w(px(32.)).child(name)).child(
                Button::new(id).outline().xsmall().dropdown_caret(true).disabled(self.plugged.question().is_some())
                    .label(now.map_or("Choose a pin".to_string(), |g| format!("GPIO {g}")))
                    .dropdown_menu(move |menu, _, _| scannable(chip).into_iter().fold(menu.scrollable(true).max_h(px(320.)), |m, g| {
                        let weak = weak.clone();
                        m.item(PopupMenuItem::new(format!("GPIO {g}")).checked(now == Some(g)).on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| this.edit_card(cx, |c| set(c, g)));
                        }))
                    })))
        };
        let pulled = sda.zip(scl).map(|(d, c)| format!("Solder will pull GPIO {d} and GPIO {c} low, many times."));
        let refused = against.or_else(|| self.cannot_ask().filter(|_| !scanning));
        let ready = refused.is_none() && !scanning;
        v_flex().p_2().gap_2().rounded(cx.theme().radius).border_1().border_color(theme.warning)
            .children(pulled.map(|t| div().font_weight(FontWeight::SEMIBOLD).child(t)))
            .child(div().text_color(theme.warning).child(WIRING))
            .child(pick("scan-sda", "SDA", sda, |c, g| c.sda = Some(g)))
            .child(pick("scan-scl", "SCL", scl, |c, g| c.scl = Some(g)))
            .child(div().text_color(theme.muted_foreground).child("Pins that decide how the chip starts, or carry its flash, USB or serial connection, are not offered."))
            .child(self.restart_note(cx))
            .children(refused.map(|why| div().text_color(theme.danger).child(why)))
            .child(h_flex().gap_2()
                .child(Button::new("scan").primary().small().disabled(!ready).label(if scanning { "Looking…" } else { "Restart and look" })
                    .on_click(cx.listener(|this, _, window, cx| this.find_parts(window, cx))))
                .child(Button::new("scan-cancel").small().disabled(scanning).label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.edit_card(cx, |c| c.asking = false)))))
    }

    fn render_found(&self, card: &Card, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (scan, theme) = (card.scan.as_ref()?, cx.theme().colors);
        let found = scan.parts.iter().enumerate().map(|(ix, f)| {
            let address = f.address;
            let color = if f.sure { theme.success } else { theme.warning };
            let add = f.kind.map(|kind| {
                let there = in_circuit(&self.bench.circuit, kind, address, self.board()).is_some();
                Button::new(("add-found", ix)).outline().xsmall().label(if there { "Show in circuit" } else { "Add to circuit" })
                    .on_click(cx.listener(move |this, _, window, cx| this.add_found(kind, address, window, cx)))
            });
            v_flex().gap_1().pb_2().border_b_1().border_color(theme.border)
                .child(f.text())
                .child(h_flex().justify_between().child(div().text_color(color).child(certainty(f))).children(add))
        }).collect::<Vec<_>>();
        Some(v_flex().gap_2()
            .child(div().text_color(theme.muted_foreground).child(format!("With SDA on GPIO {} and SCL on GPIO {}:", scan.sda, scan.scl)))
            .when(found.is_empty(), |d| d.child("Nothing answered. Check power, GND, and whether SDA and SCL are swapped or on other pins."))
            .children(found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_chip_did_not_say_is_unknown_and_not_no() {
        let mut i = ChipInfo {
            name: "ESP32".into(), chip: Some(Chip::Esp32), revision: None, features: Vec::new(), crystal_mhz: None,
            flash_kb: None, psram_mb: None, mac: None,
        };
        let get = |i: &ChipInfo, name| facts(i).into_iter().find(|f| f.0 == name).unwrap().1;
        for name in ["Revision", "Wi-Fi", "Bluetooth", "Cores", "Flash"] {
            assert_eq!(get(&i, name), "unknown", "{name}");
        }
        i.features = ["Wi-Fi", "Dual Core"].map(String::from).into();
        i.flash_kb = Some(4096);
        assert_eq!(["Wi-Fi", "Bluetooth", "Cores", "Flash"].map(|n| get(&i, n)), ["yes", "no", "2", "4 MB"]);
    }
}
