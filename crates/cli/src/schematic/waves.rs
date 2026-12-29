//! The curves of a simulation: which ones, over what, the cursors and the measurements.

use super::card::{Card, HELP};
use super::graph::{Curve, Shown};
use super::simulate::word;
use super::{Doc, Pane};
use crate::app::{App, Prompt, Tone};
use crate::picker::{Item, Pick};
use crate::view::{self, SILK};
use anyhow::Result;
use solder_core::schematic::nets;
use solder_core::schematic::netlist::{Netlist, Target};
use solder_core::spice::measure::{self, Measure};
use solder_core::spice::{Data, Plot, PlotKind, Results, expression, text, value};
use std::sync::Arc;
use termite::widget_api::WidgetInput;
use termite::{Color, KeySymbol, Modifiers, PointerButton, PointerKind, Session};

/// So many curves can still be told apart.
const MOST: usize = 7;

#[derive(Default)]
pub struct Waves {
    /// Expressions such as `v(out)`, the same for all analyses.
    chosen: Vec<String>,
    /// Whether the user chose them. Otherwise they follow the names in the drawing.
    own: bool,
    kind: Option<PlotKind>,
    at: usize,
    /// None shows everything.
    range: Option<(f64, f64)>,
    log: Option<bool>,
    a: Option<f64>,
    b: Option<f64>,
    table: bool,
    /// Computed from the results, and again when something above changes.
    made: Option<Arc<Vec<Curve>>>,
}

/// The analyses that give curves, in the order of the results.
fn kinds(r: &Results) -> Vec<PlotKind> {
    let mut out = Vec::new();
    for p in r.plots.iter().filter(|p| p.axis.as_ref().is_some_and(|a| a.data.len() > 1)) {
        if !out.contains(&p.kind) {
            out.push(p.kind);
        }
    }
    out
}

impl Waves {
    /// After a simulation. Zoom and cursors stay, for a comparison with the last one.
    pub fn renew(&mut self, results: &Results, usual: impl Fn(&Plot) -> Vec<String>) {
        self.made = None;
        let kinds = kinds(results);
        if self.kind.is_none_or(|k| !kinds.contains(&k)) {
            self.kind = kinds.iter().copied().find(|k| *k == PlotKind::Tran).or(kinds.first().copied());
            self.whole();
        }
        if !self.own {
            self.chosen = results.plots.iter().find(|p| Some(p.kind) == self.kind).map(usual).unwrap_or_default();
        }
        self.at = self.at.min(self.chosen.len().saturating_sub(1));
    }

    fn whole(&mut self) {
        (self.range, self.log, self.a, self.b) = (None, None, None, None);
    }

    fn plots<'a>(&self, r: &'a Results) -> Vec<&'a Plot> {
        r.plots.iter().filter(|p| Some(p.kind) == self.kind && p.axis.is_some()).collect()
    }

    /// Both ends of the axis over all steps.
    fn ends(&self, r: &Results) -> Option<(f64, f64)> {
        let all = self.plots(r).into_iter().filter_map(|p| p.axis.as_ref()).flat_map(|a| [a.data.real(0), a.data.real(a.data.len().saturating_sub(1))]).flatten();
        let (from, to) = all.fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v), a.1.max(v)));
        (to > from).then_some((from, to))
    }

    fn log(&self, r: &Results) -> bool {
        let Some((from, to)) = self.ends(r) else { return false };
        let usual = matches!(self.kind, Some(PlotKind::Ac | PlotKind::Noise)) && to > from * 9.;
        from > 0. && self.log.unwrap_or(usual)
    }

    fn curves(&mut self, r: &Results) -> Arc<Vec<Curve>> {
        if let Some(made) = &self.made {
            return made.clone();
        }
        let mut out = Vec::new();
        for p in self.plots(r) {
            let Some(x) = p.axis.as_ref().map(|a| Arc::new(a.data.magnitudes())) else { continue };
            let step: String = p.step.iter().map(|(n, v)| format!(", {n}={}", value::format_with(*v, 4))).collect();
            for (of, text) in self.chosen.iter().enumerate() {
                // Another analysis can have it: a current is not in each one.
                let Ok(v) = expression::evaluate(p, text) else { continue };
                // A response is a size and an angle.
                let parts = match v.data {
                    Data::Complex(_) if p.kind == PlotKind::Ac => [format!("db({text})"), format!("ph({text})")].iter().filter_map(|t| expression::evaluate(p, t).ok()).collect(),
                    _ => vec![v],
                };
                out.extend(parts.into_iter().map(|v| Curve { name: format!("{}{step}", v.name), of, unit: v.unit, y: v.data.magnitudes(), x: x.clone() }));
            }
        }
        // The angles of all below the sizes of all.
        out.sort_by_key(|c| c.unit == "°");
        let out = Arc::new(out);
        self.made = Some(out.clone());
        out
    }

    /// Measurements of each curve, and what lies between the cursors.
    fn lines(&mut self, r: &Results) -> Vec<(String, Option<usize>)> {
        let mut out = Vec::new();
        let unit = self.plots(r).first().and_then(|p| p.axis.as_ref()).map(|a| a.unit.clone()).unwrap_or_default();
        if let (Some(a), Some(b)) = (self.a, self.b) {
            let more = if unit == "s" && a != b { format!(" = {}", value::show(1. / (b - a).abs(), "Hz")) } else { String::new() };
            out.push((format!("B - A   {}{more}", value::show(b - a, &unit)), None));
            for c in self.curves(r).iter() {
                if let (Some(ya), Some(yb)) = (measure::value_at(&c.x, &c.y, a), measure::value_at(&c.x, &c.y, b)) {
                    out.push((c.name.clone(), Some(c.of)));
                    out.push((format!("  A {}  B {}  B-A {}", value::show(ya, &c.unit), value::show(yb, &c.unit), value::show(yb - ya, &c.unit)), None));
                }
            }
            out.push((String::new(), None));
        }
        for p in self.plots(r) {
            let step: String = p.step.iter().map(|(n, v)| format!(", {n}={}", value::format_with(*v, 4))).collect();
            // The one the keys are about comes first, because not all may fit.
            let n = self.chosen.len();
            for (of, text) in self.chosen.iter().enumerate().cycle().skip(self.at).take(n) {
                let Ok(v) = expression::evaluate(p, text) else { continue };
                // Of a response people want the gain in decibels, but the margins need all of it.
                let gain = matches!(v.data, Data::Complex(_)).then(|| expression::evaluate(p, &format!("db({text})")).ok()).flatten();
                let found: Vec<String> = Measure::ALL
                    .iter()
                    .filter_map(|m| {
                        let (n, unit) = m.of(p, gain.as_ref().filter(|_| !m.of_frequency()).unwrap_or(&v))?;
                        Some(format!("  {:<13}{}", m.name(), value::show(n, &unit)))
                    })
                    .collect();
                out.push((format!("{text}{step}"), Some(of)));
                out.extend(found.into_iter().map(|l| (l, None)));
            }
        }
        out
    }
}

impl Doc {
    /// How the simulator calls the net or the current at the cursor.
    fn here(&mut self) -> Option<String> {
        let c = self.ed.connections();
        let net = c.at(self.ed.sheet(), self.ed.library(), self.cursor).map(|n| c.nets[n].clone());
        let n = self.ed.netlist();
        // Inside a sheet, the name starts with the parts that led here.
        let path: String = self.above.iter().filter_map(|(_, part)| n.spice_name(*part)).map(|p| format!("{p}.")).collect();
        let done = self.done.as_ref()?;
        let known = |name: &str| done.results.plots.iter().find_map(|p| p.vector(name)).map(|v| v.name.clone());
        if let Some(net) = net {
            if !net.bits.is_empty() {
                // At a port, the net outside has another name.
                let bits: Option<Vec<String>> = net.bits.iter().map(|b| &c.nets[*b].name).map(|b| known(&format!("v({path}{b})")).or_else(|| known(&format!("v({b})")))).map(|v| Some(v?.trim_start_matches("v(").trim_end_matches(')').to_string())).collect();
                return Some(nets::curve(&path, &net.name, &bits?, nets::high(self.ed.sheet(), &net)));
            }
            return known(&format!("v({path}{})", net.name)).or_else(|| known(&format!("v({})", net.name)));
        }
        let part = *self.ed.selection.first().filter(|_| self.ed.selection.len() == 1)?;
        let name = n.spice_name(part)?.to_string();
        let first = name.chars().next()?;
        // Of a part inside a sheet, ngspice puts the letter of its kind first.
        let full = if path.is_empty() { name.clone() } else { format!("{first}.{path}{name}") };
        [format!("i({full})"), format!("@{full}[i]"), format!("@{full}[id]"), format!("@{full}[ic]")].iter().find_map(|t| known(t))
    }
}

impl App {
    /// Fills the widget from the last results.
    pub fn show_curves(&mut self) {
        let (mono, plain) = (self.screens.dots, self.desk.plain);
        let mut shown = Shown { mono, plain, ..Shown::default() };
        if let Some(doc) = self.desk.doc() {
            let Doc { done, waves, .. } = doc;
            match done.as_ref().filter(|d| !kinds(&d.results).is_empty()) {
                None => shown.hint = "No curves yet. F5 simulates.\nThey need an analysis over time (.tran), frequency (.ac) or a source (.dc): A in the drawing adds one.".into(),
                Some(d) => {
                    let r = &d.results;
                    let ends = waves.ends(r).unwrap_or((0., 1.));
                    shown.curves = waves.curves(r);
                    (shown.at, shown.range, shown.log) = (waves.at, waves.range.unwrap_or(ends), waves.log(r));
                    (shown.a, shown.b) = (waves.a, waves.b);
                    shown.unit = waves.plots(r).first().and_then(|p| p.axis.as_ref()).map(|a| a.unit.clone()).unwrap_or_default();
                    if waves.table {
                        shown.table = waves.lines(r);
                    }
                    if shown.curves.is_empty() {
                        shown.hint = "None of the chosen curves is in this analysis.\nl lists them all, a adds an expression such as v(out)-v(in).".into();
                    }
                }
            }
        }
        self.desk.graph.update(|g| g.shown = shown);
    }

    pub fn curves_title(&mut self) -> String {
        let Some(doc) = self.desk.doc() else { return " Curves ".into() };
        let old = doc.current().is_none();
        let Some(d) = &doc.done else { return " Curves ".into() };
        let Some(kind) = doc.waves.kind else { return " Curves ".into() };
        let title = doc.waves.plots(&d.results).first().map(|p| p.title.clone()).unwrap_or_default();
        format!(" Curves {}: {title}{} ", word(kind), if old { ", before the last change" } else { "" })
    }

    /// The line at the bottom while the keys go to the curves.
    pub fn curves_info(&mut self) -> Vec<(String, Color)> {
        let Some(doc) = self.desk.doc() else { return Vec::new() };
        let Doc { done, waves, .. } = doc;
        let Some(d) = done else { return Vec::new() };
        let unit = waves.plots(&d.results).first().and_then(|p| p.axis.as_ref()).map(|a| a.unit.clone()).unwrap_or_default();
        let mut out = Vec::new();
        for (name, at, ink) in [("A", waves.a, view::COPPER), ("B", waves.b, view::BLUE)] {
            if let Some(at) = at {
                out.push((format!("{name} {}  ", value::show(at, &unit)), ink));
            }
        }
        if let (Some(a), Some(b)) = (waves.a, waves.b) {
            let rate = if unit == "s" && a != b { format!(" = {}", value::show(1. / (b - a).abs(), "Hz")) } else { String::new() };
            out.push((format!("B-A {}{rate}  ", value::show(b - a, &unit)), SILK));
        }
        let (a, b, at) = (waves.a, waves.b, waves.at);
        for c in waves.curves(&d.results).iter().filter(|c| c.of == at).take(3) {
            let y = |x: Option<f64>| x.and_then(|x| measure::value_at(&c.x, &c.y, x));
            if let Some(ya) = y(a) {
                let more = y(b).map(|yb| format!(", B-A {}", value::show(yb - ya, &c.unit))).unwrap_or_default();
                out.push((format!("{} {}{more}  ", c.name, value::show(ya, &c.unit)), SILK));
            }
        }
        if out.is_empty() {
            out.push(("Left and Right move a cursor through the curves.".into(), view::DIM));
        }
        out
    }

    pub fn curves_input(&mut self, session: &mut Session) -> Result<()> {
        for input in self.desk.graph.update(|g| std::mem::take(&mut g.inputs)) {
            if self.desk.pane != Pane::Curves {
                self.settle_move();
                self.take_code();
                self.desk.pane = Pane::Curves;
            }
            match input {
                WidgetInput::Key { key, modifiers, .. } => self.curves_key(key, modifiers, session)?,
                WidgetInput::Pointer { column, kind, modifiers, .. } => {
                    let at = self.desk.graph.read(|g| g.value_at(column));
                    match kind {
                        PointerKind::Down(PointerButton::Left) | PointerKind::Drag(PointerButton::Left) => self.set_cursor(at, modifiers.shift),
                        PointerKind::Wheel { y, .. } if modifiers.shift => self.pan_curves(f64::from(y.signum()) * 0.1),
                        PointerKind::Wheel { x, y } if x == 0 => self.zoom_curves(if y < 0 { 0.8 } else { 1.25 }, Some(at)),
                        PointerKind::Wheel { x, .. } => self.pan_curves(f64::from(x.signum()) * 0.1),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn curves_key(&mut self, key: KeySymbol, modifiers: Modifiers, session: &mut Session) -> Result<()> {
        self.status = None;
        self.clear_confirm();
        if key == KeySymbol::Escape {
            return self.go_to_pane(Pane::Drawing, session);
        }
        if modifiers.control || self.desk.doc().is_none_or(|d| d.done.is_none()) {
            return Ok(());
        }
        let fast = if modifiers.shift { 10. } else { 1. };
        match key {
            KeySymbol::Left | KeySymbol::Character('h') => self.step_cursor(-fast),
            KeySymbol::Right | KeySymbol::Character('l') => self.step_cursor(fast),
            KeySymbol::Character('H') => self.step_cursor(-10.),
            KeySymbol::Character('L') => self.step_cursor(10.),
            KeySymbol::PageUp | KeySymbol::Character('<' | ',') => self.pan_curves(-0.5),
            KeySymbol::PageDown | KeySymbol::Character('>' | '.') => self.pan_curves(0.5),
            KeySymbol::Character('+' | '=') => self.zoom_curves(0.5, None),
            KeySymbol::Character('-' | '_') => self.zoom_curves(2., None),
            KeySymbol::Character('0') | KeySymbol::Home => self.waves(|w, _| w.range = None),
            KeySymbol::Up | KeySymbol::Character('k') => self.waves(|w, _| w.at = w.at.saturating_sub(1)),
            KeySymbol::Down | KeySymbol::Character('j') => self.waves(|w, _| w.at = (w.at + 1).min(w.chosen.len().saturating_sub(1))),
            KeySymbol::Character('b') => self.waves(|w, _| w.b = if w.a == w.b { None } else { w.a }),
            KeySymbol::Character('x') => self.waves(|w, r| {
                w.log = Some(!w.log(r));
                w.range = None;
            }),
            KeySymbol::Character('m') => self.waves(|w, _| w.table ^= true),
            KeySymbol::Character('d') | KeySymbol::Delete => self.waves(|w, _| {
                if w.at < w.chosen.len() {
                    w.chosen.remove(w.at);
                    (w.own, w.made) = (true, None);
                    w.at = w.at.min(w.chosen.len().saturating_sub(1));
                }
            }),
            KeySymbol::Character('a') => return self.ask(Prompt::AddCurve, session),
            KeySymbol::Character('s') => return self.list_curves(session),
            KeySymbol::Character('e') => return self.ask(Prompt::ExportCurves, session),
            KeySymbol::Character('c') => return self.toggle_curves(session),
            KeySymbol::Enter => self.show_curve_in_drawing(),
            KeySymbol::Character('?') => {
                self.go_to_pane(Pane::Drawing, session)?;
                if let Some(doc) = self.desk.doc() {
                    doc.card = Some(Card::Help(HELP.iter().position(|h| h.1.is_empty()).unwrap_or(0)));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn waves(&mut self, change: impl FnOnce(&mut Waves, &Results)) {
        if let Some(Doc { done: Some(d), waves, .. }) = self.desk.doc() {
            change(waves, &d.results);
        }
    }

    /// Tab: the curves over time, over frequency, and so on.
    pub fn next_analysis(&mut self, forward: bool) {
        self.waves(|w, r| {
            let all = kinds(r);
            let now = all.iter().position(|k| Some(*k) == w.kind).unwrap_or(0);
            if all.len() > 1 {
                w.kind = Some(all[(now + if forward { 1 } else { all.len() - 1 }) % all.len()]);
                w.made = None;
                w.whole();
            }
        });
    }

    fn set_cursor(&mut self, at: f64, second: bool) {
        self.waves(|w, r| {
            let Some(ends) = w.ends(r) else { return };
            let at = Some(at.clamp(ends.0, ends.1));
            if second { w.b = at } else { w.a = at }
        });
    }

    /// Moves the cursor by cells, and what is seen along with it.
    fn step_cursor(&mut self, by: f64) {
        let cells = f64::from(self.desk.graph.read(|g| g.cells()));
        self.waves(|w, r| {
            let Some(ends) = w.ends(r) else { return };
            let mut s = Shown { range: w.range.unwrap_or(ends), log: w.log(r), ..Shown::default() };
            let now = w.a.map_or(0.5, |a| s.place(a));
            let to = s.value(now + if w.a.is_some() { by / cells } else { 0. }).clamp(ends.0, ends.1);
            w.a = Some(to);
            let place = s.place(to);
            if !(0. ..=1.).contains(&place) {
                let shift = if place < 0. { place } else { place - 1. };
                s.range = shifted(&s, shift, ends);
                w.range = Some(s.range);
            }
        });
    }

    fn pan_curves(&mut self, by: f64) {
        self.waves(|w, r| {
            let Some((ends, range)) = w.ends(r).zip(w.range) else { return };
            w.range = Some(shifted(&Shown { range, log: w.log(r), ..Shown::default() }, by, ends));
        });
    }

    /// Around the mouse, the cursor, or the middle.
    fn zoom_curves(&mut self, by: f64, around: Option<f64>) {
        let mut far = false;
        self.waves(|w, r| {
            let Some(ends) = w.ends(r) else { return };
            let s = Shown { range: w.range.unwrap_or(ends), log: w.log(r), ..Shown::default() };
            let at = around.or(w.a).map(|a| s.place(a)).filter(|p| (0. ..=1.).contains(p)).unwrap_or(0.5);
            let (from, to) = (s.value(at - at * by).max(ends.0), s.value(at + (1. - at) * by).min(ends.1));
            // Below this, neighbouring points could no longer be told apart as numbers.
            far = to - from < (ends.1 - ends.0) * 1e-9;
            if !far {
                w.range = (from > ends.0 || to < ends.1).then_some((from, to));
            }
        });
        if far {
            self.say("This is as near as it gets.", Tone::Hint);
        }
    }

    /// All that the simulator computed, to be put on and off the curves.
    pub fn list_curves(&mut self, session: &mut Session) -> Result<()> {
        let Some(Doc { done: Some(d), waves, .. }) = self.desk.doc() else {
            self.say("There are no results yet. F5 simulates.", Tone::Hint);
            return Ok(());
        };
        let Some(p) = waves.plots(&d.results).first().copied() else { return Ok(()) };
        let mut all: Vec<_> = p.vectors.iter().filter(|v| !v.name.contains('#')).collect();
        // Voltages first, and what is inside of parts last.
        all.sort_by_key(|v| (v.name.starts_with('@'), v.unit != "V", v.name.contains('.')));
        let items = all.iter().map(|v| {
            let on = waves.chosen.iter().any(|c| c.eq_ignore_ascii_case(&v.name));
            Item::new(v.name.clone(), if on { "shown, Enter removes it" } else { v.unit.as_str() }, Pick::Curve(v.name.clone()))
        });
        let items = items.collect();
        self.pick("Curves", items, session)
    }

    /// Puts a curve on or takes it off.
    pub fn toggle_curve(&mut self, name: &str) {
        let mut said = None;
        self.waves(|w, _| {
            (w.own, w.made) = (true, None);
            if let Some(i) = w.chosen.iter().position(|c| c.eq_ignore_ascii_case(name)) {
                w.chosen.remove(i);
                w.at = w.at.min(w.chosen.len().saturating_sub(1));
                said = Some((format!("{name} is off the curves."), Tone::Plain));
            } else if w.chosen.len() >= MOST {
                said = Some((format!("{MOST} curves are enough to tell them apart. d in the curves removes one."), Tone::Hint));
            } else {
                w.chosen.push(name.into());
                w.at = w.chosen.len() - 1;
                said = Some((format!("{name} is on the curves."), Tone::Success));
            }
        });
        if let Some((text, tone)) = said {
            self.say(text, tone);
        }
    }

    /// Returns whether the expression was understood.
    pub fn add_curve(&mut self, text: &str) -> bool {
        let text = text.trim();
        let mut wrong = None;
        self.waves(|w, r| {
            let Some(p) = w.plots(r).first().copied() else { return };
            wrong = expression::evaluate(p, text).err();
        });
        if let Some(why) = wrong {
            self.say(why, Tone::Error);
            return false;
        }
        if !text.is_empty() && self.desk.doc().is_some_and(|d| !d.waves.chosen.iter().any(|c| c == text)) {
            self.toggle_curve(text);
        }
        true
    }

    /// `C` in the drawing: the net under the cursor, or the current of the part.
    pub fn curve_here(&mut self) {
        let Some(doc) = self.desk.doc() else { return };
        if doc.done.is_none() {
            return self.say("There are no results yet. F5 simulates.", Tone::Hint);
        }
        match doc.here() {
            Some(name) => {
                self.toggle_curve(&name);
                self.desk.curves = true;
            }
            None => self.say("There is no curve for this place. Go to a wire or pin for a voltage, or to a part for its current.", Tone::Hint),
        }
    }

    /// Enter on a curve marks its net or part.
    fn show_curve_in_drawing(&mut self) {
        let target = self.desk.doc().and_then(|d| target_of(&d.done.as_ref()?.netlist, d.waves.chosen.get(d.waves.at)?));
        match target {
            Some(t) => self.reveal(Some(t)),
            None => self.say("This curve is not one net or part of the drawing.", Tone::Hint),
        }
    }

    pub fn curves_file(&self) -> String {
        let Some(doc) = self.desk.docs.get(self.desk.at) else { return "curves.csv".into() };
        let kind = match doc.waves.kind {
            Some(PlotKind::Ac) => "ac",
            Some(PlotKind::Dc) => "dc",
            Some(PlotKind::Noise | PlotKind::NoiseTotal) => "noise",
            _ => "tran",
        };
        let stem = doc.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = doc.path.parent().unwrap_or(&self.project.root);
        let name = |i: usize| if i < 2 { format!("{stem}-{kind}.csv") } else { format!("{stem}-{kind}-{i}.csv") };
        (1..).map(name).find(|n| !folder.join(n).exists()).unwrap_or_default()
    }

    /// Writes the points of the chosen curves. Returns whether that worked.
    pub fn export_curves(&mut self, name: &str) -> bool {
        let name = if name.trim().is_empty() { self.curves_file() } else { name.trim().to_string() };
        let Some(Doc { done: Some(d), waves, path, .. }) = self.desk.doc() else { return true };
        let to = path.with_file_name(&name);
        let plain = std::path::Path::new(&name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !plain || to.exists() {
            let why = if plain { format!("{name} is there already. Type another name.") } else { "Type a name such as curves.csv. It goes beside the schematic.".into() };
            self.say(why, Tone::Error);
            return false;
        }
        let plots = waves.plots(&d.results);
        let mut out = String::new();
        for p in &plots {
            let curves: Vec<_> = waves.chosen.iter().filter_map(|t| expression::evaluate(p, t).ok()).collect();
            if plots.len() > 1 {
                let step: Vec<String> = p.step.iter().map(|(n, v)| format!("{n} = {}", value::format(*v))).collect();
                out += &format!("{}# {}, {}\n", if out.is_empty() { "" } else { "\n" }, p.title, step.join(", "));
            }
            out += &text::csv(p, &curves);
        }
        match std::fs::write(&to, out) {
            Ok(()) => {
                self.read_tree();
                self.say(format!("Wrote {}", self.relative(&to)), Tone::Success);
                true
            }
            Err(e) => {
                self.say(format!("Cannot write {name}: {e}"), Tone::Error);
                false
            }
        }
    }
}

fn shifted(s: &Shown, by: f64, ends: (f64, f64)) -> (f64, f64) {
    // Not further than the ends, with the same width.
    let whole = Shown { range: s.range, log: s.log, ..Shown::default() };
    let by = by.max(whole.place(ends.0).min(0.)).min((whole.place(ends.1) - 1.).max(0.));
    (s.value(by), s.value(1. + by))
}

/// The net or part of a plain name such as `v(out)` or `@r1[i]`.
fn target_of(n: &Netlist, name: &str) -> Option<Target> {
    let low = name.to_lowercase();
    let bus = low.strip_prefix("bus(").and_then(|t| t.split([',', ')']).next());
    if let Some(net) = low.strip_prefix("v(").and_then(|t| t.strip_suffix(')')).or(bus) {
        let net = n.connections.first()?.nets.iter().position(|x| x.name.eq_ignore_ascii_case(net))?;
        return Some(Target::Net { sheet: 0, net });
    }
    let part = low.strip_prefix("i(").and_then(|t| t.strip_suffix(')')).or_else(|| low.strip_prefix('@')?.split('[').next())?;
    n.part_named(part).map(Target::Part)
}
