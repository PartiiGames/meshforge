// Node tests for the browser runtime wrapper, run against a release folder.
//
//   scripts/partii-release.sh 0.7.0
//   node --test web/runtime/test/*.test.mjs
//
// MESHFORGE_DIST=dist/partii/meshforge/<ver> picks the folder (default: the
// newest one under dist/partii/meshforge).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { distDir } from './dist-dir.mjs';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const dist = distDir(root);
const { default: meshforge, MeshforgeError } = await import(`${dist}meshforge.js`);
const { _textureCache } = await import(`${dist}meshforge-core.js`);

test('init is idempotent and reports the build', async () => {
  const [a, b] = await Promise.all([meshforge.init(), meshforge.init()]);
  assert.equal(a, b);
  assert.equal(a.variant, 'full');
  assert.ok(a.features.includes('command') && a.features.includes('boolean'));
  assert.ok(a.initMs > 0);
  assert.equal(meshforge.info, a);
  // The release folder stamps its version; the crate version is separate.
  const pin = JSON.parse(readFileSync(`${dist}PIN.json`, 'utf8'));
  assert.equal(a.version, pin.version);
  assert.equal(meshforge.version, pin.version);
  assert.equal(a.crateVersion, pin.crate_version);
  assert.ok(meshforge.memoryBytes() > 0);
});

test('a batch is one undo step; single commands are one step each', () => {
  const s = meshforge.session();
  s.apply({ op: 'create_primitive', kind: 'cube', name: 'block', size: 1.5 });
  const r = s.apply([
    { op: 'create_primitive', kind: 'cylinder', name: 'drill', radius: 0.3, height: 20, segments: 32 },
    { op: 'boolean', object: 'block', with: 'drill', mode: 'difference' },
    { op: 'delete_object', object: 'drill' },
  ]);
  assert.equal(r.ok, true);
  assert.deepEqual(s.history(), { undo: 2, redo: 0 });
  const faces = s.apply({ op: 'query', object: 'block' }).result.counts.faces;
  const u = s.undo();
  assert.deepEqual(u.result.reverted, ['create_primitive drill (+2 more)']);
  assert.equal(s.apply({ op: 'query', object: 'block' }).result.counts.faces, 6);
  assert.deepEqual(s.objects(), ['block']);
  s.redo();
  assert.equal(s.apply({ op: 'query', object: 'block' }).result.counts.faces, faces);
  s.free();
});

test('bad session options throw invalid_argument with a hint', () => {
  for (const bad of [{ maxFaces: 0 }, { maxFaces: -1 }, { maxFaces: 2.5 }, { maxFaces: '5000' }, { max_faces: 10 }, { maxTotalFaces: 1e12 }]) {
    assert.throws(
      () => meshforge.session(bad),
      (e) => !!(e instanceof MeshforgeError && e.code === 'invalid_argument' && typeof e.error.hint === 'string' && e.error.field),
      JSON.stringify(bad),
    );
  }
  assert.throws(() => meshforge.session({ max_faces: 10 }), (e) => e.error.hint.startsWith("did you mean 'maxFaces'?"));
  const s = meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 });
  assert.deepEqual(s.limits(), { maxFaces: 5000, maxTotalFaces: 20000, totalFaces: 0 });
  s.free();
  meshforge.session(undefined).free();
  meshforge.session({}).free();
});

test('thrown errors are MeshforgeError with codes', () => {
  const s = meshforge.session();
  s.apply({ op: 'create_primitive', kind: 'cube', name: 'box' });
  assert.throws(() => s.meshData('nope'), (e) => !!(e instanceof MeshforgeError && e.code === 'unknown_object' && e.error.available[0] === 'box' && e.error.hint));
  assert.throws(() => meshforge.toThree(mockThree(), null), (e) => !!(e instanceof MeshforgeError && e.code === 'invalid_argument' && e.error.hint));
  assert.throws(() => meshforge.toThree(null, s.meshData('box')), (e) => e.code === 'invalid_argument' && e.error.field === 'THREE');
  s.free();
  s.free(); // twice is fine
  assert.throws(() => s.apply({ op: 'query' }), (e) => !!(e instanceof MeshforgeError && e.code === 'freed' && e.error.hint));
  assert.throws(() => s.objects(), (e) => e.code === 'freed');
});

test('failed replies carry the CLI-style hint and batch prefix', () => {
  const s = meshforge.session({ maxFaces: 2000 });
  let r = s.apply({ op: 'create_primitive', kind: 'cube', sise: 1 });
  assert.equal(r.error.code, 'parse');
  assert.match(r.error.hint, /^did you mean 'size'\? .*Example: \{"op":"create_primitive"/);
  r = s.apply([{ op: 'create_primitive', kind: 'cube', name: 'a' }, { op: 'extrude', object: 'b', distance: 1 }]);
  assert.match(r.error.message, /^command 1 \(extrude\) failed: /);
  assert.match(r.error.hint, /^did you mean 'a'\?/);
  r = s.apply({ op: 'create_primitive', kind: 'uv_sphere', segments: 256, rings: 128 });
  assert.equal(r.error.limit_kind, 'object');
  assert.equal(r.error.estimated_faces, 256 * 128);
  assert.match(r.error.hint, /^lower segments\/rings; or raise the limit \(2000\) with meshforge\.session\(\{ maxFaces: N \}\)/);
  r = s.apply({ op: 'create_primitive', kind: 'cube', size: -1 });
  assert.ok(r.error.valid_range, JSON.stringify(r.error));
  assert.match(r.error.hint, /change 'size'/);
  s.free();
});

test('session: apply, batch, undo/redo, objects, history', () => {
  const s = meshforge.session();
  let r = s.apply({ op: 'create_primitive', kind: 'cube', name: 'box' });
  assert.equal(r.ok, true);
  assert.deepEqual(r.result.counts, { vertices: 8, edges: 12, faces: 6 });
  r = s.apply([
    { op: 'select', object: 'box', select: { faces_facing: [0, 1, 0] } },
    { op: 'extrude', object: 'box', distance: 0.5 },
  ]);
  assert.equal(r.ok, true);
  assert.equal(r.results.length, 2);
  assert.equal(r.results[1].counts.faces, 10);
  assert.deepEqual(s.objects(), ['box']);
  assert.deepEqual(s.history(), { undo: 2, redo: 0 });
  assert.equal(s.selection('box').domain, 'faces');
  assert.ok(s.selection('box').ids instanceof Uint32Array);
  assert.equal(s.selection('nope'), null);
  r = s.undo();
  assert.equal(r.ok, true);
  assert.equal(s.apply({ op: 'query', object: 'box' }).result.counts.faces, 6);
  r = s.redo();
  assert.equal(s.apply({ op: 'query', object: 'box' }).result.counts.faces, 10);
  // JSON text works too.
  assert.equal(s.apply('{"op":"query"}').ok, true);
  s.free();
});

test('errors keep the command API shape', () => {
  const s = meshforge.session({ maxFaces: 1000 });
  assert.equal(s.limits().maxFaces, 1000);
  let r = s.apply({ op: 'create_primitive', kind: 'uv_sphere', name: 'big', segments: 400, rings: 400 });
  assert.equal(r.ok, false);
  assert.equal(r.error.code, 'budget_exceeded');
  assert.equal(r.error.limit, 1000);
  assert.ok(r.error.hint);
  r = s.apply({ op: 'create_primitive', kind: 'cube', name: 'a', size: -1 });
  assert.equal(r.error.code, 'invalid_argument');
  assert.equal(r.error.field, 'size');
  r = s.apply({ op: 'extrude', object: 'ghost', distance: 1 });
  assert.equal(r.error.code, 'unknown_object');
  r = s.apply({ op: 'cube_it' });
  assert.equal(r.error.code, 'parse');
  assert.equal(s.undo().error.code, 'nothing_to_undo');
  assert.throws(() => s.meshData('a', { normals: 'bumpy' }), MeshforgeError);
  assert.throws(() => s.exportGlb(), (e) => e instanceof MeshforgeError && e.code === 'export');
});

test('meshData shapes, groups and materials', () => {
  const s = meshforge.session();
  s.apply({ op: 'create_primitive', kind: 'cube', name: 'box' });
  let d = s.meshData('box');
  assert.ok(d.positions instanceof Float32Array && d.normals instanceof Float32Array);
  assert.ok(d.indices instanceof Uint32Array && d.triFaces instanceof Uint32Array);
  assert.equal(d.indices.length, 36);
  assert.equal(d.positions.length, 24 * 3); // hard edges split, as in glb
  assert.equal(d.normals.length, d.positions.length);
  assert.equal(d.uvs.length, (d.positions.length / 3) * 2);
  assert.equal(d.triFaces.length, 12);
  assert.deepEqual(d.groups, [{ start: 0, count: 36, material: 0 }]);
  assert.equal(d.materials[0].name, 'default');
  assert.throws(() => s.meshData('nope'), (e) => e.code === 'unknown_object');

  s.apply({ op: 'select', object: 'box', select: { faces_facing: [0, 1, 0] } });
  s.apply({ op: 'set_material', object: 'box', name: 'lid', color: [1, 0.2, 0.1], target: 'selection' });
  d = s.meshData('box', { normals: 'flat' });
  assert.equal(d.groups.length, 2);
  assert.equal(d.groups.reduce((n, g) => n + g.count, 0), 36);
  const lid = d.groups.find((g) => d.materials[g.material].name === 'lid');
  assert.equal(lid.count, 6);
  assert.deepEqual(d.materials[lid.material].color, [1, 0.20000000298023224, 0.10000000149011612, 1]);
  // Face ids of the lid triangles are the top face (3).
  const t0 = lid.start / 3;
  assert.equal(d.triFaces[t0], 3);

  // Modifiers are applied unless cage:true.
  s.apply({ op: 'add_modifier', object: 'box', modifier: { type: 'subdivide', levels: 1 } });
  assert.equal(s.meshData('box').triFaces.length, 48);
  assert.equal(s.meshData('box', { cage: true }).triFaces.length, 12);
  const smooth = s.meshData('box', { normals: 'smooth', cage: true });
  assert.ok(smooth.positions.length < d.positions.length);
});

test('exportGlb returns glb bytes', () => {
  const s = meshforge.session();
  s.apply({ op: 'create_primitive', kind: 'cylinder', name: 'can' });
  s.apply({ op: 'create_primitive', kind: 'cube', name: 'box' });
  const all = s.exportGlb();
  const one = s.exportGlb('can');
  assert.ok(all instanceof Uint8Array);
  assert.equal(new TextDecoder().decode(all.slice(0, 4)), 'glTF');
  assert.ok(one.length < all.length);
  assert.throws(() => s.exportGlb(['ghost']), (e) => e.code === 'unknown_object');
  // The glb decimates through the glb API.
  const dec = meshforge.decimate(all, { ratio: 0.5 });
  assert.equal(dec.ok, true, JSON.stringify(dec.error));
  assert.equal(new TextDecoder().decode(dec.glb.slice(0, 4)), 'glTF');
  const bad = meshforge.autoWeights(new Uint8Array([1, 2, 3]), all);
  assert.equal(bad.ok, false);
  assert.equal(bad.error.code, 'import');
  assert.equal(bad.glb, null);
});

test('toThree builds a mesh with groups (mock THREE)', () => {
  const THREE = mockThree();
  const s = meshforge.session();
  s.apply({ op: 'create_primitive', kind: 'cube', name: 'box' });
  s.apply({ op: 'set_material', object: 'box', color: [0.2, 0.4, 0.9, 0.5] });
  const d = s.meshData('box');
  const m = meshforge.toThree(THREE, d);
  assert.equal(m.geometry.attrs.position.array, d.positions);
  assert.equal(m.geometry.index.array, d.indices);
  assert.equal(m.geometry.groups.length, 1);
  assert.equal(m.material.length, 1);
  assert.equal(m.material[0].p.transparent, true);
  assert.equal(m.material[0].p.opacity, 0.5);
  assert.equal(m.userData.triFaces, d.triFaces);
  const again = meshforge.toThree(THREE, d, { mesh: m });
  assert.equal(again, m);
  assert.equal(THREE.disposed, 2); // old geometry + material
});

// A textured prop, two materials on one image, all through one session.
const PIXEL = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mP439AAAASBAgC7qZxcAAAAAElFTkSuQmCC';
const DOTS = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAAAAADRSSBWAAAAC0lEQVR42mNw+A8AAYIBQDpIoLQAAAAASUVORK5CYII=';
const GREY = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNoAAAAggCBd81ytgAAAABJRU5ErkJggg==';
const must = (r) => (assert.equal(r.ok, true, JSON.stringify(r.error)), r);
const texturedBox = () => {
  const s = meshforge.session();
  must(s.apply([
    { op: 'create_primitive', kind: 'cube', name: 'box' },
    { op: 'load_image', name: 'pic', data: PIXEL },
    { op: 'set_material', object: 'box', name: 'skin', color: [1, 1, 1], base_color_texture: { image: 'pic', scale: [2, 3] }, normal_texture: { image: 'pic', strength: 0.5 }, occlusion_texture: { image: 'pic', strength: 0.4 }, alpha_mode: 'mask', alpha_cutoff: 0.3, double_sided: true, emissive: [0.1, 0.2, 0.3], emissive_strength: 2 },
    { op: 'paint_vertex_colors', object: 'box', faces: [3], color: [1, 0, 0] },
  ]));
  return s;
};
// createImageBitmap in node: resolves when `decode.go()` is called.
const fakeDecoder = () => {
  const d = { calls: 0, waiting: [], options: null };
  d.go = async () => {
    for (const f of d.waiting.splice(0)) f();
    for (let i = 0; i < 5; i++) await new Promise((r) => setImmediate(r));
  };
  globalThis.createImageBitmap = (blob, options) => {
    d.calls++;
    d.options = options;
    return new Promise((ok, no) => d.waiting.push(() => (d.broken ? no(new Error('broken file')) : ok({ size: blob.size }))));
  };
  d.off = () => delete globalThis.createImageBitmap;
  return d;
};

test('meshData: textures, vertex colours and image files, each file sent once', () => {
  const s = texturedBox();
  const d = s.meshData('box');
  const n = d.positions.length / 3;
  assert.equal(d.colors.length, n * 4);
  assert.deepEqual(d.extraUvs, []);
  assert.equal(d.tangents, null);
  const g = d.materials[0].gltf;
  assert.equal(g.alphaMode, 'MASK');
  assert.equal(g.doubleSided, true);
  const base = d.textures[g.pbrMetallicRoughness.baseColorTexture.index];
  assert.equal(d.images.length, 1);
  assert.equal(d.images[base.image].name, 'pic');
  assert.equal(d.images[0].mimeType, 'image/png');
  assert.equal(Buffer.from(d.images[0].bytes).toString('base64'), PIXEL);
  assert.equal(d.liveImages, undefined);
  // The file is copied out of wasm once, and again only when it changes.
  assert.equal(s.meshData('box').images[0].bytes, d.images[0].bytes);
  must(s.apply({ op: 'load_image', name: 'pic', data: DOTS }));
  const e = s.meshData('box');
  assert.equal(Buffer.from(e.images[0].bytes).toString('base64'), DOTS);
  assert.notEqual(e.images[0].key, d.images[0].key);
  assert.equal(s._files.size, 1, 'the replaced file is let go');
  s.free();
});

test('generate_texture runs in the browser build', () => {
  const s = meshforge.session();
  must(s.apply({ op: 'create_primitive', kind: 'cube', name: 'box' }));
  const r = must(s.apply({ op: 'generate_texture', name: 'w', preset: 'wood', size: 64, object: 'box' }));
  assert.equal(r.result.texture.images.length, 3);
  assert.equal(s.meshData('box').images.length, 3);
  s.free();
});

test('toThree without a DOM: plain colours, no exception', async () => {
  assert.equal(typeof globalThis.createImageBitmap, 'undefined');
  const THREE = mockThree();
  const s = texturedBox();
  const m = meshforge.toThree(THREE, s.meshData('box'));
  const p = m.material[0].p;
  assert.equal(p.alphaTest, Math.fround(0.3));
  assert.equal(p.side, THREE.DoubleSide);
  assert.equal(p.vertexColors, true);
  assert.equal(p.emissiveIntensity, 2);
  assert.deepEqual([p.normalScale.x, p.normalScale.y], [0.5, -0.5]);
  assert.equal(p.aoMapIntensity, Math.fround(0.4));
  assert.equal(m.geometry.attrs.color.size, 4);
  assert.equal(m.material[0].map, undefined);
  const st = await meshforge.texturesReady(m);
  assert.equal(st.loaded, 0);
  assert.equal(st.failed[0].error.code, 'not_supported');
  assert.deepEqual(await meshforge.texturesReady({}), { loaded: 0, failed: [] });
  // meshData() of 0.6.0 (no gltf, textures, images) still draws.
  const { colors, extraUvs, tangents, textures, images, ...old } = s.meshData('box');
  for (const x of old.materials) delete x.gltf;
  assert.equal(meshforge.toThree(THREE, old).material.length, 1);
  s.free();
});

test('toThree: textures are decoded once, shared, kept on refresh and disposed with their last material', async () => {
  const dec = fakeDecoder();
  try {
    const THREE = mockThree();
    const cache = _textureCache(THREE);
    const s = texturedBox();
    const a = meshforge.toThree(THREE, s.meshData('box'));
    // The empty texture (three.js draws it clear) keeps a cut-out from showing solid.
    const empty = a.material[0].map;
    assert.equal(empty.version, 0);
    assert.equal(a.material[0].normalMap, undefined);
    assert.notEqual(a.material[0].visible, false);
    await dec.go();
    assert.deepEqual(await meshforge.texturesReady(a), { loaded: 3, failed: [] });
    const { map, normalMap, aoMap } = a.material[0];
    assert.equal(map, empty, 'a clone made meanwhile has the picture too');
    assert.equal(map.version, 1);
    assert.ok(map && normalMap && aoMap && map !== normalMap);
    assert.equal(normalMap, aoMap, 'same file, sampler and colour space: one texture');
    assert.equal(map.source, normalMap.source, 'one decoded picture');
    assert.equal(map.colorSpace, 'srgb');
    assert.equal(normalMap.colorSpace, undefined);
    assert.deepEqual(map.repeat.v, [2, 3]);
    assert.equal(map.flipY, false);
    assert.deepEqual(dec.options, { premultiplyAlpha: 'none', colorSpaceConversion: 'none' });
    // A refresh and a second mesh reuse them at once, without decoding.
    const old = a.material[0];
    meshforge.toThree(THREE, s.meshData('box'), { mesh: a });
    assert.notEqual(a.material[0], old);
    assert.equal(a.material[0].map, map);
    const b = meshforge.toThree(THREE, s.meshData('box'));
    assert.equal(b.material[0].map, map);
    assert.equal(dec.calls, 1);
    a.material[0].dispose();
    a.material[0].dispose(); // twice is fine
    assert.equal(map.disposed, 0, 'mesh b still uses it');
    // The image changes under its name: the mesh gets the new one.
    must(s.apply({ op: 'load_image', name: 'pic', data: DOTS }));
    meshforge.toThree(THREE, s.meshData('box'), { mesh: b });
    assert.equal(b.material[0].map, map, 'the old picture shows until the new one is there');
    assert.equal(map.disposed, 0);
    await dec.go();
    await meshforge.texturesReady(b);
    assert.notEqual(b.material[0].map, map);
    assert.equal(map.disposed, 1);
    assert.equal(dec.calls, 2);
    assert.equal(cache.images.size, 1);
    // The caller's material options win.
    const c = meshforge.toThree(THREE, s.meshData('box'), { material: { map: null, vertexColors: false } });
    assert.equal(c.material[0].map, null);
    assert.equal(c.material[0].p.vertexColors, false);
    assert.ok(c.material[0].normalMap);
    for (const m of [b, c]) m.material[0].dispose();
    assert.equal(cache.textures.size + cache.images.size, 0, 'nothing is kept');
    // Disposed before the picture is there; and a file that cannot be read.
    const d = meshforge.toThree(THREE, s.meshData('box'));
    d.material[0].dispose();
    await dec.go();
    await meshforge.texturesReady(d);
    assert.equal(cache.textures.size + cache.images.size, 0);
    dec.broken = true;
    const warn = console.warn;
    const warned = [];
    console.warn = (t) => warned.push(t);
    const e = meshforge.toThree(THREE, s.meshData('box'));
    await dec.go();
    const st = await meshforge.texturesReady(e);
    console.warn = warn;
    assert.equal(st.failed.length, 3);
    assert.equal(st.failed[0].image, 'pic');
    assert.equal(e.material[0].map, null, 'plain colours');
    assert.equal(warned.length, 1);
    s.free();
  } finally {
    dec.off();
  }
});

test('toThree: an image at a uri that failed to load is tried again on the next call', async () => {
  const dec = fakeDecoder();
  const { fetch } = globalThis;
  const { warn } = console;
  const warned = [];
  console.warn = (t) => warned.push(t);
  let up = false;
  const asked = [];
  globalThis.fetch = async (uri) => {
    asked.push(uri);
    return up ? { ok: true, blob: async () => new Blob(['pic']) } : { ok: false, status: 503 };
  };
  try {
    const THREE = mockThree();
    const cache = _textureCache(THREE);
    let now = 0;
    cache.now = () => now;
    const s = texturedBox();
    const data = () => {
      const d = s.meshData('box');
      const { name, mimeType } = d.images[0];
      return { ...d, images: [{ key: 'uri:pic.png', name, mimeType, uri: 'pic.png' }] };
    };
    const a = meshforge.toThree(THREE, data());
    const first = await meshforge.texturesReady(a);
    assert.equal(first.loaded, 0);
    assert.deepEqual(first.failed.map((f) => [f.image, f.error.message]), Array(3).fill(['pic', 'pic.png: HTTP 503']));
    assert.equal(a.material[0].map, null, 'plain colours');
    assert.equal(asked.length, 1, 'one try for three slots');

    // Still down after the wait: tried once more, without a second warning or a gap in what shows.
    now += 1000;
    meshforge.toThree(THREE, data(), { mesh: a });
    assert.ok(!a.material[0].map, 'the plain colour stays while it is tried');
    assert.equal((await meshforge.texturesReady(a)).failed.length, 3);
    assert.equal(asked.length, 2);
    assert.equal(warned.length, 1);

    // Up again. A second mesh made meanwhile shares the try.
    up = true;
    now += 2000;
    meshforge.toThree(THREE, data(), { mesh: a });
    const b = meshforge.toThree(THREE, data());
    const ready = [a, b].map((m) => meshforge.texturesReady(m));
    await new Promise((r) => setImmediate(r)); // fetched
    await dec.go();
    assert.equal(asked.length, 3);
    for (const r of ready) assert.deepEqual(await r, { loaded: 3, failed: [] });
    assert.ok(a.material[0].map.source && a.material[0].map === b.material[0].map);
    assert.equal(a.material[0].map.version, 1);

    // Loaded: no more tries. Nothing is kept in the end.
    meshforge.toThree(THREE, data(), { mesh: a });
    assert.deepEqual(await meshforge.texturesReady(a), { loaded: 3, failed: [] });
    assert.equal(asked.length, 3);
    for (const m of [a, b]) m.material[0].dispose();
    assert.equal(cache.textures.size + cache.images.size, 0);

    // A broken file inside the model stays broken: it is not decoded again.
    dec.broken = true;
    const c = meshforge.toThree(THREE, s.meshData('box'));
    await dec.go();
    assert.equal((await meshforge.texturesReady(c)).failed.length, 3);
    const calls = dec.calls;
    meshforge.toThree(THREE, s.meshData('box'), { mesh: c });
    assert.equal((await meshforge.texturesReady(c)).failed.length, 3);
    assert.equal(dec.calls, calls);
    s.free();
  } finally {
    dec.off();
    globalThis.fetch = fetch;
    console.warn = warn;
  }
});

test('toThree: an image that keeps failing is asked for after a wait that doubles up to 60 s', async () => {
  const dec = fakeDecoder();
  const { fetch } = globalThis;
  const { warn } = console;
  console.warn = () => {};
  let up = false;
  let asked = 0;
  globalThis.fetch = async () => {
    asked++;
    return up ? { ok: true, blob: async () => new Blob(['pic']) } : { ok: false, status: 404 };
  };
  try {
    const THREE = mockThree();
    const cache = _textureCache(THREE);
    let now = 5000;
    cache.now = () => now;
    const s = texturedBox();
    const data = () => {
      const d = s.meshData('box');
      const { name, mimeType } = d.images[0];
      return { ...d, images: [{ key: 'uri:gone.png', name, mimeType, uri: 'gone.png' }] };
    };
    const mesh = meshforge.toThree(THREE, data());
    const frame = async () => {
      meshforge.toThree(THREE, data(), { mesh });
      return meshforge.texturesReady(mesh);
    };
    await meshforge.texturesReady(mesh);
    assert.equal(asked, 1);
    for (const seconds of [1, 2, 4, 8, 16, 32, 60, 60, 60]) {
      const before = asked;
      for (const part of [0, 0.25, 0.5, 0.75]) {
        now += part && seconds * 250;
        assert.equal((await frame()).failed.length, 3);
      }
      now += seconds * 250 - 1;
      assert.equal((await frame()).failed.length, 3);
      assert.equal(asked, before, `nothing asked within ${seconds} s`);
      now += 1;
      for (let i = 0; i < 4; i++) meshforge.toThree(THREE, data(), { mesh });
      assert.equal((await meshforge.texturesReady(mesh)).failed.length, 3);
      assert.equal(asked, before + 1, `one more after ${seconds} s`);
    }

    // Success ends it; a later failure of the same file starts at 1 s again.
    up = true;
    now += 60000;
    const ready = frame();
    await new Promise((r) => setImmediate(r)); // fetched
    await dec.go();
    assert.deepEqual(await ready, { loaded: 3, failed: [] });
    const [im] = cache.images.values();
    assert.deepEqual([im.error, im.wait], [null, 0]);
    up = false;
    cache.load(im, data().images[0]);
    await im.done;
    assert.deepEqual([im.wait, im.retryAt - now], [1000, 1000]);
    mesh.material[0].dispose();
    assert.equal(cache.textures.size + cache.images.size, 0);
    s.free();
  } finally {
    dec.off();
    globalThis.fetch = fetch;
    console.warn = warn;
  }
});

test('toThree: an image that failed holds back none of the others', async () => {
  const dec = fakeDecoder();
  const { fetch } = globalThis;
  const { warn } = console;
  console.warn = () => {};
  const answers = [];
  globalThis.fetch = () => new Promise((done) => answers.push(() => done({ ok: false, status: 404 })));
  const tick = () => new Promise((r) => setImmediate(r));
  try {
    const THREE = mockThree();
    let now = 0;
    _textureCache(THREE).now = () => now;
    const s = texturedBox();
    // The base colour is at a uri that fails, the other two are in the file.
    const data = () => {
      const d = s.meshData('box');
      const { name, mimeType } = d.images[0];
      const materials = structuredClone(d.materials);
      const info = materials[0].gltf.pbrMetallicRoughness.baseColorTexture;
      const textures = [...d.textures, { ...d.textures[info.index], image: d.images.length }];
      info.index = d.textures.length;
      return { ...d, materials, textures, images: [...d.images, { key: 'uri:gone.png', name: 'gone', mimeType, uri: 'gone.png' }] };
    };
    const a = meshforge.toThree(THREE, data());
    answers.pop()();
    await tick();
    await dec.go();
    const partly = await meshforge.texturesReady(a);
    assert.deepEqual([partly.loaded, partly.failed.map((f) => f.image)], [2, ['gone']]);
    const looks = (m) => [!!m.material[0].map, !!m.material[0].normalMap?.source, !!m.material[0].aoMap?.source];

    // Within the wait it counts as failed: a new mesh has the others at once.
    const b = meshforge.toThree(THREE, data());
    assert.deepEqual(looks(b), [false, true, true]);
    assert.equal((await meshforge.texturesReady(b)).loaded, 2);
    assert.equal(answers.length, 0);

    // Nor does a try that is under way; texturesReady waits for that one.
    now += 1000;
    const c = meshforge.toThree(THREE, data());
    assert.equal(answers.length, 1);
    assert.deepEqual(looks(c), [false, true, true]);
    let done = false;
    const ready = meshforge.texturesReady(c).then((r) => ((done = true), r));
    await tick();
    assert.equal(done, false);

    // The same when one of the others is still being decoded.
    must(s.apply({ op: 'load_image', name: 'pic', data: DOTS }));
    const d = meshforge.toThree(THREE, data());
    assert.equal(answers.length, 1);
    assert.equal(d.material[0].normalMap ?? null, null);
    await dec.go();
    assert.deepEqual(looks(d), [false, true, true]);
    answers.pop()();
    assert.equal((await ready).failed.length, 1);
    assert.equal((await meshforge.texturesReady(d)).loaded, 2);
    assert.deepEqual([looks(c), looks(d)], [[false, true, true], [false, true, true]]);
    s.free();
  } finally {
    dec.off();
    globalThis.fetch = fetch;
    console.warn = warn;
  }
});

test('toThree: refresh while decoding, a freed session, two sessions with one image', async () => {
  const dec = fakeDecoder();
  try {
    const THREE = mockThree();
    const cache = _textureCache(THREE);
    const [s, t] = [texturedBox(), texturedBox()];
    const a = meshforge.toThree(THREE, s.meshData('box'));
    const first = meshforge.texturesReady(a);
    meshforge.toThree(THREE, s.meshData('box'), { mesh: a });
    const b = meshforge.toThree(THREE, t.meshData('box'));
    assert.equal(b.material[0].map, a.material[0].map, 'shared between sessions');
    s.free();
    t.free();
    await dec.go();
    assert.equal(dec.calls, 1);
    for (const st of [first, meshforge.texturesReady(a), meshforge.texturesReady(b)]) assert.deepEqual(await st, { loaded: 3, failed: [] });
    assert.ok(a.material[0].map.source && a.material[0].normalMap);

    // Two changes in a row: the picture shown stays until the last is there.
    const u = texturedBox();
    const shown = a.material[0].map;
    for (const data of [DOTS, GREY]) {
      must(u.apply({ op: 'load_image', name: 'pic', data }));
      meshforge.toThree(THREE, u.meshData('box'), { mesh: a });
      assert.equal(a.material[0].map, shown);
    }
    b.material[0].dispose();
    assert.equal(shown.disposed, 0);
    await dec.go();
    await meshforge.texturesReady(a);
    assert.notEqual(a.material[0].map, shown);
    assert.equal(shown.disposed, 1);
    // Disposed while the next one is decoded.
    must(u.apply({ op: 'load_image', name: 'pic', data: PIXEL }));
    meshforge.toThree(THREE, u.meshData('box'), { mesh: a });
    a.material[0].dispose();
    assert.equal(cache.textures.size + cache.images.size, 0);
    await dec.go();
    assert.equal(cache.textures.size + cache.images.size, 0);
    u.free();
  } finally {
    dec.off();
  }
});

test('toThree takes material null and false, as 0.6.0 did', () => {
  const s = texturedBox();
  must(s.apply({ op: 'create_primitive', kind: 'cube', name: 'plain' }));
  for (const name of ['plain', 'box']) {
    for (const material of [null, false, undefined]) {
      const m = meshforge.toThree(mockThree(), s.meshData(name), { material });
      assert.equal(m.material.length, 1);
    }
  }
  s.free();
});

test('toThree with a hand-picked THREE: plain materials, as 0.6.0 made', async () => {
  const dec = fakeDecoder();
  const s = texturedBox();
  try {
    for (const k of ['Texture', 'Source', 'Vector2', 'SRGBColorSpace', 'RepeatWrapping', 'ClampToEdgeWrapping', 'LinearMipmapLinearFilter', 'DoubleSide']) {
      const THREE = mockThree();
      delete THREE[k];
      const m = meshforge.toThree(THREE, s.meshData('box'));
      const { p } = m.material[0];
      assert.ok(!Object.values(p).includes(undefined), k);
      if (k === 'DoubleSide') continue;
      assert.equal(m.material[0].map, undefined, k);
      const st = await meshforge.texturesReady(m);
      assert.equal(st.failed.length, 3);
      assert.match(st.failed[0].error.message, new RegExp(`no ${k}`));
    }
    // Without MeshBasicMaterial an unlit material is lit.
    must(s.apply({ op: 'create_primitive', kind: 'cube', name: 'lamp' }));
    const d = s.meshData('lamp');
    d.materials[0].gltf.extensions = { KHR_materials_unlit: {} };
    const THREE = mockThree();
    const { p } = meshforge.toThree(THREE, d).material[0];
    assert.equal(p.roughness, d.materials[0].roughness);
    THREE.MeshBasicMaterial = class extends THREE.MeshStandardMaterial {};
    assert.ok(meshforge.toThree(THREE, d).material[0] instanceof THREE.MeshBasicMaterial);
  } finally {
    dec.off();
    s.free();
  }
});

test('the worker sends each image file once', async () => {
  // The worker script and its client, joined by a channel in this thread.
  const { MessageChannel } = await import('node:worker_threads');
  const { port1, port2 } = new MessageChannel();
  const sent = [];
  globalThis.self = { postMessage: (m, t) => (sent.push(m), port2.postMessage(m, t)) };
  globalThis.Worker = class {
    constructor() {
      port1.on('message', (data) => this.onmessage({ data }));
    }
    postMessage(m) {
      port1.postMessage(m);
    }
    terminate() {
      port1.close();
    }
  };
  port2.on('message', (data) => globalThis.self.onmessage({ data }));
  try {
    await import(`${dist}meshforge-worker.js`);
    const w = await meshforge.worker();
    const ws = await w.session();
    must(await ws.apply([
      { op: 'create_primitive', kind: 'cube', name: 'box' },
      { op: 'load_image', name: 'pic', data: PIXEL },
      { op: 'set_material', object: 'box', base_color_texture: { image: 'pic' } },
    ]));
    const d = await ws.meshData('box');
    const e = await ws.meshData('box');
    assert.equal(Buffer.from(e.images[0].bytes).toString('base64'), PIXEL);
    assert.equal(e.images[0].bytes, d.images[0].bytes);
    const files = sent.filter((m) => m.result?.images).map((m) => m.result.images[0].bytes);
    assert.ok(files[0] && !files[1], 'the second reply has no bytes');
    assert.equal(w.texturesReady, meshforge.texturesReady);
    await ws.free();
    w.terminate();
  } finally {
    delete globalThis.self;
    delete globalThis.Worker;
    port1.close();
  }
});

test('schema and d.ts are in sync', () => {
  const sc = meshforge.schema();
  assert.ok(sc.ops.some((o) => o.op === 'boolean'));
  execFileSync(process.execPath, [`${root}scripts/gen-dts.mjs`, '--check']);
  assert.equal(readFileSync(`${dist}meshforge.d.ts`, 'utf8'), readFileSync(`${root}web/runtime/meshforge.d.ts`, 'utf8'));
  const dts = readFileSync(`${dist}meshforge.d.ts`, 'utf8');
  assert.match(dts, /declare module "meshforge" \{/);
  assert.match(dts, /export interface BooleanCommand \{\n {4}op: "boolean";/);
});

test('weights-only build: same API, no sessions', async () => {
  const w = (await import(`${dist}meshforge-weights.js`)).default;
  assert.throws(() => w.session(), (e) => e.code === 'not_initialized');
  // A failed init is init_failed, and init() can be retried.
  await assert.rejects(w.init(new URL('file:///nonexistent/meshforge.wasm')), (e) => !!(e instanceof MeshforgeError && e.code === 'init_failed' && e.error.hint));
  const info = await w.init();
  assert.equal(info.variant, 'weights');
  assert.ok(!info.features.includes('command'));
  assert.throws(() => w.session(), (e) => e.code === 'not_in_build');
  assert.throws(() => w.decimate(new Uint8Array(4)), (e) => e.code === 'not_in_build');
  const r = w.transferWeights(new Uint8Array(4), new Uint8Array(4));
  assert.equal(r.ok, false);
  assert.equal(r.error.code, 'import');
});

test('worker script has no bare specifiers; release ships the guide', () => {
  for (const f of ['meshforge-worker.js', 'meshforge-core.js', 'meshforge-cloth-core.js', 'meshforge-cloth.js']) {
    const src = readFileSync(dist + f, 'utf8');
    for (const [, spec] of src.matchAll(/^\s*import\s[^'"]*['"]([^'"]+)['"]/gm)) assert.match(spec, /^\.\.?\//, `${f} imports ${spec}`);
  }
  assert.equal(typeof meshforge.createWorker, 'function');
  assert.equal(readFileSync(`${dist}partii-runtime.md`, 'utf8'), readFileSync(`${root}docs/partii-runtime.md`, 'utf8'));
});

test('cloth: the full and the cloth-only entries step the same shirt to the same bits', async () => {
  const { tshirt, dressForm, formMatrix } = await import(`${root}web/cloth/garment.js`);
  const { hashF32 } = await import(`${root}web/cloth/bench.js`);
  const { default: clothOnly } = await import(`${dist}meshforge-cloth.js`);
  const info = await clothOnly.init();
  assert.equal(info.variant, 'cloth');
  assert.ok(info.features.includes('cloth') && !info.features.includes('command'));
  assert.throws(() => clothOnly.session(), (e) => e.code === 'not_in_build');
  await meshforge.init();
  const shirt = tshirt({ targetVerts: 1200 });
  const form = dressForm(32);
  const hashes = [];
  for (const m of [meshforge, clothOnly]) {
    const c = await m.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], preset: 'jersey', substeps: 8, fps: 30 });
    assert.equal(c.backend, 'cpu');
    for (let f = 1; f <= 6; f++) {
      c.setColliderTransform(0, formMatrix(f / 30));
      await c.step(1);
    }
    hashes.push(hashF32(c.positions));
    c.free();
  }
  assert.equal(hashes[0], hashes[1]);
  await assert.rejects(meshforge.cloth({ mesh: shirt, backend: 'gpu' }), (e) => e instanceof MeshforgeError && e.code === 'backend_unavailable');
  const pin = JSON.parse(readFileSync(`${dist}PIN.json`, 'utf8'));
  assert.equal(pin.entries['meshforge-cloth'], 'meshforge-cloth.js');
});

test('PIN.json and SHA256SUMS describe the folder', async () => {
  const pin = JSON.parse(readFileSync(`${dist}PIN.json`, 'utf8'));
  assert.match(pin.version, /^\d+\.\d+\.\d+/);
  assert.match(pin.git_commit, /^[0-9a-f]{40}$/);
  const { createHash } = await import('node:crypto');
  for (const [f, v] of Object.entries(pin.files)) {
    const b = readFileSync(dist + f);
    assert.equal(b.length, v.bytes, f);
    assert.equal(createHash('sha256').update(b).digest('hex'), v.sha256, f);
  }
  const sums = readFileSync(`${dist}SHA256SUMS`, 'utf8').trim().split('\n');
  assert.equal(sums.length, Object.keys(pin.files).length);
});

function mockThree() {
  const T = { disposed: 0 };
  T.LinearSRGBColorSpace = 'srgb-linear';
  T.BufferAttribute = class { constructor(array, size) { Object.assign(this, { array, size }); } };
  T.BufferGeometry = class {
    constructor() { this.attrs = {}; this.groups = []; }
    setAttribute(n, a) { this.attrs[n] = a; }
    setIndex(a) { this.index = a; }
    addGroup(start, count, materialIndex) { this.groups.push({ start, count, materialIndex }); }
    computeBoundingSphere() {}
    computeBoundingBox() {}
    dispose() { T.disposed++; }
  };
  T.Color = class { setRGB(r, g, b, cs) { Object.assign(this, { r, g, b, cs }); return this; } };
  T.SRGBColorSpace = 'srgb';
  T.DoubleSide = 2;
  T.RepeatWrapping = 1000;
  T.ClampToEdgeWrapping = 1001;
  T.MirroredRepeatWrapping = 1002;
  T.NearestFilter = 1003;
  T.NearestMipmapNearestFilter = 1004;
  T.NearestMipmapLinearFilter = 1005;
  T.LinearFilter = 1006;
  T.LinearMipmapNearestFilter = 1007;
  T.LinearMipmapLinearFilter = 1008;
  T.Vector2 = class { constructor(x, y) { Object.assign(this, { x, y }); } };
  T.Source = class { constructor(data) { this.data = data; } };
  T.Texture = class {
    constructor() { Object.assign(this, { version: 0, disposed: 0, source: null, offset: vec(), repeat: vec() }); }
    dispose() { this.disposed++; }
  };
  const vec = () => ({ v: null, fromArray(a) { this.v = a; } });
  T.MeshStandardMaterial = class {
    constructor(p) { this.p = p; this.on = new Set(); if ('map' in p) this.map = p.map; }
    addEventListener(_, f) { this.on.add(f); }
    removeEventListener(_, f) { this.on.delete(f); }
    dispose() { T.disposed++; for (const f of [...this.on]) f(); }
  };
  T.Mesh = class { constructor(geometry, material) { Object.assign(this, { geometry, material, userData: {} }); } };
  return T;
}
