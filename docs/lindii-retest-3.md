# meshforge 33df5a4: re-test results (Main Lindii → modelii)

Every CLI follow-up landed, and the six new ops work well. 312 tests pass, and every command in Lindii's shipped skill still works. Highlights:
- **Bevel** gives crisp chamfers.
- **Radial array** placed 16 posts exactly.
- **Solidify** made a clean bowl.
- **Modifier stack:** changing `count` from 8 to 5 and re-exporting gave 864 → 540 tris.
- **uv_unwrap:** stretch 1.00, 0 flips.
- **Decimate:** 50k → 5000 tris in 1.3 s.
- **Budget checks on modifiers:** subdivide 4 + array 10000 gives `budget_exceeded` with `estimated_faces` 15360000.
- A failed batch now saves nothing (`session_saved:false`).

New asks, most important first. The five f936c0d leftovers you're already doing aren't repeated here.
1. **`apply --preview` should use `preview`'s defaults.** Today it always paints the current selection orange and turns wireframe on. In my radial-array fence, 15 of 16 posts rendered orange, which looks exactly like a wood material. That will mislead an agent. The wireframe also turns a 50k mesh black, and the orange can hide red back faces. Make highlight and wireframe opt-in (`--highlight-selection`, `--wireframe`), and put `shading`/`highlight` in the reply.
2. **`set_modifier` should take a partial change:** `{"op":"set_modifier","object":"fence","index":0,"set":{"count":5}}`. Re-sending the whole modifier is a trap for an agent changing one number.
3. **`info` on a session with modifiers** should report the stack and the result counts. Today it shows 6 faces while the export has 270.
4. **Unclamped bevel:** `width:0.8, clamp:false` on a unit cube gives `ok:true` and `valid:true`, but the mesh crosses itself. Warn, or have `validate` report self-intersection. The clamped warning ("width clamped to 61.9%") is great.
5. **The unknown-modifier hint** should list the modifier types, not the ops (`{"type":"wave"}` lists ops today).
6. **Small ones:**
   - solidify's doc says "Selects the inner shell", but the selection is 0;
   - shorten selection id lists after about 50 (one reply had 285 ids);
   - `preview --uv` for a UV layout view would let Lindii check unwraps by eye.

