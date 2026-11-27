//! Stable index handles.

macro_rules! handle {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub(crate) u32);

        impl $name {
            /// Creates a handle from a raw slot index.
            ///
            /// The handle is only meaningful for the mesh it came from; check it
            /// with the mesh's `is_*_alive` method before use if unsure.
            #[inline]
            pub const fn new(index: u32) -> Self {
                Self(index)
            }

            /// The raw slot index (usable to index attribute layers).
            #[inline]
            pub const fn index(self) -> usize {
                self.0 as usize
            }

            /// The raw slot index as `u32`.
            #[inline]
            pub const fn raw(self) -> u32 {
                self.0
            }
        }
    };
}

handle!(
    /// Handle to a vertex slot.
    VertId
);
handle!(
    /// Handle to a half-edge slot. The two half-edges of edge `e` are `2e` and `2e+1`.
    HalfEdgeId
);
handle!(
    /// Handle to an (undirected) edge slot.
    EdgeId
);
handle!(
    /// Handle to a face slot.
    FaceId
);

impl HalfEdgeId {
    /// The opposite half-edge of the same edge.
    #[inline]
    pub const fn twin(self) -> HalfEdgeId {
        HalfEdgeId(self.0 ^ 1)
    }

    /// The edge this half-edge belongs to.
    #[inline]
    pub const fn edge(self) -> EdgeId {
        EdgeId(self.0 >> 1)
    }
}

impl EdgeId {
    /// One of the two half-edges of this edge (`side` 0 or 1).
    #[inline]
    pub const fn halfedge(self, side: u32) -> HalfEdgeId {
        HalfEdgeId((self.0 << 1) | (side & 1))
    }
}
