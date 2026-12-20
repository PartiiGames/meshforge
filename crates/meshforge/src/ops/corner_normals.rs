//! Per-corner normals with hard edges: flat, smooth, or auto-smooth by angle.
//!
//! A corner is a (face, vertex) pair, stored on the half-edge that leaves the
//! vertex inside the face (see [`crate::attr`]). Corners around a vertex are
//! grouped into smooth fans: two faces sharing an edge join their corners at
//! both edge ends when the edge is smooth. Each fan gets the angle-weighted
//! average of its faces' normals (the same weighting as
//! [`Mesh::vertex_normals`](crate::Mesh::vertex_normals)).
//!
//! * [`NormalMode::Flat`]: every edge is hard; corners take their face normal.
//! * [`NormalMode::Smooth`]: every interior edge is smooth.
//! * [`NormalMode::Auto`]: an interior edge is smooth when the angle between
//!   its two face normals is at most `angle_deg`. A cube stays a cube, a
//!   finely tessellated sphere stays round.
//!
//! Open boundaries always separate fans. Writing the result as a corner
//! `normal` layer makes exporters split vertices exactly at the hard edges.

use crate::math::{add, dot, normalize, scale, sub, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};

/// How hard edges are chosen for [`corner_normals`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NormalMode {
    /// Faceted: every corner has its face's normal.
    Flat,
    /// Smooth across every interior edge.
    Smooth,
    /// Smooth across edges whose dihedral angle (between face normals) is at
    /// most this many degrees; hard elsewhere.
    Auto {
        /// Threshold in degrees (0..=180).
        angle_deg: f32,
    },
}

/// Unit normal per corner, indexed by half-edge slot (`halfedge_slots()`
/// entries; boundary and deleted half-edges get zero).
///
/// Fans are merged across smooth edges and each fan's angle-weighted face
/// normals are summed in half-edge order. With `rayon` and more than one
/// thread, each fan is instead found by one walk around its vertex and the
/// fans run in parallel; both give the same bits. Linear in the number of
/// corners, also at high-valence poles, with one exception on the parallel
/// path: at a pinched (non-manifold) vertex, a closed ring its stored
/// half-edge does not reach is summed once per corner, O(k²) for a ring of
/// k corners.
pub fn corner_normals(mesh: &Mesh, mode: NormalMode) -> Vec<Vec3> {
    corner_normals_with(mesh, mode, &[])
}

/// [`corner_normals`] with extra hard edges: `hard[e]` true makes edge slot
/// `e` hard whatever `mode` says (a shorter slice leaves the rest to
/// `mode`). [`crate::ops::hard_edges`] builds it from the mesh's sharp edges
/// and flat faces. An empty slice gives [`corner_normals`]' bits.
pub fn corner_normals_with(mesh: &Mesh, mode: NormalMode, hard: &[bool]) -> Vec<Vec3> {
    corner_normals_fnorm(mesh, mode, hard, &mesh.face_normals())
}

/// [`corner_normals_with`] given the mesh's face normals
/// ([`Mesh::face_normals`](crate::Mesh::face_normals)), for callers that
/// already have them.
pub(crate) fn corner_normals_fnorm(
    mesh: &Mesh,
    mode: NormalMode,
    hard: &[bool],
    fnorm: &[Vec3],
) -> Vec<Vec3> {
    #[cfg(feature = "rayon")]
    if rayon::current_num_threads() > 1 {
        return corner_normals_fans(mesh, mode, hard, fnorm);
    }
    corner_normals_serial(mesh, mode, hard, fnorm)
}

/// The parallel version: one walk per fan (see [`corner_normals`]).
#[cfg(any(feature = "rayon", test))]
fn corner_normals_fans(mesh: &Mesh, mode: NormalMode, hard: &[bool], fnorm: &[Vec3]) -> Vec<Vec3> {
    use crate::ops::util::{collect, fill};
    use core::sync::atomic::{AtomicU32, Ordering};
    let nh = mesh.he.len();
    let mut out = vec![[0.0f32; 3]; nh];
    let he = &mesh.he;
    let face_of = |h: usize| -> Option<usize> {
        let x = he[h];
        (x.from != DEAD && x.face != NONE).then_some(x.face as usize)
    };
    if let NormalMode::Flat = mode {
        fill(&mut out, |h| face_of(h).map_or([0.0; 3], |f| fnorm[f]));
        return out;
    }
    let cos_thr = match mode {
        NormalMode::Auto { angle_deg } => hard_cos(angle_deg),
        _ => -2.0,
    };
    // Whether each edge joins its two faces' fans, decided once per edge
    // (the fan walks below read it many times).
    let mut joins = vec![false; nh / 2];
    fill(&mut joins, |e| {
        if hard.get(e).copied().unwrap_or(false) {
            return false;
        }
        match (face_of(2 * e), face_of(2 * e + 1)) {
            // Within a tolerance so coplanar faces always join.
            (Some(f1), Some(f2)) => dot(fnorm[f1], fnorm[f2]) + 1e-6 >= cos_thr,
            _ => false,
        }
    });
    let smooth = |h: u32| -> bool { joins[(h >> 1) as usize] };
    // Each corner's angle-weighted face normal (only called on face
    // corners), computed as the serial version does (no per-half-edge
    // direction table: less memory and one pass fewer).
    let w = |h: usize| -> Vec3 {
        let x = he[h];
        let p = mesh.pos[x.from as usize];
        let a = normalize(sub(mesh.pos[he[h ^ 1].from as usize], p));
        let b = normalize(sub(mesh.pos[he[x.prev as usize].from as usize], p));
        let ang = dot(a, b).clamp(-1.0, 1.0).acos();
        scale(fnorm[x.face as usize], ang)
    };
    // Every fan is walked once, forwards (c -> next(twin c)) across smooth
    // edges, from one corner: a chain's start (its incoming edge is hard or
    // open) or, for a closed ring, the vertex's stored half-edge. The walker
    // tags the members with the fan's tag and sums their weights in
    // half-edge order, which is the order of the whole-mesh union-find sum,
    // so the bits are the same. Tags: `CHAIN | k` for the k-th chain (its
    // normal in `chain_n`), the vertex id for a ring (in `ring_n`), so no
    // per-corner table of fan normals is needed.
    const CHAIN: u32 = 1 << 31;
    debug_assert!((nh as u64) < CHAIN as u64 && (mesh.v_he.len() as u64) < CHAIN as u64);
    let fan_id: Vec<AtomicU32> = collect(nh, |_| AtomicU32::new(NONE));
    let fan = |h0: u32, tag: Option<u32>| -> Vec3 {
        let mut members: Vec<u32> = Vec::new();
        let mut small = [0u32; 16];
        let mut k = 0usize;
        let mut c = h0;
        loop {
            if let Some(t) = tag {
                fan_id[c as usize].store(t, Ordering::Relaxed);
            }
            if k < small.len() {
                small[k] = c;
            } else {
                if members.is_empty() {
                    members.extend_from_slice(&small);
                }
                members.push(c);
            }
            k += 1;
            if !smooth(c) {
                break;
            }
            c = he[(c ^ 1) as usize].next;
            if c == h0 {
                break;
            }
        }
        let members: &mut [u32] = if k <= small.len() {
            &mut small[..k]
        } else {
            &mut members[..]
        };
        members.sort_unstable();
        let mut acc = [0.0f32; 3];
        for &m in members.iter() {
            acc = add(acc, w(m as usize));
        }
        normalize(acc)
    };
    // Chain starts (a face corner whose incoming edge is hard or open), in
    // half-edge order, found per block in parallel.
    const BLOCK: usize = 4096;
    let starts: Vec<u32> = collect(nh.div_ceil(BLOCK), |b| {
        (b * BLOCK..((b + 1) * BLOCK).min(nh))
            .filter(|&h| face_of(h).is_some() && !smooth(he[h].prev))
            .map(|h| h as u32)
            .collect::<Vec<u32>>()
    })
    .concat();
    // Chains first, in parallel (fans are disjoint, so the tags never
    // clash).
    let chain_n: Vec<Vec3> = collect(starts.len(), |k| fan(starts[k], Some(CHAIN | k as u32)));
    // Closed rings: every corner a chain did not reach is on one. Walk the
    // ring through each vertex's stored half-edge.
    let ring_n: Vec<Vec3> = collect(mesh.v_he.len(), |v| {
        let h = mesh.v_he[v];
        if h == NONE || h == DEAD || (h as usize) >= nh || he[h as usize].from as usize != v {
            return [0.0; 3];
        }
        if face_of(h as usize).is_none() || fan_id[h as usize].load(Ordering::Relaxed) != NONE {
            return [0.0; 3];
        }
        fan(h, Some(v as u32))
    });
    // A zero sum falls back to each corner's own face normal. A ring that no
    // vertex's stored half-edge reaches (only a pinched, non-manifold vertex)
    // is summed per corner without tagging (the tags are read in parallel):
    // the same members, the same order.
    fill(&mut out, |h| {
        let Some(f) = face_of(h) else {
            return [0.0; 3];
        };
        let id = fan_id[h].load(Ordering::Relaxed);
        let n = if id == NONE {
            fan(h as u32, None)
        } else if id & CHAIN != 0 {
            chain_n[(id & !CHAIN) as usize]
        } else {
            ring_n[id as usize]
        };
        if n == [0.0; 3] {
            fnorm[f]
        } else {
            n
        }
    });
    out
}

/// The cosine below which an edge's two face normals make it hard for an
/// auto smooth angle: the one threshold every auto smooth and sharp-by-angle
/// test uses. libm, so native and wasm32 give the same bits (std calls the
/// platform's libm natively).
pub(crate) fn hard_cos(angle_deg: f32) -> f32 {
    libm::cosf(angle_deg.clamp(0.0, 180.0).to_radians())
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        let p = parent[parent[x as usize] as usize];
        parent[x as usize] = p;
        x = p;
    }
    x
}

fn union(parent: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra.max(rb) as usize] = ra.min(rb);
    }
}

/// The serial version: union-find over smooth edges, sums in half-edge
/// order (also the reference the parallel fans must match).
fn corner_normals_serial(mesh: &Mesh, mode: NormalMode, hard: &[bool], fnorm: &[Vec3]) -> Vec<Vec3> {
    let nh = mesh.he.len();
    let mut out = vec![[0.0f32; 3]; nh];
    let face_of = |h: usize| -> Option<usize> {
        let x = mesh.he[h];
        (x.from != DEAD && x.face != NONE).then_some(x.face as usize)
    };
    if let NormalMode::Flat = mode {
        for h in 0..nh {
            if let Some(f) = face_of(h) {
                out[h] = fnorm[f];
            }
        }
        return out;
    }
    let cos_thr = match mode {
        NormalMode::Auto { angle_deg } => hard_cos(angle_deg),
        _ => -2.0,
    };
    let mut parent: Vec<u32> = (0..nh as u32).collect();
    for e in 0..nh / 2 {
        let (h, t) = (2 * e, 2 * e + 1);
        let (Some(f1), Some(f2)) = (face_of(h), face_of(t)) else {
            continue;
        };
        if hard.get(e).copied().unwrap_or(false) {
            continue;
        }
        // Within a tolerance so coplanar faces always join.
        if dot(fnorm[f1], fnorm[f2]) + 1e-6 < cos_thr {
            continue;
        }
        // Corner of f2 at from(h) is next(t); corner of f1 at from(t) is next(h).
        union(&mut parent, h as u32, mesh.he[t].next);
        union(&mut parent, t as u32, mesh.he[h].next);
    }
    let mut acc = vec![[0.0f32; 3]; nh];
    for h in 0..nh {
        let Some(f) = face_of(h) else { continue };
        let x = mesh.he[h];
        let p = mesh.pos[x.from as usize];
        let a = normalize(sub(mesh.pos[mesh.he[h ^ 1].from as usize], p));
        let b = normalize(sub(mesh.pos[mesh.he[x.prev as usize].from as usize], p));
        let ang = dot(a, b).clamp(-1.0, 1.0).acos();
        let r = find(&mut parent, h as u32) as usize;
        acc[r] = add(acc[r], scale(fnorm[f], ang));
    }
    for h in 0..nh {
        if let Some(f) = face_of(h) {
            let r = find(&mut parent, h as u32) as usize;
            let n = normalize(acc[r]);
            out[h] = if n == [0.0; 3] { fnorm[f] } else { n };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FaceId;

    /// Fans are found once each, so a high-valence pole costs about what the
    /// serial union-find costs (walking every corner's fan made a k-corner
    /// pole O(k^2): 32,000 segments took 6.6 s in a release build). The
    /// parallel version runs on one thread here, alternating with the serial
    /// one, so machine load hits both alike.
    #[test]
    fn pole_is_linear() {
        use std::time::{Duration, Instant};
        let time = |f: &(dyn Fn() -> Vec<Vec3> + Sync)| {
            let s = Instant::now();
            std::hint::black_box(f());
            s.elapsed()
        };
        let one = |f: &(dyn Fn() -> Vec<Vec3> + Sync)| -> Duration {
            #[cfg(feature = "rayon")]
            {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
                pool.install(|| time(f))
            }
            #[cfg(not(feature = "rayon"))]
            {
                time(f)
            }
        };
        // A pole of 20,000 corners, and a flat 400x400 grid (whose fans must not be walked twice).
        for m in [Mesh::uv_sphere(1.0, 20_000, 3), Mesh::grid(400, 400, 1.0, 1.0)] {
            for mode in [NormalMode::Smooth, NormalMode::Auto { angle_deg: 30.0 }] {
                let (mut new, mut old) = (Duration::MAX, Duration::MAX);
                for _ in 0..5 {
                    new = new.min(one(&|| corner_normals_fans(&m, mode, &[], &m.face_normals())));
                    old = old.min(time(&|| corner_normals_serial(&m, mode, &[], &m.face_normals())));
                }
                eprintln!("{} faces {mode:?}: fans {new:?}, serial {old:?}", m.num_faces());
                assert!(new < old * 4 + Duration::from_millis(50), "{mode:?}: {new:?} vs serial {old:?}");
            }
        }
    }

    /// The parallel fans (and the public entry) give the serial union-find
    /// result bit for bit: closed meshes, open borders, hard creases at
    /// several angles, a bow tie, two cubes pinched at one corner (two closed
    /// rings at a vertex), tombstones, n-gons, 3,000-segment poles and a
    /// subdivided, solidified, folded sheet.
    #[test]
    fn fans_match_union_find_bit_for_bit() {
        let mut meshes = vec![
            Mesh::cube(1.0),
            Mesh::uv_sphere(1.0, 24, 12),
            Mesh::cylinder(1.0, 2.0, 16, true),
            Mesh::torus(1.0, 0.3, 24, 12),
            // High-valence poles: one 3,000-corner fan each.
            Mesh::uv_sphere(1.0, 3000, 3),
            Mesh::cylinder(1.0, 2.0, 3000, true),
        ];
        let mut g = Mesh::grid(12, 9, 2.0, 1.5);
        for p in g.positions_mut() {
            p[2] = 0.4 * (p[0] * 5.0).sin() * (p[1] * 3.0).cos();
        }
        meshes.push(g.clone());
        let mut holed = g.clone();
        for f in [5u32, 6, 30, 31, 44] {
            holed.delete_face(FaceId(f), false).unwrap();
        }
        meshes.push(holed);
        let mut bow = Mesh::grid(2, 2, 1.0, 1.0);
        for f in [0u32, 3] {
            bow.delete_face(FaceId(f), true).unwrap();
        }
        meshes.push(bow);
        // Two cubes sharing only vertex 0: two closed rings there, and the
        // vertex's stored half-edge reaches only one of them. The builder
        // would split such a vertex, so the second cube's corner is welded
        // onto it by hand.
        let quads: [[u32; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let corner = |i: u32| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32];
        let mut pos: Vec<[f32; 3]> = (0..8).map(corner).collect();
        pos.extend((0..8).map(|i| corner(i).map(|x| x - 1.0)));
        let mut faces: Vec<Vec<u32>> = quads.iter().map(|q| q.to_vec()).collect();
        faces.extend(quads.iter().map(|q| q.iter().map(|&i| 8 + i).collect::<Vec<_>>()));
        let mut pinched = Mesh::from_polygons(&pos, &faces).unwrap();
        assert_eq!(pinched.pos[15], pinched.pos[0]);
        let mut welded = 0;
        for x in pinched.he.iter_mut() {
            if x.from == 15 {
                x.from = 0;
                welded += 1;
            }
        }
        assert_eq!(welded, 3);
        pinched.v_he[15] = DEAD;
        // The fallback really runs: vertex 0 has 6 face corners, and the
        // ring through its stored half-edge (every edge smooth) holds 3.
        let around0 = pinched.he.iter().filter(|x| x.from == 0 && x.face != NONE).count();
        let (h0, mut c, mut ring) = (pinched.v_he[0], pinched.v_he[0], 0);
        loop {
            ring += 1;
            c = pinched.he[(c ^ 1) as usize].next;
            if c == h0 {
                break;
            }
        }
        assert_eq!((around0, ring), (6, 3));
        meshes.push(pinched);
        let ring: Vec<[f32; 3]> = (0..9)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 9.0;
                [a.cos(), a.sin(), 0.1 * (3.0 * a).sin()]
            })
            .collect();
        meshes.push(Mesh::from_polygons(&ring, &[(0..9u32).collect::<Vec<_>>()]).unwrap());
        #[cfg(feature = "modifiers")]
        {
            let mut sheet = g.clone();
            crate::ops::subdivide_catmull_clark(&mut sheet, 1);
            let o = crate::modifiers::SolidifyOptions {
                thickness: 0.01,
                offset: 0.0,
                even_thickness: false,
                fill_rim: true,
            };
            crate::modifiers::solidify(&mut sheet, &o).unwrap();
            meshes.push(sheet);
        }
        for m in &meshes {
            for mode in [
                NormalMode::Flat,
                NormalMode::Smooth,
                NormalMode::Auto { angle_deg: 0.0 },
                NormalMode::Auto { angle_deg: 10.0 },
                NormalMode::Auto { angle_deg: 30.0 },
                NormalMode::Auto { angle_deg: 89.0 },
                NormalMode::Auto { angle_deg: 180.0 },
            ] {
                let b = corner_normals_serial(m, mode, &[], &m.face_normals());
                let same = |a: &[Vec3]| a.iter().zip(&b).all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits));
                assert!(same(&corner_normals_fans(m, mode, &[], &m.face_normals())), "fans {mode:?}");
                // The public entry on two threads, so it takes the parallel
                // path whatever the machine's thread count.
                #[cfg(feature = "rayon")]
                let public = rayon::ThreadPoolBuilder::new()
                    .num_threads(2)
                    .build()
                    .unwrap()
                    .install(|| corner_normals(m, mode));
                #[cfg(not(feature = "rayon"))]
                let public = corner_normals(m, mode);
                assert!(same(&public), "public {mode:?}");
            }
        }
    }

    fn distinct(m: &Mesh, n: &[Vec3]) -> usize {
        let mut keys: Vec<(u32, [u32; 3])> = Vec::new();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let v = m.from_vertex(h).raw();
                keys.push((v, n[h.index()].map(|x| (x * 1e4).round().to_bits())));
            }
        }
        keys.sort_unstable();
        keys.dedup();
        keys.len()
    }

    #[test]
    fn cube_flat_auto_smooth() {
        let m = Mesh::cube(1.0);
        let flat = corner_normals(&m, NormalMode::Flat);
        let auto = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
        let smooth = corner_normals(&m, NormalMode::Smooth);
        assert_eq!(distinct(&m, &flat), 24);
        assert_eq!(distinct(&m, &auto), 24);
        assert_eq!(distinct(&m, &smooth), 8);
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                assert_eq!(auto[h.index()], m.face_normal(FaceId::new(f.raw())));
            }
        }
    }

    #[test]
    fn sphere_auto_is_smooth() {
        let m = Mesh::uv_sphere(1.0, 32, 16);
        let auto = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
        assert_eq!(distinct(&m, &auto), m.num_vertices());
    }

    #[test]
    fn cylinder_auto_splits_caps_only() {
        let m = Mesh::cylinder(1.0, 2.0, 32, true);
        let auto = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
        // Each rim vertex: one smooth side fan + one cap corner.
        assert_eq!(distinct(&m, &auto), 2 * m.num_vertices());
    }
}
