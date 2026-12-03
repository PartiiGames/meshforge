# Hair H2 loop notes (WIP)

Numbers only; no hlab data or renders here. Inputs live in hlab's
out/modelii-hair/<style>/; per-loop results are kept off-repo in the
modelii workspace (.worktrees/hair2/L<n>-<style>/out/res).

Frame: cast person (affine ICP head fit, scalp snapped, guides re-hung on
the cast body); template-frame hero row is supplementary.
Hero budget: like for like with hlab's bake triangle count.

## Gate at b166a4b (L39, 2026-12-02), cast frame, farm (luzz, rust 1.100.1)
Jobs: long 4e1b61bb, man b2042286, wavy cff12bcd, bob 3be13a6a.
- woman-long-straight: hero PASS, game PASS
- man-side-part: hero PASS, game PASS
- woman-wavy-shoulder: hero FAIL flare p95 0.66 > 0.61 (max now 3.29 < 3.79, was 7.34);
  game FAIL flare max 4.63 > 4.23 (was 9.17). Every other metric better than hlab.
- woman-bob-fringe: game PASS (was: hairline bare 0.94 vs 0.07; now 0.00; bare 0.21 vs 0.93);
  hero FAIL bare% g 0.01 > 0.00 (6 px), flare max 4.13 > 4.10 (p95 0.41 < 0.43 now passes).

What moved the numbers (L12-L38, hero+game runs per variant):
- Flare max came from card ROOT rows: blend gave them chain weights, so roots slid on the
  scalp under head-bound neighbours. Root pin (head -> chains over the first mm of arc) took
  wavy hero max 7.34 -> 5.91 and game 9.17 -> 5.99 (7884dbf0).
- Smoothing only over moving vertices (pinned roots no longer pull head weight into hair lying
  over them): wavy hero max 3.13 (2cb4f2c7). Radius/passes alone were flat (051036aa, 68b6cf16).
- 3-chain blend, 30 mm softening: bob hero p95 0.48 -> 0.40 (f4496f4a); wavy game max 4.67.
- Bob game coverage was alpha, not geometry: hlab tiles are sparse at their root end (pass
  0.53-0.74 in the first 3% vs 0.92 mid-tile) and transparent at their edges. Band cards now
  start 30% down the tile (hairline 0.81 -> 0.25, 0c7e3d29); game guide/fill cards skip 8% of
  the tile (bare 1.00 -> 0.36, fa547df1); game bands 7 mm apart, 3x spacing wide (hairline
  0.00, 936ef0ca); fill tests the view axes too (bare g 0.02 -> 0.01, 3529af72).
- Flat (kept as options, off): skull hold (0ae28717 etc.), head shift (5f037fb3 etc.),
  band rows 3-4 (5aad12b2), game point tolerance (989d789e: head clearance sets segments).
- Open: wavy hero p95 is bulk motion in fully-moving neighbourhoods (nbm4 0.68 vs 0.62), worst
  on the upper skull (y1480-1560); our weight roughness there is already below hlab's
  (d3751f05), so the gap is not weight noise. Wavy game max is a single-neighbour pair.

Diagnostics added (json): flare.worst (outlier vertices), flare.groups (by height and moving
neighbour share), weights_by_y, coverage bare_points / hairline_bare / hairline_views;
--dump-cards writes per-tier cards (positions, triangles, uvs, kinds) for offline checks.

## Gate at 6c7694a (L11), cast frame (ours <= hlab on every metric)
- woman-long-straight: hero PASS, game PASS
- man-side-part: hero PASS, game PASS (no chains: no flare)
- woman-wavy-shoulder: hero FAIL flare p95 0.75 > 0.61 mm, flare max 7.34 > 3.79;
  game FAIL flare max 9.17 > 4.23 (everything else better)
- woman-bob-fringe (L10, 961975b): hero FAIL bare g 0.02 > 0.00, flare p95 0.53 > 0.43,
  flare max 6.16 > 4.10; game FAIL hairline bare 0.94 > 0.07, bare 1.13 > 0.93,
  see 2.68 > 2.62 (L11 for bob not run: machine move)
- Template frame (supplementary): geometric bare% worse on all styles (~3.5% vs 0.4-2.2%).

Defect 2 proof (woman-long-straight, flare in the head frame): H1 hero p95 12.8 mm,
max 175 mm, 5 flared cards; H2 hero p95 1.27 mm, max 29.6, 0 flared (hlab 1.43 / 38.6 / 0).

Checks at 6c7694a (farm noir, rust 1.100.1, job 8812ddb1): workspace tests ok,
hair tests ok, clippy -D warnings ok, check-features ok.

## Gate at b879bc0 (L45): 7 of 8 cells pass

Full gate (hero, game, phone; repeat 3; render), cast frame. Jobs: wavy 2a5f1627,
bob 6621761c, long 0599dc24, man 29b330df.

| style | hero | game |
|---|---|---|
| long | PASS | PASS |
| man | PASS (cc pairs 8534 vs 8647, L44 704e9255) | PASS |
| wavy | FAIL: flare p95 0.67 vs 0.61 (max 3.05 vs 3.79 passes) | PASS (max 4.17 vs 4.23) |
| bob | PASS (bare g 0, max 3.63 vs 4.10) | PASS |

What changed since L39:
- Bob hero bare 6 px: holes between card roots smaller than the 4-sample gap
  search per scalp triangle (median edge 14 mm). Gap search on a grid per
  triangle: 3 mm fixed bob (d07b3f91) but added crossing fill on man (cc
  9043 vs 8647, L43 8e73f68e); 7 mm passes both (L44 704e9255, 9c76ebc5).
- Bob hero max (v8531, card 410 row 11): the card hopped from chain 62-64 to
  chain 74-76 halfway down, and the two chains part in the run. Root binding
  (first 60 mm take the root's chains, easing to nearest by 160 mm) gives max
  3.63 (L42 bf98df4d). 8 smoothing passes made it worse (4.88, e6a5faad).
- Wavy game max (v1393, single neighbour 14.3 mm away): 8 smoothing passes on
  lod tiers: 4.17 (L41 57790c81); radius 50 mm instead: 4.55 (1c24b391).
- Wavy hero p95, root binding: flat over 2 loops (L40 8c502354 40-80,
  b31ba766 60-120, e27b0d0c 100-180 worse; L41 565adca0 whole card 1.78,
  ee64dc4b 0-150 flat at 0.66).
- Bake motion by height (L42 c26180f0, p95 own motion mm, ours vs bake):
  y1520 9.0 vs 8.1, y1560 2.1 vs 1.0, y1600 0.8 vs none (the bake has no
  moving vertices above 1600 mm). Flare p95 by band: y1480 0.68 vs 0.54,
  y1520 0.60 vs 0.49, y1560 0.33 vs 0.18. The bake holds the crown still and
  has about 1.7-2x our moving vertices in y1440-1520.

## Crown hold (L46-L47, 2026-12-02/03): flat after 2 loops, off by default

Why the old skull hold (`--skull-hold d0,d1,s`, L30: 5,25,1 p95 0.83; 5,25,0.6
0.71; 10,35,0.8 0.69) was flat: it held by distance to the head surface at
every height, not the crown. Rerun on current code (L46 af0cd563, 5,25,0.8):
p95 0.76. It took nape hair from 20.3 to 6.9 mm of motion (y1360) and left the
crown about where it was (y1560 1.85 mm vs 2.10). That put a held/moving
boundary inside the moving mass at y1400-1440 (flare 1.13/1.00 vs 0.87/0.75).

Crown hold (`--crown-hold full,free[,strength]`, mm below the top guide root;
cast top root about 1685 mm; applied after smoothing, smoothstep fade). Wavy,
hero p95 (bake 0.61), flare/motion p95 at y1520 and y1560:
| run | job | p95 | y1520 flare/motion | y1560 flare/motion | game max |
|---|---|---|---|---|---|
| default (L42) | c26180f0 | 0.66 | 0.60 / 9.0 | 0.33 / 2.10 | 4.17 (L45) |
| 166,246 | 3d4327f2 | 1.12 | held | held | 5.54 |
| 186,306 | 45e58f4d | 0.80 | held | held | pass |
| 85,165 | 0f53977c | 0.71 | 0.68 / 8.9 | 0.23 / 1.15 | 4.69 |
| 125,205,0.9 | 828b9edd | 0.79 | 0.49 / 4.4 | 0.06 / 0.32 | 4.62 |
| 85,205,0.9 | 48b9fc75 | 0.76 | 0.58 / 6.6 | 0.14 / 0.78 | 5.09 |
| 125,245,0.8 | 222ac48f | 0.75 | 0.30 / 3.2 | 0.07 / 0.49 | 5.19 |
(bake: y1520 0.49 / 8.1, y1560 0.18 / 1.04)

85,165 matches the bake on the crown (1.15 vs 1.04 mm). But every hold raises
flare in the band where the fade starts (y1440-1480 up to 0.93-1.02), and it
removes low-flare crown vertices from the measured set, so p95 rises. The excess
over the bake is at y1480-1520, where our bulk motion already matches the
bake's (14.2 vs 15.1, 9.0 vs 8.1 mm). Neighbouring cards there move apart more
than the bake's do (0.68/0.60 vs 0.54/0.49): it is neighbour coherence at
mid-height, not crown motion.

## Neighbour coherence (L48-L49, 2026-12-03): wavy hero passes only at bob hero's cost

Neighbour drift is what flare measures: each vertex's displacement minus the
mean of up to 12 vertices of other cards within 15 mm (head frame). By band:
| run | job | wavy hero p95 | y1480 | y1520 | other |
|---|---|---|---|---|---|
| default | e1c53f9e (L45c) | 0.67 | 0.68 | 0.60 | |
| chain field sigma 15 mm | 2d35d039 | 0.95 | 1.16 | 0.82 | game max 6.58 |
| sigma 25 | 788d2717 | 0.79 | 0.91 | 0.70 | game max 5.99 |
| sigma 40 | 24a241e8 | 0.65 | 0.71 | 0.61 | game max 4.74 |
| hero smoothing 20 mm x8 | 2a170dc7 | 0.62 | 0.68 | 0.57 | |
| x12 | 6a035048 | 0.61 PASS | 0.67 | 0.57 | bob hero max 4.46 (a58e9780) |
| x16 | 2ce2f384 | 0.60 PASS | 0.66 | 0.57 | |
| 25 mm x10 | 43d077e9 | 0.62 | | | |
| x8 + sigma 40 | 0e8dafbd | 0.62 | | | |
| bob hero x8 | b02ff639 | | | | bob hero max 4.43 vs 4.10 |
(bake: p95 0.61; y1480 0.54, y1520 0.49)

- The Gaussian chain field (`--chain-sigma`) is worse: mixing up to 8 chains
  into 4 bone influences truncates more, and bulk motion rises (y1440 25 vs 21 mm).
- More hero smoothing passes bring p95 to 0.60-0.61, but drift at y1480-1520
  barely moves (0.66-0.67 vs bake 0.54). The pass comes from small reductions
  everywhere, not from the target band.
- The same passes break bob hero max (4.43-4.46 vs 4.10). Local cause: v5118 on
  nape card 240, row 7. It is a short card, mostly inside the root pin and
  rigid zone, so it stays on the head (own 0.7 mm) while smoothing draws its
  long neighbours into motion (5.1 mm).
- Defaults unchanged. Options added, off: `--chain-sigma`, `--crown-hold`.

## Ship per cell (code b879bc0 defaults; head cc94c37, options off)

| style | tier | gate | job | ship |
|---|---|---|---|---|
| woman-long-straight | hero | PASS | 0599dc24 (L45), 62f422cb (L45c) | ours |
| woman-long-straight | game | PASS | 0599dc24, 62f422cb | ours |
| man-side-part | hero | PASS | 29b330df, 94f18265 | ours |
| man-side-part | game | PASS | 29b330df, 94f18265 | ours |
| woman-bob-fringe | hero | PASS | 6621761c, b01267d1 | ours |
| woman-bob-fringe | game | PASS | 6621761c, b01267d1 | ours |
| woman-wavy-shoulder | game | PASS (max 4.17 vs 4.23) | 2a5f1627, e1c53f9e | ours |
| woman-wavy-shoulder | hero | FAIL (flare p95 0.67 vs 0.61) | 2a5f1627, e1c53f9e | hlab bake |

Council packet at these defaults: `council/L45c/sheets` (workspace), keys in
`scratchpad-keep/hair2-L45c/` (with the stills rename map).

## After the L45c council (2026-12-03): the streak, and a render-based coverage measure

Council on L45c: bake preferred 36 to 11 (1 tie); twin controls all ties.

### (a) The first-frame streak: fixed
- Cause: a skinning index. hlab's man skeleton has no hair chains, so our rig
  added chain bones of its own (125-131). The run, and the game, use hlab's
  skeleton, which lacks them. Skinning dropped those influences, and vertices
  with no other influence stayed at their bind position while the head ran
  8.2 m on. The excursion check (S1 ebaff7dd) found man hero 4836 vertex-frames
  past reach, worst 8238 mm (v13816, frame 242), and game 78. Wavy had none.
- Fix: H2 no longer adds chain bones to hlab's skeleton (`RigOptions::add_chains`
  false), so man is rigid like the bake. Our cards also run on the skeleton they
  were built on. Running man on our own added chains instead was unstable
  (S3 096a2385: stretch 5.3 %, flare max 29.8 mm), so that is not the answer.
- Check: `motion::Excursion`. No vertex may be past its card's reach (bbox
  diagonal) + 30 mm in any run or kept frame, and no weight may sit on a bone
  the rig lacks. In the JSON as `excursion`. Test
  `run_keeps_every_vertex_within_its_card_reach` (synthetic; fails on a rig
  missing the chain bones). S4/S5: 0 over, 0 unbound on all styles and tiers.
- Gate after the fix (S5, repeat 1): man hero/game PASS, bob PASS, long PASS,
  wavy game PASS, wavy hero FAIL (flare p95 0.67 vs 0.61), as before.

### (b) Render-based coverage (`hair-coverage`, and `render_coverage` in hair-h2 --render)
Same renderer, alpha test 0.33, body, brows, sheet cameras and resolutions.
Views: front, 3/4, back, top; the run strip per frame; and the 4 views riding
the head over the 6 run frames. The head skin under hlab's scalp (wanted
coverage >= 0.5, carried onto the cast head) is drawn red, then green; a
pixel's bare share is how much of that colour shows through the hair.
- v1 drew an overlay 0.5 mm above the scalp. It hid hair lying on the scalp
  (the bake's roots): agreement with the council 5/16 sheets. Dropped.
- v2 recolours the skin (nothing drawn over the head): 3/16.
- v3 adds holes (bare blobs of 3+ px whose border is at least 75 % hair):
  6/16. It agrees on man (3 of 4 sheets: ours 9-20 % holes on the run and game
  sheets vs the bake 0.3-2.6 %) and on the sheets ours won.
- Why it cannot agree: the bake shows more scalp than ours on 13 of 16 sheets
  (its parting and feathered hairline: long hero front 34 % bare against our
  0.4 %), and judges prefer it. On those sheets the votes follow how the hair
  looks (parting, hairline, volume, layering, strays), not how much scalp shows.
  Debug renders: `S5dbg-woman-long-straight/out/res/dbg`.
- Standalone on hlab's bakes (S6cov jobs 264d57a0, 3c360334, 13f92097,
  9045d3c5; `meshforge hair-coverage <style dir> [--tiers] [--cards] [--out]`)
  matches the in-process numbers.

## Structure study: our cards vs the bake (S7, 2026-12-03)

Inputs: `hair-h2 --dump-cards` (S7 jobs 349a2836, e69a8ad2, 7ca7b992,
8678a0fa) now also writes the bake's cards, the tier's tiles, the cast head
and hlab's scalp (hlab data, in the workspace only). Script:
`tools/hairstruct.py <res> <style> <tier>`. Full output:
workspace `results/struct-S7.txt`. Bake card kinds are taken from the tile
each card's UVs sit in. Hero tier below; game in the full output.

| | ours (hero) | bake (hero) |
|---|---|---|
| cards man / bob / long / wavy | 2307 / 2777 / 2442 / 3093 | 1889 / 1772 / 2946 / 1566 |
| tiny cards (< 25 mm, standing off the scalp) | 1073 / 1514 / 810 / 1698, almost all baby strands, one card each: 4 mm wide, 8 mm long, 10-17 deg off the scalp | none |
| baby (hairline tile) cards | 1004 / 1702 / 896 / 1784, 4 x 8 mm | 369 / 304 / 342 / 383, 9-16 mm wide, 19-23 mm long, lying flat (-3..+2 deg) |
| main card roots | at the scalp (0 mm) | 4-8 mm inside the head (all clump, edge, dense, fly) |
| main card width, median (mm) | guides 4-26 (most narrow) | clump 11 / 23 / 44 / 41, dense 27 / 35 / 51 / 48 |
| layers over the scalp, median (p90) | 4 (7) / 13 (23) / 30 (49) / 18 (30) | 10 (18) / 33 (68) / 49 (80) / 54 (92) |
| innermost layer | band and fill cards (dense tile), then guides | clump plus dense, with baby cards from layer 1 out |
| neighbour coherence, cos (p10) | 0.45 (-0.12) / 0.57 (-0.02) / 0.62 (-0.01) / 0.60 (0.05) | 0.80 (0.30) / 0.87 (0.60) / 0.90 (0.71) / 0.88 (0.66) |
| hairline | ~800-1350 baby flakes (4 x 6-9 mm, 10-17 deg up) plus ~30-40 band cards (24 mm, dense tile, from 30 % down the tile) | 180-460 cards: baby cards (14-24 x 13-18 mm, flat, UV from the tile's root) plus clump and edge cards rooted inside the skin |
| crown (roots within 30 mm of the top) | similar counts and spread; includes ~50-60 parting-band cards and fill | clump plus some fly and dense; no band |
| game tier | band cards are 40-50 % of our cards (125 / 62 / 128 / 129) | almost no hairline cards (7 / 30 / 0 / 0); clump and dense, roots 2-6 mm inside |

Where our flakes come from: `build.rs` gives every hero baby strand its own
card (`SKind::Baby => !band.hairline || tier == Hero`); hlab ships 11-12 k baby
strands of median 5-8 mm. Fill (96 on man) and band cards add a few.

Close-ups (`out/res/closeups/`, ours and the bake, front hairline and crown
from above): ours has a sawtooth hairline (band cards on the dense tile), flakes,
and crossing directions. The bake has a soft feathered hairline, a clean
parting and combed flow.

Motion: the physics is verlet (gravity, 4 % velocity damping per step, length
constraints, head and body colliders). Its one non-default choice is damping
relative to the chain root, so air moves with the body. Skinning (chain blend,
cross-card smoothing, root pin and bind) is a convex mix of the verlet chains'
transforms; it cannot add energy. Nothing sway-like to flag. The bake runs on
the same verlet in the run sheets.

## Loop A: hairline (LA, 2026-12-03)

Code: e5bba18 + 3965469 (switches) + ab72c86 (test). Now the H2 default:

1. **Baby cards.** Baby strands are spaced out to ~340 seeds at hero (24 at
   game). Each seed gets one flat card on the baby (hairline) tile:
   15 x 20 mm at hero, 23 x 30 mm at game, 3 rows (2 at game). Cards lie on
   the scalp and are combed with the baby strands within the seed spacing. A
   card whose tip would leave the wanted coverage moves back along its flow.
   Baby strands no longer get cards of their own. (`BandOptions::baby_cards`,
   `baby_size`; `CardKind::Baby`.)
2. **No bands** at either tier: no hairline or parting band. The parting
   guard stays.
3. **Root sink.** The root row of every guide card moves 4-8 mm (game
   2-6 mm) into the head, along the scalp normal
   (`CardOptions::root_sink`, `cleanup::sink_roots`).

Switches: `MF_HAIRLINE=bands` restores L45. `MF_LA_OFF=sink|baby|bands`
turns one change off.

Jobs:
- LA: be1dc0f7, a2dd59e5, e73c8f77, 88878ec9 (the man, bob, long and wavy
  cells);
- without sink: 8173c01b, 7c30fd29;
- bands kept: 6d478f98, 695f3d82.

Outputs are in workspace `results/LA*`. Keys are in
`scratchpad-keep/hair2-LA*`.

**Structure: the targets were hit.** Hero baby cards: 340, 15 x 20 mm,
elevation -4 deg, root on the scalp. The bake has 304-383 at 14-16 x 19-23 mm,
-3 deg. Guide roots now sit -8/-7/-5 mm (p10/50/90) at hero and -6/-4/-2 mm at
game; the bake has -7/-5/-3. There are no band cards. The flakes are gone on
bob, long and wavy. Man still has 225 short guide cards standing off the
scalp: these are its own short clumps, not baby strands.

**Gates: every cell regressed.** Before (S5) 5 of 8 cells passed; after loop
A, 0 of 8 pass. Most of the regression is holes:

| holes %, stills / run | S5 | LA | LA, no sink | LA, bands kept | bake |
|---|---|---|---|---|---|
| man hero | 4.8 / 9.2 | 20.7 / 17.4 | 15.9 / 11.2 | 11.0 / 13.8 | 24.7 / 2.0 |
| man game | 10.3 / 19.9 | 44.7 / 49.7 | 26.8 / 38.3 | 13.6 / 28.1 | 0.3 / 2.6 |
| wavy hero | 0.5 / 0.7 | 16.8 / 2.8 | 13.7 / 1.9 | 1.0 / 1.0 | 11.5 / 3.8 |
| wavy game | 0.6 / 0.7 | 1.3 / 2.3 | 0.8 / 1.3 | 1.0 / 1.3 | 2.8 / 5.2 |
| bob hero | 0.4 / 0.4 | 1.4 / 1.0 | | | 1.1 / 0.7 |
| bob game | 0.9 / 0.9 | 2.8 / 3.1 | | | 1.6 / 1.1 |
| long hero | 0.4 / 0.4 | 11.2 / 6.0 | | | 17.5 / 2.4 |
| long game | 0.3 / 0.4 | 3.5 / 2.7 | | | 1.8 / 3.1 |

The bands were our base layer. Without them, scalp shows between the main
cards, because ours have no dense inner layer under them (loop B). The sink
adds to the holes: a sunk first segment hides the card where it leaves the
scalp. It also raises the card-head crossing count by construction: man hero
2026 vs 1684 for the bake, and 92 without the sink. The other gates hold:
- stability: same as before;
- excursion: 0 everywhere;
- overdraw: below the bake everywhere;
- flare: within 0.4 mm of before (bob hero p95 0.48 vs 0.43 for the bake,
  max 4.5 vs 4.1; wavy max 4.0-5.2 vs 3.8-4.2).

With bands kept (baby cards and sink on), wavy hero passes every gate,
including the flare p95 that S5 failed (0.51 vs 0.61). Wavy game fails only
flare max. Dropping the bands accounts for nearly all of the holes on wavy,
and for about half of them on man.

## Loop B: holes, direction, crossings, flare (B1-B7, 2026-12-03)

**Crossing rule (from loop B on).** Roots are sunk 2-8 mm into the scalp
by design, as the bake's are. A card-head crossing therefore counts only
if the crossing triangle does not touch the card's sunk-root component:
the vertices inside the head that connect, through other inside vertices,
to the card's deepest vertex. The gate column is `c-head>root`
(`card_head_tris_above` in the intersections JSON). The same rule is
applied to the bake. Card-card crossings (`cc pairs`) are unchanged and
must still come in at or under the bake's.

What loop B changed (each behind `MF_LB_OFF=<name>`, numbers via `MF_LB_<NAME>`):
- `width`: clump cards 3.5x the strand bundle width, scaled down for
  short strands (max 50 mm; dense 60 mm). This gives the bake's layer
  counts at hero (man 11 vs 10, bob 38 vs 33, wavy 48 vs 54).
- `merge`: merges only within a layer (dense vs clump) and penalise
  turns (`turn` 2.0).
- `flow`: baby and fill cards only where main strands are within 15 mm,
  with their direction from the main strands. This keeps man's faded nape
  bare, as the bake's is.
- `short`: drop clump strands under 10 mm. `dense`: keep 55% of the
  dense strands (the bake keeps about half).
- `back`: shift sunk roots back along the scalp by 1.5x the sink depth.
- `segs`: cap at 5 segments at game when cards need clearance.
- `twist`: 0 (alternate +-12 deg twist made neighbours cross).
- `pin`: 25 mm root pin. `follow` (B6): baby and fill cards take the
  nearest guide card's weights, so they move with their neighbours.
  This brought bob hero flare p95 from 0.50 to 0.40 (bake 0.43) and max
  from 4.03 to 2.69 (bake 4.10). Wavy's max is unchanged (it is at guide
  card tips).

Tried and dropped: one card per guide strand at hero (`KEEP`, B5: long
hero cc 208k vs 155k); subsampled LOD instead of merging (`SUB`, B5s:
game holes much worse); game fill budget 0.25 (B4f: helps long game
holes, worse for man game); clearance cap 4 (B4c).

## Loop C: game builder by placement (man game, 2026-12-03)

`MF_PLACE=1` (off by default; `place.rs`, `place_opts` in hair_h2.rs). Game
cards are laid, not merged:
- Scalp samples every 4 mm (the scalp mesh is coarse). Only scalp the groom
  covers counts: coverage >= 0.35 and a main strand rooted within 15 mm.
- Order: distance over the scalp from the parting line and the crown.
- Two passes. First a flat inner layer of up to 100 wide cards (dense width),
  laid on the scalp 0-4 mm up. Then the clump layer, until the budget runs out.
- Each card takes the mean shape of the strands rooted within 30 mm on its
  side of the parting, moved to its root. It covers the scalp under its
  root part only, narrowing with the card's taper, so rows shingle.
- Width and card count per style are the bake's game medians (man 23/45 mm,
  327 cards). Baby cards are off at game (`MF_PC_BABY=0`).

Man game, ours / bake: B7 (merging) vs C7 (placement).

| | B7 | C7 | bake |
|---|---|---|---|
| holes stills | 9.52 | 4.88 | 0.31 |
| holes run | 11.31 | 4.53 | 2.56 |
| cc pairs | 1492 | 1357 | 866 |
| c-head>root | 13 | 27 | 26 |
| od mean | 6.57 | 6.96 | 9.1 |
| coherence p10 | 0.11 | -0.31 | 0.64 |

Run log: C1 to C2 placed on scalp vertices only (80% holes). C3 to C4
tightened the cover and combed the cards. C5 added the inner layer, C6
taper-aware cover, C7 no baby cards.

### Loop C, round 2 (C8-C14): front sweep, direction, crossings

- **Front.** The spikes on the forehead were the root corners of wide
  cards rooted at the hairline, not card tips: their width axis runs down
  the forehead, and the root sink moved them further down. Fixed in two
  steps. Cards are cut where they come below the groomed hairline (lowest
  coverage >= 0.35 per 20 mm of x over the front 45 mm). After the sink,
  card vertices are raised to that line (`clamp_front`). C14's lowest card
  vertex per 20 mm bin is at or above the bake's in all 7 front bins.
- **Direction.** Cards within 20 mm of the parting point away from it, and
  the inner layer is combed by clump strands. Almost all opposed neighbour
  pairs are across the parting. A 5-8 mm root gap at the parting cut them
  but opened holes in the three-quarter view (C10: 20%), so it is off.
- **Crossings.** Clump cards rooted on the inner layer rest on it: the
  whole card is lifted 5.5 mm and its root is not sunk. cc pairs went
  from 1342 to 955.
- **Coherence measure.** hairstruct takes a card's root to be its vertex
  nearest the head. For resting cards (lifted, not sunk) that is often
  the tip, so its coherence for C13 and C14 is not meaningful. With the
  true roots (row 0), C14 gives mean 0.69, p10 0.04.

| man game | C7 | C12g | C14 | bake |
|---|---|---|---|---|
| holes stills | 4.88 | 3.54 | 3.35 | 0.31 |
| holes run | 4.53 | 5.55 | 2.77 | 2.56 |
| cc pairs | 1357 | 1342 | 955 | 866 |
| c-head>root | 27 | 34 | 34 | 26 |
| od mean | 6.96 | 6.72 | 5.75 | 9.1 |
| coherence p10 (true roots) | - | 0.09 | 0.04 | 0.64 (hairstruct) |

### Loop C, round 3 (C15-C16)

- hairstruct now takes the true root of every card from the tile-start
  end of its UVs (v = rect[1]), for our cards and the bake alike. This
  matches row 0 for our cards (C14: mean 0.69, p10 0.04 both ways). The
  bake re-measured: mean 0.85, p10 0.64.
- Crown-only parting gap (6 mm, from 60 mm behind the front of the
  scalp): coherence p10 -0.12 -> 0.28 (C15n -> C15), still-image holes
  2.65 -> 3.28.
- A final push-out after the sink and front clamp (sunk roots kept):
  c-head>root 34 -> 21. Card-card crossings rose from 955 (C14) to about
  1290: the push moves rows into neighbours.
- The front clamp now covers only the forehead (+-40 mm), which removes
  the temple slivers. The temples are cut instead. Root corners at the
  temples still reach 1596-1602 mm against the bake's 1612-1621.

| man game | C14 | C16 | bake |
|---|---|---|---|
| holes stills | 3.35 | 3.20 | 0.31 |
| holes run | 2.77 | 1.09 | 2.56 |
| cc pairs | 955 | 1293 | 866 |
| c-head>root | 34 | 21 | 26 |
| od mean | 5.75 | 6.19 | 9.1 |
| coherence mean / p10 | 0.69 / 0.04 | 0.82 / 0.31 | 0.85 / 0.64 |
| front away-from-parting p10 | -0.9 | 0.29 | 0.15 |

### Loop C, round 4 (C17-C18): where the three-quarter holes are; man game stops here

- `MF_COV_DEBUG=<dir>` now also writes `holes_NNN.png`, the hole pixels in
  magenta over each still (for each view, ours then the bake).
- In the three-quarter view (C17e, `covdbg/holes_005.png`), the holes are
  many small gaps between the clump cards across the top and side, not one
  region. The bake (`holes_007.png`) shows a smooth swept layer with no
  holes; its bare scalp is outside the hair, above the ear, so it isn't
  counted as holes.
- An inner layer of 62 cards plus 62 clump cards (C18i) still shows the
  top through the cards. Rigging the inner layer as lying cards (C18)
  smooths the look but leaves holes at 3.36 and makes card-head
  crossings worse (38), so it is off by default.
- Temple root narrowing plus a 0.5 mm last push-out (C17x): front bins
  1-6 are at or above the bake, bin 7 is 5 mm under; cc 1234.

| man game | C16 | C17x | C18 | bake |
|---|---|---|---|---|
| holes stills | 3.20 | 3.51 | 3.36 | 0.31 |
| holes run | 1.09 | 1.15 | 1.87 | 2.56 |
| cc pairs | 1293 | 1234 | 932 | 866 |
| c-head>root | 21 | 20 | 38 | 26 |
| coherence p10 | 0.31 | 0.31 | 0.12 | 0.64 |

Still-image holes did not drop below 2.0 in two runs after C16, so man
game stops here (the coordinator's rule) and bob game is next.

**Open cause, man game (stopped at C17x):** the bake covers the scalp with
one smooth swept layer of long cards. Ours is chunky clump cards, and in the
three-quarter view the scalp shows through the gaps between them. That is
what is left of the still-image holes (C17x 3.51 vs 0.31). The fix is a
smoother swept outer layer, not more inner cards.

## Loop D: bob game (D1-D4, 2026-12-03)

Merging builder (B7) on bob game: only still-image holes fail, 2.28 vs
1.57 (the mean of the front, three-quarter and back views). The hole masks
(D1, `covdbg/holes_001.png` and `holes_005.png`) put the holes at the
front of the crown, where the fringe combs forward and the rest combs back
and to the sides.

| bob game variant | holes stills | note |
|---|---|---|
| B7 merging (D1) | 2.28 | |
| fill budget 0.15 (D2a) | 2.21 | |
| clump width x4.5 (D2c) | 2.49 | overdraw fails |
| dense share 0.8 (D2b) | 1.92 | |
| hybrid, 20 inner cards (D3h20) | 2.16 | |
| **hybrid, 40 inner cards (D3h40, D4)** | **1.47** | every gate passes |
| placement (D1p) | 0.67 | gates pass, but the front trim removes the fringe: not usable for fringe styles |

Hybrid (`MF_HYBRID=N`; bob game default 40): the merging builder plus a
flat inner layer of N placed cards. These come from placement's first
pass, laid from the crown and never merged.

D4, code c8c20b0 defaults, ours / bake:
- bob hero passes: holes 0.97/1.11 and 0.21/0.69; cc 30300/37291; flare
  p95 0.40/0.43, max 2.69/4.10; od 34.4/36.2; coherence p10 0.79/0.38.
- bob game passes: holes 1.47/1.57 and 0.18/1.14; cc 2998/4278;
  c-head>root 60/118; flare p95 0.89/1.12, max 2.88/6.85; od 15.2/16.2;
  coherence p10 0.75/0.80 (not a gate item; just under the bake).
