// meshforge demo videos: one page, three demos (?video=1|2|3).
// Every number on screen is measured in this page: meshforge runs here as
// wasm (the published 0.3.1 browser runtime) and performance.now() times
// each apply() call. record.mjs drives window.prepare() and
// window.renderAt(t) frame by frame in headless Chromium.
// SPDX-License-Identifier: MIT OR Apache-2.0
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import meshforge, { toThree } from 'meshforge';
import { figureSteps, figureJoints, figureObjects, jacketCmds } from './figure.mjs';
import { sceneSteps, machineSteps, machinePivots } from './scenes.mjs';
import { courtyardSteps, launchPivots, machineObjects } from './launch-scene.mjs';

const params = new URLSearchParams(location.search);
const VIDEO = params.get('video') || '1';
const W = +(params.get('w') || 1920);
const H = +(params.get('h') || 1080);
document.documentElement.style.width = document.body.style.width = `${W}px`;
document.documentElement.style.height = document.body.style.height = `${H}px`;

// ---------------------------------------------------------------- scene ---
const renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
renderer.setPixelRatio(1);
renderer.setSize(W, H);
renderer.outputColorSpace = THREE.SRGBColorSpace;
renderer.toneMapping = THREE.ACESFilmicToneMapping;
renderer.toneMappingExposure = 1.05;
renderer.shadowMap.enabled = true;
renderer.shadowMap.type = THREE.PCFSoftShadowMap;
document.body.prepend(renderer.domElement);

const scene = new THREE.Scene();
scene.background = new THREE.Color(0x1b1f27);
const camera = new THREE.PerspectiveCamera(32, W / H, 0.05, 50);
scene.add(new THREE.HemisphereLight(0xdfe8ff, 0x3a3026, 1.25));
const sun = new THREE.DirectionalLight(0xffffff, 2.4);
sun.position.set(2.2, 4.5, 3.2);
sun.castShadow = true;
sun.shadow.mapSize.set(2048, 2048);
Object.assign(sun.shadow.camera, { left: -1.5, right: 1.5, top: 2.2, bottom: -0.5, near: 0.5, far: 12 });
sun.shadow.bias = -0.0005;
scene.add(sun);
const rim = new THREE.DirectionalLight(0x9fc4ff, 1.1);
rim.position.set(-3, 2.5, -3.5);
scene.add(rim);
const ground = new THREE.Mesh(
  new THREE.CircleGeometry(2.2, 72),
  new THREE.MeshStandardMaterial({ color: 0x2c333f, roughness: 0.95 }),
);
ground.rotation.x = -Math.PI / 2;
ground.receiveShadow = true;
scene.add(ground);

// ---------------------------------------------------------------- overlay ---
const $ = (id) => document.getElementById(id);
const VERSION = meshforge.version;
const setTitle = (main, sub) => { $('title').innerHTML = `${main}<small>${sub}</small>`; };
let setCaption = (html) => {
  $('cap-t').innerHTML = html;
  $('cap').style.display = html ? '' : 'none';
};
const setStep = (html) => { $('step').innerHTML = html; };
const showLegend = (label) => {
  $('legend').style.display = label ? 'block' : 'none';
  if (label) $('legend-t').textContent = label;
};
const ms = (x) => (x < 10 ? x.toFixed(1) : Math.round(x).toString()) + ' ms';
const num = (x) => x.toLocaleString('en-US');
const smooth = (x) => { const u = Math.min(1, Math.max(0, x)); return u * u * (3 - 2 * u); };

const check = (r, what) => {
  if (!r.ok) throw new Error(`${what}: ${r.error.code}: ${r.error.message} (${r.error.hint})`);
  return r;
};
const timed = (s, cmds, what) => {
  const t0 = performance.now();
  const r = s.apply(cmds);
  const dt = performance.now() - t0;
  check(r, what);
  return { r, dt };
};

function orbit(angle, radius, height, target) {
  camera.position.set(target.x + Math.sin(angle) * radius, height, target.z + Math.cos(angle) * radius);
  camera.lookAt(target);
}

// Polygon edges (not triangle diagonals) of a meshData() result.
function polygonEdges(data) {
  const p = data.positions;
  const key = (i) => `${p[3 * i].toFixed(5)},${p[3 * i + 1].toFixed(5)},${p[3 * i + 2].toFixed(5)}`;
  const edges = new Map();
  const idx = data.indices;
  for (let t = 0; t < idx.length / 3; t++) {
    const f = data.triFaces[t];
    for (let e = 0; e < 3; e++) {
      const a = idx[3 * t + e];
      const b = idx[3 * t + ((e + 1) % 3)];
      const ka = key(a);
      const kb = key(b);
      const k = ka < kb ? ka + '|' + kb : kb + '|' + ka;
      const prev = edges.get(k);
      if (!prev) edges.set(k, { a, b, faces: new Set([f]) });
      else prev.faces.add(f);
    }
  }
  const out = [];
  for (const { a, b, faces } of edges.values()) {
    if (faces.size === 1) {
      // Both triangles of this edge belong to one polygon: a diagonal. Keep it
      // only if it is open (a single triangle), which closed meshes never have.
      continue;
    }
    out.push(p[3 * a], p[3 * a + 1], p[3 * a + 2], p[3 * b], p[3 * b + 1], p[3 * b + 2]);
  }
  const g = new THREE.BufferGeometry();
  g.setAttribute('position', new THREE.Float32BufferAttribute(out, 3));
  return g;
}

const wireMat = new THREE.LineBasicMaterial({ color: 0x0b0d12, transparent: true, opacity: 0.32 });

function makeObject(data) {
  const mesh = toThree(THREE, data);
  for (const m of mesh.material) {
    m.emissive = new THREE.Color(0xffc861);
    m.emissiveIntensity = 0;
  }
  mesh.castShadow = true;
  mesh.receiveShadow = true;
  const wire = new THREE.LineSegments(polygonEdges(data), wireMat);
  const group = new THREE.Group();
  group.add(mesh, wire);
  group.userData.mesh = mesh;
  return group;
}

function hashData(d) {
  let h = d.positions.length * 31 + d.indices.length;
  // Materials too: set_material changes no position.
  for (const ch of JSON.stringify([d.materials, d.groups])) h = (h * 31 + ch.charCodeAt(0)) | 0;
  for (let i = 0; i < d.positions.length; i += 7) h = (h * 33 + Math.round(d.positions[i] * 1e5)) | 0;
  return h;
}

// Bones of a loaded glTF, by name (GLTFLoader drops ':' from names).
const normName = (n) => n.replace(/[^A-Za-z0-9_]/g, '');
function bonesByName(root) {
  const map = new Map();
  root.traverse((o) => {
    if (o.isBone) {
      const k = normName(o.name);
      if (!map.has(k)) map.set(k, []);
      map.get(k).push(o);
      o.userData.rest = o.quaternion.clone();
    }
  });
  return map;
}
const tmpQ = new THREE.Quaternion();
const tmpE = new THREE.Euler();
const D2R = Math.PI / 180;
// pose: { boneName: [xDeg, yDeg, zDeg] } (local; binds carry no rotation).
function applyPose(bones, pose) {
  for (const list of bones.values()) for (const b of list) b.quaternion.copy(b.userData.rest);
  for (const [name, deg] of Object.entries(pose)) {
    const list = bones.get(normName(name));
    if (!list) throw new Error(`no bone ${name}`);
    tmpE.set(deg[0] * D2R, deg[1] * D2R, deg[2] * D2R, 'XYZ');
    tmpQ.setFromEuler(tmpE);
    for (const b of list) b.quaternion.copy(b.userData.rest).multiply(tmpQ);
  }
}
function mixPose(a, b, w) {
  const out = {};
  for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) {
    const x = a[k] || [0, 0, 0];
    const y = b[k] || [0, 0, 0];
    out[k] = [0, 1, 2].map((i) => x[i] + (y[i] - x[i]) * w);
  }
  return out;
}
// beats: [{ dur, pose, caption }]; each beat blends from the previous pose
// over its first `blend` fraction, then holds.
function poseAt(beats, t, blend = 0.45) {
  let t0 = 0;
  let prev = {};
  for (let i = 0; i < beats.length; i++) {
    const b = beats[i];
    if (t < t0 + b.dur || i === beats.length - 1) {
      const w = smooth((t - t0) / (b.dur * blend));
      return { pose: mixPose(prev, b.pose, w), beat: b, index: i };
    }
    t0 += b.dur;
    prev = b.pose;
  }
  return { pose: {}, beat: null, index: -1 };
}

// Turbo-like ramp, 0 = deep blue, 1 = dark red (matches the CSS legend).
const RAMP = [0x30123b, 0x4686fb, 0x1be5b5, 0xa4fc3c, 0xfbb938, 0xe4460a, 0x7a0403].map((c) => new THREE.Color(c));
function ramp(w, out) {
  const x = Math.min(0.9999, Math.max(0, w)) * (RAMP.length - 1);
  const i = Math.floor(x);
  return out.copy(RAMP[i]).lerp(RAMP[i + 1], x - i);
}

async function loadGlb(bytes) {
  const loader = new GLTFLoader();
  const buf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  const gltf = await loader.parseAsync(buf, '');
  const skinned = [];
  gltf.scene.traverse((o) => {
    if (o.isMesh) {
      o.castShadow = true;
      o.receiveShadow = true;
      o.frustumCulled = false;
      if (o.isSkinnedMesh) skinned.push(o);
    }
  });
  return { root: gltf.scene, skinned };
}

// Weight of one joint per vertex, as vertex colours on a copy of the material.
function heatMaterials(skinned, boneName) {
  const c = new THREE.Color();
  return skinned.map((m) => {
    const bones = m.skeleton.bones;
    const target = bones.findIndex((b) => normName(b.name) === normName(boneName));
    if (target < 0) throw new Error(`heat: no bone ${boneName}`);
    const si = m.geometry.attributes.skinIndex;
    const sw = m.geometry.attributes.skinWeight;
    const col = new Float32Array(si.count * 3);
    for (let v = 0; v < si.count; v++) {
      let w = 0;
      for (let k = 0; k < 4; k++) if (si.getComponent(v, k) === target) w += sw.getComponent(v, k);
      ramp(w, c);
      col.set([c.r, c.g, c.b], 3 * v);
    }
    m.geometry.setAttribute('color', new THREE.BufferAttribute(col, 3));
    return new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.7 });
  });
}

// ------------------------------------------------- poke-through measure ---
// Counts garment vertices that sit more than `tol` under the posed body's
// surface (closest-triangle signed distance). Measured on the CPU with
// three.js's own skinning (getVertexPosition), the same pose as rendered.
function posedPositions(meshes) {
  const pts = [];
  const tris = [];
  const v = new THREE.Vector3();
  for (const m of meshes) {
    m.updateMatrixWorld(true);
    m.skeleton?.update();
    const base = pts.length / 3;
    const n = m.geometry.attributes.position.count;
    for (let i = 0; i < n; i++) {
      m.getVertexPosition(i, v);
      v.applyMatrix4(m.matrixWorld);
      pts.push(v.x, v.y, v.z);
    }
    const idx = m.geometry.index.array;
    for (let i = 0; i < idx.length; i++) tris.push(base + idx[i]);
  }
  return { pts, tris };
}
function closestOnTri(p, a, b, c, out) {
  // Ericson, Real-Time Collision Detection, 5.1.5.
  const ab = new THREE.Vector3().subVectors(b, a);
  const ac = new THREE.Vector3().subVectors(c, a);
  const ap = new THREE.Vector3().subVectors(p, a);
  const d1 = ab.dot(ap);
  const d2 = ac.dot(ap);
  if (d1 <= 0 && d2 <= 0) return out.copy(a);
  const bp = new THREE.Vector3().subVectors(p, b);
  const d3 = ab.dot(bp);
  const d4 = ac.dot(bp);
  if (d3 >= 0 && d4 <= d3) return out.copy(b);
  const vc = d1 * d4 - d3 * d2;
  if (vc <= 0 && d1 >= 0 && d3 <= 0) return out.copy(a).addScaledVector(ab, d1 / (d1 - d3));
  const cp = new THREE.Vector3().subVectors(p, c);
  const d5 = ab.dot(cp);
  const d6 = ac.dot(cp);
  if (d6 >= 0 && d5 <= d6) return out.copy(c);
  const vb = d5 * d2 - d1 * d6;
  if (vb <= 0 && d2 >= 0 && d6 <= 0) return out.copy(a).addScaledVector(ac, d2 / (d2 - d6));
  const va = d3 * d6 - d5 * d4;
  if (va <= 0 && d4 - d3 >= 0 && d5 - d6 >= 0) {
    return out.copy(b).addScaledVector(new THREE.Vector3().subVectors(c, b), (d4 - d3) / (d4 - d3 + (d5 - d6)));
  }
  const den = 1 / (va + vb + vc);
  return out.copy(a).addScaledVector(ab, vb * den).addScaledVector(ac, vc * den);
}
function pokeThrough(bodyMeshes, garmentMeshes, tol = 0.001) {
  const body = posedPositions(bodyMeshes);
  const cell = 0.04;
  const grid = new Map();
  const P = (i) => new THREE.Vector3(body.pts[3 * i], body.pts[3 * i + 1], body.pts[3 * i + 2]);
  const nt = body.tris.length / 3;
  const A = [];
  const B = [];
  const C = [];
  const N = [];
  for (let t = 0; t < nt; t++) {
    const a = P(body.tris[3 * t]);
    const b = P(body.tris[3 * t + 1]);
    const c = P(body.tris[3 * t + 2]);
    A.push(a); B.push(b); C.push(c);
    N.push(new THREE.Vector3().subVectors(b, a).cross(new THREE.Vector3().subVectors(c, a)).normalize());
    const lo = [0, 1, 2].map((k) => Math.floor(Math.min(a.getComponent(k), b.getComponent(k), c.getComponent(k)) / cell));
    const hi = [0, 1, 2].map((k) => Math.floor(Math.max(a.getComponent(k), b.getComponent(k), c.getComponent(k)) / cell));
    for (let x = lo[0]; x <= hi[0]; x++) for (let y = lo[1]; y <= hi[1]; y++) for (let z = lo[2]; z <= hi[2]; z++) {
      const k = `${x},${y},${z}`;
      if (!grid.has(k)) grid.set(k, []);
      grid.get(k).push(t);
    }
  }
  const g = posedPositions(garmentMeshes);
  // Garment glb vertices are split at seams: count unique positions.
  const seen = new Set();
  let total = 0;
  const pokes = [];
  const p = new THREE.Vector3();
  const q = new THREE.Vector3();
  for (let i = 0; i < g.pts.length / 3; i++) {
    p.set(g.pts[3 * i], g.pts[3 * i + 1], g.pts[3 * i + 2]);
    const key = `${p.x.toFixed(5)},${p.y.toFixed(5)},${p.z.toFixed(5)}`;
    if (seen.has(key)) continue;
    seen.add(key);
    total++;
    const cx = Math.floor(p.x / cell);
    const cy = Math.floor(p.y / cell);
    const cz = Math.floor(p.z / cell);
    let best = Infinity;
    let sign = 1;
    const done = new Set();
    for (let x = cx - 1; x <= cx + 1; x++) for (let y = cy - 1; y <= cy + 1; y++) for (let z = cz - 1; z <= cz + 1; z++) {
      for (const t of grid.get(`${x},${y},${z}`) || []) {
        if (done.has(t)) continue;
        done.add(t);
        closestOnTri(p, A[t], B[t], C[t], q);
        const d = p.distanceTo(q);
        if (d < best - 1e-9) {
          best = d;
          sign = Math.sign(N[t].dot(new THREE.Vector3().subVectors(p, q))) || 1;
        }
      }
    }
    if (best < cell && sign < 0 && best > tol) pokes.push({ x: p.x, y: p.y, z: p.z, depth: best });
  }
  return { total, pokes };
}

// ================================================================ video 1 ===
// A step-by-step build: each step is one timed apply() batch; the preview
// shows the objects after it, with the polygon wireframe and a flash on what
// changed. opts: title, sub, intro, outro (s), step (s), view(t, phase, u),
// introCaption, outroCaption(total), wire, onOutro(live), animate(u, live).
async function buildDemo(stepsIn, opts) {
  const s = meshforge.session({});
  const steps = [];
  let cmds = 0;
  let total = 0;
  let lastHash = new Map();
  for (const st of stepsIn) {
    const { dt } = timed(s, st.cmds, st.caption);
    cmds += st.cmds.length;
    total += dt;
    const objs = new Map();
    const changed = new Set();
    let tris = 0;
    for (const name of s.objects()) {
      const d = s.meshData(name);
      const h = hashData(d);
      if (lastHash.get(name) !== h) changed.add(name);
      objs.set(name, d);
      tris += d.indices.length / 3;
    }
    lastHash = new Map([...objs].map(([n, d]) => [n, hashData(d)]));
    steps.push({ caption: st.caption, ms: dt, n: st.cmds.length, objs, changed, tris });
  }
  const last = steps[steps.length - 1];
  const INTRO = opts.intro ?? 2.5;
  const STEP = opts.step ?? 2.6;
  const OUTRO = opts.outro ?? 9;
  const wireOpacity = opts.wire ?? 0.32;
  let shown = -1;
  const live = new Map();
  const flash = new Map();
  let outroStarted = false;
  setTitle(opts.title, opts.sub);

  function show(k) {
    const st = steps[k];
    for (const [name, g] of live) {
      if (!st.objs.has(name) || st.changed.has(name)) {
        scene.remove(g);
        g.userData.mesh.geometry.dispose();
        live.delete(name);
      }
    }
    for (const [name, d] of st.objs) {
      if (!live.has(name)) {
        const g = makeObject(d);
        scene.add(g);
        live.set(name, g);
      }
      if (st.changed.has(name)) flash.set(name, k);
    }
  }
  const summary = { ms: total, commands: cmds, tris: last.tris, objects: last.objs.size };

  return {
    duration: INTRO + STEP * steps.length + OUTRO,
    times: steps.map((s1) => ({ step: s1.caption, ms: +s1.ms.toFixed(2), commands: s1.n })),
    total: { ...summary, ms: +total.toFixed(2) },
    renderAt(t) {
      const k = Math.min(steps.length - 1, Math.floor((t - INTRO) / STEP));
      if (t >= INTRO && k !== shown) {
        show(k);
        shown = k;
      }
      const t1 = INTRO + STEP * steps.length;
      const inOutro = t >= t1;
      if (t < INTRO) {
        setCaption(opts.introCaption);
        setStep('');
      } else if (!inOutro) {
        const st = steps[k];
        setCaption(`${st.caption} · <b>${ms(st.ms)}</b>`);
        setStep(`step ${k + 1} / ${steps.length}<br>${st.objs.size} objects · ${num(st.tris)} triangles`);
      } else {
        setCaption(opts.outroCaption(summary));
        setStep(`done<br>${last.objs.size} objects · ${num(last.tris)} triangles`);
        if (!outroStarted) {
          outroStarted = true;
          opts.onOutro?.(live);
        }
        opts.animate?.((t - t1) / OUTRO, live, t - t1);
      }
      const stepT = t - INTRO - STEP * Math.max(0, k);
      for (const [name, g] of live) {
        const fk = flash.get(name);
        const amt = fk === k && !inOutro ? Math.max(0, 1 - stepT / 1.1) * 0.35 : 0;
        for (const m of g.userData.mesh.material) m.emissiveIntensity = amt;
      }
      wireMat.opacity = inOutro ? wireOpacity * (1 - smooth((t - t1) / 1.5)) : wireOpacity;
      opts.view(t, inOutro ? 'outro' : t < INTRO ? 'intro' : 'build', inOutro ? (t - t1) / OUTRO : 0);
      renderer.render(scene, camera);
    },
  };
}

async function prepare1() {
  const target = new THREE.Vector3(0, 0.8, 0);
  return buildDemo(figureSteps, {
    title: `meshforge ${VERSION} · building a dressed mannequin`,
    sub: 'JSON commands, run as wasm in headless Chromium, CPU only',
    introCaption: `meshforge ${VERSION} in this browser: <b>${figureSteps.length} steps</b>, one command batch each`,
    outroCaption: (x) => `dressed mannequin · ${num(x.tris)} triangles · <b>${x.commands} commands in ${ms(x.ms)}</b>`,
    view(t, phase, u) {
      const a = -0.55 + t * 0.045 + (phase === 'outro' ? smooth(u) * Math.PI * 2 : 0);
      orbit(a, 4.3, 1.2, target);
    },
  });
}

// ================================================================ video 4 ===
async function prepare4() {
  scene.remove(ground);
  scene.background = new THREE.Color(0x9cc3e0);
  scene.fog = new THREE.Fog(0x9cc3e0, 12, 30);
  Object.assign(sun.shadow.camera, { left: -4, right: 4, top: 4, bottom: -4, near: 0.5, far: 20 });
  sun.position.set(4, 7, 3);
  sun.shadow.camera.updateProjectionMatrix();
  $('title').style.color = '#10202e';
  $('step').style.color = '#24384a';
  document.styleSheets[0].insertRule('#title small { color: #2c4256 !important; }');
  const target = new THREE.Vector3(-0.4, 0.4, 0.4);
  return buildDemo(sceneSteps, {
    title: `meshforge ${VERSION} · a small island scene`,
    sub: 'terrain, rocks, trees, a cottage and a bridge from JSON commands, run as wasm',
    introCaption: `meshforge ${VERSION} in this browser: <b>${sceneSteps.length} steps</b>, one command batch each`,
    outroCaption: (x) => `island scene · ${num(x.tris)} triangles · <b>${x.commands} commands in ${ms(x.ms)}</b>`,
    wire: 0.12,
    step: 2.5,
    outro: 12,
    view(t, phase, u) {
      if (phase !== 'outro') {
        orbit(0.6 + t * 0.02, 8.2, 4.2, target);
      } else {
        // Slow descending fly-around, ending low near the cottage.
        const e = smooth(u);
        const a = 0.6 + (2.5 + sceneSteps.length * 2.5) * 0.02 + e * 2.4;
        const r = 8.2 - e * 2.6;
        const tgt = new THREE.Vector3(-0.4 + e * 0.4, 0.4 + e * 0.15, 0.4);
        orbit(a, r, 4.2 - e * 2.3, tgt);
      }
    },
  });
}

// ================================================================ video 5 ===
async function prepare5() {
  const target = new THREE.Vector3(1.0, 0.75, 0);
  const pivots = new Map();
  const axisVec = { x: new THREE.Vector3(1, 0, 0), y: new THREE.Vector3(0, 1, 0), z: new THREE.Vector3(0, 0, 1) };
  const demo = await buildDemo(machineSteps, {
    title: `meshforge ${VERSION} · a robot arm and a gear train`,
    sub: 'every part built from JSON commands in wasm; three.js turns them about their pivots',
    introCaption: `meshforge ${VERSION} in this browser: <b>${machineSteps.length} steps</b>, one command batch each`,
    outroCaption: (x) => `${x.objects} parts · ${num(x.tris)} triangles · <b>${x.commands} commands in ${ms(x.ms)}</b> · three.js moves the pivots`,
    step: 2.4,
    outro: 14,
    onOutro(live) {
      // Re-parent each moving part under a pivot group at its joint.
      for (const [name, p] of Object.entries(machinePivots)) {
        const g = new THREE.Group();
        g.position.fromArray(p.at);
        pivots.set(name, { g, p });
      }
      for (const [name, { g, p }] of pivots) {
        const parent = p.parent ? pivots.get(p.parent) : null;
        if (parent) {
          parent.g.add(g);
          g.position.sub(new THREE.Vector3().fromArray(parent.p.at));
        } else {
          scene.add(g);
        }
        const obj = live.get(name);
        scene.remove(obj);
        obj.position.fromArray(p.at).negate();
        g.add(obj);
      }
    },
    animate(u, live, t) {
      const set = (name, rad) => {
        const { g, p } = pivots.get(name);
        g.quaternion.setFromAxisAngle(axisVec[p.axis], rad);
      };
      const w = smooth(Math.min(1, t / 1.2));
      set('turret', w * Math.sin(t * 0.55) * 1.1);
      set('upper', w * (0.25 + Math.sin(t * 0.8 + 0.5) * 0.35) - w * 0.25 * 0);
      set('fore', w * (Math.sin(t * 1.1) * 0.6));
      set('hand', t * 1.6 * w);
      // Gears: A has 24 teeth, B 15; they turn opposite ways at 15:24.
      const aA = t * 0.9;
      set('gearA', aA);
      set('gearB', -aA * (24 / 15) + Math.PI / 15);
    },
    view(t, phase, u) {
      const a = 0.35 + t * 0.02 + (phase === 'outro' ? Math.sin(smooth(u) * Math.PI) * 0.6 : 0);
      orbit(a, 4.6, 1.9, target);
    },
  });
  return demo;
}

// ================================================================ video 2 ===
async function prepare2() {
  const s = meshforge.session({});
  let build = 0;
  let n = 0;
  for (const st of figureSteps) {
    build += timed(s, st.cmds, st.caption).dt;
    n += st.cmds.length;
  }
  const skel = timed(s, { op: 'create_skeleton', name: 'rig', joints: figureJoints }, 'create_skeleton');
  // One auto_weights per part, all in one batch (one apply call).
  // Collar and buttons are small separate shells: they copy the shirt's
  // weights (transfer_weights) so they ride on it.
  const solids = figureObjects.filter((o) => o !== 'collar' && o !== 'buttons');
  const aw = timed(s, [
    ...solids.map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })),
    { op: 'transfer_weights', object: 'collar', from: 'shirt' },
    { op: 'transfer_weights', object: 'buttons', from: 'shirt' },
  ], 'auto_weights');
  let verts = 0;
  for (const r of aw.r.results) verts += r.skin.vertices;
  const t0 = performance.now();
  const glb = s.exportGlb(figureObjects);
  const exportMs = performance.now() - t0;
  const { root, skinned } = await loadGlb(glb);
  scene.add(root);
  const bones = bonesByName(root);
  const normalMats = skinned.map((m) => m.material);
  const heat = heatMaterials(skinned, 'L_upperarm');
  const ghost = skinned.map((m) => {
    const g = m.material.clone();
    g.transparent = true;
    g.opacity = 0.3;
    g.depthWrite = false;
    return g;
  });

  // Bone sticks, drawn over the figure.
  const stickMat = new THREE.MeshBasicMaterial({ color: 0xffd479, depthTest: false, transparent: true });
  const jointMat = new THREE.MeshBasicMaterial({ color: 0xffffff, depthTest: false, transparent: true });
  const sticks = [];
  const skelGroup = new THREE.Group();
  for (const list of bones.values()) {
    const b = list[0];
    const sph = new THREE.Mesh(new THREE.SphereGeometry(0.012, 12, 8), jointMat);
    sph.renderOrder = 11;
    skelGroup.add(sph);
    const stick = b.parent?.isBone ? new THREE.Mesh(new THREE.CylinderGeometry(0.006, 0.006, 1, 8), stickMat) : null;
    if (stick) {
      stick.renderOrder = 10;
      skelGroup.add(stick);
    }
    sticks.push({ b, sph, stick });
  }
  scene.add(skelGroup);
  const va = new THREE.Vector3();
  const vb = new THREE.Vector3();
  const up = new THREE.Vector3(0, 1, 0);
  function updateSticks(opacity) {
    skelGroup.visible = opacity > 0.01;
    stickMat.opacity = opacity;
    jointMat.opacity = opacity;
    root.updateMatrixWorld(true);
    for (const { b, sph, stick } of sticks) {
      b.getWorldPosition(va);
      sph.position.copy(va);
      if (stick) {
        b.parent.getWorldPosition(vb);
        stick.position.copy(va).add(vb).multiplyScalar(0.5);
        const d = new THREE.Vector3().subVectors(va, vb);
        stick.scale.set(1, Math.max(1e-4, d.length()), 1);
        stick.quaternion.setFromUnitVectors(up, d.normalize());
      }
    }
  }

  const jointsMade = skel.r.result.skeleton.joints;
  const glbKb = Math.round(glb.length / 1024);
  const heatBeats = [
    { dur: 1.2, pose: {} },
    { dur: 2.6, pose: { L_upperarm: [0, 0, 70] } },
    { dur: 2.6, pose: { L_upperarm: [-55, 0, 20], L_forearm: [-80, 0, 0] } },
    { dur: 2.2, pose: {} },
  ];
  const poseBeats = [
    { dur: 3.4, pose: { L_upperarm: [0, 0, 80], R_upperarm: [0, 0, -80], L_shoulder: [0, 0, 10], R_shoulder: [0, 0, -10] }, caption: 'raise both arms' },
    { dur: 3.4, pose: { L_upperarm: [-30, 0, 25], R_upperarm: [-30, 0, -25], L_forearm: [-100, 0, 0], R_forearm: [-100, 0, 0] }, caption: 'bend the elbows' },
    { dur: 3.6, pose: { spine: [0, 20, 0], chest: [0, 20, 0], neck: [0, 15, 0], head: [8, 15, 0], L_upperarm: [-20, 0, 15], R_upperarm: [20, 0, -15] }, caption: 'turn the chest and head' },
    { dur: 3.6, pose: { L_thigh: [-60, 0, 0], L_shin: [75, 0, 0], L_foot: [-10, 0, 0], R_upperarm: [-40, 0, -10], L_upperarm: [35, 0, 10] }, caption: 'lift a knee' },
    { dur: 3.6, pose: { hips: [0, 0, 0], L_thigh: [-75, 0, 4], R_thigh: [-75, 0, -4], L_shin: [95, 0, 0], R_shin: [95, 0, 0], L_foot: [-20, 0, 0], R_foot: [-20, 0, 0], spine: [20, 0, 0], L_upperarm: [-70, 0, 10], R_upperarm: [-70, 0, -10] }, caption: 'crouch: hips, knees and ankles' },
    { dur: 3.4, pose: { spine: [0, 0, 12], chest: [0, 0, 10], R_upperarm: [0, 0, -150], R_forearm: [0, 0, -30], L_upperarm: [0, 0, 20], head: [0, 0, -8] }, caption: 'lean and reach' },
    { dur: 2.6, pose: {}, caption: 'back to rest' },
  ];
  const crouchDrop = 0.31; // root offset so the crouch keeps its feet on the ground
  const T = { intro: 3, skel: 4.5, aw: 4, heat: heatBeats.reduce((a, b) => a + b.dur, 0), exp: 3.5 };
  const tPose0 = T.intro + T.skel + T.aw + T.heat + T.exp;
  const duration = tPose0 + poseBeats.reduce((a, b) => a + b.dur, 0);
  setTitle(`meshforge ${VERSION} · skeleton and skin weights`, 'create_skeleton + auto_weights in wasm; the skinned glTF posed by three.js');
  const target = new THREE.Vector3(0, 0.8, 0);

  return {
    duration,
    times: { build_ms: +build.toFixed(2), build_commands: n, create_skeleton_ms: +skel.dt.toFixed(2), auto_weights_ms: +aw.dt.toFixed(2), export_glb_ms: +exportMs.toFixed(2), glb_bytes: glb.length, weighted_vertices: verts, joints: jointsMade },
    renderAt(t) {
      let mats = normalMats;
      let stick = 0;
      let pose = {};
      let drop = 0;
      showLegend('');
      if (t < T.intro) {
        setCaption(`the mannequin from video 1, rebuilt: ${n} commands · <b>${ms(build)}</b>`);
        setStep('');
      } else if (t < T.intro + T.skel) {
        const u = t - T.intro;
        stick = smooth(u / 0.8);
        mats = ghost;
        setCaption(`create_skeleton: ${figureJoints.length} joints · <b>${ms(skel.dt)}</b>`);
        setStep(`${jointsMade} joints incl. tips`);
      } else if (t < T.intro + T.skel + T.aw) {
        const u = t - T.intro - T.skel;
        stick = 1 - smooth(u / 1.5);
        mats = u < 0.6 ? ghost : normalMats;
        setCaption(`auto skin weights: ${figureObjects.length} parts, ${num(verts)} vertices · <b>${ms(aw.dt)}</b>`);
        setStep('auto_weights per part; collar and buttons<br>copy the shirt (transfer_weights)');
      } else if (t < T.intro + T.skel + T.aw + T.heat) {
        const u = t - T.intro - T.skel - T.aw;
        mats = heat;
        pose = poseAt(heatBeats, u).pose;
        showLegend('left upper arm');
        setCaption('one joint\'s weights as colour: the left upper arm');
        setStep('heat map: weight per vertex');
      } else if (t < tPose0) {
        setCaption(`export_glb: skinned glTF, ${glbKb} KB · <b>${ms(exportMs)}</b>`);
        setStep('three.js poses it from here');
      } else {
        const { pose: p, beat } = poseAt(poseBeats, t - tPose0);
        pose = p;
        const crouch = poseBeats[4].pose;
        // How far into the crouch we are, from the knee angle.
        drop = crouchDrop * ((p.L_shin?.[0] ?? 0) > 0 && (p.R_shin?.[0] ?? 0) > 0 ? Math.min(p.L_shin[0], p.R_shin[0]) / crouch.L_shin[0] : 0);
        setCaption(`${beat.caption}`);
        setStep('skinned in three.js<br>weights from meshforge');
      }
      skinned.forEach((m, i) => { m.material = mats[i]; });
      applyPose(bones, pose);
      root.position.y = -drop;
      updateSticks(stick);
      orbit(-0.4 + t * 0.03, 4.3, 1.2, target);
      renderer.render(scene, camera);
    },
  };
}

// ================================================================ video 3 ===
async function prepare3cc0() {
  const base = '/cc0/';
  const text = async (f) => {
    const r = await fetch(base + f);
    if (!r.ok) throw new Error(`fetch ${f}: ${r.status}`);
    return r.text();
  };
  const b64 = (str) => btoa(str);
  const [bodyObj, topObj, shortsObj, skelTxt] = await Promise.all(['body_game.obj', 'top.obj', 'shorts.obj', 'skeleton.txt'].map(text));
  // skeleton.txt: name parent_index x y z
  const rows = skelTxt.split('\n').filter((l) => l.trim() && !l.startsWith('#')).map((l) => {
    const [name, p, x, y, z] = l.trim().split(/\s+/);
    return { name, p: +p, head: [+x, +y, +z] };
  });
  const kids = rows.map(() => 0);
  rows.forEach((r) => { if (r.p >= 0) kids[r.p]++; });
  const joints = rows.map((r, i) => {
    const j = { name: r.name, head: r.head };
    if (r.p >= 0) j.parent = rows[r.p].name;
    if (!kids[i]) {
      // A leaf gets a short tail along its parent's direction.
      const ph = r.p >= 0 ? rows[r.p].head : [r.head[0], r.head[1] - 0.1, r.head[2]];
      const d = r.head.map((v, k) => v - ph[k]);
      const L = Math.hypot(...d) || 1;
      j.tail = r.head.map((v, k) => v + (d[k] / L) * 0.03);
    }
    return j;
  });

  const s = meshforge.session({});
  const imp = timed(s, [
    { op: 'import_obj', name: 'body', data: b64(bodyObj) },
    { op: 'import_obj', name: 'top', data: b64(topObj) },
    { op: 'import_obj', name: 'shorts', data: b64(shortsObj) },
  ], 'import');
  check(s.apply([
    { op: 'set_material', object: 'body', name: 'mannequin', color: [0.55, 0.47, 0.4], roughness: 0.65 },
    { op: 'set_material', object: 'top', name: 'top', color: [0.75, 0.3, 0.05], roughness: 0.85 },
    { op: 'set_material', object: 'shorts', name: 'shorts', color: [0.05, 0.12, 0.35], roughness: 0.85 },
  ]), 'materials');
  const counts = Object.fromEntries(['body', 'top', 'shorts'].map((o) => [o, check(s.apply({ op: 'query', object: o, include: ['counts'] }), 'query').result.query.counts]));
  const skel = timed(s, { op: 'create_skeleton', name: 'rig', joints }, 'create_skeleton');
  const aw = timed(s, { op: 'auto_weights', objects: ['body'], skeleton: 'rig' }, 'auto_weights');
  const twTop = timed(s, { op: 'transfer_weights', object: 'top', from: 'body' }, 'transfer top');
  const twShorts = timed(s, { op: 'transfer_weights', object: 'shorts', from: 'body' }, 'transfer shorts');
  const t0 = performance.now();
  const glb = s.exportGlb(['body', 'top', 'shorts']);
  const exportMs = performance.now() - t0;
  const { root, skinned } = await loadGlb(glb);
  const FEET = 0.817;
  root.position.y = FEET;
  scene.add(root);
  const bones = bonesByName(root);
  const part = (name) => skinned.filter((m) => {
    let o = m;
    while (o && !/^(body|top|shorts)/.test(o.name)) o = o.parent;
    return o && o.name.startsWith(name);
  });
  const bodyM = part('body');
  const topM = part('top');
  const shortsM = part('shorts');
  if (!bodyM.length || !topM.length || !shortsM.length) throw new Error(`parts not found: ${skinned.map((m) => m.name)}`);

  const P = (n) => `mixamorig:${n}`;
  const beats = [
    { dur: 3.4, pose: {}, caption: 'rest pose' },
    { dur: 3.8, pose: { [P('LeftArm')]: [0, 0, 55], [P('RightArm')]: [0, 0, -55], [P('LeftShoulder')]: [0, 0, 8], [P('RightShoulder')]: [0, 0, -8] }, caption: 'arms up' },
    { dur: 3.8, pose: { [P('Spine')]: [0, 18, 0], [P('Spine1')]: [0, 15, 0], [P('Spine2')]: [0, 12, 0], [P('Neck')]: [0, 10, 0], [P('LeftArm')]: [-25, 0, 20], [P('RightArm')]: [25, 0, -20] }, caption: 'twist the torso' },
    { dur: 3.8, pose: { [P('LeftUpLeg')]: [-70, 0, 0], [P('LeftLeg')]: [80, 0, 0], [P('RightArm')]: [-35, 0, 0], [P('LeftArm')]: [30, 0, 0] }, caption: 'lift a knee' },
    { dur: 3.8, pose: { [P('Spine')]: [25, 0, 0], [P('Spine1')]: [15, 0, 0], [P('LeftArm')]: [-40, 0, 10], [P('RightArm')]: [-40, 0, -10], [P('LeftForeArm')]: [-40, 0, 0], [P('RightForeArm')]: [-40, 0, 0] }, caption: 'bend forward' },
    { dur: 3.8, pose: { [P('Spine')]: [0, 0, 15], [P('Spine1')]: [0, 0, 10], [P('RightArm')]: [0, 0, -110], [P('LeftArm')]: [0, 0, 10], [P('Head')]: [0, 0, -8] }, caption: 'side bend, arm overhead' },
    { dur: 2.8, pose: {}, caption: 'back to rest' },
  ];
  // Measure at each beat's held pose (the same pose the frames show).
  const measure = (pose) => {
    applyPose(bones, pose);
    root.updateMatrixWorld(true);
    const top = pokeThrough(bodyM, topM);
    const shorts = pokeThrough(bodyM, shortsM);
    return { top, shorts };
  };
  const results = beats.map((b) => {
    const m = measure(b.pose);
    return { caption: b.caption, top: m.top.pokes.length, top_total: m.top.total, shorts: m.shorts.pokes.length, shorts_total: m.shorts.total, where: whereIs([...m.top.pokes, ...m.shorts.pokes]), maxDepthMm: +(Math.max(0, ...[...m.top.pokes, ...m.shorts.pokes].map((p) => p.depth)) * 1000).toFixed(1) };
  });
  applyPose(bones, {});

  function whereIs(pokes) {
    if (!pokes.length) return '';
    // Name the region by the body landmark nearest to the pokes' centre.
    const c = pokes.reduce((a, p) => [a[0] + p.x, a[1] + p.y, a[2] + p.z], [0, 0, 0]).map((v) => v / pokes.length);
    const marks = [
      ['the left armpit', 'LeftArm', -0.04], ['the right armpit', 'RightArm', -0.04],
      ['the left shoulder', 'LeftArm', 0.03], ['the right shoulder', 'RightArm', 0.03],
      ['the neckline', 'Neck', 0], ['the waist', 'Spine', 0], ['the chest', 'Spine2', 0],
      ['the left hip', 'LeftUpLeg', 0], ['the right hip', 'RightUpLeg', 0],
      ['the left thigh', 'LeftLeg', 0.2], ['the right thigh', 'RightLeg', 0.2],
      ['the seat', 'Hips', -0.03],
    ];
    let best = null;
    const v = new THREE.Vector3();
    for (const [label, bone, dy] of marks) {
      const b = bones.get(normName(P(bone)))?.[0];
      if (!b) continue;
      b.getWorldPosition(v);
      v.y += dy;
      const d = v.distanceTo(new THREE.Vector3(...c));
      if (!best || d < best.d) best = { label, d };
    }
    return best.label;
  }

  const T = { intro: 3.5, rig: 4, xfer: 4.5 };
  const tPose0 = T.intro + T.rig + T.xfer;
  const duration = tPose0 + beats.reduce((a, b) => a + b.dur, 0);
  setTitle(`meshforge ${VERSION} · clothes that follow the body`, 'CC0 MakeHuman body with a base-layer top and shorts; weights transferred body to garment');
  const target = new THREE.Vector3(0, 0.95, 0);
  const totalTop = results[0].top_total;
  const totalShorts = results[0].shorts_total;

  return {
    duration,
    times: { import_ms: +imp.dt.toFixed(2), create_skeleton_ms: +skel.dt.toFixed(2), auto_weights_ms: +aw.dt.toFixed(2), transfer_top_ms: +twTop.dt.toFixed(2), transfer_shorts_ms: +twShorts.dt.toFixed(2), export_glb_ms: +exportMs.toFixed(2), glb_bytes: glb.length, counts, joints: joints.length },
    poke: results,
    renderAt(t) {
      let pose = {};
      let camA = 0.5 + t * 0.03;
      let radius = 3.0;
      if (t < T.intro) {
        setCaption(`import body, top and shorts (OBJ, ${num(counts.body.faces + counts.top.faces + counts.shorts.faces)} faces) · <b>${ms(imp.dt)}</b>`);
        setStep('CC0 1.0 body (MakeHuman)');
      } else if (t < T.intro + T.rig) {
        setCaption(`create_skeleton (${joints.length} joints) · <b>${ms(skel.dt)}</b> · auto_weights on the body · <b>${ms(aw.dt)}</b>`);
        setStep(`${num(counts.body.vertices)} body vertices`);
      } else if (t < tPose0) {
        setCaption(`transfer_weights body → top · <b>${ms(twTop.dt)}</b> · body → shorts · <b>${ms(twShorts.dt)}</b>`);
        setStep('the garments copy the body\'s weights');
      } else {
        const { pose: p, index } = poseAt(beats, t - tPose0);
        pose = p;
        const r = results[index];
        const n = r.top + r.shorts;
        const msg = n === 0
          ? 'no poke-through in this pose'
          : `<b>poke-through at ${r.where} in this pose</b>: ${n} garment vertices under the skin (max ${r.maxDepthMm} mm)`;
        setCaption(`${r.caption} · ${msg}`);
        setStep(`measured per pose: garment vertices<br>under the skin (of ${num(totalTop + totalShorts)})`);
      }
      applyPose(bones, pose);
      orbit(camA, radius, 1.35, target);
      renderer.render(scene, camera);
    },
  };
}


// ================================================================ video 3 ===
// The mannequin (already dressed in shirt and trousers) gets a jacket made
// with meshforge ops; the jacket copies the shirt's weights.
async function prepare3() {
  const s = meshforge.session({});
  let build = 0;
  for (const st of figureSteps) build += timed(s, st.cmds, st.caption).dt;
  timed(s, { op: 'create_skeleton', name: 'rig', joints: figureJoints }, 'create_skeleton');
  const solids = figureObjects.filter((o) => o !== 'collar' && o !== 'buttons');
  const aw = timed(s, [
    ...solids.map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })),
    { op: 'transfer_weights', object: 'collar', from: 'shirt' },
    { op: 'transfer_weights', object: 'buttons', from: 'shirt' },
  ], 'auto_weights');
  const jacket = timed(s, jacketCmds, 'jacket');
  const jq = check(s.apply({ op: 'query', object: 'jacket', include: ['counts'] }), 'query').result.query.counts;
  const tw = timed(s, { op: 'transfer_weights', object: 'jacket', from: 'shirt' }, 'transfer_weights');
  const objs = [...figureObjects, 'jacket'];
  const t0 = performance.now();
  const glb = s.exportGlb(objs);
  const exportMs = performance.now() - t0;
  const { root, skinned } = await loadGlb(glb);
  scene.add(root);
  const bones = bonesByName(root);
  const part = (name) => skinned.filter((m) => {
    let o = m;
    while (o && !objs.includes(o.name.replace(/_\d+$/, ''))) o = o.parent;
    return o && o.name.replace(/_\d+$/, '') === name;
  });
  const jacketM = part('jacket');
  const underM = [...part('shirt'), ...part('trousers')];
  if (!jacketM.length || !underM.length) throw new Error(`parts not found: ${skinned.map((m) => m.name)}`);
  for (const m of jacketM) {
    m.material.emissive = new THREE.Color(0xffc861);
    m.material.emissiveIntensity = 0;
  }

  const beats = [
    { dur: 3.2, pose: {}, caption: 'rest pose' },
    { dur: 3.6, pose: { L_upperarm: [0, 0, 80], R_upperarm: [0, 0, -80], L_shoulder: [0, 0, 10], R_shoulder: [0, 0, -10] }, caption: 'arms up' },
    { dur: 3.6, pose: { L_upperarm: [-40, 0, 20], R_upperarm: [-40, 0, -20], L_forearm: [-110, 0, 0], R_forearm: [-110, 0, 0] }, caption: 'elbows bent' },
    { dur: 3.6, pose: { spine: [0, 22, 0], chest: [0, 22, 0], neck: [0, 12, 0], L_upperarm: [-20, 0, 15], R_upperarm: [20, 0, -15] }, caption: 'twist the torso' },
    { dur: 3.6, pose: { spine: [28, 0, 0], chest: [15, 0, 0], L_upperarm: [-60, 0, 10], R_upperarm: [-60, 0, -10] }, caption: 'bend forward' },
    { dur: 3.6, pose: { spine: [0, 0, 14], chest: [0, 0, 12], R_upperarm: [0, 0, -150], R_forearm: [0, 0, -25], L_upperarm: [0, 0, 15], head: [0, 0, -8] }, caption: 'side bend, arm overhead' },
    { dur: 3.6, pose: { L_thigh: [-70, 0, 0], L_shin: [85, 0, 0], R_upperarm: [-40, 0, -10], L_upperarm: [35, 0, 10] }, caption: 'lift a knee' },
    { dur: 2.6, pose: {}, caption: 'back to rest' },
  ];
  const labels = {
    hips: 'the hem', spine: 'the waist', chest: 'the chest', neck: 'the collar', head: 'the collar',
    L_shoulder: 'the left shoulder', R_shoulder: 'the right shoulder', L_upperarm: 'the left armpit', R_upperarm: 'the right armpit',
    L_forearm: 'the left elbow', R_forearm: 'the right elbow', L_thigh: 'the hem', R_thigh: 'the hem',
  };
  const near = (pokes) => {
    if (!pokes.length) return '';
    const c = new THREE.Vector3(...pokes.reduce((a, p) => [a[0] + p.x, a[1] + p.y, a[2] + p.z], [0, 0, 0]).map((v) => v / pokes.length));
    let best = null;
    const v = new THREE.Vector3();
    for (const [k, label] of Object.entries(labels)) {
      bones.get(k)[0].getWorldPosition(v);
      const d = v.distanceTo(c);
      if (!best || d < best.d) best = { d, label };
    }
    return best.label;
  };
  const results = beats.map((b) => {
    applyPose(bones, b.pose);
    root.updateMatrixWorld(true);
    const r = pokeThrough(underM, jacketM);
    return { caption: b.caption, pokes: r.pokes.length, of: r.total, where: near(r.pokes), maxDepthMm: +(Math.max(0, ...r.pokes.map((p) => p.depth)) * 1000).toFixed(1) };
  });
  applyPose(bones, {});

  const T = { intro: 3.5, jacket: 4, xfer: 4 };
  const tPose0 = T.intro + T.jacket + T.xfer;
  const duration = tPose0 + beats.reduce((a, b) => a + b.dur, 0);
  setTitle(`meshforge ${VERSION} · a jacket that follows the body`, 'garment built with meshforge ops; weights copied with transfer_weights; posed by three.js');
  const target = new THREE.Vector3(0, 1.0, 0);
  return {
    duration,
    times: { build_ms: +build.toFixed(2), auto_weights_ms: +aw.dt.toFixed(2), jacket_ms: +jacket.dt.toFixed(2), jacket_commands: jacketCmds.length, jacket_faces: jq.faces, jacket_vertices: jq.vertices, transfer_weights_ms: +tw.dt.toFixed(2), export_glb_ms: +exportMs.toFixed(2), glb_bytes: glb.length },
    poke: results,
    renderAt(t) {
      let pose = {};
      let jacketOn = t >= T.intro;
      let glow = 0;
      if (t < T.intro) {
        setCaption(`the mannequin from video 2, skinned: auto_weights · <b>${ms(aw.dt)}</b>`);
        setStep('shirt and trousers carry the weights');
      } else if (t < T.intro + T.jacket) {
        glow = Math.max(0, 1 - (t - T.intro) / 1.5) * 0.6;
        setCaption(`a jacket: loft, loop cut, sweep the sleeves, mirror, union · ${jacketCmds.length} commands · <b>${ms(jacket.dt)}</b>`);
        setStep(`${num(jq.faces)} faces`);
      } else if (t < tPose0) {
        glow = Math.max(0, 1 - (t - T.intro - T.jacket) / 1.5) * 0.6;
        setCaption(`transfer_weights shirt → jacket · ${num(jq.vertices)} vertices · <b>${ms(tw.dt)}</b>`);
        setStep('the jacket copies the shirt\'s weights');
      } else {
        const { pose: p, index } = poseAt(beats, t - tPose0);
        pose = p;
        const r = results[index];
        const msg = r.pokes === 0
          ? 'no poke-through in this pose'
          : `<b>${r.maxDepthMm < 10 ? 'small ' : ''}poke-through at ${r.where}</b>: ${r.pokes} of ${num(r.of)} jacket vertices, up to ${r.maxDepthMm} mm`;
        setCaption(`${r.caption} · ${msg}`);
        setStep('measured in each pose: jacket vertices<br>inside the shirt or trousers');
      }
      for (const m of jacketM) {
        m.visible = jacketOn;
        m.material.emissiveIntensity = glow;
      }
      applyPose(bones, pose);
      orbit(0.5 * Math.sin(t * 0.13), 3.3, 1.35, target);
      renderer.render(scene, camera);
    },
  };
}


// ============================================================= video 5 v2 ===
// (a) the agent's commands sent one at a time, the model growing with them;
// (b) the parts moving at their pivots; (c) the whole build replayed at its
// real speed with a timer; (d) the same model built by headless Blender,
// both timed on one boat.dev VM (bench/run-boat.sh; results JSON + glb).
async function prepare5v2() {
  const bench = await (await fetch('/bench/results/boat.json')).json();
  const blGlb = new Uint8Array(await (await fetch('/bench/results/blender.glb')).arrayBuffer());
  const cmds = machineSteps.flatMap((st) => st.cmds);
  // Whole build, 5 fresh sessions, one apply() per step as in video 5: median.
  const fulls = [];
  for (let i = 0; i < 6; i++) {
    const s0 = meshforge.session({});
    const t0 = performance.now();
    for (const st of machineSteps) check(s0.apply(st.cmds), st.caption);
    if (i) fulls.push(performance.now() - t0);
    s0.free();
  }
  fulls.sort((a, b) => a - b);
  const fullMedian = fulls[2];
  // One command at a time, timed, with a snapshot of what changed.
  const s = meshforge.session({});
  const frames = [];
  const hashes = new Map();
  let cum = 0;
  for (const c of cmds) {
    const t0 = performance.now();
    const r = s.apply(c);
    const dt = performance.now() - t0;
    check(r, c.op);
    cum += dt;
    const changed = new Map();
    const names = s.objects();
    for (const n of names) {
      const d = s.meshData(n);
      const h = hashData(d);
      if (hashes.get(n) !== h) changed.set(n, d);
      hashes.set(n, h);
    }
    for (const n of [...hashes.keys()]) if (!names.includes(n)) hashes.delete(n);
    frames.push({ cmd: c, ms: dt, end: cum, names: [...names], changed });
  }
  const total = cum;
  // Object state after frame k: the last snapshot of each name alive at k.
  const stateAt = (k) => {
    const out = new Map();
    for (const n of frames[k].names) {
      for (let j = k; j >= 0; j--) if (frames[j].changed.has(n)) { out.set(n, { d: frames[j].changed.get(n), at: j }); break; }
    }
    return out;
  };

  // Display set driven by stateAt.
  const live = new Map();
  let shownK = -2;
  const showK = (k) => {
    if (k === shownK) return;
    shownK = k;
    const st = k >= 0 ? stateAt(k) : new Map();
    for (const [n, g] of live) {
      if (!st.has(n) || st.get(n).at !== g.userData.at) {
        scene.remove(g);
        g.userData.mesh.geometry.dispose();
        live.delete(n);
      }
    }
    for (const [n, { d, at }] of st) {
      if (!live.has(n)) {
        const g = makeObject(d);
        g.userData.at = at;
        scene.add(g);
        live.set(n, g);
      }
    }
  };
  const flashAt = (k, amount) => {
    for (const [n, g] of live) for (const m of g.userData.mesh.material) m.emissiveIntensity = frames[k]?.changed.has(n) ? amount : 0;
  };

  // Moving copy for (b): pivot groups over the final meshes.
  const finalState = stateAt(frames.length - 1);
  const rig = new THREE.Group();
  const pivots = new Map();
  for (const [name, p] of Object.entries(machinePivots)) {
    const g = new THREE.Group();
    g.position.fromArray(p.at);
    pivots.set(name, { g, p });
  }
  for (const [name, { g, p }] of pivots) {
    const parent = p.parent ? pivots.get(p.parent) : null;
    if (parent) {
      parent.g.add(g);
      g.position.sub(new THREE.Vector3().fromArray(parent.p.at));
    } else rig.add(g);
    const obj = makeObject(finalState.get(name).d);
    obj.children[1].visible = false;
    obj.position.fromArray(p.at).negate();
    g.add(obj);
  }
  for (const [name, { d }] of finalState) {
    if (pivots.has(name)) continue;
    const obj = makeObject(d);
    obj.children[1].visible = false;
    rig.add(obj);
  }
  rig.visible = false;
  scene.add(rig);
  const axisVec = { x: new THREE.Vector3(1, 0, 0), y: new THREE.Vector3(0, 1, 0), z: new THREE.Vector3(0, 0, 1) };
  const move = (t) => {
    const set = (name, rad) => { const { g, p } = pivots.get(name); g.quaternion.setFromAxisAngle(axisVec[p.axis], rad); };
    const w = smooth(Math.min(1, t / 1.0));
    set('turret', w * Math.sin(t * 0.7) * 1.0);
    set('upper', w * Math.sin(t * 0.9 + 0.5) * 0.35);
    set('fore', w * Math.sin(t * 1.2) * 0.6);
    set('hand', t * 1.8 * w);
    set('gearA', t * 1.1);
    set('gearB', -t * 1.1 * (24 / 15) + Math.PI / 15);
  };

  // (d): meshforge's final model and Blender's, side by side.
  const side = new THREE.Group();
  const mfSide = new THREE.Group();
  for (const [, { d }] of finalState) {
    const o = makeObject(d);
    o.children[1].visible = false;
    mfSide.add(o);
  }
  const bl = await loadGlb(blGlb);
  mfSide.position.set(-3.05, 0, 0);
  bl.root.position.set(0.45, 0, 0);
  side.add(mfSide, bl.root);
  side.visible = false;
  scene.add(side);
  let blTris = 0;
  bl.root.traverse((o) => { if (o.isMesh) blTris += (o.geometry.index ? o.geometry.index.count : o.geometry.attributes.position.count) / 3; });

  // Command log.
  const log = $('log');
  const fmtCmd = (c) => {
    let j = JSON.stringify(c);
    return j.length > 170 ? j.slice(0, 167) + '...' : j;
  };
  const rows = frames.map((f, i) => {
    const el = document.createElement('div');
    el.className = 'c';
    el.innerHTML = `<span class="t">${ms(f.ms)}</span>${fmtCmd(f.cmd).replace(/&/g, '&amp;').replace(/</g, '&lt;')}`;
    el.style.display = 'none';
    log.append(el);
    return el;
  });
  let logK = -2;
  const showLog = (k) => {
    if (k === logK) return;
    logK = k;
    rows.forEach((r, i) => {
      r.style.display = i <= k && i > k - 18 ? '' : 'none';
      r.classList.toggle('on', i === k);
    });
  };
  $('panel').style.display = 'block';
  $('cap').style.right = '680px';
  document.styleSheets[0].insertRule('#cap span { font-size: 31px !important; }');
  document.styleSheets[0].insertRule('#timer { left: 60px !important; right: auto !important; top: 135px !important; text-align: left !important; font-size: 76px !important; }');
  $('panel-h').innerHTML = `the agent's commands<small>JSON, sent to meshforge ${VERSION} (wasm) one at a time</small>`;

  const PER = 0.34;
  const T = { intro: 2.0 };
  T.a1 = T.intro + PER * frames.length;
  T.b1 = T.a1 + 6;
  T.c0 = T.b1; // full speed: hold empty 1 s, run, hold
  T.cRun = T.c0 + 1.0;
  T.cHold = T.cRun + total / 1000;
  T.slow0 = T.cHold + 2.2;
  const SLOW = 20;
  T.slow1 = T.slow0 + (total * SLOW) / 1000;
  T.d0 = T.slow1 + 1.6;
  T.d1 = T.d0 + 13;
  const kAtMs = (x) => { let k = -1; for (let i = 0; i < frames.length; i++) if (frames[i].end <= x) k = i; return k; };
  const timer = $('timer');
  const b = bench;
  const m = b.machine;
  const machine = `boat.dev xlarge VM · ${m.cpus} vCPU · ${m.cpu.replace(/\(R\)|\(TM\)|CPU /g, '').replace(/\s+/g, ' ')}`;
  const bars = [
    ['meshforge (native), build', b.meshforge_in_process_ms.median, '#ffb347'],
    ['Blender 5.0.1 bpy, build', b.blender_in_script_ms.median, '#5b8def'],
    ['meshforge CLI start-up', b.meshforge_cli_startup_ms.median, '#c98a3a'],
    ['Blender start-up (separate)', b.blender_startup_ms.median, '#3f62a8'],
  ];
  const maxV = Math.max(...bars.map((x) => x[1]));
  $('bars').innerHTML = bars.map(([n, v, c]) => `<div class="row"><div class="name">${n}</div><div class="bar" style="width:${Math.max(3, (v / maxV) * 760)}px;background:${c}"></div><div class="v">${ms(v)}</div></div>`).join('')
    + `<div class="note">medians of ${b.runs} runs each, same VM: ${machine} · load ${b.load_start} at start, ${b.load_end} at end<br>same model, same parts and steps; Blender keeps n-gons where meshforge triangulates cuts (${num(b.blender_in_script_ms.tris)} vs ${num(b.meshforge_in_process_ms.tris)} triangles)</div>`;
  const ratio = b.blender_in_script_ms.median / b.meshforge_in_process_ms.median;
  setTitle(`meshforge ${VERSION} · an agent builds a machine`, 'JSON commands in, meshes out: wasm in headless Chromium, CPU only');
  const target = new THREE.Vector3(1.0, 0.75, 0);
  const setOffset = (on) => { if (on) camera.setViewOffset(W, H, 340, 0, W, H); else camera.clearViewOffset(); };

  return {
    duration: T.d1,
    segments: { side_by_side: T.d0 },
    times: { per_command_sum_ms: +total.toFixed(2), full_build_median_ms: +fullMedian.toFixed(2), full_build_runs_ms: fulls.map((x) => +x.toFixed(2)), commands: frames.length, slowest: frames.map((f) => ({ op: f.cmd.op, ms: +f.ms.toFixed(2) })).sort((a, b2) => b2.ms - a.ms).slice(0, 5), blender_glb_tris: blTris, bench },
    renderAt(t) {
      let camA = 0.35 + t * 0.012;
      let radius = 4.6;
      timer.style.display = 'none';
      $('bars').style.display = 'none';
      $('lbl-a').style.display = 'none';
      $('lbl-b').style.display = 'none';
      side.visible = false;
      rig.visible = false;
      setOffset(true);
      $('panel').style.display = 'block';
      $('cap').style.right = '680px';
      if (t < T.intro) {
        showK(-1);
        showLog(-1);
        setCaption(`an agent (Claude) sends <b>${frames.length} commands</b>; each one runs as it arrives`);
        setStep('');
      } else if (t < T.a1) {
        const k = Math.min(frames.length - 1, Math.floor((t - T.intro) / PER));
        showK(k);
        showLog(k);
        flashAt(k, Math.max(0, 1 - ((t - T.intro) % PER) / PER) * 0.4);
        const f = frames[k];
        setCaption(`command ${k + 1} / ${frames.length}: <b>${f.cmd.op}</b> · ${ms(f.ms)} · slowed down to read`);
        setStep('');
      } else if (t < T.b1) {
        for (const [, g] of live) g.visible = false;
        rig.visible = true;
        showLog(frames.length - 1);
        flashAt(-1, 0);
        move(t - T.a1);
        setCaption('the parts are separate objects: three.js turns them at their pivots');
        setStep('');
      } else if (t < T.d0) {
        for (const [, g] of live) g.visible = true;
        wireMat.opacity = 0.2;
        let x;
        let label;
        if (t < T.cRun) { x = -1; label = 'full speed'; }
        else if (t < T.slow0) { x = Math.min(total, (t - T.cRun) * 1000); label = 'full speed: the real time'; }
        else { x = Math.min(total, ((t - T.slow0) * 1000) / SLOW); label = `the same run at 1/${SLOW} speed`; }
        const k = x < 0 ? -1 : kAtMs(x);
        showK(k);
        showLog(k);
        flashAt(-1, 0);
        timer.style.display = 'block';
        timer.innerHTML = `${Math.max(0, x).toFixed(0)} ms<small>${label}</small>`;
        setCaption(`replay at real speed: ${frames.length} commands in <b>${ms(total)}</b> · median of 5 builds <b>${ms(fullMedian)}</b> (wasm, this browser)`);
        setStep('');
      } else {
        for (const [, g] of live) g.visible = false;
        side.visible = true;
        $('panel').style.display = 'none';
        $('cap').style.right = '0';
        setOffset(false);
        $('bars').style.display = 'block';
        const la = $('lbl-a');
        const lb = $('lbl-b');
        la.style.display = lb.style.display = 'block';
        la.style.left = '120px';
        lb.style.left = '1100px';
        la.innerHTML = `meshforge ${VERSION}<small>${frames.length} JSON commands</small>`;
        lb.innerHTML = `Blender ${b.blender_version}, headless<small>the same steps in bpy (Exact booleans)</small>`;
        camA = 0.25 * Math.sin((t - T.d0) * 0.25);
        setCaption(`same model, same VM: meshforge builds it in <b>${ms(b.meshforge_in_process_ms.median)}</b>, Blender in <b>${ms(b.blender_in_script_ms.median)}</b> (${ratio.toFixed(1)}x) · start-up shown separately`);
        setStep('');
        const tg = new THREE.Vector3(-0.2, 1.05, 0);
        camera.setViewOffset(W, H, 0, 170, W, H);
        camera.position.set(tg.x + Math.sin(camA) * 8.0, 2.4, Math.cos(camA) * 8.0);
        camera.lookAt(tg);
        renderer.render(scene, camera);
        return;
      }
      orbit(camA, radius, 1.9, target);
      renderer.render(scene, camera);
    },
  };
}

// ================================================================ video 6 ===
// Old weights next to new, on the mannequin from video 2: left the pre-0.4
// default (profile "hlab", byte-identical to 0.3.1), right the 0.4 default
// (each joint's weight kept near its bone). Per pose the page measures how
// far the shirt's torso below the armpit moves (three.js skinning, CPU).
async function prepare6() {
  const solids = figureObjects.filter((o) => o !== 'collar' && o !== 'buttons');
  async function figure(profile, x) {
    const s = meshforge.session({});
    for (const st of figureSteps) check(s.apply(st.cmds), st.caption);
    check(s.apply({ op: 'create_skeleton', name: 'rig', joints: figureJoints }), 'create_skeleton');
    const aw = timed(s, [
      ...solids.map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig', ...(profile ? { profile } : {}) })),
      { op: 'transfer_weights', object: 'collar', from: 'shirt' },
      { op: 'transfer_weights', object: 'buttons', from: 'shirt' },
    ], 'auto_weights ' + (profile || 'default'));
    const glb = s.exportGlb(figureObjects);
    const { root, skinned } = await loadGlb(glb);
    root.position.x = x;
    scene.add(root);
    const bones = bonesByName(root);
    const shirt = skinned.filter((m) => {
      let o = m;
      while (o && !/^shirt/.test(o.name)) o = o.parent;
      return !!o;
    });
    if (!shirt.length) throw new Error(`no shirt mesh: ${skinned.map((m) => m.name)}`);
    // Torso below the armpit, at rest: inside the shoulder joints, from the
    // waist to 8 cm under the upper-arm joint (y 1.335).
    applyPose(bones, {});
    root.updateMatrixWorld(true);
    const rest = posedPositions(shirt).pts;
    const torso = [];
    for (let i = 0; i < rest.length; i += 3) {
      const lx = rest[i] - x;
      if (Math.abs(lx) < 0.17 && rest[i + 1] < 1.255 && rest[i + 1] > 0.98) torso.push(i);
    }
    return { root, skinned, bones, shirt, rest, torso, aw, normal: skinned.map((m) => m.material), heat: heatMaterials(skinned, 'L_upperarm'), verts: aw.r.results.reduce((a, r) => a + (r.skin?.vertices || 0), 0) };
  }
  const old = await figure('hlab', -0.62);
  const neu = await figure(null, 0.62);
  if (!old.torso.length || old.torso.length !== neu.torso.length) throw new Error(`torso sample ${old.torso.length} vs ${neu.torso.length}`);

  const moved = (f, pose) => {
    applyPose(f.bones, pose);
    f.root.updateMatrixWorld(true);
    const p = posedPositions(f.shirt).pts;
    let m = 0;
    for (const i of f.torso) m = Math.max(m, Math.hypot(p[i] - f.rest[i], p[i + 1] - f.rest[i + 1], p[i + 2] - f.rest[i + 2]));
    return m;
  };
  const heatBeats = [
    { dur: 2.4, pose: {} },
    { dur: 3.6, pose: { L_upperarm: [0, 0, 150] } },
    { dur: 3.0, pose: { L_upperarm: [0, 0, 80] } },
  ];
  const beats = [
    { dur: 3.6, pose: { L_upperarm: [0, 0, 80], R_upperarm: [0, 0, -80] }, caption: 'arms out to the side' },
    { dur: 4.2, pose: { L_upperarm: [0, 0, 150], R_upperarm: [0, 0, -150] }, caption: 'both arms raised 150°' },
    { dur: 4.0, pose: { R_upperarm: [0, 0, -150], R_forearm: [0, 0, -30], L_upperarm: [0, 0, 20] }, caption: 'reach up with one arm' },
    { dur: 3.8, pose: { L_upperarm: [-85, 0, 10], R_upperarm: [-85, 0, -10], L_forearm: [-40, 0, 0], R_forearm: [-40, 0, 0] }, caption: 'arms forward' },
    { dur: 3.8, pose: { L_upperarm: [-30, 0, 25], R_upperarm: [-30, 0, -25], L_forearm: [-100, 0, 0], R_forearm: [-100, 0, 0] }, caption: 'bend the elbows' },
    { dur: 2.8, pose: {}, caption: 'back to rest' },
  ];
  const results = beats.map((b) => ({ caption: b.caption, old_m: +moved(old, b.pose).toFixed(4), new_m: +moved(neu, b.pose).toFixed(4) }));
  const heatRaise = { old_m: +moved(old, heatBeats[1].pose).toFixed(4), new_m: +moved(neu, heatBeats[1].pose).toFixed(4) };
  for (const f of [old, neu]) applyPose(f.bones, {});

  const T = { intro: 4.5, heat: heatBeats.reduce((a, b) => a + b.dur, 0) };
  const tPose0 = T.intro + T.heat;
  const duration = tPose0 + beats.reduce((a, b) => a + b.dur, 0);
  const cm = (m) => (m * 100).toFixed(1) + ' cm';
  setTitle(`meshforge ${VERSION} · new auto skin weights`, 'the same mannequin and skeleton, weighted twice in wasm; three.js poses both');
  const target = new THREE.Vector3(0, 1.08, 0);
  $('legend').style.top = '250px';
  const la = $('lbl-a');
  const lb = $('lbl-b');
  la.style.display = lb.style.display = 'block';
  la.style.left = '150px';
  lb.style.left = '1070px';
  la.innerHTML = `before: 0.3.1 weights<small>auto_weights, profile "hlab" · ${ms(old.aw.dt)}</small>`;
  lb.innerHTML = `now: 0.4.0 default<small>auto_weights, weights kept near each bone · ${ms(neu.aw.dt)}</small>`;

  return {
    duration,
    times: { auto_weights_old_ms: +old.aw.dt.toFixed(2), auto_weights_new_ms: +neu.aw.dt.toFixed(2), weighted_vertices: neu.verts, torso_sample_vertices: neu.torso.length },
    torso_moved: { heat_raise_left_150: heatRaise, beats: results },
    renderAt(t) {
      let mats = 'normal';
      let pose = {};
      showLegend('');
      if (t < T.intro) {
        setCaption(`same mannequin, same ${figureJoints.length}-joint skeleton, ${num(neu.verts)} vertices: only the weights differ`);
        setStep('');
      } else if (t < tPose0) {
        const u = t - T.intro;
        mats = 'heat';
        pose = poseAt(heatBeats, u).pose;
        showLegend('left upper arm');
        const raised = u > heatBeats[0].dur;
        setCaption(raised
          ? `left arm up 150°: the torso under the armpit moves <b>${cm(heatRaise.old_m)}</b> before, <b>${cm(heatRaise.new_m)}</b> now`
          : 'the left upper arm\'s weight as colour: before, it spreads into the chest and side');
        setStep('heat map: weight per vertex');
      } else {
        const { pose: p, index } = poseAt(beats, t - tPose0);
        pose = p;
        const r = results[index];
        setCaption(index === beats.length - 1 ? r.caption
          : `${r.caption} · torso under the armpit moves <b>${cm(r.old_m)}</b> before, <b>${cm(r.new_m)}</b> now`);
        setStep('measured in each pose: largest movement<br>of the shirt between waist and armpit');
      }
      for (const f of [old, neu]) {
        f.skinned.forEach((m, i) => { m.material = f[mats][i]; });
        applyPose(f.bones, pose);
      }
      orbit(0.22 * Math.sin(t * 0.12), 5.5, 1.3, target);
      renderer.render(scene, camera);
    },
  };
}

// 6s (stills only): new default weights, arm raised 150 degrees two ways:
// upper arm only, or with the shoulder (clavicle) joint taking part of it.
async function prepare6s() {
  const solids = figureObjects.filter((o) => o !== 'collar' && o !== 'buttons');
  const s = meshforge.session({});
  for (const st of figureSteps) check(s.apply(st.cmds), st.caption);
  check(s.apply({ op: 'create_skeleton', name: 'rig', joints: figureJoints }), 'create_skeleton');
  check(s.apply([
    ...solids.map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })),
    { op: 'transfer_weights', object: 'collar', from: 'shirt' },
    { op: 'transfer_weights', object: 'buttons', from: 'shirt' },
  ]), 'auto_weights');
  const glb = s.exportGlb(figureObjects);
  const figs = [];
  for (const x of [-0.45, 0.45]) {
    const { root } = await loadGlb(glb);
    root.position.x = x;
    scene.add(root);
    figs.push(bonesByName(root));
  }
  const sh = +(params.get('sh') || 35);
  const T = 150;
  return {
    duration: 4,
    renderAt(t) {
      const k = Math.min(1, t / 3);
      applyPose(figs[0], { L_upperarm: [0, 0, T * k], R_upperarm: [0, 0, -T * k] });
      applyPose(figs[1], { L_shoulder: [0, 0, sh * k], R_shoulder: [0, 0, -sh * k], L_upperarm: [0, 0, (T - sh) * k], R_upperarm: [0, 0, -(T - sh) * k] });
      setTitle('arm raised 150°, new default weights', 'left: upper arm only · right: shoulder joint takes ' + sh + '°, upper arm ' + (T - sh) + '°');
      setCaption('');
      setStep('');
      const tg = new THREE.Vector3(0, 1.32, 0);
      camera.position.set(0.25, 1.55, 2.3);
      camera.lookAt(tg);
      renderer.render(scene, camera);
    },
  };
}

// ================================================================ launch ===
// The launch film (?video=L, any size via &w=&h=): a courtyard built from
// JSON commands, a race against headless Blender (bench/results/boat.json),
// a memory beat (bench-results board, extrude), a short range montage and
// an end card. Almost no text; every number is measured.
async function prepareL(clip = null) {
  const PORTRAIT = H > W;
  const DARK = new THREE.Color(0x0b0c0f);
  const SKY = new THREE.Color(0xcfdbe6);
  for (const id of ['title', 'step', 'cap', 'legend', 'panel', 'timer', 'bars', 'lbl-a', 'lbl-b']) $(id).style.display = 'none';
  setCaption = () => {};
  scene.remove(ground);
  const vmin = Math.min(W, H) / 100;
  const css = document.createElement('style');
  css.textContent = `
    .L { position: absolute; left: 0; right: 0; text-align: center; color: #f4f5f7; font-family: "DejaVu Sans", sans-serif; opacity: 0; pointer-events: none; }
    .L.dark { color: #15181d; }
    #L-json { top: 44%; font: 400 ${(PORTRAIT ? 3.2 : 3.6) * vmin}px "DejaVu Sans Mono", monospace; color: #e9ecf1; white-space: pre; }
    #L-json b { color: #ffc46b; font-weight: 400; }
    #L-big { top: 34%; font-size: ${19 * vmin}px; font-weight: 700; letter-spacing: -0.02em; }
    #L-sub { top: 59%; font-size: ${3.6 * vmin}px; font-weight: 300; color: #aab2bf; }
    #L-word { top: 12%; font-size: ${6 * vmin}px; font-weight: 700; letter-spacing: -0.01em; }
    #L-word small { display: block; font-size: ${2.6 * vmin}px; font-weight: 300; color: #8d96a3; margin-top: ${1 * vmin}px; letter-spacing: 0.02em; }
    .Ltag { position: absolute; transform: translate(-50%, 0); color: #f4f5f7; font: 600 ${3.0 * vmin}px "DejaVu Sans", sans-serif; text-align: center; opacity: 0; white-space: nowrap; }
    .Ltag .track { width: ${PORTRAIT ? 36 * vmin : 30 * vmin}px; height: ${0.7 * vmin}px; background: rgba(255,255,255,0.12); border-radius: 99px; margin: ${1.6 * vmin}px auto ${1.2 * vmin}px; overflow: hidden; }
    .Ltag .fill { height: 100%; width: 0; border-radius: 99px; }
    .Ltag .v { font: 400 ${3.2 * vmin}px "DejaVu Sans Mono", monospace; color: #c7ced8; height: ${4 * vmin}px; }
    #L-slow { bottom: ${PORTRAIT ? 3 : 6}%; font-size: ${1.9 * vmin}px; color: #6f7784; letter-spacing: 0.08em; }
    #L-mem { top: ${PORTRAIT ? 36 : 38}%; left: 12%; right: 12%; text-align: left; }
    #L-mem .row { margin: ${4 * vmin}px 0; }
    #L-mem .n { font-size: ${2.8 * vmin}px; font-weight: 600; margin-bottom: ${1.2 * vmin}px; }
    #L-mem .bar { height: ${3.2 * vmin}px; border-radius: ${0.6 * vmin}px; display: inline-block; vertical-align: middle; }
    #L-mem .v { display: inline-block; vertical-align: middle; margin-left: ${1.6 * vmin}px; font: 400 ${3 * vmin}px "DejaVu Sans Mono", monospace; color: #c7ced8; }
    #L-end { top: 38%; font-size: ${12 * vmin}px; font-weight: 700; letter-spacing: -0.03em; }
    #L-end small { display: block; font-size: ${2.6 * vmin}px; font-weight: 300; color: #9aa3b0; letter-spacing: 0.04em; margin-top: ${3 * vmin}px; line-height: 1.7; }
    #L-end .ai { display: block; margin-top: ${3.2 * vmin}px; font-size: ${2.0 * vmin}px; color: #7d8592; letter-spacing: 0.03em; }
    #L-fade { position: absolute; inset: 0; background: #0b0c0f; opacity: 0; }
  `;
  document.head.append(css);
  const mk = (id, cls = 'L') => { const d = document.createElement('div'); d.id = id; d.className = cls; document.body.append(d); return d; };
  const cmdEl = mk('L-cmd');
  const cmdCss = document.createElement('style');
  cmdCss.textContent = `#L-cmd { bottom: ${PORTRAIT ? 7 : 8}%; font: 400 ${(PORTRAIT ? 2.3 : 2.2) * vmin}px "DejaVu Sans Mono", monospace; color: #1d2733; }
    #L-cmd span { background: rgba(255,255,255,0.82); padding: ${0.8 * vmin}px ${1.6 * vmin}px; border-radius: ${0.8 * vmin}px; }
    #L-cmd b { color: #b3570a; font-weight: 600; }
    #L-cmd i { color: #6b7684; font-style: normal; }`;
  document.head.append(cmdCss);
  const el = { json: mk('L-json'), big: mk('L-big'), sub: mk('L-sub'), word: mk('L-word'), slow: mk('L-slow'), mem: mk('L-mem'), end: mk('L-end'), tagA: mk('L-tagA', 'Ltag'), tagB: mk('L-tagB', 'Ltag'), fade: mk('L-fade', '') };
  const show = (e, o) => { e.style.opacity = String(Math.max(0, Math.min(1, o))); };
  // Opacity of a beat [a, b) with fades in and out.
  const env = (t, a, b, fi = 0.5, fo = 0.5) => Math.min(smooth((t - a) / fi), 1 - smooth((t - (b - fo)) / fo));

  // ---- measured numbers -------------------------------------------------
  const bench = await (await fetch('/bench/results/boat.json')).json();
  const blGlb = new Uint8Array(await (await fetch('/bench/results/blender.glb')).arrayBuffer());
  const mfMs = bench.meshforge_in_process_ms.median;
  const blMs = bench.blender_in_script_ms.median;
  // Board blender-568f752 (boat run): extrude_faces, MiB.
  const MEM = { op: 'extrude', ours: 21.6, blender: 77.8 };
  // Geometric mean over every row of the board, rounded DOWN to a whole
  // number: pass it as &speed=N (and the board it came from as &board=...).
  const SPEED = { shown: Math.floor(+(params.get('speed') || 5.98)), geomean: +(params.get('speed') || 5.98), board: params.get('board') || 'bench-results/blender-a82648b/board.md (32 rows)' };

  // ---- the courtyard, built step by step ---------------------------------
  const s = meshforge.session({});
  const steps = [];
  let lastHash = new Map();
  let buildMs = 0;
  let nCmds = 0;
  for (const st of courtyardSteps) {
    const { dt } = timed(s, st.cmds, st.caption);
    buildMs += dt;
    nCmds += st.cmds.length;
    const objs = new Map();
    const changed = new Set();
    const born = new Set();
    for (const name of s.objects()) {
      const d = s.meshData(name);
      const h = hashData(d);
      if (!lastHash.has(name)) born.add(name);
      if (lastHash.get(name) !== h) changed.add(name);
      objs.set(name, { d, h });
    }
    lastHash = new Map([...objs].map(([n, o]) => [n, o.h]));
    steps.push({ caption: st.caption, ms: dt, objs, changed, born });
  }
  let yardTris = 0;
  for (const [, o] of steps[steps.length - 1].objs) yardTris += o.d.indices.length / 3;
  const yard = new THREE.Group();
  scene.add(yard);
  const cache = new Map(); // name|hash -> group
  const objFor = (name, o) => {
    const k = `${name}|${o.h}`;
    if (!cache.has(k)) {
      const g = makeObject(o.d);
      const box = new THREE.Box3().setFromObject(g.userData.mesh);
      g.userData.minY = box.min.y;
      cache.set(k, g);
    }
    return cache.get(k);
  };
  // Step k's state; objects born at step k grow up from their base over 0.55 s.
  const showStep = (k, u) => {
    for (const c of [...yard.children]) yard.remove(c);
    if (k < 0) return;
    const st = steps[k];
    for (const [name, o] of st.objs) {
      const g = objFor(name, o);
      const grow = st.born.has(name) ? smooth(u / Math.min(0.55, STEP * 0.9)) : 1;
      const sy = 0.02 + 0.98 * grow;
      g.scale.set(1, sy, 1);
      g.position.set(0, g.userData.minY * (1 - sy), 0);
      const fl = st.changed.has(name) ? Math.max(0, 1 - u / 0.9) * 0.3 : 0;
      for (const m of g.userData.mesh.material) m.emissiveIntensity = fl;
      g.visible = true;
      yard.add(g);
    }
  };
  // Moving copy of the machine for the reveal and the montage.
  const final = steps[steps.length - 1].objs;
  const axisVec = { x: new THREE.Vector3(1, 0, 0), y: new THREE.Vector3(0, 1, 0), z: new THREE.Vector3(0, 0, 1) };
  const rigOf = (pivotsDef, meshes) => {
    const root = new THREE.Group();
    const piv = new Map();
    for (const [name, p] of Object.entries(pivotsDef)) {
      const g = new THREE.Group();
      g.position.fromArray(p.at);
      piv.set(name, { g, p });
    }
    for (const [name, { g, p }] of piv) {
      const parent = p.parent ? piv.get(p.parent) : null;
      if (parent) {
        parent.g.add(g);
        g.position.sub(new THREE.Vector3().fromArray(parent.p.at));
      } else root.add(g);
      const obj = makeObject(meshes.get(name));
      obj.children[1].visible = false;
      obj.position.fromArray(p.at).negate();
      g.add(obj);
    }
    for (const [name, d] of meshes) {
      if (piv.has(name)) continue;
      const obj = makeObject(d);
      obj.children[1].visible = false;
      root.add(obj);
    }
    const move = (t) => {
      const set = (name, rad) => { const { g, p } = piv.get(name); g.quaternion.setFromAxisAngle(axisVec[p.axis], rad); };
      const w = smooth(Math.min(1, t / 1.2));
      set('turret', w * Math.sin(t * 0.6) * 0.9);
      set('upper', w * Math.sin(t * 0.8 + 0.5) * 0.3);
      set('fore', w * Math.sin(t * 1.0) * 0.55);
      set('hand', t * 1.5 * w);
      set('gearA', t * 0.9);
      set('gearB', -t * 0.9 * (24 / 15) + Math.PI / 15);
    };
    return { root, move };
  };
  const yardMachine = new Map(machineObjects.map((n) => [n, final.get(n).d]));
  const yardRig = rigOf(launchPivots, yardMachine);
  yardRig.root.visible = false;
  scene.add(yardRig.root);

  // ---- the race: the machine of video 5 / bench, ours vs Blender's ------
  const sm = meshforge.session({});
  for (const st of machineSteps) check(sm.apply(st.cmds), st.caption);
  const race = new THREE.Group();
  const mfM = new THREE.Group();
  const objStep = { base: 1, turret: 2, upper: 3, fore: 5, hand: 6, gearA: 7, gearB: 8, frame: 9 };
  const mfParts = new Map();
  for (const n of sm.objects()) {
    const o = makeObject(sm.meshData(n));
    o.children[1].visible = false;
    mfM.add(o);
    mfParts.set(n, o);
  }
  const bl = await loadGlb(blGlb);
  const blParts = new Map();
  bl.root.traverse((o) => { if (objStep[o.name] !== undefined && !blParts.has(o.name)) blParts.set(o.name, o); });
  const cumEnd = (stepsMs) => { let c = 0; return stepsMs.map((x) => (c += x.median_ms)); };
  const mfEnd = cumEnd(bench.meshforge_in_process_ms.steps).map((x) => (x * mfMs) / cumEnd(bench.meshforge_in_process_ms.steps).at(-1));
  const blEnd = cumEnd(bench.blender_in_script_ms.steps).map((x) => (x * blMs) / cumEnd(bench.blender_in_script_ms.steps).at(-1));
  const machineCenter = new THREE.Vector3(1.0, 0, -0.04);
  const SEP = PORTRAIT ? 2.35 : 2.25;
  if (PORTRAIT) {
    // Side by side on one floor, closer together.
    mfM.position.set(-1.55 - machineCenter.x, 0, 0);
    bl.root.position.set(1.55 - machineCenter.x, 0, 0);
  } else {
    mfM.position.set(-SEP - machineCenter.x, 0, 0);
    bl.root.position.set(SEP - machineCenter.x, 0, 0);
  }
  race.add(mfM, bl.root);
  // A floor under both machines (y = 0, where both bases stand) that only
  // catches their shadows, so nothing hangs in the dark.
  const raceFloor = new THREE.Mesh(new THREE.PlaneGeometry(40, 40), new THREE.ShadowMaterial({ opacity: 0.45 }));
  raceFloor.rotation.x = -Math.PI / 2;
  raceFloor.receiveShadow = true;
  race.add(raceFloor);
  const anchorX = (g) => g.position.x + machineCenter.x;
  const anchorZ = -0.1;
  // A soft pool of light floor under each machine.
  const pool = new THREE.Mesh(new THREE.CircleGeometry(1, 64), new THREE.MeshStandardMaterial({ color: 0x1c2028, roughness: 1, transparent: true, opacity: 0.85 }));
  for (const g of [mfM, bl.root]) {
    const d = pool.clone();
    d.rotation.x = -Math.PI / 2;
    d.scale.set(PORTRAIT ? 1.6 : 1.9, PORTRAIT ? 1.1 : 1.2, 1);
    d.position.set(anchorX(g), 0.001, anchorZ);
    d.receiveShadow = true;
    race.add(d);
  }
  race.visible = false;
  scene.add(race);
  const SLOW = 20;
  const raceAt = (x) => {
    for (const [n, o] of mfParts) o.visible = objStep[n] !== undefined && mfEnd[objStep[n]] <= x;
    for (const [n, o] of blParts) o.visible = blEnd[objStep[n]] <= x;
  };
  const tagHTML = (name, color) => `${name}<div class="track"><div class="fill" style="background:${color}"></div></div><div class="v"></div>`;
  el.tagA.innerHTML = tagHTML('meshforge', '#ffb347');
  el.tagB.innerHTML = tagHTML('Blender', '#6f9cf5');
  const fmtMs = (x) => `${Math.round(x)} ms`;

  // ---- humanoid for the montage: skinned mannequin, posed ---------------
  const sh = meshforge.session({});
  for (const st of figureSteps) check(sh.apply(st.cmds), st.caption);
  check(sh.apply({ op: 'create_skeleton', name: 'rig', joints: figureJoints }), 'skeleton');
  const solids = figureObjects.filter((o) => o !== 'collar' && o !== 'buttons');
  check(sh.apply([
    ...solids.map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })),
    { op: 'transfer_weights', object: 'collar', from: 'shirt' },
    { op: 'transfer_weights', object: 'buttons', from: 'shirt' },
  ]), 'weights');
  const fig = await loadGlb(sh.exportGlb(figureObjects));
  const figBones = bonesByName(fig.root);
  const figGroup = new THREE.Group();
  figGroup.add(fig.root);
  const pedestal = new THREE.Mesh(new THREE.CylinderGeometry(0.55, 0.55, 0.04, 64), new THREE.MeshStandardMaterial({ color: 0x23272f, roughness: 0.9 }));
  pedestal.position.y = -0.02;
  pedestal.receiveShadow = true;
  figGroup.add(pedestal);
  figGroup.visible = false;
  scene.add(figGroup);
  const figBeats = [
    { dur: 0.5, pose: {} },
    { dur: 1.3, pose: { L_upperarm: [0, 0, 80], R_upperarm: [0, 0, -80], L_shoulder: [0, 0, 10], R_shoulder: [0, 0, -10] } },
    { dur: 1.4, pose: { spine: [0, 0, 12], chest: [0, 0, 10], R_upperarm: [0, 0, -150], R_forearm: [0, 0, -30], L_upperarm: [0, 0, 20], head: [0, 0, -8] } },
    { dur: 1.0, pose: { L_thigh: [-60, 0, 0], L_shin: [75, 0, 0], L_foot: [-10, 0, 0], R_upperarm: [-40, 0, -10], L_upperarm: [35, 0, 10] } },
  ];

  // ---- island for the montage -------------------------------------------
  const si = meshforge.session({});
  for (const st of sceneSteps) check(si.apply(st.cmds), st.caption);
  const island = new THREE.Group();
  for (const n of si.objects()) {
    const o = makeObject(si.meshData(n));
    o.children[1].visible = false;
    island.add(o);
  }
  island.visible = false;
  scene.add(island);

  // ---- audit: meshforge's own contact lint on every built scene ----------
  const audit = {};
  if (params.get('audit')) {
    const lint = (sess, ground, tol = 0.005) => {
      const r = sess.apply({ op: 'check_contacts', ground, tolerance: tol, limit: 1024 });
      if (!r.ok) return { error: r.error };
      const c = r.result?.contacts ?? r.results?.[0]?.contacts ?? r.result ?? r;
      return { floating: c.floating, intersecting_count: c.intersecting, contact_count: c.contact, gap_count: c.gap, ground: c.ground };
    };
    audit.courtyard = lint(s, 'lawn');
    audit.race_machine = lint(sm, undefined);
    audit.figure = lint(sh, undefined);
    audit.island = lint(si, 'island');
    const minY = (o) => new THREE.Box3().setFromObject(o).min.y;
    audit.race_min_y = { meshforge: +(minY(mfM) - mfM.position.y).toFixed(4), blender: +(minY(bl.root) - bl.root.position.y).toFixed(4) };
  }

  // One short line per batch: its main command, scalars only, and how many
  // more commands the batch holds.
  const MINOR = new Set(['set_material', 'select', 'transform', 'delete_object', 'join', 'place', 'duplicate']);
  const shortCmd = (cmds) => {
    const main = cmds.find((c) => !MINOR.has(c.op)) || cmds[0];
    const parts = Object.entries(main).map(([k, v]) => {
      const val = typeof v === 'object' ? (Array.isArray(v) ? '[\u2026]' : '{\u2026}') : JSON.stringify(typeof v === 'number' ? +v.toFixed(3) : v);
      return k === 'op' ? `"op": <b>${val}</b>` : `"${k}": ${val}`;
    });
    const more = cmds.length - 1;
    return `<span>{ ${parts.join(', ')} }${more ? ` <i>+${more}</i>` : ''}</span>`;
  };
  const shortLines = courtyardSteps.map((st) => shortCmd(st.cmds));

  // ---- timeline ----------------------------------------------------------
  const STEP = +(params.get('step') || 1.15);
  const T = { open: 0, build: 4.0 };
  T.reveal = T.build + STEP * steps.length;
  T.race = T.reveal + +(params.get('reveal') || 6.5);
  T.run = T.race + 1.2;
  T.six = T.race + 8.6;
  T.mem = T.six + 4.2;
  T.mont = T.mem + 5.2;
  T.mA = T.mont;
  T.mB = T.mont + 2.6;
  T.mC = T.mont + 5.2;
  T.end = T.mont + 7.8;
  T.done = T.end + 4.6;
  const jsonText = '{ "op": "revolve", "name": "hills", "segments": 64 }';
  const jsonHTML = (n) => {
    const s1 = jsonText.slice(0, n).replace(/&/g, '&amp;').replace(/</g, '&lt;');
    return s1.replace(/("op": )("[a-z]*"?)/, '$1<b>$2</b>') + (n < jsonText.length ? '<span style="opacity:.6">|</span>' : '');
  };
  const zoom = PORTRAIT ? 0.6 : 1;
  const setSun = (box, pos) => {
    Object.assign(sun.shadow.camera, box);
    sun.shadow.camera.updateProjectionMatrix();
    sun.position.set(...pos);
  };
  const project = (v) => { const p = v.clone().project(camera); return [(p.x * 0.5 + 0.5) * W, (-p.y * 0.5 + 0.5) * H]; };
  const lookFrom = (pos, tgt) => { camera.position.copy(pos); camera.lookAt(tgt); camera.updateMatrixWorld(); };
  const sph = (a, r, h, tgt) => new THREE.Vector3(tgt.x + Math.sin(a) * r, h, tgt.z + Math.cos(a) * r);

  const CLIP = clip === 'world';
  const full = {
    duration: T.done,
    segments: { six: T.six },
    audit,
    beats: Object.fromEntries(Object.entries(T).map(([k, v]) => [k, +v.toFixed(2)])),
    times: { courtyard_ms: +buildMs.toFixed(2), courtyard_commands: nCmds, courtyard_steps: steps.length, courtyard_tris: yardTris, steps: steps.map((x) => ({ step: x.caption, ms: +x.ms.toFixed(2) })) },
    shown_numbers: { race: { meshforge_ms: mfMs, blender_ms: blMs, source: 'bench/results/boat.json (boat xlarge, medians of 15)', slowed: SLOW }, speed: { text: `${SPEED.shown}x`, board: SPEED.board, geomean: SPEED.geomean }, memory: { ...MEM, unit: 'MiB', board: 'bench-results/blender-568f752/board.md extrude_faces' } },
    renderAt(t) {
      for (const k of ['json', 'big', 'sub', 'word', 'slow', 'mem', 'end', 'tagA', 'tagB']) show(el[k], 0);
      show(cmdEl, 0);
      yard.visible = false;
      yardRig.root.visible = false;
      race.visible = false;
      figGroup.visible = false;
      island.visible = false;
      scene.fog = null;
      scene.background = DARK;
      camera.zoom = zoom;
      wireMat.opacity = 0;
      let fade = 0;
      if (t < T.build) {
        // Words.
        const n = Math.round(Math.min(1, Math.max(0, (t - 0.5) / 1.9)) * jsonText.length);
        el.json.innerHTML = jsonHTML(n);
        show(el.json, env(t, 0.2, T.build - 0.1, 0.3, 0.7));
        camera.position.set(0, 0, 10);
        camera.lookAt(0, 0, 0);
      } else if (t < T.race) {
        // Build, then reveal.
        yard.visible = true;
        scene.background = SKY;
        scene.fog = new THREE.Fog(SKY, 22, 48);
        setSun({ left: -9, right: 9, top: 9, bottom: -9, near: 1, far: 40 }, [7, 13, 8]);
        fade = 1 - smooth((t - T.build) / 0.8);
        const tgtB = new THREE.Vector3(0, 0.8, -1.2);
        if (t < T.reveal) {
          const k = Math.floor((t - T.build) / STEP);
          showStep(k, t - T.build - k * STEP);
          wireMat.opacity = 0.14;
          if (CLIP) { cmdEl.innerHTML = shortLines[k]; show(cmdEl, Math.min(smooth((t - T.build - k * STEP) / 0.25), 1)); }
          const u = (t - T.build) / (T.reveal - T.build);
          lookFrom(sph(0.55 - u * 0.75, 17 - u * 3.5, 8.2 - u * 2.2, tgtB), tgtB);
        } else {
          const u = (t - T.reveal) / (T.race - T.reveal);
          showStep(steps.length - 1, 99);
          for (const n of machineObjects) for (const [k2, g] of cache) if (k2.startsWith(n + '|')) g.visible = false;
          yardRig.root.visible = true;
          yardRig.move(t - T.reveal);
          wireMat.opacity = 0.14 * (1 - smooth(u / 0.25));
          const e = smooth(u);
          const tg = new THREE.Vector3(-0.2 * e, 0.8 + 0.1 * e, -1.2 + 0.6 * e);
          // The world clip ends on a slow crane up and out, so its words sit over sky and hills.
          const c = CLIP ? smooth((t - (T.race - 4.8)) / 1.9) : 0;
          tg.y += (-0.6 - tg.y) * c;
          tg.z += (0.6 - tg.z) * c;
          lookFrom(sph(-0.2 - e * 0.4, (13.5 - e * 5.0) * (1 - c) + 15 * c, (6.0 - e * 4.0) * (1 - c) + 14 * c, tg), tg);
          fade = smooth((t - (T.race - 0.5)) / 0.5);
        }
      } else if (t < T.six) {
        // The race.
        race.visible = true;
        setSun({ left: -6, right: 6, top: 6, bottom: -6, near: 1, far: 30 }, [3, 8, 6]);
        const x = Math.max(0, ((t - T.run) * 1000) / SLOW);
        raceAt(t < T.run ? -1 : x);
        const tg = PORTRAIT ? new THREE.Vector3(0, 0.35, 0) : new THREE.Vector3(0, 0.5, 0);
        const a = 0.07 * Math.sin((t - T.race) * 0.3);
        lookFrom(sph(a, 7.6, PORTRAIT ? 2.6 : 2.0, tg), tg);
        camera.zoom = PORTRAIT ? 0.42 : 1;
        camera.updateProjectionMatrix();
        const o = env(t, T.race + 0.3, T.six, 0.6, 0.5);
        const place = (tag, grp, end, total) => {
          const anchor = new THREE.Vector3(anchorX(grp), -0.1, 0);
          const [px, py] = project(anchor);
          tag.style.left = `${px}px`;
          tag.style.top = `${py + vmin * 1.5}px`;
          const f = Math.min(1, x / total);
          tag.querySelector('.fill').style.width = `${f * 100}%`;
          tag.querySelector('.v').textContent = t >= T.run && x >= total ? fmtMs(total) : '';
          show(tag, o);
          return end;
        };
        place(el.tagA, mfM, mfEnd, mfMs);
        place(el.tagB, bl.root, blEnd, blMs);
        el.slow.textContent = `SLOWED ${SLOW}×`;
        show(el.slow, o * 0.9);
        fade = 1 - smooth((t - T.race) / 0.5);
      } else if (t < T.mem) {
        el.big.textContent = `${SPEED.shown}\u00d7`;
        el.sub.textContent = 'faster than Blender, on average';
        show(el.big, env(t, T.six + 0.1, T.mem, 0.6, 0.5));
        show(el.sub, env(t, T.six + 0.5, T.mem, 0.6, 0.5));
      } else if (t < T.mont) {
        const u = smooth((t - T.mem - 0.4) / 1.3);
        const maxW = (PORTRAIT ? 0.6 : 0.62) * W;
        const bar = (v, c) => `<span class="bar" style="width:${Math.max(4, (v / MEM.blender) * maxW * u)}px;background:${c}"></span>`;
        el.word.innerHTML = `Memory<small>${MEM.op}</small>`;
        el.mem.innerHTML = `<div class="row"><div class="n">meshforge</div>${bar(MEM.ours, '#ffb347')}<span class="v" style="opacity:${u}">${Math.round(MEM.ours)} MiB</span></div>`
          + `<div class="row"><div class="n">Blender</div>${bar(MEM.blender, '#6f9cf5')}<span class="v" style="opacity:${u}">${Math.round(MEM.blender)} MiB</span></div>`;
        const o = env(t, T.mem + 0.1, T.mont, 0.5, 0.5);
        show(el.word, o);
        show(el.mem, o);
      } else if (t < T.end) {
        if (t < T.mB) {
          // The robot arm in the courtyard, close.
          yard.visible = true;
          showStep(steps.length - 1, 99);
          for (const n of machineObjects) for (const [k2, g] of cache) if (k2.startsWith(n + '|')) g.visible = false;
          yardRig.root.visible = true;
          yardRig.move(t - T.mA + 3);
          scene.background = SKY;
          scene.fog = new THREE.Fog(SKY, 22, 48);
          setSun({ left: -9, right: 9, top: 9, bottom: -9, near: 1, far: 40 }, [7, 13, 8]);
          const u = (t - T.mA) / (T.mB - T.mA);
          const tg = new THREE.Vector3(MACHINE_AT_X + 0.8, 0.85, -0.6);
          lookFrom(sph(-0.15 - u * 0.25, (PORTRAIT ? 4.8 : 4.2) - u * 0.4, 1.5, tg), tg);
          camera.zoom = 1;
          fade = 1 - smooth((t - T.mA) / 0.4);
        } else if (t < T.mC) {
          figGroup.visible = true;
          scene.background = new THREE.Color(0x15181e);
          setSun({ left: -1.5, right: 1.5, top: 2.2, bottom: -0.5, near: 0.5, far: 12 }, [2.2, 4.5, 3.2]);
          applyPose(figBones, poseAt(figBeats, t - T.mB).pose);
          const tg = new THREE.Vector3(0, 0.95, 0);
          lookFrom(sph(-0.35 + (t - T.mB) * 0.08, PORTRAIT ? 4.4 : 4.6, 1.3, tg), tg);
          camera.zoom = 1;
        } else {
          island.visible = true;
          scene.background = new THREE.Color(0x9cc3e0);
          scene.fog = new THREE.Fog(0x9cc3e0, 12, 30);
          setSun({ left: -4, right: 4, top: 4, bottom: -4, near: 0.5, far: 20 }, [4, 7, 3]);
          const u = (t - T.mC) / (T.end - T.mC);
          const tg = new THREE.Vector3(-0.4, 0.4, 0.4);
          lookFrom(sph(1.4 + u * 0.35, PORTRAIT ? 9.5 : 8.0, 3.6 - u * 0.6, tg), tg);
          camera.zoom = PORTRAIT ? 0.8 : 1;
          fade = smooth((t - (T.end - 0.5)) / 0.5);
        }
      } else {
        el.end.innerHTML = 'meshforge<small>Rust · WebAssembly · MIT / Apache-2.0<br>github.com/PartiiGames/meshforge<span class="ai">Voice: AI-generated (ElevenLabs)</span></small>';
        show(el.end, env(t, T.end + 0.3, T.done + 1, 0.8, 0.5));
        fade = smooth((t - (T.done - 0.6)) / 0.6) * 0;
      }
      camera.updateProjectionMatrix();
      show(el.fade, fade);
      renderer.render(scene, camera);
    },
  };
  if (!CLIP) return full;
  // The world-build clip: the build with its command lines, then the reveal.
  return {
    ...full,
    duration: T.race - T.build - 0.2,
    segments: {},
    renderAt: (t) => full.renderAt(t + T.build),
  };
}
const MACHINE_AT_X = 0.9;

// ================================================================= beats ===
// Separate clips for the launch film (?video=B&beat=NAME, any &w=&h=):
// robot / mannequin (bones, weights, bending), action beats against the
// 568f752 board, footprint, an intro card, and the world build (prepareL).
// Everything stands on the floor (y = 0); numbers are the board's strings.
const BOARD_568 = {
  boolean_difference: { ours_ms: '20.1', bl_ms: '497', ours_mib: '17.9', bl_mib: '75.6' },
  subdivide_cc_sphere64_l3: { ours_ms: '2.255', bl_ms: '89.8', ours_mib: '15.6', bl_mib: '73.6' },
  gltf_export: { ours_ms: '89.3', bl_ms: '783', ours_mib: '192', bl_mib: '759' },
  bevel_s2: { ours_ms: '5.739', bl_ms: '25.3', ours_mib: '8.258', bl_mib: '29.3' },
};
const FOOT_568 = { install: { ours: 11.31, bl: 1139.9 }, idle_rss: { ours: 4.5, bl: 274.8 } };

const robotMat = {
  white: [0.86, 0.87, 0.89], rubber: [0.07, 0.075, 0.085], orange: [0.92, 0.42, 0.06], grey: [0.32, 0.34, 0.38], cyan: [0.15, 0.75, 0.9],
};
const rm = (object, name) => ({ op: 'set_material', object, name, color: robotMat[name], roughness: name === 'rubber' ? 0.75 : 0.4, metallic: name === 'grey' ? 0.5 : 0 });
const bev = (object, w = 0.02, seg = 2) => ({ op: 'bevel', object, select: { all: true }, width: w, segments: seg });
const mir = (object) => ({ op: 'mirror', object, axis: 'x' });
// A robot on the mannequin's joint layout (figureJoints): ribbed rubber
// sleeves through the knees, hips, waist and arms so they bend, white shells.
const robotSteps = [
  { op: 'pipe', name: 'legs', path: [[0.095, 0.1, 0], [0.095, 0.5, 0], [0.095, 0.93, 0]], radius: 0.05, segments: 16, smooth: 8 }, rm('legs', 'rubber'), mir('legs'),
  { op: 'create_primitive', kind: 'cube', name: 'thighs', size: [0.13, 0.26, 0.14], center: [0.095, 0.74, 0] }, bev('thighs'), rm('thighs', 'white'), mir('thighs'),
  { op: 'create_primitive', kind: 'cube', name: 'shins', size: [0.12, 0.27, 0.13], center: [0.095, 0.29, 0] }, bev('shins'), rm('shins', 'white'), mir('shins'),
  { op: 'create_primitive', kind: 'uv_sphere', name: 'knees', radius: 0.058, segments: 18, rings: 10, center: [0.095, 0.5, 0.01] }, rm('knees', 'orange'), mir('knees'),
  { op: 'create_primitive', kind: 'cube', name: 'feet', size: [0.13, 0.07, 0.24], center: [0.095, 0.035, 0.03] }, bev('feet', 0.02), rm('feet', 'grey'), mir('feet'),
  { op: 'create_primitive', kind: 'cube', name: 'pelvis', size: [0.3, 0.14, 0.18], center: [0, 0.97, 0] }, bev('pelvis', 0.03), rm('pelvis', 'grey'),
  { op: 'pipe', name: 'waist', path: [[0, 0.98, 0], [0, 1.08, 0], [0, 1.14, 0]], radius: 0.085, segments: 16, smooth: 4 }, rm('waist', 'rubber'),
  { op: 'create_primitive', kind: 'cube', name: 'torso', size: [0.38, 0.34, 0.22], center: [0, 1.25, 0] }, bev('torso', 0.045, 3), rm('torso', 'white'),
  { op: 'create_primitive', kind: 'cylinder', name: 'lamp', radius: 0.04, height: 0.03, segments: 20, center: [0, 1.28, 0.11] },
  { op: 'transform', object: 'lamp', target: 'object', rotate_deg: [90, 0, 0] }, rm('lamp', 'cyan'),
  { op: 'create_primitive', kind: 'uv_sphere', name: 'shoulders', radius: 0.065, segments: 18, rings: 10, center: [0.2, 1.335, 0] }, rm('shoulders', 'orange'), mir('shoulders'),
  { op: 'pipe', name: 'arms', path: [[0.2, 1.335, 0], [0.3, 1.1, 0], [0.385, 0.88, 0.02]], radius: 0.036, segments: 12, smooth: 8 }, rm('arms', 'rubber'), mir('arms'),
  { op: 'create_primitive', kind: 'cube', name: 'hands', size: [0.07, 0.11, 0.05], center: [0.41, 0.81, 0.025] }, bev('hands', 0.015), rm('hands', 'grey'), mir('hands'),
  { op: 'create_primitive', kind: 'cylinder', name: 'neck', radius: 0.04, height: 0.12, segments: 16, center: [0, 1.46, 0] }, rm('neck', 'rubber'),
  { op: 'create_primitive', kind: 'cube', name: 'head', size: [0.22, 0.18, 0.2], center: [0, 1.6, 0] }, bev('head', 0.045, 3), rm('head', 'white'),
  { op: 'create_primitive', kind: 'cube', name: 'visor', size: [0.16, 0.05, 0.03], center: [0, 1.62, 0.095] }, rm('visor', 'cyan'),
];
const robotObjects = ['legs', 'thighs', 'shins', 'knees', 'feet', 'pelvis', 'waist', 'torso', 'lamp', 'shoulders', 'arms', 'hands', 'neck', 'head', 'visor'];

function studio({ fogNear = 7, fogFar = 16 } = {}) {
  scene.background = new THREE.Color(0x0b0c0f);
  scene.fog = new THREE.Fog(0x0b0c0f, fogNear, fogFar);
  ground.visible = false;
  const floor = new THREE.Mesh(new THREE.PlaneGeometry(60, 60), new THREE.MeshStandardMaterial({ color: 0x171a20, roughness: 1 }));
  floor.rotation.x = -Math.PI / 2;
  floor.receiveShadow = true;
  scene.add(floor);
  return floor;
}
function beatCss(vmin) {
  const css = document.createElement('style');
  css.textContent = `
    .B { position: absolute; left: 0; right: 0; text-align: center; color: #f4f5f7; font-family: "DejaVu Sans", sans-serif; opacity: 0; }
    #B-word { top: 8%; font-size: ${5.2 * vmin}px; font-weight: 700; letter-spacing: -0.01em; }
    #B-cmd { top: 6%; font: 400 ${2.4 * vmin}px "DejaVu Sans Mono", monospace; color: #dfe5ec; }
    #B-cmd span { background: rgba(11,12,15,0.85); padding: ${0.9 * vmin}px ${1.8 * vmin}px; border-radius: ${0.8 * vmin}px; }
    #B-cmd b { color: #ffc46b; font-weight: 400; }
    #B-bars { bottom: 4%; left: 8%; right: 8%; text-align: left; background: rgba(11,12,15,0.72); padding: ${0.6 * vmin}px ${2 * vmin}px ${1.6 * vmin}px; border-radius: ${1 * vmin}px; }
    #B-bars.foot .bar { height: ${3.2 * vmin}px; }
    #B-bars.foot .n, #B-bars.foot .v { font-size: ${3 * vmin}px; }
    #B-bars.foot .n { width: ${20 * vmin}px; }
    #B-bars .grp { margin-top: ${2.6 * vmin}px; }
    #B-bars .h { font-size: ${2.2 * vmin}px; color: #8d96a3; letter-spacing: 0.08em; text-transform: uppercase; margin-bottom: ${0.8 * vmin}px; }
    #B-bars .row { display: flex; align-items: center; margin: ${0.7 * vmin}px 0; }
    #B-bars .n { width: ${15 * vmin}px; font-size: ${2.3 * vmin}px; font-weight: 600; }
    #B-bars .bar { height: ${1.9 * vmin}px; border-radius: ${0.5 * vmin}px; }
    #B-bars .v { margin-left: ${1.4 * vmin}px; font: 400 ${2.3 * vmin}px "DejaVu Sans Mono", monospace; color: #c7ced8; white-space: nowrap; }
    #B-big { top: 40%; font-size: ${8 * vmin}px; font-weight: 700; letter-spacing: -0.02em; }
    #B-big small { display: block; font-size: ${3 * vmin}px; font-weight: 300; color: #9aa3b0; margin-top: ${2 * vmin}px; }
  `;
  document.head.append(css);
  const mk = (id) => { const d = document.createElement('div'); d.id = id; d.className = 'B'; document.body.append(d); return d; };
  return { word: mk('B-word'), cmd: mk('B-cmd'), bars: mk('B-bars'), big: mk('B-big') };
}
const op1 = (o) => o; // keep JSON as written
const fmtCmdHTML = (c) => {
  const parts = Object.entries(c).map(([k, v]) => (k === 'op' ? `"op": <b>"${v}"</b>` : `"${k}": ${JSON.stringify(v)}`));
  return `{ ${parts.join(', ')} }`;
};

// Bones, weights, bending: one skinned model on the floor.
async function rigBeat(cmds, objects, small, heatBone, label) {
  const PORTRAIT = H > W;
  const vmin = Math.min(W, H) / 100;
  for (const id of ['title', 'step', 'cap', 'legend', 'panel', 'timer', 'bars', 'lbl-a', 'lbl-b']) $(id).style.display = 'none';
  const el = beatCss(vmin);
  studio({ fogNear: 6, fogFar: 14 });
  const s = meshforge.session({});
  check(s.apply(cmds), 'build');
  // Stand it on the floor with meshforge's place (a temporary floor slab).
  const feet = objects.includes('shoes') ? 'shoes' : 'feet';
  check(s.apply([
    { op: 'create_primitive', kind: 'cube', name: 'floor', size: [6, 0.2, 6], center: [0, -0.1, 0] },
    { op: 'place', object: feet, on: 'floor', with: objects.filter((o) => o !== feet) },
  ]), 'place');
  const lint = s.apply({ op: 'check_contacts', ground: 'floor', tolerance: 0.002 });
  check(s.apply({ op: 'delete_object', object: 'floor' }), 'floor');
  const sk = timed(s, { op: 'create_skeleton', name: 'rig', joints: figureJoints }, 'skeleton');
  const solids = objects.filter((o) => !small[o]);
  const aw = timed(s, [
    ...solids.map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })),
    ...Object.entries(small).map(([o, from]) => ({ op: 'transfer_weights', object: o, from })),
  ], 'weights');
  const { root, skinned } = await loadGlb(s.exportGlb(objects));
  scene.add(root);
  const bones = bonesByName(root);
  const normalMats = skinned.map((m) => m.material);
  const heat = heatMaterials(skinned, heatBone);
  const ghost = skinned.map((m) => { const g = m.material.clone(); g.transparent = true; g.opacity = 0.22; g.depthWrite = false; return g; });
  // Bone sticks.
  const stickMat = new THREE.MeshBasicMaterial({ color: 0xffc46b, depthTest: false, transparent: true });
  const jointMat = new THREE.MeshBasicMaterial({ color: 0xffffff, depthTest: false, transparent: true });
  const sticks = [];
  const skelGroup = new THREE.Group();
  for (const list of bones.values()) {
    const b = list[0];
    const sph = new THREE.Mesh(new THREE.SphereGeometry(0.014, 12, 8), jointMat);
    sph.renderOrder = 11;
    skelGroup.add(sph);
    const stick = b.parent?.isBone ? new THREE.Mesh(new THREE.CylinderGeometry(0.007, 0.007, 1, 8), stickMat) : null;
    if (stick) { stick.renderOrder = 10; skelGroup.add(stick); }
    sticks.push({ b, sph, stick });
  }
  scene.add(skelGroup);
  const va = new THREE.Vector3();
  const vb = new THREE.Vector3();
  const up = new THREE.Vector3(0, 1, 0);
  const updateSticks = (o) => {
    skelGroup.visible = o > 0.01;
    stickMat.opacity = o;
    jointMat.opacity = o;
    root.updateMatrixWorld(true);
    for (const { b, sph, stick } of sticks) {
      b.getWorldPosition(va);
      sph.position.copy(va);
      if (stick) {
        b.parent.getWorldPosition(vb);
        stick.position.copy(va).add(vb).multiplyScalar(0.5);
        const d = new THREE.Vector3().subVectors(va, vb);
        stick.scale.set(1, Math.max(1e-4, d.length()), 1);
        stick.quaternion.setFromUnitVectors(up, d.normalize());
      }
    }
  };
  const heatBeats = [
    { dur: 0.8, pose: {} },
    { dur: 1.7, pose: { L_upperarm: [0, 0, 70] } },
    { dur: 1.9, pose: { L_upperarm: [-55, 0, 25], L_forearm: [-85, 0, 0] } },
    { dur: 1.0, pose: {} },
  ];
  const poseBeats = [
    { dur: 0.5, pose: {} },
    { dur: 2.3, pose: { L_upperarm: [0, 0, 80], R_upperarm: [0, 0, -80], L_shoulder: [0, 0, 10], R_shoulder: [0, 0, -10] } },
    { dur: 2.3, pose: { spine: [0, 0, 12], chest: [0, 0, 10], R_upperarm: [0, 0, -150], R_forearm: [0, 0, -30], L_upperarm: [0, 0, 20], head: [0, 0, -8] } },
    { dur: 2.3, pose: { L_thigh: [-60, 0, 0], L_shin: [75, 0, 0], L_foot: [-10, 0, 0], R_upperarm: [-40, 0, -10], L_upperarm: [35, 0, 10] } },
    { dur: 2.4, pose: { spine: [0, 18, 0], chest: [0, 18, 0], neck: [0, 12, 0], head: [6, 12, 0], L_upperarm: [-30, 0, 25], R_upperarm: [-30, 0, -25], L_forearm: [-100, 0, 0], R_forearm: [-100, 0, 0] } },
  ];
  const T = { rest: 0, bones: 2.6, weights: 5.6 };
  T.pose = T.weights + heatBeats.reduce((a, b) => a + b.dur, 0);
  T.end = T.pose + poseBeats.reduce((a, b) => a + b.dur, 0);
  const tg = new THREE.Vector3(0, 0.88, 0);
  const env = (t, a, b, fi = 0.4, fo = 0.4) => Math.min(smooth((t - a) / fi), 1 - smooth((t - (b - fo)) / fo));
  Object.assign(sun.shadow.camera, { left: -1.5, right: 1.5, top: 2.2, bottom: -0.5, near: 0.5, far: 12 });
  sun.shadow.camera.updateProjectionMatrix();
  return {
    duration: T.end,
    beats: T,
    times: { skeleton_ms: +sk.dt.toFixed(2), weights_ms: +aw.dt.toFixed(2), contacts: lint.ok ? (lint.result?.contacts?.floating ?? []).length : lint.error, label },
    renderAt(t) {
      let mats = normalMats;
      let stick = 0;
      let pose = {};
      let word = '';
      let wo = 0;
      if (t < T.bones) {
        word = '';
      } else if (t < T.weights) {
        stick = smooth((t - T.bones) / 0.6) * (1 - smooth((t - (T.weights - 0.4)) / 0.4));
        mats = ghost;
        word = 'Bones';
        wo = env(t, T.bones, T.weights);
      } else if (t < T.pose) {
        mats = heat;
        pose = poseAt(heatBeats, t - T.weights).pose;
        word = 'Weights';
        wo = env(t, T.weights, T.pose);
      } else {
        pose = poseAt(poseBeats, t - T.pose).pose;
        word = 'Motion';
        wo = env(t, T.pose, T.pose + 2.2);
      }
      skinned.forEach((m, i) => { m.material = mats[i]; });
      applyPose(bones, pose);
      updateSticks(stick);
      el.word.textContent = word;
      el.word.style.opacity = String(wo);
      const a = -0.45 + t * 0.045;
      camera.zoom = PORTRAIT ? 0.78 : 1;
      camera.updateProjectionMatrix();
      orbit(a, PORTRAIT ? 3.6 : 4.1, 1.2, tg);
      renderer.render(scene, camera);
    },
  };
}

// One operation, its JSON command, the result, and the board's bars.
async function actionBeat(kind) {
  const PORTRAIT = H > W;
  const vmin = Math.min(W, H) / 100;
  for (const id of ['title', 'step', 'cap', 'legend', 'panel', 'timer', 'bars', 'lbl-a', 'lbl-b']) $(id).style.display = 'none';
  const el = beatCss(vmin);
  studio();
  const s = meshforge.session({});
  let pre;
  let cmd;
  let row;
  let view;
  let wire = 0.25;
  if (kind === 'boolean') {
    row = BOARD_568.boolean_difference;
    pre = [
      { op: 'create_primitive', kind: 'uv_sphere', name: 'ball', radius: 1, segments: 128, rings: 64, center: [0, 1.0, 0] },
      { op: 'set_material', object: 'ball', name: 'clay', color: [0.86, 0.84, 0.8], roughness: 0.6 },
      { op: 'create_primitive', kind: 'cylinder', name: 'rods', radius: 0.1, height: 3, segments: 32, center: [-0.7, 1.5, -0.7] },
      { op: 'array', object: 'rods', count: 5, offset: [0.35, 0, 0], count2: 5, offset2: [0, 0, 0.35] },
      { op: 'set_material', object: 'rods', name: 'rods', color: [0.95, 0.55, 0.15], roughness: 0.5 },
    ];
    cmd = { op: 'boolean', object: 'ball', with: 'rods', mode: 'difference' };
    view = { tg: [0, 1.25, 0], r: 9.6, h: 3.4, a: 0.5 };
    wire = 0;
  } else if (kind === 'subdivide') {
    row = BOARD_568.subdivide_cc_sphere64_l3;
    pre = [
      { op: 'create_primitive', kind: 'uv_sphere', name: 'ball', radius: 1, segments: 64, rings: 32, center: [0, 1.0, 0] },
      { op: 'transform', object: 'ball', target: 'object', scale: [1, 1, 1] },
      { op: 'set_material', object: 'ball', name: 'clay', color: [0.86, 0.84, 0.8], roughness: 0.6 },
    ];
    cmd = { op: 'subdivide', object: 'ball', levels: 3 };
    view = { tg: [0, 0.95, 0], r: 6.4, h: 2.4, a: 0.3 };
    wire = 0.14;
  } else if (kind === 'bevel') {
    row = BOARD_568.bevel_s2;
    pre = [
      { op: 'create_primitive', kind: 'cube', name: 'box', size: 2, center: [0, 1, 0] },
      { op: 'set_material', object: 'box', name: 'clay', color: [0.72, 0.7, 0.66], roughness: 0.5 },
    ];
    cmd = { op: 'bevel', object: 'box', select: { sharper_than_deg: 30 }, width: 0.02, segments: 2 };
    view = { tg: [0.7, 1.75, 0.7], r: 2.9, h: 3.3, a: 0.78 };
    wire = 0.4;
  } else {
    row = BOARD_568.gltf_export;
    pre = [
      { op: 'create_primitive', kind: 'grid', name: 'grid', nx: 1000, ny: 1000, size_x: 2, size_y: 2 },
      { op: 'transform', object: 'grid', target: 'object', rotate_deg: [-90, 0, 0], translate: [0, 0.002, 0] },
      { op: 'set_material', object: 'grid', name: 'clay', color: [0.86, 0.84, 0.8], roughness: 0.6 },
    ];
    cmd = { op: 'export_glb', objects: ['grid'], path: 'grid.glb' };
    view = { tg: [0, 0.1, 0], r: 4.4, h: 2.8, a: 0.4 };
    wire = 0;
  }
  if (kind === 'gltf') check(s.apply({ op: 'set_limits', max_faces: 1200000 }), 'limits');
  check(s.apply(pre), 'pre');
  const lintPre = s.apply({ op: 'check_contacts', tolerance: 0.002 });
  const before = new Map(s.objects().map((n) => [n, s.meshData(n)]));
  let after = before;
  let opMs = null;
  if (kind !== 'gltf') {
    const r = timed(s, cmd, kind);
    opMs = r.dt;
    if (kind === 'boolean') check(s.apply({ op: 'delete_object', object: 'rods' }), 'rods');
    after = new Map(s.objects().map((n) => [n, s.meshData(n)]));
  }
  const mkGroup = (m) => {
    const g = new THREE.Group();
    for (const [, d] of m) {
      const o = kind === 'gltf' ? (() => { const x = new THREE.Group(); const mesh = toThree(THREE, d); mesh.receiveShadow = true; x.add(mesh); x.userData.mesh = mesh; return x; })() : makeObject(d);
      if (o.children[1]) o.children[1].material = new THREE.LineBasicMaterial({ color: 0x0b0d12, transparent: true, opacity: wire });
      g.add(o);
    }
    return g;
  };
  const gBefore = mkGroup(before);
  const gAfter = kind === 'gltf' ? gBefore : mkGroup(after);
  scene.add(gBefore);
  if (gAfter !== gBefore) scene.add(gAfter);
  // glTF: a light sweep across the grid while it writes.
  let sweep = null;
  if (kind === 'gltf') {
    sweep = new THREE.Mesh(new THREE.BoxGeometry(0.03, 0.01, 2.02), new THREE.MeshBasicMaterial({ color: 0xffc46b }));
    sweep.position.y = 0.006;
    scene.add(sweep);
  }
  Object.assign(sun.shadow.camera, { left: -2.5, right: 2.5, top: 3, bottom: -1, near: 0.5, far: 14 });
  sun.shadow.camera.updateProjectionMatrix();
  const T = { cmd: 0.6, apply: 2.2, bars: 2.9, end: 8.0 };
  const env = (t, a, b, fi = 0.4, fo = 0.4) => Math.min(smooth((t - a) / fi), 1 - smooth((t - (b - fo)) / fo));
  const rows = [
    ['time', row.ours_ms, row.bl_ms, 'ms'],
    ['memory', row.ours_mib, row.bl_mib, 'MiB'],
  ];
  const maxW = (PORTRAIT ? 0.55 : 0.5) * W;
  const tgt = new THREE.Vector3(...view.tg);
  return {
    duration: T.end,
    times: { op_ms_in_page_wasm: opMs && +opMs.toFixed(2), board_row: row, command: cmd, input: pre, floating_before: lintPre.ok ? (lintPre.result?.contacts?.floating ?? []).map((f) => f.object) : lintPre.error },
    renderAt(t) {
      const done = t >= T.apply;
      gBefore.visible = !done || gAfter === gBefore;
      gAfter.visible = done;
      const fl = done ? Math.max(0, 1 - (t - T.apply) / 0.8) * 0.35 : 0;
      gAfter.traverse((o) => { if (o.isMesh && o.material) for (const m of [].concat(o.material)) if (m.emissive) { m.emissive.set(0xffc861); m.emissiveIntensity = fl; } });
      if (sweep) {
        const u = smooth((t - T.apply) / 1.4);
        sweep.visible = t > T.apply && u < 1;
        sweep.position.x = -1 + 2 * u;
      }
      const n = Math.round(Math.min(1, Math.max(0, (t - T.cmd) / 1.2)) * 400);
      el.cmd.innerHTML = `<span>${fmtCmdHTML(cmd)}</span>`;
      el.cmd.style.opacity = String(env(t, T.cmd, T.end + 1));
      const u = smooth((t - T.bars) / 1.1);
      el.bars.innerHTML = rows.map(([h, a, b, unit]) => `<div class="grp"><div class="h">${h}</div>`
        + `<div class="row"><div class="n">meshforge</div><div class="bar" style="width:${Math.max(3, (+a / +b) * maxW * u)}px;background:#ffb347"></div><div class="v" style="opacity:${u}">${a} ${unit}</div></div>`
        + `<div class="row"><div class="n">Blender</div><div class="bar" style="width:${maxW * u}px;background:#6f9cf5"></div><div class="v" style="opacity:${u}">${b} ${unit}</div></div></div>`).join('');
      el.bars.style.opacity = String(env(t, T.bars - 0.2, T.end + 1));
      camera.zoom = PORTRAIT ? 0.7 : 1;
      camera.updateProjectionMatrix();
      camera.setViewOffset(W, H, 0, PORTRAIT ? H * 0.06 : H * 0.12, W, H);
      orbit(view.a + t * 0.03, view.r, view.h, tgt);
      renderer.render(scene, camera);
    },
  };
}

// Footprint: one idea per shot, the same scale for both bars.
async function footBeat(which) {
  const PORTRAIT = H > W;
  const vmin = Math.min(W, H) / 100;
  for (const id of ['title', 'step', 'cap', 'legend', 'panel', 'timer', 'bars', 'lbl-a', 'lbl-b']) $(id).style.display = 'none';
  const el = beatCss(vmin);
  scene.background = new THREE.Color(0x0b0c0f);
  for (const o of [...scene.children]) if (o.isMesh) o.visible = false;
  const shots = which === 'intro'
    ? []
    : [['Install size', FOOT_568.install], ['Memory at start-up', FOOT_568.idle_rss]];
  const SHOT = 5.0;
  const maxW = (PORTRAIT ? 0.62 : 0.6) * W;
  const fmt = (x) => `${x.toLocaleString('en-US', { maximumFractionDigits: 2, minimumFractionDigits: x < 100 ? 1 : 1 })} MB`;
  const dur = which === 'intro' ? 3.6 : SHOT * shots.length;
  return {
    duration: dur,
    times: { source: 'bench-results/blender-568f752/footprint.md (MB = MiB)', shots },
    renderAt(t) {
      if (which === 'intro') {
        el.big.innerHTML = 'Introducing meshforge';
        el.big.style.opacity = String(Math.min(smooth((t - 0.3) / 0.8), 1 - smooth((t - 3.0) / 0.5)));
      } else {
        const k = Math.min(shots.length - 1, Math.floor(t / SHOT));
        const u = t - k * SHOT;
        const [name, v] = shots[k];
        const o = Math.min(smooth((u - 0.1) / 0.5), 1 - smooth((u - (SHOT - 0.45)) / 0.45));
        const gb = smooth((u - 0.5) / 1.6);
        const gm = smooth((u - 2.3) / 0.6);
        el.word.textContent = name;
        el.word.style.top = '30%';
        el.word.style.opacity = String(o);
        el.bars.style.bottom = PORTRAIT ? '38%' : '30%';
        el.bars.className = 'B foot';
        el.bars.style.background = 'none';
        el.bars.innerHTML = `<div class="grp"><div class="row"><div class="n">Blender</div><div class="bar" style="width:${maxW * gb}px;background:#6f9cf5"></div><div class="v" style="opacity:${gb}">${fmt(v.bl)}</div></div>`
          + `<div class="row" style="margin-top:${2 * vmin}px"><div class="n">meshforge</div><div class="bar" style="width:${Math.max(2, (v.ours / v.bl) * maxW * gm)}px;background:#ffb347"></div><div class="v" style="opacity:${gm}">${fmt(v.ours)}</div></div></div>`;
        el.bars.style.opacity = String(o);
      }
      renderer.render(scene, camera);
    },
  };
}

async function prepareB() {
  const beat = params.get('beat');
  if (beat.startsWith('v3-')) return prepareV3(beat.slice(3));
  if (beat === 'robot') return rigBeat(robotSteps, robotObjects, { lamp: 'torso', visor: 'head' }, 'L_upperarm', 'robot');
  if (beat === 'mannequin') return rigBeat(figureSteps.flatMap((s) => s.cmds), figureObjects, { collar: 'shirt', buttons: 'shirt' }, 'L_upperarm', 'mannequin');
  if (['boolean', 'subdivide', 'bevel', 'gltf'].includes(beat)) return actionBeat(beat);
  if (beat === 'footprint' || beat === 'intro') return footBeat(beat);
  if (beat === 'world') return prepareL('world');
  throw new Error(`no beat ${beat}`);
}

// ============================================================ launch v3 ===
// script-v4 (council): eight beats, each its own clip (?video=B&beat=v3-N).
// Sizes: BIG ~16% of frame height (shrunk to fit the width), MEDIUM 7%,
// small 4% (mono lines may shrink to fit). Numbers: board 568f752 and its
// footprint.md, in MB (the board's MiB).
const V3 = {
  boolean: { ms: [20.1, 497], mb: [17.9, 75.6] },
  subdivide: { ms: [2.255, 89.8], mb: [15.6, 73.6], big: '40×', lbl: '2.3 / 90 ms' },
  bevel: { ms: [5.739, 25.3], mb: [8.258, 29.3], big: '4.4×', lbl: '5.7 / 25 ms' },
  gltf: { ms: [89.3, 783], mb: [192, 759], big: '8.8×', lbl: '89 / 783 ms' },
  install: [11.31, 1139.9],
};
async function prepareV3(beat) {
  if (beat === '8s') { params.set('short', '1'); beat = '8'; } // 5 s end card for the 30 s cut
  const PORTRAIT = H > W;
  for (const id of ['title', 'step', 'cap', 'legend', 'panel', 'timer', 'bars', 'lbl-a', 'lbl-b']) $(id).style.display = 'none';
  const BIG = 0.16 * H;
  const MED = 0.07 * H;
  const SM = 0.04 * H;
  const css = document.createElement('style');
  css.textContent = `.v { position: absolute; color: #f4f5f7; font-family: "DejaVu Sans", sans-serif; white-space: nowrap; opacity: 0; line-height: 1.1; }
    .v.big { font-weight: 700; letter-spacing: -0.02em; } .v.med { font-weight: 600; } .v.sm { font-weight: 400; color: #b9c1cc; }
    .v.mono { font-family: "DejaVu Sans Mono", monospace; color: #dfe5ec; } .v.mono b { color: #ffc46b; font-weight: 400; }
    .bar { position: absolute; border-radius: 999px; }`;
  document.head.append(css);
  // A text element: kind big|med|sm, centred at (x, y) in 0..1 unless align given.
  const T = (kind, html, x, y, { align = 'center', size, mono = false, maxW = 0.92 } = {}) => {
    const d = document.createElement('div');
    d.className = `v ${kind}${mono ? ' mono' : ''}`;
    d.innerHTML = html;
    d.style.fontSize = `${size ?? { big: BIG, med: MED, sm: SM }[kind]}px`;
    document.body.append(d);
    const w = d.offsetWidth;
    if (w > maxW * W) d.style.fontSize = `${parseFloat(d.style.fontSize) * (maxW * W) / w}px`;
    const place = () => {
      const r = d.getBoundingClientRect();
      const left = align === 'center' ? x * W - r.width / 2 : align === 'right' ? x * W - r.width : x * W;
      d.style.left = `${left}px`;
      d.style.top = `${y * H - r.height / 2}px`;
    };
    place();
    d.place = place;
    return d;
  };
  const op = (d, o) => { d.style.opacity = String(Math.max(0, Math.min(1, o))); };
  const env = (t, a, b, fi = 0.35, fo = 0.35) => Math.min(smooth((t - a) / fi), 1 - smooth((t - (b - fo)) / fo));
  const bar = (color, h) => { const d = document.createElement('div'); d.className = 'bar'; d.style.background = color; d.style.height = `${h}px`; document.body.append(d); return d; };
  const setBar = (d, x, y, w, o = 1) => { d.style.left = `${x * W}px`; d.style.top = `${y * H}px`; d.style.width = `${Math.max(w > 0 ? 4 : 0, w * W)}px`; d.style.opacity = String(o); };
  const ORANGE = '#ffb347';
  const BLUE = '#6f9cf5';
  const cmdHTML = (c) => `{${Object.entries(c).map(([k, v]) => (k === 'op' ? `"op":<b>"${v}"</b>` : `"${k}":${JSON.stringify(v)}`)).join(',')}}`;
  const floorOn = () => { studio({ fogNear: 9, fogFar: 22 }); };
  const shadowBox = (l, r, t, b) => { Object.assign(sun.shadow.camera, { left: l, right: r, top: t, bottom: b, near: 0.5, far: 20 }); sun.shadow.camera.updateProjectionMatrix(); };
  const mkGroup = (sess, wire = 0) => {
    const g = new THREE.Group();
    for (const n of sess.objects()) {
      const o = makeObject(sess.meshData(n));
      o.children[1].material = new THREE.LineBasicMaterial({ color: 0x0b0d12, transparent: true, opacity: wire });
      o.children[1].visible = wire > 0;
      g.add(o);
    }
    return g;
  };
  const view = (tg, a, r, h, offY = 0, zoom = 1) => {
    camera.zoom = zoom * (PORTRAIT ? 0.72 : 1);
    camera.updateProjectionMatrix();
    if (offY) camera.setViewOffset(W, H, 0, offY * H, W, H); else camera.clearViewOffset();
    orbit(a, r, h, tg);
  };
  const report = { beat, board: 'bench-results/blender-568f752' };

  if (beat === '0') {
    // Cold open: the rigged robot of beat 6, on the floor, waving.
    floorOn();
    shadowBox(-1.5, 1.5, 2.2, -0.5);
    const sr = meshforge.session({});
    check(sr.apply(robotSteps), 'robot');
    check(sr.apply([{ op: 'create_primitive', kind: 'cube', name: 'floor', size: [6, 0.2, 6], center: [0, -0.1, 0] }, { op: 'place', object: 'feet', on: 'floor', with: robotObjects.filter((o) => o !== 'feet') }]), 'place');
    const lint = sr.apply({ op: 'check_contacts', ground: 'floor', tolerance: 0.002 });
    report.floating = lint.ok ? (lint.result?.contacts?.floating ?? []).map((f) => f.object) : lint.error;
    check(sr.apply({ op: 'delete_object', object: 'floor' }), 'floor');
    check(sr.apply({ op: 'create_skeleton', name: 'rig', joints: figureJoints }), 'sk');
    check(sr.apply([...robotObjects.filter((o) => o !== 'lamp' && o !== 'visor').map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })), { op: 'transfer_weights', object: 'lamp', from: 'torso' }, { op: 'transfer_weights', object: 'visor', from: 'head' }]), 'aw');
    const rb = await loadGlb(sr.exportGlb(robotObjects));
    const bones = bonesByName(rb.root);
    scene.add(rb.root);
    return {
      duration: 3, ...report,
      renderAt(t) {
        const up = smooth((t - 0.2) / 0.6);
        const wave = Math.sin((t - 0.6) * 9) * 28 * smooth((t - 0.6) / 0.3);
        applyPose(bones, { R_shoulder: [0, 0, -12 * up], R_upperarm: [0, 0, -135 * up], R_forearm: [0, 0, (-25 + wave) * up], head: [0, 0, 6 * up], spine: [0, 0, -3 * up] });
        view(new THREE.Vector3(0, 0.98, 0), 0.18 + t * 0.03, PORTRAIT ? 4.0 : 4.4, 1.3, 0);
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '1') {
    floorOn();
    shadowBox(-3, 3, 3, -1);
    const s = meshforge.session({});
    check(s.apply([
      { op: 'create_primitive', kind: 'cube', name: 'block', size: [1.6, 1.0, 1.0], center: [0, 0.5, 0] },
      { op: 'set_material', object: 'block', name: 'clay', color: [0.62, 0.62, 0.64], roughness: 0.6 },
      { op: 'create_primitive', kind: 'cylinder', name: 'rods', radius: 0.11, height: 1.6, segments: 32, center: [-0.5, 0.8, 0] },
      { op: 'array', object: 'rods', count: 4, offset: [0.333, 0, 0] },
      { op: 'set_material', object: 'rods', name: 'rods', color: [0.95, 0.55, 0.15], roughness: 0.5 },
    ]), 'pre');
    const before = mkGroup(s);
    check(s.apply({ op: 'boolean', object: 'block', with: 'rods', mode: 'difference' }), 'bool');
    check(s.apply({ op: 'delete_object', object: 'rods' }), 'rods');
    const after = mkGroup(s);
    scene.add(before, after);
    const cmd = T('sm', cmdHTML({ op: 'boolean', mode: 'difference' }), 0.5, 0.07, { mono: true });
    const head = T('med', 'boolean difference', 0.08, 0.6, { align: 'left' });
    const sub = T('sm', '1 of 37 operations', 0.08 + 0, 0.6 + 0.065, { align: 'left' });
    sub.style.left = head.style.left;
    const Y = PORTRAIT ? { a: 0.745, b: 0.83, m1: 0.875, m2: 0.892, lbl: 0.94 } : { a: 0.74, b: 0.84, m1: 0.895, m2: 0.912, lbl: 0.96 };
    const bigA = T('big', '20 ms', 0.08, Y.a, { align: 'left', size: 0.1 * H });
    const bigB = T('big', '497 ms', 0.08, Y.b, { align: 'left', size: 0.1 * H });
    const x0 = 0.08 + Math.max(bigA.offsetWidth, bigB.offsetWidth) / W + 0.02;
    const maxW = 0.92 - x0;
    const bA = bar(ORANGE, 0.035 * H);
    const bB = bar(BLUE, 0.035 * H);
    const mA = bar(ORANGE, 0.012 * H);
    const mB = bar(BLUE, 0.012 * H);
    const mem = T('sm', '18 MB / 76 MB', x0 + maxW, Y.lbl, { align: 'right' });
    const RUN = 3.3; // Blender's 497 ms drawn over 3.3 s; meshforge's 20 ms over the same scale
    return {
      duration: 4, ...report, numbers: V3.boolean,
      renderAt(t) {
        const cut = t >= 0.9;
        before.visible = !cut;
        after.visible = cut;
        op(cmd, env(t, 0.05, 4.4));
        op(head, env(t, 0.2, 4.4));
        op(sub, env(t, 0.35, 4.4));
        const ms = Math.max(0, (t - 0.9) / RUN) * 497;
        const wa = Math.min(ms, 20.1) / 497 * maxW;
        const wb = Math.min(ms, 497) / 497 * maxW;
        setBar(bA, x0, Y.a - 0.0175, wa, t > 0.9 ? 1 : 0);
        setBar(bB, x0, Y.b - 0.0175, wb, t > 0.9 ? 1 : 0);
        op(bigA, t > 0.9 ? 1 : 0);
        op(bigB, smooth((t - 0.9) / 0.4));
        const mu = smooth((t - 2.0) / 0.8);
        setBar(mA, x0, Y.m1, 17.9 / 75.6 * maxW * mu, mu);
        setBar(mB, x0, Y.m2, maxW * mu, mu);
        op(mem, smooth((t - 2.0) / 0.4));
        // Wide enough at first to hold the block and the whole cutters clear of
        // the text, then ease in once the cutters are gone.
        const e = smooth((t - 1.0) / 1.2);
        const mix = (x, y) => x + (y - x) * e;
        view(new THREE.Vector3(0, mix(0.75, 0.45), 0), 0.55 + t * 0.03, mix(PORTRAIT ? 9.0 : 8.6, PORTRAIT ? 6.2 : 5.6), mix(3.0, 2.4), mix(PORTRAIT ? 0.1 : 0.15, PORTRAIT ? 0.12 : 0.16));
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '2') {
    floorOn();
    shadowBox(-3, 3, 4, -1);
    const [ours, bl] = V3.install;
    const tallH = 2.6;
    const mat = (c, e = 0) => new THREE.MeshStandardMaterial({ color: c, roughness: 0.55, emissive: c, emissiveIntensity: e });
    const tall = new THREE.Mesh(new THREE.BoxGeometry(0.7, tallH, 0.7), mat(0x6f9cf5));
    const CX = PORTRAIT ? 1.35 : 1.7;
    tall.position.set(CX, tallH / 2, 0);
    const tinyH = tallH * ours / bl;
    const tiny = new THREE.Mesh(new THREE.BoxGeometry(0.7, tinyH, 0.7), mat(0xffb347, 0.6));
    tiny.position.set(-CX, tinyH / 2, 0);
    for (const m of [tall, tiny]) { m.castShadow = true; m.receiveShadow = true; scene.add(m); }
    const glow = new THREE.Mesh(new THREE.CircleGeometry(0.75, 64), new THREE.MeshBasicMaterial({ color: 0xffb347, transparent: true, opacity: 0.18, depthWrite: false }));
    glow.rotation.x = -Math.PI / 2;
    glow.position.set(-CX, 0.002, 0);
    scene.add(glow);
    const lt = T('big', '11 MB', 0, 0, { size: (PORTRAIT ? 0.1 : 0.16) * H });
    const lb = T('med', '1,140 MB', 0, 0);
    const under = T('med', 'installed: meshforge CLI vs Blender', 0.5, PORTRAIT ? 0.86 : 0.9);
    const nA = T('sm', 'meshforge CLI', 0, 0);
    const nB = T('sm', 'Blender', 0, 0);
    const proj = (v) => { const p = v.clone().project(camera); return [(p.x + 1) / 2, (1 - p.y) / 2]; };
    return {
      duration: 5, ...report, numbers: { install_mb: V3.install, source: 'footprint.md' },
      renderAt(t) {
        const o = env(t, 0.1, 5.3, 0.5);
        const g = smooth((t - 0.3) / 1.2);
        tall.scale.y = Math.max(0.001, g);
        tall.position.y = tallH * g / 2;
        tiny.material.emissiveIntensity = 0.25 + 0.35 * smooth((t - 1.6) / 0.6);
        glow.material.opacity = 0.22 * smooth((t - 1.6) / 0.6);
        view(new THREE.Vector3(0, 1.25, 0), 0.04 * Math.sin(t * 0.3), PORTRAIT ? 10.5 : 8.8, 1.8, 0, PORTRAIT ? 0.9 : 1);
        camera.updateMatrixWorld();
        const [ax, ay] = proj(new THREE.Vector3(-CX, tinyH + 0.12, 0));
        const [bx, by] = proj(new THREE.Vector3(CX, tallH * g + 0.12, 0));
        lt.style.left = `${ax * W - lt.offsetWidth / 2}px`; lt.style.top = `${ay * H - lt.offsetHeight}px`;
        lb.style.left = `${bx * W - lb.offsetWidth / 2}px`; lb.style.top = `${by * H - lb.offsetHeight}px`;
        op(lt, o * smooth((t - 1.6) / 0.5));
        op(lb, o * smooth((t - 0.9) / 0.5));
        op(under, o * smooth((t - 0.6) / 0.5));
        const [cx, cy] = proj(new THREE.Vector3(-CX, 0, 0.5));
        const [dx, dy] = proj(new THREE.Vector3(CX, 0, 0.5));
        nA.style.left = `${cx * W - nA.offsetWidth / 2}px`; nA.style.top = `${cy * H + 0.01 * H}px`;
        nB.style.left = `${dx * W - nB.offsetWidth / 2}px`; nB.style.top = `${dy * H + 0.01 * H}px`;
        op(nA, o * smooth((t - 0.6) / 0.5));
        op(nB, o * smooth((t - 0.6) / 0.5));
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '3') {
    floorOn();
    shadowBox(-2, 2, 2, -1);
    const chair = [
      [{ op: 'create_primitive', kind: 'cube', name: 'seat', size: [0.5, 0.06, 0.5], center: [0, 0.45, 0] }, { op: 'bevel', object: 'seat', select: { all: true }, width: 0.012, segments: 2 }, { op: 'set_material', object: 'seat', name: 'oak', color: [0.62, 0.42, 0.22], roughness: 0.6 }],
      [{ op: 'create_primitive', kind: 'cube', name: 'legs', size: [0.05, 0.42, 0.05], center: [-0.2, 0.21, -0.2] }, { op: 'array', object: 'legs', count: 2, offset: [0.4, 0, 0], count2: 2, offset2: [0, 0, 0.4] }, { op: 'set_material', object: 'legs', name: 'oak', color: [0.62, 0.42, 0.22], roughness: 0.6 }],
      [{ op: 'create_primitive', kind: 'cube', name: 'back', size: [0.5, 0.45, 0.05], center: [0, 0.7, -0.225] }, { op: 'bevel', object: 'back', select: { all: true }, width: 0.012, segments: 2 }, { op: 'set_material', object: 'back', name: 'oak', color: [0.62, 0.42, 0.22], roughness: 0.6 }],
    ];
    const s = meshforge.session({});
    const groups = chair.map((c) => { check(s.apply(c), 'chair'); return makeObject(s.meshData(c[0].name)); });
    check(s.apply({ op: 'create_primitive', kind: 'cube', name: 'floor', size: [4, 0.2, 4], center: [0, -0.1, 0] }), 'floor');
    const lint = s.apply({ op: 'check_contacts', ground: 'floor', tolerance: 0.002 });
    report.chair_floating = lint.ok ? (lint.result?.contacts?.floating ?? []).map((f) => f.object) : lint.error;
    for (const g of groups) { g.children[1].visible = false; scene.add(g); }
    const word = T('big', 'meshforge', 0.5, PORTRAIT ? 0.2 : 0.2);
    const sub = T('med', '3D modelling, driven by JSON', 0.5, PORTRAIT ? 0.31 : 0.34);
    const lines = chair.map((c) => T('sm', cmdHTML({ op: c[0].op, kind: c[0].kind, name: c[0].name }), 0.5, PORTRAIT ? 0.4 : 0.46, { mono: true }));
    return {
      duration: 5, ...report,
      renderAt(t) {
        op(word, env(t, 0.1, 5.3, 0.6));
        op(sub, env(t, 0.6, 5.3, 0.5));
        groups.forEach((g, i) => {
          const a = 1.4 + i * 0.9;
          const u = smooth((t - a) / 0.5);
          g.visible = t >= a;
          g.scale.set(1, Math.max(0.02, u), 1);
          op(lines[i], env(t, a - 0.15, a + 0.9, 0.2, 0.2));
        });
        view(new THREE.Vector3(0, 0.45, 0), 0.6 + t * 0.04, PORTRAIT ? 3.6 : 3.9, 1.2, PORTRAIT ? -0.24 : -0.2);
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '4') {
    scene.background = new THREE.Color(0x0b0c0f);
    for (const o of [...scene.children]) if (o.isMesh) o.visible = false;
    const big = T('big', '5× faster', 0.5, 0.42);
    const sm = T('sm', 'than headless Blender 5.0.1, on average', 0.5, 0.56);
    const med = T('med', 'faster on 32 of 37 operations', 0.5, 0.7);
    return {
      duration: 5, ...report, numbers: { geomean: 5.05, faster: '32 of 37' },
      renderAt(t) {
        op(big, env(t, 0.3, 5.3, 0.8));
        op(sm, env(t, 0.9, 5.3, 0.6));
        op(med, env(t, 3.0, 5.3, 0.5));
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '5' || beat === '5a') {
    floorOn();
    shadowBox(-2.5, 2.5, 3, -1);
    const acts = [];
    const add = (kind, pre, cmd, show, tg, r, h, wire) => {
      const s = meshforge.session({ maxFaces: 1200000, maxTotalFaces: 1300000 });
      check(s.apply(pre), kind);
      const before = mkGroup(s, wire);
      let after = before;
      if (cmd.op !== 'export_glb') { check(s.apply(cmd), kind); after = mkGroup(s, wire / 2); }
      before.visible = after.visible = false;
      scene.add(before);
      if (after !== before) scene.add(after);
      acts.push({ kind, before, after, show, tg: new THREE.Vector3(...tg), r, h, n: V3[kind] });
    };
    add('subdivide', [{ op: 'create_primitive', kind: 'uv_sphere', name: 'ball', radius: 0.8, segments: 8, rings: 6, center: [0, 0.8, 0] }, { op: 'set_material', object: 'ball', name: 'clay', color: [0.82, 0.8, 0.76], roughness: 0.55 }],
      { op: 'subdivide', object: 'ball', levels: 3 }, { op: 'subdivide', levels: 3 }, [0, 0.75, 0], 4.2, 1.7, 0.5);
    if (beat === '5') {
      add('bevel', [{ op: 'create_primitive', kind: 'cube', name: 'block', size: 1.2, center: [0, 0.6, 0] }, { op: 'set_material', object: 'block', name: 'clay', color: [0.7, 0.68, 0.64], roughness: 0.5 }],
        { op: 'bevel', object: 'block', select: { all: true }, width: 0.16, segments: 2 }, { op: 'bevel', segments: 2 }, [0, 0.6, 0], 4.0, 2.0, 0.4);
      add('gltf', [
        { op: 'create_primitive', kind: 'grid', name: 'terrain', nx: 1000, ny: 1000, size_x: 3, size_y: 3 },
        { op: 'transform', object: 'terrain', target: 'object', rotate_deg: [-90, 0, 0] },
        { op: 'displace', object: 'terrain', noise: { seed: 3, amplitude: 0.25, frequency: 0.9, octaves: 5 } },
        { op: 'set_material', object: 'terrain', name: 'grass', color: [0.36, 0.5, 0.26], roughness: 0.9 },
        { op: 'create_primitive', kind: 'cube', name: 'floor', size: [6, 0.2, 6], center: [0, -0.1, 0] },
        { op: 'place', object: 'terrain', on: 'floor' },
        { op: 'delete_object', object: 'floor' },
      ], { op: 'export_glb', objects: ['terrain'] }, { op: 'export_glb', path: 'terrain.glb' }, [0, 0.2, 0], 5.8, 3.0, 0);
    }
    const ui = acts.map((a) => ({
      cmd: T('sm', cmdHTML(a.show), 0.05, 0.08, { align: 'left', mono: true }),
      big: T('big', a.n.big, 0.95, PORTRAIT ? 0.2 : 0.3, { align: 'right' }),
      lbl: T('sm', a.n.lbl, 0.95, PORTRAIT ? 0.885 : 0.8, { align: 'right' }),
      faces: a.kind === 'gltf' ? T('sm', '1M faces', 0.95, PORTRAIT ? 0.3 : 0.42, { align: 'right' }) : null,
      bars: [bar(ORANGE, 0.014 * H), bar(BLUE, 0.014 * H), bar(ORANGE, 0.008 * H), bar(BLUE, 0.008 * H)],
    }));
    const legend = T('sm', `<span style="color:${ORANGE}">meshforge</span>&nbsp;&nbsp;&nbsp;<span style="color:${BLUE}">Blender</span>`, 0.05, PORTRAIT ? 0.8 : 0.79, { align: 'left', size: 0.034 * H });
    const icon = T('med', '<span style="display:inline-block;border:3px solid #f4f5f7;border-radius:6px;padding:0.15em 0.3em;font-size:0.6em">.glb</span>', 0.5, 0.25);
    icon.style.left = `${(PORTRAIT ? 0.15 : 0.88) * W - icon.offsetWidth / 2}px`;
    const D = 3;
    return {
      duration: D * acts.length, ...report, numbers: Object.fromEntries(acts.map((a) => [a.kind, a.n])),
      renderAt(t) {
        const k = Math.min(acts.length - 1, Math.floor(t / D));
        const u = t - k * D;
        acts.forEach((a, i) => {
          const on = i === k;
          const done = u >= 0.8;
          a.before.visible = on && (!done || a.after === a.before);
          a.after.visible = on && done;
          const x = ui[i];
          const o = on ? env(u, 0, D + 0.2, 0.25, 0.25) : 0;
          op(x.cmd, o);
          op(x.big, on ? o * smooth((u - 0.9) / 0.4) : 0);
          op(x.lbl, on ? smooth((u - (D - 1)) / 0.3) * o : 0);
          if (x.faces) op(x.faces, o);
          const g = on ? smooth((u - 0.9) / 1.1) : 0;
          const bx = 0.05;
          const bw = PORTRAIT ? 0.52 : 0.62;
          setBar(x.bars[0], bx, 0.84, a.n.ms[0] / a.n.ms[1] * bw * g, on ? 1 : 0);
          setBar(x.bars[1], bx, 0.865, bw * g, on ? 1 : 0);
          setBar(x.bars[2], bx, 0.905, a.n.mb[0] / a.n.mb[1] * bw * g, on ? 1 : 0);
          setBar(x.bars[3], bx, 0.925, bw * g, on ? 1 : 0);
        });
        const a = acts[k];
        if (a.kind === 'gltf') {
          const d = smooth((u - 1.0) / 0.7);
          op(icon, d * env(u, 0, D + 0.2));
          icon.style.top = `${((PORTRAIT ? 0.17 : 0.47) + 0.12 * d) * H}px`;
        } else op(icon, 0);
        op(legend, env(u, 0.9, D + 0.2, 0.4, 0.25));
        view(a.tg, 0.5 + u * 0.05, a.r * (PORTRAIT ? 1.12 : 1.15), a.h, PORTRAIT ? -0.04 : 0.04);
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '6') {
    floorOn();
    const build = async (cmds, objects, small) => {
      const s = meshforge.session({});
      check(s.apply(cmds), 'build');
      const feet = objects.includes('shoes') ? 'shoes' : 'feet';
      check(s.apply([{ op: 'create_primitive', kind: 'cube', name: 'floor', size: [6, 0.2, 6], center: [0, -0.1, 0] }, { op: 'place', object: feet, on: 'floor', with: objects.filter((o) => o !== feet) }]), 'place');
      const lint = s.apply({ op: 'check_contacts', ground: 'floor', tolerance: 0.002 });
      check(s.apply({ op: 'delete_object', object: 'floor' }), 'floor');
      check(s.apply({ op: 'create_skeleton', name: 'rig', joints: figureJoints }), 'sk');
      check(s.apply([...objects.filter((o) => !small[o]).map((o) => ({ op: 'auto_weights', objects: [o], skeleton: 'rig' })), ...Object.entries(small).map(([o, from]) => ({ op: 'transfer_weights', object: o, from }))]), 'aw');
      const m = await loadGlb(s.exportGlb(objects));
      return { ...m, bones: bonesByName(m.root), lint: lint.ok ? (lint.result?.contacts?.floating ?? []).map((f) => f.object) : lint.error };
    };
    const robot = await build(robotSteps, robotObjects, { lamp: 'torso', visor: 'head' });
    const man = await build(figureSteps.flatMap((x) => x.cmds), figureObjects, { collar: 'shirt', buttons: 'shirt' });
    report.floating = { robot: robot.lint, mannequin: man.lint };
    scene.add(robot.root, man.root);
    shadowBox(-1.5, 1.5, 2.2, -0.5);
    const normal = robot.skinned.map((m) => m.material);
    const heat = heatMaterials(robot.skinned, 'L_upperarm');
    const ghost = robot.skinned.map((m) => { const g = m.material.clone(); g.transparent = true; g.opacity = 0.22; g.depthWrite = false; return g; });
    const lineMat = new THREE.LineBasicMaterial({ color: 0xffc46b, depthTest: false, transparent: true });
    const bonesList = [...robot.bones.values()].map((l) => l[0]).filter((b) => b.parent?.isBone);
    const lg = new THREE.BufferGeometry();
    lg.setAttribute('position', new THREE.Float32BufferAttribute(new Float32Array(bonesList.length * 6), 3));
    const lines = new THREE.LineSegments(lg, lineMat);
    lines.renderOrder = 10;
    scene.add(lines);
    const va = new THREE.Vector3();
    const words = ['Rig.', 'Weight.', 'Pose.'].map((w) => (PORTRAIT ? T('big', w, 0.5, 0.1, { size: 0.12 * H }) : T('big', w, 0.06, 0.45, { align: 'left' })));
    const P = [
      { L_upperarm: [0, 0, 80], R_upperarm: [0, 0, -80], L_shoulder: [0, 0, 10], R_shoulder: [0, 0, -10] },
      { L_thigh: [-60, 0, 0], L_shin: [75, 0, 0], L_foot: [-10, 0, 0], R_upperarm: [-40, 0, -10], L_upperarm: [35, 0, 10] },
      { spine: [0, 0, 12], chest: [0, 0, 10], R_upperarm: [0, 0, -150], R_forearm: [0, 0, -30], L_upperarm: [0, 0, 20], head: [0, 0, -8] },
    ];
    const heatBeats = [{ dur: 0.25, pose: {} }, { dur: 0.8, pose: { L_upperarm: [0, 0, 70] } }, { dur: 0.45, pose: {} }];
    const poseBeats = [{ dur: 0.15, pose: {} }, { dur: 0.65, pose: P[0] }, { dur: 0.65, pose: P[1] }, { dur: 0.65, pose: P[2] }];
    const manBeats = [{ dur: 0.2, pose: {} }, { dur: 1.6, pose: { L_upperarm: [-30, 0, 25], R_upperarm: [-30, 0, -25], L_forearm: [-100, 0, 0], R_forearm: [-100, 0, 0], spine: [0, 15, 0], chest: [0, 15, 0], head: [5, 12, 0] } }];
    const S = { rig: 0, weight: 1.3, pose: 2.8, man: 4.9, end: 6 };
    return {
      duration: S.end, ...report,
      renderAt(t) {
        const isMan = t >= S.man;
        robot.root.visible = !isMan;
        man.root.visible = isMan;
        let mats = normal;
        let pose = {};
        let lo = 0;
        if (t < S.weight) { mats = ghost; lo = smooth(t / 0.4); } else if (t < S.pose) { mats = heat; pose = poseAt(heatBeats, t - S.weight).pose; } else if (!isMan) pose = poseAt(poseBeats, t - S.pose, 0.5).pose;
        robot.skinned.forEach((m, i) => { m.material = mats[i]; });
        applyPose(robot.bones, pose);
        applyPose(man.bones, isMan ? poseAt(manBeats, t - S.man).pose : {});
        robot.root.updateMatrixWorld(true);
        lines.visible = lo > 0.01 && !isMan;
        lineMat.opacity = lo;
        const pos = lg.attributes.position;
        bonesList.forEach((b, i) => { b.getWorldPosition(va); pos.setXYZ(2 * i, va.x, va.y, va.z); b.parent.getWorldPosition(va); pos.setXYZ(2 * i + 1, va.x, va.y, va.z); });
        pos.needsUpdate = true;
        op(words[0], env(t, 0.1, S.weight));
        op(words[1], env(t, S.weight, S.pose));
        op(words[2], env(t, S.pose, S.end - 0.1));
        if (!PORTRAIT) camera.setViewOffset(W, H, -0.17 * W, 0, W, H);
        view(new THREE.Vector3(0, 0.88, 0), -0.35 + t * 0.05, PORTRAIT ? 4.3 : 3.9, 1.2, PORTRAIT ? -0.1 : 0);
        if (!PORTRAIT) { camera.setViewOffset(W, H, -0.17 * W, -0.02 * H, W, H); camera.updateProjectionMatrix(); }
        renderer.render(scene, camera);
      },
    };
  }

  if (beat === '7') {
    params.set('step', '0.37');
    params.set('reveal', '3.02');
    const w = await prepareL('world');
    const cssW = document.createElement('style');
    cssW.textContent = `#L-cmd { top: 4% !important; bottom: auto !important; left: 4% !important; right: auto !important; text-align: left !important; font-size: ${SM * 0.8}px !important; white-space: nowrap; max-width: ${PORTRAIT ? 88 : 56}%; overflow: hidden; text-overflow: ellipsis; }
      #L-cmd span { white-space: nowrap; }
      #L-cmd span { background: rgba(11,12,15,0.72) !important; color: #dfe5ec; } #L-cmd b { color: #ffc46b !important; } #L-cmd i { color: #9aa3b0 !important; }`;
    document.head.append(cssW);
    const big = T('big', 'One command at a time.', 0.5, PORTRAIT ? 0.87 : 0.8, { size: (PORTRAIT ? 0.075 : 0.13) * H });
    big.style.textShadow = '0 2px 6px rgba(0,0,0,0.6), 0 0 40px rgba(0,0,0,0.55)';
    return {
      ...w, ...report,
      renderAt(t) {
        w.renderAt(t);
        if (params.get('housecam')) {
          // Check frame: low and close on the workshop's base and the paving edge.
          camera.clearViewOffset();
          camera.zoom = 1;
          camera.updateProjectionMatrix();
          camera.position.set(-4.6, 1.2, -1.0);
          camera.lookAt(-0.8, 0.8, -5.4);
          renderer.render(scene, camera);
        }
        const tb = w.duration - 1.0;
        op(big, 0);
      },
    };
  }

  if (beat === '8') {
    scene.background = new THREE.Color(0x0b0c0f);
    for (const o of [...scene.children]) if (o.isMesh) o.visible = false;
    const mark = T('med', 'meshforge', 0.5, 0.2, { size: 0.09 * H });
    const url = T('big', 'github.com/PartiiGames/meshforge', 0.5, 0.38);
    const code = T('med', '<span style="display:inline-block;background:#1a1e26;border:2px solid #2c323d;border-radius:14px;padding:0.3em 0.8em;font-family:\'DejaVu Sans Mono\',monospace;font-weight:400;color:#ffc46b">cargo install meshforge-cli</span>', 0.5, PORTRAIT ? 0.52 : 0.54, { size: 0.05 * H });
    const brew = T('med', `<span style="display:inline-block;text-align:left;background:#1a1e26;border:2px solid #2c323d;border-radius:14px;padding:0.3em 0.8em;font-family:'DejaVu Sans Mono',monospace;font-weight:400;color:#ffc46b">${params.get('brew') !== 'long' ? 'brew install partiigames/tap/meshforge' : PORTRAIT ? 'brew tap partiigames/tap &amp;&amp;<br>brew trust partiigames/tap &amp;&amp;<br>brew install meshforge' : 'brew tap partiigames/tap &amp;&amp; brew trust partiigames/tap &amp;&amp;<br>brew install meshforge'}</span>`, 0.5, PORTRAIT ? 0.65 : 0.67, { size: (PORTRAIT ? 0.04 : 0.045) * H, maxW: 0.95 });
    const l1 = T('sm', 'Open source · MIT / Apache-2.0', 0.5, 0.84);
    return {
      duration: params.get('short') ? 5 : 7, ...report,
      renderAt(t) {
        op(mark, smooth((t - 0.2) / 0.6));
        op(url, smooth((t - 0.5) / 0.6));
        op(code, smooth((t - 1.0) / 0.6));
        op(brew, smooth((t - 1.2) / 0.6));
        op(l1, smooth((t - 1.4) / 0.6));
        renderer.render(scene, camera);
      },
    };
  }
  throw new Error(`no v3 beat ${beat}`);
}

// ---------------------------------------------------------------- entry ---
window.prepare = async () => {
  const info = await meshforge.init();
  const demos = { 1: prepare1, 2: prepare2, 3: prepare3, '3cc0': prepare3cc0, 4: prepare4, 5: prepare5, '5v2': prepare5v2, 6: prepare6, '6s': prepare6s, L: prepareL, B: prepareB };
  const demo = await demos[VIDEO]();
  window.renderAt = demo.renderAt;
  demo.renderAt(0);
  const { renderAt, ...report } = demo;
  return { version: info.version, ...report };
};
window.demoReady = true;
