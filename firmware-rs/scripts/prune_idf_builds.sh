#!/usr/bin/env bash
# Delete the esp-idf-sys build directories of a target directory that the current build does not use, so the CI
# cache stores one IDF build (about 250 MB) and not one per Cargo.lock, opt-level or feature change it has seen.
#
#   firmware-rs/scripts/prune_idf_builds.sh <target-dir> [-- <cargo build arguments of the build>]
#
# Which build is current is what `cargo build --release --message-format=json` says (see idf_out_dir.py); the
# build must be up to date, so run it after the build. Only a directory that holds an IDF build (`out/build`) and
# is not the current one is removed: the compiled build script and everything else stay.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fw="$(cd "$here/.." && pwd)"

[ $# -ge 1 ] || { echo "usage: prune_idf_builds.sh <target-dir> [-- <cargo build arguments>]" >&2; exit 2; }
target_dir="$1"; shift
[ "${1:-}" != "--" ] || shift
cargo_args=("$@")

py="python3"
command -v "$py" >/dev/null 2>&1 || py="python"

current="$(cd "$fw" && CARGO_TARGET_DIR="$target_dir" cargo build --release --message-format=json \
  ${cargo_args[@]+"${cargo_args[@]}"} 2>/dev/null | "$py" -I "$here/idf_out_dir.py")"
if command -v cygpath >/dev/null 2>&1; then current="$(cygpath -u "$current")"; fi
# The build directory of the current build: the parent of its `out`.
keep="$(dirname "$current")"
[ -d "$keep/out/build" ] || { echo "error: $keep holds no IDF build" >&2; exit 1; }

removed=0
for dir in "$target_dir"/xtensa-esp32-espidf/release/build/esp-idf-sys*/out/.. \
           "$target_dir"/xtensa-esp32-espidf/release/build/esp-idf-sys*/*/out/..; do
  [ -d "$dir/out/build" ] || continue
  dir="$(cd "$dir" && pwd)"
  [ "$dir" != "$(cd "$keep" && pwd)" ] || continue
  echo "removing stale IDF build $dir"
  rm -rf "$dir"
  removed=$((removed + 1))
done
echo "kept $keep, removed $removed stale esp-idf-sys build director$([ "$removed" = 1 ] && echo y || echo ies)"
