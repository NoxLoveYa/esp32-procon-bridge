"""Shared helpers of the golden-vector generators (see README.md).

Run a generator with `python -I tools/golden/gen_protocol.py [--check]` from `app/`. Isolated mode puts
neither the script directory nor the current directory on sys.path, so every generator starts with:

    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import golden_common as gc

Importing this module adds `<repo>/pc` to sys.path. It only imports the real `pc/` modules and never
edits them.
"""
from __future__ import annotations

import argparse
import difflib
import json
import struct
import sys
from pathlib import Path

sys.dont_write_bytecode = True   # never leave __pycache__ next to pc/ or the generators

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]           # app/tools/golden -> repo root
PC = REPO / "pc"
CRATES = REPO / "app" / "crates"

if str(PC) not in sys.path:
    sys.path.insert(0, str(PC))


def bits(x: float) -> int:
    """IEEE-754 double -> u64 bit pattern (stored as a JSON integer)."""
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def hexs(b: bytes) -> str:
    return bytes(b).hex()


def dumps(data: dict) -> str:
    """Stable JSON: one top-level key per line, one list item per line, LF endings."""
    def compact(v) -> str:
        return json.dumps(v, separators=(",", ":"), ensure_ascii=True)

    lines = []
    for key, value in data.items():
        if isinstance(value, list):
            body = ",\n".join("  " + compact(item) for item in value)
            lines.append(" %s:[\n%s\n ]" % (compact(key), body) if value else " %s:[]" % compact(key))
        else:
            lines.append(" %s:%s" % (compact(key), compact(value)))
    return "{\n" + ",\n".join(lines) + "\n}\n"


def run(name: str, path: Path, data: dict) -> int:
    """Write `path` from `data`, or with --check compare against the committed file.

    Returns the process exit code. Prints "<name> up to date" when the file matches.
    """
    parser = argparse.ArgumentParser(description="Generate %s from the Python reference in pc/." % name)
    parser.add_argument("--check", action="store_true",
                        help="do not write; exit 1 with a diff summary when the committed file differs")
    args = parser.parse_args()

    text = dumps(data)
    new = text.encode("utf-8")
    old = path.read_bytes() if path.exists() else None

    if old == new:
        print("%s up to date" % name)
        return 0
    if args.check:
        if old is None:
            print("%s is missing: run python -I tools/golden/%s" % (name, Path(sys.argv[0]).name))
            return 1
        diff = list(difflib.unified_diff(
            old.decode("utf-8").splitlines(), text.splitlines(),
            "committed/" + name, "generated/" + name, lineterm="", n=0))
        print("%s differs from the Python reference (%d diff lines); regenerate with "
              "python -I tools/golden/%s and commit the result" % (name, len(diff), Path(sys.argv[0]).name))
        for line in diff[:40]:
            print(line[:200])
        if len(diff) > 40:
            print("... %d more diff lines" % (len(diff) - 40))
        return 1
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(new)
    print("wrote %s (%d bytes)" % (path.relative_to(REPO), len(new)))
    return 0


def main(name: str, path: Path, build) -> None:
    sys.exit(run(name, path, build()))


if __name__ == "__main__":
    print("golden_common is a library: run gen_protocol.py, gen_convert.py or gen_stats.py", file=sys.stderr)
    sys.exit(2)
