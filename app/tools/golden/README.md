# Golden vectors

Generators that run the real Python reference in `pc/` and write JSON test vectors next to the Rust crates.
The Rust tests replay them, so the Rust port and Python cannot drift apart unnoticed.
See `docs/APP-DESIGN.md` section 5.3.

| Generator | Writes | Checked by |
|---|---|---|
| `gen_protocol.py` | `crates/procon-protocol/tests/golden/protocol.json` | `cargo test -p procon-protocol --test golden` |
| `gen_convert.py` (WP2) | `crates/bridge-core/tests/golden/{convert,imu,rumble}.json` | `cargo test -p bridge-core` |
| `gen_stats.py` (WP2) | `crates/bridge-core/tests/golden/stats.json` | `cargo test -p bridge-core` |

## Run

From `app/`:

```powershell
python -I tools/golden/gen_protocol.py            # (re)write the JSON
python -I tools/golden/gen_protocol.py --check    # write nothing; exit 1 and a diff summary on drift
```

`--check` prints `protocol.json up to date` and exits 0 when the committed file equals what Python
produces now. The `golden-drift` CI job runs the generators and then `git diff --exit-code -- app/crates`.

Use `python -I` (isolated mode). It ignores `PYTHON*` variables and the current directory, so the run does
not depend on the machine. Isolated mode also leaves the script directory off `sys.path`, which is why each
generator begins with two lines that add its own folder before `import golden_common`.
The generators need only the standard library. They import the `pc/` modules and never edit them.

## Rules

- Floats that feed a computation (times, constants) are stored as IEEE-754 bit patterns (u64 JSON integers)
  and read with `f64::from_bits`. Byte strings are lower-case hex.
- All randomness comes from `random.Random(seed)` using only `randrange`, so the output is the same on every
  Python 3 version and platform.
- Files are written with LF endings and a stable layout (one top-level key per line, one list item per line),
  so a regenerated file diffs cleanly.
- `protocol.json` replays the decoder with a controlled clock: the generator swaps `protocol.time` for a
  fake whose `perf_counter()` returns the step time, so the 50 ms stale-frame rule is deterministic.
- When Python behaviour changes on purpose, regenerate, review the diff, and commit the JSON in the same PR
  as the Rust change.

`golden_common.py` holds the shared helpers (`bits`, `hexs`, the stable writer and the `--check` logic).
New generators call `gc.main("<file>.json", <path>, build)`.
