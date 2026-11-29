# meshforge-lab: weights parameter hot-reload

`meshforge-lab` (`crates/meshforge-lab`) loads the test bodies once, then
re-runs `auto_weights` every time you save a params JSON file: it re-weights
each body, transfers to the garment file, computes the council metrics,
diffs them against the previous run and hlab's weights, and renders the
close-ups you asked for. A parameter change goes from a 3-6 minute
rebuild-and-queue loop to seconds (numbers below).

## Loop time

Measured 2026-11-28 on Sterling's Mac (shared, load 30-40, 2 threads),
all four hlab game/phone bodies plus the CC0 body, every metric, both
corrective modes, 5 renders (after: macq job 1853; before: the rebuild timed by hand, job 1842's queue wait and job 1860's run).

| | edit → metrics | edit → renders |
|---|---|---|
| **before**: edit weights source → `cargo test --profile loop --test w6_council` rebuild → macq run | **about 19 min** this morning: rebuild 68 s (rustq slot + compile, warm cache), macq queue 17 min (job 1842 waited 1034 s), then the test run 25 s (job 1860: `w6_council_metrics`, 6 bodies, one weights set, no correctives choice). On a quiet Mac about 1.5 min; 3-6 min was the usual case | no renders (separate `w5_render_dump` + Python step) |
| **after**: save params.json (lab session already running) | **1.9-3.4 s** (median 2.9 s, 6 edits) | **2.1-3.8 s** (one 7.0 s outlier while the Mac was loaded) |
| after, first run of a session (load + hlab's column A once) | 5.4 s | 5.8 s |

Per body, per run (after): `auto_weights` 13-87 ms; metrics (B and B+c,
all groups) hero-man/game 1.1-2.6 s, hero-woman/game 1.3-2.6 s,
hero-man/phone 0.13-0.31 s, hero-woman/phone 0.17-0.50 s, cc0/game
0.2-0.34 s. Bodies run in parallel, so a run takes about as long as the
slowest game body; select fewer metrics or bodies for faster loops (the
hand self-intersection test is most of the game bodies' time). Renders:
0.24-0.42 s for 5 sheets. Peak memory 189 MB RSS (macq phys_footprint
178 MB), well under the lane's 2 GB.

Sweep (job 1859): `params/sweep.example.json`, 12 points on the two game
bodies (hand metrics), 19.7 s in all, 1.6 s a point. The lab's numbers
match `w6_council_metrics` exactly where they overlap (hero-man/game grip
A and B: leak, flip, crumple, pen, xpen, tip, estr; synthetic-fist
knuckle ratio). Note: a session's first run reports edit -> metrics from
the params file's mtime, so it includes any macq queue wait.

A bad save (a half-written file) printed the parse error and kept the last
good state; SIGTERM mid-run skipped the bodies not started, wrote the run
marked `"abandoned": true` and exited 0.

## Build and run

Builds are ordinary rustq jobs; the lab never builds anything itself.

```sh
cargo build -p meshforge-lab --profile loop        # target/loop/meshforge-lab
```

On the Mac the built binary runs **only through macq**, never directly.

- **Long-running lane (granted by shippii).** `scripts/lab-macq.sh` runs a
  watch session on it and keeps it going:

  ```sh
  cp crates/meshforge-lab/params/params.example.json ~/lab-params.json
  scripts/lab-macq.sh ~/lab-params.json &     # then edit ~/lab-params.json
  ```

  Each session is exactly
  `macq submit --owner modelii --name meshforge-lab --kind misc --yield --cpus 2 --mem 2G --disk 1G --cap <C> --out bench-results/local/lab -- target/loop/meshforge-lab --watch <params> --minutes <C-3> ...`.
- **Bounded jobs** (sweeps, one-off runs):

  ```sh
  macq submit --owner modelii --name lab-sweep --kind misc --cpus 2 --mem 2G --disk 1G \
    --cap 30m --out bench-results/local/lab --wait -- \
    target/loop/meshforge-lab --sweep crates/meshforge-lab/params/sweep.example.json
  macq submit ... -- target/loop/meshforge-lab --once my-params.json
  macq submit ... -- target/loop/meshforge-lab --watch my-params.json --minutes 20
  ```

Flags: `--watch FILE` (with `--minutes N`, `--max-runs N`), `--once FILE`,
`--sweep FILE`; `--out DIR` (default `bench-results/local/lab`, git-ignored),
`--baseline DIR` (default `$MESHFORGE_BASELINE`, else
`~/NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline`), `--cc0 DIR`,
`--threads N` (default 2, matching the lane's `--cpus 2`), `--poll-ms N`
(default 50).

### The macq lane rules (shippii, 2026-11-28)

- **TERM on yield.** `--yield` lets macq stop the session with SIGTERM
  (exit 86, reason `yield`) when an exclusive job is ready. The lab catches
  TERM (and INT): bodies not started yet are skipped, the current run's
  metrics.json is written (marked `"abandoned": true` if bodies were
  skipped), and it exits.
- **Resubmit.** `scripts/lab-macq.sh` resubmits after a yield once no
  exclusive job is queued or running (it polls `macq status --json` every
  2 min), and after a planned session end. Any other exit stops the wrapper:
  failures are never auto-retried. `LAB_ONCE=1` submits a single session.
- **Blackout windows.** No session may cross gpu-night (03:00-04:50 daily)
  or tankii's cut windows (Mon 19:00-22:00, Thu 09:00-12:30). The wrapper
  sets `--cap` to end 5 min before the next window (at most 12 h) and the
  lab's `--minutes` 3 min before the cap; inside a window it starts nothing
  and sleeps until the window ends.
- **Memory.** The 2 GB cap is enforced (killed on overrun). The lab loads
  only the bodies the params name and drops bodies a new params file no
  longer names. Each run prints the peak RSS and writes `peak_rss_mb` into
  metrics.json; measured peaks are below.
- **Builds stay separate.** Rebuild with `cargo build -p meshforge-lab
  --profile loop` (a rustq job) and restart the session; the lab job only
  runs the binary.

## Data rules

- hlab's bodies (`modelii-baseline/`) are all rights reserved: read in place,
  never copied, never committed, never sent to the farm. Outputs go to the
  git-ignored `bench-results/local/lab/`.
- **Clothing.** Every render draws the whole fused mesh, skin and base layer
  together; a mesh without its base layer, or an overview with no base-layer
  pixels, is refused. The CC0 body is always loaded with its base layer
  (`top.obj`, `shorts.obj` merged in), so it is weighted and rendered
  clothed, like hlab's fused bodies.

## The params file

Save it and the lab runs. A file that fails to parse (a half-written save,
a typo, an unknown option) prints the error and keeps the last good state;
the next save retries. Unknown keys are errors, never silently ignored.

```json
{
  "options": {"finger_smoothing": 4, "finger_tip_lag": 0.3, "transfer": {"exact_distance": 0.004}},
  "correctives": "both",
  "bodies": ["hero-man/game", "hero-man/phone", "hero-woman/game", "hero-woman/phone", "cc0/game"],
  "poses": ["grip_fist", "sfist", "test_fist_curl", "test_arms_overhead", "test_forearm_twist"],
  "metrics": ["all"],
  "renders": [{"body": "hero-woman/game", "pose": "test_forearm_twist", "frame": 8,
               "correctives": "none", "columns": ["A", "B"], "size": [520, 620]}]
}
```

- `options`: `AutoWeightsOptions` fields by name: `method` (`auto`/`heat`),
  `max_influences`, `min_weight`, `heat_c`, `unattached_fallback_ratio`,
  `weld_epsilon_rel`, `finger_blend`, `finger_dorsal_shift`,
  `finger_smoothing`, `finger_tip_lag`, `finger_palm_widen`,
  `finger_root_smoothing`, `finger_root_cos`, `finger_palm_shift`, `sleeve_hand_cap`, `twist_ramp`
  (`[t0, t1]`), `hair_blend`, `smoothing` (`{iterations, lambda}`),
  `max_factor_bytes`, `visibility_candidates`, and `transfer` (the
  `TransferOptions` used for the fused base layer *and* the separate
  garment file): `max_distance_rel`, `max_normal_angle_deg`,
  `allow_flipped_normals`, `exact_distance` (null = auto),
  `energy` (`biharmonic`/`laplacian`), `boundary_smoothing_iters`,
  `max_influences`, `min_weight`, `weld_epsilon_rel`,
  `fallback_smoothing_iters`, `loose_blend`. W7 options: `shoulder_style`
  (`heat`/`hlab`), `shoulder_smoothing`, `sleeve_hand_cap`. A field added
  by a weights change needs one line in the table in
  `crates/meshforge-lab/src/params.rs`.
- `correctives`: `none` (plain LBS), `shipped` (hlab's shipped corrective
  shapes on, for A and B: the council-4 condition), `rebuilt` (A with hlab's
  shipped correctives as `A+c`, B with hlab's shoulder and elbow correctives
  rebuilt from B's weights by hlab's rule as `B+cR`: the council-5/6
  condition, `tests/support/rebuild.rs`), `both` (none + shipped), `all`
  (none + shipped + rebuilt), or a list. Renders take `none`, `shipped` or
  `rebuilt`.
  Bodies without correctives (CC0) only get `none`.
- `bodies`: `<hero>/<tier>` with tier `game`, `phone` or `full`
  (`body_full.glb`), and `cc0/<game|phone|full>`.
- `poses`: which clips to evaluate. hlab bodies use the clips in their GLB
  (9 evenly spaced frames, worst frame reported); `sfist` is the synthetic
  90° palmward fist of both hands. The CC0 body has no clips and gets
  synthetic stand-ins over 9 frames: both arms raised to 150°, both
  forearms twisted to 90°, both fists curled to 90° (marked
  `synthetic_poses` in metrics.json).
- `metrics`: names or group prefixes (`grip`, `twist.kink`) or `all`.
  Metrics not selected are not computed (self-intersection is the slow one).
- `renders`: one PNG per entry, columns side by side (A = hlab, B = ours;
  B alone on CC0), each column the whole figure in the pose on top, then the
  w5 close-up views of the region (left shoulder / left forearm / left fist).
- `summary` (sweeps): metric names for the sweep table.
- `note`: free text, echoed into metrics.json.

### Metrics

Definitions are the tests' (`crates/meshforge/tests/w6_council.rs` on main;
ridge, umbrella, armpit, kink from W7's `w7_rows`), worst over the frames.
Group = pose: `grip` (grip_fist), `sfist`, `curl` (test_fist_curl),
`overhead` (test_arms_overhead), `twist` and `garment` (test_forearm_twist).

| metric | what |
|---|---|
| `*.fist_min` | knuckle collapse: min radius ratio at the knuckles, both hands (higher is better) |
| `*.leak`, `*.leak_max` | vertices on one finger weighted > 0.05 to another; the largest such weight |
| `*.flip`, `*.crumple` | inverted hand triangles; hand triangles below 15 % of rest area |
| `*.pen`, `*.xpen` | intersecting hand triangle pairs; pairs on two different fingers |
| `*.tip_mm` | distal phalanx not following its bone (mean mm, worst finger) |
| `*.estr` | hand edges stretched > 2× or squashed < 0.4× |
| `*.crum_root` | crumpled hand triangles owned by the hand bone (palm and finger roots) |
| `*.fold`, `*.fold_max` | hand skin edges whose dihedral grows > 60° (knuckle-row creases); largest growth (°) |
| `*.round_min`, `*.flat_n` | finger cross-section aspect posed/rest per phalanx (min; count < 0.85). It does not track the judges: hlab's hands score flatter than ours |
| `*.gap_min`, `*.gap_n` | crowding: smallest posed gap (mm) from a finger's middle phalanx to the next finger (min); finger pairs closed to under half their rest gap |
| `*.spike_n`, `*.spike_mm` | spikes and jagged rows: hand vertices whose umbrella vector (vertex − neighbour mean) grows past 0.2 of their mean rest edge; largest growth (mm) |
| `*.ucrowd_n`, `*.ugap_min` | underside crowding (left hand): proximal/middle phalanx vertices facing the palm that closed to under half their rest distance to a neighbouring finger (rest under 3 finger radii); smallest posed distance (mm) |
| `*.palm_n`, `*.palm_mm` | fingertip through the hand: left finger vertices behind the posed palm, max depth |
| `*.punch_n`, `*.punch_mm` | left finger vertices whose ray from their bone axis exits through the palm |
| `overhead.ridge`, `ridge_max` | shoulder skin edges whose dihedral grows > 40°; largest growth (°) |
| `overhead.umb`, `umb_n` | umbrella fin measure (max; vertices over 0.5) |
| `overhead.armpit_n`, `armpit_cm2` | shoulder skin under the base layer at rest that shows through it posed |
| `overhead.balloon_mm` | shoulder balloon (W5), mm |
| `overhead.dv_pct` | skin volume change, % (signed, largest magnitude) |
| `twist.kink`, `kink_max` | base-layer wrist-band edges whose dihedral grows > 30° (cuff fin) |
| `twist.skin_kink`, `skin_kink_max` | the same on wrist skin |
| `twist.sleeve_through` | forearm skin showing through the sleeve (W7 `thru`) |
| `twist.arm_through` | arm skin showing through the sleeve (W6 `skin_through`) |
| `twist.poke`, `poke_mm`, `flare` | fused sleeve inside the posed skin (count, depth mm); cuff flare ratio |
| `twist.section_min` | candy-wrapper: min forearm section area ratio (higher is better) |
| `garment.poke`, `poke_mm`, `flare` | the same for the separate sweatshirt file, transferred from our weights (A: hlab's) |

## Output

Each run writes `bench-results/local/lab/<n>/metrics.json` (params, the
effective options, per body and column the metrics, weights and metrics
times, warnings, `diff_prev` with `delta_prev`, `vs_prev`, `hlab` and
`vs_hlab` (`better`/`worse`/`same`) per metric, `edit_to_metrics_s`, `edit_to_renders_s`,
`peak_rss_mb`) and its PNGs, and prints a table:

```
== run 3 : metrics in 3.11 s (edit -> metrics 3.45 s)
   weights ms: cc0/game 75 (metrics 324), hero-man/game 80 (metrics 2429), ...
[B] | hlab A          | cc0/game                | hero-man/game           | ...
curl.crumple          | 4 (-8)*                 | 88 (-20)* | 51          | ...
curl.fist_min         | 0.769 (-0.035)!         | 0.739 (-0.034)! | 0.488 | ...
```

`value (Δ vs previous run)` with `*` better / `!` worse, then hlab's value
after `|`. Column A (hlab's weights) is computed once per body, corrective
mode and selection, then cached. A sweep (`--sweep`) runs every
combination of the arrays in `"sweep"` (dotted paths into the params,
e.g. `"options.finger_smoothing": [1, 2, 4, 8]`) without restarting,
writes each point as a run, and prints and writes
(`sweep-<n>.json`) a table of the worst value over bodies per metric.

## What is cached

Per body, once per session: import, weld, skin/base-layer split, clip
frames, hlab's corrective shapes per pose and frame, the hand context
(finger labels, hand triangles, palm), shoulder/wrist regions, edge pairs
and one-rings, the rest skin BVH, the rest halves of the show-through
metrics, the garment file and column A's metrics. Per run: `auto_weights`
(itself ~25-60 ms; the weld and shell steps inside it are a few ms, so
no weights-internal cache hook was added), the garment transfer and the
metrics of column B, bodies in parallel.

## Licences

Pure Rust: `serde`, `serde_json`, `rayon` (MIT OR Apache-2.0),
`miniz_oxide` (MIT OR Zlib OR Apache-2.0) for the PNG's zlib, `libc` (MIT OR
Apache-2.0) for the TERM handler and peak RSS. The file watcher is a
std-only poll (mtime + size every 50 ms, debounced until the file holds
still, then a content compare): the `notify` crate was not used because it
is CC0-1.0 and pulls ISC crates on Linux, outside the MIT/Apache rule.
