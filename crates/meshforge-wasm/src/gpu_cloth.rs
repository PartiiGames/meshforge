//! The cloth on the GPU in the browser (`gpu` feature): WebGPU through
//! wgpu, the same solver as `meshforge::ops::cloth::gpu::GpuCloth`
//! (docs/gpu-cloth.md).
//!
//! JavaScript builds a [`ClothEngine`] as for the CPU (mesh, colliders,
//! pins), asks [`gpu_cloth_choice`] whether the GPU should run it, and if
//! so hands the engine to [`GpuClothEngine::create`]. The GPU engine has
//! the CPU engine's calls, but [`GpuClothEngine::advance`] returns a
//! promise: each frame runs on the GPU and the positions are read back
//! into wasm memory, where [`GpuClothEngine::positions_ptr`] points as on
//! the CPU. web/runtime/meshforge-cloth-gpu.js registers it as the "gpu"
//! cloth backend.

use crate::cloth::{vertex_normals, ClothEngine};
use meshforge::gpu::{decide, AdapterSummary, Backend, GpuDevice};
use meshforge::ops::cloth::gpu::{GpuCloth, StepError, AUTO_MIN_FREE};
use meshforge::ops::cloth::ClothCollider;
use meshforge::Point3;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

/// Which backend runs a cloth of `vertices` vertices: `"gpu"`, or why the
/// CPU does (`"cpu (no adapter)"`, `"cpu (software adapter)"`, `"cpu (below
/// size)"`, `"cpu (no gpu path)"`, `"cpu"` when asked for). `backend`:
/// `"auto"`, `"cpu"` or `"gpu"`. `has_adapter`: `navigator.gpu` gave an
/// adapter. `software`: it is a software rasteriser (`adapter.info
/// .isFallbackAdapter`, or SwiftShader / llvmpipe / WARP by name), which
/// `"auto"` never uses; `"gpu"` runs on it anyway (tests). Self-collision
/// has no GPU path yet.
#[wasm_bindgen]
pub fn gpu_cloth_choice(backend: &str, has_adapter: bool, software: bool, vertices: u32, self_collision: bool) -> Result<String, JsError> {
    let want = Backend::parse(backend).ok_or_else(|| JsError::new(&format!("backend: must be \"auto\", \"cpu\" or \"gpu\", got {backend:?}")))?;
    let adapter = has_adapter.then(|| AdapterSummary { name: String::new(), backend: "BrowserWebGpu".into(), software });
    Ok(decide(want, !self_collision, adapter.as_ref(), vertices as usize, AUTO_MIN_FREE).label().to_string())
}

struct State {
    engine: ClothEngine,
    /// The GPU solver; `None` once a GPU failure handed the cloth to the
    /// CPU (`engine` then holds it and runs every later frame).
    gpu: Option<GpuCloth>,
    normals: Vec<f32>,
    adapter: String,
    /// Why the GPU stopped, once it did (`"frame N: ..."`).
    gpu_failure: Option<String>,
}

impl State {
    /// The solver state: the GPU's copy, or the CPU's after a failure.
    fn sim(&self) -> &meshforge::ops::cloth::ClothSim {
        match &self.gpu {
            Some(g) => g.sim(),
            None => self.engine.sim_ref().expect("the CPU holds the cloth after a GPU failure"),
        }
    }
}

/// A [`ClothEngine`] stepped on the GPU. Calls that read the cloth work
/// between steps; while an `advance` promise is pending they throw.
#[wasm_bindgen]
pub struct GpuClothEngine {
    state: Rc<RefCell<Option<State>>>,
    vertices: u32,
    indices: Vec<u32>,
}

fn busy() -> JsError {
    JsError::new("cloth: a step is still running (await the previous step first)")
}

#[wasm_bindgen]
impl GpuClothEngine {
    /// Moves `engine` (colliders and pins added, not stepped yet) onto the
    /// GPU: requests a WebGPU adapter and device, builds the solver and
    /// uploads it. Rejects if WebGPU is missing or fails; the engine is
    /// then gone (build a new `ClothEngine` for the CPU).
    pub async fn create(mut engine: ClothEngine) -> Result<GpuClothEngine, JsError> {
        if engine.frame() > 0 {
            return Err(JsError::new("cloth: move the engine to the GPU before its first step"));
        }
        if engine.options().self_collision {
            return Err(JsError::new("cloth: self-collision runs on the CPU only (no GPU path yet)"));
        }
        let dev = GpuDevice::request().await.map_err(|e| JsError::new(&format!("gpu: {e}")))?;
        let adapter = dev.summary().name.clone();
        let sim = engine.prepare()?.clone();
        let refs: Vec<&ClothCollider> = engine.colliders().iter().collect();
        let gpu = GpuCloth::new(dev, &sim, &refs, None).await.map_err(|e| JsError::new(&format!("gpu: {e}")))?;
        let vertices = engine.vertex_count();
        let indices = engine.indices();
        let mut normals = vec![0.0; vertices as usize * 3];
        vertex_normals(gpu.sim().positions(), engine.render_triangles(), &mut normals);
        Ok(GpuClothEngine {
            state: Rc::new(RefCell::new(Some(State { engine, gpu: Some(gpu), normals, adapter, gpu_failure: None }))),
            vertices,
            indices,
        })
    }

    /// Simulates `frames` frames on the GPU, colliders moving as in
    /// `ClothEngine::advance`; resolves to the frames run. Positions and
    /// normals hold the last frame when it resolves. If the GPU fails
    /// (an error, a lost device, a non-finite or out-of-range result) the
    /// CPU carries on from the last good frame (`GpuCloth::resume_on_cpu`:
    /// a frame the GPU began is finished there) and runs this and every
    /// later step; `backend()` then says `"cpu (gpu failed)"` and the
    /// report has `gpu_failure`. A cloth that fails on the CPU too still
    /// rejects.
    pub fn advance(&self, frames: u32, span: u32) -> Result<js_sys::Promise, JsError> {
        if frames == 0 || frames > meshforge::ops::cloth::MAX_FRAMES {
            return Err(JsError::new(&format!("frames: must be in 1..={}", meshforge::ops::cloth::MAX_FRAMES)));
        }
        if span == 0 {
            return Err(JsError::new("span: must be at least 1"));
        }
        let mut st = self.state.borrow_mut().take().ok_or_else(busy)?;
        let cell = self.state.clone();
        Ok(wasm_bindgen_futures::future_to_promise(async move {
            st.engine.start_motion();
            let n = st.engine.colliders().len();
            let mut poses: Vec<Option<Vec<Point3>>> = vec![None; n];
            let mut result = Ok(());
            for _ in 0..frames {
                st.engine.next_poses(span, &mut poses);
                let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| p.as_deref()).collect();
                let State { engine, gpu, gpu_failure, .. } = &mut st;
                let Some(g) = gpu else {
                    if let Err(e) = engine.cpu_frame(&refs) {
                        result = Err(e);
                        break;
                    }
                    continue;
                };
                match g.step_frame_moving(engine.colliders_mut(), &refs).await {
                    Ok(()) => {}
                    Err(StepError::Cloth(e)) => {
                        result = Err(JsError::new(&e.to_string()));
                        break;
                    }
                    Err(StepError::Gpu(e)) => {
                        // The CPU carries on: a frame the GPU began is
                        // finished there, otherwise it runs this frame.
                        *gpu_failure = Some(format!("frame {}: {e}", g.sim().frame() + 1));
                        let resumed = g.resume_on_cpu(engine.colliders_mut());
                        *gpu = None;
                        match resumed {
                            Ok((sim, done)) => {
                                engine.take_sim(sim);
                                if !done {
                                    if let Err(e) = engine.cpu_frame(&refs) {
                                        result = Err(e);
                                        break;
                                    }
                                }
                            }
                            Err(e) => {
                                result = Err(JsError::new(&e.to_string()));
                                break;
                            }
                        }
                    }
                }
            }
            if st.gpu.is_some() {
                let tris = st.engine.render_triangles().to_vec();
                let State { gpu, normals, .. } = &mut st;
                vertex_normals(gpu.as_ref().expect("checked").sim().positions(), &tris, normals);
            }
            *cell.borrow_mut() = Some(st);
            match result {
                Ok(()) => Ok(JsValue::from(frames)),
                Err(e) => Err(e.into()),
            }
        }))
    }

    /// Like `advance(frames, frames)`.
    pub fn step(&self, frames: u32) -> Result<js_sys::Promise, JsError> {
        self.advance(frames, frames)
    }

    /// Sets collider `index`'s pose at the end of the next step to its
    /// rest positions moved by `matrix` (16 numbers, column-major).
    pub fn set_collider_transform(&self, index: u32, matrix: &[f32]) -> Result<(), JsError> {
        self.with_mut(|s| s.engine.set_collider_transform(index, matrix))
    }

    /// Sets collider `index`'s pose at the end of the next step: one
    /// `x, y, z` per collider vertex.
    pub fn set_collider_pose(&self, index: u32, positions: &[f32]) -> Result<(), JsError> {
        self.with_mut(|s| s.engine.set_collider_pose(index, positions))
    }

    /// Byte offset in wasm memory of the positions (`vertex_count() * 3`
    /// `f32`s), read back from the GPU after each step. Valid until the
    /// next step.
    pub fn positions_ptr(&self) -> Result<u32, JsError> {
        self.with(|s| Ok(s.sim().positions().as_ptr() as usize as u32))
    }

    /// Byte offset of the vertex normals (`vertex_count() * 3` `f32`s).
    pub fn normals_ptr(&self) -> Result<u32, JsError> {
        self.with(|s| match s.gpu {
            Some(_) => Ok(s.normals.as_ptr() as usize as u32),
            None => Ok(s.engine.normals_ptr()),
        })
    }

    /// A copy of the positions.
    pub fn positions(&self) -> Result<Vec<f32>, JsError> {
        self.with(|s| Ok(s.sim().positions().iter().flatten().copied().collect()))
    }

    /// A copy of the normals.
    pub fn normals(&self) -> Result<Vec<f32>, JsError> {
        self.with(|s| match s.gpu {
            Some(_) => Ok(s.normals.clone()),
            None => Ok(s.engine.normals()),
        })
    }

    pub fn vertex_count(&self) -> u32 {
        self.vertices
    }

    /// Render triangles (3 vertex ids each, polygons fanned).
    pub fn indices(&self) -> Vec<u32> {
        self.indices.clone()
    }

    /// Frames simulated so far.
    pub fn frame(&self) -> Result<u32, JsError> {
        self.with(|s| Ok(s.sim().frame()))
    }

    /// Heap bytes of the CPU-side copy of the simulation.
    pub fn memory_bytes(&self) -> Result<f64, JsError> {
        self.with(|s| Ok(s.sim().memory_bytes() as f64))
    }

    /// `"gpu"`, or `"cpu (gpu failed)"` once a GPU failure handed the
    /// cloth to the CPU.
    pub fn backend(&self) -> Result<String, JsError> {
        self.with(|s| Ok(if s.gpu.is_some() { "gpu" } else { "cpu (gpu failed)" }.into()))
    }

    /// As `ClothEngine::report_json`, with `backend` as [`Self::backend`],
    /// the adapter and, on the GPU, the bytes moved per frame
    /// (`upload_bytes`, `readback_bytes`); after a GPU failure
    /// `gpu_failure` says where and why.
    pub fn report_json(&self) -> Result<String, JsError> {
        self.with_mut(|s| {
            if let Some(g) = &s.gpu {
                // The engine reports on the GPU's state.
                let sim = g.sim().clone();
                s.engine.take_sim(sim);
            }
            let mut v: serde_json::Value =
                serde_json::from_str(&s.engine.report_json()).map_err(|e| JsError::new(&e.to_string()))?;
            v["adapter"] = s.adapter.clone().into();
            match &s.gpu {
                Some(g) => {
                    let (up, down) = g.last_transfer();
                    v["backend"] = "gpu".into();
                    v["upload_bytes"] = up.into();
                    v["readback_bytes"] = down.into();
                    v["gpu_stretch_iterations"] = g.stretch_iterations().into();
                    v["threads"] = 1.into();
                }
                None => {
                    v["backend"] = "cpu (gpu failed)".into();
                    v["gpu_failure"] = s.gpu_failure.clone().into();
                }
            }
            Ok(v.to_string())
        })
    }
}

impl GpuClothEngine {
    fn with<T>(&self, f: impl FnOnce(&State) -> Result<T, JsError>) -> Result<T, JsError> {
        let st = self.state.borrow();
        f(st.as_ref().ok_or_else(busy)?)
    }

    fn with_mut<T>(&self, f: impl FnOnce(&mut State) -> Result<T, JsError>) -> Result<T, JsError> {
        let mut st = self.state.borrow_mut();
        f(st.as_mut().ok_or_else(busy)?)
    }
}
