//! What [`Mesh::triangulate`](super::Mesh::triangulate) and
//! `ops::triangulate` share: exact signs, the quad whose halves come near
//! zero area, and which rule holds on a thread.
//!
//! `m - 2` triangles over an outline's `m` corners cover every point as often
//! as the outline winds round it if none of them is reversed: inside a simple
//! outline once. So a polygon is split as it always was, and only if a
//! triangle came out reversed (rounded signs, a corner on a diagonal) it is
//! split again with exact ones (`ops::triangulate::split_exact`).
//!
//! Up to 0.7.1 it was not. What such triangles made is part of the sessions
//! that those versions saved, so their commands run by the old [`Rule`]. It
//! belongs to a thread: a parallel part that triangulates must hand it on
//! (`ops::util::join`, or [`Rule::here`] before and [`Rule::enter`] inside).
//! Tests fail if a reversed triangle turns up on a rayon worker that was not
//! handed one.

use crate::math::{cross, dot, sub, Point3, Vec3};

/// Twice the signed area of (a, b, c); the sign is exact.
#[inline]
pub(crate) fn turn(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
    let d = |x: f32, y: f32| x as f64 - y as f64;
    let (l, r) = (d(b[0], a[0]) * d(c[1], a[1]), d(b[1], a[1]) * d(c[0], a[0]));
    let t = l - r;
    // (Shewchuk's bound for the plain formula is 3.4e-16 of the sum.)
    if t.abs() >= 4e-16 * (l.abs() + r.abs()) {
        t
    } else {
        exact_turn(a, b, c)
    }
}

/// Whether (a, b, c) turns left beyond doubt, in `f32`: rounding makes less
/// than 2.4e-7 of the sum, and nothing near 1e-36 where products are tiny.
/// Else [`turn`] has to say.
#[inline]
pub(crate) fn surely_left(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let l = (b[0] - a[0]) * (c[1] - a[1]);
    let r = (b[1] - a[1]) * (c[0] - a[0]);
    l - r > 1e-6 * (l.abs() + r.abs()) + 1e-36
}

/// [`turn`] where it is rare: a call, not a copy.
#[cold]
#[inline(never)]
pub(crate) fn turn_call(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
    turn(a, b, c)
}

#[cold]
#[inline(never)]
fn exact_turn(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
    let q = |p: [f32; 2]| robust::Coord {
        x: p[0] as f64,
        y: p[1] as f64,
    };
    robust::orient2d(q(a), q(b), q(c))
}

/// The plane to look along `n` in: coordinates `u` and `v` (times the sign).
pub(crate) fn plane_axes(n: Vec3) -> (usize, usize, f32) {
    let ax = if n[0].abs() >= n[1].abs() && n[0].abs() >= n[2].abs() {
        0
    } else if n[1].abs() >= n[2].abs() {
        1
    } else {
        2
    };
    let (u, v) = match ax {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    (u, v, if n[ax] < 0.0 { -1.0 } else { 1.0 })
}

/// Whether one of the `count` triangles `tri` of a face with Newell normal `n`
/// lies reversed over others: by more than rounding makes, and (long thin
/// faces) really.
pub(crate) fn any_folded(n: Vec3, count: usize, tri: &dyn Fn(usize) -> [Point3; 3]) -> bool {
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let area = |[a, b, c]: [Point3; 3]| -> [f64; 3] {
        let d = |p: Point3, k: usize| p[k] as f64 - a[k] as f64;
        std::array::from_fn(|k| {
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            d(b, u) * d(c, v) - d(b, v) * d(c, u)
        })
    };
    let (mut all, mut most, mut sum) = ([0.0; 3], [0.0; 3], 0.0);
    for k in 0..count {
        let x = area(tri(k));
        all = [all[0] + x[0], all[1] + x[1], all[2] + x[2]];
        sum += dot(x, x).sqrt();
        if dot(x, x) > dot(most, most) {
            most = x;
        }
    }
    // If they cancel out, as in a bow tie: seen along the largest.
    let mut along = n;
    if dot(all, all).sqrt() < 1e-4 * sum {
        all = most;
        along = most.map(|x| x as f32);
    }
    let (u, v, sign) = plane_axes(along);
    (0..count).any(|k| {
        let [a, b, c] = tri(k).map(|p| [p[u], p[v] * sign]);
        dot(area(tri(k)), all) < -1e-4 * dot(all, all) && turn(a, b, c) < 0.0
    })
}

/// A half of a quad with less than this part of `dot(n, n)` along the quad's
/// normal `n` (its share of the area) may be reversed for all that rounded
/// signs say: [`settle_quad`] decides.
pub(crate) const THIN: f32 = 1e-3;

/// Whether quad `p` with normal `n` is cut from corner 0 to 2 (else 1 to 3),
/// `first` being what the rounded signs chose: the other cut if that one has a
/// [`THIN`] or reversed half, one that is reversed exactly, and the other's
/// worst is better.
#[cold]
#[inline(never)]
pub(crate) fn settle_quad(p: [Point3; 4], n: Vec3, first: bool) -> bool {
    let (u, v, sign) = plane_axes(n);
    // Two halves of the first cut, two of the other.
    const HALVES: [[usize; 3]; 4] = [[0, 1, 2], [0, 2, 3], [1, 2, 3], [1, 3, 0]];
    let (this, other) = if first { (0, 2) } else { (2, 0) };
    let mut worst = [0.0f64; 4];
    for (w, h) in worst.iter_mut().zip(HALVES) {
        let [a, b, c] = h.map(|i| [p[i][u], p[i][v] * sign]);
        *w = turn(a, b, c);
    }
    let w = worst[this].min(worst[this + 1]);
    if w >= 0.0 || worst[other].min(worst[other + 1]) <= w {
        return first;
    }
    // Seen along the normal (a bent quad looks otherwise in the plane): the
    // chosen cut is not clearly good, and the other one folds nothing.
    let mut low = [0.0f32; 4];
    for (l, h) in low.iter_mut().zip(HALVES) {
        let [a, b, c] = h.map(|i| p[i]);
        *l = dot(cross(sub(b, a), sub(c, a)), n);
    }
    let thin = THIN * dot(n, n);
    if low[this].min(low[this + 1]) > thin
        || low[other].min(low[other + 1]) < -thin
        || Rule::keeps_reversed()
    {
        return first;
    }
    !first
}

/// Which rule a thread splits polygons by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Rule {
    /// Nobody said: today's.
    #[cfg(feature = "replay-060")]
    Unset,
    Today,
    /// Reversed triangles stay, as up to 0.7.1.
    #[cfg(feature = "replay-060")]
    Old,
}

#[cfg(feature = "replay-060")]
std::thread_local! {
    static RULE: std::cell::Cell<Rule> = const { std::cell::Cell::new(Rule::Unset) };
}

/// Ends [`Rule::enter`].
pub(crate) struct Entered(#[cfg(feature = "replay-060")] Rule);

impl Rule {
    /// This thread's.
    #[inline]
    pub(crate) fn here() -> Rule {
        #[cfg(feature = "replay-060")]
        {
            match RULE.get() {
                #[cfg(feature = "rayon")]
                Rule::Unset if rayon::current_thread_index().is_some() => Rule::Unset,
                Rule::Unset => Rule::Today,
                r => r,
            }
        }
        #[cfg(not(feature = "replay-060"))]
        Rule::Today
    }

    /// Makes it this thread's until the result is dropped.
    #[inline]
    pub(crate) fn enter(self) -> Entered {
        #[cfg(feature = "replay-060")]
        {
            Entered(RULE.replace(self))
        }
        #[cfg(not(feature = "replay-060"))]
        Entered()
    }

    pub(crate) fn is_old(self) -> bool {
        #[cfg(feature = "replay-060")]
        return self == Rule::Old;
        #[cfg(not(feature = "replay-060"))]
        false
    }

    /// Whether the reversed triangle just found stays.
    pub(crate) fn keeps_reversed() -> bool {
        #[cfg(all(test, feature = "replay-060"))]
        assert_ne!(
            Rule::here(),
            Rule::Unset,
            "a reversed triangle on a worker that was not handed the rule"
        );
        Rule::here().is_old()
    }
}

#[cfg(feature = "replay-060")]
impl Drop for Entered {
    fn drop(&mut self) {
        RULE.set(self.0);
    }
}

#[cfg(test)]
mod tests;
