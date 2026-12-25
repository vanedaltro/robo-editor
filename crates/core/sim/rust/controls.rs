//! A dimmer for the tests: a knob and typed lines set an LED, a button counts.
//! The same file compiles with the real esp-hal for the ESP32-C3.
#![no_std]
#![no_main]

use core::cell::{Cell, RefCell};
use critical_section::Mutex;
use esp_backtrace as _;
use esp_hal::analog::adc::{Adc, AdcCalBasic, AdcConfig, Attenuation};
use esp_hal::gpio::{DriveMode, Event, Flex, Input, InputConfig, Io, Level, Output, OutputConfig, Pull};
use esp_hal::ledc::channel::{self, ChannelIFace};
use esp_hal::ledc::timer::{self, TimerIFace};
use esp_hal::ledc::{LSGlobalClkSource, Ledc, LowSpeed};
use esp_hal::peripherals::ADC1;
use esp_hal::time::{Duration, Instant, Rate};
use esp_hal::usb::usb_serial_jtag::{Config as UsbConfig, UsbSerialJtag};
use esp_hal::{delay::Delay, handler, main, ram};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

static BUTTON: Mutex<RefCell<Option<Input>>> = Mutex::new(RefCell::new(None));
static PRESSES: Mutex<Cell<u32>> = Mutex::new(Cell::new(0));

#[handler]
#[ram]
fn on_gpio() {
    critical_section::with(|cs| {
        if let Some(button) = BUTTON.borrow_ref_mut(cs).as_mut()
            && button.is_interrupt_set()
        {
            button.clear_interrupt();
            let presses = PRESSES.borrow(cs);
            presses.set(presses.get() + 1);
        }
    });
}

#[main]
fn main() -> ! {
    let p = esp_hal::init(esp_hal::Config::default());
    let mut io = Io::new(p.IO_MUX);
    io.set_interrupt_handler(on_gpio);
    let mut button = Input::new(p.GPIO7, InputConfig::default().with_pull(Pull::Up));
    critical_section::with(|cs| {
        button.listen(Event::FallingEdge);
        BUTTON.borrow_ref_mut(cs).replace(button);
    });

    let mut ledc = Ledc::new(p.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut slow = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    slow.configure(timer::config::Config {
        duty: timer::config::Duty::Duty10Bit,
        clock_source: timer::LSClockSource::APBClk,
        frequency: Rate::from_khz(5),
    })
    .unwrap();
    let mut led = ledc.channel(channel::Number::Channel0, p.GPIO10);
    led.configure(channel::config::Config { timer: &slow, duty_pct: 0, drive_mode: DriveMode::PushPull }).unwrap();

    let mut config = AdcConfig::new();
    let mut knob = config.enable_pin_with_cal::<_, AdcCalBasic<ADC1>>(p.GPIO0, Attenuation::_11dB).unwrap();
    let mut adc = Adc::new(p.ADC1, config).unwrap();

    let mut usb = UsbSerialJtag::new(p.USB_DEVICE, p.GPIO19, p.GPIO18, UsbConfig::default()).unwrap();
    let mut wire = Flex::new(p.GPIO3);
    wire.set_input_enable(true);
    let mut idle = Output::new(p.GPIO4, Level::High, OutputConfig::default());
    idle.toggle();

    let (mut line, mut length, mut scale) = ([0u8; 32], 0, 100);
    let mut next = Instant::now();
    loop {
        let mut byte = [0u8];
        while usb.read_buffered(&mut byte) == Ok(1) {
            if byte[0] == b'\n' {
                let text = core::str::from_utf8(&line[..length]).unwrap_or("");
                if let Some(value) = text.strip_prefix("scale=") {
                    scale = value.trim().parse().expect("a number after scale=");
                }
                length = 0;
            } else if length < line.len() {
                line[length] = byte[0];
                length += 1;
            }
        }
        if Instant::now() >= next {
            next += Duration::from_millis(50);
            let raw = nb::block!(adc.read_oneshot(&mut knob)).unwrap() as u32;
            let duty = raw * 100 / 4095 * scale / 100;
            led.set_duty(duty.min(100) as u8).unwrap();
            let presses = critical_section::with(|cs| PRESSES.borrow(cs).get());
            println!("raw:{raw},duty:{duty},presses:{presses},idle:{}", idle.is_set_high() as u8);
        }
        Delay::new().delay_micros(500);
    }
}
