//! Runs a command and prints its wall time and peak RSS as one JSON line:
//! `{"ms":1.23,"maxrss_bytes":2097152,"exit":0}` (scripts/budgets/native.py).
//!
//!     peakrss <command> [args...]
//!
//! Why a helper: Linux carries a process's RSS high-water mark across
//! exec, and a child forked from a big parent (python, node) starts with
//! the parent's pages mapped, so its `ru_maxrss` never reads below the
//! parent's size. Forked from this small process instead, the floor is
//! this helper's own footprint (about 2 MB), not the parent's.
//! Unix only. The command's stdout goes to /dev/null (stdout is the JSON
//! line); its stderr passes through.
use std::process::{Command, Stdio};
use std::time::Instant;

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: peakrss <command> [args...]");
        std::process::exit(2);
    }
    let t0 = Instant::now();
    let child = Command::new(&args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| {
            eprintln!("peakrss: cannot run {}: {e}", args[0]);
            std::process::exit(127);
        });
    let mut status: libc::c_int = 0;
    // SAFETY: zeroed rusage is a valid value; wait4 fills it for our own child.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    let pid = child.id() as libc::pid_t;
    let r = unsafe { libc::wait4(pid, &mut status, 0, &mut ru) };
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    if r != pid {
        eprintln!("peakrss: wait4 failed");
        std::process::exit(1);
    }
    let exit = if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else {
        128 + libc::WTERMSIG(status)
    };
    // ru_maxrss is in KiB on Linux, bytes on macOS.
    let scale = if cfg!(target_os = "macos") { 1 } else { 1024 };
    println!(
        "{{\"ms\":{ms:.3},\"maxrss_bytes\":{},\"exit\":{exit}}}",
        ru.ru_maxrss as i64 * scale
    );
}

#[cfg(not(unix))]
fn main() {
    eprintln!("peakrss: unix only");
    std::process::exit(2);
}
