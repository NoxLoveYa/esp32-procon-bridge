"""Scuf (PS5 mode) -> PC -> ESP32 -> Nintendo Switch bridge.

Reads a DualSense / DualShock 4 style HID gamepad, converts it to Pro Controller
values (buttons, sticks, IMU) and streams INPUT frames to the ESP32 over serial.
See README.md, ../docs/LATENCY.md and ../docs/PROTOCOL.md.
"""
from __future__ import annotations

import argparse
import collections
import re
import sys
import threading
import time

import convert
import latency
import parsers
import protocol

try:
    import hid
except ImportError:  # pragma: no cover - reported at run time
    hid = None
try:
    import serial
    from serial.tools import list_ports
except ImportError:  # pragma: no cover
    serial = None
    list_ports = None

KEEPALIVE_MS = 8         # hid read timeout: the last state is re-sent when the pad is quiet this long
PING_INTERVAL = 0.1      # --latency: PING period
KEEP_FRAMES = 16         # written frame buffers kept alive (write_timeout=0: the write may still be pending)
MAX_PINGS = 64           # unanswered PING tokens kept
RUMBLE_REFRESH = 0.25    # re-send a non-zero rumble report this often
ESP_SILENCE_LIMIT = 3.0  # stop rumble when the ESP32 has been silent this long
PAIR_STATUS_TIMEOUT = 10.0  # --pair / --set: wait this long for the first STATUS frame
PAIR_TIMEOUT = 10.0         # --pair: and this long for STATUS to show "pairing"
PAIR_RESEND = 0.5           # --pair: COMMAND 0x01 repeat interval
CFG_REPLY_TIMEOUT = 1.5     # --set: wait this long for the `cfg` LOG replies
SET_ONLY_TIMEOUT = 15.0     # --set-only: give up opening the port / reaching the ESP32 after this
# All loop timing uses time.perf_counter(): time.monotonic() only ticks every 15.6 ms
# on Windows.

SERIAL_HINTS = ("cp210", "ch340", "ch341", "silicon labs", "wch")
SERIAL_VIDPIDS = {(0x10C4, 0xEA60), (0x1A86, 0x7523), (0x1A86, 0x55D4), (0x1A86, 0x5523)}


def say(msg: str) -> None:
    print(msg, flush=True)


class PadLost(Exception):
    pass


class LinkLost(Exception):
    pass


# --------------------------------------------------------------- Windows tuning

HIGH_PRIORITY_CLASS = 0x80
THREAD_PRIORITY_HIGHEST = 2
THREAD_PRIORITY_TIME_CRITICAL = 15
GIL_SWITCH_INTERVAL = 0.0005   # s; sys.setswitchinterval() default is 0.005


def _kernel32():
    import ctypes
    from ctypes import wintypes
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.GetCurrentProcess.restype = wintypes.HANDLE
    k.GetCurrentThread.restype = wintypes.HANDLE
    k.SetPriorityClass.argtypes = (wintypes.HANDLE, wintypes.DWORD)
    k.SetPriorityClass.restype = wintypes.BOOL
    k.SetThreadPriority.argtypes = (wintypes.HANDLE, ctypes.c_int)
    k.SetThreadPriority.restype = wintypes.BOOL
    return k


def set_thread_priority(level: int) -> bool:
    """Priority of the calling thread (Windows); False when it did not apply."""
    if sys.platform != "win32":
        return False
    try:
        k = _kernel32()
        return bool(k.SetThreadPriority(k.GetCurrentThread(), level))
    except (OSError, AttributeError, ImportError):
        return False


def tune_windows() -> str:
    """1 ms timer, HIGH process priority, TIME_CRITICAL for the calling (input) thread,
    and a 0.5 ms GIL switch interval so the RX / reporter threads hand the GIL back to the
    input thread quickly (the default 5 ms could hold an input back that long)."""
    if sys.platform != "win32":
        return "not Windows: no priority tuning"
    done = []
    sys.setswitchinterval(GIL_SWITCH_INTERVAL)
    done.append("GIL switch %.1f ms" % (GIL_SWITCH_INTERVAL * 1000))
    try:
        import ctypes
        ctypes.windll.winmm.timeBeginPeriod(1)
        done.append("timer 1 ms")
    except (OSError, AttributeError):
        pass
    try:
        k = _kernel32()
        if k.SetPriorityClass(k.GetCurrentProcess(), HIGH_PRIORITY_CLASS):
            done.append("process HIGH")
    except (OSError, AttributeError, ImportError):
        pass
    if set_thread_priority(THREAD_PRIORITY_TIME_CRITICAL):
        done.append("input thread TIME_CRITICAL")
    return ", ".join(done) or "priority tuning failed (running at normal priority)"


# ------------------------------------------------------------------ discovery

def _need_hid() -> None:
    if hid is None:
        sys.exit("Python package 'hidapi' is missing: pip install -r pc/requirements.txt")


def _need_serial() -> None:
    if serial is None:
        sys.exit("Python package 'pyserial' is missing: pip install -r pc/requirements.txt")


def parse_vidpid(text: str) -> tuple[int, int]:
    m = re.fullmatch(r"\s*(?:0x)?([0-9a-fA-F]{1,4})\s*:\s*(?:0x)?([0-9a-fA-F]{1,4})\s*", text)
    if not m:
        raise argparse.ArgumentTypeError("expected VVVV:PPPP in hex, e.g. 054C:0CE6")
    return int(m.group(1), 16), int(m.group(2), 16)


def parse_set(text: str) -> list[tuple[int, int]]:
    """`--set` argument -> [(config key, value)]. `gap=8`, `mode=1`, `gyro=2`, `sniff=1`,
    `reset` (or `reset=<n>`, the value is ignored); comma-separated lists are fine too."""
    out = []
    for item in text.split(","):
        item = item.strip()
        if not item:
            continue
        name, sep, val = item.partition("=")
        name = name.strip().lower()
        if name == "reset":
            if sep:
                try:
                    int(val)
                except ValueError:
                    raise argparse.ArgumentTypeError("reset takes no value (or a number that is ignored)")
            out.append((protocol.CFG_RESET, 0))
            continue
        if name not in protocol.CONFIG_KEYS:
            raise argparse.ArgumentTypeError(
                "unknown key %r: use gap=1..100, mode=0..1, gyro=0..2, sniff=0..1 or reset" % name)
        key, lo, hi = protocol.CONFIG_KEYS[name]
        try:
            value = int(val)
        except ValueError:
            raise argparse.ArgumentTypeError("%s needs a number, e.g. %s=%d" % (name, name, lo)) from None
        if not lo <= value <= hi:
            raise argparse.ArgumentTypeError("%s must be %d..%d" % (name, lo, hi))
        out.append((key, value))
    if not out:
        raise argparse.ArgumentTypeError("empty --set value")
    return out


def _is_gamepad(d: dict) -> bool:
    return d.get("usage_page") == 1 and d.get("usage") in (4, 5)


def _is_vendor_page(d: dict) -> bool:
    return d.get("usage_page", 0) >= 0xFF00


# hidapi 0.14+ hid_bus_type values in hid.enumerate()'s "bus_type".
BUS_USB, BUS_BLUETOOTH = 1, 2


def bus_is_bluetooth(d: dict) -> bool | None:
    """True / False when hid.enumerate() says Bluetooth / USB, None when unknown."""
    bus = d.get("bus_type")
    if bus == BUS_BLUETOOTH:
        return True
    if bus == BUS_USB:
        return False
    return None


def find_pads(vidpid: tuple[int, int] | None = None) -> list[dict]:
    """HID entries to open, best first. Without vidpid only known IDs, and no
    vendor-defined interfaces (a Scuf receiver has some that never send a report)."""
    _need_hid()
    out = []
    for d in hid.enumerate():
        key = (d["vendor_id"], d["product_id"])
        if vidpid is not None:
            if key != vidpid:
                continue
        elif key not in parsers.KNOWN_DEVICES or _is_vendor_page(d):
            continue
        out.append(d)
    out.sort(key=lambda d: 0 if _is_gamepad(d) else 1)
    return out


def list_devices() -> None:
    say("HID game controllers:")
    found = 0
    seen = set()
    if hid is None:
        say("  (python package 'hidapi' not installed)")
    else:
        for d in hid.enumerate():
            key = (d["vendor_id"], d["product_id"])
            if key not in parsers.KNOWN_DEVICES and not _is_gamepad(d):
                continue
            ident = (key, d.get("path"))
            if ident in seen:
                continue
            seen.add(ident)
            found += 1
            fmt = parsers.KNOWN_DEVICES.get(key)
            bt = bus_is_bluetooth(d)
            say("  %04X:%04X  %s  [%s]  usage %02X/%02X  %s%s%s" % (
                key[0], key[1],
                d.get("product_string") or "(unnamed)",
                fmt + " layout" if fmt else "unknown layout: use --vidpid/--format",
                d.get("usage_page", 0), d.get("usage", 0),
                d.get("manufacturer_string") or "",
                "" if bt is None else "  (Bluetooth)" if bt else "  (USB)",
                "  (no rumble motors)" if key in parsers.NO_RUMBLE else ""))
    if not found:
        say("  (none found)")
    say("Serial ports:")
    ports = list_ports.comports() if list_ports else []
    if not ports:
        say("  (none found)")
    for p in sorted(ports, key=lambda p: p.device):
        mark = "   <- likely ESP32 USB-serial" if _is_esp_port(p) else ""
        say("  %s  %s  %s%s" % (p.device, p.description, p.hwid, mark))


def _is_esp_port(p) -> bool:
    text = ("%s %s %s" % (p.description, p.manufacturer or "", p.product or "")).lower()
    if any(h in text for h in SERIAL_HINTS):
        return True
    return (p.vid, p.pid) in SERIAL_VIDPIDS


def autopick_port() -> str | None:
    _need_serial()
    ports = [p for p in list_ports.comports() if _is_esp_port(p)]
    if len(ports) == 1:
        return ports[0].device
    return None


# ------------------------------------------------------------------ HID source

class PadSource:
    """One opened HID gamepad: format detection, IMU calibration, reads, rumble."""

    def __init__(self, vidpid=None, fmt_override=None, want_rumble=True) -> None:
        self.vidpid = vidpid
        self.fmt = fmt_override
        self.want_rumble = want_rumble
        self.has_motors = True       # False for a device in parsers.NO_RUMBLE
        self.dev = None
        self.cal = parsers.ImuCalibration()
        self.bluetooth = False
        self.bus_bluetooth: bool | None = None  # from hid.enumerate(); None = unknown
        self.name = ""
        self._rumble_failed = False
        self._lock = threading.Lock()

    # -- open
    def open(self) -> bool:
        for d in find_pads(self.vidpid):
            dev = hid.device()
            try:
                dev.open_path(d["path"])
            except (OSError, ValueError):
                continue
            self.dev = dev
            self.bus_bluetooth = bus_is_bluetooth(d)
            key = (d["vendor_id"], d["product_id"])
            self.name = "%04X:%04X %s" % (key[0], key[1], d.get("product_string") or "")
            if self.fmt is None:
                self.fmt = parsers.KNOWN_DEVICES.get(key)
            if key in parsers.NO_RUMBLE:
                self.has_motors = False
                self.want_rumble = False
            try:
                self._setup()
            except OSError:
                self.close()
                continue
            return True
        return False

    def _setup(self) -> None:
        # The pump only ever calls read(n, ms) with ms > 0 (hid_read_timeout, which
        # wakes as soon as a report arrives), so the device stays in blocking mode.
        calibrated = False
        # The bus from hid.enumerate() is authoritative; without it guess from the reports.
        self.bluetooth = bool(self.bus_bluetooth)
        if self.fmt == parsers.DUALSENSE:
            # Reading feature 0x05 also switches a Bluetooth DualSense to full reports.
            calibrated = self._load_calibration(False)
        elif self.fmt == parsers.DS4 and self.bus_bluetooth is not None:
            calibrated = self._load_calibration(self.bluetooth)
        # Reports are only read here to find the layout or the bus; a known pad starts clean.
        first = self._peek_reports() if self.fmt is None or self.bus_bluetooth is None else []
        if self.fmt is None:
            votes = [parsers.guess_format(r) for r in first]
            ds, ds4 = votes.count(parsers.DUALSENSE), votes.count(parsers.DS4)
            if ds == 0 and ds4 == 0:
                say("warning: cannot tell the report layout; assuming dualsense. "
                    "Use --format dualsense|ds4 if the values look wrong (see --raw).")
                self.fmt = parsers.DUALSENSE
            else:
                self.fmt = parsers.DUALSENSE if ds >= ds4 else parsers.DS4
        if first and self.bus_bluetooth is None:
            self.bluetooth = parsers.is_bluetooth_report(self.fmt, first[-1])
        if not calibrated:
            calibrated = self._load_calibration(self.fmt == parsers.DS4 and self.bluetooth)
        say("controller: %s  layout=%s  %s  IMU calibration: %s" % (
            self.name, self.fmt, "Bluetooth" if self.bluetooth else "USB",
            "from device" if calibrated else "nominal scales (device serves no calibration report)"))
        if not self.has_motors:
            say("note: this controller has no rumble motors; no output reports are written to it")
        elif self.want_rumble and self.bluetooth:
            say("note: Bluetooth output reports are not implemented, rumble disabled")

    def _peek_reports(self, seconds: float = 1.0, count: int = 20) -> list[bytes]:
        out: list[bytes] = []
        end = time.perf_counter() + seconds
        while time.perf_counter() < end and len(out) < count:
            r = self.dev.read(128, 50)
            if r:
                out.append(bytes(r))
        return out

    def _load_calibration(self, ds4_bluetooth: bool) -> bool:
        if self.fmt == parsers.DUALSENSE:
            ids = [(parsers.DS_CALIB_ID, parsers.DS_CALIB_LEN)]
        elif ds4_bluetooth:
            ids = [(parsers.DS4_CALIB_BT_ID, parsers.DS4_CALIB_BT_LEN)]
        else:
            ids = [(parsers.DS4_CALIB_USB_ID, parsers.DS4_CALIB_USB_LEN)]
        for rid, length in ids:
            try:
                rep = bytes(self.dev.get_feature_report(rid, length))
            except (OSError, ValueError):
                continue
            cal = parsers.parse_calibration(rep, ds4_bluetooth)
            if cal.from_device:
                self.cal = cal
                return True
        return False

    @property
    def rumble_enabled(self) -> bool:
        return self.want_rumble and self.has_motors and not self.bluetooth

    # -- io
    def read(self, timeout_ms: int) -> bytes:
        """Block until a report arrives or timeout_ms (> 0) passes; b"" on timeout."""
        try:
            r = self.dev.read(128, timeout_ms)
        except (OSError, ValueError) as e:
            raise PadLost("controller read failed: %s" % e) from e
        return bytes(r) if r else b""

    def set_rumble(self, left: int, right: int, quiet: bool = False) -> None:
        if not self.rumble_enabled or self._rumble_failed or self.dev is None:
            return
        try:
            with self._lock:
                self.dev.write(parsers.build_rumble_report(self.fmt, left, right))
        except (OSError, ValueError) as e:
            self._rumble_failed = True
            if not quiet:
                say("rumble output failed (%s); rumble disabled" % e)

    def close(self) -> None:
        if self.dev is not None:
            try:
                self.set_rumble(0, 0, quiet=True)
                self.dev.close()
            except (OSError, ValueError):
                pass
            self.dev = None


# ----------------------------------------------------------------- serial link

def format_leds(b: int) -> str:
    solid, flash = b & 0x0F, b >> 4
    return "".join("#" if solid >> i & 1 else "*" if flash >> i & 1 else "-" for i in range(4))


class SerialLink:
    """The ESP32 port. All writes come from the input thread; the RX thread only reads."""

    def __init__(self, port: str) -> None:
        self.port = port
        self.write_timeout = 0.0   # 0 = WriteFile returns at once, never waits for the driver
        self.ser = None
        self.motors = (0, 0)
        self.last_rx = time.perf_counter()
        self.error: Exception | None = None
        self.status: tuple[int, int] | None = None   # latest (state, leds)
        self.status_count = 0                        # STATUS frames received so far
        self.cfg_replies = 0                         # `cfg ...` LOG lines received so far
        self.esp_stats: protocol.Stats | None = None
        self.sink: latency.LatencyStats | None = None
        self._last_status = None
        self._decoder = protocol.FrameDecoder()
        self._pings: dict[int, float] = {}           # PING token -> send time
        self._ping_lock = threading.Lock()           # input thread adds/evicts, RX thread pops
        self._token = 0
        # write_timeout=0: WriteFile may still be reading a frame after write() returned,
        # so the last frames stay referenced until they are certainly done.
        self._keep: collections.deque[bytes] = collections.deque(maxlen=KEEP_FRAMES)
        self.bad_writes = 0                          # write() returned 0 or fewer bytes than given
        self._stats_len_warned = False
        self._stop = threading.Event()
        self._thread = None

    def open(self) -> None:
        # DTR/RTS low before open so the board is not reset by the port opening.
        ser = serial.Serial()
        ser.port = self.port
        ser.baudrate = protocol.BAUD
        ser.timeout = 0.02
        ser.write_timeout = self.write_timeout
        ser.dtr = False
        ser.rts = False
        ser.open()
        self.ser = ser
        self.last_rx = time.perf_counter()
        self._thread = threading.Thread(target=self._rx_loop, daemon=True, name="serial-rx")
        self._thread.start()

    def _write(self, frame: bytes) -> None:
        if self.error is not None:
            raise LinkLost("serial error: %s" % self.error)
        self._keep.append(frame)   # before the write, so the buffer outlives a pending write
        try:
            n = self.ser.write(frame)
        except (serial.SerialException, OSError) as e:
            self.error = e
            raise LinkLost("serial write failed: %s" % e) from e
        if n != len(frame):   # pyserial returns 0 when WriteFile refused the buffer
            self.bad_writes += 1
            if self.sink is not None:
                self.sink.bad_writes += 1

    def send_input(self, payload: bytes, ping: bool = False) -> None:
        """One INPUT frame. With ping=True a PING frame rides in the same write, in front
        of the INPUT (PROTOCOL.md): the ESP32 answers it as soon as it is parsed, so the PING
        does not wait for the INPUT's wire time. One write because pyserial reuses one
        OVERLAPPED structure, and with write_timeout=0 a second write right behind the first
        could start while it is still pending."""
        frame = protocol.encode_input(payload)
        if ping:
            frame = self._ping_frame() + frame
        self._write(frame)

    def send(self, ftype: int, payload: bytes = b"") -> None:
        self._write(protocol.encode_frame(ftype, payload))

    def _ping_frame(self) -> bytes:
        token = self._token = (self._token + 1) & 0xFFFFFFFF
        with self._ping_lock:   # the RX thread pops from the same dict
            pings = self._pings
            if len(pings) >= MAX_PINGS:   # the ESP32 is not answering: do not grow forever
                del pings[next(iter(pings))]
            pings[token] = time.perf_counter()
        return protocol.encode_ping(token)

    def ping(self) -> None:
        self._write(self._ping_frame())

    def _rx_loop(self) -> None:
        set_thread_priority(THREAD_PRIORITY_HIGHEST)   # wake fast for PONG
        try:
            while not self._stop.is_set():
                data = self.ser.read(max(1, self.ser.in_waiting))
                for ftype, payload in self._decoder.feed(data):
                    self._dispatch(ftype, payload)
        except (serial.SerialException, OSError) as e:
            if not self._stop.is_set():
                self.error = e

    def _dispatch(self, ftype: int, payload: bytes) -> None:
        now = self.last_rx = time.perf_counter()
        if ftype == protocol.T_PONG and len(payload) == protocol.PONG_LEN:
            token, _esp_us = protocol.parse_pong(payload)
            with self._ping_lock:
                sent = self._pings.pop(token, None)
            if sent is not None and self.sink is not None:
                self.sink.record_rtt(now - sent)
        elif ftype == protocol.T_STATS and len(payload) == protocol.STATS_LEN:
            self.esp_stats = protocol.parse_stats(payload)
            if self.sink is not None:
                self.sink.record_esp(self.esp_stats, now)
        elif ftype == protocol.T_STATS:
            if not self._stats_len_warned:   # an older firmware: its STATS are shorter
                self._stats_len_warned = True
                say("warning: STATS frame of %d bytes ignored (expected %d): reflash the "
                    "firmware, it is older than this PC app" % (len(payload), protocol.STATS_LEN))
        elif ftype == protocol.T_RUMBLE and len(payload) == protocol.RUMBLE_LEN:
            self.motors = convert.rumble_to_motors(payload)
        elif ftype == protocol.T_STATUS and len(payload) == protocol.STATUS_LEN:
            state, leds = protocol.parse_status(payload)
            if state != protocol.STATE_STREAMING:
                self.motors = (0, 0)   # Switch link gone or not up: never leave a motor running
            self.status = (state, leds)
            self.status_count += 1
            if (state, leds) != self._last_status:
                self._last_status = (state, leds)
                say("[esp32] state: %s   player LEDs [%s] (0x%02X)" % (
                    protocol.STATUS_NAMES.get(state, "unknown(%d)" % state),
                    format_leds(leds), leds))
        elif ftype == protocol.T_LOG and payload:
            text = payload.decode("ascii", "replace")
            if text.startswith("cfg "):
                self.cfg_replies += 1
            say("[esp32] " + text)

    def close(self) -> None:
        self._stop.set()
        self.motors = (0, 0)
        try:
            if self.ser is not None:
                self.ser.close()
        except (serial.SerialException, OSError):
            pass
        if self._thread is not None:
            self._thread.join(timeout=1)


class NullLink:
    """--no-serial: the SerialLink interface without a port. INPUT frames are encoded
    (so the timing includes that work) and dropped."""

    def __init__(self) -> None:
        self.motors = (0, 0)
        self.last_rx = time.perf_counter()
        self.error = None
        self.status = None
        self.status_count = 0
        self.cfg_replies = 0
        self.sink = None

    def open(self) -> None:
        pass

    def send_input(self, payload: bytes, ping: bool = False) -> None:
        protocol.encode_input(payload)

    def send(self, ftype: int, payload: bytes = b"") -> None:
        pass

    def ping(self) -> None:
        pass

    def close(self) -> None:
        pass


# ---------------------------------------------------------------------- bridge

class Bridge:
    def __init__(self, args, port: str | None) -> None:
        self.args = args
        self.port = port
        self.pair_pending = args.pair
        self.cfg_frames: list[tuple[int, int]] = [kv for group in (args.set or []) for kv in group]
        self.cfg_pending = bool(self.cfg_frames)
        self.stats = latency.LatencyStats()
        self.stop_requested = False

    def request_stop(self) -> None:
        self.stop_requested = True

    def run(self) -> None:
        src = link = None
        try:
            while not self.stop_requested:
                try:
                    if src is None:
                        src = self._wait_pad(link)
                    if link is None and not self.args.raw:
                        link = self._wait_link()
                    if self.args.raw:
                        self._raw_loop(src)
                    else:
                        self._pump(src, link)
                except PadLost as e:
                    say("controller lost (%s); waiting for it to come back" % e)
                    if src is not None:
                        src.close()
                    src = None
                except LinkLost as e:
                    say("%s; reconnecting to %s" % (e, self.port))
                    if link is not None:
                        link.close()
                    link = None
        except KeyboardInterrupt:
            say("stopping")
        finally:
            if src is not None:
                src.close()
            if link is not None:
                link.close()

    def run_set_only(self) -> bool:
        """--set-only: open the port, send the CONFIG frames, print the replies, close."""
        link = None
        try:
            link = self._wait_link()
            return not self.cfg_pending
        except LinkLost as e:
            say(str(e))
            return False
        except KeyboardInterrupt:
            say("stopping")
            return False
        finally:
            if link is not None:
                link.close()

    def _wait_pad(self, link: SerialLink | None) -> PadSource:
        warned = False
        while True:
            src = PadSource(self.args.vidpid, self.args.format, not self.args.no_rumble)
            if src.open():
                return src
            if not warned:
                say("waiting for a controller%s ... (run with --list to see what Windows sees)" % (
                    " with VID:PID %04X:%04X" % self.args.vidpid if self.args.vidpid else ""))
                warned = True
            if link is not None and link.error is not None:
                raise LinkLost("serial error: %s" % link.error)
            if self.stop_requested:
                raise KeyboardInterrupt
            time.sleep(1.0)

    def _wait_link(self):
        if self.args.no_serial:
            return NullLink()
        warned = False
        first_try = time.perf_counter()
        while True:
            if self.args.set_only and time.perf_counter() - first_try > SET_ONLY_TIMEOUT:
                raise LinkLost("--set-only: the ESP32 on %s did not answer within %d s" % (
                    self.port, SET_ONLY_TIMEOUT))
            link = SerialLink(self.port)
            link.write_timeout = self.args.write_timeout
            link.sink = self.stats
            try:
                link.open()
            except (serial.SerialException, OSError) as e:
                link.close()
                if not warned:
                    say("cannot open %s (%s); retrying" % (self.port, e))
                    warned = True
                time.sleep(1.0)
                continue
            say("serial: %s open at %d baud" % (self.port, protocol.BAUD))
            try:
                if self.pair_pending and self._pair(link):
                    self.pair_pending = False
                link.send(protocol.T_COMMAND, bytes((protocol.CMD_STATUS,)))
                if self.cfg_pending and self._apply_config(link):
                    self.cfg_pending = False
            except LinkLost:
                link.close()
                time.sleep(1.0)
                continue
            return link

    def _wait_first_status(self, link, timeout: float) -> bool:
        """Ask for STATUS every 500 ms until one arrives; False after `timeout` s."""
        end = time.perf_counter() + timeout
        next_ask = 0.0
        while link.status_count == 0:
            now = time.perf_counter()
            if now >= end:
                return False
            if now >= next_ask:  # the firmware also sends one per second by itself
                link.send(protocol.T_COMMAND, bytes((protocol.CMD_STATUS,)))
                next_ask = now + PAIR_RESEND
            self._check_link(link)
            time.sleep(0.01)
        return True

    def _apply_config(self, link) -> bool:
        """--set: after the first STATUS send every CONFIG frame, wait for the `cfg` LOG
        replies (printed by the RX thread). True when the frames went out."""
        if not self._wait_first_status(link, PAIR_STATUS_TIMEOUT):
            say("--set: no STATUS frame from the ESP32 within %d s; settings NOT sent. Will "
                "retry if the serial link reconnects." % PAIR_STATUS_TIMEOUT)
            return False
        before = link.cfg_replies
        for key, value in self.cfg_frames:
            link.send(protocol.T_CONFIG, protocol.config_payload(key, value))
        end = time.perf_counter() + CFG_REPLY_TIMEOUT
        while link.cfg_replies - before < len(self.cfg_frames) and time.perf_counter() < end:
            self._check_link(link)
            time.sleep(0.005)
        got = link.cfg_replies - before
        say("--set: %d CONFIG frame(s) sent, %d `cfg` repl%s%s" % (
            len(self.cfg_frames), got, "y" if got == 1 else "ies",
            "" if got >= len(self.cfg_frames) else " (firmware too old, or the reply was lost)"))
        return True

    def _pair(self, link: SerialLink) -> bool:
        """--pair: wait for the first STATUS, then send COMMAND 0x01 every 500 ms
        until STATUS shows state 1 (pairing). True when confirmed; False on timeout,
        in which case pair_pending stays set and the next (re)connect tries again."""
        say("--pair: waiting for the first STATUS frame from the ESP32 ...")
        if not self._wait_first_status(link, PAIR_STATUS_TIMEOUT):
            say("--pair: no STATUS frame from the ESP32 within %d s (wrong port, board "
                "resetting, or firmware not running); pairing NOT started. Will retry "
                "if the serial link reconnects." % PAIR_STATUS_TIMEOUT)
            return False
        seen = link.status_count   # only a STATUS received after the command confirms
        end = time.perf_counter() + PAIR_TIMEOUT
        while True:
            link.send(protocol.T_COMMAND, bytes((protocol.CMD_PAIR,)))
            resend_at = time.perf_counter() + PAIR_RESEND
            while time.perf_counter() < resend_at:
                self._check_link(link)
                if link.status_count > seen and link.status[0] == protocol.STATE_PAIRING:
                    say("pairing confirmed (ESP32 is discoverable): put the Switch on "
                        "'Change Grip/Order' (or Controllers > Pair) now")
                    return True
                time.sleep(0.01)
            if time.perf_counter() >= end:
                state = link.status[0] if link.status else -1
                say("--pair: the ESP32 did not enter pairing mode within %d s (last state: %s); "
                    "pairing NOT confirmed. Will retry if the serial link reconnects."
                    % (PAIR_TIMEOUT, protocol.STATUS_NAMES.get(state, "unknown")))
                return False

    def _pump(self, src: PadSource, link) -> None:
        """The input loop: block in hid read, and for every report parse, convert,
        encode and write at once. When the pad is quiet for KEEPALIVE_MS the last
        state is sent again. Nothing here sleeps or waits for the serial RX."""
        a = self.args
        conv = convert.Converter(src.cal, a.layout, a.deadzone, a.trigger_threshold)
        parse = parsers.parse_dualsense if src.fmt == parsers.DUALSENSE else parsers.parse_ds4
        perf = time.perf_counter
        read, send_input, update, payload = src.read, link.send_input, conv.update, conv.payload
        record = self.stats.record_report if a.latency else None
        ping = a.latency and not a.no_serial
        rumble = src.rumble_enabled
        have_state = False
        unparsed = 0
        prev = None            # arrival time of the previous report
        next_ping = 0.0
        last_rumble_write = 0.0
        written = (0, 0)
        started = perf()
        try:
            while not self.stop_requested:
                if link.error is not None:
                    raise LinkLost("serial error: %s" % link.error)
                data = read(KEEPALIVE_MS)
                t0 = perf()
                if data:
                    st = parse(data)
                    if st is None:
                        unparsed += 1
                        if unparsed == 20 and not have_state:
                            say("warning: reports are not parsing as %s (first byte 0x%02X, "
                                "%d bytes). Try --raw / --format." % (src.fmt, data[0], len(data)))
                        continue
                    update(st, t0)
                    have_state = True
                    due = ping and t0 >= next_ping
                    send_input(payload(t0), due)
                    if record:
                        record(None if prev is None else t0 - prev, perf() - t0)
                    prev = t0
                    if due:
                        next_ping = t0 + PING_INTERVAL
                elif have_state:
                    due = ping and t0 >= next_ping
                    send_input(payload(t0), due)
                    self.stats.keepalives += 1
                    if due:
                        next_ping = t0 + PING_INTERVAL
                elif t0 - started > 5 and unparsed == 0:
                    say("no reports from the controller yet")
                    started = t0
                if rumble:
                    target = link.motors
                    if t0 - link.last_rx > ESP_SILENCE_LIMIT:
                        target = (0, 0)
                    if target != written or (target != (0, 0) and t0 - last_rumble_write > RUMBLE_REFRESH):
                        if t0 - last_rumble_write >= 0.01:
                            src.set_rumble(*target)
                            written = target
                            last_rumble_write = t0
        finally:
            src.set_rumble(0, 0, quiet=True)

    @staticmethod
    def _check_link(link) -> None:
        if link.error is not None:
            raise LinkLost("serial error: %s" % link.error)

    def _raw_loop(self, src: PadSource) -> None:
        a = self.args
        conv = convert.Converter(src.cal, a.layout, a.deadzone, a.trigger_threshold)
        say("raw mode: report format=%s. Hex dump + parsed values, ~4 per second (Ctrl+C to stop)." % src.fmt)
        last_print = 0.0
        prev = b""
        changed: set[int] = set()
        last_buttons = None
        t0 = time.perf_counter()
        while not self.stop_requested:
            data = src.read(50)
            if not data:
                continue
            if prev and len(prev) == len(data) and prev[0] == data[0]:
                changed.update(i for i in range(len(data)) if data[i] != prev[i])
            prev = data
            st = parsers.parse_report(src.fmt, data)
            if st is not None:
                conv.update(st)
            buttons = tuple(st.button_names()) if st else None
            now = time.perf_counter()
            if now - last_print < 0.25 and buttons == last_buttons:
                continue
            last_print, last_buttons = now, buttons
            say("--- t=%.2fs report id=0x%02X len=%d" % (now - t0, data[0], len(data)))
            for i in range(0, len(data), 16):
                say("  %02X: %s" % (i, " ".join("%02X" % b for b in data[i:i + 16])))
            say("  bytes that changed since last print: %s" % (sorted(changed) or "-"))
            changed.clear()
            if st is None:
                say("  not parsed as %s (wrong --format, or an unsupported report)" % src.fmt)
                continue
            say("  sticks L=(%d,%d) R=(%d,%d)  L2=%d R2=%d  pressed=%s" % (
                st.lx, st.ly, st.rx, st.ry, st.l2, st.r2, ",".join(st.button_names()) or "-"))
            say("  raw gyro=%s accel=%s" % (st.gyro, st.accel))
            imu = conv.imu.convert(st.gyro, st.accel)
            mb = convert.map_buttons(st, a.layout, a.trigger_threshold)
            say("  switch: buttons=%s sticks L=%s R=%s  accel=%s gyro=%s" % (
                mb.hex(" "), convert.stick_to_switch(st.lx, st.ly, a.deadzone),
                convert.stick_to_switch(st.rx, st.ry, a.deadzone), imu[:3], imu[3:]))


# ------------------------------------------------------------------------ main

def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Bridge a PS5-mode Scuf (DualSense/DS4 HID) to an ESP32 Switch Pro Controller emulator.")
    p.add_argument("--port", help="serial port of the ESP32, e.g. COM5 (auto-picked if one CP210x/CH340 exists)")
    p.add_argument("--list", action="store_true", help="list HID game controllers and serial ports, then exit")
    p.add_argument("--raw", action="store_true", help="hex-dump HID reports and parsed values; no serial needed")
    p.add_argument("--pair", action="store_true",
                   help="send the pairing command until the ESP32 reports pairing mode "
                        "(forget Switch, become discoverable)")
    p.add_argument("--layout", choices=(convert.LAYOUT_POSITIONAL, convert.LAYOUT_LABEL),
                   default=convert.LAYOUT_POSITIONAL,
                   help="positional: Cross->B Circle->A Square->Y Triangle->X (default); "
                        "label: Cross->A Circle->B Square->X Triangle->Y")
    p.add_argument("--vidpid", type=parse_vidpid, metavar="VVVV:PPPP",
                   help="open this HID device (hex), for adapters with another VID:PID")
    p.add_argument("--format", choices=parsers.FORMATS, help="force the report layout")
    p.add_argument("--no-rumble", action="store_true", help="never write output reports to the controller")
    p.add_argument("--deadzone", type=float, default=0.0,
                   help="stick deadzone, fraction of full deflection (default 0: the Switch "
                        "applies its own)")
    p.add_argument("--trigger-threshold", type=int, default=30, metavar="0-255",
                   help="L2/R2 analog value that counts as ZL/ZR (default 30)")
    p.add_argument("--set", action="append", type=parse_set, metavar="KEY=VALUE",
                   help="tune the ESP32 at run time (repeatable): gap=1..100 (min ms between "
                        "reports), mode=0|1 (1 = send on INPUT arrival), gyro=0..2 (scaling), "
                        "sniff=0|1 (allow Bluetooth sniff), reset (defaults). Sent after the "
                        "first STATUS; saved on the ESP32.")
    p.add_argument("--set-only", action="store_true",
                   help="send the --set values, print the replies and exit (no controller needed)")
    p.add_argument("--latency", action="store_true",
                   help="print one line per second: pad rate, PC processing time, serial "
                        "round trip, ESP32 STATS and an estimated total delay")
    p.add_argument("--latency-seconds", type=float, metavar="N",
                   help="with --latency: exit after N seconds and print a summary")
    p.add_argument("--no-serial", action="store_true",
                   help="dry run: read and convert the pad but send nothing (the INPUT frames "
                        "are built and dropped). With --latency it measures the PC side alone.")
    p.add_argument("--write-timeout", type=float, default=0.0, metavar="S",
                   help="serial write timeout in seconds. 0 (default): the write never waits "
                        "for the driver. Try 0.01 if the port reports write errors.")
    return p


def main(argv=None) -> int:
    args = build_parser().parse_args(argv)
    if args.list:
        list_devices()
        return 0
    if not 0.0 <= args.deadzone < 0.9:
        sys.exit("--deadzone must be 0..0.9")
    if not 0 <= args.trigger_threshold <= 255:
        sys.exit("--trigger-threshold must be 0..255")
    if args.write_timeout < 0:
        sys.exit("--write-timeout must be >= 0")
    if args.latency_seconds is not None:
        if args.latency_seconds <= 0:
            sys.exit("--latency-seconds must be > 0")
        args.latency = True
    if args.set_only and not args.set:
        sys.exit("--set-only needs at least one --set KEY=VALUE")
    if args.set_only and args.no_serial:
        sys.exit("--set-only needs the serial port; it cannot be combined with --no-serial")
    if args.set and args.no_serial:
        sys.exit("--set needs the serial port; it cannot be combined with --no-serial")
    if args.raw and (args.latency or args.set or args.no_serial):
        sys.exit("--raw only reads the controller; it cannot be combined with --latency, --set or --no-serial")
    if not args.set_only:
        _need_hid()
    port = None
    if not args.raw and not args.no_serial:
        _need_serial()
        port = args.port or autopick_port()
        if port is None:
            say("No --port given and not exactly one CP210x/CH340 serial port found.")
            list_devices()
            return 2
    say("priority: " + tune_windows())
    bridge = Bridge(args, port)
    if args.set_only:
        return 0 if bridge.run_set_only() else 1
    reporter = None
    if args.latency:
        reporter = latency.LatencyReporter(bridge.stats, args.latency_seconds, say, bridge.request_stop)
        reporter.start()
    try:
        bridge.run()
    finally:
        if reporter is not None:
            elapsed = time.perf_counter() - reporter.started_at
            reporter.stop()
            reporter.join(timeout=1)
            reporter.finish(elapsed)    # no-op when the reporter already printed the summary
    return 0


if __name__ == "__main__":
    sys.exit(main())
