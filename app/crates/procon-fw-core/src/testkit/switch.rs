//! The Switch side of a handshake: the output reports a Switch 2 sends, in the order measured on a
//! real one (docs/V2-DESIGN.md 3.12.3).

use std::vec::Vec;

/// Builds output reports and the handshake script.
pub struct FakeSwitch;

/// The rumble bytes of a Switch with nothing to vibrate (`00 01 40 40` twice).
pub const IDLE_RUMBLE: [u8; 8] = [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40];

impl FakeSwitch {
    /// Body of output report 0x01 (without the id): packet number, 8 rumble bytes, subcommand, arguments.
    pub fn output_01(packet: u8, rumble: [u8; 8], sub: u8, args: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(10 + args.len());
        v.push(packet);
        v.extend_from_slice(&rumble);
        v.push(sub);
        v.extend_from_slice(args);
        v
    }

    /// Body of output report 0x10 (without the id): packet number and 8 rumble bytes.
    pub fn output_10(packet: u8, rumble: [u8; 8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(9);
        v.push(packet);
        v.extend_from_slice(&rumble);
        v
    }

    /// An SPI flash read subcommand: address (little endian) and length.
    pub fn spi_read(addr: u32, len: u8) -> (u8, Vec<u8>) {
        let a = addr.to_le_bytes();
        (0x10, std::vec![a[0], a[1], a[2], a[3], len])
    }

    /// The subcommands of a Switch 2 handshake, in order: device info (0x02), shipment low power
    /// (0x08), the SPI reads, input mode 0x30 (0x03), trigger times (0x04), IMU on (0x40), player lights
    /// = 1 (0x30), vibration on (0x48), MCU configuration (0x21). 15 in all ("about 16").
    pub fn handshake() -> Vec<(u8, Vec<u8>)> {
        let mut steps: Vec<(u8, Vec<u8>)> = Vec::new();
        steps.push((0x02, Vec::new()));
        steps.push((0x08, std::vec![0x00]));
        for (addr, len) in [
            (0x6000u32, 0x10u8),
            (0x6050, 0x0D),
            (0x6080, 0x18),
            (0x6098, 0x12),
            (0x8010, 0x18),
            (0x603D, 0x19),
            (0x6020, 0x18),
        ] {
            steps.push(Self::spi_read(addr, len));
        }
        steps.push((0x03, std::vec![0x30]));
        steps.push((0x04, Vec::new()));
        steps.push((0x40, std::vec![0x01]));
        steps.push((0x30, std::vec![0x01]));
        steps.push((0x48, std::vec![0x01]));
        steps.push((0x21, std::vec![0x21, 0x21, 0x01, 0x03]));
        steps
    }
}
