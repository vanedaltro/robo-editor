use crate::time::Duration;

#[derive(Clone, Copy, Default)]
#[non_exhaustive]
pub struct Delay;

impl Delay {
    pub const fn new() -> Self {
        Self
    }
    pub fn delay(&self, delay: Duration) {
        solder_runtime::delay_micros(delay.as_micros());
    }
    pub fn delay_millis(&self, ms: u32) {
        self.delay(Duration::from_millis(ms.into()));
    }
    pub fn delay_micros(&self, us: u32) {
        self.delay(Duration::from_micros(us.into()));
    }
    pub fn delay_nanos(&self, ns: u32) {
        self.delay(Duration::from_micros(ns.div_ceil(1000).into()));
    }
}

impl embedded_hal::delay::DelayNs for Delay {
    fn delay_ns(&mut self, ns: u32) {
        self.delay_nanos(ns);
    }
}
