use super::*;
use crate::pins::Severity;
use crate::spice::{Event, Step, Trust, measure, start};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Tests that need ngspice say that they were skipped where it is missing.
pub(crate) fn ngspice() -> Option<Ngspice> {
    let s = Ngspice::default();
    match s.check() {
        Ok(_) => Some(s),
        Err(u) => {
            eprintln!("SKIPPED, needs ngspice: {u}");
            None
        }
    }
}

/// Ohmic, and ngspice where it is installed.
pub(crate) fn both() -> Vec<Arc<dyn Simulator>> {
    let mut all: Vec<Arc<dyn Simulator>> = vec![Arc::new(crate::spice::Ohmic)];
    all.extend(ngspice().map(|n| Arc::new(n) as Arc<dyn Simulator>));
    all
}

fn run(s: &dyn Simulator, text: &str) -> Results {
    s.run(&Job::new(text, "."), &|_| {}, &Stop::default()).unwrap()
}

#[test]
fn reads_versions() {
    assert_eq!(version("** ngspice-47 : Circuit level"), Some(47));
    assert_eq!(version("** ngspice-44.2 : Circuit"), Some(44));
    assert_eq!(version("zsh: no such thing"), None);
    let not = Ngspice { program: Some("/nowhere/ngspice".into()), openvaf: None };
    assert!(not.check().unwrap_err().what.contains("does not answer"));
}

#[test]
fn every_analysis() {
    for s in both() {
        let r = run(&*s, "t\nV1 in 0 DC 1 AC 1 SIN(0 1 1k)\nR1 in out 1k\nC1 out 0 1u\nR2 out 0 1k\n\
            .op\n.ac dec 20 1 100k\n.tran 5u 5m\n.dc V1 0 2 1 R2 1k 3k 2k\n.noise v(out) V1 dec 5 1 1k\n.tf v(out) V1\n.end\n");
        assert_eq!(r.problems, [], "{}", s.name());
        let op = r.operating().unwrap();
        assert!((op.net("OUT").unwrap() - 0.5).abs() < 1e-9);
        assert!((op.current("R1").unwrap() - 0.5e-3).abs() < 1e-9 && (op.power("r1").unwrap() - 0.25e-3).abs() < 1e-9);
        assert!((op.current("V1").unwrap() + 0.5e-3).abs() < 1e-9);
        let ac = r.plot(PlotKind::Ac).unwrap();
        let out = ac.vector("out").unwrap();
        let corner = measure::Measure::HighCorner.of(ac, out).unwrap().0;
        assert!((corner / 318.31 - 1.).abs() < 1e-3, "{corner}");
        assert!(!ac.vectors.iter().any(|v| v.name.starts_with('@')), "no currents at rest in a frequency response");
        let tran = r.plot(PlotKind::Tran).unwrap();
        assert!((measure::Measure::Frequency.of(tran, tran.vector("v(in)").unwrap()).unwrap().0 - 1000.).abs() < 1.);
        assert!(tran.vector("@r1[i]").is_some());
        let dc: Vec<_> = r.plots.iter().filter(|p| p.kind == PlotKind::Dc).collect();
        assert_eq!(dc.len(), 2);
        assert_eq!(dc[1].step, [("R2".to_string(), 3000.)]);
        assert!((dc[1].vector("out").unwrap().data.real(2).unwrap() - 1.5).abs() < 1e-6);
        assert_eq!(dc[1].axis.as_ref().unwrap().data, Data::Real(vec![0., 1., 2.]));
        let tf = r.plot(PlotKind::Tf).unwrap();
        assert!((tf.vector("gain").unwrap().data.real(0).unwrap() - 0.5).abs() < 1e-9 && (tf.vector("output_resistance").unwrap().data.real(0).unwrap() - 500.).abs() < 1e-3);
        // Thermal noise of 500 Ω: sqrt(4kTR) at 27 °C.
        let noise = r.plot(PlotKind::Noise).unwrap().vector("onoise_spectrum").unwrap().data.real(0).unwrap();
        assert!((noise / (4. * 1.380649e-23 * 300.15 * 500f64).sqrt() - 1.).abs() < 1e-2, "{noise}");
        assert!(r.plot(PlotKind::NoiseTotal).unwrap().vector("onoise_total").is_some());
    }
}

#[test]
fn steps_and_progress() {
    for s in both() {
        let seen = Mutex::new(Vec::new());
        let mut job = Job::new("t\n.param r=1k\nV1 in 0 1\nR1 in out {r}\nR2 out 0 1k\n.op\n", ".");
        job.steps = vec![Step::parse(".step param r list 1k 3k").unwrap(), Step::parse(".step R2 1k 2k 1k").unwrap()];
        let r = s.run(&job, &|p| seen.lock().unwrap().push(p), &Stop::default()).unwrap();
        assert_eq!(r.problems, []);
        let out: Vec<f64> = r.plots.iter().map(|p| p.operating().net("out").unwrap()).collect();
        for (got, want) in out.iter().zip([0.5, 2. / 3., 0.25, 0.4]) {
            assert!((got - want).abs() < 1e-6, "{out:?}");
        }
        assert_eq!(r.plots[3].step, [("r".to_string(), 3000.), ("R2".to_string(), 2000.)]);
        let seen = seen.into_inner().unwrap();
        assert!(seen.last().unwrap().done == 1. && seen.windows(2).all(|w| w[0].done <= w[1].done));
        job.steps = vec![Step::parse(".step param nope list 1").unwrap()];
        assert!(s.run(&job, &|_| {}, &Stop::default()).unwrap().problems[0].message.contains(".param nope"));
    }
}

#[test]
fn mistakes_lead_to_the_line() {
    let mut wrong: Vec<String> = Vec::new();
    for s in both() {
        let one = |text: &str| run(&*s, text).problems.into_iter().next().unwrap_or_else(|| panic!("no problem in {text}"));
        let p = one("t\nV1 a 0 1\n* note\nD1 a 0 NOPE\n.op\n.end\n");
        assert_eq!((p.line, p.name.as_deref(), p.severity), (Some(3), Some("D1"), Severity::Error), "{p:?}");
        for (text, line, says) in [
            ("t\nV1 a 0 1\n\nR1 a 0 {foo}\n.op\n", Some(3), ".param foo=1"),
            ("t\nV1 a 0 1\n\nX1 a 0 NOPE\n.op\n", Some(3), "subcircuit"),
            ("t\nV1 a 0 1\nV2 a 0 2\n.op\n", Some(1), "loop of sources"),
            ("t\nV1 a 0 1\n* x\nV3 a a 1\n.op\n", Some(3), "short"),
            ("t\nV1 a 0 1\nC1 a b 1u\nC2 b 0 1u\n.op\n", None, "no path for direct current"),
            ("t\nV1 a 0 1\nR1 a 0 1\n.dc V9 0 1 1\n", Some(3), "Choose another"),
            ("t\nV1 a 0 1\nR1 a 0 1\n", None, "nothing to compute"),
            ("t\n.op\n", None, "empty"),
            ("t\nV1 a 0 1\nR1 a 0 zz\n.op\n", Some(2), "cannot read"),
        ] {
            // Ohmic divides the voltage by the capacitors, as it would be after switching on.
            if s.name() == "ohmic" && text.contains("C2 b 0") {
                continue;
            }
            let p = one(text);
            // Of two sources in a loop, each simulator names another one.
            let line = if s.name() == "ohmic" && says == "loop of sources" { Some(2) } else { line };
            if p.line != line || !p.message.contains(says) {
                wrong.push(format!("{}: {text}: {p:?}", s.name()));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The names a circuit from somebody else could use to start a program.
#[test]
fn a_circuit_cannot_start_programs() {
    let Some(s) = ngspice() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("started");
    let shell = format!("shell touch {}", mark.display());
    std::fs::write(dir.path().join("inner.lib"), format!("*#{shell}\n.control\n{shell}\n.endc\n")).unwrap();
    for text in [
        format!("t\nV1 a 0 1\nR1 a 0 1\n.op\n.control\n{shell}\n.endc\n"),
        format!("*ng_script\n{shell}\n"),
        format!("t\nV1 a 0 1\nR1 a 0 1\n*#{shell}\n.op\n"),
        format!("t\nV1 a 0 1\nR1 a 0 1\n.include inner.lib\n.op\n"),
        format!("t\nV1 a 0 1\nR1 a 0 1\n.con\n+trol\n{shell}\n.endc\n.op\n"),
        format!("t\nV1 a 0 1\nR1 a 0 1\r*#{shell}\n.op\n"),
        format!("t\nV1 a 0 1\nR1 a 0 1\n.title x\n.option x=`{shell}`\n.op\n"),
    ] {
        let r = s.run(&Job::new(text.clone(), dir.path()), &|_| {}, &Stop::default()).unwrap();
        assert!(!mark.exists(), "started a program: {text}\n{}", r.log);
    }
    if cfg!(unix) {
        let mut job = Job::new(format!("t\nV1 a 0 1\nR1 a 0 1\n.op\n.control\n{shell}\n.endc\n"), dir.path());
        job.trust = Trust { programs: true, files: false };
        s.run(&job, &|_| {}, &Stop::default()).unwrap();
        assert!(mark.exists(), "with permission it runs, so the test above can fail");
    }
}

#[test]
fn stops_quickly_and_leaves_nothing_behind() {
    for s in both() {
        let text = "t\nV1 a 0 SIN(0 1 1k)\nR1 a b 1k\nC1 b 0 1u\n.tran 1m 10 0 1n\n";
        let (tx, rx) = mpsc::channel();
        let running = start(s, Job::new(text, "."), move |e| drop(tx.send(e)));
        std::thread::sleep(Duration::from_millis(300));
        let at = Instant::now();
        running.cancel();
        let last = rx.iter().last().unwrap();
        assert!(matches!(last, Event::Finished(Err(Failure::Stopped))), "{last:?}");
        assert!(at.elapsed() < Duration::from_secs(4));
    }
}

/// A stand-in for OpenVAF, which is not everywhere.
#[cfg(unix)]
#[test]
fn verilog_a_is_compiled_first() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tool = |name: &str, script: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    };
    std::fs::write(dir.path().join("d.va"), "module d(a,c);\nendmodule\n").unwrap();
    let text = "t\nN1 a 0 dm\n.model dm d\n.hdl \"d.va\"\n.op\n";
    let good = Ngspice { program: Some(tool("ng", "cat run0.cir model0.osdi")), openvaf: Some(tool("va", "cp \"$1\" \"$3\"")) };
    let r = good.run(&Job::new(text, dir.path()), &|_| {}, &Stop::default()).unwrap();
    assert!(r.log.contains(".control\npre_osdi model0.osdi\n.endc") && r.log.contains("module d(a,c);"), "{}", r.log);
    let bad = Ngspice { openvaf: Some(tool("vb", "echo \"error: no such port\"; echo \"  --> $1:3:1\"; exit 1")), ..good.clone() };
    let r = bad.run(&Job::new(text, dir.path()), &|_| {}, &Stop::default()).unwrap();
    assert_eq!((r.problems[0].message.as_str(), r.problems[0].line), ("d.va, line 3: no such port", Some(3)), "{}", r.log);
}
