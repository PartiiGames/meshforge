// Headless Chromium check that the three.js preview page lights a model from
// every side: no face renders near-black from any view angle (including
// straight from below), metals included, and faces still differ in shade.
// Never opens a window. Needs Playwright + Chromium (as jam-headless.mjs)
// and network for three.js from jsdelivr.
//
//   scripts/partii-release.sh 0.3.2      # the release folder it serves
//   node web/runtime/test/lighting-headless.mjs [--dir web] [--shots <out dir>]
//
// --dir: the folder holding the preview page (index.html, app.js); default
// the newest release folder (dist-dir.mjs). --shots: writes cube-below.png,
// cube-34-above.png, metal-sphere.png and metal-sphere-below.png there.
//
// For each view (6 axis views, 8 corner views) it screenshots the canvas and
// reads the median of a small patch at the centre of every face that faces
// the camera. It fails if a patch's luminance is below MIN_LUMA, or if the
// patch is the background (checked by painting the background magenta: the
// patch must not change to it).
import { createServer } from 'node:http';
import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { extname, join, normalize, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { distDir } from './dist-dir.mjs';

const MIN_LUMA = 0.15; // of white, sRGB-encoded output
const MAX_LUMA = 0.95; // a matte cube face this bright is washed out (white)
const MIN_SPREAD = 0.04; // brightest minus darkest face seen from 3/4 above: shapes still read

const root = fileURLToPath(new URL('../../../', import.meta.url));
const args = process.argv.slice(2);
const opt = (k) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : undefined; };
const dir = resolve(root, opt('--dir') ?? distDir(root)) + '/';
const shots = opt('--shots');

function loadPlaywright() {
  const require = createRequire(import.meta.url);
  try {
    return require('playwright');
  } catch {
    return require(join(execSync('npm root -g').toString().trim(), 'playwright'));
  }
}

const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css' };
const server = createServer(async (req, res) => {
  const path = normalize(join(dir, decodeURIComponent(new URL(req.url, 'http://x').pathname)));
  if (!path.startsWith(dir)) return res.writeHead(403).end();
  try {
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream' }).end(await readFile(path));
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));

const { chromium } = loadPlaywright();
const browser = await chromium.launch({ headless: true, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width: 1180, height: 700 } });
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });

const failures = [];
const fail = (msg) => { failures.push(msg); console.log(`FAIL ${msg}`); };

// Directions the camera looks from: 6 axis views, 8 corners.
const VIEWS = [
  ['+X', [1, 0, 0]], ['-X', [-1, 0, 0]], ['+Y', [0, 1, 0]], ['-Y (below)', [0, -1, 0]], ['+Z', [0, 0, 1]], ['-Z', [0, 0, -1]],
];
for (const x of [1, -1]) for (const y of [1, -1]) for (const z of [1, -1]) VIEWS.push([`corner ${x > 0 ? '+' : '-'}X${y > 0 ? '+' : '-'}Y${z > 0 ? '+' : '-'}Z`, [x, y, z]]);
const CUBE_FACES = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];

try {
  await page.goto(`http://127.0.0.1:${server.address().port}/index.html`);
  await page.waitForFunction(() => window.__meshforge?.ready && window.__meshforge.objects.get('box'), null, { timeout: 30000 });
  const box = await page.locator('#view canvas').boundingBox();
  // Only the model in front of the background: hide the grid and axes.
  await page.evaluate(() => {
    for (const o of window.__meshforge.scene.children) if (/Helper$/.test(o.type)) o.visible = false;
  });

  // Places the camera `dist` from the origin along `dir` and waits for frames.
  const look = (dir, dist) => page.evaluate(async ([d, dist]) => {
    const { camera } = window.__meshforge;
    const l = Math.hypot(...d);
    camera.position.set((d[0] / l) * dist, (d[1] / l) * dist, (d[2] / l) * dist);
    camera.lookAt(0, 0, 0);
    for (let i = 0; i < 4; i++) await new Promise((r) => requestAnimationFrame(r));
  }, [dir, dist]);

  // Screen position (CSS px in the canvas) of world points.
  const project = (pts) => page.evaluate(([pts, w, h]) => {
    const { camera } = window.__meshforge;
    camera.updateMatrixWorld();
    return pts.map((p) => {
      const v = camera.position.clone().set(...p).project(camera);
      return [((v.x + 1) / 2) * w, ((1 - v.y) / 2) * h];
    });
  }, [pts, box.width, box.height]);

  // Median sRGB colour (0-1) of a 9x9 patch around each point, from a screenshot.
  const sample = async (pts) => {
    const png = await page.screenshot({ clip: box });
    return page.evaluate(async ([b64, pts, cssWidth]) => {
      const img = await createImageBitmap(await (await fetch(`data:image/png;base64,${b64}`)).blob());
      const c = new OffscreenCanvas(img.width, img.height);
      const g = c.getContext('2d');
      g.drawImage(img, 0, 0);
      const sx = img.width / cssWidth; // screenshot pixels per CSS px (1 here)
      return pts.map(([x, y]) => {
        const d = g.getImageData(Math.round(x * sx) - 4, Math.round(y * sx) - 4, 9, 9).data;
        const ch = [[], [], []];
        for (let i = 0; i < d.length; i += 4) for (let k = 0; k < 3; k++) ch[k].push(d[i + k] / 255);
        return ch.map((a) => a.sort((p, q) => p - q)[a.length >> 1]);
      });
    }, [png.toString('base64'), pts, box.width]);
  };
  const luma = (c) => 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  // Paints the background magenta (or back): a patch that turns magenta
  // shows background, not the model.
  const magenta = (on) => page.evaluate(async (on) => {
    const sc = window.__meshforge.scene;
    if (on) { window.__bgSaved = sc.background.clone(); sc.background.setRGB(1, 0, 1); } else sc.background.copy(window.__bgSaved);
    for (let i = 0; i < 3; i++) await new Promise((r) => requestAnimationFrame(r));
  }, on);
  const isMagenta = (c) => c[0] > 0.5 && c[2] > 0.5 && c[1] < 0.35;

  // Checks every listed point (world) in one view: bright enough, not background.
  async function checkView(what, dir, dist, points, shot) {
    await look(dir, dist);
    const px = await project(points.map((p) => p.at));
    const seen = await sample(px);
    if (shot && shots) await page.screenshot({ clip: box, path: join(shots, shot) });
    await magenta(true);
    const behind = await sample(px);
    await magenta(false);
    const out = [];
    points.forEach((p, i) => {
      const l = luma(seen[i]);
      const where = `${what} ${p.label}`;
      out.push(l);
      if (isMagenta(behind[i]) || isMagenta(seen[i])) fail(`${where}: sampled the background, not the model`);
      if (l < MIN_LUMA) fail(`${where}: luminance ${l.toFixed(3)} < ${MIN_LUMA} (rgb ${seen[i].map((x) => x.toFixed(2))})`);
    });
    console.log(`${what.padEnd(22)} ${points.map((p, i) => `${p.label} ${out[i].toFixed(3)}`).join('  ')}`);
    return out;
  }

  // 1. The default cube (1 unit, centred): every face that faces the camera.
  if (shots) await mkdir(shots, { recursive: true });
  for (const [label, dir] of VIEWS) {
    const faces = CUBE_FACES.filter((n) => n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2] > 0);
    const shot = label === '-Y (below)' ? 'cube-below.png' : label === 'corner +X+Y+Z' ? 'cube-34-above.png' : undefined;
    const l = await checkView(`cube ${label}`, dir, 3.2, faces.map((n) => ({ label: `face ${n.join(',')}`, at: n.map((x) => x * 0.5) })), shot);
    l.forEach((x, i) => { if (x > MAX_LUMA) fail(`cube ${label} face ${faces[i].join(',')}: luminance ${x.toFixed(3)} > ${MAX_LUMA}, washed out`); });
    if (label.startsWith('corner') && dir[1] > 0) {
      const spread = Math.max(...l) - Math.min(...l);
      if (spread < MIN_SPREAD) fail(`cube ${label}: faces differ by only ${spread.toFixed(3)} in luminance (< ${MIN_SPREAD}); lighting too flat to read the shape`);
    }
  }

  // 2. A metal sphere (metallic 1, roughness 0.2): metals show only what
  // they reflect, so without an environment they go black.
  const r = await page.evaluate(() => window.__meshforge.run({ op: 'create_primitive', kind: 'uv_sphere', name: 'ball', segments: 48, rings: 24 }));
  if (!r.ok) fail(`create sphere: ${JSON.stringify(r)}`);
  await page.evaluate(() => {
    const m = window.__meshforge;
    m.objects.get('box').mesh.visible = false;
    m.objects.get('box').wire.visible = false;
    const ball = m.objects.get('ball').mesh;
    const mat = ball.material.clone();
    mat.vertexColors = false;
    mat.color.setRGB(0.8, 0.8, 0.82);
    mat.metalness = 1;
    mat.roughness = 0.2;
    ball.material = mat;
  });
  for (const [label, dir] of VIEWS) {
    const shot = label === 'corner +X+Y+Z' ? 'metal-sphere.png' : label === '-Y (below)' ? 'metal-sphere-below.png' : undefined;
    // The point of the sphere facing the camera, and two points 30 degrees off it.
    const l = Math.hypot(...dir);
    const n = dir.map((x) => x / l);
    const side = Math.abs(n[1]) > 0.9 ? [1, 0, 0] : [0, 1, 0];
    const t = [n[1] * side[2] - n[2] * side[1], n[2] * side[0] - n[0] * side[2], n[0] * side[1] - n[1] * side[0]];
    const tl = Math.hypot(...t);
    const off = (s) => n.map((x, k) => (Math.cos(Math.PI / 6) * x + s * Math.sin(Math.PI / 6) * (t[k] / tl)) * 0.5);
    await checkView(`metal ${label}`, dir, 3.2, [
      { label: 'centre', at: n.map((x) => x * 0.5) },
      { label: '+30deg', at: off(1) },
      { label: '-30deg', at: off(-1) },
    ], shot);
  }

  if (errors.length) fail(`page errors: ${errors.join(' | ')}`);
} catch (e) {
  fail(`exception: ${e.stack ?? e}${errors.length ? `; page errors: ${errors.join(' | ')}` : ''}`);
} finally {
  await browser.close();
  server.close();
}

if (failures.length) {
  console.log(`FAILED lighting: ${failures.length} problem(s)`);
  process.exit(1);
}
console.log(`ok lighting: no face below luminance ${MIN_LUMA} from 14 views (cube and metal sphere)${shots ? `; shots in ${shots}` : ''}`);
