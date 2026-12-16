// Cloth timing in the browser: the demo's shirt on the turning dress form,
// ms per simulated frame (setColliderTransform + step(1) + reading the
// position and normal views) for several shirt sizes and substep counts.
// `shirt`: "pattern" (default; meshforge.garment(), the demo's shirt) or
// "grid" (garment.js tshirt(), the earlier quad-grid shirt, to compare).
// `arms` (default true with the pattern shirt): the form has its arm stubs
// (two more colliders, and the shirt's sleeves hang on them). Rows with
// arms are not comparable with the README's earlier cloth timings, which
// were taken on the torso alone; pass arms: false (arms=0 in
// cloth-headless.mjs bench) to compare.
// Each row says which it was (`arms`).
// Driven by web/test/cloth-headless.mjs (bench mode).
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { createApi } from '../runtime/meshforge-core.js';
import { tshirt, dressForm, formArm, joinMeshes, formMatrix } from './garment.js';

const BUILDS = {
  cloth: ['../pkg-cloth/meshforge_cloth.js', '../pkg-cloth/meshforge_cloth_bg.wasm'],
  full: ['../pkg/meshforge_wasm.js', '../pkg/meshforge_wasm_bg.wasm'],
  threads: ['../pkg-cloth-threads/meshforge_cloth_threads.js', '../pkg-cloth-threads/meshforge_cloth_threads_bg.wasm'],
};

/** FNV-1a over the bytes of a Float32Array (determinism across builds and threads). */
export function hashF32(a) {
  const b = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
  let h = 0xcbf29ce484222325n;
  const p = 0x100000001b3n;
  const m = (1n << 64n) - 1n;
  for (let i = 0; i < b.length; i++) h = ((h ^ BigInt(b[i])) * p) & m;
  return '0x' + h.toString(16).padStart(16, '0');
}

export async function runBench({ build = 'cloth', threads = 1, sizes, substeps, stretchIterations, warmup = 10, frames = 60, preset = 'cotton', shirt: kind = 'pattern', arms = kind === 'pattern', log = () => {} }) {
  const [js, wasm] = BUILDS[build];
  const glue = await import(js);
  const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL(wasm, import.meta.url), moduleUrl: import.meta.url });
  const info = await mf.init();
  if (glue.initThreadPool) await glue.initThreadPool(threads);
  const form = dressForm(48);
  // The demo's form: torso plus arm stubs, each its own collider.
  const parts = arms ? [form, formArm(1, 24), formArm(-1, 24)] : [form];
  const rows = [];
  for (const n of sizes) {
    for (const s of substeps) {
      const g0 = performance.now();
      const shirt = kind === 'grid' ? tshirt({ targetVerts: n }) : mf.garment({ kind: 'tshirt', targetVertices: n, form: joinMeshes(parts) });
      const garmentMs = performance.now() - g0;
      const mesh = kind === 'grid' ? shirt : { positions: shirt.positions, indices: shirt.indices };
      const t0 = performance.now();
      const cloth = await mf.cloth({ mesh, colliders: parts, pins: [{ vertices: shirt.pins, collider: 0 }], preset, substeps: s, stretchIterations, fps: 30, backend: 'cpu' });
      const ms = [];
      let sink = 0;
      for (let f = 1; f <= warmup + frames; f++) {
        const a = performance.now();
        const m = formMatrix(f / 30);
        for (let i = 0; i < parts.length; i++) cloth.setColliderTransform(i, m);
        await cloth.step(1);
        sink += cloth.positions[0] + cloth.normals[0];
        const b = performance.now();
        if (f > warmup) ms.push(b - a);
      }
      const setupMs = performance.now() - t0 - ms.reduce((x, y) => x + y, 0);
      ms.sort((x, y) => x - y);
      const rep = cloth.report();
      const row = {
        build,
        shirt: kind,
        arms: parts.length > 1,
        garment_ms: garmentMs,
        threads: glue.initThreadPool ? threads : 1,
        reportThreads: rep.threads,
        vertices: cloth.vertexCount,
        substeps: s,
        stretch_iterations: stretchIterations ?? 8,
        frames,
        median_ms: ms[ms.length >> 1],
        us_per_vertex_substep: (ms[ms.length >> 1] * 1000) / (cloth.vertexCount * s),
        p95_ms: ms[Math.min(ms.length - 1, Math.floor(ms.length * 0.95))],
        mean_ms: ms.reduce((x, y) => x + y, 0) / ms.length,
        min_ms: ms[0],
        setup_ms: setupMs,
        hash: hashF32(cloth.positions),
        penetrations: rep.penetrations,
        max_strain: rep.max_strain,
        fast_collider_frames: rep.fast_collider_frames,
        memory_bytes: cloth.memoryBytes(),
        finite: Number.isFinite(sink),
        backend: cloth.backend,
      };
      rows.push(row);
      log(JSON.stringify(row));
      cloth.free();
    }
  }
  return { info, crossOriginIsolated: globalThis.crossOriginIsolated, hardwareConcurrency: navigator.hardwareConcurrency, inWorker: typeof document === 'undefined', rows };
}
