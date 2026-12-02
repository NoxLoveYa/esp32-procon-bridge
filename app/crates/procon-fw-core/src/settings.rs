//! The live settings and their persistence policy (docs/V2-DESIGN.md F79). Port of
//! the C firmware's `settings.c`; the ranges are [`crate::rtcfg`].
//!
//! - The four values are atomics, so the send task reads them without a lock while the UART task
//!   changes them (`Relaxed`, as C).
//! - Only keys that were set explicitly are stored (the *saved mask*): a key never set follows the
//!   default of the running build, so a new firmware default reaches a controller that never changed
//!   it. A reset clears the mask, which erases the keys.
//! - A stored value that is out of range is ignored at load.
//! - Writing NVS is the manager task's job: [`Settings::apply`] only marks the settings *dirty*.
//!
//! No NVS here: the platform passes closures ([`Settings::load`], [`Settings::persist_ops`]) and keeps
//! the namespace (`procon`) and the handles.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::rtcfg::{RtCfg, RtCfgResult, KEY_COUNT, KEY_IDS, NVS_KEYS};

/// One NVS operation of [`Settings::persist_ops`], in order. The platform ends with a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistOp {
    /// `nvs_set_u16(key, value)`.
    Set { key: &'static str, value: u16 },
    /// `nvs_erase_key(key)`; a key that is not found is fine.
    Erase { key: &'static str },
}

/// The settings of a running firmware. `const`-constructible, so it can be a `static`.
pub struct Settings {
    defaults: RtCfg,
    min_gap: AtomicU32,
    send_mode: AtomicU32,
    gyro_mode: AtomicU32,
    allow_sniff: AtomicU32,
    /// Bit i: key `KEY_IDS[i]` was set explicitly and lives in NVS.
    saved_mask: AtomicU32,
    dirty: AtomicBool,
}

impl Settings {
    pub const fn new(defaults: RtCfg) -> Self {
        Self {
            defaults,
            min_gap: AtomicU32::new(defaults.min_gap_ms as u32),
            send_mode: AtomicU32::new(defaults.send_mode as u32),
            gyro_mode: AtomicU32::new(defaults.gyro_mode as u32),
            allow_sniff: AtomicU32::new(defaults.allow_sniff as u32),
            saved_mask: AtomicU32::new(0),
            dirty: AtomicBool::new(false),
        }
    }

    /// The defaults of this build (what key `0xFF` restores).
    pub const fn defaults(&self) -> RtCfg {
        self.defaults
    }

    pub fn min_gap_ms(&self) -> u32 {
        self.min_gap.load(Ordering::Relaxed)
    }

    pub fn send_mode(&self) -> u32 {
        self.send_mode.load(Ordering::Relaxed)
    }

    pub fn gyro_mode(&self) -> u32 {
        self.gyro_mode.load(Ordering::Relaxed)
    }

    pub fn allow_sniff(&self) -> u32 {
        self.allow_sniff.load(Ordering::Relaxed)
    }

    /// The four values now.
    pub fn get(&self) -> RtCfg {
        RtCfg {
            min_gap_ms: self.min_gap_ms() as u16,
            send_mode: self.send_mode() as u8,
            gyro_mode: self.gyro_mode() as u8,
            allow_sniff: self.allow_sniff() as u8,
        }
    }

    /// Bit i set: key `KEY_IDS[i]` was set explicitly.
    pub fn saved_mask(&self) -> u32 {
        self.saved_mask.load(Ordering::SeqCst)
    }

    fn store(&self, c: &RtCfg) {
        self.min_gap
            .store(u32::from(c.min_gap_ms), Ordering::Relaxed);
        self.send_mode
            .store(u32::from(c.send_mode), Ordering::Relaxed);
        self.gyro_mode
            .store(u32::from(c.gyro_mode), Ordering::Relaxed);
        self.allow_sniff
            .store(u32::from(c.allow_sniff), Ordering::Relaxed);
    }

    /// Load the stored settings at boot, before the link starts. `read(key, nvs_key)` returns the
    /// u16 stored under `nvs_key` (or `None` when it is absent, or the namespace cannot be opened).
    /// A value out of range is ignored (the default stays and the key is not marked saved).
    pub fn load(&self, mut read: impl FnMut(u8, &'static str) -> Option<u16>) {
        let mut c = self.defaults;
        let mut mask = 0u32;
        for (i, (&key, &nvs_key)) in KEY_IDS.iter().zip(NVS_KEYS.iter()).enumerate() {
            let Some(v) = read(key, nvs_key) else {
                continue; // absent
            };
            if !RtCfg::valid(key, v) {
                continue; // out of range: keep the default
            }
            c.apply(key, v, &self.defaults);
            mask |= 1u32 << i;
        }
        self.store(&c);
        self.saved_mask.store(mask, Ordering::SeqCst);
    }

    /// Apply one CONFIG frame (UART task). A rejected frame changes nothing. Otherwise the new
    /// values are live at once and the settings are dirty until the manager task persists them.
    pub fn apply(&self, key: u8, value: u16) -> RtCfgResult {
        let mut c = self.get();
        let r = c.apply(key, value, &self.defaults);
        if r == RtCfgResult::Rejected {
            return r;
        }
        self.store(&c);
        if r == RtCfgResult::Reset {
            self.saved_mask.store(0, Ordering::SeqCst);
        } else {
            for (i, &id) in KEY_IDS.iter().enumerate() {
                if id == key {
                    self.saved_mask.fetch_or(1u32 << i, Ordering::SeqCst);
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        r
    }

    /// `true` when the settings changed since the last call (and clears the flag). The manager task
    /// calls it every pass; on `true` it opens NVS and runs [`persist_ops`](Self::persist_ops).
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::SeqCst)
    }

    /// The NVS writes that make NVS match the settings: every saved key is set to its value, every
    /// other key is erased (so a reset removes them). The caller commits afterwards.
    pub fn persist_ops(&self, mut op: impl FnMut(PersistOp)) {
        let c = self.get();
        let mask = self.saved_mask();
        for (i, (&key, &nvs_key)) in KEY_IDS.iter().zip(NVS_KEYS.iter()).enumerate() {
            if mask & (1u32 << i) != 0 {
                let value = c.get(key).unwrap_or(0);
                op(PersistOp::Set {
                    key: nvs_key,
                    value,
                });
            } else {
                op(PersistOp::Erase { key: nvs_key });
            }
        }
    }

    /// Number of stored keys.
    pub const KEYS: usize = KEY_COUNT;
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use procon_protocol::{CFG_GAP, CFG_GYRO, CFG_MODE, CFG_RESET, CFG_SNIFF};

    fn settings() -> Settings {
        Settings::new(RtCfg::DEFAULT)
    }

    fn ops(s: &Settings) -> Vec<PersistOp> {
        let mut v = Vec::new();
        s.persist_ops(|o| v.push(o));
        v
    }

    #[test]
    fn starts_at_the_defaults_and_clean() {
        let s = settings();
        assert_eq!(s.get(), RtCfg::DEFAULT);
        assert_eq!(
            (
                s.min_gap_ms(),
                s.send_mode(),
                s.gyro_mode(),
                s.allow_sniff()
            ),
            (6, 1, 2, 2)
        );
        assert_eq!(s.saved_mask(), 0);
        assert!(!s.take_dirty());
    }

    #[test]
    fn sniff_takes_0_1_and_2_round_trips_through_nvs_and_rejects_the_rest() {
        let s = settings();
        for v in [0u16, 1, 2] {
            assert_eq!(s.apply(CFG_SNIFF, v), RtCfgResult::Set);
            assert_eq!(s.allow_sniff(), u32::from(v));
            assert!(s.take_dirty());
            // What the manager writes is what the next boot reads back.
            let mut stored = None;
            s.persist_ops(|op| {
                if let PersistOp::Set {
                    key: "c_sniff",
                    value,
                } = op
                {
                    stored = Some(value);
                }
            });
            assert_eq!(stored, Some(v));
            let boot = settings();
            boot.load(|_, nvs_key| (nvs_key == "c_sniff").then_some(v));
            assert_eq!(boot.allow_sniff(), u32::from(v), "after a reboot");
            assert_eq!(boot.saved_mask(), 0b1000);
        }
        for bad in [3u16, 4, 256, 257, 0xFFFF] {
            assert_eq!(s.apply(CFG_SNIFF, bad), RtCfgResult::Rejected, "{bad}");
            assert_eq!(s.allow_sniff(), 2, "a rejected value changes nothing");
            assert!(!s.take_dirty());
        }
        // A stored value that is out of range is ignored at load: the default (auto) stays.
        let boot = settings();
        boot.load(|_, nvs_key| (nvs_key == "c_sniff").then_some(3));
        assert_eq!(boot.allow_sniff(), 2);
        assert_eq!(boot.saved_mask(), 0);
        // A reset goes back to auto, whatever was set.
        s.apply(CFG_SNIFF, 0);
        assert_eq!(s.apply(CFG_RESET, 0), RtCfgResult::Reset);
        assert_eq!(s.allow_sniff(), 2);
    }

    #[test]
    fn apply_goes_live_marks_the_key_and_the_settings_dirty() {
        let s = settings();
        assert_eq!(s.apply(CFG_GAP, 8), RtCfgResult::Set);
        assert_eq!(s.min_gap_ms(), 8);
        assert_eq!(s.saved_mask(), 0b0001);
        assert_eq!(s.apply(CFG_SNIFF, 1), RtCfgResult::Set);
        assert_eq!(s.saved_mask(), 0b1001);
        assert!(s.take_dirty());
        assert!(!s.take_dirty(), "the flag is taken once");
    }

    #[test]
    fn a_rejected_frame_changes_nothing_and_stays_clean() {
        let s = settings();
        assert_eq!(s.apply(CFG_GAP, 0), RtCfgResult::Rejected);
        assert_eq!(s.apply(0x42, 1), RtCfgResult::Rejected);
        assert_eq!(s.get(), RtCfg::DEFAULT);
        assert_eq!(s.saved_mask(), 0);
        assert!(!s.take_dirty());
    }

    #[test]
    fn reset_restores_the_defaults_and_clears_the_mask() {
        let s = settings();
        s.apply(CFG_GAP, 40);
        s.apply(CFG_MODE, 0);
        assert!(s.take_dirty());
        assert_eq!(s.apply(CFG_RESET, 0), RtCfgResult::Reset);
        assert_eq!(s.get(), RtCfg::DEFAULT);
        assert_eq!(s.saved_mask(), 0);
        assert!(s.take_dirty());
        assert_eq!(ops(&s).len(), KEY_COUNT);
        assert!(ops(&s).iter().all(|o| matches!(o, PersistOp::Erase { .. })));
    }

    #[test]
    fn persist_sets_the_saved_keys_and_erases_the_rest() {
        let s = settings();
        s.apply(CFG_GAP, 12);
        s.apply(CFG_GYRO, 0);
        assert_eq!(
            ops(&s),
            [
                PersistOp::Set {
                    key: "c_gap",
                    value: 12
                },
                PersistOp::Erase { key: "c_mode" },
                PersistOp::Set {
                    key: "c_gyro",
                    value: 0
                },
                PersistOp::Erase { key: "c_sniff" },
            ]
        );
    }

    #[test]
    fn a_key_set_to_its_default_value_is_still_saved() {
        let s = settings();
        s.apply(CFG_GAP, 6); // the default, but explicit
        assert_eq!(s.saved_mask(), 0b0001);
        assert_eq!(
            ops(&s)[0],
            PersistOp::Set {
                key: "c_gap",
                value: 6
            }
        );
    }

    #[test]
    fn load_takes_valid_values_and_ignores_bad_or_missing_ones() {
        let s = settings();
        s.load(|key, nvs_key| match nvs_key {
            "c_gap" => {
                assert_eq!(key, CFG_GAP);
                Some(9)
            }
            "c_mode" => Some(5), // out of range: ignored
            "c_gyro" => None,    // absent
            "c_sniff" => Some(1),
            _ => panic!("unexpected key {nvs_key}"),
        });
        let c = s.get();
        assert_eq!(
            (c.min_gap_ms, c.send_mode, c.gyro_mode, c.allow_sniff),
            (9, 1, 2, 1)
        );
        assert_eq!(s.saved_mask(), 0b1001);
        assert!(!s.take_dirty(), "a load does not dirty the settings");
    }

    #[test]
    fn load_with_nothing_stored_keeps_the_defaults() {
        let s = settings();
        s.load(|_, _| None);
        assert_eq!(s.get(), RtCfg::DEFAULT);
        assert_eq!(s.saved_mask(), 0);
    }

    #[test]
    fn a_build_default_reaches_a_key_that_was_never_set() {
        let defaults = RtCfg {
            min_gap_ms: 30,
            ..RtCfg::DEFAULT
        };
        let s = Settings::new(defaults);
        s.load(|_, _| None);
        assert_eq!(s.min_gap_ms(), 30);
        s.apply(CFG_MODE, 0);
        assert_eq!(s.apply(CFG_RESET, 0), RtCfgResult::Reset);
        assert_eq!(s.get(), defaults);
        assert_eq!(s.defaults(), defaults);
    }

    #[test]
    fn can_be_a_static() {
        static S: Settings = Settings::new(RtCfg::DEFAULT);
        assert_eq!(S.min_gap_ms(), 6);
        assert_eq!(Settings::KEYS, 4);
    }
}
