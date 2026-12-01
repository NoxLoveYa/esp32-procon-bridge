//! What the controller says it is (docs/V2-DESIGN.md F30, F31, F45): the HID report descriptor, the
//! SDP strings, the device identity constants and the BD address policy. Ports the constants of
//! the C firmware's `config.h`, the descriptor and strings at the top of `bt_hid.c`, and
//! `load_or_create_bd_addr` / the base-MAC rule of `bt_hid_start`.

/// Bluetooth device name.
pub const DEVICE_NAME: &str = "Pro Controller";

/// BD address OUI. 7C:BB:8A is a Nintendo OUI (the one dekuNukem's notes use); the Switch OS checks
/// for a Nintendo address on "Pro Controller" devices (nxbt's "address masking").
pub const OUI: [u8; 3] = [0x7C, 0xBB, 0x8A];

/// Class of Device service bits: bit 13 (limited discoverable) is set in the CoD only; the device is
/// in GENERAL discoverable mode. The Switch 2 only pages a device whose CoD is exactly 0x002508.
pub const COD_SERVICE: u32 = 0x001;
/// Major class: peripheral.
pub const COD_MAJOR: u32 = 0x05;
/// Minor class: gamepad.
pub const COD_MINOR: u32 = 0x02;
/// `0x002508`.
pub const COD_VALUE: u32 = (COD_SERVICE << 13) | (COD_MAJOR << 8) | (COD_MINOR << 2);
/// The CoD bit the firmware enforces every 200 ms (service bit 13, limited discoverable).
pub const COD_LIMITED_DISCOVERABLE_BIT: u32 = 0x2000;

/// Device ID record: Nintendo Co., Ltd.
pub const USB_VID: u16 = 0x057E;
/// Device ID record: Pro Controller.
pub const USB_PID: u16 = 0x2009;
/// Device ID record version.
pub const DI_VERSION: u16 = 0x0001;
/// Device ID specification (profile) version.
pub const DI_PROFILE_VERSION: u16 = 0x0103;
/// HID subclass of the SDP record (`ESP_HID_CLASS_GPD`): gamepad.
pub const HID_SUBCLASS_GAMEPAD: u8 = 0x08;

/// Report byte 11: vibrator input byte.
pub const VIBRATOR_BYTE: u8 = 0xB0;
/// Factory stick calibration: centre and +/- delta in 12-bit counts.
pub const STICK_CENTER: u16 = 0x800;
pub const STICK_DELTA: u16 = 0x700;
/// RGB served from SPI (nxbt notes: this set gives the usual black Pro Controller icon).
pub const BODY_RGB: [u8; 3] = [0x32, 0x32, 0x32];
pub const BUTTONS_RGB: [u8; 3] = [0xFF, 0xFF, 0xFF];
pub const GRIP_RGB: [u8; 3] = [0xFF, 0xFF, 0xFF];
/// The made-up serial number starts with this, then 8 digits seeded from the BD address.
pub const SPI_SERIAL_PREFIX: [u8; 4] = *b"XAW1";

/// Length of the HID report descriptor.
pub const HID_DESC_LEN: usize = 170;

/// The Pro Controller's Bluetooth HID report descriptor (SDP attribute 0x0206), 170 bytes. Report
/// IDs 0x21/0x30/0x31/0x32/0x33/0x3F input, 0x01/0x10/0x11/0x12 output. Same bytes as the SDP record
/// of nxbt (MIT) and HOJA-ESP32-Baseband, except output 0x10 which is 9 bytes long (packet number +
/// 8 rumble bytes) in HOJA and on a real controller.
pub const HID_DESC: [u8; HID_DESC_LEN] = [
    0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x06, 0x01, 0xff, 0x85, 0x21, 0x09, //
    0x21, 0x75, 0x08, 0x95, 0x30, 0x81, 0x02, 0x85, 0x30, 0x09, 0x30, 0x75, //
    0x08, 0x95, 0x30, 0x81, 0x02, 0x85, 0x31, 0x09, 0x31, 0x75, 0x08, 0x96, //
    0x69, 0x01, 0x81, 0x02, 0x85, 0x32, 0x09, 0x32, 0x75, 0x08, 0x96, 0x69, //
    0x01, 0x81, 0x02, 0x85, 0x33, 0x09, 0x33, 0x75, 0x08, 0x96, 0x69, 0x01, //
    0x81, 0x02, 0x85, 0x3f, 0x05, 0x09, 0x19, 0x01, 0x29, 0x10, 0x15, 0x00, //
    0x25, 0x01, 0x75, 0x01, 0x95, 0x10, 0x81, 0x02, 0x05, 0x01, 0x09, 0x39, //
    0x15, 0x00, 0x25, 0x07, 0x75, 0x04, 0x95, 0x01, 0x81, 0x42, 0x05, 0x09, //
    0x75, 0x04, 0x95, 0x01, 0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, //
    0x09, 0x33, 0x09, 0x34, 0x16, 0x00, 0x00, 0x27, 0xff, 0xff, 0x00, 0x00, //
    0x75, 0x10, 0x95, 0x04, 0x81, 0x02, 0x06, 0x01, 0xff, 0x85, 0x01, 0x09, //
    0x01, 0x75, 0x08, 0x95, 0x30, 0x91, 0x02, 0x85, 0x10, 0x09, 0x10, 0x75, //
    0x08, 0x95, 0x09, 0x91, 0x02, 0x85, 0x11, 0x09, 0x11, 0x75, 0x08, 0x95, //
    0x30, 0x91, 0x02, 0x85, 0x12, 0x09, 0x12, 0x75, 0x08, 0x95, 0x30, 0x91, //
    0x02, 0xc0,
];

/// Bluedroid copies this many bytes from each SDP string pointer, whatever the string length, so
/// each one is a zero-padded buffer of exactly this size.
pub const SDP_STRING_LEN: usize = 50;

/// `s` zero-padded to [`SDP_STRING_LEN`] (longer strings are cut).
pub const fn sdp_string(s: &str) -> [u8; SDP_STRING_LEN] {
    let bytes = s.as_bytes();
    let mut out = [0u8; SDP_STRING_LEN];
    let mut i = 0;
    while i < bytes.len() && i < SDP_STRING_LEN {
        out[i] = bytes[i];
        i += 1;
    }
    out
}

/// SDP service name.
pub const SDP_NAME: [u8; SDP_STRING_LEN] = sdp_string("Wireless Gamepad");
/// SDP service description.
pub const SDP_DESCRIPTION: [u8; SDP_STRING_LEN] = sdp_string("Gamepad");
/// SDP provider.
pub const SDP_PROVIDER: [u8; SDP_STRING_LEN] = sdp_string("Nintendo");

/// A BD address is usable when it is unicast: bit 0 of the first byte is 0.
pub const fn bd_addr_is_valid(addr: &[u8; 6]) -> bool {
    addr[0] & 0x01 == 0
}

/// What [`bd_addr_policy`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BdAddrChoice {
    /// The BD address to use.
    pub addr: [u8; 6],
    /// It is new: save it to NVS (`bdaddr`, a 6-byte blob).
    pub save: bool,
}

/// Our own BD address: the stored one when it is valid, else the Nintendo OUI plus 3 random bytes
/// (`random` is called only then), to be saved once.
pub fn bd_addr_policy(stored: Option<[u8; 6]>, random: impl FnOnce() -> [u8; 3]) -> BdAddrChoice {
    if let Some(addr) = stored {
        if bd_addr_is_valid(&addr) {
            return BdAddrChoice { addr, save: false };
        }
    }
    let r = random();
    BdAddrChoice {
        addr: [OUI[0], OUI[1], OUI[2], r[0], r[1], r[2]],
        save: true,
    }
}

/// The base MAC to hand to `esp_base_mac_addr_set` so the Bluetooth MAC (base + 2 in the last byte)
/// equals `wanted`.
pub const fn base_mac(wanted: &[u8; 6]) -> [u8; 6] {
    [
        wanted[0],
        wanted[1],
        wanted[2],
        wanted[3],
        wanted[4],
        wanted[5].wrapping_sub(2),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_descriptor_is_170_bytes_with_the_pro_controller_report_ids() {
        assert_eq!(HID_DESC.len(), 170);
        assert_eq!(HID_DESC_LEN, 170);
        // Usage page generic desktop, usage game pad, collection application ...
        assert_eq!(&HID_DESC[..6], &[0x05, 0x01, 0x09, 0x05, 0xA1, 0x01]);
        // ... closed by the last byte.
        assert_eq!(HID_DESC[169], 0xC0);
        // Report IDs (0x85 nn): input 0x21 0x30 0x31 0x32 0x33 0x3F, output 0x01 0x10 0x11 0x12.
        let ids: std::vec::Vec<u8> = HID_DESC
            .windows(2)
            .filter(|w| w[0] == 0x85)
            .map(|w| w[1])
            .collect();
        assert_eq!(
            ids,
            [0x21, 0x30, 0x31, 0x32, 0x33, 0x3F, 0x01, 0x10, 0x11, 0x12]
        );
    }

    #[test]
    fn hid_descriptor_bytes_are_those_of_bt_hid_c() {
        // Two checksums of the C array `k_hid_desc` in bt_hid.c (the byte sum, and the sum of
        // (index + 1) * byte), computed from that file: a typo or a swap anywhere shows.
        let sum: u32 = HID_DESC.iter().map(|&b| u32::from(b)).sum();
        assert_eq!(sum, 10035);
        let weighted: u32 = HID_DESC
            .iter()
            .enumerate()
            .map(|(i, &b)| (i as u32 + 1) * u32::from(b))
            .sum();
        assert_eq!(weighted, 870_733);
        // Output report 0x10 is 9 bytes long (packet number + 8 rumble bytes).
        let at = HID_DESC
            .windows(3)
            .position(|w| w == [0x85, 0x10, 0x09])
            .unwrap();
        assert_eq!(&HID_DESC[at + 3..at + 8], &[0x10, 0x75, 0x08, 0x95, 0x09]);
    }

    #[test]
    fn sdp_strings_are_zero_padded_50_byte_buffers() {
        assert_eq!(SDP_NAME.len(), 50);
        assert_eq!(&SDP_NAME[..16], b"Wireless Gamepad");
        assert!(SDP_NAME[16..].iter().all(|&b| b == 0));
        assert_eq!(&SDP_DESCRIPTION[..7], b"Gamepad");
        assert!(SDP_DESCRIPTION[7..].iter().all(|&b| b == 0));
        assert_eq!(&SDP_PROVIDER[..8], b"Nintendo");
        assert!(SDP_PROVIDER[8..].iter().all(|&b| b == 0));
        assert_eq!(&sdp_string(&"x".repeat(80))[..], "x".repeat(50).as_bytes());
    }

    #[test]
    fn device_identity_constants() {
        assert_eq!(DEVICE_NAME, "Pro Controller");
        assert_eq!(COD_VALUE, 0x002508);
        assert_eq!(
            COD_VALUE & COD_LIMITED_DISCOVERABLE_BIT,
            COD_LIMITED_DISCOVERABLE_BIT
        );
        assert_eq!((USB_VID, USB_PID), (0x057E, 0x2009));
        assert_eq!((DI_VERSION, DI_PROFILE_VERSION), (0x0001, 0x0103));
        assert_eq!(HID_SUBCLASS_GAMEPAD, 0x08);
        assert_eq!(OUI, [0x7C, 0xBB, 0x8A]);
        assert_eq!(
            (VIBRATOR_BYTE, STICK_CENTER, STICK_DELTA),
            (0xB0, 0x800, 0x700)
        );
    }

    #[test]
    fn a_stored_valid_address_is_kept() {
        let stored = [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21];
        let c = bd_addr_policy(Some(stored), || panic!("no random bytes needed"));
        assert_eq!(
            c,
            BdAddrChoice {
                addr: stored,
                save: false
            }
        );
    }

    #[test]
    fn a_missing_or_multicast_address_is_replaced_by_oui_and_random_bytes() {
        let want = BdAddrChoice {
            addr: [0x7C, 0xBB, 0x8A, 1, 2, 3],
            save: true,
        };
        assert_eq!(bd_addr_policy(None, || [1, 2, 3]), want);
        // bit 0 of the first byte set = multicast: not valid
        let multicast = [0x01, 0xBB, 0x8A, 0x13, 0xD7, 0x21];
        assert!(!bd_addr_is_valid(&multicast));
        assert_eq!(bd_addr_policy(Some(multicast), || [1, 2, 3]), want);
        assert!(bd_addr_is_valid(&[0xFE, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn base_mac_is_two_below_the_wanted_address_in_the_last_byte() {
        assert_eq!(
            base_mac(&[0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21]),
            [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x1F]
        );
        // wraps without a borrow into the next byte, as `(uint8_t)(want[5] - 2)`
        assert_eq!(
            base_mac(&[0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x01]),
            [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0xFF]
        );
    }
}
