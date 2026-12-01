#!/usr/bin/env bash
# Produce the three flash images of a board from a firmware build, check them, and write build.json
# (docs/V2-DESIGN.md 3.5.6, 5.4). Used by CI (job firmware-rs-build), WSL and Git Bash.
#
#   firmware-rs/scripts/images.sh [--board esp32-devkit] [--target-dir DIR] [--out DIR] [--variant NAME] \
#                                 [-- <cargo build arguments of the build, e.g. --locked --features debug-log>]
#
# Needs: espflash 4.7.0 and cargo (the esp environment) on PATH, python3 (3.11+, tomllib), sha256sum, grep.
# Run it from anywhere, after the build.
#
# Inputs:  <target-dir>/xtensa-esp32-espidf/release/procon-firmware (the ELF) and the bootloader of the
#          esp-idf-sys build that produced it: its directory is read from `cargo build --message-format=json`
#          (run again with the arguments after `--`, which must be those of the build; it must be up to date),
#          and the script fails when cargo names none or more than one.
#          (default target dir: $CARGO_TARGET_DIR, else firmware-rs/target)
# Outputs: <out>/bootloader.bin  <out>/partitions.bin  <out>/firmware.bin  <out>/build.json
#          (default out: firmware-rs/out/<board>)
# Checks (each failure exits 1):
#   - partitions.bin is built from boards/<board>/partitions.csv; for esp32-devkit its sha256 must equal the
#     C firmware's (frozen below)
#   - firmware.bin header bytes 2..3 (flash mode, size and frequency) equal the board file's, and for
#     esp32-devkit the C firmware's (02 20)
#   - firmware.bin fits the app partition (limit read from the board's partitions.csv); a warning above the
#     budget (1,100,000 bytes)
#   - bootloader.bin fits before the partition table and names IDF v5.5.3

# The chip, flash settings and version are set by the eval below; the frozen values are read indirectly.
# shellcheck disable=SC2154,SC2034
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fw="$(cd "$here/.." && pwd)"
repo="$(cd "$fw/.." && pwd)"

board="esp32-devkit"
target_dir="${CARGO_TARGET_DIR:-$fw/target}"
out=""
variant=""
cargo_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --board) board="$2"; shift 2 ;;
    --target-dir) target_dir="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --variant) variant="$2"; shift 2 ;;
    --) shift; cargo_args=("$@"); break ;;
    -h|--help) sed -n '2,25p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "error: unknown argument $1 (see --help)" >&2; exit 2 ;;
  esac
done
out="${out:-$fw/out/$board}"

# The IDF the images must come from (design D1) and the budget of 3.10.
IDF_VERSION="v5.5.3"
APP_BUDGET=1100000
# Frozen reference of the C build (the staged manifest's partitions.bin, design 3.5.6) and its header bytes.
FROZEN_PARTITIONS_SHA_esp32_devkit="a11982a2601a607baadac94c0f21fdb7fdbf910249ed5ba58af40be62c2ee98a"
C_HEADER_esp32_devkit="0220"

fail() { echo "error: $*" >&2; exit 1; }

py="python3"
command -v "$py" >/dev/null 2>&1 || py="python"
command -v "$py" >/dev/null 2>&1 || fail "python3 not found"
command -v espflash >/dev/null 2>&1 || fail "espflash not found (cargo install espflash --version 4.7.0 --locked)"

board_dir="$repo/boards/$board"
[ -f "$board_dir/board.toml" ] || fail "no board file $board_dir/board.toml"

# board.toml and Cargo.toml -> shell variables (chip, flash settings, version).
eval "$("$py" -I - "$board_dir/board.toml" "$fw/Cargo.toml" <<'PY'
import sys, tomllib
board = tomllib.load(open(sys.argv[1], "rb"))
pkg = tomllib.load(open(sys.argv[2], "rb"))["package"]
flash = board["flash"]
print(f"chip={board['chip']['family']!r}")
print(f"flash_mode={flash['mode'].lower()!r}")
print(f"flash_freq={flash['freq'].lower()!r}")
print(f"flash_size={flash['min_size'].lower()!r}")
print(f"csv={flash['partitions']!r}")
print(f"app_partition={flash['app_partition']!r}")
print(f"boot_offset={flash['bootloader_offset']}")
print(f"table_offset={flash['partition_table_offset']}")
print(f"version={pkg['version']!r}")
PY
)"

elf="$target_dir/xtensa-esp32-espidf/release/procon-firmware"
[ -f "$elf" ] || fail "no firmware ELF at $elf (cargo build --release, see firmware-rs/README.md)"

mkdir -p "$out"
rm -f "$out/bootloader.bin" "$out/partitions.bin" "$out/firmware.bin" "$out/build.json"

# --- 1. app image -----------------------------------------------------------------------------------------
espflash save-image --chip "$chip" --flash-size "$flash_size" --flash-mode "$flash_mode" \
  --flash-freq "$flash_freq" "$elf" "$out/firmware.bin" >/dev/null
[ -s "$out/firmware.bin" ] || fail "espflash save-image wrote no firmware.bin"

# --- 2. partition table -----------------------------------------------------------------------------------
espflash partition-table "$board_dir/$csv" --to-binary -o "$out/partitions.bin" >/dev/null
[ -s "$out/partitions.bin" ] || fail "espflash partition-table wrote no partitions.bin"

# --- 3. bootloader (the one esp-idf-sys built) ------------------------------------------------------------
#
# A target directory can hold several esp-idf-sys build directories (a restored CI cache, an older opt-level or
# a changed dependency each leave one behind), so a glob would ship a stale bootloader. Cargo itself says which
# one this build uses: the `out_dir` of the `build-script-executed` message of esp-idf-sys. A build that is up to
# date prints it without compiling; one that is not would rebuild, which is refused below.
command -v cargo >/dev/null 2>&1 || fail "cargo not found (load the esp environment: . ~/export-esp.sh)"
if [ "$variant" = "debug-log" ] && [ ${#cargo_args[@]} -eq 0 ]; then
  fail "--variant debug-log needs the arguments of that build after --, e.g. -- --features debug-log --config .cargo/debug-log.toml"
fi
elf_sum="$(sha256sum "$elf" | cut -d' ' -f1)"
cargo_log="$(mktemp)"
trap 'rm -f "$cargo_log"' EXIT
cargo_json="$(cd "$fw" && CARGO_TARGET_DIR="$target_dir" cargo build --release --message-format=json \
  ${cargo_args[@]+"${cargo_args[@]}"} 2>"$cargo_log")" || { cat "$cargo_log" >&2; fail "cargo build failed"; }
[ "$(sha256sum "$elf" | cut -d' ' -f1)" = "$elf_sum" ] \
  || fail "cargo rebuilt the firmware: build first with the same arguments, then run this script"
idf_out="$(printf '%s\n' "$cargo_json" | "$py" -I "$here/idf_out_dir.py")" \
  || fail "cannot tell which esp-idf-sys build directory belongs to this build"
if command -v cygpath >/dev/null 2>&1; then idf_out="$(cygpath -u "$idf_out")"; fi
boot_src="$idf_out/build/bootloader/bootloader.bin"
[ -f "$boot_src" ] || fail "no bootloader.bin at $boot_src"
echo "bootloader from $idf_out"
cp "$boot_src" "$out/bootloader.bin"

# --- checks -----------------------------------------------------------------------------------------------
size_of() { wc -c < "$1" | tr -d ' '; }
app_size="$(size_of "$out/firmware.bin")"
boot_size="$(size_of "$out/bootloader.bin")"
table_size="$(size_of "$out/partitions.bin")"

# App partition limit from the board's partitions.csv (4th column is the size, 3rd offset).
app_limit="$("$py" -I - "$board_dir/$csv" "$app_partition" <<'PY'
import sys
for line in open(sys.argv[1], encoding="utf-8"):
    cols = [c.strip() for c in line.split("#")[0].split(",")]
    if len(cols) >= 5 and cols[0] == sys.argv[2]:
        print(int(cols[4], 0))
        break
else:
    sys.exit(f"no partition {sys.argv[2]!r} in {sys.argv[1]}")
PY
)"
boot_limit=$((table_offset - boot_offset))

key="${board//-/_}"

sha="$(sha256sum "$out/partitions.bin" | cut -d' ' -f1)"
echo "partitions.bin sha256 $sha"
frozen_var="FROZEN_PARTITIONS_SHA_$key"
if [ -n "${!frozen_var:-}" ]; then
  [ "$sha" = "${!frozen_var}" ] || fail "partitions.bin sha256 $sha differs from the C build's ${!frozen_var}"
else
  echo "note: no frozen partitions.bin hash for board $board"
fi

# Header bytes 2..3: flash mode, then flash size (high nibble) and frequency (low nibble).
header="$(od -An -tx1 -j2 -N2 "$out/firmware.bin" | tr -d ' \n')"
mode_code="$("$py" -I -c "print({'qio':0,'qout':1,'dio':2,'dout':3}['$flash_mode'])")"
size_code="$("$py" -I -c "print({'1mb':0,'2mb':1,'4mb':2,'8mb':3,'16mb':4}['$flash_size'])")"
freq_code="$("$py" -I -c "print({'40mhz':0,'26mhz':1,'20mhz':2,'80mhz':15}['$flash_freq'])")"
want="$(printf '%02x%x%x' "$mode_code" "$size_code" "$freq_code")"
[ "$header" = "$want" ] || fail "firmware.bin header bytes 2..3 are $header, the board file asks for $want"
c_header_var="C_HEADER_$key"
if [ -n "${!c_header_var:-}" ]; then
  [ "$header" = "${!c_header_var}" ] || fail "firmware.bin header bytes 2..3 are $header, the C build has ${!c_header_var}"
  echo "header 02-03 equal to C ($header)"
else
  echo "header 02-03 $header (as the board file asks; no C build of this board to compare)"
fi

echo "firmware.bin $app_size bytes (limit $app_limit, budget $APP_BUDGET)"
[ "$app_size" -le "$app_limit" ] || fail "firmware.bin is $app_size bytes, the $app_partition partition holds $app_limit"
if [ "$app_size" -gt "$APP_BUDGET" ]; then
  echo "warning: firmware.bin is above the $APP_BUDGET byte budget (design 3.10)" >&2
  [ -z "${GITHUB_ACTIONS:-}" ] || echo "::warning::firmware.bin $app_size bytes is above the $APP_BUDGET byte budget"
fi
echo "bootloader.bin $boot_size bytes (limit $boot_limit)"
[ "$boot_size" -le "$boot_limit" ] || fail "bootloader.bin is $boot_size bytes, only $boot_limit fit before the partition table"
grep -aq "$IDF_VERSION" "$out/bootloader.bin" || fail "bootloader.bin does not name ESP-IDF $IDF_VERSION"
echo "bootloader.bin names ESP-IDF $IDF_VERSION"

# --- build.json (read by the `stage` example of firmware-flash: BuildInfo in stage.rs) --------------------
git_sha="${PROCON_GIT:-}"
[ -n "$git_sha" ] || git_sha="$(git -C "$repo" rev-parse --short HEAD 2>/dev/null || echo unknown)"
"$py" -I - "$out/build.json" "$board" "$version" "$git_sha" "$variant" "$app_size" "$boot_size" "$table_size" <<'PY'
import json, sys
path, board, version, git, variant, app, boot, table = sys.argv[1:]
doc = {
    "board": board,
    "version": version,
    "git": git,
    "impl": "rust",
    "protocol": 2,
    # The debug-log build is an artifact of its own and never bundled in the app.
    "debug": variant == "debug-log",
    "sizes": {
        "bootloader.bin": int(boot),
        "partitions.bin": int(table),
        "firmware.bin": int(app),
    },
}
with open(path, "w", encoding="utf-8", newline="\n") as f:
    json.dump(doc, f, indent=2)
    f.write("\n")
PY
echo "wrote $out: bootloader.bin partitions.bin firmware.bin build.json"