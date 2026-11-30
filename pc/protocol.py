"""Serial framing for the PC <-> ESP32 link. Implements PROTOCOL.md exactly.

Frame: A5 5A | type | len | payload | crc8(type, len, payload)
CRC-8: poly 0x07, init 0x00, no reflection, no final XOR.
"""
from __future__ import annotations

import struct
import time
from typing import NamedTuple

SYNC = b"\xA5\x5A"
BAUD = 921600

T_INPUT = 0x10
T_COMMAND = 0x11
T_PING = 0x12
T_CONFIG = 0x13
T_RUMBLE = 0x20
T_STATUS = 0x21
T_LOG = 0x22
T_STATS = 0x23
T_PONG = 0x24

CMD_PAIR = 0x01
CMD_STATUS = 0x02

INPUT_LEN = 45
PING_LEN = 4
CONFIG_LEN = 3
RUMBLE_LEN = 8
STATUS_LEN = 2
STATS_LEN = 26
PONG_LEN = 8

# CONFIG keys (PROTOCOL.md 0x13).
CFG_GAP = 0x01      # min gap between 0x30 reports, ms, 1..100
CFG_MODE = 0x02     # 0 fixed cadence, 1 send on INPUT arrival
CFG_GYRO = 0x03     # gyro scaling 0..2
CFG_SNIFF = 0x04    # allow Bluetooth sniff 0..1
CFG_RESET = 0xFF    # every key back to its config.h default (value ignored)

# name -> (key, lowest value, highest value) for the --set option.
CONFIG_KEYS = {
    "gap": (CFG_GAP, 1, 100),
    "mode": (CFG_MODE, 0, 1),
    "gyro": (CFG_GYRO, 0, 2),
    "sniff": (CFG_SNIFF, 0, 1),
}

STATE_PAIRING = 1
STATE_STREAMING = 4

STATUS_NAMES = {
    0: "idle",
    1: "pairing",
    2: "connecting",
    3: "connected (handshake)",
    4: "streaming",
}

# A partial frame that sits this long without new bytes is treated as garbage.
STALE_SECONDS = 0.05


def _make_crc_table() -> tuple[int, ...]:
    table = []
    for i in range(256):
        crc = i
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
        table.append(crc)
    return tuple(table)


_CRC = _make_crc_table()   # one table lookup per byte instead of 8 shifts


def crc8(data: bytes, crc: int = 0) -> int:
    table = _CRC
    for b in data:
        crc = table[crc ^ b]
    return crc


def encode_frame(ftype: int, payload: bytes = b"") -> bytes:
    if not 0 <= len(payload) <= 255:
        raise ValueError("payload must be 0..255 bytes")
    body = bytes((ftype, len(payload))) + bytes(payload)
    return SYNC + body + bytes((crc8(body),))


_INPUT_HEAD = SYNC + bytes((T_INPUT, INPUT_LEN))
_INPUT_CRC0 = crc8(bytes((T_INPUT, INPUT_LEN)))   # CRC state after type and len


def encode_input(payload: bytes) -> bytes:
    """INPUT frame for a 45-byte payload; same bytes as encode_frame(T_INPUT, payload)."""
    if len(payload) != INPUT_LEN:
        raise ValueError("INPUT payload must be %d bytes" % INPUT_LEN)
    return _INPUT_HEAD + payload + bytes((crc8(payload, _INPUT_CRC0),))


def encode_ping(token: int) -> bytes:
    """PING frame; the 4-byte token (u32 LE) comes back in the PONG."""
    return encode_frame(T_PING, struct.pack("<I", token & 0xFFFFFFFF))


def config_payload(key: int, value: int = 0) -> bytes:
    """CONFIG payload: key (u8), value (u16 LE)."""
    if not 0 <= key <= 0xFF:
        raise ValueError("config key must be 0..255")
    if not 0 <= value <= 0xFFFF:
        raise ValueError("config value must be 0..65535")
    return struct.pack("<BH", key, value)


def encode_config(key: int, value: int = 0) -> bytes:
    """CONFIG frame."""
    return encode_frame(T_CONFIG, config_payload(key, value))


class FrameDecoder:
    """Byte-stream decoder. Resyncs on the sync bytes and drops bad-CRC frames.

    feed() returns (type, payload) for every CRC-valid frame; the caller ignores
    types it does not know. Call feed(b"") now and then so a bogus header that
    claims a long payload cannot hold back real frames.
    """

    def __init__(self) -> None:
        self._buf = bytearray()
        self._last_rx = time.perf_counter()  # monotonic() ticks every 15.6 ms on Windows
        self.dropped_bytes = 0

    def feed(self, data: bytes) -> list[tuple[int, bytes]]:
        now = time.perf_counter()
        buf = self._buf
        if buf and not data and now - self._last_rx > STALE_SECONDS:
            # Stale partial frame: skip its first byte and rescan what is left.
            del buf[:1]
            self.dropped_bytes += 1
            self._last_rx = now
        if data:
            buf += data
            self._last_rx = now
        out: list[tuple[int, bytes]] = []
        while True:
            i = buf.find(SYNC)
            if i < 0:
                keep = 1 if buf.endswith(SYNC[:1]) else 0
                cut = len(buf) - keep
                if cut > 0:
                    self.dropped_bytes += cut
                    del buf[:cut]
                break
            if i:
                self.dropped_bytes += i
                del buf[:i]
            if len(buf) < 4:
                break
            n = buf[3]
            total = 5 + n
            if len(buf) < total:
                if self._valid_frame_after_first(buf):
                    # A bogus header claiming a long payload: a good frame is already
                    # complete inside its span, so skip the first byte and rescan.
                    self.dropped_bytes += 1
                    del buf[:1]
                    continue
                break
            if crc8(bytes(buf[2:4 + n])) == buf[4 + n]:
                out.append((buf[2], bytes(buf[4:4 + n])))
                del buf[:total]
            else:
                self.dropped_bytes += 1
                del buf[:1]
        return out

    @staticmethod
    def _valid_frame_after_first(buf: bytearray) -> bool:
        j = buf.find(SYNC, 1)
        while j >= 0:
            if len(buf) - j >= 5:
                end = j + 4 + buf[j + 3]  # index of the CRC byte
                if end < len(buf) and crc8(bytes(buf[j + 2:end])) == buf[end]:
                    return True
            j = buf.find(SYNC, j + 1)
        return False


def pack_stick(x: int, y: int) -> bytes:
    """Switch 12-bit stick packing: x, y each 0..4095, center 2048, up = larger y."""
    x = min(4095, max(0, int(x)))
    y = min(4095, max(0, int(y)))
    return bytes((x & 0xFF, ((x >> 8) & 0x0F) | ((y & 0x0F) << 4), (y >> 4) & 0xFF))


def pack_input(buttons: bytes, left: tuple[int, int], right: tuple[int, int],
               imu: list[tuple[int, int, int, int, int, int]]) -> bytes:
    """INPUT payload (45 bytes). imu: 3 samples (ax, ay, az, gx, gy, gz), oldest first."""
    if len(buttons) != 3:
        raise ValueError("buttons must be 3 bytes")
    if len(imu) != 3:
        raise ValueError("need exactly 3 IMU samples")
    return bytes(buttons) + pack_stick(*left) + pack_stick(*right) + pack_imu(imu)


_IMU = struct.Struct("<18h")


def pack_imu(imu: list[tuple[int, int, int, int, int, int]]) -> bytes:
    """36 IMU bytes: 3 samples of (ax, ay, az, gx, gy, gz) as int16 LE, oldest first."""
    a, b, c = imu
    return _IMU.pack(*a, *b, *c)


def parse_status(payload: bytes) -> tuple[int, int]:
    return payload[0], payload[1]


class Stats(NamedTuple):
    """STATS (0x23) payload, every field u16 LE, covering the last second."""
    accepted: int       # 0x30 reports accepted by the stack
    refused: int        # 0x30 reports refused or congested
    inputs: int         # INPUT frames received
    wait_avg_us: int    # INPUT arrival -> send call of the report that carries it
    wait_max_us: int
    enq_avg_us: int     # send call -> stack's send-report event: enqueue into L2CAP, not air time
    enq_max_us: int
    sniff_slots: int    # current sniff interval, 0.625 ms slots, 0 = active mode
    gap_ms: int         # config key 0x01
    mode: int           # key 0x02
    gyro: int           # key 0x03
    allow_sniff: int    # key 0x04
    eff_gap_ms: int     # gap in use after congestion back-off (= gap_ms without back-off)

    @property
    def sniff_ms(self) -> float:
        return self.sniff_slots * 0.625

    @property
    def backed_off(self) -> bool:
        return self.eff_gap_ms != self.gap_ms


_STATS = struct.Struct("<13H")


def parse_stats(payload: bytes) -> Stats:
    if len(payload) != STATS_LEN:
        raise ValueError("STATS payload must be %d bytes" % STATS_LEN)
    return Stats(*_STATS.unpack(payload))


def parse_pong(payload: bytes) -> tuple[int, int]:
    """PONG payload -> (the PING token, ESP32 esp_timer_get_time() in us as u32)."""
    if len(payload) != PONG_LEN:
        raise ValueError("PONG payload must be %d bytes" % PONG_LEN)
    return struct.unpack("<II", payload)
