//! Both directions of the link in one crate, so each side is tested against the other:
//! what the PC encodes the firmware parser must accept, and what the firmware encodes the PC
//! decoder must read, through garbage, boot ROM text, bad CRCs and split reads
//! (docs/V2-DESIGN.md 7.5).

use procon_protocol::*;
use proptest::prelude::*;

/// Boot ROM text at 115200 baud, as seen on the link after a reset.
const BOOT_TEXT: &[u8] =
    b"ets Jun  8 2016 00:22:57\r\n\r\nrst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\r\n";

type Frames = Vec<(u8, Vec<u8>)>;

fn frame(ftype: u8, payload: &[u8]) -> Vec<u8> {
    encode_frame_vec(ftype, payload).unwrap()
}

/// One item of a generated stream: a good frame, a frame with a flipped CRC, or garbage.
#[derive(Debug, Clone)]
enum Item {
    Good(u8, Vec<u8>),
    BadCrc(u8, Vec<u8>, u8),
    Garbage(Vec<u8>),
}

/// Garbage without either sync byte, so it can never start a false frame candidate.
fn garbage() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        Just(BOOT_TEXT.to_vec()),
        proptest::collection::vec(
            any::<u8>().prop_filter("no sync byte", |b| *b != 0xA5 && *b != 0x5A),
            1..40
        ),
    ]
}

/// Payload bytes of a frame that is going to be corrupted: no `A5`, so no false candidate hides in it.
fn plain_payload(len: usize) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>().prop_filter("no A5", |b| *b != 0xA5), len..=len)
}

/// Feed `stream` cut at `splits` (cycled) and collect the frames.
fn run_decoder(stream: &[u8], splits: &[usize]) -> (Frames, FrameDecoder) {
    let mut dec = FrameDecoder::new();
    let mut got = Vec::new();
    let (mut pos, mut i) = (0, 0);
    while pos < stream.len() {
        let n = splits[i % splits.len()].min(stream.len() - pos);
        dec.feed(&stream[pos..pos + n], 0.0, |t, p| got.push((t, p.to_vec())));
        pos += n;
        i += 1;
    }
    (got, dec)
}

fn run_parser(stream: &[u8], splits: &[usize]) -> (Frames, EspParser) {
    let mut parser = EspParser::new();
    let mut got = Vec::new();
    let (mut pos, mut i, mut now) = (0, 0, 0u32);
    while pos < stream.len() {
        let n = splits[i % splits.len()].min(stream.len() - pos);
        parser.feed(&stream[pos..pos + n], now, |t, p| got.push((t, p.to_vec())));
        parser.tick(now);
        pos += n;
        i += 1;
        now = now.wrapping_add(1); // 1 ms per read: never reaches the 50 ms stall limit
    }
    (got, parser)
}

fn flip_crc(mut f: Vec<u8>, flip: u8) -> Vec<u8> {
    *f.last_mut().unwrap() ^= flip;
    f
}

// ---------------------------------------------------------------- PC -> firmware

/// A frame the PC sends: INPUT, COMMAND, PING or CONFIG, built by the real encoders.
fn pc_frame() -> impl Strategy<Value = (u8, Vec<u8>, Vec<u8>)> {
    prop_oneof![
        proptest::array::uniform32(any::<u8>()).prop_flat_map(|a| proptest::collection::vec(
            any::<u8>(),
            13..=13
        )
        .prop_map(move |b| {
            let mut p = [0u8; INPUT_LEN];
            p[..32].copy_from_slice(&a);
            p[32..].copy_from_slice(&b);
            (T_INPUT, p.to_vec(), encode_input(&p).to_vec())
        })),
        any::<u8>().prop_map(|c| (T_COMMAND, vec![c], encode_command(c).to_vec())),
        any::<u32>().prop_map(|t| (T_PING, t.to_le_bytes().to_vec(), encode_ping(t).to_vec())),
        (any::<u8>(), any::<u16>()).prop_map(|(k, v)| (
            T_CONFIG,
            config_payload(k, v).to_vec(),
            encode_config(k, v).to_vec()
        )),
    ]
}

fn pc_item() -> impl Strategy<Value = Item> {
    prop_oneof![
        6 => pc_frame().prop_map(|(t, p, _)| Item::Good(t, p)),
        2 => (0usize..4, 1u8..=255).prop_flat_map(|(kind, flip)| {
            let (t, len) = [(T_INPUT, INPUT_LEN), (T_COMMAND, COMMAND_LEN), (T_PING, PING_LEN), (T_CONFIG, CONFIG_LEN)][kind];
            plain_payload(len).prop_map(move |p| Item::BadCrc(t, p, flip))
        }),
        3 => garbage().prop_map(Item::Garbage),
    ]
}

proptest! {
    /// What the PC encodes arrives at the firmware parser, in order, through boot text, bad CRCs and
    /// any split of the reads. Every byte is a frame, a counted drop or still pending.
    #[test]
    fn pc_frames_reach_the_firmware_parser(
        items in proptest::collection::vec(pc_item(), 1..24),
        splits in proptest::collection::vec(1usize..120, 1..16),
    ) {
        let mut stream = Vec::new();
        let mut expect: Frames = Vec::new();
        let mut bad = 0u32;
        let mut frame_bytes = 0usize;
        for item in &items {
            match item {
                Item::Good(t, p) => {
                    let f = frame(*t, p);
                    frame_bytes += f.len();
                    stream.extend(f);
                    expect.push((*t, p.clone()));
                }
                Item::BadCrc(t, p, flip) => {
                    stream.extend(flip_crc(frame(*t, p), *flip));
                    bad += 1;
                }
                Item::Garbage(g) => stream.extend(g),
            }
        }
        let (got, parser) = run_parser(&stream, &splits);
        prop_assert_eq!(got, expect.clone());
        let s = parser.stats();
        prop_assert_eq!(s.good as usize, expect.len());
        prop_assert_eq!(s.bad_crc, bad);
        prop_assert_eq!(s.stalled, 0);
        prop_assert!(parser.pending() <= 1); // a corrupted CRC byte of A5 at the very end
        prop_assert_eq!(
            stream.len(),
            frame_bytes + (s.garbage + s.bad_header + s.bad_crc) as usize + parser.pending()
        );
    }

    /// The encoders agree with the generic `encode_frame` and the parser agrees with `expected_len`.
    #[test]
    fn every_pc_encoder_equals_encode_frame_and_is_accepted((t, p, f) in pc_frame()) {
        prop_assert_eq!(&frame(t, &p), &f);
        prop_assert_eq!(expected_len(t), Some(p.len()));
        let (got, parser) = run_parser(&f, &[usize::MAX]);
        prop_assert_eq!(got, vec![(t, p)]);
        prop_assert_eq!(parser.pending(), 0);
    }

    /// Any bytes, any split: no panic, and every byte is a frame, a counted drop or pending.
    #[test]
    fn firmware_parser_accounts_for_every_byte(
        stream in proptest::collection::vec(
            prop_oneof![Just(0xA5u8), Just(0x5Au8), Just(T_INPUT), Just(T_COMMAND), Just(45u8), Just(1u8), any::<u8>()],
            0..1500,
        ),
        splits in proptest::collection::vec(1usize..300, 1..20),
    ) {
        let mut frame_bytes = 0usize;
        let mut parser = EspParser::new();
        let (mut pos, mut i) = (0, 0);
        while pos < stream.len() {
            let n = splits[i % splits.len()].min(stream.len() - pos);
            parser.feed(&stream[pos..pos + n], 0, |_, p| frame_bytes += p.len() + 5);
            pos += n;
            i += 1;
            prop_assert!(parser.pending() < 50);
        }
        let s = parser.stats();
        prop_assert_eq!(
            stream.len(),
            frame_bytes + (s.garbage + s.bad_header + s.bad_crc) as usize + parser.pending()
        );
    }
}

// ---------------------------------------------------------------- firmware -> PC

/// A frame the firmware sends, built with `encode_frame`, `Stats::to_bytes` and `encode_info`.
fn fw_frame() -> impl Strategy<Value = (u8, Vec<u8>)> {
    let rumble = proptest::array::uniform8(any::<u8>()).prop_map(|b| (T_RUMBLE, b.to_vec()));
    let status = (any::<u8>(), any::<u8>()).prop_map(|(s, l)| (T_STATUS, vec![s, l]));
    let log = proptest::collection::vec(0x20u8..0x7F, 1..=120).prop_map(|b| (T_LOG, b));
    let stats = proptest::array::uniform13(any::<u16>()).prop_map(|f| {
        let bytes: Vec<u8> = f.iter().flat_map(|v| v.to_le_bytes()).collect();
        let s = parse_stats(&bytes).unwrap();
        (T_STATS, s.to_bytes().to_vec())
    });
    let pong = (any::<u32>(), any::<u32>()).prop_map(|(tok, us)| {
        let mut p = tok.to_le_bytes().to_vec();
        p.extend(us.to_le_bytes());
        (T_PONG, p)
    });
    let info = (
        any::<u8>(),
        any::<[u8; 3]>(),
        any::<u16>(),
        any::<[u8; 6]>(),
        "[a-z0-9-]{1,32}",
        "[ -~]{0,32}",
    )
        .prop_map(|(imp, ver, rev, addr, id, tag)| {
            let info = Info::new(imp, ver, rev, addr, &id, &tag);
            let mut out = [0u8; INFO_MAX_FRAME_LEN];
            let n = encode_info(&info, &mut out).unwrap();
            // Strip sync, type, len and CRC: the payload as the decoder hands it over.
            (T_INFO, out[4..n - 1].to_vec())
        });
    prop_oneof![rumble, status, log, stats, pong, info]
}

fn fw_item() -> impl Strategy<Value = Item> {
    prop_oneof![
        6 => fw_frame().prop_map(|(t, p)| Item::Good(t, p)),
        2 => fw_frame().prop_flat_map(|(t, p)| {
            // A corrupted frame keeps its length but not its CRC; its payload has no A5.
            (Just(t), plain_payload(p.len()), 1u8..=255).prop_map(|(t, p, flip)| Item::BadCrc(t, p, flip))
        }),
        3 => garbage().prop_map(Item::Garbage),
    ]
}

proptest! {
    /// What the firmware encodes arrives at the PC decoder, in order, through boot ROM text, bad
    /// CRCs and any split of the reads.
    #[test]
    fn firmware_frames_reach_the_pc_decoder(
        items in proptest::collection::vec(fw_item(), 1..24),
        splits in proptest::collection::vec(1usize..120, 1..16),
    ) {
        let mut stream = Vec::new();
        let mut expect: Frames = Vec::new();
        for item in &items {
            match item {
                Item::Good(t, p) => {
                    let mut out = [0u8; MAX_FRAME_LEN];
                    let n = encode_frame(*t, p, &mut out).unwrap();
                    stream.extend(&out[..n]);
                    expect.push((*t, p.clone()));
                }
                Item::BadCrc(t, p, flip) => stream.extend(flip_crc(frame(*t, p), *flip)),
                Item::Garbage(g) => stream.extend(g),
            }
        }
        let (got, dec) = run_decoder(&stream, &splits);
        prop_assert_eq!(got, expect);
        prop_assert!(dec.pending() <= 1);
    }
}

// ---------------------------------------------------------------- one case per frame type

fn decode_one(bytes: &[u8]) -> (u8, Vec<u8>) {
    let (mut got, dec) = run_decoder(bytes, &[3, 1, 7]);
    assert_eq!(got.len(), 1);
    assert_eq!(dec.pending(), 0);
    got.pop().unwrap()
}

#[test]
fn every_frame_type_round_trips() {
    // PC -> firmware, one of each type, through the firmware parser.
    let payload: [u8; INPUT_LEN] = core::array::from_fn(|i| (i * 5) as u8);
    let mut stream = Vec::new();
    stream.extend(encode_input(&payload));
    stream.extend(encode_command(CMD_INFO));
    stream.extend(encode_ping(0xDEAD_BEEF));
    stream.extend(encode_config(CFG_GAP, 8));
    let (got, _) = run_parser(&stream, &[usize::MAX]);
    assert_eq!(
        got.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        [T_INPUT, T_COMMAND, T_PING, T_CONFIG]
    );
    assert_eq!(got[0].1, payload);
    assert_eq!(got[1].1, [CMD_INFO]);
    assert_eq!(got[3].1, config_payload(CFG_GAP, 8));

    // The PING token comes back in the PONG the firmware builds (F15), and the PC reads it.
    let token = u32::from_le_bytes(got[2].1[..].try_into().unwrap());
    let mut pong = token.to_le_bytes().to_vec();
    pong.extend(123_456u32.to_le_bytes());
    let (t, p) = decode_one(&frame(T_PONG, &pong));
    assert_eq!(t, T_PONG);
    assert_eq!(parse_pong(&p).unwrap(), (0xDEAD_BEEF, 123_456));

    // STATUS, RUMBLE and LOG pass through unchanged.
    assert_eq!(
        decode_one(&frame(T_STATUS, &[4, 0x01])),
        (T_STATUS, vec![4, 0x01])
    );
    let neutral = [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40];
    assert_eq!(
        decode_one(&frame(T_RUMBLE, &neutral)),
        (T_RUMBLE, neutral.to_vec())
    );
    let log = b"cfg 0x01=8";
    assert_eq!(decode_one(&frame(T_LOG, log)), (T_LOG, log.to_vec()));

    // STATS: firmware packs, PC parses.
    let stats = Stats {
        accepted: 250,
        refused: 3,
        inputs: 251,
        wait_avg_us: 310,
        wait_max_us: 1200,
        enq_avg_us: 2100,
        enq_max_us: 4100,
        sniff_slots: 0,
        gap_ms: 6,
        mode: 1,
        gyro: 2,
        allow_sniff: 0,
        eff_gap_ms: 12,
    };
    let (t, p) = decode_one(&frame(T_STATS, &stats.to_bytes()));
    assert_eq!(t, T_STATS);
    assert_eq!(parse_stats(&p).unwrap(), stats);

    // INFO: firmware encodes (the V2-DESIGN 4.4 example), PC parses.
    let info = Info::new(
        IMPL_RUST,
        [0, 4, 0],
        301,
        [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21],
        "esp32-devkit",
        "8950b84",
    );
    let mut out = [0u8; INFO_MAX_FRAME_LEN];
    let n = encode_info(&info, &mut out).unwrap();
    let (t, p) = decode_one(&out[..n]);
    assert_eq!(t, T_INFO);
    assert_eq!(parse_info(&p).unwrap(), info);
    // The parser refuses INFO in the PC -> ESP32 direction.
    let (got, parser) = run_parser(&out[..n], &[usize::MAX]);
    assert!(got.is_empty());
    assert!(parser.stats().bad_header >= 1);
}

/// `Stats::to_bytes` re-packs every STATS payload of the frozen goldens byte for byte, so the
/// firmware's packing is checked against the Python reference those fixtures came from.
#[test]
fn golden_stats_payloads_re_pack_byte_exact() {
    let g: serde_json::Value = serde_json::from_str(include_str!("golden/protocol.json")).unwrap();
    let cases = g["stats"].as_array().unwrap();
    assert!(!cases.is_empty());
    for c in cases {
        let hex = c["payload"].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(parse_stats(&bytes).unwrap().to_bytes()[..], bytes[..]);
    }
}
