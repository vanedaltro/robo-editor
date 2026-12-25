//! An MPU-6050 accelerometer and gyroscope, and how it is being moved.

use std::f64::consts::TAU;

const GYRO_CONFIG: usize = 0x1b;
const ACCEL_CONFIG: usize = 0x1c;
const INT_STATUS: usize = 0x3a;
const SAMPLES: usize = 0x3b;
const USER_CTRL: usize = 0x6a;
const POWER_1: usize = 0x6b;
const POWER_2: usize = 0x6c;
const WHO_AM_I: usize = 0x75;
/// Degrees Celsius of a room, warmed a little by the chip.
const TEMPERATURE: f64 = 26.;

/// The sensor in someone's hand: it swings to the angles asked for, so the
/// gyroscope sees the same movement as the accelerometer.
#[derive(Default)]
pub struct Motion {
    aim: Option<[f64; 2]>,
    /// Pitch and roll in degrees, and how fast they change.
    angle: [f64; 2],
    rate: [f64; 2],
    /// Turning about the vertical, in degrees per second.
    spin: f64,
    /// 0 to 1.
    shake: f64,
}

impl Motion {
    pub fn aim(&mut self, pitch: f64, roll: f64, spin: f64, shake: f64) {
        if self.aim.replace([pitch, roll]).is_none() {
            self.angle = [pitch, roll];
        }
        (self.spin, self.shake) = (spin, shake);
    }

    pub fn advance(&mut self, dt: f64) {
        let Some(aim) = self.aim else { return };
        for (i, target) in aim.into_iter().enumerate() {
            let left = target - self.angle[i];
            let step = if left.abs() < 0.02 { left } else { left * (dt / 0.08).min(1.) };
            self.angle[i] += step;
            self.rate[i] = step / dt;
        }
    }

    /// Acceleration in g and rotation in degrees per second, for X, Y and Z.
    fn sense(&self, seconds: f64) -> ([f64; 3], [f64; 3]) {
        let [(sp, cp), (sr, cr)] = self.angle.map(|a| a.to_radians().sin_cos());
        let ([pitch, roll], spin) = (self.rate, self.spin);
        let wave = |hz: f64, phase: f64| self.shake * (TAU * (hz * seconds + phase)).sin();
        // At rest the sensor feels the table pushing up with 1 g.
        let force = [-sp + 1.5 * wave(7., 0.), cp * sr + 1.2 * wave(6.1, 0.3), cp * cr + wave(8.3, 0.6)];
        let turn = [
            roll - sp * spin + 90. * wave(7., 0.2),
            cr * pitch + cp * sr * spin + 90. * wave(6.1, 0.5),
            cr * cp * spin - sr * pitch + 60. * wave(8.3, 0.1),
        ];
        (force, turn)
    }
}

pub struct Mpu6050 {
    registers: [u8; 128],
    /// Where the next read starts.
    pointer: usize,
    pub motion: Motion,
}

impl Mpu6050 {
    pub fn new() -> Self {
        let mut m = Self { registers: [0; 128], pointer: 0, motion: Motion::default() };
        m.reset();
        m
    }

    pub fn reset(&mut self) {
        self.registers = [0; 128];
        self.registers[POWER_1] = 0x40;
        // The same at either address.
        self.registers[WHO_AM_I] = 0x68;
    }

    pub fn awake(&self) -> bool {
        self.registers[POWER_1] & 0x40 == 0
    }

    pub fn trouble(&self) -> Option<&'static str> {
        (self.registers[USER_CTRL] & 0xc0 != 0)
            .then_some("The FIFO and motion processor (DMP) are not simulated. Read the acceleration and gyro registers instead.")
    }

    /// A register number, then values for it and those after it.
    pub fn write(&mut self, bytes: &[u8]) {
        let Some((register, values)) = bytes.split_first() else { return };
        self.pointer = *register as usize & 127;
        for v in values {
            match self.pointer {
                POWER_1 if v & 0x80 != 0 => self.reset(),
                INT_STATUS..USER_CTRL | WHO_AM_I => {}
                // The lowest bits restart parts of the chip and clear themselves.
                USER_CTRL => self.registers[USER_CTRL] = v & 0xf0,
                r => self.registers[r] = *v,
            }
            self.pointer = (self.pointer + 1) & 127;
        }
    }

    pub fn read(&mut self, count: usize, seconds: f64) -> Vec<u8> {
        self.sample(seconds);
        (0..count)
            .map(|_| {
                let v = self.registers[self.pointer];
                self.pointer = (self.pointer + 1) & 127;
                v
            })
            .collect()
    }

    /// Asleep, the sample registers keep what they last held.
    fn sample(&mut self, seconds: f64) {
        if !self.awake() {
            return;
        }
        let (force, turn) = self.motion.sense(seconds);
        let range = |r: usize| (self.registers[r] >> 3 & 3) as i32;
        let per_g = 16384. / 2f64.powi(range(ACCEL_CONFIG));
        let per_degree = 131. / 2f64.powi(range(GYRO_CONFIG));
        let standby = self.registers[POWER_2];
        let warm = self.registers[POWER_1] & 8 == 0;
        // In register order, each with the bit that puts it on standby.
        let values = [
            (force[0] * per_g, standby & 0x20 == 0),
            (force[1] * per_g, standby & 0x10 == 0),
            (force[2] * per_g, standby & 0x08 == 0),
            ((TEMPERATURE - 36.53) * 340., warm),
            (turn[0] * per_degree, standby & 0x04 == 0),
            (turn[1] * per_degree, standby & 0x02 == 0),
            (turn[2] * per_degree, standby & 0x01 == 0),
        ];
        for (i, (v, _)) in values.into_iter().enumerate().filter(|(_, (_, on))| *on) {
            // `as` saturates, as the sensor does beyond its range.
            let at = SAMPLES + 2 * i;
            self.registers[at..at + 2].copy_from_slice(&(v.round() as i16).to_be_bytes());
        }
        self.registers[INT_STATUS] = 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn awake() -> Mpu6050 {
        let mut m = Mpu6050::new();
        m.motion.aim(0., 0., 0., 0.);
        m.write(&[0x6b, 0]);
        m
    }
    fn words(m: &mut Mpu6050) -> Vec<i16> {
        m.write(&[0x3b]);
        m.read(14, 0.).chunks(2).map(|b| i16::from_be_bytes([b[0], b[1]])).collect()
    }

    #[test]
    fn sleeps_until_woken_and_resets() {
        let mut m = Mpu6050::new();
        m.motion.aim(0., 0., 0., 0.);
        assert_eq!(words(&mut m), [0; 7]);
        m.write(&[0x75, 0xff]);
        m.write(&[0x75]);
        assert_eq!(m.read(1, 0.), [0x68], "who am I is read-only");
        m.write(&[0x6b, 0]);
        assert_eq!(words(&mut m)[..3], [0, 0, 16384]);
        m.write(&[0x6b, 0x80]);
        assert!(!m.awake() && words(&mut m) == [0; 7]);
    }

    #[test]
    fn ranges_scale_and_saturate() {
        let mut m = awake();
        m.motion.aim(0., 0., 300., 0.);
        assert_eq!(words(&mut m)[6], i16::MAX, "300 deg/s is beyond the 250 range");
        m.write(&[0x1b, 0x08, 0x18]);
        let w = words(&mut m);
        assert_eq!((w[2], w[6]), (2048, 19650));
    }

    #[test]
    fn gyro_and_accelerometer_agree_on_a_tilt() {
        let mut m = awake();
        m.motion.aim(0., 40., 0., 0.);
        let mut turned = 0.;
        for _ in 0..200 {
            m.motion.advance(0.01);
            turned += m.motion.sense(0.).1[0] * 0.01;
        }
        let w = words(&mut m);
        let roll = (w[1] as f64).atan2(w[2] as f64).to_degrees();
        assert!((roll - 40.).abs() < 0.1 && (turned - 40.).abs() < 0.1, "{roll} {turned}");
        assert_eq!(w[4], 0, "still again");
    }

    #[test]
    fn shaking_moves_every_axis() {
        let mut m = awake();
        m.motion.aim(0., 0., 0., 1.);
        let spread = |axis: usize| {
            let v: Vec<f64> = (0..100).map(|i| m.motion.sense(i as f64 * 0.01).0[axis]).collect();
            v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min)
        };
        assert!((0..3).all(|a| spread(a) > 1.));
    }

    #[test]
    fn the_fifo_says_it_is_missing() {
        let mut m = awake();
        assert!(m.trouble().is_none());
        m.write(&[0x6a, 0x40]);
        assert!(m.trouble().is_some());
    }
}
