//! Pro Controller report logic: builds the 0x30 / 0x21 input reports and answers the Switch's
//! output report 0x01 subcommands. Port of `firmware/src/pro_report.c` (docs/V2-DESIGN.md F21-F29).
//!
//! Reports are handled WITHOUT their report-ID byte. Bluedroid strips it on receive and adds it on
//! send (the `report_id` argument), so every buffer here starts at the byte after the ID:
//!
//! ```text
//! input report body (48 bytes)
//!   [0]      timer
//!   [1]      battery / connection
//!   [2..4]   buttons (right, shared, left)
//!   [5..7]   left stick,  [8..10] right stick
//!   [11]     vibrator input byte
//!   0x30:    [12..47] IMU, 3 samples x (accel XYZ, gyro XYZ) int16 LE
//!   0x21:    [12] ack, [13] subcommand id, [14..47] reply data
//!
//! output report 0x01 body:  [0] packet number, [1..8] rumble, [9] subcommand id, [10..] arguments
//! output report 0x10 body:  [0] packet number, [1..8] rumble
//! ```
//!
//! Integer math only, no allocation, no panic path (`indexing_slicing` is denied).

#![deny(clippy::indexing_slicing)]

use crate::identity::VIBRATOR_BYTE;
use crate::spi_image::{SpiImage, SPI_READ_MAX};
use crate::time::{Ms32, Us32};
use crate::tunables::Tunables;

/// Body length of every input report we send.
pub const REPORT_LEN: usize = 48;

/// Gyro scaling modes (PROTOCOL.md CONFIG key 0x03): gyro as received.
pub const GYRO_NONE: u8 = 0;
/// x elapsed/15 only when elapsed is above 15 ms.
pub const GYRO_OVER: u8 = 1;
/// x elapsed/15 always: below 15 ms it scales down.
pub const GYRO_ALWAYS: u8 = 2;

const IMU_SAMPLES: usize = 3;
/// accel X Y Z, gyro X Y Z, int16 LE.
const IMU_SAMPLE_LEN: usize = 12;
const IMU_GYRO_OFFSET: usize = 6;

/// Replies sit at fixed offsets of the 48-byte body.
/// Ack byte, then the echoed subcommand id, then the data.
const R_ACK: usize = 12;
const R_DATA: usize = 14;

/// Resting IMU, 3 samples of (accel XYZ, gyro XYZ), PROTOCOL.md "IMU convention": a controller lying
/// flat with the 9.67 deg mounting tilt reads accel (-688, 0, 4038), gyro 0. Same 3 times.
const NEUTRAL_IMU: [u8; 36] = [
    0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// Same layout as the INPUT frame payload of PROTOCOL.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProInput {
    pub buttons: [u8; 3],
    pub lstick: [u8; 3],
    pub rstick: [u8; 3],
    /// 3 samples, oldest first.
    pub imu: [u8; 36],
}

impl ProInput {
    /// No buttons, sticks centered, IMU at rest: gyro 0, accel (-688, 0, 4038) in all 3 samples.
    pub const fn neutral() -> Self {
        Self {
            buttons: [0; 3],
            // Stick centered: x = y = 2048 packs to 00 08 80.
            lstick: [0x00, 0x08, 0x80],
            rstick: [0x00, 0x08, 0x80],
            imu: NEUTRAL_IMU,
        }
    }

    /// The 45-byte INPUT frame payload as a `ProInput` (the same bytes, in the same order).
    pub fn from_payload(p: &[u8; 45]) -> Self {
        let mut r = Self::neutral();
        let (head, imu) = p.split_at(9);
        let (buttons, sticks) = head.split_at(3);
        let (lstick, rstick) = sticks.split_at(3);
        r.buttons.copy_from_slice(buttons);
        r.lstick.copy_from_slice(lstick);
        r.rstick.copy_from_slice(rstick);
        r.imu.copy_from_slice(imu);
        r
    }

    /// The INPUT frame payload again.
    pub fn to_payload(&self) -> [u8; 45] {
        let mut p = [0u8; 45];
        let (head, imu) = p.split_at_mut(9);
        let (buttons, sticks) = head.split_at_mut(3);
        let (lstick, rstick) = sticks.split_at_mut(3);
        buttons.copy_from_slice(&self.buttons);
        lstick.copy_from_slice(&self.lstick);
        rstick.copy_from_slice(&self.rstick);
        imu.copy_from_slice(&self.imu);
        p
    }
}

impl Default for ProInput {
    fn default() -> Self {
        Self::neutral()
    }
}

/// The few tunables the report code reads (the C code read the macros).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportCfg {
    /// `PROCON_BATTERY_BYTE`.
    pub battery_byte: u8,
    /// `PROCON_IMU_REPORT_MS`: the motion the Switch assumes every report carries.
    pub imu_report_ms: u32,
    /// `PROCON_IMU_ELAPSED_MAX_MS`.
    pub imu_elapsed_max_ms: u32,
    /// `PROCON_IMU_NEWEST_FIRST`.
    pub imu_newest_first: bool,
    /// `PROCON_HANDSHAKE_MAX_MS`.
    pub handshake_max_ms: u32,
}

impl ReportCfg {
    pub const DEFAULT: Self = Self::from_tunables(&Tunables::DEFAULT);

    pub const fn from_tunables(t: &Tunables) -> Self {
        Self {
            battery_byte: t.battery_byte as u8,
            imu_report_ms: t.imu_report_ms,
            imu_elapsed_max_ms: t.imu_elapsed_max_ms,
            imu_newest_first: t.imu_newest_first != 0,
            handshake_max_ms: t.handshake_max_ms,
        }
    }
}

/// What [`Pro::handle_output`] found in an output report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProResult {
    pub has_reply: bool,
    /// 0x21
    pub reply_id: u8,
    pub reply: [u8; REPORT_LEN],
    pub rumble_changed: bool,
    pub rumble: [u8; 8],
    pub lights_changed: bool,
    /// Subcommand 0x06 arg 0.
    pub request_disconnect: bool,
    /// Subcommand id handled, `None` if none.
    pub subcommand: Option<u8>,
}

impl ProResult {
    const fn empty() -> Self {
        Self {
            has_reply: false,
            reply_id: 0,
            reply: [0; REPORT_LEN],
            rumble_changed: false,
            rumble: [0; 8],
            lights_changed: false,
            request_disconnect: false,
            subcommand: None,
        }
    }
}

/// The emulated controller: what the Switch has set, the SPI image, the settings of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pro {
    pub bd_addr: [u8; 6],
    /// Input report mode from subcommand 0x03; 0 = none yet.
    pub mode: u8,
    pub mode_set_ms: Ms32,
    /// Last argument of subcommand 0x30.
    pub player_lights: u8,
    /// A non-zero player-light value has arrived.
    pub lights_set: bool,
    pub imu_enabled: bool,
    pub vibration_enabled: bool,
    pub rumble_valid: bool,
    /// Last rumble bytes reported.
    pub rumble: [u8; 8],
    spi: SpiImage,
    cfg: ReportCfg,
}

/// Multiply a little-endian int16 by num/den, rounded to nearest (half away from zero), saturated.
fn scale_i16(v: [u8; 2], num: u32, den: u32) -> [u8; 2] {
    let x = i64::from(i16::from_le_bytes(v));
    let den = i64::from(den);
    let s = x * i64::from(num);
    let half = den / 2;
    let s = (s + if s >= 0 { half } else { -half }) / den;
    let s = s.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
    s.to_le_bytes()
}

/// Copy `src` to `out[at..]`; a range outside `out` is ignored.
fn put(out: &mut [u8; REPORT_LEN], at: usize, src: &[u8]) {
    if let Some(dst) = out.get_mut(at..at.saturating_add(src.len())) {
        dst.copy_from_slice(src);
    }
}

impl Pro {
    /// A controller with the SPI image seeded from `bd_addr`. Call [`session_reset`](Self::session_reset)
    /// when a connection starts.
    pub fn new(bd_addr: [u8; 6], t: &Tunables) -> Self {
        Self {
            bd_addr,
            mode: 0,
            mode_set_ms: Ms32::ZERO,
            player_lights: 0,
            lights_set: false,
            imu_enabled: false,
            vibration_enabled: false,
            rumble_valid: false,
            rumble: [0; 8],
            spi: SpiImage::new(&bd_addr, t.spi_serial()),
            cfg: ReportCfg::from_tunables(t),
        }
    }

    /// The SPI image this controller serves.
    pub const fn spi(&self) -> &SpiImage {
        &self.spi
    }

    pub const fn cfg(&self) -> &ReportCfg {
        &self.cfg
    }

    /// A new connection starts: forget everything the previous Switch session set.
    pub fn session_reset(&mut self) {
        self.mode = 0;
        self.mode_set_ms = Ms32::ZERO;
        self.player_lights = 0;
        self.lights_set = false;
        self.imu_enabled = false;
        self.vibration_enabled = false;
        self.rumble_valid = false;
        self.rumble = [0; 8];
    }

    fn fill_prefix(&self, input: &ProInput, timer: u8, out: &mut [u8; REPORT_LEN]) {
        put(out, 0, &[timer, self.cfg.battery_byte]);
        put(out, 2, &input.buttons);
        put(out, 5, &input.lstick);
        put(out, 8, &input.rstick);
        put(out, 11, &[VIBRATOR_BYTE]);
    }

    /// Standard full report 0x30 body. `elapsed_us` is the time this report stands for, i.e. since
    /// the previous one really sent (see [`elapsed_us`](Self::elapsed_us)). The gyro of each sample is
    /// multiplied by `elapsed_us / (imu_report_ms * 1000)` (rounded, saturated to int16, accel
    /// untouched) according to `gyro_mode`, because the Switch assumes 15 ms of motion per report.
    /// The IMU samples are written newest first when `imu_newest_first` (INPUT frames: oldest
    /// first). The stored INPUT frame is never changed. The IMU is zero until subcommand 0x40
    /// enables it.
    pub fn build_full(
        &self,
        input: &ProInput,
        timer: u8,
        elapsed_us: u32,
        gyro_mode: u8,
        out: &mut [u8; REPORT_LEN],
    ) {
        self.fill_prefix(input, timer, out);
        if !self.imu_enabled {
            if let Some(imu) = out.get_mut(12..) {
                imu.fill(0);
            }
            return;
        }
        // The Switch integrates every report as imu_report_ms of motion, whatever the real time
        // between reports was: a report that stands for a longer or shorter time needs a gyro larger
        // or smaller in proportion. Accel is not integrated, so it is never scaled.
        let report_us = self.cfg.imu_report_ms.saturating_mul(1000);
        let scale = gyro_mode == GYRO_ALWAYS || (gyro_mode == GYRO_OVER && elapsed_us > report_us);
        for i in 0..IMU_SAMPLES {
            let src = if self.cfg.imu_newest_first {
                IMU_SAMPLES - 1 - i
            } else {
                i
            };
            let mut sample = [0u8; IMU_SAMPLE_LEN];
            if let Some(s) = input
                .imu
                .get(src * IMU_SAMPLE_LEN..(src + 1) * IMU_SAMPLE_LEN)
            {
                sample.copy_from_slice(s);
            }
            if scale {
                for axis in 0..3 {
                    let at = IMU_GYRO_OFFSET + axis * 2;
                    if let (Some(&lo), Some(&hi)) = (sample.get(at), sample.get(at + 1)) {
                        let [a, b] = scale_i16([lo, hi], elapsed_us, report_us);
                        if let Some(d) = sample.get_mut(at..at + 2) {
                            d.copy_from_slice(&[a, b]);
                        }
                    }
                }
            }
            put(out, 12 + i * IMU_SAMPLE_LEN, &sample);
        }
    }

    /// Real time a report built at `now` stands for: `now - last_sent`, capped at
    /// `imu_elapsed_max_ms`. `nominal_us` is returned when nothing was sent yet (`last_sent` 0) or
    /// the clock is behind.
    pub fn elapsed_us(&self, now: Us32, last_sent: Us32, nominal_us: u32) -> u32 {
        if last_sent.get() == 0 {
            return nominal_us;
        }
        if now.since(last_sent) < 0 {
            return nominal_us;
        }
        let d = now.wrapping_since(last_sent);
        let cap = self.cfg.imu_elapsed_max_ms.saturating_mul(1000);
        d.min(cap)
    }

    /// Handle an output report from the Switch. `report_id` is 0x01 or 0x10; anything else is
    /// ignored. Returns an optional 0x21 reply, a rumble change, a player-light change.
    pub fn handle_output(
        &mut self,
        report_id: u8,
        data: &[u8],
        input: &ProInput,
        timer: u8,
        now_ms: Ms32,
    ) -> ProResult {
        let mut res = ProResult::empty();

        if (report_id != 0x01 && report_id != 0x10) || data.len() < 9 {
            return res;
        }

        // Rumble: bytes 1..8, forwarded only when they change.
        let mut rumble = [0u8; 8];
        if let Some(r) = data.get(1..9) {
            rumble.copy_from_slice(r);
        }
        if !self.rumble_valid || self.rumble != rumble {
            self.rumble = rumble;
            self.rumble_valid = true;
            res.rumble_changed = true;
            res.rumble = rumble;
        }

        if report_id != 0x01 || data.len() < 10 {
            return res;
        }

        let sub = data.get(9).copied().unwrap_or(0);
        res.subcommand = Some(sub);
        res.has_reply = true;
        res.reply_id = 0x21;
        let mut reply = [0u8; REPORT_LEN];
        self.fill_prefix(input, timer, &mut reply);
        res.reply = reply;
        let args = data.get(10..).unwrap_or(&[]);
        self.handle_subcommand(sub, args, now_ms, &mut res);
        res
    }

    fn handle_subcommand(&mut self, sub: u8, arg: &[u8], now_ms: Ms32, res: &mut ProResult) {
        let a0 = arg.first().copied().unwrap_or(0);
        let r = &mut res.reply;

        match sub {
            // Bluetooth manual pairing (USB flow; best effort)
            0x01 => match a0 {
                0x01 => {
                    ack(r, 0x81, sub);
                    put(r, R_DATA, &[0x01]);
                    let mut le = self.bd_addr;
                    le.reverse(); // little endian
                    put(r, R_DATA + 1, &le);
                }
                0x02 => {
                    ack(r, 0x81, sub);
                    put(r, R_DATA, &[0x02]);
                    put(r, R_DATA + 1, &[0xAA; 16]); // LTK xor 0xAA; we hold no LTK of our own
                }
                0x03 => {
                    ack(r, 0x80, sub);
                    put(r, R_DATA, &[0x03]);
                }
                _ => ack_generic(r, sub),
            },
            // device info
            0x02 => {
                ack(r, 0x82, sub);
                put(r, R_DATA, &[0x03, 0x48]); // firmware 3.72
                put(r, R_DATA + 2, &[0x03, 0x02]); // Pro Controller
                put(r, R_DATA + 4, &self.bd_addr);
                put(r, R_DATA + 10, &[0x01, 0x01]); // use the colors stored in SPI
            }
            // input report mode
            0x03 => {
                ack(r, 0x80, sub);
                self.mode = a0;
                self.mode_set_ms = now_ms;
            }
            // trigger button elapsed time: 7 x uint16 LE, all zero
            0x04 => ack(r, 0x83, sub),
            // HCI state: 0 = disconnect
            0x06 => {
                ack(r, 0x80, sub);
                if !arg.is_empty() && a0 == 0x00 {
                    res.request_disconnect = true;
                }
            }
            // 0x07 reset pairing info, 0x08 shipment low power state, 0x20 reset NFC/IR MCU,
            // 0x22 NFC/IR MCU state, 0x38 home light, 0x41 IMU sensitivity, 0x42 IMU register write
            0x07 | 0x08 | 0x20 | 0x22 | 0x28 | 0x38 | 0x41 | 0x42 | 0x51 => ack(r, 0x80, sub),
            // SPI flash read
            0x10 => {
                if let [a, b, c, d, size, ..] = *arg {
                    let addr = u32::from_le_bytes([a, b, c, d]);
                    let size = size.min(SPI_READ_MAX);
                    ack(r, 0x90, sub);
                    put(r, R_DATA, &[a, b, c, d]);
                    put(r, R_DATA + 4, &[size]);
                    let mut data = [0u8; SPI_READ_MAX as usize];
                    self.spi.read(addr, size, &mut data);
                    put(r, R_DATA + 5, data.get(..usize::from(size)).unwrap_or(&[]));
                } else {
                    ack_generic(r, sub);
                }
            }
            // SPI write, sector erase: refuse, flash is write protected
            0x11 | 0x12 => {
                ack(r, 0x80, sub);
                put(r, R_DATA, &[0x01]);
            }
            // NFC/IR MCU configuration: report "MCU not initialised"
            0x21 => {
                ack(r, 0xA0, sub);
                put(r, R_DATA, &[0x01, 0x00, 0xFF, 0x00, 0x08, 0x00, 0x1B, 0x01]);
                put(r, REPORT_LEN - 1, &[0xC8]);
            }
            0x24 | 0x25 => {
                ack(r, 0x80, sub);
                put(r, R_DATA, &[0x00]);
            }
            0x29 => ack(r, 0xA8, sub),
            0x2B => ack(r, 0xA9, sub),
            // player lights
            0x30 => {
                ack(r, 0x80, sub);
                if a0 != self.player_lights {
                    res.lights_changed = true;
                }
                self.player_lights = a0;
                if a0 != 0 {
                    self.lights_set = true;
                }
            }
            0x31 => {
                ack(r, 0xB0, sub);
                put(r, R_DATA, &[self.player_lights]);
            }
            // enable IMU
            0x40 => {
                ack(r, 0x80, sub);
                self.imu_enabled = a0 != 0;
            }
            // IMU register read: echo start and count, zeros
            0x43 => {
                ack(r, 0xC0, sub);
                let count = arg.get(1).map_or(0, |&c| c.min(0x20));
                put(r, R_DATA, &[a0, count]);
            }
            // enable vibration
            0x48 => {
                ack(r, 0x80, sub);
                self.vibration_enabled = a0 != 0;
            }
            // regulated voltage: 0x0640 = 1600 -> about 4.0 V, "full"
            0x50 => {
                ack(r, 0xD0, sub);
                put(r, R_DATA, &[0x40, 0x06]);
            }
            // GPIO read
            0x52 => {
                ack(r, 0xD1, sub);
                put(r, R_DATA, &[0x14]);
            }
            // 0x00 and everything unknown
            _ => ack_generic(r, sub),
        }
    }

    /// `true` once the handshake is done and the fast 0x30 stream may start: input mode 0x30 was
    /// set and either a non-zero player light arrived or `handshake_max_ms` passed since.
    pub fn streaming_ready(&self, now_ms: Ms32) -> bool {
        if self.mode != 0x30 {
            return false;
        }
        self.lights_set || now_ms.wrapping_since(self.mode_set_ms) >= self.cfg.handshake_max_ms
    }
}

fn ack(r: &mut [u8; REPORT_LEN], ack_byte: u8, sub: u8) {
    put(r, R_ACK, &[ack_byte, sub]);
}

/// Unused subcommands: ACK 0x80, then 0x03 (dekuNukem subcommand notes).
fn ack_generic(r: &mut [u8; REPORT_LEN], sub: u8) {
    ack(r, 0x80, sub);
    put(r, R_DATA, &[0x03]);
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    //! The 40 cases of `firmware/test/test_pro_report/test_pro_report.c`, same names without the
    //! `test_` prefix, same inputs, same asserted values. The six `test_spi_*` cases that read the
    //! image directly are `spi_image::tests`; the ones that go through subcommand 0x10 are here.

    use std::vec::Vec;

    use super::*;

    const MAC: [u8; 6] = [0x7C, 0xBB, 0x8A, 0x12, 0x34, 0x56];
    const BODY_RGB: [u8; 3] = [0x32, 0x32, 0x32];
    const BUTTONS_RGB: [u8; 3] = [0xFF, 0xFF, 0xFF];

    const NEWEST_FIRST: bool = true; // PROCON_IMU_NEWEST_FIRST
    const IMU_REPORT_MS: u32 = 15;
    const IMU_ELAPSED_MAX_MS: u32 = 100;
    const HANDSHAKE_MAX_MS: u32 = 2000;
    const BATTERY_BYTE: u8 = 0x90;
    const VIBRATOR: u8 = 0xB0;

    struct Rig {
        pro: Pro,
        input: ProInput,
        res: ProResult,
    }

    fn rig() -> Rig {
        let mut pro = Pro::new(MAC, &Tunables::DEFAULT);
        pro.session_reset();
        Rig {
            pro,
            input: ProInput::neutral(),
            res: ProResult::empty(),
        }
    }

    /// Build an output report 0x01 body: packet number, rumble, subcommand, arguments.
    fn output01(sub: u8, args: &[u8]) -> Vec<u8> {
        let mut out = std::vec![0u8; 10];
        out[0] = 0x05;
        out[1..9].copy_from_slice(&[0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40]);
        out[9] = sub;
        out.extend_from_slice(args);
        out
    }

    impl Rig {
        fn send_sub(&mut self, sub: u8, args: &[u8], now_ms: u32) {
            let buf = output01(sub, args);
            self.res = self
                .pro
                .handle_output(0x01, &buf, &self.input, 0x42, Ms32::new(now_ms));
        }
    }

    fn put_i16(p: &mut [u8], v: i16) {
        p[..2].copy_from_slice(&v.to_le_bytes());
    }

    fn get_i16(p: &[u8]) -> i16 {
        i16::from_le_bytes([p[0], p[1]])
    }

    const fn ms(x: u32) -> u32 {
        x * 1000 // elapsed time is passed in microseconds
    }

    /// Sample i of the INPUT frame (oldest first): accel (10i+1, 10i+2, 10i+3), gyro (100i+1, 100i+2, 100i+3).
    fn fill_distinct_imu(input: &mut ProInput) {
        for i in 0..3usize {
            for a in 0..3usize {
                put_i16(&mut input.imu[i * 12 + a * 2..], (10 * i + a + 1) as i16);
                put_i16(
                    &mut input.imu[i * 12 + 6 + a * 2..],
                    (100 * i + a + 1) as i16,
                );
            }
        }
    }

    /// Index of the INPUT-frame sample that report slot `slot` must carry.
    fn expected_source(slot: usize) -> usize {
        if NEWEST_FIRST {
            2 - slot
        } else {
            slot
        }
    }

    fn full(r: &Rig, elapsed_us: u32, mode: u8) -> [u8; REPORT_LEN] {
        let mut out = [0u8; REPORT_LEN];
        r.pro.build_full(&r.input, 0, elapsed_us, mode, &mut out);
        out
    }

    // ---- input / report 0x30 ----

    #[test]
    fn neutral_input() {
        let r = rig();
        assert_eq!(r.input.buttons, [0, 0, 0]);
        assert_eq!(r.input.lstick, [0x00, 0x08, 0x80]);
        assert_eq!(r.input.rstick, [0x00, 0x08, 0x80]);
        // Resting IMU, PROTOCOL.md: accel (-688, 0, 4038), gyro 0, the same in all 3 samples.
        for s in 0..3 {
            assert_eq!(
                r.input.imu[s * 12..s * 12 + 12],
                [0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0, 0, 0, 0, 0, 0]
            );
        }
        assert_eq!(get_i16(&r.input.imu[0..]), -688);
        assert_eq!(get_i16(&r.input.imu[4..]), 4038);
    }

    // ---- IMU in the 0x30 report: order and timing ----

    #[test]
    fn report_imu_sample_order() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        fill_distinct_imu(&mut r.input);
        let out = full(&r, ms(IMU_REPORT_MS), GYRO_OVER);
        for slot in 0..3 {
            let src = expected_source(slot) * 12;
            assert_eq!(
                out[12 + slot * 12..24 + slot * 12],
                r.input.imu[src..src + 12]
            );
        }
        if NEWEST_FIRST {
            // newest first: the last INPUT sample (the newest) leads the report
            assert_eq!(get_i16(&out[12..]), 21);
            assert_eq!(get_i16(&out[12 + 6..]), 201);
            assert_eq!(get_i16(&out[12 + 24..]), 1);
        } else {
            assert_eq!(get_i16(&out[12..]), 1);
        }
    }

    #[test]
    fn report_gyro_scaled_when_interval_is_stretched() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        fill_distinct_imu(&mut r.input);
        let before = r.input.imu;

        // 30 ms = twice the motion the Switch assumes: gyro x2, accel untouched.
        let out = full(&r, ms(2 * IMU_REPORT_MS), GYRO_OVER);
        for slot in 0..3 {
            let src = &r.input.imu[expected_source(slot) * 12..];
            let dst = &out[12 + slot * 12..];
            for a in 0..3 {
                assert_eq!(get_i16(&src[a * 2..]), get_i16(&dst[a * 2..]));
                assert_eq!(2 * get_i16(&src[6 + a * 2..]), get_i16(&dst[6 + a * 2..]));
            }
        }
        // 66 ms (handshake pace): x 66/15 = 4.4, rounded to nearest. 201 * 66 / 15 = 884.4
        let out = full(&r, ms(66), GYRO_OVER);
        let newest = expected_source(0) as i32;
        assert_eq!(
            get_i16(&out[12 + 6..]),
            ((100 * newest + 1) * 66 / 15) as i16
        );

        // the stored INPUT frame is not touched
        assert_eq!(before, r.input.imu);
    }

    #[test]
    fn report_gyro_not_scaled_at_or_below_15ms() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        fill_distinct_imu(&mut r.input);
        let a = full(&r, ms(IMU_REPORT_MS), GYRO_OVER);
        let b = full(&r, ms(8), GYRO_OVER);
        assert_eq!(a, b);
        for slot in 0..3 {
            let src = expected_source(slot) * 12;
            assert_eq!(
                a[12 + slot * 12..24 + slot * 12],
                r.input.imu[src..src + 12]
            );
        }
    }

    #[test]
    fn report_gyro_scaling_saturates_and_handles_negatives() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        r.input.imu = [0; 36];
        // newest sample in the INPUT frame is sample 2; put the test values in all three
        for i in 0..3 {
            put_i16(&mut r.input.imu[i * 12 + 6..], 20000); // gyro X, saturates high
            put_i16(&mut r.input.imu[i * 12 + 8..], -20000); // gyro Y, saturates low
            put_i16(&mut r.input.imu[i * 12 + 10..], -3); // gyro Z: -3 * 2 = -6
            put_i16(&mut r.input.imu[i * 12 + 2..], 30000); // accel Y must stay
        }
        let out = full(&r, ms(30), GYRO_OVER);
        for slot in 0..3 {
            let s = &out[12 + slot * 12..];
            assert_eq!(get_i16(&s[2..]), 30000);
            assert_eq!(get_i16(&s[6..]), 32767);
            assert_eq!(get_i16(&s[8..]), -32768);
            assert_eq!(get_i16(&s[10..]), -6);
        }
    }

    #[test]
    fn report_neutral_imu_is_unchanged_by_scaling() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        let out = full(&r, ms(100), GYRO_ALWAYS); // neutral input: gyro 0, accel is not scaled
        for slot in 0..3 {
            assert_eq!(
                out[12 + slot * 12..24 + slot * 12],
                [0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0, 0, 0, 0, 0, 0]
            );
        }
    }

    #[test]
    fn elapsed_ms_is_real_time_since_last_send_capped() {
        let mut r = rig();
        let e = |now: u32, last: u32, nominal: u32| {
            r.pro.elapsed_us(Us32::new(now), Us32::new(last), nominal)
        };
        // times in microseconds
        assert_eq!(e(5_000_000, 0, ms(66)), ms(66)); // nothing sent yet: nominal
        assert_eq!(e(5_015_000, 5_000_000, ms(66)), ms(15));
        assert_eq!(e(5_060_000, 5_015_000, ms(15)), ms(45)); // after the 45 ms back-off
        assert_eq!(e(5_400_000, 5_000_000, ms(15)), ms(IMU_ELAPSED_MAX_MS)); // 250 ms sniff pause: capped
        assert_eq!(e(1000, 0xFFFF_FFF6, ms(15)), 1010); // 32-bit clock wrapped
        assert_eq!(e(5_000_000, 5_010_000, ms(15)), ms(15)); // clock behind: nominal
        assert_eq!(e(1_008_000, 1_000_000, ms(15)), 8000); // 8 ms: not rounded to ms

        // a 250 ms pause no longer loses motion: gyro x100/15 instead of x1
        r.pro.imu_enabled = true;
        fill_distinct_imu(&mut r.input);
        let el = r
            .pro
            .elapsed_us(Us32::new(5_400_000), Us32::new(5_000_000), ms(15));
        let out = full(&r, el, GYRO_OVER);
        let newest = expected_source(0) as i32;
        assert_eq!(
            get_i16(&out[12 + 6..]),
            ((100 * newest + 1) * 100 / 15) as i16
        );
    }

    // ---- gyro scaling modes (CONFIG key 0x03) ----

    fn gyro_y_slot0(r: &Rig, elapsed_us: u32, mode: u8) -> i16 {
        let out = full(r, elapsed_us, mode);
        get_i16(&out[12 + 8..]) // newest sample's gyro Y when sorted newest first
    }

    fn gyro_y_all(r: &mut Rig, v: i16) {
        r.input.imu = [0; 36];
        for i in 0..3 {
            put_i16(&mut r.input.imu[i * 12 + 8..], v);
        }
    }

    #[test]
    fn gyro_mode0_never_scales() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        gyro_y_all(&mut r, 1500);
        assert_eq!(gyro_y_slot0(&r, ms(8), GYRO_NONE), 1500);
        assert_eq!(gyro_y_slot0(&r, ms(15), GYRO_NONE), 1500);
        assert_eq!(gyro_y_slot0(&r, ms(45), GYRO_NONE), 1500);
        assert_eq!(gyro_y_slot0(&r, ms(100), GYRO_NONE), 1500);
    }

    #[test]
    fn gyro_mode1_scales_up_only_above_15ms() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        gyro_y_all(&mut r, 1500);
        assert_eq!(gyro_y_slot0(&r, ms(1), GYRO_OVER), 1500);
        assert_eq!(gyro_y_slot0(&r, ms(8), GYRO_OVER), 1500);
        assert_eq!(gyro_y_slot0(&r, ms(15), GYRO_OVER), 1500); // exactly 15: not above
        assert_eq!(
            gyro_y_slot0(&r, 15001, GYRO_OVER),
            (1500 * 15001 / 15000) as i16
        ); // 15.001 ms: rounds to 1500
        assert_eq!(gyro_y_slot0(&r, ms(30), GYRO_OVER), 3000);
        assert_eq!(gyro_y_slot0(&r, ms(100), GYRO_OVER), 10000);
    }

    #[test]
    fn gyro_mode2_always_scales_both_ways() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        gyro_y_all(&mut r, 1500);
        assert_eq!(gyro_y_slot0(&r, ms(8), GYRO_ALWAYS), 800); // 1500 * 8/15
        assert_eq!(gyro_y_slot0(&r, ms(1), GYRO_ALWAYS), 100); // 1500 * 1/15
        assert_eq!(gyro_y_slot0(&r, ms(15), GYRO_ALWAYS), 1500);
        assert_eq!(gyro_y_slot0(&r, ms(30), GYRO_ALWAYS), 3000);
        assert_eq!(gyro_y_slot0(&r, ms(100), GYRO_ALWAYS), 10000);
        // sub-millisecond precision: 4.5 ms
        assert_eq!(gyro_y_slot0(&r, 4500, GYRO_ALWAYS), 450); // 1500 * 4500/15000
                                                              // negative values scale symmetrically, rounded to nearest
        gyro_y_all(&mut r, -1501);
        assert_eq!(gyro_y_slot0(&r, ms(8), GYRO_ALWAYS), -801); // -1501*8/15 = -800.53
    }

    #[test]
    fn gyro_modes_never_touch_accel_and_neutral_stays_neutral() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        fill_distinct_imu(&mut r.input);
        let before = r.input.imu;
        for mode in GYRO_NONE..=GYRO_ALWAYS {
            let out = full(&r, ms(8), mode);
            for slot in 0..3 {
                let src = expected_source(slot) * 12;
                assert_eq!(
                    out[12 + slot * 12..18 + slot * 12],
                    r.input.imu[src..src + 6]
                ); // accel
            }
        }
        assert_eq!(before, r.input.imu);

        r.input = ProInput::neutral(); // gyro 0 times anything is 0
        let out = full(&r, ms(8), GYRO_ALWAYS);
        for slot in 0..3 {
            assert_eq!(out[12 + slot * 12..24 + slot * 12], r.input.imu[0..12]);
        }
    }

    #[test]
    fn gyro_saturates_in_always_mode() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        r.input.imu = [0; 36];
        for i in 0..3 {
            put_i16(&mut r.input.imu[i * 12 + 6..], 30000);
            put_i16(&mut r.input.imu[i * 12 + 8..], -30000);
        }
        let out = full(&r, ms(100), GYRO_ALWAYS);
        assert_eq!(get_i16(&out[12 + 6..]), 32767);
        assert_eq!(get_i16(&out[12 + 8..]), -32768);
    }

    #[test]
    fn full_report_layout() {
        let mut r = rig();
        r.pro.imu_enabled = true;
        r.input.buttons = [0x08, 0x02, 0x80]; // A, Plus, ZL
        r.input.lstick = [1, 2, 3];
        r.input.rstick = [4, 5, 6];
        for (i, v) in r.input.imu.iter_mut().enumerate() {
            *v = 0xA0 + i as u8;
        }
        let mut out = [0u8; REPORT_LEN];
        r.pro
            .build_full(&r.input, 0x77, ms(IMU_REPORT_MS), GYRO_ALWAYS, &mut out);
        assert_eq!(out[0], 0x77);
        assert_eq!(out[1], BATTERY_BYTE);
        assert_eq!(out[2..5], r.input.buttons);
        assert_eq!(out[5..8], r.input.lstick);
        assert_eq!(out[8..11], r.input.rstick);
        assert_eq!(out[11], VIBRATOR);
        // IMU samples keep their bytes; only their order depends on PROCON_IMU_NEWEST_FIRST.
        for slot in 0..3 {
            let src = if NEWEST_FIRST { 2 - slot } else { slot };
            assert_eq!(
                out[12 + slot * 12..24 + slot * 12],
                r.input.imu[src * 12..src * 12 + 12]
            );
        }
    }

    #[test]
    fn full_report_zero_imu_until_enabled() {
        let mut r = rig();
        let out = full(&r, ms(IMU_REPORT_MS), GYRO_ALWAYS);
        assert!(out[12..].iter().all(|&b| b == 0));
        r.send_sub(0x40, &[1], 0);
        let out = full(&r, ms(IMU_REPORT_MS), GYRO_ALWAYS);
        // neutral input: three identical samples, so the order does not matter here
        assert_eq!(out[12..], r.input.imu);
    }

    // ---- subcommand replies ----

    #[test]
    fn device_info() {
        let mut r = rig();
        r.send_sub(0x02, &[], 0);
        assert!(r.res.has_reply);
        assert_eq!(r.res.reply_id, 0x21);
        let x = &r.res.reply;
        assert_eq!(x[0], 0x42); // timer
        assert_eq!(x[12], 0x82); // ack with data
        assert_eq!(x[13], 0x02); // echoed subcommand
        assert_eq!(x[14], 0x03); // firmware 3.72
        assert_eq!(x[15], 0x48);
        assert_eq!(x[16], 0x03); // Pro Controller
        assert_eq!(x[17], 0x02);
        assert_eq!(x[18..24], MAC); // our BD address
        assert_eq!(x[24], 0x01);
        assert_eq!(x[25], 0x01); // colors from SPI
    }

    #[test]
    fn reply_carries_current_input() {
        let mut r = rig();
        r.input.buttons[0] = 0x04;
        r.input.lstick[1] = 0x08;
        r.send_sub(0x08, &[], 0);
        assert_eq!(r.res.reply[2], 0x04);
        assert_eq!(r.res.reply[6], 0x08);
        assert_eq!(r.res.reply[12], 0x80);
        assert_eq!(r.res.reply[13], 0x08);
    }

    #[test]
    fn shipment_and_other_plain_acks() {
        let mut r = rig();
        for sub in [0x08, 0x07, 0x20, 0x22, 0x38, 0x41] {
            r.send_sub(sub, &[], 0);
            assert!(r.res.has_reply);
            assert_eq!(r.res.reply[12], 0x80);
            assert_eq!(r.res.reply[13], sub);
        }
    }

    #[test]
    fn unknown_subcommand_gets_generic_ack() {
        let mut r = rig();
        r.send_sub(0x7E, &[], 0);
        assert!(r.res.has_reply);
        assert_eq!(r.res.reply[12], 0x80);
        assert_eq!(r.res.reply[13], 0x7E);
        assert_eq!(r.res.reply[14], 0x03);
    }

    #[test]
    fn trigger_times() {
        let mut r = rig();
        r.send_sub(0x04, &[], 0);
        assert_eq!(r.res.reply[12], 0x83);
        assert_eq!(r.res.reply[13], 0x04);
    }

    #[test]
    fn nfc_ir_config_and_state() {
        let mut r = rig();
        r.send_sub(0x21, &[], 0);
        assert_eq!(r.res.reply[12], 0xA0);
        assert_eq!(r.res.reply[13], 0x21);
        assert_eq!(r.res.reply[14], 0x01);
        assert_eq!(r.res.reply[47], 0xC8);
        r.send_sub(0x22, &[0], 0);
        assert_eq!(r.res.reply[12], 0x80);
    }

    #[test]
    fn spi_read_reply_format() {
        // Read 0x13 bytes at 0x6050: echoes address and size, then data.
        let mut r = rig();
        let args = [0x50, 0x60, 0x00, 0x00, 0x0D];
        r.send_sub(0x10, &args, 0);
        let x = &r.res.reply;
        assert_eq!(x[12], 0x90);
        assert_eq!(x[13], 0x10);
        assert_eq!(x[14..19], args);
        assert_eq!(x[19..22], BODY_RGB);
        assert_eq!(x[22..25], BUTTONS_RGB);
    }

    #[test]
    fn spi_read_size_is_clamped() {
        let mut r = rig();
        r.send_sub(0x10, &[0x00, 0x60, 0x00, 0x00, 0xFF], 0);
        assert_eq!(r.res.reply[18], SPI_READ_MAX);
    }

    #[test]
    fn spi_read_truncated_args_get_generic_ack() {
        let mut r = rig();
        r.send_sub(0x10, &[0x00, 0x60], 0);
        assert_eq!(r.res.reply[12], 0x80);
    }

    #[test]
    fn spi_write_is_refused() {
        let mut r = rig();
        r.send_sub(0x11, &[0x00, 0x80, 0x00, 0x00, 0x01, 0xAA], 0);
        assert_eq!(r.res.reply[12], 0x80);
        assert_eq!(r.res.reply[14], 0x01); // write protected
    }

    // ---- state set by subcommands ----

    #[test]
    fn input_mode_and_streaming_ready() {
        let mut r = rig();
        assert!(!r.pro.streaming_ready(Ms32::new(10000)));
        r.send_sub(0x03, &[0x30], 1000);
        assert_eq!(r.res.reply[13], 0x03);
        assert_eq!(r.pro.mode, 0x30);
        assert!(!r.pro.streaming_ready(Ms32::new(1100)));

        r.send_sub(0x30, &[0], 1200); // the Switch first sets all lights off
        assert!(!r.pro.streaming_ready(Ms32::new(1300)));
        assert!(!r.res.lights_changed);

        r.send_sub(0x30, &[0x01], 1400);
        assert!(r.res.lights_changed);
        assert_eq!(r.pro.player_lights, 0x01);
        assert!(r.pro.streaming_ready(Ms32::new(1500)));
    }

    #[test]
    fn streaming_ready_fallback_timeout() {
        let mut r = rig();
        r.send_sub(0x03, &[0x30], 5000);
        assert!(!r
            .pro
            .streaming_ready(Ms32::new(5000 + HANDSHAKE_MAX_MS - 1)));
        assert!(r.pro.streaming_ready(Ms32::new(5000 + HANDSHAKE_MAX_MS)));
    }

    #[test]
    fn other_input_modes_do_not_start_streaming() {
        let mut r = rig();
        r.send_sub(0x03, &[0x3F], 0);
        r.send_sub(0x30, &[0x01], 0);
        assert!(!r.pro.streaming_ready(Ms32::new(100000)));
    }

    #[test]
    fn player_lights_roundtrip() {
        let mut r = rig();
        r.send_sub(0x30, &[0x0F], 0);
        assert_eq!(r.pro.player_lights, 0x0F);
        r.send_sub(0x31, &[], 0);
        assert_eq!(r.res.reply[12], 0xB0);
        assert_eq!(r.res.reply[14], 0x0F);
        assert!(!r.res.lights_changed);
    }

    #[test]
    fn vibration_and_imu_flags() {
        let mut r = rig();
        r.send_sub(0x48, &[1], 0);
        assert!(r.pro.vibration_enabled);
        r.send_sub(0x40, &[1], 0);
        assert!(r.pro.imu_enabled);
        r.send_sub(0x40, &[0], 0);
        assert!(!r.pro.imu_enabled);
    }

    #[test]
    fn hci_disconnect_request() {
        let mut r = rig();
        r.send_sub(0x06, &[0x00], 0);
        assert!(r.res.request_disconnect);
        r.send_sub(0x06, &[0x01], 0);
        assert!(!r.res.request_disconnect);
    }

    #[test]
    fn bluetooth_pairing_subcommand() {
        let mut r = rig();
        r.send_sub(0x01, &[0x01, 0x16, 0x30, 0xAA, 0x82, 0xBB, 0x98], 0);
        assert_eq!(r.res.reply[12], 0x81);
        assert_eq!(r.res.reply[14], 0x01);
        // our MAC, little endian
        assert_eq!(r.res.reply[15], 0x56);
        assert_eq!(r.res.reply[20], 0x7C);
    }

    // ---- rumble ----

    #[test]
    fn rumble_reported_on_change_only() {
        let mut r = rig();
        let mut buf = output01(0x00, &[]);
        buf.truncate(10);
        let call = |r: &mut Rig, buf: &[u8]| {
            r.res = r.pro.handle_output(0x01, buf, &r.input, 0, Ms32::ZERO);
        };
        call(&mut r, &buf);
        assert!(r.res.rumble_changed); // first sight always goes out
        assert_eq!(r.res.rumble, buf[1..9]);

        call(&mut r, &buf);
        assert!(!r.res.rumble_changed);

        buf[3] ^= 0x10;
        call(&mut r, &buf);
        assert!(r.res.rumble_changed);

        r.pro.session_reset(); // a new connection reports the current rumble again
        call(&mut r, &buf);
        assert!(r.res.rumble_changed);
    }

    #[test]
    fn rumble_only_report_0x10() {
        let mut r = rig();
        let buf = [0x03, 0x80, 0x00, 0x40, 0x40, 0x80, 0x00, 0x40, 0x40];
        r.res = r.pro.handle_output(0x10, &buf, &r.input, 0, Ms32::ZERO);
        assert!(r.res.rumble_changed);
        assert!(!r.res.has_reply);
        assert_eq!(r.res.rumble, buf[1..9]);
    }

    #[test]
    fn short_or_foreign_reports_are_ignored() {
        let mut r = rig();
        let buf = [0u8; 8];
        r.res = r.pro.handle_output(0x01, &buf, &r.input, 0, Ms32::ZERO);
        assert!(!r.res.has_reply);
        assert!(!r.res.rumble_changed);
        let big = [0u8; 20];
        r.res = r.pro.handle_output(0x11, &big, &r.input, 0, Ms32::ZERO);
        assert!(!r.res.has_reply);
        assert_eq!(r.res.subcommand, None); // C: -1
                                            // output 0x01 with rumble but no subcommand byte: rumble only
        r.res = r
            .pro
            .handle_output(0x01, &big[..9], &r.input, 0, Ms32::ZERO);
        assert!(!r.res.has_reply);
    }

    // ---- new in the port ----

    #[test]
    fn input_payload_round_trips() {
        let mut p = [0u8; 45];
        for (i, b) in p.iter_mut().enumerate() {
            *b = i as u8 ^ 0x5A;
        }
        let input = ProInput::from_payload(&p);
        assert_eq!(input.buttons, [p[0], p[1], p[2]]);
        assert_eq!(input.lstick, [p[3], p[4], p[5]]);
        assert_eq!(input.rstick, [p[6], p[7], p[8]]);
        assert_eq!(input.imu[..], p[9..]);
        assert_eq!(input.to_payload(), p);
        assert_eq!(ProInput::default(), ProInput::neutral());
    }

    #[test]
    fn a_build_with_oldest_first_and_another_battery_byte() {
        let t = Tunables {
            imu_newest_first: 0,
            battery_byte: 0x80,
            ..Tunables::DEFAULT
        };
        let mut pro = Pro::new(MAC, &t);
        pro.imu_enabled = true;
        let mut input = ProInput::neutral();
        fill_distinct_imu(&mut input);
        let mut out = [0u8; REPORT_LEN];
        pro.build_full(&input, 0, ms(15), GYRO_NONE, &mut out);
        assert_eq!(out[1], 0x80);
        assert_eq!(out[12..48], input.imu); // as sent
        assert_eq!(pro.cfg().imu_report_ms, 15);
        assert!(!pro.cfg().imu_newest_first);
    }

    #[test]
    fn subcommand_replies_that_the_unity_suite_does_not_cover() {
        let mut r = rig();
        r.send_sub(0x01, &[0x02], 0); // LTK: xor 0xAA, we hold none
        assert_eq!(r.res.reply[12..16], [0x81, 0x01, 0x02, 0xAA]);
        assert!(r.res.reply[15..31].iter().all(|&b| b == 0xAA));
        r.send_sub(0x01, &[0x03], 0);
        assert_eq!(r.res.reply[12..15], [0x80, 0x01, 0x03]);
        r.send_sub(0x01, &[0x09], 0); // unknown argument: generic ack
        assert_eq!(r.res.reply[12..15], [0x80, 0x01, 0x03]);
        r.send_sub(0x01, &[], 0);
        assert_eq!(r.res.reply[12..15], [0x80, 0x01, 0x03]);
        r.send_sub(0x24, &[], 0);
        assert_eq!(r.res.reply[12..15], [0x80, 0x24, 0x00]);
        r.send_sub(0x29, &[], 0);
        assert_eq!(r.res.reply[12], 0xA8);
        r.send_sub(0x2B, &[], 0);
        assert_eq!(r.res.reply[12], 0xA9);
        r.send_sub(0x43, &[0x10, 0xFF], 0); // IMU register read: count capped at 0x20
        assert_eq!(r.res.reply[12..16], [0xC0, 0x43, 0x10, 0x20]);
        r.send_sub(0x43, &[0x10], 0);
        assert_eq!(r.res.reply[14..16], [0x10, 0x00]);
        r.send_sub(0x50, &[], 0);
        assert_eq!(r.res.reply[12..16], [0xD0, 0x50, 0x40, 0x06]);
        r.send_sub(0x52, &[], 0);
        assert_eq!(r.res.reply[12..15], [0xD1, 0x52, 0x14]);
        r.send_sub(0x12, &[], 0);
        assert_eq!(r.res.reply[12..15], [0x80, 0x12, 0x01]);
        assert_eq!(r.res.subcommand, Some(0x12));
        // no argument bytes: subcommand 0x06 does not request a disconnect
        r.send_sub(0x06, &[], 0);
        assert!(!r.res.request_disconnect);
    }

    #[test]
    fn a_session_reset_forgets_what_the_switch_set() {
        let mut r = rig();
        r.send_sub(0x03, &[0x30], 10);
        r.send_sub(0x30, &[0x01], 10);
        r.send_sub(0x40, &[1], 10);
        r.send_sub(0x48, &[1], 10);
        r.pro.session_reset();
        assert_eq!((r.pro.mode, r.pro.player_lights), (0, 0));
        assert!(!r.pro.lights_set && !r.pro.imu_enabled && !r.pro.vibration_enabled);
        assert!(!r.pro.rumble_valid);
        assert_eq!(r.pro.mode_set_ms, Ms32::ZERO);
        // the SPI image and the BD address are not session state
        assert_eq!(r.pro.bd_addr, MAC);
        assert_eq!(r.pro.spi().clone(), SpiImage::new(&MAC, true));
    }
}
