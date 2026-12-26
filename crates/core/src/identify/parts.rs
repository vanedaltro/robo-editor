//! Which part answers at an I2C address.

use crate::circuit::Kind;

struct Part {
    name: &'static str,
    addresses: &'static [u8],
    /// A register whose content identifies the part, and that content.
    id: Option<(u8, &'static [u8])>,
    /// Another address that answers too when this part is there.
    with: Option<u8>,
    /// Its twin in Solder's circuit.
    kind: Option<Kind>,
}

const fn id(name: &'static str, addresses: &'static [u8], register: u8, values: &'static [u8]) -> Part {
    Part { name, addresses, id: Some((register, values)), with: None, kind: None }
}
const fn plain(name: &'static str, addresses: &'static [u8]) -> Part {
    Part { name, addresses, id: None, with: None, kind: None }
}

const INERTIAL: &[u8] = &[0x68, 0x69];
const WEATHER: &[u8] = &[0x76, 0x77];
const EXPANDER: &[u8] = &[0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27];

/// Common hobby parts, likeliest first. IDs come from the data sheets. Before
/// adding one, check what else lives at the address: asking for a register
/// writes its number, and to some chips a lone byte is an order. So nothing is
/// asked at 0x20-0x27 and 0x38-0x3F (PCF8574: sets its outputs), at 0x40
/// (HTU21D: 0xFE resets it, the INA226 keeps its ID there) or 0x70-0x75
/// (TCA9548A: switches channels). At 0x76 and 0x77 the last question is for
/// register 0, which switches a TCA9548A back off.
static PARTS: &[Part] = &[
    Part { kind: Some(Kind::MotionSensor), ..id("MPU-6050 motion sensor", INERTIAL, 0x75, &[0x68]) },
    id("MPU-6500 motion sensor", INERTIAL, 0x75, &[0x70]),
    id("MPU-9250 motion sensor with compass", INERTIAL, 0x75, &[0x71]),
    id("MPU-9255 motion sensor with compass", INERTIAL, 0x75, &[0x73]),
    id("BMI160 motion sensor", INERTIAL, 0x00, &[0xD1]),
    id("ICM-20948 motion sensor with compass", INERTIAL, 0x00, &[0xEA]),
    // DS3231 modules carry a memory chip at 0x57.
    Part { with: Some(0x57), ..plain("DS3231 clock", &[0x68]) },
    plain("DS1307 clock", &[0x68]),
    plain("PCF8523 clock", &[0x68]),
    id("LSM6DS3 motion sensor", &[0x6A, 0x6B], 0x0F, &[0x69]),
    id("LSM6DS3TR-C or LSM6DSL motion sensor", &[0x6A, 0x6B], 0x0F, &[0x6A]),
    id("LSM6DSO motion sensor", &[0x6A, 0x6B], 0x0F, &[0x6C]),
    id("BME280 temperature, humidity and pressure sensor", WEATHER, 0xD0, &[0x60]),
    id("BMP280 temperature and pressure sensor", WEATHER, 0xD0, &[0x56, 0x57, 0x58]),
    id("BME680 or BME688 air sensor", WEATHER, 0xD0, &[0x61]),
    id("BMP180 pressure sensor", &[0x77], 0xD0, &[0x55]),
    id("BMP388 pressure sensor", WEATHER, 0x00, &[0x50]),
    plain("MS5611 pressure sensor", WEATHER),
    Part { kind: Some(Kind::LaserSensor), ..id("VL53L0X distance sensor", &[0x29], 0xC0, &[0xEE]) },
    id("BNO055 orientation sensor", &[0x28, 0x29], 0x00, &[0xA0]),
    plain("VL53L1X distance sensor", &[0x29]),
    plain("TCS34725 colour sensor", &[0x29]),
    plain("TSL2591 light sensor", &[0x29]),
    id("ADXL345 accelerometer", &[0x1D, 0x53], 0x00, &[0xE5]),
    id("HMC5883L compass", &[0x1E], 0x0A, &[0x48]),
    plain("QMC5883L compass", &[0x0D]),
    plain("LIS3DH accelerometer", &[0x18, 0x19]),
    plain("MCP9808 temperature sensor", &[0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F]),
    Part { kind: Some(Kind::Oled), ..plain("SSD1306 display", &[0x3C, 0x3D]) },
    plain("SH1106 display", &[0x3C, 0x3D]),
    // PCA9685 answers at 0x70 as well until told otherwise.
    Part { with: Some(0x70), ..plain("PCA9685 servo driver", &[0x40, 0x41, 0x42, 0x43]) },
    plain("INA219 current sensor", &[0x40, 0x41, 0x44, 0x45]),
    plain("INA226 current sensor", &[0x40, 0x41, 0x44, 0x45]),
    plain("HTU21D or Si7021 humidity sensor", &[0x40]),
    plain("SHT3x humidity sensor", &[0x44, 0x45]),
    plain("AHT10, AHT20 or AHT21 humidity sensor", &[0x38]),
    plain("FT6206 touch screen", &[0x38]),
    plain("APDS-9960 gesture and colour sensor", &[0x39]),
    plain("TSL2561 light sensor", &[0x29, 0x39, 0x49]),
    plain("ADS1115 or ADS1015 analog converter", &[0x48, 0x49, 0x4A, 0x4B]),
    plain("LM75 or TMP102 temperature sensor", &[0x48, 0x49, 0x4A, 0x4B]),
    plain("PCF8591 analog converter", &[0x48, 0x49, 0x4A, 0x4B]),
    plain("BH1750 light sensor", &[0x23, 0x5C]),
    plain("PCF8574 pin expander, as on the back of character LCDs", EXPANDER),
    plain("MCP23017 pin expander", EXPANDER),
    plain("PCF8574A pin expander, as on the back of character LCDs", &[0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F]),
    plain("AS5600 magnetic angle sensor", &[0x36]),
    plain("MAX17048 battery gauge", &[0x36]),
    id("MAX30102 pulse sensor", &[0x57], 0xFF, &[0x15]),
    plain("AT24C32 memory, as on DS3231 clock modules", &[0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57]),
    plain("MLX90614 infrared thermometer", &[0x5A]),
    plain("MPR121 touch sensor", &[0x5A, 0x5B, 0x5C, 0x5D]),
    plain("DRV2605 vibration driver", &[0x5A]),
    plain("CCS811 air sensor", &[0x5A, 0x5B]),
    plain("MCP4725 voltage output", &[0x60, 0x61, 0x62, 0x63]),
    plain("Si5351 clock generator", &[0x60]),
    plain("SCD4x CO2 sensor", &[0x62]),
    plain("TCA9548A bus switch", &[0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77]),
    plain("HT16K33 LED display driver", &[0x70, 0x71, 0x72, 0x73]),
    Part { with: Some(0x40), ..plain("PCA9685 servo driver, at the address that all of them share", &[0x70]) },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub address: u8,
    /// `None` if Solder knows no part for this address.
    pub name: Option<&'static str>,
    /// Whether an ID register confirmed the name. If not, it is a guess.
    pub sure: bool,
    /// What else has this address.
    pub others: Vec<&'static str>,
    /// The matching part of Solder's circuit, which the user may want to add.
    pub kind: Option<Kind>,
}

impl Found {
    pub fn text(&self) -> String {
        let mut out = format!("0x{:02X}  ", self.address);
        match self.name {
            Some(n) if self.sure => out += n,
            Some(n) => out += &format!("Probably {n}, going by the address alone"),
            None => out += "A part that Solder does not know",
        }
        if !self.others.is_empty() {
            out += &format!(". Could also be: {}", self.others.join("; "));
        }
        out
    }
}

/// Names what answered. `read` fetches a register, or `None` if the part did
/// not give it. A part is asked only for registers that [`PARTS`] names for its
/// address, and no more once it is identified.
pub(super) fn recognise<E>(addresses: &[u8], mut read: impl FnMut(u8, u8) -> Result<Option<u8>, E>) -> Result<Vec<Found>, E> {
    addresses.iter().map(|&address| {
        let mut possible: Vec<&Part> = PARTS.iter().filter(|p| p.addresses.contains(&address)).collect();
        let mut asked = Vec::new();
        for (register, _) in possible.clone().iter().filter_map(|p| p.id) {
            if asked.contains(&register) {
                continue;
            }
            asked.push(register);
            let Some(value) = read(address, register)? else { continue };
            let is = |p: &&&Part| p.id.is_some_and(|(r, v)| r == register && v.contains(&value));
            if let Some(p) = possible.iter().find(is) {
                return Ok(Found { address, name: Some(p.name), sure: true, others: Vec::new(), kind: p.kind });
            }
            possible.retain(|p| p.id.is_none_or(|(r, _)| r != register));
        }
        possible.sort_by_key(|p| !p.with.is_some_and(|a| addresses.contains(&a)));
        let first = possible.first();
        Ok(Found {
            address,
            name: first.map(|p| p.name),
            sure: false,
            others: possible.iter().skip(1).map(|p| p.name).collect(),
            kind: first.and_then(|p| p.kind),
        })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(addresses: &[u8], registers: &[(u8, u8, u8)]) -> Vec<Found> {
        recognise(addresses, |a, r| Ok::<_, ()>(registers.iter().find(|x| (x.0, x.1) == (a, r)).map(|x| x.2))).unwrap()
    }

    #[test]
    fn an_id_register_decides_between_parts_that_share_an_address() {
        for (address, register, value, name) in [
            (0x68, 0x75, 0x68, "MPU-6050"), (0x69, 0x75, 0x70, "MPU-6500"), (0x68, 0x75, 0x71, "MPU-9250"), (0x69, 0x00, 0xD1, "BMI160"),
            (0x6B, 0x0F, 0x69, "LSM6DS3 "), (0x76, 0xD0, 0x60, "BME280"), (0x77, 0xD0, 0x58, "BMP280"), (0x29, 0xC0, 0xEE, "VL53L0X"),
        ] {
            let f = &at(&[address], &[(address, register, value)])[0];
            assert!(f.sure && f.name.unwrap().starts_with(name) && f.others.is_empty(), "{f:?}");
            assert_eq!(f.kind, match name { "MPU-6050" => Some(Kind::MotionSensor), "VL53L0X" => Some(Kind::LaserSensor), _ => None });
        }
    }

    #[test]
    fn an_address_alone_is_only_a_guess_with_its_alternatives() {
        let f = &at(&[0x3C], &[])[0];
        assert_eq!((f.sure, f.kind), (false, Some(Kind::Oled)));
        assert!(f.text().starts_with("0x3C  Probably SSD1306") && f.text().contains("SH1106"), "{}", f.text());
        assert!(at(&[0x48], &[])[0].text().contains("Probably ADS1115"));
        let unknown = &at(&[0x0B], &[])[0];
        assert_eq!((unknown.name, unknown.kind), (None, None));
    }

    #[test]
    fn a_wrong_id_rules_parts_out_and_silence_does_not() {
        let clock = &at(&[0x57, 0x68], &[(0x68, 0x75, 0x00), (0x68, 0x00, 0x24)])[1];
        assert_eq!((clock.name, clock.kind), (Some("DS3231 clock"), None));
        assert!(!clock.others.iter().any(|o| o.contains("MPU")));
        let silent = &at(&[0x68], &[])[0];
        assert_eq!((silent.name, silent.sure), (Some("MPU-6050 motion sensor"), false));
        assert!(at(&[0x1E], &[(0x1E, 0x0A, 1)])[0].name.unwrap().contains("MCP9808"));
    }

    #[test]
    fn a_second_address_helps_the_guess() {
        assert!(at(&[0x40, 0x70], &[]).iter().all(|f| f.name.unwrap().contains("PCA9685")));
        assert!(at(&[0x41, 0x44], &[])[1].name.unwrap().contains("INA219"));
        assert!(at(&[0x70], &[])[0].name.unwrap().contains("TCA9548A"));
    }

    #[test]
    fn nothing_is_asked_where_a_register_number_would_be_an_order() {
        for a in (0x20..=0x27).chain(0x38..=0x40).chain(0x70..=0x75) {
            recognise(&[a], |a, r| Err::<Option<u8>, _>((a, r))).unwrap();
        }
        for a in [0x76, 0x77] {
            let mut asked = Vec::new();
            recognise(&[a], |_, r| { asked.push(r); Ok::<_, ()>(None) }).unwrap();
            assert_eq!(asked.last(), Some(&0));
        }
    }
}
