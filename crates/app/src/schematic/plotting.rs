//! The waveform panel: what the mouse does on it, and what a click on the drawing plots. The
//! curves themselves are in [`super::waves`].

use super::probe::{Probe, probe};
use super::waves::{self, Waves};
use super::{Happened, Schem, Tab, Tool, setup};
use gpui::{AppContext as _, Bounds, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, ScrollDelta, ScrollEvent, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use solder_core::schematic::edit::Hit;
use solder_core::schematic::netlist::Target;
use solder_core::spice::{PlotKind, value};
use solder_core::spice::measure::Measure;
use std::cell::Cell;
use std::rc::Rc;

/// Room for the numbers beside the plots, and for those of the shared axis under them.
pub const LEFT: f32 = 62.;
pub const RIGHT: f32 = 10.;
pub const TOP: f32 = 8.;
pub const BOTTOM: f32 = 22.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    /// Chooses a part of the axis, from this place to the pointer.
    Range(f64),
    Cursor(usize),
    /// Moves along the axis: the range at the start, and where the pointer was.
    Slide((f64, f64), f64),
}

type Table = Vec<(Measure, String)>;
/// The version of the curves, the trace, and what is in sight.
type Key = (u64, u32, (u64, u64));

/// More points than this are measured away from the window, which would stutter while zooming.
const MANY: usize = 100_000;

pub struct Plots {
    pub waves: Waves,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The pointer, in pixels of the panel.
    pub mouse: Option<(f32, f32)>,
    pub drag: Option<Drag>,
    /// The trace whose measurements show, by its id.
    pub picked: Option<u32>,
    /// The curve under the pointer.
    pub near: Option<usize>,
    pub typed: Entity<InputState>,
    /// Why the last trace could not be added.
    pub wrong: Option<String>,
    /// The first net of a difference.
    pub against: Option<String>,
    /// The user closed the panel, so a run after a change leaves it closed.
    pub closed: bool,
    measured: Option<(Key, Table)>,
    measuring: Task<()>,
    _typed: Subscription,
}

impl Plots {
    pub fn new(window: &mut Window, cx: &mut Context<Schem>) -> Self {
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder("v(out)-v(in)"));
        let _typed = cx.subscribe_in(&typed, window, |this, input, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let text = input.read(cx).value().to_string();
                if !text.trim().is_empty() && this.plot_text(&text, cx) {
                    input.update(cx, |i, cx| i.set_value("", window, cx));
                }
            }
            InputEvent::Change => {
                this.plots.wrong = None;
                cx.notify();
            }
            _ => {}
        });
        Self { waves: Waves::default(), bounds: Rc::default(), mouse: None, drag: None, picked: None, near: None, typed, wrong: None, against: None, closed: false, measured: None, measuring: Task::ready(()), _typed }
    }

    /// The width of the plots in pixels, which is also how many points they need.
    pub fn wide(&self) -> f32 {
        let w = f32::from(self.bounds.get().size.width) - LEFT - RIGHT;
        if w > 10. { w } else { 800. }
    }
    pub fn high(&self) -> f32 {
        (f32::from(self.bounds.get().size.height) - TOP - BOTTOM).max(20.)
    }
    fn part(&self, x: f32) -> f64 {
        ((x - LEFT) / self.wide()) as f64
    }
    /// The place of the pointer on the axis, if it is on the plots.
    pub fn pointed(&self) -> Option<f64> {
        let part = self.part(self.mouse?.0);
        (0. ..=1.).contains(&part).then(|| self.waves.unplace(part))
    }
    /// The plot at a height, and the place in it from 0 at the bottom to 1 at the top.
    fn pane_at(&self, y: f32) -> Option<(waves::Pane, f64)> {
        let panes = self.waves.panes();
        let places = waves::stack(&panes, self.high());
        panes.into_iter().zip(places).find(|(_, (top, h))| (*top..=top + h).contains(&(y - TOP))).map(|(p, (top, h))| (p, 1. - ((y - TOP - top) / h) as f64))
    }
    /// Where values beside the traces are taken: at the pointer, or else at the first cursor.
    pub fn reads_at(&self) -> Option<f64> {
        self.pointed().or(self.waves.cursors[0])
    }
    pub fn picked(&self) -> Option<&waves::Trace> {
        let all = &self.waves.traces;
        all.iter().find(|t| Some(t.id) == self.picked).or(all.first())
    }
    /// The cursors in words: A, B, and between them.
    pub fn cursor_words(&self) -> Vec<(&'static str, String)> {
        let unit = self.waves.axis().1;
        let [a, b] = self.waves.cursors;
        let mut out = Vec::new();
        out.extend(a.map(|a| ("A", value::show(a, unit))));
        out.extend(b.map(|b| ("B", value::show(b, unit))));
        if let (Some(a), Some(b)) = (a, b) {
            let d = b - a;
            out.push(("B - A", value::show(d, unit)));
            if unit == "s" && d != 0. {
                out.push(("1 / (B - A)", value::show(1. / d.abs(), "Hz")));
            }
        }
        out
    }
}

impl Schem {
    /// A new result: the curves follow, and somebody who has none gets the first ones.
    pub(super) fn show_curves(&mut self, results: std::sync::Arc<solder_core::spice::Results>) {
        self.plots.waves.show(results);
        self.suggest_curves();
        self.plots.near = None;
    }
    pub(super) fn suggest_curves(&mut self) {
        let names: Vec<String> = setup::signals(&mut self.stage.ed).iter().map(|n| format!("v({n})")).collect();
        self.plots.waves.suggest(&names);
    }
    pub fn open_kind(&mut self, kind: PlotKind, cx: &mut Context<Self>) {
        self.plots.waves.open(kind);
        self.suggest_curves();
        cx.notify();
    }

    /// Measurements of the chosen trace over what is in sight. With steps, from the first to the
    /// last. The ones before stay until those of a long curve are ready.
    pub fn measurements(&mut self, cx: &mut Context<Self>) -> Table {
        let p = &self.plots;
        let Some(id) = p.picked().map(|t| t.id) else { return Vec::new() };
        let (a, b) = p.waves.range();
        let key = (p.waves.version, id, (a.to_bits(), b.to_bits()));
        let old = p.measured.as_ref().map(|m| (m.0, m.1.clone()));
        if let Some((k, table)) = &old && *k == key {
            return table.clone();
        }
        let of: Vec<usize> = (0..p.waves.curves.len()).filter(|c| {
            let c = &p.waves.curves[*c];
            p.waves.traces[c.trace].id == id && !c.phase
        }).collect();
        let Some(first) = of.first() else { return Vec::new() };
        let many = p.waves.curves[*first].x.len() > MANY;
        let work = (p.waves.measuring(*first), of.last().filter(|_| of.len() > 1).map(|c| p.waves.measuring(*c)));
        let work = move || both(work.0(), work.1.map(|w| w()).unwrap_or_default());
        if !many {
            let table = work();
            self.plots.measured = Some((key, table.clone()));
            return table;
        }
        // Marked as done at once, so that the next picture does not start it again.
        let shown = old.filter(|o| o.0.1 == id).map(|o| o.1).unwrap_or_default();
        self.plots.measured = Some((key, shown.clone()));
        self.plots.measuring = cx.spawn(async move |this, cx| {
            let table = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |this, cx| {
                this.plots.measured = Some((key, table));
                cx.notify();
            });
        });
        shown
    }

    // ---- From the drawing ----

    /// What a click with the probe plots. For a net at a pin it is the voltage, but the pins of a
    /// transistor have currents of their own.
    pub fn probed(&mut self, hit: Hit) -> Option<Probe> {
        let (part, pin) = match hit {
            Hit::Part(id) => (id, None),
            Hit::Pin { part, pin, .. } => (part, Some(pin)),
            _ => return self.net_probe(hit),
        };
        let name = self.full_name(Target::Part(part))?;
        let p = self.stage.ed.sheet().part(part)?;
        let symbol = self.stage.ed.library().get(&p.symbol)?;
        let pin = pin.and_then(|n| symbol.pins.get(n)).map(|p| p.name.clone());
        match probe(&name, pin.as_deref()) {
            Some(p) => Some(p),
            None => self.net_probe(hit),
        }
    }
    fn net_probe(&mut self, hit: Hit) -> Option<Probe> {
        let net = self.stage.net_of(hit)?;
        let sheet = self.stage.ed.sheet_index();
        let curve = self.net_curve(net).filter(|c| c.starts_with("bus("));
        curve.map(Probe::Bus).or_else(|| self.full_name(Target::Net { sheet, net }).map(Probe::Net))
    }

    pub(super) fn plot(&mut self, hit: Hit, against: bool, cx: &mut Context<Self>) {
        let Some(probe) = self.probed(hit) else {
            self.said = Some("There is no single current through this part. Click one of its pins or a wire".into());
            return;
        };
        let text = match (probe, self.plots.against.take()) {
            (Probe::Net(n), _) if against => {
                self.said = Some(format!("Now click another net to plot its voltage against {n}").into());
                self.plots.against = Some(n);
                return cx.notify();
            }
            (Probe::Net(n), Some(other)) if n != other => format!("v({n},{other})"),
            (Probe::Net(n), _) => format!("v({n})"),
            (Probe::Current(text) | Probe::Bus(text), _) => text,
        };
        self.said = None;
        if !self.plot_text(&text, cx) {
            self.said = self.plots.wrong.clone().map(Into::into);
        }
    }

    /// Adds a trace, or takes it away if it is there.
    pub fn plot_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.plots.waves.results.is_none() {
            // It shows after the next run.
            let _ = self.plots.waves.toggle(text);
            self.said = Some(format!("{text} shows as soon as you press Run").into());
            cx.notify();
            return true;
        }
        self.panel = Some(Tab::Curves);
        let done = self.plots.waves.toggle(text);
        if done == Ok(true) {
            self.plots.picked = self.plots.waves.traces.last().map(|t| t.id);
        }
        self.plots.wrong = done.clone().err();
        cx.notify();
        done.is_ok()
    }

    /// Lights in the drawing what a trace is about.
    pub fn light(&mut self, text: Option<&str>, cx: &mut Context<Self>) {
        self.lit = text.and_then(|t| waves::about(t).into_iter().find_map(|(net, name)| self.find_named(net, &name)));
        cx.notify();
    }
    /// A net or part of the open sheet by its name in the simulator.
    fn find_named(&mut self, net: bool, name: &str) -> Option<Target> {
        let n = self.stage.ed.netlist();
        let sheet = self.stage.ed.sheet_index();
        let same = |n: Option<String>| n.is_some_and(|n| n.eq_ignore_ascii_case(name));
        if net {
            let count = n.connections[sheet].nets.len();
            return (0..count).map(|net| Target::Net { sheet, net }).find(|t| same(self.full_name(*t)));
        }
        let ids: Vec<u32> = self.stage.ed.sheet().parts.iter().map(|p| p.id).collect();
        ids.into_iter().map(Target::Part).find(|t| same(self.full_name(*t)))
    }

    // ---- On the plots ----

    fn on_plots(&self, p: gpui::Point<Pixels>) -> (f32, f32) {
        let p = p - self.plots.bounds.get().origin;
        (p.x.into(), p.y.into())
    }
    pub fn plots_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (x, y) = self.on_plots(e.position);
        self.plots.mouse = Some((x, y));
        let part = self.plots.part(x);
        let (wide, high) = (self.plots.wide() as f64, self.plots.high());
        let waves = &mut self.plots.waves;
        self.plots.drag = if e.button != MouseButton::Left || y > high + TOP {
            Some(Drag::Slide(waves.range(), part))
        } else if e.click_count == 2 {
            waves.show_all();
            // The first click of the two was no wish for a cursor.
            waves.cursors[usize::from(e.modifiers.shift)] = None;
            None
        } else {
            waves.cursor_near(part, 6. / wide).map(Drag::Cursor).or(Some(Drag::Range(part)))
        };
        cx.notify();
    }
    pub fn plots_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (x, y) = self.on_plots(e.position);
        self.plots.mouse = Some((x, y));
        let part = self.plots.part(x);
        let at = self.plots.waves.unplace(part.clamp(0., 1.));
        match self.plots.drag {
            Some(Drag::Cursor(i)) => self.plots.waves.put_cursor(at, i == 1),
            Some(Drag::Slide(start, from)) => self.plots.waves.slide(start, from - part),
            _ => {}
        }
        let columns = self.plots.wide() as usize;
        self.plots.near = self.plots.pane_at(y).filter(|_| self.plots.drag.is_none()).and_then(|(pane, up)| self.plots.waves.nearest(&pane, (part, up), columns, 0.06));
        cx.notify();
    }
    pub fn plots_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let part = self.plots.part(self.on_plots(e.position).0).clamp(0., 1.);
        if let Some(Drag::Range(from)) = self.plots.drag.take() {
            let moved = (part - from).abs() * self.plots.wide() as f64;
            let waves = &mut self.plots.waves;
            if moved < 5. {
                waves.put_cursor(waves.unplace(part), e.modifiers.shift);
                if let Some(near) = self.plots.near {
                    self.plots.picked = Some(waves.traces[waves.curves[near].trace].id);
                }
            } else {
                let (a, b) = (waves.unplace(from.min(part).max(0.)), waves.unplace(from.max(part)));
                waves.set_range(a, b);
            }
        }
        cx.notify();
    }
    /// A drag that ended beside the plots.
    pub fn plots_up_outside(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.plots.drag.is_some() {
            self.plots_up(e, window, cx);
            self.plots_left(cx);
        }
    }
    pub fn plots_left(&mut self, cx: &mut Context<Self>) {
        if self.plots.drag.is_none() {
            (self.plots.mouse, self.plots.near) = (None, None);
            cx.notify();
        }
    }
    pub fn plots_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (x, y) = self.on_plots(e.position);
        let (dx, dy) = match e.delta {
            ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
            ScrollDelta::Lines(d) => (d.x * 30., d.y * 30.),
        };
        let wide = self.plots.wide();
        let factor = (-dy.clamp(-90., 90.) as f64 * 0.006).exp();
        if e.modifiers.alt || x < LEFT {
            if let Some((pane, up)) = self.plots.pane_at(y) {
                self.plots.waves.zoom_height(&pane, up, factor, wide as usize);
            }
        } else if dx.abs() > dy.abs() || e.modifiers.shift {
            let by = if dx.abs() > dy.abs() { dx } else { dy };
            let range = self.plots.waves.range();
            self.plots.waves.slide(range, -(by / wide) as f64);
        } else {
            let at = self.plots.part(x).clamp(0., 1.);
            self.plots.waves.zoom(at, factor);
        }
        cx.notify();
    }
    pub fn plots_pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.plots.part(self.on_plots(e.position).0).clamp(0., 1.);
        self.plots.waves.zoom(at, 1. / (1. + e.delta as f64).max(0.2));
        cx.notify();
    }

    /// Clicks on the drawing plot from now on, or no longer.
    pub fn toggle_probe(&mut self, cx: &mut Context<Self>) {
        let on = matches!(self.stage.tool, Tool::Probe);
        self.stage.idle();
        self.stage.tool = if on { Tool::Select } else { Tool::Probe };
        self.plots.against = None;
        self.said = None;
        cx.notify();
    }

    pub fn export_curves(&mut self, cx: &mut Context<Self>) {
        let text = cx.background_executor().spawn({
            let csv = self.plots.waves.csv();
            async move { Some(csv()) }
        });
        cx.emit(Happened::Export { name: "curves.csv", text: Cell::new(Some(text)) });
    }
}

/// The measurements of the first and the last step beside each other.
fn both(first: Table, last: Table) -> Table {
    first.into_iter().map(|(m, text)| match last.iter().find(|l| l.0 == m) {
        Some((_, l)) if *l != text => (m, format!("{text} … {l}")),
        _ => (m, text),
    }).collect()
}
