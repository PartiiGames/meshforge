//! Copy-on-write storage for [`Mesh`](crate::Mesh) arrays.
//!
//! An array is owned (reads and writes cost what a `Vec`'s do, plus one
//! predictable branch) until [`Mesh::share`](crate::Mesh::share) moves it
//! behind an `Arc`. Cloning a shared array only bumps the count; the first
//! write takes it back, without a copy when no one else holds it. The
//! modifier stack shares every stage's output and the command session
//! shares its objects' meshes, so a stage that only moves positions copies
//! positions and shares the rest of its input. Values never change: a
//! write always lands in an array no one else sees.
//!
//! An `Arc` alone would make every write pay an atomic check
//! (`Arc::make_mut`), which edit ops that write per element (dissolve,
//! weights) measurably felt.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// A copy-on-write `Vec<T>`: either owned (writes are plain `Vec` writes
/// behind one predictable branch, no atomics) or shared through an `Arc`
/// after [`CowVec::share`]. Cloning an owned vector copies it, as `Vec`
/// does; cloning a shared one only bumps the count. The first write to a
/// shared vector takes it back (no copy when this is the last owner, else
/// a copy).
pub(crate) enum CowVec<T> {
    Own(Vec<T>),
    Shared(Arc<Vec<T>>),
}

impl<T> CowVec<T> {
    /// Makes later clones share this vector (no copy).
    #[inline]
    pub(crate) fn share(&mut self) {
        if let CowVec::Own(v) = self {
            *self = CowVec::Shared(Arc::new(std::mem::take(v)));
        }
    }
    /// True if both share the same storage.
    #[inline]
    #[allow(dead_code)]
    pub(crate) fn ptr_eq(a: &Self, b: &Self) -> bool {
        match (a, b) {
            (CowVec::Shared(x), CowVec::Shared(y)) => Arc::ptr_eq(x, y),
            _ => false,
        }
    }
}

impl<T: Clone> CowVec<T> {
    /// Unique mutable access, taking the vector back from a share first.
    #[inline]
    pub(crate) fn make_mut(&mut self) -> &mut Vec<T> {
        if let CowVec::Shared(_) = self {
            self.unshare_slow();
        }
        match self {
            CowVec::Own(v) => v,
            CowVec::Shared(_) => unreachable!("unshared above"),
        }
    }
    // Panic safety: the only step that can fail is the copy (`(*a).clone()`
    // when the Arc is still shared). Allocation failure aborts the process
    // (Rust's default `handle_alloc_error`), and `T: Clone` here is plain
    // data (u32, HalfEdge, bool, Span, Influence) whose clone cannot panic.
    // Even if it did unwind, `self` is already a valid empty `Own` vector
    // and the Arc is dropped normally, so no state is left half-built.
    #[cold]
    #[inline(never)]
    fn unshare_slow(&mut self) {
        if let CowVec::Shared(a) = std::mem::replace(self, CowVec::Own(Vec::new())) {
            *self = CowVec::Own(Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone()));
        }
    }
    /// The vector, without a copy when this is the only owner.
    #[inline]
    #[allow(dead_code)]
    pub(crate) fn into_vec(self) -> Vec<T> {
        match self {
            CowVec::Own(v) => v,
            CowVec::Shared(a) => Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone()),
        }
    }
}

impl<T: Clone> Clone for CowVec<T> {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            CowVec::Own(v) => CowVec::Own(v.clone()),
            CowVec::Shared(a) => CowVec::Shared(Arc::clone(a)),
        }
    }
}

impl<T> Default for CowVec<T> {
    #[inline]
    fn default() -> Self {
        CowVec::Own(Vec::new())
    }
}

impl<T> Deref for CowVec<T> {
    type Target = Vec<T>;
    #[inline]
    fn deref(&self) -> &Vec<T> {
        match self {
            CowVec::Own(v) => v,
            CowVec::Shared(a) => a,
        }
    }
}

impl<T: Clone> DerefMut for CowVec<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Vec<T> {
        self.make_mut()
    }
}

impl<T> From<Vec<T>> for CowVec<T> {
    #[inline]
    fn from(v: Vec<T>) -> Self {
        CowVec::Own(v)
    }
}

impl<T> FromIterator<T> for CowVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(it: I) -> Self {
        CowVec::Own(it.into_iter().collect())
    }
}

impl<T: PartialEq> PartialEq for CowVec<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: fmt::Debug> fmt::Debug for CowVec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<'a, T> IntoIterator for &'a CowVec<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut CowVec<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.make_mut().iter_mut()
    }
}

/// A copy-on-write value (one attribute layer, say), owned or shared like
/// [`CowVec`].
pub(crate) enum CowBox<T> {
    Own(T),
    Shared(Arc<T>),
    /// Only inside `share` and `make_mut`, never observed. Panic safety:
    /// `share` cannot fail between setting and replacing it except on
    /// allocation failure (`Arc::new`), which aborts. `make_mut` can fail
    /// only in the copy of a still-shared layer (`AttrData::clone`: an
    /// allocation, which aborts; it never panics), so no unwinding path
    /// leaves `Moving` behind. If one ever did, every accessor stops at
    /// `unreachable!` rather than reading torn data.
    Moving,
}

impl<T> CowBox<T> {
    /// Wraps `v`.
    #[inline]
    pub(crate) fn new(v: T) -> Self {
        CowBox::Own(v)
    }
    /// Makes later clones share this value (no copy).
    #[inline]
    pub(crate) fn share(&mut self) {
        if let CowBox::Own(_) = self {
            if let CowBox::Own(v) = std::mem::replace(self, CowBox::Moving) {
                *self = CowBox::Shared(Arc::new(v));
            }
        }
    }
}

impl<T: Clone> CowBox<T> {
    /// Unique mutable access, taking the value back from a share first
    /// (no copy when this is the last owner, else a copy).
    #[inline]
    pub(crate) fn make_mut(&mut self) -> &mut T {
        if let CowBox::Shared(_) = self {
            if let CowBox::Shared(a) = std::mem::replace(self, CowBox::Moving) {
                *self = CowBox::Own(Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone()));
            }
        }
        match self {
            CowBox::Own(v) => v,
            _ => unreachable!("taken back above"),
        }
    }
    /// The value, without a copy when this is the only owner.
    #[inline]
    pub(crate) fn into_inner(self) -> T {
        match self {
            CowBox::Own(v) => v,
            CowBox::Shared(a) => Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone()),
            CowBox::Moving => unreachable!("never observed"),
        }
    }
}

impl<T: Clone> Clone for CowBox<T> {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            CowBox::Own(v) => CowBox::Own(v.clone()),
            CowBox::Shared(a) => CowBox::Shared(Arc::clone(a)),
            CowBox::Moving => unreachable!("never observed"),
        }
    }
}

impl<T> Deref for CowBox<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        match self {
            CowBox::Own(v) => v,
            CowBox::Shared(a) => a,
            CowBox::Moving => unreachable!("never observed"),
        }
    }
}

impl<T: Clone> DerefMut for CowBox<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        self.make_mut()
    }
}

impl<T> From<T> for CowBox<T> {
    #[inline]
    fn from(v: T) -> Self {
        CowBox::Own(v)
    }
}

impl<T: PartialEq> PartialEq for CowBox<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: fmt::Debug> fmt::Debug for CowBox<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_clones_copy_shared_clones_share() {
        let mut a: CowVec<u32> = vec![1, 2, 3].into();
        let b = a.clone();
        assert!(!CowVec::ptr_eq(&a, &b));
        a.share();
        let mut c = a.clone();
        assert!(CowVec::ptr_eq(&a, &c));
        c[1] = 9;
        assert!(!CowVec::ptr_eq(&a, &c));
        assert_eq!(*a, vec![1, 2, 3]);
        assert_eq!(*c, vec![1, 9, 3]);
        // The last owner takes the vector back without a copy.
        let p = a.as_ptr();
        let mut d = a;
        d[0] = 7;
        assert_eq!(d.as_ptr(), p);
        assert_eq!(d.into_vec(), vec![7, 2, 3]);
        assert_eq!(b.into_vec(), vec![1, 2, 3]);
    }

    use crate::attr::{AttrData, AttrDomain, AttrKind, NORMAL, UV0};
    use crate::skin::{Influence, SkinWeights};
    use crate::Mesh;

    fn shared_cube() -> Mesh {
        let mut m = Mesh::cube(2.0);
        m.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
        m.add_attr(AttrDomain::Vertex, NORMAL, AttrKind::Vec3);
        let mut w = SkinWeights::new(m.vertex_slots());
        for v in 0..m.vertex_slots() {
            let infl = [
                Influence { bone: 0, weight: 0.3 },
                Influence { bone: 1, weight: 0.5 },
            ];
            w.set(v, &infl).unwrap();
        }
        m.set_skin_weights(w).unwrap();
        let e = m.edges().next().unwrap();
        m.set_sharp(e, true);
        m.share();
        m
    }

    fn layer_ptr(m: &Mesh, d: AttrDomain, n: &str) -> *const AttrData {
        m.attr(d, n).unwrap()
    }

    #[test]
    fn sharp_writes_stay_on_their_side() {
        let base = shared_cube();
        let snap = base.clone();
        let mut c = base.clone();
        assert!(CowVec::ptr_eq(&c.sharp, &base.sharp));
        let es: Vec<_> = c.edges().take(3).collect();
        c.set_sharp(es[0], false);
        c.set_sharp(es[2], true);
        assert_eq!(base, snap);
        assert!(base.is_sharp(es[0]) && !base.is_sharp(es[2]));
        assert!(!c.is_sharp(es[0]) && c.is_sharp(es[2]));
        // And the other way: writing the original leaves the clone alone.
        let mut b2 = base.clone();
        let c2 = b2.clone();
        b2.set_sharp(es[1], true);
        assert!(!c2.is_sharp(es[1]));
    }

    #[test]
    fn weight_edits_on_a_clone_leave_the_original() {
        let base = shared_cube();
        let snap = base.clone();
        let mut c = base.clone();
        let r = crate::skin_edit::normalize_weights(&mut c, None, &[]).unwrap();
        assert!(r.changed > 0);
        let sum = |m: &Mesh, v: usize| -> f32 {
            m.skin_weights().unwrap().get(v).iter().map(|i| i.weight).sum()
        };
        assert!((sum(&c, 0) - 1.0).abs() < 1e-6);
        assert!((sum(&base, 0) - 0.8).abs() < 1e-6);
        assert_eq!(base, snap);
        // Unchanged layers and connectivity are still shared.
        assert!(CowVec::ptr_eq(&c.he, &base.he));
        assert_eq!(
            layer_ptr(&c, AttrDomain::Corner, UV0),
            layer_ptr(&base, AttrDomain::Corner, UV0)
        );
    }

    #[test]
    fn layer_add_and_remove_on_a_clone_leave_the_original() {
        let base = shared_cube();
        let snap = base.clone();
        let uv = layer_ptr(&base, AttrDomain::Corner, UV0);
        let mut c = base.clone();
        // A new layer on the clone only.
        c.add_attr(AttrDomain::Face, "w", AttrKind::F32);
        // Dropping a shared layer releases it without a copy.
        assert!(c.discard_attr(AttrDomain::Vertex, NORMAL));
        assert!(!c.discard_attr(AttrDomain::Vertex, NORMAL));
        // Removing one returns a copy; the original keeps its own.
        let got = c.remove_attr(AttrDomain::Corner, UV0).unwrap();
        assert_eq!(&got, base.attr(AttrDomain::Corner, UV0).unwrap());
        assert!(c.attr(AttrDomain::Face, "w").is_some());
        assert!(c.attr(AttrDomain::Vertex, NORMAL).is_none());
        assert!(base.attr(AttrDomain::Face, "w").is_none());
        assert!(base.attr(AttrDomain::Vertex, NORMAL).is_some());
        assert_eq!(layer_ptr(&base, AttrDomain::Corner, UV0), uv);
        assert_eq!(base, snap);
        // A write to a layer the clone still shares copies that layer only.
        let mut d = base.clone();
        d.add_vertex([9.0, 9.0, 9.0]);
        assert_eq!(base, snap);
        assert_eq!(d.vertex_slots(), base.vertex_slots() + 1);
        assert_eq!(
            d.attr(AttrDomain::Vertex, NORMAL).unwrap().len(),
            base.vertex_slots() + 1
        );
    }

    #[test]
    fn box_shares_until_written() {
        let mut a = CowBox::new(vec![1.0f32; 4]);
        a.share();
        let mut b = a.clone();
        b[0] = 2.0;
        assert_eq!(a[0], 1.0);
        assert_eq!(b[0], 2.0);
        assert_eq!(b.into_inner(), vec![2.0, 1.0, 1.0, 1.0]);
        assert_eq!(a.into_inner(), vec![1.0; 4]);
    }
}
