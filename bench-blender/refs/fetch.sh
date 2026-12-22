#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Downloads the converged bake references that are hosted as assets of a
# GitHub release of PartiiGames/meshforge into a refs dir laid out the way
# bench-quality reads them (<dir>/<side>/<case>.f32), checks every file with
# `sha256sum -c` against bench-blender/refs/SHA256SUMS, and prints
#   export MESHFORGE_BENCH_REFS=<dir>
# on stdout, shell-quoted with printf %q (logs go to stderr), so
#   eval "$(bench-blender/refs/fetch.sh)"
# sets it even for a path with spaces. Files already present with the right sum are
# not downloaded again. Exits non-zero if any download or check fails.
#
# Usage: bench-blender/refs/fetch.sh [--dir DIR] [--list] [CASE...]
#   --dir DIR   where to put them (default: $MESHFORGE_BENCH_REFS, else
#               <repo>/.cache/bench-refs)
#   --list      print the hosted reference cases and exit
#   CASE...     fetch only these reference cases (both sides); names that are
#               not hosted are skipped. Default: every hosted reference.
# Env: MESHFORGE_REFS_BASE_URL  release download root (default
#      https://github.com/PartiiGames/meshforge/releases/download)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
SUMS="$HERE/SHA256SUMS"
BASE_URL="${MESHFORGE_REFS_BASE_URL:-https://github.com/PartiiGames/meshforge/releases/download}"

# Hosted references: release tag, reference case. Each case has one asset per
# side, named <side>-<case>.f32 (release assets cannot contain '/'). Their sums
# are the <side>/<case>.f32 lines of SHA256SUMS. A new tag for any rebuild.
HOSTED=(
  "bench-refs-ao-1 bake_ao_terrain_1k_ref"
  "bench-refs-ao-1 bake_ao_terrain_2k_ref"
)
SIDES=(blender meshforge)

log() { printf '[refs] %s\n' "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }

DIR="${MESHFORGE_BENCH_REFS:-$REPO_ROOT/.cache/bench-refs}"
WANT=()
while (($#)); do
  case "$1" in
    --dir) DIR="${2:?--dir needs a value}"; shift 2 ;;
    --list) for h in "${HOSTED[@]}"; do echo "${h#* }"; done; exit 0 ;;
    -h|--help) awk 'NR > 2 && /^#/ { sub(/^# ?/, ""); print; next } NR > 2 { exit }' "$0"; exit 0 ;;
    -*) die "unknown option: $1" ;;
    *) WANT+=("$1"); shift ;;
  esac
done

[[ -r "$SUMS" ]] || die "cannot read $SUMS"
if command -v sha256sum >/dev/null 2>&1; then SHA=(sha256sum)
elif command -v shasum >/dev/null 2>&1; then SHA=(shasum -a 256)   # macOS
else die "neither sha256sum nor shasum found"; fi
command -v curl >/dev/null 2>&1 || die "curl not found"

wanted() {
  ((${#WANT[@]} == 0)) && return 0
  local w; for w in "${WANT[@]}"; do [[ "$w" == "$1" ]] && return 0; done; return 1
}

mkdir -p "$DIR"
DIR="$(cd "$DIR" && pwd)"
check="$(mktemp)"; trap 'rm -f "$check"' EXIT
n=0
for h in "${HOSTED[@]}"; do
  tag="${h%% *}"; rc="${h#* }"
  wanted "$rc" || continue
  for s in "${SIDES[@]}"; do
    rel="$s/$rc.f32"
    line="$(awk -v f="$rel" '$2 == f' "$SUMS")"
    [[ -n "$line" ]] || die "$rel is hosted but not listed in $SUMS"
    printf '%s\n' "$line" >> "$check"
    mkdir -p "$DIR/$s"
    if [[ -f "$DIR/$rel" ]] && (cd "$DIR" && printf '%s\n' "$line" | "${SHA[@]}" -c --status); then
      log "have $rel"
    else
      log "fetch $tag/$s-$rc.f32 -> $DIR/$rel"
      curl -fL --retry 3 --retry-delay 5 --connect-timeout 20 -sS -A "meshforge-bench/1 (curl)" \
        -o "$DIR/$rel.part" "$BASE_URL/$tag/$s-$rc.f32" || { rm -f "$DIR/$rel.part"; die "download failed: $BASE_URL/$tag/$s-$rc.f32"; }
      # Check the download before it takes the final name; a bad one is deleted.
      if (cd "$DIR" && printf '%s\n' "${line/%.f32/.f32.part}" | "${SHA[@]}" -c --status); then
        mv "$DIR/$rel.part" "$DIR/$rel"
      else
        rm -f "$DIR/$rel.part"
        die "sha256 of the downloaded $rel does not match $SUMS (deleted; bench-blender/refs/README.md)"
      fi
    fi
    n=$((n + 1))
  done
done
if ((n == 0)); then
  log "no hosted reference among: ${WANT[*]}"
  exit 0
fi
(cd "$DIR" && "${SHA[@]}" -c "$check" >&2) || die "sha256 check failed in $DIR (bench-blender/refs/README.md)"
printf 'export MESHFORGE_BENCH_REFS=%q\n' "$DIR"
