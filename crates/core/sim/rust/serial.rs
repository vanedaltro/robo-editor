//! Exercises what the dimmer does not: UART, logging, a restart, fading PWM and generic drivers.
//! The same file compiles with the real esp-hal.
#![no_std]
#![no_main]

use core::fmt::Write as _;
use embedded_hal::delay::DelayNs;
use embedded_hal::digital::StatefulOutputPin;
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::ledc::channel::{self, ChannelIFace};
use esp_hal::ledc::timer::{self, TimerIFace};
use esp_hal::ledc::{Ledc, LowSpeed};
use esp_hal::time::{Instant, Rate};
use esp_hal::uart::{Config, Uart};
use esp_hal::{delay::Delay, gpio, main};

esp_bootloader_esp_idf::esp_app_desc!();

/// As a driver crate would take its pins.
fn pulse(pin: &mut impl StatefulOutputPin, delay: &mut impl DelayNs) -> bool {
    pin.set_high().unwrap();
    delay.delay_ms(20);
    let high = pin.is_set_high().unwrap();
    pin.set_low().unwrap();
    high
}

#[main]
fn main() -> ! {
    let p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("started");
    log::debug!("too detailed");

    let ledc = Ledc::new(p.LEDC);
    let mut clock = ledc.timer::<LowSpeed>(timer::Number::Timer1);
    let mut set = |hz| {
        clock.configure(timer::config::Config {
            duty: timer::config::Duty::Duty13Bit,
            clock_source: timer::LSClockSource::APBClk,
            frequency: Rate::from_hz(hz),
        })
    };
    log::info!("too fast: {:?}", set(40_000_000));
    set(1000).unwrap();
    let mut led = ledc.channel(channel::Number::Channel1, p.GPIO4);
    let config = channel::config::Config { timer: &clock, duty_pct: 0, drive_mode: gpio::DriveMode::PushPull };
    led.configure(config).unwrap();
    led.start_duty_fade(0, 100, 300).unwrap();
    let begun = Instant::now();
    while led.is_duty_fade_running() {}
    log::info!("faded:{}", begun.elapsed().as_millis());

    let mut pin = gpio::Output::new(p.GPIO5, gpio::Level::Low, gpio::OutputConfig::default());
    log::info!("pulse: {}", pulse(&mut pin, &mut Delay::new()));

    let mut uart = Uart::new(p.UART0, Config::default()).unwrap();
    writeln!(uart, "ready").unwrap();
    let mut buffer = [0u8; 16];
    loop {
        let n = uart.read(&mut buffer).unwrap();
        for &b in &buffer[..n] {
            match b {
                b'r' => esp_hal::system::software_reset(),
                b'\n' => writeln!(uart, "!").unwrap(),
                _ => _ = uart.write(&[b.to_ascii_uppercase()]).unwrap(),
            }
        }
    }
}
