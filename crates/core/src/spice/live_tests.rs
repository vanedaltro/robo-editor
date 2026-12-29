use super::*;

const HIGH: Source = Source { volts: 3.3, siemens: 1. / 30. };
const LOW: Source = Source { volts: 0., siemens: 1. / 30. };
const OPEN: Source = Source { volts: 0., siemens: 1e-8 };

fn live(text: &str, nets: &[(&str, Source)]) -> Live {
    let outside: Vec<_> = nets.iter().map(|(n, s)| Outside { net: n.to_string(), source: *s }).collect();
    Live::start(&Job::new(text, "."), &outside).unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn a_capacitor_fills_while_the_program_holds_the_pin_high() {
    let mut l = live("Filter\nR1 pin out 10k\nC1 out 0 1u\n", &[("pin", LOW), ("out", OPEN)]);
    assert!(l.volts()[1].abs() < 1e-6);
    // Off in the middle of the third step: a time constant is 10 ms.
    for (i, want) in [(0, 0.), (1, 2.086), (2, 2.853)] {
        let changes = [(0., 0, if i == 0 { LOW } else { HIGH })];
        l.advance(&changes, 0.01).unwrap();
        assert!((l.volts()[1] - want).abs() < 0.03, "{i}: {:?}", l.volts());
    }
    let s = l.advance(&[(0.005, 0, LOW)], 0.01).unwrap();
    assert!((s.volts[1].last().unwrap() - 1.837).abs() < 0.03, "{:?}", l.volts());
    assert!((s.times[0] - 0.03).abs() < 1e-9 && (s.times.last().unwrap() - 0.04).abs() < 1e-9);
    // Nothing goes on by itself.
    let before = l.volts();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(before, l.volts());
    let r = l.results(0.02);
    let plot = r.plot(PlotKind::Tran).unwrap();
    assert!(plot.vector("out").is_some() && !plot.vectors.iter().any(|v| v.name.contains("solder")), "{plot:?}");
    let Data::Real(t) = &plot.axis.as_ref().unwrap().data else { panic!() };
    assert!((t[0] + 0.02).abs() < 1e-12 && t.last().unwrap().abs() < 1e-9, "{t:?}");
    // It begins with what was 20 ms ago.
    let first = |p: &Plot| p.vector("out").unwrap().data.real(0).unwrap();
    assert!((first(plot) - 2.086).abs() < 0.03, "{}", first(plot));
    assert!((r.operating().unwrap().nets["out"] - l.volts()[1]).abs() < 1e-9);
}

#[test]
fn an_input_becomes_an_output() {
    let mut l = live("Filter\nR1 pin out 10k\nC1 out 0 1u\nR2 pin 0 1meg\n", &[("pin", OPEN), ("out", OPEN)]);
    l.advance(&[(0.005, 0, HIGH)], 0.015).unwrap();
    assert!((l.volts()[0] - 3.3).abs() < 0.01 && (l.volts()[1] - 2.086).abs() < 0.02, "{:?}", l.volts());
    // Open again, so that it empties only slowly, and through the other way.
    l.advance(&[(0., 0, OPEN)], 0.01).unwrap();
    assert!((l.volts()[1] - 2.066).abs() < 0.02 && (l.volts()[0] - l.volts()[1]).abs() < 0.05, "{:?}", l.volts());
}

#[test]
fn every_edge_of_a_pwm_counts() {
    let mut l = live("Filter\nR1 pin out 10k\nC1 out 0 1u\n", &[("pin", LOW), ("out", OPEN)]);
    for _ in 0..10 {
        // 5 kHz, a quarter of the time on.
        let changes: Vec<_> = (0..50).flat_map(|k| [(k as f64 * 200e-6, 0, HIGH), (k as f64 * 200e-6 + 50e-6, 0, LOW)]).collect();
        l.advance(&changes, 0.01).unwrap();
    }
    assert!((l.volts()[1] - 0.825).abs() < 0.02, "{:?}", l.volts());
}

#[test]
fn a_verilog_module_counts_what_the_program_does() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("count.v"), "module count(input clk, output reg q, output reg p);\n initial begin q = 0; p = 0; end\n always @(posedge clk) begin q <= ~q; if (q) p <= ~p; end\nendmodule\n").unwrap();
    let job = Job::new("Counter\n.hdl \"count.v\"\nN1 clk q p count vhigh=3.3\nR1 q 0 10k\nR2 p 0 10k\n", dir.path());
    let outside = [("clk", LOW), ("q", OPEN), ("p", OPEN)].map(|(n, source)| Outside { net: n.into(), source });
    let mut l = Live::start(&job, &outside).unwrap_or_else(|e| panic!("{e:?}"));
    let mut seen = Vec::new();
    for _ in 0..5 {
        l.advance(&[(0.001, 0, HIGH), (0.002, 0, LOW)], 0.01).unwrap();
        let v = l.volts();
        seen.push((v[1] > 2., v[2] > 2.));
    }
    assert_eq!(seen, [(true, false), (false, true), (true, true), (false, false), (true, false)]);
}

#[test]
fn a_sine_is_seen_with_nothing_but_resistors() {
    let mut l = live("Divider\nV1 a 0 sin(1.6 1.5 1k)\nR1 a b 1k\nR2 b 0 10meg\nR3 pin 0 1k\n", &[("pin", LOW), ("b", OPEN)]);
    let s = l.advance(&[], 0.01).unwrap();
    let (least, most) = s.volts[1].iter().fold((9f64, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
    assert!((least - 0.1).abs() < 0.02 && (most - 3.1).abs() < 0.02 && s.times.len() < 1000, "{least} {most} {}", s.times.len());
}

#[test]
fn trouble_is_told_and_nothing_hangs() {
    let start = |text: &str| Live::start(&Job::new(text, "."), &[Outside { net: "a".into(), source: LOW }]);
    let why = |r: Result<Live, Vec<Problem>>| r.err().unwrap().into_iter().map(|p| p.message).collect::<Vec<_>>().join("; ");
    assert!(why(start("Mistake\nR1 a 0 1k5x!\n")).contains("1k5x!"));
    assert!(why(start("Empty\n")).contains("empty"));
    // Dropped while it waits, and while it computes.
    drop(start("Fine\nR1 a 0 1k\n").unwrap());
    let begun = Instant::now();
    let mut l = start("Fast\nR1 a 0 1k\nV1 b 0 sin(0 1 1g)\nR2 b 0 1k\n").unwrap();
    let e = l.advance(&[], 0.1).unwrap_err();
    assert!(e[0].message.contains("too much work"), "{e:?}");
    assert!(l.advance(&[], 0.1).is_err(), "it does not go on after that");
    drop(l);
    assert!(begun.elapsed() < Duration::from_secs(12));
}
