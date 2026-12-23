//! What a move-only modifier (simple deform, lattice, wave, shrinkwrap,
//! smooth, cast) reads of a mesh besides its positions. Their bodies take a
//! [`Topo`] and the positions apart, so the modifier stack can run them on
//! a positions buffer over another stage's mesh without copying it
//! (`stack.rs`, `StageMesh`); the plain `&mut Mesh` functions split the
//! mesh and call the same bodies.

use crate::math::Point3;
use crate::mesh::{HalfEdge, Mesh, DEAD};

/// A mesh's topology without its positions.
#[derive(Clone, Copy)]
pub(crate) struct Topo<'a> {
    /// Outgoing half-edge per vertex slot (`DEAD`: deleted).
    pub v_he: &'a [u32],
    /// Half-edges.
    pub he: &'a [HalfEdge],
    /// Live vertices ([`Mesh::num_vertices`]).
    pub live: usize,
}

impl<'a> Topo<'a> {
    /// The topology of `m` (its positions are not read through this).
    pub fn of(m: &'a Mesh) -> Self {
        Topo {
            v_he: &m.v_he,
            he: &m.he,
            live: m.num_vertices(),
        }
    }

    /// Live vertex slots, in slot order ([`Mesh::is_vertex_alive`]).
    pub fn alive(&self) -> Vec<bool> {
        self.v_he.iter().map(|&h| h != DEAD).collect()
    }
}

/// `m`'s topology and its positions, apart.
pub(crate) fn split(m: &mut Mesh) -> (Topo<'_>, &mut Vec<Point3>) {
    let live = m.num_vertices();
    (
        Topo {
            v_he: &m.v_he,
            he: &m.he,
            live,
        },
        &mut m.pos,
    )
}

/// One stage's mesh in the modifier stack: `over` (the evaluation's base
/// when `None`) with its positions replaced by `pos` when given and its
/// stored normals and tangents dropped when `strip`. A move-only stage
/// writes a new positions buffer over its input's `over` instead of
/// copying the whole mesh; anything that needs a real [`Mesh`] (a stage
/// that changes topology, the evaluation's result) materializes it once.
///
/// `over: None` is sound in the cache: a stage's chained key starts from
/// the base's content hash, so a hit has the same base content.
#[derive(Clone, Debug, Default)]
pub(crate) struct StageMesh {
    pub over: Option<std::sync::Arc<Mesh>>,
    pub pos: Option<std::sync::Arc<Vec<Point3>>>,
    pub strip: bool,
}

impl StageMesh {
    /// A whole mesh.
    pub fn full(m: std::sync::Arc<Mesh>) -> Self {
        StageMesh {
            over: Some(m),
            pos: None,
            strip: false,
        }
    }

    /// The mesh whose topology (and kept layers) this stage has.
    pub fn topo<'a>(&'a self, base: &'a Mesh) -> &'a Mesh {
        self.over.as_deref().unwrap_or(base)
    }

    /// This stage's positions.
    pub fn positions<'a>(&'a self, base: &'a Mesh) -> &'a [Point3] {
        match &self.pos {
            Some(p) => p,
            None => &self.topo(base).pos,
        }
    }

    /// True if this stage is `topo(base)` as it is.
    pub fn is_whole(&self) -> bool {
        self.pos.is_none() && !self.strip
    }

    /// Positions bytes this stage holds beyond its `over` mesh (for memory
    /// accounting).
    #[cfg(feature = "command")]
    pub fn extra_bytes(&self) -> usize {
        self.pos.as_ref().map_or(0, |p| p.len() * core::mem::size_of::<Point3>())
    }

    /// The stage as a mesh of its own (a plain clone when whole).
    pub fn to_mesh(&self, base: &Mesh) -> Mesh {
        let over = self.topo(base);
        if self.is_whole() {
            return over.clone();
        }
        let pos = match &self.pos {
            Some(p) => copy(p),
            None => copy(&over.pos),
        };
        assemble(over, pos, self.strip)
    }

    /// [`to_mesh`](Self::to_mesh), taking the positions buffer when no one
    /// else holds it; a whole stage over a mesh of its own returns that.
    pub fn into_arc(self, base: &Mesh) -> std::sync::Arc<Mesh> {
        match self {
            StageMesh {
                over: Some(m),
                pos: None,
                strip: false,
            } => m,
            StageMesh {
                over,
                pos: Some(p),
                strip,
            } => {
                let pos = std::sync::Arc::try_unwrap(p).unwrap_or_else(|p| copy(&p));
                std::sync::Arc::new(assemble(over.as_deref().unwrap_or(base), pos, strip))
            }
            s => std::sync::Arc::new(s.to_mesh(base)),
        }
    }
}

/// `over` with positions `pos` (same slots), and without its stored normals
/// and tangents when `strip` (as `strip_normals` / `strip_shading` remove
/// them: the first layer of each name, the order of the rest kept; layer
/// names are unique, `AttrLayers::insert`).
fn assemble(over: &Mesh, pos: Vec<Point3>, strip: bool) -> Mesh {
    debug_assert_eq!(pos.len(), over.pos.len());
    let layers = |l: &crate::attr::AttrLayers| {
        if !strip {
            return l.clone();
        }
        let first = |name: &str| l.layers.iter().position(|(n, _)| n == name);
        let (a, b) = (first(crate::attr::NORMAL), first(crate::attr::TANGENT));
        crate::attr::AttrLayers {
            layers: l
                .layers
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != a && Some(*i) != b)
                .map(|(_, x)| x.clone())
                .collect(),
        }
    };
    Mesh {
        v_he: copy(&over.v_he),
        pos,
        he: copy(&over.he),
        f_he: copy(&over.f_he),
        dead_v: over.dead_v,
        dead_e: over.dead_e,
        dead_f: over.dead_f,
        vattrs: layers(&over.vattrs),
        cattrs: layers(&over.cattrs),
        fattrs: over.fattrs.clone(),
        weights: over.weights.clone(),
        seams: over.seams.clone(),
        sharp: over.sharp.clone(),
    }
}

/// A copy of `v`; large arrays are copied in parallel with `rayon` (the
/// fresh pages then fault in on several threads).
pub(crate) fn copy<T: Copy + Send + Sync>(v: &[T]) -> Vec<T> {
    #[cfg(feature = "rayon")]
    if v.len() >= 1 << 15 {
        use rayon::prelude::*;
        return v.par_iter().copied().collect();
    }
    v.to_vec()
}
