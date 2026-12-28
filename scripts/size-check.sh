#!/usr/bin/env bash
# Checks the size of the Linux x86-64 program and that code it never runs is
# not linked into it.
#
#   scripts/size-check.sh             # builds the program with its symbols
#   scripts/size-check.sh --bin PATH  # checks one built that way
#
# Fails if
# - the program contains faer's supernodal Cholesky or the dense gemm kernels
#   it calls (about 3 MB; weights and UV use the simplicial path only,
#   crates/meshforge/src/sparse_chol.rs), or
# - it is larger than MAX_BYTES once stripped, as it ships.
# A build's symbols are read before stripping; a program without them fails.
set -euo pipefail
cd "$(dirname "$0")/.."

# The one place for the limit. Raise it only with a change that is worth the
# bytes, and say so in CHANGELOG.md.
MAX_BYTES=21500000

BIN=
case "${1:-}" in
  "") ;;
  --bin) BIN=${2:?--bin needs a path} ;;
  *) echo "usage: $0 [--bin PATH]" >&2; exit 2 ;;
esac
if [ -z "$BIN" ]; then
  # A folder of its own: the program with symbols must not be taken for the
  # one that ships.
  TD=${CARGO_TARGET_DIR:-target}/size-check
  CARGO_TARGET_DIR=$TD cargo build --release --locked -p meshforge-cli \
    --config 'profile.release.package.meshforge-cli.strip="none"'
  BIN=$TD/release/meshforge
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
nm "$BIN" > "$TMP/symbols" 2>/dev/null || true
bad=0
known=$(grep -c meshforge "$TMP/symbols" || true)
if [ "$known" -lt 1000 ]; then
  echo "size-check: $BIN has $known meshforge symbols: stripped, so nothing can be checked" >&2
  bad=1
fi
dense=$(grep -cE 'supernodal|gemm' "$TMP/symbols" || true)
if [ "$dense" -ne 0 ]; then
  echo "size-check: $dense supernodal or gemm symbols are linked in, for example:" >&2
  grep -m 5 -E 'supernodal|gemm' "$TMP/symbols" >&2
  bad=1
fi
strip -s -o "$TMP/stripped" "$BIN"
bytes=$(wc -c < "$TMP/stripped")
if [ "$bytes" -gt "$MAX_BYTES" ]; then
  echo "size-check: $bytes bytes stripped, over the limit of $MAX_BYTES" >&2
  bad=1
fi
echo "size-check: $bytes bytes stripped (limit $MAX_BYTES), $dense supernodal or gemm symbols, $known meshforge symbols"
exit $bad
