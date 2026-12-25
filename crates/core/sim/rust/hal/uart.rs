//! UART0 on its usual pins is the monitor. Nothing answers on other pins.
use crate::gpio::interconnect::{PeripheralInput, PeripheralOutput};
use crate::private::Sealed;
use crate::{Blocking, DriverMode};
use core::marker::PhantomData;

#[doc(hidden)]
pub trait Instance: Sealed {
    const NUMBER: u8;
}
impl Instance for crate::peripherals::UART0<'_> {
    const NUMBER: u8 = 0;
}
impl Instance for crate::peripherals::UART1<'_> {
    const NUMBER: u8 = 1;
}
#[cfg(not(feature = "esp32c3"))]
impl Instance for crate::peripherals::UART2<'_> {
    const NUMBER: u8 = 2;
}

/// The pins wired to the monitor.
const TX: u8 = if cfg!(feature = "esp32") { 1 } else if cfg!(feature = "esp32s3") { 43 } else { 21 };
const RX: u8 = if cfg!(feature = "esp32") { 3 } else if cfg!(feature = "esp32s3") { 44 } else { 20 };

#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum RxError {
    FifoOverflowed,
    GlitchOccurred,
    FrameFormatViolated,
    ParityMismatch,
}
impl core::error::Error for RxError {}
impl core::fmt::Display for RxError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            RxError::FifoOverflowed => "The RX FIFO overflowed",
            RxError::GlitchOccurred => "A glitch was detected on the RX line",
            RxError::FrameFormatViolated => "A framing error was detected on the RX line",
            RxError::ParityMismatch => "A parity error was detected on the RX line",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum TxError {}
impl core::error::Error for TxError {}
impl core::fmt::Display for TxError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Tx error")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    BaudrateNotSupported,
}
impl core::error::Error for ConfigError {}
impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "The requested baud rate is not supported")
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DataBits {
    _5,
    _6,
    _7,
    #[default]
    _8,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StopBits {
    #[default]
    _1,
    _1p5,
    _2,
}

/// The monitor shows the text at any speed and format.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Config {
    baudrate: u32,
    data_bits: DataBits,
    parity: Parity,
    stop_bits: StopBits,
}
accessors!(Config {
    with_baudrate baudrate: u32,
    with_data_bits data_bits: DataBits,
    with_parity parity: Parity,
    with_stop_bits stop_bits: StopBits,
});
impl Default for Config {
    fn default() -> Self {
        Self { baudrate: 115_200, data_bits: DataBits::_8, parity: Parity::None, stop_bits: StopBits::_1 }
    }
}
impl Config {
    fn check(&self) -> Result<(), ConfigError> {
        if self.baudrate == 0 || self.baudrate > 5_000_000 { Err(ConfigError::BaudrateNotSupported) } else { Ok(()) }
    }
}

/// Receives and sends. The halves come from `split`.
#[derive(Debug)]
pub struct Uart<'d, Dm: DriverMode> {
    rx: UartRx<'d, Dm>,
    tx: UartTx<'d, Dm>,
}
#[derive(Debug)]
pub struct UartTx<'d, Dm: DriverMode> {
    number: u8,
    pin: Option<u8>,
    _phantom: PhantomData<(&'d mut (), Dm)>,
}
#[derive(Debug)]
pub struct UartRx<'d, Dm: DriverMode> {
    number: u8,
    pin: Option<u8>,
    _phantom: PhantomData<(&'d mut (), Dm)>,
}

impl<'d> Uart<'d, Blocking> {
    pub fn new<U: Instance + 'd>(_uart: U, config: Config) -> Result<Self, ConfigError> {
        config.check()?;
        // The boot loader leaves UART0 connected to its usual pins.
        let pin = |usual| (U::NUMBER == 0).then_some(usual);
        Ok(Self {
            rx: UartRx { number: U::NUMBER, pin: pin(RX), _phantom: PhantomData },
            tx: UartTx { number: U::NUMBER, pin: pin(TX), _phantom: PhantomData },
        })
    }
}

impl<'d, Dm: DriverMode> Uart<'d, Dm> {
    pub fn with_rx(mut self, rx: impl PeripheralInput<'d>) -> Self {
        self.rx.pin = rx.into().gpio;
        self
    }
    pub fn with_tx(mut self, tx: impl PeripheralOutput<'d>) -> Self {
        self.tx.pin = tx.into().gpio;
        self
    }
    pub fn write_ready(&self) -> bool {
        true
    }
    pub fn write(&mut self, data: &[u8]) -> Result<usize, TxError> {
        Ok(self.tx.fill(data))
    }
    pub fn flush(&mut self) -> Result<(), TxError> {
        solder_runtime::flush();
        Ok(())
    }
    pub fn read_ready(&self) -> bool {
        self.rx.waiting() > 0
    }
    /// Waits for at least one byte.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
        Ok(self.rx.receive(buf, None))
    }
    pub fn apply_config(&mut self, config: &Config) -> Result<(), ConfigError> {
        config.check()
    }
}

#[cfg(feature = "unstable")]
impl<'d, Dm: DriverMode> Uart<'d, Dm> {
    pub fn read_buffered(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
        self.rx.read_buffered(buf)
    }
    pub fn split(self) -> (UartRx<'d, Dm>, UartTx<'d, Dm>) {
        (self.rx, self.tx)
    }
    pub fn split_mut(&mut self) -> (&mut UartRx<'d, Dm>, &mut UartTx<'d, Dm>) {
        (&mut self.rx, &mut self.tx)
    }
}

impl<Dm: DriverMode> UartTx<'_, Dm> {
    /// The hardware queue takes 128 bytes, so the caller has to look at the count.
    fn fill(&self, data: &[u8]) -> usize {
        let data = &data[..data.len().min(128)];
        self.send(data);
        data.len()
    }
    fn send(&self, data: &[u8]) {
        if self.pin == Some(TX) {
            solder_runtime::print_bytes(data);
        } else {
            nobody(self.number, self.pin, "What the program sends is not shown");
        }
    }
}

impl<Dm: DriverMode> UartRx<'_, Dm> {
    fn waiting(&self) -> usize {
        if self.pin == Some(RX) {
            return solder_runtime::typed();
        }
        nobody(self.number, self.pin, "Nothing arrives");
        0
    }
    fn receive(&self, buf: &mut [u8], wait: Option<std::time::Duration>) -> usize {
        if buf.is_empty() {
            return 0;
        }
        if self.pin == Some(RX) {
            return solder_runtime::read(buf, wait);
        }
        nobody(self.number, self.pin, "Nothing arrives");
        if wait.is_none() {
            loop {
                std::thread::park();
            }
        }
        0
    }
}

fn nobody(number: u8, pin: Option<u8>, what: &str) {
    let place = pin.map_or("which has no pin".into(), |p| format!("on GPIO{p}"));
    solder_runtime::notice(format!("no device is simulated for UART{number} {place}. {what}."));
}

#[cfg(feature = "unstable")]
impl<'d> UartTx<'d, Blocking> {
    pub fn new(uart: impl Instance + 'd, config: Config) -> Result<Self, ConfigError> {
        Uart::new(uart, config).map(|u| u.tx)
    }
}
#[cfg(feature = "unstable")]
impl<'d, Dm: DriverMode> UartTx<'d, Dm> {
    pub fn with_tx(mut self, tx: impl PeripheralOutput<'d>) -> Self {
        self.pin = tx.into().gpio;
        self
    }
    pub fn write_ready(&self) -> bool {
        true
    }
    pub fn write(&mut self, data: &[u8]) -> Result<usize, TxError> {
        Ok(self.fill(data))
    }
    pub fn flush(&mut self) -> Result<(), TxError> {
        solder_runtime::flush();
        Ok(())
    }
}

#[cfg(feature = "unstable")]
impl<'d> UartRx<'d, Blocking> {
    pub fn new(uart: impl Instance + 'd, config: Config) -> Result<Self, ConfigError> {
        Uart::new(uart, config).map(|u| u.rx)
    }
}
#[cfg(feature = "unstable")]
impl<'d, Dm: DriverMode> UartRx<'d, Dm> {
    pub fn with_rx(mut self, rx: impl PeripheralInput<'d>) -> Self {
        self.pin = rx.into().gpio;
        self
    }
    pub fn read_ready(&self) -> bool {
        self.waiting() > 0
    }
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
        Ok(self.receive(buf, None))
    }
    pub fn read_buffered(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
        Ok(self.receive(buf, Some(std::time::Duration::ZERO)))
    }
}

impl<Dm: DriverMode> core::fmt::Write for Uart<'_, Dm> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.tx.write_str(s)
    }
}
impl<Dm: DriverMode> core::fmt::Write for UartTx<'_, Dm> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.send(s.as_bytes());
        Ok(())
    }
}
