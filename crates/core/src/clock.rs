//! `std::time::Instant`, which in a browser panics, so there the page's clock takes its place.

#[cfg(not(target_family = "wasm"))]
pub use std::time::Instant;
#[cfg(target_family = "wasm")]
pub use web_time::Instant;
