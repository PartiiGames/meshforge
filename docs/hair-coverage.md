# `meshforge hair-coverage`: bare scalp in hair-card bakes

Renders a hair-card bake on its cast person the way the council sheets show
it and measures how much scalp shows through: per still view, per run frame,
and the holes between cards. Any card set can be measured: the bake already
in the style's GLBs, or a cards file of your own.

```
meshforge hair-coverage <style dir> [--tiers hero,game] [--cards FILE] [--out FILE] [--debug-dir DIR]
```

- `<style dir>`: one style folder (below). Its name is the `style` in the output.
- `--tiers`: `hero`, `game` or both (default `hero,game`).
- `--cards FILE`: measure these cards instead of the tier's bake (JSON:
  `positions` in mm, `triangles`, `uvs` one per position, optional `weights`
  as `[[bone, w], ...]` per vertex on the style's skeleton). They are drawn
  with the tier's atlas. Without weights the run frames are skipped.
- `--out FILE`: write the JSON report there (it is printed either way).
- `--debug-dir DIR`: per still view, `cov_NNN.png` (the render with the scalp
  drawn red under the hair) and `holes_NNN.png` (the same, hole pixels in
  magenta). Numbered in measuring order: per tier as given, views front,
  three-quarter, back, top (hero,game gives 000-003 hero, 004-007 game).

## Input: the style folder

What hlab's hair export already writes; nothing else is read.

| File | Used for |
|---|---|
| `scalp.json` | the scalp, in the template frame: `positions` ([x,y,z] m), `triangles`, and the wanted coverage per vertex (`coverage`, else `hairline_coverage`). Triangles with mean coverage >= 0.5 are the scalp measured. `parting`, `parting_mask`, `parting_side` are not used. |
| `template_head.glb` | the head the scalp was made on: first primitive with material `skin`. Fitted to the cast head (affine ICP) to carry the scalp over. |
| `hero.glb` | the cast person: skin 0 (`skins[0].joints`, head bone `mixamorig:Head` or `Head`, neck, `hair_{k}_{i}` chains); `skin` primitives (1st body, 2nd head), optional `garments` (colours from `extras.hlab_parts` `mh_<asset>` ranges) and `eyes`; `groom` primitive with `TEXCOORD_0`, `JOINTS_0`, `WEIGHTS_0`, the `groom` range of `extras.hlab_parts` (brows from `groom_brows`), and its material's WebP `baseColorTexture` and `extras.hlab_groom` (`color`, `neutral_srgb`, brow `parts[0]`) for the tint. |
| `game.glb` | `--tiers game` only: `skin`, `clothes`, and `hair` (triangles with UVs in the top-left quarter of the map are the groom; the rest brows and lashes) with its WebP atlas. |
| `forge.log` | optional: the template eye point (`eyes [x y z]`), for the colliders. |
| `cast.spec.json` | optional: `skin.color`, `eyes.iris_color`, `clothing[].asset`/`parts[0]` colours. |

`guides.json`, `forge_asset.json` and `template_bake.glb` are not needed.

## Output

`{"style", "measure": "render coverage v3 ...", "tiers": {"hero": {...}, "game": {...}}}`.
Per tier:

- `stills`: per view (`front`, `three-quarter`, `back`, `top`): `scalp_px`
  (scalp pixels), `bare_pct` (mean bare share over them, %), `bare_px`
  (pixels at least half bare), `spots` (bare blobs of 3+ px), `largest`
  (biggest spot, px), `holes`, `hole_pct` (hole pixels, % of `scalp_px`).
- `stills_mean_bare_pct` (mean of the 4 views), `stills_spots`,
  `stills_sheet_hole_pct` (mean `hole_pct` of front, three-quarter, back).
- Run (6 frames of steady running, f132..f242 at 60 fps, the hair on its
  chains with gravity and collision): `run_strip` (per frame, behind at
  three-quarter, same fields plus `frame`), `run_strip_mean_bare_pct`,
  `run_strip_spots`, `run_strip_hole_pct`, `run_views` (the 4 still views
  riding with the head: `mean_bare_pct`, `max_bare_pct`, `spots`), and
  `run_excursion` (`over`: vertex-frames thrown more than 30 mm past their
  card's reach; `unbound`: vertices weighted to bones the skeleton lacks;
  both should be 0).
- `source`: the bake or the cards file.

**Bare vs hole (v3).** A scalp pixel is bare by how much of the scalp colour
still shows through the alpha-tested hair (cutoff 0.33). A *spot* is a
4-connected blob of 3+ bare pixels. A *hole* is a spot whose border is at
least 75 % hair: scalp seen between cards. Bare scalp at the edge of the hair
(a parting, a fade, a soft hairline) counts in `bare_pct` but not as a hole.

Deterministic: same inputs, same numbers. Use a release build; debug is slow.
