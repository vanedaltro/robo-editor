//! Results as plain text: a small plot for terminals and logs, and CSV files.

use super::{Data, Plot, Vector, measure, value};

/// Draws curves with one letter each. The axis is spread by factors for a frequency response.
pub fn plot(plot: &Plot, curves: &[Vector], width: usize, height: usize) -> String {
    let (width, height) = (width.clamp(20, 400), height.clamp(4, 100));
    let Some(axis) = &plot.axis else { return table(curves) };
    let x = axis.data.magnitudes();
    let log = axis.unit == "Hz" && x.first().is_some_and(|f| *f > 0.) && x.last() > x.first().map(|f| f * 9.).as_ref();
    let ys: Vec<Vec<f64>> = curves.iter().map(|c| c.data.magnitudes()).collect();
    let numbers = || ys.iter().flatten().copied().filter(|v| v.is_finite());
    let (Some(from), Some(to), Some(mut low), Some(mut high)) = (x.first().copied(), x.last().copied(), numbers().reduce(f64::min), numbers().reduce(f64::max)) else {
        return "No points\n".into();
    };
    if high - low < 1e-12 * high.abs().max(1e-300) {
        let room = if high == 0. { 1. } else { high.abs() * 0.1 };
        (low, high) = (low - room, high + room);
    }
    let place = |v: f64| if log { (v / from).ln() / (to / from).ln() } else { (v - from) / (to - from) };
    let mut grid = vec![vec![' '; width]; height];
    let row = |v: f64| (((high - v) / (high - low)) * (height - 1) as f64).round() as usize;
    if low < 0. && high > 0. {
        grid[row(0.)].fill('·');
    }
    for (y, sign) in ys.iter().zip("*o+x#%@&".chars().cycle()) {
        let mut last: Option<(usize, usize)> = None;
        for (px, py) in measure::thin(&x, y, from, to, width, log).into_iter().filter(|p| p.1.is_finite()) {
            let (c, r) = (((place(px) * (width - 1) as f64).round() as usize).min(width - 1), row(py));
            // Lines, not dots: steep parts and wide gaps are filled.
            let (c0, r0) = last.unwrap_or((c, r));
            let n = c.abs_diff(c0).max(r.abs_diff(r0)).max(1);
            for i in 0..=n {
                let between = |a: usize, b: usize| (a as f64 + (b as f64 - a as f64) * i as f64 / n as f64).round() as usize;
                grid[between(r0, r)][between(c0, c)] = sign;
            }
            last = Some((c, r));
        }
    }
    let unit = curves.first().map(|c| c.unit.as_str()).filter(|u| curves.iter().all(|c| c.unit == *u)).unwrap_or("");
    let names: Vec<String> = curves.iter().zip("*o+x#%@&".chars().cycle()).map(|(c, sign)| format!("{sign} {}", c.name)).collect();
    let mut out = format!("{}\n", names.join("   "));
    for (r, line) in grid.iter().enumerate() {
        let label = if r == 0 { value::show(high, unit) } else if r == height - 1 { value::show(low, unit) } else { String::new() };
        out.push_str(format!("{label:>12} |{}", line.iter().collect::<String>()).trim_end());
        out.push('\n');
    }
    let (a, b) = (value::show(from, &axis.unit), value::show(to, &axis.unit));
    out.push_str(&format!("{:>12} +{}\n{:>14}{a}{b:>w$}\n", "", "-".repeat(width), "", w = width.saturating_sub(a.chars().count())));
    out
}

/// Values without an axis, one on each line.
pub fn table(vectors: &[Vector]) -> String {
    let wide = vectors.iter().map(|v| v.name.chars().count()).max().unwrap_or(0);
    vectors.iter().map(|v| format!("  {:<wide$}  {}\n", v.name, v.data.magnitudes().first().map_or("-".into(), |x| value::show(*x, &v.unit)))).collect()
}

/// Comma-separated values with a line of names. Complex vectors get two columns.
pub fn csv(plot: &Plot, vectors: &[Vector]) -> String {
    let columns: Vec<&Vector> = plot.axis.iter().chain(vectors).collect();
    let quote = |t: String| if t.contains([',', '"']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t };
    let mut names = Vec::new();
    for v in &columns {
        match v.data {
            Data::Real(_) => names.push(quote(v.name.clone())),
            Data::Complex(_) => names.extend([quote(format!("re({})", v.name)), quote(format!("im({})", v.name))]),
        }
    }
    let mut out = names.join(",");
    out.push('\n');
    for i in 0..columns.iter().map(|v| v.data.len()).max().unwrap_or(0) {
        for (n, v) in columns.iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            match &v.data {
                Data::Real(d) => out.push_str(&d.get(i).map(|v| format!("{v:e}")).unwrap_or_default()),
                Data::Complex(d) => out.push_str(&d.get(i).map_or(",".into(), |c| format!("{:e},{:e}", c[0], c[1]))),
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spice::PlotKind;

    #[test]
    fn draws_and_exports() {
        let axis = Vector { name: "time".into(), unit: "s".into(), data: Data::Real((0..=100).map(|i| i as f64 * 1e-5).collect()) };
        let v = Vector { name: "v(a,b)".into(), unit: "V".into(), data: Data::Real((0..=100).map(|i| (i as f64 / 10.).sin()).collect()) };
        let p = Plot { kind: PlotKind::Tran, title: String::new(), step: Vec::new(), axis: Some(axis), vectors: vec![v.clone()] };
        let t = plot(&p, &[v.clone()], 60, 10);
        assert!(t.contains("* v(a,b)") && t.contains(" mV |") && t.contains("1 ms"), "{t}");
        assert_eq!(t.lines().count(), 13);
        let c = csv(&p, &[v]);
        assert!(c.starts_with("time,\"v(a,b)\"\n0e0,0e0\n1e-5,") && c.lines().count() == 102, "{c}");
        let flat = Vector { name: "f".into(), unit: "V".into(), data: Data::Real(vec![0.; 101]) };
        plot(&p, &[flat], 60, 10);
        plot(&p, &[], 60, 10);
    }
}
