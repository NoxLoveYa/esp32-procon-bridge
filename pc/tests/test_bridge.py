"""Main loop, pad setup, rumble stop and pairing against fakes (no hardware).

Time is virtual: a Clock replaces `bridge.time`, FakeHid advances it exactly like a
real device would wait, so the tests are deterministic and fast.
"""
import struct
import sys
import types

import pytest

import bridge
import latency
import parsers
import protocol
from reports import calibration_report, ds4_report, dualsense_report


class Clock:
    """Virtual time.perf_counter()/sleep(); hooks run after every advance."""

    def __init__(self):
        self.now = 1000.0
        self.hooks = []

    def perf_counter(self):
        return self.now

    def sleep(self, seconds):
        self.advance(max(0.0, seconds))

    def advance(self, seconds):
        self.now += seconds
        for hook in self.hooks:
            hook()


@pytest.fixture
def clock(monkeypatch):
    c = Clock()
    monkeypatch.setattr(bridge, "time", c)
    return c


class FakeHid:
    """A hid.device() with hidapi 0.15 read semantics on the virtual clock.

    `times` are the absolute times the pad produces its reports (the OS queues them).
      - read(n, timeout > 0): waits up to timeout for the next report.
      - read(n, 0), non-blocking: returns [] at once when nothing is queued.
      - read(n, 0), BLOCKING (hidapi's default until set_nonblocking(1)): waits for
        the next report, however long that takes.
    The pad is "unplugged" (OSError) once the clock reaches `end`.
    """

    def __init__(self, clock, times, make=lambda i: dualsense_report(accel=(0, 8192, 0)),
                 end=None, features=None):
        self.clock, self.times, self.make = clock, list(times), make
        self.end = end if end is not None else (self.times[-1] + 0.1 if self.times else clock.now + 1)
        self.features = features or (lambda rid, length: calibration_report(report_id=rid, length=length))
        self.blocking = True
        self.next = 0
        self.writes = []
        self.feature_requests = []
        self.read_timeouts = []

    def open_path(self, path):
        pass

    def close(self):
        pass

    def set_nonblocking(self, value):
        self.blocking = not value

    def get_feature_report(self, rid, length):
        self.feature_requests.append((rid, length))
        return list(self.features(rid, length))

    def write(self, data):
        self.writes.append(bytes(data))
        return len(data)

    def read(self, n, timeout_ms=0):
        c = self.clock
        self.read_timeouts.append(timeout_ms)
        if c.now >= self.end:
            raise OSError("device unplugged")
        have = self.next < len(self.times)
        due = self.times[self.next] if have else None
        if have and due <= c.now:
            pass
        elif have and timeout_ms > 0 and due - c.now <= timeout_ms / 1000:
            c.advance(due - c.now)
        elif timeout_ms > 0:
            c.advance(timeout_ms / 1000)
            return []
        elif self.blocking:
            if not have:
                c.advance(self.end - c.now)   # blocks until the pad goes away
                raise OSError("device unplugged")
            c.advance(due - c.now)
        else:
            return []
        report = self.make(self.next)
        self.next += 1
        return list(report)


def make_pad(clock, dev, fmt=parsers.DUALSENSE, bus=None):
    """A real PadSource around a fake device, set up by the real _setup()."""
    pad = bridge.PadSource()
    pad.dev, pad.fmt, pad.bus_bluetooth = dev, fmt, bus
    pad._setup()
    return pad


def ds4_bt_calibration(rid, length):
    return calibration_report(report_id=rid, length=length, ds4_bluetooth=True)


def rumble_writes(dev):
    """(left, right) motor values of every DualSense rumble report written to the pad."""
    return [(r[4], r[3]) for r in dev.writes if r[0] == 0x02]


class FakeLink:
    def __init__(self, clock):
        self.clock = clock
        self.sent = []
        self.motors = (0, 0)
        self.last_rx = clock.now
        self.error = None
        self.status = None
        self.status_count = 0
        self.cfg_replies = 0
        self.sink = None
        self.on_send = None

    def send(self, ftype, payload=b""):
        self.sent.append((self.clock.now, ftype, payload))
        if self.on_send:
            self.on_send(ftype, payload)

    def send_input(self, payload, ping=False):
        if ping:   # PROTOCOL.md: in a combined write the PING goes first
            self.send(protocol.T_PING, b"\0\0\0\0")
        self.send(protocol.T_INPUT, payload)

    def ping(self):
        self.send(protocol.T_PING, b"\0\0\0\0")

    def open(self):
        pass

    def close(self):
        pass


def make_bridge(*extra):
    args = bridge.build_parser().parse_args(["--port", "COM1", *extra])
    return bridge.Bridge(args, "COM1")


def input_frames(link):
    return [(t, p) for t, ftype, p in link.sent if ftype == protocol.T_INPUT]


# ------------------------------------------------------------------ pad reads

def test_setup_leaves_the_device_blocking_and_pump_never_polls_with_timeout_0(clock):
    # hid_read_timeout (read(n, ms > 0)) wakes as soon as a report arrives, so no
    # non-blocking mode is needed; read(n, 0) on a blocking device would stall the loop.
    start = clock.now
    dev = FakeHid(clock, [start + 0.004 * i for i in range(60)], end=start + 0.2)
    pad, link = make_pad(clock, dev, bus=False), FakeLink(clock)
    assert dev.blocking and dev.read_timeouts == []       # known pad and bus: nothing is peeked
    with pytest.raises(bridge.PadLost):
        make_bridge()._pump(pad, link)
    assert dev.read_timeouts and all(t == bridge.KEEPALIVE_MS for t in dev.read_timeouts[:-1])


def test_pump_sends_one_input_per_report_at_250hz_without_delay(clock):
    start = clock.now
    dev = FakeHid(clock, [start + 0.004 * i for i in range(400)], end=start + 1.6)
    pad, link, b = make_pad(clock, dev, bus=False), FakeLink(clock), make_bridge()
    with pytest.raises(bridge.PadLost):
        b._pump(pad, link)
    frames = input_frames(link)
    assert len(frames) == 400 + b.stats.keepalives         # one per report, no cap, no batching
    assert b.stats.keepalives <= 1                         # (the one at the very end: pad went quiet)
    # each INPUT leaves at the instant its report arrives (virtual time: zero processing)
    assert [t for t, _ in frames[:400]] == pytest.approx([start + 0.004 * i for i in range(400)])


def test_pump_sends_every_queued_report_and_resends_when_quiet(clock):
    start = clock.now
    # 40 reports queued at once, then the pad goes quiet for 100 ms
    dev = FakeHid(clock, [start] * 40, end=start + 0.1,
                  make=lambda i: dualsense_report(b0=0x08 | 0x20, accel=(0, 8192, 0)))
    pad, link = make_pad(clock, dev, bus=False), FakeLink(clock)
    link.motors = (200, 40)
    with pytest.raises(bridge.PadLost):
        make_bridge()._pump(pad, link)
    assert link.sent, "nothing was sent"
    assert all(t == protocol.T_INPUT and len(p) == 45 for _, t, p in link.sent)
    # Cross held -> B; resting flat -> accel (-688, 0, 4038) in the first IMU sample
    first = link.sent[0][2]
    assert first[0] == 0x04
    assert [int.from_bytes(first[9 + 2 * k:11 + 2 * k], "little", signed=True) for k in range(3)] == [-688, 0, 4038]
    # one INPUT per queued report, all at once; then idle for ~100 ms: re-sent every 8 ms
    times = [t for t, _, _ in link.sent]
    assert times[:40] == [start] * 40
    resends = times[40:]
    assert 11 <= len(resends) <= 13
    gaps = [b - a for a, b in zip(times[39:], resends)]
    assert gaps == pytest.approx([bridge.KEEPALIVE_MS / 1000] * len(gaps))
    writes = rumble_writes(dev)
    assert (200, 40) in writes and writes[-1] == (0, 0)


def test_pump_latency_mode_records_stats_and_pings_every_100ms(clock):
    start = clock.now
    dev = FakeHid(clock, [start + 0.004 * i for i in range(300)], end=start + 1.3)
    pad, link = make_pad(clock, dev, bus=False), FakeLink(clock)
    b = make_bridge("--latency")
    with pytest.raises(bridge.PadLost):
        b._pump(pad, link)
    w = b.stats.take()
    assert len(w.proc) == 300 and len(w.intervals) == 299
    assert w.intervals == pytest.approx([0.004] * 299)
    pings = [t for t, ftype, _ in link.sent if ftype == protocol.T_PING]
    assert len(pings) in (12, 13)
    assert [b - a for a, b in zip(pings, pings[1:])][:3] == pytest.approx([0.1] * 3, abs=0.005)
    # no --latency: nothing recorded, nothing pinged
    dev2 = FakeHid(clock, [clock.now + 0.004 * i for i in range(50)], end=clock.now + 0.3)
    pad2, link2 = make_pad(clock, dev2, bus=False), FakeLink(clock)
    b2 = make_bridge()
    with pytest.raises(bridge.PadLost):
        b2._pump(pad2, link2)
    assert b2.stats.take().proc == []
    assert not [1 for _, ftype, _ in link2.sent if ftype == protocol.T_PING]


def imu_of(payload):
    """The 3 IMU samples of an INPUT payload as (ax, ay, az, gx, gy, gz) tuples."""
    v = struct.unpack_from("<18h", payload, 9)
    return [v[6 * s:6 * s + 6] for s in range(3)]


def moving_pad_report(i, last=None):
    i = i if last is None else min(i, last)
    return dualsense_report(gyro=(0, 1500 + 10 * i, 0), accel=(0, 8192, 0),
                            ts=round(i * 0.004 / parsers.DS_TS_UNIT))


def test_pump_zeroes_the_gyro_but_keeps_the_accel_when_the_pad_goes_quiet(clock):
    start = clock.now
    dev = FakeHid(clock, [start + 0.004 * i for i in range(50)], make=moving_pad_report,
                  end=start + 0.5)
    pad, link = make_pad(clock, dev, bus=False), FakeLink(clock)
    with pytest.raises(bridge.PadLost):
        make_bridge()._pump(pad, link)
    last_report = start + 0.004 * 49
    frames = input_frames(link)
    live = imu_of(next(p for t, p in frames if t == last_report))
    assert live[2][4] != 0 or live[2][3] != 0 or live[2][5] != 0       # the pad was turning
    early = imu_of(next(p for t, p in frames if t > last_report + 0.01))
    assert early[2][3:] != (0, 0, 0)                                    # 10 ms: still holding
    late = [(t, imu_of(p)) for t, p in frames if t > last_report + 0.025]
    assert late
    for _, samples in late:
        assert all(s[3:] == (0, 0, 0) for s in samples)                 # gyro 0 in all 3 samples
        assert all(s[:3] == live[2][:3] for s in samples)               # accel held


def test_pump_treats_byte_identical_repeats_of_a_dead_pad_as_a_stall(clock):
    # The Omega receiver keeps sending its last report, byte for byte, when the pad is off.
    start = clock.now
    dev = FakeHid(clock, [start + 0.004 * i for i in range(150)],
                  make=lambda i: moving_pad_report(i, last=49), end=start + 0.7)
    pad, link = make_pad(clock, dev, bus=False), FakeLink(clock)
    with pytest.raises(bridge.PadLost):
        make_bridge()._pump(pad, link)
    last_fresh = start + 0.004 * 49
    frames = input_frames(link)
    assert len(frames) >= 150                                           # still one INPUT per report
    during = [imu_of(p) for t, p in frames if last_fresh < t <= last_fresh + 0.016]
    assert during and all(s[2][3:] != (0, 0, 0) for s in during)        # under 20 ms: not yet
    after = [imu_of(p) for t, p in frames if t > last_fresh + 0.025]
    assert len(after) > 60
    for samples in after:
        assert all(s[3:] == (0, 0, 0) for s in samples) and all(s[1] != 0 or s[0] != 0 for s in samples)


def test_pump_stops_when_asked(clock):
    dev = FakeHid(clock, [clock.now + 0.004 * i for i in range(400)], end=clock.now + 5)
    pad, link = make_pad(clock, dev, bus=False), FakeLink(clock)
    b = make_bridge()
    link.on_send = lambda ftype, payload: b.request_stop() if len(link.sent) == 10 else None
    b._pump(pad, link)                                    # returns, no PadLost
    assert len(link.sent) == 10


def test_pump_raises_link_lost_when_serial_dies(clock):
    dev = FakeHid(clock, [clock.now] * 30, end=clock.now + 5)
    pad, link = make_pad(clock, dev), FakeLink(clock)
    link.error = OSError("gone")
    with pytest.raises(bridge.LinkLost):
        make_bridge()._pump(pad, link)


# --------------------------------------------------------- bus type / Bluetooth

def test_bus_is_bluetooth():
    assert bridge.bus_is_bluetooth({"bus_type": 1}) is False
    assert bridge.bus_is_bluetooth({"bus_type": 2}) is True
    assert bridge.bus_is_bluetooth({"bus_type": 0}) is None
    assert bridge.bus_is_bluetooth({}) is None


def test_ds4_over_usb_uses_calibration_0x02_and_rumbles(clock):
    dev = FakeHid(clock, [clock.now] * 30, make=lambda i: ds4_report())
    pad = make_pad(clock, dev, parsers.DS4, bus=False)
    assert not pad.bluetooth
    assert dev.feature_requests == [(parsers.DS4_CALIB_USB_ID, parsers.DS4_CALIB_USB_LEN)]
    pad.set_rumble(10, 20)
    assert dev.writes and dev.writes[-1][0] == 0x05


def test_ds4_bluetooth_by_bus_type_uses_calibration_0x05_and_skips_rumble(clock):
    # USB-shaped reports, but the bus says Bluetooth: the bus wins
    dev = FakeHid(clock, [clock.now] * 30, make=lambda i: ds4_report(), features=ds4_bt_calibration)
    pad = make_pad(clock, dev, parsers.DS4, bus=True)
    assert pad.bluetooth and pad.cal.from_device
    assert dev.feature_requests == [(parsers.DS4_CALIB_BT_ID, parsers.DS4_CALIB_BT_LEN)]
    pad.set_rumble(10, 20)
    assert dev.writes == []


def test_ds4_bus_unknown_falls_back_to_guessing_from_the_reports(clock):
    dev = FakeHid(clock, [clock.now] * 30, make=lambda i: ds4_report(bt=True), features=ds4_bt_calibration)
    pad = make_pad(clock, dev, parsers.DS4, bus=None)
    assert pad.bluetooth and pad.cal.from_device
    assert dev.feature_requests == [(parsers.DS4_CALIB_BT_ID, parsers.DS4_CALIB_BT_LEN)]
    dev = FakeHid(clock, [clock.now] * 30, make=lambda i: ds4_report())
    pad = make_pad(clock, dev, parsers.DS4, bus=None)
    assert not pad.bluetooth
    assert dev.feature_requests == [(parsers.DS4_CALIB_USB_ID, parsers.DS4_CALIB_USB_LEN)]


def test_dualsense_over_bluetooth_calibration_retry_parses_the_dualsense_layout(clock):
    # The first feature read fails; the retry must not use the DS4 Bluetooth layout.
    answers = iter([OSError("busy"), None])

    def features(rid, length):
        a = next(answers)
        if a:
            raise a
        return calibration_report(report_id=rid, length=length, gyro_bias=(10, 20, 30),
                                  gyro_plus=(8000, 8100, 8200), gyro_minus=(-7000, -7100, -7200))

    dev = FakeHid(clock, [clock.now] * 30, features=features)
    pad = make_pad(clock, dev, parsers.DUALSENSE, bus=True)
    assert pad.bluetooth and pad.cal.from_device
    assert dev.feature_requests == [(parsers.DS_CALIB_ID, parsers.DS_CALIB_LEN)] * 2
    expect = parsers.parse_calibration(
        calibration_report(gyro_bias=(10, 20, 30), gyro_plus=(8000, 8100, 8200),
                           gyro_minus=(-7000, -7100, -7200)), False)
    assert pad.cal == expect


def test_open_reads_bus_type_from_enumeration(clock, monkeypatch):
    dev = FakeHid(clock, [clock.now] * 30, make=lambda i: ds4_report())
    entry = {"path": b"p", "vendor_id": 0x054C, "product_id": 0x05C4,
             "product_string": "Wireless Controller", "bus_type": bridge.BUS_BLUETOOTH}
    monkeypatch.setattr(bridge, "find_pads", lambda vidpid=None: [entry])
    monkeypatch.setattr(bridge, "hid", types.SimpleNamespace(device=lambda: dev))
    pad = bridge.PadSource()
    assert pad.open()
    assert pad.bus_bluetooth is True and pad.bluetooth


# ------------------------------------------------------------- Windows tuning

@pytest.mark.skipif(sys.platform != "win32", reason="tune_windows only acts on Windows")
def test_tune_windows_sets_a_half_millisecond_gil_switch_interval(monkeypatch):
    calls = []
    monkeypatch.setattr(sys, "setswitchinterval", calls.append)
    monkeypatch.setattr(bridge, "_kernel32", lambda: (_ for _ in ()).throw(OSError("no kernel32")))
    monkeypatch.setattr(bridge, "set_thread_priority", lambda level: False)
    text = bridge.tune_windows()
    assert calls == [0.0005] and bridge.GIL_SWITCH_INTERVAL == 0.0005
    assert "GIL switch 0.5 ms" in text


# ------------------------------------------------------------------ rumble stop

def test_status_other_than_streaming_stops_the_motors():
    link = bridge.SerialLink("COM1")
    full = bytes([0x00, 0x01, 0x40, 0x40 + 50]) * 2
    for state in (0, 1, 2, 3):
        link._dispatch(protocol.T_RUMBLE, full)
        assert link.motors == (255, 255)
        link._dispatch(protocol.T_STATUS, bytes([4, 0]))      # streaming: keeps rumbling
        assert link.motors == (255, 255)
        link._dispatch(protocol.T_STATUS, bytes([state, 0]))
        assert link.motors == (0, 0), state
    neutral = bytes([0x00, 0x01, 0x40, 0x40]) * 2             # the firmware's disconnect pattern
    link._dispatch(protocol.T_RUMBLE, full)
    link._dispatch(protocol.T_RUMBLE, neutral)
    assert link.motors == (0, 0)


# ------------------------------------------------------------------------ --pair

class FakeEsp:
    """Firmware stand-in behind a FakeLink: STATUS once per second after `boot`
    seconds, enters pairing (state 1) on the `pairs_needed`-th COMMAND 0x01."""

    def __init__(self, clock, link, boot=1.2, pairs_needed=3, state=3):
        self.clock, self.link, self.state, self.pairs_needed = clock, link, state, pairs_needed
        self.next_status = clock.now + boot
        self.first_status_at = None
        self.pair_sends = []
        clock.hooks.append(self.tick)
        link.on_send = self.on_send

    def deliver(self):
        self.link.status = (self.state, 0)
        self.link.status_count += 1
        if self.first_status_at is None:
            self.first_status_at = self.clock.now

    def tick(self):
        while self.clock.now >= self.next_status:
            self.deliver()
            self.next_status += 1.0

    def on_send(self, ftype, payload):
        if ftype == protocol.T_COMMAND and payload == bytes([protocol.CMD_PAIR]):
            self.pair_sends.append(self.clock.now)
            if self.pairs_needed is not None and len(self.pair_sends) >= self.pairs_needed:
                self.state = 1
                self.deliver()


def test_pair_waits_for_first_status_then_repeats_until_pairing(clock):
    link = FakeLink(clock)
    esp = FakeEsp(clock, link, boot=1.2, pairs_needed=3)
    assert make_bridge("--pair")._pair(link) is True
    assert len(esp.pair_sends) == 3
    assert esp.pair_sends[0] >= esp.first_status_at          # never before the first STATUS
    assert [b - a for a, b in zip(esp.pair_sends, esp.pair_sends[1:])] == pytest.approx([0.5, 0.5], abs=0.02)


def test_pair_confirms_when_already_discoverable(clock):
    link = FakeLink(clock)
    esp = FakeEsp(clock, link, boot=0.3, pairs_needed=None, state=1)
    assert make_bridge("--pair")._pair(link) is True
    # confirmed by the next periodic STATUS (1 s later), so the command was repeated once
    assert len(esp.pair_sends) == 2


def test_pair_times_out_when_the_esp32_never_enters_pairing(clock, capsys):
    link = FakeLink(clock)
    esp = FakeEsp(clock, link, boot=0.2, pairs_needed=None, state=3)
    start = clock.now
    assert make_bridge("--pair")._pair(link) is False
    assert 10 <= clock.now - start <= 12.5
    assert len(esp.pair_sends) >= 15                         # every 0.5 s for ~10 s
    assert "NOT confirmed" in capsys.readouterr().out


def test_pair_times_out_without_any_status(clock, capsys):
    link = FakeLink(clock)
    start = clock.now
    assert make_bridge("--pair")._pair(link) is False
    assert 10 <= clock.now - start <= 10.1
    assert not any(p == bytes([protocol.CMD_PAIR]) for _, _, p in link.sent)
    assert "no STATUS frame" in capsys.readouterr().out


def test_pair_pending_stays_set_until_confirmed(clock, monkeypatch):
    link = FakeLink(clock)
    FakeEsp(clock, link, boot=0.2, pairs_needed=None, state=3)
    monkeypatch.setattr(bridge, "SerialLink", lambda port: link)
    b = make_bridge("--pair")
    assert b.pair_pending
    b._wait_link()
    assert b.pair_pending                                    # not confirmed: retry on reconnect

    link2 = FakeLink(clock)
    FakeEsp(clock, link2, boot=0.2, pairs_needed=1)
    monkeypatch.setattr(bridge, "SerialLink", lambda port: link2)
    b._wait_link()
    assert not b.pair_pending


def test_no_pair_flag_sends_only_a_status_request(clock, monkeypatch):
    link = FakeLink(clock)
    monkeypatch.setattr(bridge, "SerialLink", lambda port: link)
    make_bridge()._wait_link()
    assert link.sent == [(clock.now, protocol.T_COMMAND, bytes([protocol.CMD_STATUS]))]


# ------------------------------------------------------------------------- misc

def test_deadzone_default_is_zero():
    assert bridge.build_parser().parse_args([]).deadzone == 0.0


def test_parse_vidpid():
    assert bridge.parse_vidpid("054c:0ce6") == (0x054C, 0x0CE6)
    assert bridge.parse_vidpid("0x1B1C:0x3A2A") == (0x1B1C, 0x3A2A)
    with pytest.raises(Exception):
        bridge.parse_vidpid("nonsense")


def test_format_leds():
    assert bridge.format_leds(0x01) == "#---"
    assert bridge.format_leds(0x0F) == "####"
    assert bridge.format_leds(0x10 | 0x02) == "*#--"


# ------------------------------------------------------------- Scuf Omega (1B1C:3A29)

def omega_entries():
    """What hid.enumerate() shows for the Omega receiver in PS5 mode (measured)."""
    base = {"vendor_id": 0x1B1C, "product_id": 0x3A29, "bus_type": bridge.BUS_USB,
            "product_string": "SCUF OMEGA WIRELESS RECEIVER", "manufacturer_string": "Corsair"}
    return [dict(base, path=b"vendor-ff42", usage_page=0xFF42, usage=1),
            dict(base, path=b"gamepad", usage_page=1, usage=5),
            dict(base, path=b"vendor-fff0", usage_page=0xFFF0, usage=0x40)]


def omega_report(i):
    # the measured at-rest values: gyro about (30, 4, 60), accel about (-333, 8178, 2034)
    return dualsense_report(gyro=(30, 4, 60), accel=(-333, 8178, 2034))


def no_feature_report(rid, length):
    raise OSError("read error")      # what Windows returns for feature 0x05 on this device


@pytest.fixture
def omega(clock, monkeypatch):
    dev = FakeHid(clock, [clock.now + 0.004 * i for i in range(300)], make=omega_report,
                  features=no_feature_report, end=clock.now + 2.0)
    fake_hid = types.SimpleNamespace(device=lambda: dev, enumerate=omega_entries)
    monkeypatch.setattr(bridge, "hid", fake_hid)
    return dev


def test_omega_is_known_as_a_dualsense_layout_device_without_rumble():
    assert parsers.KNOWN_DEVICES[(0x1B1C, 0x3A29)] == parsers.DUALSENSE
    assert (0x1B1C, 0x3A29) in parsers.NO_RUMBLE
    assert (0x054C, 0x0CE6) not in parsers.NO_RUMBLE


def test_find_pads_picks_only_the_gamepad_interface_of_the_omega(omega):
    assert [d["path"] for d in bridge.find_pads()] == [b"gamepad"]
    # an explicit --vidpid keeps every interface, the gamepad one first
    assert [d["path"] for d in bridge.find_pads((0x1B1C, 0x3A29))][0] == b"gamepad"


def test_omega_opens_as_dualsense_usb_with_nominal_scales_and_no_output_reports(omega, capsys):
    pad = bridge.PadSource()                      # no flags: found by the known-device table
    assert pad.open()
    out = capsys.readouterr().out
    assert pad.fmt == parsers.DUALSENSE and not pad.bluetooth
    assert not pad.cal.from_device and pad.cal == parsers.ImuCalibration()
    assert set(omega.feature_requests) == {(parsers.DS_CALIB_ID, parsers.DS_CALIB_LEN)}
    assert "nominal scales" in out and "NOT available" not in out and "warning" not in out
    assert "no rumble motors" in out
    # rumble is off for this device even though the user did not pass --no-rumble
    assert not pad.has_motors and not pad.want_rumble and not pad.rumble_enabled
    pad.set_rumble(255, 255)
    pad.close()
    assert omega.writes == []                     # not one output report, not even the stop at close


def test_omega_with_vidpid_flag_is_also_rumble_free(omega):
    pad = bridge.PadSource(vidpid=(0x1B1C, 0x3A29))
    assert pad.open() and pad.fmt == parsers.DUALSENSE and not pad.rumble_enabled


def test_omega_pump_never_writes_to_the_pad_whatever_the_esp32_asks(clock, omega):
    pad = bridge.PadSource()
    assert pad.open()
    link = FakeLink(clock)
    link.motors = (255, 255)
    with pytest.raises(bridge.PadLost):
        make_bridge()._pump(pad, link)
    assert omega.writes == []
    assert len(input_frames(link)) >= 300
    # the nominal scales turn the rest sample into about 1 G on the Switch's Z axis
    ax, ay, az = [int.from_bytes(input_frames(link)[-1][1][9 + 2 * k:11 + 2 * k], "little", signed=True)
                  for k in range(3)]
    assert 3700 < az < 4100 and abs(ay) < 600


def test_a_dualsense_still_rumbles(clock):
    dev = FakeHid(clock, [clock.now] * 5)
    pad = make_pad(clock, dev, bus=False)
    assert pad.has_motors and pad.rumble_enabled
    pad.set_rumble(10, 20)
    assert rumble_writes(dev) == [(10, 20)]


def test_list_shows_the_omega_as_a_known_dualsense_device(omega, monkeypatch, capsys):
    monkeypatch.setattr(bridge, "list_ports", types.SimpleNamespace(comports=lambda: []))
    bridge.list_devices()
    out = capsys.readouterr().out
    line = next(l for l in out.splitlines() if "1B1C:3A29" in l and "usage 01/05" in l)
    assert "dualsense layout" in line and "(USB)" in line and "unknown layout" not in line


# ---------------------------------------------------- serial RX: PONG, STATS, cfg LOG

STATS_VALUES = (250, 3, 251, 310, 1200, 2100, 4100, 0, 8, 1, 2, 1, 32)


def stats_payload(values=STATS_VALUES):
    return struct.pack("<13H", *values)


def test_dispatch_pong_measures_the_round_trip():
    link, sink = bridge.SerialLink("COM1"), latency.LatencyStats()
    link.sink = sink
    link._pings[7] = bridge.time.perf_counter() - 0.0015
    link._dispatch(protocol.T_PONG, struct.pack("<II", 7, 123456))
    link._dispatch(protocol.T_PONG, struct.pack("<II", 99, 1))      # a token nobody sent
    rtts = sink.take().rtts
    assert len(rtts) == 1 and 0.0015 <= rtts[0] < 0.1
    assert 7 not in link._pings


def test_dispatch_stats_is_decoded_and_recorded():
    link, sink = bridge.SerialLink("COM1"), latency.LatencyStats()
    link.sink = sink
    link._dispatch(protocol.T_STATS, stats_payload())
    assert link.esp_stats == protocol.Stats(*STATS_VALUES) == sink.esp
    assert link.esp_stats.eff_gap_ms == 32 and link.esp_stats.gap_ms == 8
    link._dispatch(protocol.T_STATS, bytes(23))                      # wrong length: ignored
    assert len(sink.esp_all) == 1


def test_dispatch_old_24_byte_stats_is_ignored_with_one_warning(capsys):
    link, sink = bridge.SerialLink("COM1"), latency.LatencyStats()
    link.sink = sink
    for _ in range(3):
        link._dispatch(protocol.T_STATS, bytes(24))
    assert sink.esp is None and link.esp_stats is None
    out = capsys.readouterr().out
    assert out.count("STATS frame of 24 bytes ignored (expected 26)") == 1 and "reflash" in out


def test_dispatch_counts_cfg_log_replies_only(capsys):
    link = bridge.SerialLink("COM1")
    link._dispatch(protocol.T_LOG, b"cfg 1=8")
    link._dispatch(protocol.T_LOG, b"cfg 2 rejected")
    link._dispatch(protocol.T_LOG, b"bt: connected")
    assert link.cfg_replies == 2
    assert "[esp32] cfg 1=8" in capsys.readouterr().out


def test_serial_link_sends_ping_with_a_fresh_token_each_time():
    class Port:
        def __init__(self):
            self.frames = []

        def write(self, data):
            self.frames.append(bytes(data))
            return len(data)

    link = bridge.SerialLink("COM1")
    link.ser = Port()
    link.ping()
    link.send_input(bytes(45), ping=True)       # PING + INPUT leave in ONE write, PING first
    link.send_input(bytes(45))
    link.send(protocol.T_CONFIG, protocol.config_payload(1, 8))
    assert len(link.ser.frames) == 4
    assert link.ser.frames[1][2] == protocol.T_PING and link.ser.frames[1][9 + 2] == protocol.T_INPUT
    dec = protocol.FrameDecoder()
    got = [f for fr in link.ser.frames for f in dec.feed(fr)]
    assert got[0] == (protocol.T_PING, struct.pack("<I", 1))
    assert got[1:3] == [(protocol.T_PING, struct.pack("<I", 2)), (protocol.T_INPUT, bytes(45))]
    assert got[3] == (protocol.T_INPUT, bytes(45))
    assert got[4] == (protocol.T_CONFIG, bytes([1, 8, 0]))
    assert sorted(link._pings) == [1, 2]
    assert link.bad_writes == 0


def test_unanswered_pings_do_not_pile_up():
    link = bridge.SerialLink("COM1")
    link.ser = types.SimpleNamespace(write=lambda data: len(data))
    for _ in range(500):
        link.ping()
        link.send_input(bytes(45), ping=True)
    assert len(link._pings) <= 64


def test_pings_evict_the_oldest_token_at_the_cap_and_pop_races_are_safe():
    link = bridge.SerialLink("COM1")
    link.ser = types.SimpleNamespace(write=lambda data: len(data))
    for _ in range(bridge.MAX_PINGS + 10):
        link.ping()
    assert len(link._pings) == bridge.MAX_PINGS
    assert min(link._pings) == 11                       # the 10 oldest were dropped, in order


def test_eviction_survives_the_rx_thread_popping_the_very_entry_it_picked():
    """Deterministic replay of the race: the input thread picks the oldest token to evict,
    and the RX thread answers that token before the delete runs. Unguarded, the delete raises
    KeyError. With the lock the RX thread has to wait until the eviction is finished."""
    import threading

    link = bridge.SerialLink("COM1")
    link.ser = types.SimpleNamespace(write=lambda data: len(data))
    rx_threads = []

    class RacyDict(dict):
        armed = False

        def __iter__(self):
            it = super().__iter__()
            first = next(it)
            if self.armed:
                self.armed = False
                t = threading.Thread(target=link._dispatch,
                                     args=(protocol.T_PONG, struct.pack("<II", first, 0)))
                rx_threads.append(t)
                t.start()
                t.join(0.05)     # unguarded, the RX thread finishes its pop here
            return iter([first])

    link._pings = RacyDict()
    for _ in range(bridge.MAX_PINGS):
        link.ping()
    link._pings.armed = True
    link.ping()                          # evicts the oldest while the RX thread tries to pop it
    for t in rx_threads:
        t.join(2)
    assert len(rx_threads) == 1 and not rx_threads[0].is_alive()
    assert len(link._pings) == bridge.MAX_PINGS and 1 not in link._pings


def test_ping_dict_stays_consistent_under_a_hammering_rx_thread():
    import threading

    link = bridge.SerialLink("COM1")
    link.ser = types.SimpleNamespace(write=lambda data: len(data))
    for _ in range(bridge.MAX_PINGS):
        link.ping()
    errors, stop = [], threading.Event()

    def rx():
        token = 1
        try:
            while not stop.is_set():
                link._dispatch(protocol.T_PONG, struct.pack("<II", token, 0))
                token = token % 100000 + 1
        except Exception as e:   # noqa: BLE001 - any exception is the failure
            errors.append(e)

    t = threading.Thread(target=rx)
    old = sys.getswitchinterval()
    sys.setswitchinterval(1e-6)      # switch threads as often as Python allows
    t.start()
    try:
        for _ in range(60000):
            link.ping()
    finally:
        stop.set()
        t.join()
        sys.setswitchinterval(old)
    assert errors == []
    assert len(link._pings) <= bridge.MAX_PINGS


def test_the_last_16_written_frames_stay_referenced_so_a_pending_write_keeps_its_buffer():
    link = bridge.SerialLink("COM1")
    link.ser = types.SimpleNamespace(write=lambda data: len(data))
    frames = [b"\xa5\x5a" + bytes([i]) * 5 for i in range(bridge.KEEP_FRAMES + 4)]
    for frame in frames:
        link._write(frame)
    assert bridge.KEEP_FRAMES == 16
    # the very same objects (not copies) of the newest 16 writes are still referenced
    assert len(link._keep) == 16 and all(a is b for a, b in zip(link._keep, frames[-16:]))
    # a frame built inside send_input() (ping + input) is kept too, after its local is gone
    link.send_input(bytes(45), ping=True)
    assert link._keep[-1][2] == protocol.T_PING and len(link._keep[-1]) == 9 + 50


def test_frame_is_kept_before_the_write_call_starts():
    link = bridge.SerialLink("COM1")
    seen = []
    link.ser = types.SimpleNamespace(write=lambda data: seen.append(link._keep[-1] is data) or len(data))
    link._write(b"abc")
    assert seen == [True]


def test_zero_and_short_writes_are_counted_in_the_link_and_the_latency_stats():
    sink = latency.LatencyStats()
    link = bridge.SerialLink("COM1")
    link.sink = sink
    results = iter([3, 0, 2, 3])        # full, refused (pyserial returns 0), short, full
    link.ser = types.SimpleNamespace(write=lambda data: next(results))
    for _ in range(4):
        link._write(b"abc")
    assert link.bad_writes == 2 and sink.bad_writes == 2
    assert sink.take().bad_writes == 2


def test_serial_write_error_becomes_link_lost():
    link = bridge.SerialLink("COM1")

    def boom(data):
        raise OSError("device removed")

    link.ser = types.SimpleNamespace(write=boom)
    with pytest.raises(bridge.LinkLost):
        link.send_input(bytes(45))
    with pytest.raises(bridge.LinkLost):                             # and it stays lost
        link.ping()


def test_null_link_builds_the_frame_but_sends_nothing():
    link = bridge.NullLink()
    link.send_input(bytes(45))
    link.ping()
    with pytest.raises(ValueError):
        link.send_input(bytes(44))


# ------------------------------------------------------------------- --set parsing

def test_parse_set_accepts_every_key():
    assert bridge.parse_set("gap=8") == [(protocol.CFG_GAP, 8)]
    assert bridge.parse_set("mode=1") == [(protocol.CFG_MODE, 1)]
    assert bridge.parse_set("gyro=2") == [(protocol.CFG_GYRO, 2)]
    assert bridge.parse_set("sniff=1") == [(protocol.CFG_SNIFF, 1)]
    assert bridge.parse_set("reset") == [(protocol.CFG_RESET, 0)]
    assert bridge.parse_set("reset=1") == [(protocol.CFG_RESET, 0)]
    assert bridge.parse_set(" GAP = 15 ") == [(protocol.CFG_GAP, 15)]
    assert bridge.parse_set("gap=4,mode=0") == [(protocol.CFG_GAP, 4), (protocol.CFG_MODE, 0)]


@pytest.mark.parametrize("text", ["gap=0", "gap=101", "mode=2", "gyro=3", "sniff=2", "gap=-1",
                                  "gap", "gap=", "gap=x", "speed=3", "reset=x", "", ","])
def test_parse_set_rejects_bad_input(text):
    with pytest.raises(Exception) as e:
        bridge.parse_set(text)
    assert "ArgumentTypeError" in type(e.value).__name__


def test_set_option_is_repeatable_and_ordered():
    args = bridge.build_parser().parse_args(["--set", "gap=8", "--set", "mode=1", "--set", "reset"])
    b = bridge.Bridge(args, "COM1")
    assert b.cfg_frames == [(1, 8), (2, 1), (0xFF, 0)] and b.cfg_pending
    assert not make_bridge().cfg_pending and make_bridge().cfg_frames == []


def test_bad_set_value_is_a_command_line_error(capsys):
    with pytest.raises(SystemExit) as e:
        bridge.build_parser().parse_args(["--set", "gap=500"])
    assert e.value.code == 2
    assert "gap must be 1..100" in capsys.readouterr().err


@pytest.mark.parametrize("argv", [["--set-only"], ["--set", "gap=8", "--no-serial"],
                                  ["--raw", "--latency"], ["--set-only", "--set", "gap=8", "--no-serial"],
                                  ["--latency-seconds", "0"]])
def test_main_rejects_contradicting_flags(argv, monkeypatch):
    monkeypatch.setattr(bridge, "hid", object())
    with pytest.raises(SystemExit):
        bridge.main(argv)


# ----------------------------------------------------------------- applying --set

class FakeCfgEsp:
    """Answers every CONFIG frame with a `cfg` LOG, like the firmware."""

    def __init__(self, link, reply=True):
        self.link, self.reply, self.frames = link, reply, []
        self.chain = link.on_send            # e.g. a FakeEsp that delivers STATUS frames
        link.on_send = self.on_send

    def on_send(self, ftype, payload):
        if self.chain:
            self.chain(ftype, payload)
        if ftype == protocol.T_CONFIG:
            self.frames.append(struct.unpack("<BH", payload))
            if self.reply:
                self.link.cfg_replies += 1


def test_apply_config_sends_frames_in_order_after_the_first_status(clock, capsys):
    link = FakeLink(clock)
    FakeEsp(clock, link, boot=0.4, pairs_needed=None)     # first STATUS at +0.4 s
    esp = FakeCfgEsp(link)
    b = make_bridge("--set", "gap=8", "--set", "mode=1,gyro=2", "--set", "reset")
    start = clock.now
    assert b._apply_config(link) is True
    assert esp.frames == [(1, 8), (2, 1), (3, 2), (0xFF, 0)]
    first_config = next(t for t, ftype, _ in link.sent if ftype == protocol.T_CONFIG)
    assert first_config >= start + 0.4                    # never before the first STATUS
    assert "4 CONFIG frame(s) sent, 4 `cfg` replies" in capsys.readouterr().out


def test_apply_config_reports_missing_replies(clock, capsys):
    link = FakeLink(clock)
    link.status_count = 1
    FakeCfgEsp(link, reply=False)
    start = clock.now
    assert make_bridge("--set", "gap=8")._apply_config(link) is True
    assert 1.4 <= clock.now - start <= 1.7                # waited for the replies, then went on
    assert "0 `cfg` replies" in capsys.readouterr().out


def test_apply_config_gives_up_without_any_status(clock, capsys):
    link = FakeLink(clock)
    start = clock.now
    assert make_bridge("--set", "gap=8")._apply_config(link) is False
    assert 10 <= clock.now - start <= 10.1
    assert not [1 for _, ftype, _ in link.sent if ftype == protocol.T_CONFIG]
    assert "NOT sent" in capsys.readouterr().out


def test_wait_link_applies_set_once_and_stays_connected(clock, monkeypatch):
    link = FakeLink(clock)
    FakeEsp(clock, link, boot=0.2, pairs_needed=None)
    esp = FakeCfgEsp(link)
    monkeypatch.setattr(bridge, "SerialLink", lambda port: link)
    b = make_bridge("--set", "sniff=0")
    assert b.cfg_pending
    assert b._wait_link() is link
    assert not b.cfg_pending and esp.frames == [(4, 0)]
    assert link.sink is b.stats and link.write_timeout == 0.0


def test_set_only_sends_and_returns_true(clock, monkeypatch):
    link = FakeLink(clock)
    link.status_count = 1
    FakeCfgEsp(link)
    monkeypatch.setattr(bridge, "SerialLink", lambda port: link)
    assert make_bridge("--set", "gap=6", "--set-only").run_set_only() is True


def test_set_only_gives_up_when_the_port_cannot_be_opened(clock, monkeypatch, capsys):
    class Broken:
        def __init__(self, port):
            pass

        def open(self):
            raise bridge.serial.SerialException("port busy")

        def close(self):
            pass

    monkeypatch.setattr(bridge, "SerialLink", Broken)
    start = clock.now
    assert make_bridge("--set", "gap=8", "--set-only").run_set_only() is False
    assert bridge.SET_ONLY_TIMEOUT <= clock.now - start <= bridge.SET_ONLY_TIMEOUT + 2
    assert "did not answer" in capsys.readouterr().out


def test_set_only_without_status_returns_false(clock, monkeypatch):
    link = FakeLink(clock)                                 # an ESP32 that never sends STATUS
    monkeypatch.setattr(bridge, "SerialLink", lambda port: link)
    assert make_bridge("--set", "gap=8", "--set-only").run_set_only() is False


def test_rx_thread_decodes_pong_stats_and_cfg_log_from_a_real_byte_stream():
    """The real SerialLink RX thread on pyserial's loop:// port: bytes in, dispatch out."""
    import threading
    import time as real_time

    link, sink = bridge.SerialLink("loop://"), latency.LatencyStats()
    link.sink = sink
    link.ser = bridge.serial.serial_for_url("loop://", timeout=0.02)
    link._thread = threading.Thread(target=link._rx_loop, daemon=True)
    link._thread.start()
    try:
        link._pings[41] = real_time.perf_counter()
        stream = (protocol.encode_frame(protocol.T_PONG, struct.pack("<II", 41, 777))
                  + protocol.encode_frame(protocol.T_STATS, stats_payload())
                  + protocol.encode_frame(protocol.T_LOG, b"cfg 3=2")
                  + b"ESP-ROM boot text\r\n")
        for i in range(0, len(stream), 7):                 # arrives in small pieces
            link.ser.write(stream[i:i + 7])
        end = real_time.perf_counter() + 2
        while real_time.perf_counter() < end and not (sink.pongs and sink.esp and link.cfg_replies):
            real_time.sleep(0.005)
        assert sink.pongs == 1 and 0 <= sink.take().rtts[0] < 1.0
        assert sink.esp == protocol.Stats(*STATS_VALUES)
        assert link.cfg_replies == 1 and link.error is None
    finally:
        link.close()