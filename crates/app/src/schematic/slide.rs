//! Turning a value with the mouse while the curves follow.

use super::Schem;
use gpui::{Context, Window};
use solder_core::spice::value;

/// Half of the slider is this many powers of ten.
const REACH: f64 = 1.;

/// A slider that is held.
pub struct Slide {
    pub part: u32,
    pub key: String,
    /// Where the mouse took it, and how many pixels half of it is.
    from: f32,
    half: f32,
    /// The value as it was, and as a number.
    before: String,
    value: f64,
    /// How far it is from the middle, -1 to 1.
    pub at: f32,
    changed: bool,
}

/// The value for a place of the slider: a tenth on the left, ten times as much on the right.
fn turned(value: f64, at: f32) -> String {
    value::format_with(value * 10f64.powf(REACH * at as f64), 3)
}

/// A plain number that a slider can change.
pub fn slides(text: &str) -> Option<f64> {
    value::parse(text).filter(|v| *v != 0. && v.is_finite())
}

impl Schem {
    pub fn slide_from(&mut self, part: u32, key: &str, x: f32, half: f32, cx: &mut Context<Self>) {
        let Some(before) = self.field(part, key) else { return };
        let Some(value) = slides(&before) else { return };
        self.slide = Some(Slide { part, key: key.into(), from: x, half: half.max(1.), before, value, at: 0., changed: false });
        cx.notify();
    }

    pub fn slide_to(&mut self, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.slide else { return };
        s.at = ((x - s.from) / s.half).clamp(-1., 1.);
        // The middle gives back what was there, in the user's own spelling.
        let text = if s.at.abs() < 0.02 { s.before.clone() } else { turned(s.value, s.at) };
        let (part, key, undo) = (s.part, s.key.clone(), s.changed);
        s.changed = text != s.before;
        let changed = s.changed;
        if self.field(part, &key).as_ref() == Some(&text) {
            return cx.notify();
        }
        self.act(window, cx, |stage| {
            // The whole way is one step for undo.
            if undo {
                stage.ed.undo();
            }
            if changed {
                stage.ed.set(part, &key, &text);
            }
            stage.ed.selection = [part].into_iter().collect();
        });
        self.simulate_along(window, cx);
    }

    pub fn slide_end(&mut self, cx: &mut Context<Self>) {
        if self.slide.take().is_some() {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_goes_from_a_tenth_to_ten_times() {
        assert_eq!([-1., 0., 0.5, 1.].map(|at| turned(4700., at)), ["470", "4.7k", "14.9k", "47k"]);
        assert_eq!(turned(-3., 1.), "-30");
        assert_eq!(["10u", "0", "{rload}", "2N3904"].map(|t| slides(t).is_some()), [true, false, false, false]);
    }
}
