// ms per frame of the stiff cap (web/cloth/cap.js) through the browser
// cloth runtime in node: wasm (web/pkg-cloth, one thread), the six-panel
// cap at res 18 (2,161 vertices) on a head form, the band front bound to
// the bill, 72 frames (36 still, then the head turn), as the native and
// wasm32-wasip1 rows of bench-blender/README.md.
//
//   node web/test/cloth-cap-bench.mjs [res=18] [frames=72] [panels=six] [runs=structured,soft,plain] [substeps=8] [repeat=3] [load=1] [pkg=pkg-cloth]
//
// Prints one JSON line per run: median and mean ms per frame (each frame:
// set both colliders' transforms, step(1)), max strain, penetrations,
// shape clusters, warnings, and the 1-minute load average at the start and
// end. With load=1 (default) it exits 3 without timing if the load is
// above 1 at the start.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { loadavg } from 'node:os';
import { createApi } from '../runtime/meshforge-core.js';
import { cap, bill, head, bandZ, pose, poseMatrix, capOptions, BILL_GAP } from '../cloth/cap.js';

const arg = Object.fromEntries(process.argv.slice(2).map((a) => a.split('=')));
const res = Number(arg.res ?? 18);
const frames = Number(arg.frames ?? 72);
const panels = arg.panels ?? 'six';
const runs = (arg.runs ?? 'structured,soft').split(',');
const substeps = Number(arg.substeps ?? 8);
const repeat = Number(arg.repeat ?? 3);
const load0 = loadavg()[0];
if ((arg.load ?? '1') !== '0' && load0 > 1) {
  console.log(JSON.stringify({ aborted: 'load above 1', load1: load0 }));
  process.exit(3);
}
const pkg = arg.pkg ?? 'pkg-cloth';
const glue = await import(`../${pkg}/meshforge_cloth.js`);
const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL(`../${pkg}/meshforge_cloth_bg.wasm`, import.meta.url), moduleUrl: import.meta.url });
await mf.init();

const zb = bandZ();
const c = cap(res, zb, panels);
const colliders = [head(), bill(zb, BILL_GAP)];
const median = (a) => {
  const s = [...a].sort((x, y) => x - y);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};
for (const run of runs) {
  for (let r = 0; r < repeat; r++) {
    const opts = { mesh: c, colliders, pins: [{ vertices: c.bandFront, collider: 1 }], backend: 'cpu', ...capOptions(c, { kind: run, substeps }) };
    const t0 = performance.now();
    const cloth = await mf.cloth(opts);
    const setup = performance.now() - t0;
    const ms = [];
    for (let f = 1; f <= frames; f++) {
      const m = poseMatrix(pose(f));
      const t = performance.now();
      cloth.setColliderTransform(0, m);
      cloth.setColliderTransform(1, m);
      await cloth.step(1);
      ms.push(performance.now() - t);
    }
    const rep = cloth.report();
    console.log(JSON.stringify({
      pkg, run, panels, res, vertices: cloth.vertexCount, frames, substeps, repeat: r,
      setup_ms: +setup.toFixed(2),
      median_ms: +median(ms).toFixed(2), mean_ms: +(ms.reduce((a, b) => a + b, 0) / ms.length).toFixed(2),
      max_strain: rep.max_strain, penetrations: rep.penetrations, pins_bound: rep.pins_bound,
      shape_clusters: rep.shape_clusters, warnings: rep.warnings, memory_mb: +(cloth.memoryBytes() / 1e6).toFixed(2),
      threads: rep.threads, load1_start: load0, load1_end: loadavg()[0],
    }));
    cloth.free();
  }
}
