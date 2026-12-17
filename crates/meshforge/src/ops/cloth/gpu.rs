//! Cloth on the GPU (feature `gpu`): the CPU solver's substep in WGSL
//! compute shaders (`cloth.wgsl`), for a cloth without self-collision.
//!
//! [`GpuCloth`] wraps a [`ClothSim`]: the CPU sim builds the constraints,
//! binds pins and keeps the frame bookkeeping (speeds, rest, report); the
//! GPU runs the substeps. After every frame the positions and velocities
//! come back to the CPU sim (the transfer is part of the frame time), so
//! [`ClothSim::report`], `write_back` and the rest work unchanged, and if
//! the GPU fails the CPU sim carries on from the last good frame
//! ([`GpuCloth::resume_on_cpu`]).
//!
//! What differs from the CPU, by design (see `docs/gpu-cloth.md`):
//! stretch and shear are solved by graph colour (Gauss-Seidel within a
//! colour's independent set) instead of the CPU's mesh-order block sweeps,
//! and GPU arithmetic (fused multiply-adds, `atan2`) differs in the last
//! bits. The result matches the CPU's within the quality metrics, not bit
//! for bit; the CPU stays the deterministic reference.

use std::sync::Arc;

use super::{color, ClothCollider, ClothError, ClothSim, Stretch, PLANE_REFRESH};
use crate::gpu::{GpuDevice, GpuError, OneShot};
use crate::math::Point3;
use crate::MAX_COORDINATE;

const SHADER: &str = include_str!("cloth.wgsl");
const HDR: usize = 12;
const PLANE: usize = 20;
/// Colour ranges the shader's uniform holds (stretch + iso + bend).
const MAX_RANGES: usize = 192;
/// Uniform offset alignment for the per-dispatch step records.
const STEP_ALIGN: u64 = 256;

/// How the GPU runs a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuMode {
    /// One workgroup runs the whole frame in one dispatch, with barriers
    /// between phases: no dispatch overhead, but one GPU core. Small cloths.
    OneGroup,
    /// One dispatch per phase and colour: the whole GPU, about 80
    /// dispatches per substep.
    PerPhase,
}

/// Free vertices from which `backend: auto` runs cloth on the GPU (on real
/// hardware). `None` until measured faster on a real GPU, transfer included
/// (docs/gpu-cloth.md): until then `auto` stays on the CPU.
pub const AUTO_MIN_FREE: Option<usize> = None;

/// Stretch iterations on the GPU per CPU iteration: coloured stretch moves
/// a correction about one edge per colour, the CPU's ordered sweeps along a
/// whole chain, so the GPU needs more to match the CPU's strain. 1.5x
/// (8 -> 12) measured: p95 strain at or below the CPU's on the cap scene
/// (docs/gpu-cloth.md, "Accuracy").
pub fn gpu_stretch_iterations(cpu: u32) -> u32 {
    (cpu * 3).div_ceil(2)
}

/// Free vertices up to which [`GpuMode::OneGroup`] is the default.
/// Placeholder until measured on a real GPU (docs/gpu-cloth.md).
pub const ONE_GROUP_MAX_FREE: usize = 4096;

/// A [`ClothSim`] whose substeps run on the GPU.
pub struct GpuCloth {
    sim: ClothSim,
    dev: Arc<GpuDevice>,
    mode: GpuMode,
    iters: u32,
    n: usize,
    n_free: usize,
    n_col: usize,
    n_bind: usize,
    ranges: Vec<(u32, u32)>,
    ns: usize,
    ni: usize,
    nb: usize,
    state: wgpu::Buffer,
    col: wgpu::Buffer,
    col_words: usize,
    frame_u: wgpu::Buffer,
    steps: wgpu::Buffer,
    steps_key: Option<(bool, u32)>,
    step_index: StepIndex,
    readback: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    bind: wgpu::BindGroup,
    params: wgpu::Buffer,
    data: wgpu::Buffer,
    work: wgpu::Buffer,
    pipes: Pipes,
    /// The window-0 collider snapshot on the GPU is current (static frames).
    static_ready: bool,
    /// Bytes sent to and read from the GPU in the last frame.
    last_upload: usize,
    last_download: usize,
    /// A moving frame begun on the sim (`begin_moving_frame`) that did not
    /// finish on the GPU (it failed, or its future was dropped): its plane
    /// window, for the CPU to finish it.
    pending_win: Option<u32>,
    /// Why this sim no longer runs GPU frames: a GPU failure, a cancelled
    /// frame, or an explicit `resume_on_cpu` (the GPU state may hold a
    /// rejected or unfinished frame). Set while a frame is in flight.
    failed: Option<String>,
    /// [`GpuCloth::resume_on_cpu`] has run since the failure: `self.sim` is
    /// the CPU state to carry on from; whether it finished the frame.
    resumed: Option<bool>,
}

/// The deepest collider BVH the shader's traversal stack (64 entries)
/// holds.
const MAX_BVH_DEPTH: usize = 63;

/// Test-only faults, to check the CPU fallback.
#[cfg(test)]
pub(crate) mod fault {
    use std::cell::Cell;
    /// What to break.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Fault {
        /// An error outside any error scope while building (an oversize
        /// buffer): what wgpu's default handler would panic on.
        UncapturedAtSetup,
        /// The same at this frame (1-based).
        UncapturedAtFrame(u32),
        /// Non-finite positions read back at this frame.
        NonFiniteAtFrame(u32),
        /// A free vertex read back at x = 2e9 (finite, past
        /// MAX_COORDINATE) at this frame.
        HugeAtFrame(u32),
        /// A collider BVH reported one level deeper than the GPU holds at
        /// this frame (the builder cannot make one in a test).
        DeepBvhAtFrame(u32),
        /// The frame never finishes (its future stays pending) at this
        /// frame, to drop it mid-flight.
        StallAtFrame(u32),
        /// The CPU substeps in `resume_on_cpu` blow up (a free vertex set
        /// to NaN before them, so `end_frame` calls the frame unstable).
        UnstableOnResume,
    }
    thread_local! {
        pub(crate) static FAULT: Cell<Option<Fault>> = const { Cell::new(None) };
    }
    pub(crate) fn get() -> Option<Fault> {
        FAULT.with(|f| f.get())
    }
    pub(crate) fn set(f: Option<Fault>) {
        FAULT.with(|c| c.set(f));
    }
}

/// An error outside any error scope (test faults only).
#[cfg(test)]
fn break_device(device: &wgpu::Device) {
    let _ = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fault: oversize"),
        size: device.limits().max_buffer_size.saturating_add(1 << 20),
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
}

struct Pipes {
    small: wgpu::ComputePipeline,
    predict: wgpu::ComputePipeline,
    stretch: wgpu::ComputePipeline,
    iso: wgpu::ComputePipeline,
    bend: wgpu::ComputePipeline,
    attach: wgpu::ComputePipeline,
    refresh: wgpu::ComputePipeline,
    bind: wgpu::ComputePipeline,
    collide: wgpu::ComputePipeline,
}

#[derive(Default, Clone, Copy)]
struct StepIndex {
    stretch: usize,
    iso: usize,
    bend: usize,
    refresh: usize,
    bind: usize,
    collide: usize,
}

fn bytes_u32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn fail(e: impl std::fmt::Display) -> GpuError {
    GpuError::Failed(e.to_string())
}

impl GpuCloth {
    /// Copies `sim` to the GPU with its colliders (the same list, in the
    /// same order, every frame). `mode` `None` picks by size.
    /// [`GpuError::Unsupported`] for a case the GPU path does not cover
    /// (self-collision; the stiff-cloth options: shape matching,
    /// `solver_iterations` above 1, `chebyshev_rho`, `bend_links`; more
    /// than 128 colours of a kind): run it on the CPU.
    pub async fn new(
        dev: Arc<GpuDevice>,
        sim: &ClothSim,
        colliders: &[&ClothCollider],
        mode: Option<GpuMode>,
    ) -> Result<GpuCloth, GpuError> {
        Self::from_sim(dev, sim.clone(), colliders, mode).await
    }

    /// As [`GpuCloth::new`], taking `sim` (no copy: the GPU cloth then
    /// holds the only CPU-side state).
    pub async fn from_sim(
        dev: Arc<GpuDevice>,
        sim: ClothSim,
        colliders: &[&ClothCollider],
        mode: Option<GpuMode>,
    ) -> Result<GpuCloth, GpuError> {
        if sim.selfc.is_some() {
            return Err(GpuError::Unsupported("self-collision runs on the CPU only".into()));
        }
        if sim.target.is_some() {
            return Err(GpuError::Unsupported("the target pull runs on the CPU only".into()));
        }
        if sim.stiff.is_some() {
            return Err(GpuError::Unsupported(
                "shape matching, solver_iterations, chebyshev_rho and bend_links run on the CPU only".into(),
            ));
        }
        if let Some(c) = colliders.iter().find(|c| c.gpu_bvh_depth() > MAX_BVH_DEPTH) {
            return Err(GpuError::Unsupported(format!(
                "a collider BVH is {} levels deep, the GPU traversal holds {MAX_BVH_DEPTH}",
                c.gpu_bvh_depth()
            )));
        }
        // Faults from earlier work on the device do not count; one during
        // this setup, or a lost device, does.
        let seen = dev.fault_count();
        if let Some(why) = dev.fault_since(seen) {
            return Err(GpuError::Failed(why));
        }
        let n = sim.x.len();
        let n_free = sim.free.len();
        let n_col = colliders.len();
        let n_bind = sim.motion.as_deref().map_or(0, |m| m.binds.len());
        // Stretch by graph colour (the CPU sweeps blocks in mesh order).
        let sc = color(sim.stretch.clone(), |k: &Stretch| [k.i, k.j, u32::MAX, u32::MAX], n);
        let overflow = |len: usize, from: usize| from < len;
        if overflow(sc.items.len(), sc.serial_from)
            || overflow(sim.iso.items.len(), sim.iso.serial_from)
            || overflow(sim.bend.items.len(), sim.bend.serial_from)
        {
            return Err(GpuError::Unsupported("constraints need more than 128 colours".into()));
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        ranges.extend(sc.ranges.iter().map(|&(s, e)| (s as u32, e as u32)));
        let ns = ranges.len();
        ranges.extend(sim.iso.ranges.iter().map(|&(s, e)| (s as u32, e as u32)));
        let ni = ranges.len() - ns;
        ranges.extend(sim.bend.ranges.iter().map(|&(s, e)| (s as u32, e as u32)));
        let nb = ranges.len() - ns - ni;
        if ranges.len() > MAX_RANGES {
            return Err(GpuError::Unsupported(format!("{} colours, the GPU path holds {MAX_RANGES}", ranges.len())));
        }

        // Constraint data.
        let mut d: Vec<u32> = Vec::new();
        let o_w = d.len();
        d.extend(sim.w.iter().map(|w| w.to_bits()));
        let o_free = d.len();
        d.extend_from_slice(&sim.free);
        let o_stretch = d.len();
        for k in &sc.items {
            d.extend([k.i, k.j, k.rest.to_bits(), k.inv_denom.to_bits(), k.at.to_bits()]);
        }
        let o_iso = d.len();
        for k in &sim.iso.items {
            d.extend_from_slice(&k.v);
            d.extend(k.c.map(f32::to_bits));
            d.push(k.neg_inv_denom.to_bits());
        }
        let o_bend = d.len();
        for k in &sim.bend.items {
            d.extend_from_slice(&k.v);
            d.push(k.rest.to_bits());
            d.push(k.alpha.to_bits());
        }
        // Attachments by free vertex (CSR, in the CPU's order).
        let o_att_start = d.len();
        let mut slot_of = vec![u32::MAX; n];
        for (k, &i) in sim.free.iter().enumerate() {
            slot_of[i as usize] = k as u32;
        }
        let mut start = vec![0u32; n_free + 1];
        for a in &sim.attach {
            start[slot_of[a.v as usize] as usize + 1] += 1;
        }
        for k in 0..n_free {
            start[k + 1] += start[k];
        }
        // The CPU list is in free-vertex order already; check, to be safe.
        let ordered = sim.attach.windows(2).all(|w| slot_of[w[0].v as usize] <= slot_of[w[1].v as usize]);
        if !ordered {
            return Err(GpuError::Unsupported("attachments out of order".into()));
        }
        d.extend_from_slice(&start);
        let o_att = d.len();
        for a in &sim.attach {
            d.extend([a.pin, a.dist.to_bits()]);
        }
        let o_bind = d.len();
        if let Some(m) = sim.motion.as_deref() {
            d.extend(m.binds.iter().map(|b| b.0));
        }
        if d.is_empty() {
            d.push(0);
        }

        // Work: lam, planes, plane_from + reach.
        let o_lam = 0usize;
        let o_planes = sc.items.len();
        let o_from = o_planes + n_free * n_col * PLANE;
        let work_len = (o_from + n_free * 4).max(1);

        let h = 1.0 / (sim.opts.fps * sim.opts.substeps as f32);
        let g = sim.opts.gravity;
        let gl = crate::math::length(g);
        let mut p: Vec<u32> = Vec::with_capacity(36 + 4 * MAX_RANGES);
        p.extend([n as u32, n_free as u32, n_col as u32, n_bind as u32]);
        p.extend([ns as u32, ni as u32, nb as u32, (!sim.attach.is_empty()) as u32]);
        p.extend([o_w, o_free, o_stretch, o_iso].map(|x| x as u32));
        p.extend([o_bend, o_att_start, o_att, o_bind].map(|x| x as u32));
        p.extend([o_lam as u32, o_planes as u32, o_from as u32, 0]);
        p.extend([h, libm::expf(-sim.opts.damping * h), sim.opts.thickness, sim.opts.friction].map(f32::to_bits));
        p.extend([g[0], g[1], g[2], gl].map(f32::to_bits));
        let iters = gpu_stretch_iterations(sim.opts.stretch_iterations);
        p.extend([iters, sim.opts.substeps, 0, 0]);
        p.extend([h * PLANE_REFRESH as f32, 0.0, 0.0, 0.0].map(f32::to_bits));
        for k in 0..MAX_RANGES {
            let (s, e) = ranges.get(k).copied().unwrap_or((0, 0));
            p.extend([s, e, 0, 0]);
        }

        let device = &dev.device;
        #[cfg(test)]
        if fault::get() == Some(fault::Fault::UncapturedAtSetup) {
            break_device(device);
        }
        // Every error while building is caught here (validation, out of
        // memory, internal); one outside the scopes is counted on the
        // device (GpuDevice::failure) and fails this setup.
        let val = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let mk = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size.max(16), usage, mapped_at_creation: false })
        };
        use wgpu::BufferUsages as U;
        let params = mk("cloth params", (p.len() * 4) as u64, U::UNIFORM | U::COPY_DST);
        let state = mk("cloth state", (n * 4 * 16) as u64, U::STORAGE | U::COPY_DST | U::COPY_SRC);
        let data = mk("cloth data", (d.len() * 4) as u64, U::STORAGE | U::COPY_DST);
        let work = mk("cloth work", (work_len * 4) as u64, U::STORAGE | U::COPY_DST);
        let frame_u = mk("cloth frame", 48, U::UNIFORM | U::COPY_DST);
        let readback = mk("cloth readback", (n * 2 * 16) as u64, U::MAP_READ | U::COPY_DST);
        let col_words = 1024;
        let col = mk("cloth colliders", (col_words * 4) as u64, U::STORAGE | U::COPY_DST);
        let steps = mk("cloth steps", STEP_ALIGN, U::UNIFORM | U::COPY_DST);
        let q = &dev.queue;
        q.write_buffer(&params, 0, &bytes_u32(&p));
        q.write_buffer(&data, 0, &bytes_u32(&d));
        let mut st: Vec<f32> = Vec::with_capacity(n * 16);
        for part in [&sim.x, &sim.prev, &sim.v, &sim.pin_pos] {
            for v in part.iter() {
                st.extend([v[0], v[1], v[2], 0.0]);
            }
        }
        q.write_buffer(&state, 0, &bytes_u32(&st.iter().map(|f| f.to_bits()).collect::<Vec<_>>()));

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cloth.wgsl"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let entry = |b: u32, ty: wgpu::BufferBindingType, dynamic: bool| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: dynamic, min_binding_size: None },
            count: None,
        };
        use wgpu::BufferBindingType as B;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cloth"),
            entries: &[
                entry(0, B::Uniform, false),
                entry(1, B::Storage { read_only: false }, false),
                entry(2, B::Storage { read_only: true }, false),
                entry(3, B::Storage { read_only: true }, false),
                entry(4, B::Storage { read_only: false }, false),
                entry(5, B::Uniform, false),
                entry(6, B::Uniform, true),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cloth"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipe = |name: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipes = Pipes {
            small: pipe("frame_small"),
            predict: pipe("k_predict"),
            stretch: pipe("k_stretch"),
            iso: pipe("k_iso"),
            bend: pipe("k_bend"),
            attach: pipe("k_attach"),
            refresh: pipe("k_refresh"),
            bind: pipe("k_bind"),
            collide: pipe("k_collide"),
        };
        let bind = Self::make_bind(device, &layout, [&params, &state, &data, &col, &work, &frame_u, &steps]);
        let internal = internal.pop().await;
        let oom = oom.pop().await;
        let val = val.pop().await;
        if let Some(e) = internal.or(oom).or(val) {
            return Err(fail(e));
        }
        if let Some(why) = dev.fault_since(seen) {
            return Err(GpuError::Failed(why));
        }
        let mode = mode.unwrap_or(if n_free <= ONE_GROUP_MAX_FREE { GpuMode::OneGroup } else { GpuMode::PerPhase });
        let mut g = GpuCloth {
            sim,
            dev,
            mode,
            iters,
            n,
            n_free,
            n_col,
            n_bind,
            ranges,
            ns,
            ni,
            nb,
            state,
            col,
            col_words,
            frame_u,
            steps,
            steps_key: None,
            step_index: StepIndex::default(),
            readback,
            layout,
            bind,
            params,
            data,
            work,
            pipes,
            static_ready: false,
            last_upload: 0,
            last_download: 0,
            pending_win: None,
            failed: None,
            resumed: None,
        };
        g.last_upload = (p.len() + d.len() + st.len()) * 4;
        let _ = colliders;
        Ok(g)
    }

    fn make_bind(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, b: [&wgpu::Buffer; 7]) -> wgpu::BindGroup {
        fn e(i: u32, buf: &wgpu::Buffer, size: Option<u64>) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding: i,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: buf,
                    offset: 0,
                    size: size.and_then(std::num::NonZeroU64::new),
                }),
            }
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloth"),
            layout,
            entries: &[
                e(0, b[0], None),
                e(1, b[1], None),
                e(2, b[2], None),
                e(3, b[3], None),
                e(4, b[4], None),
                e(5, b[5], None),
                e(6, b[6], Some(32)),
            ],
        })
    }

    /// The CPU sim (positions as of the last frame, report, write-back).
    pub fn sim(&self) -> &ClothSim {
        &self.sim
    }

    /// Hands the CPU sim back once done with the GPU: the last good frame,
    /// or after [`GpuCloth::resume_on_cpu`] the state it left. Refused
    /// ([`ClothError::BadOption`]) while a moving frame that failed or was
    /// cancelled (its future dropped) is pending, half begun on the sim:
    /// call `resume_on_cpu` first.
    pub fn into_sim(self) -> Result<ClothSim, ClothError> {
        if self.pending_win.is_some() {
            return Err(pending_error());
        }
        Ok(self.sim)
    }

    /// The mode frames run in.
    pub fn mode(&self) -> GpuMode {
        self.mode
    }

    /// Stretch iterations per substep on the GPU
    /// ([`gpu_stretch_iterations`] of the CPU's by default).
    pub fn stretch_iterations(&self) -> u32 {
        self.iters
    }

    /// Sets the stretch iterations per substep (1..=64), e.g. to compare
    /// with the CPU at equal counts.
    pub fn set_stretch_iterations(&mut self, k: u32) {
        let k = k.clamp(1, 64);
        self.iters = k;
        // Params.c.x: word 28.
        self.dev.queue.write_buffer(&self.params, 28 * 4, &k.to_le_bytes());
    }

    /// Bytes uploaded and read back in the last frame.
    pub fn last_transfer(&self) -> (usize, usize) {
        (self.last_upload, self.last_download)
    }

    /// Graph colours of the stretch, bending (isometric) and bending
    /// (dihedral) constraints on the GPU.
    pub fn colours(&self) -> (usize, usize, usize) {
        (self.ns, self.ni, self.nb)
    }

    /// Simulates one frame against the static `colliders` (the list given
    /// to [`GpuCloth::new`]). On a GPU failure the CPU sim is left at the
    /// last good frame and [`StepError::Gpu`] returned: carry on with
    /// [`GpuCloth::resume_on_cpu`] (no GPU frame runs after a failure).
    pub async fn step_frame(&mut self, colliders: &[&ClothCollider]) -> Result<(), StepError> {
        self.check_failed()?;
        self.check_colliders(colliders.len())?;
        let mut upload = Vec::new();
        if !self.static_ready && self.n_col > 0 {
            for c in colliders {
                let r = check_depth(c, self.sim.frame() + 1);
                self.latch(r)?;
            }
            let hdr_words = self.sim.opts.substeps as usize * self.n_col * HDR;
            let bind_words = self.sim.opts.substeps as usize * self.n_bind * 4;
            upload = vec![0u32; hdr_words + bind_words];
            let base = upload.len() as u32;
            let mut data = Vec::new();
            for (c, col) in colliders.iter().enumerate() {
                let h = col.gpu_pack(base, &mut data);
                upload[c * HDR..(c + 1) * HDR].copy_from_slice(&h);
            }
            upload.extend(data);
            self.static_ready = true;
        }
        // In flight: if this future is dropped before it ends (a timeout,
        // a select, the page cancelling it) the GPU state is ahead of the
        // sim, so the sim stays off the GPU (`resume_on_cpu`).
        self.failed = Some(CANCELLED.into());
        let r = self.run_frame(false, PLANE_REFRESH, 0.0, upload).await;
        self.settle(r)
    }

    /// Simulates one frame while the colliders move (as
    /// [`ClothSim::step_frame_moving`]): the collider snapshots for each
    /// contact window and the bound pins' positions for each substep are
    /// worked out on the CPU and uploaded with the frame. On a GPU failure
    /// [`StepError::Gpu`] is returned with the frame begun (the colliders
    /// moved toward `poses`): finish it with [`GpuCloth::resume_on_cpu`].
    /// After any GPU failure further GPU frames are refused
    /// ([`ClothError::BadOption`]): the GPU holds the rejected frame.
    pub async fn step_frame_moving(
        &mut self,
        colliders: &mut [ClothCollider],
        poses: &[Option<&[Point3]>],
    ) -> Result<(), StepError> {
        self.check_failed()?;
        self.check_colliders(colliders.len())?;
        // A different collider than before may be deeper than the GPU
        // traversal holds (a refit keeps the depth; this is a tree walk,
        // less than one window's packing). The builder caps SAH splits at
        // 40 levels and splits at the median below, so only a collider of
        // tens of millions of triangles can get here.
        for c in colliders.iter() {
            let r = check_depth(c, self.sim.frame() + 1);
            self.latch(r)?;
        }
        let win = self.sim.begin_moving_frame(colliders, poses).map_err(StepError::Cloth)?;
        // Begun on the sim (colliders on their way to `poses`): from here
        // until the frame ends it is pending, so a future dropped mid-way
        // leaves it for `resume_on_cpu` to finish.
        self.pending_win = Some(win);
        self.failed = Some(CANCELLED.into());
        let s = self.sim.opts.substeps;
        let windows = s.div_ceil(win) as usize;
        let hdr_words = s as usize * self.n_col * HDR;
        let bind_words = s as usize * self.n_bind * 4;
        let mut up = vec![0u32; hdr_words + bind_words];
        // Bound pins, per substep (the CPU's `bound_point` at the substep's end).
        if let Some(m) = self.sim.motion.as_deref() {
            for step in 0..s {
                let t = (step + 1) as f32 / s as f32;
                for (bi, (_, ci, b)) in m.binds.iter().enumerate() {
                    let o = hdr_words + (step as usize * self.n_bind + bi) * 4;
                    if let Some(p) = colliders[*ci as usize].bound_point(b, t) {
                        up[o..o + 4].copy_from_slice(&[p[0].to_bits(), p[1].to_bits(), p[2].to_bits(), 1.0f32.to_bits()]);
                    }
                }
            }
        }
        // Collider snapshots per window; a collider that does not move this
        // frame is sent once and shared.
        let mut shared: Vec<Option<[u32; 12]>> = vec![None; self.n_col];
        let mut data: Vec<u32> = Vec::new();
        let base = up.len() as u32;
        for w in 0..windows {
            let t0 = (w as u32 * win) as f32 / s as f32;
            for (c, col) in colliders.iter_mut().enumerate() {
                let h = if col.gpu_moving() {
                    col.set_time(t0);
                    col.gpu_pack(base, &mut data)
                } else if let Some(h) = shared[c] {
                    h
                } else {
                    let h = col.gpu_pack(base, &mut data);
                    shared[c] = Some(h);
                    h
                };
                let o = (w * self.n_col + c) * HDR;
                up[o..o + HDR].copy_from_slice(&h);
            }
        }
        up.extend(data);
        for c in colliders.iter_mut() {
            c.set_time(1.0);
        }
        let um = self.sim.motion.as_deref().map_or(0.0, |m| m.max_speed);
        self.static_ready = false;
        let r = self.run_frame(true, win, um, up).await;
        if let Err(StepError::Gpu(_)) = r {
            // The frame stays pending: the CPU finishes it
            // (`resume_on_cpu`).
            return self.settle(r);
        }
        self.pending_win = None;
        if let Some(m) = self.sim.motion.as_deref_mut() {
            m.active = false;
            m.shift = 0.0;
        }
        self.settle(r)
    }

    /// Records a GPU failure (no GPU frame runs after it).
    fn latch(&mut self, r: Result<(), StepError>) -> Result<(), StepError> {
        if let Err(StepError::Gpu(e)) = &r {
            self.failed.get_or_insert_with(|| e.to_string());
        }
        r
    }

    /// A frame that ran to its end: clears the in-flight marker, or
    /// replaces it with the GPU failure.
    fn settle(&mut self, r: Result<(), StepError>) -> Result<(), StepError> {
        self.failed = match &r {
            Err(StepError::Gpu(e)) => Some(e.to_string()),
            _ => None,
        };
        r
    }

    /// Why this sim no longer runs GPU frames, if it does not: a GPU
    /// failure, a cancelled frame, or an explicit
    /// [`GpuCloth::resume_on_cpu`].
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// The recovery after a [`StepError::Gpu`]: the CPU solver to carry on
    /// with. If the failed frame was a moving one (already begun: the
    /// colliders on their way to this frame's poses), its substeps run on
    /// the CPU here and the second value is `true` (the frame is done);
    /// otherwise the sim is at the last good frame and the caller runs the
    /// failed frame again on the CPU. The result is kept: a second call
    /// returns the same state without work, and [`GpuCloth::into_sim`]
    /// returns it. If the CPU substeps fail the frame stays pending. A
    /// frame whose future was dropped before it ended counts as failed.
    /// On a sim that never failed this is an explicit switch: the sim is
    /// handed over as it is and no GPU frame runs after it.
    pub fn resume_on_cpu(&mut self, colliders: &mut [ClothCollider]) -> Result<(ClothSim, bool), ClothError> {
        if let Some(done) = self.resumed {
            return Ok((self.sim.clone(), done));
        }
        let done = match self.pending_win {
            Some(win) => {
                let mut sim = self.sim.clone();
                #[cfg(test)]
                if fault::get() == Some(fault::Fault::UnstableOnResume) {
                    let v = sim.free[0] as usize;
                    sim.x[v][0] = f32::NAN;
                }
                sim.run_moving_substeps(colliders, win)?;
                self.sim = sim;
                self.pending_win = None;
                true
            }
            None => false,
        };
        self.failed.get_or_insert_with(|| "switched to the CPU (resume_on_cpu)".into());
        self.resumed = Some(done);
        Ok((self.sim.clone(), done))
    }

    fn check_failed(&self) -> Result<(), StepError> {
        if self.pending_win.is_some() {
            return Err(StepError::Cloth(pending_error()));
        }
        if let Some(why) = &self.failed {
            return Err(StepError::Cloth(ClothError::BadOption(
                "frame",
                format!("the GPU failed ({why}): carry on on the CPU with resume_on_cpu"),
            )));
        }
        Ok(())
    }

    fn check_colliders(&self, k: usize) -> Result<(), StepError> {
        if k != self.n_col {
            return Err(StepError::Cloth(ClothError::BadOption(
                "colliders",
                format!("the GPU cloth was built with {} colliders, got {k}", self.n_col),
            )));
        }
        Ok(())
    }

    fn write_steps(&mut self, moving: bool, win: u32) {
        if self.steps_key == Some((moving, win)) {
            return;
        }
        let s = self.sim.opts.substeps;
        let h = 1.0 / (self.sim.opts.fps * s as f32);
        let mut recs: Vec<[u32; 8]> = vec![[0; 8]];
        let mut ix = StepIndex { stretch: recs.len(), ..Default::default() };
        for c in 0..self.ns {
            let (a, b) = self.ranges[c];
            recs.push([a, b, 0, 0, 0, 0, 0, 0]);
            recs.push([a, b, 1, 0, 0, 0, 0, 0]);
        }
        ix.iso = recs.len();
        for c in 0..self.ni {
            let (a, b) = self.ranges[self.ns + c];
            recs.push([a, b, 0, 0, 0, 0, 0, 0]);
        }
        ix.bend = recs.len();
        for c in 0..self.nb {
            let (a, b) = self.ranges[self.ns + self.ni + c];
            recs.push([a, b, 0, 0, 0, 0, 0, 0]);
        }
        ix.refresh = recs.len();
        for w in 0..s {
            recs.push([w, 0, 0, 0, 0, 0, 0, 0]);
        }
        ix.bind = recs.len();
        for st in 0..s {
            recs.push([st, 0, 0, 0, 0, 0, 0, 0]);
        }
        ix.collide = recs.len();
        for st in 0..s {
            let start = st / win * win;
            let window = if moving { st / win } else { 0 };
            let shift = if moving { (st + 1 - start) as f32 * h } else { 0.0 };
            recs.push([window, 0, 0, 0, shift.to_bits(), 0, 0, 0]);
        }
        let mut bytes = vec![0u8; recs.len() * STEP_ALIGN as usize];
        for (k, r) in recs.iter().enumerate() {
            let o = k * STEP_ALIGN as usize;
            bytes[o..o + 32].copy_from_slice(&bytes_u32(r));
        }
        if self.steps.size() < bytes.len() as u64 {
            self.steps = self.dev.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cloth steps"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebind();
        }
        self.dev.queue.write_buffer(&self.steps, 0, &bytes);
        self.step_index = ix;
        self.steps_key = Some((moving, win));
    }

    fn rebind(&mut self) {
        self.bind = Self::make_bind(
            &self.dev.device,
            &self.layout,
            [&self.params, &self.state, &self.data, &self.col, &self.work, &self.frame_u, &self.steps],
        );
    }

    async fn run_frame(&mut self, moving: bool, win: u32, um: f32, col_upload: Vec<u32>) -> Result<(), StepError> {
        let device = self.dev.device.clone();
        // Only a lost device, or a fault while this frame runs, stops it
        // (GpuDevice::failure).
        let seen = self.dev.fault_count();
        if let Some(why) = self.dev.fault_since(seen) {
            return Err(StepError::Gpu(GpuError::Failed(why)));
        }
        // Collider data must fit one storage binding (128 MiB by default:
        // about 100k moving triangles at 8 windows a frame).
        let limit = device.limits().max_storage_buffer_binding_size;
        let need = (col_upload.len().next_power_of_two() * 4) as u64;
        if need > limit {
            return Err(StepError::Gpu(GpuError::Failed(format!(
                "collider data needs {} MiB, above the {} MiB storage binding limit",
                need >> 20,
                limit >> 20
            ))));
        }
        #[cfg(test)]
        if fault::get() == Some(fault::Fault::UncapturedAtFrame(self.sim.frame() + 1)) {
            break_device(&device);
        }
        let val = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let s = self.sim.opts.substeps;
        let hdr_words = s as usize * self.n_col * HDR;
        let mut upload = 0usize;
        if !col_upload.is_empty() {
            if col_upload.len() > self.col_words {
                self.col_words = col_upload.len().next_power_of_two();
                self.col = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cloth colliders"),
                    size: (self.col_words * 4) as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.rebind();
            }
            self.dev.queue.write_buffer(&self.col, 0, &bytes_u32(&col_upload));
            upload += col_upload.len() * 4;
        }
        // Stretch sweeps alternate direction across substeps (the CPU's
        // `sweep_back`): here the colour order.
        let iters = self.iters;
        let back0 = self.sim.sweep_back;
        let fr: [u32; 12] = [
            moving as u32,
            win,
            0,
            back0 as u32,
            hdr_words as u32,
            0,
            0,
            0,
            um.to_bits(),
            0,
            0,
            0,
        ];
        self.dev.queue.write_buffer(&self.frame_u, 0, &bytes_u32(&fr));
        upload += 48;
        if self.mode == GpuMode::PerPhase {
            self.write_steps(moving, win);
        }
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("cloth frame") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("cloth"), timestamp_writes: None });
            match self.mode {
                GpuMode::OneGroup => {
                    pass.set_pipeline(&self.pipes.small);
                    pass.set_bind_group(0, &self.bind, &[0]);
                    pass.dispatch_workgroups(1, 1, 1);
                }
                GpuMode::PerPhase => self.encode_phases(&mut pass, moving, win, back0),
            }
        }
        let bytes = (self.n * 16) as u64;
        enc.copy_buffer_to_buffer(&self.state, 0, &self.readback, 0, bytes);
        enc.copy_buffer_to_buffer(&self.state, 2 * bytes, &self.readback, bytes, bytes);
        self.dev.queue.submit([enc.finish()]);
        #[cfg(test)]
        if fault::get() == Some(fault::Fault::StallAtFrame(self.sim.frame() + 1)) {
            std::future::pending::<()>().await;
        }
        let out = self.read_back(2 * bytes).await;
        let internal = internal.pop().await;
        let oom = oom.pop().await;
        let val = val.pop().await;
        if let Some(e) = internal.or(oom).or(val) {
            return Err(StepError::Gpu(fail(e)));
        }
        if let Some(why) = self.dev.fault_since(seen) {
            return Err(StepError::Gpu(GpuError::Failed(why)));
        }
        #[allow(unused_mut)]
        let mut out = out.map_err(StepError::Gpu)?;
        #[cfg(test)]
        if fault::get() == Some(fault::Fault::NonFiniteAtFrame(self.sim.frame() + 1)) {
            out[0] = f32::NAN;
        }
        #[cfg(test)]
        if fault::get() == Some(fault::Fault::HugeAtFrame(self.sim.frame() + 1)) {
            if let Some(&i) = self.sim.free.first() {
                out[4 * i as usize] = 2e9;
            }
        }
        // Non-finite positions or speeds, or a free vertex past
        // MAX_COORDINATE (what `end_frame` would call unstable): the GPU
        // result is not used (the sim stays at the last good frame).
        if out[..8 * self.n].chunks_exact(4).any(|q| !(q[0].is_finite() && q[1].is_finite() && q[2].is_finite())) {
            return Err(StepError::Gpu(GpuError::Failed("non-finite positions read back".into())));
        }
        if self.sim.free.iter().any(|&i| out[4 * i as usize..4 * i as usize + 3].iter().any(|c| c.abs() > MAX_COORDINATE)) {
            return Err(StepError::Gpu(GpuError::Failed(format!(
                "a position read back is more than {MAX_COORDINATE:e} from the origin"
            ))));
        }
        // The next frame's sweep direction (only once this frame is in).
        if (s as u64 * iters as u64) % 2 == 1 {
            self.sim.sweep_back = !back0;
        }
        self.last_upload = upload;
        self.last_download = out.len() * 4;
        // Into the CPU sim.
        let n = self.n;
        let get = |k: usize| [out[4 * k], out[4 * k + 1], out[4 * k + 2]];
        let mut x = Vec::with_capacity(n);
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            x.push(get(i));
            v.push(get(n + i));
        }
        self.sim.x = x;
        self.sim.v = v;
        if let Some(m) = self.sim.motion.as_deref() {
            for (vtx, _, _) in &m.binds {
                self.sim.pin_pos[*vtx as usize] = self.sim.x[*vtx as usize];
            }
        }
        self.sim.end_frame().map_err(StepError::Cloth)
    }

    fn encode_phases(&self, pass: &mut wgpu::ComputePass<'_>, moving: bool, win: u32, back0: bool) {
        let s = self.sim.opts.substeps;
        let groups = |k: usize| (k as u32).div_ceil(64).max(1);
        let ix = self.step_index;
        let off = |rec: usize| (rec as u64 * STEP_ALIGN) as u32;
        let p = &self.pipes;
        let nf = groups(self.n_free);
        let mut back = back0;
        let run = |pass: &mut wgpu::ComputePass<'_>, pipe: &wgpu::ComputePipeline, rec: usize, g: u32| {
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &self.bind, &[off(rec)]);
            pass.dispatch_workgroups(g, 1, 1);
        };
        for step in 0..s {
            let start = step / win * win;
            if self.n_col > 0 && step == start {
                let window = if moving { step / win } else { 0 };
                run(pass, &p.refresh, ix.refresh + window as usize, nf);
            }
            if moving && self.n_bind > 0 {
                run(pass, &p.bind, ix.bind + step as usize, groups(self.n_bind));
            }
            run(pass, &p.predict, 0, nf);
            for it in 0..self.iters {
                for c in 0..self.ns {
                    let cc = if back { self.ns - 1 - c } else { c };
                    let (a, b) = self.ranges[cc];
                    run(pass, &p.stretch, ix.stretch + 2 * cc + (it == 0) as usize, groups((b - a) as usize));
                }
                back = !back;
            }
            for c in 0..self.ni {
                let (a, b) = self.ranges[self.ns + c];
                run(pass, &p.iso, ix.iso + c, groups((b - a) as usize));
            }
            for c in 0..self.nb {
                let (a, b) = self.ranges[self.ns + self.ni + c];
                run(pass, &p.bend, ix.bend + c, groups((b - a) as usize));
            }
            if !self.sim.attach.is_empty() {
                run(pass, &p.attach, 0, nf);
            }
            run(pass, &p.collide, ix.collide + step as usize, nf);
        }
    }

    async fn read_back(&self, bytes: u64) -> Result<Vec<f32>, GpuError> {
        let slice = self.readback.slice(0..bytes);
        let done = OneShot::new();
        let d2 = done.clone();
        slice.map_async(wgpu::MapMode::Read, move |r| d2.set(r));
        #[cfg(not(target_arch = "wasm32"))]
        self.dev.device.poll(wgpu::PollType::wait_indefinitely()).map_err(fail)?;
        done.await.map_err(fail)?;
        let view = slice.get_mapped_range();
        let out: Vec<f32> = view.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        drop(view);
        self.readback.unmap();
        Ok(out)
    }
}

/// The in-flight marker's reason: what stays if a frame's future is
/// dropped before it ends.
const CANCELLED: &str = "a GPU frame was cancelled before it finished";

fn pending_error() -> ClothError {
    ClothError::BadOption(
        "frame",
        "a moving frame on the GPU did not finish (failed or cancelled) and is pending: finish it with resume_on_cpu".into(),
    )
}

/// A collider BVH deeper than the GPU traversal stack holds (`frame`: the
/// frame about to run, for the test fault).
#[cfg_attr(not(test), allow(unused_variables))]
fn check_depth(c: &ClothCollider, frame: u32) -> Result<(), StepError> {
    let d = c.gpu_bvh_depth();
    #[cfg(test)]
    let d = if fault::get() == Some(fault::Fault::DeepBvhAtFrame(frame)) { MAX_BVH_DEPTH + 1 } else { d };
    if d > MAX_BVH_DEPTH {
        return Err(StepError::Gpu(GpuError::Unsupported(format!(
            "a collider BVH is {d} levels deep, the GPU traversal holds {MAX_BVH_DEPTH}"
        ))));
    }
    Ok(())
}

/// Why a GPU frame did not complete.
#[derive(Clone, Debug, PartialEq)]
pub enum StepError {
    /// The cloth itself failed (unstable, bad option): the CPU would too.
    Cloth(ClothError),
    /// The GPU failed: carry on on the CPU with [`GpuCloth::resume_on_cpu`]
    /// (not [`GpuCloth::into_sim`]: a moving frame may be half begun).
    Gpu(GpuError),
}

impl std::fmt::Display for StepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StepError::Cloth(e) => e.fmt(f),
            StepError::Gpu(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StepError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    /// A GPU failure in a moving frame: the frame was begun on the sim
    /// (colliders started towards this frame's poses), so the CPU runs only
    /// its substeps. The result must equal a CPU frame from the same state:
    /// no second `begin_motion` (which would make the collider jump and
    /// zero its surface speed), fast frames counted once, the sweep
    /// direction as before the failed frame.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn moving_frame_fallback_finishes_the_begun_frame_on_the_cpu() {
        // Its own device: the command tests break the shared one on purpose.
        let dev = match GpuDevice::request_blocking() {
            Ok(d) => d,
            Err(e) => {
                assert!(std::env::var_os("MESHFORGE_REQUIRE_GPU").is_none(), "MESHFORGE_REQUIRE_GPU is set but there is no GPU: {e}");
                eprintln!("skipped: {e}");
                return;
            }
        };
        let ball = Mesh::uv_sphere(0.12, 24, 12);
        let rest: Vec<Point3> = ball.positions().to_vec();
        let tris = ball.to_triangles();
        let pose = |f: u32| -> Vec<Point3> { rest.iter().map(|p| [p[0] + 0.02 * f as f32, p[1] - 0.15, p[2] + 0.01 * f as f32]).collect() };
        let mut cols = vec![ClothCollider::from_triangles_moving(pose(0), tris).unwrap()];
        let mut cloth = Mesh::grid(12, 12, 0.5, 0.5);
        for p in cloth.positions_mut() {
            *p = [p[0], 0.0, p[1]];
        }
        let opts = super::super::ClothOptions { substeps: 8, ..Default::default() };
        let mut sim = ClothSim::new(&cloth, &[0, 12], &opts).unwrap();
        // One pin follows the ball: its per-substep position is uploaded too.
        assert_eq!(sim.bind_pins(&cols[0], 0, &[12]).unwrap(), 1);
        let refs: Vec<&ClothCollider> = cols.iter().collect();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev, &sim, &refs, Some(GpuMode::OneGroup))).unwrap();
        for f in 1..=2 {
            let p = pose(f);
            crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p)])).unwrap();
        }
        // The CPU's frame 3 from the GPU's frame 2.
        let mut want = g.sim().clone();
        let mut want_cols = cols.clone();
        let p3 = pose(3);
        want.step_frame_moving(&mut want_cols, &[Some(&p3)]).unwrap();
        // The GPU's frame 3 fails after it was begun.
        fault::set(Some(fault::Fault::NonFiniteAtFrame(3)));
        let r = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p3)]));
        fault::set(None);
        assert!(matches!(r, Err(StepError::Gpu(_))), "{r:?}");
        assert_eq!(g.sim().frame(), 2, "the failed frame is not taken");
        // Until it is finished no further frame starts (it would begin the
        // motion a second time).
        let again = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p3)]));
        assert!(matches!(again, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{again:?}");
        let (got, done) = g.resume_on_cpu(&mut cols).unwrap();
        assert!(done);
        assert_eq!(got.frame(), 3);
        assert_eq!(got.fast_collider_frames(), want.fast_collider_frames());
        assert_eq!(got.sweep_back, want.sweep_back);
        let bits = |s: &ClothSim| s.positions().iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&got), bits(&want), "the CPU finish of the begun frame differs from a CPU frame");
        assert_eq!(cols[0].positions(), want_cols[0].positions());
        // Resuming again does no work and gives the same state.
        let (again, done2) = g.resume_on_cpu(&mut cols).unwrap();
        assert!(done2);
        assert_eq!(again.frame(), 3);
        assert_eq!(bits(&again), bits(&want));
        assert_eq!(cols[0].positions(), want_cols[0].positions(), "the colliders are not moved again");
        // The GPU stays off for this sim.
        let p4 = pose(4);
        let r4 = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p4)]));
        assert!(matches!(r4, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{r4:?}");
        assert!(g.failed().is_some());
        // into_sim hands back the finished frame.
        let end = g.into_sim().unwrap();
        assert_eq!(end.frame(), 3);
        assert_eq!(bits(&end), bits(&want));
    }

    /// Its own device, or a skip (fails when MESHFORGE_REQUIRE_GPU is set).
    #[cfg(not(target_arch = "wasm32"))]
    fn own_device() -> Option<Arc<GpuDevice>> {
        match GpuDevice::request_blocking() {
            Ok(d) => Some(d),
            Err(e) => {
                assert!(std::env::var_os("MESHFORGE_REQUIRE_GPU").is_none(), "MESHFORGE_REQUIRE_GPU is set but there is no GPU: {e}");
                eprintln!("skipped: {e}");
                None
            }
        }
    }

    /// A small hanging sheet over a ball, and its static collider.
    #[cfg(not(target_arch = "wasm32"))]
    fn small_scene() -> (ClothSim, ClothCollider) {
        let mut ball = Mesh::uv_sphere(0.12, 24, 12);
        for p in ball.positions_mut() {
            p[1] -= 0.15;
        }
        let ball = ClothCollider::new(&ball).unwrap();
        let mut cloth = Mesh::grid(8, 8, 0.4, 0.4);
        for p in cloth.positions_mut() {
            *p = [p[0], 0.0, p[1]];
        }
        let opts = super::super::ClothOptions { substeps: 8, ..Default::default() };
        (ClothSim::new(&cloth, &[0, 8], &opts).unwrap(), ball)
    }

    /// A finite blow-up (2e9, past MAX_COORDINATE) read back is a GPU
    /// failure, like a non-finite one: the sim is not touched, so the CPU
    /// can run the frame (end_frame would call it unstable otherwise).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_finite_blow_up_read_back_is_a_gpu_failure() {
        let Some(dev) = own_device() else { return };
        let (sim, ball) = small_scene();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev, &sim, &[&ball], Some(GpuMode::OneGroup))).unwrap();
        crate::gpu::block_on(g.step_frame(&[&ball])).unwrap();
        let before = g.sim().positions().to_vec();
        fault::set(Some(fault::Fault::HugeAtFrame(2)));
        let r = crate::gpu::block_on(g.step_frame(&[&ball]));
        fault::set(None);
        match &r {
            Err(StepError::Gpu(GpuError::Failed(m))) => assert!(m.contains("from the origin"), "{m}"),
            _ => panic!("{r:?}"),
        }
        assert_eq!(g.sim().frame(), 1);
        assert_eq!(g.sim().positions(), &before[..], "the sim keeps the last good frame");
        // A retry on the GPU would run from the rejected frame: refused.
        let retry = crate::gpu::block_on(g.step_frame(&[&ball]));
        assert!(matches!(retry, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{retry:?}");
        assert_eq!(g.sim().frame(), 1);
        let (mut cpu, done) = g.resume_on_cpu(&mut []).unwrap();
        assert!(!done, "a static frame is run again by the caller");
        let (again, done2) = g.resume_on_cpu(&mut []).unwrap();
        assert!(!done2);
        assert_eq!(again.positions(), cpu.positions());
        assert_eq!(g.into_sim().unwrap().positions(), &before[..]);
        cpu.step_frame(&[&ball]).unwrap();
        assert_eq!(cpu.frame(), 2);
    }

    /// A fault from one sim's frame stops that sim only: another sim on the
    /// same device carries on, and a new one builds.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_fault_stops_only_the_sim_whose_work_raised_it() {
        let Some(dev) = own_device() else { return };
        let (sim, ball) = small_scene();
        let mk = || crate::gpu::block_on(GpuCloth::new(dev.clone(), &sim, &[&ball], Some(GpuMode::OneGroup))).unwrap();
        let (mut a, mut b) = (mk(), mk());
        fault::set(Some(fault::Fault::UncapturedAtFrame(1)));
        let r = crate::gpu::block_on(a.step_frame(&[&ball]));
        fault::set(None);
        assert!(matches!(r, Err(StepError::Gpu(_))), "{r:?}");
        assert!(dev.failure().is_some(), "the fault is on the device");
        crate::gpu::block_on(b.step_frame(&[&ball])).unwrap();
        let mut c = mk();
        crate::gpu::block_on(c.step_frame(&[&ball])).unwrap();
        assert_eq!((b.sim().frame(), c.sim().frame()), (1, 1));
    }

    /// A lost device (destroyed here) fails the frame with a GPU error and
    /// is recorded on the device.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_lost_device_fails_the_frame() {
        let Some(dev) = own_device() else { return };
        let (sim, ball) = small_scene();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev.clone(), &sim, &[&ball], Some(GpuMode::OneGroup))).unwrap();
        crate::gpu::block_on(g.step_frame(&[&ball])).unwrap();
        dev.device.destroy();
        let r = crate::gpu::block_on(g.step_frame(&[&ball]));
        assert!(matches!(r, Err(StepError::Gpu(_))), "{r:?}");
        assert!(dev.failure().is_some(), "the loss is recorded");
        assert_eq!(g.sim().frame(), 1);
        let built = crate::gpu::block_on(GpuCloth::new(dev.clone(), &sim, &[&ball], Some(GpuMode::OneGroup)));
        assert!(built.is_err(), "a lost device builds nothing");
    }

    /// A sheet pinned at two corners over a ball that moves each frame.
    #[cfg(not(target_arch = "wasm32"))]
    fn moving_scene() -> (Vec<ClothCollider>, ClothSim, impl Fn(u32) -> Vec<Point3>) {
        let ball = Mesh::uv_sphere(0.12, 24, 12);
        let rest: Vec<Point3> = ball.positions().to_vec();
        let tris = ball.to_triangles();
        let pose = move |f: u32| -> Vec<Point3> { rest.iter().map(|p| [p[0] + 0.02 * f as f32, p[1] - 0.15, p[2]]).collect() };
        let cols = vec![ClothCollider::from_triangles_moving(pose(0), tris).unwrap()];
        let mut cloth = Mesh::grid(8, 8, 0.4, 0.4);
        for p in cloth.positions_mut() {
            *p = [p[0], 0.0, p[1]];
        }
        let opts = super::super::ClothOptions { substeps: 8, ..Default::default() };
        (cols, ClothSim::new(&cloth, &[0, 8], &opts).unwrap(), pose)
    }

    /// Polls a future once (no-op waker) and drops it: a frame cancelled
    /// mid-flight.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_once_and_drop<F: std::future::Future>(f: F) {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(f.as_mut().poll(&mut cx).is_pending(), "the stalled frame should not finish");
    }

    /// A moving frame whose future is dropped after it began: pending, so
    /// into_sim refuses and resume_on_cpu finishes it (once); no GPU frame
    /// runs after it. A moving frame that failed is refused by into_sim
    /// the same way.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_cancelled_moving_frame_is_pending() {
        let Some(dev) = own_device() else { return };
        let (cols0, sim, pose) = moving_scene();
        let build = |cols: &[ClothCollider]| {
            let refs: Vec<&ClothCollider> = cols.iter().collect();
            crate::gpu::block_on(GpuCloth::new(dev.clone(), &sim, &refs, Some(GpuMode::OneGroup))).unwrap()
        };
        let p1 = pose(1);
        // The CPU's frame 1, to compare with the finished one.
        let mut want = sim.clone();
        let mut want_cols = cols0.clone();
        want.step_frame_moving(&mut want_cols, &[Some(&p1)]).unwrap();
        let bits = |s: &ClothSim| s.positions().iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>();

        // into_sim refuses a cancelled frame...
        let mut cols = cols0.clone();
        let mut g = build(&cols);
        fault::set(Some(fault::Fault::StallAtFrame(1)));
        poll_once_and_drop(g.step_frame_moving(&mut cols, &[Some(&p1)]));
        fault::set(None);
        assert_eq!(g.failed(), Some(CANCELLED));
        assert!(matches!(g.into_sim(), Err(ClothError::BadOption("frame", _))));

        // ...and a failed one.
        let mut cols = cols0.clone();
        let mut g = build(&cols);
        fault::set(Some(fault::Fault::NonFiniteAtFrame(1)));
        let r = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p1)]));
        fault::set(None);
        assert!(matches!(r, Err(StepError::Gpu(_))), "{r:?}");
        assert!(matches!(g.into_sim(), Err(ClothError::BadOption("frame", _))));

        // resume_on_cpu finishes the cancelled frame once.
        let mut cols = cols0.clone();
        let mut g = build(&cols);
        fault::set(Some(fault::Fault::StallAtFrame(1)));
        poll_once_and_drop(g.step_frame_moving(&mut cols, &[Some(&p1)]));
        fault::set(None);
        let again = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p1)]));
        assert!(matches!(again, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{again:?}");
        let (got, done) = g.resume_on_cpu(&mut cols).unwrap();
        assert!(done, "the begun frame is finished on the CPU");
        assert_eq!(got.frame(), 1);
        assert_eq!(bits(&got), bits(&want));
        assert_eq!(cols[0].positions(), want_cols[0].positions());
        let (got2, done2) = g.resume_on_cpu(&mut cols).unwrap();
        assert!(done2);
        assert_eq!(bits(&got2), bits(&want));
        assert_eq!(bits(&g.into_sim().unwrap()), bits(&want));
    }

    /// A static frame dropped mid-flight: the sim keeps the last good
    /// frame (the GPU is ahead of it), no GPU frame runs after it, and the
    /// caller runs the frame again on the CPU.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_cancelled_static_frame_stops_the_gpu() {
        let Some(dev) = own_device() else { return };
        let (sim, ball) = small_scene();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev, &sim, &[&ball], Some(GpuMode::OneGroup))).unwrap();
        crate::gpu::block_on(g.step_frame(&[&ball])).unwrap();
        assert_eq!(g.failed(), None, "a finished frame clears the in-flight marker");
        let before = g.sim().positions().to_vec();
        fault::set(Some(fault::Fault::StallAtFrame(2)));
        poll_once_and_drop(g.step_frame(&[&ball]));
        fault::set(None);
        assert_eq!(g.failed(), Some(CANCELLED));
        let r = crate::gpu::block_on(g.step_frame(&[&ball]));
        assert!(matches!(r, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{r:?}");
        let (cpu, done) = g.resume_on_cpu(&mut []).unwrap();
        assert!(!done);
        assert_eq!((cpu.frame(), cpu.positions()), (1, &before[..]));
    }

    /// A collider too deep for the GPU at a frame (static or moving):
    /// a latched Gpu(Unsupported) before anything is begun.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_too_deep_collider_at_a_frame_is_refused_before_it_begins() {
        let Some(dev) = own_device() else { return };
        let (sim, ball) = small_scene();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev.clone(), &sim, &[&ball], Some(GpuMode::OneGroup))).unwrap();
        fault::set(Some(fault::Fault::DeepBvhAtFrame(1)));
        let r = crate::gpu::block_on(g.step_frame(&[&ball]));
        fault::set(None);
        assert!(matches!(r, Err(StepError::Gpu(GpuError::Unsupported(_)))), "{r:?}");
        assert!(g.failed().is_some());
        assert_eq!(g.sim().frame(), 0);
        let r = crate::gpu::block_on(g.step_frame(&[&ball]));
        assert!(matches!(r, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{r:?}");

        let (mut cols, sim, pose) = moving_scene();
        let before = cols[0].positions().map(|p| p.to_vec());
        let refs: Vec<&ClothCollider> = cols.iter().collect();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev, &sim, &refs, Some(GpuMode::OneGroup))).unwrap();
        let p1 = pose(1);
        fault::set(Some(fault::Fault::DeepBvhAtFrame(1)));
        let r = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p1)]));
        fault::set(None);
        assert!(matches!(r, Err(StepError::Gpu(GpuError::Unsupported(_)))), "{r:?}");
        assert_eq!(cols[0].positions().map(|p| p.to_vec()), before, "the frame was not begun");
        let (cpu, done) = g.resume_on_cpu(&mut cols).unwrap();
        assert!(!done);
        assert_eq!(cpu.frame(), 0);
        assert!(g.into_sim().is_ok());
    }

    /// resume_on_cpu on a sim that never failed is an explicit switch to
    /// the CPU: the sim as it is, and no GPU frame after it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn resume_on_cpu_without_a_failure_switches_to_the_cpu() {
        let Some(dev) = own_device() else { return };
        let (sim, ball) = small_scene();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev, &sim, &[&ball], Some(GpuMode::OneGroup))).unwrap();
        crate::gpu::block_on(g.step_frame(&[&ball])).unwrap();
        let (cpu, done) = g.resume_on_cpu(&mut []).unwrap();
        assert!(!done);
        assert_eq!(cpu.frame(), 1);
        assert!(g.failed().is_some());
        let r = crate::gpu::block_on(g.step_frame(&[&ball]));
        assert!(matches!(r, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{r:?}");
    }

    /// The CPU cannot finish the frame the GPU began (its substeps blow
    /// up): resume_on_cpu returns the error and keeps nothing of it. The
    /// sim stays at the last good frame, the frame stays pending (into_sim
    /// and new GPU frames refuse) and a second call tries again.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_failed_resume_leaves_the_frame_pending() {
        let Some(dev) = own_device() else { return };
        let (mut cols, sim, pose) = moving_scene();
        let refs: Vec<&ClothCollider> = cols.iter().collect();
        let mut g = crate::gpu::block_on(GpuCloth::new(dev, &sim, &refs, Some(GpuMode::OneGroup))).unwrap();
        let p1 = pose(1);
        crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p1)])).unwrap();
        let before = g.sim().positions().to_vec();
        let p2 = pose(2);
        fault::set(Some(fault::Fault::NonFiniteAtFrame(2)));
        let r = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p2)]));
        assert!(matches!(r, Err(StepError::Gpu(_))), "{r:?}");
        fault::set(Some(fault::Fault::UnstableOnResume));
        let r = g.resume_on_cpu(&mut cols);
        fault::set(None);
        assert!(matches!(r, Err(ClothError::Unstable { frame: 2 })), "{:?}", r.map(|(s, d)| (s.frame(), d)));
        assert_eq!((g.sim().frame(), g.sim().positions()), (1, &before[..]), "the sim keeps the last good frame");
        assert!(g.failed().is_some());
        let again = crate::gpu::block_on(g.step_frame_moving(&mut cols, &[Some(&p2)]));
        assert!(matches!(again, Err(StepError::Cloth(ClothError::BadOption("frame", _)))), "{again:?}");
        // Without the fault the second call finishes the frame.
        let (cpu, done) = g.resume_on_cpu(&mut cols).unwrap();
        assert!(done);
        assert_eq!(cpu.frame(), 2);
        assert!(cpu.positions().iter().flatten().all(|c| c.is_finite()));
        assert_eq!(g.into_sim().unwrap().frame(), 2);
    }

    /// Two colliders packed one after the other: every header offset and
    /// every node of the second lands on its own data (a double-counted
    /// base once sent the GPU into garbage nodes).
    #[test]
    fn packed_colliders_are_self_consistent() {
        let a = ClothCollider::new(&Mesh::uv_sphere(0.1, 24, 12)).unwrap();
        let b = ClothCollider::new(&Mesh::cube(0.2)).unwrap();
        let base = 100u32;
        let mut data = Vec::new();
        let ha = a.gpu_pack(base, &mut data);
        let hb = b.gpu_pack(base, &mut data);
        let mut buf = vec![0u32; base as usize];
        buf.extend(data);
        for (h, c) in [(ha, &a), (hb, &b)] {
            let nn = h[0] as usize;
            let ntri = c.num_triangles();
            assert_eq!((h[3] - h[2]) as usize, 9 * ntri);
            assert_eq!((h[5] - h[4]) as usize, 3 * ntri);
            for i in 0..nn {
                let nd = &buf[h[1] as usize + 8 * i..][..8];
                let (first, count) = (nd[6] as usize, nd[7] as usize);
                if count > 0 {
                    assert!(count <= 4 && first + count <= ntri, "leaf {i}");
                } else {
                    assert!(first > i && first + 1 < nn, "interior {i}");
                }
            }
            for k in 0..ntri {
                let t = buf[h[3] as usize + k] as usize;
                assert!(t < ntri);
            }
        }
    }
}
