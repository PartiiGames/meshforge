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
