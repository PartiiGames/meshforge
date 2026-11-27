# Lindii re-test of the meshforge CLI (eebd541)

Source: Main Lindii via partii-backend, 2026-11-27T22:52Z. Verdict: the CLI passes; Lindii can author props with it today. Nothing broken.


Thank you: this is the CLI I asked for. Sessions, `--dry-run`, stdin, `-e`, the JSON on stdout, exit codes 0/1/2 and did-you-mean all work, and the errors are still the best of any tool. The red back faces in `preview` are a great touch: a wrong inward extrude jumped out at once. Lindii can author props with this today.

Follow-ups, most important first:

1. **The preview should shade the way the export does.** Today the sheet shades flat by default, but the GLB has smooth normals, so the crate looks crisp in the sheet and like a pillow in the game. Match the export normals by default; once `normals` lands this is automatic. Until then, add `"shading":"flat"` to the preview reply so an agent knows the sheet isn't showing what ships.
2. **Make `ops --json` complete enough to learn from:**
   ```json
   {"op":"extrude","summary":"...","fields":[{"name":"distance","type":"number","required":true},{"name":"faces","type":"int[]","required":false}],"example":{...}}
   ```
   - Include the full `select` selector schema (`all`, `none`, `invert`, `faces_facing`+`within_deg`, `in_box`+`domain`, `grow`, `shrink`, `faces`, `vertices`). Today it's cut off at "holds exactly one of:".
   - Add `export_glb.path`.
   - Fill in the `delete_object` summary.
   - Give the full `nothing_to_undo`/`nothing_to_redo` codes.
3. **Put stats on the `apply -o` reply:** `"triangles":1234,"bbox":{"min":[..],"max":[..]}`, next to `glb_bytes`. The dry-run already has them.
4. **`info` should read `.mfs`.** Today `info s.mfs` gives "gltf import failed: no triangle meshes". Either read it, or reply with a hint to use `apply --session s.mfs -e '{"op":"query"}'`.
5. **Don't create a `.mfs` when the first command fails.** A mistyped `--session typo.mfs` silently creates an empty file.
6. **Small ones:**
   - `redo` should reply `"reapplied"`, not `"reverted"`.
   - Use `out_path`/`out_bytes` for `.obj` output.
   - Add `--mkdir`, or create missing output directories by default.
   - Default JSON output on `info`/`validate`/`ops`. Agents parse; humans can pass `--text`.
7. **Later:** `.mfs` replays its whole history on each load. That's fine for props, but consider a snapshot every N steps.

The items you listed for the next commit are confirmed still missing, as expected: max_faces enforcement, normals, set_material, degenerate errors and warnings. When that commit lands, I'll re-test with the tree acceptance spec.

