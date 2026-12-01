//! The C side of every case kind: the same input observations in, the same output observations out as
//! `common::rust_eval`. The only `unsafe` of the crate lives here (test code, `probe.c` underneath).
//!
//! The C modules keep state in globals (the SPI image, the `pro_report` session, the parser, the
//! queue, the watchdog), so every evaluation holds one lock.
#![allow(unsafe_code, dead_code)]

use std::sync::Mutex;

use crate::common::{
    b, i, Kind, Obs, ALIGN_DISARM, BACKOFF_REFUSAL, BACKOFF_RESET, PACE_ALIGN_IN, PACE_BACKOFF_IN,
    PACE_FN_IN, SPI_BUF, STEP_IN,
};

extern "C" {
    fn c_defaults(out: *mut u32) -> usize;
    fn c_neutral_input(out45: *mut u8);
    fn c_crc8(data: *const u8, len: usize) -> u8;
    fn c_rtcfg_apply(input: *const u32, out: *mut u32);
    fn c_rtcfg_sanitize(input: *const u32, out: *mut u32);
    fn c_build_full(
        in45: *const u8,
        timer: u8,
        elapsed_us: u32,
        gyro_mode: u8,
        imu_enabled: i32,
        out: *mut u8,
    );
    fn c_elapsed_us(now_us: u32, last_sent_us: u32, nominal_us: u32) -> u32;
    fn c_session_init(addr: *const u8);
    fn c_session_reset();
    fn c_session_step(
        report_id: u8,
        data: *const u8,
        len: usize,
        in45: *const u8,
        timer: u8,
        now_ms: u32,
        ints: *mut u32,
        reply: *mut u8,
        rumble: *mut u8,
    );
    fn c_spi_read(addr: u32, len: u8, out: *mut u8);
    fn c_stats_pack(
        accepted: u32,
        refused: u32,
        inputs: u32,
        wait_n: u32,
        wait_sum: u64,
        wait_max: u32,
        done_n: u32,
        done_sum: u64,
        done_max: u32,
        ctx: *const u32,
        out: *mut u8,
    );
    fn c_txq_reset();
    fn c_txq_push(t: u32, is_stream: i32);
    fn c_txq_pop(t: *mut u32, is_stream: *mut i32) -> i32;
    fn c_txq_unpush() -> i32;
    fn c_txq_count() -> u32;
    fn c_watch_zero();
    fn c_watch_reset(now_ms: u32, accepted: u32);
    fn c_watch_poll(
        now_ms: u32,
        linked: i32,
        accepted: u32,
        repair_ms: u32,
        disconnect_ms: u32,
        restart_ms: u32,
    ) -> u32;
    fn c_pace_fn(op: u32, a: i64, b: i64, c: i64, d: i64, e: i64) -> u32;
    fn c_backoff_zero();
    fn c_backoff_reset(floor_ms: u32);
    fn c_backoff_refusal(call_us: u32, now_us: u32, max_ms: u32, window_ms: u32) -> i32;
    fn c_backoff_recover(now_us: u32, floor_ms: u32, recover_ms: u32) -> i32;
    fn c_backoff_state(out: *mut u32);
    fn c_align_zero();
    fn c_align_wait(
        now_us: u32,
        arrival_us: u32,
        period_us: u32,
        min_age_us: u32,
        max_defer_us: u32,
        settle_us: u32,
    ) -> u32;
    fn c_align_disarm();
    fn c_align_state(out: *mut u32);
    fn c_parser_reset();
    fn c_parser_feed(data: *const u8, len: usize, now_ms: u32);
    fn c_parser_tick(now_ms: u32);
    fn c_parser_events(out: *mut u8, cap: usize) -> usize;
    fn c_parser_stats(out: *mut u32);
    fn c_info_pack(
        implementation: u8,
        version: *const u8,
        build_flags: u8,
        capabilities: u16,
        chip: u8,
        chip_revision: u16,
        bd_addr: *const u8,
        board_id: *const std::ffi::c_char,
        build_tag: *const std::ffi::c_char,
        out: *mut u8,
    ) -> usize;
}

static C_LOCK: Mutex<()> = Mutex::new(());

fn u32_at(input: &[Obs], at: usize) -> u32 {
    input[at].int() as u32
}

/// `pro_input_neutral` of the C code, as an INPUT payload.
pub fn c_neutral_payload() -> [u8; 45] {
    let _guard = C_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = [0u8; 45];
    // SAFETY: `out` is the 45 bytes `c_neutral_input` writes.
    unsafe { c_neutral_input(out.as_mut_ptr()) };
    out
}

/// Evaluate a case with the C modules.
pub fn c_eval(kind: Kind, input: &[Obs]) -> Vec<Obs> {
    let _guard = C_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: every pointer below points to a live buffer of the size the C function documents
    // (see probe.c); the calls are serialised by C_LOCK because the C code keeps global state.
    unsafe {
        match kind {
            Kind::Defaults => {
                let mut out = [0u32; 64];
                let n = c_defaults(out.as_mut_ptr());
                out[..n].iter().map(|&v| i(v)).collect()
            }
            Kind::Crc8 => {
                let d = input[0].bytes();
                vec![i(c_crc8(d.as_ptr(), d.len()))]
            }
            Kind::RtcfgApply => {
                let inp: Vec<u32> = (0..6).map(|k| u32_at(input, k)).collect();
                let mut out = [0u32; 8];
                c_rtcfg_apply(inp.as_ptr(), out.as_mut_ptr());
                out.iter().map(|&v| i(v)).collect()
            }
            Kind::RtcfgSanitize => {
                let inp: Vec<u32> = (0..4).map(|k| u32_at(input, k)).collect();
                let mut out = [0u32; 4];
                c_rtcfg_sanitize(inp.as_ptr(), out.as_mut_ptr());
                out.iter().map(|&v| i(v)).collect()
            }
            Kind::ReportBuild => {
                let mut out = [0xEEu8; 48];
                c_build_full(
                    input[0].bytes().as_ptr(),
                    input[1].int() as u8,
                    u32_at(input, 2),
                    input[3].int() as u8,
                    input[4].int() as i32,
                    out.as_mut_ptr(),
                );
                vec![b(out)]
            }
            Kind::ReportElapsed => vec![i(c_elapsed_us(
                u32_at(input, 0),
                u32_at(input, 1),
                u32_at(input, 2),
            ))],
            Kind::ReportSession => {
                c_session_init(input[0].bytes().as_ptr());
                let mut out = Vec::new();
                for step in input[1..].chunks(STEP_IN) {
                    let id = step[0].int();
                    let now = u32_at(step, 4);
                    let mut ints = [0u32; 15];
                    let mut reply = [0u8; 48];
                    let mut rumble = [0u8; 8];
                    if id == 0x100 {
                        c_session_reset();
                        // The state after a reset, read through a step that does nothing: an output
                        // report of an unknown id (0xFF) changes no state and gives an empty result.
                        c_session_step(
                            0xFF,
                            [0u8; 0].as_ptr(),
                            0,
                            step[2].bytes().as_ptr(),
                            0,
                            now,
                            ints.as_mut_ptr(),
                            reply.as_mut_ptr(),
                            rumble.as_mut_ptr(),
                        );
                    } else {
                        let data = step[1].bytes();
                        c_session_step(
                            id as u8,
                            data.as_ptr(),
                            data.len(),
                            step[2].bytes().as_ptr(),
                            step[3].int() as u8,
                            now,
                            ints.as_mut_ptr(),
                            reply.as_mut_ptr(),
                            rumble.as_mut_ptr(),
                        );
                    }
                    out.extend([
                        i(ints[0]),
                        i(ints[1]),
                        b(reply),
                        i(ints[2]),
                        b(rumble),
                        i(ints[3]),
                        i(ints[4]),
                        i(ints[5] as i32),
                    ]);
                    out.extend(ints[6..].iter().map(|&v| i(v)));
                }
                out
            }
            Kind::SpiRead => {
                c_session_init(input[0].bytes().as_ptr());
                input[1..]
                    .chunks(2)
                    .map(|r| {
                        let mut out = [0xEEu8; SPI_BUF];
                        c_spi_read(u32_at(r, 0), r[1].int() as u8, out.as_mut_ptr());
                        b(out)
                    })
                    .collect()
            }
            Kind::StatsPack => {
                let ctx: Vec<u32> = (9..15).map(|k| u32_at(input, k)).collect();
                let mut out = [0u8; 26];
                c_stats_pack(
                    u32_at(input, 0),
                    u32_at(input, 1),
                    u32_at(input, 2),
                    u32_at(input, 3),
                    input[4].int() as u64,
                    u32_at(input, 5),
                    u32_at(input, 6),
                    input[7].int() as u64,
                    u32_at(input, 8),
                    ctx.as_ptr(),
                    out.as_mut_ptr(),
                );
                vec![b(out)]
            }
            Kind::Txq => {
                c_txq_reset();
                let mut out = Vec::new();
                for op in input.chunks(3) {
                    match op[0].int() {
                        0 => {
                            c_txq_reset();
                            out.extend([i(1), i(0), i(0)]);
                        }
                        1 => {
                            c_txq_push(u32_at(op, 1), op[2].int() as i32);
                            out.extend([i(1), i(0), i(0)]);
                        }
                        2 => {
                            let (mut t, mut s) = (0u32, 0i32);
                            if c_txq_pop(&mut t, &mut s) != 0 {
                                out.extend([i(1), i(t), i(s)]);
                            } else {
                                out.extend([i(0), i(0), i(0)]);
                            }
                        }
                        _ => out.extend([i(c_txq_unpush()), i(0), i(0)]),
                    }
                    out.push(i(c_txq_count()));
                }
                out
            }
            Kind::Watch => {
                c_watch_zero();
                if input[3].int() != 0 {
                    c_watch_reset(u32_at(input, 4), u32_at(input, 5));
                }
                input[6..]
                    .chunks(3)
                    .map(|p| {
                        i(c_watch_poll(
                            u32_at(p, 0),
                            p[1].int() as i32,
                            u32_at(p, 2),
                            u32_at(input, 0),
                            u32_at(input, 1),
                            u32_at(input, 2),
                        ))
                    })
                    .collect()
            }
            Kind::Parser => {
                c_parser_reset();
                for op in input.chunks(3) {
                    if op[0].int() == 0 {
                        let d = op[1].bytes();
                        c_parser_feed(d.as_ptr(), d.len(), u32_at(op, 2));
                    } else {
                        c_parser_tick(u32_at(op, 2));
                    }
                }
                let mut events = vec![0u8; 65536];
                let n = c_parser_events(events.as_mut_ptr(), events.len());
                let mut out = Vec::new();
                let mut at = 0;
                while at < n {
                    let (ty, len) = (events[at], usize::from(events[at + 1]));
                    out.push(i(ty));
                    out.push(b(&events[at + 2..at + 2 + len]));
                    at += 2 + len;
                }
                let mut stats = [0u32; 5];
                c_parser_stats(stats.as_mut_ptr());
                out.extend(stats.iter().map(|&v| i(v)));
                out
            }
            Kind::InfoPack => {
                let version = [
                    input[1].int() as u8,
                    input[2].int() as u8,
                    input[3].int() as u8,
                ];
                let cstr = |bytes: &[u8]| {
                    let mut v = bytes.to_vec();
                    v.push(0);
                    v
                };
                let (id, tag) = (cstr(input[9].bytes()), cstr(input[10].bytes()));
                let mut out = [0u8; 84];
                let n = c_info_pack(
                    input[0].int() as u8,
                    version.as_ptr(),
                    input[4].int() as u8,
                    input[5].int() as u16,
                    input[6].int() as u8,
                    input[7].int() as u16,
                    input[8].bytes().as_ptr(),
                    id.as_ptr().cast(),
                    tag.as_ptr().cast(),
                    out.as_mut_ptr(),
                );
                vec![i(n as u32), b(&out[..n])]
            }
            Kind::PaceFn => input
                .chunks(PACE_FN_IN)
                .map(|op| {
                    let v = |k: usize| op[k].int();
                    i(c_pace_fn(op[0].int() as u32, v(1), v(2), v(3), v(4), v(5)))
                })
                .collect(),
            Kind::PaceBackoff => {
                c_backoff_zero();
                let mut out = Vec::new();
                for op in input.chunks(PACE_BACKOFF_IN) {
                    let result = match op[0].int() {
                        BACKOFF_RESET => {
                            c_backoff_reset(u32_at(op, 1));
                            0
                        }
                        BACKOFF_REFUSAL => c_backoff_refusal(
                            u32_at(op, 1),
                            u32_at(op, 2),
                            u32_at(op, 3),
                            u32_at(op, 4),
                        ),
                        _ => c_backoff_recover(u32_at(op, 1), u32_at(op, 2), u32_at(op, 3)),
                    };
                    let mut st = [0u32; 5];
                    c_backoff_state(st.as_mut_ptr());
                    out.push(i(result));
                    out.extend(st.iter().map(|&v| i(v)));
                }
                out
            }
            Kind::PaceAlign => {
                c_align_zero();
                let mut out = Vec::new();
                for op in input.chunks(PACE_ALIGN_IN) {
                    let wait = if op[0].int() == ALIGN_DISARM {
                        c_align_disarm();
                        0
                    } else {
                        c_align_wait(
                            u32_at(op, 1),
                            u32_at(op, 2),
                            u32_at(op, 3),
                            u32_at(op, 4),
                            u32_at(op, 5),
                            u32_at(op, 6),
                        )
                    };
                    let mut st = [0u32; 3];
                    c_align_state(st.as_mut_ptr());
                    out.push(i(wait));
                    out.extend(st.iter().map(|&v| i(v)));
                }
                out
            }
        }
    }
}
