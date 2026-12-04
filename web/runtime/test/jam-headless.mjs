// Headless Chromium test of the browser runtime, served like Partii serves it:
// the game from one origin, meshforge from a second "shared" origin (another
// port) with CORS *, application/wasm and immutable caching. Never opens a
// window. Needs Playwright + Chromium (see web/test/page-headless.mjs) and
// network for three.js from jsdelivr.
//
//   scripts/partii-release.sh 0.3.1
//   node web/runtime/test/jam-headless.mjs [shot.png]
//
// 1. Block Builder (examples/partii-jam): click to extrude, shift-click to
//    bevel, drill (boolean in the worker), paint, undo/redo; triangles
//    change; no console errors; the worker started from the shared origin.
// 2. docs/partii-runtime.md: every ```js block, in order, as one module.
//    Fails on: any exception or console error; any `ok:false` reply (from
//    sessions, worker sessions and the glb calls) outside a block marked
//    "fails on purpose" (and such a block must produce one); a name a block
//    uses without declaring it (nothing is predefined: blocks fetch their
//    own .glb inputs, served here under /assets/); and any
//    `console.log(...); // value` comment that does not match the logged
//    values (comments starting "e.g." are not checked).
// 3. PERF lines: init, session ops/s, meshData for 50k triangles, worker
//    ops, wasm memory of 300 sessions freed vs never freed.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { basename, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { makeCffFont, makeFixtures } from './fixtures.mjs';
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
// The docs' fonts: a TrueType font (Apache-2.0, testdata/fonts/syncopate)
// and the same font made to look CFF, which load_font refuses.
const signTtf = readFileSync(join(root, 'testdata/fonts/syncopate/Syncopate-Regular.ttf'));
fixtures.signTtf = signTtf;
fixtures.cffOtf = makeCffFont(signTtf);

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

// Like Partii's import map: three (no three/addons/), meshforge.
const importMap = (extra = {}) =>
  `<script type="importmap">${JSON.stringify({
    imports: {
      three: 'https://cdn.jsdelivr.net/npm/three@0.170.0/build/three.module.js',
      meshforge: `${sharedBase}meshforge.js`,
      'meshforge-weights': `${sharedBase}meshforge-weights.js`,
      ...extra,
    },
  })}</script>`;

// Watches every reply the docs' code gets: sessions (main thread and
// worker) and the glb calls. Runs before the blocks, in the same module.
const DOCS_PRELUDE = `
import __mf from "meshforge";
import __mfw from "meshforge-weights";
const __fails = [];
const __claims = [];
let __block = 0;
const __watch = (r, what) => {
  if (r && r.ok === false) __fails.push({ block: __block, what, code: r.error?.code, message: r.error?.message });
  return r;
};
const __wrapSession = (s) => {
  const apply = s.apply;
  s.apply = (c) => {
    const r = apply.call(s, c);
    return r instanceof Promise ? r.then((x) => __watch(x, 'apply')) : __watch(r, 'apply');
  };
  for (const k of ['undo', 'redo']) {
    const f = s[k];
    if (Object.prototype.hasOwnProperty.call(s, k)) s[k] = (...a) => Promise.resolve(f(...a)).then((x) => __watch(x, k));
  }
  return s;
};
const __wrapGlb = (o) => {
  for (const k of ['autoWeights', 'transferWeights', 'decimate']) {
    const f = o[k];
    o[k] = (...a) => {
      const r = f(...a);
      return r instanceof Promise ? r.then((x) => __watch(x, k)) : __watch(r, k);
    };
  }
};
for (const api of [__mf, __mfw]) {
  const session = api.session;
  api.session = (o) => __wrapSession(session(o));
  __wrapGlb(api);
  const worker = api.worker;
  api.worker = api.createWorker = async (o) => {
    const w = await worker(o);
    const ws = w.session;
    w.session = async (o2) => __wrapSession(await ws(o2));
    __wrapGlb(w);
    return w;
  };
}
// "console.log(a, b); // A B": the comment lists the logged values as JS
// literals separated by spaces.
const __tokens = (t) => {
  const out = [];
  let cur = '', depth = 0, q = null;
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (q) {
      cur += c;
      if (c === '\\\\') cur += t[++i];
      else if (c === q) q = null;
    } else if (c === '"' || c === "'") (q = c), (cur += c);
    else if ('[{('.includes(c)) depth++, (cur += c);
    else if (']})'.includes(c)) depth--, (cur += c);
    else if (/\\s/.test(c) && depth === 0) cur && out.push(cur), (cur = '');
    else cur += c;
  }
  if (cur) out.push(cur);
  return out;
};
const __claim = (line, comment, actual) => {
  const c = { block: __block, line, comment };
  __claims.push(c);
  try {
    const want = __tokens(comment).map((t) => Function('return (' + t + ')')());
    // Key order does not matter; typed arrays compare as arrays.
    const norm = (v) => JSON.stringify(v, (k, x) => (ArrayBuffer.isView(x) ? Array.from(x) : x && typeof x === 'object' && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : 1))) : x));
    if (norm(want) !== norm(actual)) c.error = 'logged ' + norm(actual) + ', comment says ' + norm(want);
  } catch (e) {
    c.error = 'cannot read the comment as values (' + e.message + '); start it with "e.g." if it is not a claim';
  }
};
`;

// The docs' js blocks as one module: imports hoisted and de-duplicated,
// each block numbered, and console.log claims checked.
function docsModule() {
  const md = readFileSync(join(root, 'docs/partii-runtime.md'), 'utf8');
  const blocks = [...md.matchAll(/```js\n([\s\S]*?)```/g)].map((m) => m[1]);
  const imports = new Set();
  const expectFail = [];
  let claimLines = 0;
  const body = blocks
    .map((b, i) => {
      if (/fails on purpose/.test(b)) expectFail.push(i + 1);
      const code = b
        .replace(/^import .*;\n/gm, (l) => (imports.add(l.trim()), ''))
        .replace(/^(\s*)console\.log\((.*)\);\s*\/\/\s*(.+)$/gm, (l, pad, args, comment) =>
          /^e\.g\./.test(comment.trim())
            ? l
            : (claimLines++, `${pad}{ const __a = [${args}]; console.log(...__a); __claim(${JSON.stringify(l.trim())}, ${JSON.stringify(comment.trim())}, __a); }`),
        );
      return `// --- block ${i + 1}\n__block = ${i + 1};\n${code}`;
    })
    .join('\n');
  return {
    count: blocks.length,
    claimLines,
    expectFail,
    src: `${[...imports].join('\n')}\n${DOCS_PRELUDE}\n${body}\nwindow.__docs = { ok: true, fails: __fails, claims: __claims };\n`,
  };
}

const page = (body, head = '') => `<!doctype html><html><head><meta charset="utf-8">${importMap()}${head}</head><body>${body}</body></html>`;

// --- game origin: the repo, with the jam's import map pointed at the shared origin.
const game = createServer(async (req, res) => {
  const p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  const send = (body, type = 'text/html') => res.writeHead(200, { 'content-type': type }).end(body);
  if (p === '/__docs.html') {
    return send(page('<script type="module" src="/__docs.js"></script>'));
  }
  if (p === '/__docs.js') return send(docsModule().src, 'text/javascript');
  // The docs' game assets (a prop "character", a rig, a scarf, two fonts), fetched by the blocks themselves.
  if (p.startsWith('/assets/')) {
    const f = {
      'character.glb': fixtures.characterGlb,
      'rig.glb': fixtures.rigGlb,
      'scarf.glb': fixtures.scarfGlb,
      'sign.ttf': fixtures.signTtf,
      'fancy-cff.otf': fixtures.cffOtf,
    }[basename(p)];
    const type = /\.(ttf|otf)$/.test(p) ? 'font/ttf' : 'model/gltf-binary';
    return f ? send(Buffer.from(f), type) : res.writeHead(404).end();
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

    assert.deepEqual(await pg.evaluate(() => window.__jam.materials()), ['paint'], "the drilled hole's walls took the block's paint");

    await pg.click('#undo'); // undo paint
    await pg.waitForFunction(() => !window.__jam.busy() && window.__jam.color() === '4fa3ff', null, { timeout: 15000 });
    assert.equal(await pg.inputValue('#color'), '#4fa3ff', 'the picker follows undo');
    await pg.click('#undo'); // undo the drill: one batch, one step
    await pg.waitForFunction(() => !window.__jam.busy());
    assert.equal(await tris(), t2, 'one undo reverts the whole drill (a batch is one step)');
    await pg.click('#redo'); // redo the drill
    await pg.waitForFunction(() => !window.__jam.busy());
    assert.equal(await tris(), t3, 'redo brings the hole back');
    await pg.click('#redo'); // redo the paint
    await pg.waitForFunction(() => !window.__jam.busy() && window.__jam.color() === 'ff8800', null, { timeout: 15000 });
    assert.equal(await pg.inputValue('#color'), '#ff8800', 'the picker follows redo');
    // Drag turns the block (no OrbitControls in Partii).
    const rot0 = await pg.evaluate(() => window.__jam.rotation());
    await pg.mouse.move(500, 600);
    await pg.mouse.down();
    await pg.mouse.move(650, 600, { steps: 5 });
    await pg.mouse.up();
    assert.notEqual(await pg.evaluate(() => window.__jam.rotation()), rot0, 'a drag turns the block');
    if (shot) await pg.screenshot({ path: shot });
    assert.deepEqual(errors, [], 'no console errors');
    console.log(`ok jam: triangles ${t0} -> extrude ${t1} -> bevel ${t2} -> boolean ${t3} (walls painted); undo paint (picker follows), one undo for the drill -> ${t2}; redo x2; drag turns; worker from shared origin (Origin: ${w.origin})`);
    await ctx.close();
  }

  // 2. The docs' code blocks.
  {
    const { ctx, pg, errors } = await newPage();
    const logs = [];
    pg.on('console', (m) => m.type() === 'log' && logs.push(m.text()));
    await pg.goto(`${gameBase}/__docs.html`);
    await pg.waitForFunction(() => window.__docs?.ok, null, { timeout: 30000 }).catch(() => {});
    const docs = await pg.evaluate(() => window.__docs ?? null);
    assert.deepEqual(errors, [], 'docs blocks ran without errors (a ReferenceError means a block uses a name it did not declare)');
    assert.ok(docs?.ok, 'docs blocks finished');
    const { count, claimLines, expectFail } = docsModule();
    const unexpected = docs.fails.filter((f) => !expectFail.includes(f.block));
    assert.deepEqual(unexpected, [], 'no ok:false replies outside blocks marked "fails on purpose"');
    for (const b of expectFail) assert.ok(docs.fails.some((f) => f.block === b), `block ${b} is marked "fails on purpose" but nothing failed`);
    // Every commented console.log in the guide must have run: a line skipped
    // by an early return or a throw caught in a block would drop its check.
    assert.equal(docs.claims.length, claimLines, `checked ${docs.claims.length} of the ${claimLines} commented console.log lines in docs/partii-runtime.md`);
    const bad = docs.claims.filter((c) => c.error);
    assert.deepEqual(bad, [], 'console.log comments match the logged values');
    console.log(`ok docs: ${count} js blocks of docs/partii-runtime.md ran (${logs.length} console.log lines); ${docs.claims.length} of ${claimLines} commented console.log lines checked; ${docs.fails.length} expected failures in blocks ${expectFail.join(', ')}; no undeclared inputs`);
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

      // wasm memory: 300 sessions freed after use, then 300 never freed.
      const wasmBytes = () => mf.memoryBytes();
      const make = () => {
        const x = mf.session();
        x.apply({ op: 'create_primitive', kind: 'uv_sphere', name: 'b', segments: 32, rings: 16 });
        return x;
      };
      const m0 = wasmBytes();
      for (let i = 0; i < 300; i++) make().free();
      const m1 = wasmBytes();
      const kept = [];
      for (let i = 0; i < 300; i++) kept.push(make());
      const m2 = wasmBytes();
      kept.forEach((x) => x.free());
      out.mem300FreedBytes = m1 - m0;
      out.mem300KeptBytes = m2 - m1;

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
    const mb = (b) => (b / 1048576).toFixed(1);
    console.log(`PERF memory: 300 sessions with a 512-face sphere each: freed after use +${mb(perf.mem300FreedBytes)} MB wasm memory; never freed +${mb(perf.mem300KeptBytes)} MB`);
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
