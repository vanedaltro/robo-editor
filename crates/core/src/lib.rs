//! Everything Solder knows about ESP32 boards, projects and serial links.
//!
//! This crate has no GUI dependency, so all of it can be tested headlessly.

// Code for ports, builds and other programs compiles for a browser too, but nothing calls it there.
#![cfg_attr(target_family = "wasm", allow(dead_code))]

pub mod agent;
pub mod analog;
pub mod api;
#[cfg(feature = "assistant")]
pub mod assistant;
pub mod beside;
pub mod blocks;
pub mod board;
pub mod bus;
pub mod call;
pub mod capture;
pub mod check;
pub mod circuit;
pub mod clock;
pub mod debug;
pub mod diagnostics;
pub mod disk;
#[cfg(feature = "assistant")]
pub mod door;
pub mod edit;
pub mod engine;
pub mod find;
mod font;
pub mod generator;
pub mod i2c;
pub mod identify;
pub mod index;
pub(crate) mod libraries;
pub mod lcd;
pub mod live;
pub mod logic;
pub mod lsp;
pub mod machine;
pub mod mcp;
pub mod mishap;
pub mod motor;
pub mod own;
pub mod pins;
pub mod power;
pub mod probe;
pub mod project;
pub mod reality;
pub mod recent;
pub mod robot;
mod rustsim;
pub mod shopping;
pub mod scope;
pub mod serial;
pub mod schematic;
pub mod setup;
pub mod sim;
pub mod sketch;
pub mod solve;
pub mod source;
pub mod spi;
pub mod spice;
mod stepper;
pub mod strip;
pub mod syntax;
pub mod telemetry;
pub mod toolchain;
pub mod rewind;
pub mod trial;
pub mod tune;
pub mod versions;
pub mod wiring;
pub mod world;
#[cfg(target_family = "wasm")]
mod web;
