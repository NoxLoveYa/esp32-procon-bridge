"""Builders for synthetic HID reports used by the tests."""
import struct


def dualsense_report(lx=128, ly=128, rx=128, ry=128, l2=0, r2=0, b0=0x08, b1=0, b2=0,
                     gyro=(0, 0, 0), accel=(0, 0, 0), bt=False, ts=0) -> bytes:
    base = 2 if bt else 1
    r = bytearray(78 if bt else 64)
    r[0] = 0x31 if bt else 0x01
    r[base:base + 6] = bytes((lx, ly, rx, ry, l2, r2))
    r[base + 7:base + 10] = bytes((b0, b1, b2))
    struct.pack_into("<3h", r, base + 15, *gyro)
    struct.pack_into("<3h", r, base + 21, *accel)
    struct.pack_into("<I", r, base + 27, ts & 0xFFFFFFFF)   # sensor timestamp, 1/3 us ticks
    return bytes(r)


def ds4_report(lx=128, ly=128, rx=128, ry=128, l2=0, r2=0, b0=0x08, b1=0, b2=0,
               gyro=(0, 0, 0), accel=(0, 0, 0), bt=False, ts=0) -> bytes:
    base = 3 if bt else 1
    r = bytearray(78 if bt else 64)
    r[0] = 0x11 if bt else 0x01
    r[base:base + 4] = bytes((lx, ly, rx, ry))
    r[base + 4:base + 7] = bytes((b0, b1, b2))
    r[base + 7] = l2
    r[base + 8] = r2
    struct.pack_into("<H", r, base + 9, ts & 0xFFFF)        # sensor timestamp, 16/3 us ticks
    struct.pack_into("<3h", r, base + 12, *gyro)
    struct.pack_into("<3h", r, base + 18, *accel)
    return bytes(r)


def calibration_report(report_id=0x05, length=41, gyro_bias=(0, 0, 0),
                       gyro_plus=(8192, 8192, 8192), gyro_minus=(-8192, -8192, -8192),
                       speed=(540, 540), accel=((8192, -8192),) * 3, ds4_bluetooth=False) -> bytes:
    r = bytearray(length)
    r[0] = report_id
    struct.pack_into("<3h", r, 1, *gyro_bias)
    if ds4_bluetooth:
        struct.pack_into("<3h", r, 7, *gyro_plus)
        struct.pack_into("<3h", r, 13, *gyro_minus)
    else:
        for i in range(3):
            struct.pack_into("<2h", r, 7 + 4 * i, gyro_plus[i], gyro_minus[i])
    struct.pack_into("<2h", r, 19, *speed)
    for i in range(3):
        struct.pack_into("<2h", r, 23 + 4 * i, *accel[i])
    return bytes(r)
