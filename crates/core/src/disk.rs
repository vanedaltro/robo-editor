//! The files of a project: `std::fs`, or in a browser a tree in memory that has
//! the same names and lasts until the page is closed.

#[cfg(any(target_family = "wasm", test))]
mod memory;

#[cfg(not(target_family = "wasm"))]
pub use native::*;
#[cfg(target_family = "wasm")]
pub use memory::*;

#[cfg(not(target_family = "wasm"))]
mod native {
    pub use std::fs::*;
    use std::path::Path;

    // `Path::is_file` and `Path::is_dir` always look at the real disk.
    pub fn is_file(path: impl AsRef<Path>) -> bool {
        path.as_ref().is_file()
    }
    pub fn is_dir(path: impl AsRef<Path>) -> bool {
        path.as_ref().is_dir()
    }
}
