// The stiff-cloth demo (web/cap.html): a six-panel (or five-panel) cap on
// a head form that turns and nods, simulated by meshforge's streaming cloth
// (CPU wasm, shape matching) and drawn by three.js. The front of the band is
// bound to the bill, which moves with the head.
//
// Query: ?build=cloth (default, web/pkg-cloth) | full (web/pkg), &kind=
// structured|soft|plain, &panels=six|five, &res=N, &frames=N (run N frames
// then stop, for stills), &autoplay=0.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { createApi } from '../runtime/meshforge-core.js';
import { cap, bill, billLook, head, bandZ, loopPose, poseMatrix, capOptions, BILL_GAP } from './cap.js';

const q = new URLSearchParams(location.search);
const BUILDS = {
  cloth: ['../pkg-cloth/meshforge_cloth.js', '../pkg-cloth/meshforge_cloth_bg.wasm'],
  full: ['../pkg/meshforge_wasm.js', '../pkg/meshforge_wasm_bg.wasm'],
};
const build = BUILDS[q.get('build') ?? 'cloth'] ?? BUILDS.cloth;
const glue = await import(build[0]);
const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL(build[1], import.meta.url), moduleUrl: import.meta.url });
await mf.init();

const $ = (id) => document.getElementById(id);
const view = $('view');
const stats = $('stats');
for (const k of ['kind', 'panels', 'res']) if (q.get(k)) $(k).value = q.get(k);

const renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
renderer.toneMapping = THREE.ACESFilmicToneMapping;
view.prepend(renderer.domElement);
const scene = new THREE.Scene();
scene.background = new THREE.Color(0x2a2d34);
const pmrem = new THREE.PMREMGenerator(renderer);
scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
const sun = new THREE.DirectionalLight(0xffffff, 1.2);
sun.position.set(0.6, 1.2, 0.8);
scene.add(sun);
const camera = new THREE.PerspectiveCamera(35, 1, 0.01, 10);
camera.position.set(0.5, 0.26, 0.46);
const controls = new OrbitControls(camera, renderer.domElement);
controls.target.set(0, 0.04, 0);
controls.update();

// The scene is Z up (as the cloth runs); this group turns it Y up for three.js.
const world = new THREE.Group();
world.rotation.x = -Math.PI / 2;
scene.add(world);
// The head and the drawn bill move with the head's pose.
const headGroup = new THREE.Group();
headGroup.matrixAutoUpdate = false;
world.add(headGroup);
const mesh = (m, mat) => {
  const g = new THREE.BufferGeometry();
  g.setAttribute('position', new THREE.BufferAttribute(m.positions, 3));
  g.setIndex(new THREE.BufferAttribute(m.indices, 1));
  g.computeVertexNormals();
  return new THREE.Mesh(g, mat);
};
const zb = bandZ();
const headForm = head();
const billCollider = bill(zb, BILL_GAP);
headGroup.add(mesh(headForm, new THREE.MeshStandardMaterial({ color: 0xd9cbb4, roughness: 0.8 })));
const capColor = 0x2f5d8a;
headGroup.add(mesh(billLook(zb), new THREE.MeshStandardMaterial({ color: capColor, roughness: 0.85 })));
{
  const stand = new THREE.Mesh(new THREE.CylinderGeometry(0.03, 0.04, 0.12, 32), new THREE.MeshStandardMaterial({ color: 0x5b4636, roughness: 0.6 }));
  stand.rotation.x = Math.PI / 2;
  stand.position.z = -0.14;
  world.add(stand);
}

const capMat = new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.9, side: THREE.DoubleSide });
let capMesh = null;
let cloth = null;
let frameMs = [];
let playing = q.get('autoplay') !== '0';
const stopAt = q.get('frames') ? Number(q.get('frames')) : Infinity;
const FPS = 24;
let headFrame = 0;

async function reset() {
  cloth?.free();
  if (capMesh) {
    world.remove(capMesh);
    capMesh.geometry.dispose();
  }
  const c = cap(Number($('res').value), zb, $('panels').value);
  cloth = await mf.cloth({
    mesh: c,
    colliders: [headForm, billCollider],
    pins: [{ vertices: c.bandFront, collider: 1 }],
    backend: q.get('backend') ?? 'auto',
    ...capOptions(c, { kind: $('kind').value }),
  });
  const g = new THREE.BufferGeometry();
  g.setAttribute('position', new THREE.BufferAttribute(new Float32Array(cloth.positions), 3).setUsage(THREE.DynamicDrawUsage));
  g.setAttribute('normal', new THREE.BufferAttribute(new Float32Array(cloth.normals), 3).setUsage(THREE.DynamicDrawUsage));
  // Front panels a shade lighter, so the stiffened part reads.
  const base = new THREE.Color(capColor);
  const front = base.clone().offsetHSL(0, 0, 0.06);
  const col = new Float32Array(c.front.length * 3);
  for (let i = 0; i < c.front.length; i++) (c.front[i] ? front : base).toArray(col, 3 * i);
  g.setAttribute('color', new THREE.BufferAttribute(col, 3));
  g.setIndex(new THREE.BufferAttribute(cloth.indices, 1));
  capMesh = new THREE.Mesh(g, capMat);
  world.add(capMesh);
  frameMs = [];
  headFrame = 0;
  headGroup.matrix.identity();
  bandPins = c.bandFront.length;
  $('status').textContent = `${cloth.vertexCount} vertices, ${bandPins} band vertices on the bill`;
}
let bandPins = 0;

async function simFrame() {
  if ($('moving').checked) headFrame++;
  const m = poseMatrix(loopPose(headFrame));
  cloth.setColliderTransform(0, m);
  cloth.setColliderTransform(1, m);
  const info = await cloth.step(1);
  // The solver (and its shape clusters) is built at the first step.
  if (cloth.frame === 1) $('status').textContent = `${cloth.vertexCount} vertices, ${bandPins} band vertices on the bill, ${cloth.report().shape_clusters} shape clusters`;
  frameMs.push(info.ms);
  if (frameMs.length > 60) frameMs.shift();
  headGroup.matrix.fromArray(m);
  headGroup.matrixWorldNeedsUpdate = true;
  const g = capMesh.geometry;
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
for (const id of ['kind', 'panels', 'res']) $(id).onchange = () => reset();

await reset();
$('play').textContent = playing ? 'Pause' : 'Play';

let acc = 0;
let last = performance.now();
let busy = false;
// Hooks for web/test/cloth-headless.mjs (stills).
window.__cloth = {
  get frame() { return cloth?.frame ?? 0; },
  get done() { return (cloth?.frame ?? 0) >= stopAt; },
  report: () => cloth?.report(),
  frameMs: () => frameMs.slice(),
  async advance(k = 1) {
    for (let i = 0; i < k; i++) await simFrame();
    renderer.render(scene, camera);
    return cloth.frame;
  },
  camera(p) {
    camera.position.set(...p);
    controls.update();
  },
};
renderer.setAnimationLoop(async () => {
  const now = performance.now();
  acc = Math.min(acc + (now - last) / 1000, 2 / FPS);
  last = now;
  if (playing && !busy && cloth.frame < stopAt && (acc >= 1 / FPS || Number.isFinite(stopAt))) {
    busy = true;
    acc -= 1 / FPS;
    await simFrame();
    busy = false;
  }
  const sorted = frameMs.slice().sort((a, b) => a - b);
  const med = sorted.length ? sorted[sorted.length >> 1] : 0;
  stats.textContent = `${cloth.vertexCount} vertices  ${cloth.backend}  ${$('kind').value}\nstep ${med.toFixed(1)} ms (median of ${sorted.length})  frame ${cloth.frame}\nwall clock here, sharing the CPU with drawing: not a benchmark`;
  renderer.render(scene, camera);
});
