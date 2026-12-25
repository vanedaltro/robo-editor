//! What a chip says about itself, read from what esptool prints.

use super::native;
use crate::board::{BOARDS, Board, Chip};
use crate::project::Project;
use crate::serial::Port;
use regex::Regex;
use std::fmt;
use std::sync::LazyLock;

/// Identifies one single board, so it does not end up in logs by accident: only
/// `reveal` gives it out, for when the user asks to see it.
#[derive(Clone, PartialEq, Eq)]
pub struct Mac(String);

impl Mac {
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Mac {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Mac(hidden)")
    }
}

/// Everything but the name may be unknown: esptool changes its wording, and not
/// every chip knows everything about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipInfo {
    /// Such as "ESP32-D0WD-V3".
    pub name: String,
    /// `None` for chips that Solder does not support.
    pub chip: Option<Chip>,
    pub revision: Option<String>,
    /// As esptool lists them, such as "Wi-Fi" and "Dual Core".
    pub features: Vec<String>,
    pub crystal_mhz: Option<u32>,
    pub flash_kb: Option<u32>,
    /// Only PSRAM inside the chip. A separate one on the module stays unknown.
    pub psram_mb: Option<u32>,
    pub mac: Option<Mac>,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).unwrap());
    };
}
// Both the wording of esptool 5 and that of the versions before it.
re!(TYPE, r"(?i)^(?:chip type:|chip is|detected chip type:)\s*(ESP[\w-]+)[^\n]*?(?:revision:?\s*(v?[\d.]+))?\)?\s*$");
re!(FAMILY, r"(?i)^(?:connected to|detecting chip type\W*|chip type:|chip is)\s*(ESP32(?:-?[A-Z]\d+\b)?)");
re!(FEATURES, r"(?i)^features:\s*(.+)$");
re!(CRYSTAL, r"(?i)^crystal\b.*?(\d+)\s*MHz");
re!(FLASH, r"(?i)flash size:\s*(\d+)\s*([KM])B");
re!(PSRAM, r"(?i)PSRAM\D*?(\d+)\s*MB");
re!(MAC, r"(?i)^(?:base )?mac:\s*((?:[0-9a-f]{2}:){5,7}[0-9a-f]{2})");

pub(super) fn parse(lines: &[String]) -> Option<ChipInfo> {
    let find = |re: &Regex| lines.iter().find_map(|l| re.captures(l.trim()));
    let family = find(&FAMILY).map(|c| c[1].to_uppercase());
    let kind = find(&TYPE);
    let name = kind.as_ref().map(|c| c[1].to_string()).or(family.clone())?;
    let features: Vec<String> = find(&FEATURES)
        .map(|c| c[1].split(',').map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect())
        .unwrap_or_default();
    let number = |c: regex::Captures| c[1].parse::<u32>().ok();
    Some(ChipInfo {
        chip: match family.as_deref().unwrap_or(&name) {
            "ESP32-S3" => Some(Chip::Esp32S3),
            "ESP32-C3" => Some(Chip::Esp32C3),
            // The first generation has suffixes of its own, such as ESP32-D0WD.
            // The "0" keeps later families out, which have names like ESP32-C6.
            "ESP32" if !newer(&name) => Some(Chip::Esp32),
            "ESP32-D0" | "ESP32-D2" | "ESP32-S0" | "ESP32-U4" => Some(Chip::Esp32),
            _ => None,
        },
        name,
        revision: kind.and_then(|c| Some(c.get(2)?.as_str().trim_start_matches('v').to_string())),
        crystal_mhz: find(&CRYSTAL).and_then(number),
        flash_kb: find(&FLASH).and_then(|c| Some(c[1].parse::<u32>().ok()? * if c[2].eq_ignore_ascii_case("M") { 1024 } else { 1 })),
        psram_mb: features.iter().find_map(|f| PSRAM.captures(f)).and_then(number),
        mac: find(&MAC).map(|c| Mac(c[1].to_string())),
        features,
    })
}

/// Whether a full name belongs to a later family than the original ESP32.
fn newer(name: &str) -> bool {
    let mut rest = name.trim_start_matches("ESP32").trim_start_matches('-').chars();
    match (rest.next(), rest.next(), rest.next()) {
        (Some('C' | 'H' | 'P' | 'E'), Some(d), _) => d.is_ascii_digit(),
        (Some('S'), Some(d), _) => ('1'..='9').contains(&d),
        _ => false,
    }
}

fn size(kb: u32) -> String {
    if kb >= 1024 { format!("{} MB", kb / 1024) } else { format!("{kb} KB") }
}

impl ChipInfo {
    fn has(&self, what: &str) -> bool {
        self.features.iter().any(|f| f.starts_with(what))
    }

    pub fn wifi(&self) -> bool {
        self.has("Wi-Fi") || self.has("WiFi")
    }

    pub fn bluetooth(&self) -> bool {
        self.has("BT") || self.has("Bluetooth")
    }

    pub fn cores(&self) -> Option<u32> {
        if self.has("Dual Core") { Some(2) } else { self.has("Single Core").then_some(1) }
    }

    /// One fact per line, without the MAC address.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![match &self.revision {
            Some(r) => format!("{}, revision {r}", self.name),
            None => self.name.clone(),
        }];
        if !self.features.is_empty() {
            let has = |yes, what: &str| format!("{what}: {}", if yes { "yes" } else { "no" });
            out.push(format!("{}, {}", has(self.wifi(), "Wi-Fi"), has(self.bluetooth(), "Bluetooth")));
            out.push(format!("The chip lists: {}", self.features.join(", ")));
        }
        if let Some(mhz) = self.crystal_mhz {
            out.push(format!("{mhz} MHz crystal"));
        }
        out.push(match self.flash_kb {
            Some(kb) => format!("{} flash", size(kb)),
            None => "Flash size unknown".into(),
        });
        out.push(match self.psram_mb {
            Some(mb) => format!("{mb} MB PSRAM in the chip"),
            None => "No PSRAM reported. A separate PSRAM chip would not show here".into(),
        });
        out
    }
}

/// Boards this could be, most likely first. A chip does not know its board, so
/// never say more than "could be".
pub fn suggest(info: &ChipInfo, port: Option<&Port>) -> Vec<&'static Board> {
    let mut out: Vec<_> = BOARDS.iter()
        .filter(|b| Some(b.chip) == info.chip && info.flash_kb.is_none_or(|kb| b.flash_mb() * 1024 <= kb))
        .collect();
    out.sort_by_key(|b| match port {
        Some(p) if b.id.starts_with("xiao") => if p.usb.vid == super::SEEED { 0 } else { 2 },
        // The SuperMini has no bridge chip, and the C3 DevKitM has nothing else.
        Some(p) if b.chip == Chip::Esp32C3 && native(p) != b.usb_on_top => 2,
        _ => 1,
    });
    out
}

/// Where the project expects something else than what was found.
pub fn disagreements(info: &ChipInfo, project: &Project) -> Vec<String> {
    let board = project.board;
    if info.chip != Some(board.chip) {
        return vec![format!(
            "The project is set to the {}, which has an {}, but this board has an {}. Choose another board in Solder, or uploads will fail.",
            board.name, board.chip.name(), info.name)];
    }
    static OWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*board_upload\.flash_size\s*=\s*(\d+)\s*MB").unwrap());
    let ini = std::fs::read_to_string(project.root.join("platformio.ini")).unwrap_or_default();
    let expected = OWN.captures(&ini).and_then(|c| c[1].parse().ok()).unwrap_or(board.flash_mb());
    match info.flash_kb {
        Some(kb) if expected * 1024 > kb => vec![format!(
            "The project expects {expected} MB of flash, but this board has {}. Set board_upload.flash_size in platformio.ini, or the \
             program may not start.", size(kb))],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identify::tests::port;

    fn read(text: &str) -> Option<ChipInfo> {
        parse(&text.lines().map(String::from).collect::<Vec<_>>())
    }

    // Printed by esptool 5.4 for an emulated chip, but for the features.
    const C3: &str = "esptool v5.4.0\nDetecting chip type... ESP32-C3\nConnected to ESP32-C3 on /dev/x:\n\
        Chip type:          ESP32-C3 (QFN32) (revision v0.3)\n\
        Features:           Wi-Fi, BT 5 (LE), Single Core, 160MHz, Embedded Flash 4MB (XMC)\n\
        Crystal frequency:  40MHz\nMAC:                12:34:56:78:9a:bc\n\nUploading stub flasher...\n\
        Flash Memory Information:\n=========================\nManufacturer: c8\nDevice: 4016\nDetected flash size: 4MB\n";

    #[test]
    fn a_full_answer_is_understood_and_keeps_the_mac_to_itself() {
        let i = read(C3).unwrap();
        assert_eq!((i.name.as_str(), i.chip, i.revision.as_deref()), ("ESP32-C3", Some(Chip::Esp32C3), Some("0.3")));
        assert_eq!((i.wifi(), i.bluetooth(), i.cores()), (true, true, Some(1)));
        assert_eq!((i.crystal_mhz, i.flash_kb, i.psram_mb), (Some(40), Some(4096), None));
        assert_eq!(i.mac.as_ref().unwrap().reveal(), "12:34:56:78:9a:bc");
        assert!(!format!("{i:?} {:?}", i.lines()).contains("12:34"));
        let s3 = read(&C3.replace("C3", "S3").replace("Embedded Flash 4MB (XMC)", "Embedded PSRAM 8MB (AP_3v3)").replace("Single", "Dual")).unwrap();
        assert_eq!((s3.chip, s3.psram_mb, s3.cores()), (Some(Chip::Esp32S3), Some(8), Some(2)));
    }

    #[test]
    fn missing_or_reworded_lines_only_leave_gaps() {
        let lines: Vec<_> = C3.lines().collect();
        for without in 0..lines.len() {
            let rest: Vec<_> = lines.iter().enumerate().filter(|(i, _)| *i != without).map(|(_, l)| *l).collect();
            assert_eq!(read(&rest.join("\n")).unwrap().chip, Some(Chip::Esp32C3), "without {}", lines[without]);
        }
        let old = read("Chip is ESP32-D0WD-V3 (revision v3.1)\nFeatures: WiFi, BT, Dual Core\nCrystal is 40MHz\nDetected flash size: 512KB").unwrap();
        assert_eq!((old.name.as_str(), old.chip, old.revision.as_deref()), ("ESP32-D0WD-V3", Some(Chip::Esp32), Some("3.1")));
        assert_eq!((old.wifi(), old.crystal_mhz, old.flash_kb), (true, Some(40), Some(512)));
        assert_eq!(read("Connected to ESP32 on x").unwrap().lines(), ["ESP32", "Flash size unknown",
            "No PSRAM reported. A separate PSRAM chip would not show here"]);
        assert_eq!(read("something else entirely"), None);
        assert_eq!(read(""), None);
    }

    #[test]
    fn every_original_esp32_is_told_from_the_later_families() {
        for name in ["ESP32", "ESP32-D0WDQ6", "ESP32-D0WD-V3", "ESP32-D2WD", "ESP32-S0WD", "ESP32-U4WDH", "ESP32-PICO-D4", "ESP32-PICO-V3-02"] {
            assert_eq!(read(&format!("Chip type:          {name} (revision v1.0)")).unwrap().chip, Some(Chip::Esp32), "{name}");
        }
        for name in ["ESP32-C6", "ESP32-S2", "ESP32-H2", "ESP32-P4", "ESP32-C61", "ESP32-S31", "ESP8266EX"] {
            for text in [format!("Chip type:          {name} (revision v1.0)"), format!("Connected to {name} on x:")] {
                assert_eq!(read(&text).and_then(|i| i.chip), None, "{text}");
            }
        }
        assert_eq!(read("Chip type: ESP32-S3-PICO-1 (LGA56) (revision v0.2)").unwrap().chip, Some(Chip::Esp32S3));
    }

    #[test]
    fn suggestions_fit_the_chip_its_flash_and_the_cable() {
        let ids = |i: &ChipInfo, p: Option<&Port>| suggest(i, p).iter().map(|b| b.id).collect::<Vec<_>>();
        let c3 = read(C3).unwrap();
        assert_eq!(ids(&c3, Some(&port("a", 0x303A, 0x1001)))[0], "esp32-c3-supermini");
        assert_eq!(ids(&c3, Some(&port("a", 0x10C4, 0xEA60)))[0], "esp32-c3-devkitm-1");
        let s3 = ChipInfo { chip: Some(Chip::Esp32S3), flash_kb: Some(16 * 1024), ..c3.clone() };
        assert_eq!(ids(&s3, Some(&port("a", 0x2886, 0x0056)))[0], "xiao-esp32s3");
        assert_eq!(ids(&s3, Some(&port("a", 0x303A, 0x1001)))[0], "esp32-s3-devkitc-1");
        assert!(ids(&ChipInfo { flash_kb: Some(4096), ..s3 }, None).is_empty());
        assert!(ids(&ChipInfo { chip: None, ..c3 }, None).is_empty());
    }

    #[test]
    fn a_project_for_another_chip_or_more_flash_is_pointed_out() {
        let dir = tempfile::tempdir().unwrap();
        let project = |ini: &str| {
            std::fs::write(dir.path().join("platformio.ini"), ini).unwrap();
            Project::open(dir.path()).unwrap()
        };
        let c3 = read(C3).unwrap();
        let ini = "[env:a]\nplatform = espressif32\nboard = esp32-c3-devkitm-1\nframework = arduino\n";
        assert!(disagreements(&c3, &project(ini)).is_empty());
        assert!(disagreements(&c3, &project(&format!("{ini}board_upload.flash_size = 16MB\n")))[0].contains("16 MB"));
        assert!(disagreements(&c3, &project(&ini.replace("esp32-c3-devkitm-1", "esp32dev")))[0].contains("uploads will fail"));
        assert!(disagreements(&ChipInfo { flash_kb: Some(2048), ..c3.clone() }, &project(ini))[0].contains("has 2 MB"));
        assert!(disagreements(&ChipInfo { flash_kb: None, ..c3 }, &project(ini)).is_empty(), "unknown is not wrong");
    }
}
