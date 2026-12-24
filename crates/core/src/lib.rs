//! Everything Solder knows about ESP32 boards, projects and serial links.
//!
//! This crate has no GUI dependency, so all of it can be tested headlessly.

pub mod api;
pub mod board;
pub mod check;
pub mod circuit;
pub mod diagnostics;
pub mod engine;
pub mod pins;
pub mod project;
pub mod serial;
pub mod sim;
pub mod solve;
pub mod source;
pub mod telemetry;
pub mod toolchain;
pub mod tune;
