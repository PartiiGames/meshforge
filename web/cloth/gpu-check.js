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
