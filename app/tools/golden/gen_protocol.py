"""Golden vectors for procon-protocol, generated from pc/protocol.py.

    python -I tools/golden/gen_protocol.py [--check]      (from app/)

Writes app/crates/procon-protocol/tests/golden/protocol.json. Floats are IEEE-754 bit patterns (u64),
byte strings are hex.
"""
import os
import random
import sys
import types

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import golden_common as gc  # noqa: E402  (adds <repo>/pc to sys.path)

import protocol  # noqa: E402

OUT = gc.CRATES / "procon-protocol" / "tests" / "golden" / "protocol.json"

TYPES = [0x10, 0x11, 0x12, 0x13, 0x20, 0x21, 0x22, 0x23, 0x24, 0x00, 0xFF]
PAYLOAD_LENS = [0, 1, 2, 3, 4, 8, 26, 45, 100, 255]


def rbytes(rnd, n):
    return bytes(rnd.randrange(256) for _ in range(n))


def build_crc(rnd):
    vectors = []
    for n in (0, 1, 2, 3, 5, 9, 45, 100, 255):
        data = rbytes(rnd, n)
        for init in (0, 0x5A, 0xFF):
            vectors.append({"data": gc.hexs(data), "init": init, "crc": protocol.crc8(data, init)})
    vectors.append({"data": gc.hexs(b"123456789"), "init": 0, "crc": protocol.crc8(b"123456789")})
    return {"table": list(protocol._CRC), "vectors": vectors}


def build_frames(rnd):
    frames = []
    for t in TYPES:
        for n in PAYLOAD_LENS:
            payload = rbytes(rnd, n)
            frames.append({"type": t, "payload": gc.hexs(payload),
                           "frame": gc.hexs(protocol.encode_frame(t, payload))})
    return frames


def build_input_frames(rnd):
    payloads = [bytes(45), bytes(range(45)), bytes([0xFF] * 45)] + [rbytes(rnd, 45) for _ in range(20)]
    return [{"payload": gc.hexs(p), "frame": gc.hexs(protocol.encode_input(p))} for p in payloads]


def build_pings(rnd):
    tokens = [0, 1, 0x01020304, 0xDEADBEEF, 0xFFFFFFFF] + [rnd.randrange(1 << 32) for _ in range(10)]
    pings = [{"token": t, "frame": gc.hexs(protocol.encode_ping(t))} for t in tokens]
    both = []
    for t in tokens[:8]:
        payload = rbytes(rnd, 45)
        both.append({"token": t, "payload": gc.hexs(payload),
                     "bytes": gc.hexs(protocol.encode_ping(t) + protocol.encode_input(payload))})
    return pings, both


def build_configs(rnd):
    pairs = [(1, 0x1234), (0xFF, 0), (4, 1), (0, 0), (255, 65535), (1, 1), (1, 100), (2, 1), (3, 2)]
    pairs += [(rnd.randrange(256), rnd.randrange(65536)) for _ in range(20)]
    return [{"key": k, "value": v, "payload": gc.hexs(protocol.config_payload(k, v)),
             "frame": gc.hexs(protocol.encode_config(k, v))} for k, v in pairs]


def build_commands():
    return [{"command": c, "frame": gc.hexs(protocol.encode_frame(protocol.T_COMMAND, bytes([c])))}
            for c in (protocol.CMD_PAIR, protocol.CMD_STATUS, 0x00, 0xFF)]


def build_packing(rnd):
    axis = [-3, 0, 1, 15, 16, 255, 256, 0x123, 2047, 2048, 2049, 4095, 4096, 5000]
    sticks = [{"x": x, "y": y, "packed": gc.hexs(protocol.pack_stick(x, y))} for x in axis for y in axis]

    def sample():
        return tuple(rnd.randrange(-32768, 32768) for _ in range(6))

    imus = []
    extremes = [[(-32768, 32767, 0, 0, 0, -1)] * 3, [(1, -2, 3, -4, 5, -6), (7, 8, 9, 10, 11, 12), (13, 14, 15, 16, 17, 18)]]
    for imu in extremes + [[sample() for _ in range(3)] for _ in range(8)]:
        imus.append({"imu": [list(s) for s in imu], "packed": gc.hexs(protocol.pack_imu(imu))})

    inputs = []
    for _ in range(12):
        buttons = rbytes(rnd, 3)
        left = (rnd.randrange(-100, 4200), rnd.randrange(-100, 4200))
        right = (rnd.randrange(-100, 4200), rnd.randrange(-100, 4200))
        imu = [sample() for _ in range(3)]
        inputs.append({"buttons": gc.hexs(buttons), "left": list(left), "right": list(right),
                       "imu": [list(s) for s in imu],
                       "payload": gc.hexs(protocol.pack_input(buttons, left, right, imu))})
    return sticks, imus, inputs


def build_parsers(rnd):
    stats = []
    payloads = [bytes(26), bytes([0xFF] * 26),
                b"".join(v.to_bytes(2, "little") for v in (250, 3, 251, 310, 1200, 2100, 4100, 18, 8, 1, 2, 1, 32)),
                b"".join(v.to_bytes(2, "little") for v in (250, 3, 251, 310, 1200, 2100, 4100, 18, 8, 1, 2, 1, 8))]
    payloads += [rbytes(rnd, 26) for _ in range(16)]
    for p in payloads:
        s = protocol.parse_stats(p)
        stats.append({"payload": gc.hexs(p), "fields": list(s), "sniff_ms_bits": gc.bits(s.sniff_ms),
                      "backed_off": s.backed_off})
    stats_bad = []
    for n in range(0, 41):
        try:
            protocol.parse_stats(bytes(n))
        except ValueError:
            stats_bad.append(n)
    pongs = []
    for p in [bytes(8), bytes([1, 2, 3, 4, 0x78, 0x56, 0x34, 0x12]), bytes([0xFF] * 8)] + [rbytes(rnd, 8) for _ in range(8)]:
        token, us = protocol.parse_pong(p)
        pongs.append({"payload": gc.hexs(p), "token": token, "us": us})
    pong_bad = []
    for n in range(0, 21):
        try:
            protocol.parse_pong(bytes(n))
        except ValueError:
            pong_bad.append(n)
    status = [{"payload": gc.hexs(p), "state": protocol.parse_status(p)[0], "leds": protocol.parse_status(p)[1]}
              for p in (b"\x00\x00", b"\x04\x01", b"\x01\x21", b"\x03\xff", b"\x04\x01\x99")]
    return stats, stats_bad, pongs, pong_bad, status


# ---------------------------------------------------------------- decoder streams

class Clock:
    """Stands in for `time` inside pc/protocol.py so the stale-frame rule is deterministic."""
    def __init__(self):
        self.t = 0.0

    def perf_counter(self):
        return self.t


def run_stream(name, steps):
    """steps: list of (data bytes, time in seconds). Returns the record with Python's results."""
    clock = Clock()
    real_time = protocol.time
    protocol.time = types.SimpleNamespace(perf_counter=clock.perf_counter)
    try:
        dec = protocol.FrameDecoder()
        out = []
        for data, t in steps:
            clock.t = t
            frames = dec.feed(data)
            out.append({"data": gc.hexs(data), "now": gc.bits(t),
                        "frames": [[ft, gc.hexs(fp)] for ft, fp in frames],
                        "dropped": dec.dropped_bytes, "pending": len(dec._buf)})
    finally:
        protocol.time = real_time
    return {"name": name, "steps": out}


def feeds_for(stream, rnd, max_chunk, t0=0.0):
    """Split `stream` at random points, advance a clock, sprinkle empty feeds, then flush."""
    steps = []
    t = t0
    pos = 0
    while pos < len(stream):
        n = rnd.randrange(1, max_chunk + 1)
        steps.append((stream[pos:pos + n], t))
        pos += n
        t = round(t + rnd.randrange(0, 4) * 0.001, 6)
        roll = rnd.randrange(8)
        if roll == 0:
            steps.append((b"", round(t + 0.06, 6)))      # past the 50 ms stale limit
            t = round(t + 0.06, 6)
        elif roll == 1:
            steps.append((b"", round(t + 0.01, 6)))      # inside the limit
            t = round(t + 0.01, 6)
    for _ in range(4):                                    # flush stale partial frames
        t = round(t + 0.1, 6)
        steps.append((b"", t))
    return steps


def random_stream(rnd):
    parts = []
    for _ in range(rnd.randrange(3, 14)):
        kind = rnd.randrange(9)
        if kind <= 2:
            n = [0, 1, 2, 4, 8, 26, 45, rnd.randrange(256)][rnd.randrange(8)]
            parts.append(protocol.encode_frame(TYPES[rnd.randrange(len(TYPES))], rbytes(rnd, n)))
        elif kind == 3:
            # garbage biased to the sync bytes
            parts.append(bytes([0xA5, 0x5A, rnd.randrange(256)][rnd.randrange(3)]
                               for _ in range(rnd.randrange(1, 30))))
        elif kind == 4:
            f = bytearray(protocol.encode_frame(0x22, rbytes(rnd, rnd.randrange(0, 20))))
            f[-1] ^= rnd.randrange(1, 256)
            parts.append(bytes(f))
        elif kind == 5:
            f = protocol.encode_frame(0x23, rbytes(rnd, 26))
            parts.append(f[:rnd.randrange(1, len(f))])
        elif kind == 6:
            parts.append(bytes((0xA5, 0x5A, 0x22, rnd.randrange(100, 256))) + rbytes(rnd, rnd.randrange(0, 12)))
        elif kind == 7:
            parts.append([b"\xA5", b"\x5A", b"ESP-ROM:esp32 boot\r\n", b"\xA5\xA5\xA5"][rnd.randrange(4)])
        else:
            payload = bytes([0xA5, 0x5A]) + rbytes(rnd, 6)      # sync bytes inside a payload
            parts.append(protocol.encode_frame(0x20, payload))
    return b"".join(parts)


def build_streams():
    streams = []
    f = protocol.encode_frame

    # The decoder scenarios of test_protocol.py, split the way the Python tests split them.
    payload = bytes(range(45))
    streams.append(run_stream("roundtrip", [(f(protocol.T_INPUT, payload), 0.0)]))
    frames = f(0x21, b"\x04\x01") + f(0x22, b"hello")
    streams.append(run_stream("byte_by_byte", [(bytes([b]), 0.0) for b in frames]))
    bad_crc = bytearray(f(0x22, b"bad"))
    bad_crc[-1] ^= 0xFF
    resync = (b"ESP-ROM:esp32 boot\r\n\xA5\xA5\x5A" + bytes(bad_crc) + b"\x00\xA5\x00"
              + f(0x21, b"\x03\x00") + b"\xFF" * 7 + f(0x20, bytes(range(8))))
    streams.append(run_stream("resync_after_garbage", [(resync, 0.0)]))
    lone = f(0x21, b"\x01\x02")
    streams.append(run_stream("lone_sync_byte", [(b"junk" + lone[:1], 0.0), (lone[1:], 0.0)]))
    bad = bytearray(f(0x22, b"xx"))
    bad[4] ^= 0x01
    streams.append(run_stream("bad_crc_then_good", [(bytes(bad) + f(0x21, b"\x04\x00"), 0.0)]))
    streams.append(run_stream("stale_partial_frame", [
        (b"\xA5\x5A\x22\xC8abc", 0.0), (b"", 1.0), (f(0x21, b"\x04\x00"), 1.0)]))
    streams.append(run_stream("stale_exactly_at_limit", [
        (b"\xA5\x5A\x22\xC8abc", 0.0), (b"", 0.05), (b"", 0.0500001), (b"", 0.2)]))
    streams.append(run_stream("bogus_long_header_with_good_frame_inside", [
        (b"\xA5\x5A\x22\xC8" + f(0x21, b"\x04\x00"), 0.0)]))
    streams.append(run_stream("bogus_long_header_good_frame_arrives_later", [
        (b"\xA5\x5A\x22\xC8abc", 0.0), (f(0x21, b"\x04\x00") + f(0x22, b"x"), 0.001)]))
    streams.append(run_stream("sync_bytes_inside_payload", [(f(0x20, b"\xA5\x5A\xA5\x5A\x00"), 0.0)]))
    streams.append(run_stream("stats_and_pong_between_traffic", [(
        f(0x21, b"\x04\x01") + f(protocol.T_STATS, bytes(range(26))) + b"\x00junk"
        + f(protocol.T_PONG, bytes(range(8))) + f(0x22, b"cfg 1=8"), 0.0)]))

    # Seeded random streams: valid frames, garbage, bad CRCs, truncated and bogus headers.
    for seed in range(48):
        rnd = random.Random(1000 + seed)
        stream = random_stream(rnd)
        max_chunk = [1, 3, 17, 60, 200, 512][seed % 6]
        streams.append(run_stream("random_%02d" % seed, feeds_for(stream, rnd, max_chunk)))
    return streams


def build():
    rnd = random.Random(20241130)
    pings, ping_inputs = build_pings(rnd)
    sticks, imus, inputs = build_packing(rnd)
    stats, stats_bad, pongs, pong_bad, status = build_parsers(rnd)
    return {
        "constants": {
            "sync": gc.hexs(protocol.SYNC), "baud": protocol.BAUD,
            "types": {n: getattr(protocol, n) for n in
                      ("T_INPUT", "T_COMMAND", "T_PING", "T_CONFIG", "T_RUMBLE", "T_STATUS", "T_LOG", "T_STATS", "T_PONG")},
            "commands": {"CMD_PAIR": protocol.CMD_PAIR, "CMD_STATUS": protocol.CMD_STATUS},
            "lens": {n: getattr(protocol, n) for n in
                     ("INPUT_LEN", "PING_LEN", "CONFIG_LEN", "RUMBLE_LEN", "STATUS_LEN", "STATS_LEN", "PONG_LEN")},
            "config_keys": [{"name": n, "id": k, "min": lo, "max": hi} for n, (k, lo, hi) in protocol.CONFIG_KEYS.items()],
            "cfg": {n: getattr(protocol, n) for n in ("CFG_GAP", "CFG_MODE", "CFG_GYRO", "CFG_SNIFF", "CFG_RESET")},
            "states": {"STATE_PAIRING": protocol.STATE_PAIRING, "STATE_STREAMING": protocol.STATE_STREAMING},
            "status_names": [protocol.STATUS_NAMES[i] for i in sorted(protocol.STATUS_NAMES)],
            "stale_seconds_bits": gc.bits(protocol.STALE_SECONDS),
        },
        "crc_table": [list(protocol._CRC)],
        "crc_vectors": build_crc(rnd)["vectors"],
        "frames": build_frames(rnd),
        "input_frames": build_input_frames(rnd),
        "pings": pings,
        "ping_inputs": ping_inputs,
        "configs": build_configs(rnd),
        "commands": build_commands(),
        "payload_too_long": [256, 300],
        "sticks": sticks,
        "imus": imus,
        "inputs": inputs,
        "stats": stats,
        "stats_bad_lengths": [stats_bad],
        "pongs": pongs,
        "pong_bad_lengths": [pong_bad],
        "status": status,
        "decoder_streams": build_streams(),
    }


if __name__ == "__main__":
    gc.main("protocol.json", OUT, build)
