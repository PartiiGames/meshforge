// The GPU cloth backend in headless Chromium with WebGPU (a software
// adapter, SwiftShader, if the box has no GPU): correctness and fallback,
// never timing.
//
//   node web/test/cloth-gpu-headless.mjs [verts=1500] [frames=30] [substeps=16]
//
// Needs the cloth-gpu wasm build (scripts/build-wasm.sh cloth-gpu) and
// Playwright with Chromium (CHROMIUM=/path/to/chrome to pick the binary).
// Checks:
//   - "gpu" (forced) runs on the adapter and stays close to the CPU: strain,
//     penetrations and pin drift, and the distance to the CPU's positions
//     against the CPU's own spread (6 or 12 against 8 stretch iterations);
//   - "auto" on a software adapter runs on the CPU, reason
//     "cpu (software adapter)";
//   - without navigator.gpu: "auto" runs on the CPU ("cpu (no adapter)") and
//     "gpu" throws backend_unavailable.
// Prints CHECK lines; exits 1 on any FAILED.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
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
const kv = Object.fromEntries(process.argv.slice(2).filter((a) => a.includes('=')).map((a) => a.split(/=(.*)/s).slice(0, 2)));

const MIME = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json' };
const server = createServer(async (req, res) => {
  if (req.url === '/favicon.ico') {
    res.writeHead(204);
    res.end();
    return;
  }
  const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname)).replace(/^(\.\.[/\\])+/, '');
  try {
    const body = await readFile(join(root, path));
    res.writeHead(200, { 'content-type': MIME[extname(path)] ?? 'application/octet-stream', 'cache-control': 'no-store' });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end('not found');
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
// WebGPU needs a secure context: http://127.0.0.1 is one.
const base = `http://127.0.0.1:${server.address().port}`;

let failed = 0;
const check = (name, ok, detail) => {
  console.log(`CHECK ${ok ? 'OK' : 'FAILED'} ${name}: ${detail}`);
  if (!ok) failed++;
};

const { chromium } = loadPlaywright();
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {}),
  args: ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--ignore-gpu-blocklist'],
});
try {
  const errors = [];
  const page = await browser.newPage();
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  page.on('response', (res) => res.status() >= 400 && errors.push(`${res.status()} ${res.url()}`));
  const qs = new URLSearchParams({ verts: kv.verts ?? '1500', frames: kv.frames ?? '30', substeps: kv.substeps ?? '16' });
  await page.goto(`${base}/cloth/gpu-check.html?${qs}`);
  await page.waitForFunction(() => window.__check, null, { timeout: 20 * 60 * 1000, polling: 500 });
  const r = await page.evaluate(() => window.__check);
  console.log(`RESULT ${JSON.stringify(r)}`);
  if (r.error) {
    check('page', false, r.error);
  } else {
    console.log(`BROWSER ${browser.version()} adapter ${JSON.stringify(r.probe)}`);
    check('adapter', Boolean(r.probe), r.probe ? `${r.probe.name} (software: ${r.probe.software})` : 'no WebGPU adapter');
    check('gpu-ran', r.gpu?.backend === 'gpu' && r.gpu.frame === r.frames, r.gpuError ?? `backend ${r.gpu?.backend}, ${r.gpu?.frame} frames`);
    if (r.gpu) {
      const c = r.cpu;
      const g = r.gpu;
      // The CPU's own spread: how far its result moves with 6 or 12 stretch
      // iterations instead of 8 (the GPU runs 12 coloured iterations).
      const s = { mean_mm: Math.max(r.cpu6.vs_cpu.mean_mm, r.cpu12.vs_cpu.mean_mm), max_mm: Math.max(r.cpu6.vs_cpu.max_mm, r.cpu12.vs_cpu.max_mm) };
      check('finite', g.finite && c.finite, `gpu ${g.finite}, cpu ${c.finite}`);
      check('p95-strain', g.p95_strain <= 1.25 * c.p95_strain + 0.002, `gpu ${g.p95_strain.toFixed(4)} cpu ${c.p95_strain.toFixed(4)} (cpu 6 iterations ${r.cpu6.p95_strain.toFixed(4)})`);
      check('max-strain', g.max_strain <= 1.5 * c.max_strain + 0.01, `gpu ${g.max_strain.toFixed(4)} cpu ${c.max_strain.toFixed(4)}`);
      check('penetrations', g.penetrations <= c.penetrations + 2, `gpu ${g.penetrations} cpu ${c.penetrations}`);
      check('pin-drift', g.pin_drift < 1e-4, `gpu ${g.pin_drift}`);
      check('shape-mean', g.vs_cpu.mean_mm <= 1.5 * s.mean_mm + 0.5, `gpu-cpu mean ${g.vs_cpu.mean_mm.toFixed(2)} mm (cpu 6 or 12 vs 8 iterations ${s.mean_mm.toFixed(2)} mm; gpu vs cpu 12 ${r.gpu_vs_cpu12.mean_mm.toFixed(2)} mm)`);
      check('shape-max', g.vs_cpu.max_mm <= 3 * s.max_mm + 2, `gpu-cpu max ${g.vs_cpu.max_mm.toFixed(2)} mm (cpu 6 or 12 vs 8 iterations ${s.max_mm.toFixed(2)} mm; gpu vs cpu 12 ${r.gpu_vs_cpu12.max_mm.toFixed(2)} mm)`);
      console.log(`INFO ms/frame (software adapter, not timing): cpu ${c.ms_median.toFixed(1)} gpu ${g.ms_median.toFixed(1)}; bytes/frame up ${g.upload_bytes} down ${g.readback_bytes}`);
    }
    if (r.probe?.software) {
      check('auto-software', r.auto.backend === 'cpu' && r.auto.choice?.reason === 'cpu (software adapter)', JSON.stringify(r.auto));
    } else if (r.probe) {
      console.log(`INFO auto on a hardware adapter: ${JSON.stringify(r.auto)}`);
    }
  }
  // No WebGPU at all.
  const ctx = await browser.newContext();
  await ctx.addInitScript(() => {
    Object.defineProperty(Navigator.prototype, 'gpu', { get: () => undefined, configurable: true });
  });
  const p2 = await ctx.newPage();
  p2.on('pageerror', (e) => errors.push(String(e)));
  await p2.goto(`${base}/cloth/gpu-check.html?mode=nogpu`);
  await p2.waitForFunction(() => window.__check, null, { timeout: 5 * 60 * 1000, polling: 500 });
  const n = await p2.evaluate(() => window.__check);
  console.log(`RESULT-NOGPU ${JSON.stringify(n)}`);
  check('nogpu-auto', !n.error && n.hasGpu === false && n.auto.backend === 'cpu' && n.auto.choice?.reason === 'cpu (no adapter)' && n.auto.frame === 1, JSON.stringify(n.auto ?? n.error));
  check('nogpu-forced', n.forced?.error === 'backend_unavailable', JSON.stringify(n.forced));
  if (errors.length) check('page-errors', false, errors.join(' | '));
} finally {
  await browser.close();
  server.close();
}
console.log(failed ? `FAILED ${failed} check(s)` : 'ALL CHECKS OK');
process.exit(failed ? 1 : 0);
