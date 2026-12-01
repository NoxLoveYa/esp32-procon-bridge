#!/usr/bin/env python3
"""Scripted INPUT source for the ESP32 firmware, with no gamepad needed.

Opens the ESP32's serial port itself (DTR/RTS low, so the board is not reset, like pc/bridge.py),
speaks docs/PROTOCOL.md through pc/protocol.py and sends INPUT frames at 250 Hz: centred sticks,
IMU at rest (accel -688, 0, 4038, gyro 0) and the buttons you script. It prints LOG frames,
STATUS changes and one STATS line per second. Do not run it together with pc/bridge.py: only one
program can hold the port.

    python tools/procon_input.py --port COM3 --duration 60
    python tools/procon_input.py --pair --press L+R --at 3 --hold 0.3
    python tools/procon_input.py --set sniff=0 --set gap=8 --press A --at 10 --hold 0.1 --count 5 --period 2

--press BUTTONS   buttons joined by +, e.g. A, L+R, Home. Names: Y X B A R ZR (right byte), Minus Plus
                  RStick LStick Home Capture (shared byte), Down Up Right Left L ZL (left byte), SR SL
                  (right byte), LSR LSL (left byte). Repeatable.
--at SECONDS      when the press of the previous --press starts (default 1)
--hold SECONDS    how long it is held (default 0.2)
--count N         press N times, --period seconds apart (default 1 time, 1 s)
--pair            COMMAND 0x01 (forget the stored Switch, go discoverable); resent until STATE 1
--command HEX@S   raw COMMAND byte S seconds in (e.g. 70@30: debug build only, close the link now)
--reset           pulse RTS (EN) first: reboot the ESP32 and keep the port open
--set key=value   CONFIG frame (gap, mode, gyro, sniff, reset), sent at the start; repeatable
--duration S      stop after S seconds (default: until Ctrl+C)
--quiet-stats     print a STATS line only every 10 s (events still print at once)

Exit code 0 when the run ended normally, 1 when the serial port failed.
"""
from __future__ import annotations

import argparse
import os
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "pc"))

import serial  # noqa: E402
import protocol  # noqa: E402

# name -> (byte index in the 3 button bytes, bit)
BUTTONS = {
    "Y": (0, 0x01), "X": (0, 0x02), "B": (0, 0x04), "A": (0, 0x08), "SR": (0, 0x10), "SL": (0, 0x20),
    "R": (0, 0x40), "ZR": (0, 0x80),
    "MINUS": (1, 0x01), "PLUS": (1, 0x02), "RSTICK": (1, 0x04), "LSTICK": (1, 0x08), "HOME": (1, 0x10),
    "CAPTURE": (1, 0x20),
    "DOWN": (2, 0x01), "UP": (2, 0x02), "RIGHT": (2, 0x04), "LEFT": (2, 0x08), "LSR": (2, 0x10),
    "LSL": (2, 0x20), "L": (2, 0x40), "ZL": (2, 0x80),
}

IMU_REST = (-688, 0, 4038, 0, 0, 0)
INPUT_PERIOD = 1 / 250


def parse_buttons(spec: str) -> bytes:
    out = bytearray(3)
    for name in spec.upper().split("+"):
        if name not in BUTTONS:
            raise argparse.ArgumentTypeError("unknown button %r (known: %s)" % (name, " ".join(sorted(BUTTONS))))
        idx, bit = BUTTONS[name]
        out[idx] |= bit
    return bytes(out)


class Press:
    def __init__(self, spec: str) -> None:
        self.spec = spec
        self.buttons = parse_buttons(spec)
        self.at = 1.0
        self.hold = 0.2
        self.count = 1
        self.period = 1.0

    def windows(self):
        return [(self.at + i * self.period, self.at + i * self.period + self.hold) for i in range(self.count)]


class _PressAction(argparse.Action):
    def __call__(self, parser, ns, values, option_string=None):
        presses = list(getattr(ns, self.dest) or [])
        presses.append(Press(values))
        setattr(ns, self.dest, presses)


def _modifier(attr, conv):
    class Action(argparse.Action):
        def __call__(self, parser, ns, values, option_string=None):
            presses = getattr(ns, "press") or []
            if not presses:
                parser.error("%s needs a --press before it" % option_string)
            setattr(presses[-1], attr, conv(values))
    return Action


def parse_set(text: str) -> tuple[str, int, int]:
    name, _, value = text.partition("=")
    name = name.strip().lower()
    if name == "reset":
        return name, protocol.CFG_RESET, 0
    if name not in protocol.CONFIG_KEYS or not value:
        raise argparse.ArgumentTypeError("expected key=value, key one of %s or reset" % ", ".join(protocol.CONFIG_KEYS))
    key, lo, hi = protocol.CONFIG_KEYS[name]
    try:
        v = int(value)
    except ValueError:
        raise argparse.ArgumentTypeError("%s needs a number" % name) from None
    if not lo <= v <= hi:
        raise argparse.ArgumentTypeError("%s must be %d..%d" % (name, lo, hi))
    return name, key, v


def input_frame(buttons: bytes) -> bytes:
    return protocol.encode_input(protocol.pack_input(buttons, (2048, 2048), (2048, 2048), [IMU_REST] * 3))


def format_stats(t: float, state: int, s: protocol.Stats) -> str:
    return ("[%5.0fs] st=%d rep %3d ref %3d in %3d | wait %4d/%4d us enq %4d/%4d us | sniff %5.2f ms | "
            "gap %d (eff %d) mode %d gyro %d allow_sniff %d" % (
                t, state, s.accepted, s.refused, s.inputs, s.wait_avg_us, s.wait_max_us, s.enq_avg_us,
                s.enq_max_us, s.sniff_ms, s.gap_ms, s.eff_gap_ms, s.mode, s.gyro, s.allow_sniff))


def main(argv=None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--port", default="COM3")
    p.add_argument("--press", action=_PressAction, metavar="BUTTONS")
    p.add_argument("--at", action=_modifier("at", float), type=float, metavar="SECONDS")
    p.add_argument("--hold", action=_modifier("hold", float), type=float, metavar="SECONDS")
    p.add_argument("--count", action=_modifier("count", int), type=int, metavar="N")
    p.add_argument("--period", action=_modifier("period", float), type=float, metavar="SECONDS")
    p.add_argument("--pair", action="store_true")
    p.add_argument("--reset", action="store_true", help="pulse RTS (EN) first: reboot the ESP32 and keep the port")
    p.add_argument("--command", dest="commands", action="append", default=[], metavar="HEX@SECONDS",
                   help="raw COMMAND byte at a time, e.g. 70@30 (0x70 = debug-build disconnect)")
    p.add_argument("--set", dest="sets", action="append", default=[], type=parse_set, metavar="KEY=VALUE")
    p.add_argument("--duration", type=float, default=0.0)
    p.add_argument("--quiet-stats", action="store_true")
    args = p.parse_args(argv)
    presses = args.press or []
    commands = []
    for item in args.commands:
        try:
            byte, _, at = item.partition("@")
            commands.append((float(at), int(byte, 16)))
        except ValueError:
            p.error("--command expects HEX@SECONDS, e.g. 70@30")
    commands.sort()

    ser = serial.Serial()
    ser.port = args.port
    ser.baudrate = protocol.BAUD
    ser.timeout = 0
    ser.write_timeout = 1
    ser.dtr = False
    ser.rts = False
    try:
        ser.open()
    except (serial.SerialException, OSError) as e:
        print("cannot open %s: %s" % (args.port, e), flush=True)
        return 1

    if args.reset:
        # EN is wired to RTS on the usual dev boards; DTR (GPIO0) stays low = high level = normal boot.
        ser.rts = True
        time.sleep(0.1)
        ser.rts = False
        time.sleep(0.05)
        ser.reset_input_buffer()

    decoder = protocol.FrameDecoder()
    neutral = input_frame(bytes(3))
    start = time.perf_counter()
    state = -1
    pair_done = not args.pair
    last_pair_try = -10.0
    sets_pending = list(args.sets)
    held_name = ""
    last_stats_print = -100.0
    next_tick = start

    def say(text: str) -> None:
        print("[%6.2f] %s" % (time.perf_counter() - start, text), flush=True)

    def handle(ftype: int, payload: bytes) -> None:
        nonlocal state, pair_done, last_stats_print
        if ftype == protocol.T_LOG and payload:
            say("[esp32] " + payload.decode("ascii", "replace"))
        elif ftype == protocol.T_STATUS and len(payload) == protocol.STATUS_LEN:
            new_state, leds = protocol.parse_status(payload)
            if new_state != state:
                say("STATUS %s (%d), player LEDs 0x%02X" % (protocol.STATUS_NAMES.get(new_state, "?"), new_state, leds))
                if new_state == protocol.STATE_PAIRING:
                    pair_done = True
            state = new_state
        elif ftype == protocol.T_STATS and len(payload) == protocol.STATS_LEN:
            now = time.perf_counter() - start
            if not args.quiet_stats or now - last_stats_print >= 10:
                last_stats_print = now
                print(format_stats(now, state, protocol.parse_stats(payload)), flush=True)
        elif ftype == protocol.T_RUMBLE and payload:
            say("RUMBLE " + payload.hex(" "))

    try:
        say("%s open; %d press script(s)%s" % (args.port, len(presses), ", pairing" if args.pair else ""))
        while True:
            now = time.perf_counter()
            t = now - start
            if args.duration and t >= args.duration:
                break

            if not pair_done and t - last_pair_try >= 1.0:
                last_pair_try = t
                ser.write(protocol.encode_frame(protocol.T_COMMAND, bytes((protocol.CMD_PAIR,))))
            while commands and t >= commands[0][0]:
                _, byte = commands.pop(0)
                ser.write(protocol.encode_frame(protocol.T_COMMAND, bytes((byte,))))
                say("COMMAND 0x%02X" % byte)
            if sets_pending and t >= 0.3:
                name, key, value = sets_pending.pop(0)
                ser.write(protocol.encode_config(key, value))
                say("CONFIG %s (key 0x%02X) = %d" % (name, key, value))

            buttons = bytes(3)
            names = []
            for pr in presses:
                for a, b in pr.windows():
                    if a <= t < b:
                        buttons = bytes(x | y for x, y in zip(buttons, pr.buttons))
                        names.append(pr.spec)
            held = "+".join(names)
            if held != held_name:
                held_name = held
                say("buttons: %s" % (held or "none"))
            ser.write(input_frame(buttons) if any(buttons) else neutral)

            next_tick += INPUT_PERIOD
            while True:
                data = ser.read(max(1, ser.in_waiting))
                for ftype, payload in decoder.feed(data):
                    handle(ftype, payload)
                left = next_tick - time.perf_counter()
                if left <= 0:
                    break
                if left > 0.002:
                    time.sleep(0.001)
            if time.perf_counter() - next_tick > 0.1:
                next_tick = time.perf_counter()  # fell behind (a stall): do not burst to catch up
    except KeyboardInterrupt:
        pass
    except (serial.SerialException, OSError) as e:
        say("serial error: %s" % e)
        return 1
    finally:
        try:
            ser.close()
        except (serial.SerialException, OSError):
            pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
