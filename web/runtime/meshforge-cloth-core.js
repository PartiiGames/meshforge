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
//     opts.rest: null, or {pattern, positions, json} for the wasm
//     ClothEngine's set_rest (setRest(engine, opts.rest) below); a backend
//     that cannot give the cloth its rest must return null or throw. A
//     factory written before `rest` existed ignores it: check opts.rest
//     and refuse it until the backend supports it.
//     Return (or resolve) null when the backend cannot run here (no
//     adapter), or throw: "auto" then falls back to the next backend and
//     records why in `cloth.fallback` and `report().fallback`; an explicit
//     request throws.
//   engine: {
//     backend: string,     // may be a getter: read on every Cloth.backend
//     fellBack?: {backend, reason} | null,  // set once it handed the cloth
//                          // to another backend mid-run (Cloth.fallback)
//     vertexCount: number, indices: Uint32Array,
//     frame: number,
//     positions: Float32Array, normals: Float32Array,   // x,y,z per vertex
//     setColliderTransform(i, m16), setColliderPose(i, positions),
//                          // m16 / positions: a Float32Array the caller may
//                          // reuse or change after the call: copy what you
//                          // keep (the CPU engine copies into wasm memory)
//     advance(frames, span): Promise<void> | void,
//     maxFrames?: number,   // most frames per advance (default MAX_FRAMES)
//     report(opts?): object, memoryBytes(): number, free(),
//     untangle?(opts): object,  // opts: engine JSON keys (untangleOptions);
//                          // optional: a backend without it refuses Cloth.untangle
//                          // opts: {worstEdges, crossings, crossingTests} (reportOptions),
//                          // or undefined for the default report
//   }
//
// "auto" tries the known accelerated backends that are registered (only
// "gpu" so far: AUTO_ORDER), then "cpu". A backend registered under any
// other name runs only when asked for by name.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

import { MeshforgeError } from './meshforge-core.js';

const fail = (code, message, extra = {}) => new MeshforgeError({ code, message, ...extra });

/** A queued pose the engine refused, as MeshforgeError pose_refused with the collider's index. */
function poseRefused(collider, isMatrix, cause, backend) {
  const why = cause?.message ?? String(cause);
  const hint = backend === 'cpu' ? 'set a pose this backend accepts' : 'set a pose this backend accepts, or use backend "cpu"';
  const e = new MeshforgeError(
    { code: 'pose_refused', message: `collider ${collider}: ${why}`, field: isMatrix ? 'matrix' : 'pose', collider, others: [], hint },
    { cause },
  );
  e.collider = collider;
  e.others = [];
  return e;
}

/**
 * The field an engine error names ("field: what is wrong"), as the option
 * is spelled in JS: the engine's snake_case JSON keys become their
 * camelCase option names (`shape_levels` -> `shapeLevels`), keeping any
 * `[i]` suffix; other names (`mesh`, `frames`, `colliders`) stay.
 */
export function engineField(msg) {
  const field = /^([A-Za-z_ .\[\]0-9]+): /.exec(msg)?.[1];
  if (!field) return undefined;
  // The rest's fields: rest.seam_bend_deg -> rest.seamBendDeg.
  if (field.startsWith('rest.')) return `rest.${REST_KEYS[field.slice(5)] ?? field.slice(5)}`;
  const m = /^([A-Za-z_]+)(.*)$/.exec(field);
  return m && JS_KEYS[m[1]] ? JS_KEYS[m[1]] + m[2] : field;
}

/** Runs `f`, turning the engine's errors ("field: what is wrong") into MeshforgeError. */
const wrap = (code, f) => {
  try {
    return f();
  } catch (e) {
    if (e instanceof MeshforgeError) throw e;
    const msg = String(e?.message ?? e);
    const field = engineField(msg);
    // A step refused for its size is the caller's to change.
    const c = field === 'frames' || field === 'span' ? 'invalid_argument' : code;
    throw new MeshforgeError({ code: c, message: msg, ...(field ? { field } : {}) }, { cause: e });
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
  selfExclusion: 'self_exclusion',
  edgeContact: 'edge_contact',
  attachments: 'attachments',
  attachmentSlack: 'attachment_slack',
  solverIterations: 'solver_iterations',
  shapeStiffness: 'shape_stiffness',
  shapeRadius: 'shape_radius',
  shapeLevels: 'shape_levels',
  bendScale: 'bend_scale',
  stretchScale: 'stretch_scale',
};
/** The engine's JSON keys -> the option keys (camelCase), for error fields. */
const JS_KEYS = Object.fromEntries(Object.entries(SOLVER_KEYS).map(([k, j]) => [j, k]));
/** Options that may be one value per vertex (an array or a typed array). */
const PER_VERTEX_KEYS = ['shapeStiffness', 'bendScale', 'stretchScale'];
/** Presets that turn shape matching on (as the engine's SHAPE_PRESETS). */
const STIFF_PRESETS = ['twill', 'twill_structured', 'felt'];

/**
 * Why the options need the CPU engine (shape matching and solver
 * iterations have no GPU kernels yet), or null. A registered GPU backend
 * gets no such cloth: "auto" and an explicit request alike run it on the
 * CPU, and cloth.fallback says why (as natively).
 */
export function cpuOnlyReason(solver) {
  const s = solver.shape_stiffness;
  const shape = s === undefined ? STIFF_PRESETS.includes(solver.preset) : Array.isArray(s) ? s.some((x) => x > 0) : s > 0;
  if (shape) return 'shape matching (shapeStiffness, or a twill or felt preset) runs on the CPU only';
  if ((solver.solver_iterations ?? 1) > 1) return 'solverIterations above 1 runs on the CPU only';
  return null;
}
const OTHER_KEYS = ['mesh', 'colliders', 'pins', 'backend', 'rest'];
/** The rest's option keys (camelCase) -> the engine's JSON keys; `pattern` and `positions` go as arrays. */
const REST_OPTION_KEYS = { bend: 'bend', seamBendDeg: 'seam_bend_deg', bendModelFrom: 'bend_model_from' };
/** The engine's rest JSON keys -> the option keys, for error fields. */
const REST_KEYS = Object.fromEntries(Object.entries(REST_OPTION_KEYS).map(([k, j]) => [j, k]));
const REST_USAGE = 'rest: { pattern: garment.pattern, seamBendDeg: 10 } (or positions: a rest shape, x,y,z per vertex; bend: "flat" | "start" | "rest"; bendModelFrom: "target" | "start")';
/** Registered backends "auto" tries, in this order, before "cpu". */
export const AUTO_ORDER = ['gpu'];
/**
 * Most frames one step() may run when the engine does not say
 * (`engine.maxFrames`). The CPU engine reads the wasm's
 * `cloth_max_frames()` (meshforge::ops::cloth::MAX_FRAMES); a test checks
 * that this fallback equals it.
 */
export const MAX_FRAMES = 100000;
/** How far a collider matrix's last row may be from 0, 0, 0, 1 (as the engine). */
const AFFINE_TOLERANCE = 1e-5;
const ALL_KEYS = [...Object.keys(SOLVER_KEYS), ...OTHER_KEYS];
const USAGE = 'meshforge.cloth({ mesh: {positions, indices, faceSizes?}, colliders: [{positions, indices}], pins: [{vertices, collider?}], preset: "cotton", substeps: 16, fps: 30, backend: "auto" })';

const f32 = (x, field) => {
  if (x instanceof Float32Array) return x;
  if (Array.isArray(x) || ArrayBuffer.isView(x)) return Float32Array.from(x);
  throw fail('invalid_argument', `${field} must be a Float32Array or an array of numbers`, { field, hint: USAGE });
};
const u32 = (x, field) => {
  if (x instanceof Uint32Array) return x;
  // Unsigned integer arrays hold valid ids already.
  if (x instanceof Uint8Array || x instanceof Uint16Array || x instanceof Uint8ClampedArray) return Uint32Array.from(x);
  if (x instanceof Int8Array || x instanceof Int16Array || x instanceof Int32Array) {
    const i = x.findIndex((v) => v < 0);
    if (i >= 0) throw fail('invalid_argument', `${field}[${i}] must be a whole number in 0..4294967295, got ${x[i]}`, { field: `${field}[${i}]`, hint: USAGE });
    return Uint32Array.from(x);
  }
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

const REPORT_USAGE = 'cloth.report({ worstEdges: 8, crossings: true })';
/** Cloth.untangle(opts) option keys (camelCase) -> the engine's JSON keys. */
const UNTANGLE_KEYS = {
  maxRounds: 'max_rounds',
  smooth: 'smooth',
  restore: 'restore',
  separate: 'separate',
  maxGrow: 'max_grow',
  testsPerTriangle: 'tests_per_triangle',
  clearance: 'clearance',
};
const UNTANGLE_USAGE = 'cloth.untangle({ maxRounds: 40, smooth: 4, restore: 8, separate: true, maxGrow: 4, testsPerTriangle: 64, clearance: 0 })';
/**
 * Checks `cloth.untangle(opts)`'s options (all optional; unknown keys
 * refused) and returns them with the engine's keys. The engine checks the
 * values (a refusal names the camelCase field).
 */
export function untangleOptions(opts) {
  if (opts == null) return {};
  if (typeof opts !== 'object' || Array.isArray(opts)) throw fail('invalid_argument', 'untangle options must be an object', { field: 'opts', hint: UNTANGLE_USAGE });
  const out = {};
  for (const [k, v] of Object.entries(opts)) {
    const j = UNTANGLE_KEYS[k];
    if (!j) throw fail('invalid_argument', `unknown untangle option ${JSON.stringify(k)} (known: ${Object.keys(UNTANGLE_KEYS).join(', ')})`, { field: k, hint: UNTANGLE_USAGE });
    if (v !== undefined) out[j] = v;
  }
  return out;
}
const UNTANGLE_JS = Object.fromEntries(Object.entries(UNTANGLE_KEYS).map(([k, j]) => [j, k]));

/** Pairs report({crossings: true}) tests by default: a short, bounded check for a preview. */
const CROSSING_TESTS = 1 << 20;
/** The most it may test (the core's CROSSING_MAX_TESTS). */
const MAX_CROSSING_TESTS = 1 << 24;

/**
 * Checks `cloth.report(opts)`'s options: `{worstEdges?: 0..1024 (default
 * 0), crossings?: boolean (default false), crossingTests?:
 * 1..16777216 (default 1048576: the most pairs the crossing check tests;
 * it visits at most 4 times that many)}`. Returns `{worstEdges,
 * crossings, crossingTests}`, or undefined for no options (the default
 * report).
 */
export function reportOptions(opts) {
  if (opts === undefined) return undefined;
  if (opts === null || typeof opts !== 'object' || Array.isArray(opts)) {
    throw fail('invalid_argument', 'report options must be an object', { field: 'options', hint: REPORT_USAGE });
  }
  for (const k of Object.keys(opts)) {
    if (k !== 'worstEdges' && k !== 'crossings' && k !== 'crossingTests') {
      throw fail('invalid_argument', `unknown report option '${k}'`, { field: k, reason: 'unknown option', hint: REPORT_USAGE });
    }
  }
  const worstEdges = opts.worstEdges ?? 0;
  if (typeof worstEdges !== 'number' || !Number.isInteger(worstEdges) || worstEdges < 0 || worstEdges > 1024) {
    throw fail('invalid_argument', `worstEdges must be a whole number in 0..1024, got ${String(worstEdges)}`, { field: 'worstEdges', hint: REPORT_USAGE });
  }
  const crossings = opts.crossings ?? false;
  if (typeof crossings !== 'boolean') {
    throw fail('invalid_argument', `crossings must be true or false, got ${String(crossings)}`, { field: 'crossings', hint: REPORT_USAGE });
  }
  const crossingTests = opts.crossingTests ?? CROSSING_TESTS;
  if (typeof crossingTests !== 'number' || !Number.isInteger(crossingTests) || crossingTests < 1 || crossingTests > MAX_CROSSING_TESTS) {
    throw fail('invalid_argument', `crossingTests must be a whole number in 1..${MAX_CROSSING_TESTS}, got ${String(crossingTests)}`, { field: 'crossingTests', hint: REPORT_USAGE });
  }
  return { worstEdges, crossings, crossingTests };
}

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
  const rest = restOptions(opts.rest);
  const solver = {};
  for (const [k, j] of Object.entries(SOLVER_KEYS)) {
    const v = opts[k];
    if (v === undefined) continue;
    // NaN and Infinity would reach the engine as JSON null.
    if (typeof v === 'number' && !Number.isFinite(v)) throw fail('invalid_argument', `${k} must be a finite number, got ${v}`, { field: k });
    if (Array.isArray(v) || (ArrayBuffer.isView(v) && !(v instanceof DataView))) {
      const i = Array.prototype.findIndex.call(v, (x) => typeof x === 'number' && !Number.isFinite(x));
      if (i >= 0) throw fail('invalid_argument', `${k}[${i}] must be a finite number, got ${v[i]}`, { field: `${k}[${i}]` });
    }
    solver[j] = v;
  }
  for (const k of PER_VERTEX_KEYS) {
    const v = opts[k];
    // Only shapeStiffness also takes one number for every vertex.
    const one = k === 'shapeStiffness';
    if (v === undefined || (one && typeof v === 'number')) continue;
    if (!Array.isArray(v) && !(ArrayBuffer.isView(v) && !(v instanceof DataView))) {
      throw fail('invalid_argument', `${k} must be ${one ? 'a number or ' : ''}one number per vertex (an array or a Float32Array), got ${typeof v === 'number' ? v : typeof v}`, { field: k, hint: USAGE });
    }
    // JSON for the engine: a typed array would become an object.
    solver[SOLVER_KEYS[k]] = Array.from(v);
  }
  return { mesh, colliders, pins, backend, solver, rest };
}

/**
 * Checks the `rest` option (null when not given): `{pattern?, positions?,
 * bend?, seamBendDeg?, bendModelFrom?}`. Returns `{pattern, positions,
 * json}` for the engine's `set_rest`, which checks the values.
 */
function restOptions(r) {
  if (r == null) return null;
  if (typeof r !== 'object' || Array.isArray(r) || ArrayBuffer.isView(r)) {
    throw fail('invalid_argument', 'rest must be an object', { field: 'rest', hint: REST_USAGE });
  }
  const json = {};
  for (const [k, v] of Object.entries(r)) {
    if (k === 'pattern' || k === 'positions' || v === undefined) continue;
    const j = REST_OPTION_KEYS[k];
    if (!j) throw fail('invalid_argument', `unknown rest option '${k}'`, { field: `rest.${k}`, reason: 'unknown option', hint: REST_USAGE });
    if (typeof v === 'number' && !Number.isFinite(v)) throw fail('invalid_argument', `rest.${k} must be a finite number, got ${v}`, { field: `rest.${k}` });
    json[j] = v;
  }
  return {
    pattern: r.pattern == null ? undefined : f32(r.pattern, 'rest.pattern'),
    positions: r.positions == null ? undefined : f32(r.positions, 'rest.positions'),
    json: JSON.stringify(json),
  };
}

/** Gives a new engine the checked `rest` option, if any (before its first step). */
export function setRest(e, rest) {
  if (rest) e.set_rest(rest.json, rest.pattern, rest.positions);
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
      setRest(e, opts.rest);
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
    checkWork: (frames) => wrap('op_failed', () => e.check_work(frames)),
    advance: (frames, span) => wrap('op_failed', () => e.advance(frames, span)),
    maxFrames: typeof glue.cloth_max_frames === 'function' ? glue.cloth_max_frames() : MAX_FRAMES,
    report: (o) => JSON.parse(o ? wrap('invalid_argument', () => e.report_json_with(o.worstEdges, o.crossings, o.crossingTests)) : e.report_json()),
    untangle: (o) => JSON.parse(wrap('invalid_argument', () => e.untangle(JSON.stringify(o)))),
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
  constructor(engine, fallback = [], colliderVerts = null) {
    this._e = engine;
    this._fallback = Object.freeze(fallback.map((f) => Object.freeze({ ...f })));
    this._queue = Promise.resolve();
    this._pending = 0; // step() calls and poses queued or running
    this._poseErrors = new Map(); // collider -> the error the engine gave for its queued pose
    this._slot = null; // poses queued since the last queued step: collider -> {isMatrix, copy}
    this._colliderVerts = colliderVerts;
    this._maxFrames = engine.maxFrames ?? MAX_FRAMES;
    /** Vertices of the cloth. */
    this.vertexCount = engine.vertexCount;
    /** Render triangles (3 vertex ids each, polygons fanned). */
    this.indices = engine.indices;
    /** Wall-clock ms of the last step() (all its frames). */
    this.lastStepMs = 0;
  }
  /** The backend that runs this cloth now ("cpu", "gpu", "cpu (gpu failed)"): read from the engine. */
  get backend() {
    return this._e ? this._e.backend : this._lastBackend;
  }
  /**
   * Backends "auto" tried before this one and why each could not run:
   * [{backend, reason}] (frozen); once the engine handed the cloth to
   * another backend mid-run, an entry {backend, reason, midRun: true} is
   * appended.
   */
  get fallback() {
    const f = this._e?.fellBack;
    if (f && !this._fellBack) {
      this._fellBack = true;
      this._fallback = Object.freeze([...this._fallback, Object.freeze({ backend: f.backend, reason: f.reason, midRun: true })]);
    }
    return this._fallback;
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
    this._pose(true, index, matrix);
  }
  /** Collider `index` at the end of the next step(): x,y,z per collider vertex. */
  setColliderPose(index, positions) {
    this._pose(false, index, positions);
  }
  /**
   * Poses apply in call order with step(): with no step queued or running
   * the pose goes to the engine now; otherwise a copy of it waits behind
   * the steps called before it, so `set(m1); step(); set(m2); step()` runs
   * the first frame to m1 and the second to m2 (a pose set in onFrame
   * applies to the next step() call). The engine keeps the last pose set
   * per collider, so the queue does too: poses for one collider between
   * two step() calls share one slot, the latest wins, and the queue grows
   * by at most one entry per step. Every check the engine makes (index,
   * length, finite numbers, affine last row) is made here, so a bad pose
   * throws at the call either way. Should the engine still refuse a pose
   * (a backend's own limit), the error is a MeshforgeError `pose_refused`:
   * `collider` is the refused collider's index, `error.field` "matrix" or
   * "pose", `cause` the engine's error. Applied directly, it is thrown at
   * the call (`others` is empty). Queued, the other colliders' poses in the
   * same entry still apply, and the next step() rejects with it (after
   * that step's own frames/onFrame checks, which leave it for the step
   * after). If several colliders were refused, the one thrown is the first
   * in call order of each collider's latest pose, and `others` lists the
   * rest as `{collider, error}` (theirs is empty; `error.others` mirrors it
   * as `{collider, message}`); all are then cleared. A refusal is
   * kept per collider: a later direct pose for that collider clears it,
   * whether it applies or is refused (that refusal is thrown at the call
   * instead); a pose for another collider does not. In practice the
   * clearing pose is an idle direct apply: the rejected step() has already
   * cleared the refusals, so it only matters for a pose set after the
   * refusal and before the next step().
   */
  _pose(isMatrix, index, data) {
    void this._engine; // throws "freed" once freed
    const field = isMatrix ? 'matrix' : 'pose';
    const a = f32(data, field);
    const n = this._colliderVerts;
    if (n && (!Number.isInteger(index) || index < 0 || index >= n.length)) {
      throw fail('invalid_argument', `collider ${index} does not exist (${n.length} added)`, { field: 'collider' });
    }
    if (isMatrix) {
      if (a.length !== 16 || !a.every(Number.isFinite)) throw fail('invalid_argument', 'matrix: needs 16 finite numbers (column-major)', { field });
      const t = AFFINE_TOLERANCE;
      if (Math.abs(a[3]) > t || Math.abs(a[7]) > t || Math.abs(a[11]) > t || Math.abs(a[15] - 1) > t) {
        throw fail('invalid_argument', `matrix: the last row must be 0, 0, 0, 1 (an affine transform), got ${a[3]}, ${a[7]}, ${a[11]}, ${a[15]}: is it row-major? pass THREE.Matrix4.elements`, { field });
      }
    } else {
      if (a.length === 0 || a.length % 3 !== 0) throw fail('invalid_argument', 'pose: needs x, y, z per collider vertex', { field });
      if (n && a.length !== n[index] * 3) throw fail('invalid_argument', `pose: has ${a.length / 3} vertices, the collider ${n[index]}`, { field });
      const bad = a.findIndex((v) => !Number.isFinite(v));
      if (bad >= 0) throw fail('invalid_argument', `pose: value ${bad} is ${a[bad]}, needs finite numbers`, { field });
    }
    this._checkDead(); // after the arguments, as in _step
    if (this._pending === 0) {
      try {
        if (isMatrix) this._engine.setColliderTransform(index, a);
        else this._engine.setColliderPose(index, a);
      } catch (err) {
        this._poseErrors.delete(index); // this refusal is the collider's latest: an older one is stale
        throw poseRefused(index, isMatrix, err, this.backend);
      }
      this._poseErrors.delete(index);
      return;
    }
    const copy = Float32Array.from(a); // the caller may reuse its array
    if (!this._slot) {
      // One queue entry applies every pose set until the next step() call.
      const slot = new Map();
      this._slot = slot;
      this._pending++;
      this._queue = this._queue
        .then(() => {
          if (this._slot === slot) this._slot = null; // later poses take a new entry
          // Every entry is tried: one collider's refusal does not drop the others.
          for (const [i, p] of slot) {
            try {
              if (p.isMatrix) this._engine.setColliderTransform(i, p.copy);
              else this._engine.setColliderPose(i, p.copy);
              this._poseErrors.delete(i);
            } catch (err) {
              this._poseErrors.delete(i); // re-insert: call order of the latest pose
              this._poseErrors.set(i, poseRefused(i, p.isMatrix, err, this.backend));
            }
          }
        })
        .finally(() => {
          this._pending--;
        });
    }
    this._slot.delete(index); // re-insert: keeps call order across colliders
    this._slot.set(index, { isMatrix, copy });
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
    this._slot = null; // poses set after this call wait for this step
    this._pending++;
    const run = this._queue
      .then(() => this._step(frames, onFrame))
      .finally(() => {
        this._pending--;
      });
    this._queue = run.catch(() => {});
    return run;
  }
  async _step(frames, onFrame) {
    void this._engine; // throws "freed" once freed
    // The step's own arguments first: a bad call leaves pose refusals for the next step.
    const max = this._maxFrames;
    if (!Number.isInteger(frames) || frames < 1 || frames > max) {
      throw fail('invalid_argument', `frames must be a whole number in 1..${max}, got ${frames}`, { field: 'frames' });
    }
    if (onFrame != null && typeof onFrame !== 'function') throw fail('invalid_argument', 'onFrame must be a function', { field: 'onFrame' });
    // A dead cloth refuses with why first: not "step fewer frames", not the
    // poses it refused for it, and check_work never runs on a dead engine.
    if (this._e.dead) this._poseErrors.clear();
    this._checkDead();
    // The whole call against the work budget (with onFrame the engine only
    // ever sees one frame at a time), also before the pose refusals, so an
    // over-budget call leaves them for the next step.
    if (typeof this._engine.checkWork === 'function') this._engine.checkWork(frames);
    if (this._poseErrors.size) {
      const [err, ...rest] = this._poseErrors.values(); // the first collider refused
      this._poseErrors.clear();
      err.others = rest.map((e) => ({ collider: e.collider, error: e }));
      err.error.others = rest.map((e) => ({ collider: e.collider, message: e.message }));
      throw err;
    }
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
  // An engine that can no longer step (its `dead` says why): op_failed.
  _checkDead() {
    const why = this._e?.dead;
    if (why) throw fail('op_failed', `cloth: ${why}; build a new cloth`, { hint: 'create a new one with meshforge.cloth(...)' });
  }
  /**
   * `{backend, preset, frames, rms_speed, max_strain, max_stretch,
   * max_compression, worst_edges, penetrations, pins_bound, ...}`.
   * `opts`: `{worstEdges?: 0..1024 (default 0: none), crossings?: boolean}`;
   * with `crossings: true` also `crossings: {count, pairs}`, the triangle
   * pairs (of `indices`) passing through each other now.
   */
  report(opts) {
    const o = reportOptions(opts);
    return { ...this._engine.report(o), fallback: this.fallback };
  }
  /**
   * Untangles the cloth where it passes through itself (the engine's
   * `untangle`): crossing regions are pulled apart, smoothed and drawn back
   * towards their rest lengths, then pushed out of the colliders; pins
   * never move, and a run that gains nothing changes nothing. Runs after
   * the steps called before it (in call order, like a pose). Resolves to
   * `{before, before_complete, after, complete, rounds, moved, max_move}`.
   * The CPU backend only: another backend rejects with op_failed.
   */
  untangle(opts) {
    // Bad options reject (as step() does), before anything queues.
    let o;
    try {
      o = untangleOptions(opts);
    } catch (e) {
      return Promise.reject(e);
    }
    this._pending++;
    const run = this._queue
      .then(() => {
        void this._engine; // throws "freed" once freed
        this._checkDead();
        if (typeof this._engine.untangle !== 'function') {
          throw fail('op_failed', `cloth.untangle runs on the CPU backend only (this cloth runs on ${this.backend})`, { hint: 'create the cloth with backend: "cpu"' });
        }
        try {
          return this._engine.untangle(o);
        } catch (e) {
          // The engine names snake_case fields: give the caller's names.
          const f = e instanceof MeshforgeError ? e.error?.field : undefined;
          if (f && UNTANGLE_JS[f]) e.error.field = UNTANGLE_JS[f];
          throw e;
        }
      })
      .finally(() => {
        this._pending--;
      });
    this._queue = run.catch(() => {});
    return run;
  }
  /** Bytes the simulation holds. */
  memoryBytes() {
    return this._engine.memoryBytes();
  }
  free() {
    if (this._e) {
      // Keep what the engine says while it still can: the backend, and a
      // mid-run hand-over (the fallback getter records it).
      this._lastBackend = this._e.backend;
      void this.fallback;
    }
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
      const verts = o.colliders.map((c) => c.positions.length / 3);
      if (want === 'cpu') return new Cloth(cpuEngine(o, ctx), [], verts);
      const cpuOnly = cpuOnlyReason(o.solver);
      if (want !== 'auto') {
        const f = reg.get(want);
        if (!f) {
          throw fail('backend_unavailable', `cloth backend '${want}' is not available in this build`, {
            field: 'backend',
            available: ['auto', ...reg.keys(), 'cpu'],
            hint: 'use backend "auto" (best available) or "cpu"',
          });
        }
        // As natively: options only the CPU engine has run there, and the
        // reason is the fallback entry (the backend is not tried).
        if (cpuOnly) return new Cloth(cpuEngine(o, ctx), [{ backend: want, reason: cpuOnly }], verts);
        const e = await f(o, ctx);
        if (!e) throw fail('backend_unavailable', `cloth backend '${want}' cannot run here`, { field: 'backend', hint: 'use backend "auto" to fall back to the CPU' });
        return new Cloth(e, [], verts);
      }
      const fallback = [];
      for (const name of AUTO_ORDER) {
        const f = reg.get(name);
        if (!f) continue;
        if (cpuOnly) {
          fallback.push({ backend: name, reason: cpuOnly });
          continue;
        }
        let e = null;
        try {
          e = await f(o, ctx); // a sync factory works too
        } catch (err) {
          fallback.push({ backend: name, reason: String(err?.message ?? err) });
          continue;
        }
        if (e) return new Cloth(e, fallback, verts);
        fallback.push({ backend: name, reason: 'cannot run here (the factory returned null)' });
      }
      return new Cloth(cpuEngine(o, ctx), fallback, verts);
    },
  };
}

/** garment() options (camelCase) -> the wasm T-shirt's JSON keys. */
const TSHIRT_KEYS = {
  chest: 'chest',
  length: 'length',
  sleeveLength: 'sleeve_length',
  cuff: 'cuff',
  neckWidth: 'neck_width',
  neckDepth: 'neck_depth',
  backNeckDepth: 'back_neck_depth',
  shoulderWidth: 'shoulder_width',
  shoulderDrop: 'shoulder_drop',
  armholeDepth: 'armhole_depth',
  capHeight: 'cap_height',
  targetVertices: 'target_vertices',
  band: 'band',
  fit: 'fit',
};
const GARMENT_USAGE = 'meshforge.garment({ kind: "tshirt", targetVertices: 6000, chest: 1.04, form: {positions, indices} })';

/**
 * A garment sewn from a pattern and placed around a form (the wasm
 * `garment_tshirt`): `{kind, positions, indices, pins, pattern, render, report}`,
 * ready for `cloth({mesh: {positions, indices}, pins: [{vertices: pins, collider: 0}], ...})`;
 * `pattern` (u, v per triangle corner) is for `cloth({..., rest: {pattern}})`.
 * `render`: per panel vertex `{source, uv, edgeDistance, edgeKind, edgeAlong, indices}`
 * (see meshforge.d.ts `GarmentRender`).
 */
export function garment(glue, opts = {}) {
  if (opts == null || typeof opts !== 'object' || Array.isArray(opts)) {
    throw fail('invalid_argument', 'garment options must be an object', { field: 'options', hint: GARMENT_USAGE });
  }
  if (!glue.garment_tshirt) {
    throw fail('not_in_build', 'this build has no garments: use meshforge.js (the full build) or meshforge-cloth.js (the cloth-only build)');
  }
  const kind = opts.kind ?? 'tshirt';
  if (kind !== 'tshirt') throw fail('invalid_argument', `garment kind '${kind}' is not known; one of: tshirt`, { field: 'kind', hint: GARMENT_USAGE });
  const json = {};
  for (const [k, v] of Object.entries(opts)) {
    if (k === 'kind' || k === 'form') continue;
    const j = TSHIRT_KEYS[k];
    if (!j) {
      const lc = k.replace(/[_-]([a-z])/g, (_, c) => c.toUpperCase()).toLowerCase();
      const near = Object.keys(TSHIRT_KEYS).find((n) => n.toLowerCase() === lc);
      throw fail('invalid_argument', `unknown garment option '${k}'`, { field: k, reason: 'unknown option', hint: `${near ? `did you mean '${near}'? ` : ''}${GARMENT_USAGE}` });
    }
    json[j] = v;
  }
  const form = opts.form;
  if (form != null && (!form.positions || !form.indices)) {
    throw fail('invalid_argument', 'form needs positions and indices (triangles)', { field: 'form', hint: GARMENT_USAGE });
  }
  const fp = form ? f32(form.positions, 'form.positions') : new Float32Array(0);
  const fi = form ? u32(form.indices, 'form.indices') : new Uint32Array(0);
  let g;
  try {
    g = glue.garment_tshirt(JSON.stringify(json), fp, fi);
  } catch (e) {
    // "capHeight: is too tall ..." names an option: invalid_argument with
    // its field. Anything else (a pattern that could not be sewn or
    // meshed) is op_failed.
    const msg = String(e?.message ?? e);
    const field = /^([A-Za-z_ .\[\]0-9]+): /.exec(msg)?.[1];
    if (field && (field in TSHIRT_KEYS || field === 'form' || field.startsWith('form.') || field === 'options')) {
      throw new MeshforgeError({ code: 'invalid_argument', message: msg, field, hint: GARMENT_USAGE }, { cause: e });
    }
    throw new MeshforgeError({ code: 'op_failed', message: msg }, { cause: e });
  }
  try {
    return {
      kind,
      positions: g.positions(),
      indices: g.indices(),
      pins: g.pins(),
      pattern: g.pattern(),
      render: {
        source: g.render_source(),
        uv: g.render_uv(),
        edgeDistance: g.render_edge_distance(),
        edgeKind: g.render_edge_kind(),
        edgeAlong: g.render_edge_along(),
        indices: g.render_indices(),
      },
      report: JSON.parse(g.report_json()),
    };
  } finally {
    g.free();
  }
}
