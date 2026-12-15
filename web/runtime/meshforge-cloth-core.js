// meshforge streaming cloth: a garment on moving colliders, stepped frame
// by frame, positions and normals read in place for a three.js
// BufferGeometry. Used by meshforge-core.js (`meshforge.cloth()`); the CPU
// backend is the wasm `ClothEngine`.
//
// Backends: `backend: "auto" | "cpu" | "gpu"` (default "auto"). "cpu" is
// built in. Another backend registers a factory with
// `meshforge.registerClothBackend(name, factory)`:
//
//   factory(opts, ctx) -> engine | null | Promise<engine | null>
//     opts: the checked options (camelCase, below); ctx: {glue, memory}.
//     Return (or resolve) null when the backend cannot run here (no
//     adapter), or throw: "auto" then falls back to the next backend and
//     records why in `cloth.fallback` and `report().fallback`; an explicit
//     request throws.
//   engine: {
//     backend: string, vertexCount: number, indices: Uint32Array,
//     frame: number,
//     positions: Float32Array, normals: Float32Array,   // x,y,z per vertex
//     setColliderTransform(i, m16), setColliderPose(i, positions),
//     advance(frames, span): Promise<void> | void,
//     report(): object, memoryBytes(): number, free(),
//   }
//
// "auto" tries the known accelerated backends that are registered (only
// "gpu" so far: AUTO_ORDER), then "cpu". A backend registered under any
// other name runs only when asked for by name.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

import { MeshforgeError } from './meshforge-core.js';

const fail = (code, message, extra = {}) => new MeshforgeError({ code, message, ...extra });

/** Runs `f`, turning the engine's errors ("field: what is wrong") into MeshforgeError. */
const wrap = (code, f) => {
  try {
    return f();
  } catch (e) {
    if (e instanceof MeshforgeError) throw e;
    const msg = String(e?.message ?? e);
    const field = /^([A-Za-z_ .\[\]0-9]+): /.exec(msg)?.[1];
    throw new MeshforgeError({ code, message: msg, ...(field ? { field } : {}) }, { cause: e });
  }
};

/** Option keys (camelCase) -> the engine's JSON keys. */
const SOLVER_KEYS = {
  preset: 'preset',
  density: 'density',
  stretch: 'stretch',
  shear: 'shear',
  bend: 'bend',
  damping: 'damping',
  thickness: 'thickness',
  friction: 'friction',
  fps: 'fps',
  substeps: 'substeps',
  stretchIterations: 'stretch_iterations',
  gravity: 'gravity',
  selfCollision: 'self_collision',
  attachments: 'attachments',
  attachmentSlack: 'attachment_slack',
};
const OTHER_KEYS = ['mesh', 'colliders', 'pins', 'backend'];
/** Registered backends "auto" tries, in this order, before "cpu". */
export const AUTO_ORDER = ['gpu'];
/** Most frames one step() may run (the engine's limit, meshforge::ops::cloth::MAX_FRAMES). */
export const MAX_FRAMES = 100000;
const ALL_KEYS = [...Object.keys(SOLVER_KEYS), ...OTHER_KEYS];
const USAGE = 'meshforge.cloth({ mesh: {positions, indices, faceSizes?}, colliders: [{positions, indices}], pins: [{vertices, collider?}], preset: "cotton", substeps: 16, fps: 30, backend: "auto" })';

const f32 = (x, field) => {
  if (x instanceof Float32Array) return x;
  if (Array.isArray(x) || ArrayBuffer.isView(x)) return Float32Array.from(x);
  throw fail('invalid_argument', `${field} must be a Float32Array or an array of numbers`, { field, hint: USAGE });
};
const u32 = (x, field) => {
  if (x instanceof Uint32Array) return x;
  if (Array.isArray(x) || (ArrayBuffer.isView(x) && !(x instanceof DataView))) {
    // Uint32Array.from would turn NaN, 1.7 or "x" into valid-looking ids.
    for (let i = 0; i < x.length; i++) {
      const v = x[i];
      if (typeof v !== 'number' || !Number.isInteger(v) || v < 0 || v > 0xffffffff) {
        throw fail('invalid_argument', `${field}[${i}] must be a whole number in 0..4294967295, got ${typeof v === 'string' ? JSON.stringify(v) : String(v)}`, { field: `${field}[${i}]`, hint: USAGE });
      }
    }
    return Uint32Array.from(x);
  }
  throw fail('invalid_argument', `${field} must be a Uint32Array or an array of whole numbers`, { field, hint: USAGE });
};

/** Checks the options: known keys, typed arrays. Returns a normalized copy. */
export function clothOptions(opts) {
  if (opts == null || typeof opts !== 'object' || Array.isArray(opts)) {
    throw fail('invalid_argument', 'cloth options must be an object', { field: 'options', hint: USAGE });
  }
  for (const k of Object.keys(opts)) {
    if (ALL_KEYS.includes(k)) continue;
    const camel = k.replace(/[_-]([a-z])/g, (_, c) => c.toUpperCase());
    const lc = camel.toLowerCase();
    const near = ALL_KEYS.find((n) => n.toLowerCase() === lc) ?? ALL_KEYS.find((n) => n.toLowerCase().startsWith(lc) || lc.startsWith(n.toLowerCase()));
    throw fail('invalid_argument', `unknown cloth option '${k}'`, { field: k, reason: 'unknown option', hint: `${near ? `did you mean '${near}'? ` : ''}${USAGE}` });
  }
  const backend = opts.backend ?? 'auto';
  if (typeof backend !== 'string') throw fail('invalid_argument', 'backend must be "auto", "cpu" or "gpu"', { field: 'backend' });
  const m = opts.mesh;
  if (!m?.positions || !m?.indices) throw fail('invalid_argument', 'mesh needs positions and indices', { field: 'mesh', hint: USAGE });
  const mesh = {
    positions: f32(m.positions, 'mesh.positions'),
    indices: u32(m.indices, 'mesh.indices'),
    faceSizes: m.faceSizes == null ? undefined : u32(m.faceSizes, 'mesh.faceSizes'),
  };
  const colliders = (opts.colliders ?? []).map((c, i) => {
    if (!c?.positions || !c?.indices) throw fail('invalid_argument', `colliders[${i}] needs positions and indices (triangles)`, { field: `colliders[${i}]`, hint: USAGE });
    if (c.faceSizes != null) {
      throw fail('invalid_argument', `colliders[${i}] takes triangles only (3 indices each): leave out faceSizes and triangulate it first`, { field: `colliders[${i}].faceSizes`, hint: USAGE });
    }
    return { positions: f32(c.positions, `colliders[${i}].positions`), indices: u32(c.indices, `colliders[${i}].indices`) };
  });
  const pins = (opts.pins ?? []).map((p, i) => {
    const vertices = u32(p?.vertices ?? [], `pins[${i}].vertices`);
    const collider = p?.collider ?? -1;
    if (!Number.isInteger(collider) || collider >= colliders.length) {
      throw fail('invalid_argument', `pins[${i}].collider must be the index of a collider (0..${colliders.length - 1}), or left out to hold the pins in place`, { field: `pins[${i}].collider` });
    }
    return { vertices, collider };
  });
  const solver = {};
  for (const [k, j] of Object.entries(SOLVER_KEYS)) if (opts[k] !== undefined) solver[j] = opts[k];
  return { mesh, colliders, pins, backend, solver };
}

/** The CPU backend: the wasm ClothEngine, positions read in place. */
export function cpuEngine(opts, { glue, memory }) {
  if (!glue.ClothEngine) {
    throw fail('not_in_build', 'this build has no cloth engine: use meshforge.js (the full build) or meshforge-cloth.js (the cloth-only build)');
  }
  const e = wrap('invalid_argument', () => new glue.ClothEngine(opts.mesh.positions, opts.mesh.indices, opts.mesh.faceSizes, JSON.stringify(opts.solver)));
  try {
    wrap('invalid_argument', () => {
      for (const c of opts.colliders) e.add_collider(c.positions, c.indices);
      for (const p of opts.pins) e.pin(p.vertices, p.collider);
    });
  } catch (err) {
    e.free();
    throw err;
  }
  const n = e.vertex_count() * 3;
  let pos = null;
  let nrm = null;
  let posPtr = -1;
  let nrmPtr = -1;
  // A view over wasm memory is rebuilt when the memory grows (its old
  // buffer is detached, or with shared memory replaced by a longer one) or
  // the array moves (first step). Without the memory object: copies.
  const view = (ptr, old, oldPtr) => (old && oldPtr === ptr && old.buffer === memory.buffer ? old : new Float32Array(memory.buffer, ptr, n));
  return {
    backend: 'cpu',
    vertexCount: n / 3,
    indices: e.indices(),
    get frame() {
      return e.frame();
    },
    get positions() {
      if (!memory) return e.positions();
      const p = e.positions_ptr();
      pos = view(p, pos, posPtr);
      posPtr = p;
      return pos;
    },
    get normals() {
      if (!memory) return e.normals();
      const p = e.normals_ptr();
      nrm = view(p, nrm, nrmPtr);
      nrmPtr = p;
      return nrm;
    },
    setColliderTransform: (i, m) => wrap('invalid_argument', () => e.set_collider_transform(i, f32(m, 'matrix'))),
    setColliderPose: (i, p) => wrap('invalid_argument', () => e.set_collider_pose(i, f32(p, 'pose'))),
    advance: (frames, span) => wrap('op_failed', () => e.advance(frames, span)),
    report: () => JSON.parse(e.report_json()),
    memoryBytes: () => e.memory_bytes(),
    free: () => e.free(),
  };
}

/**
 * A cloth simulation. Read `positions` / `normals` (Float32Array views,
 * x,y,z per vertex in the input order) after `step()`: they are valid until
 * the next step; copy them (or set them into a BufferAttribute) to keep.
 */
export class Cloth {
  constructor(engine, fallback = []) {
    this._e = engine;
    /** Backends "auto" tried before this one and why each could not run: [{backend, reason}]. */
    this.fallback = fallback;
    this._queue = Promise.resolve();
    /** The backend that runs this cloth ("cpu", "gpu"). */
    this.backend = engine.backend;
    /** Vertices of the cloth. */
    this.vertexCount = engine.vertexCount;
    /** Render triangles (3 vertex ids each, polygons fanned). */
    this.indices = engine.indices;
    /** Wall-clock ms of the last step() (all its frames). */
    this.lastStepMs = 0;
  }
  get _engine() {
    if (!this._e) throw fail('freed', 'this cloth was freed', { hint: 'create a new one with meshforge.cloth(...)' });
    return this._e;
  }
  /** Frames simulated so far. */
  get frame() {
    return this._engine.frame;
  }
  /** Float32Array view: x,y,z per vertex (valid until the next step). */
  get positions() {
    return this._engine.positions;
  }
  /** Float32Array view: unit vertex normals (valid until the next step). */
  get normals() {
    return this._engine.normals;
  }
  /**
   * Collider `index` at the end of the next step(): its rest positions
   * moved by `matrix` (16 numbers, column-major: THREE.Matrix4.elements).
   */
  setColliderTransform(index, matrix) {
    this._engine.setColliderTransform(index, matrix);
  }
  /** Collider `index` at the end of the next step(): x,y,z per collider vertex. */
  setColliderPose(index, positions) {
    this._engine.setColliderPose(index, positions);
  }
  /**
   * Simulates `frames` frames; colliders with a new pose move to it
   * linearly over them. `onFrame(frame, cloth)` (optional) runs after each
   * frame with positions/normals readable. Resolves `{frames, frame, ms, backend}`.
   */
  step(frames = 1, onFrame) {
    // Steps run one after another: a step() called while another is in
    // flight starts when that one ends (a failed step does not block the
    // next).
    const run = this._queue.then(() => this._step(frames, onFrame));
    this._queue = run.catch(() => {});
    return run;
  }
  async _step(frames, onFrame) {
    void this._engine; // throws "freed" once freed
    if (!Number.isInteger(frames) || frames < 1 || frames > MAX_FRAMES) {
      throw fail('invalid_argument', `frames must be a whole number in 1..${MAX_FRAMES}, got ${frames}`, { field: 'frames' });
    }
    if (onFrame != null && typeof onFrame !== 'function') throw fail('invalid_argument', 'onFrame must be a function', { field: 'onFrame' });
    const t0 = performance.now();
    if (onFrame) {
      for (let k = 0; k < frames; k++) {
        // Re-read the engine after each await: free() (in onFrame or
        // elsewhere) makes the next frame throw 'freed'.
        await this._engine.advance(1, frames);
        onFrame(this._engine.frame, this);
      }
    } else {
      await this._engine.advance(frames, frames);
    }
    this.lastStepMs = performance.now() - t0;
    return { frames, frame: this._engine.frame, ms: this.lastStepMs, backend: this.backend };
  }
  /** `{backend, preset, frames, rms_speed, max_strain, penetrations, pins_bound, ...}`. */
  report() {
    return { ...this._engine.report(), fallback: this.fallback };
  }
  /** Bytes the simulation holds. */
  memoryBytes() {
    return this._engine.memoryBytes();
  }
  free() {
    this._e?.free();
    this._e = null;
  }
}

/** Backend factories by name; "cpu" is always last for "auto". */
export function clothBackends() {
  const reg = new Map();
  return {
    register(name, factory) {
      if (typeof name !== 'string' || name === 'auto' || name === 'cpu' || typeof factory !== 'function') {
        throw fail('invalid_argument', 'registerClothBackend(name, factory): a new name (not "auto" or "cpu") and a factory(opts, ctx) returning an engine, null, or a promise of one');
      }
      reg.set(name, factory);
    },
    names: () => [...reg.keys(), 'cpu'],
    async create(opts, ctx) {
      const o = clothOptions(opts);
      const want = o.backend;
      if (want === 'cpu') return new Cloth(cpuEngine(o, ctx));
      if (want !== 'auto') {
        const f = reg.get(want);
        if (!f) {
          throw fail('backend_unavailable', `cloth backend '${want}' is not available in this build`, {
            field: 'backend',
            available: ['auto', ...reg.keys(), 'cpu'],
            hint: 'use backend "auto" (best available) or "cpu"',
          });
        }
        const e = await f(o, ctx);
        if (!e) throw fail('backend_unavailable', `cloth backend '${want}' cannot run here`, { field: 'backend', hint: 'use backend "auto" to fall back to the CPU' });
        return new Cloth(e);
      }
      const fallback = [];
      for (const name of AUTO_ORDER) {
        const f = reg.get(name);
        if (!f) continue;
        let e = null;
        try {
          e = await f(o, ctx); // a sync factory works too
        } catch (err) {
          fallback.push({ backend: name, reason: String(err?.message ?? err) });
          continue;
        }
        if (e) return new Cloth(e, fallback);
        fallback.push({ backend: name, reason: 'cannot run here (the factory returned null)' });
      }
      return new Cloth(cpuEngine(o, ctx), fallback);
    },
  };
}
