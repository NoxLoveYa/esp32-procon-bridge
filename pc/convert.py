"""PlayStation pad state -> Nintendo Switch Pro Controller values.

Buttons, sticks, IMU and rumble decoding. Output matches PROTOCOL.md INPUT (0x10).

IMU axis mapping (PlayStation device axes -> Pro Controller axes)
=================================================================
PlayStation frame (DualSense and DualShock 4 share it; SDL passes the raw axes
through unchanged for both, SDL_hidapi_ps4.c / SDL_hidapi_ps5.c):
    +x = right, +y = up (out of the top face), +z = toward the player (back).
    Gyro axes are the same x, y, z, right-hand rule (pitch, yaw, roll order in the
    report). Resting flat, face up: accel y = +1 G.
Pro Controller frame (Linux hid-nintendo.c, joycon_parse_imu_report comment, and
dekuNukem imu_sensor_notes.md):
    +X = toward the triggers (away from the player), +Y = to the left,
    +Z = up (out of the buttons/sticks). Right-hand rule. Resting flat: accel Z = +1 G.
SDL's Switch driver (SDL_hidapi_switch.c, SendSensorUpdate) converts Pro -> SDL frame
as sdl = (-Y, +Z, -X). Inverting it gives:

    Switch X = -PS z          Switch accel X = -accel_z    Switch gyro X = -gyro_z
    Switch Y = -PS x          Switch accel Y = -accel_x    Switch gyro Y = -gyro_x
    Switch Z = +PS y          Switch accel Z = +accel_y    Switch gyro Z = +gyro_y

The matrix has determinant +1 (a pure rotation), so the same table is right for
the accelerometer (a vector) and the gyro (an angular velocity). Checks: turning
the pad left (counter-clockwise seen from above) gives gyro Z > 0 on both devices;
pitching the grip down / nose up gives the same sign as a Pro Controller held the
same way.

Mounting tilt (PROTOCOL.md "IMU convention"): a real Pro Controller's sensor frame
is rotated t = 9.67 deg about Y, so lying flat it reads accel (-688, 0, 4038), not
(0, 0, 4096). After the axis swap, accel and gyro are both rotated by
    X' = X*cos(t) - Z*sin(t)       Z' = X*sin(t) + Z*cos(t)       Y' = Y
The firmware serves the matching 0x6080 offsets.

Timing: the Switch wants 3 samples 5 ms apart per report. Each INPUT frame carries
the pad's IMU stream interpolated at t-10 ms, t-5 ms and t, oldest first, where t is
the time of the newest pad sample (ImuResampler, ImuClock). The window is anchored to
the newest sample, not to a fixed grid, so the PC adds no IMU delay.

Units:
    accel: G * 4096 (Pro Controller +-8 G range, 4096 LSB per G; hid-nintendo
           JC_IMU_ACCEL_RES_PER_G). Assumes the default accel calibration (coeff
           0x4000, origin 0).
    gyro:  dps * (13371 / 936) = 14.2842 LSB per dps, i.e. 70 mdps per digit, the
           factory scale from imu_sensor_notes.md ("gyro_cal_coeff = 936 /
           (cal_gyro_coeff - offset)" with the default coeff 13371 and offset 0;
           same constant as SDL_hidapi_switch.c SWITCH_GYRO_SCALE 14.2842). The
           ESP32 must report matching default calibration in its fake SPI flash.

Device calibration of the PlayStation pad (bias, per-axis scale) is applied first,
see parsers.parse_calibration.
"""
from __future__ import annotations

import math
import time

from parsers import ImuCalibration, PadState
from protocol import pack_imu, pack_stick

ACCEL_LSB_PER_G = 4096.0
GYRO_LSB_PER_DPS = 13371.0 / 936.0

TILT_DEG = 9.67
_SIN_T = math.sin(math.radians(TILT_DEG))
_COS_T = math.cos(math.radians(TILT_DEG))

# The firmware's stick calibration: center 2048, +-0x700 to the edges.
STICK_CENTER = 2048
STICK_RANGE = 0x700

LAYOUT_POSITIONAL = "positional"
LAYOUT_LABEL = "label"

# Pro Controller report bytes (PROTOCOL.md button bits).
R_Y, R_X, R_B, R_A, R_R, R_ZR = 0x01, 0x02, 0x04, 0x08, 0x40, 0x80
S_MINUS, S_PLUS, S_RSTICK, S_LSTICK, S_HOME, S_CAPTURE = 0x01, 0x02, 0x04, 0x08, 0x10, 0x20
L_DOWN, L_UP, L_RIGHT, L_LEFT, L_L, L_ZL = 0x01, 0x02, 0x04, 0x08, 0x40, 0x80

# hat value -> (up, right, down, left)
_HAT = {
    0: (1, 0, 0, 0), 1: (1, 1, 0, 0), 2: (0, 1, 0, 0), 3: (0, 1, 1, 0),
    4: (0, 0, 1, 0), 5: (0, 0, 1, 1), 6: (0, 0, 0, 1), 7: (1, 0, 0, 1),
}


def map_buttons(s: PadState, layout: str = LAYOUT_POSITIONAL,
                trigger_threshold: int = 30) -> bytes:
    """3 button bytes (right, shared, left) of a Pro Controller 0x30 report."""
    if layout == LAYOUT_LABEL:
        face = ((s.cross, R_A), (s.circle, R_B), (s.square, R_X), (s.triangle, R_Y))
    else:  # positional: bottom/right/left/top stay in place
        face = ((s.cross, R_B), (s.circle, R_A), (s.square, R_Y), (s.triangle, R_X))
    right = left = shared = 0
    for pressed, bit in face:
        if pressed:
            right |= bit
    if s.r1:
        right |= R_R
    if s.r2 >= trigger_threshold or s.r2_digital:
        right |= R_ZR
    if s.l1:
        left |= L_L
    if s.l2 >= trigger_threshold or s.l2_digital:
        left |= L_ZL
    if s.create:
        shared |= S_MINUS
    if s.options:
        shared |= S_PLUS
    if s.r3:
        shared |= S_RSTICK
    if s.l3:
        shared |= S_LSTICK
    if s.ps:
        shared |= S_HOME
    if s.touchpad:
        shared |= S_CAPTURE
    up, rt, dn, lf = _HAT.get(s.hat, (0, 0, 0, 0))
    if dn:
        left |= L_DOWN
    if up:
        left |= L_UP
    if rt:
        left |= L_RIGHT
    if lf:
        left |= L_LEFT
    return bytes((right, shared, left))


def _axis(v: int) -> float:
    """0..255 (128 = center) -> -1..1, exact at 0, 128 and 255."""
    return (v - 128) / 127.0 if v >= 128 else (v - 128) / 128.0


_AXIS_F = tuple(_axis(v) for v in range(256))   # per-report work: two lookups


def stick_to_switch(x: int, y: int, deadzone: float = 0.0) -> tuple[int, int]:
    """PlayStation stick (0..255, up = 0) -> Switch 12-bit (center 2048, up = larger).

    Full deflection maps to 2048 +- 1792 (the firmware's calibration range), clamped
    to 0..4095. The default deadzone is 0 because the Switch applies its own; a
    non-zero radial deadzone is rescaled so output rises smoothly from 0 at its edge.
    """
    nx, ny = _AXIS_F[x], -_AXIS_F[y]
    if deadzone <= 0.0:
        m2 = nx * nx + ny * ny
        if m2 > 1.0:   # corner of the square range: clamp to the unit circle
            k = 1.0 / math.sqrt(m2)
            nx, ny = nx * k, ny * k
        return _to12(nx), _to12(ny)
    mag = math.hypot(nx, ny)
    if mag <= deadzone:
        nx = ny = 0.0
    else:
        k = min(1.0, (mag - deadzone) / (1.0 - deadzone)) / mag
        nx, ny = nx * k, ny * k
    return _to12(nx), _to12(ny)


def _to12(n: float) -> int:
    v = STICK_CENTER + n * STICK_RANGE
    return min(4095, max(0, int(round(v))))


def _s16(v: float) -> int:
    v = round(v)
    return 32767 if v > 32767 else -32768 if v < -32768 else v


class ImuConverter:
    def __init__(self, cal: ImuCalibration | None = None) -> None:
        self.cal = cal or ImuCalibration()
        c = self.cal
        # Final unit scales folded into the per-axis calibration factors, so convert()
        # (once per pad report) is straight arithmetic with no list building.
        self._gb = tuple(c.gyro_bias)
        self._ab = tuple(c.accel_bias)
        self._gs = tuple(s * GYRO_LSB_PER_DPS for s in c.gyro_dps_per_lsb)
        self._as = tuple(s * ACCEL_LSB_PER_G for s in c.accel_g_per_lsb)

    def convert(self, gyro_raw, accel_raw) -> tuple[int, int, int, int, int, int]:
        """Raw device samples -> (ax, ay, az, gx, gy, gz) in Pro Controller units/axes."""
        gb, ab, gs, as_ = self._gb, self._ab, self._gs, self._as
        # Axis table in the module docstring: Switch (X, Y, Z) = (-z, -x, +y),
        # then the 9.67 deg mounting tilt about Y (the _tilt() formula, inlined).
        x = -(accel_raw[2] - ab[2]) * as_[2]
        y = -(accel_raw[0] - ab[0]) * as_[0]
        z = (accel_raw[1] - ab[1]) * as_[1]
        ax, az = x * _COS_T - z * _SIN_T, x * _SIN_T + z * _COS_T
        x = -(gyro_raw[2] - gb[2]) * gs[2]
        gy = -(gyro_raw[0] - gb[0]) * gs[0]
        z = (gyro_raw[1] - gb[1]) * gs[1]
        return (_s16(ax), _s16(y), _s16(az),
                _s16(x * _COS_T - z * _SIN_T), _s16(gy), _s16(x * _SIN_T + z * _COS_T))


def _tilt(x: float, y: float, z: float) -> tuple[float, float, float]:
    """Rotate by the Pro Controller's sensor mounting tilt, 9.67 deg about Y."""
    return x * _COS_T - z * _SIN_T, y, x * _SIN_T + z * _COS_T


# Lying flat on a real Pro Controller (PROTOCOL.md): accel (-688, 0, 4038), gyro 0.
NEUTRAL_IMU = (-688, 0, 4038, 0, 0, 0)

IMU_PERIOD = 0.005     # spacing of the 3 samples in an INPUT frame
IMU_STALL = 0.02       # no new pad sample for this long: the stream stalled, hold accel, gyro 0
_HISTORY = 0.05        # seconds of samples kept for interpolation (the window spans 10 ms)


class ImuResampler:
    """Linear interpolation of timestamped IMU samples into a 3-sample window.

    window() returns the stream at end-10 ms, end-5 ms and end, oldest first. `end`
    is the time of the newest sample: the window is anchored to it, not to a fixed
    grid, so the newest value sent is the newest value the pad produced and nothing
    is delayed on the PC. Once no sample has arrived for IMU_STALL of wall time,
    `end` moves on with the wall clock instead (so the window ends up holding the last
    sample), and it never moves backward. A stalled window has gyro 0 in all 3 samples
    (a held gyro would keep turning the Switch's camera) and keeps the last accel.
    Before the first sample and after the last one the nearest sample is held.
    """

    def __init__(self, period: float = IMU_PERIOD) -> None:
        self.period = period
        self._pts: list[tuple[float, tuple]] = []
        self._last_arrival = 0.0
        self._end = -math.inf    # newest window end returned so far

    def push(self, t: float, sample, arrival: float | None = None) -> None:
        """Add a sample taken at time t (seconds on the timeline of window's `now`).

        `arrival` is when it was received (default t); the stall test uses it, since t
        may trail the arrival time.
        """
        sample = tuple(sample)
        pts = self._pts
        self._last_arrival = t if arrival is None else arrival
        if pts and t <= pts[-1][0]:
            pts[-1] = (pts[-1][0], sample)   # same instant: the newest value wins
            return
        pts.append((t, sample))
        while len(pts) > 2 and pts[1][0] < t - _HISTORY:
            del pts[0]

    def window(self, now: float) -> list[tuple[int, int, int, int, int, int]]:
        pts = self._pts
        if not pts:
            return [NEUTRAL_IMU] * 3
        end = pts[-1][0]
        since = now - self._last_arrival
        stalled = since > IMU_STALL
        if stalled:
            end += since - IMU_STALL
        if end < self._end:
            end = self._end
        self._end = end
        p = self.period
        out = [self._at(end - 2 * p), self._at(end - p), self._at(end)]
        if stalled:
            # A held gyro value is a constant rotation to the Switch (the camera keeps
            # turning); a held accel is just "the pad is where it was". Gyro goes to 0.
            out = [(s[0], s[1], s[2], 0, 0, 0) for s in out]
        return out

    def _at(self, t: float) -> tuple[int, ...]:
        pts = self._pts
        if t <= pts[0][0]:
            return pts[0][1]
        if t >= pts[-1][0]:
            return pts[-1][1]
        i = len(pts) - 2
        while pts[i][0] > t:
            i -= 1
        (t0, a), (t1, b) = pts[i], pts[i + 1]
        f = (t - t0) / (t1 - t0)
        return tuple([round(x + (y - x) * f) for x, y in zip(a, b)])


class ImuClock:
    """Places each pad report on the local time.perf_counter() timeline.

    Uses the pad's own sensor timestamp when it behaves: a report burst drained
    from the OS queue then keeps the pad's real spacing instead of one arrival
    time. The device clock is mapped by an offset that never lets a report lie in
    the future (so it settles on the lowest latency seen) and is dropped for good,
    falling back to arrival time, when it misbehaves: repeated or implausibly
    large steps (a constant or garbage field), or a rate that disagrees with the
    PC clock. Use stamp() once per report, in order.
    """

    MAX_STEP = 0.1        # s between two reports; more (or 0) counts as a bad step
    MAX_LAG = 0.5         # s a mapped time may trail arrival before it is re-anchored
    RATE_WINDOW = 128     # good steps between two rate checks
    RATE_LIMITS = (0.8, 1.25)   # accepted device-seconds per PC-second

    def __init__(self) -> None:
        self.use_device = True
        self.good = 0
        self.bad = 0
        self._last_ticks: int | None = None
        self._dev_s = 0.0       # unwrapped device time since the first report
        self._anchor = 0.0      # local time of device time 0
        self._win = (0.0, 0.0)  # (device s, local s) at the last rate check
        self._win_min = math.inf  # lowest (arrival - device s) since the last rate check
        self._last_arrival = 0.0

    def stamp(self, arrival: float, s: PadState) -> float:
        if not self.use_device or s.timestamp is None or s.ts_unit <= 0 or s.ts_wrap <= 0:
            return arrival
        if self._last_ticks is None:
            self._last_ticks = s.timestamp
            self._last_arrival = arrival
            self._anchor = arrival
            self._win = (0.0, arrival)
            return arrival
        gap = arrival - self._last_arrival
        self._last_arrival = arrival
        delta = (s.timestamp - self._last_ticks) % s.ts_wrap
        self._last_ticks = s.timestamp
        dt = delta * s.ts_unit
        self._dev_s += dt
        if gap > s.ts_wrap * s.ts_unit / 2:
            # A stall longer than half the counter period: the step is aliased and
            # says nothing about the pad. Resync without counting it as bad.
            self._anchor = arrival - self._dev_s
            self._win = (self._dev_s, arrival)
            self._win_min = math.inf
            return arrival
        if delta == 0 or dt > self.MAX_STEP:
            self.bad += 1
            if self.bad >= 4 and self.bad * 8 > self.good:
                self.use_device = False
            self._anchor = arrival - self._dev_s   # resync on this arrival
            self._win_min = math.inf
            return arrival
        self.good += 1
        offset = arrival - self._dev_s
        self._win_min = min(self._win_min, offset)
        t = self._anchor + self._dev_s
        if t > arrival:
            self._anchor -= t - arrival
            t = arrival
        elif arrival - t > self.MAX_LAG:
            self._anchor += arrival - t
            self._win_min = offset
            t = arrival
        if self.good % self.RATE_WINDOW == 0:
            dev0, loc0 = self._win
            real = arrival - loc0
            if real > 0 and not self.RATE_LIMITS[0] <= (self._dev_s - dev0) / real <= self.RATE_LIMITS[1]:
                self.use_device = False
            self._win = (self._dev_s, arrival)
            # Follow the lowest offset both ways: a pad clock slower than the PC's
            # makes arrival - device time creep up, and the anchor must creep with it.
            self._anchor = self._win_min
            self._win_min = math.inf
        return t


class Converter:
    """Turns PadState updates into INPUT payloads."""

    def __init__(self, cal: ImuCalibration | None = None, layout: str = LAYOUT_POSITIONAL,
                 deadzone: float = 0.0, trigger_threshold: int = 30) -> None:
        self.layout = layout
        self.deadzone = deadzone
        self.trigger_threshold = trigger_threshold
        self.imu = ImuConverter(cal)
        self.clock = ImuClock()
        self.resampler = ImuResampler()
        self.state = PadState()
        self._head = b""    # buttons + sticks of the latest report, 9 bytes
        self._last_sample = None   # (timestamp, gyro, accel) of the last report fed to the IMU path

    def update(self, s: PadState, arrival: float | None = None) -> None:
        """Feed one pad report; `arrival` is its time.perf_counter() read time."""
        if arrival is None:
            arrival = time.perf_counter()
        self.state = s
        self._head = self._build_head(s)
        sample = (s.timestamp, s.gyro, s.accel)
        if s.timestamp is not None and sample == self._last_sample:
            # The same sensor timestamp and the same IMU values again: not a new sample, a
            # repeat (the Omega receiver re-sends its last report byte for byte while the pad
            # is off). It must not refresh the resampler's last arrival, so once it has gone
            # on for IMU_STALL of wall time the window reads as stalled (gyro 0). It also
            # stays out of ImuClock, where a zero step would count against the pad clock.
            # (A pad whose timestamp is constant but whose gyro/accel still change is not
            # caught here; ImuClock drops its timestamp and falls back to arrival time.)
            return
        self._last_sample = sample
        self.resampler.push(self.clock.stamp(arrival, s), self.imu.convert(s.gyro, s.accel), arrival)

    def _build_head(self, s: PadState) -> bytes:
        return (map_buttons(s, self.layout, self.trigger_threshold)
                + pack_stick(*stick_to_switch(s.lx, s.ly, self.deadzone))
                + pack_stick(*stick_to_switch(s.rx, s.ry, self.deadzone)))

    def payload(self, now: float | None = None) -> bytes:
        """INPUT payload (45 bytes) for the latest report; `now` only matters for a stalled stream."""
        if now is None:
            now = time.perf_counter()
        if not self._head:   # nothing fed yet: neutral pad
            self._head = self._build_head(self.state)
        return self._head + pack_imu(self.resampler.window(now))


# ----------------------------------------------------------------- rumble

_LOW_AMP = (0.0, 0.007843, 0.011823, 0.014061, 0.016720, 0.019885, 0.023648, 0.028123,
            0.033442, 0.039771, 0.047296, 0.056246, 0.066886, 0.079542, 0.094592, 0.112491)


def amp_from_code(code: int) -> float:
    """Encoded HD-rumble amplitude 0..127 -> linear amplitude (dekuNukem rumble_data_table.md).

    The Switch's amplitude byte is code * 2. Above code 31 the amplitude is
    2^(code/32) / 8.7, for 16..31 it is 2^(code/16) / 17, below that a lookup
    table. Code 100 is 1.0; values above are unsafe for the Joy-Con and clipped.
    """
    code = min(127, max(0, int(code)))
    if code < 16:
        amp = _LOW_AMP[code]
    elif code < 32:
        amp = 2 ** (code / 16) / 17
    else:
        amp = 2 ** (code / 32) / 8.7
    return min(1.0, amp)


def decode_actuator(b: bytes) -> float:
    """4 HD-rumble bytes of one actuator -> amplitude 0..1 (max of both bands).

    Byte 0 = HF freq low, byte 1 = HF amp (even) | HF freq bit 8, byte 2 = LF freq
    | 0x80 when the low band amp code is odd, byte 3 = LF amp = 0x40 + code // 2.
    Neutral 00 01 40 40 decodes to 0.
    """
    hf_code = (b[1] & 0xFE) >> 1
    lf_code = max(0, b[3] - 0x40) * 2 + (b[2] >> 7)
    return max(amp_from_code(hf_code), amp_from_code(lf_code))


def decode_rumble(payload: bytes) -> tuple[float, float]:
    """RUMBLE frame payload (left 4 bytes, right 4 bytes) -> (left, right) amplitude 0..1."""
    if len(payload) != 8:
        raise ValueError("rumble payload must be 8 bytes")
    return decode_actuator(payload[0:4]), decode_actuator(payload[4:8])


def rumble_to_motors(payload: bytes) -> tuple[int, int]:
    """(large motor, small motor) 0..255 for the PlayStation pad.

    Left actuator drives the large (low frequency) motor, right drives the small one.
    """
    left, right = decode_rumble(payload)
    return int(round(left * 255)), int(round(right * 255))
