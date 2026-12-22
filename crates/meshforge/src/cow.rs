//! Copy-on-write storage for [`Mesh`](crate::Mesh) arrays.
//!
//! Cloning a mesh clones each array's `Arc` only; the first write to an array
//! that is shared copies it (`Arc::make_mut`). A stage that only moves
//! positions therefore shares the topology, attribute layers and weights of
//! its input. Values never change: a write always lands in an array no one
//! else sees, so the copy-on-write is invisible in every output.
//!
//! Reading goes through `Deref` to `Vec<T>` and costs one extra pointer hop.
//! Each `DerefMut` pays an uncontended atomic check, so hot write loops take
//! `&mut *field` (or [`CowVec::make_mut`]) once and index the `Vec` directly.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// A copy-on-write `Vec<T>`.
pub(crate) struct CowVec<T>(Arc<Vec<T>>);

impl<T> CowVec<T> {
    /// Wraps `v` (no copy).
    #[inline]
    pub(crate) fn new(v: Vec<T>) -> Self {
        CowVec(Arc::new(v))
    }
    /// True if both share the same storage.
    #[inline]
    #[allow(dead_code)]
    pub(crate) fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
}

impl<T: Clone> CowVec<T> {
    /// Unique mutable access, copying the data first if it is shared.
    #[inline]
    pub(crate) fn make_mut(&mut self) -> &mut Vec<T> {
        Arc::make_mut(&mut self.0)
    }
    /// The vector, without a copy when this is the only owner.
    #[inline]
    #[allow(dead_code)]
    pub(crate) fn into_vec(self) -> Vec<T> {
        Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone())
    }
}

impl<T> Clone for CowVec<T> {
    #[inline]
    fn clone(&self) -> Self {
        CowVec(Arc::clone(&self.0))
    }
}

impl<T> Default for CowVec<T> {
    #[inline]
    fn default() -> Self {
        CowVec(Arc::new(Vec::new()))
    }
}

impl<T> Deref for CowVec<T> {
    type Target = Vec<T>;
    #[inline]
    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T: Clone> DerefMut for CowVec<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Vec<T> {
        Arc::make_mut(&mut self.0)
    }
}

impl<T> From<Vec<T>> for CowVec<T> {
    #[inline]
    fn from(v: Vec<T>) -> Self {
        CowVec::new(v)
    }
}

impl<T> FromIterator<T> for CowVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(it: I) -> Self {
        CowVec::new(it.into_iter().collect())
    }
}

impl<T: PartialEq> PartialEq for CowVec<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T: fmt::Debug> fmt::Debug for CowVec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (*self.0).fmt(f)
    }
}

impl<'a, T> IntoIterator for &'a CowVec<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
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

/// A copy-on-write box (one attribute layer, say).
pub(crate) struct CowBox<T>(Arc<T>);

impl<T> CowBox<T> {
    /// Wraps `v`.
    #[inline]
    pub(crate) fn new(v: T) -> Self {
        CowBox(Arc::new(v))
    }
}

impl<T: Clone> CowBox<T> {
    /// Unique mutable access, copying the value first if it is shared.
    #[inline]
    pub(crate) fn make_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
    /// The value, without a copy when this is the only owner.
    #[inline]
    pub(crate) fn into_inner(self) -> T {
        Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone())
    }
}

impl<T> Clone for CowBox<T> {
    #[inline]
    fn clone(&self) -> Self {
        CowBox(Arc::clone(&self.0))
    }
}

impl<T> Deref for CowBox<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for CowBox<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<T> From<T> for CowBox<T> {
    #[inline]
    fn from(v: T) -> Self {
        CowBox::new(v)
    }
}

impl<T: PartialEq> PartialEq for CowBox<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T: fmt::Debug> fmt::Debug for CowBox<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (*self.0).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_shares_until_written() {
        let a: CowVec<u32> = vec![1, 2, 3].into();
        let mut b = a.clone();
        assert!(CowVec::ptr_eq(&a, &b));
        b[1] = 9;
        assert!(!CowVec::ptr_eq(&a, &b));
        assert_eq!(*a, vec![1, 2, 3]);
        assert_eq!(*b, vec![1, 9, 3]);
        // A unique owner writes in place.
        let p = b.as_ptr();
        b[0] = 7;
        assert_eq!(b.as_ptr(), p);
        assert_eq!(b.clone().into_vec(), vec![7, 9, 3]);
    }

    #[test]
    fn box_shares_until_written() {
        let a = CowBox::new(vec![1.0f32; 4]);
        let mut b = a.clone();
        b[0] = 2.0;
        assert_eq!(a[0], 1.0);
        assert_eq!(b[0], 2.0);
        assert_eq!(b.into_inner(), vec![2.0, 1.0, 1.0, 1.0]);
    }
}
