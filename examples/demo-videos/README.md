# Demo videos

Five short headless recordings of meshforge 0.3.1 running as wasm in the
browser (the published browser runtime), previewed with three.js:

| # | file | what |
|---|---|---|
| 1 | `meshforge-1-build.mp4` | a dressed mannequin built step by step (loft, loop cut, mirror, bevel, boolean, extrude, subdivide, pipe, array, transform) |
| 2 | `meshforge-2-skin.mp4` | `create_skeleton` + `auto_weights`, a weight heat map, then poses (three.js skinning of meshforge's glTF) |
| 3 | `meshforge-3-cloth.mp4` | a jacket built with ops, `transfer_weights` from the shirt, posed; poke-through measured in each pose |
| 4 | `meshforge-4-scenery.mp4` | an island: revolve + displace terrain, rocks, trees, a cottage, a bridge |
| 5 | `meshforge-5-machine.mp4` | a robot arm and a gear train; three.js turns the parts about their pivots |
| 5v2 | `meshforge-5-machine-v2.mp4` | the same machine: commands sent one at a time beside a command log, the parts moving, a replay at real speed with a timer, then meshforge vs headless Blender 5.0.1 (`bench/`) |

| L | `meshforge-launch.mp4` | the launch film: a courtyard built from JSON command batches (lawn, hills, paving, a workshop, trees, rocks, crates, a lamp, the machine of video 5 and the dressed mannequin of video 1), the machine race against headless Blender (`bench/results/boat.json`, slowed 20x, real medians), "6x" (board `bench-results/blender-a82648b`, geometric mean 5.98x), memory (same board, extrude 10.2 vs 78.1 MiB), a machine / humanoid / island montage and an end card. Almost no text. `--size 1080x1350` renders the 4:5 cut |

`?video=3cc0` is a variant of 3 on the CC0 MakeHuman body (`testdata/cc0`)
with its base-layer top and shorts; it is not recorded by default.

All content is synthetic or CC0. Every time on screen is measured in the
page (`performance.now()` around each `apply()` call) and written to the
`.json` next to each video.

```sh
npm install                                   # playwright 1.57, three 0.170
node record.mjs 1 --out out                   # out/meshforge-1-build.mp4, -sheet.png, .json
node record.mjs 3 --out out --stills 5,20     # PNG stills only
node record.mjs L --size 1080x1350 --out out   # any size: out/meshforge-launch-1080x1350.mp4
```

Chromium runs headless (SwiftShader WebGL); frames go to ffmpeg (H.264,
yuv420p, 30 fps, no audio). `MESHFORGE_DIR` points at a browser runtime
folder (default: the 0.3.1 Partii folder; `scripts/partii-release.sh`
builds one from a checkout).

## Benchmark (video 5v2)

`bench/run-boat.sh` times the machine build on one VM: meshforge native in
process (`bench/native`, a fresh `Session` per run) and as the CLI, and
Blender 5.0.1 headless running `bench/machine_bpy.py` (the same steps in
bpy, written from the commands; Exact booleans). Blender is downloaded and
sha256-checked by `bench-blender/run_farm.sh`; nothing from Blender is
committed. It waits for the 1-minute load to be <= 1 before timing and logs
it at the end. `bench/results/boat.json` holds the run the video shows;
the page also loads `bench/results/blender.glb` (Blender's output, not
committed: rerun the script, which prints it as base64).

```sh
boatrun --repo https://github.com/PartiiGames/meshforge --sha <sha> --size xlarge -- 'examples/demo-videos/bench/run-boat.sh 15'
```
