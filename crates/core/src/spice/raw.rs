//! Reads the raw files of SPICE, binary or as text. One file can hold several plots.

use super::{Data, Vector};

/// A plot as it is in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct RawPlot {
    /// Such as `Transient Analysis`.
    pub name: String,
    /// The first is the axis, if there is one.
    pub vectors: Vec<Vector>,
}

/// Reads all plots. A file that ends early, after a stopped run, gives what is there.
pub fn read(bytes: &[u8]) -> Result<Vec<RawPlot>, String> {
    let mut at = 0;
    let mut out = Vec::new();
    while let Some(plot) = plot(bytes, &mut at)? {
        out.push(plot);
    }
    Ok(out)
}

fn line<'a>(bytes: &'a [u8], at: &mut usize) -> Option<std::borrow::Cow<'a, str>> {
    let rest = bytes.get(*at..).filter(|r| !r.is_empty())?;
    let end = rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
    *at += (end + 1).min(rest.len());
    Some(String::from_utf8_lossy(rest[..end].strip_suffix(b"\r").unwrap_or(&rest[..end])))
}

fn plot(bytes: &[u8], at: &mut usize) -> Result<Option<RawPlot>, String> {
    let (mut name, mut complex, mut count, mut points) = (String::new(), false, 0usize, 0usize);
    let mut vectors: Vec<Vector> = Vec::new();
    let bad = |what: &str| format!("The result file is damaged: {what}");
    while let Some(l) = line(bytes, at) {
        let (key, value) = l.split_once(':').unwrap_or((&l, ""));
        let value = value.trim();
        let number = || value.split_whitespace().next().and_then(|v| v.parse::<usize>().ok()).ok_or_else(|| bad(&l));
        match key.trim().to_ascii_lowercase().as_str() {
            "plotname" => name = value.into(),
            "flags" => complex = value.to_ascii_lowercase().contains("complex"),
            "no. variables" => count = number()?,
            "no. points" => points = number()?,
            "variables" => {
                // The first can follow on the same line.
                let mut next = Some(value.to_string()).filter(|v| !v.is_empty());
                for _ in 0..count {
                    let l = match next.take() {
                        Some(l) => l,
                        None => line(bytes, at).ok_or_else(|| bad("the list of names ends early"))?.into_owned(),
                    };
                    let mut words = l.split_whitespace().skip(1);
                    let (Some(name), Some(kind)) = (words.next(), words.next()) else { return Err(bad(&l)) };
                    let (name, unit) = tidy(name, kind);
                    vectors.push(Vector { name, unit: unit.into(), data: if complex { Data::Complex(Vec::new()) } else { Data::Real(Vec::new()) } });
                }
            }
            "binary" => {
                let each = if complex { 16 } else { 8 };
                let row = each * count;
                let rows = if row == 0 { 0 } else { points.min((bytes.len() - *at) / row) };
                let number = |at: usize| f64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"));
                for (i, v) in vectors.iter_mut().enumerate() {
                    let places = (0..rows).map(|r| *at + r * row + i * each);
                    match &mut v.data {
                        Data::Real(d) => *d = places.map(number).collect(),
                        Data::Complex(d) => *d = places.map(|p| [number(p), number(p + 8)]).collect(),
                    }
                }
                *at = (*at + rows * row).min(bytes.len());
                return Ok(Some(RawPlot { name, vectors }));
            }
            "values" => {
                'points: for _ in 0..points {
                    for i in 0..count {
                        let text = loop {
                            match line(bytes, at) {
                                Some(l) if l.trim().is_empty() => {}
                                Some(l) => break l.into_owned(),
                                None => break 'points,
                            }
                        };
                        // The first line of each point starts with its number.
                        let value = text.split_whitespace().last().unwrap_or("");
                        let (re, im) = value.split_once(',').unwrap_or((value, "0"));
                        let (Ok(re), Ok(im)) = (re.parse::<f64>(), im.parse::<f64>()) else { return Err(bad(&text)) };
                        match &mut vectors[i].data {
                            Data::Real(d) => d.push(re),
                            Data::Complex(d) => d.push([re, im]),
                        }
                    }
                }
                // A last point that is not complete would shift one vector against the others.
                let whole = vectors.last().map_or(0, |v| v.data.len());
                for v in &mut vectors {
                    match &mut v.data {
                        Data::Real(d) => d.truncate(whole),
                        Data::Complex(d) => d.truncate(whole),
                    }
                }
                return Ok(Some(RawPlot { name, vectors }));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// ngspice puts a second name around some, as in `i(@r1[i])`.
fn tidy(name: &str, kind: &str) -> (String, &'static str) {
    let inner = name.split_once('(').and_then(|(_, r)| r.strip_suffix(')')).filter(|r| r.starts_with('@'));
    let mut name = inner.unwrap_or(name).to_string();
    if let Some(source) = name.strip_suffix("#branch") {
        name = format!("i({source})");
    }
    let unit = match kind {
        "voltage" => "V",
        "current" => "A",
        "time" => "s",
        "frequency" => "Hz",
        "power" => "W",
        "admittance" => "S",
        "impedance" | "res-sweep" => "Ω",
        "temp-sweep" | "temperature" => "°C",
        "charge" => "C",
        "capacitance" => "F",
        "voltage-density" => "V/√Hz",
        "current-density" => "A/√Hz",
        _ => "",
    };
    (name, unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "Title: t\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: 2       \nVariables:\n\t0\tfrequency\tfrequency\tgrid=3\n\t1\ti(@r1[i])\tcurrent\n";

    #[test]
    fn text_and_binary_are_the_same() {
        let text = format!("{HEAD}Values:\n0\t\t1.0e+00,0.0\n\t2.0,-3.0\n\n1\t\t1.0e+01,0.0\n\t4.0,5.0\n\n");
        let mut binary = format!("{HEAD}Binary:\n").into_bytes();
        for v in [1f64, 0., 2., -3., 10., 0., 4., 5.] {
            binary.extend(v.to_le_bytes());
        }
        // A second plot follows, and a third is cut off.
        let one = binary.clone();
        binary.extend(&one);
        binary.extend(&one[..one.len() - 20]);
        let a = read(text.as_bytes()).unwrap();
        let b = read(&binary).unwrap();
        assert_eq!((a.len(), b.len()), (1, 3));
        assert_eq!(a[0], b[1]);
        assert_eq!(a[0].vectors[1], Vector { name: "@r1[i]".into(), unit: "A".into(), data: Data::Complex(vec![[2., -3.], [4., 5.]]) });
        assert_eq!(b[2].vectors[1].data.len(), 1);
        assert_eq!(read(b"").unwrap(), []);
        assert_eq!(read(b"no such thing").unwrap(), []);
        assert!(read(b"No. Variables: x\n").is_err());
        assert!(read(b"No. Variables: 3\nVariables:\n").is_err());
    }
}
