//! The things of a scene as solids, in metres.

use super::math::{Pose, Quat, V3, v3};
use super::scene::{Scene, Shape};

const MM: f64 = 1e-3;
/// How thick the wall around the floor is.
pub const EDGE: f64 = 0.02;

#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// Half its length, half its width, and its height.
    Box(f64, f64, f64),
    /// Its radius and its height.
    Post(f64, f64),
    /// Like a box whose top goes up along x.
    Ramp(f64, f64, f64),
}

/// Something that a robot can hit, stand on or see. Its middle is on the floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Solid {
    /// The thing it is, or 0 for the wall around the floor.
    pub id: u32,
    pub form: Form,
    pub at: (f64, f64),
    pub turn: f64,
    /// Share of light that it reflects.
    pub reflection: f64,
}

/// Tape on the floor.
#[derive(Clone, Debug, PartialEq)]
pub struct Tape {
    pub id: u32,
    pub points: Vec<(f64, f64)>,
    pub half: f64,
    pub reflection: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    pub at: V3,
    pub light: f64,
}

/// A ray's first hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub away: f64,
    /// Points out of the surface.
    pub normal: V3,
    pub reflection: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Room {
    pub size: (f64, f64),
    pub reflection: f64,
    pub solids: Vec<Solid>,
    pub tapes: Vec<Tape>,
    pub lamps: Vec<Lamp>,
}

impl Solid {
    /// A point of the room as this thing sees it.
    pub fn inward(&self, x: f64, y: f64) -> (f64, f64) {
        let (s, c) = self.turn.sin_cos();
        let (x, y) = (x - self.at.0, y - self.at.1);
        (x * c + y * s, y * c - x * s)
    }
    /// A direction of this thing in the room.
    pub fn outward(&self, x: f64, y: f64) -> (f64, f64) {
        let (s, c) = self.turn.sin_cos();
        (x * c - y * s, x * s + y * c)
    }
    pub fn pose(&self) -> Pose {
        Pose { at: v3(self.at.0, self.at.1, 0.), turn: Quat::about(V3::UP, self.turn) }
    }
    pub fn height(&self) -> f64 {
        match self.form {
            Form::Box(.., h) | Form::Post(_, h) | Form::Ramp(.., h) => h,
        }
    }
    /// The height of its top above a point, if it is there.
    pub fn top(&self, x: f64, y: f64) -> Option<f64> {
        let (u, v) = self.inward(x, y);
        match self.form {
            Form::Box(a, b, h) => (u.abs() <= a && v.abs() <= b).then_some(h),
            Form::Post(r, h) => (u.hypot(v) <= r).then_some(h),
            Form::Ramp(a, b, h) => (u.abs() <= a && v.abs() <= b).then(|| h * (u + a) / (2. * a)),
        }
    }

    /// How deep a point is inside its outline, and the way out.
    pub fn depth(&self, x: f64, y: f64) -> Option<(f64, (f64, f64))> {
        let (u, v) = self.inward(x, y);
        match self.form {
            Form::Post(r, _) => {
                let away = u.hypot(v);
                let way = if away > 1e-9 { (u / away, v / away) } else { (1., 0.) };
                (away < r).then(|| (r - away, self.outward(way.0, way.1)))
            }
            Form::Box(a, b, _) | Form::Ramp(a, b, _) => {
                let (dx, dy) = (a - u.abs(), b - v.abs());
                if dx <= 0. || dy <= 0. {
                    return None;
                }
                Some(if dx < dy { (dx, self.outward(u.signum(), 0.)) } else { (dy, self.outward(0., v.signum())) })
            }
        }
    }

    /// Corners of its outline. A post has none.
    pub fn corners(&self) -> Vec<(f64, f64)> {
        match self.form {
            Form::Post(..) => Vec::new(),
            Form::Box(a, b, _) | Form::Ramp(a, b, _) => [(-a, -b), (a, -b), (a, b), (-a, b)].map(|(u, v)| {
                let (x, y) = self.outward(u, v);
                (x + self.at.0, y + self.at.1)
            }).to_vec(),
        }
    }

    /// Where a ray enters it: the distance and the surface there.
    pub fn hit(&self, from: V3, way: V3) -> Option<(f64, V3)> {
        let (x, y) = self.inward(from.x, from.y);
        let (s, c) = self.turn.sin_cos();
        let (o, d) = (v3(x, y, from.z), v3(way.x * c + way.y * s, way.y * c - way.x * s, way.z));
        // It is the space behind some planes: a normal, and how far it is from the middle.
        let slab = |planes: &[(V3, f64)], mut near: f64, mut far: f64, mut normal: V3| {
            for (n, at) in planes {
                let (speed, gap) = (n.dot(d), at - n.dot(o));
                if speed.abs() < 1e-12 {
                    if gap < 0. {
                        return None;
                    }
                } else if speed < 0. {
                    if gap / speed > near {
                        (near, normal) = (gap / speed, *n);
                    }
                } else {
                    far = far.min(gap / speed);
                }
            }
            (near < far && near > 0.).then_some((near, normal))
        };
        let (near, normal) = match self.form {
            Form::Box(a, b, h) => slab(&[(v3(1., 0., 0.), a), (v3(-1., 0., 0.), a), (v3(0., 1., 0.), b), (v3(0., -1., 0.), b), (V3::UP, h), (-V3::UP, 0.)], 0., f64::MAX, V3::UP),
            Form::Ramp(a, b, h) => {
                let up = v3(-h, 0., 2. * a).unit();
                slab(&[(v3(1., 0., 0.), a), (v3(0., 1., 0.), b), (v3(0., -1., 0.), b), (up, up.dot(v3(-a, 0., 0.))), (-V3::UP, 0.)], 0., f64::MAX, V3::UP)
            }
            Form::Post(r, h) => {
                let (aa, bb, cc) = (d.x * d.x + d.y * d.y, o.x * d.x + o.y * d.y, o.x * o.x + o.y * o.y - r * r);
                let (near, far) = if aa < 1e-12 {
                    if cc > 0. {
                        return None;
                    }
                    (0., f64::MAX)
                } else {
                    let q = bb * bb - aa * cc;
                    if q <= 0. {
                        return None;
                    }
                    ((-bb - q.sqrt()) / aa, (-bb + q.sqrt()) / aa)
                };
                let side = o + d * near;
                slab(&[(V3::UP, h), (-V3::UP, 0.)], near.max(0.), far, v3(side.x, side.y, 0.).unit())
            }
        }?;
        let (nx, ny) = self.outward(normal.x, normal.y);
        Some((near, v3(nx, ny, normal.z)))
    }
}

impl Tape {
    /// How far a point is from its middle line.
    pub fn away(&self, x: f64, y: f64) -> f64 {
        self.points.windows(2).map(|w| {
            let ((ax, ay), (bx, by)) = (w[0], w[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let along = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0., 1.);
            (x - ax - along * dx).hypot(y - ay - along * dy)
        }).fold(f64::MAX, f64::min)
    }
}

impl Room {
    pub fn new(s: &Scene) -> Self {
        let (w, d) = (s.floor.width * MM, s.floor.depth * MM);
        let share = |percent: f64| (percent / 100.).clamp(0., 1.);
        let mut room = Room { size: (w, d), reflection: share(s.floor.reflection), ..Room::default() };
        let long = |mm: f64| (mm * MM).abs().max(1e-3);
        if s.floor.wall > 0. {
            let h = long(s.floor.wall);
            let e = EDGE / 2.;
            for (x, y, a, b) in [(w / 2., -e, w / 2. + EDGE, e), (w / 2., d + e, w / 2. + EDGE, e), (-e, d / 2., e, d / 2.), (w + e, d / 2., e, d / 2.)] {
                room.solids.push(Solid { id: 0, form: Form::Box(a, b, h), at: (x, y), turn: 0., reflection: 0.85 });
            }
        }
        for t in &s.things {
            let (at, turn) = ((t.at[0] * MM, t.at[1] * MM), t.turn.to_radians());
            let (form, reflection) = match &t.shape {
                Shape::Box { length, width, height, reflection } => (Form::Box(long(*length) / 2., long(*width) / 2., long(*height)), *reflection),
                Shape::Ramp { length, width, height, reflection } => (Form::Ramp(long(*length) / 2., long(*width) / 2., long(*height)), *reflection),
                Shape::Post { diameter, height, reflection } => (Form::Post(long(*diameter) / 2., long(*height)), *reflection),
                Shape::Lamp { height, light } => {
                    room.lamps.push(Lamp { at: v3(at.0, at.1, long(*height)), light: share(*light) });
                    continue;
                }
                Shape::Line { points, width, closed, reflection } => {
                    let (s, c) = turn.sin_cos();
                    let mut points: Vec<_> = points.iter().map(|p| (p[0] * MM, p[1] * MM)).map(|(x, y)| (at.0 + x * c - y * s, at.1 + x * s + y * c)).collect();
                    if *closed && points.len() > 2 {
                        points.push(points[0]);
                    }
                    room.tapes.push(Tape { id: t.id, points, half: long(*width) / 2., reflection: share(*reflection) });
                    continue;
                }
            };
            room.solids.push(Solid { id: t.id, form, at, turn, reflection: share(reflection) });
        }
        room
    }

    /// Height of the ground under a wheel: the floor, or a ramp that is there. Things with
    /// flat tops are ground only for a wheel that is up there already.
    pub fn ground(&self, x: f64, y: f64, wheel: f64) -> f64 {
        self.solids.iter().filter_map(|s| s.top(x, y)).filter(|top| *top <= wheel + STEP).fold(0., f64::max)
    }

    /// The share of light that comes back from the ground at a point, from a spot of this size.
    pub fn shade(&self, x: f64, y: f64, spot: f64) -> f64 {
        let mut shade = self.reflection;
        for t in &self.tapes {
            let covered = ((t.half - t.away(x, y)) / spot + 0.5).clamp(0., (2. * t.half / spot).min(1.));
            shade += (t.reflection - shade) * covered;
        }
        shade
    }

    /// The first solid that a ray meets: which thing it is, or 0 for the wall, and how far.
    pub fn first(&self, from: V3, way: V3, most: f64) -> Option<(u32, f64)> {
        self.solids.iter().filter_map(|s| s.hit(from, way).map(|h| (s.id, h.0))).filter(|h| h.1 < most).min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// What a ray meets first, within a distance. `way` has length 1.
    pub fn look(&self, from: V3, way: V3, most: f64) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        let mut nearer = |away: f64, normal, reflection| {
            if away < best.map_or(most, |b| b.away) {
                best = Some(Hit { away, normal, reflection });
            }
        };
        if way.z < -1e-9 && from.z > 0. {
            let away = from.z / -way.z;
            let p = from + way * away;
            if (0. ..=self.size.0).contains(&p.x) && (0. ..=self.size.1).contains(&p.y) {
                nearer(away, V3::UP, self.shade(p.x, p.y, 0.001));
            }
        }
        for s in &self.solids {
            if let Some((away, normal)) = s.hit(from, way) {
                nearer(away, normal, s.reflection);
            }
        }
        best
    }
}

/// The highest edge that a wheel climbs without help.
pub const STEP: f64 = 0.008;
