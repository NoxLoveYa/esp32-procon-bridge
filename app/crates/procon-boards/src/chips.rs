//! The chip capability table (`docs/V2-DESIGN.md` 5.3) and what a connected chip means for the
//! project.
//!
//! The Switch speaks to a Pro Controller over Bluetooth Classic (BR/EDR). Only the original ESP32
//! has a BR/EDR radio. Every other ESP32 family is BLE only or has no radio, so none of them can
//! work; this table is where the project says so, in one place that the checker and the app share.

use crate::partitions::Region;

/// What the radio of a chip family can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Radio {
    /// Bluetooth Classic (BR/EDR) and BLE: the only kind that works.
    ClassicAndLe,
    /// BLE only: cannot be a Switch Pro Controller.
    LeOnly,
    /// No Bluetooth at all (Wi-Fi only).
    NoBluetooth,
    /// No radio at all.
    NoRadio,
}

/// GPIO facts of a family, for validating pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpioMap {
    /// Highest GPIO number.
    pub max: u8,
    /// GPIOs that can only be inputs.
    pub input_only: (u8, u8),
    /// GPIOs wired to the SPI flash on modules.
    pub flash: (u8, u8),
}

/// One chip family of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipInfo {
    /// espflash chip name (`esp32`, `esp32s3`).
    pub name: &'static str,
    /// Name for messages (`ESP32-S3`).
    pub display: &'static str,
    /// Radio capability.
    pub radio: Radio,
    /// Cores the firmware supports on this family (it pins tasks to core 1).
    pub supported_cores: Option<u8>,
    /// Where the ROM looks for the second-stage bootloader.
    pub bootloader_offset: u32,
    /// Pin rules, when the family can run the firmware.
    pub gpio: Option<GpioMap>,
}

const ESP32_GPIO: GpioMap = GpioMap {
    max: 39,
    input_only: (34, 39),
    flash: (6, 11),
};

/// Every family espflash 4.7 knows. Only `esp32` can work.
pub const CHIPS: &[ChipInfo] = &[
    ChipInfo {
        name: "esp32",
        display: "ESP32",
        radio: Radio::ClassicAndLe,
        supported_cores: Some(2),
        bootloader_offset: 0x1000,
        gpio: Some(ESP32_GPIO),
    },
    ChipInfo {
        name: "esp32s2",
        display: "ESP32-S2",
        radio: Radio::NoBluetooth,
        supported_cores: None,
        bootloader_offset: 0x1000,
        gpio: None,
    },
    ChipInfo {
        name: "esp32s3",
        display: "ESP32-S3",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x0,
        gpio: None,
    },
    ChipInfo {
        name: "esp32c2",
        display: "ESP32-C2",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x0,
        gpio: None,
    },
    ChipInfo {
        name: "esp32c3",
        display: "ESP32-C3",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x0,
        gpio: None,
    },
    ChipInfo {
        name: "esp32c5",
        display: "ESP32-C5",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x2000,
        gpio: None,
    },
    ChipInfo {
        name: "esp32c6",
        display: "ESP32-C6",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x0,
        gpio: None,
    },
    ChipInfo {
        name: "esp32c61",
        display: "ESP32-C61",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x0,
        gpio: None,
    },
    ChipInfo {
        name: "esp32h2",
        display: "ESP32-H2",
        radio: Radio::LeOnly,
        supported_cores: None,
        bootloader_offset: 0x0,
        gpio: None,
    },
    ChipInfo {
        name: "esp32p4",
        display: "ESP32-P4",
        radio: Radio::NoRadio,
        supported_cores: None,
        bootloader_offset: 0x2000,
        gpio: None,
    },
];

/// Find a family by its espflash name. Case, `-` and `_` are ignored (`ESP32-S3` finds `esp32s3`).
pub fn lookup(family: &str) -> Option<&'static ChipInfo> {
    let key = normalize(family);
    CHIPS.iter().find(|c| c.name == key)
}

fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

impl ChipInfo {
    /// True when the chip has Bluetooth Classic.
    pub const fn bt_classic(&self) -> bool {
        matches!(self.radio, Radio::ClassicAndLe)
    }

    /// Why this family cannot run the bridge, or `None` when it can.
    pub fn rejection(&self) -> Option<String> {
        match self.radio {
            Radio::ClassicAndLe => None,
            Radio::LeOnly => Some(format!(
                "{} has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. \
                 Use a classic ESP32 board (ESP32-WROOM-32).",
                self.display
            )),
            Radio::NoBluetooth => Some(format!(
                "{} has no Bluetooth. A Switch Pro Controller needs Bluetooth Classic: \
                 use a classic ESP32 board (ESP32-WROOM-32).",
                self.display
            )),
            Radio::NoRadio => Some(format!("{} has no radio.", self.display)),
        }
    }
}

/// Message for a `chip.family` that is not in the table.
pub fn unknown_family_message(family: &str) -> String {
    let key = normalize(family);
    if key.starts_with("rp2") {
        return format!(
            "{family:?} (Raspberry Pi Pico W / Pico 2 W) could run the bridge with its CYW43 radio and BTstack, \
             but that is a new chip family port that does not exist yet: see \"Add a chip family\" in docs/BOARDS.md."
        );
    }
    let known: Vec<&str> = CHIPS.iter().map(|c| c.name).collect();
    format!(
        "{family:?} is not a known chip family (known: {}). Only esp32 has Bluetooth Classic.",
        known.join(", ")
    )
}

/// The message for a single-core ESP32 (ESP32-SOLO).
pub const SINGLE_CORE_MESSAGE: &str = "This is a single-core ESP32 (ESP32-SOLO). \
    The firmware runs its tasks on the second core and does not support it yet.";

/// The message for an ESP32 whose eFuses disable Bluetooth.
pub const NO_BT_MESSAGE: &str = "This ESP32 has Bluetooth disabled in its eFuses.";

/// GPIO rules problems of `pin` for a family, as a clause that continues "`link.tx_pin 35 ...`".
pub fn gpio_problem(map: &GpioMap, pin: u8, needs_output: bool) -> Option<String> {
    if pin > map.max {
        return Some(format!(
            "is not a GPIO of this chip (valid: 0..{})",
            map.max
        ));
    }
    if Region::new(
        u32::from(map.flash.0),
        u32::from(map.flash.1 - map.flash.0 + 1),
    )
    .overlaps(Region::new(u32::from(pin), 1))
    {
        return Some(format!(
            "is wired to the SPI flash (GPIO {}..{}) and cannot be used",
            map.flash.0, map.flash.1
        ));
    }
    if needs_output && (map.input_only.0..=map.input_only.1).contains(&pin) {
        return Some(format!(
            "is input-only (GPIO {}..{} cannot drive an output)",
            map.input_only.0, map.input_only.1
        ));
    }
    None
}

/// What the app learns about a connected chip (espflash `device_info()`), in plain types.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceFacts {
    /// espflash chip name (`esp32`, `esp32s3`).
    pub chip: String,
    /// Chip revision `(major, minor)`.
    pub revision: Option<(u32, u32)>,
    /// Flash size in bytes, when known.
    pub flash_size: Option<u32>,
    /// Feature strings of espflash (`WiFi`, `BT`, `Dual Core`, `Single Core`, `240MHz`, ...).
    pub features: Vec<String>,
    /// MAC address text.
    pub mac: Option<String>,
    /// Crystal frequency in MHz.
    pub crystal_mhz: Option<u32>,
}

impl DeviceFacts {
    /// Core count from the feature strings, when they say.
    pub fn cores(&self) -> Option<u8> {
        let has = |needle: &str| {
            self.features
                .iter()
                .any(|f| f.to_ascii_lowercase().contains(needle))
        };
        if has("single core") || has("single-core") {
            Some(1)
        } else if has("dual core") || has("dual-core") {
            Some(2)
        } else {
            None
        }
    }

    /// True when the features list Bluetooth. An empty list means espflash did not say: not a no.
    pub fn has_bluetooth(&self) -> bool {
        self.features.is_empty()
            || self.features.iter().any(|f| {
                f.eq_ignore_ascii_case("bt") || f.to_ascii_lowercase().contains("bluetooth")
            })
    }

    /// Short text for the UI: `ESP32 v3.1, 4MB, 2 cores`.
    pub fn summary(&self) -> String {
        let info = lookup(&self.chip);
        let mut text = info.map_or_else(|| self.chip.clone(), |c| c.display.to_owned());
        if let Some((major, minor)) = self.revision {
            text.push_str(&format!(" v{major}.{minor}"));
        }
        if let Some(size) = self.flash_size {
            let shown = crate::FlashSize::from_bytes(size)
                .map_or_else(|| format!("{size} bytes"), |s| s.to_string());
            text.push_str(&format!(", {shown}"));
        }
        if let Some(cores) = self.cores() {
            text.push_str(&format!(
                ", {cores} core{}",
                if cores == 1 { "" } else { "s" }
            ));
        }
        text
    }
}

/// Why a connected chip cannot run the bridge at all (before looking at board files).
pub fn chip_rejection(facts: &DeviceFacts) -> Option<String> {
    let Some(info) = lookup(&facts.chip) else {
        return Some(unknown_family_message(&facts.chip));
    };
    if let Some(msg) = info.rejection() {
        return Some(msg);
    }
    if info.supported_cores == Some(2) && facts.cores() == Some(1) {
        return Some(SINGLE_CORE_MESSAGE.to_owned());
    }
    if !facts.has_bluetooth() {
        return Some(NO_BT_MESSAGE.to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(chip: &str, features: &[&str]) -> DeviceFacts {
        DeviceFacts {
            chip: chip.into(),
            features: features.iter().map(|s| (*s).into()).collect(),
            ..DeviceFacts::default()
        }
    }

    #[test]
    fn only_the_classic_esp32_has_bluetooth_classic() {
        let classic: Vec<_> = CHIPS.iter().filter(|c| c.bt_classic()).collect();
        assert_eq!(classic.len(), 1);
        assert_eq!(classic[0].name, "esp32");
    }

    #[test]
    fn lookup_ignores_case_and_dashes() {
        assert_eq!(lookup("ESP32-S3").unwrap().name, "esp32s3");
        assert_eq!(lookup("esp32_c3").unwrap().name, "esp32c3");
        assert!(lookup("esp8266").is_none());
    }

    #[test]
    fn s2_message() {
        assert_eq!(
            lookup("esp32s2").unwrap().rejection().unwrap(),
            "ESP32-S2 has no Bluetooth. A Switch Pro Controller needs Bluetooth Classic: \
             use a classic ESP32 board (ESP32-WROOM-32)."
        );
    }

    #[test]
    fn ble_only_chips_share_one_message() {
        for (name, display) in [
            ("esp32s3", "ESP32-S3"),
            ("esp32c2", "ESP32-C2"),
            ("esp32c3", "ESP32-C3"),
            ("esp32c5", "ESP32-C5"),
            ("esp32c6", "ESP32-C6"),
            ("esp32c61", "ESP32-C61"),
            ("esp32h2", "ESP32-H2"),
        ] {
            assert_eq!(
                lookup(name).unwrap().rejection().unwrap(),
                format!(
                    "{display} has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. \
                     Use a classic ESP32 board (ESP32-WROOM-32)."
                )
            );
        }
    }

    #[test]
    fn p4_message() {
        assert_eq!(
            lookup("esp32p4").unwrap().rejection().unwrap(),
            "ESP32-P4 has no radio."
        );
    }

    #[test]
    fn esp32_has_no_chip_level_rejection() {
        assert_eq!(lookup("esp32").unwrap().rejection(), None);
    }

    #[test]
    fn single_core_and_no_bt_messages() {
        assert_eq!(
            chip_rejection(&facts("esp32", &["WiFi", "BT", "Single Core", "160MHz"])).unwrap(),
            "This is a single-core ESP32 (ESP32-SOLO). The firmware runs its tasks on the second core and does not support it yet."
        );
        assert_eq!(
            chip_rejection(&facts("esp32", &["WiFi", "Dual Core", "240MHz"])).unwrap(),
            "This ESP32 has Bluetooth disabled in its eFuses."
        );
        assert_eq!(
            chip_rejection(&facts("esp32", &["WiFi", "BT", "Dual Core", "240MHz"])),
            None
        );
        // No feature list at all: espflash did not say, which is not a refusal.
        assert_eq!(chip_rejection(&facts("esp32", &[])), None);
    }

    #[test]
    fn chip_rejection_covers_other_families() {
        assert!(chip_rejection(&facts("esp32c3", &["WiFi", "BLE"]))
            .unwrap()
            .starts_with("ESP32-C3 has Bluetooth LE only"));
        assert!(chip_rejection(&facts("esp8266", &[]))
            .unwrap()
            .contains("not a known chip family"));
    }

    #[test]
    fn pico_gets_its_own_sentence() {
        let msg = unknown_family_message("rp2040");
        assert!(msg.contains("Pico W / Pico 2 W"), "{msg}");
        assert!(msg.contains("Add a chip family"), "{msg}");
    }

    #[test]
    fn summary_reads_well() {
        let mut f = facts("esp32", &["WiFi", "BT", "Dual Core"]);
        f.revision = Some((3, 1));
        f.flash_size = Some(4 << 20);
        assert_eq!(f.summary(), "ESP32 v3.1, 4MB, 2 cores");
    }

    #[test]
    fn gpio_rules() {
        let map = ESP32_GPIO;
        assert_eq!(gpio_problem(&map, 1, true), None);
        assert_eq!(gpio_problem(&map, 3, false), None);
        assert!(gpio_problem(&map, 35, true).unwrap().contains("input-only"));
        assert_eq!(gpio_problem(&map, 35, false), None);
        assert!(gpio_problem(&map, 40, false)
            .unwrap()
            .contains("not a GPIO"));
        assert!(gpio_problem(&map, 6, false).unwrap().contains("SPI flash"));
        assert!(gpio_problem(&map, 11, false).unwrap().contains("SPI flash"));
        assert_eq!(gpio_problem(&map, 12, true), None);
    }
}
