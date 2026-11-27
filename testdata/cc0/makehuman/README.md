# MakeHuman hm08 base body (CC0 1.0)

Public test body for `auto_weights` / `transfer_weights` and public CI.

**Nude body. Owner's rule:** never render, preview or export a body mesh from
this folder without the base layer (`shorts.obj` and `top.obj`) loaded with it.
Pure numeric tests that produce no image or file are fine without it.

## Source

- Repository: https://github.com/makehumancommunity/makehuman (official MakeHuman community repository)
- File: `makehuman/data/3dobjs/base.obj`, fetched 2026-11-27 from branch `master`
  (repository head `a8bc2d54ff0ac92e78ff71431b1023eda42bf482`; last commit touching the
  file `3c701a8e52f09e69922e8b598d23be2d7dfc49e3`, 2020-09-26).
  SHA-256 of `base.obj`: `8e761e6624b8f54536409135d1636da63b32486a90d4897f84e121d144f6fb4c`.
- Licence: CC0 1.0 Universal. The repository's `LICENSE.md` (section C, "The license for
  the bundled assets") states that the base mesh, proxies, targets, textures, clothes, poses
  and other graphical data are released under CC0 1.0; `base.obj` carries the same statement
  in its header ("explicitly released as CC0 in september 2020"). The CC0 text is copied
  here as `LICENSE-CC0.md` (the repository's `LICENSE.ASSETS.md`). Only assets were taken;
  no MakeHuman program code (AGPL) was read or used.

## Files

| File | What | Triangles |
|---|---|---|
| `base.obj` | Original, unmodified (decimetres; body plus helper geometry and `joint-*` helper cubes) | 18486 faces (mostly quads) |
| `body_full.obj` | `body` group only, triangulated, metres | 26756 |
| `body_game.obj` | `body` decimated (quadric edge collapse), metres | 15000 |
| `body_phone.obj` | `body` decimated, metres | 8000 |
| `shorts.obj` | Base-layer shorts cut from MakeHuman's `helper-tights` (a fitted bodysuit), metres | 812 |
| `top.obj` | Base-layer top cut from `helper-tights`, metres | 1316 |
| `skeleton.txt` | Mixamo-named joints, `name parent_index x y z`, metres | 88 joints |

All bodies are closed, edge-manifold, genus 0, Y up, facing +Z, in MakeHuman's
rest pose (arms down and forward, roughly an A-pose). Character left is +X.

The skeleton is our own Mixamo/hlab-style naming placed at the centroids of the
CC0 `joint-*` helper cubes in `base.obj` (MakeHuman's own rig file was not used).
It adds in-chain twist joints at limb midpoints (`LeftArm → LeftArmTwist →
LeftForeArm`, `LeftForeArm → LeftForeArmTwist → LeftHand`, and the same for
`UpLeg`/`Leg`), `Jaw` (pivot at `joint-mouth`, with a `Jaw_End` tip), `tongue00..03`, `LeftEye`/`RightEye`, and non-deforming
`Root`, `ik_foot_*`, `socket_hand_*`, `hand_*_weapon` joints to exercise the role
table. Finger joint 4 is 90% of the way from joint 3 to the fingertip helper, `Jaw_End` 85% of the way to the chin helper, and `ToeBase`/`Toe_End` are at the base/tip helpers of toes 2 and 3, so every end marker is inside the skin. Bind matrices are identity
rotations at these positions.

Regenerate with `python3 scripts/cc0-makehuman.py base.obj testdata/cc0/makehuman`
(deterministic, no dependencies).
