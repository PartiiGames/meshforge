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
//! that this thread was refused memory. Rust also aborts on a full stack, or
//! on a panic that cannot be caught; those share a second answer. Only on
//! Unix; elsewhere the process aborts as it always did.
//!
//! One end has no answer: the main thread's stack grows as it is used, and
//! where the limit leaves it no room the kernel sends SIGSEGV. So the work
//! runs on a stack that is all there from the start ([`on_fixed_stack`]).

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

    /// What a command replies when it is done.
    pub fn result(out: &crate::Out, code: u8, json: bool) -> Answer {
        if !json {
            return Answer::new(out.text.clone(), code);
        }
        let mut j = out.json.clone();
        if let Some(o) = j.as_object_mut() {
            o.entry("ok").or_insert(serde_json::Value::Bool(true));
        }
        Answer::new(format!("{j}\n"), code)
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

/// As much as the main thread usually may take (`ulimit -s`). Address space:
/// only what is used becomes memory.
const STACK: usize = 8 << 20;

/// Runs `f` on a thread whose whole stack is set aside before it starts.
/// The error: there is no room for that thread.
pub fn on_fixed_stack<T: Send>(f: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    std::thread::scope(|s| {
        let t = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(s, f)?;
        Ok(t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
    })
}

pub use sys::{answer, answers, give_up, panicked, small_steps, spare, Memory};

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
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

    unsafe extern "C" {
        fn _exit(code: i32) -> !;
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    const SIGABRT: i32 = 6;

    pub fn end(out: &[u8], err: &[u8], code: u8) -> ! {
        say(1, out);
        say(2, err);
        // SAFETY: takes a number and does not return.
        unsafe { _exit(i32::from(code)) }
    }

    /// Writes to stdout (1) or stderr (2). Allocates nothing.
    fn say(fd: i32, text: &[u8]) {
        // SAFETY: stdout and stderr stay open as long as the process, and
        // ManuallyDrop keeps this from closing them.
        let mut f = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
        let _ = f.write_all(text);
    }

    /// The system's allocator; only what happens at a null is added.
    struct Walled;

    #[global_allocator]
    static WALLED: Walled = Walled;

    thread_local! {
        /// This thread was refused memory.
        static REFUSED: Cell<bool> = const { Cell::new(false) };
    }
    /// What to say if that ends the process, and if something else aborts it;
    /// null: nothing.
    static ANSWER: AtomicPtr<[Answer; 2]> = AtomicPtr::new(null_mut());
    /// There has been one.
    static ANSWERS: AtomicBool = AtomicBool::new(false);
    /// The panics nobody has caught yet, as text; null: none.
    static PANICS: AtomicPtr<String> = AtomicPtr::new(null_mut());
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
        let refused = REFUSED.try_with(Cell::get).unwrap_or(false);
        // SAFETY: null, or a box that `panicked` leaked.
        if let (false, Some(p)) = (refused, unsafe { PANICS.load(Ordering::SeqCst).as_ref() }) {
            say(2, p.as_bytes());
        }
        give(usize::from(!refused));
    }

    /// Notes a panic, in case it ends in an abort; `None`: all were caught.
    pub fn panicked(text: Option<&str>) {
        let new = text.map_or(null_mut(), |t| {
            // SAFETY: null, or a box that this function leaked.
            let old = unsafe { PANICS.load(Ordering::SeqCst).as_ref() };
            let old = old.map_or("", |s| s.as_str());
            Box::into_raw(Box::new(format!("{old}{t}\n")))
        });
        // The old one is leaked: another thread may be reading it.
        PANICS.store(new, Ordering::SeqCst);
    }

    /// From here on the first is given if the process would end for want of
    /// memory, the second if it would abort for another reason. `None`: it
    /// aborts, as without this.
    pub fn answer(a: Option<[Answer; 2]>) {
        let p = a.map_or(null_mut(), |a| Box::into_raw(Box::new(a)));
        // The old one is leaked: another thread may be reading it.
        ANSWER.store(p, Ordering::SeqCst);
        if !p.is_null() {
            ANSWERS.store(true, Ordering::SeqCst);
            // SAFETY: `aborted` reads atomics and a thread local, writes to
            // files and exits. The thread local has no destructor. On Linux
            // it is part of the thread's own block and reading it is a load.
            // On macOS a thread's first use of it calls malloc: a thread
            // that was refused memory has used it, but one whose stack ran
            // full may not have. If that happened inside malloc, the
            // handler can hang or abort again there; the time limit then
            // ends the process, or it ends without a reply.
            unsafe { signal(SIGABRT, aborted) };
        }
    }

    /// Whether [`answer`] is in use: then the last word is an [`Answer`] too,
    /// so that there is only one.
    pub fn answers() -> bool {
        ANSWERS.load(Ordering::SeqCst)
    }

    /// Gives the last [`answer`] for want of memory, if there is one.
    pub fn give_up() {
        give(0);
    }

    fn give(which: usize) {
        // SAFETY: null, or a box that `answer` leaked.
        if let Some(a) = unsafe { ANSWER.load(Ordering::SeqCst).as_ref() } {
            a[which].give();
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
    /// fails where the memory asked for would fit. And one heap for all
    /// threads: glibc sets 64 MB of address space aside for each further
    /// one, and the work would no longer use the main thread's. To be called
    /// before there are threads.
    pub fn small_steps() {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            unsafe extern "C" {
                fn mallopt(param: i32, value: i32) -> i32;
            }
            const M_TOP_PAD: i32 = -2;
            const M_ARENA_MAX: i32 = -8;
            // SAFETY: mallopt takes no pointers, and locks what it changes.
            unsafe {
                mallopt(M_TOP_PAD, 4 << 20);
                mallopt(M_ARENA_MAX, 1);
            }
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
    pub fn answer(_: Option<[Answer; 2]>) {}
    pub fn answers() -> bool {
        false
    }
    pub fn panicked(_: Option<&str>) {}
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
