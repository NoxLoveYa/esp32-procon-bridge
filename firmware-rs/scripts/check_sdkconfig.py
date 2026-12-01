"""Check that the Rust firmware's sdkconfig files match the C firmware's (docs/V2-DESIGN.md F07).

Bluedroid, NVS and the bootloader must behave as in the C build, so every key of
firmware/sdkconfig.defaults and firmware/sdkconfig.debug must have the same value in
firmware-rs/sdkconfig.defaults and firmware-rs/sdkconfig.debug, except the differences listed below, each
with its reason. Anything else that differs, goes missing or is new fails the check.

Usage: python -I firmware-rs/scripts/check_sdkconfig.py   (from the repository root)

With `--generated RUST_SDKCONFIG --c-generated C_SDKCONFIG` it also compares the two FULL sdkconfig files the builds
generated (the IDF resolves every Kconfig default there, so this catches what the defaults files cannot: the compiler
optimisation, a changed IDF default, a key one side sets and the other does not). The Rust one is
`<esp-idf-sys out dir>/sdkconfig` (images.sh and the CI job find the directory from cargo), the C one is
`firmware/sdkconfig.esp32dev` (`firmware/sdkconfig.esp32debug` for the debug builds). Every difference must be listed
in GENERATED_ALLOWED with its reason.
Remove this script when the C firmware is deleted (WP14): the Rust files are then the only ones.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# key -> why the Rust value differs (or why the key is absent in the Rust file)
ALLOWED_DEFAULTS = {
    "CONFIG_ESP_MAIN_TASK_STACK_SIZE": "the Rust main thread runs the boot sequence (8192, C: 4096)",
    "CONFIG_BT_BTC_TASK_STACK_SIZE": "Rust formatting on the BTC task needs more stack (6144, C: 4096)",
    "CONFIG_PARTITION_TABLE_CUSTOM": "the table is produced from boards/<id>/partitions.csv at staging",
    "CONFIG_PARTITION_TABLE_CUSTOM_FILENAME": "same: no table in the sdkconfig",
}
# The debug layer: the trace runs on the BTC task, so both builds add 2048 to their normal stack.
ALLOWED_DEBUG = {
    "CONFIG_BT_BTC_TASK_STACK_SIZE": "C 4096 + 2048 = 6144; Rust 6144 + 2048 = 8192 (the Rust normal build is already at 6144)",
}
# keys the Rust file adds
EXTRA_DEFAULTS = {
    "CONFIG_PTHREAD_TASK_STACK_SIZE_DEFAULT": "std threads",
    "CONFIG_ESP_TIMER_TASK_STACK_SIZE": "IDF default, listed so it is not lowered by accident",
}
# Full generated sdkconfig files: key -> why it differs between the C and the Rust build. A key that is on one side only
# counts as a difference too (an absent key reads as "not set").
GENERATED_ALLOWED = {
    "CONFIG_BT_BTC_TASK_STACK_SIZE": "Rust formatting on the BTC task needs more stack (6144, debug 8192; C 4096, debug 6144)",
    "CONFIG_BTC_TASK_STACK_SIZE": "the legacy alias of the key above",
    "CONFIG_ESP_MAIN_TASK_STACK_SIZE": "the Rust main thread runs the boot sequence (8192, C: 4096)",
    "CONFIG_MAIN_TASK_STACK_SIZE": "the legacy alias of the key above",
    "CONFIG_PTHREAD_TASK_STACK_SIZE_DEFAULT": "std threads (4096, C: 3072; every Rust task sets its own size)",
    "CONFIG_ESP32_PTHREAD_TASK_STACK_SIZE_DEFAULT": "the legacy alias of the key above",
    "CONFIG_PARTITION_TABLE_CUSTOM": "the table is produced from boards/<id>/partitions.csv at staging",
    "CONFIG_PARTITION_TABLE_FILENAME": "same: esp-idf-sys builds with the single-app table, the app reads the real one from flash",
    "CONFIG_PARTITION_TABLE_SINGLE_APP": "same",
    "CONFIG_PROCON_DEBUG_LOG": "the shim Kconfig symbol of the Rust build (components/procon_bt_shim/Kconfig)",
}
# Keys that must have exactly this value in the Rust sdkconfig: the ones the parity argument stands on.
GENERATED_REQUIRED = {
    "CONFIG_COMPILER_OPTIMIZATION_DEBUG": "y",  # the IDF at -Og, as the C firmware ([profile.release.package.esp-idf-sys])
    "CONFIG_BT_CLASSIC_ENABLED": "y",
    "CONFIG_BT_BLE_ENABLED": "n",
}

EXTRA_DEBUG = {
    "CONFIG_PROCON_DEBUG_LOG": "compiles the shim's esp_log hook in (components/procon_bt_shim/Kconfig)",
}


def parse(path: Path) -> dict[str, str]:
    """`KEY=VALUE` lines of a sdkconfig defaults file. A key twice is an error (the later one would win silently)."""
    keys: dict[str, str] = {}
    for number, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        key, sep, value = line.partition("=")
        if not sep:
            raise ValueError(f"{path}:{number}: not KEY=VALUE: {raw!r}")
        if key in keys:
            raise ValueError(f"{path}:{number}: {key} is set twice")
        keys[key] = value
    return keys


def compare(c: dict[str, str], rust: dict[str, str], allowed: dict[str, str], extra: dict[str, str]) -> list[str]:
    """The problems between the C and the Rust file, one sentence each."""
    problems = []
    for key, value in c.items():
        if key in allowed:
            continue
        if key not in rust:
            problems.append(f"{key}={value} is in the C file but not in the Rust file")
        elif rust[key] != value:
            problems.append(f"{key}: C has {value}, Rust has {rust[key]}")
    for key in rust:
        if key not in c and key not in extra:
            problems.append(f"{key}={rust[key]} is only in the Rust file (add it to EXTRA_* with a reason)")
    return problems


def parse_generated(path: Path) -> dict[str, str]:
    """`CONFIG_X=value` and `# CONFIG_X is not set` (as `n`) lines of a full generated sdkconfig."""
    keys: dict[str, str] = {}
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        match = re.fullmatch(r"(CONFIG_[A-Za-z0-9_]+)=(.*)", line) or re.fullmatch(r"# (CONFIG_[A-Za-z0-9_]+) is not set", line)
        if match:
            keys[match.group(1)] = match.group(2) if "=" in line else "n"
    return keys


def compare_generated(c: dict[str, str], rust: dict[str, str]) -> list[str]:
    """The problems between the two full generated files, one sentence each."""
    problems = []
    for key in sorted(set(c) | set(rust)):
        c_value, rust_value = c.get(key), rust.get(key)
        # An absent key and `n` / empty mean the same ("not set"): the debug symbol exists on one side only.
        if (c_value or "n") == (rust_value or "n") or key in GENERATED_ALLOWED:
            continue
        problems.append(f"{key}: C has {c_value!r}, Rust has {rust_value!r} (add it to GENERATED_ALLOWED with a reason, or fix the Rust build)")
    for key, want in GENERATED_REQUIRED.items():
        if rust.get(key) != want:
            problems.append(f"{key} must be {want} in the Rust build, it is {rust.get(key)!r}")
    return problems


def check_generated(rust_file: Path, c_file: Path) -> int:
    try:
        c, rust = parse_generated(c_file), parse_generated(rust_file)
    except OSError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    problems = compare_generated(c, rust)
    for problem in problems:
        print(f"error: generated sdkconfig: {problem}", file=sys.stderr)
    differing = sum(1 for k in set(c) | set(rust) if (c.get(k) or "n") != (rust.get(k) or "n"))
    print(
        f"generated sdkconfig: {len(rust)} Rust keys, {len(c)} C keys, {differing} differences "
        f"({len(GENERATED_ALLOWED)} allowed), {len(GENERATED_REQUIRED)} required values"
    )
    return 1 if problems else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--generated", type=Path, help="the Rust build's generated sdkconfig (esp-idf-sys out dir)")
    parser.add_argument("--c-generated", type=Path, help="the C build's generated sdkconfig (firmware/sdkconfig.esp32dev)")
    args = parser.parse_args()
    if (args.generated is None) != (args.c_generated is None):
        parser.error("--generated and --c-generated go together")
    pairs = [
        ("sdkconfig.defaults", ALLOWED_DEFAULTS, EXTRA_DEFAULTS),
        ("sdkconfig.debug", ALLOWED_DEBUG, EXTRA_DEBUG),
    ]
    failed = False
    for name, allowed, extra in pairs:
        c_file, rust_file = ROOT / "firmware" / name, ROOT / "firmware-rs" / name
        try:
            c, rust = parse(c_file), parse(rust_file)
        except (OSError, ValueError) as e:
            print(f"error: {e}", file=sys.stderr)
            return 1
        problems = compare(c, rust, allowed, extra)
        for problem in problems:
            print(f"error: {name}: {problem}", file=sys.stderr)
        failed |= bool(problems)
        same = sum(1 for k, v in c.items() if k not in allowed and rust.get(k) == v)
        print(f"{name}: {same} keys equal to the C firmware, {len(allowed)} allowed differences, {len(extra)} Rust additions")
    if args.generated is not None:
        failed |= check_generated(args.generated, args.c_generated) != 0
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
