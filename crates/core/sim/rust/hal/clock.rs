/// CPU speeds, which have no effect in the simulator.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(clippy::enum_variant_names)]
#[non_exhaustive]
pub enum CpuClock {
    #[default]
    _80MHz = 80,
    _160MHz = 160,
    #[cfg(not(feature = "esp32c3"))]
    _240MHz = 240,
}

impl CpuClock {
    pub const fn max() -> Self {
        #[cfg(feature = "esp32c3")]
        return Self::_160MHz;
        #[cfg(not(feature = "esp32c3"))]
        Self::_240MHz
    }
}
