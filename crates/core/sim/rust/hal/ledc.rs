//! PWM. Timers and channels are shared by number, as on the chip: two objects
//! for the same number disturb each other.
use crate::gpio::DriveMode;
use crate::gpio::interconnect::{OutputSignal, PeripheralOutput};
use crate::peripherals::LEDC;
use channel::Channel;
use core::marker::PhantomData;
use timer::{Timer, TimerSpeed};

#[derive(PartialEq, Eq, Copy, Clone, Debug)]
pub enum LSGlobalClkSource {
    APBClk,
}

pub struct Ledc<'d> {
    _instance: LEDC<'d>,
}

#[cfg(feature = "esp32")]
#[derive(Clone, Copy)]
pub struct HighSpeed {}
#[derive(Clone, Copy)]
pub struct LowSpeed {}

pub trait Speed {
    const IS_HS: bool;
}
#[cfg(feature = "esp32")]
impl Speed for HighSpeed {
    const IS_HS: bool = true;
}
impl Speed for LowSpeed {
    const IS_HS: bool = false;
}

impl<'d> Ledc<'d> {
    pub fn new(_instance: LEDC<'d>) -> Self {
        Ledc { _instance }
    }
    pub fn set_global_slow_clock(&mut self, _clock_source: LSGlobalClkSource) {}
    pub fn timer<S: TimerSpeed>(&self, number: timer::Number) -> Timer<'d, S> {
        Timer { number, duty: None, frequency: 0, configured: false, clock_source: None, _lifetime: PhantomData }
    }
    pub fn channel<S: TimerSpeed>(&self, number: channel::Number, output_pin: impl PeripheralOutput<'d>) -> Channel<'d, S> {
        Channel { timer: None, number, output_pin: output_pin.into() }
    }
}

pub mod timer {
    use super::*;
    use crate::time::Rate;

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Error {
        /// The chip cannot make this frequency with this many bits.
        Divisor,
        FrequencyUnset,
    }

    #[cfg(feature = "esp32")]
    #[derive(PartialEq, Eq, Copy, Clone, Debug)]
    pub enum HSClockSource {
        APBClk,
    }
    #[derive(PartialEq, Eq, Copy, Clone, Debug)]
    pub enum LSClockSource {
        APBClk,
    }

    #[derive(PartialEq, Eq, Copy, Clone, Debug)]
    pub enum Number {
        Timer0 = 0,
        Timer1 = 1,
        Timer2 = 2,
        Timer3 = 3,
    }

    pub mod config {
        use crate::time::Rate;

        macro_rules! duty {
            ($($name:ident $bits:literal $(#[$meta:meta])*,)*) => {
                /// Bits of resolution.
                #[derive(PartialEq, Eq, Copy, Clone, Debug)]
                #[allow(clippy::enum_variant_names)]
                pub enum Duty {
                    $($(#[$meta])* $name = $bits,)*
                }
                impl TryFrom<u32> for Duty {
                    type Error = ();
                    fn try_from(value: u32) -> Result<Self, ()> {
                        match value {
                            $($(#[$meta])* $bits => Ok(Self::$name),)*
                            _ => Err(()),
                        }
                    }
                }
            };
        }
        duty! {
            Duty1Bit 1, Duty2Bit 2, Duty3Bit 3, Duty4Bit 4, Duty5Bit 5, Duty6Bit 6, Duty7Bit 7,
            Duty8Bit 8, Duty9Bit 9, Duty10Bit 10, Duty11Bit 11, Duty12Bit 12, Duty13Bit 13, Duty14Bit 14,
            Duty15Bit 15 #[cfg(feature = "esp32")], Duty16Bit 16 #[cfg(feature = "esp32")],
            Duty17Bit 17 #[cfg(feature = "esp32")], Duty18Bit 18 #[cfg(feature = "esp32")],
            Duty19Bit 19 #[cfg(feature = "esp32")], Duty20Bit 20 #[cfg(feature = "esp32")],
        }

        #[derive(Copy, Clone)]
        pub struct Config<CS> {
            pub duty: Duty,
            pub clock_source: CS,
            pub frequency: Rate,
        }
    }

    pub trait TimerSpeed: Speed {
        type ClockSourceType;
    }
    impl TimerSpeed for LowSpeed {
        type ClockSourceType = LSClockSource;
    }
    #[cfg(feature = "esp32")]
    impl TimerSpeed for HighSpeed {
        type ClockSourceType = HSClockSource;
    }

    pub trait TimerIFace<S: TimerSpeed> {
        fn freq(&self) -> Option<Rate>;
        fn configure(&mut self, config: config::Config<S::ClockSourceType>) -> Result<(), Error>;
        fn is_configured(&self) -> bool;
        fn duty(&self) -> Option<config::Duty>;
        fn number(&self) -> Number;
        fn frequency(&self) -> u32;
    }

    pub struct Timer<'a, S: TimerSpeed> {
        pub(super) number: Number,
        pub(super) duty: Option<config::Duty>,
        pub(super) frequency: u32,
        pub(super) configured: bool,
        pub(super) clock_source: Option<S::ClockSourceType>,
        pub(super) _lifetime: PhantomData<&'a ()>,
    }

    const CLOCK: u64 = 80_000_000;

    impl<S: TimerSpeed> TimerIFace<S> for Timer<'_, S> {
        fn freq(&self) -> Option<Rate> {
            self.clock_source.as_ref().map(|_| Rate::from_hz(CLOCK as u32))
        }

        #[track_caller]
        fn configure(&mut self, config: config::Config<S::ClockSourceType>) -> Result<(), Error> {
            const HIGHEST: u64 = 0x3FFFF;
            self.duty = Some(config.duty);
            self.clock_source = Some(config.clock_source);
            self.frequency = config.frequency.as_hz();
            let bits = config.duty as u32;
            // The hardware divides its clock by a number with 8 fractional bits.
            let divisor = |clock: u64| (clock << 8) / self.frequency as u64 / (1 << bits);
            let slow = cfg!(feature = "esp32") && divisor(CLOCK) > HIGHEST;
            if !(256..=HIGHEST).contains(&divisor(if slow { 1_000_000 } else { CLOCK })) {
                return Err(Error::Divisor);
            }
            self.configured = true;
            solder_runtime::pwm_timer(slot::<S>(self.number as usize, 4), self.frequency.into(), bits);
            Ok(())
        }

        fn is_configured(&self) -> bool {
            self.configured
        }
        fn duty(&self) -> Option<config::Duty> {
            self.duty
        }
        fn number(&self) -> Number {
            self.number
        }
        fn frequency(&self) -> u32 {
            self.frequency
        }
    }
}

/// High speed timers and channels come after the low speed ones.
fn slot<S: Speed>(number: usize, count: usize) -> usize {
    number + if S::IS_HS { count } else { 0 }
}

pub mod channel {
    use super::*;
    use crate::ledc::timer::TimerIFace;
    use embedded_hal::pwm::{self, SetDutyCycle};

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum FadeError {
        StartDuty,
        EndDuty,
        DutyRange,
        Duration,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Error {
        /// More than 100 percent.
        Duty,
        /// The timer is not configured.
        Timer,
        /// The channel is not configured.
        Channel,
        Fade(FadeError),
    }

    #[derive(PartialEq, Eq, Copy, Clone, Debug)]
    pub enum Number {
        Channel0 = 0,
        Channel1 = 1,
        Channel2 = 2,
        Channel3 = 3,
        Channel4 = 4,
        Channel5 = 5,
        #[cfg(not(feature = "esp32c3"))]
        Channel6 = 6,
        #[cfg(not(feature = "esp32c3"))]
        Channel7 = 7,
    }

    pub mod config {
        use super::*;

        #[derive(Copy, Clone)]
        pub struct Config<'a, S: TimerSpeed> {
            pub timer: &'a dyn TimerIFace<S>,
            pub duty_pct: u8,
            pub drive_mode: DriveMode,
        }
    }

    pub trait ChannelIFace<'a, S: TimerSpeed + 'a> {
        fn configure(&mut self, config: config::Config<'a, S>) -> Result<(), Error>;
        fn set_duty(&self, duty_pct: u8) -> Result<(), Error>;
        fn start_duty_fade(&self, start_duty_pct: u8, end_duty_pct: u8, duration_ms: u16) -> Result<(), Error>;
        fn is_duty_fade_running(&self) -> bool;
    }

    pub trait ChannelHW {
        fn set_duty_hw(&self, duty: u32);
    }

    pub struct Channel<'a, S: TimerSpeed> {
        pub(super) timer: Option<&'a dyn TimerIFace<S>>,
        pub(super) number: Number,
        pub(super) output_pin: OutputSignal<'a>,
    }

    impl<S: TimerSpeed> Channel<'_, S> {
        fn slot(&self) -> usize {
            slot::<S>(self.number as usize, 8)
        }
    }

    impl<'a, S: TimerSpeed + 'a> ChannelIFace<'a, S> for Channel<'a, S> {
        fn configure(&mut self, config: config::Config<'a, S>) -> Result<(), Error> {
            self.timer = Some(config.timer);
            self.set_duty(config.duty_pct)?;
            if !config.timer.is_configured() {
                return Err(Error::Timer);
            }
            if let Some(gpio) = self.output_pin.gpio {
                solder_runtime::pwm_attach(self.slot(), slot::<S>(config.timer.number() as usize, 4), gpio);
                if config.drive_mode == DriveMode::OpenDrain {
                    solder_runtime::notice(format!("PWM on GPIO{gpio} is simulated as push-pull, not open drain."));
                }
            }
            self.output_pin.connect(config.drive_mode);
            Ok(())
        }

        fn set_duty(&self, duty_pct: u8) -> Result<(), Error> {
            let bits = self.timer.ok_or(Error::Channel)?.duty().ok_or(Error::Timer)? as u32;
            if duty_pct > 100 {
                return Err(Error::Duty);
            }
            self.set_duty_hw((1u32 << bits) * duty_pct as u32 / 100);
            Ok(())
        }

        fn start_duty_fade(&self, start_duty_pct: u8, end_duty_pct: u8, duration_ms: u16) -> Result<(), Error> {
            if start_duty_pct > 100 {
                return Err(Error::Fade(FadeError::StartDuty));
            }
            if end_duty_pct > 100 {
                return Err(Error::Fade(FadeError::EndDuty));
            }
            let timer = self.timer.ok_or(Error::Channel)?;
            let bits = timer.duty().ok_or(Error::Timer)? as u32;
            if timer.frequency() == 0 {
                return Err(Error::Timer);
            }
            let range = (1u32 << bits) - 1;
            let (from, to) = (range * start_duty_pct as u32 / 100, range * end_duty_pct as u32 / 100);
            let steps = from.abs_diff(to);
            if steps == 0 {
                self.set_duty_hw(to);
                return Ok(());
            }
            // The hardware counts PWM periods per step, up to 1023 of them.
            let periods = duration_ms as u32 * timer.frequency() / 1000 / steps.min(65535);
            if periods > 1023 {
                return Err(Error::Fade(FadeError::Duration));
            }
            solder_runtime::pwm_duty(self.slot(), to, Some((from, std::time::Duration::from_millis(duration_ms.into()))));
            Ok(())
        }

        fn is_duty_fade_running(&self) -> bool {
            solder_runtime::pwm_fading(self.slot())
        }
    }

    impl<S: TimerSpeed> ChannelHW for Channel<'_, S> {
        fn set_duty_hw(&self, duty: u32) {
            solder_runtime::pwm_duty(self.slot(), duty, None);
        }
    }

    impl pwm::Error for Error {
        fn kind(&self) -> pwm::ErrorKind {
            pwm::ErrorKind::Other
        }
    }
    impl<S: TimerSpeed> pwm::ErrorType for Channel<'_, S> {
        type Error = Error;
    }
    impl<S: TimerSpeed> SetDutyCycle for Channel<'_, S> {
        fn max_duty_cycle(&self) -> u16 {
            // Wraps to 0 at 16 bits, as in esp-hal.
            self.timer.and_then(|t| t.duty()).map_or(0, |d| (1u32 << d as u32) as u16)
        }
        fn set_duty_cycle(&mut self, duty: u16) -> Result<(), Error> {
            self.set_duty_hw(duty.min(self.max_duty_cycle()).into());
            Ok(())
        }
    }
}
