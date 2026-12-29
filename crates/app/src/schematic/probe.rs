//! What a click on the drawing plots, in the simulator's words.

#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    /// A net by its name.
    Net(String),
    /// The expression for the number on a bus.
    Bus(String),
    /// The expression of a current.
    Current(String),
}

/// The current through a part or into one of its pins. `name` is the full name in SPICE. None if
/// only the net at the pin makes sense, or if the part has no single current.
pub fn probe(name: &str, pin: Option<&str>) -> Option<Probe> {
    let kind = name.chars().next()?.to_ascii_lowercase();
    let current = |of: &str| Some(Probe::Current(format!("@{}[{of}]", name.to_lowercase())));
    match (kind, pin.map(|p| p.to_lowercase()).as_deref()) {
        ('q', Some("c" | "collector")) | ('q', None) => current("ic"),
        ('q', Some("b" | "base")) => current("ib"),
        ('q', Some("e" | "emitter")) => current("ie"),
        ('m' | 'j', Some("d" | "drain")) | ('m' | 'j', None) => current("id"),
        ('m' | 'j', Some("g" | "gate")) => current("ig"),
        ('m' | 'j', Some("s" | "source")) => current("is"),
        // A subcircuit and coupled coils have no current of their own.
        ('x' | 'k', _) => None,
        (_, None) => Some(Probe::Current(format!("i({name})"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_of_transistors_have_currents() {
        let current = |t: &str| Some(Probe::Current(t.into()));
        assert_eq!(probe("Q1", Some("B")), current("@q1[ib]"));
        assert_eq!(probe("M1", None), current("@m1[id]"));
        assert_eq!(probe("R1", None), current("i(R1)"));
        assert_eq!(probe("r.X1.R1", None), current("i(r.X1.R1)"));
        assert_eq!((probe("R1", Some("1")), probe("XU1", None)), (None, None));
    }
}
