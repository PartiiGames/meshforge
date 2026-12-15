//! Cloth on the GPU (feature `gpu`): the CPU solver's substep in WGSL
//! compute shaders (`cloth.wgsl`), for a cloth without self-collision.
//!
//! [`GpuCloth`] wraps a [`ClothSim`]: the CPU sim builds the constraints,
//! binds pins and keeps the frame bookkeeping (speeds, rest, report); the
//! GPU runs the substeps. After every frame the positions and velocities
//! come back to the CPU sim (the transfer is part of the frame time), so
//! [`ClothSim::report`], `write_back` and the rest work unchanged, and if
//! the GPU fails the CPU sim carries on from the last good frame.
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
    /// (self-collision, more than 128 colours of a kind): run it on the CPU.
    pub async fn new(
        dev: Arc<GpuDevice>,
        sim: &ClothSim,
        colliders: &[&ClothCollider],
        mode: Option<GpuMode>,
    ) -> Result<GpuCloth, GpuError> {
        let sim = sim.clone();
        if sim.selfc.is_some() {
            return Err(GpuError::Unsupported("self-collision runs on the CPU only".into()));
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
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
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
        if let Some(e) = scope.pop().await {
            return Err(fail(e));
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

    /// Hands the CPU sim back (to carry on there, e.g. after a GPU failure).
    pub fn into_sim(self) -> ClothSim {
        self.sim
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
    /// last good frame and the error returned (the caller carries on with
    /// [`GpuCloth::into_sim`]).
    pub async fn step_frame(&mut self, colliders: &[&ClothCollider]) -> Result<(), StepError> {
        self.check_colliders(colliders.len())?;
        let mut upload = Vec::new();
        if !self.static_ready && self.n_col > 0 {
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
        self.run_frame(false, PLANE_REFRESH, 0.0, upload).await
    }

    /// Simulates one frame while the colliders move (as
    /// [`ClothSim::step_frame_moving`]): the collider snapshots for each
    /// contact window and the bound pins' positions for each substep are
    /// worked out on the CPU and uploaded with the frame.
    pub async fn step_frame_moving(
        &mut self,
        colliders: &mut [ClothCollider],
        poses: &[Option<&[Point3]>],
    ) -> Result<(), StepError> {
        self.check_colliders(colliders.len())?;
        let win = self.sim.begin_moving_frame(colliders, poses).map_err(StepError::Cloth)?;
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
        if let Some(m) = self.sim.motion.as_deref_mut() {
            m.active = false;
            m.shift = 0.0;
        }
        r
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
        let val = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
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
        // The next frame's sweep direction.
        if (s as u64 * iters as u64) % 2 == 1 {
            self.sim.sweep_back = !back0;
        }
        let out = self.read_back(2 * bytes).await;
        let oom = oom.pop().await;
        let val = val.pop().await;
        if let Some(e) = oom.or(val) {
            return Err(StepError::Gpu(fail(e)));
        }
        let out = out.map_err(StepError::Gpu)?;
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
        // Positions that are not finite: the GPU result is not used.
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

/// Why a GPU frame did not complete.
#[derive(Clone, Debug, PartialEq)]
pub enum StepError {
    /// The cloth itself failed (unstable, bad option): the CPU would too.
    Cloth(ClothError),
    /// The GPU failed: carry on with the CPU sim ([`GpuCloth::into_sim`]).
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
