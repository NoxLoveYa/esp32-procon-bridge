//! The firmware's INFO frame (PROTOCOL.md 0x25, protocol revision 2; docs/V2-DESIGN.md F82). Sent
//! once at boot, after the neutral RUMBLE and before the boot LOG, and on every COMMAND 0x03.
//!
//! The encoding is [`procon_protocol::encode_info`]; this module holds what the firmware knows at
//! build time ([`FirmwareIdentity`]) and puts the run-time values (BD address, chip revision) next to
//! them.

use procon_protocol::{
    encode_info, Info, ProtocolError, BUILD_DEBUG, BUILD_DIRTY, CAP_CLASSIC_HID,
    CAP_DEBUG_COMMANDS, CAP_STATUS_LED, IMPL_RUST, INFO_MAX_FRAME_LEN,
};

/// Parse `"major.minor.patch"` (decimal, each at most 255) at compile time. A malformed string stops
/// the build (a panic in const evaluation), so `parse_version(env!("CARGO_PKG_VERSION"))` cannot
/// ship a wrong version.
pub const fn parse_version(s: &str) -> [u8; 3] {
    let b = s.as_bytes();
    let mut out = [0u8; 3];
    let mut part = 0;
    let mut value: u32 = 0;
    let mut digits = 0;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'.' {
            assert!(digits > 0 && part < 2, "version must be major.minor.patch");
            out[part] = value as u8;
            part += 1;
            value = 0;
            digits = 0;
        } else if c >= b'0' && c <= b'9' {
            value = value * 10 + (c - b'0') as u32;
            assert!(value <= 255, "version parts are at most 255");
            digits += 1;
        } else {
            // A pre-release suffix such as "-rc1" is not part of the protocol's 3 bytes.
            assert!(c == b'-' || c == b'+', "version must be major.minor.patch");
            break;
        }
        i += 1;
    }
    assert!(digits > 0 && part == 2, "version must be major.minor.patch");
    out[2] = value as u8;
    out
}

/// What a firmware build knows about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareIdentity<'a> {
    /// [`IMPL_RUST`] for this firmware; the C firmware has its own `info.c`.
    pub implementation: u8,
    /// Major, minor, patch ([`parse_version`] of the crate version).
    pub version: [u8; 3],
    /// Board id, equal to the `boards/<id>` folder name.
    pub board_id: &'a str,
    /// Git short sha, optional `-dirty`; empty when the build did not set one.
    pub build_tag: &'a str,
    /// A debug build (`debug-log`): INFO build flag bit 0.
    pub debug_build: bool,
    /// Built from a tree with uncommitted changes: build flag bit 1.
    pub dirty: bool,
    /// The debug commands 0x70..0x77 exist: capability bit 1.
    pub debug_commands: bool,
    /// The board has a status LED: capability bit 2.
    pub status_led: bool,
}

impl<'a> FirmwareIdentity<'a> {
    /// A normal Rust firmware build: no debug flag, no debug commands, no LED.
    pub const fn rust(version: [u8; 3], board_id: &'a str, build_tag: &'a str) -> Self {
        Self {
            implementation: IMPL_RUST,
            version,
            board_id,
            build_tag,
            debug_build: false,
            dirty: false,
            debug_commands: false,
            status_led: false,
        }
    }

    /// The INFO to send. `chip_revision` is major * 100 + minor from `esp_chip_info` (v3.1 = 301);
    /// `bd_addr` is the Bluetooth address, most significant byte first.
    pub fn info(&self, chip_revision: u16, bd_addr: [u8; 6]) -> Info<'a> {
        let mut build_flags = 0;
        if self.debug_build {
            build_flags |= BUILD_DEBUG;
        }
        if self.dirty {
            build_flags |= BUILD_DIRTY;
        }
        let mut capabilities = CAP_CLASSIC_HID;
        if self.debug_commands {
            capabilities |= CAP_DEBUG_COMMANDS;
        }
        if self.status_led {
            capabilities |= CAP_STATUS_LED;
        }
        Info {
            build_flags,
            capabilities,
            ..Info::new(
                self.implementation,
                self.version,
                chip_revision,
                bd_addr,
                self.board_id,
                self.build_tag,
            )
        }
    }

    /// Encode the whole INFO frame (`A5 5A 25 len payload crc`) into `out` and return its length.
    /// Fails when the board id or the build tag break the protocol rules.
    pub fn encode(
        &self,
        chip_revision: u16,
        bd_addr: [u8; 6],
        out: &mut [u8; INFO_MAX_FRAME_LEN],
    ) -> Result<usize, ProtocolError> {
        encode_info(&self.info(chip_revision, bd_addr), out)
    }
}

#[cfg(test)]
mod tests {
    //! The two example frames of docs/PROTOCOL.md (V2-DESIGN 4.4) for the identities of S15.

    use procon_protocol::{parse_info, IMPL_C, PROTOCOL_REVISION};

    use super::*;

    const ADDR: [u8; 6] = [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21];

    const RUST_FRAME: [u8; 44] = [
        0xA5, 0x5A, 0x25, 0x27, 0x01, 0x02, 0x00, 0x04, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
        0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
        0x65, 0x76, 0x6B, 0x69, 0x74, 0x07, 0x38, 0x39, 0x35, 0x30, 0x62, 0x38, 0x34, 0x7A,
    ];
    const C_FRAME: [u8; 37] = [
        0xA5, 0x5A, 0x25, 0x20, 0x01, 0x01, 0x00, 0x03, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
        0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
        0x65, 0x76, 0x6B, 0x69, 0x74, 0x00, 0xC6,
    ];

    fn encode(id: &FirmwareIdentity<'_>, rev: u16) -> std::vec::Vec<u8> {
        let mut out = [0u8; INFO_MAX_FRAME_LEN];
        let n = id.encode(rev, ADDR, &mut out).unwrap();
        out[..n].to_vec()
    }

    #[test]
    fn the_rust_identity_encodes_the_documented_frame() {
        let id = FirmwareIdentity::rust([0, 4, 0], "esp32-devkit", "8950b84");
        assert_eq!(encode(&id, 301), RUST_FRAME);
    }

    #[test]
    fn the_c_identity_encodes_the_documented_frame() {
        let id = FirmwareIdentity {
            implementation: IMPL_C,
            ..FirmwareIdentity::rust([0, 3, 0], "esp32-devkit", "")
        };
        assert_eq!(encode(&id, 301), C_FRAME);
    }

    #[test]
    fn flags_and_capabilities_follow_the_build() {
        let id = FirmwareIdentity {
            debug_build: true,
            dirty: true,
            debug_commands: true,
            status_led: true,
            ..FirmwareIdentity::rust([0, 4, 0], "esp32-devkit", "8950b84-dirty")
        };
        let f = encode(&id, 301);
        let info = parse_info(&f[4..f.len() - 1]).unwrap();
        assert!(info.is_debug_build() && info.is_dirty_build());
        assert!(info.has_debug_commands() && info.has_status_led());
        assert_eq!(info.capabilities & CAP_CLASSIC_HID, CAP_CLASSIC_HID);
        assert_eq!(info.build_tag, "8950b84-dirty");
        assert_eq!(info.protocol, PROTOCOL_REVISION);

        let plain = FirmwareIdentity::rust([0, 4, 0], "esp32-devkit", "");
        let info = plain.info(100, ADDR);
        assert_eq!((info.build_flags, info.capabilities), (0, CAP_CLASSIC_HID));
        assert_eq!(info.chip_revision_parts(), (1, 0));
    }

    #[test]
    fn a_bad_board_id_or_tag_is_an_error_not_a_frame() {
        let mut out = [0u8; INFO_MAX_FRAME_LEN];
        let id = FirmwareIdentity::rust([0, 4, 0], "ESP32", "");
        assert!(id.encode(301, ADDR, &mut out).is_err());
        let id = FirmwareIdentity::rust([0, 4, 0], "esp32-devkit", "tab\t");
        assert!(id.encode(301, ADDR, &mut out).is_err());
    }

    #[test]
    fn the_firmware_parser_delivers_command_info() {
        // COMMAND 0x03 reaches the firmware through the same parser as every other command.
        let mut parser = procon_protocol::EspParser::new();
        let mut got = std::vec::Vec::new();
        parser.feed(&[0xA5, 0x5A, 0x11, 0x01, 0x03, 0xD5], 0, |ty, payload| {
            got.push((ty, payload.to_vec()));
        });
        assert_eq!(
            got,
            [(
                procon_protocol::T_COMMAND,
                std::vec![procon_protocol::CMD_INFO]
            )]
        );
        assert_eq!(parser.stats().good, 1);
    }

    #[test]
    fn versions_parse_at_compile_time() {
        const V: [u8; 3] = parse_version("0.4.0");
        assert_eq!(V, [0, 4, 0]);
        assert_eq!(parse_version("1.22.255"), [1, 22, 255]);
        assert_eq!(parse_version("10.0.7-rc1"), [10, 0, 7]);
        assert_eq!(parse_version("0.4.0+build5"), [0, 4, 0]);
        assert_eq!(parse_version(env!("CARGO_PKG_VERSION")).len(), 3);
    }

    #[test]
    #[should_panic(expected = "major.minor.patch")]
    fn a_two_part_version_is_refused() {
        let _ = parse_version("0.4");
    }

    #[test]
    #[should_panic(expected = "at most 255")]
    fn a_part_above_255_is_refused() {
        let _ = parse_version("0.256.0");
    }

    #[test]
    #[should_panic(expected = "major.minor.patch")]
    fn an_empty_part_is_refused() {
        let _ = parse_version("0..1");
    }
}
