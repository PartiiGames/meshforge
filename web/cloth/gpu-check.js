// The GPU cloth backend against the CPU in the browser: the demo's shirt on
// the turning dress form, the same frames on "cpu" and on "gpu" (forced, so
// a software adapter runs it too), plus which backend "auto" picks and why.
// Driven by web/test/cloth-gpu-headless.mjs. Correctness only, not timing.
//
// SPDX-License-Identifier: MIT OR Apache-2.0
import { createApi } from '../runtime/meshforge-core.js';
import { registerGpuCloth, lastGpuClothChoice, probeWebGpu } from '../runtime/meshforge-cloth-gpu.js';
import { tshirt, dressForm, formMatrix } from './garment.js';

export async function runGpuCheck({ verts = 1500, frames = 30, substeps = 16 } = {}) {
  const glue = await import('../pkg-cloth-gpu/meshforge_cloth_gpu.js');
  const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL('../pkg-cloth-gpu/meshforge_cloth_gpu_bg.wasm', import.meta.url), moduleUrl: import.meta.url });
  await mf.init();
  registerGpuCloth(mf);
  const probe = await probeWebGpu();
  const form = dressForm(48);
  const shirt = tshirt({ targetVerts: verts });
  const make = (backend, extra = {}) =>
    mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], preset: 'cotton', substeps, fps: 30, backend, ...extra });
  const run = async (backend, extra) => {
    const c = await make(backend, extra);
    const ms = [];
    for (let f = 1; f <= frames; f++) {
      c.setColliderTransform(0, formMatrix(f / 30));
      const t = performance.now();
      await c.step(1);
      ms.push(performance.now() - t);
    }
    const x = Float32Array.from(c.positions);
    const nrm = c.normals;
    let finite = true;
    for (let i = 0; i < x.length; i++) finite &&= Number.isFinite(x[i]) && Number.isFinite(nrm[i]);
    const out = { backend: c.backend, frame: c.frame, report: c.report(), x, finite, ms_median: ms.sort((a, b) => a - b)[ms.length >> 1] };
    c.free();
    return out;
  };
  const dist = (a, b) => {
    let max = 0;
    let sum = 0;
    for (let i = 0; i < a.length; i += 3) {
      const d = Math.hypot(a[i] - b[i], a[i + 1] - b[i + 1], a[i + 2] - b[i + 2]);
      max = Math.max(max, d);
      sum += d;
    }
    return { max_mm: max * 1e3, mean_mm: (sum / (a.length / 3)) * 1e3 };
  };
  const cpu = await run('cpu');
  const cpu6 = await run('cpu', { stretchIterations: 6 });
  const cpu12 = await run('cpu', { stretchIterations: 12 });
  let gpu = null;
  let gpuError = null;
  try {
    gpu = await run('gpu');
  } catch (e) {
    gpuError = `${e.code ?? ''} ${e.message ?? e}`;
  }
  const auto = await make('auto');
  const autoBackend = auto.backend;
  auto.free();
  const slim = (r) => r && { backend: r.backend, frame: r.frame, finite: r.finite, ms_median: r.ms_median, p95_strain: r.report.p95_strain, max_strain: r.report.max_strain, penetrations: r.report.penetrations, pin_drift: r.report.pin_drift, adapter: r.report.adapter, upload_bytes: r.report.upload_bytes, readback_bytes: r.report.readback_bytes };
  return {
    probe: probe && { name: probe.name, software: probe.software },
    vertices: shirt.positions.length / 3,
    frames,
    substeps,
    cpu: slim(cpu),
    cpu6: { ...slim(cpu6), vs_cpu: dist(cpu6.x, cpu.x) },
    cpu12: { ...slim(cpu12), vs_cpu: dist(cpu12.x, cpu.x) },
    gpu_vs_cpu12: gpu && dist(gpu.x, cpu12.x),
    gpu: gpu && { ...slim(gpu), vs_cpu: dist(gpu.x, cpu.x) },
    gpuError,
    auto: { backend: autoBackend, choice: lastGpuClothChoice() },
  };
}

/** Without WebGPU: "auto" must pick the CPU and say why; "gpu" must throw. */
export async function runNoGpuCheck() {
  const glue = await import('../pkg-cloth-gpu/meshforge_cloth_gpu.js');
  const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL('../pkg-cloth-gpu/meshforge_cloth_gpu_bg.wasm', import.meta.url), moduleUrl: import.meta.url });
  await mf.init();
  registerGpuCloth(mf);
  const shirt = tshirt({ targetVerts: 600 });
  const opts = (backend) => ({ mesh: shirt, colliders: [dressForm(24)], pins: [{ vertices: shirt.pins, collider: 0 }], backend });
  const auto = await mf.cloth(opts('auto'));
  await auto.step(1);
  const out = { hasGpu: 'gpu' in navigator && Boolean(navigator.gpu), auto: { backend: auto.backend, choice: lastGpuClothChoice(), frame: auto.frame } };
  auto.free();
  try {
    const g = await mf.cloth(opts('gpu'));
    out.forced = { backend: g.backend };
    g.free();
  } catch (e) {
    out.forced = { error: e.code, message: e.message };
  }
  return out;
}

/**
 * GPU failure mid-run (web/test/cloth-gpu-headless.mjs wraps WebGPU in an
 * init script): `fault` "lost" destroys the device after frame `at - 1`,
 * "map" makes the readback of frame `at` reject, "none" injects nothing.
 * Every pose and step is queued without awaiting (set(m1); step(); set(m2);
 * step(); ...), so poses queued while the failed step runs must still
 * apply. Compared with the same frames on the CPU.
 */
// Column-major: a turn of `yawDeg` about the vertical axis, then `tx` m
// along x.
function moveMatrix(tx, yawDeg) {
  const a = (yawDeg * Math.PI) / 180;
  const [c, s] = [Math.cos(a), Math.sin(a)];
  return [c, 0, -s, 0, 0, 1, 0, 0, s, 0, c, 0, tx, 0, 0, 1];
}

function pinGap(a, b) {
  let max = Infinity;
  let at = 0;
  if (a.length === b.length) {
    max = 0;
    a.forEach((p, i) => {
      const d = Math.hypot(p[0] - b[i][0], p[1] - b[i][1], p[2] - b[i][2]) * 1e3;
      if (d > max) [max, at] = [d, i + 1];
    });
  }
  return { max_mm: max, frame: at, frames: a.length };
}

export async function runFaultCheck({ verts = 600, frames = 12, substeps = 16, fault = 'none', at = 5 } = {}) {
  const glue = await import('../pkg-cloth-gpu/meshforge_cloth_gpu.js');
  const mf = createApi(glue, { variant: 'cloth', wasmUrl: new URL('../pkg-cloth-gpu/meshforge_cloth_gpu_bg.wasm', import.meta.url), moduleUrl: import.meta.url });
  await mf.init();
  registerGpuCloth(mf);
  const form = dressForm(32);
  const shirt = tshirt({ targetVerts: verts });
  const make = (backend, extra = {}) =>
    mf.cloth({ mesh: shirt, colliders: [form], pins: [{ vertices: shirt.pins, collider: 0 }], preset: 'cotton', substeps, fps: 30, backend, ...extra });
  // A few big moves, frames apart, each held: one queued for the frame the
  // fault hits (`at`). A pose lost in the hand-over leaves the form (and
  // the pins it carries) centimetres off from then on.
  const moves = new Map([
    [2, moveMatrix(0.03, 10)],
    [at, moveMatrix(-0.03, -10)],
    [at + 3, moveMatrix(0.01, 0)],
  ]);
  // The pins' mean position after each frame (they ride the form).
  const pinTrack = (c, track) => {
    const x = c.positions;
    let sx = 0, sy = 0, sz = 0;
    for (const v of shirt.pins) {
      sx += x[3 * v];
      sy += x[3 * v + 1];
      sz += x[3 * v + 2];
    }
    const k = shirt.pins.length;
    track.push([sx / k, sy / k, sz / k]);
  };
  const reference = async (extra) => {
    const c = await make('cpu', extra);
    const pins = [];
    for (let f = 1; f <= frames; f++) {
      if (moves.has(f)) c.setColliderTransform(0, moves.get(f));
      await c.step(1);
      pinTrack(c, pins);
    }
    const x = Float32Array.from(c.positions);
    c.free();
    return { x, pins };
  };
  const dist = (a, b) => {
    let max = 0;
    let sum = 0;
    for (let i = 0; i < a.length; i += 3) {
      const d = Math.hypot(a[i] - b[i], a[i + 1] - b[i + 1], a[i + 2] - b[i + 2]);
      max = Math.max(max, d);
      sum += d;
    }
    return { max_mm: max * 1e3, mean_mm: (sum / (a.length / 3)) * 1e3 };
  };
  const { x: cpu, pins: cpuPins } = await reference();
  const { x: cpu12 } = await reference({ stretchIterations: 12 });
  const c = await make('gpu');
  window.__mapCount = 0;
  window.__failMapAt = fault === 'map' ? at : 0;
  const seen = [];
  const rejected = [];
  const steps = [];
  const gpuPins = [];
  for (let f = 1; f <= frames; f++) {
    if (moves.has(f)) c.setColliderTransform(0, moves.get(f));
    const onFrame = (_frame, cl) => {
      pinTrack(cl, gpuPins);
      if (fault === 'lost' && f === at - 1) window.__dev?.destroy();
    };
    steps.push(c.step(1, onFrame).then((r) => seen.push(r.frame), (e) => rejected.push(`${f}: ${e.code ?? ''} ${e.message ?? e}`)));
  }
  await Promise.all(steps);
  window.__failMapAt = 0;
  const x = Float32Array.from(c.positions);
  let finite = true;
  for (let i = 0; i < x.length; i++) finite &&= Number.isFinite(x[i]);
  const report = c.report();
  const out = {
    fault,
    at,
    frames,
    seen,
    rejected,
    frame: c.frame,
    backend: c.backend,
    fallback: c.fallback,
    report: { backend: report.backend, gpu_failure: report.gpu_failure ?? null, fallback: report.fallback },
    finite,
    vs_cpu: dist(x, cpu),
    spread: dist(cpu12, cpu),
    // The largest per-frame gap between the GPU cloth's pins and the
    // CPU's (mm), and the frame it is at: a lost or late pose shows here.
    pins_vs_cpu: pinGap(gpuPins, cpuPins),
    hadDevice: Boolean(window.__dev),
  };
  c.free();
  return out;
}
