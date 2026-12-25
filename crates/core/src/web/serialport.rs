//! The part of the `serialport` crate that Solder uses, for a page that has no
//! ports. Nothing is ever listed and nothing opens, and the rest of the code
//! needs no special case.

use std::fmt;
use std::io::{Read, Write};
use std::time::Duration;

pub enum SerialPortType {
    UsbPort(UsbPortInfo),
    Unknown,
}

pub struct UsbPortInfo {
    pub vid: u16,
    pub pid: u16,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

pub struct SerialPortInfo {
    pub port_name: String,
    pub port_type: SerialPortType,
}

pub enum ErrorKind {
    NoDevice,
    Io(std::io::ErrorKind),
}

#[derive(Debug)]
pub struct Error;

impl Error {
    pub fn kind(&self) -> ErrorKind {
        ErrorKind::Io(std::io::ErrorKind::Unsupported)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a web page has no serial ports")
    }
}

pub trait SerialPort: Read + Write + Send {
    fn write_request_to_send(&mut self, level: bool) -> Result<(), Error>;
    fn write_data_terminal_ready(&mut self, level: bool) -> Result<(), Error>;
}

pub struct Builder;

impl Builder {
    pub fn timeout(self, _: Duration) -> Self {
        self
    }
    pub fn open(self) -> Result<Box<dyn SerialPort>, Error> {
        Err(Error)
    }
}

pub fn new(_: &str, _: u32) -> Builder {
    Builder
}

pub fn available_ports() -> Result<Vec<SerialPortInfo>, Error> {
    Ok(Vec::new())
}
