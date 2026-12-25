//! What part of a sheet is on screen. Pixels are counted from the corner of the canvas.

/// Pixels for one grid unit.
pub const NEAREST: f32 = 64.;
pub const FARTHEST: f32 = 1.2;
/// Where a schematic is easy to read. Fitting never goes nearer.
const USUAL: f32 = 20.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    /// Where the grid's origin is, in pixels.
    pub pan: (f32, f32),
    /// The zoom to glide to, and the place in pixels that stays where it is.
    goal: Option<(f32, (f32, f32))>,
}

impl Default for Camera {
    fn default() -> Self {
        Self { zoom: USUAL, pan: (80., 80.), goal: None }
    }
}

impl Camera {
    pub fn to_grid(&self, (x, y): (f32, f32)) -> (f32, f32) {
        ((x - self.pan.0) / self.zoom, (y - self.pan.1) / self.zoom)
    }
    pub fn to_pixels(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x * self.zoom + self.pan.0, y * self.zoom + self.pan.1)
    }
    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan = (self.pan.0 + dx, self.pan.1 + dy);
    }

    /// Zooms at once, as a gesture on a trackpad wants it.
    pub fn zoom_at(&mut self, at: (f32, f32), factor: f32) {
        self.goal = None;
        self.set_zoom(at, self.zoom * factor);
    }
    /// Zooms in small steps, see [`Camera::glide`]. For the wheel of a mouse and for buttons.
    pub fn zoom_to(&mut self, at: (f32, f32), factor: f32) {
        let from = self.goal.map_or(self.zoom, |g| g.0);
        self.goal = Some(((from * factor).clamp(FARTHEST, NEAREST), at));
    }
    fn set_zoom(&mut self, at: (f32, f32), zoom: f32) {
        let (x, y) = self.to_grid(at);
        self.zoom = zoom.clamp(FARTHEST, NEAREST);
        self.pan = (at.0 - x * self.zoom, at.1 - y * self.zoom);
    }
    /// One picture of the way to the goal. Returns whether there is more to come.
    pub fn glide(&mut self, seconds: f32) -> bool {
        let Some((goal, at)) = self.goal else { return false };
        let part = 1. - (-seconds.clamp(0.001, 0.1) * 18.).exp();
        let next = self.zoom * (goal / self.zoom).powf(part);
        let there = (next / goal).ln().abs() < 0.002;
        self.set_zoom(at, if there { goal } else { next });
        if there {
            self.goal = None;
        }
        !there
    }

    /// Shows a box (left, top, right, bottom) in the middle of a canvas, with room for the
    /// cards that lie on it: `margins` are left, top, right, bottom.
    pub fn fit(&mut self, (l, t, r, b): (f32, f32, f32, f32), (w, h): (f32, f32), margins: (f32, f32, f32, f32)) {
        self.goal = None;
        let (free_w, free_h) = ((w - margins.0 - margins.2).max(60.), (h - margins.1 - margins.3).max(60.));
        self.zoom = (free_w / (r - l).max(1.)).min(free_h / (b - t).max(1.)).clamp(FARTHEST, USUAL);
        self.pan = (margins.0 + (free_w - (l + r) * self.zoom) / 2., margins.1 + (free_h - (t + b) * self.zoom) / 2.);
    }
    /// Moves just enough to have a place on screen.
    pub fn reveal(&mut self, at: (f32, f32), (w, h): (f32, f32)) {
        let (x, y) = self.to_pixels(at);
        if x < 40. || y < 40. || x > w - 40. || y > h - 40. {
            self.goal = None;
            self.pan_by(w / 2. - x, h / 2. - y);
        }
    }
    /// The grid places in sight: left, top, right, bottom.
    pub fn sight(&self, (w, h): (f32, f32)) -> (f32, f32, f32, f32) {
        let ((l, t), (r, b)) = (self.to_grid((0., 0.)), self.to_grid((w, h)));
        (l, t, r, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_under_the_pointer_stays() {
        let mut c = Camera::default();
        let at = (321., 123.);
        let before = c.to_grid(at);
        c.zoom_at(at, 1.7);
        c.zoom_to(at, 0.3);
        let goal = c.zoom * 0.3;
        let mut steps = 0;
        while c.glide(1. / 60.) {
            steps += 1;
            assert!(steps < 200, "it arrives");
        }
        assert!(steps > 5, "in several pictures");
        assert!((c.zoom - goal).abs() < 1e-3);
        let after = c.to_grid(at);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        c.zoom_at(at, 1e6);
        assert_eq!(c.zoom, NEAREST);
    }

    #[test]
    fn fitting_shows_everything_beside_the_cards() {
        let mut c = Camera::default();
        c.fit((-10., -5., 90., 45.), (1000., 600.), (20., 20., 200., 60.));
        let (l, t) = c.to_pixels((-10., -5.));
        let (r, b) = c.to_pixels((90., 45.));
        assert!(l >= 19.9 && t >= 19.9 && r <= 800.1 && b <= 540.1, "{l} {t} {r} {b}");
        c.fit((0., 0., 0., 0.), (1000., 600.), (0., 0., 0., 0.));
        assert_eq!(c.zoom, USUAL);
        assert_eq!(c.to_pixels((0., 0.)), (500., 300.));
    }
}
