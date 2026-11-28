#!/bin/bash
# Run meshforge-lab in watch mode on shippii's long-running macq lane, and
# keep it running across yields and blackout windows (docs/lab.md).
#
#   scripts/lab-macq.sh PARAMS.json [extra meshforge-lab args...]
#
# - Runs only the built binary (target/loop/meshforge-lab); builds stay
#   separate rustq jobs: `cargo build -p meshforge-lab --profile loop`.
# - Each session's --cap ends 5 min before the next blackout window
#   (gpu-night 03:00-04:50 daily; tankii's cuts Mon 19:00-22:00 and
#   Thu 09:00-12:30) and at most 12 h; the lab itself exits 3 min before the
#   cap (--minutes). Nothing starts inside a window: the wrapper sleeps to
#   its end.
# - Resubmits after a yield (macq exit 86: an exclusive job needed the Mac)
#   once no exclusive job is queued or running, and after a planned session
#   end. Any other exit stops the wrapper: macq jobs are never auto-retried
#   on failure.
#
# Env: LAB_ONCE=1 submits a single session and exits (no resubmit).
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
params="${1:?usage: scripts/lab-macq.sh PARAMS.json [meshforge-lab args...]}"
shift
params="$(cd "$(dirname "$params")" && pwd)/$(basename "$params")"
tdir="$(cd "$here" && /usr/bin/python3 "$HOME/.rustq/bin/rustq" target-dir 2>/dev/null || echo "$here/target")"
bin=""
for t in "$tdir" "$here/target"; do
  [[ -x "$t/loop/meshforge-lab" ]] && { bin="$t/loop/meshforge-lab"; break; }
done
[[ -n "$bin" ]] || { echo "lab-macq: no built binary; first run: cargo build -p meshforge-lab --profile loop" >&2; exit 1; }
out="${LAB_OUT:-$here/bench-results/local/lab}"
mkdir -p "$out"

# Minutes until the next blackout window starts (0 if inside one), and
# minutes until the current window ends (0 if outside).
windows() {
  /usr/bin/python3 - <<'EOF'
import datetime as dt
now = dt.datetime.now()
# (weekday or None for daily, start, end)
W = [(None, (3, 0), (4, 50)), (0, (19, 0), (22, 0)), (3, (9, 0), (12, 30))]
best_start, inside_end = 1e9, 0.0
for d in range(0, 8):
    day = (now + dt.timedelta(days=d)).date()
    for wd, s, e in W:
        if wd is not None and day.weekday() != wd:
            continue
        a = dt.datetime.combine(day, dt.time(*s))
        b = dt.datetime.combine(day, dt.time(*e))
        if a <= now < b:
            inside_end = max(inside_end, (b - now).total_seconds() / 60)
        elif a > now:
            best_start = min(best_start, (a - now).total_seconds() / 60)
print(int(best_start) if inside_end == 0 else 0, int(inside_end + 0.999))
EOF
}

exclusive_busy() {
  macq status --json 2>/dev/null | /usr/bin/python3 -c '
import json, sys
d = json.load(sys.stdin)
print(1 if any(j.get("exclusive") for j in d.get("queued", []) + d.get("running", [])) else 0)' || echo 1
}

while :; do
  read -r to_start to_end < <(windows)
  if (( to_end > 0 )); then
    echo "lab-macq: inside a blackout window; sleeping ${to_end} min"
    sleep $(( to_end * 60 + 30 ))
    continue
  fi
  cap=$(( to_start - 5 ))
  (( cap > 720 )) && cap=720
  if (( cap < 10 )); then
    echo "lab-macq: next window in ${to_start} min; waiting for it to pass"
    sleep $(( (to_start + 1) * 60 ))
    continue
  fi
  if [[ "$(exclusive_busy)" == 1 ]]; then
    echo "lab-macq: an exclusive job is queued or running; checking again in 2 min"
    sleep 120
    continue
  fi
  minutes=$(( cap - 3 ))
  echo "lab-macq: session cap ${cap} min (lab exits after ${minutes} min)"
  set +e
  macq submit --owner modelii --name meshforge-lab --kind misc --yield \
    --cpus 2 --mem 2G --disk 1G --cap "${cap}m" --out "$out" --wait \
    -- "$bin" --watch "$params" --minutes "$minutes" --threads 2 --out "$out" "$@"
  rc=$?
  set -e
  case $rc in
    0) echo "lab-macq: session ended (planned)";;
    86) echo "lab-macq: yielded to an exclusive job; resubmitting when it is done";;
    *) echo "lab-macq: session failed with exit $rc (see macq result); not retrying" >&2; exit "$rc";;
  esac
  [[ "${LAB_ONCE:-0}" == 1 ]] && exit 0
  sleep 30
done
