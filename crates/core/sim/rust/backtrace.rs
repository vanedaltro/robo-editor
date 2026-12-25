//! Solder's stand-in for esp-backtrace. The panic handler is in
//! `solder-runtime`, which also names the file and line.
#[cfg(feature = "defmt")]
compile_error!("The simulator cannot show defmt messages. Use the println feature of esp-backtrace instead.");
