"""HID report parsers for DualSense / DualSense Edge and DualShock 4 layouts.

Offsets follow Linux drivers/hid/hid-playstation.c (struct dualsense_input_report,
struct dualshock4_input_report_common and the BT wrappers) and were cross-checked
against SDL's hidapi PS4/PS5 drivers. `data` is what hidapi returns: report ID first.

DualSense common block (starts at data[1] on USB 0x01, data[2] on BT 0x31):
  +0 lx +1 ly +2 rx +3 ry +4 L2 +5 R2 +6 seq +7..10 buttons[4] +11..14 reserved
  +15..20 gyro x,y,z (s16 LE)  +21..26 accel x,y,z (s16 LE)  +27..30 sensor timestamp (u32)
DualShock 4 common block (starts at data[1] on USB 0x01, data[3] on BT 0x11):
  +0 lx +1 ly +2 rx +3 ry +4..6 buttons[3] +7 L2 +8 R2 +9..10 timestamp +11 temp
  +12..17 gyro x,y,z  +18..23 accel x,y,z
buttons[0]: low nibble hat (0=N .. 7=NW, 8=neutral), Square 0x10, Cross 0x20,
            Circle 0x40, Triangle 0x80
buttons[1]: L1 0x01 R1 0x02 L2 0x04 R2 0x08 Create/Share 0x10 Options 0x20 L3 0x40 R3 0x80
buttons[2]: PS 0x01 Touchpad 0x02 (Mute 0x04 on DualSense)
"""
from __future__ import annotations

import struct
from dataclasses import dataclass

DUALSENSE = "dualsense"
DS4 = "ds4"
FORMATS = (DUALSENSE, DS4)

# VID:PID -> report layout.
KNOWN_DEVICES: dict[tuple[int, int], str] = {
    (0x054C, 0x0CE6): DUALSENSE,  # DualSense
    (0x054C, 0x0DF2): DUALSENSE,  # DualSense Edge
    (0x054C, 0x05C4): DS4,        # DualShock 4 v1
    (0x054C, 0x09CC): DS4,        # DualShock 4 v2
    (0x054C, 0x0BA0): DS4,        # DualShock 4 USB wireless adapter
    (0x1B1C, 0x3A29): DUALSENSE,  # Scuf Omega wireless receiver, PS5 mode (USB, 64 B report 0x01, 251 Hz)
}

# Devices that have no rumble motors: no output report is ever written to them.
# The Scuf Omega has none, and in PS5 mode it takes no DualSense output reports.
NO_RUMBLE: frozenset[tuple[int, int]] = frozenset({
    (0x1B1C, 0x3A29),
})

DS_USB_ID = 0x01
DS_BT_ID = 0x31
DS4_USB_ID = 0x01
DS4_BT_ID = 0x11

# Feature report IDs for factory IMU calibration.
DS_CALIB_ID = 0x05
DS_CALIB_LEN = 41
DS4_CALIB_USB_ID = 0x02
DS4_CALIB_USB_LEN = 37
DS4_CALIB_BT_ID = 0x05
DS4_CALIB_BT_LEN = 41

# Sensor timestamps (hid-playstation.c): DualSense u32 at common +27 in 1/3 us ticks;
# DualShock 4 u16 at common +9 in 16/3 us ticks. Wrap = modulus of the counter.
DS_TS_UNIT = 1e-6 / 3
DS_TS_WRAP = 1 << 32
DS4_TS_UNIT = 16e-6 / 3
DS4_TS_WRAP = 1 << 16


@dataclass
class PadState:
    lx: int = 128
    ly: int = 128
    rx: int = 128
    ry: int = 128
    l2: int = 0          # analog 0..255
    r2: int = 0
    hat: int = 8         # 0..7 clockwise from north, 8 = neutral
    square: bool = False
    cross: bool = False
    circle: bool = False
    triangle: bool = False
    l1: bool = False
    r1: bool = False
    l2_digital: bool = False
    r2_digital: bool = False
    create: bool = False
    options: bool = False
    l3: bool = False
    r3: bool = False
    ps: bool = False
    touchpad: bool = False
    gyro: tuple[int, int, int] = (0, 0, 0)    # raw s16, device axes
    accel: tuple[int, int, int] = (0, 0, 0)   # raw s16, device axes
    # The pad's own sensor timestamp: raw ticks, seconds per tick, wrap modulus.
    # None when the report is too short to carry one.
    timestamp: int | None = None
    ts_unit: float = 0.0
    ts_wrap: int = 0

    def button_names(self) -> list[str]:
        names = []
        for n in ("square", "cross", "circle", "triangle", "l1", "r1", "create",
                  "options", "l3", "r3", "ps", "touchpad"):
            if getattr(self, n):
                names.append(n)
        if self.l2_digital or self.l2:
            names.append("l2")
        if self.r2_digital or self.r2:
            names.append("r2")
        if self.hat < 8:
            names.append("hat%d" % self.hat)
        return names


def _state(lx, ly, rx, ry, l2, r2, b0, b1, b2, gyro, accel,
           timestamp=None, ts_unit=0.0, ts_wrap=0) -> PadState:
    return PadState(
        lx=lx, ly=ly, rx=rx, ry=ry, l2=l2, r2=r2,
        hat=b0 & 0x0F if (b0 & 0x0F) < 8 else 8,
        square=bool(b0 & 0x10), cross=bool(b0 & 0x20),
        circle=bool(b0 & 0x40), triangle=bool(b0 & 0x80),
        l1=bool(b1 & 0x01), r1=bool(b1 & 0x02),
        l2_digital=bool(b1 & 0x04), r2_digital=bool(b1 & 0x08),
        create=bool(b1 & 0x10), options=bool(b1 & 0x20),
        l3=bool(b1 & 0x40), r3=bool(b1 & 0x80),
        ps=bool(b2 & 0x01), touchpad=bool(b2 & 0x02),
        gyro=gyro, accel=accel,
        timestamp=timestamp, ts_unit=ts_unit, ts_wrap=ts_wrap,
    )


def parse_dualsense(data: bytes) -> PadState | None:
    if not data:
        return None
    if data[0] == DS_USB_ID:
        base = 1
    elif data[0] == DS_BT_ID:
        base = 2
    else:
        return None
    if len(data) < base + 27:
        return None
    gyro = struct.unpack_from("<3h", data, base + 15)
    accel = struct.unpack_from("<3h", data, base + 21)
    ts = None
    if len(data) >= base + 31:
        ts = struct.unpack_from("<I", data, base + 27)[0]
    return _state(data[base], data[base + 1], data[base + 2], data[base + 3],
                  data[base + 4], data[base + 5],
                  data[base + 7], data[base + 8], data[base + 9], gyro, accel,
                  ts, DS_TS_UNIT, DS_TS_WRAP)


def parse_ds4(data: bytes) -> PadState | None:
    if not data:
        return None
    if data[0] == DS4_USB_ID:
        base = 1
    elif data[0] == DS4_BT_ID:
        base = 3
    else:
        return None
    if len(data) < base + 24:
        return None  # includes the 10-byte BT "minimal" 0x01 report
    gyro = struct.unpack_from("<3h", data, base + 12)
    accel = struct.unpack_from("<3h", data, base + 18)
    ts = struct.unpack_from("<H", data, base + 9)[0]
    return _state(data[base], data[base + 1], data[base + 2], data[base + 3],
                  data[base + 7], data[base + 8],
                  data[base + 4], data[base + 5], data[base + 6], gyro, accel,
                  ts, DS4_TS_UNIT, DS4_TS_WRAP)


def parse_report(fmt: str, data: bytes) -> PadState | None:
    return parse_dualsense(data) if fmt == DUALSENSE else parse_ds4(data)


def is_bluetooth_report(fmt: str, data: bytes) -> bool:
    return bool(data) and data[0] == (DS_BT_ID if fmt == DUALSENSE else DS4_BT_ID)


def guess_format(data: bytes) -> str | None:
    """Best guess of the layout from one report; None when it cannot tell.

    Both layouts use report 0x01 with 64 bytes over USB, so the hat position tells
    them apart: at rest the hat nibble is 8, at data[8] on DualSense and at data[5]
    on DS4 (where the other byte is a trigger, normally 0).
    """
    if not data:
        return None
    if data[0] == DS_BT_ID:
        return DUALSENSE
    if data[0] == DS4_BT_ID:
        return DS4
    if data[0] == 0x01 and len(data) >= 28:
        h_ds, h_ds4 = data[8] & 0x0F, data[5] & 0x0F
        if h_ds == 8 and h_ds4 != 8:
            return DUALSENSE
        if h_ds4 == 8 and h_ds != 8:
            return DS4
    return None


# ---------------------------------------------------------------- calibration

@dataclass
class ImuCalibration:
    """Per-axis device calibration, axes in device order (x, y, z).

    gyro:  dps  = (raw - gyro_bias)  * gyro_dps_per_lsb
    accel: G    = (raw - accel_bias) * accel_g_per_lsb
    """
    gyro_bias: tuple[float, float, float] = (0.0, 0.0, 0.0)
    gyro_dps_per_lsb: tuple[float, float, float] = (1 / 16,) * 3
    accel_bias: tuple[float, float, float] = (0.0, 0.0, 0.0)
    accel_g_per_lsb: tuple[float, float, float] = (1 / 8192,) * 3
    from_device: bool = False


def parse_calibration(report: bytes, ds4_bluetooth: bool = False) -> ImuCalibration:
    """Parse DualSense feature 0x05 / DS4 feature 0x02 (USB) or 0x05 (BT).

    Same math as hid-playstation.c and SDL: gyro scale = (speed+ + speed-) /
    (axis+ - axis-), accel bias = plus - range/2, accel scale = 2 G / range.
    Unlike Linux (bias 0) the gyro zero bias is subtracted, as SDL does.
    Falls back to nominal scales (gyro 1/16 dps per LSB, accel 1/8192 G) when the
    report is short or the values are implausible (clone or broken device).
    """
    default = ImuCalibration()
    if len(report) < 35:
        return default
    s = lambda off: struct.unpack_from("<h", report, off)[0]
    gbias = (s(1), s(3), s(5))
    if ds4_bluetooth:
        plus = (s(7), s(9), s(11))
        minus = (s(13), s(15), s(17))
    else:
        plus = (s(7), s(11), s(15))
        minus = (s(9), s(13), s(17))
    speed_2x = s(19) + s(21)
    acc = [(s(23), s(25)), (s(27), s(29)), (s(31), s(33))]

    gscale, ascale, abias = [], [], []
    for i in range(3):
        denom = plus[i] - minus[i]
        if denom == 0 or speed_2x <= 0:
            return default
        gscale.append(speed_2x / denom)
        rng = acc[i][0] - acc[i][1]
        if rng == 0:
            return default
        abias.append(acc[i][0] - rng / 2)
        ascale.append(2.0 / rng)
    for i in range(3):
        if abs(gbias[i]) > 1024 or abs(abias[i]) > 1024:
            return default
        if abs(1 - gscale[i] * 16) > 0.5 or abs(1 - ascale[i] * 8192) > 0.5:
            return default
    return ImuCalibration(tuple(map(float, gbias)), tuple(gscale),
                          tuple(abias), tuple(ascale), True)


# ------------------------------------------------------------- output reports

def build_rumble_report(fmt: str, left: int, right: int) -> bytes:
    """USB output report that only drives the rumble motors.

    left = large (low frequency) motor, right = small (high frequency) motor, 0..255.
    DualSense: report 0x02, 63 bytes. valid_flag0 = compatible vibration (0x01) +
    haptics select (0x02), valid_flag2 = compatible vibration 2 (0x04) for newer
    firmware (same flags SDL sets). DualShock 4: report 0x05, 32 bytes,
    valid_flag0 = motor (0x01).
    """
    left = min(255, max(0, int(left)))
    right = min(255, max(0, int(right)))
    if fmt == DUALSENSE:
        rep = bytearray(63)
        rep[0] = 0x02
        rep[1] = 0x03
        rep[3] = right
        rep[4] = left
        rep[39] = 0x04
        return bytes(rep)
    rep = bytearray(32)
    rep[0] = 0x05
    rep[1] = 0x01
    rep[4] = right
    rep[5] = left
    return bytes(rep)
