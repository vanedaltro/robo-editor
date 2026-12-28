//! Chip capabilities and board pinouts.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Esp32,
    Esp32S3,
    Esp32C3,
}

impl Chip {
    pub fn name(self) -> &'static str {
        match self {
            Chip::Esp32 => "ESP32",
            Chip::Esp32S3 => "ESP32-S3",
            Chip::Esp32C3 => "ESP32-C3",
        }
    }

    /// The identifier used by espflash, esp-hal features and `idf.py set-target`.
    pub fn slug(self) -> &'static str {
        match self {
            Chip::Esp32 => "esp32",
            Chip::Esp32S3 => "esp32s3",
            Chip::Esp32C3 => "esp32c3",
        }
    }

    pub fn rust_target(self) -> &'static str {
        match self {
            Chip::Esp32 => "xtensa-esp32-none-elf",
            Chip::Esp32S3 => "xtensa-esp32s3-none-elf",
            Chip::Esp32C3 => "riscv32imc-unknown-none-elf",
        }
    }

    /// Xtensa chips need the Espressif Rust fork (installed by `espup`).
    pub fn is_xtensa(self) -> bool {
        !matches!(self, Chip::Esp32C3)
    }

    pub fn has_gpio(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => matches!(gpio, 0..=19 | 21..=23 | 25..=27 | 32..=39),
            Chip::Esp32S3 => matches!(gpio, 0..=21 | 26..=48),
            Chip::Esp32C3 => gpio <= 21,
        }
    }

    pub fn input_only(self, gpio: u8) -> bool {
        self == Chip::Esp32 && (34..=39).contains(&gpio)
    }

    /// Pins wired to the module's own SPI flash.
    pub fn flash(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => (6..=11).contains(&gpio),
            Chip::Esp32S3 => (26..=32).contains(&gpio),
            Chip::Esp32C3 => (11..=17).contains(&gpio),
        }
    }

    /// (ADC unit, channel)
    pub fn adc(self, gpio: u8) -> Option<(u8, u8)> {
        match self {
            Chip::Esp32 => Some(match gpio {
                36..=39 => (1, gpio - 36),
                32 => (1, 4),
                33 => (1, 5),
                34 => (1, 6),
                35 => (1, 7),
                4 => (2, 0),
                0 => (2, 1),
                2 => (2, 2),
                15 => (2, 3),
                13 => (2, 4),
                12 => (2, 5),
                14 => (2, 6),
                27 => (2, 7),
                25 => (2, 8),
                26 => (2, 9),
                _ => return None,
            }),
            Chip::Esp32S3 => match gpio {
                1..=10 => Some((1, gpio - 1)),
                11..=20 => Some((2, gpio - 11)),
                _ => None,
            },
            Chip::Esp32C3 => match gpio {
                0..=4 => Some((1, gpio)),
                5 => Some((2, 0)),
                _ => None,
            },
        }
    }

    pub fn dac(self, gpio: u8) -> bool {
        self == Chip::Esp32 && matches!(gpio, 25 | 26)
    }

    pub fn touch(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => matches!(gpio, 0 | 2 | 4 | 12..=15 | 27 | 32 | 33),
            Chip::Esp32S3 => (1..=14).contains(&gpio),
            Chip::Esp32C3 => false,
        }
    }

    /// Why a strapping pin matters, or `None` if `gpio` is not one.
    pub fn strapping(self, gpio: u8) -> Option<&'static str> {
        match (self, gpio) {
            (Chip::Esp32, 0) => Some("held low at reset it enters the bootloader instead of your sketch"),
            (Chip::Esp32, 2) => Some("must be low or floating for uploads to work"),
            (Chip::Esp32, 5) => Some("sampled at reset (SDIO timing) and pulses during boot"),
            (Chip::Esp32, 12) => Some("pulled high at reset it selects 1.8 V flash and the board will not boot"),
            (Chip::Esp32, 15) => Some("pulled low at reset it silences the boot log, and it pulses during boot"),
            (Chip::Esp32S3, 0) => Some("held low at reset it enters the bootloader instead of your sketch"),
            (Chip::Esp32S3, 3) => Some("selects the JTAG source at reset"),
            (Chip::Esp32S3, 45) => Some("selects the flash voltage at reset; pulled high the board may not boot"),
            (Chip::Esp32S3, 46) => Some("must be low or floating for uploads to work"),
            (Chip::Esp32C3, 2) => Some("must be high at reset for the board to boot reliably"),
            (Chip::Esp32C3, 8) => Some("must be high at reset for uploads to work"),
            (Chip::Esp32C3, 9) => Some("held low at reset it enters the bootloader instead of your sketch"),
            _ => None,
        }
    }

    /// (TX, RX) of the UART that carries the boot log and usually `Serial`.
    pub fn uart0(self) -> (u8, u8) {
        match self {
            Chip::Esp32 => (1, 3),
            Chip::Esp32S3 => (43, 44),
            Chip::Esp32C3 => (21, 20),
        }
    }

    /// Native USB (D-, D+).
    pub fn usb(self) -> Option<(u8, u8)> {
        match self {
            Chip::Esp32 => None,
            Chip::Esp32S3 => Some((19, 20)),
            Chip::Esp32C3 => Some((18, 19)),
        }
    }

    /// Short capability labels, most useful first.
    pub fn capabilities(self, gpio: u8) -> Vec<String> {
        let mut caps = Vec::new();
        if self.flash(gpio) {
            return vec!["Flash".into()];
        }
        if let Some((unit, ch)) = self.adc(gpio) {
            caps.push(format!("ADC{unit}_{ch}"));
        }
        if self.dac(gpio) {
            caps.push("DAC".into());
        }
        if self.touch(gpio) {
            caps.push("Touch".into());
        }
        if self.input_only(gpio) {
            caps.push("Input only".into());
        } else {
            caps.push("PWM".into());
        }
        let (tx, rx) = self.uart0();
        if gpio == tx {
            caps.push("UART0 TX".into());
        }
        if gpio == rx {
            caps.push("UART0 RX".into());
        }
        if let Some((dm, dp)) = self.usb() {
            if gpio == dm {
                caps.push("USB D-".into());
            }
            if gpio == dp {
                caps.push("USB D+".into());
            }
        }
        if self.strapping(gpio).is_some() {
            caps.push("Strapping".into());
        }
        caps
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pad {
    Io(u8),
    V3,
    V5,
    Gnd,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Led {
    None,
    Plain { gpio: u8, active_low: bool },
    /// An addressable (WS2812) LED: `digitalWrite` with a plain pin is not enough.
    Rgb(u8),
}

/// Pins that templates use, chosen to be free of boot-time surprises.
#[derive(Clone, Copy, Debug)]
pub struct Suggested {
    pub pwm: u8,
    pub dir_a: u8,
    pub dir_b: u8,
    pub enc_a: u8,
    pub enc_b: u8,
    pub servo: u8,
    pub analog: u8,
    pub trig: u8,
    pub echo: u8,
    pub led: u8,
    pub sda: u8,
    pub scl: u8,
}

#[derive(Debug)]
pub struct Board {
    pub id: &'static str,
    pub name: &'static str,
    pub chip: Chip,
    pub pio: &'static str,
    /// Fully qualified board name for arduino-cli.
    pub fqbn: &'static str,
    /// `Serial` only reaches the USB port when CDC is enabled at boot.
    pub needs_cdc_flags: bool,
    pub usb_on_top: bool,
    /// Header pads, top to bottom.
    pub left: &'static [Pad],
    pub right: &'static [Pad],
    pub led: Led,
    pub suggested: Suggested,
    pub blurb: &'static str,
}

impl Board {
    /// The pins of `Wire.begin()` without arguments (SDA, SCL), as the Arduino core sets them.
    pub fn default_i2c(&self) -> (u8, u8) {
        match self.chip {
            Chip::Esp32 => (21, 22),
            Chip::Esp32S3 if self.id == "xiao-esp32s3" => (5, 6),
            Chip::Esp32S3 | Chip::Esp32C3 => (8, 9),
        }
    }

    /// The pins of `SPI.begin()` without arguments (SCK, MISO, MOSI, SS).
    pub fn default_spi(&self) -> [u8; 4] {
        match self.chip {
            Chip::Esp32 => [18, 19, 23, 5],
            Chip::Esp32S3 if self.id == "xiao-esp32s3" => [7, 8, 9, 44],
            Chip::Esp32S3 => [12, 13, 11, 10],
            Chip::Esp32C3 => [4, 5, 6, 7],
        }
    }

    /// Megabytes of flash that a build for this board expects, as PlatformIO has it.
    pub fn flash_mb(&self) -> u32 {
        if self.chip == Chip::Esp32S3 { 8 } else { 4 }
    }

    /// A camera is part of the board, and takes most of its pins.
    pub fn has_camera(&self) -> bool {
        self.id == "esp32-cam"
    }

    pub fn has_pad(&self, gpio: u8) -> bool {
        self.left.iter().chain(self.right).any(|p| *p == Pad::Io(gpio))
    }
}

use Pad::*;

const ESP32_SUGGESTED: Suggested = Suggested {
    pwm: 25, dir_a: 26, dir_b: 27, enc_a: 32, enc_b: 33,
    servo: 13, analog: 34, trig: 18, echo: 19, led: 4, sda: 21, scl: 22,
};
const C3_SUGGESTED: Suggested = Suggested {
    pwm: 4, dir_a: 5, dir_b: 6, enc_a: 7, enc_b: 10,
    servo: 3, analog: 0, trig: 1, echo: 7, led: 10, sda: 5, scl: 6,
};

pub static BOARDS: &[Board] = &[
    Board {
        id: "esp32-devkit-v1",
        name: "ESP32 DevKit V1 (30-pin)",
        chip: Chip::Esp32,
        pio: "esp32doit-devkit-v1",
        fqbn: "esp32:esp32:esp32doit-devkit-v1",
        needs_cdc_flags: false,
        usb_on_top: false,
        left: &[
            Reset, Io(36), Io(39), Io(34), Io(35), Io(32), Io(33), Io(25), Io(26), Io(27),
            Io(14), Io(12), Io(13), Gnd, V5,
        ],
        right: &[
            Io(23), Io(22), Io(1), Io(3), Io(21), Io(19), Io(18), Io(5), Io(17), Io(16),
            Io(4), Io(2), Io(15), Gnd, V3,
        ],
        led: Led::Plain { gpio: 2, active_low: false },
        suggested: ESP32_SUGGESTED,
        blurb: "The classic. Dual core, WiFi and Bluetooth, plenty of pins.",
    },
    Board {
        id: "esp32-devkitc-v4",
        name: "ESP32 DevKitC V4 (38-pin)",
        chip: Chip::Esp32,
        pio: "esp32dev",
        fqbn: "esp32:esp32:esp32",
        needs_cdc_flags: false,
        usb_on_top: false,
        left: &[
            V3, Reset, Io(36), Io(39), Io(34), Io(35), Io(32), Io(33), Io(25), Io(26),
            Io(27), Io(14), Io(12), Gnd, Io(13), Io(9), Io(10), Io(11), V5,
        ],
        right: &[
            Gnd, Io(23), Io(22), Io(1), Io(3), Io(21), Gnd, Io(19), Io(18), Io(5),
            Io(17), Io(16), Io(4), Io(0), Io(2), Io(15), Io(8), Io(7), Io(6),
        ],
        led: Led::None,
        suggested: ESP32_SUGGESTED,
        blurb: "Espressif's reference board. Exposes the flash pins, so mind GPIO 6-11.",
    },
    Board {
        id: "esp32-cam",
        name: "ESP32-CAM (AI Thinker)",
        chip: Chip::Esp32,
        pio: "esp32cam",
        fqbn: "esp32:esp32:esp32cam",
        needs_cdc_flags: false,
        usb_on_top: false,
        left: &[V5, Gnd, Io(12), Io(13), Io(15), Io(14), Io(2), Io(4)],
        right: &[V3, Io(16), Io(0), Gnd, V3, Io(3), Io(1), Gnd],
        led: Led::Plain { gpio: 33, active_low: true },
        // Only 13 and 14 are free of surprises: the others matter at the start, are taken by the
        // flash light or belong to the memory for pictures.
        suggested: Suggested {
            pwm: 13, dir_a: 15, dir_b: 2, enc_a: 12, enc_b: 4,
            servo: 14, analog: 14, trig: 13, echo: 12, led: 4, sda: 14, scl: 15,
        },
        blurb: "Has a camera and a bright LED, but no USB: it needs a programmer, and few pins are free.",
    },
    Board {
        id: "esp32-s3-devkitc-1",
        name: "ESP32-S3 DevKitC-1",
        chip: Chip::Esp32S3,
        pio: "esp32-s3-devkitc-1",
        fqbn: "esp32:esp32:esp32s3",
        needs_cdc_flags: false,
        usb_on_top: false,
        left: &[
            V3, V3, Reset, Io(4), Io(5), Io(6), Io(7), Io(15), Io(16), Io(17), Io(18),
            Io(8), Io(3), Io(46), Io(9), Io(10), Io(11), Io(12), Io(13), Io(14), V5, Gnd,
        ],
        right: &[
            Gnd, Io(43), Io(44), Io(1), Io(2), Io(42), Io(41), Io(40), Io(39), Io(38),
            Io(37), Io(36), Io(35), Io(0), Io(45), Io(48), Io(47), Io(21), Io(20), Io(19),
            Gnd, Gnd,
        ],
        led: Led::Rgb(48),
        suggested: Suggested {
            pwm: 4, dir_a: 5, dir_b: 6, enc_a: 7, enc_b: 15,
            servo: 16, analog: 1, trig: 17, echo: 18, led: 2, sda: 8, scl: 9,
        },
        blurb: "Faster dual core with vector instructions and native USB. Good for vision.",
    },
    Board {
        id: "xiao-esp32s3",
        name: "Seeed XIAO ESP32-S3",
        chip: Chip::Esp32S3,
        pio: "seeed_xiao_esp32s3",
        fqbn: "esp32:esp32:XIAO_ESP32S3",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: &[Io(1), Io(2), Io(3), Io(4), Io(5), Io(6), Io(43)],
        right: &[V5, Gnd, V3, Io(9), Io(8), Io(7), Io(44)],
        led: Led::Plain { gpio: 21, active_low: true },
        suggested: Suggested {
            pwm: 1, dir_a: 2, dir_b: 5, enc_a: 6, enc_b: 7,
            servo: 4, analog: 8, trig: 9, echo: 6, led: 2, sda: 5, scl: 6,
        },
        blurb: "Thumb-sized, with a battery charger. Good for small robots.",
    },
    Board {
        id: "esp32-c3-devkitm-1",
        name: "ESP32-C3 DevKitM-1",
        chip: Chip::Esp32C3,
        pio: "esp32-c3-devkitm-1",
        fqbn: "esp32:esp32:esp32c3",
        needs_cdc_flags: false,
        usb_on_top: false,
        left: &[
            Gnd, V3, V3, Io(2), Io(3), Gnd, Reset, Gnd, Io(0), Io(1), Io(10), Gnd, V5, V5, Gnd,
        ],
        right: &[
            Gnd, Io(21), Io(20), Gnd, Io(9), Io(8), Gnd, Io(7), Io(6), Io(5), Io(4), Gnd,
            Io(18), Io(19), Gnd,
        ],
        led: Led::Rgb(8),
        suggested: C3_SUGGESTED,
        blurb: "Low-cost RISC-V core. Works with the stock Rust toolchain.",
    },
    Board {
        id: "esp32-c3-supermini",
        name: "ESP32-C3 SuperMini",
        chip: Chip::Esp32C3,
        pio: "esp32-c3-devkitm-1",
        fqbn: "esp32:esp32:esp32c3:CDCOnBoot=cdc",
        needs_cdc_flags: true,
        usb_on_top: true,
        left: &[Io(5), Io(6), Io(7), Io(8), Io(9), Io(10), Io(20), Io(21)],
        right: &[V5, Gnd, V3, Io(4), Io(3), Io(2), Io(1), Io(0)],
        led: Led::Plain { gpio: 8, active_low: true },
        suggested: C3_SUGGESTED,
        blurb: "A couple of dollars and tiny. Handy for sensors and wearables.",
    },
];

pub fn by_id(id: &str) -> Option<&'static Board> {
    BOARDS.iter().find(|b| b.id == id)
}

/// Finds a board from a PlatformIO `board =` value.
pub fn by_pio(pio: &str) -> Option<&'static Board> {
    BOARDS.iter().find(|b| b.pio == pio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pad_exists_on_its_chip() {
        for b in BOARDS {
            let mut seen = std::collections::HashSet::new();
            for pad in b.left.iter().chain(b.right) {
                if let Pad::Io(n) = pad {
                    assert!(b.chip.has_gpio(*n), "{}: GPIO{n}", b.id);
                    assert!(seen.insert(*n), "{}: GPIO{n} appears twice", b.id);
                }
            }
        }
    }

    #[test]
    fn suggested_pins_are_exposed_and_safe() {
        for b in BOARDS {
            let s = b.suggested;
            if b.has_camera() {
                assert!([s.pwm, s.servo].iter().all(|p| b.has_pad(*p) && b.chip.strapping(*p).is_none()));
                continue;
            }
            for p in [s.pwm, s.dir_a, s.dir_b, s.enc_a, s.enc_b, s.servo, s.trig, s.echo, s.led, s.sda, s.scl] {
                assert!(b.has_pad(p), "{}: GPIO{p} has no pad", b.id);
                assert!(b.chip.strapping(p).is_none(), "{}: GPIO{p} straps", b.id);
                assert!(!b.chip.input_only(p) && !b.chip.flash(p), "{}: GPIO{p}", b.id);
            }
            assert_ne!(s.sda, s.scl);
            assert!(b.has_pad(s.analog));
            assert_eq!(b.chip.adc(s.analog).unwrap().0, 1, "{}: ADC1 works with WiFi", b.id);
        }
    }
}
