//! Byte-exact checks against the frozen fixture `tests/golden/protocol.json`; what it pins and how a
//! deliberate change adds a new fixture is in `tests/golden/README.md`. A Rust change that disagrees
//! fails here.

use std::collections::BTreeMap;

use procon_protocol::*;
use serde::Deserialize;

const GOLDEN: &str = include_str!("golden/protocol.json");
const KEYS_0_5_1: &str = include_str!("golden/config_keys_0_5_1.json");

/// The highest value of key 0x04 (sniff) in the frozen Python table: 0 and 1. Firmware 0.5.1 added 2 (auto);
/// `config_keys_0_5_1.json` has the new range (tests/golden/README.md, step 2 and 3).
const FROZEN_SNIFF_MAX: u16 = 1;

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[derive(Deserialize)]
struct Golden {
    constants: Constants,
    crc_table: Vec<Vec<u8>>,
    crc_vectors: Vec<CrcVector>,
    frames: Vec<FrameCase>,
    input_frames: Vec<InputFrame>,
    pings: Vec<Ping>,
    ping_inputs: Vec<PingInput>,
    configs: Vec<ConfigCase>,
    commands: Vec<CommandCase>,
    payload_too_long: Vec<usize>,
    sticks: Vec<Stick>,
    imus: Vec<Imu>,
    inputs: Vec<InputCase>,
    stats: Vec<StatsCase>,
    stats_bad_lengths: Vec<Vec<usize>>,
    pongs: Vec<PongCase>,
    pong_bad_lengths: Vec<Vec<usize>>,
    status: Vec<StatusCase>,
    decoder_streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct Constants {
    sync: String,
    baud: u32,
    types: BTreeMap<String, u8>,
    commands: BTreeMap<String, u8>,
    lens: BTreeMap<String, usize>,
    config_keys: Vec<KeyRow>,
    cfg: BTreeMap<String, u8>,
    states: BTreeMap<String, u8>,
    status_names: Vec<String>,
    stale_seconds_bits: u64,
}

#[derive(Deserialize)]
struct KeyRow {
    name: String,
    id: u8,
    min: u16,
    max: u16,
}

#[derive(Deserialize)]
struct CrcVector {
    data: String,
    init: u8,
    crc: u8,
}

#[derive(Deserialize)]
struct FrameCase {
    #[serde(rename = "type")]
    ftype: u8,
    payload: String,
    frame: String,
}

#[derive(Deserialize)]
struct InputFrame {
    payload: String,
    frame: String,
}

#[derive(Deserialize)]
struct Ping {
    token: u32,
    frame: String,
}

#[derive(Deserialize)]
struct PingInput {
    token: u32,
    payload: String,
    bytes: String,
}

#[derive(Deserialize)]
struct ConfigCase {
    key: u8,
    value: u16,
    payload: String,
    frame: String,
}

#[derive(Deserialize)]
struct CommandCase {
    command: u8,
    frame: String,
}

#[derive(Deserialize)]
struct Stick {
    x: i32,
    y: i32,
    packed: String,
}

#[derive(Deserialize)]
struct Imu {
    imu: [[i16; 6]; 3],
    packed: String,
}

#[derive(Deserialize)]
struct InputCase {
    buttons: String,
    left: (i32, i32),
    right: (i32, i32),
    imu: [[i16; 6]; 3],
    payload: String,
}

#[derive(Deserialize)]
struct StatsCase {
    payload: String,
    fields: [u16; 13],
    sniff_ms_bits: u64,
    backed_off: bool,
}

#[derive(Deserialize)]
struct PongCase {
    payload: String,
    token: u32,
    us: u32,
}

#[derive(Deserialize)]
struct StatusCase {
    payload: String,
    state: u8,
    leds: u8,
}

#[derive(Deserialize)]
struct Stream {
    name: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    data: String,
    now: u64,
    frames: Vec<(u8, String)>,
    dropped: u64,
    pending: usize,
}

fn golden() -> Golden {
    serde_json::from_str(GOLDEN).expect("protocol.json parses")
}

#[test]
fn golden_constants() {
    let g = golden().constants;
    assert_eq!(unhex(&g.sync), SYNC);
    assert_eq!(g.baud, BAUD);
    let types = [
        ("T_INPUT", T_INPUT),
        ("T_COMMAND", T_COMMAND),
        ("T_PING", T_PING),
        ("T_CONFIG", T_CONFIG),
        ("T_RUMBLE", T_RUMBLE),
        ("T_STATUS", T_STATUS),
        ("T_LOG", T_LOG),
        ("T_STATS", T_STATS),
        ("T_PONG", T_PONG),
    ];
    assert_eq!(g.types.len(), types.len());
    for (n, v) in types {
        assert_eq!(g.types[n], v, "{n}");
    }
    assert_eq!(g.commands["CMD_PAIR"], CMD_PAIR);
    assert_eq!(g.commands["CMD_STATUS"], CMD_STATUS);
    let lens = [
        ("INPUT_LEN", INPUT_LEN),
        ("PING_LEN", PING_LEN),
        ("CONFIG_LEN", CONFIG_LEN),
        ("RUMBLE_LEN", RUMBLE_LEN),
        ("STATUS_LEN", STATUS_LEN),
        ("STATS_LEN", STATS_LEN),
        ("PONG_LEN", PONG_LEN),
    ];
    assert_eq!(g.lens.len(), lens.len());
    for (n, v) in lens {
        assert_eq!(g.lens[n], v, "{n}");
    }
    let cfg = [
        ("CFG_GAP", CFG_GAP),
        ("CFG_MODE", CFG_MODE),
        ("CFG_GYRO", CFG_GYRO),
        ("CFG_SNIFF", CFG_SNIFF),
        ("CFG_RESET", CFG_RESET),
    ];
    assert_eq!(g.cfg.len(), cfg.len());
    for (n, v) in cfg {
        assert_eq!(g.cfg[n], v, "{n}");
    }
    assert_eq!(g.states["STATE_PAIRING"], STATE_PAIRING);
    assert_eq!(g.states["STATE_STREAMING"], STATE_STREAMING);
    assert_eq!(g.status_names, STATUS_NAMES);
    assert_eq!(g.stale_seconds_bits, STALE_SECONDS.to_bits());
    // The CONFIG key table is the Python `CONFIG_KEYS` (name, id, range), in the same order, but for the
    // range of the sniff key, which 0.5.1 widened on purpose.
    assert_eq!(g.config_keys.len(), CONFIG_KEYS.len());
    for (row, k) in g.config_keys.iter().zip(CONFIG_KEYS) {
        let max = if k.name == "sniff" {
            FROZEN_SNIFF_MAX
        } else {
            k.max
        };
        assert_eq!(
            (row.name.as_str(), row.id, row.min, row.max),
            (k.name, k.id, k.min, max)
        );
    }
}

/// The hand-checked table of firmware 0.5.1: sniff is 0 always active, 1 allow, 2 auto.
#[test]
fn config_keys_of_0_5_1() {
    #[derive(Deserialize)]
    struct File {
        config_keys: Vec<KeyRow>,
    }
    let f: File = serde_json::from_str(KEYS_0_5_1).unwrap();
    assert_eq!(f.config_keys.len(), CONFIG_KEYS.len());
    for (row, k) in f.config_keys.iter().zip(CONFIG_KEYS) {
        assert_eq!(
            (row.name.as_str(), row.id, row.min, row.max),
            (k.name, k.id, k.min, k.max)
        );
    }
    let sniff = key_by_name("sniff").unwrap();
    assert!(sniff.contains(0) && sniff.contains(1) && sniff.contains(2));
    assert!(!sniff.contains(3));
    assert_eq!(
        sniff.options.iter().map(|o| o.0).collect::<Vec<_>>(),
        [0, 1, 2],
        "every value has a label"
    );
}

#[test]
fn golden_crc() {
    let g = golden();
    assert_eq!(g.crc_table.len(), 1);
    assert_eq!(g.crc_table[0][..], CRC_TABLE[..]);
    assert!(!g.crc_vectors.is_empty());
    for v in &g.crc_vectors {
        assert_eq!(crc8_update(v.init, &unhex(&v.data)), v.crc);
    }
}

#[test]
fn golden_frames() {
    let g = golden();
    assert_eq!(g.frames.len(), 110);
    for c in &g.frames {
        let payload = unhex(&c.payload);
        let want = unhex(&c.frame);
        assert_eq!(encode_frame_vec(c.ftype, &payload).unwrap(), want);
        let mut out = [0u8; MAX_FRAME_LEN];
        let n = encode_frame(c.ftype, &payload, &mut out).unwrap();
        assert_eq!(out[..n], want[..]);
    }
    for n in g.payload_too_long {
        assert_eq!(
            encode_frame_vec(0x22, &vec![0; n]),
            Err(ProtocolError::PayloadTooLong(n))
        );
    }
}

#[test]
fn golden_input_ping_config_command_frames() {
    let g = golden();
    for c in &g.input_frames {
        let payload: [u8; INPUT_LEN] = unhex(&c.payload).try_into().unwrap();
        assert_eq!(encode_input(&payload)[..], unhex(&c.frame)[..]);
        assert_eq!(
            encode_input_slice(&payload).unwrap()[..],
            unhex(&c.frame)[..]
        );
    }
    for c in &g.pings {
        assert_eq!(encode_ping(c.token)[..], unhex(&c.frame)[..]);
    }
    for c in &g.ping_inputs {
        let payload: [u8; INPUT_LEN] = unhex(&c.payload).try_into().unwrap();
        assert_eq!(
            encode_ping_input(c.token, &payload)[..],
            unhex(&c.bytes)[..]
        );
    }
    for c in &g.configs {
        assert_eq!(config_payload(c.key, c.value)[..], unhex(&c.payload)[..]);
        assert_eq!(encode_config(c.key, c.value)[..], unhex(&c.frame)[..]);
    }
    for c in &g.commands {
        assert_eq!(encode_command(c.command)[..], unhex(&c.frame)[..]);
    }
}

#[test]
fn golden_packing() {
    let g = golden();
    assert_eq!(g.sticks.len(), 14 * 14);
    for c in &g.sticks {
        assert_eq!(
            pack_stick(c.x, c.y)[..],
            unhex(&c.packed)[..],
            "({}, {})",
            c.x,
            c.y
        );
    }
    for c in &g.imus {
        assert_eq!(pack_imu(&c.imu)[..], unhex(&c.packed)[..]);
    }
    for c in &g.inputs {
        let buttons: [u8; 3] = unhex(&c.buttons).try_into().unwrap();
        assert_eq!(
            pack_input(buttons, c.left, c.right, &c.imu)[..],
            unhex(&c.payload)[..]
        );
    }
}

#[test]
fn golden_stats_pong_status() {
    let g = golden();
    for c in &g.stats {
        let s = parse_stats(&unhex(&c.payload)).unwrap();
        let f = c.fields;
        assert_eq!(
            [
                s.accepted,
                s.refused,
                s.inputs,
                s.wait_avg_us,
                s.wait_max_us,
                s.enq_avg_us,
                s.enq_max_us,
                s.sniff_slots,
                s.gap_ms,
                s.mode,
                s.gyro,
                s.allow_sniff,
                s.eff_gap_ms
            ],
            f
        );
        assert_eq!(s.sniff_ms().to_bits(), c.sniff_ms_bits);
        assert_eq!(s.backed_off(), c.backed_off);
    }
    // Lengths Python rejects are exactly the lengths Rust rejects.
    let bad = &g.stats_bad_lengths[0];
    for n in 0..=40 {
        assert_eq!(
            parse_stats(&vec![0; n]).is_err(),
            bad.contains(&n),
            "STATS len {n}"
        );
    }
    for c in &g.pongs {
        assert_eq!(parse_pong(&unhex(&c.payload)).unwrap(), (c.token, c.us));
    }
    let bad = &g.pong_bad_lengths[0];
    for n in 0..=20 {
        assert_eq!(
            parse_pong(&vec![0; n]).is_err(),
            bad.contains(&n),
            "PONG len {n}"
        );
    }
    for c in &g.status {
        assert_eq!(parse_status(&unhex(&c.payload)).unwrap(), (c.state, c.leds));
    }
}

#[test]
fn golden_decoder_streams() {
    let g = golden();
    assert!(g.decoder_streams.len() >= 59);
    let mut with_drops = 0;
    for stream in &g.decoder_streams {
        let mut dec = FrameDecoder::new();
        for (i, step) in stream.steps.iter().enumerate() {
            let mut got: Vec<(u8, String)> = Vec::new();
            dec.feed(&unhex(&step.data), f64::from_bits(step.now), |t, p| {
                got.push((t, p.iter().map(|b| format!("{b:02x}")).collect()));
            });
            let at = format!("stream {} step {}", stream.name, i);
            assert_eq!(got, step.frames, "frames, {at}");
            assert_eq!(dec.dropped_bytes(), step.dropped, "dropped_bytes, {at}");
            assert_eq!(dec.pending(), step.pending, "pending, {at}");
        }
        if dec.dropped_bytes() > 0 {
            with_drops += 1;
        }
    }
    assert!(with_drops > 10, "the random streams must exercise resync");
}
