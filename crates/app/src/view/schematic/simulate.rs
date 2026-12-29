//! The bar over the drawing with the analyses, and the panel under it.

use super::*;
use crate::schematic::setup::{self, Kind, Offer};
use crate::schematic::simulate::{Open, Place};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use solder_core::spice::Permission;
use std::sync::Arc;

impl Schem {
    pub(super) fn render_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let path = self.render_path(cx);
        let chips = self.render_chips(cx);
        let stale = self.stale();
        let troubles = self.troubles();
        let errors = troubles.iter().filter(|t| t.severity == Severity::Error).count();
        let theme = cx.theme();
        let sim = &self.sim;
        let progress = sim.run.as_ref().map(|r| r.progress);
        let name = sim.simulator.name();
        let about = match &sim.ready {
            Some(Ok(version)) => format!("Simulate with {version} (F5)"),
            Some(Err(_)) => format!("{name} is missing. Click for how to install it"),
            None => format!("Simulate with {name} (F5)"),
        };
        let run = match &sim.run {
            Some(r) => Button::new("stop").outline().small().icon(IconName::Square).label(format!("Stop {:.0}%", r.progress * 100.)).tooltip(r.what.clone()).on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            None => Button::new("run").primary().small().icon(IconName::Play).label("Run").tooltip(about).on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
        };
        // A browser has only one.
        let others = solder_core::spice::all();
        let choice = (others.len() > 1 && sim.run.is_none()).then(|| {
            let weak = cx.weak_entity();
            Button::new("simulator").ghost().small().icon(IconName::ChevronDown).tooltip("Choose the simulator").dropdown_menu(move |menu, _, _| {
                others.iter().fold(menu, |menu, s| {
                    let (weak, s) = (weak.clone(), s.clone());
                    menu.item(PopupMenuItem::new(format!("{}: {}", s.name(), s.about())).checked(s.name() == name).on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.use_simulator(s.clone(), window, cx));
                    }))
                })
            })
        });
        let toggle = |id: &'static str, icon: IconName, on: bool, tip: &'static str| Button::new(id).ghost().small().icon(icon).selected(on).tooltip(tip);
        let weak = cx.weak_entity();
        let export = Button::new("export").ghost().small().icon(IconName::Download).tooltip("Export").dropdown_menu(move |menu, _, _| {
            let item = |text: &'static str, act: fn(&mut Schem, &mut Context<Schem>)| {
                let weak = weak.clone();
                PopupMenuItem::new(text).on_click(move |_, _, cx| {
                    let _ = weak.update(cx, act);
                })
            };
            #[cfg(not(target_family = "wasm"))]
            let menu = menu.item(item("KiCad schematic", |_, cx| cx.emit(Happened::Kicad)));
            menu.item(item("Put on the breadboard", |_, cx| cx.emit(Happened::Breadboard)))
                .item(item("Drawing as SVG, for paper", |this, cx| this.export_drawing(false, cx)))
                .item(item("Drawing as SVG, for dark pages", |this, cx| this.export_drawing(true, cx)))
                .item(item("SPICE code", |this, cx| this.export_netlist(cx)))
                .item(item("Parts list, for a spreadsheet", |this, cx| this.export_parts(cx)))
        });
        h_flex()
            .relative()
            .h(px(38.))
            .flex_none()
            .px_2()
            .gap_1()
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .child(path)
            .child(div().w(px(1.)).h(px(16.)).mx_1().flex_none().bg(theme.border))
            .child(chips)
            .when(!troubles.is_empty(), |d| {
                let (c, n) = if errors > 0 { (theme.danger, errors) } else { (theme.warning, troubles.len()) };
                d.child(Button::new("troubles").ghost().small().icon(Icon::new(IconName::TriangleAlert).text_color(c)).label(n.to_string()).selected(self.panel == Some(Tab::Problems)).tooltip("Problems of the circuit").on_click(cx.listener(|this, _, _, cx| this.toggle_panel(Tab::Problems, cx))))
            })
            .map(|d| {
                d.when(self.plots.waves.results.is_some(), |d| {
                    d.child(toggle("curves-button", IconName::AudioWaveform, self.panel == Some(Tab::Curves), "Curves of the last run").on_click(cx.listener(|this, _, _, cx| {
                        this.plots.closed = this.panel == Some(Tab::Curves);
                        this.toggle_panel(Tab::Curves, cx);
                    })))
                })
                .when(sim.done.is_some(), |d| d.child(toggle("numbers", IconName::Gauge, sim.numbers, if stale { "Voltages and currents on the drawing. They are from before the last change" } else { "Voltages and currents on the drawing" }).on_click(cx.listener(|this, _, _, cx| {
                    this.sim.numbers = !this.sim.numbers;
                    cx.notify();
                }))))
                .child(toggle("auto", IconName::Zap, sim.auto, "Run again after each change").on_click(cx.listener(|this, _, window, cx| this.set_auto(!this.sim.auto, window, cx))))
                .child(toggle("beside", IconName::Cpu, self.stage.ed.schematic().beside, "Run with the program. Nets with the name of a pin, such as GPIO25, belong to that pin").on_click(cx.listener(|this, _, window, cx| {
                    this.act(window, cx, |s| s.ed.edit(|d| d.beside = !d.beside));
                    cx.emit(Happened::Beside);
                })))
                .child(run)
                .children(choice)
            })
            .child(export)
            .child(
                Button::new("code")
                    .ghost()
                    .small()
                    .icon(IconName::Code)
                    .selected(self.show_code == Some(true))
                    .tooltip_with_action("Show the SPICE text beside the drawing", &ToggleCode, Some("SchematicTab"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_code(&ToggleCode, window, cx))),
            )
            .children(progress.map(|p| div().absolute().left_0().bottom(px(-1.)).h(px(2.)).w(gpui::relative(p.max(0.02) as f32)).bg(theme.primary)))
    }

    /// The analyses. The dot switches one on and off, the words open its fields.
    fn render_chips(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let open = self.sim.form.open;
        let chip = |id: (&'static str, usize), on: bool, chosen: bool| {
            h_flex()
                .id(id)
                .flex_none()
                .h(px(24.))
                .rounded(theme.radius)
                .border_1()
                .border_color(if chosen { theme.primary.opacity(0.6) } else { theme.border })
                .bg(if chosen { theme.list_active } else { theme.popover })
                .text_xs()
                .cursor_pointer()
                .text_color(if on { theme.foreground } else { theme.muted_foreground })
        };
        let words = |id: (&'static str, usize), text: String| div().id(id).pr_2().h_full().flex().items_center().whitespace_nowrap().child(text).hover(|d| d.text_color(theme.primary));
        let analyses = self.stage.ed.schematic().analyses.iter().enumerate().map(|(i, s)| {
            let me = Open::Analysis(i);
            chip(("chip", i), s.on, open == Some(me))
                .child(
                    div()
                        .id(("switch", i))
                        .px_2()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(div().size(px(8.)).rounded_full().border_1().border_color(if s.on { theme.primary } else { theme.muted_foreground }).when(s.on, |d| d.bg(theme.primary)))
                        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new("Compute this one or not").build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| this.switch_analysis(i, window, cx))),
                )
                .child(words(("words", i), setup::title(&s.analysis)).on_click(cx.listener(move |this, _, window, cx| {
                    let to = (this.sim.form.open != Some(me)).then_some(me);
                    this.open_form(to, window, cx);
                })))
        });
        let steps = self.steps().into_iter().map(|(id, s)| {
            let me = Open::Steps(id);
            chip(("steps", id as usize), true, open == Some(me)).child(div().px_1p5().child(Icon::new(IconName::SlidersHorizontal).xsmall().text_color(theme.chart_2))).child(
                words(("steps-words", id as usize), format!("{} in {} steps", s.what, s.count())).on_click(cx.listener(move |this, _, window, cx| {
                    let to = (this.sim.form.open != Some(me)).then_some(me);
                    this.open_form(to, window, cx);
                })),
            )
        });
        let weak = cx.weak_entity();
        let add = Button::new("add-analysis").ghost().xsmall().icon(IconName::Plus).tooltip("Add an analysis, or steps of a value").dropdown_menu(move |menu, _, _| {
            let menu = Kind::ALL.iter().fold(menu, |menu, k| {
                let weak = weak.clone();
                menu.item(PopupMenuItem::new(format!("{}: {}", k.name(), k.note())).on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.add_analysis(*k, window, cx));
                }))
            });
            let weak = weak.clone();
            menu.separator().item(PopupMenuItem::new("Steps: repeat for several values of a part").on_click(move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| this.add_steps(window, cx));
            }))
        });
        let none = self.stage.ed.schematic().analyses.is_empty();
        h_flex()
            .id("chips")
            .flex_1()
            .min_w_0()
            .gap_1()
            .overflow_x_scroll()
            .children(analyses)
            .children(steps)
            .child(div().flex_none().child(add))
            .when(none, |d| d.child(div().text_xs().text_color(theme.muted_foreground).whitespace_nowrap().child("Add an analysis")))
    }

    /// The fields of the open analysis.
    pub(super) fn render_form(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let open = self.sim.form.open?;
        let fields = self.form_fields();
        let sources = setup::sources(&mut self.stage.ed);
        let nets = setup::named_nets(&mut self.stage.ed);
        let theme = cx.theme();
        let wrong = self.sim.form.wrong.clone();
        let cells = fields.into_iter().map(|f| {
            let key = f.key;
            let menu = |all: Vec<(String, String)>, button: Button, cx: &Context<Self>| {
                let (weak, now) = (cx.weak_entity(), f.text.clone());
                button.dropdown_menu(move |menu, _, _| {
                    all.iter().fold(menu.scrollable(true).max_h(px(320.)), |menu, (shown, value)| {
                        let (weak, value) = (weak.clone(), value.clone());
                        menu.item(PopupMenuItem::new(shown.clone()).checked(value == now).on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.apply_form(window, cx);
                                this.set_form(key, &value, window, cx);
                            });
                        }))
                    })
                })
            };
            let same = |all: &[String]| all.iter().map(|s| (s.clone(), s.clone())).collect::<Vec<_>>();
            let input = self.sim.form.inputs.iter().find(|i| i.0 == key).map(|i| i.1.clone());
            let bad = wrong.as_ref().is_some_and(|w| w.0 == key);
            let wide = match (open, key) { (Open::Steps(_), "values") => 260., (_, "what" | "what2" | "input" | "output") => 88., _ => 74. };
            let field = match (f.offer, input) {
                (Offer::Of(all), _) => {
                    let shown = all.iter().find(|c| c.1 == f.text).map_or("", |c| c.0);
                    menu(all.iter().map(|c| (c.0.to_string(), c.1.to_string())).collect(), Button::new(SharedString::from(format!("choice-{key}"))).outline().small().dropdown_caret(true).label(shown), cx).into_any_element()
                }
                (offer, Some(i)) => {
                    let input = Input::new(&i).small().when(!f.unit.is_empty(), |i| i.suffix(div().text_xs().text_color(theme.muted_foreground).child(f.unit)));
                    let input = mono().w(px(wide)).child(if bad { input.border_color(theme.danger) } else { input });
                    let more = match offer { Offer::Sources => same(&sources), Offer::Nets => nets.iter().map(|n| (n.clone(), format!("v({n})"))).collect(), _ => Vec::new() };
                    h_flex().gap_0p5().child(input).when(!more.is_empty(), |d| d.child(menu(more, Button::new(SharedString::from(format!("more-{key}"))).ghost().xsmall().icon(IconName::ChevronDown), cx))).into_any_element()
                }
                _ => div().into_any_element(),
            };
            h_flex().gap_1p5().when(!f.label.is_empty(), |d| d.child(div().text_xs().text_color(theme.muted_foreground).child(f.label))).child(field)
        }).collect::<Vec<_>>();
        let note = match (wrong, open) {
            (Some((_, why)), _) => Some(div().text_xs().text_color(theme.danger).child(why)),
            (None, Open::Steps(_)) => Some(div().text_xs().text_color(theme.muted_foreground).child("Every analysis runs once for each value")),
            _ => None,
        };
        Some(
            h_flex()
                .key_context("SchematicField")
                .flex_none()
                .flex_wrap()
                .min_h(px(40.))
                .px_3()
                .py_1()
                .gap_x_3()
                .gap_y_1()
                .bg(theme.popover)
                .border_b_1()
                .border_color(theme.border)
                .children(cells)
                .children(note)
                .child(div().flex_1())
                .child(h_flex().flex_none().child(Button::new("remove-analysis").ghost().xsmall().icon(IconName::Trash).tooltip("Remove it").on_click(cx.listener(|this, _, window, cx| this.remove_open(window, cx)))).child(Button::new("close-form").ghost().xsmall().icon(IconName::X).tooltip("Close the fields").on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx))))),
        )
    }

    pub fn toggle_panel(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.panel = (self.panel != Some(tab)).then_some(tab);
        cx.notify();
    }

    pub(super) fn render_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.panel?;
        let troubles = self.troubles();
        let body = match panel {
            Tab::Curves => self.render_curves(cx).into_any_element(),
            Tab::Problems => self.render_problems(cx).into_any_element(),
            Tab::Log => self.render_log(cx).into_any_element(),
        };
        let tools = (panel == Tab::Curves).then(|| self.render_curve_tools(cx));
        let theme = cx.theme();
        let tab = |id: &'static str, label: String, tab: Tab| {
            let on = panel == tab;
            div()
                .id(id)
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .border_b_2()
                .border_color(if on { theme.primary } else { gpui::transparent_black() })
                .text_color(if on { theme.foreground } else { theme.muted_foreground })
                .hover(|d| d.text_color(theme.foreground))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel = Some(tab);
                    cx.notify();
                }))
        };
        let count = troubles.len();
        let head = h_flex()
            .h(px(32.))
            .flex_none()
            .px_2()
            .gap_1()
            .text_sm()
            .border_b_1()
            .border_color(theme.border)
            .when(self.plots.waves.results.is_some(), |d| d.child(tab("tab-curves", "Curves".into(), Tab::Curves)))
            .child(tab("tab-problems", if count > 0 { format!("Problems {count}") } else { "Problems".into() }, Tab::Problems))
            .when(self.sim.done.is_some(), |d| d.child(tab("tab-log", "Log".into(), Tab::Log)))
            .map(|d| match tools {
                Some(t) => d.child(div().w(px(8.))).child(t),
                None => d.child(div().flex_1()),
            })
            .child(Button::new("close-panel").ghost().xsmall().icon(IconName::X).tooltip("Close this panel").on_click(cx.listener(|this, _, _, cx| {
                this.plots.closed = true;
                this.panel = None;
                cx.notify();
            })));
        Some(v_flex().size_full().bg(theme.background).border_t_1().border_color(theme.border).child(head).child(div().flex_1().min_h_0().child(body)).into_any_element())
    }

    fn render_problems(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let troubles = self.troubles();
        let theme = cx.theme();
        let missing = self.sim.missing().map(|u| {
            v_flex()
                .m_2()
                .p_3()
                .gap_2()
                .rounded(theme.radius)
                .bg(theme.popover)
                .border_1()
                .border_color(theme.primary.opacity(0.5))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(u.what.clone()))
                .child(div().text_color(theme.muted_foreground).child(u.install.clone()))
                .child(div().text_color(theme.muted_foreground).child("Drawing, the SPICE text and the checks work without it."))
                .child(h_flex().child(Button::new("look-again").outline().small().label("Look again").on_click(cx.listener(|this, _, window, cx| this.look_again(window, cx)))).when(self.sim.simulator.name() != "ohmic", |d| d.gap_2().child(Button::new("use-ohmic").primary().small().label("Use Ohmic, which is built in").on_click(cx.listener(|this, _, window, cx| this.use_simulator(Arc::new(solder_core::spice::Ohmic), window, cx))))))
        });
        let failed = self.sim.failed.clone().filter(|_| troubles.is_empty());
        let empty = missing.is_none() && troubles.is_empty() && failed.is_none();
        v_flex()
            .id("circuit-problems")
            .size_full()
            .overflow_y_scroll()
            .p_1()
            .text_sm()
            .children(missing)
            .children(troubles.into_iter().enumerate().map(|(i, t)| {
                let c = if t.severity == Severity::Error { theme.danger } else { theme.warning };
                let (place, goes) = (t.place.clone(), !matches!(t.place, Place::Nowhere));
                h_flex()
                    .id(("trouble", i))
                    .items_start()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .rounded(theme.radius)
                    .when(goes, |d| d.cursor_pointer().hover(|d| d.bg(theme.list_hover)).on_click(cx.listener(move |this, _, window, cx| this.go(&place, window, cx))))
                    .child(div().mt(px(7.)).flex_none().size(px(7.)).rounded_full().bg(c))
                    .child(v_flex().flex_1().min_w_0().child(t.message).children(t.detail.map(|d| mono().text_xs().text_color(theme.muted_foreground).child(d))))
                    .children(t.needs.map(|p| {
                        let label = match p { Permission::Programs => "Allow programs", Permission::File(_) => "Allow files outside its folder" };
                        Button::new(("allow", i)).outline().xsmall().label(label).tooltip("Until you close this file. Only for circuits from people you trust").on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.allow(&p, window, cx);
                        }))
                    }))
            }))
            .children(failed.map(|f| div().p_2().child(f)))
            .when(empty, |d| d.child(div().p_2().text_color(theme.muted_foreground).child("No problems in this circuit")))
    }

    fn render_log(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The end says how it went, and very long logs would only slow the window down.
        let log = self.sim.done.as_ref().map(|d| d.results.log.lines().rev().take(1000).map(String::from).collect::<Vec<_>>()).unwrap_or_default();
        let theme = cx.theme();
        div().id("simulator-log").size_full().overflow_y_scroll().p_3().child(mono().text_xs().text_color(theme.muted_foreground).children(log.into_iter().rev().map(|l| div().min_h(px(16.)).child(l))))
    }
}
