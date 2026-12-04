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

`?video=3cc0` is a variant of 3 on the CC0 MakeHuman body (`testdata/cc0`)
with its base-layer top and shorts; it is not recorded by default.

All content is synthetic or CC0. Every time on screen is measured in the
page (`performance.now()` around each `apply()` call) and written to the
`.json` next to each video.

```sh
npm install                                   # playwright 1.57, three 0.170
node record.mjs 1 --out out                   # out/meshforge-1-build.mp4, -sheet.png, .json
node record.mjs 3 --out out --stills 5,20     # PNG stills only
```

Chromium runs headless (SwiftShader WebGL); frames go to ffmpeg (H.264,
yuv420p, 30 fps, no audio). `MESHFORGE_DIR` points at a browser runtime
folder (default: the 0.3.1 Partii folder; `scripts/partii-release.sh`
builds one from a checkout).
