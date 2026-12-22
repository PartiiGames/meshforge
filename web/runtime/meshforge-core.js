// meshforge browser runtime: the API shared by meshforge.js (full build)
// and meshforge-weights.js (weights-only build). Plain ES module, no
// bundler, no three.js import: pass your THREE to toThree().
//
// SPDX-License-Identifier: MIT OR Apache-2.0

// The release this file ships in ("0.5.0"); scripts/partii-release.sh
// writes it into the release copy. null in the source tree.
const RELEASE = null;

import { clothBackends, garment as makeGarment } from './meshforge-cloth-core.js';

/**
 * Thrown by calls that cannot return an `{ok:false}` reply. `code` is an
 * ErrorCode; `error` is the same object a failed reply carries (`message`,
 * usually `hint`, and `field` when an argument is at fault).
 */
export class MeshforgeError extends Error {
  constructor(error, options) {
    super(error?.message ?? String(error), options);
    this.name = 'MeshforgeError';
    this.code = error?.code ?? 'error';
    this.error = error;
  }
}

const fail = (code, message, extra = {}) => new MeshforgeError({ code, message, ...extra });

const SESSION_LIMITS = { maxFaces: 1 << 24, maxTotalFaces: 1 << 26 };

/** Checks session options: known keys, whole numbers in range. */
function sessionOptions(opts) {
  if (opts == null) return { maxFaces: 0, maxTotalFaces: 0 };
  const keys = Object.keys(SESSION_LIMITS);
  const usage = 'Session options: maxFaces (faces per object, default 200000) and maxTotalFaces (all objects, default 1000000), e.g. meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 })';
  if (typeof opts !== 'object' || Array.isArray(opts)) {
    throw fail('invalid_argument', `session options must be an object, got ${Array.isArray(opts) ? 'an array' : typeof opts}`, { field: 'options', reason: 'not an object', expected: 'object', hint: usage });
  }
  for (const k of Object.keys(opts)) {
    if (keys.includes(k)) continue;
    const camel = k.replace(/[_-]([a-z])/g, (_, c) => c.toUpperCase());
    const near = keys.find((n) => n.toLowerCase() === camel.toLowerCase());
    throw fail('invalid_argument', `unknown session option '${k}'`, {
      field: k,
      reason: 'unknown option',
      hint: `${near ? `did you mean '${near}'? ` : ''}${usage}`,
    });
  }
  const out = {};
  for (const k of keys) {
    const v = opts[k];
    if (v === undefined) {
      out[k] = 0;
      continue;
    }
    const max = SESSION_LIMITS[k];
    if (typeof v !== 'number' || !Number.isInteger(v) || v < 1 || v > max) {
      throw fail('invalid_argument', `${k} must be a whole number from 1 to ${max}, got ${typeof v === 'number' ? v : JSON.stringify(v)}`, {
        field: k,
        reason: typeof v !== 'number' ? 'not a number' : !Number.isInteger(v) ? 'not a whole number' : v < 1 ? 'below 1' : `above ${max}`,
        valid_range: `1 <= ${k} <= ${max}`,
        expected: 'int',
        hint: `leave ${k} out for the default, or pass a whole number such as 5000. ${usage}`,
      });
    }
    out[k] = v;
  }
  return out;
}

const b64 = (s) => {
  if (typeof Uint8Array.fromBase64 === 'function') return Uint8Array.fromBase64(s);
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
};

const bytesOf = (x, what) => {
  if (x instanceof Uint8Array) return x;
  if (x instanceof ArrayBuffer) return new Uint8Array(x);
  if (ArrayBuffer.isView(x)) return new Uint8Array(x.buffer, x.byteOffset, x.byteLength);
  throw new MeshforgeError({ code: 'invalid_argument', field: what, message: `${what} must be a Uint8Array or ArrayBuffer of glb bytes` });
};

const glbReply = (r) => {
  const rep = JSON.parse(r.report_json());
  rep.glb = rep.ok ? r.glb() : null;
  r.free();
  return rep;
};

/**
 * Builds the runtime API over one wasm-bindgen glue module.
 * @param {object} glue      the wasm-bindgen `--target web` module
 * @param {object} cfg       {variant, wasmUrl, moduleUrl}
 */
export function createApi(glue, cfg) {
  let ready = null;
  let info = null;
  let memory = null;
  const cloths = clothBackends();

  const needInit = () => {
    if (!info) throw fail('not_initialized', 'call `await meshforge.init()` first', { hint: 'await meshforge.init() once at start-up, before any other meshforge call' });
  };

  /**
   * Loads the .wasm (next to this module unless `src` says otherwise:
   * a URL, a string, bytes or a WebAssembly.Module). Safe to call many times.
   */
  async function init(src) {
    if (!ready) {
      ready = (async () => {
        const t0 = performance.now();
        let input = src ?? cfg.wasmUrl;
        if (typeof input === 'string') input = new URL(input, globalThis.location?.href ?? cfg.moduleUrl);
        if (input instanceof URL && input.protocol === 'file:') {
          // Node: fetch() cannot read file: URLs.
          const fs = await import('node:fs/promises');
          input = await fs.readFile(input);
        }
        const exports = await glue.default({ module_or_path: input });
        memory = exports.memory;
        const [crateVersion, features] = glue.build_info().split(' ');
        info = {
          version: RELEASE ?? crateVersion,
          crateVersion,
          features: features ? features.split(',') : [],
          variant: cfg.variant,
          initMs: performance.now() - t0,
        };
        return info;
      })().catch((e) => {
        ready = null; // init() can be retried
        if (e instanceof MeshforgeError) throw e;
        throw new MeshforgeError(
          {
            code: 'init_failed',
            message: `meshforge could not load its .wasm: ${e?.message ?? e}`,
            hint: 'check the network and that the .wasm next to meshforge.js is served as application/wasm; call init() again to retry, or fall back to prebuilt .glb files',
          },
          { cause: e },
        );
      });
    }
    return ready;
  }

  class Session {
    constructor(opts = {}) {
      needInit();
      if (!glue.Session) {
        throw new MeshforgeError({ code: 'not_in_build', message: `this is the ${cfg.variant}-only build: modelling sessions need meshforge.js (the full build)` });
      }
      const { maxFaces, maxTotalFaces } = sessionOptions(opts);
      this._ws = maxFaces || maxTotalFaces ? glue.Session.with_limits(maxFaces, maxTotalFaces) : new glue.Session();
    }

    /** The wasm session; throws `freed` after free(). */
    get _s() {
      if (!this._ws) throw fail('freed', 'this session was freed', { hint: 'create a new one with meshforge.session(); a freed session cannot be used again' });
      return this._ws;
    }

    /**
     * Applies a command object, an array of them (one undo step), or JSON
     * text. Returns the parsed reply; never throws on a bad command.
     */
    apply(cmd) {
      return JSON.parse(this._s.apply_json(typeof cmd === 'string' ? cmd : JSON.stringify(cmd)));
    }
    undo(steps = 1) {
      return this.apply({ op: 'undo', steps });
    }
    redo(steps = 1) {
      return this.apply({ op: 'redo', steps });
    }
    /** Object names in creation order. */
    objects() {
      return Array.from(this._s.object_names());
    }
    /** `{undo, redo}` steps available. */
    history() {
      const [undo, redo] = this._s.history();
      return { undo, redo };
    }
    /** `{maxFaces, maxTotalFaces, totalFaces}`. */
    limits() {
      const [maxFaces, maxTotalFaces, totalFaces] = this._s.limits();
      return { maxFaces, maxTotalFaces, totalFaces };
    }
    /** `{domain: "faces"|"vertices", ids: Uint32Array}`, or null without that object. */
    selection(name) {
      const domain = this._s.selection_domain(name);
      return domain ? { domain, ids: this._s.selection(name) } : null;
    }
    /**
     * Indexed triangle data for three.js, modifiers applied (cage:true skips
     * them). Normals as export_glb: "object" (default: the object's own
     * shading, auto smooth at angleDeg without it), "auto" (hard edges over
     * angleDeg), "flat", "smooth", "keep". Throws MeshforgeError `unknown_object` if
     * the object does not exist.
     */
    meshData(name, { normals = 'object', angleDeg = 30, cage = false } = {}) {
      const s = this._s;
      let d;
      try {
        d = s.render_data(String(name), normals, angleDeg, cage);
      } catch (e) {
        const msg = String(e?.message ?? e);
        const field = /angle/.test(msg) ? 'angleDeg' : 'normals';
        throw fail('invalid_argument', msg, { field, hint: 'normals is "object", "auto", "flat", "smooth" or "keep"; angleDeg is 0..180, e.g. s.meshData(name, { normals: "auto", angleDeg: 30 })' });
      }
      if (!d) {
        const available = Array.from(s.object_names());
        throw fail('unknown_object', `meshData: no object named ${JSON.stringify(name)}`, {
          name,
          available,
          hint: available.length ? `objects in this session: ${available.join(', ')} (s.objects() lists them)` : 'the session is empty: create an object first, e.g. {"op":"create_primitive","kind":"cube","name":"box"}',
        });
      }
      const g = d.groups();
      const groups = [];
      for (let i = 0; i < g.length; i += 3) groups.push({ start: g[i], count: g[i + 1], material: g[i + 2] });
      const out = {
        positions: d.positions(),
        normals: d.normals(),
        uvs: d.uvs() ?? null,
        indices: d.indices(),
        triFaces: d.tri_faces(),
        groups,
        materials: JSON.parse(d.materials_json()),
      };
      d.free();
      return out;
    }
    /** Binary glTF of the named objects (default: every object not hidden with set_visibility; includeHidden: true adds hidden ones). Throws MeshforgeError on failure. */
    exportGlb(names, { normals, angleDeg, applyModifiers, includeHidden } = {}) {
      const cmd = { op: 'export_glb' };
      if (names != null) cmd.objects = Array.isArray(names) ? names : [names];
      if (normals != null) cmd.normals = normals;
      if (angleDeg != null) cmd.angle_deg = angleDeg;
      if (applyModifiers != null) cmd.apply_modifiers = applyModifiers;
      if (includeHidden != null) cmd.include_hidden = includeHidden;
      const r = this.apply(cmd);
      if (!r.ok) throw new MeshforgeError(r.error);
      return b64(r.result.glb_base64);
    }
    /** Frees the wasm memory of this session. Using it afterwards throws `freed`. */
    free() {
      this._ws?.free();
      this._ws = null;
    }
  }

  const needFn = (name, feature) => {
    needInit();
    if (!glue[name]) throw new MeshforgeError({ code: 'not_in_build', message: `${name} needs the ${feature} feature, which this build does not have` });
    return glue[name];
  };

  /** Skins `body` (glb) to the skeleton in `skeleton` (glb). Reply `{ok, ...report, glb}`. */
  function autoWeights(body, skeleton, opts = {}) {
    const f = needFn('auto_weights_glb', 'weights');
    return glbReply(f(bytesOf(body, 'body'), bytesOf(skeleton, 'skeleton'), JSON.stringify(opts)));
  }
  /** Copies skin weights from `source` (skinned glb) onto `target` (glb). */
  function transferWeights(source, target, opts = {}) {
    const f = needFn('transfer_weights_glb', 'weights');
    return glbReply(f(bytesOf(source, 'source'), bytesOf(target, 'target'), JSON.stringify(opts)));
  }
  /** Simplifies every mesh of a glb. */
  function decimate(glb, opts = {}) {
    const f = needFn('decimate_glb', 'decimate');
    return glbReply(f(bytesOf(glb, 'glb'), JSON.stringify(opts)));
  }
  /** Bytes of wasm memory held (grows, never shrinks; freed sessions' memory is reused). */
  function memoryBytes() {
    needInit();
    return glue.wasm_memory_bytes();
  }
  /** The command API schema (ops, fields, selector, modifiers, error codes). */
  function schema() {
    return JSON.parse(needFn('ops_schema_json', 'command')());
  }

  /**
   * A cloth simulation (garment + moving colliders + bound pins), stepped
   * frame by frame: see meshforge-cloth-core.js and meshforge.d.ts. Async
   * so a GPU backend can start; `backend` "auto" | "cpu" | "gpu".
   */
  async function cloth(opts) {
    needInit();
    return cloths.create(opts, { glue, memory });
  }

  return {
    init,
    session: (opts) => new Session(opts),
    cloth,
    /** Adds a cloth backend (see meshforge-cloth-core.js): `factory(opts, ctx) -> Promise<engine | null>`. */
    registerClothBackend: (name, factory) => cloths.register(name, factory),
    /** Cloth backends "auto" can pick, in order (always ends with "cpu"). */
    clothBackends: () => cloths.names(),
    /** Cloth presets: [{name, density, stretch, shear, bend, damping}]. */
    clothPresets: () => JSON.parse(needFn('cloth_presets_json', 'cloth')()),
    /** A garment sewn from a pattern around a form: `{positions, indices, pins, render, report}` (see meshforge.d.ts). */
    garment: (opts) => {
      needInit();
      return makeGarment(glue, opts);
    },
    autoWeights,
    transferWeights,
    decimate,
    schema,
    memoryBytes,
    toThree,
    worker: (opts) => startWorker(cfg, opts),
    createWorker: (opts) => startWorker(cfg, opts),
    get info() {
      return info;
    },
    /** The release version ("0.5.0"), known before init(). */
    version: RELEASE,
    MeshforgeError,
  };
}

/**
 * Builds (or refreshes) a THREE.Mesh from meshData(): BufferGeometry with
 * position/normal/uv/index and groups, one MeshStandardMaterial per group.
 * Pass `{mesh}` to update an existing mesh in place (old geometry and
 * materials are disposed). Sets mesh.userData.triFaces: raycast
 * `faceIndex` -> meshforge face id.
 */
export function toThree(THREE, data, { mesh, material } = {}) {
  if (!THREE?.BufferGeometry) {
    throw fail('invalid_argument', 'toThree needs your three.js namespace as its first argument', { field: 'THREE', hint: 'import * as THREE from "three"; then meshforge.toThree(THREE, s.meshData(name))' });
  }
  if (!data?.positions || !data?.indices) {
    throw fail('invalid_argument', `toThree needs meshData() output, got ${data === null ? 'null' : typeof data}`, {
      field: 'data',
      hint: 'pass s.meshData(name) for an object that exists (s.objects() lists them); check the reply of the command that should have made it',
    });
  }
  const geo = new THREE.BufferGeometry();
  geo.setAttribute('position', new THREE.BufferAttribute(data.positions, 3));
  geo.setAttribute('normal', new THREE.BufferAttribute(data.normals, 3));
  if (data.uvs) geo.setAttribute('uv', new THREE.BufferAttribute(data.uvs, 2));
  geo.setIndex(new THREE.BufferAttribute(data.indices, 1));
  for (const g of data.groups) geo.addGroup(g.start, g.count, g.material);
  geo.computeBoundingSphere();
  geo.computeBoundingBox();
  const mats = data.materials.map((m) => {
    const opts = { color: new THREE.Color().setRGB(m.color[0], m.color[1], m.color[2], THREE.LinearSRGBColorSpace), metalness: m.metallic, roughness: m.roughness };
    if (m.color[3] < 1) Object.assign(opts, { transparent: true, opacity: m.color[3] });
    const mat = new THREE.MeshStandardMaterial({ ...opts, ...material });
    mat.name = m.name;
    return mat;
  });
  if (mesh) {
    mesh.geometry?.dispose();
    for (const m of [].concat(mesh.material ?? [])) m?.dispose?.();
    mesh.geometry = geo;
    mesh.material = mats;
  } else {
    mesh = new THREE.Mesh(geo, mats);
  }
  mesh.userData.triFaces = data.triFaces;
  return mesh;
}

// ---------------------------------------------------------------------------
// Worker: the same API, async, in a module Worker.

const transferables = (v, out = []) => {
  if (!v || typeof v !== 'object') return out;
  if (ArrayBuffer.isView(v)) out.push(v.buffer);
  else if (Array.isArray(v)) v.forEach((x) => transferables(x, out));
  else for (const k in v) transferables(v[k], out);
  return out;
};
export { transferables as _transferables };

/**
 * Starts meshforge-worker.js. Browsers refuse `new Worker(crossOriginURL)`,
 * and meshforge is served from a shared origin (CORS *): cross-origin, we
 * start a same-origin `blob:` module whose only line imports the worker
 * script by its absolute URL (module imports may be cross-origin with CORS),
 * then send it the absolute module and wasm URLs in the init message. The
 * worker imports no bare specifiers (workers have no import map).
 * Same-origin, the script is loaded directly.
 */
async function startWorker(cfg, opts = {}) {
  if (typeof Worker === 'undefined') throw fail('not_supported', 'Worker is not available here', { hint: 'use the main-thread API: meshforge.session()' });
  const url = new URL('./meshforge-worker.js', cfg.moduleUrl);
  let w;
  let blobUrl = null;
  if (globalThis.location && url.origin === globalThis.location.origin) {
    w = new Worker(url, { type: 'module', name: 'meshforge' });
  } else {
    blobUrl = URL.createObjectURL(new Blob([`import ${JSON.stringify(url.href)};\n`], { type: 'text/javascript' }));
    w = new Worker(blobUrl, { type: 'module', name: 'meshforge' });
  }
  let next = 1;
  const pending = new Map();
  const failAll = (err) => {
    for (const p of pending.values()) p.reject(err);
    pending.clear();
  };
  w.onmessage = (e) => {
    const { id, result, error } = e.data;
    const p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    error ? p.reject(new MeshforgeError(error)) : p.resolve(result);
  };
  w.onerror = (e) => {
    e.preventDefault?.();
    failAll(fail('worker_error', e.message || 'meshforge worker failed to load', { hint: "the page's CSP may block blob: workers; use the main-thread API (meshforge.session())" }));
  };
  const call = (method, ...args) =>
    new Promise((resolve, reject) => {
      const id = next++;
      pending.set(id, { resolve, reject });
      w.postMessage({ id, method, args });
    });
  try {
    // Absolute URLs only: a worker has no import map and a blob: base URL.
    const wasmUrl = String(opts.wasmUrl ? new URL(opts.wasmUrl, globalThis.location?.href) : cfg.wasmUrl);
    const info = await call('init', cfg.moduleUrl, wasmUrl);
    if (blobUrl) URL.revokeObjectURL(blobUrl);

    const session = async (sopts = {}) => {
      const sid = await call('session', sopts);
      const m = (name) => (...args) => call('s', sid, name, ...args);
      return {
        apply: m('apply'),
        undo: m('undo'),
        redo: m('redo'),
        objects: m('objects'),
        history: m('history'),
        limits: m('limits'),
        selection: m('selection'),
        meshData: m('meshData'),
        exportGlb: m('exportGlb'),
        free: m('free'),
      };
    };
    return {
      info,
      session,
      autoWeights: (...a) => call('autoWeights', ...a),
      transferWeights: (...a) => call('transferWeights', ...a),
      decimate: (...a) => call('decimate', ...a),
      schema: () => call('schema'),
      toThree,
      terminate() {
        w.terminate();
        failAll(fail('terminated', 'worker terminated', { hint: 'start a new one with meshforge.worker()' }));
      },
    };
  } catch (e) {
    w.terminate();
    throw e;
  }
}
