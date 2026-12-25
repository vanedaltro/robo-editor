//! The parts of the chip, each of which can be taken once.
use crate::gpio::{AnyPin, InputPin, OutputPin, Pin};
use core::marker::PhantomData;

macro_rules! singleton {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug)]
        #[non_exhaustive]
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        pub struct $name<'a> {
            _marker: PhantomData<&'a mut ()>,
        }
        $(#[$meta])*
        impl $name<'_> {
            /// # Safety
            /// Two owners of one peripheral can disturb each other.
            pub unsafe fn steal() -> Self {
                Self { _marker: PhantomData }
            }
            /// # Safety
            /// As for `steal`.
            pub unsafe fn clone_unchecked(&self) -> Self {
                Self { _marker: PhantomData }
            }
            pub fn reborrow(&mut self) -> $name<'_> {
                $name { _marker: PhantomData }
            }
        }
        $(#[$meta])*
        impl crate::private::Sealed for $name<'_> {}
    };
}

macro_rules! peripherals {
    (gpio { $($number:literal $gpio:ident $($output:ident)?,)* } stable { $($name:ident,)* } unstable { $($unstable:ident,)* }) => {
        $(singleton!($gpio);)*
        $(singleton!($name);)*
        $(singleton!(#[cfg(feature = "unstable")] $unstable);)*

        #[allow(non_snake_case)]
        #[non_exhaustive]
        pub struct Peripherals {
            $(pub $gpio: $gpio<'static>,)*
            $(pub $name: $name<'static>,)*
            $(#[cfg(feature = "unstable")] pub $unstable: $unstable<'static>,)*
        }

        impl Peripherals {
            /// # Safety
            /// Two owners of one peripheral can disturb each other.
            pub unsafe fn steal() -> Self {
                Self {
                    $($gpio: $gpio { _marker: PhantomData },)*
                    $($name: $name { _marker: PhantomData },)*
                    $(#[cfg(feature = "unstable")] $unstable: $unstable { _marker: PhantomData },)*
                }
            }
        }

        $(
            impl Pin for $gpio<'_> {
                fn number(&self) -> u8 {
                    $number
                }
            }
            impl InputPin for $gpio<'_> {}
            $(impl $output for $gpio<'_> {})?

            impl<'lt> From<$gpio<'lt>> for AnyPin<'lt> {
                fn from(pin: $gpio<'lt>) -> Self {
                    Pin::degrade(pin)
                }
            }
            impl<'lt> TryFrom<AnyPin<'lt>> for $gpio<'lt> {
                type Error = AnyPin<'lt>;
                fn try_from(any_pin: AnyPin<'lt>) -> Result<Self, AnyPin<'lt>> {
                    if any_pin.number() == $number { Ok(Self { _marker: PhantomData }) } else { Err(any_pin) }
                }
            }
        )*

        pub(crate) const PINS: &[u8] = &[$($number),*];
    };
}

#[cfg(feature = "esp32")]
peripherals! {
    gpio {
        0 GPIO0 OutputPin, 1 GPIO1 OutputPin, 2 GPIO2 OutputPin, 3 GPIO3 OutputPin, 4 GPIO4 OutputPin,
        5 GPIO5 OutputPin, 6 GPIO6 OutputPin, 7 GPIO7 OutputPin, 8 GPIO8 OutputPin, 9 GPIO9 OutputPin,
        10 GPIO10 OutputPin, 11 GPIO11 OutputPin, 12 GPIO12 OutputPin, 13 GPIO13 OutputPin, 14 GPIO14 OutputPin,
        15 GPIO15 OutputPin, 16 GPIO16 OutputPin, 17 GPIO17 OutputPin, 18 GPIO18 OutputPin, 19 GPIO19 OutputPin,
        20 GPIO20 OutputPin, 21 GPIO21 OutputPin, 22 GPIO22 OutputPin, 23 GPIO23 OutputPin, 25 GPIO25 OutputPin,
        26 GPIO26 OutputPin, 27 GPIO27 OutputPin, 32 GPIO32 OutputPin, 33 GPIO33 OutputPin, 34 GPIO34,
        35 GPIO35, 36 GPIO36, 37 GPIO37, 38 GPIO38, 39 GPIO39,
    }
    stable { UART0, UART1, UART2, }
    unstable { IO_MUX, LEDC, ADC1, ADC2, }
}

#[cfg(feature = "esp32s3")]
peripherals! {
    gpio {
        0 GPIO0 OutputPin, 1 GPIO1 OutputPin, 2 GPIO2 OutputPin, 3 GPIO3 OutputPin, 4 GPIO4 OutputPin,
        5 GPIO5 OutputPin, 6 GPIO6 OutputPin, 7 GPIO7 OutputPin, 8 GPIO8 OutputPin, 9 GPIO9 OutputPin,
        10 GPIO10 OutputPin, 11 GPIO11 OutputPin, 12 GPIO12 OutputPin, 13 GPIO13 OutputPin, 14 GPIO14 OutputPin,
        15 GPIO15 OutputPin, 16 GPIO16 OutputPin, 17 GPIO17 OutputPin, 18 GPIO18 OutputPin, 19 GPIO19 OutputPin,
        20 GPIO20 OutputPin, 21 GPIO21 OutputPin, 26 GPIO26 OutputPin, 27 GPIO27 OutputPin, 28 GPIO28 OutputPin,
        29 GPIO29 OutputPin, 30 GPIO30 OutputPin, 31 GPIO31 OutputPin, 32 GPIO32 OutputPin, 33 GPIO33 OutputPin,
        34 GPIO34 OutputPin, 35 GPIO35 OutputPin, 36 GPIO36 OutputPin, 37 GPIO37 OutputPin, 38 GPIO38 OutputPin,
        39 GPIO39 OutputPin, 40 GPIO40 OutputPin, 41 GPIO41 OutputPin, 42 GPIO42 OutputPin, 43 GPIO43 OutputPin,
        44 GPIO44 OutputPin, 45 GPIO45 OutputPin, 46 GPIO46 OutputPin, 47 GPIO47 OutputPin, 48 GPIO48 OutputPin,
    }
    stable { UART0, UART1, UART2, }
    unstable { IO_MUX, LEDC, ADC1, ADC2, USB_DEVICE, }
}

#[cfg(feature = "esp32c3")]
peripherals! {
    gpio {
        0 GPIO0 OutputPin, 1 GPIO1 OutputPin, 2 GPIO2 OutputPin, 3 GPIO3 OutputPin, 4 GPIO4 OutputPin,
        5 GPIO5 OutputPin, 6 GPIO6 OutputPin, 7 GPIO7 OutputPin, 8 GPIO8 OutputPin, 9 GPIO9 OutputPin,
        10 GPIO10 OutputPin, 11 GPIO11 OutputPin, 12 GPIO12 OutputPin, 13 GPIO13 OutputPin, 14 GPIO14 OutputPin,
        15 GPIO15 OutputPin, 16 GPIO16 OutputPin, 17 GPIO17 OutputPin, 18 GPIO18 OutputPin, 19 GPIO19 OutputPin,
        20 GPIO20 OutputPin, 21 GPIO21 OutputPin,
    }
    stable { UART0, UART1, }
    unstable { IO_MUX, LEDC, ADC1, USB_DEVICE, }
}
