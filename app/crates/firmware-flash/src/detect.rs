//! What the app does with a chip it found: turn espflash's `DeviceInfo` into `procon-boards`
//! facts, classify them (which boards fit, or why none can), and pick the board whose image to
//! flash (`docs/V2-DESIGN.md` 5.6, 5.7).
//!
//! Reading the chip needs the serial port and is [`crate::EspFlasher::detect`]. Everything here
//! is pure, so the board choice is tested with fake `DeviceInfo`.

use espflash::flasher::DeviceInfo;
use procon_boards::{Board, DeviceFacts, Registry, Verdict};

/// espflash's `DeviceInfo` as plain facts. The flash size is what the ROM loader found (espflash
/// falls back to 4 MB when the flash id is unknown).
pub fn facts_from_info(info: &DeviceInfo) -> DeviceFacts {
    DeviceFacts {
        chip: info.chip.to_string(),
        revision: info.revision,
        flash_size: Some(info.flash_size.size()),
        features: info.features.clone(),
        mac: info.mac_address.clone(),
        crystal_mhz: crystal_mhz(&info.crystal_frequency.to_string()),
    }
}

/// `40 MHz` -> 40.
fn crystal_mhz(text: &str) -> Option<u32> {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Which boards of the app's registry fit these facts, or the sentence that says why the chip
/// cannot run the bridge (no Bluetooth Classic, single core, Bluetooth fused off, no board file).
pub fn classify(facts: &DeviceFacts) -> Verdict {
    Registry::embedded().classify(facts)
}

/// The board to flash for a detected chip.
///
/// `available` lists the boards that have an image (the ids of a bundle's manifest); `None` means
/// any board of the registry. The first candidate with an image wins (supported boards come
/// first, then by id).
///
/// # Errors
///
/// The sentence to show: the refusal of [`classify`], or "no firmware for this chip".
pub fn select_board(
    facts: &DeviceFacts,
    available: Option<&[&str]>,
) -> Result<&'static Board, String> {
    let candidates = match classify(facts) {
        Verdict::Boards(candidates) => candidates,
        Verdict::Rejected(rejection) => return Err(rejection.message),
    };
    let registry = Registry::embedded();
    let has_image = |id: &str| available.is_none_or(|ids| ids.contains(&id));
    candidates
        .iter()
        .find(|c| has_image(&c.id))
        .and_then(|c| registry.get(&c.id))
        .ok_or_else(|| {
            let names: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
            format!(
                "This build has no firmware for {} (boards that fit: {}). \
                 Use \"Flash from file\" with an image for one of them.",
                facts.summary(),
                names.join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use espflash::flasher::DeviceInfo;
    use espflash::target::{Chip, XtalFrequency};
    use procon_boards::RejectionKind;

    fn info(chip: Chip, features: &[&str]) -> DeviceInfo {
        DeviceInfo {
            chip,
            revision: Some((3, 1)),
            crystal_frequency: XtalFrequency::_40Mhz,
            flash_size: espflash::flasher::FlashSize::_4Mb,
            features: features.iter().map(|s| (*s).to_owned()).collect(),
            mac_address: Some("7c:bb:8a:13:d7:20".into()),
        }
    }

    fn rejected(info: &DeviceInfo) -> procon_boards::Rejection {
        match classify(&facts_from_info(info)) {
            Verdict::Rejected(r) => r,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn facts_carry_everything_espflash_reports() {
        let facts = facts_from_info(&info(Chip::Esp32, &["WiFi", "BT", "Dual Core", "240MHz"]));
        assert_eq!(facts.chip, "esp32");
        assert_eq!(facts.revision, Some((3, 1)));
        assert_eq!(facts.flash_size, Some(4 * 1024 * 1024));
        assert_eq!(facts.crystal_mhz, Some(40));
        assert_eq!(facts.mac.as_deref(), Some("7c:bb:8a:13:d7:20"));
        assert_eq!(facts.cores(), Some(2));
        assert_eq!(facts.summary(), "ESP32 v3.1, 4MB, 2 cores");
        assert_eq!(crystal_mhz("26 MHz"), Some(26));
        assert_eq!(crystal_mhz("fast"), None);
    }

    #[test]
    fn a_classic_dual_core_esp32_gets_the_devkit_board() {
        let facts = facts_from_info(&info(Chip::Esp32, &["WiFi", "BT", "Dual Core", "240MHz"]));
        let Verdict::Boards(candidates) = classify(&facts) else {
            panic!("expected boards");
        };
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, "esp32-devkit");
        assert_eq!(select_board(&facts, None).unwrap().id, "esp32-devkit");
        assert_eq!(
            select_board(&facts, Some(&["esp32-devkit"])).unwrap().id,
            "esp32-devkit"
        );
    }

    #[test]
    fn every_unsupported_chip_has_the_sentence_of_the_design() {
        let s3 = rejected(&info(Chip::Esp32s3, &["WiFi", "BLE", "Dual Core"]));
        assert_eq!(s3.kind, RejectionKind::UnsupportedChip);
        assert_eq!(
            s3.message,
            "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. \
             Use a classic ESP32 board (ESP32-WROOM-32)."
        );

        let c3 = rejected(&info(Chip::Esp32c3, &["WiFi", "BLE"]));
        assert_eq!(c3.kind, RejectionKind::UnsupportedChip);
        assert!(c3.message.starts_with("ESP32-C3 has Bluetooth LE only"));

        let s2 = rejected(&info(Chip::Esp32s2, &["WiFi"]));
        assert_eq!(
            s2.message,
            "ESP32-S2 has no Bluetooth. A Switch Pro Controller needs Bluetooth Classic: \
             use a classic ESP32 board (ESP32-WROOM-32)."
        );

        let solo = rejected(&info(Chip::Esp32, &["WiFi", "BT", "Single Core", "160MHz"]));
        assert_eq!(solo.kind, RejectionKind::SingleCore);
        assert_eq!(
            solo.message,
            "This is a single-core ESP32 (ESP32-SOLO). The firmware runs its tasks on the second core and does not support it yet."
        );

        let no_bt = rejected(&info(Chip::Esp32, &["WiFi", "Dual Core", "240MHz"]));
        assert_eq!(no_bt.kind, RejectionKind::NoBluetooth);
        assert_eq!(
            no_bt.message,
            "This ESP32 has Bluetooth disabled in its eFuses."
        );
    }

    #[test]
    fn a_classic_esp32_with_too_little_flash_matches_no_board_file() {
        let mut small = info(Chip::Esp32, &["WiFi", "BT", "Dual Core"]);
        small.flash_size = espflash::flasher::FlashSize::_2Mb;
        let r = rejected(&small);
        assert_eq!(r.kind, RejectionKind::NoMatchingBoard);
        assert_eq!(
            r.message,
            "No board file matches this ESP32 (2 cores, 2MB flash)."
        );
    }

    #[test]
    fn select_board_explains_a_missing_image_and_passes_refusals_through() {
        let facts = facts_from_info(&info(Chip::Esp32, &["WiFi", "BT", "Dual Core"]));
        let err = select_board(&facts, Some(&["other-board"])).unwrap_err();
        assert!(err.contains("no firmware for ESP32"), "{err}");
        assert!(err.contains("esp32-devkit"), "{err}");

        let s3 = facts_from_info(&info(Chip::Esp32s3, &["WiFi", "BLE"]));
        assert!(select_board(&s3, None)
            .unwrap_err()
            .starts_with("ESP32-S3 has Bluetooth LE only"));
    }
}
