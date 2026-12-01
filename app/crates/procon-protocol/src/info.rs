//! INFO (0x25, protocol revision 2): the firmware reports its board, version and implementation
//! (docs/PROTOCOL.md "0x25 INFO"). Sent once at boot and on every COMMAND 0x03.
//!
//! The payload is `20 + n + m` bytes: 18 fixed bytes, then the board id (`n`, 1..=32) and the build
//! tag (`m`, 0..=32), each with a length byte in front. Later revisions only append fields: a reader
//! uses the fields it knows, ignores trailing bytes, and rejects a payload shorter than `20 + n + m`.
//!
//! [`Info`] borrows its two strings, so neither side allocates. [`encode_info`] is for the firmware
//! (and tests); [`parse_info`] is for the app.

use crate::consts::{FRAME_OVERHEAD, PROTOCOL_REVISION, T_INFO};
use crate::error::ProtocolError;
use crate::frame::encode_frame;

/// INFO layout version this crate writes (payload byte 0).
pub const INFO_LAYOUT: u8 = 1;
/// Fixed bytes of the payload plus the two length bytes: the shortest valid INFO is this long
/// (`n = 1`, `m = 0` gives `INFO_MIN_LEN + 1`).
pub const INFO_MIN_LEN: usize = 20;
/// Longest board id.
pub const INFO_MAX_BOARD_ID_LEN: usize = 32;
/// Longest build tag.
pub const INFO_MAX_BUILD_TAG_LEN: usize = 32;
/// Largest INFO payload: `20 + 32 + 32`.
pub const INFO_MAX_PAYLOAD_LEN: usize =
    INFO_MIN_LEN + INFO_MAX_BOARD_ID_LEN + INFO_MAX_BUILD_TAG_LEN;
/// Largest INFO frame; a buffer of this size always fits [`encode_info`].
pub const INFO_MAX_FRAME_LEN: usize = FRAME_OVERHEAD + INFO_MAX_PAYLOAD_LEN;

/// Implementation 1: the C firmware.
pub const IMPL_C: u8 = 1;
/// Implementation 2: the Rust firmware.
pub const IMPL_RUST: u8 = 2;

/// Build flag bit 0: debug build.
pub const BUILD_DEBUG: u8 = 0x01;
/// Build flag bit 1: built from a dirty tree.
pub const BUILD_DIRTY: u8 = 0x02;
/// Build flag bits a revision-2 firmware may set; the others are 0.
pub const INFO_BUILD_FLAGS_MASK: u8 = BUILD_DEBUG | BUILD_DIRTY;

/// Capability bit 0: Classic HID device (always set).
pub const CAP_CLASSIC_HID: u16 = 0x0001;
/// Capability bit 1: debug commands 0x70..0x77.
pub const CAP_DEBUG_COMMANDS: u16 = 0x0002;
/// Capability bit 2: status LED.
pub const CAP_STATUS_LED: u16 = 0x0004;
/// Capability bits a revision-2 firmware may set; the others are 0.
pub const INFO_CAPABILITIES_MASK: u16 = CAP_CLASSIC_HID | CAP_DEBUG_COMMANDS | CAP_STATUS_LED;

/// Chip 0: classic ESP32. Other values are reserved for future families.
pub const CHIP_ESP32: u8 = 0;

/// Name of an implementation code (`"C"`, `"Rust"`), `None` for a value the protocol does not define.
pub const fn implementation_name(code: u8) -> Option<&'static str> {
    match code {
        IMPL_C => Some("C"),
        IMPL_RUST => Some("Rust"),
        _ => None,
    }
}

/// A decoded or to-be-encoded INFO payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info<'a> {
    /// INFO layout version (byte 0). The encoder requires [`INFO_LAYOUT`]; a parsed value may be
    /// newer (fields are only appended).
    pub layout: u8,
    /// [`IMPL_C`] or [`IMPL_RUST`].
    pub implementation: u8,
    /// Firmware version: major, minor, patch.
    pub version: [u8; 3],
    /// [`BUILD_DEBUG`] and [`BUILD_DIRTY`] bits.
    pub build_flags: u8,
    /// `CAP_*` bits.
    pub capabilities: u16,
    /// Protocol revision the firmware implements. The encoder requires [`PROTOCOL_REVISION`].
    pub protocol: u8,
    /// [`CHIP_ESP32`] or a reserved value.
    pub chip: u8,
    /// Chip revision, major * 100 + minor (v3.1 = 301).
    pub chip_revision: u16,
    /// Bluetooth address, most significant byte first (as in the `bd addr` LOG line).
    pub bd_addr: [u8; 6],
    /// Board id, `[a-z0-9-]`, 1..=32 bytes, equal to the `boards/<id>` folder name.
    pub board_id: &'a str,
    /// Build tag: printable ASCII, 0..=32 bytes (git short sha, optional `-dirty`).
    pub build_tag: &'a str,
}

impl<'a> Info<'a> {
    /// An INFO for a classic ESP32 with the revision-2 defaults: layout 1, protocol 2, no build
    /// flags, capability Classic HID only. Set `build_flags` and `capabilities` with struct update
    /// syntax when they differ.
    pub const fn new(
        implementation: u8,
        version: [u8; 3],
        chip_revision: u16,
        bd_addr: [u8; 6],
        board_id: &'a str,
        build_tag: &'a str,
    ) -> Self {
        Self {
            layout: INFO_LAYOUT,
            implementation,
            version,
            build_flags: 0,
            capabilities: CAP_CLASSIC_HID,
            protocol: PROTOCOL_REVISION,
            chip: CHIP_ESP32,
            chip_revision,
            bd_addr,
            board_id,
            build_tag,
        }
    }

    pub const fn is_debug_build(&self) -> bool {
        self.build_flags & BUILD_DEBUG != 0
    }

    pub const fn is_dirty_build(&self) -> bool {
        self.build_flags & BUILD_DIRTY != 0
    }

    pub const fn has_debug_commands(&self) -> bool {
        self.capabilities & CAP_DEBUG_COMMANDS != 0
    }

    pub const fn has_status_led(&self) -> bool {
        self.capabilities & CAP_STATUS_LED != 0
    }

    /// Chip revision as `(major, minor)`: 301 is `(3, 1)`.
    pub const fn chip_revision_parts(&self) -> (u16, u16) {
        (self.chip_revision / 100, self.chip_revision % 100)
    }

    /// Payload length this INFO encodes to.
    pub const fn payload_len(&self) -> usize {
        INFO_MIN_LEN + self.board_id.len() + self.build_tag.len()
    }
}

fn valid_board_id(id: &str) -> bool {
    (1..=INFO_MAX_BOARD_ID_LEN).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_build_tag(tag: &str) -> bool {
    tag.len() <= INFO_MAX_BUILD_TAG_LEN && tag.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Write the INFO payload into `out` and return its length (`20 + n + m`). `out` of
/// [`INFO_MAX_PAYLOAD_LEN`] bytes always fits.
pub fn info_payload(info: &Info<'_>, out: &mut [u8]) -> Result<usize, ProtocolError> {
    if info.layout != INFO_LAYOUT {
        return Err(ProtocolError::BadInfo("layout version must be 1"));
    }
    if info.protocol != PROTOCOL_REVISION {
        return Err(ProtocolError::BadInfo("protocol revision must be 2"));
    }
    if info.build_flags & !INFO_BUILD_FLAGS_MASK != 0 {
        return Err(ProtocolError::BadInfo("reserved build flag bits are set"));
    }
    if info.capabilities & !INFO_CAPABILITIES_MASK != 0 {
        return Err(ProtocolError::BadInfo("reserved capability bits are set"));
    }
    if !valid_board_id(info.board_id) {
        return Err(ProtocolError::BadInfo(
            "board id must be 1..32 bytes of [a-z0-9-]",
        ));
    }
    if !valid_build_tag(info.build_tag) {
        return Err(ProtocolError::BadInfo(
            "build tag must be at most 32 printable ASCII bytes",
        ));
    }
    let total = info.payload_len();
    let Some(out) = out.get_mut(..total) else {
        return Err(ProtocolError::BufferTooSmall {
            needed: total,
            got: out.len(),
        });
    };
    let n = info.board_id.len();
    let m = info.build_tag.len();
    let caps = info.capabilities.to_le_bytes();
    let rev = info.chip_revision.to_le_bytes();
    let [v0, v1, v2] = info.version;
    let fixed: [u8; 19] = [
        info.layout,
        info.implementation,
        v0,
        v1,
        v2,
        info.build_flags,
        caps[0],
        caps[1],
        info.protocol,
        info.chip,
        rev[0],
        rev[1],
        info.bd_addr[0],
        info.bd_addr[1],
        info.bd_addr[2],
        info.bd_addr[3],
        info.bd_addr[4],
        info.bd_addr[5],
        n as u8,
    ];
    out[..19].copy_from_slice(&fixed);
    out[19..19 + n].copy_from_slice(info.board_id.as_bytes());
    out[19 + n] = m as u8;
    out[20 + n..].copy_from_slice(info.build_tag.as_bytes());
    Ok(total)
}

/// Write the whole INFO frame (`A5 5A 25 len payload crc`) into `out` and return its length.
/// `out` of [`INFO_MAX_FRAME_LEN`] bytes always fits.
pub fn encode_info(info: &Info<'_>, out: &mut [u8]) -> Result<usize, ProtocolError> {
    let mut payload = [0u8; INFO_MAX_PAYLOAD_LEN];
    let n = info_payload(info, &mut payload)?;
    encode_frame(T_INFO, &payload[..n], out)
}

/// Decode an INFO payload. Reads the fields this revision knows and ignores trailing bytes; rejects
/// a payload shorter than `20 + n + m`, a board id or build tag outside the allowed characters, and
/// layout version 0. Reserved flag and capability bits are kept as received.
pub fn parse_info(payload: &[u8]) -> Result<Info<'_>, ProtocolError> {
    let too_short = |need: usize| ProtocolError::TooShort {
        what: "INFO",
        need,
        got: payload.len(),
    };
    if payload.len() < INFO_MIN_LEN {
        return Err(too_short(INFO_MIN_LEN));
    }
    let n = usize::from(payload[18]);
    if !(1..=INFO_MAX_BOARD_ID_LEN).contains(&n) {
        return Err(ProtocolError::BadInfo("board id length must be 1..32"));
    }
    // The build tag length byte sits behind the board id.
    let Some(&m) = payload.get(19 + n) else {
        return Err(too_short(20 + n));
    };
    let m = usize::from(m);
    if m > INFO_MAX_BUILD_TAG_LEN {
        return Err(ProtocolError::BadInfo("build tag length must be 0..32"));
    }
    let total = 20 + n + m;
    if payload.len() < total {
        return Err(too_short(total));
    }
    if payload[0] == 0 {
        return Err(ProtocolError::BadInfo("layout version must not be 0"));
    }
    let board_id = core::str::from_utf8(&payload[19..19 + n])
        .ok()
        .filter(|s| valid_board_id(s))
        .ok_or(ProtocolError::BadInfo("board id must be [a-z0-9-]"))?;
    let build_tag = core::str::from_utf8(&payload[20 + n..total])
        .ok()
        .filter(|s| valid_build_tag(s))
        .ok_or(ProtocolError::BadInfo("build tag must be printable ASCII"))?;
    let mut bd_addr = [0u8; 6];
    bd_addr.copy_from_slice(&payload[12..18]);
    Ok(Info {
        layout: payload[0],
        implementation: payload[1],
        version: [payload[2], payload[3], payload[4]],
        build_flags: payload[5],
        capabilities: u16::from_le_bytes([payload[6], payload[7]]),
        protocol: payload[8],
        chip: payload[9],
        chip_revision: u16::from_le_bytes([payload[10], payload[11]]),
        bd_addr,
        board_id,
        build_tag,
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use std::vec::Vec;

    use super::*;
    use crate::decoder::FrameDecoder;
    use crate::frame::encode_command;
    use crate::{CMD_INFO, T_COMMAND};

    /// The two example frames of docs/PROTOCOL.md (V2-DESIGN 4.4), CRC checked by hand there.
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
    const ADDR: [u8; 6] = [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21];

    fn rust_info() -> Info<'static> {
        Info::new(IMPL_RUST, [0, 4, 0], 301, ADDR, "esp32-devkit", "8950b84")
    }

    fn c_info() -> Info<'static> {
        Info::new(IMPL_C, [0, 3, 0], 301, ADDR, "esp32-devkit", "")
    }

    fn encode(info: &Info<'_>) -> Vec<u8> {
        let mut out = [0u8; INFO_MAX_FRAME_LEN];
        let n = encode_info(info, &mut out).unwrap();
        out[..n].to_vec()
    }

    #[test]
    fn rust_example_frame_encodes_byte_exact() {
        assert_eq!(encode(&rust_info()), RUST_FRAME);
    }

    #[test]
    fn c_example_frame_encodes_byte_exact() {
        assert_eq!(encode(&c_info()), C_FRAME);
    }

    #[test]
    fn example_frames_parse_back() {
        for (frame, want) in [(&RUST_FRAME[..], rust_info()), (&C_FRAME[..], c_info())] {
            let mut dec = FrameDecoder::new();
            let mut got = Vec::new();
            dec.feed(frame, 0.0, |t, p| got.push((t, p.to_vec())));
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].0, T_INFO);
            assert_eq!(parse_info(&got[0].1).unwrap(), want);
        }
    }

    #[test]
    fn example_fields_read_as_documented() {
        let p = &RUST_FRAME[4..RUST_FRAME.len() - 1];
        let i = parse_info(p).unwrap();
        assert_eq!(i.layout, 1);
        assert_eq!(i.implementation, IMPL_RUST);
        assert_eq!(implementation_name(i.implementation), Some("Rust"));
        assert_eq!(i.version, [0, 4, 0]);
        assert_eq!(i.build_flags, 0);
        assert_eq!(i.capabilities, CAP_CLASSIC_HID);
        assert_eq!(i.protocol, 2);
        assert_eq!(i.chip, CHIP_ESP32);
        assert_eq!(i.chip_revision, 301);
        assert_eq!(i.chip_revision_parts(), (3, 1));
        assert_eq!(i.bd_addr, ADDR);
        assert_eq!(i.board_id, "esp32-devkit");
        assert_eq!(i.build_tag, "8950b84");
        assert!(!i.is_debug_build() && !i.is_dirty_build());
        assert!(!i.has_debug_commands() && !i.has_status_led());
        assert_eq!(implementation_name(IMPL_C), Some("C"));
        assert_eq!(implementation_name(0), None);
    }

    #[test]
    fn command_info_frame_is_the_documented_six_bytes() {
        assert_eq!(CMD_INFO, 0x03);
        assert_eq!(
            encode_command(CMD_INFO),
            [0xA5, 0x5A, 0x11, 0x01, 0x03, 0xD5]
        );
        assert_eq!(T_COMMAND, 0x11);
    }

    #[test]
    fn flags_and_capability_bits() {
        let i = Info {
            build_flags: BUILD_DEBUG | BUILD_DIRTY,
            capabilities: CAP_CLASSIC_HID | CAP_DEBUG_COMMANDS | CAP_STATUS_LED,
            ..rust_info()
        };
        let f = encode(&i);
        assert_eq!(f[9], 0x03); // payload byte 5
        assert_eq!(f[10..12], [0x07, 0x00]); // payload bytes 6..8
        let back = parse_info(&f[4..f.len() - 1]).unwrap();
        assert!(back.is_debug_build() && back.is_dirty_build());
        assert!(back.has_debug_commands() && back.has_status_led());
        assert_eq!(back, i);
    }

    #[test]
    fn longest_info_fits_the_documented_maximum() {
        let id = "a1-b2-c3-d4-e5-f6-g7-h8-i9-j0-k1";
        let tag = "x".repeat(32);
        assert_eq!(id.len(), 32);
        let i = Info::new(IMPL_RUST, [255, 255, 255], 65535, [0xFF; 6], id, &tag);
        let f = encode(&i);
        assert_eq!(f.len(), INFO_MAX_FRAME_LEN);
        assert_eq!(f[3], 84);
        assert_eq!(parse_info(&f[4..f.len() - 1]).unwrap(), i);
    }

    #[test]
    fn encoder_rejects_what_the_spec_forbids() {
        let mut out = [0u8; INFO_MAX_FRAME_LEN];
        let base = rust_info();
        let bad = [
            Info {
                board_id: "",
                ..base
            },
            Info {
                board_id: "Esp32",
                ..base
            },
            Info {
                board_id: "esp_32",
                ..base
            },
            Info {
                board_id: "é",
                ..base
            },
            Info {
                build_tag: "tab\there",
                ..base
            },
            Info {
                build_flags: 0x04,
                ..base
            },
            Info {
                capabilities: 0x0008,
                ..base
            },
            Info { layout: 2, ..base },
            Info {
                protocol: 1,
                ..base
            },
        ];
        for i in bad {
            assert!(
                matches!(encode_info(&i, &mut out), Err(ProtocolError::BadInfo(_))),
                "{i:?}"
            );
        }
        let long_id = "a".repeat(33);
        let long_tag = "b".repeat(33);
        for i in [
            Info {
                board_id: &long_id,
                ..base
            },
            Info {
                build_tag: &long_tag,
                ..base
            },
        ] {
            assert!(matches!(
                encode_info(&i, &mut out),
                Err(ProtocolError::BadInfo(_))
            ));
        }
        let mut small = [0u8; 43];
        assert_eq!(
            encode_info(&base, &mut small),
            Err(ProtocolError::BufferTooSmall {
                needed: 44,
                got: 43
            })
        );
        let mut small_payload = [0u8; 38];
        assert!(matches!(
            info_payload(&base, &mut small_payload),
            Err(ProtocolError::BufferTooSmall {
                needed: 39,
                got: 38
            })
        ));
    }

    #[test]
    fn parser_rejects_a_short_payload_at_every_length() {
        let p = &RUST_FRAME[4..RUST_FRAME.len() - 1];
        assert_eq!(p.len(), 39);
        for len in 0..p.len() {
            assert!(
                matches!(
                    parse_info(&p[..len]),
                    Err(ProtocolError::TooShort { what: "INFO", .. })
                ),
                "len {len}"
            );
        }
        assert_eq!(
            parse_info(&p[..38]),
            Err(ProtocolError::TooShort {
                what: "INFO",
                need: 39,
                got: 38
            })
        );
        assert_eq!(
            parse_info(&p[..19]),
            Err(ProtocolError::TooShort {
                what: "INFO",
                need: 20,
                got: 19
            })
        );
    }

    #[test]
    fn parser_ignores_trailing_bytes() {
        let mut p = RUST_FRAME[4..RUST_FRAME.len() - 1].to_vec();
        p.extend([0xDE, 0xAD, 0xBE, 0xEF]); // fields a later revision appends
        assert_eq!(parse_info(&p).unwrap(), rust_info());
    }

    #[test]
    fn parser_rejects_bad_lengths_and_characters() {
        let base = RUST_FRAME[4..RUST_FRAME.len() - 1].to_vec();
        let mut p = base.clone();
        p[18] = 0;
        assert!(matches!(parse_info(&p), Err(ProtocolError::BadInfo(_))));
        p[18] = 33;
        assert!(matches!(parse_info(&p), Err(ProtocolError::BadInfo(_))));
        let mut p = base.clone();
        p[19 + 12] = 33; // build tag length
        assert!(matches!(parse_info(&p), Err(ProtocolError::BadInfo(_))));
        let mut p = base.clone();
        p[19] = b'E'; // upper case board id
        assert!(matches!(parse_info(&p), Err(ProtocolError::BadInfo(_))));
        let mut p = base.clone();
        p[19 + 13] = 0x07; // control byte in the tag
        assert!(matches!(parse_info(&p), Err(ProtocolError::BadInfo(_))));
        let mut p = base.clone();
        p[0] = 0; // layout version 0
        assert!(matches!(parse_info(&p), Err(ProtocolError::BadInfo(_))));
        let mut p = base;
        p[0] = 9; // a newer layout still parses (fields are only appended)
        assert_eq!(parse_info(&p).unwrap().layout, 9);
    }

    #[test]
    fn parser_keeps_reserved_bits_and_unknown_chip() {
        let mut p = RUST_FRAME[4..RUST_FRAME.len() - 1].to_vec();
        p[5] = 0xFF;
        p[6] = 0xFF;
        p[7] = 0xFF;
        p[9] = 7;
        let i = parse_info(&p).unwrap();
        assert_eq!((i.build_flags, i.capabilities, i.chip), (0xFF, 0xFFFF, 7));
    }

    fn board_id() -> impl Strategy<Value = std::string::String> {
        "[a-z0-9-]{1,32}"
    }

    fn build_tag() -> impl Strategy<Value = std::string::String> {
        "[ -~]{0,32}"
    }

    proptest! {
        #[test]
        fn encode_then_parse_round_trips(
            implementation in any::<u8>(),
            version in any::<[u8; 3]>(),
            flags in 0u8..4,
            caps in 0u16..8,
            chip in any::<u8>(),
            rev in any::<u16>(),
            addr in any::<[u8; 6]>(),
            id in board_id(),
            tag in build_tag(),
        ) {
            let info = Info {
                build_flags: flags,
                capabilities: caps,
                chip,
                ..Info::new(implementation, version, rev, addr, &id, &tag)
            };
            let frame = encode(&info);
            prop_assert_eq!(frame.len(), FRAME_OVERHEAD + info.payload_len());
            let mut dec = FrameDecoder::new();
            let mut got = Vec::new();
            dec.feed(&frame, 0.0, |t, p| got.push((t, p.to_vec())));
            prop_assert_eq!(got.len(), 1);
            prop_assert_eq!(got[0].0, T_INFO);
            prop_assert_eq!(parse_info(&got[0].1).unwrap(), info);
        }

        #[test]
        fn parse_never_panics_and_a_parsed_info_re_encodes_to_its_prefix(
            payload in proptest::collection::vec(any::<u8>(), 0..120),
        ) {
            if let Ok(info) = parse_info(&payload) {
                let total = info.payload_len();
                prop_assert!(total <= payload.len());
                let mut buf = [0u8; INFO_MAX_PAYLOAD_LEN];
                // Reserved bits and a newer layout are not re-encodable; the rest is.
                let clean = Info {
                    layout: INFO_LAYOUT,
                    protocol: PROTOCOL_REVISION,
                    build_flags: info.build_flags & INFO_BUILD_FLAGS_MASK,
                    capabilities: info.capabilities & INFO_CAPABILITIES_MASK,
                    ..info
                };
                let n = info_payload(&clean, &mut buf).unwrap();
                prop_assert_eq!(n, total);
                prop_assert_eq!(&buf[1..5], &payload[1..5]);
                prop_assert_eq!(&buf[9..total], &payload[9..total]);
            }
        }
    }
}
