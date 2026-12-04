// meshforge preview page: wasm session + three.js view.
// Geometry updates only rewrite BufferGeometry attributes in place (or swap
// an attribute when its size changes); the scene graph is never rebuilt.
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import init, { Session } from './pkg/meshforge_wasm.js';
import { EXAMPLES, abbreviate, affectedObjects, faceColors, label, parseInput } from './core.js';

const $ = (id) => document.getElementById(id);

await init();
const session = new Session();

// ----- three.js scene -------------------------------------------------------

const view = $('view');
const renderer = new THREE.WebGLRenderer({ antialias: true });
renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
view.prepend(renderer.domElement);

const scene = new THREE.Scene();
scene.background = new THREE.Color(0x15171c);
const camera = new THREE.PerspectiveCamera(45, 1, 0.01, 1000);
camera.position.set(3, 2.5, 4);
const controls = new OrbitControls(camera, renderer.domElement);
controls.enableDamping = true;

// Lit from every side, so no face renders black from any angle (from below
// too): a small procedural room as the environment (PBR and metal materials
// reflect it), a hemisphere with a light neutral ground colour, a key light
// from above and a soft fill from below and behind. The key keeps faces
// distinct in shade (web/runtime/test/lighting-headless.mjs checks both).
const pmrem = new THREE.PMREMGenerator(renderer);
scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
scene.environmentIntensity = 0.3;
pmrem.dispose();
scene.add(new THREE.HemisphereLight(0xe6ebf5, 0x8c8a84, 0.6));
const sun = new THREE.DirectionalLight(0xffffff, 1.5);
sun.position.set(4, 8, 5);
scene.add(sun);
const fillLight = new THREE.DirectionalLight(0xdfe6f0, 0.4);
fillLight.position.set(-3, -5, -4);
scene.add(fillLight);
const grid = new THREE.GridHelper(20, 20, 0x3a3f4b, 0x262a33);
grid.position.y = -0.001;
scene.add(grid);
scene.add(new THREE.AxesHelper(0.5));

const surfaceMat = new THREE.MeshStandardMaterial({
  vertexColors: true, roughness: 0.75, metalness: 0.0, side: THREE.DoubleSide,
  polygonOffset: true, polygonOffsetFactor: 1, polygonOffsetUnits: 1,
});
const wireMat = new THREE.MeshBasicMaterial({
  color: 0x0b0c10, wireframe: true, transparent: true, opacity: 0.45,
});
// The cage (base mesh) of an object with modifiers: translucent faces that
// carry the selection colours, plus a wireframe. Picking hits the cage.
const cageMat = new THREE.MeshBasicMaterial({
  vertexColors: true, transparent: true, opacity: 0.22, depthWrite: false, side: THREE.DoubleSide,
});
const cageWireMat = new THREE.MeshBasicMaterial({
  color: 0xffb36b, wireframe: true, transparent: true, opacity: 0.7, depthTest: false,
});
const pointMat = new THREE.PointsMaterial({
  color: 0xff8a1f, size: 7, sizeAttenuation: false, depthTest: false,
});

function resize() {
  const w = view.clientWidth, h = view.clientHeight;
  renderer.setSize(w, h, false);
  camera.aspect = w / Math.max(h, 1);
  camera.updateProjectionMatrix();
}
new ResizeObserver(resize).observe(view);
resize();
renderer.setAnimationLoop(() => {
  controls.update();
  renderer.render(scene, camera);
});

// ----- objects --------------------------------------------------------------

/** name -> { mesh, wire, points, triFaces, cage, cageWire, cageTri, mods } */
const objects = new Map();

/** Writes `array` into attribute `name`, in place when the size matches. */
function setAttr(geom, name, array, itemSize) {
  const a = geom.getAttribute(name);
  if (a && a.array === array) {
    a.needsUpdate = true;
  } else if (a && a.array.length === array.length) {
    a.array.set(array);
    a.needsUpdate = true;
  } else {
    geom.setAttribute(name, new THREE.BufferAttribute(array, itemSize));
  }
}

function ensureObject(name) {
  let o = objects.get(name);
  if (o) return o;
  const geom = new THREE.BufferGeometry();
  const mesh = new THREE.Mesh(geom, surfaceMat);
  mesh.name = name;
  const wire = new THREE.Mesh(geom, wireMat);
  wire.visible = $('wire').checked;
  wire.raycast = () => {};
  const points = new THREE.Points(new THREE.BufferGeometry(), pointMat);
  points.visible = false;
  points.renderOrder = 10;
  points.raycast = () => {};
  const cageGeom = new THREE.BufferGeometry();
  const cage = new THREE.Mesh(cageGeom, cageMat);
  cage.name = name;
  cage.visible = false;
  cage.renderOrder = 5;
  const cageWire = new THREE.Mesh(cageGeom, cageWireMat);
  cageWire.visible = false;
  cageWire.renderOrder = 6;
  cageWire.raycast = () => {};
  scene.add(mesh, wire, points, cage, cageWire);
  o = { mesh, wire, points, triFaces: new Uint32Array(0), cage, cageWire, cageTri: new Uint32Array(0), mods: 0 };
  objects.set(name, o);
  return o;
}

function removeObject(name) {
  const o = objects.get(name);
  if (!o) return;
  scene.remove(o.mesh, o.wire, o.points, o.cage, o.cageWire);
  o.mesh.geometry.dispose();
  o.points.geometry.dispose();
  o.cage.geometry.dispose();
  objects.delete(name);
}

/** Writes flat buffers into `g`; returns the triangle -> face ids. */
function fill(g, b) {
  const pos = b.positions();
  const nrm = b.normals();
  const uv = b.uvs();
  const tri = b.tri_faces();
  b.free();
  const old = g.getAttribute('position');
  if (old && old.array.length !== pos.length) g.dispose(); // GPU buffers re-created at the new size
  // Flat buffers index 0..n in order, so the geometry is drawn non-indexed.
  setAttr(g, 'position', pos, 3);
  setAttr(g, 'normal', nrm, 3);
  if (uv) setAttr(g, 'uv', uv, 2);
  else if (g.getAttribute('uv')) g.deleteAttribute('uv');
  g.computeBoundingSphere();
  return tri;
}

/** Re-reads object geometry from wasm (flat buffers, no JSON): the
 * evaluated mesh, plus the cage when the object has modifiers. */
function redraw(name) {
  const b = session.mesh_buffers(name, true);
  if (!b) {
    removeObject(name);
    return;
  }
  const o = ensureObject(name);
  o.triFaces = fill(o.mesh.geometry, b);
  o.mods = session.modifier_count(name);
  if (o.mods > 0) {
    o.cageTri = fill(o.cage.geometry, session.cage_buffers(name, true));
  } else {
    o.cageTri = o.triFaces;
  }
  showCage(o);
  recolor(name);
}

function showCage(o) {
  const on = o.mods > 0 && $('cage').checked;
  o.cage.visible = on;
  o.cageWire.visible = on;
}

/** Paints the selected faces / shows the selected vertices. */
function recolor(name) {
  const o = objects.get(name);
  if (!o) return;
  const domain = session.selection_domain(name);
  const ids = session.selection(name);
  const faces = domain === 'faces' ? ids : [];
  const g = o.mesh.geometry;
  // Selection ids name cage faces: with modifiers they are painted on the
  // cage and the evaluated surface stays neutral.
  setAttr(g, 'color', faceColors(o.triFaces, o.mods > 0 ? [] : faces, g.getAttribute('color')?.array), 3);
  if (o.mods > 0) {
    const cg = o.cage.geometry;
    setAttr(cg, 'color', faceColors(o.cageTri, faces, cg.getAttribute('color')?.array), 3);
  }
  if (domain === 'vertices' && ids.length) {
    const p = session.selected_vertex_positions(name);
    const pg = o.points.geometry;
    const old = pg.getAttribute('position');
    if (old && old.array.length !== p.length) pg.dispose();
    setAttr(pg, 'position', p, 3);
    pg.computeBoundingSphere();
    o.points.visible = true;
  } else {
    o.points.visible = false;
  }
}

function frameAll() {
  const box = new THREE.Box3();
  for (const o of objects.values()) box.expandByObject(o.mesh);
  if (box.isEmpty()) return;
  const c = box.getCenter(new THREE.Vector3());
  const r = box.getSize(new THREE.Vector3()).length() * 0.5 || 1;
  const dir = camera.position.clone().sub(controls.target).normalize();
  controls.target.copy(c);
  camera.position.copy(c).addScaledVector(dir, r / Math.sin((camera.fov * Math.PI) / 360) * 1.8);
  camera.near = r / 100;
  camera.far = r * 100;
  camera.updateProjectionMatrix();
}

// ----- commands -------------------------------------------------------------

const timing = $('timing');
const resultEl = $('result');
const historyEl = $('history');
let last = null;

function setHistoryButtons(reply) {
  const results = reply.results ?? (reply.result ? [reply.result] : []);
  const h = results.length ? results[results.length - 1].history : null;
  if (!h) return;
  $('undo').disabled = h.undo === 0;
  $('redo').disabled = h.redo === 0;
  $('status').textContent = `undo ${h.undo} / redo ${h.redo}`;
}

function logHistory(cmd, reply, ms) {
  const li = document.createElement('li');
  const st = document.createElement('span');
  st.className = reply.ok ? 'ok' : 'err';
  st.textContent = reply.ok ? 'ok ' : 'err';
  const lb = document.createElement('span');
  lb.textContent = label(cmd);
  if (!reply.ok) lb.title = reply.error?.message ?? '';
  const t = document.createElement('span');
  t.className = 'ms';
  t.textContent = `${ms.toFixed(2)} ms`;
  li.append(st, lb, t);
  li.onclick = () => { $('cmd').value = JSON.stringify(cmd, null, 1); };
  historyEl.prepend(li);
}

/** Runs a command object (or array) and updates the view. */
function run(cmd) {
  const text = typeof cmd === 'string' ? cmd : JSON.stringify(cmd);
  const t0 = performance.now();
  const out = session.apply_json(text);
  const t1 = performance.now();
  const reply = JSON.parse(out);
  const before = objects.size;
  const { redraw: re, recolor: rc, remove } = affectedObjects(reply);
  for (const n of remove) removeObject(n);
  for (const n of re) redraw(n);
  for (const n of rc) if (!re.includes(n)) recolor(n);
  const t2 = performance.now();
  last = { apply: t1 - t0, buffers: t2 - t1, total: t2 - t0, reply };
  timing.textContent =
    `${label(typeof cmd === 'string' ? JSON.parse(cmd) : cmd)}\n` +
    `wasm apply ${last.apply.toFixed(2)} ms | buffers ${last.buffers.toFixed(2)} ms | total ${last.total.toFixed(2)} ms`;
  resultEl.textContent = abbreviate(reply);
  resultEl.classList.toggle('err', !reply.ok);
  setHistoryButtons(reply);
  logHistory(typeof cmd === 'string' ? JSON.parse(cmd) : cmd, reply, last.total);
  if (before === 0 && objects.size > 0) frameAll();
  return reply;
}

function runBox() {
  const p = parseInput($('cmd').value);
  if (!p.ok) {
    resultEl.textContent = p.error;
    resultEl.classList.add('err');
    return;
  }
  run(p.value);
}

$('run').onclick = runBox;
$('cmd').addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
    e.preventDefault();
    runBox();
  }
});
$('undo').onclick = () => run({ op: 'undo' });
$('redo').onclick = () => run({ op: 'redo' });
$('frame').onclick = frameAll;
$('wire').onchange = (e) => {
  for (const o of objects.values()) o.wire.visible = e.target.checked;
};
$('cage').onchange = () => {
  for (const o of objects.values()) showCage(o);
};
const ex = $('examples');
EXAMPLES.forEach(([name], i) => ex.add(new Option(name, String(i))));
ex.onchange = () => {
  if (ex.value === '') return;
  $('cmd').value = JSON.stringify(EXAMPLES[Number(ex.value)][1], null, 1);
  ex.value = '';
  $('cmd').focus();
};

// Click a face to select it (shift adds); a drag orbits instead.
const ray = new THREE.Raycaster();
let down = null;
renderer.domElement.addEventListener('pointerdown', (e) => { down = [e.clientX, e.clientY]; });
renderer.domElement.addEventListener('pointerup', (e) => {
  if (!down || Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 4) return;
  const r = renderer.domElement.getBoundingClientRect();
  ray.setFromCamera(
    new THREE.Vector2(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1),
    camera,
  );
  // Pick the cage of modified objects (selection ids are cage face ids).
  const targets = [...objects.values()].map((o) => (o.mods > 0 ? o.cage : o.mesh));
  const hit = ray.intersectObjects(targets, false)[0];
  if (!hit) return;
  const o = objects.get(hit.object.name);
  const face = (o.mods > 0 ? o.cageTri : o.triFaces)[hit.faceIndex];
  run({ op: 'select', object: hit.object.name, select: { faces: [face] }, mode: e.shiftKey ? 'add' : 'replace' });
});

// Start with a cube so the examples have something to act on.
run({ op: 'create_primitive', kind: 'cube', name: 'box' });
$('cmd').value = JSON.stringify(EXAMPLES[1][1], null, 1);

// Hook for headless tests and for driving the page from the console.
window.__meshforge = { session, run, objects, scene, camera, get last() { return last; }, ready: true };
