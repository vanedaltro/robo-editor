use core::fmt::{Debug, Display, Formatter, Result as FmtResult};
use core::ops::{Add, AddAssign, Div, Mul, Sub, SubAssign};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rate(u32);

impl Rate {
    pub const fn from_hz(val: u32) -> Self {
        Self(val)
    }
    pub const fn from_khz(val: u32) -> Self {
        Self(val * 1_000)
    }
    pub const fn from_mhz(val: u32) -> Self {
        Self(val * 1_000_000)
    }
    pub const fn as_hz(&self) -> u32 {
        self.0
    }
    pub const fn as_khz(&self) -> u32 {
        self.0 / 1_000
    }
    pub const fn as_mhz(&self) -> u32 {
        self.0 / 1_000_000
    }
    pub const fn as_duration(&self) -> Duration {
        Duration::from_micros(1_000_000 / self.0 as u64)
    }
}

impl Display for Rate {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "{} Hz", self.0)
    }
}
impl Debug for Rate {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "Rate({} Hz)", self.0)
    }
}
impl Div for Rate {
    type Output = u32;
    fn div(self, rhs: Self) -> u32 {
        self.0 / rhs.0
    }
}
impl Mul<u32> for Rate {
    type Output = Rate;
    fn mul(self, rhs: u32) -> Rate {
        Rate(self.0 * rhs)
    }
}
impl Div<u32> for Rate {
    type Output = Rate;
    fn div(self, rhs: u32) -> Rate {
        Rate(self.0 / rhs)
    }
}

/// Microseconds since the program started.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(u64);

impl Instant {
    pub const EPOCH: Instant = Instant(0);

    pub fn now() -> Self {
        Self(solder_runtime::micros())
    }
    pub fn duration_since_epoch(&self) -> Duration {
        Duration(self.0)
    }
    pub fn elapsed(&self) -> Duration {
        Self::now() - *self
    }
    pub fn saturating_sub(self, other: Instant) -> Duration {
        Duration(self.0.saturating_sub(other.0))
    }
}

impl Debug for Instant {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "Instant({} µs since epoch)", self.0)
    }
}
impl Display for Instant {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "{} µs since epoch", self.0)
    }
}
impl Add<Duration> for Instant {
    type Output = Self;
    fn add(self, rhs: Duration) -> Self {
        Self(self.0.wrapping_add(rhs.0))
    }
}
impl AddAssign<Duration> for Instant {
    fn add_assign(&mut self, rhs: Duration) {
        *self = *self + rhs;
    }
}
impl Sub for Instant {
    type Output = Duration;
    #[track_caller]
    fn sub(self, rhs: Self) -> Duration {
        Duration(self.0.checked_sub(rhs.0).expect("the second Instant is later than the first; use saturating_sub"))
    }
}
impl Sub<Duration> for Instant {
    type Output = Self;
    fn sub(self, rhs: Duration) -> Self {
        Self(self.0.wrapping_sub(rhs.0))
    }
}
impl SubAssign<Duration> for Instant {
    fn sub_assign(&mut self, rhs: Duration) {
        *self = *self - rhs;
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration(u64);

impl Duration {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(u64::MAX);

    pub const fn from_micros(val: u64) -> Self {
        Self(val)
    }
    pub const fn from_millis(val: u64) -> Self {
        Self(val * 1_000)
    }
    pub const fn from_secs(val: u64) -> Self {
        Self(val * 1_000_000)
    }
    pub const fn from_minutes(val: u64) -> Self {
        Self(val * 60_000_000)
    }
    pub const fn from_hours(val: u64) -> Self {
        Self(val * 3_600_000_000)
    }
    pub const fn as_micros(&self) -> u64 {
        self.0
    }
    pub const fn as_millis(&self) -> u64 {
        self.0 / 1_000
    }
    pub const fn as_secs(&self) -> u64 {
        self.0 / 1_000_000
    }
    pub const fn as_minutes(&self) -> u64 {
        self.0 / 60_000_000
    }
    pub const fn as_hours(&self) -> u64 {
        self.0 / 3_600_000_000
    }
    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.0.checked_add(rhs.0) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }
    pub const fn checked_sub(self, rhs: Self) -> Option<Self> {
        match self.0.checked_sub(rhs.0) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }
}

impl Debug for Duration {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "Duration({} µs)", self.0)
    }
}
impl Display for Duration {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "{} µs", self.0)
    }
}
impl Add for Duration {
    type Output = Self;
    #[track_caller]
    fn add(self, rhs: Self) -> Self {
        self.checked_add(rhs).expect("the sum of two Durations is too long")
    }
}
impl AddAssign for Duration {
    #[track_caller]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}
impl Sub for Duration {
    type Output = Self;
    #[track_caller]
    fn sub(self, rhs: Self) -> Self {
        self.checked_sub(rhs).expect("a longer Duration is subtracted from a shorter one; use saturating_sub")
    }
}
impl SubAssign for Duration {
    #[track_caller]
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}
impl Mul<u32> for Duration {
    type Output = Self;
    fn mul(self, rhs: u32) -> Self {
        Self(self.0 * rhs as u64)
    }
}
impl Div<u32> for Duration {
    type Output = Self;
    #[track_caller]
    fn div(self, rhs: u32) -> Self {
        Self(self.0 / rhs as u64)
    }
}
impl Div<Duration> for Duration {
    type Output = u64;
    #[track_caller]
    fn div(self, rhs: Duration) -> u64 {
        self.0 / rhs.0
    }
}
