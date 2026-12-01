//! Which board the ESP32 is (design sections 4.3, 5.6, 5.7): the choice between the user's override, the
//! firmware's INFO frame, a chip detection and the USB bridge, and the plain views of INFO and of a detection
//! that the page shows.
//!
//! The order is fixed, from the most to the least certain:
//!
//! 1. the user's override (`devices.board`): the user said so;
//! 2. the firmware's INFO: the firmware names its own board;
//! 3. a chip detection (espflash `device_info()`): the chip was read, so a refusal also ends the search;
//! 4. a firmware without INFO (protocol 1, only ever on `esp32-devkit`);
//! 5. the only board in the registry that lists the port's USB VID:PID.
//!
//! Everything here is pure: the supervisor keeps the facts, this module turns them into one answer.

use procon_boards::{DeviceFacts, Registry, Status, Verdict};
use procon_protocol::{CHIP_ESP32, IMPL_C, IMPL_RUST};
use serde::Serialize;

use crate::io::InfoEvent;

/// The board every firmware without INFO runs on: the only board before the board framework.
pub const LEGACY_BOARD: &str = "esp32-devkit";

/// Where the chosen board came from, in the order of the design (`BoardChoice.source` of `api.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BoardSource {
    /// The user picked it (`devices.board`).
    Override,
    /// The firmware said so in its INFO frame.
    Firmware,
    /// The chip was read with espflash and one board fits it.
    Detected,
    /// A guess: a firmware without INFO, or the only board that uses this USB-serial chip.
    Assumed,
}

/// The board the app works with: it picks the image to flash and the layout to check it against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardChoice {
    pub id: String,
    /// The registry's name, or the id for a board this app does not know.
    pub name: String,
    pub source: BoardSource,
    /// The id is in this app's registry. An INFO of a newer board may not be: it is shown, but no image of
    /// this app fits it without an override.
    pub known: bool,
}

/// One board of the registry, for the override list and the "boards that fit" line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardOption {
    pub id: String,
    pub name: String,
    /// `supported` or `experimental`.
    pub status: String,
    /// espflash chip name (`esp32`).
    pub chip: String,
}

/// The boards the user may choose by hand: every board of the registry that is not `planned`.
pub fn options() -> Vec<BoardOption> {
    Registry::embedded()
        .offered()
        .map(|b| BoardOption {
            id: b.id.clone(),
            name: b.name.clone(),
            status: status_word(b.status).to_string(),
            chip: b.chip.family.clone(),
        })
        .collect()
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Supported => "supported",
        Status::Experimental => "experimental",
        Status::Planned => "planned",
    }
}

/// True when `id` names a board the app offers (an override must).
pub fn is_offered(id: &str) -> bool {
    Registry::embedded().offered().any(|b| b.id == id)
}

fn choice(id: &str, source: BoardSource) -> BoardChoice {
    match Registry::embedded().get(id) {
        Some(b) => BoardChoice {
            id: b.id.clone(),
            name: b.name.clone(),
            source,
            known: true,
        },
        None => BoardChoice {
            id: id.to_string(),
            name: id.to_string(),
            source,
            known: false,
        },
    }
}

// ------------------------------------------------------------------- INFO

/// What an INFO frame said, for the page. Strings are ready to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EspInfo {
    /// `0.3.0`.
    pub version: String,
    /// `c` or `rust`; `None` for a code this app does not know.
    pub implementation: Option<&'static str>,
    pub board_id: String,
    /// `esp32`; `unknown` for a chip code of a later revision.
    pub chip: String,
    /// `v3.1`; `None` when the firmware reports 0.
    pub chip_revision: Option<String>,
    /// `7C:BB:8A:13:D7:21`; `None` while it is all zero (a first boot has no address until Bluetooth starts).
    pub bd_addr: Option<String>,
    /// A git short sha, maybe with `-dirty`.
    pub build_tag: Option<String>,
    pub debug_build: bool,
    pub dirty_build: bool,
    /// The firmware answers the debug commands 0x70..0x77.
    pub debug_commands: bool,
    pub status_led: bool,
    /// The protocol revision the firmware implements.
    pub protocol: u8,
}

impl EspInfo {
    pub fn from_event(e: &InfoEvent) -> EspInfo {
        let [major, minor, patch] = e.version;
        let rev = e.chip_revision;
        EspInfo {
            version: format!("{major}.{minor}.{patch}"),
            implementation: match e.implementation {
                IMPL_C => Some("c"),
                IMPL_RUST => Some("rust"),
                _ => None,
            },
            board_id: e.board_id().to_string(),
            chip: if e.chip == CHIP_ESP32 {
                "esp32".to_string()
            } else {
                "unknown".to_string()
            },
            chip_revision: (rev != 0).then(|| format!("v{}.{}", rev / 100, rev % 100)),
            bd_addr: bd_addr_text(e.bd_addr),
            build_tag: Some(e.build_tag())
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            debug_build: e.build_flags & procon_protocol::BUILD_DEBUG != 0,
            dirty_build: e.build_flags & procon_protocol::BUILD_DIRTY != 0,
            debug_commands: e.capabilities & procon_protocol::CAP_DEBUG_COMMANDS != 0,
            status_led: e.capabilities & procon_protocol::CAP_STATUS_LED != 0,
            protocol: e.protocol,
        }
    }
}

/// `7C:BB:8A:13:D7:21`, or `None` for the all-zero address of a first boot.
pub fn bd_addr_text(a: [u8; 6]) -> Option<String> {
    if a == [0; 6] {
        return None;
    }
    Some(
        a.iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":"),
    )
}

// -------------------------------------------------------------- detection

/// What a chip detection found, as the supervisor keeps it: the facts and what the registry says of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// The port that was read.
    pub port: String,
    pub facts: DeviceFacts,
    pub verdict: Verdict,
}

impl Detected {
    /// Classify `facts` with the app's registry.
    pub fn new(port: &str, facts: DeviceFacts) -> Detected {
        let verdict = Registry::embedded().classify(&facts);
        Detected {
            port: port.to_string(),
            facts,
            verdict,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DetectStatus {
    /// Nothing was read (or the result was forgotten).
    Idle,
    /// The port is released and espflash is reading the chip.
    Running,
    /// The chip was read and one or more boards fit it.
    Found,
    /// The chip was read and cannot run the bridge (or no board file fits it): `message` says why.
    Unsupported,
    /// The chip could not be read: `message` says why (the BOOT hint included).
    Failed,
}

/// What a chip detection read (`DetectView.facts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FactsView {
    /// espflash chip name (`esp32`, `esp32s3`).
    pub chip: String,
    /// `ESP32 v3.1, 4MB, 2 cores`.
    pub summary: String,
    pub mac: Option<String>,
}

/// The "Detect board" result for the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetectView {
    pub status: DetectStatus,
    /// The sentence for `unsupported` and `failed`.
    pub message: Option<String>,
    pub facts: Option<FactsView>,
    /// The boards that fit the chip, supported ones first.
    pub candidates: Vec<BoardOption>,
}

impl DetectView {
    pub fn idle() -> DetectView {
        DetectView {
            status: DetectStatus::Idle,
            message: None,
            facts: None,
            candidates: Vec::new(),
        }
    }

    pub fn running() -> DetectView {
        DetectView {
            status: DetectStatus::Running,
            ..DetectView::idle()
        }
    }

    pub fn failed(message: impl Into<String>) -> DetectView {
        DetectView {
            status: DetectStatus::Failed,
            message: Some(message.into()),
            ..DetectView::idle()
        }
    }

    pub fn of(d: &Detected) -> DetectView {
        let facts = Some(FactsView {
            chip: d.facts.chip.clone(),
            summary: d.facts.summary(),
            mac: d.facts.mac.clone(),
        });
        match &d.verdict {
            Verdict::Boards(c) => DetectView {
                status: DetectStatus::Found,
                message: None,
                facts,
                candidates: c
                    .iter()
                    .map(|c| BoardOption {
                        id: c.id.clone(),
                        name: c.name.clone(),
                        status: status_word(c.status).to_string(),
                        chip: d.facts.chip.clone(),
                    })
                    .collect(),
            },
            Verdict::Rejected(r) => DetectView {
                status: DetectStatus::Unsupported,
                message: Some(r.message.clone()),
                facts,
                candidates: Vec::new(),
            },
        }
    }
}

// ----------------------------------------------------------------- choice

/// What the supervisor knows when it picks the board.
#[derive(Debug, Clone, Copy, Default)]
pub struct BoardInputs<'a> {
    /// `devices.board`.
    pub override_id: Option<&'a str>,
    /// The board id of the firmware's INFO.
    pub info_board: Option<&'a str>,
    /// The last chip detection on this port.
    pub detected: Option<&'a Detected>,
    /// The firmware did not answer COMMAND 0x03: protocol 1.
    pub legacy: bool,
    /// VID:PID of the USB-serial chip on the port.
    pub usb: Option<(u16, u16)>,
}

/// The board to work with, or `None` when nothing says (or the chip was read and no board fits it).
pub fn choose(i: &BoardInputs<'_>) -> Option<BoardChoice> {
    let registry = Registry::embedded();
    if let Some(id) = i.override_id.filter(|id| is_offered(id)) {
        return Some(choice(id, BoardSource::Override));
    }
    if let Some(id) = i.info_board {
        return Some(choice(id, BoardSource::Firmware));
    }
    match i.detected.map(|d| &d.verdict) {
        // The first candidate: supported boards come first, then by id.
        Some(Verdict::Boards(c)) => {
            if let Some(first) = c.first() {
                return Some(choice(&first.id, BoardSource::Detected));
            }
        }
        // The chip was read and no board fits it: no guess from the USB chip may override that.
        Some(Verdict::Rejected(_)) => return None,
        None => {}
    }
    if i.legacy && registry.get(LEGACY_BOARD).is_some() {
        return Some(choice(LEGACY_BOARD, BoardSource::Assumed));
    }
    let (vid, pid) = i.usb?;
    match registry.boards_for_usb(vid, pid).as_slice() {
        [only] => Some(choice(&only.id, BoardSource::Assumed)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use procon_protocol::{encode_info, parse_info, Info, INFO_MAX_FRAME_LEN};

    const CP210X: (u16, u16) = (0x10C4, 0xEA60);

    fn facts(chip: &str, features: &[&str]) -> DeviceFacts {
        DeviceFacts {
            chip: chip.into(),
            revision: Some((3, 1)),
            flash_size: Some(4 << 20),
            features: features.iter().map(|s| (*s).into()).collect(),
            mac: Some("7c:bb:8a:13:d7:20".into()),
            crystal_mhz: Some(40),
        }
    }

    fn event(info: &Info<'_>) -> InfoEvent {
        let mut out = [0u8; INFO_MAX_FRAME_LEN];
        let n = encode_info(info, &mut out).unwrap();
        // payload = frame without the 4 header bytes and the CRC
        let parsed = parse_info(&out[4..n - 1]).unwrap();
        InfoEvent::from_info(&parsed)
    }

    #[test]
    fn the_registry_lists_the_devkit_and_nothing_planned() {
        let list = options();
        assert!(list
            .iter()
            .any(|b| b.id == "esp32-devkit" && b.chip == "esp32"));
        assert!(list.iter().all(|b| b.status != "planned"));
        assert!(is_offered("esp32-devkit"));
        assert!(!is_offered("no-such-board"));
        assert!(!is_offered("_template"));
    }

    #[test]
    fn an_info_frame_becomes_ready_to_show_text() {
        let e = event(&Info::new(
            IMPL_RUST,
            [0, 4, 0],
            301,
            [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21],
            "esp32-devkit",
            "8950b84",
        ));
        let v = EspInfo::from_event(&e);
        assert_eq!(v.version, "0.4.0");
        assert_eq!(v.implementation, Some("rust"));
        assert_eq!(v.board_id, "esp32-devkit");
        assert_eq!(v.chip, "esp32");
        assert_eq!(v.chip_revision.as_deref(), Some("v3.1"));
        assert_eq!(v.bd_addr.as_deref(), Some("7C:BB:8A:13:D7:21"));
        assert_eq!(v.build_tag.as_deref(), Some("8950b84"));
        assert_eq!(v.protocol, 2);
        assert!(!v.debug_build && !v.dirty_build && !v.debug_commands);
    }

    #[test]
    fn a_first_boot_has_no_address_a_c_build_has_no_tag_and_flags_are_read() {
        let mut info = Info::new(IMPL_C, [0, 3, 0], 0, [0; 6], "esp32-devkit", "");
        info.build_flags = procon_protocol::BUILD_DEBUG | procon_protocol::BUILD_DIRTY;
        info.capabilities = procon_protocol::CAP_CLASSIC_HID | procon_protocol::CAP_DEBUG_COMMANDS;
        let v = EspInfo::from_event(&event(&info));
        assert_eq!(v.implementation, Some("c"));
        assert_eq!(v.bd_addr, None, "all zero means: not known yet");
        assert_eq!(v.build_tag, None);
        assert_eq!(v.chip_revision, None);
        assert!(v.debug_build && v.dirty_build && v.debug_commands && !v.status_led);
        // an implementation code of a later revision is shown as unknown, not as C
        let mut other = Info::new(7, [1, 0, 0], 301, [1; 6], "esp32-devkit", "");
        other.chip = 9;
        let v = EspInfo::from_event(&event(&other));
        assert_eq!((v.implementation, v.chip.as_str()), (None, "unknown"));
    }

    #[test]
    fn the_override_beats_the_firmware_which_beats_a_detection_which_beats_a_guess() {
        let detected = Detected::new("COM5", facts("esp32", &["WiFi", "BT", "Dual Core"]));
        let all = BoardInputs {
            override_id: Some("esp32-devkit"),
            info_board: Some("some-other-board"),
            detected: Some(&detected),
            legacy: true,
            usb: Some(CP210X),
        };
        let c = choose(&all).unwrap();
        assert_eq!(
            (c.id.as_str(), c.source),
            ("esp32-devkit", BoardSource::Override)
        );

        let c = choose(&BoardInputs {
            override_id: None,
            ..all
        })
        .unwrap();
        assert_eq!(
            (c.id.as_str(), c.source, c.known),
            ("some-other-board", BoardSource::Firmware, false),
            "an INFO board this app does not know is shown as it is"
        );

        let c = choose(&BoardInputs {
            override_id: None,
            info_board: None,
            ..all
        })
        .unwrap();
        assert_eq!(
            (c.id.as_str(), c.source, c.known),
            ("esp32-devkit", BoardSource::Detected, true)
        );

        let c = choose(&BoardInputs {
            detected: None,
            override_id: None,
            info_board: None,
            ..all
        })
        .unwrap();
        assert_eq!(c.source, BoardSource::Assumed, "a legacy firmware");
        let c = choose(&BoardInputs {
            legacy: false,
            detected: None,
            override_id: None,
            info_board: None,
            usb: Some(CP210X),
        })
        .unwrap();
        assert_eq!(
            (c.id.as_str(), c.source),
            ("esp32-devkit", BoardSource::Assumed),
            "the only board that uses a CP210x"
        );
        assert_eq!(
            choose(&BoardInputs {
                usb: Some((0x0403, 0x6001)),
                ..BoardInputs::default()
            }),
            None,
            "no board lists an FTDI chip"
        );
        assert_eq!(choose(&BoardInputs::default()), None);
    }

    #[test]
    fn an_override_the_app_does_not_offer_is_ignored() {
        let c = choose(&BoardInputs {
            override_id: Some("no-such-board"),
            usb: Some(CP210X),
            ..BoardInputs::default()
        })
        .unwrap();
        assert_eq!(c.source, BoardSource::Assumed);
    }

    #[test]
    fn a_chip_that_was_read_and_refused_leaves_no_board_even_for_a_known_usb_chip() {
        let detected = Detected::new("COM5", facts("esp32s3", &["WiFi", "BLE", "Dual Core"]));
        let c = choose(&BoardInputs {
            detected: Some(&detected),
            legacy: true,
            usb: Some(CP210X),
            ..BoardInputs::default()
        });
        assert_eq!(c, None);
        // the firmware's own word still wins: a firmware that answers INFO runs on this chip
        let c = choose(&BoardInputs {
            detected: Some(&detected),
            info_board: Some("esp32-devkit"),
            ..BoardInputs::default()
        })
        .unwrap();
        assert_eq!(c.source, BoardSource::Firmware);
    }

    #[test]
    fn the_detect_view_carries_the_facts_the_candidates_and_the_refusal_sentence() {
        let ok = DetectView::of(&Detected::new(
            "COM5",
            facts("esp32", &["WiFi", "BT", "Dual Core"]),
        ));
        assert_eq!(ok.status, DetectStatus::Found);
        assert_eq!(ok.candidates.len(), 1);
        assert_eq!(ok.candidates[0].id, "esp32-devkit");
        let f = ok.facts.unwrap();
        assert_eq!(f.summary, "ESP32 v3.1, 4MB, 2 cores");
        assert_eq!(f.mac.as_deref(), Some("7c:bb:8a:13:d7:20"));

        let s3 = DetectView::of(&Detected::new(
            "COM5",
            facts("esp32s3", &["WiFi", "BLE", "Dual Core"]),
        ));
        assert_eq!(s3.status, DetectStatus::Unsupported);
        assert_eq!(
            s3.message.as_deref(),
            Some(
                "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. \
                 Use a classic ESP32 board (ESP32-WROOM-32)."
            )
        );
        assert!(s3.candidates.is_empty());
        assert_eq!(
            serde_json::to_value(s3.status).unwrap(),
            "unsupported",
            "the page reads the words of the state"
        );
        assert_eq!(
            serde_json::to_value(DetectStatus::Failed).unwrap(),
            "failed"
        );
    }
}
