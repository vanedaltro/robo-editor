use super::math::{Quat, V3, v3};
use super::mechanics::{Drive, Mechanics, Rover, tilt};
use super::place::Sense;
use super::scene::{Scene, Shape};
use super::shapes::Room;
use super::*;
use crate::board::by_id;
use crate::circuit::{Circuit, Kind};
use crate::engine::{Engine, Pin};
use std::collections::BTreeMap;

/// Two motors, 1 on the left and 2 on the right, and some sensors.
fn circuit(more: &[Kind]) -> Circuit {
    let mut c = Circuit::default();
    for (i, k) in [Kind::DcMotor, Kind::DcMotor].iter().chain(more).enumerate() {
        c.parts.push(crate::circuit::Part { id: i as u32 + 1, x: i as i32 * 12, ..crate::circuit::Part::new(*k) });
    }
    c
}
fn near(a: f64, b: f64, by: f64) {
    assert!((a - b).abs() <= by, "{a} is not {b} ± {by}");
}

#[test]
fn rotations_follow_the_conventions_of_rustscape() {
    let left = Quat::about(V3::UP, std::f64::consts::FRAC_PI_2);
    near(left.w, std::f64::consts::FRAC_1_SQRT_2, 1e-12);
    near((left.turn(v3(1., 0., 0.)) - v3(0., 1., 0.)).length(), 0., 1e-12);
    let (p, r, h) = tilt(Quat::facing(0.7, 0.2, -0.1));
    [(p, 0.2), (r, -0.1), (h, 0.7)].iter().for_each(|(a, b)| near(*a, *b, 1e-9));
    assert!(Quat::facing(0., 0.3, 0.).turn(v3(1., 0., 0.)).z > 0., "its nose is up");
}

#[test]
fn a_robot_reaches_the_speed_that_its_torque_and_friction_allow() {
    let s = Scene { things: Vec::new(), floor: scene::Floor { width: 90_000., ..Scene::of(&circuit(&[])).floor }, ..Scene::of(&circuit(&[])) };
    let mut m = Rover::new(&s);
    let torque = 0.08;
    let run = (0..100).map(|_| m.step(&[(1, Drive::Torque(torque, crate::motor::Motor::default().rotor())), (2, Drive::Torque(torque, crate::motor::Motor::default().rotor()))], 0.01)).last().unwrap();
    // By hand: both rotors, and the mass of the robot at the radius of its wheels.
    let (r, mass) = (0.0325, 0.6);
    let load = mass * mechanics::GRAVITY / 2.;
    let gain = 2. * (torque - 0.0195 - 0.015 * load * r) / (2. * 1.86e-3 + mass * r * r);
    near(run.speed.0, gain * r, gain * r * 0.02);
    near(run.shafts[0].speed * r, run.speed.0, 0.01);
    near(run.robot.at.y, 0.75, 1e-6);
    assert!(!run.touches && run.slips == [false, false]);
    // Without a drive it stops, and does not go back.
    let end = (0..1000).map(|_| m.step(&[], 0.01)).last().unwrap();
    near(end.speed.0, 0., 1e-3);
}

#[test]
fn wheels_steer_grip_and_slide() {
    let s = Scene::of(&circuit(&[]));
    let mut m = Rover::new(&s);
    // One forward and one back turns on the spot, by the way of the wheels over half their gap.
    let w = 4.;
    let run = (0..100).map(|_| m.step(&[(1, Drive::Speed(-w)), (2, Drive::Speed(w))], 0.01)).last().unwrap();
    near(run.spin, w * 0.0325 / 0.075, 0.1);
    near((run.robot.at - v3(0.5, 0.75, 0.)).length(), 0., 0.01);
    assert!(tilt(run.robot.turn).2 > 0.5, "to the left");
    // On ice, the wheels turn and the robot hardly moves.
    let mut ice = s.clone();
    ice.robot.grip = 0.02;
    let mut m = Rover::new(&ice);
    let run = (0..50).map(|_| m.step(&[(1, Drive::Torque(0.3, crate::motor::Motor::default().rotor())), (2, Drive::Torque(0.3, crate::motor::Motor::default().rotor()))], 0.01)).last().unwrap();
    near(run.speed.0, 0.02 * mechanics::GRAVITY * 0.5, 0.02);
    assert!(run.slips == [true, true] && run.shafts[0].speed > 30.);
}

#[test]
fn walls_stop_a_robot_and_it_does_not_go_through() {
    for round in [false, true] {
        for heading in [0., 25., 90., 200.] {
            for (n, thing) in [Shape::Box { length: 60., width: 300., height: 100., reflection: 80. }, Shape::Post { diameter: 80., height: 100., reflection: 80. }].into_iter().enumerate() {
                let mut s = Scene::of(&circuit(&[]));
                s.robot.body.round = round;
                s.robot.heading = heading;
                let way = f64::to_radians(heading);
                s.add(thing, [500. + 400. * way.cos(), 750. + 400. * way.sin()], heading);
                let mut m = Rover::new(&s);
                let mut touched = false;
                for _ in 0..400 {
                    let run = m.step(&[(1, Drive::Torque(0.1, crate::motor::Motor::default().rotor())), (2, Drive::Torque(0.1, crate::motor::Motor::default().rotor()))], 0.01);
                    touched |= run.touches;
                    let at = run.robot.at;
                    assert!(at.x.is_finite() && (0. ..2.).contains(&at.x) && (0. ..1.5).contains(&at.y), "{round} {heading} {n}: {at:?}");
                    let way_on = (at - v3(0.5, 0.75, 0.)).dot(v3(way.cos(), way.sin(), 0.));
                    // It may turn away along a post, but not get through a wall that is hit straight.
                    assert!(n == 1 || way_on < 0.4, "{round} {heading}: {way_on}");
                    assert!(run.speed.0.hypot(run.speed.1) < 3. && run.spin.abs() < 40., "{round} {heading} {n}: {run:?}");
                }
                assert!(touched, "{round} {heading} {n}");
            }
        }
    }
}

#[test]
fn a_ramp_is_climbed_and_leans_the_robot() {
    let mut s = Scene::of(&circuit(&[Kind::MotionSensor]));
    s.add(Shape::Ramp { length: 800., width: 400., height: 100., reflection: 80. }, [1100., 750.], 0.);
    let mut m = Rover::new(&s);
    let mut most: (f64, f64) = (0., 0.);
    for _ in 0..590 {
        let run = m.step(&[(1, Drive::Speed(5.)), (2, Drive::Speed(5.))], 0.01);
        assert!(!run.touches || run.robot.at.x > 1.4, "{run:?}");
        most = (most.0.max(tilt(run.robot.turn).0.to_degrees()), most.1.max(run.robot.at.z));
    }
    near(most.0, (100f64 / 800.).atan().to_degrees(), 0.5);
    assert!(most.1 > 0.08, "{most:?}");
    // Left alone on it, dry friction holds it.
    s.robot.at = [1100., 750.];
    let mut m = Rover::new(&s);
    let z = m.step(&[], 0.01).robot.at.z;
    let run = (0..300).map(|_| m.step(&[], 0.01)).last().unwrap();
    near(run.robot.at.x, 1.1, 0.01);
    near(run.robot.at.z, z, 0.002);
}

#[test]
fn sensors_see_walls_lines_and_lamps() {
    let c = circuit(&[Kind::Ultrasonic, Kind::LaserSensor, Kind::LineArray, Kind::LineSensor, Kind::Button, Kind::LightSensor, Kind::MotionSensor]);
    let mut s = Scene::of(&c);
    let m = |s: &mut Scene, part: u32, at: [f64; 3]| s.robot.mounts.iter_mut().find(|m| m.part == part).unwrap().at = at;
    m(&mut s, 3, [100., 0., 50.]);
    m(&mut s, 4, [100., 0., 50.]);
    // A wall 600 mm ahead of the robot's point.
    s.add(Shape::Box { length: 20., width: 800., height: 120., reflection: 40. }, [1110., 750.], 0.);
    // A line across, below the middle of the array, 10 mm to its left.
    s.add(Shape::Line { points: vec![[-300., 0.], [300., 0.]], width: 19., closed: false, reflection: 5. }, [500., 760.], 0.);
    s.add(Shape::Lamp { height: 400., light: 80. }, [625., 750.], 0.);
    let mut w = World::new(Box::new(Nothing), &c);
    w.set_scene(Some(s.clone()));
    let mut look = || w.step(&BTreeMap::new(), 0.01).0.place.unwrap();
    let p = look();
    let dial = |p: &Placed, part: u32, ix: usize| match &p.senses[&part] { Sense::Dials(d) => d.iter().find(|d| d.0 == ix).unwrap().1, s => panic!("{s:?}") };
    near(dial(&p, 3, 0), 50., 0.3);
    // A little of the floor is in its cone too.
    near(dial(&p, 4, 0), 495., 12.);
    near(dial(&p, 4, 1), 42., 4.);
    let Sense::Dark(dark) = &p.senses[&5] else { panic!() };
    // The third from the left is 14 mm to the left, the fourth 5 mm.
    assert!(dark[3] > 0.8 && dark[2] > 0.8 && dark[0] < 0.05 && dark[6] < 0.05, "{dark:?}");
    assert_eq!(p.senses[&7], Sense::Held(false));
    assert!(dial(&p, 8, 0) > 50., "under the lamp");
    near(dial(&p, 9, 0), 0., 0.01);
    // Something slanted sends the sound away, but not the light.
    s.things[0].turn = 60.;
    w.set_scene(Some(s.clone()));
    let p = w.step(&BTreeMap::new(), 0.01).0.place.unwrap();
    assert!(dial(&p, 3, 0) > 80. && dial(&p, 4, 0) < 600., "{:?}", p.senses);
    // Right at the wall, the button is pressed.
    s.things[0].turn = 0.;
    s.robot.at = [1100. - 135.5 - 1., 750.];
    w.set_scene(Some(s));
    assert_eq!(w.step(&BTreeMap::new(), 0.01).0.place.unwrap().senses[&7], Sense::Held(true));
}

/// An engine without a circuit.
struct Nothing;
impl Engine for Nothing {
    fn set_circuit(&mut self, _: Circuit) {}
    fn set_pressed(&mut self, _: std::collections::HashSet<u32>) {}
    fn step(&mut self, _: &BTreeMap<u8, Pin>, _: f64) -> (crate::engine::Frame, crate::engine::Sensed) {
        Default::default()
    }
}

#[test]
fn the_motors_of_a_circuit_move_the_robot_and_feel_its_weight() {
    let board = by_id("esp32-devkit-v1").unwrap();
    let mut c = Circuit::default();
    let bat = c.add(Kind::Battery, 0, 0);
    c.part_mut(bat).unwrap().value = 6.;
    let motors = [c.add(Kind::DcMotor, 10, 0), c.add(Kind::DcMotor, 20, 0)];
    for m in motors {
        for t in ["+", "-"] {
            let end = |c: &Circuit, id: u32| crate::circuit::End { part: id, terminal: c.part(id).unwrap().terminal(t, board).unwrap() };
            let (a, b) = (end(&c, bat), end(&c, m));
            c.connect(a, b, 0);
        }
    }
    let run = |scene: Option<Scene>, seconds: f64| {
        let mut e = crate::engine::builtin(c.clone(), board);
        e.set_scene(scene);
        (0..(seconds * 100.) as usize).map(|_| e.step(&BTreeMap::new(), 0.01).0).last().unwrap()
    };
    let mut s = Scene::of(&c);
    s.floor.width = 90_000.;
    let (free, driven) = (run(None, 3.), run(Some(s.clone()), 3.));
    let place = driven.place.unwrap();
    // Rolling costs a little speed, and the wheels do not slip.
    assert!(free.place.is_none() && free.parts[&motors[0]].rpm > driven.parts[&motors[0]].rpm + 0.3, "{} {}", free.parts[&motors[0]].rpm, driven.parts[&motors[0]].rpm);
    near(place.motion.speed.0, driven.parts[&motors[0]].rpm as f64 / 60. * std::f64::consts::TAU * 0.0325, 0.02);
    // A heavy robot speeds up more slowly and takes more current meanwhile.
    let light = run(Some(s.clone()), 0.2);
    s.robot.mass = 5000.;
    let heavy = run(Some(s.clone()), 0.2);
    assert!(heavy.parts[&motors[0]].rpm < light.parts[&motors[0]].rpm * 0.7 && heavy.parts[&motors[0]].amps > light.parts[&motors[0]].amps * 1.2);
    // Against a wall its motors stall or its wheels slip.
    s.robot.mass = 2500.;
    s.robot.grip = 1.5;
    s.add(Shape::Box { length: 50., width: 600., height: 100., reflection: 80. }, [800., 750.], 0.);
    let stuck = run(Some(s), 3.);
    let part = &stuck.parts[&motors[0]];
    assert!(stuck.place.unwrap().motion.touches && part.rpm.abs() < 5. && part.amps > 1.3, "{part:?}");
}

#[test]
fn the_file_keeps_everything_and_says_what_is_wrong() {
    let c = circuit(&[Kind::Servo, Kind::Ultrasonic]);
    let mut s = Scene::of(&c);
    for (_, new) in Shape::NEW {
        s.add(new(), [1500., 300.], 10.);
    }
    let text = s.to_text();
    assert_eq!(Scene::from_text(&text).unwrap(), s);
    // What a newer version adds stays.
    let more = text.replacen("\"solder_world\": 1", "\"solder_world\": 1, \"weather\": \"rain\"", 1);
    assert!(Scene::from_text(&more).unwrap().to_text().contains("rain"));
    for (a, b) in [("\"solder_world\": 1", "\"solder_world\": 2"), ("\"mass\": 600.0", "\"mass\": 0"), ("\"width\": 2000.0", "\"width\": 1e9"), ("{", "[")] {
        assert!(text.contains(a) && Scene::from_text(&text.replacen(a, b, 1)).is_err(), "{a}");
    }
    assert_eq!(check::check(&s, &c), Vec::<String>::new());
    // Parts come and go.
    let mut other = circuit(&[]);
    other.parts.remove(0);
    assert!(check::check(&s, &other)[0].contains("3 parts"));
    assert!(s.drop_missing(&other) && s.robot.wheels.len() == 1 && s.robot.mounts.is_empty());
    assert!(check::check(&s, &other).iter().any(|m| m.contains("circle")));
    assert!(s.adopt(&c) && !s.adopt(&c));
    assert_eq!(s.robot.mounts[1].on, Some(3), "the distance sensor sits on the servo");
}

#[test]
fn odd_numbers_do_no_harm() {
    let c = circuit(&[Kind::Ultrasonic, Kind::LineArray]);
    for odd in [0., -50., 1e5, 1e-9] {
        let mut s = Scene::of(&c);
        s.add(Shape::Box { length: odd, width: odd, height: odd, reflection: odd }, [900., 750.], odd);
        s.add(Shape::Post { diameter: odd, height: odd, reflection: odd }, [900., 700.], odd);
        s.add(Shape::Ramp { length: odd, width: odd, height: odd, reflection: odd }, [500., 750.], odd);
        s.add(Shape::Line { points: vec![[odd, odd]; 3], width: odd, closed: true, reflection: odd }, [500., 750.], odd);
        (s.robot.body.length, s.robot.body.clearance, s.robot.grip, s.robot.wheels[0].diameter) = (odd, odd, odd, odd);
        let s = Scene::from_text(&s.to_text()).unwrap();
        let mut w = World::new(Box::new(Nothing), &c);
        w.set_scene(Some(s.clone()));
        for _ in 0..50 {
            let p = w.step(&BTreeMap::new(), 0.01).0.place.unwrap();
            assert!(p.motion.robot.at.length().is_finite() && p.motion.spin.is_finite(), "{odd}: {:?}", p.motion);
        }
        let paint = draw::DARK;
        draw::Mesh::of(&s, &c, None, None, &[], &paint).picture(&draw::Camera::over(&s), &paint, (60, 40), 1);
    }
}

#[test]
fn pictures_show_the_room_from_every_side() {
    let c = circuit(&[Kind::Servo, Kind::Ultrasonic, Kind::LineArray]);
    let mut s = Scene::of(&c);
    s.add(Shape::Line { points: vec![[-700., -400.], [700., -400.], [700., 400.], [-700., 400.]], width: 19., closed: true, reflection: 5. }, [1000., 750.], 0.);
    s.add(Shape::Box { length: 200., width: 120., height: 100., reflection: 70. }, [1200., 700.], 25.);
    s.add(Shape::Post { diameter: 80., height: 200., reflection: 90. }, [900., 1100.], 0.);
    s.add(Shape::Ramp { length: 400., width: 300., height: 60., reflection: 80. }, [1500., 1000.], 90.);
    s.add(Shape::Lamp { height: 400., light: 90. }, [300., 1200.], 0.);
    let mut w = World::new(Box::new(Nothing), &c);
    w.set_scene(Some(s.clone()));
    let placed = w.step(&BTreeMap::new(), 0.01).0.place.unwrap();
    let paint = draw::DARK;
    let mesh = draw::Mesh::of(&s, &c, Some(&placed), None, &[(0.3, 0.4), (0.5, 0.75)], &paint);
    let size = (480, 320);
    let start = std::time::Instant::now();
    let mut camera = draw::Camera::over(&s);
    let pictures: Vec<Vec<u8>> = (0..6).map(|i| {
        camera.around += i as f64;
        mesh.picture(&camera, &paint, size, 1)
    }).collect();
    eprintln!("a picture takes {:?}", start.elapsed() / 6);
    assert!(pictures.windows(2).all(|p| p[0] != p[1]) && pictures[0].len() == 480 * 320 * 4);
    // The place that shows a point of the floor leads back to it.
    for camera in [draw::Camera::over(&s), draw::Camera::plan(&s)] {
        let (x, y, _) = camera.show(v3(0.4, 1.1, 0.), (480., 320.)).unwrap();
        let (a, b) = camera.floor(x, y, (480., 320.)).unwrap();
        near(a, 0.4, 1e-9);
        near(b, 1.1, 1e-9);
    }
    // On the plan, x goes right and y up.
    let plan = draw::Camera::plan(&s);
    let at = |x: f64, y: f64| plan.show(v3(x, y, 0.), (480., 320.)).unwrap();
    assert!(at(1., 0.).0 > at(0., 0.).0 && at(0., 1.).1 < at(0., 0.).1);
    if let Ok(dir) = std::env::var("SOLDER_PICTURES") {
        let circuit = Circuit::starter(crate::project::Template::LineFollower, by_id("esp32-devkit-v1").unwrap());
        let s = Scene::starter(crate::project::Template::LineFollower, &circuit).unwrap();
        let mesh = draw::Mesh::of(&s, &circuit, None, None, &[], &paint);
        std::fs::write(format!("{dir}/track.rgba"), mesh.picture(&draw::Camera::over(&s), &paint, (900, 600), 2)).unwrap();
        for (name, camera) in [("over", draw::Camera::over(&s)), ("plan", plan), ("close", draw::Camera { target: v3(0.55, 0.75, 0.03), around: 2.3, above: 0.45, away: 0.55, flat: false })] {
            std::fs::write(format!("{dir}/{name}.rgba"), mesh.picture(&camera, &paint, (900, 600), 2)).unwrap();
        }
    }
    let _ = Room::new(&s);
}

#[test]
fn things_are_found_moved_and_changed_with_undo() {
    use edit::{Editor, Item, choices, fields, pick};
    let c = circuit(&[Kind::Ultrasonic]);
    let mut e = Editor::new(Scene::of(&c));
    let wall = e.add_wall([1000., 300.], [1000., 903.]);
    let t = e.scene().thing(wall).unwrap();
    assert_eq!((t.at, t.turn), ([1000., 600.], 90.));
    assert!(matches!(t.shape, Shape::Box { length: 620., .. }));
    let line = e.add_line(&[[200., 200.], [800., 200.], [800., 400.], [200., 400.], [205., 200.]]).unwrap();
    assert!(e.add_line(&[[1., 1.], [2., 2.]]).is_none(), "a point is no line");
    let lamp = e.add(Shape::NEW[5].1(), [1503., 1200.], 0.);
    assert_eq!(e.scene().thing(lamp).unwrap().at, [1500., 1200.]);
    // Both views find the same things where they show them.
    let size = (900., 600.);
    for camera in [draw::Camera::plan(e.scene()), draw::Camera::over(e.scene())] {
        let find = |p: V3, chosen| {
            let at = camera.show(p, size).unwrap();
            pick(e.scene(), None, &camera, (at.0, at.1), size, 8., chosen)
        };
        assert_eq!(find(v3(0.5, 0.2, 0.), None), Some(Item::Thing(line)));
        assert_eq!(find(v3(0.8, 0.4, 0.), Some(Item::Thing(line))), Some(Item::Point(line, 2)));
        assert_eq!(find(v3(1., 0.6, 0.1), None), Some(Item::Thing(wall)));
        assert_eq!(find(v3(1.5, 1.2, 0.4), None), Some(Item::Thing(lamp)));
        assert_eq!(find(v3(0.55, 0.75, 0.065), None), Some(Item::Robot));
        assert_eq!(find(v3(0.5, 0.825, 0.0325), Some(Item::Robot)), Some(Item::Wheel(1)));
        assert_eq!(find(v3(1.5, 0.3, 0.), None), None);
    }
    // Dragging is one step.
    e.select(Some(Item::Point(line, 0)));
    let before = e.scene().clone();
    (0..5).for_each(|_| assert!(e.move_by("drag", [10., 0.])));
    e.rest();
    assert_eq!(edit::corners(e.scene(), line)[0], [250., 200.]);
    assert!(e.undo() && *e.scene() == before && e.redo() && e.undo());
    // Parts move in the axes of the robot.
    e.select(Some(Item::Robot));
    e.set("heading", 90.).unwrap();
    e.select(Some(Item::Mount(3)));
    let was = fields(e.scene(), e.selected)[0].value;
    e.move_by("", [0., 20.]);
    assert_eq!(fields(e.scene(), e.selected)[0].value, was + 20.);
    assert!(e.turn_by("", -200.));
    assert_eq!(fields(e.scene(), e.selected)[3].value, 160.);
    // Limits hold.
    e.select(Some(Item::Robot));
    assert!(e.set("mass", 0.).unwrap_err().contains("10 to 100000 g") && e.set("wings", 1.).unwrap_err().contains("clearance"));
    assert!(e.set("round", 1.).is_ok() && choices(e.scene(), e.selected)[0].on);
    // Lines get and lose points.
    e.select(Some(Item::Thing(line)));
    assert!(e.split(line, [500., 398.]) && e.selected == Some(Item::Point(line, 3)));
    assert!(e.remove() && edit::corners(e.scene(), line).len() == 4 && e.selected == Some(Item::Thing(line)));
    assert!(e.smooth(line) && edit::corners(e.scene(), line).len() == 8);
    assert!(e.duplicate() && e.remove() && e.scene().things.len() == 3);
    // Every number that can be typed can be put back, for everything there is.
    for i in [None, Some(Item::Robot), Some(Item::Wheel(1)), Some(Item::Mount(3)), Some(Item::Thing(wall)), Some(Item::Thing(line)), Some(Item::Thing(lamp)), Some(Item::Point(line, 0))] {
        e.selected = i;
        let all = fields(e.scene(), i);
        assert!(all.len() > 1);
        for f in all {
            assert!((f.least..=f.most).contains(&f.value), "{f:?}");
            e.set(f.key, f.most).unwrap();
            e.set(f.key, f.value).unwrap();
        }
    }
    let mut less = c.clone();
    less.parts.pop();
    e.selected = Some(Item::Mount(3));
    let there = e.scene().robot.mounts[0].clone();
    assert!(e.follow(&less) && e.selected.is_none() && e.scene().robot.mounts.is_empty());
    // The part comes back, and so does its place.
    assert!(e.follow(&c) && e.scene().robot.mounts == [there] && !e.follow(&c));
}

#[test]
fn the_camera_keeps_what_the_pointer_holds() {
    let s = Scene::of(&circuit(&[]));
    let size = (900., 600.);
    for mut camera in [draw::Camera::plan(&s), draw::Camera::over(&s)] {
        let at = (600., 350.);
        let held = camera.floor(at.0, at.1, size).unwrap();
        camera.zoom(1.5, at, size);
        let now = camera.floor(at.0, at.1, size).unwrap();
        near(now.0, held.0, 1e-6);
        near(now.1, held.1, 1e-6);
        camera.pan(at, (560., 380.), size);
        let now = camera.floor(560., 380., size).unwrap();
        near(now.0, held.0, 0.03);
        near(now.1, held.1, 0.03);
        for size in [(900., 600.), (300., 700.), (1500., 200.)] {
            let c = camera.fit(&s, size);
            for p in [v3(0., 0., 0.), v3(2., 0., 0.1), v3(2., 1.5, 0.), v3(0., 1.5, 0.1)] {
                let q = c.show(p, size).unwrap();
                assert!((0. ..=size.0).contains(&q.0) && (0. ..=size.1).contains(&q.1), "{size:?} {q:?}");
            }
        }
        camera.orbit(1., -9.);
        assert!(camera.eye().z > 0. || camera.flat);
    }
}
