//! A VL53L0X laser distance sensor and what stands in front of it.
//!
//! ST documents few of its registers. The others behave as ST's driver and the
//! libraries made from it expect. Where the data sheet says what the sensor
//! reaches, the simulated one reaches the same.

/// Where every sensor answers after it gets power.
pub const ADDRESS: u8 = 0x29;

const START: usize = 0x00;
const SEQUENCE: usize = 0x01;
const PERIOD: usize = 0x04;
const RANGE_CONFIG: usize = 0x09;
const INTERRUPT: usize = 0x0a;
const CLEAR: usize = 0x0b;
const THRESHOLD_HIGH: usize = 0x0c;
const THRESHOLD_LOW: usize = 0x0e;
const INTERRUPT_STATUS: usize = 0x13;
const RESULT: usize = 0x14;
const RESULT_END: usize = 0x1f;
const OFFSET: usize = 0x28;
const LEAST_SIGNAL: usize = 0x44;
const EARLY_TIMEOUT: usize = 0x46;
const FINAL_PHASE: usize = 0x48;
const PRE_PULSE: usize = 0x50;
const PRE_TIMEOUT: usize = 0x51;
const PRE_PHASE: usize = 0x57;
const FINAL_PULSE: usize = 0x70;
const FINAL_TIMEOUT: usize = 0x71;
const NEW_ADDRESS: usize = 0x8a;
/// Its bit 4 turns the interrupt pin around.
const POLARITY: usize = 0x84;
const REFERENCE_MAP: usize = 0xb0;
const SOFT_RESET: usize = 0xbf;
const MODEL: usize = 0xc0;
const REVISION: usize = 0xc2;
const OSCILLATOR: usize = 0xf8;
const PAGE: usize = 0xff;

/// On page 1.
const REFERENCE_SIGNAL: usize = 0xb6;
/// On page 7, the window to the factory's settings.
const FACTORY_READY: usize = 0x83;
const FACTORY_DATA: usize = 0x90;
const FACTORY_INDEX: usize = 0x94;

/// What the sensor says when it finds nothing.
const NOTHING: u16 = 8190;
/// Why it says so, or that all is well, as in ST's driver.
const TOO_WEAK: u8 = 4;
const OUT_OF_PHASE: u8 = 6;
const COMPLETE: u8 = 11;
/// Detectors that receive the light.
const DETECTORS: f64 = 200.;

/// Ranging, and when the next result is there, in seconds.
struct Run {
    next: f64,
    /// Between results. `None` for a single measurement.
    every: Option<f64>,
}

pub struct Vl53l0x {
    pages: Box<[[u8; 256]; 8]>,
    page: usize,
    pointer: usize,
    run: Option<Run>,
    /// Millimetres to the target, the share of light that it reflects, and how much of the
    /// usual noise there is.
    target: (f64, f64, f64),
    dice: u64,
    /// Another sensor answered together with this one.
    pub doubled: bool,
}

impl Vl53l0x {
    /// Each one has noise of its own, the same again in the next simulation.
    pub fn new(id: u32) -> Self {
        let mut c = Self { pages: Box::new([[0; 256]; 8]), page: 0, pointer: 0, run: None, target: (NOTHING as f64, 0., 0.), dice: id as u64, doubled: false };
        c.reset();
        c
    }

    /// Without power, or with XSHUT low, it forgets everything, its address too.
    pub fn reset(&mut self) {
        *self.pages = [[0; 256]; 8];
        (self.page, self.pointer, self.run, self.doubled) = (0, 0, None, false);
        let p = &mut self.pages[0];
        p[SEQUENCE] = 0xff;
        p[INTERRUPT] = 4;
        p[LEAST_SIGNAL..LEAST_SIGNAL + 2].copy_from_slice(&32u16.to_be_bytes());
        p[EARLY_TIMEOUT] = 0x25;
        (p[PRE_PULSE], p[FINAL_PULSE]) = (6, 4);
        p[PRE_TIMEOUT + 1] = 0x99;
        p[FINAL_TIMEOUT..FINAL_TIMEOUT + 2].copy_from_slice(&[1, 0xfe]);
        (p[PRE_PHASE], p[FINAL_PHASE]) = (0x30, 0x28);
        p[NEW_ADDRESS] = ADDRESS;
        p[REFERENCE_MAP..REFERENCE_MAP + 6].copy_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0x0f]);
        (p[SOFT_RESET], p[MODEL], p[MODEL + 1], p[REVISION]) = (1, 0xee, 0xaa, 0x10);
        // Drivers multiply milliseconds by it. Any other number would do as well.
        p[OSCILLATOR..OSCILLATOR + 2].copy_from_slice(&1000u16.to_be_bytes());
        // Drivers read this one once and write it back before they measure.
        self.pages[1][0x91] = 0x3c;
        // 9.44 MHz, as ST's driver assumes too.
        self.pages[1][0x84..0x86].copy_from_slice(&0x970au16.to_be_bytes());
    }

    pub fn aim(&mut self, millimetres: f64, reflection: f64, noise: f64) {
        self.target = (millimetres, reflection, noise);
    }

    /// Something else stands in front of it. How much its readings scatter stays.
    pub fn see(&mut self, millimetres: f64, reflection: f64) {
        (self.target.0, self.target.1) = (millimetres, reflection);
    }

    /// Whether GPIO1 pulls its line down.
    pub fn holds_low(&self) -> bool {
        let p = &self.pages[0];
        p[INTERRUPT] & 7 != 0 && (p[INTERRUPT_STATUS] != 0) == (p[POLARITY] & 0x10 == 0)
    }

    /// From 0 to 1, by the SplitMix64 method.
    fn roll(&mut self) -> f64 {
        self.dice = self.dice.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.dice ^ self.dice >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ z >> 31) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Millimetres that a measurement is off. The data sheet has a standard deviation of 4 %
    /// at 1.2 m for white and 7 % at 0.7 m for grey, both in 33 ms and with the differences
    /// between sensors in it. Half of that is taken for a single one. More light and more
    /// time make it smaller.
    fn noise(&mut self, signal: f64) -> f64 {
        let usual = 16. / (signal * self.budget() / 0.033).sqrt();
        let (a, b) = (1. - self.roll(), self.roll());
        usual * self.target.2 * (-2. * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
    }

    pub fn address(&self) -> u8 {
        self.pages[0][NEW_ADDRESS] & 0x7f
    }

    pub fn measuring(&self) -> bool {
        self.run.is_some()
    }

    fn word(&self, at: usize) -> u16 {
        u16::from_be_bytes([self.pages[0][at], self.pages[0][at + 1]])
    }

    /// A register number, then values for it and those after it.
    pub fn write(&mut self, bytes: &[u8], now: f64) {
        self.advance(now);
        let Some((register, values)) = bytes.split_first() else { return };
        self.pointer = *register as usize;
        for v in values {
            let at = self.pointer;
            self.pointer = (at + 1) & 255;
            self.set(at, *v, now);
        }
    }

    pub fn read(&mut self, count: usize, now: f64) -> Vec<u8> {
        self.advance(now);
        (0..count)
            .map(|_| {
                let at = self.pointer;
                self.pointer = (at + 1) & 255;
                if at == PAGE { self.page as u8 } else { self.pages[self.page][at] }
            })
            .collect()
    }

    fn set(&mut self, at: usize, v: u8, now: f64) {
        match (self.page, at) {
            (_, PAGE) => self.page = v as usize & 7,
            (0, START) => self.start(v, now),
            (0, CLEAR) => {
                if v & 1 != 0 {
                    self.forget();
                }
            }
            (0, INTERRUPT_STATUS | RESULT..=RESULT_END | MODEL..=REVISION) => {}
            (0, SOFT_RESET) if v & 1 == 0 => {
                (self.pages[0][SOFT_RESET], self.pages[0][MODEL], self.run) = (0, 0, None);
            }
            (0, SOFT_RESET) => {
                if self.pages[0][SOFT_RESET] == 0 {
                    self.reset();
                }
            }
            (7, FACTORY_READY) => {
                self.pages[7][FACTORY_READY] = 1;
                if v == 0 {
                    let data = factory(self.pages[7][FACTORY_INDEX]).to_be_bytes();
                    self.pages[7][FACTORY_DATA..FACTORY_DATA + 4].copy_from_slice(&data);
                }
            }
            (page, _) => self.pages[page][at] = v,
        }
    }

    /// The lowest bit asks for one measurement, which is the last one if they were
    /// continuous. A result that nobody has read yet stays: Adafruit's continuous example
    /// counts on that.
    fn start(&mut self, mode: u8, now: f64) {
        let budget = self.budget();
        let every = match mode {
            m if m & 2 != 0 => 0.,
            m if m & 4 != 0 => {
                let p = &self.pages[0];
                let counts = u32::from_be_bytes([p[PERIOD], p[PERIOD + 1], p[PERIOD + 2], p[PERIOD + 3]]);
                counts as f64 / self.word(OSCILLATOR).max(1) as f64 / 1000.
            }
            m if m & 1 != 0 => {
                // One that has begun is completed.
                let begun = self.run.as_ref().map(|r| r.next).filter(|next| next - budget <= now);
                self.run = Some(Run { next: begun.unwrap_or(now + budget), every: None });
                return;
            }
            _ => {
                self.run = None;
                return;
            }
        };
        self.run = Some(Run { next: now + budget, every: Some(every.max(budget)) });
    }

    fn forget(&mut self) {
        self.pages[0][INTERRUPT_STATUS] = 0;
        self.pages[0][RESULT] &= !1;
    }

    /// Seconds for one measurement, from the time limit of each of its steps.
    fn budget(&self) -> f64 {
        let p = &self.pages[0];
        // Light pulses are counted in groups, which last longer with a longer pulse period.
        let group = |pulse: u8| 2304. * 1.655e-3 * 2. * (pulse as f64 + 1.);
        let limit = |at: usize| (p[at + 1] as f64) * 2f64.powi(p[at] as i32 & 15) + 1.;
        let (early, pre) = ((p[EARLY_TIMEOUT] as f64 + 1.) * group(p[PRE_PULSE]), limit(PRE_TIMEOUT));
        let on = |bit: u8| p[SEQUENCE] >> bit & 1 != 0;
        let mut us = 1910. + 960.;
        if on(4) {
            us += early + 590.;
        }
        if on(3) {
            us += 2. * (early + 690.);
        } else if on(2) {
            us += early + 660.;
        }
        if on(6) {
            us += pre * group(p[PRE_PULSE]) + 660.;
        }
        if on(7) {
            // This limit contains the one of the step before.
            let own = limit(FINAL_TIMEOUT) - if on(6) { pre } else { 0. };
            us += own.max(0.) * group(p[FINAL_PULSE]) + 550.;
        }
        us / 1e6
    }

    /// Finishes the measurements that are due.
    pub fn advance(&mut self, now: f64) {
        let Some(run) = self.run.as_mut().filter(|r| r.next <= now) else { return };
        match run.every {
            Some(every) => run.next += every * ((now - run.next) / every).floor() + every,
            None => self.run = None,
        }
        self.finish();
    }

    fn finish(&mut self) {
        let (distance, reflection, _) = self.target;
        // The data sheet promises 80 cm for a grey target that reflects 17 %, where
        // drivers ask for 0.25 million counts a second. Light thins out with the square.
        let signal = 0.25 * (800. / distance.max(1.)).powi(2) * reflection / 0.17;
        // It cannot tell echoes apart that come later than this. The limits that drivers
        // set for each pulse period come to the 1.2 m and 2.2 m of the data sheet.
        let phase = self.pages[0][PRE_PHASE].min(self.pages[0][FINAL_PHASE]) as f64;
        let farthest = phase / 8. * 1.655e-9 * 299_792_458_000. / 2.;
        let status = if signal < self.word(LEAST_SIGNAL) as f64 / 128. {
            TOO_WEAK
        } else if distance > farthest {
            OUT_OF_PHASE
        } else {
            COMPLETE
        };
        let fine = self.pages[0][RANGE_CONFIG] & 1 != 0;
        // Twelve bits with a sign, in quarters of a millimetre.
        let offset = (self.word(OFFSET) << 4) as i16 as f64 / 16. / 4.;
        let noise = self.noise(signal);
        let millimetres = (distance + offset + noise).clamp(0., NOTHING as f64);
        let range = match status {
            COMPLETE if fine => (millimetres * 4.).round() as u16,
            COMPLETE => millimetres.round() as u16,
            _ => NOTHING * if fine { 4 } else { 1 },
        };
        let signal = signal.min(40.);
        // The real numbers are not published. With these, ST's check of the signal of
        // each detector agrees with the limit above.
        let detectors = (signal / 0.05).clamp(1., DETECTORS);
        let ambient = 0.01;
        let p = &mut self.pages[0];
        p[RESULT] = status << 3 | 1;
        for (at, v) in [(2, detectors * 256.), (6, signal * 128.), (8, ambient * 128.), (10, range as f64)] {
            p[RESULT + at..RESULT + at + 2].copy_from_slice(&(v.round() as u16).to_be_bytes());
        }
        let mode = p[INTERRUPT] & 7;
        // The chip doubles the thresholds.
        let edge = |at: usize| (u16::from_be_bytes([p[at], p[at + 1]]) & 0xfff) as f64 * 2.;
        let seen = if status == COMPLETE { millimetres } else { NOTHING as f64 };
        let (below, above) = (seen < edge(THRESHOLD_LOW), seen > edge(THRESHOLD_HIGH));
        let tell = match mode {
            1 => below,
            2 => above,
            3 => below || above,
            4 => true,
            _ => false,
        };
        if tell {
            p[INTERRUPT_STATUS] = mode;
        }
        // Drivers switch on more reference detectors until these see enough of the light.
        // The first twelve have no aperture and see more.
        let lit = |from: usize, to: usize| (from..to).filter(|i| p[REFERENCE_MAP + i / 8] >> (i % 8) & 1 != 0).count() as f64;
        let reference = (10. * lit(0, 12) + 4. * lit(12, 44)) * 128.;
        self.pages[1][REFERENCE_SIGNAL..REFERENCE_SIGNAL + 2].copy_from_slice(&(reference as u16).to_be_bytes());
    }
}

/// What the factory stored: which reference detectors work, and the name.
fn factory(index: u8) -> u32 {
    // Eighteen letters of seven bits in a row.
    let name = b"VL53L0CXV0DH/1$1  ".iter().fold(0u128, |all, c| all << 7 | *c as u128) << 2;
    match index {
        0x02 => 0x0100_0000,
        0x24 => 0xffff_ffff,
        0x25 => 0xff0f_0000,
        // Five detectors with an aperture.
        0x6b => 0x0000_8500,
        0x77..=0x7a => (name >> (32 * (0x7a - index as u32))) as u32,
        0x7b => 0x1000_0000,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aimed(millimetres: f64, reflection: f64) -> Vl53l0x {
        let mut c = Vl53l0x::new(0);
        c.aim(millimetres, reflection, 0.);
        c
    }
    fn get(c: &mut Vl53l0x, at: u8, count: usize, now: f64) -> Vec<u8> {
        c.write(&[at], now);
        c.read(count, now)
    }
    fn range(c: &mut Vl53l0x, now: f64) -> u16 {
        let b = get(c, 0x1e, 2, now);
        u16::from_be_bytes([b[0], b[1]])
    }
    fn ready(c: &mut Vl53l0x, now: f64) -> bool {
        get(c, 0x13, 1, now)[0] & 7 != 0
    }
    /// One measurement, with the driver's error code.
    fn single(c: &mut Vl53l0x) -> (u16, u8) {
        c.write(&[0, 1], 0.);
        let mm = range(c, 1.);
        c.write(&[0x0b, 1], 1.);
        (mm, get(c, 0x14, 1, 1.)[0] >> 3 & 15)
    }

    #[test]
    fn a_fresh_sensor_has_the_data_sheets_reference_values() {
        let mut c = Vl53l0x::new(0);
        assert_eq!(get(&mut c, 0xc0, 3, 0.), [0xee, 0xaa, 0x10]);
        assert_eq!((get(&mut c, 0x51, 2, 0.), get(&mut c, 0x61, 2, 0.)), (vec![0, 0x99], vec![0, 0]));
        c.write(&[0xc0, 1, 2, 3], 0.);
        assert_eq!(get(&mut c, 0xc0, 3, 0.), [0xee, 0xaa, 0x10], "read-only");
        assert_eq!((c.address(), c.measuring()), (0x29, false));
    }

    #[test]
    fn a_single_measurement_takes_its_time_and_ends() {
        let mut c = aimed(321., 0.88);
        c.write(&[0, 1], 5.);
        assert_eq!(get(&mut c, 0, 1, 5.), [0], "the start bit clears itself");
        let budget = c.budget();
        assert!((0.02..0.06).contains(&budget), "{budget}");
        assert!(!ready(&mut c, 5. + budget * 0.99) && ready(&mut c, 5. + budget * 1.01));
        assert_eq!(range(&mut c, 5.1), 321);
        c.write(&[0x0b, 1], 5.1);
        assert!(!ready(&mut c, 9.), "no second result");
        c.aim(400., 0.88, 0.);
        assert_eq!(range(&mut c, 9.), 321, "and the old one stays");
    }

    #[test]
    fn continuous_measurements_follow_the_target_until_stopped() {
        let mut c = aimed(300., 0.88);
        c.write(&[0, 2], 0.);
        let budget = c.budget();
        for (i, mm) in [300u16, 500, 700].into_iter().enumerate() {
            c.aim(mm as f64, 0.88, 0.);
            let now = budget * (i as f64 + 1.01);
            assert!(ready(&mut c, now));
            assert_eq!(range(&mut c, now), mm);
            c.write(&[0x0b, 1], now);
            assert!(!ready(&mut c, now + budget / 2.));
        }
        c.write(&[0, 1], 0.2);
        c.write(&[0x0b, 1], 0.2);
        assert!(ready(&mut c, 9.) && !c.measuring(), "the last one is completed");
        c.write(&[0x0b, 1], 9.);
        c.write(&[0, 2], 9.);
        c.write(&[0, 0], 9.);
        assert!(!c.measuring() && !ready(&mut c, 9.5));
        // 100 ms apart, in the units of its own clock.
        c.write(&[&[4u8][..], &(100u32 * 1000).to_be_bytes()].concat(), 10.);
        c.write(&[0, 4], 10.);
        let seen = (0..1000).filter(|i| {
            let now = 10. + *i as f64 / 1000.;
            let there = ready(&mut c, now);
            c.write(&[0x0b, 1], now);
            there
        });
        assert_eq!(seen.count(), 10);
    }

    #[test]
    fn it_reaches_as_far_as_the_data_sheet_says() {
        assert_eq!(single(&mut aimed(780., 0.17)), (780, COMPLETE), "80 cm for grey");
        assert_eq!(single(&mut aimed(820., 0.17)), (8190, TOO_WEAK));
        assert_eq!(single(&mut aimed(1200., 0.88)), (1200, COMPLETE), "1.2 m for white");
        assert_eq!(single(&mut aimed(1300., 0.88)), (8190, OUT_OF_PHASE));
        // The long range profile: a weaker signal will do, with longer pulse periods.
        let mut far = aimed(2000., 0.88);
        far.write(&[0x44, 0, 13], 0.);
        far.write(&[0x57, 0x50], 0.);
        far.write(&[0x48, 0x48], 0.);
        assert_eq!(single(&mut far), (2000, COMPLETE));
        far.aim(2300., 0.88, 0.);
        assert_eq!(single(&mut far), (8190, OUT_OF_PHASE));
    }

    #[test]
    fn thresholds_choose_what_is_told() {
        let mut c = aimed(300., 0.88);
        // Out of the window from 200 to 400 mm.
        c.write(&[0x0a, 3], 0.);
        c.write(&[0x0c, 0, 200, 0, 100], 0.);
        c.write(&[0, 2], 0.);
        assert!(!ready(&mut c, 1.));
        c.aim(150., 0.88, 0.);
        assert!(ready(&mut c, 2.));
        c.write(&[0x0b, 1], 2.);
        c.aim(450., 0.88, 0.);
        assert!(ready(&mut c, 3.));
    }

    #[test]
    fn readings_scatter_as_the_data_sheet_allows() {
        let spread = |mm: f64, reflection: f64, more: &[u8]| {
            let mut c = Vl53l0x::new(7);
            c.aim(mm, reflection, 1.);
            if !more.is_empty() {
                c.write(more, 0.);
            }
            let all: Vec<f64> = (0..2000).map(|_| single(&mut c).0 as f64).collect();
            let mean = all.iter().sum::<f64>() / all.len() as f64;
            assert!((mean - mm).abs() < 2., "{mean} for {mm}");
            (all.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / all.len() as f64).sqrt() / mm
        };
        let (white, grey, near) = (spread(1200., 0.88, &[]), spread(700., 0.17, &[]), spread(100., 0.88, &[]));
        assert!((0.012..0.04).contains(&white) && (0.025..0.07).contains(&grey) && near < 0.025, "{white} {grey} {near}");
        // Four times the light pulses of the last step.
        assert!(spread(1200., 0.88, &[0x71, 3, 0xfe]) < white * 0.7);
        let row = |id| {
            let mut c = Vl53l0x::new(id);
            c.aim(800., 0.88, 1.);
            std::array::from_fn::<u16, 5, _>(|_| single(&mut c).0)
        };
        assert!(row(1) == row(1) && row(1) != row(2));
    }

    #[test]
    fn the_interrupt_pin_is_low_until_the_result_is_taken() {
        let mut c = aimed(300., 0.88);
        c.write(&[0, 1], 0.);
        assert!(!c.holds_low());
        c.advance(1.);
        assert!(c.holds_low());
        c.write(&[0x84, 0x10], 1.);
        assert!(!c.holds_low(), "the other way round");
        c.write(&[0x84, 0], 1.);
        c.write(&[0x0b, 1], 1.);
        assert!(!c.holds_low());
    }

    #[test]
    fn a_calibrated_offset_and_fractions_change_the_result() {
        let mut c = aimed(300., 0.88);
        c.write(&[0x28, 0x0f, 0xd8], 0.);
        assert_eq!(single(&mut c).0, 290, "minus 40 quarters");
        c.write(&[0x09, 1], 0.);
        assert_eq!(single(&mut c).0, 1160);
    }

    #[test]
    fn pages_are_apart_and_a_reset_forgets_the_address() {
        let mut c = Vl53l0x::new(0);
        c.write(&[0xff, 1], 0.);
        c.write(&[0x00, 1], 0.);
        c.write(&[0x8a, 0x44], 0.);
        assert!(!c.measuring(), "register 0 of page 1 starts nothing");
        assert_eq!((get(&mut c, 0x91, 1, 0.), c.address()), (vec![0x3c], 0x29));
        c.write(&[0xff, 0], 0.);
        c.write(&[0x8a, 0x30], 0.);
        assert_eq!(c.address(), 0x30);
        c.write(&[0xbf, 0], 0.);
        assert_eq!(get(&mut c, 0xc0, 1, 0.), [0]);
        c.write(&[0xbf, 1], 0.);
        assert_eq!((get(&mut c, 0xc0, 1, 0.), c.address()), (vec![0xee], 0x29));
    }
}
