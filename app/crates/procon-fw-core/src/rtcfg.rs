//! Run-time settings of PROTOCOL.md 0x13 CONFIG: defaults, ranges, validation. Port of
//! the C firmware's `rt_config.c`. Storage (atomics, NVS) is in [`crate::settings`].

use procon_protocol::{CFG_GAP, CFG_GYRO, CFG_MODE, CFG_RESET, CFG_SNIFF};

use crate::tunables::Tunables;

pub const MIN_GAP_MIN: u16 = 1;
pub const MIN_GAP_MAX: u16 = 100;
pub const SEND_MODE_MAX: u16 = 1;
pub const GYRO_MODE_MAX: u16 = 2;
pub const ALLOW_SNIFF_MAX: u16 = 2;

/// Key 0x04, 0: always active. Sniff is refused once streaming runs (firmware 0.5.0 and older default).
pub const SNIFF_ACTIVE: u32 = 0;
/// Key 0x04, 1: allow the sniff the Switch asks for.
pub const SNIFF_ALLOW: u32 = 1;
/// Key 0x04, 2: auto, the default since 0.5.1. See `bridge::sniff`.
pub const SNIFF_AUTO: u32 = 2;

/// Number of stored keys (0x01..0x04).
pub const KEY_COUNT: usize = 4;
/// The stored keys in the order of the saved mask and of [`NVS_KEYS`].
pub const KEY_IDS: [u8; KEY_COUNT] = [CFG_GAP, CFG_MODE, CFG_GYRO, CFG_SNIFF];
/// NVS key (namespace `procon`) of each stored CONFIG key, same order as [`KEY_IDS`].
pub const NVS_KEYS: [&str; KEY_COUNT] = ["c_gap", "c_mode", "c_gyro", "c_sniff"];

/// The four settings, each in the range of its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtCfg {
    pub min_gap_ms: u16,
    /// 0 fixed cadence, 1 on arrival.
    pub send_mode: u8,
    /// 0 none, 1 only above 15 ms, 2 always.
    pub gyro_mode: u8,
    /// 0 always active, 1 allow sniff, 2 auto.
    pub allow_sniff: u8,
}

/// What [`RtCfg::apply`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtCfgResult {
    /// Unknown key or value out of range: nothing changed.
    Rejected,
    /// One key changed.
    Set,
    /// Every key is back at its default.
    Reset,
}

impl RtCfg {
    /// The `config.h` defaults.
    pub const DEFAULT: Self = Self::from_tunables(&Tunables::DEFAULT);

    /// The defaults of a build (`Tunables::cfg_*`).
    pub const fn from_tunables(t: &Tunables) -> Self {
        Self {
            min_gap_ms: t.cfg_min_gap_ms as u16,
            send_mode: t.cfg_send_mode as u8,
            gyro_mode: t.cfg_gyro_mode as u8,
            allow_sniff: t.cfg_allow_sniff as u8,
        }
    }

    /// `value` is in the range of `key` (keys 0x01..0x04). `0xFF` is a command, not a stored key.
    pub const fn valid(key: u8, value: u16) -> bool {
        match key {
            CFG_GAP => value >= MIN_GAP_MIN && value <= MIN_GAP_MAX,
            CFG_MODE => value <= SEND_MODE_MAX,
            CFG_GYRO => value <= GYRO_MODE_MAX,
            CFG_SNIFF => value <= ALLOW_SNIFF_MAX,
            _ => false,
        }
    }

    /// Apply one CONFIG frame. On [`RtCfgResult::Rejected`] `self` is untouched. Key `0xFF` ignores
    /// `value` and restores `defaults`.
    pub fn apply(&mut self, key: u8, value: u16, defaults: &RtCfg) -> RtCfgResult {
        if key == CFG_RESET {
            *self = *defaults;
            return RtCfgResult::Reset;
        }
        if !Self::valid(key, value) {
            return RtCfgResult::Rejected;
        }
        match key {
            CFG_GAP => self.min_gap_ms = value,
            CFG_MODE => self.send_mode = value as u8,
            CFG_GYRO => self.gyro_mode = value as u8,
            CFG_SNIFF => self.allow_sniff = value as u8,
            _ => {}
        }
        RtCfgResult::Set
    }

    /// The value of one key (0x01..0x04); `None` for any other key.
    pub const fn get(&self, key: u8) -> Option<u16> {
        match key {
            CFG_GAP => Some(self.min_gap_ms),
            CFG_MODE => Some(self.send_mode as u16),
            CFG_GYRO => Some(self.gyro_mode as u16),
            CFG_SNIFF => Some(self.allow_sniff as u16),
            _ => None,
        }
    }

    /// Replace every field that is out of range by its default (values loaded from NVS).
    pub fn sanitize(&mut self, defaults: &RtCfg) {
        if !Self::valid(CFG_GAP, self.min_gap_ms) {
            self.min_gap_ms = defaults.min_gap_ms;
        }
        if !Self::valid(CFG_MODE, u16::from(self.send_mode)) {
            self.send_mode = defaults.send_mode;
        }
        if !Self::valid(CFG_GYRO, u16::from(self.gyro_mode)) {
            self.gyro_mode = defaults.gyro_mode;
        }
        if !Self::valid(CFG_SNIFF, u16::from(self.allow_sniff)) {
            self.allow_sniff = defaults.allow_sniff;
        }
    }
}

impl Default for RtCfg {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    //! The 9 cases of the C firmware's `test_rt_config.c`, same names without the
    //! `test_` prefix, same inputs, same asserted values.

    use super::*;

    const D: RtCfg = RtCfg::DEFAULT;

    #[test]
    fn defaults_come_from_config_h() {
        let c = RtCfg::DEFAULT;
        let t = Tunables::DEFAULT;
        assert_eq!(u32::from(c.min_gap_ms), t.cfg_min_gap_ms);
        assert_eq!(u32::from(c.send_mode), t.cfg_send_mode);
        assert_eq!(u32::from(c.gyro_mode), t.cfg_gyro_mode);
        assert_eq!(u32::from(c.allow_sniff), t.cfg_allow_sniff);
        // the documented defaults (PROTOCOL.md / the brief)
        assert_eq!(c.min_gap_ms, 6);
        assert_eq!(c.send_mode, 1);
        assert_eq!(c.gyro_mode, 2);
        assert_eq!(c.allow_sniff, 2, "auto since 0.5.1");
        // and every default is itself in range
        assert!(RtCfg::valid(CFG_GAP, c.min_gap_ms));
        assert!(RtCfg::valid(CFG_MODE, u16::from(c.send_mode)));
        assert!(RtCfg::valid(CFG_GYRO, u16::from(c.gyro_mode)));
        assert!(RtCfg::valid(CFG_SNIFF, u16::from(c.allow_sniff)));
    }

    #[test]
    fn min_gap_range_is_1_to_100() {
        assert!(!RtCfg::valid(CFG_GAP, 0));
        assert!(RtCfg::valid(CFG_GAP, 1));
        assert!(RtCfg::valid(CFG_GAP, 8));
        assert!(RtCfg::valid(CFG_GAP, 100));
        assert!(!RtCfg::valid(CFG_GAP, 101));
        assert!(!RtCfg::valid(CFG_GAP, 0xFFFF));
    }

    #[test]
    fn enum_keys_ranges() {
        assert!(RtCfg::valid(CFG_MODE, 0));
        assert!(RtCfg::valid(CFG_MODE, 1));
        assert!(!RtCfg::valid(CFG_MODE, 2));

        assert!(RtCfg::valid(CFG_GYRO, 0));
        assert!(RtCfg::valid(CFG_GYRO, 1));
        assert!(RtCfg::valid(CFG_GYRO, 2));
        assert!(!RtCfg::valid(CFG_GYRO, 3));
        assert!(!RtCfg::valid(CFG_GYRO, 256)); // low byte would be 0: the u16 must be checked whole

        assert!(RtCfg::valid(CFG_SNIFF, 0));
        assert!(RtCfg::valid(CFG_SNIFF, 1));
        assert!(RtCfg::valid(CFG_SNIFF, 2), "auto");
        assert!(!RtCfg::valid(CFG_SNIFF, 3));
        assert!(!RtCfg::valid(CFG_SNIFF, 257));
        assert!(!RtCfg::valid(CFG_SNIFF, 0xFFFF));
    }

    #[test]
    fn unknown_keys_are_invalid() {
        assert!(!RtCfg::valid(0x00, 1));
        assert!(!RtCfg::valid(0x05, 1));
        assert!(!RtCfg::valid(0x7F, 0));
        assert!(!RtCfg::valid(0xFE, 0));
        // 0xFF is a command, not a stored key
        assert!(!RtCfg::valid(CFG_RESET, 0));
    }

    #[test]
    fn apply_sets_each_key() {
        let mut c = D;
        assert_eq!(c.apply(CFG_GAP, 12, &D), RtCfgResult::Set);
        assert_eq!(c.min_gap_ms, 12);
        assert_eq!(c.apply(CFG_MODE, 0, &D), RtCfgResult::Set);
        assert_eq!(c.send_mode, 0);
        assert_eq!(c.apply(CFG_GYRO, 1, &D), RtCfgResult::Set);
        assert_eq!(c.gyro_mode, 1);
        assert_eq!(c.apply(CFG_SNIFF, 0, &D), RtCfgResult::Set);
        assert_eq!(c.allow_sniff, 0);
        // the other keys stayed put while each one changed
        assert_eq!(c.min_gap_ms, 12);
    }

    #[test]
    fn apply_rejects_out_of_range_and_leaves_everything() {
        let mut c = D;
        let before = c;
        assert_eq!(c.apply(CFG_GAP, 0, &D), RtCfgResult::Rejected);
        assert_eq!(c.apply(CFG_GAP, 101, &D), RtCfgResult::Rejected);
        assert_eq!(c.apply(CFG_MODE, 2, &D), RtCfgResult::Rejected);
        assert_eq!(c.apply(CFG_GYRO, 3, &D), RtCfgResult::Rejected);
        assert_eq!(c.apply(CFG_SNIFF, 3, &D), RtCfgResult::Rejected);
        assert_eq!(c.apply(CFG_SNIFF, 256, &D), RtCfgResult::Rejected);
        assert_eq!(c.apply(0x42, 1, &D), RtCfgResult::Rejected);
        assert_eq!(c, before);
    }

    #[test]
    fn reset_restores_every_default_and_ignores_value() {
        let mut c = D;
        c.apply(CFG_GAP, 40, &D);
        c.apply(CFG_MODE, 0, &D);
        c.apply(CFG_GYRO, 0, &D);
        c.apply(CFG_SNIFF, 0, &D);
        assert_eq!(c.allow_sniff, 0);
        assert_eq!(c.apply(CFG_RESET, 0xBEEF, &D), RtCfgResult::Reset);
        assert_eq!(c, RtCfg::DEFAULT);
    }

    #[test]
    fn get_reads_back_each_key() {
        let mut c = D;
        c.apply(CFG_GAP, 33, &D);
        assert_eq!(c.get(CFG_GAP), Some(33));
        assert_eq!(c.get(CFG_MODE), Some(1));
        assert_eq!(c.get(CFG_GYRO), Some(2));
        assert_eq!(c.get(CFG_SNIFF), Some(2));
        assert_eq!(c.get(CFG_RESET), None);
        assert_eq!(c.get(0x09), None);
    }

    #[test]
    fn sanitize_replaces_only_the_bad_fields() {
        let mut c = D;
        c.min_gap_ms = 500;
        c.send_mode = 0;
        c.gyro_mode = 9;
        c.allow_sniff = 0;
        c.sanitize(&D);
        assert_eq!(u32::from(c.min_gap_ms), Tunables::DEFAULT.cfg_min_gap_ms);
        assert_eq!(c.send_mode, 0); // valid: kept
        assert_eq!(u32::from(c.gyro_mode), Tunables::DEFAULT.cfg_gyro_mode);
        assert_eq!(c.allow_sniff, 0, "0, 1 and 2 are all valid: kept");

        c.min_gap_ms = 0;
        c.send_mode = 7;
        c.allow_sniff = 3;
        c.sanitize(&D);
        assert_eq!(u32::from(c.min_gap_ms), Tunables::DEFAULT.cfg_min_gap_ms);
        assert_eq!(u32::from(c.send_mode), Tunables::DEFAULT.cfg_send_mode);
        assert_eq!(u32::from(c.allow_sniff), Tunables::DEFAULT.cfg_allow_sniff);
    }

    #[test]
    fn a_build_with_other_defaults_resets_to_them() {
        let t = Tunables {
            cfg_min_gap_ms: 30,
            cfg_gyro_mode: 0,
            ..Tunables::DEFAULT
        };
        let defaults = RtCfg::from_tunables(&t);
        assert_eq!((defaults.min_gap_ms, defaults.gyro_mode), (30, 0));
        let mut c = D;
        assert_eq!(c.apply(CFG_RESET, 0, &defaults), RtCfgResult::Reset);
        assert_eq!(c, defaults);
    }

    #[test]
    fn the_nvs_tables_follow_the_key_table() {
        assert_eq!(KEY_IDS, [0x01, 0x02, 0x03, 0x04]);
        assert_eq!(NVS_KEYS, ["c_gap", "c_mode", "c_gyro", "c_sniff"]);
        for key in KEY_IDS {
            assert!(procon_protocol::key_by_id(key).is_some());
        }
    }
}
