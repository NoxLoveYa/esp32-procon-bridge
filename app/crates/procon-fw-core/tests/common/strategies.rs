//! proptest strategies for every [`Kind`]: the inputs of the differential tests (`tests/c_parity`) and,
//! drawn with a fixed seed, of the fixtures (`examples/freeze-c.rs`).
#![allow(dead_code)]

use procon_fw_core::pace::{Align, Backoff};
use procon_fw_core::time::Us32;
use proptest::collection::vec;
use proptest::prelude::*;

use crate::common::{b, i, Kind, Obs, STEP_IN};

/// Cases per property. The proptest config of every property reads this one constant, and
/// `c_parity` asserts it.
pub const CASES: u32 = 10_000;

fn u8_any() -> impl Strategy<Value = u8> {
    prop_oneof![8 => any::<u8>(), 1 => Just(0u8), 1 => Just(0xFFu8)]
}

/// Mostly small, sometimes anything: values near the edges of the CONFIG ranges and the u16 limits.
fn u16_edgy() -> impl Strategy<Value = u16> {
    prop_oneof![
        6 => 0u16..=130,
        1 => any::<u16>(),
        1 => prop::sample::select(vec![0u16, 1, 2, 3, 100, 101, 255, 256, 257, 0x7FFF, 0xFFFF]),
    ]
}

/// A u32 clock reading: mostly random, some near the wrap.
fn clock32() -> impl Strategy<Value = u32> {
    prop_oneof![
        4 => any::<u32>(),
        2 => 0u32..100_000,
        2 => (0u32..100_000).prop_map(|d| u32::MAX - d),
    ]
}

fn bytes(len: usize) -> impl Strategy<Value = Vec<u8>> {
    vec(any::<u8>(), len)
}

/// An INPUT payload: random, or with a plausible IMU (small values around rest) and sticks.
fn input45() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        3 => bytes(45),
        2 => (bytes(9), vec(any::<i16>(), 18)).prop_map(|(mut head, imu)| {
            for v in imu {
                head.extend_from_slice(&v.to_le_bytes());
            }
            head
        }),
        2 => (bytes(9), vec(-3000i16..3000, 18)).prop_map(|(mut head, imu)| {
            for v in imu {
                head.extend_from_slice(&v.to_le_bytes());
            }
            head
        }),
    ]
}

fn addr6() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        4 => bytes(6),
        1 => (any::<u8>(), any::<u8>(), any::<u8>()).prop_map(|(x, y, z)| vec![0x7C, 0xBB, 0x8A, x, y, z]),
    ]
}

fn rtcfg_apply() -> impl Strategy<Value = Vec<Obs>> {
    let key = prop_oneof![
        6 => prop::sample::select(vec![0u8, 1, 2, 3, 4, 5, 0x7F, 0xFE, 0xFF]),
        1 => any::<u8>(),
    ];
    (u16_edgy(), 0u8..=4, 0u8..=4, 0u8..=4, key, u16_edgy())
        .prop_map(|(g, m, y, s, k, v)| vec![i(g), i(m), i(y), i(s), i(k), i(v)])
}

fn rtcfg_sanitize() -> impl Strategy<Value = Vec<Obs>> {
    (u16_edgy(), u8_any(), u8_any(), u8_any()).prop_map(|(g, m, y, s)| vec![i(g), i(m), i(y), i(s)])
}

fn report_build() -> impl Strategy<Value = Vec<Obs>> {
    let elapsed = prop_oneof![
        3 => 0u32..200_000,
        2 => prop::sample::select(vec![0u32, 1, 14_999, 15_000, 15_001, 30_000, 66_000, 99_999, 100_000, 250_000]),
        1 => any::<u32>(),
    ];
    let gyro_mode = prop_oneof![6 => 0u8..=2, 1 => any::<u8>()];
    (input45(), any::<u8>(), elapsed, gyro_mode, any::<bool>())
        .prop_map(|(inp, t, e, m, imu)| vec![b(inp), i(t), i(e), i(m), i(imu)])
}

fn report_elapsed() -> impl Strategy<Value = Vec<Obs>> {
    let last = prop_oneof![1 => Just(0u32), 6 => clock32()];
    let near = prop_oneof![1 => Just(0u32), 6 => 0u32..200_000];
    (clock32(), last, near, 0u32..500_000).prop_map(|(now, last, near, nominal)| {
        // half the cases put `now` close behind or ahead of `last`, where the cap and the wrap matter
        let now = if near.is_multiple_of(2) {
            last.wrapping_add(near.wrapping_mul(3))
        } else {
            now
        };
        vec![i(now), i(last), i(nominal)]
    })
}

/// One step of a session: an output report 0x01 (a subcommand), 0x10 (rumble only), something
/// foreign, a short one, or a session reset (id 0x100).
fn step() -> impl Strategy<Value = (i64, Vec<u8>)> {
    let sub = prop_oneof![
        10 => prop::sample::select(vec![
            0x00u8, 0x01, 0x02, 0x03, 0x04, 0x06, 0x07, 0x08, 0x10, 0x11, 0x12, 0x20, 0x21, 0x22, 0x24, 0x25,
            0x28, 0x29, 0x2B, 0x30, 0x31, 0x38, 0x40, 0x41, 0x42, 0x43, 0x48, 0x50, 0x51, 0x52,
        ]),
        1 => any::<u8>(),
    ];
    let rumble = prop::sample::select(vec![
        [0x00u8, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40],
        [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x41],
        [0x80, 0x00, 0x40, 0x40, 0x80, 0x00, 0x40, 0x40],
    ]);
    let args = prop_oneof![
        3 => vec(any::<u8>(), 0..8),
        2 => vec(0u8..4, 0..4),
        // SPI read: address, size
        2 => (prop_oneof![Just(0x6000u32), Just(0x6050), Just(0x603D), Just(0x8010), any::<u32>()], any::<u8>())
            .prop_map(|(a, n)| { let mut v = a.to_le_bytes().to_vec(); v.push(n); v }),
    ];
    let report01 = (any::<u8>(), rumble.clone(), sub, args).prop_map(|(n, r, s, a)| {
        let mut d = vec![n];
        d.extend_from_slice(&r);
        d.push(s);
        d.extend(a);
        (0x01i64, d)
    });
    let report10 = (any::<u8>(), rumble).prop_map(|(n, r)| {
        let mut d = vec![n];
        d.extend_from_slice(&r);
        (0x10i64, d)
    });
    let odd = (
        prop::sample::select(vec![0x00i64, 0x11, 0x21, 0x30, 0xFF]),
        vec(any::<u8>(), 0..24),
    );
    let short = (
        prop::sample::select(vec![0x01i64, 0x10]),
        vec(any::<u8>(), 0..9),
    );
    prop_oneof![
        12 => report01,
        3 => report10,
        1 => odd,
        1 => short,
        1 => Just((0x100i64, Vec::new())),
    ]
}

fn report_session() -> impl Strategy<Value = Vec<Obs>> {
    // `now` grows in steps that straddle the 2000 ms handshake limit
    let steps = vec((step(), input45(), any::<u8>(), 0u32..1200), 1..40);
    (addr6(), clock32(), steps).prop_map(|(addr, start, steps)| {
        let mut out = vec![b(addr)];
        let mut now = start;
        for ((id, data), inp, timer, dt) in steps {
            now = now.wrapping_add(dt);
            out.extend([i(id), b(data), b(inp), i(timer), i(now)]);
        }
        debug_assert_eq!((out.len() - 1) % STEP_IN, 0);
        out
    })
}

fn spi_read() -> impl Strategy<Value = Vec<Obs>> {
    let addr = prop_oneof![
        6 => 0x5FF0u32..0x6110,
        3 => 0x7FF0u32..0x8050,
        2 => any::<u32>(),
        1 => (0u32..40).prop_map(|d| u32::MAX - d),
    ];
    let len = prop_oneof![8 => 0u8..40, 1 => any::<u8>()];
    (addr6(), vec((addr, len), 1..24)).prop_map(|(a, reads)| {
        let mut out = vec![b(a)];
        for (ad, n) in reads {
            out.extend([i(ad), i(n)]);
        }
        out
    })
}

fn counter() -> impl Strategy<Value = u32> {
    prop_oneof![5 => 0u32..2000, 2 => any::<u32>(), 1 => Just(65_535u32), 1 => Just(65_536u32)]
}

fn sum64() -> impl Strategy<Value = u64> {
    prop_oneof![5 => 0u64..10_000_000, 3 => 0u64..(1u64 << 50), 1 => Just(0u64)]
}

fn stats_pack() -> impl Strategy<Value = Vec<Obs>> {
    let head = (
        counter(),
        counter(),
        counter(),
        counter(),
        sum64(),
        counter(),
        counter(),
        sum64(),
        counter(),
    );
    let ctx = (
        any::<u16>(),
        u16_edgy(),
        0u16..3,
        0u16..4,
        0u16..3,
        u16_edgy(),
    );
    (head, ctx).prop_map(|((a, r, n, wn, ws, wm, dn, ds, dm), (s, g, m, y, q, e))| {
        vec![
            i(a),
            i(r),
            i(n),
            i(wn),
            i(ws as i64),
            i(wm),
            i(dn),
            i(ds as i64),
            i(dm),
            i(s),
            i(g),
            i(m),
            i(y),
            i(q),
            i(e),
        ]
    })
}

fn txq() -> impl Strategy<Value = Vec<Obs>> {
    // push heavy, so the queue fills past its capacity of 16
    let op = (
        prop_oneof![1 => Just(0i64), 8 => Just(1i64), 5 => Just(2i64), 2 => Just(3i64)],
        any::<u32>(),
        any::<bool>(),
    );
    vec(op, 1..120).prop_map(|ops| {
        ops.into_iter()
            .flat_map(|(k, t, s)| [i(k), i(t), i(s)])
            .collect()
    })
}

fn watch() -> impl Strategy<Value = Vec<Obs>> {
    let limits = prop_oneof![
        4 => Just((1500u32, 2500u32, 4500u32)),
        2 => Just((1500u32, 3500u32, 7000u32)),
        2 => (100u32..3000, 100u32..6000, 100u32..9000),
    ];
    // accepted grows by `rate` per poll: 0 = stuck, 1..9 = a trickle, 10+ = healthy
    let poll = (
        prop_oneof![3 => 100u32..400, 1 => 400u32..5000],
        0u32..4,
        prop_oneof![4 => 0u32..4, 3 => 4u32..40],
    );
    (
        limits,
        any::<bool>(),
        clock32(),
        any::<u32>(),
        vec(poll, 1..160),
    )
        .prop_map(|((r, d, s), reset, start, acc0, polls)| {
            let mut out = vec![i(r), i(d), i(s), i(reset), i(start), i(acc0)];
            let (mut now, mut acc) = (start, acc0);
            for (dt, link, rate) in polls {
                now = now.wrapping_add(dt);
                acc = acc.wrapping_add(rate);
                // `link == 0` is a link-down poll; the rest are linked
                out.extend([i(now), i(link != 0), i(acc)]);
            }
            out
        })
}

/// A valid frame of the PC -> ESP32 direction, an ESP32 -> PC frame (rejected), or noise.
fn frame_bytes() -> impl Strategy<Value = Vec<u8>> {
    let valid = prop_oneof![
        (Just(0x10u8), bytes(45)),
        (Just(0x11u8), bytes(1)),
        (Just(0x12u8), bytes(4)),
        (Just(0x13u8), bytes(3)),
    ];
    let foreign = prop_oneof![
        (Just(0x24u8), bytes(8)),
        (Just(0x23u8), bytes(26)),
        (Just(0x20u8), bytes(8)),
        (any::<u8>(), vec(any::<u8>(), 0..50)),
        (Just(0x12u8), bytes(3)),
        (Just(0x13u8), bytes(2)),
    ];
    let ty_payload = prop_oneof![8 => valid, 3 => foreign];
    (ty_payload, 0u8..10).prop_map(|((ty, payload), damage)| {
        let mut f = vec![0xA5, 0x5A, ty, payload.len() as u8];
        f.extend_from_slice(&payload);
        let crc = procon_protocol::crc8(&f[2..]);
        f.push(if damage == 0 { crc ^ 0x5A } else { crc });
        if damage == 1 {
            f.truncate(f.len() - 1 - (payload.len() % 3)); // a cut frame
        }
        f
    })
}

fn noise() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        2 => vec(any::<u8>(), 0..30),
        1 => Just(b"ets Jun  8 2016 00:22:57\r\nrst:0x1 (POWERON_RESET),boot:0x13\r\n".to_vec()),
        1 => Just(vec![0xA5, 0xA5, 0x5A]),
        1 => Just(vec![0xA5]),
    ]
}

fn parser() -> impl Strategy<Value = Vec<Obs>> {
    // a stream of frames and noise, cut into feeds at random points, with ticks in between
    let piece = prop_oneof![5 => frame_bytes(), 2 => noise()];
    (
        vec(piece, 1..14),
        vec(0usize..40, 1..12),
        vec(prop_oneof![3 => 0u32..20, 1 => 40u32..90], 1..40),
    )
        .prop_map(|(pieces, cuts, gaps)| {
            let stream: Vec<u8> = pieces.concat();
            let mut out = Vec::new();
            let (mut at, mut now) = (0usize, 0u32);
            let mut k = 0usize;
            while at < stream.len() {
                let take = cuts[k % cuts.len()].max(1).min(stream.len() - at);
                now = now.wrapping_add(gaps[k % gaps.len()]);
                out.extend([i(0), b(&stream[at..at + take]), i(now)]);
                at += take;
                k += 1;
                if k.is_multiple_of(3) {
                    now = now.wrapping_add(gaps[(k + 1) % gaps.len()]);
                    out.extend([i(1), b([]), i(now)]);
                }
            }
            out.extend([i(1), b([]), i(now.wrapping_add(100))]);
            out
        })
}

fn crc8() -> impl Strategy<Value = Vec<Obs>> {
    vec(any::<u8>(), 0..300).prop_map(|d| vec![b(d)])
}

/// A board id or build tag as bytes: valid most of the time, damaged now and then. No NUL byte (the
/// C side takes a C string).
fn text(valid: &'static str, max: usize) -> impl Strategy<Value = Vec<u8>> {
    let ok = vec(prop::sample::select(valid.as_bytes().to_vec()), 0..=max);
    let any_nonzero = vec(1u8..=255, 0..=max + 2);
    let long = vec(
        prop::sample::select(valid.as_bytes().to_vec()),
        (max + 1)..=(max + 3),
    );
    prop_oneof![6 => ok, 2 => any_nonzero, 1 => long]
}

fn info_pack() -> impl Strategy<Value = Vec<Obs>> {
    let board = text("abcdefghijklmnopqrstuvwxyz0123456789-", 32);
    let tag = text("0123456789abcdef-dirtyDIRTY .:~_!#", 32);
    (
        (any::<u8>(), any::<u8>(), any::<u8>(), any::<u8>()),
        prop_oneof![5 => 0u8..4, 1 => any::<u8>()],
        prop_oneof![5 => 0u16..8, 1 => any::<u16>()],
        (any::<u8>(), any::<u16>(), bytes(6)),
        board,
        tag,
    )
        .prop_map(
            |((imp, v0, v1, v2), flags, caps, (chip, rev, addr), board, tag)| {
                vec![
                    i(imp),
                    i(v0),
                    i(v1),
                    i(v2),
                    i(flags),
                    i(caps),
                    i(chip),
                    i(rev),
                    b(addr),
                    b(board),
                    b(tag),
                ]
            },
        )
}

// ---- pace ----
//
// The comparisons of `pace.c` are on the edge of a threshold (`elapsed >= gap`, `age < min_age`,
// `since < window`), on a signed difference of two clocks (`(int32_t)(a - b) < 0`), and on the
// wrap of a 32-bit clock. Random inputs almost never land exactly on those edges, so every value
// that matters is drawn as "a threshold plus -1, 0 or +1" most of the time (`edge`), and the walks
// of the stateful kinds put the next call exactly on the deadline or window the state under test
// has just set (they follow the state with the Rust implementation; the comparison with C is still
// of the outputs of both sides).

/// A selector for `edge`: which kind of offset, and a random number for it.
fn edge_sel() -> impl Strategy<Value = (u8, u32)> {
    (
        prop_oneof![8 => 0u8..3, 2 => Just(3u8), 1 => Just(4u8), 1 => Just(5u8)],
        any::<u32>(),
    )
}

/// `threshold` shifted by an offset the selector picks: -1, 0 or +1 (edge of the comparison), a
/// few tens of thousands of microseconds either way, one of the 32-bit extremes (the half range of
/// a signed difference, the wrap), or anything.
fn edge(threshold: u32, (sel, r): (u8, u32)) -> u32 {
    const SPECIAL: [u32; 7] = [
        0,
        1,
        0x7FFF_FFFF,
        0x8000_0000,
        0x8000_0001,
        u32::MAX,
        u32::MAX - 1,
    ];
    match sel {
        0 => threshold.wrapping_sub(1),
        1 => threshold,
        2 => threshold.wrapping_add(1),
        3 => threshold.wrapping_add((r % 60_001).wrapping_sub(30_000)),
        4 => SPECIAL[r as usize % SPECIAL.len()],
        _ => r,
    }
}

/// A clock step: usually a little, now and then ms, a second or two, or a lot.
fn small_step((sel, r): (u8, u32)) -> u32 {
    match sel {
        0..=2 => r % 2000,
        3 => (r % 500) * 1000,
        4 => r % 2_000_000,
        _ => r,
    }
}

/// A gap in ms: the usual ones, the edges of the CONFIG range, and values whose `* 1000` wraps.
fn pace_gap_ms() -> impl Strategy<Value = u32> {
    prop_oneof![
        8 => 1u32..=130,
        2 => prop::sample::select(vec![0u32, 4, 6, 8, 15, 100, 1000]),
        1 => any::<u32>(),
        1 => prop::sample::select(vec![2_147_483u32, 2_147_484, 4_294_967, 4_294_968]),
    ]
}

/// A last-send stamp: 0 ("nothing sent yet") now and then.
fn last_send() -> impl Strategy<Value = u32> {
    prop_oneof![1 => Just(0u32), 1 => 1u32..10, 6 => clock32()]
}

fn any_wait() -> impl Strategy<Value = u32> {
    prop_oneof![
        4 => 0u32..20_000,
        2 => prop::sample::select(vec![0u32, 1, 499, 500, 501, 4000, 19_999, 20_000, 20_001, 0x7FFF_FFFF, 0x8000_0000, u32::MAX]),
        1 => any::<u32>(),
    ]
}

fn pace_fn_op() -> impl Strategy<Value = Vec<Obs>> {
    use crate::common::*;
    let gap_wait = (last_send(), pace_gap_ms(), edge_sel()).prop_map(|(last, gap, e)| {
        let now = last.wrapping_add(edge(gap.wrapping_mul(1000), e));
        vec![i(PACE_GAP_WAIT), i(now), i(last), i(gap), i(0), i(0)]
    });
    let arrival = (
        last_send(),
        pace_gap_ms(),
        prop_oneof![4 => 1u32..40, 2 => pace_gap_ms()],
        any::<bool>(),
        edge_sel(),
    )
        .prop_map(|(last, gap, keepalive, pending, e)| {
            let span = if pending || keepalive < gap {
                gap
            } else {
                keepalive
            };
            let now = last.wrapping_add(edge(span.wrapping_mul(1000), e));
            vec![
                i(PACE_ARRIVAL_WAIT),
                i(now),
                i(last),
                i(gap),
                i(keepalive),
                i(pending),
            ]
        });
    let tick_due = (clock32(), pace_gap_ms())
        .prop_map(|(prev, gap)| vec![i(PACE_TICK_DUE), i(prev), i(gap), i(0), i(0), i(0)]);
    let tick = (any::<bool>(), clock32(), edge_sel()).prop_map(|(advance, due, e)| {
        let now = due.wrapping_add(edge(0, e));
        let op = if advance {
            PACE_TICK_ADVANCE
        } else {
            PACE_TICK_WAIT
        };
        vec![i(op), i(due), i(now), i(0), i(0), i(0)]
    });
    let hold = (
        prop_oneof![
            4 => 0u32..100_000,
            3 => clock32(),
            2 => (0u32..64).prop_map(|d| 0xFFFF_FFC0u32.wrapping_add(d)),
        ],
        0u32..1000,
        prop_oneof![4 => Just(0i64), 1 => Just(1i64), 1 => Just(-1i64), 1 => 0i64..400],
        edge_sel(),
    )
        .prop_map(|(ms, sub, epoch, e)| {
            // a 64-bit microsecond clock: `epoch` turns of the 32-bit millisecond count, or negative
            let now_us = (i64::from(ms) + (epoch << 32)) * 1000 + i64::from(sub);
            let until = ms.wrapping_add(edge(0, e));
            vec![i(PACE_HOLD_WAIT), i(now_us), i(until), i(0), i(0), i(0)]
        });
    let max_wait = (any_wait(), any_wait(), 0u8..3).prop_map(|(a, b, m)| {
        let b = match m {
            0 => b,
            1 => a,
            _ => a.wrapping_add(1),
        };
        vec![i(PACE_MAX_WAIT), i(a), i(b), i(0), i(0), i(0)]
    });
    let after_refusal = (
        prop_oneof![5 => Just(100u32), 2 => 0u32..400, 1 => any::<u32>()],
        0u8..3,
        edge_sel(),
    )
        .prop_map(|(max, at, e)| {
            // the ceiling, half of it (where `gap * 2 > max` flips), or a gap whose double wraps
            let thr = match at {
                0 => max,
                1 => max / 2,
                _ => 0x8000_0000,
            };
            vec![
                i(PACE_GAP_AFTER_REFUSAL),
                i(edge(thr, e)),
                i(max),
                i(0),
                i(0),
                i(0),
            ]
        });
    let after_good = (
        prop_oneof![5 => prop::sample::select(vec![8u32, 6, 12]), 2 => 0u32..130, 1 => any::<u32>()],
        0u32..3,
        edge_sel(),
    )
        .prop_map(|(floor, add, e)| {
            // gap / 2 against the floor: gap = 2 * floor - 1, 2 * floor, 2 * floor + 1, +2
            let gap = edge(floor.wrapping_mul(2).wrapping_add(add), e);
            vec![
                i(PACE_GAP_AFTER_GOOD_STREAK),
                i(gap),
                i(floor),
                i(0),
                i(0),
                i(0),
            ]
        });
    let period = (
        prop_oneof![
            2 => Just(0u32),
            4 => Just(4000u32),
            3 => 1u32..30_000,
            1 => any::<u32>(),
            1 => prop::sample::select(vec![0x7FFF_FFFFu32, 0x8000_0000, u32::MAX]),
        ],
        prop_oneof![
            4 => prop::sample::select(vec![499u32, 500, 501, 19_999, 20_000, 20_001]),
            3 => 0u32..30_000,
            1 => any::<u32>(),
        ],
        0u8..3,
    )
        .prop_map(|(p, dt, near)| {
            // `near` puts the sample at the estimate (no step) or one step of 8 away
            let dt = match near {
                0 => dt,
                1 => p.clamp(500, 20_000),
                _ => p.clamp(500, 20_000).wrapping_add(8),
            };
            vec![i(PACE_PERIOD_UPDATE), i(p), i(dt), i(0), i(0), i(0)]
        });
    prop_oneof![
        3 => gap_wait,
        3 => arrival,
        1 => tick_due,
        3 => tick,
        2 => hold,
        1 => max_wait,
        2 => after_refusal,
        2 => after_good,
        3 => period,
    ]
}

fn pace_fn() -> impl Strategy<Value = Vec<Obs>> {
    vec(pace_fn_op(), 1..16).prop_map(|ops| ops.concat())
}

/// A walk of refusals, recoveries and resets with the clock put on the edges of the doubling
/// window and of the quiet timer the back-off has just set.
fn pace_backoff() -> impl Strategy<Value = Vec<Obs>> {
    use crate::common::*;
    let floor = prop_oneof![
        5 => prop::sample::select(vec![8u32, 6, 12, 1, 15]),
        2 => 1u32..130,
        1 => any::<u32>(),
    ];
    let max = prop_oneof![
        6 => Just(100u32),
        2 => prop::sample::select(vec![1u32, 8, 16, 1000]),
        1 => 1u32..400,
        1 => any::<u32>(),
    ];
    let window = prop_oneof![
        6 => Just(200u32),
        2 => prop::sample::select(vec![0u32, 1, 45]),
        1 => 0u32..1000,
        1 => any::<u32>(),
    ];
    let recover = prop_oneof![
        6 => Just(400u32),
        2 => prop::sample::select(vec![0u32, 1, 45]),
        1 => 1u32..2000,
        1 => any::<u32>(),
    ];
    let step = (
        prop_oneof![1 => Just(0u8), 6 => Just(1u8), 6 => Just(2u8)],
        edge_sel(),
        edge_sel(),
        0u8..3,
        0u8..4,
    );
    (
        (floor, max, window, recover),
        any::<bool>(),
        clock32(),
        vec(step, 1..40),
    )
        .prop_map(
            |((floor, max, window, recover), lead_reset, start, steps)| {
                let mut model = Backoff::new(0);
                let mut out = Vec::new();
                let mut now = start;
                if lead_reset {
                    out.extend([i(BACKOFF_RESET), i(floor), i(0), i(0), i(0)]);
                    model.reset(floor);
                }
                let (window_us, recover_us) =
                    (window.wrapping_mul(1000), recover.wrapping_mul(1000));
                for (kind, tsel, csel, which, how) in steps {
                    // the next time: on the edge of a running timer, or a step on
                    let timer = match (which, model.doubled_at(), model.quiet_from()) {
                        (0, Some(d), _) => Some(d.get().wrapping_add(window_us)),
                        (1, _, Some(q)) => Some(q.get().wrapping_add(recover_us)),
                        _ => None,
                    };
                    now = match timer {
                        Some(t) => t.wrapping_add(edge(0, tsel)),
                        None => now.wrapping_add(small_step(tsel)),
                    };
                    match kind {
                        0 => {
                            let f = floor.wrapping_add(csel.1 % 3);
                            out.extend([i(BACKOFF_RESET), i(f), i(0), i(0), i(0)]);
                            model.reset(f);
                        }
                        1 => {
                            // when the refused send was made: just before, at or around the doubling,
                            // some ms ago
                            let call = match (how, model.doubled_at()) {
                                (0, _) => now,
                                (1, Some(d)) => d.get().wrapping_add(edge(0, csel)),
                                (2, _) => now.wrapping_sub(csel.1 % 2000),
                                _ => now.wrapping_sub((csel.1 % 300) * 1000),
                            };
                            out.extend([i(BACKOFF_REFUSAL), i(call), i(now), i(max), i(window)]);
                            model.on_refusal(Us32::new(call), Us32::new(now), max, window);
                        }
                        _ => {
                            out.extend([i(BACKOFF_RECOVER), i(now), i(floor), i(recover), i(0)]);
                            model.recover(Us32::new(now), floor, recover);
                        }
                    }
                }
                out
            },
        )
}

/// A walk of alignment decisions: new frames whose age sits on the edges of the trigger, of the
/// deferral limit and of the settle margin, and repeat calls for the same frame put on the
/// deadline it armed.
fn pace_align() -> impl Strategy<Value = Vec<Obs>> {
    use crate::common::*;
    let period = prop_oneof![
        5 => Just(4000u32),
        1 => Just(0u32),
        3 => 500u32..20_000,
        1 => any::<u32>(),
    ];
    let min_age = prop_oneof![
        3 => Just(600u32),
        3 => Just(0u32),
        2 => 0u32..5000,
        1 => any::<u32>(),
    ];
    let max_defer = prop_oneof![
        4 => Just(3500u32),
        2 => Just(2000u32),
        1 => Just(0u32),
        2 => 0u32..20_000,
        1 => any::<u32>(),
    ];
    let settle = prop_oneof![
        5 => Just(300u32),
        2 => Just(0u32),
        1 => 0u32..2000,
        1 => any::<u32>(),
    ];
    let step = (
        prop_oneof![5 => Just(0u8), 5 => Just(1u8), 1 => Just(2u8)],
        0u8..9,
        edge_sel(),
        edge_sel(),
    );
    (
        (period, min_age, max_defer, settle),
        clock32(),
        vec(step, 1..40),
    )
        .prop_map(|((period, min_age, max_defer, settle), start, steps)| {
            let mut model = Align::new();
            let mut out = Vec::new();
            let (mut now, mut arrival) = (start, start.wrapping_sub(100));
            let trigger = if min_age != 0 { min_age } else { period / 2 };
            for (kind, base, osel, tsel) in steps {
                if kind == 2 {
                    out.extend([i(ALIGN_DISARM), i(0), i(0), i(0), i(0), i(0), i(0)]);
                    model.disarm();
                    continue;
                }
                let same = kind == 1;
                now = match (same, model.deferral()) {
                    // on the deadline the frame armed
                    (true, Some((_, deadline))) => deadline.get().wrapping_add(edge(0, tsel)),
                    _ => now.wrapping_add(small_step(tsel)),
                };
                if !same {
                    // the age of a new frame: at the trigger, where `period - age` meets the
                    // deferral limit, where `period - age + settle` reaches 0 or the limit, ...
                    let age_at = match base {
                        0 => trigger,
                        1 => period.wrapping_sub(max_defer),
                        2 => period.wrapping_add(settle),
                        3 => period.wrapping_add(settle).wrapping_sub(max_defer),
                        4 => 0,
                        5 => period,
                        6 => osel.1 % period.saturating_mul(2).saturating_add(1),
                        7 => osel.1,
                        _ => period.wrapping_sub(max_defer).wrapping_sub(settle),
                    };
                    arrival = now.wrapping_sub(edge(age_at, osel));
                }
                out.extend([
                    i(ALIGN_WAIT),
                    i(now),
                    i(arrival),
                    i(period),
                    i(min_age),
                    i(max_defer),
                    i(settle),
                ]);
                model.wait_us(
                    Us32::new(now),
                    Us32::new(arrival),
                    period,
                    min_age,
                    max_defer,
                    settle,
                );
            }
            out
        })
}

/// The strategy of a kind. `Defaults` has no input.
pub fn strategy(kind: Kind) -> BoxedStrategy<Vec<Obs>> {
    match kind {
        Kind::Defaults => Just(Vec::new()).boxed(),
        Kind::Crc8 => crc8().boxed(),
        Kind::RtcfgApply => rtcfg_apply().boxed(),
        Kind::RtcfgSanitize => rtcfg_sanitize().boxed(),
        Kind::ReportBuild => report_build().boxed(),
        Kind::ReportElapsed => report_elapsed().boxed(),
        Kind::ReportSession => report_session().boxed(),
        Kind::SpiRead => spi_read().boxed(),
        Kind::StatsPack => stats_pack().boxed(),
        Kind::Txq => txq().boxed(),
        Kind::Watch => watch().boxed(),
        Kind::Parser => parser().boxed(),
        Kind::InfoPack => info_pack().boxed(),
        Kind::PaceFn => pace_fn().boxed(),
        Kind::PaceBackoff => pace_backoff().boxed(),
        Kind::PaceAlign => pace_align().boxed(),
    }
}
