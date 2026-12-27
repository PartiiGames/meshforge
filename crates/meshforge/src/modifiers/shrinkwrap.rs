//! The shrinkwrap modifier's wrap: moves every vertex onto a target
//! surface, matching Blender's Shrinkwrap modifier as its manual documents
//! it (and as its outputs show; never its source).
//!
//! Wrap methods ([`WrapMethod`]):
//! - `nearest`: the closest point of the target's surface;
//! - `project`: the first hit of a ray from the vertex along an axis (or,
//!   without one, the vertex's own angle-weighted normal), forwards
//!   (`positive`), backwards (`negative`) or both (the nearer hit wins).
//!   `cull` refuses hits on the faces' front or back sides (a culled first
//!   hit blocks the ray; `invert_cull` swaps the sides for the backward
//!   ray), `limit` > 0 caps the distance. Vertices whose rays miss stay.
//!   A vertex already on the target (within 1e-6 of the larger of the
//!   target's size and its largest coordinate) hits it at distance 0 and
//!   stays, in either direction.
//! - `nearest_vertex`: the closest target vertex.
//!
//! `offset` is applied along the *projection line*, the line from the
//! surface point back to the vertex, as [`SnapMode`] says:
//! - `on_surface`: towards the vertex's original position (a vertex already
//!   on the surface gets no offset);
//! - `outside_surface`: towards the outside of the target;
//! - `above_surface`: along the target's smooth normal there;
//! - `inside`: a vertex at least `offset` inside the target stays, others
//!   go to `offset` inside;
//! - `outside`: a vertex at least `offset` outside stays, others go to
//!   `offset` outside.
//!
//! Inside and outside come from the angle-weighted pseudo-normal of the
//! nearest feature (as in `ops::fit::FitTarget`). `nearest_vertex`
//! always offsets towards the original position. Each vertex is
//! independent, so with the `rayon` feature they run in parallel; results
//! are the same bits either way.

use crate::math::Vec3;

/// How each vertex finds its place on the target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum WrapMethod {
    /// The closest surface point (Blender: Nearest Surface Point).
    #[default]
    Nearest,
    /// A ray along an axis or the vertex normal (Blender: Project).
    Project,
    /// The closest target vertex (Blender: Nearest Vertex).
    NearestVertex,
}

/// How the offset is applied (Blender: Snap Mode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum SnapMode {
    /// Always moved; offset towards the original position.
    #[default]
    OnSurface,
    /// Only vertices outside (or within `offset` of the inside) move.
    Inside,
    /// Only vertices inside (or within `offset` of the outside) move.
    Outside,
    /// Always moved; offset towards the outside.
    OutsideSurface,
    /// Always moved; offset along the target's smooth normal.
    AboveSurface,
}

/// Which face sides a projection ignores.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum CullFace {
    /// No culling.
    #[default]
    Off,
    /// Hits on a face's front (its normal facing the ray) are refused.
    Front,
    /// Hits on a face's back are refused.
    Back,
}

/// Options of [`shrinkwrap_to`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WrapOptions {
    /// Wrap method.
    pub method: WrapMethod,
    /// Snap mode (ignored by `nearest_vertex`).
    pub snap: SnapMode,
    /// Distance kept from the target.
    pub offset: f32,
    /// Project: the ray direction (any length > 0); `None` uses each
    /// vertex's normal.
    pub axis: Option<Vec3>,
    /// Project: cast along the direction.
    pub positive: bool,
    /// Project: cast against the direction.
    pub negative: bool,
    /// Project: face sides to ignore.
    pub cull: CullFace,
    /// Project: swap `cull` for the backward ray.
    pub invert_cull: bool,
    /// Project: longest ray (0: no limit).
    pub limit: f32,
}

impl Default for WrapOptions {
    /// Blender's defaults: nearest surface point, on surface, offset 0;
    /// projection forwards along the normal, no culling, no limit.
    fn default() -> Self {
        WrapOptions {
            method: WrapMethod::Nearest,
            snap: SnapMode::OnSurface,
            offset: 0.0,
            axis: None,
            positive: true,
            negative: false,
            cull: CullFace::Off,
            invert_cull: false,
            limit: 0.0,
        }
    }
}

/// What [`shrinkwrap_to`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WrapReport {
    /// Vertices whose position changed.
    pub moved: usize,
    /// Project: vertices whose rays missed (left in place).
    pub missed: usize,
    /// Inside / outside: vertices already where they may be (left in place).
    pub kept: usize,
}

#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub use imp::shrinkwrap_to;
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
pub(crate) use imp::shrinkwrap_pos;

#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
mod target;

#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate"
))]
mod imp {
    use super::*;
    use crate::math::{add, dot, length, normalize, scale, sub, Point3};
    use crate::mesh::Mesh;
    use crate::modifiers::moved::{split, Topo};
    use crate::strands::kdtree::{KdTree, Nearest};
    use super::target::WrapTarget;

    /// Where one vertex goes: `Ok(p)` moves it to `p`; `Err(miss)` leaves
    /// it, `miss` true for a ray that missed (or no target point), false
    /// for a vertex the snap mode keeps or a dead slot.
    type Place = Result<Point3, bool>;

    /// The snap rule for a vertex at `p` whose surface point is `h`, with
    /// outward normal `n_out()` there (`smooth`: the smooth normal, for
    /// `above_surface`). Each is read only by the modes that need it.
    fn snap(
        p: Point3,
        h: Point3,
        n_out: impl FnOnce() -> Vec3,
        smooth: impl FnOnce() -> Vec3,
        o: &WrapOptions,
    ) -> Place {
        let d = sub(p, h);
        let len = length(d);
        let off = o.offset;
        // The projection line: from the surface towards p.
        let line = if len > 0.0 {
            scale(d, 1.0 / len)
        } else {
            [0.0; 3]
        };
        // The line oriented towards the outside (the normal when p is on
        // the surface), and p's signed distance (negative inside).
        let side = || {
            let n_out = n_out();
            let outside = len == 0.0 || dot(d, n_out) >= 0.0;
            let out_line = if len == 0.0 {
                n_out
            } else if outside {
                line
            } else {
                scale(line, -1.0)
            };
            (out_line, if outside { len } else { -len })
        };
        Ok(match o.snap {
            SnapMode::OnSurface => add(h, scale(line, off)),
            SnapMode::OutsideSurface => add(h, scale(side().0, off)),
            SnapMode::AboveSurface => add(h, scale(smooth(), off)),
            SnapMode::Inside => {
                let (out_line, signed) = side();
                if signed <= -off {
                    return Err(false);
                }
                add(h, scale(out_line, -off))
            }
            SnapMode::Outside => {
                let (out_line, signed) = side();
                if signed >= off {
                    return Err(false);
                }
                add(h, scale(out_line, off))
            }
        })
    }

    /// Runs `f(v, p, prev)` for every live slot `v` at position `p`, in
    /// fixed runs of `RUN` slots (in parallel with rayon; the runs do not
    /// depend on it), writes each `Ok` place over the slot and counts what
    /// happened. `prev` is state that lasts through one run (nearest keeps
    /// the last triangle in it). Each slot reads only its own input, so
    /// writing in place gives what a separate output would.
    pub(super) fn write_runs(
        t: Topo<'_>,
        pos: &mut [Point3],
        f: impl Fn(usize, Point3, &mut Option<u32>) -> Place + Sync + Send,
    ) -> WrapReport {
        const RUN: usize = 256;
        let run = |i: usize, c: &mut [Point3]| {
            let mut rep = WrapReport::default();
            let mut prev = None;
            for (j, p) in c.iter_mut().enumerate() {
                let v = i * RUN + j;
                if t.v_he[v] == crate::mesh::DEAD {
                    continue;
                }
                match f(v, *p, &mut prev) {
                    Ok(q) => {
                        if q != *p {
                            *p = q;
                            rep.moved += 1;
                        }
                    }
                    Err(true) => rep.missed += 1,
                    Err(false) => rep.kept += 1,
                }
            }
            rep
        };
        let sum = |a: WrapReport, b: WrapReport| WrapReport {
            moved: a.moved + b.moved,
            missed: a.missed + b.missed,
            kept: a.kept + b.kept,
        };
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            pos.par_chunks_mut(RUN)
                .enumerate()
                .map(|(i, c)| run(i, c))
                .reduce(WrapReport::default, sum)
        }
        #[cfg(not(feature = "rayon"))]
        pos.chunks_mut(RUN)
            .enumerate()
            .map(|(i, c)| run(i, c))
            .fold(WrapReport::default(), sum)
    }

    /// Moves every vertex of `mesh` onto `target` (see the module docs).
    /// Topology, layers and skin weights are kept. Vertices stay where
    /// `target` has no faces (or, for `nearest_vertex`, no vertices).
    pub fn shrinkwrap_to(mesh: &mut Mesh, target: &Mesh, o: &WrapOptions) -> WrapReport {
        #[cfg(test)]
        let mut tp = std::time::Instant::now();
        let normals = along_normals(o).then(|| mesh.vertex_normals());
        #[cfg(test)]
        prof::mark("to: vertex normals", &mut tp);
        let (t, pos) = split(mesh);
        wrap(t, pos, target, o, |_| normals.unwrap_or_default())
    }

    /// [`shrinkwrap_to`] on positions `pos` over topology `t`. `normals`
    /// gives the vertex normals of the input positions it is handed (the
    /// mesh with topology `t` and those positions); it is called only when
    /// the options project along vertex normals (project without an axis).
    pub(crate) fn shrinkwrap_pos(
        t: Topo<'_>,
        pos: &mut [Point3],
        target: &Mesh,
        o: &WrapOptions,
        normals: impl FnOnce(&[Point3]) -> Vec<Vec3> + Send,
    ) -> WrapReport {
        wrap(t, pos, target, o, normals)
    }

    /// The options project along the vertex normals (project, no axis).
    fn along_normals(o: &WrapOptions) -> bool {
        o.method == WrapMethod::Project && o.axis.is_none()
    }

    /// Moves each live slot of `pos` to its place on `target` and counts
    /// them (nothing moves when the target has nothing to wrap onto).
    /// `normals` gives the input's vertex normals; it is called, before any
    /// slot moves, only when the options project along vertex normals.
    fn wrap(
        t: Topo<'_>,
        pos: &mut [Point3],
        target: &Mesh,
        o: &WrapOptions,
        normals: impl FnOnce(&[Point3]) -> Vec<Vec3> + Send,
    ) -> WrapReport {
        match o.method {
            WrapMethod::NearestVertex => {
                let pts: Vec<Point3> = target.vertices().map(|v| target.position(v)).collect();
                if pts.is_empty() {
                    return WrapReport::default();
                }
                let ids: Vec<u32> = (0..pts.len() as u32).collect();
                let tree = KdTree::new(&pts, &ids);
                write_runs(t, pos, |_, p, _| {
                    let mut nb = Nearest::default();
                    tree.nearest(p, 1, &mut nb);
                    let Some(&(_, i)) = nb.first() else {
                        return Err(true);
                    };
                    let q = pts[i as usize];
                    let line = normalize(sub(p, q));
                    Ok(add(q, scale(line, o.offset)))
                })
            }
            WrapMethod::Nearest => {
                let Some(t2) = WrapTarget::new(target, true, true) else {
                    return WrapReport::default();
                };
                // Runs of neighbouring vertices: each search starts bounded
                // by the distance to the previous vertex's triangle, which
                // prunes most of the tree. The bound is a little above
                // that distance, so the search finds the same point as an
                // unbounded one; runs are fixed, so threads do not matter.
                write_runs(t, pos, |_, p, prev| {
                    let bound = prev.map_or(f32::INFINITY, |tri| {
                        let d2 = t2.dist2_to(p, tri);
                        d2 * (1.0 + 1e-4) + 1e-12
                    });
                    let hit = t2.nearest(p, bound).or_else(|| t2.nearest(p, f32::INFINITY));
                    match hit {
                        Some((h, tri, bary, n_out)) => {
                            *prev = Some(tri);
                            snap(p, h, || n_out, || t2.smooth_normal(tri, bary), o)
                        }
                        None => Err(true),
                    }
                })
            }
            WrapMethod::Project => {
                // On the surface, no snap mode reads a normal of the
                // target: its side tables are not built (nor its face
                // normals, without culling). The target and the input's
                // normals are independent: built side by side.
                #[cfg(test)]
                let mut tp = std::time::Instant::now();
                let input: &[Point3] = pos;
                let (t2, normals) = join(
                    || {
                        WrapTarget::new(
                            target,
                            o.snap != SnapMode::OnSurface,
                            o.cull != CullFace::Off,
                        )
                    },
                    || {
                        if o.axis.is_none() {
                            normals(input)
                        } else {
                            Vec::new()
                        }
                    },
                );
                let Some(t2) = t2 else {
                    return WrapReport::default();
                };
                #[cfg(test)]
                prof::mark("wrap: target || normals(pos)", &mut tp);
                let axis = o.axis.map(normalize);
                // Inclusive, with a little slack for the rounding of a
                // ray that ends exactly on the surface.
                let t_max = if o.limit > 0.0 {
                    o.limit * (1.0 + 1e-5) + 1e-7
                } else {
                    f32::INFINITY
                };
                let (front, back) = (o.cull == CullFace::Front, o.cull == CullFace::Back);
                let (nfront, nback) = if o.invert_cull {
                    (back, front)
                } else {
                    (front, back)
                };
                let rep = write_runs(t, pos, |v, p, _| {
                    let d = axis.unwrap_or_else(|| normals[v]);
                    if d == [0.0; 3] {
                        return Err(true);
                    }
                    let fwd = if o.positive {
                        t2.ray_first(p, d, t_max, front, back)
                    } else {
                        None
                    };
                    let bwd = if o.negative {
                        t2.ray_first(p, scale(d, -1.0), t_max, nfront, nback)
                    } else {
                        None
                    };
                    let hit = match (fwd, bwd) {
                        (Some(f), Some(b)) => Some(if b.3 < f.3 { b } else { f }),
                        (f, b) => f.or(b),
                    };
                    let Some((h, tri, bary, _)) = hit else {
                        return Err(true);
                    };
                    snap(
                        p,
                        h,
                        || t2.pseudo_normal(tri, bary),
                        || t2.smooth_normal(tri, bary),
                        o,
                    )
                });
                #[cfg(test)]
                prof::mark("wrap: rays + snap (write_runs)", &mut tp);
                #[cfg(test)]
                drop((normals, t2));
                #[cfg(test)]
                prof::mark("wrap: drop normals + target", &mut tp);
                rep
            }
        }
    }

    /// `(f(), g())`, concurrently with the `rayon` feature.
    fn join<A: Send, B: Send>(f: impl FnOnce() -> A + Send, g: impl FnOnce() -> B + Send) -> (A, B) {
        #[cfg(feature = "rayon")]
        {
            rayon::join(f, g)
        }
        #[cfg(not(feature = "rayon"))]
        {
            (f(), g())
        }
    }

    /// Phase timers inside the wrap for the profiling test (test builds
    /// only; off unless the test turns them on).
    #[cfg(test)]
    pub(super) mod prof {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Mutex;
        use std::time::Instant;
        pub static ON: AtomicBool = AtomicBool::new(false);
        pub static LOG: Mutex<Vec<(&'static str, f64)>> = Mutex::new(Vec::new());
        /// Logs the time since `*t` under `name` and restarts `*t`.
        pub fn mark(name: &'static str, t: &mut Instant) {
            if ON.load(Ordering::Relaxed) {
                LOG.lock().unwrap().push((name, t.elapsed().as_secs_f64() * 1e3));
            }
            *t = Instant::now();
        }
    }
}

#[cfg(all(
    test,
    any(
        feature = "cloth",
        feature = "weights",
        feature = "command",
        feature = "boolean",
        feature = "decimate"
    )
))]
mod tests;
