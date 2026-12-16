// The cloth demo and timing in headless Chromium (Playwright).
//
//   node web/test/cloth-headless.mjs bench [build=cloth] [threads=1] [sizes=3000,6000] [substeps=8,16] [frames=60] [shirt=pattern|grid] [arms=0|1]
//   node web/test/cloth-headless.mjs shot out.png [verts=6000] [frames=48] [preset=cotton] [dpr=1] [fit=boxy|regular|slim] [chest=1.12] [moving=0]
//   node web/test/cloth-headless.mjs clip outdir [verts=6000] [frames=120] [every=1]
//   node web/test/cloth-headless.mjs shot cap.png page=cap [kind=structured|soft|plain] [panels=six|five] [res=18] [frames=96]
//
// page=cap runs the stiff-cloth demo (web/cap.html: a cap on a turning,
// nodding head form) instead of the shirt (shot and clip).
//
// Serves web/ itself (with COOP/COEP headers, so the threads build gets
// SharedArrayBuffer). Needs the wasm builds (scripts/build-wasm.sh cloth,
// and cloth-threads for build=threads) and Playwright with Chromium; the
// demo page (shot, clip) loads three.js from cdn.jsdelivr.net.
//
// Timing runs check the 1-minute load average first and stop (exit 3) if it
// is above MAX_LOAD (default 1); they print it again at the end.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { createServer } from 'node:http';
import { readFile, mkdir } from 'node:fs/promises';
import { readFileSync, existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url)); // web/
const require = createRequire(import.meta.url);
function loadPlaywright() {
  for (const p of ['playwright', join(process.cwd(), 'node_modules/playwright')]) {
    try {
      return require(p);
    } catch {}
  }
  console.error('SKIP: playwright not installed (npm i --no-save playwright && npx playwright install chromium)');
  process.exit(0);
}
const load = () => (existsSync('/proc/loadavg') ? readFileSync('/proc/loadavg', 'utf8').trim() : 'n/a');

const [mode = 'bench', ...rest] = process.argv.slice(2);
const kv = Object.fromEntries(rest.filter((a) => a.includes('=')).map((a) => a.split(/=(.*)/s).slice(0, 2)));
const pos = rest.filter((a) => !a.includes('='));

const MIME = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.png': 'image/png' };
const server = createServer(async (req, res) => {
  const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname)).replace(/^(\.\.[/\\])+/, '');
  try {
    const body = await readFile(join(root, path));
    res.writeHead(200, {
      'content-type': MIME[extname(path)] ?? 'application/octet-stream',
      'cross-origin-opener-policy': 'same-origin',
      'cross-origin-embedder-policy': 'require-corp',
      'cross-origin-resource-policy': 'same-origin',
      'cache-control': 'no-store',
    });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end('not found');
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const base = `http://127.0.0.1:${server.address().port}`;

const { chromium } = loadPlaywright();
let code = 0;
const browser = await chromium.launch({ args: ['--enable-features=SharedArrayBuffer', '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
try {
  const page = await browser.newPage({ viewport: { width: 960, height: 720 }, deviceScaleFactor: Number(kv.dpr ?? 1) });
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  if (mode === 'bench') {
    const l0 = load();
    console.log(`LOAD start ${l0}`);
    const max = Number(process.env.MAX_LOAD ?? 1);
    if (Number(l0.split(' ')[0]) > max) {
      console.log(`FAILED load average ${l0.split(' ')[0]} is above ${max}: not timing`);
      code = 3;
    } else {
      const qs = new URLSearchParams({ build: kv.build ?? 'cloth', threads: kv.threads ?? '1', sizes: kv.sizes ?? '3000,6000,12000,20000', substeps: kv.substeps ?? '16', frames: kv.frames ?? '60', warmup: kv.warmup ?? '10', shirt: kv.shirt ?? 'pattern', ...(kv.arms ? { arms: kv.arms } : {}), ...(kv.iters ? { iters: kv.iters } : {}) });
      await page.goto(`${base}/cloth/bench.html?${qs}`);
      await page.waitForFunction(() => window.__bench, null, { timeout: 30 * 60 * 1000, polling: 500 });
      const r = await page.evaluate(() => window.__bench);
      if (r.error) {
        console.log(`FAILED bench: ${r.error}`);
        code = 1;
      } else {
        console.log(`BENCHINFO ${JSON.stringify({ info: r.info, crossOriginIsolated: r.crossOriginIsolated, inWorker: r.inWorker, hardwareConcurrency: r.hardwareConcurrency, chromium: browser.version() })}`);
        for (const row of r.rows) {
          console.log(`BENCH ${JSON.stringify(row)}`);
          if (!row.finite) {
            console.log('FAILED non-finite positions');
            code = 1;
          }
        }
      }
      console.log(`LOAD end ${load()}`);
    }
  } else if (mode === 'shot' || mode === 'clip') {
    const out = pos[0] ?? (mode === 'shot' ? 'cloth.png' : 'cloth-frames');
    const capPage = kv.page === 'cap';
    const qs = capPage
      ? new URLSearchParams({ build: kv.build ?? 'cloth', kind: kv.kind ?? 'structured', panels: kv.panels ?? 'six', res: kv.res ?? '18', autoplay: '0' })
      : new URLSearchParams({ build: kv.build ?? 'cloth', verts: kv.verts ?? '6000', preset: kv.preset ?? 'cotton', substeps: kv.substeps ?? '12', autoplay: '0', ...(kv.formColor ? { formColor: kv.formColor } : {}), ...(kv.arms ? { arms: kv.arms } : {}), ...(kv.fit ? { fit: kv.fit } : {}), ...(kv.chest ? { chest: kv.chest } : {}), ...(kv.moving ? { moving: kv.moving } : {}) });
    await page.goto(`${base}/${capPage ? 'cap' : 'cloth'}.html?${qs}`);
    await page.waitForFunction(() => window.__cloth, null, { timeout: 120000 });
    if (kv.camera) await page.evaluate((c) => window.__cloth.camera(c), kv.camera.split(',').map(Number));
    const frames = Number(kv.frames ?? (mode === 'shot' ? (capPage ? 96 : 48) : 120));
    if (mode === 'shot') {
      await page.evaluate((k) => window.__cloth.advance(k), frames);
      await page.waitForTimeout(200);
      await page.screenshot({ path: out });
      console.log(`shot ${out}`);
    } else {
      await mkdir(out, { recursive: true });
      const every = Number(kv.every ?? 1);
      for (let f = 0; f <= frames; f += every) {
        if (f > 0) await page.evaluate((k) => window.__cloth.advance(k), every);
        await page.screenshot({ path: join(out, `f${String(f).padStart(5, '0')}.png`) });
      }
      console.log(`clip ${out} (${frames / every + 1} frames)`);
    }
    const rep = await page.evaluate(() => window.__cloth.report());
    console.log(`REPORT ${JSON.stringify(rep)}`);
  } else {
    console.error(`unknown mode ${mode}`);
    code = 2;
  }
  if (errors.length) {
    console.log(`FAILED page errors:\n${errors.join('\n')}`);
    code ||= 1;
  }
} finally {
  await browser.close();
  server.close();
}
process.exit(code);
