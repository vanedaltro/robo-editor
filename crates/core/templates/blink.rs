//! Blinks an LED using esp-hal, without an operating system.
//!
//! Wiring: GPIO{{led}} -> 220 ohm resistor -> LED -> GND
#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    gpio::{Level, Output, OutputConfig},
    main,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut led = Output::new(peripherals.GPIO{{led}}, Level::Low, OutputConfig::default());
    let delay = Delay::new();

    let mut count = 0u32;
    loop {
        led.toggle();
        count += 1;
        println!("blinks:{count}");
        delay.delay_millis(500);
    }
}
