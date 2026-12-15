// meshforge cloth on the GPU (WebGPU): the "gpu" cloth backend.
//
//   import * as glue from '<the cloth-gpu build's glue>.js';
//   const meshforge = createApi(glue, {...});           // as for the CPU builds
//   await meshforge.init();
//   registerGpuCloth(meshforge);                         // adds backend "gpu"
//   const cloth = await meshforge.cloth({ ..., backend: 'auto' });
//   cloth.backend;                                       // "gpu" or "cpu"
//
// The build needs the wasm `gpu` feature (scripts/build-wasm.sh cloth-gpu:
// GpuClothEngine, gpu_cloth_choice). Which backend runs:
//   - no navigator.gpu or no adapter: "cpu" ("gpu" asked for: throws
//     backend_unavailable with the reason);
//   - a software adapter (adapter.info.isFallbackAdapter, or SwiftShader,
//     llvmpipe, lavapipe, WARP by name): "auto" keeps the CPU; "gpu" runs on
//     it anyway (for tests);
//   - "auto" also keeps the CPU below the size where the GPU was measured
//     faster, and for self-collision (no GPU path yet).
// The reason "auto" chose the CPU is in `lastGpuClothChoice()`.
//
// Each frame runs on the GPU; positions are read back into wasm memory
// (positions/normals are views as on the CPU), so step() is async. If the
// GPU fails mid-run (an error, a lost device, a bad result) the CPU
// carries on from the last good frame for the rest of the cloth's life:
// step() still resolves, report().backend says "cpu (gpu failed)" and
// report().gpu_failure where and why (cloth.backend stays "gpu", the
// backend chosen).
//
// SPDX-License-Identifier: MIT OR Apache-2.0

import { MeshforgeError } from './meshforge-core.js';

const fail = (code, message, extra = {}) => new MeshforgeError({ code, message, ...extra });
const SOFTWARE = /swiftshader|llvmpipe|lavapipe|softpipe|warp|basic render/i;

let last = null;

/** `{backend, reason, adapter}` of the last "gpu" factory call (null before one). */
export function lastGpuClothChoice() {
  return last;
}

/** Asks the browser for a WebGPU adapter: `{adapter, software, name}` or null. */
export async function probeWebGpu(nav = globalThis.navigator) {
  const gpu = nav?.gpu;
  if (!gpu) return null;
  let adapter = null;
  try {
    adapter = await gpu.requestAdapter({ powerPreference: 'high-performance' });
  } catch {
    adapter = null;
  }
  if (!adapter) return null;
  const info = adapter.info ?? {};
  const name = [info.vendor, info.architecture, info.device, info.description].filter(Boolean).join(' ');
  const software = Boolean(info.isFallbackAdapter ?? adapter.isFallbackAdapter) || SOFTWARE.test(name);
  return { adapter, software, name };
}

/** The "gpu" backend factory: `factory(opts, {glue, memory})`, see meshforge-cloth-core.js. */
export async function gpuClothEngine(opts, { glue, memory }) {
  const want = opts.backend === 'gpu' ? 'gpu' : 'auto';
  const refuse = (reason) => {
    last = { backend: 'cpu', reason, adapter: probe?.name ?? null };
    if (want === 'gpu') {
      throw fail('backend_unavailable', `cloth backend 'gpu' cannot run here: ${reason}`, { field: 'backend', hint: 'use backend "auto" to fall back to the CPU' });
    }
    return null;
  };
  let probe = null;
  if (!glue.GpuClothEngine) return refuse('cpu (no gpu path): this build has no GPU cloth (use the cloth-gpu build)');
  probe = await probeWebGpu();
  const vertices = opts.mesh.positions.length / 3;
  const choice = glue.gpu_cloth_choice(want, Boolean(probe), Boolean(probe?.software), vertices, Boolean(opts.solver.self_collision));
  if (choice !== 'gpu') return refuse(choice);
  let e = new glue.ClothEngine(opts.mesh.positions, opts.mesh.indices, opts.mesh.faceSizes, JSON.stringify(opts.solver));
  let g;
  try {
    for (const c of opts.colliders) e.add_collider(c.positions, c.indices);
    for (const p of opts.pins) e.pin(p.vertices, p.collider);
    const moved = e;
    e = null; // create() takes the engine
    g = await glue.GpuClothEngine.create(moved);
  } catch (err) {
    e?.free();
    if (want === 'gpu') throw new MeshforgeError({ code: 'op_failed', message: String(err?.message ?? err) }, { cause: err });
    return refuse(`cpu (gpu failed): ${err?.message ?? err}`);
  }
  last = { backend: 'gpu', reason: 'gpu', adapter: probe.name };
  const n = vertices * 3;
  let pos = null;
  let nrm = null;
  const view = (ptr, old) => (old && old.byteOffset === ptr && old.buffer === memory.buffer ? old : new Float32Array(memory.buffer, ptr, n));
  return {
    backend: 'gpu',
    vertexCount: vertices,
    indices: g.indices(),
    get frame() {
      return g.frame();
    },
    get positions() {
      if (!memory) return g.positions();
      return (pos = view(g.positions_ptr(), pos));
    },
    get normals() {
      if (!memory) return g.normals();
      return (nrm = view(g.normals_ptr(), nrm));
    },
    // wasm-bindgen copies the array into wasm memory, so the caller may
    // reuse it; a refusal propagates (meshforge-cloth-core.js turns it into
    // pose_refused).
    setColliderTransform: (i, m) => g.set_collider_transform(i, m instanceof Float32Array ? m : Float32Array.from(m)),
    setColliderPose: (i, p) => g.set_collider_pose(i, p instanceof Float32Array ? p : Float32Array.from(p)),
    advance: async (frames, span) => {
      try {
        await g.advance(frames, span);
      } catch (err) {
        throw new MeshforgeError({ code: 'op_failed', message: String(err?.message ?? err) }, { cause: err });
      }
    },
    maxFrames: typeof glue.cloth_max_frames === 'function' ? glue.cloth_max_frames() : undefined,
    report: () => ({ ...JSON.parse(g.report_json()), adapter: probe.name, software_adapter: probe.software }),
    memoryBytes: () => g.memory_bytes(),
    free: () => g.free(),
  };
}

/** Registers the "gpu" cloth backend on a meshforge API (createApi's result). */
export function registerGpuCloth(api) {
  api.registerClothBackend('gpu', gpuClothEngine);
  return api;
}
