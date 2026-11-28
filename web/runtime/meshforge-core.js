// meshforge browser runtime: the API shared by meshforge.js (full build)
// and meshforge-weights.js (weights-only build). Plain ES module, no
// bundler, no three.js import: pass your THREE to toThree().
//
// SPDX-License-Identifier: MIT OR Apache-2.0

/** Thrown by calls that cannot return an `{ok:false}` reply. */
export class MeshforgeError extends Error {
  constructor(error) {
    super(error?.message ?? String(error));
    this.name = 'MeshforgeError';
    this.code = error?.code ?? 'error';
    this.error = error;
  }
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

  const needInit = () => {
    if (!info) throw new MeshforgeError({ code: 'not_initialized', message: 'call `await meshforge.init()` first' });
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
        await glue.default({ module_or_path: input });
        const [version, features] = glue.build_info().split(' ');
        info = { version, features: features ? features.split(',') : [], variant: cfg.variant, initMs: performance.now() - t0 };
        return info;
      })().catch((e) => {
        ready = null;
        throw e;
      });
    }
    return ready;
  }

  class Session {
    constructor(opts = {}) {
      needInit();
      if (!glue.Session) {
        throw new MeshforgeError({ code: 'not_in_build', message: 'this is the weights-only build: modelling sessions need meshforge.js (the full build)' });
      }
      const { maxFaces = 0, maxTotalFaces = 0 } = opts;
      this._s = maxFaces || maxTotalFaces ? glue.Session.with_limits(maxFaces, maxTotalFaces) : new glue.Session();
    }

    /** Applies a command object, an array of them, or JSON text. Returns the parsed reply. */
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
     * them). Normals as export_glb: "auto" (hard edges over angleDeg),
     * "flat", "smooth", "keep". Returns null if the object does not exist.
     */
    meshData(name, { normals = 'auto', angleDeg = 30, cage = false } = {}) {
      let d;
      try {
        d = this._s.render_data(name, normals, angleDeg, cage);
      } catch (e) {
        throw new MeshforgeError({ code: 'invalid_argument', field: 'normals', message: String(e?.message ?? e) });
      }
      if (!d) return null;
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
    /** Binary glTF of the named objects (default: all). Throws MeshforgeError on failure. */
    exportGlb(names, { normals, angleDeg, applyModifiers } = {}) {
      const cmd = { op: 'export_glb' };
      if (names != null) cmd.objects = Array.isArray(names) ? names : [names];
      if (normals != null) cmd.normals = normals;
      if (angleDeg != null) cmd.angle_deg = angleDeg;
      if (applyModifiers != null) cmd.apply_modifiers = applyModifiers;
      const r = this.apply(cmd);
      if (!r.ok) throw new MeshforgeError(r.error);
      return b64(r.result.glb_base64);
    }
    /** Frees the wasm memory of this session. */
    free() {
      this._s?.free();
      this._s = null;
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
  /** The command API schema (ops, fields, selector, modifiers, error codes). */
  function schema() {
    return JSON.parse(needFn('ops_schema_json', 'command')());
  }

  return {
    init,
    session: (opts) => new Session(opts),
    autoWeights,
    transferWeights,
    decimate,
    schema,
    toThree,
    worker: (opts) => startWorker(cfg, opts),
    createWorker: (opts) => startWorker(cfg, opts),
    get info() {
      return info;
    },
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
  if (typeof Worker === 'undefined') throw new MeshforgeError({ code: 'not_supported', message: 'Worker is not available here' });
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
    failAll(new MeshforgeError({ code: 'worker_error', message: e.message || 'meshforge worker failed to load' }));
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
        failAll(new MeshforgeError({ code: 'terminated', message: 'worker terminated' }));
      },
    };
  } catch (e) {
    w.terminate();
    throw e;
  }
}
