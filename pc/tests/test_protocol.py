import pytest

import protocol
from protocol import FrameDecoder, crc8, encode_frame, pack_input, pack_stick


def test_crc8_check_value():
    # CRC-8 poly 0x07, init 0, no reflection, no xorout: standard check value.
    assert crc8(b"123456789") == 0xF4
    assert crc8(b"") == 0x00
    assert crc8(b"\x00") == 0x00
    assert crc8(b"\x01") == 0x07


def test_encode_frame_layout():
    f = encode_frame(0x11, b"\x01")
    assert f[:2] == b"\xA5\x5A"
    assert f[2] == 0x11 and f[3] == 1 and f[4] == 0x01
    assert f[5] == crc8(bytes([0x11, 1, 1]))
    assert len(f) == 6
    # empty payload and max payload
    assert len(encode_frame(0x22, b"")) == 5
    assert len(encode_frame(0x22, bytes(255))) == 260
    with pytest.raises(ValueError):
        encode_frame(0x22, bytes(256))


def test_roundtrip():
    dec = FrameDecoder()
    payload = bytes(range(45))
    assert dec.feed(encode_frame(protocol.T_INPUT, payload)) == [(0x10, payload)]


def test_roundtrip_byte_by_byte():
    dec = FrameDecoder()
    frames = encode_frame(0x21, b"\x04\x01") + encode_frame(0x22, b"hello")
    got = []
    for b in frames:
        got += dec.feed(bytes([b]))
    assert got == [(0x21, b"\x04\x01"), (0x22, b"hello")]


def test_resync_after_garbage():
    dec = FrameDecoder()
    good1 = encode_frame(0x21, b"\x03\x00")
    good2 = encode_frame(0x20, bytes(range(8)))
    bad_crc = bytearray(encode_frame(0x22, b"bad"))
    bad_crc[-1] ^= 0xFF
    stream = (b"ESP-ROM:esp32 boot\r\n\xA5\xA5\x5A" + bytes(bad_crc) +
              b"\x00\xA5\x00" + good1 + b"\xFF" * 7 + good2)
    got = dec.feed(stream)
    assert got == [(0x21, b"\x03\x00"), (0x20, bytes(range(8)))]
    assert dec.dropped_bytes > 0


def test_lone_sync_byte_kept_across_feeds():
    dec = FrameDecoder()
    f = encode_frame(0x21, b"\x01\x02")
    assert dec.feed(b"junk" + f[:1]) == []
    assert dec.feed(f[1:]) == [(0x21, b"\x01\x02")]


def test_bad_crc_inside_frame_does_not_hide_following_frame():
    dec = FrameDecoder()
    good = encode_frame(0x21, b"\x04\x00")
    bad = bytearray(encode_frame(0x22, b"xx"))
    bad[4] ^= 0x01  # corrupt payload
    assert dec.feed(bytes(bad) + good) == [(0x21, b"\x04\x00")]


def test_stale_partial_frame_is_dropped():
    dec = FrameDecoder()
    # A bogus header claiming 200 payload bytes would swallow real frames.
    assert dec.feed(b"\xA5\x5A\x22\xC8" + b"abc") == []
    dec._last_rx -= 1.0
    assert dec.feed(b"") == []
    good = encode_frame(0x21, b"\x04\x00")
    assert dec.feed(good) == [(0x21, b"\x04\x00")]


def test_stick_packing_matches_protocol_md():
    # b0 = x & 0xFF; b1 = ((x >> 8) & 0x0F) | ((y & 0x0F) << 4); b2 = (y >> 4) & 0xFF
    assert pack_stick(2048, 2048) == bytes([0x00, 0x08, 0x80])
    assert pack_stick(0, 0) == bytes([0, 0, 0])
    assert pack_stick(4095, 4095) == bytes([0xFF, 0xFF, 0xFF])
    assert pack_stick(0x123, 0x456) == bytes([0x23, 0x01 | 0x60, 0x45])
    assert pack_stick(5000, -3) == pack_stick(4095, 0)  # clamped


def test_pack_input_layout():
    imu = [(1, -2, 3, -4, 5, -6), (7, 8, 9, 10, 11, 12), (13, 14, 15, 16, 17, 18)]
    p = pack_input(b"\x01\x02\x03", (2048, 2048), (0x123, 0x456), imu)
    assert len(p) == protocol.INPUT_LEN == 45
    assert p[0:3] == b"\x01\x02\x03"
    assert p[3:6] == bytes([0x00, 0x08, 0x80])
    assert p[6:9] == pack_stick(0x123, 0x456)
    assert p[9:21] == b"".join(v.to_bytes(2, "little", signed=True) for v in imu[0])
    assert p[9:11] == (1).to_bytes(2, "little") and p[11:13] == (-2 & 0xFFFF).to_bytes(2, "little")
    assert p[-2:] == (18).to_bytes(2, "little")
    with pytest.raises(ValueError):
        pack_input(b"\x00" * 3, (0, 0), (0, 0), imu[:2])


# ------------------------------------------------- PING, CONFIG, STATS, PONG, fast paths

def bitwise_crc8(data, crc=0):
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def test_table_crc_equals_the_bitwise_crc():
    import random
    rnd = random.Random(1)
    for n in (0, 1, 2, 5, 45, 255):
        data = bytes(rnd.randrange(256) for _ in range(n))
        assert crc8(data) == bitwise_crc8(data)
        assert crc8(data, 0x5A) == bitwise_crc8(data, 0x5A)


def test_encode_input_equals_encode_frame_and_checks_the_length():
    for payload in (bytes(45), bytes(range(45)), bytes([0xFF] * 45)):
        assert protocol.encode_input(payload) == encode_frame(protocol.T_INPUT, payload)
    with pytest.raises(ValueError):
        protocol.encode_input(bytes(44))
    dec = FrameDecoder()
    assert dec.feed(protocol.encode_input(bytes(range(45)))) == [(0x10, bytes(range(45)))]


def test_ping_frame_layout():
    f = protocol.encode_ping(0x01020304)
    assert f[:5] == bytes([0xA5, 0x5A, 0x12, 4, 0x04]) and f[5:8] == bytes([0x03, 0x02, 0x01])
    assert f[-1] == crc8(f[2:-1]) and len(f) == 9
    assert protocol.encode_ping(0x1_0000_0001)[4:8] == bytes([1, 0, 0, 0])   # u32 wrap
    assert protocol.PING_LEN == 4 and protocol.T_PING == 0x12


def test_config_frame_layout_for_every_key():
    assert protocol.T_CONFIG == 0x13 and protocol.CONFIG_LEN == 3
    expect = {"gap": 0x01, "mode": 0x02, "gyro": 0x03, "sniff": 0x04}
    for name, key in expect.items():
        assert protocol.CONFIG_KEYS[name][0] == key
    f = protocol.encode_config(protocol.CFG_GAP, 0x1234)
    assert f[:4] == bytes([0xA5, 0x5A, 0x13, 3]) and f[4:7] == bytes([0x01, 0x34, 0x12])   # u16 LE
    assert f[-1] == crc8(f[2:-1])
    assert protocol.encode_config(protocol.CFG_RESET)[4:7] == bytes([0xFF, 0, 0])
    assert protocol.encode_config(4, 1)[4:7] == bytes([4, 1, 0])
    with pytest.raises(ValueError):
        protocol.encode_config(256, 0)
    with pytest.raises(ValueError):
        protocol.encode_config(1, 65536)
    assert protocol.CONFIG_KEYS["gap"][1:] == (1, 100)
    assert protocol.CONFIG_KEYS["mode"][1:] == (0, 1)
    assert protocol.CONFIG_KEYS["gyro"][1:] == (0, 2)
    assert protocol.CONFIG_KEYS["sniff"][1:] == (0, 1)


def stats_bytes(*values):
    return b"".join(v.to_bytes(2, "little") for v in values)


def test_parse_stats_decodes_every_field_in_protocol_order():
    values = (250, 3, 251, 310, 1200, 2100, 4100, 18, 8, 1, 2, 1, 32)
    s = protocol.parse_stats(stats_bytes(*values))
    assert protocol.STATS_LEN == 26 and protocol.T_STATS == 0x23
    assert (s.accepted, s.refused, s.inputs) == (250, 3, 251)
    assert (s.wait_avg_us, s.wait_max_us, s.enq_avg_us, s.enq_max_us) == (310, 1200, 2100, 4100)
    assert s.sniff_slots == 18 and s.sniff_ms == pytest.approx(11.25)      # 18 * 0.625 ms
    assert (s.gap_ms, s.mode, s.gyro, s.allow_sniff) == (8, 1, 2, 1)
    assert s.eff_gap_ms == 32 and s.backed_off                               # offset 24
    assert not protocol.parse_stats(stats_bytes(*values[:-1], 8)).backed_off
    assert protocol.parse_stats(stats_bytes(*([0xFFFF] * 13))).sniff_slots == 0xFFFF
    assert protocol.parse_stats(stats_bytes(*([0] * 13))).sniff_ms == 0.0   # active mode
    with pytest.raises(ValueError):
        protocol.parse_stats(bytes(24))      # the previous layout
    with pytest.raises(ValueError):
        protocol.parse_stats(bytes(25))
    with pytest.raises(ValueError):
        protocol.parse_stats(bytes(27))


def test_parse_pong_returns_token_and_esp_time():
    assert protocol.T_PONG == 0x24 and protocol.PONG_LEN == 8
    token, us = protocol.parse_pong(bytes([1, 2, 3, 4, 0x78, 0x56, 0x34, 0x12]))
    assert token == 0x04030201 and us == 0x12345678
    with pytest.raises(ValueError):
        protocol.parse_pong(bytes(7))


def test_ping_round_trips_through_a_pong_with_the_same_token():
    tok = 0xDEADBEEF
    ping_payload = FrameDecoder().feed(protocol.encode_ping(tok))[0][1]
    pong = FrameDecoder().feed(encode_frame(protocol.T_PONG, ping_payload + (99999).to_bytes(4, "little")))
    assert pong == [(0x24, ping_payload + (99999).to_bytes(4, "little"))]
    assert protocol.parse_pong(pong[0][1]) == (tok, 99999)


def test_decoder_returns_stats_and_pong_frames_between_other_traffic():
    dec = FrameDecoder()
    stats = stats_bytes(*range(13))
    stream = (encode_frame(0x21, b"\x04\x01") + encode_frame(protocol.T_STATS, stats)
              + b"\x00junk" + encode_frame(protocol.T_PONG, bytes(range(8))) + encode_frame(0x22, b"cfg 1=8"))
    got = dec.feed(stream)
    assert [t for t, _ in got] == [0x21, 0x23, 0x24, 0x22]
    assert protocol.parse_stats(got[1][1]).refused == 1 and protocol.parse_pong(got[2][1])[0] == 0x03020100


def test_pack_imu_is_signed_little_endian_oldest_first():
    imu = [(1, -2, 3, -4, 5, -6), (7, 8, 9, 10, 11, 12), (-32768, 32767, 0, 0, 0, -1)]
    p = protocol.pack_imu(imu)
    assert len(p) == 36
    assert p[:4] == bytes([1, 0, 0xFE, 0xFF]) and p[24:28] == bytes([0x00, 0x80, 0xFF, 0x7F])
    assert p[-2:] == bytes([0xFF, 0xFF])
    with pytest.raises(Exception):
        protocol.pack_imu([(40000, 0, 0, 0, 0, 0)] * 3)         # out of int16 range is an error, never wrapped