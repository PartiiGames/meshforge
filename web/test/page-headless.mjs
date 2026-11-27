// Headless browser check of the preview page (never opens a window).
// Needs Playwright with Chromium installed (e.g. `npm i -g playwright` and
// `npx playwright install chromium`), a built web/pkg, and network access
// to cdn.jsdelivr.net for three.js.
//
//   node web/test/page-headless.mjs [screenshot.png]
//
// Serves web/ on a local port, loads the page in headless Chromium, drives
// it through window.__meshforge, and checks that geometry, selection colours
// and timings update without rebuilding the scene.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { execSync } from 'node:child_process';
import { extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

function loadPlaywright() {
  const require = createRequire(import.meta.url);
  try {
    return require('playwright');
  } catch {
    const root = execSync('npm root -g').toString().trim();
    return require(join(root, 'playwright'));
  }
}

const webDir = fileURLToPath(new URL('..', import.meta.url));
const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm', '.css': 'text/css' };
const server = createServer(async (req, res) => {
  const path = normalize(join(webDir, decodeURIComponent(new URL(req.url, 'http://x').pathname)));
  if (!path.startsWith(webDir)) return res.writeHead(403).end();
  try {
    const body = await readFile(path.endsWith('/') ? join(path, 'index.html') : path);
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream' }).end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const url = `http://127.0.0.1:${server.address().port}/index.html`;

const { chromium } = loadPlaywright();
const browser = await chromium.launch({ headless: true, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });

try {
  await page.goto(url);
  await page.waitForFunction(() => window.__meshforge?.ready, null, { timeout: 30000 });

  const state = () => page.evaluate(() => {
    const m = window.__meshforge;
    const out = {};
    for (const [name, o] of m.objects) {
      const g = o.mesh.geometry;
      const col = g.getAttribute('color').array;
      let selectedTris = 0;
      for (let i = 0; i < col.length; i += 9) if (col[i] > 0.9) selectedTris++;
      out[name] = {
        verts: g.getAttribute('position').count,
        selectedTris,
        maxY: (() => { const p = g.getAttribute('position').array; let y = -Infinity; for (let i = 1; i < p.length; i += 3) y = Math.max(y, p[i]); return y; })(),
        geometryUuid: g.uuid,
        points: o.points.visible,
      };
    }
    return { out, children: m.scene.children.length, last: m.last && { apply: m.last.apply, buffers: m.last.buffers, ok: m.last.reply.ok } };
  });
  const run = (cmd) => page.evaluate((c) => window.__meshforge.run(c), cmd);

  let s = await state();
  assert.equal(s.out.box.verts, 36, 'cube: 12 flat triangles');
  const uuid = s.out.box.geometryUuid;
  const children = s.children;

  let r = await run({ op: 'select', object: 'box', select: { faces_facing: [0, 1, 0] } });
  assert.equal(r.ok, true);
  s = await state();
  assert.equal(s.out.box.selectedTris, 2, 'top face highlighted');

  r = await run({ op: 'transform', object: 'box', translate: [0, 0.5, 0] });
  s = await state();
  assert.equal(s.out.box.maxY, 1.0);
  assert.equal(s.out.box.geometryUuid, uuid, 'same BufferGeometry object');
  assert.equal(s.children, children, 'scene graph unchanged');

  r = await run({ op: 'select', object: 'box', select: { in_box: { min: [-1, 0.9, -1], max: [1, 2, 1] }, domain: 'vertices' } });
  s = await state();
  assert.equal(s.out.box.points, true, 'vertex selection drawn as points');
  assert.equal(s.out.box.selectedTris, 0);

  r = await run({ op: 'delete_faces', object: 'box', faces: [3] });
  s = await state();
  assert.equal(s.out.box.verts, 30, 'resized attribute after delete');

  r = await run({ op: 'undo' });
  s = await state();
  assert.equal(s.out.box.verts, 36);

  // Timing on a 40k-quad grid: move every vertex.
  await run({ op: 'create_primitive', kind: 'grid', name: 'plane', nx: 200, ny: 200, size_x: 6, size_y: 6, center: [0, -1, 0] });
  await run({ op: 'select', object: 'plane', select: { all: true } });
  const times = [];
  for (let i = 0; i < 10; i++) {
    await run({ op: 'transform', object: 'plane', translate: [0, 0.01, 0] });
    s = await state();
    times.push(s.last.apply + s.last.buffers);
  }
  times.sort((a, b) => a - b);
  console.log(`40k-quad transform, median wasm apply + buffer update: ${times[5].toFixed(2)} ms`);
  await run({ op: 'delete_object', object: 'plane' });

  // Modifier stack: the surface shows the evaluated mesh, the cage carries
  // the selection and picking; edits only rewrite buffers.
  r = await run({ op: 'add_modifier', object: 'box', modifier: { type: 'bevel', width: 0.1, segments: 3, angle_deg: 30 } });
  assert.equal(r.ok, true, JSON.stringify(r));
  const cageState = () => page.evaluate(() => {
    const o = window.__meshforge.objects.get('box');
    const col = o.cage.geometry.getAttribute('color').array;
    let sel = 0;
    for (let i = 0; i < col.length; i += 9) if (col[i] > 0.9) sel++;
    return { visible: o.cage.visible, verts: o.cage.geometry.getAttribute('position').count, sel, mods: o.mods };
  });
  s = await state();
  assert.ok(s.out.box.verts > 36 * 4, `evaluated bevel drawn (${s.out.box.verts} render verts)`);
  assert.equal(s.out.box.geometryUuid, uuid, 'same BufferGeometry after add_modifier');
  let c = await cageState();
  assert.deepEqual([c.visible, c.verts, c.mods], [true, 36, 1], 'cage drawn over the evaluated mesh');
  await run({ op: 'select', object: 'box', select: { faces_facing: [0, 1, 0] } });
  c = await cageState();
  s = await state();
  assert.equal(c.sel, 2, 'selection painted on the cage');
  assert.equal(s.out.box.selectedTris, 0, 'evaluated surface stays neutral');
  const mtimes = [];
  for (let i = 0; i < 10; i++) {
    await run({ op: 'transform', object: 'box', translate: [0, 0.01, 0] });
    s = await state();
    mtimes.push(s.last.apply + s.last.buffers);
  }
  mtimes.sort((a, b) => a - b);
  console.log(`bevelled cube, cage edit + re-evaluate + buffer update: median ${mtimes[5].toFixed(2)} ms`);
  assert.equal(s.out.box.geometryUuid, uuid, 'same BufferGeometry during modifier edits');
  const hidden = await page.evaluate(() => { document.getElementById('cage').click(); const o = window.__meshforge.objects.get('box'); return !o.cage.visible && !o.cageWire.visible; });
  assert.equal(hidden, true, 'cage toggle hides the cage');
  await page.evaluate(() => document.getElementById('cage').click());
  r = await run({ op: 'remove_modifier', object: 'box', index: 0 });
  s = await state();
  c = await cageState();
  assert.equal(s.out.box.verts, 36);
  assert.equal(c.visible, false, 'no cage without modifiers');

  r = await run({ op: 'extrude', object: 'box', faces: [3], distance: 0.3 });
  assert.ok(r.ok || r.error.code === 'not_implemented');
  const wire = await page.evaluate(() => { document.getElementById('wire').click(); return [...window.__meshforge.objects.values()].every((o) => o.wire.visible); });
  assert.equal(wire, true, 'wireframe toggle');
  await run({ op: 'select', object: 'box', select: { faces_facing: [0, 1, 0], within_deg: 60 } });
  await page.waitForTimeout(300);
  if (process.argv[2]) await page.screenshot({ path: process.argv[2] });
  assert.deepEqual(errors, [], 'no page errors');
  console.log('page-headless: ok');
} finally {
  await browser.close();
  server.close();
}
