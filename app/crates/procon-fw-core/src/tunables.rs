//! Build-time tunables: the values of the C firmware's `config.h` and the `#define`s at the top of
//! `bt_hid.c` (docs/V2-DESIGN.md F08, Appendix A).
//!
//! One table drives everything ([`Tunables`], [`DEFS`], [`Tunables::get`], [`Tunables::set`]), so a
//! field, its environment variable, its range and its default cannot drift apart. The firmware build
//! script reads `PROCON_*` environment variables, matches them against [`DEFS`] by `env`, checks them
//! with [`Tunables::set`] and writes a `const Tunables { .., ..Tunables::DEFAULT }`. An unknown
//! `PROCON_*` name is a build error there.
//!
//! The pure modules of this crate take the few values they need as arguments
//! ([`ReportCfg::from_tunables`](crate::report::ReportCfg::from_tunables),
//! [`WatchLimits::from_tunables`](crate::watch::WatchLimits::from_tunables),
//! [`RtCfg::from_tunables`](crate::rtcfg::RtCfg::from_tunables)); the C code read the macros directly.
//!
//! Flags are `0` or `1`. Times are in the unit of the name (`_ms`, `_us`).

/// An unknown field name or a value outside the range of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunableError {
    /// No tunable has this field name.
    Unknown,
    /// The value is outside `min..=max` of the field.
    OutOfRange { min: u32, max: u32 },
}

/// One row of [`DEFS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunableDef {
    /// The environment variable of the firmware build (`PROCON_CFG_MIN_GAP_MS`).
    pub env: &'static str,
    /// The field of [`Tunables`] (`cfg_min_gap_ms`).
    pub field: &'static str,
    pub min: u32,
    pub max: u32,
    pub default: u32,
}

macro_rules! tunables {
    ($(
        $(#[$doc:meta])*
        $field:ident, $env:literal, $default:expr, $min:expr, $max:expr;
    )*) => {
        /// Every build-time tunable. All fields are `u32`; flags are 0 or 1.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Tunables {
            $( $(#[$doc])* pub $field: u32, )*
        }

        impl Tunables {
            /// The values of `config.h` and `bt_hid.c`.
            pub const DEFAULT: Self = Self { $( $field: $default, )* };

            /// The value of the field called `field`.
            pub fn get(&self, field: &str) -> Option<u32> {
                $( if field == stringify!($field) { return Some(self.$field); } )*
                None
            }

            /// Set the field called `field`, checking it against its range.
            pub fn set(&mut self, field: &str, value: u32) -> Result<(), TunableError> {
                $(
                    if field == stringify!($field) {
                        if !($min..=$max).contains(&value) {
                            return Err(TunableError::OutOfRange { min: $min, max: $max });
                        }
                        self.$field = value;
                        return Ok(());
                    }
                )*
                Err(TunableError::Unknown)
            }
        }

        /// Every tunable with its environment variable, range and default.
        pub const DEFS: &[TunableDef] = &[
            $( TunableDef {
                env: $env,
                field: stringify!($field),
                min: $min,
                max: $max,
                default: $default,
            }, )*
        ];
    };
}

tunables! {
    // ---- run-time settings: defaults (PROTOCOL.md 0x13 CONFIG) ----
    /// Key 0x01: minimum gap between 0x30 reports, ms.
    cfg_min_gap_ms, "PROCON_CFG_MIN_GAP_MS", 6, 1, 100;
    /// Key 0x02: 0 = fixed cadence of the gap, 1 = send on INPUT arrival.
    cfg_send_mode, "PROCON_CFG_SEND_MODE", 1, 0, 1;
    /// Key 0x03: gyro scaling, 0 none, 1 only above 15 ms, 2 always.
    cfg_gyro_mode, "PROCON_CFG_GYRO_MODE", 2, 0, 2;
    /// Key 0x04: 0 = always active (refuse sniff once streaming runs), 1 = keep the sniff mode the Switch
    /// asks for, 2 = auto (refuse short sniff, accept the long sniff a busy Switch asks for).
    cfg_allow_sniff, "PROCON_CFG_ALLOW_SNIFF", 2, 0, 2;

    // ---- report content ----
    /// Report byte 1: battery nibble (9 = full, charging) and connection nibble.
    battery_byte, "PROCON_BATTERY_BYTE", 0x90, 0, 255;
    /// 1 = serve a made-up serial number from SPI, 0 = "no serial" (0xFF).
    spi_serial, "PROCON_SPI_SERIAL", 1, 0, 1;
    /// The motion the Switch assumes every 0x30 report carries.
    imu_report_ms, "PROCON_IMU_REPORT_MS", 15, 1, 1000;
    /// Upper bound of the real time since the last report that the gyro scaling covers.
    imu_elapsed_max_ms, "PROCON_IMU_ELAPSED_MAX_MS", 100, 1, 4000;
    /// 1 = the 3 IMU samples of a report go newest first.
    imu_newest_first, "PROCON_IMU_NEWEST_FIRST", 1, 0, 1;

    // ---- streaming cadence ----
    /// Interval while the handshake runs.
    handshake_interval_ms, "PROCON_HANDSHAKE_INTERVAL_MS", 66, 1, 1000;
    /// Quiet time after the link opens before the first report.
    first_report_delay_ms, "PROCON_FIRST_REPORT_DELAY_MS", 100, 0, 5000;
    /// Pause after a refused send.
    send_backoff_ms, "PROCON_SEND_BACKOFF_MS", 45, 0, 5000;
    /// Pause after the first sniff entry of a connection while the handshake runs.
    sniff_pause_ms, "PROCON_SNIFF_PAUSE_MS", 250, 0, 5000;
    /// Send mode 1: keep-alive of the old state this long after the last report.
    keepalive_ms, "PROCON_KEEPALIVE_MS", 15, 1, 1000;
    /// Gap ceiling of the send back-off.
    gap_max_ms, "PROCON_GAP_MAX_MS", 100, 1, 1000;
    /// The gap doubles at most once per this window.
    gap_backoff_window_ms, "PROCON_GAP_BACKOFF_WINDOW_MS", 200, 0, 5000;
    /// A backed-off gap halves after this long without a refusal.
    gap_recover_ms, "PROCON_GAP_RECOVER_MS", 400, 1, 10000;
    /// Handshake counts as complete this long after input mode 0x30 was set.
    handshake_max_ms, "PROCON_HANDSHAKE_MAX_MS", 2000, 1, 60000;

    // ---- arrival alignment (send mode 1) ----
    /// 1 = wait for the next INPUT when the pending frame is old.
    align_to_arrival, "PROCON_ALIGN_TO_ARRIVAL", 1, 0, 1;
    /// Trigger age of the pending frame, us (0 = half the INPUT period).
    align_min_age_us, "PROCON_ALIGN_MIN_AGE_US", 600, 0, 20000;
    /// Longest deferral, us.
    align_max_defer_us, "PROCON_ALIGN_MAX_DEFER_US", 3500, 0, 20000;
    /// Margin added to the expected arrival of the next INPUT, us.
    align_settle_us, "PROCON_ALIGN_SETTLE_US", 300, 0, 20000;

    // ---- stuck-link watchdog ----
    /// No accepted report for this long: repair the power-manager state.
    watch_repair_ms, "PROCON_WATCH_REPAIR_MS", 1500, 100, 60000;
    /// ... drop the ACL link.
    watch_disconnect_ms, "PROCON_WATCH_DISCONNECT_MS", 2500, 100, 60000;
    /// ... restart the firmware.
    watch_restart_ms, "PROCON_WATCH_RESTART_MS", 4500, 100, 120000;

    // ---- tasks ----
    /// Core of the firmware's own tasks (core 0 runs the Bluetooth stack).
    task_core, "PROCON_TASK_CORE", 1, 0, 1;
    /// FreeRTOS priority of the send task.
    send_task_prio, "PROCON_SEND_TASK_PRIO", 8, 1, 24;
    /// FreeRTOS priority of the UART receive task.
    rx_task_prio, "PROCON_RX_TASK_PRIO", 6, 1, 24;
    /// FreeRTOS priority of the manager task.
    mgr_task_prio, "PROCON_MGR_TASK_PRIO", 4, 1, 24;
    /// FreeRTOS priority of the status task.
    status_task_prio, "PROCON_STATUS_TASK_PRIO", 3, 1, 24;

    // ---- serial link ----
    /// UART driver receive ring, bytes.
    uart_rx_buf, "PROCON_UART_RX_BUF", 2048, 256, 65536;
    /// UART driver transmit ring, bytes.
    uart_tx_buf, "PROCON_UART_TX_BUF", 1024, 0, 65536;
    /// RX FIFO full threshold, bytes.
    uart_rx_full_thresh, "PROCON_UART_RX_FULL_THRESH", 16, 1, 120;
    /// RX idle timeout, symbols.
    uart_rx_timeout_symbols, "PROCON_UART_RX_TIMEOUT_SYMBOLS", 2, 1, 126;
    /// The summary of dropped frames goes out at most this often (only when non-zero).
    link_bad_report_period_ms, "PROCON_LINK_BAD_REPORT_PERIOD_MS", 5000, 100, 600000;
    /// Boot waits this long for the RX task to install the UART driver.
    link_init_timeout_ms, "PROCON_LINK_INIT_TIMEOUT_MS", 2000, 100, 60000;

    // ---- Bluetooth link ----
    /// BR/EDR TX power floor, `esp_power_level_t` (N12 = 0 .. N0 = 4 .. P9 = 7).
    bt_tx_power_min, "PROCON_BT_TX_POWER_MIN", 4, 0, 7;
    /// BR/EDR TX power ceiling (P9 = 7 is +9 dBm).
    bt_tx_power_max, "PROCON_BT_TX_POWER_MAX", 7, 0, 7;
    /// Default link policy (switch | hold | sniff | park).
    link_policy_default, "PROCON_LINK_POLICY_DEFAULT", 0x000F, 0, 0xFFFF;
    /// Link policy written when sniff is refused (master/slave switch only).
    link_policy_no_sniff, "PROCON_LINK_POLICY_NO_SNIFF", 0x0001, 0, 0xFFFF;

    // ---- manager task (`bt_hid.c` locals) ----
    /// Subcommands logged per connection.
    mgr_subcommand_log_limit, "PROCON_MGR_SUBCOMMAND_LOG_LIMIT", 40, 0, 10000;
    /// A connect call stuck this long counts as a failure.
    mgr_connect_stuck_ms, "PROCON_MGR_CONNECT_STUCK_MS", 12000, 1000, 600000;
    /// BUSY results in a row before the firmware restarts.
    mgr_busy_fails_before_restart, "PROCON_MGR_BUSY_FAILS_BEFORE_RESTART", 5, 1, 1000;
    /// Wait for the virtual-cable unplug of a forget before restarting.
    mgr_forget_timeout_ms, "PROCON_MGR_FORGET_TIMEOUT_MS", 3000, 100, 60000;
    /// Retry of a sniff refusal that did not wake the link.
    mgr_sniff_enforce_ms, "PROCON_MGR_SNIFF_ENFORCE_MS", 400, 50, 60000;
    /// A button press while idle reconnects; with no link after this long it idles again.
    mgr_wake_giveup_ms, "PROCON_MGR_WAKE_GIVEUP_MS", 30000, 1000, 3600000;

    // ---- power saving auto, key 0x04 = 2 (not in the C firmware) ----
    /// Auto accepts a sniff of at least this many 0.625 ms slots while streaming. The Switch asks for 8
    /// slots (5 ms) when it only has this controller; with Bluetooth audio or more controllers it asks
    /// for 24 (15 ms), and ends the link when that is refused.
    sniff_auto_min_slots, "PROCON_SNIFF_AUTO_MIN_SLOTS", 16, 1, 3200;
    /// A link the Switch ends (reason 0x13) within this long of a refused or cleared sniff counts as a
    /// drop caused by it.
    sniff_drop_window_ms, "PROCON_SNIFF_DROP_WINDOW_MS", 10000, 500, 600000;
    /// Drops of that kind within `sniff_strike_span_ms` after which auto accepts sniff on every following
    /// link of this power-on session.
    sniff_strikes, "PROCON_SNIFF_STRIKES", 2, 1, 10;
    /// The time span the strikes are counted in.
    sniff_strike_span_ms, "PROCON_SNIFF_STRIKE_SPAN_MS", 60000, 1000, 3600000;
    /// Sniff that was accepted for good is refused again once the Switch has taken the link back to
    /// active mode and kept it there this long.
    sniff_active_hold_ms, "PROCON_SNIFF_ACTIVE_HOLD_MS", 30000, 1000, 3600000;
    /// While the link is in sniff, reports go out no faster than one per sniff interval (the Switch polls this
    /// controller once per interval, so more only fill the controller's ACL buffers). The pace is kept this
    /// long after the link left sniff, because the Switch puts it back within a second. 0 = no pacing.
    sniff_pace_hold_ms, "PROCON_SNIFF_PACE_HOLD_MS", 1000, 0, 60000;

    // ---- host presence (not in the C firmware) ----
    /// The PC is present while an INPUT frame arrived within this long. The firmware pages the stored
    /// Switch only while it is, and releases the link (standby) when it is not. 0 = always present: page at
    /// boot and never release, as firmware 0.4.0 did. Otherwise 500 or more (the manager looks every 200 ms:
    /// anything below would flap with a PC that sends INPUT at 8 ms); see [`Tunables::validate`].
    host_idle_ms, "PROCON_HOST_IDLE_MS", 2000, 0, 60000;
}

impl Tunables {
    /// `true` when `field` is a flag set to 1.
    const fn flag(value: u32) -> bool {
        value != 0
    }

    pub const fn imu_newest_first(&self) -> bool {
        Self::flag(self.imu_newest_first)
    }

    pub const fn align_to_arrival(&self) -> bool {
        Self::flag(self.align_to_arrival)
    }

    pub const fn spi_serial(&self) -> bool {
        Self::flag(self.spi_serial)
    }

    /// The shortest `host_idle_ms` that is not 0 (off): the manager that decides it polls every 200 ms.
    pub const HOST_IDLE_MIN_MS: u32 = 500;

    /// Check every field against its range, and the fields against each other. `Ok` for
    /// [`Tunables::DEFAULT`].
    pub fn validate(&self) -> Result<(), &'static str> {
        for def in DEFS {
            match self.get(def.field) {
                Some(v) if v >= def.min && v <= def.max => {}
                _ => return Err(def.field),
            }
        }
        if self.bt_tx_power_min > self.bt_tx_power_max {
            return Err("bt_tx_power_min");
        }
        if !(self.watch_repair_ms < self.watch_disconnect_ms
            && self.watch_disconnect_ms < self.watch_restart_ms)
        {
            return Err("watch_repair_ms");
        }
        if self.host_idle_ms != 0 && self.host_idle_ms < Self::HOST_IDLE_MIN_MS {
            return Err("host_idle_ms");
        }
        Ok(())
    }
}

impl Default for Tunables {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_config_h_values() {
        let t = Tunables::DEFAULT;
        // Appendix A of docs/V2-DESIGN.md, line by line.
        assert_eq!(
            (
                t.cfg_min_gap_ms,
                t.cfg_send_mode,
                t.cfg_gyro_mode,
                t.cfg_allow_sniff
            ),
            (6, 1, 2, 2),
            "sniff 2 = auto since 0.5.1 (0.5.0 and the C firmware: 0)"
        );
        assert_eq!(
            (
                t.sniff_auto_min_slots,
                t.sniff_drop_window_ms,
                t.sniff_strikes,
                t.sniff_strike_span_ms,
                t.sniff_active_hold_ms
            ),
            (16, 10_000, 2, 60_000, 30_000)
        );
        assert_eq!(t.sniff_pace_hold_ms, 1000);
        assert_eq!(
            (t.imu_report_ms, t.imu_elapsed_max_ms, t.imu_newest_first),
            (15, 100, 1)
        );
        assert_eq!(
            (
                t.handshake_interval_ms,
                t.first_report_delay_ms,
                t.handshake_max_ms
            ),
            (66, 100, 2000)
        );
        assert_eq!(
            (t.send_backoff_ms, t.sniff_pause_ms, t.keepalive_ms),
            (45, 250, 15)
        );
        assert_eq!(
            (t.gap_max_ms, t.gap_backoff_window_ms, t.gap_recover_ms),
            (100, 200, 400)
        );
        assert_eq!(
            (
                t.align_to_arrival,
                t.align_min_age_us,
                t.align_max_defer_us,
                t.align_settle_us
            ),
            (1, 600, 3500, 300)
        );
        assert_eq!(
            (t.watch_repair_ms, t.watch_disconnect_ms, t.watch_restart_ms),
            (1500, 2500, 4500)
        );
        assert_eq!(
            (
                t.send_task_prio,
                t.rx_task_prio,
                t.mgr_task_prio,
                t.status_task_prio,
                t.task_core
            ),
            (8, 6, 4, 3, 1)
        );
        assert_eq!((t.uart_rx_full_thresh, t.uart_rx_timeout_symbols), (16, 2));
        assert_eq!((t.uart_rx_buf, t.uart_tx_buf), (2048, 1024));
        assert_eq!((t.bt_tx_power_min, t.bt_tx_power_max), (4, 7));
        assert_eq!((t.link_policy_default, t.link_policy_no_sniff), (0x000F, 1));
        assert_eq!((t.battery_byte, t.spi_serial), (0x90, 1));
        assert_eq!(
            (
                t.mgr_subcommand_log_limit,
                t.mgr_connect_stuck_ms,
                t.mgr_busy_fails_before_restart,
                t.mgr_forget_timeout_ms,
                t.mgr_sniff_enforce_ms,
                t.mgr_wake_giveup_ms
            ),
            (40, 12000, 5, 3000, 400, 30000)
        );
        assert_eq!(t.host_idle_ms, 2000, "host presence: 2 s without INPUT");
    }

    #[test]
    fn the_table_matches_the_struct() {
        let t = Tunables::DEFAULT;
        for def in DEFS {
            assert_eq!(t.get(def.field), Some(def.default), "{}", def.field);
            assert!(
                def.min <= def.default && def.default <= def.max,
                "{}",
                def.field
            );
            assert_eq!(
                def.env,
                format!("PROCON_{}", def.field.to_uppercase()),
                "{}",
                def.field
            );
        }
        assert!(t.validate().is_ok());
        assert_eq!(Tunables::default(), t);
    }

    #[test]
    fn env_and_field_names_are_unique() {
        for (i, a) in DEFS.iter().enumerate() {
            for b in &DEFS[i + 1..] {
                assert_ne!(a.env, b.env);
                assert_ne!(a.field, b.field);
            }
        }
    }

    #[test]
    fn set_checks_the_range() {
        let mut t = Tunables::DEFAULT;
        assert_eq!(t.set("cfg_min_gap_ms", 30), Ok(()));
        assert_eq!(t.cfg_min_gap_ms, 30);
        assert_eq!(
            t.set("cfg_min_gap_ms", 0),
            Err(TunableError::OutOfRange { min: 1, max: 100 })
        );
        assert_eq!(
            t.set("cfg_min_gap_ms", 101),
            Err(TunableError::OutOfRange { min: 1, max: 100 })
        );
        assert_eq!(t.cfg_min_gap_ms, 30, "a rejected value changes nothing");
        assert_eq!(t.set("no_such_field", 1), Err(TunableError::Unknown));
        assert_eq!(t.get("no_such_field"), None);
    }

    #[test]
    fn validate_catches_inconsistent_values() {
        let t = Tunables {
            bt_tx_power_min: 7,
            bt_tx_power_max: 4,
            ..Tunables::DEFAULT
        };
        assert_eq!(t.validate(), Err("bt_tx_power_min"));
        let t = Tunables {
            watch_disconnect_ms: 1500,
            ..Tunables::DEFAULT
        };
        assert_eq!(t.validate(), Err("watch_repair_ms"));
        let t = Tunables {
            task_core: 2,
            ..Tunables::DEFAULT
        };
        assert_eq!(t.validate(), Err("task_core"));
    }

    #[test]
    fn host_idle_ms_is_off_or_at_least_500() {
        let with = |host_idle_ms| Tunables {
            host_idle_ms,
            ..Tunables::DEFAULT
        };
        assert_eq!(with(0).validate(), Ok(()), "0 = rule off");
        assert_eq!(with(500).validate(), Ok(()));
        assert_eq!(with(2000).validate(), Ok(()));
        assert_eq!(with(60_000).validate(), Ok(()));
        for bad in [1, 8, 200, 499] {
            assert_eq!(with(bad).validate(), Err("host_idle_ms"), "{bad}");
        }
        // `set` only checks the range of the field; the build script runs `validate` after it.
        let mut t = Tunables::DEFAULT;
        assert_eq!(t.set("host_idle_ms", 100), Ok(()));
        assert_eq!(t.validate(), Err("host_idle_ms"));
    }

    #[test]
    fn flags_read_as_bool() {
        let t = Tunables {
            imu_newest_first: 0,
            ..Tunables::DEFAULT
        };
        assert!(!t.imu_newest_first());
        assert!(t.align_to_arrival());
        assert!(t.spi_serial());
    }
}
