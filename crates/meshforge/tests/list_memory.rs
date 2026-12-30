//! Commands that look at pairs need memory in proportion to the objects and
//! to what they reply, not to the pairs: with many parts at one place those
//! grow with the square. Measured with a counting global allocator, so this
//! test lives in its own binary.
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

#![cfg(feature = "command")]

use meshforge::command::Session;
use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(c, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Relaxed);
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The reply to `cmd` and the peak bytes it took.
fn measured(s: &mut Session, cmd: &Value) -> (Value, usize) {
    let cmd = cmd.to_string();
    let base = CUR.load(Relaxed);
    PEAK.store(base, Relaxed);
    let out = s.apply_json(&cmd);
    let peak = PEAK.load(Relaxed) - base;
    (serde_json::from_str(&out).unwrap(), peak)
}

fn ok(s: &mut Session, cmd: Value) {
    let r = measured(s, &cmd).0;
    assert_eq!(r["ok"], true, "{cmd}: {r}");
}

/// `n` cubes that all cross each other, as objects of their own or as one.
fn cubes(n: usize, one: bool) -> Session {
    let mut s = Session::new();
    if one {
        ok(
            &mut s,
            json!({"op":"create_primitive","kind":"cube","name":"a"}),
        );
        ok(
            &mut s,
            json!({"op":"array","object":"a","count":n,"offset":[1e-3 / 2.0, 1e-3 / 3.0, 1e-3 / 5.0]}),
        );
    } else {
        for i in 0..n {
            let at = i as f64 * 1e-3;
            ok(
                &mut s,
                json!({"op":"create_primitive","kind":"cube","name":format!("c{i}"),"center":[at / 2.0, at / 3.0, at / 5.0]}),
            );
        }
    }
    s
}

/// Twice the objects: about twice the memory (four times the pairs).
fn grows_with_the_objects(
    what: &str,
    sizes: [usize; 2],
    one: bool,
    cmd: &Value,
    check: impl Fn(usize, &Value),
) {
    let mut peaks = Vec::new();
    for n in sizes {
        let (r, peak) = measured(&mut cubes(n, one), cmd);
        check(n, &r);
        eprintln!("{what}, {n}: peak {peak} bytes");
        peaks.push(peak);
    }
    assert_eq!(sizes[1], 2 * sizes[0]);
    assert!(
        peaks[1] < 5 * peaks[0] / 2,
        "{what}: {peaks:?} bytes for {sizes:?}"
    );
}

/// Nearly all pairs cross; the nearest neighbours count as touching.
fn crossing(n: usize, count: &Value) {
    let (count, pairs) = (count.as_u64().unwrap() as usize, n * (n - 1) / 2);
    assert!(
        count <= pairs && count > pairs * 9 / 10,
        "{count} of {pairs}"
    );
}

fn contacts() {
    let sizes = [250, 500];
    grows_with_the_objects(
        "check_contacts",
        sizes,
        false,
        &json!({"op":"check_contacts"}),
        |n, r| crossing(n, &r["result"]["contacts"]["intersecting"]),
    );
    let cmd = json!({"op":"check_contacts","require":{"intersecting":0}});
    grows_with_the_objects("check_contacts with require", sizes, false, &cmd, |n, r| {
        let e = &r["error"];
        assert_eq!(e["failures"].as_array().unwrap().len(), 100);
        crossing(n, &e["failures_total"]);
    });
}

/// Fewer entries than the list of crossing faces may have (8 million), and
/// more.
fn self_intersections() {
    let cmd = json!({"op":"query","object":"a","include":["validate"]});
    grows_with_the_objects("query", [750, 1500], true, &cmd, |n, r| {
        let v = &r["result"]["query"]["validate"];
        assert!(
            v["overlapping_parts"].as_u64().unwrap() as usize > n * n,
            "{v}"
        );
    });
}

/// Self-collision of parts in each other is refused before their pairs fill
/// the memory.
fn cloth() {
    let cmd = json!({"op":"cloth_simulate","object":"a","frames":1,"self_collision":true});
    let mut peaks = Vec::new();
    for n in [600, 1200] {
        let (r, peak) = measured(&mut cubes(n, true), &cmd);
        eprintln!("cloth, {n}: peak {peak} bytes");
        let e = r["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"));
        assert!(
            e.contains("lie in each other") && e.contains("nothing was changed"),
            "{e}"
        );
        peaks.push(peak);
    }
    // The limit's 16 million pairs of 8 bytes, in vectors that grow by
    // doubling, and the cloth.
    assert!(peaks.iter().all(|&p| p < 400 << 20), "{peaks:?}");
}

/// One test, so that nothing else allocates while it measures.
#[test]
fn memory_follows_the_objects_not_their_pairs() {
    contacts();
    self_intersections();
    cloth();
}
