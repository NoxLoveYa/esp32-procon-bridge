//! Virtual SPI flash of a Pro Controller, as served to subcommand 0x10 (SPI flash read). Port of
//! `firmware/src/spi_image.c`. Layout follows dekuNukem/Nintendo_Switch_Reverse_Engineering
//! `spi_flash_notes.md`. The C code keeps the image in globals; here it is a value ([`SpiImage`]).

use crate::identity::{
    BODY_RGB, BUTTONS_RGB, GRIP_RGB, SPI_SERIAL_PREFIX, STICK_CENTER, STICK_DELTA,
};

/// Subcommand 0x10 returns at most 29 bytes.
pub const SPI_READ_MAX: u8 = 0x1D;

/// Only two regions hold data; everything else reads 0xFF.
const FACTORY_BASE: u32 = 0x6000;
const FACTORY_SIZE: usize = 0x100;
const USER_BASE: u32 = 0x8000;
const USER_SIZE: usize = 0x40;

/// Stick device parameters (dead zone, range ratio, ...): Pro Controller values.
const STICK_PARAMS: [u8; 18] = [
    0x0F, 0x30, 0x61, 0x96, 0x30, 0xF3, 0xD4, 0x14, 0x54, 0x41, 0x15, 0x54, 0xC7, 0x79, 0x9C, 0x33,
    0x36, 0x63,
];

/// Factory 6-axis calibration at 0x6020: accel origin, accel scale, gyro origin, gyro scale. Origins
/// are 0 on purpose: the PC sends a gyro of exactly 0 at rest, and any nonzero gyro origin makes the
/// Switch subtract it (1.75-2.5 deg/s of drift).
const IMU_CAL: [u8; 24] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // accel origin X Y Z
    0x00, 0x40, 0x00, 0x40, 0x00, 0x40, // accel scale X Y Z: 0x4000 = 4096 LSB per G
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // gyro origin X Y Z
    0x3B, 0x34, 0x3B, 0x34, 0x3B, 0x34, // gyro scale X Y Z: 0x343B = 13371/936 LSB per deg/s
];

/// 6-axis horizontal offsets at 0x6080 for a Pro Controller.
const IMU_HORIZ: [u8; 6] = [0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F];

/// Pack two 12-bit values into three bytes (the Switch's stick/calibration packing).
const fn pack12(a: u16, b: u16) -> [u8; 3] {
    [
        (a & 0xFF) as u8,
        (((a >> 8) & 0x0F) | ((b & 0x0F) << 4)) as u8,
        ((b >> 4) & 0xFF) as u8,
    ]
}

/// Stick calibration, 9 bytes = 6 x 12-bit.
/// Left: xmax-delta, ymax-delta, xcenter, ycenter, xmin-delta, ymin-delta.
/// Right: xcenter, ycenter, xmin-delta, ymin-delta, xmax-delta, ymax-delta.
/// Center 0x800 matches the PC side (center 2048); the deltas stay above the Switch's sanity floor
/// for a Pro Controller (>= 0x542, X max >= 0x4D5), otherwise it ignores the table.
const fn stick_cal(left: bool) -> [u8; 9] {
    let c = STICK_CENTER;
    let d = STICK_DELTA;
    let (p0, p1, p2) = if left {
        (pack12(d, d), pack12(c, c), pack12(d, d))
    } else {
        (pack12(c, c), pack12(d, d), pack12(d, d))
    };
    [
        p0[0], p0[1], p0[2], p1[0], p1[1], p1[2], p2[0], p2[1], p2[2],
    ]
}

/// The image: the factory region (0x6000..0x6100) and the user region (0x8000..0x8040).
#[derive(Clone, PartialEq, Eq)]
pub struct SpiImage {
    factory: [u8; FACTORY_SIZE],
    user: [u8; USER_SIZE],
}

impl core::fmt::Debug for SpiImage {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SpiImage").finish_non_exhaustive()
    }
}

impl SpiImage {
    /// Build the image. `bd_addr` (6 bytes, display order) seeds the serial number; with `serial`
    /// false the serial reads as "no serial" (0xFF).
    pub fn new(bd_addr: &[u8; 6], serial: bool) -> Self {
        let mut img = Self {
            factory: [0xFF; FACTORY_SIZE],
            user: [0xFF; USER_SIZE], // 0x8010/0x801B/0x8026: no B2 A1 magic = no user calibration
        };

        if serial {
            // 0x6000: serial number, ASCII, NUL padded. "XAW1" + 8 digits seeded from the BD address.
            // (A first byte >= 0x80 means "no serial": the 0xFF fill above.)
            let seed = (u32::from(bd_addr[3]) << 16)
                | (u32::from(bd_addr[4]) << 8)
                | u32::from(bd_addr[5]);
            let mut num = seed.wrapping_mul(2_654_435_761) % 100_000_000;
            let mut s = [0u8; 16];
            s[..4].copy_from_slice(&SPI_SERIAL_PREFIX);
            for i in (4..12).rev() {
                s[i] = b'0' + (num % 10) as u8;
                num /= 10;
            }
            img.put(0x6000, &s);
        }

        img.put_byte(0x6012, 0x03); // device type: Pro Controller
        img.put_byte(0x6013, 0xA0);
        img.put_byte(0x601B, 0x01); // colors in SPI are valid

        img.put(0x6020, &IMU_CAL);

        // 0x603D: left stick cal, right stick cal, spacer, body color, button color, grips.
        img.put(0x603D, &stick_cal(true));
        img.put(0x6046, &stick_cal(false));
        img.put_byte(0x604F, 0xFF);
        img.put(0x6050, &BODY_RGB);
        img.put(0x6053, &BUTTONS_RGB);
        img.put(0x6056, &GRIP_RGB);
        img.put(0x6059, &GRIP_RGB);

        img.put(0x6080, &IMU_HORIZ);
        img.put(0x6086, &STICK_PARAMS);
        img.put(0x6098, &STICK_PARAMS);
        img
    }

    fn put(&mut self, addr: u32, src: &[u8]) {
        let start = (addr - FACTORY_BASE) as usize;
        if let Some(dst) = self.factory.get_mut(start..start + src.len()) {
            dst.copy_from_slice(src);
        }
    }

    fn put_byte(&mut self, addr: u32, v: u8) {
        self.put(addr, &[v]);
    }

    fn byte_at(&self, addr: u32) -> u8 {
        if addr >= FACTORY_BASE && addr < FACTORY_BASE + FACTORY_SIZE as u32 {
            return self
                .factory
                .get((addr - FACTORY_BASE) as usize)
                .copied()
                .unwrap_or(0xFF);
        }
        if addr >= USER_BASE && addr < USER_BASE + USER_SIZE as u32 {
            return self
                .user
                .get((addr - USER_BASE) as usize)
                .copied()
                .unwrap_or(0xFF);
        }
        0xFF
    }

    /// Read `len` (at most [`SPI_READ_MAX`]; more is clamped) bytes at `addr` into the start of
    /// `out`. Unmapped addresses read as 0xFF (erased flash). Nothing is written past `len` or
    /// `out.len()`.
    pub fn read(&self, addr: u32, len: u8, out: &mut [u8]) {
        let len = usize::from(len.min(SPI_READ_MAX));
        for (i, slot) in out.iter_mut().take(len).enumerate() {
            *slot = self.byte_at(addr.wrapping_add(i as u32));
        }
    }
}

#[cfg(test)]
mod tests {
    //! The `test_spi_*` cases of `firmware/test/test_pro_report/test_pro_report.c` that read the image
    //! directly (the ones that go through subcommand 0x10 are in `report::tests`).

    use super::*;

    const MAC: [u8; 6] = [0x7C, 0xBB, 0x8A, 0x12, 0x34, 0x56];

    fn image() -> SpiImage {
        SpiImage::new(&MAC, true)
    }

    fn read<const N: usize>(img: &SpiImage, addr: u32) -> [u8; N] {
        let mut out = [0u8; N];
        img.read(addr, N as u8, &mut out);
        out
    }

    /// Decode the 12-bit values of a stick calibration group exactly as spi_flash_notes.md does.
    fn decode_cal(c: &[u8]) -> [u16; 6] {
        let u = |i: usize| u16::from(c[i]);
        [
            ((u(1) << 8) & 0xF00) | u(0),
            (u(2) << 4) | (u(1) >> 4),
            ((u(4) << 8) & 0xF00) | u(3),
            (u(5) << 4) | (u(4) >> 4),
            ((u(7) << 8) & 0xF00) | u(6),
            (u(8) << 4) | (u(7) >> 4),
        ]
    }

    #[test]
    fn spi_serial_is_ascii() {
        let s: [u8; 16] = read(&image(), 0x6000);
        assert!(s[0] < 0x80);
        assert_eq!(s[0], b'X');
        for b in s {
            assert!(b == 0 || (b'0'..=b'Z').contains(&b));
        }
    }

    #[test]
    fn spi_serial_is_xaw1_and_eight_digits_from_the_address() {
        let s: [u8; 16] = read(&image(), 0x6000);
        assert_eq!(&s[..4], b"XAW1");
        assert!(s[4..12].iter().all(u8::is_ascii_digit));
        assert_eq!(&s[12..], &[0, 0, 0, 0]);
        // 0x123456 * 2654435761 mod 2^32, mod 1e8 (hand-checked against spi_image.c)
        let seed: u32 = 0x12_3456;
        let want = seed.wrapping_mul(2_654_435_761) % 100_000_000;
        let digits: std::string::String = s[4..12].iter().map(|&b| b as char).collect();
        assert_eq!(digits, format!("{want:08}"));
        // another address gives another serial
        let other = SpiImage::new(&[0x7C, 0xBB, 0x8A, 0x12, 0x34, 0x57], true);
        assert_ne!(read::<16>(&other, 0x6000), s);
    }

    #[test]
    fn no_serial_reads_as_ff() {
        let img = SpiImage::new(&MAC, false);
        assert_eq!(read::<16>(&img, 0x6000), [0xFF; 16]);
        assert_eq!(read::<1>(&img, 0x6012), [0x03]); // the rest is unchanged
    }

    #[test]
    fn spi_device_type_and_color_flag() {
        let img = image();
        assert_eq!(read::<1>(&img, 0x6012), [0x03]);
        assert_eq!(read::<1>(&img, 0x6013), [0xA0]);
        assert_eq!(read::<1>(&img, 0x601B), [0x01]);
    }

    #[test]
    fn spi_stick_calibration_is_centered_and_passes_switch_sanity_check() {
        let cal: [u8; 0x19] = read(&image(), 0x603D);
        let l = decode_cal(&cal[0..9]);
        let r = decode_cal(&cal[9..18]);
        // Left: xmax, ymax, xcenter, ycenter, xmin, ymin. Right: xcenter, ycenter, xmin, ymin, xmax, ymax.
        assert_eq!(l[2], 0x800);
        assert_eq!(l[3], 0x800);
        assert_eq!(r[0], 0x800);
        assert_eq!(r[1], 0x800);
        // spi_flash_notes.md: Pro Controller needs Y max, X min, Y min deltas >= 0x542 and X max >= 0x4D5.
        assert!(l[0] >= 0x4D5 && l[1] >= 0x542 && l[4] >= 0x542 && l[5] >= 0x542);
        assert!(r[4] >= 0x4D5 && r[5] >= 0x542 && r[2] >= 0x542 && r[3] >= 0x542);
        // and the exact bytes: centre 0x800 packs to 00 08 80, delta 0x700 to 00 07 70
        assert_eq!(
            &cal[0..9],
            &[0x00, 0x07, 0x70, 0x00, 0x08, 0x80, 0x00, 0x07, 0x70]
        );
        assert_eq!(
            &cal[9..18],
            &[0x00, 0x08, 0x80, 0x00, 0x07, 0x70, 0x00, 0x07, 0x70]
        );
        assert_eq!(cal[18], 0xFF); // the spacer at 0x604F is the next byte
    }

    #[test]
    fn spi_user_calibration_is_absent() {
        let img = image();
        let mut u = [0u8; 0x24];
        img.read(0x8010, 0x18, &mut u[..0x18]);
        img.read(0x8028, 0x0C, &mut u[0x18..]);
        assert!(u.iter().all(|&b| b == 0xFF)); // no B2 A1 magic anywhere
        for addr in [0x8010, 0x801B, 0x8026] {
            assert_ne!(read::<1>(&img, addr)[0], 0xB2);
        }
    }

    #[test]
    fn spi_unmapped_reads_ff_and_oversize_is_clamped() {
        let img = image();
        let mut b = [0u8; SPI_READ_MAX as usize + 4];
        img.read(0x1000, SPI_READ_MAX, &mut b);
        assert!(b[..SPI_READ_MAX as usize].iter().all(|&x| x == 0xFF));
        let mut b = [0xEE; SPI_READ_MAX as usize + 4];
        img.read(0x6000, 0xFF, &mut b);
        assert_eq!(b[SPI_READ_MAX as usize], 0xEE); // nothing written past the clamp
        assert_ne!(b[SPI_READ_MAX as usize - 1], 0xEE); // and everything up to it
    }

    #[test]
    fn spi_imu_calibration_scale_and_horizontal_offsets() {
        let img = image();
        let c: [u8; 24] = read(&img, 0x6020);
        // accel scale 0x4000 on all axes, gyro scale 0x343B
        assert_eq!(c[6], 0x00);
        assert_eq!(c[7], 0x40);
        assert_eq!(c[18], 0x3B);
        assert_eq!(c[19], 0x34);
        for i in 0..3 {
            assert_eq!(c[6 + 2 * i], 0x00); // accel scale X Y Z = 0x4000
            assert_eq!(c[7 + 2 * i], 0x40);
            assert_eq!(c[18 + 2 * i], 0x3B); // gyro scale X Y Z = 0x343B
            assert_eq!(c[19 + 2 * i], 0x34);
        }
        // origins are zero: the PC sends gyro 0 at rest, any origin would show up as drift
        for i in 0..6 {
            assert_eq!(c[i], 0x00); // accel origin X Y Z
            assert_eq!(c[12 + i], 0x00); // gyro origin X Y Z
        }
        let h: [u8; 24] = read(&img, 0x6080);
        // PROTOCOL.md: horizontal offsets 50 FD 00 00 C6 0F (-688, 0, 4038)
        assert_eq!(&h[..6], &[0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F]);
    }

    #[test]
    fn the_rest_of_the_factory_region() {
        let img = image();
        // colours: body, buttons, left grip, right grip
        assert_eq!(
            read::<12>(&img, 0x6050),
            [0x32, 0x32, 0x32, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        // stick parameters twice, the second copy 0x12 bytes behind the first
        let first: [u8; 18] = read(&img, 0x6086);
        assert_eq!(first, STICK_PARAMS);
        assert_eq!(read::<18>(&img, 0x6098), STICK_PARAMS);
        // the gaps between the blocks stay erased
        assert_eq!(read::<1>(&img, 0x6014), [0xFF]);
        assert_eq!(read::<1>(&img, 0x60AA), [0xFF]);
        assert_eq!(read::<1>(&img, 0x60FF), [0xFF]);
        assert_eq!(read::<1>(&img, 0x6100), [0xFF]);
    }

    #[test]
    fn a_read_straddling_a_region_edge_and_the_address_wrap() {
        let img = image();
        let mut b = [0u8; 4];
        img.read(0x60FE, 4, &mut b); // last two bytes of the factory region, then unmapped
        assert_eq!(b[2..], [0xFF, 0xFF]);
        img.read(0xFFFF_FFFE, 4, &mut b); // wraps through 0 like uint32_t does
        assert_eq!(b, [0xFF; 4]);
        let mut short = [0u8; 2];
        img.read(0x6000, 8, &mut short); // an output shorter than len: filled, never overrun
        assert_eq!(short[0], b'X');
    }
}
