//! Draws the curves of a simulation, with the list of traces and measurements beside them.

use super::*;
use crate::schematic::plotting::{Drag, LEFT, TOP};
use crate::schematic::waves::{self, NAMED_STEPS};
use crate::theme::{self, MONO};
use gpui::{App, Bounds, Hsla, PathBuilder, Pixels, Point, TextAlign, TextRun, fill, font, point, size};
use solder_core::spice::{PlotKind, value};
use std::sync::Arc;

struct Line {
    points: Arc<Vec<(f64, f64)>>,
    color: Hsla,
    strong: bool,
}
struct Frame {
    top: f32,
    high: f32,
    range: (f64, f64),
    log: bool,
    unit: String,
    lines: Vec<Line>,
    /// Where the curves are at the cursors and the pointer: place on the axis, value, colour.
    dots: Vec<(f64, f64, Hsla)>,
}
/// Everything one paint of the plots needs.
struct Plotted {
    frames: Vec<Frame>,
    axis: (f64, f64),
    log: bool,
    unit: String,
    wide: f32,
    high: f32,
    cursors: [Option<f64>; 2],
    pointer: Option<f64>,
    choice: Option<(f64, f64)>,
    grid: Hsla,
    muted: Hsla,
    text: Hsla,
    back: Hsla,
    accent: Hsla,
    second: Hsla,
}

struct Pen<'a> {
    window: &'a mut Window,
    cx: &'a mut App,
    origin: Point<Pixels>,
}

impl Pen<'_> {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Hsla) {
        let scale = self.window.scale_factor();
        let snap = |v: f32| (v * scale).round() / scale;
        let q = fill(Bounds::new(self.origin + point(px(snap(x)), px(snap(y))), size(px(w), px(h))), c);
        self.window.paint_quad(q);
    }
    fn dot(&mut self, x: f32, y: f32, r: f32, c: Hsla) {
        let area = Bounds::new(self.origin + point(px(x - r), px(y - r)), size(px(2. * r), px(2. * r)));
        self.window.paint_quad(fill(area, c).corner_radii(px(r)));
    }
    fn dashes(&mut self, x: f32, y: f32, long: f32, c: Hsla) {
        let mut d = 0.;
        while d < long {
            self.rect(x, y + d, 1., (long - d).min(4.), c);
            d += 7.;
        }
    }
    fn text(&mut self, x: f32, y: f32, align: TextAlign, c: Hsla, text: String, behind: Option<Hsla>) {
        if text.is_empty() {
            return;
        }
        let run = TextRun { len: text.len(), font: font(MONO), color: c, background_color: None, underline: None, strikethrough: None };
        let line = self.window.text_system().shape_line(text.into(), px(10.5), &[run], None);
        let shift = match align { TextAlign::Left => 0., TextAlign::Center => 0.5, TextAlign::Right => 1. };
        let at = self.origin + point(px(x) - line.width() * shift, px(y));
        if let Some(b) = behind {
            self.window.paint_quad(fill(Bounds::new(at - point(px(3.), px(0.)), size(line.width() + px(6.), px(14.))), b).corner_radii(px(3.)));
        }
        let _ = line.paint(at, px(14.), TextAlign::Left, None, self.window, self.cx);
    }
    fn line(&mut self, points: impl Iterator<Item = (f32, f32)>, width: f32, c: Hsla) {
        let mut path = PathBuilder::stroke(px(width));
        let (mut pen_down, mut any) = (false, false);
        for (x, y) in points {
            // Such as the decibels of nothing.
            if !y.is_finite() {
                pen_down = false;
                continue;
            }
            let at = self.origin + point(px(x), px(y));
            if pen_down {
                path.line_to(at);
                any = true;
            } else {
                path.move_to(at);
            }
            pen_down = true;
        }
        if any && let Ok(path) = path.build() {
            self.window.paint_path(path, c);
        }
    }
}

impl Plotted {
    fn x(&self, v: f64) -> f32 {
        LEFT + waves::place(v, self.axis.0, self.axis.1, self.log) as f32 * self.wide
    }
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let mut pen = Pen { window, cx, origin: bounds.origin };
        let bottom = TOP + self.high;
        let ticks = waves::ticks(self.axis.0, self.axis.1, (self.wide / 105.).max(2.) as usize, self.log);
        let apart = step_of(&ticks, self.log);
        for f in &self.frames {
            let top = TOP + f.top;
            let y = |v: f64| {
                let part = waves::place(v, f.range.0, f.range.1, f.log);
                // Far outside is enough, and larger numbers would break the path.
                top + (1. - part.clamp(-20., 21.)) as f32 * f.high
            };
            pen.rect(LEFT, top, self.wide, f.high, self.grid.opacity(0.12));
            let levels = waves::levels(f.range.0, f.range.1, (f.high / 24.).max(1.) as usize, f.log, &f.unit);
            let level_step = step_of(&levels, f.log);
            for (v, named) in &levels {
                let at = y(*v);
                pen.rect(LEFT, at, self.wide, 1., self.grid.opacity(if *v == 0. { 0.9 } else if *named { 0.45 } else { 0.2 }));
                if *named && at > top + 5. && at < top + f.high - 4. {
                    pen.text(LEFT - 6., at - 7., TextAlign::Right, self.muted, waves::tick_text(*v, level_step, &f.unit), None);
                }
            }
            for (v, named) in &ticks {
                pen.rect(self.x(*v), top, 1., f.high, self.grid.opacity(if *named { 0.45 } else { 0.2 }));
            }
            let area = Bounds::new(bounds.origin + point(px(LEFT), px(top)), size(px(self.wide), px(f.high)));
            let origin = pen.origin;
            let cx = &mut *pen.cx;
            pen.window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
                let mut pen = Pen { window, cx, origin };
                for l in f.lines.iter().filter(|l| !l.strong).chain(f.lines.iter().filter(|l| l.strong)) {
                    pen.line(l.points.iter().map(|p| (self.x(p.0), if p.1.is_finite() { y(p.1) } else { f32::NAN })), if l.strong { 2. } else { 1.4 }, l.color);
                }
                for (at, v, c) in &f.dots {
                    let (x, y) = (self.x(*at), y(*v));
                    pen.dot(x, y, 4.5, self.back);
                    pen.dot(x, y, 3., *c);
                }
            });
        }
        let last = LEFT + self.wide;
        for (v, _) in ticks.iter().filter(|t| t.1) {
            // The outer numbers stay whole.
            let at = self.x(*v).clamp(LEFT + 14., last - 22.);
            pen.text(at, bottom + 5., TextAlign::Center, self.muted, waves::tick_text(*v, apart, &self.unit), None);
        }
        if let Some((a, b)) = self.choice {
            let (a, b) = (LEFT + a as f32 * self.wide, LEFT + b as f32 * self.wide);
            pen.rect(a.min(b), TOP, (a - b).abs(), self.high, self.accent.opacity(0.13));
            pen.rect(a, TOP, 1., self.high, self.accent.opacity(0.7));
            pen.rect(b, TOP, 1., self.high, self.accent.opacity(0.7));
        }
        if let Some(p) = self.pointer {
            pen.dashes(self.x(p), TOP, self.high, self.muted.opacity(0.7));
        }
        for (i, (c, name)) in self.cursors.iter().zip(["A", "B"]).enumerate() {
            let Some(at) = c.filter(|c| (self.axis.0..=self.axis.1).contains(c)) else { continue };
            let color = if i == 0 { self.accent } else { self.second };
            pen.rect(self.x(at), TOP, 1., self.high, color);
            pen.text(self.x(at), TOP, TextAlign::Center, self.back, name.into(), Some(color));
        }
        if let Some(p) = self.pointer {
            pen.text(self.x(p).clamp(LEFT + 30., last - 30.), bottom + 5., TextAlign::Center, self.text, value::show(p, &self.unit), Some(self.back));
        }
    }
}

/// How far apart the lines of a grid are, for the digits of their numbers.
fn step_of(ticks: &[(f64, bool)], log: bool) -> f64 {
    if log && ticks.iter().any(|t| !t.1) {
        return 0.;
    }
    ticks.windows(2).map(|w| (w[1].0 - w[0].0).abs()).reduce(f64::min).unwrap_or(0.)
}

/// The colour of one step of a family: from strong to weak.
fn fade(c: Hsla, back: Hsla, step: usize, steps: usize) -> Hsla {
    if steps < 2 {
        return c;
    }
    let share = step as f32 / (steps - 1) as f32 * 0.62;
    let (a, b): (gpui::Rgba, gpui::Rgba) = (c.into(), back.into());
    let mix = |a: f32, b: f32| a + (b - a) * share;
    gpui::Rgba { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b), a: 1. }.into()
}

pub(super) fn kind_name(k: PlotKind) -> &'static str {
    match k {
        PlotKind::Tran => "Time",
        PlotKind::Ac => "Frequency",
        PlotKind::Dc => "Sweep",
        PlotKind::Noise => "Noise",
        _ => "Values",
    }
}

impl Schem {
    fn plotted(&self, cx: &App) -> Plotted {
        let theme = cx.theme();
        let p = &self.plots;
        let w = &p.waves;
        let (wide, high) = (p.wide(), p.high());
        let columns = wide as usize;
        let panes = w.panes();
        let steps = w.curves.iter().map(|c| c.step + 1).max().unwrap_or(1);
        let pointer = p.pointed().filter(|_| p.drag.is_none() && p.mouse.is_some_and(|m| m.1 < TOP + high));
        let frames = panes.iter().zip(waves::stack(&panes, high)).map(|(pane, (top, high))| {
            let color = |c: usize| fade(theme::probe(w.traces[w.curves[c].trace].color, cx), theme.background, w.curves[c].step, steps);
            let marks: Vec<f64> = w.cursors.iter().flatten().copied().chain(pointer).collect();
            // Dots on every curve of a large family would hide it.
            let dotted = pane.curves.iter().filter(|c| steps <= 4 || p.near == Some(**c));
            Frame {
                top,
                high,
                range: w.height(pane, columns),
                log: pane.log,
                unit: pane.unit.clone(),
                lines: pane.curves.iter().map(|c| Line { points: w.points(*c, columns), color: color(*c), strong: p.near == Some(*c) }).collect(),
                dots: dotted.flat_map(|c| marks.iter().filter_map(|at| Some((*at, w.value(*c, *at)?, color(*c)))).collect::<Vec<_>>()).collect(),
            }
        });
        Plotted {
            frames: frames.collect(),
            axis: w.range(),
            log: w.log_axis(),
            unit: w.axis().1.into(),
            wide,
            high,
            cursors: w.cursors,
            pointer,
            choice: match (p.drag, p.mouse) {
                (Some(Drag::Range(from)), Some(m)) => Some((from, (((m.0 - LEFT) / wide) as f64).clamp(0., 1.))),
                _ => None,
            },
            grid: theme.border,
            muted: theme.muted_foreground,
            text: theme.foreground,
            back: theme.background,
            accent: theme.primary,
            second: theme.chart_2,
        }
    }

    /// The buttons of the curves, in the head of the panel.
    pub(super) fn render_curve_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let w = &self.plots.waves;
        let probing = matches!(self.stage.tool, Tool::Probe);
        let kinds = w.kinds();
        let kind = w.kind;
        let tool = |id: &'static str, icon: IconName, tip: &'static str| Button::new(id).ghost().xsmall().icon(icon).tooltip(tip);
        let group = h_flex().p_0p5().gap_0p5().rounded(theme.radius).bg(theme.popover).children(kinds.iter().map(|k| {
            let k = *k;
            Button::new(("kind", k as usize)).ghost().xsmall().label(kind_name(k)).selected(kind == Some(k)).on_click(cx.listener(move |this, _, _, cx| this.open_kind(k, cx)))
        }));
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(!kinds.is_empty(), |d| d.child(group))
            .when(kind == Some(PlotKind::Tran), |d| {
                d.child(Button::new("spectrum").ghost().xsmall().label("FFT").selected(w.spectrum).tooltip("The frequencies in the signals").on_click(cx.listener(|this, _, _, cx| {
                    let on = !this.plots.waves.spectrum;
                    this.plots.waves.set_spectrum(on);
                    cx.notify();
                })))
            })
            .child(div().flex_1())
            .child(
                Button::new("probe")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Pipette)
                    .label("Probe")
                    .selected(probing)
                    .tooltip("Click nets and parts in the drawing to plot them (P)")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_probe(cx))),
            )
            .child(tool("all", IconName::Maximize, "Show everything (double-click)").disabled(!w.zoomed()).on_click(cx.listener(|this, _, _, cx| {
                this.plots.waves.show_all();
                cx.notify();
            })))
            .child(tool("export-curves", IconName::Download, "Export as CSV").disabled(w.curves.is_empty()).on_click(cx.listener(|this, _, _, cx| this.export_curves(cx))))
    }

    pub(super) fn render_curves(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let side = self.render_traces(cx);
        let plotted = self.plotted(cx);
        // From before the last change, like the numbers on the drawing.
        let stale = self.stale() && self.sim.run.is_none();
        let theme = cx.theme();
        let empty = self.plots.waves.curves.is_empty();
        let tip = self.render_near(cx);
        let (bounds, weak) = (self.plots.bounds.clone(), cx.weak_entity());
        let cursor = match (self.plots.drag, self.plots.mouse) {
            (Some(Drag::Slide(..)), _) => CursorStyle::ClosedHand,
            (Some(Drag::Cursor(_)), _) => CursorStyle::ResizeLeftRight,
            (_, Some(m)) if self.plots.waves.cursor_near(((m.0 - LEFT) / self.plots.wide()) as f64, 6. / self.plots.wide() as f64).is_some() => CursorStyle::ResizeLeftRight,
            _ => CursorStyle::Crosshair,
        };
        h_flex()
            .size_full()
            .items_start()
            .child(side)
            .child(
                div()
                    .id("curves")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .cursor(cursor)
                    .on_any_mouse_down(cx.listener(Self::plots_down))
                    .on_mouse_move(cx.listener(Self::plots_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::plots_up))
                    .on_mouse_up(MouseButton::Right, cx.listener(Self::plots_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::plots_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::plots_up_outside))
                    .on_mouse_up_out(MouseButton::Right, cx.listener(Self::plots_up_outside))
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        if !on {
                            this.plots_left(cx);
                        }
                    }))
                    .on_scroll(cx.listener(Self::plots_scroll))
                    .on_pinch(cx.listener(Self::plots_pinch))
                    .child(
                        canvas(
                            move |b, window, _| {
                                if bounds.replace(b).size != b.size {
                                    window.on_next_frame(move |_, cx| {
                                        let _ = weak.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            move |b, _, window, cx| {
                                if !empty {
                                    plotted.paint(b, window, cx);
                                }
                            },
                        )
                        .size_full()
                        .when(stale, |d| d.opacity(0.5)),
                    )
                    .when(empty, |d| {
                        d.child(
                            v_flex()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .text_color(theme.muted_foreground)
                                .child("Click Probe, then a net or a part in the drawing, or type an expression"),
                        )
                    })
                    .children(tip),
            )
    }

    /// The name and value of the curve under the pointer.
    fn render_near(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (w, (x, y)) = (&self.plots.waves, self.plots.mouse?);
        let c = &w.curves[self.plots.near?];
        let at = self.plots.pointed()?;
        let theme = cx.theme();
        let name = &w.traces[c.trace].text;
        let v = value::show(w.value(self.plots.near?, at)?, &c.unit);
        let label = if c.label.is_empty() { format!("{name}  {v}") } else { format!("{name}  {v}  at {}", c.label) };
        let wide = f32::from(self.plots.bounds.get().size.width);
        Some(
            div()
                .absolute()
                .map(|d| if x > wide - 260. { d.right(px(wide - x + 12.)) } else { d.left(px(x + 12.)) })
                .top(px((y - 30.).max(2.)))
                .px_2()
                .py_0p5()
                .rounded(theme.radius)
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .child(mono().text_xs().whitespace_nowrap().child(label)),
        )
    }

    /// The traces with their values, the line for expressions, cursors and measurements.
    fn render_traces(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let measurements = self.measurements(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let p = &self.plots;
        let w = &p.waves;
        let picked = p.picked().map(|t| t.id);
        let at = p.reads_at();
        let steps: Vec<&str> = {
            let mut all: Vec<_> = w.curves.iter().filter(|c| !c.label.is_empty()).map(|c| (c.step, c.label.as_str())).collect();
            all.sort();
            all.dedup();
            all.into_iter().map(|s| s.1).collect()
        };
        let rows = w.traces.iter().enumerate().map(|(i, t)| {
            let (id, text) = (t.id, t.text.clone());
            let trouble = w.trouble.get(&id).cloned();
            let color = theme::probe(t.color, cx);
            // In a family, the curve under the pointer speaks for its trace.
            let curve = p.near.filter(|n| w.curves[*n].trace == i).or_else(|| w.curves.iter().position(|c| c.trace == i));
            let value = curve.zip(at).and_then(|(c, at)| Some(value::show(w.value(c, at)?, &w.curves[c].unit)));
            let button = |name: &'static str, icon: IconName, tip: &'static str| Button::new((name, id as usize)).ghost().xsmall().icon(icon).tooltip(tip);
            h_flex()
                .id(("trace", id as usize))
                .group("trace")
                .h(px(24.))
                .flex_none()
                .px_1p5()
                .gap_1p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(picked == Some(id), |d| d.bg(theme.list_active))
                .hover(|d| d.bg(theme.list_hover))
                .when(!t.visible || trouble.is_some(), |d| d.opacity(0.5))
                .on_hover(cx.listener(move |this, on: &bool, _, cx| this.light(on.then_some(text.as_str()), cx)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.plots.picked = Some(id);
                    cx.notify();
                }))
                .child(div().w(px(12.)).h(px(3.)).flex_none().rounded_full().bg(color))
                .child(mono().flex_1().min_w_0().truncate().text_xs().child(t.text.clone()))
                .child(mono().flex_none().text_xs().text_color(muted).group_hover("trace", |d| d.invisible().absolute()).children(value))
                .child(
                    h_flex()
                        .flex_none()
                        .invisible()
                        .absolute()
                        .right(px(4.))
                        .group_hover("trace", |d| d.visible())
                        .bg(theme.list_hover)
                        .child(button("alone", IconName::ChartLine, if t.alone { "Back to the others of its unit" } else { "In a plot of its own" }).selected(t.alone).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.plots.waves.change(id, |t| t.alone = !t.alone);
                            cx.notify();
                        })))
                        .child(button("hide", if t.visible { IconName::Eye } else { IconName::EyeOff }, "Show or hide").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.plots.waves.change(id, |t| t.visible = !t.visible);
                            this.plots.near = None;
                            cx.notify();
                        })))
                        .child(button("drop", IconName::X, "Remove").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.plots.waves.remove(id);
                            this.plots.near = None;
                            this.light(None, cx);
                        }))),
                )
                .when_some(trouble, |d, why| d.tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(why.clone()).build(window, cx)))
                .into_any_element()
        }).collect::<Vec<_>>();
        let pair = |a: SharedString, b: String| h_flex().justify_between().gap_2().child(div().flex_none().text_color(muted).child(a)).child(mono().min_w_0().truncate().child(b));
        let section = || v_flex().px_1p5().pt_2().gap_0p5().text_xs().border_t_1().border_color(theme.border);
        let words = p.cursor_words();
        let has_cursors = !words.is_empty();
        let wrong = p.wrong.clone();
        let many = steps.len();
        v_flex()
            .key_context("SchematicField")
            .w(px(250.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(theme.border)
            .child(div().p_1p5().flex_none().child(mono().child(Input::new(&p.typed).small())))
            .children(wrong.map(|w| div().px_2().pb_1().text_xs().text_color(theme.danger).child(w)))
            .child(
                v_flex()
                    .id("traces")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_1p5()
                    .pb_2()
                    .gap_1()
                    .child(v_flex().children(rows))
                    .when(many > 0, |d| {
                        let shown = steps.iter().take(NAMED_STEPS).enumerate().map(|(i, s)| h_flex().gap_1p5().child(div().size(px(6.)).rounded_full().bg(fade(theme.foreground, theme.background, i, many))).child(mono().child(s.to_string())));
                        d.child(section().children(shown).when(many > NAMED_STEPS, |d| d.child(div().text_color(muted).child(format!("and {} more", many - NAMED_STEPS)))))
                    })
                    .when(has_cursors, |d| {
                        d.child(section().children(words.into_iter().map(|(a, b)| pair(a.into(), b))).child(h_flex().justify_end().child(Button::new("no-cursors").ghost().xsmall().label("Clear cursors").on_click(cx.listener(|this, _, _, cx| {
                            this.plots.waves.cursors = [None; 2];
                            cx.notify();
                        })))))
                    })
                    .when(!measurements.is_empty(), |d| d.child(section().children(measurements.into_iter().map(|(m, v)| pair(measure_name(m).into(), v))))),
            )
    }
}

fn measure_name(m: solder_core::spice::measure::Measure) -> &'static str {
    use solder_core::spice::measure::Measure::*;
    match m {
        Min => "Lowest",
        Max => "Highest",
        PeakToPeak => "Peak to peak",
        Mean => "Mean",
        Rms => "RMS",
        Frequency => "Frequency",
        Period => "Period",
        Duty => "Duty cycle",
        RiseTime => "Rise time",
        FallTime => "Fall time",
        LowCorner => "Lower -3 dB",
        HighCorner => "Upper -3 dB",
        PhaseMargin => "Phase margin",
        GainMargin => "Gain margin",
    }
}
