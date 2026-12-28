//! Finds which GPIOs a project uses and flags wiring that will not work.

use crate::board::{Board, Chip};
use crate::source::{LineIndex, arguments, mask};
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Output,
    Pwm,
    Servo,
    Dac,
    Input,
    InputPull,
    Analog,
    Touch,
    I2c,
    Spi,
    Uart,
    /// Used in a way the scanner cannot classify.
    Other,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Output => "output",
            Role::Pwm => "PWM",
            Role::Servo => "servo",
            Role::Dac => "DAC",
            Role::Input => "input",
            Role::InputPull => "input, pull resistor",
            Role::Analog => "analog in",
            Role::Touch => "touch",
            Role::I2c => "I2C",
            Role::Spi => "SPI",
            Role::Uart => "UART",
            Role::Other => "GPIO",
        }
    }

    fn drives(self) -> bool {
        matches!(self, Role::Output | Role::Pwm | Role::Servo | Role::Dac)
    }
}

/// A source range on one line. Zero-based, in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub path: PathBuf,
    pub line: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug)]
pub struct PinUse {
    pub gpio: u8,
    /// The constant naming this pin, when the code uses one.
    pub name: Option<String>,
    pub role: Role,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub gpio: u8,
    pub severity: Severity,
    pub message: String,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub uses: Vec<PinUse>,
    pub issues: Vec<Issue>,
    pub wireless: bool,
    /// The (SDA, SCL) pins of each I2C bus the code starts.
    pub i2c: Vec<(u8, u8)>,
    /// Numbers kept in arrays, such as `const int MOTOR[] = {16, 17};`. They may be pins,
    /// which the scanner cannot tell.
    pub listed: Vec<u8>,
}

impl Report {
    /// A short label for a pin: the name the code gives it, or its role.
    pub fn label(&self, gpio: u8) -> Option<String> {
        let mut uses = self.uses.iter().filter(|u| u.gpio == gpio).peekable();
        let first = uses.peek()?.role;
        Some(uses.find_map(|u| u.name.clone()).unwrap_or_else(|| first.label().into()))
    }

    pub fn severity(&self, gpio: u8) -> Option<Severity> {
        self.issues.iter().filter(|i| i.gpio == gpio).map(|i| i.severity).min()
    }
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).unwrap());
    };
}
re!(DEFINE, r"(?m)^[ \t]*#[ \t]*define[ \t]+(\w+)[ \t]+\(?(?:GPIO_NUM_)?(\d+|A\d+|D\d+|DAC\d|LED_BUILTIN|SDA|SCL|SCK|MISO|MOSI|SS)\)?[ \t]*\r?$");
re!(CONSTANT, r"\b(?:const|constexpr|static|int|u?int8_t|u?int16_t|u?int32_t|byte|short|gpio_num_t)\b[^;(){}=\n]*?\b(\w+)\s*=\s*(?:GPIO_NUM_)?(\d+|A\d+|D\d+|DAC\d|LED_BUILTIN|SDA|SCL|SCK|MISO|MOSI|SS)\s*[;,]");
// The rest of `const int LEFT = 34, RIGHT = 35;`.
re!(ALSO, r"^\s*(\w+)\s*=\s*(?:GPIO_NUM_)?(\d+|A\d+|D\d+|DAC\d|LED_BUILTIN|SDA|SCL|SCK|MISO|MOSI|SS)\s*[;,]");
re!(CALL, r"(?:\b(\w+)\s*(?:\.|->)\s*)?\b(pinMode|digitalWrite|digitalRead|analogWrite|analogRead|analogReadMilliVolts|dacWrite|touchRead|ledcAttach|ledcAttachPin|ledcWriteTone|tone|pulseIn|digitalPinToInterrupt|neopixelWrite|rgbLedWrite|shiftOut|shiftIn|gpio_set_direction|gpio_set_level|gpio_get_level|attach|begin|setPins)\s*\(");
re!(RUST_GPIO, r"\bGPIO(\d+)\b");
// Starting I2C on the board's own pins, directly or through a library.
re!(I2C_DEFAULT, r"\bWire\s*\.\s*begin\s*\(\s*\)");
re!(SENSOR_LIBRARY, r"<Adafruit_MPU6050\.h>");
re!(TEXT_LIBRARY, r"<LiquidCrystal_I2C\.h>");
re!(DISPLAY_LIBRARY, r"<Adafruit_SSD1306\.h>");
re!(DISPLAY, r"\bAdafruit_SSD1306\s*(?:\w+\s*)?\(");
re!(ARRAY, r"\b(?:int|u?int8_t|byte|gpio_num_t)\s+\w+\s*\[\w*\]\s*=\s*\{([^{}]*)\}");
// Stepper libraries take their pins when they are made: the first number is the kind of
// connection, or the steps of a turn.
re!(STEPPER, r"\b(?:AccelStepper|Stepper)\s+\w+\s*[({]");
// The number of LEDs, then the pin. FastLED names the kind of LED first.
re!(NEOPIXEL, r"\bAdafruit_NeoPixel\s+\w+\s*[({]");
re!(FASTLED, r"\baddLeds\s*<\s*\w+\s*,\s*(\w+)");
// All its arguments are pins.
re!(TEXT_DISPLAY, r"\bLiquidCrystal\s+\w+\s*[({]");
// A bus under a name of its own.
re!(BUS, r"\bTwoWire\s+(\w+)");
re!(WIRELESS, r"\b(?:WiFi|esp_now_\w+|esp_wifi_\w+|esp_radio|esp_wifi)\b|<(?:WiFi|esp_now|esp_wifi)\w*\.h>");

/// Scans C++ and Rust sources. Named constants resolve across files, so pins
/// kept in a `config.h` are found too.
/// What the ESP32-CAM connects to its camera.
const CAMERA_PINS: [u8; 15] = [0, 5, 18, 19, 21, 22, 23, 25, 26, 27, 32, 34, 35, 36, 39];

/// The pin that code means by a number or by one of the names that Arduino gives its boards.
fn number(text: &str, board: &Board) -> Option<u8> {
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        return text.parse().ok();
    }
    // On other boards these depend on the core, except for the bus that `analyze` looks after.
    if !board.is_arduino() {
        return None;
    }
    let (sda, scl) = board.default_i2c();
    let [sck, miso, mosi, ss] = board.default_spi();
    match text {
        "LED_BUILTIN" => match board.led {
            crate::board::Led::Plain { gpio, .. } => Some(gpio),
            _ => None,
        },
        "SDA" => Some(sda),
        "SCL" => Some(scl),
        "SCK" => Some(sck),
        "MISO" => Some(miso),
        "MOSI" => Some(mosi),
        "SS" => Some(ss),
        _ if text.starts_with(['A', 'D']) => board.pin_named(text),
        _ => None,
    }
}

pub fn analyze(files: &[(PathBuf, String)], board: &Board) -> Report {
    let masked: Vec<(&Path, &str, String)> =
        files.iter().map(|(p, s)| (p.as_path(), s.as_str(), mask(s))).collect();

    let mut global: HashMap<String, u8> = HashMap::new();
    let mut local: Vec<HashMap<String, u8>> = Vec::new();
    for (_, _, m) in &masked {
        let mut names = HashMap::new();
        for c in DEFINE.captures_iter(m).chain(CONSTANT.captures_iter(m)) {
            if let Some(n) = number(&c[2], board) {
                names.insert(c[1].to_string(), n);
                global.entry(c[1].to_string()).or_insert(n);
            }
        }
        for c in CONSTANT.find_iter(m) {
            let mut at = c.end();
            while m[..at].ends_with(',')
                && let Some(c) = ALSO.captures(&m[at..])
            {
                if let Some(n) = number(&c[2], board) {
                    names.insert(c[1].to_string(), n);
                    global.entry(c[1].to_string()).or_insert(n);
                }
                at += c[0].len();
            }
        }
        local.push(names);
    }

    let own: HashSet<&str> = masked.iter().flat_map(|(_, _, m)| BUS.captures_iter(m)).map(|c| c.get(1).unwrap().as_str()).collect();
    let is_bus = |name: &str| name.starts_with("Wire") || own.contains(name);

    let mut report = Report::default();
    let mut i2c = Vec::new();
    // Pins with an interrupt where the chip has none.
    let mut barred: Vec<u8> = Vec::new();
    // Buses with pins in the code, even where the scanner cannot tell which.
    let mut given: HashSet<String> = HashSet::new();
    for ((path, src, m), names) in masked.iter().zip(&local) {
        report.wireless |= WIRELESS.is_match(m);
        let index = LineIndex::new(src);
        let is_rust = path.extension().is_some_and(|e| e == "rs");
        let mut add = |range: std::ops::Range<usize>, gpio: u8, name: Option<String>, role| {
            let (line, start) = index.position(range.start);
            let (_, end) = index.position(range.end);
            report.uses.push(PinUse {
                gpio,
                name,
                role,
                span: Span { path: path.to_path_buf(), line, start, end },
            });
        };

        if is_rust {
            for c in RUST_GPIO.captures_iter(m) {
                let whole = c.get(0).unwrap();
                if let Ok(n) = c[1].parse::<u8>() {
                    add(whole.range(), n, rust_binding(m, whole.start()), rust_role(m, whole.start()));
                }
            }
            continue;
        }

        for c in CALL.captures_iter(m) {
            let args = arguments(m, c.get(0).unwrap().end());
            let object = c.get(1).map(|o| o.as_str());
            let func = &c[2];
            let mut bus = Vec::new();
            let i2c_object = object.filter(|o| is_bus(o));
            if let Some(o) = i2c_object.filter(|_| matches!(func, "begin" | "setPins") && args.len() >= 2) {
                given.insert(o.to_string());
            }
            for (i, mut role) in roles(object, func, &args, m, i2c_object.is_some()) {
                // A timer switches the pin, so it needs no PWM.
                if func == "tone" && !board.chip.is_esp() {
                    role = Role::Output;
                }
                // Here a small number is the number of the analog input.
                let input = |n: u8| if role == Role::Analog && !board.chip.is_esp() && n < board.analog().1 { n + board.analog().0 } else { n };
                let Some(range) = args.get(i) else { continue };
                let text = m[range.clone()].trim_start_matches("GPIO_NUM_");
                if let Some(n) = number(text, board) {
                    let n = input(n);
                    add(range.clone(), n, None, role);
                    bus.push(n);
                    barred.extend((func == "digitalPinToInterrupt" && !board.interrupt(n)).then_some(n));
                } else if let Some(n) = names.get(text).or_else(|| global.get(text)) {
                    let n = input(*n);
                    add(range.clone(), n, Some(text.to_string()), role);
                    bus.push(n);
                    barred.extend((func == "digitalPinToInterrupt" && !board.interrupt(n)).then_some(n));
                } else if role == Role::I2c && matches!(text, "SDA" | "SCL") {
                    // The Arduino core defines these for every board.
                    let (sda, scl) = board.default_i2c();
                    let n = if text == "SDA" { sda } else { scl };
                    add(range.clone(), n, Some(text.to_string()), role);
                    bus.push(n);
                }
            }
            if let [sda, scl] = bus[..]
                && i2c_object.is_some()
            {
                i2c.push((sda, scl));
            }
        }
    }
    for ((path, src, m), names) in masked.iter().zip(&local) {
        let index = LineIndex::new(src);
        let after = |re: &Regex, n| re.find_iter(m).flat_map(|c| arguments(m, c.end()).into_iter().skip(1).take(n)).collect::<Vec<_>>();
        let fast = FASTLED.captures_iter(m).map(|c| c.get(1).unwrap().range());
        let texts = TEXT_DISPLAY.find_iter(m).flat_map(|c| arguments(m, c.end()));
        for range in after(&STEPPER, 4).into_iter().chain(after(&NEOPIXEL, 1)).chain(fast).chain(texts) {
            let text = m[range.clone()].trim_start_matches("GPIO_NUM_");
            let named = names.get(text).or_else(|| global.get(text)).copied();
            let Some(gpio) = number(text, board).or(named) else { continue };
            let ((line, start), (_, end)) = (index.position(range.start), index.position(range.end));
            let name = named.map(|_| text.to_string());
            report.uses.push(PinUse { gpio, name, role: Role::Output, span: Span { path: path.to_path_buf(), line, start, end } });
        }
    }
    // Without pins of its own, `Wire` gets the board's usual ones.
    let find = |re: &Regex| masked.iter().find_map(|(p, s, m)| re.find(m).map(|f| (p.to_path_buf(), LineIndex::new(s), f.range())));
    let started = find(&I2C_DEFAULT).filter(|_| !given.contains("Wire"));
    // Otherwise a library may start it, unless the sketch shows that it uses another bus or SPI.
    let guess = || {
        if !i2c.is_empty() || !given.is_empty() || !own.is_empty() {
            return None;
        }
        let on_wire = || masked.iter().filter_map(|(_, _, m)| display_on_wire(m)).reduce(|a, b| a || b).unwrap_or(true);
        find(&SENSOR_LIBRARY).or_else(|| find(&TEXT_LIBRARY)).or_else(|| find(&DISPLAY_LIBRARY).filter(|_| on_wire()))
    };
    if let Some((path, index, range)) = started.or_else(guess) {
        let ((line, start), (_, end)) = (index.position(range.start), index.position(range.end));
        let (sda, scl) = board.default_i2c();
        i2c.push((sda, scl));
        for (gpio, name) in [(sda, "SDA"), (scl, "SCL")] {
            let span = Span { path: path.clone(), line, start, end };
            report.uses.push(PinUse { gpio, name: Some(name.into()), role: Role::I2c, span });
        }
    }
    let numbers = |list: &str| list.split(',').filter_map(|n| n.trim().trim_start_matches("GPIO_NUM_").parse().ok()).collect::<Vec<u8>>();
    report.listed = masked.iter().flat_map(|(_, _, m)| ARRAY.captures_iter(m).flat_map(|c| numbers(&c[1])).collect::<Vec<_>>()).collect();
    report.i2c = i2c;
    report.issues = lint(&report.uses, report.wireless, files.iter().any(|f| f.1.contains("esp_camera.h")), board);
    for u in &report.uses {
        if barred.contains(&u.gpio) && !report.issues.iter().any(|i| i.gpio == u.gpio && i.message.contains("attachInterrupt")) {
            let able: Vec<String> = board.pads().filter_map(|p| match p { crate::board::Pad::Io(n) if board.interrupt(n) => Some(board.pin(n)), _ => None }).collect();
            let message = format!("{} has no interrupt on the {}, so attachInterrupt does nothing. {}", board.pin(u.gpio), board.name,
                if able.len() > 6 { "Use another pin.".into() } else { format!("Use {}.", able.join(", ")) });
            report.issues.push(Issue { gpio: u.gpio, severity: Severity::Error, message, span: u.span.clone() });
        }
    }
    report.issues.sort_by_key(|i| (i.severity, i.gpio));
    report
}

/// Whether a display made here is on `Wire`, if one is made here. The other
/// forms of its constructor name another bus, or the pins of an SPI display.
fn display_on_wire(m: &str) -> Option<bool> {
    let made = DISPLAY.find_iter(m).map(|d| arguments(m, d.end()));
    made.map(|args| args.len() < 3 || m[args[2].clone()].ends_with("&Wire")).reduce(|a, b| a || b)
}

/// Which arguments of a call are pins, and what the call does with them.
fn roles(obj: Option<&str>, func: &str, args: &[std::ops::Range<usize>], m: &str, is_bus: bool) -> Vec<(usize, Role)> {
    let arg = |i: usize| args.get(i).map(|r| &m[r.clone()]).unwrap_or("");
    match func {
        // `attach` and `begin` belong to so many classes that only the
        // well-known shapes are read as pins.
        "attach" => return if obj.is_some() && args.len() != 2 || args.len() == 1 {
            vec![(0, Role::Servo)]
        } else {
            vec![]
        },
        "begin" | "setPins" => {
            let obj = obj.unwrap_or("");
            return if is_bus && args.len() >= 2 {
                vec![(0, Role::I2c), (1, Role::I2c)]
            } else if obj.starts_with("SPI") && args.len() >= 3 {
                (0..args.len().min(4)).map(|i| (i, Role::Spi)).collect()
            } else if obj.starts_with("Serial") && args.len() >= 4 {
                vec![(2, Role::Uart), (3, Role::Uart)]
            } else {
                vec![]
            };
        }
        _ if obj.is_some() => return vec![],
        "shiftOut" => return vec![(0, Role::Output), (1, Role::Output)],
        "shiftIn" => return vec![(0, Role::Input), (1, Role::Output)],
        _ => {}
    }
    let role = match func {
        "pinMode" => match arg(1) {
            "OUTPUT" | "OUTPUT_OPEN_DRAIN" => Role::Output,
            "INPUT_PULLUP" | "INPUT_PULLDOWN" => Role::InputPull,
            "INPUT" => Role::Input,
            _ => Role::Other,
        },
        "gpio_set_direction" => {
            if arg(1).contains("OUTPUT") { Role::Output } else { Role::Input }
        }
        "digitalWrite" | "gpio_set_level" | "neopixelWrite" | "rgbLedWrite" => Role::Output,
        "analogWrite" | "ledcAttach" | "ledcAttachPin" | "ledcWriteTone" | "tone" => Role::Pwm,
        "analogRead" | "analogReadMilliVolts" => Role::Analog,
        "dacWrite" => Role::Dac,
        "touchRead" => Role::Touch,
        _ => Role::Input,
    };
    vec![(0, role)]
}

fn rust_statement(m: &str, at: usize) -> &str {
    let start = m[..at].rfind([';', '{', '}']).map_or(0, |i| i + 1);
    &m[start..at]
}

fn rust_role(m: &str, at: usize) -> Role {
    let before = rust_statement(m, at);
    [
        ("Output::new", Role::Output),
        ("InputConfig", Role::Input),
        ("Input::new", Role::Input),
        ("AdcPin", Role::Analog),
        ("enable_pin", Role::Analog),
        ("with_sda", Role::I2c),
        ("with_scl", Role::I2c),
        ("with_mosi", Role::Spi),
        ("with_miso", Role::Spi),
        ("with_sck", Role::Spi),
        ("with_tx", Role::Uart),
        ("with_rx", Role::Uart),
    ]
    .iter()
    .filter_map(|(pat, role)| before.rfind(pat).map(|i| (i, *role)))
    .max_by_key(|(i, _)| *i)
    .map_or(Role::Other, |(_, r)| r)
}

fn rust_binding(m: &str, at: usize) -> Option<String> {
    let s = rust_statement(m, at).trim_start().strip_prefix("let ")?.trim_start();
    let s = s.strip_prefix("mut ").unwrap_or(s).trim_start();
    let name: String = s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (!name.is_empty()).then_some(name)
}

fn lint(uses: &[PinUse], wireless: bool, camera: bool, board: &Board) -> Vec<Issue> {
    let chip = board.chip;
    let mut issues: Vec<Issue> = Vec::new();
    let mut by_pin: BTreeMap<u8, Vec<&PinUse>> = BTreeMap::new();
    for u in uses {
        by_pin.entry(u.gpio).or_default().push(u);
    }

    for (gpio, uses) in &by_pin {
        let gpio = *gpio;
        let name = board.pin(gpio);
        let mut report = |u: &PinUse, severity, message: String| {
            // One pin is often touched on many lines; say each thing once.
            if !issues.iter().any(|i| i.gpio == gpio && i.message == message) {
                issues.push(Issue { gpio, severity, message, span: u.span.clone() });
            }
        };
        let first = uses[0];

        if !board.has_pin(gpio) {
            report(first, Severity::Error, format!("{name} does not exist on the {}.", if board.is_arduino() { board.name } else { chip.name() }));
            continue;
        }
        if board.flash(gpio) {
            report(first, Severity::Error, format!(
                "{name} is wired to the module's flash chip. Using it crashes the board."));
            continue;
        }
        for u in uses {
            if board.input_only(gpio) && (u.role.drives() || u.role == Role::I2c) {
                report(u, Severity::Error, format!(
                    "{name} is input-only, so it cannot drive anything. Move this to another pin."));
            }
            if board.input_only(gpio) && u.role == Role::InputPull {
                report(u, Severity::Error, format!(
                    "{name} has no internal pull resistor. Add an external one or use another pin."));
            }
            if chip.is_avr() && board.input_only(gpio) && u.role == Role::Input {
                report(u, Severity::Error, format!("{name} only works with analogRead. Move this to another pin."));
            }
            if u.role == Role::Pwm && !chip.is_esp() && !board.pwm(gpio) && !board.dac(gpio) && !board.input_only(gpio) {
                let able: Vec<String> = board.pads().filter_map(|p| match p { crate::board::Pad::Io(n) if board.pwm(n) => Some(n), _ => None })
                    .collect::<std::collections::BTreeSet<_>>().into_iter().map(|n| board.pin(n)).collect();
                report(u, Severity::Warning, format!("{name} has no PWM, so analogWrite only switches it on or off. Use {}.", able.join(", ")));
            }
            match (u.role, board.adc(gpio)) {
                (Role::Analog, None) => report(u, Severity::Error, format!(
                    "{name} has no ADC, so analogRead will not work. {}", adc_hint(board))),
                (Role::Analog, Some((2, _))) if chip == Chip::Esp32C3 => report(u, Severity::Warning, format!(
                    "{name} is on ADC2, which is unreliable on the ESP32-C3. {}", adc_hint(board))),
                (Role::Analog, Some((2, _))) if wireless => report(u, Severity::Error, format!(
                    "{name} is on ADC2, which WiFi takes over. Readings fail while WiFi is on. {}",
                    adc_hint(board))),
                _ => {}
            }
            if u.role == Role::Dac && !board.dac(gpio) {
                report(u, Severity::Error, match chip {
                    Chip::Esp32 => format!("{name} has no DAC. Use GPIO25 or GPIO26."),
                    _ if !chip.is_esp() => "dacWrite is only for the ESP32.".into(),
                    _ => format!("The {} has no DAC. Use PWM with a low-pass filter.", chip.name()),
                });
            }
            if u.role == Role::Touch && !board.touch(gpio) {
                report(u, Severity::Error, format!("{name} is not touch-capable."));
            }
        }

        // The board's own LED already accounts for its strapping resistor.
        let onboard_led = match board.led {
            crate::board::Led::Plain { gpio: g, .. } | crate::board::Led::Rgb(g) => g == gpio,
            crate::board::Led::None => false,
        };
        if let Some(why) = board.strapping(gpio).filter(|_| !onboard_led) {
            report(first, Severity::Warning, format!("{name} is a strapping pin: {why}."));
        }
        if board.has_camera() && CAMERA_PINS.contains(&gpio) && camera {
            report(first, Severity::Error, format!("{name} belongs to the camera of this board. Use GPIO13 or GPIO14, or GPIO2, 12 or 15 with care."));
        }
        let (tx, rx) = board.uart(gpio);
        if (tx || rx) && uses.iter().any(|u| u.role != Role::Uart) {
            let line = if tx { "TX" } else { "RX" };
            report(first, Severity::Warning, if board.is_arduino() {
                format!("{name} is the serial line to the computer ({line}). It moves with every Serial.print, and what is wired to it can block uploads.")
            } else {
                format!("{name} carries the UART0 {line} signal, which prints the boot log and can block uploads.")
            });
        }
        let usb = board.usb(gpio);
        if usb.0 || usb.1 {
            report(first, Severity::Warning, format!(
                "{name} is a USB data line. Using it disconnects the board's native USB port."));
        }

        let mut names: Vec<(&str, &PinUse)> = Vec::new();
        for u in uses {
            if let Some(n) = u.name.as_deref()
                && !names.iter().any(|(m, _)| *m == n)
            {
                names.push((n, u));
            }
        }
        // Rust moves peripherals, so the compiler already rejects double use.
        let is_rust = first.span.path.extension().is_some_and(|e| e == "rs");
        if let [(a, _), (b, second), ..] = names[..]
            && !is_rust
        {
            report(second, Severity::Error, format!("{a} and {b} are both assigned to {name}."));
        }
    }
    issues.sort_by_key(|i| (i.severity, i.gpio));
    issues
}

fn adc_hint(board: &Board) -> String {
    let (first, count) = board.analog();
    match board.chip {
        _ if count > 0 => format!("Use {} to {}.", board.pin(first), board.pin(first + count - 1)),
        Chip::Esp32 => "Use GPIO32-39.".into(),
        Chip::Esp32S3 => "Use GPIO1-10.".into(),
        _ => "Use GPIO0-4.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;

    fn run(board: &str, src: &str) -> Report {
        analyze(&[("main.cpp".into(), src.into())], by_id(board).unwrap())
    }
    fn messages(r: &Report) -> Vec<&str> {
        r.issues.iter().map(|i| i.message.as_str()).collect()
    }

    #[test]
    fn stepper_libraries_name_their_pins() {
        let r = run("esp32-devkit-v1", "#define N 8\nconst int LEDS = 5; Adafruit_NeoPixel strip(N, LEDS, NEO_GRB); void setup() { FastLED.addLeds<WS2812B, 18, GRB>(leds, 60); }");
        assert_eq!(r.uses.iter().map(|u| u.gpio).collect::<Vec<_>>(), [5, 18]);
        let r = run("esp32-devkit-v1", "const int STEP = 26, DIR = 27; AccelStepper a(AccelStepper::DRIVER, STEP, DIR); Stepper b(2048, 16, 17, 5, 18);");
        let found: Vec<_> = r.uses.iter().map(|u| (u.gpio, u.role)).collect();
        assert_eq!(found, [26, 27, 16, 17, 5, 18].map(|g| (g, Role::Output)));
        assert_eq!(run("esp32-devkit-v1", "const int P[] = {16, 17 , GPIO_NUM_18}; float k[2] = {1, 2};").listed, [16, 17, 18]);
    }

    #[test]
    fn text_displays_name_their_pins() {
        let r = run("esp32-devkit-v1", "const int rs = 16, en = 17, d4 = 18; LiquidCrystal lcd(rs, en, d4, 19, 21, 22);");
        assert_eq!(r.uses.iter().map(|u| u.gpio).collect::<Vec<_>>(), [16, 17, 18, 19, 21, 22]);
        assert!(r.uses.iter().all(|u| u.role == Role::Output) && r.i2c.is_empty());
        assert_eq!(run("esp32-devkit-v1", "#include <LiquidCrystal_I2C.h>\nLiquidCrystal_I2C lcd(0x27, 16, 2);").i2c, [(21, 22)]);
    }

    #[test]
    fn shifting_names_its_pins() {
        let r = run("esp32-devkit-v1", "const int DATA = 23; void f() { shiftOut(DATA, 18, MSBFIRST, 5); int v = shiftIn(19, 18, MSBFIRST); }");
        let found: Vec<_> = r.uses.iter().map(|u| (u.gpio, u.role)).collect();
        assert_eq!(found, [(23, Role::Output), (18, Role::Output), (19, Role::Input), (18, Role::Output)]);
    }

    #[test]
    fn pins_declared_together_are_all_found() {
        let r = run("esp32-devkit-v1", "const int LEFT = 34,\n  MID = GPIO_NUM_35, RIGHT = 32;\nvoid f(int a = 4, int b = 5) { analogRead(LEFT); analogRead(MID); analogRead(RIGHT); }");
        let found: Vec<_> = r.uses.iter().map(|u| (u.gpio, u.name.clone().unwrap())).collect();
        assert_eq!(found, [(34, "LEFT".to_string()), (35, "MID".into()), (32, "RIGHT".into())]);
    }

    #[test]
    fn resolves_names_and_positions() {
        let r = run("esp32-devkit-v1", "const int LED = 4;\n  pinMode(LED, OUTPUT);\n");
        assert_eq!(r.uses.len(), 1);
        assert_eq!((r.uses[0].gpio, r.uses[0].role), (4, Role::Output));
        assert_eq!((r.uses[0].span.line, r.uses[0].span.start, r.uses[0].span.end), (1, 10, 13));
        assert_eq!(r.label(4).as_deref(), Some("LED"));
        assert!(r.issues.is_empty());
    }

    #[test]
    fn names_resolve_across_files() {
        let files = [
            ("config.h".into(), "#define MOTOR 34 // left motor\n".into()),
            ("main.cpp".into(), "analogWrite(MOTOR, 10);".into()),
        ];
        let r = analyze(&files, by_id("esp32-devkit-v1").unwrap());
        assert!(messages(&r)[0].contains("input-only"));
        assert_eq!(r.issues[0].span.path, PathBuf::from("main.cpp"));
    }

    #[test]
    fn adc2_only_matters_with_wifi() {
        assert!(run("esp32-devkit-v1", "analogRead(27);").issues.is_empty());
        let r = run("esp32-devkit-v1", "#include <WiFi.h>\nanalogRead(27);");
        assert!(messages(&r)[0].contains("ADC2"));
        let r = run("esp32-devkit-v1", "// WiFi later\nanalogRead(27);");
        assert!(r.issues.is_empty(), "comments are not code");
    }

    #[test]
    fn same_pin_depends_on_the_chip() {
        assert!(messages(&run("esp32-devkitc-v4", "pinMode(6, OUTPUT);"))[0].contains("flash"));
        assert!(run("esp32-c3-devkitm-1", "pinMode(6, OUTPUT);").issues.is_empty());
        assert!(messages(&run("esp32-c3-devkitm-1", "pinMode(25, OUTPUT);"))[0].contains("does not exist"));
    }

    #[test]
    fn the_pins_of_the_camera_are_not_free() {
        let cam = crate::board::by_id("esp32-cam").unwrap();
        let said = |code: &str| messages(&analyze(&[("a.cpp".into(), code.into())], cam)).join("; ");
        assert!(said("#include \"esp_camera.h\"\nvoid setup() { pinMode(26, OUTPUT); }").contains("belongs to the camera"));
        assert_eq!(said("void setup() { pinMode(26, OUTPUT); }"), "");
        assert_eq!(said("#include \"esp_camera.h\"\nvoid setup() { pinMode(13, OUTPUT); }"), "");
    }

    #[test]
    fn detects_double_assignment_and_strapping() {
        let r = run("esp32-devkit-v1", "#define A 12\n#define B 12\npinMode(A,OUTPUT);pinMode(A,OUTPUT);pinMode(B,INPUT);");
        assert_eq!(r.issues.len(), 2, "{:?}", messages(&r));
        assert!(messages(&r)[0].contains("A and B"));
        assert!(messages(&r)[1].contains("strapping"));
    }

    #[test]
    fn buses_and_servos() {
        let r = run("esp32-devkit-v1",
            "Wire.begin(21, 22); Serial2.begin(9600, SERIAL_8N1, 16, 17); arm.attach(13); SPI.begin(18,19,23,5); radio.begin(3,4); Serial.begin(115200);");
        let got: Vec<_> = r.uses.iter().map(|u| (u.gpio, u.role)).collect();
        assert_eq!(got, [(21, Role::I2c), (22, Role::I2c), (16, Role::Uart), (17, Role::Uart),
            (13, Role::Servo), (18, Role::Spi), (19, Role::Spi), (23, Role::Spi), (5, Role::Spi)]);
    }

    #[test]
    fn i2c_pins_come_from_the_code_or_the_board() {
        let i2c = |board: &str, src: &str| run(board, src).i2c;
        assert_eq!(i2c("esp32-devkit-v1", "const int D = 25; Wire.begin(D, 26); Wire.beginTransmission(8);"), [(25, 26)]);
        assert_eq!(i2c("esp32-s3-devkitc-1", "Wire.begin(SDA, SCL);"), [(8, 9)]);
        assert_eq!(i2c("xiao-esp32s3", "Wire.begin();"), [(5, 6)]);
        assert_eq!(i2c("esp32-devkit-v1", "Wire.setPins(4, 5); Wire.begin();"), [(4, 5)]);
        // The library starts the bus itself.
        let r = run("esp32-devkit-v1", "#include <Adafruit_SSD1306.h>\n");
        assert_eq!((r.i2c.as_slice(), r.label(22).as_deref()), (&[(21, 22)][..], Some("SCL")));
        assert!(messages(&run("esp32-devkit-v1", "Wire.begin(34, 22);"))[0].contains("input-only"));
        assert!(i2c("esp32-devkit-v1", "Serial.begin(9600);").is_empty());
    }

    #[test]
    fn a_second_i2c_bus_does_not_hide_the_first() {
        let i2c = |src: &str| run("esp32-devkit-v1", src).i2c;
        let both = i2c("Wire.begin(); Wire1.begin(25, 26);");
        assert!(both.len() == 2 && both.contains(&(21, 22)) && both.contains(&(25, 26)), "{both:?}");
        // Pins that the scanner cannot read are still not the usual ones.
        assert!(i2c("Wire.begin(pins[0], pins[1]); Wire.begin();").is_empty());
    }

    #[test]
    fn a_library_is_no_proof_of_the_usual_i2c_pins() {
        let with = |code: &str| run("esp32-devkit-v1", &format!("#include <Adafruit_SSD1306.h>\n{code}"));
        for spi in ["&SPI, 4, 16, 5", "23, 18, 4, 16, 5"] {
            let r = with(&format!("Adafruit_SSD1306 d(128, 64, {spi}); const int relay = 21; void setup() {{ pinMode(relay, OUTPUT); }}"));
            assert!(r.i2c.is_empty() && r.issues.is_empty(), "{:?}", messages(&r));
        }
        assert_eq!(with("Adafruit_SSD1306 d(128, 64, &Wire, -1);").i2c, [(21, 22)]);
        assert_eq!(with("#define D 25\nTwoWire bus = TwoWire(0); void setup() { bus.begin(D, 26, 100000); }").i2c, [(25, 26)]);
        assert!(with("TwoWire bus(1); void setup() { bus.begin(pins[0], pins[1]); }").i2c.is_empty());
    }

    #[test]
    fn ticker_attach_is_not_a_servo() {
        let r = run("esp32-devkit-v1", "const int period = 5; ticker.attach(period, onTick);");
        assert!(r.uses.is_empty());
    }

    #[test]
    fn rust_sources() {
        let src = "let mut led = Output::new(peripherals.GPIO8, Level::High, OutputConfig::default());\nlet b = Input::new(peripherals.GPIO9, InputConfig::default());";
        let r = analyze(&[("main.rs".into(), src.into())], by_id("esp32-c3-devkitm-1").unwrap());
        assert_eq!(r.uses[0].name.as_deref(), Some("led"));
        assert_eq!(r.uses[0].role, Role::Output);
        assert_eq!(r.uses[1].role, Role::Input);
        assert_eq!(r.issues.len(), 1, "GPIO8 is the onboard LED, GPIO9 straps");
    }
}
