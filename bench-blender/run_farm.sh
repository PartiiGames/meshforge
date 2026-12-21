#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender comparison benchmark, farm side. Meant to run INSIDE a `k2 compute run`
# job on a Linux x86_64 node. It:
#   1. downloads the official Blender 5.0.1 Linux x64 tarball into a cache dir,
#   2. verifies its sha256 against Blender's published .sha256 file (and a pin),
#   3. extracts it (once per cache),
#   4. runs every non-planned case -> bench-results/<node>/<date>/blender.json,
#      machine.json, and meshforge.json if target/release/meshforge-bench exists.
#
# Blender is GPL and is only downloaded and run as an external program. Nothing
# from it is committed to this repository.
#
# Usage: bench-blender/run_farm.sh [options]
#   --fetch-only    download + verify + extract, then exit (no benchmark)
#   --dry-run       print what would be downloaded/verified and exit
#   plus the common options below.
# Env:
#   BLENDER_CACHE, else K2_JOB_CACHE (k2 compute run --cache NAME), else
#   K2_CACHE_DIR, else ./.cache    where the tarball and extracted Blender live
#   BLENDER_BASE_URLS              space-separated release roots, tried in order
#                                  (default: download.blender.org, then mirrors)
#   BLENDER_PINNED_SHA256          expected sha256 of the tarball; "" disables the pin
#   MESHFORGE_BENCH                  path to the meshforge-bench binary
#   MESHFORGE_BENCH_REFS           converged bake references dir (refs/fetch.sh fills it with
#                                  the hosted ones the selected rows need; default
#                                  <repo>/.cache/bench-refs); BENCH_FETCH_REFS=0 skips the fetch

set -euo pipefail
# shellcheck source=bench_lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/bench_lib.sh"

BLENDER_VERSION="${BLENDER_VERSION:-5.0.1}"
BLENDER_SERIES="Blender${BLENDER_VERSION%.*}"                 # Blender5.0
BLENDER_TARBALL="blender-${BLENDER_VERSION}-linux-x64.tar.xz"
BLENDER_SHAFILE="blender-${BLENDER_VERSION}.sha256"
# Value from the official blender-5.0.1.sha256 (same file on every mirror checked,
# 2026-11-27). Used as a second check, and as the only check if no .sha256 can be fetched.
DEFAULT_PIN="8019580ee1b7262e505f4196a00237ccf743c88d205b38d34201510676e60b09"
if [[ "$BLENDER_VERSION" == "5.0.1" ]]; then
  BLENDER_PINNED_SHA256="${BLENDER_PINNED_SHA256-$DEFAULT_PIN}"
else
  BLENDER_PINNED_SHA256="${BLENDER_PINNED_SHA256-}"
fi
OFFICIAL_URL="https://download.blender.org/release"
BLENDER_BASE_URLS="${BLENDER_BASE_URLS:-$OFFICIAL_URL https://mirror.clarkson.edu/blender/release https://ftp.nluug.nl/pub/graphics/blender/release}"
CACHE_DIR="${BLENDER_CACHE:-${K2_JOB_CACHE:-${K2_CACHE_DIR:-./.cache}}}"
DEFAULT_THREADS="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)"

usage() {
  header_help "${BASH_SOURCE[0]}"
  bench_usage
}

FETCH_ONLY=0; DRY_RUN=0
parse_bench_args "$@"
for a in "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"; do
  case "$a" in
    --fetch-only) FETCH_ONLY=1 ;;
    --dry-run) DRY_RUN=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; die "unknown option: $a" ;;
  esac
done

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'
  else shasum -a 256 "$1" | awk '{print $1}'; fi
}

# fetch URL DEST : curl with retries; fails on HTTP errors.
fetch() {
  curl -fL --retry 3 --retry-delay 5 --connect-timeout 20 -sS -A "meshforge-bench/1 (curl)" -o "$2" "$1"
}

# Prints the expected sha256 for $BLENDER_TARBALL from the first .sha256 file we
# can fetch, or nothing. Logs which source was used.
expected_sha_from_file() {
  local base tmp line
  tmp="$(mktemp)"
  for base in $BLENDER_BASE_URLS; do
    if fetch "$base/$BLENDER_SERIES/$BLENDER_SHAFILE" "$tmp" 2>/dev/null; then
      line="$(grep -E "^[0-9a-f]{64}[[:space:]]+\*?${BLENDER_TARBALL//./\\.}\$" "$tmp" || true)"
      if [[ -n "$line" ]]; then
        [[ "$base" == "$OFFICIAL_URL" ]] || log "note: sha256 file came from mirror $base (official site unreachable)"
        log "sha256 file: $base/$BLENDER_SERIES/$BLENDER_SHAFILE"
        rm -f "$tmp"
        printf '%s\n' "${line%%[[:space:]]*}"
        return 0
      fi
      log "no valid line for $BLENDER_TARBALL in $base/.../$BLENDER_SHAFILE (HTML challenge page?)"
    fi
  done
  rm -f "$tmp"
  return 0
}

ensure_blender() {
  local dir="$CACHE_DIR/blender-${BLENDER_VERSION}-linux-x64"
  local bin="$dir/blender"
  local marker="$dir/.meshforge-verified"

  if ((DRY_RUN)); then
    log "dry run: cache=$CACHE_DIR"
    local base; for base in $BLENDER_BASE_URLS; do
      log "dry run: would try $base/$BLENDER_SERIES/$BLENDER_TARBALL (+ $BLENDER_SHAFILE)"
    done
    log "dry run: pinned sha256=${BLENDER_PINNED_SHA256:-<none>}"
    [[ -f "$marker" ]] && log "dry run: already verified+extracted at $dir"
    return 0
  fi

  if [[ -x "$bin" && -f "$marker" ]]; then
    log "using cached Blender at $dir ($(cat "$marker"))"
    BLENDER_BIN="$bin"; return 0
  fi

  mkdir -p "$CACHE_DIR"
  local tarball="$CACHE_DIR/$BLENDER_TARBALL"
  local expected; expected="$(expected_sha_from_file)"
  if [[ -n "$expected" && -n "$BLENDER_PINNED_SHA256" && "$expected" != "$BLENDER_PINNED_SHA256" ]]; then
    die "published sha256 ($expected) differs from pinned sha256 ($BLENDER_PINNED_SHA256); refusing"
  fi
  [[ -n "$expected" ]] || expected="$BLENDER_PINNED_SHA256"
  [[ -n "$expected" ]] || die "no sha256 available (could not fetch $BLENDER_SHAFILE and no pin set)"

  if [[ -f "$tarball" && "$(sha256_of "$tarball")" == "$expected" ]]; then
    log "cached tarball verified: $tarball"
  else
    local base ok=0
    for base in $BLENDER_BASE_URLS; do
      log "downloading $base/$BLENDER_SERIES/$BLENDER_TARBALL"
      if fetch "$base/$BLENDER_SERIES/$BLENDER_TARBALL" "$tarball.part"; then
        local got; got="$(sha256_of "$tarball.part")"
        if [[ "$got" == "$expected" ]]; then
          mv "$tarball.part" "$tarball"; ok=1; log "sha256 OK ($got)"; break
        fi
        log "sha256 MISMATCH from $base: got $got, want $expected"
      fi
      rm -f "$tarball.part"
    done
    ((ok)) || die "could not download a tarball matching sha256 $expected"
  fi

  log "extracting to $dir"
  rm -rf "$dir" "$dir.tmp"
  mkdir -p "$dir.tmp"
  tar -xJf "$tarball" -C "$dir.tmp"
  # The tarball holds one top-level directory; move its contents up.
  local top; top="$(find "$dir.tmp" -mindepth 1 -maxdepth 1 -type d | head -1)"
  [[ -n "$top" && -e "$top/blender" ]] || die "unexpected tarball layout (no */blender)"
  mv "$top" "$dir"
  rmdir "$dir.tmp"
  printf 'sha256=%s\n' "$expected" >"$marker"
  BLENDER_BIN="$bin"
}

BLENDER_BIN=""
ensure_blender
((DRY_RUN)) && exit 0
[[ -n "$BLENDER_OVERRIDE" ]] && BLENDER_BIN="$BLENDER_OVERRIDE"

if ! "$BLENDER_BIN" --version >/dev/null 2>&1; then
  log "Blender does not start. Missing shared libraries?"
  ldd "$BLENDER_BIN" 2>/dev/null | grep 'not found' >&2 || true
  die "cannot run $BLENDER_BIN"
fi
log "Blender ready: $BLENDER_BIN"
((FETCH_ONLY)) && exit 0

run_suite "$BLENDER_BIN"
