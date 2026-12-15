// The streaming cloth through the runtime wrapper (web/runtime/meshforge-core.js)
// over the cloth-only build (web/pkg-cloth) and, when built, the full build
// (web/pkg). Run scripts/build-wasm.sh cloth (and full) first.
// Run: node --test web/test/cloth.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { createApi, MeshforgeError } from '../runtime/meshforge-core.js';
import { tshirt, dressForm, formMatrix } from '../cloth/garment.js';
import { hashF32 } from '../cloth/bench.js';

const api = async (dir, name) => {
  const glue = await import(`../${dir}/${name}.js`);
  const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL(`../${dir}/${name}_bg.wasm`, import.meta.url), moduleUrl: import.meta.url });
  await mf.init();
  return mf;
};
const mf = await api('pkg-cloth', 'meshforge_cloth');
const form = dressForm(32);

/** The demo's shirt on the turning form for `frames` frames; returns [cloth, positions copy]. */
async function run(m, { verts = 1500, frames = 12, substeps = 8, preset = 'cotton', backend } = {}) {
  const shirt = tshirt({ targetVerts: verts });
  const cloth = await m.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], preset, substeps, fps: 30, backend });
  for (let f = 1; f <= frames; f++) {
    cloth.setColliderTransform(0, formMatrix(f / 30));
    await cloth.step(1);
  }
  return [cloth, shirt];
}

test('a shirt on a turning form: views, report, pins carried', async () => {
  const [cloth, shirt] = await run(mf);
  assert.equal(cloth.backend, 'cpu');
  assert.equal(cloth.vertexCount, shirt.positions.length / 3);
  assert.equal(cloth.frame, 12);
  assert.equal(cloth.indices.length, (shirt.indices.length / 4) * 6);
  const p = cloth.positions;
  const n = cloth.normals;
  assert.ok(p instanceof Float32Array && n instanceof Float32Array);
  assert.equal(p.length, shirt.positions.length);
  assert.ok(p.every(Number.isFinite));
  // Unit normals.
  for (let i = 0; i < n.length; i += 3) assert.ok(Math.abs(Math.hypot(n[i], n[i + 1], n[i + 2]) - 1) < 1e-3);
  // The views are zero-copy: the same object until the memory grows.
  assert.equal(cloth.positions, p);
  // The shirt fell and moved with the form; pins follow it exactly.
  let moved = 0;
  for (let i = 0; i < p.length; i++) moved = Math.max(moved, Math.abs(p[i] - shirt.positions[i]));
  assert.ok(moved > 0.01, `moved ${moved}`);
  const rep = cloth.report();
  assert.equal(rep.backend, 'cpu');
  assert.equal(rep.preset, 'cotton');
  assert.equal(rep.frames, 12);
  assert.equal(rep.pins_bound, shirt.pins.length);
  assert.ok(rep.pin_drift < 1e-4, JSON.stringify(rep));
  assert.equal(rep.threads, 1);
  assert.ok(cloth.memoryBytes() > 0);
  cloth.free();
  assert.throws(() => cloth.positions, (e) => e instanceof MeshforgeError && e.code === 'freed');
});

test('deterministic, and step(k) with onFrame equals k steps', async () => {
  const [a] = await run(mf);
  const [b] = await run(mf);
  assert.equal(hashF32(a.positions), hashF32(b.positions));
  // One pose reached over 4 frames, read after each frame.
  const shirt = tshirt({ targetVerts: 800 });
  const mk = () => mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], substeps: 6, fps: 30 });
  const c = await mk();
  const d = await mk();
  c.setColliderTransform(0, formMatrix(0.4));
  d.setColliderTransform(0, formMatrix(0.4));
  const seen = [];
  const info = await c.step(4, (f, cl) => seen.push([f, cl.positions[1]]));
  assert.deepEqual(info.frames, 4);
  assert.equal(info.backend, 'cpu');
  assert.deepEqual(seen.map((s) => s[0]), [1, 2, 3, 4]);
  await d.step(4);
  assert.equal(hashF32(c.positions), hashF32(d.positions));
  for (const x of [a, b, c, d]) x.free();
});

test('the full build gives the same bits as the cloth-only build', { skip: !existsSync(new URL('../pkg/meshforge_wasm_bg.wasm', import.meta.url)) }, async () => {
  const full = await api('pkg', 'meshforge_wasm');
  const [a] = await run(mf);
  const [b] = await run(full);
  assert.equal(hashF32(a.positions), hashF32(b.positions));
  a.free();
  b.free();
});

test('backends: auto runs cpu, gpu is unavailable until registered, a registered one is used', async () => {
  assert.deepEqual(mf.clothBackends(), ['cpu']);
  const shirt = tshirt({ targetVerts: 500 });
  const opts = { mesh: shirt, colliders: [form] };
  const c = await mf.cloth({ ...opts, backend: 'auto' });
  assert.equal(c.backend, 'cpu');
  c.free();
  await assert.rejects(mf.cloth({ ...opts, backend: 'gpu' }), (e) => e instanceof MeshforgeError && e.code === 'backend_unavailable' && e.error.field === 'backend');
  // A stand-in "gpu" backend: auto picks it; one that cannot run falls back.
  const m2 = await api('pkg-cloth', 'meshforge_cloth');
  let seen = null;
  m2.registerClothBackend('gpu', async (o, ctx) => {
    seen = o;
    const { cpuEngine } = await import('../runtime/meshforge-cloth-core.js');
    const e = cpuEngine(o, ctx);
    e.backend = 'gpu';
    return e;
  });
  assert.deepEqual(m2.clothBackends(), ['gpu', 'cpu']);
  const g = await m2.cloth({ ...opts, substeps: 4 });
  assert.equal(g.backend, 'gpu');
  assert.equal(seen.solver.substeps, 4);
  await g.step(2);
  assert.equal(g.frame, 2);
  g.free();
  const m3 = await api('pkg-cloth', 'meshforge_cloth');
  m3.registerClothBackend('gpu', async () => null);
  assert.equal((await m3.cloth(opts)).backend, 'cpu');
  await assert.rejects(m3.cloth({ ...opts, backend: 'gpu' }), (e) => e.code === 'backend_unavailable');
});

test('bad options throw MeshforgeError with the field', async () => {
  const shirt = tshirt({ targetVerts: 500 });
  const bad = [
    [{ mesh: shirt, substep: 8 }, 'substep', /did you mean 'substeps'/],
    [{ mesh: shirt, preset: 'velvet' }, 'preset', /unknown preset/],
    [{ mesh: shirt, substeps: 0 }, 'substeps', /substeps/],
    [{ mesh: { positions: [0, 0, 0], indices: [0, 0, 0] } }, null, /./],
    [{ mesh: shirt, pins: [{ vertices: [1], collider: 3 }] }, 'pins[0].collider', /collider/],
    [{ mesh: shirt, pins: [{ vertices: [1e7] }] }, 'pins', /out of range/],
  ];
  for (const [o, field, msg] of bad) {
    await assert.rejects(mf.cloth(o), (e) => {
      assert.ok(e instanceof MeshforgeError, String(e));
      assert.equal(e.code, 'invalid_argument', e.message);
      if (field) assert.equal(e.error.field, field, e.message);
      assert.match(e.message + (e.error.hint ?? ''), msg);
      return true;
    }, JSON.stringify(Object.keys(o)));
  }
  const c = await mf.cloth({ mesh: shirt, colliders: [form] });
  assert.throws(() => c.setColliderTransform(0, [1, 2, 3]), (e) => e.code === 'invalid_argument' && e.error.field === 'matrix');
  assert.throws(() => c.setColliderTransform(5, formMatrix(0)), (e) => e.code === 'invalid_argument');
  assert.throws(() => c.setColliderPose(0, new Float32Array(9)), (e) => e.code === 'invalid_argument' && e.error.field === 'pose');
  await assert.rejects(c.step(0), (e) => e.code === 'invalid_argument');
  c.free();
  const presets = mf.clothPresets();
  assert.deepEqual(presets.map((p) => p.name), ['cotton', 'silk', 'denim', 'leather', 'rubber', 'wool', 'jersey']);
});
