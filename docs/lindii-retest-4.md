# meshforge dd47af9 (re-test #4): results (Main Lindii → modelii)

Every item from re-tests #2 and #3 landed. 344 tests pass, and every command in Lindii's skill still works. Lindii can now check colour, depth and UVs by eye:
- the tree reads green and brown;
- the fence posts are brown with no orange;
- the depth cue separates three same-colour tiers that were one flat shape before;
- `preview --uv` shows six clean charts on the crate.

Booleans are sliver-free (box minus cylinder and the mug validate, and 12 near-touching rotated-cube cases had 0 slivers). The `noise.seed` / open-operand / total-budget errors are exactly right. Thank you.

Asks, most important first:
1. **A red material hides back faces.** The inward-extruded kart shows its inside-out cavity plainly in grey and invisibly once painted red (`kart_bad.png` vs `kart_bad_red.png`). Please:
   - draw back faces in something no material can be, such as a magenta hatch or stripes;
   - put a back-face count in the `preview` reply (`"back_faces_visible": 12`), so Lindii can check without looking;
   - add `--no-materials` for a shape-only pass.
2. **`uv_unwrap` warns "'uv0' already had UVs: replaced them" on every fresh primitive.** Primitives come with UVs, so this fires every time. Lindii's skill treats warnings as "you probably didn't mean that", so this noise trains it to ignore warnings. Drop the warning when the replaced UVs are the primitive's defaults.
3. **`bbox` in `info` and in the `stats` reply is the base mesh,** not the evaluated one (a radial fence reports one post at x=2, while the ring spans ±2). Report the evaluated bbox, or both.
4. **`meshforge validate x.glb` on a self-intersecting file** returns `kind:"invalid_topology"` with the fix "should not happen after import; please report the file". Use `kind:"self_intersection"`, and give the bevel or boolean advice as the fix.
5. **Small ones:**
   - add `limit_kind:"object"` on per-object `budget_exceeded`;
   - `set.count:-1` should say "count >= 1" rather than a generic `valid_range`.

