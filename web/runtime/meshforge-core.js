// meshforge browser runtime: the API shared by meshforge.js (full build)
// and meshforge-weights.js (weights-only build). Plain ES module, no
// bundler, no three.js import: pass your THREE to toThree().
//
// SPDX-License-Identifier: MIT OR Apache-2.0

// The release this file ships in ("0.7.0"); scripts/partii-release.sh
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

/**
 * Fills in the image bytes `data` came without from `files` (key -> bytes),
 * keeps its new ones there and drops those the session no longer holds.
 * `asked`: the files as they were when `data` was asked for (a worker's
 * reply may arrive after a later one has dropped them).
 */
const withFiles = (data, files, asked = files) => {
  const { liveImages, ...out } = data;
  for (const im of out.images) if (im.bytes) files.set(im.key, im.bytes);
  for (const im of out.images) im.bytes ??= files.get(im.key) ?? asked.get(im.key) ?? null;
  const live = new Set(liveImages);
  for (const k of files.keys()) if (!live.has(k)) files.delete(k);
  return out;
};

/** Keys of the files still there (not ones a caller transferred away). */
const held = (files) => [...files.keys()].filter((k) => files.get(k).length);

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
    /** Image files JS has a copy of: content key -> bytes. */
    _files = new Map();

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
     * the object does not exist. Image files are copied out of wasm once
     * and shared by every later call.
     */
    meshData(name, opts) {
      return withFiles(this._meshData(name, opts, held(this._files)), this._files);
    }
    /** meshData with image bytes only for keys not in `have` (the worker sends these over). */
    _meshData(name, { normals = 'object', angleDeg = 30, cage = false } = {}, have = []) {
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
      try {
        const g = d.groups();
        const groups = [];
        for (let i = 0; i < g.length; i += 3) groups.push({ start: g[i], count: g[i + 1], material: g[i + 2] });
        const out = {
          positions: d.positions(),
          normals: d.normals(),
          uvs: d.uvs() ?? null,
          extraUvs: Array.from({ length: Math.max(0, d.uv_sets() - 1) }, (_, i) => d.uv_set(i + 1)),
          colors: d.colors() ?? null,
          tangents: d.tangents() ?? null,
          indices: d.indices(),
          triFaces: d.tri_faces(),
          groups,
          materials: JSON.parse(d.materials_json()),
          textures: JSON.parse(d.textures_json()),
          images: JSON.parse(d.images_json()),
        };
        const sent = new Set(have);
        out.images.forEach((im, i) => {
          im.bytes = sent.has(im.key) ? null : (d.image_bytes(i) ?? null);
          sent.add(im.key);
        });
        out.liveImages = s.image_keys();
        return out;
      } finally {
        d.free();
      }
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
      this._files.clear();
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
    texturesReady,
    worker: (opts) => startWorker(cfg, opts),
    createWorker: (opts) => startWorker(cfg, opts),
    get info() {
      return info;
    },
    /** The release version ("0.7.0"), known before init(). */
    version: RELEASE,
    MeshforgeError,
  };
}

// ---------------------------------------------------------------------------
// three.js: materials and textures as three's GLTFLoader makes them from the
// exported glb.

const NEEDS = [
  'Texture', 'Source', 'Vector2', 'SRGBColorSpace', 'RepeatWrapping', 'ClampToEdgeWrapping', 'MirroredRepeatWrapping', 'NearestFilter', 'LinearFilter',
  'NearestMipmapNearestFilter', 'LinearMipmapNearestFilter', 'NearestMipmapLinearFilter', 'LinearMipmapLinearFilter',
];
/** Why there are no textures here (then materials are plain, as in 0.6.0), or null. */
const noTextures = (THREE) => {
  const missing = NEEDS.filter((k) => THREE[k] === undefined);
  if (missing.length) return `the THREE you passed has no ${missing.join(', ')}`;
  return typeof createImageBitmap === 'function' || typeof Image === 'function' ? null : 'images cannot be decoded here (no createImageBitmap)';
};

/** Decodes an image file as GLTFLoader does: no premultiplied alpha, no colour profile. */
async function decodeImage({ bytes, uri, mimeType }) {
  let blob;
  if (bytes) blob = new Blob([bytes], { type: mimeType ?? '' });
  else {
    const r = await fetch(uri);
    if (!r.ok) throw new Error(`${uri}: HTTP ${r.status}`);
    blob = await r.blob();
  }
  try {
    return await createImageBitmap(blob, { premultiplyAlpha: 'none', colorSpaceConversion: 'none' });
  } catch (e) {
    // Older Safari and Firefox lack it, or its options.
    if (typeof Image !== 'function') throw e;
    const img = new Image();
    img.src = URL.createObjectURL(blob);
    try {
      await img.decode();
    } finally {
      URL.revokeObjectURL(img.src);
    }
    return img;
  }
}

const FIRST_WAIT = 1000; // ms before an image that failed is asked for again
const LONGEST_WAIT = 60000; // the wait doubles with each failure up to this

/**
 * The textures in use with one three.js namespace. Each image file is
 * decoded once, each (file, sampler, transform, colour space) is one
 * THREE.Texture shared by every material that wants it. A texture is
 * disposed and forgotten when the last such material is disposed; one whose
 * materials were dropped without dispose() is forgotten when it is
 * collected (the cache holds textures weakly).
 */
class TextureCache {
  constructor(THREE) {
    this.THREE = THREE;
    this.textures = new Map();
    this.images = new Map();
    this.collected = new FinalizationRegistry((entry) => this.drop(entry));
    this.now = () => performance.now(); // tests set their own
  }

  image(file) {
    let im = this.images.get(file.key);
    if (!im) {
      im = { key: file.key, name: file.name, users: 0, source: null, error: null, loading: false, wait: 0, retryAt: 0 };
      this.images.set(file.key, im);
      this.load(im, file);
    }
    return im;
  }

  /** Decodes `file` into `im`. A later try keeps the last error until it succeeds, and warns no second time. */
  load(im, file) {
    im.loading = true;
    im.done = decodeImage(file).then(
      (bitmap) => {
        im.source = new this.THREE.Source(bitmap);
        im.source.needsUpdate = true;
        im.error = null;
        im.wait = 0;
        im.loading = false;
      },
      (e) => {
        if (!im.error) console.warn(`meshforge: could not load the image "${file.name}" (${file.mimeType}): ${e?.message ?? e}`);
        im.error = e;
        im.wait = Math.min(im.wait * 2 || FIRST_WAIT, LONGEST_WAIT);
        im.retryAt = this.now() + im.wait;
        im.loading = false;
      },
    );
  }

  /** One more user of the texture `info` (a glTF textureInfo) of `data` names. */
  acquire(data, info, srgb) {
    const { image, sampler } = data.textures[info.index];
    const file = data.images[image];
    const at = info.extensions?.KHR_texture_transform ?? {};
    const channel = at.texCoord ?? info.texCoord ?? 0;
    const s = sampler ?? {};
    const key = JSON.stringify([file.key, srgb, s.magFilter, s.minFilter, s.wrapS, s.wrapT, channel, at.offset, at.rotation, at.scale]);
    let entry = this.textures.get(key);
    let texture = entry?.ref.deref();
    if (!texture) {
      if (entry) this.drop(entry);
      texture = this.texture(s, channel, at, srgb);
      texture.name = file.name;
      entry = { key, users: 0, image: this.image(file), ref: new WeakRef(texture) };
      entry.image.users++;
      this.textures.set(key, entry);
      this.collected.register(texture, entry, entry);
    }
    // A file at a uri may be there by now; bytes that cannot be read never can.
    // Until its wait is over it counts as failed. No timer: only a call asks again.
    const im = entry.image;
    if (im.error && !im.loading && !file.bytes && this.now() >= im.retryAt) this.load(im, file);
    entry.users++;
    return { entry, texture };
  }

  release(entry) {
    if (--entry.users > 0) return;
    entry.ref.deref()?.dispose();
    this.drop(entry);
  }

  drop(entry) {
    if (entry.dropped) return;
    entry.dropped = true;
    this.collected.unregister(entry);
    if (this.textures.get(entry.key) === entry) this.textures.delete(entry.key);
    if (--entry.image.users === 0) this.images.delete(entry.image.key);
  }

  texture(sampler, channel, at, srgb) {
    const { THREE } = this;
    const wrap = { 33071: THREE.ClampToEdgeWrapping, 33648: THREE.MirroredRepeatWrapping };
    const filter = {
      9728: THREE.NearestFilter,
      9729: THREE.LinearFilter,
      9984: THREE.NearestMipmapNearestFilter,
      9985: THREE.LinearMipmapNearestFilter,
      9986: THREE.NearestMipmapLinearFilter,
      9987: THREE.LinearMipmapLinearFilter,
    };
    const t = new THREE.Texture();
    t.flipY = false;
    t.wrapS = wrap[sampler.wrapS] ?? THREE.RepeatWrapping;
    t.wrapT = wrap[sampler.wrapT] ?? THREE.RepeatWrapping;
    t.magFilter = filter[sampler.magFilter] ?? THREE.LinearFilter;
    t.minFilter = filter[sampler.minFilter] ?? THREE.LinearMipmapLinearFilter;
    t.generateMipmaps = t.minFilter !== THREE.NearestFilter && t.minFilter !== THREE.LinearFilter;
    if (srgb) t.colorSpace = THREE.SRGBColorSpace;
    t.channel = channel;
    if (at.offset) t.offset.fromArray(at.offset);
    if (at.rotation) t.rotation = at.rotation;
    if (at.scale) t.repeat.fromArray(at.scale);
    return t;
  }
}

const caches = new WeakMap(); // THREE namespace -> TextureCache
const cacheOf = (THREE) => caches.get(THREE) ?? caches.set(THREE, new TextureCache(THREE)).get(THREE);
export { cacheOf as _textureCache };

/** Factors of the material extensions three.js draws, as MeshPhysicalMaterial parameters. */
const PHYSICAL = {
  KHR_materials_anisotropy: (e) => ({ anisotropy: e.anisotropyStrength ?? 0, anisotropyRotation: e.anisotropyRotation ?? 0 }),
  KHR_materials_clearcoat: (e) => ({ clearcoat: e.clearcoatFactor ?? 0, clearcoatRoughness: e.clearcoatRoughnessFactor ?? 0 }),
  KHR_materials_dispersion: (e) => ({ dispersion: e.dispersion ?? 0 }),
  KHR_materials_ior: (e) => ({ ior: e.ior ?? 1.5 }),
  KHR_materials_iridescence: (e) => ({
    iridescence: e.iridescenceFactor ?? 0,
    iridescenceIOR: e.iridescenceIor ?? 1.3,
    iridescenceThicknessRange: [e.iridescenceThicknessMinimum ?? 100, e.iridescenceThicknessMaximum ?? 400],
  }),
  KHR_materials_sheen: (e, linear) => ({ sheen: 1, sheenColor: linear(e.sheenColorFactor ?? [0, 0, 0]), sheenRoughness: e.sheenRoughnessFactor ?? 0 }),
  KHR_materials_specular: (e, linear) => ({ specularIntensity: e.specularFactor ?? 1, specularColor: linear(e.specularColorFactor ?? [1, 1, 1]) }),
  KHR_materials_transmission: (e) => ({ transmission: e.transmissionFactor ?? 0 }),
  KHR_materials_volume: (e, linear) => ({
    thickness: e.thicknessFactor ?? 0,
    attenuationDistance: e.attenuationDistance || Infinity,
    attenuationColor: linear(e.attenuationColor ?? [1, 1, 1]),
  }),
};

/**
 * One material of `data`, and a promise when its textures are still being
 * decoded: they are set together once all are. Until then it shows the
 * pictures of `old`, the material it replaces, or its plain colour, or
 * nothing if the texture cuts it out or blends it.
 */
function makeMaterial(THREE, data, m, options, old) {
  const override = { ...options };
  const linear = (c) => new THREE.Color().setRGB(c[0], c[1], c[2], THREE.LinearSRGBColorSpace);
  const { pbrMetallicRoughness: pbr = {}, extensions: ext = {}, ...g } = m.gltf ?? {};
  const unlit = ext.KHR_materials_unlit && THREE.MeshBasicMaterial;
  const mode = m.gltf ? (g.alphaMode ?? 'OPAQUE') : m.color[3] < 1 ? 'BLEND' : 'OPAQUE';
  const p = { color: linear(m.color) };
  if (m.color[3] < 1) p.opacity = m.color[3];
  if (mode === 'BLEND') Object.assign(p, { transparent: true, depthWrite: false });
  if (mode === 'MASK') p.alphaTest = g.alphaCutoff ?? 0.5;
  if (g.doubleSided && THREE.DoubleSide !== undefined) p.side = THREE.DoubleSide;
  if (data.colors) p.vertexColors = true;
  const slots = [[['map'], pbr.baseColorTexture, true]];
  let Material = THREE.MeshStandardMaterial;
  if (unlit) {
    Material = THREE.MeshBasicMaterial;
  } else {
    Object.assign(p, { metalness: m.metallic, roughness: m.roughness });
    if (g.emissiveFactor) p.emissive = linear(g.emissiveFactor);
    const strength = ext.KHR_materials_emissive_strength?.emissiveStrength;
    if (strength !== undefined) p.emissiveIntensity = strength;
    if (g.normalTexture && THREE.Vector2) {
      // Without vertex tangents three.js derives them with v pointing up.
      const k = g.normalTexture.scale ?? 1;
      p.normalScale = new THREE.Vector2(k, data.tangents ? k : -k);
    }
    if (g.occlusionTexture) p.aoMapIntensity = g.occlusionTexture.strength ?? 1;
    slots.push(
      [['metalnessMap', 'roughnessMap'], pbr.metallicRoughnessTexture],
      [['normalMap'], g.normalTexture],
      [['aoMap'], g.occlusionTexture],
      [['emissiveMap'], g.emissiveTexture, true],
      [['anisotropyMap'], ext.KHR_materials_anisotropy?.anisotropyTexture],
    );
    for (const [name, e] of Object.entries(ext)) {
      if (!PHYSICAL[name] || !THREE.MeshPhysicalMaterial) continue;
      Material = THREE.MeshPhysicalMaterial;
      Object.assign(p, PHYSICAL[name](e, linear));
    }
  }
  Object.assign(p, override);
  const mat = new Material(p);
  mat.name = m.name;

  // What the caller sets stays: a slot in `override` gets no texture.
  const wanted = slots
    .map(([props, info, srgb]) => ({ props: props.filter((k) => !(k in override)), info, srgb }))
    .filter((s) => s.info && s.props.length);
  const failed = (name, error) => ({ material: m.name, image: name, error });
  if (!wanted.length) return { mat, state: { loaded: 0, failed: [] } };
  const why = noTextures(THREE);
  if (why) {
    const error = fail('not_supported', why);
    return { mat, state: { loaded: 0, failed: wanted.map((s) => failed(data.images[data.textures[s.info.index].image].name, error)) } };
  }
  const cache = cacheOf(THREE);
  const uses = wanted.map((s) => ({ ...s, ...cache.acquire(data, s.info, s.srgb) }));
  const borrowed = []; // textures of `old` shown meanwhile
  const giveBack = () => {
    for (const u of uses) u.from = null;
    for (const e of borrowed.splice(0)) cache.release(e);
  };
  const release = () => {
    mat.removeEventListener('dispose', release);
    giveBack();
    for (const u of uses) cache.release(u.entry);
  };
  mat.addEventListener('dispose', release);
  // Puts `texture` on the material, unless the caller did so meanwhile.
  const show = (u, texture) => {
    for (const k of u.props) if (!mat[k] || mat[k] === u.shown) mat[k] = texture;
    u.shown = texture;
  };
  const load = ({ texture, entry }) => {
    const { source } = entry.image;
    if (source && texture.source !== source) {
      texture.source = source;
      texture.version++; // uploads it; the shared source itself only once
    }
    return !!source;
  };
  const settle = () => {
    const state = { loaded: 0, failed: [] };
    for (const u of uses) {
      const ok = load(u);
      if (ok) state.loaded++;
      else state.failed.push(failed(u.entry.image.name, u.entry.image.error));
      if (ok || u.shown) show(u, ok ? u.texture : null);
    }
    giveBack();
    return state;
  };
  usesOf.set(mat, uses);
  const pending = uses.filter((u) => u.entry.image.loading);
  if (!pending.length) return { mat, state: settle() };
  const before = usesOf.get(old) ?? [];
  for (const u of uses) {
    const o = before.find((x) => x.props[0] === u.props[0]);
    // What `old` shows: its own texture, or one it borrowed itself.
    const from = o && (o.entry.image.source ? o : o.from);
    if (!from) continue;
    u.from = { entry: from.entry, texture: from.texture };
    from.entry.users++;
    borrowed.push(from.entry);
    show(u, load(u) ? u.texture : from.texture);
  }
  // A texture without its picture yet draws as clear black, so a cut-out or
  // blended material does not show; clones of it get the picture as well.
  // One that failed before shows its plain colour while it is tried again.
  const base = uses.find((u) => u.props[0] === 'map');
  if (base && !base.shown && !base.entry.image.error && (load(base) || p.alphaTest > 0 || p.transparent)) show(base, base.texture);
  // An image that failed before and is tried again does not hold back the others.
  const first = pending.filter((u) => !u.entry.image.error);
  const showLoaded = () => {
    for (const u of uses) if (load(u)) show(u, u.texture);
  };
  if (!first.length) showLoaded();
  else if (first.length < pending.length) {
    Promise.all(first.map((u) => u.entry.image.done)).then(() => {
      showLoaded();
      mat.needsUpdate = true;
    });
  }
  const ready = Promise.all(pending.map((u) => u.entry.image.done)).then(() => {
    const state = settle();
    mat.needsUpdate = true;
    return state;
  });
  return { mat, ready };
}

const usesOf = new WeakMap(); // material -> its texture uses
const readiness = new WeakMap(); // mesh -> promise of its latest toThree()

/**
 * Resolves when the textures of a mesh made by toThree() are decoded and on
 * its materials: `{loaded, failed: [{material, image, error}]}`. Never
 * rejects; resolves at once for a mesh without textures.
 */
export function texturesReady(mesh) {
  return readiness.get(mesh) ?? Promise.resolve({ loaded: 0, failed: [] });
}

/**
 * Builds (or refreshes) a THREE.Mesh from meshData(): BufferGeometry with
 * position/normal/uv/color/tangent/index and groups, one material per group
 * that looks like the exported glb in three's GLTFLoader (textures, cut-outs,
 * vertex colours, double-sidedness). Textures are decoded asynchronously and
 * appear when they are (texturesReady(mesh) waits for them); later calls with
 * the same images reuse them at once. Pass `{mesh}` to update an existing
 * mesh in place (old geometry and materials are disposed; a texture is
 * disposed with the last material that uses it). Sets
 * mesh.userData.triFaces: raycast `faceIndex` -> meshforge face id.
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
  const attribute = (name, array, size) => array && geo.setAttribute(name, new THREE.BufferAttribute(array, size));
  attribute('position', data.positions, 3);
  attribute('normal', data.normals, 3);
  attribute('uv', data.uvs, 2);
  data.extraUvs?.forEach((uv, i) => attribute(`uv${i + 1}`, uv, 2));
  attribute('color', data.colors, 4);
  attribute('tangent', data.tangents, 4);
  geo.setIndex(new THREE.BufferAttribute(data.indices, 1));
  for (const g of data.groups) geo.addGroup(g.start, g.count, g.material);
  geo.computeBoundingSphere();
  geo.computeBoundingBox();
  // New materials first: textures they share with the old ones stay loaded.
  const olds = [].concat(mesh?.material ?? []);
  const made = data.materials.map((m) => makeMaterial(THREE, data, m, material, olds.find((o) => o?.name === m.name)));
  const mats = made.map((x) => x.mat);
  if (mesh) {
    mesh.geometry?.dispose();
    for (const m of olds) m?.dispose?.();
    mesh.geometry = geo;
    mesh.material = mats;
  } else {
    mesh = new THREE.Mesh(geo, mats);
  }
  mesh.userData.triFaces = data.triFaces;
  const ready = Promise.all(made.map((x) => x.ready ?? x.state)).then((all) => ({
    loaded: all.reduce((n, s) => n + s.loaded, 0),
    failed: all.flatMap((s) => s.failed),
  }));
  readiness.set(mesh, ready);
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
      const files = new Map(); // image files already sent over
      return {
        apply: m('apply'),
        undo: m('undo'),
        redo: m('redo'),
        objects: m('objects'),
        history: m('history'),
        limits: m('limits'),
        selection: m('selection'),
        meshData: async (name, opts) => {
          const asked = new Map(files);
          return withFiles(await call('s', sid, '_meshData', name, opts, held(asked)), files, asked);
        },
        exportGlb: m('exportGlb'),
        free: () => (files.clear(), call('s', sid, 'free')),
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
      texturesReady,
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
