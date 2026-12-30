//! Draws the circuit canvas, the parts palette and the inspector.

use super::*;
use crate::bench::{Bench, Redo, Remove, Rotate, Undo, bezier, format_value, wire_curve};
use crate::scope::Tip;
use crate::theme::pcb;
use gpui::{
    App, BorderStyle, Bounds, CursorStyle, Hsla, MouseButton, PathBuilder, Pixels, Point, TextAlign, TextRun, canvas, fill,
    font, point, quad, rgb, size, white,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::slider::Slider;
use solder_core::schematic::block;
use solder_core::board::{Board, Led as BoardLed, Pad};
use solder_core::circuit::{Circuit, Device, HOLE_ROWS, Kind, Part, WIRE_COLORS, board_pad, board_width};
use solder_core::generator::Generator;
use solder_core::engine::PartState;
use solder_core::i2c::Screen;
use solder_core::lcd::Text;
use solder_core::mishap::{Mishap, Spot};
use solder_core::own::{self, Form, Own, Shown};
use solder_core::scope::Point as Probe;
use solder_core::spi::Picture;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

type P = (f32, f32);

fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

/// Draws in grid units, turned and placed like the part being drawn.
struct Pen<'a> {
    window: &'a mut Window,
    cx: &'a mut App,
    /// Screen position of the grid origin, and pixels per grid step.
    origin: Point<Pixels>,
    zoom: f32,
    at: P,
    turns: u8,
    alpha: f32,
}

impl Pen<'_> {
    fn place(&mut self, p: &Part) {
        self.at = (p.x as f32, p.y as f32);
        self.turns = p.turns % 4;
    }
    fn plain(&mut self) {
        self.at = (0., 0.);
        self.turns = 0;
    }
    fn to(&self, (x, y): P) -> Point<Pixels> {
        let (x, y) = match self.turns {
            0 => (x, y),
            1 => (-y, x),
            2 => (-x, -y),
            _ => (y, -x),
        };
        self.origin + point(px((self.at.0 + x) * self.zoom), px((self.at.1 + y) * self.zoom))
    }
    fn tint(&self, c: Hsla) -> Hsla {
        c.opacity(self.alpha)
    }
    fn area(&self, l: f32, t: f32, r: f32, b: f32) -> Bounds<Pixels> {
        let (a, c) = (self.to((l, t)), self.to((r, b)));
        Bounds::from_corners(point(a.x.min(c.x), a.y.min(c.y)), point(a.x.max(c.x), a.y.max(c.y)))
    }
    fn rect(&mut self, l: f32, t: f32, r: f32, b: f32, radius: f32, c: Hsla) {
        let q = fill(self.area(l, t, r, b), self.tint(c)).corner_radii(px(radius * self.zoom));
        self.window.paint_quad(q);
    }
    #[allow(clippy::too_many_arguments)]
    fn outline(&mut self, l: f32, t: f32, r: f32, b: f32, radius: f32, width: f32, c: Hsla) {
        let q = quad(self.area(l, t, r, b), px(radius * self.zoom), gpui::transparent_black(), px(width), self.tint(c), BorderStyle::Solid);
        self.window.paint_quad(q);
    }
    fn dot(&mut self, (x, y): P, r: f32, c: Hsla) {
        self.rect(x - r, y - r, x + r, y + r, r, c);
    }
    fn ring(&mut self, (x, y): P, r: f32, width: f32, c: Hsla) {
        self.outline(x - r, y - r, x + r, y + r, r, (width * self.zoom).max(1.), c);
    }
    fn line(&mut self, points: &[P], width: f32, c: Hsla) {
        let mut path = PathBuilder::stroke(px((width * self.zoom).max(1.)));
        for (i, p) in points.iter().enumerate() {
            let p = self.to(*p);
            if i == 0 { path.move_to(p) } else { path.line_to(p) }
        }
        if let Ok(path) = path.build() {
            let c = self.tint(c);
            self.window.paint_path(path, c);
        }
    }
    fn shape(&mut self, points: &[P], c: Hsla) {
        let mut path = PathBuilder::fill();
        let points: Vec<_> = points.iter().map(|p| self.to(*p)).collect();
        path.add_polygon(&points, true);
        if let Ok(path) = path.build() {
            let c = self.tint(c);
            self.window.paint_path(path, c);
        }
    }
    fn curve(&mut self, c: &[P; 4], width: f32, color: Hsla) {
        let mut path = PathBuilder::stroke(px((width * self.zoom).max(1.)));
        path.move_to(self.to(c[0]));
        path.cubic_bezier_to(self.to(c[3]), self.to(c[1]), self.to(c[2]));
        if let Ok(path) = path.build() {
            let color = self.tint(color);
            self.window.paint_path(path, color);
        }
    }
    /// Upright text centred on a point. `height` is in grid units, and tiny text is skipped.
    fn text(&mut self, at: P, height: f32, c: Hsla, text: impl Into<SharedString>) {
        self.words(at, height * self.zoom, c, None, text.into());
    }
    fn words(&mut self, at: P, pixels: f32, c: Hsla, backdrop: Option<Hsla>, text: SharedString) {
        if pixels < 5.5 || text.is_empty() {
            return;
        }
        let run = TextRun {
            len: text.len(),
            font: font(MONO),
            color: self.tint(c),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.window.text_system().shape_line(text, px(pixels), &[run], None);
        let height = px(pixels * 1.3);
        let start = self.to(at) - point(line.width() / 2., height / 2.);
        if let Some(b) = backdrop {
            let area = Bounds::new(start - point(px(5.), px(2.)), size(line.width() + px(10.), height + px(4.)));
            self.window.paint_quad(fill(area, b).corner_radii(px(4.)));
        }
        let _ = line.paint(start, height, TextAlign::Left, None, self.window, self.cx);
    }
}

/// What the drawing of a part depends on besides the part itself.
#[derive(Default, Clone)]
struct Live {
    state: PartState,
    spin: f32,
    pressed: bool,
    running: bool,
    /// What a display shows.
    screen: Option<Screen>,
    picture: Option<Arc<Picture>>,
    /// The colours of an LED strip.
    strip: Option<Arc<Vec<u32>>>,
    /// What a text display shows.
    text: Option<Arc<Text>>,
    /// What a part from a file shows.
    own: Option<Arc<Shown>>,
    reading: Option<String>,
}

const LEAD: u32 = 0xaab2b5;
const INK: u32 = 0x1c2023;

fn draw_part(pen: &mut Pen, part: &Part, board: &Board, live: &Live) {
    pen.place(part);
    let lead = hex(LEAD);
    let s = &live.state;
    let level = s.level.clamp(0., 1.);
    let model = part.model().map_or("", |m| m.name);
    let short = model.split(' ').next().unwrap_or("").to_string();
    // Legs under the body; the free-hanging parts draw their own cables.
    match part.kind {
        Kind::Led | Kind::Capacitor | Kind::Button | Kind::Potentiometer | Kind::LightSensor | Kind::Buzzer
        | Kind::Npn | Kind::Pnp | Kind::NMosfet | Kind::PMosfet | Kind::NJfet | Kind::PJfet | Kind::Ultrasonic
        | Kind::Oled | Kind::MotionSensor | Kind::LaserSensor | Kind::Tft | Kind::Regulator | Kind::LineSensor | Kind::LineArray | Kind::LedStrip | Kind::LcdI2c | Kind::Lcd => {
            for (_, x, y) in part.kind.spec().terminals {
                pen.line(&[(*x as f32, *y as f32), (*x as f32, *y as f32 - 0.9)], 0.16, lead);
            }
        }
        _ => {}
    }
    match part.kind {
        Kind::Breadboard | Kind::LongBreadboard => {
            let last = part.kind.columns().unwrap_or(30) as f32 - 1.;
            pen.rect(-1., -1., last + 1., 18., 0.4, hex(0xe9e6dc));
            pen.rect(-1., 8.15, last + 1., 8.85, 0., hex(0xd3cfc2));
            for (y, c) in [(-0.55, 0xd9534a), (1.55, 0x3a6fd0), (15.45, 0xd9534a), (17.55, 0x3a6fd0)] {
                pen.line(&[(-0.4, y), (last + 0.4, y)], 0.07, hex(c));
            }
            let hole = hex(0x3b3a36);
            for col in 0..=last as i32 {
                for row in HOLE_ROWS {
                    let (x, y) = (col as f32, row as f32);
                    pen.rect(x - 0.17, y - 0.17, x + 0.17, y + 0.17, 0.05, hole);
                }
                if col == 0 || (col + 1) % 5 == 0 {
                    pen.text((col as f32, 2.25), 0.6, hex(0x8a877c), (col + 1).to_string());
                    pen.text((col as f32, 14.85), 0.6, hex(0x8a877c), (col + 1).to_string());
                }
            }
        }
        Kind::Board => draw_board(pen, board, live),
        Kind::Own(own) => draw_own(pen, part, own, live),
        Kind::Battery => {
            pen.line(&[(0., 0.), (-0.8, 0.)], 0.3, hex(0xe5534b));
            pen.line(&[(0., 2.), (-0.8, 2.)], 0.3, hex(0x15181a));
            pen.rect(-6., -1., -0.6, 3., 0.4, hex(0x2f4858));
            pen.rect(-6., -1., -4.9, 3., 0.4, hex(0xd98e3a));
            pen.text((-2.7, 0.4), 1.15, white(), format!("{} V", format_value(part.value)));
            pen.text((-2.7, 1.8), 0.8, hex(0xc7d3d9), "battery");
        }
        Kind::Generator => {
            pen.line(&[(0., 0.), (-0.8, 0.)], 0.3, hex(0xe8b93c));
            pen.line(&[(0., 2.), (-0.8, 2.)], 0.3, hex(0x15181a));
            pen.rect(-7.4, -1.6, -0.4, 3.6, 0.4, hex(0x3b4450));
            pen.rect(-7., -1.2, -2.1, 1.7, 0.2, hex(0x10201c));
            if let Some(g) = Generator::of(part) {
                let g = Generator { low: 0., high: 1., ..g };
                let wave: Vec<P> = (0..=80).map(|k| k as f32 / 80.).map(|x| (-6.7 + 4.3 * x, 1.2 - 1.9 * g.volts(f64::from(x) * 2.) as f32)).collect();
                pen.line(&wave, 0.13, hex(0x7fe0b0));
                pen.text((-4.55, 2.65), 0.8, hex(0xc7d3d9), if g.hz < 1000. { format!("{} Hz", format_value(g.hz)) } else { format!("{} kHz", format_value(g.hz / 1000.)) });
            }
            pen.text((-1.3, 0.), 0.5, white(), "OUT");
            pen.text((-1.3, 2.), 0.5, white(), "GND");
        }
        Kind::Resistor => {
            pen.line(&[(0., 0.), (4., 0.)], 0.16, lead);
            pen.rect(0.7, -0.45, 3.3, 0.45, 0.35, hex(0xd9bf93));
            for (i, c) in bands(part.value).into_iter().enumerate() {
                let x = [1.1, 1.55, 2., 2.75][i];
                pen.rect(x - 0.12, -0.45, x + 0.12, 0.45, 0., hex(c));
            }
        }
        Kind::Coil => {
            pen.line(&[(0., 0.), (4., 0.)], 0.16, lead);
            pen.rect(0.7, -0.6, 3.3, 0.6, 0.3, hex(0x2f3a33));
            for i in 0..8 {
                let x = 0.98 + i as f32 * 0.29;
                pen.line(&[(x - 0.05, 0.56), (x + 0.05, -0.56)], 0.17, hex(0xc7743a));
            }
            let (n, unit) = if part.value >= 1000. { (part.value / 1000., "mH") } else { (part.value, "µH") };
            pen.rect(1.05, -0.27, 2.95, 0.27, 0.1, hex(INK));
            pen.text((2., 0.), 0.42, white(), format!("{} {unit}", format_value(n)));
        }
        Kind::Diode => {
            pen.line(&[(0., 0.), (4., 0.)], 0.16, lead);
            pen.rect(0.9, -0.45, 3.1, 0.45, 0.1, hex(INK));
            pen.rect(2.55, -0.45, 2.85, 0.45, 0., hex(0xd5dadc));
        }
        Kind::Capacitor => {
            pen.rect(-0.6, -2.7, 1.6, -0.4, 0.25, hex(0x28456b));
            pen.rect(1.1, -2.7, 1.6, -0.4, 0.2, hex(0xc9d2da));
            pen.text((0.25, -1.55), 0.62, white(), format!("{}µ", format_value(part.value)));
        }
        Kind::Led => {
            let Device::Led { rgb: color, .. } = part.device() else { return };
            let c = if s.burnt { hex(0x4a3f3a) } else { hex(color) };
            if level > 0.02 {
                for (r, a) in [(3.4, 0.10), (2.5, 0.16), (1.8, 0.25)] {
                    pen.dot((0.5, -1.4), r, c.opacity(a * level));
                }
            }
            let body = if s.burnt { c } else { c.opacity(0.45 + 0.55 * level) };
            pen.rect(-0.45, -2.4, 1.45, -0.5, 0.9, hex(0x20262a).opacity(0.35));
            pen.rect(-0.45, -2.4, 1.45, -0.5, 0.9, body);
            pen.rect(-0.55, -0.75, 1.55, -0.45, 0.1, body);
            pen.dot((0.2, -1.75), 0.22, white().opacity(0.35 + 0.6 * level));
            // The flat side marks the cathode.
            pen.line(&[(1.5, -1.5), (1.5, -0.5)], 0.1, hex(INK).opacity(0.6));
        }
        Kind::Button => {
            pen.rect(-0.5, -3., 2.5, -0.4, 0.2, hex(0x3a4146));
            let r = if live.pressed { 0.75 } else { 0.95 };
            pen.dot((1., -1.7), 1.05, hex(INK));
            pen.dot((1., -1.7), r, hex(0xe88a3c));
        }
        Kind::Potentiometer => {
            pen.rect(-0.7, -3.2, 2.7, -0.4, 0.25, hex(0x2d6a9f));
            pen.dot((1., -1.8), 1.2, hex(0xd7dde0));
            let a = (part.value as f32 / 100. * 270. - 225.).to_radians();
            pen.line(&[(1., -1.8), (1. + a.cos() * 1.05, -1.8 + a.sin() * 1.05)], 0.25, hex(INK));
        }
        Kind::LightSensor => {
            pen.dot((0.5, -1.3), 1., hex(0xc98f5a));
            let z = [(-0.1, -1.8), (1.1, -1.8), (1.1, -1.45), (-0.1, -1.45), (-0.1, -1.1), (1.1, -1.1), (1.1, -0.8)];
            pen.line(&z, 0.14, hex(0x7a2f22));
        }
        Kind::Buzzer => {
            pen.dot((1., -1.8), 1.5, hex(INK));
            pen.dot((1., -1.8), 0.35, hex(0x59636a));
            if level > 0.02 {
                for i in 0..3 {
                    pen.ring((1., -1.8), 1.9 + i as f32 * 0.45, 0.1, hex(0xe8b93c).opacity(level * (0.8 - i as f32 * 0.2)));
                }
            }
        }
        Kind::Npn | Kind::Pnp | Kind::NMosfet | Kind::PMosfet | Kind::NJfet | Kind::PJfet | Kind::Regulator => {
            if ["IRL", "IRF", "TIP", "NDP", "L78", "LD1"].iter().any(|p| short.starts_with(p)) {
                pen.rect(-0.55, -3.9, 2.55, -2.4, 0.15, hex(0xb4bcc0));
                pen.dot((1., -3.3), 0.4, hex(0x4a5257));
                pen.rect(-0.6, -2.7, 2.6, -0.6, 0.1, hex(INK));
            } else {
                let arc: Vec<P> = (0..=16).map(|i| {
                    let a = PI + PI * i as f32 / 16.;
                    (1. + 1.55 * a.cos(), -1.1 + 1.6 * a.sin())
                }).collect();
                pen.shape(&[arc, vec![(2.55, -0.6), (-0.55, -0.6)]].concat(), hex(INK));
            }
            pen.text((1., -1.6), 0.62, white(), short);
            if let Some(m) = part.model() {
                for (i, l) in m.legs.iter().enumerate() {
                    pen.text((i as f32, -0.92), 0.55, hex(0xe8b93c), *l);
                }
            }
        }
        Kind::DcMotor | Kind::EncoderMotor => {
            let geared = part.kind == Kind::EncoderMotor;
            let (cx, cy) = if geared { (2.5, -4.) } else { (1., -3.6) };
            if geared {
                pen.rect(-0.8, -1.5, 5.8, -0.6, 0.1, hex(0x1f6b45));
                for (i, (name, x, _)) in part.kind.spec().terminals.iter().enumerate() {
                    let c = [0xe5534b, 0x15181a, 0x4aa8ff, 0x58c27d, 0xe8b93c, 0xf0f0f0][i];
                    pen.line(&[(*x as f32, 0.), (*x as f32, -0.9)], 0.28, hex(c));
                    pen.text((*x as f32, -1.15), 0.42, white(), *name);
                }
            } else {
                for (x, c) in [(0., 0xe5534b), (2., 0x15181a)] {
                    pen.line(&[(x, 0.), (x, -1.4)], 0.28, hex(c));
                }
            }
            pen.dot((cx, cy), 2.5, hex(0x8d979c));
            pen.dot((cx, cy), 2.2, hex(0xc3cbcf));
            pen.dot((cx, cy), 0.8, hex(0x8d979c));
            // A wheel hub makes the turning visible.
            for i in 0..3 {
                let a = live.spin + i as f32 * TAU / 3.;
                pen.line(&[(cx, cy), (cx + a.cos() * 1.9, cy + a.sin() * 1.9)], 0.35, hex(if i == 0 { 0xe88a3c } else { 0x4a5257 }));
            }
            pen.dot((cx, cy), 0.35, hex(INK));
        }
        Kind::MotorDriver => {
            pen.rect(-0.6, -0.6, 7.6, 6.6, 0.25, hex(0xa8322d));
            pen.rect(2., 2., 5., 4., 0.1, hex(INK));
            pen.text((3.5, 3.), 0.65, white(), "TB6612");
            for (name, x, y) in part.kind.spec().terminals {
                let (x, y) = (*x as f32, *y as f32);
                pen.dot((x, y), 0.28, pcb::gold());
                pen.dot((x, y), 0.14, hex(INK));
                pen.text((x, if y < 3. { 0.75 } else { 5.25 }), 0.36, white(), *name);
            }
        }
        Kind::Servo => {
            for (x, c) in [(0., 0x5a3a25), (1., 0xe5534b), (2., 0xe88a3c)] {
                pen.line(&[(x, 0.), (x, -1.)], 0.3, hex(c));
            }
            pen.rect(-2., -4.6, 4., -3.4, 0.1, hex(0x2456a8));
            pen.rect(-1.2, -6.4, 3.2, -0.8, 0.2, hex(0x2f6fd6));
            pen.dot((1., -4.6), 1.3, hex(0x2456a8));
            let a = if live.running { s.angle } else { 90. };
            let a = -(180. - a).to_radians();
            let tip = |r: f32| (1. + a.cos() * r, -4.6 + a.sin() * r);
            let back = (1. - a.cos() * 0.7, -4.6 - a.sin() * 0.7);
            pen.line(&[back, tip(2.6)], 0.75, white());
            pen.dot(tip(2.6), 0.37, white());
            pen.dot(back, 0.37, white());
            pen.dot((1., -4.6), 0.35, hex(0x59636a));
        }
        Kind::Esc => {
            for (_, x, y) in part.kind.spec().terminals {
                let (x, y) = (*x as f32, *y as f32);
                let (to, c) = match (x as i32, y as i32) {
                    (0, 0) => ((1., y), 0xe5534b),
                    (0, _) => ((1., y), 0x15181a),
                    (8, _) => ((7., y), 0x4a5257),
                    (3, _) => ((3., 3.4), 0xf0f0f0),
                    _ => ((4., 3.4), 0x15181a),
                };
                pen.line(&[(x, y), to], 0.3, hex(c));
            }
            pen.rect(0.8, -1., 7.2, 3.6, 0.3, hex(0xd8b52f));
            pen.rect(1.4, -0.4, 6.6, 1.2, 0.15, hex(INK));
            pen.text((4., 0.4), 0.9, white(), "ESC 30A");
            pen.text((4., 2.5), 0.6, hex(INK), "SIG  GND");
        }
        Kind::Brushless => {
            for y in 0..3 {
                pen.line(&[(0., y as f32), (2.4, 1. + (y as f32 - 1.) * 0.6)], 0.3, hex(0x4a5257));
            }
            let c = (4.7, 1.);
            pen.dot(c, 3.4, hex(0x3a4146));
            pen.ring(c, 3.4, 0.3, hex(0x9aa4a9));
            for i in 0..7 {
                let a = live.spin + i as f32 * TAU / 7.;
                pen.dot((c.0 + a.cos() * 2.3, c.1 + a.sin() * 2.3), 0.5, hex(if i == 0 { 0xe88a3c } else { 0xb87440 }));
            }
            pen.dot(c, 0.9, hex(0xc3cbcf));
            pen.dot(c, 0.3, hex(INK));
        }
        Kind::Ultrasonic => {
            pen.rect(-3.5, -5.8, 6.5, -0.6, 0.2, hex(0x1f63a8));
            for x in [-1.2, 4.2] {
                pen.dot((x, -3.5), 1.9, hex(0xc3cbcf));
                pen.dot((x, -3.5), 1.5, hex(0x3a4146));
            }
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.), 0.42, white(), *name);
            }
        }
        Kind::Oled => {
            let (l, t, r, b) = part.kind.spec().body;
            pen.rect(l, t, r, b, 0.2, hex(0x23408f));
            pen.rect(l + 0.1, t + 0.6, r - 0.1, b - 1.1, 0.1, hex(0x0b0d10));
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), *name);
            }
            if let Some(screen) = &live.screen {
                // 128 pixels over ten grid steps.
                const DOT: f32 = 10. / Screen::WIDTH as f32;
                let (x0, y0) = ((l + r) / 2. - 5., t + 1.5);
                let glow = hex(0xbfe6ff).opacity(screen.brightness);
                for y in 0..Screen::HEIGHT {
                    let y1 = y0 + y as f32 * DOT;
                    for (a, z) in screen.runs(y) {
                        pen.rect(x0 + a as f32 * DOT, y1, x0 + z as f32 * DOT, y1 + DOT, 0., glow);
                    }
                }
            }
        }
        Kind::LcdI2c | Kind::Lcd => {
            let (l, t, r, b) = part.body();
            pen.rect(l, t, r, b, 0.3, hex(0x2f7a45));
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), *name);
            }
            // The metal frame around the glass.
            pen.rect(l + 0.8, t + 1.4, r - 0.8, b - 1.9, 0.15, hex(INK));
            let Device::Text { columns, rows, .. } = part.device() else { return };
            let (l, t, r, b) = (l + 2., t + 2.5, r - 2., b - 3.);
            let glass = |text: &Text| hex(text.colours()[0]);
            pen.rect(l, t, r, b, 0.1, live.text.as_deref().map_or(hex(0x5d6a45), glass));
            if let Some(text) = &live.text {
                draw_text(pen, text, (l + 0.5, t + 0.4, r - 0.5, b - 0.4), (columns as f32, rows as f32));
            }
        }
        Kind::LedStrip => {
            let (l, t, r, b) = part.kind.spec().body;
            let leds = part.value.round().max(1.) as usize;
            let columns = solder_core::strip::columns(leds);
            let rows = leds.div_ceil(columns);
            pen.rect(l, t, r, b, 0.3, hex(INK));
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), *name);
            }
            let (x0, y0, wide, high) = (l + 0.4, t + 0.4, r - l - 0.8, b - t - 1.7);
            let cell = (wide / columns as f32).min(high / rows as f32);
            let (x0, y0) = (x0 + (wide - cell * columns as f32) / 2., y0 + (high - cell * rows as f32) / 2.);
            for i in 0..leds {
                let c = (x0 + ((i % columns) as f32 + 0.5) * cell, y0 + ((i / columns) as f32 + 0.5) * cell);
                let half = cell * 0.36;
                pen.rect(c.0 - half, c.1 - half, c.0 + half, c.1 + half, half * 0.3, hex(0xe4e6e3));
                let rgb = live.strip.as_ref().and_then(|s| s.get(i)).copied().unwrap_or(0);
                let most = [16, 8, 0].map(|s| (rgb >> s & 255) as f32).into_iter().fold(0., f32::max);
                if most == 0. {
                    pen.dot(c, half * 0.7, hex(0x8b9296));
                } else {
                    // A dim LED still looks lit to the eye, and its colour stays the same.
                    let pure = [16, 8, 0].iter().fold(0, |all, s| all << 8 | ((rgb >> s & 255) as f32 * 255. / most) as u32);
                    let light = (most / 255.).powf(0.45);
                    pen.dot(c, half * 1.35, hex(pure).opacity(0.35 * light));
                    pen.dot(c, half * 0.85, hex(pure).opacity(0.25 + 0.75 * light));
                }
            }
        }
        Kind::Tft => {
            let (l, t, r, b) = part.kind.spec().body;
            pen.rect(l, t, r, b, 0.3, hex(0x23408f));
            pen.rect(l + 0.4, t + 0.8, r - 0.4, b - 1.6, 0.15, hex(0xd9dee0));
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.36, white(), *name);
            }
            // 128 by 160 pixels, eleven grid steps wide.
            const DOT: f32 = 11. / 128.;
            let (x0, y0) = ((l + r) / 2. - 5.5, t + 1.5);
            pen.rect(x0, y0, x0 + 11., y0 + 160. * DOT, 0., hex(0x0b0d10));
            if let Some(picture) = &live.picture {
                for (a, top, z, bottom, color) in picture.blocks() {
                    let at = |x: usize, y: usize| (x0 + x as f32 * DOT, y0 + y as f32 * DOT);
                    let ((x1, y1), (x2, y2)) = (at(a, top), at(z, bottom));
                    pen.rect(x1, y1, x2, y2, 0., hex(color).opacity(picture.brightness));
                }
            }
        }
        Kind::Stepper | Kind::GearedStepper => {
            let geared = part.kind == Kind::GearedStepper;
            let (cx, cy, r) = if geared { (2.5, -8., 2.7) } else { (1.5, -5., 3.9) };
            for (i, (name, x, _)) in part.kind.spec().terminals.iter().enumerate() {
                let c = if geared { [0x4aa8ff, 0xb98cf0, 0xe8b93c, 0xe88a3c, 0x15181a, 0xe5534b][i] } else { [0x15181a, 0x58c27d, 0xe5534b, 0x4aa8ff][i] };
                pen.line(&[(*x as f32, 0.), (*x as f32, -1.2)], 0.28, hex(c));
                if !geared {
                    pen.text((*x as f32 + 0.05, -0.85), 0.42, white(), *name);
                }
            }
            if geared {
                pen.rect(-1., -5.2, 6., -0.6, 0.2, hex(0x1f6b45));
                pen.rect(0.4, -3.6, 4.6, -2.2, 0.1, hex(INK));
                pen.text((2.5, -2.9), 0.5, hex(0xc7d3d9), "ULN2003");
                for (name, x, _) in part.kind.spec().terminals {
                    pen.text((*x as f32, -1.05), 0.42, white(), *name);
                }
                pen.rect(1.3, -5.4, 3.7, -4.2, 0.1, white());
                pen.rect(-1., -8.7, 6., -7.3, 0.6, hex(0x9aa4a9));
            } else {
                pen.rect(cx - 4.1, cy - 4., cx + 4.1, cy + 3.9, 0.7, hex(INK));
                for (x, y) in [(-3.2, -3.1), (3.2, -3.1), (-3.2, 3.), (3.2, 3.)] {
                    pen.dot((cx + x, cy + y), 0.35, hex(0x8d979c));
                }
            }
            pen.dot((cx, cy), if geared { r } else { 2.7 }, hex(0x9aa4a9));
            pen.dot((cx, cy), if geared { r - 0.3 } else { 2.4 }, hex(0xc3cbcf));
            // A pointer on the shaft, since single steps matter.
            let a = (s.angle % 360. - 90.).to_radians();
            pen.line(&[(cx, cy), (cx + a.cos() * 2.1, cy + a.sin() * 2.1)], 0.45, hex(0xe88a3c));
            pen.dot((cx, cy), 0.6, hex(0x59636a));
        }
        Kind::StepperDriver => {
            pen.rect(-0.6, -0.6, 7.6, 5.6, 0.25, hex(if part.model == 0 { 0xa8322d } else { 0x5b3a91 }));
            pen.rect(2.2, 1.5, 4.8, 3.5, 0.1, hex(INK));
            pen.text((3.5, 2.5), 0.5, white(), model.to_string());
            pen.dot((6.2, 2.5), 0.55, hex(0xc3cbcf));
            pen.dot((1., 2.5), 0.25, hex(0x4dff6a).opacity(if level > 0. { 1. } else { 0.25 }));
            for (t, (_, x, y)) in part.kind.spec().terminals.iter().enumerate() {
                let (x, y) = (*x as f32, *y as f32);
                pen.dot((x, y), 0.28, pcb::gold());
                pen.dot((x, y), 0.14, hex(INK));
                pen.text((x, if y < 3. { 0.7 } else { 4.3 }), 0.36, white(), part.terminal_name(t, board));
            }
        }
        Kind::Gates | Kind::ShiftRegister | Kind::OpAmp | Kind::Comparator | Kind::Timer => {
            let legs = part.kind.spec().terminals;
            let right = legs.iter().map(|l| l.1).max().unwrap_or(0) as f32;
            for (_, x, y) in legs {
                let (x, y) = (*x as f32, *y as f32);
                pen.line(&[(x, y), (x, if y < 0. { -2.6 } else { -0.4 })], 0.3, hex(LEAD));
            }
            pen.rect(-0.5, -2.75, right + 0.5, -0.25, 0.1, hex(INK));
            // Leg 1 is to the lower left of the notch.
            pen.dot((-0.25, -1.5), 0.22, hex(0x4a5257));
            pen.dot((-0.25, -1.), 0.09, hex(0x8d979c));
            pen.text((right / 2. + if right < 4. { 0.15 } else { 0. }, -1.5), if right < 4. { 0.5 } else { 0.6 }, white(), short.trim_end_matches(',').to_string());
            for (t, (_, x, y)) in legs.iter().enumerate() {
                pen.text((*x as f32, if *y < 0 { -2.4 } else { -0.6 }), 0.3, hex(0xe8b93c), part.terminal_name(t, board));
            }
            if part.kind == Kind::Timer && live.running && s.volts > 1.6 {
                pen.dot((2., -1.02), 0.13, hex(0xff4a3d).opacity(if level > 0. { 1. } else { 0.25 }));
            }
            if part.kind == Kind::ShiftRegister && live.running && s.volts > 1.8 {
                // Its byte, from A at the left.
                for i in 0..8 {
                    let lit = s.angle as u8 >> i & 1 == 1;
                    pen.dot((right / 2. - 1.4 + i as f32 * 0.4, -1.02), 0.13, hex(0xff4a3d).opacity(if lit { 1. } else { 0.25 }));
                }
            }
        }
        Kind::Relay => {
            let on = level > 0.;
            for (i, x) in [-1., 1., 3.].into_iter().enumerate() {
                pen.line(&[(x, -10.), (x, -9.)], 0.3, hex([0x4a5257, 0xe5534b, 0xe88a3c][i]));
            }
            for (i, c) in [0xe5534b, 0x15181a, 0x4aa8ff].into_iter().enumerate() {
                pen.line(&[(i as f32, 0.), (i as f32, -0.9)], 0.28, hex(c));
            }
            pen.rect(-2., -9.4, 4., -0.6, 0.2, hex(0x16624a));
            pen.rect(-1.9, -9.3, 3.9, -7.9, 0.1, hex(0x2f6fd6));
            for (name, x, y) in part.kind.spec().terminals {
                let (x, up) = (*x as f32, *y < 0);
                if up {
                    pen.dot((x, -8.6), 0.45, hex(0xc3cbcf));
                    pen.line(&[(x - 0.3, -8.6), (x + 0.3, -8.6)], 0.12, hex(INK));
                }
                pen.text((x, if up { -7.45 } else { -1.05 }), 0.5, white(), *name);
            }
            pen.rect(-1.5, -7., 3.5, -2.8, 0.15, hex(0x2456a8));
            pen.text((1., -3.4), 0.5, hex(0xc7d3d9), "10 A  5 V");
            // Its contacts, as they are now.
            let ink = white().opacity(0.9);
            for x in [-0.6, 2.6] {
                pen.dot((x, -6.1), 0.22, ink);
            }
            pen.dot((1., -4.5), 0.22, ink);
            pen.line(&[(1., -4.5), (if on { 2.6 } else { -0.6 }, -6.1)], 0.18, ink);
            for (x, lit, c) in [(-1.2, live.running && s.volts > 2., 0xff4a3d), (3.2, on, 0x4dff6a)] {
                pen.dot((x, -1.9), 0.32, hex(c).opacity(if lit { 1. } else { 0.25 }));
            }
        }
        Kind::LineSensor => {
            let white_share = (part.value as f32 / 100.).clamp(0., 1.);
            let shade = 0.08 + 0.84 * white_share;
            // The ground it looks at, beyond its end.
            pen.rect(-0.6, -10., 3.6, -8.6, 0.1, gpui::hsla(0., 0., shade, 1.));
            pen.rect(-0.3, -8.9, 3.3, -0.6, 0.2, hex(0x1f63a8));
            pen.rect(0.2, -8.8, 2.8, -7.2, 0.1, hex(INK));
            pen.dot((0.9, -8.), 0.45, hex(0x8fb8ff));
            pen.dot((2.1, -8.), 0.45, hex(0x3a4146));
            pen.rect(0.4, -5.9, 2.6, -4.1, 0.1, hex(0x2f6fd6));
            let a = (part.dials().get(1).map_or(50., |d| d.1) as f32 / 100. * 270. - 225.).to_radians();
            pen.dot((1.5, -5.), 0.7, hex(0xd7dde0));
            pen.line(&[(1.5 - a.cos() * 0.55, -5. - a.sin() * 0.55), (1.5 + a.cos() * 0.55, -5. + a.sin() * 0.55)], 0.18, hex(INK));
            for (x, lit, c) in [(0.6, live.running && s.volts > 2.5, 0xff4a3d), (2.4, level > 0., 0x4dff6a)] {
                pen.dot((x, -2.6), 0.3, hex(c).opacity(if lit { 1. } else { 0.25 }));
            }
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), *name);
            }
        }
        Kind::Camera => {
            pen.rect(-1.7, -1.7, 1.7, 1.7, 0.3, hex(0x1c1f22));
            pen.dot((0., 0.), 1.1, hex(0x30353a));
            pen.dot((0., 0.), 0.7, hex(0x10151a));
            pen.dot((-0.25, -0.25), 0.22, hex(0x6fb7e8));
        }
        Kind::LineArray => {
            let (l, t, r, b) = part.kind.spec().body;
            // Light ground with the line on it, seen past the board's edge.
            let dial = |i: usize| part.dials().get(i).map_or(0., |d| d.1 as f32 / 2.54);
            let (at, half) = (5. + dial(0), dial(1) / 2.);
            pen.rect(l, t, r, t + 1.4, 0.1, hex(0xe9e6dc));
            let (x0, x1) = ((at - half).max(l), (at + half).min(r));
            if x1 > x0 {
                pen.rect(x0, t, x1, t + 1.4, 0., hex(INK));
            }
            pen.rect(l, t + 1.1, r, b, 0.2, hex(0x1d5c3f));
            for (i, dark) in part.darkness().into_iter().enumerate() {
                let x = 5. + (i as f32 - 3.5) * 3.75;
                pen.rect(x - 0.9, t + 1.4, x + 0.9, t + 2.7, 0.1, hex(INK));
                pen.dot((x - 0.4, t + 2.05), 0.3, if level > 0. { hex(0xd98bff) } else { hex(0x4a5257) });
                pen.dot((x + 0.4, t + 2.05), 0.3, gpui::hsla(0., 0., 0.85 - 0.75 * dark as f32, 1.));
                pen.text((x, t + 3.2), 0.5, white(), (i + 1).to_string());
            }
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), if *name == "LEDON" { "LED" } else { *name });
            }
        }
        Kind::LaserSensor => {
            pen.rect(-0.7, -5.4, 5.7, -0.5, 0.2, hex(0x2b3f7a));
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), match *name { "GPIO1" => "INT", "XSHUT" => "XSH", n => n });
            }
            // The two windows of the chip, one for the light that leaves and one for the echo.
            pen.rect(1.1, -4.6, 3.9, -3.2, 0.1, hex(INK));
            pen.dot((1.7, -3.9), 0.28, if level >= 1. { hex(0xd98bff) } else { hex(0x4a5257) });
            pen.dot((3.2, -3.9), 0.42, hex(0x4a5257));
            let distance = part.dials().first().map_or(0., |d| d.1);
            pen.text((2.5, -2.3), 0.6, white(), format!("{distance:.0} mm"));
        }
        Kind::MotionSensor => {
            pen.rect(-0.7, -6.4, 7.7, -0.5, 0.2, hex(0x1f4f9a));
            for (name, x, _) in part.kind.spec().terminals {
                pen.text((*x as f32, -1.05), 0.42, white(), *name);
            }
            pen.rect(0., -5., 2.6, -2.4, 0.1, hex(INK));
            pen.text((1.3, -3.7), 0.42, hex(0xc7d3d9), "MPU-6050");
            // A level's bubble shows the tilt: it rises to the higher side.
            let dial = |i: usize| part.dials().get(i).map_or(0., |d| d.1.to_radians().sin() as f32);
            let (pitch, roll) = (dial(0), dial(1));
            let c = (5.4, -3.7);
            pen.dot(c, 1.7, hex(0x9fd86b));
            pen.ring(c, 0.6, 0.06, hex(INK));
            pen.dot((c.0 - roll * 1.2, c.1 + pitch * 1.2), 0.4, white());
        }
    }
    if s.burnt {
        let (l, t, r, b) = part.body();
        pen.line(&[(l, t), (r, b)], 0.25, hex(0xe5534b));
        pen.line(&[(l, b), (r, t)], 0.25, hex(0xe5534b));
    }
}

/// The characters of a text display, dot by dot. Between two characters is the room of one dot.
fn draw_text(pen: &mut Pen, text: &Text, (l, t, r, b): (f32, f32, f32, f32), (columns, rows): (f32, f32)) {
    let (wide, high) = ((r - l) / (columns * 6. - 1.), (b - t) / (rows * 9. - 1.));
    let ink = hex(text.colours()[1]);
    for cell in 0..text.cells.len() {
        let (x, y) = (l + (cell % text.columns) as f32 * 6. * wide, t + (cell / text.columns) as f32 * 9. * high);
        if text.haze > 0. {
            pen.rect(x, y, x + 5. * wide, y + 8. * high, 0., ink.opacity(text.haze));
        }
        let dots = match text.dots(cell) {
            Ok(dots) if text.ink > 0. => dots,
            Err(letter) if text.ink > 0. => {
                pen.text((x + 2.5 * wide, y + 4. * high), 7. * high, ink, letter.to_string());
                continue;
            }
            _ => continue,
        };
        for (i, row) in dots.iter().enumerate().filter(|d| *d.1 != 0) {
            let y = y + i as f32 * high;
            // Neighbouring dots as one, which draws faster.
            let mut x0 = 0;
            while x0 < 5 {
                let n = (x0..5).take_while(|x| row >> (4 - x) & 1 == 1).count();
                if n > 0 {
                    pen.rect(x + x0 as f32 * wide, y, x + (x0 + n) as f32 * wide, y + high * 0.94, 0., ink);
                }
                x0 += n + 1;
            }
        }
    }
}

/// A part as its file describes it. Without a drawing it is a small board with names on its legs.
fn draw_own(pen: &mut Pen, part: &Part, own: Own, live: &Live) {
    let (l, t, r, b) = part.body();
    let legs = own.spec.terminals;
    // Legs outside the body are wires that lead to it.
    for (_, x, y) in legs {
        let (x, y) = (*x as f32, *y as f32);
        let to = (x.clamp(l + 0.1, r - 0.1), y.clamp(t + 0.1, b - 0.1));
        if to != (x, y) {
            pen.line(&[(x, y), to], 0.16, hex(LEAD));
        }
    }
    pen.rect(l, t, r, b, 0.2, hex(own.color));
    let shown = live.own.as_deref().cloned().unwrap_or_default();
    let dials = own::settings(part);
    let values = shown.values(&dials);
    for s in &own.shapes {
        let c = match &s.light {
            Some((light, lit)) if live.running => {
                let (light, lit, dark) = (light.value(&values).clamp(0., 1.) as f32, gpui::Rgba::from(hex(*lit)), gpui::Rgba::from(hex(s.color)));
                let mix = |a: f32, b: f32| a + (b - a) * light;
                gpui::Rgba { r: mix(dark.r, lit.r), g: mix(dark.g, lit.g), b: mix(dark.b, lit.b), a: 1. }.into()
            }
            _ => hex(s.color),
        };
        match &s.form {
            Form::Box([l, t, r, b], round) => pen.rect(*l, *t, *r, *b, *round, c),
            Form::Circle([x, y], radius) => pen.dot((*x, *y), *radius, c),
            Form::Line(points, width) => pen.line(points, *width, c),
            Form::Text([x, y], height, text) => pen.text((*x, *y), *height, c, text.show(&values)),
        }
    }
    let bright = (own.color >> 16 & 255) + (own.color >> 8 & 255) + (own.color & 255) > 460;
    for (name, x, y) in legs {
        let (x, y) = (*x as f32, *y as f32);
        let inside = (l..=r).contains(&x) && (t..=b).contains(&y);
        if inside {
            pen.dot((x, y), 0.28, pcb::gold());
            pen.dot((x, y), 0.14, hex(INK));
        }
        // Beside the leg, towards the middle of the part.
        let ink = if bright { hex(INK) } else { white() };
        let step = |v: f32, lo: f32, hi: f32| if v < (lo + hi) / 2. { v.max(lo) + 0.55 } else { v.min(hi) - 0.55 };
        let sideways = !(l..=r).contains(&x);
        let at = if sideways { (step(x, l, r) + if x < l { 0.3 } else { -0.3 }, y) } else { (x, step(y, t, b)) };
        // Long names get smaller, so that they do not run into the next leg.
        let gap = legs.iter().filter(|(_, x2, y2)| (*x2 as f32, *y2 as f32) != (x, y) && *y2 as f32 == y).map(|(_, x2, _)| (*x2 as f32 - x).abs()).fold(4., f32::min);
        let room = if sideways { 1. } else { (3.4 * gap / name.chars().count() as f32).clamp(0.45, 1.) };
        pen.text(at, 0.42 * room, ink, *name);
    }
    if own.problem.is_some() {
        pen.outline(l, t, r, b, 0.2, 2., hex(0xe5534b));
        pen.text(((l + r) / 2., (t + b) / 2.), 1.4, hex(0xe5534b), "?");
    }
}

/// The Uno and its larger relatives, with the USB socket and the round one for power on the left.
fn draw_shield(pen: &mut Pen, board: &Board, live: &Live) {
    let (n, w) = (board.right.len() as f32, board_width(board) as f32);
    let end = n + if board.tail.is_empty() { 0.8 } else { 3.7 };
    pen.rect(-3.2, -1.2, end, w + 1.2, 0.5, pcb::mask_edge());
    pen.rect(-3.1, -1.1, end - 0.1, w + 1.1, 0.45, pcb::mask());
    pen.rect(-4., 3.2, 1.6, 7.6, 0.2, hex(0x9aa4a9));
    pen.rect(-3.6, 13.2, 1.4, 16.6, 0.2, hex(0x23292c));
    // The first chips of this kind came in a long case with legs on two sides.
    let (mid, middle) = (w / 2. + 1., n / 2. + 1.);
    let (wide, high) = if board.chip == solder_core::board::Chip::Atmega328p { (6.2, 1.5) } else { (2.6, 2.6) };
    pen.rect(middle - wide, mid - high, middle + wide, mid + high, 0.2, hex(0x23292c));
    pen.text((middle, mid), 0.75, pcb::silk(), board.chip.name());
    pen.text((middle, mid - high - 1.3), 0.95, pcb::silk(), board.name);
    for t in 0..board.pads().count() {
        let Some(pad) = board_pad(board, t) else { continue };
        let (x, y) = Part::new(Kind::Board).position(t, board);
        let (x, y) = (x as f32, y as f32);
        pen.rect(x - 0.46, y - 0.46, x + 0.46, y + 0.46, 0.06, hex(0x23292c));
        pen.dot((x, y), 0.2, pcb::gold());
        pen.dot((x, y), 0.12, pcb::hole());
        let mark = board.pad_mark(pad);
        let rows = board.right.len() + board.left.len();
        let at = if t < board.right.len() { (x, 0.95) } else if t < rows { (x, w - 0.95) } else if (t - rows).is_multiple_of(2) { (x - 0.95, y) } else { (x + 0.95, y) };
        // Long names would run into each other.
        pen.text(at, 0.55 * (2.7 / mark.len().max(2) as f32).min(1.), pcb::silk(), mark);
    }
    if !matches!(board.led, BoardLed::None) {
        let (at, level) = ((3.4, 4.), live.state.level);
        if level > 0.02 {
            pen.dot(at, 1.1, hex(0xffb14d).opacity(0.35 * level));
        }
        pen.rect(at.0 - 0.35, at.1 - 0.25, at.0 + 0.35, at.1 + 0.25, 0.08, if level > 0.02 { hex(0xffd08f) } else { hex(0xdfe5e2) });
        pen.text((at.0 + 0.95, at.1), 0.5, pcb::silk(), "L");
    }
}

fn draw_board(pen: &mut Pen, board: &Board, live: &Live) {
    if board.is_shield() {
        return draw_shield(pen, board, live);
    }
    let (n, w) = (board.left.len() as f32, board_width(board) as f32);
    pen.rect(-1.2, -0.7, n + 0.2, w + 0.7, 0.35, pcb::mask_edge());
    pen.rect(-1.1, -0.6, n + 0.1, w + 0.6, 0.3, pcb::mask());
    // The board lies on its side: its top edge is on the left.
    let (usb, module) = if board.usb_on_top { (-1.9, n - 6.4) } else { (n - 1.4, -0.6) };
    let mid = w / 2.;
    if !board.has_camera() {
        pen.rect(usb, mid - 1.1, usb + 2.2, mid + 1.1, 0.25, hex(0x9aa4a9));
    }
    let half = (w / 2. - 1.6).min(2.6);
    pen.rect(module, mid - half, module + 5.6, mid + half, 0.15, if board.chip.is_esp() { pcb::shield() } else { hex(0x23292c) });
    pen.text((module + 2.8, mid), 0.75, if board.chip.is_esp() { hex(0x3b4541) } else { pcb::silk() }, board.chip.name());
    for t in 0..(board.left.len() + board.right.len()) {
        let top = t < board.right.len();
        let x = if top { t as f32 } else { (t - board.right.len()) as f32 };
        let y = if top { 0. } else { w };
        let label = match board_pad(board, t) {
            Some(Pad::Gnd) => "G".into(),
            Some(pad) => board.pad_mark(pad),
            None => String::new(),
        };
        pen.dot((x, y), 0.32, pcb::gold());
        pen.dot((x, y), 0.15, pcb::hole());
        pen.text((x, if top { 0.85 } else { w - 0.85 }), 0.55 * (3. / label.len().max(3) as f32), pcb::silk(), label);
    }
    if !matches!(board.led, BoardLed::None) {
        let at = ((module + 6.6).min(n - 0.8).max(5.8), mid);
        let level = live.state.level;
        let at = if board.usb_on_top { (module - 1., mid) } else { at };
        if level > 0.02 {
            pen.dot(at, 1.1, hex(0x4d8dff).opacity(0.35 * level));
        }
        pen.rect(at.0 - 0.25, at.1 - 0.35, at.0 + 0.25, at.1 + 0.35, 0.08, if level > 0.02 { hex(0x8fb8ff) } else { hex(0xdfe5e2) });
    }
}

/// Colour bands: two digits, multiplier, 5 % tolerance.
fn bands(ohms: f64) -> [u32; 4] {
    const COLORS: [u32; 10] =
        [0x1c1c1c, 0x7a4a24, 0xd23b30, 0xe8822e, 0xe8cf3c, 0x3f9a4c, 0x3566c0, 0x8a4fb0, 0x8b8f92, 0xf4f4f0];
    let mut power = ohms.max(1.).log10().floor() as i32 - 1;
    let mut digits = (ohms / 10f64.powi(power)).round() as usize;
    if digits >= 100 {
        digits /= 10;
        power += 1;
    }
    // Gold multiplies by 0.1, for values under 10 ohms.
    let multiplier = if power < 0 { 0xc9a13b } else { COLORS[(power as usize).min(9)] };
    [COLORS[digits / 10 % 10], COLORS[digits % 10], multiplier, 0xc9a13b]
}

fn live_of(b: &Bench, p: &Part) -> Live {
    let mut state = b.state(p.id).cloned().unwrap_or_default();
    if p.kind == Kind::Board {
        state.level = b.frame.as_ref().map_or(0., |f| f.onboard);
        if let Some((_, rgb)) = b.pixel {
            state.level = state.level.max(rgb.into_iter().max().unwrap_or(0) as f32 / 255.);
        }
    }
    Live {
        state,
        spin: b.spin.get(&p.id).copied().unwrap_or(0.),
        pressed: b.pressed.contains(&p.id),
        running: b.frame.is_some(),
        screen: b.frame.as_ref().and_then(|f| f.screens.get(&p.id)).cloned(),
        picture: b.frame.as_ref().and_then(|f| f.pictures.get(&p.id)).cloned(),
        strip: b.frame.as_ref().and_then(|f| f.strips.get(&p.id)).cloned(),
        text: b.frame.as_ref().and_then(|f| f.texts.get(&p.id)).cloned(),
        own: b.frame.as_ref().and_then(|f| f.own.get(&p.id)).cloned(),
        reading: b.frame.as_ref().and_then(|f| f.reading(p)),
    }
}

/// Everything one paint of the canvas needs.
struct Scene {
    circuit: Circuit,
    board: &'static Board,
    live: Vec<Live>,
    severity: Vec<Option<Severity>>,
    mishaps: Vec<Mishap>,
    selected: Option<u32>,
    /// What the guide for wiring has not come to yet, which is drawn faintly.
    later: std::collections::HashSet<u32>,
    ghost: Option<Part>,
    /// Curve from the wire's first end to the mouse.
    pending: Option<[P; 4]>,
    hover: Option<P>,
    /// Probes of the scope: place and colour.
    probes: Vec<(P, Hsla)>,
    zoom: f32,
    pan: Point<f32>,
    grid: Hsla,
    accent: Hsla,
    danger: Hsla,
    warning: Hsla,
    panel: Hsla,
    text: Hsla,
}

impl Scene {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let origin = bounds.origin + point(px(self.pan.x), px(self.pan.y));
        let mut pen = Pen { window, cx, origin, zoom: self.zoom, at: (0., 0.), turns: 0, alpha: 1. };
        self.paint_grid(bounds, &mut pen);
        let parts = || self.circuit.parts.iter().zip(&self.live).zip(&self.severity);
        // Breadboards at the bottom, then the board, then everything plugged in.
        let layer = |k: Kind| if k.columns().is_some() { 0 } else if k == Kind::Board { 1 } else { 2 };
        for n in 0..3 {
            for ((p, live), severity) in parts().filter(|((p, _), _)| layer(p.kind) == n) {
                pen.alpha = if self.later.contains(&p.id) { 0.2 } else { 1. };
                draw_part(&mut pen, p, self.board, live);
                pen.plain();
                pen.alpha = 1.;
                let (l, t, r, b) = p.bounds(self.board);
                let mark = |pen: &mut Pen, grow: f32, width, c| pen.outline(l - grow, t - grow, r + grow, b + grow, 0.4, width, c);
                if let Some(s) = severity {
                    mark(&mut pen, 0.25, 1.5, if *s == Severity::Error { self.danger } else { self.warning });
                }
                if self.selected == Some(p.id) {
                    mark(&mut pen, 0.45, 2., self.accent);
                }
            }
        }
        for w in &self.circuit.wires {
            let ends = (self.circuit.end_position(w.a, self.board), self.circuit.end_position(w.b, self.board));
            let (Some(a), Some(b)) = ends else { continue };
            let c = wire_curve((a.0 as f32, a.1 as f32), (b.0 as f32, b.1 as f32));
            let color = hex(WIRE_COLORS[w.color % WIRE_COLORS.len()]);
            let faint = if self.later.contains(&w.id) { 0.12 } else { 1. };
            pen.alpha = faint;
            let edge = if self.selected == Some(w.id) { self.accent } else { hex(0x000000).opacity(0.45) };
            pen.curve(&c, if self.selected == Some(w.id) { 0.62 } else { 0.44 }, edge);
            pen.curve(&c, 0.3, color);
            pen.curve(&c.map(|p| (p.0, p.1 - 0.06)), 0.08, white().opacity(0.22));
            for p in [c[0], bezier(&c, 1.)] {
                pen.dot(p, 0.24, color);
                if self.selected == Some(w.id) {
                    pen.ring(p, 0.6, 0.14, self.accent);
                }
            }
        }
        pen.alpha = 1.;
        for m in &self.mishaps {
            // On the wire or leg where it happens, or else at the corner of the part.
            let place = |e| self.circuit.end_position(e, self.board).map(|p| (p.0 as f32, p.1 as f32));
            let at = match m {
                Mishap::Loose(Spot::Leg(e)) | Mishap::Cut(Spot::Leg(e)) => place(*e),
                _ => self.circuit.part(m.at()).map(|p| p.bounds(self.board)).map(|(l, t, _, _)| (l, t)).or_else(|| {
                    let w = self.circuit.wires.iter().find(|w| w.id == m.at())?;
                    Some(bezier(&wire_curve(place(w.a)?, place(w.b)?), 0.5))
                }),
            };
            let Some((x, y)) = at else { continue };
            let color = if matches!(m, Mishap::Cut(_)) { self.danger } else { self.warning };
            pen.dot((x, y), 0.62, self.panel);
            pen.ring((x, y), 0.62, 0.14, color);
            pen.line(&[(x - 0.22, y - 0.22), (x + 0.22, y + 0.22)], 0.16, color);
            pen.line(&[(x - 0.22, y + 0.22), (x + 0.22, y - 0.22)], 0.16, color);
        }
        for (at, color) in &self.probes {
            // A pen-like tip on the spot, with its handle up and to the right.
            let end = (at.0 + 1.5, at.1 - 1.9);
            pen.line(&[*at, end], 0.5, hex(0x0b0d10).opacity(0.6));
            pen.line(&[*at, end], 0.3, *color);
            pen.dot(end, 0.42, *color);
            pen.ring(*at, 0.42, 0.16, *color);
        }
        if let Some(p) = self.hover {
            pen.ring(p, 0.45, 0.12, self.accent);
        }
        if let Some(c) = &self.pending {
            pen.curve(c, 0.3, self.accent.opacity(0.8));
        }
        if let Some(p) = &self.ghost {
            pen.alpha = 0.6;
            draw_part(&mut pen, p, self.board, &Live::default());
            pen.plain();
            pen.alpha = 1.;
        }
        for ((p, live), _) in parts().filter(|((_, live), _)| live.running) {
            if let Some(text) = live.reading.clone() {
                let (l, t, r, _) = p.bounds(self.board);
                pen.words(((l + r) / 2., t - 0.9), 11., self.text, Some(self.panel.opacity(0.88)), text.into());
            }
        }
    }

    fn paint_grid(&self, bounds: Bounds<Pixels>, pen: &mut Pen) {
        let step = if self.zoom < 9. { 10. } else { 5. };
        let (w, h) = (f32::from(bounds.size.width) / self.zoom, f32::from(bounds.size.height) / self.zoom);
        let (x0, y0) = (-self.pan.x / self.zoom, -self.pan.y / self.zoom);
        let mut y = (y0 / step).ceil() * step;
        while y < y0 + h {
            let mut x = (x0 / step).ceil() * step;
            while x < x0 + w {
                pen.dot((x, y), 1.1 / self.zoom, self.grid);
                x += step;
            }
            y += step;
        }
    }
}

impl Workspace {
    fn scene(&self, cx: &Context<Self>) -> Scene {
        let (b, board, theme) = (&self.bench, self.board(), cx.theme());
        let ghost = b.placing.zip(b.mouse).map(|((kind, turns), (x, y))| Part {
            x: x.round() as i32,
            y: y.round() as i32,
            turns,
            ..Part::new(kind)
        });
        let start = b.wiring.and_then(|e| b.circuit.end_position(e, board)).map(|p| (p.0 as f32, p.1 as f32));
        let hover = b.mouse.filter(|m| b.placing.is_none() && b.end_near(*m, board).is_some()).map(|m| (m.0.round(), m.1.round()));
        let hover = match b.mouse.filter(|_| self.scope.probing).and_then(|m| b.probe_near(m, board)) {
            Some(e) => b.circuit.end_position(e, board).map(|p| (p.0 as f32, p.1 as f32)),
            None => hover,
        };
        let probes = self.scope.simulation.channels.iter().filter_map(|c| {
            let Tip::Point(Probe::Volts(e)) = c.tip else { return None };
            let p = b.circuit.end_position(e, board)?;
            Some(((p.0 as f32, p.1 as f32), crate::theme::probe(c.color, cx)))
        }).collect();
        let (later, now) = self.guided();
        Scene {
            probes,
            later,
            // With each wire in a hole of its own, as the steps say it.
            circuit: if b.guide.is_some() { solder_core::wiring::real(&b.circuit, board) } else { b.circuit.clone() },
            board,
            live: b.circuit.parts.iter().map(|p| live_of(b, p)).collect(),
            severity: b.circuit.parts.iter().map(|p| b.severity(p.id)).collect(),
            mishaps: b.mishaps.clone(),
            selected: now.or(b.selected),
            ghost,
            pending: start.zip(b.mouse).map(|(a, m)| wire_curve(a, hover.unwrap_or(m))),
            hover: hover.or(start),
            zoom: b.zoom,
            pan: b.pan,
            grid: theme.muted_foreground.opacity(0.25),
            accent: theme.primary,
            danger: theme.danger,
            warning: theme.warning,
            panel: theme.popover,
            text: theme.foreground,
        }
    }

    pub(super) fn render_bench(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scene = self.scene(cx);
        let (bounds, fit, weak) = (self.bench.bounds.clone(), self.bench.fit.clone(), cx.weak_entity());
        let drawing = canvas(
            move |b, window, _| {
                bounds.set(b);
                if fit.get() {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| this.fit_circuit(cx));
                    });
                }
            },
            move |b, _, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| scene.paint(b, window, cx));
            },
        )
        .size_full();
        let theme = cx.theme();
        let b = &self.bench;
        let cursor = if b.placing.is_some() || b.wiring.is_some() || self.scope.probing { CursorStyle::Crosshair } else { CursorStyle::Arrow };
        let hint: SharedString = self.bench_hint();
        let tool = |id: &'static str, icon: IconName| Button::new(id).ghost().xsmall().icon(icon);
        let tools = h_flex()
            .absolute()
            .left(px(10.))
            .bottom(px(10.))
            .p_1()
            .gap_1()
            .occlude()
            .rounded(theme.radius)
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .child(tool("undo", IconName::Undo2).disabled(!b.can_undo()).tooltip_with_action("Undo", &Undo, Some("Solder"))
                .on_click(cx.listener(|this, _, window, cx| this.undo(&Undo, window, cx))))
            .child(tool("redo", IconName::Redo2).disabled(!b.can_redo()).tooltip_with_action("Redo", &Redo, Some("Solder"))
                .on_click(cx.listener(|this, _, window, cx| this.redo(&Redo, window, cx))))
            .child(tool("fit", IconName::Maximize).tooltip("Show the whole circuit")
                .on_click(cx.listener(|this, _, _, cx| this.fit_circuit(cx))))
            .child(tool("as-schematic", IconName::CircuitBoard).tooltip("Draw this circuit as a schematic")
                .on_click(cx.listener(|this, _, window, cx| this.draw_breadboard(window, cx))))
            .child(tool("parts-list", IconName::Download).tooltip("Save a list of the parts to buy, for a spreadsheet")
                .on_click(cx.listener(|this, _, window, cx| {
                    let list = solder_core::shopping::spreadsheet(&solder_core::shopping::circuit(&this.bench.circuit, this.board()));
                    this.export("parts.csv", gpui::Task::ready(Some(list)), window, cx);
                })))
            .child(tool("guide", IconName::Cable).selected(b.guide.is_some()).tooltip("Build it for real, one wire at a time")
                .on_click(cx.listener(|this, _, window, cx| this.guide_wiring(window, cx))))
            .children((!b.mishaps.is_empty()).then(|| Button::new("mend").ghost().xsmall().icon(IconName::Wrench).label(format!("Mend all ({})", b.mishaps.len()))
                .tooltip(b.mishaps.iter().map(|m| m.text(&b.circuit, self.board())).collect::<Vec<_>>().join("\n"))
                .on_click(cx.listener(|this, _, _, cx| this.mend_all(cx)))))
            .child(div().px_1().text_xs().text_color(theme.muted_foreground).child(hint));
        let unreadable = b.unreadable.as_ref().map(|why| {
            div().absolute().top(px(10.)).left(px(10.)).max_w(px(460.)).p_3().rounded(theme.radius).bg(theme.popover)
                .border_1().border_color(theme.danger)
                .child(format!("{why}. Changes made here are not saved until the file is fixed or deleted."))
        });
        let inspector = self.render_inspector(cx);
        let stage = div()
            .id("bench")
            .key_context("Bench")
            .track_focus(&self.bench.focus)
            .on_action(cx.listener(Self::rotate_selected))
            .on_action(cx.listener(Self::cancel_tool))
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::bench_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::bench_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::bench_mouse_down))
            .on_mouse_move(cx.listener(Self::bench_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::bench_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::bench_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::bench_mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::bench_mouse_up))
            .on_scroll(cx.listener(Self::bench_scroll))
            .child(drawing);
        // The cards stay outside the stage, so typing in them never triggers its single-key shortcuts.
        div()
            .relative()
            .size_full()
            .child(stage)
            .children(self.render_standstill(cx))
            .child(tools)
            .children(self.render_wiring_guide(cx))
            .children(unreadable)
            .children(inspector)
    }

    /// One line on what the mouse is over or what the current tool expects.
    fn bench_hint(&self) -> SharedString {
        let (b, board) = (&self.bench, self.board());
        if let Some((kind, _)) = b.placing {
            return format!("Click to place the {}. R turns it, Esc cancels.", kind.spec().name).into();
        }
        let over = b.mouse.and_then(|m| b.end_near(m, board)).and_then(|e| {
            let p = b.circuit.part(e.part)?;
            let name = p.terminal_name(e.terminal, board);
            let volts = match (p.kind, board_pad(board, e.terminal)) {
                (Kind::Board, Some(Pad::Io(g))) => {
                    b.frame.as_ref().and_then(|f| f.gpio.get(&g)).map(|v| format!(", {v:.2} V")).unwrap_or_default()
                }
                _ => String::new(),
            };
            Some(format!("{} {name}{volts}", p.kind.spec().name))
        });
        if self.scope.probing {
            return match over {
                Some(o) => format!("Click to put a voltage probe on {o}, or to take it away").into(),
                None => "Click a leg, hole or wire to see its voltage. Esc ends.".into(),
            };
        }
        match (over, b.wiring.is_some()) {
            (Some(o), true) => format!("Connect to {o}").into(),
            (None, true) => "Click a hole or leg to finish the wire. Esc cancels.".into(),
            (Some(o), false) => o.into(),
            (None, false) => "Drag from hole to hole to wire. Scroll to zoom, drag the background to move.".into(),
        }
    }

    fn render_inspector(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = self.bench.selected?;
        let theme = cx.theme();
        let card = v_flex()
            .absolute()
            .top(px(10.))
            .right(px(10.))
            .w(px(250.))
            .p_3()
            .gap_2()
            .occlude()
            .rounded(theme.radius)
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border);
        let remove = Button::new("remove").ghost().xsmall().icon(IconName::Trash)
            .tooltip_with_action("Remove", &Remove, Some("Solder"))
            .on_click(cx.listener(|this, _, window, cx| this.remove_selected(&Remove, window, cx)));
        if let Some(wire) = self.bench.circuit.wires.iter().find(|w| w.id == id) {
            let swatches = WIRE_COLORS.iter().enumerate().map(|(ix, c)| {
                div().id(("color", ix)).size(px(20.)).rounded_full().bg(hex(*c)).border_2().cursor_pointer()
                    .border_color(if wire.color == ix { theme.foreground } else { theme.border })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_circuit(window, cx, |c| {
                            if let Some(w) = c.wires.iter_mut().find(|w| w.id == id) {
                                w.color = ix;
                            }
                        });
                    }))
            });
            return Some(card
                .child(h_flex().justify_between().font_weight(FontWeight::SEMIBOLD).child("Wire").child(remove))
                .child(h_flex().gap_2().children(swatches))
                .children(self.render_mishaps(id, cx)));
        }
        let part = self.bench.circuit.part(id)?;
        let spec = part.kind.spec();
        let title = if part.kind == Kind::Board { self.board().name } else { spec.name };
        let rotate = Button::new("rotate").ghost().xsmall().icon(IconName::RotateCw)
            .tooltip_with_action("Turn", &Rotate, Some("Bench"))
            .on_click(cx.listener(|this, _, window, cx| this.rotate_selected(&Rotate, window, cx)));
        let reading = self.bench.frame.as_ref().and_then(|f| f.reading(part));
        let own = if let Kind::Own(own) = part.kind { Some(own) } else { None };
        let live = self.bench.state(id).zip(reading).map(|(s, r)| {
            // Without a supply of its own there is no such voltage to tell.
            let volts = if own.is_some_and(|o| o.power.is_none()) { String::new() } else { format!("{:.2} V  ", s.volts) };
            mono().text_xs().child(format!("{volts}{r}"))
        });
        let about = own.filter(|o| !o.about.is_empty()).map(|o| div().text_xs().text_color(theme.muted_foreground).child(o.about.clone()));
        let edit = own.map(|o| {
            Button::new("edit-part").ghost().xsmall().icon(IconName::File).tooltip(format!("Open {}", own::path(&o.id)))
                .on_click(cx.listener(move |this, _, window, cx| this.open_part_file(&o.id, window, cx)))
        });
        let buttons = h_flex()
            .children(edit)
            .when(part.kind.columns().is_none(), |d| d.child(rotate))
            .when(part.kind != Kind::Board, |d| d.child(remove));
        let model = (spec.models.len() > 1).then(|| {
            let (weak, current) = (cx.weak_entity(), part.model);
            Button::new("model").outline().small().w_full().dropdown_caret(true)
                .label(part.model().map_or("", |m| m.name))
                .dropdown_menu(move |menu, _, _| {
                    spec.models.iter().enumerate().fold(menu, |menu, (ix, m)| {
                        let weak = weak.clone();
                        menu.item(PopupMenuItem::new(m.name).checked(ix == current).on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.edit_circuit(window, cx, |c| {
                                    if let Some(p) = c.part_mut(id) {
                                        p.model = ix;
                                    }
                                });
                            });
                        }))
                    })
                })
        });
        let inspector = self.bench.inspector.as_ref().filter(|i| i.part == id);
        let dials: Vec<_> = inspector.into_iter().flat_map(|i| part.dials().into_iter().zip(&i.sliders)).map(|((v, now), s)| {
            let text = format!("{}: {} {}", v.label, v.show(now), v.unit);
            v_flex().gap_1().child(div().text_xs().text_color(theme.muted_foreground).child(text)).child(Slider::new(s))
        }).collect();
        let value = spec.value.filter(|v| !v.live).zip(inspector).map(|(v, i)| {
            let label = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text);
            v_flex()
                .gap_1()
                .children(i.input.as_ref().map(|input| {
                    v_flex().gap_1().child(label(format!("{} in {}", v.label, v.unit))).child(Input::new(input).small())
                }))
                .when(i.invalid, |d| {
                    d.child(div().text_xs().text_color(theme.danger).child(format!(
                        "Enter {} to {} {}.", format_value(v.min), format_value(v.max), v.unit)))
                })
        });
        let fields: Vec<_> = inspector.into_iter().flat_map(|i| part.dials().into_iter().zip(&i.fields).enumerate().map(|(ix, ((v, _), input))| {
            let hint = i.wrong.contains(&ix).then(|| div().text_xs().text_color(theme.danger).child(format!("{} to {} {}", v.min, v.max, v.unit)));
            v_flex().gap_0p5()
                .child(h_flex().gap_2().text_xs()
                    .child(div().flex_1().min_w_0().text_color(theme.muted_foreground).child(v.label))
                    .child(div().w(px(76.)).child(Input::new(input).xsmall()))
                    .child(div().w(px(28.)).whitespace_nowrap().text_color(theme.muted_foreground).child(v.unit)))
                .children(hint)
        })).collect();
        let faults = self.bench.faults.iter().filter(|f| f.part == id).map(|f| (f.severity, f.message.clone()));
        let alerts = self.bench.alerts.iter().filter(|a| a.0 == id).map(|a| (Severity::Error, a.1.clone()));
        let notes: Vec<_> = faults.chain(alerts).map(|(s, text)| {
            div().text_xs().text_color(if s == Severity::Error { theme.danger } else { theme.warning }).child(text)
        }).collect();
        Some(card
            .child(h_flex().justify_between().font_weight(FontWeight::SEMIBOLD).child(title).child(buttons))
            .children(about)
            .children(model)
            .children(dials)
            .children(fields)
            .children(value)
            .children(live)
            .children(notes)
            .children(self.render_mishaps(id, cx)))
    }

    /// What is broken here, and a menu of what else can go wrong.
    fn render_mishaps(&self, id: u32, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (c, board) = (&self.bench.circuit, self.board());
        let all: Vec<_> = Mishap::of(c, id, board).into_iter().map(|m| (m, m.title(c, board), self.bench.mishaps.contains(&m))).collect();
        if all.is_empty() {
            return None;
        }
        let now: Vec<_> = all.iter().filter(|m| m.2).map(|m| div().text_xs().text_color(cx.theme().warning).child(format!("{}, on purpose", m.1))).collect();
        let weak = cx.weak_entity();
        Some(v_flex().gap_1().children(now).child(
            Button::new("break").outline().xsmall().w_full().icon(IconName::Zap).label("Break it").dropdown_caret(true)
                .tooltip("See what your robot does when this fails. Only in the simulation, and never saved")
                .dropdown_menu(move |menu, _, _| {
                    all.iter().fold(menu, |menu, (m, title, on)| {
                        let (weak, m) = (weak.clone(), *m);
                        menu.item(PopupMenuItem::new(title.clone()).checked(*on).on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| this.toggle_mishap(m, cx));
                        }))
                    })
                }),
        ))
    }

    pub(super) fn render_palette(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (board, theme) = (self.board(), cx.theme());
        let armed = self.bench.placing.map(|p| p.0);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut group = "";
        let own = self.bench.shelf.parts();
        for spec in own::specs(&own).filter(|s| s.kind != Kind::Board) {
            if spec.group != group {
                group = spec.group;
                rows.push(div().px_3().pt_3().pb_1().text_xs().text_color(theme.muted_foreground).child(group).into_any_element());
            }
            let kind = spec.kind;
            rows.push(
                h_flex()
                    .id(if let Kind::Own(own) = kind { SharedString::from(own::path(&own.id)) } else { spec.name.into() })
                    .mx_1()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .when(armed == Some(kind), |d| d.bg(theme.list_active))
                    .hover(|d| d.bg(theme.list_hover))
                    .child(icon(kind, board))
                    .child(div().flex_1().min_w_0().truncate().child(spec.name))
                    .on_click(cx.listener(move |this, _, window, cx| this.place(kind, window, cx)))
                    .into_any_element(),
            );
        }
        if own.is_empty() {
            rows.push(div().px_3().pt_3().pb_1().text_xs().text_color(theme.muted_foreground).child(own::GROUP).into_any_element());
        }
        let this = cx.weak_entity();
        rows.push(
            div().px_3().pt_1().child(
                Button::new("new-block").ghost().xsmall().icon(IconName::Plus).label("New block").dropdown_caret(true)
                    .tooltip("A chip of your own in Verilog, SystemVerilog, Verilog-A or Verilog-AMS")
                    .dropdown_menu(move |menu, _, _| {
                        let menu = block::LANGUAGES.into_iter().fold(menu, |menu, l| {
                            let this = this.clone();
                            menu.item(PopupMenuItem::new(format!("{}: {}", block::title(l), block::about(l))).on_click(move |_, window, cx| {
                                let this = this.clone();
                                crate::schematic::ask_block(l, window, cx, move |line, window, cx| this.update(cx, |w, cx| w.new_block(l, line, window, cx)).unwrap_or(Ok(())));
                            }))
                        });
                        own::verilog::EXAMPLES.iter().fold(menu.separator(), |menu, e| {
                            let this = this.clone();
                            menu.item(PopupMenuItem::new(format!("{} in Verilog-A, {}", e.title, e.about)).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |w, cx| w.block_example(e, window, cx));
                            }))
                        })
                    }),
            ).into_any_element(),
        );
        rows.push(
            div().px_3().pt_1().child(
                Button::new("new-part").ghost().xsmall().icon(IconName::Plus).label("New part")
                    .tooltip("Describe a part of your own in a small file that you can share")
                    .on_click(cx.listener(|this, _, window, cx| this.new_part(window, cx))),
            ).into_any_element(),
        );
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .child(panel_header("Parts", cx))
            .child(v_flex().flex_1().min_h_0().pb_3().overflow_y_scrollbar().children(rows))
    }
}

/// The part itself, drawn small.
fn icon(kind: Kind, board: &'static Board) -> impl IntoElement {
    const SIDE: f32 = 30.;
    canvas(|_, _, _| {}, move |b, _, window, cx| {
        let part = Part::new(kind);
        let (l, t, r, bottom) = part.bounds(board);
        let legs = kind.spec().terminals.iter().map(|t| t.2 as f32 + 0.2).fold(bottom, f32::max);
        // Only a corner of a breadboard fits.
        let (r, legs) = if kind.columns().is_some() { (l + 9., t + 9.) } else { (r, legs) };
        let zoom = SIDE / (r - l).max(legs - t);
        let middle = b.origin + point(px(SIDE / 2.), px(SIDE / 2.));
        let origin = middle - point(px((l + r) / 2. * zoom), px((t + legs) / 2. * zoom));
        window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| {
            let mut pen = Pen { window, cx, origin, zoom, at: (0., 0.), turns: 0, alpha: 1. };
            draw_part(&mut pen, &part, board, &Live::default());
        });
    })
    .flex_none()
    .size(px(SIDE))
}

#[cfg(test)]
mod tests {
    use super::bands;

    #[test]
    fn resistor_bands_match_the_code() {
        // 220 ohm: red red brown. 4.7 k: yellow violet red.
        assert_eq!(bands(220.)[..3], [0xd23b30, 0xd23b30, 0x7a4a24]);
        assert_eq!(bands(4700.)[..3], [0xe8cf3c, 0x8a4fb0, 0xd23b30]);
        assert_eq!(bands(1000.)[..3], [0x7a4a24, 0x1c1c1c, 0xd23b30]);
    }
}
