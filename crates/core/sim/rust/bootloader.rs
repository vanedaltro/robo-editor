//! Solder's stand-in for esp-bootloader-esp-idf. No boot loader checks a
//! simulated program, so the description it wants is left out.
#[macro_export]
macro_rules! esp_app_desc {
    ($($arg:expr),* $(,)?) => {};
}
