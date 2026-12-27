// Loads the built wasm (run scripts/build-wasm.sh first) and drives a short
// session through the same API the preview page uses.
// Run: node --test web/test/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { initSync, Session } from '../pkg/meshforge_wasm.js';
import { EXAMPLES } from '../core.js';

const wasm = readFileSync(new URL('../pkg/meshforge_wasm_bg.wasm', import.meta.url));
initSync({ module: wasm });

const run = (s, cmd) => JSON.parse(s.apply_json(JSON.stringify(cmd)));

test('short session through the wasm build', () => {
  const s = new Session();
  let r = run(s, { op: 'create_primitive', kind: 'cube', name: 'box' });
  assert.equal(r.ok, true);
  assert.deepEqual(r.result.counts, { vertices: 8, edges: 12, faces: 6 });

  r = run(s, { op: 'select', object: 'box', select: { faces_facing: [0, 1, 0] } });
  assert.deepEqual(r.result.selection.ids, [3]);
  assert.deepEqual(Array.from(s.selection('box')), [3]);
  assert.equal(s.selection_domain('box'), 'faces');

  r = run(s, { op: 'transform', object: 'box', translate: [0, 1, 0] });
  assert.equal(r.result.moved_vertices, 4);

  const b = s.mesh_buffers('box', true);
  assert.equal(b.triangle_count(), 12);
  const pos = b.positions();
  const nrm = b.normals();
  const idx = b.indices();
  const triFaces = b.tri_faces();
  const uvs = b.uvs();
  assert.ok(pos instanceof Float32Array && nrm instanceof Float32Array);
  assert.ok(idx instanceof Uint32Array && triFaces instanceof Uint32Array);
  assert.equal(pos.length, 36 * 3);
  assert.equal(uvs.length, 36 * 2);
  assert.equal(Math.max(...pos.filter((_, i) => i % 3 === 1)), 1.5);
  b.free();

  r = run(s, { op: 'export_glb' });
  assert.ok(r.result.glb_bytes > 100);
  r = run(s, { op: 'import_gltf', data: r.result.glb_base64, name: 'copy' });
  assert.deepEqual(r.result.created_objects, ['copy']);

  r = run(s, { op: 'undo' });
  assert.deepEqual(r.result.deleted_objects, ['copy']);
  // Stubbed until the edit ops land; once wired it must succeed.
  r = run(s, { op: 'extrude', object: 'box', distance: 0.2 });
  if (!r.ok) assert.equal(r.error.code, 'not_implemented', r.error.message);
  else run(s, { op: 'undo' });

  r = run(s, { op: 'select', object: 'box', select: { faces: [12] } });
  assert.equal(r.error.code, 'face_not_found');
  assert.equal(r.error.message, "face 12 does not exist; mesh 'box' has 6 faces (ids 0..5)");
  assert.deepEqual(Array.from(s.object_names()), ['box']);
  assert.equal(s.mesh_buffers('nope', true), undefined);
  s.free();
});

test('modifier stack: evaluated buffers and cage buffers', () => {
  const s = new Session();
  run(s, { op: 'create_primitive', kind: 'cube', name: 'box' });
  assert.equal(s.modifier_count('box'), 0);
  let r = run(s, { op: 'add_modifier', object: 'box', modifier: { type: 'bevel', width: 0.05, segments: 3, angle_deg: 30 } });
  assert.equal(r.ok, true, JSON.stringify(r.error));
  assert.equal(r.result.modifiers.evaluated.faces, 98);
  r = run(s, { op: 'add_modifier', object: 'box', modifier: { type: 'array', count: 3, axis: 'y', center: [0, 0, -3] } });
  assert.equal(r.result.modifiers.evaluated.faces, 294);
  assert.equal(s.modifier_count('box'), 2);
  const ev = s.mesh_buffers('box', true);
  const cage = s.cage_buffers('box', true);
  assert.equal(cage.triangle_count(), 12);
  assert.ok(ev.triangle_count() > 3 * 12 * 8);
  ev.free();
  cage.free();
  r = run(s, { op: 'set_modifier', object: 'box', index: 1, enabled: false });
  assert.equal(s.modifier_count('box'), 1);
  r = run(s, { op: 'undo' });
  assert.equal(s.modifier_count('box'), 2);
  r = run(s, { op: 'bevel', object: 'box', select: { sharper_than_deg: 30 }, width: 0 });
  assert.match(r.result.warnings[0], /width is 0/);
  s.free();
});

test('every example in the page dropdown runs', () => {
  const s = new Session();
  for (const [name, cmd] of EXAMPLES) {
    const r = JSON.parse(s.apply_json(JSON.stringify(cmd)));
    const code = r.error?.code;
    assert.ok(r.ok || code === 'not_implemented', `${name}: ${JSON.stringify(r.error)}`);
  }
  s.free();
});

// Lindii's acceptance batch: the same JSON must run in the game (wasm) as in
// the shell (CLI), with the same bytes (seeded noise is platform-independent).
test('tree batch, face budget and warnings through wasm', () => {
  const s = new Session();
  const tree = [
    { op: 'create_primitive', kind: 'cylinder', name: 'trunk', radius: 0.12, height: 1, segments: 8 },
    { op: 'create_primitive', kind: 'cone', name: 'leaves', radius: 0.6, height: 1.4, segments: 8, center: [0, 1.4, 0] },
    { op: 'displace', object: 'leaves', noise: { seed: 7, amplitude: 0.08 } },
    { op: 'set_material', object: 'trunk', color: [0.45, 0.3, 0.15] },
    { op: 'set_material', object: 'leaves', color: [0.2, 0.55, 0.2] },
    { op: 'join', objects: ['trunk', 'leaves'], name: 'tree' },
    { op: 'export_glb', objects: ['tree'], normals: 'flat', path: 'out/tree.glb' },
  ];
  const r = run(s, tree);
  assert.equal(r.ok, true, JSON.stringify(r.error));
  const ex = r.results[6];
  assert.equal(ex.path, 'out/tree.glb');
  assert.equal(ex.stats.tris, 42);
  assert.ok(ex.glb_bytes > 500);

  const e = run(s, { op: 'create_primitive', kind: 'uv_sphere', segments: 4096, rings: 4096 });
  assert.equal(e.ok, false);
  assert.equal(e.error.code, 'budget_exceeded');
  assert.equal(e.error.estimated_faces, 16777216);

  run(s, { op: 'create_primitive', kind: 'cube', name: 'box' });
  run(s, { op: 'select', object: 'box', select: { all: true } });
  const w = run(s, { op: 'extrude', object: 'box', distance: 0.2 });
  assert.match(w.result.warnings[0], /whole closed surface/);
});

test('brief replies through the wasm build', () => {
  const s = new Session();
  const r = run(s, [
    { op: 'create_primitive', kind: 'cube', name: 'seat', reply: 'brief' },
    { op: 'bevel', object: 'seat', width: 0.02, select: { all: true }, reply: 'brief' },
    { op: 'select', object: 'seat', select: { faces_facing: [0, 1, 0] }, reply: 'brief' },
  ]);
  assert.equal(r.ok, true);
  // Lines that only echo the request are left out (the cube); `applied`
  // counts every command. A bevel line stays: it says how many edges it took.
  assert.equal(r.applied, 3);
  assert.equal(r.results.length, 2);
  assert.equal(r.results[0].op, 'bevel');
  assert.equal(r.results[0].edges, 12);
  assert.equal(r.results[0].index, 1);
  assert.deepEqual(r.results[1], { op: 'select', object: 'seat', ok: true, selected: { faces: 1 }, index: 2 });
  assert.equal(r.undo, undefined);
  assert.equal(r.objects.length, 1);
  assert.equal(r.objects[0].name, 'seat');
  assert.equal(r.objects[0].shells, 1);
  assert.equal(r.objects[0].boundary_loops, 0);
  // Errors stay full.
  const e = run(s, { op: 'extrude', object: 'nope', distance: 1, reply: 'brief' });
  assert.equal(e.ok, false);
  assert.equal(e.error.code, 'unknown_object');
  assert.deepEqual(e.error.available, ['seat']);
});

test('checkpoints through the wasm build', () => {
  const s = new Session();
  run(s, { op: 'create_primitive', kind: 'cube', name: 'box' });
  let r = run(s, { op: 'checkpoint', name: 'cp' });
  assert.equal(r.result.checkpoints.list[0].name, 'cp');
  run(s, { op: 'subdivide', object: 'box', levels: 2 });
  r = run(s, { op: 'restore', name: 'cp' });
  assert.deepEqual(r.result.changed_objects, ['box']);
  assert.equal(run(s, { op: 'query', object: 'box', include: ['counts'] }).result.query.counts.faces, 6);
  r = run(s, { op: 'undo' });
  assert.deepEqual(r.result.reverted, ['restore cp']);
  r = run(s, { op: 'restore', name: 'nope' });
  assert.equal(r.error.code, 'unknown_checkpoint');
  assert.deepEqual(r.error.available, ['cp']);
});

test('patterns through the wasm build: grid and upright radial arrays', () => {
  const s = new Session();
  run(s, { op: 'create_primitive', kind: 'cube', name: 'tile', size: 0.9 });
  let r = run(s, { op: 'array', object: 'tile', count: 4, offset: [1, 0, 0], count2: 3, offset2: [0, 0, 1] });
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.result.counts.faces, 72);
  run(s, { op: 'create_primitive', kind: 'cylinder', name: 'leg', radius: 0.04, height: 0.6, segments: 8, center: [0.25, 0, 0] });
  r = run(s, { op: 'array', object: 'leg', count: 4, axis: 'y', rotate_copies: false });
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.result.counts.faces, 40);
});

test('STL export and import through the wasm build', () => {
  const s = new Session();
  run(s, { op: 'create_primitive', kind: 'cube', name: 'box' });
  let r = run(s, { op: 'export_stl' });
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.result.stl_bytes, 84 + 50 * 12);
  r = run(s, { op: 'import_stl', data: r.result.stl_base64, name: 'back' });
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.result.import.watertight, true);
  assert.equal(r.result.counts.vertices, 8);
});

test('scene tree, scatter and GLB / PLY round trips through the wasm build', () => {
  const s = new Session();
  const ok = (sess, cmd) => {
    const r = run(sess, cmd);
    assert.equal(r.ok, true, JSON.stringify(r));
    return r.result;
  };
  ok(s, { op: 'create_primitive', kind: 'grid', name: 'ground', nx: 4, ny: 4, size_x: 4, size_y: 4 });
  ok(s, { op: 'create_primitive', kind: 'cube', name: 'rock', size: 0.1 });
  ok(s, { op: 'add_empty', name: 'root' });
  ok(s, { op: 'parent', objects: 'ground', to: 'root' });
  ok(s, { op: 'scatter', objects: 'rock', on: 'ground', name: 'rocks', count: 50, seed: 1 });
  const glb = ok(s, { op: 'export_glb' }).glb_base64;
  const t = new Session();
  ok(t, { op: 'import_gltf', data: glb });
  assert.equal(ok(t, { op: 'export_stl', objects: ['rocks'] }).stats.tris, 600);
  const ply = ok(s, { op: 'export_ply', objects: ['rock'] }).file_base64;
  assert.equal(ok(t, { op: 'import_ply', data: ply, name: 'back' }).counts.faces, 6);
  // A set over the budget is refused, not built.
  assert.ok(s.mesh_buffers('rocks', true));
  ok(s, { op: 'set_limits', max_total_faces: 100 });
  assert.throws(() => s.mesh_buffers('rocks', true), /budget|faces/);
  assert.throws(() => s.render_data('rocks', 'object', 30, false), /budget|faces/);
  assert.ok(s.mesh_buffers('rock', true));
});

test('helix and thread through the wasm build', () => {
  const s = new Session();
  let r = run(s, { op: 'helix', name: 'spring', radius: 0.3, pitch: 0.15, turns: 2, tube_radius: 0.03 });
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.result.counts.faces, 2 * 32 * 8 + 2);
  r = run(s, { op: 'helix', turns: 1, segments_per_turn: 8, output: 'path' });
  assert.equal(r.result.points.length, 9);
  r = run(s, { op: 'thread', name: 'bolt', radius: 0.1, length: 0.6, pitch: 0.05 });
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.result.counts.faces, 12 * 12 * 32 + 2);
});
// sweep / pipe: the same vertex positions as native (libm trigonometry), see
// `sweep_positions_hash_is_pinned` in crates/meshforge/src/command/tests_sweep.rs.
test('sweep and pipe through wasm, native-identical positions', () => {
  const s = new Session();
  const r = run(s, SWEEP_HASH_BATCH);
  assert.equal(r.ok, true, JSON.stringify(r.error));
  assert.deepEqual(r.results[0].face_groups, { side: [0, 64], cap_start: [64, 1], cap_end: [65, 1] });
  let h = 0xcbf29ce484222325n;
  for (const name of ['rail', 'hoop', 'kink']) {
    run(s, { op: 'select', object: name, select: { all: true, domain: 'vertices' } });
    const p = new Float32Array(s.selected_vertex_positions(name));
    for (const b of new Uint8Array(p.buffer)) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  }
  assert.equal(h.toString(16), SWEEP_POS_FNV);
  const e = run(s, { op: 'tube', path: [[0, 0, 0], [1, 0, 0], [0, 0, 0.001]], radius: 0.1 });
  assert.equal(e.error.code, 'invalid_argument');
  assert.equal(e.error.field, 'path');
  s.free();
});

const SWEEP_HASH_BATCH = [
  { op: 'sweep', name: 'rail', profile: [[-0.03, -0.02], [0.03, -0.02], [0.03, 0.02], [-0.03, 0.02]], path: [[0, 1, 0], [1, 1, 0], [1, 1, 1]], smooth: 8, twist_deg: 45 },
  { op: 'tube', name: 'hoop', path: [[1, 0, 0], [0, 0.3, 1], [-1, 0, 0], [0, -0.2, -1]], closed: true, smooth: 8, radius: 0.05, inner_radius: 0.04, segments: 12 },
  { op: 'pipe', name: 'kink', path: [[0, 0, 0], [0.2, 0, 0], [0.2, 0, 0.2], [0, 0, 0.2]], radius: 0.5 },
];
const SWEEP_POS_FNV = 'ef7dc0109257d3c0';

// garment cap: the same vertex positions as native, see
// `cap_positions_hash_is_pinned` in crates/meshforge/src/command/tests_garment.rs.
test('garment caps (structured and soft) through wasm, native-identical positions', () => {
  const s = new Session();
  let h = 0xcbf29ce484222325n;
  for (const [name, structured] of [['cap', true], ['soft', false]]) {
    const r = run(s, { op: 'garment', kind: 'cap', name, target_vertices: 800, structured });
    assert.equal(r.ok, true, JSON.stringify(r.error));
    run(s, { op: 'select', object: name, select: { all: true, domain: 'vertices' } });
    const p = new Float32Array(s.selected_vertex_positions(name));
    for (const b of new Uint8Array(p.buffer)) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  }
  assert.equal(h.toString(16), CAP_POS_FNV);
  s.free();
});
// Re-pinned when the cap came to settle at its pattern's rest (Cap::cloth_rest).
const CAP_POS_FNV = '3dcf32f7a5e828db';

// shrinkwrap / snap_to_surface / check_poke_through: the same vertex
// positions as native, see `fit_positions_hash_is_pinned` in
// crates/meshforge/src/command/tests_fit.rs.
test('fit ops through wasm, native-identical positions', () => {
  const s = new Session();
  const r = run(s, FIT_HASH_BATCH);
  assert.equal(r.ok, true, JSON.stringify(r.error));
  assert.equal(r.results[2].fit.flipped, 0);
  assert.equal(r.results[4].snap.target, 'rod');
  let h = 0xcbf29ce484222325n;
  for (const name of ['wrap', 'stud']) {
    run(s, { op: 'select', object: name, select: { all: true, domain: 'vertices' } });
    const p = new Float32Array(s.selected_vertex_positions(name));
    for (const b of new Uint8Array(p.buffer)) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  }
  console.log(`FIT_POS_FNV ${h.toString(16)}`);
  assert.equal(h.toString(16), FIT_POS_FNV);
  const c = run(s, { op: 'check_poke_through', object: 'wrap', against: 'rod', clearance: 0.015 });
  assert.equal(c.ok, true, JSON.stringify(c.error));
  assert.equal(c.result.poke_through.clean, true, JSON.stringify(c.result.poke_through));
  const e = run(s, { op: 'shrinkwrap', object: 'wrap', target: 'wrap' });
  assert.equal(e.error.code, 'invalid_argument');
  assert.equal(e.error.field, 'target');
  s.free();
});

const FIT_HASH_BATCH = [
  { op: 'pipe', name: 'rod', path: [[0, -1, 0], [0, 1, 0]], radius: 0.5, segments: 48 },
  { op: 'pipe', name: 'wrap', path: [[0, -0.6, 0], [0, -0.3, 0], [0, 0, 0], [0, 0.3, 0], [0, 0.6, 0]], radius: 0.8, segments: 20, caps: false },
  { op: 'shrinkwrap', object: 'wrap', target: 'rod', offset: 0.02, smooth: 2 },
  { op: 'create_primitive', kind: 'cube', name: 'stud', size: 0.1, center: [0.9, 0.3, 0.4] },
  { op: 'snap_to_surface', object: 'stud', target: 'rod', align_normal: true },
];
const FIT_POS_FNV = '4e9523856822b92a';

// place / align / check_contacts: the same vertex positions as native, see
// `place_positions_hash_is_pinned` in crates/meshforge/src/command/tests_place.rs
// (HASH_TERRAIN_OBJ there is this text).
const HASH_TERRAIN_OBJ = 'v -2 0.1 -2\nv 0 0.4 -2\nv 2 0.2 -2\nv -2 0.3 0\nv 0 0.9 0\nv 2 0.5 0\nv -2 0 2\nv 0 0.6 2\nv 2 0.35 2\nf 1 5 2\nf 1 4 5\nf 2 6 3\nf 2 5 6\nf 4 8 5\nf 4 7 8\nf 5 9 6\nf 5 8 9\n';
const PLACE_HASH_BATCH = [
  { op: 'import_obj', name: 'terrain', data: Buffer.from(HASH_TERRAIN_OBJ).toString('base64') },
  { op: 'create_primitive', kind: 'cube', name: 'house', size: [1.2, 0.8, 1], center: [0.3, 3, -0.4] },
  { op: 'place', object: 'house', on: 'terrain', sink: 0.03 },
  { op: 'create_primitive', kind: 'cube', name: 'rock', size: 0.3, center: [0, 3, 0] },
  { op: 'place', object: 'rock', on: 'terrain', at: [-1.1, 0.9], align_normal: true, contact: 'first' },
  { op: 'create_primitive', kind: 'cube', name: 'lid', size: [1.3, 0.1, 1.1], center: [2, 2, 2] },
  { op: 'align', object: 'lid', to: 'house', axis: 'y', mode: 'min', target_mode: 'max' },
  { op: 'align', object: 'lid', to: 'house', axis: 'x' },
  { op: 'align', object: 'lid', to: 'house', axis: 'z' },
  { op: 'check_contacts', ground: 'terrain', require: { floating: 0 } },
];
const PLACE_POS_FNV = '52d7436a09536c12';

test('place ops through wasm, native-identical positions', () => {
  const s = new Session();
  const r = run(s, PLACE_HASH_BATCH);
  assert.equal(r.ok, true, JSON.stringify(r.error));
  assert.ok(Math.abs(r.results[2].placement.sink - 0.03) < 1e-7);
  let h = 0xcbf29ce484222325n;
  for (const name of ['house', 'rock', 'lid']) {
    run(s, { op: 'select', object: name, select: { all: true, domain: 'vertices' } });
    const p = new Float32Array(s.selected_vertex_positions(name));
    for (const b of new Uint8Array(p.buffer)) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  }
  console.log(`PLACE_POS_FNV ${h.toString(16)}`);
  assert.equal(h.toString(16), PLACE_POS_FNV);
  // The lint fails through wasm too, with a fix.
  run(s, { op: 'transform', object: 'lid', target: 'object', translate: [0, 0.05, 0] });
  const e = run(s, { op: 'check_contacts', ground: 'terrain', require: { floating: 0 } });
  assert.equal(e.ok, false);
  assert.equal(e.error.code, 'check_failed');
  assert.ok(e.error.failures.some((f) => f.object === 'lid' && f.fix), JSON.stringify(e.error));
  s.free();
});

// Pinned in tests_rig.rs too (native); measured equal on both.
const RIG_SKIN_FNV = 'edd6b30291452950';

// Rigging through wasm: the same batch as `rig_skin_hash_is_stable` in
// crates/meshforge/src/command/tests_rig.rs. The gate passes the native
// hash in RIG_SKIN_FNV, so native and wasm must write the same skin data
// (inverse binds, positions, joints, weights, indices; normals left out).
test('rigging ops through wasm: auto_weights, transfer_weights, native-identical skin', () => {
  const s = new Session();
  const obj = readFileSync(new URL('../../testdata/synth/arm.obj', import.meta.url));
  const joints = [
    { name: 'upper', head: [0, 0, 0] },
    { name: 'lower', parent: 'upper', head: [0, 1, 0], tail: [0, 2, 0] },
  ];
  const r = run(s, [
    { op: 'import_obj', name: 'arm', data: obj.toString('base64') },
    { op: 'duplicate', object: 'arm', name: 'sleeve', scale: [1.1, 1, 1.1], pivot: [0, 1, 0] },
    { op: 'auto_weights', objects: ['arm'], skeleton: 'arm_rig', joints },
    { op: 'transfer_weights', object: 'sleeve', from: 'arm' },
    { op: 'export_glb' },
  ]);
  assert.equal(r.ok, true, JSON.stringify(r.error));
  const aw = r.results[2];
  assert.deepEqual(aw.skeleton, { name: 'arm_rig', joints: 3, tips: ['lower_end'] });
  assert.equal(aw.skin.unweighted, 0);
  assert.equal(aw.skin.weighted, aw.skin.vertices);
  assert.equal(aw.skin.joints_used, 2);
  assert.equal(r.results[3].skin.unweighted, 0);
  assert.equal(r.results[3].skin.skeleton, 'arm_rig');
  const glb = Buffer.from(r.results[4].glb_base64, 'base64');
  if (process.env.RIG_GLB_OUT) writeFileSync(process.env.RIG_GLB_OUT, glb);
  const jl = glb.readUInt32LE(12);
  const doc = JSON.parse(glb.subarray(20, 20 + jl));
  const bin = glb.subarray(20 + jl + 8);
  const view = (i) => { const bv = doc.bufferViews[doc.accessors[i].bufferView]; const o = bv.byteOffset ?? 0; return bin.subarray(o, o + bv.byteLength); };
  const parts = [...(doc.skins ?? []).map((sk) => view(sk.inverseBindMatrices))];
  for (const m of doc.meshes) for (const p of m.primitives) {
    for (const k of ['POSITION', 'JOINTS_0', 'WEIGHTS_0']) parts.push(view(p.attributes[k]));
    parts.push(view(p.indices));
  }
  let h = 0xcbf29ce484222325n;
  for (const part of parts) for (const b of part) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  const hex = h.toString(16).padStart(16, '0');
  console.log(`RIG_SKIN_FNV ${hex}`);
  if (process.env.RIG_SKIN_FNV) assert.equal(hex, process.env.RIG_SKIN_FNV.trim());
  assert.equal(hex, RIG_SKIN_FNV);
  // Brief replies keep the counts and drop the detail; errors carry a hint.
  const b = run(s, { op: 'auto_weights', objects: ['sleeve'], skeleton: 'nope', reply: 'brief' });
  assert.equal(b.ok, false);
  assert.equal(b.error.field, 'skeleton');
  assert.match(b.error.hint, /create_skeleton/);
  const ok = run(s, { op: 'auto_weights', objects: ['sleeve'], skeleton: 'arm_rig', reply: 'brief' });
  assert.equal(ok.ok, true, JSON.stringify(ok.error));
  assert.equal(ok.result.skin.detail, undefined);
  s.free();
});

// Pinned in crates/meshforge/src/command/tests_pose.rs (native) and in
// tests/determinism.rs ("pose/leg"); measured equal on both.
const POSE_POS_FNV = '15e3a6c22cdb4eb6';

// Posing through wasm: the batch of `pose_hash_batch` in tests_pose.rs.
// The posed positions (mesh_buffers, smooth: one per vertex slot) must
// hash as natively; reset gives the bind mesh back bit for bit.
test('pose through wasm: native-identical posed mesh, reset, errors', () => {
  const s = new Session();
  const obj = readFileSync(new URL('../../testdata/synth/arm.obj', import.meta.url));
  const joints = [
    { name: 'hip', head: [0, 0, 0] },
    { name: 'knee', parent: 'hip', head: [0, 1, 0], tail: [0, 2, 0] },
  ];
  let r = run(s, [
    { op: 'import_obj', name: 'leg', data: obj.toString('base64') },
    { op: 'auto_weights', objects: ['leg'], skeleton: 'rig', joints },
  ]);
  assert.equal(r.ok, true, JSON.stringify(r.error));
  const bind = s.mesh_buffers('leg', false).positions();
  r = run(s, { op: 'pose', object: 'leg', rotations: { knee: [60, 0, 0], hip: [-15, 10, 5] } });
  assert.equal(r.ok, true, JSON.stringify(r.error));
  assert.deepEqual(r.result.pose.rotations, { hip: [-15, 10, 5], knee: [60, 0, 0] });
  assert.ok(r.result.pose.max_offset > 0.5);
  const posed = s.mesh_buffers('leg', false).positions();
  assert.ok(posed.every(Number.isFinite));
  let h = 0xcbf29ce484222325n;
  for (const b of new Uint8Array(posed.buffer, posed.byteOffset, posed.byteLength)) { h ^= BigInt(b); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  const hex = h.toString(16).padStart(16, '0');
  console.log(`POSE_POS_FNV ${hex}`);
  assert.equal(hex, POSE_POS_FNV);
  // render_data shows the pose too.
  const rd = s.render_data('leg', 'smooth', 30, false);
  assert.ok(rd, 'render_data');
  // Errors: an unknown joint lists the joints; an unskinned object says to weight it.
  const e = run(s, { op: 'pose', object: 'leg', rotations: { kne: [1, 0, 0] } });
  assert.equal(e.ok, false);
  assert.equal(e.error.field, 'rotations');
  assert.match(e.error.hint, /joints are: hip, knee, knee_end/);
  run(s, { op: 'create_primitive', kind: 'cube', name: 'crate' });
  const e2 = run(s, { op: 'pose', object: 'crate', rotations: { knee: [1, 0, 0] } });
  assert.equal(e2.ok, false);
  assert.match(e2.error.hint, /auto_weights/);
  // The clip exports; reset restores the bind mesh exactly.
  const x = run(s, { op: 'export_glb', objects: ['leg'], pose_clip: true });
  assert.equal(x.ok, true, JSON.stringify(x.error));
  const glb = Buffer.from(x.result.glb_base64, 'base64');
  const doc = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)));
  assert.equal(doc.animations[0].name, 'pose');
  assert.equal(doc.animations[0].channels.length, 2);
  r = run(s, { op: 'pose', object: 'leg', reset: true });
  assert.equal(r.ok, true);
  assert.deepEqual(Array.from(s.mesh_buffers('leg', false).positions()), Array.from(bind));
  s.free();
});
