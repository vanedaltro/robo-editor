use super::*;
use solder_core::circuit::End;

const MS: Ns = 1_000_000;

/// A square wave on a digital channel and a ramp on an analog one.
fn capture(until: Ns) -> Capture {
    let mut c = Capture::new(10_000);
    let (d, a) = (c.add_digital("D4"), c.add_analog("LED"));
    for i in 0..=until / MS {
        c.push_level(d, i * MS, i % 2 == 1);
        c.push_volts(a, i * MS, (i % 4) as f64);
    }
    c.commit(until);
    c
}

/// The bank a user would have after probing LED first and then pin 4.
fn bank(live: Capture) -> Bank {
    let mut b = Bank::new(10 * MS);
    let volts = Tip::Point(Point::Volts(End { part: 1, terminal: 0 }));
    b.set_tips(vec![(volts, "LED".into(), true), (Tip::Point(Point::Level(4)), "D4".into(), false)]);
    b.live = Some(Arc::new(Mutex::new(live)));
    b
}

fn round(b: &mut Bank) -> bool {
    let done = work(b.ask(200).unwrap());
    let epoch = b.epoch;
    b.take(done, epoch)
}

#[test]
fn channels_are_found_although_the_capture_numbers_both_kinds_separately() {
    let mut b = bank(capture(0));
    let ids: Vec<u32> = b.channels.iter().map(|c| c.id).collect();
    assert_eq!((b.place(ids[0]), b.place(ids[1])), (Some(Source::Analog(0)), Some(Source::Digital(0))));
    round(&mut b);
    assert!(matches!(b.picture.traces[..], [Trace::Line(_), Trace::Levels(_)] | [Trace::Nothing, Trace::Levels(_)]));
}

#[test]
fn a_probe_keeps_its_colour_and_scale_when_another_goes() {
    let mut b = bank(capture(0));
    b.channels[1].per_div = 7.;
    let (kept, on) = (b.channels[1].clone(), b.fire.on);
    b.protocols = vec![Protocol::Uart { line: kept.id, baud: None }, Protocol::I2c { scl: kept.id, sda: b.channels[0].id }];
    b.set_tips(vec![(kept.tip, "D4".into(), false)]);
    assert_eq!(b.channels, [kept.clone()]);
    assert!(on != b.fire.on && b.fire.on == Some(kept.id), "the trigger moves off the removed channel");
    assert_eq!(b.protocols, [Protocol::Uart { line: kept.id, baud: None }], "a decoder without its line goes");
}

#[test]
fn stopping_keeps_the_whole_recording_and_running_drops_it() {
    let mut b = bank(capture(100 * MS));
    assert!(round(&mut b) && b.follows(), "a running capture asks for the next round");
    b.order = Some(Order::Stop);
    assert!(!round(&mut b), "a stopped one is at rest");
    let held = b.held.clone().unwrap();
    assert_eq!(held.channels.digital[0].len(), 100, "more than the ten milliseconds on screen");
    let home = b.shown();
    b.zoom(0.5, 2.);
    round(&mut b);
    assert_eq!(b.picture.status, Some(Status::Stopped));
    b.pan(b.shown(), b.pre, 1.);
    round(&mut b);
    assert_eq!((b.picture.from, b.picture.to), b.shown());
    assert_ne!(b.shown(), home);
    b.window = None;
    round(&mut b);
    assert_eq!(b.shown(), home, "back where it was");
    b.order = Some(Order::Run);
    assert!(round(&mut b) && b.follows());
}

#[test]
fn a_change_made_while_a_picture_was_on_its_way_is_not_lost() {
    let mut b = bank(capture(50 * MS));
    b.order = Some(Order::Stop);
    round(&mut b);
    let done = work(b.ask(200).unwrap());
    b.order = Some(Order::Run);
    b.again = true;
    let epoch = b.epoch;
    assert!(b.take(done, epoch), "the old picture still shows, and another round follows");
    round(&mut b);
    assert!(b.follows());
    // A picture of channels that are gone is not shown.
    let done = work(b.ask(200).unwrap());
    let old = b.epoch;
    b.set_tips(Vec::new());
    b.take(done, old);
    assert!(b.picture.traces.is_empty());
}

#[test]
fn single_takes_one_picture_and_shows_its_trigger() {
    let mut b = bank(capture(20 * MS));
    b.fire.on = Some(b.channels[1].id);
    b.single = true;
    b.order = Some(Order::Run);
    round(&mut b);
    assert_eq!(b.picture.status, Some(Status::Waiting));
    let live = b.live.clone().unwrap();
    for i in 21..60 {
        let mut c = live.lock().unwrap();
        c.push_level(0, i * MS, i % 2 == 1);
        c.push_volts(0, i * MS, (i % 4) as f64);
        c.commit(i * MS);
    }
    assert!(!round(&mut b));
    assert_eq!(b.picture.trigger, Some(21 * MS));
    assert_eq!((b.picture.trigger.unwrap() - b.picture.from) as f64, 10e6 * b.pre);
}

#[test]
fn without_a_trigger_channel_the_picture_rolls_and_never_waits() {
    let mut b = bank(capture(20 * MS));
    (b.fire.on, b.fire.auto) = (None, false);
    round(&mut b);
    b.live.clone().unwrap().lock().unwrap().commit(200 * MS);
    round(&mut b);
    assert_eq!(b.picture.status, Some(Status::Rolling));
}

#[test]
fn the_mouse_changes_the_capture_while_it_follows_and_the_window_when_stopped() {
    let mut b = bank(capture(50 * MS));
    b.zoom(0., 2.);
    assert_eq!((b.span, b.window), (20 * MS, None));
    b.pan(b.shown(), 0.2, 0.3);
    assert!((b.pre - 0.5).abs() < 1e-9);
    b.pan(b.shown(), 0.2, 5.);
    assert_eq!(b.pre, 1.);
}

#[test]
fn zooming_keeps_the_place_under_the_mouse() {
    let w = zoomed((1000, 2000), 0.25, 0.5);
    assert_eq!(w, (1125, 1625));
    assert_eq!(zoomed((0, 200), 0.5, 0.001).1 - zoomed((0, 200), 0.5, 0.001).0, 100, "never to nothing");
}

#[test]
fn knobs_go_through_one_two_five() {
    let mut v = 0.05;
    let up: Vec<f64> = (0..5).map(|_| { v = step(v, true); (v * 1000.).round() / 1000. }).collect();
    assert_eq!(up, [0.1, 0.2, 0.5, 1., 2.]);
    let down: Vec<f64> = (0..5).map(|_| { v = step(v, false); (v * 1000.).round() / 1000. }).collect();
    assert_eq!(down, [1., 0.5, 0.2, 0.1, 0.05]);
}

#[test]
fn numbers_read_as_people_write_them() {
    assert_eq!([duration(0.), duration(-1.5e6), duration(999.6e3), duration(100e6), duration(40.)], ["0 ns", "-1.5 ms", "1 ms", "100 ms", "40 ns"]);
    assert_eq!([hertz(50.), hertz(999.7), hertz(5e3), hertz(1.234e6)], ["50 Hz", "1 kHz", "5 kHz", "1.23 MHz"]);
}

#[test]
fn time_labels_differ_however_far_away_the_picture_is() {
    let labels = |from: f64, span: f64| -> Vec<String> {
        let highest = from.abs().max((from + span).abs());
        (0..=5).map(|i| axis_time(from + span / 5. * i as f64, highest, span / 5.)).collect()
    };
    assert_eq!(labels(-20e6, 100e6), ["-20 ms", "0", "20 ms", "40 ms", "60 ms", "80 ms"]);
    assert_eq!(labels(-4.88e9, 6.5e6)[..2], ["-4.88 s", "-4.8787 s"]);
    for (from, span) in [(-4.88e9, 6.5e6), (3600e9, 100.), (0., 100.), (-7e3, 1e4)] {
        let mut l = labels(from, span);
        l.dedup();
        assert_eq!(l.len(), 6, "{l:?}");
    }
}

#[test]
fn everything_on_the_screen_fits_even_when_it_is_small() {
    for (h, lanes, rows) in [(120., 8, 3), (250., 2, 1), (700., 0, 0)] {
        for analog in [true, false] {
            let l = layout(600., h, analog, lanes, rows);
            let mut last = l.volts.map_or(TOP, |v| v.1);
            for (top, height) in l.lanes.iter().chain(&l.rows) {
                assert!(*top >= last - 0.01 && *height > 0., "{l:?}");
                last = top + height;
            }
            assert!(last <= l.bottom + 0.01, "{l:?}");
        }
    }
}

#[test]
fn the_mouse_takes_cursors_first_then_the_level_then_time() {
    let mut b = bank(capture(50 * MS));
    let l = layout(600., 300., true, 1, 0);
    let y = l.y_of(&b.channels[0], b.fire.level);
    assert!((l.volts_at(&b.channels[0], y) - b.fire.level).abs() < 1e-6);
    let middle = l.left + l.width / 2.;
    assert_eq!(grab(&l, &b, middle, y), Grab::Level);
    assert_eq!(grab(&l, &b, middle, y + 30.), Grab::Time);
    assert_eq!(grab(&l, &b, l.left + b.pre as f32 * l.width, 3.), Grab::Position);
    b.cursors = Some(Cursors { a: 3 * MS, b: 8 * MS });
    let (from, to) = b.shown();
    let x = l.left + ((3 * MS - from) as f64 / (to - from) as f64) as f32 * l.width;
    assert_eq!(grab(&l, &b, x + 2., y), Grab::CursorA);
    b.cursors = None;
    b.fire.on = Some(b.channels[1].id);
    assert_eq!(grab(&l, &b, middle, y), Grab::Time, "a digital trigger has no level to drag");
}

#[test]
fn cursors_read_time_and_volts() {
    let mut b = bank(capture(40 * MS));
    b.order = Some(Order::Stop);
    round(&mut b);
    // Counted from the newest data, which is 0 on the axis without a trigger.
    b.cursors = Some(Cursors { a: -4 * MS - b.picture.zero + 40 * MS, b: -2 * MS - b.picture.zero + 40 * MS });
    round(&mut b);
    assert_eq!(b.picture.numbers[0].at, (Some(0.), Some(2.)));
    assert_eq!(b.cursors.unwrap().rate(), Some(500.));
}

#[test]
fn a_uart_line_gets_its_rate_and_its_letters() {
    let mut c = Capture::new(1000);
    let d = c.add_digital("TX");
    let bit = 104_167;
    c.push_level(d, 0, true);
    let mut t = 10 * bit;
    for byte in *b"Hi U" {
        for level in [false].into_iter().chain((0..8).map(|i| byte >> i & 1 == 1)).chain([true]) {
            c.push_level(d, t, level);
            t += bit;
        }
    }
    c.commit(t + 20 * bit);
    let mut b = Bank::new(t + 20 * bit);
    b.set_tips(vec![(Tip::Point(Point::Level(1)), "TX".into(), false)]);
    b.protocols.push(Protocol::Uart { line: b.channels[0].id, baud: None });
    b.live = Some(Arc::new(Mutex::new(c)));
    b.order = Some(Order::Stop);
    b.fire.on = None;
    round(&mut b);
    let row = &b.picture.rows[0];
    assert_eq!(row.label, "UART ~9600");
    let text: Vec<&str> = row.tags.iter().map(|t| &t.text[..4]).collect();
    assert_eq!(text, ["0x48", "0x69", "0x20", "0x55"]);
    // From far away the same bytes are one block instead of unreadable slivers.
    b.window = Some((0, t * 200));
    round(&mut b);
    assert_eq!(b.picture.rows[0].tags.iter().map(|t| t.look).collect::<Vec<_>>(), [Look::Packed]);
}

#[test]
fn a_voltage_channel_fits_with_room_around_it() {
    let mut b = bank(capture(40 * MS));
    b.order = Some(Order::Stop);
    round(&mut b);
    b.fit(b.channels[0].id);
    assert_eq!((b.channels[0].per_div, b.channels[0].centre), (0.5, 1.5));
}

#[test]
fn the_status_names_what_it_waits_for() {
    let mut b = bank(capture(0));
    assert_eq!(waits_for(&b), "LED to rise through 1.65 V");
    b.fire = Fire { on: Some(b.channels[1].id), when: When::Low, ..b.fire };
    assert_eq!(waits_for(&b), "D4 to be low");
    b.fire.on = None;
    assert_eq!(waits_for(&b), "nothing");
}
