# meshforge preview page

A static page: the meshforge wasm session plus a three.js view. Paste a JSON
command (see `docs/command-api.md`), run it, and see the reply and the mesh
update. History with undo/redo, a wireframe toggle, selected faces drawn in
orange (selected vertices as points), click a face to select it
(shift-click adds), and per-command timing (wasm apply + buffer update) in
the corner.

```sh
scripts/build-wasm.sh            # builds web/pkg (gitignored)
python3 -m http.server -d web    # any static server; open /index.html
```

three.js 0.170.0 (MIT) is loaded from cdn.jsdelivr.net, pinned in the
import map in `index.html`. Edits never rebuild the scene: each object keeps
one `BufferGeometry`, whose attributes are rewritten in place (or replaced
when their size changes).

Tests:

* `node --test web/test/*.test.mjs`: the page's pure logic (`core.js`) and a
  session through the built wasm.
* `node web/test/page-headless.mjs [shot.png]`: loads the page in headless
  Chromium through Playwright (if installed) and checks geometry, selection
  colours, wireframe and timing. Needs network for the CDN.
