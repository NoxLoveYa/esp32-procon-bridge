import math

import pytest

import convert
import parsers
from convert import (Converter, ImuClock, ImuConverter, ImuResampler, decode_rumble,
                     map_buttons, rumble_to_motors, stick_to_switch)
from parsers import (DS4, DUALSENSE, ImuCalibration, PadState, guess_format,
                     parse_calibration, parse_ds4, parse_dualsense, parse_report)
from reports import calibration_report, ds4_report, dualsense_report

# Right byte: Y 01 X 02 B 04 A 08 R 40 ZR 80 | shared: Minus 01 Plus 02 RStick 04 LStick 08
# Home 10 Capture 20 | left: Down 01 Up 02 Right 04 Left 08 L 40 ZL 80
Y, X, B, A = 0x01, 0x02, 0x04, 0x08

FACE_BITS = {"square": 0x10, "cross": 0x20, "circle": 0x40, "triangle": 0x80}
BUILDERS = {DUALSENSE: dualsense_report, DS4: ds4_report}


def buttons_for(fmt, layout="positional", **kw):
    st = parse_report(fmt, BUILDERS[fmt](**kw))
    assert st is not None
    return map_buttons(st, layout)


# ----------------------------------------------------------------- buttons

@pytest.mark.parametrize("fmt", [DUALSENSE, DS4])
@pytest.mark.parametrize("bt", [False, True])
def test_face_buttons_positional(fmt, bt):
    expect = {"cross": B, "circle": A, "square": Y, "triangle": X}
    for name, sw in expect.items():
        got = buttons_for(fmt, b0=0x08 | FACE_BITS[name], bt=bt)
        assert got == bytes([sw, 0, 0]), name


@pytest.mark.parametrize("fmt", [DUALSENSE, DS4])
def test_face_buttons_label_layout(fmt):
    expect = {"cross": A, "circle": B, "square": X, "triangle": Y}
    for name, sw in expect.items():
        got = buttons_for(fmt, "label", b0=0x08 | FACE_BITS[name])
        assert got == bytes([sw, 0, 0]), name


@pytest.mark.parametrize("fmt", [DUALSENSE, DS4])
def test_shoulders_system_and_stick_clicks(fmt):
    # L1 R1 Create Options L3 R3 | PS Touchpad
    got = buttons_for(fmt, b0=0x08, b1=0x01 | 0x02 | 0x10 | 0x20 | 0x40 | 0x80, b2=0x01 | 0x02)
    right = 0x40                      # R
    shared = 0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20  # Minus Plus RStick LStick Home Capture
    left = 0x40                       # L
    assert got == bytes([right, shared, left])


@pytest.mark.parametrize("fmt", [DUALSENSE, DS4])
def test_dpad_all_directions(fmt):
    expect = {0: 0x02, 1: 0x02 | 0x04, 2: 0x04, 3: 0x04 | 0x01, 4: 0x01,
              5: 0x01 | 0x08, 6: 0x08, 7: 0x08 | 0x02, 8: 0}
    for hat, bits in expect.items():
        assert buttons_for(fmt, b0=hat)[2] == bits, hat


@pytest.mark.parametrize("fmt", [DUALSENSE, DS4])
def test_triggers_threshold(fmt):
    st = parse_report(fmt, BUILDERS[fmt](l2=29, r2=30))
    assert st.l2 == 29 and st.r2 == 30
    assert map_buttons(st, trigger_threshold=30) == bytes([0x80, 0, 0])      # ZR only
    assert map_buttons(st, trigger_threshold=29) == bytes([0x80, 0, 0x80])   # ZL and ZR
    assert map_buttons(st, trigger_threshold=200) == bytes([0, 0, 0])


def test_mixed_state_has_no_cross_talk():
    st = parse_dualsense(dualsense_report(b0=0x20 | 0x04, b1=0x04, l2=255))  # cross, hat S, L2
    assert map_buttons(st) == bytes([B, 0, 0x01 | 0x80])  # B | Down + ZL


# ------------------------------------------------------------------ parsing

def test_parse_values_and_bluetooth_offsets():
    for bt in (False, True):
        st = parse_dualsense(dualsense_report(10, 20, 30, 40, 50, 60, gyro=(1, -2, 3),
                                              accel=(-4, 5, -6), bt=bt))
        assert (st.lx, st.ly, st.rx, st.ry, st.l2, st.r2) == (10, 20, 30, 40, 50, 60)
        assert st.gyro == (1, -2, 3) and st.accel == (-4, 5, -6)
        st = parse_ds4(ds4_report(10, 20, 30, 40, 50, 60, gyro=(1, -2, 3),
                                  accel=(-4, 5, -6), bt=bt))
        assert (st.lx, st.ly, st.rx, st.ry, st.l2, st.r2) == (10, 20, 30, 40, 50, 60)
        assert st.gyro == (1, -2, 3) and st.accel == (-4, 5, -6)


def test_parse_sensor_timestamp():
    st = parse_dualsense(dualsense_report(ts=0x01020304))
    assert st.timestamp == 0x01020304
    assert st.ts_unit == pytest.approx(1e-6 / 3) and st.ts_wrap == 1 << 32
    for bt in (False, True):
        st = parse_ds4(ds4_report(ts=0xBEEF, bt=bt))
        assert st.timestamp == 0xBEEF
        assert st.ts_unit == pytest.approx(16e-6 / 3) and st.ts_wrap == 1 << 16
    # a DualSense report too short to hold the timestamp still parses, without one
    assert parse_dualsense(dualsense_report()[:28]).timestamp is None


def test_parse_rejects_wrong_or_short_reports():
    assert parse_dualsense(b"") is None
    assert parse_dualsense(bytes(10)) is None
    assert parse_dualsense(bytes([0x01]) + bytes(9)) is None
    assert parse_ds4(bytes([0x01]) + bytes(9)) is None   # BT "minimal" 10-byte report
    assert parse_dualsense(ds4_report(bt=True)) is None  # id 0x11


def test_guess_format():
    assert guess_format(dualsense_report()) == DUALSENSE
    assert guess_format(ds4_report()) == DS4
    assert guess_format(dualsense_report(bt=True)) == DUALSENSE
    assert guess_format(ds4_report(bt=True)) == DS4
    assert guess_format(b"") is None


# ------------------------------------------------------------------- sticks

def test_stick_center_and_extremes():
    # The firmware's calibration: center 2048, +-0x700 to the edges.
    assert stick_to_switch(128, 128, 0.0) == (2048, 2048)
    assert stick_to_switch(0, 128, 0.0) == (2048 - 1792, 2048)       # left
    assert stick_to_switch(255, 128, 0.0) == (2048 + 1792, 2048)     # right
    assert stick_to_switch(128, 0, 0.0) == (2048, 2048 + 1792)       # PS up = 0 -> Switch up = larger
    assert stick_to_switch(128, 255, 0.0) == (2048, 2048 - 1792)     # down


def test_stick_default_deadzone_is_zero():
    # 1/127 of full deflection is passed through (the Switch applies its own deadzone)
    assert stick_to_switch(129, 128) == (2048 + round(1792 / 127), 2048)
    assert Converter().deadzone == 0.0


def test_stick_deadzone():
    assert stick_to_switch(128 + 5, 128 - 5, 0.1) == (2048, 2048)
    x, _ = stick_to_switch(255, 128, 0.1)
    assert x == 2048 + 1792
    x, _ = stick_to_switch(128 + 64, 128, 0.1)
    assert 2048 < x < 3100
    # diagonal at full deflection stays inside the 12-bit range, and inside +-1792
    sx, sy = stick_to_switch(255, 0, 0.05)
    assert 0 <= sx <= 4095 and 0 <= sy <= 4095
    assert math.hypot(sx - 2048, sy - 2048) <= 1792.5


# ---------------------------------------------------------------------- IMU

def flat_converter():
    # plus/minus = +-8192, bias 0: 1 G = 8192 LSB, gyro 1080/16384 dps per LSB
    return ImuConverter(parse_calibration(calibration_report()))


def test_resting_flat_gives_mounting_tilt_values():
    # A flat Pro Controller reads (-688, 0, 4038), not (0, 0, 4096): 9.67 deg tilt about Y.
    imu = flat_converter().convert((0, 0, 0), (0, 8192, 0))
    assert imu == (-688, 0, 4038, 0, 0, 0)
    assert convert.NEUTRAL_IMU == (-688, 0, 4038, 0, 0, 0)
    assert imu == convert.NEUTRAL_IMU


def test_tilt_formula():
    t = math.radians(9.67)
    x, y, z = convert._tilt(1000.0, 7.0, 2000.0)
    assert x == pytest.approx(1000 * math.cos(t) - 2000 * math.sin(t))
    assert y == 7.0
    assert z == pytest.approx(1000 * math.sin(t) + 2000 * math.cos(t))


def test_accel_axis_signs():
    c = flat_converter()
    # PS +x (right) -> Switch Y negative (Y is not tilted)
    assert c.convert((0, 0, 0), (8192, 0, 0))[:3] == (0, -4096, 0)
    assert c.convert((0, 0, 0), (-8192, 0, 0))[:3] == (0, 4096, 0)
    # PS +z (toward player) -> Switch X negative, then tilted: (-cos, 0, -sin) * 4096
    assert c.convert((0, 0, 0), (0, 0, 8192))[:3] == (-4038, 0, -688)
    # PS -y (upside down) -> Switch Z negative, tilted: (+sin, 0, -cos) * 4096
    assert c.convert((0, 0, 0), (0, -8192, 0))[:3] == (688, 0, -4038)


def test_gyro_scale_and_signs():
    c = flat_converter()
    cos_t, sin_t = math.cos(math.radians(9.67)), math.sin(math.radians(9.67))
    dps_per_lsb = 1080 / 16384
    raw = round(100 / dps_per_lsb)   # about 100 dps
    expect = 100 * 13371 / 936
    # turning left (counter-clockwise seen from above) = +yaw = PS +y -> Switch +Z (then tilted)
    imu = c.convert((0, raw, 0), (0, 0, 0))
    assert imu[4] == 0
    assert imu[3] == pytest.approx(-expect * sin_t, abs=3)
    assert imu[5] == pytest.approx(expect * cos_t, abs=3)
    # PS +x -> Switch Y negative (not tilted)
    imu = c.convert((raw, 0, 0), (0, 0, 0))
    assert imu[4] == pytest.approx(-expect, abs=3) and imu[3] == 0 and imu[5] == 0
    # PS +z -> Switch X negative (then tilted)
    imu = c.convert((0, 0, raw), (0, 0, 0))
    assert imu[3] == pytest.approx(-expect * cos_t, abs=3) and imu[4] == 0
    assert imu[5] == pytest.approx(-expect * sin_t, abs=3)


def test_calibration_bias_and_scale_applied():
    cal = parse_calibration(calibration_report(
        gyro_bias=(20, -10, 5), speed=(540, 540),
        accel=((8192, -8192), (8300, -8100), (8192, -8192))))
    assert cal.from_device
    c = ImuConverter(cal)
    # accel y: bias 100, range 16400 -> raw 8300 is exactly 1 G
    assert c.convert((20, -10, 5), (0, 8300, 0)) == (-688, 0, 4038, 0, 0, 0)
    # gyro at bias reads zero
    assert c.convert((20, -10, 5), (0, 0, 0))[3:] == (0, 0, 0)
    # a miscalibrated accel (range 18000) scales by 2 G / range
    cal2 = parse_calibration(calibration_report(accel=((9000, -9000),) * 3))
    az = ImuConverter(cal2).convert((0, 0, 0), (0, 8192, 0))[2]
    assert az == pytest.approx(4096 * math.cos(math.radians(9.67)) * 16384 / 18000, abs=2)


def test_ds4_bluetooth_calibration_order():
    cal = parse_calibration(calibration_report(
        report_id=0x05, ds4_bluetooth=True,
        gyro_plus=(8000, 8200, 8400), gyro_minus=(-8000, -8200, -8400)), ds4_bluetooth=True)
    assert cal.from_device
    assert cal.gyro_dps_per_lsb[0] == pytest.approx(1080 / 16000)
    assert cal.gyro_dps_per_lsb[1] == pytest.approx(1080 / 16400)
    assert cal.gyro_dps_per_lsb[2] == pytest.approx(1080 / 16800)
    usb = parse_calibration(calibration_report(
        report_id=0x02, length=37, gyro_plus=(8000, 8200, 8400), gyro_minus=(-8000, -8200, -8400)))
    assert usb.gyro_dps_per_lsb == cal.gyro_dps_per_lsb


def test_bad_calibration_falls_back_to_nominal():
    nominal = ImuCalibration()
    assert parse_calibration(b"\x05" + bytes(10)) == nominal               # too short
    assert not parse_calibration(bytes(41)).from_device                    # all zero
    broken = calibration_report(accel=((100, -100),) * 3)                  # absurd scale
    assert not parse_calibration(broken).from_device
    # nominal: 8192 LSB = 1 G, 16 LSB = 1 dps
    imu = ImuConverter(nominal).convert((0, 160, 0), (0, 8192, 0))
    assert imu[2] == 4038 and imu[5] == pytest.approx(
        10 * 13371 / 936 * math.cos(math.radians(9.67)), abs=1)


def test_imu_saturates_instead_of_wrapping():
    c = ImuConverter(ImuCalibration(gyro_dps_per_lsb=(1.0,) * 3, accel_g_per_lsb=(1.0,) * 3))
    assert c.convert((0, 32767, 0), (0, 32767, 0))[2:6:3] == (32767, 32767)
    assert c.convert((0, -32768, 0), (0, -32768, 0))[2:6:3] == (-32768, -32768)


# --------------------------------------------------- IMU resampling and timing

DS_TICK = 1e-6 / 3          # DualSense sensor timestamp tick, seconds


def ramp_state(i, step=0.004, ts=True):
    """Report i of a pad streaming every `step` s: gyro y rises 100 raw counts per report."""
    return PadState(gyro=(0, 100 * i, 0), accel=(0, 8192, 0),
                    timestamp=round(i * step / DS_TICK) if ts else None,
                    ts_unit=DS_TICK, ts_wrap=1 << 32)


def imu_from(payload):
    vals = [int.from_bytes(payload[9 + 2 * k:11 + 2 * k], "little", signed=True) for k in range(18)]
    return [tuple(vals[6 * s:6 * s + 6]) for s in range(3)]


def test_resampler_window_is_anchored_to_the_newest_sample():
    base = 100.0
    r = ImuResampler()
    assert r.window(base) == [convert.NEUTRAL_IMU] * 3           # nothing received yet
    for i in range(20):                                           # 4 ms spacing, value = t in us
        t = base + 0.004 * i
        r.push(t, (round((t - base) * 1e6), 0, 0, 0, 0, 0))
    # newest sample at 76 ms: the window is t-10, t-5, t = 66, 71, 76 ms, oldest first
    assert [s[0] for s in r.window(base + 0.076)] == [66000, 71000, 76000]
    assert [s[0] for s in r.window(base + 0.080)] == [66000, 71000, 76000]  # 4 ms later, no new sample
    r.push(base + 0.080, (80000, 0, 0, 0, 0, 0))
    assert [s[0] for s in r.window(base + 0.080)] == [70000, 75000, 80000]  # slid with the newest sample


def test_resampler_newest_value_is_the_newest_sample_whatever_the_timing():
    # No fixed grid: with irregular spacing (jitter, a late report) the window still ends
    # exactly on the newest sample, so the PC adds no IMU delay.
    r = ImuResampler()
    t = 7.0
    for i, gap in enumerate([0.0041, 0.0039, 0.0052, 0.0033, 0.0047, 0.0040, 0.0061, 0.0030] * 4):
        t += gap
        r.push(t, (i, 0, 0, 0, 0, 0))
        w = r.window(t)
        assert w[2] == (i, 0, 0, 0, 0, 0)                         # newest sample, untouched
        if i >= 6:                                                # enough history for t-10 ms
            # the older two are interpolated at t-5 ms and t-10 ms: earlier samples, in order
            assert w[0][0] <= w[1][0] <= w[2][0] and w[0][0] < w[2][0]


def test_resampler_window_samples_are_5ms_apart_in_time():
    r = ImuResampler()
    for i in range(30):                                           # value = t in us, linear in time
        t = 3.0 + 0.0043 * i
        r.push(t, (round((t - 3.0) * 1e6), 0, 0, 0, 0, 0))
    w = r.window(3.0 + 0.0043 * 29)
    newest = round(0.0043 * 29 * 1e6)
    assert [s[0] for s in w] == [newest - 10000, newest - 5000, newest]


def test_resampler_stalled_window_moves_with_the_wall_clock_and_never_back():
    r = ImuResampler()
    for i in range(10):
        r.push(5.0 + 0.004 * i, (100 * i, 0, 0, 0, 0, 0), 5.0 + 0.004 * i)
    last = 5.0 + 0.004 * 9
    assert r.window(last + 0.015)[2][0] == 900                    # 15 ms silent: still the newest sample
    stalled = r.window(last + 0.040)                              # 40 ms silent: end moved on 20 ms
    assert stalled[2] == (900, 0, 0, 0, 0, 0)                     # holds the last value
    assert r._end == pytest.approx(last + 0.020)
    r.push(last + 0.041, (1000, 0, 0, 0, 0, 0))                   # the stream returns
    assert r.window(last + 0.041)[2] == (1000, 0, 0, 0, 0, 0)
    assert r._end >= last + 0.020                                 # never backward

def test_resampler_holds_last_value_when_stream_stalls_and_at_start():
    r = ImuResampler()
    r.push(5.0, (7, 0, 0, 0, 0, 0))
    assert r.window(5.0) == [(7, 0, 0, 0, 0, 0)] * 3             # one sample: held
    r.push(5.004, (11, 0, 0, 0, 0, 0))
    r.push(5.008, (15, 0, 0, 0, 0, 0))
    assert r.window(5.5) == [(15, 0, 0, 0, 0, 0)] * 3            # stalled for 0.5 s: hold
    r.push(5.008, (16, 0, 0, 0, 0, 0))                            # same instant: newest wins
    assert r.window(5.5)[-1] == (16, 0, 0, 0, 0, 0)


def test_clock_burst_keeps_the_pads_own_spacing():
    clk = ImuClock()
    base = 50.0
    times = [clk.stamp(base + 0.004 * i, ramp_state(i)) for i in range(50)]
    # a stall, then 5 queued reports arrive together
    burst_arrival = base + 0.004 * 54
    times += [clk.stamp(burst_arrival, ramp_state(i)) for i in range(50, 55)]
    assert clk.use_device
    assert times == sorted(times)
    for i, t in enumerate(times):
        assert t == pytest.approx(base + 0.004 * i, abs=1e-6)
    assert all(t <= burst_arrival + 1e-9 for t in times)


def test_clock_handles_counter_wrap():
    clk = ImuClock()
    unit, step = 16e-6 / 3, 0.004
    times = []
    for i in range(30):
        st = PadState(timestamp=(65000 + round(i * step / unit)) % 65536, ts_unit=unit, ts_wrap=1 << 16)
        times.append(clk.stamp(10.0 + step * i, st))
    assert clk.use_device
    assert all(b - a == pytest.approx(step, abs=1e-6) for a, b in zip(times, times[1:]))


def test_clock_falls_back_to_arrival_when_timestamp_is_constant():
    clk = ImuClock()
    arrivals = [20.0 + 0.004 * i for i in range(10)]
    got = [clk.stamp(a, PadState(timestamp=0, ts_unit=DS_TICK, ts_wrap=1 << 32)) for a in arrivals]
    assert got == arrivals
    assert not clk.use_device


def test_clock_falls_back_when_timestamp_rate_disagrees_with_pc_clock():
    clk = ImuClock()
    for i in range(140):   # the pad claims 4 ms per report, reports arrive every 8 ms
        clk.stamp(30.0 + 0.008 * i, ramp_state(i))
    assert not clk.use_device
    assert clk.stamp(40.0, ramp_state(500)) == 40.0               # arrival time from now on


def test_clock_without_timestamps_uses_arrival():
    clk = ImuClock()
    assert clk.stamp(3.25, PadState()) == 3.25
    assert clk.use_device


@pytest.mark.parametrize("ppm", [0, 30, -30])
def test_pad_clock_drift_never_stalls_the_imu_window(ppm):
    # The pad's clock runs ppm parts per million fast (+) or slow (-) against the PC's.
    # A slow clock used to lag further behind arrival until the window read as stalled.
    conv = Converter()
    step, total = 0.004, 1200.0
    base, scale = 500.0, 1 + ppm * 1e-6
    ident = n = 0
    clk = ImuClock()                    # same stream: its mapped time must keep up with arrival
    for i in range(int(total / step)):
        arrival = base + step * i
        st = PadState(gyro=(0, 100 * (i % 100) + 1, 0), accel=(0, 8192, 0),
                      timestamp=round(i * step * scale / DS_TICK) % (1 << 32),
                      ts_unit=DS_TICK, ts_wrap=1 << 32)
        conv.update(st, arrival)
        lag = arrival - clk.stamp(arrival, st)
        assert lag < 0.005
        if i % 2 == 0:
            w = imu_from(conv.payload(arrival))
            n += 1
            ident += w[0] == w[1] == w[2]
    assert conv.clock.use_device
    assert ident < 0.01 * n, (ppm, ident, n)


def test_clock_resyncs_after_a_stall_longer_than_one_timestamp_wrap():
    clk = ImuClock()
    unit, step, wrap = 16e-6 / 3, 0.004, 1 << 16     # the DS4 counter wraps every 349.5 ms
    dev = 0.0
    arrival = 70.0
    for i in range(400):
        if i == 100:
            arrival += 0.4                            # stall: 400 ms, aliases to a 50 ms step
            dev += 0.4
        t = clk.stamp(arrival, PadState(timestamp=round(dev / unit) % wrap, ts_unit=unit, ts_wrap=wrap))
        assert t <= arrival + 1e-9
        arrival += step
        dev += step
    assert clk.use_device
    assert clk.bad == 0


def test_converter_sends_the_window_ending_at_the_newest_sample():
    base = 10.0
    conv = Converter()
    for i in range(20):
        conv.update(ramp_state(i), base + 0.004 * i)

    def expect(t):   # what the gyro ramp reads at t seconds after the first report
        return conv.imu.convert((0, 100 * t / 0.004, 0), (0, 8192, 0))

    def check(payload, times):
        got = imu_from(payload)
        for sample, t in zip(got, times):
            assert all(abs(a - b) <= 2 for a, b in zip(sample, expect(t))), (t, sample, expect(t))

    check(conv.payload(base + 0.076), (0.066, 0.071, 0.076))     # t-10, t-5, t: oldest first
    check(conv.payload(base + 0.079), (0.066, 0.071, 0.076))     # no new report: same window
    conv.update(ramp_state(20), base + 0.080)
    check(conv.payload(base + 0.080), (0.070, 0.075, 0.080))     # anchored to the new report
    # the newest sample is exactly the newest report's value: zero IMU delay on the PC
    assert imu_from(conv.payload(base + 0.080))[2] == conv.imu.convert((0, 100 * 20, 0), (0, 8192, 0))
    # stall: all three samples hold the last accel, with gyro 0 (a held gyro keeps turning)
    last = imu_from(conv.payload(base + 2.0))
    assert last == [last[0]] * 3
    held = expect(0.080)
    assert last[0][3:] == (0, 0, 0) and held[3:] != (0, 0, 0)
    assert all(abs(a - b) <= 2 for a, b in zip(last[0][:3], held[:3]))


def test_resampler_stall_returns_gyro_0_in_all_3_samples_and_keeps_the_accel():
    r = ImuResampler()
    for i in range(10):
        r.push(5.0 + 0.004 * i, (100 * i, -50, 4000, 300 + i, -400, 500), 5.0 + 0.004 * i)
    last = 5.0 + 0.004 * 9
    live = r.window(last + 0.015)                                  # 15 ms: not a stall yet
    assert all(s[3:] != (0, 0, 0) for s in live)
    for wait in (0.0201, 0.05, 3.0):                               # beyond IMU_STALL, however long
        w = r.window(last + wait)
        assert len(w) == 3
        assert all(s[3:] == (0, 0, 0) for s in w)
        assert w[2][:3] == (900, -50, 4000)                        # accel of the newest sample
        assert all(s[1:3] == (-50, 4000) for s in w)
    r.push(last + 5.1, (1000, -50, 4000, 301, -400, 500), last + 5.1)   # the stream returns
    assert r.window(last + 5.1)[2] == (1000, -50, 4000, 301, -400, 500)


def test_resampler_stall_with_a_single_sample_keeps_accel_and_zeroes_gyro():
    r = ImuResampler()
    r.push(1.0, (7, 8, 9, 10, 11, 12), 1.0)
    assert r.window(1.01) == [(7, 8, 9, 10, 11, 12)] * 3
    assert r.window(1.05) == [(7, 8, 9, 0, 0, 0)] * 3


def test_converter_repeated_identical_reports_for_over_20ms_are_a_stall():
    # The Omega receiver re-sends its last report byte for byte while the pad is off:
    # same sensor timestamp, same gyro, same accel, at the usual 250 Hz.
    base = 10.0
    conv = Converter()
    for i in range(20):
        conv.update(ramp_state(i), base + 0.004 * i)
    fresh_at = base + 0.004 * 19
    live_accel = imu_from(conv.payload(fresh_at))[2][:3]
    for k in range(1, 40):
        t = fresh_at + 0.004 * k
        conv.update(ramp_state(19), t)
        got = imu_from(conv.payload(t))
        if t - fresh_at <= 0.020:              # up to IMU_STALL: still the live window
            assert got[2][3:] != (0, 0, 0)
        else:
            assert all(s[3:] == (0, 0, 0) for s in got), k
            assert all(s[:3] == live_accel for s in got)
    assert conv.clock.use_device and conv.clock.bad == 0        # repeats never reached ImuClock
    # the pad comes back with a new timestamp: gyro is live again
    back = fresh_at + 0.004 * 40
    conv.update(ramp_state(60), back)
    assert imu_from(conv.payload(back))[2][3:] != (0, 0, 0)


def test_converter_repeats_dont_stall_a_pad_whose_timestamp_is_constant_but_whose_gyro_moves():
    # An adapter with a garbage constant timestamp field: the values still change, so the
    # reports are real samples (ImuClock drops the timestamp and uses arrival time).
    base = 10.0
    conv = Converter()
    for i in range(60):
        st = ramp_state(i)
        st.timestamp = 12345
        conv.update(st, base + 0.004 * i)
    got = imu_from(conv.payload(base + 0.004 * 59))
    assert got[2][3:] != (0, 0, 0)
    assert not conv.clock.use_device


def test_converter_reports_without_a_timestamp_are_never_dropped_as_repeats():
    conv = Converter()
    st = ramp_state(5, ts=False)
    for k in range(10):
        conv.update(st, 3.0 + 0.004 * k)                        # identical, but no timestamp to judge by
    assert imu_from(conv.payload(3.0 + 0.036))[2][3:] != (0, 0, 0)

def test_converter_without_pad_timestamps_uses_arrival_time():
    base = 10.0
    conv = Converter()
    for i in range(20):
        conv.update(ramp_state(i, ts=False), base + 0.004 * i)
    got = imu_from(conv.payload(base + 0.076))
    # gyro y -> Switch Z (x cos), later samples are larger
    gz = [g[5] for g in got]
    assert gz[0] < gz[1] < gz[2]
    assert gz[1] - gz[0] == pytest.approx(gz[2] - gz[1], abs=2)


def test_converter_payload_end_to_end():
    cal = parse_calibration(calibration_report())
    conv = Converter(cal, deadzone=0.0)
    conv.update(parse_dualsense(dualsense_report(
        lx=0, ly=128, rx=128, ry=0, b0=0x08 | 0x20, b1=0x02, accel=(0, 8192, 0))), 1.0)
    p = conv.payload(1.0)
    assert len(p) == 45
    assert p[0:3] == bytes([B | 0x40, 0, 0])
    assert p[3:6] == bytes([0x00, 0x01, 0x80])          # x=256 (left, full), y=2048
    assert p[6:9] == bytes([0x00, 0x08, 0xF0])          # x=2048, y=3840 (up, full)
    # one sample so far: held for all three; flat pad reads (-688, 0, 4038)
    assert imu_from(p) == [(-688, 0, 4038, 0, 0, 0)] * 3


# ------------------------------------------------------------------- rumble

def actuator(hf_code, lf_code):
    """Encode like dekuNukem's example: hf_amp = code*2, lf_amp = 0x40 + code//2 (+0x80 if odd)."""
    return bytes([0x00, (hf_code * 2) | 0x01, 0x40 | (0x80 if lf_code & 1 else 0),
                  0x40 + lf_code // 2])


def test_neutral_rumble_is_zero():
    neutral = bytes([0x00, 0x01, 0x40, 0x40])
    assert decode_rumble(neutral + neutral) == (0.0, 0.0)
    assert rumble_to_motors(neutral + neutral) == (0, 0)


def test_rumble_amplitude_table_points():
    # (HA byte, expected amplitude) pairs from rumble_data_table.md
    for ha, amp in ((0x02, 0.007843), (0x1E, 0.112491), (0x20, 0.117471), (0x40, 0.229908),
                    (0x80, 0.459817), (0x88, 0.501433), (0xC0, 0.919633), (0xC8, 1.002867)):
        got = convert.amp_from_code(ha // 2)
        assert got == pytest.approx(min(amp, 1.0), abs=0.004), hex(ha)


def test_rumble_decode_both_bands_and_sides():
    off = bytes([0x00, 0x01, 0x40, 0x40])
    left_hf = bytes([0xA8, 0x88 | 0x01, 0x40, 0x40])           # HF amp 0x88 -> 0.50
    left, right = decode_rumble(left_hf + off)
    assert left == pytest.approx(0.50, abs=0.01) and right == 0.0
    lf_full = bytes([0x00, 0x01, 0x40, 0x40 + 50])             # LF amp code 100 -> 1.0
    left, right = decode_rumble(off + lf_full)
    assert left == 0.0 and right == pytest.approx(1.0, abs=0.01)
    assert rumble_to_motors(off + lf_full) == (0, 255)
    odd = bytes([0x00, 0x01, 0x40 | 0x80, 0x40 + 13])          # LF code 27 -> 0.19 (example 0x804d)
    assert decode_rumble(odd + off)[0] == pytest.approx(0.1898, abs=0.002)


def test_rumble_roundtrip_with_helper():
    for code in (0, 5, 16, 31, 32, 64, 100):
        a = actuator(code, 0)
        assert decode_rumble(a + a)[0] == pytest.approx(convert.amp_from_code(code))
        b = actuator(0, code)
        assert decode_rumble(b + b)[1] == pytest.approx(convert.amp_from_code(code))


def test_rumble_wrong_length():
    with pytest.raises(ValueError):
        decode_rumble(bytes(7))


def test_output_reports():
    r = parsers.build_rumble_report(DUALSENSE, 200, 50)
    assert len(r) == 63 and r[0] == 0x02 and r[1] == 0x03 and r[3] == 50 and r[4] == 200
    assert r[39] == 0x04
    r = parsers.build_rumble_report(DS4, 200, 50)
    assert len(r) == 32 and r[0] == 0x05 and r[1] == 0x01 and r[4] == 50 and r[5] == 200


# ------------------------------------------- hot-path shortcuts equal the plain formulas

def reference_stick(x, y, deadzone=0.0):
    nx, ny = convert._axis(x), -convert._axis(y)
    mag = math.hypot(nx, ny)
    if mag <= deadzone:
        nx = ny = 0.0
    else:
        k = min(1.0, (mag - deadzone) / (1.0 - deadzone)) / mag
        nx, ny = nx * k, ny * k
    return convert._to12(nx), convert._to12(ny)


def test_stick_lookup_table_matches_the_formula_everywhere():
    for x in range(0, 256, 3):
        for y in range(0, 256, 3):
            assert stick_to_switch(x, y) == reference_stick(x, y), (x, y)
    for x, y in ((0, 0), (255, 255), (255, 0), (0, 255), (128, 128), (127, 129), (255, 128)):
        assert stick_to_switch(x, y) == reference_stick(x, y), (x, y)


def test_unrolled_imu_conversion_matches_the_plain_formula():
    cal = parse_calibration(calibration_report(
        gyro_bias=(20, -10, 5), speed=(540, 540),
        accel=((8192, -8192), (8300, -8100), (8192, -8192))))
    c = ImuConverter(cal)
    import random
    rnd = random.Random(5)
    for _ in range(300):
        g = tuple(rnd.randint(-32768, 32767) for _ in range(3))
        a = tuple(rnd.randint(-32768, 32767) for _ in range(3))
        gd = [(g[i] - cal.gyro_bias[i]) * cal.gyro_dps_per_lsb[i] for i in range(3)]
        ad = [(a[i] - cal.accel_bias[i]) * cal.accel_g_per_lsb[i] for i in range(3)]
        ax, ay, az = convert._tilt(-ad[2], -ad[0], ad[1])
        gx, gy, gz = convert._tilt(-gd[2], -gd[0], gd[1])
        want = [convert._s16(v) for v in (ax * 4096.0, ay * 4096.0, az * 4096.0,
                                           gx * convert.GYRO_LSB_PER_DPS, gy * convert.GYRO_LSB_PER_DPS,
                                           gz * convert.GYRO_LSB_PER_DPS)]
        got = c.convert(g, a)
        assert all(abs(p - q) <= 1 for p, q in zip(got, want)), (got, want)


def test_converter_keepalive_payload_equals_the_one_just_sent():
    conv = Converter()
    conv.update(parse_dualsense(dualsense_report(lx=10, b0=0x08 | 0x20, accel=(0, 8192, 0))), 1.0)
    first = conv.payload(1.0)
    assert conv.payload(1.004) == first                              # quiet pad: identical resend
    assert Converter().payload(0.0) == bytes(3) + bytes([0x00, 0x08, 0x80]) * 2 + b"".join(
        v.to_bytes(2, "little", signed=True) for v in convert.NEUTRAL_IMU * 3)