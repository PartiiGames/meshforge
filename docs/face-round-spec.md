# FACE_ROUND: round open-mouth corners (spec)

Status: prototype in meshforge (`face::round_corners`), behind `FACE_ROUND`
(default off). This document is the deliverable: hlab implements the rule
inside its own `generate`; meshforge's edit of exported GLBs is only the
prototype that measured it.

Owner rule (Sterling): *open-mouth corners go OUT and round, not pinched.*
Judged on: a rounded corner at jawOpen 0.5, at 0.8 and at scream; no dark
wedge past the lip line; smile unchanged.

## 1. Where it runs

```
face.rs bake -> face_dt re-solve (ICT) -> features / muscles / beard / teeth /
mouth_hair -> lip_seal -> **FACE_ROUND** -> correctives -> export
```

- **After lip_seal.** The prototype edits exported GLBs, which already carry
  lip_seal's corner seal, so every number below was measured on top of it.
  Running before lip_seal is untested: lip_seal could pull the corner back
  into the V.
- **Before correctives and export**, so correctives, expressions, talk and
  livelink all see the rounded jawOpen.
- It edits the **jawOpen POSITION deltas only**. Rest positions, vertex
  order, normals, UVs, weights and every other target stay as they are.
  Expressions and talk that mix in jawOpen get their share through the mix:
  an expression with jawOpen weight `k` gets `k` times the correction.
- Head skin only. Teeth, gums, tongue, mouth bag, beard and mouth hair are
  never moved by it (a `movable` mask: the skin component that holds the lip
  corners).
- Off: `FACE_ROUND` unset or 0 gives byte-identical output.

## 2. Inputs

All in the bind pose, model units (metres):

| symbol | meaning |
|---|---|
| `P[v]` | rest position of vertex `v` |
| `D[v]` | jawOpen delta of `v` (after lip_seal) |
| `C0, C1` | the two lip-corner positions; `c0, c1` their vertex ids |
| `w` | mouth width, `|C0 - C1|` |
| `F` | face forward (unit) |
| `L` | lip-line (contact) vertex positions: the closed-lip seam |

Derived axes, per mouth: `U = normalize(F x (C0 - C1))` (up in the face
plane). Per corner `i`: `I = normalize((C[1-i] - C[i]) - ((C[1-i] - C[i]).U) U)`
(inward, horizontal in the face plane).

meshforge finds `L`, `C0`, `C1` itself (`face::detect_mouth`, lip contact by
the geodesic/euclidean ratio); hlab already knows its lip loop and corner
ids and should use those.

## 3. Selection

For each corner `i`:

- **Arm vertices** `A_i`: movable vertices with `0 < |P[v] - C_i| < R w`,
  `(P[v] - C_i).I > 0` (inward of the corner), and within `0.08 w` of some
  lip-line vertex. Default `R = 0.2`. These are the lip-line vertices and
  the first ring of the lip rim on both lips.
- **Corner vertices**: every movable vertex at exactly `C_i` (seam copies).
- **Skin vertices** `S_i`: other movable vertices with `|P[v] - C_i| < R w`
  (they only take a carried share, section 4.4).

Nothing outside `R w` of a corner changes.

## 4. The delta change

Work in the jawOpen pose: `Q[v] = P[v] + D[v]`.

### 4.1 Which lip, and how open

- Lip side of `v`: `s(v) = +1` if `(D[v] - D[c_i]).U >= 0` (moves up with
  the jaw relative to the corner: upper lip), else `-1`.
- Openness: `open_i = clamp(mean_{v in A_i} max(0, |(Q[v] - Q[c_i]).U| -
  |(P[v] - C_i).U|) / (o w), 0, 1)` with `o = 0.05`. Closed lips give 0 and
  the corner is skipped entirely.

### 4.2 Corner goes out

`shift_i = -I * e * w * open_i` with `e = 0.02`. Corner vertices get
`D'[v] = D[v] + shift_i`. Corner in the pose: `K_i = Q[c_i] + shift_i`.

### 4.3 The arc

For `v in A_i`: `r = Q[v] - K_i`, `x = r.I`, `y = r.U`.

- Arc reach `a = min(arc, 0.95 R) * w`, default `arc = 0.12`.
- Arc height per lip: `b_s = mean |y|` over arm vertices of that lip with
  `0.8 a < x < 1.25 a` (the lip's own height where the arc ends, so the arc
  meets the untouched lip line).
- Falloff of the corner shift: `t = clamp(|P[v] - C_i| / (R w), 0, 1)`,
  `f = (1 - t)^2`.
- If `0 < x < a` and `b_s` exists:
  `y* = s(v) * b_s * sqrt(1 - (1 - x/a)^2)` (quarter ellipse, vertical
  tangent at the corner), and
  `D'[v] = D[v] + U * (k * open_i * (y* - y)) + f * shift_i`, `k = FACE_ROUND`
  strength (0..1, default when on 0.8).
- Otherwise: `D'[v] = D[v] + f * shift_i`.

The depth (along `F`) and the horizontal position are not changed by the
arc: only the height of each lip-line vertex.

### 4.4 Carry into the lip skin

For `v in S_i`: find the changed vertex `u` (corner or arm) nearest to
`Q[v]` (open pose, so the two lips are told apart); `d = |Q[v] - Q[u]|`.
If `d < sp w` (`sp = 0.05`): `t = d / (sp w)`, `g = 1 - t^2 (3 - 2t)`,
`D'[v] = D[v] + g (D'[u] - D[u])`.

### 4.5 Bounds

- Moves only vertices within `R w = 0.2 w` of a corner; only the jawOpen
  target.
- Vertical change of a lip-line vertex is at most `k |y* - y| <= b_s`.
- Corner moves out at most `e w = 0.02 w` (about 1 mm on a 50 mm mouth).
- Smile carries jawOpen 0.08 on hlab's presets, so its corner moves about
  0.08 of the jaw-open change (measured below: about 0.1 mm).
- Closed lips (`open_i = 0`) and `k = 0`, `e = 0` change nothing.
- Deterministic: no randomness, fixed iteration order.

## 5. Reference implementation

`crates/meshforge/src/face/mouth.rs`: `RoundCorners` (defaults: `radius 0.2,
strength 0.8, out 0.02, open_at 0.05, arc 0.12, spread 0.05`) and
`round_corners(positions, mouth, &mut jaw_open_deltas, &opts, Some(&movable))`.
Unit test: `face::mouth::tests::round_corners_rounds_open_and_keeps_closed`.
Bench: `crates/meshforge-bench/src/bin/face_loop` (`FACE_ROUND=0.8`,
optional `FACE_ROUND_ARC`, `FACE_ROUND_OUT`, `FACE_ROUND_SPREAD`).

## 6. Metrics (definitions)

All at jaw 0.5, jaw 0.8 and scream unless stated, before vs after:

- **corner_opening_deg**: angle at the corner between the upper and lower
  lip-line arms, from old vertices 0.04-0.15 w inward of the corner (x >
  0.02 w). Higher is rounder.
- **corner_moved_mm**: corner vertex displacement, after vs before, per
  expression. Smile must stay about 0.
- **lip_self_crossings**: lip skin triangle pairs (within 0.6 w of the mouth
  centre, not sharing a vertex position) whose edges cross. Must not rise
  from the rounding (compare against the same mesh without rounding).
- **lip_teeth_bag_crossings**: lip skin triangles crossing teeth, bag or
  tongue triangles within 0.8 w. Must not rise.
- **beard_behind_skin** (man): beard vertices within 0.35 w of a corner
  whose signed distance to the nearest skin vertex, along its normal, is
  below -0.5 mm; plus the mean gap.
- **lower_lip_to_lower_teeth_mm**: closest lower-lip skin vertex (moved down
  by the pose, within 0.6 w of the centre) to teeth_lower.
- **gum_visible_by_band**: gum vertices (teeth parts with pink COLOR_0,
  r > 1.25 g) seen from the front through the opening, binned by lateral
  offset from the centre over the half width: [0, 1/4), [1/4, 2/4),
  [2/4, ...). No gum may show outside snarl's 1/4-2/4 band.
- Mesh quality: min angle, triangles under 10 degrees, flipped triangles.

## 7. Worked numbers

(filled from the loop that shows round corners; see section 8)

## 8. hlab tests to run with it

open_mouth_corners, open_mouth_round_corners, lip_seal, jaw_drift,
forged_mouth, face_identity_mouth/snarl, beard_follow.
