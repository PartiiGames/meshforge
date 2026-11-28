// Headless Chromium test of the browser runtime, served like Partii serves it:
// the game from one origin, meshforge from a second "shared" origin (another
// port) with CORS *, application/wasm and immutable caching. Never opens a
// window. Needs Playwright + Chromium (see web/test/page-headless.mjs) and
// network for three.js from jsdelivr.
//
//   scripts/partii-release.sh 0.2.0-rc.1
//   node web/runtime/test/jam-headless.mjs [shot.png]
//
// 1. Block Builder (examples/partii-jam): click to extrude, shift-click to
//    bevel, drill (boolean in the worker), paint, undo/redo; triangles
//    change; no console errors; the worker started from the shared origin.
// 2. docs/partii-runtime.md: every ```js block, in order, as one module.
// 3. PERF lines: init, session ops/s, meshData for 50k triangles, worker ops.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { basename, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { makeFixtures } from './fixtures.mjs';
import { distDir } from './dist-dir.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const dist = distDir(root);
const ver = basename(dist);
const shot = process.argv[2];

function loadPlaywright() {
  const require = createRequire(import.meta.url);
  try {
    return require('playwright');
  } catch {
    return require(join(execSync('npm root -g').toString().trim(), 'playwright'));
  }
}

const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.ts': 'text/plain', '.glb': 'model/gltf-binary' };

// Fixtures for the docs' weights example, built with meshforge in node.
const mfNode = (await import(join(dist, 'meshforge.js'))).default;
await mfNode.init();
const fixtures = makeFixtures(mfNode);

// --- shared origin: dist/partii as /_partii/, CORS * ------------------------
const sharedHits = [];
const shared = createServer(async (req, res) => {
  const p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  sharedHits.push({ path: p, origin: req.headers.origin ?? null });
  const base = join(root, 'dist/partii/');
  const path = normalize(join(base, p.replace(/^\/_partii\//, '')));
  if (!p.startsWith('/_partii/') || !path.startsWith(base)) return res.writeHead(404).end();
  try {
    const body = await readFile(path);
    res.writeHead(200, {
      'content-type': types[extname(path)] ?? 'application/octet-stream',
      'access-control-allow-origin': '*',
      'cache-control': 'public, max-age=31536000, immutable',
    }).end(body);
  } catch {
    res.writeHead(404, { 'access-control-allow-origin': '*' }).end();
  }
});
await new Promise((r) => shared.listen(0, '127.0.0.1', r));
const sharedBase = `http://127.0.0.1:${shared.address().port}/_partii/meshforge/${ver}/`;

const importMap = (extra = {}) =>
  `<script type="importmap">${JSON.stringify({
    imports: {
      three: 'https://cdn.jsdelivr.net/npm/three@0.170.0/build/three.module.js',
      'three/addons/': 'https://cdn.jsdelivr.net/npm/three@0.170.0/examples/jsm/',
      meshforge: `${sharedBase}meshforge.js`,
      'meshforge-weights': `${sharedBase}meshforge-weights.js`,
      ...extra,
    },
  })}</script>`;

// The docs' js blocks as one module: imports hoisted and de-duplicated.
function docsModule() {
  const md = readFileSync(join(root, 'docs/partii-runtime.md'), 'utf8');
  const blocks = [...md.matchAll(/```js\n([\s\S]*?)```/g)].map((m) => m[1]);
  const imports = new Set();
  const body = blocks
    .map((b, i) => `// --- block ${i + 1}\n` + b.replace(/^import .*;\n/gm, (l) => (imports.add(l.trim()), '')))
    .join('\n');
  return { count: blocks.length, src: `${[...imports].join('\n')}\nconst { bodyGlb, rigGlb, garmentGlb } = await window.__fixtures();\n${body}\nwindow.__docs = { ok: true };\n` };
}

const page = (body, head = '') => `<!doctype html><html><head><meta charset="utf-8">${importMap()}${head}</head><body>${body}</body></html>`;

// --- game origin: the repo, with the jam's import map pointed at the shared origin.
const game = createServer(async (req, res) => {
  const p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  const send = (body, type = 'text/html') => res.writeHead(200, { 'content-type': type }).end(body);
  if (p === '/__docs.html') {
    return send(page('<script>window.__fixtures = async () => { const g = async (n) => new Uint8Array(await (await fetch("/__fixtures/" + n)).arrayBuffer()); return { bodyGlb: await g("body.glb"), rigGlb: await g("rig.glb"), garmentGlb: await g("garment.glb") }; };</script><script type="module" src="/__docs.js"></script>'));
  }
  if (p === '/__docs.js') return send(docsModule().src, 'text/javascript');
  if (p.startsWith('/__fixtures/')) {
    const f = { 'body.glb': fixtures.bodyGlb, 'rig.glb': fixtures.rigGlb, 'garment.glb': fixtures.garmentGlb }[basename(p)];
    return f ? send(Buffer.from(f), 'model/gltf-binary') : res.writeHead(404).end();
  }
  if (p === '/__blank.html') return send(page(''));
  const path = normalize(join(root, p));
  if (!path.startsWith(root)) return res.writeHead(403).end();
  try {
    let body = await readFile(path);
    if (p === '/examples/partii-jam/index.html') {
      body = body.toString().replace(/("meshforge":\s*")[^"]+(")/g, `$1${sharedBase}meshforge.js$2`);
    }
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream' }).end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((r) => game.listen(0, '127.0.0.1', r));
const gameBase = `http://127.0.0.1:${game.address().port}`;

const { chromium } = loadPlaywright();
const browser = await chromium.launch({ headless: true, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
console.log(`chromium ${browser.version()}, meshforge ${ver} from ${sharedBase}`);

async function newPage() {
  const ctx = await browser.newContext({ viewport: { width: 1000, height: 700 } });
  const pg = await ctx.newPage();
  const errors = [];
  pg.on('pageerror', (e) => errors.push(String(e.stack ?? e)));
  pg.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  pg.on('worker', (w) => w.on('console', (m) => m.type() === 'error' && errors.push(`worker: ${m.text()}`)));
  return { ctx, pg, errors };
}

let failed = false;
try {
  // 1. The jam.
  {
    const { ctx, pg, errors } = await newPage();
    await pg.goto(`${gameBase}/examples/partii-jam/index.html`);
    await pg.waitForFunction(() => window.__jam?.ready, null, { timeout: 30000 });
    const tris = () => pg.evaluate(() => window.__jam.triangles());
    const idle = (prev) => pg.waitForFunction((p) => !window.__jam.busy() && window.__jam.triangles() !== p, prev, { timeout: 15000 });
    const t0 = await tris();
    assert.equal(t0, 12, 'a fresh cube has 12 triangles');
    assert.ok(pg.workers().length >= 1, 'the worker is running');
    const w = sharedHits.find((h) => h.path.endsWith('/meshforge-worker.js'));
    assert.ok(w, 'the worker script came from the shared origin: ' + JSON.stringify(sharedHits));

    await pg.mouse.click(500, 350); // the block is in the middle of the view
    await idle(t0);
    const t1 = await tris();
    assert.ok(t1 > t0, `extrude added triangles (${t0} -> ${t1})`);

    await pg.keyboard.down('Shift');
    await pg.mouse.click(500, 350);
    await pg.keyboard.up('Shift');
    await idle(t1);
    const t2 = await tris();
    assert.ok(t2 > t1, `bevel added triangles (${t1} -> ${t2})`);

    await pg.click('#drill');
    await idle(t2);
    const t3 = await tris();
    assert.notEqual(t3, t2, 'the boolean changed the mesh');

    await pg.fill('#color', '#ff8800');
    await pg.waitForFunction(() => !window.__jam.busy() && window.__jam.color() !== '4fa3ff', null, { timeout: 15000 });
    assert.equal(await pg.evaluate(() => window.__jam.color()), 'ff8800', 'set_material repainted the block');

    await pg.click('#undo'); // undo paint
    await pg.waitForFunction(() => !window.__jam.busy());
    await pg.click('#undo'); // undo drill (3 steps: create, boolean, delete)
    await pg.waitForFunction(() => !window.__jam.busy());
    await pg.evaluate(() => window.__jam.run({ op: 'undo', steps: 2 }));
    assert.equal(await tris(), t2, 'undo restores the bevelled block');
    await pg.click('#redo');
    await pg.waitForFunction(() => !window.__jam.busy());
    if (shot) await pg.screenshot({ path: shot });
    assert.deepEqual(errors, [], 'no console errors');
    console.log(`ok jam: triangles ${t0} -> extrude ${t1} -> bevel ${t2} -> boolean ${t3}; undo -> ${t2}; worker from shared origin (Origin: ${w.origin})`);
    await ctx.close();
  }

  // 2. The docs' code blocks.
  {
    const { ctx, pg, errors } = await newPage();
    const logs = [];
    pg.on('console', (m) => m.type() === 'log' && logs.push(m.text()));
    await pg.goto(`${gameBase}/__docs.html`);
    await pg.waitForFunction(() => window.__docs?.ok, null, { timeout: 30000 }).catch(() => {});
    const ok = await pg.evaluate(() => window.__docs?.ok === true);
    assert.deepEqual(errors, [], 'docs blocks ran without errors');
    assert.ok(ok, 'docs blocks finished');
    console.log(`ok docs: ${docsModule().count} js blocks of docs/partii-runtime.md ran (${logs.length} console.log lines)`);
    await ctx.close();
  }

  // 3. Performance, in a fresh context (empty HTTP cache).
  {
    const { ctx, pg, errors } = await newPage();
    await pg.goto(`${gameBase}/__blank.html`);
    const perf = await pg.evaluate(async (url) => {
      const T = () => performance.now();
      let t = T();
      const mf = (await import(url)).default;
      const info = await mf.init();
      const cold = T() - t;
      const THREE = await import('three');
      const out = { coldImportAndInitMs: cold, initMs: info.initMs };

      const s = mf.session();
      t = T();
      for (let i = 0; i < 1000; i++) s.apply({ op: 'create_primitive', kind: 'cube', name: `c${i}`, size: 0.5 });
      for (let i = 0; i < 1000; i++) s.apply({ op: 'transform', object: `c${i}`, target: 'object', translate: [i * 0.01, 0, 0] });
      const ops = 2000 / ((T() - t) / 1000);
      out.opsPerSec = ops;
      t = T();
      const b = s.apply(Array.from({ length: 1000 }, (_, i) => ({ op: 'transform', object: `c${i}`, target: 'object', translate: [0, 0.01, 0] })));
      out.batchOpsPerSec = 1000 / ((T() - t) / 1000);
      out.batchOk = b.ok;
      s.free();

      const big = mf.session();
      big.apply({ op: 'create_primitive', kind: 'uv_sphere', name: 'ball', segments: 250, rings: 101 });
      for (const normals of ['auto', 'smooth']) {
        t = T();
        const d = big.meshData('ball', { normals });
        const md = T() - t;
        t = T();
        const m = mf.toThree(THREE, d);
        out[`meshData_${normals}`] = { tris: d.triFaces.length, verts: d.positions.length / 3, meshDataMs: md, toThreeMs: T() - t };
        m.geometry.dispose();
      }
      t = T();
      const glb = big.exportGlb('ball');
      out.exportGlb50kMs = T() - t;
      out.exportGlb50kBytes = glb.length;

      const w = await mf.createWorker(); // alias of worker()
      const ws = await w.session();
      t = T();
      const r = await ws.apply([
        { op: 'create_primitive', kind: 'uv_sphere', name: 'a', segments: 64, rings: 32 },
        { op: 'create_primitive', kind: 'cube', name: 'b', size: 1 },
        { op: 'transform', object: 'b', target: 'object', translate: [0.6, 0.6, 0] },
        { op: 'boolean', object: 'a', with: 'b', mode: 'difference' },
      ]);
      out.workerBooleanMs = T() - t;
      out.workerBooleanOk = r.ok;
      t = T();
      const d = await ws.meshData('a');
      out.workerMeshDataMs = T() - t;
      out.workerMeshDataTris = d.triFaces.length;
      t = T();
      const dec = await w.decimate(glb, { ratio: 0.25 });
      out.workerDecimate50kMs = T() - t;
      out.workerDecimateOk = dec.ok;
      // Frame stalls while the worker decimates: longest gap between rAF ticks.
      let last = T();
      let worst = 0;
      let run = true;
      const tick = () => {
        const n = T();
        worst = Math.max(worst, n - last);
        last = n;
        if (run) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
      await w.decimate(glb, { ratio: 0.1 });
      run = false;
      out.worstFrameGapDuringWorkerDecimateMs = worst;
      w.terminate();
      return out;
    }, `${sharedBase}meshforge.js`);
    assert.deepEqual(errors, []);
    assert.ok(perf.batchOk && perf.workerBooleanOk && perf.workerDecimateOk);
    const f = (x) => (typeof x === 'number' ? Math.round(x * 10) / 10 : x);
    console.log(`PERF init: cold import + init ${f(perf.coldImportAndInitMs)} ms (init() ${f(perf.initMs)} ms)`);
    console.log(`PERF ops/s: ${Math.round(perf.opsPerSec)} single apply() calls/s over 1000 cubes (create + transform); batch of 1000 transforms: ${Math.round(perf.batchOpsPerSec)} ops/s`);
    for (const k of ['meshData_auto', 'meshData_smooth']) {
      const m = perf[k];
      console.log(`PERF meshData (${k.split('_')[1]}): ${m.tris} tris, ${m.verts} verts: meshData ${f(m.meshDataMs)} ms, toThree ${f(m.toThreeMs)} ms`);
    }
    console.log(`PERF exportGlb 50k tris: ${f(perf.exportGlb50kMs)} ms, ${perf.exportGlb50kBytes} bytes`);
    console.log(`PERF worker boolean (64x32 sphere minus cube, incl. create): ${f(perf.workerBooleanMs)} ms; worker meshData ${perf.workerMeshDataTris} tris: ${f(perf.workerMeshDataMs)} ms`);
    console.log(`PERF worker decimate 50k tris -> 25%: ${f(perf.workerDecimate50kMs)} ms; worst main-thread frame gap meanwhile: ${f(perf.worstFrameGapDuringWorkerDecimateMs)} ms`);
    await ctx.close();
  }
} catch (e) {
  failed = true;
  console.error(e);
} finally {
  await browser.close();
  shared.close();
  game.close();
}
process.exit(failed ? 1 : 0);
