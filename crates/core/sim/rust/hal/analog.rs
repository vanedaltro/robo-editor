pub mod adc {
    use crate::gpio::Pin;
    use crate::private::Sealed;
    use core::marker::PhantomData;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[allow(clippy::enum_variant_names)]
    pub enum Attenuation {
        _0dB = 0,
        _2p5dB = 1,
        _6dB = 2,
        _11dB = 3,
    }

    impl Attenuation {
        /// Millivolts that read as the highest value. Real chips differ by some
        /// percent and flatten near the end.
        fn full_scale(self) -> u32 {
            [1100, 1467, 2195, 3300][self as usize]
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub enum Error {
        ChannelNotConfigured(u8),
        Adc2InUse,
        MissingCalibrationData,
        UnsupportedAttenuation(Attenuation),
    }
    impl core::error::Error for Error {}
    impl core::fmt::Display for Error {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            match self {
                Self::ChannelNotConfigured(channel) => write!(f, "ADC channel {channel} is not configured for reading"),
                Self::Adc2InUse => f.write_str("ADC2 cannot be used together with the radio"),
                Self::MissingCalibrationData => f.write_str("ADC calibration data is missing from eFuse for the requested scheme"),
                Self::UnsupportedAttenuation(atten) => write!(f, "ADC attenuation {atten:?} has no calibration data on this chip"),
            }
        }
    }

    #[diagnostic::on_unimplemented(message = "`{Self}` has no analog input on this chip", note = "Use a pin that is connected to the ADC.")]
    pub trait AdcChannel {
        fn adc_channel(&self) -> u8;
    }

    #[doc(hidden)]
    pub trait RegisterAccess: Sealed {
        const UNIT: usize;
    }
    impl RegisterAccess for crate::peripherals::ADC1<'_> {
        const UNIT: usize = 0;
    }
    #[cfg(not(feature = "esp32c3"))]
    impl RegisterAccess for crate::peripherals::ADC2<'_> {
        const UNIT: usize = 1;
    }

    /// The pin on each channel of each ADC, and `AdcChannel` for those pins.
    macro_rules! channels {
        ($([$($channel:literal $gpio:ident $number:literal,)*])*) => {
            const PINS: &[&[u8]] = &[$(&[$($number),*]),*];
            $($(
                impl AdcChannel for crate::peripherals::$gpio<'_> {
                    fn adc_channel(&self) -> u8 {
                        $channel
                    }
                }
            )*)*
        };
    }
    #[cfg(feature = "esp32")]
    channels! {
        [0 GPIO36 36, 1 GPIO37 37, 2 GPIO38 38, 3 GPIO39 39, 4 GPIO32 32, 5 GPIO33 33, 6 GPIO34 34, 7 GPIO35 35,]
        [0 GPIO4 4, 1 GPIO0 0, 2 GPIO2 2, 3 GPIO15 15, 4 GPIO13 13, 5 GPIO12 12, 6 GPIO14 14, 7 GPIO27 27, 8 GPIO25 25, 9 GPIO26 26,]
    }
    #[cfg(feature = "esp32s3")]
    channels! {
        [0 GPIO1 1, 1 GPIO2 2, 2 GPIO3 3, 3 GPIO4 4, 4 GPIO5 5, 5 GPIO6 6, 6 GPIO7 7, 7 GPIO8 8, 8 GPIO9 9, 9 GPIO10 10,]
        [0 GPIO11 11, 1 GPIO12 12, 2 GPIO13 13, 3 GPIO14 14, 4 GPIO15 15, 5 GPIO16 16, 6 GPIO17 17, 7 GPIO18 18, 8 GPIO19 19, 9 GPIO20 20,]
    }
    #[cfg(feature = "esp32c3")]
    channels! {
        [0 GPIO0 0, 1 GPIO1 1, 2 GPIO2 2, 3 GPIO3 3, 4 GPIO4 4,]
    }

    #[derive(Debug)]
    pub struct AdcPin<PIN, ADCX, CS = ()> {
        pub pin: PIN,
        pub cal_scheme: CS,
        _phantom: PhantomData<ADCX>,
    }

    pub struct AdcConfig<ADCX> {
        /// By channel: the attenuation and the pin it was set for.
        channels: [Option<(Attenuation, u8)>; 10],
        _phantom: PhantomData<ADCX>,
    }

    impl<ADCX> Default for AdcConfig<ADCX> {
        fn default() -> Self {
            Self { channels: [None; 10], _phantom: PhantomData }
        }
    }

    impl<ADCX> AdcConfig<ADCX> {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn enable_pin<PIN: AdcChannel + Pin>(&mut self, pin: PIN, attenuation: Attenuation) -> AdcPin<PIN, ADCX> {
            self.enable(pin, attenuation, ())
        }

        pub fn enable_pin_with_cal<PIN: AdcChannel + Pin, CS: AdcCalScheme<ADCX>>(
            &mut self,
            pin: PIN,
            attenuation: Attenuation,
        ) -> Result<AdcPin<PIN, ADCX, CS>, Error> {
            let scheme = CS::new_cal_with_channel(attenuation, pin.adc_channel())?;
            Ok(self.enable(pin, attenuation, scheme))
        }

        fn enable<PIN: AdcChannel + Pin, CS>(&mut self, pin: PIN, attenuation: Attenuation, cal_scheme: CS) -> AdcPin<PIN, ADCX, CS> {
            solder_runtime::init_pin(pin.number());
            solder_runtime::set_pull(pin.number(), solder_runtime::Pull::None);
            self.channels[pin.adc_channel() as usize] = Some((attenuation, pin.number()));
            AdcPin { pin, cal_scheme, _phantom: PhantomData }
        }
    }

    pub trait AdcCalScheme<ADCX>: Sized + Sealed {
        fn new_cal(atten: Attenuation) -> Result<Self, Error>;
        fn new_cal_with_channel(atten: Attenuation, _channel: u8) -> Result<Self, Error> {
            Self::new_cal(atten)
        }
        fn adc_val(&self, val: u16) -> u16 {
            val
        }
    }
    impl Sealed for () {}
    impl<ADCX> AdcCalScheme<ADCX> for () {
        fn new_cal(_atten: Attenuation) -> Result<Self, Error> {
            Ok(())
        }
    }

    /// Calibration that turns readings into millivolts.
    macro_rules! millivolts {
        ($name:ident) => {
            #[derive(Clone, Copy)]
            pub struct $name<ADCX> {
                full_scale: u32,
                _phantom: PhantomData<ADCX>,
            }
            impl<ADCX> Sealed for $name<ADCX> {}
            impl<ADCX: RegisterAccess> AdcCalScheme<ADCX> for $name<ADCX> {
                fn new_cal(atten: Attenuation) -> Result<Self, Error> {
                    Ok(Self { full_scale: atten.full_scale(), _phantom: PhantomData })
                }
                fn adc_val(&self, val: u16) -> u16 {
                    (val as u32 * self.full_scale / 4095) as u16
                }
            }
        };
    }
    millivolts!(AdcCalLine);
    #[cfg(not(feature = "esp32"))]
    millivolts!(AdcCalCurve);

    /// Calibration that only removes the offset, which simulated ADCs do not have.
    #[cfg(not(feature = "esp32"))]
    #[derive(Clone, Copy)]
    pub struct AdcCalBasic<ADCX>(PhantomData<ADCX>);
    #[cfg(not(feature = "esp32"))]
    impl<ADCX> Sealed for AdcCalBasic<ADCX> {}
    #[cfg(not(feature = "esp32"))]
    impl<ADCX: RegisterAccess> AdcCalScheme<ADCX> for AdcCalBasic<ADCX> {
        fn new_cal(_atten: Attenuation) -> Result<Self, Error> {
            Ok(Self(PhantomData))
        }
    }

    pub struct Adc<'d, ADCX, Dm: crate::DriverMode> {
        _adc: ADCX,
        channels: [Option<(Attenuation, u8)>; 10],
        /// The channel being converted, and when it is ready.
        active: Option<(u8, u64)>,
        _phantom: PhantomData<(Dm, &'d mut ())>,
    }

    impl<'d, ADCX: RegisterAccess + 'd> Adc<'d, ADCX, crate::Blocking> {
        pub fn new(adc_instance: ADCX, config: AdcConfig<ADCX>) -> Result<Self, Error> {
            Ok(Adc { _adc: adc_instance, channels: config.channels, active: None, _phantom: PhantomData })
        }

        /// The first call starts a conversion and returns `WouldBlock`, so use `nb::block!`.
        pub fn read_oneshot<PIN: AdcChannel, CS: AdcCalScheme<ADCX>>(&mut self, pin: &mut AdcPin<PIN, ADCX, CS>) -> nb::Result<u16, Error> {
            let channel = pin.pin.adc_channel();
            let (attenuation, wanted) = self.channels[channel as usize].ok_or(nb::Error::Other(Error::ChannelNotConfigured(channel)))?;
            let now = solder_runtime::micros();
            match self.active {
                None => {
                    self.active = Some((channel, now + 20));
                    return Err(nb::Error::WouldBlock);
                }
                Some((busy, ready)) if busy != channel || now < ready => return Err(nb::Error::WouldBlock),
                Some(_) => self.active = None,
            }
            // As on the chip, the ADC decides the pin: channel 0 of ADC1 is not channel 0 of ADC2.
            let Some(&gpio) = PINS[ADCX::UNIT].get(channel as usize) else { return Ok(0) };
            if gpio != wanted {
                solder_runtime::notice(format!(
                    "GPIO{wanted} is not connected to ADC{}, so GPIO{gpio} is read instead, as on a real board.",
                    ADCX::UNIT + 1
                ));
            }
            let value = (solder_runtime::millivolts(gpio) * 4095 / attenuation.full_scale()).min(4095);
            Ok(pin.cal_scheme.adc_val(value as u16))
        }
    }
}
