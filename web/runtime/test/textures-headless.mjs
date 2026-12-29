// Headless Chromium check that toThree() draws an object like its exported
// glb in three's GLTFLoader: car, dog, tree, barrel, a flat-coloured prop and
// a box with every kind of map, same camera and light, pictures compared
// pixel by pixel. Then refreshes: textures stay (nothing decoded again, the
// GPU texture count is constant), a changed image shows, everything is
// disposed. Never opens a window. Needs Playwright + Chromium (as
// jam-headless.mjs) and network for three.js from jsdelivr.
//
//   scripts/partii-release.sh 0.6.0
//   node web/runtime/test/textures-headless.mjs [--shots <dir>] [--core <old meshforge-core.js>]
//
// --shots: writes NAME.png (toThree | glb | difference x8). --core: serves
// that file as meshforge-core.js (0.6.0's must fail every textured model).
import { createServer } from 'node:http';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { distDir } from './dist-dir.mjs';

const MAX_MEAN = 0.25; // mean difference over the model's pixels, of 255
const MAX_OFF = 0.002; // share of the model's pixels off by more than 8 of 255

const root = fileURLToPath(new URL('../../../', import.meta.url));
const args = process.argv.slice(2);
const opt = (k) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : undefined; };
const dir = distDir(root);
const shots = opt('--shots');
const core = opt('--core') && resolve(opt('--core'));

function loadPlaywright() {
  const require = createRequire(import.meta.url);
  try {
    return require('playwright');
  } catch {
    return require(join(execSync('npm root -g').toString().trim(), 'playwright'));
  }
}

const THREE_URL = 'https://cdn.jsdelivr.net/npm/three@0.170.0/';
const PAGE = `<!doctype html><meta charset="utf-8"><script type="importmap">${JSON.stringify({
  imports: { three: `${THREE_URL}build/three.module.js`, 'three/addons/': `${THREE_URL}examples/jsm/`, meshforge: '/meshforge.js' },
})}</script><script type="module">
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import mf from 'meshforge';
await mf.init();
const W = 384, H = 320;
const renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
renderer.setSize(W, H, false);
const light = new THREE.DirectionalLight(0xffffff, 2);
light.position.set(3, 5, 4);
const environment = new THREE.PMREMGenerator(renderer).fromScene(new RoomEnvironment(), 0.04).texture;
const stage = (...children) => {
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x8899aa);
  scene.environment = environment;
  scene.environmentIntensity = 0.6;
  scene.add(light, ...children);
  return scene;
};
const frame = (object) => {
  object.updateMatrixWorld(true);
  const s = new THREE.Box3().setFromObject(object).getBoundingSphere(new THREE.Sphere());
  const camera = new THREE.PerspectiveCamera(35, W / H, s.radius / 50, s.radius * 20);
  camera.position.copy(s.center).add(new THREE.Vector3(1, 0.55, 1.25).normalize().multiplyScalar(s.radius * 3.1));
  camera.lookAt(s.center);
  return camera;
};
const shoot = (scene, camera) => {
  renderer.render(scene, camera);
  const c = new OffscreenCanvas(W, H).getContext('2d', { willReadFrequently: true });
  c.drawImage(renderer.domElement, 0, 0);
  return c.getImageData(0, 0, W, H);
};
const ok = (r) => { if (!r.ok) throw new Error(JSON.stringify(r.error)); return r; };
const draw = async (datas, T = THREE) => {
  const g = new THREE.Group();
  for (const d of datas) {
    const m = mf.toThree(T, d);
    const st = await mf.texturesReady?.(m);
    if (st?.failed.length) throw new Error('textures failed: ' + st.failed.map((f) => f.image + ' ' + f.error));
    g.add(m);
  }
  return g;
};
const near = (s) => s.objects().filter((n) => !n.endsWith('_far'));
const viaGlb = async (s) => (await new GLTFLoader().parseAsync(s.exportGlb(near(s)).slice().buffer, '')).scene;

window.compare = async (cmds, worker) => {
  const s = mf.session();
  ok(s.apply(cmds));
  let datas = near(s).map((n) => s.meshData(n));
  if (worker) {
    const w = await mf.worker(), ws = await w.session();
    ok(await ws.apply(cmds));
    datas = await Promise.all(near(s).map((n) => ws.meshData(n)));
    w.terminate();
  }
  const glb = await viaGlb(s);
  window.refuse?.(true);
  const mine = await draw(datas, window.fresh);
  window.refuse?.(false);
  const camera = frame(glb);
  const a = shoot(stage(mine), camera), b = shoot(stage(glb), camera), bg = shoot(stage(), camera);
  const out = new OffscreenCanvas(W * 3, H), c = out.getContext('2d');
  c.putImageData(a, 0, 0);
  c.putImageData(b, W, 0);
  let sum = 0, off = 0, n = 0, max = 0;
  const diff = new ImageData(W, H);
  for (let i = 0; i < a.data.length; i += 4) {
    let worst = 0, model = false;
    for (let k = 0; k < 3; k++) {
      const x = Math.abs(a.data[i + k] - b.data[i + k]);
      worst = Math.max(worst, x);
      sum += x / 3;
      model ||= b.data[i + k] !== bg.data[i + k] || a.data[i + k] !== bg.data[i + k];
      diff.data[i + k] = Math.min(255, x * 8);
    }
    diff.data[i + 3] = 255;
    n += model;
    off += worst > 8;
    max = Math.max(max, worst);
  }
  c.putImageData(diff, W * 2, 0);
  const png = new Uint8Array(await (await out.convertToBlob({ type: 'image/png' })).arrayBuffer());
  let bin = '';
  for (const x of png) bin += String.fromCharCode(x);
  s.free();
  const tris = datas.reduce((t, d) => t + d.triFaces.length, 0);
  return { mean: sum / n, off: off / n, max, covers: n / (W * H), tris, png: btoa(bin) };
};

// Browsers without createImageBitmap's options: pictures through an Image,
// in a THREE namespace of its own (so nothing is cached yet).
window.compareImage = async (cmds) => {
  const bitmaps = window.createImageBitmap;
  window.fresh = { ...THREE };
  let refused = 0;
  window.refuse = (on) => { window.createImageBitmap = on ? async () => { refused++; throw new TypeError('no options'); } : bitmaps; };
  try {
    return { ...(await window.compare(cmds)), refused };
  } finally {
    window.refuse(false);
    delete window.refuse;
    delete window.fresh;
  }
};

// A cut-out while its picture loads, and clones made meanwhile: pixels drawn.
window.clones = async (cmds) => {
  const s = mf.session();
  ok(s.apply(cmds));
  const mesh = mf.toThree({ ...THREE }, s.meshData(near(s)[0]));
  s.free();
  const camera = frame(mesh), bg = shoot(stage(), camera).data;
  const pixels = (m) => shoot(stage(m), camera).data.reduce((n, x, i) => n + (i % 4 === 0 && x !== bg[i]), 0);
  const cards = mesh.material.map((m) => m.alphaTest > 0);
  const clone = new THREE.Mesh(mesh.geometry, mesh.material.map((m) => m.clone()));
  const loading = pixels(mesh);
  await mf.texturesReady(mesh);
  return { cutOuts: cards.filter(Boolean).length, loading, loaded: pixels(mesh), clone: pixels(clone) };
};

window.refresh = async (cmds) => {
  const s = mf.session();
  ok(s.apply(cmds));
  const name = near(s)[0];
  const bitmaps = window.createImageBitmap;
  let decoded = 0;
  window.createImageBitmap = (...a) => (decoded++, bitmaps(...a));
  const textures0 = renderer.info.memory.textures;
  const mesh = (await draw([s.meshData(name)])).children[0];
  const scene = stage(mesh), camera = frame(mesh);
  shoot(scene, camera);
  const mapped = () => mesh.material.filter((m) => m.map).length;
  const first = decoded, maps = mapped(), textures1 = renderer.info.memory.textures;
  const ms = { apply: [], meshData: [], toThree: [], render: [] };
  let missing = 0;
  for (let i = 0; i < 30; i++) {
    let t = performance.now();
    const lap = (k) => { const n = performance.now(); ms[k].push(n - t); t = n; };
    ok(s.apply({ op: 'transform', object: name, target: 'object', translate: [0, i % 2 ? 0.01 : -0.01, 0] }));
    lap('apply');
    const d = s.meshData(name);
    lap('meshData');
    mf.toThree(THREE, d, { mesh });
    lap('toThree');
    if (!maps || mapped() !== maps) missing++;
    renderer.render(scene, camera);
    renderer.getContext().finish();
    lap('render');
  }
  const med = (a) => a.sort((x, y) => x - y)[a.length >> 1];
  const out = { missing, decodedAgain: decoded - first, texturesAdded: renderer.info.memory.textures - textures1, tris: mesh.geometry.index.count / 3 };
  for (const k in ms) out[k + 'Ms'] = +med(ms[k]).toFixed(2);
  // Another picture under the same name.
  const was = shoot(scene, camera).data;
  const image = s.meshData(name).images[0].name;
  const c = new OffscreenCanvas(4, 4), g = c.getContext('2d');
  g.fillStyle = '#ff00ff';
  g.fillRect(0, 0, 4, 4);
  const b = new Uint8Array(await (await c.convertToBlob()).arrayBuffer());
  ok(s.apply({ op: 'load_image', name: image, data: btoa(String.fromCharCode(...b)) }));
  mf.toThree(THREE, s.meshData(name), { mesh });
  await mf.texturesReady(mesh);
  const now = shoot(scene, camera).data;
  out.changedPixels = now.reduce((n, x, i) => n + (Math.abs(x - was[i]) > 8), 0);
  scene.remove(mesh);
  mesh.geometry.dispose();
  for (const m of mesh.material) m.dispose();
  out.texturesLeft = renderer.info.memory.textures - textures0;
  window.createImageBitmap = bitmaps;
  s.free();
  return out;
};
window.ready = true;
</script>`;

const types = { '.js': 'text/javascript', '.wasm': 'application/wasm' };
const server = createServer(async (req, res) => {
  const p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (p === '/') return res.writeHead(200, { 'content-type': 'text/html' }).end(PAGE);
  const path = core && p === '/meshforge-core.js' ? core : normalize(join(dir, p));
  try {
    let body = await readFile(path);
    // An older core has no texturesReady for meshforge.js to import.
    if (path === core && !body.includes('texturesReady')) body = `${body}\nexport const texturesReady = undefined;\n`;
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream' }).end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));

const KIT = [
  { op: 'create_primitive', kind: 'cube', name: 'kit', size: 1 },
  { op: 'generate_texture', name: 'tiles', preset: 'tiles', size: 256, object: 'kit' },
  { op: 'generate_texture', name: 'wood', preset: 'wood', size: 128, object: 'kit', uv_scale: [2, 3], faces: [0, 3] },
  { op: 'paint_vertex_colors', object: 'kit', gradient: { colors: [[1, 0.3, 0.2], [0.3, 1, 0.6]], from: [0, -0.5, 0], to: [0, 0.5, 0] } },
  { op: 'create_primitive', kind: 'uv_sphere', name: 'glass', radius: 0.45, center: [0.9, 0, 0.5] },
  { op: 'set_material', object: 'glass', name: 'glass', color: [0.3, 0.6, 1, 0.4], roughness: 0.1 },
];
const MODELS = {
  car: { op: 'vehicle', name: 'car' },
  dog: { op: 'animal', species: 'dog', name: 'dog' },
  tree: { op: 'asset', kind: 'tree', name: 'tree' },
  barrel: { op: 'asset', kind: 'barrel', name: 'barrel' },
  'barrel-flat': { op: 'asset', kind: 'barrel', name: 'barrel', textures: false },
  kit: KIT,
};

const { chromium } = loadPlaywright();
const browser = await chromium.launch({ headless: true, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage();
const failures = [];
const fail = (m) => { failures.push(m); console.log(`FAIL ${m}`); };
page.on('pageerror', (e) => fail(`page error: ${e}`));
page.on('console', (m) => { if (['error', 'warning'].includes(m.type()) && !/GPU stall|GL Driver/.test(m.text())) fail(`console: ${m.text()}`); });
try {
  if (shots) await mkdir(shots, { recursive: true });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.waitForFunction(() => window.ready, null, { timeout: 60000 });
  const compare = async (name, cmds, { worker = false, image = false } = {}) => {
    const { png, ...r } = await page.evaluate(([c, w, i]) => (i ? window.compareImage(c) : window.compare(c, w)), [cmds, worker, image]);
    if (image && !r.refused) fail(`${name}: createImageBitmap was never asked`);
    console.log(`${name.padEnd(12)} triangles ${r.tris}, mean difference ${r.mean.toFixed(3)}/255, off by more than 8: ${(100 * r.off).toFixed(3)}% of the model, largest ${r.max}, covers ${(100 * r.covers).toFixed(0)}%`);
    if (shots) await writeFile(join(shots, `${name}.png`), Buffer.from(png, 'base64'));
    if (r.covers < 0.05) fail(`${name}: only ${r.covers} of the picture is model`);
    if (r.mean > MAX_MEAN || r.off > MAX_OFF) fail(`${name}: toThree differs from the exported glb`);
  };
  for (const [name, cmds] of Object.entries(MODELS)) await compare(name, cmds);
  if (!core) {
    await compare('car-worker', MODELS.car, { worker: true });
    for (const name of ['tree', 'barrel', 'kit']) await compare(`${name}-image`, MODELS[name], { image: true });
    const c = await page.evaluate((cmds) => window.clones(cmds), MODELS.tree);
    console.log(`refresh: clones made while a tree loads, pixels drawn: ${JSON.stringify(c)}`);
    if (!c.cutOuts || c.loading > c.loaded / 2) fail('a cut-out shows before its picture is there');
    // The clone has no normal map: a pixel's shade may equal the background's.
    if (Math.abs(c.clone - c.loaded) > c.loaded / 100) fail('a clone made while loading does not get its picture');
    for (const name of ['tree', 'dog', 'barrel']) {
      const r = await page.evaluate((c) => window.refresh(c), MODELS[name]);
      console.log(`refresh ${name}: ${JSON.stringify(r)}`);
      if (r.missing) fail(`${name}: ${r.missing} refreshes without their textures`);
      if (r.decodedAgain) fail(`${name}: ${r.decodedAgain} images decoded again`);
      if (r.texturesAdded) fail(`${name}: ${r.texturesAdded} textures leaked by refreshes`);
      if (!r.changedPixels) fail(`${name}: a changed image does not show`);
      if (r.texturesLeft) fail(`${name}: ${r.texturesLeft} textures left after dispose`);
    }
  }
} catch (e) {
  fail(`exception: ${e.stack ?? e}`);
} finally {
  await browser.close();
  server.close();
}
if (failures.length) {
  console.log(`FAILED textures: ${failures.length} problem(s)`);
  process.exit(1);
}
console.log('ok textures: toThree draws what the exported glb shows');
