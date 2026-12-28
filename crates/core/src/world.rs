//! The surroundings of a robot: a floor with walls and lines, and the robot itself with its
//! wheels and sensors. Motors of the circuit move it, and its sensors see where it is.
//!
//! `scene` is the file, `mechanics` what moves the robot, `sense` what its sensors notice,
//! `place` ties these to an engine, and `draw` makes pictures. All of them share the
//! conventions of rustscape's mechanisms: SI units, x forward, y to the left, z up, and
//! rotations as unit quaternions with the scalar first. Only the file has millimetres and
//! degrees, because people type them.

pub mod check;
pub mod draw;
pub mod edit;
pub mod eye;
pub mod jpeg;
pub mod math;
pub mod mechanics;
pub mod place;
pub mod scene;
pub mod sense;
pub mod shapes;
pub mod story;
pub mod twin;
#[cfg(test)]
mod tests;

pub use place::{Placed, Ray, World};
pub use scene::{Mount, Robot, Scene, Shape, Thing, Wheel};
