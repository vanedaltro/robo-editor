use super::*;
use crate::board::by_id;
use crate::circuit::End;
use crate::engine::Pin;
use crate::solve::World;

/// A colour display on the usual pins, with its real supply voltages.
struct Rig {
    c: Circuit,
    b: &'static Board,
    bus: Bus,
    display: u32,
}

const WIRES: [(&str, &str); 7] = [("GND", "GND"), ("VCC", "3V3"), ("SCK", "GPIO18"), ("MOSI", "GPIO23"), ("RES", "GPIO4"), ("DC", "GPIO2"), ("CS", "GPIO5")];

impl Rig {
    fn new(model: usize, wires: &[(&str, &str)]) -> Self {
        let b = by_id("esp32-devkit-v1").unwrap();
        let mut c = Circuit::new(b);
        let board = c.board_part().unwrap().id;
        let display = c.add(Kind::Tft, 40, 40);
        c.part_mut(display).unwrap().model = model;
        for (leg, pad) in wires {
            let end = |part: u32, name: &str| End { part, terminal: c.part(part).unwrap().terminal(name, b).unwrap() };
            let (x, y) = (end(display, leg), end(board, pad));
            c.connect(x, y, 0);
        }
        let mut r = Self { bus: Bus::new(&c, b), c, b, display };
        r.frame();
        r
    }

    fn frame(&mut self) -> Frame {
        let mut frame = World::new(self.c.clone(), self.b).step(&[(5, Pin::PullUp)].into(), 0.01).0;
        self.bus.follow(&mut frame);
        frame
    }

    fn picture(&mut self) -> Option<Arc<Picture>> {
        let id = self.display;
        self.frame().pictures.remove(&id)
    }

    fn send(&mut self, events: &str) {
        assert_eq!(self.bus.answer(&format!("0 18 19 23 0 0 {events}")), None);
    }

    /// What `Adafruit_ST7735::initR` and `setRotation(0)` say that matters here.
    fn begin(&mut self, order: &str) {
        self.send(&format!("p4=1 p5=0 p2=0 w01 w11 w3a p2=1 w05 p2=0 w36 p2=1 w{order} p2=0 w29"));
    }

    /// Fills a rectangle from (x, y) with one colour.
    fn fill(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        let data = format!("{color:04x}").repeat((w * h) as usize);
        self.send(&format!("p2=0 w2a p2=1 w{x:04x}{:04x} p2=0 w2b p2=1 w{y:04x}{:04x} p2=0 w2c p2=1 w{data}", x + w - 1, y + h - 1));
    }
}

const RED: u16 = 0xf800;

#[test]
fn a_picture_arrives_upright_and_in_its_colours() {
    let mut r = Rig::new(0, &WIRES);
    assert_eq!(r.picture(), None, "dark until it is told to light up");
    r.begin("c0");
    r.fill(3, 4, 2, 5, RED);
    let p = r.picture().unwrap();
    assert_eq!((p.width, p.height(), p.brightness), (128, 160, 1.));
    assert_eq!(p.blocks(), [(3, 4, 5, 9, 0xff0000)]);
    // Turned a quarter: along the top is now down the right side.
    r.send("p2=0 w36 p2=1 wa0");
    r.fill(0, 0, 10, 1, 0x001f);
    assert!(r.picture().unwrap().blocks().contains(&(127, 0, 128, 10, 0x0000ff)));
}

/// The two versions differ in ways that show at once if the code is for the other one.
#[test]
fn the_green_tab_has_a_margin_and_swapped_colours() {
    let mut r = Rig::new(1, &WIRES);
    r.begin("c8");
    r.fill(2, 1, 1, 1, RED);
    assert_eq!(r.picture().unwrap().blocks(), [(0, 0, 1, 1, 0xff0000)]);
    r.send("p2=0 w36 p2=1 wc0");
    r.fill(2, 1, 1, 1, RED);
    assert_eq!(r.picture().unwrap().blocks(), [(0, 0, 1, 1, 0x0000ff)]);
}

#[test]
fn other_depths_and_inversion() {
    let mut r = Rig::new(0, &WIRES);
    r.begin("c0");
    r.send("p2=0 w3a p2=1 w03 p2=0 w2a p2=1 w00000001 p2=0 w2b p2=1 w00000000 p2=0 w2c p2=1 wf000f0");
    assert_eq!(r.picture().unwrap().blocks().len(), 2);
    r.send("p2=0 w3a p2=1 w06 p2=0 w2c p2=1 wfc0000 w0000fc");
    assert_eq!(r.picture().unwrap().blocks(), [(0, 0, 1, 1, 0xff0000), (1, 0, 2, 1, 0x0000ff)]);
    r.send("p2=0 w21");
    assert_eq!(r.picture().unwrap().colors()[0].0, 0xffffff);
}

#[test]
fn only_a_selected_part_with_power_and_clock_listens() {
    let dark = |wires: &[(&str, &str)]| {
        let mut r = Rig::new(0, wires);
        r.begin("c0");
        r.fill(0, 0, 4, 4, RED);
        r.picture().is_none_or(|p| p.blocks().is_empty())
    };
    assert!(!dark(&WIRES));
    for gone in ["GND", "VCC", "SCK", "MOSI", "DC", "CS"] {
        let wires: Vec<_> = WIRES.into_iter().filter(|w| w.0 != gone).collect();
        assert!(dark(&wires), "without {gone}");
    }
    // The reset line has a pull-up on the module.
    assert!(!dark(&WIRES.into_iter().filter(|w| w.0 != "RES").collect::<Vec<_>>()));
    let mut r = Rig::new(0, &WIRES);
    r.begin("c0");
    r.send("p5=1");
    r.fill(0, 0, 4, 4, RED);
    assert!(r.picture().unwrap().blocks().is_empty(), "not selected");
}

#[test]
fn a_reset_and_a_loss_of_power_turn_it_off() {
    let mut r = Rig::new(0, &WIRES);
    r.begin("c0");
    assert!(r.picture().is_some());
    r.send("p4=0 p4=1");
    assert!(r.picture().is_none());
    r.begin("c0");
    let mut off = Frame::default();
    off.parts.insert(r.display, Default::default());
    r.bus.follow(&mut off);
    assert!(r.picture().is_none());
}

#[test]
fn bits_moved_by_hand_and_the_wrong_mode() {
    let mut r = Rig::new(0, &WIRES);
    assert_eq!(r.bus.wires(), "18 23");
    r.begin("c0");
    r.send("p2=0 b00101000");
    assert!(r.picture().is_none(), "0x28 turns the display off");
    r.send("b0010 b1001");
    assert!(r.picture().is_some());
    r.bus.answer("0 18 19 23 1 0 w28");
    let alerts = r.frame().alerts;
    assert!(alerts.iter().any(|a| a.1.contains("mode 1")), "{alerts:?}");
}

#[test]
fn requests_are_text() {
    let mut r = Rig::new(0, &WIRES);
    assert_eq!(r.bus.answer("7 18 19 23 0 0 p5=0 w0102").as_deref(), Some("7 ffff"), "it has no data line back");
    assert_eq!(r.bus.answer("8 -1 -1 -1 0 0 w01").as_deref(), Some("8 ff"));
    for odd in ["", "nonsense", "1 2", "0 18 19 23 0 0 q", "0 18 19 23 0 0 p", "0 18 19 23 0 0 p300=1", "0 18 19 23 0 0 wzz"] {
        assert_eq!(r.bus.answer(odd), None, "{odd}");
    }
}

#[test]
fn blocks_cover_exactly_the_picture() {
    let mut p = Picture { width: 7, pixels: vec![0; 7 * 9], brightness: 1. };
    let mut seed = 1u32;
    for pixel in &mut p.pixels {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        *pixel = [0, RED, 0x07e0][(seed >> 16) as usize % 3];
    }
    let mut again = vec![0; p.pixels.len()];
    for (l, t, r, b, color) in p.blocks() {
        for (x, y) in (t..b).flat_map(|y| (l..r).map(move |x| (x, y))) {
            assert_eq!(std::mem::replace(&mut again[y * 7 + x], color), 0, "twice");
        }
    }
    assert_eq!(again, p.pixels.iter().map(|c| rgb(*c)).collect::<Vec<_>>());
    assert_eq!(p.braille().len(), 3);
}
