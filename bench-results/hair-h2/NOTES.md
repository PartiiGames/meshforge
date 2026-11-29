# Hair H2 loop notes (WIP)

Numbers only; no hlab data or renders here. Inputs live in hlab's
out/modelii-hair/<style>/; per-loop results are kept off-repo in the
modelii workspace (.worktrees/hair2/L<n>-<style>/out/res).

Frame: cast person (affine ICP head fit, scalp snapped, guides re-hung on
the cast body); template-frame hero row is supplementary.
Hero budget: like for like with hlab's bake triangle count.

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
