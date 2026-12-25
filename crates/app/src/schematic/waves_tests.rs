use super::*;
use std::f64::consts::PI;

fn vector(name: &str, unit: &str, data: Vec<f64>) -> Vector {
    Vector { name: name.into(), unit: unit.into(), data: Data::Real(data) }
}
fn tran(n: usize, step: Vec<(String, f64)>) -> Plot {
    let t: Vec<f64> = (0..n).map(|i| i as f64 * 0.01 / (n - 1) as f64).collect();
    let size = step.first().map_or(1., |s| s.1);
    let wave = |f: f64, a: f64| t.iter().map(|t| a * (2. * PI * f * t).sin()).collect::<Vec<_>>();
    Plot { kind: PlotKind::Tran, title: ".tran".into(), step, vectors: vec![vector("v(in)", "V", wave(1000., size)), vector("v(out)", "V", wave(1000., 0.5 * size)), vector("@r1[i]", "A", wave(1000., 1e-3))], axis: Some(vector("time", "s", t)) }
}
fn ac() -> Plot {
    let f: Vec<f64> = (0..=100).map(|i| 10f64.powf(i as f64 / 20.)).collect();
    // One pole at 1 kHz.
    let out = f.iter().map(|f| { let x = f / 1000.; [1. / (1. + x * x), -x / (1. + x * x)] }).collect();
    Plot { kind: PlotKind::Ac, title: ".ac".into(), step: Vec::new(), axis: Some(vector("frequency", "Hz", f)), vectors: vec![Vector { name: "v(out)".into(), unit: "V".into(), data: Data::Complex(out) }] }
}
fn waves(plots: Vec<Plot>) -> Waves {
    let mut w = Waves::default();
    w.show(Arc::new(Results { plots, ..Results::default() }));
    w
}

#[test]
fn traces_stay_for_every_kind_of_plot() {
    let mut w = waves(vec![ac(), tran(1001, Vec::new())]);
    assert_eq!(w.kinds(), [PlotKind::Tran, PlotKind::Ac]);
    w.suggest(&["v(in)".into(), "v(out)".into(), "v(none)".into()]);
    assert_eq!(w.traces.len(), 2);
    assert!(w.toggle("i(r1)").unwrap());
    let panes = w.panes();
    assert_eq!(panes.iter().map(|p| (p.unit.as_str(), p.curves.len())).collect::<Vec<_>>(), [("V", 2), ("A", 1)]);
    w.change(2, |t| t.alone = true);
    assert_eq!(w.panes().len(), 3);
    // The same traces as a frequency response: size and phase. What it does not have says why.
    w.open(PlotKind::Ac);
    assert_eq!(w.panes().iter().map(|p| p.unit.as_str()).collect::<Vec<_>>(), ["dB", "°"]);
    assert!(w.trouble.contains_key(&1) && w.trouble.contains_key(&3) && w.log_axis());
    let out = w.panes()[0].curves[0];
    assert!((w.value(out, 1000.).unwrap() + 3.01).abs() < 0.02);
    assert!(w.measure(out).iter().any(|(m, t)| *m == Measure::HighCorner && (t.starts_with("9") || t.starts_with("1"))));
    // The next result keeps everything.
    w.show(Arc::new(Results { plots: vec![ac(), tran(11, Vec::new())], ..Results::default() }));
    assert_eq!((w.kind, w.traces.len()), (Some(PlotKind::Ac), 3));
    assert!(!w.toggle(" V( out ) ").unwrap(), "a second click takes it away");
    assert!(w.add("v(nowhere)").is_err() && w.traces.len() == 2);
    // An analysis that is new opens.
    let noise = Plot { kind: PlotKind::Noise, ..ac() };
    w.show(Arc::new(Results { plots: vec![ac(), tran(11, Vec::new()), noise], ..Results::default() }));
    assert_eq!(w.kind, Some(PlotKind::Noise));
}

#[test]
fn zoom_and_slide_stay_inside() {
    let mut w = waves(vec![tran(1001, Vec::new())]);
    w.add("v(in)").unwrap();
    assert_eq!(w.range(), (0., 0.01));
    w.zoom(0.5, 0.1);
    let (a, b) = w.range();
    assert!((a - 0.0045).abs() < 1e-9 && (b - 0.0055).abs() < 1e-9);
    assert!((w.unplace(w.place(0.005)) - 0.005).abs() < 1e-12);
    w.slide((a, b), 2.);
    assert!((w.range().0 - 0.0065).abs() < 1e-9);
    w.slide((a, b), 100.);
    let (c, d) = w.range();
    assert!(d == 0.01 && ((d - c) - (b - a)).abs() < 1e-9, "{c} {d}");
    w.slide((a, b), -100.);
    assert_eq!(w.range().0, 0.);
    w.zoom(0.5, 1e6);
    assert!(!w.zoomed());
    for _ in 0..500 {
        w.zoom(0.3, 0.5);
    }
    assert!(w.range().1 > w.range().0);
}

#[test]
fn a_zoom_by_factors_keeps_the_place_under_the_pointer() {
    let mut w = waves(vec![ac()]);
    w.add("v(out)").unwrap();
    let at = w.place(1000.);
    w.zoom(at, 0.25);
    assert!((w.place(1000.) - at).abs() < 1e-9);
}

#[test]
fn a_million_points_keep_every_peak() {
    let mut p = tran(1_000_001, Vec::new());
    if let Data::Real(v) = &mut p.vectors[1].data {
        v[777_777] = 42.;
    }
    let mut w = waves(vec![p]);
    w.add("v(out)").unwrap();
    let points = w.points(0, 900);
    assert!(points.len() <= 900 * 4 + 8 && points.iter().any(|p| p.1 == 42.));
    let pane = &w.panes()[0];
    assert!(w.height(pane, 900).1 > 42.);
    assert!(Arc::ptr_eq(&points, &w.points(0, 900)), "computed once");
}

#[test]
fn steps_are_a_family_with_one_colour() {
    let step = |v: f64| vec![("A".to_string(), v)];
    let mut w = waves(vec![tran(101, step(1.)), tran(101, step(2.))]);
    w.add("v(in)").unwrap();
    assert_eq!(w.curves.iter().map(|c| (c.trace, c.step, c.label.as_str())).collect::<Vec<_>>(), [(0, 0, "A = 1"), (0, 1, "A = 2")]);
    let csv = w.csv()();
    assert!(csv.starts_with("A,time,v(in)\n1e0,0e0,0e0\n"), "{csv}");
    assert_eq!(csv.lines().count(), 203);
}

#[test]
fn a_spectrum_shows_the_frequency() {
    let mut w = waves(vec![tran(4001, Vec::new())]);
    w.add("v(in)").unwrap();
    w.set_spectrum(true);
    assert_eq!(w.axis(), ("frequency", "Hz"));
    let c = &w.curves[0];
    let top = (0..c.y.len()).max_by(|a, b| c.y[*a].total_cmp(&c.y[*b])).unwrap();
    assert!((c.x[top] - 1000.).abs() < 1. && c.y[top].abs() < 0.2, "{} {}", c.x[top], c.y[top]);
    assert_eq!(w.panes()[0].unit, "dBV");
    w.set_spectrum(false);
    assert_eq!(w.axis().1, "s");
}

#[test]
fn cursors_and_a_sweep_that_goes_down() {
    let down = Plot { kind: PlotKind::Dc, title: String::new(), step: Vec::new(), axis: Some(vector("V1", "V", vec![2., 1., 0.])), vectors: vec![vector("v(out)", "V", vec![20., 10., 0.])] };
    let mut w = waves(vec![down]);
    w.add("v(out)").unwrap();
    assert_eq!(w.value(0, 1.5), Some(15.));
    w.put_cursor(0.5, false);
    w.put_cursor(1.5, true);
    assert_eq!(w.cursor_near(0.26, 0.02), Some(0));
    assert_eq!(w.cursor_near(0.76, 0.02), Some(1));
    assert_eq!(w.cursor_near(0.5, 0.02), None);
}

#[test]
fn grids_and_their_numbers() {
    let t = ticks(1., 1e6, 8, true);
    assert_eq!(t.iter().filter(|t| t.1).count(), 7);
    assert!(t.len() > 40);
    assert_eq!(ticks(1., 3., 4, true).len(), 5);
    assert_eq!(tick_text(0.0015, 0.0005, "s"), "1.5 ms");
    assert_eq!(tick_text(1e6, 0., "Hz"), "1 MHz");
    assert_eq!(tick_text(-40., 20., "dB"), "-40 dB");
    assert_eq!(tick_text(0., 1., "V"), "0 V");
    assert_eq!(tick_text(-1200., 200., "°"), "-1200°");
    assert_eq!(tick_text(5.0002, 0.0001, "V"), "5.0002 V");
}

#[test]
fn expressions_say_what_they_are_about() {
    assert_eq!(about("db(V(out)/v(in,x1.a)) + i(R1)"), [(true, "out".into()), (true, "in".into()), (true, "x1.a".into()), (false, "r1".into())]);
    assert_eq!(about("deriv(time)"), []);
    assert_eq!(about("v("), []);
}

#[test]
fn plots_fill_the_height_and_find_their_curve() {
    let mut w = waves(vec![tran(1001, Vec::new())]);
    for t in ["v(in)", "v(out)", "i(r1)"] {
        w.add(t).unwrap();
    }
    let panes = w.panes();
    let places = stack(&panes, 208.);
    assert_eq!(places, [(0., 100.), (108., 100.)]);
    // The top of the larger wave, at a quarter of its first period.
    let (low, high) = w.height(&panes[0], 1000);
    let y = place(1., low, high, false);
    assert_eq!(w.nearest(&panes[0], (0.025, y), 1000, 0.05).map(|c| w.curves[c].trace), Some(0));
    assert_eq!(w.nearest(&panes[0], (0.025, 0.1), 1000, 0.05), None);
}

#[test]
fn decibels_and_degrees_have_common_steps() {
    let at = |a, b, n, unit: &str| levels(a, b, n, false, unit).into_iter().map(|t| tick_text(t.0, 20., unit)).collect::<Vec<_>>();
    assert_eq!(at(-59., 4., 5, "dB"), ["-40 dB", "-20 dB", "0 dB"]);
    assert_eq!(at(-95., 5., 3, "°"), ["-90°", "-45°", "0°"]);
}
