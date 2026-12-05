// Records a demo headlessly: Chromium (Playwright, no window) renders each
// frame of index.html?video=N, and the frames are piped to ffmpeg.
//
//   npm install                      # playwright 1.57 + three 0.170
//   node record.mjs 1 --out out      # -> out/meshforge-1-build.mp4, .png sheet, .json times
//   node record.mjs 3 --stills 5,12  # stills only, for checking
//
// MESHFORGE_DIR: the browser runtime folder (default: the published 0.3.1
// Partii folder; scripts/partii-release.sh builds one from a checkout).
// SPDX-License-Identifier: MIT OR Apache-2.0
import { createServer } from 'node:http';
import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { spawn } from 'node:child_process';
import { extname, join, normalize, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '../..');
const args = process.argv.slice(2);
const video = args[0] || '1';
const opt = (k, d) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : d; };
const outDir = opt('--out', join(here, 'out'));
const stills = opt('--stills', null);
const fps = +opt('--fps', '30');
// --segment NAME: record only from the page's segments[NAME] (seconds) to the end, to <base>-seg-NAME.mp4.
const segment = opt('--segment', null);
const mfDir = process.env.MESHFORGE_DIR || '/home/k2/k2-agents/shared/modelii/meshforge-partii-0.3.1';
const names = { 1: '1-build', 2: '2-skin', 3: '3-cloth', '3cc0': '3-cloth-cc0', 4: '4-scenery', 5: '5-machine', '5v2': '5-machine-v2', 6: '6-weights', '6s': '6s-shoulder', L: 'launch' };
const [VW, VH] = opt('--size', '1920x1080').split('x').map(Number);
const tag = VW === 1920 && VH === 1080 ? '' : `-${VW}x${VH}`;
// --beat NAME (video B): one clip of the launch film, out/meshforge-beat-NAME.mp4.
const beat = opt('--beat', null);

const roots = {
  '/mf/': mfDir,
  '/three/': join(here, 'node_modules/three'),
  '/cc0/': join(repo, 'testdata/cc0/makehuman'),
  '/': here,
};
const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.json': 'application/json', '.obj': 'text/plain', '.txt': 'text/plain' };
const server = createServer(async (req, res) => {
  const url = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  const prefix = Object.keys(roots).find((p) => url.startsWith(p));
  const rel = normalize(url.slice(prefix.length)).replace(/^(\.\.[/\\])+/, '');
  try {
    const body = await readFile(join(roots[prefix], rel || 'index.html'));
    res.writeHead(200, { 'content-type': types[extname(rel)] || 'application/octet-stream' });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end();
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const port = server.address().port;

const browser = await chromium.launch({
  headless: true,
  args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
});
const page = await browser.newPage({ viewport: { width: VW, height: VH }, deviceScaleFactor: 1 });
const errors = [];
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
page.on('pageerror', (e) => errors.push(String(e)));
await page.goto(`http://127.0.0.1:${port}/index.html?video=${video}&w=${VW}&h=${VH}${beat ? `&beat=${beat}` : ''}${process.env.QS || ''}`);
await page.waitForFunction(() => window.demoReady === true);
const report = await page.evaluate(() => window.prepare());
report.video = video;
report.recorded = new Date().toISOString();
report.renderer = await page.evaluate(() => {
  const gl = document.querySelector('canvas').getContext('webgl2');
  const ext = gl.getExtension('WEBGL_debug_renderer_info');
  return ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER);
});
await mkdir(outDir, { recursive: true });
const base = join(outDir, `meshforge-${beat ? `beat-${beat}` : names[video]}${tag}`);
console.log(JSON.stringify(report, null, 1));

const frame = async (t, type = 'jpeg') => {
  await page.evaluate((x) => window.renderAt(x), t);
  return page.screenshot(type === 'jpeg' ? { type, quality: 92 } : { type });
};

if (stills) {
  for (const t of stills.split(',').map(Number)) {
    await writeFile(`${base}-t${t}.png`, await frame(t, 'png'));
  }
} else {
  const total = Math.round(report.duration * fps);
  const first = segment ? Math.ceil(report.segments[segment] * fps - 1e-6) : 0;
  report.first_frame = first;
  const sheetAt = segment ? new Set() : new Set(Array.from({ length: 6 }, (_, i) => Math.round(((i + 0.5) / 6) * (total - 1))));
  const ff = spawn('nice', ['-n', '10', 'ffmpeg', '-y', '-loglevel', 'error', '-f', 'image2pipe', '-framerate', String(fps), '-c:v', 'mjpeg', '-i', '-',
    '-c:v', 'libx264', '-preset', 'medium', '-crf', '20', '-pix_fmt', 'yuv420p', '-threads', '2', '-an', '-movflags', '+faststart', segment ? `${base}-seg-${segment}.mp4` : `${base}.mp4`], { stdio: ['pipe', 'inherit', 'inherit'] });
  const done = new Promise((r, j) => ff.on('close', (c) => (c === 0 ? r() : j(new Error(`ffmpeg exit ${c}`)))));
  const sheet = [];
  for (let i = first; i < total; i++) {
    const img = await frame(i / fps);
    if (!ff.stdin.write(img)) await new Promise((r) => ff.stdin.once('drain', r));
    if (sheetAt.has(i)) {
      const p = `${base}-sheet-${sheet.length}.jpg`;
      await writeFile(p, img);
      sheet.push(p);
    }
    if (i % 150 === 0) console.error(`frame ${i}/${total}`);
  }
  ff.stdin.end();
  await done;
  // 6 frames, 3 x 2, each 640 x 360.
  if (!segment) await new Promise((r, j) => {
    const p = spawn('ffmpeg', ['-y', '-loglevel', 'error', ...sheet.flatMap((f) => ['-i', f]), '-filter_complex',
      `${sheet.map((_, i) => `[${i}:v]scale=640:${Math.round(640 * VH / VW)}[v${i}]`).join(';')};${sheet.map((_, i) => `[v${i}]`).join('')}xstack=inputs=6:layout=0_0|w0_0|w0+w1_0|0_h0|w0_h0|w0+w1_h0`, `${base}-sheet.png`], { stdio: 'inherit' });
    p.on('close', (c) => (c === 0 ? r() : j(new Error(`sheet exit ${c}`))));
  });
  const { unlink } = await import('node:fs/promises');
  for (const f of sheet) await unlink(f);
  report.frames = total;
  report.fps = fps;
}
report.console_errors = errors;
await writeFile(segment ? `${base}-seg-${segment}.json` : `${base}.json`, JSON.stringify(report, null, 1));
if (errors.length) console.error('console errors:', errors);
await browser.close();
server.close();
