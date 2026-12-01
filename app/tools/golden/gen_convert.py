"""Golden vectors for bridge-core, generated from pc/parsers.py and pc/convert.py.

    python -I tools/golden/gen_convert.py [--check]      (from app/)

Writes three files in app/crates/bridge-core/tests/golden/:

    convert.json   constants, the stick tables, button mapping, report parsing, calibration, IMU conversion
    imu.json       Converter replay traces (ImuClock, ImuResampler, repeat filter) -> exact 45-byte payloads
    rumble.json    amp_from_code, decode_actuator, rumble_to_motors, rumble output reports

Floats that feed a computation are IEEE-754 bit patterns (u64), byte strings are hex. Randomness is
random.Random(seed).randrange only, so the output is the same on every Python 3 and platform.
"""
import hashlib
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import golden_common as gc  # noqa: E402  (adds <repo>/pc to sys.path)

sys.path.insert(0, str(gc.PC / "tests"))

import convert  # noqa: E402
import parsers  # noqa: E402
import reports  # noqa: E402  (pc/tests/reports.py: the report builders the Python tests use)

OUT = gc.CRATES / "bridge-core" / "tests" / "golden"

FLAGS = ("square", "cross", "circle", "triangle", "l1", "r1", "l2_digital", "r2_digital",
         "create", "options", "l3", "r3", "ps", "touchpad")   # bit i of the mask, PadState order
LAYOUTS = (convert.LAYOUT_POSITIONAL, convert.LAYOUT_LABEL)
FORMATS = (parsers.DUALSENSE, parsers.DS4)
DS_TICK = parsers.DS_TS_UNIT


def rbytes(rnd, n):
    return bytes(rnd.randrange(256) for _ in range(n))


def mask_of(st):
    return sum(1 << i for i, name in enumerate(FLAGS) if getattr(st, name))


def state_row(st):
    """The fields of a parsed PadState as a JSON array (the order the Rust test reads)."""
    return [st.lx, st.ly, st.rx, st.ry, st.l2, st.r2, st.hat, mask_of(st), list(st.gyro), list(st.accel),
            st.timestamp, gc.bits(st.ts_unit), st.ts_wrap]


def pad_from_mask(rnd, mask, hat, l2, r2):
    st = parsers.PadState(hat=hat, l2=l2, r2=r2)
    for i, name in enumerate(FLAGS):
        setattr(st, name, bool(mask >> i & 1))
    return st


# ------------------------------------------------------------------ constants and tables

def build_consts():
    return {
        "sin_t_bits": gc.bits(convert._SIN_T), "cos_t_bits": gc.bits(convert._COS_T),
        "tilt_deg_bits": gc.bits(convert.TILT_DEG),
        "accel_lsb_per_g_bits": gc.bits(convert.ACCEL_LSB_PER_G),
        "gyro_lsb_per_dps_bits": gc.bits(convert.GYRO_LSB_PER_DPS),
        "ds_ts_unit_bits": gc.bits(parsers.DS_TS_UNIT), "ds_ts_wrap": parsers.DS_TS_WRAP,
        "ds4_ts_unit_bits": gc.bits(parsers.DS4_TS_UNIT), "ds4_ts_wrap": parsers.DS4_TS_WRAP,
        "stick_center": convert.STICK_CENTER, "stick_range": convert.STICK_RANGE,
        "neutral_imu": list(convert.NEUTRAL_IMU),
        "imu_period_bits": gc.bits(convert.IMU_PERIOD), "imu_stall_bits": gc.bits(convert.IMU_STALL),
        "history_bits": gc.bits(convert._HISTORY),
        "clock_max_step_bits": gc.bits(convert.ImuClock.MAX_STEP),
        "clock_max_lag_bits": gc.bits(convert.ImuClock.MAX_LAG),
        "clock_rate_window": convert.ImuClock.RATE_WINDOW,
        "clock_rate_limits_bits": [gc.bits(x) for x in convert.ImuClock.RATE_LIMITS],
        "known_devices": [[v, p, f] for (v, p), f in sorted(parsers.KNOWN_DEVICES.items())],
        "no_rumble": sorted([list(k) for k in parsers.NO_RUMBLE]),
    }


def stick_table_sha256():
    """SHA-256 of the full table (deadzone 0): for x 0..255, for y 0..255, four bytes x_lo x_hi y_lo y_hi
    of (sx, sy) as u16 LE."""
    h = hashlib.sha256()
    for x in range(256):
        for y in range(256):
            sx, sy = convert.stick_to_switch(x, y, 0.0)
            h.update(sx.to_bytes(2, "little") + sy.to_bytes(2, "little"))
    return h.hexdigest()


def build_sticks(rnd):
    spot = []
    for x, y in [(0, 0), (0, 255), (255, 0), (255, 255), (128, 128), (127, 127), (129, 129), (0, 128),
                 (255, 128), (128, 0), (128, 255), (1, 1), (254, 254), (127, 128), (128, 127)]:
        spot.append([x, y, *convert.stick_to_switch(x, y, 0.0)])
    while len(spot) < 512:
        x, y = rnd.randrange(256), rnd.randrange(256)
        spot.append([x, y, *convert.stick_to_switch(x, y, 0.0)])
    zones = [0.05, 0.1, 0.25]
    dz = []
    for zi, z in enumerate(zones):
        for x, y in [(128, 128), (0, 0), (255, 255), (255, 128), (128, 0), (129, 128), (131, 125)]:
            dz.append([zi, x, y, *convert.stick_to_switch(x, y, z)])
        for _ in range(2000):
            x, y = rnd.randrange(256), rnd.randrange(256)
            dz.append([zi, x, y, *convert.stick_to_switch(x, y, z)])
    return spot, zones, dz


def build_buttons(rnd):
    rows = []
    analog = [0, 1, 29, 30, 31, 100, 254, 255]
    for i in range(420):
        mask = rnd.randrange(1 << 14) if i % 4 else (1 << (i // 4 % 14))
        hat = rnd.randrange(9) if i % 3 else i // 3 % 9
        l2 = analog[rnd.randrange(len(analog))] if i % 2 else rnd.randrange(256)
        r2 = analog[rnd.randrange(len(analog))] if i % 2 else rnd.randrange(256)
        st = pad_from_mask(rnd, mask, hat, l2, r2)
        for li, layout in enumerate(LAYOUTS):
            for thr in (0, 30, 255):
                rows.append([mask, hat, l2, r2, li, thr, gc.hexs(convert.map_buttons(st, layout, thr))])
    return rows


# --------------------------------------------------------------------------- parsing

def build_parse(rnd):
    rows = []

    def add(fmt, data):
        st = parsers.parse_report(fmt, data)
        rows.append([fmt, gc.hexs(data), None if st is None else state_row(st)])

    for fmt, ids in ((parsers.DUALSENSE, (0x01, 0x31)), (parsers.DS4, (0x01, 0x11))):
        for ident in ids:
            for n in (0, 1, 9, 10, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 63, 64, 78):
                for _ in range(2):
                    data = bytes([ident]) + rbytes(rnd, max(0, n - 1)) if n else b""
                    add(fmt, data)
        # an unrelated report id
        add(fmt, bytes([0x07]) + rbytes(rnd, 63))
    # valid synthetic reports of both layouts, USB and Bluetooth
    for bt in (False, True):
        for _ in range(8):
            kw = dict(lx=rnd.randrange(256), ly=rnd.randrange(256), rx=rnd.randrange(256), ry=rnd.randrange(256),
                      l2=rnd.randrange(256), r2=rnd.randrange(256), b0=rnd.randrange(256), b1=rnd.randrange(256),
                      b2=rnd.randrange(256), gyro=tuple(rnd.randrange(-32768, 32768) for _ in range(3)),
                      accel=tuple(rnd.randrange(-32768, 32768) for _ in range(3)), bt=bt, ts=rnd.randrange(1 << 32))
            add(parsers.DUALSENSE, reports.dualsense_report(**kw))
            add(parsers.DS4, reports.ds4_report(**kw))
    return rows


def build_guess(rnd):
    rows = []
    samples = [reports.dualsense_report(), reports.ds4_report(), reports.dualsense_report(bt=True),
               reports.ds4_report(bt=True), b"", b"\x01", bytes(10), bytes([0x01]) + bytes(27)]
    for _ in range(40):
        n = [0, 1, 27, 28, 29, 64][rnd.randrange(6)]
        samples.append((bytes([[0x01, 0x31, 0x11, 0x05][rnd.randrange(4)]]) + rbytes(rnd, max(0, n - 1))) if n else b"")
    for _ in range(30):   # rest-state reports with the hat nibble in the DualSense or the DS4 place
        data = bytearray(rbytes(rnd, 64))
        data[0] = 0x01
        data[8] = (data[8] & 0xF0) | [8, rnd.randrange(8), 8, 15][rnd.randrange(4)]
        data[5] = (data[5] & 0xF0) | [8, rnd.randrange(8), 8, 15][rnd.randrange(4)]
        samples.append(bytes(data))
    for data in samples:
        rows.append([gc.hexs(data), parsers.guess_format(data),
                     parsers.is_bluetooth_report(parsers.DUALSENSE, data),
                     parsers.is_bluetooth_report(parsers.DS4, data)])
    return rows


def cal_row(report, ds4_bt):
    c = parsers.parse_calibration(report, ds4_bt)
    return [gc.hexs(report), ds4_bt, c.from_device,
            [gc.bits(v) for v in c.gyro_bias], [gc.bits(v) for v in c.gyro_dps_per_lsb],
            [gc.bits(v) for v in c.accel_bias], [gc.bits(v) for v in c.accel_g_per_lsb]]


def build_calibrations(rnd):
    rows = []
    rep = reports.calibration_report
    rows.append(cal_row(rep(), False))                                                          # flat, valid
    rows.append(cal_row(rep(gyro_bias=(20, -10, 5), speed=(540, 540),
                            accel=((8192, -8192), (8300, -8100), (8192, -8192))), False))      # biased
    rows.append(cal_row(rep(report_id=0x05, ds4_bluetooth=True, gyro_plus=(8000, 8200, 8400),
                            gyro_minus=(-8000, -8200, -8400)), True))                           # DS4 Bluetooth
    rows.append(cal_row(rep(report_id=0x02, length=37, gyro_plus=(8000, 8200, 8400),
                            gyro_minus=(-8000, -8200, -8400)), False))                          # DS4 USB
    rows.append(cal_row(b"\x05" + bytes(10), False))                                            # short
    rows.append(cal_row(bytes(34), False))                                                      # one short of 35
    rows.append(cal_row(bytes(35), False))                                                      # 35, all zero
    rows.append(cal_row(bytes(41), False))                                                      # all zero
    rows.append(cal_row(rep(accel=((100, -100),) * 3), False))                                  # absurd accel scale
    rows.append(cal_row(rep(accel=((9000, -9000),) * 3), False))                                # range 18000: plausible
    rows.append(cal_row(rep(gyro_bias=(2000, 0, 0)), False))                                    # bias too large
    rows.append(cal_row(rep(accel=((9000, -7000), (8192, -8192), (8192, -8192))), False))       # accel bias 1000
    rows.append(cal_row(rep(accel=((9100, -7000), (8192, -8192), (8192, -8192))), False))       # accel bias 1050: too large
    rows.append(cal_row(rep(speed=(0, 0)), False))                                              # zero speed
    rows.append(cal_row(rep(speed=(-540, 100)), False))                                         # negative speed
    rows.append(cal_row(rep(gyro_plus=(8192, 8192, 0), gyro_minus=(-8192, -8192, 0)), False))   # zero gyro denominator
    rows.append(cal_row(rep(accel=((0, 0), (8192, -8192), (8192, -8192))), False))              # zero accel range
    rows.append(cal_row(rep(gyro_plus=(12000, 8192, 8192), gyro_minus=(-12000, -8192, -8192)), False))  # scale 0.68: ok
    rows.append(cal_row(rep(gyro_plus=(20000, 8192, 8192), gyro_minus=(-20000, -8192, -8192)), False))  # scale 0.41: no
    # seeded perturbations of a valid report: many stay valid, many do not
    for i in range(80):
        r = bytearray(rep(ds4_bluetooth=bool(i % 2)))
        for _ in range(rnd.randrange(1, 5)):
            at = rnd.randrange(1, 35)
            r[at] = rnd.randrange(256)
        rows.append(cal_row(bytes(r), bool(i % 2)))
    for _ in range(20):
        rows.append(cal_row(rbytes(rnd, [35, 37, 41, 50][rnd.randrange(4)]), bool(rnd.randrange(2))))
    return rows


def build_imu_convert(cal_rows, rnd):
    """ImuConverter.convert for the valid calibrations and the nominal one."""
    cals = [[r[0], r[1]] for r in cal_rows[:4]] + [[gc.hexs(b"\x05" + bytes(10)), False]]
    rows = []
    extremes = [(-32768, 32767, 0), (32767, -32768, 32767), (0, 0, 0), (1, -1, 1)]
    for ci, (hexrep, bt) in enumerate(cals):
        cal = parsers.parse_calibration(bytes.fromhex(hexrep), bt)
        conv = convert.ImuConverter(cal)
        samples = [(g, a) for g in extremes for a in extremes]
        samples += [(tuple(rnd.randrange(-32768, 32768) for _ in range(3)),
                     tuple(rnd.randrange(-32768, 32768) for _ in range(3))) for _ in range(120)]
        samples += [((rnd.randrange(-300, 300), rnd.randrange(-300, 300), rnd.randrange(-300, 300)),
                     (rnd.randrange(-9000, 9000), rnd.randrange(-9000, 9000), rnd.randrange(-9000, 9000)))
                    for _ in range(60)]
        for g, a in samples:
            rows.append([ci, *g, *a, *conv.convert(g, a)])
    return cals, rows


def build_rumble_reports():
    rows = []
    for fmt in FORMATS:
        for left, right in [(0, 0), (255, 255), (200, 50), (1, 254), (128, 127), (255, 0), (0, 255)]:
            rows.append([fmt, left, right, gc.hexs(parsers.build_rumble_report(fmt, left, right))])
    return rows


def build_convert():
    rnd = random.Random(20241201)
    spot, zones, dz = build_sticks(rnd)
    cal_rows = build_calibrations(rnd)
    imu_cals, imu_rows = build_imu_convert(cal_rows, rnd)
    return {
        "consts": build_consts(),
        "axis_f_bits": [gc.bits(v) for v in convert._AXIS_F],
        "stick_table_sha256": stick_table_sha256(),
        "stick_spot": spot,
        "stick_deadzones_bits": [gc.bits(z) for z in zones],
        "stick_dz": dz,
        "buttons": build_buttons(rnd),
        "parse": build_parse(rnd),
        "guess": build_guess(rnd),
        "calibrations": cal_rows,
        "imu_cals": imu_cals,
        "imu_convert": imu_rows,
        "rumble_reports": build_rumble_reports(),
    }


# ----------------------------------------------------------------------------- traces

def ds_report(rnd, ts, gyro, accel, trim=None, bt=False, **kw):
    r = reports.dualsense_report(ts=ts, gyro=gyro, accel=accel, bt=bt, **kw)
    base = 2 if bt else 1
    return r[:base + 31 if trim is None else trim]


def ds4_report(rnd, ts, gyro, accel, bt=False, **kw):
    r = reports.ds4_report(ts=ts, gyro=gyro, accel=accel, bt=bt, **kw)
    return r[:(3 if bt else 1) + 24]


class Walk:
    """Seeded random walk of the pad: sticks, buttons and IMU change a little every report."""

    def __init__(self, rnd):
        self.rnd = rnd
        self.s = [128, 128, 128, 128]
        self.b0, self.b1, self.b2 = 0x08, 0, 0
        self.l2 = self.r2 = 0
        self.g = [0, 0, 0]
        self.a = [0, 8192, 0]

    def step(self):
        rnd = self.rnd
        self.s = [min(255, max(0, v + rnd.randrange(-9, 10))) for v in self.s]
        if rnd.randrange(30) == 0:
            self.b0 = rnd.randrange(256) if rnd.randrange(4) else 0x08
            self.b1 = rnd.randrange(256)
            self.b2 = rnd.randrange(4)
        self.l2 = min(255, max(0, self.l2 + rnd.randrange(-20, 21)))
        self.r2 = min(255, max(0, self.r2 + rnd.randrange(-20, 21)))
        self.g = [min(32767, max(-32768, v + rnd.randrange(-400, 401))) for v in self.g]
        self.a = [min(32767, max(-32768, v + rnd.randrange(-60, 61))) for v in self.a]
        return dict(lx=self.s[0], ly=self.s[1], rx=self.s[2], ry=self.s[3], l2=self.l2, r2=self.r2,
                    b0=self.b0, b1=self.b1, b2=self.b2), tuple(self.g), tuple(self.a)


class Trace:
    def __init__(self, name, fmt, layout=convert.LAYOUT_POSITIONAL, deadzone=0.0, threshold=30,
                 cal_report=None, ds4_bt_cal=False):
        self.name, self.fmt = name, fmt
        self.layout, self.deadzone, self.threshold = layout, deadzone, threshold
        self.cal_report, self.ds4_bt_cal = cal_report, ds4_bt_cal
        cal = parsers.parse_calibration(cal_report, ds4_bt_cal) if cal_report is not None else None
        self.conv = convert.Converter(cal, layout, deadzone, threshold)
        self.events = []
        self.updates = self.payloads = 0

    def update(self, arrival, report):
        st = parsers.parse_report(self.fmt, report)
        assert st is not None, (self.name, report.hex())
        self.conv.update(st, arrival)
        self.events.append([0, gc.bits(arrival), gc.hexs(report)])
        self.updates += 1

    def payload(self, now):
        self.events.append([1, gc.bits(now), gc.hexs(self.conv.payload(now))])
        self.payloads += 1

    def meta(self):
        clk = self.conv.clock
        return {"name": self.name, "kind": "events", "fmt": self.fmt, "layout": self.layout,
                "deadzone_bits": gc.bits(self.deadzone), "threshold": self.threshold,
                "cal_report": None if self.cal_report is None else gc.hexs(self.cal_report),
                "ds4_bt_cal": self.ds4_bt_cal, "events": "events_" + self.name,
                "final": {"use_device": clk.use_device, "good": clk.good, "bad": clk.bad}}


def trace_steady(rnd):
    t = Trace("steady_250hz_dualsense", parsers.DUALSENSE)
    walk = Walk(rnd)
    step, base = 0.004, 1000.0
    for i in range(500):
        kw, g, a = walk.step()
        arrival = base + step * i + rnd.randrange(-300, 301) * 1e-6
        t.update(arrival, ds_report(rnd, round(i * step / DS_TICK), g, a, **kw))
        t.payload(arrival + 0.00004)
        if i % 7 == 3:
            t.payload(arrival + 0.008)   # keep-alive after 8 ms of silence
    return t


def trace_burst(rnd):
    t = Trace("burst_after_stall_dualsense", parsers.DUALSENSE, layout=convert.LAYOUT_LABEL, threshold=100)
    walk = Walk(rnd)
    step, base = 0.004, 2000.0
    i = 0
    for _ in range(100):
        kw, g, a = walk.step()
        arrival = base + step * i
        t.update(arrival, ds_report(rnd, round(i * step / DS_TICK), g, a, **kw))
        t.payload(arrival + 0.00003)
        i += 1
    last = base + step * (i - 1)
    for k in range(1, 9):                       # the pad goes quiet: keep-alives every 8 ms, then a stall
        t.payload(last + 0.008 * k)
    stall_end = last + 0.064
    for _ in range(15):                          # a burst: 15 queued reports arrive together
        kw, g, a = walk.step()
        t.update(stall_end, ds_report(rnd, round(i * step / DS_TICK), g, a, **kw))
        t.payload(stall_end + 0.00002)
        i += 1
    for k in range(100):                         # steady again
        kw, g, a = walk.step()
        arrival = stall_end + step * (k + 1)
        t.update(arrival, ds_report(rnd, round(i * step / DS_TICK), g, a, **kw))
        t.payload(arrival + 0.00003)
        i += 1
    return t


def trace_ds4_wrap(rnd, bt):
    t = Trace("ds4_counter_wrap_bt" if bt else "ds4_counter_wrap_usb", parsers.DS4, deadzone=0.1,
              cal_report=reports.calibration_report(report_id=0x05, ds4_bluetooth=True, gyro_plus=(8000, 8200, 8400),
                                                    gyro_minus=(-8000, -8200, -8400)) if bt else None,
              ds4_bt_cal=bt)
    walk = Walk(rnd)
    unit, step, base = parsers.DS4_TS_UNIT, 0.004, 3000.0
    for i in range(450):                       # 1.8 s: the 16-bit counter wraps five times
        kw, g, a = walk.step()
        arrival = base + step * i + rnd.randrange(-200, 201) * 1e-6
        t.update(arrival, ds4_report(rnd, (60000 + round(i * step / unit)) % 65536, g, a, bt=bt, **kw))
        t.payload(arrival + 0.00004)
    return t


def trace_ds4_long_stall(rnd):
    """A stall of 400 ms (longer than the DS4 counter period 349.5 ms) in the middle of a steady stream."""
    t = Trace("ds4_stall_longer_than_one_wrap", parsers.DS4)
    walk = Walk(rnd)
    unit, step = parsers.DS4_TS_UNIT, 0.004
    arrival, dev = 4000.0, 0.0
    for i in range(300):
        if i == 100:
            arrival += 0.4
            dev += 0.4
        kw, g, a = walk.step()
        t.update(arrival, ds4_report(rnd, round(dev / unit) % 65536, g, a, **kw))
        t.payload(arrival + 0.00004)
        arrival += step
        dev += step
    return t


def trace_repeats(rnd):
    """The Omega receiver while the pad is off: the last report again, byte for byte, at 250 Hz."""
    t = Trace("pad_off_identical_repeats", parsers.DUALSENSE)
    walk = Walk(rnd)
    step, base = 0.004, 5000.0
    n = 0
    last = None
    for i in range(80):
        kw, g, a = walk.step()
        last = ds_report(rnd, round(i * step / DS_TICK), g, a, **kw)
        t.update(base + step * i, last)
        t.payload(base + step * i + 0.00003)
        n = i
    fresh = base + step * n
    for k in range(1, 70):                       # 280 ms of byte-identical repeats
        t.update(fresh + step * k, last)
        t.payload(fresh + step * k + 0.00003)
    for k in range(70, 75):
        t.payload(fresh + step * k + 0.002)     # payload only, no repeat arrives
    back = fresh + step * 75
    for k in range(60):                          # the pad comes back with new timestamps
        kw, g, a = walk.step()
        t.update(back + step * k, ds_report(rnd, round((n + 80 + k) * step / DS_TICK), g, a, **kw))
        t.payload(back + step * k + 0.00003)
    return t


def trace_constant_ts(rnd):
    t = Trace("constant_timestamp_moving_imu", parsers.DUALSENSE)
    walk = Walk(rnd)
    for i in range(200):
        kw, g, a = walk.step()
        arrival = 6000.0 + 0.004 * i
        t.update(arrival, ds_report(rnd, 12345, g, a, **kw))
        t.payload(arrival + 0.00004)
    return t


def trace_no_timestamp(rnd):
    t = Trace("no_timestamp_short_dualsense", parsers.DUALSENSE, threshold=0)
    walk = Walk(rnd)
    for i in range(200):
        kw, g, a = walk.step()
        arrival = 7000.0 + 0.004 * i + rnd.randrange(-500, 501) * 1e-6
        if i % 20 < 5:                           # a few identical reports: never dropped without a timestamp
            g, a = (0, 100, 0), (0, 8192, 0)
        t.update(arrival, ds_report(rnd, 0, g, a, trim=28, **kw))
        t.payload(arrival + 0.00004)
    return t


def trace_calibrated(rnd):
    cal = reports.calibration_report(gyro_bias=(20, -10, 5), speed=(540, 540),
                                     accel=((8192, -8192), (8300, -8100), (8192, -8192)))
    t = Trace("calibrated_dualsense_label_deadzone", parsers.DUALSENSE, layout=convert.LAYOUT_LABEL,
              deadzone=0.1, threshold=100, cal_report=cal)
    walk = Walk(rnd)
    for i in range(300):
        kw, g, a = walk.step()
        arrival = 8000.0 + 0.004 * i + rnd.randrange(-300, 301) * 1e-6
        t.update(arrival, ds_report(rnd, round(i * 0.004 / DS_TICK), g, a, **kw))
        t.payload(arrival + 0.00004)
    return t


def trace_jitter_gap(rnd):
    """Large arrival jitter (a busy PC) and a 150 ms stall; the pad clock stays exact."""
    t = Trace("heavy_jitter_and_gap_dualsense", parsers.DUALSENSE)
    walk = Walk(rnd)
    step, base = 0.004, 9000.0
    shift = 0.0
    for i in range(400):
        kw, g, a = walk.step()
        if i == 200:
            shift = 0.15
        arrival = base + step * i + shift + rnd.randrange(0, 3000) * 1e-6
        t.update(arrival, ds_report(rnd, round(i * step / DS_TICK), g, a, **kw))
        t.payload(arrival + 0.0001)
        if i == 199:
            for k in range(1, 20):
                t.payload(arrival + 0.008 * k)
    return t


def ramp_trace(name, ppm, seconds):
    """Pad-clock drift trace generated from parameters (the Rust test regenerates the inputs).

    Report i arrives at base + step * i; its timestamp is round(i * step * scale / DS_TICK) % 2^32 with
    scale = 1 + ppm * 1e-6; gyro y = 100 * (i % 100) + 1, accel (0, 8192, 0). The payload at the arrival
    time is recorded every `every` reports and at the last one.
    """
    base, step, every = 500.0, 0.004, 25
    scale = 1 + ppm * 1e-6
    conv = convert.Converter()
    n = int(seconds / step)
    events = []
    for i in range(n):
        arrival = base + step * i
        st = parsers.PadState(gyro=(0, 100 * (i % 100) + 1, 0), accel=(0, 8192, 0),
                              timestamp=round(i * step * scale / DS_TICK) % (1 << 32),
                              ts_unit=DS_TICK, ts_wrap=1 << 32)
        conv.update(st, arrival)
        if i % every == 0 or i == n - 1:
            events.append([i, gc.hexs(conv.payload(arrival))])
    clk = conv.clock
    meta = {"name": name, "kind": "ramp", "base_bits": gc.bits(base), "step_bits": gc.bits(step), "ppm": ppm,
            "count": n, "every": every, "events": "events_" + name,
            "final": {"use_device": clk.use_device, "good": clk.good, "bad": clk.bad}}
    return meta, events


def build_imu():
    rnd = random.Random(20241202)
    traces = [trace_steady(rnd), trace_burst(rnd), trace_ds4_wrap(rnd, False), trace_ds4_wrap(rnd, True),
              trace_ds4_long_stall(rnd), trace_repeats(rnd), trace_constant_ts(rnd), trace_no_timestamp(rnd),
              trace_calibrated(rnd), trace_jitter_gap(rnd)]
    metas, out = [], {}
    for t in traces:
        metas.append(t.meta())
        out["events_" + t.name] = t.events
    for name, ppm in (("drift_plus_30ppm", 30), ("drift_minus_30ppm", -30), ("drift_0ppm", 0)):
        meta, events = ramp_trace(name, ppm, 30.0)
        metas.append(meta)
        out["events_" + name] = events
    return {"traces": metas, **out}


# ----------------------------------------------------------------------------- rumble

def build_rumble():
    rnd = random.Random(20241203)
    amp = [[c, gc.bits(convert.amp_from_code(c))] for c in range(-3, 131)]
    actuators = []
    # every HF byte, a handful of (b2, b3) pairs
    for b1 in range(256):
        for b2, b3 in ((0x40, 0x40), (0x00, 0x00), (0x80, 0x60), (0xFF, 0xFF)):
            actuators.append([rnd.randrange(256), b1, b2, b3, gc.bits(convert.decode_actuator(bytes([0, b1, b2, b3])))])
    # every LF code (b3 and the odd bit of b2) for three HF bytes
    for b1 in (0x01, 0x40, 0xFE):
        for b2 in (0x00, 0x80):
            for b3 in range(256):
                actuators.append([rnd.randrange(256), b1, b2, b3, gc.bits(convert.decode_actuator(bytes([0, b1, b2, b3])))])
    motors = []
    for i in range(500):
        if i % 2:
            payload = rbytes(rnd, 8)
        else:   # encoded amplitudes: both sides, both bands
            def act():
                hf, lf = rnd.randrange(0, 110), rnd.randrange(0, 110)
                return bytes([rnd.randrange(256), (hf * 2) | 1, 0x40 | (0x80 if lf & 1 else 0), 0x40 + lf // 2])
            payload = act() + act()
        left, right = convert.decode_rumble(payload)
        motors.append([gc.hexs(payload), gc.bits(left), gc.bits(right), *convert.rumble_to_motors(payload)])
    return {"amp": amp, "actuators": actuators, "motors": motors}


def main():
    code = 0
    for name, data in (("convert.json", build_convert()), ("imu.json", build_imu()), ("rumble.json", build_rumble())):
        code = max(code, gc.run(name, OUT / name, data))
    sys.exit(code)


if __name__ == "__main__":
    main()
