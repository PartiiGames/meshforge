// Start-up and memory measurements of the shipped wasm builds under node
// (scripts/budgets.sh runs it; see docs/budgets.md). One JSON object on
// stdout per call; exit 1 on any failure.
//
//   node wasm.mjs init <pkg.js> <bg.wasm> <runs>    median of <runs> fresh processes
//   node wasm.mjs init-once <pkg.js> <bg.wasm>      one fresh-process sample (used by init)
//   node wasm.mjs prop <pkg.js> <bg.wasm> <props/x.json>
//   node wasm.mjs body <pkg.js> <bg.wasm> <body.glb>
//
// init: WebAssembly.compile of the bytes, then wasm-bindgen's initSync
// (instantiate + start), then our init: `new Session()` for the full build,
// `build_info()` for builds without the command API. Each sample is a fresh
// node process, so nothing is cached between samples.
//
// prop: applies the batch one command at a time through Session.apply_json
// (each must answer ok), then export_glb. body: auto_weights_glb on the
// glb. Both report the wasm linear memory at the end (it only grows, so it
// is the high-water mark), the peak V8 heap sampled after every call, and
// the process's peak RSS. Run one prop per process so the high-water marks
// are per prop.
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { pathToFileURL, fileURLToPath } from 'node:url';
import { basename } from 'node:path';

const [mode, pkgJs, wasmPath, arg] = process.argv.slice(2);
const usage = 'usage: node wasm.mjs init|init-once|prop|body <pkg.js> <bg.wasm> [runs|props.json|body.glb]';
if (!mode || !pkgJs || !wasmPath) {
  console.error(usage);
  process.exit(2);
}

const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};
const round = (x, d = 3) => Math.round(x * 10 ** d) / 10 ** d;
const fail = (msg) => {
  console.error(`wasm.mjs ${mode}: ${msg}`);
  process.exit(1);
};

let heapPeak = 0;
const sampleHeap = () => {
  const h = process.memoryUsage().heapUsed;
  if (h > heapPeak) heapPeak = h;
};

async function load() {
  const bytes = readFileSync(wasmPath);
  const t0 = performance.now();
  const module = await WebAssembly.compile(bytes);
  const t1 = performance.now();
  const pkg = await import(pathToFileURL(pkgJs).href);
  const t2 = performance.now();
  pkg.initSync({ module });
  const t3 = performance.now();
  let session = null;
  if (pkg.Session) session = new pkg.Session();
  else pkg.build_info();
  const t4 = performance.now();
  return {
    pkg,
    session,
    times: { compile_ms: t1 - t0, import_js_ms: t2 - t1, instantiate_ms: t3 - t2, our_init_ms: t4 - t3, total_ms: t4 - t0 },
  };
}

const mem = (pkg) => ({
  wasm_memory_bytes: pkg.wasm_memory_bytes(),
  js_heap_peak_bytes: heapPeak,
  rss_peak_bytes: process.resourceUsage().maxRSS * 1024,
});

if (mode === 'init-once') {
  const { times } = await load();
  console.log(JSON.stringify(times));
} else if (mode === 'init') {
  const runs = Number(arg || 20);
  if (!(runs >= 1)) fail(`bad runs '${arg}'`);
  const self = fileURLToPath(import.meta.url);
  const samples = [];
  for (let i = 0; i < runs; i++) {
    const out = execFileSync(process.execPath, [self, 'init-once', pkgJs, wasmPath], { encoding: 'utf8' });
    samples.push(JSON.parse(out));
  }
  const res = { build: basename(wasmPath), runs };
  for (const k of Object.keys(samples[0])) {
    const xs = samples.map((s) => s[k]);
    res[`${k}_median`] = round(median(xs));
    res[`${k}_min`] = round(Math.min(...xs));
    res[`${k}_max`] = round(Math.max(...xs));
  }
  console.log(JSON.stringify(res));
} else if (mode === 'prop') {
  const cmds = JSON.parse(readFileSync(arg, 'utf8'));
  const { pkg, session } = await load();
  if (!session) fail('this build has no Session (command API); use the full build');
  sampleHeap();
  const t0 = performance.now();
  for (const [i, c] of cmds.entries()) {
    const r = JSON.parse(session.apply_json(JSON.stringify(c)));
    sampleHeap();
    if (!r.ok) fail(`${basename(arg)} command ${i} (${c.op}) failed: ${JSON.stringify(r.error)}`);
  }
  const r = JSON.parse(session.apply_json('{"op":"export_glb"}'));
  sampleHeap();
  if (!r.ok) fail(`${basename(arg)} export_glb failed: ${JSON.stringify(r.error)}`);
  const ms = performance.now() - t0;
  const [, , totalFaces] = session.limits();
  console.log(JSON.stringify({ prop: basename(arg, '.json'), commands: cmds.length, faces: totalFaces, glb_bytes: r.result.glb_bytes, ms: round(ms), ...mem(pkg) }));
} else if (mode === 'body') {
  const glb = readFileSync(arg);
  const { pkg } = await load();
  if (!pkg.auto_weights_glb) fail('this build has no auto_weights_glb (weights feature)');
  sampleHeap();
  const t0 = performance.now();
  const res = pkg.auto_weights_glb(glb, new Uint8Array(0), '{}');
  sampleHeap();
  const ms = performance.now() - t0;
  const report = JSON.parse(res.report_json());
  if (!res.ok()) fail(`auto_weights_glb failed: ${JSON.stringify(report.error)}`);
  const out = res.glb();
  sampleHeap();
  console.log(JSON.stringify({ body: basename(arg, '.glb'), vertices: report.vertices, triangles: report.triangles, joints: report.joints, glb_bytes: out.length, ms: round(ms), ...mem(pkg) }));
} else {
  console.error(usage);
  process.exit(2);
}
