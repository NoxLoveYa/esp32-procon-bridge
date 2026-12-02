//! Ports of the 19 protocol tests of the removed Python bridge (same names in snake_case), plus
//! decoder robustness and key-table tests.

use proptest::prelude::*;
use std::vec::Vec;

use crate::*;

type Frames = Vec<(u8, Vec<u8>)>;

fn feed(dec: &mut FrameDecoder, data: &[u8], now: f64) -> Frames {
    let mut out = Vec::new();
    dec.feed(data, now, |t, p| out.push((t, p.to_vec())));
    out
}

fn frame(ftype: u8, payload: &[u8]) -> Vec<u8> {
    encode_frame_vec(ftype, payload).unwrap()
}

fn range_bytes(n: u8) -> Vec<u8> {
    (0..n).collect()
}

// ------------------------------------------------------------------ ported Python tests

#[test]
fn crc8_check_value() {
    // CRC-8 poly 0x07, init 0, no reflection, no xorout: standard check value.
    assert_eq!(crc8(b"123456789"), 0xF4);
    assert_eq!(crc8(b""), 0x00);
    assert_eq!(crc8(b"\x00"), 0x00);
    assert_eq!(crc8(b"\x01"), 0x07);
}

#[test]
fn encode_frame_layout() {
    let f = frame(0x11, b"\x01");
    assert_eq!(&f[..2], b"\xA5\x5A");
    assert!(f[2] == 0x11 && f[3] == 1 && f[4] == 0x01);
    assert_eq!(f[5], crc8(&[0x11, 1, 1]));
    assert_eq!(f.len(), 6);
    // empty payload and max payload
    assert_eq!(frame(0x22, b"").len(), 5);
    assert_eq!(frame(0x22, &[0; 255]).len(), 260);
    assert_eq!(
        encode_frame_vec(0x22, &[0; 256]),
        Err(ProtocolError::PayloadTooLong(256))
    );
    let mut small = [0u8; 5];
    assert_eq!(
        encode_frame(0x22, b"x", &mut small),
        Err(ProtocolError::BufferTooSmall { needed: 6, got: 5 })
    );
}

#[test]
fn roundtrip() {
    let mut dec = FrameDecoder::new();
    let payload = range_bytes(45);
    assert_eq!(
        feed(&mut dec, &frame(T_INPUT, &payload), 0.0),
        vec![(0x10, payload)]
    );
}

#[test]
fn roundtrip_byte_by_byte() {
    let mut dec = FrameDecoder::new();
    let mut frames = frame(0x21, b"\x04\x01");
    frames.extend(frame(0x22, b"hello"));
    let mut got = Vec::new();
    for b in frames {
        got.extend(feed(&mut dec, &[b], 0.0));
    }
    assert_eq!(
        got,
        vec![(0x21, b"\x04\x01".to_vec()), (0x22, b"hello".to_vec())]
    );
}

#[test]
fn resync_after_garbage() {
    let mut dec = FrameDecoder::new();
    let good1 = frame(0x21, b"\x03\x00");
    let good2 = frame(0x20, &range_bytes(8));
    let mut bad_crc = frame(0x22, b"bad");
    *bad_crc.last_mut().unwrap() ^= 0xFF;
    let mut stream = b"ESP-ROM:esp32 boot\r\n\xA5\xA5\x5A".to_vec();
    stream.extend(&bad_crc);
    stream.extend(b"\x00\xA5\x00");
    stream.extend(&good1);
    stream.extend([0xFF; 7]);
    stream.extend(&good2);
    let got = feed(&mut dec, &stream, 0.0);
    assert_eq!(
        got,
        vec![(0x21, b"\x03\x00".to_vec()), (0x20, range_bytes(8))]
    );
    assert!(dec.dropped_bytes() > 0);
}

#[test]
fn lone_sync_byte_kept_across_feeds() {
    let mut dec = FrameDecoder::new();
    let f = frame(0x21, b"\x01\x02");
    let mut first = b"junk".to_vec();
    first.push(f[0]);
    assert!(feed(&mut dec, &first, 0.0).is_empty());
    assert_eq!(
        feed(&mut dec, &f[1..], 0.0),
        vec![(0x21, b"\x01\x02".to_vec())]
    );
}

#[test]
fn bad_crc_inside_frame_does_not_hide_following_frame() {
    let mut dec = FrameDecoder::new();
    let good = frame(0x21, b"\x04\x00");
    let mut bad = frame(0x22, b"xx");
    bad[4] ^= 0x01; // corrupt payload
    bad.extend(&good);
    assert_eq!(
        feed(&mut dec, &bad, 0.0),
        vec![(0x21, b"\x04\x00".to_vec())]
    );
}

#[test]
fn stale_partial_frame_is_dropped() {
    let mut dec = FrameDecoder::new();
    // A bogus header claiming 200 payload bytes would swallow real frames.
    assert!(feed(&mut dec, b"\xA5\x5A\x22\xC8abc", 0.0).is_empty());
    assert!(feed(&mut dec, b"", 1.0).is_empty()); // 1 s without bytes: stale
    assert_eq!(dec.pending(), 0);
    assert_eq!(dec.dropped_bytes(), 7);
    let good = frame(0x21, b"\x04\x00");
    assert_eq!(
        feed(&mut dec, &good, 1.0),
        vec![(0x21, b"\x04\x00".to_vec())]
    );
}

#[test]
fn stick_packing_matches_protocol_md() {
    // b0 = x & 0xFF; b1 = ((x >> 8) & 0x0F) | ((y & 0x0F) << 4); b2 = (y >> 4) & 0xFF
    assert_eq!(pack_stick(2048, 2048), [0x00, 0x08, 0x80]);
    assert_eq!(pack_stick(0, 0), [0, 0, 0]);
    assert_eq!(pack_stick(4095, 4095), [0xFF, 0xFF, 0xFF]);
    assert_eq!(pack_stick(0x123, 0x456), [0x23, 0x01 | 0x60, 0x45]);
    assert_eq!(pack_stick(5000, -3), pack_stick(4095, 0)); // clamped
}

#[test]
fn pack_input_layout() {
    let imu: [ImuSample; 3] = [
        [1, -2, 3, -4, 5, -6],
        [7, 8, 9, 10, 11, 12],
        [13, 14, 15, 16, 17, 18],
    ];
    let p = pack_input([1, 2, 3], (2048, 2048), (0x123, 0x456), &imu);
    assert_eq!(p.len(), INPUT_LEN);
    assert_eq!(INPUT_LEN, 45);
    assert_eq!(p[0..3], [1, 2, 3]);
    assert_eq!(p[3..6], [0x00, 0x08, 0x80]);
    assert_eq!(p[6..9], pack_stick(0x123, 0x456));
    let first: Vec<u8> = imu[0].iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(p[9..21], first[..]);
    assert_eq!(p[9..11], 1i16.to_le_bytes());
    assert_eq!(p[11..13], (-2i16).to_le_bytes());
    assert_eq!(p[p.len() - 2..], 18i16.to_le_bytes());
    // Python raises on 2 IMU samples; here the array type makes that unrepresentable.
}

fn bitwise_crc8(data: &[u8], mut crc: u8) -> u8 {
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[test]
fn table_crc_equals_the_bitwise_crc() {
    // xorshift, fixed seed
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 24) as u8
    };
    for n in [0usize, 1, 2, 5, 45, 255] {
        let data: Vec<u8> = (0..n).map(|_| next()).collect();
        assert_eq!(crc8(&data), bitwise_crc8(&data, 0));
        assert_eq!(crc8_update(0x5A, &data), bitwise_crc8(&data, 0x5A));
    }
    for (i, &v) in CRC_TABLE.iter().enumerate() {
        assert_eq!(v, bitwise_crc8(&[i as u8], 0));
    }
}

#[test]
fn encode_input_equals_encode_frame_and_checks_the_length() {
    for payload in [[0u8; 45], core::array::from_fn(|i| i as u8), [0xFF; 45]] {
        assert_eq!(encode_input(&payload)[..], frame(T_INPUT, &payload)[..]);
    }
    assert_eq!(
        encode_input_slice(&[0; 44]),
        Err(ProtocolError::BadLength {
            what: "INPUT",
            expected: 45,
            got: 44
        })
    );
    assert_eq!(
        encode_input_slice(&range_bytes(45)).unwrap()[..],
        encode_input(&core::array::from_fn(|i| i as u8))[..]
    );
    let mut dec = FrameDecoder::new();
    let payload: [u8; 45] = core::array::from_fn(|i| i as u8);
    assert_eq!(
        feed(&mut dec, &encode_input(&payload), 0.0),
        vec![(0x10, range_bytes(45))]
    );
}

#[test]
fn ping_frame_layout() {
    let f = encode_ping(0x0102_0304);
    assert_eq!(f[..5], [0xA5, 0x5A, 0x12, 4, 0x04]);
    assert_eq!(f[5..8], [0x03, 0x02, 0x01]);
    assert_eq!(f[f.len() - 1], crc8(&f[2..f.len() - 1]));
    assert_eq!(f.len(), 9);
    // Python masks to u32 (`0x1_0000_0001` -> 1); here the argument is already a u32.
    assert_eq!(encode_ping(0x0000_0001)[4..8], [1, 0, 0, 0]);
    assert_eq!((PING_LEN, T_PING), (4, 0x12));
}

#[test]
fn config_frame_layout_for_every_key() {
    assert_eq!((T_CONFIG, CONFIG_LEN), (0x13, 3));
    for (name, key) in [
        ("gap", 0x01),
        ("mode", 0x02),
        ("gyro", 0x03),
        ("sniff", 0x04),
    ] {
        assert_eq!(key_by_name(name).unwrap().id, key);
    }
    let f = encode_config(CFG_GAP, 0x1234);
    assert_eq!(f[..4], [0xA5, 0x5A, 0x13, 3]);
    assert_eq!(f[4..7], [0x01, 0x34, 0x12]); // u16 LE
    assert_eq!(f[f.len() - 1], crc8(&f[2..f.len() - 1]));
    assert_eq!(encode_config(CFG_RESET, 0)[4..7], [0xFF, 0, 0]);
    assert_eq!(encode_config(4, 1)[4..7], [4, 1, 0]);
    // Python rejects key 256 and value 65536; u8 and u16 arguments make that unrepresentable.
    for (name, lo, hi) in [
        ("gap", 1, 100),
        ("mode", 0, 1),
        ("gyro", 0, 2),
        ("sniff", 0, 2),
    ] {
        let k = key_by_name(name).unwrap();
        assert_eq!((k.min, k.max), (lo, hi));
    }
}

fn stats_bytes(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[test]
fn parse_stats_decodes_every_field_in_protocol_order() {
    let values = [250u16, 3, 251, 310, 1200, 2100, 4100, 18, 8, 1, 2, 1, 32];
    let s = parse_stats(&stats_bytes(&values)).unwrap();
    assert_eq!((STATS_LEN, T_STATS), (26, 0x23));
    assert_eq!((s.accepted, s.refused, s.inputs), (250, 3, 251));
    assert_eq!(
        (s.wait_avg_us, s.wait_max_us, s.enq_avg_us, s.enq_max_us),
        (310, 1200, 2100, 4100)
    );
    assert_eq!(s.sniff_slots, 18);
    assert!((s.sniff_ms() - 11.25).abs() < 1e-12); // 18 * 0.625 ms
    assert_eq!((s.gap_ms, s.mode, s.gyro, s.allow_sniff), (8, 1, 2, 1));
    assert!(s.eff_gap_ms == 32 && s.backed_off()); // offset 24
    let mut same = values;
    same[12] = 8;
    assert!(!parse_stats(&stats_bytes(&same)).unwrap().backed_off());
    assert_eq!(
        parse_stats(&stats_bytes(&[0xFFFF; 13]))
            .unwrap()
            .sniff_slots,
        0xFFFF
    );
    assert_eq!(parse_stats(&stats_bytes(&[0; 13])).unwrap().sniff_ms(), 0.0); // active mode
    for n in [24usize, 25, 27] {
        // 24 is the previous layout
        assert_eq!(
            parse_stats(&vec![0; n]),
            Err(ProtocolError::BadLength {
                what: "STATS",
                expected: 26,
                got: n
            })
        );
    }
}

#[test]
fn parse_pong_returns_token_and_esp_time() {
    assert_eq!((T_PONG, PONG_LEN), (0x24, 8));
    let (token, us) = parse_pong(&[1, 2, 3, 4, 0x78, 0x56, 0x34, 0x12]).unwrap();
    assert_eq!(token, 0x0403_0201);
    assert_eq!(us, 0x1234_5678);
    assert!(parse_pong(&[0; 7]).is_err());
}

#[test]
fn ping_round_trips_through_a_pong_with_the_same_token() {
    let tok = 0xDEAD_BEEFu32;
    let ping = feed(&mut FrameDecoder::new(), &encode_ping(tok), 0.0);
    let ping_payload = ping[0].1.clone();
    let mut pong_payload = ping_payload;
    pong_payload.extend(99_999u32.to_le_bytes());
    let pong = feed(&mut FrameDecoder::new(), &frame(T_PONG, &pong_payload), 0.0);
    assert_eq!(pong, vec![(0x24, pong_payload)]);
    assert_eq!(parse_pong(&pong[0].1).unwrap(), (tok, 99_999));
}

#[test]
fn decoder_returns_stats_and_pong_frames_between_other_traffic() {
    let mut dec = FrameDecoder::new();
    let stats = stats_bytes(&(0..13).collect::<Vec<u16>>());
    let mut stream = frame(0x21, b"\x04\x01");
    stream.extend(frame(T_STATS, &stats));
    stream.extend(b"\x00junk");
    stream.extend(frame(T_PONG, &range_bytes(8)));
    stream.extend(frame(0x22, b"cfg 1=8"));
    let got = feed(&mut dec, &stream, 0.0);
    assert_eq!(
        got.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        [0x21, 0x23, 0x24, 0x22]
    );
    assert_eq!(parse_stats(&got[1].1).unwrap().refused, 1);
    assert_eq!(parse_pong(&got[2].1).unwrap().0, 0x0302_0100);
}

#[test]
fn pack_imu_is_signed_little_endian_oldest_first() {
    let imu: [ImuSample; 3] = [
        [1, -2, 3, -4, 5, -6],
        [7, 8, 9, 10, 11, 12],
        [-32768, 32767, 0, 0, 0, -1],
    ];
    let p = pack_imu(&imu);
    assert_eq!(p.len(), 36);
    assert_eq!(p[..4], [1, 0, 0xFE, 0xFF]);
    assert_eq!(p[24..28], [0x00, 0x80, 0xFF, 0x7F]);
    assert_eq!(p[p.len() - 2..], [0xFF, 0xFF]);
    // Python raises on 40000; i16 samples make out-of-range values unrepresentable, never wrapped.
}

// ------------------------------------------------------------------ extra tests

#[test]
fn ping_input_is_ping_then_input() {
    let payload: [u8; 45] = core::array::from_fn(|i| (i * 3) as u8);
    let both = encode_ping_input(7, &payload);
    assert_eq!(both.len(), PING_INPUT_LEN);
    assert_eq!(both[..9], encode_ping(7));
    assert_eq!(both[9..], encode_input(&payload));
}

#[test]
fn command_frame_layout() {
    let f = encode_command(CMD_PAIR);
    assert_eq!(f[..5], [0xA5, 0x5A, 0x11, 1, 0x01]);
    assert_eq!(f[5], crc8(&f[2..5]));
    assert_eq!(f[..], frame(T_COMMAND, &[CMD_PAIR])[..]);
    assert_eq!(
        encode_command(CMD_STATUS)[..],
        frame(T_COMMAND, &[CMD_STATUS])[..]
    );
}

#[test]
fn parse_status_reads_state_and_leds() {
    assert_eq!(parse_status(&[4, 0x21]).unwrap(), (4, 0x21));
    assert_eq!(parse_status(&[1, 2, 3]).unwrap(), (1, 2));
    assert!(parse_status(&[4]).is_err());
    assert_eq!(status_name(STATE_PAIRING), Some("pairing"));
    assert_eq!(status_name(STATE_STREAMING), Some("streaming"));
    assert_eq!(status_name(5), None);
}

#[test]
fn bogus_long_header_does_not_hold_back_a_complete_frame() {
    let mut dec = FrameDecoder::new();
    let good = frame(0x21, b"\x04\x00");
    let mut stream = b"\xA5\x5A\x22\xC8".to_vec();
    stream.extend(&good);
    assert_eq!(
        feed(&mut dec, &stream, 0.0),
        vec![(0x21, b"\x04\x00".to_vec())]
    );
    assert_eq!(dec.dropped_bytes(), 4);
    assert_eq!(dec.pending(), 0);
}

#[test]
fn a_feed_longer_than_the_buffer_is_decoded_in_full() {
    let mut dec = FrameDecoder::new();
    let one = frame(0x22, &[0xA5; 100]);
    let stream: Vec<u8> = one.iter().cycle().take(one.len() * 50).copied().collect();
    assert!(stream.len() > 4 * 1024);
    let got = feed(&mut dec, &stream, 0.0);
    assert_eq!(got.len(), 50);
    assert!(got
        .iter()
        .all(|(t, p)| *t == 0x22 && p[..] == [0xA5; 100][..]));
    assert_eq!(dec.dropped_bytes(), 0);
}

#[test]
fn config_table_is_consistent() {
    assert_eq!(CONFIG_KEYS.len(), 4);
    for k in CONFIG_KEYS {
        assert!(k.min <= k.max);
        assert!(k.contains(k.min) && k.contains(k.max));
        assert!(!k.contains(k.max + 1));
        assert!(key_by_id(k.id).unwrap() == k);
        for (v, _) in k.options {
            assert!(k.contains(*v));
        }
        if !k.options.is_empty() {
            assert_eq!(k.options.len(), usize::from(k.max - k.min) + 1);
        }
    }
    assert!(key_by_id(CFG_RESET).is_none());
    assert!(key_by_name("nope").is_none());
    assert_eq!(
        key_by_id(CFG_SNIFF).unwrap().applies,
        Applies::NextConnection
    );
}

#[test]
fn config_table_serializes_for_the_ui() {
    let v = serde_json::to_value(key_by_name("mode").unwrap()).unwrap();
    assert_eq!(v["id"], 2);
    assert_eq!(v["applies"], "immediately");
    assert_eq!(v["options"][1][0], 1);
    assert_eq!(v["options"][1][1], "On arrival");
    let v = serde_json::to_value(key_by_name("sniff").unwrap()).unwrap();
    assert_eq!(v["applies"], "next-connection");
}

// ------------------------------------------------------------------ revision 2 and firmware side

#[test]
fn stats_to_bytes_packs_the_documented_order_little_endian() {
    let values = [
        250u16, 3, 251, 310, 1200, 2100, 4100, 18, 8, 1, 2, 1, 0x1234,
    ];
    let s = parse_stats(&stats_bytes(&values)).unwrap();
    assert_eq!(s.to_bytes()[..], stats_bytes(&values)[..]);
    assert_eq!(s.to_bytes().len(), STATS_LEN);
    assert_eq!(s.to_bytes()[24..], [0x34, 0x12]); // effective gap, offset 24
    assert_eq!(Stats::default().to_bytes(), [0; STATS_LEN]);
    let all = Stats {
        accepted: 0xFFFF,
        eff_gap_ms: 0xFFFF,
        ..Stats::default()
    };
    assert_eq!(all.to_bytes()[..2], [0xFF, 0xFF]);
    assert_eq!(all.to_bytes()[24..], [0xFF, 0xFF]);
}

#[test]
fn sat_u16_saturates_counters() {
    assert_eq!(sat_u16(0), 0);
    assert_eq!(sat_u16(65_535), 65_535);
    assert_eq!(sat_u16(65_536), 65_535);
    assert_eq!(sat_u16(u64::MAX), 65_535);
}

#[test]
fn revision_2_constants() {
    assert_eq!((T_INFO, CMD_INFO, PROTOCOL_REVISION), (0x25, 0x03, 2));
    assert_eq!(
        encode_command(CMD_INFO),
        [0xA5, 0x5A, 0x11, 0x01, 0x03, 0xD5]
    );
    // The firmware accepts COMMAND 0x03 like any other command value (the parser does not look at it).
    let mut p = EspParser::new();
    let mut got = Vec::new();
    p.feed(&encode_command(CMD_INFO), 0, |t, d| {
        got.push((t, d.to_vec()))
    });
    assert_eq!(got, [(T_COMMAND, std::vec![CMD_INFO])]);
}

#[test]
fn expected_len_is_the_pc_to_esp_table() {
    assert_eq!(expected_len(T_INPUT), Some(45));
    assert_eq!(expected_len(T_COMMAND), Some(1));
    assert_eq!(expected_len(T_PING), Some(4));
    assert_eq!(expected_len(T_CONFIG), Some(3));
    for t in [
        T_RUMBLE, T_STATUS, T_LOG, T_STATS, T_PONG, T_INFO, 0x00, 0x30, 0xFF,
    ] {
        assert_eq!(expected_len(t), None, "type {t:#04x}");
    }
}

// ------------------------------------------------------------------ property tests

proptest! {
    #[test]
    fn stats_round_trip_through_bytes(fields in proptest::array::uniform13(any::<u16>())) {
        let bytes = stats_bytes(&fields);
        let s = parse_stats(&bytes).unwrap();
        prop_assert_eq!(&s.to_bytes()[..], &bytes[..]);
        prop_assert_eq!(parse_stats(&s.to_bytes()).unwrap(), s);
    }

    #[test]
    fn sat_u16_is_min_with_the_u16_range(v in any::<u64>()) {
        prop_assert_eq!(u64::from(sat_u16(v)), v.min(0xFFFF));
    }

    #[test]
    fn crc_table_matches_bitwise_for_any_input(data in proptest::collection::vec(any::<u8>(), 0..300), init in any::<u8>()) {
        prop_assert_eq!(crc8_update(init, &data), bitwise_crc8(&data, init));
    }

    #[test]
    fn frame_encode_decode_round_trip(ftype in any::<u8>(), payload in proptest::collection::vec(any::<u8>(), 0..=255)) {
        let f = frame(ftype, &payload);
        prop_assert_eq!(f.len(), payload.len() + 5);
        let got = feed(&mut FrameDecoder::new(), &f, 0.0);
        prop_assert_eq!(got, vec![(ftype, payload)]);
    }

    /// Frames interleaved with garbage that holds no `A5` are all recovered, in order, for any split.
    #[test]
    fn frames_between_garbage_are_all_recovered(
        items in proptest::collection::vec(
            (
                proptest::collection::vec(any::<u8>().prop_filter("no sync byte", |b| *b != 0xA5), 0..40),
                any::<u8>(),
                proptest::collection::vec(any::<u8>(), 0..=255),
            ),
            1..8,
        ),
        splits in proptest::collection::vec(1usize..400, 1..20),
    ) {
        let mut stream = Vec::new();
        let mut expect = Vec::new();
        for (garbage, ftype, payload) in &items {
            stream.extend(garbage);
            stream.extend(frame(*ftype, payload));
            expect.push((*ftype, payload.clone()));
        }
        let mut dec = FrameDecoder::new();
        let mut got = Vec::new();
        let (mut pos, mut i) = (0, 0);
        while pos < stream.len() {
            let n = splits[i % splits.len()].min(stream.len() - pos);
            got.extend(feed(&mut dec, &stream[pos..pos + n], 0.0));
            pos += n;
            i += 1;
        }
        prop_assert_eq!(got, expect);
    }

    /// Any bytes, any split, any clock: no panic, and every fed byte is a frame, dropped or pending.
    #[test]
    fn decoder_accounts_for_every_byte(
        stream in proptest::collection::vec(prop_oneof![Just(0xA5u8), Just(0x5Au8), any::<u8>()], 0..1500),
        splits in proptest::collection::vec(0usize..700, 1..30),
        steps in proptest::collection::vec(0u32..80, 1..30),
    ) {
        let mut dec = FrameDecoder::new();
        let (mut pos, mut i, mut now) = (0usize, 0usize, 0.0f64);
        let mut frame_bytes = 0usize;
        while pos < stream.len() || i < 3 {
            // Empty feeds are allowed (stale rule); after 60 feeds the rest goes in one piece.
            let n = if i >= 60 { stream.len() - pos } else { splits[i % splits.len()].min(stream.len() - pos) };
            now += f64::from(steps[i % steps.len()]) * 0.001;
            dec.feed(&stream[pos..pos + n], now, |_, p| frame_bytes += p.len() + 5);
            pos += n;
            i += 1;
            prop_assert!(dec.pending() < 260);
        }
        prop_assert_eq!(
            stream.len() as u64,
            dec.dropped_bytes() + frame_bytes as u64 + dec.pending() as u64
        );
    }
}
