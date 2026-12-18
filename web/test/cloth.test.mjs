// The streaming cloth through the runtime wrapper (web/runtime/meshforge-core.js)
// over the cloth-only build (web/pkg-cloth) and, when built, the full build
// (web/pkg). Run scripts/build-wasm.sh cloth (and full) first.
// Run: node --test web/test/cloth.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { createApi, MeshforgeError } from '../runtime/meshforge-core.js';
import { tshirt, dressForm, formArm, joinMeshes, formMatrix } from '../cloth/garment.js';

/** Pinned with `garment_hash_is_pinned` in crates/meshforge/src/ops/garment/tshirt.rs: re-pin both together. */
const GARMENT_HASH = '23a83a99c5366092';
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

test('report: strain extremes, worst edges, opt-in crossings', async () => {
  const [cloth] = await run(mf, { frames: 6 });
  // By default: the extremes, no worst-edge list, no crossings.
  const d = cloth.report();
  assert.deepEqual(d.worst_edges, []);
  assert.equal(d.crossings, undefined);
  const r = cloth.report({ worstEdges: 8 });
  assert.equal(r.worst_edges.length, 8);
  assert.equal(r.crossings, undefined);
  assert.equal(r.max_stretch, d.max_stretch);
  assert.equal(r.max_compression, d.max_compression);
  assert.ok(r.max_stretch >= 0 && r.max_compression <= 0, JSON.stringify(r));
  assert.equal(r.max_strain, Math.max(r.max_stretch, -r.max_compression));
  assert.equal(Math.abs(r.worst_edges[0].strain), r.max_strain);
  for (let i = 1; i < r.worst_edges.length; i++) assert.ok(Math.abs(r.worst_edges[i - 1].strain) >= Math.abs(r.worst_edges[i].strain));
  for (const e of r.worst_edges) {
    assert.deepEqual(Object.keys(e).sort(), ['a', 'b', 'length', 'rest', 'strain']);
    assert.ok(Math.abs(e.length / e.rest - 1 - e.strain) < 1e-5, JSON.stringify(e));
  }
  const x = cloth.report({ worstEdges: 3, crossings: true });
  assert.deepEqual(x.worst_edges, r.worst_edges.slice(0, 3));
  assert.equal(typeof x.crossings.count, 'number');
  assert.equal(x.crossings.complete, true);
  assert.ok(x.crossings.pairs.length === Math.min(16, x.crossings.count));
  for (const [i, j] of x.crossings.pairs) assert.ok(i < j && j < cloth.indices.length / 3);
  assert.deepEqual(cloth.report({ worstEdges: 3, crossings: true }), x);
  assert.deepEqual(cloth.report({ worstEdges: 0 }).worst_edges, []);
  for (const [bad, field] of [[{ worstEdges: 2000 }, 'worstEdges'], [{ worstEdges: 1.5 }, 'worstEdges'], [{ crossings: 'yes' }, 'crossings'], [{ crossingTests: 0 }, 'crossingTests'], [{ crossingTests: 2 ** 24 + 1 }, 'crossingTests'], [{ crossingTests: 2.5 }, 'crossingTests'], [{ worst: 3 }, 'worst'], [null, 'options']]) {
    assert.throws(() => cloth.report(bad), (e) => e instanceof MeshforgeError && e.code === 'invalid_argument' && e.error.field === field, JSON.stringify(bad));
  }
  cloth.free();
  // Two triangles through each other, before any step.
  const two = await mf.cloth({
    mesh: { positions: [-1, 0, -1, 1, 0, -1, 0, 0, 1, 0, -1, 0, 0, 1, 0.2, 0.1, 1, -0.2], indices: [0, 1, 2, 3, 4, 5] },
    colliders: [],
    pins: [],
  });
  assert.deepEqual(two.report({ crossings: true }).crossings, { count: 1, pairs: [[0, 1]], complete: true });
  // One pair to test: a cap of 1 is enough (complete).
  assert.deepEqual(two.report({ crossings: true, crossingTests: 1 }).crossings, { count: 1, pairs: [[0, 1]], complete: true });
  two.free();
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
  const c3 = await m3.cloth(opts);
  assert.equal(c3.backend, 'cpu');
  assert.deepEqual(c3.fallback, [{ backend: 'gpu', reason: 'cannot run here (the factory returned null)' }]);
  assert.deepEqual(c3.report().fallback, c3.fallback);
  c3.free();
  await assert.rejects(m3.cloth({ ...opts, backend: 'gpu' }), (e) => e.code === 'backend_unavailable');
  // The first choice ran: nothing passed over.
  assert.deepEqual(c.fallback, []);
});

test('backends: sync factories, throwing factories, and names auto does not try', async () => {
  const shirt = tshirt({ targetVerts: 500 });
  const opts = { mesh: shirt, colliders: [form] };
  // A sync null: auto falls back (it used to crash on null.catch).
  const a = await api('pkg-cloth', 'meshforge_cloth');
  a.registerClothBackend('gpu', () => null);
  const ca = await a.cloth(opts);
  assert.equal(ca.backend, 'cpu');
  assert.equal(ca.fallback.length, 1);
  ca.free();
  // A sync throw and an async rejection: the reason is kept.
  for (const f of [() => { throw new Error('no adapter'); }, async () => { throw new Error('no adapter'); }]) {
    const b = await api('pkg-cloth', 'meshforge_cloth');
    b.registerClothBackend('gpu', f);
    const cb = await b.cloth(opts);
    assert.equal(cb.backend, 'cpu');
    assert.deepEqual(cb.report().fallback, [{ backend: 'gpu', reason: 'no adapter' }]);
    cb.free();
  }
  // A sync factory that returns an engine works for an explicit request.
  const { cpuEngine } = await import('../runtime/meshforge-cloth-core.js');
  const d = await api('pkg-cloth', 'meshforge_cloth');
  let called = 0;
  d.registerClothBackend('gpu', (o, ctx) => (called++, Object.assign(cpuEngine(o, ctx), { backend: 'gpu' })));
  const cd = await d.cloth({ ...opts, backend: 'gpu' });
  assert.equal(cd.backend, 'gpu');
  cd.free();
  // "auto" tries only known accelerated names; others run when named.
  const e = await api('pkg-cloth', 'meshforge_cloth');
  let tried = 0;
  e.registerClothBackend('experimental', (o, ctx) => (tried++, Object.assign(cpuEngine(o, ctx), { backend: 'experimental' })));
  const ce = await e.cloth(opts);
  assert.equal(ce.backend, 'cpu');
  assert.equal(tried, 0);
  ce.free();
  const cx = await e.cloth({ ...opts, backend: 'experimental' });
  assert.equal(cx.backend, 'experimental');
  cx.free();
  assert.equal(called, 1);
});

test('a mid-run hand-over: backend reads live, fallback gains a midRun entry, even when first read after free()', async () => {
  const shirt = tshirt({ targetVerts: 500 });
  const opts = { mesh: shirt, colliders: [form] };
  const { cpuEngine } = await import('../runtime/meshforge-cloth-core.js');
  const m = await api('pkg-cloth', 'meshforge_cloth');
  // A stand-in "gpu" engine that hands the cloth to the CPU after its first step.
  m.registerClothBackend('gpu', (o, ctx) => {
    const e = cpuEngine(o, ctx);
    let failed = false;
    const advance = e.advance;
    e.advance = async (...a) => {
      await advance(...a);
      failed = true;
    };
    return Object.defineProperties(e, {
      backend: { get: () => (failed ? 'cpu (gpu failed)' : 'gpu') },
      fellBack: { get: () => (failed ? { backend: 'gpu', reason: 'frame 2: lost' } : null) },
    });
  });
  const want = [{ backend: 'gpu', reason: 'frame 2: lost', midRun: true }];
  for (const readBeforeFree of [true, false]) {
    const c = await m.cloth({ ...opts, backend: 'gpu' });
    assert.equal(c.backend, 'gpu');
    assert.deepEqual(c.fallback, []);
    await c.step(1);
    assert.equal(c.backend, 'cpu (gpu failed)');
    if (readBeforeFree) assert.deepEqual(c.fallback, want);
    c.free();
    assert.equal(c.backend, 'cpu (gpu failed)');
    assert.deepEqual(c.fallback, want, readBeforeFree ? 'kept after free()' : 'recorded by free() before the engine goes');
  }
});

test('a dead engine: the next step rejects with why (not pose_refused), and so do poses', async () => {
  const shirt = tshirt({ targetVerts: 500 });
  const { cpuEngine } = await import('../runtime/meshforge-cloth-core.js');
  const m = await api('pkg-cloth', 'meshforge_cloth');
  const why = 'the CPU could not finish the frame the GPU began (unstable)';
  // A stand-in "gpu" engine that dies in its first step and then refuses poses, as GpuClothEngine does.
  m.registerClothBackend('gpu', (o, ctx) => {
    const e = cpuEngine(o, ctx);
    let dead = null;
    const advance = e.advance;
    const refuse = (f) => (...a) => {
      if (dead) throw new Error(`cloth: ${dead}; build a new cloth`);
      return f(...a);
    };
    e.advance = async (...a) => {
      if (dead) throw new Error(`cloth: ${dead}; build a new cloth`);
      await advance(...a);
      dead = why;
    };
    e.setColliderTransform = refuse(e.setColliderTransform);
    e.setColliderPose = refuse(e.setColliderPose);
    return Object.defineProperty(e, 'dead', { get: () => dead });
  });
  const c = await m.cloth({ mesh: shirt, colliders: [form], backend: 'gpu' });
  // Queued unawaited: the pose applies after the first step, when the engine is dead.
  const s1 = c.step(1);
  c.setColliderTransform(0, formMatrix(1 / 30));
  const s2 = c.step(1);
  await s1;
  await assert.rejects(s2, (e) => e instanceof MeshforgeError && e.code === 'op_failed' && e.message.includes(why));
  assert.throws(() => c.setColliderTransform(0, formMatrix(2 / 30)), (e) => e.code === 'op_failed' && e.message.includes(why));
  await assert.rejects(c.step(1), (e) => e.code === 'op_failed' && e.message.includes(why));
  // Dead before the work budget: an over-budget call still gets why, not "step fewer frames".
  await assert.rejects(c.step(100000), (e) => e.code === 'op_failed' && e.message.includes(why));
  assert.equal(c.frame, 1);
  c.free();
});

test('steps in flight run one after another; free() during onFrame rejects with freed', async () => {
  const shirt = tshirt({ targetVerts: 600 });
  const mk = () => mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], substeps: 4, fps: 30 });
  const a = await mk();
  const b = await mk();
  a.setColliderTransform(0, formMatrix(0.3));
  b.setColliderTransform(0, formMatrix(0.3));
  // Three at once, the last one with onFrame (it awaits between frames).
  const seen = [];
  const infos = await Promise.all([a.step(1), a.step(1), a.step(2, (f) => seen.push(f))]);
  assert.deepEqual(infos.map((i) => i.frame), [1, 2, 4]);
  assert.deepEqual(seen, [3, 4]);
  await b.step(1);
  await b.step(1);
  await b.step(2, () => {});
  assert.equal(hashF32(a.positions), hashF32(b.positions));
  // A failed step does not block the next.
  await assert.rejects(a.step(0), (e) => e.code === 'invalid_argument');
  await assert.rejects(a.step(100001, () => {}), (e) => e.code === 'invalid_argument' && e.error.field === 'frames');
  assert.equal((await a.step(1)).frame, 5);
  // free() from inside onFrame: the next frame finds the cloth freed.
  await assert.rejects(a.step(3, (f, cl) => cl.free()), (e) => e instanceof MeshforgeError && e.code === 'freed');
  await assert.rejects(a.step(1), (e) => e.code === 'freed');
  b.free();
});

test('poses apply in call order with queued steps', async () => {
  // set(m1); step(1); set(m2); step(1) without awaiting must equal the
  // same calls awaited one by one (and not two frames towards m2).
  const shirt = tshirt({ targetVerts: 600 });
  const mk = () => mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], substeps: 4, fps: 30 });
  const m1 = formMatrix(0.5);
  const m2 = formMatrix(1.5);
  const a = await mk();
  const b = await mk();
  const c = await mk();
  // Queued: the matrices are also reused arrays, changed after the call.
  const buf = Float32Array.from(m1);
  a.setColliderTransform(0, buf);
  const s1 = a.step(1);
  buf.set(m2);
  a.setColliderTransform(0, buf);
  buf.fill(0); // a copy was queued
  const s2 = a.step(1);
  await Promise.all([s1, s2]);
  b.setColliderTransform(0, m1);
  await b.step(1);
  b.setColliderTransform(0, m2);
  await b.step(1);
  assert.equal(hashF32(a.positions), hashF32(b.positions));
  c.setColliderTransform(0, m2);
  await c.step(1);
  await c.step(1);
  assert.notEqual(hashF32(c.positions), hashF32(b.positions));
  // A pose set right after a queued pose, once the steps are done, is not
  // overwritten by the older one.
  a.setColliderTransform(0, m1);
  const s3 = a.step(1);
  a.setColliderTransform(0, m2);
  await s3;
  a.setColliderTransform(0, m1);
  await a.step(1);
  b.setColliderTransform(0, m1);
  await b.step(1);
  b.setColliderTransform(0, m1);
  await b.step(1);
  assert.equal(hashF32(a.positions), hashF32(b.positions));
  // A bad pose throws at the call even while a step is queued.
  const s4 = a.step(1);
  assert.throws(() => a.setColliderTransform(0, [1, 0, 0, 0.5, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]), (e) => e.code === 'invalid_argument' && e.error.field === 'matrix');
  assert.throws(() => a.setColliderPose(0, new Float32Array(6)), (e) => e.code === 'invalid_argument' && e.error.field === 'pose');
  await s4;
  for (const x of [a, b, c]) x.free();
});

test('queued poses: checked at the call, one slot per collider, a refused one rejects the next step', async () => {
  const shirt = tshirt({ targetVerts: 600 });
  const mk = () => mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], substeps: 4, fps: 30 });
  const nanPose = Float32Array.from(form.positions);
  nanPose[7] = NaN;
  const a = await mk();
  // Not queued and queued: a NaN pose throws at the call; the next step runs.
  assert.throws(() => a.setColliderPose(0, nanPose), (e) => e.code === 'invalid_argument' && e.error.field === 'pose' && /finite/.test(e.message));
  const s1 = a.step(1);
  assert.throws(() => a.setColliderPose(0, nanPose), (e) => e.code === 'invalid_argument' && e.error.field === 'pose');
  const nanM = Float32Array.from(formMatrix(0.1));
  nanM[12] = Infinity;
  assert.throws(() => a.setColliderTransform(0, nanM), (e) => e.code === 'invalid_argument' && e.error.field === 'matrix');
  const s2 = a.step(1);
  assert.deepEqual((await Promise.all([s1, s2])).map((i) => i.frame), [1, 2]);
  // 1000 poses behind one step: the queue keeps one slot, the last pose wins.
  const b = await mk();
  const ref = await mk();
  const t = b.step(30);
  for (let k = 1; k <= 1000; k++) b.setColliderTransform(0, formMatrix(k / 1000));
  b.setColliderPose(0, form.positions); // a pose for the same collider replaces the matrix...
  b.setColliderTransform(0, formMatrix(0.7)); // ...and the last call wins
  assert.ok(b._pending <= 2, `pending ${b._pending}`);
  const u = b.step(1);
  await Promise.all([t, u]);
  await ref.step(30);
  ref.setColliderTransform(0, formMatrix(0.7));
  await ref.step(1);
  assert.equal(hashF32(b.positions), hashF32(ref.positions));
  // A backend that refuses a pose the wrapper accepted: the next step
  // rejects with its error; a later pose for that collider that applies
  // clears it.
  const { cpuEngine } = await import('../runtime/meshforge-cloth-core.js');
  const m = await api('pkg-cloth', 'meshforge_cloth');
  m.registerClothBackend('gpu', (o, ctx) => {
    const e = cpuEngine(o, ctx);
    const set = e.setColliderTransform;
    const setPose = e.setColliderPose;
    return Object.assign(e, {
      backend: 'gpu',
      setColliderTransform: (i, mm) => { if (mm[12] > 5) throw new Error('too far for this backend'); set(i, mm); },
      setColliderPose: (i, p) => { if (p[0] > 5) throw new Error('pose too far for this backend'); setPose(i, p); },
    });
  });
  const c = await m.cloth({ mesh: shirt, colliders: [form], backend: 'gpu', substeps: 4 });
  const far = Float32Array.from(formMatrix(0.1));
  far[12] = 9;
  const c1 = c.step(1);
  c.setColliderTransform(0, far);
  const c2 = c.step(1);
  await c1;
  await assert.rejects(c2, /too far for this backend/);
  assert.equal((await c.step(1)).frame, 2); // the error was used up
  const c3 = c.step(1);
  c.setColliderTransform(0, far); // refused when applied, no step queued after it
  await c3;
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(c._pending, 0); // so the next pose applies now, not queued
  c.setColliderTransform(0, formMatrix(0.2)); // applies now: clears the error
  assert.equal((await c.step(1)).frame, 4);

  // Refused with no step queued: thrown at the call, as pose_refused.
  const refused = (field, collider, re) => (e) =>
    e instanceof MeshforgeError && e.code === 'pose_refused' && e.collider === collider && e.error.collider === collider &&
    e.error.field === field && Array.isArray(e.error.others) && e.error.others.length === 0 && /backend "cpu"/.test(e.error.hint) && re.test(e.message) && re.test(e.cause.message) && Array.isArray(e.others) && e.others.length === 0;
  assert.equal(c._pending, 0);
  assert.throws(() => c.setColliderTransform(0, far), refused('matrix', 0, /too far for this backend/));
  const farPose = Float32Array.from(form.positions);
  for (let i = 0; i < farPose.length; i += 3) farPose[i] += 9;
  assert.throws(() => c.setColliderPose(0, farPose), refused('pose', 0, /pose too far/));
  assert.equal((await c.step(1)).frame, 5); // nothing was kept for the step
  // Queued and refused: a bad step() call leaves the refusal for the next one.
  const c6 = c.step(1);
  c.setColliderPose(0, farPose);
  await c6;
  await assert.rejects(c.step(0), (e) => e instanceof MeshforgeError && e.code === 'invalid_argument' && e.error.field === 'frames');
  // So does a call past the work budget (with or without onFrame): it is
  // refused before the pose refusal is used up.
  await assert.rejects(c.step(100000), (e) => e instanceof MeshforgeError && e.code === 'invalid_argument' && e.error.field === 'frames' && /fewer frames/.test(e.message));
  await assert.rejects(c.step(100000, () => {}), (e) => e instanceof MeshforgeError && e.code === 'invalid_argument' && e.error.field === 'frames' && /fewer frames/.test(e.message));
  assert.equal(c.frame, 6);
  await assert.rejects(c.step(1), refused('pose', 0, /pose too far/));
  assert.equal((await c.step(1)).frame, 7);
  // A stored refusal, then a direct refusal for the same collider: thrown at
  // the call, and the older one is dropped, so the next step runs.
  const c8 = c.step(1);
  c.setColliderTransform(0, far); // queued: refused when the queue drains
  await c8;
  await new Promise((q) => setTimeout(q, 0));
  assert.equal(c._pending, 0);
  const far7 = Float32Array.from(far);
  far7[12] = 7;
  assert.throws(() => c.setColliderTransform(0, far7), refused('matrix', 0, /too far for this backend/));
  assert.equal((await c.step(1)).frame, 9);

  // Two colliders: a far box (0, refused when far) and the form (1, the
  // shirt pinned to it). A refusal for 0 does not drop 1's pose in the
  // same queue entry, and a pose for 1 does not clear 0's refusal.
  const box = { positions: Float32Array.from([0, 1, 2, 3, 4, 5, 6, 7].flatMap((k) => [k & 1 ? 2.1 : 2, k & 2 ? 0.1 : 0, k & 4 ? 0.1 : 0])), indices: new Uint32Array([0, 4, 6, 0, 6, 2, 1, 3, 7, 1, 7, 5, 0, 1, 5, 0, 5, 4, 2, 6, 7, 2, 7, 3, 0, 2, 3, 0, 3, 1, 4, 5, 7, 4, 7, 6]) };
  const two = () => m.cloth({ mesh: shirt, colliders: [box, form], pins: [{ vertices: shirt.pins, collider: 1 }], backend: 'gpu', substeps: 4 });
  const d = await two();
  const r = await two();
  const d1 = d.step(1);
  d.setColliderTransform(0, far);
  d.setColliderTransform(1, formMatrix(0.3));
  const d2 = d.step(1);
  await d1;
  await assert.rejects(d2, (e) => e.code === 'pose_refused' && e.collider === 0 && e.error.collider === 0 && /too far for this backend/.test(e.message) && /too far/.test(e.cause.message) && e.others.length === 0);
  await d.step(1); // the form reaches m(0.3) over this frame
  await r.step(1);
  r.setColliderTransform(1, formMatrix(0.3));
  await r.step(1);
  assert.equal(hashF32(d.positions), hashF32(r.positions), "collider 1's pose applied despite collider 0's refusal");
  const d3 = d.step(1);
  d.setColliderTransform(0, far); // refused when applied
  await d3;
  await new Promise((q) => setTimeout(q, 0));
  assert.equal(d._pending, 0);
  d.setColliderTransform(1, formMatrix(0.4)); // applies now; collider 0's refusal stays
  await assert.rejects(d.step(1), /too far for this backend/);
  // The rejection cleared the refusal, so the next step runs.
  assert.equal((await d.step(1)).frame, 4);
  // Both refused in one slot: the first in call order (1) is thrown, 0 is in others.
  const d5 = d.step(1);
  d.setColliderTransform(0, formMatrix(0));
  d.setColliderTransform(1, far);
  d.setColliderTransform(0, far); // 0's latest pose comes after 1's
  await d5;
  await assert.rejects(d.step(1), (e) => {
    const [o] = e.others;
    return e instanceof MeshforgeError && e.code === 'pose_refused' && e.collider === 1 && e.error.field === 'matrix' && e.others.length === 1 &&
      o.collider === 0 && o.error instanceof MeshforgeError && o.error.code === 'pose_refused' && o.error.collider === 0 && o.error.error.collider === 0 &&
      /too far for this backend/.test(o.error.cause.message) && o.error.others.length === 0 &&
      e.error.others.length === 1 && e.error.others[0].collider === 0 && /^collider 0: too far/.test(e.error.others[0].message);
  });
  assert.equal((await d.step(1)).frame, 6);
  for (const x of [a, b, ref, c, d, r]) x.free();
});

test('a positions pose as the last call after matrices wins, as if set alone', async () => {
  const shirt = tshirt({ targetVerts: 600 });
  const mk = () => mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], substeps: 4, fps: 30 });
  // The form moved by m(0.6), as positions.
  const m = formMatrix(0.6);
  const posed = new Float32Array(form.positions.length);
  for (let i = 0; i < posed.length; i += 3) {
    const [x, y, z] = [form.positions[i], form.positions[i + 1], form.positions[i + 2]];
    for (let k = 0; k < 3; k++) posed[i + k] = Math.fround(m[k] * x + m[4 + k] * y + m[8 + k] * z + m[12 + k]);
  }
  const a = await mk();
  const ref = await mk();
  const t = a.step(2);
  a.setColliderTransform(0, formMatrix(0.2));
  a.setColliderTransform(0, formMatrix(0.9));
  a.setColliderPose(0, posed);
  const u = a.step(1);
  await Promise.all([t, u]);
  await ref.step(2);
  ref.setColliderPose(0, posed);
  await ref.step(1);
  assert.equal(hashF32(a.positions), hashF32(ref.positions));
  a.free();
  ref.free();
});

test('affine tolerance, typed index arrays, frozen fallback, max frames from the engine', async () => {
  const shirt = tshirt({ targetVerts: 500 });
  const c = await mf.cloth({ mesh: { ...shirt, indices: Uint16Array.from(shirt.indices) }, colliders: [{ positions: form.positions, indices: Int32Array.from(form.indices) }] });
  // float32 pipelines give 0.99999994 for the last element: accepted.
  const m = Float32Array.from(formMatrix(0.2));
  m[15] = 0.99999994;
  m[3] = 1e-7;
  c.setColliderTransform(0, m);
  await c.step(1);
  assert.ok(Object.isFrozen(c.fallback) && Object.isFrozen(c.report().fallback));
  assert.throws(() => c.report().fallback.push({}), TypeError);
  c.free();
  const { MAX_FRAMES } = await import('../runtime/meshforge-cloth-core.js');
  const glue = await import('../pkg-cloth/meshforge_cloth.js');
  assert.equal(glue.cloth_max_frames(), MAX_FRAMES);
  await assert.rejects(mf.cloth({ mesh: shirt, colliders: [{ positions: form.positions, indices: new Int32Array([0, 1, -2]) }] }), (e) => e.code === 'invalid_argument' && e.error.field === 'colliders[0].indices[2]');
});

test('the fixture shirt gives the hash the native Rust test pins', async () => {
  // crates/meshforge-wasm/tests/cloth_fixture.rs checks the same
  // value natively; web/test/make-cloth-fixture.mjs wrote the input.
  const b = readFileSync(new URL('../../crates/meshforge-wasm/tests/fixtures/cloth-shirt.bin', import.meta.url));
  const words = new Uint32Array(b.buffer, b.byteOffset, 9);
  assert.equal(words[0], 0x5343464d);
  const [nv, ni, nf, np, nfv, nft, frames] = words.slice(2);
  let at = b.byteOffset + 36;
  const take = (T, n) => {
    const a = new T(b.buffer.slice(at, at + n * 4));
    at += n * 4;
    return a;
  };
  const positions = take(Float32Array, nv * 3);
  const indices = take(Uint32Array, ni);
  const faceSizes = take(Uint32Array, nf);
  const pins = take(Uint32Array, np);
  const fpos = take(Float32Array, nfv * 3);
  const ftri = take(Uint32Array, nft * 3);
  const mats = take(Float32Array, frames * 16);
  assert.equal(at, b.byteOffset + b.length);
  const cloth = await mf.cloth({ mesh: { positions, indices, faceSizes }, colliders: [{ positions: fpos, indices: ftri }], pins: [{ vertices: pins, collider: 0 }], preset: 'cotton', substeps: 8, fps: 30 });
  for (let f = 0; f < frames; f++) {
    cloth.setColliderTransform(0, mats.subarray(f * 16, f * 16 + 16));
    await cloth.step(1);
  }
  assert.equal(cloth.report().penetrations, 0);
  assert.equal(hashF32(cloth.positions), '0x53edfec32899696f');
  cloth.free();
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
    // Indices are checked, not coerced (Uint32Array.from would make 0 of NaN and 1 of 1.7).
    [{ mesh: { positions: [0, 0, 0, 1, 0, 0, 0, 1, 0], indices: [0, 1, 1.7] } }, 'mesh.indices[2]', /whole number/],
    [{ mesh: { positions: [0, 0, 0, 1, 0, 0, 0, 1, 0], indices: [0, NaN, 2] } }, 'mesh.indices[1]', /whole number/],
    [{ mesh: { positions: [0, 0, 0, 1, 0, 0, 0, 1, 0], indices: ['x', 1, 2] } }, 'mesh.indices[0]', /whole number/],
    [{ mesh: { positions: [0, 0, 0, 1, 0, 0, 0, 1, 0], indices: new Float64Array([0, 1, -2]) } }, 'mesh.indices[2]', /whole number/],
    [{ mesh: shirt, pins: [{ vertices: [0.5] }] }, 'pins[0].vertices[0]', /whole number/],
    [{ mesh: shirt, colliders: [{ ...form, faceSizes: [3] }] }, 'colliders[0].faceSizes', /triangles only/],
    // Two faces wound against each other: the shared edge would be cut (a slit).
    [{ mesh: { positions: [0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0], indices: [0, 1, 2, 2, 0, 3] } }, 'mesh', /[1-9]\d* edges cut/],
    // A degenerate face the builder would drop (no vertex split): refused, not silently left out.
    [{ mesh: { positions: [0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0], indices: [0, 1, 2, 0, 2, 3, 0, 0, 1] } }, 'mesh', /1 faces dropped/],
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
  // Not affine (a row-major matrix, or a projection): refused.
  const rowMajor = [1, 0, 0, 0.2, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  assert.throws(() => c.setColliderTransform(0, rowMajor), (e) => e.code === 'invalid_argument' && e.error.field === 'matrix' && /0, 0, 0, 1/.test(e.message));
  assert.throws(() => c.setColliderTransform(5, formMatrix(0)), (e) => e.code === 'invalid_argument');
  assert.throws(() => c.setColliderPose(0, new Float32Array(9)), (e) => e.code === 'invalid_argument' && e.error.field === 'pose');
  await assert.rejects(c.step(0), (e) => e.code === 'invalid_argument');
  c.free();
  const presets = mf.clothPresets();
  assert.deepEqual(presets.map((p) => p.name), ['cotton', 'silk', 'denim', 'leather', 'rubber', 'wool', 'jersey', 'twill', 'twill_structured', 'felt']);
  assert.deepEqual(presets.filter((p) => p.shape_stiffness).map((p) => [p.name, p.shape_stiffness]), [['twill', 3e4], ['twill_structured', 1e5], ['felt', 1e5]]);
});

/** A 10 cm x 2 cm strip of quads in the xz plane, its first two columns pinned in place. */
function strip() {
  const [nx, nz] = [20, 4];
  const positions = [];
  for (let j = 0; j <= nz; j++) for (let i = 0; i <= nx; i++) positions.push((0.1 * i) / nx, 0.5, (0.02 * j) / nz);
  const indices = [];
  const w = nx + 1;
  for (let j = 0; j < nz; j++) for (let i = 0; i < nx; i++) { const a = j * w + i; indices.push(a, a + w, a + w + 1, a + 1); }
  const pins = [];
  for (let j = 0; j <= nz; j++) pins.push(j * w, j * w + 1);
  return { mesh: { positions: new Float32Array(positions), indices: new Uint32Array(indices), faceSizes: new Uint32Array(nx * nz).fill(4) }, pins: [{ vertices: pins }], n: w * (nz + 1) };
}

test('stiff cloth: shape matching, the stiff presets and per-vertex fields', async () => {
  const s = strip();
  const tip = async (extra) => {
    const c = await mf.cloth({ mesh: s.mesh, pins: s.pins, bend: 1e-6, substeps: 8, fps: 24, backend: 'cpu', ...extra });
    await c.step(48);
    let y = Infinity;
    for (let i = 1; i < c.positions.length; i += 3) y = Math.min(y, c.positions[i]);
    const r = c.report();
    const h = hashF32(c.positions);
    c.free();
    return { y: y - 0.5, r, h };
  };
  const plain = await tip({});
  const held = await tip({ shapeStiffness: 1e6 });
  assert.ok(plain.y < -0.05, `plain tip ${plain.y}`);
  assert.ok(held.y > -0.005, `held tip ${held.y}`);
  assert.ok(held.r.shape_clusters > 0 && plain.r.shape_clusters === 0);
  assert.deepEqual(held.r.warnings, []);
  // One number or one per vertex (array or Float32Array): the same bits.
  assert.equal((await tip({ shapeStiffness: new Float32Array(s.n).fill(1e6) })).h, held.h);
  assert.equal((await tip({ shapeStiffness: Array(s.n).fill(1e6) })).h, held.h);
  // A stiff preset turns it on; shapeStiffness 0 turns it off again.
  const felt = await tip({ preset: 'felt', bend: undefined });
  assert.equal(felt.r.preset, 'felt');
  assert.ok(felt.r.shape_clusters > 0 && felt.y > -0.01, `felt ${felt.y}`);
  const off = await tip({ preset: 'felt', bend: undefined, shapeStiffness: 0, shapeLevels: 2 });
  assert.equal(off.r.shape_clusters, 0);
  assert.ok(off.r.warnings.some((w) => /shape matching off/.test(w)), JSON.stringify(off.r.warnings));
  // Solver iterations and per-vertex bend and stretch scales are taken
  // (bending alone barely holds a strip: see bench-blender/README.md).
  assert.ok((await tip({ solverIterations: 4 })).y > plain.y);
  for (const extra of [{ bendScale: new Float32Array(s.n).fill(1e3) }, { stretchScale: Array(s.n).fill(0.5) }]) {
    assert.notEqual((await tip(extra)).h, plain.h, JSON.stringify(Object.keys(extra)));
  }
  // Refusals name the field as the option is spelled (camelCase, with any [i]).
  for (const [extra, field] of [
    [{ shapeStiffness: -1 }, 'shapeStiffness'],
    [{ shapeStiffness: [1, 2] }, 'shapeStiffness'],
    [{ shapeStiffness: [] }, 'shapeStiffness'],
    [{ bendScale: [1, 2] }, 'bendScale'],
    [{ bendScale: new Float32Array(0) }, 'bendScale'],
    [{ stretchScale: [] }, 'stretchScale'],
    [{ bendScale: 2 }, 'bendScale'],
    [{ stretchScale: 0.5 }, 'stretchScale'],
    [{ stretchScale: Array(s.n).fill(NaN) }, 'stretchScale[0]'],
    [{ shapeStiffness: 'x' }, 'shapeStiffness'],
    [{ shapeStiffness: NaN }, 'shapeStiffness'],
    [{ shapeRadius: Infinity }, 'shapeRadius'],
    [{ gravity: [0, NaN, 0] }, 'gravity[1]'],
    [{ solverIterations: 0 }, 'solverIterations'],
    [{ shapeLevels: 9 }, 'shapeLevels'],
    [{ stretchIterations: 0 }, 'stretchIterations'],
  ]) {
    await assert.rejects(mf.cloth({ mesh: s.mesh, pins: s.pins, backend: 'cpu', ...extra }), (e) => e.code === 'invalid_argument' && e.error.field === field && !/null/.test(e.message) && (field === 'shapeStiffness' || !/a number or/.test(e.message)), `${JSON.stringify(Object.keys(extra))} ${field}`);
  }
});

test('stiff cloth runs on the CPU: a gpu backend, auto or asked for, is passed over with the reason in fallback', async () => {
  const s = strip();
  const m = await api('pkg-cloth', 'meshforge_cloth');
  let called = 0;
  const { cpuEngine } = await import('../runtime/meshforge-cloth-core.js');
  m.registerClothBackend('gpu', (o, ctx) => (called++, Object.assign(cpuEngine(o, ctx), { backend: 'gpu' })));
  const opts = { mesh: s.mesh, pins: s.pins, substeps: 4 };
  for (const extra of [{ preset: 'felt' }, { shapeStiffness: 1e5 }, { shapeStiffness: new Float32Array(s.n).fill(1e5) }, { solverIterations: 2 }]) {
    for (const backend of ['auto', 'gpu']) {
      const c = await m.cloth({ ...opts, ...extra, backend });
      assert.equal(c.backend, 'cpu', `${backend} ${JSON.stringify(Object.keys(extra))}`);
      assert.equal(c.fallback.length, 1);
      assert.equal(c.fallback[0].backend, 'gpu');
      assert.match(c.fallback[0].reason, /CPU only/);
      assert.deepEqual(c.report().fallback, c.fallback);
      await c.step(2);
      assert.equal(c.frame, 2);
      // The same bits as asking for the CPU.
      const cpu = await m.cloth({ ...opts, ...extra, backend: 'cpu' });
      await cpu.step(2);
      assert.equal(hashF32(c.positions), hashF32(cpu.positions));
      c.free();
      cpu.free();
    }
  }
  assert.equal(called, 0);
  // Without them the gpu backend still runs (felt with shape matching off too).
  for (const backend of ['auto', 'gpu']) {
    const g = await m.cloth({ ...opts, preset: 'felt', shapeStiffness: 0, backend });
    assert.equal(g.backend, 'gpu');
    assert.deepEqual(g.fallback, []);
    g.free();
  }
  assert.equal(called, 2);
  // The real WebGPU backend (web/runtime/meshforge-cloth-gpu.js) on a build
  // without it: stiff cloth never reaches it; a soft cloth asked for "gpu"
  // still throws backend_unavailable (no GPU path in this build).
  const { registerGpuCloth } = await import('../runtime/meshforge-cloth-gpu.js');
  const r = await api('pkg-cloth', 'meshforge_cloth');
  registerGpuCloth(r);
  const felt = await r.cloth({ ...opts, preset: 'felt', backend: 'gpu' });
  assert.equal(felt.backend, 'cpu');
  assert.deepEqual(felt.fallback.map((f) => f.backend), ['gpu']);
  assert.match(felt.fallback[0].reason, /shape matching/);
  felt.free();
  await assert.rejects(r.cloth({ ...opts, preset: 'cotton', backend: 'gpu' }), (e) => e.code === 'backend_unavailable');
  // A backend that is not registered is still refused, stiff or not.
  await assert.rejects(m.cloth({ ...opts, preset: 'felt', backend: 'metal' }), (e) => e.code === 'backend_unavailable');
});

test('the cap scene (web/cloth/cap.js): the native layout, the pose, a short structured run', async () => {
  const { cap, bill, head, bandZ, pose, poseMatrix, capOptions, BILL_GAP } = await import('../cloth/cap.js');
  const zb = bandZ();
  const c = cap(18, zb, 'six');
  // As crates/meshforge/examples/support/cap_scene.rs: 2,161 vertices at
  // res 18 (bench-blender/README.md), the band front over ±65°.
  assert.equal(c.positions.length / 3, 2161);
  assert.equal(c.bandFront.length, 39);
  assert.equal(c.faceSizes.length, c.look.length);
  assert.equal(cap(18, zb, 'five').positions.length / 3, 2161);
  // The matrix is cap_scene.rs's `posed`: yaw about Z, nod about Y through (0, 0, -0.1).
  const posed = ([x, y, z], [yaw, nod]) => {
    const [s, k] = [Math.sin(yaw), Math.cos(yaw)];
    const qv = [k * x - s * y, s * x + k * y, z];
    const [sn, cn] = [Math.sin(nod), Math.cos(nod)];
    const zz = qv[2] + 0.1;
    return [cn * qv[0] + sn * zz, qv[1], -sn * qv[0] + cn * zz - 0.1];
  };
  for (const f of [0, 50, 120, 180, 200]) {
    const m = poseMatrix(pose(f));
    const p = [0.07, -0.03, 0.05];
    const got = [0, 1, 2].map((r) => m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]);
    posed(p, pose(f)).forEach((v, i) => assert.ok(Math.abs(v - got[i]) < 1e-6, `frame ${f}`));
  }
  const cloth = await mf.cloth({ mesh: c, colliders: [head(), bill(zb, BILL_GAP)], pins: [{ vertices: c.bandFront, collider: 1 }], backend: 'cpu', ...capOptions(c, { kind: 'structured' }) });
  for (let f = 1; f <= 12; f++) {
    const m = poseMatrix(pose(f + 36));
    cloth.setColliderTransform(0, m);
    cloth.setColliderTransform(1, m);
    await cloth.step(1);
  }
  const r = cloth.report();
  assert.ok(r.shape_clusters > 0 && r.pins_bound === 39, JSON.stringify(r));
  assert.equal(r.penetrations, 0);
  assert.ok(r.max_strain < 0.1, `strain ${r.max_strain}`);
  assert.deepEqual(r.warnings, []);
  assert.ok(cloth.positions.every(Number.isFinite));
  cloth.free();
  assert.throws(() => capOptions(c, { kind: 'floppy' }), /structured, soft or plain/);
});

test('garment: a pattern T-shirt, welded, near its target, deterministic, simulates', async () => {
  const a = mf.garment({ kind: 'tshirt', targetVertices: 1500, form });
  const b = mf.garment({ kind: 'tshirt', targetVertices: 1500, form });
  const n = a.positions.length / 3;
  assert.ok(Math.abs(n / 1500 - 1) < 0.05, `${n} vertices`);
  assert.equal(hashF32(a.positions), hashF32(b.positions));
  assert.deepEqual(a.indices, b.indices);
  // Every welded edge has one or two triangles (no non-manifold edges);
  // the open ones are the hem, the cuffs and the neckline only.
  const count = new Map();
  for (let t = 0; t < a.indices.length; t += 3) {
    for (let k = 0; k < 3; k++) {
      const [u, v] = [a.indices[t + k], a.indices[t + ((k + 1) % 3)]];
      const key = Math.min(u, v) * n + Math.max(u, v);
      count.set(key, (count.get(key) ?? 0) + 1);
    }
  }
  assert.ok([...count.values()].every((c) => c === 1 || c === 2));
  const r = a.render;
  assert.equal(r.indices.length, a.indices.length);
  for (let t = 0; t < r.indices.length; t++) assert.equal(r.source[r.indices[t]], a.indices[t]);
  assert.ok(r.edgeKind.every((k) => k >= 1 && k <= 3));
  assert.ok(a.pins.length > 0 && a.report.p95_strain < 0.1, JSON.stringify(a.report));
  assert.deepEqual(a.report.panels, ['front', 'back', 'sleeve_r', 'sleeve_l']);
  const cloth = await mf.cloth({ mesh: { positions: a.positions, indices: a.indices }, colliders: [form], pins: [{ vertices: a.pins, collider: 0 }], preset: 'cotton', substeps: 8, fps: 30 });
  for (let f = 1; f <= 6; f++) {
    cloth.setColliderTransform(0, formMatrix(f / 30));
    await cloth.step(1);
  }
  assert.ok(cloth.positions.every(Number.isFinite));
  assert.equal(cloth.report().penetrations, 0);
  cloth.free();
  // The built-in form when none is given; options are checked.
  assert.ok(mf.garment({ targetVertices: 800 }).positions.length > 0);
  assert.throws(() => mf.garment({ chest: 0.1 }), (e) => e instanceof MeshforgeError && e.code === 'invalid_argument' && /chest/.test(e.message));
  assert.throws(() => mf.garment({ chestSize: 1 }), (e) => e instanceof MeshforgeError && e.error.field === 'chestSize');
  assert.throws(() => mf.garment({ kind: 'dress' }), (e) => e instanceof MeshforgeError && e.error.field === 'kind');
  // The engine's refusals name the option as the runtime spells it.
  assert.throws(() => mf.garment({ chest: 0.1 }), (e) => e.error.field === 'chest');
  assert.throws(() => mf.garment({ neckDepth: 0.01, backNeckDepth: 0.1 }), (e) => e.code === 'invalid_argument' && e.error.field === 'backNeckDepth');
  assert.throws(() => mf.garment({ targetVertices: 1.5 }), (e) => e.error.field === 'targetVertices');
  // A bad form names it (form.indices: an index past the positions).
  assert.throws(
    () => mf.garment({ targetVertices: 800, form: { positions: new Float32Array(9), indices: new Uint32Array([0, 1, 7]) } }),
    (e) => e.code === 'invalid_argument' && (e.error.field === 'form' || e.error.field.startsWith('form.')),
  );
  assert.throws(() => mf.garment({ fit: 'baggy' }), (e) => e.code === 'invalid_argument' && e.error.field === 'fit');
  assert.ok(mf.garment({ targetVertices: 800, fit: 'slim' }).report.p95_strain < 0.08);
  assert.throws(
    () => mf.garment({ chest: 1.2463, length: 0.3955, sleeveLength: 0.5979, cuff: 0.4721, neckWidth: 0.253, neckDepth: 0.1198, backNeckDepth: 0.1025, shoulderWidth: 0.5599, shoulderDrop: 0.0784, armholeDepth: 0.3143, capHeight: 0.2486, targetVertices: 1702 }),
    (e) => e.code === 'invalid_argument' && e.error.field === 'capHeight',
  );
});

/** FNV-1a 64 over the positions' little-endian bytes. */
function fnv(f32) {
  const b = new Uint8Array(f32.buffer, f32.byteOffset, f32.byteLength);
  let h = 0xcbf29ce484222325n;
  for (const x of b) h = BigInt.asUintN(64, (h ^ BigInt(x)) * 0x100000001b3n);
  return h.toString(16).padStart(16, '0');
}

test('garment: the default shirt has the same bits as the native build (GARMENT_HASH in tshirt.rs)', () => {
  const g = mf.garment({ kind: 'tshirt', targetVertices: 1500 });
  assert.equal(fnv(g.positions), GARMENT_HASH);
});

/** Pinned with `REST_HASH` in crates/meshforge-wasm/src/cloth.rs (`set_rest_runs_as_with_rest`, native `ClothSim::with_rest`): re-pin both together. */
const REST_HASH = '0d7f205d35afdbc1';

test('cloth rest: a pattern rest through the runtime has the native with_rest bits (REST_HASH in cloth.rs); rest options are checked', async () => {
  const g = mf.garment({ kind: 'tshirt', targetVertices: 600 });
  assert.equal(g.pattern.length, g.indices.length * 2);
  const make = (rest) =>
    mf.cloth({ mesh: { positions: g.positions, indices: g.indices }, pins: [{ vertices: g.pins }], preset: 'jersey', substeps: 8, fps: 30, ...(rest === undefined ? {} : { rest }) });
  const c = await make({ pattern: g.pattern, seamBendDeg: 10 });
  await c.step(8);
  const h = fnv(c.positions);
  c.free();
  const plain = await make(undefined);
  await plain.step(8);
  assert.notEqual(fnv(plain.positions), h, 'the rest changed nothing');
  plain.free();
  assert.equal(h, REST_HASH);
  // A plain array works as a Float32Array does.
  const arr = await make({ pattern: Array.from(g.pattern), seamBendDeg: 10 });
  await arr.step(8);
  assert.equal(fnv(arr.positions), h);
  arr.free();
  const refused = (rest, field) =>
    assert.rejects(make(rest), (e) => e instanceof MeshforgeError && e.code === 'invalid_argument' && e.error.field === field, JSON.stringify(field));
  await refused({ pattern: g.pattern.subarray(6) }, 'rest.pattern');
  await refused({ positions: g.positions.subarray(3) }, 'rest.positions');
  const far = Float32Array.from(g.positions);
  far[4] = 2e9;
  await refused({ pattern: g.pattern, positions: far }, 'rest.positions');
  await refused({ seamBendDeg: 5, positions: g.positions }, 'rest.seamBendDeg');
  await refused({ pattern: g.pattern, seamBendDeg: Infinity }, 'rest.seamBendDeg');
  await refused({ bendModelFrom: 'start' }, 'rest.bendModelFrom');
  await refused({ pattern: g.pattern, bend: 'start', bendModelFrom: 'start' }, 'rest.bendModelFrom');
  await refused({ bend: 'curly' }, 'rest.bend');
  await refused({ sideways: 1 }, 'rest.sideways');
  await refused({}, 'rest');
  await refused([1], 'rest');
  // Accepted: a seam angle makes the start-angle rest differ; a flat rest alone.
  for (const rest of [{ pattern: g.pattern, bend: 'start', bendModelFrom: 'start', seamBendDeg: 5 }, { bend: 'flat' }, { positions: g.positions }, null]) {
    const ok = await make(rest);
    await ok.step(1);
    assert.ok(ok.positions.every(Number.isFinite));
    ok.free();
  }
});

test('garment on the form with arm stubs: sleeves hang on the arms, three colliders', async () => {
  const arms = [formArm(1, 24), formArm(-1, 24)];
  for (const [i, a] of arms.entries()) {
    const side = i === 0 ? 1 : -1;
    let maxX = -Infinity;
    for (let k = 0; k < a.positions.length; k += 3) maxX = Math.max(maxX, side * a.positions[k]);
    assert.ok(maxX > 0.33 && maxX < 0.37, `arm reaches ${maxX}`);
    // Closed: every edge in exactly two triangles.
    const count = new Map();
    for (let t = 0; t < a.indices.length; t += 3) {
      for (let k = 0; k < 3; k++) {
        const [u, v] = [a.indices[t + k], a.indices[t + ((k + 1) % 3)]];
        const key = Math.min(u, v) * 1e6 + Math.max(u, v);
        count.set(key, (count.get(key) ?? 0) + 1);
      }
    }
    assert.ok([...count.values()].every((c) => c === 2));
  }
  const parts = [form, ...arms];
  const shirt = mf.garment({ kind: 'tshirt', targetVertices: 1500, form: joinMeshes(parts) });
  assert.ok(shirt.report.p95_strain < 0.08, JSON.stringify(shirt.report));
  const cloth = await mf.cloth({ mesh: { positions: shirt.positions, indices: shirt.indices }, colliders: parts, pins: [{ vertices: shirt.pins, collider: 0 }], preset: 'cotton', substeps: 8, fps: 30 });
  for (let f = 1; f <= 6; f++) {
    const m = formMatrix(f / 30);
    for (let i = 0; i < parts.length; i++) cloth.setColliderTransform(i, m);
    await cloth.step(1);
  }
  assert.ok(cloth.positions.every(Number.isFinite));
  assert.equal(cloth.report().penetrations, 0);
  cloth.free();
});

test('cloth budgets: memory refused at creation, a step too long refused, as cloth_simulate', async () => {
  // A 400 x 400 grid (160,801 vertices): fine plain, but felt with four
  // shape-matching levels would need about 1.1 GiB (7 KiB per vertex).
  const n = 400;
  const pos = new Float32Array((n + 1) * (n + 1) * 3);
  for (let j = 0; j <= n; j++) for (let i = 0; i <= n; i++) pos.set([i / n, 1, j / n], 3 * (j * (n + 1) + i));
  const idx = new Uint32Array(n * n * 4);
  for (let j = 0, k = 0; j < n; j++) for (let i = 0; i < n; i++, k += 4) { const a = j * (n + 1) + i; idx.set([a, a + n + 1, a + n + 2, a + 1], k); }
  const big = { positions: pos, indices: idx, faceSizes: new Uint32Array(n * n).fill(4) };
  await assert.rejects(mf.cloth({ mesh: big, preset: 'felt', shapeLevels: 4, backend: 'cpu' }), (e) => e.code === 'invalid_argument' && e.error.field === 'shapeLevels' && /MiB/.test(e.message), 'memory');
  const plain = await mf.cloth({ mesh: big, preset: 'felt', shapeStiffness: 0, backend: 'cpu' });
  plain.free();
  // Work: 105 vertices x 256 substeps x 64 iterations is 1.7M vertex-substeps
  // a frame; 2^28 allows 156 frames in one call.
  const s = strip();
  const c = await mf.cloth({ mesh: s.mesh, pins: s.pins, substeps: 256, solverIterations: 64, backend: 'cpu' });
  await assert.rejects(c.step(200), (e) => e.code === 'invalid_argument' && e.error.field === 'frames' && /fewer frames/.test(e.message), 'work');
  assert.equal(c.frame, 0);
  // With onFrame the engine advances one frame at a time; the whole call is
  // still checked first, so nothing runs.
  let seen = 0;
  await assert.rejects(c.step(200, () => seen++), (e) => e.code === 'invalid_argument' && e.error.field === 'frames' && /fewer frames/.test(e.message), 'work, onFrame');
  assert.equal(c.frame, 0);
  assert.equal(seen, 0);
  await c.step(1);
  assert.equal(c.frame, 1);
  c.free();
});

test('selfExclusion and untangle: a crossed strip comes apart; options and the budget are checked', async () => {
  // A 30 x 10 strip of 2 cm cells folded in half, a 3 x 3 patch of the
  // upper half pushed down through the lower one; its rest is the strip
  // folded without the dent.
  const [nu, nv, e] = [30, 10, 0.02];
  const w = nu + 1;
  const flat = [];
  const crossed = [];
  for (let v = 0; v <= nv; v++) {
    for (let u = 0; u <= nu; u++) {
      const p = u <= 15 ? [u * e, 0, v * e] : [(30 - u) * e + 0.0033, 0.04, v * e + 0.0071];
      const dent = u >= 22 && u <= 24 && v >= 4 && v <= 6;
      flat.push(...p);
      crossed.push(p[0], dent ? -0.015 : p[1], p[2]);
    }
  }
  const indices = [];
  for (let v = 0; v < nv; v++) for (let u = 0; u < nu; u++) { const a = v * w + u; indices.push(a, a + 1, a + w + 1, a, a + w + 1, a + w); }
  const mesh = { positions: new Float32Array(crossed), indices: new Uint32Array(indices) };
  await assert.rejects(mf.cloth({ mesh, selfCollision: true, selfExclusion: 'near', backend: 'cpu' }), (err) => err.code === 'invalid_argument' && err.error.field === 'selfExclusion');
  const cloth = await mf.cloth({ mesh, selfCollision: true, selfExclusion: 'rest', gravity: [0, 0, 0], rest: { positions: new Float32Array(flat) }, backend: 'cpu' });
  await assert.rejects(cloth.untangle({ maxRound: 3 }), (err) => err.code === 'invalid_argument' && err.error.field === 'maxRound');
  // 1000 rounds testing every pair: past the work budget, nothing moves.
  await assert.rejects(cloth.untangle({ maxRounds: 1000, testsPerTriangle: 1000000 }), (err) => err.code === 'invalid_argument' && err.error.field === 'maxRounds');
  const before = Float32Array.from(cloth.positions);
  const r = await cloth.untangle();
  assert.ok(r.before > 0 && r.before_complete && r.after < r.before && r.complete && r.moved > 0, JSON.stringify(r));
  assert.notDeepEqual(Float32Array.from(cloth.positions), before);
  // Nothing left to gain: nothing changes.
  const at = Float32Array.from(cloth.positions);
  const again = await cloth.untangle();
  assert.equal(again.before, r.after);
  if (again.after === again.before) {
    assert.equal(again.moved, 0);
    assert.deepEqual(Float32Array.from(cloth.positions), at);
  }
  await cloth.step(2);
  assert.equal(cloth.frame, 2);
  cloth.free();
  await assert.rejects(cloth.untangle(), (err) => err.code === 'freed');
});
