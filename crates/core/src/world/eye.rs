//! What a camera on the robot sees, as the bytes that the driver of the ESP32 gives.

use super::draw::{DARK, Mesh, Paint};
use super::place::Placed;

/// Half the height of the picture at a distance of 1. The lens of an OV2640 sees 66 degrees
/// across its diagonal.
const SLOPE: f64 = 0.39;
/// The room as a camera has it: light above the walls, and a floor without a grid.
const ROOM: Paint = Paint { sky: 0xc9d2d6, grid: DARK.floor, ..DARK };

/// Numbers of `pixformat_t`.
const RGB565: u8 = 0;
const GRAY: u8 = 3;
const JPEG: u8 = 4;
const RGB888: u8 = 5;

pub const NO_CAMERA: u8 = 4;
pub const NO_WORLD: u8 = 5;

/// Red, green, blue and opacity of every dot. Nothing without a camera in a world.
pub fn picture(placed: &Placed, size: (usize, usize)) -> Option<Vec<u8>> {
    let (scene, eye) = (placed.scene.as_ref()?, placed.eyes.first()?);
    Some(Mesh::room(scene, &ROOM).seen_from(&eye.1, SLOPE, &ROOM, size))
}

/// The answer to `solderLook` in esp_camera.h: 0 and the picture, or what is missing.
pub fn answer(placed: Option<&Placed>, there: bool, ask: &[u8], want: usize) -> (u8, Vec<u8>) {
    let [w0, w1, h0, h1, format, turned, quality] = *ask else { return (NO_CAMERA, Vec::new()) };
    if !there {
        return (NO_CAMERA, Vec::new());
    }
    let (w, h) = (usize::from(w0) | usize::from(w1) << 8, usize::from(h0) | usize::from(h1) << 8);
    if want == 0 {
        return (0, Vec::new());
    }
    let dot = match format { GRAY => 1, RGB565 => 2, RGB888 => 3, JPEG => 0, _ => return (NO_WORLD, Vec::new()) };
    if w > 640 || h > 480 || if format == JPEG { want < 4 } else { w * h * dot != want } {
        return (NO_WORLD, Vec::new());
    }
    let Some(seen) = placed.and_then(|p| picture(p, (w, h))) else { return (NO_WORLD, Vec::new()) };
    if format == JPEG {
        let mut straight = seen;
        if turned != 0 {
            let old = straight.clone();
            for (i, dot) in straight.chunks_exact_mut(4).enumerate() {
                let (x, y) = (if turned & 1 != 0 { w - 1 - i % w } else { i % w }, if turned & 2 != 0 { h - 1 - i / w } else { i / w });
                dot.copy_from_slice(&old[(y * w + x) * 4..][..4]);
            }
        }
        // As on the chip, a picture has to fit where it goes. Then it is made a little worse.
        let file = (quality.min(63)..=63).step_by(6).map(|q| super::jpeg::encode(&straight, (w, h), q)).find(|f| f.len() + 4 <= want);
        let Some(file) = file else { return (NO_WORLD, Vec::new()) };
        let mut out = (file.len() as u32).to_le_bytes().to_vec();
        out.extend(file);
        return (0, out);
    }
    let mut out = Vec::with_capacity(want);
    for y in 0..h {
        for x in 0..w {
            let (x, y) = (if turned & 1 != 0 { w - 1 - x } else { x }, if turned & 2 != 0 { h - 1 - y } else { y });
            let [r, g, b] = [0, 1, 2].map(|i| seen[(y * w + x) * 4 + i]);
            match format {
                GRAY => out.push(((u32::from(r) * 77 + u32::from(g) * 150 + u32::from(b) * 29) >> 8) as u8),
                // The high byte comes first, as from the camera.
                RGB565 => out.extend([r & 0xf8 | g >> 5, (g << 3) & 0xe0 | b >> 3]),
                _ => out.extend([b, g, r]),
            }
        }
    }
    (0, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circuit::{Circuit, Kind};
    use crate::world::{Scene, Shape, Thing};

    /// A robot in the middle that looks along x, with its camera tilted down.
    fn view(tilt: f64, things: Vec<Shape>, at: [f64; 2]) -> Vec<u8> {
        let mut c = Circuit::default();
        let id = c.add(Kind::Camera, 0, 0);
        let mut s = Scene::of(&c);
        (s.robot.at, s.robot.heading) = ([500., 500.], 0.);
        s.robot.mounts.iter_mut().find(|m| m.part == id).unwrap().tilt = tilt;
        s.things = things.into_iter().enumerate().map(|(i, shape)| Thing { id: 100 + i as u32, at, turn: 0., shape, extra: Default::default() }).collect();
        let p = Placed::start(&s, &c);
        let (code, back) = answer(Some(&p), true, &[160, 0, 120, 0, GRAY, 0, 0], 160 * 120);
        assert_eq!((code, back.len()), (0, 160 * 120));
        back
    }

    #[test]
    fn a_camera_sees_a_line_on_the_floor_where_it_is() {
        let tape = |y: f64| Shape::Line { points: vec![[-400., y], [900., y]], width: 19., reflection: 5., closed: false };
        // The middle of what is dark in the lowest row, from left to right.
        let find = |v: &[u8]| {
            let dark: Vec<usize> = (0..160).filter(|x| v[119 * 160 + x] < 100).collect();
            assert!(dark.len() > 5, "no line");
            dark.iter().sum::<usize>() as f64 / dark.len() as f64
        };
        let (middle, left, right) = (view(45., vec![tape(0.)], [500., 500.]), view(45., vec![tape(25.)], [500., 500.]), view(45., vec![tape(-25.)], [500., 500.]));
        let (m, l, r) = (find(&middle), find(&left), find(&right));
        assert!((m - 79.5).abs() < 1. && (l + r - 159.).abs() < 1. && l < 60., "{l} {m} {r}");
        // Without a line, the floor is as light everywhere.
        let floor = view(45., Vec::new(), [500., 500.]);
        assert!(floor[119 * 160..].iter().all(|v| v.abs_diff(floor[119 * 160]) < 8));
    }

    #[test]
    fn a_dark_box_ahead_grows_as_it_comes_nearer() {
        let cube = || vec![Shape::Box { length: 60., width: 60., height: 200., reflection: 2. }];
        let dark = |at: f64| view(0., cube(), [at, 500.]).iter().filter(|v| **v < 60).count();
        let (far, near) = (dark(1000.), dark(750.));
        assert!(far > 200 && near > 3 * far, "{far} {near}");
    }

    #[test]
    fn it_says_what_is_missing_and_turns_the_picture() {
        assert_eq!(answer(None, false, &[160, 0, 120, 0, GRAY, 0, 0], 0).0, NO_CAMERA);
        assert_eq!(answer(None, true, &[160, 0, 120, 0, GRAY, 0, 0], 0).0, 0);
        assert_eq!(answer(None, true, &[160, 0, 120, 0, GRAY, 0, 0], 160 * 120).0, NO_WORLD);
        assert_eq!(answer(None, true, &[255, 255, 255, 255, GRAY, 0, 0], 65535 * 65535).0, NO_WORLD);
    }

    #[test]
    fn a_jpeg_has_its_length_before_it_and_fits() {
        let mut c = Circuit::default();
        c.add(Kind::Camera, 0, 0);
        let p = Placed::start(&Scene::of(&c), &c);
        let ask = |quality| answer(Some(&p), true, &[160, 0, 120, 0, JPEG, 0, quality], 160 * 120);
        let ((code, fine), (_, coarse)) = (ask(0), ask(40));
        let n = u32::from_le_bytes(fine[..4].try_into().unwrap()) as usize;
        assert_eq!((code, n), (0, fine.len() - 4));
        assert!(fine[4..].starts_with(&[0xff, 0xd8]) && fine.ends_with(&[0xff, 0xd9]) && coarse.len() < fine.len());
    }

    #[test]
    fn pictures_for_looking_at() {
        let Ok(dir) = std::env::var("SOLDER_PICTURES") else { return };
        let mut c = Circuit::starter(crate::project::Template::LineFollower, crate::board::by_id("esp32-devkit-v1").unwrap());
        c.add(Kind::Camera, 60, 0);
        let mut s = Scene::starter(crate::project::Template::LineFollower, &c).unwrap();
        s.adopt(&c);
        let p = Placed::start(&s, &c);
        let seen = picture(&p, (320, 240)).unwrap();
        for (name, quality) in [("fine", 5), ("usual", 12), ("coarse", 60)] {
            std::fs::write(format!("{dir}/{name}.jpg"), super::super::jpeg::encode(&seen[..(320 * 237) * 4], (320, 237), quality)).unwrap();
        }
        std::fs::write(format!("{dir}/eye.rgba"), seen).unwrap();
        let all = Mesh::of(&s, &c, Some(&p), None, &[], &DARK);
        let near = crate::world::draw::Camera { target: p.motion.robot.at, around: 2.3, above: 0.45, away: 0.55, flat: false };
        std::fs::write(format!("{dir}/robot.rgba"), all.picture(&near, &DARK, (320, 240), 2)).unwrap();
    }
}
