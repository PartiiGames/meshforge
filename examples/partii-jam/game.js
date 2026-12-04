// Block Builder: a tiny meshforge + three.js toy (template for Partii games).
// Click a face to extrude it, shift-click to bevel it, drill a hole with a
// boolean, paint, undo/redo, drag to turn. Every edit is a meshforge
// command; the result goes straight to three.js with meshData() + toThree()
// (no glb round trip). Partii's import map has three but no three/addons/
// (no OrbitControls), so a drag turns the block.
import * as THREE from 'three';
import meshforge from 'meshforge';

const $ = (id) => document.getElementById(id);
const status = (t) => ($('status').textContent = t);

// --- three.js scene ---------------------------------------------------------
const renderer = new THREE.WebGLRenderer({ antialias: true });
renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
renderer.setSize(innerWidth, innerHeight);
document.body.appendChild(renderer.domElement);
const scene = new THREE.Scene();
scene.background = new THREE.Color(0x1d2330);
const camera = new THREE.PerspectiveCamera(50, innerWidth / innerHeight, 0.1, 100);
camera.position.set(3.2, 2.6, 4.2);
camera.lookAt(0, 0, 0);
const pivot = new THREE.Group(); // holds the block; a drag turns it
scene.add(pivot);
// Light from every side (no face goes black, from below too): a hemisphere
// with a light ground colour, a sun, and a soft fill from below and behind.
// Partii's import map has no three/addons/, so no RoomEnvironment here; the
// preview page (web/app.js) adds one for metals.
scene.add(new THREE.HemisphereLight(0xe6ebf5, 0x8c8a84, 1.2));
const sun = new THREE.DirectionalLight(0xffffff, 2.0);
sun.position.set(3, 5, 2);
scene.add(sun);
const fill = new THREE.DirectionalLight(0xdfe6f0, 0.6);
fill.position.set(-3, -5, -4);
scene.add(fill);
const grid = new THREE.GridHelper(10, 20, 0x556080, 0x2c3448);
grid.position.y = -1;
scene.add(grid);
addEventListener('resize', () => {
  camera.aspect = innerWidth / innerHeight;
  camera.updateProjectionMatrix();
  renderer.setSize(innerWidth, innerHeight);
});
renderer.setAnimationLoop(() => renderer.render(scene, camera));

// --- meshforge --------------------------------------------------------------
// The whole session lives in a Worker, so heavy ops (boolean, bevel) never
// stall a frame. Every call is async; `await` works the same on the
// main-thread API (meshforge.session()), so this code would run there too.
const info = await meshforge.init(); // info.version: the release, e.g. "0.4.0"
const mf = await meshforge.worker();
const s = await mf.session({ maxFaces: 5000, maxTotalFaces: 20000 }); // phone budgets
let block = null; // the THREE.Mesh showing object "block"
let busy = false;

// Runs commands, reports errors, and redraws the block. An array of commands
// is one undo step, so each player action (the drill is three commands) is
// one Undo.
async function run(cmds) {
  if (busy) return null;
  busy = true;
  try {
    const r = await s.apply(cmds);
    if (!r.ok) status(`${r.error.code}: ${r.error.message}${r.error.hint ? ` (${r.error.hint})` : ''}`);
    await redraw();
    return r;
  } finally {
    busy = false;
  }
}

async function redraw() {
  if (!(await s.objects()).includes('block')) return;
  const data = await s.meshData('block', { normals: 'auto', angleDeg: 30 });
  block = meshforge.toThree(THREE, data, { mesh: block ?? undefined });
  if (!block.parent) pivot.add(block);
  // The picker shows the current paint, also after undo and redo.
  const paint = block.material.find((m) => m.name === 'paint');
  if (paint) $('color').value = `#${paint.color.getHexString()}`;
  const h = await s.history();
  $('undo').disabled = h.undo === 0;
  $('redo').disabled = h.redo === 0;
  status(`${data.triFaces.length} triangles`);
}

async function newBlock() {
  const gone = (await s.objects()).includes('block') ? [{ op: 'delete_object', object: 'block' }] : [];
  await run([
    ...gone,
    { op: 'create_primitive', kind: 'cube', name: 'block', size: 1.5 },
    { op: 'set_material', object: 'block', name: 'paint', color: paintColor() },
  ]);
}

// Colour picker values are sRGB; meshforge colours are linear (THREE.Color does the conversion).
function paintColor() {
  const c = new THREE.Color($('color').value);
  return [c.r, c.g, c.b];
}

// --- input: click a face, drag to turn ---------------------------------------
const ray = new THREE.Raycaster();
let down = null; // [x, y, rotation at pointerdown]
renderer.domElement.addEventListener('pointerdown', (e) => (down = [e.clientX, e.clientY, pivot.rotation.y]));
renderer.domElement.addEventListener('pointermove', (e) => {
  if (down && e.buttons) pivot.rotation.y = down[2] + (e.clientX - down[0]) * 0.01;
});
renderer.domElement.addEventListener('pointerup', (e) => {
  const d = down;
  down = null;
  if (!d || Math.hypot(e.clientX - d[0], e.clientY - d[1]) > 4) return; // a drag, not a click
  const p = new THREE.Vector2((e.clientX / innerWidth) * 2 - 1, -(e.clientY / innerHeight) * 2 + 1);
  ray.setFromCamera(p, camera);
  const hit = block && ray.intersectObject(block)[0];
  if (!hit) return;
  const face = block.userData.triFaces[hit.faceIndex]; // triangle -> meshforge face id
  if (e.shiftKey) run({ op: 'bevel', object: 'block', faces: [face], width: 0.08, segments: 2 });
  else run({ op: 'extrude', object: 'block', faces: [face], distance: 0.4 });
});

// One batch: one undo step. The drill has no material, so the hole's walls
// take the block's paint.
$('drill').onclick = () =>
  run([
    { op: 'create_primitive', kind: 'cylinder', name: 'drill', radius: 0.3, height: 20, segments: 32 },
    { op: 'boolean', object: 'block', with: 'drill', mode: 'difference' },
    { op: 'delete_object', object: 'drill' },
  ]);
$('color').oninput = () => run({ op: 'set_material', object: 'block', name: 'paint', color: paintColor() });
$('undo').onclick = () => run({ op: 'undo' });
$('redo').onclick = () => run({ op: 'redo' });
$('reset').onclick = newBlock;
addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === 'z') run({ op: e.shiftKey ? 'redo' : 'undo' });
});

await newBlock();
// For tests: state the page exposes.
window.__jam = {
  ready: true,
  version: info.version,
  run,
  busy: () => busy,
  triangles: () => block?.userData.triFaces.length ?? 0,
  color: () => (block?.material.find((m) => m.name === 'paint') ?? block?.material[0])?.color.getHexString(), // sRGB hex
  materials: () => [...new Set(block?.material.map((m) => m.name) ?? [])],
  rotation: () => pivot.rotation.y,
};
