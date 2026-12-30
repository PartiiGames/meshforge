#!/usr/bin/env bash
# Builds `meshforge` CLI binaries for a GitHub release (draft; nothing is uploaded).
#
#   scripts/release-binaries.sh 0.2.0                      # every target below
#   scripts/release-binaries.sh 0.2.0 x86_64-unknown-linux-gnu aarch64-apple-darwin
#
# Output: dist/release/meshforge-<ver>-<target>.{tar.gz,zip} (binary, README.md,
# LICENSE-MIT, LICENSE-APACHE, NOTICE), dist/release/SHA256SUMS and
# dist/release/targets.txt (one line per target: built / FAILED and why).
#
# The native target builds with plain cargo. Every other target is cross-built
# with cargo-zigbuild (zig as the linker; Linux binaries against glibc 2.17 so
# they run on old distros, Windows through zig's MinGW, macOS through zig's
# libSystem stubs; macOS binaries are ad-hoc signed by zig's linker and not
# notarized). Run on a Linux x86_64 farm node with
#   --needs "rust@1.100.1+target:aarch64-unknown-linux-gnu+target:x86_64-pc-windows-gnu+target:aarch64-apple-darwin+target:x86_64-apple-darwin,zig"
# and Node (for the check of the archives). cargo-zigbuild is installed with
# `cargo install --locked` when missing; one of another version than the pinned
# one, or another zig, ends the script before anything is built.
#
# Panic messages name a dependency's file as /cargo/registry/..., not by its
# place on this machine (scripts/release-env.sh; rustflags of a cargo config
# file do not apply here), and every archive is searched for such places
# (scripts/release-clean.mjs).
#
# Exit status: non-zero if any REQUIRED target (default: the two Linux ones)
# failed, or if an archive holds a path of this machine; other targets that
# failed are reported in targets.txt.
set -uo pipefail
cd "$(dirname "$0")/.."
. scripts/release-env.sh

VER=${1:-}
[ -n "$VER" ] || { echo "usage: $0 <version> [target...]" >&2; exit 2; }
shift
TARGETS=("$@")
[ ${#TARGETS[@]} -gt 0 ] || TARGETS=(
  x86_64-unknown-linux-gnu
  aarch64-unknown-linux-gnu
  x86_64-pc-windows-gnu
  aarch64-apple-darwin
  x86_64-apple-darwin
)
REQUIRED=${REQUIRED:-"x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu"}
TARGET_DIR=${CARGO_TARGET_DIR:-target}
OUT=dist/release
HOST=$(rustc -vV | awk '/^host:/ {print $2}')

# Always the same tools, those of 0.7.1: a later build of the same commit is
# compared byte for byte.
ZIGBUILD=0.25.1
ZIG=0.13.0

# The version of the zig that cargo-zigbuild takes: it looks in this order.
zig_version() {
  if [ -n "${CARGO_ZIGBUILD_ZIG_COMMAND:-}" ]; then
    # shellcheck disable=SC2086
    "$CARGO_ZIGBUILD_ZIG_COMMAND" ${CARGO_ZIGBUILD_ZIG_COMMAND_ARGS:-} version
  else
    "${CARGO_ZIGBUILD_PYTHON_PATH:-python3}" -m ziglang version 2>/dev/null || "${CARGO_ZIGBUILD_ZIG_PATH:-zig}" version
  fi
}

node --version >/dev/null || { echo "node not found: it checks the archives" >&2; exit 2; }
for t in "${TARGETS[@]}"; do
  [ "$t" = "$HOST" ] && [[ "$t" != *-linux-gnu ]] && continue
  have=$(zig_version)
  [ "$have" = "$ZIG" ] || { echo "zig is '${have:-missing}', not $ZIG" >&2; exit 2; }
  command -v cargo-zigbuild >/dev/null || cargo install --locked cargo-zigbuild --version "$ZIGBUILD" >&2 || exit 2
  have=$(cargo-zigbuild --version)
  [ "$have" = "cargo-zigbuild $ZIGBUILD" ] || { echo "cargo-zigbuild is '${have:-missing}', not $ZIGBUILD" >&2; exit 2; }
  break
done
rm -rf "$OUT" && mkdir -p "$OUT"
: > "$OUT/targets.txt"

status=0
for t in "${TARGETS[@]}"; do
  echo "=== $t" >&2
  log="$OUT/build-$t.log"
  if [ "$t" = "$HOST" ] && [[ "$t" != *-linux-gnu ]]; then
    cargo build --release --locked -p meshforge-cli --target "$t" >"$log" 2>&1
  elif [[ "$t" == *-linux-gnu ]]; then
    # glibc 2.17 floor for every Linux binary, native one included.
    cargo zigbuild --release --locked -p meshforge-cli --target "$t.2.17" >"$log" 2>&1
  else
    cargo zigbuild --release --locked -p meshforge-cli --target "$t" >"$log" 2>&1
  fi
  rc=$?
  exe=meshforge; [[ "$t" == *windows* ]] && exe=meshforge.exe
  bin="$TARGET_DIR/$t/release/$exe"
  if [ $rc -ne 0 ] || [ ! -f "$bin" ]; then
    echo "$t FAILED (exit $rc): $(grep -m1 -E '^error' "$log" || tail -1 "$log")" | tee -a "$OUT/targets.txt" >&2
    for r in $REQUIRED; do [ "$r" = "$t" ] && status=1; done
    continue
  fi
  name="meshforge-$VER-$t"
  stage="$OUT/$name"
  mkdir -p "$stage"
  cp "$bin" README.md LICENSE-MIT LICENSE-APACHE NOTICE "$stage/"
  if [[ "$t" == *windows* ]]; then
    (cd "$OUT" && { command -v zip >/dev/null && zip -qr "$name.zip" "$name" || python3 -c "import shutil,sys; shutil.make_archive(sys.argv[1], 'zip', '.', sys.argv[1])" "$name"; })
    art="$name.zip"
  else
    tar -C "$OUT" -czf "$OUT/$name.tar.gz" "$name"
    art="$name.tar.gz"
  fi
  rm -rf "$stage"
  # A file that must not ship does not stay where it could be uploaded.
  if ! node scripts/release-clean.mjs "$OUT/$art" >&2; then
    rm -f "$OUT/$art"
    echo "$t FAILED: $art holds paths of this machine, or could not be checked" | tee -a "$OUT/targets.txt" >&2
    status=1
    continue
  fi
  desc=$(file -b "$bin" 2>/dev/null | cut -c1-90)
  echo "$t built $art ($(wc -c < "$bin" | tr -d ' ') bytes; $desc)" | tee -a "$OUT/targets.txt" >&2
  # Run what this machine can run.
  if [ "$t" = "$HOST" ] || { [ "$HOST" = x86_64-unknown-linux-gnu ] && [ "$t" = x86_64-unknown-linux-gnu ]; }; then
    "$bin" --version >&2 || { echo "$t: the binary does not run" | tee -a "$OUT/targets.txt" >&2; status=1; }
  fi
done

(cd "$OUT" && sha256sum ./*.tar.gz ./*.zip 2>/dev/null | sed 's#  \./#  #' > SHA256SUMS)
echo >&2
cat "$OUT/targets.txt" >&2
cat "$OUT/SHA256SUMS" >&2
exit $status
