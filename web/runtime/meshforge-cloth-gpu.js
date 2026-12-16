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
//   - "auto" on real hardware: no size threshold is measured yet, so
//     "auto" stays on the CPU; also for self-collision (no GPU path yet).
// The reason "auto" chose the CPU is in `cloth.fallback` (and
// `lastGpuClothChoice()`, the last factory call in this module).
//
// Each frame runs on the GPU; positions are read back into wasm memory
// (positions/normals are views as on the CPU), so step() is async. If the
// GPU fails mid-run (an error, a lost device, a bad result) the CPU
// carries on from the last good frame for the rest of the cloth's life:
// step() still resolves, cloth.backend and report().backend say
// "cpu (gpu failed)", report().gpu_failure where and why, and
// cloth.fallback gains an entry {backend: 'gpu', reason, midRun: true}. If
// the CPU cannot even finish the frame the GPU began, the cloth stays at
// its last good frame: report().dead says why, and every later step and
// pose setter throws.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

import { MeshforgeError } from './meshforge-core.js';
import { engineField, setRest } from './meshforge-cloth-core.js';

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

// The vertices the solver moves (in a face and not pinned): the size the
// choice goes by, as on native.
function freeVertices(opts, vertices) {
  const used = new Uint8Array(vertices);
  for (const i of opts.mesh.indices) if (i < vertices) used[i] = 1;
  for (const p of opts.pins) for (const v of p.vertices) if (v < vertices) used[v] = 0;
  let n = 0;
  for (let i = 0; i < vertices; i++) n += used[i];
  return n;
}

/** The "gpu" backend factory: `factory(opts, {glue, memory})`, see meshforge-cloth-core.js. */
export async function gpuClothEngine(opts, { glue, memory }) {
  const want = opts.backend === 'gpu' ? 'gpu' : 'auto';
  // Thrown in "auto" too: the runtime then falls back and keeps the reason
  // (cloth.fallback).
  const refuse = (reason) => {
    last = { backend: 'cpu', reason, adapter: probe?.name ?? null };
    throw fail('backend_unavailable', `cloth backend 'gpu' cannot run here: ${reason}`, { field: 'backend', hint: 'use backend "auto" to fall back to the CPU' });
  };
  let probe = null;
  if (!glue.GpuClothEngine) return refuse('cpu (no gpu path): this build has no GPU cloth (use the cloth-gpu build)');
  probe = await probeWebGpu();
  const vertices = opts.mesh.positions.length / 3;
  const choice = glue.gpu_cloth_choice(want, Boolean(probe), Boolean(probe?.software), freeVertices(opts, vertices), Boolean(opts.solver.self_collision));
  if (choice !== 'gpu') return refuse(choice);
  // The cloth itself (mesh, colliders, pins): a mistake here is the
  // caller's, invalid_argument as on the CPU.
  let e = null;
  try {
    e = new glue.ClothEngine(opts.mesh.positions, opts.mesh.indices, opts.mesh.faceSizes, JSON.stringify(opts.solver));
    for (const c of opts.colliders) e.add_collider(c.positions, c.indices);
    for (const p of opts.pins) e.pin(p.vertices, p.collider);
    setRest(e, opts.rest);
  } catch (err) {
    e?.free();
    const msg = String(err?.message ?? err);
    const field = engineField(msg);
    throw new MeshforgeError({ code: 'invalid_argument', message: msg, ...(field ? { field } : {}) }, { cause: err });
  }
  let g;
  try {
    g = await glue.GpuClothEngine.create(e); // takes the engine
  } catch (err) {
    if (want === 'gpu') throw new MeshforgeError({ code: 'op_failed', message: String(err?.message ?? err) }, { cause: err });
    return refuse(`cpu (gpu failed): ${err?.message ?? err}`);
  }
  last = { backend: 'gpu', reason: 'gpu', adapter: probe.name };
  const n = vertices * 3;
  let pos = null;
  let nrm = null;
  const view = (ptr, old) => (old && old.byteOffset === ptr && old.buffer === memory.buffer ? old : new Float32Array(memory.buffer, ptr, n));
  // Errors from the wasm engine: "busy: ..." and "freed: ..." keep their
  // code, a step too big is invalid_argument, the rest are op_failed.
  const engineErr = (err) => {
    const msg = String(err?.message ?? err);
    // A step refused for its size ("frames: ...") is invalid_argument, as on the CPU.
    if (msg.startsWith('frames: ')) return new MeshforgeError({ code: 'invalid_argument', message: msg, field: 'frames' }, { cause: err });
    const code = /^(busy|freed): /.exec(msg)?.[1] ?? 'op_failed';
    return new MeshforgeError({ code, message: msg }, { cause: err });
  };
  return {
    // "gpu", or "cpu (gpu failed)" once a GPU failure handed the cloth to
    // the CPU (from the last good frame; every later step runs there).
    get backend() {
      return g.backend();
    },
    get fellBack() {
      const why = g.gpu_failure();
      return why ? { backend: 'gpu', reason: why } : null;
    },
    // Why the cloth can no longer step (the CPU could not finish the frame
    // the GPU began), or null.
    get dead() {
      return g.dead() ?? null;
    },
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
    checkWork: (frames) => {
      try {
        g.check_work(frames);
      } catch (err) {
        throw engineErr(err);
      }
    },
    advance: async (frames, span) => {
      try {
        await g.advance(frames, span);
      } catch (err) {
        throw engineErr(err);
      }
    },
    maxFrames: typeof glue.cloth_max_frames === 'function' ? glue.cloth_max_frames() : undefined,
    report: (o) => {
      let r;
      try {
        r = o ? g.report_json_with(o.worstEdges, o.crossings, o.crossingTests) : g.report_json();
      } catch (err) {
        throw engineErr(err);
      }
      return { ...JSON.parse(r), adapter: probe.name, software_adapter: probe.software };
    },
    memoryBytes: () => g.memory_bytes(),
    free: () => g.free(),
  };
}

/** Registers the "gpu" cloth backend on a meshforge API (createApi's result). */
export function registerGpuCloth(api) {
  api.registerClothBackend('gpu', gpuClothEngine);
  return api;
}
