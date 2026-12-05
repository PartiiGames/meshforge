//! Process allocator policy of the native `meshforge` CLI.
//!
//! meshforge-bench includes this same file (`#[path]`), so the benchmark's
//! timing process runs with exactly the allocator the CLI ships. Two builds:
//!
//! * default: the system allocator. On glibc, [`configure`] keeps freed heap
//!   pages for reuse (`mallopt`: heap trim threshold [`TRIM_THRESHOLD`],
//!   blocks up to 32 MiB from the heap, heap grown 64 MiB at a time). glibc's
//!   defaults give freed heap tops and large blocks back to the kernel at
//!   `free`, so the next op faults them in again (about 2 us per 4 KiB page
//!   on VMs with free page reporting). Blender's jemalloc keeps freed pages
//!   for 10 s in the same way. Env `MESHFORGE_MALLOC_RETAIN=0` keeps glibc's
//!   defaults.
//! * feature `mimalloc`: mimalloc (MIT, vendored C) as the global allocator,
//!   with its own defaults; [`configure`] then does nothing.
//!
//! Never in the library crate and never on wasm (the wasm allocator never
//! returns memory to the host anyway).

/// Heap top kept resident after frees, at most (glibc `M_TRIM_THRESHOLD`).
#[allow(dead_code)] // unused in the mimalloc build
pub const TRIM_THRESHOLD: i32 = 64 << 20;

#[cfg(all(feature = "mimalloc", not(target_family = "wasm")))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Applies the policy above; call first thing in `main`, before threads
/// start. `off_var` names the env switch (`MESHFORGE_MALLOC_RETAIN` for the
/// CLI): `0` keeps the allocator's defaults. Returns a description for
/// reports.
pub fn configure(off_var: &str) -> String {
    if cfg!(all(feature = "mimalloc", not(target_family = "wasm"))) {
        return "mimalloc (defaults)".into();
    }
    if std::env::var(off_var).as_deref() == Ok("0") {
        return format!("system allocator defaults ({off_var}=0)");
    }
    retain()
}

#[cfg(all(target_os = "linux", target_env = "gnu", not(feature = "mimalloc")))]
#[allow(unsafe_code)]
fn retain() -> String {
    unsafe extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    const M_TRIM_THRESHOLD: i32 = -1;
    const M_TOP_PAD: i32 = -2;
    const M_MMAP_THRESHOLD: i32 = -3;
    // SAFETY: mallopt takes no pointers; called before any thread starts.
    let ok = unsafe {
        mallopt(M_TRIM_THRESHOLD, TRIM_THRESHOLD) == 1
            && mallopt(M_MMAP_THRESHOLD, 32 << 20) == 1
            && mallopt(M_TOP_PAD, 64 << 20) == 1
    };
    if ok {
        format!(
            "glibc, freed pages kept (M_TRIM_THRESHOLD {} MiB, M_MMAP_THRESHOLD 32 MiB, M_TOP_PAD 64 MiB)",
            TRIM_THRESHOLD >> 20
        )
    } else {
        "glibc defaults (mallopt refused)".into()
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu", not(feature = "mimalloc"))))]
fn retain() -> String {
    "system allocator defaults".into()
}

/// `VmRSS` and `VmHWM` of this process in KiB (Linux), for
/// `MESHFORGE_REPORT_RSS=1` and the long-session check.
#[allow(dead_code)] // the bench includes this file but does not call it
pub fn rss_kib() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let get = |k: &str| -> Option<u64> {
        s.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse().ok())
    };
    Some((get("VmRSS")?, get("VmHWM")?))
}
