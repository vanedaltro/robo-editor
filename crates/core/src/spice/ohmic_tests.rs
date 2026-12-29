use super::*;
use crate::spice::ngspice::tests::ngspice;
use crate::spice::{Step, start};

fn run(text: &str) -> Results {
    Ohmic.run(&Job::new(text, "."), &|_| {}, &Stop::default()).unwrap()
}
fn real(p: &Plot, name: &str) -> Vec<f64> {
    match &p.vector(name).unwrap_or_else(|| panic!("no {name} in {:?}", p.vectors.iter().map(|v| &v.name).collect::<Vec<_>>())).data {
        Data::Real(v) => v.clone(),
        d => panic!("{d:?}"),
    }
}
/// The value at a time between two points.
fn at(p: &Plot, name: &str, time: f64) -> f64 {
    let (Data::Real(t), v) = (&p.axis.as_ref().unwrap().data, real(p, name)) else { panic!() };
    ohmic_results::interpolate(t, &v, time).unwrap()
}

#[test]
fn its_version_is_the_one_in_use() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap().replace("\r\n", "\n");
    assert!(lock.contains(&format!("name = \"ohmic-session\"\nversion = \"{VERSION}\"")), "VERSION in ohmic.rs is not the version in Cargo.lock");
}

#[test]
fn parts_inside_subcircuits_have_the_names_of_ngspice() {
    let text = "t\n.subckt half a b\nR1 a c 1k\nV9 c d 0\nX2 d b inner\n.ends\n.subckt inner a b PARAMS: r=1k\nR7 a b {r}\nC7 a b 1n\n.ends\nV1 in 0 DC 3\nX1 in 0 half\n.op\n";
    let r = run(text);
    assert_eq!(r.problems, []);
    let names = |r: &Results| {
        let mut n: Vec<String> = r.plots[0].vectors.iter().map(|v| format!("{} {}", v.name.to_lowercase(), v.unit)).collect();
        n.sort();
        n
    };
    let op = r.operating().unwrap();
    assert!((op.current("r.x1.x2.r7").unwrap() - 1.5e-3).abs() < 1e-9 && (op.current("v.x1.v9").unwrap() - 1.5e-3).abs() < 1e-9, "{op:?}");
    assert!((op.net("x1.c").unwrap() - 1.5).abs() < 1e-9);
    if let Some(ng) = ngspice() {
        let theirs = ng.run(&Job::new(text, "."), &|_| {}, &Stop::default()).unwrap();
        let own = names(&r);
        assert!(names(&theirs).iter().all(|n| own.contains(n)), "{own:?} {:?}", names(&theirs));
    }
}

/// Ohmic gives the charge of a capacitor and not its current.
#[test]
fn a_capacitor_has_a_current() {
    let r = run("t\nV1 in 0 SIN(0 1 1k)\nR1 in out 1k\nC1 out 0 1u\n.tran 5u 5m\n.op\n");
    let p = r.plot(PlotKind::Tran).unwrap();
    let (through, into) = (real(p, "@c1[i]"), real(p, "@r1[i]"));
    let most = into.iter().fold(0f64, |m, v| m.max(v.abs()));
    let Data::Real(t) = &p.axis.as_ref().unwrap().data else { panic!() };
    // The mean over a step is the current in its middle.
    let off = (1..t.len()).map(|i| (through[i] - (into[i] + into[i - 1]) / 2.).abs()).fold(0f64, f64::max);
    assert!(off < most * 0.01, "{off} of {most}");
    assert_eq!(r.operating().unwrap().current("C1"), Some(0.));
    assert_eq!(p.vector("@c1[i]").unwrap().unit, "A");
}

#[test]
fn a_model_in_verilog_a_needs_no_compiler() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("half.va"), "`include \"disciplines.vams\"\nmodule half(a, c);\n inout a, c; electrical a, c;\n parameter real g = 1m;\n analog I(a, c) <+ g * V(a, c);\nendmodule\n").unwrap();
    let text = "t\nV1 in 0 1\nR1 in a 1k\nN1 a 0 m\n.model m half g=1m\n.hdl \"half.va\"\n.op\n";
    let job = |text: &str| Ohmic.run(&Job::new(text, dir.path()), &|_| {}, &Stop::default()).unwrap();
    let r = job(text);
    assert_eq!(r.problems, []);
    assert!((r.operating().unwrap().net("a").unwrap() - 0.5).abs() < 1e-6);
    std::fs::write(dir.path().join("half.va"), "`include \"disciplines.vams\"\nmodule half(a, c); inout a, c; electrical a, c;\n analog I(a, c) <+ g * V(a, c);\nendmodule\n").unwrap();
    let r = job(text);
    assert!(r.problems[0].message.starts_with("half.va, line 3: ") && r.problems[0].line == Some(5), "{:?}", r.problems);
}

/// A divider by four in Verilog between an analog clock and a filter.
#[test]
fn verilog_and_spice_run_together() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("div.v"), "module div(input clk, input reset, output q);\n reg [1:0] n;\n assign q = n[1];\n always @(posedge clk or posedge reset)\n  if (reset) n <= 0; else n <= n + 1;\n initial $display(\"hello from Verilog\");\nendmodule\n").unwrap();
    let text = "t\n.hdl \"div.v\"\nVclk clk 0 PULSE(0 5 1u 1n 1n 499n 1u)\nVr reset 0 PULSE(5 0 0.5u 1n 1n 1)\nN1 clk reset q div\nR1 q slow 1k\nC1 slow 0 100p\n.tran 10n 12u\n";
    let r = Ohmic.run(&Job::new(text, dir.path()), &|_| {}, &Stop::default()).unwrap();
    assert!(!r.failed(), "{:?}", r.problems);
    let p = r.plot(PlotKind::Tran).unwrap();
    // The clock rises at 1, 2, 3 µs and so on; q is high after the second and third rise.
    for (time, high) in [(0.9e-6, false), (1.8e-6, false), (2.8e-6, true), (3.8e-6, true), (4.8e-6, false), (6.8e-6, true)] {
        let v = at(p, "slow", time);
        assert_eq!(v > 2.5, high, "{v} V at {time} s");
    }
    assert!(r.log.contains("hello from Verilog"), "{}", r.log);
}

/// A module from somebody else can be endless and wants to write files.
#[test]
fn a_strange_module_does_no_harm() {
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path().join("own");
    std::fs::create_dir(&own).unwrap();
    let run = |body: &str, analysis: &str| {
        std::fs::write(own.join("m.v"), format!("module m(input c, output reg q);\n{body}\nendmodule\n")).unwrap();
        Ohmic.run(&Job::new(format!("t\nV1 c 0 1\nN1 c q m\nR1 q 0 1k\n.hdl \"m.v\"\n{analysis}\n"), &own), &|_| {}, &Stop::default()).unwrap()
    };
    for endless in ["initial forever q = ~q;", "initial forever $display(\"a\");", "function integer f(input integer n); f = f(n + 1); endfunction\ninitial q = f(1);"] {
        let r = run(endless, ".op");
        assert!(r.failed() && r.problems[0].message.starts_with("N1: m.v, line ") && r.problems[0].line == Some(2), "{:?}", r.problems);
    }
    let r = run("integer f; initial begin q = 1; f = $fopen(\"made.txt\", \"w\"); $fdisplay(f, \"x\"); $dumpfile(\"../made.vcd\"); $dumpvars; end", ".tran 1u 10u");
    assert!(!r.failed() && r.problems.iter().any(|p| p.message.contains("made.txt")), "{:?}", r.problems);
    assert_eq!((std::fs::read_dir(&own).unwrap().count(), std::fs::read_dir(dir.path()).unwrap().count()), (1, 1));
    let names: Vec<&str> = r.plots[0].vectors.iter().map(|v| v.name.as_str()).collect();
    assert!(names.contains(&"v(q)") && names.iter().all(|n| !n.contains('$')), "{names:?}");
}

#[test]
fn models_read_no_file_that_was_not_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path().join("own");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(dir.path().join("secret.vams"), "`include \"disciplines.vams\"\nmodule far(a, c);\n inout a, c; electrical a, c;\n analog I(a, c) <+ V(a, c);\nendmodule\n").unwrap();
    std::fs::write(own.join("near.va"), "`include \"../secret.vams\"\n").unwrap();
    let mut job = Job::new("t\nV1 a 0 1\nN1 a 0 m\n.model m far\n.hdl \"near.va\"\n.op\n", &own);
    let r = Ohmic.run(&job, &|_| {}, &Stop::default()).unwrap();
    assert!(r.failed() && r.problems.iter().any(|p| p.message.contains("outside the folder") && matches!(p.needs, Some(Permission::File(_)))), "{:?}", r.problems);
    job.trust.files = true;
    let r = Ohmic.run(&job, &|_| {}, &Stop::default()).unwrap();
    assert!((r.operating().unwrap().net("a").unwrap() - 1.).abs() < 1e-9, "{:?}", r.problems);
}

#[test]
fn what_only_ngspice_can_do_says_so() {
    let mut job = Job::new("t\nV1 a 0 1\nR1 a 0 1\n.op\n.control\nshell ls\n.endc\n", ".");
    for programs in [false, true] {
        job.trust.programs = programs;
        let r = Ohmic.run(&job, &|_| {}, &Stop::default()).unwrap();
        assert!(!r.failed() && r.plots.len() == 1);
        assert!(r.problems.len() == 1 && r.problems[0].message.contains("Only ngspice") && r.problems[0].needs.is_none(), "{:?}", r.problems);
    }
}

#[test]
fn a_result_that_is_too_large_ends() {
    let r = run("t\nV1 a 0 SIN(0 1 1meg)\nR1 a 0 1\n.tran 1n 10 0 1n\n");
    assert!(r.failed() && r.problems.iter().any(|p| p.message.contains("time step larger")), "{:?}", r.problems);
}

/// Every example, simulated by both.
#[test]
fn agrees_with_ngspice_on_the_examples() {
    use crate::schematic::{examples, netlist::netlist};
    let Some(ng) = ngspice() else { return };
    let mut wrong = Vec::new();
    for e in examples::EXAMPLES {
        let text = netlist(&(e.build)()).text;
        let run = |s: &dyn Simulator| {
            let mut job = Job::new(text.clone(), ".");
            // With usual steps, the current of the open transistor rings in ngspice. The shorter they
            // are, the closer it comes to what Ohmic says at once.
            if e.slug == "motor-driver" && s.name() == "ngspice" {
                job.analyses = vec![Analysis::parse(".tran 1u 5m 0 10n").unwrap()];
            }
            s.run(&job, &|_| {}, &Stop::default()).unwrap()
        };
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| run(&Ohmic));
            (a.join().unwrap(), run(&ng))
        });
        assert!(!a.failed() && !b.failed(), "{:?} {:?}", a.problems, b.problems);
        if a.plots.len() != b.plots.len() {
            wrong.push(format!("{}: {} and {} plots", e.name, a.plots.len(), b.plots.len()));
        }
        for (p, q) in a.plots.iter().zip(&b.plots) {
            for v in &q.vectors {
                // Nodes and currents inside a transistor that no drawing shows.
                if v.name.contains("#body") || v.name == "@q1[is]" {
                    continue;
                }
                let Some(own) = p.vector(&v.name) else {
                    wrong.push(format!("{} {}: no {}", e.name, p.title, v.name));
                    continue;
                };
                if own.unit != v.unit {
                    wrong.push(format!("{} {}: {} has {} and not {}", e.name, p.title, v.name, own.unit, v.unit));
                }
                let (x, y) = (own.data.magnitudes(), v.data.magnitudes());
                let most = y.iter().fold(1e-9f64, |m, v| m.max(v.abs()));
                let axis = |p: &Plot| p.axis.as_ref().map(|a| a.data.magnitudes());
                let off = match (axis(p), axis(q)) {
                    // At moments that neither has in particular.
                    (Some(s), Some(t)) => {
                        let (from, to) = (t[0].max(s[0]), t[t.len() - 1].min(s[s.len() - 1]));
                        let mut offs: Vec<f64> = (1..200).filter_map(|i| {
                            let at = from + (to - from) * f64::from(i) / 200.;
                            Some((ohmic_results::interpolate(&s, &x, at)? - ohmic_results::interpolate(&t, &y, at)?).abs())
                        }).collect();
                        offs.sort_by(f64::total_cmp);
                        // An edge that comes a moment earlier is no other result.
                        offs[offs.len() * 95 / 100]
                    }
                    _ => (x[0] - y[0]).abs(),
                };
                if off > most * 0.02 {
                    wrong.push(format!("{} {}: {} is off by {off:.3e} of {most:.3e}", e.name, p.title, v.name));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn many_steps_and_a_stop() {
    let mut job = Job::new("t\n.param r=1k\nV1 in 0 1\nR1 in out {r}\nR2 out 0 1k\n.op\n", ".");
    job.steps = vec![Step::parse(".step param r 1k 100k 1k").unwrap()];
    let r = Ohmic.run(&job, &|_| {}, &Stop::default()).unwrap();
    assert_eq!((r.plots.len(), r.problems.len()), (100, 0));
    let (tx, rx) = std::sync::mpsc::channel();
    drop(start(Arc::new(Ohmic), job, move |e| drop(tx.send(e))));
    assert!(matches!(rx.iter().last(), Some(crate::spice::Event::Finished(_))));
}

#[test]
fn a_net_between_modules_has_volts() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("m.v"), "module one(output y); assign y = 1; endmodule\nmodule inv(input a, output y); assign y = ~a; endmodule\n").unwrap();
    for (vhigh, volts) in [("", 5.), ("(vhigh=3.3)", 3.3)] {
        // Nothing else is on `a` and `b`. On `c`, a resistor is.
        let text = format!("t\n.hdl \"m.v\"\n.model m1 one {vhigh}\n.model m2 inv {vhigh}\nN1 a m1\nN2 a b m2\nN3 b c m2\nR1 c 0 1meg\nV1 d 0 1\nR2 d 0 1k\n.tran 1u 10u\n");
        let r = Ohmic.run(&Job::new(text, dir.path()), &|_| {}, &Stop::default()).unwrap();
        assert_eq!(r.problems, []);
        let p = r.plot(PlotKind::Tran).unwrap();
        for (net, v) in [("a", volts), ("b", 0.), ("c", volts), ("d", 1.)] {
            assert!((at(p, &format!("v({net})"), 5e-6) - v).abs() < 0.01, "{net} {vhigh}: {}", at(p, &format!("v({net})"), 5e-6));
            assert_eq!(p.vector(&format!("v({net})")).unwrap().unit, "V");
        }
    }
}
