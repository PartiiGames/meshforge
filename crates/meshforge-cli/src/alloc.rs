//! Process allocator policy of the native `meshforge` CLI.
//!
//! meshforge-bench includes this same file (`#[path]`), so the benchmark's
//! timing process and memory pass run with exactly the allocator setting the
//! CLI ships.
//!
//! On 64-bit Linux with glibc, [`configure`] keeps freed heap pages for
//! reuse, as Blender's jemalloc does (it keeps freed pages for 10 s):
//! `mallopt` with heap trim threshold 64 MiB, blocks up to 32 MiB served from
//! the heap (`M_MMAP_THRESHOLD`, glibc's maximum) and the heap grown 64 MiB
//! at a time (`M_TOP_PAD`; address space, pages count only once touched).
//! glibc's defaults give freed heap tops and large blocks back to the kernel
//! at `free`, so the next op faults them in again (about 1-2 us per 4 KiB
//! page on VMs with free page reporting). Env `MESHFORGE_MALLOC_RETAIN=0`
//! keeps glibc's defaults. Elsewhere (macOS, Windows, musl, 32-bit glibc,
//! whose mmap threshold maximum is below 32 MiB) nothing changes.
//!
//! Never in the library crate and never on wasm (the wasm allocator never
//! returns memory to the host anyway). mimalloc as the global allocator was
//! measured against this and not taken (bench-blender/README "Allocator").

/// Heap top kept resident after frees, at most (glibc `M_TRIM_THRESHOLD`).
/// Only 64-bit glibc: there all three values are within glibc's limits, so
/// the setting never half-applies.
#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "64"))]
pub const TRIM_THRESHOLD: i32 = 64 << 20;

/// Applies the policy above; call first thing in `main`, before threads
/// start. `off_var` names the env switch (`MESHFORGE_MALLOC_RETAIN` for the
/// CLI): `0` keeps the allocator's defaults. Returns a description for
/// reports.
pub fn configure(off_var: &str) -> String {
    if std::env::var(off_var).as_deref() == Ok("0") {
        return format!("system allocator defaults ({off_var}=0)");
    }
    retain()
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "64"))]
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

#[cfg(not(all(target_os = "linux", target_env = "gnu", target_pointer_width = "64")))]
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
