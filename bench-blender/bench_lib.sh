# shellcheck shell=bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Shared helpers for run_farm.sh and run_mac.sh. Source it; do not run it.
# Our own code; Blender is only run as an external program.

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$BENCH_DIR/.." && pwd)"

log() { printf '[bench %s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }

# Milliseconds since the epoch, with sub-ms precision where available.
now_ms() {
  local ns
  ns="$(date +%s%N 2>/dev/null)"
  if [[ "$ns" =~ ^[0-9]+$ ]]; then
    awk -v ns="$ns" 'BEGIN { printf "%.3f\n", ns / 1000000 }'
  elif command -v perl >/dev/null 2>&1; then
    perl -MTime::HiRes=time -e 'printf "%.3f\n", time * 1000'
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import time; print("%.3f" % (time.time() * 1000))'
  else
    die "no high-resolution clock (need GNU date, perl or python3)"
  fi
}

# measure_startup BLENDER N  -> prints comma-separated wall times (ms) of
# `blender -b --factory-startup --python-expr pass`.
measure_startup() {
  local blender="$1" n="${2:-3}" out="" t0 t1 i
  for ((i = 0; i < n; i++)); do
    t0="$(now_ms)"
    "$blender" -b --factory-startup --python-expr "pass" >/dev/null 2>&1 || die "blender failed to start: $blender"
    t1="$(now_ms)"
    out+="$(awk -v a="$t0" -v b="$t1" 'BEGIN { printf "%.3f", b - a }'),"
  done
  printf '%s\n' "${out%,}"
}

# header_help FILE : print the script's leading comment block (after the SPDX line)
header_help() {
  awk 'NR > 2 && /^#/ { sub(/^# ?/, ""); print; next } NR > 2 { exit }' "$1"
}

# usage text shared by both runners
bench_usage() {
  cat <<EOF
Options:
  --threads T     threads for Blender (-t T) and meshforge-bench (default: $DEFAULT_THREADS)
  --repeat R      timed repeats per case (default: from cases.json)
  --warmup W      warm-up runs per case (default: from cases.json)
  --case NAME     run only this case; repeatable (default: every non-planned case)
  --out-dir DIR   results directory (default: bench-results/<node>/<YYYY-MM-DD>)
  --blender PATH  use this Blender binary
EOF
}

# parse_bench_args "$@" ; sets THREADS REPEAT WARMUP CASES[] OUT_DIR BLENDER_OVERRIDE
# Unknown options are left in EXTRA_ARGS for the caller.
# shellcheck disable=SC2034  # globals used by the sourcing script
parse_bench_args() {
  THREADS="$DEFAULT_THREADS"; REPEAT=""; WARMUP=""; CASES=(); OUT_DIR=""; BLENDER_OVERRIDE=""; EXTRA_ARGS=()
  while (($#)); do
    case "$1" in
      --threads) THREADS="$2"; shift 2 ;;
      --repeat) REPEAT="$2"; shift 2 ;;
      --warmup) WARMUP="$2"; shift 2 ;;
      --case) CASES+=("$2"); shift 2 ;;
      --out-dir) OUT_DIR="$2"; shift 2 ;;
      --blender) BLENDER_OVERRIDE="$2"; shift 2 ;;
      *) EXTRA_ARGS+=("$1"); shift ;;
    esac
  done
  [[ "$THREADS" =~ ^[0-9]+$ && "$THREADS" -ge 1 ]] || die "--threads must be a positive integer"
}

# run_suite BLENDER : runs every selected case, writes blender.json, machine.json
# and (if the binary exists) meshforge.json into $OUT_DIR. Both sides also write
# each case's result mesh (untimed) into $OUT_DIR/meshes/; bench-quality compares
# them into quality.json, render_clay.py renders the bevel case side by side
# (bevel.png), compare.py prints the score-card. The meshes are deleted at the
# end unless KEEP_MESHES=1.
run_suite() {
  local blender="$1"
  local cases_json="${BENCH_CASES:-$BENCH_DIR/cases.json}"
  local order="${BENCH_ORDER:-blender-first}"
  case "$order" in blender-first|meshforge-first) ;; *) die "BENCH_ORDER must be blender-first or meshforge-first, not $order" ;; esac
  local node; node="$(hostname -s 2>/dev/null || hostname)"
  [[ -n "$OUT_DIR" ]] || OUT_DIR="$REPO_ROOT/bench-results/$node/$(date +%Y-%m-%d)"
  mkdir -p "$OUT_DIR"
  OUT_DIR="$(cd "$OUT_DIR" && pwd)"
  log "node=$node threads=$THREADS out=$OUT_DIR"
  log "blender: $("$blender" --version 2>/dev/null | head -1)"

  local bargs=(-b -t "$THREADS" --factory-startup --python "$BENCH_DIR/blender_bench.py" --)

  "$blender" "${bargs[@]}" --machine-out "$OUT_DIR/machine.json" >/dev/null 2>&1 \
    || die "could not write machine.json"

  local case_list=()
  if ((${#CASES[@]})); then
    case_list=("${CASES[@]}")
  else
    while read -r tag name; do
      [[ "$tag" == CASE ]] && case_list+=("$name")
    done < <("$blender" "${bargs[@]}" --cases "$cases_json" --list 2>/dev/null)
  fi
  ((${#case_list[@]})) || die "no cases to run"

  # param_set inputs (UV parity cases): fetch the parameterization benchmark
  # subset once (range requests, sha256-checked; never committed).
  if python3 -I - "$cases_json" "${case_list[@]}" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
want = set(sys.argv[2:])
sys.exit(0 if any(c["name"] in want and c["input"].get("generator") == "param_set" for c in d["cases"]) else 1)
PY
  then
    python3 -I "$BENCH_DIR/fetch_param_subset.py" || die "could not fetch the parameterization subset"
  fi

  # scene inputs (scene bake rows): fetch each scene once and write its OBJ
  # with headless Blender, untimed (sha256-checked; never committed).
  local scenes
  scenes="$(python3 -I - "$cases_json" "${case_list[@]}" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
want = set(sys.argv[2:])
print(" ".join(sorted({c["input"]["params"]["name"] for c in d["cases"]
                       if c["name"] in want and c["input"].get("generator") == "scene"})))
PY
)" || die "could not read $cases_json"
  if [[ -n "$scenes" ]]; then
    # shellcheck disable=SC2086  # scene names are words
    python3 -I "$BENCH_DIR/fetch_scene.py" --blender "$blender" $scenes || die "could not prepare scenes: $scenes"
  fi

  # Converged bake references hosted as release assets (refs/fetch.sh): fetch
  # the ones the selected rows are judged against into $MESHFORGE_BENCH_REFS
  # (default <repo>/.cache/bench-refs), sha256-checked, instead of rebuilding
  # them. A reference case run in this same job is not fetched (its own
  # meshes/<side>/ copy is read first). BENCH_FETCH_REFS=0 turns this off.
  if [[ "${BENCH_FETCH_REFS:-1}" != 0 ]]; then
    local refcases
    refcases="$(python3 -I - "$cases_json" "${case_list[@]}" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
want = set(sys.argv[2:])
print(" ".join(sorted({(c.get("quality") or {}).get("reference_case") for c in d["cases"]
                       if c["name"] in want} - {None} - want)))
PY
)" || die "could not read $cases_json"
    if [[ -n "$refcases" ]]; then
      local refs_line
      # shellcheck disable=SC2086  # case names are words
      if refs_line="$("$BENCH_DIR/refs/fetch.sh" $refcases)"; then
        if [[ "$refs_line" == "export MESHFORGE_BENCH_REFS="* ]]; then
          # fetch.sh quotes the path with printf %q; eval only that one line.
          eval "$refs_line"
          log "bench refs: MESHFORGE_BENCH_REFS=$MESHFORGE_BENCH_REFS"
        fi
      else
        die "could not fetch the hosted bench references ($refcases); BENCH_FETCH_REFS=0 skips them"
      fi
    fi
  fi

  log "measuring Blender start-up time (3 runs)"
  local startup; startup="$(measure_startup "$blender" 3)"
  log "start-up ms: $startup"

  local out="$OUT_DIR/blender.json" rc=0 c
  rm -f "$out"
  local meshes="$OUT_DIR/meshes"
  rm -rf "$meshes"
  local opt=(--cases "$cases_json" --threads "$THREADS" --out "$out" --startup-ms "$startup"
             --mesh-out "$meshes/blender")
  [[ -n "$REPEAT" ]] && opt+=(--repeat "$REPEAT")
  [[ -n "$WARMUP" ]] && opt+=(--warmup "$WARMUP")
  local mb="${MESHFORGE_BENCH:-$REPO_ROOT/target/release/meshforge-bench}"
  # BENCH_ORDER=meshforge-first runs our side before Blender (default: Blender
  # first). Board scripts alternate it per round so neither side always runs
  # on a cooler or warmer machine. The order is written to order.txt.
  _bench_blender_side() {
    for c in "${case_list[@]}"; do
      log "blender case $c"
      # One Blender process per case, so one case's memory cannot affect the next.
      local clog="$OUT_DIR/logs/blender-$c.log" crc=0
      mkdir -p "$OUT_DIR/logs"
      "$blender" "${bargs[@]}" "${opt[@]}" --case "$c" >"$clog" 2>&1 || crc=$?
      grep -E '^(RESULT|SKIP|WARNING|Traceback|  File|[A-Za-z]*Error)' "$clog" >&2 || true
      ((crc == 0)) || { log "case $c failed (exit $crc, log $clog)"; rc=1; }
    done
    log "wrote $out"
  }
  _bench_ours_side() {
    # Ours side. The Rust binary must accept the same flags (see README).
    if [[ -x "$mb" ]]; then
      local margs=(--cases "$cases_json" --threads "$THREADS" --out "$OUT_DIR/meshforge.json"
                   --mesh-out "$meshes/meshforge")
      [[ -n "$REPEAT" ]] && margs+=(--repeat "$REPEAT")
      [[ -n "$WARMUP" ]] && margs+=(--warmup "$WARMUP")
      for c in "${case_list[@]}"; do margs+=(--case "$c"); done
      log "running $mb"
      "$mb" "${margs[@]}" || { log "meshforge-bench failed"; rc=1; }
    else
      log "skip ours: $mb not found (build it with: cargo build --release -p meshforge-bench)"
    fi
  }
  # Input files some cases read (gltf_roundtrip): written once, untimed, by
  # meshforge-bench, then read by both sides (each records the sha256).
  export MESHFORGE_BENCH_INPUTS="$OUT_DIR/inputs"
  if [[ -x "$mb" ]]; then
    local wargs=(--cases "$cases_json" --write-inputs "$MESHFORGE_BENCH_INPUTS")
    for c in "${case_list[@]}"; do wargs+=(--case "$c"); done
    "$mb" "${wargs[@]}" >&2 || { log "meshforge-bench --write-inputs failed"; rc=1; }
  fi
  echo "$order" > "$OUT_DIR/order.txt"
  case "$order" in
    blender-first) _bench_blender_side; _bench_ours_side ;;
    meshforge-first) _bench_ours_side; _bench_blender_side ;;
    *) die "BENCH_ORDER must be blender-first or meshforge-first, not $order" ;;
  esac

  # Quality: both result meshes of every case, compared (untimed, after all timings).
  local bq="${BENCH_QUALITY:-$(dirname "$mb")/bench-quality}"
  if [[ -x "$bq" && -d "$meshes" ]]; then
    local qargs=(--cases "$cases_json" --dir "$OUT_DIR")
    for c in "${case_list[@]}"; do qargs+=(--case "$c"); done
    log "running $bq"
    "$bq" "${qargs[@]}" 2>&1 | tee "$OUT_DIR/logs/quality.log" >&2 || { log "bench-quality reported errors"; rc=1; }
  else
    log "skip quality: $bq not found (cargo build --release -p meshforge-bench)"
  fi
  # Procedural texture rows: image metrics (numpy, run with Blender's Python).
  local tc=() c2
  for c2 in "${case_list[@]}"; do [[ "$c2" == tex_* ]] && tc+=(--case "$c2"); done
  if ((${#tc[@]})) && [[ -d "$meshes" ]]; then
    log "running tex_quality.py"
    "$blender" -b --factory-startup --python "$BENCH_DIR/tex_quality.py" -- --cases "$cases_json" \
      --ours "$meshes/meshforge" --blender "$meshes/blender" --out "$OUT_DIR/tex_quality.json" "${tc[@]}" \
      2>&1 | grep -E '^(QUALITY|tex_quality|Traceback|  File|[A-Za-z]*Error)' | tee "$OUT_DIR/logs/tex_quality.log" >&2
    grep -q "tex_quality: FAILED\|Traceback" "$OUT_DIR/logs/tex_quality.log" && { log "tex_quality reported errors"; rc=1; }
  fi
  local bc
  for bc in bevel bevel_s1 bevel_s2 bevel_s5; do
    if [[ -f "$meshes/blender/$bc.mfbq" && -f "$meshes/meshforge/$bc.mfbq" ]]; then
      log "clay render of $bc (Cycles, CPU)"
      "$blender" -b --factory-startup --python "$BENCH_DIR/render_clay.py" -- \
        --blender-mesh "$meshes/blender/$bc.mfbq" --meshforge-mesh "$meshes/meshforge/$bc.mfbq" \
        --out "$OUT_DIR/$bc.png" >"$OUT_DIR/logs/render-$bc.log" 2>&1 || log "render failed (log $OUT_DIR/logs/render-$bc.log)"
    fi
  done

  if [[ -f "$OUT_DIR/meshforge.json" ]] && command -v python3 >/dev/null 2>&1; then
    python3 "$BENCH_DIR/compare.py" "$OUT_DIR" | tee "$OUT_DIR/scorecard.md" \
      || log "score-card: some speed rows withheld (no quality result)"
  fi
  [[ "${KEEP_MESHES:-0}" == 1 ]] || rm -rf "$meshes" "$MESHFORGE_BENCH_INPUTS"
  return "$rc"
}
