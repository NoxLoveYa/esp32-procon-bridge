//! Shared by `tests/c_frozen.rs` (replays the C-output fixtures without C) and `tests/sim.rs`.
//!
//! A *case* is a [`Kind`] plus a list of input observations; evaluating it gives a list of output
//! observations. [`rust_eval`] is the Rust side. The fixtures store `(kind, input, C output)`, so the
//! replay is exactly "Rust output equals what C gave". The C side (the wrappers of the C firmware's
//! modules, `tests/c_parity/` and `examples/freeze-c.rs`) was removed with the C firmware; it is in
//! git history before the removal (`git show d7ca66d:app/crates/procon-fw-core/tests/c_parity/probe.c`).
//!
//! An observation is an integer or a byte string; in JSON, a number or a lower-case hex string.
#![allow(dead_code)]

use procon_fw_core::pace::{self, Align, Backoff};
use procon_fw_core::report::{Pro, ProInput, REPORT_LEN};
use procon_fw_core::rtcfg::{RtCfg, RtCfgResult};
use procon_fw_core::spi_image::SpiImage;
use procon_fw_core::stats::{BridgeStats, StatsContext, TxQueue};
use procon_fw_core::time::{Ms32, Us32};
use procon_fw_core::tunables::Tunables;
use procon_fw_core::watch::{LinkWatch, WatchAction, WatchLimits};
use procon_protocol::{crc8, info_payload, EspParser, Info, INFO_MAX_PAYLOAD_LEN};

/// The BD address the report cases build their controller with.
pub const REPORT_ADDR: [u8; 6] = [0x7C, 0xBB, 0x8A, 0x12, 0x34, 0x56];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obs {
    I(i64),
    B(Vec<u8>),
}

impl Obs {
    pub fn int(&self) -> i64 {
        match self {
            Obs::I(v) => *v,
            Obs::B(b) => panic!("expected an integer, got bytes {b:02x?}"),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Obs::B(b) => b,
            Obs::I(v) => panic!("expected bytes, got {v}"),
        }
    }
}

pub fn i(v: impl Into<i64>) -> Obs {
    Obs::I(v.into())
}

pub fn b(v: impl AsRef<[u8]>) -> Obs {
    Obs::B(v.as_ref().to_vec())
}

/// Every kind of case, with the fixture file (module) it is stored in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Defaults,
    Crc8,
    RtcfgApply,
    RtcfgSanitize,
    ReportBuild,
    ReportElapsed,
    ReportSession,
    SpiRead,
    StatsPack,
    Txq,
    Watch,
    Parser,
    InfoPack,
    PaceFn,
    PaceBackoff,
    PaceAlign,
}

impl Kind {
    pub const ALL: [Kind; 16] = [
        Kind::Defaults,
        Kind::Crc8,
        Kind::RtcfgApply,
        Kind::RtcfgSanitize,
        Kind::ReportBuild,
        Kind::ReportElapsed,
        Kind::ReportSession,
        Kind::SpiRead,
        Kind::StatsPack,
        Kind::Txq,
        Kind::Watch,
        Kind::Parser,
        Kind::InfoPack,
        Kind::PaceFn,
        Kind::PaceBackoff,
        Kind::PaceAlign,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Defaults => "defaults",
            Kind::Crc8 => "crc8",
            Kind::RtcfgApply => "rtcfg_apply",
            Kind::RtcfgSanitize => "rtcfg_sanitize",
            Kind::ReportBuild => "report_build",
            Kind::ReportElapsed => "report_elapsed",
            Kind::ReportSession => "report_session",
            Kind::SpiRead => "spi_read",
            Kind::StatsPack => "stats_pack",
            Kind::Txq => "txq",
            Kind::Watch => "watch",
            Kind::Parser => "parser",
            Kind::InfoPack => "info_pack",
            Kind::PaceFn => "pace_fn",
            Kind::PaceBackoff => "pace_backoff",
            Kind::PaceAlign => "pace_align",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The fixture `tests/golden/c_parity_<module>.json` this kind lives in.
    pub fn module(self) -> &'static str {
        match self {
            Kind::Defaults => "defaults",
            Kind::Crc8 | Kind::Parser => "frame_parser",
            Kind::RtcfgApply | Kind::RtcfgSanitize => "rtcfg",
            Kind::ReportBuild | Kind::ReportElapsed | Kind::ReportSession => "report",
            Kind::SpiRead => "spi_image",
            Kind::StatsPack | Kind::Txq => "stats",
            Kind::Watch => "watch",
            Kind::InfoPack => "info",
            Kind::PaceFn | Kind::PaceBackoff | Kind::PaceAlign => "pace",
        }
    }

    /// The C source the fixture's outputs come from.
    pub fn c_source(self) -> &'static str {
        match self {
            Kind::Defaults => "firmware/src/config.h",
            Kind::Crc8 => "firmware/src/crc8.c",
            Kind::Parser => "firmware/src/frame_parser.c",
            Kind::RtcfgApply | Kind::RtcfgSanitize => "firmware/src/rt_config.c",
            Kind::ReportBuild | Kind::ReportElapsed | Kind::ReportSession => {
                "firmware/src/pro_report.c"
            }
            Kind::SpiRead => "firmware/src/spi_image.c",
            Kind::StatsPack | Kind::Txq => "firmware/src/bridge_stats.c",
            Kind::Watch => "firmware/src/link_watch.c",
            Kind::InfoPack => "firmware/src/info.c",
            Kind::PaceFn | Kind::PaceBackoff | Kind::PaceAlign => "firmware/src/pace.c",
        }
    }
}

/// The modules with a fixture, in file order.
pub const MODULES: [&str; 9] = [
    "defaults",
    "frame_parser",
    "rtcfg",
    "report",
    "spi_image",
    "stats",
    "watch",
    "info",
    "pace",
];

pub fn fixture_file(module: &str) -> String {
    format!("c_parity_{module}.json")
}

// ---- JSON ----

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex string {s:?}");
    (0..s.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&s[k..k + 2], 16).expect("hex digit"))
        .collect()
}

pub fn obs_to_json(list: &[Obs]) -> String {
    let items: Vec<String> = list
        .iter()
        .map(|o| match o {
            Obs::I(v) => v.to_string(),
            Obs::B(b) => format!("\"{}\"", hex(b)),
        })
        .collect();
    format!("[{}]", items.join(","))
}

pub fn obs_from_json(v: &serde_json::Value) -> Vec<Obs> {
    v.as_array()
        .expect("an array of observations")
        .iter()
        .map(|x| match x {
            serde_json::Value::Number(n) => Obs::I(n.as_i64().expect("an integer")),
            serde_json::Value::String(s) => Obs::B(unhex(s)),
            other => panic!("not an observation: {other}"),
        })
        .collect()
}

/// One stored case: `["kind", [inputs], [C outputs]]`.
pub fn case_to_json(kind: Kind, input: &[Obs], output: &[Obs]) -> String {
    format!(
        "[\"{}\",{},{}]",
        kind.name(),
        obs_to_json(input),
        obs_to_json(output)
    )
}

/// A whole fixture file in the layout of the other goldens: one top-level key per line, one case per
/// line.
pub fn file_to_json(module: &str, c_sources: &[&str], cases: &[String]) -> String {
    let sources: Vec<String> = c_sources.iter().map(|s| format!("\"{s}\"")).collect();
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!(" \"module\":\"{module}\",\n"));
    out.push_str(&format!(" \"c_sources\":[{}],\n", sources.join(",")));
    out.push_str(" \"c_commit\":\"8950b84\",\n");
    out.push_str(" \"cases\":[\n");
    for (n, c) in cases.iter().enumerate() {
        out.push_str("  ");
        out.push_str(c);
        out.push_str(if n + 1 < cases.len() { ",\n" } else { "\n" });
    }
    out.push_str(" ]\n}\n");
    out
}

/// A parsed case of a fixture file.
pub struct StoredCase {
    pub kind: Kind,
    pub input: Vec<Obs>,
    pub output: Vec<Obs>,
}

pub fn cases_from_json(text: &str) -> Vec<StoredCase> {
    let v: serde_json::Value = serde_json::from_str(text).expect("fixture is valid JSON");
    v["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|c| {
            let name = c[0].as_str().expect("kind name");
            StoredCase {
                kind: Kind::from_name(name).unwrap_or_else(|| panic!("unknown kind {name}")),
                input: obs_from_json(&c[1]),
                output: obs_from_json(&c[2]),
            }
        })
        .collect()
}

// ---- the Rust side ----

/// What `CFG_ALLOW_SNIFF` was in the C firmware's `config.h` (frozen in `c_parity_defaults.json`). The
/// Rust default is 2 (auto) since 0.5.1; the frozen list keeps the C value, see `tests/golden/README.md`
/// and `tests/sniff_auto_fixture.rs`.
pub const C_ALLOW_SNIFF_DEFAULT: u32 = 0;

/// What changed in a frozen C case on purpose in 0.5.1: key 0x04 (sniff) got a third value (2 = auto, so 2 is
/// no longer rejected and a value above 1 is no longer out of range) and a new default (2), which key 0xFF
/// restores and `sanitize` puts in place of a bad value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    /// The answer is the C one.
    No,
    /// Only the sniff column of the answer differs: the replay compares the rest.
    Column(usize),
    /// The whole answer differs (value 2 of key 0x04 was rejected, it is set now).
    Whole,
}

/// How a frozen case of `rt_config.c` stands against 0.5.1. The frozen file stays as it is;
/// `tests/golden/sniff_auto_rtcfg.json` holds the new answers, worked out by hand, and `c_frozen.rs` leaves
/// out exactly what changed (tests/golden/README.md, step 2).
pub fn changed_in_0_5_1(case: &StoredCase) -> Changed {
    match case.kind {
        Kind::RtcfgApply => {
            let (key, value) = (case.input[4].int(), case.input[5].int());
            if key == 0x04 && value == 2 {
                Changed::Whole
            } else if key == 0xFF {
                Changed::Column(4) // the reset restores a sniff of 2, C restored 0
            } else {
                Changed::No
            }
        }
        // A sniff of 2 or more was out of range in C and became the default, 0; now 2 is valid and the
        // rest is replaced by 2.
        Kind::RtcfgSanitize if case.input[3].int() >= 2 => Changed::Column(3),
        _ => Changed::No,
    }
}

/// The C defaults list of `c_defaults()` in `probe.c`, from the Rust constants.
fn rust_defaults() -> Vec<Obs> {
    let t = Tunables::DEFAULT;
    let c = RtCfg::DEFAULT;
    let w = WatchLimits::DEFAULT;
    let v: [u32; 42] = [
        u32::from(c.min_gap_ms),
        u32::from(c.send_mode),
        u32::from(c.gyro_mode),
        C_ALLOW_SNIFF_DEFAULT,
        t.battery_byte,
        t.spi_serial,
        t.imu_report_ms,
        t.imu_elapsed_max_ms,
        t.imu_newest_first,
        t.handshake_interval_ms,
        t.first_report_delay_ms,
        t.send_backoff_ms,
        t.sniff_pause_ms,
        t.keepalive_ms,
        t.gap_max_ms,
        t.gap_backoff_window_ms,
        t.gap_recover_ms,
        t.handshake_max_ms,
        t.align_to_arrival,
        t.align_min_age_us,
        t.align_max_defer_us,
        t.align_settle_us,
        w.repair_ms,
        w.disconnect_ms,
        w.restart_ms,
        t.task_core,
        t.send_task_prio,
        t.rx_task_prio,
        t.uart_rx_full_thresh,
        t.uart_rx_timeout_symbols,
        t.link_policy_default,
        t.link_policy_no_sniff,
        procon_fw_core::identity::COD_VALUE,
        u32::from(procon_fw_core::identity::USB_VID),
        u32::from(procon_fw_core::identity::USB_PID),
        u32::from(procon_fw_core::identity::STICK_CENTER),
        u32::from(procon_fw_core::identity::STICK_DELTA),
        u32::from(procon_fw_core::identity::VIBRATOR_BYTE),
        (0x7C << 16) | (0xBB << 8) | 0x8A,
        100, // PROTO_INPUT_TIMEOUT_MS: a protocol constant, listed here as in the C header
        procon_fw_core::watch::MIN_REPORTS,
        u32::from(procon_fw_core::spi_image::SPI_READ_MAX),
    ];
    // the last entry, TXQ_CAP, is a usize constant: pushed after the u32 list
    let mut out: Vec<Obs> = v.iter().map(|&x| i(x)).collect();
    out.push(i(procon_fw_core::stats::TXQ_CAP as u32));
    out
}

fn u32_at(input: &[Obs], at: usize) -> u32 {
    input[at].int() as u32
}

fn pro_input(bytes: &[u8]) -> ProInput {
    let payload: [u8; 45] = bytes.try_into().expect("a 45-byte INPUT payload");
    ProInput::from_payload(&payload)
}

pub fn rust_eval(kind: Kind, input: &[Obs]) -> Vec<Obs> {
    match kind {
        Kind::Defaults => rust_defaults(),
        Kind::Crc8 => vec![i(crc8(input[0].bytes()))],
        Kind::RtcfgApply => {
            let mut c = RtCfg {
                min_gap_ms: input[0].int() as u16,
                send_mode: input[1].int() as u8,
                gyro_mode: input[2].int() as u8,
                allow_sniff: input[3].int() as u8,
            };
            let key = input[4].int() as u8;
            let value = input[5].int() as u16;
            let valid = RtCfg::valid(key, value);
            let result = match c.apply(key, value, &RtCfg::DEFAULT) {
                RtCfgResult::Rejected => 0,
                RtCfgResult::Set => 1,
                RtCfgResult::Reset => 2,
            };
            let got = c.get(key);
            vec![
                i(result),
                i(c.min_gap_ms),
                i(c.send_mode),
                i(c.gyro_mode),
                i(c.allow_sniff),
                i(valid),
                i(got.is_some()),
                i(got.unwrap_or(0xFFFF)),
            ]
        }
        Kind::RtcfgSanitize => {
            let mut c = RtCfg {
                min_gap_ms: input[0].int() as u16,
                send_mode: input[1].int() as u8,
                gyro_mode: input[2].int() as u8,
                allow_sniff: input[3].int() as u8,
            };
            c.sanitize(&RtCfg::DEFAULT);
            vec![
                i(c.min_gap_ms),
                i(c.send_mode),
                i(c.gyro_mode),
                i(c.allow_sniff),
            ]
        }
        Kind::ReportBuild => {
            let mut pro = Pro::new(REPORT_ADDR, &Tunables::DEFAULT);
            pro.session_reset();
            pro.imu_enabled = input[4].int() != 0;
            let mut out = [0xEE; REPORT_LEN];
            pro.build_full(
                &pro_input(input[0].bytes()),
                input[1].int() as u8,
                u32_at(input, 2),
                input[3].int() as u8,
                &mut out,
            );
            vec![b(out)]
        }
        Kind::ReportElapsed => {
            let pro = Pro::new(REPORT_ADDR, &Tunables::DEFAULT);
            vec![i(pro.elapsed_us(
                Us32::new(u32_at(input, 0)),
                Us32::new(u32_at(input, 1)),
                u32_at(input, 2),
            ))]
        }
        Kind::ReportSession => report_session(input),
        Kind::SpiRead => {
            let addr: [u8; 6] = input[0].bytes().try_into().expect("a BD address");
            let img = SpiImage::new(&addr, true);
            input[1..]
                .chunks(2)
                .map(|r| {
                    let mut out = [0xEE; SPI_BUF];
                    img.read(u32_at(r, 0), r[1].int() as u8, &mut out);
                    b(out)
                })
                .collect()
        }
        Kind::StatsPack => {
            let s = BridgeStats {
                accepted: u32_at(input, 0),
                refused: u32_at(input, 1),
                inputs: u32_at(input, 2),
                wait_n: u32_at(input, 3),
                wait_sum_us: input[4].int() as u64,
                wait_max_us: u32_at(input, 5),
                done_n: u32_at(input, 6),
                done_sum_us: input[7].int() as u64,
                done_max_us: u32_at(input, 8),
            };
            let ctx = StatsContext {
                sniff_interval: input[9].int() as u16,
                min_gap_ms: input[10].int() as u16,
                send_mode: input[11].int() as u16,
                gyro_mode: input[12].int() as u16,
                allow_sniff: input[13].int() as u16,
                effective_gap_ms: input[14].int() as u16,
            };
            vec![b(s.pack(&ctx))]
        }
        Kind::Txq => {
            let mut q = TxQueue::new();
            let mut out = Vec::new();
            for op in input.chunks(3) {
                let t = Us32::new(u32_at(op, 1));
                match op[0].int() {
                    0 => {
                        q.reset();
                        out.extend([i(1), i(0), i(0)]);
                    }
                    1 => {
                        q.push(t, op[2].int() != 0);
                        out.extend([i(1), i(0), i(0)]);
                    }
                    2 => match q.pop() {
                        Some((t, s)) => out.extend([i(1), i(t.get()), i(s)]),
                        None => out.extend([i(0), i(0), i(0)]),
                    },
                    _ => out.extend([i(q.unpush()), i(0), i(0)]),
                }
                out.push(i(q.len() as u32));
            }
            out
        }
        Kind::Watch => {
            let limits = WatchLimits {
                repair_ms: u32_at(input, 0),
                disconnect_ms: u32_at(input, 1),
                restart_ms: u32_at(input, 2),
            };
            let mut w = LinkWatch::new();
            if input[3].int() != 0 {
                w.reset(Ms32::new(u32_at(input, 4)), u32_at(input, 5));
            }
            input[6..]
                .chunks(3)
                .map(|p| {
                    let a = w.poll(
                        Ms32::new(u32_at(p, 0)),
                        p[1].int() != 0,
                        u32_at(p, 2),
                        &limits,
                    );
                    i(match a {
                        WatchAction::None => 0,
                        WatchAction::Repair => 1,
                        WatchAction::Disconnect => 2,
                        WatchAction::Restart => 3,
                    })
                })
                .collect()
        }
        Kind::Parser => {
            let mut p = EspParser::new();
            let mut out = Vec::new();
            for op in input.chunks(3) {
                if op[0].int() == 0 {
                    p.feed(op[1].bytes(), u32_at(op, 2), |ty, payload| {
                        out.push(i(ty));
                        out.push(b(payload));
                    });
                } else {
                    p.tick(u32_at(op, 2));
                }
            }
            let s = p.stats();
            out.extend([
                i(s.good),
                i(s.bad_crc),
                i(s.bad_header),
                i(s.garbage),
                i(s.stalled),
            ]);
            out
        }
        Kind::InfoPack => {
            let version = [
                input[1].int() as u8,
                input[2].int() as u8,
                input[3].int() as u8,
            ];
            let addr: [u8; 6] = input[8].bytes().try_into().expect("a BD address");
            let (Ok(id), Ok(tag)) = (
                core::str::from_utf8(input[9].bytes()),
                core::str::from_utf8(input[10].bytes()),
            ) else {
                return vec![i(0), b([])]; // not text: the C code refuses it too
            };
            let info = Info {
                build_flags: input[4].int() as u8,
                capabilities: input[5].int() as u16,
                chip: input[6].int() as u8,
                ..Info::new(
                    input[0].int() as u8,
                    version,
                    input[7].int() as u16,
                    addr,
                    id,
                    tag,
                )
            };
            let mut buf = [0u8; INFO_MAX_PAYLOAD_LEN];
            match info_payload(&info, &mut buf) {
                Ok(n) => vec![i(n as u32), b(&buf[..n])],
                Err(_) => vec![i(0), b([])],
            }
        }
        Kind::PaceFn => input
            .chunks(PACE_FN_IN)
            .map(|op| {
                let (a, b, c, d) = (u32_at(op, 1), u32_at(op, 2), u32_at(op, 3), u32_at(op, 4));
                let (ta, tb) = (Us32::new(a), Us32::new(b));
                i(match op[0].int() {
                    PACE_GAP_WAIT => pace::gap_wait_us(ta, tb, c),
                    PACE_ARRIVAL_WAIT => pace::arrival_wait_us(ta, tb, c, d, op[5].int() != 0),
                    PACE_TICK_DUE => pace::tick_due(ta, b).get(),
                    PACE_TICK_WAIT => pace::tick_wait_us(ta, tb),
                    PACE_TICK_ADVANCE => pace::tick_advance(ta, tb).get(),
                    PACE_HOLD_WAIT => pace::hold_wait_us(op[1].int(), Ms32::new(b)),
                    PACE_MAX_WAIT => pace::max_wait_us(a, b),
                    PACE_GAP_AFTER_REFUSAL => pace::gap_after_refusal(a, b),
                    PACE_GAP_AFTER_GOOD_STREAK => pace::gap_after_good_streak(a, b),
                    _ => pace::period_update(a, b),
                })
            })
            .collect(),
        Kind::PaceBackoff => {
            // the state of the C struct before the first op is all zero: so is `Backoff::new(0)`
            let mut bo = Backoff::new(0);
            let mut out = Vec::new();
            for op in input.chunks(PACE_BACKOFF_IN) {
                let result = match op[0].int() {
                    BACKOFF_RESET => {
                        bo.reset(u32_at(op, 1));
                        false
                    }
                    BACKOFF_REFUSAL => bo.on_refusal(
                        Us32::new(u32_at(op, 1)),
                        Us32::new(u32_at(op, 2)),
                        u32_at(op, 3),
                        u32_at(op, 4),
                    ),
                    _ => bo.recover(Us32::new(u32_at(op, 1)), u32_at(op, 2), u32_at(op, 3)),
                };
                out.extend([
                    i(result),
                    i(bo.gap_ms),
                    i(bo.doubled_at().is_some()),
                    i(bo.doubled_at().map_or(0, Us32::get)),
                    i(bo.quiet_from().is_some()),
                    i(bo.quiet_from().map_or(0, Us32::get)),
                ]);
            }
            out
        }
        Kind::PaceAlign => {
            let mut al = Align::new();
            let mut out = Vec::new();
            for op in input.chunks(PACE_ALIGN_IN) {
                let wait = if op[0].int() == ALIGN_DISARM {
                    al.disarm();
                    0
                } else {
                    al.wait_us(
                        Us32::new(u32_at(op, 1)),
                        Us32::new(u32_at(op, 2)),
                        u32_at(op, 3),
                        u32_at(op, 4),
                        u32_at(op, 5),
                        u32_at(op, 6),
                    )
                };
                let d = al.deferral();
                out.extend([
                    i(wait),
                    i(d.is_some()),
                    i(d.map_or(0, |(frame, _)| frame.get())),
                    i(d.map_or(0, |(_, deadline)| deadline.get())),
                ]);
            }
            out
        }
    }
}

// ---- the pace cases ----
//
// `PaceFn` input: ops of `PACE_FN_IN` observations `[op, a, b, c, d, e]`, output: one integer per op.
//   PACE_GAP_WAIT            gap_wait_us(now = a, last = b, gap_ms = c)
//   PACE_ARRIVAL_WAIT        arrival_wait_us(now = a, last = b, gap_ms = c, keepalive_ms = d, pending = e)
//   PACE_TICK_DUE            tick_due(prev = a, gap_ms = b)
//   PACE_TICK_WAIT           tick_wait_us(due = a, now = b)
//   PACE_TICK_ADVANCE        tick_advance(due = a, now = b)
//   PACE_HOLD_WAIT           hold_wait_us(now_us = a as i64, hold_until_ms = b)
//   PACE_MAX_WAIT            max_wait_us(a, b)
//   PACE_GAP_AFTER_REFUSAL   gap_after_refusal(gap = a, max = b)
//   PACE_GAP_AFTER_GOOD_STREAK  gap_after_good_streak(gap = a, floor = b)
//   anything else            period_update(period = a, dt = b)
// `PaceBackoff` input: ops of `PACE_BACKOFF_IN` `[op, a, b, c, d]` on one back-off that starts zeroed;
//   BACKOFF_RESET reset(floor = a); BACKOFF_REFUSAL on_refusal(call = a, now = b, max = c, window = d);
//   anything else recover(now = a, floor = b, recover_ms = c).
//   Output per op: result, gap_ms, has_doubling, doubled_at (0 without), has_quiet, quiet_from (0 without).
// `PaceAlign` input: ops of `PACE_ALIGN_IN` `[op, now, arrival, period, min_age, max_defer, settle]` on
//   one `pace_align_t` that starts zeroed; ALIGN_DISARM clears `armed`, anything else asks for the wait.
//   Output per op: wait, armed, frame (0 unarmed), deadline (0 unarmed).
pub const PACE_FN_IN: usize = 6;
pub const PACE_BACKOFF_IN: usize = 5;
pub const PACE_ALIGN_IN: usize = 7;
pub const PACE_GAP_WAIT: i64 = 0;
pub const PACE_ARRIVAL_WAIT: i64 = 1;
pub const PACE_TICK_DUE: i64 = 2;
pub const PACE_TICK_WAIT: i64 = 3;
pub const PACE_TICK_ADVANCE: i64 = 4;
pub const PACE_HOLD_WAIT: i64 = 5;
pub const PACE_MAX_WAIT: i64 = 6;
pub const PACE_GAP_AFTER_REFUSAL: i64 = 7;
pub const PACE_GAP_AFTER_GOOD_STREAK: i64 = 8;
pub const PACE_PERIOD_UPDATE: i64 = 9;
pub const BACKOFF_RESET: i64 = 0;
pub const BACKOFF_REFUSAL: i64 = 1;
pub const BACKOFF_RECOVER: i64 = 2;
pub const ALIGN_WAIT: i64 = 0;
pub const ALIGN_DISARM: i64 = 1;

/// Bytes the SPI read cases compare: a clamped read never touches the tail.
pub const SPI_BUF: usize = 40;

/// Input: `[B addr, (I report_id, B data, B in45, I timer, I now_ms)*]`. A report id of 0x100 is a
/// session reset. Output per step: 2 + 15 observations, see `STEP_OUT`.
pub const STEP_IN: usize = 5;
pub const STEP_OUT: usize = 17;

fn report_session(input: &[Obs]) -> Vec<Obs> {
    let addr: [u8; 6] = input[0].bytes().try_into().expect("a BD address");
    let mut pro = Pro::new(addr, &Tunables::DEFAULT);
    pro.session_reset();
    let mut out = Vec::new();
    for step in input[1..].chunks(STEP_IN) {
        let report_id = step[0].int();
        let now = Ms32::new(u32_at(step, 4));
        let res = if report_id == 0x100 {
            pro.session_reset();
            None
        } else {
            Some(pro.handle_output(
                report_id as u8,
                step[1].bytes(),
                &pro_input(step[2].bytes()),
                step[3].int() as u8,
                now,
            ))
        };
        let (has_reply, reply_id, reply, rumble_changed, rumble, lights, disc, sub) = match &res {
            Some(r) => (
                r.has_reply,
                r.reply_id,
                r.reply,
                r.rumble_changed,
                r.rumble,
                r.lights_changed,
                r.request_disconnect,
                r.subcommand.map_or(-1, i64::from),
            ),
            None => (false, 0, [0; REPORT_LEN], false, [0; 8], false, false, -1),
        };
        out.extend([
            i(has_reply),
            i(reply_id),
            b(reply),
            i(rumble_changed),
            b(rumble),
            i(lights),
            i(disc),
            i(sub),
            i(pro.mode),
            i(pro.mode_set_ms.get()),
            i(pro.player_lights),
            i(pro.lights_set),
            i(pro.imu_enabled),
            i(pro.vibration_enabled),
            i(pro.rumble_valid),
            i(pro.streaming_ready(now)),
            i(pro.streaming_ready(now.after(2000))),
        ]);
    }
    out
}
