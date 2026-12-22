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
    /// Only inside `share` and `make_mut`, never observed.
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
