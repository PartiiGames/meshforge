// The cloth demo (web/cloth.html): a T-shirt on a turning dress form,
// simulated by meshforge's streaming cloth (CPU wasm) and drawn by three.js.
//
// Query: ?build=cloth (default, web/pkg-cloth) | full (web/pkg) |
// threads (web/pkg-cloth-threads; needs a cross-origin isolated server),
// &threads=N, &verts=N, &preset=..., &substeps=N, &frames=N (run N frames
// then stop, for screenshots), &autoplay=0.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { createApi } from '../runtime/meshforge-core.js';
import { tshirt, dressForm, formMatrix, FORM_BASE } from './garment.js';

const q = new URLSearchParams(location.search);
const BUILDS = {
  cloth: ['../pkg-cloth/meshforge_cloth.js', '../pkg-cloth/meshforge_cloth_bg.wasm'],
  full: ['../pkg/meshforge_wasm.js', '../pkg/meshforge_wasm_bg.wasm'],
  threads: ['../pkg-cloth-threads/meshforge_cloth_threads.js', '../pkg-cloth-threads/meshforge_cloth_threads_bg.wasm'],
};
const build = BUILDS[q.get('build') ?? 'cloth'] ?? BUILDS.cloth;
const glue = await import(build[0]);
const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL(build[1], import.meta.url), moduleUrl: import.meta.url });
await mf.init();
let threads = 1;
if (glue.initThreadPool) {
  threads = Number(q.get('threads') ?? navigator.hardwareConcurrency ?? 4);
  await glue.initThreadPool(threads);
}

const $ = (id) => document.getElementById(id);
const view = $('view');
const stats = $('stats');
for (const [k, el] of [['preset', $('preset')], ['verts', $('verts')], ['substeps', $('substeps')]]) if (q.get(k)) el.value = q.get(k);

// Scene.
const renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
renderer.toneMapping = THREE.ACESFilmicToneMapping;
view.prepend(renderer.domElement);
const scene = new THREE.Scene();
scene.background = new THREE.Color(0x2a2d34);
const pmrem = new THREE.PMREMGenerator(renderer);
scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
const sun = new THREE.DirectionalLight(0xffffff, 1.2);
sun.position.set(1.5, 3, 2);
scene.add(sun);
const camera = new THREE.PerspectiveCamera(35, 1, 0.05, 50);
camera.position.set(0.9, 1.55, 2.0);
const controls = new OrbitControls(camera, renderer.domElement);
controls.target.set(0, FORM_BASE + 0.3, 0);
controls.update();
const floor = new THREE.Mesh(new THREE.CircleGeometry(1.5, 64), new THREE.MeshStandardMaterial({ color: 0x3a3e47, roughness: 0.95 }));
floor.rotation.x = -Math.PI / 2;
scene.add(floor);

// The dress form (collider and visual share its rest positions) on a stand.
const form = dressForm(48);
const formGroup = new THREE.Group();
formGroup.matrixAutoUpdate = false;
scene.add(formGroup);
{
  const g = new THREE.BufferGeometry();
  g.setAttribute('position', new THREE.BufferAttribute(form.positions, 3));
  g.setIndex(new THREE.BufferAttribute(form.indices, 1));
  g.computeVertexNormals();
  formGroup.add(new THREE.Mesh(g, new THREE.MeshStandardMaterial({ color: Number(q.get('formColor') ?? 0xd9cbb4), roughness: 0.8 })));
  const wood = new THREE.MeshStandardMaterial({ color: 0x5b4636, roughness: 0.6 });
  const pole = new THREE.Mesh(new THREE.CylinderGeometry(0.012, 0.012, FORM_BASE, 16), wood);
  pole.position.y = FORM_BASE / 2;
  formGroup.add(pole);
  const base = new THREE.Mesh(new THREE.CylinderGeometry(0.18, 0.2, 0.03, 48), wood);
  base.position.y = 0.015;
  scene.add(base);
}

const shirtMat = new THREE.MeshStandardMaterial({ color: 0x3f6fb5, roughness: 0.9, side: THREE.DoubleSide });
let shirtMesh = null;
let cloth = null;
let t = 0; // simulated seconds
let frameMs = [];
let playing = q.get('autoplay') !== '0';
let stopAt = q.get('frames') ? Number(q.get('frames')) : Infinity;
const FPS = 30;

async function reset() {
  cloth?.free();
  if (shirtMesh) {
    scene.remove(shirtMesh);
    shirtMesh.geometry.dispose();
  }
  const shirt = tshirt({ targetVerts: Number($('verts').value) });
  cloth = await mf.cloth({
    mesh: shirt,
    colliders: [form],
    pins: [{ vertices: shirt.pins, collider: 0 }],
    preset: $('preset').value,
    substeps: Number($('substeps').value),
    fps: FPS,
    backend: q.get('backend') ?? 'auto',
  });
  const g = new THREE.BufferGeometry();
  g.setAttribute('position', new THREE.BufferAttribute(new Float32Array(cloth.positions), 3).setUsage(THREE.DynamicDrawUsage));
  g.setAttribute('normal', new THREE.BufferAttribute(new Float32Array(cloth.normals), 3).setUsage(THREE.DynamicDrawUsage));
  g.setIndex(new THREE.BufferAttribute(cloth.indices, 1));
  shirtMesh = new THREE.Mesh(g, shirtMat);
  scene.add(shirtMesh);
  t = 0;
  frameMs = [];
  formGroup.matrix.identity();
  $('substepsOut').textContent = $('substeps').value;
  $('status').textContent = `${cloth.vertexCount} vertices, ${shirt.pins.length} pins on the form`;
}

/** One simulated frame: move the form, step, copy the views into the geometry. */
async function simFrame() {
  t += 1 / FPS;
  const m = $('moving').checked ? formMatrix(t) : formMatrix(0);
  cloth.setColliderTransform(0, m);
  const info = await cloth.step(1);
  frameMs.push(info.ms);
  if (frameMs.length > 60) frameMs.shift();
  formGroup.matrix.fromArray(m);
  formGroup.matrixWorldNeedsUpdate = true;
  const g = shirtMesh.geometry;
  g.attributes.position.array.set(cloth.positions);
  g.attributes.normal.array.set(cloth.normals);
  g.attributes.position.needsUpdate = true;
  g.attributes.normal.needsUpdate = true;
  g.computeBoundingSphere();
}

function resize() {
  const w = view.clientWidth, h = view.clientHeight;
  renderer.setSize(w, h, false);
  camera.aspect = w / h;
  camera.updateProjectionMatrix();
}
window.addEventListener('resize', resize);
resize();

$('play').onclick = () => {
  playing = !playing;
  $('play').textContent = playing ? 'Pause' : 'Play';
};
$('reset').onclick = () => reset();
for (const id of ['preset', 'verts', 'substeps']) $(id).onchange = () => reset();
$('substeps').oninput = () => ($('substepsOut').textContent = $('substeps').value);

await reset();
$('play').textContent = playing ? 'Pause' : 'Play';

let acc = 0;
let last = performance.now();
let busy = false;
// Hooks for web/test/cloth-headless.mjs (screenshots and clips).
window.__cloth = {
  get frame() { return cloth?.frame ?? 0; },
  get done() { return (cloth?.frame ?? 0) >= stopAt; },
  report: () => cloth?.report(),
  frameMs: () => frameMs.slice(),
  /** Runs k simulated frames now and draws (with &autoplay=0). */
  async advance(k = 1) {
    for (let i = 0; i < k; i++) await simFrame();
    renderer.render(scene, camera);
    return cloth.frame;
  },
  /** Moves the camera: [x, y, z] position, looking at the form. */
  camera(p) {
    camera.position.set(...p);
    controls.update();
  },
};
renderer.setAnimationLoop(async () => {
  const now = performance.now();
  acc = Math.min(acc + (now - last) / 1000, 2 / FPS);
  last = now;
  // Fixed 30 Hz simulation under the display's frame rate; when
  // screenshotting (&frames=N), one simulated frame per drawn frame.
  if (playing && !busy && cloth.frame < stopAt && (acc >= 1 / FPS || Number.isFinite(stopAt))) {
    busy = true;
    acc -= 1 / FPS;
    await simFrame();
    busy = false;
  }
  const sorted = frameMs.slice().sort((a, b) => a - b);
  const med = sorted.length ? sorted[sorted.length >> 1] : 0;
  stats.textContent = `${cloth.vertexCount} vertices  ${cloth.backend} x${threads}  ${$('substeps').value} substeps\nstep ${med.toFixed(1)} ms (median of ${sorted.length})  frame ${cloth.frame}`;
  renderer.render(scene, camera);
});
