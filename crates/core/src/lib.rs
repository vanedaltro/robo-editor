//! Everything Solder knows about ESP32 boards, projects and serial links.
//!
//! This crate has no GUI dependency, so all of it can be tested headlessly.

pub mod agent;
pub mod api;
#[cfg(feature = "assistant")]
pub mod assistant;
pub mod board;
pub mod capture;
pub mod check;
pub mod circuit;
pub mod debug;
pub mod diagnostics;
#[cfg(feature = "assistant")]
pub mod door;
pub mod edit;
pub mod engine;
pub mod i2c;
pub mod identify;
pub mod live;
pub mod lsp;
pub mod mcp;
pub mod pins;
pub mod probe;
pub mod project;
mod rustsim;
pub mod scope;
pub mod serial;
pub mod setup;
pub mod sim;
pub mod solve;
pub mod source;
pub mod telemetry;
pub mod toolchain;
pub mod tune;
