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

use crate::cloth::{vertex_normals, ClothEngine, ReportOpts};
use meshforge::gpu::{decide, AdapterSummary, Backend, GpuDevice};
use meshforge::ops::cloth::gpu::{GpuCloth, StepError, AUTO_MIN_FREE};
use meshforge::ops::cloth::ClothCollider;
use meshforge::Point3;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

/// Which backend runs a cloth of `free_vertices` free (unpinned) vertices,
/// the size the native choice goes by: `"gpu"`, or why the
/// CPU does (`"cpu (no adapter)"`, `"cpu (software adapter)"`, `"cpu (below
/// size)"`, `"cpu (no gpu path)"`, `"cpu"` when asked for). `backend`:
/// `"auto"`, `"cpu"` or `"gpu"`. `has_adapter`: `navigator.gpu` gave an
/// adapter. `software`: it is a software rasteriser (`adapter.info
/// .isFallbackAdapter`, or SwiftShader / llvmpipe / WARP by name), which
/// `"auto"` never uses; `"gpu"` runs on it anyway (tests). Self-collision
/// has no GPU path yet.
#[wasm_bindgen]
pub fn gpu_cloth_choice(backend: &str, has_adapter: bool, software: bool, free_vertices: u32, self_collision: bool) -> Result<String, JsError> {
    let want = Backend::parse(backend).ok_or_else(|| JsError::new(&format!("backend: must be \"auto\", \"cpu\" or \"gpu\", got {backend:?}")))?;
    let adapter = has_adapter.then(|| AdapterSummary { name: String::new(), backend: "BrowserWebGpu".into(), software });
    Ok(decide(want, !self_collision, adapter.as_ref(), free_vertices as usize, AUTO_MIN_FREE).label().to_string())
}

struct State {
    /// Colliders, pins and motion; it holds the solver only once a GPU
    /// failure handed the cloth to the CPU (then it runs every later
    /// frame). Before that the GPU cloth holds the only CPU-side copy.
    engine: ClothEngine,
    /// The GPU solver; `None` after a GPU failure.
    gpu: Option<GpuCloth>,
    adapter: String,
    /// Why the CPU could not take over (it could not finish the frame the
    /// GPU began): every later step rejects with it.
    dead: Option<String>,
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

/// The last finished frame, readable while a step runs (the solver state
/// is with the step then).
struct Shown {
    positions: Vec<f32>,
    normals: Vec<f32>,
    frame: u32,
    memory: f64,
    /// Why the GPU handed the cloth to the CPU (`"frame N: ..."`), once it
    /// did.
    gpu_failure: Option<String>,
    /// Why the cloth can no longer step, once it cannot.
    dead: Option<String>,
    /// The last report computed (`report_json` while a step runs).
    report: Option<String>,
}

impl Shown {
    fn update(&mut self, st: &State) {
        let sim = st.sim();
        for (o, p) in self.positions.chunks_exact_mut(3).zip(sim.positions()) {
            o.copy_from_slice(p);
        }
        vertex_normals(sim.positions(), st.engine.render_triangles(), &mut self.normals);
        self.frame = sim.frame();
        self.dead.clone_from(&st.dead);
        // The one CPU-side copy of the solver, and four vertex buffers of
        // f32 x, y, z: this frame's positions and normals here, the
        // engine's start positions and normals.
        let n3 = self.positions.len();
        self.memory = (sim.memory_bytes() + 4 * 4 * n3) as f64;
    }
}

/// A [`ClothEngine`] stepped on the GPU. While an `advance` promise is
/// pending the reads (positions, normals, frame, memory) give the last
/// finished frame, and `report_json` the last report computed.
#[wasm_bindgen]
pub struct GpuClothEngine {
    state: Rc<RefCell<Option<State>>>,
    shown: Rc<RefCell<Shown>>,
    /// Set by `free()`: a step in flight stops before its next frame.
    freed: Rc<Cell<bool>>,
    vertices: u32,
    indices: Vec<u32>,
}

impl Drop for GpuClothEngine {
    fn drop(&mut self) {
        self.freed.set(true);
    }
}

fn busy() -> JsError {
    JsError::new("busy: a step is still running (await the previous step first)")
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
        engine.prepare()?;
        let sim = engine.take_sim_out().expect("prepared above");
        let refs: Vec<&ClothCollider> = engine.colliders().iter().collect();
        let gpu = GpuCloth::from_sim(dev, sim, &refs, None).await.map_err(|e| JsError::new(&format!("gpu: {e}")))?;
        let vertices = engine.vertex_count();
        let indices = engine.indices();
        let st = State { engine, gpu: Some(gpu), adapter, dead: None };
        let n = vertices as usize * 3;
        let mut shown = Shown { positions: vec![0.0; n], normals: vec![0.0; n], frame: 0, memory: 0.0, gpu_failure: None, dead: None, report: None };
        shown.update(&st);
        Ok(GpuClothEngine {
            state: Rc::new(RefCell::new(Some(st))),
            shown: Rc::new(RefCell::new(shown)),
            freed: Rc::new(Cell::new(false)),
            vertices,
            indices,
        })
    }

    /// `ClothEngine::check_frames`: refuses (field `frames`) a step of
    /// `frames` frames past the work budget, without running anything.
    #[wasm_bindgen(js_name = check_work)]
    pub fn check_frames(&self, frames: u32) -> Result<(), JsError> {
        match self.state.borrow().as_ref() {
            Some(st) => st.engine.check_work(frames),
            None => Err(busy()),
        }
    }

    /// Simulates `frames` frames on the GPU, colliders moving as in
    /// `ClothEngine::advance`; resolves to the frames run. Positions and
    /// normals hold the last frame when it resolves. If the GPU fails
    /// (an error, a lost device, a non-finite or out-of-range result) the
    /// CPU carries on from the last good frame (`GpuCloth::resume_on_cpu`:
    /// a frame the GPU began is finished there) and runs this and every
    /// later step; `backend()` then says `"cpu (gpu failed)"` and
    /// `gpu_failure()` where and why. A cloth that fails on the CPU too
    /// rejects; if the CPU cannot even finish the frame the GPU began, the
    /// cloth stays at its last good frame and every later step rejects.
    /// `free()` during a step stops it before its next frame (it rejects
    /// with "freed").
    pub fn advance(&self, frames: u32, span: u32) -> Result<js_sys::Promise, JsError> {
        if frames == 0 || frames > meshforge::ops::cloth::MAX_FRAMES {
            return Err(JsError::new(&format!("frames: must be in 1..={}", meshforge::ops::cloth::MAX_FRAMES)));
        }
        if span == 0 {
            return Err(JsError::new("span: must be at least 1"));
        }
        // The same work budget as the CPU engine (before the state is taken).
        if let Some(st) = self.state.borrow().as_ref() {
            st.engine.check_work(frames)?;
        }
        let mut st = self.state.borrow_mut().take().ok_or_else(busy)?;
        if let Some(why) = &st.dead {
            let e = dead_error(why);
            *self.state.borrow_mut() = Some(st);
            return Err(e);
        }
        let cell = self.state.clone();
        let shown = self.shown.clone();
        let freed = self.freed.clone();
        Ok(wasm_bindgen_futures::future_to_promise(async move {
            st.engine.start_motion();
            let n = st.engine.colliders().len();
            let mut poses: Vec<Option<Vec<Point3>>> = vec![None; n];
            let mut result = Ok(());
            for _ in 0..frames {
                if freed.get() {
                    result = Err(JsError::new("freed: the cloth was freed during the step"));
                    break;
                }
                st.engine.next_poses(span, &mut poses);
                let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| p.as_deref()).collect();
                let State { engine, gpu, dead, .. } = &mut st;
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
                        let why = format!("frame {}: {e}", g.sim().frame() + 1);
                        shown.borrow_mut().gpu_failure = Some(why);
                        match g.resume_on_cpu(engine.colliders_mut()) {
                            Ok((sim, done)) => {
                                engine.take_sim(sim);
                                *gpu = None;
                                if !done {
                                    if let Err(e) = engine.cpu_frame(&refs) {
                                        result = Err(e);
                                        break;
                                    }
                                }
                            }
                            Err(e) => {
                                // The cloth stays at its last good frame
                                // (the GPU's copy); no later step runs.
                                engine.take_sim(g.sim().clone());
                                *gpu = None;
                                let why = format!("the CPU could not finish the frame the GPU began ({e})");
                                result = Err(JsError::new(&format!("cloth: {why}")));
                                *dead = Some(why);
                                break;
                            }
                        }
                    }
                }
            }
            shown.borrow_mut().update(&st);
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
    /// Refused once the cloth is dead (no step runs any more).
    pub fn set_collider_transform(&self, index: u32, matrix: &[f32]) -> Result<(), JsError> {
        self.with_live(|s| s.engine.set_collider_transform(index, matrix))
    }

    /// Sets collider `index`'s pose at the end of the next step: one
    /// `x, y, z` per collider vertex. Refused once the cloth is dead.
    pub fn set_collider_pose(&self, index: u32, positions: &[f32]) -> Result<(), JsError> {
        self.with_live(|s| s.engine.set_collider_pose(index, positions))
    }

    /// Byte offset in wasm memory of the positions (`vertex_count() * 3`
    /// `f32`s) of the last finished frame. Valid until the next step ends.
    pub fn positions_ptr(&self) -> u32 {
        self.shown.borrow().positions.as_ptr() as usize as u32
    }

    /// Byte offset of the vertex normals (`vertex_count() * 3` `f32`s).
    pub fn normals_ptr(&self) -> u32 {
        self.shown.borrow().normals.as_ptr() as usize as u32
    }

    /// A copy of the positions.
    pub fn positions(&self) -> Vec<f32> {
        self.shown.borrow().positions.clone()
    }

    /// A copy of the normals.
    pub fn normals(&self) -> Vec<f32> {
        self.shown.borrow().normals.clone()
    }

    pub fn vertex_count(&self) -> u32 {
        self.vertices
    }

    /// Render triangles (3 vertex ids each, polygons fanned).
    pub fn indices(&self) -> Vec<u32> {
        self.indices.clone()
    }

    /// Frames simulated so far (the last finished frame).
    pub fn frame(&self) -> u32 {
        self.shown.borrow().frame
    }

    /// Heap bytes held on the CPU side: the solver's state (one copy:
    /// the GPU cloth's, or the CPU's after a failure) and the positions
    /// and normals of the last finished frame.
    pub fn memory_bytes(&self) -> f64 {
        self.shown.borrow().memory
    }

    /// `"gpu"`, or `"cpu (gpu failed)"` once a GPU failure handed the
    /// cloth to the CPU.
    pub fn backend(&self) -> String {
        if self.shown.borrow().gpu_failure.is_some() { "cpu (gpu failed)" } else { "gpu" }.into()
    }

    /// Where and why the GPU handed the cloth to the CPU (`"frame N:
    /// ..."`), or `undefined` while it runs on the GPU.
    pub fn gpu_failure(&self) -> Option<String> {
        self.shown.borrow().gpu_failure.clone()
    }

    /// Why the cloth can no longer step (the CPU could not finish the
    /// frame the GPU began), or `undefined` while it can. Steps and pose
    /// setters then reject with it.
    pub fn dead(&self) -> Option<String> {
        self.shown.borrow().dead.clone()
    }

    /// As `ClothEngine::report_json`, with `backend` as [`Self::backend`],
    /// the adapter and, on the GPU, the bytes moved per frame
    /// (`upload_bytes`, `readback_bytes`); after a GPU failure
    /// `gpu_failure` says where and why, and on a cloth that can no
    /// longer step `dead` why not. While a step runs: the last report
    /// computed (an error, "busy", if there is none yet).
    pub fn report_json(&self) -> Result<String, JsError> {
        self.report_with(ReportOpts::default())
    }

    /// As `ClothEngine::report_json_with` (worst edges, crossings, the
    /// crossing scan's cap), with
    /// the fields of `report_json`. While a step runs: the last report
    /// computed, whichever options it had.
    pub fn report_json_with(&self, worst_edges: u32, crossings: bool, crossing_tests: u32) -> Result<String, JsError> {
        let o = ReportOpts::new(worst_edges, crossings, crossing_tests).map_err(|m| JsError::new(&m))?;
        self.report_with(o)
    }
}

impl GpuClothEngine {
    fn report_with(&self, o: ReportOpts) -> Result<String, JsError> {
        let guard = self.state.borrow();
        let Some(s) = guard.as_ref() else {
            return self.shown.borrow().report.clone().ok_or_else(busy);
        };
        let mut v = s.engine.report_value_for(Some(s.sim()), o);
        v["adapter"] = s.adapter.clone().into();
        if let Some(why) = &s.dead {
            v["dead"] = why.clone().into();
        }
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
                v["gpu_failure"] = self.shown.borrow().gpu_failure.clone().into();
            }
        }
        let out = v.to_string();
        self.shown.borrow_mut().report = Some(out.clone());
        Ok(out)
    }
}

fn dead_error(why: &str) -> JsError {
    JsError::new(&format!("cloth: {why}; build a new cloth"))
}

impl GpuClothEngine {
    /// `f` on the state, unless a step holds it (busy) or the cloth is
    /// dead.
    fn with_live<T>(&self, f: impl FnOnce(&mut State) -> Result<T, JsError>) -> Result<T, JsError> {
        let mut st = self.state.borrow_mut();
        let s = st.as_mut().ok_or_else(busy)?;
        if let Some(why) = &s.dead {
            return Err(dead_error(why));
        }
        f(s)
    }
}
