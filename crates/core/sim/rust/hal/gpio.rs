use crate::peripherals::PINS;
use crate::private::Sealed;
use core::convert::Infallible;
use core::marker::PhantomData;
use embedded_hal::digital;
use solder_runtime as chip;

#[cfg(feature = "unstable")]
pub use flex::{Flex, Io};
#[cfg(not(feature = "unstable"))]
use flex::Flex;

/// Numbered as in `solder-runtime`.
#[cfg(feature = "unstable")]
#[derive(Debug, Eq, PartialEq, Copy, Clone, Hash)]
pub enum Event {
    RisingEdge = 1,
    FallingEdge = 2,
    AnyEdge = 3,
    LowLevel = 4,
    HighLevel = 5,
}

#[derive(Debug, Eq, PartialEq, Copy, Clone, Hash)]
pub enum Level {
    Low,
    High,
}

impl core::ops::Not for Level {
    type Output = Self;
    fn not(self) -> Self {
        (!bool::from(self)).into()
    }
}
impl From<bool> for Level {
    fn from(val: bool) -> Self {
        if val { Self::High } else { Self::Low }
    }
}
impl From<Level> for bool {
    fn from(level: Level) -> bool {
        level == Level::High
    }
}
impl Sealed for Level {}

#[derive(Debug, Eq, PartialEq, Copy, Clone, Hash)]
pub enum Pull {
    None,
    Up,
    Down,
}

/// Accepted, but the simulated pins are all equally strong.
#[derive(Debug, Eq, PartialEq, Copy, Clone, Hash, PartialOrd, Ord)]
pub enum DriveStrength {
    _5mA = 0,
    _10mA = 1,
    _20mA = 2,
    _40mA = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriveMode {
    PushPull,
    OpenDrain,
}

pub trait Pin: Sealed {
    fn number(&self) -> u8;

    fn degrade<'d>(self) -> AnyPin<'d>
    where
        Self: Sized + 'd,
    {
        AnyPin { pin: self.number(), _lifetime: PhantomData }
    }
}

#[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as an input pin")]
pub trait InputPin: Pin {}

#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as an output",
    note = "GPIO34 to GPIO39 of the ESP32 are inputs only. Use another pin."
)]
pub trait OutputPin: Pin {}

/// Any pin, chosen while the program runs.
#[derive(Debug)]
pub struct AnyPin<'lt> {
    pub(crate) pin: u8,
    _lifetime: PhantomData<&'lt mut ()>,
}

impl AnyPin<'_> {
    /// # Safety
    /// Two owners of one pin can disturb each other.
    #[track_caller]
    pub unsafe fn steal(pin: u8) -> Self {
        assert!(PINS.contains(&pin), "Pin {pin} does not exist");
        Self { pin, _lifetime: PhantomData }
    }
    /// # Safety
    /// As for `steal`.
    pub unsafe fn clone_unchecked(&self) -> Self {
        Self { pin: self.pin, _lifetime: PhantomData }
    }
    pub fn reborrow(&mut self) -> AnyPin<'_> {
        AnyPin { pin: self.pin, _lifetime: PhantomData }
    }
    pub fn downcast<P: Pin>(self) -> Result<P, Self>
    where
        Self: TryInto<P, Error = Self>,
    {
        self.try_into()
    }
    fn is_output(&self) -> bool {
        !(cfg!(feature = "esp32") && self.pin >= 34)
    }
}
impl Sealed for AnyPin<'_> {}
impl Pin for AnyPin<'_> {
    fn number(&self) -> u8 {
        self.pin
    }
}
impl InputPin for AnyPin<'_> {}
impl OutputPin for AnyPin<'_> {}

/// Stands for "no pin" where a driver wants one.
#[derive(Default, Clone, Copy)]
pub struct NoPin;
impl Sealed for NoPin {}
impl digital::ErrorType for NoPin {
    type Error = Infallible;
}
impl digital::OutputPin for NoPin {
    fn set_low(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutputConfig {
    drive_mode: DriveMode,
    drive_strength: DriveStrength,
    pull: Pull,
}
accessors!(OutputConfig {
    with_drive_mode drive_mode: DriveMode,
    with_drive_strength drive_strength: DriveStrength,
    with_pull pull: Pull,
});
impl Default for OutputConfig {
    fn default() -> Self {
        Self { drive_mode: DriveMode::PushPull, drive_strength: DriveStrength::_20mA, pull: Pull::None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InputConfig {
    pull: Pull,
}
accessors!(InputConfig { with_pull pull: Pull, });
impl Default for InputConfig {
    fn default() -> Self {
        Self { pull: Pull::None }
    }
}

#[derive(Debug)]
pub struct Output<'d> {
    pin: Flex<'d>,
}
impl Sealed for Output<'_> {}

impl<'d> Output<'d> {
    #[track_caller]
    pub fn new(pin: impl OutputPin + 'd, initial_level: Level, config: OutputConfig) -> Self {
        let mut this = Self { pin: Flex::new(pin) };
        this.set_level(initial_level);
        this.apply_config(&config);
        this.pin.set_output_enable(true);
        this
    }
    pub fn apply_config(&mut self, config: &OutputConfig) {
        self.pin.apply_output_config(config)
    }
    pub fn set_high(&mut self) {
        self.set_level(Level::High)
    }
    pub fn set_low(&mut self) {
        self.set_level(Level::Low)
    }
    pub fn set_level(&mut self, level: Level) {
        self.pin.set_level(level)
    }
    pub fn is_set_high(&self) -> bool {
        self.output_level() == Level::High
    }
    pub fn is_set_low(&self) -> bool {
        self.output_level() == Level::Low
    }
    pub fn output_level(&self) -> Level {
        self.pin.output_level()
    }
    pub fn toggle(&mut self) {
        self.pin.toggle();
    }
    #[cfg(feature = "unstable")]
    pub fn into_peripheral_output(self) -> interconnect::OutputSignal<'d> {
        self.pin.into_peripheral_output()
    }
    #[cfg(feature = "unstable")]
    pub fn into_flex(self) -> Flex<'d> {
        self.pin
    }
}

#[derive(Debug)]
pub struct Input<'d> {
    pin: Flex<'d>,
}
impl Sealed for Input<'_> {}

impl<'d> Input<'d> {
    pub fn new(pin: impl InputPin + 'd, config: InputConfig) -> Self {
        let mut pin = Flex::new(pin);
        pin.set_input_enable(true);
        pin.apply_input_config(&config);
        Self { pin }
    }
    pub fn is_high(&self) -> bool {
        self.level() == Level::High
    }
    pub fn is_low(&self) -> bool {
        self.level() == Level::Low
    }
    pub fn level(&self) -> Level {
        self.pin.level()
    }
    pub fn apply_config(&mut self, config: &InputConfig) {
        self.pin.apply_input_config(config)
    }
}

#[cfg(feature = "unstable")]
impl<'d> Input<'d> {
    pub fn peripheral_input(&self) -> interconnect::InputSignal<'d> {
        self.pin.peripheral_input()
    }
    pub fn listen(&mut self, event: Event) {
        self.pin.listen(event);
    }
    pub fn unlisten(&mut self) {
        self.pin.unlisten();
    }
    pub fn clear_interrupt(&mut self) {
        self.pin.clear_interrupt();
    }
    pub fn is_interrupt_set(&self) -> bool {
        self.pin.is_interrupt_set()
    }
    pub fn into_flex(self) -> Flex<'d> {
        self.pin
    }
}

mod flex {
    use super::*;

    /// A pin that can change between input and output.
    #[derive(Debug)]
    pub struct Flex<'d> {
        pin: AnyPin<'d>,
    }
    impl Sealed for Flex<'_> {}

    #[cfg_attr(not(feature = "unstable"), allow(dead_code))]
    impl<'d> Flex<'d> {
        pub fn new(pin: impl Pin + 'd) -> Self {
            let pin = pin.degrade();
            chip::init_pin(pin.pin);
            Self { pin }
        }
        pub(crate) fn gpio(&self) -> u8 {
            self.pin.pin
        }
        pub fn apply_input_config(&mut self, config: &InputConfig) {
            set_pull(&self.pin, config.pull);
        }
        pub fn set_input_enable(&mut self, enable_input: bool) {
            chip::set_input_enable(self.pin.pin, enable_input);
        }
        pub fn is_high(&self) -> bool {
            self.level() == Level::High
        }
        pub fn is_low(&self) -> bool {
            self.level() == Level::Low
        }
        pub fn level(&self) -> Level {
            chip::level(self.pin.pin).into()
        }
        pub fn apply_output_config(&mut self, config: &OutputConfig) {
            apply_output(&self.pin, config);
        }
        #[track_caller]
        pub fn set_output_enable(&mut self, enable_output: bool) {
            enable(&self.pin, enable_output);
        }
        pub fn set_high(&mut self) {
            self.set_level(Level::High)
        }
        pub fn set_low(&mut self) {
            self.set_level(Level::Low)
        }
        pub fn set_level(&mut self, level: Level) {
            chip::set_latch(self.pin.pin, level.into());
        }
        pub fn is_set_high(&self) -> bool {
            self.output_level() == Level::High
        }
        pub fn is_set_low(&self) -> bool {
            self.output_level() == Level::Low
        }
        pub fn output_level(&self) -> Level {
            chip::latch(self.pin.pin).into()
        }
        pub fn toggle(&mut self) {
            self.set_level(!self.output_level());
        }
    }

    #[cfg(feature = "unstable")]
    impl<'d> Flex<'d> {
        pub fn listen(&mut self, event: Event) {
            chip::listen(self.pin.pin, Some(event as u8));
        }
        pub fn unlisten(&mut self) {
            chip::listen(self.pin.pin, None);
        }
        pub fn is_listening(&self) -> bool {
            chip::is_listening(self.pin.pin)
        }
        pub fn clear_interrupt(&mut self) {
            chip::clear_interrupt(self.pin.pin);
        }
        pub fn is_interrupt_set(&self) -> bool {
            chip::is_interrupt_set(self.pin.pin)
        }
        pub fn peripheral_input(&self) -> interconnect::InputSignal<'d> {
            chip::set_input_enable(self.pin.pin, true);
            interconnect::InputSignal::on(Some(self.pin.pin))
        }
        pub fn into_peripheral_output(self) -> interconnect::OutputSignal<'d> {
            interconnect::OutputSignal::on(Some(self.pin.pin))
        }
        pub fn split(self) -> (interconnect::InputSignal<'d>, interconnect::OutputSignal<'d>) {
            (self.peripheral_input(), self.into_peripheral_output())
        }
    }

    #[cfg(feature = "unstable")]
    impl digital::ErrorType for Flex<'_> {
        type Error = Infallible;
    }
    #[cfg(feature = "unstable")]
    impl digital::InputPin for Flex<'_> {
        fn is_high(&mut self) -> Result<bool, Infallible> {
            Ok(Self::is_high(self))
        }
        fn is_low(&mut self) -> Result<bool, Infallible> {
            Ok(Self::is_low(self))
        }
    }
    #[cfg(feature = "unstable")]
    impl digital::OutputPin for Flex<'_> {
        fn set_low(&mut self) -> Result<(), Infallible> {
            Self::set_low(self);
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Infallible> {
            Self::set_high(self);
            Ok(())
        }
    }
    #[cfg(feature = "unstable")]
    impl digital::StatefulOutputPin for Flex<'_> {
        fn is_set_high(&mut self) -> Result<bool, Infallible> {
            Ok(Self::is_set_high(self))
        }
        fn is_set_low(&mut self) -> Result<bool, Infallible> {
            Ok(Self::is_set_low(self))
        }
    }

    /// Registers the interrupt handler that all pins share.
    #[cfg(feature = "unstable")]
    #[derive(Debug)]
    pub struct Io<'d> {
        _io_mux: crate::peripherals::IO_MUX<'d>,
    }
    #[cfg(feature = "unstable")]
    impl Sealed for Io<'_> {}

    #[cfg(feature = "unstable")]
    impl<'d> Io<'d> {
        pub fn new(_io_mux: crate::peripherals::IO_MUX<'d>) -> Self {
            Io { _io_mux }
        }
        pub fn set_interrupt_priority(&self, _prio: crate::interrupt::Priority) {}
        pub fn set_interrupt_handler(&mut self, handler: crate::interrupt::InterruptHandler) {
            use std::sync::Mutex;
            static USER: Mutex<Option<crate::interrupt::InterruptHandler>> = Mutex::new(None);
            *USER.lock().unwrap() = Some(handler);
            chip::set_gpio_handler(|| {
                let handler = *USER.lock().unwrap();
                // On the chip the program stands still meanwhile, and a critical section keeps the handler out.
                critical_section::with(|_| {
                    if let Some(h) = handler {
                        h.run();
                    }
                });
            });
        }
    }

    #[cfg(feature = "unstable")]
    impl crate::interrupt::InterruptConfigurable for Io<'_> {
        fn set_interrupt_handler(&mut self, handler: crate::interrupt::InterruptHandler) {
            self.set_interrupt_handler(handler);
        }
    }
}

fn set_pull(pin: &AnyPin<'_>, pull: Pull) {
    chip::set_pull(pin.pin, match pull {
        // Input-only pins have no pull resistors.
        _ if !pin.is_output() => {
            if pull != Pull::None {
                chip::notice(format!("GPIO{} has no pull resistors inside the chip, so this setting does nothing.", pin.pin));
            }
            chip::Pull::None
        }
        Pull::None => chip::Pull::None,
        Pull::Up => chip::Pull::Up,
        Pull::Down => chip::Pull::Down,
    });
}

fn apply_output(pin: &AnyPin<'_>, config: &OutputConfig) {
    set_pull(pin, config.pull);
    chip::set_open_drain(pin.pin, config.drive_mode == DriveMode::OpenDrain);
}

#[track_caller]
fn enable(pin: &AnyPin<'_>, on: bool) {
    assert!(pin.is_output() || !on, "GPIO{} is an input only, so it cannot be an output", pin.pin);
    chip::set_output_enable(pin.pin, on);
}

#[cfg(feature = "unstable")]
pub use signal as interconnect;
#[cfg(not(feature = "unstable"))]
use signal as interconnect;

/// How drivers such as PWM and UART take pins.
#[doc(hidden)]
pub mod signal {
    use super::*;

    macro_rules! end {
        ($name:ident) => {
            #[derive(Debug)]
            pub struct $name<'d> {
                /// `None` for a fixed level or no pin at all.
                pub(crate) gpio: Option<u8>,
                _lifetime: PhantomData<&'d mut ()>,
            }
            impl $name<'_> {
                pub(crate) fn on(gpio: Option<u8>) -> Self {
                    Self { gpio, _lifetime: PhantomData }
                }
                pub fn gpio_number(&self) -> Option<u8> {
                    self.gpio
                }
            }
            impl Sealed for $name<'_> {}
            impl<'d, P: Pin + 'd> From<P> for $name<'d> {
                fn from(pin: P) -> Self {
                    chip::init_pin(pin.number());
                    Self::on(Some(pin.number()))
                }
            }
            impl<'d> From<Flex<'d>> for $name<'d> {
                fn from(pin: Flex<'d>) -> Self {
                    Self::on(Some(pin.gpio()))
                }
            }
            impl From<Level> for $name<'_> {
                fn from(_: Level) -> Self {
                    Self::on(None)
                }
            }
            impl From<NoPin> for $name<'_> {
                fn from(_: NoPin) -> Self {
                    Self::on(None)
                }
            }
        };
    }
    end!(InputSignal);
    end!(OutputSignal);

    impl<'d> From<Input<'d>> for InputSignal<'d> {
        fn from(input: Input<'d>) -> Self {
            Self::on(Some(input.pin.gpio()))
        }
    }
    impl<'d> From<Output<'d>> for OutputSignal<'d> {
        fn from(output: Output<'d>) -> Self {
            Self::on(Some(output.pin.gpio()))
        }
    }

    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be the input of a peripheral")]
    pub trait PeripheralInput<'d>: Into<InputSignal<'d>> + Sealed {}
    impl<'d, P: InputPin + 'd> PeripheralInput<'d> for P {}
    impl<'d> PeripheralInput<'d> for Flex<'d> {}
    impl<'d> PeripheralInput<'d> for Input<'d> {}
    impl<'d> PeripheralInput<'d> for InputSignal<'d> {}
    impl PeripheralInput<'_> for NoPin {}
    impl PeripheralInput<'_> for Level {}

    #[diagnostic::on_unimplemented(
        message = "`{Self}` cannot be the output of a peripheral",
        note = "GPIO34 to GPIO39 of the ESP32 are inputs only. Use another pin."
    )]
    pub trait PeripheralOutput<'d>: Into<OutputSignal<'d>> + Sealed {}
    impl<'d, P: OutputPin + 'd> PeripheralOutput<'d> for P {}
    impl<'d> PeripheralOutput<'d> for Flex<'d> {}
    impl<'d> PeripheralOutput<'d> for Output<'d> {}
    impl<'d> PeripheralOutput<'d> for OutputSignal<'d> {}
    impl PeripheralOutput<'_> for NoPin {}
    impl PeripheralOutput<'_> for Level {}

    #[cfg(feature = "unstable")]
    impl OutputSignal<'_> {
        /// Hands the pin to a peripheral.
        #[track_caller]
        pub(crate) fn connect(&self, mode: DriveMode) {
            if let Some(gpio) = self.gpio {
                let pin = AnyPin { pin: gpio, _lifetime: PhantomData };
                apply_output(&pin, &OutputConfig::default().with_drive_mode(mode));
                enable(&pin, true);
            }
        }
    }
}

impl digital::ErrorType for Input<'_> {
    type Error = Infallible;
}
impl digital::InputPin for Input<'_> {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        Ok(Self::is_high(self))
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        Ok(Self::is_low(self))
    }
}
impl digital::ErrorType for Output<'_> {
    type Error = Infallible;
}
impl digital::OutputPin for Output<'_> {
    fn set_low(&mut self) -> Result<(), Infallible> {
        Self::set_low(self);
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        Self::set_high(self);
        Ok(())
    }
}
impl digital::StatefulOutputPin for Output<'_> {
    fn is_set_high(&mut self) -> Result<bool, Infallible> {
        Ok(Self::is_set_high(self))
    }
    fn is_set_low(&mut self) -> Result<bool, Infallible> {
        Ok(Self::is_set_low(self))
    }
}
