#!/usr/bin/env python3
"""Bluetooth Classic inquiry scan from Windows (Win32 API, no extra packages).

Runs a real BR/EDR inquiry (HCI Inquiry) through BluetoothFindFirstDevice /
BluetoothFindNextDevice with fIssueInquiry = TRUE and prints every device the
Windows Bluetooth stack returns: name, address, Class of Device, flags.

Use it to check that the ESP32 ("Pro Controller") is discoverable:

    python tools/bt_inquiry.py                     # one scan, all devices
    python tools/bt_inquiry.py --find "Pro Controller"
    python tools/bt_inquiry.py --find 7C:BB:8A --repeat 3 --interval 20

Exit code with --find: 0 when a matching device was seen in at least one scan,
1 when not, 2 on an API error. Without --find the exit code is 0 unless the API fails.

Notes:
- Windows only. Needs a Bluetooth radio that is on.
- The inquiry lasts cTimeoutMultiplier x 1.28 s (default 8 = about 10 s). Windows also
  returns remembered (paired) devices without hearing them, flagged `remembered`: such a
  device being listed proves nothing about discoverability. A device that is only
  `unknown` (not remembered, not authenticated, not connected) was heard in this inquiry.
- The Windows inquiry uses the General Inquiry Access Code (GIAC). A device that answers
  only the Limited one (LIAC) would not be found.
- The Class of Device is the one the device sent in its inquiry response.
"""
from __future__ import annotations

import argparse
import ctypes
import sys
import time
from ctypes import wintypes

MAJOR = {
    0: "misc", 1: "computer", 2: "phone", 3: "network", 4: "audio/video",
    5: "peripheral", 6: "imaging", 7: "wearable", 8: "toy", 9: "health",
}


class SYSTEMTIME(ctypes.Structure):
    _fields_ = [(n, wintypes.WORD) for n in (
        "wYear", "wMonth", "wDayOfWeek", "wDay", "wHour", "wMinute", "wSecond", "wMilliseconds")]


class BLUETOOTH_DEVICE_SEARCH_PARAMS(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("fReturnAuthenticated", wintypes.BOOL),
        ("fReturnRemembered", wintypes.BOOL),
        ("fReturnUnknown", wintypes.BOOL),
        ("fReturnConnected", wintypes.BOOL),
        ("fIssueInquiry", wintypes.BOOL),
        ("cTimeoutMultiplier", ctypes.c_ubyte),
        ("hRadio", wintypes.HANDLE),
    ]


class BLUETOOTH_DEVICE_INFO(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("Address", ctypes.c_ulonglong),
        ("ulClassofDevice", wintypes.ULONG),
        ("fConnected", wintypes.BOOL),
        ("fRemembered", wintypes.BOOL),
        ("fAuthenticated", wintypes.BOOL),
        ("stLastSeen", SYSTEMTIME),
        ("stLastUsed", SYSTEMTIME),
        ("szName", wintypes.WCHAR * 248),
    ]


def _load():
    try:
        dll = ctypes.WinDLL("bthprops.cpl")
    except OSError:
        dll = ctypes.WinDLL("BluetoothApis.dll")
    dll.BluetoothFindFirstDevice.restype = wintypes.HANDLE
    dll.BluetoothFindFirstDevice.argtypes = [
        ctypes.POINTER(BLUETOOTH_DEVICE_SEARCH_PARAMS), ctypes.POINTER(BLUETOOTH_DEVICE_INFO)]
    dll.BluetoothFindNextDevice.restype = wintypes.BOOL
    dll.BluetoothFindNextDevice.argtypes = [wintypes.HANDLE, ctypes.POINTER(BLUETOOTH_DEVICE_INFO)]
    dll.BluetoothFindDeviceClose.restype = wintypes.BOOL
    dll.BluetoothFindDeviceClose.argtypes = [wintypes.HANDLE]
    return dll


def fmt_addr(value: int) -> str:
    return ":".join(f"{(value >> s) & 0xFF:02X}" for s in range(40, -8, -8))


def describe_cod(cod: int) -> str:
    major = (cod >> 8) & 0x1F
    minor = (cod >> 2) & 0x3F
    text = f"major={MAJOR.get(major, major)} minor=0x{minor:02X}"
    if cod & 0x2000:
        text += ", service bit 0x2000 (limited discoverable) set"
    return text


def scan(timeout_multiplier: int, inquiry: bool = True) -> list[dict]:
    """One pass of BluetoothFindFirstDevice/NextDevice; returns a list of device dicts."""
    dll = _load()
    params = BLUETOOTH_DEVICE_SEARCH_PARAMS()
    params.dwSize = ctypes.sizeof(params)
    params.fReturnAuthenticated = True
    params.fReturnRemembered = True
    params.fReturnUnknown = True
    params.fReturnConnected = True
    params.fIssueInquiry = inquiry
    params.cTimeoutMultiplier = timeout_multiplier
    params.hRadio = None
    info = BLUETOOTH_DEVICE_INFO()
    info.dwSize = ctypes.sizeof(info)

    found = []
    handle = dll.BluetoothFindFirstDevice(ctypes.byref(params), ctypes.byref(info))
    if not handle:
        err = ctypes.get_last_error() or ctypes.windll.kernel32.GetLastError()
        if err == 259:  # ERROR_NO_MORE_ITEMS: the scan ran and nothing was found
            return found
        raise OSError(err, "BluetoothFindFirstDevice failed (no radio, or Bluetooth is off?)")
    try:
        while True:
            seen = info.stLastSeen
            found.append({
                "name": info.szName,
                "address": fmt_addr(info.Address),
                "cod": info.ulClassofDevice,
                "connected": bool(info.fConnected),
                "remembered": bool(info.fRemembered),
                "authenticated": bool(info.fAuthenticated),
                "last_seen": f"{seen.wYear:04d}-{seen.wMonth:02d}-{seen.wDay:02d} "
                             f"{seen.wHour:02d}:{seen.wMinute:02d}:{seen.wSecond:02d}",
            })
            info = BLUETOOTH_DEVICE_INFO()
            info.dwSize = ctypes.sizeof(info)
            if not dll.BluetoothFindNextDevice(handle, ctypes.byref(info)):
                break
    finally:
        dll.BluetoothFindDeviceClose(handle)
    return found


def flags_of(d: dict) -> str:
    f = [n for n in ("connected", "remembered", "authenticated") if d[n]]
    return ",".join(f) if f else "unknown (heard in inquiry)"


def matches(d: dict, needle: str) -> bool:
    n = needle.lower()
    return n in d["name"].lower() or n.replace("-", ":") in d["address"].lower()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--find", metavar="TEXT", help="part of the name or the address to look for")
    ap.add_argument("--timeout", type=int, default=8, metavar="N",
                    help="inquiry length in units of 1.28 s, 1..48 (default 8 = about 10 s)")
    ap.add_argument("--repeat", type=int, default=1, metavar="N", help="number of scans (default 1)")
    ap.add_argument("--interval", type=float, default=0.0, metavar="S",
                    help="seconds between the start of two scans (default 0 = back to back)")
    ap.add_argument("--no-inquiry", action="store_true",
                    help="do not issue an inquiry: list only what Windows already knows (cache)")
    args = ap.parse_args()
    if sys.platform != "win32":
        print("bt_inquiry.py needs Windows (Win32 Bluetooth API)", file=sys.stderr)
        return 2
    if not 1 <= args.timeout <= 48:
        ap.error("--timeout must be 1..48")

    hit = False
    for i in range(args.repeat):
        t0 = time.monotonic()
        try:
            devices = scan(args.timeout, not args.no_inquiry)
        except OSError as e:
            print(f"error: {e}", file=sys.stderr)
            return 2
        took = time.monotonic() - t0
        print(f"[scan {i + 1}/{args.repeat}] {time.strftime('%H:%M:%S')} "
              f"{len(devices)} device(s), took {took:.1f} s")
        for d in devices:
            mark = "  <== match" if args.find and matches(d, args.find) else ""
            print(f"  {d['address']}  CoD 0x{d['cod']:06X} [{describe_cod(d['cod'])}]  "
                  f"{d['name'] or '(no name)'!r}  flags: {flags_of(d)}  last seen {d['last_seen']}{mark}")
        if args.find:
            these = [d for d in devices if matches(d, args.find)]
            hit = hit or bool(these)
            print(f"  -> {'FOUND' if these else 'NOT FOUND'}: {args.find!r}")
        if i + 1 < args.repeat and args.interval > took:
            time.sleep(args.interval - took)
    if args.find:
        return 0 if hit else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
