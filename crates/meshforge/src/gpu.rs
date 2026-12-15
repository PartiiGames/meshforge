//! Optional GPU acceleration (feature `gpu`): device discovery and the
//! backend choice shared by every op that has a GPU path.
//!
//! The CPU is the main and reference path and works on every machine; the
//! GPU is an accelerator used only where it was measured faster at the same
//! accuracy (see `docs/gpu-cloth.md`). A [`Backend`] says how to choose:
//!
//! - [`Backend::Cpu`]: always the CPU. The deterministic path: tests and
//!   pinned hashes force it.
//! - [`Backend::Gpu`]: the GPU whenever an adapter exists, software ones
//!   (Mesa lavapipe/llvmpipe, WARP, SwiftShader) included: for correctness
//!   tests on machines without a real GPU. Falls back to the CPU (with a
//!   warning) only if no adapter exists or the GPU fails.
//! - [`Backend::Auto`]: the GPU only if the op has a GPU path, the adapter
//!   is real hardware and the job is at or above the op's measured size
//!   threshold; otherwise the CPU. The adapter is requested once per
//!   process and cached ([`shared_device`]).
//!
//! Every decision carries its reason ([`Decision::label`]: `gpu`,
//! `cpu (no adapter)`, `cpu (software adapter)`, `cpu (below size)`, ...),
//! which command replies report. A GPU failure (device lost, out of memory,
//! validation) never becomes an error: the op falls back to the CPU and
//! warns.
//!
//! In the browser the same rules apply: no `navigator.gpu` means no
//! adapter, so the CPU.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

/// How an op picks where it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Backend {
    /// The GPU where it pays (real hardware, a GPU path, a big enough
    /// job), else the CPU.
    Auto,
    /// Always the CPU (deterministic, the reference). The default until a
    /// GPU path ships as `auto`.
    #[default]
    Cpu,
    /// The GPU on any adapter, software ones included (tests); the CPU only
    /// if there is none or it fails.
    Gpu,
}

impl Backend {
    /// Parses `auto`, `cpu` or `gpu`.
    pub fn parse(s: &str) -> Option<Backend> {
        match s {
            "auto" => Some(Backend::Auto),
            "cpu" => Some(Backend::Cpu),
            "gpu" => Some(Backend::Gpu),
            _ => None,
        }
    }

    /// `auto`, `cpu` or `gpu`.
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::Auto => "auto",
            Backend::Cpu => "cpu",
            Backend::Gpu => "gpu",
        }
    }
}

/// Why an op runs where it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The GPU runs it.
    Gpu,
    /// `backend: cpu` was asked for.
    Forced,
    /// The op (or this case of it, e.g. cloth with self-collision) has no
    /// GPU path.
    NoGpuPath,
    /// No adapter (no GPU, no driver, no `navigator.gpu`).
    NoAdapter,
    /// The only adapter is a software rasteriser (`auto` only).
    Software,
    /// Below the size where the GPU measured faster (`auto` only).
    BelowSize,
    /// The GPU failed (device lost, out of memory, validation, internal,
    /// non-finite results); the CPU ran it instead.
    Failed,
    /// An adapter was found but no device could be opened on it.
    DeviceFailed,
}

/// A backend decision: the GPU or the CPU, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// What ran (or will run).
    pub reason: Reason,
}

impl Decision {
    /// True if the GPU runs it.
    pub fn gpu(&self) -> bool {
        self.reason == Reason::Gpu
    }

    /// For replies: `gpu`, or `cpu (<why>)`.
    pub fn label(&self) -> String {
        match self.reason {
            Reason::Gpu => "gpu".into(),
            Reason::Forced => "cpu".into(),
            Reason::NoGpuPath => "cpu (no gpu path)".into(),
            Reason::NoAdapter => "cpu (no adapter)".into(),
            Reason::Software => "cpu (software adapter)".into(),
            Reason::BelowSize => "cpu (below size)".into(),
            Reason::Failed => "cpu (gpu failed)".into(),
            Reason::DeviceFailed => "cpu (gpu failed: device)".into(),
        }
    }
}

/// What the backend choice needs to know about the adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterSummary {
    /// The adapter's name (e.g. `Apple M2`, `llvmpipe (LLVM 19.1.1, 256 bits)`).
    pub name: String,
    /// The graphics API (`Metal`, `Vulkan`, `Dx12`, `BrowserWebGpu`).
    pub backend: String,
    /// True for a software rasteriser running on the CPU.
    pub software: bool,
}

/// Picks the backend for one job. `has_path`: the op (this case of it) has
/// a GPU path; `adapter`: the cached probe (`None`: no adapter); `size`
/// and `min_size`: the job's size and the threshold where the GPU measured
/// faster (`None`: never measured faster, so `auto` stays on the CPU).
pub fn decide(
    backend: Backend,
    has_path: bool,
    adapter: Option<&AdapterSummary>,
    size: usize,
    min_size: Option<usize>,
) -> Decision {
    let reason = match backend {
        Backend::Cpu => Reason::Forced,
        _ if !has_path => Reason::NoGpuPath,
        Backend::Gpu => match adapter {
            Some(_) => Reason::Gpu,
            None => Reason::NoAdapter,
        },
        Backend::Auto => match adapter {
            None => Reason::NoAdapter,
            Some(a) if a.software => Reason::Software,
            Some(_) if min_size.is_none_or(|m| size < m) => Reason::BelowSize,
            Some(_) => Reason::Gpu,
        },
    };
    Decision { reason }
}

/// Why the GPU could not run a job (the caller falls back to the CPU).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuError {
    /// No adapter.
    NoAdapter(String),
    /// The adapter would not give a device (limits, driver).
    Device(String),
    /// This case has no GPU path (e.g. cloth with self-collision).
    Unsupported(String),
    /// The device failed while running (lost, out of memory, validation).
    Failed(String),
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuError::NoAdapter(s) => write!(f, "no GPU adapter: {s}"),
            GpuError::Device(s) => write!(f, "GPU device: {s}"),
            GpuError::Unsupported(s) => write!(f, "no GPU path: {s}"),
            GpuError::Failed(s) => write!(f, "GPU failed: {s}"),
        }
    }
}

impl std::error::Error for GpuError {}

/// A GPU device and queue, with what is known about its adapter.
#[derive(Debug)]
pub struct GpuDevice {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    summary: AdapterSummary,
    /// Errors wgpu reported outside an error scope, and the device being
    /// lost (see [`GpuDevice::failure`]).
    fault: Arc<Mutex<Faults>>,
}

/// What went wrong on a device outside the error scopes.
#[derive(Debug, Default)]
struct Faults {
    /// How many faults so far (each error outside a scope, and the loss).
    count: u64,
    /// The first and the latest.
    first: Option<String>,
    last: Option<String>,
    /// Why the device was lost, once it is.
    lost: Option<String>,
}

/// True for adapter names and types of software rasterisers.
fn is_software(info: &wgpu::AdapterInfo) -> bool {
    if info.device_type == wgpu::DeviceType::Cpu {
        return true;
    }
    let n = info.name.to_ascii_lowercase();
    ["llvmpipe", "lavapipe", "softpipe", "swiftshader", "microsoft basic render", "warp"]
        .iter()
        .any(|s| n.contains(s))
}

impl GpuDevice {
    /// Requests an adapter and a device for compute (no surface, no
    /// window). With several adapters, real hardware is preferred
    /// (discrete, then integrated), software last.
    // In wasm32 wgpu's handles are not Send; there is one thread anyway.
    #[allow(clippy::arc_with_non_send_sync)]
    pub async fn request() -> Result<Arc<GpuDevice>, GpuError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = Self::pick(&instance).await?;
        let info = adapter.get_info();
        let summary = AdapterSummary {
            name: info.name.clone(),
            backend: format!("{:?}", info.backend),
            software: is_software(&info),
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("meshforge"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })
            .await
            .map_err(|e| GpuError::Device(e.to_string()))?;
        // wgpu's default handler for errors outside an error scope panics,
        // and a lost device would fail every later call: both are recorded
        // here instead, and the work in flight returns an error.
        let fault: Arc<Mutex<Faults>> = Arc::default();
        let f = fault.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| record(&f, format!("uncaptured: {e}"), false)));
        let f = fault.clone();
        device.set_device_lost_callback(move |reason, msg| record(&f, format!("device lost ({reason:?}): {msg}"), true));
        Ok(Arc::new(GpuDevice { device, queue, summary, fault }))
    }

    /// The first fault on this device, if any: an error outside an error
    /// scope, or the device lost. [`shared_device`] replaces a device that
    /// has one.
    ///
    /// Such errors carry no owner. A GPU cloth stops (and its caller
    /// falls back to the CPU) for a fault raised while its own setup or
    /// frame was running, or once the device is lost; a fault that came
    /// earlier from other work on the device does not stop it. When two
    /// sims' frames overlap on one device (several threads), a fault in
    /// that time stops both. In the browser the errors and the loss come
    /// as events, so the attribution there is best effort. Sims holding a
    /// shared device that [`shared_device`] has since replaced keep using
    /// it; their frames fail (and fall back) only if it is lost or faults
    /// again while they run.
    pub fn failure(&self) -> Option<String> {
        self.faults().first.clone()
    }

    fn faults(&self) -> std::sync::MutexGuard<'_, Faults> {
        self.fault.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// How many faults the device has had (to compare across a piece of
    /// work: see [`GpuDevice::fault_since`]).
    pub(crate) fn fault_count(&self) -> u64 {
        self.faults().count
    }

    /// The device is lost, or a fault came after `seen` was read from
    /// [`GpuDevice::fault_count`]: why.
    pub(crate) fn fault_since(&self, seen: u64) -> Option<String> {
        let f = self.faults();
        if let Some(l) = &f.lost {
            return Some(l.clone());
        }
        (f.count != seen).then(|| f.last.clone().unwrap_or_default())
    }


    #[cfg(not(target_arch = "wasm32"))]
    async fn pick(instance: &wgpu::Instance) -> Result<wgpu::Adapter, GpuError> {
        let rank = |a: &wgpu::Adapter| {
            let i = a.get_info();
            if is_software(&i) {
                3
            } else {
                match i.device_type {
                    wgpu::DeviceType::DiscreteGpu => 0,
                    wgpu::DeviceType::IntegratedGpu => 1,
                    _ => 2,
                }
            }
        };
        let mut all = instance.enumerate_adapters(wgpu::Backends::all()).await;
        all.retain(|a| a.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS));
        all.sort_by_key(rank);
        all.into_iter()
            .next()
            .ok_or_else(|| GpuError::NoAdapter("no adapter with compute shaders".into()))
    }

    #[cfg(target_arch = "wasm32")]
    async fn pick(instance: &wgpu::Instance) -> Result<wgpu::Adapter, GpuError> {
        instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
            })
            .await
            .map_err(|e| GpuError::NoAdapter(e.to_string()))
    }

    /// [`GpuDevice::request`], blocking (native only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn request_blocking() -> Result<Arc<GpuDevice>, GpuError> {
        block_on(Self::request())
    }

    /// The adapter: name, API and whether it is software.
    pub fn summary(&self) -> &AdapterSummary {
        &self.summary
    }
}

/// Counts a fault, keeping the first and the latest.
fn record(f: &Mutex<Faults>, why: String, lost: bool) {
    let mut g = f.lock().unwrap_or_else(|p| p.into_inner());
    g.count += 1;
    if g.first.is_none() {
        g.first = Some(why.clone());
    }
    if lost && g.lost.is_none() {
        g.lost = Some(why.clone());
    }
    g.last = Some(why);
}

#[cfg(not(target_arch = "wasm32"))]
static SHARED: Mutex<Option<Result<Arc<GpuDevice>, GpuError>>> = Mutex::new(None);

/// The process's GPU device, requested once and cached (failures too: a
/// machine without a GPU pays for the probe once). A device that failed
/// ([`GpuDevice::failure`]) is dropped from the cache and a new one
/// requested. Native only; in the browser hold the device from
/// [`GpuDevice::request`].
#[cfg(not(target_arch = "wasm32"))]
pub fn shared_device() -> Result<Arc<GpuDevice>, GpuError> {
    let mut g = SHARED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(Ok(d)) = g.as_ref() {
        if d.failure().is_some() {
            *g = None;
        }
    }
    g.get_or_insert_with(GpuDevice::request_blocking).clone()
}

/// Runs a future to completion on this thread (native only: in the
/// browser, `.await` the GPU futures instead). The GPU futures here poll
/// the device themselves.
#[cfg(not(target_arch = "wasm32"))]
pub fn block_on<F: Future>(f: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park_timeout(std::time::Duration::from_millis(1));
    }
}

/// A one-shot value set from a wgpu callback and awaited.
pub(crate) struct OneShot<T>(Arc<Mutex<(Option<T>, Option<Waker>)>>);

impl<T> Clone for OneShot<T> {
    fn clone(&self) -> Self {
        OneShot(self.0.clone())
    }
}

impl<T> OneShot<T> {
    pub(crate) fn new() -> Self {
        OneShot(Arc::new(Mutex::new((None, None))))
    }

    pub(crate) fn set(&self, v: T) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = Some(v);
        if let Some(w) = g.1.take() {
            w.wake();
        }
    }
}

impl<T> Future for OneShot<T> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match g.0.take() {
            Some(v) => Poll::Ready(v),
            None => {
                g.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hw() -> AdapterSummary {
        AdapterSummary { name: "Apple M2".into(), backend: "Metal".into(), software: false }
    }

    fn sw() -> AdapterSummary {
        AdapterSummary { name: "llvmpipe".into(), backend: "Vulkan".into(), software: true }
    }

    #[test]
    fn auto_needs_hardware_a_path_and_size() {
        let d = |b, p, a: Option<&AdapterSummary>, s, m| decide(b, p, a, s, m).label();
        assert_eq!(d(Backend::Auto, true, Some(&hw()), 10_000, Some(5_000)), "gpu");
        assert_eq!(d(Backend::Auto, true, Some(&hw()), 1_000, Some(5_000)), "cpu (below size)");
        assert_eq!(d(Backend::Auto, true, Some(&hw()), 1_000_000, None), "cpu (below size)");
        assert_eq!(d(Backend::Auto, true, Some(&sw()), 1_000_000, Some(1)), "cpu (software adapter)");
        assert_eq!(d(Backend::Auto, true, None, 1_000_000, Some(1)), "cpu (no adapter)");
        assert_eq!(d(Backend::Auto, false, Some(&hw()), 1_000_000, Some(1)), "cpu (no gpu path)");
    }

    #[test]
    fn forced_backends() {
        assert_eq!(decide(Backend::Cpu, true, Some(&hw()), 1 << 20, Some(1)).label(), "cpu");
        // Forced GPU runs on a software adapter (correctness tests) and at any size.
        assert!(decide(Backend::Gpu, true, Some(&sw()), 1, Some(1 << 20)).gpu());
        assert_eq!(decide(Backend::Gpu, true, None, 1, None).label(), "cpu (no adapter)");
        assert_eq!(decide(Backend::Gpu, false, Some(&hw()), 1, None).label(), "cpu (no gpu path)");
    }

    #[test]
    fn parse_round_trip() {
        for b in [Backend::Auto, Backend::Cpu, Backend::Gpu] {
            assert_eq!(Backend::parse(b.as_str()), Some(b));
        }
        assert_eq!(Backend::parse("metal"), None);
    }
}
