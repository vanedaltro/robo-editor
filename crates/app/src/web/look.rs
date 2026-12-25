//! Only with the feature `look`, for screenshots and tests of the views in a browser: a page
//! around the app offers `solderLook(job)`, which returns results of a real simulator as text.
//! The same file is used by the helper outside that makes the text.

use solder_core::pins::Severity;
use solder_core::spice::{Data, Permission, Plot, PlotKind, Problem, Results, Vector};

const KINDS: [PlotKind; 7] = [PlotKind::Op, PlotKind::Dc, PlotKind::Ac, PlotKind::Tran, PlotKind::Noise, PlotKind::NoiseTotal, PlotKind::Tf];

/// One line for each thing, with tabs between its pieces.
#[allow(dead_code)]
pub fn write(r: &Results) -> String {
    let flat = |t: &str| t.replace(['\n', '\t'], " ");
    let mut out = String::new();
    for p in &r.problems {
        let needs = match &p.needs { None => String::new(), Some(Permission::Programs) => "programs".into(), Some(Permission::File(f)) => f.display().to_string() };
        out += &format!("problem\t{}\t{}\t{}\t{}\t{needs}\t{}\n", p.severity == Severity::Error, p.line.map_or(String::new(), |l| l.to_string()), p.name.as_deref().unwrap_or(""), flat(&p.message), flat(p.detail.as_deref().unwrap_or("")));
    }
    for p in &r.plots {
        out += &format!("plot\t{}\t{}", KINDS.iter().position(|k| *k == p.kind).unwrap_or(0), flat(&p.title));
        p.step.iter().for_each(|(n, v)| out += &format!("\t{n}={v}"));
        out.push('\n');
        for (what, v) in p.axis.iter().map(|a| ("axis", a)).chain(p.vectors.iter().map(|v| ("vector", v))) {
            let points = match &v.data {
                Data::Real(d) => d.iter().map(|v| format!("{v:e}")).collect::<Vec<_>>(),
                Data::Complex(d) => d.iter().map(|c| format!("{:e},{:e}", c[0], c[1])).collect(),
            };
            out += &format!("{what}\t{}\t{}\t{}\t{}\n", v.name, v.unit, matches!(v.data, Data::Complex(_)), points.join(" "));
        }
    }
    r.log.lines().for_each(|l| out += &format!("log\t{l}\n"));
    out
}

pub fn read(text: &str) -> Results {
    let mut r = Results::default();
    let some = |t: &str| Some(t.to_string()).filter(|t| !t.is_empty());
    for l in text.lines() {
        let t: Vec<&str> = l.split('\t').collect();
        match t[..] {
            ["problem", error, line, name, message, needs, detail] => r.problems.push(Problem {
                severity: if error == "true" { Severity::Error } else { Severity::Warning },
                message: message.into(),
                detail: some(detail),
                line: line.parse().ok(),
                name: some(name),
                needs: match needs { "" => None, "programs" => Some(Permission::Programs), f => Some(Permission::File(f.into())) },
            }),
            ["plot", kind, title, ref steps @ ..] => r.plots.push(Plot {
                kind: KINDS[kind.parse::<usize>().unwrap_or(0)],
                title: title.into(),
                step: steps.iter().filter_map(|s| s.split_once('=')).filter_map(|(n, v)| Some((n.to_string(), v.parse().ok()?))).collect(),
                axis: None,
                vectors: Vec::new(),
            }),
            [what @ ("axis" | "vector"), name, unit, complex, points] => {
                let number = |t: &str| t.parse::<f64>().unwrap_or(f64::NAN);
                let points = points.split(' ').filter(|p| !p.is_empty());
                let data = if complex == "true" { Data::Complex(points.filter_map(|p| p.split_once(',')).map(|(a, b)| [number(a), number(b)]).collect()) } else { Data::Real(points.map(number).collect()) };
                let v = Vector { name: name.into(), unit: unit.into(), data };
                let Some(p) = r.plots.last_mut() else { continue };
                if what == "axis" { p.axis = Some(v) } else { p.vectors.push(v) }
            }
            ["log", ref text @ ..] => r.log += &format!("{}\n", text.join("\t")),
            _ => {}
        }
    }
    r
}

#[cfg(target_family = "wasm")]
pub struct Look;

#[cfg(target_family = "wasm")]
impl Look {
    fn ask(text: &str) -> Option<String> {
        use wasm_bindgen::{JsCast as _, JsValue};
        let f = js_sys::Reflect::get(web_sys::window()?.as_ref(), &"solderLook".into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
        f.call1(&JsValue::NULL, &text.into()).ok()?.as_string()
    }
}

#[cfg(target_family = "wasm")]
impl solder_core::spice::Simulator for Look {
    fn name(&self) -> &'static str {
        solder_core::spice::builtin().name()
    }
    fn check(&self) -> Result<String, solder_core::spice::Unavailable> {
        Self::ask("").map_or_else(|| solder_core::spice::builtin().check(), Ok)
    }
    fn run(&self, job: &solder_core::spice::Job, _: &(dyn Fn(solder_core::spice::Progress) + Sync), _: &solder_core::spice::Stop) -> Result<Results, solder_core::spice::Failure> {
        let lines: Vec<String> = job.analyses.iter().map(|a| a.to_string()).collect();
        let text = format!("{} {}\n{}\n\n{}", job.trust.programs, job.trust.files, lines.join("\n"), job.text);
        Ok(read(&Self::ask(&text).unwrap_or_default()))
    }
}
