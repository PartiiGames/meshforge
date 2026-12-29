# meshforge (npm)

**Modelling, rigging and mesh editing for JavaScript and AI agents.** A pure-Rust, CPU-only 3D modelling kernel compiled to WebAssembly: JSON commands in (create, select, extrude, bevel, boolean, unwrap, decimate, auto-weight), JSON replies and glTF out. MIT OR Apache-2.0.

## CLI, zero install

```sh
npx meshforge apply -e '{"op":"create_primitive","kind":"cube","name":"crate"}' -o crate.glb
npx meshforge preview crate.glb -o crate.png
npx meshforge ops --text
```

This is the same `meshforge` CLI as `cargo install meshforge-cli`, compiled to `wasm32-wasip1` and run by Node's built-in WASI (Node 20 or newer), so it works the same on Linux, macOS and Windows with no native binary and no download step. Differences from the native build: single-threaded, and the experimental `hair-*` / `face-*` subcommands are left out, and `make` has not been checked here and probably does not work (it starts a thread; use a native binary). On Windows, use paths on the current drive (relative paths, or forward slashes). Guide: [docs/cli.md](https://github.com/PartiiGames/meshforge/blob/main/docs/cli.md).

## Library

```js
import meshforge from 'meshforge';
await meshforge.init();

const s = meshforge.session();
const r = s.apply([
  { op: 'create_primitive', kind: 'cube', name: 'crate' },
  { op: 'bevel', object: 'crate', select: { sharper_than_deg: 30 }, width: 0.05, segments: 3 },
]);
if (!r.ok) throw new Error(r.error.message);
const glb = s.exportGlb('crate');      // Uint8Array
const mesh = meshforge.toThree(THREE, s.meshData('crate'));  // a THREE.Mesh, if you use three.js
```

`meshforge/weights` is the small weights-only build (auto skin weights, weight transfer, glTF). `meshforge/cloth` is the small cloth-only build (`cloth()`, `garment()`). `meshforge/worker` runs the same API in a module worker. Types: `meshforge.d.ts`. Runtime guide (sessions, budgets, errors, workers, three.js): [docs/partii-runtime.md](https://github.com/PartiiGames/meshforge/blob/main/docs/partii-runtime.md). Command reference: [docs/command-api.md](https://github.com/PartiiGames/meshforge/blob/main/docs/command-api.md). Agents: see `AGENTS.md` in this package.

Repository, benchmarks against Blender and licences: <https://github.com/PartiiGames/meshforge>.
