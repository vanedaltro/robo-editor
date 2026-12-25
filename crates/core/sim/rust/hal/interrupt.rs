/// Accepted, but handlers of the simulator never interrupt each other.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Priority {
    Priority1 = 1,
    Priority2,
    Priority3,
    #[cfg(feature = "esp32c3")]
    Priority4,
    #[cfg(feature = "esp32c3")]
    Priority5,
    #[cfg(feature = "esp32c3")]
    Priority6,
    #[cfg(feature = "esp32c3")]
    Priority7,
    #[cfg(feature = "esp32c3")]
    Priority8,
    #[cfg(feature = "esp32c3")]
    Priority9,
    #[cfg(feature = "esp32c3")]
    Priority10,
    #[cfg(feature = "esp32c3")]
    Priority11,
    #[cfg(feature = "esp32c3")]
    Priority12,
    #[cfg(feature = "esp32c3")]
    Priority13,
    #[cfg(feature = "esp32c3")]
    Priority14,
    #[cfg(feature = "esp32c3")]
    Priority15,
}

impl Priority {
    pub const fn max() -> Priority {
        #[cfg(feature = "esp32c3")]
        return Priority::Priority15;
        #[cfg(not(feature = "esp32c3"))]
        Priority::Priority3
    }
    pub const fn min() -> Priority {
        Priority::Priority1
    }
}

/// What `#[handler]` turns a function into.
#[derive(Copy, Clone, Debug)]
pub struct InterruptHandler {
    f: extern "C" fn(),
    prio: Priority,
}

impl InterruptHandler {
    pub const fn new(f: extern "C" fn(), prio: Priority) -> Self {
        Self { f, prio }
    }
    pub fn priority(&self) -> Priority {
        self.prio
    }
    pub(crate) fn run(&self) {
        (self.f)();
    }
}

pub trait InterruptConfigurable: crate::private::Sealed {
    fn set_interrupt_handler(&mut self, handler: InterruptHandler);
}
