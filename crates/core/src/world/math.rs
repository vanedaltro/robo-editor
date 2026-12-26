//! Points and rotations in space.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

pub const fn v3(x: f64, y: f64, z: f64) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub const UP: V3 = v3(0., 0., 1.);

    pub fn dot(self, o: V3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: V3) -> V3 {
        v3(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }
    /// With length 1, or `x` if it has none.
    pub fn unit(self) -> V3 {
        let l = self.length();
        if l > 1e-12 { self * (1. / l) } else { v3(1., 0., 0.) }
    }
}
impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f64> for V3 {
    type Output = V3;
    fn mul(self, k: f64) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
}
impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        self * -1.
    }
}

/// A rotation. The scalar comes first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Quat {
    pub const NONE: Quat = Quat { w: 1., x: 0., y: 0., z: 0. };

    /// Counter-clockwise by radians, seen against the axis.
    pub fn about(axis: V3, by: f64) -> Self {
        let (s, w) = (by / 2.).sin_cos();
        let a = axis.unit() * s;
        Quat { w, x: a.x, y: a.y, z: a.z }
    }

    /// Turned by `heading` to the left, then with its nose up by `pitch`, then leaning to the
    /// right by `roll`.
    pub fn facing(heading: f64, pitch: f64, roll: f64) -> Self {
        // About y, which points left, the nose goes down.
        Quat::about(V3::UP, heading).then(Quat::about(v3(0., 1., 0.), -pitch)).then(Quat::about(v3(1., 0., 0.), roll))
    }

    /// First this one, then `o` in the axes that have turned with it.
    pub fn then(self, o: Quat) -> Quat {
        Quat {
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
        }
    }

    pub fn turn(self, v: V3) -> V3 {
        let q = v3(self.x, self.y, self.z);
        let t = q.cross(v) * 2.;
        v + t * self.w + q.cross(t)
    }
}

/// Where something is, and how it is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub at: V3,
    pub turn: Quat,
}

impl Default for Pose {
    fn default() -> Self {
        Pose { at: V3::default(), turn: Quat::NONE }
    }
}

impl Pose {
    /// A point of the body, in the room.
    pub fn point(&self, p: V3) -> V3 {
        self.at + self.turn.turn(p)
    }
    /// A pose on the body, in the room.
    pub fn then(&self, o: &Pose) -> Pose {
        Pose { at: self.point(o.at), turn: self.turn.then(o.turn) }
    }
}
