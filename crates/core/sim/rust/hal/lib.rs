//! Solder's stand-in for esp-hal 1.x: the same names and signatures for the
//! drivers it covers, played by `solder-runtime` on a computer.
//!
//! What is missing here does not compile, so no program half works. Everything
//! behind esp-hal's `unstable` feature needs that feature here too.
#![allow(clippy::new_without_default)]

#[cfg(not(any(feature = "esp32", feature = "esp32c3", feature = "esp32s3")))]
compile_error!("The simulator knows the ESP32, ESP32-S3 and ESP32-C3. Enable one of the features esp32, esp32s3 or esp32c3 of esp-hal in Cargo.toml.");
#[cfg(feature = "defmt")]
compile_error!("The simulator cannot show defmt messages. Use esp_println::println! or the log crate instead.");

/// `with_name` setters and `name` getters, as esp-hal gives its configurations.
macro_rules! accessors {
    ($type:ident { $($(#[$meta:meta])* $with:ident $get:ident: $t:ty,)* }) => {
        impl $type {
            $(
                $(#[$meta])*
                #[must_use]
                pub fn $with(mut self, $get: $t) -> Self {
                    self.$get = $get;
                    self
                }
                $(#[$meta])*
                pub fn $get(&self) -> $t {
                    self.$get
                }
            )*
        }
    };
}

pub mod clock;
#[cfg(feature = "unstable")]
pub mod delay;
pub mod gpio;
#[cfg(feature = "unstable")]
pub mod interrupt;
pub mod peripherals;
pub mod rng;
pub mod system;
pub mod time;
pub mod uart;

#[cfg(feature = "unstable")]
pub mod analog;
#[cfg(feature = "unstable")]
pub mod ledc;
#[cfg(feature = "unstable")]
pub mod rom {
    pub fn ets_delay_us(us: u32) {
        solder_runtime::delay_micros(us.into());
    }
}
#[cfg(all(feature = "unstable", not(feature = "esp32")))]
pub mod usb;

#[cfg(feature = "unstable")]
pub use esp_hal_procmacros::handler;
pub use esp_hal_procmacros::{main, ram};

mod private {
    pub trait Sealed {}
}

pub trait DriverMode: private::Sealed {}

/// Marks drivers that wait. The simulator has no async drivers.
#[derive(Debug)]
#[non_exhaustive]
pub struct Blocking;
impl private::Sealed for Blocking {}
impl DriverMode for Blocking {}

#[doc(hidden)]
pub mod __simulator {
    pub use solder_runtime::start;
}

/// The clock speed is accepted, but programs run at the speed of the computer.
#[non_exhaustive]
#[derive(Default, Clone, Copy)]
pub struct Config {
    cpu_clock: clock::CpuClock,
}
accessors!(Config { with_cpu_clock cpu_clock: clock::CpuClock, });

#[track_caller]
pub fn init(_config: Config) -> peripherals::Peripherals {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TAKEN: AtomicBool = AtomicBool::new(false);
    assert!(!TAKEN.swap(true, Ordering::SeqCst), "init called more than once!");
    // SAFETY: only the first call gets here.
    unsafe { peripherals::Peripherals::steal() }
}
