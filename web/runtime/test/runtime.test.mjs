// Node tests for the browser runtime wrapper, run against a release folder.
//
//   scripts/partii-release.sh 0.4.0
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
  T.MeshStandardMaterial = class { constructor(p) { this.p = p; } dispose() { T.disposed++; } };
  T.Mesh = class { constructor(geometry, material) { Object.assign(this, { geometry, material, userData: {} }); } };
  return T;
}
