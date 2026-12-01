"""The esp-idf-sys build directory of THIS build, from `cargo build --message-format=json` on stdin.

A target directory can hold several esp-idf-sys build directories (a restored CI cache, an older opt-level or a
changed dependency each leave one behind), so nothing may pick one by glob. Cargo names the one it used in the
`build-script-executed` message of esp-idf-sys (`out_dir`). Prints it; exits 1 when the output names none or more
than one.

    cargo build --release --message-format=json <args> | python -I firmware-rs/scripts/idf_out_dir.py

Used by images.sh (the bootloader), prune_idf_builds.sh and the sdkconfig check of the CI job firmware-rs-build.
"""

from __future__ import annotations

import json
import re
import sys


def idf_out_dirs(lines) -> list[str]:
    """Every distinct `out_dir` of an esp-idf-sys `build-script-executed` message, sorted."""
    found = set()
    for line in lines:
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if not isinstance(msg, dict) or msg.get("reason") != "build-script-executed":
            continue
        pid = msg.get("package_id", "")
        # "registry+https://...#esp-idf-sys@0.39.0" (current cargo) or "esp-idf-sys 0.39.0 (registry+...)" (older)
        name = re.split(r"[@ ]", pid.split("#")[-1] if "#" in pid else pid)[0]
        if name == "esp-idf-sys" and "out_dir" in msg:
            found.add(msg["out_dir"])
    return sorted(found)


def main() -> int:
    found = idf_out_dirs(sys.stdin)
    if len(found) != 1:
        print(
            f"error: expected one esp-idf-sys build directory in the cargo output, found {len(found)}: {found}",
            file=sys.stderr,
        )
        return 1
    print(found[0])
    return 0


if __name__ == "__main__":
    sys.exit(main())
