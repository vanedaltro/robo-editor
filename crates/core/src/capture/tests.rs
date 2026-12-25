use super::*;

/// Repeatable noise, 0 to 1.
struct Dice(u64);
impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f64 / (1u64 << 24) as f64
    }
}

const US: Ns = 1000;
const MS: Ns = 1_000_000;

fn wave(rate: Ns, count: Ns, f: impl Fn(f64) -> f64) -> Analog {
    let mut a = Analog::new("a", count as usize);
    for i in 0..count {
        a.push(i * rate, f((i * rate) as f64 / 1e9));
    }
    a
}
fn sine(hz: f64) -> impl Fn(f64) -> f64 {
    move |t| 1.5 + (t * hz * std::f64::consts::TAU).sin()
}
fn near(got: Option<f64>, want: f64, share: f64) {
    let got = got.unwrap_or(f64::NAN);
    assert!((got - want).abs() <= want.abs() * share, "{got} is not {want}");
}
/// Levels held for some time each, starting at `at`.
fn line(at: Ns, levels: &[(bool, Ns)]) -> Digital {
    let mut d = Digital::new("d", 1 << 16);
    let mut t = at;
    for (l, w) in levels {
        d.push(t, *l);
        t += w;
        d.advance(t);
    }
    d
}

mod channels {
    use super::*;

    #[test]
    fn late_and_repeated_samples_change_nothing() {
        let mut a = Analog::new("a", 8);
        for (at, v, kept) in [(10, 1., true), (20, 2., true), (15, 9., false), (20, 2., false), (30, f64::NAN, false), (30, 3., true)] {
            assert_eq!(a.push(at, v), kept, "{at}");
        }
        assert_eq!(a.late, 1);
        let all: Vec<_> = a.within(0, 100).map(|s| (s.at, s.volts)).collect();
        assert_eq!(all, [(10, 1.), (20, 2.), (30, 3.)]);
    }

    #[test]
    fn late_and_repeated_edges_change_nothing() {
        let mut d = Digital::new("d", 8);
        for (at, l) in [(10, false), (20, true), (12, false), (25, true), (30, false), (30, false)] {
            d.push(at, l);
        }
        assert_eq!((d.late, d.len(), d.last_level()), (1, 2, Some(false)));
        // An edge reported after the quiet it breaks is still taken in.
        d.advance(100);
        assert!(d.push(90, true));
        assert_eq!((d.level(89), d.level(90), d.level(101)), (Some(false), Some(true), None));
    }

    #[test]
    fn a_pulse_within_one_tick_of_the_clock_survives() {
        let d = line(0, &[(false, 50), (true, 0), (false, 0), (true, 0), (false, 10)]);
        assert_eq!(d.edges(0, 100).map(|e| e.at).collect::<Vec<_>>(), [50, 51, 52, 53]);
        let mut a = Analog::new("a", 8);
        for v in [0., 3., 0.] {
            a.push(50, v);
        }
        assert_eq!(a.columns(0, 100, 1)[0].unwrap().max, 3.);
    }

    #[test]
    fn memory_is_bounded_and_the_level_stays_right() {
        let (mut d, mut a) = (Digital::new("d", 5), Analog::new("a", 100));
        for i in 0..1000 {
            d.push(i * 10, i % 2 == 1);
            a.push(i * 10, i as f64);
            assert!(d.len() <= 5 && a.len() <= 100);
            for back in 0..i.min(5) {
                assert_eq!(d.level((i - back) * 10), Some((i - back) % 2 == 1));
            }
        }
        assert_eq!(d.level(100), None);
        assert_eq!(a.extent(), Some((9000, 9990)));
    }

    #[test]
    fn quiet_time_costs_nothing() {
        let mut d = Digital::new("d", 8);
        d.push(0, true);
        for i in 0..10_000 {
            d.push(i * MS, true);
        }
        assert_eq!((d.len(), d.level(5000 * MS)), (0, Some(true)));
    }

    #[test]
    fn columns_match_a_search_of_every_sample() {
        let mut dice = Dice(1);
        let mut a = Analog::new("a", 3000);
        let mut t = 0;
        for i in 0..7000 {
            t += 1 + (dice.roll() * 50.) as Ns;
            a.push(t, if i % 997 == 0 { 50. } else { dice.roll() });
        }
        let (start, end) = a.extent().unwrap();
        for _ in 0..200 {
            let from = start - 500 + (dice.roll() * (end - start) as f64) as Ns;
            let to = from + 1 + (dice.roll() * (end - start) as f64) as Ns;
            let width = 1 + (dice.roll() * 300.) as usize;
            let columns = a.columns(from, to, width);
            assert_eq!(columns.len(), width);
            for (i, c) in columns.iter().enumerate() {
                let edge = |i: usize| from + (to - from) * i as Ns / width as Ns;
                let all: Vec<f64> = a.within(edge(i), edge(i + 1) - 1).map(|s| s.volts).collect();
                let want = (!all.is_empty()).then(|| Column {
                    min: all.iter().copied().fold(f64::MAX, f64::min),
                    max: all.iter().copied().fold(f64::MIN, f64::max),
                    first: all[0],
                    last: all[all.len() - 1],
                });
                assert_eq!(*c, want);
            }
        }
    }

    #[test]
    fn digital_columns_show_level_pulses_and_the_unknown() {
        let d = line(100, &[(false, 150), (true, 2), (false, 148), (true, 100)]);
        let cell = |level, edges| Cell { level, edges };
        assert_eq!(d.columns(0, 600, 6), [cell(None, 0), cell(Some(false), 0), cell(Some(false), 2),
            cell(Some(false), 0), cell(Some(true), 1), cell(Some(true), 0)]);
        assert!(d.columns(5, 5, 10).is_empty() && d.columns(0, 9, 0).is_empty());
        assert_eq!(d.columns(Ns::MIN, Ns::MAX, 3).len(), 3);
    }

    #[test]
    fn a_step_is_not_drawn_as_a_ramp() {
        let mut a = Analog::new("a", 9);
        a.step(0, 0.);
        a.step(10 * MS, 3.3);
        assert_eq!((a.volts_at(9 * MS), a.volts_at(10 * MS), a.volts_at(11 * MS)), (Some(0.), Some(3.3), None));
    }

    /// Run with `--release -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints times instead of checking them"]
    fn drawing_speed() {
        let count = 1 << 20;
        let a = wave(US, count, sine(50.));
        let mut d = Digital::new("d", count as usize);
        for i in 0..count {
            d.push(i * US, i % 2 == 0);
        }
        let time = |what: &str, f: &dyn Fn() -> usize| {
            let start = std::time::Instant::now();
            let n: usize = (0..20).map(|_| f()).sum();
            println!("{what}: {:?} each ({n})", start.elapsed() / 20);
        };
        time("analog columns", &|| a.columns(0, count * US, 2000).len());
        time("digital columns", &|| d.columns(0, count * US, 2000).len());
        time("measure", &|| a.measure(0, count * US).max.is_some() as usize);
        time("slice", &|| a.slice(0, count * US).len());
    }
}

mod triggers {
    use super::*;

    fn scope(trigger: Trigger, span: Ns) -> Capture {
        let mut c = Capture::new(10_000);
        c.add_analog("volts");
        c.add_digital("pin");
        c.set_span(span);
        c.set_trigger(trigger);
        c
    }
    /// A pulse of `width` on the digital channel every `every`.
    fn pulses(c: &mut Capture, from: Ns, to: Ns, every: Ns, width: Ns) {
        c.push_level(0, from, false);
        for t in (from..to).step_by(every as usize) {
            c.push_level(0, t + every / 2, true);
            c.push_level(0, t + every / 2 + width, false);
        }
        c.commit(to);
    }
    fn on(when: When, mode: Mode) -> Trigger {
        Trigger { when, mode, ..Default::default() }
    }

    #[test]
    fn normal_mode_waits_for_the_whole_picture_and_then_holds_it() {
        let mut c = scope(Trigger { pre: 0.25, ..on(When::Edge(Slope::Rising), Mode::Normal) }, 100);
        c.push_level(0, 0, false);
        c.push_level(0, 500, true);
        c.commit(510);
        assert!(c.view().is_none());
        assert_eq!(c.status(), Status::Filling);
        c.commit(575);
        let v = c.view().unwrap();
        assert_eq!((v.from, v.to, v.trigger), (475, 575, Some(500)));
        assert_eq!(v.channels.digital[0].level(480), Some(false));
        c.commit(10 * 1000 * MS);
        assert_eq!((c.view().unwrap().trigger, c.status()), (Some(500), Status::Waiting));
    }

    #[test]
    fn channels_may_arrive_one_after_the_other() {
        let mut c = scope(on(When::Edge(Slope::Rising), Mode::Normal), 100);
        c.push_level(0, 0, false);
        c.push_level(0, 500, true);
        for t in 0..60 {
            c.push_volts(0, t * 10, t as f64);
        }
        c.commit(600);
        assert_eq!(c.sweep().unwrap().channels.analog[0].within(450, 550).count(), 11);
    }

    #[test]
    fn auto_mode_rolls_until_a_trigger_comes_and_after_the_last() {
        let mut c = scope(on(When::Edge(Slope::Rising), Mode::Auto), 2 * MS);
        c.push_level(0, 0, false);
        c.commit(20 * MS);
        let v = c.view().unwrap();
        assert_eq!((v.from, v.to, v.trigger, c.status()), (18 * MS, 20 * MS, None, Status::Rolling));
        c.push_level(0, 21 * MS, true);
        c.commit(30 * MS);
        assert_eq!(c.view().unwrap().trigger, Some(21 * MS));
        c.commit(200 * MS);
        assert_eq!(c.view().unwrap().trigger, None);
        // Stopping keeps what is on screen.
        c.stop();
        assert_eq!(c.view().unwrap().to, 200 * MS);
    }

    #[test]
    fn single_mode_takes_the_first_picture_and_stops_until_run() {
        let mut c = scope(on(When::Edge(Slope::Rising), Mode::Single), 100);
        pulses(&mut c, 0, 10_000, 1000, 50);
        assert_eq!((c.sweep().unwrap().trigger, c.status()), (500, Status::Stopped));
        // Changes while stopped are not recorded, but the level is remembered.
        c.push_level(0, 11_000, true);
        c.commit(12_000);
        assert_eq!(c.sweep().unwrap().trigger, 500);
        c.run();
        assert_eq!(c.channels().digital[0].extent(), Some((12_000, 12_000)));
        assert_eq!(c.channels().digital[0].last_level(), Some(true));
        c.push_level(0, 12_100, false);
        c.push_level(0, 12_200, true);
        c.commit(12_300);
        assert_eq!((c.sweep().unwrap().trigger, c.is_running()), (12_200, false));
    }

    #[test]
    fn slopes_and_pulse_widths() {
        let first = |when| {
            let mut c = scope(on(when, Mode::Single), 10);
            c.push_level(0, 0, true);
            for (at, l) in [(100, false), (130, true), (200, false), (300, true), (305, false), (400, true)] {
                c.push_level(0, at, l);
            }
            c.commit(1000);
            c.sweep().map(|s| s.trigger)
        };
        assert_eq!(first(When::Edge(Slope::Rising)), Some(130));
        assert_eq!(first(When::Edge(Slope::Falling)), Some(100));
        assert_eq!(first(When::Edge(Slope::Either)), Some(100));
        assert_eq!(first(When::Pulse { high: true, min: 0, max: 10 }), Some(305));
        assert_eq!(first(When::Pulse { high: false, min: 90, max: 100 }), Some(300));
        // The high level at the start has no known beginning, so it has no width.
        assert_eq!(first(When::Pulse { high: true, min: 100, max: 100 }), None);
    }

    #[test]
    fn hysteresis_ignores_noise_and_dates_the_crossing() {
        let run = |hysteresis| {
            let mut c = scope(Trigger { source: Source::Analog(0), level: 1., hysteresis, ..on(When::Edge(Slope::Rising), Mode::Single) }, 10);
            for (i, v) in [0., 0.95, 1.05, 0.95, 0.5, 0., 2., 2.].into_iter().enumerate() {
                c.push_volts(0, i as Ns * 100, v);
            }
            c.commit(700);
            c.sweep().unwrap().trigger
        };
        assert_eq!((run(0.), run(0.2)), (150, 550));
    }

    #[test]
    fn holdoff_spaces_triggers() {
        let mut c = scope(Trigger { holdoff: 2500, ..on(When::Edge(Slope::Rising), Mode::Normal) }, 100);
        let mut seen = Vec::new();
        for i in 0..10 {
            pulses(&mut c, i * 1000, (i + 1) * 1000, 1000, 50);
            seen.push(c.sweep().unwrap().trigger);
        }
        seen.dedup();
        assert_eq!(seen, [500, 3500, 6500, 9500]);
    }

    #[test]
    fn a_held_picture_outlives_the_buffer() {
        let mut c = scope(on(When::Pulse { high: true, min: 40, max: 60 }, Mode::Normal), 1000);
        pulses(&mut c, 0, 1000, 1000, 50);
        c.commit(2000);
        for i in 2..30_000 {
            pulses(&mut c, i * 1000, (i + 1) * 1000, 1000, 10);
        }
        assert_eq!(c.channels().digital[0].level(550), None);
        assert_eq!(c.view().unwrap().channels.digital[0].edges(0, 1000).count(), 2);
    }

    #[test]
    fn a_new_trigger_ignores_the_past_and_clear_restarts_the_clock() {
        let mut c = scope(on(When::Edge(Slope::Rising), Mode::Normal), 100);
        pulses(&mut c, 0, 5000, 1000, 50);
        c.set_trigger(on(When::Edge(Slope::Falling), Mode::Single));
        c.commit(6000);
        assert!(c.is_running());
        c.clear();
        assert!(c.view().is_none() && c.sweep().is_none());
        pulses(&mut c, 0, 1000, 1000, 50);
        assert_eq!(c.sweep().unwrap().trigger, 550);
    }

    #[test]
    fn sources_that_do_not_exist_are_harmless() {
        let mut c = scope(Trigger { source: Source::Analog(7), ..Default::default() }, 100);
        c.push_volts(9, 0, 1.);
        c.push_level(9, 0, true);
        c.push_pwm(9, 0.5, 100., 10);
        c.commit(100);
        assert_eq!(c.status(), Status::Rolling);
    }
}

mod measures {
    use super::*;

    #[test]
    fn a_sine_measures_as_the_textbook_says() {
        let m = wave(10 * US, 10_001, sine(100.)).measure(0, 100 * MS);
        near(m.min, 0.5, 1e-3);
        near(m.max, 2.5, 1e-3);
        near(m.peak_to_peak, 2., 1e-3);
        near(m.mean, 1.5, 1e-3);
        near(m.rms, (1.5f64 * 1.5 + 0.5).sqrt(), 1e-3);
        near(m.timing.frequency, 100., 1e-3);
        near(m.timing.period, 0.01, 1e-3);
        near(m.timing.duty, 0.5, 1e-2);
        // asin(0.8) twice, as a share of the turn.
        near(m.rise, 2. * 0.8f64.asin() / std::f64::consts::TAU / 100., 1e-2);
        near(m.fall, m.rise.unwrap(), 1e-2);
    }

    #[test]
    fn a_square_gives_duty_but_no_rise_time() {
        let mut a = Analog::new("a", 100);
        for i in 0..5 {
            a.step(i * MS, 3.3);
            a.step(i * MS + 250 * US, 0.);
        }
        let m = a.measure(0, 5 * MS);
        near(m.timing.frequency, 1000., 1e-3);
        near(m.timing.duty, 0.25, 1e-3);
        assert_eq!((m.rise, m.fall), (None, None));
    }

    #[test]
    fn uneven_samples_do_not_shift_the_mean() {
        let mut a = Analog::new("a", 1000);
        for i in 0..100 {
            a.push(i, 0.);
        }
        a.step(1000, 2.);
        a.push(2000, 2.);
        near(a.measure(0, 2000).mean, 1., 1e-2);
    }

    #[test]
    fn what_the_data_cannot_tell_is_none() {
        assert_eq!(Analog::new("a", 9).measure(0, 9), Measures::default());
        let one = wave(1, 1, |_| 2.).measure(0, 9);
        assert_eq!((one.min, one.peak_to_peak, one.mean), (Some(2.), None, None));
        let flat = wave(MS, 100, |_| 2.).measure(0, 100 * MS);
        assert_eq!((flat.rms, flat.timing, flat.rise), (Some(2.), Timing::default(), None));
        // Less than one period.
        assert_eq!(wave(MS, 100, sine(5.)).measure(0, 100 * MS).timing.frequency, None);
        // 480 Hz sampled at 1 kHz.
        assert_eq!(wave(MS, 100, sine(480.)).measure(0, 100 * MS).timing.frequency, None);
        assert_eq!(line(0, &[(true, 9)]).timing(0, 9), Timing::default());
    }

    #[test]
    fn digital_timing_counts_whole_periods() {
        let d = line(7, &[(false, 10), (true, 30), (false, 70), (true, 30), (false, 70), (true, 5)]);
        let t = d.timing(0, 1000);
        near(t.duty, 0.3, 1e-9);
        near(t.frequency, 1e7, 1e-9);
    }

    #[test]
    fn cursors() {
        let a = wave(MS, 10, |t| t * 1000.);
        let c = Cursors { a: 4 * MS, b: 2 * MS };
        assert_eq!((c.delta(), c.rate()), (-2 * MS, Some(500.)));
        near(c.volts(&a), -2., 1e-9);
        assert_eq!((Cursors::default().rate(), Cursors { a: 0, b: 99 * MS }.volts(&a)), (None, None));
    }
}

mod decoders {
    use super::*;
    use Mark::*;

    /// UART levels for some bytes, with `gap` idle bits after each.
    fn uart(u: Uart, at: Ns, idle: Ns, bytes: &[u32], gap: u32) -> Digital {
        let mut d = Digital::new("tx", 1 << 16);
        d.push(at, !u.inverted);
        let bit = 1e9 / u.baud as f64;
        let mut n = 0u32;
        let mut put = |l: bool, d: &mut Digital| {
            d.push(at + idle + (n as f64 * bit).round() as Ns, l != u.inverted);
            n += 1;
        };
        for b in bytes {
            put(false, &mut d);
            (0..u.bits).for_each(|i| put(b >> i & 1 == 1, &mut d));
            let odd = b.count_ones() % 2 == 1;
            match u.parity {
                Parity::None => {}
                Parity::Even => put(odd, &mut d),
                Parity::Odd => put(!odd, &mut d),
            }
            (0..u.stops as u32 + gap).for_each(|_| put(true, &mut d));
        }
        put(true, &mut d);
        d
    }
    fn data(notes: &[Note], sure: bool) -> Vec<u32> {
        notes.iter().filter(|n| n.sure || !sure).filter_map(|n| if let Data(v) = n.mark { Some(v) } else { None }).collect()
    }
    fn errors(notes: &[Note]) -> Vec<&'static str> {
        notes.iter().filter_map(|n| if let Error(e) = n.mark { Some(e) } else { None }).collect()
    }
    fn noise(n: usize) -> Vec<u32> {
        let mut dice = Dice(5);
        (0..n).map(|_| (dice.roll() * 256.) as u32).collect()
    }

    #[test]
    fn uart_reads_every_format() {
        let text: Vec<u32> = b"Solder \x00\xff\x55".iter().map(|b| *b as u32).collect();
        for baud in [300, 9600, 115_200, 3_000_000] {
            for parity in [Parity::None, Parity::Even, Parity::Odd] {
                for (stops, inverted) in [(1, false), (2, true)] {
                    let u = Uart { baud, parity, stops, inverted, bits: 8 };
                    let notes = u.decode(&uart(u, 123, 1000 * MS, &text, 0));
                    assert_eq!((data(&notes, true), errors(&notes)), (text.clone(), vec![]), "{u:?}");
                }
            }
        }
        let seven = Uart { bits: 7, ..Default::default() };
        assert_eq!(data(&seven.decode(&uart(seven, 0, MS, &[0x41, 0x7f], 3)), true), [0x41, 0x7f]);
    }

    #[test]
    fn uart_tolerates_a_slightly_wrong_clock() {
        let sent = noise(200);
        for baud in [113_000, 117_500] {
            let d = uart(Uart { baud, ..Default::default() }, 0, MS, &sent, 0);
            assert_eq!(data(&Uart::default().decode(&d), true), sent);
        }
    }

    #[test]
    fn uart_finds_its_place_when_joined_mid_byte() {
        let u = Uart::default();
        let sent = noise(100);
        let whole = uart(u, 0, 0, &sent, 0);
        for cut in 1..60 {
            let d = whole.slice(cut * 5 * US, Ns::MAX);
            let got = data(&u.decode(&d), true);
            assert!(got.len() > 85 && sent.ends_with(&got), "{cut}: {} bytes", got.len());
        }
    }

    #[test]
    fn uart_guesses_are_marked_until_the_line_was_idle() {
        let u = Uart::default();
        // Cut inside the first byte; an idle stretch follows it.
        let notes = u.decode(&uart(u, 0, 0, &[0x35, 0x41, 0x42], 20).slice(20 * US, Ns::MAX));
        assert_eq!(data(&notes, true), [0x41, 0x42]);
    }

    #[test]
    fn uart_reports_errors_and_goes_on() {
        let even = Uart { parity: Parity::Even, ..Default::default() };
        let odd = Uart { parity: Parity::Odd, ..Default::default() };
        assert_eq!(errors(&even.decode(&uart(odd, 0, MS, &[1, 2], 0))).len(), 2);
        let slow = Uart { baud: 9600, ..Default::default() };
        assert!(!errors(&Uart::default().decode(&uart(slow, 0, 10 * MS, &noise(50), 0))).is_empty());

        // A break, a glitch, and then a good byte.
        let good = uart(Uart::default(), 5 * MS, 0, &[0x41], 0);
        let mut d = line(0, &[(true, MS), (false, 200 * US), (true, MS), (false, US), (true, MS)]);
        for e in good.edges(0, Ns::MAX) {
            d.push(e.at, e.rising);
        }
        d.advance(6 * MS);
        let notes = Uart::default().decode(&d);
        assert_eq!((data(&notes, true), errors(&notes).len()), (vec![0x41], 2), "{notes:?}");
    }

    #[test]
    fn an_unfinished_uart_frame_waits() {
        let u = Uart::default();
        let d = uart(u, 0, MS, &[0x41, 0x42], 0);
        let cut = d.slice(0, MS + 150 * US);
        assert_eq!((data(&u.decode(&cut), true), errors(&u.decode(&cut))), (vec![0x41], vec![]));
    }

    #[test]
    fn baud_is_estimated_or_refused() {
        for baud in [300, 9600, 115_200, 921_600, 12_345] {
            let u = Uart { baud, ..Default::default() };
            assert_eq!(estimate_baud(&uart(u, 0, 1000 * MS, &noise(30), 1)), Some(baud));
        }
        // Times rounded to microseconds, as Arduino code sees them.
        let exact = uart(Uart::default(), 0, MS, &noise(100), 0);
        let mut rounded = Digital::new("d", 9999);
        rounded.push(0, true);
        for e in exact.edges(0, Ns::MAX) {
            rounded.push(e.at / US * US, e.rising);
        }
        assert_eq!(estimate_baud(&rounded), Some(115_200));
        assert_eq!(estimate_baud(&uart(Uart::default(), 0, MS, &[0xff], 0)), None);
        let mut dice = Dice(3);
        let mut d = Digital::new("d", 999);
        let mut t = 0;
        for i in 0..300 {
            t += (100. + dice.roll() * 900.) as Ns;
            d.push(t, i % 2 == 0);
        }
        assert_eq!(estimate_baud(&d), None);
    }

    /// Two lines drawn step by step.
    struct Bus {
        t: Ns,
        a: Digital,
        b: Digital,
    }
    impl Bus {
        fn new() -> Self {
            Self { t: 0, a: line(0, &[(true, 0)]), b: line(0, &[(true, 0)]) }
        }
        fn set(&mut self, a: bool, b: bool) {
            self.t += 1000;
            self.a.push(self.t, a);
            self.b.push(self.t, b);
            self.a.advance(self.t);
            self.b.advance(self.t);
        }
        // I2C, with the clock on `a`.
        fn start(&mut self) {
            for (c, d) in [(self.a.last_level() == Some(true), true), (true, true), (true, false), (false, false)] {
                self.set(c, d);
            }
        }
        fn stop(&mut self) {
            for (c, d) in [(false, false), (true, false), (true, true)] {
                self.set(c, d);
            }
        }
        fn bit(&mut self, d: bool) {
            // Data moves at the very moment the clock falls.
            self.a.push(self.t, false);
            self.set(false, d);
            self.set(true, d);
            self.set(false, d);
        }
        fn byte(&mut self, v: u8, ack: bool) {
            (0..8).rev().for_each(|i| self.bit(v >> i & 1 == 1));
            self.bit(!ack);
        }
    }

    #[test]
    fn i2c_reads_a_register_access() {
        let mut b = Bus::new();
        b.start();
        b.byte(0x68 << 1, true);
        b.byte(0x75, true);
        b.start();
        b.byte(0x68 << 1 | 1, true);
        b.byte(0x71, false);
        b.stop();
        let notes = I2c.decode(&b.a, &b.b);
        let marks: Vec<Mark> = notes.iter().map(|n| n.mark).collect();
        assert_eq!(marks, [Start, Address { address: 0x68, read: false }, Ack, Data(0x75), Ack, Restart,
            Address { address: 0x68, read: true }, Ack, Data(0x71), Nack, Stop]);
        assert!(notes.windows(2).all(|w| w[0].to <= w[1].from && w[0].from <= w[0].to), "{notes:?}");
        assert_eq!(marks[1].label(), "0x68 W");
    }

    #[test]
    fn i2c_joined_mid_transfer_waits_for_a_start() {
        let mut b = Bus::new();
        b.start();
        b.byte(0x3c << 1, true);
        let middle = b.t;
        b.byte(0xa5, true);
        b.stop();
        b.start();
        b.byte(0x3c << 1, false);
        b.stop();
        for cut in (middle..middle + 20_000).step_by(500) {
            let marks: Vec<Mark> = I2c.decode(&b.a.slice(cut, Ns::MAX), &b.b.slice(cut, Ns::MAX)).iter().map(|n| n.mark).collect();
            assert_eq!(marks, [Stop, Start, Address { address: 0x3c, read: false }, Nack, Stop], "{cut}");
        }
    }

    #[test]
    fn i2c_reports_a_byte_cut_short() {
        let mut b = Bus::new();
        b.start();
        b.bit(true);
        b.bit(false);
        b.stop();
        assert_eq!(errors(&I2c.decode(&b.a, &b.b)).len(), 1);
    }

    /// Clock on `a`, data on `b`, and chip select.
    fn spi(s: Spi, words: &[&[u32]]) -> (Bus, Digital) {
        let (idle, late) = (s.mode >= 2, s.mode % 2 == 1);
        let mut b = Bus { t: 0, a: line(0, &[(idle, 0)]), b: line(0, &[(false, 0)]) };
        let mut select = line(0, &[(true, 0)]);
        for group in words {
            b.set(idle, false);
            select.push(b.t, false);
            for w in *group {
                for i in 0..s.bits {
                    let d = w >> if s.order == Order::MsbFirst { s.bits - 1 - i } else { i } & 1 == 1;
                    if late {
                        b.set(!idle, d);
                        b.set(idle, d);
                    } else {
                        b.set(idle, d);
                        b.set(!idle, d);
                    }
                }
            }
            b.set(idle, false);
            select.push(b.t, true);
            b.t += 100_000;
        }
        select.advance(b.t);
        (b, select)
    }

    #[test]
    fn spi_reads_all_modes_and_orders() {
        for mode in 0..4 {
            for order in [Order::MsbFirst, Order::LsbFirst] {
                for bits in [8, 16] {
                    let s = Spi { mode, order, bits };
                    let (b, select) = spi(s, &[&[0x9f, 0x01], &[0xc3]]);
                    let with = s.decode(&b.a, &b.b, Some(&select));
                    assert_eq!((data(&with, true), errors(&with)), (vec![0x9f, 0x01, 0xc3], vec![]), "{s:?}");
                    let without = s.decode(&b.a, &b.b, None);
                    assert_eq!((data(&without, false), errors(&without)), (vec![0x9f, 0x01, 0xc3], vec![]), "{s:?}");
                }
            }
        }
    }

    #[test]
    fn spi_joined_mid_word_is_unsure_until_select_or_a_pause() {
        let s = Spi::default();
        let (b, select) = spi(s, &[&[0x12, 0x34, 0x56], &[0xc3]]);
        let (clock, wire) = (b.a.slice(7000, Ns::MAX), b.b.slice(7000, Ns::MAX));
        assert_eq!(data(&s.decode(&clock, &wire, Some(&select.slice(7000, Ns::MAX))), true), [0xc3]);
        assert_eq!(data(&s.decode(&clock, &wire, None), true), [0xc3]);
    }

    #[test]
    fn spi_reports_a_short_word_and_a_wrong_mode() {
        let (b, select) = spi(Spi { bits: 5, ..Default::default() }, &[&[0x1f]]);
        assert_eq!(errors(&Spi::default().decode(&b.a, &b.b, Some(&select))).len(), 1);
        let (b, select) = spi(Spi { mode: 3, ..Default::default() }, &[&[0x1f]]);
        assert!(!errors(&Spi::default().decode(&b.a, &b.b, Some(&select))).is_empty());
    }

    #[test]
    fn decoders_survive_noise_and_empty_lines() {
        let mut dice = Dice(9);
        let mut lines = vec![Digital::new("empty", 9), line(5, &[(true, 0)])];
        for _ in 0..3 {
            let mut d = Digital::new("noise", 4000);
            let mut t = 0;
            for _ in 0..5000 {
                t += (dice.roll() * 9000.) as Ns;
                d.push(t, dice.roll() > 0.5);
            }
            lines.push(d);
        }
        for a in &lines {
            Uart::default().decode(a);
            estimate_baud(a);
            for b in &lines {
                I2c.decode(a, b);
                for c in &lines {
                    Spi::default().decode(a, b, Some(c));
                }
            }
        }
    }

    #[test]
    fn an_analog_channel_can_be_decoded() {
        let d = uart(Uart::default(), 0, MS, &[0x41], 0);
        let mut a = Analog::new("a", 999);
        a.push(0, 3.3);
        for e in d.edges(0, Ns::MAX) {
            a.step(e.at, if e.rising { 3.3 } else { 0. });
        }
        a.push(2 * MS, 3.3);
        assert_eq!(data(&Uart::default().decode(&a.to_digital(1.65, 0.3)), true), [0x41]);
    }
}

mod pwm {
    use super::*;

    /// Runs steps of `step` and returns all edges.
    fn draw(settings: &[(f64, f64)], step: Ns) -> Vec<Edge> {
        let (mut p, mut out, mut all) = (Pwm::new(0, false), Vec::new(), Vec::new());
        for (i, (duty, hz)) in settings.iter().enumerate() {
            assert_eq!(p.advance(*duty, *hz, (i as Ns + 1) * step, &mut out), None);
            all.extend_from_slice(&out);
        }
        assert!(all.windows(2).all(|w| w[0].at < w[1].at && w[0].rising != w[1].rising));
        all
    }

    #[test]
    fn edges_keep_their_phase_across_steps() {
        for (duty, hz) in [(0.25, 1000.), (0.0755, 50.), (0.5, 333.), (0.9, 19_999.)] {
            for step in [10 * MS, 3 * MS + 7] {
                for (i, e) in draw(&[(duty, hz); 50], step).iter().enumerate() {
                    let ideal = ((i / 2) as f64 + if e.rising { 0. } else { duty }) * 1e9 / hz;
                    assert!((e.at as f64 - ideal).abs() <= 1., "{hz} Hz edge {i}: {} is not {ideal}", e.at);
                }
            }
        }
    }

    #[test]
    fn a_new_duty_waits_for_the_period_and_levels_do_not() {
        // 30 ms periods; the duty changes at 10 ms, inside the first.
        let hz = 1000. / 30.;
        let at: Vec<Ns> = draw(&[(0.5, hz), (0.1, hz), (0.1, hz), (0.1, hz)], 10 * MS).iter().map(|e| e.at / MS).collect();
        assert_eq!(at, [0, 15, 30, 33]);
        let at: Vec<Ns> = draw(&[(1., 1000.), (0., 1000.), (0., 0.), (1., 1000.)], 10 * MS).iter().map(|e| e.at / MS).collect();
        assert_eq!(at, [0, 10, 30]);
    }

    #[test]
    fn too_many_edges_keep_only_the_end_of_the_step() {
        let mut out = Vec::new();
        assert_eq!(Pwm::new(0, false).advance(0.5, 200_000., 10 * MS, &mut out), None);
        assert_eq!(out.len(), 4000);
        for hz in [300_000., 40e6, 1e300] {
            let mut p = Pwm::new(0, false);
            let from = p.advance(0.5, hz, 10 * MS, &mut out).unwrap();
            assert!(from > 0 && from <= 10 * MS && out.len() <= MAX_EDGES);
            assert!(out.iter().all(|e| e.at >= from && e.at <= 10 * MS), "{hz}");
        }
        for bad in [f64::NAN, f64::INFINITY, -1.] {
            Pwm::new(0, false).advance(bad, bad, 10 * MS, &mut out);
        }
    }

    #[test]
    fn a_capture_measures_what_it_was_told() {
        for hz in [1000., 40_000., 300_000.] {
            let mut c = Capture::new(100_000);
            c.add_digital("pwm");
            for i in 1..=20 {
                c.push_pwm(0, 0.25, hz, 1000 * MS + i * 10 * MS);
                c.commit(1000 * MS + i * 10 * MS);
            }
            let d = &c.channels().digital[0];
            // Nothing is claimed about the time before the first call.
            assert!(d.extent().unwrap().0 >= 1010 * MS);
            let t = d.timing(1100 * MS, 1200 * MS);
            near(t.frequency, hz, 1e-3);
            near(t.duty, 0.25, 1e-3);
            assert!(c.sweep().is_some(), "{hz}");
        }
    }
}

mod exports {
    use super::*;

    /// Reads a VCD file as strictly as the standard allows this one to be.
    fn read(text: &str) -> (Ns, Vec<(String, Vec<(Ns, char)>)>) {
        let (head, body) = text.split_once("$enddefinitions $end\n").unwrap();
        let mut unit = 0;
        let mut signals: Vec<(String, String, Vec<(Ns, char)>)> = Vec::new();
        for l in head.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            assert_eq!(*w.last().unwrap(), "$end");
            match w[0] {
                "$timescale" => {
                    let scale = match w[2] { "ns" => 1, "us" => US, "ms" => MS, u => panic!("{u}") };
                    unit = w[1].parse::<Ns>().unwrap() * scale;
                }
                "$var" => {
                    assert_eq!((w.len(), w[1], w[2]), (6, "wire", "1"));
                    assert!(signals.iter().all(|s| s.0 != w[3] && s.1 != w[4]));
                    signals.push((w[3].into(), w[4].into(), vec![]));
                }
                "$scope" | "$upscope" | "$version" | "$comment" => {}
                k => panic!("{k}"),
            }
        }
        let mut now = -1;
        for l in body.lines() {
            if let Some(t) = l.strip_prefix('#') {
                let t: Ns = t.parse().unwrap();
                assert!(t > now, "time goes back");
                now = t;
            } else if !l.starts_with('$') {
                let (v, id) = l.split_at(1);
                let s = signals.iter_mut().find(|s| s.0 == id).unwrap();
                s.2.push((now * unit, v.chars().next().unwrap()));
            }
        }
        (now * unit, signals.into_iter().map(|s| (s.1, s.2)).collect())
    }

    #[test]
    fn vcd_reads_back_as_recorded() {
        let mut c = Channels::default();
        for (name, d) in [
            ("GPIO 4", line(-2 * MS, &[(false, MS), (true, 5 * US), (false, 3 * MS)])),
            ("GPIO[4]", line(0, &[(true, MS), (false, 0)])),
            ("GPIO 4", Digital::new("", 9)),
        ] {
            let mut d = d;
            d.name = name.into();
            c.digital.push(d);
        }
        let (end, got) = read(&vcd(&c));
        assert_eq!(end, 3 * MS + 5 * US + MS);
        assert_eq!(got[0], ("GPIO_4".into(), vec![(0, '0'), (MS, '1'), (MS + 5 * US, '0')]));
        assert_eq!(got[1], ("GPIO_4_".into(), vec![(0, 'x'), (2 * MS, '1'), (3 * MS, '0'), (3 * MS + 1, 'x')]));
        assert_eq!(got[2], ("GPIO_4_2".into(), vec![(0, 'x')]));
        read(&vcd(&Channels::default()));
    }

    #[test]
    fn vcd_uses_the_coarsest_exact_unit_and_unique_codes() {
        let mut c = Channels { digital: (0..200).map(|_| line(0, &[(false, 40 * US), (true, 40 * US)])).collect(), ..Default::default() };
        let text = vcd(&c);
        assert!(text.contains("$timescale 10 us $end"));
        assert_eq!(read(&text).1.len(), 200);
        c.digital[0].push(80 * US + 1, false);
        assert!(vcd(&c).contains("$timescale 1 ns $end"));
    }

    #[test]
    fn csv_keeps_every_nanosecond() {
        let mut c = Channels { analog: vec![Analog::new("a,\"b\"", 9)], ..Default::default() };
        c.analog[0].push(-1, 0.5);
        c.analog[0].push(86_400_000_000_001, 3.3);
        assert_eq!(csv(&c), "time_s,channel,volts\n-0.000000001,\"a,\"\"b\"\"\",0.5\n86400.000000001,\"a,\"\"b\"\"\",3.3\n");
    }
}
