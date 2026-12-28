//! The last words of `meshforge make`: an answer prepared while there is
//! memory, given when there is none.
//!
//! [`Answer::give`] writes it and ends the process without allocating. The
//! watch of `make` uses it at its limits. With `--agent`, [`answer`] also
//! has it given when an allocation fails before that, at a limit somebody
//! else set (`ulimit -v`, a container): Rust would abort with no reply.
//!
//! How: a failed allocation returns null to whoever asked. Code that copes
//! (`try_reserve`, reading a file) goes on as ever; all other code ends in
//! `handle_alloc_error`, which aborts, and the handler of that signal finds
//! that this thread's last failure was memory. Only on Unix; elsewhere a
//! failed allocation aborts as it always did.

use crate::error::CliError;

/// A finished reply.
#[derive(Clone)]
pub struct Answer {
    out: Vec<u8>,
    err: Vec<u8>,
    code: u8,
}

impl Answer {
    /// `out` for stdout.
    pub fn new(out: String, code: u8) -> Answer {
        Answer {
            out: out.into_bytes(),
            err: Vec::new(),
            code,
        }
    }

    pub fn error(e: &CliError, json: bool) -> Answer {
        let out = if json {
            format!("{}\n", e.to_json())
        } else {
            String::new()
        };
        Answer {
            err: format!("{e}\n").into_bytes(),
            ..Answer::new(out, e.exit.code())
        }
    }

    /// Writes the answer and ends the process, once however many threads
    /// ask. Allocates nothing and waits for no lock.
    pub fn give(&self) -> ! {
        use std::sync::atomic::{AtomicBool, Ordering};
        static GIVEN: AtomicBool = AtomicBool::new(false);
        if !GIVEN.swap(true, Ordering::SeqCst) {
            sys::end(&self.out, &self.err, self.code);
        }
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

pub use sys::{answer, give_up, small_steps, spare, Memory};

#[cfg(unix)]
#[allow(unsafe_code)]
mod sys {
    use super::Answer;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::fs::File;
    use std::io::Write;
    use std::mem::ManuallyDrop;
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::FileExt;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicPtr, Ordering};

    unsafe extern "C" {
        fn _exit(code: i32) -> !;
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    const SIGABRT: i32 = 6;

    pub fn end(out: &[u8], err: &[u8], code: u8) -> ! {
        for (fd, text) in [(1, out), (2, err)] {
            // SAFETY: stdout and stderr stay open as long as the process,
            // and ManuallyDrop keeps this from closing them.
            let mut f = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
            let _ = f.write_all(text);
        }
        // SAFETY: takes a number and does not return.
        unsafe { _exit(i32::from(code)) }
    }

    /// The system's allocator; only what happens at a null is added.
    struct Walled;

    #[global_allocator]
    static WALLED: Walled = Walled;

    thread_local! {
        /// This thread was refused memory.
        static REFUSED: Cell<bool> = const { Cell::new(false) };
    }
    /// What to say if that ends the process; null: nothing.
    static ANSWER: AtomicPtr<Answer> = AtomicPtr::new(null_mut());
    /// Memory kept for when there is no other.
    static SPARE: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    const SPARE_LAYOUT: Layout = match Layout::from_size_align(4 << 20, 16) {
        Ok(l) => l,
        Err(_) => panic!(),
    };

    /// After a null: once more with the spare memory, if there is any.
    #[cold]
    fn refused(again: impl Fn() -> *mut u8) -> *mut u8 {
        if free_spare() {
            let p = again();
            if !p.is_null() {
                return p;
            }
        }
        let _ = REFUSED.try_with(|r| r.set(true));
        null_mut()
    }

    // SAFETY: every call goes to System with the caller's own arguments, and
    // what it returns is passed on; a null means that nothing was allocated
    // (and, for realloc, that the old block still stands), so asking a
    // second time is allowed.
    unsafe impl GlobalAlloc for Walled {
        #[inline]
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            // SAFETY: the caller's contract is the same.
            let p = unsafe { System.alloc(l) };
            if p.is_null() {
                // SAFETY: as above.
                return refused(|| unsafe { System.alloc(l) });
            }
            p
        }
        #[inline]
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            // SAFETY: the caller's contract is the same.
            let p = unsafe { System.alloc_zeroed(l) };
            if p.is_null() {
                // SAFETY: as above.
                return refused(|| unsafe { System.alloc_zeroed(l) });
            }
            p
        }
        #[inline]
        unsafe fn realloc(&self, old: *mut u8, l: Layout, size: usize) -> *mut u8 {
            // SAFETY: the caller's contract is the same.
            let p = unsafe { System.realloc(old, l, size) };
            if p.is_null() {
                // SAFETY: as above; `old` was not freed.
                return refused(|| unsafe { System.realloc(old, l, size) });
            }
            p
        }
        #[inline]
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            // SAFETY: the caller's contract is the same.
            unsafe { System.dealloc(p, l) }
        }
    }

    /// Runs on SIGABRT, on the thread that aborts. Returning lets the abort
    /// go on.
    extern "C" fn aborted(_: i32) {
        if REFUSED.try_with(Cell::get).unwrap_or(false) {
            give_up();
        }
    }

    /// From here on `a` is given if the process would end for want of
    /// memory. `None`: it aborts, as without this.
    pub fn answer(a: Option<Answer>) {
        let p = a.map_or(null_mut(), |a| Box::into_raw(Box::new(a)));
        // The old one is leaked: another thread may be reading it.
        ANSWER.store(p, Ordering::SeqCst);
        if !p.is_null() {
            // SAFETY: `aborted` reads atomics and a thread local, writes to
            // files and exits. A thread local may allocate when a thread
            // first uses it (macOS); the threads this is for have set theirs
            // before they abort.
            unsafe { signal(SIGABRT, aborted) };
        }
    }

    /// Gives the last [`answer`], if there is one.
    pub fn give_up() {
        // SAFETY: null, or a box that `answer` leaked.
        if let Some(a) = unsafe { ANSWER.load(Ordering::SeqCst).as_ref() } {
            a.give();
        }
    }

    fn free_spare() -> bool {
        let p = SPARE.swap(null_mut(), Ordering::SeqCst);
        if !p.is_null() {
            // SAFETY: `spare` got it from System with this layout, and the
            // swap gave it to this thread alone.
            unsafe { System.dealloc(p, SPARE_LAYOUT) };
        }
        !p.is_null()
    }

    /// Keeps 4 MB back for the small things that writing files needs, or
    /// gives them up. False: they cannot be had.
    pub fn spare(keep: bool) -> bool {
        free_spare();
        if keep {
            // SAFETY: the layout has a size.
            let p = unsafe { System.alloc(SPARE_LAYOUT) };
            SPARE.store(p, Ordering::SeqCst);
            return !p.is_null();
        }
        true
    }

    /// Has the heap grow in steps of 4 MB instead of the 64 MB that
    /// `alloc::configure` sets: near a limit on address space a big step
    /// fails where the memory asked for would fit.
    pub fn small_steps() {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            unsafe extern "C" {
                fn mallopt(param: i32, value: i32) -> i32;
            }
            const M_TOP_PAD: i32 = -2;
            // SAFETY: mallopt takes no pointers, and locks what it changes.
            unsafe { mallopt(M_TOP_PAD, 4 << 20) };
        }
    }

    /// Reads this process' resident memory without allocating.
    pub struct Memory(Option<File>);

    impl Memory {
        pub fn open() -> Memory {
            Memory(File::open("/proc/self/status").ok())
        }
        /// KiB; `None` where the system does not say (only Linux does).
        pub fn resident_kib(&self) -> Option<u64> {
            let mut buf = [0u8; 4096];
            let n = self.0.as_ref()?.read_at(&mut buf, 0).ok()?;
            super::resident_in(&buf[..n])
        }
    }
}

#[cfg(not(unix))]
mod sys {
    use super::Answer;
    use std::io::Write;

    pub fn end(out: &[u8], err: &[u8], code: u8) -> ! {
        let _ = std::io::stdout().write_all(out);
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().write_all(err);
        std::process::exit(i32::from(code))
    }
    pub fn answer(_: Option<Answer>) {}
    pub fn spare(_: bool) -> bool {
        true
    }
    pub fn small_steps() {}
    pub fn give_up() {}
    pub struct Memory;
    impl Memory {
        pub fn open() -> Memory {
            Memory
        }
        pub fn resident_kib(&self) -> Option<u64> {
            None
        }
    }
}

/// `VmRSS` in the text of `/proc/self/status`, KiB.
#[cfg_attr(not(unix), allow(dead_code))]
fn resident_in(status: &[u8]) -> Option<u64> {
    let key = b"VmRSS:";
    let at = status.windows(key.len()).position(|w| w == key)? + key.len();
    let digits = status[at..].iter().skip_while(|b| b.is_ascii_whitespace());
    let mut n = None;
    for b in digits.take_while(|b| b.is_ascii_digit()) {
        n = Some(n.unwrap_or(0) * 10 + u64::from(b - b'0'));
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resident_memory_is_read() {
        let s = b"Name:\tx\nVmHWM:\t  99 kB\nVmRSS:\t  1234 kB\nRssAnon:\t 7 kB\n";
        assert_eq!(resident_in(s), Some(1234));
        assert_eq!(resident_in(b"VmRSS:"), None);
        assert_eq!(resident_in(b""), None);
        let now = Memory::open().resident_kib();
        assert_eq!(now.is_some(), cfg!(target_os = "linux"), "{now:?}");
        if let (Some(now), Some((old_way, _))) = (now, crate::alloc::rss_kib()) {
            assert!(
                now > 1000 && now.abs_diff(old_way) < 200_000,
                "{now} {old_way}"
            );
        }
    }

    #[test]
    fn an_error_is_prepared_whole() {
        let e = CliError::command("too_much_work", "m").hint("h");
        let a = Answer::error(&e, true);
        let j: serde_json::Value = serde_json::from_slice(&a.out).unwrap();
        assert_eq!(
            (&j["error"]["message"], a.code),
            (&serde_json::json!("m"), 1)
        );
        assert!(a.out.ends_with(b"}\n") && a.err == b"error: m\n  fix: h\n");
        assert!(Answer::error(&e, false).out.is_empty());
    }
}
