# Open-mouth corner target (for hlab)

Owner rule (Sterling): *open-mouth corners go OUT and round, not pinched.*

This document gives hlab a **target and a measurement**. It does not give an
edit to copy. hlab's jawOpen is rebuilt for each head on every generation:
`face.rs` bakes it, `face_dt` re-solves it, and then features, muscles,
beard, teeth, mouth_hair and lip_seal adjust it. So the corners have to come
out round from hlab's own solve, inside `generate`. meshforge tried editing
the exported jawOpen deltas three times, and every attempt failed (section
6). The check below measures the result on any build; hlab runs it against
its own output.

## 1. Poses

- jawOpen 0.5
- jawOpen 0.8
- scream (hlab preset; mixes in jawOpen 0.85)
- smile (hlab preset, jawOpen 0.08), used only for the "unchanged" bar

## 2. Target

In each open pose, each lip edge leaves the commissure going **vertically**
and follows a **quarter ellipse** until it reaches its normal lip line. The
upper and lower lips must not meet in a straight-armed V, and nothing dark
may wedge past the lip line at the corner.

In the face plane, per corner:

- `x` is the distance inward of the posed corner along the lip-line axis.
- `y` is the height above or below the corner.
- `a = 0.12 w`, where `w` is the mouth width (corner to corner, rest pose).
- `b` is the lip's own height where the arc ends, measured as the mean
  `|y|` of lip-line vertices with `0.8 a < x < 1.25 a`.

The target height for `0 < x < a` is

    y*(x) = b * sqrt(1 - (1 - x/a)^2)

This curve has a vertical tangent at `x = 0` and meets the lip line at
`x = a` with the same height. The corner itself should move outwards
(away from the mouth centre) or stay put. It must not move inwards.

## 3. Metrics (exact definitions)

`meshforge::face::corner_metrics` computes the metrics in sections
3.1–3.3. Source:
`crates/meshforge/src/face/corner.rs`.

- **Lip-line vertices:** at rest, within `0.08 w` of a lip contact vertex.
  Contact vertices are where the closed lips touch: pairs closer than
  4 mm whose edge-path distance is more than 3 times their distance plus
  2 mm (`face::detect_mouth`).
- **Which lip:** decided by the pose's motion of the vertex relative to the
  corner's motion, along up. Moving up means upper lip.
- **Axes:**
  - forward `F` = +Z
  - up `U = normalize(F x (C_left - C_right))`
  - inward `I` = the other corner minus this one, with its `U` part
    removed, normalized

### 3.1 corner_opening_deg (per corner)

Take the lip-line vertices whose **rest** distance from the corner is
0.04 w to 0.15 w and whose posed `x > 0.02 w`. For each, compute
`phi = atan2(|y|, x)` in degrees, measured from the posed corner.

    opening = mean(phi over upper-lip samples) + mean(phi over lower-lip samples)

A pinched V gives a small value. A round U gives a value near 180°.

### 3.2 ellipse_err (per corner)

For each lip, take the RMS of `(|y| - y*(x)) / b` over the lip-line
vertices with `0 < x < a`, then average the two lips. A perfect quarter
ellipse gives 0. A straight V gives about 0.3 (unit test: 0.31–0.33).

### 3.3 Corner patch quality

The patch is the triangles whose three vertices all lie within `0.25 w` of
a corner at rest. In the pose, report:

- the smallest triangle angle
- the number of triangles whose normal turns over relative to rest (flips)

### 3.4 Checks that live in the bench, not the library

These are in `crates/meshforge-bench/src/bin/face_loop/main.rs`: functions
`lip_checks` and `follow_checks`.

- **lip_self_crossings:** pairs of lip-skin triangles within `0.6 w` of
  the mouth centre whose edges pass through each other. Triangles that
  share a vertex position are skipped.
- **lip_teeth_bag_crossings:** lip-skin triangles crossing teeth, mouth
  bag or tongue triangles within `0.8 w`.
- **beard_behind_skin:** beard vertices (`groom_beard`) within `0.35 w` of
  a corner whose signed distance to the nearest skin vertex, along that
  vertex's normal, is below -0.5 mm.
- **lower_lip_to_lower_teeth_mm:** the closest distance from a lower-lip
  skin vertex (within `0.6 w` of the centre, moved down by the pose) to any
  `teeth_lower` vertex.
- **Gum visibility: not usable yet.** The check tests teeth-part vertices
  for a pink `COLOR_0` (`r > 1.25 g`). On rc7.1 that test matches no vertex,
  so it finds no gum and proves nothing. It needs hlab's marking for gums: a
  part range in `hlab_parts` or a colour or attribute rule. **Gum is left to
  hlab:** the existing bar stays (gum shows only within snarl's [1/4, 2/4)
  lateral band), checked with hlab's own test.

## 4. Bars

Each bar compares a candidate build against **the same build with its
corner change turned off**:

1. **No new flips** in the corner patch at any pose.
2. **No loss of minimum angle** in the corner patch at any pose
   (tolerance 0.05°).
3. **No added lip self-crossings**, and **no added lip vs teeth/bag
   crossings**, at jaw 0.5, jaw 0.8 and scream.
4. **Smile corner moves at most 0.2 mm.**
5. **Beard is no worse:** no more beard vertices behind the skin.
   **Lower teeth are no worse:** lower-lip to lower-teeth clearance does
   not drop.
6. **Rounder:** at jaw 0.5, jaw 0.8 and scream, opening_deg goes up and
   ellipse_err goes down on both corners, and the corner sheets show it.
   The judges for this bar are the council: 3 blind judges, renders
   clothed, head and neck only.
7. **hlab's own tests pass:**
   - open_mouth_corners
   - open_mouth_round_corners
   - lip_seal
   - jaw_drift
   - forged_mouth
   - face_identity_mouth/snarl
   - beard_follow

**Ordering:** the corner change belongs after lip_seal (meshforge measured
everything on exported GLBs, which already include lip_seal) and before
correctives and export, so expressions, talk and livelink inherit it.

## 5. Running the check

```
meshforge face-corner-metrics hero.glb            # JSON
meshforge face-corner-metrics game.glb --landmarks-from hero.glb --text   # decimated tier
meshforge face-corner-metrics x.glb --prim 4 --preset scream
```

- It picks the head primitive automatically: the highest `skin`-material
  primitive, or `--prim N`.
- It finds the mouth with no landmarks, using the smile targets as a hint.
  On decimated tiers, find it on the full head instead (`--landmarks-from`):
  they keep too little of the lip slit.
- It reads `jawOpen` and the `hlab_expressions` presets.
- Output per pose: `opening_deg`, `ellipse_err`, `corner_pos_mm`,
  `patch_min_angle_deg`, `patch_flips`.
- For bar 4, diff the two builds' smile `corner_pos_mm`.

From Rust (enable the non-default `face` feature: `meshforge = { version = "...", features = ["face"] }`):

```rust
let mouth = meshforge::face::detect_mouth(&rest, &tris, &hint, &Default::default())?;
let m = meshforge::face::corner_metrics(&rest, &tris, &posed, &mouth, &Default::default());
```

## 6. Starting point: rc7.1 (as shipped)

`meshforge face-corner-metrics` on
`release/v1.0.0-rc7.1/{samples-hero/<hero>/hero.glb, samples/<hero>/{game,phone}.glb}`:

| head / tier | pose | opening deg L / R | ellipse_err L / R | patch min angle | patch flips |
|---|---|---|---|---|---|
| man full | jaw 0.5 | 107.9 / 97.6 | 0.82 / 0.65 | 3.19° | 0 |
| man full | jaw 0.8 | 115.7 / 102.9 | 0.96 / 0.80 | 3.19° | 1 |
| man full | scream | 117.9 / 119.7 | 0.82 / 0.69 | 1.02° | 4 |
| man full | smile | 98.0 / 87.5 | 0.47 / 0.56 | 2.11° | 16 |
| man game | jaw 0.5 | 38.8 / 66.6 | 0.23 / 0.24 | 10.59° | 0 |
| man game | jaw 0.8 | 38.1 / 66.7 | 0.44 / 0.28 | 9.46° | 0 |
| man game | scream | n/a / n/a | 0.22 / 0.30 | 8.26° | 0 |
| man game | smile | n/a / 83.5 | 2.01 / 0.47 | 5.62° | 2 |
| man phone | jaw 0.5 | 37.9 / 63.7 | 1.22 / 0.58 | 11.49° | 0 |
| man phone | jaw 0.8 | 29.4 / 66.1 | 1.40 / 1.04 | 8.79° | 0 |
| man phone | scream | 60.9 / 63.6 | 0.82 / 0.54 | 7.48° | 1 |
| man phone | smile | 75.4 / 95.4 | 0.98 / 1.02 | 7.24° | 1 |
| woman full | jaw 0.5 | 94.4 / 79.7 | 0.66 / 0.77 | 1.48° | 0 |
| woman full | jaw 0.8 | 86.0 / 84.9 | 0.76 / 0.74 | 1.48° | 1 |
| woman full | scream | 106.1 / 96.2 | 0.67 / 0.66 | 2.91° | 15 |
| woman full | smile | 106.2 / 100.9 | 0.80 / 0.81 | 2.42° | 35 |
| woman game | jaw 0.5 | 43.5 / 48.7 | 0.96 / 0.92 | 7.38° | 1 |
| woman game | jaw 0.8 | 43.8 / 45.0 | 0.98 / 1.48 | 5.06° | 2 |
| woman game | scream | 58.4 / 75.2 | 0.70 / 0.74 | 4.38° | 3 |
| woman game | smile | 69.2 / 75.0 | 0.39 / 0.41 | 5.71° | 4 |
| woman phone | jaw 0.5 | 36.1 / 57.8 | 1.81 / 3.35 | 11.04° | 0 |
| woman phone | jaw 0.8 | 40.2 / 62.1 | 0.88 / 2.19 | 8.36° | 0 |
| woman phone | scream | 54.4 / 90.4 | 0.84 / 0.76 | 8.41° | 1 |
| woman phone | smile | 52.8 / 73.1 | 0.46 / 0.91 | 6.25° | 3 |

Game and phone were measured with `--landmarks-from` the hero file, which
gives the same corners, mouth width (man 42.3 mm, woman 38.4 mm) and
opening angles as the bench. "n/a" means a lip had no samples in the
0.04–0.15 w band on that tier. An ellipse_err above about 0.3 means the
lip line near the corner is further from the target than a clean V: on
rc7.1 the rim folds back at the commissure. The low tiers have few
lip-line vertices, so their ellipse_err is noisy. Compare each tier with
itself.

Bench extras on the same files (`face_loop`, unrefined):

| head / tier | pose | lip self-crossings | lip vs teeth/bag | lower-lip to lower teeth | beard behind skin |
|---|---|---|---|---|---|
| man full | jaw 0.5 | 109 | 0 | 3.11 mm | 0 / 293 |
| man full | jaw 0.8 | 107 | 0 | 4.01 mm | 2 / 293 |
| man full | scream | 82 | 36 | 3.58 mm | 3 / 293 |
| man game | jaw 0.5 / 0.8 / scream | 2 / 0 / 0 | 0 / 0 / 0 | n/a | n/a |
| man phone | jaw 0.5 / 0.8 / scream | 3 / 3 / 0 | 0 / 0 / 0 | n/a | n/a |
| woman full | jaw 0.5 | 197 | 0 | 5.76 mm | (no beard) |
| woman full | jaw 0.8 | 204 | 0 | 6.06 mm | |
| woman full | scream | 143 | 0 | 6.04 mm | |
| woman game | jaw 0.5 / 0.8 / scream | 14 / 15 / 6 | 0 / 0 / 0 | n/a | n/a |
| woman phone | jaw 0.5 / 0.8 / scream | 1 / 1 / 1 | 0 / 0 / 0 | n/a | n/a |

Self-crossings are already present on the full tiers, in the folded rim
at the corners. The bar is "no more than before", not zero. The
lip-vs-teeth crossings (36 on the man at scream) are rc7.1's own.

## 7. What meshforge tried, and why it failed

All three attempts were edits of the exported jawOpen POSITION deltas
within `0.2 w` of each corner, applied after Frames retargeting onto the
refined mesh (loops 6c–6e, 2026-11-28). They remain in the code as the
experimental `face::round_corners`, behind `FACE_ROUND`, off by default.

1. **Arm rotation (6c/6d).** Turn the lip-line vertices about the corner
   from the V towards the vertical (`strength * open * (1 - t)^2`) and move
   the corner out by `0.04 w`.
   - Not visible: the vertices near the corner are within a millimetre of
     it, so rotating them moves them only 0.3–1.4 mm.
   - Side effects anyway: man game flips at jaw 0.8 went 6 → 12, and the
     woman full minimum angle at jaw 0.5 went 1.48° → 0.48°.
   - The opening angle was mixed: up on some tiers, down on others.
2. **Quarter-ellipse delta edit (6e).** Set each lip-line vertex's posed
   height to `y*(x)` (section 2) with strength 0.8 or 1.0, move the corner
   out by `0.02 w`, and carry the change into the lip skin within `0.05 w`.
   - Still not visible on the sheets.
   - Broke the bars on 5 of 6 tiers. Examples at strength 0.8, rounding vs
     no rounding:
     - man full scream flips 6 → 14
     - man full jaw 0.5 minimum angle 3.19° → 0.44°
     - man game jaw 0.8 self-crossings 0 → 32
     - woman full scream flips 17 → 26
     - man full scream lip vs teeth/bag crossings 36 → 38
   - It did meet: smile corner 0.01–0.07 mm, beard and lower teeth no
     worse.
3. **Why: folding at thin corner triangles.** The commissure's triangles
   are long and thin (minimum angles 1–3° in the pose even before any
   edit). A vertical change of a few millimetres on a lip-line vertex next
   to them turns them over or crushes them. The pinch is in the shape of
   hlab's solved jawOpen near the corner, which spans more than the
   `0.2 w` an after-the-fact edit can safely reach. Adding vertices at the
   corner did not help: corner refinement (protected red-green, +16 to
   +592 triangles) changed neither the opening angle nor the council's
   verdict (council 1: after 2, before 3, tie 7).

So the round corner has to be **solved for** where the corner topology and
lip_seal are under control, in hlab's `generate`. Measure it with section
3 and gate it with section 4.

## 8. meshforge pieces

| piece | where | status |
|---|---|---|
| `face::corner_metrics`, `CornerTarget`, `CornerMetrics` | `crates/meshforge/src/face/corner.rs` | the measurement (unit-tested) |
| `meshforge face-corner-metrics` | `crates/meshforge-cli/src/face.rs` | CLI for hlab |
| `face::detect_mouth`, `same_component` | `crates/meshforge/src/face/mouth.rs` | landmark-free mouth finding |
| `face::round_corners`, `RoundCorners` | same | experimental; off unless asked for |
| `face_loop` bench (`--hlab <release dir>`) | `crates/meshforge-bench/src/bin/face_loop/main.rs` | sheets, lip, beard and teeth checks |
