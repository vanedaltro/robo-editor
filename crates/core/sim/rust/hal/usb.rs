/// The USB port as a serial line, connected to the monitor like UART0.
pub mod usb_serial_jtag {
    use crate::peripherals::USB_DEVICE;
    use crate::time::Duration;
    use crate::{Blocking, DriverMode};
    use core::marker::PhantomData;

    macro_rules! errors {
        ($($name:ident { $($variant:ident $text:literal,)* })*) => {$(
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            #[non_exhaustive]
            pub enum $name {
                $($variant,)*
            }
            impl core::error::Error for $name {}
            impl core::fmt::Display for $name {
                fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                    match self {
                        $(Self::$variant => f.write_str($text),)*
                    }
                }
            }
        )*};
    }
    errors! {
        TxError { Timeout "The host took no packet within the timeout", }
        RxError { Timeout "The host sent no data within the timeout", }
        ConfigError {
            WrongPins "The pins are not the pins of the PHY that the controller uses",
            UnsupportedPhy "The controller uses a PHY that the driver does not support",
        }
    }

    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub struct Config {
        rx: RxConfig,
        tx: TxConfig,
    }
    accessors!(Config { with_rx rx: RxConfig, with_tx tx: TxConfig, });

    #[diagnostic::on_unimplemented(message = "`{Self}` is not a USB pin", note = "USB is on GPIO18 and GPIO19 of the ESP32-C3, and on GPIO19 and GPIO20 of the ESP32-S3.")]
    pub trait UsbSerialJtagPin: crate::private::Sealed {}
    impl UsbSerialJtagPin for crate::peripherals::GPIO19<'_> {}
    #[cfg(feature = "esp32c3")]
    impl UsbSerialJtagPin for crate::peripherals::GPIO18<'_> {}
    #[cfg(feature = "esp32s3")]
    impl UsbSerialJtagPin for crate::peripherals::GPIO20<'_> {}

    /// How long a read waits; `None` is forever.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub struct RxConfig {
        timeout: Option<Duration>,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub struct TxConfig {
        timeout: Option<Duration>,
    }
    impl Default for TxConfig {
        fn default() -> Self {
            Self { timeout: Some(Duration::from_millis(50)) }
        }
    }
    macro_rules! timeout {
        ($($name:ident)*) => {$(
            impl $name {
                #[must_use]
                pub fn with_timeout(mut self, timeout: Duration) -> Self {
                    self.timeout = Some(timeout);
                    self
                }
                #[must_use]
                pub fn with_timeout_none(mut self) -> Self {
                    self.timeout = None;
                    self
                }
                pub fn timeout(&self) -> Option<Duration> {
                    self.timeout
                }
            }
        )*};
    }
    timeout!(RxConfig TxConfig);

    #[derive(Debug)]
    pub struct UsbSerialJtag<'d, Dm: DriverMode> {
        rx: UsbSerialJtagRx<'d, Dm>,
        tx: UsbSerialJtagTx<'d, Dm>,
    }
    #[derive(Debug)]
    pub struct UsbSerialJtagTx<'d, Dm: DriverMode> {
        _phantom: PhantomData<(&'d mut (), Dm)>,
    }
    #[derive(Debug)]
    pub struct UsbSerialJtagRx<'d, Dm: DriverMode> {
        timeout: Option<Duration>,
        _phantom: PhantomData<(&'d mut (), Dm)>,
    }

    impl<'d> UsbSerialJtag<'d, Blocking> {
        /// The pins may come in any order.
        pub fn new(
            _usb_device: USB_DEVICE<'d>,
            _dp: impl UsbSerialJtagPin + 'd,
            _dm: impl UsbSerialJtagPin + 'd,
            config: Config,
        ) -> Result<Self, ConfigError> {
            Ok(Self {
                rx: UsbSerialJtagRx { timeout: config.rx.timeout, _phantom: PhantomData },
                tx: UsbSerialJtagTx { _phantom: PhantomData },
            })
        }
    }

    impl<'d, Dm: DriverMode> UsbSerialJtag<'d, Dm> {
        pub fn split(self) -> (UsbSerialJtagRx<'d, Dm>, UsbSerialJtagTx<'d, Dm>) {
            (self.rx, self.tx)
        }
        pub fn write(&mut self, data: &[u8]) -> Result<usize, TxError> {
            self.tx.write(data)
        }
        pub fn flush(&mut self) -> Result<(), TxError> {
            self.tx.flush()
        }
        pub fn read_ready(&self) -> bool {
            self.rx.read_ready()
        }
        pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
            self.rx.read(buf)
        }
        pub fn read_buffered(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
            self.rx.read_buffered(buf)
        }
    }
    impl<Dm: DriverMode> UsbSerialJtagTx<'_, Dm> {
        pub fn write(&mut self, data: &[u8]) -> Result<usize, TxError> {
            // One USB packet at most, so the caller has to look at the count.
            let data = &data[..data.len().min(64)];
            solder_runtime::print_bytes(data);
            Ok(data.len())
        }
        pub fn flush(&mut self) -> Result<(), TxError> {
            solder_runtime::flush();
            Ok(())
        }
    }
    impl<Dm: DriverMode> UsbSerialJtagRx<'_, Dm> {
        pub fn read_ready(&self) -> bool {
            solder_runtime::typed() > 0
        }
        pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
            let wait = self.timeout.map(|t| std::time::Duration::from_micros(t.as_micros()));
            match solder_runtime::read(buf, wait) {
                0 if !buf.is_empty() => Err(RxError::Timeout),
                n => Ok(n),
            }
        }
        pub fn read_buffered(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
            Ok(solder_runtime::read(buf, Some(std::time::Duration::ZERO)))
        }
    }
    impl<Dm: DriverMode> core::fmt::Write for UsbSerialJtag<'_, Dm> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            self.tx.write_str(s)
        }
    }
    impl<Dm: DriverMode> core::fmt::Write for UsbSerialJtagTx<'_, Dm> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            solder_runtime::print_bytes(s.as_bytes());
            Ok(())
        }
    }
}
