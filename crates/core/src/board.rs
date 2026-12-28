//! Chip capabilities and board pinouts.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Esp32,
    Esp32S3,
    Esp32C3,
    /// Arduino Uno and Nano.
    Atmega328p,
    /// Arduino Mega 2560.
    Atmega2560,
    /// Arduino Uno R4.
    Ra4m1,
    /// Arduino Due.
    Sam3x8e,
    /// Arduino Zero.
    Samd21,
}

impl Chip {
    /// Made by Espressif: with WiFi, FreeRTOS, esptool and pins that go by the chip's numbers.
    /// The pins of all others have the numbers that Arduino gives them.
    pub fn is_esp(self) -> bool {
        matches!(self, Chip::Esp32 | Chip::Esp32S3 | Chip::Esp32C3)
    }

    /// 8-bit chips by Microchip, once Atmel, whose `int` has 16 bits.
    pub fn is_avr(self) -> bool {
        matches!(self, Chip::Atmega328p | Chip::Atmega2560)
    }

    /// Volts of a high level.
    pub fn volts(self) -> f64 {
        if self.is_avr() || self == Chip::Ra4m1 { 5. } else { 3.3 }
    }

    /// Milliamps that a pin may give or take, by the datasheet.
    pub fn pin_milliamps(self) -> f64 {
        match self {
            Chip::Ra4m1 => 8.,
            // Some pins of the Due give 15 mA and others 3 mA. All take 6 mA or more.
            Chip::Sam3x8e => 15.,
            Chip::Samd21 => 7.,
            _ => 40.,
        }
    }

    /// Ohms of the resistor behind `INPUT_PULLUP`, typically.
    pub fn pull_ohms(self) -> f64 {
        match self {
            Chip::Atmega328p | Chip::Atmega2560 => 35_000.,
            Chip::Ra4m1 => 20_000.,
            Chip::Sam3x8e => 100_000.,
            Chip::Samd21 => 40_000.,
            _ => 45_000.,
        }
    }

    /// The most that `analogRead` returns has so many bits, unless the program changes it.
    pub fn analog_bits(self) -> u32 {
        if self.is_esp() { 12 } else { 10 }
    }

    /// Hertz of `analogWrite` on this pin.
    pub fn pwm_hz(self, pin: u8) -> f64 {
        match (self, pin) {
            (Chip::Atmega328p, 5 | 6) | (Chip::Atmega2560, 4 | 13) => 980.,
            (Chip::Atmega328p | Chip::Atmega2560 | Chip::Ra4m1, _) => 490.,
            (Chip::Samd21, _) => 730.,
            _ => 1000.,
        }
    }

    /// Whether `analogWrite` makes PWM on this pin. On others it only switches.
    pub fn pwm(self, pin: u8) -> bool {
        match self {
            Chip::Atmega328p | Chip::Ra4m1 => matches!(pin, 3 | 5 | 6 | 9..=11),
            Chip::Atmega2560 => matches!(pin, 2..=13 | 44..=46),
            Chip::Sam3x8e => matches!(pin, 2..=13),
            Chip::Samd21 => matches!(pin, 3..=13 | 15 | 16),
            _ => !self.input_only(pin) && !self.flash(pin),
        }
    }

    /// Whether `attachInterrupt` works on this pin.
    pub fn interrupt(self, pin: u8) -> bool {
        match self {
            Chip::Atmega328p | Chip::Ra4m1 => matches!(pin, 2 | 3),
            Chip::Atmega2560 => matches!(pin, 2 | 3 | 18..=21),
            Chip::Samd21 => pin != 4,
            _ => true,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Chip::Esp32 => "ESP32",
            Chip::Esp32S3 => "ESP32-S3",
            Chip::Esp32C3 => "ESP32-C3",
            Chip::Atmega328p => "ATmega328P",
            Chip::Atmega2560 => "ATmega2560",
            Chip::Ra4m1 => "RA4M1",
            Chip::Sam3x8e => "SAM3X8E",
            Chip::Samd21 => "SAMD21",
        }
    }

    /// The identifier used by espflash, esp-hal features and `idf.py set-target`.
    pub fn slug(self) -> &'static str {
        match self {
            Chip::Esp32 => "esp32",
            Chip::Esp32S3 => "esp32s3",
            Chip::Esp32C3 => "esp32c3",
            Chip::Atmega328p => "atmega328p",
            Chip::Atmega2560 => "atmega2560",
            Chip::Ra4m1 => "ra4m1",
            Chip::Sam3x8e => "at91sam3x8e",
            Chip::Samd21 => "samd21g18a",
        }
    }

    /// For Rust programs, which Solder makes for Espressif's chips only.
    pub fn rust_target(self) -> &'static str {
        match self {
            Chip::Esp32 => "xtensa-esp32-none-elf",
            Chip::Esp32S3 => "xtensa-esp32s3-none-elf",
            Chip::Esp32C3 => "riscv32imc-unknown-none-elf",
            _ => "",
        }
    }

    /// Xtensa chips need the Espressif Rust fork (installed by `espup`).
    pub fn is_xtensa(self) -> bool {
        matches!(self, Chip::Esp32 | Chip::Esp32S3)
    }

    pub fn has_gpio(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => matches!(gpio, 0..=19 | 21..=23 | 25..=27 | 32..=39),
            Chip::Esp32S3 => matches!(gpio, 0..=21 | 26..=48),
            Chip::Esp32C3 => gpio <= 21,
            Chip::Atmega328p => gpio <= 21,
            Chip::Atmega2560 => gpio <= 69,
            Chip::Ra4m1 => gpio <= 19,
            Chip::Sam3x8e => matches!(gpio, 0..=69 | 74..=76),
            Chip::Samd21 => gpio <= 24,
        }
    }

    pub fn input_only(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => (34..=39).contains(&gpio),
            // A6 and A7 of the Nano reach the converter only.
            Chip::Atmega328p => matches!(gpio, 20 | 21),
            _ => false,
        }
    }

    /// Pins wired to the module's own SPI flash.
    pub fn flash(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => (6..=11).contains(&gpio),
            Chip::Esp32S3 => (26..=32).contains(&gpio),
            Chip::Esp32C3 => (11..=17).contains(&gpio),
            _ => false,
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
            Chip::Atmega328p => (14..=21).contains(&gpio).then(|| (1, gpio - 14)),
            Chip::Atmega2560 => (54..=69).contains(&gpio).then(|| (1, gpio - 54)),
            Chip::Ra4m1 | Chip::Samd21 => (14..=19).contains(&gpio).then(|| (1, gpio - 14)),
            Chip::Sam3x8e => (54..=65).contains(&gpio).then(|| (1, gpio - 54)),
        }
    }

    pub fn dac(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => matches!(gpio, 25 | 26),
            Chip::Ra4m1 | Chip::Samd21 => gpio == 14,
            Chip::Sam3x8e => matches!(gpio, 66 | 67),
            _ => false,
        }
    }

    pub fn touch(self, gpio: u8) -> bool {
        match self {
            Chip::Esp32 => matches!(gpio, 0 | 2 | 4 | 12..=15 | 27 | 32 | 33),
            Chip::Esp32S3 => (1..=14).contains(&gpio),
            _ => false,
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

    /// (TX, RX) of the UART that carries the boot log and usually `Serial`. 255 where USB has
    /// lines of its own.
    pub fn uart0(self) -> (u8, u8) {
        match self {
            Chip::Esp32 => (1, 3),
            Chip::Esp32S3 => (43, 44),
            Chip::Esp32C3 => (21, 20),
            Chip::Atmega328p | Chip::Atmega2560 | Chip::Sam3x8e => (1, 0),
            Chip::Ra4m1 | Chip::Samd21 => (255, 255),
        }
    }

    /// Native USB (D-, D+).
    pub fn usb(self) -> Option<(u8, u8)> {
        match self {
            Chip::Esp32 => None,
            Chip::Esp32S3 => Some((19, 20)),
            Chip::Esp32C3 => Some((18, 19)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pad {
    Io(u8),
    V3,
    V5,
    Gnd,
    Reset,
    /// Goes through the board's regulator: 7 to 12 V on most Arduino boards.
    Vin,
    /// Gives the volts of the logic, for shields.
    Ioref,
    /// A reference for the converter, or a pin without use here.
    Other(&'static str),
}

/// What the board is, beside its electronics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Two rows of pins that go into a breadboard, so many tenths of an inch apart.
    Plug(i32),
    /// The Arduino Uno and its larger relatives, with sockets for jumper wires. It lies beside
    /// the breadboard.
    Shield,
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
    /// The double row at the end of an Arduino Mega or Due, and pins that only the small header
    /// for programmers has. In pairs, top to bottom.
    pub tail: &'static [Pad],
    pub shape: Shape,
    pub led: Led,
    pub suggested: Suggested,
    pub blurb: &'static str,
}

impl Board {
    /// By Arduino, whose pins are called D5 and A0. All others go by GPIO numbers.
    pub fn is_arduino(&self) -> bool {
        self.id.starts_with("arduino-")
    }

    /// All pads: the top row of the drawing, then the bottom row, then the tail.
    pub fn pads(&self) -> impl Iterator<Item = Pad> + Clone {
        self.right.iter().chain(self.left).chain(self.tail).copied()
    }

    /// What to call it where the words "ESP32" would do for its own family.
    pub fn brain(&self) -> &'static str {
        if self.chip.is_esp() { "ESP32" } else { self.name }
    }

    /// Whether Solder's own firmware can run on it, which knows pins by the chip's numbers.
    pub fn can_measure(&self) -> bool {
        self.chip.is_esp() && !self.is_arduino() && !self.has_camera()
    }

    /// Least and most volts at VIN.
    pub fn vin(&self) -> (f64, f64) {
        match self.chip {
            Chip::Ra4m1 => (6., 24.),
            Chip::Esp32S3 => (6., 21.),
            _ => (7., 20.),
        }
    }

    /// Whether it lies beside the breadboard.
    pub fn is_shield(&self) -> bool {
        self.shape == Shape::Shield
    }

    /// The name of its supply pin with as many volts as its logic.
    pub fn rail(&self) -> &'static str {
        if self.chip.volts() > 4. { "5V" } else { "3V3" }
    }

    /// Finds the board that arduino-cli calls so. Options may follow the name.
    pub fn by_fqbn(name: &str) -> Option<&'static Board> {
        let short = |n: &str| n.split(':').take(3).skip(2).collect::<String>();
        let known = match short(name).as_str() {
            "arduino_due_x" => "arduino_due_x_dbg".to_string(),
            "arduino_zero_native" => "arduino_zero_edbg".to_string(),
            n => n.to_string(),
        };
        BOARDS.iter().find(|b| !known.is_empty() && short(b.fqbn) == known)
    }

    /// The number of `A0` and how many analog inputs follow it.
    pub fn analog(&self) -> (u8, u8) {
        match self.id {
            "arduino-uno" | "arduino-uno-r4-minima" | "arduino-uno-r4-wifi" | "arduino-zero" => (14, 6),
            "arduino-nano" => (14, 8),
            "arduino-mega" => (54, 16),
            "arduino-due" => (54, 12),
            "arduino-nano-esp32" => (17, 8),
            _ => (0, 0),
        }
    }

    /// What people call a pin: `GPIO5`, `D5` or `A0`.
    pub fn pin(&self, pin: u8) -> String {
        if !self.is_arduino() {
            return format!("GPIO{pin}");
        }
        let (first, count) = self.analog();
        match (self.chip, pin) {
            (_, p) if (first..first + count).contains(&p) => format!("A{}", p - first),
            (Chip::Sam3x8e, 66 | 67) => format!("DAC{}", pin - 66),
            (Chip::Sam3x8e, 68) => "CANRX".into(),
            (Chip::Sam3x8e, 69) => "CANTX".into(),
            (Chip::Sam3x8e, 74) | (Chip::Samd21, 22) => "MISO".into(),
            (Chip::Sam3x8e, 75) | (Chip::Samd21, 23) => "MOSI".into(),
            (Chip::Sam3x8e, 76) | (Chip::Samd21, 24) => "SCK".into(),
            (Chip::Samd21, 20) => "SDA".into(),
            (Chip::Samd21, 21) => "SCL".into(),
            _ => format!("D{pin}"),
        }
    }

    /// How code writes this pin: `A0`, or its number.
    pub fn in_code(&self, pin: u8) -> String {
        let name = self.pin(pin);
        if self.is_arduino() && !name.starts_with('D') || name.starts_with("DAC") { name } else { pin.to_string() }
    }

    /// The pin with this name, as in `pin` or as a mere number.
    pub fn pin_named(&self, name: &str) -> Option<u8> {
        let name = name.trim();
        let number = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u8>().ok()).flatten();
        if self.is_arduino() {
            let known = self.pads().find_map(|p| match p { Pad::Io(n) if self.pin(n).eq_ignore_ascii_case(name) => Some(n), _ => None });
            return known.or_else(|| number(name));
        }
        number(name.strip_prefix("GPIO").unwrap_or(name))
    }

    /// The pin's number on the chip. Only the Nano ESP32 has other numbers in its programs.
    pub fn on_chip(&self, pin: u8) -> Option<u8> {
        const NANO: [u8; 25] = [44, 43, 5, 6, 7, 8, 9, 10, 17, 18, 21, 38, 47, 48, 46, 0, 45, 1, 2, 3, 4, 11, 12, 13, 14];
        if self.id == "arduino-nano-esp32" { NANO.get(pin as usize).copied() } else { Some(pin) }
    }

    pub fn has_pin(&self, pin: u8) -> bool {
        // The numbers of an Arduino board end where its pins do. Its small colour LED is on 14 to 16.
        if self.is_arduino() { self.has_pad(pin) || self.id == "arduino-nano-esp32" && matches!(pin, 14..=16) } else { self.chip.has_gpio(pin) }
    }

    pub fn input_only(&self, pin: u8) -> bool {
        self.on_chip(pin).is_some_and(|p| self.chip.input_only(p))
    }

    pub fn flash(&self, pin: u8) -> bool {
        self.on_chip(pin).is_some_and(|p| self.chip.flash(p))
    }

    /// (ADC unit, channel)
    pub fn adc(&self, pin: u8) -> Option<(u8, u8)> {
        self.chip.adc(self.on_chip(pin)?)
    }

    pub fn dac(&self, pin: u8) -> bool {
        self.on_chip(pin).is_some_and(|p| self.chip.dac(p))
    }

    pub fn touch(&self, pin: u8) -> bool {
        self.on_chip(pin).is_some_and(|p| self.chip.touch(p))
    }

    pub fn pwm(&self, pin: u8) -> bool {
        self.on_chip(pin).is_some_and(|p| self.chip.pwm(p))
    }

    pub fn interrupt(&self, pin: u8) -> bool {
        self.on_chip(pin).is_some_and(|p| self.chip.interrupt(p))
    }

    /// Why a strapping pin matters, or `None` if this is not one.
    pub fn strapping(&self, pin: u8) -> Option<&'static str> {
        self.chip.strapping(self.on_chip(pin)?)
    }

    /// Whether the pin is the (TX, RX) of the UART with the boot log.
    pub fn uart(&self, pin: u8) -> (bool, bool) {
        let (tx, rx) = self.chip.uart0();
        // The Nano ESP32 talks to the computer over the USB of its chip.
        let at = self.on_chip(pin).filter(|_| self.id != "arduino-nano-esp32");
        (at == Some(tx), at == Some(rx))
    }

    /// Whether the pin is a line (D-, D+) of the chip's own USB.
    pub fn usb(&self, pin: u8) -> (bool, bool) {
        let at = self.on_chip(pin);
        self.chip.usb().map_or((false, false), |(m, p)| (at == Some(m), at == Some(p)))
    }

    /// Short capability labels, most useful first.
    pub fn capabilities(&self, pin: u8) -> Vec<String> {
        if self.flash(pin) {
            return vec!["Flash".into()];
        }
        let mut caps: Vec<String> = Vec::new();
        match self.adc(pin) {
            Some(_) if self.is_arduino() => caps.push("Analog in".into()),
            Some((unit, ch)) => caps.push(format!("ADC{unit}_{ch}")),
            None => {}
        }
        let (tx, rx) = self.uart(pin);
        let (minus, plus) = self.usb(pin);
        let all = [
            (self.dac(pin), "DAC"),
            (self.touch(pin), "Touch"),
            (self.input_only(pin), "Input only"),
            (self.pwm(pin), "PWM"),
            (!self.chip.is_esp() && self.interrupt(pin) && !self.input_only(pin), "Interrupt"),
            (tx, "UART0 TX"),
            (rx, "UART0 RX"),
            (minus, "USB D-"),
            (plus, "USB D+"),
            (self.strapping(pin).is_some(), "Strapping"),
        ];
        caps.extend(all.iter().filter(|c| c.0).map(|c| c.1.to_string()));
        caps
    }

    /// The pins of `Wire.begin()` without arguments (SDA, SCL), as the Arduino core sets them.
    pub fn default_i2c(&self) -> (u8, u8) {
        match self.chip {
            _ if self.id == "arduino-nano-esp32" => (21, 22),
            Chip::Esp32 => (21, 22),
            Chip::Esp32S3 if self.id == "xiao-esp32s3" => (5, 6),
            Chip::Esp32S3 | Chip::Esp32C3 => (8, 9),
            Chip::Atmega328p | Chip::Ra4m1 => (18, 19),
            Chip::Atmega2560 | Chip::Sam3x8e | Chip::Samd21 => (20, 21),
        }
    }

    /// The pins of `SPI.begin()` without arguments (SCK, MISO, MOSI, SS).
    pub fn default_spi(&self) -> [u8; 4] {
        match self.chip {
            _ if self.id == "arduino-nano-esp32" => [13, 12, 11, 10],
            Chip::Esp32 => [18, 19, 23, 5],
            Chip::Esp32S3 if self.id == "xiao-esp32s3" => [7, 8, 9, 44],
            Chip::Esp32S3 => [12, 13, 11, 10],
            Chip::Esp32C3 => [4, 5, 6, 7],
            Chip::Atmega328p | Chip::Ra4m1 => [13, 12, 11, 10],
            Chip::Atmega2560 => [52, 50, 51, 53],
            Chip::Sam3x8e => [76, 74, 75, 10],
            Chip::Samd21 => [24, 22, 23, 10],
        }
    }

    /// Whether the program can choose the pins of I2C and SPI.
    pub fn free_buses(&self) -> bool {
        self.chip.is_esp()
    }

    /// WiFi that a program for this board can use.
    pub fn has_wifi(&self) -> bool {
        self.chip.is_esp() || self.id == "arduino-uno-r4-wifi"
    }

    /// PlatformIO's name for the family.
    pub fn pio_platform(&self) -> &'static str {
        match self.chip {
            Chip::Atmega328p | Chip::Atmega2560 => "atmelavr",
            Chip::Ra4m1 => "renesas-ra",
            Chip::Sam3x8e | Chip::Samd21 => "atmelsam",
            _ => "espressif32",
        }
    }

    /// The package that arduino-cli needs for the board.
    pub fn core(&self) -> &str {
        self.fqbn.rmatch_indices(':').nth(self.fqbn.matches(':').count() - 2).map_or(self.fqbn, |(i, _)| &self.fqbn[..i])
    }

    /// Megabytes of flash that a build for this board expects, as PlatformIO has it.
    pub fn flash_mb(&self) -> u32 {
        match self.id {
            "arduino-nano-esp32" => 16,
            _ if self.chip == Chip::Esp32S3 => 8,
            _ => 4,
        }
    }

    pub fn is_avr(&self) -> bool {
        self.chip.is_avr()
    }

    /// Whether writing to an input switches its pull-up.
    pub fn write_pulls(&self) -> bool {
        self.is_avr() || self.chip == Chip::Sam3x8e
    }

    /// Volts below which an input reads low, and above which it reads high. Between them it
    /// keeps what it read before.
    pub fn reads(&self) -> (f64, f64) {
        if self.chip.volts() > 4. { (1.5, 3.) } else { (1., 2.) }
    }

    /// The same as the makers promise it. Between these, an input can read either way.
    pub fn sure(&self) -> (f64, f64) {
        let (low, high) = if self.chip.is_esp() { (0.25, 0.75) } else if self.is_avr() { (0.3, 0.6) } else { (0.3, 0.7) };
        (low * self.chip.volts(), high * self.chip.volts())
    }

    /// What is printed beside a pad, as wires name it: `GPIO5`, `A0`, `GND`.
    pub fn pad_name(&self, pad: Pad) -> String {
        match pad {
            Pad::Io(n) => self.pin(n),
            Pad::V3 => "3V3".into(),
            Pad::V5 => "5V".into(),
            Pad::Gnd => "GND".into(),
            Pad::Vin => "VIN".into(),
            Pad::Ioref => "IOREF".into(),
            Pad::Other(name) => name.into(),
            Pad::Reset => if self.is_arduino() { "RESET" } else { "EN" }.into(),
        }
    }

    /// The same without the letters that all numbered pins have: `5`, `A0`, `GND`.
    pub fn pad_mark(&self, pad: Pad) -> String {
        let name = self.pad_name(pad);
        let number = name.strip_prefix("GPIO").or(name.strip_prefix('D')).filter(|n| n.bytes().all(|b| b.is_ascii_digit()));
        number.map(str::to_string).unwrap_or(name)
    }

    /// Lowest and highest volts of a pin that makes voltages. The Due does not reach either rail.
    pub fn dac_volts(&self) -> (f64, f64) {
        if self.chip == Chip::Sam3x8e { (0.55, 2.75) } else { (0., self.chip.volts()) }
    }

    /// The pin that `analogRead` means by this number: 0 stands for A0 on boards by Arduino.
    pub fn analog_pin(&self, number: u8) -> Option<u8> {
        if self.chip.is_esp() {
            return Some(number);
        }
        let (first, count) = self.analog();
        let pin = if number < first { number.checked_add(first)? } else { number };
        (first..first + count).contains(&pin).then_some(pin)
    }

    /// The pin that `attachInterrupt` means by this number. AVR chips count their interrupts.
    pub fn interrupt_pin(&self, number: u8) -> Option<u8> {
        match self.chip {
            Chip::Atmega328p | Chip::Atmega2560 => self.interrupts().get(number as usize).copied(),
            _ => Some(number).filter(|p| self.interrupt(*p)),
        }
    }

    /// Pins with an interrupt, on AVR chips in the order of its numbers.
    fn interrupts(&self) -> Vec<u8> {
        match self.chip {
            Chip::Atmega328p => vec![2, 3],
            Chip::Atmega2560 => vec![2, 3, 21, 20, 19, 18],
            _ => (0..PINS).filter(|p| self.has_pad(*p) && self.interrupt(*p)).collect(),
        }
    }

    /// Hertz of `analogWrite` on this pin, or `None` where it only switches.
    pub fn pwm_hz(&self, pin: u8) -> Option<f64> {
        self.pwm(pin).then(|| self.chip.pwm_hz(pin))
    }

    /// Macros that tell the simulated Arduino library about the board.
    pub(crate) fn defines(&self) -> Vec<(String, String)> {
        let chip = self.chip;
        let (sda, scl) = self.default_i2c();
        let [sck, miso, mosi, ss] = self.default_spi();
        let list = |all: Vec<String>| if all.is_empty() { "-1".to_string() } else { all.join(",") };
        let mut out: Vec<(String, String)> = Vec::new();
        let mut set = |name: &str, value: String| out.push((name.into(), value));
        let one = || "1".to_string();
        set("ARDUINO", "10819".into());
        let names: &[&str] = match self.id {
            "arduino-uno" => &["ARDUINO_ARCH_AVR", "ARDUINO_AVR_UNO"],
            "arduino-nano" => &["ARDUINO_ARCH_AVR", "ARDUINO_AVR_NANO"],
            "arduino-mega" => &["ARDUINO_ARCH_AVR", "ARDUINO_AVR_MEGA2560"],
            "arduino-uno-r4-minima" => &["ARDUINO_ARCH_RENESAS", "ARDUINO_ARCH_RENESAS_UNO", "ARDUINO_UNOR4_MINIMA"],
            "arduino-uno-r4-wifi" => &["ARDUINO_ARCH_RENESAS", "ARDUINO_ARCH_RENESAS_UNO", "ARDUINO_UNOR4_WIFI"],
            "arduino-due" => &["ARDUINO_ARCH_SAM", "ARDUINO_SAM_DUE"],
            "arduino-zero" => &["ARDUINO_ARCH_SAMD", "ARDUINO_SAMD_ZERO"],
            "arduino-nano-esp32" => &["ESP32", "ARDUINO_ARCH_ESP32", "ARDUINO_NANO_ESP32"],
            _ => &["ESP32", "ARDUINO_ARCH_ESP32"],
        };
        names.iter().for_each(|n| set(n, one()));
        if chip.is_esp() {
            set(&format!("CONFIG_IDF_TARGET_{}", chip.slug().to_uppercase()), one());
        } else {
            let mhz = match chip { Chip::Sam3x8e => 84, Chip::Ra4m1 | Chip::Samd21 => 48, _ => 16 };
            set("F_CPU", format!("{mhz}000000L"));
        }
        set("SOLDER_ESP", (chip.is_esp() as u8).to_string());
        set("SOLDER_AVR", (self.is_avr() as u8).to_string());
        // Writing to an input switches its pull-up there.
        set("SOLDER_PULLS", (self.write_pulls() as u8).to_string());
        set("SOLDER_WIFI", (self.has_wifi() as u8).to_string());
        if let Led::Plain { gpio, .. } = self.led {
            set("LED_BUILTIN", gpio.to_string());
        }
        let mv = |v: f64| ((v * 1000.).round() as i64).to_string();
        set("SOLDER_MV", mv(chip.volts()));
        set("SOLDER_LOW_MV", mv(self.reads().0));
        set("SOLDER_HIGH_MV", mv(self.reads().1));
        set("SOLDER_ADC_BITS", chip.analog_bits().to_string());
        let (first, count) = self.analog();
        set("SOLDER_A0", first.to_string());
        set("SOLDER_ANALOGS", count.to_string());
        if !chip.is_esp() {
            let last = self.pads().filter_map(|p| if let Pad::Io(n) = p { Some(n) } else { None }).max().unwrap_or(0);
            set("SOLDER_PINS", (last + 1).to_string());
            set("SOLDER_PWM", list((0..=last).map(|p| self.pwm_hz(p).unwrap_or(0.).to_string()).collect()));
            set("SOLDER_INTERRUPTS", list(self.interrupts().iter().map(u8::to_string).collect()));
            set("SOLDER_DACS", list((0..=last).filter(|p| self.dac(*p)).map(|p| p.to_string()).collect()));
            set("SOLDER_DAC_LOW", mv(self.dac_volts().0));
            set("SOLDER_DAC_HIGH", mv(self.dac_volts().1));
            set("SOLDER_WIRE", match chip { Chip::Ra4m1 => 255, Chip::Samd21 => 256, _ => 32 }.to_string());
            set("SOLDER_EEPROM", match chip { Chip::Atmega328p => 1024, Chip::Atmega2560 => 4096, Chip::Ra4m1 => 8192, _ => 0 }.to_string());
        }
        let ports = if matches!(chip, Chip::Esp32 | Chip::Esp32S3) { 2 } else { 1 };
        let pixel = if let Led::Rgb(gpio) = self.led { gpio as i32 } else { -1 };
        let pins = [("SDA", sda as i32), ("SCL", scl as i32), ("I2C_PORTS", ports), ("SCK", sck as i32), ("MISO", miso as i32), ("MOSI", mosi as i32), ("SS", ss as i32), ("PIXEL", pixel)];
        pins.iter().for_each(|(name, n)| set(&format!("SOLDER_{name}"), n.to_string()));
        out
    }

    /// A camera is part of the board, and takes most of its pins.
    pub fn has_camera(&self) -> bool {
        self.id == "esp32-cam"
    }

    pub fn has_pad(&self, gpio: u8) -> bool {
        self.pads().any(|p| p == Pad::Io(gpio))
    }
}

/// More than any board has. The simulators keep a place for each number below this.
pub const PINS: u8 = 96;
/// A set of pins, a bit for each.
pub type PinSet = u128;

use Pad::*;

const ESP32_SUGGESTED: Suggested = Suggested {
    pwm: 25, dir_a: 26, dir_b: 27, enc_a: 32, enc_b: 33,
    servo: 13, analog: 34, trig: 18, echo: 19, led: 4, sda: 21, scl: 22,
};
const C3_SUGGESTED: Suggested = Suggested {
    pwm: 4, dir_a: 5, dir_b: 6, enc_a: 7, enc_b: 10,
    servo: 3, analog: 0, trig: 1, echo: 7, led: 10, sda: 5, scl: 6,
};

const UNO_SUGGESTED: Suggested = Suggested {
    pwm: 5, dir_a: 7, dir_b: 8, enc_a: 2, enc_b: 3,
    servo: 6, analog: 14, trig: 12, echo: 11, led: 10, sda: 18, scl: 19,
};
const AREF: Pad = Other("AREF");
const UNO_LEFT: &[Pad] = &[Ioref, Reset, V3, V5, Gnd, Gnd, Vin, Io(14), Io(15), Io(16), Io(17), Io(18), Io(19)];
const UNO_RIGHT: &[Pad] = &[
    AREF, Gnd, Io(13), Io(12), Io(11), Io(10), Io(9), Io(8), Io(7), Io(6), Io(5), Io(4), Io(3), Io(2), Io(1), Io(0),
];
const NANO_RIGHT: &[Pad] = &[
    Io(12), Io(11), Io(10), Io(9), Io(8), Io(7), Io(6), Io(5), Io(4), Io(3), Io(2), Gnd, Reset, Io(0), Io(1),
];
const MEGA_RIGHT: &[Pad] = &[
    AREF, Gnd, Io(13), Io(12), Io(11), Io(10), Io(9), Io(8), Io(7), Io(6), Io(5), Io(4), Io(3), Io(2), Io(1), Io(0),
    Io(14), Io(15), Io(16), Io(17), Io(18), Io(19), Io(20), Io(21),
];
const MEGA_TAIL: &[Pad] = &[
    V5, V5, Io(22), Io(23), Io(24), Io(25), Io(26), Io(27), Io(28), Io(29), Io(30), Io(31), Io(32), Io(33),
    Io(34), Io(35), Io(36), Io(37), Io(38), Io(39), Io(40), Io(41), Io(42), Io(43), Io(44), Io(45), Io(46),
    Io(47), Io(48), Io(49), Io(50), Io(51), Io(52), Io(53), Gnd, Gnd,
];

/// The first one is where a new project begins. Boards that go by GPIO numbers come first.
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
        tail: &[],
        shape: Shape::Plug(9),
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
        tail: &[],
        shape: Shape::Plug(9),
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
        tail: &[],
        shape: Shape::Plug(6),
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
        tail: &[],
        shape: Shape::Plug(9),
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
        tail: &[],
        shape: Shape::Plug(6),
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
        tail: &[],
        shape: Shape::Plug(9),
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
        tail: &[],
        shape: Shape::Plug(6),
        led: Led::Plain { gpio: 8, active_low: true },
        suggested: C3_SUGGESTED,
        blurb: "A couple of dollars and tiny. Handy for sensors and wearables.",
    },
    Board {
        id: "arduino-uno",
        name: "Arduino Uno",
        chip: Chip::Atmega328p,
        pio: "uno",
        fqbn: "arduino:avr:uno",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: UNO_LEFT,
        right: UNO_RIGHT,
        tail: &[],
        shape: Shape::Shield,
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: UNO_SUGGESTED,
        blurb: "The board most tutorials are written for. 5 V, 2 KB of memory and no WiFi.",
    },
    Board {
        id: "arduino-nano",
        name: "Arduino Nano",
        chip: Chip::Atmega328p,
        pio: "nanoatmega328new",
        fqbn: "arduino:avr:nano",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: &[Io(13), V3, AREF, Io(14), Io(15), Io(16), Io(17), Io(18), Io(19), Io(20), Io(21), V5, Reset, Gnd, Vin],
        right: NANO_RIGHT,
        tail: &[],
        shape: Shape::Plug(6),
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: UNO_SUGGESTED,
        blurb: "An Uno that fits on a breadboard, with two more analog inputs.",
    },
    Board {
        id: "arduino-mega",
        name: "Arduino Mega 2560",
        chip: Chip::Atmega2560,
        pio: "megaatmega2560",
        fqbn: "arduino:avr:mega",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: &[
            Ioref, Reset, V3, V5, Gnd, Gnd, Vin, Io(54), Io(55), Io(56), Io(57), Io(58), Io(59), Io(60), Io(61),
            Io(62), Io(63), Io(64), Io(65), Io(66), Io(67), Io(68), Io(69),
        ],
        right: MEGA_RIGHT,
        tail: MEGA_TAIL,
        shape: Shape::Shield,
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: Suggested { analog: 54, sda: 20, scl: 21, ..UNO_SUGGESTED },
        blurb: "Like the Uno with 54 pins, 16 analog inputs and 8 KB of memory. 5 V.",
    },
    Board {
        id: "arduino-uno-r4-minima",
        name: "Arduino Uno R4 Minima",
        chip: Chip::Ra4m1,
        pio: "uno_r4_minima",
        fqbn: "arduino:renesas_uno:minima",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: UNO_LEFT,
        right: UNO_RIGHT,
        tail: &[],
        shape: Shape::Shield,
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: UNO_SUGGESTED,
        blurb: "The newer Uno: faster, 32 KB of memory and a real analog output. Its pins give only 8 mA.",
    },
    Board {
        id: "arduino-uno-r4-wifi",
        name: "Arduino Uno R4 WiFi",
        chip: Chip::Ra4m1,
        pio: "uno_r4_wifi",
        fqbn: "arduino:renesas_uno:unor4wifi",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: UNO_LEFT,
        right: UNO_RIGHT,
        tail: &[],
        shape: Shape::Shield,
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: UNO_SUGGESTED,
        blurb: "The Uno R4 with WiFi and a small LED matrix. Its pins give only 8 mA.",
    },
    Board {
        id: "arduino-due",
        name: "Arduino Due",
        chip: Chip::Sam3x8e,
        pio: "due",
        fqbn: "arduino:sam:arduino_due_x_dbg",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: &[
            Ioref, Reset, V3, V5, Gnd, Gnd, Vin, Io(54), Io(55), Io(56), Io(57), Io(58), Io(59), Io(60), Io(61),
            Io(62), Io(63), Io(64), Io(65), Io(66), Io(67), Io(68), Io(69),
        ],
        right: MEGA_RIGHT,
        tail: &[
            V5, V5, Io(22), Io(23), Io(24), Io(25), Io(26), Io(27), Io(28), Io(29), Io(30), Io(31), Io(32), Io(33),
            Io(34), Io(35), Io(36), Io(37), Io(38), Io(39), Io(40), Io(41), Io(42), Io(43), Io(44), Io(45), Io(46),
            Io(47), Io(48), Io(49), Io(50), Io(51), Io(52), Io(53), Gnd, Gnd, Io(74), Io(75), Io(76), Gnd,
        ],
        shape: Shape::Shield,
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: Suggested { analog: 54, sda: 20, scl: 21, ..UNO_SUGGESTED },
        blurb: "The size of a Mega with a 32-bit chip. 3.3 V only: 5 V on a pin destroys it.",
    },
    Board {
        id: "arduino-zero",
        name: "Arduino Zero",
        chip: Chip::Samd21,
        pio: "zero",
        fqbn: "arduino:samd:arduino_zero_edbg",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: UNO_LEFT,
        right: &[
            Io(21), Io(20), AREF, Gnd, Io(13), Io(12), Io(11), Io(10), Io(9), Io(8), Io(7), Io(6), Io(5), Io(4),
            Io(3), Io(2), Io(1), Io(0),
        ],
        tail: &[Io(22), Io(23), Io(24), Gnd],
        shape: Shape::Shield,
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: Suggested { sda: 20, scl: 21, ..UNO_SUGGESTED },
        blurb: "The shape of an Uno with a 32-bit chip and a debugger on board. 3.3 V only.",
    },
    Board {
        id: "arduino-nano-esp32",
        name: "Arduino Nano ESP32",
        chip: Chip::Esp32S3,
        pio: "arduino_nano_esp32",
        fqbn: "esp32:esp32:nano_nora",
        needs_cdc_flags: false,
        usb_on_top: true,
        left: &[Io(13), V3, Other("B0"), Io(17), Io(18), Io(19), Io(20), Io(21), Io(22), Io(23), Io(24), V5, Other("B1"), Gnd, Vin],
        right: NANO_RIGHT,
        tail: &[],
        shape: Shape::Plug(6),
        led: Led::Plain { gpio: 13, active_low: false },
        suggested: Suggested { analog: 17, sda: 21, scl: 22, ..UNO_SUGGESTED },
        blurb: "An ESP32-S3 with WiFi and Bluetooth in the shape of a Nano. 3.3 V.",
    },
];

pub fn by_id(id: &str) -> Option<&'static Board> {
    BOARDS.iter().find(|b| b.id == id)
}

/// Finds a board from a PlatformIO `board =` value.
pub fn by_pio(pio: &str) -> Option<&'static Board> {
    // Other names of the same boards.
    let pio = match pio {
        "nanoatmega328" => "nanoatmega328new",
        "dueUSB" => "due",
        "zeroUSB" => "zero",
        _ => pio,
    };
    BOARDS.iter().find(|b| b.pio == pio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pad_exists_on_its_chip() {
        for b in BOARDS {
            let mut seen = std::collections::HashSet::new();
            for pad in b.pads() {
                if let Pad::Io(n) = pad {
                    assert!(b.has_pin(n) && b.on_chip(n).is_some_and(|p| b.chip.has_gpio(p)), "{}: {}", b.id, b.pin(n));
                    assert!(seen.insert(n), "{}: {} appears twice", b.id, b.pin(n));
                    assert_eq!(b.pin_named(&b.pin(n)), Some(n), "{}", b.id);
                    assert_eq!(b.pin_named(&n.to_string()), Some(n), "{}", b.id);
                }
            }
        }
    }

    #[test]
    fn suggested_pins_are_exposed_and_safe() {
        for b in BOARDS {
            let s = b.suggested;
            if b.has_camera() {
                assert!([s.pwm, s.servo].iter().all(|p| b.has_pad(*p) && b.strapping(*p).is_none()));
                continue;
            }
            for p in [s.pwm, s.dir_a, s.dir_b, s.enc_a, s.enc_b, s.servo, s.trig, s.echo, s.led, s.sda, s.scl] {
                let name = b.pin(p);
                assert!(b.has_pad(p), "{}: {name} has no pad", b.id);
                assert!(b.strapping(p).is_none(), "{}: {name} straps", b.id);
                assert!(!b.input_only(p) && !b.flash(p), "{}: {name}", b.id);
            }
            assert!([s.pwm, s.servo].iter().all(|p| b.pwm(*p)) && [s.enc_a, s.enc_b].iter().all(|p| b.interrupt(*p)), "{}", b.id);
            assert_ne!(s.sda, s.scl);
            assert!(b.has_pad(s.analog));
            assert_eq!(b.adc(s.analog).unwrap().0, 1, "{}: ADC1 works with WiFi", b.id);
            assert!(b.free_buses() || (s.sda, s.scl) == b.default_i2c());
        }
    }

    #[test]
    fn arduino_pins_have_the_names_on_the_board() {
        let names = |id: &str, pins: &[u8]| pins.iter().map(|p| by_id(id).unwrap().pin(*p)).collect::<Vec<_>>().join(" ");
        assert_eq!(names("arduino-uno", &[0, 13, 14, 19]), "D0 D13 A0 A5");
        assert_eq!(names("arduino-nano", &[20, 21]), "A6 A7");
        assert_eq!(names("arduino-mega", &[53, 54, 69]), "D53 A0 A15");
        assert_eq!(names("arduino-due", &[65, 66, 67, 68, 74]), "A11 DAC0 DAC1 CANRX MISO");
        assert_eq!(names("arduino-zero", &[14, 20, 24]), "A0 SDA SCK");
        assert_eq!(names("arduino-nano-esp32", &[13, 17, 24]), "D13 A0 A7");
        assert_eq!(names("esp32-devkit-v1", &[13]), "GPIO13");
        let nano = by_id("arduino-nano-esp32").unwrap();
        assert_eq!((nano.on_chip(2), nano.on_chip(17), nano.on_chip(13)), (Some(5), Some(1), Some(48)));
        assert!(by_id("arduino-uno").unwrap().pin_named("GPIO5").is_none());
        for (id, core) in [("arduino-uno", "arduino:avr"), ("arduino-due", "arduino:sam"), ("esp32-c3-supermini", "esp32:esp32"), ("esp32-devkit-v1", "esp32:esp32")] {
            assert_eq!(by_id(id).unwrap().core(), core);
        }
    }
}
